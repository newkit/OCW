//! Places and junction surfaces on roads cut at an 8 km line lie, in the
//! joined blocks, where they lay on the whole road (spec 4.8.10 R3, v-next;
//! `grid::refit`).

use super::*;
use crate::grid::assemble::{assemble, grow_part, read_part_block};
use crate::grid::part::GraphPart;
use crate::junction::frame_at;
use crate::junction::place::{PieceTag, PlaceMember, PlaceMouth, PlaceRing, StoredPlace};
use crate::junction::section::{StoredArm, StoredPatch, StoredPoint};

fn at(e: &Edge, s: f64) -> ([f64; 2], [f64; 2]) {
    let cum = crate::junction::cumulative_lengths(&e.points);
    frame_at(&e.points, &cum, s)
}

/// A place on road `ei` from `s0` to `s1`, open at both ends: a band of 3 m
/// either side.
fn band(g: &RoadGraph, ei: u32, s0: f64, s1: f64) -> StoredPlace {
    let e = &g.edges[ei as usize];
    let centre = at(e, 0.5 * (s0 + s1)).0;
    let row = |s: f64, out: f64| {
        let (p, f) = at(e, s);
        let q = |k: f64| {
            [
                (p[0] - k * 3.0 * f[1] - centre[0]) as f32,
                (p[1] + k * 3.0 * f[0] - centre[1]) as f32,
            ]
        };
        PlaceMouth {
            edges: vec![ei],
            row: [q(-out), q(out)],
            out: [(out * f[0]) as f32, (out * f[1]) as f32],
        }
    };
    let mouths = vec![row(s0, -1.0), row(s1, 1.0)];
    let pts = vec![
        mouths[0].row[0],
        mouths[0].row[1],
        mouths[1].row[0],
        mouths[1].row[1],
    ];
    StoredPlace {
        centre,
        arms: 2,
        members: vec![PlaceMember {
            edge: ei,
            s0: s0 as f32,
            s1: s1 as f32,
            inner: false,
            open: [true, true],
        }],
        mouths,
        outer: vec![PlaceRing {
            tags: vec![PieceTag::Fillet; pts.len()],
            pts,
        }],
        ..Default::default()
    }
}

/// The runs, on road 2 (cut at x = 0, about 500 m from its start) and road
/// 4 (cut there too): on the first piece, across the line, far down the
/// last piece.
const RUNS: [(u32, f64, f64); 5] = [
    (1, 100.0, 110.0),
    (1, 495.0, 508.0),
    (1, 1500.0, 1512.0),
    (3, 200.0, 212.0),
    (3, 3900.0, 3911.0),
];

fn with_places() -> WorldPackage {
    let mut p = package();
    let g = p.graph.clone().unwrap();
    let mut j = (**p.junctions.as_ref().unwrap()).clone();
    let mut ix = (**j.index.as_ref().unwrap()).clone();
    ix.places = RUNS
        .iter()
        .map(|r| band(&g, r.0, r.1, r.2))
        .collect::<Vec<_>>()
        .into();
    // A surface at vertex 5, the end of road 4 (its last piece).
    let patch = StoredPatch {
        arms: vec![StoredArm {
            edge: 3,
            at_from: false,
            mouth_m: 9.0,
            along: 0.0,
        }],
        outline: [[-3.0, -3.0], [3.0, -3.0], [3.0, 3.0]]
            .map(|d| StoredPoint { d, mouth: None })
            .to_vec(),
        members: Vec::new(),
        inner: Vec::new(),
        run_on: Vec::new(),
        by_plan: true,
        holes: Vec::new(),
        painted: Vec::new(),
    };
    ix.rules = vec![(1, StoredRule::Mitre), (5, StoredRule::Patch(patch))].into();
    j.index = Some(Arc::new(ix));
    p.junctions = Some(Arc::new(j));
    WorldPackage::from_bytes(&p.to_bytes()).unwrap()
}

