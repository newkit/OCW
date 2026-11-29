//! `net check [URL]` in the browser (spec 6.2 *Connection check*): the
//! checks a page can make without joining – the join info (`fetch`), the
//! game server's WebTransport handshake with its certificate hash (closed
//! again as a check: no rider, not counted) and the voice server's HTTPS
//! answer – one line each in the console and the page's log. The native
//! app's `net check` also tries UDP/QUIC; a browser cannot.
//!
//! The pure part (the target and the lines) is here and tested natively;
//! the browser part is wasm32 only.

/// Each check waits this long (ms).
pub const CHECK_TIMEOUT_MS: i32 = 5000;

/// The join info URL a `net check ARG` means: a host → its
/// `https://HOST/join.json`, an https URL as it is, nothing → `default`.
pub fn info_url(arg: &str, default: Option<&str>) -> Option<String> {
    let a = arg.trim();
    if a.is_empty() || a == "public" {
        return default.map(str::to_owned);
    }
    Some(if a.starts_with("https://") {
        a.to_owned()
    } else {
        format!("https://{}/join.json", a.trim_end_matches('/'))
    })
}

/// A check's line.
pub fn line(name: &str, ms: f64, verdict: &str) -> String {
    format!("net check: {name}: {verdict} [{ms:.0} ms]")
}

/// Lines waiting for the console (the checks run in promises).
pub static LINES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn say(l: String) {
    bevy::log::info!("{l}");
    LINES.lock().expect("not poisoned").push(l);
}

#[cfg(target_arch = "wasm32")]
pub use web::start;

#[cfg(target_arch = "wasm32")]
mod web {
    use super::{CHECK_TIMEOUT_MS, line, say};
    use crate::netconn::{self, ConnOptions, NetEvent};

    fn now_ms() -> f64 {
        crate::webtransport::wall_ms()
    }

    /// Starts the checks of `url` (a join info URL).
    pub fn start(url: String) {
        wasm_bindgen_futures::spawn_local(async move {
            let t = now_ms();
            let info = crate::browser::fetch_text(&url)
                .await
                .and_then(|t| ocw_client::public::JoinInfo::parse(&t));
            let info = match info {
                Ok(i) => {
                    say(line(
                        &format!("join info ({url})"),
                        now_ms() - t,
                        &format!(
                            "ok: {}",
                            i.world_spec()
                                .or(i.route.clone())
                                .unwrap_or_else(|| "a server without a world".into())
                        ),
                    ));
                    i
                }
                Err(e) => {
                    say(line(
                        &format!("join info ({url})"),
                        now_ms() - t,
                        &format!("failed: {e}"),
                    ));
                    say("net check: done: the join info is needed for the other checks".into());
                    return;
                }
            };
            if let Some(voice) = info.voice.clone() {
                wasm_bindgen_futures::spawn_local(voice_check(voice));
            }
            say("net check: game server (UDP/QUIC): not testable in a browser (the desktop app's net check tries it)".into());
            let Some(wt) = info.webtransport.clone() else {
                say("net check: game server (UDP/WebTransport): the join info names none".into());
                return;
            };
            let url = match crate::server_url(&wt) {
                Ok(u) => u,
                Err(e) => {
                    say(format!(
                        "net check: game server (UDP/WebTransport {wt}): {e}"
                    ));
                    return;
                }
            };
            let hashes = info
                .cert_hashes
                .iter()
                .filter_map(|h| ocw_world::manifest::Hex::<32>::parse(h).ok())
                .map(|h| h.0)
                .collect();
            let t = now_ms();
            let name = format!("game server (UDP/WebTransport {wt})");
            let done = std::rc::Rc::new(std::cell::Cell::new(false));
            let d = done.clone();
            let n = name.clone();
            let id = std::rc::Rc::new(std::cell::Cell::new(None::<u32>));
            let idc = id.clone();
            let conn = netconn::open(
                ConnOptions {
                    url,
                    hashes,
                    datagrams: true,
                    rtt: false,
                    game: true,
                },
                move |ev| {
                    if d.get() {
                        return;
                    }
                    let verdict = match ev {
                        NetEvent::Connected { .. } => {
                            if let Some(i) = idc.get() {
                                netconn::close(
                                    i,
                                    3, /* ocw_server::net::close_code::CHECK */
                                    "connection check",
                                );
                            }
                            "ok: the handshake was answered (closed again without joining)"
                                .to_owned()
                        }
                        NetEvent::Failed { error, .. } => format!(
                            "failed: {error} (a wrong certificate hash, or UDP blocked on your network)"
                        ),
                        NetEvent::Closed { reason, .. } => format!("closed: {reason}"),
                        _ => return,
                    };
                    d.set(true);
                    say(line(&n, now_ms() - t, &verdict));
                },
            );
            id.set(Some(conn));
            crate::browser::sleep(CHECK_TIMEOUT_MS).await;
            if !done.get() {
                done.set(true);
                netconn::close(conn, 0, "");
                say(line(
                    &name,
                    now_ms() - t,
                    &format!(
                        "no answer in {} s – UDP seems blocked on your network (firewall / VPN?), or the server is down",
                        CHECK_TIMEOUT_MS / 1000
                    ),
                ));
            }
        });
    }

    /// The voice server answers HTTPS at all (an opaque `no-cors` answer
    /// counts: the browser cannot read it, but it came).
    async fn voice_check(voice: String) {
        use wasm_bindgen::JsCast;
        use wasm_bindgen_futures::JsFuture;
        let url = voice
            .replacen("wss://", "https://", 1)
            .replacen("ws://", "http://", 1);
        let t = now_ms();
        let name = format!("voice signalling ({voice}, LiveKit)");
        let Some(w) = web_sys::window() else { return };
        let init = web_sys::RequestInit::new();
        init.set_mode(web_sys::RequestMode::NoCors);
        let Ok(req) = web_sys::Request::new_with_str_and_init(&url, &init) else {
            return;
        };
        let got = JsFuture::from(w.fetch_with_request(&req)).await;
        let verdict = match got.map(|r| r.dyn_into::<web_sys::Response>()) {
            Ok(Ok(_)) => "ok: the voice server answers".to_owned(),
            _ => "no answer – voice would not connect".to_owned(),
        };
        say(line(&name, now_ms() - t, &verdict));
        say("net check: voice media (UDP 7882): not testable without joining a call".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_url_is_read_plainly() {
        let d = Some("https://ride.example.org/join.json");
        assert_eq!(info_url("", d).as_deref(), d);
        assert_eq!(
            info_url("ocw-server.example.net", d).as_deref(),
            Some("https://ocw-server.example.net/join.json")
        );
        assert_eq!(info_url("", None), None);
        assert_eq!(
            line("join info", 12.3, "ok: loop"),
            "net check: join info: ok: loop [12 ms]"
        );
    }
}
