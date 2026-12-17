//! `GET /__serv/download`: streamed zip, tar or tar.gz of a folder.

use std::path::Path;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use super::authz::Asker;
use crate::archive::download::{self, Format, WalkOpts};
use crate::archive::tarball;
use crate::layers::NoCompress;
use crate::state::AppState;

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    // A folder archive reveals more than a listing, so `-d false` hides it too, and so does
    // serving one file: there is no folder to archive.
    if !s.listings_on() {
        return super::search::listings_disabled();
    }
    let query = req.uri().query().unwrap_or("");
    let format = match super::zip::raw_param(query, "format") {
        None => Format::Zip,
        Some(raw) => match super::search::decode_value(raw)
            .as_deref()
            .and_then(Format::parse)
        {
            Some(f) => f,
            None => {
                return super::error(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "format must be zip, tar or tar.gz",
                );
            }
        },
    };
    let asker = Asker::of(&req);
    let resolved = match super::zip::resolve_param(&s, &asker, query).await {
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
    let limit = s.config.conn_limits.max_dir_children;
    let opts = WalkOpts {
        root: s.root.canon.clone(),
        names: s.names.clone(),
        follow_external_symlinks: s.config.follow_external_symlinks,
        filter: s.access.read_filter(&asker.caller),
        real_base: s.root.rel_of(&resolved.fs_path).map(Path::to_path_buf),
        max_dir_children: limit,
    };
    let Ok(permit) = s.archive_streams.clone().try_acquire_owned() else {
        return busy();
    };
    // Refuse a folder that is itself over the bound before the stream starts. A folder deeper in
    // the tree is found mid-walk and fails the stream.
    let fs_path = resolved.fs_path.clone();
    let counted =
        tokio::task::spawn_blocking(move || crate::dir_limit::check(&fs_path, limit)).await;
    if let Ok(Err(e)) = counted
        && let Some(limit) = crate::dir_limit::too_many(&e)
    {
        return super::too_many_entries(limit);
    }
    let body = match format {
        Format::Zip => Body::from_stream(download::stream_folder(resolved.fs_path, opts, permit)),
        Format::Tar | Format::TarGz => Body::from_stream(tarball::stream_folder(
            resolved.fs_path,
            opts,
            name.clone(),
            format == Format::TarGz,
            permit,
        )),
    };
    let mut res = body.into_response();
    res.extensions_mut().insert(NoCompress);
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(format.content_type()),
    );
    if let Ok(v) = HeaderValue::from_str(&disposition(&format!("{name}.{}", format.extension()))) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

pub(super) fn busy() -> Response {
    let mut res = super::error(
        StatusCode::SERVICE_UNAVAILABLE,
        "busy",
        "too many active archive streams",
    );
    res.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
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
