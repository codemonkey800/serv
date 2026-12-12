//! `PROPPATCH` under `/dav/`: the minimal answer that names every property as refused (D16).
//!
//! A stub until its task lands: the dispatcher already routes the verb here for a caller the
//! write door is open to, and until then the answer is the 405 of a read-only mount.

use axum::extract::Request;
use axum::response::Response;

use crate::state::AppState;

/// Answers `PROPPATCH` for a caller the write door is open to (see [`super::door::is_open`]).
pub async fn handle(_s: &AppState, _req: Request) -> Response {
    super::method_not_allowed()
}
