//! The page's configuration (spec §14 Phase 10 B8a): `config.json` next to
//! `index.html`, read by the page before the module starts and handed to
//! the app as `window.ocwConfig` (its text). It replaces the localhost
//! assumptions of the dev server for a hosted page:
//!
//! ```json
//! { "channel": "preview",
//!   "worlds": "worlds/",
//!   "server": "", "voice": "", "signin": "",
//!   "start": [ { "title": "…", "query": "route=hills" } ] }
//! ```
//!
//! - `worlds`: where worlds named by id are found (`world-builder publish`
//!   layout; a path relative to the page or an `https://` URL; default
//!   `worlds/`).
//! - `server`, `voice`, `signin`: the hosted game server (WebTransport),
//!   voice (LiveKit) and sign-in (§9.1). A key left out changes nothing (the
//!   dev server's pages); an **empty** value says this page has none: on a
//!   public page multiplayer (`?server=`) and voice are then off, with the
//!   note [`HOSTED_NOTE`] (the stage-1 preview on GitHub Pages).
//!   A `server` ending in `.json` is the public server's **join info**
//!   (spec 11.5 *Join info*, `https://ocw.newk.it/join.json`):
//!   index.html fetches it for `?together=1` before the module starts and
//!   puts the server's current WebTransport URL, certificate hashes and
//!   world into the query (`server=`, `cert-hash=`, `world=`), which the
//!   app reads as from a join link ([`PageConfig::join_info`]). A page
//!   whose configuration has no `server` key takes the built-in public
//!   server, [`ocw_client::public::PUBLIC_JOIN_INFO`] (the deploy server,
//!   spec 11.6 Q1; 11.5 *The public server as the default*); `""` is none.
//! - `routes`: the route library's `routes.json` (spec 2.7 Q1 (a), 10.04):
//!   an `https://` URL or a path relative to the page (its own origin;
//!   anything else is refused), `"off"` none. The page option `?routes=`
//!   wins over it, and a page without the key takes the built-in default
//!   (the files site; on localhost `routes/routes.json` beside the page):
//!   [`PageConfig::library_url`].
//! - `materials`: the folder of the material library's texture set
//!   (`ocw-assets materials web`, spec 4.6; relative to the page or an
//!   `https://` URL). Without the key the page draws flat surfaces; the
//!   page option `?materials=` turns it off or picks sizes and format
//!   ([`crate::materials`]).
//! - `channel` (`dev`, `preview`) and `start` (the start page's rides) are
//!   the page's own (index.html); the app ignores them and unknown keys.
//!
//! Development pages (localhost, `crate::is_dev_host`) keep every option:
//! the page configuration only ever turns things off on public pages.

use ocw_client::public::{PUBLIC_ACCOUNT_SERVER, PUBLIC_JOIN_INFO};
use serde_json::Value;

/// What a public page without a hosted server says about multiplayer,
/// voice and sign-in.
pub const HOSTED_NOTE: &str = "coming in the hosted version";

/// The page's configuration (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PageConfig {
    /// `dev` (`make web`), `preview` (`make web-preview`), or empty.
    pub channel: String,
    /// The worlds' base (ends in `/`), `None`: the default
    /// (`crate::world::WORLDS_BASE`).
    pub worlds: Option<String>,
    /// The hosted game server, voice and sign-in; `Some("")`: none.
    pub server: Option<String>,
    pub voice: Option<String>,
    pub signin: Option<String>,
    /// The route library's `routes.json` (`off`: none), `None`: the default.
    pub routes: Option<String>,
    /// The material library's folder (ends in `/`), `None`: none.
    pub materials: Option<String>,
}

