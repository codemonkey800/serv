//! `GET /__serv/api/size`.

use axum::extract::{Request, State};
use axum::response::Response;

use super::search::{listings_disabled, query_error, raw_params, raw_path};
use crate::state::AppState;

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    if !s.config.show_dir {
        return listings_disabled();
    }
    let path = raw_params(req.uri().query())
        .into_iter()
        .find(|(k, _)| k == "path")
        .map(|(_, v)| raw_path(v))
        .unwrap_or_else(|| "/".to_owned());
    match s.search.size(&s.root, &path).await {
        Ok(body) => super::json_ok(&body),
        Err(e) => query_error(e),
    }
}
