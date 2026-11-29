//! A server check without joining (spec 6.2 *Connection check*): `net
//! check [HOST]` in the console, `ocw-desktop --check-server [HOST]` on the
//! command line. One line per check, with the time it took and a plain
//! verdict:
//!
//! - **join info**: `GET https://HOST/join.json` – its world and version,
//!   and the links the other checks use;
//! - **game server (UDP/QUIC)**: a real handshake with the join info's
//!   certificate fingerprint, then a close that says it was only a check
//!   (no hello: the server makes no rider and does not count it);
//! - **game server (UDP/WebTransport)**: the browsers' way in, with the
//!   certificate hash;
//! - **voice signalling**: the LiveKit server's HTTPS answer (any HTTP
//!   status, a 401 without a token too, means it is reachable);
//! - **voice media (UDP)**: not testable without joining a call.
//!
//! Each check waits at most [`CHECK_TIMEOUT`]; the join info comes first
//! (the others need its links), the rest run in parallel, so a check takes
//! under 10 s. No answer to a handshake says plainly that the UDP port
//! seems blocked on the way.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use ocw_client::public::{self, JoinInfo};
use ocw_protocol::join::{JoinLink, LinkTransport};
use ocw_server::net::{ClientOptions, LinkStatus, NetClient, ServerTrust};

/// How long each check waits.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// What to check: a join info URL, or a join link without one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Info(String),
    Link(String),
}

/// `HOST` (→ `https://HOST/join.json`), a join info URL, a join link; empty:
/// `default` (the public server's join info).
pub fn target(arg: &str, default: &str) -> Target {
    let a = arg.trim();
    if a.is_empty() || a == "public" {
        Target::Info(default.to_owned())
    } else if a.starts_with("ocw://") || (a.starts_with("https://") && a.contains("cert-hash=")) {
        Target::Link(a.to_owned())
    } else if a.starts_with("https://") {
        Target::Info(a.to_owned())
    } else {
        Target::Info(format!("https://{}/join.json", a.trim_end_matches('/')))
    }
}

/// GET a URL as text within a time.
pub type FetchText = Box<dyn Fn(&str, Duration) -> Result<String, String> + Send + Sync>;
/// Whether an HTTPS URL answers at all: its status.
pub type Answers = Box<dyn Fn(&str, Duration) -> Result<u16, String> + Send + Sync>;

/// What the checks need from outside (tests put in their own).
pub struct Checker {
    /// GET a URL as text (the join info).
    pub fetch: FetchText,
    /// Whether an HTTPS URL answers at all (any status): the voice server.
    pub answers: Answers,
    pub timeout: Duration,
}

impl Default for Checker {
    fn default() -> Self {
        Self {
            fetch: Box::new(|url, t| {
                https(url, t).and_then(|(status, body)| {
                    if status == 200 {
                        Ok(body)
                    } else {
                        Err(format!("HTTP {status}"))
                    }
                })
            }),
            answers: Box::new(|url, t| https(url, t).map(|(s, _)| s)),
            timeout: CHECK_TIMEOUT,
        }
    }
}

