//! `GET /__serv/api/info`.

use std::path::Path;

use axum::extract::{Request, State};
use axum::response::Response;
use serde::Serialize;

use crate::access::{Caller, Ops};
use crate::api::list::Entry;
use crate::config::Config;
use crate::files::mime;
use crate::roots::{Roots, TOP_NAME};
use crate::state::AppState;
use crate::write::EDIT_MAX_BYTES;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub version: &'static str,
    pub root_name: String,
    /// Set when `/` is a virtual top level over several roots; left out otherwise.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub multi_root: bool,
    /// `--title`, left out when it isn't set. A label only: `root_name` stays the folder's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub can: Ops,
    pub writable: bool,
    pub auth: bool,
    /// The caller's name, `null` when nobody is signed in.
    pub user: Option<String>,
    /// Where to sign in (`<prefix>/__serv?login`) for an anonymous caller when a user with a
    /// password is defined.
    pub sign_in: Option<String>,
    pub tls: bool,
    pub live_reload: bool,
    pub thumbs: bool,
    pub readme: bool,
    pub ffmpeg: bool,
    pub lan_urls: Vec<String>,
    pub max_upload: Option<u64>,
    /// The most bytes a text file may hold to be edited: 1 MiB, or `--max-upload` when smaller.
    pub max_edit: u64,
    /// Seconds a deleted item is kept in the trash, `null` when deletes are permanent.
    pub trash_expiry: Option<u64>,
    /// Seconds an unfinished resumable upload is kept (`--upload-expiry`).
    pub upload_expiry: u64,
    /// The served file (path `/<name>`) in single-file mode, `null` when serving a folder.
    pub file: Option<Entry>,
}

pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    let config = s.config.clone();
    let port = s.local_addr.map(|a| a.port());
    let roots = s.roots.clone();
    // Interface enumeration and the file's metadata are syscalls; keep them off the async
    // runtime. A socket-only server has no port, so no URL.
    let (lan_urls, file) = tokio::task::spawn_blocking(move || {
        let lan_urls = port
            .map(|port| crate::banner::lan_urls(&config, port))
            .unwrap_or_default();
        (lan_urls, served_file(&roots, &config))
    })
    .await
    .unwrap_or_default();
    let c = &s.config;
    let caller = Caller::of(req.extensions());
    let multi_root = s.roots.has_top();
    let mut can = s.access.ops(&caller, Path::new(""));
    let root_name = if multi_root {
        // The top level only lists the roots, so nothing but `read` applies to it.
        can = can.intersect(Ops::READ);
        TOP_NAME.to_string()
    } else {
        s.roots
            .file()
            .map(str::to_owned)
            .unwrap_or_else(|| root_name(&s.roots.mounts()[0].root.canon))
    };
    let info = Info {
        version: env!("CARGO_PKG_VERSION"),
        root_name,
        multi_root,
        title: c.title.clone(),
        can,
        writable: s.access.ops_anywhere(&caller).any_write(),
        auth: c.has_auth(),
        user: caller.name().map(str::to_owned),
        sign_in: (s.users.has_passwords() && caller.name().is_none())
            .then(|| c.path_prefix.join("/__serv?login")),
        tls: c.tls,
        live_reload: c.live_reload,
        thumbs: c.thumbs,
        readme: c.readme,
        ffmpeg: s.ffmpeg.is_some(),
        lan_urls,
        max_upload: c.max_upload_bytes(),
        max_edit: c
            .max_upload_bytes()
            .map_or(EDIT_MAX_BYTES, |m| m.min(EDIT_MAX_BYTES)),
        trash_expiry: c.trash().map(|d| d.as_secs()),
        upload_expiry: c.upload_expiry().as_secs(),
        file,
    };
    super::json_ok(&info)
}

/// The served file as an `Entry` in single-file mode. `None` for a folder, or when the file's
/// metadata can't be read. Blocking.
fn served_file(roots: &Roots, config: &Config) -> Option<Entry> {
    let name = roots.file()?;
    let meta = crate::safe_path::served_file_meta(&roots.mounts()[0].root)?;
    let overrides = config.mimetypes.as_deref().map(mime::load_overrides);
    Some(Entry::new(
        "/",
        name,
        &meta,
        false,
        None,
        overrides.as_deref(),
    ))
}

/// The root folder's last path component, or its full path when it has none (like `/`).
pub(crate) fn root_name(canon: &std::path::Path) -> String {
    canon
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| canon.display().to_string())
}
