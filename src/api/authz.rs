//! The read check every route shares, and the 401 or 403 it answers with.
//!
//! [`resolve_read`] is the one read check. It looks at the path as the request asked for it
//! first, with no disk access, then at the real location after links are followed, so a link
//! can't carry a caller into a folder they can't read. A refusal is a 401 for a caller who
//! could sign in and a 403 for everyone else, never a 404 (a 404 would stop browsers prompting
//! for a login on a shared private link).
//!
//! [`resolve_quiet`] is the same check for a file served in place of the one asked for
//! (`index.html`, the `-e` extension, the `--spa` file, `404.html`): a refused file reads as
//! missing. [`child_readable`] is the filter for one entry of a folder listing.
//!
//! With several roots there is also the virtual top level, which is no [`Resolved`]:
//! [`resolve_target`] is the read check of the routes that can answer for it.

use std::path::{Path, PathBuf};

use axum::extract::Request;
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;

use crate::access::{Access, Caller, Op};
use crate::roots::Roots;
use crate::safe_path::{self, PathError, Resolved};
use crate::state::AppState;

/// Who is asking, and whether a refusal should open the browser's login dialog.
#[derive(Debug, Clone)]
pub struct Asker {
    pub caller: Caller,
    /// Whether a 401 carries `WWW-Authenticate`. False for the UI's own `fetch` calls
    /// (`X-Serv-UI: 1`) and for requests a browser makes for a sub-resource or an
    /// `EventSource` (`Sec-Fetch-Mode` is anything but `navigate`): a login dialog for each of
    /// them would be noise. curl, rclone and WebDAV clients send neither header.
    pub challenge: bool,
}

impl Asker {
    /// The asker of `req`: the caller the auth layer stored, and the challenge rule.
    pub fn of(req: &Request) -> Asker {
        Asker::from_parts(req.extensions(), req.headers())
    }

    /// The same, from the parts of a request.
    pub fn from_parts(extensions: &Extensions, headers: &HeaderMap) -> Asker {
        let from_ui = headers
            .get("x-serv-ui")
            .is_some_and(|v| v.as_bytes() == b"1");
        let sub_resource = headers
            .get("sec-fetch-mode")
            .is_some_and(|v| !v.as_bytes().eq_ignore_ascii_case(b"navigate"));
        Asker {
            caller: Caller::of(extensions),
            challenge: !(from_ui || sub_resource),
        }
    }
}

/// The 401 `unauthorized`, with `WWW-Authenticate: Basic realm="serv"` when `challenge`.
pub fn unauthorized(challenge: bool) -> Response {
    let mut res = crate::api::error(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "authentication required",
    );
    if challenge {
        res.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Basic realm=\"serv\""),
        );
    }
    res
}

/// The answer for a caller who may not do something: 401 for an anonymous caller when a user
/// is defined (signing in could help), else 403 `forbidden` with `message`. The 401 carries the
/// challenge only when some user has a password to answer it with.
pub fn refuse(s: &AppState, asker: &Asker, message: String) -> Response {
    if asker.caller == Caller::Anonymous && !s.users.is_empty() {
        unauthorized(asker.challenge && s.users.has_passwords())
    } else {
        crate::api::error(StatusCode::FORBIDDEN, "forbidden", message)
    }
}

/// Why a read didn't resolve.
#[derive(Debug)]
pub enum ReadError {
    /// The caller may not read here. The response is the 401 or 403.
    Denied(Response),
    /// The path is bad, hidden, missing or outside the root.
    Path(PathError),
}

impl ReadError {
    /// The response to send: the refusal itself, or the path error's JSON error.
    pub fn into_response(self) -> Response {
        match self {
            ReadError::Denied(res) => res,
            ReadError::Path(e) => crate::api::path_error(e),
        }
    }
}

/// Why the blocking part of a read check didn't find a readable target.
enum Blocked {
    Denied,
    Path(PathError),
}

