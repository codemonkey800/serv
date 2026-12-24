//! Binding and serving, plain and TLS.

use std::io;
use std::net::SocketAddr;

use anyhow::{Context, Result};
use axum::Router;
use axum_server::Handle;
use axum_server::tls_rustls::RustlsConfig;
use tokio::net::TcpListener;

use crate::config::{AUTO_PORT_END, AUTO_PORT_START, Config};

/// Binds per `-p`: an explicit port (including 0) fails if busy; no port walks
/// 8080..=8100 for the first free one.
pub async fn bind(config: &Config) -> io::Result<TcpListener> {
    match config.port {
        Some(port) => TcpListener::bind(SocketAddr::new(config.address, port)).await,
        None => bind_first_free(config, AUTO_PORT_START, AUTO_PORT_END).await,
    }
}

/// Binds the first free port in `start..=end` on the configured address.
pub async fn bind_first_free(config: &Config, start: u16, end: u16) -> io::Result<TcpListener> {
    for port in start..=end {
        match TcpListener::bind(SocketAddr::new(config.address, port)).await {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AddrInUse,
        format!("no free port in {start}..={end}"),
    ))
}

/// Serves plain HTTP until `shutdown` resolves, then drains connections.
pub async fn serve_plain(
    listener: TcpListener,
    app: Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await?;
    Ok(())
}

/// Serves HTTPS with the `-C`/`-K` PEM files until `shutdown` resolves, then drains
/// connections like [`serve_plain`].
pub async fn serve_tls(
    listener: TcpListener,
    app: Router,
    config: &Config,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let tls = RustlsConfig::from_pem_file(&config.cert, &config.key)
        .await
        .with_context(|| {
            format!(
                "cannot load TLS cert {} and key {}",
                config.cert.display(),
                config.key.display()
            )
        })?;
    let handle = Handle::new();
    let on_shutdown = handle.clone();
    tokio::spawn(async move {
        shutdown.await;
        on_shutdown.graceful_shutdown(None);
    });
    axum_server::from_tcp_rustls(listener.into_std()?, tls)?
        .handle(handle)
        .serve(app.into_make_service_with_connect_info::<SocketAddr>())
        .await?;
    Ok(())
}
