//! `GET` and `POST /__serv/download`: streamed zip, tar or tar.gz of a folder, or of some of
//! its entries.
//!
//! Both methods read one `k=v&k=v` string, `GET` from the query and `POST` from a form body, and
//! share everything after that. The form is for a selection too long for a URL. It only reads,
//! so it takes the gate and the `read` rules of the `GET`, but it refuses another origin and
//! gets no CORS headers, like every other route that isn't a `GET`.
//!
//! `path` names the folder and goes through `safe_path`. A `name` picks one of the folder's own
//! entries: the walker compares it with the names it reads, and it is never joined to a path.
//!
//! The virtual top level of several roots downloads as one archive, `serv`, with a folder for
//! each root the caller can read; there a `name` picks a root.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use super::authz::{self, Asker, Target};
use super::fs::{
    content_length, fetch_site_allowed, next_upload_chunk, origin_allowed, write_error,
};
use crate::access::ReadFilter;
use crate::archive::download::{self, Format, Part, WalkOpts};
use crate::archive::tarball;
use crate::layers::NoCompress;
use crate::names::NameFilter;
use crate::roots::{Roots, TOP_NAME};
use crate::state::AppState;

/// The largest form a `POST` reads. It is the only memory the route holds for a request.
const MAX_FORM_BODY: usize = 4 * 1024 * 1024;

/// `GET` and `HEAD`: the parameters are the query.
pub async fn handler(State(s): State<AppState>, req: Request) -> Response {
    // A folder archive reveals more than a listing, so `-d false` hides it too, and so does
    // serving one file: there is no folder to archive.
    if !s.listings_on() {
        return super::search::listings_disabled();
    }
    let asker = Asker::of(&req);
    download(&s, &asker, req.uri().query().unwrap_or("")).await
}

/// `POST`: the parameters are a form body, and the query is ignored. Each refusal up to the
/// body is made without reading it.
pub async fn post(State(s): State<AppState>, req: Request) -> Response {
    if !s.listings_on() {
        return super::search::listings_disabled();
    }
    // A form can't send `X-Serv-Write`, so these are the two checks of the raw `PUT` door.
    if !origin_allowed(req.headers(), req.uri()) || !fetch_site_allowed(req.headers()) {
        return super::error(
            StatusCode::FORBIDDEN,
            "forbidden",
            "cross-origin downloads are refused",
        );
    }
    if !is_form(req.headers()) {
        return super::error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported",
            "the body must be application/x-www-form-urlencoded",
        );
    }
    let asker = Asker::of(&req);
    match read_form(&s, &asker, req).await {
        Ok(form) => download(&s, &asker, &form).await,
        Err(r) => r,
    }
}

/// Whether the body is declared as a form. Parameters such as `charset` are allowed.
fn is_form(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| {
            v.trim()
                .eq_ignore_ascii_case("application/x-www-form-urlencoded")
        })
}

/// The body as text: at most [`MAX_FORM_BODY`] bytes, with the idle timeout of an upload.
async fn read_form(s: &AppState, asker: &Asker, req: Request) -> Result<String, Response> {
    let too_large = || {
        super::error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "the form is over 4 MiB",
        )
    };
    if content_length(req.headers()).is_some_and(|len| len > MAX_FORM_BODY as u64) {
        return Err(too_large());
    }
    let idle = s.config.conn_limits.body_idle_timeout;
    let mut stream = req.into_body().into_data_stream();
    let mut form = Vec::new();
    while let Some(chunk) = next_upload_chunk(&mut stream, idle)
        .await
        .map_err(|e| write_error(s, asker, e))?
    {
        let Ok(chunk) = chunk else {
            return Err(bad_request("the request body was interrupted"));
        };
        if form.len() + chunk.len() > MAX_FORM_BODY {
            return Err(too_large());
        }
        form.extend_from_slice(&chunk);
    }
    String::from_utf8(form).map_err(|_| bad_request("the body must be UTF-8"))
}

/// The entries a request picks: every `name=` value, decoded once. None means the whole folder.
/// More than `limit` different names can't all be in one folder.
fn selected_names(params: &str, limit: usize) -> Result<HashSet<OsString>, Response> {
    let mut names = HashSet::new();
    for pair in params.split('&') {
        let (key, raw) = pair.split_once('=').unwrap_or((pair, ""));
        if key != "name" {
            continue;
        }
        let Some(name) = entry_name(raw) else {
            return Err(bad_request(
                "name must be one entry's name: not a path, empty, \".\" or \"..\"",
            ));
        };
        names.insert(OsString::from(name));
        if names.len() > limit {
            return Err(bad_request(&format!("more than {limit} names")));
        }
    }
    Ok(names)
}

