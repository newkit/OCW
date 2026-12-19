//! World → Where to ride → *Download for offline* (spec 4.7.5 O1 (b),
//! O4 (a), stage *E6 part 2*): the rider drags a **rectangle on the
//! globe**, snapped to the 8 km blocks of the streamed map; single blocks
//! are tapped to add or remove them at its edges; the page shows the
//! count and size before downloading ("14 blocks, about 280 MB") and
//! warns above 2 GB. No margin around it (O4 (a)): what is selected is
//! what is downloaded, and offline a ride meets "End of the downloaded
//! area" at its edge. The named regions stay as presets
//! ([`super::regions`]).
//!
//! Bevy-free and the same in both apps: [`AreaBlocks`] is the selection
//! (blocks of one UTM zone, named like the grid's `32N/448/5424/8`),
//! [`plan`] what it downloads from the area index's tiles (the region
//! engine's [`RegionRequest`]), [`rows`] / [`text`] the page. The globe's
//! drag and tap arrive as `area rect LAT LON LAT LON` and `area toggle
//! LAT LON` lines (`ocw_ui::offline_area`).

use std::collections::{BTreeMap, BTreeSet};

use ocw_world::area_index::{AreaIndex, format_size};
use ocw_world::geo::UtmZone;
use ocw_worldstore::regions::{RegionRequest, Status};

use super::pages::{Activate, Page, Row, info_row, open_row};

/// The side of a block (km): the streamed map's graph blocks
/// (`OCWBLK03`, 4.7.5 *Block size*).
pub const BLOCK_KM: i32 = 8;
const BLOCK_M: f64 = BLOCK_KM as f64 * 1000.0;
/// Above this the page warns (O1: "warns above 2 GB").
pub const WARN_BYTES: u64 = 2_000_000_000;
/// The largest selection (blocks): 4096 blocks are 262,144 km², about
/// Germany and Austria together; a bigger rectangle is refused.
pub const MAX_BLOCKS: usize = 4096;
/// The console command of the page (`ocw_ui::offline_area`).
pub const COMMAND: &str = "area";
/// The region id prefix of a drawn area in the download list.
pub const ID_PREFIX: &str = "area:";
/// The page's row to the named regions (the presets).
pub const PRESETS: &str = "Named regions";
/// Where to ride's row to this page.
pub const ENTRY: &str = "Download for offline";

/// A block: its south-west corner in the zone's metres (km, multiples of
/// [`BLOCK_KM`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Block {
    pub e_km: i32,
    pub n_km: i32,
}

impl Block {
    /// The block of `zone` holding (lat, lon).
    pub fn at(zone: UtmZone, lat: f64, lon: f64) -> Self {
        let (e, n) = zone.forward(lat, lon);
        Self::of_metres(e, n)
    }

    fn of_metres(e: f64, n: f64) -> Self {
        Self {
            e_km: (e / BLOCK_M).floor() as i32 * BLOCK_KM,
            n_km: (n / BLOCK_M).floor() as i32 * BLOCK_KM,
        }
    }

    /// "32N/448/5424/8", the grid's name of the block.
    pub fn name(&self, zone: UtmZone) -> String {
        format!("{}/{}/{}/{BLOCK_KM}", zone.label(), self.e_km, self.n_km)
    }

    /// Its outline (lat, lon), counter-clockwise from the south-west, with
    /// a point in the middle of each side (the globe's fill follows the
    /// sphere).
    pub fn ring(&self, zone: UtmZone) -> Vec<[f64; 2]> {
        let (e, n) = (f64::from(self.e_km) * 1000.0, f64::from(self.n_km) * 1000.0);
        let h = BLOCK_M / 2.0;
        [
            (0.0, 0.0),
            (h, 0.0),
            (BLOCK_M, 0.0),
            (BLOCK_M, h),
            (BLOCK_M, BLOCK_M),
            (h, BLOCK_M),
            (0.0, BLOCK_M),
            (0.0, h),
        ]
        .iter()
        .map(|(de, dn)| {
            let (la, lo) = zone.inverse(e + de, n + dn);
            [la, lo]
        })
        .collect()
    }