/// Every place of `ix` lies on the roads of `g` where its outline is: the
/// open run ends on the mouth rows' middles (`whole`: every mouth has one,
/// no road's other piece is missing). Returns the places' centres.
fn check(g: &RoadGraph, ix: &JunctionIndex, whole: bool) -> Vec<[f64; 2]> {
    for p in ix.places.iter() {
        let mut open = Vec::new();
        for m in &p.members {
            let e = &g.edges[m.edge as usize];
            let len = e.length_m();
            assert!(m.s0 < m.s1, "{m:?}");
            assert!(
                f64::from(m.s1) <= len + 0.01,
                "a run past the end of its piece ({len} m): {m:?}"
            );
            for (k, s) in [m.s0, m.s1].into_iter().enumerate() {
                if m.open[k] {
                    open.push((m.edge, at(e, f64::from(s)).0));
                }
            }
        }
        let mids: Vec<[f64; 2]> = p
            .mouths
            .iter()
            .map(|mo| {
                let (a, b) = (p.at(mo.row[0]), p.at(mo.row[1]));
                [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]
            })
            .collect();
        for (e, q) in &open {
            assert!(
                p.mouths
                    .iter()
                    .zip(&mids)
                    .any(|(mo, c)| mo.edges.contains(e) && (q[0] - c[0]).hypot(q[1] - c[1]) < 0.02),
                "a run ends off its mouth: {q:?}, {mids:?}"
            );
        }
        assert!(!open.is_empty());
        if whole {
            assert_eq!(open.len(), p.mouths.len(), "{:?}", p.members);
        }
    }
    ix.places.iter().map(|p| p.centre).collect()
}

#[test]
fn places_on_a_cut_road_lie_where_the_whole_road_had_them() {
    let pkg = with_places();
    check(
        pkg.graph.as_deref().unwrap(),
        pkg.junctions.as_ref().unwrap().index.as_deref().unwrap(),
        true,
    );
    let (zone, files) = grid_files(&pkg).unwrap();
    let files: BTreeMap<String, Vec<u8>> = files.into_iter().collect();
    let blocks: Vec<Vec<u8>> = zone.blocks.iter().map(|b| files[&b.path].clone()).collect();
    // The whole zone (the server).
    let a = assemble(&zone, &blocks).unwrap();
    let g = a.package.base().graph.clone().unwrap();
    let j = a.package.base().junctions.clone().unwrap();
    let ix = j.index.as_deref().unwrap();
    assert_eq!(check(&g, ix, true).len(), RUNS.len(), "no place is lost");
    // The place across the line lies on both pieces, closed at the line.
    let over = ix
        .places
        .iter()
        .find(|p| p.centre[0].abs() < 5.0 && p.centre[1] < -400.0)
        .unwrap();
    assert_eq!(over.members.len(), 2);
    assert_ne!(over.members[0].edge, over.members[1].edge);
    assert_eq!(over.members[0].open, [true, false]);
    assert_eq!(over.members[1].open, [false, true]);
    // The surface at the road's end names the piece that ends there.
    let rule = ix
        .rules
        .iter()
        .find(|r| matches!(r.1, StoredRule::Patch(_)))
        .unwrap();
    let (v, StoredRule::Patch(p)) = &*rule else {
        unreachable!()
    };
    assert_eq!(g.edges[p.arms[0].edge as usize].to.0, *v);
    // Only the records on cut roads are held decoded.
    assert!(ix.places.is_packed() && ix.rules.is_packed());
}

/// The rider's blocks: whichever is loaded first, alone or with others, a
/// place it brings lies on its road (with the pieces before it not loaded
/// its metres come from its mouth rows).
#[test]
fn places_on_a_cut_road_fit_whichever_block_comes_first() {
    let pkg = with_places();
    let (zone, files) = grid_files(&pkg).unwrap();
    let files: BTreeMap<String, Vec<u8>> = files.into_iter().collect();
    let read = |i: usize| read_part_block(&zone, &files[&zone.blocks[i].path]).unwrap();
    let n = zone.blocks.len();
    let mut alone = 0;
    for first in 0..n {
        let mut part = GraphPart::new();
        let mut base = None;
        for k in 0..n {
            let (b, _) =
                grow_part(&zone, &mut part, base.take(), vec![read((first + k) % n)]).unwrap();
            let got = b
                .base()
                .junctions
                .as_ref()
                .and_then(|j| j.index.clone())
                .map_or(0, |ix| {
                    check(b.base().graph.as_deref().unwrap(), &ix, k + 1 == n).len()
                });
            if k == 0 {
                alone += got;
            }
            if k + 1 == n {
                assert_eq!(got, RUNS.len());
            }
            base = Some(b);
        }
    }
    assert!(alone >= 4, "{alone} places in the blocks alone");
}
