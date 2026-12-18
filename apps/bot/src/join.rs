//! A server's join info (`https://HOST/join.json`, `…/join.json?room=ID`;
//! spec 11.5 *Join info*) as the bots read it: the server's QUIC link and
//! certificate, its room, and the streamed world it rides – the grid
//! version's root on the same site and where its riders start (spec 4.7.4
//! *The join of a grid world*). Only values of the expected form are
//! taken (the answer is untrusted). Anonymous: no sign-in, no room is
//! created.

use ocw_protocol::join::{JoinLink, LinkTransport};

/// What a bot needs of a join info.
#[derive(Debug, Clone, PartialEq)]
pub struct BotJoin {
    /// `HOST:PORT` (QUIC) or the WebTransport URL (`https://…`).
    pub server: String,
    /// The certificate's SHA-256 (hex).
    pub cert: Option<String>,
    /// The room (`?room=ID` of the join info's URL, or the link's).
    pub room: Option<String>,
    /// The grid version's root to stream the world from (`None`: a test
    /// route or a package – the bot rides only grids and route files).
    pub grid_root: Option<String>,
    /// Where the session's riders start (package metres).
    pub start: Option<[f64; 2]>,
    /// The join info's host (the grid's blocks come from the same site).
    pub host: Option<String>,
}

/// Reads the join info `json` fetched from `url`.
pub fn parse(json: &str, url: &str) -> Result<BotJoin, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("not JSON ({e})"))?;
    let obj = v.as_object().ok_or("not a join info object")?;
    let text = |k: &str| obj.get(k).and_then(|v| v.as_str()).map(str::trim);
    let hex64 = |s: &str| s.len() == 64 && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
    let room = query_value(url, "room");
    // The QUIC link first (the desktop's way in), else WebTransport.
    let link = match text("join").filter(|l| l.starts_with("ocw://")) {
        Some(l) => Some(JoinLink::parse(l)?),
        None => None,
    };
    let (server, cert) = match &link {
        Some(l) if l.transport == LinkTransport::Quic => (l.server_spec(), l.cert.clone()),
        _ => {
            let web = text("webtransport")
                .filter(|w| w.starts_with("https://"))
                .ok_or("no join link in it (neither join nor webtransport)")?;
            let hash = obj
                .get("cert_hashes")
                .and_then(|h| h.as_array())
                .and_then(|h| h.first())
                .and_then(|h| h.as_str())
                .filter(|h| hex64(h))
                .map(str::to_owned);
            (format!("{}/ocw/1", web.trim_end_matches('/')), hash)
        }
    };
    let world = text("world").filter(|w| {
        !w.is_empty()
            && w.len() <= 100
            && w.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "/_.-".contains(c))
    });
    let version = text("world_grid_version")
        .filter(|v| ocw_world::grid::root::check_version(v).is_ok())
        .map(str::to_owned);
    let zone = world.and_then(|w| {
        w.starts_with("grid/")
            .then(|| ocw_world::grid::world_id_zone(w))
            .flatten()
    });
    let grid_root = version.as_deref().and_then(|ver| {
        let manifest = text("world_manifest").filter(|m| m.starts_with("https://"));
        let base = match manifest {
            Some(m) if m.ends_with(&format!("/{ver}/root.json")) => m.to_owned(),
            _ => format!("{}/worlds/grid/{ver}/root.json", origin(url)?),
        };
        Some(match &zone {
            Some(z) => format!("{base}#{z}"),
            None => base,
        })
    });
    let start = obj
        .get("world_start")
        .and_then(|s| s.as_array())
        .and_then(|a| match a.as_slice() {
            [x, z] => Some([x.as_f64()?, z.as_f64()?]),
            _ => None,
        })
        .filter(|p| p.iter().all(|v| v.is_finite() && v.abs() < 1e7));
    Ok(BotJoin {
        server,
        cert,
        room: room.or_else(|| link.and_then(|l| l.room)),
        grid_root,
        start,
        host: host_of(url),
    })
}

/// `https://host[:port]` of a URL.
fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    (!authority.is_empty() && matches!(scheme, "https" | "http"))
        .then(|| format!("{scheme}://{authority}"))
}

/// The host (with a port other than 443) of a URL, for the download hosts.
fn host_of(url: &str) -> Option<String> {
    let o = origin(url)?;
    let a = o.split_once("://")?.1;
    Some(a.strip_suffix(":443").unwrap_or(a).to_owned())
}

/// The value of `key` in a URL's query (only `[A-Za-z0-9_.-]`).
fn query_value(url: &str, key: &str) -> Option<String> {
    let q = url.split_once('?')?.1.split('#').next()?;
    q.split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_owned())
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 100
                && v.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
        })
}

/// Fetches the join info at `url`: `https://`, or `http://` to a test
/// server on the LAN (`ocw-server --join-http`; only the join info – a
/// world from the network comes over https from a known site).
pub fn fetch(url: &str) -> Result<BotJoin, String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(format!("{url}: not an http(s):// URL"));
    }
    let config = ocw_worldstore::http::HttpConfig::default();
    let agent = ocw_worldstore::http::agent(&config);
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("join info {url}: {e}"))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("join info {url}: HTTP status {status}"));
    }
    let mut body = String::new();
    resp.into_body()
        .into_reader()
        .take(1 << 20)
        .read_to_string(&mut body)
        .map_err(|e| format!("join info {url}: {e}"))?;
    parse(&body, url)
}

use std::io::Read as _;

#[cfg(test)]
mod tests {
    use super::*;

    const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn a_grid_servers_join_info() {
        let json = format!(
            r#"{{"join":"ocw://203.0.113.7:47800?cert={CERT}&world=grid%2F32n","webtransport":"https://203.0.113.7:47801",
            "cert_hashes":["{CERT}"],"world":"grid/32n","world_grid_version":"v2026-12-17",
            "world_start":[-1250,3400]}}"#
        );
        let j = parse(
            &json,
            "https://ocw-test.example.invalid/join.json?room=ride-42",
        )
        .unwrap();
        assert_eq!(j.server, "203.0.113.7:47800");
        assert_eq!(j.cert.as_deref(), Some(CERT));
        assert_eq!(j.room.as_deref(), Some("ride-42"));
        assert_eq!(
            j.grid_root.as_deref(),
            Some("https://ocw-test.example.invalid/worlds/grid/v2026-12-17/root.json#32N")
        );
        assert_eq!(j.start, Some([-1250.0, 3400.0]));
        assert_eq!(j.host.as_deref(), Some("ocw-test.example.invalid"));
    }

    #[test]
    fn webtransport_only_and_no_world() {
        let json = format!(
            r#"{{"webtransport":"https://203.0.113.7:47801","cert_hashes":["{CERT}"],"route":"loop"}}"#
        );
        let j = parse(&json, "https://example.invalid/join.json").unwrap();
        assert_eq!(j.server, "https://203.0.113.7:47801/ocw/1");
        assert_eq!(j.cert.as_deref(), Some(CERT));
        assert_eq!((j.grid_root, j.start, j.room), (None, None, None));
        assert!(parse("{}", "https://example.invalid/join.json").is_err());
        // A room value of another form is not taken.
        let j = parse(&json, "https://example.invalid/join.json?room=a%20b").unwrap();
        assert_eq!(j.room, None);
    }
}
