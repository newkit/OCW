//! World → Regions (spec 4.7.4 *Region downloads*, milestone R-2): the
//! region picker's page model, Bevy-free and the same in both apps.
//!
//! - **Ready-made regions** above the dropdowns (4.7.4 Q10 (a)): Black
//!   Forest, Tenerife, Liechtenstein, Andorra – each a set of tiles.
//! - **The dropdowns** ([`cascade`]): country › state › Regierungsbezirk ›
//!   district, as deep as the country has built levels (Q3 (c): down to
//!   the districts). "All" is the first entry of every dropdown and means
//!   everything below the dropdown above it (choosing it selects that
//!   area); a lower dropdown appears only when the one above names an
//!   area; a level with a single built entry is folded into the path line
//!   ("Germany › Baden-Württemberg"). Only built areas are listed; how a
//!   partly built district is listed is [`listed`] (Q9).
//! - On the page a dropdown is a value row: ← / → step through its
//!   entries, Confirm opens it as a list ([`Page::RegionLevel`]).
//! - **The selection's action**: Download, Pause, Resume, Update or
//!   Delete; the download list ([`Page::RegionDownloads`]) with each
//!   region's page (pause, resume, update, cancel, delete – cancel and
//!   delete ask first, Cancel focused); the sizes with shared tiles
//!   counted once; the disk and quota lines.
//!
//! Every action is a `region …` console line (`ocw_ui::regions`).

use std::collections::BTreeMap;

use ocw_world::area_index::{Area, AreaIndex, DownloadSet, format_size, share_percent};
use ocw_worldstore::regions::{RegionRequest, RegionStatus, State, Status, disk_needed};

use super::pages::{Activate, Page, Row, info_row, open_row, short_label};
pub mod select;
pub use select::{Selection, pick_at};

/// How a partly built district is listed (spec 4.7.4 Q9). One rule,
/// [`listed`]; the picker uses [`PARTLY_BUILT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartlyBuilt {
    /// (a) Listed with its built share and size ("Landkreis Lörrach – 39 %
    /// built, 130 MB"); its download is the built part.
    WithShare,
    /// (b) Only districts built completely (95 % and more) are listed.
    OnlyComplete,
    /// (c) Listed without a note ("Landkreis Lörrach – 130 MB").
    WithoutNote,
}

/// The rule in force: 4.7.4 Q9 – decided (a) (2026-12-05, v8.34). The
/// answer is this one line.
pub const PARTLY_BUILT: PartlyBuilt = PartlyBuilt::WithShare;

/// How an area is listed: its name and the detail after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub name: String,
    /// "130 MB" or "39 % built, 130 MB".
    pub detail: String,
}

impl Listing {
    /// "Landkreis Lörrach – 39 % built, 130 MB".
    pub fn label(&self) -> String {
        format!("{} – {}", self.name, self.detail)
    }
}

/// A district: an area below its country with no built area below it.
fn is_district(index: &AreaIndex, area: &Area) -> bool {
    !area.is_country() && index.children(Some(&area.id)).is_empty()
}

/// Whether and how `area` is listed in the picker (4.7.4 Q9): only built
/// areas; a partly built district per `rule`; the levels above it always,
/// with their share where partly built.
pub fn listed(index: &AreaIndex, area: &Area, rule: PartlyBuilt) -> Option<Listing> {
    if area.tiles.is_empty() {
        return None;
    }
    let size = format_size(area.bytes);
    let share = || format!("{} % built, {size}", share_percent(area.built_share()));
    let detail = if area.fully_built() {
        size.clone()
    } else if is_district(index, area) {
        match rule {
            PartlyBuilt::WithShare => share(),
            PartlyBuilt::OnlyComplete => return None,
            PartlyBuilt::WithoutNote => size.clone(),
        }
    } else if rule == PartlyBuilt::WithoutNote {
        size.clone()
    } else {
        share()
    };
    Some(Listing {
        name: area.display_name(),
        detail,
    })
}

