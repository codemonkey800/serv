//! Write-mode routes under `/__serv/api/fs/`. The filesystem work lives in [`crate::write`].
//!
//! Each route checks its own operation ([`Op`]) for the caller before anything else, then the
//! header, origin and host guards that every write route shares. See [`guard`]. The checks
//! against the folder rules need the path, so they run in [`crate::write`]. Move and copy live in
//! their own child modules, [`mv`] and [`copy`].
//!
//! [`edit`] saves a text file (`PUT /__serv/api/fs/edit`): the upload code under the `edit`
//! operation, for one UTF-8 body of at most [`write::EDIT_MAX_BYTES`].
//!
//! A second door into the upload code is [`put`]: a raw `PUT` on a file's own path (`curl -T`).
//! It is the same request as an API upload with `path=/&name=<the path>`, so [`place_upload`]
//! and every rule behind it apply unchanged. Its guards differ from the API's only in
//! [`Door::RawPut`]: no `X-Serv-Write` header, a caller signed in by password always, and a
//! `Sec-Fetch-Site` check. See [`guard`] and [`raw_put_on`].

pub mod copy;
pub mod mv;
pub mod resume;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::Response;
use futures_util::StreamExt;
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use tokio::io::AsyncWriteExt;

use super::authz::{self, Asker};
use super::search::{raw_params, raw_path};
use crate::access::{Caller, Op, Ops};
use crate::layers::{host_is_literal, request_host};
use crate::safe_path;
use crate::state::AppState;
use crate::write::{self, Ctx, OnConflict, PartGuard, Preconditions, WriteError, WriteResult};

/// The largest JSON body the mkdir, rename and delete routes accept.
const MAX_JSON_BODY: usize = 64 * 1024;

pub async fn upload(State(s): State<AppState>, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(r) = guard(&s, &asker, Op::Upload, Door::Api, req.headers(), req.uri()) {
        return r;
    }
    let mut path = String::from("/");
    let mut name = None;
    let mut overwrite = false;
    for (key, raw) in raw_params(req.uri().query()) {
        match key.as_str() {
            "path" => path = raw_path(raw),
            "name" => name = decode_value(raw),
            "overwrite" => overwrite = raw == "1",
            _ => {}
        }
    }
    // `onConflict` wins over the older `overwrite=1`.
    let default = if overwrite {
        OnConflict::Overwrite
    } else {
        OnConflict::Fail
    };
    let on_conflict = match on_conflict_param(req.uri().query(), default) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let Some(name) = name else {
        return bad_request("name is required and must be UTF-8");
    };
    let preconditions = preconditions(req.headers());
    match place_upload(
        &s,
        &asker,
        Op::Upload,
        path,
        name,
        on_conflict,
        preconditions,
        req,
    )
    .await
    {
        Ok(placed) => upload_response(&placed),
        Err(r) => r,
    }
}

/// `PUT /__serv/api/fs/edit?path=<dir>&name=<name>&onConflict=fail|overwrite`: saves the body,
/// UTF-8 text of at most 1 MiB (and `--max-upload`), as the file `name` in `path`. Needs `edit`
/// there and nothing else. `onConflict` defaults to `fail`; `rename` is a 400. The folder rules, the
/// target check and `If-Match` run before the body is read. The body is then buffered (the cap
/// makes that safe), checked, and goes through the same code as an upload.
/// Answers 200 with the `Entry` and its `ETag`, for a new file and a replaced one. Preconditions
/// (`If-Match` and the others) are checked as for an upload: 412 `conflict`.
pub async fn edit(State(s): State<AppState>, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(r) = guard(&s, &asker, Op::Edit, Door::Api, req.headers(), req.uri()) {
        return r;
    }
    let mut path = String::from("/");
    let mut name = None;
    for (key, raw) in raw_params(req.uri().query()) {
        match key.as_str() {
            "path" => path = raw_path(raw),
            "name" => name = decode_value(raw),
            _ => {}
        }
    }
    let on_conflict = match on_conflict_param(req.uri().query(), OnConflict::Fail) {
        Ok(OnConflict::Rename) => return bad_request("onConflict must be fail or overwrite"),
        Ok(c) => c,
        Err(r) => return r,
    };
    let Some(name) = name else {
        return bad_request("name is required and must be UTF-8");
    };
    if name.contains('/') {
        return bad_request("name must be a single file name");
    }
    if req.headers().contains_key(header::CONTENT_RANGE) {
        return bad_request("partial uploads are not supported");
    }
    let preconditions = preconditions(req.headers());
    // The folder rules, the existence check and `If-Match` run before the body is read, so a 403,
    // 404, 409 or 412 never costs the server a 1 MiB read.
    let ctx = ctx(&s, asker.caller.clone());
    let up = match prepare(&ctx, Op::Edit, path, name, on_conflict, preconditions).await {
        Ok(up) => up,
        Err(e) => return write_error(&s, &asker, e),
    };
    let declared = content_length(req.headers());
    let text = match read_edit_body(&s, &asker, declared, req.into_body()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    // `finish_upload` rechecks the edit target and preconditions under its placement lock.
    match stream_into_place(ctx, up, s.config.max_upload_bytes(), Body::from(text))
        .await
        .map_err(|e| write_error(&s, &asker, e))
    {
        Ok(placed) => upload_response(&placed),
        Err(r) => r,
    }
}

/// The request's `Content-Length`, when it is there and a number.
pub(crate) fn content_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
}

