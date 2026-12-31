//! `MOVE` under `/dav/`: renames or moves a file or folder (D13).
//!
//! Uses [`prepare_move`] for the same permissions, name checks, pinned folders and symlink handling
//! as `fs/move`. A folder never goes into itself. WebDAV `MOVE` adds a full `Destination`
//! (so one call renames, moves or both) and `Overwrite`. The default, `T`, replaces an existing
//! destination when the caller also holds `delete` there. With `F`, an existing destination
//! gives 412. A new destination gives 201 and a replacement gives 204. The locks on the source
//! go with it, along with those of a destination it replaced.

use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;

use super::door::{self, Depth, Touch, Verb};
use crate::api::authz::{self, Asker};
use crate::api::error as json_error;
use crate::api::fs::{Door, blocking, ctx, guard_move};
use crate::state::AppState;
use crate::write::WriteError;
use crate::write::mv::{CLASH, prepare_move};

/// Answers `MOVE` for a caller the write door is open to (see [`super::door::is_open`]).
pub async fn handle(s: &AppState, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(res) = guard_move(s, &asker, Door::RawPut, req.headers(), req.uri()) {
        return res;
    }
    let src = door::rest(req.uri().path()).to_owned();
    if let Err(res) = door::refuse_probe(&src, false) {
        return res;
    }
    if let Err(res) = door::refuse_top(s, &src) {
        return res;
    }
    let dest = match door::destination(s, req.headers()) {
        Ok(d) => d,
        Err(res) => return res,
    };
    // Nothing named like a macOS probe file or one of serv's own names is ever created.
    if let Err(res) = door::refuse_probe(&dest, true) {
        return res;
    }
    if let Err(res) = door::refuse_top(s, &dest) {
        return res;
    }
    let overwrite = match door::overwrite(req.headers()) {
        Ok(o) => o,
        Err(res) => return res,
    };
    let depth = match door::depth(req.headers()) {
        Ok(d) => d,
        Err(res) => return res,
    };
    if dest.trim_end_matches('/').is_empty() {
        return json_error(
            StatusCode::FORBIDDEN,
            "forbidden",
            "the mount root can't be replaced",
        );
    }
    let (dest_parent, dest_name) = match door::split(&dest) {
        Ok(p) => p,
        Err(res) => return res,
    };
    if let Err(res) = door::refuse_reserved(&dest, &dest_name) {
        return res;
    }
    let (src_key, dest_key) = match (door::lock_key(&src), door::lock_key(&dest)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(res), _) | (_, Err(res)) => return res,
    };
    if src_key == dest_key {
        return same_place();
    }
    let parsed_if = match door::parse_if_header(req.headers()) {
        Ok(parsed) => parsed,
        Err(res) => return res,
    };
    // A folder moves with everything in it, so a `Depth` that says otherwise is a 400 (RFC 4918
    // 9.2.2). A file ignores it.
    if matches!(depth, Some(Depth::Zero | Depth::One)) && is_folder(s, &asker, &src).await {
        return json_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "MOVE on a folder needs Depth: infinity",
        );
    }
    // Authorize both paths before the lock gate can reveal their lock state.
    let write_ctx = ctx(s, asker.caller.clone());
    let (path, folder) = (src.clone(), dest_parent.clone());
    let prepared = blocking(move || {
        let prepared = prepare_move(&write_ctx, &path, &folder, Some(&dest_name), overwrite)?;
        Ok((write_ctx, prepared))
    })
    .await;
    let (write_ctx, prepared) = match prepared {
        Ok(result) => result,
        Err(e) => return failed(s, &asker, e, overwrite, &src, &dest_parent).await,
    };

    // The source goes with every lock below it; the destination may be a folder this replaces,
    // so it takes the locks below it too (for a name that is free that is `Member`).
    let touches = [(Touch::Tree, src.as_str()), (Touch::Tree, dest.as_str())];
    if let Err(res) =
        door::lock_gate_with_parsed_if(s, &asker, req.headers(), &src, &touches, parsed_if).await
    {
        return res;
    }
    let moved = blocking(move || prepared.execute(&write_ctx)).await;
    match moved {
        Ok((entry, replaced)) => {
            s.locks.forget_tree(&src_key);
            if replaced {
                s.locks.forget_tree(&dest_key);
            }
            if replaced {
                door::empty(StatusCode::NO_CONTENT)
            } else {
                door::created(&door::href(s, &entry.path, entry.is_dir))
            }
        }
        Err(e) => failed(s, &asker, e, overwrite, &src, &dest_parent).await,
    }
}

/// The response for a failed move. `Destination` and `Overwrite` give three answers of their
/// own: a taken name with `Overwrite: F` is a 412, a destination folder that isn't there a 409
/// (`prepare_move` reports a missing source the same way, so the source is looked at first, then the
/// folder), and a destination that is the source a 403.
async fn failed(
    s: &AppState,
    asker: &Asker,
    e: WriteError,
    overwrite: bool,
    src: &str,
    dest_parent: &str,
) -> Response {
    match e {
        WriteError::Conflict(CLASH) if !overwrite => json_error(
            StatusCode::PRECONDITION_FAILED,
            "conflict",
            "the destination already exists and Overwrite is F",
        ),
        WriteError::Conflict("already in that folder") => same_place(),
        WriteError::BadRequest("dest must be a folder") => missing_parent(),
        WriteError::Path(crate::safe_path::PathError::NotFound) => {
            // A source that isn't there is a 404 whatever the folder is.
            let src_there = authz::resolve_quiet(s, &asker.caller, src).await.is_some();
            let parent_there = src_there
                && authz::resolve_quiet(s, &asker.caller, dest_parent)
                    .await
                    .is_some_and(|r| r.is_dir());
            let verb = if !src_there || parent_there {
                Verb::Other
            } else {
                Verb::Destination
            };
            door::error(s, asker, e, verb)
        }
        e => door::error(s, asker, e, Verb::Other),
    }
}

fn same_place() -> Response {
    json_error(
        StatusCode::FORBIDDEN,
        "forbidden",
        "the source and the destination are the same",
    )
}

fn missing_parent() -> Response {
    json_error(
        StatusCode::CONFLICT,
        "conflict",
        "the parent folder doesn't exist",
    )
}

/// Whether `rest` is a real folder (not a link to one) that the caller can read.
async fn is_folder(s: &AppState, asker: &Asker, rest: &str) -> bool {
    authz::resolve_quiet(s, &asker.caller, rest)
        .await
        .is_some_and(|r| r.is_dir() && !r.is_symlink)
}
