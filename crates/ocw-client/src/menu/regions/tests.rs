//! The picker (menu model, Bevy-free; spec 4.7.4 tests): "All" first and
//! what it selects, dropdowns appearing and hiding, folding, only built
//! areas, Q9's rule, globe ↔ dropdowns, the sizes with overlaps once, the
//! actions with their questions, the disk and quota lines – on the area
//! index shipped with the apps (today's worlds, R-1).

use std::sync::OnceLock;

use ocw_world::area_index::{AreaIndex, read_index};
use ocw_worldstore::regions::{RegionStatus, State, Status};

use super::*;
use crate::menu::model::{Action, Menu, Page as MenuPage};
use crate::region_selection::{RegionSelection, Source};

/// The index shipped with the apps (`assets/areas/`).
fn index() -> &'static AreaIndex {
    static I: OnceLock<AreaIndex> = OnceLock::new();
    I.get_or_init(|| {
        read_index(include_bytes!(
            "../../../../../assets/areas/areas.json.deflate"
        ))
        .unwrap()
        .index
    })
}

const FREIBURG_RB: &str = "osm-r2106112";
const LOERRACH: &str = "osm-r62587";
const BREISGAU: &str = "osm-r62783";
const ORTENAU: &str = "osm-r62624";

fn area(id: &str) -> Selection {
    Selection::Area(id.into())
}

fn info<'a>(sel: &'a Selection, downloads: &'a Status) -> RegionsInfo<'a> {
    RegionsInfo {
        index: Some(index()),
        selection: sel,
        downloads,
        downloader: Downloader::Available,
        cache_gb: 5,
    }
}

fn status(id: &str, state: State, done: u64, total: u64) -> RegionStatus {
    RegionStatus {
        id: id.into(),
        name: name(index(), &Selection::from_region_id(id)),
        state: Some(state),
        done,
        total,
        update: None,
        worlds: vec!["europe/germany/black-forest".into()],
        tiles: Default::default(),
    }
}

fn titles(c: &Cascade) -> Vec<String> {
    c.levels.iter().map(|l| l.title.clone()).collect()
}

#[test]
fn all_is_first_in_every_dropdown_and_selects_the_area_above() {
    let sel = area(LOERRACH);
    let c = cascade(index(), &sel, PARTLY_BUILT);
    // Germany › Baden-Württemberg (folded: the only Land) › Freiburg ›
    // Lörrach.
    // (The names without their level's word: one line.)
    assert_eq!(
        c.path_line(index()),
        "Germany › Baden-Württemberg › Freiburg › Lörrach"
    );
    // The rows' values too; the lists keep the whole names.
    let s0 = Status::default();
    let r = rows(Page::Regions, &info(&sel, &s0));
    assert_eq!(r[2].value.as_deref(), Some("Freiburg"));
    assert_eq!(r[3].value.as_deref(), Some("Lörrach"));
    assert_eq!(
        titles(&c),
        ["Country", "Regierungsbezirk", "Landkreis / Stadtkreis"]
    );
    let s = Status::default();
    let i = info(&sel, &s);
    for (k, level) in c.levels.iter().enumerate() {
        let rows = rows(Page::RegionLevel(k), &i);
        assert_eq!(rows[0].label, "All", "dropdown {k}");
        assert_eq!(rows.len(), level.options.len() + 1);
        // "All" selects the area above the dropdown.
        let want = match k {
            0 => "region select all".to_string(),
            1 => "region select DE-BW".to_string(),
            _ => format!("region select {FREIBURG_RB}"),
        };
        assert_eq!(rows[0].confirm, Some(Activate::CommandBack(want)));
        // Sorted by name after it.
        let names: Vec<String> = level.options.iter().map(|a| a.display_name()).collect();
        let mut sorted = names.clone();
        sorted.sort_by_key(|n| n.to_lowercase());
        assert_eq!(names, sorted);
    }
    // The chosen one is marked in its list.
    let districts = rows(Page::RegionLevel(2), &i);
    let chosen: Vec<&str> = districts
        .iter()
        .filter(|r| r.value.as_deref().is_some_and(|v| v.ends_with("(chosen)")))
        .map(|r| r.label.as_str())
        .collect();
    assert_eq!(chosen, ["Landkreis Lörrach"]);
    // "All" under Germany downloads all of Baden-Württemberg's tiles.
    let all = download_set(index(), &area("DE-BW")).unwrap();
    assert_eq!(all, index().download_set(&["DE-BW"]));
    // "All" countries: every country's tiles, shared ones once.
    let every = download_set(index(), &Selection::All).unwrap();
    let sum: u64 = index().countries().iter().map(|a| a.bytes).sum();
    assert!(
        every.bytes <= sum && every.bytes > 2_000_000_000,
        "{}",
        every.bytes
    );
}

