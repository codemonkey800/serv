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
pub mod fallback;
pub mod files;
pub mod hash_password;
pub mod kind;
pub mod layers;
pub mod livereload;
pub mod media;
pub mod prefix;
pub mod safe_path;
pub mod search;
pub mod server;
pub mod state;
pub mod thumbs;
pub mod ui;
pub mod write;

use anyhow::{Context, Result};
use axum::Router;
use tokio::net::TcpListener;

use crate::bind::BindAddr;
use crate::config::Config;
use crate::state::AppState;

/// Builds the full app: route table, state and middleware.
pub fn app(state: AppState) -> Router {
    let router = api::routes(&state.config).with_state(state.clone());
    layers::apply(router, &state)
}

/// Validates, binds, prints the banner, opens the browser for `-o`, and serves until Ctrl-C.
pub async fn run(mut config: Config) -> Result<()> {
    config.validate()?;
    let listeners = server::bind(&config).await?;
    // Show and open what was bound: the default `::` may have been skipped.
    config.address = bound_addrs(&listeners)?;
    let port = listeners
        .first()
        .context("no listener was bound")?
        .local_addr()?
        .port();
    let root = std::fs::canonicalize(&config.root)?;
    banner::print(&config, &root, port);
    if let Some(path) = &config.open {
        let path = if path.starts_with('/') {
            path.clone()
        } else {
            format!("/{path}")
        };
        let url = config
            .path_prefix
            .url(&banner::primary_url(&config, port), &path);
        if let Err(e) = open::that_detached(&url) {
            tracing::warn!("could not open the browser at {url}: {e}");
        }
    }
    serve_all(listeners, config).await
}

/// The addresses the listeners are actually bound to, in order. Replaces
/// `config.address` so the banner, `-o` and `info.lanUrls` list what is served.
fn bound_addrs(listeners: &[TcpListener]) -> std::io::Result<Vec<BindAddr>> {
    listeners
        .iter()
        .map(|l| l.local_addr().map(|a| a.ip().into()))
        .collect()
}

/// Serves on a pre-bound listener until Ctrl-C, then shuts down gracefully.
pub async fn serve(listener: TcpListener, config: Config) -> Result<()> {
    serve_all(vec![listener], config).await
}

/// Serves on several pre-bound listeners with one app until Ctrl-C, then shuts
/// down gracefully. `AppState.local_addr` is the first listener's address.
pub async fn serve_all(listeners: Vec<TcpListener>, mut config: Config) -> Result<()> {
    config.validate()?;
    let first = listeners.first().context("no listener to serve on")?;
    let local_addr = first.local_addr()?;
    config.address = bound_addrs(&listeners)?;
    let tls = if config.tls {
        Some(server::load_tls(&config).await?)
    } else {
        None
    };
    let state = AppState::new(config, local_addr)?;
    let app = app(state);
    let servers = listeners.into_iter().map(|listener| {
        let app = app.clone();
        let tls = tls.clone();
        async move {
            if let Some(tls) = tls {
                server::serve_tls_with(listener, app, tls, shutdown_signal()).await
            } else {
                server::serve_plain(listener, app, shutdown_signal()).await
            }
        }
    });
    futures_util::future::try_join_all(servers).await?;
    Ok(())
}

async fn shutdown_signal() {
    if tokio::signal::ctrl_c().await.is_err() {
        // No signal handler available: run until the process is killed.
        std::future::pending::<()>().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bound_addrs_lists_what_the_listeners_are_bound_to() {
        let v4 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addrs = bound_addrs(&[v4]).unwrap();
        assert_eq!(addrs, vec![BindAddr::from(std::net::Ipv4Addr::LOCALHOST)]);
        assert!(bound_addrs(&[]).unwrap().is_empty());
    }
}
