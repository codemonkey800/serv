mod common;

use std::{io::ErrorKind, time::Duration};

use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

async fn assert_disconnected(mut stream: impl AsyncRead + Unpin) {
    let mut response = Vec::new();
    match timeout(Duration::from_secs(3), stream.read_to_end(&mut response))
        .await
        .expect("server left the connection open")
    {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::ConnectionReset => {}
        Err(e) => panic!("reading connection: {e}"),
    }
}

#[tokio::test]
async fn incomplete_request_line_times_out() {
    let server = common::spawn(limits).await;
    let mut stream = connect(&server).await;
    stream.write_all(b"GET / HTTP/1").await.unwrap();
    assert_disconnected(stream).await;
}

const LIMIT: Duration = Duration::from_secs(1);
const GET: &[u8] = b"GET /__serv/health HTTP/1.1\r\nHost: localhost\r\n\r\n";

fn limits(config: &mut serv::config::Config) {
    config.conn_limits.header_timeout = LIMIT;
    config.conn_limits.idle_timeout = LIMIT;
}

async fn connect(server: &common::TestServer) -> TcpStream {
    TcpStream::connect(server.url.split_once("://").unwrap().1)
        .await
        .unwrap()
}

/// Read exactly one response, leaving the connection available for reuse.
async fn health_response(stream: &mut (impl AsyncRead + Unpin)) {
    health_responses(stream, 1).await;
}

/// Read exactly `count` responses, leaving the connection available for reuse.
async fn health_responses(stream: &mut (impl AsyncRead + Unpin), count: usize) {
    use tokio::io::AsyncBufReadExt;
    let mut reader = tokio::io::BufReader::new(stream);
    for _ in 0..count {
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            headers.push_str(&line);
        }
        assert!(headers.starts_with("HTTP/1.1 200"), "{headers}");
        let length = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap()
            .parse()
            .unwrap();
        reader.read_exact(&mut vec![0; length]).await.unwrap();
    }
}

#[tokio::test]
async fn idle_keep_alive_times_out() {
    let server = common::spawn(limits).await;
    let mut stream = connect(&server).await;
    stream.write_all(GET).await.unwrap();
    health_response(&mut stream).await;
    assert_disconnected(stream).await;
}

#[tokio::test]
async fn connection_waits_for_a_slot() {
    let server = common::spawn(|config| {
        config.conn_limits.max_connections = 2;
        config.conn_limits.idle_timeout = Duration::from_secs(10);
    })
    .await;
    let mut first = connect(&server).await;
    first.write_all(GET).await.unwrap();
    health_response(&mut first).await;
    let mut second = connect(&server).await;
    second.write_all(GET).await.unwrap();
    health_response(&mut second).await;
    let mut third = connect(&server).await;
    third.write_all(GET).await.unwrap();
    let mut byte = [0];
    assert!(
        timeout(Duration::from_millis(200), third.read(&mut byte))
            .await
            .is_err()
    );
    drop(first);
    timeout(Duration::from_secs(3), health_response(&mut third))
        .await
        .expect("connection should get the open slot");
}

#[tokio::test]
async fn tls_handshake_times_out() {
    let dir = tempfile::tempdir().unwrap();
    let cert = dir.path().join("cert.pem");
    let key = dir.path().join("key.pem");
    let ck = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    std::fs::write(&cert, ck.cert.pem()).unwrap();
    std::fs::write(&key, ck.signing_key.serialize_pem()).unwrap();
    let server = common::spawn(|config| {
        limits(config);
        config.tls = true;
        config.cert = cert;
        config.key = key;
    })
    .await;
    assert_disconnected(connect(&server).await).await;
}

#[cfg(unix)]
#[tokio::test]
async fn unix_socket_incomplete_request_line_times_out() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let socket = serv::bind::UnixSocket::bind(&path).unwrap();
    let mut config = serv::config::Config::for_root(dir.path());
    config.cache_dir = dir.path().join("cache");
    config.address = vec![serv::bind::BindAddr::Unix(path.clone())];
    limits(&mut config);
    tokio::spawn(async move { serv::serve_all(vec![socket], config).await.unwrap() });
    let mut stream = tokio::net::UnixStream::connect(path).await.unwrap();
    stream.write_all(b"GET / HTTP/1").await.unwrap();
    assert_disconnected(stream).await;
}

