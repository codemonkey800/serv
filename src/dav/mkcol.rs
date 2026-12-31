//! `MKCOL` under `/dav/`: creates a folder (D11).
//!
//! `write::mkdir(parent, name)`, so the `mkdir` permission, hidden and reserved names and the
//! per-folder rules apply exactly as for `POST /__serv/api/fs/mkdir`. Answers 201 with a
//! `Location`; an existing name is 405, a missing parent 409 and a request body 415 (RFC 4918
//! 9.3.1).

use axum::body::to_bytes;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;

use super::door::{self, Touch, Verb};
use crate::access::Op;
use crate::api::authz::Asker;
use crate::api::error as json_error;
use crate::api::fs::{blocking, ctx};
use crate::state::AppState;
use crate::write;

/// Answers `MKCOL` for a caller the write door is open to (see [`super::door::is_open`]).
pub async fn handle(s: &AppState, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(res) = door::guard(s, &asker, Op::Mkdir, req.headers(), req.uri()) {
        return res;
    }
    let rest = door::rest(req.uri().path()).to_owned();
    if let Err(res) = door::refuse_probe(&rest, true) {
        return res;
    }
    if let Err(res) = door::refuse_top(s, &rest) {
        return res;
    }
    // The mount itself exists, which is a 405 for `MKCOL` rather than a bad name.
    if rest.trim_end_matches('/').is_empty() {
        return super::method_not_allowed_with("the name already exists");
    }
    let (parent, name) = match door::split(&rest) {
        Ok(p) => p,
        Err(res) => return res,
    };
    // Refuse reserved names early, before the lock gate (D9). `write::mkdir` enforces the
    // reserved-name rule too.
    if let Err(res) = door::refuse_reserved(&rest, &name) {
        return res;
    }
    if let Err(res) =
        door::lock_gate(s, &asker, req.headers(), &rest, &[(Touch::Member, &rest)]).await
    {
        return res;
    }
    // The refusals above come first; only now is the body looked at.
    if has_body(req).await {
        return json_error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported",
            "MKCOL takes no request body",
        );
    }
    let write_ctx = ctx(s, asker.caller.clone());
    match blocking(move || write::mkdir(&write_ctx, &parent, &name)).await {
        Ok(entry) => door::created(&door::href(s, &entry.path, true)),
        Err(e) => door::error(s, &asker, e, Verb::Mkcol),
    }
}

/// Whether the request carries any body byte. Reads at most one.
async fn has_body(req: Request) -> bool {
    let declared = req
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    match declared {
        Some(0) => false,
        Some(_) => true,
        // Chunked: any data frame counts. An unreadable body is treated as one.
        None => to_bytes(req.into_body(), 0).await.is_err(),
    }
}
