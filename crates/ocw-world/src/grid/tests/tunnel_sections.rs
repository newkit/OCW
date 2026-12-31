//! TUNL distances are measured from the start of the edge carrying them.
//! Keyed blocks keep the individual pieces when they are joined for a ride.
use super::*;
use crate::grid::assemble::{assemble, read_part_block};
use crate::grid::cut::BlockFormat;
use crate::tunnels::{Section, SectionKind, TunnelSections};

fn section(from: f64, to: f64, kind: SectionKind) -> Section {
    Section { from, to, kind }
}

fn with_tunnels() -> WorldPackage {
    use SectionKind::*;
    let mut pkg = package();
    let g = Arc::make_mut(pkg.graph.as_mut().unwrap());
    // The third edge crosses the block line after 500 m. Its gallery
    // spans the line. The first is wholly inside the first block.
    for i in [0, 2] {
        g.edges[i].tunnel = true;
    }
    pkg.look.tunnels = Some(TunnelSections {
        edges: BTreeMap::from([
            (1, vec![section(0., 1300., Bored)]),
            (
                3,
                vec![
                    section(0., 100., Open),
                    section(100., 300., Box),
                    section(300., 560., Gallery { hill_right: true }),
                    section(560., 1380., Bored),
                    section(1380., 1400., Open),
                ],
            ),
        ]),
    });
    pkg
}

#[test]
fn keyed_tunnel_stretches_travel_with_each_piece_and_assemble_in_either_order() {
    use SectionKind::*;
    let pkg = with_tunnels();
    let (zone, files) = grid_files(&pkg).unwrap();
    let files: BTreeMap<_, _> = files.into_iter().collect();
    let mut blocks: Vec<_> = zone.blocks.iter().map(|b| files[&b.path].clone()).collect();
    let mut expected = BTreeMap::new();
    for b in &blocks {
        let part = read_part_block(&zone, b).unwrap();
        let base = part.package.base();
        let mut local = BTreeMap::new();
        for e in part.graph.graph.edges.iter().filter(|e| e.tunnel) {
            let sections = if e.id.0 == 1 {
                vec![section(0., 1300., Bored)]
            } else if e.points[0][1] < 0. {
                vec![
                    section(0., 100., Open),
                    section(100., 300., Box),
                    section(300., 500., Gallery { hill_right: true }),
                ]
            } else {
                vec![
                    section(0., 60., Gallery { hill_right: true }),
                    section(60., 880., Bored),
                    section(880., 900., Open),
                ]
            };
            assert!(local.insert(e.id.0, sections).is_none());
        }
        let stored = base.look.tunnels.clone().unwrap_or_default();
        assert_eq!(stored.edges, local, "{}", part.block.name());
        expected.extend(local);
    }
    assert_eq!(expected.len(), 3);
    assert!(!expected.contains_key(&3));
    for _ in 0..2 {
        let all = assemble(&zone, &blocks).unwrap();
        let base = all.package.base();
        let tunnels = base.look.tunnels.as_ref().unwrap();
        assert_eq!(tunnels.edges, expected);
        for e in base
            .graph
            .as_ref()
            .unwrap()
            .edges
            .iter()
            .filter(|e| e.tunnel)
        {
            assert_eq!(
                TunnelSections::sections_of(Some(tunnels), e, &[]),
                expected[&e.id.0]
            );
        }
        blocks.reverse();
    }
}

#[test]
fn whole_graph_grid_keeps_the_original_tunnel_ids_and_distances() {
    let pkg = with_tunnels();
    let (zone, files) = super::files::grid_files_as(&pkg, BlockFormat::V2Whole).unwrap();
    let files: BTreeMap<_, _> = files.into_iter().collect();
    let blocks: Vec<_> = zone.blocks.iter().map(|b| files[&b.path].clone()).collect();
    let all = assemble(&zone, &blocks).unwrap();
    assert_eq!(all.package.base().look.tunnels, pkg.look.tunnels);
}
#[test]
fn keyed_layers_follow_all_pieces_but_missing_tunnel_data_stays_missing() {
    use crate::road_layers::RoadLayers;
    let mut pkg = with_tunnels();
    pkg.look.tunnels = None;
    // A normal road and an uncut one are controls for the same lookup.
    pkg.look.road_layers = Some(RoadLayers {
        edges: BTreeMap::from([(1, -2), (2, 1), (3, -1)]),
    });
    let blocks = crate::grid::cut::cut_package(&pkg).unwrap();
    let mut count = 0;
    for b in blocks {
        let p = &b.package;
        assert!(p.look.tunnels.is_none());
        for e in &p.graph.as_ref().unwrap().edges {
            let want = match e.osm_way {
                10 => -2,
                20 => 1,
                30 => -1,
                _ => 0,
            };
            assert_eq!(
                RoadLayers::of(p.look.road_layers.as_ref(), e),
                want,
                "{:?}",
                e.id
            );
            count += usize::from(want != 0);
        }
    }
    assert_eq!(count, 5);
}

