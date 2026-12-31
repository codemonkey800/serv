//! `PUT` under `/dav/`: saves the body as a file (upload or edit, D4 to D8).
//!
//! The refusals come first and none of them reads the body, so an `Expect: 100-continue` client
//! never sends the file: [`door::guard`], the probe names, `Content-Range`, the rule for the
//! requested folder, the lock gate, the declared length against `--max-upload`, then
//! [`write::prepare_dav_put`] (the resolved folder rules, the target check and the preconditions).
//! Only then does the body stream into a part file
//! (an `upload`) or get buffered and checked as UTF-8 text (an `edit`, D5), and move into place.
//!
//! A `PUT` never creates folders (D7): a missing parent is a 409. 201 for a new file, 204 for a
//! replaced one, both with the file's `ETag`.

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;

use super::door::{self, Touch, Verb};
use crate::access::Op;
use crate::api::authz::Asker;
use crate::api::error as json_error;
use crate::api::fs as api_fs;
use crate::names::is_reserved;
use crate::state::AppState;
use crate::write::{self, OnConflict};

/// Answers `PUT` for a caller the write door is open to (see [`super::door::is_open`]).
pub async fn handle(s: &AppState, req: Request) -> Response {
    let asker = Asker::of(&req);
    let held = s.access.ops_anywhere(&asker.caller);
    // `upload`, or `edit` for a caller who has only that (D5). With neither, the refusal reads as
    // an `upload` one.
    let op = if !held.contains(Op::Upload) && held.contains(Op::Edit) {
        Op::Edit
    } else {
        Op::Upload
    };
    if let Err(r) = door::guard(s, &asker, op, req.headers(), req.uri()) {
        return r;
    }
    let raw = req.uri().path().to_owned();
    let rest = door::rest(&raw).to_owned();
    if let Err(r) = door::refuse_probe(&rest, true) {
        return r;
    }
    if let Err(r) = door::refuse_top(s, &rest) {
        return r;
    }
    if req
        .headers()
        .contains_key(axum::http::header::CONTENT_RANGE)
    {
        // A range upload would save a fragment as the whole file (RFC 9110 section 14.4).
        return json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "partial uploads are not supported",
        );
    }
    if rest.ends_with('/') {
        return json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "a PUT needs a file name, not a folder URL",
        );
    }
    let (parent, name) = match door::split(&rest) {
        Ok(p) => p,
        Err(r) => return r,
    };
    // The lock gate's path check answers a 404 for these names; a refused create is a 403.
    if is_reserved(&name) {
        return json_error(
            StatusCode::FORBIDDEN,
            "forbidden",
            "that name is reserved for serv",
        );
    }
    let on_conflict = match api_fs::on_conflict_param(req.uri().query(), OnConflict::Overwrite) {
        Ok(c) => c,
        Err(r) => return r,
    };

    // Check the folder as asked before consulting the filesystem or the lock table.
    let asked = match door::lock_key(&parent) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let ops = s.access.ops(&asker.caller, &asked);
    if !ops.contains(Op::Upload) && !ops.contains(Op::Edit) {
        let mut folder = String::from("/");
        for part in &asked {
            folder.push_str(&part.to_string_lossy());
            folder.push('/');
        }
        let e = write::WriteError::Denied {
            op: Op::Upload,
            folder,
        };
        return door::error(s, &asker, e, Verb::Put);
    }

    // A new file changes its folder, so a lock on the folder itself counts too (D25).
    let ctx = api_fs::ctx(s, asker.caller.clone());
    let exists = {
        let roots = s.roots.clone();
        let (parent, name) = (parent.clone(), name.clone());
        tokio::task::spawn_blocking(move || {
            roots
                .resolve_new(&parent, &name)
                .is_ok_and(|p| std::fs::symlink_metadata(p).is_ok())
        })
        .await
        .unwrap_or(false)
    };
    let scope = if exists { Touch::Path } else { Touch::Member };
    let tokens = match door::lock_gate(s, &asker, req.headers(), &rest, &[(scope, &rest)]).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let own_lock = door::own_lock(s, &asker, &rest, &tokens);

    let max = s.config.max_upload_bytes();
    let declared = declared_length(req.headers());
    if let (Some(max), Some(len)) = (max, declared)
        && len > max
    {
        return api_fs::write_error(s, &asker, write::WriteError::TooLarge);
    }
    let preconditions = api_fs::preconditions(req.headers());
    let (op, up) = {
        let (c, parent, name) = (ctx.clone(), parent.clone(), name.clone());
        let prepared = api_fs::blocking(move || {
            write::prepare_dav_put(&c, &parent, &name, on_conflict, preconditions, own_lock)
        })
        .await;
        match prepared {
            Ok(p) => p,
            Err(e) => return door::error(s, &asker, e, Verb::Put),
        }
    };
    let body = req.into_body();
    let placed = match op {
        Op::Edit => {
            let text = match api_fs::read_edit_body(s, &asker, declared, body).await {
                Ok(t) => t,
                Err(r) => return r,
            };
            api_fs::stream_into_place(ctx, up, max, Body::from(text)).await
        }
        _ => api_fs::stream_into_place(ctx, up, max, body).await,
    };
    let placed = match placed {
        Ok(p) => p,
        Err(e) => return door::error(s, &asker, e, Verb::Put),
    };
    let mut res = if placed.replaced {
        door::empty(StatusCode::NO_CONTENT)
    } else {
        let rel = format!("/{}", placed.entry.path.trim_start_matches('/'));
        door::created(&door::href(s, &rel, false))
    };
    api_fs::set_etag(&mut res, &placed.etag);
    res
}

/// The length the client announced: `Content-Length`, else `X-Expected-Entity-Length` (what
/// Finder sends with a chunked body).
fn declared_length(headers: &HeaderMap) -> Option<u64> {
    api_fs::content_length(headers).or_else(|| {
        headers
            .get("x-expected-entity-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
    })
}
