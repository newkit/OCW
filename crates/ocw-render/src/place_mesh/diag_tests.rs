//! Diagnosis of the drawn places (W2c cliff fix, Liechtenstein place 2528):
//! a dump of one place as drawn – its record, its drawn surface, the strips
//! round it, the road meshes, the terrain and the lamps – and a count of
//! three defects over a whole package (holes at a mouth, steep terrain
//! faces cut at a gore, lamps on a drawn carriageway). Ignored tests, run
//! on a build machine:
//!
//! `OCW_PLACES_PKG=pkg OCW_DIAG_AT=x,z OCW_DIAG_OUT=out.json cargo test -p
//! ocw-render --release --lib place_diag_dump -- --ignored --nocapture`
//! (`OCW_DIAG_R`: the box's half size, default 30 m), and
//! `OCW_PLACES_PKG=pkg cargo test -p ocw-render --release --lib
//! place_diag_count -- --ignored --nocapture` (`OCW_DIAG_LIST=n`: list n
//! of each defect). `scripts/diag-place-plot.py` draws the dump.

use std::collections::HashMap;
use std::sync::Arc;

use ocw_world::junction::place::PieceTag;
use ocw_world::junction::placed::station;
use ocw_world::junction::{cumulative_lengths, frame_at};

type P2 = [f64; 2];
use ocw_world::{TileKey, WorldPackage};
use serde_json::{Value, json};

use crate::junction_mesh::{PackageJunctions, shape_tile};
use crate::package::{MeshArrays, TileGround, drawn_terrain, tile_road_meshes};
use crate::road_mesh::{Kind, decode_b};

fn load() -> Option<(Arc<WorldPackage>, PackageJunctions)> {
    let path = std::env::var("OCW_PLACES_PKG").ok()?;
    let pkg = Arc::new(WorldPackage::from_bytes(&std::fs::read(path).ok()?).ok()?);
    let pj = PackageJunctions::new(&pkg)?;
    Some((pkg, pj))
}

/// A tile as drawn: its road meshes, its drawn terrain, and its road
/// surface triangles in 2 m buckets.
struct Drawn {
    roads: MeshArrays,
    terrain: MeshArrays,
    /// The surface triangles (kind `Surface`), by bucket.
    buckets: HashMap<(i64, i64), Vec<u32>>,
    surf: Vec<[[f32; 3]; 3]>,
}

/// (place, edge, other, metres, reaches the mouth, worst dh, at).
type Overlap = (usize, u32, u32, f64, bool, f64, [f64; 2]);

const BUCKET: f64 = 2.0;

fn bkey(x: f64, z: f64) -> (i64, i64) {
    ((x / BUCKET).floor() as i64, (z / BUCKET).floor() as i64)
}

fn draw_tile(pkg: &WorldPackage, pj: &PackageJunctions, key: TileKey) -> Option<Drawn> {
    let tile = pkg.tiles.get(&key)?;
    let roads = tile_road_meshes(pkg, tile, &[], None, Some(pj)).roads;
    let terrain = drawn_terrain(pkg, key, tile, None, Some(pj));
    let mut surf = Vec::new();
    let mut buckets: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
    for t in roads.indices.chunks(3) {
        let kind = decode_b(roads.uvs_b[t[0] as usize][0]).1;
        if kind != Kind::Surface as u8 {
            continue;
        }
        let tri = [0, 1, 2].map(|k| roads.positions[t[k] as usize]);
        let i = surf.len() as u32;
        surf.push(tri);
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in tri {
            lo = [lo[0].min(f64::from(p[0])), lo[1].min(f64::from(p[2]))];
            hi = [hi[0].max(f64::from(p[0])), hi[1].max(f64::from(p[2]))];
        }
        let (a, b) = (bkey(lo[0], lo[1]), bkey(hi[0], hi[1]));
        if (b.0 - a.0) * (b.1 - a.1) > 400 {
            continue;
        }
        for x in a.0..=b.0 {
            for z in a.1..=b.1 {
                buckets.entry((x, z)).or_default().push(i);
            }
        }
    }
    Some(Drawn {
        roads,
        terrain,
        buckets,
        surf,
    })
}

/// The height of triangle `t` at `p` (x, z), if it holds it.
fn tri_height(t: &[[f32; 3]; 3], p: [f64; 2]) -> Option<f64> {
    let a = [f64::from(t[0][0]), f64::from(t[0][2])];
    let b = [f64::from(t[1][0]), f64::from(t[1][2])];
    let c = [f64::from(t[2][0]), f64::from(t[2][2])];
    let d = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
    if d.abs() < 1e-12 {
        return None;
    }
    let l0 = ((b[1] - c[1]) * (p[0] - c[0]) + (c[0] - b[0]) * (p[1] - c[1])) / d;
    let l1 = ((c[1] - a[1]) * (p[0] - c[0]) + (a[0] - c[0]) * (p[1] - c[1])) / d;
    let l2 = 1.0 - l0 - l1;
    let e = -1e-6;
    (l0 >= e && l1 >= e && l2 >= e)
        .then(|| l0 * f64::from(t[0][1]) + l1 * f64::from(t[1][1]) + l2 * f64::from(t[2][1]))
}

/// The tiles drawn so far.
struct Tiles<'a> {
    pkg: &'a WorldPackage,
    pj: &'a PackageJunctions,
    size: f64,
    cache: HashMap<TileKey, Option<Drawn>>,
    /// Keep only the surface triangles (the counts over a whole package).
    lean: bool,
    /// With `lean`: keep the drawn terrain too.
    keep_terrain: bool,
}

impl<'a> Tiles<'a> {
    fn get(&mut self, key: TileKey) -> Option<&Drawn> {
        if !self.cache.contains_key(&key) {
            let mut d = draw_tile(self.pkg, self.pj, key);
            if self.lean
                && let Some(d) = d.as_mut()
            {
                d.roads = MeshArrays::default();
                if !self.keep_terrain {
                    d.terrain = MeshArrays::default();
                }
            }
            self.cache.insert(key, d);
        }
        self.cache.get(&key).and_then(Option::as_ref)
    }

