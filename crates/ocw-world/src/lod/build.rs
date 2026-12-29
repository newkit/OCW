//! Building the pyramid's tiles (spec 4.7.4 S-3b): L1 from whatever covers
//! its points – the level-0 tiles of a package first, a DEM with a land
//! cover outside the built areas – L2 from 16 L1 tiles and L3 from 16 L2
//! tiles (spec 4.7.4 Q12, [`build_coarse`]).
//!
//! The sources are [`GroundSource`]s tried in order per point, so an L1 at
//! the edge of a built area takes the built tiles where they are and the
//! DEM beyond; [`PackageGround`] reads a package (on the grid or the local
//! rule), the world builder adds the DEM's.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use super::{CELLS, Ground, LodName, LodTile, N, NO_DATA, RASTER, SUB, Sources};
use crate::geo::{Projection, UtmFrame, UtmZone};
use crate::landuse::{LandClass, LandUseTile};
use crate::package::{Tile, TileKey, WorldPackage};

/// What covers a point of a pyramid tile (see the module docs).
pub trait GroundSource {
    /// The terrain height at easting / northing `(e, n)` of `zone`.
    fn height(&self, zone: UtmZone, e: f64, n: f64) -> Option<f32>;
    /// The ground there ([`Ground::NONE`] for covered ground without land
    /// use; `None`: not covered).
    fn ground(&self, zone: UtmZone, e: f64, n: f64) -> Option<Ground>;
    /// Seasonal tint maps: how many.
    fn seasons(&self) -> usize {
        0
    }
    /// The satellite colour of each season at the point into `out`
    /// (`false`: none here).
    fn satellite(&self, _zone: UtmZone, _e: f64, _n: f64, _out: &mut [[f64; 3]]) -> bool {
        false
    }
    /// What the source is (level-0 tiles, a DEM).
    fn kind(&self) -> Sources;
}

/// Water's class code.
const WATER: u8 = LandClass::Water as u8;

/// A tile of `name` from `layers` (the first that covers a point wins).
/// Vertices nothing covers stay NaN.
pub fn build_tile(name: LodName, layers: &[&dyn GroundSource]) -> LodTile {
    let mut t = LodTile::empty(name);
    let z = name.zone;
    for k in 0..N {
        for i in 0..N {
            let (e, n) = name.vertex_en(i, k);
            for l in layers {
                if let Some(h) = l.height(z, e, n) {
                    t.heights[k * N + i] = h;
                    merge(&mut t.sources, l.kind());
                    break;
                }
            }
        }
    }
    // The ground raster, remembering which layer gave each point (for its
    // satellite colour).
    let mut from = vec![u8::MAX; RASTER * RASTER];
    for r in 0..RASTER {
        for c in 0..RASTER {
            let (e, n) = name.raster_en(c, r);
            for (li, l) in layers.iter().enumerate() {
                if let Some(mut g) = l.ground(z, e, n) {
                    // Level-0 ground without land use (a package's land use
                    // ends at its region's border) takes the class of the
                    // next layer that has one (the land cover map), so the
                    // far view does not show a plain green field there.
                    if unclassed(g.class)
                        && let Some(h) = layers[li + 1..]
                            .iter()
                            .filter_map(|m| m.ground(z, e, n))
                            .find(|h| !unclassed(h.class))
                    {
                        g = h;
                    }
                    let j = r * RASTER + c;
                    t.classes[j] = g.class;
                    t.density[j] = g.density;
                    t.broadleaf[j] = g.broadleaf;
                    from[j] = li as u8;
                    break;
                }
            }
        }
    }
    // Satellite colours: per vertex the mean of its 4 × 4 non-water
    // points, per season, from the first layer with maps.
    let seasons = layers
        .iter()
        .map(|l| l.seasons())
        .find(|&s| s > 0)
        .unwrap_or(0);
    if seasons > 0 {
        let mut maps = vec![vec![[0u8; 3]; N * N]; seasons];
        let mut buf = vec![[0.0f64; 3]; seasons];
        for k in 0..N {
            for i in 0..N {
                let mut sum = vec![[0.0f64; 3]; seasons];
                let mut count = 0usize;
                for b in 0..SUB {
                    for a in 0..SUB {
                        let (c, r) = (SUB * i + a, SUB * k + b);
                        let j = r * RASTER + c;
                        let li = from[j];
                        if li == u8::MAX || t.classes[j] == WATER {
                            continue;
                        }
                        let l = layers[li as usize];
                        if l.seasons() != seasons {
                            continue;
                        }
                        let (e, n) = name.raster_en(c, r);
                        if l.satellite(z, e, n, &mut buf) {
                            for (acc, v) in sum.iter_mut().zip(&buf) {
                                for q in 0..3 {
                                    acc[q] += v[q];
                                }
                            }
                            count += 1;
                        }
                    }
                }
                if count > 0 {
                    t.satellite[k * N + i] = true;
                    for (m, s) in maps.iter_mut().zip(&sum) {
                        m[k * N + i] =
                            s.map(|v| (v / count as f64).round().clamp(0.0, 255.0) as u8);
                    }
                }
            }
        }
        if t.satellite.iter().any(|&b| b) {
            t.seasons = maps;
        }
    }
    t.sea = has_sea(&t);
    t
}