/// Reads the body of an edit (`PUT /__serv/api/fs/edit`, or a WebDAV `PUT` that runs as an
/// edit): at most 1 MiB, or `--max-upload` when that is smaller, and UTF-8 text. `declared` is
/// the length the client announced; one over the cap is refused before a byte is read. A failure
/// is already the response to send.
pub(crate) async fn read_edit_body(
    s: &AppState,
    asker: &Asker,
    declared: Option<u64>,
    body: Body,
) -> Result<Vec<u8>, Response> {
    let cap = s
        .config
        .max_upload_bytes()
        .map_or(write::EDIT_MAX_BYTES, |m| m.min(write::EDIT_MAX_BYTES));
    let too_large = || {
        if cap < write::EDIT_MAX_BYTES {
            write_error(s, asker, WriteError::TooLarge)
        } else {
            super::error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                "text files over 1 MiB can't be edited here",
            )
        }
    };
    if declared.is_some_and(|len| len > cap) {
        return Err(too_large());
    }
    let mut text = Vec::new();
    let mut stream = body.into_data_stream();
    while let Some(chunk) = next_upload_chunk(&mut stream, s.config.conn_limits.body_idle_timeout)
        .await
        .map_err(|e| write_error(s, asker, e))?
    {
        let Ok(chunk) = chunk else {
            return Err(bad_request("the upload was interrupted"));
        };
        if text.len() as u64 + chunk.len() as u64 > cap {
            return Err(too_large());
        }
        text.extend_from_slice(&chunk);
    }
    if std::str::from_utf8(&text).is_err() {
        return Err(bad_request("the body must be UTF-8 text"));
    }
    Ok(text)
}

/// The answer of a finished API upload: 200 with the `Entry` and its `ETag`.
fn upload_response(placed: &write::Placed) -> Response {
    let mut res = super::json_ok(&placed.entry);
    set_etag(&mut res, &placed.etag);
    res
}

/// The request's `If-Match`, `If-None-Match` and `If-Unmodified-Since`. Repeated lists are
/// joined, and a date that doesn't parse is ignored (RFC 9110 section 13.1.4).
pub(crate) fn preconditions(headers: &HeaderMap) -> Preconditions {
    let list = |name| {
        let mut values = headers.get_all(name).iter();
        let first = values.next()?;
        let mut out = String::from_utf8_lossy(first.as_bytes()).into_owned();
        for v in values {
            out.push(',');
            out.push_str(&String::from_utf8_lossy(v.as_bytes()));
        }
        Some(out)
    };
    Preconditions {
        if_match: list(header::IF_MATCH),
        if_none_match: list(header::IF_NONE_MATCH),
        if_unmodified_since: headers
            .get(header::IF_UNMODIFIED_SINCE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| httpdate::parse_http_date(v.trim()).ok()),
    }
}

pub(crate) fn set_etag(res: &mut Response, etag: &str) {
    if let Ok(v) = header::HeaderValue::from_str(etag) {
        res.headers_mut().insert(header::ETAG, v);
    }
}

/// Whether a raw `PUT` on a file's own path is an upload. All four must hold: a user with a
/// password is defined, some rule grants `upload` (to anyone, to users or to a named user;
/// another write operation alone would make every `PUT` a 403), there is no `-P` proxy (a `PUT`
/// on a missing path belongs to the upstream) and the root is a folder. Fixed for the life of
/// the server. When it is off, a `PUT` there is the usual 405 (or the proxy), as before.
pub fn raw_put_on(s: &AppState) -> bool {
    s.users.has_passwords()
        && s.access.any_upload()
        && s.config.proxy.is_none()
        && s.roots.file().is_none()
}

/// `PUT <path>`: saves the body as the file the URL names, like `PUT /__serv/api/fs/upload`
/// with `path=/&name=<the decoded path>` (see [`raw_put_on`]). Replaces an existing file by
/// default (`onConflict=overwrite`, which is a 409 for a caller without `delete`); `?onConflict`
/// takes `fail` or `rename` as on the API. Answers 201 with `Location`, `ETag` and the `Entry`
/// for a new file, 204 with `ETag` for a replaced one. Every refusal comes before the body is
/// read, so an `Expect: 100-continue` client never sends the file.
pub async fn put(s: &AppState, req: Request) -> Response {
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
        Err(e) => return super::path_error(e),
    };
    let on_conflict = match on_conflict_param(req.uri().query(), OnConflict::Overwrite) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let preconditions = preconditions(req.headers());
    let placed = match place_upload(
        s,
        &asker,
        Op::Upload,
        "/".into(),
        name,
        on_conflict,
        preconditions,
        req,
    )
    .await
    {
        Ok(p) => p,
        Err(r) => return r,
    };
    put_response(s, &placed)
}

