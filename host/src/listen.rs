//! `kio run --listen`: the HTTP accept loop on top of `Server` (web decisions 2-4), and WebSocket
//! connections for a program whose `main` takes a `WsMessage` (WS1).

use crate::ws::{Upgrade, WsEvent, WsFrame};
use crate::{Request, Response, Server, Spool, SPOOL_MEMORY};
use cap_std::fs::Dir;
use futures_util::{SinkExt, StreamExt};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::service::service_fn;
use hyper::{Method, StatusCode, Version};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::collections::VecDeque;
use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::error::ProtocolError;
use tokio_tungstenite::tungstenite::protocol::frame::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::{handshake::derive_accept_key, Error as WsError, Message};
use tokio_tungstenite::WebSocketStream;

// The largest request body is `Limits::body` (`--body-mb`, H74; 1 MB by default, decision 3):
// a body up to `SPOOL_MEMORY` is kept in memory, a larger one spooled to a `Spool`.
/// How long a request waits for a worker before it is answered 503 (decision 4).
const QUEUE_WAIT: Duration = Duration::from_secs(1);
/// Requests that may wait for a worker; more are answered 503 at once.
const MAX_QUEUED: usize = 100;
/// Open connections, WebSockets included; past this the accept loop drops new ones.
const MAX_CONNECTIONS: usize = 1000;
/// Runs one connection may have alive at once: since `send` answers before `main` ends (H18), a
/// keep-alive client could otherwise hold a worker per answered request still working. The next
/// request on the connection waits for a slot. Two, so that the normal case, where a run ends as
/// its response is read, never waits on the last run's teardown.
const MAX_ALIVE: usize = 2;
/// Time to receive a request's headers (hyper's default is 30 s).
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
/// Most headers in one request.
const MAX_HEADERS: usize = 100;
/// Bytes hyper buffers per connection, which bounds the header size.
const MAX_BUF: usize = 64 << 10;
/// Time for the whole body to arrive once the headers have; past it, 408.
const BODY_DEADLINE: Duration = Duration::from_secs(10);
/// A connection with no request for this long is closed.
const IDLE: Duration = Duration::from_secs(30);
/// Hard cap on a connection's life until it becomes a WebSocket, so a client that never reads
/// cannot hold a slot. The one exception is a spooled response (H75): from its hand-off the
/// connection lives to the drain's own deadline (`DRAIN_IDLE`, `MIN_DRAIN_RATE`) and is closed
/// when the body ends, so no later request extends it.
const LIFETIME: Duration = Duration::from_secs(60);
/// How long a client draining a spooled response may take no bytes before the connection is cut.
const DRAIN_IDLE: Duration = Duration::from_secs(10);
/// The slowest average a client may drain a spooled response at (H75 review H1): the drain ends
/// by hand-off + `DRAIN_IDLE` + bytes / this, however steadily the client reads, so a slow
/// reader cannot hold a spool (and the response budget) for hours.
const MIN_DRAIN_RATE: u64 = 256 << 10;
/// Bytes of a spooled response read at a time as the client drains it.
const DRAIN_CHUNK: u64 = 64 << 10;
/// Largest WebSocket message (or frame); a larger one closes the connection with 1009.
const WS_MESSAGE: usize = 1 << 20;
/// Event bytes a connection may have waiting for their run; past it, close with 1008. An event
/// arriving to an empty queue is always taken, so one message up to `WS_MESSAGE` fits.
const WS_QUEUE: usize = 64 << 10;
/// What each waiting event counts besides its data, so empty messages cannot queue without bound.
const WS_EVENT_COST: usize = 64;
/// tungstenite's read buffer and the write buffer size at which it flushes (its defaults are
/// 128 KB each), so an idle connection stays small.
const WS_BUFFER: usize = 8 << 10;
/// Most bytes waiting to be written: one run's sends (`MAX_SENT`) with framing, plus control
/// frames. Past it a write fails and the socket is dropped.
const WS_WRITE_BUFFER: usize = 2 * crate::ws::MAX_SENT;
/// A WebSocket with no frame from the peer for this long is closed with 1000.
const WS_IDLE: Duration = Duration::from_secs(300);
/// Time to write one run's frames, or for the peer to answer a close; past it, the socket is dropped.
const WS_WRITE: Duration = Duration::from_secs(10);

/// The limits of `serve`, and the browser origins a WebSocket accepts besides its own host
/// (`--ws-origin`). Tests lower the limits through `serve_with`.
#[doc(hidden)]
pub struct ListenLimits {
    pub workers: usize,
    pub queued: usize,
    pub connections: usize,
    pub header_timeout: Duration,
    pub body_deadline: Duration,
    pub idle: Duration,
    pub lifetime: Duration,
    pub drain_idle: Duration,
    /// Bytes a second (`MIN_DRAIN_RATE`).
    pub drain_rate: u64,
    pub ws_idle: Duration,
    pub ws_origins: Vec<String>,
    pub hosts: Vec<String>,
}

impl ListenLimits {
    /// The bytes the server's spooled bodies may hold at once (H74 review M1): a body for every
    /// worker and every queued request, so no admitted request is refused for it, and nothing
    /// beyond that for the connections still receiving. Responses written in pieces have a
    /// second budget of this size (H75 review H1), so a draining response never takes a body's.
    pub fn spool_budget(&self, body: usize) -> u64 {
        (self.workers + self.queued) as u64 * body as u64
    }
}

