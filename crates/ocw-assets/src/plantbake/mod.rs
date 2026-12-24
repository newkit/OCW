//! The bake of the plant pictures (spec 4.6 *Plant pictures*, realism plan
//! TX14): reads the pinned sources of `assets/plants.toml`
//! ([`crate::plants`]), makes the pictures and writes them in the material
//! library's formats, for the desktop ([`bake`]) and for the browser's set
//! ([`crate::web_set`]).
//!
//! The same input gives the same picture on every machine: seeded random
//! numbers, no time, no order of a hash map, and `f64` wherever a C
//! library is asked.

pub mod bark;
pub mod canvas;
pub mod pictures;
pub mod sprays;

use std::path::Path;

use canvas::{A, Img, Texel};

use crate::convert::{self, Plane};
use crate::fetch::{self, Report};
use crate::ktx2::{Texture, full_chain};
use crate::materials::{META_ID, META_MEAN, TEXTURE_SIZE, sha256_hex};
use crate::plants::{
    BAKE_VERSION, Kind, META_COVERAGE, META_PATTERN, PATTERN_LAYOUT, PLANT_MANIFEST, Plant,
    PlantManifest, Recipe, SHEET_CELLS, Source,
};
use crate::web_set::Family;

/// Texels of the drawn barks before they are shrunk.
const DRAWN_PX: usize = 2048;

type Files = Vec<(&'static str, Vec<u8>)>;

/// The checked source files of a picture, by role.
fn files(p: &Plant, cache: &Path, report: &mut Report) -> Result<Files, String> {
    let Some(s) = p.sources.first() else {
        return Ok(Vec::new());
    };
    let Source { archive, files, .. } = s;
    let roles = ["albedo", "normal", "roughness", "ao", "arm", "alpha"];
    let wanted: Vec<_> = roles
        .into_iter()
        .filter_map(|r| files.get(r).map(|f| (r, f)))
        .collect();
    fetch::pinned(&p.id, archive.as_deref(), &wanted, cache, report)
}

/// The cut-out picture of a leaf or twig sheet.
fn cutout(p: &Plant, files: &Files) -> Result<Img, String> {
    let get = |role: &str, ch: usize| {
        let b = files.iter().find(|f| f.0 == role).map(|f| &f.1);
        convert::decode_image(b.ok_or_else(|| format!("{}: no {role}", p.id))?, ch)
            .map_err(|e| format!("{} {role}: {e}", p.id))
    };
    let (rgb, normal) = (get("albedo", 3)?, get("normal", 3)?);
    let (alpha, rough) = (get("alpha", 1)?, get("roughness", 1)?);
    let size = (rgb.width, rgb.height);
    if [&normal, &alpha, &rough]
        .iter()
        .any(|m| (m.width, m.height) != size)
    {
        return Err(format!("{}: the source's maps differ in size", p.id));
    }
    let mut img = Img::new(size.0 as usize, size.1 as usize);
    for y in 0..size.1 {
        for x in 0..size.0 {
            // JPEG noise round the shapes goes.
            let a = ((alpha.at(x, y, 0) - 0.06) / 0.88).clamp(0.0, 1.0);
            let mut t: Texel = [0.0; 8];
            for c in 0..3 {
                t[c] = bark::linear(rgb.at(x, y, c)) * a;
                t[4 + c] = (normal.at(x, y, c) * 2.0 - 1.0) * a;
            }
            t[A] = a;
            t[7] = rough.at(x, y, 0) * a;
            img.px[(y * size.0 + x) as usize] = t;
        }
    }
    Ok(img)
}

/// Makes a picture, in its full size.
pub fn paint(
    m: &PlantManifest,
    p: &Plant,
    cache: &Path,
    report: &mut Report,
) -> Result<Img, String> {
    let files = files(p, cache, report)?;
    let size = f64::from(p.size_m);
    Ok(match &p.recipe {
        Recipe::Photo {
            saturation,
            flatten,
            contrast,
            heal,
            cap,
        } => {
            let maps = fetch::source_maps(&files).map_err(|e| format!("{}: {e}", p.id))?;
            let how = bark::Photo {
                saturation: *saturation,
                flatten: *flatten,
                contrast: *contrast,
                heal,
                cap: *cap,
            };
            bark::photo(&maps, &how).map_err(|e| format!("{}: {e}", p.id))?
        }
        Recipe::Birch { seed } => bark::birch(DRAWN_PX, size, *seed),
        Recipe::DatePalm { seed } => bark::date_palm(DRAWN_PX, size, *seed),
        Recipe::PalmFrond { seed } => sprays::palm_frond(DRAWN_PX, size, *seed),
        Recipe::SpruceSprays { seed } => {
            sprays::spruce(&sprays::spruce_twigs(&cutout(p, &files)?)?, size, *seed)
        }
        Recipe::BeechSprays { seed } => {
            // The leaf set is 40 cm wide (its page's size).
            sprays::beech(&sprays::leaves(&cutout(p, &files)?, 0.40), size, *seed)
        }
        Recipe::Crown { seed, of, turn } => {
            let sheet = m.get(of).ok_or_else(|| format!("{}: no `{of}`", p.id))?;
            let sprays = paint(m, sheet, cache, report)?;
            sprays::crown(
                &sprays,
                f64::from(sheet.size_m),
                size,
                f64::from(*turn),
                *seed,
            )
        }
    })
}

/// A picture's levels as they are encoded: colour (linear) with roughness
/// or coverage, and unit normals.
pub struct Levels {
    pub colour: Vec<Plane>,
    pub normal: Vec<Plane>,
    /// Mean colour of what is covered.
    pub mean: [f32; 3],
    /// Share of the texels at least half covered (a sheet).
    pub coverage: Option<f32>,
}

/// The levels of a picture at `px`.
pub fn levels(kind: Kind, img: &Img, px: u32) -> Levels {
    let mut chain = vec![img.shrunk(px as usize, px as usize)];
    for _ in 1..full_chain(px, px) {
        let l = &chain[chain.len() - 1];
        chain.push(half(l));
    }
    let all = chain[0].px.iter().fold([0.0f64; 4], |mut s, t| {
        (0..4).for_each(|c| s[c] += f64::from(t[c]));
        s
    });
    let mean = std::array::from_fn(|c| (all[c] / all[A].max(1e-9)) as f32);
    let normal = chain.iter().map(|l| unit_normals(l, &chain)).collect();
    let (colour, coverage) = if kind == Kind::Sheet {
        let want = shares(&chain[0], &[1.0; (SHEET_CELLS * SHEET_CELLS) as usize]);
        let colour = chain
            .iter()
            .map(|l| sheet_level(l, &chain, &want))
            .collect();
        (colour, Some(want.iter().sum::<f32>() / want.len() as f32))
    } else {
        (chain.iter().map(solid_level).collect(), None)
    };
    Levels {
        colour,
        normal,
        mean,
        coverage,
    }
}

/// The next smaller level: 2 × 2 means.
fn half(l: &Img) -> Img {
    let (w, h) = ((l.w / 2).max(1), (l.h / 2).max(1));
    let mut out = Img::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let t = &mut out.px[y * w + x];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let s = l.at((2 * x + dx).min(l.w - 1), (2 * y + dy).min(l.h - 1));
                (0..8).for_each(|c| t[c] += s[c] / 4.0);
            }
        }
    }
    out
}

