//! The globe's place and road names from the grid's name index (spec
//! 4.7.5 E4, 3.2.1 Q1: "at a certain zoom level start showing city names,
//! the more you zoom in show also street names (of the bigger ones
//! first). but never let the view get cluttered or too full").
//!
//! - **By zoom:** each place rank and road class has the camera altitude
//!   from which it is named ([`place_below_km`], [`road_below_km`]):
//!   cities from 500 km, towns from 150 km, villages from 45 km, hamlets
//!   and suburbs from 15 km; trunk and primary roads from 35 km, secondary
//!   from 18 km, tertiary from 9 km, the other streets from 5 km.
//! - **The biggest first:** candidates are taken by priority (cities,
//!   towns, the major roads, villages, the smaller roads, hamlets), then
//!   population or length, then whether they were shown last time (no
//!   flicker while the globe turns), then nearness to the middle.
//! - **Never crowded:** a label is placed only where its box (with a
//!   margin) overlaps no label placed before and nothing the caller keeps
//!   free (the area names, the pins); at most [`MAX_LABELS`] on the
//!   screen, [`MAX_ROAD_LABELS`] of them roads; a road's name only where
//!   the road on the screen is longer than its text, and once per name
//!   unless far apart.
//!
//! Pure: the caller draws the labels.

use std::collections::BTreeSet;

use ocw_world::graph::RoadClass;
use ocw_world::grid::names::NameIndex;

use super::camera::{GlobeCamera, Viewport};

/// Labels on the screen at most.
pub const MAX_LABELS: usize = 24;
/// Road labels at most.
pub const MAX_ROAD_LABELS: usize = 10;
/// Space kept free around every label (px).
pub const PAD_PX: f64 = 6.0;
/// More space a label not shown last time needs to appear (px).
pub const APPEAR_PAD_PX: f64 = 6.0;
/// Two labels of the same road name at least this far apart (px).
const SAME_NAME_PX: f64 = 320.0;
/// The label's height for a size of 1 (px).
const LINE_PX: f64 = 18.0;

/// The altitude (km) below which places of `rank` are named.
pub fn place_below_km(rank: u8) -> f64 {
    match rank {
        0 => 500.0,
        1 => 150.0,
        2 => 45.0,
        3 => 15.0,
        _ => 0.0,
    }
}

/// The altitude (km) below which roads of `class` are named.
pub fn road_below_km(class: RoadClass) -> f64 {
    match class {
        RoadClass::Trunk | RoadClass::Primary => 35.0,
        RoadClass::Secondary => 18.0,
        RoadClass::Tertiary => 9.0,
        RoadClass::Unclassified | RoadClass::Residential => 5.0,
        _ => 3.5,
    }
}

/// What a label names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameKind {
    Place { rank: u8 },
    Road { class: RoadClass },
}

/// A label to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct NameLabel {
    /// Stable across frames (the hysteresis).
    pub id: u64,
    pub text: String,
    /// Its middle on the screen (px).
    pub at: [f64; 2],
    pub kind: NameKind,
    /// Its text size relative to the area names' (1).
    pub size: f64,
}

/// A label's box: left, top, right, bottom (px).
pub type LabelBox = [f64; 4];