/// One dropdown.
#[derive(Debug, Clone, PartialEq)]
pub struct Level<'a> {
    /// "Country", "Regierungsbezirk", "Landkreis / Stadtkreis".
    pub title: String,
    /// The area whose children it lists (`None`: the countries).
    pub parent: Option<&'a Area>,
    /// The listed areas, by name ("All" comes before them).
    pub options: Vec<&'a Area>,
    /// The entry chosen; `None` = "All".
    pub chosen: Option<&'a Area>,
}

impl Level<'_> {
    /// The line choosing "All" here: the area above.
    pub fn all_line(&self) -> String {
        select_line(
            &self
                .parent
                .map_or(Selection::All, |p| Selection::Area(p.id.clone())),
        )
    }
}

/// What the dropdowns show for a selection.
#[derive(Debug, Clone, PartialEq)]
pub struct Cascade<'a> {
    /// The selection and its ancestors, folded levels included, top first.
    pub path: Vec<&'a Area>,
    pub levels: Vec<Level<'a>>,
}

impl Cascade<'_> {
    /// "Germany › Baden-Württemberg › Freiburg › Lörrach" (the names
    /// without their level's word, [`short_name`]: one line of the page).
    pub fn path_line(&self, index: &AreaIndex) -> String {
        self.path
            .iter()
            .map(|a| short_name(index, a))
            .collect::<Vec<_>>()
            .join(" › ")
    }
}

/// The listed children of `parent`.
fn children<'a>(index: &'a AreaIndex, parent: Option<&str>, rule: PartlyBuilt) -> Vec<&'a Area> {
    index
        .children(parent)
        .into_iter()
        .filter(|a| listed(index, a, rule).is_some())
        .collect()
}

/// The dropdowns for `selection` (a ready-made region: the top dropdown
/// at "All"): from the top, a level with one listed entry is folded, else
/// a dropdown; below an "All" nothing.
pub fn cascade<'a>(index: &'a AreaIndex, selection: &Selection, rule: PartlyBuilt) -> Cascade<'a> {
    let chain = match selection {
        Selection::Area(id) => index.ancestry(id),
        _ => Vec::new(),
    };
    let mut path = Vec::new();
    let mut levels = Vec::new();
    let mut parent: Option<&Area> = None;
    loop {
        let options = children(index, parent.map(|p| p.id.as_str()), rule);
        if options.is_empty() {
            break;
        }
        if options.len() == 1 {
            path.push(options[0]);
            parent = Some(options[0]);
            continue;
        }
        let chosen = options
            .iter()
            .find(|o| chain.iter().any(|c| c.id == o.id))
            .copied();
        levels.push(Level {
            title: level_title(index, parent, &options),
            parent,
            options,
            chosen,
        });
        match chosen {
            Some(a) => {
                path.push(a);
                parent = Some(a);
            }
            None => break,
        }
    }
    Cascade { path, levels }
}

/// A dropdown's title from the country's level table (local names:
/// "Regierungsbezirk", "Landkreis / Stadtkreis"); "Area" where its
/// entries are of two levels.
fn level_title(index: &AreaIndex, parent: Option<&Area>, options: &[&Area]) -> String {
    let Some(p) = parent else {
        return "Country".into();
    };
    let levels = index
        .countries
        .iter()
        .find(|c| c.iso == p.country)
        .map(|c| &c.levels);
    let name = |level: u8| {
        levels
            .and_then(|l| l.get(usize::from(level).wrapping_sub(1)))
            .map(|l| l.name.clone())
    };
    let first = options.first().map_or(p.level + 1, |c| c.level);
    if options.iter().any(|a| a.level != first) {
        return "Area".into();
    }
    name(first).unwrap_or_else(|| "Area".into())
}