/// The texel at `x, y` of `l`, or where nothing is covered the nearest
/// smaller level's: what a filter mixes in at an edge has the leaf's
/// colour, not black.
fn filled<'a>(l: &'a Img, chain: &'a [Img], x: usize, y: usize) -> &'a Texel {
    let t = l.at(x, y);
    if t[A] > 0.02 {
        return t;
    }
    let (u, v) = ((x as f64 + 0.5) / l.w as f64, (y as f64 + 0.5) / l.h as f64);
    chain
        .iter()
        .filter(|s| s.w < l.w)
        .map(|s| s.at((u * s.w as f64) as usize, (v * s.h as f64) as usize))
        .find(|t| t[A] > 0.02)
        .unwrap_or(t)
}

fn unit_normals(l: &Img, chain: &[Img]) -> Plane {
    let mut out = Plane::new(l.w as u32, l.h as u32, 3);
    for (i, n) in out.data.chunks_mut(3).enumerate() {
        let t = filled(l, chain, i % l.w, i / l.w);
        let len = (t[4] * t[4] + t[5] * t[5] + t[6] * t[6]).sqrt();
        if len > 1e-6 {
            (0..3).for_each(|c| n[c] = t[4 + c] / len);
        } else {
            n[2] = 1.0;
        }
    }
    out
}

fn solid_level(l: &Img) -> Plane {
    let mut out = Plane::new(l.w as u32, l.h as u32, 4);
    for (o, t) in out.data.chunks_mut(4).zip(&l.px) {
        o.copy_from_slice(&[t[0], t[1], t[2], t[7]]);
    }
    out
}