/// A class that says nothing about the ground (no land use there).
fn unclassed(class: u8) -> bool {
    class == LandClass::Default as u8 || class == super::NO_DATA
}

fn merge(a: &mut Sources, b: Sources) {
    a.level0 |= b.level0;
    a.dem |= b.dem;
}

/// Sea in a tile: a water point whose nearest vertex lies at or below
/// 0.5 m (the builder's sea is carved to −2 m; lakes keep their level).
fn has_sea(t: &LodTile) -> bool {
    (0..RASTER * RASTER).any(|j| {
        if t.classes[j] != WATER {
            return false;
        }
        let (c, r) = (j % RASTER, j / RASTER);
        let (i, k) = ((c / SUB).min(N - 1), (r / SUB).min(N - 1));
        t.heights[k * N + i] <= 0.5
    })
}

/// An L2 tile from the L1 tiles of its square (see [`build_coarse`]).
pub fn build_l2(
    name: LodName,
    l1: &dyn Fn(&LodName) -> Option<Arc<LodTile>>,
    fallback: &[&dyn GroundSource],
) -> LodTile {
    assert_eq!(name.level, super::Level::L2);
    build_coarse(name, l1, fallback)
}

/// A coarse tile – an L2 from its 16 L1 tiles, an L3 (spec 4.7.4 Q12)
/// from its 16 L2 tiles – and the ring of finer tiles around it for the
/// raster's border, `fallback` where no finer tile covers a point (the DEM
/// beyond the built areas). Heights are the finer vertices on the coarse
/// lines (so an L2 has the level-0 samples on its 400 m lines, an L3 the
/// L2's on its 1.6 km lines); a raster point takes the most common class
/// of the 4 × 4 finer points in it, the mean density and broadleaf share;
/// a vertex's satellite colour is the mean of the finer vertices around
/// it; the skirts how far the finer edge falls below the coarse one.
pub fn build_coarse(
    name: LodName,
    finer: &dyn Fn(&LodName) -> Option<Arc<LodTile>>,
    fallback: &[&dyn GroundSource],
) -> LodTile {
    let fl = name
        .level
        .finer()
        .expect("a coarse level (L2, L3) has a finer one");
    let l1 = finer;
    let (size_k, fine_k) = (name.level.size_km(), fl.size_km());
    let mut t = LodTile::empty(name);
    let cache: RefCell<HashMap<LodName, Option<Arc<LodTile>>>> = RefCell::new(HashMap::new());
    let get = |dx: i32, dk: i32| -> Option<Arc<LodTile>> {
        // The finer tile dx east, dk south of the north-west one.
        let nm = LodName {
            level: fl,
            zone: name.zone,
            e_km: name.e_km + fine_k * dx,
            n_km: name.n_km + size_k - fine_k - fine_k * dk,
        };
        cache
            .borrow_mut()
            .entry(nm)
            .or_insert_with(|| l1(&nm))
            .clone()
    };
    // Global L1 vertex index g (0 … 160 across the L2) → the (tile, local)
    // places of that vertex: on an L1 border both tiles hold it.
    let split = |g: i32| -> Vec<(i32, usize)> {
        let tile = g.div_euclid(CELLS as i32);
        let local = (g - tile * CELLS as i32) as usize;
        let mut v = vec![(tile, local)];
        if local == 0 {
            v.push((tile - 1, CELLS));
        }
        v
    };
    let z = name.zone;
    let mut seasons = 0usize;
    for k in 0..N {
        for i in 0..N {
            let mut found = None;
            for &(tx, li) in &split(4 * i as i32) {
                for &(tk, lk) in &split(4 * k as i32) {
                    if found.is_none()
                        && let Some(l) = get(tx, tk)
                        && l.height(li, lk).is_finite()
                    {
                        seasons = seasons.max(l.seasons.len());
                        found = Some((l.height(li, lk), l.sources));
                    }
                }
            }
            match found {
                Some((h, src)) => {
                    t.heights[k * N + i] = h;
                    merge(&mut t.sources, src);
                }
                None => {
                    let (e, n) = name.vertex_en(i, k);
                    for f in fallback {
                        if let Some(h) = f.height(z, e, n) {
                            t.heights[k * N + i] = h;
                            merge(&mut t.sources, f.kind());
                            break;
                        }
                    }
                }
            }
        }
    }
    // The ground raster: L2 cell c spans the L1 raster points 4(c − 2) …
    // 4(c − 2) + 3 counted from the L2's west edge (25 m each).
    for r in 0..RASTER {
        for c in 0..RASTER {
            let mut counts = [0u16; 256];
            let (mut dsum, mut dn, mut bsum, mut bn, mut any) = (0u32, 0u32, 0u32, 0u32, false);
            for b in 0..SUB {
                for a in 0..SUB {
                    let gx = SUB as i32 * (c as i32 - 2) + a as i32;
                    let gz = SUB as i32 * (r as i32 - 2) + b as i32;
                    let (tx, tk) = (
                        gx.div_euclid(super::CELLS as i32 * SUB as i32),
                        gz.div_euclid(super::CELLS as i32 * SUB as i32),
                    );
                    let Some(l) = get(tx, tk) else { continue };
                    let lc = (gx - tx * (CELLS * SUB) as i32) as usize + super::RASTER_OFF;
                    let lr = (gz - tk * (CELLS * SUB) as i32) as usize + super::RASTER_OFF;
                    let g = l.ground(lc, lr);
                    any = true;
                    counts[g.class as usize] += 1;
                    if g.density != NO_DATA {
                        dsum += u32::from(g.density);
                        dn += 1;
                    }
                    if g.broadleaf != NO_DATA {
                        bsum += u32::from(g.broadleaf);
                        bn += 1;
                    }
                }
            }
            let j = r * RASTER + c;
            if any {
                // The most common class (ties: the lower code, stable).
                let best = (0..256)
                    .max_by_key(|&q| (counts[q], std::cmp::Reverse(q)))
                    .unwrap();
                t.classes[j] = best as u8;
                t.density[j] = dsum.checked_div(dn).map_or(NO_DATA, |v| v as u8);
                t.broadleaf[j] = bsum.checked_div(bn).map_or(NO_DATA, |v| v as u8);
            } else {
                let (e, n) = name.raster_en(c, r);
                for f in fallback {
                    if let Some(g) = f.ground(z, e, n) {
                        t.classes[j] = g.class;
                        t.density[j] = g.density;
                        t.broadleaf[j] = g.broadleaf;
                        break;
                    }
                }
            }
        }
    }
    // Satellite colours: the mean of the L1 vertices 4i − 2 … 4i + 1.
    if seasons > 0 {
        let mut maps = vec![vec![[0u8; 3]; N * N]; seasons];
        for k in 0..N {
            for i in 0..N {
                let mut sum = vec![[0u32; 3]; seasons];
                let mut count = 0u32;
                for b in 0..SUB as i32 {
                    for a in 0..SUB as i32 {
                        let gx = 4 * i as i32 + a - 2;
                        let gz = 4 * k as i32 + b - 2;
                        let (tx, tk) = (gx.div_euclid(CELLS as i32), gz.div_euclid(CELLS as i32));
                        let Some(l) = get(tx, tk) else { continue };
                        if l.seasons.len() != seasons {
                            continue;
                        }
                        let (li, lk) = (
                            (gx - tx * CELLS as i32) as usize,
                            (gz - tk * CELLS as i32) as usize,
                        );
                        if !l.satellite[lk * N + li] {
                            continue;
                        }
                        for (s, m) in sum.iter_mut().zip(&l.seasons) {
                            for q in 0..3 {
                                s[q] += u32::from(m[lk * N + li][q]);
                            }
                        }
                        count += 1;
                    }
                }
                if count > 0 {
                    t.satellite[k * N + i] = true;
                    for (m, s) in maps.iter_mut().zip(&sum) {
                        m[k * N + i] = s.map(|v| ((v + count / 2) / count) as u8);
                    }
                }
            }
        }
        if t.satellite.iter().any(|&b| b) {
            t.seasons = maps;
        }
    }
    let any_sea = (0..4).any(|dk| (0..4).any(|dx| get(dx, dk).is_some_and(|l| l.sea)));
    t.sea = any_sea || has_sea(&t);
    // The skirts: along each sub-square's four edges, how far the L1
    // vertices (100 m) fall below the L2 edge between its 400 m vertices.
    let l1_height = |gx: i32, gz: i32| -> Option<f32> {
        for &(tx, li) in &split(gx) {
            for &(tk, lk) in &split(gz) {
                if let Some(l) = get(tx, tk)
                    && l.height(li, lk).is_finite()
                {
                    return Some(l.height(li, lk));
                }
            }
        }
        let (e, n) = (
            name.rect_m()[0] + f64::from(gx) * fl.spacing_m(),
            name.rect_m()[3] - f64::from(gz) * fl.spacing_m(),
        );
        fallback.iter().find_map(|f| f.height(z, e, n))
    };
    let l2_at = |gx: i32, gz: i32| -> Option<f32> {
        // Along a 400 m line: the lerp of the two L2 vertices.
        let (i0, k0) = (gx.div_euclid(4), gz.div_euclid(4));
        let (fx, fz) = (gx.rem_euclid(4) as f32 / 4.0, gz.rem_euclid(4) as f32 / 4.0);
        let h = |i: i32, k: i32| {
            let (i, k) = (
                i.clamp(0, CELLS as i32) as usize,
                k.clamp(0, CELLS as i32) as usize,
            );
            t.height(i, k)
        };
        let v = if fx > 0.0 {
            h(i0, k0) + (h(i0 + 1, k0) - h(i0, k0)) * fx
        } else {
            h(i0, k0) + (h(i0, k0 + 1) - h(i0, k0)) * fz
        };
        v.is_finite().then_some(v)
    };
    let mut skirts = [0u16; 16];
    for sk in 0..4i32 {
        for sx in 0..4i32 {
            let (x0, z0) = (40 * sx, 40 * sk);
            let mut deep = 0.0f32;
            for j in 0..=40 {
                for (gx, gz) in [
                    (x0 + j, z0),
                    (x0 + j, z0 + 40),
                    (x0, z0 + j),
                    (x0 + 40, z0 + j),
                ] {
                    if let (Some(a), Some(b)) = (l2_at(gx, gz), l1_height(gx, gz)) {
                        deep = deep.max(a - b);
                    }
                }
            }
            skirts[(sk * 4 + sx) as usize] = deep.ceil().clamp(0.0, 65535.0) as u16;
        }
    }
    t.skirts = skirts;
    t
}

