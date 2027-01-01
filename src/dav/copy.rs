//! `COPY` under `/dav/`: copies a file, or a folder tree, through the upload code (D14, D15).
//! The engine below the handler also serves callers that never replace anything: see
//! [`OnTaken`].
//!
//! Nothing here places a byte itself. A folder is [`write::mkdir`]; a file is
//! [`write::prepare_upload`], a part file the content is copied into (under a [`PartGuard`], so
//! an error or a vanished client leaves nothing behind) and [`write::finish_upload`]. So
//! `--upload-mode`, hidden and reserved names, the per-folder rules and atomic placement are
//! exactly those of an upload. With several roots the source and the destination may be in two of
//! them, on different filesystems too: each file is written in its destination folder. Nothing is
//! copied into the top level.
//!
//! The handler refuses before it touches the disk: the guards, the probe and reserved names, the
//! `Depth` and `Overwrite` headers, a symlink source, `read` on the source (as asked and for
//! real), a destination inside the source (or holding it) and the lock gate. The engine then
//! checks the destination's parent (`upload` for a file, `mkdir` for a folder, `delete` to replace
//! something), counts the tree against [`MAX_ENTRIES`] and [`MAX_COPY_BYTES`] (over either limit is
//! a 403 or 507 respectively), and only then removes what is replaced and copies.
//!
//! A cancel never leaves a destination removed with nothing in its place. A file that replaces a
//! folder is written in full to its part file before the folder is removed, and one that replaces
//! a link is copied without looking for a cancel once the link is gone.
//!
//! The tree is walked like a listing: names the share hides, macOS probe names and folders the
//! caller can't read are skipped silently (reporting them would leak their names). A symlink is
//! never followed: one inside the tree is a failed entry (403), one named as the source is a 403.
//! Entries that fail below the top (a rule without `upload` in a destination folder, a file over
//! `--max-upload`, a link) don't stop the rest: the answer is a 207 with one `<D:response>` per
//! failure, at the source URL when the source is what failed (a link, the entry cap) and at the
//! destination URL otherwise. At most [`MAX_FAILURES`] are collected, then the copy stops. A
//! failure of the top entry itself is a plain error status. 201 when the destination is new, 204
//! when it was replaced.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;

use super::door::{self, Depth, Touch, Verb};
use super::{is_probe_name, xml};
use crate::access::Op;
use crate::api::authz::{self, Asker};
use crate::api::error as json_error;
use crate::api::fs as api_fs;
use crate::api::list::{Entry, epoch_ms};
use crate::names::Excluded;
use crate::safe_path::{self, ResolveOpts};
use crate::state::AppState;
use crate::write::{
    self, Ctx, Folder, OnConflict, PartGuard, Preconditions, WriteError, WriteResult,
};

/// The most entries (files, folders and links) one `COPY` takes on.
pub const MAX_ENTRIES: u64 = 1_000_000;
/// The most bytes of regular files one recursive COPY takes on.
pub const MAX_COPY_BYTES: u64 = 64 * 1024 * 1024 * 1024;
/// The most failed entries one `COPY` collects before it stops.
pub const MAX_FAILURES: usize = 1_000;
/// How much of a file is copied between two looks for a cancel.
const COPY_CHUNK: u64 = 8 * 1024 * 1024;

/// Answers `COPY` for a caller the write door is open to (see [`super::door::is_open`]).
pub async fn handle(s: &AppState, req: Request) -> Response {
    run(s, req).await.unwrap_or_else(|res| res)
}

async fn run(s: &AppState, req: Request) -> Result<Response, Response> {
    let asker = Asker::of(&req);
    let held = s.access.ops_anywhere(&asker.caller);
    // A file needs `upload` and a folder `mkdir` at the destination; with only one of them, that
    // is the one the guard asks for.
    let op = if !held.contains(Op::Upload) && held.contains(Op::Mkdir) {
        Op::Mkdir
    } else {
        Op::Upload
    };
    door::guard(s, &asker, op, req.headers(), req.uri())?;
    let headers = req.headers();
    let src_rest = door::rest(req.uri().path()).to_owned();
    door::refuse_probe(&src_rest, false)?;
    let dest = door::destination(s, headers)?;
    // These come before the lock gate, whose path check would answer a 404 for them.
    door::refuse_probe(&dest, true)?;
    door::refuse_top(s, &dest)?;
    let (dest_parent, dest_name) = door::split(&dest)?;
    door::refuse_reserved(&dest, &dest_name)?;
    let deep = match door::depth(headers)? {
        Some(Depth::Zero) => false,
        Some(Depth::One) => {
            return Err(json_error(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "COPY takes Depth: 0 or infinity",
            ));
        }
        Some(Depth::Infinity) | None => true,
    };
    let overwrite = door::overwrite(headers)?;

    let src_key = door::lock_key(&src_rest)?;
    let dest_key = door::lock_key(&dest)?;
    if src_key.as_os_str().is_empty() {
        return Err(forbidden("the mount itself can't be copied"));
    }
    // The source: `read` as asked and for real, and never a link.
    let resolved = super::resolve_request(s, &asker, req.uri().path()).await?;
    if resolved.is_symlink {
        return Err(forbidden("COPY never follows symlinks"));
    }
    let Some(real) = s.roots.rel_of(&resolved.fs_path).map(Cow::into_owned) else {
        return Err(forbidden("the source is outside the shared folder"));
    };
    if dest_key.starts_with(&src_key) || src_key.starts_with(&dest_key) {
        return Err(forbidden(
            "the destination and the source contain one another",
        ));
    }
    // A destination that exists is replaced like a `DELETE` would, so the lock check covers
    // everything below it.
    door::lock_gate(s, &asker, headers, &src_rest, &[(Touch::Tree, &dest)]).await?;

    let cancel = Arc::new(AtomicBool::new(false));
    let _stop = StopOnDrop(cancel.clone());
    let job = Job {
        ctx: api_fs::ctx(s, asker.caller.clone()),
        src: Source {
            fs: resolved.fs_path.clone(),
            real,
            asked: src_key,
            is_dir: resolved.is_dir(),
        },
        dest_parent,
        dest_name,
        dest_rest: dest,
        deep,
        on_taken: if overwrite {
            OnTaken::Replace
        } else {
            OnTaken::Refuse
        },
        max_upload: s.config.max_upload_bytes(),
        limits: Limits::default(),
        skip_probes: true,
        cancel,
    };
    let locks = s.locks.clone();
    match api_fs::blocking(move || {
        copy_with(&job, Some(&resolved.meta), || locks.forget_tree(&dest_key))
    })
    .await
    {
        Ok(out) => Ok(respond(s, out)),
        Err(e @ WriteError::Conflict(COPY_BYTES_EXCEEDED)) => Err(json_error(
            status_of(&e),
            "insufficient_storage",
            COPY_BYTES_EXCEEDED,
        )),
        Err(e) => Err(door::error(s, &asker, e, Verb::Destination)),
    }
}

fn forbidden(message: &str) -> Response {
    json_error(StatusCode::FORBIDDEN, "forbidden", message)
}

/// Tells the engine to stop, even partway through a file, when the handler's future is dropped
/// (the client went away) or has finished.
pub(crate) struct StopOnDrop(pub(crate) Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// 201 or 204 when everything copied, else the 207 listing what didn't.
fn respond(s: &AppState, out: Outcome) -> Response {
    if out.failures.is_empty() {
        if out.replaced {
            return door::empty(StatusCode::NO_CONTENT);
        }
        return door::created(&door::href(s, &out.dest_rel, out.is_dir));
    }
    let mut body = String::from(xml::MULTISTATUS_OPEN);
    for f in &out.failures {
        let line = format!(
            "HTTP/1.1 {} {}",
            f.status.as_u16(),
            f.status.canonical_reason().unwrap_or("")
        );
        xml::write_status_response(&mut body, &door::href(s, &f.rel, f.is_dir), &line);
    }
    body.push_str(xml::MULTISTATUS_CLOSE);
    door::multistatus(body)
}

// ---- the engine ----

/// The limits of one copy, a parameter so a test can use small ones.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_entries: u64,
    pub max_bytes: u64,
    pub max_failures: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_entries: MAX_ENTRIES,
            max_bytes: MAX_COPY_BYTES,
            max_failures: MAX_FAILURES,
        }
    }
}

/// The entry being copied, found without following its last component.
///
/// ```
/// use serv::dav::copy::Source;
///
/// let source = Source {
///     fs: std::env::current_dir().unwrap().canonicalize().unwrap().join("notes.txt"),
///     real: "notes.txt".into(),
///     asked: "notes.txt".into(),
///     is_dir: false,
/// };
/// assert_eq!(source.fs.file_name().unwrap(), "notes.txt");
/// ```
#[derive(Debug, Clone)]
pub struct Source {
    /// Where it really is on disk.
    pub fs: PathBuf,
    /// Its real, root-relative location.
    pub real: PathBuf,
    /// Its path as asked, root-relative.
    pub asked: PathBuf,
    pub is_dir: bool,
}

/// What a copy does when the destination's name is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnTaken {
    /// WebDAV `Overwrite: T`: replace what is there (needs `delete`).
    Replace,
    /// WebDAV `Overwrite: F`: [`WriteError::Precondition`] (412).
    Refuse,
    /// [`WriteError::Conflict`] with [`NAME_TAKEN`] (409), and nothing is touched.
    Conflict,
    /// Copy under the first free numbered name: `a (1).txt` for a file, as an upload numbers
    /// it, and `photos (1)` for a folder.
    Number,
}

/// What [`copy`] needs, owned so it can move to a blocking thread.
#[derive(Debug)]
pub struct Job {
    pub ctx: Ctx,
    pub src: Source,
    /// The destination's folder, percent-encoded, as `write::*` takes it.
    pub dest_parent: String,
    /// The destination's name, decoded.
    pub dest_name: String,
    /// The whole destination, percent-encoded after `/dav` (what `write::delete_replaced` takes).
    pub dest_rest: String,
    /// Copy the children too (`Depth: infinity`) rather than the folder alone.
    pub deep: bool,
    pub on_taken: OnTaken,
    pub max_upload: Option<u64>,
    pub limits: Limits,
    /// Leave macOS probe names (`.DS_Store`, `._x`) out, as WebDAV does.
    pub skip_probes: bool,
    /// Set when nobody is waiting for the answer any more.
    pub cancel: Arc<AtomicBool>,
}

/// An entry below the top that didn't copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Root-relative path, as asked, of the entry the failure is reported at.
    pub rel: String,
    pub is_dir: bool,
    pub status: StatusCode,
    /// Why, in words that name no path the caller didn't ask for.
    pub message: String,
}

#[derive(Debug)]
pub struct Outcome {
    /// Something at the destination was replaced.
    pub replaced: bool,
    pub failures: Vec<Failure>,
    /// The destination, root-relative.
    pub dest_rel: String,
    pub is_dir: bool,
    /// The top entry as placed, under its final name. A folder's `mtime` is read again once
    /// it is filled.
    pub entry: Option<Entry>,
    /// The files and folders made, the top entry included.
    pub copied_files: u64,
    pub copied_dirs: u64,
    /// The walk ended early, at the failure limit or because the tree grew past the entry or
    /// byte limit: there may be entries that are neither copied nor in `failures`.
    pub stopped: bool,
}

