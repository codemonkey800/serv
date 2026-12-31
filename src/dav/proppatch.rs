//! `PROPPATCH` under `/dav/`: the minimal answer that names every property as refused (D16).
//!
//! Nothing is stored. The `207` carries one response for the path, whose propstat lists every
//! property the body names under `HTTP/1.1 403 Forbidden`, so the answer never claims that a
//! property was set. Windows sends a `PROPPATCH` (Win32 timestamps) after every `PUT` and davfs2
//! one for the executable bit; a 405 there would fail the save.
//!
//! The write door, path read and write checks, and lock gate all run before reading the body.
//! A body over 64 KiB gets a 413. A read error or invalid `propertyupdate` gets a 400.

use std::path::{Path, PathBuf};

use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;
use http_body_util::{BodyExt, LengthLimitError, Limited};

use super::door::{self, Touch};
use super::xml::{self, PropName};
use crate::api::authz::{self, Asker};
use crate::api::error as json_error;
use crate::api::fs as api_fs;
use crate::state::AppState;

/// The largest `PROPPATCH` body read. Real ones are a few hundred bytes.
const MAX_BODY: usize = 64 * 1024;

/// The status every named property gets.
const REFUSED: &str = "HTTP/1.1 403 Forbidden";

/// Answers `PROPPATCH` for a caller the write door is open to (see [`super::door::is_open`]).
pub async fn handle(s: &AppState, req: Request) -> Response {
    let asker = Asker::of(&req);
    if let Err(res) = door::guard_any(s, &asker, req.headers(), req.uri()) {
        return res;
    }
    let raw = req.uri().path().to_owned();
    if let Err(res) = door::refuse_top(s, door::rest(&raw)) {
        return res;
    }
    // The read check, and the 404 for a missing, hidden or probe path.
    let resolved = match super::resolve_request(s, &asker, &raw).await {
        Ok(r) => r,
        Err(res) => return res,
    };
    let rest = door::rest(&raw).to_owned();
    let key = match door::lock_key(&rest) {
        Ok(k) => k,
        Err(res) => return res,
    };
    // A write operation at the path or in the folder holding it, as asked and for real (D29).
    let parent = key.parent().map(Path::to_path_buf).unwrap_or_default();
    let real_parent = real_folder(s, &parent).await;
    let real = s.roots.rel_of(&resolved.fs_path);
    if !door::may_write_at(
        s,
        &asker.caller,
        &key,
        real.as_deref(),
        real_parent.as_deref(),
    ) {
        let shown = format!("/{}", crate::safe_path::virtual_path(&key));
        return authz::refuse(
            s,
            &asker,
            format!("changing properties is not allowed at {shown}"),
        );
    }
    if let Err(res) =
        door::lock_gate(s, &asker, req.headers(), &rest, &[(Touch::Path, &rest)]).await
    {
        return res;
    }
    let names = match read_body(req).await {
        Ok(n) => n,
        Err(res) => return res,
    };
    let href = door::href(s, &resolved.rel, resolved.is_dir());
    let mut body = String::from(xml::MULTISTATUS_OPEN);
    xml::write_proppatch_response(&mut body, &href, &names, REFUSED);
    body.push_str(xml::MULTISTATUS_CLOSE);
    door::multistatus(body)
}

/// Reads at most [`MAX_BODY`] bytes of the request and parses the property names out of them.
async fn read_body(req: Request) -> Result<Vec<PropName>, Response> {
    let too_large = || {
        json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "the PROPPATCH body is too large",
        )
    };
    if api_fs::content_length(req.headers()).is_some_and(|n| n > MAX_BODY as u64) {
        return Err(too_large());
    }
    let bytes = match Limited::new(req.into_body(), MAX_BODY).collect().await {
        Ok(body) => body.to_bytes(),
        Err(e) if e.downcast_ref::<LengthLimitError>().is_some() => return Err(too_large()),
        Err(_) => return Err(bad_body(xml::BadXml::Malformed)),
    };
    xml::parse_propertyupdate(&bytes).map_err(bad_body)
}

fn bad_body(error: xml::BadXml) -> Response {
    let message = match error {
        xml::BadXml::Malformed => "malformed PROPPATCH body".into(),
        xml::BadXml::TooManyProperties => error.to_string(),
    };
    json_error(StatusCode::BAD_REQUEST, "bad_request", message)
}

/// The real, root-relative location of the folder `asked`, `None` when it can't be told.
async fn real_folder(s: &AppState, asked: &Path) -> Option<PathBuf> {
    let roots = s.roots.clone();
    let target = roots.fs_path(asked)?;
    tokio::task::spawn_blocking(move || roots.real_of_new(&target).ok())
        .await
        .ok()
        .flatten()
}
