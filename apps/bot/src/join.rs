//! A server's join info (`https://HOST/join.json`, `…/join.json?room=ID`;
//! spec 11.5 *Join info*) as the bots read it: the server's QUIC link and
//! certificate, its room, and the streamed world it rides – the earth on
//! the same site (spec 4.7.5), or a per-region grid at the address the
//! server gives (4.7.4 *The join of a grid world*; until the last such
//! room is gone) – and where its riders start. Only values of the expected
//! form are taken (the answer is untrusted). Anonymous: no sign-in, no room is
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
    /// The address to stream the world from (`None`: a test route or a
    /// package – the bot rides only streamed worlds and route files).
    pub world: Option<String>,
    /// Where the session's riders start (package metres).
    pub start: Option<[f64; 2]>,
    /// The join info's host (the world's blocks come from the same site).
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
    let grid = version.as_deref().and_then(|ver| {
        let m =
            address(obj, "world_manifest").filter(|m| m.ends_with(&format!("/{ver}/root.json")))?;
        Some(match &zone {
            Some(z) => format!("{m}#{z}"),
            None => m,
        })
    });
    let world = earth(obj, url).or(grid);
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
        world,
        start,
        host: host_of(url),
    })
}

/// The earth a join info names, from its start place
/// (`ocw_client::public::JoinInfo::earth_root_url`, the same rule).
fn earth(obj: &serde_json::Map<String, serde_json::Value>, url: &str) -> Option<String> {
    let text = |k: &str| obj.get(k).and_then(|v| v.as_str()).map(str::trim);
    let version = text("earth_version").filter(|v| ocw_world::grid::root::check_version(v).is_ok());
    if version.is_none() && text("earth_root_sha256").is_none() {
        return None;
    }
    let root = match address(obj, "earth_root") {
        Some(r) => r,
        None => format!("{}/worlds/earth/root.json", origin(url)?),
    };
    let file = match version {
        Some(v) => format!("{}versions/{v}.json", root.strip_suffix("root.json")?),
        None => root,
    };
    let start = obj.get("start").and_then(|s| {
        let (lat, lon) = (s.get("lat")?.as_f64()?, s.get("lon")?.as_f64()?);
        (lat.abs() <= 90.0 && lon.abs() <= 180.0)
            .then(|| ocw_worldstore::stream::grid::start_suffix(lat, lon))
    });
    Some(file + &start.unwrap_or_default())
}

/// The address of a world a join info gives under `key`: `https://`, or
/// `http://` on this computer (a test site) –
/// `ocw_client::public::valid_manifest_url`, the same rule. Another one is
/// not followed, and said.
fn address(obj: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    let a = obj.get(key)?.as_str()?.trim();
    let url = ocw_worldstore::http::UrlParts::parse(a).ok();
    let ok = url.is_some_and(|u| u.scheme == "https" || (u.scheme == "http" && u.is_local()));
    if !ok {
        eprintln!(
            "join info: {key} {a:?} is not followed (https:// only, http:// only on this computer)"
        );
    }
    ok.then(|| a.to_owned())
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
        // Where that grid is the server says; none is guessed.
        assert_eq!(j.world, None);
        let named = json.replacen(
            '{',
            r#"{"world_manifest":"https://files.example.invalid/worlds/grid/v2026-12-17/root.json","#,
            1,
        );
        let named = parse(&named, "https://ocw-test.example.invalid/join.json").unwrap();
        assert_eq!(
            named.world.as_deref(),
            Some("https://files.example.invalid/worlds/grid/v2026-12-17/root.json#32N")
        );
        // A test site on this computer, no other http://.
        for (site, taken) in [
            ("http://127.0.0.1:8123", true),
            ("http://localhost:8123", true),
            ("http://203.0.113.9:8123", false),
            ("http://127.0.0.1.example.invalid", false),
        ] {
            let m = format!("{site}/worlds/grid/v2026-12-17/root.json");
            let json = json.replacen('{', &format!(r#"{{"world_manifest":"{m}","#), 1);
            let got = parse(&json, "http://127.0.0.1:8122/join.json")
                .unwrap()
                .world;
            assert_eq!(got, taken.then(|| format!("{m}#32N")));
        }
        assert_eq!(j.start, Some([-1250.0, 3400.0]));
        assert_eq!(j.host.as_deref(), Some("ocw-test.example.invalid"));
    }

    #[test]
    fn a_server_on_the_earth() {
        let json = format!(
            r#"{{"join":"ocw://203.0.113.7:47800?cert={CERT}","earth_version":"2026.12.21.3",
            "earth_root_sha256":"{CERT}","start":{{"lat":47.141,"lon":9.521}}}}"#
        );
        let url = "https://ocw-test.example.invalid/join.json";
        let world = |json: &str| parse(json, url).unwrap().world.unwrap();
        assert_eq!(
            world(&json),
            "https://ocw-test.example.invalid/worlds/earth/versions/2026.12.21.3.json#47.141000,9.521000"
        );
        let elsewhere = json.replacen(
            '{',
            r#"{"earth_root":"https://files.example.invalid/worlds/earth/root.json","#,
            1,
        );
        assert!(
            world(&elsewhere).starts_with("https://files.example.invalid/worlds/earth/versions/")
        );
        let here = json.replacen(
            '{',
            r#"{"earth_root":"http://127.0.0.1:8123/worlds/earth/root.json","#,
            1,
        );
        assert!(world(&here).starts_with("http://127.0.0.1:8123/worlds/earth/versions/"));
        let by_hash = json.replace(r#""earth_version":"2026.12.21.3","#, "");
        assert!(world(&by_hash).contains("/worlds/earth/root.json#47"));
    }

    #[test]
    fn webtransport_only_and_no_world() {
        let json = format!(
            r#"{{"webtransport":"https://203.0.113.7:47801","cert_hashes":["{CERT}"],"route":"loop"}}"#
        );
        let j = parse(&json, "https://example.invalid/join.json").unwrap();
        assert_eq!(j.server, "https://203.0.113.7:47801/ocw/1");
        assert_eq!(j.cert.as_deref(), Some(CERT));
        assert_eq!((j.world, j.start, j.room), (None, None, None));
        assert!(parse("{}", "https://example.invalid/join.json").is_err());
        // A room value of another form is not taken.
        let j = parse(&json, "https://example.invalid/join.json?room=a%20b").unwrap();
        assert_eq!(j.room, None);
    }
}