/// `area`'s name without its level's word where the row or the path
/// already says it ("Regierungsbezirk Freiburg" → "Freiburg",
/// "Landkreis Lörrach" → "Lörrach"; a Stadtkreis keeps its "Stadtkreis"
/// under a "Landkreis / Stadtkreis" row only when the name does not start
/// with it). Countries and names without such a word stay whole.
pub fn short_name(index: &AreaIndex, area: &Area) -> String {
    let name = area.display_name();
    if area.level == 0 {
        return name;
    }
    let level = index
        .countries
        .iter()
        .find(|c| c.iso == area.country)
        .and_then(|c| c.levels.get(usize::from(area.level) - 1))
        .map(|l| l.name.clone())
        .unwrap_or_default();
    for word in level.split('/').map(str::trim).filter(|w| !w.is_empty()) {
        if let Some(rest) = name.strip_prefix(word).and_then(|r| r.strip_prefix(' '))
            && !rest.is_empty()
        {
            return rest.to_owned();
        }
    }
    name
}

/// `region select ID` (`all`, `ready:ID`, an area id).
pub fn select_line(sel: &Selection) -> String {
    format!("region select {}", sel.region_id())
}

/// What a selection downloads: the index's tiles of it (shared tiles
/// once), `None` for a selection the index does not have.
pub fn download_set(index: &AreaIndex, sel: &Selection) -> Option<DownloadSet> {
    if !sel.valid(index) {
        return None;
    }
    Some(match sel {
        Selection::All => index.all_below(None),
        Selection::Area(id) => index.download_set(&[id]),
        Selection::Ready(id) => index.download_set(&[id]),
    })
}

/// The selection's name for people.
pub fn name(index: &AreaIndex, sel: &Selection) -> String {
    match sel {
        Selection::All => "All countries".into(),
        Selection::Area(id) => index
            .area(id)
            .map_or_else(|| id.clone(), Area::display_name),
        Selection::Ready(id) => index
            .ready_made
            .iter()
            .find(|r| &r.id == id)
            .map_or_else(|| id.clone(), |r| r.display_name()),
    }
}

/// The download the engine gets for `sel`.
pub fn request(index: &AreaIndex, sel: &Selection) -> Option<RegionRequest> {
    let set = download_set(index, sel)?;
    Some(RegionRequest {
        id: sel.region_id(),
        name: name(index, sel),
        worlds: set
            .tiles
            .iter()
            .map(|(w, runs)| (w.clone(), runs.iter().collect()))
            .collect(),
        estimate: set.bytes,
        far_points: far_points(index, sel),
        far_km: None,
    })
}

/// Points of a selection's outline and inside it (lat, lon), about every
/// [`FAR_POINT_KM`] km: the far view's pyramid tiles around them are kept
/// with the region (spec 4.7.4 S-3b). *All countries*: none.
pub fn far_points(index: &AreaIndex, sel: &Selection) -> Vec<(f64, f64)> {
    let outline = match sel {
        Selection::All => return Vec::new(),
        Selection::Area(id) => index.area(id).map(|a| &a.outline),
        Selection::Ready(id) => index
            .ready_made
            .iter()
            .find(|r| &r.id == id)
            .map(|r| &r.outline),
    };
    let Some(outline) = outline else {
        return Vec::new();
    };
    let step_deg = FAR_POINT_KM / 111.0;
    let mut out: Vec<(f64, f64)> = Vec::new();
    let (mut lat0, mut lat1, mut lon0, mut lon1) = (90.0f64, -90.0f64, 180.0f64, -180.0f64);
    for poly in outline {
        let mut last: Option<[f64; 2]> = None;
        for &p in &poly.outer {
            lat0 = lat0.min(p[0]);
            lat1 = lat1.max(p[0]);
            lon0 = lon0.min(p[1]);
            lon1 = lon1.max(p[1]);
            if last.is_none_or(|l| (l[0] - p[0]).abs().max((l[1] - p[1]).abs()) >= step_deg) {
                out.push((p[0], p[1]));
                last = Some(p);
            }
        }
    }
    // Inside (a lattice over the box): the L1 ring reaches 30 km from the
    // outline, a wide area has more in its middle.
    if lat1 >= lat0 {
        let mut lat = lat0;
        while lat <= lat1 {
            let mut lon = lon0;
            let dlon = step_deg / lat.to_radians().cos().max(0.2);
            while lon <= lon1 {
                out.push((lat, lon));
                lon += dlon;
            }
            lat += step_deg;
        }
    }
    out
}

