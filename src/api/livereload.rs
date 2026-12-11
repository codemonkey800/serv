//! `GET /__serv/livereload` (SSE) and `GET /__serv/livereload.js`.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use tokio::sync::broadcast::error::RecvError;

use crate::access::Caller;
use crate::livereload::change_for;
use crate::state::AppState;

/// The client script: EventSource reconnects on its own. The event stream URL is resolved
/// against the script's own URL, so it follows the path prefix without the script knowing it.
pub const SCRIPT: &str = r#"(() => {
  if (window.__servLiveReload) return;
  window.__servLiveReload = true;
  const src = document.currentScript?.src;
  const es = new EventSource(src ? new URL('livereload', src) : '/__serv/livereload');
  es.addEventListener('css', () => {
    const stamp = String(Date.now());
    for (const link of document.querySelectorAll('link[rel~="stylesheet" i]')) {
      try {
        const url = new URL(link.getAttribute('href') || '', location.href);
        url.searchParams.set('__serv_lr', stamp);
        link.href = url.href;
      } catch (_) {}
    }
  });
  es.addEventListener('reload', () => location.reload());
})();
"#;

fn disabled() -> Response {
    super::error(StatusCode::NOT_FOUND, "not_found", "live reload is off")
}

/// The event stream. Each subscriber gets only the changes under folders its caller can read,
/// so a private file's name never reaches someone who can't read it. The watcher follows links,
/// so a path must be readable as given and at its real location (see [`crate::livereload::Batch`]).
pub async fn events(State(s): State<AppState>, req: Request) -> Response {
    let Some(rx) = s.reload.subscribe() else {
        return disabled();
    };
    let caller = Caller::of(req.extensions());
    // One file served: there are no folders to scope to.
    let filter = (!s.config.root.is_file())
        .then(|| s.access.read_filter(&caller))
        .filter(|f| f.uniform() != Some(true));
    // A first comment flushes the headers right away.
    let hello = stream::once(async { Ok::<_, Infallible>(Event::default().comment("serv")) });
    let changes = stream::unfold((rx, filter), |(mut rx, filter)| async move {
        loop {
            match rx.recv().await {
                Ok(batch) => {
                    let change = match &filter {
                        Some(f) => {
                            let kept = batch.readable(|p| f.allows(&format!("/{p}")));
                            change_for(&kept, |_| true)
                        }
                        None => change_for(&batch.paths, |_| true),
                    };
                    let Some(c) = change else { continue };
                    let ev = Event::default().event(c.event).data(c.path);
                    return Some((Ok::<_, Infallible>(ev), (rx, filter)));
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return None,
            }
        }
    });
    let body = futures_util::StreamExt::chain(hello, changes);
    Sse::new(body)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

pub async fn script(State(s): State<AppState>) -> Response {
    if !s.reload.enabled() {
        return disabled();
    }
    let mut res = SCRIPT.into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/javascript; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}
