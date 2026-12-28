//! The client side: one connection to a game server – native QUIC, or
//! WebTransport like the browser app ([`NetClient::connect_web`]) – behind
//! the same "encoded messages in, encoded messages out" interface as the
//! in-process local server, so `ClientCore` runs unchanged on either.

use std::net::SocketAddr;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use quinn::{ConnectionError, Endpoint};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc as tmpsc;

use super::framing::{read_frame, write_frame};
use super::server::PeerConn;
use super::{ServerTrust, client_unreliable, close_code, webtransport};

pub use crate::wire::LinkStatus;

/// Client options (mostly for tests).
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// Accept datagrams from the server. Off: the server sends snapshots on
    /// the stream (the fallback for peers without datagram support).
    pub datagrams: bool,
    /// Tests: while set, the client reads nothing from the stream (a
    /// stalled stream, spec 6.2.1 T3); the datagrams go on.
    pub stall: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Tests: how much the server may send on the stream before the client
    /// read it (bytes; quinn's default otherwise): a small window stalls
    /// the server's stream soon when the client stops reading.
    pub stream_window: Option<u32>,
    /// "Still here" after this long without anything sent (spec 6.2
    /// *Silent riders*; default [`crate::wire::HEARTBEAT_EVERY_S`]): the
    /// server drops a connection that sends nothing for its silence
    /// timeout, so a client whose frames stall (a long load, a hidden
    /// window) keeps its rider. `None`: never (tests: a page that died
    /// while its transport lives on).
    pub heartbeat: Option<Duration>,
    /// Ask a silent path at a steady pace whether it is back (spec 6.2
    /// *After a drop*, [`super::probe`]). Off (tests): as the apps
    /// up to 0.2.16.
    pub probe_silent_path: bool,
}

impl ClientOptions {
    /// Puts the options into a client's transport settings.
    fn apply(&self, config: &mut quinn::ClientConfig) {
        if self.stream_window.is_none() && self.probe_silent_path {
            return;
        }
        let mut t = super::tls::transport_config(self.datagrams);
        if let Some(w) = self.stream_window {
            t.stream_receive_window(w.into());
        }
        if !self.probe_silent_path {
            t.congestion_controller_factory(Arc::new(quinn::congestion::CubicConfig::default()));
        }
        config.transport_config(Arc::new(t));
    }
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            datagrams: true,
            stall: None,
            stream_window: None,
            heartbeat: Some(Duration::from_secs_f64(crate::wire::HEARTBEAT_EVERY_S)),
            probe_silent_path: true,
        }
    }
}

struct Shared {
    status: LinkStatus,
    conn: Option<PeerConn>,
}

/// A connection to a remote game server.
pub struct NetClient {
    to_server: tmpsc::UnboundedSender<Vec<u8>>,
    from_server: mpsc::Receiver<Vec<u8>>,
    shared: Arc<Mutex<Shared>>,
    endpoint: Endpoint,
    runtime: Option<tokio::runtime::Runtime>,
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("ocw-net-client")
        .enable_all()
        .build()
        .map_err(|e| format!("network runtime: {e}"))
}

fn client_endpoint(addr: SocketAddr) -> Result<Endpoint, String> {
    let bind: SocketAddr = if addr.is_ipv6() {
        "[::]:0".parse().expect("valid")
    } else {
        "0.0.0.0:0".parse().expect("valid")
    };
    Endpoint::client(bind).map_err(|e| format!("cannot open a UDP socket: {e}"))
}

impl NetClient {
    /// Starts connecting to `addr` in the background; messages sent before
    /// the connection is up are queued. `server_name` is the TLS name (SNI).
    pub fn connect(
        addr: SocketAddr,
        server_name: &str,
        trust: &ServerTrust,
        options: ClientOptions,
    ) -> Result<Self, String> {
        let mut config = trust.client_config(addr, options.datagrams)?;
        options.apply(&mut config);
        let runtime = runtime()?;
        // Quinn spawns its drivers on the current runtime.
        let _rt = runtime.enter();
        let endpoint = client_endpoint(addr)?;
        // rustls wants a DNS name or an IP; anything else falls back to the IP.
        let name = if rustls::pki_types::ServerName::try_from(server_name).is_ok() {
            server_name.to_owned()
        } else {
            addr.ip().to_string()
        };
        let connecting = endpoint
            .connect_with(config, addr, &name)
            .map_err(|e| format!("cannot connect to {addr}: {e}"))?;
        drop(_rt);
        Ok(Self::start(endpoint, runtime, options, async move {
            connecting
                .await
                .map(PeerConn::Quic)
                .map_err(|e| describe(&e, true))
        }))
    }

