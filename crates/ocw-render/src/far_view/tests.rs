//! The far view from the pyramid (spec 4.7.4 S-3b): the same far ground as
//! the package's far terrain, levels switched without holes or cracks.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use ocw_world::WorldPackage;
use ocw_world::forest::{ForestCover, ForestTile};
use ocw_world::geo::{Projection, UtmFrame, UtmZone};
use ocw_world::grid::GridTile;
use ocw_world::landuse::{LandClass, LandUse, LandUseTile};
use ocw_world::lod::build::{GroundSource, PackageGround, build_l2, build_tile, l1_of_package};
use ocw_world::lod::{Ground, Level, LodName, LodTile, N, NO_DATA, Sources};
use ocw_world::package::{Tile, TileKey};

use super::*;
use crate::far_terrain::far_tile_arrays;

fn z32() -> UtmZone {
    UtmZone::new(32, false).unwrap()
}

const E0: f64 = 448_000.0;
const N0: f64 = 5_352_000.0;

fn hill(e: f64, n: f64) -> f32 {
    (900.0 + 300.0 * (e / 1300.0).sin() * (n / 1700.0).cos() + 40.0 * (e / 230.0).cos()) as f32
}

fn class_at(e: f64, n: f64) -> LandClass {
    match ((e / 130.0).floor() as i64 * 3 + (n / 170.0).floor() as i64).rem_euclid(6) {
        0 => LandClass::Meadow,
        1 | 2 => LandClass::Forest,
        3 => LandClass::Farmland,
        4 => LandClass::Water,
        _ => LandClass::Rock,
    }
}

/// An 8 × 8 km UTM package on the grid (four L1 squares), 10 m heights and
/// land use, 20 m forest.
fn package() -> WorldPackage {
    let frame = UtmFrame {
        zone: z32(),
        easting0: E0,
        northing0: N0,
    };
    let n = 101usize;
    let (mut tiles, mut lu, mut forest) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    for x in 0..8 {
        for z in 0..8 {
            let key = TileKey { x, z };
            let o = key.origin(1000.0);
            let heights = (0..n * n)
                .map(|j| {
                    hill(
                        E0 + o[0] + 10.0 * (j % n) as f64,
                        N0 - o[1] - 10.0 * (j / n) as f64,
                    )
                })
                .collect();
            tiles.insert(
                key,
                Tile {
                    key,
                    heights,
                    roads: Vec::new(),
                },
            );
            let classes = (0..100 * 100)
                .map(|j| {
                    class_at(
                        E0 + o[0] + 10.0 * (j % 100) as f64 + 5.0,
                        N0 - o[1] - 10.0 * (j / 100) as f64 - 5.0,
                    )
                })
                .collect();
            lu.insert(
                key,
                LandUseTile {
                    classes,
                    water: Vec::new(),
                },
            );
            forest.insert(
                key,
                ForestTile {
                    density: (0..2500).map(|j| (j % 9 * 12) as u8).collect(),
                    broadleaf: (0..2500)
                        .map(|j| if j % 4 == 0 { 255 } else { (j % 80) as u8 })
                        .collect(),
                },
            );
        }
    }
    let mut p = WorldPackage {
        name: "Fictional Far View".into(),
        origin: frame.origin(),
        tile_size_m: 1000.0,
        samples: n as u32,
        tiles,
        graph: None,
        landuse: Some(LandUse {
            cells: 100,
            tiles: lu,
        }),
        buildings: None,
        bridges: None,
        routes: Vec::new(),
        region: None,
        time_zone: None,
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    };
    p.look.forest = Some(ForestCover {
        cells: 50,
        sources: Vec::new(),
        tiles: forest,
    });
    p.set_projection(Projection::Utm(frame));
    p
}

fn looks() -> Vec<TileLook> {
    let palette: Vec<[f32; 3]> = (0..17)
        .map(|c| [0.1 + 0.04 * c as f32, 0.5 - 0.02 * c as f32, 0.3])
        .collect();
    vec![
        TileLook::default(),
        TileLook {
            palette: Some(palette),
            ..Default::default()
        },
    ]
}

