//! What the region page's dropdowns (spec 4.7.4 R-2) and the globe (R-3)
//! share – the one seam between them (*Globe and dropdowns stay in
//! sync*):
//!
//! - the **selected area ids** (areas of the [`AreaIndex`] or ready-made
//!   regions, 4.7.4 Q10 (a)); the first is the one the dropdowns show,
//!   further ones are picked with *Add to list*,
//! - a **frame request**: "fly the globe to this area" (a dropdown choice
//!   frames its area; a pick on the globe does not move the camera),
//! - the **cached state per area** (downloaded, partly cached, being
//!   downloaded with its share, an update available), which the download
//!   list fills in and the globe draws as fill patterns.
//!
//! Each side writes through its own methods ([`RegionSelection::choose`]
//! for the dropdowns, [`RegionSelection::pick`] for the globe) and reads
//! what the other did by the [`RegionSelection::revision`] and
//! [`RegionSelection::source`]. Pure and wasm-safe; `ocw_ui::region_select`
//! holds it as a Bevy resource.
//!
//! Also here: the area index the apps ship ([`bundled_index`]), so the
//! picker works offline at the first start (4.7.4 *The area index*).

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use ocw_world::area_index::{Area, AreaIndex, ReadyRegion, read_index};

/// The area index shipped with the apps (world version 2026.12.05, R-1;
/// unsigned until 4.7.1 Q5 gives a signing root).
pub const BUNDLED_INDEX: &[u8] = include_bytes!("../../../assets/areas/areas.json.deflate");

/// The shipped area index, read once.
pub fn bundled_index() -> Result<Arc<AreaIndex>, String> {
    static INDEX: OnceLock<Result<Arc<AreaIndex>, String>> = OnceLock::new();
    INDEX
        .get_or_init(|| read_index(BUNDLED_INDEX).map(|l| Arc::new(l.index)))
        .clone()
}

/// What of an area is on this device (4.7.4: the globe's fill patterns,
/// the download list's states).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum CachedState {
    /// Nothing kept (the globe: no fill).
    #[default]
    NotCached,
    /// Some of its tiles are cached by streaming (hatched); `share` 0 … 1.
    Partly { share: f32 },
    /// Being downloaded: `share` 0 … 1 done (the share filled as it grows).
    Downloading { share: f32 },
    /// Downloaded for offline rides (solid); `update`: a newer version
    /// changed some of its tiles (a dot).
    Downloaded { update: bool },
}

impl CachedState {
    /// Parses the console's words: `none`, `partly[:SHARE]`,
    /// `downloading:SHARE`, `downloaded`, `update` (SHARE 0 … 1 or %).
    pub fn parse(word: &str) -> Result<Self, String> {
        let (head, share) = match word.split_once(':') {
            Some((h, s)) => {
                let s = s.trim_end_matches('%');
                let v: f32 = s.parse().map_err(|_| format!("bad share {s:?}"))?;
                (h, Some(if v > 1.0 { v / 100.0 } else { v }.clamp(0.0, 1.0)))
            }
            None => (word, None),
        };
        Ok(match head {
            "none" | "not" => Self::NotCached,
            "partly" | "streamed" => Self::Partly {
                share: share.unwrap_or(0.5),
            },
            "downloading" => Self::Downloading {
                share: share.unwrap_or(0.0),
            },
            "downloaded" => Self::Downloaded { update: false },
            "update" => Self::Downloaded { update: true },
            other => return Err(format!("unknown cached state {other:?}")),
        })
    }

    /// The share drawn filled (solid) on the globe.
    pub fn solid_share(&self) -> f32 {
        match *self {
            Self::Downloaded { .. } => 1.0,
            Self::Downloading { share } => share,
            _ => 0.0,
        }
    }

    /// Whether the globe hatches the area (cached in part, or the rest of
    /// an area being downloaded).
    pub fn hatched(&self) -> bool {
        matches!(self, Self::Partly { .. } | Self::Downloading { .. })
    }

    pub fn update_dot(&self) -> bool {
        matches!(self, Self::Downloaded { update: true })
    }
}

/// Who changed the selection last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Source {
    #[default]
    None,
    /// The dropdowns, the search or the list (R-2).
    Dropdowns,
    /// A click, a tap or the stick and A on the globe (R-3).
    Globe,
}

/// The selection both sides share (see the module).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RegionSelection {
    selected: Vec<String>,
    frame: Option<String>,
    cached: BTreeMap<String, CachedState>,
    revision: u64,
    source: Source,
    notice: Option<String>,
}

impl RegionSelection {
    /// The selected ids; the first is the dropdowns' current area.
    pub fn selected(&self) -> &[String] {
        &self.selected
    }

    /// The dropdowns' current area (`None`: *Country: All*).
    pub fn current(&self) -> Option<&str> {
        self.selected.first().map(String::as_str)
    }

    /// Bumped on every change of the selection (either side).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Who made the last change.
    pub fn source(&self) -> Source {
        self.source
    }

    /// The dropdowns chose `id` (`None`: "All" at the top): it becomes the
    /// only selection and the globe flies to frame it.
    pub fn choose(&mut self, id: Option<&str>) {
        self.set(
            id.map(|s| vec![s.to_string()]).unwrap_or_default(),
            Source::Dropdowns,
        );
        self.frame = id.map(str::to_string);
    }

    /// *Add to list*: `id` joins the selection (no camera move).
    pub fn add(&mut self, id: &str) {
        if !self.selected.iter().any(|s| s == id) {
            let mut v = self.selected.clone();
            v.push(id.to_string());
            self.set(v, Source::Dropdowns);
        }
    }