    /// The drawn road surfaces' heights at `p` (every tile round it).
    fn surfaces(&mut self, p: [f64; 2]) -> Vec<f64> {
        let k = TileKey::containing(p, self.size);
        let mut out = Vec::new();
        for dz in -1..=1 {
            for dx in -1..=1 {
                let key = TileKey {
                    x: k.x + dx,
                    z: k.z + dz,
                };
                let Some(d) = self.get(key) else {
                    continue;
                };
                if let Some(list) = d.buckets.get(&bkey(p[0], p[1])) {
                    for &i in list {
                        if let Some(h) = tri_height(&d.surf[i as usize], p) {
                            out.push(h);
                        }
                    }
                }
            }
        }
        out
    }

    /// The drawn terrain's height at `p`, and the package's.
    fn ground(&mut self, p: [f64; 2]) -> (Option<f64>, Option<f64>) {
        let key = TileKey::containing(p, self.size);
        let orig = self.pkg.surface_height(p[0], p[1]);
        let pkg = self.pkg;
        let drawn = self
            .get(key)
            .and_then(|d| TileGround::new(pkg, key, Some(&d.terrain)).height(p[0], p[1]));
        (drawn, orig)
    }
}

fn p3(v: [f32; 3]) -> Value {
    json!([v[0], v[1], v[2]])
}