#[test]
fn lower_dropdowns_appear_and_hide() {
    let levels = |sel: Selection| titles(&cascade(index(), &sel, PARTLY_BUILT));
    // Nothing chosen: the countries only.
    assert_eq!(levels(Selection::All), ["Country"]);
    // Germany: its Regierungsbezirke (the Land folded).
    assert_eq!(levels(area("DE")), ["Country", "Regierungsbezirk"]);
    // "All" in that dropdown (= Baden-Württemberg): the same, no district.
    assert_eq!(levels(area("DE-BW")), ["Country", "Regierungsbezirk"]);
    // A Regierungsbezirk: its districts appear.
    assert_eq!(
        levels(area(FREIBURG_RB)),
        ["Country", "Regierungsbezirk", "Landkreis / Stadtkreis"]
    );
    // A ready-made region: the dropdowns at "All".
    assert_eq!(levels(Selection::Ready("black-forest".into())), ["Country"]);
    // ← / → on the Regierungsbezirk row step to "All" and to Karlsruhe.
    let s = Status::default();
    let sel = area(FREIBURG_RB);
    let r = rows(Page::Regions, &info(&sel, &s));
    let rb = r.iter().find(|r| r.label == "Regierungsbezirk").unwrap();
    assert_eq!(rb.value.as_deref(), Some("Freiburg"));
    assert_eq!(rb.left.as_deref(), Some("region select DE-BW"));
    assert_eq!(rb.right.as_deref(), Some("region select osm-r22027"));
    assert_eq!(rb.confirm, Some(Activate::Open(Page::RegionLevel(1))));
}

#[test]
fn single_entries_fold_into_the_path_line() {
    // Spain › Canarias › Santa Cruz de Tenerife › Tenerife: one entry each.
    let c = cascade(index(), &area("ES"), PARTLY_BUILT);
    assert_eq!(titles(&c), ["Country"]);
    assert_eq!(
        c.path_line(index()),
        "Spain › Canarias (Canary Islands) › Santa Cruz de Tenerife › Tenerife"
    );
    // Liechtenstein and Andorra: no levels below the country.
    for id in ["LI", "AD"] {
        let c = cascade(index(), &area(id), PARTLY_BUILT);
        assert_eq!(titles(&c), ["Country"], "{id}");
        assert_eq!(c.path.len(), 1);
    }
}

#[test]
fn only_built_areas_are_listed_and_q9_is_one_rule() {
    let idx = index();
    let l = idx.area(LOERRACH).unwrap();
    // (a), decided: with its share and size.
    assert_eq!(
        listed(idx, l, PartlyBuilt::WithShare).unwrap().label(),
        "Landkreis Lörrach – 39 % built, 130 MB"
    );
    assert_eq!(PARTLY_BUILT, PartlyBuilt::WithShare);
    // (c): without a note.
    assert_eq!(
        listed(idx, l, PartlyBuilt::WithoutNote).unwrap().label(),
        "Landkreis Lörrach – 130 MB"
    );
    // (b): only complete districts – Lörrach goes, the Ortenaukreis and
    // the city of Freiburg stay; the levels above stay listed.
    assert!(listed(idx, l, PartlyBuilt::OnlyComplete).is_none());
    assert!(listed(idx, idx.area(ORTENAU).unwrap(), PartlyBuilt::OnlyComplete).is_some());
    let rb = idx.area(FREIBURG_RB).unwrap();
    assert_eq!(
        listed(idx, rb, PartlyBuilt::OnlyComplete).unwrap().detail,
        "50 % built, 1.4 GB"
    );
    let c = cascade(idx, &area(FREIBURG_RB), PartlyBuilt::OnlyComplete);
    let names: Vec<String> = c.levels[2].options.iter().map(|a| a.name.clone()).collect();
    assert_eq!(names, ["Freiburg im Breisgau", "Ortenaukreis"]);
    // A fully built district shows its size only.
    assert_eq!(
        listed(idx, idx.area(ORTENAU).unwrap(), PARTLY_BUILT)
            .unwrap()
            .label(),
        "Ortenaukreis – 600 MB"
    );
    // Every listed area has built tiles.
    for a in &idx.areas {
        if listed(idx, a, PARTLY_BUILT).is_some() {
            assert!(!a.tiles.is_empty(), "{}", a.id);
        }
    }
}