/// The disk half of the read check, as a closure for a blocking thread: resolves `url_path`
/// and checks the real location (`asked` is the path as asked, already checked).
fn check(
    s: &AppState,
    caller: &Caller,
    url_path: &str,
    asked: PathBuf,
) -> impl FnOnce() -> Result<Resolved, Blocked> + Send + 'static {
    let roots = s.roots.clone();
    let opts = s.resolve_opts();
    let access = s.access.clone();
    let caller = caller.clone();
    let url_path = url_path.to_owned();
    move || match roots.resolve(&url_path, &opts) {
        Ok(resolved) => match roots.rel_of(&resolved.fs_path) {
            // A target outside every root (`--follow-external-symlinks`): the asked path
            // counted. One in another root is judged by that root's rules.
            Some(real) if !access.can(&caller, &real, Op::Read) => Err(Blocked::Denied),
            _ => Ok(resolved),
        },
        Err(PathError::NotFound) => {
            if denied_when_missing(&access, &caller, &roots, &asked) {
                Err(Blocked::Denied)
            } else {
                Err(Blocked::Path(PathError::NotFound))
            }
        }
        Err(e) => Err(Blocked::Path(e)),
    }
}

/// A path that finds nothing under a link into a folder the caller can't read must answer as a
/// refusal, not a 404: a 404 would show which names exist there. That is a missing name, and
/// also anything else that can't be resolved: a path that runs on past a file, reaches a broken
/// link or a link loop, goes into a folder serv can't open or holds a name that is too long.
/// Only with more than one rule, and never for a root that is one file.
pub(crate) fn denied_when_missing(
    access: &Access,
    caller: &Caller,
    roots: &Roots,
    asked: &Path,
) -> bool {
    if access.rule_count() < 2 || roots.file().is_some() {
        return false;
    }
    // No filesystem path: the top level itself, or a name that is no root.
    let Some(target) = roots.fs_path(asked) else {
        return false;
    };
    match roots.real_of_new(&target) {
        Ok(real) => !access.can(caller, &real, Op::Read),
        // Any other failure to resolve: past a file, a broken link, a loop, a folder serv can't
        // open. The path may lead into a closed folder, or with a top level another root,
        // through a link, so the deepest ancestor that does resolve decides.
        Err(_) => target
            .ancestors()
            .find_map(|path| std::fs::canonicalize(path).ok())
            .and_then(|canon| roots.rel_of(&canon).map(|real| real.into_owned()))
            .is_some_and(|real| !access.can(caller, &real, Op::Read)),
    }
}

/// Resolves `url_path` for a read, the one read check on every route.
///
/// In order: the path as asked is checked with no disk access (a bad or hidden name is a path
/// error, a refused read is `Denied`); then the path is resolved, and its real location must
/// allow `read` too; a missing path is checked at the real location of its deepest existing
/// ancestor, so a name under a link into a closed folder is refused, not "not found".
pub async fn resolve_read(
    s: &AppState,
    asker: &Asker,
    url_path: &str,
) -> Result<Resolved, ReadError> {
    let asked = safe_path::asked(url_path, &s.names).map_err(ReadError::Path)?;
    if !s.access.can(&asker.caller, &asked, Op::Read) {
        let message = format!("read is not allowed at {}", safe_path::virtual_path(&asked));
        return Err(ReadError::Denied(refuse(s, asker, message)));
    }
    let message = format!("read is not allowed at {}", safe_path::virtual_path(&asked));
    let work = check(s, &asker.caller, url_path, asked);
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(resolved)) => Ok(resolved),
        Ok(Err(Blocked::Denied)) => Err(ReadError::Denied(refuse(s, asker, message))),
        Ok(Err(Blocked::Path(e))) => Err(ReadError::Path(e)),
        Err(_) => Err(ReadError::Path(PathError::NotFound)),
    }
}

