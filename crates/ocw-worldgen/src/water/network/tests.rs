use crate::areas::{Relation, Role};
use crate::osm::Way;

use super::*;

fn tags(pairs: &[(&str, &str)]) -> Tags {
    pairs.iter().map(|&(k, v)| (k.into(), v.into())).collect()
}

fn fixture() -> (Projection, AreaData) {
    let proj = Projection::local(48., 8.);
    let mut data = AreaData::default();
    for (id, x, z) in [
        (1, 0., 0.),
        (2, 5., 0.),
        (3, 10., 0.),
        (4, 15., 0.),
        (5, 20., 0.),
        (6, 5., 5.),
        (7, 5., -4.),
        (8, 5., 4.),
        (9, 40., 0.),
        (10, 50., 0.),
        (15, 12.5, 0.),
        (11, 20., -10.),
        (12, 40., -10.),
        (13, 40., 10.),
        (14, 20., 10.),
        (21, 28., -2.),
        (22, 32., -2.),
        (23, 32., 2.),
        (24, 28., 2.),
    ] {
        data.nodes.insert(id, proj.unproject([x, z]));
    }
    let mut way = |id, nodes: &[i64], pairs: &[(&str, &str)]| {
        data.ways.insert(
            id,
            Way {
                id,
                nodes: nodes.into(),
                tags: tags(pairs),
            },
        );
    };
    way(
        100,
        &[1, 2, 3],
        &[("waterway", "stream"), ("width", "3.5 m")],
    );
    way(
        101,
        &[6, 2],
        &[("waterway", "stream"), ("seasonal", "winter")],
    );
    way(
        102,
        &[3, 15, 4],
        &[
            ("waterway", "stream"),
            ("tunnel", "culvert"),
            ("layer", "-1"),
        ],
    );
    way(103, &[4, 5], &[("waterway", "stream")]);
    way(
        104,
        &[7, 8],
        &[("waterway", "canal"), ("bridge", "yes"), ("layer", "1")],
    );
    way(
        105,
        &[9, 10],
        &[("waterway", "stream"), ("intermittent", "no")],
    );
    way(110, &[5, 11, 12, 9, 13, 14, 5], &[]);
    way(120, &[21, 22, 23, 24, 21], &[]);
    data.relations.push(Relation {
        id: 700,
        tags: tags(&[("natural", "water"), ("water", "pond")]),
        members: vec![(110, Role::Outer), (120, Role::Inner)],
    });
    (proj, data)
}

#[test]
fn shared_nodes_link_visible_and_hidden_water_but_not_an_overpass() {
    let (proj, data) = fixture();
    let net = Network::from_areas(&data, &[(9, Control::Weir)].into(), &proj);
    let at = &net.nodes[&2];
    assert_eq!(at.incoming, [100, 101]);
    assert_eq!(at.outgoing, [100]);
    assert!(at.anchored() && !at.ambiguous());
    assert_eq!(net.channels[&100].width_m, 3.5);
    assert!(net.channels[&100].measured_width);
    assert!(!net.channels[&101].measured_width && !net.channels[&101].intermittent);
    assert_eq!(net.channels[&101].seasonal.as_deref(), Some("winter"));
    assert_eq!(net.nodes[&3].outgoing, [102]);
    assert!(net.channels[&102].covered);
    assert_eq!(net.channels[&102].layer, -1);
    assert!(!net.nodes[&15].anchored());
    assert_eq!(net.nodes[&4].control, Some(Control::Portal));
    assert_eq!(net.nodes[&4].outgoing, [103]);
    assert_eq!(net.channels[&104].layer, 1);
    assert_eq!(net.channels[&104].kind, "canal");
    assert!(net.channels[&104].engineered);
    assert_eq!(net.nodes[&7].control, Some(Control::Crossing));
    assert_eq!(net.nodes[&9].control, Some(Control::Weir));
    assert!(!net.channels[&105].intermittent);
    assert_eq!(crate::landuse::waterway_width(&data.ways[&102].tags), None);
    let pond = &net.basins[0];
    assert_eq!(
        (pond.id, pond.outer_count, pond.shape.rings.len()),
        (-700, 1, 2)
    );
    assert!(pond.contains([24., 0.]) && !pond.contains([30., 0.]));
    assert!(!pond.flowing);
    assert_eq!(pond.connections, [5, 9]);
    assert_eq!(net.nodes[&5].control, Some(Control::Shore));
    for id in [5, 9] {
        assert!(pond.shape.rings[0].contains(&net.nodes[&id].point));
    }
}

#[test]
fn pbf_keeps_controls_on_both_kinds_of_node_and_only_near_the_build() {
    use crate::osm::tests::pbf;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.osm.pbf");
    std::fs::write(&path, pbf::file(&[pbf::waterway()])).unwrap();
    let (full, controls) = AreaData::read_water_pbf(&path).unwrap();
    let standard = AreaData::read_pbf(&path).unwrap();
    assert_eq!(full.nodes, standard.nodes);
    assert_eq!(full.ways, standard.ways);
    assert_eq!(
        controls,
        [(21, Control::Weir), (22, Control::Crossing)].into()
    );
    let files = [path];
    let near = AreaData::read_water_pbfs_near(&files, (47.9, 7.9, 48.1, 8.1)).unwrap();
    assert_eq!(near.0.nodes, full.nodes);
    assert_eq!(near.0.ways, full.ways);
    assert_eq!(near.1, controls);
    let network = Network::from_areas(&near.0, &near.1, &Projection::local(48., 8.));
    assert_eq!(network.channels[&42].seasonal.as_deref(), Some("winter"));
    let far = AreaData::read_water_pbfs_near(&files, (49., 9., 50., 10.)).unwrap();
    assert!(far.0.ways.is_empty() && far.1.is_empty());
}

#[test]
fn opposed_ends_are_flagged_and_control_priority_is_stable() {
    let (proj, mut data) = fixture();
    data.ways.get_mut(&102).unwrap().nodes.reverse();
    let net = Network::from_areas(&data, &Controls::new(), &proj);
    assert!(net.nodes[&3].ambiguous() && net.nodes[&4].ambiguous());
    let mut t = [("waterway", "waterfall"), ("ford", "yes")];
    for _ in 0..2 {
        assert_eq!(Control::from_tags(t.into_iter()), Some(Control::Waterfall));
        t.reverse();
    }
    assert_eq!(Control::from_tags([("name", "Dam")].into_iter()), None);
    assert!(
        ["seasonal", "intermittent", "embankment", "tidal", "barrier"]
            .iter()
            .all(|key| crate::areas::kept_key(key))
    );
}
