//! What storing every placed object in its tile would cost (spec 4.8.10
//! Q6 (b), measured in W1): the objects the apps place themselves today –
//! the tree grid, the plantation and vine rows, the field stands, the
//! street lamps – counted with the apps' own placement functions
//! ([`ocw_world::road_clear::tile_plants`], [`ocw_world::lamps::package_lamps`])
//! and written as the compact section Q6 describes: per object its kind,
//! its position in the tile in cm, its rotation, scale and variant, sorted
//! by kind and position, the positions delta-coded as varints, deflated
//! ([`encode`]). The tiles are grouped by what covers most of them (forest,
//! farmland, town, other: [`TileClass`]). The mapped trees (section `VEGE`)
//! and the ground detail (drawn by `ocw-render`, changing with the season)
//! are not counted.

use std::collections::BTreeMap;

use ocw_world::landuse::LandClass;
use ocw_world::package::{TileKey, WorldPackage};
use ocw_world::road_clear::Source;
use serde::Serialize;

/// What covers most of a tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TileClass {
    Forest,
    Farmland,
    Town,
    Other,
}

impl TileClass {
    pub fn of(c: LandClass) -> Self {
        use LandClass::*;
        match c {
            Forest | Scrub => Self::Forest,
            Farmland | Meadow | Orchard | Vineyard => Self::Farmland,
            Residential | Commercial | Industrial => Self::Town,
            _ => Self::Other,
        }
    }
}

/// The tile class of `key`: the class of most of its land-use cells.
pub fn tile_class(pkg: &WorldPackage, key: TileKey) -> TileClass {
    let Some(t) = pkg.landuse.as_ref().and_then(|l| l.tiles.get(&key)) else {
        return TileClass::Other;
    };
    let mut n: BTreeMap<TileClass, usize> = BTreeMap::new();
    for &c in &t.classes {
        *n.entry(TileClass::of(c)).or_default() += 1;
    }
    n.into_iter()
        .max_by_key(|&(c, k)| (k, std::cmp::Reverse(c)))
        .map_or(TileClass::Other, |(c, _)| c)
}

/// One object of the compact section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Object {
    pub kind: u8,
    /// Position in the tile (cm from its origin).
    pub z_cm: u32,
    pub x_cm: u32,
    pub rotation: u8,
    pub scale: u8,
    pub variant: u8,
}

fn varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// The section's bytes for a tile's objects (raw, then deflated).
pub fn encode(objects: &mut [Object]) -> (usize, Vec<u8>) {
    objects.sort_unstable();
    let mut raw = Vec::with_capacity(objects.len() * 8 + 8);
    varint(objects.len() as u64, &mut raw);
    let (mut kind, mut z, mut x) = (u8::MAX, 0u32, 0u32);
    for o in objects.iter() {
        if o.kind != kind {
            // A new kind: positions restart.
            raw.push(0xff);
            raw.push(o.kind);
            kind = o.kind;
            z = 0;
            x = 0;
        }
        varint(u64::from(o.z_cm - z), &mut raw);
        // x as a zigzag delta within the row of equal z.
        let dx = i64::from(o.x_cm) - i64::from(if o.z_cm == z { x } else { 0 });
        varint(((dx << 1) ^ (dx >> 63)) as u64, &mut raw);
        raw.extend_from_slice(&[o.rotation, o.scale, o.variant]);
        z = o.z_cm;
        x = o.x_cm;
    }
    let packed = miniz_oxide::deflate::compress_to_vec(&raw, 9);
    (raw.len(), packed)
}

/// The kind code of a plant source.
fn kind_of(s: Source) -> Option<u8> {
    Some(match s {
        Source::Grid | Source::Placeholder => 1,
        Source::TreeRow | Source::MappedTree | Source::StoredTree | Source::StoredTrunk => {
            return None;
        }
        Source::RowPlant => 2,
        Source::VineRow => 3,
        Source::Stand => 4,
    })
}

/// A lamp's kind code.
const LAMP: u8 = 5;

fn hash(x: u32, z: u32) -> u8 {
    let mut h = u64::from(x).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ u64::from(z);
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (h >> 56) as u8
}

/// A tile's objects as the apps place them today.
pub fn tile_objects(
    pkg: &WorldPackage,
    key: TileKey,
    lamps: &[ocw_world::lamps::Lamp],
) -> Vec<Object> {
    let size = f64::from(pkg.tile_size_m);
    let o = key.origin(size);
    let cm = |v: f64, o: f64| ((v - o) * 100.0).round().clamp(0.0, size * 100.0) as u32;
    let mut out = Vec::new();
    let mut stands: std::collections::BTreeSet<(u32, u32)> = Default::default();
    for p in ocw_world::road_clear::tile_plants(pkg, key) {
        let Some(kind) = kind_of(p.source) else {
            continue;
        };
        let (x, z) = (cm(p.foot[0], o[0]), cm(p.foot[2], o[1]));
        if kind == 4 {
            // A stand is one object per field cell (the test's nine points
            // round its centre): keep the cell's 5 m square once.
            if !stands.insert((x / 500, z / 500)) {
                continue;
            }
        }
        out.push(Object {
            kind,
            z_cm: z,
            x_cm: x,
            rotation: hash(x, z),
            scale: (p.shape.height_m * 4.0).round().clamp(0.0, 255.0) as u8,
            variant: p.species.map_or(0, |s| s as u8),
        });
    }
    for l in lamps {
        let (x, z) = (
            cm(f64::from(l.foot[0]), o[0]),
            cm(f64::from(l.foot[2]), o[1]),
        );
        let a = l.toward[1].atan2(l.toward[0]);
        out.push(Object {
            kind: LAMP,
            z_cm: z,
            x_cm: x,
            rotation: ((a / std::f32::consts::TAU + 0.5) * 255.0) as u8,
            scale: (l.height_m * 4.0) as u8,
            variant: 0,
        });
    }
    out
}

