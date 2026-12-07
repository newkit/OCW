//! Dumps the junctions that need a surface and have none (spec 4.8.10 I4,
//! W2b) as JSON lines, with their reason and the roads at them (points out
//! to 150 m, widths, classes, the far vertex and whether it has a surface),
//! for looking at the causes (larger clusters, narrow forks, terraces).
//!
//! ```text
//! cargo run -p ocw-worldgen --release --example plan_dump -- PKG.ocwpkg OUT.jsonl
//! ```

use std::io::Write;

use ocw_world::WorldPackage;
use ocw_world::junction::plan::SurfacePlan;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (pkg_path, out) = match &args[..] {
        [p, o, ..] => (p.clone(), o.clone()),
        _ => panic!("usage: plan_dump PKG.ocwpkg OUT.jsonl"),
    };
    let pkg = WorldPackage::from_bytes(&std::fs::read(pkg_path).expect("package")).expect("pkg");
    let g = pkg.graph.clone().expect("road graph");
    let js = ocw_worldgen::junctions::junction_set(&g);
    let plan = SurfacePlan::of(&g, &js);
    let mut f = std::io::BufWriter::new(std::fs::File::create(out).expect("out"));
    let full = g.adjacency();
    for (v, why) in &plan.without {
        let v = *v as usize;
        let c = g.vertices[v];
        let roads: Vec<serde_json::Value> = full[v]
            .iter()
            .map(|&ei| {
                let e = &g.edges[ei];
                let at_from = e.from.0 as usize == v;
                let mut pts = e.points.clone();
                if !at_from {
                    pts.reverse();
                }
                let mut walked = 0.0;
                let mut keep = vec![pts[0]];
                for w in pts.windows(2) {
                    if walked > 150.0 {
                        break;
                    }
                    walked += ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
                    keep.push(w[1]);
                }
                let mut prof = e.profile.clone();
                if !at_from {
                    prof.reverse();
                }
                prof.truncate(31);
                let far = e.other(e.vertex_id(v)).0 as usize;
                serde_json::json!({
                    "edge": ei,
                    "way": e.osm_way,
                    "class": format!("{:?}", e.class),
                    "width": e.width_m,
                    "len": e.length_m(),
                    "oneway": format!("{:?}", e.oneway),
                    "bridge": e.bridge,
                    "tunnel": e.tunnel,
                    "side_path": js.side_paths()[ei],
                    "points": keep.iter().map(|p| [(p[0] - c[0]) as f32, (p[1] - c[1]) as f32]).collect::<Vec<_>>(),
                    "profile": prof.iter().map(|h| *h as f32).collect::<Vec<_>>(),
                    "far": far,
                    "far_degree": full[far].len(),
                    "far_surface": js.patch(&g, far).is_some(),
                    "far_without": plan.without.iter().any(|w| w.0 as usize == far),
                })
            })
            .collect();
        let line = serde_json::json!({
            "vertex": v,
            "x": c[0],
            "z": c[1],
            "why": why,
            "roads": roads,
        });
        writeln!(f, "{line}").expect("write");
    }
    eprintln!(
        "{} surfaces, {} without",
        plan.surfaces.len(),
        plan.without.len()
    );
}

trait EndAt {
    fn vertex_id(&self, v: usize) -> ocw_world::graph::VertexId;
}

impl EndAt for ocw_world::graph::Edge {
    fn vertex_id(&self, v: usize) -> ocw_world::graph::VertexId {
        if self.from.0 as usize == v {
            self.from
        } else {
            self.to
        }
    }
}
