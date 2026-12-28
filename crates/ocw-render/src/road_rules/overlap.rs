//! I18 `road.overlap`: ground that is drawn twice at one height (spec
//! 4.8.10 R3 *One road surface*, v-next). Until then the rule sampled the
//! strips along their rows and left out what a junction draws, a road's own
//! surface, the fans between strips, verges and bands: it reported 2,338
//! places in the published Black Forest north and none on a track with a
//! hundred square metres of road on road.
//!
//! Now the drawn triangles themselves, every one against every other: the
//! tile is probed every [`STEP_M`]; two triangles that both hold a probe
//! [`INSIDE_M`] inside their edges within [`ONE_HEIGHT_M`] of each other
//! cover that ground twice, whoever drew them. Two pieces sharing an edge
//! never do. Ways that really cross above each other (a bridge, a tunnel, a
//! way under a road) lie [`APART_M`] or more apart and are no finding; two
//! carriageways between the two heights are listed as
//! `road.overlap.apart`.

use bevy::math::{Vec2, Vec3, Vec3Swizzles};
use ocw_world::junction::rank::ONE_HEIGHT_M;

use super::{AREA_MIN_M2, Ctx, Hit, RuleFinding, STEP_M, Tri, group};
use crate::road_mesh::Kind;

/// A probe counts this far inside a triangle's edges (m).
pub const INSIDE_M: f32 = 0.02;
/// Surfaces this far apart are ways above each other with room between
/// them (m; the least headroom, 4.8.6).
pub const APART_M: f32 = 2.2;

/// How far `p` lies inside the up-facing triangle (negative: outside), and
/// its height there.
fn over(v: &[Vec3; 3], p: Vec2) -> Option<(f32, f32)> {
    let q = v.map(|q| q.xz());
    let d = (q[1] - q[0]).perp_dot(q[2] - q[0]);
    if d > -1e-7 {
        return None;
    }
    let mut inside = f32::INFINITY;
    for k in 0..3 {
        let e = q[(k + 1) % 3] - q[k];
        inside = inside.min(-e.perp_dot(p - q[k]) / e.length().max(1e-9));
    }
    let w1 = (p - q[0]).perp_dot(q[2] - q[0]) / d;
    let w2 = (q[1] - q[0]).perp_dot(p - q[0]) / d;
    let h = (1.0 - w1 - w2) * v[0].y + w1 * v[1].y + w2 * v[2].y;
    Some((inside, h))
}

/// I18: ground of tile (origin `o`, side `size`) drawn twice.
pub fn overlaps(c: &Ctx<'_>, o: [f64; 2], size: f64, out: &mut Vec<RuleFinding>) {
    let (lo, n) = (
        Vec2::new(o[0] as f32, o[1] as f32),
        (size / f64::from(STEP_M)).round() as i32,
    );
    // Relative to the tile: far from the origin an `f32` is too coarse.
    let base = Vec3::new(lo.x, 0.0, lo.y);
    let mut tris: Vec<(Tri, [Vec3; 3])> = Vec::new();
    c.near
        .tris_in(lo, lo + Vec2::splat(size as f32 - 1e-3), |t| {
            if t.kind == Kind::Surface as u8
                || t.kind == Kind::Shoulder as u8
                || t.kind == Kind::Sidewalk as u8
            {
                tris.push((*t, t.v.map(|q| q - base)));
            }
        });
    // (probe, triangle, height).
    let mut hits: Vec<(u32, u32, f32)> = Vec::new();
    // Off the round numbers roads and tiles like to lie on.
    let at = |i: i32, j: i32| Vec2::new((i as f32 + 0.4871) * STEP_M, (j as f32 + 0.5133) * STEP_M);
    for (ti, (_, v)) in tris.iter().enumerate() {
        let (a, b) = (
            v[0].min(v[1]).min(v[2]) / STEP_M,
            v[0].max(v[1]).max(v[2]) / STEP_M,
        );
        for j in (a.z.floor() as i32).max(0)..=(b.z.floor() as i32).min(n - 1) {
            for i in (a.x.floor() as i32).max(0)..=(b.x.floor() as i32).min(n - 1) {
                if let Some((d, h)) = over(v, at(i, j))
                    && d >= INSIDE_M
                {
                    hits.push(((j * n + i) as u32, ti as u32, h));
                }
            }
        }
    }
    hits.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.2.total_cmp(&a.2)));
    let road = |t: u32| tris[t as usize].0.kind == Kind::Surface as u8;
    let mut twice: [Vec<Hit>; 2] = Default::default();
    for probe in hits.chunk_by(|a, b| a.0 == b.0) {
        let mut worst: Option<(usize, u32, u32, f32)> = None;
        for (x, a) in probe.iter().enumerate() {
            for b in &probe[x + 1..] {
                let dy = a.2 - b.2;
                if dy > APART_M || (!road(a.1) && !road(b.1)) {
                    continue;
                }
                let class = usize::from(f64::from(dy) > ONE_HEIGHT_M);
                // Verges and bands: only at one height.
                if class == 1 && !(road(a.1) && road(b.1)) {
                    continue;
                }
                if worst.is_none_or(|w| class < w.0) {
                    worst = Some((class, a.1, b.1, a.2));
                }
            }
        }
        if let Some((class, a, b, h)) = worst {
            let q = at(probe[0].0 as i32 % n, probe[0].0 as i32 / n) + lo;
            let (a, b) = (tris[a as usize].0.who, tris[b as usize].0.who);
            twice[class].push(Hit {
                at: Vec3::new(q.x, h, q.y),
                who: a.min(b),
                other: Some(a.max(b)),
            });
        }
    }
    for (key, hits) in ["road.overlap", "road.overlap.apart"].iter().zip(&twice) {
        for (h, n) in group(hits) {
            let area = n as f32 * STEP_M * STEP_M;
            if area > AREA_MIN_M2 {
                out.push(c.finding(
                    key,
                    h,
                    n,
                    area,
                    format!("{:?} on {:?}", h.who, h.other.unwrap_or(h.who)),
                ));
            }
        }
    }
}
