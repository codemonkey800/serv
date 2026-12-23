//! Resumable uploads on the API door: `PATCH`, `HEAD` and `DELETE` on `/__serv/api/fs/upload`.
//!
//! The client sends a file with `PATCH` and two headers: `Upload-Offset`, the position in the
//! file of the first body byte, and `Upload-Length`, the size of the whole file. The server keeps
//! the bytes in a hidden partial next to the target (see [`crate::write::partial`]) and appends
//! a chunk only when the offset is what it holds; otherwise it answers 409 with the real offset in
//! an `Upload-Offset` header, before the body is read. When the held bytes reach `Upload-Length`
//! the partial goes through [`write::finish_upload`], exactly as a one-shot upload does, so
//! permissions, `onConflict`, preconditions and `--upload-mode` apply unchanged. `HEAD` tells the
//! client where to continue, and `DELETE` drops the partial.
//!
//! The work is in [`patch_with`], [`head_with`] and [`delete_with`]: they take the door, so the raw
//! door (`PATCH /<path>`) is a thin wrapper that runs [`guard`], reads the name from the URL and
//! calls them. See `docs/api.md`.

use std::path::Path;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;

use super::{
    Door, Preconditions, WriteError, WriteResult, bad_request, blocking, ctx, decode_value, guard,
    on_conflict_param, preconditions, put_response, raw_params, raw_path, upload_response,
    write_error,
};
use crate::access::{Caller, Op};
use crate::api::authz::Asker;
use crate::safe_path;
use crate::state::AppState;
use crate::write::partial::{self, AppendError, Done};
use crate::write::{self, OnConflict, Placed};

const UPLOAD_OFFSET: HeaderName = HeaderName::from_static("upload-offset");
const UPLOAD_LENGTH: &str = "upload-length";
const UPLOAD_TOKEN: &str = "upload-token";
/// Minimum length of an anonymous resumable upload's token.
const MIN_ANONYMOUS_TOKEN_LENGTH: usize = 16;

/// `PATCH /__serv/api/fs/upload?path=<dir>&name=<name>&onConflict=...`.
pub async fn patch(State(s): State<AppState>, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(r) = guard(&s, &asker, Op::Upload, Door::Api, req.headers(), req.uri()) {
        return r;
    }
    let (path, name) = match api_target(req.uri().query()) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let on_conflict = match on_conflict_param(req.uri().query(), OnConflict::Fail) {
        Ok(c) => c,
        Err(r) => return r,
    };
    patch_with(&s, &asker, Door::Api, path, name, on_conflict, req).await
}

/// `HEAD /__serv/api/fs/upload?path=<dir>&name=<name>`.
pub async fn head(State(s): State<AppState>, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(r) = guard(&s, &asker, Op::Upload, Door::Api, req.headers(), req.uri()) {
        return r;
    }
    let (path, name) = match api_target(req.uri().query()) {
        Ok(t) => t,
        Err(r) => return r,
    };
    head_with(&s, &asker, path, name, req.headers()).await
}

/// `DELETE /__serv/api/fs/upload?path=<dir>&name=<name>`.
pub async fn delete(State(s): State<AppState>, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(r) = guard(&s, &asker, Op::Upload, Door::Api, req.headers(), req.uri()) {
        return r;
    }
    let (path, name) = match api_target(req.uri().query()) {
        Ok(t) => t,
        Err(r) => return r,
    };
    delete_with(&s, &asker, path, name, req.headers()).await
}

/// `PATCH /<path>`, the raw door: the file's own path names the target, `onConflict` defaults to
/// `overwrite` as on a raw `PUT`, and a finished upload answers like one (201 with `Location`, or
/// 204), plus `Upload-Offset`.
pub async fn raw_patch(s: &AppState, req: Request) -> Response {
    let asker = Asker::of(&req);
    let uri = req.uri().clone();
    if let Err(r) = guard(s, &asker, Op::Upload, Door::RawPut, req.headers(), &uri) {
        return r;
    }
    let name = match safe_path::asked_file(uri.path()) {
        Ok(n) => n,
        Err(e) => return crate::api::path_error(e),
    };
    let on_conflict = match on_conflict_param(uri.query(), OnConflict::Overwrite) {
        Ok(c) => c,
        Err(r) => return r,
    };
    patch_with(s, &asker, Door::RawPut, "/".into(), name, on_conflict, req).await
}

