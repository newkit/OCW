//! Host a ride → route → *Import GPX …* (spec 2.7 *GPX routes for hosted
//! rides*, stage 2): the import's state and its page, Bevy-free and shared
//! by the apps (the desktop runs the import in the background; the browser
//! can show the same preview over its own import).
//!
//! The page ([`crate::menu::pages::Page::HostGpx`]) shows, by state:
//! - *Importing*: "fetching N of M map blocks" while the import runs
//!   (never on the frame), *Cancel*;
//! - *Ready*: the route on a small north-up map – the parts on the roads
//!   in the route colour, the off-road parts in amber ([`map`]) – the
//!   report as text (distance, climb, share on the roads, the off-road
//!   parts, the cut at the world's edge, the trim near home, the thinning,
//!   the map blocks fetched) and the rows *Name*, *Trim near home*, *Host
//!   this route* and *Cancel*;
//! - *Failed*: why, *Choose another GPX …*, *Cancel*.
//!
//! Each row is a console line (`host.gpx …`), as the wizard's
//! `host.plan …` lines: the app registers `host.gpx pick | import FILE |
//! name NAME | rename | trim on|off | host | cancel`.

use crate::menu::pages::{Activate, Page, Row, info_row, short_label};
use ocw_render::menu::MenuMap;
use ocw_world::gpx_import::GpxImport;

/// Points of the preview line the map gets at most (a 300 km route has
/// 12 000 at 25 m; the 320 px picture needs far fewer).
pub const MAP_MAX_POINTS: usize = 2_000;

/// The map's caption: none – the report says which parts are orange (the
/// page fits the panel with the longest report).
pub const MAP_CAPTION: &str = "";

/// The page's state.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum GpxHostState {
    /// Nothing chosen yet.
    #[default]
    Idle,
    /// The file dialog is open.
    Picking,
    /// The import runs: the file's name, the map blocks fetched and
    /// wanted (0 of 0 while the world is chosen).
    Importing {
        file: String,
        done: usize,
        wanted: usize,
    },
    /// Imported: the preview.
    Ready(Box<GpxPreview>),
    /// The import failed: the file's name and why.
    Failed { file: String, why: String },
}

/// What the preview shows of an import.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpxPreview {
    /// The route's name (editable).
    pub name: String,
    /// The GPX file's name.
    pub file: String,
    /// The world it was matched on, for people.
    pub world: String,
    pub length_m: f64,
    pub climb_m: f64,
    /// Share of the track on the roads (%).
    pub on_road_pct: f64,
    /// The off-road parts (`track` steps) and their length (m).
    pub off_road_parts: usize,
    pub off_road_m: f64,
    /// The cut at the world's edge ("leaves this world after 41 km near
    /// Vaduz; the last 23 km are cut"), if any.
    pub cut: Vec<String>,
    /// What the trim near home took, if anything.
    pub trimmed: Option<String>,
    /// The thinning, if any.
    pub thinned: Option<String>,
    /// Map blocks fetched for it, of the zone's.
    pub blocks: (usize, usize),
    /// The trim near home was on (the row's value; switching it imports
    /// again).
    pub trim_near_home: bool,
    /// The route as latitude / longitude, and which points are off-road.
    pub track: Vec<[f64; 2]>,
    pub offroad: Vec<bool>,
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
        Self {
            name: imp.name.clone(),
            file: file.to_owned(),
            world: world.to_owned(),
            length_m: imp.length_m(),
            climb_m: imp.climb_m,
            on_road_pct: imp.matched.matched_pct,
            off_road_parts: imp.off_road_parts(),
            off_road_m: imp.off_road_m(),
            cut: imp.cut.as_ref().map(|c| c.lines()).unwrap_or_default(),
            trimmed: imp.trimmed.line(),
            thinned: imp
                .thinned
                .map(|t| format!("Thinned to {} points ({:.0} m).", t.to, t.tolerance_m)),
            blocks,
            trim_near_home,
            track,
            offroad,
        }
    }

    /// The report as the page's text.
    pub fn lines(&self) -> Vec<String> {
        let head = format!(
            "{}, {:.0} m up, {:.0} % on roads; {}",
            km(self.length_m),
            self.climb_m,
            self.on_road_pct,
            match self.off_road_parts {
                0 => "no off-road part.".to_owned(),
                n => format!(
                    "{n} off-road part{} ({}) in orange.",
                    if n == 1 { "" } else { "s" },
                    km(self.off_road_m),
                ),
            }
        );
        let mut notes: Vec<String> = self.cut.iter().map(|l| sentence(l)).collect();
        notes.extend(self.trimmed.iter().map(|l| sentence(l)));
        notes.extend(self.thinned.clone());
        notes.push(format!(
            "{} of {} map blocks fetched.",
            self.blocks.0, self.blocks.1
        ));
        vec![head, notes.join(" ")]
    }
}

