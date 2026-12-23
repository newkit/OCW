//! Checks the bridges' meshes and texture coordinates (spec 4.8.6 *Texture
//! coordinates*) over the bridges of built worlds: one unit = 1 m, level
//! courses, no jumps, never more triangles than separate boxes, and the
//! memory before and after.
//!
//! ```text
//! cargo run --release -p ocw-world --example bridge-uv -- [NAME=DIR …]
//! ```
//!
//! DIR is a folder of tile files (a grid version's `tiles/`) or one of
//! them. The made-up bridges are always checked and their checksum printed
//! (the same on every platform). Exit 1 when a check fails or a world has
//! no bridge.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use ocw_world::bridge_measure::{Measured, Scale, digest, measure, samples, tile_file_bridges};
use ocw_world::bridges::{Bridge, BridgePiece, bridge_mesh};
use ocw_world::package::TileKey;

/// Bytes of a vertex on the graphics card: position, packed normal and
/// colour (`ocw_render::package`); the texture coordinates; the packed
/// layer codes stage TX2b adds.
const VERTEX: usize = 12 + 8 + 8;
const UV: usize = 8;
const CODES: usize = 4;

/// A mesh's bytes: its vertices and indices (2 bytes each up to 65,536
/// vertices).
fn bytes(vertices: usize, triangles: usize, vertex: usize) -> usize {
    vertices * vertex + 3 * triangles * if vertices <= 1 << 16 { 2 } else { 4 }
}

#[derive(Default)]
struct Total {
    bridges: usize,
    triangles: usize,
    box_triangles: usize,
    vertices: usize,
    jumps: usize,
    not_level: usize,
    /// Making the meshes (s).
    seconds: f64,
    more_triangles: usize,
    kinds: BTreeMap<String, usize>,
    scale: BTreeMap<(BridgePiece, bool), Scale>,
    worst: BTreeMap<(BridgePiece, bool), (f64, i64)>,
    /// Per tile: triangles, vertices and box triangles.
    tiles: BTreeMap<(String, TileKey), [usize; 3]>,
}

impl Total {
    fn add(&mut self, tile: &str, key: TileKey, b: &Bridge, m: &Measured) {
        self.bridges += 1;
        self.triangles += m.triangles;
        self.box_triangles += m.box_triangles;
        self.vertices += m.vertices;
        self.jumps += m.jumps;
        self.not_level += m.not_level;
        self.more_triangles += usize::from(m.triangles > m.box_triangles);
        let t = self.tiles.entry((tile.into(), key)).or_default();
        t[0] += m.triangles;
        t[1] += m.vertices;
        t[2] += m.box_triangles;
        *self
            .kinds
            .entry(format!("{:?} {:?}", b.structure, b.material))
            .or_default() += 1;
        for (k, s) in &m.scale {
            let t = self.scale.entry(*k).or_default();
            t.area_m2 += s.area_m2;
            t.beyond_m2 += s.beyond_m2;
            t.worst = t.worst.max(s.worst);
            let w = self.worst.entry(*k).or_default();
            if s.worst > w.0 {
                *w = (s.worst, b.osm_way);
            }
        }
    }

