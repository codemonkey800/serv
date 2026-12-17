//! A deadline for every HTTP/2 header block.
//!
//! Neither Hyper nor h2 exposes a header-read timeout, and h2 hands nothing upward until a header
//! block (a HEADERS frame plus CONTINUATION frames up to `END_HEADERS`) is complete. So serv
//! watches the inbound bytes itself: [`FrameScan`] follows HTTP/2 framing (only the 9-byte frame
//! headers, no HPACK, never changing the data), [`HeaderClock`] turns that into a deadline, and
//! [`HeaderBlockIo`] publishes the deadline for the connection watchdog.

use std::io;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::watch;
use tokio::time::Instant;

const FRAME_HEADER_LEN: usize = 9;
const HEADERS: u8 = 0x1;
const CONTINUATION: u8 = 0x9;
const END_HEADERS: u8 = 0x4;

/// Follows the frame boundaries of an inbound HTTP/2 stream, starting at the first frame (after
/// the client preface).
#[derive(Debug, Default)]
pub(super) struct FrameScan {
    header: [u8; FRAME_HEADER_LEN],
    /// Bytes of the current frame header received so far.
    filled: usize,
    /// Payload bytes of the current frame not yet consumed.
    payload_left: usize,
    /// A HEADERS frame has opened a block that `END_HEADERS` has not closed.
    in_block: bool,
    /// The frame being consumed closes the open block when its payload ends.
    ends_block: bool,
}

impl FrameScan {
    /// A header block is open or a frame header is partly received.
    pub(super) fn pending(&self) -> bool {
        self.in_block || self.filled > 0
    }

    /// Consumes `bytes`. Returns whether a header read started inside them: a frame header
    /// began while nothing was pending.
    pub(super) fn feed(&mut self, mut bytes: &[u8]) -> bool {
        let mut started = false;
        while !bytes.is_empty() {
            if self.payload_left > 0 {
                let n = self.payload_left.min(bytes.len());
                self.payload_left -= n;
                bytes = &bytes[n..];
                if self.payload_left == 0 {
                    self.finish_frame();
                }
                continue;
            }
            if self.filled == 0 && !self.in_block {
                started = true;
            }
            let n = (FRAME_HEADER_LEN - self.filled).min(bytes.len());
            self.header[self.filled..self.filled + n].copy_from_slice(&bytes[..n]);
            self.filled += n;
            bytes = &bytes[n..];
            if self.filled == FRAME_HEADER_LEN {
                self.filled = 0;
                self.start_payload();
            }
        }
        started
    }

    fn start_payload(&mut self) {
        let [a, b, c, kind, flags, ..] = self.header;
        if kind == HEADERS {
            self.in_block = true;
        }
        self.ends_block =
            self.in_block && (kind == HEADERS || kind == CONTINUATION) && flags & END_HEADERS != 0;
        self.payload_left = u32::from_be_bytes([0, a, b, c]) as usize;
        if self.payload_left == 0 {
            self.finish_frame();
        }
    }

    fn finish_frame(&mut self) {
        if self.ends_block {
            self.in_block = false;
            self.ends_block = false;
        }
    }
}

/// Turns a [`FrameScan`] into a deadline: `timeout` after a header read starts, unmoved while
/// it continues (CONTINUATION frames do not extend it), cleared when nothing is pending.
#[derive(Debug)]
pub(super) struct HeaderClock {
    scan: FrameScan,
    timeout: Duration,
    deadline: Option<Instant>,
}

impl HeaderClock {
    pub(super) fn new(timeout: Duration) -> Self {
        Self {
            scan: FrameScan::default(),
            timeout,
            deadline: None,
        }
    }

    /// Accounts for `bytes` read at `now` and returns the current deadline, if any.
    pub(super) fn on_read(&mut self, bytes: &[u8], now: Instant) -> Option<Instant> {
        let started = self.scan.feed(bytes);
        self.deadline = if !self.scan.pending() {
            None
        } else if started {
            Some(now + self.timeout)
        } else {
            self.deadline
        };
        self.deadline
    }
}

