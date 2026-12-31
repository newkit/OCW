//! Paired lanes must not move unrelated streets, held samples or the
//! far end of an approach when the local adjustment runs.
use super::*;
use crate::junction_heights::Level;
use ocw_world::junction::fixtures::{Road, graph};

fn example() -> (RoadGraph, Vec<Level>, Vec<Vec<f64>>) {
    let v = [
        [-280., 0.],
        [0., 0.],
        [100., 0.],
        [380., 0.],
        [-280., 4.],
        [0., 4.],
        [100., 4.],
        [380., 4.],
        [-260., 90.],
        [375., 90.],
    ];
    let class = RoadClass::Primary;
    let mut g = graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, class, 7.5, |_| 12.),
            Road::straight(&v, 1, 2, class, 7.5, |_| 12.),
            Road::straight(&v, 2, 3, class, 7.5, |_| 12.),
            Road::straight(&v, 5, 4, class, 7.5, |_| 13.6),
            Road::straight(&v, 6, 5, class, 7.5, |_| 13.6),
            Road::straight(&v, 7, 6, class, 7.5, |_| 13.6),
            Road::straight(&v, 8, 9, class, 7.5, |s| 11. + (s / 13.).sin()),
        ],
    );
    for e in [1, 4] {
        g.edges[e].tunnel = true;
    }
    let levels = (0..=20)
        .map(|k| Level {
            a: (1, k as f64 * 5.),
            b: (4, 100. - k as f64 * 5.),
            over: false,
        })
        .collect();
    let base = g.edges.iter().map(|e| e.profile.clone()).collect();
    (g, levels, base)
}

fn check(
    g: &RoadGraph,
    levels: &[Level],
    base: &[Vec<f64>],
    held: &[usize],
    partial: bool,
    threads: usize,
) -> (Solved, Stats) {
    let inputs = Inputs {
        levels,
        base: Some(base),
        ..Default::default()
    };
    let m = model(g, &inputs).unwrap();
    let mut vs = vec![None; g.vertices.len()];
    let mut ps = vec![Vec::new(); g.edges.len()];
    for &i in held {
        let e = &g.edges[i];
        vs[e.from.0 as usize] = Some(e.profile[0]);
        vs[e.to.0 as usize] = e.profile.last().copied();
        ps[i].clone_from(&e.profile);
    }
    if partial {
        for (i, j) in [(0, 46), (1, 4), (3, 1)] {
            ps[i] = vec![f64::NAN; m.n(i)];
            ps[i][j] = g.edges[i].profile[j] + 0.01;
        }
    }
    let st = State::held(&m, vs, ps, Vec::new());
    let mut stats = Stats::default();
    let opt = Options {
        threads,
        ..Default::default()
    };
    (solve_from(&m, &opt, st, &mut stats), stats)
}

#[test]
fn the_two_tubes_and_their_approaches_are_the_entire_window() {
    let (g, rows, base) = example();
    let (old, _) = check(&g, &[], &base, &[], false, 1);
    let (new, stats) = check(&g, &rows, &base, &[], false, 1);
    assert!((new.interior[1][10] - new.interior[4][10]).abs() < 0.1);
    assert_eq!(new.interior[6], old.interior[6]);
    for v in [0, 3, 4, 7, 8, 9] {
        assert_eq!(new.vertex[v], old.vertex[v]);
    }
    for i in [0, 2, 3, 5] {
        let n = old.interior[i].len();
        for j in 0..n {
            let d = if i == 0 || i == 5 { n - 1 - j } else { j };
            if d >= 40 {
                assert_eq!(old.interior[i][j], new.interior[i][j]);
            }
        }
    }
    let (parallel, s) = check(&g, &rows, &base, &[], false, 4);
    assert_eq!(new.vertex, parallel.vertex);
    assert_eq!(new.interior, parallel.interior);
    assert_eq!(stats.violated, s.violated);
    assert_eq!(stats.main_over_cap, s.main_over_cap);
}

#[test]
fn held_tunnels_do_not_change_the_approach_bounds() {
    let (g, rows, mut base) = example();
    // A neighbouring road has a different stored base. Even a level
    // whose two edges are fixed must not impose its caps there.
    base[0][10..40].fill(17.);
    let (old, _) = check(&g, &[], &base, &[1, 4], false, 1);
    let (new, _) = check(&g, &rows, &base, &[1, 4], false, 1);
    assert_eq!(old.interior[0], new.interior[0]);
}

