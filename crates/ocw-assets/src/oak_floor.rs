//! The workshop's oak floor (spec 14 Phase 4, 4O *The oak floor*): warm,
//! natural oak planks 12 – 17 cm wide with staggered end joints, a soft
//! satin sheen and real grain, under the bike stand, in the garage and in
//! the dressing room – in the desktop app and in both browser builds.
//!
//! **The texture** is Poly Haven's *Oak Wood Planks* (Dimitrios Savva,
//! CC0-1.0), pinned with its SHA-256 in `assets/materials.toml`
//! (`workshop_oak`, group *interior*). A 1024² copy of its colour, normal
//! and roughness maps ships in the binary ([`FILES`],
//! `artwork/textures/workshop/`, Git LFS; written from the pins by
//! `ocw-assets materials workshop-floor`), because the material library
//! (BC-compressed KTX2 beside the binary) reaches neither the browser nor
//! a phone's GPU.
//!
//! **The repeat does not show:** the source is a 1.2 m square of 13 plank
//! rows ([`BANDS`]: where its long joints are) without end joints. The
//! floor is not one textured quad but its own planks ([`planks`]): row
//! after row across the room, each row one of the 13 source rows (drawn
//! [`SIZE_M`] per repeat, so a row is 12 – 17 cm wide), cut into planks
//! 0.9 – 2.2 m long whose end joints keep at least [`MIN_STAGGER`] from the
//! neighbouring row's, every plank from its own stretch of the source row
//! and slightly tinted (vertex colours), with a thin darker line at each
//! end joint. Seeded, so the floor is the same on every device.

use glam::Vec3;

use crate::workshop::Layout;

/// The material library's entry the texture comes from.
pub const MATERIAL_ID: &str = "workshop_oak";
/// One texture repeat on the floor (m; the manifest's `size_m`): the
/// source's 1.2 m drawn 1.9 m wide, so its 13 rows are 12 – 17 cm planks.
pub const SIZE_M: f32 = 1.9;
/// Size of the shipped textures (px).
pub const TEXTURE_PX: u32 = 1024;
/// The source's long joints (the rows' borders), as a share of the
/// texture's height from its top, measured once on the pinned 2048² colour
/// map (px / 2048; the darkest line of each joint). Row `k` lies between
/// `BANDS[k]` and `BANDS[k + 1]`; the last one wraps over the texture's
/// bottom edge to `BANDS[0] + 1`.
pub const BANDS: [f32; 13] = [
    170.0 / 2048.0,
    318.0 / 2048.0,
    478.0 / 2048.0,
    631.0 / 2048.0,
    792.0 / 2048.0,
    953.0 / 2048.0,
    1128.0 / 2048.0,
    1291.0 / 2048.0,
    1432.0 / 2048.0,
    1573.0 / 2048.0,
    1728.0 / 2048.0,
    1910.0 / 2048.0,
    2044.0 / 2048.0,
];
/// Plank lengths (m).
pub const PLANK_LEN: (f32, f32) = (0.9, 2.2);
/// End joints of neighbouring rows keep at least this far apart (m).
pub const MIN_STAGGER: f32 = 0.3;
/// The darker line at an end joint: this wide on each plank (m) …
pub const JOINT_M: f32 = 0.002;
/// … and this dark (times the plank's tint).
pub const JOINT_SHADE: f32 = 0.6;
/// The floor's seed (the same floor everywhere).
pub const SEED: u64 = 0x0A4F_100F;
/// The room's materials the oak floor replaces in the `floor` group: the
/// concrete slab and its expansion joints.
pub const REPLACES: [&str; 2] = ["floor_concrete", "concrete_dark"];
/// The satin sheen: the roughness map is scaled by this (its mean is
/// 0.44) …
pub const ROUGHNESS: f32 = 1.0;
/// … and without the map (a phone: only the colour map) the whole floor
/// has this roughness.
pub const ROUGHNESS_FLAT: f32 = 0.46;