/// L1 from level-0 tiles draws today's far terrain cell for cell: the
/// vertices of each level-0 tile's far mesh – positions, heights, normals,
/// colours, the crowns' and stones' shares – inside the tile (its border
/// vertices sample their neighbour's land use instead of clamping to their
/// own tile's, the only difference).
#[test]
fn l1_from_level_0_draws_the_far_terrain_cell_for_cell() {
    let pkg = package();
    let src = PackageGround::new(&pkg);
    let to_home = ToHome::new(pkg.projection());
    let mut compared = 0;
    for look in looks() {
        for name in l1_of_package(&pkg, z32()) {
            let t = build_tile(name, &[&src]);
            for ((sx, sk), (e_km, n_km)) in name.sub_squares() {
                let key = GridTile {
                    zone: z32(),
                    e_km,
                    n_km,
                }
                .key_in(&UtmFrame {
                    zone: z32(),
                    easting0: E0,
                    northing0: N0,
                })
                .unwrap();
                let far = far_tile_arrays(&pkg, &pkg.tiles[&key], &look, None);
                let lod = lod_sub_arrays(&t, sx, sk, &look, &to_home, &|_| false);
                // The same grid of 11 × 11 vertices, the same cells.
                assert_eq!(far.indices.len(), lod.indices.len());
                for k in 1..10 {
                    for i in 1..10 {
                        let v = k * 11 + i;
                        for q in 0..3 {
                            assert!((far.positions[v][q] - lod.positions[v][q]).abs() < 1e-3);
                            assert!((far.normals[v][q] - lod.normals[v][q]).abs() < 1e-6);
                            assert!(
                                (far.colors[v][q] - lod.colors[v][q]).abs() < 1e-6,
                                "{name:?} {sx},{sk} vertex {i},{k}: {:?} vs {:?}",
                                far.colors[v],
                                lod.colors[v]
                            );
                        }
                        assert_eq!(far.uvs[v], lod.uvs[v]);
                        compared += 1;
                    }
                }
                // Heights on the border too: the level-0 samples.
                for v in 0..121 {
                    assert_eq!(far.positions[v][1], lod.positions[v][1]);
                }
            }
        }
    }
    assert_eq!(compared, 2 * 64 * 81);
}

/// Sixteen L1 squares of an L2, some loaded, some within range; level-0
/// tiles drawn here and there: every 1 km square is drawn by exactly one
/// level – none twice, none missing.
#[test]
fn the_level_switch_leaves_no_hole_where_a_finer_tile_is_missing() {
    let l2 = LodName {
        level: Level::L2,
        zone: z32(),
        e_km: 448,
        n_km: 5344,
    };
    // Deterministic mixes of loaded L1s, ranges and level-0 tiles.
    for seed in 0..64u32 {
        let r = |i: u32| (seed.wrapping_mul(2654435761) ^ i.wrapping_mul(40503)) % 7;
        // L1 tiles loaded, and of those the ones in range.
        let (mut loaded, mut in_range) = (HashSet::new(), HashSet::new());
        for sk in 0..4 {
            for sx in 0..4 {
                let v = r((sk * 4 + sx) as u32);
                if v < 5 {
                    loaded.insert(l2.child(sx, sk));
                }
                if v < 3 {
                    in_range.insert(l2.child(sx, sk));
                }
            }
        }
        let mut level0 = HashSet::new();
        for e in 448..464 {
            for n in 5344..5360 {
                if r(1000 + (e * 31 + n) as u32) < 2 {
                    level0.insert(GridTile {
                        zone: z32(),
                        e_km: e,
                        n_km: n,
                    });
                }
            }
        }
        let is_level0 = |t: &GridTile| level0.contains(t);
        // As the system: loaded, and in range or under a level-0 tile.
        let active: HashSet<LodName> = loaded
            .iter()
            .filter(|n| {
                in_range.contains(*n)
                    || n.sub_squares()
                        .iter()
                        .any(|((sx, sk), _)| is_level0(&n.grid_tile(*sx, *sk)))
            })
            .copied()
            .collect();
        let l1_active = |n: &LodName| active.contains(n);
        let mut drawn: HashMap<(i32, i32), u32> = HashMap::new();
        for (sq2, (e4, n4)) in l2.sub_squares() {
            if sub_visible(&l2, sq2.0, sq2.1, &l1_active, &is_level0) {
                for e in e4..e4 + 4 {
                    for n in n4..n4 + 4 {
                        *drawn.entry((e, n)).or_default() += 1;
                    }
                }
            }
            let l1 = l2.child(sq2.0, sq2.1);
            for ((sx, sk), (e, n)) in l1.sub_squares() {
                if sub_visible(&l1, sx, sk, &l1_active, &is_level0) {
                    *drawn.entry((e, n)).or_default() += 1;
                }
            }
        }
        for t in &level0 {
            // A level-0 tile is drawn by the streamer; its square counts
            // when the pyramid above it is not drawn there instead.
            *drawn.entry((t.e_km, t.n_km)).or_default() += 1;
        }
        for e in 448..464 {
            for n in 5344..5360 {
                let c = drawn.get(&(e, n)).copied().unwrap_or(0);
                let l1_missing = !loaded.contains(&LodName::containing(
                    Level::L1,
                    z32(),
                    f64::from(e) * 1000.0 + 1.0,
                    f64::from(n) * 1000.0 + 1.0,
                ));
                // Only where the L1 tile has not come (it is fetched
                // before any level-0 tile, spec 4.7.4 *Prefetch*) does the
                // L2 square lie under a level-0 tile.
                let expected = if l1_missing
                    && level0.contains(&GridTile {
                        zone: z32(),
                        e_km: e,
                        n_km: n,
                    }) {
                    2
                } else {
                    1
                };
                assert_eq!(c, expected, "seed {seed}: square {e},{n}");
            }
        }
    }
}