/// One place's neighbourhood as drawn, as JSON.
#[test]
#[ignore = "needs a world package with places"]
fn place_diag_dump() {
    let Some((pkg, pj)) = load() else {
        return;
    };
    let g = pkg.graph.clone().unwrap();
    let at: Vec<f64> = std::env::var("OCW_DIAG_AT")
        .unwrap_or_default()
        .split(',')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    let c = [at[0], at[1]];
    let r: f64 = std::env::var("OCW_DIAG_R")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(30.0);
    let (lo, hi) = ([c[0] - r, c[1] - r], [c[0] + r, c[1] + r]);
    let in_box = |x: f64, z: f64| {
        x >= lo[0] - 5.0 && x <= hi[0] + 5.0 && z >= lo[1] - 5.0 && z <= hi[1] + 5.0
    };
    let size = f64::from(pkg.tile_size_m);
    let recs = pj.set.stored_places();
    let mut places = Vec::new();
    for (i, p) in recs.iter().enumerate() {
        let pts = p.points();
        if !pts.iter().any(|q| in_box(q[0], q[1])) {
            continue;
        }
        let ring = |rg: &ocw_world::junction::place::PlaceRing| {
            json!({
                "pts": rg.pts.iter().map(|q| { let a = p.at(*q); json!([a[0], a[1]]) }).collect::<Vec<_>>(),
                "tags": rg.tags.iter().map(|t| match t {
                    PieceTag::Mouth(n) => format!("M{n}"),
                    PieceTag::Side(n) => format!("S{n}"),
                    PieceTag::Fillet => "F".into(),
                    PieceTag::Island => "I".into(),
                    PieceTag::Painted => "P".into(),
                }).collect::<Vec<_>>(),
            })
        };
        let shown = pj.set.place_shown(&g, i);
        places.push(json!({
            "index": i,
            "centre": p.centre,
            "solved": p.solved(),
            "drawn": pj.set.place_drawn(&g, i),
            "arms": p.arms,
            "surfaces": p.surfaces,
            "members": p.members.iter().map(|m| json!({
                "edge": m.edge, "s0": m.s0, "s1": m.s1, "open": m.open, "inner": m.inner,
            })).collect::<Vec<_>>(),
            "mouths": p.mouths.iter().map(|m| {
                let (a, b) = (p.at(m.row[0]), p.at(m.row[1]));
                json!({"edges": m.edges, "row": [[a[0], a[1]], [b[0], b[1]]], "out": m.out})
            }).collect::<Vec<_>>(),
            "sides": p.sides.iter().map(|s| json!({"edge": s.edge, "left": s.left, "sidewalk": s.sidewalk_m, "kerb": s.kerb_m})).collect::<Vec<_>>(),
            "outer": p.outer.iter().map(ring).collect::<Vec<_>>(),
            "holes": p.holes.iter().map(ring).collect::<Vec<_>>(),
            "inner": p.inner.iter().map(|q| { let a = p.at(*q); json!([a[0], a[1]]) }).collect::<Vec<_>>(),
            "heights": p.heights,
            "shown": shown.as_ref().map(|s| json!({
                "v": s.vertices.iter().map(|v| json!([v[0], v[1], v[2]])).collect::<Vec<_>>(),
                "t": s.triangles,
            })),
        }));
    }
    // The edges in the box, with their place runs and heights.
    let mut edges = Vec::new();
    let mut verts = std::collections::BTreeSet::new();
    for (ei, e) in g.edges.iter().enumerate() {
        if !e.points.iter().any(|q| in_box(q[0], q[1])) {
            continue;
        }
        let cum = cumulative_lengths(&e.points);
        verts.insert(e.from.0);
        verts.insert(e.to.0);
        edges.push(json!({
            "edge": ei,
            "from": e.from.0, "to": e.to.0,
            "class": format!("{:?}", e.class),
            "width": e.width_m,
            "osm_way": e.osm_way,
            "points": e.points,
            "cum": cum,
            "heights": cum.iter().map(|s| e.height_at(*s)).collect::<Vec<_>>(),
            "length": e.length_m(),
            "runs": pj.set.place_runs(&g, ei).iter().map(|r| json!({
                "place": r.place, "member": r.member, "s0": r.s0, "s1": r.s1, "open": r.open,
            })).collect::<Vec<_>>(),
            "end_in_place": [pj.set.end_in_place(&g, ei, 0), pj.set.end_in_place(&g, ei, 1)],
        }));
    }
    let vertices: Vec<Value> = verts
        .iter()
        .map(|&v| {
            let patch = pj.set.patch(&g, v as usize);
            json!({
                "v": v,
                "at": g.vertices[v as usize],
                "patch": patch.map(|p| json!({
                    "vertex": p.vertex,
                    "place": pj.set.patch_place(&g, p.vertex),
                    "v": p.vertices.iter().map(|q| json!([q[0], q[1], q[2]])).collect::<Vec<_>>(),
                    "t": p.triangles,
                })),
            })
        })
        .collect();
    // The tiles over the box.
    let (k0, k1) = (TileKey::containing(lo, size), TileKey::containing(hi, size));
    let style = crate::road_style::style_for(pkg.time_zone.as_deref());
    let mut strips = Vec::new();
    let mut road_tris = Vec::new();
    let mut terrain = Vec::new();
    let mut lamps = Vec::new();
    let spaces = ocw_world::lamps::PackageSpaces::new(&pkg);
    let mut tiles = Tiles {
        pkg: &pkg,
        pj: &pj,
        size,
        cache: HashMap::new(),
        lean: false,
        keep_terrain: true,
    };
    for kz in k0.z..=k1.z {
        for kx in k0.x..=k1.x {
            let key = TileKey { x: kx, z: kz };
            let Some(tile) = pkg.tiles.get(&key) else {
                continue;
            };
            // The strips as shaped (pieces, rows).
            let shaped = shape_tile(&g, &pj, key, size, &tile.roads, style);
            for (si, s) in shaped.strips.iter().enumerate() {
                if !s
                    .points
                    .iter()
                    .any(|q| in_box(f64::from(q[0]), f64::from(q[2])))
                {
                    continue;
                }
                let owner = match shaped.owners.get(si) {
                    Some(crate::junction_mesh::Owner::Edge(e)) => json!({"edge": e}),
                    Some(crate::junction_mesh::Owner::Patch(v)) => json!({"patch": v}),
                    Some(crate::junction_mesh::Owner::Strip(i)) => json!({"strip": i}),
                    None => Value::Null,
                };
                strips.push(json!({
                    "tile": [kx, kz],
                    "owner": owner,
                    "width": s.width_m,
                    "class": format!("{:?}", s.class),
                    "points": s.points.iter().map(|q| p3(*q)).collect::<Vec<_>>(),
                    "rows": shaped.rows[si].as_ref().map(|rs| rs.iter().map(|r| json!([p3(r[0]), p3(r[1])])).collect::<Vec<_>>()),
                }));
            }
            // The tile's raw strips (as the package has them; the lamps'
            // rows run along them).
            let Some(d) = tiles.get(key) else {
                continue;
            };
            for t in d.roads.indices.chunks(3) {
                let tri = [0, 1, 2].map(|k| d.roads.positions[t[k] as usize]);
                if !tri.iter().any(|q| in_box(f64::from(q[0]), f64::from(q[2]))) {
                    continue;
                }
                let kind = decode_b(d.roads.uvs_b[t[0] as usize][0]).1;
                road_tris.push(json!([p3(tri[0]), p3(tri[1]), p3(tri[2]), kind]));
            }
            let n = pkg.samples as usize;
            for (idx, q) in d.terrain.positions.iter().enumerate() {
                let (x, z) = (f64::from(q[0]), f64::from(q[2]));
                if !in_box(x, z) {
                    continue;
                }
                let orig = tile.heights[idx];
                terrain.push(json!([x, z, orig, q[1], idx % n, idx / n, kx, kz]));
            }
            let space = spaces.space(key);
            let osm: Vec<[f32; 2]> = ocw_world::lamps::ring(key)
                .flat_map(|k| ocw_world::lamps::osm_nodes(&pkg, k).map(|p| p.pos))
                .collect();
            for (l, src) in ocw_world::lamps::tile_lamps(&pkg, key, &space)
                .iter()
                .map(|l| (l, "lamp"))
            {
                let p = [f64::from(l.foot[0]), f64::from(l.foot[2])];
                if !in_box(p[0], p[1]) {
                    continue;
                }
                let mapped = osm
                    .iter()
                    .any(|o| (f64::from(o[0]) - p[0]).hypot(f64::from(o[1]) - p[1]) < 0.5);
                let near = space.nearest_road(p, 15.0);
                lamps.push(json!({
                    "src": src,
                    "mapped_here": mapped,
                    "foot": p3(l.foot),
                    "toward": l.toward,
                    "road_at": format!("{:?}", space.road_at(p, f64::from(l.foot[1]), ocw_world::lamps::FOOT_CLEAR_M, l.level)),
                    "blocked": format!("{:?}", space.blocked(l.foot.map(f64::from), l.level)),
                    "nearest": near.map(|n| json!({"closest": n.closest, "centre_m": n.centre_m, "half": n.half, "y": n.y, "class": format!("{:?}", n.class)})),
                }));
            }
            // The mapped lamp nodes round the box.
            for o in ocw_world::lamps::osm_nodes(&pkg, key) {
                let p = [f64::from(o.pos[0]), f64::from(o.pos[1])];
                if !in_box(p[0], p[1]) {
                    continue;
                }
                let placed = ocw_world::lamps::osm_lamp(o, &space);
                lamps.push(json!({
                    "src": "osm_node",
                    "pos": o.pos,
                    "placed": placed.map(|(l, moved)| json!({"foot": p3(l.foot), "moved": moved})),
                }));
            }
        }
    }
    // Each lamp: the drawn surfaces and places at its foot.
    for l in &mut lamps {
        let Some(f) = l.get("foot").and_then(|f| f.as_array()).cloned() else {
            continue;
        };
        let p = [f[0].as_f64().unwrap(), f[2].as_f64().unwrap()];
        let surf = tiles.surfaces(p);
        let (gd, go) = tiles.ground(p);
        let mut on_places = Vec::new();
        for (i, _) in recs.iter().enumerate() {
            if let Some(s) = pj.set.place_shown(&g, i)
                && let Some(h) = s.height_at(p)
            {
                on_places.push(json!([i, h]));
            }
        }
        // Its distance from the bands of the edges in the box.
        let mut bands = Vec::new();
        for e in &edges {
            let ei = e["edge"].as_u64().unwrap() as usize;
            let ed = &g.edges[ei];
            let cum = cumulative_lengths(&ed.points);
            let (s, d) = station(ed, &cum, p);
            if d.abs() < 15.0 {
                bands.push(json!({"edge": ei, "s": s, "d": d, "half": ed.width_m / 2.0, "h": ed.height_at(s)}));
            }
        }
        l["drawn_surfaces"] = json!(surf);
        l["ground"] = json!([gd, go]);
        l["places"] = json!(on_places);
        l["bands"] = json!(bands);
    }
    // The bridges over the box (their decks as built, spec 4.8.6).
    let bridges: Vec<Value> = pkg
        .bridges
        .iter()
        .flat_map(|t| t.values().flatten())
        .filter(|b| {
            b.points
                .iter()
                .any(|q| in_box(f64::from(q[0]), f64::from(q[2])))
        })
        .map(|b| {
            json!({
                "edge": b.edge.0,
                "osm_way": b.osm_way,
                "width": b.width_m,
                "railing": format!("{:?}", b.railing),
                "points": b.points.iter().map(|q| p3(*q)).collect::<Vec<_>>(),
            })
        })
        .collect();
    let out = json!({
        "at": c, "r": r,
        "bridges": bridges,
        "spacing": pkg.spacing_m(),
        "places": places,
        "edges": edges,
        "vertices": vertices,
        "strips": strips,
        "road_tris": road_tris,
        "terrain": terrain,
        "lamps": lamps,
    });
    let path = std::env::var("OCW_DIAG_OUT").unwrap_or_else(|_| "place-diag.json".into());
    std::fs::write(&path, serde_json::to_vec(&out).unwrap()).unwrap();
    eprintln!(
        "dump: {} places, {} edges, {} strips, {} road triangles, {} terrain points, {} lamps -> {path}",
        places.len(),
        edges.len(),
        strips.len(),
        road_tris.len(),
        terrain.len(),
        lamps.len()
    );
}

