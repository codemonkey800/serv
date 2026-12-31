//! `DELETE` under `/dav/`: removes a file or a folder tree (D12).
//!
//! `write::delete(path, recursive = true)`, so the `delete` permission, pinned folders (those
//! with a rule of their own), hidden names and the mount root are refused exactly as for
//! `POST /__serv/api/fs/delete`. A symlink goes alone, never its target. 204 on success.

use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;

use super::door::{self, Depth, Touch, Verb};
use crate::access::Op;
use crate::api::authz::{self, Asker};
use crate::api::error as json_error;
use crate::api::fs::{blocking, ctx};
use crate::state::AppState;
use crate::write;

/// Answers `DELETE` for a caller the write door is open to (see [`super::door::is_open`]).
pub async fn handle(s: &AppState, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(res) = door::guard(s, &asker, Op::Delete, req.headers(), req.uri()) {
        return res;
    }
    let rest = door::rest(req.uri().path()).to_owned();
    if let Err(res) = door::refuse_probe(&rest, false) {
        return res;
    }
    if let Err(res) = door::refuse_top(s, &rest) {
        return res;
    }
    let depth = match door::depth(req.headers()) {
        Ok(d) => d,
        Err(res) => return res,
    };
    // A folder goes with everything in it, so a `Depth` that says otherwise is a 400 (RFC 4918
    // 9.6.1). A file ignores it. Only a folder the caller can read is looked at: for any other
    // path the delete itself gives the answer.
    if matches!(depth, Some(Depth::Zero | Depth::One)) && is_folder(s, &asker, &rest).await {
        return json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "DELETE on a folder needs Depth: infinity",
        );
    }
    // A folder takes every lock below it; for a file `Tree` is the same as `Member`.
    if let Err(res) =
        door::lock_gate(s, &asker, req.headers(), &rest, &[(Touch::Tree, &rest)]).await
    {
        return res;
    }
    let key = match door::lock_key(&rest) {
        Ok(k) => k,
        Err(res) => return res,
    };
    let write_ctx = ctx(s, asker.caller.clone());
    let path = rest.clone();
    match blocking(move || write::delete(&write_ctx, &path, true)).await {
        Ok(()) => {
            s.locks.forget_tree(&key);
            door::empty(StatusCode::NO_CONTENT)
        }
        Err(e) => door::error(s, &asker, e, Verb::Other),
    }
}

/// Whether `rest` is a real folder (not a link to one) that the caller can read.
async fn is_folder(s: &AppState, asker: &Asker, rest: &str) -> bool {
    authz::resolve_quiet(s, &asker.caller, rest)
        .await
        .is_some_and(|r| r.is_dir() && !r.is_symlink)
}
