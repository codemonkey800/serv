//! Choosing HTTP/1 or HTTP/2 from the first bytes of a connection.
//!
//! The HTTP/2 client connection preface (RFC 9113 section 3.4) is 24 fixed bytes at the very
//! start of the connection. serv reads at most those 24 bytes, decides, and replays them to the
//! protocol's connection so Hyper still sees the whole stream.

use std::io;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio_util::sync::CancellationToken;

/// The bytes every HTTP/2 client sends first.
pub(super) const PREFACE: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Protocol {
    Http1,
    Http2,
}

/// The protocol of a connection and the bytes read to find out, which still belong to the stream.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Sniffed {
    pub protocol: Protocol,
    pub prefix: Vec<u8>,
}

/// Reads until the bytes so far either differ from the HTTP/2 preface (HTTP/1) or are all of
/// it (HTTP/2). Never reads past the 24 bytes. EOF counts as HTTP/1, so Hyper sees it.
///
/// While `draining` is cancelled and nothing has been read yet, returns `None`: the connection
/// has no request and is closed. Once bytes have arrived, it keeps reading.
pub(super) async fn sniff<I>(
    io: &mut I,
    draining: &CancellationToken,
) -> io::Result<Option<Sniffed>>
where
    I: AsyncRead + Unpin,
{
    let mut buf = [0u8; PREFACE.len()];
    let mut len = 0;
    loop {
        let n = if len == 0 {
            tokio::select! {
                biased;
                () = draining.cancelled() => return Ok(None),
                n = io.read(&mut buf) => n?,
            }
        } else {
            io.read(&mut buf[len..]).await?
        };
        len += n;
        let protocol = if n == 0 || buf[..len] != PREFACE[..len] {
            Protocol::Http1
        } else if len == PREFACE.len() {
            Protocol::Http2
        } else {
            continue;
        };
        return Ok(Some(Sniffed {
            protocol,
            prefix: buf[..len].to_vec(),
        }));
    }
}

/// Serves `prefix` first, then reads from `inner`. Writes go straight to `inner`.
pub(super) struct Replay<I> {
    prefix: Vec<u8>,
    pos: usize,
    inner: I,
}

impl<I> Replay<I> {
    pub(super) fn new(prefix: Vec<u8>, inner: I) -> Self {
        Self {
            prefix,
            pos: 0,
            inner,
        }
    }
}