/// `HEAD /<path>?upload`, the raw door: where the upload of this file stands.
pub async fn raw_head(s: &AppState, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(r) = guard(
        s,
        &asker,
        Op::Upload,
        Door::RawPut,
        req.headers(),
        req.uri(),
    ) {
        return r;
    }
    let name = match safe_path::asked_file(req.uri().path()) {
        Ok(n) => n,
        Err(e) => return crate::api::path_error(e),
    };
    head_with(s, &asker, "/".into(), name, req.headers()).await
}

/// The `path` and `name` query values of the API door.
fn api_target(query: Option<&str>) -> Result<(String, String), Response> {
    let mut path = String::from("/");
    let mut name = None;
    for (key, raw) in raw_params(query) {
        match key.as_str() {
            "path" => path = raw_path(raw),
            "name" => name = decode_value(raw),
            _ => {}
        }
    }
    match name {
        Some(name) => Ok((path, name)),
        None => Err(bad_request("name is required and must be UTF-8")),
    }
}

/// One header's single value. `Ok(None)` when it is absent, an error when it is repeated.
fn single<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, Response> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(bad_request(&format!("{name} is sent twice")));
    }
    match first.to_str() {
        Ok(v) => Ok(Some(v.trim())),
        Err(_) => Err(bad_request(&format!("{name} is not valid"))),
    }
}

/// A required header that holds a plain decimal number of bytes.
fn number(headers: &HeaderMap, name: &str) -> Result<u64, Response> {
    let Some(v) = single(headers, name)? else {
        return Err(bad_request(&format!("{name} is required")));
    };
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad_request(&format!("{name} must be a number of bytes")));
    }
    v.parse()
        .map_err(|_| bad_request(&format!("{name} is too large")))
}

/// Checks the `Upload-Token`, which anonymous callers must supply.
fn token(asker: &Asker, headers: &HeaderMap) -> Result<Option<String>, Response> {
    let token = single(headers, UPLOAD_TOKEN)?;
    if asker.caller == Caller::Anonymous
        && token.is_none_or(|t| t.len() < MIN_ANONYMOUS_TOKEN_LENGTH)
    {
        return Err(bad_request(&format!(
            "anonymous resumable uploads need an Upload-Token of at least {MIN_ANONYMOUS_TOKEN_LENGTH} characters"
        )));
    }
    match token {
        None => Ok(None),
        Some(t) if partial::valid_token(t) => Ok(Some(t.to_string())),
        Some(_) => Err(bad_request("Upload-Token is not valid")),
    }
}

fn with_offset(mut res: Response, held: u64) -> Response {
    res.headers_mut()
        .insert(UPLOAD_OFFSET, HeaderValue::from(held));
    res
}

/// 409 `conflict`: the offset the client named is not what the server holds.
fn offset_conflict(held: u64) -> Response {
    with_offset(
        crate::api::error(
            StatusCode::CONFLICT,
            "conflict",
            format!("the upload is at byte {held}"),
        ),
        held,
    )
}

fn append_error(s: &AppState, asker: &Asker, e: AppendError) -> Response {
    match e {
        AppendError::Offset(held) => offset_conflict(held),
        AppendError::Write(e) => write_error(s, asker, e),
    }
}

/// The 204 of `HEAD` and of a `PATCH` that stored bytes without completing the file.
fn no_content(held: u64) -> Response {
    let mut res = Response::new(Body::empty());
    *res.status_mut() = StatusCode::NO_CONTENT;
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    with_offset(res, held)
}

/// The door's answer for a finished upload, with the total as `Upload-Offset`.
fn finished(s: &AppState, door: Door, placed: &Placed, total: u64) -> Response {
    let res = match door {
        Door::Api => upload_response(placed),
        Door::RawPut => put_response(s, placed),
    };
    with_offset(res, total)
}

