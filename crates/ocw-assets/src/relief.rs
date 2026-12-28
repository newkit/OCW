//! Which way a normal map's relief goes (spec 4.6 *Which way a relief
//! goes*). The library knows one convention, OpenGL's: red leans to the
//! picture's right, **green up the picture**. Every normal map comes through
//! [`crate::fetch::pinned`], which asks [`check`]; a map of the other
//! convention (DirectX: green down) is refused there, whatever its name says.
//! Two of our sources cannot be told by their relief (long steps that run
//! one way only: shingles, planks); there the source's own name must say it.
//!
//! **How it is seen.** The normals of a real relief come from one height, so
//! what the slope to the right changes on the way up is what the slope up
//! changes on the way right. With the green turned over the two are each
//! other's opposite ([`green_up`]).

use crate::convert::Plane;
use crate::fetch::{Report, source_maps, unread};
use crate::ktx2::Texture;
use crate::materials::{Group, MaterialManifest};
use crate::web_set::Family;
use std::fmt::Write;
use std::path::Path;

/// Less than this, either way, says nothing. (The sources of 2026-12-24 lie
/// from 0.17 to 0.93, the two that cannot be told below 0.06: `ocw-assets
/// materials relief`.)
pub const SAYS_NOTHING: f32 = 0.12;
/// How the sources we use name their OpenGL maps (ambientCG, Poly Haven).
pub const OPENGL_NAMES: [&str; 2] = ["NormalGL", "_nor_gl_"];

/// The slopes of the height to the right and up at a texel of a normal map
/// as stored (0 … 1).
fn slopes(p: &Plane, x: u32, y: u32) -> [f32; 2] {
    let n = [0, 1, 2].map(|c| p.at(x % p.width, y % p.height, c) * 2.0 - 1.0);
    let z = n[2].max(0.1);
    [-n[0] / z, -n[1] / z]
}

/// How well a normal map as stored (0 … 1, three channels) fits a green
/// that goes up: 1 for the relief of one height, -1 for the same with the
/// green down, 0 for a flat one.
fn fit(p: &Plane) -> f32 {
    let (mut both, mut each) = (0.0f64, 0.0f64);
    for y in 0..p.height {
        for x in 0..p.width {
            let (l, r) = (slopes(p, x + p.width - 1, y), slopes(p, x + 1, y));
            let (t, b) = (slopes(p, x, y + p.height - 1), slopes(p, x, y + 1));
            let right_on_the_way_up = f64::from(t[0] - b[0]);
            let up_on_the_way_right = f64::from(r[1] - l[1]);
            both += right_on_the_way_up * up_on_the_way_right;
            each += right_on_the_way_up.powi(2) + up_on_the_way_right.powi(2);
        }
    }
    if each < 1e-9 {
        return 0.0;
    }
    (2.0 * both / each) as f32
}

/// The clearest [`fit`] of a map and its smaller sizes (a photo's noise is
/// gone there): above 0 the green goes up, below 0 down.
pub fn green_up(p: &Plane) -> f32 {
    let mut best = fit(p);
    let mut small = p.clone();
    while small.width.min(small.height) > 64 {
        small = small.half();
        let k = fit(&small);
        if k.abs() > best.abs() {
            best = k;
        }
    }
    best
}

/// Refuses the normal map of the file `name` where its green goes down the
/// picture, or where neither the relief nor the name says that it goes up.
pub fn check(what: &str, name: &str, p: &Plane) -> Result<(), String> {
    let k = green_up(p);
    let named = OPENGL_NAMES.iter().any(|n| name.contains(n));
    if k > SAYS_NOTHING || (k.abs() <= SAYS_NOTHING && named) {
        return Ok(());
    }
    Err(format!(
        "{what} ({name}): the normal map's green does not go up the picture (fit {k:.2}): \
         take the source's OpenGL map, not its DirectX one"
    ))
}

/// How well the relief's hollows are where the occlusion map is dark: below
/// 0 the whole relief would be inside out.
fn hollows_are_dark(normal: &Plane, ao: &Plane) -> f32 {
    // Coarse: the shade of a hollow is wider than its slope.
    let (mut n, mut o) = (normal.clone(), ao.clone());
    while n.width > 256 {
        (n, o) = (n.half(), o.resized(n.width / 2, n.height / 2));
    }
    let mut rows = Vec::new();
    for y in 0..n.height {
        for x in 0..n.width {
            let (l, r) = (slopes(&n, x + n.width - 1, y), slopes(&n, x + 1, y));
            let (t, b) = (slopes(&n, x, y + n.height - 1), slopes(&n, x, y + 1));
            // How much it bulges.
            rows.push((l[0] - r[0] + b[1] - t[1], o.at(x, y, 0)));
        }
    }
    let mean = |f: &dyn Fn(&(f32, f32)) -> f32| rows.iter().map(f).sum::<f32>() / rows.len() as f32;
    let (a, b) = (mean(&|r| r.0), mean(&|r| r.1));
    let both = mean(&|r| (r.0 - a) * (r.1 - b));
    let (va, vb) = (mean(&|r| (r.0 - a).powi(2)), mean(&|r| (r.1 - b).powi(2)));
    both / (va * vb).sqrt().max(1e-9)
}