/// A line of the report as a sentence (capital first letter, a full stop).
fn sentence(l: &str) -> String {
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

fn km(m: f64) -> String {
    format!("{:.1} km", m / 1000.0)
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

/// The page's rows.
pub fn rows(state: &GpxHostState) -> Vec<Row> {
    let cancel = Row {
        label: "Cancel".into(),
        value: None,
        left: None,
        right: None,
        confirm: Some(Activate::CommandBack("host.gpx cancel".into())),
    };
    let pick = Row {
        label: "Choose a GPX file ...".into(),
        value: None,
        left: None,
        right: None,
        confirm: Some(Activate::Command("host.gpx pick".into())),
    };
    match state {
        GpxHostState::Idle => vec![pick, cancel],
        GpxHostState::Picking => vec![
            info_row("Choose the file in the window that opens", None),
            pick,
            cancel,
        ],
        GpxHostState::Importing { file, done, wanted } => vec![
            info_row(
                &format!("Importing {}", short_label(file, 28)),
                Some(progress(*done, *wanted)),
            ),
            cancel,
        ],
        GpxHostState::Failed { file, .. } => vec![
            info_row(&format!("Not imported: {}", short_label(file, 26)), None),
            Row {
                label: "Choose another GPX ...".into(),
                ..pick
            },
            cancel,
        ],
        GpxHostState::Ready(p) => {
            let trim = if p.trim_near_home { "on" } else { "off" };
            let toggle = format!(
                "host.gpx trim {}",
                if p.trim_near_home { "off" } else { "on" }
            );
            vec![
                Row {
                    label: "Name".into(),
                    value: Some(short_label(&p.name, 30)),
                    left: None,
                    right: None,
                    confirm: Some(Activate::Command("host.gpx rename".into())),
                },
                Row {
                    label: "Trim near home".into(),
                    value: Some(trim.into()),
                    left: Some(toggle.clone()),
                    right: Some(toggle.clone()),
                    confirm: Some(Activate::Command(toggle)),
                },
                Row {
                    label: "Host this route".into(),
                    value: None,
                    left: None,
                    right: None,
                    confirm: Some(Activate::RunOpen("host.gpx host".into(), Page::HostTime)),
                },
                // Back keeps the preview; `host.gpx cancel` forgets it.
            ]
        }
    }
}

/// "fetching 3 of 12 map blocks" (or the world being chosen).
pub fn progress(done: usize, wanted: usize) -> String {
    if wanted == 0 {
        "finding the world".into()
    } else {
        format!("fetching {done} of {wanted} map blocks")
    }
}

/// The page's text (beyond its fixed note).
pub fn text(state: &GpxHostState) -> Vec<String> {
    match state {
        GpxHostState::Idle => vec![
            "A GPX file of your own, matched onto this world's roads and shared with everyone who joins, its off-road parts too.".into(),
        ],
        GpxHostState::Picking => Vec::new(),
        GpxHostState::Importing { .. } => vec![
            "Only the map blocks the track crosses are fetched; the ride goes on meanwhile.".into(),
        ],
        GpxHostState::Failed { why, .. } => vec![sentence(why)],
        GpxHostState::Ready(p) => p.lines(),
    }
}

/// The preview map (Ready only).
pub fn map(state: &GpxHostState, imperial: bool) -> Option<MenuMap> {
    let GpxHostState::Ready(p) = state else {
        return None;
    };
    Some(MenuMap {
        caption: MAP_CAPTION.into(),
        track: p.track.clone(),
        imperial,
        offroad: p.offroad.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview() -> GpxPreview {
        GpxPreview {
            name: "Ada's dawn loop".into(),
            file: "dawn.gpx".into(),
            world: "Made-up Valley".into(),
            length_m: 23_400.0,
            climb_m: 412.0,
            on_road_pct: 91.0,
            off_road_parts: 1,
            off_road_m: 2_100.0,
            cut: vec![
                "leaves this world after 23.4 km near Fictown; the last 5.1 km are cut".into(),
            ],
            trimmed: Some("trimmed near home: 0.5 km at the end".into()),
            thinned: None,
            blocks: (3, 48),
            trim_near_home: true,
            track: vec![[47.1, 9.5], [47.11, 9.51], [47.12, 9.52]],
            offroad: vec![false, true, true],
        }
    }

    #[test]
    fn the_preview_says_distance_climb_roads_off_road_cut_trim_and_blocks() {
        let text = text(&GpxHostState::Ready(Box::new(preview()))).join("\n");
        for want in [
            "23.4 km, 412 m up, 91 % on roads; 1 off-road part (2.1 km) in orange.",
            "Leaves this world after 23.4 km near Fictown; the last 5.1 km are cut.",
            "Trimmed near home: 0.5 km at the end.",
            "3 of 48 map blocks fetched.",
        ] {
            assert!(text.contains(want), "{want:?} not in {text}");
        }
        let m = map(&GpxHostState::Ready(Box::new(preview())), false).unwrap();
        assert_eq!(m.offroad, vec![false, true, true]);
        assert_eq!(m.caption, MAP_CAPTION);
        assert!(map(&GpxHostState::Idle, false).is_none());
    }

    #[test]
    fn the_rows_follow_the_state() {
        let labels = |s: &GpxHostState| rows(s).iter().map(|r| r.label.clone()).collect::<Vec<_>>();
        assert_eq!(
            labels(&GpxHostState::Idle),
            ["Choose a GPX file ...", "Cancel"]
        );
        let importing = GpxHostState::Importing {
            file: "dawn.gpx".into(),
            done: 3,
            wanted: 12,
        };
        let r = rows(&importing);
        assert_eq!(r[0].value.as_deref(), Some("fetching 3 of 12 map blocks"));
        let ready = GpxHostState::Ready(Box::new(preview()));
        let r = rows(&ready);
        assert_eq!(
            r.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(),
            ["Name", "Trim near home", "Host this route"]
        );
        assert_eq!(r[1].value.as_deref(), Some("on"));
        assert_eq!(
            r[1].confirm,
            Some(Activate::Command("host.gpx trim off".into()))
        );
        assert_eq!(
            r[2].confirm,
            Some(Activate::RunOpen("host.gpx host".into(), Page::HostTime))
        );
        assert_eq!(
            rows(&importing)[1].confirm,
            Some(Activate::CommandBack("host.gpx cancel".into()))
        );
        let failed = GpxHostState::Failed {
            file: "far.gpx".into(),
            why: "the GPX lies entirely outside every known world".into(),
        };
        assert_eq!(labels(&failed)[1], "Choose another GPX ...");
        assert_eq!(
            text(&failed),
            ["The GPX lies entirely outside every known world."]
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
}
