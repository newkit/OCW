//! The server side: QUIC endpoints feeding a [`GameServer`] – the native
//! one (ALPN `ocw/1`) and, for the browser app, a WebTransport one (HTTP/3,
//! [`super::webtransport`]). Both carry the same messages the same way:
//! one bidirectional stream of frames, datagrams for snapshots and samples.
//!
//! Networking runs on a small Tokio runtime owned by [`NetServer`]; the game
//! loop stays synchronous (one thread, fixed 50 Hz tick) and talks to the
//! connection tasks only through channels:
//!
//! ```text
//! connection task ──NetEvent──▶ NetServer::pump ──▶ GameServer::handle
//! connection task ◀──outbound── NetServer::broadcast ◀── GameServer::tick
//! ```

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use bytes::Bytes;
use quinn::{Connection, Endpoint, Incoming, VarInt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc as tmpsc;

use super::framing::{read_frame, write_frame};
use super::tls::WebIdentity;
use super::{ServerIdentity, close_code, server_unreliable, webtransport};
use crate::{ConnectionId, GameServer, MAIN_ROOM};

/// The games of a server's rooms as the network sees them (spec 6.2
/// *Rooms*): a single [`GameServer`] is a server with its room `main`
/// alone.
pub trait Games {
    /// The game of `room`; `None`: no such room (any more).
    fn game(&mut self, room: &str) -> Option<&mut GameServer>;
}

impl Games for GameServer {
    fn game(&mut self, room: &str) -> Option<&mut GameServer> {
        (room == MAIN_ROOM).then_some(self)
    }
}

impl Peer {
    fn id(&self) -> Option<ConnectionId> {
        self.bound.as_ref().map(|(_, id)| *id)
    }
}

/// How long a rider's connection may send no message before the server
/// drops the rider and closes the connection (spec 6.2 *Silent riders*;
/// `ocw-server --silence-timeout`): the transport's idle timeout, so a
/// network drop is ridden out exactly as long as before (spec 6.2
/// *Liveness*), while a page that died but whose browser keeps its
/// session alive with keep-alives no longer stays in the room. Live
/// clients send at least a heartbeat every
/// [`crate::wire::HEARTBEAT_EVERY_S`].
pub const SILENCE_TIMEOUT: Duration = super::tls::IDLE_TIMEOUT;

/// Whether a connection last heard at `heard` is silent at `now` under
/// `timeout` (`None`: the rule is off).
pub fn is_silent(
    heard: std::time::Instant,
    now: std::time::Instant,
    timeout: Option<Duration>,
) -> bool {
    timeout.is_some_and(|t| now.saturating_duration_since(heard) >= t)
}

/// The close reason of a connection dropped for silence.
pub fn silence_reason(timeout: Duration) -> String {
    format!("no messages for {} s", timeout.as_secs_f64().round())
}

/// Reliable messages waiting for one client: a client this far behind is
/// disconnected. (Snapshots do not wait here: [`SnapshotSlot`].)
const OUTBOUND_QUEUE: usize = 256;

/// How often a snapshot looks whether the one before it has left.
const DATAGRAMS_LEFT_POLL: Duration = Duration::from_millis(10);
/// How long a snapshot waits for the one before it (see [`OneAtATime`]):
/// longer than two probes.
const STUCK_FOR: Duration = Duration::from_secs(2);

/// The newest snapshot for one client (spec 6.2.1 T3, *latest wins*): the
/// parts of one server tick; a newer tick replaces what is still unsent,
/// so a stalled stream or a dead path never releases a burst of old
/// snapshots, and snapshots never wait behind reliable messages.
#[derive(Default)]
pub(crate) struct SnapshotSlot {
    parts: std::sync::Mutex<Vec<Vec<u8>>>,
    ready: tokio::sync::Notify,
    /// Snapshots replaced before they were sent.
    replaced: AtomicU64,
}

impl SnapshotSlot {
    /// Puts the snapshot (its parts) of a new tick in, replacing an
    /// unsent older one.
    pub(crate) fn put(&self, parts: Vec<Vec<u8>>) {
        if parts.is_empty() {
            return;
        }
        let mut slot = self.parts.lock().unwrap_or_else(|e| e.into_inner());
        if !slot.is_empty() {
            self.replaced.fetch_add(1, Ordering::Relaxed);
        }
        *slot = parts;
        drop(slot);
        self.ready.notify_one();
    }

    /// Snapshots replaced before they went out (a slow or stalled link).
    pub(crate) fn replaced(&self) -> u64 {
        self.replaced.load(Ordering::Relaxed)
    }

    /// Takes the snapshot, if there is one.
    fn try_take(&self) -> Option<Vec<Vec<u8>>> {
        let mut slot = self.parts.lock().unwrap_or_else(|e| e.into_inner());
        (!slot.is_empty()).then(|| std::mem::take(&mut *slot))
    }

    /// Waits for a snapshot and takes it.
    async fn take(&self) -> Vec<Vec<u8>> {
        loop {
            let parts = std::mem::take(&mut *self.parts.lock().unwrap_or_else(|e| e.into_inner()));
            if !parts.is_empty() {
                return parts;
            }
            self.ready.notified().await;
        }
    }
}

/// Hands one snapshot at a time to QUIC: the next one waits in its
/// [`SnapshotSlot`] until the datagrams before it have left – at once in a
/// normal ride. On a dead path one leaves with every probe
/// ([`super::probe`]), so after a drop the first one is about half a
/// second old, not the oldest of a full buffer (up to 4 s, spec 6.2 *After
/// a drop*).
struct OneAtATime {
    /// The space of the empty send buffer.
    empty: usize,
    /// Since when nothing has left.
    stuck: Option<std::time::Instant>,
}

impl OneAtATime {
    /// Whether the next snapshot still waits, with `space` in the send
    /// buffer. Only for [`STUCK_FOR`]: a path that is not probed any more
    /// (a peer that does not probe itself, after 10 s) would keep one
    /// snapshot until the end of the drop. There every snapshot goes to
    /// QUIC, whose small buffer drops the oldest.
    fn waits(&mut self, space: usize, now: std::time::Instant) -> bool {
        if space >= self.empty {
            self.stuck = None;
            return false;
        }
        let since = *self.stuck.get_or_insert(now);
        now.saturating_duration_since(since) < STUCK_FOR
    }
}

/// A client must open its stream (and say Hello) within this time: as
/// long as the clients wait for the `Welcome` (`ocw_client::join::
/// CONNECT_TIMEOUT_S`), so a slow cold start over the internet is not
/// cut off by one side only.
const STREAM_TIMEOUT: Duration = Duration::from_secs(20);

/// Which endpoint a client came through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Transport {
    /// Native QUIC (`ocw-desktop`, `ocw-bot`).
    Quic,
    /// WebTransport over HTTP/3 (the browser app, `ocw-bot` with https://).
    WebTransport,
}