#[test]
fn the_globe_and_the_dropdowns_stay_in_sync() {
    // Through the one seam with the globe (R-3): `RegionSelection`.
    let idx = index();
    let mut s = RegionSelection::default();
    assert_eq!(Selection::current(idx, &s), Selection::All);
    // Todtnau (Landkreis Lörrach's built north-east): zoomed out Germany,
    // closer the Regierungsbezirk, close in the district.
    let (lat, lon) = (47.829, 7.944);
    assert_eq!(pick_at(idx, lat, lon, 0).as_deref(), Some("DE"));
    assert_eq!(pick_at(idx, lat, lon, 2).as_deref(), Some(FREIBURG_RB));
    let id = pick_at(idx, lat, lon, 3);
    assert_eq!(id.as_deref(), Some(LOERRACH));
    s.pick(id.as_deref());
    assert_eq!(s.source(), Source::Globe);
    // The dropdowns follow with their parents set.
    let sel = Selection::current(idx, &s);
    assert_eq!(sel, area(LOERRACH));
    let c = cascade(idx, &sel, PARTLY_BUILT);
    let chosen: Vec<String> = c
        .levels
        .iter()
        .map(|l| l.chosen.map_or("All".into(), |a| a.id.clone()))
        .collect();
    assert_eq!(chosen, ["DE", FREIBURG_RB, LOERRACH]);
    // A pick does not move the globe's camera.
    assert_eq!(s.take_frame_request(), None);
    // Outside the built areas: nothing changes, "Not built yet".
    let r = s.revision();
    let miss = pick_at(idx, 40.0, -30.0, 3);
    assert_eq!(miss, None);
    s.pick(miss.as_deref());
    assert_eq!(s.notice(), Some("Not built yet"));
    assert_eq!(s.revision(), r);
    assert_eq!(Selection::current(idx, &s), area(LOERRACH));
    // A dropdown choice selects and frames the area (the globe flies
    // there); "All" and a ready-made region read back the same.
    s.choose(area(ORTENAU).id());
    assert_eq!(s.source(), Source::Dropdowns);
    assert_eq!(s.take_frame_request().as_deref(), Some(ORTENAU));
    for sel in [
        Selection::All,
        Selection::Ready("tenerife".into()),
        area("DE-BW"),
    ] {
        s.choose(sel.id());
        assert_eq!(Selection::current(idx, &s), sel);
        assert_eq!(Selection::from_region_id(&sel.region_id()), sel);
    }
}

#[test]
fn sizes_count_shared_tiles_once() {
    let idx = index();
    let a = idx.area(LOERRACH).unwrap().bytes;
    let b = idx.area(BREISGAU).unwrap().bytes;
    let both = union(idx, &[LOERRACH.into(), BREISGAU.into()]).bytes;
    assert!(both < a + b, "{both} < {a} + {b}");
    assert!(both > a.max(b));
    // The download list says the total of its regions, once.
    let s = Status {
        regions: vec![
            status(LOERRACH, State::Done, a, a),
            status(BREISGAU, State::Downloading, b / 2, b),
        ],
        ..Status::default()
    };
    let sel = Selection::All;
    let text = super::text(Page::RegionDownloads, &info(&sel, &s));
    assert_eq!(
        text,
        [format!(
            "2 regions, {} together (tiles they share counted once).",
            format_size(both)
        )]
    );
    // With Lörrach kept, Breisgau-Hochschwarzwald says what is here and
    // what is left to download.
    let s = Status {
        regions: vec![status(LOERRACH, State::Done, a, a)],
        ..Status::default()
    };
    let sel = area(BREISGAU);
    let t = super::text(Page::Regions, &info(&sel, &s));
    let new = both - a;
    assert!(
        b > new && t[2].contains(&format!("{} new", format_size(new))),
        "{t:?}"
    );
}