/// The spacing of [`far_points`] (km).
pub const FAR_POINT_KM: f64 = 8.0;

/// Whether this app can download regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Downloader {
    Available,
    /// Why not (the browser: *Keep for offline* comes with R-4).
    Missing(&'static str),
}

/// The browser's reason (spec 4.7.4 R-4, 4.7.1 Q8).
pub const BROWSER_LATER: &str = "Keep for offline comes later in the browser.";

/// What the Regions pages show.
#[derive(Debug, Clone, Copy)]
pub struct RegionsInfo<'a> {
    /// The area index shipped with the app (`None`: none in this build).
    pub index: Option<&'a AreaIndex>,
    pub selection: &'a Selection,
    pub downloads: &'a Status,
    pub downloader: Downloader,
    /// `world.cache_gb` (4.7.4 Q5): the streamed tiles' limit.
    pub cache_gb: i64,
}

impl RegionsInfo<'_> {
    /// The ids of the regions kept (downloaded) or in the list.
    fn ids(&self, only_done: bool) -> Vec<String> {
        self.downloads
            .regions
            .iter()
            .filter(|r| !only_done || r.state == Some(State::Done))
            .map(|r| r.id.clone())
            .collect()
    }
}

/// The tiles of several regions (ids as [`Selection::region_id`]),
/// shared tiles once.
pub fn union(index: &AreaIndex, ids: &[String]) -> DownloadSet {
    let mut areas: Vec<&str> = Vec::new();
    for id in ids {
        match Selection::from_region_id(id) {
            Selection::All => areas.extend(index.countries().iter().map(|a| a.id.as_str())),
            Selection::Area(_) => areas.push(id),
            Selection::Ready(_) => areas.push(&id["ready:".len()..]),
        }
    }
    index.download_set(&areas)
}

/// The bytes of `sel` not yet held by the kept regions.
fn new_bytes(index: &AreaIndex, sel: &Selection, kept: &[String]) -> u64 {
    let mut with = kept.to_vec();
    with.push(sel.region_id());
    union(index, &with)
        .bytes
        .saturating_sub(union(index, kept).bytes)
}

/// The packages' shared data a package-based download takes on top
/// (until the grid, S-3): the base of every world it touches that no
/// kept region holds.
fn base_bytes(index: &AreaIndex, set: &DownloadSet, downloads: &Status) -> u64 {
    set.tiles
        .keys()
        .filter(|w| {
            !downloads
                .regions
                .iter()
                .any(|r| r.state == Some(State::Done) && r.worlds.contains(w))
        })
        .filter_map(|w| index.world(w))
        .map(|w| w.base_bytes)
        .sum()
}

/// "40 % – 113 of 283 MB" and the like.
pub fn progress(r: &RegionStatus) -> String {
    let state = r.state.as_ref();
    match state {
        Some(State::Done) => match r.update {
            Some(u) => format!("{}, update: {}", format_size(r.total), format_size(u)),
            None => format!("{}, downloaded", format_size(r.total)),
        },
        Some(s) => format!(
            "{} % of {}, {}",
            r.percent(),
            format_size(r.total),
            s.label()
        ),
        None => format_size(r.total),
    }
}

