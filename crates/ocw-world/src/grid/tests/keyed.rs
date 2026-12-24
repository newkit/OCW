//! `OCWBLK03`: the road graph in 8 km blocks by vertex key (spec 4.7.5
//! E1) – the cut, the record's round trip, a part joined in any order,
//! the junction records by key, a ride across a block line as blocks come,
//! and a road changed in one block changing that block alone.

use super::*;
use crate::grid::cut::BlockGraph;
use crate::grid::keyed::{KEY_FLAG, OWNED, cut_graph_keyed, vertex_key};
use crate::grid::part::GraphPart;
use crate::track::Track;

fn keyed() -> (
    BTreeMap<GridBlock, BlockGraph>,
    crate::grid::keyed::KeyedCut,
) {
    cut_graph_keyed(&roads(), &frame())
}

fn part_of(blocks: &[&BlockGraph]) -> GraphPart {
    let mut part = GraphPart::new();
    for b in blocks {
        assert!(part.add(b.info.block, b, None).unwrap());
    }
    part.set_identity(0x0E1);
    part
}

#[test]
fn keyed_blocks_are_8_km_and_join_back_by_key_in_any_order() {
    let g = roads();
    let f = frame();
    let (blocks, cut) = keyed();
    assert_eq!(blocks.len(), 4);
    assert!(blocks.keys().all(|b| b.size == 8), "8 km blocks");
    assert_eq!(cut.keys.len(), g.vertices.len());
    // Every key flagged, every vertex's key its position's.
    for (v, &k) in cut.keys.iter().enumerate() {
        assert_ne!(k & KEY_FLAG, 0);
        let p = g.vertices[v];
        assert_eq!(k, vertex_key(f.easting0 + p[0], f.northing0 - p[1]));
    }
    // Each vertex owned by exactly one block; the block stores its
    // vertices by growing key and its edges by growing id.
    let mut owners: BTreeMap<u64, usize> = BTreeMap::new();
    for b in blocks.values() {
        let k = b.info.keyed.as_ref().unwrap();
        assert!(k.keys.windows(2).all(|w| w[0] < w[1]));
        assert!(b.graph.edges.windows(2).all(|w| w[0].id.0 < w[1].id.0));
        for (i, &key) in k.keys.iter().enumerate() {
            if k.flags[i] & OWNED != 0 {
                *owners.entry(key).or_default() += 1;
            }
        }
        // Nothing of the whole graph in the record.
        assert_eq!(
            (b.info.vertex_count, b.info.edge_count, b.info.fingerprint),
            (0, 0, 0)
        );
        // The record round-trips through its section encoding.
        let mut bytes = Vec::new();
        super::super::cut::write_cut(&b.info, &mut bytes);
        assert_eq!(super::super::cut::read_cut(&bytes).unwrap(), b.info);
    }
    assert_eq!(owners.len(), g.vertices.len(), "every vertex has its block");
    assert!(owners.values().all(|&n| n == 1));
    // All blocks in two orders: the same roads by id, the same vertices by
    // key, no frontier left; the region's boundary vertices stay.
    let fwd: Vec<&BlockGraph> = blocks.values().collect();
    let rev: Vec<&BlockGraph> = blocks.values().rev().collect();
    let (a, b) = (part_of(&fwd), part_of(&rev));
    assert!(a.is_whole() && b.is_whole());
    let (ga, gb) = (a.graph(), b.graph());
    assert_eq!(ga.edges.len(), gb.edges.len());
    let by_id = |g: &RoadGraph, n: &crate::grid::part::WireNumbering| {
        let mut m: BTreeMap<u64, (u64, u64, Vec<[f64; 2]>)> = BTreeMap::new();
        for e in &g.edges {
            m.insert(
                e.id.0,
                (
                    n.vertex_key(e.from).unwrap(),
                    n.vertex_key(e.to).unwrap(),
                    e.points.clone(),
                ),
            );
        }
        m
    };
    assert_eq!(by_id(&ga, a.numbering()), by_id(&gb, b.numbering()));
    assert_ne!(
        a.numbering().keys,
        b.numbering().keys,
        "other numbers, same keys"
    );
    let bound = |g: &RoadGraph, n: &crate::grid::part::WireNumbering| -> BTreeSet<u64> {
        g.boundary_vertices
            .iter()
            .map(|&v| n.vertex_key(v).unwrap())
            .collect()
    };
    let region: BTreeSet<u64> = g
        .boundary_vertices
        .iter()
        .map(|v| cut.keys[v.0 as usize])
        .collect();
    assert_eq!(bound(&ga, a.numbering()), region);
    assert_eq!(bound(&gb, b.numbering()), region);
    // The edges not cut keep their ids; a road length is kept over its
    // pieces.
    let len = |g: &RoadGraph| g.edges.iter().map(Edge::length_m).sum::<f64>();
    assert!((len(&ga) - len(&g)).abs() < 1e-6);
    assert!(
        ga.edges.iter().any(|e| e.id == EdgeId(5)),
        "road 5 is not cut"
    );
    assert_eq!(a.numbering().fingerprint, 0x0E1);
    // Cut again: the same blocks byte for byte.
    assert_eq!(keyed().0, blocks);
}