#[test]
fn the_action_follows_the_download_and_asks_before_it_removes() {
    let sel = area(LOERRACH);
    let action = |s: &Status| {
        rows(Page::Regions, &info(&sel, s))
            .into_iter()
            .rev()
            .nth(1)
            .unwrap()
    };
    let none = Status::default();
    let r = action(&none);
    assert_eq!(r.label, "Download");
    assert_eq!(r.value.as_deref(), Some("130 MB + 460 MB package data"));
    assert_eq!(
        r.confirm,
        Some(Activate::Command(format!("region download {LOERRACH}")))
    );
    let with = |state, update| Status {
        regions: vec![RegionStatus {
            update,
            ..status(LOERRACH, state, 52_000_000, 130_000_000)
        }],
        ..Status::default()
    };
    let r = action(&with(State::Downloading, None));
    assert_eq!(r.label, "Pause");
    assert_eq!(r.value.as_deref(), Some("40 % of 130 MB, downloading"));
    assert_eq!(
        r.confirm,
        Some(Activate::Command(format!("region pause {LOERRACH}")))
    );
    let r = action(&with(State::Paused, None));
    assert_eq!(
        (r.label.as_str(), r.confirm),
        (
            "Resume",
            Some(Activate::Command(format!("region resume {LOERRACH}")))
        )
    );
    let r = action(&with(State::Done, Some(14_000_000)));
    assert_eq!(r.label, "Update");
    assert_eq!(r.value.as_deref(), Some("14 MB of 130 MB changed"));
    let done = with(State::Done, None);
    let r = action(&done);
    assert_eq!(r.label, "Delete");
    let line = format!("region delete {LOERRACH}");
    assert_eq!(r.confirm, Some(Activate::AskRegionDelete(line.clone())));
    // The question: Cancel focused, then what goes and what stays.
    let mut m = Menu::default();
    let rows_of = |p| rows(p, &info(&sel, &done));
    m.apply_with(Action::OpenSub(Page::Regions), rows_of);
    let at = rows_of(Page::Regions)
        .iter()
        .position(|r| r.label == "Delete")
        .unwrap();
    m.apply_with(Action::Click(at), rows_of);
    assert_eq!(m.page(), Some(MenuPage::ConfirmRegionDelete));
    assert_eq!(m.focus(), 1);
    assert_eq!(m.labels(), ["Delete the region", "Cancel"]);
    assert_eq!(m.pending(), Some(line.as_str()));
    assert_eq!(
        confirm_text(&line, &info(&sel, &done)),
        [
            "Delete Landkreis Lörrach (130 MB)? It no longer rides offline. Tiles other downloaded regions use stay."
        ]
    );
    // Cancel keeps it; confirming runs the line.
    m.apply_with(Action::Confirm, rows_of);
    assert_eq!(m.page(), Some(MenuPage::Sub(Page::Regions)));
    m.apply_with(Action::Click(at), rows_of);
    assert_eq!(
        m.apply_with(Action::Click(0), rows_of),
        crate::menu::model::Effect::Command(line)
    );
    // A running download's page: pause, cancel (asks first).
    let running = with(State::Downloading, None);
    let page = rows(Page::RegionDownload(0), &info(&sel, &running));
    let labels: Vec<&str> = page.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "State",
            "Pause",
            "Show on the Regions page",
            "Cancel the download"
        ]
    );
    let cancel = format!("region cancel {LOERRACH}");
    assert_eq!(
        page[3].confirm,
        Some(Activate::AskRegionCancel(cancel.clone()))
    );
    assert_eq!(
        confirm_text(&cancel, &info(&sel, &running)),
        [
            "Stop downloading Landkreis Lörrach and remove the 52 MB fetched so far? Tiles other downloaded regions use stay."
        ]
    );
    // A gone region's page has no rows (the menu goes back).
    assert!(rows(Page::RegionDownload(3), &info(&sel, &running)).is_empty());
}

