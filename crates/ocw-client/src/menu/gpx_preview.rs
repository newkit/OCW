//! The preview of an imported GPX (spec 2.7 *GPX routes for hosted rides*,
//! stages 2 and 3): one model for both apps and both pages – the desktop's
//! Host a ride → *Import GPX …* (`crate::gpx_host`, action *Host this
//! route*) and the browser's import (this module's [`GpxPreviewState`],
//! action *Ride this route*). While the import runs, "fetching N of M map
//! blocks"; then a north-up map of the matched route with its road and
//! off-road parts in their own colours ([`GpxPreview::map`], drawn by
//! `ocw_map::ride::render_marked`), the report ([`GpxPreview::lines`]:
//! distance, climb, the share on roads, the off-road parts, the cut at
//! the world's edge, the trimming near home, the thinning, the map blocks
//! fetched), the name (editable), the *Trim near home* switch (G3: on by
//! default; off imports again without trimming), for a track that leaves
//! the built world and comes back the host's question *After a gap*
//! (spec 4.7.5 Q5 (c): ride on over the built roads, end the route at the
//! gap, or ride one part only – changing it imports again) and the page's
//! action ([`preview_rows`] with the page's [`PreviewActions`]).
//!
//! Pure: the app runs the import (the browser over its `fetch()` and the
//! page's chunk store, the desktop in the background over its files or
//! HTTP) and fills the state; the browser page's console lines
//! ([`NAME_COMMAND`], [`TRIM_COMMAND`], [`RIDE_COMMAND`],
//! [`CANCEL_COMMAND`]) are handled by `ocw_ui::gpx_preview`, which hands
//! *ride*, *import again* and *cancel* back to the app as requests; the
//! desktop's `host.gpx …` lines by the desktop.

use ocw_render::menu::MenuMap;
use ocw_world::gpx_import::{GapChoice, GpxImport};
use ocw_worldstore::stream::grid::gpx::GridGpxImport;

use super::pages::{Activate, Row, info_row, short_label};
use super::routes::{km, route_value};

/// Starts typing the route's name (Enter keeps it, Esc drops it).
pub const NAME_COMMAND: &str = "gpx.name";
/// `gpx.trim on|off|toggle`: trim near home (G3), importing again.
pub const TRIM_COMMAND: &str = "gpx.trim";
/// `gpx.gap ride-on|end|part N|next|prev`: what the route does after a
/// gap in the built world (spec 4.7.5 Q5 (c)), importing again.
pub const GAP_COMMAND: &str = "gpx.gap";
/// Keeps the route and rides it.
pub const RIDE_COMMAND: &str = "gpx.ride";
/// Drops the import.
pub const CANCEL_COMMAND: &str = "gpx.cancel";
/// The browser's *Import GPX …*: the page's file chooser (a `.gpx` file
/// dropped onto the page does the same).
pub const IMPORT_FILE_COMMAND: &str = "ride.import-gpx-file";
/// `ride.imported-route KEY`: rides a kept imported route.
pub const IMPORTED_COMMAND: &str = "ride.imported-route";

/// Points of the preview line the map gets at most (a 300 km route has
/// 12 000 at 25 m; the 320 px picture needs far fewer).
pub const MAP_MAX_POINTS: usize = 2_000;

/// The map's caption: none – the report says which parts are orange (the
/// page fits the panel with the longest report).
pub const MAP_CAPTION: &str = "";

