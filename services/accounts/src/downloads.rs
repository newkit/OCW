//! *Download OCW* on the account page (spec 9.2 H6, the user's request of
//! 2026-12-01: "link the latest release for download in the account
//! site"): the newest release from the files site's `releases/latest.json`
//! (written by `deploy-server.sh publish-release`, `ocw_site.write_latest`),
//! read server-side – from the local file on the deploy server or over
//! HTTPS – kept for `refresh_s` and read again after that. Without it (not
//! configured, missing, unreadable) the page links GitHub's latest release
//! instead. Plain links only: no script, the CSP unchanged.
//!
//! The visitor's system comes first, picked from the `User-Agent` on the
//! server; the others follow.

use std::sync::Mutex;
use std::time::Duration;

use serde::Deserialize;

use crate::config::DownloadsConfig;

/// Biggest `latest.json` read.
const MAX_JSON: u64 = 256 * 1024;

/// A platform of the download list, in the default order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Windows,
    MacOs,
    Browser,
}

impl Platform {
    pub const ALL: [Platform; 4] = [
        Platform::Linux,
        Platform::Windows,
        Platform::MacOs,
        Platform::Browser,
    ];

    /// The visitor's system from the `User-Agent` (phones and tablets:
    /// the browser app; unknown: Linux first, the default order).
    pub fn of_agent(ua: Option<&str>) -> Platform {
        let ua = ua.unwrap_or_default();
        if ua.contains("Android")
            || ua.contains("iPhone")
            || ua.contains("iPad")
            || ua.contains("CrOS")
        {
            Platform::Browser
        } else if ua.contains("Windows") {
            Platform::Windows
        } else if ua.contains("Mac OS X") || ua.contains("Macintosh") {
            Platform::MacOs
        } else {
            Platform::Linux
        }
    }

    /// The platforms with `first` at the top.
    pub fn order(first: Platform) -> Vec<Platform> {
        let mut v = vec![first];
        v.extend(Platform::ALL.into_iter().filter(|p| *p != first));
        v
    }
}

/// One file of the release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub platform: Platform,
    /// What it is: `AppImage`, `tar.xz`, `zip`, `dmg`.
    pub kind: &'static str,
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// The newest release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// `0.2.9` (the folder's `v` taken off).
    pub version: String,
    /// The game's files (OCW Studio, the web zip and the checksums are on
    /// the release page).
    pub files: Vec<File>,
}

/// What the page shows: the release (or `None`: the fallback link), the
/// release page, the browser app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub release: Option<Release>,
    /// GitHub's page of this release (`…/releases/tag/vX.Y.Z`), or its
    /// latest release without one.
    pub release_page: String,
    /// *Play in the browser*: the live page.
    pub play: Option<String>,
}

#[derive(Deserialize)]
struct LatestJson {
    version: Option<String>,
    #[serde(default)]
    files: Vec<LatestFile>,
}

#[derive(Deserialize)]
struct LatestFile {
    name: String,
    url: String,
    #[serde(default)]
    size: u64,
}

/// The game's file a name stands for (`OpenCyclingWorld-0.2.9-5cf5ea02-…`):
/// OCW Studio, the web zip and anything else are left out.
fn classify(name: &str) -> Option<(Platform, &'static str)> {
    if !name.starts_with("OpenCyclingWorld-") || name.starts_with("OpenCyclingWorld-Studio-") {
        return None;
    }
    if name.ends_with(".AppImage") {
        Some((Platform::Linux, "AppImage"))
    } else if name.ends_with("-linux-x86_64.tar.xz") {
        Some((Platform::Linux, "tar.xz"))
    } else if name.contains("-windows-") && name.ends_with(".zip") {
        Some((Platform::Windows, "zip"))
    } else if name.contains("-macos-") && name.ends_with(".dmg") {
        Some((Platform::MacOs, "dmg"))
    } else {
        None
    }
}

/// A plain https link (no quotes, spaces or a script scheme).
fn safe_url(u: &str) -> bool {
    u.starts_with("https://") && !u.contains(['"', '<', '>', ' ', '\'', '\\'])
}

/// `latest.json` → the release; `None` when it names none or no file of
/// the game.
pub fn parse_latest(text: &str) -> Option<Release> {
    let j: LatestJson = serde_json::from_str(text).ok()?;
    let v = j.version?;
    let version = v.strip_prefix('v').unwrap_or(&v).to_owned();
    if version.is_empty()
        || !version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
    {
        return None;
    }
    let mut files: Vec<File> = j
        .files
        .into_iter()
        .filter(|f| safe_url(&f.url))
        .filter_map(|f| {
            classify(&f.name).map(|(platform, kind)| File {
                platform,
                kind,
                name: f.name,
                url: f.url,
                size: f.size,
            })
        })
        .collect();
    // Per platform: the AppImage before the tar.xz.
    files.sort_by_key(|f| (f.platform as u8, f.kind != "AppImage"));
    (!files.is_empty()).then_some(Release { version, files })
}