/// The sheet cell of texel `x, y` (a level too small for cells: 0).
fn cell_of(l: &Img, x: usize, y: usize) -> usize {
    let n = SHEET_CELLS as usize;
    (y * n / l.h) * n + x * n / l.w
}

/// Coverage as the picture stores it.
fn stored(a: f32, k: f32) -> f32 {
    ((a * k).min(1.0) * 255.0).round() / 255.0
}

/// Per cell the share of texels covered at least half, their coverage
/// times the cell's `k`.
fn shares(l: &Img, k: &[f32]) -> Vec<f32> {
    let mut hit = vec![0u32; k.len()];
    for y in 0..l.h {
        for x in 0..l.w {
            let c = cell_of(l, x, y);
            hit[c] += u32::from(stored(l.at(x, y)[A], k[c]) >= 0.5);
        }
    }
    let texels = (l.w * l.h) as f32 / k.len() as f32;
    hit.iter().map(|h| *h as f32 / texels).collect()
}

/// A sheet's level: its coverage scaled, cell by cell, until as much is
/// covered as on the full size. Plain means would thin the sprays out
/// with distance.
fn sheet_level(l: &Img, chain: &[Img], want: &[f32]) -> Plane {
    let mut k = vec![1.0f32; want.len()];
    if l.w < chain[0].w && l.w >= 2 * SHEET_CELLS as usize {
        // The covered share grows with the factor: halve the range.
        let (mut lo, mut hi) = (vec![0.0f32; want.len()], vec![16.0f32; want.len()]);
        for _ in 0..24 {
            let mid: Vec<f32> = lo.iter().zip(&hi).map(|(a, b)| (a + b) / 2.0).collect();
            for (c, s) in shares(l, &mid).iter().enumerate() {
                if *s < want[c] {
                    lo[c] = mid[c];
                } else {
                    hi[c] = mid[c];
                }
            }
        }
        // Of the two sides of the step the nearer one.
        let (below, above) = (shares(l, &lo), shares(l, &hi));
        for c in 0..k.len() {
            let nearer = (want[c] - below[c]).abs() < (above[c] - want[c]).abs();
            k[c] = if nearer { lo[c] } else { hi[c] };
        }
    }
    let mut out = Plane::new(l.w as u32, l.h as u32, 4);
    for (i, o) in out.data.chunks_mut(4).enumerate() {
        let (x, y) = (i % l.w, i / l.w);
        let t = filled(l, chain, x, y);
        (0..3).for_each(|c| o[c] = t[c] / t[A].max(1e-6));
        o[3] = stored(l.at(x, y)[A], k[cell_of(l, x, y)]);
    }
    out
}

/// Colour (linear) with roughness or coverage as stored, RGBA8. In `f64`,
/// unlike [`convert::stored_albedo`]: `powf` of an `f32` is not the same on
/// Linux and macOS, and a texel would change by one step.
fn stored_colour(p: &Plane) -> Vec<u8> {
    let byte = |v: f64| (v * 255.0).round() as u8;
    let srgb = |v: f32| {
        let v = f64::from(v.clamp(0.0, 1.0));
        byte(if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        })
    };
    p.data
        .chunks(4)
        .flat_map(|t| {
            let a = byte(f64::from(t[3].clamp(0.0, 1.0)));
            [srgb(t[0]), srgb(t[1]), srgb(t[2]), a]
        })
        .collect()
}

/// A pattern's levels as its one texture holds them
/// ([`crate::plants::PATTERN_LAYOUT`]).
pub fn packed(l: &Levels) -> Vec<Plane> {
    let light = |t: &[f32]| 0.2126 * t[0] + 0.7152 * t[1] + 0.0722 * t[2];
    (l.colour.iter().zip(&l.normal))
        .map(|(c, n)| {
            let mut out = Plane::new(c.width, c.height, 4);
            let from = c.data.chunks(4).zip(n.data.chunks(3));
            for (o, (c, n)) in out.data.chunks_mut(4).zip(from) {
                o.copy_from_slice(&[light(c), 0.5 + 0.5 * n[0], 0.5 + 0.5 * n[1], c[3]]);
            }
            out
        })
        .collect()
}