/// What the preview shows of a finished import (both apps).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpxPreview {
    /// The units of the report.
    pub units: ocw_render::hud::Units,
    /// The route's name (the GPX track's, edited by the rider).
    pub name: String,
    /// The GPX file's name.
    pub file: String,
    /// The world it was matched on, for people ("Liechtenstein").
    pub world: String,
    pub length_m: f64,
    pub climb_m: f64,
    /// Share of the GPS track on the roads (0 – 100).
    pub on_road_pct: f64,
    /// The off-road parts kept (`track` steps, G1 (b)) and their length (m).
    pub off_road_parts: usize,
    pub off_road_m: f64,
    /// The cut at the edge of the built world ("leaves the built world
    /// after 41 km near Vaduz; the last 23 km are not built yet", spec
    /// 4.7.5 E5), one line each; empty: none.
    pub cut: Vec<String>,
    /// What the trim near home took (G3); `None`: nothing trimmed.
    pub trimmed: Option<String>,
    /// The thinning (G4); `None`: not thinned.
    pub thinned: Option<String>,
    /// Map blocks fetched for it, of the zone's.
    pub blocks: (usize, usize),
    /// The trim near home was on (the row's value; switching it imports
    /// again).
    pub trim_near_home: bool,
    /// The route as latitude / longitude (thinned to [`MAP_MAX_POINTS`]),
    /// and which points are on an off-road part.
    pub track: Vec<[f64; 2]>,
    pub offroad: Vec<bool>,
    /// The parts of the GPX not ridden – not built yet (spec 4.7.5 W3 (a):
    /// before the start, the gaps, after the end), thinned, for the map.
    pub outside: Vec<Vec<[f64; 2]>>,
    /// The track's parts inside the built world ("0 – 12 km"); two or
    /// more: the track leaves the built world and comes back, and the
    /// host is asked what the route does (spec 4.7.5 Q5 (c)).
    pub parts: Vec<String>,
    /// What was chosen for the gaps (the row's value).
    pub gap: GapChoice,
}