#[test]
fn an_exact_cut_between_two_kinds_does_not_create_a_zero_length_section() {
    use SectionKind::*;
    let mut pkg = with_tunnels();
    let t = pkg.look.tunnels.as_mut().unwrap();
    t.edges.insert(
        3,
        vec![section(0., 500., Bored), section(500., 1400., Open)],
    );
    let mut count = 0;
    for b in crate::grid::cut::cut_package(&pkg).unwrap() {
        for e in b
            .package
            .graph
            .as_ref()
            .unwrap()
            .edges
            .iter()
            .filter(|e| e.osm_way == 30)
        {
            let want = if e.points[0][1] < 0. {
                section(0., 500., Bored)
            } else {
                section(0., 900., Open)
            };
            assert_eq!(
                b.package.look.tunnels.as_ref().unwrap().edges[&e.id.0],
                vec![want]
            );
            count += 1;
        }
    }
    assert_eq!(count, 2);
}

#[test]
fn dropping_and_reloading_a_tunnel_block_preserves_the_other_end() {
    use crate::grid::assemble::{
        assemble_with_part, drop_part_blocks, grow_part_into, read_part_block_with,
    };
    use crate::road_layers::RoadLayers;
    let mut pkg = with_tunnels();
    pkg.look.road_layers = Some(RoadLayers {
        edges: BTreeMap::from([(3, -1)]),
    });
    let (zone, files) = grid_files(&pkg).unwrap();
    let files: BTreeMap<_, _> = files.into_iter().collect();
    let blocks: Vec<_> = zone.blocks.iter().map(|b| files[&b.path].clone()).collect();
    let (all, part) = assemble_with_part(&zone, &blocks, true).unwrap();
    let (mut base, mut part) = (all.package, part.unwrap());
    let saved = base.base().look.tunnels.clone();
    let layers = base.base().look.road_layers.clone();
    assert_eq!(saved.as_ref().unwrap().edges.len(), 3);
    assert_eq!(layers.as_ref().unwrap().edges.len(), 2);
    // Browser path. Keep the piece at the start while unloading the end.
    let other = blocks
        .iter()
        .find_map(|bytes| {
            let p = read_part_block_with(&zone, bytes, false).unwrap();
            p.graph
                .graph
                .edges
                .iter()
                .any(|e| e.osm_way == 30 && e.points[0][1] >= 0.)
                .then_some(p)
        })
        .unwrap();
    assert!(
        drop_part_blocks(&mut part, &mut base, &[other.block])
            .unwrap()
            .1
    );
    let at_start = base.base().look.tunnels.as_ref().unwrap();
    assert_eq!(at_start.edges.len(), 2);
    assert!(at_start.edges.contains_key(&1));
    let live = base.base().look.road_layers.as_ref().unwrap();
    assert_eq!(live.edges.len(), 1);
    assert!(
        at_start
            .edges
            .contains_key(live.edges.keys().next().unwrap())
    );
    assert!(grow_part_into(&mut part, &mut base, vec![other]).unwrap().1);
    assert_eq!(base.base().look.tunnels, saved);
    assert_eq!(base.base().look.road_layers, layers);
}

#[test]
fn incomplete_pieces_leave_the_floor_to_the_terrain_fallback() {
    use SectionKind::*;
    // A region built in parts can have samples for only one end.
    // Even an empty entry would tell the app this piece has a drawn road.
    for (spans, complete) in [
        (vec![section(0., 400., Bored)], [false, false]),
        (vec![section(0., 800., Open)], [true, false]),
        (vec![section(510., 1400., Box)], [false, false]),
        (vec![section(260., 1400., Open)], [false, true]),
        (
            vec![section(0., 700., Open), section(710., 1400., Bored)],
            [true, false],
        ),
    ] {
        let mut pkg = with_tunnels();
        pkg.look
            .tunnels
            .as_mut()
            .unwrap()
            .edges
            .insert(3, spans.clone());
        let mut seen = [false; 2];
        for b in crate::grid::cut::cut_package(&pkg).unwrap() {
            for e in b
                .package
                .graph
                .as_ref()
                .unwrap()
                .edges
                .iter()
                .filter(|e| e.osm_way == 30)
            {
                let k = usize::from(e.points[0][1] >= 0.);
                seen[k] = true;
                let has = b
                    .package
                    .look
                    .tunnels
                    .as_ref()
                    .is_some_and(|t| t.edges.contains_key(&e.id.0));
                assert_eq!(has, complete[k], "piece {k} of {spans:?}");
            }
        }
        assert_eq!(seen, [true, true]);
    }
}

