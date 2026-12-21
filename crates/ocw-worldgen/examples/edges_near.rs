//! The road edges of a package near a point, with their OSM way, class,
//! bridge / tunnel / layer flags, ends and heights along them, and the
//! crossings without a shared vertex there with both surfaces' heights
//! (spec 4.8.10 B3 working tool: why two roads lie at one height).
//!
//! ```text
//! cargo run -p ocw-worldgen --release --example edges_near -- PKG.ocwpkg X,Z [R]
//! ```

use ocw_world::WorldPackage;
use ocw_world::junction::plan::crossings;
use ocw_world::road_layers::RoadLayers;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let pkg = WorldPackage::from_bytes(&std::fs::read(&args[0]).expect("package")).expect("pkg");
    let p: Vec<f64> = args[1]
        .split(',')
        .map(|t| t.parse().expect("x,z"))
        .collect();
    let r: f64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(40.0);
    let g = pkg.graph.clone().expect("graph");
    let layers = pkg.look.road_layers.as_ref();
    let near = |q: [f64; 2]| ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt() < r;
    for (i, e) in g.edges.iter().enumerate() {
        if !e.points.iter().any(|q| near(*q)) {
            continue;
        }
        println!(
            "edge {i} way {} {:?} {:.1} m{}{} layer {} v{}->v{} len {:.1}",
            e.osm_way,
            e.class,
            e.width_m,
            if e.bridge { " bridge" } else { "" },
            if e.tunnel { " tunnel" } else { "" },
            RoadLayers::of(layers, e),
            e.from.0,
            e.to.0,
            e.length_m()
        );
        if std::env::var("PROFILES").is_ok_and(|v| v == "1") {
            let line: Vec<String> = e.profile.iter().map(|h| format!("{h:.2}")).collect();
            println!("   profile: {}", line.join(" "));
        }
        let mut s = 0.0;
        for (k, q) in e.points.iter().enumerate() {
            if k > 0 {
                let d = &e.points[k - 1];
                s += ((q[0] - d[0]).powi(2) + (q[1] - d[1]).powi(2)).sqrt();
            }
            if near(*q) || k == 0 || k + 1 == e.points.len() {
                println!(
                    "   {s:7.1} m  x {:8.1} z {:8.1}  h {:.2}",
                    q[0],
                    q[1],
                    e.height_at(s).unwrap_or(f64::NAN)
                );
            }
        }
    }
    let cs = crossings(&g, |e| RoadLayers::of(layers, &g.edges[e]));
    for c in cs.iter().filter(|c| near(c.at)) {
        let [(a, sa), (b, sb)] = c.edges;
        println!(
            "crossing x {:.1} z {:.1}: way {} ({:.2}) / way {} ({:.2}) {:?} upper {:?}",
            c.at[0],
            c.at[1],
            g.edges[a].osm_way,
            g.edges[a].height_at(sa).unwrap_or(f64::NAN),
            g.edges[b].osm_way,
            g.edges[b].height_at(sb).unwrap_or(f64::NAN),
            c.separation,
            c.upper.map(|u| g.edges[u].osm_way)
        );
    }
}