/// Spec 4.7.5 E1, at the rider's layer (11.4.3 T4): a lean ride holding
/// the block it starts in sees the road end at the block line (a frontier
/// vertex, a boundary until the next block comes); with the next block
/// added – appended, every index made before still valid – the same road
/// rides on across the line with no U-turn and no jump of place or
/// height.
#[test]
fn a_ride_crosses_a_block_line_when_the_next_block_comes() {
    let (blocks, _) = keyed();
    // North-west first (x < 0, z < 0), then north-east.
    let nw = blocks
        .values()
        .find(|b| b.info.block.e_km == 440 && b.info.block.n_km == 5344)
        .unwrap();
    let ne = blocks
        .values()
        .find(|b| b.info.block.e_km == 448 && b.info.block.n_km == 5344)
        .unwrap();
    let mut part = part_of(&[nw]);
    let g1 = part.graph();
    let start = g1
        .edges
        .iter()
        .position(|e| e.points[0] == [-1800.0, -500.0])
        .unwrap();
    let ride = |g: Arc<RoadGraph>| {
        let net = Arc::new(RoadNetwork::new(g));
        let mut p = RidePath::start(net, start, 10.0, true, 0.0, 0);
        for d in [1000.0, 2000.0, 3000.0, 4000.0] {
            p.extend(d, &mut |j| j.default);
        }
        p
    };
    let p1 = ride(g1.clone());
    let (at1, reason) = p1.turnaround_ahead(0.0).unwrap();
    assert_eq!(reason, TurnReason::Boundary);
    let end = p1.sample(at1).position;
    assert!(end[0].abs() < 1.0, "ends at the line x = 0: {end:?}");
    // The frontier: the cut point of the road on x = 0.
    assert!(
        part.frontier()
            .iter()
            .any(|v| g1.vertices[v.0 as usize][0] == 0.0)
    );
    let before: Vec<[f64; 2]> = g1.vertices.clone();
    assert!(part.add(ne.info.block, ne, None).unwrap());
    let g2 = part.graph();
    assert_eq!(&g2.vertices[..before.len()], &before[..], "appended");
    let p2 = ride(g2);
    let (at, _) = p2.turnaround_ahead(0.0).unwrap();
    assert!(
        at > at1 + 1500.0,
        "on across the line to the east end: {at}"
    );
    // No jump across the line: every metre 300 m either side of it.
    let mut last = p2.sample(at1 - 300.0);
    let mut d = at1 - 299.0;
    while d <= at1 + 300.0 {
        let s = p2.sample(d);
        let step = (s.position[0] - last.position[0]).hypot(s.position[2] - last.position[2]);
        assert!(step < 1.01, "{d}: a step of {step} m");
        assert!(
            (s.position[1] - last.position[1]).abs() < 0.1,
            "{d}: a height step {} → {}",
            last.position[1],
            s.position[1]
        );
        last = s;
        d += 1.0;
    }
}