impl GpxPreview {
    /// The preview of `imp` (matched on `world`, `blocks` of the zone's
    /// fetched) from the file `file`.
    pub fn of(
        imp: &GpxImport,
        file: &str,
        world: &str,
        blocks: (usize, usize),
        trim_near_home: bool,
    ) -> Self {
        let (track, offroad) = thin_marked(&imp.preview, &imp.preview_offroad, MAP_MAX_POINTS);
        let parts: Vec<String> = imp
            .cut
            .as_ref()
            .map(|c| c.parts.iter().map(|p| p.span()).collect())
            .unwrap_or_default();
        let gap = if parts.len() >= 2 {
            imp.gap
        } else {
            GapChoice::RideOn
        };
        Self {
            units: Default::default(),
            parts,
            gap,
            name: imp.name.clone(),
            file: file.to_owned(),
            world: world.to_owned(),
            length_m: imp.length_m(),
            climb_m: imp.climb_m,
            on_road_pct: imp.matched.matched_pct,
            off_road_parts: imp.off_road_parts(),
            off_road_m: imp.off_road_m(),
            // Asked about a gap: the parts are in the question, the cut in
            // one short line (the page keeps its height; the console's
            // report has the whole cut).
            cut: match &imp.cut {
                Some(c) if c.parts.len() >= 2 => vec![gap_note(c, ocw_render::hud::Units::Metric)],
                Some(c) => c.lines(),
                None => Vec::new(),
            },
            trimmed: imp.trimmed.line(),
            thinned: imp
                .thinned
                .map(|t| format!("Thinned to {} points ({:.0} m).", t.to, t.tolerance_m)),
            blocks,
            trim_near_home,
            track,
            offroad,
            outside: imp
                .cut
                .as_ref()
                .map(|c| {
                    c.outside()
                        .iter()
                        .map(|g| thin_marked(g, &[], MAP_MAX_POINTS / 4).0)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// The preview of a grid import (both apps import over the grid) of
    /// the file `file`, made with `trim_near_home`.
    pub fn of_grid(imp: &GridGpxImport, file: &str, trim_near_home: bool) -> Self {
        Self::of(
            &imp.import,
            file,
            &imp.world_name,
            (imp.blocks.len(), imp.zone_blocks),
            trim_near_home,
        )
    }

    /// The report as the page's text.
    pub fn lines(&self) -> Vec<String> {
        let head = format!(
            "{}, {} up, {:.0} % on roads; {}",
            km(self.length_m, self.units),
            self.units.height_text(self.climb_m),
            self.on_road_pct,
            match self.off_road_parts {
                0 => "no off-road part.".to_owned(),
                n => format!(
                    "{n} off-road part{} ({}) in orange.",
                    if n == 1 { "" } else { "s" },
                    km(self.off_road_m, self.units),
                ),
            }
        );
        let mut notes: Vec<String> = self.cut.iter().map(|l| sentence(l)).collect();
        if self.asks_gap() {
            // Asked about a gap (spec 4.7.5 Q5 (c)): the row is the
            // question and the cut one line of what the answer does; with
            // the trimming that is all, so the page keeps its height with
            // the extra row (the import's full report, in the console and
            // the log, has the rest).
            notes.extend(self.trimmed.iter().map(|l| sentence(l)));
            return vec![head, notes.join(" ")];
        }
        if !self.outside.is_empty() {
            notes.push("What is not built yet is dashed grey.".into());
        }
        notes.extend(self.trimmed.iter().map(|l| sentence(l)));
        notes.extend(self.thinned.clone());
        notes.push(format!(
            "{} of {} map blocks fetched.",
            self.blocks.0, self.blocks.1
        ));
        vec![head, notes.join(" ")]
    }

    /// The track leaves the built world and comes back: the host is asked
    /// (spec 4.7.5 Q5 (c)).
    pub fn asks_gap(&self) -> bool {
        self.parts.len() >= 2
    }

    /// The preview map: the route north up, its off-road parts in their
    /// own colour (miles with `imperial`).
    pub fn map(&self, imperial: bool) -> Option<MenuMap> {
        (self.track.len() >= 2).then(|| MenuMap {
            caption: MAP_CAPTION.into(),
            track: self.track.clone(),
            imperial,
            offroad: self.offroad.clone(),
            outside: self.outside.clone(),
        })
    }
}

/// What the answer to *After a gap* does, in one line for the preview
/// (spec 4.7.5 Q5 (c)).
pub fn gap_note(c: &ocw_world::gpx_import::CoverageCut, units: ocw_render::hud::Units) -> String {
    match c.choice {
        GapChoice::Part(k) => format!("only part {} of {} is ridden", k + 1, c.parts.len()),
        GapChoice::EndAtGap => format!(
            "the route ends where the track first leaves the built world, after {}",
            km(c.leaves_at_m, units)
        ),
        GapChoice::RideOn => match c.gaps.iter().find(|g| !g.bridged) {
            Some(g) => format!(
                "no built road joins the gap after {}: the route ends there",
                km(g.leaves_at_m, units)
            ),
            None => format!(
                "the {} not built yet between its parts are ridden on the built roads",
                km(c.gaps.iter().map(|g| g.length_m()).sum(), units)
            ),
        },
    }
}

/// A line of the report as a sentence (capital first letter, a full stop).
pub fn sentence(l: &str) -> String {
    let l = l.trim();
    let mut c = l.chars();
    let mut s = match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect::<String>(),
        None => return String::new(),
    };
    if !s.ends_with('.') {
        s.push('.');
    }
    s
}

/// `track` with its marks thinned to at most about `max` points by a
/// stride, keeping the ends and every point where the mark changes (the
/// off-road parts keep their ends).
pub fn thin_marked(track: &[(f64, f64)], marks: &[bool], max: usize) -> (Vec<[f64; 2]>, Vec<bool>) {
    let mark = |i: usize| marks.get(i).copied().unwrap_or(false);
    let step = track.len().div_ceil(max.max(2)).max(1);
    let mut pts = Vec::new();
    let mut out_marks = Vec::new();
    for (i, &(lat, lon)) in track.iter().enumerate() {
        let edge =
            i == 0 || i + 1 == track.len() || mark(i) != mark(i - 1) || mark(i) != mark(i + 1);
        if edge || i % step == 0 {
            pts.push([lat, lon]);
            out_marks.push(mark(i));
        }
    }
    (pts, out_marks)
}

/// "fetching 3 of 12 map blocks" (or the world being chosen).
pub fn progress(done: usize, total: usize) -> String {
    if total == 0 {
        "finding the world".into()
    } else {
        format!("fetching {done} of {total} map blocks")
    }
}

/// What a preview page's rows do: the console lines of its *Name* and
/// *Trim near home* rows and its action (the desktop's *Host this route*,
/// the browser's *Ride this route*).
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewActions {
    /// The *Name* row's line (starts typing or asks for the name).
    pub rename: String,
    /// The *Trim near home* row's command: `TRIM on|off`.
    pub trim: String,
    /// The *After a gap* row's command: `GAP ride-on|end|part N`.
    pub gap: String,
    /// The action row's label and what it does.
    pub go_label: String,
    pub go: Activate,
}

/// The rows of a finished import: *Name* (the name being typed, if it
/// is), *Trim near home* and the page's action with the route's length
/// and climb. Back keeps the preview (the next import replaces it;
/// `gpx.cancel` / `host.gpx cancel` drop it) – with the longest report
/// a *Cancel* row would not fit the panel.
pub fn preview_rows(p: &GpxPreview, typing: Option<&str>, a: &PreviewActions) -> Vec<Row> {
    let trim = if p.trim_near_home { "on" } else { "off" };
    let toggle = format!("{} {}", a.trim, if p.trim_near_home { "off" } else { "on" });
    let mut rows = vec![
        Row {
            label: "Name".into(),
            value: Some(typing.map_or_else(|| short_label(&p.name, 28), str::to_owned)),
            left: None,
            right: None,
            confirm: Some(Activate::Command(a.rename.clone())),
        },
        Row {
            label: "Trim near home".into(),
            value: Some(trim.into()),
            left: Some(toggle.clone()),
            right: Some(toggle.clone()),
            confirm: Some(Activate::Command(toggle)),
        },
    ];
    if p.asks_gap() {
        rows.push(gap_row(p, &a.gap));
    }
    rows.push(Row {
        label: a.go_label.clone(),
        value: Some(route_value(p.length_m, Some(p.climb_m), p.units)),
        left: None,
        right: None,
        confirm: Some(a.go.clone()),
    });
    rows
}

/// The host's question as a row (spec 4.7.5 Q5 (c)): *After a gap* with
/// the choice; left / right and Enter step through ride on, end at the
/// gap, part 1, part 2, … (each imports again).
pub fn gap_row(p: &GpxPreview, command: &str) -> Row {
    let n = p.parts.len();
    let line = |c: GapChoice| format!("{command} {}", c.word());
    Row {
        label: "After a gap".into(),
        value: Some(match p.gap {
            GapChoice::Part(k) => format!(
                "{}: {}",
                p.gap.label(n),
                p.parts.get(k).map_or("", String::as_str)
            ),
            c => c.label(n),
        }),
        left: Some(line(p.gap.step(n, false))),
        right: Some(line(p.gap.step(n, true))),
        confirm: Some(Activate::Command(line(p.gap.step(n, true)))),
    }
}

/// The browser page's action: *Ride this route*.
pub fn ride_actions() -> PreviewActions {
    PreviewActions {
        rename: NAME_COMMAND.into(),
        trim: TRIM_COMMAND.into(),
        gap: GAP_COMMAND.into(),
        go_label: "Ride this route".into(),
        go: Activate::Run(RIDE_COMMAND.into()),
    }
}

/// Where the import is.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum GpxPhase {
    /// Nothing imported.
    #[default]
    Idle,
    /// The file is being read.
    Reading {
        file: String,
    },
    /// The map blocks along the track are fetched (`done` of `total`).
    Fetching {
        file: String,
        done: usize,
        total: usize,
    },
    Ready(Box<GpxPreview>),
    Failed {
        file: String,
        error: String,
    },
}

/// The preview page's state, filled by the app.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpxPreviewState {
    pub phase: GpxPhase,
    /// The name as typed, with its cursor (`None`: not typing).
    pub typing: Option<String>,
    /// The last line about keeping the route ("not kept: the browser's
    /// storage is full").
    pub note: Option<String>,
}

impl GpxPreviewState {
    /// The finished import's preview.
    pub fn preview(&self) -> Option<&GpxPreview> {
        match &self.phase {
            GpxPhase::Ready(p) => Some(&**p),
            _ => None,
        }
    }