fn fnv(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in *p {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The text size of a kind.
pub fn size_of(kind: NameKind) -> f64 {
    match kind {
        NameKind::Place { rank: 0 } => 1.3,
        NameKind::Place { rank: 1 } => 1.12,
        NameKind::Place { rank: 2 } => 1.0,
        NameKind::Place { .. } => 0.9,
        NameKind::Road { .. } => 0.85,
    }
}

/// Priority: lower first.
fn priority(kind: NameKind) -> u8 {
    match kind {
        NameKind::Place { rank } => rank.saturating_mul(2),
        NameKind::Road { class } => match class {
            RoadClass::Trunk | RoadClass::Primary => 3,
            RoadClass::Secondary => 5,
            RoadClass::Tertiary => 7,
            _ => 9,
        },
    }
}

struct Candidate {
    id: u64,
    text: String,
    /// Where it may go, the best first (a road: along its stretch).
    ats: Vec<[f64; 2]>,
    kind: NameKind,
    /// Population or the road's length on the screen (bigger first).
    weight: f64,
}

/// The box of `text` at `at` with `size` (`char_px` a character at 1).
pub fn label_box(text: &str, at: [f64; 2], size: f64, char_px: f64) -> LabelBox {
    let w = text.chars().count() as f64 * char_px * size + 6.0;
    let h = LINE_PX * size;
    [
        at[0] - w / 2.0,
        at[1] - h / 2.0,
        at[0] + w / 2.0,
        at[1] + h / 2.0,
    ]
}

fn overlaps(a: &LabelBox, b: &LabelBox, pad: f64) -> bool {
    a[0] - pad < b[2] && a[2] + pad > b[0] && a[1] - pad < b[3] && a[3] + pad > b[1]
}

/// The labels to draw for `files` (the name files of what the camera
/// sees), avoiding `occupied` boxes; `previous`: the ids shown last time.
pub fn layout<'a>(
    files: impl IntoIterator<Item = &'a NameIndex>,
    cam: &GlobeCamera,
    vp: Viewport,
    char_px: f64,
    occupied: &[LabelBox],
    previous: &BTreeSet<u64>,
) -> Vec<NameLabel> {
    let alt = cam.altitude_km;
    let inside = |p: [f64; 2]| p[0] >= 0.0 && p[1] >= 0.0 && p[0] <= vp.width && p[1] <= vp.height;
    let mut cands: Vec<Candidate> = Vec::new();
    let mut seen_places = BTreeSet::new();
    for f in files {
        for p in &f.places {
            if alt > place_below_km(p.rank) {
                continue;
            }
            let Some(at) = cam.project(vp, p.lat, p.lon).filter(|a| inside(*a)) else {
                continue;
            };
            let id = fnv(&[b"p", p.name.as_bytes(), &[p.rank]]);
            // A place listed twice (two levels or squares) once.
            if !seen_places.insert((id, (p.lat * 1e4) as i64, (p.lon * 1e4) as i64)) {
                continue;
            }
            cands.push(Candidate {
                id: fnv(&[
                    b"p",
                    p.name.as_bytes(),
                    &((p.lat * 1e4) as i64).to_le_bytes(),
                    &((p.lon * 1e4) as i64).to_le_bytes(),
                ]),
                text: p.name.clone(),
                ats: vec![at],
                kind: NameKind::Place { rank: p.rank },
                weight: f64::from(p.population.unwrap_or(0)),
            });
        }
        for r in &f.roads {
            if alt > road_below_km(r.class) {
                continue;
            }
            let kind = NameKind::Road { class: r.class };
            // The road's visible stretches on the screen: its segments
            // clipped to the view (a road crossing the view with its
            // points outside it still counts).
            let pts: Vec<Option<[f64; 2]>> = r
                .points
                .iter()
                .map(|q| cam.project(vp, q[0], q[1]))
                .collect();
            let mut runs: Vec<Vec<[f64; 2]>> = vec![Vec::new()];
            for w in pts.windows(2) {
                let clipped = match (w[0], w[1]) {
                    (Some(a), Some(b)) => clip(a, b, vp),
                    _ => None,
                };
                match clipped {
                    Some((a, b, cut_end)) => {
                        let run = runs.last_mut().expect("one");
                        if run.last() != Some(&a) {
                            if !run.is_empty() {
                                runs.push(Vec::new());
                            }
                            runs.last_mut().expect("one").push(a);
                        }
                        runs.last_mut().expect("one").push(b);
                        if cut_end {
                            runs.push(Vec::new());
                        }
                    }
                    None => {
                        if !runs.last().expect("one").is_empty() {
                            runs.push(Vec::new());
                        }
                    }
                }
            }
            let need = r.name.chars().count() as f64 * char_px * size_of(kind) * 1.2;
            for run in runs.iter().filter(|r| r.len() >= 2) {
                let len: f64 = run
                    .windows(2)
                    .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
                    .sum();
                if len < need {
                    continue;
                }
                // Along the stretch: its middle first, then a third and
                // two thirds, a quarter and three quarters of the way.
                let ats = [0.5, 0.35, 0.65, 0.25, 0.75]
                    .iter()
                    .map(|f| along(run, len * f))
                    .collect();
                cands.push(Candidate {
                    id: fnv(&[b"r", r.name.as_bytes(), &[r.class as u8]]),
                    text: r.name.clone(),
                    ats,
                    kind,
                    weight: len,
                });
            }
        }
    }
    let centre = [vp.width / 2.0, vp.height / 2.0];
    cands.sort_by(|a, b| {
        priority(a.kind)
            .cmp(&priority(b.kind))
            .then(b.weight.total_cmp(&a.weight))
            .then(previous.contains(&b.id).cmp(&previous.contains(&a.id)))
            .then(
                (a.ats[0][0] - centre[0])
                    .hypot(a.ats[0][1] - centre[1])
                    .total_cmp(&(b.ats[0][0] - centre[0]).hypot(b.ats[0][1] - centre[1])),
            )
            .then(a.id.cmp(&b.id))
    });
    let mut placed: Vec<LabelBox> = Vec::new();
    let mut out: Vec<NameLabel> = Vec::new();
    let mut roads = 0usize;
    for c in cands {
        if out.len() >= MAX_LABELS {
            break;
        }
        let is_road = matches!(c.kind, NameKind::Road { .. });
        if is_road && roads >= MAX_ROAD_LABELS {
            continue;
        }
        if out.iter().any(|l| l.id == c.id && !is_road) {
            continue;
        }
        let size = size_of(c.kind);
        let pad = PAD_PX
            + if previous.contains(&c.id) {
                0.0
            } else {
                APPEAR_PAD_PX
            };
        let fits = |at: [f64; 2], placed: &[LabelBox], out: &[NameLabel]| {
            if is_road
                && out.iter().any(|l| {
                    l.text == c.text && (l.at[0] - at[0]).hypot(l.at[1] - at[1]) < SAME_NAME_PX
                })
            {
                return None;
            }
            let b = label_box(&c.text, at, size, char_px);
            if b[0] < 0.0 || b[1] < 0.0 || b[2] > vp.width || b[3] > vp.height {
                return None;
            }
            (!placed.iter().chain(occupied).any(|o| overlaps(&b, o, pad))).then_some(b)
        };
        let Some((at, b)) = c
            .ats
            .iter()
            .find_map(|&at| fits(at, &placed, &out).map(|b| (at, b)))
        else {
            continue;
        };
        placed.push(b);
        if is_road {
            roads += 1;
        }
        out.push(NameLabel {
            id: c.id,
            text: c.text,
            at,
            kind: c.kind,
            size,
        });
    }
    out
}

/// The segment `a`–`b` clipped to the view (Liang–Barsky): its visible
/// ends and whether the end was cut.
fn clip(a: [f64; 2], b: [f64; 2], vp: Viewport) -> Option<([f64; 2], [f64; 2], bool)> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [
        (-dx, a[0]),
        (dx, vp.width - a[0]),
        (-dy, a[1]),
        (dy, vp.height - a[1]),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
        }
    }
    if t0 > t1 {
        return None;
    }
    let at = |t: f64| [a[0] + dx * t, a[1] + dy * t];
    Some((at(t0), at(t1), t1 < 1.0))
}