/// The three defects of place 2528 over a whole package:
///
/// 1. holes at a mouth: points just inside a mouth row (5 and 15 cm, every
///    10 cm, 20 cm off its ends) that no drawn road surface holds, and the
///    mouths whose outline leaves the straight row the strips end on (a
///    mouth of two members joined from rows not in one line);
/// 2. overlapping carriageways at other heights next to a place: per
///    member with an open end, the metres out of the place (up to 40 m)
///    where its carriageway overlaps another member's while their roads
///    differ by more than 0.3 m – the stretch the place left out, drawn as
///    two strips one above the other (the upper one's skirt standing on
///    the lower one), and whether it reaches the mouth row (the strip's
///    cut end: a vertical face there);
/// 3. lamps whose foot stands on a drawn road surface (by how far the
///    surface lies below or above the foot).
#[test]
#[ignore = "needs a world package with places"]
fn place_diag_count() {
    let Some((pkg, pj)) = load() else {
        return;
    };
    let g = pkg.graph.clone().unwrap();
    let size = f64::from(pkg.tile_size_m);
    let list: usize = std::env::var("OCW_DIAG_LIST")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(10);
    let recs = pj.set.stored_places();
    let mut tiles = Tiles {
        pkg: &pkg,
        pj: &pj,
        size,
        cache: HashMap::new(),
        lean: true,
        keep_terrain: false,
    };
    let mut order: Vec<usize> = (0..recs.len())
        .filter(|&i| pj.set.place_drawn(&g, i))
        .collect();
    order.sort_by_key(|&i| {
        let k = TileKey::containing(recs[i].centre, size);
        (k.z, k.x, i)
    });
    let drawn = order.len();
    // (1)
    let (mut mouths_n, mut shared_n) = (0usize, 0usize);
    // (place, mouth, edges, uncovered samples, first, area)
    let mut holes: Vec<(usize, usize, usize, usize, [f64; 2])> = Vec::new();
    // (place, mouth, edges, deviation into the place, out of it)
    let mut off_row: Vec<(usize, usize, usize, f64, f64)> = Vec::new();
    // (2) (place, edge, other, metres, reaches the mouth, worst dh, at)
    let mut overlaps: Vec<Overlap> = Vec::new();
    let mut lamp_tiles = std::collections::BTreeSet::new();
    let mut last_z: Option<i32> = None;
    for &i in &order {
        let rec = &recs[i];
        let home = TileKey::containing(rec.centre, size);
        if last_z.is_some_and(|z| z < home.z - 1) {
            tiles.cache.retain(|k, _| k.z >= home.z - 1);
        }
        last_z = Some(home.z);
        lamp_tiles.insert(home);
        // (1) The mouths.
        let ring: Vec<(P2, Option<u16>)> = rec
            .outer
            .iter()
            .flat_map(|r| {
                r.pts
                    .iter()
                    .zip(&r.tags)
                    .enumerate()
                    .map(move |(j, (_, t))| (j, r, *t))
            })
            .map(|(j, r, t)| {
                (
                    rec.at(r.pts[j]),
                    match t {
                        PieceTag::Mouth(n) => Some(n),
                        _ => None,
                    },
                )
            })
            .collect();
        for (mi, m) in rec.mouths.iter().enumerate() {
            mouths_n += 1;
            if m.edges.len() > 1 {
                shared_n += 1;
            }
            let (a, b) = (rec.at(m.row[0]), rec.at(m.row[1]));
            let l = (b[0] - a[0]).hypot(b[1] - a[1]);
            if l < 0.5 {
                continue;
            }
            let u = [(b[0] - a[0]) / l, (b[1] - a[1]) / l];
            // Into the place: against `out`.
            let mut n = [-u[1], u[0]];
            let out = [f64::from(m.out[0]), f64::from(m.out[1])];
            if n[0] * out[0] + n[1] * out[1] > 0.0 {
                n = [-n[0], -n[1]];
            }
            // The ring's mouth points off the row line.
            let (mut din, mut dout) = (0.0f64, 0.0f64);
            for (q, t) in &ring {
                if *t != Some(mi as u16) {
                    continue;
                }
                let v = (q[0] - a[0]) * n[0] + (q[1] - a[1]) * n[1];
                din = din.max(v);
                dout = dout.max(-v);
            }
            if din > 0.02 || dout > 0.02 {
                off_row.push((i, mi, m.edges.len(), din, dout));
            }
            let (mut gap, mut first) = (0usize, None);
            let mut t = 0.2;
            while t <= l - 0.2 + 1e-9 {
                for inset in [0.05, 0.15] {
                    let q = [
                        a[0] + u[0] * t + n[0] * inset,
                        a[1] + u[1] * t + n[1] * inset,
                    ];
                    if tiles.surfaces(q).is_empty() {
                        gap += 1;
                        first.get_or_insert(q);
                    }
                }
                t += 0.1;
            }
            if gap > 0 {
                holes.push((i, mi, m.edges.len(), gap, first.unwrap()));
            }
        }
        // (2) Overlapping carriageways out of the place.
        let lines: Vec<(&ocw_world::graph::Edge, Vec<f64>)> = rec
            .members
            .iter()
            .map(|m| {
                let e = &g.edges[m.edge as usize];
                (e, cumulative_lengths(&e.points))
            })
            .collect();
        for (ai, m) in rec.members.iter().enumerate() {
            let (ea, ca) = &lines[ai];
            if ea.points.len() < 2 {
                continue;
            }
            let runs_a = pj.set.place_runs(&g, m.edge as usize);
            for (k, s_m, dir) in [
                (0usize, f64::from(m.s0), -1.0f64),
                (1, f64::from(m.s1), 1.0),
            ] {
                if !m.open[k] {
                    continue;
                }
                for (bi, mb) in rec.members.iter().enumerate() {
                    if bi == ai || mb.edge == m.edge {
                        continue;
                    }
                    let (eb, cb) = &lines[bi];
                    if eb.points.len() < 2 {
                        continue;
                    }
                    let runs_b = pj.set.place_runs(&g, mb.edge as usize);
                    let (mut metres, mut at_mouth, mut worst, mut at) =
                        (0.0f64, false, 0.0f64, [0.0; 2]);
                    let mut t = 0.0;
                    while t <= 40.0 {
                        let s = s_m + dir * t;
                        if s < 0.0 || s > ea.length_m() {
                            break;
                        }
                        if t > 0.0 && runs_a.iter().any(|r| s > r.s0 && s < r.s1) {
                            break; // another place's run
                        }
                        let (c, _) = frame_at(&ea.points, ca, s);
                        let (sb, d) = station(eb, cb, c);
                        let inside_b = runs_b.iter().any(|r| sb > r.s0 && sb < r.s1);
                        let overlap = d.abs() < 0.5 * (ea.width_m + eb.width_m) - 0.05;
                        let dh = (ea.height_at(s).unwrap_or(0.0) - eb.height_at(sb).unwrap_or(0.0))
                            .abs();
                        if overlap
                            && !inside_b
                            && dh > 0.3
                            && sb > 0.01
                            && sb < eb.length_m() - 0.01
                        {
                            metres += 1.0;
                            if t < 0.5 {
                                at_mouth = true;
                            }
                            if dh > worst {
                                worst = dh;
                                at = c;
                            }
                        }
                        t += 1.0;
                    }
                    if metres > 0.0 {
                        overlaps.push((i, m.edge, mb.edge, metres, at_mouth, worst, at));
                    }
                }
            }
        }
    }
    // (3) The lamps of the places' home tiles.
    let spaces = ocw_world::lamps::PackageSpaces::new(&pkg);
    let mut lamps_total = 0usize;
    // (foot, surface below/above (m), in a drawn place)
    let mut lamp_road: Vec<([f32; 3], f64, Option<usize>)> = Vec::new();
    tiles.cache.clear();
    let mut lamp_keys: Vec<TileKey> = lamp_tiles.iter().copied().collect();
    lamp_keys.sort_by_key(|k| (k.z, k.x));
    for key in &lamp_keys {
        tiles.cache.retain(|k, _| k.z >= key.z - 1);
        let space = spaces.space(*key);
        for l in ocw_world::lamps::tile_lamps(&pkg, *key, &space) {
            lamps_total += 1;
            let p = [f64::from(l.foot[0]), f64::from(l.foot[2])];
            let y = f64::from(l.foot[1]);
            let Some(dh) = tiles
                .surfaces(p)
                .into_iter()
                .map(|h| h - y)
                .filter(|d| d.abs() < 6.0)
                .min_by(|a, b| a.abs().total_cmp(&b.abs()))
            else {
                continue;
            };
            let in_place = order.iter().copied().find(|&j| {
                let r = &recs[j];
                (r.centre[0] - p[0]).hypot(r.centre[1] - p[1]) < 80.0
                    && pj
                        .set
                        .place_shown(&g, j)
                        .is_some_and(|s| s.height_at(p).is_some())
            });
            lamp_road.push((l.foot, dh, in_place));
        }
    }
    let places_of = |v: Vec<usize>| {
        let mut s = v;
        s.sort_unstable();
        s.dedup();
        s.len()
    };
    eprintln!(
        "count: {} places stored, {drawn} drawn, {mouths_n} mouth rows ({shared_n} shared by two or more members)",
        recs.len()
    );
    eprintln!(
        "(1) mouth rows with uncovered points just inside them: {} in {} places ({} of them shared rows), over 20 samples {}",
        holes.len(),
        places_of(holes.iter().map(|h| h.0).collect()),
        holes.iter().filter(|h| h.2 > 1).count(),
        holes.iter().filter(|h| h.3 > 20).count()
    );
    let mut hs = holes.clone();
    hs.sort_by_key(|a| std::cmp::Reverse(a.3));
    for h in hs.iter().take(list) {
        eprintln!(
            "  hole: place {} mouth {} ({} edges) {} uncovered samples, first at ({:.2}, {:.2})",
            h.0, h.1, h.2, h.3, h.4[0], h.4[1]
        );
    }
    eprintln!(
        "(1) mouth outlines off their straight row by > 2 cm: {} ({} shared rows); into the place > 10 cm {} ({} shared), out of it > 10 cm {}",
        off_row.len(),
        off_row.iter().filter(|o| o.2 > 1).count(),
        off_row.iter().filter(|o| o.3 > 0.1).count(),
        off_row.iter().filter(|o| o.3 > 0.1 && o.2 > 1).count(),
        off_row.iter().filter(|o| o.4 > 0.1).count()
    );
    let mut os = off_row.clone();
    os.sort_by(|a, b| b.3.total_cmp(&a.3));
    for o in os.iter().take(list) {
        eprintln!(
            "  off row: place {} mouth {} ({} edges) into {:.2} m, out {:.2} m",
            o.0, o.1, o.2, o.3, o.4
        );
    }
    eprintln!(
        "(2) members whose carriageway overlaps another member's at > 0.3 m height difference out of the place: {} (pairs) in {} places, {:.0} m in all; reaching the mouth row {}; worst dh over 1 m {}, over 2 m {}",
        overlaps.len(),
        places_of(overlaps.iter().map(|o| o.0).collect()),
        overlaps.iter().map(|o| o.3).sum::<f64>(),
        overlaps.iter().filter(|o| o.4).count(),
        overlaps.iter().filter(|o| o.5 > 1.0).count(),
        overlaps.iter().filter(|o| o.5 > 2.0).count()
    );
    let mut ov = overlaps.clone();
    ov.sort_by(|a, b| b.5.total_cmp(&a.5));
    for o in ov.iter().take(list) {
        eprintln!(
            "  overlap: place {} edge {} over/under edge {}: {:.0} m, at the mouth {}, worst dh {:.2} m at ({:.1}, {:.1})",
            o.0, o.1, o.2, o.3, o.4, o.5, o.6[0], o.6[1]
        );
    }
    eprintln!(
        "(3) lamps: {lamps_total} in the places' home tiles, {} with the foot on a drawn road surface within 6 m of its height: {} within 0.5 m, {} 0.5–3 m below/above, {} 3–6 m (a road the lamp space takes for one under a bridge); {} of them inside a drawn place",
        lamp_road.len(),
        lamp_road.iter().filter(|l| l.1.abs() <= 0.5).count(),
        lamp_road
            .iter()
            .filter(|l| l.1.abs() > 0.5 && l.1.abs() <= 3.0)
            .count(),
        lamp_road.iter().filter(|l| l.1.abs() > 3.0).count(),
        lamp_road.iter().filter(|l| l.2.is_some()).count()
    );
    let mut ls = lamp_road.clone();
    ls.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
    for l in ls.iter().take(list) {
        eprintln!(
            "  lamp at ({:.1}, {:.2}, {:.1}) surface {:+.2} m, place {:?}",
            l.0[0], l.0[1], l.0[2], l.1, l.2
        );
    }
    // `OCW_DIAG_SPOTS=name=x,z;…`: the defects within 40 m of each spot
    // (the junction heights comparison set).
    for spot in std::env::var("OCW_DIAG_SPOTS")
        .unwrap_or_default()
        .split(';')
    {
        let Some((name, xz)) = spot.split_once('=') else {
            continue;
        };
        let v: Vec<f64> = xz
            .split(',')
            .filter_map(|x| x.trim().parse().ok())
            .collect();
        if v.len() != 2 {
            continue;
        }
        let near = |p: [f64; 2]| (p[0] - v[0]).hypot(p[1] - v[1]) < 40.0;
        let lamps: Vec<&([f32; 3], f64, Option<usize>)> = lamp_road
            .iter()
            .filter(|l| near([f64::from(l.0[0]), f64::from(l.0[2])]))
            .collect();
        eprintln!(
            "spot {name} ({:.1}, {:.1}): holes {}, overlaps {} ({:.0} m, worst dh {:.2} m), lamps on a drawn surface {} ({} inside a place){}",
            v[0],
            v[1],
            holes.iter().filter(|h| near(h.4)).count(),
            overlaps.iter().filter(|o| near(o.6)).count(),
            overlaps
                .iter()
                .filter(|o| near(o.6))
                .map(|o| o.3)
                .sum::<f64>(),
            overlaps
                .iter()
                .filter(|o| near(o.6))
                .map(|o| o.5)
                .fold(0.0, f64::max),
            lamps.len(),
            lamps.iter().filter(|l| l.2.is_some()).count(),
            lamps
                .iter()
                .map(|l| format!(
                    "; lamp ({:.1}, {:.2}, {:.1}) surface {:+.2} m",
                    l.0[0], l.0[1], l.0[2], l.1
                ))
                .collect::<String>()
        );
    }
}

