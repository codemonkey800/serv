//! `GET /__serv/api/subtitles` and `GET /__serv/vtt`.

use std::borrow::Cow;
use std::io::{self, Read};
use std::path::Path;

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
        return too_large();
    }
    let srt_permit = if format == SubFormat::Srt {
        match s.media.srt.clone().acquire_owned().await {
            Ok(permit) => Some(permit),
            Err(_) => return super::path_error(PathError::NotFound),
        }
    } else {
        None
    };
    let checked = resolved.fs_path.clone();
    let read = tokio::task::spawn_blocking(move || read_subtitle(&checked))
        .await
        .map_err(io::Error::other)
        .flatten();
    let bytes = match read {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return too_large(),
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

fn too_large() -> Response {
    super::error(
        StatusCode::PAYLOAD_TOO_LARGE,
        "too_large",
        "subtitle file is too large",
    )
}

/// The subtitle file's bytes, or `None` when it is over `MAX_SUBTITLE_BYTES`. `path` is the
/// checked canonical path. Blocking.
fn read_subtitle(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let opened = crate::opened::file(path)?;
    if opened.meta.len() > MAX_SUBTITLE_BYTES {
        return Ok(None);
    }
    // Bound the actual read even if the opened file grows after the size check.
    let mut bytes = Vec::new();
    opened
        .file
        .take(MAX_SUBTITLE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= MAX_SUBTITLE_BYTES).then_some(bytes))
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

#[cfg(test)]
mod tests {
    use std::fs::{self, File};

    use super::*;

    /// A temp folder and its canonical path, which is what the read takes.
    fn tree() -> (tempfile::TempDir, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        (tmp, base)
    }

    #[test]
    fn read_subtitle_stops_at_the_size_limit() {
        let (_tmp, base) = tree();
        let path = base.join("a.srt");
        fs::write(&path, b"hello").unwrap();
        assert_eq!(
            read_subtitle(&path).unwrap().as_deref(),
            Some(&b"hello"[..])
        );

        let file = File::options().write(true).open(&path).unwrap();
        file.set_len(MAX_SUBTITLE_BYTES).unwrap();
        let bytes = read_subtitle(&path).unwrap().unwrap();
        assert_eq!(bytes.len() as u64, MAX_SUBTITLE_BYTES);
        file.set_len(MAX_SUBTITLE_BYTES + 1).unwrap();
        assert_eq!(read_subtitle(&path).unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    fn read_subtitle_refuses_a_folder_swapped_after_the_check() {
        let (_tmp, base) = tree();
        for folder in ["a", "outside"] {
            fs::create_dir(base.join(folder)).unwrap();
            fs::write(base.join(folder).join("s.srt"), folder).unwrap();
        }
        let path = base.join("a/s.srt");
        let (folder, outside) = (base.join("a"), base.join("outside"));
        crate::opened::hook::before_open(&path, move || {
            fs::rename(&folder, folder.with_extension("aside")).unwrap();
            std::os::unix::fs::symlink(outside, &folder).unwrap();
        });
        let error = read_subtitle(&path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        // The swap did happen: by name, the path now leads elsewhere.
        assert_eq!(fs::read_to_string(&path).unwrap(), "outside");
    }
}
