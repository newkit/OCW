use super::super::fixture::{FROM, LEVEL, Shape, TUNNEL, crossed, world};
use super::*;
use crate::package::WorldPackage;

fn of(pkg: &WorldPackage) -> Vec<Bare> {
    let g = pkg.graph.as_deref().unwrap();
    let e = &g.edges[TUNNEL];
    let ground = |x: f64, z: f64| pkg.surface_height(x, z);
    let samples = super::super::probe(e, &ground);
    let sections = &pkg.look.tunnels.as_ref().unwrap().edges[&e.id.0];
    bare(&samples, sections, &Crossings::new(g, None))
}

#[test]
fn a_road_over_the_bare_end_of_a_tube_is_found() {
    let s = Shape::default();
    // The slope over the portal alone is every tunnel's.
    assert_eq!(of(&world(&s)), []);
    let found = of(&crossed(&s, FROM + 1.0, LEVEL + 7.0));
    let [b] = &found[..] else {
        panic!("{found:?}");
    };
    // (The tunnel's way begins 20 m before its roof.)
    assert!((19.0..22.0).contains(&b.from), "{b:?}");
    assert!((21.0..26.0).contains(&b.to), "{b:?}");
    assert!((0.5..3.0).contains(&b.by_m), "{b:?}");
    // High over it on a bridge, or where the hill covers the tube.
    assert_eq!(of(&crossed(&s, FROM + 1.0, LEVEL + 14.0)), []);
    assert_eq!(of(&crossed(&s, FROM + 40.0, LEVEL + 8.0)), []);
}
