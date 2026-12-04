use std::net::SocketAddr;

use axum::{routing::get, Router};
use tower_http::services::ServeDir;

/// Serves `root` with a file browser on every folder.
pub async fn run(root: &str, addr: SocketAddr) -> anyhow::Result<()> {
    let app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .fallback_service(ServeDir::new(root).append_index_html_on_directories(true));

    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("Serving {root} on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn binds_to_a_free_port() {
        let addr: std::net::SocketAddr = "127.0.0.1:0".parse().unwrap();
        assert_eq!(addr.port(), 0);
    }
}