impl Transport {
    pub fn name(self) -> &'static str {
        match self {
            Self::Quic => "QUIC",
            Self::WebTransport => "WebTransport",
        }
    }
}

/// A client's connection: a QUIC connection or a WebTransport session
/// (which prefixes its datagrams with the session id and closes with a
/// capsule).
#[derive(Clone)]
pub(crate) enum PeerConn {
    Quic(Connection),
    // Boxed: a session is much larger than a connection handle.
    Web(Box<web_transport_quinn::Session>),
}

impl PeerConn {
    pub(crate) fn transport(&self) -> Transport {
        match self {
            Self::Quic(_) => Transport::Quic,
            Self::Web(_) => Transport::WebTransport,
        }
    }

    /// The QUIC connection underneath.
    pub(crate) fn quic(&self) -> &Connection {
        match self {
            Self::Quic(c) => c,
            Self::Web(s) => s,
        }
    }

    pub(crate) fn remote_address(&self) -> SocketAddr {
        self.quic().remote_address()
    }

    pub(crate) fn close(&self, code: u32, reason: &[u8]) {
        match self {
            Self::Quic(c) => c.close(VarInt::from_u32(code), reason),
            Self::Web(s) => s.close(code, reason),
        }
    }

    /// Why the connection ended, if it did.
    pub(crate) fn close_reason(&self) -> Option<String> {
        match self {
            Self::Quic(c) => c.close_reason().map(|e| e.to_string()),
            Self::Web(s) => s.close_reason().map(|e| e.to_string()),
        }
    }

    /// The largest datagram payload the peer takes (`None`: no datagrams).
    pub(crate) fn max_datagram(&self) -> Option<usize> {
        match self {
            Self::Quic(c) => c.max_datagram_size(),
            Self::Web(s) => Some(s.max_datagram_size()).filter(|&m| m > 0),
        }
    }

    /// Sends one unreliable datagram if the peer takes one this size.
    pub(crate) fn try_datagram(&self, bytes: &[u8]) -> bool {
        if !self.max_datagram().is_some_and(|max| bytes.len() <= max) {
            return false;
        }
        let b = Bytes::copy_from_slice(bytes);
        match self {
            Self::Quic(c) => c.send_datagram(b).is_ok(),
            Self::Web(s) => s.send_datagram(b).is_ok(),
        }
    }

    pub(crate) async fn read_datagram(&self) -> Result<Bytes, String> {
        match self {
            Self::Quic(c) => c.read_datagram().await.map_err(|e| e.to_string()),
            Self::Web(s) => s.read_datagram().await.map_err(|e| e.to_string()),
        }
    }
}

/// What the connection tasks tell the game loop.
enum NetEvent {
    Connected {
        token: u64,
        conn: PeerConn,
        outbound: tmpsc::Sender<Vec<u8>>,
        snapshots: Arc<SnapshotSlot>,
    },
    Message {
        token: u64,
        bytes: Vec<u8>,
        datagram: bool,
    },
    Closed {
        token: u64,
        reason: String,
    },
}

struct Peer {
    /// The room and its connection, from the first message on (spec 6.2
    /// *Rooms*): `None` before it.
    bound: Option<(String, ConnectionId)>,
    conn: PeerConn,
    outbound: tmpsc::Sender<Vec<u8>>,
    snapshots: Arc<SnapshotSlot>,
    /// When its last message came (or it connected): the silence rule.
    heard: std::time::Instant,
}

/// Traffic of one endpoint since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EndpointCounters {
    /// Connections (sessions) that came up.
    pub connections: u64,
    /// Messages received (on the stream and as datagrams).
    pub messages_in: u64,
    /// Of those, datagrams.
    pub datagrams_in: u64,
    /// Connection checks (`net check`, spec 6.2 *Connection check*):
    /// handshakes that closed without a hello, not in `connections`.
    pub checks: u64,
    /// Riders dropped because their connection went silent (spec 6.2
    /// *Silent riders*).
    pub silent: u64,
}

/// The WebTransport endpoint (spec §14 Phase 10 B3).
struct WebEndpoint {
    endpoint: Endpoint,
    local_addr: SocketAddr,
    identity: WebIdentity,
    /// The next certificate, announced a day before it takes over (spec
    /// 11.5 *Join info*).
    next: Option<WebIdentity>,
    /// Where its certificate is kept (`--tls-dir`), for the rotation.
    dir: Option<PathBuf>,
}

/// What [`NetServer::rotate_web_cert`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebCertChange {
    /// The next certificate was made: pages should take its hash too.
    Announced { next: String },
    /// The certificate was renewed: new sessions get this one.
    Renewed { hash: String },
}