impl Default for ListenLimits {
    fn default() -> Self {
        ListenLimits {
            workers: crate::compiled::default_workers(),
            queued: MAX_QUEUED,
            connections: MAX_CONNECTIONS,
            header_timeout: HEADER_TIMEOUT,
            body_deadline: BODY_DEADLINE,
            idle: IDLE,
            lifetime: LIFETIME,
            drain_idle: DRAIN_IDLE,
            drain_rate: MIN_DRAIN_RATE,
            ws_idle: WS_IDLE,
            ws_origins: Vec::new(),
            hosts: Vec::new(),
        }
    }
}

struct Ctx {
    server: Server,
    dirs: Vec<(String, Dir)>,
    workers: Arc<Semaphore>,
    pool: Pool,
    queue: Semaphore,
    body_deadline: Duration,
    ws_idle: Duration,
    ws_origins: Vec<String>,
    /// Whether `Host` is checked (loopback bind or `--host`), and the extra names it may be.
    check_host: bool,
    hosts: Vec<String>,
    /// The next WebSocket connection id.
    next_conn: AtomicU64,
}

/// Serve until Ctrl-C. `dirs` are opened once; each request gets clones. A WebSocket upgrade
/// from a browser page is accepted from the server's own host or one of `ws_origins`. On a
/// loopback `addr`, or when `hosts` is given, a request's `Host` must be a local name or in `hosts`.
/// `socket` is `bind`'s.
pub fn serve(
    server: Server,
    dirs: Vec<(String, Dir)>,
    socket: (tokio::net::TcpSocket, SocketAddr),
    ws_origins: Vec<String>,
    hosts: Vec<String>,
) -> Result<(), String> {
    let limits = ListenLimits {
        ws_origins,
        hosts,
        ..Default::default()
    };
    serve_on(server, dirs, socket, limits, |_| {})
}

/// `addr` bound as tokio's `TcpListener::bind` binds it, not yet listening: `kio run` binds it
/// before it opens any file (H50).
pub fn bind(addr: SocketAddr) -> Result<(tokio::net::TcpSocket, SocketAddr), String> {
    let socket = match addr {
        SocketAddr::V4(_) => tokio::net::TcpSocket::new_v4(),
        SocketAddr::V6(_) => tokio::net::TcpSocket::new_v6(),
    };
    let bound = socket.and_then(|s| {
        s.set_reuseaddr(true)?;
        s.bind(addr)?;
        Ok(s)
    });
    bound.map(|s| (s, addr)).map_err(|e| format!("--listen {addr}: {e}"))
}

/// `serve` with explicit limits; `bound` is told the address once it is listening.
#[doc(hidden)]
pub fn serve_with(
    server: Server,
    dirs: Vec<(String, Dir)>,
    addr: SocketAddr,
    limits: ListenLimits,
    bound: impl FnOnce(SocketAddr),
) -> Result<(), String> {
    serve_on(server, dirs, bind(addr)?, limits, bound)
}

fn serve_on(
    mut server: Server,
    dirs: Vec<(String, Dir)>,
    (socket, addr): (tokio::net::TcpSocket, SocketAddr),
    limits: ListenLimits,
    bound: impl FnOnce(SocketAddr),
) -> Result<(), String> {
    // `init` (L36), unless `kio run` ran it (which set the spool budget too): before the socket
    // listens.
    if server.spool_budget() == 0 {
        server.set_spool_budget(&limits);
    }
    server.start(&dirs)?;
    // A full `send_all` per worker fits the HTTP pool: a live run never sees `busy` (#164).
    crate::size_http_pool(limits.workers);
    // Requests run compiled code on `Pool`'s threads (`with_permit`), which have `RUN_STACK`.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let result = rt.block_on(async {
        // tokio's `TcpListener::bind` backlog.
        let listener = socket.listen(1024).map_err(|e| format!("--listen {addr}: {e}"))?;
        let local = listener.local_addr().map_err(|e| e.to_string())?;
        let scheme = if server.ws_params().is_some() { "ws" } else { "http" };
        eprintln!(
            "{}\nprogram sha256:{}\nlistening on {scheme}://{local}",
            server.shown_report(),
            crate::program_hash(server.files())
        );
        bound(local);
        let ctx = Arc::new(Ctx {
            server,
            dirs,
            workers: Arc::new(Semaphore::new(limits.workers)),
            pool: Pool::default(),
            queue: Semaphore::new(limits.queued),
            body_deadline: limits.body_deadline,
            ws_idle: limits.ws_idle,
            ws_origins: limits.ws_origins,
            check_host: local.ip().is_loopback() || !limits.hosts.is_empty(),
            hosts: limits.hosts,
            next_conn: AtomicU64::new(1),
        });
        let open = Arc::new(Semaphore::new(limits.connections));
        loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => return Ok(()),
                accepted = listener.accept() => {
                    let Ok((stream, from)) = accepted else { continue };
                    // Past the cap the stream is dropped, which closes it. A WebSocket keeps a
                    // clone of the slot until it closes.
                    let Ok(slot) = open.clone().try_acquire_owned() else { continue };
                    let slot = Arc::new(slot);
                    let ctx = ctx.clone();
                    let peer: Arc<str> = peer_ip(from).into();
                    tokio::spawn(async move {
                        // The connection's cap: `lifetime` from now, replaced by a spooled
                        // response's drain deadline (`Drain`). At it the connection is dropped,
                        // which closes the socket unless it was upgraded.
                        let (deadline, mut cut) = watch::channel(Instant::now() + limits.lifetime);
                        let drain = Drain {
                            deadline,
                            idle: limits.drain_idle,
                            rate: limits.drain_rate.max(1),
                        };
                        // Requests in flight, so that only a connection with none is idle.
                        let (busy, mut changes) = watch::channel(0usize);
                        let alive = Arc::new(Semaphore::new(MAX_ALIVE));
                        let service = service_fn(move |req| {
                            let busy = busy.clone();
                            let ctx = ctx.clone();
                            let slot = slot.clone();
                            let alive = alive.clone();
                            let peer = peer.clone();
                            let drain = drain.clone();
                            async move {
                                busy.send_modify(|n| *n += 1);
                                let response = handle(ctx, slot, alive, &peer, req, drain).await;
                                busy.send_modify(|n| *n -= 1);
                                response
                            }
                        });
                        let conn = hyper::server::conn::http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(limits.header_timeout)
                            .max_headers(MAX_HEADERS)
                            .max_buf_size(MAX_BUF)
                            .serve_connection(TokioIo::new(stream), service)
                            .with_upgrades();
                        tokio::pin!(conn);
                        loop {
                            let idle = *changes.borrow() == 0;
                            let at = *cut.borrow_and_update();
                            tokio::select! {
                                _ = conn.as_mut() => break,
                                _ = tokio::time::sleep_until(at) => break,
                                _ = tokio::time::sleep(limits.idle), if idle => conn.as_mut().graceful_shutdown(),
                                _ = changes.changed() => {}
                                _ = cut.changed() => {}
                            }
                        }
                    });
                }
            }
        }
    });
    // In-flight guests are abandoned: they are bounded by their own limits and the process is exiting.
    rt.shutdown_background();
    result
}

