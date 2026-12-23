//! What is seen from straight above around a spot of a package: for every
//! 0.25 m sample the top-most drawn road triangle (its owner and kind) or
//! bridge triangle, against the terrain – written as a PPM picture
//! coloured by kind, with the area of each non-road face lying over a road
//! surface (the "concrete on the road" of 2026-12-21) listed by owner.
//!
//! ```text
//! cargo run -p ocw-render --release --example top-probe -- PKG X Z R OUT.ppm
//! ```

use std::collections::BTreeMap;

use bevy::math::{Vec2, Vec3};
use ocw_render::junction_mesh::PackageJunctions;
use ocw_render::road_holes::tri_at;
use ocw_render::road_mesh::Kind;
use ocw_render::road_rules::{Near, Who, tile_roads};
use ocw_world::WorldPackage;
use ocw_world::package::TileKey;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [p, x, z, r, out] = &a[..] else {
        panic!("usage: top-probe PKG X Z R OUT.ppm");
    };
    let (cx, cz, r): (f32, f32, f32) = (x.parse().unwrap(), z.parse().unwrap(), r.parse().unwrap());
    let pkg = WorldPackage::from_bytes(&std::fs::read(p).expect("package")).expect("pkg");
    let size = pkg.tile_size_m;
    let pj = PackageJunctions::new(&pkg);
    let k0 = TileKey {
        x: (cx / size).floor() as i32,
        z: (cz / size).floor() as i32,
    };
    let mut keys = Vec::new();
    for dz in -1..=1 {
        for dx in -1..=1 {
            keys.push(TileKey {
                x: k0.x + dx,
                z: k0.z + dz,
            });
        }
    }
    let tiles: Vec<_> = keys
        .iter()
        .map(|k| tile_roads(&pkg, pj.as_ref(), *k))
        .collect();
    let near = Near(tiles.iter().map(|t| &t.index).collect());
    // The bridges as drawn (settled under the road surfaces on them),
    // unless OCW_RAW_BRIDGES is set.
    let mut bm = ocw_render::package::MeshArrays::default();
    for k in &keys {
        let own = ocw_render::bridges::own_bridges(&pkg, *k, None);
        let m = if std::env::var_os("OCW_RAW_BRIDGES").is_some() {
            let own: Vec<_> = own.iter().map(|b| (*b, [0.0; 3])).collect();
            ocw_render::bridges::bridge_arrays(&own)
        } else {
            ocw_render::bridges::tile_bridge_arrays(&pkg, pj.as_ref(), *k, &own)
        };
        let base = bm.positions.len() as u32;
        bm.positions.extend_from_slice(&m.positions);
        bm.indices.extend(m.indices.iter().map(|i| i + base));
    }
    let btris: Vec<[Vec3; 3]> = bm
        .indices
        .chunks(3)
        .map(|t| [0, 1, 2].map(|i| Vec3::from(bm.positions[t[i] as usize])))
        .collect();
    let step = 0.25;
    let n = (2.0 * r / step) as usize;
    let mut img = vec![0u8; n * n * 3];
    let mut over: BTreeMap<String, f32> = BTreeMap::new();
    for j in 0..n {
        for i in 0..n {
            let q = Vec2::new(cx - r + i as f32 * step, cz - r + j as f32 * step);
            let mut top: Option<(f32, String, [u8; 3])> = None;
            let mut road_below: Option<(f32, Who)> = None;
            near.each_at(q, |t, h| {
                let (lab, col) = match t.kind {
                    k if k == Kind::Surface as u8 => match t.who {
                        Who::Patch(_) => ("surface-patch".to_string(), [110, 110, 110]),
                        Who::Place(_) => ("surface-place".to_string(), [150, 90, 150]),
                        _ => ("surface".to_string(), [80, 80, 80]),
                    },
                    k if k == Kind::Wall as u8 => (format!("wall {:?}", t.who), [220, 40, 40]),
                    k if k == Kind::Shoulder as u8 => {
                        (format!("shoulder {:?}", t.who), [230, 200, 60])
                    }
                    k if k == Kind::Kerb as u8 => (format!("kerb {:?}", t.who), [255, 255, 255]),
                    k if k == Kind::Sidewalk as u8 => {
                        (format!("sidewalk {:?}", t.who), [60, 200, 220])
                    }
                    _ => ("crossing".to_string(), [200, 200, 255]),
                };
                if (t.kind == Kind::Surface as u8 || t.kind == Kind::Crossing as u8)
                    && road_below.is_none_or(|(b, _)| h > b)
                {
                    road_below = Some((h, t.who));
                }
                if top.as_ref().is_none_or(|(b, _, _)| h > *b) {
                    top = Some((h, lab, col));
                }
            });
            for t in &btris {
                if let Some((h, true)) = tri_at(t, q)
                    && top.as_ref().is_none_or(|(b, _, _)| h > *b)
                {
                    top = Some((h, "bridge".into(), [60, 90, 230]));
                }
            }
            let g = pkg
                .surface_height(f64::from(q.x), f64::from(q.y))
                .unwrap_or(-1e4) as f32;
            let col = match &top {
                Some((h, _, c)) if *h > g - 0.3 => *c,
                Some((_, lab, _)) if road_below.is_some() => {
                    *over
                        .entry(format!("terrain over road (top would be {lab})"))
                        .or_default() += step * step;
                    [40, 160, 40]
                }
                _ => [40, 160, 40],
            };
            if let (Some((h, lab, _)), Some((hb, w))) = (&top, road_below)
                && !lab.starts_with("surface")
                && lab != "crossing"
                && *h > g - 0.3
            {
                {
                    *over
                        .entry(format!(
                            "{lab} over road {w:?} (+{:.1} m)",
                            (h - hb).min(9.9)
                        ))
                        .or_default() += step * step;
                }
            }
            // Rows as z grows (south): north up.
            let o = (j * n + i) * 3;
            img[o..o + 3].copy_from_slice(&col);
        }
    }
    let mut f = format!("P6 {n} {n} 255\n").into_bytes();
    f.extend_from_slice(&img);
    std::fs::write(out, f).expect("write");
    let mut v: Vec<_> = over.into_iter().collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (k, a) in v.iter().take(60) {
        println!("{a:8.2} m²  {k}");
    }
}
