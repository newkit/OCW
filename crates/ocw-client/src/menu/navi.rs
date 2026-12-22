//! Settings → Display → HUD → Navi screens (spec 3.2 *The status line and
//! the navi screens*, H3), Bevy-free and shared by both apps: which of the
//! navi's screens N shows and in which order, how many fields a screen has
//! and what each shows, own screens, back to the defaults. The rows run
//! `set display.navi_… LIST` like every settings row; what the lists mean
//! and which changes are possible is `ocw_render::navi_config`.
//!
//! Navi screens → Screens and fields (the list) → a screen (shown, place,
//! layout) → Fields → a field's groups → the values of a group: every page
//! fits the ten-foot rule, ← / → step a field through all values too.

use ocw_render::navi_config::{self as cfg, NaviConfig, NaviValue, ValueGroup};
use ocw_render::navi_screens::NaviScreen;

use super::pages::{Activate, Page, Row, open_row, setting_row};
use crate::settings::{Settings, Value};

/// The list's note.
pub const LIST_NOTE: &str = "N goes through the screens that are on, in this order, then hides the navi. One that is off does not show by itself either.";
/// The fields' note.
pub const FIELDS_NOTE: &str = "The fields fill the screen from the top left. Left / right: the next value; Confirm: the list of values.";
/// The reset's note.
pub const RESET_NOTE: &str = "Map, Ride, Climb, Totals and Status in this order with their own fields; your own screens are removed.";

const SCREENS_KEY: &str = "display.navi_screens";

const OWN_KEYS: [&str; cfg::OWN_SCREENS as usize] = [
    "display.navi_own1",
    "display.navi_own2",
    "display.navi_own3",
    "display.navi_own4",
    "display.navi_own5",
    "display.navi_own6",
    "display.navi_own7",
    "display.navi_own8",
];

/// The setting with the fields of screen `s` (`None`: a drawn page).
pub fn fields_key(s: NaviScreen) -> Option<&'static str> {
    match s {
        NaviScreen::Ride => Some("display.navi_ride"),
        NaviScreen::Totals => Some("display.navi_totals"),
        NaviScreen::Own(n) => OWN_KEYS.get(usize::from(n).checked_sub(1)?).copied(),
        NaviScreen::Map | NaviScreen::Climb | NaviScreen::Status => None,
    }
}

/// The navi's configuration as the settings have it (also for the VR bike
/// computer, H4). A wrong value in the file is its default already.
pub fn config(settings: &Settings) -> NaviConfig {
    let text = |key: &str| settings.get(key).map(|v| v.to_string()).unwrap_or_default();
    let mut c = NaviConfig::default();
    let _ = c.set_screens(&text(SCREENS_KEY));
    for s in NaviScreen::DEFAULT
        .into_iter()
        .chain((1..=cfg::OWN_SCREENS).map(NaviScreen::Own))
    {
        // Only what differs from the default is kept in the configuration.
        if let Some(key) = fields_key(s)
            && let Ok(f) = cfg::parse_fields(&text(key))
            && f != cfg::default_fields(s)
        {
            let _ = c.set_fields(s, &text(key));
        }
    }
    if let Ok(Value::Int(n)) = settings.get("display.navi_max_heart_rate") {
        c.max_heart_rate = u32::try_from(n).unwrap_or(cfg::DEFAULT_MAX_HEART_RATE);
    }
    c
}

/// The HUD page's value: "5 on, switch: both".
pub fn summary(settings: &Settings) -> String {
    let auto = settings
        .get("display.navi_auto")
        .map(|v| v.to_string())
        .unwrap_or_default();
    format!("{} on, switch: {auto}", config(settings).shown().len())
}

/// A screen page's title.
pub fn title(s: NaviScreen) -> &'static str {
    match s {
        NaviScreen::Map => "Map screen",
        NaviScreen::Ride => "Ride screen",
        NaviScreen::Climb => "Climb screen",
        NaviScreen::Totals => "Totals screen",
        NaviScreen::Status => "Status screen",
        NaviScreen::Own(_) => s.title(),
    }
}

/// A screen page's note: what a drawn page shows.
pub fn screen_note(s: NaviScreen) -> &'static [&'static str] {
    match s {
        NaviScreen::Map => &["The map with the next turn; it has no fields to choose."],
        NaviScreen::Climb => &[
            "The profile ahead, the gradient, the height and the distance to the top; it has no fields to choose.",
        ],
        NaviScreen::Status => &[
            "The rider's and the bike's condition (damage on), the weather and the devices; it has no fields to choose.",
        ],
        NaviScreen::Ride | NaviScreen::Totals | NaviScreen::Own(_) => {
            &["Fewer fields are drawn bigger."]
        }
    }
}