/// The shipped textures: role, path below `artwork/textures/`, SHA-256.
pub const FILES: [(&str, &str, &str); 3] = [
    (
        "albedo",
        "workshop/oak-floor-albedo.jpg",
        "c204587c9e14c3b95d94a532a2867f45663697706cf5089bd501e663a6484e1d",
    ),
    (
        "normal",
        "workshop/oak-floor-normal.jpg",
        "017c50418aeb7d898329efacbc1a17d425d79e454b795b46a06d2b1f38fc2c59",
    ),
    (
        "roughness",
        "workshop/oak-floor-roughness.jpg",
        "91fcf4150ce11f56395b48fa3bc0ed82e513b62d369cff84c9340fb86e9200dd",
    ),
];

/// One plank: its rectangle on the floor, the source row and the stretch
/// of it, its tint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plank {
    /// Across the rows (m).
    pub x: (f32, f32),
    /// Along the plank (m).
    pub z: (f32, f32),
    /// The source row ([`BANDS`] index).
    pub band: usize,
    /// Where the plank starts along the source row (texture repeats).
    pub u0: f32,
    /// A darker line at the start / end (an end joint, not the wall).
    pub joints: (bool, bool),
    /// Linear RGB tint (about 0.9 – 1.06).
    pub tint: [f32; 3],
}

impl Plank {
    /// The texture's v at the plank's `x.0` edge.
    pub fn v0(&self) -> f32 {
        BANDS[self.band]
    }
}

/// The source row `k`'s top and bottom (texture v; the last one past 1).
pub fn band(k: usize) -> (f32, f32) {
    let top = BANDS[k];
    let bottom = BANDS.get(k + 1).copied().unwrap_or(BANDS[0] + 1.0);
    (top, bottom)
}

/// Width of row `k` on the floor (m).
pub fn band_width(k: usize) -> f32 {
    let (a, b) = band(k);
    (b - a) * SIZE_M
}

/// A small deterministic generator (splitmix64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    fn f(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f()
    }
}

/// The joints of one row along `z` (the plank ends inside the row), each
/// at least [`MIN_STAGGER`] from the joints of the row before (`prev`):
/// a random length first, else the first length in 5 cm steps that keeps
/// clear of them.
fn row_joints(rng: &mut Rng, z: (f32, f32), prev: &[f32]) -> Vec<f32> {
    let clear = |j: f32| prev.iter().all(|p| (j - p).abs() >= MIN_STAGGER);
    let pick = |rng: &mut Rng, from: f32, lo: f32, hi: f32| -> f32 {
        let first = from + rng.range(lo, hi);
        if clear(first) {
            return first;
        }
        let steps = ((hi - lo) / 0.05) as usize;
        let start = rng.next() as usize % (steps + 1);
        (0..=steps)
            .map(|k| from + lo + 0.05 * ((start + k) % (steps + 1)) as f32)
            .find(|j| clear(*j))
            .unwrap_or(first)
    };
    let mut out = Vec::new();
    let mut at = pick(rng, z.0, 0.3, PLANK_LEN.1);
    while at < z.1 - 0.25 {
        out.push(at);
        at = pick(rng, at, PLANK_LEN.0, PLANK_LEN.1);
    }
    out
}

/// The planks covering the floor `x` × `z` (m): rows along z, stacked
/// across x (see the module).
pub fn planks(x: (f32, f32), z: (f32, f32), seed: u64) -> Vec<Plank> {
    let mut rng = Rng(seed);
    let mut out = Vec::new();
    let mut prev_band = usize::MAX;
    let mut prev_joints: Vec<f32> = Vec::new();
    let mut xa = x.0;
    while xa < x.1 - 1e-4 {
        let mut k = (rng.next() % BANDS.len() as u64) as usize;
        if k == prev_band {
            k = (k + 1 + (rng.next() % (BANDS.len() as u64 - 1)) as usize) % BANDS.len();
        }
        let xb = (xa + band_width(k)).min(x.1);
        // Staggered against the last row's joints.
        let joints = row_joints(&mut rng, z, &prev_joints);
        let mut ends = vec![z.0];
        ends.extend(&joints);
        ends.push(z.1);
        for w in ends.windows(2) {
            let f = rng.range(0.9, 1.06);
            let warm = rng.range(-0.03, 0.03);
            out.push(Plank {
                x: (xa, xb),
                z: (w[0], w[1]),
                band: k,
                u0: rng.f(),
                joints: (w[0] > z.0, w[1] < z.1),
                tint: [f * (1.0 + warm), f, f * (1.0 - warm)],
            });
        }
        prev_band = k;
        prev_joints = joints;
        xa = xb;
    }
    out
}