    /// Connects over WebTransport, as the browser app does (spec §14
    /// Phase 10 B3): `url` is `https://HOST[:PORT][/ocw/1]` (default port
    /// [`webtransport::DEFAULT_PORT`]); `trust` pins the certificate by its
    /// SHA-256 – the browsers' `serverCertificateHashes`.
    pub fn connect_web(
        url: &str,
        trust: &ServerTrust,
        options: ClientOptions,
    ) -> Result<Self, String> {
        let (url, addr) = webtransport::resolve_url(url)?;
        let mut config = trust.client_config_for(addr, options.datagrams, webtransport::ALPN)?;
        options.apply(&mut config);
        let runtime = runtime()?;
        let _rt = runtime.enter();
        let endpoint = client_endpoint(addr)?;
        drop(_rt);
        let wt = web_transport_quinn::Client::new(endpoint.clone(), config);
        Ok(Self::start(endpoint, runtime, options, async move {
            wt.connect(url)
                .await
                .map(|s| PeerConn::Web(Box::new(s)))
                .map_err(|e| format!("cannot connect: {e}"))
        }))
    }

    /// The link task: waits for `connected`, then runs the connection.
    fn start(
        endpoint: Endpoint,
        runtime: tokio::runtime::Runtime,
        options: ClientOptions,
        connected: impl Future<Output = Result<PeerConn, String>> + Send + 'static,
    ) -> Self {
        let (to_server, out_rx) = tmpsc::unbounded_channel();
        let (in_tx, from_server) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Shared {
            status: LinkStatus::Connecting,
            conn: None,
        }));
        let s = shared.clone();
        runtime.spawn(async move {
            let reason = match connected.await {
                Ok(conn) => run(conn, options, out_rx, in_tx, &s).await,
                Err(e) => e,
            };
            tracing::warn!(%reason, "game server: disconnected");
            s.lock().expect("not poisoned").status = LinkStatus::Closed(reason);
        });
        Self {
            to_server,
            from_server,
            shared,
            endpoint,
            runtime: Some(runtime),
        }
    }

    /// Queues an encoded `ClientMessage`. Dropped once the link is closed.
    pub fn send(&self, bytes: Vec<u8>) {
        let _ = self.to_server.send(bytes);
    }

    /// The encoded `ServerMessage`s received since the last call.
    pub fn receive(&self) -> Vec<Vec<u8>> {
        self.from_server.try_iter().collect()
    }

    pub fn status(&self) -> LinkStatus {
        self.shared.lock().expect("not poisoned").status.clone()
    }

    /// The transport of the link, once connected.
    pub fn transport(&self) -> Option<super::Transport> {
        let s = self.shared.lock().expect("not poisoned");
        s.conn.as_ref().map(PeerConn::transport)
    }

    /// Smoothed round-trip time, once connected.
    pub fn rtt(&self) -> Option<Duration> {
        let s = self.shared.lock().expect("not poisoned");
        s.conn.as_ref().map(|c| c.quic().rtt())
    }

    /// Connection counters sampled by the native diagnostics recorder.
    pub fn traffic(&self) -> super::Traffic {
        let shared = self.shared.lock().expect("not poisoned");
        super::Traffic::sample(shared.conn.iter())
    }

    /// Closes the connection ("client quit") and waits briefly so the
    /// server hears it at once instead of after the idle timeout.
    pub fn close(mut self) {
        self.shut();
    }

    /// Ends the connection now, keeping the client (a rejoin's try that
    /// is given up, spec 6.2 *Rejoin*): nothing more is sent or received,
    /// and the status says `reason`.
    pub fn abort(&mut self, reason: &str) {
        self.shut();
        self.shared.lock().expect("not poisoned").status = LinkStatus::Closed(reason.to_owned());
    }

    /// Closes a connection that only checked the server (`net check`,
    /// spec 6.2 *Connection check*): no hello was sent, and the close says
    /// so, so the server does not count it as a connection.
    pub fn close_check(mut self) {
        self.shut_with(super::close_code::CHECK, super::CHECK_REASON);
    }

    fn shut(&mut self) {
        self.shut_with(close_code::NORMAL, b"client quit");
    }

    fn shut_with(&mut self, code: u32, reason: &[u8]) {
        let Some(rt) = self.runtime.take() else {
            return;
        };
        if let Some(c) = self.shared.lock().expect("not poisoned").conn.take() {
            // In the runtime: a WebTransport session sends its close capsule.
            let _rt = rt.enter();
            c.close(code, reason);
        }
        let endpoint = self.endpoint.clone();
        rt.block_on(async move {
            let _ = tokio::time::timeout(Duration::from_millis(300), endpoint.wait_idle()).await;
        });
        rt.shutdown_timeout(Duration::from_millis(200));
    }
}

impl Drop for NetClient {
    fn drop(&mut self) {
        self.shut();
    }
}