/// Per tile class: the tiles, objects and bytes.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ClassSize {
    pub tiles: usize,
    pub objects: u64,
    pub max_objects: usize,
    pub raw_bytes: u64,
    pub packed_bytes: u64,
    /// Packed bytes of the largest tile and the 90th percentile.
    pub max_tile_bytes: usize,
    pub p90_tile_bytes: usize,
}

/// The estimate for a package.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SizeReport {
    pub classes: BTreeMap<TileClass, ClassSize>,
    pub tiles: usize,
    pub objects: u64,
    pub packed_bytes: u64,
}

impl SizeReport {
    pub fn text(&self, package_bytes: Option<u64>) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        let _ = writeln!(
            s,
            "objects placed by the apps today: {} in {} tiles, {:.1} MB as a compact section ({:.2} bytes an object){}",
            self.objects,
            self.tiles,
            self.packed_bytes as f64 / 1e6,
            self.packed_bytes as f64 / self.objects.max(1) as f64,
            package_bytes.map_or(String::new(), |b| format!(
                "; the package is {:.1} MB: +{:.0} %",
                b as f64 / 1e6,
                100.0 * self.packed_bytes as f64 / b.max(1) as f64
            ))
        );
        for (c, z) in &self.classes {
            let _ = writeln!(
                s,
                "  {c:?}: {} tiles, {:.0} objects a tile (max {}), {:.1} kB a tile packed (p90 {:.1}, max {:.1}; raw {:.1}), {:.2} bytes an object",
                z.tiles,
                z.objects as f64 / z.tiles.max(1) as f64,
                z.max_objects,
                z.packed_bytes as f64 / z.tiles.max(1) as f64 / 1e3,
                z.p90_tile_bytes as f64 / 1e3,
                z.max_tile_bytes as f64 / 1e3,
                z.raw_bytes as f64 / z.tiles.max(1) as f64 / 1e3,
                z.packed_bytes as f64 / z.objects.max(1) as f64
            );
        }
        s
    }
}

/// Measures every tile of `pkg` (on all cores).
pub fn measure(pkg: &WorldPackage) -> SizeReport {
    let keys: Vec<TileKey> = pkg.tiles.keys().copied().collect();
    let lamps = ocw_world::lamps::package_lamps(pkg);
    let none = Vec::new();
    let per = crate::par::map(&keys, crate::par::threads(), |&key| {
        let mut objs = tile_objects(pkg, key, lamps.get(&key).unwrap_or(&none));
        let n = objs.len();
        let (raw, packed) = encode(&mut objs);
        (tile_class(pkg, key), n, raw, packed.len())
    });
    let mut r = SizeReport::default();
    let mut sizes: BTreeMap<TileClass, Vec<usize>> = BTreeMap::new();
    for (class, n, raw, packed) in per {
        let c = r.classes.entry(class).or_default();
        c.tiles += 1;
        c.objects += n as u64;
        c.max_objects = c.max_objects.max(n);
        c.raw_bytes += raw as u64;
        c.packed_bytes += packed as u64;
        sizes.entry(class).or_default().push(packed);
        r.tiles += 1;
        r.objects += n as u64;
        r.packed_bytes += packed as u64;
    }
    for (class, mut v) in sizes {
        v.sort_unstable();
        let c = r.classes.get_mut(&class).expect("class");
        c.max_tile_bytes = v.last().copied().unwrap_or(0);
        c.p90_tile_bytes = v[(v.len() * 9 / 10).min(v.len() - 1)];
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_section_codes_sorted_objects_compactly() {
        // A forest tile's grid: 20 000 trees about every 7 m.
        let mut objs: Vec<Object> = (0..20_000u32)
            .map(|i| {
                let (x, z) = ((i % 141) * 707 + i % 13, (i / 141) * 707 + i % 7);
                Object {
                    kind: 1,
                    z_cm: z,
                    x_cm: x,
                    rotation: hash(x, z),
                    scale: 80 + (i % 9) as u8,
                    variant: (i % 3) as u8,
                }
            })
            .collect();
        let (raw, packed) = encode(&mut objs);
        // Sorted by kind, z, x.
        assert!(objs.windows(2).all(|w| w[0] <= w[1]));
        // About 5 – 6 raw bytes an object, less packed: within Q6's 6 – 8.
        assert!(raw < 20_000 * 7, "{raw}");
        assert!(packed.len() < raw, "{} {raw}", packed.len());
        assert!(packed.len() < 20_000 * 6);
        // Nothing: a count only.
        let (raw0, _) = encode(&mut []);
        assert_eq!(raw0, 1);
    }

    #[test]
    fn tiles_take_the_class_of_most_of_their_ground() {
        use ocw_world::road_clear::fixture::world;
        let pkg = world();
        // The fixture is forest everywhere.
        assert_eq!(tile_class(&pkg, TileKey { x: 0, z: 0 }), TileClass::Forest);
        assert_eq!(tile_class(&pkg, TileKey { x: 5, z: 5 }), TileClass::Other);
        assert_eq!(TileClass::of(LandClass::Vineyard), TileClass::Farmland);
        assert_eq!(TileClass::of(LandClass::Commercial), TileClass::Town);
        let r = measure(&pkg);
        assert_eq!(r.tiles, pkg.tiles.len());
        let forest = &r.classes[&TileClass::Forest];
        assert!(forest.objects > 1000, "{r:?}");
        assert!(forest.packed_bytes > 0);
        assert!(r.text(Some(1_000_000)).contains("Forest"));
    }
}
