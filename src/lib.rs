//! serv: a fast static file server with a built-in file browser.

pub mod access;
pub mod api;
pub mod archive;
pub mod banner;
pub mod bind;
pub mod cli;
pub mod config;
pub mod config_file;
pub mod dav;
pub mod dir_limit;
pub mod fallback;
pub mod files;
pub mod generate;
pub mod hash_password;
pub mod kind;
pub mod layers;
pub mod livereload;
pub mod media;
pub mod names;
pub mod prefix;
pub mod roots;
pub mod safe_path;
pub mod search;
pub mod server;
pub mod sort;
pub mod state;
pub mod thumbs;
pub mod trusted_proxy;
pub mod ui;
pub mod write;

/// Directories a request-driven `walkdir` walk keeps open at once. walkdir 3 holds every
/// ancestor open by default (one descriptor per level, two when following links), so a deep
/// tree could exhaust the process's descriptors. This is walkdir 2's default; deeper levels
/// fall back to full paths.
pub(crate) const WALK_MAX_OPEN: usize = 10;

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::Router;
use futures_util::FutureExt;
use tokio::net::TcpListener;

use crate::bind::{BindAddr, Listener};
use crate::config::Config;
use crate::state::AppState;

/// Builds the full app: route table, state and middleware.
pub fn app(state: AppState) -> Router {
    let router = api::routes(&state.config).with_state(state.clone());
    layers::apply(router, &state)
}

/// Validates, binds, prints the banner, opens the browser for `-o`, and serves until Ctrl-C or SIGTERM.
pub async fn run(mut config: Config) -> Result<()> {
    // Before anything is bound or printed: a signal sent right after the banner must be a clean
    // stop, so the handlers can't wait for the server loop to start.
    let shutdown = Shutdown::install();
    config.validate()?;
    config.check_random_route()?;
    // A bad log file stops serv here, before it binds and prints the banner.
    layers::log::probe(&config)?;
    if let Some(warning) = config.auth_file_warning() {
        // Not `tracing`: a log filter or `--silent` must not hide a security warning.
        eprintln!("serv: warning: {warning}");
    }
    if config.random_route {
        config.path_prefix = config
            .path_prefix
            .with_random_segment()
            .context("--random-route could not get random bytes from the operating system")?;
    }
    let mut listeners: Vec<Listener> = server::bind(&config)
        .await?
        .into_iter()
        .map(Listener::from)
        .collect();
    listeners.extend(bind::bind_sockets(&config.address)?);
    // Show and open what was bound: the default `::` may have been skipped.
    config.address = bound_addrs(&listeners)?;
    anyhow::ensure!(!listeners.is_empty(), "no listener was bound");
    let port = first_tcp_addr(&listeners)?.map(|a| a.port());
    let roots = config.roots()?;
    // The port is unused when no IP address is bound.
    if roots.has_top() {
        banner::print_roots(&config, roots.mounts(), port.unwrap_or(0));
    } else {
        let root = std::fs::canonicalize(&config.root)?;
        banner::print(&config, &root, port.unwrap_or(0));
    }
    if let Some(path) = &config.open {
        match open_url(&config, port, path) {
            Some(url) => {
                if let Err(e) = open::that_detached(&url) {
                    tracing::warn!("could not open the browser at {url}: {e}");
                }
            }
            None => tracing::warn!(
                "-o is skipped: a browser can't open a Unix socket, and no IP address is bound"
            ),
        }
    }
    serve_with_shutdown(listeners, config, shutdown).await
}

/// The URL `-o` opens: the first local or network URL plus `path`, or `None` when no TCP port is
/// bound (only Unix sockets).
fn open_url(config: &Config, port: Option<u16>, path: &str) -> Option<String> {
    let port = port?;
    let path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    Some(
        config
            .path_prefix
            .url(&banner::primary_url(config, port), &path),
    )
}

/// The addresses the listeners are actually bound to, in order. Replaces
/// `config.address` so the banner, `-o` and `info.lanUrls` list what is served.
fn bound_addrs(listeners: &[Listener]) -> std::io::Result<Vec<BindAddr>> {
    listeners.iter().map(Listener::addr).collect()
}