    /// Its middle (lat, lon).
    pub fn centre(&self, zone: UtmZone) -> (f64, f64) {
        zone.inverse(
            f64::from(self.e_km) * 1000.0 + BLOCK_M / 2.0,
            f64::from(self.n_km) * 1000.0 + BLOCK_M / 2.0,
        )
    }

    fn neighbours(&self) -> [Block; 4] {
        let b = |de, dn| Block {
            e_km: self.e_km + de,
            n_km: self.n_km + dn,
        };
        [
            b(BLOCK_KM, 0),
            b(-BLOCK_KM, 0),
            b(0, BLOCK_KM),
            b(0, -BLOCK_KM),
        ]
    }
}

/// What a tap on a block did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Toggled {
    Added(Block),
    Removed(Block),
    /// Not done, and why.
    Refused(&'static str),
}

/// The selected blocks: all of one UTM zone (the zone of the rectangle's
/// first corner; a rectangle across a zone seam keeps that zone's grid).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AreaBlocks {
    pub zone: Option<UtmZone>,
    pub blocks: BTreeSet<Block>,
}

impl AreaBlocks {
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    /// The blocks of the rectangle between two corners (lat, lon), any
    /// order: every block the rectangle touches (snapped outwards), in the
    /// zone of `a`. Refused above [`MAX_BLOCKS`] or off the globe.
    pub fn rect(a: (f64, f64), b: (f64, f64)) -> Result<Self, String> {
        let ok = |p: (f64, f64)| {
            p.0.is_finite() && p.1.is_finite() && p.0.abs() <= 84.0 && p.1.abs() <= 180.0
        };
        if !ok(a) || !ok(b) {
            return Err("a corner off the map (UTM covers 80 S to 84 N)".into());
        }
        let zone = UtmZone::of(a.0, a.1);
        let (s, n) = (a.0.min(b.0), a.0.max(b.0));
        let (w, e) = (a.1.min(b.1), a.1.max(b.1));
        if e - w > 30.0 {
            return Err("the rectangle is too wide".into());
        }
        // The rectangle's sides sampled: a side of constant latitude is
        // curved in the zone's metres.
        let mut lo = [f64::MAX; 2];
        let mut hi = [f64::MIN; 2];
        const STEPS: usize = 16;
        for i in 0..=STEPS {
            let t = i as f64 / STEPS as f64;
            for (la, lon) in [
                (s, w + (e - w) * t),
                (n, w + (e - w) * t),
                (s + (n - s) * t, w),
                (s + (n - s) * t, e),
            ] {
                let (x, y) = zone.forward(la, lon);
                lo = [lo[0].min(x), lo[1].min(y)];
                hi = [hi[0].max(x), hi[1].max(y)];
            }
        }
        let first = Block::of_metres(lo[0], lo[1]);
        let last = Block::of_metres(hi[0], hi[1]);
        let cols = ((last.e_km - first.e_km) / BLOCK_KM + 1) as usize;
        let rows = ((last.n_km - first.n_km) / BLOCK_KM + 1) as usize;
        if cols.saturating_mul(rows) > MAX_BLOCKS {
            return Err(format!(
                "{} blocks - at most {MAX_BLOCKS} (about 260,000 km2)",
                cols * rows
            ));
        }
        let mut blocks = BTreeSet::new();
        for c in 0..cols {
            for r in 0..rows {
                blocks.insert(Block {
                    e_km: first.e_km + c as i32 * BLOCK_KM,
                    n_km: first.n_km + r as i32 * BLOCK_KM,
                });
            }
        }
        Ok(Self {
            zone: Some(zone),
            blocks,
        })
    }

