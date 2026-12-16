//! The preview of an imported GPX (spec 2.7 *GPX routes for hosted rides*,
//! stages 2 and 3), the same model in both apps: while the import runs,
//! "fetching N of M map blocks"; then a north-up map of the matched route
//! with its road and off-road parts in their own colours, the report
//! (distance, climb, the share on roads, the cut at the world's edge, the
//! trimming near home, the thinning, the map blocks fetched), the name
//! (editable), the *Trim near home* switch (G3: on by default; off imports
//! again without trimming), then *Ride this route* or *Cancel*.
//!
//! Pure: the app runs the import (the browser over its `fetch()` and the
//! page's chunk store, the desktop over its files or HTTP) and fills the
//! [`GpxPreviewState`]; the rows' console lines ([`NAME_COMMAND`],
//! [`TRIM_COMMAND`], [`RIDE_COMMAND`], [`CANCEL_COMMAND`]) are handled by
//! `ocw_ui::gpx_preview`, which hands *ride*, *import again* and *cancel*
//! back to the app as requests.

use ocw_render::menu::MenuMap;
use ocw_worldstore::stream::grid::gpx::GridGpxImport;

use super::pages::{Activate, Row, info_row, short_label};
use super::routes::{km, route_value};

/// Starts typing the route's name (Enter keeps it, Esc drops it).
pub const NAME_COMMAND: &str = "gpx.name";
/// `gpx.trim on|off|toggle`: trim near home (G3), importing again.
pub const TRIM_COMMAND: &str = "gpx.trim";
/// Keeps the route and rides it.
pub const RIDE_COMMAND: &str = "gpx.ride";
/// Drops the import.
pub const CANCEL_COMMAND: &str = "gpx.cancel";
/// The browser's *Import GPX …*: the page's file chooser (a `.gpx` file
/// dropped onto the page does the same).
pub const IMPORT_FILE_COMMAND: &str = "ride.import-gpx-file";
/// `ride.imported-route KEY`: rides a kept imported route.
pub const IMPORTED_COMMAND: &str = "ride.imported-route";
/// The map's caption.
pub const MAP_CAPTION: &str = "Route (north up): road blue, off-road orange";

/// What the preview shows of a finished import.
#[derive(Debug, Clone, PartialEq)]
pub struct GpxPreview {
    /// The route's name (the GPX track's, edited by the rider).
    pub name: String,
    /// The world it was matched on ("Liechtenstein").
    pub world_name: String,
    pub length_m: f64,
    pub climb_m: f64,
    /// The share of the GPS track on the roads (0 – 100).
    pub on_road_pct: f64,
    /// The off-road parts kept (G1 (b)).
    pub off_road_parts: usize,
    /// The cut at the world's edge (G2), one line each; empty: none.
    pub cut: Vec<String>,
    /// The trimming near home (G3); `None`: nothing trimmed.
    pub trimmed: Option<String>,
    /// The thinning (G4); `None`: not thinned.
    pub thinned: Option<String>,
    /// Map blocks fetched for it, of the world's.
    pub blocks: (usize, usize),
    /// The matched route (latitude, longitude) and, per point, whether it
    /// lies on an off-road part.
    pub track: Vec<[f64; 2]>,
    pub off_road: Vec<bool>,
    /// The import's option (G3): trimmed near home.
    pub trim_near_home: bool,
}

impl GpxPreview {
    /// The preview of a grid import made with `trim_near_home`.
    pub fn of(imp: &GridGpxImport, trim_near_home: bool) -> Self {
        let i = &imp.import;
        Self {
            name: i.name.clone(),
            world_name: imp.world_name.clone(),
            length_m: i.length_m(),
            climb_m: i.climb_m,
            on_road_pct: i.matched.matched_pct,
            off_road_parts: i.matched.off_road.len(),
            cut: i.cut.as_ref().map(|c| c.lines()).unwrap_or_default(),
            trimmed: i.trimmed.line(),
            thinned: i.thinned.map(|t| {
                format!(
                    "thinned from {} to {} points (within {:.1} m)",
                    t.from, t.to, t.tolerance_m
                )
            }),
            blocks: (imp.blocks.len(), imp.zone_blocks),
            track: i.preview.iter().map(|&(lat, lon)| [lat, lon]).collect(),
            off_road: i.preview_off_road.clone(),
            trim_near_home,
        }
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
    Ready(GpxPreview),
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
            GpxPhase::Ready(p) => Some(p),
            _ => None,
        }
    }

    pub fn preview_mut(&mut self) -> Option<&mut GpxPreview> {
        match &mut self.phase {
            GpxPhase::Ready(p) => Some(p),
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

/// "fetching 2 of 3 map blocks".
pub fn fetching_line(done: usize, total: usize) -> String {
    format!("fetching {done} of {total} map blocks")
}

fn cancel_row() -> Row {
    Row {
        label: "Cancel".into(),
        value: None,
        left: None,
        right: None,
        confirm: Some(Activate::CommandBack(CANCEL_COMMAND.into())),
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
            cancel_row(),
        ],
        GpxPhase::Fetching { done, total, .. } => vec![
            info_row("Map blocks", Some(format!("{done} of {total}"))),
            cancel_row(),
        ],
        GpxPhase::Failed { .. } => vec![cancel_row()],
        GpxPhase::Ready(p) => {
            let name = state
                .typing
                .clone()
                .unwrap_or_else(|| short_label(&p.name, 24));
            let trim = if p.trim_near_home { "on" } else { "off" };
            vec![
                Row {
                    label: "Name".into(),
                    value: Some(name),
                    left: None,
                    right: None,
                    confirm: Some(Activate::Command(NAME_COMMAND.into())),
                },
                Row {
                    label: "Trim near home".into(),
                    value: Some(trim.into()),
                    left: Some(format!("{TRIM_COMMAND} toggle")),
                    right: Some(format!("{TRIM_COMMAND} toggle")),
                    confirm: Some(Activate::Command(format!("{TRIM_COMMAND} toggle"))),
                },
                Row {
                    label: "Ride this route".into(),
                    value: Some(route_value(p.length_m, Some(p.climb_m))),
                    left: None,
                    right: None,
                    confirm: Some(Activate::Run(RIDE_COMMAND.into())),
                },
                cancel_row(),
            ]
        }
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
            vec![format!("{file}: {} ...", fetching_line(*done, *total))]
        }
        GpxPhase::Failed { file, error } => vec![format!("{file} was not imported: {error}")],
        GpxPhase::Ready(p) => {
            let mut v = vec![format!(
                "{}, {:.0} m climbing, {:.0} % on roads{}.",
                km(p.length_m),
                p.climb_m,
                p.on_road_pct,
                match p.off_road_parts {
                    0 => String::new(),
                    1 => ", 1 off-road part kept".into(),
                    n => format!(", {n} off-road parts kept"),
                }
            )];
            v.extend(p.cut.iter().map(|l| sentence(l)));
            v.extend(p.trimmed.as_deref().map(sentence));
            v.extend(p.thinned.as_deref().map(sentence));
            v.push(format!(
                "On {}: {} of {} map blocks fetched.",
                p.world_name, p.blocks.0, p.blocks.1
            ));
            v
        }
    };
    if let Some(n) = &state.note {
        out.push(n.clone());
    }
    out
}