/// The socket address of the first TCP listener, if there is one.
fn first_tcp_addr(listeners: &[Listener]) -> std::io::Result<Option<SocketAddr>> {
    for l in listeners {
        if let Some(addr) = l.tcp_addr()? {
            return Ok(Some(addr));
        }
    }
    Ok(None)
}

/// Serves on a pre-bound listener until Ctrl-C or SIGTERM, then shuts down gracefully.
pub async fn serve(listener: TcpListener, config: Config) -> Result<()> {
    serve_all(vec![listener], config).await
}

/// Serves on several pre-bound listeners (TCP or Unix socket) with one app until Ctrl-C or
/// SIGTERM, then shuts down gracefully: open requests get [`SHUTDOWN_GRACE`] to finish, then
/// they are dropped. `AppState.local_addr` is the first TCP listener's address, or `None`
/// when there are only sockets. A Unix socket is removed again on shutdown.
pub async fn serve_all<L: Into<Listener>>(listeners: Vec<L>, config: Config) -> Result<()> {
    serve_with_shutdown(listeners, config, Shutdown::install()).await
}

/// [`serve_all`] with the signal handlers already installed by the caller.
async fn serve_with_shutdown<L: Into<Listener>>(
    listeners: Vec<L>,
    mut config: Config,
    shutdown: Shutdown,
) -> Result<()> {
    config.validate()?;
    let listeners: Vec<Listener> = listeners.into_iter().map(Into::into).collect();
    anyhow::ensure!(!listeners.is_empty(), "no listener to serve on");
    let local_addr = first_tcp_addr(&listeners)?;
    config.address = bound_addrs(&listeners)?;
    let has_socket = listeners.iter().any(|l| !matches!(l, Listener::Tcp(_)));
    anyhow::ensure!(
        !(config.tls && has_socket),
        "--tls can't be used with a Unix socket: let the reverse proxy terminate TLS"
    );
    let tls = if config.tls {
        Some(server::load_tls(&config).await?)
    } else {
        None
    };
    let limits = config.conn_limits;
    let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(limits.max_connections));
    let state = AppState::new(config, local_addr)?;
    if let Some(warning) = banner::plain_http_auth_warning(&state.config) {
        tracing::warn!("{warning}");
    }
    // Leftovers of an earlier run go whatever the rules say. Writes can leave partial uploads
    // or displaced folders, so a writable tree also needs periodic sweeps.
    let sweeper = state.root.file.is_none().then(|| {
        tokio::spawn(write::partial::run_sweeper(
            state.partials.clone(),
            state.root.canon.clone(),
            state.config.upload_expiry(),
            state.access.any_write(),
        ))
    });
    // Only with `--trash`, which may have nothing to fill it: an earlier run's items still
    // expire.
    #[cfg(unix)]
    let purger = state
        .config
        .trash()
        .filter(|_| state.root.file.is_none())
        .map(|expiry| tokio::spawn(write::trash::run_purger(state.root.canon.clone(), expiry)));
    let app = app(state);
    // One signal future, cloned per listener, so the grace timer below starts on the same signal.
    let signal = shutdown.wait().shared();
    let grace_signal = signal.clone();
    let servers = listeners.into_iter().map(move |listener| {
        let app = app.clone();
        let tls = tls.clone();
        let signal = signal.clone();
        let slots = slots.clone();
        async move {
            match listener {
                Listener::Tcp(listener) => {
                    server::serve_tcp(listener, app, tls, limits, slots, signal).await
                }
                #[cfg(unix)]
                Listener::Unix(socket) => {
                    socket.serve_with_limits(app, limits, slots, signal).await
                }
            }
        }
    });
    // Once the signal fires the servers stop accepting and drain. A stream that never ends (a
    // live-reload tab, a slow download) must not hold the process up, so after the grace period
    // the servers are dropped; that also removes a Unix socket (`SocketGuard`).
    let grace = async move {
        grace_signal.await;
        tokio::time::sleep(SHUTDOWN_GRACE).await;
    };
    let served = tokio::select! {
        served = futures_util::future::try_join_all(servers) => served,
        () = grace => Ok(Vec::new()),
    };
    if let Some(sweeper) = sweeper {
        sweeper.abort();
    }
    #[cfg(unix)]
    if let Some(purger) = purger {
        purger.abort();
    }
    served?;
    Ok(())
}