/// The table of `ocw-assets materials relief`: every source of `m` with
/// [`green_up`] and, where it has an occlusion map, how well its hollows are
/// the dark places.
pub fn report(m: &MaterialManifest, cache: &Path) -> Result<String, String> {
    let mut report = Report::default();
    let mut out = String::from("material | green up | hollows dark\n");
    for x in &m.materials {
        if x.normal.is_none() || x.group == Group::Crown {
            continue;
        }
        let files = unread(&x.id, x.archive.as_deref(), &x.files(), cache, &mut report)?;
        let maps = source_maps(&files)?;
        let _ = write!(out, "{} | {:.2} | ", x.id, green_up(&maps.normal));
        match &maps.ao {
            Some(ao) => writeln!(out, "{:.2}", hollows_are_dark(&maps.normal, ao)),
            None => writeln!(out, "-"),
        }
        .expect("a string");
    }
    Ok(out)
}

/// The height (0 … 1 of a dome's radius) and the unit normal (right, up,
/// out) of `across` × `across` round domes at `u`, `v` of a picture (`v`
/// down).
pub fn dome(across: u32, u: f32, v: f32) -> (f32, [f32; 3]) {
    const R: f32 = 0.42;
    let k = across as f32;
    let (x, y) = ((u * k).rem_euclid(1.0) - 0.5, 0.5 - (v * k).rem_euclid(1.0));
    let q = (x * x + y * y).sqrt() / R;
    if q >= 1.0 {
        return (0.0, [0.0, 0.0, 1.0]);
    }
    // Not steeper than a normal map shows well.
    let (nx, ny) = (0.85 * x / R, 0.85 * y / R);
    let nz = (1.0 - nx * nx - ny * ny).sqrt();
    (nz - (1.0f32 - 0.85 * 0.85).sqrt(), [nx, ny, nz])
}

/// [`dome`]s as a normal map as stored.
pub fn domes(px: u32, across: u32) -> Plane {
    let mut p = Plane::new(px, px, 3);
    for (i, t) in p.data.chunks_mut(3).enumerate() {
        let (x, y) = (i as u32 % px, i as u32 / px);
        let at = |v: u32| (v as f32 + 0.5) / px as f32;
        let n = dome(across, at(x), at(y)).1;
        (0..3).for_each(|c| t[c] = n[c] * 0.5 + 0.5);
    }
    p
}

/// Turns the library folder `dir` into a test of the shaders: every
/// material keeps its mean colour and gets [`domes`] for a relief
/// (`ocw-assets materials domes`). With the sun from the left every one of
/// them must be bright on its left, on whatever it lies.
pub fn dome_library(m: &MaterialManifest, dir: &Path) -> Result<usize, String> {
    let px = crate::convert::SIZE;
    let mut n = 0;
    let normal = crate::convert::encode_normal(&unit(&domes(px, 4)), "domes", Family::Bc)?;
    for x in &m.materials {
        let path = dir.join(x.normal_file());
        if x.group == Group::Crown || !path.is_file() {
            continue;
        }
        let read =
            std::fs::read(dir.join(x.albedo_file())).map_err(|e| format!("{}: {e}", x.id))?;
        let old = crate::ktx2::read(&read).map_err(|e| format!("{}: {e}", x.id))?;
        let mean = crate::materials::mean_of(&old).or(x.mean);
        let [r, g, b] = mean.unwrap_or([0.2; 3]);
        let mut even = Plane::new(px, px, 4);
        for t in even.data.chunks_mut(4) {
            t.copy_from_slice(&[r, g, b, 0.9]);
        }
        let albedo: Texture = crate::convert::encode_albedo(&even, &x.id, Family::Bc)?;
        crate::fetch::write_atomic(&path, &crate::ktx2::write(&normal)?)?;
        crate::fetch::write_atomic(&dir.join(x.albedo_file()), &crate::ktx2::write(&albedo)?)?;
        n += 1;
    }
    Ok(n)
}

