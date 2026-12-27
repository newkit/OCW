//! The browser's one loading screen (spec 14 Phase 10, 10G *One loading
//! screen*; 4.7.4 *The browser's lean grid ride*): from the page's start
//! to the ride, one status line on the start cover – the world's load,
//! the connect notice, the last frames before the ride – with the time
//! since the page started and, after [`STILL_WORKING_S`], a note that the
//! app is still working. The page draws a moving indicator beside it (a
//! CSS animation, which keeps moving while a long step holds the page's
//! thread).
//!
//! Pure: [`LoadingScreen::at`] decides what shows from the app's state,
//! [`LoadingScreen::html`] is what the page's `#ocw-status` gets. The
//! page's own stages before the app runs (finding the public server,
//! downloading the app) follow the same rule in `index.html`
//! (`loadingHtml`).

use crate::start_cover::{CoverFor, StartCover};

/// After this long since the page started the screen says it is still
/// working (s).
pub const STILL_WORKING_S: f64 = 30.0;

/// The note after [`STILL_WORKING_S`].
pub const STILL_WORKING_NOTE: &str =
    "Still working – a large world or a slow connection takes longer. The page is not stuck.";

/// The heading before the app knows the world (the page's first line).
pub const DEFAULT_HEADING: &str = "Loading Open Cycling World …";

/// The world's load as the app sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WorldStage<'a> {
    /// No world to load (the test route).
    None,
    /// Loading: the progress lines (the first is the heading).
    Loading(&'a [String]),
    /// The load failed: its lines say why.
    Failed(&'a [String]),
    /// Loaded, the ride started.
    Started,
}

/// What the app is doing at the start.
#[derive(Debug, Clone, Copy)]
pub struct StartStage<'a> {
    pub world: WorldStage<'a>,
    /// A dialog has the screen (the world's signing key: the trust
    /// dialog is drawn by the app).
    pub dialog: bool,
    /// The remote link's notice ("Connecting to the server …", a
    /// rejoin's line, "Disconnected: …").
    pub link: Option<&'a str>,
    /// The start cover (`None`: no cover, `?cover=0`).
    pub cover: Option<&'a StartCover>,
}

/// What the loading screen shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum LoadingScreen {
    /// Nothing: the ride (or the workshop) shows.
    #[default]
    Hidden,
    /// Loading.
    Loading {
        heading: String,
        lines: Vec<String>,
        /// The world's own progress (map blocks, tiles, megabytes): small,
        /// under the time.
        details: Vec<String>,
        /// Whole seconds since the page started.
        elapsed_s: u32,
        /// [`STILL_WORKING_NOTE`] shows.
        still_working: bool,
    },
    /// The start failed: the text says why.
    Error(String),
}

impl LoadingScreen {
    /// The screen now: `heading` keeps the world's heading once its lines
    /// are gone (the ride's start under the cover), `page_s` the seconds
    /// since the page started.
    pub fn at(stage: &StartStage, heading: &mut Option<String>, page_s: f64) -> Self {
        if stage.dialog {
            return Self::Hidden;
        }
        let loading = |heading: &Option<String>, lines, details| Self::Loading {
            heading: heading.clone().unwrap_or_else(|| DEFAULT_HEADING.into()),
            lines,
            details,
            elapsed_s: page_s.max(0.0) as u32,
            still_working: page_s >= STILL_WORKING_S,
        };
        match stage.world {
            WorldStage::Failed(lines) => return Self::Error(lines.join("\n")),
            WorldStage::Loading(lines) => {
                if let Some(first) = lines.first() {
                    *heading = Some(first.clone());
                }
                return loading(
                    heading,
                    stage.link.map(str::to_owned).into_iter().collect(),
                    lines.iter().skip(1).cloned().collect(),
                );
            }
            WorldStage::None | WorldStage::Started => {}
        }
        let Some(cover) = stage.cover.filter(|c| c.covered()) else {
            return Self::Hidden;
        };
        let line = match (cover.cover, stage.link) {
            (CoverFor::Workshop, _) => "Opening the workshop …",
            (CoverFor::Ride, Some(link)) => link,
            // Joined: the first frames (the pipelines, the first tiles)
            // settle under the cover.
            // The pipeline warm-up: the graphics are compiled (on WebGL 2
            // a minute on an older laptop; 10G *Pipelines under the cover*).
            (CoverFor::Ride, None) if cover.gate.ready_s.is_some() && cover.warming => {
                "Preparing the graphics …"
            }
            (CoverFor::Ride, None) if cover.gate.ready_s.is_some() => "Getting ready …",
            (CoverFor::Ride, None) => "Starting the ride …",
        };
        let mut lines = Vec::new();
        if matches!(stage.world, WorldStage::Started) {
            lines.push("✓ world loaded".to_owned());
        }
        lines.push(line.to_owned());
        loading(heading, lines, Vec::new())
    }