    /// The globe picked `id` (`None`: a click outside the built areas –
    /// nothing changes, the notice says "Not built yet").
    pub fn pick(&mut self, id: Option<&str>) {
        match id {
            Some(id) => {
                self.notice = None;
                self.set(vec![id.to_string()], Source::Globe);
            }
            None => self.notice = Some("Not built yet".into()),
        }
    }

    fn set(&mut self, ids: Vec<String>, source: Source) {
        self.selected = ids;
        self.source = source;
        self.revision += 1;
    }

    /// Asks the globe to frame `id` (without changing the selection).
    pub fn request_frame(&mut self, id: &str) {
        self.frame = Some(id.to_string());
    }

    /// The globe takes the pending frame request.
    pub fn take_frame_request(&mut self) -> Option<String> {
        self.frame.take()
    }

    /// The globe's last message ("Not built yet"), if any.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub fn clear_notice(&mut self) {
        self.notice = None;
    }

    /// The download list sets what is cached of an area.
    pub fn set_cached(&mut self, id: &str, state: CachedState) {
        if state == CachedState::NotCached {
            self.cached.remove(id);
        } else {
            self.cached.insert(id.to_string(), state);
        }
    }

    pub fn cached(&self, id: &str) -> CachedState {
        self.cached.get(id).copied().unwrap_or_default()
    }

    /// Every area with a cached state.
    pub fn cached_states(&self) -> impl Iterator<Item = (&str, CachedState)> {
        self.cached.iter().map(|(k, v)| (k.as_str(), *v))
    }
}

/// An area or a ready-made region of the index by id.
#[derive(Debug, Clone, Copy)]
pub enum Selectable<'a> {
    Area(&'a Area),
    Ready(&'a ReadyRegion),
}

impl<'a> Selectable<'a> {
    pub fn find(index: &'a AreaIndex, id: &str) -> Option<Self> {
        index.area(id).map(Self::Area).or_else(|| {
            index
                .ready_made
                .iter()
                .find(|r| r.id == id)
                .map(Self::Ready)
        })
    }

    pub fn outline(&self) -> &'a [ocw_world::area_index::Polygon] {
        match self {
            Self::Area(a) => &a.outline,
            Self::Ready(r) => &r.outline,
        }
    }

    pub fn name(&self) -> String {
        match self {
            Self::Area(a) => a.display_name(),
            Self::Ready(r) => r.display_name(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropdown_choice_selects_and_frames() {
        let mut s = RegionSelection::default();
        s.choose(Some("DE"));
        assert_eq!(s.current(), Some("DE"));
        assert_eq!(s.source(), Source::Dropdowns);
        assert_eq!(s.take_frame_request().as_deref(), Some("DE"));
        assert_eq!(s.take_frame_request(), None);
        s.choose(None);
        assert_eq!(s.current(), None);
        assert_eq!(s.take_frame_request(), None);
    }

    #[test]
    fn globe_pick_selects_without_framing_and_says_not_built() {
        let mut s = RegionSelection::default();
        s.pick(Some("LI"));
        let r = s.revision();
        assert_eq!(s.selected(), ["LI".to_string()]);
        assert_eq!(s.source(), Source::Globe);
        assert_eq!(s.take_frame_request(), None);
        s.pick(None);
        assert_eq!(s.notice(), Some("Not built yet"));
        assert_eq!(s.revision(), r, "a miss changes nothing");
        assert_eq!(s.current(), Some("LI"));
        s.add("AD");
        s.add("AD");
        assert_eq!(s.selected().len(), 2);
    }

    #[test]
    fn cached_states_parse_and_draw() {
        assert_eq!(CachedState::parse("downloaded").unwrap().solid_share(), 1.0);
        let d = CachedState::parse("downloading:40%").unwrap();
        assert!((d.solid_share() - 0.4).abs() < 1e-6 && d.hatched());
        assert!(CachedState::parse("update").unwrap().update_dot());
        assert!(CachedState::parse("partly").unwrap().hatched());
        assert!(CachedState::parse("bogus").is_err());
        let mut s = RegionSelection::default();
        s.set_cached("AD", CachedState::Downloaded { update: false });
        s.set_cached("LI", CachedState::Partly { share: 0.3 });
        s.set_cached("LI", CachedState::NotCached);
        assert_eq!(s.cached_states().count(), 1);
        assert_eq!(s.cached("LI"), CachedState::NotCached);
    }

    /// Spec 13: every shipped third-party file of the region picker has a
    /// licence entry in its folder's manifest.
    #[test]
    fn every_shipped_file_has_a_licence_entry() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        for dir in ["areas", "globe"] {
            let d = root.join(dir);
            let manifest: toml::Value =
                toml::from_str(&std::fs::read_to_string(d.join("manifest.toml")).unwrap()).unwrap();
            let files = manifest["file"].as_array().unwrap();
            for e in std::fs::read_dir(&d).unwrap() {
                let name = e.unwrap().file_name().to_string_lossy().to_string();
                if name == "manifest.toml" {
                    continue;
                }
                let entry = files
                    .iter()
                    .find(|f| f["path"].as_str() == Some(&name))
                    .unwrap_or_else(|| panic!("{dir}/{name}: no manifest entry"));
                for key in ["source", "licence", "attribution"] {
                    assert!(
                        entry
                            .get(key)
                            .and_then(|v| v.as_str())
                            .is_some_and(|v| !v.is_empty()),
                        "{dir}/{name}: no {key}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_bundled_index_loads() {
        let index = bundled_index().expect("shipped index");
        assert!(index.area("DE").is_some());
        assert!(index.area("LI").is_some());
        assert_eq!(index.ready_made.len(), 4);
        assert!(Selectable::find(&index, "black-forest").is_some());
        assert!(Selectable::find(&index, "nowhere").is_none());
    }
}