/// Runs one blocking step of a partial, off the async runtime.
async fn run<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, AppendError> + Send + 'static,
) -> Result<T, AppendError> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(AppendError::Write(WriteError::Io(std::io::Error::other(e)))))
}

/// [`partial::Partials::recall_placed`], off the async runtime: it looks at the disk.
async fn recall_placed(s: &AppState, root: &Path, part: &Path) -> Option<Done> {
    let (partials, root, part) = (s.partials.clone(), root.to_path_buf(), part.to_path_buf());
    tokio::task::spawn_blocking(move || partials.recall_placed(&root, &part))
        .await
        .ok()
        .flatten()
}

/// A `PATCH`, once the door's guards are done and `path` and `name` are known.
///
/// Everything that can refuse comes before the body is read: the headers, `--max-upload`, the
/// target (folder rules, names, conflicts, preconditions) and the offset. Then the body is stored
/// chunk by chunk, each chunk checked against the bytes held under the partial's lock, so a
/// connection that dies leaves what it sent, and a stale handler can never write at a wrong
/// offset. The answer is 204 with `Upload-Offset` while the file is incomplete, and the door's
/// answer for a finished upload (plus `Upload-Offset`) when the last byte is there.
pub(super) async fn patch_with(
    s: &AppState,
    asker: &Asker,
    door: Door,
    path: String,
    name: String,
    on_conflict: OnConflict,
    req: Request,
) -> Response {
    let headers = req.headers();
    // A range would be read as a fragment saved as the whole file.
    if headers.contains_key(header::CONTENT_RANGE) {
        return bad_request("Content-Range is not supported; send Upload-Offset and Upload-Length");
    }
    let offset = match number(headers, UPLOAD_OFFSET.as_str()) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let length = match number(headers, UPLOAD_LENGTH) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let token = match token(asker, headers) {
        Ok(t) => t,
        Err(r) => return r,
    };
    if offset > length {
        return bad_request("Upload-Offset is past Upload-Length");
    }
    if s.config.max_upload_bytes().is_some_and(|max| length > max) {
        return write_error(s, asker, WriteError::TooLarge);
    }
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > length - offset) {
        return bad_request("the body is longer than Upload-Length allows");
    }
    let ctx = ctx(s, asker.caller.clone());
    let root = ctx.root.clone();

    // Before anything is created: where the partial would be. A folder that isn't there has no
    // partial, so any offset but 0 is out of step, and nothing gets made for it. A finished
    // upload whose answer was lost shows up here too: an empty `PATCH` at the end gets it again.
    let replayable = offset == length && token.is_some();
    let mut located = None;
    if offset > 0 || replayable {
        let (c, p, n, t) = (ctx.clone(), path.clone(), name.clone(), token.clone());
        match blocking(move || partial::locate(&c, &p, &n, t.as_deref())).await {
            Ok(Some(part)) => {
                if replayable
                    && let Some(done) = recall_placed(s, &root.canon, &part).await
                    && done.total == length
                {
                    return finished(s, door, &done.placed, length);
                }
                located = Some(part);
            }
            Ok(None) if offset > 0 => return offset_conflict(0),
            Ok(None) => {}
            Err(e) => return write_error(s, asker, e),
        }
    }
    // The answer a concurrent request that is finishing this very upload leaves, found once it
    // is done: the empty `PATCH` that comes after a `HEAD` saw the file whole.
    let replay = |res: Response| async {
        if let (true, Some(part)) = (replayable, &located) {
            let (partials, part) = (s.partials.clone(), part.clone());
            let waited = part.clone();
            let _ = tokio::task::spawn_blocking(move || partials.settle(&waited)).await;
            if let Some(done) = recall_placed(s, &root.canon, &part).await
                && done.total == length
            {
                return finished(s, door, &done.placed, length);
            }
        }
        res
    };

    let pre: Preconditions = preconditions(req.headers());
    let mut up = {
        let c = ctx.clone();
        match blocking(move || write::prepare_upload(&c, &path, &name, on_conflict, pre)).await {
            Ok(up) => up,
            Err(e) => return replay(write_error(s, asker, e)).await,
        }
    };
    up.part = partial::part_path(&ctx, &up, token.as_deref());
    let writer =
        match s
            .partials
            .writer(&ctx.root.canon, up.part.clone(), ctx.upload_mode.is_some())
        {
            Ok(writer) => writer,
            Err(e) => return write_error(s, asker, e),
        };
    // Whatever way this request ends, the handle it opened is let go.
    let _release = Release(writer.clone());
    let check = writer.clone();
    if let Err(e) = run(move || check.check(offset)).await {
        return replay(append_error(s, asker, e)).await;
    }

    let mut stream = req.into_body().into_data_stream();
    let mut pos = offset;
    loop {
        let chunk = match super::next_upload_chunk(&mut stream, ctx.body_idle_timeout).await {
            Ok(Some(Ok(chunk))) => chunk,
            Ok(Some(Err(_))) => return bad_request("the upload was interrupted"),
            Ok(None) => break,
            Err(e) => return write_error(s, asker, e),
        };
        // The extra bytes are never written.
        if chunk.len() as u64 > length - pos {
            return bad_request("the body is longer than Upload-Length allows");
        }
        let w = writer.clone();
        match run(move || w.append(pos, &chunk)).await {
            Ok(held) => pos = held,
            Err(e) => return append_error(s, asker, e),
        }
    }
    if pos < length {
        return no_content(pos);
    }

    let remember = token.is_some();
    let w = writer.clone();
    match run(move || w.finish(&ctx, &up, length, remember)).await {
        Ok(placed) => finished(s, door, &placed, length),
        Err(e) => replay(append_error(s, asker, e)).await,
    }
}

