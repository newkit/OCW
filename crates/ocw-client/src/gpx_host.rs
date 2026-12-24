//! Host a ride → route → *Import GPX …* (spec 2.7 *GPX routes for hosted
//! rides*, stage 2): the import's state and its page, Bevy-free and shared
//! by the apps (the desktop runs the import in the background; the browser
//! can show the same preview over its own import).
//!
//! The page ([`crate::menu::pages::Page::HostGpx`]) shows, by state:
//! - *Importing*: "fetching N of M map blocks" while the import runs
//!   (never on the frame), *Cancel*;
//! - *Ready*: the route on a small north-up map – the parts on the roads
//!   in the route colour, the off-road parts in orange ([`map`]) – the
//!   report as text (distance, climb, share on the roads, the off-road
//!   parts, the cut at the world's edge, the trim near home, the thinning,
//!   the map blocks fetched) and the rows *Name*, *Trim near home*, for a
//!   track that leaves the built world and comes back *After a gap* (the
//!   host is asked, spec 4.7.5 Q5 (c)), *Host this route* and *Cancel*;
//! - *Failed*: why, *Choose another GPX …*, *Cancel*.
//!
//! Each row is a console line (`host.gpx …`), as the wizard's
//! `host.plan …` lines: the app registers `host.gpx pick | import FILE |
//! name NAME | rename | trim on|off | gap ride-on|end|part N | host |
//! cancel`.

use crate::menu::pages::{Activate, Page, Row, info_row, short_label};
use ocw_render::menu::MenuMap;

// The preview itself is the browser import's too (one model, one map).
pub use crate::menu::gpx_preview::{
    GpxPreview, MAP_CAPTION, MAP_MAX_POINTS, PreviewActions, progress, sentence, thin_marked,
};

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

/// The page's actions: *Host this route* (on to the time page); Back
/// keeps the preview, `host.gpx cancel` forgets it.
pub fn host_actions() -> PreviewActions {
    PreviewActions {
        rename: "host.gpx rename".into(),
        trim: "host.gpx trim".into(),
        gap: "host.gpx gap".into(),
        go_label: "Host this route".into(),
        go: Activate::RunOpen("host.gpx host".into(), Page::HostTime),
    }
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
        GpxHostState::Ready(p) => crate::menu::gpx_preview::preview_rows(p, None, &host_actions()),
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
    p.map(imperial)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview() -> GpxPreview {
        GpxPreview {
            units: Default::default(),
            name: "Ada's dawn loop".into(),
            file: "dawn.gpx".into(),
            world: "Made-up Valley".into(),
            length_m: 23_400.0,
            climb_m: 412.0,
            on_road_pct: 91.0,
            off_road_parts: 1,
            off_road_m: 2_100.0,
            cut: vec![
                "leaves the built world after 23.4 km near Fictown; the last 5.1 km are not built yet".into(),
            ],
            trimmed: Some("trimmed near home: 0.5 km at the end".into()),
            thinned: None,
            blocks: (3, 48),
            trim_near_home: true,
            track: vec![[47.1, 9.5], [47.11, 9.51], [47.12, 9.52]],
            offroad: vec![false, true, true],
            outside: Vec::new(),
            parts: Vec::new(),
            gap: ocw_world::gpx_import::GapChoice::RideOn,
        }
    }

    /// Spec 4.7.5 Q5 (c): a GPX that leaves the built world and comes
    /// back – the host is asked on the page, *After a gap* steps through
    /// ride on, end at the gap and the parts; each is a `host.gpx gap`
    /// line.
    #[test]
    fn the_host_is_asked_what_a_gpx_with_a_gap_rides() {
        use ocw_world::gpx_import::GapChoice;
        let p = GpxPreview {
            units: Default::default(),
            parts: vec!["0 – 12 km".into(), "30 – 48 km".into(), "51 – 60 km".into()],
            cut: vec![
                "leaves the built world after 12 km near Fictown and comes back after 30 km near Madeupberg: the 18 km between are not built yet and ridden on the built roads".into(),
            ],
            ..preview()
        };
        let state = GpxHostState::Ready(Box::new(p.clone()));
        let r = rows(&state);
        assert_eq!(
            r.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(),
            ["Name", "Trim near home", "After a gap", "Host this route"]
        );
        assert_eq!(r[2].value.as_deref(), Some("ride on"));
        assert_eq!(
            r[2].right,
            Some("host.gpx gap end".into()),
            "right: end at the gap"
        );
        assert_eq!(r[2].left, Some("host.gpx gap part 3".into()));
        assert_eq!(
            r[2].confirm,
            Some(Activate::Command("host.gpx gap end".into()))
        );
        let t = text(&state);
        assert_eq!(t.len(), 2, "{t:?}");
        assert!(
            t[1].starts_with("Leaves the built world after 12 km"),
            "{t:?}"
        );
        assert!(
            !t[1].contains("map blocks fetched"),
            "while it asks, the notes are short: {t:?}"
        );
        // Part 2 chosen: the row says so and steps on to part 3.
        let part = GpxHostState::Ready(Box::new(GpxPreview {
            units: Default::default(),
            gap: GapChoice::Part(1),
            ..p
        }));
        let r = rows(&part);
        assert_eq!(r[2].value.as_deref(), Some("part 2 of 3: 30 – 48 km"));
        assert_eq!(r[2].right, Some("host.gpx gap part 3".into()));
        assert_eq!(r[2].left, Some("host.gpx gap part 1".into()));
        // Without a gap there is no question.
        assert!(
            !rows(&GpxHostState::Ready(Box::new(preview())))
                .iter()
                .any(|r| r.label == "After a gap")
        );
    }

    #[test]
    fn the_preview_says_distance_climb_roads_off_road_cut_trim_and_blocks() {
        let text = text(&GpxHostState::Ready(Box::new(preview()))).join("\n");
        for want in [
            "23.4 km, 412 m up, 91 % on roads; 1 off-road part (2.1 km) in orange.",
            "Leaves the built world after 23.4 km near Fictown; the last 5.1 km are not built yet.",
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
}
