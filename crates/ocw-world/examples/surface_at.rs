//! Which surface a rider is on at metres of an edge: the place's, the
//! junction's, the strip's (temporary probe).
use ocw_world::RoadNetwork;
use ocw_world::package::WorldPackage;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let pkg = WorldPackage::from_bytes(&std::fs::read(&a[0]).unwrap()).unwrap();
    let net = RoadNetwork::new(pkg.graph.clone().unwrap()).with_package_junctions(&pkg);
    let (g, js) = (net.graph(), net.junctions());
    for q in &a[1..] {
        let v: Vec<f64> = q.split(',').map(|x| x.parse().unwrap()).collect();
        let (e, s0, s1) = (v[0] as usize, v[1], v[2]);
        println!("== {e} {:?} {:?} w{}", g.edges[e].class, g.edges[e].name, g.edges[e].osm_way);
        let mut seen = std::collections::BTreeSet::new();
        let mut s = s0;
        while s <= s1 {
            let c = net.geometry(e).point_at(s);
            let p = [c[0], c[2]];
            let pl = js.place_height(g, e, s, p);
            let jd = js.drawn_height(g, e, s, p);
            println!(
                "{s:.1} {:.1},{:.1} own {:.2} ridden {:.2} place {pl:.2?} junction {jd:.2?} over {:?}",
                p[0], p[1], c[1], net.surface_height(e, s, p),
                net.over_stretches(e).iter().filter(|x| x.range()[0] <= s && s <= x.range()[1]).collect::<Vec<_>>()
            );
            for (i, a, b) in js.places_along(e) {
                if a <= s && s <= b { seen.insert(i); }
            }
            s += 0.5;
        }
        for i in seen {
            let p = js.stored_place(i).unwrap();
            let h = p.heights.iter().fold((f32::MAX, f32::MIN), |m, h| (m.0.min(*h), m.1.max(*h)));
            println!("place {i} arms {} heights {h:?} surfaces {:?}", p.arms, p.surfaces);
            for m in &p.members {
                let x = &g.edges[m.edge as usize];
                let y = |s: f32| net.geometry(m.edge as usize).point_at(f64::from(s))[1];
                println!("  member {} {:?} {:?} br {} tu {} {:.1}..{:.1} of {:.1} h {:.2}..{:.2} open {:?}", m.edge, x.class, x.name, x.bridge, x.tunnel, m.s0, m.s1, x.length_m(), y(m.s0), y(m.s1), m.open);
            }
        }
    }
}