/// A rough DEM for the cracks: Alpine relief with 100 m sharp ridges.
struct Rough;

impl GroundSource for Rough {
    fn height(&self, _z: UtmZone, e: f64, n: f64) -> Option<f32> {
        let ridge = |x: f64| 1.0 - 2.0 * ((x / 900.0).fract() - 0.5).abs();
        Some(
            (1800.0 + 900.0 * (e / 5100.0).sin() * (n / 3700.0).cos() + 400.0 * ridge(e + 0.7 * n))
                as f32,
        )
    }
    fn ground(&self, _z: UtmZone, _e: f64, _n: f64) -> Option<Ground> {
        Some(Ground {
            class: LandClass::Meadow as u8,
            density: NO_DATA,
            broadleaf: NO_DATA,
        })
    }
    fn kind(&self) -> Sources {
        Sources {
            level0: false,
            dem: true,
        }
    }
}

/// Where an L1 square meets an L2 square, the L1 edge's 100 m vertices
/// stray from the L2 edge's 400 m line by less than the skirts reach (the
/// crack is closed by the higher side's skirt); every sub-mesh has skirts
/// on all four sides.
#[test]
fn the_skirts_close_the_cracks_between_the_levels() {
    let l2 = LodName {
        level: Level::L2,
        zone: z32(),
        e_km: 448,
        n_km: 5344,
    };
    let mut l1s = HashMap::new();
    for sk in 0..4 {
        for sx in 0..4 {
            let n = l2.child(sx, sk);
            l1s.insert(n, Arc::new(build_tile(n, &[&Rough])));
        }
    }
    let get = |n: &LodName| l1s.get(n).cloned();
    let t2 = build_l2(l2, &get, &[]);
    let (mut worst, mut checked) = (0.0f32, 0);
    // Along every L1 border inside the L2 (the lines every 10 L2 cells).
    for line in [0usize, 10, 20, 30, 40] {
        for j in 0..40 {
            for q in 0..4 {
                // The L1 vertex between L2 vertices j and j + 1, along x.
                let (a, b) = (t2.height(j, line), t2.height(j + 1, line));
                let f = q as f32 / 4.0;
                let l2h = a + (b - a) * f;
                let gx = 4 * j + q;
                let (tx, lx) = ((gx / 40).min(3), gx - 40 * (gx / 40).min(3));
                let (tk, lk) = (
                    (4 * line / 40).min(3),
                    4 * line - 40 * (4 * line / 40).min(3),
                );
                let l1 = &l1s[&l2.child(tx, tk)];
                let crack = l1.height(lx, lk) - l2h;
                worst = worst.max(crack.abs());
                // The higher side's skirt reaches the lower edge: the L1
                // sub-square on the line, or the L2's.
                let l1_sub = (lx.min(39) / 10, lk.min(39) / 10);
                if crack > 0.0 {
                    assert!(
                        sub_skirt(l1, l1_sub.0, l1_sub.1) >= crack,
                        "L1 {tx},{tk} above the L2 by {crack} m"
                    );
                } else {
                    assert!(
                        sub_skirt(&t2, tx, tk) >= -crack,
                        "L2 above the L1 by {} m",
                        -crack
                    );
                    if lk == 0 && tk > 0 {
                        assert!(sub_skirt(&t2, tx, tk - 1) >= -crack);
                    }
                }
                checked += 1;
            }
        }
    }
    assert!(
        worst > 50.0 && checked > 500,
        "the relief has cracks to close: {worst} m"
    );
    // Skirts on all four sides of a sub-mesh.
    let to_home = ToHome::new(Projection::Utm(UtmFrame {
        zone: z32(),
        easting0: E0,
        northing0: N0,
    }));
    let a = lod_sub_arrays(&t2, 1, 2, &TileLook::default(), &to_home, &|_| false);
    assert_eq!(a.positions.len(), 121 + 4 * 10 * 2);
    let skirt = &a.positions[121..];
    assert!(skirt.iter().all(|p| p[1] < 1800.0 + 1400.0));
    let top: f32 = a.positions[..121]
        .iter()
        .map(|p| p[1])
        .fold(f32::MAX, f32::min);
    assert!(
        skirt.iter().map(|p| p[1]).fold(f32::MAX, f32::min) <= top - sub_skirt(&t2, 1, 2) + 1e-3
    );
    // The L2's stored skirts survive the file.
    assert!(t2.skirts.iter().any(|&d| d > 0));
    assert_eq!(LodTile::decode(&t2.encode()).unwrap().skirts, t2.skirts);
}

