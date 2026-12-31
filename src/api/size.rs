//! `GET /__serv/api/size`.

use axum::extract::{Request, State};
use axum::response::Response;

use super::authz::{self, Asker};
use super::search::{listings_disabled, query_error, raw_params, raw_path};
use crate::state::AppState;

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    if !s.listings_on() {
        return listings_disabled();
    }
    let path = raw_params(req.uri().query())
        .into_iter()
        .find(|(k, _)| k == "path")
        .map(|(_, v)| raw_path(v))
        .unwrap_or_else(|| "/".to_owned());
    let asker = Asker::of(&req);
    if let Err(e) = authz::resolve_target(&s, &asker, &path).await {
        return e.into_response();
    }
    match s
        .search
        .size_in(&s.roots, &s.access, &asker.caller, &path)
        .await
    {
        Ok(body) => super::json_ok(&body),
        Err(e) => query_error(e),
    }
}