/// A connection error in words for the HUD.
fn describe(e: &ConnectionError, handshake: bool) -> String {
    match e {
        ConnectionError::ApplicationClosed(c) => {
            let reason = String::from_utf8_lossy(&c.reason);
            if reason.is_empty() {
                "the server closed the connection".into()
            } else {
                format!("the server closed the connection: {reason}")
            }
        }
        ConnectionError::TimedOut if handshake => "no answer from the server".into(),
        ConnectionError::TimedOut => "connection timed out".into(),
        ConnectionError::LocallyClosed => "connection closed".into(),
        e if handshake => format!("cannot connect: {e}"),
        e => format!("connection lost: {e}"),
    }
}

/// Why a connection ended, in words.
fn lost(conn: &PeerConn, fallback: String) -> String {
    match conn {
        PeerConn::Quic(c) => c.close_reason().map(|e| describe(&e, false)),
        PeerConn::Web(s) => s.close_reason().map(|e| match e {
            web_transport_quinn::SessionError::ConnectionError(e) => describe(&e, false),
            web_transport_quinn::SessionError::WebTransportError(
                web_transport_quinn::WebTransportError::Closed(_, reason),
            ) if !reason.is_empty() => format!("the server closed the connection: {reason}"),
            e => format!("connection lost: {e}"),
        }),
    }
    .unwrap_or(fallback)
}

async fn run(
    conn: PeerConn,
    options: ClientOptions,
    out_rx: tmpsc::UnboundedReceiver<Vec<u8>>,
    in_tx: mpsc::Sender<Vec<u8>>,
    shared: &Mutex<Shared>,
) -> String {
    {
        let mut s = shared.lock().expect("not poisoned");
        s.status = LinkStatus::Connected {
            datagrams: options.datagrams && conn.max_datagram().is_some(),
        };
        s.conn = Some(conn.clone());
    }
    tracing::info!(remote = %conn.remote_address(), transport = conn.transport().name(), "game server: connected");
    match &conn {
        PeerConn::Quic(c) => match c.open_bi().await {
            Ok((send, recv)) => pump(&conn, send, recv, &options, out_rx, in_tx).await,
            Err(e) => describe(&e, false),
        },
        PeerConn::Web(s) => match s.open_bi().await {
            Ok((send, recv)) => pump(&conn, send, recv, &options, out_rx, in_tx).await,
            Err(e) => lost(&conn, format!("cannot open the stream: {e}")),
        },
    }
}

async fn pump<S, R>(
    conn: &PeerConn,
    mut send: S,
    mut recv: R,
    options: &ClientOptions,
    mut out_rx: tmpsc::UnboundedReceiver<Vec<u8>>,
    in_tx: mpsc::Sender<Vec<u8>>,
) -> String
where
    S: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    // Until the server has answered on the stream (Welcome or Reject),
    // everything goes on the stream, so no sample overtakes the Hello.
    let answered = std::sync::atomic::AtomicBool::new(false);
    let stall = &options.stall;
    let reader = async {
        loop {
            while stall
                .as_ref()
                .is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed))
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            match read_frame(&mut recv).await {
                Ok(Some(bytes)) => {
                    let first = !answered.swap(true, std::sync::atomic::Ordering::Relaxed);
                    if first && crate::wire::welcome_probes(&bytes) {
                        super::probe::peer_probes(conn.quic());
                    }
                    if in_tx.send(bytes).is_err() {
                        return "client stopped".to_owned();
                    }
                }
                Ok(None) => return lost(conn, "the server closed the stream".into()),
                Err(e) => return lost(conn, format!("bad frame from the server: {e}")),
            }
        }
    };
    let datagrams = async {
        loop {
            match conn.read_datagram().await {
                Ok(d) => {
                    if in_tx.send(d.to_vec()).is_err() {
                        return "client stopped".to_owned();
                    }
                }
                Err(e) => return lost(conn, e),
            }
        }
    };
    let writer = async {
        // Nothing went out yet: no heartbeat before the Hello.
        let mut sent_any = false;
        loop {
            let next = match options.heartbeat.filter(|_| sent_any) {
                Some(every) => tokio::time::timeout(every, out_rx.recv()).await.ok(),
                None => Some(out_rx.recv().await),
            };
            let bytes = match next {
                Some(Some(bytes)) if !sent_any && options.probe_silent_path => {
                    crate::wire::hello_that_probes(bytes)
                }
                Some(Some(bytes)) => bytes,
                // The NetClient was dropped.
                Some(None) => break,
                // Quiet for `every`: "still here" (spec 6.2 *Silent riders*).
                None => crate::wire::heartbeat_message(),
            };
            sent_any = true;
            if answered.load(std::sync::atomic::Ordering::Relaxed)
                && client_unreliable(&bytes)
                && conn.try_datagram(&bytes)
            {
                continue;
            }
            if let Err(e) = write_frame(&mut send, &bytes).await {
                return lost(conn, e.to_string());
            }
        }
        // The NetClient was dropped.
        "connection closed".to_owned()
    };
    tokio::select! {
        r = reader => r,
        r = datagrams => r,
        r = writer => r,
    }
}
