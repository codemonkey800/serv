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

const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const H2_END_STREAM: u8 = 0x1;
const H2_END_HEADERS: u8 = 0x4;
const H2_HEADERS: u8 = 0x1;
const H2_CONTINUATION: u8 = 0x9;

fn h2_frame(kind: u8, flags: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = (payload.len() as u32).to_be_bytes()[1..].to_vec();
    out.push(kind);
    out.push(flags);
    out.extend_from_slice(&stream.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// The preface and an empty SETTINGS frame.
fn h2_start() -> Vec<u8> {
    [PREFACE, &h2_frame(0x4, 0, 0, &[])].concat()
}

/// HPACK for `GET <path>` to `localhost` over http: static-table `:method GET` and `:scheme
/// http`, then literal `:path` and `:authority`.
fn h2_request_block(path: &str) -> Vec<u8> {
    let mut block = vec![0x82, 0x86, 0x04, path.len() as u8];
    block.extend_from_slice(path.as_bytes());
    block.extend_from_slice(&[0x01, 9]);
    block.extend_from_slice(b"localhost");
    block
}

/// A complete `GET` request on `stream`.
fn h2_get(stream: u32, path: &str) -> Vec<u8> {
    h2_frame(
        H2_HEADERS,
        H2_END_STREAM | H2_END_HEADERS,
        stream,
        &h2_request_block(path),
    )
}

/// Consume server frames until a HEADERS frame for `stream` arrives.
async fn h2_read_response(stream: &mut (impl AsyncRead + Unpin), id: u32) {
    timeout(Duration::from_secs(5), async {
        loop {
            let mut head = [0u8; 9];
            stream.read_exact(&mut head).await.expect("server frame");
            let len = u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize;
            let frame_stream = u32::from_be_bytes([head[5], head[6], head[7], head[8]]);
            let mut payload = vec![0; len];
            stream.read_exact(&mut payload).await.unwrap();
            assert_ne!(head[3], 0x7, "server sent GOAWAY");
            if head[3] == H2_HEADERS && frame_stream == id {
                return;
            }
        }
    })
    .await
    .expect("response to the request");
}

#[tokio::test]
async fn http2_later_header_block_times_out() {
    let server = header_only_limit().await;
    let mut stream = connect(&server).await;
    stream.write_all(&h2_start()).await.unwrap();
    stream
        .write_all(&h2_get(1, "/__serv/health"))
        .await
        .unwrap();
    h2_read_response(&mut stream, 1).await;
    let block = h2_request_block("/__serv/health");
    stream
        .write_all(&h2_frame(H2_HEADERS, H2_END_STREAM, 3, &block))
        .await
        .unwrap();
    assert_disconnected(stream).await;
}

#[tokio::test]
async fn http2_header_block_times_out_while_a_stream_is_active() {
    use axum::{Router, routing::get};
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = upstream.local_addr().unwrap();
    let app = Router::new().route(
        "/slow",
        get(|| async {
            tokio::time::sleep(Duration::from_secs(6)).await;
            "done"
        }),
    );
    tokio::spawn(async move { axum::serve(upstream, app).await.unwrap() });
    let server = common::spawn(|config| {
        config.conn_limits.header_timeout = LIMIT;
        config.conn_limits.idle_timeout = Duration::from_secs(8);
        config.proxy = Some(format!("http://{addr}"));
    })
    .await;
    let mut stream = connect(&server).await;
    stream.write_all(&h2_start()).await.unwrap();
    stream.write_all(&h2_get(1, "/slow")).await.unwrap();
    // Let the first request reach its handler, then start a block that never finishes.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let block = h2_request_block("/slow");
    stream
        .write_all(&h2_frame(H2_HEADERS, H2_END_STREAM, 3, &block))
        .await
        .unwrap();
    assert_disconnected(stream).await;
}

#[tokio::test]
async fn http2_partial_frame_header_times_out() {
    let server = header_only_limit().await;
    let mut stream = connect(&server).await;
    stream.write_all(&h2_start()).await.unwrap();
    stream
        .write_all(&h2_get(1, "/__serv/health"))
        .await
        .unwrap();
    h2_read_response(&mut stream, 1).await;
    stream.write_all(&[0, 0, 4, 0]).await.unwrap();
    assert_disconnected(stream).await;
}

#[tokio::test]
async fn http2_split_header_block_is_served() {
    let server = header_only_limit().await;
    let mut stream = connect(&server).await;
    stream.write_all(&h2_start()).await.unwrap();
    let block = h2_request_block("/__serv/health");
    let (first, rest) = block.split_at(6);
    stream
        .write_all(&h2_frame(H2_HEADERS, H2_END_STREAM, 1, first))
        .await
        .unwrap();
    stream
        .write_all(&h2_frame(H2_CONTINUATION, H2_END_HEADERS, 1, rest))
        .await
        .unwrap();
    h2_read_response(&mut stream, 1).await;
    tokio::time::sleep(LIMIT + Duration::from_millis(100)).await;
    stream
        .write_all(&h2_get(3, "/__serv/health"))
        .await
        .unwrap();
    h2_read_response(&mut stream, 3).await;
}

#[tokio::test]
async fn http2_header_block_across_the_idle_deadline_is_served() {
    let server = common::spawn(|config| {
        config.conn_limits.header_timeout = Duration::from_secs(5);
        config.conn_limits.idle_timeout = Duration::from_secs(2);
    })
    .await;
    let mut stream = connect(&server).await;
    stream.write_all(&h2_start()).await.unwrap();
    stream
        .write_all(&h2_get(1, "/__serv/health"))
        .await
        .unwrap();
    h2_read_response(&mut stream, 1).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let block = h2_request_block("/__serv/health");
    let (first, rest) = block.split_at(6);
    stream
        .write_all(&h2_frame(H2_HEADERS, H2_END_STREAM, 3, first))
        .await
        .unwrap();
    // The idle deadline passes here, but a header read is in progress.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    stream
        .write_all(&h2_frame(H2_CONTINUATION, H2_END_HEADERS, 3, rest))
        .await
        .unwrap();
    h2_read_response(&mut stream, 3).await;
}

#[tokio::test]
async fn http2_requests_with_bodies_outlive_the_header_timeout() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use hyper_util::rt::{TokioExecutor, TokioIo};

    let server = header_only_limit().await;
    let io = TokioIo::new(connect(&server).await);
    let (mut client, conn) = hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
        .await
        .unwrap();
    tokio::spawn(conn);
    for body in [Vec::new(), vec![b'x'; 64 * 1024], Vec::new()] {
        let request = Request::get(server.at("/__serv/health"))
            .body(Body::from(body))
            .unwrap();
        let response = client.send_request(request).await.unwrap();
        assert_eq!(response.status(), 200);
        response.into_body().collect().await.unwrap();
        tokio::time::sleep(LIMIT + Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn http2_stalled_header_block_times_out_after_the_idle_deadline() {
    let server = common::spawn(|config| {
        config.conn_limits.header_timeout = Duration::from_secs(2);
        config.conn_limits.idle_timeout = Duration::from_secs(2);
    })
    .await;
    let mut stream = connect(&server).await;
    stream.write_all(&h2_start()).await.unwrap();
    stream
        .write_all(&h2_get(1, "/__serv/health"))
        .await
        .unwrap();
    h2_read_response(&mut stream, 1).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    // The block opens before the idle deadline and never finishes. The idle deadline passes
    // while it is open, and the block's own deadline must still close the connection.
    let block = h2_request_block("/__serv/health");
    stream
        .write_all(&h2_frame(H2_HEADERS, H2_END_STREAM, 3, &block))
        .await
        .unwrap();
    assert_disconnected(stream).await;
}
