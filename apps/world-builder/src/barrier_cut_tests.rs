//! Barriers outside the kerb (spec 4.8.10 W2c (5), R10) end to end: a
//! junction built as the world builder builds it – grouped, outlined,
//! cleaned and solved into a stored place (`JNCT` layout 6) – drawn as both
//! apps draw it, with OSM fences, hedges and walls across and along it;
//! the barriers cut at the kerb line (`ocw_render::barrier_cut`) and
//! probed by the road rules (`occupancy.barrier_on_road`,
//! `.barrier_on_sidewalk`) and sample by sample against the drawn road.

use std::sync::Arc;

use ocw_render::barrier_cut::{blocked_at, cut_lines};
use ocw_render::junction_mesh::{PackageJunctions, shape_tile};
use ocw_render::road_mesh::RoadContext;
use ocw_render::road_rules::{Ctx, Joints, Near, RuleFinding, TileRoads, barriers, shaped_roads};
use ocw_world::TileKey;
use ocw_world::graph::{RoadClass, RoadGraph};
use ocw_world::junction::JunctionSet;
use ocw_world::junction::fixtures::{Road, graph, strips};
use ocw_world::junction::plan::SurfacePlan;
use ocw_world::junction::section::{JunctionIndex, read_junctions, write_junctions};
use ocw_world::obstacles::{LineObstacle, ObstacleKind};
use ocw_world::package::RoadStrip;
use ocw_world::road_dress::MarkingStyle;
use ocw_worldgen::road_places::{SideDress, group, outline, solve};

const SIZE: f64 = 1000.0;
const C: [f64; 2] = [500.0, 500.0];
/// The roads' height; the ground is level with them.
const Y: f32 = 10.0;

/// A T in the middle of tile (0, 0): a secondary road 7 m wide along x
/// (edges 0 and 1, split at the T) and a tertiary side road 6 m wide to +z
/// (edge 2), 2 m sidewalks with 12 cm kerbs on every side.
fn tee() -> RoadGraph {
    let v = [
        [C[0] - 80.0, C[1]],
        C,
        [C[0] + 80.0, C[1]],
        [C[0], C[1] + 80.0],
    ];
    graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, RoadClass::Secondary, 7.0, |_| f64::from(Y)),
            Road::straight(&v, 1, 2, RoadClass::Secondary, 7.0, |_| f64::from(Y)),
            Road::straight(&v, 1, 3, RoadClass::Tertiary, 6.0, |_| f64::from(Y)),
        ],
    )
}

/// The T built (its place stored and read back) and drawn as the road
/// rules see it.
fn drawn(g: &RoadGraph) -> TileRoads {
    let js = JunctionSet::new(g);
    let surfaces = SurfacePlan::of(g, &js).surfaces;
    let p = group(g, &surfaces, |_| 0);
    assert_eq!(p.places.len(), 1, "{:?}", p.places);
    let side = |_: usize| SideDress {
        sidewalk_m: [2.0, 2.0],
        kerb_m: 0.12,
    };
    let o = outline(g, &surfaces, &p.places[0], &side);
    let (rec, _) = solve(g, &js, &surfaces, &p.places[0], &o);
    assert!(rec.solved());
    let mut index = JunctionIndex::of_set(g, &js, 0);
    index.places = vec![rec].into();
    let mut b = Vec::new();
    write_junctions(&index, &mut b);
    let pj = PackageJunctions::of_index(g, SIZE, Arc::new(read_junctions(&b).unwrap()));
    let strips: Vec<RoadStrip> = strips(g)
        .into_iter()
        .map(|(_, mut s)| {
            s.dress.sidewalk_m = [2.0, 2.0];
            s.dress.kerb_m = 0.12;
            s
        })
        .collect();
    let style = MarkingStyle::default();
    let key = TileKey { x: 0, z: 0 };
    let ground = |_: f32, _: f32| Some(Y);
    let ctx = RoadContext {
        colours: None,
        ground: &ground,
        deck: &|_| false,
        style: &style,
        dead_ends: &[],
        clip: None,
        passages: None,
    };
    let t = shape_tile(g, &pj, key, SIZE, &strips, &style);
    assert_eq!(t.places.len(), 1, "the place is drawn");
    shaped_roads(g, &pj, t, &ctx, key)
}

fn line(kind: ObstacleKind, points: &[[f32; 2]]) -> LineObstacle {
    LineObstacle {
        kind,
        flags: 0,
        height_m: kind.default_height_m() as f32,
        points: points.to_vec(),
    }
}