fn slow_chunks() -> impl futures_util::Stream<Item = Result<&'static str, std::convert::Infallible>>
{
    futures_util::stream::unfold(0, |chunk| async move {
        if chunk == 6 {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
        Some((Ok("chunk\n"), chunk + 1))
    })
}

#[tokio::test]
async fn slow_upload_and_response_complete() {
    use axum::{Router, body::Body, routing::post};
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = upstream.local_addr().unwrap();
    let app = Router::new().route(
        "/slow",
        post(|body: String| async move {
            assert_eq!(body, "chunk\n".repeat(6));
            Body::from_stream(slow_chunks())
        }),
    );
    tokio::spawn(async move { axum::serve(upstream, app).await.unwrap() });
    let server = common::spawn(|config| {
        limits(config);
        config.proxy = Some(format!("http://{addr}"));
    })
    .await;
    let response = timeout(Duration::from_secs(8), async {
        server
            .client
            .post(server.at("/slow"))
            .body(reqwest::Body::wrap_stream(slow_chunks()))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(response, "chunk\n".repeat(6));
}

#[tokio::test]
async fn keep_alive_header_timeout_starts_when_headers_arrive() {
    let server = common::spawn(|config| {
        config.conn_limits.header_timeout = LIMIT;
        config.conn_limits.idle_timeout = Duration::from_secs(8);
    })
    .await;
    let mut stream = connect(&server).await;
    stream.write_all(GET).await.unwrap();
    health_response(&mut stream).await;
    tokio::time::sleep(LIMIT + Duration::from_millis(100)).await;
    stream.write_all(GET).await.unwrap();
    health_response(&mut stream).await;
    stream.write_all(b"GET / HTTP/1").await.unwrap();
    assert_disconnected(stream).await;
}

#[tokio::test]
async fn idle_http2_connection_times_out() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use hyper_util::rt::{TokioExecutor, TokioIo};

    let server = common::spawn(limits).await;
    let io = TokioIo::new(connect(&server).await);
    let (mut client, conn) = hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
        .await
        .unwrap();
    let connection = tokio::spawn(conn);
    let request = Request::get(server.at("/__serv/health"))
        .body(Body::empty())
        .unwrap();
    let response = client.send_request(request).await.unwrap();
    assert_eq!(response.status(), 200);
    response.into_body().collect().await.unwrap();
    let _ = timeout(Duration::from_secs(3), connection)
        .await
        .expect("HTTP/2 connection should close while idle")
        .expect("HTTP/2 client task should exit");
}

/// A server where only the header timeout is short, so it can be told from the idle timeout.
async fn header_only_limit() -> common::TestServer {
    common::spawn(|config| {
        config.conn_limits.header_timeout = LIMIT;
        config.conn_limits.idle_timeout = Duration::from_secs(8);
    })
    .await
}

fn get_with_body(framing: &str, body: &str) -> Vec<u8> {
    format!("GET /__serv/health HTTP/1.1\r\nHost: localhost\r\n{framing}\r\n\r\n{body}")
        .into_bytes()
}

const PARTIAL: &[u8] = b"GET / HTTP/1";
const CHUNKED_BODY: &str = "5\r\nhello\r\n0\r\n\r\n";

#[tokio::test]
async fn pipelined_partial_headers_time_out() {
    let server = header_only_limit().await;
    let mut stream = connect(&server).await;
    stream.write_all(&[GET, PARTIAL].concat()).await.unwrap();
    health_response(&mut stream).await;
    assert_disconnected(stream).await;
}

#[tokio::test]
async fn pipelined_partial_headers_after_a_length_body_time_out() {
    let server = header_only_limit().await;
    let mut stream = connect(&server).await;
    let request = [&get_with_body("Content-Length: 5", "hello")[..], PARTIAL].concat();
    stream.write_all(&request).await.unwrap();
    health_response(&mut stream).await;
    assert_disconnected(stream).await;
}

#[tokio::test]
async fn pipelined_partial_headers_after_a_chunked_body_time_out() {
    let server = header_only_limit().await;
    let mut stream = connect(&server).await;
    let request = [
        &get_with_body("Transfer-Encoding: chunked", CHUNKED_BODY)[..],
        PARTIAL,
    ]
    .concat();
    stream.write_all(&request).await.unwrap();
    health_response(&mut stream).await;
    assert_disconnected(stream).await;
}

#[tokio::test]
async fn third_pipelined_request_gets_the_deadline() {
    let server = header_only_limit().await;
    let mut stream = connect(&server).await;
    stream
        .write_all(&[GET, GET, PARTIAL].concat())
        .await
        .unwrap();
    health_responses(&mut stream, 2).await;
    assert_disconnected(stream).await;
}

#[tokio::test]
async fn idle_keep_alive_after_a_body_outlives_the_header_timeout() {
    let server = header_only_limit().await;
    let mut stream = connect(&server).await;
    for request in [
        get_with_body("Content-Length: 5", "hello"),
        get_with_body("Transfer-Encoding: chunked", CHUNKED_BODY),
    ] {
        stream.write_all(&request).await.unwrap();
        health_response(&mut stream).await;
        tokio::time::sleep(LIMIT + Duration::from_millis(100)).await;
        stream.write_all(GET).await.unwrap();
        health_response(&mut stream).await;
    }
}

#[tokio::test]
async fn silent_connection_times_out() {
    let server = common::spawn(limits).await;
    let stream = connect(&server).await;
    assert_disconnected(stream).await;
}

#[tokio::test]
async fn partial_http2_preface_times_out() {
    let server = common::spawn(limits).await;
    let mut stream = connect(&server).await;
    stream
        .write_all(&b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"[..10])
        .await
        .unwrap();
    assert_disconnected(stream).await;
}