/// Spec 4.7.5 E1: a block's junction records name vertices and edges
/// through its key table; a part maps them by key and id, whichever order
/// the blocks came in – the same rules at the same keys.
#[test]
fn junction_rules_are_stored_and_joined_by_vertex_key() {
    let pkg = package();
    let (zone, files) = grid_files(&pkg).unwrap();
    let files: BTreeMap<String, Vec<u8>> = files.into_iter().collect();
    let blocks: Vec<Vec<u8>> = zone.blocks.iter().map(|b| files[&b.path].clone()).collect();
    let g = pkg.graph.as_deref().unwrap();
    let keys = super::super::keyed::graph_keys(g, &frame());
    // The package's rules (vertices 1, 4, 5) and mini-roundabouts (1, 5)
    // by key.
    let want_rules: BTreeSet<u64> = [1, 4, 5].iter().map(|&v| keys[v]).collect();
    let want_minis: BTreeSet<u64> = [1, 5].iter().map(|&v| keys[v]).collect();
    for order in [false, true] {
        let mut part = GraphPart::new();
        let mut list = blocks.clone();
        if order {
            list.reverse();
        }
        let pbs: Vec<_> = list
            .iter()
            .map(|b| super::super::assemble::read_part_block(&zone, b).unwrap())
            .collect();
        let (base, fp) = super::super::assemble::grow_part(&zone, &mut part, None, pbs).unwrap();
        let j = base.base().junctions.clone().unwrap();
        let ix = j.index.as_ref().unwrap();
        assert_eq!(ix.fingerprint, fp);
        let n = part.numbering();
        let rules: BTreeSet<u64> = ix
            .rules
            .iter()
            .map(|r| n.vertex_key(VertexId(r.0)).unwrap())
            .collect();
        assert_eq!(rules, want_rules, "order reversed: {order}");
        let minis: BTreeSet<u64> = j
            .mini_roundabouts
            .as_ref()
            .unwrap()
            .vertices
            .iter()
            .map(|&v| n.vertex_key(VertexId(v)).unwrap())
            .collect();
        assert_eq!(minis, want_minis);
        // The network made from the base names the zone and the keys.
        let net = RoadNetwork::new(base.base().graph.clone().unwrap())
            .with_package_junctions(base.base());
        assert_eq!(net.fingerprint(), zone.road_identity());
        assert!(net.junctions_stored(), "the rules fit the part's graph");
        let v = net.vertex_of_key(keys[1]).unwrap();
        assert_eq!(net.vertex_key(v), Some(keys[1]));
        assert_eq!(net.wire_vertex(v), u32::MAX);
    }
    // The whole zone assembled (the game server) names the same.
    let a = super::super::assemble::assemble(&zone, &blocks).unwrap();
    assert!(a.whole_graph);
    let net = RoadNetwork::new(a.package.base().graph.clone().unwrap())
        .with_package_junctions(a.package.base());
    assert_eq!(net.fingerprint(), zone.road_identity());
    assert!(net.vertex_of_key(keys[4]).is_some());
}

/// The package with one road added far from the others, its junction
/// records kept (the vertices keep their numbers; the edges after the new
/// one move by one).
fn package_with_a_new_road_and_its_rules() -> WorldPackage {
    let mut p = package();
    let mut g = (**p.graph.as_ref().unwrap()).clone();
    let n = g.vertices.len() as u32;
    g.vertices.push([-1900.0, 1800.0]);
    g.vertices.push([-1700.0, 1900.0]);
    g.edges.insert(
        0,
        edge(9, n, n + 1, vec![[-1900.0, 1800.0], [-1700.0, 1900.0]]),
    );
    let fp = g.fingerprint();
    let mut j = (**p.junctions.as_ref().unwrap()).clone();
    let mut ix = (**j.index.as_ref().unwrap()).clone();
    ix.fingerprint = fp;
    ix.vertex_count = g.vertices.len() as u32;
    j.index = Some(Arc::new(ix));
    let mut m = j.mini_roundabouts.clone().unwrap();
    m.vertex_count = g.vertices.len() as u32;
    j.mini_roundabouts = Some(m);
    j.strip_edges = Some(StripEdges {
        fingerprint: fp,
        tiles: BTreeMap::from([
            (TileKey { x: -1, z: -1 }, vec![1]),
            (TileKey { x: 0, z: 0 }, vec![2]),
        ]),
    });
    p.junctions = Some(Arc::new(j));
    p.graph = Some(Arc::new(g));
    WorldPackage::from_bytes(&p.to_bytes()).unwrap()
}