/// GET `url`: the status and up to 64 kB of the body; any HTTP status is
/// an answer, `Err` is no answer (DNS, TCP, TLS, time).
fn https(url: &str, timeout: Duration) -> Result<(u16, String), String> {
    use std::io::Read;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .user_agent(concat!("OpenCyclingWorld/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let resp = agent
        .get(url)
        .header("Cache-Control", "no-store")
        .call()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let mut text = String::new();
    let _ = resp
        .into_body()
        .into_reader()
        .take(public::MAX_JOIN_INFO_BYTES)
        .read_to_string(&mut text);
    Ok((status, text))
}

/// One check's line: `[  123 ms] game server (UDP/QUIC 203.0.113.7:47800): ok …`.
fn line(name: &str, took: Duration, verdict: &str) -> String {
    format!("net check: {name}: {verdict} [{} ms]", took.as_millis())
}

/// Waits for a handshake on `c` (no hello sent), then closes it as a check.
fn handshake(c: NetClient, timeout: Duration) -> Result<(), LinkStatus> {
    let start = Instant::now();
    loop {
        match c.status() {
            LinkStatus::Connected { .. } => {
                c.close_check();
                return Ok(());
            }
            LinkStatus::Closed(r) => return Err(LinkStatus::Closed(r)),
            LinkStatus::Connecting if start.elapsed() >= timeout => {
                drop(c);
                return Err(LinkStatus::Connecting);
            }
            LinkStatus::Connecting => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// The verdict of a handshake check.
fn handshake_verdict(r: Result<(), LinkStatus>, port: u16, timeout: Duration) -> String {
    match r {
        Ok(()) => "ok: the handshake was answered (closed again without joining)".into(),
        Err(LinkStatus::Connecting) => format!(
            "no answer in {} s – UDP {port} seems blocked on your network (firewall / VPN?), or the server is down",
            timeout.as_secs()
        ),
        Err(LinkStatus::Closed(r)) if ocw_client::reconnect::is_certificate_error(&r) => format!(
            "the server answered, but its certificate is not the one expected ({r}): the join info or link is out of date"
        ),
        Err(LinkStatus::Closed(r)) => format!("failed: {r}"),
        Err(LinkStatus::Connected { .. }) => unreachable!(),
    }
}

/// The QUIC check of a join link.
fn quic_check(link: &JoinLink, timeout: Duration) -> String {
    let start = Instant::now();
    let (addr, name) = match ocw_server::net::resolve(&link.server_spec()) {
        Ok(a) => a,
        Err(e) => {
            return line(
                &format!("game server (UDP/QUIC {})", link.server_spec()),
                start.elapsed(),
                &format!("the address does not resolve: {e}"),
            );
        }
    };
    let what = format!(
        "game server (UDP/QUIC {addr}, {})",
        if addr.is_ipv4() { "IPv4" } else { "IPv6" }
    );
    let trust = match &link.cert {
        Some(c) => match ocw_server::net::tls::parse_fingerprint(c) {
            Ok(fp) => ServerTrust::Pinned(fp),
            Err(e) => return line(&what, start.elapsed(), &format!("bad fingerprint: {e}")),
        },
        None if addr.ip().is_loopback() => ServerTrust::InsecureLoopback,
        None => {
            return line(
                &what,
                start.elapsed(),
                "no certificate fingerprint to check it with",
            );
        }
    };
    let verdict = match NetClient::connect(addr, &name, &trust, ClientOptions::default()) {
        Ok(c) => handshake_verdict(handshake(c, timeout), addr.port(), timeout),
        Err(e) => format!("cannot open a UDP socket: {e}"),
    };
    line(&what, start.elapsed(), &verdict)
}

/// The WebTransport check: `url` (`https://HOST:PORT`) with `hashes`.
fn web_check(url: &str, hashes: &[String], timeout: Duration) -> String {
    let start = Instant::now();
    let what = format!("game server (UDP/WebTransport {url})");
    let Some(hash) = hashes.first() else {
        return line(
            &what,
            start.elapsed(),
            "no certificate hash in the join info",
        );
    };
    let trust = match ocw_server::net::tls::parse_fingerprint(hash) {
        Ok(fp) => ServerTrust::Pinned(fp),
        Err(e) => return line(&what, start.elapsed(), &format!("bad hash: {e}")),
    };
    let port = ocw_server::net::webtransport::resolve_url(url)
        .map(|(_, a)| a.port())
        .unwrap_or(ocw_server::net::webtransport::DEFAULT_PORT);
    let verdict = match NetClient::connect_web(url, &trust, ClientOptions::default()) {
        Ok(c) => handshake_verdict(handshake(c, timeout), port, timeout),
        Err(e) => format!("failed: {e}"),
    };
    line(&what, start.elapsed(), &verdict)
}

/// The voice server's signalling (`wss://HOST` → `https://HOST/`).
fn voice_check(voice: &str, checker: &Checker) -> String {
    let start = Instant::now();
    let url = voice
        .replacen("wss://", "https://", 1)
        .replacen("ws://", "http://", 1);
    let what = format!("voice signalling ({voice}, LiveKit)");
    let verdict = match (checker.answers)(&url, checker.timeout) {
        Ok(s) => format!(
            "ok: the voice server answers (HTTP {s}; a call needs a token from the game server)"
        ),
        Err(e) => format!("no answer: {e} – voice would not connect"),
    };
    line(&what, start.elapsed(), &verdict)
}

/// Runs the checks of `target`, sending each line as it is ready; the
/// last line is the summary. Returns whether everything answered.
pub fn run(target: &Target, checker: &Checker, out: &Sender<String>) -> bool {
    let say = |l: String| {
        let _ = out.send(l);
    };
    let started = Instant::now();
    let (link, web, voice) = match target {
        Target::Link(l) => match JoinLink::parse(l) {
            Ok(link) => {
                let web = (link.transport == LinkTransport::WebTransport).then(|| {
                    (
                        link.web_url(),
                        link.cert.clone().into_iter().collect::<Vec<_>>(),
                    )
                });
                (
                    Some(link).filter(|l| l.transport == LinkTransport::Quic),
                    web,
                    None,
                )
            }
            Err(e) => {
                say(format!("net check: not a join link: {e}"));
                return false;
            }
        },
        Target::Info(url) => {
            let t = Instant::now();
            match (checker.fetch)(url, checker.timeout).and_then(|t| JoinInfo::parse(&t)) {
                Ok(info) => {
                    say(line(
                        &format!("join info ({url})"),
                        t.elapsed(),
                        &format!(
                            "ok: {}",
                            info.world_spec()
                                .or(info.route.clone())
                                .unwrap_or_else(|| "a server without a world".into())
                        ),
                    ));
                    let link = JoinLink::parse(&info.link)
                        .ok()
                        .filter(|l| l.transport == LinkTransport::Quic);
                    let web = info
                        .webtransport
                        .clone()
                        .map(|w| (w, info.cert_hashes.clone()));
                    (link, web, info.voice.clone())
                }
                Err(e) => {
                    say(line(
                        &format!("join info ({url})"),
                        t.elapsed(),
                        &format!(
                            "failed: {e} – the server's web side does not answer (DNS, HTTPS)"
                        ),
                    ));
                    say(format!(
                        "net check: done in {} ms: the join info is needed for the other checks",
                        started.elapsed().as_millis()
                    ));
                    return false;
                }
            }
        }
    };
    // The rest in parallel.
    let (tx, rx): (Sender<String>, Receiver<String>) = channel();
    let mut n = 0;
    let timeout = checker.timeout;
    if let Some(link) = link {
        let tx = tx.clone();
        n += 1;
        std::thread::spawn(move || {
            let _ = tx.send(quic_check(&link, timeout));
        });
    }
    if let Some((url, hashes)) = web {
        let tx = tx.clone();
        n += 1;
        std::thread::spawn(move || {
            let _ = tx.send(web_check(&url, &hashes, timeout));
        });
    }
    let mut lines = Vec::new();
    if let Some(v) = &voice {
        lines.push(voice_check(v, checker));
        lines.push("net check: voice media (UDP 7882): not testable without joining a call".into());
    }
    drop(tx);
    for _ in 0..n {
        match rx.recv_timeout(timeout + Duration::from_secs(2)) {
            Ok(l) => lines.insert(0, l),
            Err(_) => break,
        }
    }
    let ok = lines
        .iter()
        .filter(|l| !l.contains("not testable"))
        .all(|l| l.contains(": ok"));
    for l in lines {
        say(l);
    }
    say(format!(
        "net check: done in {} ms: {}",
        started.elapsed().as_millis(),
        if ok {
            "everything answered"
        } else {
            "something did not answer (see above)"
        }
    ));
    ok
}

/// `ocw-desktop --check-server [HOST]`: the checks on the terminal; the
/// exit code says whether everything answered.
pub fn cli(arg: &str, default: &str) -> i32 {
    let (tx, rx) = channel();
    let target = target(arg, default);
    let handle = std::thread::spawn(move || run(&target, &Checker::default(), &tx));
    for l in rx {
        println!("{} {l}", now_hms());
    }
    if handle.join().unwrap_or(false) { 0 } else { 1 }
}

/// The wall clock (UTC) as HH:MM:SS.
pub fn now_hms() -> String {
    let s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (_, _, _, h, m, sec) = ocw_core::timestamp::civil(s);
    format!("{h:02}:{m:02}:{sec:02}Z")
}

/// The console command `net check [HOST]` / `net.check [HOST]`: the
/// checks in the background, their lines to the console as they come.
pub mod console {
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, channel};

    use bevy::prelude::*;
    use clap::{Arg, Command};
    use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};

    #[derive(Resource)]
    struct Running(Mutex<Receiver<String>>);

    pub fn build(app: &mut App) {
        let about = "Check the game and voice servers without joining (join info, UDP/QUIC and WebTransport handshakes, voice): HOST, a join info URL or link; default the public server";
        app.add_systems(Update, pump)
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new("net.check").about(about).arg(Arg::new("host")),
                |world, m| {
                    start(
                        world,
                        m.get_one::<String>("host").map_or("", String::as_str),
                    )
                },
            ))
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new("net")
                    .about("Network: `net check [HOST]` checks a server without joining")
                    .arg(Arg::new("what").required(true).value_parser(["check"]))
                    .arg(Arg::new("host")),
                |world, m| {
                    start(
                        world,
                        m.get_one::<String>("host").map_or("", String::as_str),
                    )
                },
            ));
    }

    fn start(world: &mut World, host: &str) -> Result<String, String> {
        if world.contains_resource::<Running>() {
            return Err("net check: already checking".into());
        }
        let default = crate::ride::public::url(world)
            .unwrap_or_else(|| ocw_client::public::PUBLIC_JOIN_INFO.to_owned());
        // `net check` while joined: the server of this ride.
        let host = if host.is_empty() {
            world
                .get_resource::<crate::reconnect::Rejoin>()
                .and_then(|r| r.link.as_ref().map(|l| l.to_link()))
                .unwrap_or_default()
        } else {
            host.to_owned()
        };
        let target = super::target(&host, &default);
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("ocw-net-check".into())
            .spawn(move || {
                super::run(&target, &super::Checker::default(), &tx);
            })
            .map_err(|e| format!("net check: cannot start: {e}"))?;
        world.insert_resource(Running(Mutex::new(rx)));
        Ok("net check: checking (at most 10 s) …".into())
    }

    fn pump(world: &mut World) {
        let Some(r) = world.get_resource::<Running>() else {
            return;
        };
        let (lines, done) = {
            let rx = r.0.lock().expect("not poisoned");
            let mut lines = Vec::new();
            let done = loop {
                match rx.try_recv() {
                    Ok(l) => lines.push(l),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break false,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => break true,
                }
            };
            (lines, done)
        };
        for l in lines {
            info!("{l}");
            world
                .resource_mut::<ConsoleState>()
                .print(format!("{} {l}", super::now_hms()));
        }
        if done {
            world.remove_resource::<Running>();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use ocw_server::net::{NetServer, ServerIdentity, Transport};

    #[test]
    fn targets_are_read_plainly() {
        let d = "https://ride.example.org/join.json";
        assert_eq!(target("", d), Target::Info(d.into()));
        assert_eq!(target("public", d), Target::Info(d.into()));
        assert_eq!(
            target("ocw-server.example.net", d),
            Target::Info("https://ocw-server.example.net/join.json".into())
        );
        assert_eq!(
            target("https://h.example/x.json", d),
            Target::Info("https://h.example/x.json".into())
        );
        assert!(matches!(
            target("ocw://203.0.113.7?cert=ab", d),
            Target::Link(_)
        ));
    }

    /// A local server (QUIC and WebTransport) whose counters and riders
    /// the test reads after the checks.
    struct Local {
        quic: SocketAddr,
        web: SocketAddr,
        fp: String,
        web_hash: String,
        stop: Arc<AtomicBool>,
        counters: Arc<std::sync::Mutex<(u64, u64, u64, usize)>>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Local {
        fn start() -> Self {
            let id = ServerIdentity::self_signed().unwrap();
            let mut net = NetServer::bind("127.0.0.1:0".parse().unwrap(), &id).unwrap();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64;
            let web_id = ocw_server::net::WebIdentity::generate(now).unwrap();
            let web = net
                .listen_webtransport("127.0.0.1:0".parse().unwrap(), web_id, None)
                .unwrap();
            let (quic, fp) = (net.local_addr(), net.fingerprint().to_owned());
            let web_hash = net.web_cert_hash().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let counters = Arc::new(std::sync::Mutex::new((0, 0, 0, 0)));
            let (s, c) = (stop.clone(), counters.clone());
            let thread = std::thread::spawn(move || {
                let mut game =
                    ocw_server::GameServer::new(ocw_world::Route::test_loop(), Default::default());
                while !s.load(Ordering::SeqCst) {
                    net.pump(&mut game);
                    let out = game.tick();
                    net.broadcast(&game, &out);
                    let q = net.counters(Transport::Quic);
                    let w = net.counters(Transport::WebTransport);
                    *c.lock().unwrap() = (
                        q.connections + w.connections,
                        q.checks,
                        w.checks,
                        game.session().rider_count(),
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                net.shutdown();
            });
            Self {
                quic,
                web,
                fp,
                web_hash,
                stop,
                counters,
                thread: Some(thread),
            }
        }
    }

    impl Drop for Local {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn checker(info: String, timeout: Duration) -> Checker {
        Checker {
            fetch: Box::new(move |_, _| Ok(info.clone())),
            answers: Box::new(|url, _| {
                if url.starts_with("https://voice.example.org") {
                    Ok(401)
                } else {
                    Err("no route".into())
                }
            }),
            timeout,
        }
    }

    fn lines(target: &Target, c: &Checker) -> (bool, Vec<String>) {
        let (tx, rx) = channel();
        let ok = run(target, c, &tx);
        drop(tx);
        (ok, rx.iter().collect())
    }

    /// Spec 6.2 *Connection check*: against a local server everything
    /// answers; the server makes no rider and counts no connection.
    #[test]
    fn a_local_server_answers_every_check_and_counts_none() {
        let s = Local::start();
        let info = format!(
            r#"{{"join": "ocw://{}?cert={}&route=loop", "webtransport": "https://{}", "cert_hashes": ["{}"], "route": "loop", "voice": "wss://voice.example.org"}}"#,
            s.quic, s.fp, s.web, s.web_hash
        );
        let started = Instant::now();
        let (ok, l) = lines(
            &Target::Info("https://ride.example.org/join.json".into()),
            &checker(info, Duration::from_secs(5)),
        );
        assert!(ok, "{l:#?}");
        assert!(started.elapsed() < Duration::from_secs(10));
        let text = l.join("\n");
        assert!(
            text.contains("join info (https://ride.example.org/join.json): ok: loop"),
            "{text}"
        );
        assert!(text.contains("game server (UDP/QUIC 127.0.0.1:"), "{text}");
        assert!(text.contains("UDP/WebTransport"), "{text}");
        assert!(
            text.contains("voice signalling (wss://voice.example.org, LiveKit): ok"),
            "{text}"
        );
        assert!(text.contains("not testable without joining"), "{text}");
        std::thread::sleep(Duration::from_millis(300));
        let (connections, quic_checks, web_checks, riders) = *s.counters.lock().unwrap();
        assert_eq!((quic_checks, web_checks), (1, 1), "{text}");
        assert_eq!(connections, 0, "a check is no connection");
        assert_eq!(riders, 0, "and makes no rider");
    }

    /// Nothing on the UDP port: the plain "blocked" verdict; a wrong
    /// certificate: said as such.
    #[test]
    fn a_closed_port_and_a_wrong_certificate_are_said_plainly() {
        let s = Local::start();
        // A UDP port nobody answers on (bound, never read).
        let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        let (ok, l) = lines(
            &Target::Link(format!("ocw://127.0.0.1:{port}?cert={}", s.fp)),
            &checker(String::new(), Duration::from_secs(2)),
        );
        assert!(!ok);
        let text = l.join("\n");
        assert!(
            text.contains(&format!(
                "no answer in 2 s – UDP {port} seems blocked on your network"
            )),
            "{text}"
        );
        let wrong = "ab".repeat(32);
        let (ok, l) = lines(
            &Target::Link(format!("ocw://{}?cert={wrong}", s.quic)),
            &checker(String::new(), Duration::from_secs(2)),
        );
        assert!(!ok);
        let text = l.join("\n");
        assert!(
            text.contains("its certificate is not the one expected"),
            "{text}"
        );
        // A join info that does not come.
        let c = Checker {
            fetch: Box::new(|_, _| Err("failed to lookup address information".into())),
            ..checker(String::new(), Duration::from_secs(1))
        };
        let (ok, l) = lines(
            &Target::Info("https://ride.example.org/join.json".into()),
            &c,
        );
        assert!(!ok);
        assert!(
            l[0].contains("failed: failed to lookup address information"),
            "{l:?}"
        );
    }
}