/// A response as the connection writes it: a body in memory, or a spooled one (H75).
type Out = hyper::Response<BoxBody<Bytes, std::io::Error>>;

fn boxed(r: hyper::Response<Full<Bytes>>) -> Out {
    r.map(|b| b.map_err(|e| match e {}).boxed())
}

async fn handle(
    ctx: Arc<Ctx>,
    slot: Arc<OwnedSemaphorePermit>,
    alive: Arc<Semaphore>,
    peer: &str,
    req: hyper::Request<Incoming>,
    drain: Drain,
) -> Result<Out, Infallible> {
    if ctx.check_host && !host_allowed(req.headers(), &ctx.hosts) {
        let body = "this Host is not served here: the server allows it with `--host <name>`\n";
        let mut r = hyper::Response::new(Full::new(Bytes::from(body)));
        *r.status_mut() = StatusCode::MISDIRECTED_REQUEST;
        return Ok(boxed(r));
    }
    if ctx.server.ws_params().is_some() {
        return Ok(boxed(upgrade(ctx, slot, req)));
    }
    let caps = (ctx.server.body_limit(), ctx.server.spool_budget());
    Ok(match read_request(req, peer, ctx.body_deadline, caps).await {
        Err(status) => boxed(reply(status)),
        Ok(request) => match run(ctx, alive, request).await {
            Ok(r) => respond(r, &drain),
            Err(status) => boxed(reply(status)),
        },
    })
}

/// The request as the guest sees it, from the client at `peer`, or the status to answer with
/// instead. The whole body arrives before the run starts, so `--timeout` never includes the
/// client: within `deadline`, and up to `max_body` bytes (413 past it, before the run); the
/// server's spools together stay under `budget` (503 past it).
async fn read_request(
    req: hyper::Request<Incoming>,
    peer: &str,
    deadline: Duration,
    (max_body, budget): (usize, u64),
) -> Result<Request, StatusCode> {
    let (parts, body) = req.into_parts();
    // A declared `content-length` over the cap is refused before a byte of the body is read.
    if body.size_hint().lower() > max_body as u64 {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let mut header_names = Vec::new();
    let mut header_values = Vec::new();
    for (name, value) in &parts.headers {
        let value = std::str::from_utf8(value.as_bytes()).map_err(|_| StatusCode::BAD_REQUEST)?;
        header_names.push(name.as_str().to_string()); // hyper lowercases names
        header_values.push(value.to_string());
    }
    // A slow client must not hold a connection forever.
    let (body, spool) = tokio::time::timeout(deadline, receive_body(Limited::new(body, max_body), budget))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)??;
    Ok(Request {
        method: parts.method.as_str().to_string(),
        target: parts.uri.path_and_query().map_or("/", |p| p.as_str()).to_string(),
        header_names,
        header_values,
        body,
        spool,
        peer: peer.to_string(),
    })
}

/// The body as it arrives (H74): in memory up to `SPOOL_MEMORY`; past that, every full buffer
/// goes to a `Spool` the host owns, so the process holds at most about `SPOOL_MEMORY` of a body
/// whatever `--body-mb` allows. `Limited` refuses the first data frame past `max_body` (a
/// declared length over it was refused before the first), so nothing over the cap is spooled;
/// the spools of the whole server stay under `budget`.
async fn receive_body(mut body: Limited<Incoming>, budget: u64) -> Result<(Vec<u8>, Option<Spool>), StatusCode> {
    let mut data = Vec::new();
    let mut spool: Option<Spool> = None;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| {
            if e.is::<LengthLimitError>() {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            }
        })?;
        let Ok(chunk) = frame.into_data() else { continue };
        if data.len() + chunk.len() > SPOOL_MEMORY {
            spool = Some(spool_write(spool.take(), std::mem::take(&mut data), budget).await?);
        }
        data.extend_from_slice(&chunk);
    }
    match spool {
        Some(s) => Ok((Vec::new(), Some(spool_write(Some(s), data, budget).await?))),
        None => Ok((data, None)),
    }
}