    /// A tap at (lat, lon): the block there is added when it touches the
    /// selection (or starts one), removed when it is at its edge.
    pub fn toggle(&mut self, lat: f64, lon: f64) -> Toggled {
        if !(lat.is_finite() && lon.is_finite() && lat.abs() <= 84.0) {
            return Toggled::Refused("off the map");
        }
        let zone = *self.zone.get_or_insert_with(|| UtmZone::of(lat, lon));
        let b = Block::at(zone, lat, lon);
        if self.blocks.contains(&b) {
            let edge = b.neighbours().iter().any(|n| !self.blocks.contains(n));
            if !edge {
                return Toggled::Refused("only blocks at the edge can be removed");
            }
            self.blocks.remove(&b);
            if self.blocks.is_empty() {
                self.zone = None;
            }
            return Toggled::Removed(b);
        }
        let touches = b.neighbours().iter().any(|n| self.blocks.contains(n));
        if !self.blocks.is_empty() && !touches {
            return Toggled::Refused("not next to the area - drag a new rectangle");
        }
        if self.blocks.len() >= MAX_BLOCKS {
            return Toggled::Refused("the area is at its largest");
        }
        self.blocks.insert(b);
        Toggled::Added(b)
    }

    /// The blocks' outlines (lat, lon) for the globe.
    pub fn rings(&self) -> Vec<Vec<[f64; 2]>> {
        match self.zone {
            Some(z) => self.blocks.iter().map(|b| b.ring(z)).collect(),
            None => Vec::new(),
        }
    }

    /// The middle of the selection (lat, lon).
    pub fn centre(&self) -> Option<(f64, f64)> {
        let z = self.zone?;
        let n = self.blocks.len() as f64;
        if n == 0.0 {
            return None;
        }
        let (e, s) = self.blocks.iter().fold((0.0, 0.0), |(e, s), b| {
            (e + f64::from(b.e_km), s + f64::from(b.n_km))
        });
        Some(z.inverse(
            e / n * 1000.0 + BLOCK_M / 2.0,
            s / n * 1000.0 + BLOCK_M / 2.0,
        ))
    }

    /// The download list's id: `area:32N:` and a checksum of the block
    /// names (the same blocks, the same id).
    pub fn id(&self) -> String {
        let Some(z) = self.zone else {
            return format!("{ID_PREFIX}none");
        };
        // FNV-1a over the sorted names.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in &self.blocks {
            for byte in b.name(z).bytes().chain(*b";") {
                h ^= u64::from(byte);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        format!("{ID_PREFIX}{}:{h:016x}", z.label())
    }
}

/// What a selection downloads: the area index's tiles whose middle lies
/// in a selected block (no margin, O4 (a)).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AreaPlan {
    pub blocks: usize,
    /// Blocks with built tiles.
    pub built_blocks: usize,
    /// World id → its tiles.
    pub tiles: BTreeMap<String, Vec<(i32, i32)>>,
    /// The index's estimate (bytes).
    pub bytes: u64,
}

impl AreaPlan {
    pub fn tile_count(&self) -> usize {
        self.tiles.values().map(Vec::len).sum()
    }
}

/// The plan of `area` over `index`.
pub fn plan(index: &AreaIndex, area: &AreaBlocks) -> AreaPlan {
    let mut out = AreaPlan {
        blocks: area.len(),
        ..AreaPlan::default()
    };
    let Some(zone) = area.zone else {
        return out;
    };
    let mut built = BTreeSet::new();
    for w in &index.worlds {
        let p = w.projection();
        let s = w.tile_size_m;
        for (i, (x, z)) in w.tiles.iter().enumerate() {
            let (la, lo) = p.unproject([(f64::from(x) + 0.5) * s, (f64::from(z) + 0.5) * s]);
            let b = Block::at(zone, la, lo);
            if area.blocks.contains(&b) {
                built.insert(b);
                out.tiles.entry(w.id.clone()).or_default().push((x, z));
                out.bytes += w.tile_bytes.get(i).copied().unwrap_or(0);
            }
        }
    }
    out.built_blocks = built.len();
    out
}

/// "14 blocks, about 280 MB".
pub fn summary(p: &AreaPlan) -> String {
    let n = p.blocks;
    let blocks = format!("{n} block{}", if n == 1 { "" } else { "s" });
    if p.built_blocks == 0 {
        return format!("{blocks}, nothing built");
    }
    format!("{blocks}, about {}", format_size(p.bytes))
}