/// Spec 4.7.5 E1 *Dirty blocks*: a road added in one block changes that
/// block's file and no other (byte for byte) – the whole graph's
/// numbering is gone from the blocks; an incremental update keeps every
/// other block's file.
#[test]
fn a_road_changed_in_one_block_changes_that_block_alone() {
    let a = WorldPackage::from_bytes(&package().to_bytes()).unwrap();
    let b = package_with_a_new_road_and_its_rules();
    let (za, fa) = grid_files(&a).unwrap();
    let (zb, fb) = grid_files(&b).unwrap();
    let sha = |z: &super::files::ZoneEntry| -> BTreeMap<String, crate::manifest::Sha256Hash> {
        z.blocks
            .iter()
            .map(|x| (x.name.clone(), x.sha256))
            .collect()
    };
    let (sa, sb) = (sha(&za), sha(&zb));
    let changed: Vec<&String> = sb
        .iter()
        .filter(|(n, s)| sa.get(*n) != Some(s))
        .map(|(n, _)| n)
        .collect();
    // The new road lies in the south-west block (x < 0, z > 0).
    assert_eq!(changed, ["32N/440/5336/8"], "only its block");
    let files =
        |f: &[(String, Vec<u8>)]| -> BTreeMap<String, Vec<u8>> { f.iter().cloned().collect() };
    let (fa, fb) = (files(&fa), files(&fb));
    for x in &zb.blocks {
        if x.name != "32N/440/5336/8" {
            assert_eq!(fa[&x.path], fb[&x.path], "{}", x.name);
        }
    }
    // The zone's identity changes with it.
    assert_ne!(za.road_identity(), zb.road_identity());
    // The incremental update writes that block (and no tile) alone.
    let (zone, cut, kept) = super::files::grid_files_update(&b, &za, &BTreeSet::new()).unwrap();
    let cut: Vec<&String> = cut.iter().map(|(p, _)| p).collect();
    assert_eq!(cut, ["blocks/32N/440_5336_8.ocwblock"]);
    assert_eq!(kept.len(), za.tiles.len() + za.blocks.len() - 1);
    assert_eq!(zone, zb);
}