/// The selection's action row.
fn action_row(info: &RegionsInfo, index: &AreaIndex) -> Row {
    let id = info.selection.region_id();
    let size = download_set(index, info.selection).map_or(0, |s| s.bytes);
    let r = info.downloads.region(&id);
    let line = |verb: &str| format!("region {verb} {id}");
    let cmd = |label: &str, value: String, line: String| Row {
        label: label.into(),
        value: Some(value),
        left: None,
        right: None,
        confirm: Some(Activate::Command(line)),
    };
    match r.and_then(|r| r.state.clone().map(|s| (r, s))) {
        None => {
            // A package-based download takes the packages' shared data on
            // top (until the world grid, S-2 / S-3).
            let base = download_set(index, info.selection)
                .map_or(0, |set| base_bytes(index, &set, info.downloads));
            let value = if base > 0 && info.downloader == Downloader::Available {
                format!("{} + {} package data", format_size(size), format_size(base))
            } else {
                format_size(size)
            };
            let blocked = match info.downloader {
                Downloader::Missing(_) => true,
                Downloader::Available => info.downloads.free.is_some_and(|f| {
                    f < disk_needed(new_bytes(index, info.selection, &info.ids(true)))
                }),
            };
            if blocked {
                Row {
                    label: "Download".into(),
                    value: Some(value),
                    left: None,
                    right: None,
                    confirm: Some(Activate::Disabled),
                }
            } else {
                cmd("Download", value, line("download"))
            }
        }
        Some((r, State::Queued | State::Downloading)) => cmd("Pause", progress(r), line("pause")),
        Some((r, State::Paused | State::Failed(_))) => cmd("Resume", progress(r), line("resume")),
        Some((r, State::Updating)) => cmd("Pause", progress(r), line("pause")),
        Some((r, State::Done)) => match r.update {
            Some(u) => cmd(
                "Update",
                format!("{} of {} changed", format_size(u), format_size(r.total)),
                line("update"),
            ),
            None => Row {
                label: "Delete".into(),
                value: Some(format!("{}, downloaded", format_size(r.total))),
                left: None,
                right: None,
                confirm: Some(Activate::AskRegionDelete(line("delete"))),
            },
        },
    }
}

/// The value of a dropdown row and its ← / → lines.
fn level_row(index: &AreaIndex, level: &Level, i: usize) -> Row {
    let pos = level
        .chosen
        .and_then(|c| level.options.iter().position(|o| o.id == c.id))
        .map_or(0, |p| p + 1);
    let line_at = |k: usize| match k {
        0 => level.all_line(),
        k => select_line(&Selection::Area(level.options[k - 1].id.clone())),
    };
    Row {
        label: level.title.clone(),
        value: Some(match level.chosen {
            Some(a) => short_label(&short_name(index, a), 30),
            None => "All".into(),
        }),
        left: (pos > 0).then(|| line_at(pos - 1)),
        right: (pos < level.options.len()).then(|| line_at(pos + 1)),
        confirm: Some(Activate::Open(Page::RegionLevel(i))),
    }
}

/// The Ready-made row.
fn ready_row(index: &AreaIndex, sel: &Selection) -> Row {
    let ids: Vec<&str> = index.ready_made.iter().map(|r| r.id.as_str()).collect();
    let pos = match sel {
        Selection::Ready(id) => ids.iter().position(|r| r == id).map_or(0, |p| p + 1),
        _ => 0,
    };
    let line_at = |k: usize| match k {
        0 => select_line(&Selection::All),
        k => select_line(&Selection::Ready(ids[k - 1].into())),
    };
    Row {
        label: "Ready-made".into(),
        value: Some(match pos {
            0 => "-".into(),
            k => index.ready_made[k - 1].display_name(),
        }),
        left: (pos > 0).then(|| line_at(pos - 1)),
        right: (pos < ids.len()).then(|| line_at(pos + 1)),
        confirm: Some(Activate::Open(Page::RegionReady)),
    }
}

