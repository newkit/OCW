//! The grade-separated crossings of built packages side by side (spec
//! 4.8.10 W2b (4)): `OCW_CLEARANCE_DUMP=BEFORE.ocwpkg;AFTER.ocwpkg` prints
//! every crossing with an upper road – the two roads' classes, their
//! separation in each package, what the clearance asks with the lower
//! way's headroom of the last package (Q8 (c)) and how far the lower way's
//! height moved from the first package to the last (skipped without).

use ocw_world::WorldPackage;
use ocw_worldgen::clearance::{of_package, required_m};
use ocw_worldgen::plan_check::plan_crossings;

#[test]
fn dump_clearances() {
    let Ok(spec) = std::env::var("OCW_CLEARANCE_DUMP") else {
        return;
    };
    let pkgs: Vec<WorldPackage> = spec
        .split(';')
        .map(|p| WorldPackage::from_bytes(&std::fs::read(p).expect("package")).expect("package"))
        .collect();
    let g0 = pkgs[0].graph.as_ref().expect("graph");
    let last = pkgs.last().expect("a package");
    let gl = last.graph.as_ref().expect("graph");
    let headroom = of_package(gl, last.traffic.as_deref());
    for c in plan_crossings(g0) {
        let Some(u) = c.upper else { continue };
        let (up, low) = if c.edges[0].0 == u {
            (c.edges[0], c.edges[1])
        } else {
            (c.edges[1], c.edges[0])
        };
        let seps: Vec<String> = pkgs
            .iter()
            .map(|p| {
                let g = p.graph.as_ref().expect("graph");
                match (
                    g.edges[up.0].height_at(up.1),
                    g.edges[low.0].height_at(low.1),
                ) {
                    (Some(a), Some(b)) => format!("{:.2} (upper {a:.2}, lower {b:.2})", a - b),
                    _ => "-".into(),
                }
            })
            .collect();
        let lower_moved = match (
            g0.edges[low.0].height_at(low.1),
            gl.edges[low.0].height_at(low.1),
        ) {
            (Some(a), Some(b)) => format!("{:+.2}", b - a),
            _ => "-".into(),
        };
        println!(
            "crossing at {:.1},{:.1} {:?}: upper {:?} w{} over {:?} w{} (tunnel {}), headroom {:.2}, needs {:.2}, lower moved {}: {}",
            c.at[0],
            c.at[1],
            c.separation,
            g0.edges[up.0].class,
            g0.edges[up.0].osm_way,
            g0.edges[low.0].class,
            g0.edges[low.0].osm_way,
            g0.edges[low.0].tunnel,
            headroom[low.0],
            required_m(gl, u, headroom[low.0]),
            lower_moved,
            seps.join(" → ")
        );
    }
}
