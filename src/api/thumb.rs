//! `GET /__serv/thumb?path=&size=128|256|512`.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use super::authz::{self, Asker};
use crate::state::AppState;
use crate::thumbs::SIZES;

const CACHE_CONTROL: &str = "private, max-age=86400";

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    if !s.thumbs.enabled() {
        return no_thumb();
    }
    let query = req.uri().query().unwrap_or("");
    let Some(size) = raw_param(query, "size")
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|n| SIZES.contains(n))
    else {
        return super::error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "size must be 128, 256 or 512",
        );
    };
    // Still percent-encoded (form `+` as `%20`): safe_path decodes it exactly once.
    let Some(path) = raw_param(query, "path").map(super::search::raw_path) else {
        return super::error(StatusCode::BAD_REQUEST, "bad_request", "path is required");
    };

    let asker = Asker::of(&req);
    let resolved = match authz::resolve_read(&s, &asker, &path).await {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };

    let ffmpeg = s.ffmpeg.as_deref();
    // The key comes from the file as opened here. A miss opens it again when its turn comes,
    // and answers with the key of the file it read.
    let Some(source) = s.thumbs.source(&resolved, ffmpeg).await else {
        return no_thumb();
    };
    let key = source.key(size);
    if etag_matches(req.headers(), &key) {
        return not_modified(&key);
    }
    let Some(thumb) = s
        .thumbs
        .get(source, size, ffmpeg, s.ffprobe.as_deref())
        .await
    else {
        return no_thumb();
    };
    let bytes = match tokio::fs::read(&thumb.path).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(
                "could not read cached thumbnail {}: {e}",
                thumb.path.display()
            );
            return no_thumb();
        }
    };
    let mut res = Body::from(bytes).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(thumb.mime));
    thumbnail_headers(h, &thumb.key);
    res
}

/// The first `name=` value in a raw query string, not decoded.
fn raw_param<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == name).then_some(v)
    })
}

fn etag(key: &str) -> String {
    format!("\"{key}\"")
}

fn etag_matches(headers: &HeaderMap, key: &str) -> bool {
    let tag = etag(key);
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .any(|t| t == "*" || t == tag || t.strip_prefix("W/") == Some(tag.as_str()))
}

fn thumbnail_headers(h: &mut HeaderMap, key: &str) {
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_CONTROL),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(v) = HeaderValue::from_str(&etag(key)) {
        h.insert(header::ETAG, v);
    }
}

fn not_modified(key: &str) -> Response {
    let mut res = StatusCode::NOT_MODIFIED.into_response();
    thumbnail_headers(res.headers_mut(), key);
    res
}

fn no_thumb() -> Response {
    super::error(StatusCode::NOT_FOUND, "not_found", "no thumbnail")
}
