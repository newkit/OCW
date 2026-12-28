//! Places and road strips cut from the streamed Liechtenstein (tests): the
//! texture of the carriageway as a tile draws it (spec 4.6 step 6 *Texture
//! in bends*).

use bevy::prelude::*;
use ocw_world::graph::{RoadClass, RoadGraph};
use ocw_world::junction::fixtures::{Road, graph};
use ocw_world::junction::place::{
    PLACE_SOLVED, PieceTag, PlaceMember, PlaceRing, PlaceSurface, StoredPlace,
};
use ocw_world::package::RoadStrip;
use ocw_world::road_dress::MarkingStyle;
use ocw_world::{RoadDress, RoadSurface};

use crate::package::MeshArrays;
use crate::place_mesh::{PlaceDraw, class_look, place_mesh};
use crate::road_mesh::{Kind, RoadContext, decode_b, road_meshes_rows, stretch};

const DATA: &str = include_str!("streamed_roads.txt");

fn class(s: &str) -> RoadClass {
    match s {
        "Primary" => RoadClass::Primary,
        "Secondary" => RoadClass::Secondary,
        "Residential" => RoadClass::Residential,
        "Service" => RoadClass::Service,
        "Track" => RoadClass::Track,
        "Path" => RoadClass::Path,
        _ => panic!("class {s}"),
    }
}

fn numbers(words: &[&str]) -> Vec<f64> {
    words.iter().map(|x| x.parse().unwrap()).collect()
}

/// The lines (split into words) of the record `kind name`, and its head.
fn record(kind: &str, name: &str) -> Vec<Vec<&'static str>> {
    let lines = DATA.lines().filter(|l| !l.starts_with('#'));
    let mut out: Vec<Vec<&str>> = Vec::new();
    let mut on = false;
    for w in lines.map(|l| l.split(' ').collect::<Vec<_>>()) {
        if w[0] == "place" || w[0] == "strip" {
            on = w[0] == kind && w[1] == name;
        }
        if on {
            out.push(w);
        }
    }
    assert!(!out.is_empty(), "{kind} {name}");
    out
}

/// A place with the graph of its members' edges.
fn place(name: &str) -> (RoadGraph, StoredPlace) {
    let (mut vertices, mut roads, mut profiles) = (Vec::new(), Vec::new(), Vec::new());
    let mut p = StoredPlace {
        flags: PLACE_SOLVED,
        ..Default::default()
    };
    let off = |w: &[&str]| -> Vec<[f32; 2]> {
        let n = numbers(w);
        n.as_chunks::<2>()
            .0
            .iter()
            .map(|q| q.map(|x| x as f32))
            .collect()
    };
    let ring = |w: &[&str]| {
        let pts = off(w);
        let tags = vec![PieceTag::Fillet; pts.len()];
        PlaceRing { pts, tags }
    };
    for w in record("place", name) {
        match w[0] {
            "edge" => {
                let points = numbers(&w[3..]).as_chunks::<2>().0.to_vec();
                let from = vertices.len() as u32;
                vertices.extend([points[0], points[points.len() - 1]]);
                roads.push(Road {
                    from,
                    to: from + 1,
                    points,
                    class: class(w[1]),
                    width_m: w[2].parse().unwrap(),
                    height: Box::new(|_| 0.0),
                });
            }
            "profile" => profiles.push(numbers(&w[1..])),
            "member" => p.members.push(PlaceMember {
                edge: w[1].parse().unwrap(),
                s0: w[2].parse().unwrap(),
                s1: w[3].parse().unwrap(),
                inner: false,
                open: [w[4] == "1", w[5] == "1"],
            }),
            "outer" => p.outer.push(ring(&w[1..])),
            "hole" => p.holes.push(ring(&w[1..])),
            "inner" => p.inner = off(&w[1..]),
            "heights" => p.heights = numbers(&w[1..]).iter().map(|&x| x as f32).collect(),
            _ => {}
        }
    }
    let mut g = graph(&vertices, roads);
    for (e, y) in g.edges.iter_mut().zip(profiles) {
        e.profile = y;
    }
    (g, p)
}