/// The Downloads row's value: "none", "2 regions, 1 running".
fn downloads_value(s: &Status) -> String {
    match (s.regions.len(), s.running()) {
        (0, _) => "none".into(),
        (n, 0) => format!("{n} region{}", if n == 1 { "" } else { "s" }),
        (n, k) => format!("{n} region{}, {k} running", if n == 1 { "" } else { "s" }),
    }
}

/// The rows of a Regions page (`is_regions_page`); an index page whose
/// entry is gone has none (the menu goes back).
pub fn rows(page: Page, info: &RegionsInfo) -> Vec<Row> {
    let Some(index) = info.index else {
        return match page {
            Page::Regions => vec![info_row("No area index", Some("in this build".into()))],
            _ => Vec::new(),
        };
    };
    match page {
        Page::Regions => {
            let c = cascade(index, info.selection, PARTLY_BUILT);
            let mut out = vec![ready_row(index, info.selection)];
            out.extend(
                c.levels
                    .iter()
                    .enumerate()
                    .map(|(i, l)| level_row(index, l, i)),
            );
            out.push(action_row(info, index));
            out.push(open_row(
                "Downloads",
                Some(downloads_value(info.downloads)),
                Page::RegionDownloads,
            ));
            out
        }
        Page::RegionLevel(i) => {
            let c = cascade(index, info.selection, PARTLY_BUILT);
            let Some(level) = c.levels.get(i) else {
                return Vec::new();
            };
            let mark = |chosen: bool, v: String| if chosen { format!("{v} (chosen)") } else { v };
            let all_size = match level.parent {
                Some(p) => format_size(p.bytes),
                None => format_size(index.all_below(None).bytes),
            };
            let mut out = vec![Row {
                label: "All".into(),
                value: Some(mark(level.chosen.is_none(), all_size)),
                left: None,
                right: None,
                confirm: Some(Activate::CommandBack(level.all_line())),
            }];
            out.extend(level.options.iter().map(|a| {
                let l = listed(index, a, PARTLY_BUILT).expect("listed");
                Row {
                    label: short_label(&l.name, 30),
                    value: Some(mark(level.chosen.is_some_and(|c| c.id == a.id), l.detail)),
                    left: None,
                    right: None,
                    confirm: Some(Activate::CommandBack(select_line(&Selection::Area(
                        a.id.clone(),
                    )))),
                }
            }));
            out
        }
        Page::RegionReady => index
            .ready_made
            .iter()
            .map(|r| {
                let sel = Selection::Ready(r.id.clone());
                let state = info
                    .downloads
                    .region(&sel.region_id())
                    .map(progress)
                    .unwrap_or_else(|| format_size(r.bytes));
                let chosen = *info.selection == sel;
                Row {
                    label: r.display_name(),
                    value: Some(if chosen {
                        format!("{state} (chosen)")
                    } else {
                        state
                    }),
                    left: None,
                    right: None,
                    confirm: Some(Activate::CommandBack(select_line(&sel))),
                }
            })
            .collect(),
        Page::RegionDownloads => {
            if info.downloads.regions.is_empty() {
                return vec![info_row(
                    "No regions yet",
                    Some("Download on Regions".into()),
                )];
            }
            let mut out: Vec<Row> = info
                .downloads
                .regions
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    open_row(
                        &short_label(&r.name, 28),
                        Some(progress(r)),
                        Page::RegionDownload(i),
                    )
                })
                .collect();
            if info
                .downloads
                .regions
                .iter()
                .any(|r| r.state == Some(State::Done))
            {
                out.push(Row::action("Check for updates", "region check"));
            }
            out
        }
        Page::RegionDownload(i) => {
            let Some(r) = info.downloads.regions.get(i) else {
                return Vec::new();
            };
            let line = |verb: &str| format!("region {verb} {}", r.id);
            let mut out = vec![info_row("State", Some(state_value(r, info.downloads)))];
            match r.state.clone().unwrap_or(State::Queued) {
                State::Queued | State::Downloading | State::Updating => {
                    out.push(Row::action("Pause", line("pause")));
                }
                State::Paused | State::Failed(_) => {
                    out.push(Row::action("Resume", line("resume")));
                }
                State::Done => {
                    if let Some(u) = r.update {
                        out.push(Row {
                            value: Some(format!("{} changed", format_size(u))),
                            ..Row::action("Update", line("update"))
                        });
                    }
                }
            }
            // A drawn area (4.7.5 O1) is not on the Regions page.
            if !r.id.starts_with(super::offline_area::ID_PREFIX) {
                out.push(Row {
                    label: "Show on the Regions page".into(),
                    value: None,
                    left: None,
                    right: None,
                    confirm: Some(Activate::CommandBack(format!("region select {}", r.id))),
                });
            }
            if r.state == Some(State::Done) {
                out.push(Row {
                    value: Some(format_size(r.total)),
                    confirm: Some(Activate::AskRegionDelete(line("delete"))),
                    ..Row::action("Delete", String::new())
                });
            } else {
                out.push(Row {
                    value: Some(format!("{} fetched", format_size(r.done))),
                    confirm: Some(Activate::AskRegionCancel(line("cancel"))),
                    ..Row::action("Cancel the download", String::new())
                });
            }
            out
        }
        _ => Vec::new(),
    }
}