/// Lets go of a partial's open handle when dropped, off the async runtime (the partial's lock may
/// be held by a write or a completion that is still running).
struct Release(partial::Writer);

impl Drop for Release {
    fn drop(&mut self) {
        let w = self.0.clone();
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => {
                rt.spawn_blocking(move || w.release());
            }
            Err(_) => w.release(),
        }
    }
}

/// A `HEAD`: where the upload stands. 0 when there is no partial, or no target folder yet; the
/// total for an upload that just finished and whose file is still there (see
/// [`crate::write::partial::Partials::recall_placed`]).
/// Creates nothing and checks no conflicts.
pub(super) async fn head_with(
    s: &AppState,
    asker: &Asker,
    path: String,
    name: String,
    headers: &HeaderMap,
) -> Response {
    let token = match token(asker, headers) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let ctx = ctx(s, asker.caller.clone());
    let partials = s.partials.clone();
    let held = blocking(move || -> WriteResult<u64> {
        let Some(part) = partial::locate(&ctx, &path, &name, token.as_deref())? else {
            return Ok(0);
        };
        match partials.recall_placed(&ctx.root.canon, &part) {
            Some(done) => Ok(done.total),
            None => partial::held(&part),
        }
    })
    .await;
    match held {
        Ok(n) => no_content(n),
        Err(e) => write_error(s, asker, e),
    }
}

/// A `DELETE`: drops the caller's partial for this name and token. 204 whether or not there was
/// one.
pub(super) async fn delete_with(
    s: &AppState,
    asker: &Asker,
    path: String,
    name: String,
    headers: &HeaderMap,
) -> Response {
    let token = match token(asker, headers) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let ctx = ctx(s, asker.caller.clone());
    let partials = s.partials.clone();
    let done = blocking(move || -> WriteResult<()> {
        match partial::locate(&ctx, &path, &name, token.as_deref())? {
            Some(part) => partials.discard(&ctx.root.canon, &part),
            None => Ok(()),
        }
    })
    .await;
    match done {
        Ok(()) => {
            let mut res = Response::new(Body::empty());
            *res.status_mut() = StatusCode::NO_CONTENT;
            res
        }
        Err(e) => write_error(s, asker, e),
    }
}