/// A value group's name by its index.
pub fn group_name(g: u8) -> &'static str {
    ValueGroup::ALL.get(usize::from(g)).map_or("", |g| g.name())
}

fn count(n: usize) -> String {
    format!("{n} field{}", if n == 1 { "" } else { "s" })
}

fn set_screens(screens: &cfg::Screens) -> String {
    format!("set {SCREENS_KEY} {}", cfg::screens_text(screens))
}

fn set_fields(s: NaviScreen, fields: &[NaviValue]) -> Option<String> {
    Some(format!(
        "set {} {}",
        fields_key(s)?,
        cfg::fields_text(fields)
    ))
}

/// The rows of the navi's settings pages.
pub fn rows(page: Page, settings: &Settings) -> Vec<Row> {
    let c = config(settings);
    match page {
        Page::NaviScreens => vec![
            open_row(
                "Screens and fields",
                Some(format!("{} of {} on", c.shown().len(), c.screens().len())),
                Page::NaviList,
            ),
            setting_row(settings, "display.navi_auto", "Switch automatically"),
            setting_row(settings, "display.map_zoom", "Map zoom"),
            setting_row(
                settings,
                "display.navi_max_heart_rate",
                "Max. heart rate (for the zone)",
            ),
            open_row("Reset to defaults", None, Page::NaviReset),
        ],
        Page::NaviList => list_rows(&c),
        Page::NaviScreen(s) => screen_rows(&c, s),
        Page::NaviFields(s) => field_rows(&c, s),
        Page::NaviPick(s, i) => {
            let Some(now) = c.fields(s).get(usize::from(i)) else {
                return Vec::new();
            };
            ValueGroup::ALL
                .into_iter()
                .enumerate()
                .map(|(g, group)| {
                    open_row(
                        group.name(),
                        (now.group() == group).then(|| now.name().to_string()),
                        Page::NaviPickGroup(s, i, g as u8),
                    )
                })
                .collect()
        }
        Page::NaviPickGroup(s, i, g) => {
            let (Some(now), Some(group)) = (
                c.fields(s).get(usize::from(i)),
                ValueGroup::ALL.get(usize::from(g)),
            ) else {
                return Vec::new();
            };
            group
                .values()
                .map(|v| Row {
                    label: v.name().into(),
                    value: (v == *now).then(|| "shown now".to_string()),
                    left: None,
                    right: None,
                    confirm: with_field(&c, s, i, v).map(Activate::CommandBackTwo),
                })
                .collect()
        }
        Page::NaviReset => vec![Row {
            label: "Reset the navi's screens and fields".into(),
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::CommandBack("hud.navi.reset".into())),
        }],
        _ => Vec::new(),
    }
}

/// The screens in their order, then *Add own screen*.
fn list_rows(c: &NaviConfig) -> Vec<Row> {
    let mut out: Vec<Row> = c
        .screens()
        .iter()
        .enumerate()
        .map(|(i, (s, on))| {
            let n = c.fields(*s).len();
            let value = match (on, n) {
                (false, _) => "off".to_string(),
                (true, 0) => "on".to_string(),
                (true, n) => format!("on, {}", count(n)),
            };
            open_row(
                &format!("{}. {}", i + 1, s.title()),
                Some(value),
                Page::NaviScreen(*s),
            )
        })
        .collect();
    out.push(match cfg::with_own(c.screens()) {
        Some((own, list)) => Row {
            label: "Add own screen".into(),
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::RunOpen(set_screens(&list), Page::NaviScreen(own))),
        },
        None => Row {
            label: "Add own screen".into(),
            value: Some(format!("{} at most", cfg::OWN_SCREENS)),
            left: None,
            right: None,
            confirm: Some(Activate::Disabled),
        },
    });
    out
}