/// A folder being walked: where it is on the source side, and the matching folder at the
/// destination.
#[derive(Debug, Clone)]
struct Dir {
    fs: PathBuf,
    real: PathBuf,
    asked: PathBuf,
    /// The destination folder, percent-encoded and decoded.
    dest_raw: String,
    dest_rel: String,
}

impl Dir {
    fn child(&self, name: &str) -> Dir {
        Dir {
            fs: self.fs.join(name),
            real: self.real.join(name),
            asked: self.asked.join(name),
            dest_raw: format!(
                "{}/{}",
                self.dest_raw.trim_end_matches('/'),
                xml::encode_segment(name)
            ),
            dest_rel: format!("{}/{name}", self.dest_rel.trim_end_matches('/')),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Dir,
    Link,
}

struct Child {
    name: String,
    kind: Kind,
    file_bytes: u64,
    #[cfg(unix)]
    stat: write::Stat,
}

/// `/a/b` for the root-relative `p`.
fn rel_string(p: &Path) -> String {
    let mut out = String::new();
    for c in p.components() {
        out.push('/');
        out.push_str(&c.as_os_str().to_string_lossy());
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

/// The status a failed entry is reported with.
fn status_of(e: &WriteError) -> StatusCode {
    match e {
        WriteError::Path(safe_path::PathError::BadRequest) | WriteError::BadRequest(_) => {
            StatusCode::BAD_REQUEST
        }
        WriteError::Path(safe_path::PathError::Forbidden)
        | WriteError::Forbidden(_)
        | WriteError::Denied { .. } => StatusCode::FORBIDDEN,
        WriteError::Conflict(COPY_BYTES_EXCEEDED) => StatusCode::INSUFFICIENT_STORAGE,
        WriteError::Path(safe_path::PathError::NotFound) | WriteError::Conflict(_) => {
            StatusCode::CONFLICT
        }
        WriteError::Precondition => StatusCode::PRECONDITION_FAILED,
        WriteError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        WriteError::BodyIdle => StatusCode::REQUEST_TIMEOUT,
        WriteError::Busy => StatusCode::SERVICE_UNAVAILABLE,
        WriteError::Io(e) => {
            tracing::warn!("COPY failed: {e}");
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

/// The destination's parent folder, as the write checks see it.
struct Parent {
    asked: PathBuf,
    real: PathBuf,
    fs: PathBuf,
}

fn denied(op: Op, asked: &Path) -> WriteError {
    let mut folder = rel_string(asked);
    if !folder.ends_with('/') {
        folder.push('/');
    }
    WriteError::Denied { op, folder }
}

/// Checks the destination's name and that `op` holds in its parent folder, as asked and for
/// real, without touching anything: the same refusals `write::mkdir` and `write::prepare_upload`
/// give, but before a destination is removed.
fn preflight(ctx: &Ctx, op: Op, parent_raw: &str, name: &str) -> WriteResult<Parent> {
    safe_path::validate_name(name)?;
    match ctx.names.why(name) {
        Some(Excluded::Reserved) => {
            return Err(WriteError::Forbidden("that name is reserved for serv"));
        }
        Some(Excluded::Dotfile) => return Err(WriteError::Forbidden("dotfiles are disabled")),
        Some(Excluded::Hidden) => {
            return Err(WriteError::Forbidden("the name matches a --hide pattern"));
        }
        None => {}
    }
    let asked = safe_path::asked(parent_raw, &ctx.names)?;
    ctx.check_not_top(&asked)?;
    ctx.check_reserved(&asked, name)?;
    if !ctx.access.can(&ctx.caller, &asked, op) {
        return Err(denied(op, &asked));
    }
    let opts = ResolveOpts {
        names: ctx.names.clone(),
        follow_external_symlinks: false,
    };
    let dir = ctx.roots.resolve(parent_raw, &opts)?;
    let real = ctx
        .roots
        .rel_of(&dir.fs_path)
        .ok_or(WriteError::Path(safe_path::PathError::Forbidden))?
        .into_owned();
    // Before the kind is looked at: through a link into a folder without the operation, a file,
    // a folder and a missing name must read the same.
    if !ctx.access.can(&ctx.caller, &real, op) {
        return Err(denied(op, &asked));
    }
    if !dir.is_dir() {
        return Err(WriteError::BadRequest("path must be a folder"));
    }
    Ok(Parent {
        asked,
        real,
        fs: dir.fs_path,
    })
}

/// Copies `job.src` to its destination. Errors are those of the top entry; what fails below it
/// is in [`Outcome::failures`].
pub fn copy(job: &Job) -> WriteResult<Outcome> {
    copy_with(job, None, || {})
}

/// Use the metadata captured during source resolution for the HTTP API.
pub(crate) fn copy_checked(job: &Job, source_meta: &fs::Metadata) -> WriteResult<Outcome> {
    copy_with(job, Some(source_meta), || {})
}

fn copy_with(
    job: &Job,
    source_meta: Option<&fs::Metadata>,
    on_remove: impl FnOnce(),
) -> WriteResult<Outcome> {
    let ctx = &job.ctx;
    let src = &job.src;
    let create = if src.is_dir { Op::Mkdir } else { Op::Upload };
    let parent = preflight(ctx, create, &job.dest_parent, &job.dest_name).or_else(|e| {
        // As on the other `fs/*` routes, a destination that is missing under a link into a
        // folder without the operation is a refusal, not a 404. WebDAV keeps its own answer.
        if matches!(job.on_taken, OnTaken::Conflict | OnTaken::Number)
            && matches!(e, WriteError::Path(safe_path::PathError::NotFound))
        {
            let asked = safe_path::asked(&job.dest_parent, &ctx.names)?;
            ctx.folder(&job.dest_parent, create, &asked)?;
        }
        Err(e)
    })?;
    let target = parent.fs.join(&job.dest_name);
    ctx.roots.check_cache_target(&ctx.names, &target)?;
    // Whatever links the names went through, the destination may not sit inside the source. A
    // copy that replaces may not hold it either; the other modes remove nothing, so there a
    // target that is the source, or holds it, is only a taken name.
    let contains = match job.on_taken {
        OnTaken::Replace | OnTaken::Refuse => {
            target.starts_with(&src.fs) || src.fs.starts_with(&target)
        }
        OnTaken::Conflict | OnTaken::Number => parent.fs.starts_with(&src.fs),
    };
    if contains {
        return Err(WriteError::Forbidden(CONTAINS));
    }
    // Looked at through the destination's folder, as the writes below are. `Number` steps
    // around whatever is there, so it doesn't look.
    let existing = if job.on_taken == OnTaken::Number {
        None
    } else {
        let dir = ctx.fs_path(&parent.real)?;
        match Folder::open(ctx.base(&dir)?, &dir)?.lstat(OsStr::new(&job.dest_name)) {
            Ok(m) => Some(m),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        }
    };
    if existing.is_some() {
        match job.on_taken {
            OnTaken::Refuse => return Err(WriteError::Precondition),
            OnTaken::Conflict => return Err(WriteError::Conflict(NAME_TAKEN)),
            OnTaken::Replace | OnTaken::Number => {}
        }
        let can = |at: &Path| ctx.access.can(&ctx.caller, at, Op::Delete);
        if !(can(&parent.asked) && can(&parent.real)) {
            return Err(denied(Op::Delete, &parent.asked));
        }
    }
    // The walk's view of the source, and of the destination under `name`.
    let top = |name: &str| Dir {
        fs: src.fs.clone(),
        real: src.real.clone(),
        asked: src.asked.clone(),
        dest_raw: format!(
            "{}/{}",
            job.dest_parent.trim_end_matches('/'),
            xml::encode_segment(name)
        ),
        dest_rel: rel_string(&parent.asked.join(name)),
    };
    if src.is_dir && job.deep {
        let counted = count_tree(
            ctx,
            &top(&job.dest_name),
            job.limits,
            job.skip_probes,
            &job.cancel,
        );
        match counted {
            Counted::Within => {}
            Counted::TooMany => return Err(WriteError::Forbidden(TOO_MANY_ENTRIES)),
            Counted::TooBig => return Err(WriteError::Conflict(COPY_BYTES_EXCEEDED)),
            Counted::Cancelled => return Err(WriteError::Conflict(CANCELLED)),
        }
    }

    let replaced = existing.is_some();
    let file_over_file = !src.is_dir && existing.as_ref().is_some_and(|m| m.is_file());
    // A file that takes a folder's place is written in full before the folder goes, so a
    // cancel, or a copy that fails partway, leaves the folder there.
    let staged = if !src.is_dir && existing.as_ref().is_some_and(|m| m.is_dir()) {
        let up = write::prepare_over_folder(ctx, &job.dest_parent, &job.dest_name)?;
        let open = || open_source(ctx, src, source_meta);
        Some(stage_file(job, up, open, &job.cancel, None)?)
    } else {
        None
    };
    let mut checked = None;
    if replaced && !file_over_file {
        // Nothing is removed for a copy that can't happen, or that nobody is waiting for.
        if job.cancel.load(Ordering::Relaxed) {
            return Err(WriteError::Conflict(CANCELLED));
        }
        if !src.is_dir && staged.is_none() {
            let file = open_source(ctx, src, source_meta)?;
            check_size(file.metadata()?.len(), job.max_upload)?;
            checked = Some(file);
        }
        write::delete_replaced(ctx, &job.dest_rest)?;
        // The old locks are gone even if recreating the destination fails.
        on_remove();
    }
    let mut out = Outcome {
        replaced,
        failures: Vec::new(),
        dest_rel: rel_string(&parent.asked.join(&job.dest_name)),
        is_dir: src.is_dir,
        entry: None,
        copied_files: 0,
        copied_dirs: 0,
        stopped: false,
    };
    if !src.is_dir {
        let on_conflict = match job.on_taken {
            OnTaken::Number => OnConflict::Rename,
            _ if file_over_file => OnConflict::Overwrite,
            _ => OnConflict::Fail,
        };
        let placed = if let Some(staged) = staged {
            staged.place(ctx)
        } else {
            // Something was removed for this file (a link), so it is placed even if the request
            // is cancelled from here on.
            let unstoppable = AtomicBool::new(false);
            let cancel = if replaced && !file_over_file {
                &unstoppable
            } else {
                &job.cancel
            };
            copy_file(
                job,
                || checked.map_or_else(|| open_source(ctx, src, source_meta), Ok),
                &job.dest_parent,
                &job.dest_name,
                on_conflict,
                cancel,
                None,
            )
        }
        .map_err(|e| taken_since(job.on_taken, e))?;
        out.dest_rel = rel_string(&parent.asked.join(&placed.entry.name));
        out.entry = Some(placed.entry);
        out.copied_files = 1;
        return Ok(out);
    }
    let entry = if job.on_taken == OnTaken::Number {
        mkdir_numbered(ctx, &parent, &job.dest_parent, &job.dest_name)?
    } else {
        write::mkdir(ctx, &job.dest_parent, &job.dest_name)
            .map_err(|e| taken_since(job.on_taken, e))?
    };
    let top = top(&entry.name);
    out.dest_rel = top.dest_rel.clone();
    out.entry = Some(entry);
    out.copied_dirs = 1;
    if job.deep {
        let mut tally = Tally::default();
        out.stopped = walk(job, top, &mut tally);
        out.failures = tally.failures;
        out.copied_files += tally.files;
        out.copied_dirs += tally.dirs;
    }
    // Filling the folder changed its time. One that is gone by now keeps the time it was made.
    if let Some(entry) = out.entry.as_mut()
        && let Ok(meta) = fs::symlink_metadata(parent.fs.join(&entry.name))
        && meta.is_dir()
        && let Ok(modified) = meta.modified()
    {
        entry.mtime = epoch_ms(modified);
    }
    Ok(out)
}

/// With [`OnTaken::Conflict`], a name taken between the look and the write is the same
/// refusal as one that was taken all along.
fn taken_since(on_taken: OnTaken, e: WriteError) -> WriteError {
    match e {
        WriteError::Conflict(write::NAME_EXISTS | write::FILE_EXISTS | write::FOLDER_HAS_NAME)
            if on_taken == OnTaken::Conflict =>
        {
            WriteError::Conflict(NAME_TAKEN)
        }
        e => e,
    }
}

/// Makes the folder `name` in `parent`, or the first free `name (n)`, and returns its entry.
fn mkdir_numbered(ctx: &Ctx, parent: &Parent, parent_raw: &str, name: &str) -> WriteResult<Entry> {
    let real = ctx.fs_path(&parent.real)?;
    let holder = Folder::open(ctx.base(&real)?, &real)?;
    for n in 0..=write::MAX_COPIES {
        let candidate = if n == 0 {
            name.to_owned()
        } else {
            write::numbered_folder_name(name, n)?
        };
        // Anything there, a dangling link included, takes the name.
        match holder.lstat(OsStr::new(&candidate)) {
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        match write::mkdir(ctx, parent_raw, &candidate) {
            // Made by someone else since the look.
            Err(WriteError::Conflict(write::NAME_EXISTS)) => {}
            made => return made,
        }
    }
    Err(WriteError::Conflict(write::TOO_MANY_COPIES))
}

/// The entries of `dir` a listing would show the caller: hidden names, links that are broken or
/// leave the root and folders the caller can't read are left out, and with `skip_probes` the
/// macOS probe names too.
fn children(ctx: &Ctx, dir: &Dir, skip_probes: bool) -> io::Result<Vec<Child>> {
    let mut out = Vec::new();
    for item in fs::read_dir(&dir.fs)? {
        let item = item?;
        let Some(name) = crate::api::list::visible_name(item.file_name(), &ctx.names, true) else {
            continue;
        };
        if skip_probes && is_probe_name(&name) {
            continue;
        }
        let Ok(ftype) = item.file_type() else {
            continue;
        };
        let is_link = ftype.is_symlink();
        let Some((meta, canon)) = crate::api::list::visible(
            &ctx.roots,
            &item.path(),
            is_link,
            ctx.follow_external,
            &ctx.names,
        ) else {
            continue;
        };
        if !authz::child_readable(
            &ctx.access,
            &ctx.caller,
            &ctx.roots,
            Some(&dir.real),
            &name,
            canon.as_deref(),
        ) {
            continue;
        }
        let kind = if is_link {
            Kind::Link
        } else if ftype.is_dir() {
            // The rule of the folder as asked counts too: it can differ from the real one when
            // the source sits under a link.
            if !ctx
                .access
                .can(&ctx.caller, &dir.asked.join(&name), Op::Read)
            {
                continue;
            }
            Kind::Dir
        } else if ftype.is_file() {
            Kind::File
        } else {
            continue;
        };
        let file_bytes = if kind == Kind::File && meta.is_file() {
            meta.len()
        } else {
            0
        };
        out.push(Child {
            name,
            kind,
            file_bytes,
            #[cfg(unix)]
            stat: (&meta).into(),
        });
    }
    Ok(out)
}

/// What [`count_tree`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counted {
    /// The tree fits both limits.
    Within,
    TooMany,
    TooBig,
    /// Nobody is waiting for the answer any more: the count is incomplete.
    Cancelled,
}

/// Counts the entries (including `top`) and regular file bytes against the limits. A folder
/// that can't be read counts as empty here: the copy reports it.
fn count_tree(
    ctx: &Ctx,
    top: &Dir,
    limits: Limits,
    skip_probes: bool,
    cancel: &AtomicBool,
) -> Counted {
    let mut n: u64 = 1;
    let mut remaining = limits.max_bytes;
    let mut stack = vec![top.clone()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Counted::Cancelled;
        }
        if !is_at_real(ctx, &dir) {
            continue;
        }
        let Ok(kids) = children(ctx, &dir, skip_probes) else {
            continue;
        };
        for kid in kids {
            n += 1;
            if n > limits.max_entries {
                return Counted::TooMany;
            }
            let Some(left) = remaining.checked_sub(kid.file_bytes) else {
                return Counted::TooBig;
            };
            remaining = left;
            if kid.kind == Kind::Dir {
                stack.push(dir.child(&kid.name));
            }
        }
    }
    Counted::Within
}

/// Whether the folder `dir.fs` still resolves to its real place under the root, with no link on
/// the way that was swapped in since it was listed.
fn is_at_real(ctx: &Ctx, dir: &Dir) -> bool {
    fs::canonicalize(&dir.fs)
        .is_ok_and(|c| ctx.roots.fs_path(&dir.real).is_some_and(|real| c == real))
}

/// Why an entry below the top didn't copy, for [`Failure::message`].
fn message_of(e: &WriteError) -> String {
    let text = match e {
        WriteError::Denied { op, folder } => return format!("{op} is not allowed in {folder}"),
        WriteError::Path(safe_path::PathError::Forbidden) | WriteError::Forbidden(_) => {
            "not allowed"
        }
        WriteError::TooLarge => "the file is larger than --max-upload",
        WriteError::Conflict(CHANGED) => CHANGED,
        WriteError::Conflict(COPY_BYTES_EXCEEDED) => SIZE_LIMIT,
        // Not the message of a caller who can't read the folder: that one says nothing about
        // what is there.
        WriteError::Conflict(write::NAME_EXISTS | write::FILE_EXISTS | write::FOLDER_HAS_NAME) => {
            write::NAME_EXISTS
        }
        _ => "the copy failed",
    };
    text.to_owned()
}

/// What [`walk`] did: the files and folders it made, and the entries that failed.
#[derive(Debug, Default)]
struct Tally {
    failures: Vec<Failure>,
    files: u64,
    dirs: u64,
}

/// Collects failures up to a limit.
struct Failures<'a> {
    list: &'a mut Vec<Failure>,
    max: usize,
}

impl Failures<'_> {
    /// Records a failure. False once the limit is reached: the copy stops.
    fn add(
        &mut self,
        rel: String,
        is_dir: bool,
        status: StatusCode,
        message: impl Into<String>,
    ) -> bool {
        self.list.push(Failure {
            rel,
            is_dir,
            status,
            message: message.into(),
        });
        self.list.len() < self.max
    }

    /// Records the failure of a write.
    fn add_error(&mut self, rel: String, is_dir: bool, e: &WriteError) -> bool {
        self.add(rel, is_dir, status_of(e), message_of(e))
    }
}

/// Copies the children of `top` (whose folder already exists at the destination). True when it
/// ended early, at the failure limit or past the entry or byte limit. A cancel is not that:
/// nobody reads the answer.
fn walk(job: &Job, top: Dir, tally: &mut Tally) -> bool {
    let ctx = &job.ctx;
    let mut fails = Failures {
        list: &mut tally.failures,
        max: job.limits.max_failures,
    };
    let mut seen: u64 = 1;
    let mut remaining = job.limits.max_bytes;
    let mut stack = vec![top];
    while let Some(dir) = stack.pop() {
        if job.cancel.load(Ordering::Relaxed) {
            return false;
        }
        let src_rel = rel_string(&dir.asked);
        // A folder swapped for a link since it was listed isn't followed: it is where its real
        // location says before its names are read, and again after, before any is used.
        if !is_at_real(ctx, &dir) {
            if !fails.add(src_rel, true, StatusCode::FORBIDDEN, CHANGED) {
                return true;
            }
            continue;
        }
        // On Unix its files are opened through this handle, which no link was followed to reach.
        let held = match hold(ctx, &dir) {
            Ok(held) => held,
            Err(e) => {
                // macOS needs search permission to open a folder, where Linux needs none.
                let why = if matches!(e, WriteError::Path(safe_path::PathError::Forbidden)) {
                    UNREADABLE
                } else {
                    CHANGED
                };
                if !fails.add(src_rel, true, StatusCode::FORBIDDEN, why) {
                    return true;
                }
                continue;
            }
        };
        let kids = match children(ctx, &dir, job.skip_probes) {
            Ok(k) if is_at_real(ctx, &dir) => k,
            Ok(_) => {
                if !fails.add(src_rel, true, StatusCode::FORBIDDEN, CHANGED) {
                    return true;
                }
                continue;
            }
            Err(e) => {
                let why = if e.kind() == io::ErrorKind::NotFound {
                    CHANGED
                } else {
                    UNREADABLE
                };
                if !fails.add(src_rel, true, status_of(&e.into()), why) {
                    return true;
                }
                continue;
            }
        };
        for kid in kids {
            if job.cancel.load(Ordering::Relaxed) {
                return false;
            }
            seen += 1;
            let child = dir.child(&kid.name);
            if seen > job.limits.max_entries {
                // The tree grew since it was counted.
                fails.add(
                    rel_string(&child.asked),
                    kid.kind == Kind::Dir,
                    StatusCode::INSUFFICIENT_STORAGE,
                    SIZE_LIMIT,
                );
                return true;
            }
            let ok = match kid.kind {
                Kind::Link => fails.add(
                    rel_string(&child.asked),
                    false,
                    StatusCode::FORBIDDEN,
                    LINK_SKIPPED,
                ),
                Kind::Dir => match write::mkdir(ctx, &dir.dest_raw, &kid.name) {
                    Ok(_) => {
                        tally.dirs += 1;
                        stack.push(child);
                        true
                    }
                    Err(e) => fails.add_error(child.dest_rel, true, &e),
                },
                Kind::File => {
                    let result = if let Some(after_listing) = remaining.checked_sub(kid.file_bytes)
                    {
                        let result = copy_file(
                            job,
                            || open_walked_source(&held, &dir, &kid),
                            &dir.dest_raw,
                            &kid.name,
                            OnConflict::Fail,
                            &job.cancel,
                            Some(&mut remaining),
                        );
                        // Count the listed size even if the destination refused the file.
                        remaining = remaining.min(after_listing);
                        result
                    } else {
                        Err(WriteError::Conflict(COPY_BYTES_EXCEEDED))
                    };
                    match result {
                        Ok(_) => {
                            tally.files += 1;
                            true
                        }
                        Err(e @ WriteError::Conflict(COPY_BYTES_EXCEEDED)) => {
                            fails.add_error(rel_string(&child.asked), false, &e);
                            return true;
                        }
                        Err(WriteError::Conflict(CANCELLED)) => return false,
                        Err(e @ WriteError::Conflict(CHANGED)) => {
                            fails.add_error(rel_string(&child.asked), false, &e)
                        }
                        Err(e) => fails.add_error(child.dest_rel, false, &e),
                    }
                }
            };
            if !ok {
                return true;
            }
        }
    }
    false
}

/// A file copied into its part file and not yet placed. The part is removed when this is
/// dropped.
struct Staged {
    up: write::UploadTarget,
    out: fs::File,
    guard: PartGuard,
}

impl Staged {
    fn place(self, ctx: &Ctx) -> WriteResult<write::Placed> {
        let Staged { up, out, guard } = self;
        let placed = write::finish_upload(ctx, &up, out);
        drop(guard);
        placed
    }
}

/// Opens the source as checked by the caller and copies it through the upload code. A cancel
/// stops it partway, and then nothing is placed and no part file is left.
fn copy_file(
    job: &Job,
    open: impl FnOnce() -> WriteResult<fs::File>,
    dest_dir_raw: &str,
    name: &str,
    on_conflict: OnConflict,
    cancel: &AtomicBool,
    remaining: Option<&mut u64>,
) -> WriteResult<write::Placed> {
    let up = write::prepare_upload(
        &job.ctx,
        dest_dir_raw,
        name,
        on_conflict,
        Preconditions::default(),
    )?;
    stage_file(job, up, open, cancel, remaining)?.place(&job.ctx)
}

/// Writes the source into the part file of `up`.
fn stage_file(
    job: &Job,
    up: write::UploadTarget,
    open: impl FnOnce() -> WriteResult<fs::File>,
    cancel: &AtomicBool,
    mut remaining: Option<&mut u64>,
) -> WriteResult<Staged> {
    let (ctx, max) = (&job.ctx, job.max_upload);
    let mut input = open()?;
    let len = input.metadata()?.len();
    let budget = remaining.as_deref().copied().unwrap_or(u64::MAX);
    if len > budget {
        return Err(WriteError::Conflict(COPY_BYTES_EXCEEDED));
    }
    if let Some(left) = remaining.as_deref_mut() {
        *left -= len;
    }
    check_size(len, max)?;
    // The part file starts private when a mode will be set on it, as an upload's does.
    let private = ctx.upload_mode.is_some();
    let mut out = write::open_part(ctx, &up, private)?;
    let guard = PartGuard::new(ctx, &up);
    // One byte past the limit tells a file that grew while it was copied.
    let limit = budget.min(max.unwrap_or(u64::MAX)).saturating_add(1);
    let written = copy_bytes(&mut input, &mut out, limit, cancel)?;
    if written > budget {
        return Err(WriteError::Conflict(COPY_BYTES_EXCEEDED));
    }
    if let Some(left) = remaining {
        *left -= written.saturating_sub(len);
    }
    if max.is_some_and(|m| written > m) {
        return Err(WriteError::TooLarge);
    }
    if !private {
        out.sync_all()?;
    }
    // Flushing a large file takes a while, so look once more before it is placed.
    stop_if(cancel)?;
    Ok(Staged { up, out, guard })
}

/// Copies at most `limit` bytes of `input` into `out`, looking for a cancel between chunks. Each
/// chunk is an `io::copy` from one file to the other, so the kernel still does the copying
/// (`copy_file_range` on Linux, which shares the blocks where the filesystem can).
fn copy_bytes(
    input: &mut fs::File,
    out: &mut fs::File,
    limit: u64,
    cancel: &AtomicBool,
) -> WriteResult<u64> {
    let mut written = 0;
    loop {
        stop_if(cancel)?;
        let chunk = COPY_CHUNK.min(limit - written);
        let copied = io::copy(&mut (&mut *input).take(chunk), out)?;
        written += copied;
        if copied < chunk || written == limit {
            return Ok(written);
        }
    }
}

fn stop_if(cancel: &AtomicBool) -> WriteResult<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(WriteError::Conflict(CANCELLED));
    }
    Ok(())
}

/// The file is no larger than `max`.
fn check_size(len: u64, max: Option<u64>) -> WriteResult<()> {
    if max.is_some_and(|m| len > m) {
        return Err(WriteError::TooLarge);
    }
    Ok(())
}

/// The folder a walked source folder's files are opened in.
#[cfg(unix)]
type Held = Folder;
#[cfg(windows)]
type Held = fs::File;
#[cfg(not(any(unix, windows)))]
type Held = ();

/// Opens `dir` at its real place under the root without following a link on the way: a link or
/// a folder that is gone is an error.
#[cfg(unix)]
fn hold(ctx: &Ctx, dir: &Dir) -> WriteResult<Held> {
    let real = ctx.fs_path(&dir.real)?;
    Folder::open(ctx.base(&real)?, &real)
}

#[cfg(windows)]
fn hold(_: &Ctx, dir: &Dir) -> WriteResult<Held> {
    Ok(crate::opened::pinned_dir(&dir.fs)?)
}

#[cfg(not(any(unix, windows)))]
fn hold(_: &Ctx, _: &Dir) -> WriteResult<Held> {
    Ok(())
}

/// Opens the regular file the copy was asked for, which is not a link: its folder is opened
/// without following a link and the file is opened in it.
#[cfg(unix)]
fn open_source(
    ctx: &Ctx,
    src: &Source,
    source_meta: Option<&fs::Metadata>,
) -> WriteResult<fs::File> {
    let path = ctx.fs_path(&src.real)?;
    let (folder, name) = Folder::open_parent(ctx.base(&path)?, &path)?;
    let expected = source_meta.map(write::Stat::from);
    open_in(&folder, name, &path, expected.as_ref(), false)
}

/// Opens a file the walk listed as a regular file, in the folder it was listed in. A link or a
/// missing entry means it changed.
#[cfg(unix)]
fn open_walked_source(held: &Held, dir: &Dir, child: &Child) -> WriteResult<fs::File> {
    open_in(
        held,
        OsStr::new(&child.name),
        &dir.fs.join(&child.name),
        Some(&child.stat),
        true,
    )
}

/// Opens `name` in `folder` as a regular file that is not a link, and is still the entry that
/// was looked at.
#[cfg(unix)]
fn open_in(
    folder: &Folder,
    name: &OsStr,
    path: &Path,
    expected: Option<&write::Stat>,
    walked: bool,
) -> WriteResult<fs::File> {
    let changed = || WriteError::Conflict(CHANGED);
    let before = match folder.lstat(name) {
        Err(e) if walked && e.kind() == io::ErrorKind::NotFound => return Err(changed()),
        result => result?,
    };
    if before.is_symlink() {
        return Err(if walked {
            changed()
        } else {
            WriteError::Forbidden("COPY never follows symlinks")
        });
    }
    if !before.is_file() || expected.is_some_and(|stat| !before.same_entry(stat)) {
        return Err(changed());
    }
    // Check the location on the read open itself. The held folder supplies the expected
    // entry, but it can have been renamed since it was opened.
    let opened = match crate::opened::file(path) {
        Ok(opened) => opened,
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => return Err(changed()),
        Err(e) if walked && e.kind() == io::ErrorKind::NotFound => return Err(changed()),
        Err(e) => return Err(e.into()),
    };
    if !write::Stat::from(&opened.meta).same_entry(&before) {
        return Err(changed());
    }
    Ok(opened.file)
}

/// Open the checked canonical location using the same handle validation as raw reads.
#[cfg(not(unix))]
fn open_source(_: &Ctx, src: &Source, _: Option<&fs::Metadata>) -> WriteResult<fs::File> {
    open_path(&src.fs, false)
}

#[cfg(not(unix))]
fn open_walked_source(_: &Held, dir: &Dir, child: &Child) -> WriteResult<fs::File> {
    open_path(&dir.fs.join(&child.name), true)
}

#[cfg(not(unix))]
fn open_path(path: &Path, walked: bool) -> WriteResult<fs::File> {
    match crate::opened::file(path) {
        Ok(opened) => Ok(opened.file),
        Err(e)
            if e.kind() == io::ErrorKind::InvalidInput
                || (walked && e.kind() == io::ErrorKind::NotFound) =>
        {
            Err(WriteError::Conflict(CHANGED))
        }
        Err(e) => Err(e.into()),
    }
}

/// [`OnTaken::Conflict`]'s refusal.
pub(crate) const NAME_TAKEN: &str = "the name is taken in the destination";
/// The destination is the source or inside it, or (when replacing) holds it.
pub(crate) const CONTAINS: &str = "the destination and the source contain one another";
/// The tree is over [`Limits::max_entries`].
pub(crate) const TOO_MANY_ENTRIES: &str = "the folder holds too many entries to copy";
/// The tree is over [`Limits::max_bytes`].
pub(crate) const COPY_BYTES_EXCEEDED: &str = "the folder holds too many bytes to copy";
const CHANGED: &str = "the source changed while it was being copied";
const UNREADABLE: &str = "the folder can't be read";
const LINK_SKIPPED: &str = "symlinks are not copied";
const SIZE_LIMIT: &str = "the copy reached its size limit";
const CANCELLED: &str = "the request was cancelled";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::{Access, Caller, Ops};
    use crate::names::{NameFilter, is_upload_temp};
    use crate::roots::Roots;
    use crate::safe_path::Root;

    fn ctx_for(dir: &Path) -> Ctx {
        Ctx {
            roots: Arc::new(Roots::single(Root::new(dir).unwrap())),
            target_locks: Arc::default(),
            partials: Arc::default(),
            body_idle_timeout: crate::server::BODY_IDLE_TIMEOUT,
            access: Arc::new(Access::from_flags(Ops::WRITE, &[], false)),
            caller: Caller::Anonymous,
            names: Arc::new(NameFilter::new(true, &[]).unwrap()),
            show_dir: true,
            follow_external: false,
            mimetypes: None,
            upload_mode: None,
            sibling_exts: Vec::new(),
            webdav: true,
            trash: false,
        }
    }

    fn put(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    /// A copy of `/src` to `/dst`, both at the root.
    fn job(ctx: Ctx, limits: Limits) -> Job {
        let fs = ctx.canon().join("src");
        Job {
            src: Source {
                fs,
                real: PathBuf::from("src"),
                asked: PathBuf::from("src"),
                is_dir: true,
            },
            ctx,
            dest_parent: "/".into(),
            dest_name: "dst".into(),
            dest_rest: "/dst".into(),
            deep: true,
            on_taken: OnTaken::Replace,
            max_upload: None,
            limits,
            skip_probes: true,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    fn read(root: &Path, rel: &str) -> String {
        fs::read_to_string(root.join(rel)).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_destination_under_a_closed_link_is_a_refusal_unless_replacing() {
        use crate::access::{Grants, Rule};

        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "a");
        fs::create_dir(tmp.path().join("closed")).unwrap();
        std::os::unix::fs::symlink("closed", tmp.path().join("link")).unwrap();
        let mut ctx = ctx_for(tmp.path());
        let rule = |folder: &str, ops| Rule {
            folder: PathBuf::from(folder),
            grants: Grants::anyone(ops),
        };
        ctx.access = Arc::new(Access::from_rules(vec![
            rule("", Ops::ALL),
            rule("closed", Ops::READ),
        ]));
        for (on_taken, refused) in [
            (OnTaken::Conflict, true),
            (OnTaken::Number, true),
            (OnTaken::Refuse, false),
        ] {
            let mut job = job(ctx.clone(), Limits::default());
            job.on_taken = on_taken;
            job.dest_parent = "/link/missing".into();
            let e = copy(&job).unwrap_err();
            let as_expected = if refused {
                matches!(&e, WriteError::Denied { op: Op::Mkdir, folder } if folder == "/link/missing/")
            } else {
                matches!(e, WriteError::Path(safe_path::PathError::NotFound))
            };
            assert!(as_expected, "{on_taken:?}: {e:?}");
        }
    }

    #[test]
    fn preflight_refuses_reserved_root_names_regardless_of_ascii_case() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ctx = ctx_for(tmp.path());
        fs::create_dir(tmp.path().join("nested")).unwrap();

        for op in [Op::Mkdir, Op::Upload] {
            for name in ["DaV", "__SeRv"] {
                assert!(
                    matches!(
                        preflight(&ctx, op, "/", name),
                        Err(WriteError::Forbidden("that name is reserved for serv"))
                    ),
                    "{op:?} should refuse the root name {name}"
                );
                assert!(preflight(&ctx, op, "/nested", name).is_ok());
            }
        }

        ctx.webdav = false;
        assert!(preflight(&ctx, Op::Mkdir, "/", "DaV").is_ok());
    }

    #[test]
    fn a_tree_is_copied_and_the_source_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "a");
        put(tmp.path(), "src/d/e/b.txt", "b");
        fs::create_dir_all(tmp.path().join("src/empty")).unwrap();
        let out = copy(&job(ctx_for(tmp.path()), Limits::default())).unwrap();
        assert!(out.failures.is_empty() && !out.replaced);
        assert_eq!(out.dest_rel, "/dst");
        assert_eq!(read(tmp.path(), "dst/a.txt"), "a");
        assert_eq!(read(tmp.path(), "dst/d/e/b.txt"), "b");
        assert!(tmp.path().join("dst/empty").is_dir());
        assert_eq!(read(tmp.path(), "src/d/e/b.txt"), "b");
    }

    #[test]
    fn hidden_and_probe_names_are_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/keep.txt", "k");
        put(tmp.path(), "src/.DS_Store", "x");
        put(tmp.path(), "src/._keep.txt", "x");
        put(tmp.path(), "src/secret.log", "x");
        put(tmp.path(), "src/d/.Trashes/x", "x");
        let mut ctx = ctx_for(tmp.path());
        ctx.names = Arc::new(NameFilter::new(true, &["*.log".parse().unwrap()]).unwrap());
        let out = copy(&job(ctx, Limits::default())).unwrap();
        assert!(out.failures.is_empty());
        assert!(tmp.path().join("dst/keep.txt").is_file());
        for gone in [
            "dst/.DS_Store",
            "dst/._keep.txt",
            "dst/secret.log",
            "dst/d/.Trashes",
        ] {
            assert!(!tmp.path().join(gone).exists(), "{gone}");
        }
    }