/// What the lamp space sees at a lamp's foot (the lamp of place 2528):
/// `OCW_PLACES_PKG=pkg OCW_DIAG_FOOT=x,y,z cargo test -p ocw-render
/// --release --lib lamp_foot_probe -- --ignored --nocapture` – the roads
/// whose band comes within 3 m of the foot with their height there, the
/// lamp space's verdict, and the drawn place surfaces under the foot.
#[test]
#[ignore = "needs a world package with places"]
fn lamp_foot_probe() {
    let Some((pkg, pj)) = load() else {
        return;
    };
    let f: Vec<f64> = std::env::var("OCW_DIAG_FOOT")
        .unwrap_or_default()
        .split(',')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    if f.len() != 3 {
        return;
    }
    let p = [f[0], f[2]];
    let g = pkg.graph.clone().unwrap();
    for (ei, e) in g.edges.iter().enumerate() {
        if e.points.len() < 2 {
            continue;
        }
        let cum = cumulative_lengths(&e.points);
        let (s, d) = station(e, &cum, p);
        if d.abs() < e.width_m / 2.0 + 3.0 {
            let h = e.height_at(s).unwrap_or(f64::NAN);
            eprintln!(
                "probe: edge {ei} {:?} w {:.1}: {:.2} m from the centre (band edge at {:.2}), road {:.2} m ({:+.2} against the foot){}",
                e.class,
                e.width_m,
                d.abs(),
                e.width_m / 2.0,
                h,
                h - f[1],
                if (h - f[1]).abs() > ocw_world::lamps::LEVEL_M {
                    ": beyond LEVEL_M, ignored only where OSM puts it on another level"
                } else {
                    ""
                }
            );
        }
    }
    let size = f64::from(pkg.tile_size_m);
    let key = TileKey::containing(p, size);
    let spaces = ocw_world::lamps::PackageSpaces::new(&pkg);
    let space = spaces.space(key);
    eprintln!(
        "probe: the lamp space at the foot: {:?}",
        space.blocked([f[0], f[1], f[2]], ocw_world::lamps::Level::GROUND)
    );
    let recs = pj.set.stored_places();
    for (j, r) in recs.iter().enumerate() {
        if (r.centre[0] - p[0]).hypot(r.centre[1] - p[1]) > 80.0 {
            continue;
        }
        if let Some(h) = pj.set.place_shown(&g, j).and_then(|s| s.height_at(p)) {
            eprintln!(
                "probe: place {j} surface under the foot at {h:.2} m ({:+.2})",
                h - f[1]
            );
        }
    }
}