/// How far an L1 sub-square's edge rises above the L2 edge that may meet
/// it (m): along each 400 m segment of its edges, the highest 100 m vertex
/// above the lower of the segment's ends (an L2 has the L1's heights at
/// its 400 m vertices, its edge lies between them). The renderer hangs
/// the L1 sub-mesh's skirts this much deeper.
pub fn l1_rise(t: &LodTile, sx: usize, sk: usize) -> f32 {
    let (x0, z0) = (10 * sx, 10 * sk);
    let mut rise = 0.0f32;
    // Segments [4m, 4m + 4] touching the sub-square's edges.
    let seg = |a: usize, along_x: bool, fixed: usize| -> f32 {
        let h = |q: usize| {
            if along_x {
                t.height(q.min(CELLS), fixed)
            } else {
                t.height(fixed, q.min(CELLS))
            }
        };
        let s0 = a - a % 4;
        let (ha, hb) = (h(s0), h((s0 + 4).min(CELLS)));
        let low = ha.min(hb);
        (s0..=(s0 + 4).min(CELLS))
            .map(|q| h(q) - low)
            .filter(|d| d.is_finite())
            .fold(0.0, f32::max)
    };
    for j in 0..=10 {
        for (along_x, a, fixed) in [
            (true, x0 + j, z0),
            (true, x0 + j, z0 + 10),
            (false, z0 + j, x0),
            (false, z0 + j, x0 + 10),
        ] {
            rise = rise.max(seg(a.min(CELLS), along_x, fixed));
        }
    }
    rise
}

