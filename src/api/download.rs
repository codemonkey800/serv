//! `GET /__serv/download`: streamed zip of a folder.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use crate::archive::download::{WalkOpts, stream_folder};
use crate::state::AppState;

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    // A folder zip reveals more than a listing, so `-d false` hides it too.
    if !s.config.show_dir {
        return super::search::listings_disabled();
    }
    let query = req.uri().query().unwrap_or("");
    let resolved = match super::zip::resolve_param(&s, query).await {
        Ok(r) => r,
        Err(r) => return r,
    };
    if !resolved.is_dir() {
        return super::error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "path must be a folder",
        );
    }
    let name = match resolved.rel.trim_end_matches('/').rsplit('/').next() {
        Some(n) if !n.is_empty() => n.to_owned(),
        _ => root_name(&s),
    };
    let opts = WalkOpts {
        root: s.root.canon.clone(),
        dotfiles: s.config.dotfiles,
        follow_external_symlinks: s.config.follow_external_symlinks,
    };
    let body = Body::from_stream(stream_folder(resolved.fs_path, opts));
    let mut res = body.into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    if let Ok(v) = HeaderValue::from_str(&disposition(&format!("{name}.zip"))) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn root_name(s: &AppState) -> String {
    s.root
        .canon
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "root".to_owned())
}

/// `attachment; filename="<ascii>"`, plus an RFC 5987 `filename*` when the name isn't plain
/// ASCII.
fn disposition(file: &str) -> String {
    let ascii: String = file
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if ascii == file {
        format!("attachment; filename=\"{file}\"")
    } else {
        let encoded = utf8_percent_encode(file, NON_ALPHANUMERIC);
        format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
    }
}