/// Decodes a `name` value. `None` when it isn't correctly encoded UTF-8, or can't be the name
/// of an entry.
fn entry_name(raw: &str) -> Option<String> {
    // `decode_value` keeps a malformed escape as it is, so the escapes are checked first.
    let escaped = raw.split('%').skip(1).all(|after| {
        matches!(after.as_bytes(), [a, b, ..] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit())
    });
    if !escaped {
        return None;
    }
    let name = super::search::decode_value(raw)?;
    let valid = !matches!(name.as_str(), "" | "." | "..") && !name.contains(['/', '\0']);
    valid.then_some(name)
}

fn bad_request(message: &str) -> Response {
    super::error(StatusCode::BAD_REQUEST, "bad_request", message)
}

/// The archive `params` asks for, for `GET` and `POST` alike.
async fn download(s: &AppState, asker: &Asker, params: &str) -> Response {
    let format = match super::zip::raw_param(params, "format") {
        None => Format::Zip,
        Some(raw) => match super::search::decode_value(raw)
            .as_deref()
            .and_then(Format::parse)
        {
            Some(f) => f,
            None => return bad_request("format must be zip, tar or tar.gz"),
        },
    };
    let limit = s.config.conn_limits.max_dir_children;
    let selected = match selected_names(params, limit) {
        Ok(names) => names,
        Err(r) => return r,
    };
    let Some(path) = super::zip::raw_param(params, "path").map(super::search::raw_path) else {
        return bad_request("path is required");
    };
    let target = match authz::resolve_target(s, asker, &path).await {
        Ok(target) => target,
        Err(e) => return e.into_response(),
    };
    let folder = match target {
        Target::Top => None,
        Target::Path(resolved) if resolved.is_dir() => Some(resolved),
        Target::Path(_) => return bad_request("path must be a folder"),
    };
    let name = match &folder {
        None => TOP_NAME.to_owned(),
        Some(resolved) => match resolved.rel.trim_end_matches('/').rsplit('/').next() {
            Some(n) if !n.is_empty() => n.to_owned(),
            _ => root_name(s),
        },
    };
    let mut opts = WalkOpts {
        roots: s.roots.clone(),
        names: s.names.clone(),
        follow_external_symlinks: s.config.follow_external_symlinks,
        filter: s.access.read_filter(&asker.caller),
        real_base: None,
        max_dir_children: limit,
        only: None,
    };
    let Ok(permit) = s.archive_streams.clone().try_acquire_owned() else {
        return busy();
    };
    let parts = match folder {
        Some(resolved) => {
            opts.real_base = s
                .roots
                .rel_of(&resolved.fs_path)
                .map(|real| real.into_owned());
            opts.only = (!selected.is_empty()).then(|| Arc::new(selected));
            // A tar holds the folder itself, a zip what is in it.
            vec![Part {
                name: (format != Format::Zip).then(|| name.clone()),
                dir: resolved.fs_path,
            }]
        }
        None => {
            let (roots, names) = (s.roots.clone(), s.names.clone());
            let filter = opts.filter.clone();
            let picked =
                tokio::task::spawn_blocking(move || root_parts(&roots, &names, &filter, &selected));
            picked.await.unwrap_or_default()
        }
    };
    // Refuse a folder that is itself over the bound before the stream starts. A folder deeper in
    // the tree is found mid-walk and fails the stream.
    let dirs: Vec<PathBuf> = parts.iter().map(|part| part.dir.clone()).collect();
    let counted = tokio::task::spawn_blocking(move || over_the_bound(&dirs, limit)).await;
    if let Ok(Some(limit)) = counted {
        return super::too_many_entries(limit);
    }
    let body = match format {
        Format::Zip => Body::from_stream(download::stream_parts(parts, opts, permit)),
        Format::Tar | Format::TarGz => Body::from_stream(tarball::stream_parts(
            parts,
            opts,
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

/// The parts of an archive of the top level: the roots the caller can read, or those of them
/// `selected` names. Blocking.
fn root_parts(
    roots: &Roots,
    names: &NameFilter,
    filter: &ReadFilter,
    selected: &HashSet<OsString>,
) -> Vec<Part> {
    roots
        .readable_mounts(names, filter)
        .filter(|(mount, _)| {
            selected.is_empty() || selected.contains(OsStr::new(mount.name.as_str()))
        })
        .map(|(mount, _)| Part {
            name: Some(mount.name.clone()),
            dir: mount.root.canon.clone(),
        })
        .collect()
}

/// The bound, when one of `dirs` holds more entries than it.
fn over_the_bound(dirs: &[PathBuf], limit: usize) -> Option<usize> {
    dirs.iter().find_map(|dir| {
        let error = crate::dir_limit::check(dir, limit).err()?;
        crate::dir_limit::too_many(&error)
    })
}

/// The served folder's own name, for a download of it with one root.
fn root_name(s: &AppState) -> String {
    s.roots
        .mounts()
        .first()
        .and_then(|mount| mount.root.canon.file_name())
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