impl PageConfig {
    /// Parses `config.json`; an empty text is the empty configuration
    /// (a page without the file).
    pub fn parse(json: &str) -> Result<Self, String> {
        if json.trim().is_empty() {
            return Ok(Self::default());
        }
        let v: Value =
            serde_json::from_str(json).map_err(|e| format!("config.json: not JSON ({e})"))?;
        let obj = v
            .as_object()
            .ok_or("config.json: not a JSON object".to_string())?;
        let text = |key: &str| -> Result<Option<String>, String> {
            match obj.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.trim().to_string())),
                Some(other) => Err(format!("config.json: {key} must be a string, not {other}")),
            }
        };
        let worlds = match text("worlds")? {
            Some(w) if w.is_empty() => None,
            Some(w) => Some(folder("worlds", &w)?),
            None => None,
        };
        let materials = match text("materials")? {
            Some(m) if m.is_empty() => None,
            Some(m) => Some(folder("materials", &m)?),
            None => None,
        };
        let url = |key: &str| -> Result<Option<String>, String> {
            match text(key)? {
                Some(u)
                    if !u.is_empty() && !u.starts_with("https://") && !u.starts_with("wss://") =>
                {
                    Err(format!(
                        "config.json: {key} must be an https:// or wss:// URL (or empty)"
                    ))
                }
                // A page saved before 2026-12-17 names the old port 44433
                // (the sign-in's issuer too: `migrate_issuer`).
                other if key == "signin" => {
                    Ok(other.map(|u| ocw_client::public::migrate_issuer(&u)))
                }
                other => Ok(other.map(|u| ocw_worldstore::catalogue::drop_legacy_port(&u))),
            }
        };
        let routes = match text("routes")? {
            Some(r) if r.is_empty() => None,
            Some(r) => Some(routes_url(&r)?),
            None => None,
        };
        Ok(Self {
            routes,
            materials,
            channel: text("channel")?.unwrap_or_default(),
            worlds,
            server: url("server")?,
            voice: url("voice")?,
            signin: url("signin")?,
        })
    }

    /// The route library's URL for the page (spec 10.04): `?routes=` first
    /// (`query`), then this configuration's `routes`, then the default.
    pub fn library_url(&self, query: Option<&str>, dev_page: bool) -> Option<String> {
        crate::routes::library_url(query, self.routes.as_deref(), dev_page)
    }

    /// Whether this is the public preview's page (`channel: preview`).
    pub fn is_preview(&self) -> bool {
        self.channel == "preview"
    }

    /// The public server's join info URL, which index.html reads for
    /// `?together=1`: `server` ending in `.json`; without a `server` key the
    /// built-in [`PUBLIC_JOIN_INFO`]; none for `""` or a plain server URL.
    pub fn join_info(&self) -> Option<&str> {
        match self.server.as_deref() {
            None => Some(PUBLIC_JOIN_INFO),
            Some(s) => Some(s).filter(|s| s.starts_with("https://") && s.ends_with(".json")),
        }
    }

    /// The accounts server the page signs in at (spec 9.2 H3): `signin`;
    /// without the key the built-in [`PUBLIC_ACCOUNT_SERVER`] (as
    /// `server`); none for `""`. The page option `auth=` wins over it.
    pub fn account_server(&self) -> Option<&str> {
        match self.signin.as_deref() {
            None => Some(PUBLIC_ACCOUNT_SERVER),
            Some(s) => Some(s.trim_end_matches('/')).filter(|s| !s.is_empty()),
        }
    }

    /// Why multiplayer is off on this page (`None`: it is not): a public
    /// page whose configuration names no game server.
    pub fn multiplayer_off(&self, dev_page: bool) -> Option<String> {
        off(&self.server, dev_page).then(|| format!("multiplayer is {HOSTED_NOTE}"))
    }

    /// Why voice is off on this page (`None`: it is not).
    pub fn voice_off(&self, dev_page: bool) -> Option<String> {
        off(&self.voice, dev_page).then(|| format!("voice chat is {HOSTED_NOTE}"))
    }

    /// Why sign-in is off on this page (`None`: it is not): a public page
    /// whose `signin` is `""`.
    pub fn signin_off(&self, dev_page: bool) -> Option<String> {
        off(&self.signin, dev_page).then(|| format!("sign-in is {HOSTED_NOTE}"))
    }

    /// Applies the configuration to the page's options: the worlds' base,
    /// and on a public page without a server no `?server=` (with a
    /// warning); the voice note for the app.
    pub fn apply(
        &self,
        config: &mut crate::SessionConfig,
        dev_page: bool,
        warnings: &mut Vec<String>,
    ) {
        if let (Some(base), Some(w)) = (&self.worlds, config.world.as_mut()) {
            w.base = base.clone();
        }
        if let Some(why) = self.multiplayer_off(dev_page)
            && let Some(r) = config.remote.take()
        {
            warnings.push(format!("server={}: ignored ({why})", r.url));
        }
        config.voice_off = self.voice_off(dev_page);
        config.materials.base = self.materials.clone();
    }
}