/// Append `data` to the spool, made first when there is none, off the runtime's threads (a
/// create or a disk write may block).
async fn spool_write(spool: Option<Spool>, data: Vec<u8>, budget: u64) -> Result<Spool, StatusCode> {
    let work = move || {
        let mut spool = match spool {
            Some(s) => s,
            None => Spool::new(budget)?,
        };
        spool.append(&data)?;
        Ok(spool)
    };
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| spool_failed(std::io::Error::other(e)))?
        .map_err(spool_failed)
}

/// The body could not be spooled: 503 with `retry-after` before the run, so a client or a load
/// balancer sees a server condition, not a program failure. Past the budget (M1) or the temp
/// directory full or unwritable; the cause on stderr (`spool_refused`).
fn spool_failed(e: std::io::Error) -> StatusCode {
    crate::spool_refused("body", &e);
    StatusCode::SERVICE_UNAVAILABLE
}

/// `Incoming.peer()` (H64): the accepted socket's IP, never a header. No port; IPv6 in RFC 5952
/// form (Rust's `Display`), an IPv4-mapped IPv6 address as IPv4.
fn peer_ip(from: SocketAddr) -> String {
    from.ip().to_canonical().to_string()
}

/// Run the guest on a blocking thread, once one of the connection's `alive` slots and a worker
/// permit are free, and return its response as soon as it sends one (H18). The run keeps its
/// thread, permit and slot until `main` ends.
async fn run(ctx: Arc<Ctx>, alive: Arc<Semaphore>, request: Request) -> Result<Response, StatusCode> {
    let busy = StatusCode::SERVICE_UNAVAILABLE;
    let slot = alive.acquire_owned().await.map_err(|_| busy)?;
    let (deliver, mut response) = tokio::sync::oneshot::channel();
    let work = on_worker(ctx, move |server, dirs| {
        let _slot = slot;
        server.handle_sending(request, dirs, deliver)
    });
    tokio::pin!(work);
    // Dropping `work` once the response is in leaves the blocking task running. A sender
    // dropped unsent means the run never started: `work` is ending with the 503 and its log line.
    tokio::select! {
        biased;
        sent = &mut response => match sent {
            Ok(r) => Ok(r),
            Err(_) => Err(work.await.err().unwrap_or(busy)),
        },
        // A run that ended without a 503 sent its response before the sender was dropped.
        done = &mut work => {
            done?;
            response.await.map_err(|_| busy)
        }
    }
}

/// Run `work` on a blocking thread with clones of the granted dirs, once a worker permit is
/// free: 503 if the queue is full or the wait passes `QUEUE_WAIT`, or if `work` could not start.
async fn on_worker<T: Send + 'static>(
    ctx: Arc<Ctx>,
    work: impl FnOnce(&Server, Vec<(String, Dir)>) -> Result<T, String> + Send + 'static,
) -> Result<T, StatusCode> {
    let busy = StatusCode::SERVICE_UNAVAILABLE;
    // A free worker is taken without a queue slot or a timer; the semaphore is fair, so this
    // never passes a request already waiting.
    let permit = match ctx.workers.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            let waiting = ctx.queue.try_acquire().map_err(|_| busy)?;
            let permit = tokio::time::timeout(QUEUE_WAIT, ctx.workers.clone().acquire_owned())
                .await
                .map_err(|_| busy)?
                .map_err(|_| busy)?;
            drop(waiting);
            permit
        }
    };
    with_permit(ctx, permit, work).await
}

/// Run `work` as `on_worker` does, holding `permit`: 503 if it could not start.
async fn with_permit<T: Send + 'static>(
    ctx: Arc<Ctx>,
    permit: OwnedSemaphorePermit,
    work: impl FnOnce(&Server, Vec<(String, Dir)>) -> Result<T, String> + Send + 'static,
) -> Result<T, StatusCode> {
    let busy = StatusCode::SERVICE_UNAVAILABLE;
    let (done, out) = tokio::sync::oneshot::channel();
    let c = ctx.clone();
    let job = Box::new(move || {
        let dirs = c
            .dirs
            .iter()
            .map(|(name, dir)| Ok((name.clone(), dir.try_clone()?)))
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|e| e.to_string());
        let _ = done.send(dirs.and_then(|dirs| work(&c.server, dirs)));
    });
    if let Err(e) = ctx.pool.run(job, permit) {
        eprintln!("request refused: {e}");
        return Err(busy);
    }
    // A job that panicked dropped `done` unsent.
    out.await.map_err(|_| busy)?.map_err(|e| {
        eprintln!("request refused: {e}");
        busy
    })
}

type Job = Box<dyn FnOnce() + Send>;
/// How an idle thread is handed its next job, with the thread's number.
type Idle = (u64, mpsc::Sender<(Job, OwnedSemaphorePermit)>);

/// How long a thread waits idle before it exits, returning the stack pages a deep request touched.
const THREAD_IDLE: Duration = Duration::from_secs(10);

/// The threads that run requests and WebSocket events, each with `RUN_STACK`. A job goes straight
/// to an idle thread, or to a new one when none is idle. A thread holds its job's worker permit
/// until it is idle again, so there are never more threads than `ListenLimits::workers`. A thread
/// idle for `THREAD_IDLE` exits.
struct Pool {
    idle: Arc<Mutex<Vec<Idle>>>,
    next: AtomicU64,
    idle_for: Duration,
}

impl Default for Pool {
    fn default() -> Self {
        Pool {
            idle: Arc::default(),
            next: AtomicU64::new(0),
            idle_for: THREAD_IDLE,
        }
    }
}