    pub fn preview_mut(&mut self) -> Option<&mut GpxPreview> {
        match &mut self.phase {
            GpxPhase::Ready(p) => Some(&mut **p),
            _ => None,
        }
    }

    /// The import is running (reading or fetching).
    pub fn busy(&self) -> bool {
        matches!(
            self.phase,
            GpxPhase::Reading { .. } | GpxPhase::Fetching { .. }
        )
    }
}

fn cancel_row(line: &str) -> Row {
    Row {
        label: "Cancel".into(),
        value: None,
        left: None,
        right: None,
        confirm: Some(Activate::CommandBack(line.into())),
    }
}

/// The page's rows: progress or the error with *Cancel*; a finished
/// import's name, *Trim near home*, *Ride this route* and *Cancel*.
pub fn rows(state: &GpxPreviewState) -> Vec<Row> {
    match &state.phase {
        // (The app's *Import GPX …* row opens it; the desktop's comes from
        // its own list.)
        GpxPhase::Idle => vec![info_row("No GPX imported", None)],
        GpxPhase::Reading { file } => vec![
            info_row("Reading", Some(short_label(file, 24))),
            cancel_row(CANCEL_COMMAND),
        ],
        GpxPhase::Fetching { done, total, .. } => vec![
            info_row("Map blocks", Some(format!("{done} of {total}"))),
            cancel_row(CANCEL_COMMAND),
        ],
        GpxPhase::Failed { .. } => vec![cancel_row(CANCEL_COMMAND)],
        GpxPhase::Ready(p) => preview_rows(p, state.typing.as_deref(), &ride_actions()),
    }
}

/// The page's text: the progress, the error, or the report.
pub fn text(state: &GpxPreviewState) -> Vec<String> {
    let mut out = match &state.phase {
        GpxPhase::Idle => vec![
            "Choose a GPX file (or drop one onto the page) to ride it on this world's roads."
                .into(),
        ],
        GpxPhase::Reading { file } => vec![format!("Reading {file} ...")],
        GpxPhase::Fetching { file, done, total } => {
            vec![format!("{file}: {} ...", progress(*done, *total))]
        }
        GpxPhase::Failed { file, error } => vec![format!("{file} was not imported: {error}")],
        GpxPhase::Ready(p) => p.lines(),
    };
    if let Some(n) = &state.note {
        out.push(n.clone());
    }
    out
}

/// The map beside the report (a finished import only).
pub fn map(state: &GpxPreviewState, imperial: bool) -> Option<MenuMap> {
    state.preview()?.map(imperial)
}

/// One of the rider's kept imported routes as Navi → Routes lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedEntry {
    pub key: String,
    pub name: String,
    pub length_m: f64,
    pub climb_m: f64,
}

