//! Binding and serving, plain and TLS.

use std::future::poll_fn;
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::pin::{Pin, pin};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use std::task::{Context as TaskContext, Poll, ready};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::serve::Listener;
use axum::{
    Extension, Router,
    body::{Body, Bytes},
    extract::{ConnectInfo, Request},
    middleware,
};
use axum_server::accept::{Accept, DefaultAcceptor};
use axum_server::tls_rustls::{RustlsAcceptor, RustlsConfig};
use hyper::body::{Body as HttpBody, Frame, SizeHint};
use hyper::rt::{Sleep, Timer};
use hyper::server::conn::{http1, http2};
use hyper_util::{
    rt::{TokioExecutor, TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use socket2::SockRef;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpSocket};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time;
use tokio_util::sync::{CancellationToken, PollSemaphore};

use crate::bind::BindAddr;
use crate::config::{AUTO_PORT_END, AUTO_PORT_START, Config};

mod h2_headers;
mod protocol;
use h2_headers::HeaderBlockIo;
use protocol::{Protocol, Replay};

/// Why [`bind`] or [`bind_first_free`] failed.
#[derive(Debug, thiserror::Error)]
pub enum BindError {
    #[error("cannot listen on {addr}")]
    Listen {
        addr: SocketAddr,
        #[source]
        source: io::Error,
    },
    #[error("no free port in {start}..={end} on {addresses}")]
    NoFreePort {
        addresses: String,
        start: u16,
        end: u16,
    },
}

impl BindError {
    /// The underlying I/O error kind; `AddrInUse` when no port was free.
    pub fn kind(&self) -> io::ErrorKind {
        match self {
            BindError::Listen { source, .. } => source.kind(),
            BindError::NoFreePort { .. } => io::ErrorKind::AddrInUse,
        }
    }
}

/// Opens one listener. IPv6 sockets are v6-only so `::` and `0.0.0.0` can share a
/// port on every OS; `SO_REUSEADDR` is set off Windows, as `TcpListener::bind` does.
fn listen(addr: SocketAddr) -> io::Result<TcpListener> {
    let socket = match addr {
        SocketAddr::V4(_) => TcpSocket::new_v4()?,
        SocketAddr::V6(_) => {
            let socket = TcpSocket::new_v6()?;
            SockRef::from(&socket).set_only_v6(true)?;
            socket
        }
    };
    #[cfg(not(windows))]
    socket.set_reuseaddr(true)?;
    socket.bind(addr)?;
    socket.listen(1024)
}

/// Binds every address on one port, in order. Port 0: the first address takes an
/// ephemeral port and the rest bind that same port. On an error the listeners made
/// so far are dropped.
///
/// With `best_effort_v6`, an IPv6 address that fails with anything but `AddrInUse`
/// is skipped (a host without IPv6), as long as another listener is already bound.
/// So is `::` when IPv6 is unusable (see [`ipv6_usable`]), since binding it can
/// succeed on a host with IPv6 disabled by sysctl.
fn bind_all(
    addrs: &[IpAddr],
    port: u16,
    best_effort_v6: bool,
) -> Result<Vec<TcpListener>, BindError> {
    bind_all_with(addrs, port, best_effort_v6, ipv6_usable)
}

/// Whether IPv6 works on this host: `[::1]` can be listened on. Binding `::` alone
/// proves nothing, it succeeds with `net.ipv6.conf.all.disable_ipv6=1`.
fn ipv6_usable() -> bool {
    listen(SocketAddr::new(Ipv6Addr::LOCALHOST.into(), 0)).is_ok()
}

/// [`bind_all`] with the IPv6 probe passed in, so tests can fake a host without IPv6.
fn bind_all_with(
    addrs: &[IpAddr],
    port: u16,
    best_effort_v6: bool,
    v6_usable: impl Fn() -> bool,
) -> Result<Vec<TcpListener>, BindError> {
    let mut listeners: Vec<TcpListener> = Vec::with_capacity(addrs.len());
    let mut port = port;
    for &ip in addrs {
        let addr = SocketAddr::new(ip, port);
        if best_effort_v6
            && ip == IpAddr::V6(Ipv6Addr::UNSPECIFIED)
            && !listeners.is_empty()
            && !v6_usable()
        {
            tracing::debug!("skipping {addr}: IPv6 is not usable on this host");
            continue;
        }
        let listener = match listen(addr) {
            Ok(listener) => listener,
            Err(source)
                if best_effort_v6
                    && ip.is_ipv6()
                    && !listeners.is_empty()
                    && source.kind() != io::ErrorKind::AddrInUse =>
            {
                tracing::debug!("skipping {addr}: {source}");
                continue;
            }
            Err(source) => return Err(BindError::Listen { addr, source }),
        };
        if port == 0 {
            port = listener
                .local_addr()
                .map_err(|source| BindError::Listen { addr, source })?
                .port();
        }
        listeners.push(listener);
    }
    Ok(listeners)
}

/// The IP addresses of `config.address`.
fn config_ips(config: &Config) -> Vec<IpAddr> {
    config.address.iter().filter_map(BindAddr::ip).collect()
}

/// Most times `-p 0` picks a new ephemeral port when a later address has it taken.
const EPHEMERAL_ATTEMPTS: usize = 16;

/// Binds per `-p`: an explicit port fails if busy on any address; port 0 takes an
/// ephemeral port (retrying if a later address has it taken); no port walks
/// 8080..=8100 for the first one free on every address.
pub async fn bind(config: &Config) -> Result<Vec<TcpListener>, BindError> {
    let addrs = config_ips(config);
    match config.port {
        Some(0) => {
            let mut last = None;
            for _ in 0..EPHEMERAL_ATTEMPTS {
                match bind_all(&addrs, 0, config.address_is_default) {
                    Ok(listeners) => return Ok(listeners),
                    Err(e) if e.kind() == io::ErrorKind::AddrInUse && addrs.len() > 1 => {
                        last = Some(e)
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(last.expect("at least one attempt was made"))
        }
        Some(port) => bind_all(&addrs, port, config.address_is_default),
        None => bind_first_free(config, AUTO_PORT_START, AUTO_PORT_END).await,
    }
}

/// Binds the first port in `start..=end` that is free on every configured address.
pub async fn bind_first_free(
    config: &Config,
    start: u16,
    end: u16,
) -> Result<Vec<TcpListener>, BindError> {
    let addrs = config_ips(config);
    for port in start..=end {
        match bind_all(&addrs, port, config.address_is_default) {
            Ok(listeners) => return Ok(listeners),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => continue,
            Err(e) => return Err(e),
        }
    }
    Err(BindError::NoFreePort {
        addresses: addrs
            .iter()
            .map(IpAddr::to_string)
            .collect::<Vec<_>>()
            .join(" and "),
        start,
        end,
    })
}

/// Maximum time to establish TLS, and to receive each request's headers.
const HEADER_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum time to keep a persistent connection open between requests.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Maximum time an upload body may go without delivering bytes.
pub(crate) const BODY_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Maximum open connections across the server's listeners, including TLS handshakes.
const MAX_CONNECTIONS: usize = 4096;

/// Transport and resource limits. Tests can override the production defaults.
#[derive(Debug, Clone, Copy)]
pub struct ConnLimits {
    pub header_timeout: Duration,
    pub idle_timeout: Duration,
    pub max_connections: usize,
    pub body_idle_timeout: Duration,
    pub max_partial_slots: usize,
    pub max_dir_children: usize,
}

impl Default for ConnLimits {
    fn default() -> Self {
        Self {
            header_timeout: HEADER_TIMEOUT,
            idle_timeout: IDLE_TIMEOUT,
            max_connections: MAX_CONNECTIONS,
            body_idle_timeout: BODY_IDLE_TIMEOUT,
            max_partial_slots: crate::write::partial::MAX_SLOTS,
            max_dir_children: crate::dir_limit::MAX_DIR_CHILDREN,
        }
    }
}

/// Serves plain HTTP until `shutdown` resolves, then drains connections.
pub async fn serve_plain(
    listener: TcpListener,
    app: Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let limits = ConnLimits::default();
    serve_tcp(
        listener,
        app,
        None,
        limits,
        Arc::new(Semaphore::new(limits.max_connections)),
        shutdown,
    )
    .await
}

pub(crate) async fn serve_tcp(
    listener: TcpListener,
    app: Router,
    tls: Option<RustlsConfig>,
    limits: ConnLimits,
    slots: Arc<Semaphore>,
    shutdown: impl Future<Output = ()> + Send,
) -> Result<()> {
    if let Some(tls) = tls {
        let acceptor = RustlsAcceptor::new(tls).handshake_timeout(limits.header_timeout);
        serve_limited(listener, app, Some, acceptor, limits, slots, shutdown).await;
    } else {
        serve_limited(
            listener,
            app,
            Some,
            DefaultAcceptor::new(),
            limits,
            slots,
            shutdown,
        )
        .await;
    }
    Ok(())
}

/// Reads the `-C`/`-K` PEM files once, so several listeners can share the result.
pub async fn load_tls(config: &Config) -> Result<RustlsConfig> {
    RustlsConfig::from_pem_file(&config.cert, &config.key)
        .await
        .with_context(|| {
            format!(
                "cannot load TLS cert {} and key {}",
                config.cert.display(),
                config.key.display()
            )
        })
}

/// Serves HTTPS with the `-C`/`-K` PEM files until `shutdown` resolves, then drains
/// connections like [`serve_plain`].
pub async fn serve_tls(
    listener: TcpListener,
    app: Router,
    config: &Config,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let tls = load_tls(config).await?;
    let limits = config.conn_limits;
    serve_tcp(
        listener,
        app,
        Some(tls),
        limits,
        Arc::new(Semaphore::new(limits.max_connections)),
        shutdown,
    )
    .await
}

/// [`serve_tls`] with the certificate already loaded.
pub async fn serve_tls_with(
    listener: TcpListener,
    app: Router,
    tls: RustlsConfig,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let limits = ConnLimits::default();
    serve_tcp(
        listener,
        app,
        Some(tls),
        limits,
        Arc::new(Semaphore::new(limits.max_connections)),
        shutdown,
    )
    .await
}

/// Wait for capacity before polling accept. A listener with no pending client returns its
/// permit immediately, so inactive listeners cannot reserve slots from the other listeners.
pub(crate) async fn serve_limited<L, A>(
    mut listener: L,
    app: Router,
    peer_ip: impl Fn(L::Addr) -> Option<SocketAddr>,
    acceptor: A,
    limits: ConnLimits,
    slots: Arc<Semaphore>,
    shutdown: impl Future<Output = ()> + Send,
) where
    L: Listener,
    A: Accept<L::Io, Router> + Clone + Send + 'static,
    A::Future: Send,
    A::Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    A::Service: tower::Service<
            Request<hyper::body::Incoming>,
            Response = axum::response::Response,
            Error = std::convert::Infallible,
        > + Clone
        + Send
        + 'static,
    <A::Service as tower::Service<Request<hyper::body::Incoming>>>::Future: Send,
{
    // The lease itself is created by `LeaseService` when Hyper calls the service; this layer
    // only attaches it to the request and response bodies.
    let app = app.layer(middleware::from_fn(
        |mut req: Request, next: middleware::Next| async move {
            let Some(in_flight) = req.extensions_mut().remove::<Arc<InFlight>>() else {
                return next.run(req).await;
            };
            let body = std::mem::replace(req.body_mut(), Body::empty());
            *req.body_mut() = in_flight.track(body);
            let mut response = next.run(req).await;
            let body = std::mem::replace(response.body_mut(), Body::empty());
            *response.body_mut() = in_flight.track(body);
            response
        },
    ));
    let mut slots = PollSemaphore::new(slots);
    let draining = CancellationToken::new();
    let mut connections = JoinSet::new();
    let mut shutdown = pin!(shutdown);
    loop {
        let mut accept = pin!(listener.accept());
        let next = poll_fn(|cx| {
            let permit = ready!(slots.poll_acquire(cx)).expect("connection semaphore is open");
            accept.as_mut().poll(cx).map(|client| (client, permit))
        });
        let ((io, addr), permit) = tokio::select! {
            biased;
            () = shutdown.as_mut() => break,
            Some(_) = connections.join_next(), if !connections.is_empty() => continue,
            client = next => client,
        };
        let mut app = app.clone();
        if let Some(addr) = peer_ip(addr) {
            app = app.layer(Extension(ConnectInfo(addr)));
        }
        let acceptor = acceptor.clone();
        let draining = draining.clone();
        connections.spawn(async move {
            let _permit = permit;
            let (activity, idle) = watch::channel(Activity {
                active: 0,
                deadline: None,
            });
            let (io, service) = tokio::select! {
                biased;
                () = draining.cancelled() => return,
                result = acceptor.accept(io, app) => match result {
                    Ok(accepted) => accepted,
                    Err(err) => {
                        tracing::trace!("failed to accept connection: {err}");
                        return;
                    }
                }
            };
            // TLS gets its own handshake deadline. Start the HTTP deadline after it completes.
            serve_http(io, service, limits, activity, idle, draining).await;
        });
    }
    drop(listener);
    draining.cancel();
    while connections.join_next().await.is_some() {}
}

async fn serve_http<I, S>(
    mut io: I,
    service: S,
    limits: ConnLimits,
    activity_tx: watch::Sender<Activity>,
    activity: watch::Receiver<Activity>,
    draining: CancellationToken,
) where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    S: tower::Service<
            Request<hyper::body::Incoming>,
            Response = axum::response::Response,
            Error = std::convert::Infallible,
        > + Clone
        + Send
        + 'static,
    S::Future: Send,
{
    // The first request, including the protocol bytes, has `header_timeout` from now.
    let first_request = time::Instant::now() + limits.header_timeout;
    let sniffed = match time::timeout_at(first_request, protocol::sniff(&mut io, &draining)).await {
        Ok(Ok(Some(sniffed))) => sniffed,
        Ok(Ok(None)) | Ok(Err(_)) | Err(_) => return,
    };
    let service = LeaseService {
        inner: TowerToHyperService::new(service),
        activity: activity_tx,
        idle_timeout: limits.idle_timeout,
    };

    let header_state = Arc::new(HeaderState::default());
    // HTTP/1 never publishes a header-block deadline; its header sleep is tracked by
    // `header_state`. HTTP/2 never arms that sleep and publishes its deadline here.
    let (block_tx, block_rx) = watch::channel(None);
    let expire = expire(
        first_request,
        limits.idle_timeout,
        activity,
        block_rx,
        header_state.clone(),
    );

    match sniffed.protocol {
        Protocol::Http1 => {
            let io = HeaderIo {
                inner: Replay::new(sniffed.prefix, io),
                state: header_state.clone(),
            };
            let mut builder = http1::Builder::new();
            builder
                .timer(HeaderTimer {
                    state: header_state,
                })
                .header_read_timeout(limits.header_timeout);
            let conn = builder
                .serve_connection(TokioIo::new(io), service)
                .with_upgrades();
            drive(conn, |conn| conn.graceful_shutdown(), &draining, expire).await;
        }
        Protocol::Http2 => {
            // The scanner sits under the replay, so it starts exactly at the first frame after
            // the preface.
            let io = Replay::new(
                sniffed.prefix,
                HeaderBlockIo::new(io, limits.header_timeout, block_tx),
            );
            let mut builder = http2::Builder::new(TokioExecutor::new());
            builder.timer(TokioTimer::new());
            let conn = builder.serve_connection(TokioIo::new(io), service);
            drive(conn, |conn| conn.graceful_shutdown(), &draining, expire).await;
        }
    }
}

/// The connection watchdog: resolves when the connection must be dropped.
///
/// - A published HTTP/2 header-block deadline is enforced in every state.
/// - With no request in flight, the idle deadline (the first-request deadline until a request
///   has finished) closes the connection, unless a header read is in progress: then the header
///   deadline decides and the watchdog waits for the next change instead. The first-request
///   deadline is a hard cap and is never deferred.
/// - A header block that was open across reads and completes counts as activity, so a block
///   that ends without a request for the service (trailers, a rejected stream) does not leave
///   the connection looking idle with a stale deadline. A request itself takes its lease inside
///   Hyper's `call` on the connection task, before the watchdog is polled again.
async fn expire(
    first_request: time::Instant,
    idle_timeout: Duration,
    mut activity: watch::Receiver<Activity>,
    mut block: watch::Receiver<Option<time::Instant>>,
    header_state: Arc<HeaderState>,
) {
    let mut block_open = false;
    let mut block_ended = None;
    loop {
        let state = *activity.borrow_and_update();
        let block_deadline = *block.borrow_and_update();
        if block_open && block_deadline.is_none() {
            block_ended = Some(time::Instant::now() + idle_timeout);
        }
        block_open = block_deadline.is_some();
        let idle_deadline = (state.active == 0).then(|| match state.deadline {
            Some(deadline) => deadline.max(block_ended.unwrap_or(deadline)),
            None => first_request,
        });
        tokio::select! {
            biased;
            () = sleep_until_opt(block_deadline) => return,
            changed = activity.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            () = changed_or_never(&mut block) => {}
            () = sleep_until_opt(idle_deadline) => {
                if state.deadline.is_none() {
                    return;
                }
                if !header_state.reading_headers() && block_deadline.is_none() {
                    return;
                }
                // A header read is in progress: its own deadline decides. An HTTP/2 block
                // deadline must stay armed here, or a stalled block would never expire.
                tokio::select! {
                    () = sleep_until_opt(block_deadline) => return,
                    changed = activity.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    () = changed_or_never(&mut block) => {}
                }
            }
        }
    }
}

async fn sleep_until_opt(deadline: Option<time::Instant>) {
    match deadline {
        Some(deadline) => time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Resolves when the value changes. A closed channel never resolves, so it cannot spin.
async fn changed_or_never<T>(rx: &mut watch::Receiver<T>) {
    if rx.changed().await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Runs a connection until it ends, `expire` resolves (the connection is then dropped) or
/// the server drains (`shutdown` asks it to finish its requests first).
async fn drive<C>(
    conn: C,
    shutdown: impl FnOnce(Pin<&mut C>),
    draining: &CancellationToken,
    expire: impl Future<Output = ()>,
) where
    C: Future<Output = hyper::Result<()>>,
{
    let mut conn = pin!(conn);
    let result = tokio::select! {
        biased;
        () = draining.cancelled() => {
            shutdown(conn.as_mut());
            conn.await
        }
        result = conn.as_mut() => result,
        () = expire => return,
    };
    if let Err(err) = result {
        tracing::trace!("failed to serve connection: {err:#}");
    }
}

/// Takes the in-flight lease inside Hyper's `Service::call`. Hyper makes that call on the
/// connection task as soon as a request is ready, for HTTP/1 and HTTP/2 alike, and only then
/// hands the returned future to a spawned stream task. A lease taken later, when the handler
/// is first polled (which is what a tower-to-Hyper adapter does), would leave a gap in which
/// the connection looks idle, with its idle deadline possibly already passed. The lease rides
/// in the request extensions to the per-connection middleware, which attaches it to the
/// bodies; a request dropped before it is polled drops the lease with it.
#[derive(Clone)]
struct LeaseService<S> {
    inner: S,
    activity: watch::Sender<Activity>,
    idle_timeout: Duration,
}

impl<S, B> hyper::service::Service<Request<B>> for LeaseService<S>
where
    S: hyper::service::Service<Request<B>>,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = S::Future;

    fn call(&self, mut req: Request<B>) -> Self::Future {
        let in_flight = InFlight::new(self.activity.clone(), self.idle_timeout);
        req.extensions_mut().insert(in_flight);
        self.inner.call(req)
    }
}

#[derive(Clone, Copy)]
struct Activity {
    active: usize,
    deadline: Option<time::Instant>,
}

/// Hold one lease through the handler and both streaming bodies. Concurrent HTTP/2 streams
/// each get their own lease. Keeping the connection idle starts when the last lease drops.
struct InFlight {
    activity: watch::Sender<Activity>,
    idle_timeout: Duration,
}

impl InFlight {
    fn new(activity: watch::Sender<Activity>, idle_timeout: Duration) -> Arc<Self> {
        activity.send_modify(|state| state.active += 1);
        Arc::new(Self {
            activity,
            idle_timeout,
        })
    }

    fn track(self: &Arc<Self>, body: Body) -> Body {
        if body.is_end_stream() {
            body
        } else {
            Body::new(TrackedBody {
                inner: body,
                _in_flight: self.clone(),
            })
        }
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.activity.send_modify(|state| {
            state.active -= 1;
            state.deadline = Some(time::Instant::now() + self.idle_timeout);
        });
    }
}

struct TrackedBody {
    inner: Body,
    _in_flight: Arc<InFlight>,
}

impl HttpBody for TrackedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// Connection state shared by [`HeaderIo`], [`HeaderTimer`] and the idle watchdog.
#[derive(Default)]
struct HeaderState {
    /// Number of socket reads that delivered bytes.
    reads: AtomicUsize,
    /// Whether the most recent socket read delivered bytes. Cleared by a pending read, EOF or
    /// an error.
    unread: AtomicBool,
    /// Id of the header sleep that is counting down, or 0 for none.
    armed: AtomicU64,
    /// Source of sleep ids. Ids start at 1.
    next_id: AtomicU64,
}

impl HeaderState {
    fn reading_headers(&self) -> bool {
        self.armed.load(Ordering::Relaxed) != 0
    }
}

/// Hyper creates its HTTP/1 timer before attempting the first read of a request's head. Keep
/// that timer asleep until bytes arrive so a quiet keep-alive can use the separate idle
/// deadline. When the connection already holds unparsed bytes for the request, no further read
/// will happen, so the timer starts counting at once.
///
/// This relies on how Hyper 1.x reads: outside of parsing a head it reads the socket only
/// when its buffer is empty, and it does one such read when a connection goes idle. So "the
/// last read delivered bytes" at the moment Hyper creates the timer means Hyper is holding the
/// next request's bytes. Re-check this on Hyper upgrades; the pipelining and keep-alive tests
/// in `tests/timeouts.rs` fail if it stops holding.
struct HeaderTimer {
    state: Arc<HeaderState>,
}

impl Timer for HeaderTimer {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Sleep>> {
        self.sleep_until(self.now() + duration)
    }

    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn Sleep>> {
        let duration = deadline.saturating_duration_since(self.now());
        let id = self.state.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let mut sleep = HeaderSleep {
            state: self.state.clone(),
            id,
            initial_reads: self.state.reads.load(Ordering::Relaxed),
            duration,
            sleep: None,
        };
        if self.state.unread.load(Ordering::Relaxed) {
            sleep.arm();
        }
        Box::pin(sleep)
    }

    fn now(&self) -> Instant {
        time::Instant::now().into_std()
    }
}

struct HeaderSleep {
    state: Arc<HeaderState>,
    id: u64,
    initial_reads: usize,
    duration: Duration,
    sleep: Option<Pin<Box<time::Sleep>>>,
}

impl HeaderSleep {
    fn arm(&mut self) {
        self.state.armed.store(self.id, Ordering::Relaxed);
        self.sleep = Some(Box::pin(time::sleep(self.duration)));
    }
}

impl Future for HeaderSleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<()> {
        let this = self.get_mut();
        if this.sleep.is_none() {
            if this.initial_reads == this.state.reads.load(Ordering::Relaxed) {
                return Poll::Pending;
            }
            this.arm();
        }
        this.sleep.as_mut().expect("armed above").as_mut().poll(cx)
    }
}

impl Sleep for HeaderSleep {}

impl Drop for HeaderSleep {
    fn drop(&mut self) {
        // Hyper builds a request's new timer before it drops the old one, so only clear the
        // marker if it is still ours.
        if self.sleep.is_some() {
            let _ =
                self.state
                    .armed
                    .compare_exchange(self.id, 0, Ordering::Relaxed, Ordering::Relaxed);
        }
    }
}

struct HeaderIo<I> {
    inner: I,
    state: Arc<HeaderState>,
}

impl<I: AsyncRead + Unpin> AsyncRead for HeaderIo<I> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(result, Poll::Ready(Ok(()))) && buf.filled().len() > before {
            self.state.reads.fetch_add(1, Ordering::Relaxed);
            self.state.unread.store(true, Ordering::Relaxed);
        } else {
            self.state.unread.store(false, Ordering::Relaxed);
        }
        result
    }
}

impl<I: AsyncWrite + Unpin> AsyncWrite for HeaderIo<I> {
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

    const V4_ALL: IpAddr = IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED);
    const V6_ALL: IpAddr = IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED);
    const V4_LO: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    const V6_LO: IpAddr = IpAddr::V6(std::net::Ipv6Addr::LOCALHOST);

    fn have_ipv6() -> bool {
        let ok = listen(SocketAddr::new(V6_LO, 0)).is_ok();
        if !ok {
            eprintln!("skipping: no IPv6 loopback on this host");
        }
        ok
    }

    #[tokio::test]
    async fn wildcards_of_both_families_share_a_port() {
        if !have_ipv6() {
            return;
        }
        let ls = bind_all(&[V4_ALL, V6_ALL], 0, false).unwrap();
        assert_eq!(ls.len(), 2);
        let (a, b) = (ls[0].local_addr().unwrap(), ls[1].local_addr().unwrap());
        assert!(a.is_ipv4() && b.is_ipv6());
        assert_eq!(a.port(), b.port());
    }

    #[tokio::test]
    async fn loopbacks_of_both_families_share_a_port_and_accept() {
        if !have_ipv6() {
            return;
        }
        let ls = bind_all(&[V4_LO, V6_LO], 0, false).unwrap();
        let port = ls[0].local_addr().unwrap().port();
        assert_eq!(ls[1].local_addr().unwrap().port(), port);
        for (l, ip) in ls.iter().zip([V4_LO, V6_LO]) {
            let client = tokio::net::TcpStream::connect(SocketAddr::new(ip, port));
            let (accepted, connected) = tokio::join!(l.accept(), client);
            accepted.unwrap();
            connected.unwrap();
        }
    }

    #[tokio::test]
    async fn busy_second_address_is_addr_in_use_and_frees_the_first() {
        if !have_ipv6() {
            return;
        }
        // A port that is busy on ::1 only: bind both on port 0, drop the IPv4 one.
        let mut both = bind_all(&[V4_LO, V6_LO], 0, false).unwrap();
        let port = both[0].local_addr().unwrap().port();
        let _v6 = both.pop().unwrap();
        drop(both);

        let err = bind_all(&[V4_LO, V6_LO], port, false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AddrInUse);
        assert!(err.to_string().contains(&format!("[::1]:{port}")), "{err}");
        // The IPv4 listener made before the failure is gone again.
        listen(SocketAddr::new(V4_LO, port)).expect("IPv4 side of the port is free");
    }

    /// An IPv6 address no host owns, so binding it fails with `AddrNotAvailable`.
    const V6_UNOWNED: IpAddr = IpAddr::V6(std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1));

    #[tokio::test]
    async fn best_effort_skips_an_ipv6_address_that_cannot_bind() {
        let ls = bind_all(&[V4_LO, V6_UNOWNED], 0, true).unwrap();
        assert_eq!(ls.len(), 1);
        assert!(ls[0].local_addr().unwrap().is_ipv4());

        let err = bind_all(&[V4_LO, V6_UNOWNED], 0, false).unwrap_err();
        assert!(err.to_string().contains("2001:db8::1"), "{err}");
    }

    #[tokio::test]
    async fn best_effort_skips_wildcard_v6_when_the_probe_fails() {
        let ls = bind_all_with(&[V4_LO, V6_ALL], 0, true, || false).unwrap();
        assert_eq!(ls.len(), 1);
        assert!(ls[0].local_addr().unwrap().is_ipv4());
    }

    #[tokio::test]
    async fn best_effort_keeps_wildcard_v6_when_the_probe_passes() {
        if !have_ipv6() {
            return;
        }
        let ls = bind_all_with(&[V4_LO, V6_ALL], 0, true, || true).unwrap();
        assert_eq!(ls.len(), 2);
    }

    #[tokio::test]
    async fn probe_is_ignored_unless_best_effort_or_a_listener_exists() {
        if !have_ipv6() {
            return;
        }
        // An address the user listed: no skipping, whatever the probe says.
        let ls = bind_all_with(&[V4_LO, V6_ALL], 0, false, || false).unwrap();
        assert_eq!(ls.len(), 2);
        // `::` alone: never skipped, the process needs one listener.
        let ls = bind_all_with(&[V6_ALL], 0, true, || false).unwrap();
        assert_eq!(ls.len(), 1);
    }

    #[tokio::test]
    async fn best_effort_still_fails_when_ipv6_port_is_taken() {
        if !have_ipv6() {
            return;
        }
        let mut both = bind_all(&[V4_ALL, V6_ALL], 0, false).unwrap();
        let port = both[0].local_addr().unwrap().port();
        let _v6 = both.pop().unwrap();
        drop(both);

        let err = bind_all(&[V4_ALL, V6_ALL], port, true).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AddrInUse);
    }

    #[tokio::test]
    async fn lease_is_taken_when_the_service_is_called_not_when_the_future_is_polled() {
        use hyper::service::service_fn;

        let (tx, rx) = watch::channel(Activity {
            active: 0,
            deadline: None,
        });
        let lease = LeaseService {
            inner: service_fn(|req: Request<http_body_util::Empty<Bytes>>| async move {
                let _req = req;
                Ok::<_, std::convert::Infallible>(hyper::Response::new(String::new()))
            }),
            activity: tx,
            idle_timeout: Duration::from_secs(60),
        };
        let future =
            hyper::service::Service::call(&lease, Request::new(http_body_util::Empty::new()));
        assert_eq!(rx.borrow().active, 1, "lease taken by `call` itself");
        // A future dropped without ever being polled releases the lease and starts the idle clock.
        drop(future);
        let state = *rx.borrow();
        assert_eq!(state.active, 0);
        assert!(state.deadline.is_some());
    }
}