/// The edges' bands, for "is this point on a carriageway": the edges by
/// 16 m cell.
struct Bands<'a> {
    g: &'a ocw_world::graph::RoadGraph,
    cums: Vec<Vec<f64>>,
    cells: HashMap<(i64, i64), Vec<u32>>,
}

const BAND_CELL: f64 = 16.0;

impl<'a> Bands<'a> {
    fn new(g: &'a ocw_world::graph::RoadGraph) -> Self {
        let mut cells: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        let mut cums = Vec::with_capacity(g.edges.len());
        for (ei, e) in g.edges.iter().enumerate() {
            cums.push(cumulative_lengths(&e.points));
            let r = e.width_m / 2.0 + 1.0;
            let mut keys = std::collections::BTreeSet::new();
            for w in e.points.windows(2) {
                let lo = [w[0][0].min(w[1][0]) - r, w[0][1].min(w[1][1]) - r];
                let hi = [w[0][0].max(w[1][0]) + r, w[0][1].max(w[1][1]) + r];
                let (x0, x1) = (
                    (lo[0] / BAND_CELL).floor() as i64,
                    (hi[0] / BAND_CELL).floor() as i64,
                );
                let (z0, z1) = (
                    (lo[1] / BAND_CELL).floor() as i64,
                    (hi[1] / BAND_CELL).floor() as i64,
                );
                for x in x0..=x1 {
                    for z in z0..=z1 {
                        keys.insert((x, z));
                    }
                }
            }
            for k in keys {
                cells.entry(k).or_default().push(ei as u32);
            }
        }
        Self { g, cums, cells }
    }