/// Passes bytes through and publishes the current header-block deadline whenever it changes.
pub(super) struct HeaderBlockIo<I> {
    inner: I,
    clock: HeaderClock,
    deadline: watch::Sender<Option<Instant>>,
}

impl<I> HeaderBlockIo<I> {
    pub(super) fn new(
        inner: I,
        timeout: Duration,
        deadline: watch::Sender<Option<Instant>>,
    ) -> Self {
        Self {
            inner,
            clock: HeaderClock::new(timeout),
            deadline,
        }
    }
}

impl<I: AsyncRead + Unpin> AsyncRead for HeaderBlockIo<I> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let before = buf.filled().len();
        let result = Pin::new(&mut this.inner).poll_read(cx, buf);
        if matches!(result, Poll::Ready(Ok(()))) && buf.filled().len() > before {
            let next = this.clock.on_read(&buf.filled()[before..], Instant::now());
            this.deadline.send_if_modified(|current| {
                let changed = *current != next;
                *current = next;
                changed
            });
        }
        result
    }
}

impl<I: AsyncWrite + Unpin> AsyncWrite for HeaderBlockIo<I> {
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

    fn frame(kind: u8, flags: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
        let len = payload.len() as u32;
        let mut out = len.to_be_bytes()[1..].to_vec();
        out.push(kind);
        out.push(flags);
        out.extend_from_slice(&stream.to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    /// A stream covering every frame kind the scanner distinguishes, with the offsets where
    /// each frame ends.
    fn sequence() -> Vec<u8> {
        // DATA whose payload looks like a HEADERS frame header, which must not open a block.
        let fake = frame(HEADERS, 0, 1, &[]);
        let frames = [
            frame(0x4, 0, 0, &[0; 6]),                  // SETTINGS
            frame(HEADERS, END_HEADERS, 1, &[1, 2, 3]), // HEADERS, END_HEADERS
            frame(0x0, 0, 1, &fake),                    // DATA
            frame(0x6, 0, 0, &[0; 8]),                  // PING
            frame(HEADERS, 0, 3, &[9; 4]),              // HEADERS, no END_HEADERS
            frame(CONTINUATION, 0, 3, &[8; 2]),
            frame(CONTINUATION, END_HEADERS, 3, &[7]),
            frame(0x4, 0x1, 0, &[]),             // zero-length SETTINGS ack
            frame(HEADERS, END_HEADERS, 5, &[]), // zero-length block
        ];
        frames.concat()
    }

    fn pending_after_each_prefix(bytes: &[u8], split: usize) -> Vec<bool> {
        let mut scan = FrameScan::default();
        let mut out = Vec::new();
        let mut pos = 0;
        while pos < bytes.len() {
            let end = (pos + split).min(bytes.len());
            scan.feed(&bytes[pos..end]);
            out.push(scan.pending());
            pos = end;
        }
        out
    }

    #[test]
    fn pending_matches_however_the_bytes_are_split() {
        let bytes = sequence();
        let byte_by_byte = pending_after_each_prefix(&bytes, 1);
        // Whole, and every possible two-way split.
        let mut whole = FrameScan::default();
        whole.feed(&bytes);
        assert_eq!(whole.pending(), *byte_by_byte.last().unwrap());
        assert!(!whole.pending());
        for at in 0..=bytes.len() {
            let mut scan = FrameScan::default();
            scan.feed(&bytes[..at]);
            assert_eq!(
                scan.pending(),
                if at == 0 { false } else { byte_by_byte[at - 1] },
                "after {at} bytes"
            );
            scan.feed(&bytes[at..]);
            assert!(!scan.pending(), "split at {at}");
        }
    }

    #[test]
    fn pending_follows_the_frames() {
        let mut scan = FrameScan::default();
        let feed = |scan: &mut FrameScan, bytes: Vec<u8>| scan.feed(&bytes);
        assert!(feed(&mut scan, frame(0x4, 0, 0, &[0; 6])));
        assert!(!scan.pending(), "SETTINGS is not a header block");
        assert!(feed(
            &mut scan,
            frame(0x0, 0, 1, &frame(HEADERS, 0, 1, &[]))
        ));
        assert!(!scan.pending(), "DATA payload is not scanned");
        assert!(feed(&mut scan, frame(HEADERS, 0, 3, &[0; 4])));
        assert!(scan.pending(), "block without END_HEADERS stays open");
        assert!(!feed(&mut scan, frame(0x6, 0, 0, &[0; 8])));
        assert!(scan.pending(), "a frame inside a block leaves it open");
        assert!(!feed(&mut scan, frame(CONTINUATION, 0, 3, &[0; 2])));
        assert!(scan.pending());
        assert!(!feed(&mut scan, frame(CONTINUATION, END_HEADERS, 3, &[0])));
        assert!(!scan.pending());
    }

    #[test]
    fn a_started_frame_header_is_pending() {
        let mut scan = FrameScan::default();
        assert!(scan.feed(&[0, 0]));
        assert!(scan.pending());
        assert!(!scan.feed(&[0, 0x4, 0, 0, 0, 0, 0]));
        assert!(!scan.pending(), "a 9-byte SETTINGS header with no payload");
    }

    #[tokio::test(start_paused = true)]
    async fn deadline_covers_the_whole_block() {
        let timeout = Duration::from_secs(30);
        let mut clock = HeaderClock::new(timeout);
        let start = Instant::now();
        let first = clock.on_read(&frame(HEADERS, 0, 3, &[0; 4]), start);
        assert_eq!(first, Some(start + timeout));

        tokio::time::advance(Duration::from_secs(10)).await;
        let next = clock.on_read(&frame(CONTINUATION, 0, 3, &[0; 2]), Instant::now());
        assert_eq!(next, first, "CONTINUATION does not move the deadline");

        tokio::time::advance(Duration::from_secs(10)).await;
        let done = clock.on_read(&frame(CONTINUATION, END_HEADERS, 3, &[0]), Instant::now());
        assert_eq!(done, None, "END_HEADERS clears it");
    }

    #[tokio::test(start_paused = true)]
    async fn next_block_in_the_same_read_restarts_the_clock() {
        let timeout = Duration::from_secs(30);
        let mut clock = HeaderClock::new(timeout);
        let start = Instant::now();
        assert!(
            clock
                .on_read(&frame(HEADERS, 0, 3, &[0; 4]), start)
                .is_some()
        );
        tokio::time::advance(Duration::from_secs(20)).await;
        let now = Instant::now();
        let mut bytes = frame(CONTINUATION, END_HEADERS, 3, &[0]);
        bytes.extend(frame(HEADERS, 0, 5, &[0; 4]));
        assert_eq!(clock.on_read(&bytes, now), Some(now + timeout));
    }

    #[tokio::test(start_paused = true)]
    async fn io_publishes_changes_only() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut client, server) = tokio::io::duplex(1024);
        let (tx, mut rx) = watch::channel(None);
        let mut io = HeaderBlockIo::new(server, Duration::from_secs(30), tx);
        let mut buf = [0u8; 64];

        client
            .write_all(&frame(HEADERS, 0, 1, &[0; 4]))
            .await
            .unwrap();
        let n = io.read(&mut buf).await.unwrap();
        assert!(n > 0);
        assert!(rx.has_changed().unwrap());
        assert!(rx.borrow_and_update().is_some());

        client
            .write_all(&frame(CONTINUATION, 0, 1, &[0; 2]))
            .await
            .unwrap();
        assert!(io.read(&mut buf).await.unwrap() > 0);
        assert!(!rx.has_changed().unwrap(), "unchanged deadline is not sent");

        client
            .write_all(&frame(CONTINUATION, END_HEADERS, 1, &[0]))
            .await
            .unwrap();
        assert!(io.read(&mut buf).await.unwrap() > 0);
        assert!(rx.has_changed().unwrap());
        assert!(rx.borrow_and_update().is_none());
    }
}
