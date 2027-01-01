//! `POST /__serv/api/fs/copy {path, dest, newName?, onConflict?}`: copies a file or a folder tree
//! into the folder `dest`, never replacing anything. The copy itself is the engine behind WebDAV
//! `COPY` ([`crate::dav::copy`]), in its two modes that remove nothing. This route resolves the
//! source, builds the job and turns the outcome into JSON.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::{Deserialize, Serialize};

use super::{Door, blocking, ctx, guard_copy, read_json, write_error};
use crate::api::authz::{self, Asker};
use crate::api::error;
use crate::api::list::Entry;
use crate::dav::copy::{
    self, CONTAINS, COPY_BYTES_EXCEEDED, Job, Limits, OnTaken, Outcome, Source, StopOnDrop,
    TOO_MANY_ENTRIES,
};
use crate::dav::xml;
use crate::safe_path::{self, PathError};
use crate::state::AppState;
use crate::write::WriteError;

#[derive(Deserialize)]
struct CopyBody {
    path: String,
    dest: String,
    #[serde(default, rename = "newName")]
    new_name: Option<String>,
    #[serde(default, rename = "onConflict")]
    on_conflict: Option<String>,
}

#[derive(Serialize)]
struct CopyAnswer {
    entry: Entry,
    copied: Copied,
    failed: Vec<Failed>,
    stopped: bool,
}

#[derive(Serialize)]
struct Copied {
    files: u64,
    folders: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Failed {
    path: String,
    is_dir: bool,
    status: u16,
    message: String,
}

/// Answers 200 when everything copied, and 207 when the top entry was made but something below
/// it failed or the walk stopped early. An error status means nothing was copied.
pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    run(&s, req, Limits::default())
        .await
        .unwrap_or_else(|res| res)
}