/// One region's state line, with the speed and the time left while it
/// runs, the reason when it stopped.
fn state_value(r: &RegionStatus, s: &Status) -> String {
    match (&r.state, s.speed) {
        (Some(State::Downloading | State::Updating), Some(v)) if v > 0.0 => {
            let left = r.total.saturating_sub(r.done) as f64 / v;
            format!(
                "{} % – {} of {}, {:.1} MB/s, {} left",
                r.percent(),
                format_size(r.done),
                format_size(r.total),
                v / 1e6,
                duration(left)
            )
        }
        (Some(State::Failed(why)), _) => short_label(why, 40),
        _ => progress(r),
    }
}

/// "45 s", "3 min", "1 h 05 min".
pub fn duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s < 90 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", (s + 30) / 60)
    } else {
        format!("{} h {:02} min", s / 3600, (s % 3600) / 60)
    }
}

/// The boundaries' attribution (ODbL), on the globe's bar or, without
/// the globe, in the page's status line.
pub const ATTRIBUTION: &str = "Boundaries © OpenStreetMap contributors";

/// The lines over the rows of a Regions page.
pub fn text(page: Page, info: &RegionsInfo) -> Vec<String> {
    let Some(index) = info.index else {
        return Vec::new();
    };
    match page {
        // Three paragraphs in the menu's normal width beside the globe
        // (the page-fit test): the path, the disk, the size. The globe's
        // bar under it says the pick's notice ("Not built yet") and
        // "Boundaries © OpenStreetMap contributors · Made with Natural
        // Earth".
        Page::Regions => {
            let mut out = Vec::new();
            let c = cascade(index, info.selection, PARTLY_BUILT);
            // The path line (with the folded levels) or the ready-made
            // region.
            out.push(match info.selection {
                Selection::Ready(_) => format!("Ready-made: {}", name(index, info.selection)),
                Selection::All => {
                    let n = index.countries().len();
                    format!("All {n} built countries")
                }
                Selection::Area(_) => c.path_line(index),
            });
            out.push(disk_line(info, index));
            if let Some(set) = download_set(index, info.selection) {
                let kept = info.ids(true);
                let new = new_bytes(index, info.selection, &kept);
                let held = set.bytes.saturating_sub(new);
                let mut parts = vec![format_size(set.bytes)];
                if let Some(a) = info.selection.area(index)
                    && !a.fully_built()
                {
                    parts.push(format!("{} % built", share_percent(a.built_share())));
                }
                if held > 0 && new > 0 {
                    // (The rest is here already.)
                    parts.push(format!("{} new", format_size(new)));
                }
                if let Some(v) = info.downloads.speed.filter(|v| *v > 0.0)
                    && new > 0
                {
                    parts.push(format!("about {}", duration(new as f64 / v)));
                }
                out.push(parts.join(", "));
            }
            out
        }
        Page::RegionDownloads => {
            let ids = info.ids(false);
            if ids.is_empty() {
                return vec![
                    "Regions you download ride offline and stay until you delete them.".into(),
                ];
            }
            let all = union(index, &ids);
            vec![format!(
                "{} region{}, {} together (tiles they share counted once).",
                ids.len(),
                if ids.len() == 1 { "" } else { "s" },
                format_size(all.bytes)
            )]
        }
        _ => Vec::new(),
    }
}