impl Pool {
    /// Run `job` on an idle thread or a new one; `Err` if no thread could be started.
    fn run(&self, job: Job, permit: OwnedSemaphorePermit) -> Result<(), String> {
        let mut job = (job, permit);
        let idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner).pop();
        if let Some((_, thread)) = idle {
            // A listed thread has not exited: it leaves only after taking itself off the list.
            match thread.send(job) {
                Ok(()) => return Ok(()),
                Err(mpsc::SendError(j)) => job = j,
            }
        }
        let (tx, rx) = mpsc::channel();
        tx.send(job).map_err(|_| "the job was lost".to_string())?;
        let idle = self.idle.clone();
        let id = self.next.fetch_add(1, Relaxed);
        let idle_for = self.idle_for;
        std::thread::Builder::new()
            .name("kio-worker".into())
            .stack_size(crate::RUN_STACK)
            .spawn(move || loop {
                let (job, permit) = match rx.recv_timeout(idle_for) {
                    Ok(next) => next,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let mut list = idle.lock().unwrap_or_else(PoisonError::into_inner);
                        match list.iter().position(|(n, _)| *n == id) {
                            Some(at) => {
                                list.swap_remove(at);
                                return;
                            }
                            // Taken off the list by `run`: a job is on its way.
                            None => {
                                drop(list);
                                match rx.recv() {
                                    Ok(next) => next,
                                    Err(_) => return,
                                }
                            }
                        }
                    }
                };
                // A panic drops the job's result sender: its request is answered 503.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                idle.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((id, tx.clone()));
                drop(permit);
            })
            .map(|_| ())
            .map_err(|e| format!("cannot start a worker thread: {e}"))
    }
}

fn respond(r: Response, drain: &Drain) -> Out {
    let mut out = hyper::Response::builder().status(r.status);
    // Framing headers belong to the host: a guest-set length could desync a keep-alive connection.
    let framing = [
        "content-length",
        "transfer-encoding",
        "connection",
        "keep-alive",
        "upgrade",
    ];
    for (name, value) in r
        .headers
        .iter()
        .filter(|(n, _)| !framing.contains(&n.to_ascii_lowercase().as_str()))
    {
        out = out.header(name, value);
    }
    // hyper sets content-length from the body's size, a spooled body's (H75) included. A status
    // or header it rejects is the guest's fault: 500. A spooled response is the connection's
    // last (H75 review H1, L1): its drain deadline replaced the connection's cap, so no
    // keep-alive request may follow under it.
    // H77: a `HEAD` response in pieces kept no body; its head carries the length written, as
    // hyper sends a `HEAD` response's own length without the body.
    if let Some(n) = r.head_len {
        out = out.header("content-length", n);
    }
    let body = match r.spool {
        Some(spool) => {
            out = out.header("connection", "close");
            SpoolBody::new(spool, drain.clone()).boxed()
        }
        None => Full::new(Bytes::from(r.body)).map_err(|e| match e {}).boxed(),
    };
    out.body(body)
        .unwrap_or_else(|_| boxed(reply(StatusCode::INTERNAL_SERVER_ERROR)))
}

/// How a draining spooled response (H75) sets its connection's cap.
#[derive(Clone)]
struct Drain {
    deadline: watch::Sender<Instant>,
    /// `DRAIN_IDLE`, or a test's.
    idle: Duration,
    /// `MIN_DRAIN_RATE`, or a test's.
    rate: u64,
}

/// A spooled response body (H75), read from the spool in `DRAIN_CHUNK` pieces off the runtime's
/// threads as the client takes them. From the hand-off the connection's cap is `idle` from the
/// last piece taken, never past the drain's end, `idle + len / rate` from the hand-off (H75
/// review H1), which progress does not move. Dropped (the body ended or the client left), the
/// cap is `idle` from now within that end, so the last piece is flushed; the connection then
/// closes (`connection: close`). Dropped, it releases the spool.
struct SpoolBody {
    spool: Spool,
    offset: u64,
    read: Option<tokio::task::JoinHandle<std::io::Result<Vec<u8>>>>,
    drain: Drain,
    end: Instant,
}

impl SpoolBody {
    fn new(spool: Spool, drain: Drain) -> SpoolBody {
        let now = Instant::now();
        let take = drain.idle + Duration::from_millis(spool.len().saturating_mul(1000) / drain.rate);
        let end = now.checked_add(take).unwrap_or(now + LIFETIME);
        let body = SpoolBody {
            spool,
            offset: 0,
            read: None,
            drain,
            end,
        };
        body.progress();
        body
    }

    /// The cap after the hand-off or a piece taken: `idle` from now, within `end`.
    fn progress(&self) {
        let _ = self
            .drain
            .deadline
            .send((Instant::now() + self.drain.idle).min(self.end));
    }
}

impl Drop for SpoolBody {
    fn drop(&mut self) {
        self.progress();
    }
}

impl Body for SpoolBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        let left = self.spool.len() - self.offset;
        if left == 0 {
            return Poll::Ready(None);
        }
        if self.read.is_none() {
            let (spool, offset, n) = (self.spool.clone(), self.offset, left.min(DRAIN_CHUNK));
            self.read = Some(tokio::task::spawn_blocking(move || spool.read_range(offset, n)));
        }
        let read = self.read.as_mut().expect("a read in flight");
        let joined = match Pin::new(read).poll(cx) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(joined) => joined,
        };
        self.read = None;
        let data = match joined {
            Ok(Ok(data)) if !data.is_empty() => data,
            Ok(Ok(_)) => return Poll::Ready(Some(Err(std::io::Error::other("the spool ended early")))),
            Ok(Err(e)) => return Poll::Ready(Some(Err(e))),
            Err(e) => return Poll::Ready(Some(Err(std::io::Error::other(e)))),
        };
        self.offset += data.len() as u64;
        self.progress();
        Poll::Ready(Some(Ok(Frame::data(Bytes::from(data)))))
    }

    fn is_end_stream(&self) -> bool {
        self.offset == self.spool.len()
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.spool.len() - self.offset)
    }
}