/// One screen: shown, its place, its layout, its fields, *Remove*.
fn screen_rows(c: &NaviConfig, s: NaviScreen) -> Vec<Row> {
    let on = c.is_shown(s);
    let toggle = cfg::with_shown(c.screens(), s, !on).map(|l| set_screens(&l));
    let mut out = vec![Row {
        label: "Shown".into(),
        value: Some(
            match (on, &toggle) {
                (true, None) => "on (the only one)",
                (true, _) => "on",
                (false, _) => "off",
            }
            .into(),
        ),
        left: toggle.clone(),
        right: toggle.clone(),
        confirm: Some(toggle.map_or(Activate::Disabled, Activate::Command)),
    }];
    let at = c.screens().iter().position(|(x, _)| *x == s);
    let to = |dir| cfg::moved(c.screens(), s, dir).map(|l| set_screens(&l));
    out.push(Row {
        label: "Place".into(),
        value: at.map(|i| format!("{} of {}", i + 1, c.screens().len())),
        left: to(-1),
        right: to(1),
        confirm: None,
    });
    let fields = c.fields(s);
    if !fields.is_empty() {
        let layout = |dir| {
            cfg::next_layout(fields.len(), dir)
                .and_then(|n| set_fields(s, &cfg::with_layout(s, fields, n)))
        };
        out.push(Row {
            label: "Layout".into(),
            value: Some(count(fields.len())),
            left: layout(-1),
            right: layout(1),
            confirm: None,
        });
        out.push(open_row("Fields", None, Page::NaviFields(s)));
    }
    if matches!(s, NaviScreen::Own(_)) {
        out.push(Row {
            label: "Remove this screen".into(),
            value: None,
            left: None,
            right: None,
            confirm: Some(
                cfg::without(c.screens(), s).map_or(Activate::Disabled, |l| {
                    Activate::CommandBack(set_screens(&l))
                }),
            ),
        });
    }
    out
}

/// The line that puts value `v` into field `i` of screen `s`.
fn with_field(c: &NaviConfig, s: NaviScreen, i: u8, v: NaviValue) -> Option<String> {
    let mut f = c.fields(s).to_vec();
    *f.get_mut(usize::from(i))? = v;
    set_fields(s, &f)
}