/// A picture as textures of `family`: albedo with roughness or coverage,
/// and the normals; a pattern is one texture ([`packed`]).
pub fn textures(
    p: &Plant,
    img: &Img,
    px: u32,
    family: Family,
) -> Result<(Texture, Option<Texture>), String> {
    let l = levels(p.kind, img, px);
    let id = (META_ID.to_owned(), p.id.clone());
    let [r, g, b] = l.mean;
    let mut meta = vec![
        id.clone(),
        (META_MEAN.into(), format!("{r:.5} {g:.5} {b:.5}")),
    ];
    if let Some(c) = l.coverage {
        meta.push((META_COVERAGE.into(), format!("{c:.4}")));
    }
    if p.kind == Kind::Pattern {
        meta.push((META_PATTERN.into(), PATTERN_LAYOUT.into()));
        let one = convert::encode_levels(&packed(&l), family.albedo(), meta, stored_colour)?;
        return Ok((one, None));
    }
    Ok((
        convert::encode_levels(&l.colour, family.albedo(), meta, stored_colour)?,
        Some(convert::encode_levels(
            &l.normal,
            family.normal(),
            vec![id],
            convert::stored_normals,
        )?),
    ))
}

/// What a picture depends on: a change makes it again.
pub fn stamp(m: &PlantManifest, p: &Plant) -> String {
    let mut s = format!(
        "bake {BAKE_VERSION} converter {} size {TEXTURE_SIZE}\n",
        crate::materials::CONVERTER_VERSION
    );
    let mut add = |p: &Plant| {
        s.push_str(&format!("{} {:?} {:?}\n", p.id, p.size_m, p.recipe));
        for f in p.sources.iter().flat_map(|s| &s.files) {
            s.push_str(&format!("{} {}\n", f.0, f.1.sha256));
        }
    };
    add(p);
    if let Recipe::Crown { of, .. } = &p.recipe
        && let Some(sheet) = m.get(of)
    {
        add(sheet);
    }
    if p.kind == Kind::Pattern {
        s.push_str(&format!("{PATTERN_LAYOUT}\n"));
    }
    s
}

/// A picture's fingerprint before it is encoded: the encoders may give
/// other bytes on another processor, the picture must not.
pub fn fingerprint(p: &Plant, img: &Img, px: u32) -> String {
    let l = levels(p.kind, img, px);
    let mut bytes = stored_colour(&l.colour[0]);
    bytes.extend(convert::stored_normals(&l.normal[0]));
    sha256_hex(&bytes)
}

/// Makes the pictures into the library folder `out` (the desktop's
/// formats); those already made from the same input are left alone.
pub fn bake(
    m: &PlantManifest,
    out: &Path,
    cache: &Path,
    only: Option<&[String]>,
) -> Result<Report, String> {
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut report = Report::default();
    for p in m.plants.iter().filter(|p| m.packed(p)) {
        if only.is_some_and(|o| !o.contains(&p.id)) {
            continue;
        }
        let stamp_path = out.join(format!("{}.stamp", p.id));
        let stamp = stamp(m, p);
        let (albedo_path, normal_path) = (out.join(p.albedo_file()), out.join(p.normal_file()));
        if std::fs::read_to_string(&stamp_path).is_ok_and(|s| s == stamp)
            && albedo_path.is_file()
            && (p.kind == Kind::Pattern || normal_path.is_file())
        {
            report.up_to_date.push(p.id.clone());
            continue;
        }
        let img = paint(m, p, cache, &mut report)?;
        let (albedo, normal) = textures(p, &img, TEXTURE_SIZE, Family::Bc)?;
        // (A pattern's says its brightness; its texels hold slopes too.)
        fetch::check_mean(&p.id, p.mean, crate::materials::mean_of(&albedo))?;
        fetch::write_atomic(&albedo_path, &crate::ktx2::write(&albedo)?)?;
        if let Some(normal) = normal {
            fetch::write_atomic(&normal_path, &crate::ktx2::write(&normal)?)?;
        } else if normal_path.is_file() {
            // (Of a library made before patterns were one texture.)
            let gone = std::fs::remove_file(&normal_path);
            gone.map_err(|e| format!("{}: {e}", normal_path.display()))?;
        }
        fetch::write_atomic(&stamp_path, stamp.as_bytes())?;
        eprintln!(
            "baked {} {}",
            p.id,
            &fingerprint(p, &img, TEXTURE_SIZE)[..16]
        );
        report.converted.push(p.id.clone());
    }
    fetch::write_atomic(&out.join(PLANT_MANIFEST), m.to_toml().as_bytes())?;
    Ok(report)
}

#[cfg(test)]
mod tests;