/// The floor's mesh: one quad per plank (and per joint line), top side up
/// at `y = 0`; normals +Y.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FloorMesh {
    pub positions: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// Linear RGBA (the plank's tint).
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
}

impl FloorMesh {
    fn quad(&mut self, p: &Plank, z: (f32, f32), shade: f32) {
        let base = self.positions.len() as u32;
        let v0 = p.v0();
        let c = [p.tint[0] * shade, p.tint[1] * shade, p.tint[2] * shade, 1.0];
        for (x, zz) in [(p.x.0, z.0), (p.x.1, z.0), (p.x.1, z.1), (p.x.0, z.1)] {
            self.positions.push([x, 0.0, zz]);
            self.uvs
                .push([p.u0 + (zz - p.z.0) / SIZE_M, v0 + (x - p.x.0) / SIZE_M]);
            self.colors.push(c);
        }
        // Counter-clockwise seen from above (+Y).
        self.indices
            .extend([base, base + 2, base + 1, base, base + 3, base + 2]);
    }
}

/// The mesh of `planks`.
pub fn mesh(planks: &[Plank]) -> FloorMesh {
    let mut m = FloorMesh::default();
    for p in planks {
        let za = if p.joints.0 { p.z.0 + JOINT_M } else { p.z.0 };
        let zb = if p.joints.1 { p.z.1 - JOINT_M } else { p.z.1 };
        if p.joints.0 {
            m.quad(p, (p.z.0, za), JOINT_SHADE);
        }
        m.quad(p, (za, zb), 1.0);
        if p.joints.1 {
            m.quad(p, (zb, p.z.1), JOINT_SHADE);
        }
    }
    m
}

/// The floor of the room `layout` (its inside: the walls' faces).
pub fn for_layout(layout: &Layout) -> FloorMesh {
    let (lo, hi) = floor_rect(layout);
    mesh(&planks((lo.x, hi.x), (lo.z, hi.z), SEED))
}

/// The floor's rectangle (min and max corner at `y = 0`): the room's
/// inside, as the concrete slab before.
pub fn floor_rect(layout: &Layout) -> (Vec3, Vec3) {
    let (lo, hi) = layout.bounds;
    (Vec3::new(-hi.x, 0.0, lo.z), Vec3::new(hi.x, 0.0, hi.z))
}

/// The shipped textures' bytes come from these files below the checkout's
/// `artwork/textures/` (the renderer embeds them; a Git LFS pointer there
/// decodes to nothing and the floor keeps a plain oak colour).
pub fn file(role: &str) -> Option<&'static str> {
    FILES.iter().find(|(r, ..)| *r == role).map(|(_, f, _)| *f)
}

