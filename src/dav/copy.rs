//! `COPY` under `/dav/`: copies a file, or a folder tree, through the upload code (D14, D15).
//!
//! Nothing here places a byte itself. A folder is [`write::mkdir`]; a file is
//! [`write::prepare_upload`], a part file the content is copied into (under a [`PartGuard`], so
//! an error or a vanished client leaves nothing behind) and [`write::finish_upload`]. So
//! `--upload-mode`, hidden and reserved names, the per-folder rules and atomic placement are
//! exactly those of an upload.
//!
//! The handler refuses before it touches the disk: the guards, the probe and reserved names, the
//! `Depth` and `Overwrite` headers, a symlink source, `read` on the source (as asked and for
//! real), a destination inside the source (or holding it) and the lock gate. The engine then
//! checks the destination's parent (`upload` for a file, `mkdir` for a folder, `delete` to replace
//! something), counts the tree against [`MAX_ENTRIES`] and [`MAX_COPY_BYTES`] (over either limit is
//! a 403 or 507 respectively), and only then removes what is replaced and copies.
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
    let Some(real) = s.root.rel_of(&resolved.fs_path).map(Path::to_path_buf) else {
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
        overwrite,
        max_upload: s.config.max_upload_bytes(),
        limits: Limits::default(),
        cancel,
    };
    let locks = s.locks.clone();
    match api_fs::blocking(move || copy_with(&job, || locks.forget_tree(&dest_key))).await {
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

/// Tells the engine to stop between entries when the handler's future is dropped (the client
/// went away) or has finished.
struct StopOnDrop(Arc<AtomicBool>);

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
    /// Replace what is at the destination.
    pub overwrite: bool,
    pub max_upload: Option<u64>,
    pub limits: Limits,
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
}