/// The road rules' I23 findings of `lines` on the drawn T.
fn i23(roads: &TileRoads, lines: &[LineObstacle]) -> Vec<RuleFinding> {
    let joints = Joints::new(roads.strips.iter());
    let c = Ctx {
        own: roads,
        near: Near(vec![&roads.index]),
        joints: &joints,
        keep: &|_| true,
        key: TileKey { x: 0, z: 0 },
    };
    let mut f = Vec::new();
    barriers(&c, lines, &|_, _| Some(Y), &mut f);
    f
}

fn count(f: &[RuleFinding], key: &str) -> usize {
    f.iter().filter(|f| f.key == key).count()
}

/// R10 built and drawn: a fence across the side road, a hedge along the
/// main road's north sidewalk past the side road's mouth, a wall straight
/// through the place and a guard rail on the verge beyond the sidewalk.
/// Before the cut the road rules find them on the road and the sidewalks;
/// after it no finding is left, no sample of any piece stands on a drawn
/// carriageway, kerb or sidewalk, the fence's pieces end at the side road's
/// sidewalks' outer edges (within 0.3 m), and the guard rail is untouched.
#[test]
#[ignore = "kerbs and sidewalks off until W2d (spec 4.8.10)"]
fn barriers_are_cut_back_at_the_sidewalks_outer_edge_round_a_place() {
    let g = tee();
    let roads = drawn(&g);
    let fence = line(ObstacleKind::Fence, &[[480.0, 540.0], [520.0, 540.0]]);
    let hedge = line(ObstacleKind::Hedge, &[[440.0, 504.6], [560.0, 504.6]]);
    let wall = line(ObstacleKind::Wall, &[[470.0, 470.0], [530.0, 530.0]]);
    let rail = line(ObstacleKind::GuardRail, &[[440.0, 492.0], [460.0, 492.0]]);
    let lines = vec![fence.clone(), hedge, wall, rail.clone()];
    let before = i23(&roads, &lines);
    assert!(
        count(&before, "occupancy.barrier_on_road") >= 2,
        "{before:?}"
    );
    assert!(
        count(&before, "occupancy.barrier_on_sidewalk") >= 2,
        "{before:?}"
    );

    let near = Near(vec![&roads.index]);
    let ground = |_: f32, _: f32| Some(Y);
    let (cut, st) = cut_lines(&near, &ground, &lines);
    assert_eq!(st.lines, 4, "{st:?}");
    assert_eq!(st.cut, 3, "{st:?}");
    let after = i23(&roads, &cut);
    assert!(after.is_empty(), "{after:?}");

    // Every piece off the drawn road, sample by sample.
    for l in &cut {
        for w in l.points.windows(2) {
            let (a, b) = (w[0], w[1]);
            let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / 0.05).ceil() as usize;
            for k in 0..=n {
                let t = k as f32 / n.max(1) as f32;
                let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                assert_eq!(blocked_at(&near, p, Y), None, "{:?} at {p:?}", l.kind);
            }
        }
    }
    // The fence: two pieces, ending at the sidewalks' outer edges of the
    // side road (half 3 m, kerb, 2 m of sidewalk).
    let fences: Vec<&LineObstacle> = cut
        .iter()
        .filter(|l| l.kind == ObstacleKind::Fence)
        .collect();
    assert_eq!(fences.len(), 2, "{fences:?}");
    for f in &fences {
        let end = *f
            .points
            .iter()
            .min_by(|a, b| (a[0] - 500.0).abs().total_cmp(&(b[0] - 500.0).abs()))
            .unwrap();
        let inward = 0.3 * (500.0 - end[0]).signum();
        assert!(
            blocked_at(&near, [end[0] + inward, end[1]], Y).is_some(),
            "the fence ends within 0.3 m of the sidewalk: {end:?}"
        );
        assert!((4.8..6.0).contains(&(end[0] - 500.0).abs()), "{end:?}");
    }
    // The hedge stands on the sidewalk all along: left out whole.
    assert!(!cut.iter().any(|l| l.kind == ObstacleKind::Hedge));
    // The wall keeps its two ends outside the place.
    let walls: Vec<&LineObstacle> = cut
        .iter()
        .filter(|l| l.kind == ObstacleKind::Wall)
        .collect();
    assert_eq!(walls.len(), 2, "{walls:?}");
    // The guard rail beyond the sidewalk stays as mapped.
    assert!(cut.contains(&rail), "{cut:?}");
}