/// A listening game server endpoint.
pub struct NetServer {
    runtime: Option<tokio::runtime::Runtime>,
    endpoint: Endpoint,
    web: Option<WebEndpoint>,
    events_tx: mpsc::Sender<NetEvent>,
    events: mpsc::Receiver<NetEvent>,
    next_token: Arc<AtomicU64>,
    peers: HashMap<u64, Peer>,
    local_addr: SocketAddr,
    fingerprint: String,
    shutdown: Arc<AtomicBool>,
    quic_counters: EndpointCounters,
    web_counters: EndpointCounters,
    /// The accept path's health (see [`NetServer::health`]): when it was
    /// last reported and checked, and the self-check under way.
    health: Health,
    /// The silence rule's timeout ([`SILENCE_TIMEOUT`]; `None`: off).
    silence: Option<Duration>,
}

/// The accept path's health report (spec 6.2 *Connection check*; the
/// public server that stopped answering new handshakes while its riders rode on,
/// 2026-11-29): every [`HEALTH_REPORT`] a log line with each endpoint's
/// handshakes (accepted, refused, ignored – quinn's counters) and open
/// connections, and every [`SELF_CHECK`] a handshake of the server with
/// itself (closed as a connection check). A self-check that is answered
/// while riders outside get no answer puts the fault outside the process
/// (the network on the way); one that is not answered says the accept
/// path is stuck.
#[derive(Default)]
struct Health {
    reported: Option<std::time::Instant>,
    checked: Option<std::time::Instant>,
    last_accepted: u64,
    check: Option<mpsc::Receiver<Result<Duration, String>>>,
}

/// How often the accept path's counters are logged.
pub const HEALTH_REPORT: Duration = Duration::from_secs(60);
/// How often the server checks that it answers a new handshake.
pub const SELF_CHECK: Duration = Duration::from_secs(300);