/// A local-rule package keeps its own far terrain: the pyramid leaves out
/// the cells on it; a member on the grid is drawn by the pyramid.
#[test]
fn the_pyramid_draws_beside_a_local_package_and_instead_of_a_grid_one() {
    let pkg = package();
    let grid = WorldSet::new("grid", Arc::new(pkg.clone()));
    let mut fv = FarView::default();
    assert_eq!(
        fv.replaced(&grid),
        vec![false],
        "no tiles: nothing replaced"
    );
    let src = PackageGround::new(&pkg);
    fv.insert(build_tile(l1_of_package(&pkg, z32())[0], &[&src]));
    assert_eq!(fv.replaced(&grid), vec![true]);
    fv.off = true;
    assert_eq!(
        fv.replaced(&grid),
        vec![false],
        "far.view off: today's far terrain"
    );
    let mut local = pkg.clone();
    local.set_projection(Projection::local(pkg.origin.0, pkg.origin.1));
    let set = WorldSet::new("local", Arc::new(local));
    fv.off = false;
    assert_eq!(fv.replaced(&set), vec![false]);
    // Its cells: dropped where the local package has tiles.
    let t = build_tile(l1_of_package(&pkg, z32())[0], &[&src]);
    let to_home = ToHome::new(set.projection());
    let member = &set.members()[0];
    let pk = member.package().unwrap().clone();
    let drop = |p: [f64; 2]| pk.tiles.contains_key(&TileKey::containing(p, 1000.0));
    let all = lod_sub_arrays(&t, 0, 0, &TileLook::default(), &to_home, &|_| false);
    let some = lod_sub_arrays(&t, 0, 0, &TileLook::default(), &to_home, &drop);
    assert!(some.indices.len() < all.indices.len());
    let _ = N;
}

/// The far view's settings: on by default, the L1 range, the tile set.
#[test]
fn far_view_holds_its_tiles() {
    let mut fv = FarView::default();
    assert!(!fv.active());
    let t = LodTile::empty(LodName {
        level: Level::L1,
        zone: z32(),
        e_km: 448,
        n_km: 5344,
    });
    let name = t.name;
    fv.insert(t);
    assert!(fv.active() && fv.contains(&name) && fv.len() == 1);
    assert_eq!(fv.l1_range_m, 30_000.0);
    assert!(fv.remove(&name));
    assert!(!fv.remove(&name));
    assert!(fv.is_empty());
}

/// `far.goto` over a streamed world: the height at a place from the finest
/// tile there (L1 before L2), between its vertices.
#[test]
fn the_far_view_knows_the_height_of_a_place() {
    let mut fv = FarView::default();
    let l1 = LodName {
        level: Level::L1,
        zone: z32(),
        e_km: 448,
        n_km: 5344,
    };
    let mut t = LodTile::empty(l1);
    for k in 0..N {
        for i in 0..N {
            let (e, n) = l1.vertex_en(i, k);
            t.heights[k * N + i] =
                (500.0 + (e - 448_000.0) * 0.1 + (n - 5_344_000.0) * 0.01) as f32;
        }
    }
    let mut l2 = LodTile::empty(l1.parent());
    l2.heights.fill(2000.0);
    fv.insert(t);
    fv.insert(l2);
    // Inside the L1: the plane exactly, also between vertices.
    let (lat, lon) = z32().inverse(449_050.0, 5_346_030.0);
    let h = fv.height_at(lat, lon).unwrap();
    assert!((h - (500.0 + 105.0 + 20.3)).abs() < 0.05, "{h}");
    // Beside it, in the L2 only.
    let (lat, lon) = z32().inverse(455_000.0, 5_350_000.0);
    assert_eq!(fv.height_at(lat, lon), Some(2000.0));
    // Nowhere near: nothing.
    assert_eq!(fv.height_at(0.0, 0.0), None);
}