    fn print(&self, name: &str) {
        let mb = |v: usize| v as f64 / 1e6;
        // One mesh per tile.
        let sum = |f: &dyn Fn(&[usize; 3]) -> usize| self.tiles.values().map(f).sum::<usize>();
        let before = sum(&|t| bytes(2 * t[2], t[2], VERTEX));
        let after = |more: usize| sum(&|t| bytes(t[1], t[0], VERTEX + more));
        println!(
            "== {name}: {} bridges {:?}\n   triangles {} -> {} ({:+.1} %), vertices {} -> {}",
            self.bridges,
            self.kinds,
            self.box_triangles,
            self.triangles,
            100.0 * (self.triangles as f64 / self.box_triangles.max(1) as f64 - 1.0),
            2 * self.box_triangles,
            self.vertices,
        );
        println!(
            "   memory: {:.2} MB before, {:.2} without coordinates, {:.2} with them, {:.2} with layer codes; per bridge {:.1} -> {:.1} kB",
            mb(before),
            mb(after(0)),
            mb(after(UV)),
            mb(after(UV + CODES)),
            before as f64 / 1e3 / self.bridges.max(1) as f64,
            after(UV + CODES) as f64 / 1e3 / self.bridges.max(1) as f64,
        );
        if let Some((k, t)) = self.tiles.iter().max_by_key(|(_, t)| t[2]) {
            println!(
                "   busiest tile {} {:?}: triangles {} -> {}, vertices {} -> {}, {:.2} -> {:.2} MB (with codes)",
                k.0,
                k.1,
                t[2],
                t[0],
                2 * t[2],
                t[1],
                mb(bytes(2 * t[2], t[2], VERTEX)),
                mb(bytes(t[1], t[0], VERTEX + UV + CODES)),
            );
        }
        println!(
            "   jumps {}, courses not level {}, bridges with more triangles {}; {:.0} us per mesh",
            self.jumps,
            self.not_level,
            self.more_triangles,
            1e6 * self.seconds / self.bridges.max(1) as f64
        );
        for ((piece, flat), s) in &self.scale {
            println!(
                "   {:<14} {:<5} {:>10.0} m2, beyond 2 % {:>8.1} m2 ({:.3} %), worst {:.1} % (way {})",
                format!("{piece:?}"),
                if *flat { "flat" } else { "wall" },
                s.area_m2,
                s.beyond_m2,
                100.0 * s.beyond_m2 / s.area_m2.max(1e-9),
                100.0 * s.worst,
                self.worst[&(*piece, *flat)].1,
            );
        }
    }

    fn ok(&self) -> bool {
        self.jumps == 0
            && self.not_level == 0
            && self.more_triangles == 0
            // (Decks that drop metres within a step, and the steep cables of
            // short bridges, stretch a few faces.)
            && self.scale.iter().all(|((_, flat), s)| {
                *flat || s.beyond_m2 <= 5e-3 * s.area_m2 || s.worst <= 0.1
            })
    }
}

/// The bridge near the origin: a world's coordinates reach tens of
/// kilometres, where an `f32` is only good to millimetres.
fn moved(b: &Bridge) -> Bridge {
    let mut b = b.clone();
    let [x, _, z] = b.points[0];
    for p in &mut b.points {
        p[0] -= x;
        p[2] -= z;
    }
    b
}

fn files(dir: &Path) -> Vec<PathBuf> {
    if dir.is_file() {
        return vec![dir.into()];
    }
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|e| files(&e.path()))
        .collect();
    out.sort();
    out
}

fn main() -> ExitCode {
    let mut ok = true;
    let mut total = Total::default();
    let mut sum = 0u64;
    for (_, b) in samples() {
        total.add("", TileKey { x: 0, z: 0 }, &b, &measure(&b));
        sum = sum.rotate_left(5) ^ digest(&bridge_mesh(&b));
    }
    total.print("made-up bridges");
    println!("   checksum {sum:016x}");
    for arg in std::env::args().skip(1) {
        let (name, dir) = arg.split_once('=').unwrap_or((&arg, &arg));
        let mut total = Total::default();
        let mut tiles = 0;
        for file in files(Path::new(dir)) {
            let bridges = match std::fs::read(&file)
                .map_err(|e| e.to_string())
                .and_then(|b| tile_file_bridges(&b))
            {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("{}: {e}", file.display());
                    ok = false;
                    continue;
                }
            };
            tiles += 1;
            let tile = file.to_string_lossy();
            for (key, list) in &bridges {
                for b in list {
                    let start = Instant::now();
                    std::hint::black_box(bridge_mesh(b));
                    total.seconds += start.elapsed().as_secs_f64();
                    total.add(&tile, *key, b, &measure(&moved(b)));
                }
            }
        }
        total.print(&format!("{name}, {tiles} tiles"));
        ok &= total.bridges > 0 && total.ok();
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