/// A package's season maps by tile and season, read once.
type SeasonMaps = HashMap<(TileKey, usize), Option<Arc<Vec<[u8; 3]>>>>;

/// The level-0 tiles of a package as a [`GroundSource`]: heights from its
/// tiles (exact samples on the grid's lines for a UTM package of the same
/// zone; bilinear otherwise), the land class, forest and seasonal tints of
/// the tile under a point (as the far terrain samples them).
pub struct PackageGround<'a> {
    pkg: &'a WorldPackage,
    proj: Projection,
    /// The package's UTM frame when it is UTM (exact metres in its zone).
    utm: Option<UtmFrame>,
    size: f64,
    maps: RefCell<SeasonMaps>,
    classes: RefCell<HashMap<TileKey, Arc<[LandClass]>>>,
}

impl<'a> PackageGround<'a> {
    pub fn new(pkg: &'a WorldPackage) -> Self {
        let proj = pkg.projection();
        let utm = match proj {
            Projection::Utm(u) => Some(u),
            Projection::Local(_) => None,
        };
        Self {
            pkg,
            proj,
            utm,
            size: f64::from(pkg.tile_size_m),
            maps: RefCell::new(HashMap::new()),
            classes: RefCell::new(HashMap::new()),
        }
    }

    /// The package's metres of easting / northing `(e, n)` in `zone`.
    pub fn local(&self, zone: UtmZone, e: f64, n: f64) -> [f64; 2] {
        match self.utm {
            Some(u) if u.zone == zone => [e - u.easting0, u.northing0 - n],
            _ => {
                let (lat, lon) = zone.inverse(e, n);
                self.proj.project(lat, lon)
            }
        }
    }