/// On the globe (spec 4.7.4 R-3, the near 3D view): every vertex at its
/// latitude and longitude, its height above the sphere, the flat ground's
/// normals pointing away from the Earth's centre.
#[test]
fn a_tile_on_the_globe_lies_on_the_sphere_at_its_height() {
    let name = LodName {
        level: Level::L2,
        zone: z32(),
        e_km: 448,
        n_km: 5344,
    };
    let mut t = LodTile::empty(name);
    t.heights.fill(1200.0);
    t.classes.fill(LandClass::Meadow as u8);
    let a = globe_arrays(&t, &TileLook::default(), 6371.0, 0.16, 1.0);
    assert_eq!(a.positions.len(), 16 * (121 + 80));
    let top: Vec<_> = a.positions.iter().zip(&a.normals).take(121).collect();
    for (p, n) in top {
        let r = (p[0] as f64).hypot(p[1] as f64).hypot(p[2] as f64);
        assert!((r - (6371.0 + 0.16 + 1.2)).abs() < 0.002, "{r}");
        let dot = (p[0] * n[0] + p[1] * n[1] + p[2] * n[2]) as f64 / r;
        assert!(dot > 0.999, "{dot}");
    }
    // Its corner where the zone says.
    let (lat, lon) = z32().inverse(448_000.0, 5_360_000.0);
    let p = a.positions[0];
    let r = (p[0] as f64).hypot(p[1] as f64).hypot(p[2] as f64);
    assert!(((p[1] as f64 / r).asin().to_degrees() - lat).abs() < 1e-4);
    assert!(((p[0] as f64).atan2(p[2] as f64).to_degrees() - lon).abs() < 1e-4);
}