#[test]
fn a_section_boundary_rounded_to_the_cut_does_not_add_a_portal() {
    use SectionKind::*;
    // One TUNL rounds the cut down, the other up. A microscopic
    // extra bore would grow a full collar at the new edge's end.
    for cut in [500.00001_f64, 500.00002] {
        let mut pkg = with_tunnels();
        let g = Arc::make_mut(pkg.graph.as_mut().unwrap());
        g.vertices[1][1] = -cut;
        g.edges[0].points[1][1] = -cut;
        g.edges[1].points[0][1] = -cut;
        g.edges[2] = edge(3, 1, 3, vec![g.vertices[1], g.vertices[3]]);
        g.edges[2].tunnel = true;
        pkg.junctions = None;
        let rounded = f64::from(cut as f32);
        pkg.look.tunnels.as_mut().unwrap().edges.insert(
            3,
            vec![
                section(0., rounded, Bored),
                section(rounded, f64::from((cut + 900.) as f32), Open),
            ],
        );
        let (zone, files) = grid_files(&pkg).unwrap();
        let files: BTreeMap<_, _> = files.into_iter().collect();
        let mut count = 0;
        for b in &zone.blocks {
            let p = read_part_block(&zone, &files[&b.path]).unwrap();
            let t = p.package.base().look.tunnels.as_ref();
            for e in p.graph.graph.edges.iter().filter(|e| e.osm_way == 30) {
                let want = if e.points[0][1] < -1. {
                    section(0., rounded, Bored)
                } else {
                    section(0., 900., Open)
                };
                assert_eq!(t.unwrap().edges[&e.id.0], vec![want], "cut {cut}");
                count += 1;
            }
        }
        assert_eq!(count, 2);
    }
}

#[test]
fn an_edge_returning_to_the_same_block_keeps_the_right_sections_per_visit() {
    use crate::road_layers::RoadLayers;
    use SectionKind::*;
    let mut pkg = with_tunnels();
    let g = Arc::make_mut(pkg.graph.as_mut().unwrap());
    // Four pieces of 500, 640, 240 and 980 m, in just two blocks.
    g.edges[2] = edge(
        3,
        1,
        3,
        vec![
            g.vertices[1],
            [-500., 300.],
            [-460., 300.],
            [-460., -100.],
            [-420., -100.],
            [-420., 900.],
            g.vertices[3],
        ],
    );
    g.edges[2].tunnel = true;
    pkg.junctions = None;
    let gallery = Gallery { hill_right: false };
    let t = &mut pkg.look.tunnels.as_mut().unwrap().edges;
    t.insert(
        3,
        vec![
            section(0., 560., Bored),
            section(560., 1390., gallery),
            section(1390., 2360., Open),
        ],
    );
    t.insert(99, vec![section(0., 45., Bored)]);
    pkg.look.road_layers = Some(RoadLayers {
        edges: BTreeMap::from([(3, -1), (99, -2)]),
    });
    let (zone, files) = grid_files(&pkg).unwrap();
    let files: BTreeMap<_, _> = files.into_iter().collect();
    let mut lengths = Vec::new();
    for b in &zone.blocks {
        let p = read_part_block(&zone, &files[&b.path]).unwrap();
        let base = p.package.base();
        let tunnels = base.look.tunnels.clone().unwrap_or_default();
        let layers = base.look.road_layers.clone().unwrap_or_default();
        assert!(!tunnels.edges.contains_key(&99));
        assert!(!layers.edges.contains_key(&99));
        let mut visits = 0;
        for e in p.graph.graph.edges.iter().filter(|e| e.osm_way == 30) {
            let len = e.length_m().round() as u32;
            let want = match len {
                500 => vec![section(0., 500., Bored)],
                640 => vec![section(0., 60., Bored), section(60., 640., gallery)],
                240 => vec![section(0., 240., gallery)],
                980 => vec![section(0., 10., gallery), section(10., 980., Open)],
                _ => panic!("unexpected tunnel length {len}"),
            };
            assert_eq!(tunnels.edges[&e.id.0], want);
            assert_eq!(layers.edges[&e.id.0], -1);
            visits += 1;
            lengths.push(len);
        }
        assert!(visits == 0 || visits == 2);
    }
    lengths.sort_unstable();
    assert_eq!(lengths, [240, 500, 640, 980]);
}