#[derive(Debug)]
pub struct Outcome {
    /// Something at the destination was replaced.
    pub replaced: bool,
    pub failures: Vec<Failure>,
    /// The destination, root-relative.
    pub dest_rel: String,
    pub is_dir: bool,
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
    ctx.check_reserved(&asked, name)?;
    if !ctx.access.can(&ctx.caller, &asked, op) {
        return Err(denied(op, &asked));
    }
    let opts = ResolveOpts {
        names: ctx.names.clone(),
        follow_external_symlinks: false,
    };
    let dir = safe_path::resolve(&ctx.root, parent_raw, &opts)?;
    if !dir.is_dir() {
        return Err(WriteError::BadRequest("path must be a folder"));
    }
    let real = ctx
        .root
        .rel_of(&dir.fs_path)
        .ok_or(WriteError::Path(safe_path::PathError::Forbidden))?
        .to_path_buf();
    if !ctx.access.can(&ctx.caller, &real, op) {
        return Err(denied(op, &asked));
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
    copy_with(job, || {})
}

fn copy_with(job: &Job, on_remove: impl FnOnce()) -> WriteResult<Outcome> {
    let ctx = &job.ctx;
    let src = &job.src;
    let create = if src.is_dir { Op::Mkdir } else { Op::Upload };
    let parent = preflight(ctx, create, &job.dest_parent, &job.dest_name)?;
    let target = parent.fs.join(&job.dest_name);
    safe_path::check_cache_target(&ctx.root, &ctx.names, &target)?;
    // Whatever links the names went through, the destination may not sit inside the source or
    // hold it.
    if target.starts_with(&src.fs) || src.fs.starts_with(&target) {
        return Err(WriteError::Forbidden(
            "the destination and the source contain one another",
        ));
    }
    // Looked at through the destination's folder, as the writes below are.
    let existing = match Folder::open(&ctx.root.canon, &ctx.root.canon.join(&parent.real))?
        .lstat(std::ffi::OsStr::new(&job.dest_name))
    {
        Ok(m) => Some(m),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    if existing.is_some() {
        if !job.overwrite {
            return Err(WriteError::Precondition);
        }
        let can = |at: &Path| ctx.access.can(&ctx.caller, at, Op::Delete);
        if !(can(&parent.asked) && can(&parent.real)) {
            return Err(denied(Op::Delete, &parent.asked));
        }
    }
    let dest_rel = rel_string(&parent.asked.join(&job.dest_name));
    let top = Dir {
        fs: src.fs.clone(),
        real: src.real.clone(),
        asked: src.asked.clone(),
        dest_raw: format!(
            "{}/{}",
            job.dest_parent.trim_end_matches('/'),
            xml::encode_segment(&job.dest_name)
        ),
        dest_rel: dest_rel.clone(),
    };
    if src.is_dir && job.deep {
        match count_tree(ctx, &top, job.limits, &job.cancel) {
            Counted::Within => {}
            Counted::TooMany => {
                return Err(WriteError::Forbidden(
                    "the folder holds too many entries to copy",
                ));
            }
            Counted::TooBig => return Err(WriteError::Conflict(COPY_BYTES_EXCEEDED)),
            Counted::Cancelled => return Err(WriteError::Conflict(CANCELLED)),
        }
    }

    let replaced = existing.is_some();
    let file_over_file = !src.is_dir && existing.as_ref().is_some_and(|m| m.is_file());
    if replaced && !file_over_file {
        // Nothing is removed for a copy that can't happen, or that nobody is waiting for.
        if job.cancel.load(Ordering::Relaxed) {
            return Err(WriteError::Conflict(CANCELLED));
        }
        if !src.is_dir {
            check_source_file(ctx, src, job.max_upload)?;
        }
        write::delete_replaced(ctx, &job.dest_rest)?;
        // The old locks are gone even if recreating the destination fails.
        on_remove();
    }
    let mut out = Outcome {
        replaced,
        failures: Vec::new(),
        dest_rel,
        is_dir: src.is_dir,
    };
    if !src.is_dir {
        let on_conflict = if file_over_file {
            OnConflict::Overwrite
        } else {
            OnConflict::Fail
        };
        copy_file(
            ctx,
            || open_source(ctx, src),
            &job.dest_parent,
            &job.dest_name,
            on_conflict,
            job.max_upload,
            None,
        )?;
        return Ok(out);
    }
    write::mkdir(ctx, &job.dest_parent, &job.dest_name)?;
    if job.deep {
        walk(job, top, &mut out.failures);
    }
    Ok(out)
}

/// The entries of `dir` a listing would show the caller: hidden names, probe names, links that
/// are broken or leave the root and folders the caller can't read are left out.
fn children(ctx: &Ctx, dir: &Dir) -> io::Result<Vec<Child>> {
    let mut out = Vec::new();
    for item in fs::read_dir(&dir.fs)? {
        let item = item?;
        let Some(name) = crate::api::list::visible_name(item.file_name(), &ctx.names, true) else {
            continue;
        };
        if is_probe_name(&name) {
            continue;
        }
        let Ok(ftype) = item.file_type() else {
            continue;
        };
        let is_link = ftype.is_symlink();
        let Some((meta, canon)) = crate::api::list::visible(
            &ctx.root,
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
            &ctx.root,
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
fn count_tree(ctx: &Ctx, top: &Dir, limits: Limits, cancel: &AtomicBool) -> Counted {
    let mut n: u64 = 1;
    let mut remaining = limits.max_bytes;
    let mut stack = vec![top.clone()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Counted::Cancelled;
        }
        let Ok(kids) = children(ctx, &dir) else {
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
    fs::canonicalize(&dir.fs).is_ok_and(|c| c == ctx.root.canon.join(&dir.real))
}

/// Collects failures up to a limit.
struct Failures<'a> {
    list: &'a mut Vec<Failure>,
    max: usize,
}

impl Failures<'_> {
    /// Records a failure. False once the limit is reached: the copy stops.
    fn add(&mut self, rel: String, is_dir: bool, status: StatusCode) -> bool {
        self.list.push(Failure {
            rel,
            is_dir,
            status,
        });
        self.list.len() < self.max
    }
}

/// Copies the children of `top` (whose folder already exists at the destination).
fn walk(job: &Job, top: Dir, failures: &mut Vec<Failure>) {
    let ctx = &job.ctx;
    let mut fails = Failures {
        list: failures,
        max: job.limits.max_failures,
    };
    let mut seen: u64 = 1;
    let mut remaining = job.limits.max_bytes;
    let mut stack = vec![top];
    while let Some(dir) = stack.pop() {
        if job.cancel.load(Ordering::Relaxed) {
            return;
        }
        let src_rel = rel_string(&dir.asked);
        // A folder swapped for a link since it was listed isn't followed: it is where its real
        // location says before its names are read, and again after, before any is used.
        if !is_at_real(ctx, &dir) {
            if !fails.add(src_rel, true, StatusCode::FORBIDDEN) {
                return;
            }
            continue;
        }
        // On Unix its files are opened through this handle, which no link was followed to reach.
        let Ok(held) = hold(ctx, &dir) else {
            if !fails.add(src_rel, true, StatusCode::FORBIDDEN) {
                return;
            }
            continue;
        };
        let kids = match children(ctx, &dir) {
            Ok(k) if is_at_real(ctx, &dir) => k,
            Ok(_) => {
                if !fails.add(src_rel, true, StatusCode::FORBIDDEN) {
                    return;
                }
                continue;
            }
            Err(e) => {
                if !fails.add(src_rel, true, status_of(&e.into())) {
                    return;
                }
                continue;
            }
        };
        for kid in kids {
            if job.cancel.load(Ordering::Relaxed) {
                return;
            }
            seen += 1;
            let child = dir.child(&kid.name);
            if seen > job.limits.max_entries {
                // The tree grew since it was counted.
                fails.add(
                    rel_string(&child.asked),
                    kid.kind == Kind::Dir,
                    StatusCode::INSUFFICIENT_STORAGE,
                );
                return;
            }
            let ok = match kid.kind {
                Kind::Link => fails.add(rel_string(&child.asked), false, StatusCode::FORBIDDEN),
                Kind::Dir => match write::mkdir(ctx, &dir.dest_raw, &kid.name) {
                    Ok(_) => {
                        stack.push(child);
                        true
                    }
                    Err(e) => fails.add(child.dest_rel, true, status_of(&e)),
                },
                Kind::File => {
                    let result = if let Some(after_listing) = remaining.checked_sub(kid.file_bytes)
                    {
                        let result = copy_file(
                            ctx,
                            || open_walked_source(&held, &dir, &kid.name),
                            &dir.dest_raw,
                            &kid.name,
                            OnConflict::Fail,
                            job.max_upload,
                            Some(&mut remaining),
                        );
                        // Count the listed size even if the destination refused the file.
                        remaining = remaining.min(after_listing);
                        result
                    } else {
                        Err(WriteError::Conflict(COPY_BYTES_EXCEEDED))
                    };
                    match result {
                        Ok(()) => true,
                        Err(WriteError::Conflict(COPY_BYTES_EXCEEDED)) => {
                            fails.add(
                                rel_string(&child.asked),
                                false,
                                StatusCode::INSUFFICIENT_STORAGE,
                            );
                            return;
                        }
                        Err(e @ WriteError::Conflict(CHANGED)) => {
                            fails.add(rel_string(&child.asked), false, status_of(&e))
                        }
                        Err(e) => fails.add(child.dest_rel, false, status_of(&e)),
                    }
                }
            };
            if !ok {
                return;
            }
        }
    }
}

/// Opens the source as checked by the caller and copies it through the upload code.
fn copy_file(
    ctx: &Ctx,
    open: impl FnOnce() -> WriteResult<fs::File>,
    dest_dir_raw: &str,
    name: &str,
    on_conflict: OnConflict,
    max: Option<u64>,
    mut remaining: Option<&mut u64>,
) -> WriteResult<()> {
    let up = write::prepare_upload(
        ctx,
        dest_dir_raw,
        name,
        on_conflict,
        Preconditions::default(),
    )?;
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
    let _guard = PartGuard::new(ctx, &up);
    // One byte past the limit tells a file that grew while it was copied.
    let limit = budget.min(max.unwrap_or(u64::MAX)).saturating_add(1);
    let written = io::copy(&mut (&mut input).take(limit), &mut out)?;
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
    write::finish_upload(ctx, &up, out)?;
    Ok(())
}

/// The file is no larger than `max`.
fn check_size(len: u64, max: Option<u64>) -> WriteResult<()> {
    if max.is_some_and(|m| len > m) {
        return Err(WriteError::TooLarge);
    }
    Ok(())
}

/// What the copy of a file will need of its source, looked at before anything at the destination
/// is removed: it opens, and it is within `max`.
fn check_source_file(ctx: &Ctx, src: &Source, max: Option<u64>) -> WriteResult<()> {
    check_size(open_source(ctx, src)?.metadata()?.len(), max)
}

/// The folder a walked source folder's files are opened in.
#[cfg(unix)]
type Held = Folder;
#[cfg(not(unix))]
type Held = ();

/// Opens `dir` at its real place under the root without following a link on the way: a link or
/// a folder that is gone is an error.
#[cfg(unix)]
fn hold(ctx: &Ctx, dir: &Dir) -> WriteResult<Held> {
    Folder::open(&ctx.root.canon, &ctx.root.canon.join(&dir.real))
}

/// Off Unix the walk's `is_at_real` checks are what keeps the folder where it was listed.
#[cfg(not(unix))]
fn hold(_: &Ctx, _: &Dir) -> WriteResult<Held> {
    Ok(())
}

/// Opens the regular file the copy was asked for, which is not a link: its folder is opened
/// without following a link and the file is opened in it.
#[cfg(unix)]
fn open_source(ctx: &Ctx, src: &Source) -> WriteResult<fs::File> {
    let path = ctx.root.canon.join(&src.real);
    let (folder, name) = Folder::open_parent(&ctx.root.canon, &path)?;
    open_in(&folder, name, false)
}

/// Opens a file the walk listed as a regular file, in the folder it was listed in. A link or a
/// missing entry means it changed.
#[cfg(unix)]
fn open_walked_source(held: &Held, _: &Dir, name: &str) -> WriteResult<fs::File> {
    open_in(held, std::ffi::OsStr::new(name), true)
}

/// Opens `name` in `folder` as a regular file that is not a link, and is still the entry that
/// was looked at.
#[cfg(unix)]
fn open_in(folder: &Folder, name: &std::ffi::OsStr, walked: bool) -> WriteResult<fs::File> {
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
    if !before.is_file() {
        return Err(changed());
    }
    let file = match folder.open_read(name) {
        Ok(file) => file,
        // A link or a folder put there since it was looked at.
        Err(e) if matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
            return Err(changed());
        }
        Err(e) if walked && e.kind() == io::ErrorKind::NotFound => return Err(changed()),
        Err(e) => return Err(e.into()),
    };
    let now = write::Stat::from(&file.metadata()?);
    if !now.is_file() || !now.same_entry(&before) {
        return Err(changed());
    }
    Ok(file)
}

/// Opens a regular file that is not a link, and is still the one that was looked at.
#[cfg(not(unix))]
fn open_source(_: &Ctx, src: &Source) -> WriteResult<fs::File> {
    open_path(&src.fs)
}

#[cfg(not(unix))]
fn open_path(path: &Path) -> WriteResult<fs::File> {
    let before = fs::symlink_metadata(path)?;
    if before.file_type().is_symlink() {
        return Err(WriteError::Forbidden("COPY never follows symlinks"));
    }
    if !before.is_file() {
        return Err(WriteError::Conflict(CHANGED));
    }
    Ok(fs::File::open(path)?)
}

#[cfg(not(unix))]
fn open_walked_source(_: &Held, dir: &Dir, name: &str) -> WriteResult<fs::File> {
    let path = dir.fs.join(name);
    let file = match open_path(&path) {
        // The walk listed a regular file. A link or missing entry means it changed.
        Err(WriteError::Forbidden(_)) => return Err(WriteError::Conflict(CHANGED)),
        Err(WriteError::Path(safe_path::PathError::NotFound)) => {
            return Err(WriteError::Conflict(CHANGED));
        }
        result => result?,
    };
    recheck_source(&file, &path, &dir.fs)?;
    Ok(file)
}

/// Verifies the opened file is still the regular file named inside the checked folder.
#[cfg(not(unix))]
fn recheck_source(file: &fs::File, path: &Path, folder: &Path) -> WriteResult<()> {
    let current = fs::symlink_metadata(path).map_err(|_| WriteError::Conflict(CHANGED))?;
    let resolved = fs::canonicalize(path).map_err(|_| WriteError::Conflict(CHANGED))?;
    if !current.is_file() || resolved != path || resolved.parent() != Some(folder) {
        return Err(WriteError::Conflict(CHANGED));
    }
    if !file.metadata()?.is_file() {
        return Err(WriteError::Conflict(CHANGED));
    }
    Ok(())
}

const COPY_BYTES_EXCEEDED: &str = "the folder holds too many bytes to copy";
const CHANGED: &str = "the source changed while it was being copied";
const CANCELLED: &str = "the request was cancelled";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::{Access, Caller, Ops};
    use crate::names::{NameFilter, is_upload_temp};
    use crate::safe_path::Root;

    fn ctx_for(dir: &Path) -> Ctx {
        Ctx {
            root: Arc::new(Root::new(dir).unwrap()),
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
        let fs = ctx.root.canon.join("src");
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
            overwrite: true,
            max_upload: None,
            limits,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    fn read(root: &Path, rel: &str) -> String {
        fs::read_to_string(root.join(rel)).unwrap()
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
        let mut failures = Vec::new();
        walk(&j, top, &mut failures);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].status, StatusCode::INSUFFICIENT_STORAGE);
        assert!(failures[0].rel.starts_with("/src/"));
        assert_eq!(fs::read_dir(tmp.path().join("dst")).unwrap().count(), 1);
    }

    /// The walk's view of `/src` (or `rel` below it): the folder, held, and its `Dir`.
    #[cfg(unix)]
    fn held_dir(ctx: &Ctx, rel: &str) -> (Held, Dir) {
        let dir = Dir {
            fs: ctx.root.canon.join(rel),
            real: PathBuf::from(rel),
            asked: PathBuf::from(rel),
            dest_raw: "/dst".into(),
            dest_rel: "/dst".into(),
        };
        (hold(ctx, &dir).unwrap(), dir)
    }

    #[cfg(unix)]
    #[test]
    fn a_source_path_replaced_with_a_symlink_fails_recheck() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "src/a", "abc");
        let ctx = ctx_for(tmp.path());
        let (held, dir) = held_dir(&ctx, "src");
        assert!(open_walked_source(&held, &dir, "a").is_ok());
        let path = dir.fs.join("a");
        fs::rename(&path, dir.fs.join("b")).unwrap();
        symlink("b", &path).unwrap();
        assert!(matches!(
            open_walked_source(&held, &dir, "a"),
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
        let kids = children(&ctx, &dir).unwrap();
        assert_eq!((kids.len(), kids[0].kind), (1, Kind::File));
        let path = dir.fs.join("a");
        fs::remove_file(&path).unwrap();
        symlink("../outside/secret", &path).unwrap();
        assert!(matches!(
            open_walked_source(&held, &dir, "a"),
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
            open_source(&ctx, &src),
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
        let mut failures = Vec::new();
        walk(&j, top, &mut failures);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].rel, "/src/a.txt");
        assert_eq!(failures[0].status, StatusCode::CONFLICT);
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
        let mut failures = Vec::new();
        walk(&j, top, &mut failures);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].status, StatusCode::FORBIDDEN);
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
        let mut failures = Vec::new();
        walk(&j, top, &mut failures);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].status, StatusCode::INSUFFICIENT_STORAGE);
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
        let mut failures = Vec::new();
        walk(&j, swapped, &mut failures);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].status, StatusCode::FORBIDDEN);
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
        j.overwrite = false;
        let err = copy(&j).unwrap_err();
        assert!(matches!(err, WriteError::Precondition), "{err:?}");
        assert_eq!(read(tmp.path(), "dst/old.txt"), "old");
        j.overwrite = true;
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
}