    /// The text (for logs and tests: what the rider reads).
    pub fn text(&self) -> String {
        match self {
            Self::Hidden => String::new(),
            Self::Error(e) => e.clone(),
            Self::Loading {
                heading,
                lines,
                details,
                elapsed_s,
                still_working,
            } => {
                let mut out = vec![heading.clone()];
                out.extend(lines.iter().cloned());
                out.push(elapsed(*elapsed_s));
                if *still_working {
                    out.push(STILL_WORKING_NOTE.into());
                }
                out.extend(details.iter().cloned());
                out.join("\n")
            }
        }
    }

    /// The page's `#ocw-status` content while loading (the heading, the
    /// lines, the time, the note, the small details; the indicator is the
    /// page's CSS).
    pub fn html(&self) -> String {
        let Self::Loading {
            heading,
            lines,
            details,
            elapsed_s,
            still_working,
        } = self
        else {
            return escape(&self.text());
        };
        let mut out = format!("<div class=\"ocw-load-head\">{}</div>", escape(heading));
        if !lines.is_empty() {
            out += &format!(
                "<div class=\"ocw-load-lines\">{}</div>",
                escape(&lines.join("\n"))
            );
        }
        out += &format!(
            "<div class=\"ocw-load-time\">{}</div>",
            escape(&elapsed(*elapsed_s))
        );
        if *still_working {
            out += &format!(
                "<div class=\"ocw-load-note\">{}</div>",
                escape(STILL_WORKING_NOTE)
            );
        }
        if !details.is_empty() {
            out += &format!(
                "<div class=\"ocw-load-details\">{}</div>",
                escape(&details.join("\n"))
            );
        }
        out
    }
}

/// The time since the page started: "12 s", "1 min 05 s".
pub fn elapsed(s: u32) -> String {
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{} min {:02} s", s / 60, s % 60)
    }
}