impl<I: AsyncRead + Unpin> AsyncRead for Replay<I> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if this.pos < this.prefix.len() {
            let n = (this.prefix.len() - this.pos).min(buf.remaining());
            buf.put_slice(&this.prefix[this.pos..this.pos + n]);
            this.pos += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl<I: AsyncWrite + Unpin> AsyncWrite for Replay<I> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, duplex};

    async fn sniff_writes(writes: &[&[u8]]) -> (Sniffed, tokio::io::DuplexStream) {
        let (mut client, mut server) = duplex(1024);
        let writer = async {
            for write in writes {
                client.write_all(write).await.unwrap();
                client.flush().await.unwrap();
                tokio::task::yield_now().await;
            }
            client
        };
        let (client, sniffed) = tokio::join!(writer, async {
            sniff(&mut server, &CancellationToken::new())
                .await
                .unwrap()
                .expect("not draining")
        });
        let _ = client;
        (sniffed, server)
    }

    #[tokio::test]
    async fn preface_in_one_write_is_http2_and_leaves_later_bytes() {
        let mut bytes = PREFACE.to_vec();
        bytes.extend_from_slice(b"later");
        let (sniffed, mut server) = sniff_writes(&[&bytes]).await;
        assert_eq!(sniffed.protocol, Protocol::Http2);
        assert_eq!(sniffed.prefix, PREFACE);
        let mut rest = [0u8; 5];
        server.read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"later");
    }

    #[tokio::test]
    async fn preface_split_over_three_writes_is_http2() {
        let (sniffed, _server) =
            sniff_writes(&[&PREFACE[..10], &PREFACE[10..11], &PREFACE[11..]]).await;
        assert_eq!(sniffed.protocol, Protocol::Http2);
        assert_eq!(sniffed.prefix, PREFACE);
    }

    #[tokio::test]
    async fn post_is_http1_with_a_short_prefix() {
        let (sniffed, _server) = sniff_writes(&[b"POST /upload HTTP/1.1\r\nHost: x\r\n\r\n"]).await;
        assert_eq!(sniffed.protocol, Protocol::Http1);
        assert!(!sniffed.prefix.is_empty() && sniffed.prefix.len() <= PREFACE.len());
        assert!(sniffed.prefix.starts_with(b"POST"));
    }

    #[tokio::test]
    async fn a_method_split_across_writes_is_http1() {
        let (sniffed, _server) = sniff_writes(&[b"P", b"OST / HTTP/1.1\r\n\r\n"]).await;
        assert_eq!(sniffed.protocol, Protocol::Http1);
        assert!(sniffed.prefix.starts_with(b"POST"));
    }

    #[tokio::test]
    async fn a_look_alike_request_is_http1() {
        let (sniffed, _server) = sniff_writes(&[b"PRI * HTTP/1.1\r\n\r\nSM\r\n\r\n"]).await;
        assert_eq!(sniffed.protocol, Protocol::Http1);
        assert!(sniffed.prefix.len() <= PREFACE.len());
        assert!(sniffed.prefix.starts_with(b"PRI * HTTP/"));
    }

    #[tokio::test]
    async fn eof_after_a_partial_preface_is_http1_with_what_was_read() {
        let (mut client, mut server) = duplex(64);
        client.write_all(&PREFACE[..10]).await.unwrap();
        drop(client);
        let sniffed = sniff(&mut server, &CancellationToken::new())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(sniffed.protocol, Protocol::Http1);
        assert_eq!(sniffed.prefix, &PREFACE[..10]);
    }

    #[tokio::test]
    async fn draining_closes_a_connection_that_has_sent_nothing() {
        let (_client, mut server) = duplex(64);
        let draining = CancellationToken::new();
        draining.cancel();
        assert_eq!(sniff(&mut server, &draining).await.unwrap(), None);
    }

    #[tokio::test]
    async fn draining_keeps_sniffing_once_bytes_have_arrived() {
        let (mut client, mut server) = duplex(64);
        let draining = CancellationToken::new();
        client.write_all(&PREFACE[..4]).await.unwrap();
        let sniffer = tokio::spawn(async move {
            let sniffed = sniff(&mut server, &draining).await;
            (sniffed, draining)
        });
        tokio::task::yield_now().await;
        client.write_all(&PREFACE[4..]).await.unwrap();
        let (sniffed, _) = sniffer.await.unwrap();
        assert_eq!(sniffed.unwrap().unwrap().protocol, Protocol::Http2);
    }

    #[tokio::test]
    async fn replay_returns_the_prefix_through_a_small_buffer_then_the_inner_bytes() {
        let (mut client, server) = duplex(64);
        client.write_all(b"tail").await.unwrap();
        let mut replay = Replay::new(b"0123456789".to_vec(), server);
        let mut got = Vec::new();
        for _ in 0..2 {
            let mut chunk = [0u8; 5];
            let n = replay.read(&mut chunk).await.unwrap();
            assert_eq!(n, 5);
            got.extend_from_slice(&chunk[..n]);
        }
        assert_eq!(got, b"0123456789");
        let mut tail = [0u8; 4];
        replay.read_exact(&mut tail).await.unwrap();
        assert_eq!(&tail, b"tail");
        replay.write_all(b"out").await.unwrap();
        let mut out = [0u8; 3];
        client.read_exact(&mut out).await.unwrap();
        assert_eq!(&out, b"out");
    }
}