/// The file format: `OCWBLK03` written, `OCWBLK02` (16 km, whole
/// numbering) still read; a zone mixing them is refused.
#[test]
fn keyed_block_files_round_trip_and_old_blocks_still_read() {
    use super::super::cut::BlockFormat;
    let pkg = package();
    let (z3, f3) = grid_files(&pkg).unwrap();
    let (z2, f2) = super::files::grid_files_as(&pkg, BlockFormat::V2Whole).unwrap();
    assert_eq!(z3.block_km(), 8);
    assert_eq!(z2.block_km(), 16);
    let f3: BTreeMap<String, Vec<u8>> = f3.into_iter().collect();
    let f2: BTreeMap<String, Vec<u8>> = f2.into_iter().collect();
    for x in &z3.blocks {
        let bytes = &f3[&x.path];
        assert!(bytes.starts_with(b"OCWBLK03"));
        assert!(x.path.ends_with("_8.ocwblock"), "{}", x.path);
        let f = read_block(bytes).unwrap();
        assert!(f.cut.keyed.is_some());
        assert_eq!(f.block.name(), x.name);
    }
    for x in &z2.blocks {
        let bytes = &f2[&x.path];
        assert!(bytes.starts_with(b"OCWBLK02"));
        assert!(read_block(bytes).unwrap().cut.keyed.is_none());
    }
    // Both assemble to the same roads (the old grid as before).
    let blocks = |z: &super::files::ZoneEntry, f: &BTreeMap<String, Vec<u8>>| -> Vec<Vec<u8>> {
        z.blocks.iter().map(|b| f[&b.path].clone()).collect()
    };
    let a3 = super::super::assemble::assemble(&z3, &blocks(&z3, &f3)).unwrap();
    let a2 = super::super::assemble::assemble(&z2, &blocks(&z2, &f2)).unwrap();
    let ids = |a: &super::super::assemble::Assembled| -> BTreeSet<u64> {
        a.package
            .base()
            .graph
            .as_ref()
            .unwrap()
            .edges
            .iter()
            .map(|e| e.id.0)
            .collect()
    };
    assert!(a2.whole_graph && a3.whole_graph);
    assert_eq!(
        a2.package.base().graph.as_deref().unwrap(),
        pkg.graph.as_deref().unwrap(),
        "the old blocks heal to the package's graph"
    );
    // The keyed graph: the package's edges, those crossing an 8 km line in
    // pieces.
    let pieces = ids(&a3).len() - ids(&a2).len();
    assert!(pieces > 0 && ids(&a3).contains(&5));
    // The routes by name.
    let names: Vec<&str> = a3
        .package
        .base()
        .routes
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(names, ["Diagonal back", "Eastward"]);
    // A zone of both kinds is refused.
    let mut mixed = blocks(&z3, &f3);
    mixed.push(blocks(&z2, &f2)[0].clone());
    assert!(super::super::assemble::assemble(&z3, &mixed).is_err());
    // An unknown version asks for an update.
    let mut v4 = f3[&z3.blocks[0].path].clone();
    v4[7] = b'4';
    assert!(read_block(&v4).unwrap_err().contains("please update"));
}

/// Spec 2.2.1 / 4.7.5 E1: a road closed for bikes stays closed in
/// `OCWBLK03` – the pieces of a road cut at an 8 km line inherit its
/// [`BikeAccess`](crate::graph::BikeAccess), and the block files keep it
/// through their round trip and the assembled graph.
#[test]
fn keyed_blocks_keep_the_bike_access_of_their_roads() {
    use crate::graph::BikeAccess;
    let mut pkg = package();
    {
        let g = Arc::make_mut(pkg.graph.as_mut().unwrap());
        for e in &mut g.edges {
            e.bike = match e.id.0 {
                2 => BikeAccess::NoBicycles, // cut at x = 0
                4 => BikeAccess::Dismount,   // cut at the corner
                5 => BikeAccess::NoBicycles, // not cut
                _ => BikeAccess::Open,
            };
        }
    }
    let want = |osm_way: i64| match osm_way / 10 {
        2 | 5 => BikeAccess::NoBicycles,
        4 => BikeAccess::Dismount,
        _ => BikeAccess::Open,
    };
    // The cut: every piece carries its road's flag.
    let (blocks, _) = cut_graph_keyed(pkg.graph.as_deref().unwrap(), &frame());
    let mut seen = BTreeSet::new();
    for b in blocks.values() {
        for e in &b.graph.edges {
            assert_eq!(e.bike, want(e.osm_way), "edge {:?}", e.id);
            seen.insert(format!("{:?}", e.bike));
        }
    }
    assert_eq!(seen.len(), 3, "all three kinds in the blocks");
    // The files and the assembled graph keep it.
    let (z, files) = grid_files(&pkg).unwrap();
    let files: BTreeMap<String, Vec<u8>> = files.into_iter().collect();
    let bytes: Vec<Vec<u8>> = z.blocks.iter().map(|b| files[&b.path].clone()).collect();
    let a = super::super::assemble::assemble(&z, &bytes).unwrap();
    let g = a.package.base().graph.clone().unwrap();
    let mut pieces = 0;
    for e in &g.edges {
        assert_eq!(e.bike, want(e.osm_way), "assembled edge {:?}", e.id);
        if e.bike.is_closed() && e.id.0 > 5 {
            pieces += 1;
        }
    }
    assert!(pieces >= 2, "cut pieces of closed roads: {pieces}");
}