/// What a read route that can answer for the top level was asked for.
#[derive(Debug)]
// Returned once per request and matched at once, so boxing would only add an allocation.
#[allow(clippy::large_enum_variant)]
pub enum Target {
    /// The virtual top level of several roots. It is no [`Resolved`]: nothing on disk is it.
    Top,
    Path(Resolved),
}

/// [`resolve_read`], or [`Target::Top`] for the top level, which needs `read` at `/`. With one
/// root `/` is the served folder, a [`Target::Path`].
pub async fn resolve_target(
    s: &AppState,
    asker: &Asker,
    url_path: &str,
) -> Result<Target, ReadError> {
    if !s.roots.is_top(url_path) {
        return resolve_read(s, asker, url_path).await.map(Target::Path);
    }
    if !s.access.can(&asker.caller, Path::new(""), Op::Read) {
        let message = "read is not allowed at /".to_string();
        return Err(ReadError::Denied(refuse(s, asker, message)));
    }
    Ok(Target::Top)
}

/// The same check for a file opened in place of the one asked for. `None` when the file is
/// missing or `caller` may not read it, so the caller acts as if it weren't there.
pub async fn resolve_quiet(s: &AppState, caller: &Caller, url_path: &str) -> Option<Resolved> {
    let asked = safe_path::asked(url_path, &s.names).ok()?;
    if !s.access.can(caller, &asked, Op::Read) {
        return None;
    }
    let work = check(s, caller, url_path, asked);
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(resolved)) => Some(resolved),
        _ => None,
    }
}

/// Whether `caller` may read the canonical path `canon`. A path outside every root is
/// readable: only `--follow-external-symlinks` leads there, and the path as asked has already been checked.
pub fn can_read_canon(s: &AppState, caller: &Caller, canon: &Path) -> bool {
    match s.roots.rel_of(canon) {
        Some(real) => s.access.can(caller, &real, Op::Read),
        None => true,
    }
}

/// Whether one entry of a folder the caller can already read belongs in its listing.
///
/// `real_parent` is the folder's real root-relative location, virtual with a top level. A
/// plain file takes its folder's answer, which is already `true`, since rules are per folder. A
/// real child folder is judged at `real_parent/name`. A symlink is judged at its target's real
/// location (`link_target`, a canonical path; one outside every root is readable). With one
/// rule, the answer is always yes.
///
/// `real_parent` is `None` for a folder outside every root. Such a folder can hold links back
/// into a root, and roots themselves, so every entry is judged by its canonical path: the
/// caller passes it as `link_target`, link or not, and one inside a root is judged by that
/// root's rules.
pub fn child_readable(
    access: &Access,
    caller: &Caller,
    roots: &Roots,
    real_parent: Option<&Path>,
    name: &str,
    link_target: Option<&Path>,
) -> bool {
    if access.rule_count() < 2 {
        return true;
    }
    match (link_target, real_parent) {
        (Some(target), _) => match roots.rel_of(target) {
            Some(real) => access.can(caller, &real, Op::Read),
            None => true,
        },
        (None, Some(real_parent)) => access.can(caller, &real_parent.join(name), Op::Read),
        (None, None) => true,
    }
}

/// Content types that can't run script as a page: a browser draws them, it doesn't run them.
/// SVG is the exception (it carries script), and PDF is here because Chrome won't show a PDF
/// sent with `sandbox`.
fn inert(content_type: &str) -> bool {
    let essence = crate::files::mime::essence(content_type);
    if essence == "image/svg+xml" {
        return false;
    }
    essence == "application/pdf"
        || ["image/", "audio/", "video/", "font/"]
            .iter()
            .any(|p| essence.starts_with(p))
}

/// A writable share can serve active content from the same origin as saved upload state.
/// Sandbox raw pages there unless the operator trusts the publishers. The access rules still
/// require the stricter sandbox for limited writers at either the asked or the real location.
pub fn sandbox_for(s: &AppState, asked: &Path, real: Option<&Path>, content_type: &str) -> bool {
    !inert(content_type)
        && ((!s.config.trusted_static_site && s.access.any_write())
            || s.access.sandboxed(asked)
            || real.is_some_and(|r| s.access.sandboxed(r)))
}