fn reply(status: StatusCode) -> hyper::Response<Full<Bytes>> {
    let mut r = hyper::Response::new(Full::new(Bytes::new()));
    *r.status_mut() = status;
    // A refused request is worth retrying once a worker, a queue slot or spool room is free.
    if status == StatusCode::SERVICE_UNAVAILABLE {
        r.headers_mut()
            .insert("retry-after", hyper::header::HeaderValue::from_static("1"));
    }
    r
}

/// Accept a WebSocket upgrade (RFC 6455 4.2) with 101 and serve the connection on its own task,
/// which keeps `slot` until it ends. Any other request is 426.
fn upgrade(
    ctx: Arc<Ctx>,
    slot: Arc<OwnedSemaphorePermit>,
    mut req: hyper::Request<Incoming>,
) -> hyper::Response<Full<Bytes>> {
    let headers = req.headers();
    // Whether header `name` lists `token`, ignoring case.
    let lists = |name: &str, token: &str| {
        headers.get_all(name).iter().any(|v| {
            v.to_str()
                .is_ok_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(token)))
        })
    };
    // The key is 16 bytes in base64.
    let key = headers.get("sec-websocket-key").filter(|k| k.len() == 24);
    let valid = req.method() == Method::GET
        && req.version() >= Version::HTTP_11
        && lists("connection", "upgrade")
        && lists("upgrade", "websocket")
        && headers.get("sec-websocket-version").is_some_and(|v| v == "13");
    let accept = match key {
        Some(key) if valid => derive_accept_key(key.as_bytes()),
        _ => {
            let body = "this server speaks WebSocket only: send an upgrade request (RFC 6455)\n";
            let mut r = hyper::Response::new(Full::new(Bytes::from(body)));
            *r.status_mut() = StatusCode::UPGRADE_REQUIRED;
            r.headers_mut().insert("upgrade", "websocket".parse().unwrap());
            r.headers_mut().insert("sec-websocket-version", "13".parse().unwrap());
            return r;
        }
    };
    if !origin_allowed(req.headers(), &ctx.ws_origins) {
        let body = "this origin may not open a WebSocket here: the server allows it with `--ws-origin <origin>`\n";
        let mut r = hyper::Response::new(Full::new(Bytes::from(body)));
        *r.status_mut() = StatusCode::FORBIDDEN;
        return r;
    }
    let Some(request) = upgrade_request(&req) else {
        return reply(StatusCode::BAD_REQUEST);
    };
    let upgraded = hyper::upgrade::on(&mut req);
    tokio::spawn(async move {
        if let Ok(io) = upgraded.await {
            let config = WebSocketConfig::default()
                .max_message_size(Some(WS_MESSAGE))
                .max_frame_size(Some(WS_MESSAGE))
                .read_buffer_size(WS_BUFFER)
                .write_buffer_size(WS_BUFFER)
                .max_write_buffer_size(WS_WRITE_BUFFER);
            let ws = WebSocketStream::from_raw_socket(TokioIo::new(io), Role::Server, Some(config)).await;
            connection(ctx, ws, request).await;
        }
        drop(slot);
    });
    let mut r = hyper::Response::new(Full::new(Bytes::new()));
    *r.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let h = r.headers_mut();
    h.insert("upgrade", "websocket".parse().unwrap());
    h.insert("connection", "upgrade".parse().unwrap());
    h.insert("sec-websocket-accept", accept.parse().unwrap());
    r
}

/// What the connection's events see of its upgrade request; `None` if a header value is not
/// UTF-8, as for an HTTP request.
fn upgrade_request(req: &hyper::Request<Incoming>) -> Option<Arc<Upgrade>> {
    let mut headers = Vec::new();
    for (name, value) in req.headers() {
        // hyper lowercases names.
        headers.push((name.as_str().to_string(), value.to_str().ok()?.to_string()));
    }
    let target = req.uri().path_and_query().map_or("/", |p| p.as_str()).to_string();
    Some(Arc::new(Upgrade { target, headers }))
}

/// Whether a request's `Host` names this server, against DNS rebinding: a page on `evil.example`
/// whose name resolves to a local address sends `Host: evil.example`. Allowed are `localhost`,
/// `127.0.0.1`, `[::1]` (any port, any case) and the names in `extra`, which are lowercase. A
/// missing, repeated or non-UTF-8 `Host` is refused.
fn host_allowed(headers: &hyper::HeaderMap, extra: &[String]) -> bool {
    let mut hosts = headers.get_all("host").iter();
    let host = match (hosts.next(), hosts.next()) {
        (Some(h), None) => h,
        _ => return false,
    };
    let Ok(host) = host.to_str() else {
        return false;
    };
    let name = if host.starts_with('[') {
        host.split_once(']').and_then(|(n, rest)| match rest {
            "" => Some(&host[..=n.len()]),
            _ => rest.strip_prefix(':').filter(|p| port(p)).map(|_| &host[..=n.len()]),
        })
    } else {
        match host.split_once(':') {
            None => Some(host),
            Some((n, p)) => port(p).then_some(n),
        }
    };
    let Some(name) = name else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    ["localhost", "127.0.0.1", "[::1]"].contains(&name.as_str()) || extra.contains(&name)
}

