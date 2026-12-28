//! What the tick, broadcast and client-view benches share (realism plan
//! T4b; `make bench-tick`): a fixed road network with junctions and the
//! numbers they report. Pure and deterministic.

use crate::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};

/// A grid of `n` × `n` junctions `spacing_m` apart, its roads winding
/// (a point about every 10 m, each road its own wave): free-ride paths
/// through it cross a junction every `spacing_m`, so they are as long and
/// as cut up as on a real network. The same graph on every machine.
pub fn grid(n: u32, spacing_m: f64) -> RoadGraph {
    let vertices: Vec<[f64; 2]> = (0..n * n)
        .map(|i| [f64::from(i % n) * spacing_m, f64::from(i / n) * spacing_m])
        .collect();
    let mut edges = Vec::new();
    for row in 0..n {
        for col in 0..n {
            let a = row * n + col;
            let east = (col + 1 < n).then(|| a + 1);
            let south = (row + 1 < n).then(|| a + n);
            for b in [east, south].into_iter().flatten() {
                let k = edges.len() as u64;
                let (p, q) = (vertices[a as usize], vertices[b as usize]);
                let (dx, dz) = ((q[0] - p[0]) / spacing_m, (q[1] - p[1]) / spacing_m);
                let amplitude = 3.0 + (k % 5) as f64 * 2.0;
                let waves = 1.0 + (k % 3) as f64;
                let steps = (spacing_m / 10.0).round().max(1.0) as u32;
                let points = (0..=steps)
                    .map(|s| {
                        let t = f64::from(s) / f64::from(steps);
                        // No offset at either end: the roads meet.
                        let w = amplitude
                            * (std::f64::consts::PI * t).sin()
                            * (std::f64::consts::PI * waves * t).sin();
                        [
                            p[0] + (q[0] - p[0]) * t - dz * w,
                            p[1] + (q[1] - p[1]) * t + dx * w,
                        ]
                    })
                    .collect();
                edges.push(Edge {
                    id: EdgeId(9000 + k),
                    from: VertexId(a),
                    to: VertexId(b),
                    points,
                    class: RoadClass::Tertiary,
                    name: Some(format!("Road {k}")),
                    width_m: 6.0,
                    bridge: false,
                    tunnel: false,
                    dead_end_m: None,
                    boundary: false,
                    oneway: Oneway::No,
                    bike: Default::default(),
                    osm_way: k as i64,
                    profile: Vec::new(),
                });
            }
        }
    }
    RoadGraph {
        vertices,
        edges,
        boundary_vertices: Default::default(),
    }
}

/// The median and the 95th percentile (nearest rank) of `samples` (µs).
pub fn median_p95(samples: &[f64]) -> (f64, f64) {
    let mut s = samples.to_vec();
    s.sort_by(f64::total_cmp);
    let at = |p: f64| match s.len() {
        0 => 0.0,
        n => s[((p * n as f64).ceil() as usize).clamp(1, n) - 1],
    };
    (at(0.5), at(0.95))
}

/// One measurement as a line `scripts/bench_summary.py` collects from the
/// test output: `BENCH {json}`. `extra`: more numbers by name.
pub fn report_line(
    bench: &str,
    case: &str,
    riders: u32,
    connections: u32,
    samples_us: &[f64],
    extra: &[(&str, f64)],
) -> String {
    let (median, p95) = median_p95(samples_us);
    let mut line = format!(
        "BENCH {{\"bench\":\"{bench}\",\"case\":\"{case}\",\"riders\":{riders},\
         \"connections\":{connections},\"samples\":{},\"median_us\":{median:.2},\
         \"p95_us\":{p95:.2},\"per_rider_us\":{:.3}",
        samples_us.len(),
        median / f64::from(riders.max(1)),
    );
    for (name, v) in extra {
        line.push_str(&format!(",\"{name}\":{v:.3}"));
    }
    line.push('}');
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_meets_at_its_junctions_and_is_the_same_every_time() {
        let g = grid(4, 200.0);
        assert_eq!(g.vertices.len(), 16);
        assert_eq!(g.edges.len(), 24);
        assert_eq!(g.edges, grid(4, 200.0).edges);
        for e in &g.edges {
            let close = |p: &[f64; 2], v: VertexId| {
                let v = g.vertices[v.0 as usize];
                (p[0] - v[0]).hypot(p[1] - v[1]) < 1e-6
            };
            assert!(close(&e.points[0], e.from));
            assert!(close(&e.points[e.points.len() - 1], e.to));
        }
        let net = crate::RoadNetwork::new(g);
        assert_eq!(net.graph().edges.len(), 24);
    }

    #[test]
    fn median_and_p95_take_the_nearest_rank() {
        let s: Vec<f64> = (1..=100).rev().map(f64::from).collect();
        assert_eq!(median_p95(&s), (50.0, 95.0));
        assert_eq!(median_p95(&[7.0]), (7.0, 7.0));
        assert_eq!(median_p95(&[]), (0.0, 0.0));
        let line = report_line("tick", "all", 50, 1, &s, &[("bytes", 2.0)]);
        assert!(line.starts_with("BENCH {\"bench\":\"tick\""), "{line}");
        assert!(
            line.ends_with("\"per_rider_us\":1.000,\"bytes\":2.000}"),
            "{line}"
        );
    }
}