/// [`sandbox_for`] for a resolved file: its asked path is `file.rel`, its real location the
/// canonical path under the root (none outside it).
pub fn sandbox_file(s: &AppState, file: &Resolved, content_type: &str) -> bool {
    let asked = file.rel.trim_start_matches('/');
    sandbox_for(
        s,
        Path::new(asked),
        s.roots.rel_of(&file.fs_path).as_deref(),
        content_type,
    )
}

/// Adds `Content-Security-Policy: sandbox` to `headers`.
pub fn add_sandbox(headers: &mut HeaderMap) {
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
}

#[cfg(test)]
mod tests {
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    use axum::http::Request as HttpRequest;
    use tempfile::TempDir;

    use super::*;
    use crate::access::{Grants, Ops, Rule, User, Users};
    use crate::config::Config;

    fn rule(folder: &str, grants: Grants) -> Rule {
        Rule {
            folder: PathBuf::from(folder),
            grants,
        }
    }

    /// `/`: anyone reads. `/private`: only alice. Users alice and bob.
    fn state(tmp: &TempDir) -> AppState {
        let mut config = Config::for_root(tmp.path());
        config.dotfiles = false;
        let mut s = AppState::new(config, None).unwrap();
        s.users = Users::new(vec![
            User::parse("alice:pw-a").unwrap(),
            User::parse("bob:pw-b").unwrap(),
        ])
        .unwrap()
        .into();
        s.access = Access::from_rules(vec![
            rule("", Grants::anyone(Ops::READ)),
            rule("private", Grants::named("alice", Ops::ALL)),
        ])
        .into();
        s
    }