    /// The edge whose band holds `p` deepest (at least `margin` inside its
    /// sides, past neither end) with its profile within `dy` of `y`; not a
    /// tunnel when `no_tunnel`.
    fn holds(&self, p: P2, y: f64, margin: f64, dy: f64, no_tunnel: bool) -> Option<usize> {
        let key = (
            (p[0] / BAND_CELL).floor() as i64,
            (p[1] / BAND_CELL).floor() as i64,
        );
        let mut best: Option<(f64, usize)> = None;
        for &ei in self.cells.get(&key).map_or(&[][..], Vec::as_slice) {
            let e = &self.g.edges[ei as usize];
            if (no_tunnel && e.tunnel) || e.points.len() < 2 {
                continue;
            }
            let cum = &self.cums[ei as usize];
            let (s, d) = station(e, cum, p);
            let inside = e.width_m / 2.0 - margin - d.abs();
            if inside <= 0.0 || s <= 1e-6 || s >= cum[cum.len() - 1] - 1e-6 {
                continue;
            }
            if e.height_at(s).is_none_or(|h| (h - y).abs() > dy) {
                continue;
            }
            if best.is_none_or(|b| inside > b.0) {
                best = Some((inside, ei as usize));
            }
        }
        best.map(|b| b.1)
    }
}

/// One 10 m cell's holes ([`road_hole_count`]).
#[derive(Default, Clone, Copy)]
struct HoleSpot {
    /// Terrain above the road: area (m²), worst rise (m).
    poke_m2: f64,
    poke_max: f64,
    /// Seams stepping down: length (m), opening (m²), worst step (m).
    step_m: f64,
    step_m2: f64,
    step_max: f64,
    /// Open edges with no surface beyond (m).
    open_m: f64,
    at: [f64; 2],
}

