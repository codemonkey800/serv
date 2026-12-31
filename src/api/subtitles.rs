//! `GET /__serv/api/subtitles` and `GET /__serv/vtt`.

use std::borrow::Cow;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::json;

use super::authz::{self, Asker};
use crate::access::{Access, Caller, Op};
use crate::files::set_media_cache_control;
use crate::media::{self, SubFormat};
use crate::prefix::PathPrefix;
use crate::roots::Roots;
use crate::safe_path::{PathError, ResolveOpts, Resolved};
use crate::state::AppState;

/// Subtitle files larger than this are refused by `/__serv/vtt`.
const MAX_SUBTITLE_BYTES: u64 = 32 * 1024 * 1024;

const VTT_TYPE: &str = "text/vtt; charset=utf-8";

#[derive(Debug, Serialize)]
struct Track {
    path: String,
    src: String,
    lang: Option<String>,
    label: String,
    format: SubFormat,
}

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    let asker = Asker::of(&req);
    let resolved = match resolve_param(&s, &asker, req.uri().query()).await {
        Ok(r) => r,
        Err(res) => return res,
    };
    if resolved.is_dir() {
        return super::error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "path must be a file",
        );
    }
    // Sidecar subtitles are other files in the folder: never scan it for one served file.
    if s.roots.file().is_some() {
        return super::json_ok(&json!({ "tracks": Vec::<Track>::new() }));
    }
    let roots = s.roots.clone();
    let opts = s.resolve_opts();
    let prefix = s.config.path_prefix.clone();
    let access = s.access.clone();
    let caller = asker.caller;
    let tracks = tokio::task::spawn_blocking(move || {
        find_tracks(&roots, &opts, &prefix, &resolved, &access, &caller)
    })
    .await
    .unwrap_or_else(|e| {
        tracing::warn!("subtitle scan task failed: {e}");
        Vec::new()
    });
    super::json_ok(&json!({ "tracks": tracks }))
}

/// Same-folder sidecars of the video at `video`, sorted with the language-less ones first.
///
/// `path` stays root-relative; `src` is what a browser fetches, so it carries the path prefix.
/// A sidecar the caller can't read at its own real location (a link into a closed folder) is
/// left out.
fn find_tracks(
    roots: &Roots,
    opts: &ResolveOpts,
    prefix: &PathPrefix,
    video: &Resolved,
    access: &Access,
    caller: &Caller,
) -> Vec<Track> {
    // The requested folder and name, not the canonical ones: a symlinked video looks for
    // sidecars beside the link.
    let Some((parent_rel, video_name)) = video.rel.rsplit_once('/') else {
        return Vec::new();
    };
    let parent_url = format!("{}/", media::encode_path(parent_rel));
    let Ok(dir) = roots.resolve(&parent_url, opts) else {
        return Vec::new();
    };
    let Ok(read) = std::fs::read_dir(&dir.fs_path) else {
        return Vec::new();
    };
    let mut found: Vec<(String, media::Sidecar)> = read
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if name == video_name || opts.names.excludes(&name) {
                return None;
            }
            let side = media::match_sidecar(video_name, &name)?;
            // Follows symlinks; the vtt route re-checks containment through safe_path.
            if !std::fs::metadata(e.path()).ok()?.is_file() {
                return None;
            }
            let canon = std::fs::canonicalize(e.path()).ok();
            // With a top level a link that leaves its root isn't listed. With one root it is,
            // and fetching it is refused.
            if roots.has_top()
                && !opts.follow_external_symlinks
                && !canon
                    .as_ref()
                    .is_some_and(|c| roots.stays_in_root(&e.path(), c))
            {
                return None;
            }
            // A target outside every root (`--follow-external-symlinks`) is judged by the
            // sidecar's own path, which the folder's `read` already covers.
            if let Some(real) = canon.and_then(|c| roots.rel_of(&c).map(Cow::into_owned))
                && (opts.names.hides_real(&real) || !access.can(caller, &real, Op::Read))
            {
                return None;
            }
            Some((name, side))
        })
        .collect();
    found.sort_by(|a, b| {
        (a.1.lang.is_some(), a.0.to_lowercase()).cmp(&(b.1.lang.is_some(), b.0.to_lowercase()))
    });
    found
        .into_iter()
        .map(|(name, side)| {
            let path = media::encode_path(&format!("{parent_rel}/{name}"));
            let src = match side.format {
                SubFormat::Vtt => prefix.join(&path),
                SubFormat::Srt => prefix.join(&format!("/__serv/vtt?path={path}")),
            };
            Track {
                label: side.label(),
                lang: side.lang,
                format: side.format,
                path,
                src,
            }
        })
        .collect()
}

pub async fn vtt(State(s): State<AppState>, req: Request) -> Response {
    let resolved = match resolve_param(&s, &Asker::of(&req), req.uri().query()).await {
        Ok(r) => r,
        Err(res) => return res,
    };
    let lower = resolved.rel.to_ascii_lowercase();
    let format = if lower.ends_with(".srt") {
        SubFormat::Srt
    } else if lower.ends_with(".vtt") {
        SubFormat::Vtt
    } else {
        return super::error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "path must be a .srt or .vtt file",
        );
    };
    if resolved.is_dir() {
        return super::error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "path must be a file",
        );
    }
    if resolved.meta.len() > MAX_SUBTITLE_BYTES {
        return super::error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "subtitle file is too large",
        );
    }
    let srt_permit = if format == SubFormat::Srt {
        match s.media.srt.clone().acquire_owned().await {
            Ok(permit) => Some(permit),
            Err(_) => return super::path_error(PathError::NotFound),
        }
    } else {
        None
    };
    let bytes = match tokio::fs::read(&resolved.fs_path).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!("could not read {}: {e}", resolved.fs_path.display());
            return super::path_error(PathError::NotFound);
        }
    };
    let body = match srt_permit {
        None => Body::from(bytes),
        Some(permit) => {
            match tokio::task::spawn_blocking(move || {
                let _permit = permit;
                media::srt_to_vtt(&bytes)
            })
            .await
            {
                Ok(text) => Body::from(text),
                Err(_) => return super::path_error(PathError::NotFound),
            }
        }
    };
    let mut res = body.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(VTT_TYPE));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if authz::sandbox_file(&s, &resolved, VTT_TYPE) {
        authz::add_sandbox(h);
    }
    set_media_cache_control(&s, h);
    res
}

/// Resolves the required `path` query param, or returns the error response.
async fn resolve_param(
    s: &AppState,
    asker: &Asker,
    query: Option<&str>,
) -> Result<Resolved, Response> {
    // Still percent-encoded (form `+` as `%20`): safe_path decodes it exactly once.
    let Some(path) = raw_param(query.unwrap_or(""), "path").map(super::search::raw_path) else {
        return Err(super::error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "path is required",
        ));
    };
    authz::resolve_read(s, asker, &path)
        .await
        .map_err(authz::ReadError::into_response)
}

/// The first `name=` value in a raw query string, not decoded.
pub(crate) fn raw_param<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == name).then_some(v)
    })
}