#[test]
fn a_fixed_lane_and_held_samples_in_an_open_edge_stay_fixed() {
    let (g, mut rows, base) = example();
    let (a, _) = check(&g, &rows, &base, &[1], false, 1);
    for l in &mut rows {
        std::mem::swap(&mut l.a, &mut l.b);
    }
    let (b, _) = check(&g, &rows, &base, &[1], false, 1);
    assert_eq!(a.interior[1], g.edges[1].profile);
    assert_eq!(a.interior, b.interior);
    assert!((a.interior[1][10] - a.interior[4][10]).abs() < 0.1);
    let (held, _) = check(&g, &rows, &base, &[], true, 1);
    for (i, j) in [(0, 46), (1, 4), (3, 1)] {
        assert!((held.interior[i][j] - g.edges[i].profile[j] - 0.01).abs() < 0.0001);
    }
}

#[test]
fn a_shared_mouth_cannot_move_a_second_structure_or_split_a_zero_length_link() {
    for kind in ["bridge", "tunnel", "point"] {
        let (mut g, rows, mut base) = example();
        match kind {
            "tunnel" => g.edges[0].tunnel = true,
            "bridge" => g.edges[0].bridge = true,
            _ => {
                g.vertices[0] = g.vertices[1];
                g.edges[0].points = vec![g.vertices[1]; 2];
                g.edges[0].profile.truncate(1);
                base[0].truncate(1);
            }
        }
        let (a, _) = check(&g, &[], &base, &[], false, 1);
        let (b, _) = check(&g, &rows, &base, &[], false, 1);
        assert_eq!(a.vertex[1], b.vertex[1], "{kind}");
        assert_eq!(a.interior[0], b.interior[0], "{kind}");
    }
}

// Duplicate the crossing far enough away for two independent solve
// blocks even with the ordinary context ring.
#[test]
fn separated_tunnel_windows_run_on_the_parallel_schedule() {
    let (mut g, mut levels, mut base) = example();
    let nv = g.vertices.len() as u32;
    let ne = g.edges.len();
    let shift = |[x, z]: [f64; 2]| [x + 40_000., z];
    g.vertices.extend(g.vertices.clone().into_iter().map(shift));
    for mut e in g.edges.clone() {
        e.from.0 += nv;
        e.to.0 += nv;
        e.osm_way += ne as i64;
        e.id.0 += ne as u64;
        e.points = e.points.into_iter().map(shift).collect();
        g.edges.push(e);
    }
    for mut l in levels.clone() {
        l.a.0 += ne;
        l.b.0 += ne;
        levels.push(l);
    }
    base.extend_from_within(..);
    let inputs = Inputs {
        levels: &levels,
        base: Some(&base),
        ..Default::default()
    };
    let m = model(&g, &inputs).unwrap();
    let run = |threads| {
        let mut stats = Stats::default();
        let st = State::new(g.vertices.len(), 0, g.edges.len());
        let (solved, trace) = solve_traced(
            &m,
            &Options {
                threads,
                ..Default::default()
            },
            st,
            &mut stats,
        );
        (solved, trace, stats)
    };
    let (a, t, stats) = run(1);
    assert!(t.is_none());
    let (b, t, s) = run(4);
    let trace = t.expect("two independent blocks");
    assert_eq!(trace.keys.len(), 4);
    assert_eq!(trace.keys[..2], trace.keys[2..]);
    assert_eq!(trace.events.len(), 8);
    assert_eq!(a.interior, b.interior);
    assert_eq!(a.vertex, b.vertex);
    assert_eq!(stats.violated, s.violated);
    assert_eq!(stats.main_over_cap, s.main_over_cap);
    assert_eq!(stats.blocks.len(), 4);
}

#[test]
fn residuals_on_the_movable_lane_are_reported_in_both_orders() {
    let (g, mut rows, base) = example();
    // Fix the first lane and both approaches to the second one. Its
    // endpoints cannot move, so the step cannot be levelled away.
    let (_, a) = check(&g, &rows, &base, &[1, 3, 5], false, 1);
    for l in &mut rows {
        std::mem::swap(&mut l.a, &mut l.b);
    }
    let (_, b) = check(&g, &rows, &base, &[1, 3, 5], false, 1);
    let (an, amax) = a.violated["level"];
    let (bn, bmax) = b.violated["level"];
    assert_eq!(an, bn);
    assert!(an > 0 && amax > 1.0 && (amax - bmax).abs() < 0.0001);
}