    /// The land classes of a tile as its ground is drawn: a pond that dried
    /// up is land ([`ground_classes`]).
    ///
    /// [`ground_classes`]: crate::looks::ground_map::ground_classes
    fn classes(&self, tile: &Tile, lu: &LandUseTile, cells: u32) -> Arc<[LandClass]> {
        /// So many tiles are kept.
        const KEPT: usize = 64;
        let mut all = self.classes.borrow_mut();
        if all.len() >= KEPT && !all.contains_key(&tile.key) {
            all.clear();
        }
        let of = || crate::looks::ground_map::ground_classes(self.pkg, tile, lu, cells);
        (all.entry(tile.key).or_insert_with(|| of().into())).clone()
    }

    fn map(&self, key: TileKey, season: usize) -> Option<Arc<Vec<[u8; 3]>>> {
        self.maps
            .borrow_mut()
            .entry((key, season))
            .or_insert_with(|| {
                self.pkg
                    .look
                    .seasons
                    .as_ref()?
                    .map(key, season)
                    .map(Arc::new)
            })
            .clone()
    }
}

impl GroundSource for PackageGround<'_> {
    fn height(&self, zone: UtmZone, e: f64, n: f64) -> Option<f32> {
        let [x, z] = self.local(zone, e, n);
        let key = TileKey::containing([x, z], self.size);
        // A point on the east or south edge of the package's last tile
        // belongs to that tile (its last samples).
        let eps = 1e-6;
        let o = key.origin(self.size);
        let mut keys = vec![key];
        if x - o[0] < eps {
            keys.push(TileKey {
                x: key.x - 1,
                ..key
            });
        }
        if z - o[1] < eps {
            keys.push(TileKey {
                z: key.z - 1,
                ..key
            });
            if x - o[0] < eps {
                keys.push(TileKey {
                    x: key.x - 1,
                    z: key.z - 1,
                });
            }
        }
        keys.into_iter().find_map(|k| {
            let t = self.pkg.tiles.get(&k)?;
            (!t.heights.is_empty()).then(|| sample(self.pkg, t, x, z))
        })
    }

    fn ground(&self, zone: UtmZone, e: f64, n: f64) -> Option<Ground> {
        let [x, z] = self.local(zone, e, n);
        let key = TileKey::containing([x, z], self.size);
        let tile = self.pkg.tiles.get(&key)?;
        let o = key.origin(self.size);
        let Some((lu, cells)) = self
            .pkg
            .landuse
            .as_ref()
            .and_then(|l| Some((l.tiles.get(&key)?, l.cells)))
        else {
            return Some(Ground::NONE);
        };
        let classes = self.classes(tile, lu, cells);
        let cells = cells as usize;
        let cs = self.size / cells as f64;
        let c = (((x - o[0]) / cs).floor().max(0.0) as usize).min(cells - 1);
        let r = (((z - o[1]) / cs).floor().max(0.0) as usize).min(cells - 1);
        let class = classes[r * cells + c] as u8;
        let forest = crate::trees::tile_forest(self.pkg, key)
            .and_then(|(f, nc)| f.at(key, self.size, nc, x, z));
        Some(Ground {
            class,
            density: forest.map_or(NO_DATA, |f| f.density),
            broadleaf: forest.and_then(|f| f.broadleaf).unwrap_or(NO_DATA),
        })
    }

    fn seasons(&self) -> usize {
        self.pkg
            .look
            .seasons
            .as_ref()
            .map_or(0, |s| s.seasons.len())
    }

    fn satellite(&self, zone: UtmZone, e: f64, n: f64, out: &mut [[f64; 3]]) -> bool {
        let Some(s) = self.pkg.look.seasons.as_ref() else {
            return false;
        };
        let [x, z] = self.local(zone, e, n);
        let key = TileKey::containing([x, z], self.size);
        if !self.pkg.tiles.contains_key(&key) {
            return false;
        }
        let o = key.origin(self.size);
        let (u, v) = (
            ((x - o[0]) / self.size).clamp(0.0, 1.0),
            ((z - o[1]) / self.size).clamp(0.0, 1.0),
        );
        for (i, slot) in out.iter_mut().enumerate().take(s.seasons.len()) {
            let Some(m) = self.map(key, i) else {
                return false;
            };
            *slot = bilinear(&m, s.cells as usize, u, v);
        }
        true
    }

    fn kind(&self) -> Sources {
        Sources {
            level0: true,
            dem: false,
        }
    }
}