fn escape(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| (*s).to_owned()).collect()
    }

    fn stage<'a>(world: WorldStage<'a>, cover: Option<&'a StartCover>) -> StartStage<'a> {
        StartStage {
            world,
            dialog: false,
            link: None,
            cover,
        }
    }

    /// One line from the world's load to the ride: the world's lines
    /// under its heading, the connect notice, "Getting ready", then
    /// nothing once the cover goes.
    #[test]
    fn one_screen_from_the_worlds_load_to_the_ride() {
        let mut cover = StartCover::new(CoverFor::Ride);
        let mut heading = None;
        let world = lines(&[
            "Loading Black Forest (north)",
            "✓ manifest 0.1 MB",
            "… Black Forest (north): map blocks 1 of 42, 9 of 760 MB (0 from cache)",
        ]);
        let s = LoadingScreen::at(
            &stage(WorldStage::Loading(&world), Some(&cover)),
            &mut heading,
            4.2,
        );
        assert_eq!(
            s.text(),
            "Loading Black Forest (north)\n4 s\n✓ manifest 0.1 MB\n\
             … Black Forest (north): map blocks 1 of 42, 9 of 760 MB (0 from cache)"
        );
        // The map's own numbers are the small lines at the end.
        assert!(
            s.html().contains(
                "<div class=\"ocw-load-time\">4 s</div>\
                 <div class=\"ocw-load-details\">✓ manifest 0.1 MB\n"
            ) && !s.html().contains("ocw-load-lines"),
            "{}",
            s.html()
        );
        // The world is there, the link connects: on the same screen, under
        // the world's heading.
        let mut st = stage(WorldStage::Started, Some(&cover));
        st.link = Some("Connecting to the server …");
        let s = LoadingScreen::at(&st, &mut heading, 6.0);
        assert_eq!(
            s.text(),
            "Loading Black Forest (north)\n✓ world loaded\nConnecting to the server …\n6 s"
        );
        // Joined: the frames settle under the cover.
        assert!(cover.frame(0.016, false));
        let s = LoadingScreen::at(&stage(WorldStage::Started, Some(&cover)), &mut heading, 7.0);
        assert!(s.text().contains("Starting the ride …"), "{s:?}");
        assert!(cover.frame(0.016, true));
        let s = LoadingScreen::at(&stage(WorldStage::Started, Some(&cover)), &mut heading, 7.5);
        assert!(s.text().contains("Getting ready …"), "{s:?}");
        while cover.frame(0.016, true) {}
        assert_eq!(
            LoadingScreen::at(&stage(WorldStage::Started, Some(&cover)), &mut heading, 8.0),
            LoadingScreen::Hidden
        );
    }

    /// The test route (no world) shows the page's heading and the
    /// cover's line; the workshop its own.
    #[test]
    fn without_a_world_the_cover_has_the_line() {
        let cover = StartCover::new(CoverFor::Ride);
        let mut heading = None;
        let s = LoadingScreen::at(&stage(WorldStage::None, Some(&cover)), &mut heading, 2.0);
        assert_eq!(
            s.text(),
            "Loading Open Cycling World …\nStarting the ride …\n2 s"
        );
        let w = StartCover::new(CoverFor::Workshop);
        let s = LoadingScreen::at(&stage(WorldStage::None, Some(&w)), &mut heading, 2.0);
        assert!(s.text().contains("Opening the workshop …"));
        // No cover (?cover=0): nothing once the world is there.
        assert_eq!(
            LoadingScreen::at(&stage(WorldStage::Started, None), &mut heading, 2.0),
            LoadingScreen::Hidden
        );
    }

    /// The time counts from the page's start; after 30 s the note says
    /// the app is still working; minutes read as minutes.
    #[test]
    fn the_time_and_the_still_working_note() {
        let cover = StartCover::new(CoverFor::Ride);
        let world = lines(&["Loading Tenerife", "… manifest"]);
        let at = |t: f64| {
            LoadingScreen::at(
                &stage(WorldStage::Loading(&world), Some(&cover)),
                &mut None,
                t,
            )
        };
        let early = at(29.9);
        assert!(early.text().contains("\n29 s\n"), "{early:?}");
        assert!(!early.text().contains("Still working"));
        assert!(!early.html().contains("ocw-load-note"));
        let late = at(30.0);
        assert!(late.text().contains("30 s\nStill working"), "{late:?}");
        assert!(
            late.html()
                .contains("<div class=\"ocw-load-note\">Still working")
        );
        assert!(at(125.4).text().contains("2 min 05 s"));
        assert_eq!(elapsed(0), "0 s");
        assert_eq!(elapsed(3600), "60 min 00 s");
    }

    /// An error replaces the screen; the trust dialog hides it.
    #[test]
    fn an_error_and_the_dialog() {
        let cover = StartCover::new(CoverFor::Ride);
        let failed = lines(&["Loading X", "failed: HTTP 404"]);
        let s = LoadingScreen::at(
            &stage(WorldStage::Failed(&failed), Some(&cover)),
            &mut None,
            40.0,
        );
        assert_eq!(
            s,
            LoadingScreen::Error("Loading X\nfailed: HTTP 404".into())
        );
        let mut d = stage(WorldStage::Loading(&failed), Some(&cover));
        d.dialog = true;
        assert_eq!(LoadingScreen::at(&d, &mut None, 1.0), LoadingScreen::Hidden);
    }

    /// The page's HTML escapes the lines (a world's name is data).
    #[test]
    fn the_html_is_escaped() {
        let s = LoadingScreen::Loading {
            heading: "Loading <b>&".into(),
            lines: vec!["a \"b\"".into()],
            details: vec!["c < d".into()],
            elapsed_s: 3,
            still_working: false,
        };
        assert_eq!(
            s.html(),
            "<div class=\"ocw-load-head\">Loading &lt;b&gt;&amp;</div>\
             <div class=\"ocw-load-lines\">a &quot;b&quot;</div>\
             <div class=\"ocw-load-time\">3 s</div>\
             <div class=\"ocw-load-details\">c &lt; d</div>"
        );
    }
}