/// How long open requests get to finish after Ctrl-C or SIGTERM. Under Docker's 10 s stop
/// timeout, so `docker stop` never has to escalate to SIGKILL.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// How long [`block_on`] waits for blocking tasks once the future is done. They can't be
/// cancelled (a search index build over a huge tree, say), and a runtime that is simply dropped
/// waits for them without limit, which would void [`SHUTDOWN_GRACE`].
const BLOCKING_TASK_GRACE: Duration = Duration::from_secs(1);

/// Runs `future` to completion on a new multi-threaded runtime, then shuts the runtime down
/// without waiting more than [`BLOCKING_TASK_GRACE`] for blocking tasks still running. What is
/// left is cut off when the process exits, so serv stops within [`SHUTDOWN_GRACE`] plus a second.
pub fn block_on<F: std::future::Future>(future: F) -> std::io::Result<F::Output> {
    block_on_with_grace(future, BLOCKING_TASK_GRACE)
}

fn block_on_with_grace<F: std::future::Future>(
    future: F,
    grace: Duration,
) -> std::io::Result<F::Output> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let output = runtime.block_on(future);
    runtime.shutdown_timeout(grace);
    Ok(output)
}

/// The signals that stop serv: Ctrl-C, and on Unix also SIGTERM (what `docker stop`, `systemctl
/// stop` and a Kubernetes pod delete send).
///
/// [`Shutdown::install`] registers the handlers at once, and a signal that arrives before
/// [`Shutdown::wait`] is polled is remembered, so there is no window where SIGTERM still kills
/// serv with status 143.
struct Shutdown {
    #[cfg(unix)]
    int: Option<tokio::signal::unix::Signal>,
    #[cfg(unix)]
    term: Option<tokio::signal::unix::Signal>,
}

impl Shutdown {
    /// Must run inside the tokio runtime. A handler that can't be installed is skipped; with none
    /// at all, [`Shutdown::wait`] never resolves and serv runs until it is killed.
    fn install() -> Self {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            Shutdown {
                int: signal(SignalKind::interrupt()).ok(),
                term: signal(SignalKind::terminate()).ok(),
            }
        }
        #[cfg(not(unix))]
        Shutdown {}
    }

    /// Resolves on the first stop signal.
    async fn wait(self) {
        #[cfg(unix)]
        {
            async fn recv(signal: Option<tokio::signal::unix::Signal>) {
                match signal {
                    Some(mut signal) => {
                        signal.recv().await;
                    }
                    None => std::future::pending().await,
                }
            }
            tokio::select! {
                () = recv(self.int) => {}
                () = recv(self.term) => {}
            }
        }
        #[cfg(not(unix))]
        if tokio::signal::ctrl_c().await.is_err() {
            // No signal handler available: run until the process is killed.
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_on_does_not_wait_for_a_blocking_task_that_never_ends() {
        let start = std::time::Instant::now();
        let output = block_on_with_grace(
            async {
                // Detached and uncancellable, like the search index build.
                tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_secs(30)));
                tokio::time::sleep(Duration::from_millis(50)).await;
                7
            },
            Duration::from_millis(200),
        )
        .unwrap();
        assert_eq!(output, 7);
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
    }

    #[tokio::test]
    async fn bound_addrs_lists_what_the_listeners_are_bound_to() {
        let v4 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addrs = bound_addrs(&[v4.into()]).unwrap();
        assert_eq!(addrs, vec![BindAddr::from(std::net::Ipv4Addr::LOCALHOST)]);
        assert!(bound_addrs(&[]).unwrap().is_empty());
    }

    #[test]
    fn open_url_needs_a_tcp_port() {
        let mut config = Config::for_root(std::path::Path::new("."));
        config.address = vec![BindAddr::from(std::net::Ipv4Addr::LOCALHOST)];
        assert_eq!(
            open_url(&config, Some(8080), "docs/"),
            Some("http://127.0.0.1:8080/docs/".to_string())
        );
        assert_eq!(
            open_url(&config, Some(8080), "/docs/"),
            Some("http://127.0.0.1:8080/docs/".to_string())
        );
        // Only sockets are bound: there is nothing a browser could open.
        config.address = vec![BindAddr::Unix("/run/serv.sock".into())];
        assert_eq!(open_url(&config, None, "/"), None);
    }
}