    fn tree() -> TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        fs::create_dir_all(p.join("pub")).unwrap();
        fs::create_dir_all(p.join("private")).unwrap();
        fs::write(p.join("a.txt"), "a").unwrap();
        fs::write(p.join("pub/p.txt"), "p").unwrap();
        fs::write(p.join("private/s.txt"), "s").unwrap();
        fs::write(p.join(".hidden"), "h").unwrap();
        tmp
    }

    fn asker(caller: Caller) -> Asker {
        Asker {
            caller,
            challenge: true,
        }
    }

    fn alice() -> Caller {
        Caller::User("alice".into())
    }

    fn bob() -> Caller {
        Caller::User("bob".into())
    }

    fn headers(pairs: &[(&str, &str)]) -> Asker {
        let mut b = HttpRequest::builder();
        for (k, v) in pairs {
            b = b.header(*k, *v);
        }
        Asker::of(&b.body(axum::body::Body::empty()).unwrap())
    }

    #[test]
    fn challenge_is_on_without_headers_and_for_navigations() {
        assert!(headers(&[]).challenge);
        assert!(headers(&[("sec-fetch-mode", "navigate")]).challenge);
    }

    #[test]
    fn challenge_is_off_for_sub_resources_and_the_ui() {
        for mode in ["cors", "no-cors", "same-origin"] {
            assert!(!headers(&[("sec-fetch-mode", mode)]).challenge, "{mode}");
        }
        assert!(!headers(&[("x-serv-ui", "1")]).challenge);
        // Only the exact value counts for the UI header.
        assert!(headers(&[("x-serv-ui", "0")]).challenge);
    }

    #[test]
    fn unauthorized_challenges_only_when_asked() {
        let res = unauthorized(true);
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            res.headers().get(header::WWW_AUTHENTICATE).unwrap(),
            "Basic realm=\"serv\""
        );
        let res = unauthorized(false);
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
        assert!(res.headers().get(header::WWW_AUTHENTICATE).is_none());
    }

    #[test]
    fn refuse_picks_401_or_403() {
        let tmp = tree();
        let mut s = state(&tmp);
        let anon = asker(Caller::Anonymous);
        let res = refuse(&s, &anon, "no".into());
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
        assert!(res.headers().contains_key(header::WWW_AUTHENTICATE));

        let res = refuse(&s, &asker(bob()), "no".into());
        assert_eq!(res.status(), StatusCode::FORBIDDEN);

        s.users = Users::default().into();
        let res = refuse(&s, &anon, "no".into());
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }

    async fn status(r: Result<Resolved, ReadError>) -> StatusCode {
        match r {
            Ok(_) => StatusCode::OK,
            Err(e) => e.into_response().status(),
        }
    }

    #[tokio::test]
    async fn resolve_read_allows_and_refuses() {
        let tmp = tree();
        let s = state(&tmp);
        let anon = asker(Caller::Anonymous);
        assert!(resolve_read(&s, &anon, "/pub/p.txt").await.is_ok());
        assert_eq!(
            status(resolve_read(&s, &anon, "/private/s.txt").await).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status(resolve_read(&s, &asker(bob()), "/private/s.txt").await).await,
            StatusCode::FORBIDDEN
        );
        assert!(
            resolve_read(&s, &asker(alice()), "/private/s.txt")
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn refusal_names_the_path_as_asked() {
        let tmp = tree();
        let s = state(&tmp);
        let res = resolve_read(&s, &asker(bob()), "/private/s.txt")
            .await
            .unwrap_err()
            .into_response();
        let body = axum::body::to_bytes(res.into_body(), 4096).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["error"], "forbidden");
        assert_eq!(v["message"], "read is not allowed at /private/s.txt");
    }

    #[tokio::test]
    async fn refusal_does_not_touch_the_disk() {
        let tmp = tree();
        let s = state(&tmp);
        // Nothing named `nope` exists, and the answer is still a refusal, not a 404.
        let r = resolve_read(&s, &asker(bob()), "/private/nope/deeper").await;
        assert!(matches!(r, Err(ReadError::Denied(_))));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_into_a_closed_folder_is_refused() {
        let tmp = tree();
        symlink(tmp.path().join("private"), tmp.path().join("pub/link")).unwrap();
        symlink(
            tmp.path().join("private/s.txt"),
            tmp.path().join("pub/file-link"),
        )
        .unwrap();
        let s = state(&tmp);
        let bob = asker(bob());
        for path in ["/pub/link", "/pub/link/s.txt", "/pub/file-link"] {
            let r = resolve_read(&s, &bob, path).await;
            assert!(matches!(r, Err(ReadError::Denied(_))), "{path}");
        }
        // The message still names the path as asked, never the real location.
        let res = resolve_read(&s, &bob, "/pub/link/s.txt")
            .await
            .unwrap_err()
            .into_response();
        let body = axum::body::to_bytes(res.into_body(), 4096).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["message"], "read is not allowed at /pub/link/s.txt");
        // The one who may read there gets through.
        assert!(
            resolve_read(&s, &asker(alice()), "/pub/link/s.txt")
                .await
                .is_ok()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_missing_name_under_a_closed_link_is_refused_not_missing() {
        let tmp = tree();
        symlink(tmp.path().join("private"), tmp.path().join("pub/link")).unwrap();
        let s = state(&tmp);
        let r = resolve_read(&s, &asker(bob()), "/pub/link/nope.txt").await;
        assert!(matches!(r, Err(ReadError::Denied(_))));
    }

    /// Who may not read `/private`: each caller gets the refusal there, and a user who may
    /// gets a 404. With one rule there is nothing to refuse.
    #[cfg(unix)]
    async fn refused_past_the_closed_link(tmp: &TempDir, path: &str) {
        let mut s = state(tmp);
        for caller in [bob(), Caller::Anonymous] {
            let r = resolve_read(&s, &asker(caller.clone()), path).await;
            assert!(matches!(r, Err(ReadError::Denied(_))), "{path} {caller:?}");
        }
        let r = resolve_read(&s, &asker(alice()), path).await;
        assert!(
            matches!(r, Err(ReadError::Path(PathError::NotFound))),
            "{path} as alice"
        );
        s.access = Access::from_rules(vec![rule("", Grants::anyone(Ops::READ))]).into();
        let r = resolve_read(&s, &asker(bob()), path).await;
        assert!(
            matches!(r, Err(ReadError::Path(PathError::NotFound))),
            "{path} with one rule"
        );
    }

    /// Where every caller can read, `path` is just missing.
    #[cfg(unix)]
    async fn not_found_for_everyone(tmp: &TempDir, path: &str) {
        let s = state(tmp);
        for caller in [alice(), bob(), Caller::Anonymous] {
            let r = resolve_read(&s, &asker(caller.clone()), path).await;
            assert!(
                matches!(r, Err(ReadError::Path(PathError::NotFound))),
                "{path} {caller:?}"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_path_past_a_file_under_a_closed_link_is_refused() {
        let tmp = tree();
        symlink(tmp.path().join("private"), tmp.path().join("pub/link")).unwrap();
        refused_past_the_closed_link(&tmp, "/pub/link/s.txt/x").await;
        not_found_for_everyone(&tmp, "/pub/p.txt/x").await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_broken_link_under_a_closed_link_is_refused() {
        let tmp = tree();
        symlink(tmp.path().join("private"), tmp.path().join("pub/link")).unwrap();
        symlink("gone", tmp.path().join("private/dangling")).unwrap();
        symlink("gone", tmp.path().join("pub/dangling")).unwrap();
        symlink("loop", tmp.path().join("private/loop")).unwrap();
        refused_past_the_closed_link(&tmp, "/pub/link/dangling").await;
        refused_past_the_closed_link(&tmp, "/pub/link/dangling/x").await;
        refused_past_the_closed_link(&tmp, "/pub/link/loop").await;
        refused_past_the_closed_link(&tmp, "/pub/link/loop/x").await;
        not_found_for_everyone(&tmp, "/pub/dangling").await;
        not_found_for_everyone(&tmp, "/pub/dangling/x").await;
    }

    #[tokio::test]
    async fn a_missing_name_in_an_open_folder_is_not_found() {
        let tmp = tree();
        let s = state(&tmp);
        let r = resolve_read(&s, &asker(Caller::Anonymous), "/pub/nope.txt").await;
        assert!(matches!(r, Err(ReadError::Path(PathError::NotFound))));
        let r = resolve_read(&s, &asker(alice()), "/private/nope.txt").await;
        assert!(matches!(r, Err(ReadError::Path(PathError::NotFound))));
    }

    #[tokio::test]
    async fn hidden_and_parent_paths_are_path_errors() {
        let tmp = tree();
        let s = state(&tmp);
        let anon = asker(Caller::Anonymous);
        let r = resolve_read(&s, &anon, "/.hidden").await;
        assert!(matches!(r, Err(ReadError::Path(PathError::NotFound))));
        let r = resolve_read(&s, &anon, "/pub/../a.txt").await;
        assert!(matches!(r, Err(ReadError::Path(PathError::BadRequest))));
        let r = resolve_read(&s, &anon, "/%2e%2e/a.txt").await;
        assert!(matches!(r, Err(ReadError::Path(PathError::BadRequest))));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resolve_quiet_hides_what_is_refused_or_missing() {
        let tmp = tree();
        symlink(
            tmp.path().join("private/s.txt"),
            tmp.path().join("pub/link.txt"),
        )
        .unwrap();
        let s = state(&tmp);
        assert!(
            resolve_quiet(&s, &Caller::Anonymous, "/pub/p.txt")
                .await
                .is_some()
        );
        assert!(
            resolve_quiet(&s, &Caller::Anonymous, "/pub/missing")
                .await
                .is_none()
        );
        assert!(
            resolve_quiet(&s, &Caller::Anonymous, "/private/s.txt")
                .await
                .is_none()
        );
        assert!(resolve_quiet(&s, &bob(), "/pub/link.txt").await.is_none());
        assert!(resolve_quiet(&s, &alice(), "/pub/link.txt").await.is_some());
    }

    #[test]
    fn can_read_canon_checks_the_real_location() {
        let tmp = tree();
        let s = state(&tmp);
        let canon = |p: &str| fs::canonicalize(tmp.path().join(p)).unwrap();
        assert!(can_read_canon(&s, &bob(), &canon("pub/p.txt")));
        assert!(!can_read_canon(&s, &bob(), &canon("private/s.txt")));
        assert!(can_read_canon(&s, &alice(), &canon("private/s.txt")));
        // Outside the root: readable, the path as asked has been checked.
        let other = tempfile::tempdir().unwrap();
        let outside = fs::canonicalize(other.path()).unwrap();
        assert!(can_read_canon(&s, &bob(), &outside));
    }

    #[test]
    fn child_readable_filters_folders_and_links() {
        let tmp = tree();
        let outside = tempfile::tempdir().unwrap();
        let s = state(&tmp);
        let root = &s.roots;
        let access = &s.access;
        let canon = |p: &str| fs::canonicalize(tmp.path().join(p)).unwrap();
        let bob = bob();
        let alice = alice();
        let anon = Caller::Anonymous;

        let at_root = Some(Path::new(""));
        // A plain file, and a readable child folder.
        assert!(child_readable(access, &bob, root, at_root, "a.txt", None));
        assert!(child_readable(access, &bob, root, at_root, "pub", None));
        // An unreadable child folder.
        assert!(!child_readable(
            access, &bob, root, at_root, "private", None
        ));
        assert!(!child_readable(
            access, &anon, root, at_root, "private", None
        ));
        assert!(child_readable(
            access, &alice, root, at_root, "private", None
        ));
        // A link to each.
        let to_pub = canon("pub");
        let to_private = canon("private");
        let to_secret = canon("private/s.txt");
        assert!(child_readable(
            access,
            &bob,
            root,
            at_root,
            "l",
            Some(&to_pub)
        ));
        assert!(!child_readable(
            access,
            &bob,
            root,
            at_root,
            "l",
            Some(&to_private)
        ));
        assert!(!child_readable(
            access,
            &bob,
            root,
            at_root,
            "l",
            Some(&to_secret)
        ));
        assert!(child_readable(
            access,
            &alice,
            root,
            at_root,
            "l",
            Some(&to_secret)
        ));
        // A link out of the root.
        let out = fs::canonicalize(outside.path()).unwrap();
        assert!(child_readable(access, &bob, root, at_root, "l", Some(&out)));
        // With no location for the folder or the entry there is nothing to judge.
        assert!(child_readable(access, &bob, root, None, "private", None));
        // A folder below the root.
        let in_pub = Some(Path::new("pub"));
        assert!(child_readable(access, &bob, root, in_pub, "p.txt", None));
    }

    #[test]
    fn child_readable_judges_an_outside_folder_by_each_entry() {
        let tmp = tree();
        let outside = tempfile::tempdir().unwrap();
        let mut s = state(&tmp);
        let canon = |p: &str| fs::canonicalize(tmp.path().join(p)).unwrap();
        let out = fs::canonicalize(outside.path()).unwrap();
        // The folder holding the entries is outside the root: `real_parent` is `None`.
        let shown = |s: &AppState, caller: &Caller, target: &Path| {
            child_readable(&s.access, caller, &s.roots, None, "l", Some(target))
        };
        let to_private = canon("private");
        let to_secret = canon("private/s.txt");
        let to_pub = canon("pub");
        let to_root = canon("");
        for caller in [bob(), Caller::Anonymous] {
            assert!(!shown(&s, &caller, &to_private), "{caller:?}");
            assert!(!shown(&s, &caller, &to_secret), "{caller:?}");
            assert!(shown(&s, &caller, &to_pub), "{caller:?}");
            assert!(shown(&s, &caller, &out), "{caller:?}");
        }
        assert!(shown(&s, &alice(), &to_private));
        assert!(shown(&s, &alice(), &to_secret));
        // The served folder itself, listed in its parent, follows the rule of `/`.
        assert!(shown(&s, &bob(), &to_root));
        s.access = Access::from_rules(vec![
            rule("", Grants::named("alice", Ops::ALL)),
            rule("pub", Grants::anyone(Ops::READ)),
        ])
        .into();
        assert!(!shown(&s, &bob(), &to_root));
        assert!(shown(&s, &alice(), &to_root));
        // One rule: nothing is filtered.
        s.access = Access::from_rules(vec![rule("", Grants::anyone(Ops::READ))]).into();
        assert!(shown(&s, &bob(), &to_private));
    }

    #[test]
    fn child_readable_with_one_rule_is_always_yes() {
        let tmp = tree();
        let s = AppState::new(Config::for_root(tmp.path()), None).unwrap();
        assert_eq!(s.access.rule_count(), 1);
        let target = fs::canonicalize(tmp.path().join("private")).unwrap();
        assert!(child_readable(
            &s.access,
            &Caller::Anonymous,
            &s.roots,
            Some(Path::new("")),
            "private",
            Some(&target),
        ));
    }

    /// `/drop`: anyone uploads, alice everything. The rest of `state`'s rules.
    fn with_drop(tmp: &TempDir) -> AppState {
        let mut s = state(tmp);
        s.access = Access::from_rules(vec![
            rule("", Grants::anyone(Ops::READ)),
            rule("private", Grants::named("alice", Ops::ALL)),
            rule(
                "drop",
                Grants::anyone(Ops::of(Op::Upload)).union(&Grants::named("alice", Ops::ALL)),
            ),
        ])
        .into();
        s
    }

    #[test]
    fn sandbox_follows_the_rule_at_the_asked_path_or_the_real_location() {
        let tmp = tree();
        let mut s = with_drop(&tmp);
        std::sync::Arc::make_mut(&mut s.config).trusted_static_site = true;
        assert!(sandbox_for(&s, Path::new("drop/x.html"), None, "text/html"));
        assert!(!sandbox_for(&s, Path::new("pub/x.html"), None, "text/html"));
        // A file in a readable folder that is a link into the drop box.
        assert!(sandbox_for(
            &s,
            Path::new("pub/link.html"),
            Some(Path::new("drop/x.html")),
            "text/html"
        ));
        // The root rule gives no one upload.
        assert!(!sandbox_for(&s, Path::new("a.txt"), None, "text/plain"));
    }

    #[test]
    fn sandbox_skips_types_that_cannot_run_script() {
        let tmp = tree();
        let s = with_drop(&tmp);
        let drop = Path::new("drop/x");
        for ty in [
            "image/png",
            "image/jpeg",
            "audio/mpeg",
            "video/mp4",
            "font/woff2",
            "application/pdf",
            "IMAGE/PNG; charset=x",
        ] {
            assert!(!sandbox_for(&s, drop, None, ty), "{ty}");
        }
        for ty in [
            "image/svg+xml",
            "text/html; charset=utf-8",
            "application/xhtml+xml",
            "text/plain",
            "application/octet-stream",
        ] {
            assert!(sandbox_for(&s, drop, None, ty), "{ty}");
        }
    }

    #[test]
    fn uniform_rights_need_explicit_trust_to_serve_active_pages() {
        let tmp = tree();
        let mut s = state(&tmp);
        s.access =
            Access::from_rules(vec![rule("", Grants::anyone(Ops::READ.with(Op::Upload)))]).into();
        assert!(sandbox_for(&s, Path::new("x.html"), None, "text/html"));
        std::sync::Arc::make_mut(&mut s.config).trusted_static_site = true;
        assert!(!sandbox_for(&s, Path::new("x.html"), None, "text/html"));
    }
}