impl NetServer {
    /// Binds the UDP socket and starts accepting connections.
    pub fn bind(addr: SocketAddr, identity: &ServerIdentity) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ocw-net")
            .enable_all()
            .build()
            .map_err(|e| format!("network runtime: {e}"))?;
        let config = identity.server_config()?;
        let endpoint = {
            let _rt = runtime.enter();
            Endpoint::server(config, addr).map_err(|e| format!("cannot listen on {addr}: {e}"))?
        };
        let local_addr = endpoint.local_addr().map_err(|e| e.to_string())?;
        let (events_tx, events) = mpsc::channel();
        let next_token = Arc::new(AtomicU64::new(1));
        runtime.spawn(accept_loop(
            endpoint.clone(),
            events_tx.clone(),
            next_token.clone(),
            Transport::Quic,
        ));
        Ok(Self {
            runtime: Some(runtime),
            endpoint,
            web: None,
            events_tx,
            events,
            next_token,
            peers: HashMap::new(),
            local_addr,
            fingerprint: identity.fingerprint(),
            shutdown: Arc::new(AtomicBool::new(false)),
            quic_counters: EndpointCounters::default(),
            web_counters: EndpointCounters::default(),
            health: Health::default(),
            silence: Some(SILENCE_TIMEOUT),
        })
    }

    /// The accept path's report and self-check, when due (called by
    /// [`NetServer::pump`]).
    fn health(&mut self) {
        let now = std::time::Instant::now();
        // The first report and self-check one period after the start.
        self.health.reported.get_or_insert(now);
        self.health.checked.get_or_insert(now);
        if let Some(rx) = &self.health.check
            && let Ok(r) = rx.try_recv()
        {
            match r {
                Ok(t) => tracing::info!(
                    ms = t.as_millis() as u64,
                    "net: self-check: the QUIC endpoint answered a new handshake"
                ),
                Err(e) => tracing::warn!(
                    error = %e,
                    "net: self-check FAILED: the QUIC endpoint did not answer a new handshake – the accept path is stuck"
                ),
            }
            self.health.check = None;
        }
        if self
            .health
            .reported
            .is_some_and(|t| now.duration_since(t) >= HEALTH_REPORT)
        {
            self.health.reported = Some(now);
            let q = self.endpoint.stats();
            tracing::info!(
                accepted = q.accepted_handshakes,
                new = q
                    .accepted_handshakes
                    .saturating_sub(self.health.last_accepted),
                refused = q.refused_handshakes,
                ignored = q.ignored_handshakes,
                open = self.endpoint.open_connections(),
                peers = self.peers.len(),
                checks = self.quic_counters.checks,
                snapshots_replaced = self.snapshots_replaced(),
                "net: QUIC endpoint"
            );
            self.health.last_accepted = q.accepted_handshakes;
            if let Some(w) = &self.web {
                let s = w.endpoint.stats();
                tracing::info!(
                    accepted = s.accepted_handshakes,
                    refused = s.refused_handshakes,
                    ignored = s.ignored_handshakes,
                    open = w.endpoint.open_connections(),
                    checks = self.web_counters.checks,
                    "net: WebTransport endpoint"
                );
            }
        }
        let due = self
            .health
            .checked
            .is_some_and(|t| now.duration_since(t) >= SELF_CHECK);
        if due && self.health.check.is_none() && self.runtime.is_some() {
            self.health.checked = Some(now);
            self.health.check = Some(self.self_check());
        }
    }

    /// Sets the silence rule's timeout (spec 6.2 *Silent riders*; `None`:
    /// off – riders then stay as long as their transport lives).
    pub fn set_silence_timeout(&mut self, timeout: Option<Duration>) {
        self.silence = timeout.filter(|t| !t.is_zero());
    }

    /// The silence rule's timeout (`None`: off).
    pub fn silence_timeout(&self) -> Option<Duration> {
        self.silence
    }

    /// [`NetServer::self_check`] now, waiting for its answer (tests, tools).
    pub fn self_check_now(&self) -> Result<Duration, String> {
        self.self_check()
            .recv_timeout(Duration::from_secs(7))
            .map_err(|_| "the self-check did not finish".to_string())?
    }

    /// A handshake with this server's own QUIC endpoint on a thread of its
    /// own (its own runtime, as any client): the time it took, or why not.
    fn self_check(&self) -> mpsc::Receiver<Result<Duration, String>> {
        let (tx, rx) = mpsc::channel();
        let mut addr = self.local_addr;
        if addr.ip().is_unspecified() {
            addr.set_ip(if addr.is_ipv4() {
                std::net::Ipv4Addr::LOCALHOST.into()
            } else {
                std::net::Ipv6Addr::LOCALHOST.into()
            });
        }
        let fp = self.fingerprint.clone();
        let _ = std::thread::Builder::new()
            .name("ocw-net-selfcheck".into())
            .spawn(move || {
                let start = std::time::Instant::now();
                let r = (|| {
                    let pin = super::tls::parse_fingerprint(&fp)?;
                    let c = super::NetClient::connect(
                        addr,
                        &addr.ip().to_string(),
                        &super::ServerTrust::Pinned(pin),
                        super::ClientOptions::default(),
                    )?;
                    while start.elapsed() < Duration::from_secs(5) {
                        match c.status() {
                            super::LinkStatus::Connected { .. } => {
                                c.close_check();
                                return Ok(start.elapsed());
                            }
                            super::LinkStatus::Closed(r) => return Err(r),
                            super::LinkStatus::Connecting => {
                                std::thread::sleep(Duration::from_millis(10))
                            }
                        }
                    }
                    Err("no answer within 5 s".to_string())
                })();
                let _ = tx.send(r);
            });
        rx
    }

    /// Also accepts browsers: a WebTransport endpoint on its own UDP
    /// address with the certificate browsers take by hash. `dir`: where
    /// the certificate is kept (renewed certificates are stored there
    /// too). Returns the bound address.
    pub fn listen_webtransport(
        &mut self,
        addr: SocketAddr,
        identity: WebIdentity,
        dir: Option<PathBuf>,
    ) -> Result<SocketAddr, String> {
        let rt = self.runtime.as_ref().ok_or("the server is shut down")?;
        let config = identity.server_config()?;
        let endpoint = {
            let _rt = rt.enter();
            Endpoint::server(config, addr)
                .map_err(|e| format!("cannot listen on {addr} (WebTransport): {e}"))?
        };
        let local_addr = endpoint.local_addr().map_err(|e| e.to_string())?;
        rt.spawn(accept_loop(
            endpoint.clone(),
            self.events_tx.clone(),
            self.next_token.clone(),
            Transport::WebTransport,
        ));
        // An announced next certificate kept from before a restart (newer
        // than the current one).
        let next = dir
            .as_deref()
            .and_then(|d| WebIdentity::load_next(d, crate::unix_now_ms() / 1000))
            .filter(|n| n.not_before_unix_s() > identity.not_before_unix_s());
        self.web = Some(WebEndpoint {
            endpoint,
            local_addr,
            identity,
            next,
            dir,
        });
        Ok(local_addr)
    }

    /// The bound address (with the actual port when bound to port 0).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// The WebTransport endpoint's address, if it listens.
    pub fn web_addr(&self) -> Option<SocketAddr> {
        self.web.as_ref().map(|w| w.local_addr)
    }

    /// SHA-256 of the WebTransport certificate (the page's `cert-hash`).
    pub fn web_cert_hash(&self) -> Option<String> {
        self.web.as_ref().map(|w| w.identity.cert_hash())
    }

    /// The hashes pages should accept: the current certificate's, then the
    /// announced next one's (spec 11.5 *Join info*).
    pub fn web_cert_hashes(&self) -> Vec<String> {
        self.web.as_ref().map_or_else(Vec::new, |w| {
            std::iter::once(&w.identity)
                .chain(w.next.as_ref())
                .map(WebIdentity::cert_hash)
                .collect()
        })
    }

    /// When the WebTransport certificate expires (Unix s).
    pub fn web_cert_not_after(&self) -> Option<i64> {
        self.web.as_ref().map(|w| w.identity.not_after_unix_s())
    }

    /// Renews the WebTransport certificate when it has less than two days
    /// left (call now and then, e.g. every minute). A day before, the next
    /// certificate is made and announced ([`Self::web_cert_hashes`]); at
    /// the renewal it takes over. New sessions get the new certificate,
    /// open ones go on.
    pub fn rotate_web_cert(&mut self, now_unix_s: i64) -> Result<Option<WebCertChange>, String> {
        let Some(web) = self.web.as_mut() else {
            return Ok(None);
        };
        if web.identity.needs_rotation(now_unix_s) {
            let identity = match web.next.take() {
                Some(next) if next.usable(now_unix_s) => next,
                _ => WebIdentity::generate(now_unix_s)?,
            };
            web.endpoint
                .set_server_config(Some(identity.server_config()?));
            if let Some(dir) = &web.dir {
                identity.store(dir)?;
                WebIdentity::remove_next(dir)?;
            }
            let hash = identity.cert_hash();
            web.identity = identity;
            return Ok(Some(WebCertChange::Renewed { hash }));
        }
        if web.next.is_none() && web.identity.needs_next(now_unix_s) {
            let next = WebIdentity::generate(now_unix_s)?;
            if let Some(dir) = &web.dir {
                next.store_next(dir)?;
            }
            let hash = next.cert_hash();
            web.next = Some(next);
            return Ok(Some(WebCertChange::Announced { next: hash }));
        }
        Ok(None)
    }

    /// SHA-256 fingerprint of the server certificate, for `--server-cert`.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Snapshots replaced by a newer one before they went out, over the
    /// open connections (spec 6.2.1 T3: latest wins on a slow link).
    pub fn snapshots_replaced(&self) -> u64 {
        self.peers.values().map(|p| p.snapshots.replaced()).sum()
    }

    /// Number of open connections.
    pub fn peer_count(&self) -> usize {
        self.peers.len()
    }

    /// Sample at low frequency, outside the measured simulation tick.
    pub fn traffic(&self) -> super::Traffic {
        super::Traffic::sample(self.peers.values().map(|p| &p.conn))
    }

    /// Open connections through one endpoint.
    pub fn peers_on(&self, transport: Transport) -> usize {
        self.peers
            .values()
            .filter(|p| p.conn.transport() == transport)
            .count()
    }

    /// Traffic of an endpoint since the start.
    pub fn counters(&self, transport: Transport) -> EndpointCounters {
        match transport {
            Transport::Quic => self.quic_counters,
            Transport::WebTransport => self.web_counters,
        }
    }

    /// A flag set on Ctrl-C / SIGINT (and SIGTERM on Unix), for the game loop
    /// to shut down gracefully.
    pub fn shutdown_on_signal(&self) -> Arc<AtomicBool> {
        let flag = self.shutdown.clone();
        if let Some(rt) = &self.runtime {
            let f = flag.clone();
            rt.spawn(async move {
                wait_for_signal().await;
                f.store(true, Ordering::SeqCst);
            });
        }
        flag
    }

    /// Delivers everything the connections received since the last call to
    /// `game` and sends its replies. Call once per tick, before
    /// [`GameServer::tick`].
    pub fn pump<G: Games + ?Sized>(&mut self, games: &mut G) {
        self.health();
        while let Ok(event) = self.events.try_recv() {
            match event {
                NetEvent::Connected {
                    token,
                    conn,
                    outbound,
                    snapshots,
                } => {
                    let transport = conn.transport();
                    tracing::info!(remote = %conn.remote_address(), transport = transport.name(), "client connected");
                    match transport {
                        Transport::Quic => self.quic_counters.connections += 1,
                        Transport::WebTransport => self.web_counters.connections += 1,
                    }
                    self.peers.insert(
                        token,
                        Peer {
                            bound: None,
                            conn,
                            outbound,
                            snapshots,
                            heard: std::time::Instant::now(),
                        },
                    );
                }
                NetEvent::Message {
                    token,
                    bytes,
                    datagram,
                } => {
                    let Some(peer) = self.peers.get_mut(&token) else {
                        continue;
                    };
                    peer.heard = std::time::Instant::now();
                    let c = match peer.conn.transport() {
                        Transport::Quic => &mut self.quic_counters,
                        Transport::WebTransport => &mut self.web_counters,
                    };
                    c.messages_in += 1;
                    c.datagrams_in += u64::from(datagram);
                    // The first message binds the connection to the room
                    // its Hello names (spec 6.2 *Rooms*); a room this
                    // server does not run is refused, and the client may
                    // send another Hello.
                    if peer.bound.is_none() {
                        let room = crate::hello_room(&bytes);
                        let Some(game) = games.game(&room) else {
                            tracing::info!(remote = %peer.conn.remote_address(), %room, "hello for a room this server does not run");
                            deliver_all(
                                peer,
                                vec![crate::reject_message(format!(
                                    "There is no ride \u{201c}{room}\u{201d} on this server (any more)."
                                ))],
                            );
                            continue;
                        };
                        let id = game.connect();
                        // Where the rider reached us: the voice URL in
                        // their grants (spec §7.1.1).
                        game.set_connection_addresses(
                            id,
                            peer.conn.quic().local_ip(),
                            peer.conn.remote_address(),
                        );
                        if crate::wire::hello_probes(&bytes) {
                            super::probe::peer_probes(peer.conn.quic());
                        }
                        tracing::info!(remote = %peer.conn.remote_address(), ?id, %room, "client bound to its room");
                        peer.bound = Some((room, id));
                    }
                    let Some((room, id)) = peer.bound.clone() else {
                        continue;
                    };
                    let Some(game) = games.game(&room) else {
                        continue;
                    };
                    game.set_connection_rtt(id, peer.conn.quic().rtt());
                    let replies = game.handle(id, &bytes);
                    deliver_all(peer, replies);
                    // A rejoin took over a lost connection's rider (spec
                    // 6.2 *Rejoin*): that connection goes at once instead
                    // of after its idle timeout.
                    for old in game.take_replaced() {
                        if let Some(p) = self.peers.values().find(|p| p.id() == Some(old)) {
                            tracing::info!(remote = %p.conn.remote_address(), ?old, "closing the connection a rejoin replaced");
                            p.conn.close(close_code::NORMAL, b"replaced by a rejoin");
                        }
                    }
                }
                NetEvent::Closed { token, reason } => {
                    if let Some(peer) = self.peers.remove(&token) {
                        // A connection check (`net check`): not a client.
                        let check = reason
                            .contains(std::str::from_utf8(super::CHECK_REASON).expect("ascii"));
                        if check {
                            let c = match peer.conn.transport() {
                                Transport::Quic => &mut self.quic_counters,
                                Transport::WebTransport => &mut self.web_counters,
                            };
                            c.connections = c.connections.saturating_sub(1);
                            c.checks += 1;
                            tracing::info!(remote = %peer.conn.remote_address(), transport = peer.conn.transport().name(), "connection check (no join)");
                        } else {
                            tracing::info!(remote = %peer.conn.remote_address(), transport = peer.conn.transport().name(), %reason, "client disconnected");
                        }
                        if let Some((room, id)) = &peer.bound
                            && let Some(game) = games.game(room)
                        {
                            game.disconnect(*id);
                        }
                    }
                }
            }
        }
        self.drop_silent(games);
    }

    /// The silence rule (spec 6.2 *Silent riders*): a rider whose
    /// connection sent no message (input, ack, heartbeat – anything on its
    /// stream or as a datagram) for the silence timeout leaves the room and
    /// its connection is closed, whatever the transport's keep-alives do –
    /// a browser keeps a dead page's WebTransport session alive (an iPhone
    /// page that crashed in a ride stayed 8 minutes, 2026-12-20). Runs
    /// after the queued messages were delivered, so a game loop that
    /// stalled does not drop riders whose messages wait in the queue.
    fn drop_silent<G: Games + ?Sized>(&mut self, games: &mut G) {
        let Some(timeout) = self.silence else {
            return;
        };
        let now = std::time::Instant::now();
        let silent: Vec<u64> = self
            .peers
            .iter()
            .filter(|(_, p)| p.bound.is_some() && is_silent(p.heard, now, Some(timeout)))
            .map(|(t, _)| *t)
            .collect();
        let reason = silence_reason(timeout);
        // In the runtime: a WebTransport session sends its close capsule.
        let handle = self.runtime.as_ref().map(|r| r.handle().clone());
        let _rt = handle.as_ref().map(|h| h.enter());
        for token in silent {
            let Some(peer) = self.peers.remove(&token) else {
                continue;
            };
            match peer.conn.transport() {
                Transport::Quic => self.quic_counters.silent += 1,
                Transport::WebTransport => self.web_counters.silent += 1,
            }
            tracing::warn!(remote = %peer.conn.remote_address(), transport = peer.conn.transport().name(), silent_s = now.duration_since(peer.heard).as_secs_f64(), "client silent: dropping its rider and closing the connection");
            peer.conn.close(close_code::SILENT, reason.as_bytes());
            if let Some((room, id)) = &peer.bound
                && let Some(game) = games.game(room)
            {
                game.disconnect(*id);
            }
        }
    }

    /// Closes the connections of a room that ended (spec 6.2 *Rooms*),
    /// telling their clients `reason`.
    pub fn close_room(&mut self, room: &str, reason: &str) {
        for p in self.peers.values() {
            if p.bound.as_ref().is_some_and(|(r, _)| r == room) {
                p.conn.close(close_code::NORMAL, reason.as_bytes());
            }
        }
    }

    /// Sends the messages of one [`GameServer::tick`] to every client that
    /// has joined.
    pub fn broadcast(&mut self, game: &GameServer, messages: &[Vec<u8>]) {
        if messages.is_empty() {
            return;
        }
        let joined: std::collections::BTreeSet<ConnectionId> = game.connections().collect();
        for peer in self
            .peers
            .values()
            .filter(|p| p.id().is_some_and(|id| joined.contains(&id)))
        {
            deliver_all(peer, messages.to_vec());
        }
    }

    /// Sends the messages for single connections
    /// ([`GameServer::take_directed`]) to their clients; those for `keep`
    /// (a connection that is not a network peer: the host's own, spec
    /// §3.2.1 *Host a ride*) are returned instead.
    pub fn send_directed(
        &mut self,
        messages: Vec<(ConnectionId, Vec<u8>)>,
        keep: Option<ConnectionId>,
    ) -> Vec<Vec<u8>> {
        let mut kept = Vec::new();
        // Each connection's messages together (the parts of a snapshot
        // are one tick's, spec 6.2.1 T3), in their order.
        let mut by_conn: BTreeMap<ConnectionId, Vec<Vec<u8>>> = BTreeMap::new();
        for (conn, bytes) in messages {
            if Some(conn) == keep {
                kept.push(bytes);
            } else {
                by_conn.entry(conn).or_default().push(bytes);
            }
        }
        if by_conn.is_empty() {
            return kept;
        }
        // One pass over the peers, not a search for each connection.
        for peer in self.peers.values() {
            if let Some(list) = peer.id().and_then(|id| by_conn.remove(&id)) {
                deliver_all(peer, list);
            }
        }
        kept
    }

    /// Sends one message to the given connections (a world change goes to
    /// the riders of the ended session, a late answer to its asker).
    pub fn send_to(&mut self, conns: &[ConnectionId], bytes: &[u8]) {
        for peer in self
            .peers
            .values()
            .filter(|p| p.id().is_some_and(|id| conns.contains(&id)))
        {
            deliver_all(peer, vec![bytes.to_vec()]);
        }
    }

    /// Closes all connections ("server shutting down") and waits briefly
    /// for the clients to acknowledge.
    pub fn shutdown(mut self) {
        self.close();
    }

    fn close(&mut self) {
        let Some(rt) = self.runtime.take() else {
            return;
        };
        // WebTransport sessions first: their close capsule needs the runtime.
        {
            let _rt = rt.enter();
            for p in self.peers.values() {
                if let PeerConn::Web(s) = &p.conn {
                    s.close(close_code::NORMAL, b"server shutting down");
                }
            }
        }
        let mut endpoints = vec![self.endpoint.clone()];
        endpoints.extend(self.web.as_ref().map(|w| w.endpoint.clone()));
        rt.block_on(async move {
            // Let the capsules go out before the connections close.
            tokio::time::sleep(Duration::from_millis(20)).await;
            for e in &endpoints {
                e.close(
                    VarInt::from_u32(close_code::NORMAL),
                    b"server shutting down",
                );
            }
            for e in &endpoints {
                let _ = tokio::time::timeout(Duration::from_secs(1), e.wait_idle()).await;
            }
        });
        rt.shutdown_timeout(Duration::from_millis(500));
    }
}