/// The point `d` px along `run`.
fn along(run: &[[f64; 2]], d: f64) -> [f64; 2] {
    let mut left = d;
    for w in run.windows(2) {
        let seg = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        if seg >= left && seg > 0.0 {
            let t = left / seg;
            return [
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ];
        }
        left -= seg;
    }
    run[run.len() - 1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::grid::names::{NameLevel, NamedPlace, NamedRoad};
    use ocw_world::grid::root::Square;
    use ocw_world::places::PlaceKind;

    const VP: Viewport = Viewport {
        width: 853.0,
        height: 720.0,
    };
    const CHAR: f64 = 8.0;

    /// A made-up region around 48.9 N, 8.4 E: a city, towns, villages,
    /// hamlets on a grid, a primary road through the city, many streets.
    fn region() -> Vec<NameIndex> {
        let sq = Square::parse("32N/448/5376/64").unwrap();
        let mut places = vec![NamedPlace {
            kind: PlaceKind::City,
            rank: 0,
            population: Some(300_000),
            lat: 48.9,
            lon: 8.4,
            name: "Grand Ville".into(),
        }];
        let kinds = [
            (PlaceKind::Town, 1u8),
            (PlaceKind::Village, 2),
            (PlaceKind::Hamlet, 3),
        ];
        for i in 0..12 {
            for j in 0..12 {
                let (kind, rank) = kinds[(i * 12 + j) % 3];
                places.push(NamedPlace {
                    kind,
                    rank,
                    population: None,
                    lat: 48.6 + i as f64 * 0.05,
                    lon: 8.1 + j as f64 * 0.05,
                    name: format!("Ort {i}-{j}"),
                });
            }
        }
        let mut roads = vec![NamedRoad {
            class: RoadClass::Primary,
            name: "Hauptstrasse".into(),
            points: vec![[48.86, 8.4], [48.94, 8.4]],
        }];
        for k in 0..60 {
            let lat = 48.895 + f64::from(k) * 0.0003;
            roads.push(NamedRoad {
                class: RoadClass::Residential,
                name: format!("Gasse {k}"),
                points: vec![[lat, 8.39], [lat, 8.41]],
            });
        }
        vec![
            NameIndex {
                square: sq,
                level: NameLevel::Places,
                places,
                roads: roads[..1].to_vec(),
            },
            NameIndex {
                square: sq,
                level: NameLevel::Streets,
                places: Vec::new(),
                roads: roads[1..].to_vec(),
            },
        ]
    }

    fn shown(alt: f64) -> Vec<NameLabel> {
        let cam = GlobeCamera::new(48.9, 8.4, alt);
        layout(&region(), &cam, VP, CHAR, &[], &BTreeSet::new())
    }

    fn texts(l: &[NameLabel]) -> Vec<&str> {
        l.iter().map(|l| l.text.as_str()).collect()
    }

    /// Spec 3.2.1 Q1: city names from a zoom on, the smaller places as the
    /// globe comes down, street names close up – the major road first.
    #[test]
    fn names_come_by_zoom_the_biggest_first() {
        assert!(shown(2000.0).is_empty(), "too far: no names");
        let high = shown(300.0);
        assert_eq!(texts(&high), ["Grand Ville"], "only the city at 300 km");
        let region = shown(100.0);
        assert_eq!(region[0].text, "Grand Ville");
        assert!(
            region
                .iter()
                .all(|l| matches!(l.kind, NameKind::Place { rank } if rank <= 1))
        );
        assert!(region.len() > 3, "towns too: {:?}", texts(&region));
        let near = shown(12.0);
        assert!(
            near.iter().any(|l| l.text == "Hauptstrasse"),
            "{:?}",
            texts(&near)
        );
        assert!(
            !near.iter().any(|l| l.text.starts_with("Gasse")),
            "no streets at 12 km"
        );
        let close = shown(3.5);
        assert!(
            close.iter().any(|l| l.text.starts_with("Gasse")),
            "{:?}",
            texts(&close)
        );
    }

    /// Never crowded: no two boxes overlap (with the margin), at most
    /// [`MAX_LABELS`] and [`MAX_ROAD_LABELS`], nothing over what the caller
    /// keeps free, a road's name once nearby.
    #[test]
    fn labels_never_crowd() {
        for alt in [400.0, 120.0, 45.0, 15.0, 8.0, 4.0, 3.0] {
            let cam = GlobeCamera::new(48.9, 8.4, alt);
            let keep = [[400.0, 340.0, 460.0, 380.0]];
            let l = layout(&region(), &cam, VP, CHAR, &keep, &BTreeSet::new());
            assert!(l.len() <= MAX_LABELS);
            let roads = l
                .iter()
                .filter(|l| matches!(l.kind, NameKind::Road { .. }))
                .count();
            assert!(roads <= MAX_ROAD_LABELS);
            let boxes: Vec<LabelBox> = l
                .iter()
                .map(|l| label_box(&l.text, l.at, l.size, CHAR))
                .collect();
            for (i, a) in boxes.iter().enumerate() {
                assert!(
                    !overlaps(a, &keep[0], 0.0),
                    "{alt} km: {} over a pin",
                    l[i].text
                );
                for b in &boxes[i + 1..] {
                    assert!(!overlaps(a, b, PAD_PX - 0.01), "{alt} km: overlap");
                }
                assert!(a[0] >= 0.0 && a[2] <= VP.width && a[1] >= 0.0 && a[3] <= VP.height);
            }
            let mut names: Vec<&str> = l.iter().map(|l| l.text.as_str()).collect();
            names.sort_unstable();
            let n = names.len();
            names.dedup();
            assert_eq!(names.len(), n, "{alt} km: a name twice");
        }
    }

    /// The labels shown last time stay while the globe moves a little (the
    /// hysteresis), and the same input gives the same labels.
    #[test]
    fn labels_are_stable() {
        let cam = GlobeCamera::new(48.9, 8.4, 45.0);
        let a = layout(&region(), &cam, VP, CHAR, &[], &BTreeSet::new());
        let b = layout(&region(), &cam, VP, CHAR, &[], &BTreeSet::new());
        assert_eq!(a, b);
        let prev: BTreeSet<u64> = a.iter().map(|l| l.id).collect();
        let moved = GlobeCamera::new(48.9005, 8.4005, 45.0);
        let c = layout(&region(), &moved, VP, CHAR, &[], &prev);
        let kept = c.iter().filter(|l| prev.contains(&l.id)).count();
        assert!(kept * 10 >= a.len() * 9, "{kept} of {} kept", a.len());
    }
}
