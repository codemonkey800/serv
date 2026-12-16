//! `POST /__serv/api/fs/move {path, dest}`: moves an entry into another folder using
//! the permissions in [`crate::write::mv::move_to`].

use axum::extract::{Request, State};
use axum::response::Response;
use serde::Deserialize;

use super::authz::Asker;
use super::{Door, blocking, ctx, guard_move, read_json, write_error};
use crate::state::AppState;
use crate::write;

#[derive(Deserialize)]
struct MoveBody {
    path: String,
    dest: String,
}

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(r) = guard_move(&s, &asker, Door::Api, req.headers(), req.uri()) {
        return r;
    }
    let b: MoveBody = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let ctx = ctx(&s, asker.caller.clone());
    match blocking(move || write::move_entry(&ctx, &b.path, &b.dest)).await {
        Ok(entry) => crate::api::json_ok(&entry),
        Err(e) => write_error(&s, &asker, e),
    }
}