/// The cached reading of `latest.json`.
pub struct Downloads {
    cfg: DownloadsConfig,
    /// When it was read last (the service's clock) and what it said.
    cache: Mutex<Option<(i64, Option<Release>)>>,
}

impl Downloads {
    pub fn new(cfg: DownloadsConfig) -> Self {
        Self {
            cfg,
            cache: Mutex::new(None),
        }
    }

    /// Reads the source: a local path, or an `https://` (`http://` on the
    /// loopback) URL. `None` on any failure (logged).
    fn read(&self) -> Option<Release> {
        let src = self.cfg.latest.as_deref()?;
        let text = if src.starts_with("https://") || src.starts_with("http://") {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(5)))
                .user_agent("open-cycling-world-accounts")
                .build()
                .into();
            match agent
                .get(src)
                .call()
                .and_then(|mut r| r.body_mut().with_config().limit(MAX_JSON).read_to_string())
            {
                Ok(t) => t,
                Err(e) => {
                    tracing::warn!(error = %e, "downloads: latest.json not read");
                    return None;
                }
            }
        } else {
            match std::fs::metadata(src) {
                Ok(m) if m.len() > MAX_JSON => {
                    tracing::warn!("downloads: latest.json too big");
                    return None;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "downloads: latest.json not read");
                    return None;
                }
                Ok(_) => {}
            }
            match std::fs::read_to_string(src) {
                Ok(t) => t,
                Err(e) => {
                    tracing::warn!(error = %e, "downloads: latest.json not read");
                    return None;
                }
            }
        };
        let r = parse_latest(&text);
        if r.is_none() {
            tracing::warn!("downloads: latest.json names no release of the game");
        }
        r
    }

    /// The release, read at most every `refresh_s` (blocking: a file or
    /// one HTTP request; the account page runs on a blocking thread).
    pub fn release(&self, now: i64) -> Option<Release> {
        let mut c = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, r)) = &*c
            && now - at < self.cfg.refresh_s as i64
            && now >= *at
        {
            return r.clone();
        }
        let r = self.read();
        *c = Some((now, r.clone()));
        r
    }

    /// What the page shows now.
    pub fn offer(&self, now: i64, play: Option<&str>) -> Offer {
        let release = self.release(now);
        let base = self.cfg.releases.trim_end_matches('/');
        let release_page = match &release {
            Some(r) => format!("{base}/tag/v{}", r.version),
            None => format!("{base}/latest"),
        };
        Offer {
            release,
            release_page,
            play: self.cfg.play.clone().or_else(|| play.map(str::to_owned)),
        }
    }

    /// The health line (`GET /health/downloads`): where the data comes
    /// from and the version, nothing else (no path, no URL).
    pub fn health(&self, now: i64) -> String {
        let from = match self.cfg.latest.as_deref() {
            None => return "downloads: not configured (fallback link)\n".into(),
            Some(s) if s.starts_with("http") => "http",
            Some(_) => "file",
        };
        match self.release(now) {
            Some(r) => format!(
                "downloads: v{} from latest.json ({from}), {} files\n",
                r.version,
                r.files.len()
            ),
            None => format!("downloads: latest.json ({from}) not readable (fallback link)\n"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LATEST: &str = r#"{
 "area": "releases",
 "files": [
  {"name": "OpenCyclingWorld-0.2.9-5cf5ea02-linux-x86_64.tar.xz", "sha256": "aa", "size": 156301316, "url": "https://files.example.org/releases/v0.2.9/OpenCyclingWorld-0.2.9-5cf5ea02-linux-x86_64.tar.xz"},
  {"name": "OpenCyclingWorld-0.2.9-5cf5ea02-macos-arm64.dmg", "sha256": "bb", "size": 144862681, "url": "https://files.example.org/releases/v0.2.9/OpenCyclingWorld-0.2.9-5cf5ea02-macos-arm64.dmg"},
  {"name": "OpenCyclingWorld-0.2.9-5cf5ea02-web.zip", "sha256": "cc", "size": 1, "url": "https://files.example.org/releases/v0.2.9/OpenCyclingWorld-0.2.9-5cf5ea02-web.zip"},
  {"name": "OpenCyclingWorld-0.2.9-5cf5ea02-windows-x86_64.zip", "sha256": "dd", "size": 203228696, "url": "https://files.example.org/releases/v0.2.9/OpenCyclingWorld-0.2.9-5cf5ea02-windows-x86_64.zip"},
  {"name": "OpenCyclingWorld-0.2.9-5cf5ea02-x86_64.AppImage", "sha256": "ee", "size": 150161912, "url": "https://files.example.org/releases/v0.2.9/OpenCyclingWorld-0.2.9-5cf5ea02-x86_64.AppImage"},
  {"name": "OpenCyclingWorld-Studio-0.2.9-5cf5ea02-x86_64.AppImage", "sha256": "ff", "size": 1, "url": "https://files.example.org/releases/v0.2.9/OpenCyclingWorld-Studio-0.2.9-5cf5ea02-x86_64.AppImage"},
  {"name": "SHA256SUMS", "sha256": "00", "size": 1, "url": "https://files.example.org/releases/v0.2.9/SHA256SUMS"}
 ],
 "updated_unix": 1764547200,
 "version": "v0.2.9"
}"#;

    #[test]
    fn latest_json_gives_the_games_files_per_platform() {
        let r = parse_latest(LATEST).unwrap();
        assert_eq!(r.version, "0.2.9");
        let kinds: Vec<_> = r.files.iter().map(|f| (f.platform, f.kind)).collect();
        assert_eq!(
            kinds,
            [
                (Platform::Linux, "AppImage"),
                (Platform::Linux, "tar.xz"),
                (Platform::Windows, "zip"),
                (Platform::MacOs, "dmg"),
            ]
        );
        assert!(r.files.iter().all(|f| !f.name.contains("Studio")));
        // Nothing usable: no release.
        assert_eq!(
            parse_latest(r#"{"area":"releases","version":null,"files":[]}"#),
            None
        );
        assert_eq!(parse_latest("not json"), None);
        // A file link that is not plain https is left out.
        let bad = LATEST.replace(
            "https://files.example.org/releases/v0.2.9/OpenCyclingWorld-0.2.9-5cf5ea02-macos-arm64.dmg",
            "javascript:alert(1)",
        );
        assert!(
            parse_latest(&bad)
                .unwrap()
                .files
                .iter()
                .all(|f| f.platform != Platform::MacOs)
        );
        // A version that is not a version: nothing.
        assert_eq!(
            parse_latest(&LATEST.replace("v0.2.9\"\n}", "v<0>\"\n}")),
            None
        );
    }

    #[test]
    fn the_visitors_system_comes_first() {
        let linux = "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0";
        let win = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
        let mac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Safari/605.1.15";
        let phone = "Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36";
        let ipad = "Mozilla/5.0 (iPad; CPU OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1";
        assert_eq!(Platform::of_agent(Some(linux)), Platform::Linux);
        assert_eq!(Platform::of_agent(Some(win)), Platform::Windows);
        assert_eq!(Platform::of_agent(Some(mac)), Platform::MacOs);
        assert_eq!(Platform::of_agent(Some(phone)), Platform::Browser);
        assert_eq!(Platform::of_agent(Some(ipad)), Platform::Browser);
        assert_eq!(Platform::of_agent(None), Platform::Linux);
        assert_eq!(
            Platform::order(Platform::MacOs),
            [
                Platform::MacOs,
                Platform::Linux,
                Platform::Windows,
                Platform::Browser
            ]
        );
    }

    #[test]
    fn the_file_is_read_again_after_refresh_s_and_the_fallback_without_it() {
        let dir = std::env::temp_dir().join(format!(
            "ocw-downloads-{}-{}",
            std::process::id(),
            crate::random_token()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("latest.json");
        let d = Downloads::new(DownloadsConfig {
            latest: Some(path.to_string_lossy().into_owned()),
            refresh_s: 300,
            ..DownloadsConfig::default()
        });
        // Missing: the fallback.
        let o = d.offer(1000, Some("https://ride.example.org/"));
        assert_eq!(o.release, None);
        assert_eq!(
            o.release_page,
            "https://github.com/newkit/OCW/releases/latest"
        );
        assert_eq!(o.play.as_deref(), Some("https://ride.example.org/"));
        assert!(d.health(1000).contains("not readable"));
        // Written now, but the cache holds until refresh_s is over.
        std::fs::write(&path, LATEST).unwrap();
        assert_eq!(d.release(1200), None);
        let o = d.offer(1300, None);
        assert_eq!(o.release.unwrap().version, "0.2.9");
        assert_eq!(
            o.release_page,
            "https://github.com/newkit/OCW/releases/tag/v0.2.9"
        );
        assert_eq!(
            d.health(1300),
            "downloads: v0.2.9 from latest.json (file), 4 files\n"
        );
        // Not configured: the fallback, and the health line says so.
        let none = Downloads::new(DownloadsConfig::default());
        assert_eq!(none.offer(0, None).release, None);
        assert!(none.health(0).contains("not configured"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