    #[test]
    fn a_shallow_copy_makes_the_folder_only() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "a");
        let mut j = job(ctx_for(tmp.path()), Limits::default());
        j.deep = false;
        copy(&j).unwrap();
        assert!(tmp.path().join("dst").is_dir());
        assert!(!tmp.path().join("dst/a.txt").exists());
    }

    #[test]
    fn a_tree_over_the_entry_cap_copies_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        for n in 0..5 {
            put(tmp.path(), &format!("src/d/{n}.txt"), "x");
        }
        let limits = Limits {
            max_entries: 6,
            ..Limits::default()
        };
        // The folder, `d` and five files: seven entries.
        let err = copy(&job(ctx_for(tmp.path()), limits)).unwrap_err();
        assert!(matches!(err, WriteError::Forbidden(_)), "{err:?}");
        assert!(!tmp.path().join("dst").exists());
        // Exactly at the cap is fine.
        let limits = Limits {
            max_entries: 7,
            ..Limits::default()
        };
        copy(&job(ctx_for(tmp.path()), limits)).unwrap();
        assert!(tmp.path().join("dst/d/4.txt").is_file());
    }

    #[test]
    fn a_tree_over_the_byte_cap_keeps_the_destination() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a", "abc");
        put(tmp.path(), "src/d/b", "def");
        put(tmp.path(), "dst/old", "old");
        let mut j = job(
            ctx_for(tmp.path()),
            Limits {
                max_bytes: 5,
                ..Limits::default()
            },
        );
        let err = copy(&j).unwrap_err();
        assert_eq!(status_of(&err), StatusCode::INSUFFICIENT_STORAGE);
        assert_eq!(read(tmp.path(), "dst/old"), "old");
        j.limits.max_bytes = 6;
        #[cfg(unix)]
        {
            assert!(copy(&j).unwrap().failures.is_empty());
            assert_eq!(read(tmp.path(), "dst/d/b"), "def");
        }
        // Replacing a folder needs recursive deletion, which is refused off Unix.
        #[cfg(not(unix))]
        assert_recursive_delete_refused(&j, tmp.path(), "dst/old", "old");
    }

    #[test]
    fn the_walk_stops_when_it_grew_past_the_byte_cap() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a", "abc");
        put(tmp.path(), "src/b", "def");
        fs::create_dir(tmp.path().join("dst")).unwrap();
        let j = job(
            ctx_for(tmp.path()),
            Limits {
                max_bytes: 5,
                ..Limits::default()
            },
        );
        let top = Dir {
            fs: j.src.fs.clone(),
            real: "src".into(),
            asked: "src".into(),
            dest_raw: "/dst".into(),
            dest_rel: "/dst".into(),
        };
        let mut tally = Tally::default();
        assert!(walk(&j, top, &mut tally), "a tree past a limit stops");
        let failures = tally.failures;
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].status, StatusCode::INSUFFICIENT_STORAGE);
        assert_eq!(failures[0].message, SIZE_LIMIT);
        assert!(failures[0].rel.starts_with("/src/"));
        assert_eq!(fs::read_dir(tmp.path().join("dst")).unwrap().count(), 1);
    }

    /// The walk's view of `/src` (or `rel` below it): the folder, held, and its `Dir`.
    #[cfg(unix)]
    fn held_dir(ctx: &Ctx, rel: &str) -> (Held, Dir) {
        let dir = Dir {
            fs: ctx.canon().join(rel),
            real: PathBuf::from(rel),
            asked: PathBuf::from(rel),
            dest_raw: "/dst".into(),
            dest_rel: "/dst".into(),
        };
        (hold(ctx, &dir).unwrap(), dir)
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn both_copy_routes_refuse_a_file_that_left_its_checked_location() {
        use axum::body::Body;
        use axum::http::Request;
        use base64::Engine;
        use tower::ServiceExt;

        for (dav, recursive) in [(false, false), (false, true), (true, false), (true, true)] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            put(&root, "src/nested/a.txt", "a");
            put(&root, "src/b.txt", "b");
            fs::create_dir(root.join("out")).unwrap();
            let mut config = crate::config::Config::for_root(&root);
            config.cache_dir = root.join("cache");
            config.write = true;
            config.webdav = true;
            config.auth = vec!["alice:pw".into()];
            let app = crate::app(AppState::new(config, None).unwrap());

            let file = root.join("src/nested/a.txt");
            let moved = root.join("moved.txt");
            let from = file.clone();
            let to = moved.clone();
            crate::opened::hook::before_open(&file, move || fs::rename(from, to).unwrap());
            let path = if recursive {
                "/src/"
            } else {
                "/src/nested/a.txt"
            };
            let (request, body) = if dav {
                (
                    Request::builder()
                        .method("COPY")
                        .uri(format!("/dav{path}"))
                        .header("Destination", "/dav/out/copied"),
                    Body::empty(),
                )
            } else {
                (
                    Request::post("/__serv/api/fs/copy")
                        .header("X-Serv-Write", "1")
                        .header("content-type", "application/json"),
                    Body::from(
                        serde_json::json!({
                            "path": path, "dest": "/out/", "newName": "copied"
                        })
                        .to_string(),
                    ),
                )
            };
            let credentials = base64::engine::general_purpose::STANDARD.encode("alice:pw");
            let response = app
                .oneshot(
                    request
                        .header("Host", "localhost")
                        .header("Authorization", format!("Basic {credentials}"))
                        .body(body)
                        .unwrap(),
                )
                .await
                .unwrap();
            if recursive {
                assert_eq!(response.status(), StatusCode::MULTI_STATUS);
                assert_eq!(read(&root, "out/copied/b.txt"), "b");
                assert!(!root.join("out/copied/nested/a.txt").exists());
            } else {
                let expected = if dav {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::NOT_FOUND
                };
                assert_eq!(response.status(), expected);
                assert!(!root.join("out/copied").exists());
            }
            assert_eq!(fs::read_to_string(moved).unwrap(), "a");
        }
    }

    #[cfg(windows)]
    #[test]
    fn copy_validates_the_exact_location_of_its_open_handle() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/Readme.txt", "checked");
        let context = ctx_for(tmp.path());
        let real = context.canon().join("src/Readme.txt");
        assert!(open_path(&real, false).is_ok());
        let alternative = real.with_file_name("README.TXT");
        assert_eq!(fs::read_to_string(&alternative).unwrap(), "checked");
        assert!(matches!(
            open_path(&alternative, false),
            Err(WriteError::Path(safe_path::PathError::NotFound))
        ));
        assert!(matches!(
            open_path(&alternative, true),
            Err(WriteError::Conflict(CHANGED))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn copy_checks_the_resolved_file_identity_before_open() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "checked");
        fs::create_dir(tmp.path().join("dst")).unwrap();
        let job = job_of(
            ctx_for(tmp.path()),
            "src/a.txt",
            "dst",
            "copy.txt",
            OnTaken::Conflict,
        );
        let meta = fs::metadata(&job.src.fs).unwrap();
        fs::rename(&job.src.fs, tmp.path().join("moved.txt")).unwrap();
        put(tmp.path(), "src/a.txt", "replacement");

        assert!(matches!(
            copy_checked(&job, &meta),
            Err(WriteError::Conflict(CHANGED))
        ));
        assert!(!tmp.path().join("dst/copy.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn copy_checks_the_listed_file_identity() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "checked");
        let ctx = ctx_for(tmp.path());
        let (held, dir) = held_dir(&ctx, "src");
        let kids = children(&ctx, &dir, false).unwrap();
        fs::rename(dir.fs.join("a.txt"), tmp.path().join("moved.txt")).unwrap();
        put(tmp.path(), "src/a.txt", "replacement");
        assert!(matches!(
            open_walked_source(&held, &dir, &kids[0]),
            Err(WriteError::Conflict(CHANGED))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_source_path_replaced_with_a_symlink_fails_recheck() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a", "abc");
        let ctx = ctx_for(tmp.path());
        let (held, dir) = held_dir(&ctx, "src");
        let kids = children(&ctx, &dir, true).unwrap();
        assert!(open_walked_source(&held, &dir, &kids[0]).is_ok());
        let path = dir.fs.join("a");
        fs::rename(&path, dir.fs.join("b")).unwrap();
        symlink("b", &path).unwrap();
        assert!(matches!(
            open_walked_source(&held, &dir, &kids[0]),
            Err(WriteError::Conflict(CHANGED))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_source_file_swapped_for_a_link_between_listing_and_open_is_not_copied() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a", "abc");
        put(tmp.path(), "outside/secret", "secret");
        let ctx = ctx_for(tmp.path());
        let (held, dir) = held_dir(&ctx, "src");
        let kids = children(&ctx, &dir, true).unwrap();
        assert_eq!((kids.len(), kids[0].kind), (1, Kind::File));
        let path = dir.fs.join("a");
        fs::remove_file(&path).unwrap();
        symlink("../outside/secret", &path).unwrap();
        assert!(matches!(
            open_walked_source(&held, &dir, &kids[0]),
            Err(WriteError::Conflict(CHANGED))
        ));
        // The same swap for the one file a copy was asked for is refused, not followed.
        let src = Source {
            fs: path,
            real: PathBuf::from("src/a"),
            asked: PathBuf::from("src/a"),
            is_dir: false,
        };
        assert!(matches!(
            open_source(&ctx, &src, None),
            Err(WriteError::Forbidden(_))
        ));
        assert_eq!(read(tmp.path(), "outside/secret"), "secret");
    }

    #[cfg(unix)]
    #[test]
    fn a_walked_file_swapped_for_a_link_after_listing_fails_alone() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "a");
        put(tmp.path(), "outside/secret", "secret");
        let j = job(ctx_for(tmp.path()), Limits::default());
        fs::create_dir(tmp.path().join("dst")).unwrap();
        let top = held_dir(&j.ctx, "src").1;
        // The walk holds `src` (the first open), lists it, and opens the destination's folder
        // for the file (the second). The swap comes there: after the listing, before the open.
        let root = tmp.path().to_path_buf();
        write::BEFORE_OPEN.set(Some(Box::new(move |_| {
            write::BEFORE_OPEN.set(Some(Box::new(move |_| {
                fs::remove_file(root.join("src/a.txt")).unwrap();
                symlink("../outside/secret", root.join("src/a.txt")).unwrap();
            })));
        })));
        let mut tally = Tally::default();
        walk(&j, top, &mut tally);
        let failures = tally.failures;
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].rel, "/src/a.txt");
        assert_eq!(failures[0].status, StatusCode::CONFLICT);
        assert_eq!(failures[0].message, CHANGED);
        assert!(!tmp.path().join("dst/a.txt").exists());
        assert_eq!(read(tmp.path(), "outside/secret"), "secret");
    }

    #[cfg(unix)]
    #[test]
    fn a_source_folder_moved_away_with_a_link_in_its_place_is_a_failed_entry() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/d/a.txt", "a");
        put(tmp.path(), "outside/a.txt", "outside");
        let j = job(ctx_for(tmp.path()), Limits::default());
        fs::create_dir(tmp.path().join("dst")).unwrap();
        let top = Dir {
            fs: j.src.fs.join("d"),
            real: "src/d".into(),
            asked: "src/d".into(),
            dest_raw: "/dst".into(),
            dest_rel: "/dst".into(),
        };
        // The link appears after the walk's check of the folder, as it is opened.
        let root = tmp.path().to_path_buf();
        write::BEFORE_OPEN.set(Some(Box::new(move |_| {
            fs::rename(root.join("src/d"), root.join("src/gone")).unwrap();
            symlink("../outside", root.join("src/d")).unwrap();
        })));
        let mut tally = Tally::default();
        walk(&j, top, &mut tally);
        let failures = tally.failures;
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].status, StatusCode::FORBIDDEN);
        assert_eq!(failures[0].message, CHANGED);
        assert!(failures[0].is_dir);
        assert!(!tmp.path().join("dst/a.txt").exists());
        assert_eq!(read(tmp.path(), "outside/a.txt"), "outside");
    }

    #[test]
    fn count_tree_stops_at_the_cap() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a", "x");
        put(tmp.path(), "src/b/c", "x");
        let ctx = ctx_for(tmp.path());
        let j = job(ctx, Limits::default());
        let top = Dir {
            fs: j.src.fs.clone(),
            real: "src".into(),
            asked: "src".into(),
            dest_raw: "/dst".into(),
            dest_rel: "/dst".into(),
        };
        let count = |max_entries, cancel| {
            count_tree(
                &j.ctx,
                &top,
                Limits {
                    max_entries,
                    ..Limits::default()
                },
                true,
                cancel,
            )
        };
        let none = AtomicBool::new(false);
        assert_eq!(count(10, &none), Counted::Within);
        assert_eq!(count(4, &none), Counted::Within);
        assert_eq!(count(3, &none), Counted::TooMany);
        let gone = AtomicBool::new(true);
        assert_eq!(count(10, &gone), Counted::Cancelled);
    }

    #[test]
    fn a_cancelled_copy_leaves_the_destination_alone() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "a");
        put(tmp.path(), "dst/old.txt", "old");
        let j = job(ctx_for(tmp.path()), Limits::default());
        j.cancel.store(true, Ordering::Relaxed);
        copy(&j).unwrap_err();
        assert_eq!(read(tmp.path(), "dst/old.txt"), "old");
        assert!(!tmp.path().join("dst/a.txt").exists());
    }

    #[test]
    fn a_cancelled_file_copy_places_nothing_and_leaves_no_part() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src", "new");
        put(tmp.path(), "dst", "old");
        let mut j = job(ctx_for(tmp.path()), Limits::default());
        j.src.is_dir = false;
        j.cancel.store(true, Ordering::Relaxed);
        let names = || {
            let mut names: Vec<_> = fs::read_dir(tmp.path())
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            names.sort();
            names
        };
        // Over an existing file, then to a free name.
        let err = copy(&j).unwrap_err();
        assert!(matches!(err, WriteError::Conflict(CANCELLED)), "{err:?}");
        assert_eq!(read(tmp.path(), "dst"), "old");
        assert_eq!(names(), ["dst", "src"]);
        fs::remove_file(tmp.path().join("dst")).unwrap();
        copy(&j).unwrap_err();
        assert_eq!(names(), ["src"]);
    }

    /// The names at the root: a part file left behind would be among them.
    fn root_names(root: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[cfg(unix)]
    #[test]
    fn a_cancel_after_a_folder_is_removed_still_leaves_the_file_there() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src", "new");
        put(tmp.path(), "dst/keep.txt", "keep");
        let mut j = job(ctx_for(tmp.path()), Limits::default());
        j.src.is_dir = false;
        // The client goes away just as the folder has been removed.
        let out = copy_with(&j, None, || j.cancel.store(true, Ordering::Relaxed)).unwrap();
        assert!(out.replaced);
        assert_eq!(read(tmp.path(), "dst"), "new");
        assert_eq!(root_names(tmp.path()), ["dst", "src"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_cancel_after_a_link_is_removed_still_leaves_the_file_there() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src", "new");
        put(tmp.path(), "linked", "old");
        std::os::unix::fs::symlink("linked", tmp.path().join("dst")).unwrap();
        let mut j = job(ctx_for(tmp.path()), Limits::default());
        j.src.is_dir = false;
        copy_with(&j, None, || j.cancel.store(true, Ordering::Relaxed)).unwrap();
        assert!(
            fs::symlink_metadata(tmp.path().join("dst"))
                .unwrap()
                .is_file()
        );
        assert_eq!(read(tmp.path(), "dst"), "new");
        assert_eq!(read(tmp.path(), "linked"), "old");
        assert_eq!(root_names(tmp.path()), ["dst", "linked", "src"]);
    }

    #[test]
    fn a_cancelled_file_copy_keeps_the_folder_it_would_replace() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src", "new");
        put(tmp.path(), "dst/keep.txt", "keep");
        let mut j = job(ctx_for(tmp.path()), Limits::default());
        j.src.is_dir = false;
        j.cancel.store(true, Ordering::Relaxed);
        let err = copy(&j).unwrap_err();
        assert!(matches!(err, WriteError::Conflict(CANCELLED)), "{err:?}");
        assert_eq!(read(tmp.path(), "dst/keep.txt"), "keep");
        assert_eq!(root_names(tmp.path()), ["dst", "src"]);
    }

    #[test]
    fn a_file_that_cant_be_copied_doesnt_remove_the_folder_it_would_replace() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src", "way too long");
        put(tmp.path(), "dst/keep.txt", "keep");
        let mut j = job(ctx_for(tmp.path()), Limits::default());
        j.src.is_dir = false;
        j.max_upload = Some(5);
        let err = copy(&j).unwrap_err();
        assert!(matches!(err, WriteError::TooLarge), "{err:?}");
        assert_eq!(read(tmp.path(), "dst/keep.txt"), "keep");
        // The source vanishing is the same.
        fs::remove_file(tmp.path().join("src")).unwrap();
        j.max_upload = None;
        copy(&j).unwrap_err();
        assert_eq!(read(tmp.path(), "dst/keep.txt"), "keep");
    }

    #[test]
    fn the_walk_stops_when_it_grew_past_the_cap() {
        let tmp = tempfile::tempdir().unwrap();
        for n in 0..4 {
            put(tmp.path(), &format!("src/{n}.txt"), "x");
        }
        // Counted with room to spare, then walked with less: what a tree that grew meanwhile
        // looks like to the walk.
        let j = job(
            ctx_for(tmp.path()),
            Limits {
                max_entries: 3,
                ..Limits::default()
            },
        );
        fs::create_dir(tmp.path().join("dst")).unwrap();
        let top = Dir {
            fs: j.src.fs.clone(),
            real: "src".into(),
            asked: "src".into(),
            dest_raw: "/dst".into(),
            dest_rel: "/dst".into(),
        };
        let mut tally = Tally::default();
        assert!(walk(&j, top, &mut tally), "a tree past a limit stops");
        let failures = tally.failures;
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].status, StatusCode::INSUFFICIENT_STORAGE);
        assert_eq!(failures[0].message, SIZE_LIMIT);
        assert!(failures[0].rel.starts_with("/src/"), "{failures:?}");
    }

    #[cfg(unix)]
    #[test]
    fn links_are_failed_entries_and_never_followed() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "a");
        put(tmp.path(), "outside/secret.txt", "s");
        symlink("../outside", tmp.path().join("src/dirlink")).unwrap();
        symlink("a.txt", tmp.path().join("src/filelink")).unwrap();
        symlink("missing", tmp.path().join("src/broken")).unwrap();
        let out = copy(&job(ctx_for(tmp.path()), Limits::default())).unwrap();
        let mut rels: Vec<_> = out.failures.iter().map(|f| f.rel.as_str()).collect();
        rels.sort();
        // The broken link isn't listed anywhere, so it isn't an entry either.
        assert_eq!(rels, ["/src/dirlink", "/src/filelink"]);
        assert!(out.failures.iter().all(|f| f.message == LINK_SKIPPED));
        assert!(!out.stopped);
        assert_eq!((out.copied_files, out.copied_dirs), (1, 1));
        assert!(
            out.failures
                .iter()
                .all(|f| f.status == StatusCode::FORBIDDEN)
        );
        assert_eq!(read(tmp.path(), "dst/a.txt"), "a");
        assert!(!tmp.path().join("dst/dirlink").exists());
        assert!(!tmp.path().join("dst/filelink").exists());
        assert_eq!(read(tmp.path(), "outside/secret.txt"), "s");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_swapped_for_a_link_is_not_walked() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/d/a.txt", "a");
        put(tmp.path(), "outside/secret.txt", "s");
        let j = job(ctx_for(tmp.path()), Limits::default());
        fs::create_dir(tmp.path().join("dst")).unwrap();
        // `d` was listed as a folder; before it is walked it becomes a link out of the root.
        let swapped = Dir {
            fs: j.src.fs.join("d"),
            real: "src/d".into(),
            asked: "src/d".into(),
            dest_raw: "/dst".into(),
            dest_rel: "/dst".into(),
        };
        assert!(is_at_real(&j.ctx, &swapped));
        fs::remove_dir_all(tmp.path().join("src/d")).unwrap();
        symlink("../outside", tmp.path().join("src/d")).unwrap();
        assert!(!is_at_real(&j.ctx, &swapped));
        let mut tally = Tally::default();
        walk(&j, swapped, &mut tally);
        let failures = tally.failures;
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].status, StatusCode::FORBIDDEN);
        assert_eq!(failures[0].message, CHANGED);
        assert!(!tmp.path().join("dst/secret.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn collecting_failures_stops_at_the_limit() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "a");
        for n in 0..10 {
            symlink("a.txt", tmp.path().join(format!("src/l{n}"))).unwrap();
        }
        let limits = Limits {
            max_failures: 3,
            ..Limits::default()
        };
        let out = copy(&job(ctx_for(tmp.path()), limits)).unwrap();
        assert_eq!(out.failures.len(), 3);
        assert!(out.stopped);
    }

    #[test]
    fn a_file_over_the_upload_limit_fails_alone() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/small.txt", "ok");
        put(tmp.path(), "src/big.txt", "way too long");
        let mut j = job(ctx_for(tmp.path()), Limits::default());
        j.max_upload = Some(5);
        let out = copy(&j).unwrap();
        assert_eq!(out.failures.len(), 1);
        assert_eq!(out.failures[0].rel, "/dst/big.txt");
        assert_eq!(out.failures[0].status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(
            out.failures[0].message,
            "the file is larger than --max-upload"
        );
        assert!(!out.stopped);
        assert_eq!((out.copied_files, out.copied_dirs), (1, 1));
        assert_eq!(read(tmp.path(), "dst/small.txt"), "ok");
        assert!(!tmp.path().join("dst/big.txt").exists());
        // No part file is left behind.
        let leftovers: Vec<_> = fs::read_dir(tmp.path().join("dst"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| is_upload_temp(n))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn replacing_follows_overwrite_and_leaves_the_source_whole() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "new");
        put(tmp.path(), "dst/old.txt", "old");
        let mut j = job(ctx_for(tmp.path()), Limits::default());
        j.on_taken = OnTaken::Refuse;
        let err = copy(&j).unwrap_err();
        assert!(matches!(err, WriteError::Precondition), "{err:?}");
        assert_eq!(read(tmp.path(), "dst/old.txt"), "old");
        j.on_taken = OnTaken::Replace;
        #[cfg(unix)]
        {
            let out = copy(&j).unwrap();
            assert!(out.replaced);
            assert!(!tmp.path().join("dst/old.txt").exists());
            assert_eq!(read(tmp.path(), "dst/a.txt"), "new");
        }
        // Replacing a folder needs recursive deletion, which is refused off Unix.
        #[cfg(not(unix))]
        assert_recursive_delete_refused(&j, tmp.path(), "dst/old.txt", "old");
    }

    /// Off Unix, a COPY over an existing folder is a 409 that leaves the folder as it was.
    #[cfg(not(unix))]
    fn assert_recursive_delete_refused(j: &Job, root: &Path, kept: &str, body: &str) {
        let err = copy(j).unwrap_err();
        assert!(
            matches!(
                err,
                WriteError::Conflict("recursive folder deletion is unavailable on this platform")
            ),
            "{err:?}"
        );
        assert_eq!(status_of(&err), StatusCode::CONFLICT);
        assert_eq!(read(root, kept), body);
        let leftovers: Vec<_> = fs::read_dir(root.join("dst"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| is_upload_temp(n))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn replacing_needs_delete_before_anything_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "new");
        put(tmp.path(), "dst/old.txt", "old");
        let mut ctx = ctx_for(tmp.path());
        ctx.access = Arc::new(Access::from_flags(
            Ops::READ.with(Op::Upload).with(Op::Mkdir),
            &[],
            false,
        ));
        let err = copy(&job(ctx, Limits::default())).unwrap_err();
        assert!(
            matches!(err, WriteError::Denied { op: Op::Delete, .. }),
            "{err:?}"
        );
        assert_eq!(read(tmp.path(), "dst/old.txt"), "old");
    }

    #[test]
    fn the_destination_may_not_hold_or_sit_in_the_source() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "a");
        let mut j = job(ctx_for(tmp.path()), Limits::default());
        j.dest_parent = "/src".into();
        j.dest_name = "in".into();
        j.dest_rest = "/src/in".into();
        let err = copy(&j).unwrap_err();
        assert!(matches!(err, WriteError::Forbidden(_)), "{err:?}");
        assert!(!tmp.path().join("src/in").exists());
    }

    #[test]
    fn a_missing_destination_parent_is_an_error_of_the_top_entry() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "a");
        let mut j = job(ctx_for(tmp.path()), Limits::default());
        j.dest_parent = "/nope".into();
        let err = copy(&j).unwrap_err();
        assert!(
            matches!(err, WriteError::Path(safe_path::PathError::NotFound)),
            "{err:?}"
        );
    }

    #[test]
    fn a_single_file_copies_over_a_file_only_with_overwrite() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src", "content");
        put(tmp.path(), "dst", "old");
        let mut j = job(ctx_for(tmp.path()), Limits::default());
        j.src.is_dir = false;
        let out = copy(&j).unwrap();
        assert!(out.replaced && !out.is_dir);
        assert_eq!(read(tmp.path(), "dst"), "content");
        assert_eq!(read(tmp.path(), "src"), "content");
    }

    /// Every entry below `root`, with a file's bytes or a link's target: what a copy that
    /// touched nothing leaves as it was.
    fn tree(root: &Path) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for item in fs::read_dir(dir).unwrap() {
                let path = item.unwrap().path();
                let kind = fs::symlink_metadata(&path).unwrap().file_type();
                let what = if kind.is_symlink() {
                    format!("link to {}", fs::read_link(&path).unwrap().display())
                } else if kind.is_dir() {
                    stack.push(path.clone());
                    "folder".into()
                } else {
                    format!("file {}", fs::read_to_string(&path).unwrap())
                };
                out.push((rel_string(path.strip_prefix(root).unwrap()), what));
            }
        }
        out.sort();
        out
    }

    /// A copy of `/{src}` into `/{dest_parent}` as `name`.
    fn job_of(ctx: Ctx, src: &str, dest_parent: &str, name: &str, on_taken: OnTaken) -> Job {
        let mut j = job(ctx, Limits::default());
        // By components: a `/` doesn't separate in the verbatim paths of Windows.
        let rel: PathBuf = Path::new(src).components().collect();
        let fs = j.ctx.canon().join(&rel);
        j.src = Source {
            is_dir: fs.is_dir(),
            fs,
            real: rel.clone(),
            asked: rel,
        };
        j.dest_parent = format!("/{dest_parent}");
        j.dest_name = name.into();
        j.dest_rest = format!("/{dest_parent}/{name}");
        j.on_taken = on_taken;
        j.skip_probes = false;
        j
    }

    /// The name and path of the top entry, and the files and folders made.
    fn placed(out: &Outcome) -> (&str, &str, u64, u64) {
        let entry = out.entry.as_ref().unwrap();
        (&entry.name, &entry.path, out.copied_files, out.copied_dirs)
    }

    #[test]
    fn conflict_leaves_a_taken_name_alone() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "file", "new");
        put(tmp.path(), "folder/a.txt", "new");
        put(tmp.path(), "dst/a-file", "old");
        put(tmp.path(), "dst/a-folder/keep.txt", "old");
        #[cfg(unix)]
        std::os::unix::fs::symlink("a-file", tmp.path().join("dst/a-link")).unwrap();
        #[cfg(unix)]
        let taken = ["a-file", "a-folder", "a-link"];
        #[cfg(not(unix))]
        let taken = ["a-file", "a-folder"];
        let before = tree(tmp.path());
        for src in ["file", "folder"] {
            for name in taken {
                let j = job_of(ctx_for(tmp.path()), src, "dst", name, OnTaken::Conflict);
                let err = copy(&j).unwrap_err();
                assert!(
                    matches!(err, WriteError::Conflict(NAME_TAKEN)),
                    "{src} over {name}: {err:?}"
                );
            }
        }
        // The source itself is a taken name too, not a destination that holds it.
        for src in ["file", "folder"] {
            let j = job_of(ctx_for(tmp.path()), src, "", src, OnTaken::Conflict);
            let err = copy(&j).unwrap_err();
            assert!(matches!(err, WriteError::Conflict(NAME_TAKEN)), "{err:?}");
        }
        assert_eq!(tree(tmp.path()), before);
        let j = job_of(
            ctx_for(tmp.path()),
            "file",
            "dst",
            "free",
            OnTaken::Conflict,
        );
        assert_eq!(placed(&copy(&j).unwrap()), ("free", "/dst/free", 1, 0));
        assert_eq!(read(tmp.path(), "dst/free"), "new");
    }

    #[cfg(unix)]
    #[test]
    fn a_name_taken_during_a_conflict_copy_is_the_same_refusal() {
        for src in ["file", "folder"] {
            let tmp = tempfile::tempdir().unwrap();
            put(tmp.path(), "file", "new");
            put(tmp.path(), "folder/a.txt", "new");
            fs::create_dir(tmp.path().join("dst")).unwrap();
            let j = job_of(ctx_for(tmp.path()), src, "dst", "late", OnTaken::Conflict);
            // The name is looked at (the first open), then taken as the write opens its folder.
            let late = tmp.path().join("dst/late");
            write::BEFORE_OPEN.set(Some(Box::new(move |_| {
                write::BEFORE_OPEN.set(Some(Box::new(move |_| {
                    fs::write(late, "theirs").unwrap();
                })));
            })));
            let err = copy(&j).unwrap_err();
            assert!(matches!(err, WriteError::Conflict(NAME_TAKEN)), "{err:?}");
            assert_eq!(read(tmp.path(), "dst/late"), "theirs");
        }
    }

    #[test]
    fn number_names_a_file_as_an_upload_does() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "d/a.txt", "a");
        let beside = || {
            let j = job_of(
                ctx_for(tmp.path()),
                "d/a.txt",
                "d",
                "a.txt",
                OnTaken::Number,
            );
            copy(&j).unwrap()
        };
        let out = beside();
        assert_eq!(placed(&out), ("a (1).txt", "/d/a (1).txt", 1, 0));
        assert_eq!(out.dest_rel, "/d/a (1).txt");
        assert!(!out.replaced && !out.is_dir && !out.stopped && out.failures.is_empty());
        assert_eq!(placed(&beside()).0, "a (2).txt");
        // A gap is filled.
        fs::remove_file(tmp.path().join("d/a (1).txt")).unwrap();
        assert_eq!(placed(&beside()).0, "a (1).txt");
        for name in ["a.txt", "a (1).txt", "a (2).txt"] {
            assert_eq!(read(tmp.path(), &format!("d/{name}")), "a");
        }
        // A free name needs no number.
        fs::create_dir(tmp.path().join("e")).unwrap();
        let j = job_of(
            ctx_for(tmp.path()),
            "d/a.txt",
            "e",
            "a.txt",
            OnTaken::Number,
        );
        assert_eq!(placed(&copy(&j).unwrap()).0, "a.txt");
    }

    #[test]
    fn number_names_a_folder_at_the_end_and_copies_it_once() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "p/photos/a.txt", "a");
        put(tmp.path(), "p/photos/d/b.txt", "b");
        put(tmp.path(), "p/v1.2/c.txt", "c");
        let beside = |name: &str| {
            let src = format!("p/{name}");
            let j = job_of(ctx_for(tmp.path()), &src, "p", name, OnTaken::Number);
            copy(&j).unwrap()
        };
        let out = beside("photos");
        assert_eq!(placed(&out), ("photos (1)", "/p/photos (1)/", 2, 2));
        assert_eq!(out.dest_rel, "/p/photos (1)");
        assert!(out.is_dir && !out.stopped && out.failures.is_empty());
        // The whole tree, and no copy of the copy inside it.
        assert_eq!(
            tree(&tmp.path().join("p/photos (1)")),
            tree(&tmp.path().join("p/photos"))
        );
        assert_eq!(placed(&beside("photos")).0, "photos (2)");
        fs::remove_dir_all(tmp.path().join("p/photos (1)")).unwrap();
        assert_eq!(placed(&beside("photos")).0, "photos (1)");
        assert_eq!(placed(&beside("v1.2")).0, "v1.2 (1)");
        assert_eq!(read(tmp.path(), "p/v1.2 (1)/c.txt"), "c");
    }

    #[cfg(unix)]
    #[test]
    fn number_steps_around_whatever_holds_a_name() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "a.txt", "a");
        put(tmp.path(), "photos/b.txt", "b");
        put(tmp.path(), "dst/photos", "a file");
        symlink("missing", tmp.path().join("dst/photos (1)")).unwrap();
        put(tmp.path(), "dst/a.txt", "old");
        put(tmp.path(), "dst/a (1).txt/keep", "a folder");
        symlink("missing", tmp.path().join("dst/a (2).txt")).unwrap();
        let before = tree(&tmp.path().join("dst"));

        let j = job_of(
            ctx_for(tmp.path()),
            "photos",
            "dst",
            "photos",
            OnTaken::Number,
        );
        assert_eq!(placed(&copy(&j).unwrap()).0, "photos (2)");
        let j = job_of(
            ctx_for(tmp.path()),
            "a.txt",
            "dst",
            "a.txt",
            OnTaken::Number,
        );
        assert_eq!(placed(&copy(&j).unwrap()).0, "a (3).txt");

        assert_eq!(read(tmp.path(), "dst/photos (2)/b.txt"), "b");
        assert_eq!(read(tmp.path(), "dst/a (3).txt"), "a");
        let after = tree(&tmp.path().join("dst"));
        assert!(before.iter().all(|e| after.contains(e)), "{after:?}");
        assert!(!tmp.path().join("dst/missing").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_name_taken_while_numbering_takes_the_next() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "photos/a.txt", "a");
        fs::create_dir(tmp.path().join("dst")).unwrap();
        let j = job_of(
            ctx_for(tmp.path()),
            "photos",
            "dst",
            "photos",
            OnTaken::Number,
        );
        // `photos` is free when it is looked at (the first open) and taken as `mkdir` runs.
        let late = tmp.path().join("dst/photos");
        write::BEFORE_OPEN.set(Some(Box::new(move |_| {
            write::BEFORE_OPEN.set(Some(Box::new(move |_| {
                fs::create_dir(late).unwrap();
            })));
        })));
        assert_eq!(placed(&copy(&j).unwrap()).0, "photos (1)");
        assert_eq!(
            fs::read_dir(tmp.path().join("dst/photos")).unwrap().count(),
            0
        );
    }

    #[test]
    fn a_numbered_name_that_is_too_long_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = "f".repeat(254);
        let file = "g".repeat(254);
        put(tmp.path(), &format!("{folder}/a"), "a");
        put(tmp.path(), &file, "a");
        let before = tree(tmp.path());
        for name in [&folder, &file] {
            let j = job_of(ctx_for(tmp.path()), name, "", name, OnTaken::Number);
            let err = copy(&j).unwrap_err();
            assert!(
                matches!(err, WriteError::BadRequest("the numbered name is too long")),
                "{err:?}"
            );
        }
        assert_eq!(tree(tmp.path()), before);
    }

    #[test]
    fn the_modes_that_replace_nothing_keep_the_destination_out_of_the_source() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/d/a.txt", "a");
        #[cfg(unix)]
        std::os::unix::fs::symlink("src/d", tmp.path().join("into")).unwrap();
        #[cfg(unix)]
        let inside = ["src", "src/d", "into"];
        #[cfg(not(unix))]
        let inside = ["src", "src/d"];
        let before = tree(tmp.path());
        for on_taken in [OnTaken::Conflict, OnTaken::Number] {
            for dest in inside {
                // A free name and a taken one.
                for name in ["new", "d"] {
                    let j = job_of(ctx_for(tmp.path()), "src", dest, name, on_taken);
                    let err = copy(&j).unwrap_err();
                    assert!(
                        matches!(err, WriteError::Forbidden(CONTAINS)),
                        "{on_taken:?} into {dest}: {err:?}"
                    );
                }
            }
        }
        assert_eq!(tree(tmp.path()), before);
    }

    #[test]
    fn probe_names_are_copied_unless_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/.DS_Store", "x");
        put(tmp.path(), "src/d/._a.txt", "y");
        let mut j = job_of(ctx_for(tmp.path()), "src", "", "kept", OnTaken::Conflict);
        // They count against the limits when they are copied: src, .DS_Store, d and ._a.txt.
        j.limits.max_entries = 3;
        let err = copy(&j).unwrap_err();
        assert!(
            matches!(err, WriteError::Forbidden(TOO_MANY_ENTRIES)),
            "{err:?}"
        );
        j.limits.max_entries = 4;
        assert_eq!(placed(&copy(&j).unwrap()), ("kept", "/kept/", 2, 2));
        assert_eq!(read(tmp.path(), "kept/.DS_Store"), "x");
        assert_eq!(read(tmp.path(), "kept/d/._a.txt"), "y");

        j.dest_name = "skipped".into();
        j.skip_probes = true;
        j.limits.max_entries = 2;
        assert_eq!(placed(&copy(&j).unwrap()), ("skipped", "/skipped/", 0, 2));
        assert!(!tmp.path().join("skipped/.DS_Store").exists());
        assert!(!tmp.path().join("skipped/d/._a.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_tree_that_grows_past_a_limit_is_reported_as_stopped() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "a");
        let mut j = job(ctx_for(tmp.path()), Limits::default());
        j.limits.max_entries = 2;
        // Added once the tree is counted, as the folder is made (the second open).
        let grown = tmp.path().join("src/b.txt");
        write::BEFORE_OPEN.set(Some(Box::new(move |_| {
            write::BEFORE_OPEN.set(Some(Box::new(move |_| {
                fs::write(grown, "b").unwrap();
            })));
        })));
        let out = copy(&j).unwrap();
        assert!(out.stopped);
        assert_eq!(out.failures.len(), 1);
        assert_eq!(out.failures[0].message, SIZE_LIMIT);
        assert_eq!((out.copied_files, out.copied_dirs), (1, 1));
    }

    #[test]
    fn a_cancelled_walk_is_not_reported_as_stopped() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "a");
        let j = job(ctx_for(tmp.path()), Limits::default());
        j.cancel.store(true, Ordering::Relaxed);
        let top = Dir {
            fs: j.src.fs.clone(),
            real: "src".into(),
            asked: "src".into(),
            dest_raw: "/dst".into(),
            dest_rel: "/dst".into(),
        };
        assert!(!walk(&j, top, &mut Tally::default()));
    }

    #[test]
    fn a_folder_without_upload_fails_each_file_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/d/a.txt", "a");
        let mut ctx = ctx_for(tmp.path());
        ctx.access = Arc::new(Access::from_flags(Ops::READ.with(Op::Mkdir), &[], false));
        let out = copy(&job(ctx, Limits::default())).unwrap();
        assert_eq!(out.failures.len(), 1);
        assert_eq!(out.failures[0].message, "upload is not allowed in /dst/d/");
        assert_eq!((out.copied_files, out.copied_dirs), (0, 2));
    }

    #[cfg(unix)]
    #[test]
    fn what_the_disk_refuses_is_said_without_the_disks_words() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/d/a.txt", "a");
        put(tmp.path(), "src/b.txt", "b");
        let lock = |rel: &str, mode: u32| {
            fs::set_permissions(tmp.path().join(rel), fs::Permissions::from_mode(mode)).unwrap();
        };
        lock("src/d", 0o000);
        lock("src/b.txt", 0o000);
        // Root reads anything, so there is nothing to refuse.
        if fs::read_dir(tmp.path().join("src/d")).is_err() {
            let out = copy(&job(ctx_for(tmp.path()), Limits::default())).unwrap();
            let mut failed: Vec<_> = out
                .failures
                .iter()
                .map(|f| (f.rel.as_str(), f.message.as_str()))
                .collect();
            failed.sort();
            assert_eq!(
                failed,
                [("/dst/b.txt", "not allowed"), ("/src/d", UNREADABLE)]
            );
        }
        lock("src/d", 0o755);
        lock("src/b.txt", 0o644);
    }

    #[test]
    fn a_name_taken_below_the_top_is_said_unless_the_folder_cant_be_read() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a.txt", "new");
        put(tmp.path(), "src/d/b.txt", "new");
        put(tmp.path(), "src/f", "new");
        put(tmp.path(), "dst/a.txt", "old");
        put(tmp.path(), "dst/d", "old");
        fs::create_dir(tmp.path().join("dst/f")).unwrap();
        let j = job(ctx_for(tmp.path()), Limits::default());
        let messages = |j: &Job| {
            let top = Dir {
                fs: j.src.fs.clone(),
                real: "src".into(),
                asked: "src".into(),
                dest_raw: "/dst".into(),
                dest_rel: "/dst".into(),
            };
            let mut tally = Tally::default();
            assert!(!walk(j, top, &mut tally));
            assert_eq!((tally.files, tally.dirs), (0, 0));
            let mut out: Vec<_> = tally
                .failures
                .into_iter()
                .map(|f| (f.rel, f.message))
                .collect();
            out.sort();
            out
        };
        let taken = |rel: &str| (rel.to_owned(), write::NAME_EXISTS.to_owned());
        assert_eq!(
            messages(&j),
            [taken("/dst/a.txt"), taken("/dst/d"), taken("/dst/f")]
        );
        // What an upload answers a caller who can't read the folder says nothing about what
        // is in the way, and neither does the copy.
        let hidden = WriteError::Conflict("the target can't be written");
        assert_eq!(message_of(&hidden), "the copy failed");
    }
}