/// The answer of a finished raw upload: 201 with `Location`, `ETag` and the `Entry` for a new
/// file, 204 with `ETag` for a replaced one.
fn put_response(s: &AppState, placed: &write::Placed) -> Response {
    let mut res = if placed.replaced {
        let mut res = Response::new(Body::empty());
        *res.status_mut() = StatusCode::NO_CONTENT;
        res
    } else {
        let mut res = super::json_ok(&placed.entry);
        *res.status_mut() = StatusCode::CREATED;
        let mut loc = String::new();
        for seg in placed.entry.path.split('/').filter(|s| !s.is_empty()) {
            loc.push('/');
            loc.push_str(&crate::files::encode_segment(seg));
        }
        if let Ok(v) = header::HeaderValue::from_str(&s.config.path_prefix.join(&loc)) {
            res.headers_mut().insert(header::LOCATION, v);
        }
        res
    };
    set_etag(&mut res, &placed.etag);
    res
}

/// The `onConflict` query value: `default` when it isn't given, a 400 when it isn't `fail`,
/// `overwrite` or `rename`. The last one given counts.
pub(crate) fn on_conflict_param(
    query: Option<&str>,
    default: OnConflict,
) -> Result<OnConflict, Response> {
    let mut found = None;
    for (key, raw) in raw_params(query) {
        if key == "onConflict" {
            found = Some(match raw {
                "fail" => Some(OnConflict::Fail),
                "overwrite" => Some(OnConflict::Overwrite),
                "rename" => Some(OnConflict::Rename),
                _ => None,
            });
        }
    }
    match found {
        None => Ok(default),
        Some(Some(c)) => Ok(c),
        Some(None) => Err(bad_request("onConflict must be fail, overwrite or rename")),
    }
}

/// The shared tail of every upload route, once the guards and the query are done: refuses a
/// declared length over `--max-upload`, then checks the target, streams `req`'s body to a part
/// file and moves it into place. Nothing reads the body before the checks pass. `path` and
/// `name` are as the API takes them (`name` may hold `/` to reach into subfolders). A failure is
/// already the response to send. `preconditions` are checked with the target, before the body is
/// read, and again just before the move (412 `conflict`). `op` is `Upload`, or `Edit` for
/// [`edit`], which has already read and checked its body.
#[allow(clippy::too_many_arguments)]
async fn place_upload(
    s: &AppState,
    asker: &Asker,
    op: Op,
    path: String,
    name: String,
    on_conflict: OnConflict,
    preconditions: Preconditions,
    req: Request,
) -> Result<write::Placed, Response> {
    // A range upload would save a fragment as the whole file (RFC 9110 section 14.4).
    if req.headers().contains_key(header::CONTENT_RANGE) {
        return Err(bad_request("partial uploads are not supported"));
    }
    let max = s.config.max_upload_bytes();
    let declared = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if let (Some(max), Some(len)) = (max, declared)
        && len > max
    {
        return Err(write_error(s, asker, WriteError::TooLarge));
    }
    let ctx = ctx(s, asker.caller.clone());
    do_upload(
        ctx,
        op,
        path,
        name,
        on_conflict,
        preconditions,
        max,
        req.into_body(),
    )
    .await
    .map_err(|e| write_error(s, asker, e))
}

#[allow(clippy::too_many_arguments)]
async fn do_upload(
    ctx: Ctx,
    op: Op,
    path: String,
    name: String,
    on_conflict: OnConflict,
    preconditions: Preconditions,
    max: Option<u64>,
    body: Body,
) -> WriteResult<write::Placed> {
    let up = prepare(&ctx, op, path, name, on_conflict, preconditions).await?;
    stream_into_place(ctx, up, max, body).await
}

/// Runs the folder rules, the existence check and the preconditions for `op`, before any body is
/// read. Nothing is written: the part file is only named.
pub(crate) async fn prepare(
    ctx: &Ctx,
    op: Op,
    path: String,
    name: String,
    on_conflict: OnConflict,
    preconditions: Preconditions,
) -> WriteResult<write::UploadTarget> {
    let c = ctx.clone();
    blocking(move || match op {
        Op::Edit => write::prepare_edit(&c, &path, &name, on_conflict, preconditions),
        _ => write::prepare_upload(&c, &path, &name, on_conflict, preconditions),
    })
    .await
}