fn port(p: &str) -> bool {
    !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())
}

/// Whether a WebSocket upgrade may proceed, against cross-site hijacking: a browser always sends
/// `Origin`, so a request without one is not from a web page. With one, it must name the host the
/// request was sent to (`http://H` or `https://H` for `Host: H`) or be listed in `allowed`.
fn origin_allowed(headers: &hyper::HeaderMap, allowed: &[String]) -> bool {
    let mut origins = headers.get_all("origin").iter();
    let origin = match (origins.next(), origins.next()) {
        (None, _) => return true,
        (Some(o), None) => o,
        _ => return false,
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    let host = headers.get("host").and_then(|h| h.to_str().ok());
    let same = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .zip(host)
        .is_some_and(|(o, h)| o.eq_ignore_ascii_case(h));
    same || allowed.iter().any(|a| a == origin)
}

/// What a run on the worker pool came back with: the frames to write, `None` if the run failed,
/// or the status it could not start with.
type Ran = Result<Option<Vec<WsFrame>>, StatusCode>;

/// Serve one WebSocket until it closes. Events (open, each message, close) wait in `queue` and
/// run one at a time, in order, each in a fresh sandbox on the worker pool; frames are read
/// meanwhile. An event waits for a worker as long as it takes (the queue bounds what waits). A
/// run's sends are written after it ends. A failed run closes with 1011 and drops the waiting
/// messages; the close event always comes last, once no more frames will be read.
async fn connection<S>(ctx: Arc<Ctx>, ws: WebSocketStream<S>, upgrade: Arc<Upgrade>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let conn = ctx.next_conn.fetch_add(1, Relaxed);
    let (mut sink, mut stream) = ws.split();
    let event = |kind, data| WsEvent {
        kind,
        conn,
        data,
        upgrade: upgrade.clone(),
    };
    let cost = |e: &WsEvent| e.data.len() + WS_EVENT_COST;
    let mut queue = VecDeque::from([event("open", vec![])]);
    let mut queued = WS_EVENT_COST;
    let mut running: Option<tokio::task::JoinHandle<Ran>> = None;
    // A close frame was sent or received: messages are no longer delivered and sends are `closed`.
    let mut closed = false;
    // No more frames will be read; the close event has been queued.
    let mut done = false;
    // When to close an idle connection, or, once `closed`, to stop waiting for the peer.
    let mut deadline = Instant::now() + ctx.ws_idle;
    // Drop the messages waiting, keeping the close event.
    macro_rules! drop_waiting {
        () => {{
            queue.retain(|e| e.kind == "close");
            queued = queue.iter().map(cost).sum();
        }};
    }
    // The connection is over: drop the messages waiting and queue the close event.
    macro_rules! end {
        () => {{
            if !done {
                (done, closed) = (true, true);
                drop_waiting!();
                queue.push_back(event("close", vec![]));
                queued += WS_EVENT_COST;
            }
        }};
    }
    // Messages are no longer delivered; the peer has `WS_WRITE` to finish the closing handshake.
    macro_rules! closing {
        () => {{
            closed = true;
            deadline = Instant::now() + WS_WRITE;
            drop_waiting!();
        }};
    }
    // The host closes with `code`, unless a close frame already went either way.
    macro_rules! close {
        ($code:expr) => {{
            if !closed {
                closing!();
                if !write(&mut sink, vec![WsFrame::Close($code)]).await {
                    end!();
                }
            }
        }};
    }
    loop {
        if running.is_none() {
            if let Some(e) = queue.pop_front() {
                queued -= cost(&e);
                let closed = closed || e.kind == "close";
                let ctx = ctx.clone();
                running = Some(tokio::spawn(async move {
                    let permit = ctx.workers.clone().acquire_owned().await;
                    let permit = permit.map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                    with_permit(ctx, permit, move |s, dirs| s.handle_ws(e, closed, dirs)).await
                }));
            }
        }
        if running.is_none() && done {
            return;
        }
        tokio::select! {
            ran = async { running.as_mut().unwrap().await }, if running.is_some() => {
                running = None;
                match ran.unwrap_or(Ok(None)) {
                    Ok(Some(frames)) if !closed => {
                        if frames.iter().any(|f| matches!(f, WsFrame::Close(_))) {
                            closing!();
                        }
                        if !write(&mut sink, frames).await {
                            end!();
                        }
                    }
                    Ok(Some(_)) => {}
                    // The cause is logged where the run failed.
                    Ok(None) | Err(_) => {
                        drop_waiting!();
                        close!(1011);
                    }
                }
            }
            frame = stream.next(), if !done => {
                if !closed {
                    deadline = Instant::now() + ctx.ws_idle;
                }
                let data = match frame {
                    Some(Ok(Message::Text(t))) => Some(("text", t.as_bytes().to_vec())),
                    Some(Ok(Message::Binary(b))) => Some(("binary", b.to_vec())),
                    // tungstenite answers pings and close frames itself.
                    Some(Ok(Message::Close(_))) => { closing!(); None }
                    Some(Ok(_)) => None,
                    Some(Err(WsError::Capacity(_))) => { close!(1009); None }
                    Some(Err(WsError::Utf8(_))) => { close!(1007); None }
                    // The peer is gone: there is no one to send a close to.
                    Some(Err(WsError::Protocol(ProtocolError::ResetWithoutClosingHandshake))) => { end!(); None }
                    Some(Err(WsError::Protocol(_))) => { close!(1002); None }
                    None | Some(Err(_)) => { end!(); None }
                };
                match data {
                    // Once closed, a message is not delivered.
                    Some(_) if closed => {}
                    Some((kind, data)) => {
                        let e = event(kind, data);
                        if !queue.is_empty() && queued + cost(&e) > WS_QUEUE {
                            close!(1008);
                        } else {
                            queued += cost(&e);
                            queue.push_back(e);
                        }
                    }
                    None => {}
                }
            }
            _ = tokio::time::sleep_until(deadline), if !done => {
                if closed {
                    // The peer did not finish the closing handshake: drop the socket.
                    end!();
                } else {
                    close!(1000);
                }
            }
        }
    }
}

/// Write `frames` in order within `WS_WRITE`; `false` if the connection failed or stalled.
async fn write<S>(sink: &mut S, frames: Vec<WsFrame>) -> bool
where
    S: futures_util::Sink<Message> + Unpin,
{
    let send = async {
        for f in frames {
            let m = match f {
                WsFrame::Text(s) => Message::text(s),
                WsFrame::Binary(b) => Message::binary(b),
                WsFrame::Close(code) => Message::Close(Some(CloseFrame {
                    code: code.into(),
                    reason: "".into(),
                })),
            };
            sink.feed(m).await.map_err(|_| ())?;
        }
        sink.flush().await.map_err(|_| ())
    };
    matches!(tokio::time::timeout(WS_WRITE, send).await, Ok(Ok(())))
}

#[cfg(test)]
mod tests {
    use super::{host_allowed, peer_ip};

    /// H64: no port, no zone; IPv6 in RFC 5952 form; IPv4-mapped IPv6 as IPv4.
    #[test]
    fn peer_forms() {
        for (addr, want) in [
            ("192.0.2.1:443", "192.0.2.1"),
            ("[::1]:80", "::1"),
            ("[::ffff:192.0.2.1]:80", "192.0.2.1"),
            ("[::FFFF:7F00:1]:80", "127.0.0.1"),
            ("[2001:DB8:0:0:0:0:0:1]:80", "2001:db8::1"),
            ("[2001:db8:0:0:1:0:0:1]:80", "2001:db8::1:0:0:1"),
            ("[fe80::1%7]:80", "fe80::1"),
            ("[::192.0.2.1]:80", "::c000:201"),
        ] {
            assert_eq!(peer_ip(addr.parse().unwrap()), want, "{addr}");
        }
    }

    fn allowed(host: Option<&str>, extra: &[&str]) -> bool {
        let mut h = hyper::HeaderMap::new();
        if let Some(host) = host {
            h.insert("host", host.parse().unwrap());
        }
        let extra: Vec<String> = extra.iter().map(|s| s.to_string()).collect();
        host_allowed(&h, &extra)
    }

    #[test]
    fn host_forms() {
        for ok in [
            "localhost",
            "LocalHost:8080",
            "127.0.0.1",
            "127.0.0.1:80",
            "[::1]",
            "[::1]:3000",
            "[::1]:0",
        ] {
            assert!(allowed(Some(ok), &[]), "{ok}");
        }
        for bad in [
            "evil.example",
            "evil.example:80",
            "localhost.evil.example",
            "localhost:",
            "localhost:x",
            "127.0.0.2",
            "[::2]",
            "[::1]x",
            "::1",
            "",
            "localhost:80:80",
        ] {
            assert!(!allowed(Some(bad), &[]), "{bad}");
        }
        assert!(!allowed(None, &[]));
        assert!(allowed(Some("App.Example:9"), &["app.example"]));
        assert!(allowed(Some("localhost"), &["app.example"]));
        assert!(!allowed(Some("evil.example"), &["app.example"]));
    }
}

#[cfg(test)]
mod pool_tests {
    use super::*;

    /// An idle thread leaves the list and exits; the next job starts a new thread.
    #[test]
    fn idle_threads_exit_and_are_replaced() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let permits = Arc::new(Semaphore::new(1));
        let pool = Pool {
            idle_for: Duration::from_millis(100),
            ..Pool::default()
        };
        for round in 0..3 {
            let (done, out) = mpsc::channel();
            let permit = rt.block_on(permits.clone().acquire_owned()).unwrap();
            pool.run(
                Box::new(move || done.send(std::thread::current().id()).unwrap()),
                permit,
            )
            .unwrap();
            let thread = out.recv().unwrap();
            std::thread::sleep(Duration::from_millis(400));
            assert!(
                pool.idle.lock().unwrap().is_empty(),
                "round {round}: {thread:?} still listed"
            );
            assert_eq!(permits.available_permits(), 1);
        }
        assert_eq!(pool.next.load(Relaxed), 3);
    }

    /// Jobs handed over back to back, each as the previous thread's timeout falls due, all run.
    #[test]
    fn a_job_racing_the_timeout_is_not_lost() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let permits = Arc::new(Semaphore::new(1));
        let pool = Pool {
            idle_for: Duration::from_millis(20),
            ..Pool::default()
        };
        for i in 0..200u64 {
            let (done, out) = mpsc::channel();
            let permit = rt.block_on(permits.clone().acquire_owned()).unwrap();
            pool.run(Box::new(move || done.send(i).unwrap()), permit).unwrap();
            assert_eq!(out.recv_timeout(Duration::from_secs(5)).unwrap(), i);
            std::thread::sleep(Duration::from_micros(19_000 + (i % 3) * 1_000));
        }
    }
}