impl Drop for NetServer {
    fn drop(&mut self) {
        self.close();
    }
}

/// Sends messages to a client: the reliable ones are queued in their
/// order (a full queue means the client cannot keep up: it is
/// disconnected rather than letting memory grow); the snapshots among
/// them (the parts of one tick) go to its [`SnapshotSlot`], replacing an
/// unsent older one (spec 6.2.1 T3).
fn deliver_all(peer: &Peer, messages: Vec<Vec<u8>>) {
    let mut snapshots = Vec::new();
    for bytes in messages {
        if server_unreliable(&bytes) {
            snapshots.push(bytes);
            continue;
        }
        match peer.outbound.try_send(bytes) {
            Ok(()) => {}
            Err(tmpsc::error::TrySendError::Full(_)) => {
                tracing::warn!(remote = %peer.conn.remote_address(), "client too slow, disconnecting");
                peer.conn.close(close_code::TOO_SLOW, b"too slow");
                return;
            }
            // The task ended; its Closed event follows.
            Err(tmpsc::error::TrySendError::Closed(_)) => {}
        }
    }
    peer.snapshots.put(snapshots);
}

async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = match signal(SignalKind::terminate()) {
            Ok(s) => s,
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn accept_loop(
    endpoint: Endpoint,
    events: mpsc::Sender<NetEvent>,
    next_token: Arc<AtomicU64>,
    transport: Transport,
) {
    while let Some(incoming) = endpoint.accept().await {
        let token = next_token.fetch_add(1, Ordering::Relaxed);
        // Every new handshake that reaches the process, in the log: when
        // riders get no answer, this says whether their packets arrive
        // (spec 6.2 *Connection check*, the public server of 2026-11-29).
        tracing::info!(remote = %incoming.remote_address(), transport = transport.name(), "net: handshake from a new client");
        match transport {
            Transport::Quic => tokio::spawn(serve(incoming, token, events.clone())),
            Transport::WebTransport => tokio::spawn(serve_web(incoming, token, events.clone())),
        };
    }
}

/// One native QUIC connection, from the handshake to its end.
async fn serve(incoming: Incoming, token: u64, events: mpsc::Sender<NetEvent>) {
    let remote = incoming.remote_address();
    let conn = match incoming.await {
        Ok(c) => c,
        Err(e) => {
            tracing::info!(%remote, %e, "handshake failed");
            return;
        }
    };
    let peer = PeerConn::Quic(conn.clone());
    let Some(out) = announce(&peer, token, &events) else {
        return;
    };
    let reason = match tokio::time::timeout(STREAM_TIMEOUT, conn.accept_bi()).await {
        Err(_) => {
            peer.close(close_code::PROTOCOL, b"no stream opened");
            "no stream opened".to_owned()
        }
        Ok(Err(e)) => e.to_string(),
        Ok(Ok((send, recv))) => run_peer(&peer, send, recv, token, &events, out).await,
    };
    // No-op if it is closed already.
    peer.close(close_code::NORMAL, b"");
    let _ = events.send(NetEvent::Closed { token, reason });
}

/// One WebTransport session: the QUIC handshake (ALPN h3), HTTP/3's
/// SETTINGS and the CONNECT request (only for [`webtransport::PATH`]),
/// then the same stream and datagrams as a native connection.
async fn serve_web(incoming: Incoming, token: u64, events: mpsc::Sender<NetEvent>) {
    let remote = incoming.remote_address();
    let conn = match incoming.await {
        Ok(c) => c,
        Err(e) => {
            tracing::info!(%remote, %e, "WebTransport handshake failed");
            return;
        }
    };
    let request = match tokio::time::timeout(
        STREAM_TIMEOUT,
        web_transport_quinn::Request::accept(conn.clone()),
    )
    .await
    {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            tracing::info!(%remote, %e, "no WebTransport session");
            conn.close(
                VarInt::from_u32(close_code::PROTOCOL),
                b"no WebTransport session",
            );
            return;
        }
        Err(_) => {
            conn.close(
                VarInt::from_u32(close_code::PROTOCOL),
                b"no CONNECT in time",
            );
            return;
        }
    };
    let path = request.url.path().to_owned();
    if !webtransport::accepts_path(&path) {
        tracing::info!(%remote, %path, "WebTransport session for an unknown path");
        let _ = request.reject(http_not_found()).await;
        return;
    }
    let session = match request.ok().await {
        Ok(s) => s,
        Err(e) => {
            tracing::info!(%remote, %e, "WebTransport session failed");
            return;
        }
    };
    let peer = PeerConn::Web(Box::new(session.clone()));
    let Some(out) = announce(&peer, token, &events) else {
        return;
    };
    let reason = match tokio::time::timeout(STREAM_TIMEOUT, session.accept_bi()).await {
        Err(_) => {
            peer.close(close_code::PROTOCOL, b"no stream opened");
            "no stream opened".to_owned()
        }
        Ok(Err(e)) => e.to_string(),
        Ok(Ok((send, recv))) => run_peer(&peer, send, recv, token, &events, out).await,
    };
    peer.close(close_code::NORMAL, b"");
    let _ = events.send(NetEvent::Closed { token, reason });
}

