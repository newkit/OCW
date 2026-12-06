//! The joint height solve on a synthetic network of the Black Forest
//! north's size (spec 4.8.10 W3: about 14,700 km of road, 3 M samples), in
//! 16 km graph blocks with a 1 km ring: time per block and in all, and the
//! determinism hash of the result.
//!
//! `cargo run --release -p ocw-worldgen --example surface_solve_bench [COLS ROWS]`

use ocw_worldgen::surface_solve::{self, Inputs, Options, synthetic};

fn main() {
    let args: Vec<usize> = std::env::args()
        .skip(1)
        .filter_map(|a| a.parse().ok())
        .collect();
    let (cols, rows) = match args[..] {
        [c, r, ..] => (c, r),
        _ => (205, 205),
    };
    let t = std::time::Instant::now();
    let (mut g, plan) = synthetic::network(cols, rows, 200.0, 2026);
    let km: f64 = g.edges.iter().map(|e| e.length_m()).sum::<f64>() / 1000.0;
    println!(
        "network: {cols} × {rows} vertices, {} roads, {km:.0} km, {} samples, {} junction surfaces ({:.1} s)",
        g.edges.len(),
        g.edges.iter().map(|e| e.profile.len()).sum::<usize>(),
        plan.junctions.len(),
        t.elapsed().as_secs_f64()
    );
    let st = surface_solve::surface_solve(
        &mut g,
        &Inputs {
            plan: Some(&plan),
            ..Default::default()
        },
        &Options::default(),
    );
    println!("{}", st.summary());
    for b in &st.blocks {
        println!(
            "  block {:?}: {} own + {} context roads, {} unknowns, {} rows, L {} non-zeros, {} iterations ({} factorisations){}, {:.2} s",
            b.block,
            b.own_edges,
            b.context_edges,
            b.unknowns,
            b.rows,
            b.nnz_l,
            b.iterations,
            b.factorisations,
            if b.solved { "" } else { " – iteration limit" },
            b.seconds
        );
    }
    println!("hash {:016x}", synthetic::profile_hash(&g));
}
