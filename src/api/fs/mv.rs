//! `POST /__serv/api/fs/move {path, dest}`: an entry goes into another folder. Needs `rename`,
//! in the folder it leaves and in the one it goes into.

use axum::extract::{Request, State};
use axum::response::Response;
use serde::Deserialize;

use super::{blocking, ctx, guarded_json, write_error};
use crate::access::{Caller, Op};
use crate::state::AppState;
use crate::write;

#[derive(Deserialize)]
struct MoveBody {
    path: String,
    dest: String,
}

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    let caller = Caller::of(req.extensions());
    let b: MoveBody = match guarded_json(&s, &caller, Op::Rename, req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let ctx = ctx(&s, caller);
    match blocking(move || write::move_entry(&ctx, &b.path, &b.dest)).await {
        Ok(entry) => crate::api::json_ok(&entry),
        Err(e) => write_error(e),
    }
}
