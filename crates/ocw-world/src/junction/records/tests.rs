use super::*;
use crate::junction::JunctionSet;
use crate::junction::fixtures::{crossing, small_roundabout};
use crate::junction::place::{PlaceMember, PlaceMouth, PlaceRing, PlaceScan, PlaceSide};
use crate::junction::section::{JunctionIndex, read_junctions, write_junctions};

fn place(edge: u32, surface: u32) -> StoredPlace {
    let ring = |r: f32| PlaceRing {
        pts: vec![[-r, -r], [r, -r], [r, r], [-r, r]],
        tags: vec![crate::junction::place::PieceTag::Fillet; 4],
    };
    let mut p = StoredPlace {
        centre: [3.0, -4.0],
        arms: 2,
        members: vec![PlaceMember {
            edge,
            s0: 0.0,
            s1: 5.0,
            inner: false,
            open: [true, false],
        }],
        surfaces: vec![surface],
        mouths: vec![PlaceMouth {
            edges: vec![edge],
            row: [[1.0, 2.0], [3.0, 4.0]],
            out: [0.0, 1.0],
        }],
        sides: vec![PlaceSide {
            edge,
            left: true,
            sidewalk_m: 0.0,
            kerb_m: 0.0,
        }],
        outer: vec![ring(8.0)],
        holes: vec![ring(2.0)],
        ..Default::default()
    };
    p.heights = vec![7.5; p.point_count()];
    p.flags |= crate::junction::place::PLACE_SOLVED;
    p
}

/// The junctions of a graph as the builder has them and as they are read.
fn both(g: &crate::graph::RoadGraph) -> (JunctionIndex, JunctionIndex) {
    let mut own = JunctionIndex::of_set(g, &JunctionSet::new(g), 0);
    own.places = vec![place(0, 0), place(1, 0)].into();
    let mut b = Vec::new();
    write_junctions(&own, &mut b);
    let read = read_junctions(&b).unwrap();
    assert!(!own.rules.is_packed() && read.rules.is_packed() && read.places.is_packed());
    (own, read)
}

#[test]
fn read_records_stay_bytes_and_decode_to_the_same() {
    for g in [crossing([0.04, -0.02, 0.03, 0.0]), small_roundabout()] {
        let (own, read) = both(&g);
        assert_eq!(own, read);
        for r in own.rules.iter() {
            assert_eq!(read.get(r.0).as_deref(), Some(&r.1));
        }
        assert!(read.get(9999).is_none());
        for i in 0..own.places.len() {
            let p = own.places.at(i);
            assert_eq!(read.places.scan(i), Some(PlaceScan::of(&p)));
            assert_eq!(read.places.centre(i), Some(p.centre));
        }
        // Written again byte for byte, and changed where asked.
        let (mut a, mut b) = (Vec::new(), Vec::new());
        write_junctions(&own, &mut a);
        write_junctions(&read, &mut b);
        assert!(a == b);
        let mut changed = read.clone();
        changed.rules.make_mut().pop();
        assert_eq!(changed.rules.len() + 1, read.rules.len());
    }
}

/// A part's own list: the records renamed as the decoded ones are, the
/// bytes shared, a record naming something the part lacks left out.
#[test]
fn renamed_records_share_the_bytes() {
    let g = small_roundabout();
    let (own, read) = both(&g);
    let (nv, ne) = (g.vertices.len() as u32, g.edges.len() as u32);
    let check = |names: Names| {
        let names = Arc::new(names);
        let want = crate::grid::keyed::map_index(
            &own,
            |_| true,
            |_| true,
            |v| names.vertex(v),
            |e, _| names.edge(e),
        );
        let mut rules = read.rules.renamed(&names).unwrap();
        rules.sort(true);
        let places = read.places.renamed(&names).unwrap();
        assert_eq!(rules, Rules::from(want.0));
        assert_eq!(places, StoredPlaces::from(want.1));
        for i in 0..places.len() {
            assert_eq!(places.scan(i), Some(PlaceScan::of(&places.at(i))));
        }
        if let (Store::Packed { parts: a, .. }, Store::Packed { parts: b, .. }) =
            (&rules.0, &read.rules.0)
        {
            assert!(Arc::ptr_eq(&a[0].bytes, &b[0].bytes), "one copy");
        }
        (rules.len(), places.len())
    };
    let all = check(Names {
        vertices: (0..nv).map(|v| 100 + nv - v).collect(),
        edges: (0..ne).map(|e| 7 + 2 * e).collect(),
    });
    assert_eq!(all, (own.rules.len(), 2));
    let some = check(Names {
        vertices: (0..nv).collect(),
        edges: (0..ne).map(|e| if e == 0 { NO_NAME } else { e }).collect(),
    });
    assert!(some.0 < all.0 && some.1 == 1, "{some:?}");
}

#[test]
fn lists_join_and_find_by_vertex() {
    let g = small_roundabout();
    let (_, read) = both(&g);
    let up = Arc::new(Names {
        vertices: (0..g.vertices.len() as u32).map(|v| v + 1000).collect(),
        edges: (0..g.edges.len() as u32).collect(),
    });
    let mut two = read.rules.renamed(&up).unwrap();
    two.append(read.rules.clone());
    two.append(read.rules.clone());
    two.sort(true);
    assert!(two.is_packed());
    assert_eq!(two.len(), 2 * read.rules.len());
    let v = read.rules.at(0).0;
    assert_eq!(two.find(v), read.rules.find(v));
    assert_eq!(two.find(v + 1000).map(|r| r.0), Some(v + 1000));
    // With a decoded list: decoded.
    two.append(vec![(5000, StoredRule::Mitre)].into());
    assert!(!two.is_packed());
    assert_eq!(two.find(5000).map(|r| r.1.clone()), Some(StoredRule::Mitre));
}