/// Streams `body` into the part file of a prepared target, then moves it into place (which
/// checks the preconditions again, just before the rename).
pub(crate) async fn stream_into_place(
    ctx: Ctx,
    up: write::UploadTarget,
    max: Option<u64>,
    body: Body,
) -> WriteResult<write::Placed> {
    // The part file starts private when a mode will be set on it, so nobody can open it early.
    let private = ctx.upload_mode.is_some() || up.permissions.is_some();
    let (file, up) = {
        let c = ctx.clone();
        blocking(move || Ok((write::open_part(&c, &up, private)?, up))).await?
    };
    let _guard = PartGuard::new(&ctx, &up);
    let mut file = tokio::fs::File::from_std(file);
    let mut stream = body.into_data_stream();
    let mut written: u64 = 0;
    while let Some(chunk) = next_upload_chunk(&mut stream, ctx.body_idle_timeout).await? {
        let chunk = chunk.map_err(|_| WriteError::BadRequest("the upload was interrupted"))?;
        written += chunk.len() as u64;
        if max.is_some_and(|m| written > m) {
            return Err(WriteError::TooLarge);
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    // With a mode to set, `finish_upload` syncs after setting it, so skip this one.
    if !private {
        file.sync_all().await?;
    }
    let file = file.into_std().await;
    blocking(move || write::finish_upload(&ctx, &up, file)).await
}

pub(super) async fn next_upload_chunk(
    stream: &mut axum::body::BodyDataStream,
    idle: std::time::Duration,
) -> WriteResult<Option<Result<bytes::Bytes, axum::Error>>> {
    tokio::time::timeout(idle, async {
        loop {
            match stream.next().await {
                Some(Ok(chunk)) if chunk.is_empty() => continue,
                next => return next,
            }
        }
    })
    .await
    .map_err(|_| WriteError::BodyIdle)
}

#[derive(Deserialize)]
struct MkdirBody {
    path: String,
    name: String,
}

pub async fn mkdir(State(s): State<AppState>, req: Request) -> Response {
    let asker = Asker::of(&req);
    let b: MkdirBody = match guarded_json(&s, &asker, Op::Mkdir, req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let ctx = ctx(&s, asker.caller.clone());
    match blocking(move || write::mkdir(&ctx, &b.path, &b.name)).await {
        Ok(entry) => super::json_ok(&entry),
        Err(e) => write_error(&s, &asker, e),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameBody {
    path: String,
    new_name: String,
}

pub async fn rename(State(s): State<AppState>, req: Request) -> Response {
    let asker = Asker::of(&req);
    let b: RenameBody = match guarded_json(&s, &asker, Op::Rename, req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let ctx = ctx(&s, asker.caller.clone());
    match blocking(move || write::rename(&ctx, &b.path, &b.new_name)).await {
        Ok(entry) => super::json_ok(&entry),
        Err(e) => write_error(&s, &asker, e),
    }
}

#[derive(Deserialize)]
struct DeleteBody {
    path: String,
    #[serde(default)]
    recursive: bool,
    /// The caller was told the entry would go to the trash: refuse rather than delete for good.
    #[serde(default)]
    trash: bool,
}

const NO_TRASH: &str = "serv isn't running with --trash, so this delete would be permanent; \
                        nothing was deleted";

pub async fn delete(State(s): State<AppState>, req: Request) -> Response {
    let asker = Asker::of(&req);
    let b: DeleteBody = match guarded_json(&s, &asker, Op::Delete, req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let ctx = ctx(&s, asker.caller.clone());
    if b.trash && !ctx.trash {
        return write_error(&s, &asker, WriteError::Conflict(NO_TRASH));
    }
    match blocking(move || write::delete(&ctx, &b.path, b.recursive)).await {
        Ok(()) => super::json_ok(&json!({ "ok": true })),
        Err(e) => write_error(&s, &asker, e),
    }
}

pub(crate) fn ctx(s: &AppState, caller: Caller) -> Ctx {
    Ctx {
        roots: s.roots.clone(),
        target_locks: s.target_locks.clone(),
        partials: s.partials.clone(),
        body_idle_timeout: s.config.conn_limits.body_idle_timeout,
        access: s.access.clone(),
        caller,
        names: s.names.clone(),
        show_dir: s.config.show_dir,
        follow_external: s.config.follow_external_symlinks,
        mimetypes: s.config.mimetypes.clone(),
        upload_mode: s.config.upload_mode,
        sibling_exts: [(s.config.brotli, "br"), (s.config.gzip, "gz")]
            .into_iter()
            .filter_map(|(on, ext)| on.then_some(ext))
            .collect(),
        webdav: s.config.webdav,
        trash: s.config.trash().is_some(),
    }
}

/// Which route family a request came in by. The raw door has no `X-Serv-Write` header to
/// lean on, so it holds a stricter line elsewhere (see [`guard`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Door {
    /// `/__serv/api/fs/*`.
    Api,
    /// `PUT` on a file's own path, see [`put`]. It is also the door of the WebDAV write verbs
    /// under `/dav/` (see [`crate::dav::door`]): those clients can't send `X-Serv-Write` either.
    /// With no header to tell a script from another site, only a password sign-in opens it.
    RawPut,
}

/// The write guards, in order, for `Door::Api`:
///
/// 1. Some write operation is on (`--write` or an `--allow-*` flag): else 403 `write_disabled`.
/// 2. The caller holds this route's `op` in some rule: else 401 for a caller who isn't signed in
///    when a user is defined (signing in could help), else 403 `forbidden`, naming the operation
///    and the flag that would allow it. Needs no path yet, so an upload is refused before its
///    body is read. Moves use [`guard_move`] for this step.
/// 3. The `X-Serv-Write: 1` header.
/// 4. A same-origin `Origin` when one is sent.
/// 5. For a request that isn't signed in with a password, a literal IP or `localhost` host (DNS
///    rebinding). That holds for every anonymous write, with or without users defined, and for a
///    caller named by the `--auth-header` header. It is skipped with
///    `--allowed-hosts`, because the host layer (`crate::layers::apply`) has already refused
///    every other name.
///
/// `Door::RawPut` (a `PUT` on a file's own path) swaps step 3 for two checks that don't need a
/// custom header. A `PUT` can't come from a form and is always preflighted cross-origin, and
/// serv never approves that preflight. The order is 1, then the caller must be signed in **by
/// password** (a 401 for anyone else, even where a rule grants `anyone` the operation), then 2,
/// 4, a `Sec-Fetch-Site` of `same-origin` or `none` when one is sent (a browser holding cached
/// Basic credentials would replay them for another site, as it would a cookie), then 5, which
/// such a caller never reaches a refusal in. Only a valid `Authorization` makes a caller
/// signed in for this door: a name from the `--auth-header` header is ambient, like a cookie,
/// and is refused with the same 401. If serv ever gets cookies, a session must not count here
/// either.
///
/// What follows is per path: [`crate::write`] checks the folder as asked, then its real
/// location, against the folder rules. A refusal there is 401 or 403 the same way as in step 2.
/// An upload's path is in the query (or, raw, the URL), so that check also runs before its body
/// is read.
pub(crate) fn guard(
    s: &AppState,
    asker: &Asker,
    op: Op,
    door: Door,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<(), Response> {
    guard_with_ops(s, asker, op, door, headers, uri, |ops| ops.contains(op))
}

/// The move guard accepts rename anywhere, or both delete and upload anywhere.
/// The move itself checks the grants at the source and destination.
pub(crate) fn guard_move(
    s: &AppState,
    asker: &Asker,
    door: Door,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<(), Response> {
    guard_with_ops(s, asker, Op::Rename, door, headers, uri, |ops| {
        ops.contains(Op::Rename) || (ops.contains(Op::Delete) && ops.contains(Op::Upload))
    })
}

/// The copy guard accepts upload or mkdir anywhere. The copy checks each folder.
pub(crate) fn guard_copy(
    s: &AppState,
    asker: &Asker,
    door: Door,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<(), Response> {
    guard_with_ops(s, asker, Op::Upload, door, headers, uri, |ops| {
        ops.contains(Op::Upload) || ops.contains(Op::Mkdir)
    })
}

fn guard_with_ops(
    s: &AppState,
    asker: &Asker,
    op: Op,
    door: Door,
    headers: &HeaderMap,
    uri: &Uri,
    permits: impl FnOnce(Ops) -> bool,
) -> Result<(), Response> {
    let deny = |msg: &str| Err(super::error(StatusCode::FORBIDDEN, "write_disabled", msg));
    if !s.access.any_write() {
        return deny("write mode is off; start serv with --write or an --allow-* flag");
    }
    if door == Door::RawPut && !asker.caller.by_password() {
        return Err(match asker.caller {
            Caller::Anonymous => authz::refuse(
                s,
                asker,
                format!("{op} needs a signed-in user; start serv with --auth"),
            ),
            // `refuse` would call a named caller's refusal a 403, but a password would help.
            Caller::User(_) | Caller::Proxied(_) => authz::unauthorized(asker.challenge),
        });
    }
    if !permits(s.access.ops_anywhere(&asker.caller)) {
        return Err(authz::refuse(
            s,
            asker,
            format!("{op} is not allowed; start serv with --allow-{op} or --write"),
        ));
    }
    if door == Door::Api && headers.get("x-serv-write").map(|v| v.as_bytes()) != Some(b"1") {
        return deny("missing X-Serv-Write: 1 header");
    }
    if !origin_allowed(headers, uri) {
        return deny("cross-origin writes are refused");
    }
    if door == Door::RawPut && !fetch_site_allowed(headers) {
        return deny("cross-origin writes are refused");
    }
    // Without a password, a DNS-rebound hostname would make an attacker's page same-origin (a
    // proxy may sign a visitor in without being asked to). With `--allowed-hosts` the host layer
    // has already refused every name that isn't listed. The gate holds a proxy's name to this on
    // every request; the check is repeated here so that the guard stands on its own.
    if !asker.caller.by_password()
        && s.config.allowed_hosts.is_none()
        && !host_is_literal(headers, uri)
    {
        return deny(if asker.caller == Caller::Anonymous {
            "writes that aren't signed in need an IP address or localhost in the URL, \
             or a hostname listed in --allowed-hosts"
        } else {
            "writes signed in by the proxy header need an IP address or localhost in the URL, \
             or the hostname listed in --allowed-hosts"
        });
    }
    Ok(())
}

/// True when no `Sec-Fetch-Site` is sent (not a browser), or it is `same-origin` or `none`
/// (typed in the address bar). `same-site` and `cross-site` fail, and so does anything else.
pub(crate) fn fetch_site_allowed(headers: &HeaderMap) -> bool {
    match headers.get("sec-fetch-site") {
        None => true,
        Some(v) => {
            let v = v.as_bytes();
            v.eq_ignore_ascii_case(b"same-origin") || v.eq_ignore_ascii_case(b"none")
        }
    }
}

/// True when no `Origin` is sent, or it matches the request's host: the `Host` header, else
/// the URI authority (HTTP/2 sends `:authority` and no `Host`).
pub(crate) fn origin_allowed(headers: &HeaderMap, uri: &Uri) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    match (origin.to_str().ok(), request_host(headers, uri)) {
        (Some(origin), Some(host)) => origin_matches(origin, host),
        _ => false,
    }
}

/// Whether `origin` (`scheme://host[:port]`) names the same host and port as `host`.
pub(crate) fn origin_matches(origin: &str, host: &str) -> bool {
    let Some((scheme, authority)) = origin.split_once("://") else {
        return false;
    };
    let scheme = scheme.to_ascii_lowercase();
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    if authority.contains('/') {
        return false;
    }
    normalize_authority(authority, &scheme) == normalize_authority(host, &scheme)
}

/// Lowercases an authority and drops the scheme's default port.
fn normalize_authority(authority: &str, scheme: &str) -> String {
    let a = authority.to_ascii_lowercase();
    let default = match scheme {
        "http" => ":80",
        "https" => ":443",
        _ => return a,
    };
    match a.strip_suffix(default) {
        Some(stripped) => stripped.to_string(),
        None => a,
    }
}

/// Runs the guards for `op`, then reads and parses a small JSON body.
async fn guarded_json<T: DeserializeOwned>(
    s: &AppState,
    asker: &Asker,
    op: Op,
    req: Request,
) -> Result<T, Response> {
    guard(s, asker, op, Door::Api, req.headers(), req.uri())?;
    read_json(req).await
}

/// Reads and parses a small JSON body after the request guard passes.
async fn read_json<T: DeserializeOwned>(req: Request) -> Result<T, Response> {
    let bytes = axum::body::to_bytes(req.into_body(), MAX_JSON_BODY)
        .await
        .map_err(|_| bad_request("unreadable or oversized body"))?;
    serde_json::from_slice(&bytes).map_err(|e| bad_request(&format!("invalid JSON body: {e}")))
}

/// Runs blocking filesystem work off the async runtime.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> WriteResult<T> + Send + 'static,
) -> WriteResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(WriteError::Io(std::io::Error::other(e))))
}

/// Fully decodes a query value (`+` is a space). `None` for invalid UTF-8.
fn decode_value(raw: &str) -> Option<String> {
    let plus = raw.replace('+', " ");
    percent_decode_str(&plus)
        .decode_utf8()
        .ok()
        .map(|c| c.into_owned())
}

fn bad_request(message: &str) -> Response {
    super::error(StatusCode::BAD_REQUEST, "bad_request", message)
}

pub(crate) fn write_error(s: &AppState, asker: &Asker, e: WriteError) -> Response {
    match e {
        WriteError::Path(p) => super::path_error(p),
        WriteError::BadRequest(m) => bad_request(m),
        WriteError::Forbidden(m) => super::error(StatusCode::FORBIDDEN, "forbidden", m),
        WriteError::Denied { op, folder } => {
            authz::refuse(s, asker, format!("{op} is not allowed in {folder}"))
        }
        WriteError::Conflict(m) => super::error(StatusCode::CONFLICT, "conflict", m),
        WriteError::Precondition => super::error(
            StatusCode::PRECONDITION_FAILED,
            "conflict",
            "the file changed, or the precondition doesn't hold",
        ),
        WriteError::TooLarge => super::error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "the upload exceeds --max-upload",
        ),
        WriteError::BodyIdle => super::error(
            StatusCode::REQUEST_TIMEOUT,
            "timeout",
            "the upload body stopped sending bytes",
        ),
        WriteError::Busy => {
            let mut response = super::error(
                StatusCode::SERVICE_UNAVAILABLE,
                "busy",
                "the partial upload registry is full",
            );
            response.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from_static(write::partial::SLOT_RETRY_AFTER),
            );
            response
        }
        WriteError::Io(e) => {
            tracing::warn!("write failed: {e}");
            super::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "the write failed",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue, Uri, header};

    use super::{Door, fetch_site_allowed, guard, host_is_literal, origin_allowed, origin_matches};
    use crate::access::{Caller, Op};

    #[test]
    fn sec_fetch_site_values() {
        let check = |v: Option<&str>| {
            let mut h = HeaderMap::new();
            if let Some(v) = v {
                h.insert("sec-fetch-site", HeaderValue::from_str(v).unwrap());
            }
            fetch_site_allowed(&h)
        };
        for ok in [None, Some("same-origin"), Some("none"), Some("Same-Origin")] {
            assert!(check(ok), "{ok:?}");
        }
        for bad in [
            Some("cross-site"),
            Some("same-site"),
            Some(""),
            Some("bogus"),
        ] {
            assert!(!check(bad), "{bad:?}");
        }
    }

    /// With `--write` and a user, an anonymous caller is refused on the raw door whatever the
    /// host is (a literal IP or a hostname), and whatever `anyone` holds.
    #[test]
    fn the_raw_door_refuses_an_anonymous_caller() {
        use crate::access::{Access, Grants, Ops, Rule, User, Users};
        use crate::api::authz::Asker;
        use crate::config::Config;
        use crate::state::AppState;

        let tmp = tempfile::tempdir().unwrap();
        let mut s = AppState::new(Config::for_root(tmp.path()), None).unwrap();
        s.users = Users::new(vec![User::parse("alice:pw-a").unwrap()])
            .unwrap()
            .into();
        // `anyone` may upload, like a drop box.
        s.access = Access::from_rules(vec![Rule {
            folder: std::path::PathBuf::new(),
            grants: Grants::anyone(Ops::ALL),
        }])
        .into();
        let asker = Asker {
            caller: Caller::Anonymous,
            challenge: true,
        };
        for host in ["127.0.0.1:8080", "localhost", "evil.example"] {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, HeaderValue::from_str(host).unwrap());
            let uri: Uri = "/n.txt".parse().unwrap();
            let r = guard(&s, &asker, Op::Upload, Door::RawPut, &h, &uri).unwrap_err();
            assert_eq!(r.status(), 401, "{host}");
            // The API door would let the literal hosts through the header check, given it.
            h.insert("x-serv-write", HeaderValue::from_static("1"));
            let api = guard(&s, &asker, Op::Upload, Door::Api, &h, &uri);
            assert_eq!(api.is_ok(), host != "evil.example", "{host}");
        }
    }

    /// A server where alice has a password and every user holds every operation.
    fn alice_may_write(root: &std::path::Path) -> crate::state::AppState {
        use crate::access::{Access, Grants, Ops, Rule, User, Users};
        use crate::config::Config;
        use crate::state::AppState;

        let mut s = AppState::new(Config::for_root(root), None).unwrap();
        s.users = Users::new(vec![User::parse("alice:pw-a").unwrap()])
            .unwrap()
            .into();
        s.access = Access::from_rules(vec![Rule {
            folder: std::path::PathBuf::new(),
            grants: Grants::users(Ops::ALL),
        }])
        .into();
        s
    }

    /// A name from the proxy header writes through the API door, with all its guards, and never
    /// through the raw door.
    #[tokio::test]
    async fn a_header_identity_passes_the_api_door_only() {
        use super::guard_move;
        use crate::api::authz::Asker;

        let tmp = tempfile::tempdir().unwrap();
        let mut s = alice_may_write(tmp.path());
        let proxied = Asker {
            caller: Caller::Proxied("alice".into()),
            challenge: true,
        };
        let user = Asker {
            caller: Caller::User("alice".into()),
            challenge: true,
        };
        let uri: Uri = "/n.txt".parse().unwrap();
        let headers = |pairs: &[(&'static str, &'static str)]| {
            let mut h = HeaderMap::new();
            for &(name, value) in pairs {
                h.insert(name, HeaderValue::from_static(value));
            }
            h
        };
        async fn refusal(r: Result<(), axum::response::Response>) -> (u16, serde_json::Value) {
            let res = r.unwrap_err();
            let status = res.status().as_u16();
            let body = axum::body::to_bytes(res.into_body(), 4096).await.unwrap();
            (status, serde_json::from_slice(&body).unwrap())
        }

        for h in [
            headers(&[("host", "127.0.0.1:1")]),
            headers(&[("host", "127.0.0.1:1"), ("origin", "http://127.0.0.1:1")]),
            headers(&[("host", "127.0.0.1:1"), ("sec-fetch-site", "none")]),
            headers(&[("host", "127.0.0.1:1"), ("x-serv-write", "1")]),
        ] {
            let r = guard(&s, &proxied, Op::Upload, Door::RawPut, &h, &uri);
            let (status, body) = refusal(r).await;
            assert_eq!(status, 401, "{h:?}");
            assert_eq!(body["error"], "unauthorized", "{h:?}");
            let r = guard_move(&s, &proxied, Door::RawPut, &h, &uri);
            assert_eq!(refusal(r).await.0, 401, "{h:?}");
            assert!(guard(&s, &user, Op::Upload, Door::RawPut, &h, &uri).is_ok());
            assert!(guard_move(&s, &user, Door::RawPut, &h, &uri).is_ok());
        }

        let api = |s: &crate::state::AppState, asker: &Asker, h: &HeaderMap| {
            guard(s, asker, Op::Upload, Door::Api, h, &uri)
        };
        let ok = headers(&[("host", "127.0.0.1:1"), ("x-serv-write", "1")]);
        assert!(api(&s, &proxied, &ok).is_ok());

        let h = headers(&[("host", "127.0.0.1:1")]);
        let (status, body) = refusal(api(&s, &proxied, &h)).await;
        assert_eq!((status, &body["error"]), (403, &"write_disabled".into()));

        let h = headers(&[
            ("host", "127.0.0.1:1"),
            ("x-serv-write", "1"),
            ("origin", "http://evil.example"),
        ]);
        assert_eq!(refusal(api(&s, &proxied, &h)).await.0, 403);

        let named = headers(&[("host", "files.example"), ("x-serv-write", "1")]);
        let (status, body) = refusal(api(&s, &proxied, &named)).await;
        assert_eq!(status, 403);
        assert_eq!(
            body["message"],
            "writes signed in by the proxy header need an IP address or localhost in the URL, \
             or the hostname listed in --allowed-hosts"
        );
        assert!(api(&s, &user, &named).is_ok());

        std::sync::Arc::make_mut(&mut s.config).allowed_hosts = Some(vec!["files.example".into()]);
        assert!(api(&s, &proxied, &named).is_ok());
    }

    /// Every way into the raw door, through the dispatcher that serves it.
    #[tokio::test]
    async fn the_raw_routes_refuse_a_header_identity() {
        use axum::body::Body;
        use axum::extract::{Request, State};

        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("old.txt"), "old").unwrap();
        let s = alice_may_write(tmp.path());
        for (method, path) in [
            ("PUT", "/new.txt"),
            ("PUT", "/old.txt"),
            ("PATCH", "/new.txt"),
            ("HEAD", "/new.txt?upload"),
        ] {
            let mut req = Request::builder()
                .method(method)
                .uri(path)
                .header(header::HOST, "127.0.0.1:1")
                .header("upload-offset", "0")
                .header("upload-length", "3")
                .body(Body::from("new"))
                .unwrap();
            req.extensions_mut().insert(Caller::Proxied("alice".into()));
            let res = crate::files::handle(State(s.clone()), req).await;
            assert_eq!(res.status(), 401, "{method} {path}");
        }
        let names: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["old.txt"]);
        let old = std::fs::read_to_string(tmp.path().join("old.txt")).unwrap();
        assert_eq!(old, "old");
    }

    #[test]
    fn literal_hosts() {
        let uri: Uri = "/".parse().unwrap();
        let check = |host: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, HeaderValue::from_str(host).unwrap());
            host_is_literal(&h, &uri)
        };
        for ok in [
            "127.0.0.1:8080",
            "192.168.1.20",
            "[::1]:9000",
            "[fe80::1]",
            "localhost:8080",
            "LOCALHOST",
            "app.localhost:1",
        ] {
            assert!(check(ok), "{ok}");
        }
        for bad in [
            "evil.example:8080",
            "evil.example",
            "127.0.0.1.evil.example",
            "localhost.evil.example",
            "[::1",
            "",
        ] {
            assert!(!check(bad), "{bad}");
        }
        assert!(!host_is_literal(&HeaderMap::new(), &uri));
    }

    /// HTTP/2 requests carry the host in `:authority` (the URI) and send no `Host` header.
    #[test]
    fn h2_authority_without_host_header() {
        let uri: Uri = "https://127.0.0.1:8443/__serv/api/fs/mkdir"
            .parse()
            .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://127.0.0.1:8443"),
        );
        assert!(origin_allowed(&headers, &uri));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        assert!(!origin_allowed(&headers, &uri));
    }

    #[test]
    fn host_header_wins_over_uri_authority() {
        let uri: Uri = "/__serv/api/fs/mkdir".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:8080"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:8080"),
        );
        assert!(origin_allowed(&headers, &uri));
        headers.remove(header::HOST);
        assert!(!origin_allowed(&headers, &uri), "no host at all is refused");
        headers.remove(header::ORIGIN);
        assert!(origin_allowed(&headers, &uri), "no Origin is allowed");
    }

    #[test]
    fn origins() {
        assert!(origin_matches("http://127.0.0.1:8080", "127.0.0.1:8080"));
        assert!(origin_matches("http://LOCALHOST", "localhost:80"));
        assert!(origin_matches("https://h:443", "h"));
        assert!(origin_matches("http://[::1]:9000", "[::1]:9000"));
        assert!(!origin_matches("http://127.0.0.1:8081", "127.0.0.1:8080"));
        assert!(!origin_matches("http://evil.example", "127.0.0.1:8080"));
        assert!(!origin_matches("null", "127.0.0.1:8080"));
        assert!(!origin_matches("https://h", "h:80"));
    }
}
