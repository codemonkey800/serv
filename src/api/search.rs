//! `GET /__serv/api/search`.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use percent_encoding::percent_decode_str;

use super::authz::Asker;
use crate::search::{QueryError, SearchQuery};
use crate::state::AppState;

/// The 404 that `-d false` gives every route revealing a folder's contents.
pub(crate) fn listings_disabled() -> Response {
    super::error(
        StatusCode::NOT_FOUND,
        "not_found",
        "directory listings are disabled",
    )
}

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    // Checked before parsing so a bad query can't tell `-d false` (or a single file) apart.
    if !s.listings_on() {
        return listings_disabled();
    }
    let mut q = SearchQuery::default();
    for (key, raw) in raw_params(req.uri().query()) {
        match key.as_str() {
            "q" => match decode_value(raw) {
                Some(v) => q.q = v,
                None => return bad_request("q is not valid UTF-8"),
            },
            "path" => q.path = Some(raw_path(raw)),
            "limit" => match raw.parse::<usize>() {
                Ok(n) => q.limit = Some(n),
                Err(_) => return bad_request("limit must be a number"),
            },
            "hidden" => q.hidden = raw == "1",
            _ => {}
        }
    }
    let asker = Asker::of(&req);
    match s
        .search
        .query_in(&s.roots, &s.access, &asker.caller, &q)
        .await
    {
        Ok(body) => super::json_ok(&body),
        Err(e) => query_error(e),
    }
}

/// Splits a raw query string into `(decoded key, still-encoded value)` pairs.
pub(crate) fn raw_params(query: Option<&str>) -> Vec<(String, &str)> {
    query
        .unwrap_or("")
        .split('&')
        .filter(|p| !p.is_empty())
        .filter_map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            Some((decode_value(k)?, v))
        })
        .collect()
}

/// Fully decodes a form value: `+` is a space.
pub(crate) fn decode_value(raw: &str) -> Option<String> {
    let plus = raw.replace('+', " ");
    percent_decode_str(&plus)
        .decode_utf8()
        .ok()
        .map(|c| c.into_owned())
}

/// Keeps a path value percent-encoded for `safe_path::resolve`, which decodes it exactly
/// once. A form-encoded `+` becomes `%20`.
pub(crate) fn raw_path(raw: &str) -> String {
    raw.replace('+', "%20")
}

fn bad_request(message: &str) -> Response {
    super::error(StatusCode::BAD_REQUEST, "bad_request", message)
}

/// Maps a search or size error to the JSON error shape.
pub(crate) fn query_error(e: QueryError) -> Response {
    match e {
        QueryError::EmptyQuery => bad_request("q is required"),
        QueryError::QueryTooLong | QueryError::TooManyAtoms => bad_request(&e.to_string()),
        QueryError::NotAFolder => bad_request("path must be a folder"),
        QueryError::Path(p) => super::path_error(p),
        QueryError::Internal => super::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "search failed",
        ),
    }
}