/// Holes in the drawn road over a whole package (the tD1 wedge, Tenerife):
///
/// 1. terrain above the road: the drawn surface triangles inside a
///    carriageway (not a tunnel) whose drawn terrain at their centre lies
///    more than 2 cm above the top drawn surface there (by area);
/// 2. open seams in the surface inside a carriageway (25 cm from its
///    sides): an open edge of the drawn surface whose other side, 3 cm
///    away, has no surface within 3 cm of its height – a step down to a
///    lower surface (length, and the opening in m², counted from the
///    upper side; the tD1 wedge) or none at all (length).
///
/// `OCW_PLACES_PKG=pkg cargo test -p ocw-render --release --lib
/// road_hole_count -- --ignored --nocapture` (`OCW_DIAG_LIST=n`: the n
/// worst 10 m cells of each; `OCW_DIAG_AT=x,z` with `OCW_DIAG_R`: only
/// that box).
#[test]
#[ignore = "needs a world package"]
fn road_hole_count() {
    let Some((pkg, pj)) = load() else {
        return;
    };
    let g = pkg.graph.clone().unwrap();
    let size = f64::from(pkg.tile_size_m);
    let list: usize = std::env::var("OCW_DIAG_LIST")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(10);
    let at: Vec<f64> = std::env::var("OCW_DIAG_AT")
        .unwrap_or_default()
        .split(',')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    let r: f64 = std::env::var("OCW_DIAG_R")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(30.0);
    let in_box = |p: P2| at.len() < 2 || ((p[0] - at[0]).abs() <= r && (p[1] - at[1]).abs() <= r);
    let bands = Bands::new(&g);
    let mut keys: Vec<TileKey> = pkg.tiles.keys().copied().collect();
    if at.len() >= 2 {
        let k0 = TileKey::containing([at[0] - r, at[1] - r], size);
        let k1 = TileKey::containing([at[0] + r, at[1] + r], size);
        keys.retain(|k| k.x >= k0.x && k.x <= k1.x && k.z >= k0.z && k.z <= k1.z);
    }
    keys.sort_by_key(|k| (k.z, k.x));
    let mut tiles = Tiles {
        pkg: &pkg,
        pj: &pj,
        size,
        cache: HashMap::new(),
        lean: true,
        keep_terrain: true,
    };
    let cell = |p: P2| ((p[0] / 10.0).floor() as i64, (p[1] / 10.0).floor() as i64);
    let mut spots: HashMap<(i64, i64), HoleSpot> = HashMap::new();
    let (mut surf_m2, mut road_tris) = (0.0f64, 0usize);
    let q = |v: [f32; 3]| {
        (
            (v[0] * 1000.0).round() as i64,
            (v[2] * 1000.0).round() as i64,
        )
    };
    type Seg = ((i64, i64), (i64, i64));
    let t0 = std::time::Instant::now();
    for (n, key) in keys.iter().enumerate() {
        tiles.cache.retain(|k, _| k.z >= key.z - 1);
        let Some(d) = tiles.get(*key) else {
            continue;
        };
        let surf = d.surf.clone();
        // (1) Terrain above the road.
        for t in &surf {
            let c = [
                f64::from(t[0][0] + t[1][0] + t[2][0]) / 3.0,
                f64::from(t[0][2] + t[1][2] + t[2][2]) / 3.0,
            ];
            if TileKey::containing(c, size) != *key || !in_box(c) {
                continue;
            }
            let hy = f64::from(t[0][1] + t[1][1] + t[2][1]) / 3.0;
            if bands.holds(c, hy, 0.0, 1.5, true).is_none() {
                continue;
            }
            let area = 0.5
                * (f64::from(t[1][0] - t[0][0]) * f64::from(t[2][2] - t[0][2])
                    - f64::from(t[2][0] - t[0][0]) * f64::from(t[1][2] - t[0][2]))
                .abs();
            road_tris += 1;
            surf_m2 += area;
            let top = tiles
                .surfaces(c)
                .into_iter()
                .filter(|h| (h - hy).abs() < 1.5)
                .fold(hy, f64::max);
            if top > hy + 1e-4 {
                continue; // another surface on top here: counted with it
            }
            let Some(ground) = tiles.ground(c).0 else {
                continue;
            };
            if ground > top + 0.02 {
                let s = spots.entry(cell(c)).or_default();
                s.poke_m2 += area;
                if ground - top > s.poke_max {
                    s.poke_max = ground - top;
                    s.at = c;
                }
            }
        }
        // (2) Open seams: the edges of one triangle only.
        let mut count: HashMap<Seg, u32> = HashMap::new();
        let seg = |a: (i64, i64), b: (i64, i64)| if a < b { (a, b) } else { (b, a) };
        for t in &surf {
            for k in 0..3 {
                *count.entry(seg(q(t[k]), q(t[(k + 1) % 3]))).or_default() += 1;
            }
        }
        for t in &surf {
            for k in 0..3 {
                let (a, b, o) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                if count[&seg(q(a), q(b))] != 1 {
                    continue;
                }
                let (ax, az) = (f64::from(a[0]), f64::from(a[2]));
                let (bx, bz) = (f64::from(b[0]), f64::from(b[2]));
                let l = (bx - ax).hypot(bz - az);
                if l < 0.02 {
                    continue;
                }
                let m = [(ax + bx) / 2.0, (az + bz) / 2.0];
                if TileKey::containing(m, size) != *key || !in_box(m) {
                    continue;
                }
                let mut nrm = [-(bz - az) / l, (bx - ax) / l];
                let toward_o =
                    (f64::from(o[0]) - m[0]) * nrm[0] + (f64::from(o[2]) - m[1]) * nrm[1];
                if toward_o > 0.0 {
                    nrm = [-nrm[0], -nrm[1]];
                }
                let he = f64::from(a[1] + b[1]) / 2.0;
                let probe = [m[0] + nrm[0] * 0.03, m[1] + nrm[1] * 0.03];
                if bands.holds(probe, he, 0.25, 1.5, false).is_none() {
                    continue;
                }
                let hs = tiles.surfaces(probe);
                if hs.iter().any(|h| (h - he).abs() < 0.03) {
                    continue;
                }
                let below = hs
                    .iter()
                    .map(|h| he - h)
                    .filter(|d| *d > 0.0 && *d < 1.5)
                    .fold(f64::INFINITY, f64::min);
                let above = hs.iter().any(|h| *h > he && *h - he < 1.5);
                let s = spots.entry(cell(m)).or_default();
                if below.is_finite() {
                    s.step_m += l;
                    s.step_m2 += l * below;
                    if below > s.step_max {
                        s.step_max = below;
                        s.at = m;
                    }
                } else if !above {
                    s.open_m += l;
                    if s.step_max == 0.0 && s.poke_max == 0.0 {
                        s.at = m;
                    }
                }
            }
        }
        if n % 250 == 249 {
            eprintln!(
                "  … {} of {} tiles, {:.0} s",
                n + 1,
                keys.len(),
                t0.elapsed().as_secs_f64()
            );
        }
    }
    let all: Vec<HoleSpot> = spots.values().copied().collect();
    let sum = |f: &dyn Fn(&HoleSpot) -> f64| all.iter().map(f).sum::<f64>();
    let cnt = |f: &dyn Fn(&HoleSpot) -> bool| all.iter().filter(|s| f(s)).count();
    eprintln!(
        "road holes: {} tiles, {road_tris} surface triangles in carriageways ({surf_m2:.0} m²), {:.0} s",
        keys.len(),
        t0.elapsed().as_secs_f64()
    );
    eprintln!(
        "(1) terrain above the road surface (> 2 cm): {:.2} m² in {} cells of 10 m ({} over 10 cm, {} over 0.1 m²)",
        sum(&|s| s.poke_m2),
        cnt(&|s| s.poke_m2 > 0.0),
        cnt(&|s| s.poke_max > 0.1),
        cnt(&|s| s.poke_m2 > 0.1)
    );
    eprintln!(
        "(2) open seams stepping down > 3 cm inside a carriageway: {:.1} m long, opening {:.3} m², in {} cells ({} over 10 cm, {} over 25 cm); open edges with no surface beyond: {:.1} m in {} cells",
        sum(&|s| s.step_m),
        sum(&|s| s.step_m2),
        cnt(&|s| s.step_m > 0.0),
        cnt(&|s| s.step_max > 0.1),
        cnt(&|s| s.step_max > 0.25),
        sum(&|s| s.open_m),
        cnt(&|s| s.open_m > 0.0)
    );
    let mut by: Vec<HoleSpot> = all.clone();
    by.sort_by(|a, b| b.poke_m2.total_cmp(&a.poke_m2));
    for s in by.iter().take(list).filter(|s| s.poke_m2 > 0.0) {
        eprintln!(
            "  terrain above: {:.2} m², up to {:.2} m, at ({:.1}, {:.1})",
            s.poke_m2, s.poke_max, s.at[0], s.at[1]
        );
    }
    by.sort_by(|a, b| b.step_m2.total_cmp(&a.step_m2));
    for s in by.iter().take(list).filter(|s| s.step_m2 > 0.0) {
        eprintln!(
            "  step: {:.1} m long, {:.3} m² open, up to {:.2} m, at ({:.1}, {:.1})",
            s.step_m, s.step_m2, s.step_max, s.at[0], s.at[1]
        );
    }
    by.sort_by(|a, b| b.open_m.total_cmp(&a.open_m));
    for s in by.iter().take(list).filter(|s| s.open_m > 0.0) {
        eprintln!(
            "  open edge: {:.1} m at ({:.1}, {:.1})",
            s.open_m, s.at[0], s.at[1]
        );
    }
}
