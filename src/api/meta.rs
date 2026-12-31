//! `GET /__serv/api/meta`.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Map, Value};

use super::authz::{self, Asker};
use crate::kind::{Kind, classify};
use crate::media::{self, ToolInput};
use crate::opened;
use crate::state::AppState;

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    let query = req.uri().query().unwrap_or("");
    // Still percent-encoded (form `+` as `%20`): safe_path decodes it exactly once.
    let Some(path) = super::subtitles::raw_param(query, "path").map(super::search::raw_path) else {
        return super::error(StatusCode::BAD_REQUEST, "bad_request", "path is required");
    };
    let asker = Asker::of(&req);
    let resolved = match authz::resolve_read(&s, &asker, &path).await {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };

    // The requested name decides the kind, as in listings, even through a symlink.
    let name = resolved.rel.rsplit('/').next().unwrap_or("");
    let kind = classify(name, resolved.is_dir());
    let mut out = Map::new();
    match kind {
        Kind::Image => {
            let Ok(permit) = s.media.exif.clone().acquire_owned().await else {
                return super::json_ok(&Value::Object(out));
            };
            let fs_path = resolved.fs_path.clone();
            match tokio::task::spawn_blocking(move || {
                let _permit = permit;
                match opened::file(&fs_path) {
                    Ok(opened) => media::image_meta(&opened.file, &fs_path),
                    // What an unreadable image gives.
                    Err(_) => Map::from_iter([("exif".to_string(), Value::Null)]),
                }
            })
            .await
            {
                Ok(m) => out = m,
                Err(e) => tracing::warn!("image metadata task failed: {e}"),
            }
        }
        Kind::Video => {
            if let Some(ffprobe) = s.ffprobe.as_deref()
                && let Some(_permit) = s.thumbs.ffmpeg_permit().await
                && let Ok(opened) = opened::file_async(resolved.fs_path.clone()).await
                && let input = ToolInput::new(opened.file, resolved.fs_path.clone())
                && let Some(video) = media::probe_video(ffprobe, &input).await
                && let Ok(v) = serde_json::to_value(video)
            {
                out.insert("video".into(), v);
            }
        }
        _ => {}
    }
    super::json_ok(&Value::Object(out))
}