/// [`handler`] with the limits as a parameter, so a test can use small ones.
async fn run(s: &AppState, req: Request, limits: Limits) -> Result<Response, Response> {
    let asker = Asker::of(&req);
    guard_copy(s, &asker, Door::Api, req.headers(), req.uri())?;
    let body: CopyBody = read_json(req).await?;
    let on_taken = match body.on_conflict.as_deref() {
        None | Some("fail") => OnTaken::Conflict,
        Some("rename") => OnTaken::Number,
        Some(_) => return Err(bad_request("onConflict must be fail or rename")),
    };

    // The source: `read` as asked and for real, and never a link.
    let resolved = authz::resolve_read(s, &asker, &body.path)
        .await
        .map_err(authz::ReadError::into_response)?;
    let asked = safe_path::asked(&body.path, &s.names).map_err(crate::api::path_error)?;
    if asked.as_os_str().is_empty() {
        return Err(bad_request("the root can't be copied"));
    }
    if resolved.is_symlink {
        return Err(forbidden("symlinks can't be copied"));
    }
    let Some(real) = s.roots.rel_of(&resolved.fs_path).map(Cow::into_owned) else {
        return Err(crate::api::path_error(PathError::Forbidden));
    };

    let dest_name = match body.new_name {
        Some(name) => name,
        // Decoded from the request, so it is UTF-8.
        None => asked
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    // By the names as asked, so a `dest` that leaves the source again through a link is still
    // refused. A target equal to the source is only a taken name.
    if resolved.is_dir()
        && let Ok(dest) = safe_path::asked(&body.dest, &s.names)
    {
        let target = dest.join(&dest_name);
        if target != asked && target.starts_with(&asked) {
            return Err(into_itself());
        }
    }

    // A file as `dest` is the same 400 with or without a trailing `/`, as on `fs/move`.
    let dest_parent = match body.dest.trim_end_matches('/') {
        "" => "/".to_owned(),
        trimmed => trimmed.to_owned(),
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let _stop = StopOnDrop(cancel.clone());
    let job = Job {
        ctx: ctx(s, asker.caller.clone()),
        src: Source {
            is_dir: resolved.is_dir(),
            fs: resolved.fs_path,
            real,
            asked,
        },
        // Only a copy that replaces uses it.
        dest_rest: format!(
            "{}/{}",
            dest_parent.trim_end_matches('/'),
            xml::encode_segment(&dest_name)
        ),
        dest_parent,
        dest_name,
        deep: true,
        on_taken,
        max_upload: s.config.max_upload_bytes(),
        limits,
        skip_probes: false,
        cancel,
    };
    let out = blocking(move || copy::copy_checked(&job, &resolved.meta))
        .await
        .map_err(|e| copy_error(s, &asker, e))?;
    Ok(answer(out))
}

fn answer(out: Outcome) -> Response {
    // Both copy modes used here place an entry whenever they succeed.
    let Some(entry) = out.entry else {
        return error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "the write failed",
        );
    };
    let partial = out.stopped || !out.failures.is_empty();
    let failed = out
        .failures
        .into_iter()
        .map(|f| Failed {
            path: f.rel,
            is_dir: f.is_dir,
            status: f.status.as_u16(),
            message: f.message,
        })
        .collect();
    let mut res = crate::api::json_ok(&CopyAnswer {
        entry,
        copied: Copied {
            files: out.copied_files,
            folders: out.copied_dirs,
        },
        failed,
        stopped: out.stopped,
    });
    // `json_ok` answers 500 when it can't serialize, which stays.
    if partial && res.status() == StatusCode::OK {
        *res.status_mut() = StatusCode::MULTI_STATUS;
    }
    res
}

/// The answer for a failure of the top entry, so nothing was copied.
fn copy_error(s: &AppState, asker: &Asker, e: WriteError) -> Response {
    let too_large = |message| error(StatusCode::PAYLOAD_TOO_LARGE, "too_large", message);
    match e {
        WriteError::Forbidden(CONTAINS) => into_itself(),
        WriteError::Forbidden(TOO_MANY_ENTRIES) => error(
            StatusCode::INSUFFICIENT_STORAGE,
            "too_many_entries",
            TOO_MANY_ENTRIES,
        ),
        WriteError::Conflict(COPY_BYTES_EXCEEDED) => too_large(COPY_BYTES_EXCEEDED),
        WriteError::TooLarge => too_large("the file is larger than --max-upload"),
        // The write code names the field `path`; here the folder is `dest`.
        WriteError::BadRequest("path must be a folder") => bad_request("dest must be a folder"),
        e => write_error(s, asker, e),
    }
}

fn into_itself() -> Response {
    bad_request("can't copy a folder into itself")
}

fn bad_request(message: &str) -> Response {
    error(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn forbidden(message: &str) -> Response {
    error(StatusCode::FORBIDDEN, "forbidden", message)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use axum::body::Body;
    use axum::http::header;
    use serde_json::{Value, json};

    use super::*;
    use crate::config::Config;

    /// Copies `/src` to `/dst` on a server over `root` with every write on, under `limits`.
    async fn copy_under(root: &Path, limits: Limits) -> (u16, Value) {
        let mut config = Config::for_root(root);
        config.write = true;
        let s = AppState::new(config, None).unwrap();
        let req = Request::builder()
            .method("POST")
            .uri("/__serv/api/fs/copy")
            .header(header::HOST, "127.0.0.1:1")
            .header("x-serv-write", "1")
            .body(Body::from(
                json!({"path": "/src", "dest": "/", "newName": "dst"}).to_string(),
            ))
            .unwrap();
        let res = run(&s, req, limits).await.unwrap_or_else(|res| res);
        let status = res.status().as_u16();
        let body = axum::body::to_bytes(res.into_body(), 65536).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    fn tree() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("src")).unwrap();
        for name in ["a.txt", "b.txt"] {
            std::fs::write(tmp.path().join("src").join(name), "12345").unwrap();
        }
        tmp
    }

    #[tokio::test]
    async fn over_the_entry_limit_is_507_and_copies_nothing() {
        let tmp = tree();
        let limits = Limits {
            max_entries: 2,
            ..Limits::default()
        };
        let (status, body) = copy_under(tmp.path(), limits).await;
        assert_eq!(status, 507);
        assert_eq!(
            body,
            json!({"error": "too_many_entries", "message": TOO_MANY_ENTRIES})
        );
        assert!(!tmp.path().join("dst").exists());
    }

    #[tokio::test]
    async fn over_the_byte_limit_is_413_and_copies_nothing() {
        let tmp = tree();
        let limits = Limits {
            max_bytes: 9,
            ..Limits::default()
        };
        let (status, body) = copy_under(tmp.path(), limits).await;
        assert_eq!(status, 413);
        assert_eq!(
            body,
            json!({"error": "too_large", "message": COPY_BYTES_EXCEEDED})
        );
        assert!(!tmp.path().join("dst").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_failure_limit_answers_207_stopped() {
        let tmp = tree();
        for name in ["l1", "l2"] {
            std::os::unix::fs::symlink("a.txt", tmp.path().join("src").join(name)).unwrap();
        }
        let limits = Limits {
            max_failures: 1,
            ..Limits::default()
        };
        let (status, body) = copy_under(tmp.path(), limits).await;
        assert_eq!(status, 207, "{body}");
        assert_eq!(body["stopped"], true);
        assert_eq!(body["failed"].as_array().unwrap().len(), 1);
        assert_eq!(body["failed"][0]["message"], "symlinks are not copied");
        assert_eq!(body["entry"]["path"], "/dst/");
    }
}