/// The bilinear height of `tile` at `(x, z)` (package metres, clamped to
/// the tile): exactly the sample on the grid's points.
fn sample(pkg: &WorldPackage, tile: &crate::package::Tile, x: f64, z: f64) -> f32 {
    let size = f64::from(pkg.tile_size_m);
    let o = tile.key.origin(size);
    let n = pkg.samples as usize;
    let s = pkg.spacing_m();
    let (fx, fz) = (
        ((x - o[0]) / s).clamp(0.0, (n - 1) as f64),
        ((z - o[1]) / s).clamp(0.0, (n - 1) as f64),
    );
    let (i, k) = ((fx as usize).min(n - 2), (fz as usize).min(n - 2));
    let (tx, tz) = (fx - i as f64, fz - k as f64);
    let h = |i: usize, k: usize| f64::from(tile.heights[k * n + i]);
    let top = h(i, k) * (1.0 - tx) + h(i + 1, k) * tx;
    let bottom = h(i, k + 1) * (1.0 - tx) + h(i + 1, k + 1) * tx;
    (top * (1.0 - tz) + bottom * tz) as f32
}

/// The bilinear colour of a `cells²` map at a fraction `(u, v)` of the tile
/// (as the renderer's satellite map samples it).
pub fn bilinear(rgb: &[[u8; 3]], n: usize, u: f64, v: f64) -> [f64; 3] {
    let fx = (u * n as f64 - 0.5).clamp(0.0, (n - 1) as f64);
    let fy = (v * n as f64 - 0.5).clamp(0.0, (n - 1) as f64);
    let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(n - 1), (y0 + 1).min(n - 1));
    let (tx, ty) = (fx - x0 as f64, fy - y0 as f64);
    let p = |x: usize, y: usize| rgb[y * n + x].map(f64::from);
    let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
    std::array::from_fn(|k| {
        let top = a[k] + (b[k] - a[k]) * tx;
        let bot = c[k] + (d[k] - c[k]) * tx;
        top + (bot - top) * ty
    })
}

/// The L1 tiles a package touches (its tiles' squares, in `zone`).
pub fn l1_of_package(pkg: &WorldPackage, zone: UtmZone) -> Vec<LodName> {
    let g = PackageGround::new(pkg);
    let size = f64::from(pkg.tile_size_m);
    let mut out = std::collections::BTreeSet::new();
    for key in pkg.tiles.keys() {
        let o = key.origin(size);
        // The tile's corners (1 m inside) and centre, in the zone.
        let (a, b) = (1.0 / size, 1.0 - 1.0 / size);
        for (dx, dz) in [(a, a), (b, a), (a, b), (b, b), (0.5, 0.5)] {
            let (lat, lon) = g.proj.unproject([o[0] + dx * size, o[1] + dz * size]);
            let (e, n) = zone.forward(lat, lon);
            out.insert(LodName::containing(super::Level::L1, zone, e, n));
        }
    }
    out.into_iter().collect()
}