#[test]
fn the_disk_and_quota_lines() {
    let sel = area(ORTENAU);
    // Room: the free space and what is kept, the cache setting.
    let s = Status {
        free: Some(412_000_000_000),
        stored: 1_200_000_000,
        ..Status::default()
    };
    let t = super::text(Page::Regions, &info(&sel, &s));
    assert!(
        t.contains(&"412.0 GB free; regions 1.2 GB; tile cache 5 GB.".to_string()),
        "{t:?}"
    );
    // A package-based download says what it takes on top (S-2, until S-3).
    let d = rows(Page::Regions, &info(&sel, &s));
    let d = d.iter().find(|r| r.label == "Download").unwrap();
    assert!(
        d.value
            .as_deref()
            .is_some_and(|v| v.ends_with(" package data")),
        "{d:?}"
    );
    // At most four lines: the page-fit test's budget.
    // Three paragraphs, each one line in the menu's width (52
    // characters) but the path: the page-fit test's budget beside the
    // globe.
    assert!(t.len() <= 3, "{t:?}");
    assert!(t[1..].iter().all(|l| l.chars().count() <= 52), "{t:?}");
    // Nothing kept yet: "none".
    let none = Status {
        free: Some(412_000_000_000),
        ..Status::default()
    };
    let t0 = super::text(Page::Regions, &info(&sel, &none));
    assert!(
        t0.contains(&"412.0 GB free; regions none; tile cache 5 GB.".to_string()),
        "{t0:?}"
    );
    // Not enough: the line says it and Download is dimmed.
    let s = Status {
        free: Some(300_000_000),
        ..Status::default()
    };
    let i = info(&sel, &s);
    let t = super::text(Page::Regions, &i);
    assert!(
        t.iter()
            .any(|l| l == "Not enough space: needs 860 MB, 300 MB free."),
        "{t:?}"
    );
    let d = rows(Page::Regions, &i);
    let d = d.iter().find(|r| r.label == "Download").unwrap();
    assert_eq!(d.confirm, Some(Activate::Disabled));
    // The browser: no downloads yet, it says why.
    let s = Status::default();
    let i = RegionsInfo {
        downloader: Downloader::Missing(BROWSER_LATER),
        ..info(&sel, &s)
    };
    let t = super::text(Page::Regions, &i);
    assert!(t.contains(&BROWSER_LATER.to_string()));
    let d = rows(Page::Regions, &i);
    assert_eq!(
        d.iter().find(|r| r.label == "Download").unwrap().confirm,
        Some(Activate::Disabled)
    );
    // The attribution is on the globe's bar (or, without the globe, in
    // the status line: ocw-ui), not in the page's text.
    assert!(!t.iter().any(|l| l.contains(super::ATTRIBUTION)));
}

#[test]
fn every_selection_fits_the_ten_foot_page() {
    let idx = index();
    let s = Status::default();
    let mut sels: Vec<Selection> = vec![Selection::All];
    sels.extend(idx.areas.iter().map(|a| Selection::Area(a.id.clone())));
    sels.extend(
        idx.ready_made
            .iter()
            .map(|r| Selection::Ready(r.id.clone())),
    );
    for sel in &sels {
        let i = info(sel, &s);
        let r = rows(Page::Regions, &i);
        // Rows and Back within the seven items of a page.
        assert!(
            r.len() < crate::menu::model::MAX_ITEMS,
            "{sel:?}: {}",
            r.len()
        );
        for row in &r {
            assert!(
                crate::menu::model::row_label(row).chars().count() <= 60,
                "{sel:?}: {row:?}"
            );
        }
        assert!(super::text(Page::Regions, &i).len() <= 6, "{sel:?}");
        // Every line a row runs is a `region` line.
        for row in &r {
            for line in [&row.left, &row.right].into_iter().flatten() {
                assert!(line.starts_with("region select "), "{line}");
            }
        }
    }
    // The ready-made row steps through the four regions.
    let sel = Selection::Ready("tenerife".into());
    let r = rows(Page::Regions, &info(&sel, &s));
    assert_eq!(r[0].value.as_deref(), Some("Tenerife"));
    assert_eq!(
        r[0].left.as_deref(),
        Some("region select ready:black-forest")
    );
    assert_eq!(
        r[0].right.as_deref(),
        Some("region select ready:liechtenstein")
    );
    let names: Vec<String> = rows(Page::RegionReady, &info(&sel, &s))
        .iter()
        .map(|r| r.label.clone())
        .collect();
    assert_eq!(
        names,
        ["Black Forest", "Tenerife", "Liechtenstein", "Andorra"]
    );
}

#[test]
fn a_request_holds_the_tiles_of_its_worlds() {
    let idx = index();
    let r = request(idx, &Selection::Ready("black-forest".into())).unwrap();
    assert_eq!(r.id, "ready:black-forest");
    assert_eq!(r.name, "Black Forest");
    assert_eq!(worlds_of(&r).len(), 3);
    assert_eq!(r.estimate, idx.download_set(&["black-forest"]).bytes);
    let r = request(idx, &area(LOERRACH)).unwrap();
    assert_eq!(
        worlds_of(&r).keys().collect::<Vec<_>>(),
        ["europe/germany/black-forest"]
    );
    assert!(request(idx, &area("osm-r1")).is_none());
    for id in ["all", "ready:andorra", LOERRACH] {
        assert_eq!(Selection::from_region_id(id).region_id(), id);
    }
}