/// What the fields show: ← / → step the value, Confirm opens the groups.
fn field_rows(c: &NaviConfig, s: NaviScreen) -> Vec<Row> {
    (0u8..)
        .zip(c.fields(s))
        .map(|(i, v)| Row {
            label: format!("Field {}", i + 1),
            value: Some(v.name().into()),
            left: with_field(c, s, i, v.step(-1)),
            right: with_field(c, s, i, v.step(1)),
            confirm: Some(Activate::Open(Page::NaviPick(s, i))),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::model::{self, Action, Effect, Menu, row_label};
    use super::*;

    /// Runs a row's `set` line on the settings.
    fn run(s: &mut Settings, line: &str) {
        let mut w = line.splitn(3, ' ');
        assert_eq!(w.next(), Some("set"), "{line}");
        s.set(w.next().unwrap(), w.next().unwrap())
            .unwrap_or_else(|e| panic!("{line}: {e}"));
    }

    fn row(page: Page, s: &Settings, label: &str) -> Row {
        let rows = rows(page, s);
        rows.iter()
            .find(|r| r.label == label)
            .unwrap_or_else(|| panic!("{page:?}: no {label}: {rows:?}"))
            .clone()
    }

    fn labels(page: Page, s: &Settings) -> Vec<String> {
        rows(page, s).iter().map(row_label).collect()
    }

    #[test]
    fn the_pages_show_the_defaults() {
        let s = Settings::default();
        assert_eq!(
            labels(Page::NaviScreens, &s),
            [
                "Screens and fields:  5 of 5 on",
                "Switch automatically:  < both >",
                "Map zoom:  < auto >",
                "Max. heart rate (for the zone):  < 190 >",
                "Reset to defaults",
            ]
        );
        assert_eq!(
            labels(Page::NaviList, &s),
            [
                "1. Map:  on",
                "2. Ride:  on, 6 fields",
                "3. Climb:  on",
                "4. Totals:  on, 6 fields",
                "5. Status:  on",
                "Add own screen",
            ]
        );
        assert_eq!(
            labels(Page::NaviScreen(NaviScreen::Ride), &s),
            [
                "Shown:  < on >",
                "Place:  < 2 of 5 >",
                "Layout:  < 6 fields >",
                "Fields",
            ]
        );
        assert_eq!(
            labels(Page::NaviScreen(NaviScreen::Map), &s).len(),
            2,
            "a drawn page: on / off and its place"
        );
        assert_eq!(
            labels(Page::NaviFields(NaviScreen::Ride), &s)[..2],
            ["Field 1:  < Speed >", "Field 2:  < Power >"]
        );
    }

    /// Order, on / off, layout and fields through the rows' own lines; the
    /// last screen on stays on.
    #[test]
    fn the_rows_change_the_screens() {
        let mut s = Settings::default();
        let ride = Page::NaviScreen(NaviScreen::Ride);
        let line = row(ride, &s, "Place").left.unwrap();
        assert_eq!(
            line,
            "set display.navi_screens ride,map,climb,totals,status"
        );
        run(&mut s, &line);
        let place = row(ride, &s, "Place");
        assert_eq!(place.left, None, "the first already");
        for x in [
            NaviScreen::Map,
            NaviScreen::Climb,
            NaviScreen::Totals,
            NaviScreen::Status,
        ] {
            let Some(Activate::Command(l)) = row(Page::NaviScreen(x), &s, "Shown").confirm else {
                panic!("{x:?} can go off");
            };
            run(&mut s, &l);
        }
        assert_eq!(config(&s).shown(), [NaviScreen::Ride]);
        let last = row(ride, &s, "Shown");
        assert_eq!(last.value.as_deref(), Some("on (the only one)"));
        assert_eq!((last.left, last.right), (None, None));
        assert_eq!(last.confirm, Some(Activate::Disabled));
        // Fewer fields, more, another value.
        let l = row(ride, &s, "Layout").left.unwrap();
        run(&mut s, &l);
        assert_eq!(
            labels(Page::NaviFields(NaviScreen::Ride), &s).len(),
            4,
            "six to four"
        );
        let l = row(Page::NaviFields(NaviScreen::Ride), &s, "Field 2")
            .right
            .unwrap();
        run(&mut s, &l);
        assert_eq!(
            s.get("display.navi_ride").unwrap().to_string(),
            "speed,power_3s,cadence,heart_rate"
        );
    }

    /// An own screen is added at the end with its page open, set up, and
    /// removed; eight at most.
    #[test]
    fn own_screens_are_added_and_removed() {
        let mut s = Settings::default();
        for i in 1..=cfg::OWN_SCREENS {
            let Some(Activate::RunOpen(l, p)) = row(Page::NaviList, &s, "Add own screen").confirm
            else {
                panic!("own screen {i}");
            };
            assert_eq!(p, Page::NaviScreen(NaviScreen::Own(i)));
            run(&mut s, &l);
        }
        assert_eq!(config(&s).shown().len(), 13);
        assert_eq!(
            row(Page::NaviList, &s, "Add own screen").confirm,
            Some(Activate::Disabled)
        );
        let own = Page::NaviScreen(NaviScreen::Own(3));
        let Some(Activate::CommandBack(l)) = row(own, &s, "Remove this screen").confirm else {
            panic!("an own screen can go");
        };
        run(&mut s, &l);
        assert_eq!(config(&s).shown().len(), 12);
        assert!(!config(&s).is_shown(NaviScreen::Own(3)));
    }

    /// Every page fits the ten-foot rule and its lines are ones the
    /// settings take; a chosen value goes back to the fields.
    #[test]
    fn a_value_is_picked_from_its_group() {
        let mut s = Settings::default();
        let ride = NaviScreen::Ride;
        let pages = [
            Page::NaviScreens,
            Page::NaviList,
            Page::NaviScreen(NaviScreen::Own(1)),
            Page::NaviPick(ride, 5),
            Page::NaviReset,
        ];
        for p in pages
            .into_iter()
            .chain((0..6).map(|g| Page::NaviPickGroup(ride, 5, g)))
        {
            let r = labels(p, &s);
            assert!((1..=6).contains(&r.len()), "{p:?}: {r:?}");
            assert!(r.iter().all(|l| l.is_ascii()), "{p:?}: {r:?}");
        }
        // Through the menu: the screen, its fields, the group, the value.
        let mut m = Menu::default();
        m.apply_with(Action::OpenSub(Page::NaviFields(ride)), |p| rows(p, &s));
        m.apply_with(Action::Click(1), |p| rows(p, &s));
        assert_eq!(m.page(), Some(model::Page::Sub(Page::NaviPick(ride, 1))));
        m.apply_with(Action::Click(1), |p| rows(p, &s));
        assert_eq!(
            m.page(),
            Some(model::Page::Sub(Page::NaviPickGroup(ride, 1, 1)))
        );
        let e = m.apply_with(Action::Click(4), |p| rows(p, &s));
        let Effect::Command(l) = e else {
            panic!("{e:?}");
        };
        assert_eq!(m.page(), Some(model::Page::Sub(Page::NaviFields(ride))));
        run(&mut s, &l);
        assert_eq!(
            labels(Page::NaviFields(ride), &s)[1],
            "Field 2:  < Normalised power >"
        );
    }
}