/// Writes the shipped textures from the pinned sources (`ocw-assets
/// materials workshop-floor`): the 2048² maps downloaded (cached) and
/// checked against their pins, resized to [`TEXTURE_PX`] (Lanczos) and
/// saved as JPEG (colour and normal RGB, roughness grey). Returns each
/// file with its SHA-256 (for [`FILES`]).
#[cfg(feature = "tools")]
pub fn export(
    manifest: &crate::materials::MaterialManifest,
    cache: &std::path::Path,
    out: &std::path::Path,
) -> Result<Vec<(String, String)>, String> {
    use image::codecs::jpeg::JpegEncoder;
    use image::imageops::FilterType;
    let m = manifest
        .get(MATERIAL_ID)
        .ok_or_else(|| format!("no material {MATERIAL_ID} in the manifest"))?;
    let mut report = crate::fetch::Report::default();
    let files = crate::fetch::sources(m, cache, &mut report)?;
    let mut done = Vec::new();
    for (role, path, _) in FILES {
        let bytes = &files
            .iter()
            .find(|(r, _)| *r == role)
            .ok_or_else(|| format!("{MATERIAL_ID}: no {role} map"))?
            .1;
        let img = image::load_from_memory(bytes).map_err(|e| format!("{role}: {e}"))?;
        let img = img.resize_exact(TEXTURE_PX, TEXTURE_PX, FilterType::Lanczos3);
        let mut buf = Vec::new();
        let quality = if role == "normal" { 95 } else { 90 };
        let enc = JpegEncoder::new_with_quality(&mut buf, quality);
        if role == "roughness" {
            img.to_luma8().write_with_encoder(enc)
        } else {
            img.to_rgb8().write_with_encoder(enc)
        }
        .map_err(|e| format!("{role}: {e}"))?;
        let dest = out.join(path);
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&dest, &buf).map_err(|e| format!("{}: {e}", dest.display()))?;
        done.push((
            dest.display().to_string(),
            crate::materials::sha256_hex(&buf),
        ));
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::{Group, MaterialManifest, SHIPPED};

    fn room() -> ((f32, f32), (f32, f32)) {
        let l = crate::workshop::layout(3);
        let (lo, hi) = floor_rect(&l);
        ((lo.x, hi.x), (lo.z, hi.z))
    }

    /// The planks cover the floor exactly: inside it, no gaps, no overlaps.
    #[test]
    fn the_planks_cover_the_floor() {
        let (x, z) = room();
        let p = planks(x, z, SEED);
        let area: f32 = p.iter().map(|p| (p.x.1 - p.x.0) * (p.z.1 - p.z.0)).sum();
        let want = (x.1 - x.0) * (z.1 - z.0);
        assert!((area - want).abs() < 1e-3 * want, "{area} vs {want}");
        for q in &p {
            assert!(q.x.0 >= x.0 - 1e-5 && q.x.1 <= x.1 + 1e-5, "{q:?}");
            assert!(q.z.0 >= z.0 - 1e-5 && q.z.1 <= z.1 + 1e-5, "{q:?}");
            assert!(q.x.1 > q.x.0 && q.z.1 > q.z.0, "{q:?}");
        }
        // Rows meet edge to edge; planks in a row meet end to end.
        let mut rows: Vec<(f32, f32)> = p.iter().map(|q| q.x).collect();
        rows.dedup();
        assert_eq!(rows[0].0, x.0);
        assert_eq!(rows.last().unwrap().1, x.1);
        for w in rows.windows(2) {
            assert_eq!(w[0].1, w[1].0);
        }
        for r in &rows {
            let mut zs: Vec<_> = p.iter().filter(|q| q.x == *r).map(|q| q.z).collect();
            zs.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert_eq!(zs[0].0, z.0);
            assert_eq!(zs.last().unwrap().1, z.1);
            for w in zs.windows(2) {
                assert_eq!(w[0].1, w[1].0);
            }
        }
    }

    /// Medium-wide planks (12 – 18 cm), 0.9 – 2.2 m long inside the room,
    /// end joints staggered against the neighbouring row.
    #[test]
    fn planks_are_medium_wide_and_staggered() {
        for k in 0..BANDS.len() {
            let w = band_width(k);
            assert!((0.12..=0.18).contains(&w), "row {k}: {w} m");
        }
        let (x, z) = room();
        let p = planks(x, z, SEED);
        let mut rows: Vec<(f32, f32)> = p.iter().map(|q| q.x).collect();
        rows.dedup();
        assert!(rows.len() > 50, "{} rows", rows.len());
        let joints = |r: (f32, f32)| -> Vec<f32> {
            p.iter()
                .filter(|q| q.x == r && q.joints.1)
                .map(|q| q.z.1)
                .collect()
        };
        let mut close = 0;
        for w in rows.windows(2) {
            for a in joints(w[0]) {
                close += joints(w[1])
                    .iter()
                    .filter(|b| (a - *b).abs() < MIN_STAGGER)
                    .count();
            }
        }
        assert_eq!(
            close, 0,
            "joints closer than {MIN_STAGGER} m to the next row's"
        );
        for q in p.iter().filter(|q| q.joints.0 && q.joints.1) {
            let l = q.z.1 - q.z.0;
            assert!((PLANK_LEN.0..=PLANK_LEN.1).contains(&l), "{l}");
        }
        // Neighbouring rows come from different source rows.
        let bands: Vec<usize> = rows
            .iter()
            .map(|r| p.iter().find(|q| q.x == *r).unwrap().band)
            .collect();
        assert!(bands.windows(2).all(|w| w[0] != w[1]));
    }

    /// Every plank stays inside its source row (no sliver of the next row
    /// and its joint), each from its own stretch, tinted a little.
    #[test]
    fn planks_sample_one_source_row_each() {
        let (x, z) = room();
        let p = planks(x, z, SEED);
        let m = mesh(&p);
        assert_eq!(m.positions.len(), m.uvs.len());
        assert_eq!(m.positions.len(), m.colors.len());
        assert_eq!(m.indices.len() / 6, m.positions.len() / 4);
        for q in &p {
            let (top, bottom) = band(q.band);
            let v1 = q.v0() + (q.x.1 - q.x.0) / SIZE_M;
            assert!(q.v0() >= top && v1 <= bottom + 1e-5, "{q:?}");
            for c in q.tint {
                assert!((0.85..=1.1).contains(&c), "{q:?}");
            }
        }
        let us: std::collections::BTreeSet<u32> = p.iter().map(|q| (q.u0 * 1.0e6) as u32).collect();
        assert!(us.len() > p.len() * 9 / 10, "own stretches");
        // Deterministic: the same floor every time.
        assert_eq!(p, planks(x, z, SEED));
        // Joint lines are darker than the plank.
        assert!(m.colors.iter().any(|c| c[1] < 0.7));
        // Top side up: counter-clockwise seen from +Y.
        let [a, b, c] = [0, 1, 2].map(|i| Vec3::from(m.positions[m.indices[i] as usize]));
        assert!((b - a).cross(c - a).y > 0.0);
    }

    /// The texture's manifest entry: pinned, CC0, credited, the repeat the
    /// floor uses; the shipped files are what the pins made (their
    /// SHA-256), 1024² JPEGs.
    #[test]
    fn the_oak_texture_is_pinned_licensed_and_shipped() {
        let m = MaterialManifest::parse(SHIPPED).unwrap_or_else(|e| panic!("{e:#?}"));
        let x = m
            .get(MATERIAL_ID)
            .expect("workshop_oak in assets/materials.toml");
        assert_eq!(x.group, Group::Interior);
        assert_eq!(x.license, "CC0-1.0");
        assert_eq!(x.source, "https://polyhaven.com/a/oak_wood_planks");
        assert!(x.author.contains("Poly Haven"));
        assert_eq!(x.size_m, SIZE_M);
        assert!(x.roughness.is_some());
        for (_, f) in x.files() {
            assert_eq!(f.sha256.len(), 64, "{}", f.file);
            assert!(
                f.file.starts_with("https://dl.polyhaven.org/"),
                "{}",
                f.file
            );
        }
        assert!(crate::materials::credits_markdown(&m, &[]).contains("Oak Wood Planks"));
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artwork/textures");
        for (role, path, sha) in FILES {
            let bytes = std::fs::read(dir.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
            assert!(
                !bytes.starts_with(b"version https://git-lfs"),
                "{path} is a Git LFS pointer: run `git lfs pull`"
            );
            assert_eq!(crate::materials::sha256_hex(&bytes), sha, "{role}: {path}");
            assert_eq!(&bytes[..3], &[0xFF, 0xD8, 0xFF], "{path}: a JPEG");
        }
    }
}