/// The disk and quota line.
fn disk_line(info: &RegionsInfo, index: &AreaIndex) -> String {
    if let Downloader::Missing(why) = info.downloader {
        return why.to_owned();
    }
    let new = new_bytes(index, info.selection, &info.ids(true));
    let kept = format!(
        "regions {}; tile cache {} GB",
        // (Nothing kept: "none", not the sizes' smallest "0.1 MB".)
        match info.downloads.stored {
            0 => "none".to_owned(),
            b => format_size(b),
        },
        info.cache_gb
    );
    match info.downloads.free {
        Some(free) if new > 0 && free < disk_needed(new) => format!(
            // (Size + 10 % + 200 MB, 4.7.1.)
            "Not enough space: needs {}, {} free.",
            format_size(disk_needed(new)),
            format_size(free)
        ),
        Some(free) => format!("{} free; {kept}.", format_size(free)),
        None => format!("Downloaded regions: {kept}."),
    }
}

/// The status strip of the Regions pages: what downloads.
pub fn status(info: &RegionsInfo) -> String {
    let s = info.downloads;
    if let Some(r) = s
        .regions
        .iter()
        .find(|r| matches!(r.state, Some(State::Downloading | State::Updating)))
    {
        let speed = s
            .speed
            .map(|v| format!(", {:.1} MB/s", v / 1e6))
            .unwrap_or_default();
        return format!("{}: {} %{speed}", short_label(&r.name, 32), r.percent());
    }
    if let Some(m) = &s.message {
        return short_label(m, 64);
    }
    match s
        .regions
        .iter()
        .filter(|r| r.state == Some(State::Done))
        .count()
    {
        0 => String::new(),
        n => format!(
            "{n} region{} kept for offline rides, {}",
            if n == 1 { "" } else { "s" },
            format_size(s.stored)
        ),
    }
}

/// The question before a `region delete` / `region cancel` line (Cancel
/// focused): what goes and what stays.
pub fn confirm_text(line: &str, info: &RegionsInfo) -> Vec<String> {
    let mut parts = line.split_whitespace().skip(1);
    let (verb, id) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let Some(r) = info.downloads.region(id) else {
        return vec!["This region is no longer in the list.".into()];
    };
    match verb {
        "cancel" => vec![format!(
            "Stop downloading {} and remove the {} fetched so far? Tiles other downloaded regions use stay.",
            r.name,
            format_size(r.done)
        )],
        _ => vec![format!(
            "Delete {} ({})? It no longer rides offline. Tiles other downloaded regions use stay.",
            r.name,
            format_size(r.total)
        )],
    }
}

/// Whether `page` is one of these pages.
pub fn is_regions_page(page: Page) -> bool {
    matches!(
        page,
        Page::Regions
            | Page::RegionLevel(_)
            | Page::RegionReady
            | Page::RegionDownloads
            | Page::RegionDownload(_)
            | Page::OfflineArea
    )
}

/// Regions per world (tests, the console's `region list`).
pub fn worlds_of(r: &RegionRequest) -> BTreeMap<String, usize> {
    r.worlds.iter().map(|(w, t)| (w.clone(), t.len())).collect()
}

#[cfg(test)]
mod tests;