/// The download the engine gets, named `name` ("Area around Baden-Baden").
pub fn request(area: &AreaBlocks, p: &AreaPlan, name: &str) -> Option<RegionRequest> {
    let zone = area.zone?;
    if p.tile_count() == 0 {
        return None;
    }
    // The far view's pyramid around each block's middle and corners
    // (8 km apart: the regions' FAR_POINT_KM).
    let mut far: Vec<(f64, f64)> = Vec::new();
    for b in &area.blocks {
        far.push(b.centre(zone));
        far.extend(b.ring(zone).iter().step_by(2).map(|q| (q[0], q[1])));
    }
    far.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    far.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6);
    Some(RegionRequest {
        id: area.id(),
        name: name.into(),
        worlds: p.tiles.clone(),
        estimate: p.bytes,
        far_points: far,
        far_km: None,
    })
}

/// How a drag on the globe acts on this page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DragMode {
    /// Drawing the rectangle (the default on this page).
    #[default]
    Draws,
    /// Turning the globe, as on the other pages.
    Turns,
}

impl DragMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Draws => "draws the area",
            Self::Turns => "turns the globe",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Draws => "draw",
            Self::Turns => "turn",
        }
    }
}

/// What the page shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AreaInfo {
    pub area: AreaBlocks,
    pub plan: AreaPlan,
    pub drag: DragMode,
    /// `None`: the app downloads; `Some(why)`: it does not (the browser).
    pub no_downloader: Option<&'static str>,
    /// The download list, for the Downloads row and this area's state.
    pub downloads: Status,
    /// The last thing a tap or drag said ("only blocks at the edge …").
    pub notice: Option<String>,
}

/// The page's rows.
pub fn rows(i: &AreaInfo) -> Vec<Row> {
    let empty = i.area.is_empty();
    let mut out = vec![info_row(
        "Area",
        Some(if empty {
            "drag on the globe".into()
        } else {
            summary(&i.plan)
        }),
    )];
    let other = match i.drag {
        DragMode::Draws => DragMode::Turns,
        DragMode::Turns => DragMode::Draws,
    };
    let toggle = format!("{COMMAND} drag {}", other.word());
    out.push(Row {
        label: "Dragging".into(),
        value: Some(i.drag.label().into()),
        left: Some(toggle.clone()),
        right: Some(toggle.clone()),
        confirm: Some(Activate::Command(toggle)),
    });
    let kept = i.downloads.region(&i.area.id());
    out.push(Row {
        label: "Download".into(),
        value: Some(match (kept, i.no_downloader) {
            (Some(r), _) => super::regions::progress(r),
            (None, Some(why)) => why.into(),
            (None, None) if empty => "-".into(),
            (None, None) if i.plan.tile_count() == 0 => "nothing built there".into(),
            (None, None) if i.plan.bytes > WARN_BYTES => {
                format!("{} - large", format_size(i.plan.bytes))
            }
            (None, None) => format_size(i.plan.bytes),
        }),
        left: None,
        right: None,
        confirm: Some(
            if kept.is_some() || i.no_downloader.is_some() || empty || i.plan.tile_count() == 0 {
                Activate::Disabled
            } else {
                Activate::Command(format!("{COMMAND} download"))
            },
        ),
    });
    if !empty {
        out.push(Row::action("Clear the area", format!("{COMMAND} clear")));
    }
    out.push(open_row(
        PRESETS,
        Some("ready-made, by area".into()),
        Page::Regions,
    ));
    let n = i.downloads.regions.len();
    out.push(open_row(
        "Downloads",
        Some(if n == 0 { "none".into() } else { n.to_string() }),
        Page::RegionDownloads,
    ));
    out
}