fn with_ctx<T>(f: impl FnOnce(&RoadContext<'_>) -> T) -> T {
    f(&RoadContext {
        colours: None,
        ground: &|_, _| None,
        deck: &|_| false,
        style: &MarkingStyle::default(),
        dead_ends: &[],
        clip: None,
        passages: None,
    })
}

/// The carriageway of `m`: its area, the area stretched more than twice and
/// more than five times (m²).
fn stretched_area(m: &MeshArrays) -> [f32; 3] {
    let mut a = [0.0; 3];
    for t in m.indices.as_chunks::<3>().0 {
        if decode_b(m.uvs_b[t[0] as usize][0]).1 != Kind::Surface as u8 {
            continue;
        }
        let p = t.map(|i| Vec3::from(m.positions[i as usize]));
        let area = (p[1] - p[0]).cross(p[2] - p[0]).length() / 2.0;
        let s = stretch(m, t).unwrap_or(1.0);
        for (a, over) in a.iter_mut().zip([0.0, 2.01, 5.0]) {
            if s > over {
                *a += area;
            }
        }
    }
    a
}

/// Places of the streamed world: `seam` and `seam-short`, whose roads are
/// cut at an 8 km line of the world inside the place – the texture stood
/// still behind the cut –, `bends` round the inside of a crossing's islands
/// and `steep`, two forest tracks at different heights.
#[test]
fn no_streamed_place_stretches_its_texture() {
    for (name, least) in [
        ("seam", 80.0),
        ("seam-short", 90.0),
        ("bends", 300.0),
        ("steep", 300.0),
    ] {
        let (g, rec) = place(name);
        let looks: Vec<_> = (rec.members.iter())
            .map(|m| class_look(&g, m.edge as usize))
            .collect();
        let d = PlaceDraw {
            index: 0,
            surface: PlaceSurface::of(&rec).expect("a surface").into(),
            rec: &rec,
            looks,
        };
        let mut m = MeshArrays::default();
        with_ctx(|ctx| place_mesh(&mut m, &g, &d, ctx));
        let [all, twice, five] = stretched_area(&m);
        println!("{name}: {all:.0} m², over 2 times {twice:.2}, over 5 times {five:.2}");
        assert!(all > least, "{name}: {all} m² drawn");
        assert!(twice < 0.01, "{name}: {twice} m² of streaks");
    }
}

/// Road strips of the streamed world: `turn`, a sharp turn of a main road
/// with its round corner, and `skew`, a steep path whose rows lie askew to
/// it.
#[test]
fn no_streamed_strip_stretches_its_texture() {
    for name in ["turn", "skew"] {
        let r = record("strip", name);
        let class = class(r[0][2]);
        let width_m = r[0][4].parse().unwrap();
        let v: Vec<Vec<f32>> = r[1..]
            .iter()
            .map(|w| numbers(&w[1..]).iter().map(|&x| x as f32).collect())
            .collect();
        let at = |q: &[f32]| [q[0], q[1], q[2]];
        let points: Vec<[f32; 3]> = v.iter().map(|q| at(q)).collect();
        let rows: Vec<_> = v.iter().map(|q| [at(&q[3..]), at(&q[6..])]).collect();
        let s = RoadStrip {
            class,
            width_m,
            points,
            surface: match r[0][3] {
                "Asphalt" => RoadSurface::Asphalt,
                "Dirt" => RoadSurface::Dirt,
                _ => RoadSurface::Gravel,
            },
            dress: RoadDress::of_class(class, width_m),
            lit: ocw_world::RoadLit::Unknown,
            condition: Default::default(),
        };
        let m =
            with_ctx(|ctx| road_meshes_rows(std::slice::from_ref(&s), &[Some(&rows)], ctx)).roads;
        let [all, twice, five] = stretched_area(&m);
        println!("{name}: {all:.0} m², over 2 times {twice:.2}, over 5 times {five:.2}");
        assert!(all > 10.0, "{name}: {all} m² drawn");
        assert!(twice < 0.01, "{name}: {twice} m² of streaks");
        // The strip's own rows keep the road's edges and length: the lines
        // and the next strip go on from them.
        let half = 0.5 * width_m;
        let mut along = 0.0;
        for (i, p) in s.points.iter().enumerate() {
            if i > 0 {
                along += Vec3::from(*p).distance(s.points[i - 1].into());
            }
            for (k, u) in [-half, half].into_iter().enumerate() {
                assert_eq!(m.uvs[2 * i + k][0], u, "{name} row {i}");
            }
            let last = i == 0 || i + 1 == s.points.len();
            assert!(!last || (m.uvs[2 * i][1] - along).abs() < 1e-2, "{name}");
        }
        // Painted lines keep their place across the road where the texture
        // is laid anew – also where it stays stretched for that (`skew`) –;
        // along the road they may begin elsewhere.
        let mut painted = s.clone();
        painted.surface = RoadSurface::Asphalt;
        painted.dress.edge_lines = true;
        let m = with_ctx(|ctx| road_meshes_rows(&[painted], &[Some(&rows)], ctx)).roads;
        let (mut anew, mut shift) = (0, 0.0f32);
        for &i in &m.indices {
            let i = i as usize;
            let at = |k: &usize| m.positions[*k] == m.positions[i];
            let surface = decode_b(m.uvs_b[i][0]).1 == Kind::Surface as u8;
            let Some(k) = (0..2 * s.points.len()).find(at).filter(|_| surface) else {
                continue;
            };
            assert_eq!(m.uvs[i][0], m.uvs[k][0], "{name}: a line moved across");
            anew += usize::from(i != k);
            shift = shift.max((m.uvs[i][1] - m.uvs[k][1]).abs());
        }
        println!("{name} painted: {anew} corners laid anew, up to {shift:.2} m along");
        assert!(anew > 0, "{name}: nothing laid anew");
    }
}