/// Stored normals as unit vectors.
fn unit(p: &Plane) -> Plane {
    let mut out = p.clone();
    out.data.iter_mut().for_each(|v| *v = *v * 2.0 - 1.0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{decode_level, encode_normal};

    /// The green turned over: a DirectX map.
    fn directx(p: &Plane) -> Plane {
        let mut out = p.clone();
        out.data.chunks_mut(3).for_each(|t| t[1] = 1.0 - t[1]);
        out
    }

    /// The convention itself: on a dome's right the normal leans right, on
    /// its upper side up the picture.
    #[test]
    fn a_domes_green_goes_up_the_picture() {
        let p = domes(64, 1);
        assert!(p.at(48, 32, 0) > 0.7 && p.at(16, 32, 0) < 0.3);
        assert!(p.at(32, 16, 1) > 0.7, "the upper side is green");
        assert!(p.at(32, 48, 1) < 0.3);
        assert!(green_up(&p) > 0.6, "{}", green_up(&p));
        assert!(check("domes", "domes.png", &p).is_ok());
    }

    /// A DirectX map is refused, with what to do, also under a false name.
    /// Noise as a photo's JPEG has it does not hide the convention. A map
    /// without a relief to tell by goes by the name.
    #[test]
    fn a_map_with_its_green_down_is_refused() {
        let mut p = domes(128, 4);
        for (i, v) in p.data.iter_mut().enumerate() {
            let noise = (i as u32).wrapping_mul(2_654_435_769) >> 24;
            *v = (*v + (noise as f32 / 255.0 - 0.5) * 0.03).clamp(0.0, 1.0);
        }
        assert!(check("x", "x.jpg", &p).is_ok(), "{}", green_up(&p));
        let e = check("rock normal", "Rock_NormalGL.jpg", &directx(&p)).unwrap_err();
        assert!(e.contains("rock normal") && e.contains("OpenGL"), "{e}");
        let mut flat = Plane::new(8, 8, 3);
        flat.data
            .chunks_mut(3)
            .for_each(|t| t.copy_from_slice(&[0.5, 0.5, 1.0]));
        assert!(check("flat", "Planks_1K-JPG_NormalGL.jpg", &flat).is_ok());
        assert!(check("flat", "https://x.org/planks_nor_gl_1k.jpg", &flat).is_ok());
        assert!(check("flat", "Planks_1K-JPG_NormalDX.jpg", &flat).is_err());
    }

    /// The import keeps the convention in every format family: red is the
    /// lean to the right, the second channel the one up, the rows run down.
    #[test]
    fn the_import_keeps_green_up_in_every_family() {
        let px = 96;
        let maps = crate::convert::SourceMaps {
            albedo: Plane::new(px, px, 3),
            normal: domes(px, 1),
            roughness: Plane::new(px, px, 1),
            ao: None,
        };
        let n = crate::convert::normals(&maps, px);
        for family in Family::ALL {
            let t = encode_normal(&n, "domes", family).unwrap();
            let rgba = decode_level(&t, 0);
            // The shaders' `normal_xy`.
            let xy = |x: u32, y: u32| {
                let s = &rgba[((y * px + x) * 4) as usize..][..4];
                let up = if s[3] > 254 { s[1] } else { s[3] };
                [s[0], up].map(|v| f32::from(v) / 255.0 * 2.0 - 1.0)
            };
            assert!(xy(72, 48)[0] > 0.3 && xy(24, 48)[0] < -0.3, "{family:?}");
            assert!(xy(48, 24)[1] > 0.3 && xy(48, 72)[1] < -0.3, "{family:?}");
        }
    }

    /// Every pinned source is named as an OpenGL map.
    #[test]
    fn the_pinned_normal_maps_are_opengls() {
        let m = MaterialManifest::parse(crate::materials::SHIPPED).unwrap();
        let plants = crate::plants::PlantManifest::parse(crate::plants::SHIPPED).unwrap();
        let mut n = 0;
        for f in (m.materials.iter().map(|x| &x.normal.file)).chain(
            plants
                .plants
                .iter()
                .flat_map(|p| &p.sources)
                .filter_map(|s| s.files.get("normal"))
                .map(|f| &f.file),
        ) {
            if !f.is_empty() {
                assert!(OPENGL_NAMES.iter().any(|g| f.contains(g)), "{f}");
                n += 1;
            }
        }
        assert!(n > 40, "{n}");
    }

    /// Our own drawn sheets have the convention too.
    #[test]
    fn the_drawn_sheets_have_their_green_up() {
        for id in crate::joinery::SHEET_IDS {
            let sheet = crate::joinery::bake::Sheet::draw(id).unwrap();
            let (_, n) = sheet.maps(1024).unwrap();
            let mut stored = n.clone();
            stored.data.iter_mut().for_each(|v| *v = *v * 0.5 + 0.5);
            let k = green_up(&stored);
            assert!(k > 0.25, "{id}: {k}");
        }
    }

    /// Hollows lie where the occlusion is dark, and not the other way round.
    #[test]
    fn a_relief_inside_out_is_seen_by_its_occlusion() {
        let px = 128;
        let n = domes(px, 4);
        let mut ao = Plane::new(px, px, 1);
        for (i, v) in ao.data.iter_mut().enumerate() {
            let at = |v: usize| (v as f32 + 0.5) / px as f32;
            let i = (at(i % px as usize), at(i / px as usize));
            *v = 0.4 + 0.6 * dome(4, i.0, i.1).0;
        }
        assert!(hollows_are_dark(&n, &ao) > 0.3);
        let mut out = n.clone();
        out.data
            .chunks_mut(3)
            .for_each(|t| (t[0], t[1]) = (1.0 - t[0], 1.0 - t[1]));
        assert!(hollows_are_dark(&out, &ao) < -0.3);
    }
}