fn http_not_found() -> web_transport_quinn::http::StatusCode {
    web_transport_quinn::http::StatusCode::NOT_FOUND
}

/// What a connection's task sends: the reliable queue (and a sender into
/// it, for a snapshot too large for a datagram) and the snapshot slot.
struct Outbound {
    queue: tmpsc::Receiver<Vec<u8>>,
    to_stream: tmpsc::Sender<Vec<u8>>,
    snapshots: Arc<SnapshotSlot>,
}

/// Tells the game loop about a new connection; its outbound queue and
/// snapshot slot.
fn announce(peer: &PeerConn, token: u64, events: &mpsc::Sender<NetEvent>) -> Option<Outbound> {
    let (outbound, queue) = tmpsc::channel::<Vec<u8>>(OUTBOUND_QUEUE);
    let snapshots = Arc::new(SnapshotSlot::default());
    events
        .send(NetEvent::Connected {
            token,
            conn: peer.clone(),
            outbound: outbound.clone(),
            snapshots: snapshots.clone(),
        })
        .ok()?;
    Some(Outbound {
        queue,
        to_stream: outbound,
        snapshots,
    })
}

/// The stream's frames and the datagrams in, the outbound queue out, until
/// the connection ends; returns why.
async fn run_peer<S, R>(
    conn: &PeerConn,
    mut send: S,
    mut recv: R,
    token: u64,
    events: &mpsc::Sender<NetEvent>,
    out: Outbound,
) -> String
where
    S: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    let reader = async {
        loop {
            match read_frame(&mut recv).await {
                Ok(Some(bytes)) => {
                    let m = NetEvent::Message {
                        token,
                        bytes,
                        datagram: false,
                    };
                    if events.send(m).is_err() {
                        return "server stopped".to_owned();
                    }
                }
                Ok(None) => return "client closed its stream".to_owned(),
                // The connection ended (client quit, timeout): say why.
                Err(_) if conn.close_reason().is_some() => {
                    return conn.close_reason().unwrap_or_default();
                }
                Err(e) => {
                    conn.close(close_code::PROTOCOL, b"bad frame");
                    return format!("bad frame: {e}");
                }
            }
        }
    };
    let datagrams = async {
        loop {
            match conn.read_datagram().await {
                Ok(d) => {
                    let m = NetEvent::Message {
                        token,
                        bytes: d.to_vec(),
                        datagram: true,
                    };
                    if events.send(m).is_err() {
                        return "server stopped".to_owned();
                    }
                }
                Err(e) => return e,
            }
        }
    };
    let Outbound {
        mut queue,
        to_stream,
        snapshots,
    } = out;
    let writer = async {
        while let Some(bytes) = queue.recv().await {
            if let Err(e) = write_frame(&mut send, &bytes).await {
                return e.to_string();
            }
        }
        "server stopped".to_owned()
    };
    // The snapshots as datagrams, never behind the stream (spec 6.2.1 T3);
    // one too large for a datagram (an older client's full snapshot of a
    // big field, a peer without datagrams) goes on the stream, unless the
    // stream is full (then it is dropped: a newer one comes).
    // After a drop the first one out is then at most a probe old (6.2
    // *After a drop*), not the oldest of several seconds.
    let mut gate = OneAtATime {
        empty: conn.quic().datagram_send_buffer_space(),
        stuck: None,
    };
    let snapshot_writer = async {
        loop {
            let mut parts = snapshots.take().await;
            while gate.waits(
                conn.quic().datagram_send_buffer_space(),
                std::time::Instant::now(),
            ) && conn.close_reason().is_none()
            {
                tokio::time::sleep(DATAGRAMS_LEFT_POLL).await;
                parts = snapshots.try_take().unwrap_or(parts);
            }
            for bytes in parts {
                if !conn.try_datagram(&bytes) {
                    let _ = to_stream.try_send(bytes);
                }
            }
            if let Some(reason) = conn.close_reason() {
                return reason;
            }
        }
    };
    tokio::select! {
        r = reader => r,
        r = datagrams => r,
        r = writer => r,
        r = snapshot_writer => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Spec 6.2 *After a drop*: a snapshot waits for the one before it,
    /// but not on a path that lets nothing out any more.
    #[test]
    fn a_snapshot_waits_for_the_one_before_it_but_not_for_ever() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut gate = OneAtATime {
            empty: 8000,
            stuck: None,
        };
        assert!(!gate.waits(8000, at(0)), "a normal ride: at once");
        // A dead path with a probe every 0.4 s: always one at a time.
        for i in 0..50 {
            assert!(gate.waits(7500, at(400 * i + 10)));
            assert!(gate.waits(7500, at(400 * i + 390)));
            assert!(!gate.waits(8000, at(400 * i + 400)));
        }
        // Not probed any more: 2 s, then every snapshot goes to QUIC …
        assert!(gate.waits(7500, at(30_000)));
        assert!(gate.waits(7500, at(31_990)));
        assert!(!gate.waits(7500, at(32_000)));
        assert!(!gate.waits(900, at(39_000)));
        // … until its buffer was empty again.
        assert!(!gate.waits(8000, at(40_000)));
        assert!(gate.waits(7500, at(40_100)));
    }

    #[test]
    fn the_snapshot_slot_gives_the_newest_once() {
        let slot = SnapshotSlot::default();
        assert!(slot.try_take().is_none());
        slot.put(vec![vec![1]]);
        slot.put(vec![vec![2], vec![3]]);
        slot.put(Vec::new());
        assert_eq!(slot.try_take(), Some(vec![vec![2], vec![3]]));
        assert!(slot.try_take().is_none());
        assert_eq!(slot.replaced(), 1);
    }

    #[test]
    fn a_connection_is_silent_after_the_timeout_and_never_with_the_rule_off() {
        let heard = Instant::now();
        let t = Some(Duration::from_secs(30));
        assert!(!is_silent(heard, heard, t));
        assert!(!is_silent(heard, heard + Duration::from_millis(29_999), t));
        assert!(is_silent(heard, heard + Duration::from_secs(30), t));
        assert!(is_silent(heard, heard + Duration::from_secs(480), t));
        // Off: the 8 minutes of the ghost rider stay (the old behaviour).
        assert!(!is_silent(heard, heard + Duration::from_secs(480), None));
        // A clock that went back (a message stamped after `now`): heard.
        assert!(!is_silent(heard + Duration::from_secs(5), heard, t));
    }

    #[test]
    fn the_default_rides_out_what_the_transport_rides_out() {
        // Not shorter than the QUIC idle timeout: a network drop the
        // transport survives (spec 6.2 *Liveness*) keeps the rider.
        assert!(SILENCE_TIMEOUT >= super::super::tls::IDLE_TIMEOUT);
        // Live clients say "still here" well inside it.
        assert!(crate::wire::HEARTBEAT_EVERY_S * 3.0 <= SILENCE_TIMEOUT.as_secs_f64());
        assert_eq!(silence_reason(SILENCE_TIMEOUT), "no messages for 30 s");
    }
}