/// "leaves this world …" → "Leaves this world ….".
fn sentence(l: &str) -> String {
    let mut c = l.trim().chars();
    let mut s: String = c
        .next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default();
    if !s.ends_with('.') {
        s.push('.');
    }
    s
}

/// The map beside the report (a finished import only).
pub fn map(state: &GpxPreviewState, imperial: bool) -> Option<MenuMap> {
    let p = state.preview()?;
    (p.track.len() >= 2).then(|| MenuMap {
        caption: MAP_CAPTION.into(),
        track: p.track.clone(),
        imperial,
        off_road: p.off_road.clone(),
    })
}

/// The route text with the name `name` (its `name` line replaced; the
/// rider renamed it in the preview).
pub fn renamed(route_text: &str, name: &str) -> String {
    let clean = name.replace(['\n', '\r', '#'], " ");
    let clean = clean.trim();
    let mut done = false;
    let mut out = String::with_capacity(route_text.len() + clean.len());
    for l in route_text.lines() {
        if !done && l.starts_with("name ") {
            out.push_str("name ");
            out.push_str(clean);
            done = true;
        } else {
            out.push_str(l);
        }
        out.push('\n');
    }
    out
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
pub fn imported_rows(entries: &[ImportedEntry]) -> Vec<Row> {
    entries
        .iter()
        .map(|r| Row {
            label: short_label(&r.name, 24),
            value: Some(format!(
                "{}, imported",
                route_value(r.length_m, Some(r.climb_m))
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
            name: "Ada's strip ride".into(),
            world_name: "Liechtenstein made-up strip".into(),
            length_m: 35_960.0,
            climb_m: 361.0,
            on_road_pct: 97.2,
            off_road_parts: 1,
            cut: vec![
                "leaves this world after 41.0 km near Vaduz; the last 23.0 km are cut".into(),
            ],
            trimmed: Some("trimmed near home: the start by 500 m".into()),
            thinned: None,
            blocks: (3, 4),
            track: vec![[47.1, 9.5], [47.11, 9.51], [47.12, 9.5]],
            off_road: vec![false, true, false],
            trim_near_home: true,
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
            phase: GpxPhase::Ready(preview()),
            ..Default::default()
        };
        let r = rows(&s);
        let labels: Vec<&str> = r.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            ["Name", "Trim near home", "Ride this route", "Cancel"]
        );
        assert_eq!(r[0].value.as_deref(), Some("Ada's strip ride"));
        assert_eq!(r[1].value.as_deref(), Some("on"));
        assert_eq!(
            r[1].confirm,
            Some(Activate::Command("gpx.trim toggle".into()))
        );
        assert_eq!(r[2].value.as_deref(), Some("36.0 km, 361 m up"));
        assert_eq!(r[2].confirm, Some(Activate::Run(RIDE_COMMAND.into())));
        let t = text(&s);
        assert_eq!(
            t[0],
            "36.0 km, 361 m climbing, 97 % on roads, 1 off-road part kept."
        );
        assert!(t[1].starts_with("Leaves this world after 41.0 km near Vaduz"));
        assert_eq!(t[2], "Trimmed near home: the start by 500 m.");
        assert_eq!(
            t[3],
            "On Liechtenstein made-up strip: 3 of 4 map blocks fetched."
        );
        let m = map(&s, true).unwrap();
        assert_eq!(m.off_road, [false, true, false]);
        assert!(m.imperial);
        // While typing the name, the row shows the field.
        s.typing = Some("Ada's|".into());
        assert_eq!(rows(&s)[0].value.as_deref(), Some("Ada's|"));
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
        let r = renamed(t, "Morning #1\nloop");
        assert_eq!(
            r,
            "ocw-graph-route 1\n# gpx-source k.source.gpx\nname Morning  1 loop\npackage strip 00000000000000aa\nedge 1 0.0 10.0\n"
        );
    }

    #[test]
    fn imported_routes_are_listed_and_ride_on_choice() {
        let r = imported_rows(&[ImportedEntry {
            key: "adas-strip-ride".into(),
            name: "Ada's strip ride".into(),
            length_m: 12_400.0,
            climb_m: 80.0,
        }]);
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