/// `Some("")` on a public page.
fn off(value: &Option<String>, dev_page: bool) -> bool {
    !dev_page && value.as_deref().is_some_and(str::is_empty)
}

/// A route library URL: `off`, an `https://` URL or a path relative to
/// the page (its own origin) – no other scheme, no `//host`.
fn routes_url(r: &str) -> Result<String, String> {
    let ok = r == "off"
        || r.strip_prefix("https://")
            .is_some_and(|rest| !rest.is_empty())
        || (!r.contains(':') && !r.starts_with("//"));
    if ok {
        Ok(r.to_string())
    } else {
        Err(format!(
            "config.json: routes {r:?} must be an https:// URL or a path relative to the page"
        ))
    }
}

/// A folder (`key` names it): a relative path (no scheme, no `//`) or an
/// `https://` URL, ending in `/`.
fn folder(key: &str, w: &str) -> Result<String, String> {
    let ok = if let Some(rest) = w.strip_prefix("https://") {
        !rest.is_empty()
    } else {
        !w.contains("://") && !w.starts_with("//") && !w.contains(':')
    };
    if !ok {
        return Err(format!(
            "config.json: {key} {w:?} must be a path relative to the page or an https:// URL"
        ));
    }
    Ok(if w.ends_with('/') {
        w.to_string()
    } else {
        format!("{w}/")
    })
}

/// The page's `window.ocwConfig` (set by index.html from `config.json`):
/// the configuration and what was wrong with it (an unreadable file is
/// the empty configuration, with a warning).
#[cfg(target_arch = "wasm32")]
pub fn from_page() -> (PageConfig, Option<String>) {
    let text = web_sys::window()
        .and_then(|w| js_sys::Reflect::get(&w, &"ocwConfig".into()).ok())
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    match PageConfig::parse(&text) {
        Ok(c) => (c, None),
        Err(e) => (PageConfig::default(), Some(e)),
    }
}