/// The blended switches (spec 4.7.4 Q12) as the system draws them: random
/// render distances, rings, eyes and loaded sets (each finer tile only
/// where its coarser one has come, as the loader fetches them); at random
/// points and screen noise every pixel is drawn by exactly one level –
/// the level-0 tiles, L1, L2, L3 – with each square's visibility and its
/// material's bands ([`crate::lod_blend::LodBlend::far_lod`],
/// `lod_blend.wesl`'s `keep`). No hole and no double at any switch.
#[test]
fn the_blended_switches_draw_every_pixel_once() {
    use crate::lod_blend::{FarKind, FarVariant, LodBlend};
    use ocw_world::lod::Reach;
    use ocw_world::lod::blend::keep;
    let z = z32();
    let to_home = ToHome::zone_metres();
    let l3 = LodName::containing(Level::L3, z, 448_000.0 + 10.0, 5_312_000.0 + 10.0);
    let [w, s, e, n] = l3.rect_m();
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let band = |v: f32, w: f32| (v >= 0.0).then_some((f64::from(v), f64::from(w)));
    let (mut checked, mut on_ground) = (0, 0);
    for _case in 0..60 {
        // The render distance from 2 to 400 km, the ring 1 – 4 tiles.
        let view = 2_000.0 * 200f64.powf(rnd());
        let ring = 1 + (rnd() * 4.0) as i32;
        let level0_m = crate::lod_blend::level0_reach(ring, 1000.0);
        let reach = Reach::new(Some(view), level0_m).rounded(50.0);
        let blend = LodBlend {
            reach,
            ..Default::default()
        };
        // The loaded sets: L3 always; L2 children 80 %, L1 70 % of those.
        let mut built: HashSet<LodName> = HashSet::from([l3]);
        for sk in 0..4 {
            for sx in 0..4 {
                let c2 = l3.child(sx, sk);
                if rnd() < 0.8 {
                    built.insert(c2);
                    for k in 0..4 {
                        for i in 0..4 {
                            if rnd() < 0.7 {
                                built.insert(c2.child(i, k));
                            }
                        }
                    }
                }
            }
        }
        // The eye inside the L3 tile; its level-0 ring loaded (the
        // tiles of the square around it), some missing.
        let (ex, en) = (w + rnd() * (e - w), s + rnd() * (n - s));
        let eye = to_home.apply(z, ex, en);
        let (te, tn) = ((ex / 1000.0).floor() as i32, (en / 1000.0).floor() as i32);
        let mut level0: HashSet<(i32, i32)> = HashSet::new();
        for dn in -ring..=ring {
            for de in -ring..=ring {
                if rnd() < 0.9 {
                    level0.insert((te + de, tn + dn));
                }
            }
        }
        // Their north-west corners.
        let corners = level0
            .iter()
            .map(|(e, n)| to_home.apply(z, f64::from(*e) * 1000.0, f64::from(n + 1) * 1000.0));
        let ground = crate::lod_blend::GroundMask::new(corners, 1000.0, eye);
        let blend = LodBlend { ground, ..blend };
        let sub_of = |name: LodName, pe: f64, pn: f64| {
            let q = name.level.size_m() / 4.0;
            let [w, _, _, top] = name.rect_m();
            let sx = (((pe - w) / q).floor() as usize).min(3);
            let sk = (((top - pn) / q).floor() as usize).min(3);
            (sx, sk)
        };
        for i in 0..500 {
            // A point anywhere, the last hundred around the eye.
            let (pe, pn) = if i < 400 {
                (w + rnd() * (e - w), s + rnd() * (n - s))
            } else {
                let mut at = |a: f64, lo, hi| (a + (rnd() - 0.5) * 3000.0).clamp(lo, hi);
                (at(ex, w, e - 1.0), at(en, s + 1.0, n - 1.0))
            };
            let p = to_home.apply(z, pe, pn);
            let d = (p[0] - eye[0]).hypot(p[1] - eye[1]);
            let noise = rnd();
            let mut drawn = Vec::new();
            // Level 0: a loaded tile, fading out where L1 is under it.
            let g = ((pe / 1000.0).floor() as i32, (pn / 1000.0).floor() as i32);
            let l1 = LodName::containing(Level::L1, z, pe, pn);
            if level0.contains(&g) {
                let lod = blend.terrain_lod(built.contains(&l1));
                if keep(noise, d, None, band(lod.z, lod.w)) {
                    drawn.push("level 0");
                }
            }
            for level in [Level::L1, Level::L2, Level::L3] {
                let name = LodName::containing(level, z, pe, pn);
                if !built.contains(&name) {
                    continue;
                }
                let (sx, sk) = sub_of(name, pe, pn);
                let finer = match level {
                    Level::L1 => {
                        let t = name.grid_tile(sx, sk);
                        level0.contains(&(t.e_km, t.n_km))
                    }
                    _ => built.contains(&name.child(sx, sk)),
                };
                let parent = level != Level::L3 && built.contains(&name.parent());
                let rect = sub_rect(&name, sx, sk, &to_home);
                let (near, far) = rect_span(rect, eye[0], eye[1]);
                let over = ground.touches(rect);
                let (visible, v): (bool, FarVariant) =
                    blended_variant(level, &reach, finer, parent, near, far, over);
                assert_eq!(v.kind, FarKind::of(level));
                if !visible {
                    continue;
                }
                let (lod, out) = blend.far_lod(v);
                if keep(noise, d, band(lod.z, lod.w), band(out.x, out.y))
                    && !(v.ground && ground.leaves_out(p, eye, noise))
                {
                    drawn.push(match level {
                        Level::L1 => "L1",
                        Level::L2 => "L2",
                        Level::L3 => "L3",
                    });
                }
            }
            // Only where L1 has come may a level-0 tile lie over a coarser
            // level (as before Q12: the L1 tile is fetched before any
            // level-0 tile); elsewhere exactly one.
            let l2 = LodName::containing(Level::L2, z, pe, pn);
            let hole_free = built.contains(&l2) || reach.l3_m > 0.0;
            if level0.contains(&g) && !built.contains(&l1) {
                assert!(!drawn.is_empty(), "{drawn:?} at {d:.0} m, {reach:?}");
                // … but only along the loaded ground's edge: elsewhere,
                // and always where the rider is, the ground alone.
                assert!(d > 1.0 || ground.leaves_out(p, eye, noise));
                if ground.leaves_out(p, eye, noise) {
                    assert_eq!(drawn, ["level 0"], "at {d:.0} m");
                    on_ground += 1;
                }
            } else if hole_free {
                assert_eq!(
                    drawn.len(),
                    1,
                    "{drawn:?} at {d:.0} m, noise {noise:.3}, {reach:?}"
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 10_000, "{checked}");
    assert!(on_ground > 50, "{on_ground}");
}

/// A ride on `pkg` with the renderer's package systems (the rider 50 m
/// along a road at z = 50 m) and the far view's pyramid tiles over it.
fn far_app(pkg: &WorldPackage) -> App {
    use crate::package::PackagePlugin;
    use ocw_core::RiderId;
    use ocw_world::Route;
    let pts = (0..=100)
        .map(|i| [f64::from(i) * 10.0, 5.0, 50.0])
        .collect();
    let route = Route::from_points("r", "R", pts, false, 6.0).unwrap();
    let mut view = crate::RideView::new(route);
    view.riders.push(crate::RiderView {
        id: RiderId(1),
        name: "Ada Rider".into(),
        state: ocw_sim::RiderState {
            distance: 50.0,
            ..default()
        },
        power_w: 0.0,
        cadence_rpm: None,
        heart_rate_bpm: None,
        is_local: true,
        bike: Default::default(),
        look: None,
        parts: Vec::new(),
        crash: None,
        wobble: 0.0,
        damage: None,
        cue: Default::default(),
        signs: Default::default(),
    });
    let src = PackageGround::new(pkg);
    let mut fv = FarView::default();
    for n in l1_of_package(pkg, z32()) {
        fv.insert(build_tile(n, &[&src]));
    }
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<Image>()
        .init_asset::<StandardMaterial>()
        .init_asset::<crate::see_through::SeeThroughMaterial>()
        .init_asset::<crate::ground::TerrainMaterial>()
        .init_asset::<crate::water::WaterMaterial>()
        .init_asset::<FarMaterial>()
        .init_resource::<crate::camera::CameraObstacles>()
        .insert_resource(PackageWorld::single(Arc::new(pkg.clone())))
        .insert_resource(view)
        .insert_resource(fv)
        .add_plugins(PackagePlugin);
    app
}

/// What of the far view is drawn at the camera's own place: the squares
/// under it that are visible and whose material leaves no gap there.
fn far_over_rider(app: &mut App) -> Vec<LodName> {
    use ocw_world::lod::blend::keep;
    let w = app.world_mut();
    let mut cam = w.query_filtered::<&GlobalTransform, With<FollowCamera>>();
    let eye = cam.single(w).unwrap().translation();
    let to_home = ToHome::new(w.resource::<PackageWorld>().set.projection());
    let ground = w.resource::<crate::lod_blend::LodBlend>().ground;
    let mut q = w.query::<(&FarViewSub, &Visibility, &MeshMaterial3d<FarMaterial>)>();
    let materials = w.resource::<Assets<FarMaterial>>();
    q.iter(w)
        .filter(|(sub, vis, mat)| {
            let r = sub_rect(&sub.name, sub.sq.0, sub.sq.1, &to_home);
            let (near, _) = rect_span(r, f64::from(eye.x), f64::from(eye.z));
            let look = materials.get(&mat.0).unwrap().extension.look;
            let band = |a: f32, b: f32| (a >= 0.0).then_some((f64::from(a), f64::from(b)));
            let (inner, outer) = (
                band(look.lod.z, look.lod.w),
                band(look.lod_out.x, look.lod_out.y),
            );
            assert!(look.ground.z == 0.0 || (look.ground, look.ground_tiles) == ground.uniform());
            // At the rider's wheels and 200 m down the road.
            let eye = [f64::from(eye.x), f64::from(eye.z)];
            let at = |d: f64| {
                (0..10).map(|n| f64::from(n) / 10.0).any(|n| {
                    let p = [eye[0] + d, eye[1]];
                    let free = look.ground.z > 0.0 && ground.leaves_out(p, eye, n);
                    keep(n, d, inner, outer) && !free
                })
            };
            near == 0.0 && **vis != Visibility::Hidden && (at(0.0) || at(200.0))
        })
        .map(|(sub, _, _)| sub.name)
        .collect()
}

/// Regression (the ride page, 2026-12-27, Black Forest north at 48.875640,
/// 8.406130, three of three starts): the cover went, and the rider sat in
/// smooth green ground up to the chest, then wholly below it; the road came
/// 8 – 10 s later. The tile under the rider was drawn all the time – the
/// far view's L2 square (a 400 m grid) lay over it, metres above the road,
/// because its L1 tile was not built yet. The far view comes tile by tile,
/// in any order: at no time does it cover the rider's loaded ground, and
/// where no ground is loaded it is still drawn. Also 20 m from the end of
/// the world, where the next tile never comes.
#[test]
fn the_far_view_never_covers_the_ground_under_the_rider() {
    the_ground_stays_free([4_180.0, 4_130.0], 25);
    the_ground_stays_free([20.0, 4_130.0], 15);
}

/// The far view's tiles come one by one while the rider is at `eye`, with
/// `tiles` level-0 tiles around.
fn the_ground_stays_free(eye: [f64; 2], tiles: usize) {
    let pkg = package();
    let src = PackageGround::new(&pkg);
    let mut app = far_app(&pkg);
    let l1: Vec<LodName> = l1_of_package(&pkg, z32()).into_iter().collect();
    let pts = (0..=100)
        .map(|i| [eye[0] - 50.0 + f64::from(i) * 10.0, 5.0, eye[1]])
        .collect();
    let route = ocw_world::Route::from_points("m", "M", pts, false, 6.0).unwrap();
    let riders = std::mem::take(&mut app.world_mut().resource_mut::<crate::RideView>().riders);
    let mut view = crate::RideView::new(route);
    view.riders = riders;
    app.insert_resource(view);
    let at = Vec3::new(eye[0] as f32, 8.0, eye[1] as f32);
    app.world_mut()
        .spawn((FollowCamera, GlobalTransform::from_translation(at)));
    // Only the coarse tiles have come.
    {
        let mut fv = app.world_mut().resource_mut::<FarView>();
        fv.clear();
        for l2 in l1.iter().map(LodName::parent).collect::<HashSet<_>>() {
            let mut t = LodTile::empty(l2);
            t.heights.fill(30.0);
            fv.insert(t);
        }
    }
    let shown = |a: &App| a.world().resource::<FarViewMeshes>().shown_l2;
    let mut seen = Vec::new();
    far_until(&mut app, &mut seen, |a| {
        let s = a.world().resource::<TileStreamer>();
        s.loaded.len() >= tiles && shown(a) > 0 && !s.builds()
    });
    assert_eq!(far_over_rider(&mut app), [], "over the rider's road");
    assert!(shown(&app) > 0, "drawn where the ground ends");
    let ground = |a: &App| a.world().resource::<crate::lod_blend::LodBlend>().ground;
    assert!(ground(&app).covers(eye));
    // The finer tiles come one after the other.
    for n in l1 {
        let t = build_tile(n, &[&src]);
        app.world_mut().resource_mut::<FarView>().insert(t);
        let want = app.world().resource::<FarView>().len();
        far_until(&mut app, &mut seen, |a| {
            let (l1, l2) = a.world().resource::<FarViewMeshes>().built();
            l1 + l2 == want
        });
        app.update();
        assert_eq!(far_over_rider(&mut app), [], "after {}", n.name());
    }
    assert_eq!(ground(&app), Default::default(), "nothing left out now");
}

/// The far view's sub-meshes now.
fn far_subs(app: &mut App) -> HashSet<Entity> {
    let w = app.world_mut();
    w.query_filtered::<Entity, With<FarViewSub>>()
        .iter(w)
        .collect()
}

/// Updates until `done` (the meshes are built on the task pool), bounded
/// by wall time; each frame's sub-mesh count into `seen`.
fn far_until(app: &mut App, seen: &mut Vec<usize>, mut done: impl FnMut(&App) -> bool) {
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(120) {
        app.update();
        seen.push(far_subs(app).len());
        if done(app) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("the far view's meshes were not built in time");
}

/// The user's log of 2026-12-14 (Black Forest north as a streamed grid
/// in the browser): every tile the page streamed in or out rebuilt the
/// far view's ~8000 meshes – despawned at once and built again in
/// batches, "far view" flipping between 82.8 MB in 8133 meshes and 16 –
/// 64 MB every 2 – 4 s, the frame rate at 3 – 5 fps. A grid member's
/// streamed tiles change nothing far now, and a real rebuild (a new world
/// set) replaces the meshes tile by tile, never leaving the far view half
/// empty.
#[test]
fn streamed_grid_tiles_never_rebuild_the_far_view() {
    let pkg = package();
    let mut app = far_app(&pkg);
    let tiles = app.world().resource::<FarView>().len();
    assert!(tiles >= 4, "{tiles}");
    let mut seen = Vec::new();
    far_until(&mut app, &mut seen, |a| {
        a.world().resource::<FarViewMeshes>().built().0 == tiles
    });
    for _ in 0..5 {
        app.update();
    }
    let before = far_subs(&mut app);
    assert!(!before.is_empty());
    let rebuilt = app.world().resource::<FarViewMeshes>().rebuilt;
    {
        let set = app.world().resource::<PackageWorld>().set.clone();
        let replaced = app.world().resource::<FarView>().replaced(&set);
        assert_eq!(replaced, vec![true], "the grid member is the pyramid's");
        assert!(!follows_streamed_tiles(&set, &replaced));
        assert!(!set.far_complete(), "no coarse far level of its own");
    }
    // The page publishes streamed tiles, again and again.
    for _ in 0..6 {
        {
            let mut pw = app.world_mut().resource_mut::<PackageWorld>();
            Arc::make_mut(&mut pw.set).update_tiles(0, Arc::new(pkg.clone()));
        }
        for _ in 0..10 {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(far_subs(&mut app), before, "the same meshes");
        assert_eq!(app.world().resource::<FarViewMeshes>().rebuilt, rebuilt);
    }
    // A new world set (another generation): rebuilt tile by tile – the
    // far view never loses meshes on the way.
    {
        let mut pw = app.world_mut().resource_mut::<PackageWorld>();
        let keys: Vec<TileKey> = pkg.tiles.keys().copied().collect();
        Arc::make_mut(&mut pw.set).set_tile_keys(0, keys);
    }
    let full = before.len();
    let mut seen = Vec::new();
    far_until(&mut app, &mut seen, |a| {
        a.world().resource::<FarViewMeshes>().rebuilt >= rebuilt + tiles as u64
    });
    assert!(seen.iter().all(|n| *n >= full), "{seen:?} below {full}");
    assert!(far_subs(&mut app).is_disjoint(&before), "new meshes");

    // A package built with the local rule (not the pyramid's) draws its
    // resident tiles far: they still count.
    let mut local = pkg.clone();
    local.set_projection(Projection::local(pkg.origin.0, pkg.origin.1));
    let set = WorldSet::new("local", Arc::new(local));
    let replaced = app.world().resource::<FarView>().replaced(&set);
    assert!(follows_streamed_tiles(&set, &replaced));
}