/// The text over the rows: what to do, the size and the warning.
pub fn text(i: &AreaInfo) -> Vec<String> {
    let mut out = vec![format!(
        "Drag a rectangle on the globe: it snaps to {BLOCK_KM} km blocks. Tap a block at its edge to add or remove it. Offline, a ride ends at the area's edge with a U-turn."
    )];
    if let Some(n) = &i.notice {
        out.push(n.clone());
    } else if !i.area.is_empty() && i.plan.bytes > WARN_BYTES {
        out.push(format!(
            "Large: {} on this device - more than 2 GB. Drag a smaller area if space is short.",
            format_size(i.plan.bytes)
        ));
    } else if !i.area.is_empty() && i.plan.built_blocks < i.plan.blocks {
        out.push(format!(
            "{} of the {} blocks have nothing built yet; they are left out.",
            i.plan.blocks - i.plan.built_blocks,
            i.plan.blocks
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index() -> std::sync::Arc<AreaIndex> {
        crate::region_selection::bundled_index().unwrap()
    }

    const BADEN: (f64, f64) = (48.7606, 8.2398);

    /// O1 (b): a dragged rectangle snaps outwards to whole 8 km blocks of
    /// the first corner's zone, the same blocks whichever corner comes
    /// first, named like the grid's blocks.
    #[test]
    fn a_rectangle_snaps_to_8_km_blocks() {
        let a = AreaBlocks::rect((48.70, 8.15), (48.80, 8.30)).unwrap();
        let b = AreaBlocks::rect((48.80, 8.30), (48.70, 8.15)).unwrap();
        assert_eq!(a, b);
        let z = a.zone.unwrap();
        assert_eq!(z.label(), "32N");
        // About 11 km east-west and 11 km north-south: 2 or 3 blocks
        // each way.
        assert!((4..=9).contains(&a.len()), "{}", a.len());
        for blk in &a.blocks {
            assert_eq!(blk.e_km % BLOCK_KM, 0);
            assert_eq!(blk.n_km % BLOCK_KM, 0);
        }
        // Every corner of the dragged rectangle is inside a block.
        for (la, lo) in [(48.70, 8.15), (48.80, 8.30), (48.70, 8.30), (48.80, 8.15)] {
            assert!(a.blocks.contains(&Block::at(z, la, lo)));
        }
        let blk = Block::at(z, BADEN.0, BADEN.1);
        assert!(blk.name(z).starts_with("32N/") && blk.name(z).ends_with("/8"));
        // A point and its block's middle are within the block.
        let (cl, co) = blk.centre(z);
        assert_eq!(Block::at(z, cl, co), blk);
        // A continent is refused.
        assert!(AreaBlocks::rect((40.0, 0.0), (55.0, 20.0)).is_err());
        assert!(AreaBlocks::rect((f64::NAN, 0.0), (1.0, 1.0)).is_err());
    }

    /// O1 (b): a tap adds a block next to the area, removes one at its
    /// edge, refuses one in its middle or apart from it; the same blocks
    /// give the same id.
    #[test]
    fn taps_add_and_remove_blocks_at_the_edge() {
        let mut a = AreaBlocks::rect((48.70, 8.10), (48.84, 8.30)).unwrap();
        let z = a.zone.unwrap();
        let id = a.id();
        let n = a.len();
        // The middle block of a 3 x 3 or bigger area.
        let mid = a.centre().unwrap();
        let mb = Block::at(z, mid.0, mid.1);
        if mb.neighbours().iter().all(|x| a.blocks.contains(x)) {
            assert!(matches!(a.toggle(mid.0, mid.1), Toggled::Refused(_)));
        }
        // East of the area: added, then removed again.
        let east = a.blocks.iter().map(|b| b.e_km).max().unwrap() + BLOCK_KM;
        let row = *a.blocks.iter().next().unwrap();
        let nb = Block {
            e_km: east,
            n_km: row.n_km,
        };
        let (la, lo) = nb.centre(z);
        assert_eq!(a.toggle(la, lo), Toggled::Added(nb));
        assert_eq!(a.len(), n + 1);
        assert_ne!(a.id(), id);
        assert_eq!(a.toggle(la, lo), Toggled::Removed(nb));
        assert_eq!(a.id(), id);
        // Far away: refused.
        assert!(matches!(a.toggle(47.0, 9.5), Toggled::Refused(_)));
        // An empty selection starts with the tapped block.
        let mut e = AreaBlocks::default();
        assert!(matches!(e.toggle(BADEN.0, BADEN.1), Toggled::Added(_)));
        assert_eq!(e.len(), 1);
        assert!(matches!(e.toggle(BADEN.0, BADEN.1), Toggled::Removed(_)));
        assert!(e.is_empty() && e.zone.is_none());
    }

    /// The plan counts the area index's tiles whose middle lies in the
    /// blocks (no margin, O4 (a)); a bigger rectangle holds more; the sea
    /// holds nothing.
    #[test]
    fn the_plan_counts_the_tiles_in_the_blocks() {
        let ix = index();
        let small = AreaBlocks::rect((48.74, 8.22), (48.78, 8.26)).unwrap();
        let big = AreaBlocks::rect((48.60, 8.05), (48.80, 8.40)).unwrap();
        let ps = plan(&ix, &small);
        let pb = plan(&ix, &big);
        assert!(ps.tile_count() > 0, "{ps:?}");
        assert!(ps.bytes > 0);
        // An 8 km block holds at most 64 tiles of 1 km (plus a few by the
        // projections' turn).
        assert!(ps.tile_count() <= small.len() * 72, "{}", ps.tile_count());
        assert!(pb.tile_count() > ps.tile_count());
        assert!(pb.bytes > ps.bytes);
        assert!(summary(&ps).contains("about"), "{}", summary(&ps));
        let sea = AreaBlocks::rect((45.0, -30.0), (45.05, -29.95)).unwrap();
        let p = plan(&ix, &sea);
        assert_eq!(p.tile_count(), 0);
        assert!(summary(&p).ends_with("nothing built"));
        assert!(request(&sea, &p, "Sea").is_none());
        let r = request(&small, &ps, "Area around Baden-Baden").unwrap();
        assert!(r.id.starts_with("area:32N:"));
        assert_eq!(r.estimate, ps.bytes);
        assert!(!r.far_points.is_empty());
    }

    /// The page: the area's count and size, the drag row, Download
    /// (dimmed without an area, a downloader or anything built; "large"
    /// above 2 GB with the warning in the text), Clear, the presets and
    /// the download list.
    #[test]
    fn the_page_shows_count_size_and_the_warning() {
        let mut i = AreaInfo::default();
        let r = rows(&i);
        let labels: Vec<&str> = r.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            ["Area", "Dragging", "Download", PRESETS, "Downloads"]
        );
        assert_eq!(r[0].value.as_deref(), Some("drag on the globe"));
        assert_eq!(r[2].confirm, Some(Activate::Disabled));
        assert_eq!(
            r[1].confirm,
            Some(Activate::Command("area drag turn".into()))
        );
        i.area = AreaBlocks::rect((48.74, 8.22), (48.78, 8.26)).unwrap();
        i.plan = plan(&index(), &i.area);
        let r = rows(&i);
        assert!(r[0].value.as_deref().unwrap().contains("blocks, about"));
        assert_eq!(
            r[2].confirm,
            Some(Activate::Command("area download".into()))
        );
        assert_eq!(r[3].label, "Clear the area");
        assert_eq!(text(&i).len(), 1);
        // Above 2 GB: "large" and the warning.
        i.plan.bytes = 2_400_000_000;
        let r = rows(&i);
        assert!(r[2].value.as_deref().unwrap().ends_with("- large"), "{r:?}");
        let t = text(&i);
        assert!(t[1].starts_with("Large: 2.4 GB"), "{t:?}");
        // The browser: dimmed with why.
        i.no_downloader = Some("not in the browser yet");
        assert_eq!(rows(&i)[2].confirm, Some(Activate::Disabled));
        assert_eq!(rows(&i)[2].value.as_deref(), Some("not in the browser yet"));
        for row in rows(&i) {
            assert!(row.label.chars().count() <= 24);
        }
    }
}