/// `ride.imported-route "KEY"`.
pub fn imported_line(key: &str) -> String {
    format!("{IMPORTED_COMMAND} \"{key}\"")
}

/// The rider's imported routes: length, climb and *imported*.
pub fn imported_rows(entries: &[ImportedEntry], units: ocw_render::hud::Units) -> Vec<Row> {
    entries
        .iter()
        .map(|r| Row {
            label: short_label(&r.name, 24),
            value: Some(format!(
                "{}, imported",
                route_value(r.length_m, Some(r.climb_m), units)
            )),
            left: None,
            right: None,
            confirm: Some(Activate::Ask(imported_line(&r.key))),
        })
        .collect()
}

/// The *Import GPX …* row of Navi → Routes.
pub fn import_row() -> Row {
    Row {
        label: "Import GPX ...".into(),
        value: None,
        left: None,
        right: None,
        confirm: Some(Activate::Command(IMPORT_FILE_COMMAND.into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview() -> GpxPreview {
        GpxPreview {
            units: Default::default(),
            name: "Ada's strip ride".into(),
            file: "strip.gpx".into(),
            world: "Liechtenstein made-up strip".into(),
            length_m: 35_960.0,
            climb_m: 361.0,
            on_road_pct: 97.2,
            off_road_parts: 1,
            off_road_m: 1_200.0,
            cut: vec![
                "leaves the built world after 41.0 km near Vaduz; the last 23.0 km are not built yet"
                    .into(),
            ],
            trimmed: Some("trimmed near home: the start by 500 m".into()),
            thinned: None,
            blocks: (3, 4),
            track: vec![[47.1, 9.5], [47.11, 9.51], [47.12, 9.5]],
            offroad: vec![false, true, false],
            outside: vec![vec![[47.12, 9.5], [47.13, 9.52]]],
            trim_near_home: true,
            parts: Vec::new(),
            gap: GapChoice::RideOn,
        }
    }

    #[test]
    fn the_progress_shows_the_blocks_and_cancel() {
        let s = GpxPreviewState {
            phase: GpxPhase::Fetching {
                file: "ride.gpx".into(),
                done: 2,
                total: 3,
            },
            ..Default::default()
        };
        assert!(s.busy());
        let r = rows(&s);
        assert_eq!(r[0].value.as_deref(), Some("2 of 3"));
        assert_eq!(
            r[1].confirm,
            Some(Activate::CommandBack(CANCEL_COMMAND.into()))
        );
        assert_eq!(text(&s), ["ride.gpx: fetching 2 of 3 map blocks ..."]);
        assert!(map(&s, false).is_none());
    }

    #[test]
    fn a_finished_import_shows_its_report_map_and_choices() {
        let mut s = GpxPreviewState {
            phase: GpxPhase::Ready(Box::new(preview())),
            ..Default::default()
        };
        let r = rows(&s);
        let labels: Vec<&str> = r.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["Name", "Trim near home", "Ride this route"]);
        assert_eq!(r[0].value.as_deref(), Some("Ada's strip ride"));
        assert_eq!(r[1].value.as_deref(), Some("on"));
        assert_eq!(r[1].confirm, Some(Activate::Command("gpx.trim off".into())));
        assert_eq!(r[2].value.as_deref(), Some("36.0 km, 361 m up"));
        assert_eq!(r[2].confirm, Some(Activate::Run(RIDE_COMMAND.into())));
        let t = text(&s);
        assert_eq!(
            t[0],
            "36.0 km, 361 m up, 97 % on roads; 1 off-road part (1.2 km) in orange."
        );
        assert!(t[1].starts_with("Leaves the built world after 41.0 km near Vaduz"));
        assert!(t[1].contains("What is not built yet is dashed grey."));
        assert!(t[1].contains("Trimmed near home: the start by 500 m."));
        assert!(t[1].ends_with("3 of 4 map blocks fetched."));
        let m = map(&s, true).unwrap();
        assert_eq!(m.offroad, [false, true, false]);
        assert_eq!(m.outside.len(), 1, "the part not built yet on the map");
        assert_eq!(m.caption, MAP_CAPTION);
        assert!(m.imperial);
        // While typing the name, the row shows the field.
        s.typing = Some("Ada's_".into());
        assert_eq!(rows(&s)[0].value.as_deref(), Some("Ada's_"));
        // A note about keeping it comes last.
        s.note = Some("Not kept: the storage is full.".into());
        assert_eq!(text(&s).last().unwrap(), "Not kept: the storage is full.");
    }

    #[test]
    fn a_failed_import_says_why() {
        let s = GpxPreviewState {
            phase: GpxPhase::Failed {
                file: "far.gpx".into(),
                error: "this GPX lies entirely outside every known world: the nearest is Liechtenstein (32N), 120 km away".into(),
            },
            ..Default::default()
        };
        assert!(text(&s)[0].starts_with(
            "far.gpx was not imported: this GPX lies entirely outside every known world"
        ));
        assert_eq!(rows(&s).len(), 1);
    }

    #[test]
    fn a_route_text_is_renamed() {
        let t = "ocw-graph-route 1\n# gpx-source k.source.gpx\nname Ada's strip ride\npackage strip 00000000000000aa\nedge 1 0.0 10.0\n";
        let r = ocw_world::gpx_import::rename_route_text(t, "Morning #1\nloop");
        assert_eq!(
            r,
            "ocw-graph-route 1\n# gpx-source k.source.gpx\nname Morning #1 loop\npackage strip 00000000000000aa\nedge 1 0.0 10.0\n"
        );
    }

    /// The desktop's *Host this route* and the browser's *Ride this
    /// route* are the same rows with another action.
    #[test]
    fn both_pages_share_the_rows_with_their_own_action() {
        let p = preview();
        let host = PreviewActions {
            rename: "host.gpx rename".into(),
            trim: "host.gpx trim".into(),
            gap: "host.gpx gap".into(),
            go_label: "Host this route".into(),
            go: Activate::Command("host.gpx host".into()),
        };
        let h = preview_rows(&p, None, &host);
        let r = preview_rows(&p, None, &ride_actions());
        assert_eq!(h.len(), r.len());
        for i in 0..2 {
            assert_eq!(h[i].label, r[i].label);
            assert_eq!(h[i].value, r[i].value);
        }
        assert_eq!(h[2].label, "Host this route");
        assert_eq!(r[2].label, "Ride this route");
        assert_eq!(h[2].value, r[2].value);
        assert_eq!(
            h[1].confirm,
            Some(Activate::Command("host.gpx trim off".into()))
        );
    }

    #[test]
    fn a_long_preview_is_thinned_keeping_the_off_road_ends() {
        let track: Vec<(f64, f64)> = (0..12_000).map(|i| (47.0 + i as f64 * 1e-5, 9.0)).collect();
        let marks: Vec<bool> = (0..12_000).map(|i| (5_001..5_100).contains(&i)).collect();
        let (pts, m) = thin_marked(&track, &marks, MAP_MAX_POINTS);
        assert!(pts.len() <= MAP_MAX_POINTS + 8, "{}", pts.len());
        assert_eq!(pts.len(), m.len());
        assert_eq!(pts.first(), Some(&[47.0, 9.0]));
        assert_eq!(pts.last().map(|p| p[0]), Some(47.0 + 11_999.0 * 1e-5));
        // The off-road part's first and last points are kept, marked.
        let off: Vec<f64> = pts
            .iter()
            .zip(&m)
            .filter(|(_, o)| **o)
            .map(|(p, _)| p[0])
            .collect();
        assert!(off.contains(&(47.0 + 5_001.0 * 1e-5)));
        assert!(off.contains(&(47.0 + 5_099.0 * 1e-5)));
    }

    #[test]
    fn imported_routes_are_listed_and_ride_on_choice() {
        let r = imported_rows(
            &[ImportedEntry {
                key: "adas-strip-ride".into(),
                name: "Ada's strip ride".into(),
                length_m: 12_400.0,
                climb_m: 80.0,
            }],
            ocw_render::hud::Units::Metric,
        );
        assert_eq!(r[0].value.as_deref(), Some("12.4 km, 80 m up, imported"));
        assert_eq!(
            r[0].confirm,
            Some(Activate::Ask(
                "ride.imported-route \"adas-strip-ride\"".into()
            ))
        );
        assert_eq!(
            import_row().confirm,
            Some(Activate::Command(IMPORT_FILE_COMMAND.into()))
        );
    }
}