#[cfg(test)]
mod tests {
    /// A page config saved before 2026-12-17 names the old port 44433; the
    /// links and the sign-in issuer lose it.
    #[test]
    fn an_old_config_with_the_port_44433_still_works() {
        let c = PageConfig::parse(
            r#"{"server": "https://ocw.newk.it:44433/join.json",
                "voice": "wss://ocw.newk.it:44433",
                "signin": "https://ocw.newk.it:44433/id"}"#,
        )
        .unwrap();
        assert_eq!(c.join_info(), Some("https://ocw.newk.it/join.json"));
        assert_eq!(c.voice.as_deref(), Some("wss://ocw.newk.it"));
        assert_eq!(c.signin.as_deref(), Some("https://ocw.newk.it/id"));
    }

    use super::*;

    const PREVIEW: &str = r#"{
        "channel": "preview",
        "worlds": "worlds",
        "server": "", "voice": "", "signin": "",
        "start": [{"title": "Hills", "query": "route=hills"}],
        "comment": "unknown keys are the page's"
    }"#;

    #[test]
    fn parses_the_preview_config() {
        let c = PageConfig::parse(PREVIEW).unwrap();
        assert!(c.is_preview());
        assert_eq!(c.worlds.as_deref(), Some("worlds/"));
        assert_eq!(c.server.as_deref(), Some(""));
        // A public page: all three off, with the note.
        assert_eq!(
            c.multiplayer_off(false).as_deref(),
            Some("multiplayer is coming in the hosted version")
        );
        assert!(c.voice_off(false).unwrap().contains(HOSTED_NOTE));
        assert!(c.signin_off(false).unwrap().contains(HOSTED_NOTE));
        // On localhost nothing is off.
        assert!(c.multiplayer_off(true).is_none() && c.voice_off(true).is_none());
    }

    /// The texture set's folder reaches the app's options; without the key
    /// the page has none.
    #[test]
    fn materials_key_names_the_texture_set() {
        let mut config = crate::SessionConfig::default();
        let c = PageConfig::parse(r#"{"materials": "materials"}"#).unwrap();
        c.apply(&mut config, false, &mut Vec::new());
        assert_eq!(config.materials.base.as_deref(), Some("materials/"));
        for none in ["{}", r#"{"materials": ""}"#] {
            PageConfig::parse(none)
                .unwrap()
                .apply(&mut config, false, &mut Vec::new());
            assert_eq!(config.materials.base, None);
        }
        assert!(PageConfig::parse(r#"{"materials": "http://x.example/m"}"#).is_err());
        assert!(PageConfig::parse(r#"{"materials": "//x.example/m"}"#).is_err());
    }

    #[test]
    fn routes_key_sets_the_library_and_the_query_wins() {
        let c = PageConfig::parse(r#"{"routes": "https://test.example/routes.json"}"#).unwrap();
        assert_eq!(
            c.library_url(None, false).as_deref(),
            Some("https://test.example/routes.json")
        );
        // The URL parameter wins; `off` there turns the library off.
        assert_eq!(
            c.library_url(Some("https://q.example/r.json"), false)
                .as_deref(),
            Some("https://q.example/r.json")
        );
        assert_eq!(c.library_url(Some("off"), false), None);
        // Absent: the default (production; beside the page on localhost).
        let d = PageConfig::parse("{}").unwrap();
        assert_eq!(
            d.library_url(None, false).as_deref(),
            Some(ocw_worldstore::route_library::DEFAULT_ROUTES_URL)
        );
        assert_eq!(
            d.library_url(None, true).as_deref(),
            Some(crate::routes::DEV_ROUTES)
        );
        // The page's own origin: a relative path; an empty value is absent.
        let r = PageConfig::parse(r#"{"routes": "lib/routes.json"}"#).unwrap();
        assert_eq!(
            r.library_url(None, false).as_deref(),
            Some("lib/routes.json")
        );
        assert!(
            PageConfig::parse(r#"{"routes": ""}"#)
                .unwrap()
                .routes
                .is_none()
        );
        // Refused: plain http, other schemes, protocol-relative, not a string.
        for bad in [
            r#"{"routes": "http://x.example/routes.json"}"#,
            r#"{"routes": "ftp://x.example/r"}"#,
            r#"{"routes": "//x.example/r.json"}"#,
            r#"{"routes": 3}"#,
        ] {
            assert!(PageConfig::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn missing_keys_change_nothing() {
        for text in ["", "  ", "{}", r#"{"channel": "dev", "worlds": ""}"#] {
            let c = PageConfig::parse(text).unwrap();
            assert!(!c.is_preview());
            assert!(c.worlds.is_none(), "{text}");
            assert!(c.multiplayer_off(false).is_none() && c.voice_off(false).is_none());
            // No server named: the built-in public server (spec 11.5).
            assert_eq!(c.join_info(), Some(PUBLIC_JOIN_INFO), "{text}");
            // No sign-in named: the public accounts server (9.2 H3).
            assert_eq!(c.account_server(), Some(PUBLIC_ACCOUNT_SERVER), "{text}");
        }
        // `"server": ""`: none; `"signin": ""`: no sign-in.
        assert_eq!(PageConfig::parse(PREVIEW).unwrap().join_info(), None);
        assert_eq!(PageConfig::parse(PREVIEW).unwrap().account_server(), None);
        // A hosted server named: multiplayer stays on.
        let c = PageConfig::parse(
            r#"{"server": "https://ocw.example:47801", "voice": "wss://lk.example"}"#,
        )
        .unwrap();
        assert!(c.multiplayer_off(false).is_none() && c.voice_off(false).is_none());
        assert_eq!(
            PageConfig::parse(r#"{"worlds": "https://cdn.example/w"}"#)
                .unwrap()
                .worlds
                .as_deref(),
            Some("https://cdn.example/w/")
        );
    }

    /// The live page signs in at the public accounts server (9.2 H3).
    #[test]
    fn the_live_page_signs_in_at_the_public_accounts_server() {
        let c = PageConfig::parse(
            r#"{"channel": "preview", "server": "https://ocw.newk.it/join.json",
                "voice": "wss://ocw.newk.it", "signin": "https://ocw.newk.it/id/"}"#,
        )
        .unwrap();
        assert_eq!(c.account_server(), Some(PUBLIC_ACCOUNT_SERVER));
        assert!(c.signin_off(false).is_none());
    }

    /// The preview with the public server (spec 11.5 *Join info*):
    /// multiplayer and voice on, sign-in still off; the join info named.
    #[test]
    fn the_public_server_turns_multiplayer_and_voice_on() {
        let c = PageConfig::parse(
            r#"{"channel": "preview", "worlds": "worlds/",
                "server": "https://ocw.newk.it/join.json",
                "voice": "wss://ocw.newk.it", "signin": ""}"#,
        )
        .unwrap();
        assert_eq!(c.join_info(), Some("https://ocw.newk.it/join.json"));
        assert!(c.multiplayer_off(false).is_none() && c.voice_off(false).is_none());
        assert!(c.signin_off(false).is_some());
        // The query index.html makes from it is the app's usual one.
        let q = format!(
            "together=1&server=https%3A%2F%2F203.0.113.7%3A47801&cert-hash={}%2C{}&world=liechtenstein&name=Ada",
            "ab".repeat(32),
            "cd".repeat(32)
        );
        let (mut s, mut w) = crate::parse_query(&q, false);
        c.apply(&mut s, false, &mut w);
        assert!(w.is_empty(), "{w:?}");
        let r = s.remote.expect("the server stays");
        assert_eq!(r.url, "https://203.0.113.7:47801/ocw/1");
        assert_eq!(r.cert_hashes.len(), 2);
        assert!(s.voice_off.is_none());
        // A plain server URL is no join info.
        assert!(
            PageConfig::parse(r#"{"server": "https://ocw.example:47801"}"#)
                .unwrap()
                .join_info()
                .is_none()
        );
    }

    /// The loading screen's title before the app runs: the page's list of
    /// places is the app's (`ocw_worldstore::stream::progress`), so the
    /// title does not change its name when the app takes over.
    #[test]
    fn the_page_names_the_places_as_the_app_does() {
        let page = include_str!("../web/index.html");
        let list = page
            .split_once("const PLACE_NAMES = [")
            .and_then(|(_, rest)| rest.split_once("];"))
            .expect("the page's list")
            .0;
        let lines: Vec<String> = list
            .lines()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect();
        let app: Vec<String> = ocw_worldstore::stream::progress::PLACE_NAMES
            .iter()
            .map(|(id, name)| format!("[\"{id}\", \"{name}\"],"))
            .collect();
        assert_eq!(lines, app);
        assert!(!page.contains("Loading world"), "no build name's title");
    }

    /// Spec 4.7.4 *The join of a grid world*, the browser's side: a join
    /// info naming `world_grid_version` and where that is
    /// (`world_manifest`) becomes `world=` that root with the zone
    /// (index.html, the rule of `JoinInfo::grid_root`), which the app
    /// streams as a grid; the rejoin does not take that URL for the join
    /// info's id `grid/32n`. Without the address the page guesses none.
    #[test]
    fn a_grid_worlds_join_info_rides_the_grid_by_its_root() {
        let page = include_str!("../web/index.html");
        assert!(
            page.contains("info.world_grid_version")
                && page
                    .contains("info.world_manifest.endsWith(\"/\" + gridVersion + \"/root.json\")")
                && page.contains("p.set(\"world\", named + "),
            "index.html takes the grid's address from the server"
        );
        let info = ocw_client::public::JoinInfo::parse(&format!(
            r#"{{"webtransport": "https://203.0.113.7:47811", "cert_hashes": ["{}"],
                "world": "grid/32n", "world_sha256": "{}", "world_grid_version": "bf-2pass",
                "world_manifest": "https://files.example.org/worlds/grid/bf-2pass/root.json"}}"#,
            "ab".repeat(32),
            "cd".repeat(32)
        ))
        .unwrap();
        let root = info.grid_root().unwrap();
        assert_eq!(
            root,
            "https://files.example.org/worlds/grid/bf-2pass/root.json#32N"
        );
        let c =
            PageConfig::parse(r#"{"server": "https://ocw-test.example.org/join.json"}"#).unwrap();
        let q = format!(
            "together=1&server=https%3A%2F%2F203.0.113.7%3A47811&cert-hash={}&world={}",
            "ab".repeat(32),
            root.replace(':', "%3A")
                .replace('/', "%2F")
                .replace('#', "%23")
        );
        let (mut s, mut w) = crate::parse_query(&q, false);
        c.apply(&mut s, false, &mut w);
        assert!(w.is_empty(), "{w:?}");
        let spec = &s.world.as_ref().expect("a world").spec;
        assert_eq!(spec, &root);
        assert!(ocw_worldstore::stream::grid::is_grid_url(spec));
        let (_, joined) = crate::together_info(&q, c.join_info(), &s).expect("together");
        assert_eq!(joined.world, None, "the URL is not the id");
        assert_eq!(ocw_client::reconnect::world_changed(&joined, &info), None);
        // The session's start (`world_start`, spec 4.7.4 *The browser's
        // lean grid ride*): index.html passes it as `near=`, and the app
        // loads the graph blocks around it – without it, a shared ride
        // loads the whole zone (an older server: the start may be
        // anywhere).
        assert!(
            page.contains("info.world_start") && page.contains("p.set(\"near\""),
            "index.html passes the start"
        );
        let w = s.world.as_ref().unwrap();
        assert_eq!(w.near, None);
        assert_eq!(w.lean_focus(true), None, "the whole zone");
        let (s2, warn) = crate::parse_query(&format!("{q}&near=-1250,3400"), false);
        assert!(warn.is_empty(), "{warn:?}");
        let w2 = s2.world.as_ref().unwrap();
        assert_eq!(w2.near, Some([-1250.0, 3400.0]));
        assert_eq!(w2.lean_focus(true), Some([-1250.0, 3400.0]));
        let (s3, warn) = crate::parse_query(&format!("{q}&near=-1250,3400&lean=0"), false);
        assert!(warn.is_empty(), "{warn:?}");
        assert_eq!(s3.world.as_ref().unwrap().lean_focus(true), None);
        let (_, warn) = crate::parse_query(&format!("{q}&near=nowhere"), false);
        assert_eq!(warn.len(), 1, "{warn:?}");
    }

    #[test]
    fn bad_configs_are_refused() {
        for text in [
            "[1]",
            "{",
            r#"{"worlds": 3}"#,
            r#"{"worlds": "http://plain.example/w/"}"#,
            r#"{"worlds": "//cdn.example/w/"}"#,
            r#"{"worlds": "javascript:alert(1)"}"#,
            r#"{"server": "http://x"}"#,
            r#"{"voice": "ws://x"}"#,
            r#"{"channel": false}"#,
        ] {
            assert!(PageConfig::parse(text).is_err(), "{text}");
        }
    }

    /// The preview's page: its worlds' base, no `?server=` on a public
    /// page, the voice note; localhost keeps the server.
    #[test]
    fn applies_to_the_page_options() {
        let c = PageConfig::parse(PREVIEW).unwrap();
        let q = "world=liechtenstein&server=https://127.0.0.1:47801";
        let (mut s, mut w) = crate::parse_query(q, false);
        assert!(w.is_empty(), "{w:?}");
        c.apply(&mut s, false, &mut w);
        assert!(s.remote.is_none());
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("multiplayer is coming in the hosted version"));
        assert_eq!(s.world.as_ref().unwrap().base, "worlds/");
        assert!(s.voice_off.as_deref().unwrap().contains("voice chat"));
        let (mut s, mut w) = crate::parse_query(q, true);
        c.apply(&mut s, true, &mut w);
        assert!(s.remote.is_some() && w.is_empty() && s.voice_off.is_none());
    }
}
