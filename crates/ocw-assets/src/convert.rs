//! Source maps (albedo, normal, roughness, AO; JPEG / PNG from ambientCG
//! and Poly Haven) → the library's GPU textures (spec §4.6, Phase 8 T1):
//!
//! - `<id>.albedo.ktx2`: BC7 sRGB, albedo in RGB (ambient occlusion baked
//!   in, softened), roughness in alpha;
//! - `<id>.normal.ktx2`: BC5, the tangent-space normal's x and y (OpenGL
//!   convention: +y = up in the image, [`crate::relief`] refuses any other;
//!   the shaders' `maps::lean`); z is rebuilt in the shader.
//!
//! Both at [`SIZE`] (the library's texture size) with a full mip chain (albedo averaged in linear light,
//! normals renormalised per level). BC5 comes from `texpresso` (pure Rust,
//! deterministic), BC7, ASTC and ETC2 / EAC from the encoders behind `ctt`
//! ([`encode_block`]). The mean albedo (linear RGB) goes into the
//! metadata, for the far colour of the land classes.
//!
//! The browser's set ([`crate::web_set`], realism plan E1) is the same two
//! textures in the format family the visitor's GPU reads
//! ([`crate::web_set::Family`]).

use crate::ktx2::{TexFormat, Texture, full_chain};
pub use crate::materials::{META_ID, META_MEAN, TEXTURE_SIZE as SIZE};
use crate::web_set::Family;

/// How strongly the ambient occlusion map darkens the albedo (0 … 1).
pub const AO_STRENGTH: f32 = 0.6;

/// sRGB (0 … 1) → linear.
pub fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear → sRGB (0 … 1).
pub fn to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// An image as floats, `channels` per texel, row-major.
#[derive(Debug, Clone, PartialEq)]
pub struct Plane {
    pub width: u32,
    pub height: u32,
    pub channels: usize,
    pub data: Vec<f32>,
}

impl Plane {
    pub fn new(width: u32, height: u32, channels: usize) -> Self {
        Self {
            width,
            height,
            channels,
            data: vec![0.0; width as usize * height as usize * channels],
        }
    }

    /// From 8-bit texels (`channels` per texel), values 0 … 1.
    pub fn from_u8(width: u32, height: u32, channels: usize, bytes: &[u8]) -> Self {
        Self {
            width,
            height,
            channels,
            data: bytes.iter().map(|&b| f32::from(b) / 255.0).collect(),
        }
    }

    pub fn at(&self, x: u32, y: u32, c: usize) -> f32 {
        self.data[(y as usize * self.width as usize + x as usize) * self.channels + c]
    }

    fn set(&mut self, x: u32, y: u32, c: usize, v: f32) {
        let i = (y as usize * self.width as usize + x as usize) * self.channels + c;
        self.data[i] = v;
    }

    /// Bilinear resample to `w × h` (wrapping: the maps tile).
    pub fn resized(&self, w: u32, h: u32) -> Self {
        if (w, h) == (self.width, self.height) {
            return self.clone();
        }
        let mut out = Plane::new(w, h, self.channels);
        let (sx, sy) = (self.width as f32 / w as f32, self.height as f32 / h as f32);
        // Area average when shrinking by an integer factor, else bilinear.
        for y in 0..h {
            for x in 0..w {
                let fx = (x as f32 + 0.5) * sx - 0.5;
                let fy = (y as f32 + 0.5) * sy - 0.5;
                let (x0, y0) = (fx.floor(), fy.floor());
                let (tx, ty) = (fx - x0, fy - y0);
                let wrap = |v: f32, n: u32| (v as i64).rem_euclid(i64::from(n)) as u32;
                let (xa, xb) = (wrap(x0, self.width), wrap(x0 + 1.0, self.width));
                let (ya, yb) = (wrap(y0, self.height), wrap(y0 + 1.0, self.height));
                for c in 0..self.channels {
                    let top = self.at(xa, ya, c) * (1.0 - tx) + self.at(xb, ya, c) * tx;
                    let bot = self.at(xa, yb, c) * (1.0 - tx) + self.at(xb, yb, c) * tx;
                    out.set(x, y, c, top * (1.0 - ty) + bot * ty);
                }
            }
        }
        out
    }

    /// The next mip level: 2 × 2 box average.
    pub fn half(&self) -> Self {
        let (w, h) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let mut out = Plane::new(w, h, self.channels);
        for y in 0..h {
            for x in 0..w {
                for c in 0..self.channels {
                    let at = |dx: u32, dy: u32| {
                        self.at(
                            (2 * x + dx).min(self.width - 1),
                            (2 * y + dy).min(self.height - 1),
                            c,
                        )
                    };
                    out.set(x, y, c, (at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) / 4.0);
                }
            }
        }
        out
    }

    /// Mean of channel `c`.
    pub fn mean(&self, c: usize) -> f32 {
        let n = (self.width * self.height) as usize;
        (0..n)
            .map(|i| self.data[i * self.channels + c])
            .sum::<f32>()
            / n as f32
    }
}

/// The source maps of a material, decoded (values 0 … 1, as stored:
/// albedo sRGB, the others linear).
pub struct SourceMaps {
    /// RGB.
    pub albedo: Plane,
    /// RGB, OpenGL convention.
    pub normal: Plane,
    /// One channel.
    pub roughness: Plane,
    /// One channel; `None`: no occlusion map.
    pub ao: Option<Plane>,
}

/// Albedo (linear RGB, AO applied) and roughness (A) at `size`.
pub fn albedo_rough(maps: &SourceMaps, size: u32) -> Plane {
    let a = maps.albedo.resized(size, size);
    let r = maps.roughness.resized(size, size);
    let ao = maps.ao.as_ref().map(|p| p.resized(size, size));
    let mut out = Plane::new(size, size, 4);
    for y in 0..size {
        for x in 0..size {
            let occ = ao
                .as_ref()
                .map_or(1.0, |p| 1.0 - AO_STRENGTH * (1.0 - p.at(x, y, 0)));
            for c in 0..3 {
                out.set(x, y, c, to_linear(a.at(x, y, c)) * occ);
            }
            out.set(x, y, 3, r.at(x, y, 0));
        }
    }
    out
}

/// Unit normals (xyz, −1 … 1) at `size`.
pub fn normals(maps: &SourceMaps, size: u32) -> Plane {
    let n = maps.normal.resized(size, size);
    let mut out = Plane::new(size, size, 3);
    for y in 0..size {
        for x in 0..size {
            let v = [0, 1, 2].map(|c| n.at(x, y, c) * 2.0 - 1.0);
            let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
            for (c, vc) in v.iter().enumerate() {
                out.set(x, y, c, vc / len);
            }
        }
    }
    out
}

/// One level (`rgba`: tight RGBA8, stored values) in `format`. A normal's
/// x and y come in red and green; ASTC stores them as x in RGB, y in alpha.
pub fn encode_block(format: TexFormat, rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    use ctt::encoders::{Encoder, astcenc, bc7f, etcpak};
    let bcn = |f: texpresso::Format| {
        let mut out = vec![0u8; f.compressed_size(w as usize, h as usize)];
        let params = texpresso::Params {
            algorithm: texpresso::Algorithm::ClusterFit,
            ..Default::default()
        };
        f.compress(rgba, w as usize, h as usize, params, &mut out);
        out
    };
    let astc = |usage| {
        Encoder::Astcenc(astcenc::AstcencSettings {
            usage,
            preset: Some(astcenc::astc::Preset::Thorough),
            ..Default::default()
        })
    };
    let encoder = match format {
        TexFormat::Bc3Srgb => return Ok(bcn(texpresso::Format::Bc3)),
        TexFormat::Bc5 => return Ok(bcn(texpresso::Format::Bc5)),
        TexFormat::Rgba8 | TexFormat::Rgba8Srgb => return Ok(rgba.to_vec()),
        TexFormat::Bc7Srgb => Encoder::Bc7f(bc7f::Bc7fSettings::default()),
        TexFormat::Astc6x6Srgb => astc(astcenc::AstcencUsage::Color),
        TexFormat::Astc6x6 => astc(astcenc::AstcencUsage::NormalMap {
            swizzle: astcenc::NormalSwizzle::AstcDefault,
        }),
        TexFormat::Etc2Srgb | TexFormat::EacRg => {
            Encoder::Etcpak(etcpak::EtcpakSettings::default())
        }
    };
    let srgb = matches!(
        format,
        TexFormat::Bc7Srgb | TexFormat::Astc6x6Srgb | TexFormat::Etc2Srgb
    );
    let image = ctt::ImageRef {
        surfaces: vec![vec![ctt::SurfaceRef {
            data: rgba,
            width: w,
            height: h,
            depth: 1,
            stride: w * 4,
            slice_stride: 0,
        }]],
        kind: ctt::TextureKind::Texture2D,
        desc: ctt::FormatDesc {
            format: if srgb {
                ctt::Format::R8G8B8A8_SRGB
            } else {
                ctt::Format::R8G8B8A8_UNORM
            },
            color_space: if srgb {
                ctt::ColorSpace::Srgb
            } else {
                ctt::ColorSpace::Linear
            },
            alpha: ctt::AlphaMode::Straight,
        },
    };
    let settings = ctt::ConvertSettings {
        format: Some(ctt::TargetFormat::Compressed {
            format: format.vk(),
            encoder,
        }),
        quality: ctt::Quality::VerySlow,
        allow_discarding_alpha: true,
        ..Default::default()
    };
    let out = ctt::convert(image, settings).map_err(|e| format!("{format:?}: {e}"))?;
    let data = out
        .surfaces
        .into_iter()
        .flatten()
        .next()
        .ok_or("no surface")?
        .data;
    if data.len() != format.level_bytes(w, h) {
        return Err(format!("{format:?}: {} bytes for {w} × {h}", data.len()));
    }
    Ok(data)
}

/// The mip chain of `plane` in `format`: `next` finishes a halved level,
/// `stored` turns one into the RGBA8 the encoders take.
fn encode_chain(
    plane: &Plane,
    format: TexFormat,
    metadata: Vec<(String, String)>,
    next: impl Fn(&mut Plane),
    stored: impl Fn(&Plane) -> Vec<u8>,
) -> Result<Texture, String> {
    let mut planes = vec![plane.clone()];
    for i in 1..full_chain(plane.width, plane.height) {
        let mut p = planes[i as usize - 1].half();
        next(&mut p);
        planes.push(p);
    }
    encode_levels(&planes, format, metadata, stored)
}

/// A texture of finished levels, largest first; `stored` turns one into
/// the RGBA8 the encoders take.
pub fn encode_levels(
    planes: &[Plane],
    format: TexFormat,
    metadata: Vec<(String, String)>,
    stored: impl Fn(&Plane) -> Vec<u8>,
) -> Result<Texture, String> {
    let first = planes.first().ok_or("a texture without levels")?;
    let levels = planes
        .iter()
        .map(|p| encode_block(format, &stored(p), p.width, p.height))
        .collect::<Result<_, _>>()?;
    Ok(Texture {
        format,
        width: first.width,
        height: first.height,
        layers: 1,
        levels,
        metadata,
    })
}

/// Albedo (linear) and roughness as stored: sRGB and linear RGBA8.
pub fn stored_albedo(p: &Plane) -> Vec<u8> {
    let c = |v: f32| (to_srgb(v) * 255.0).round() as u8;
    p.data
        .chunks(4)
        .flat_map(|t| {
            let rough = (t[3].clamp(0.0, 1.0) * 255.0).round() as u8;
            [c(t[0]), c(t[1]), c(t[2]), rough]
        })
        .collect()
}

/// Unit normals as stored: x in red, y in green.
pub fn stored_normals(p: &Plane) -> Vec<u8> {
    let q = |v: f32| ((v * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
    p.data
        .chunks(3)
        .flat_map(|t| [q(t[0]), q(t[1]), 0, 255])
        .collect()
}

fn albedo_metadata(plane: &Plane, id: &str) -> Vec<(String, String)> {
    assert_eq!(plane.channels, 4);
    let mean = [plane.mean(0), plane.mean(1), plane.mean(2)];
    vec![
        (META_ID.into(), id.into()),
        (
            META_MEAN.into(),
            format!("{:.5} {:.5} {:.5}", mean[0], mean[1], mean[2]),
        ),
    ]
}

/// Albedo + roughness → the family's sRGB texture with mips.
pub fn encode_albedo(plane: &Plane, id: &str, family: Family) -> Result<Texture, String> {
    let metadata = albedo_metadata(plane, id);
    encode_chain(plane, family.albedo(), metadata, |_| {}, stored_albedo)
}

/// [`encode_albedo`] with the relief of `normals` (unit, as large as
/// `plane`) in the smaller levels' roughness ([`rough_levels`]).
pub fn encode_albedo_with_relief(
    plane: &Plane,
    normals: &Plane,
    id: &str,
    family: Family,
) -> Result<Texture, String> {
    let metadata = albedo_metadata(plane, id);
    encode_levels(
        &rough_levels(plane, normals),
        family.albedo(),
        metadata,
        stored_albedo,
    )
}

/// The levels of `plane` (albedo and roughness), where the relief a level
/// no longer shows is in its roughness. The normals of the smaller levels
/// get flat (their bumps average out), and with the blades' or grains' own
/// roughness a whole slope would shine like one wet blade. A bumpy surface
/// from afar is a flat, rougher one: the bumps' normals scatter about the
/// mean by a von Mises–Fisher lobe of the concentration κ that the length r
/// of their mean tells (κ = (3r − r³) / (1 − r²)), which widens the
/// highlight's α² (roughness⁴) by 2 / κ. The first level stays the picture's.
pub fn rough_levels(plane: &Plane, normals: &Plane) -> Vec<Plane> {
    assert_eq!((plane.channels, normals.channels), (4, 3));
    assert_eq!(
        (plane.width, plane.height),
        (normals.width, normals.height),
        "the pictures of one material"
    );
    let mut out = vec![plane.clone()];
    // The means: not of unit length, and of the highlight's width.
    let mut mean = normals.clone();
    let mut wide = plane.clone();
    wide.data
        .chunks_mut(4)
        .for_each(|t| t[3] = t[3].clamp(0.0, 1.0).powi(4));
    for _ in 1..full_chain(plane.width, plane.height) {
        (mean, wide) = (mean.half(), wide.half());
        let mut level = wide.clone();
        for (t, n) in level.data.chunks_mut(4).zip(mean.data.chunks(3)) {
            let r = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().min(1.0);
            let spread = 2.0 * (1.0 - r * r) / (3.0 * r - r * r * r).max(1e-6);
            t[3] = (t[3] + spread).clamp(0.0, 1.0).powf(0.25);
        }
        out.push(level);
    }
    out
}

/// Unit normals → the family's x, y texture with mips (renormalised per
/// level).
pub fn encode_normal(plane: &Plane, id: &str, family: Family) -> Result<Texture, String> {
    assert_eq!(plane.channels, 3);
    let renormalise = |p: &mut Plane| {
        for t in p.data.chunks_mut(3) {
            let len = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt().max(1e-6);
            t.iter_mut().for_each(|v| *v /= len);
        }
    };
    let metadata = vec![(META_ID.into(), id.into())];
    encode_chain(
        plane,
        family.normal(),
        metadata,
        renormalise,
        stored_normals,
    )
}

/// Decodes level `i` of a plain texture to RGBA8 as a GPU samples it (for
/// tests and the converter's report); a normal's x is in red, its y in
/// green or (ASTC) in alpha.
pub fn decode_level(t: &Texture, i: usize) -> Vec<u8> {
    let (w, h) = t.level_size(i);
    let (w, h) = (w as usize, h as usize);
    let data = &t.levels[i];
    let bcn = |f: texpresso::Format| {
        let mut out = vec![0u8; w * h * 4];
        f.decompress(data, w, h, &mut out);
        out
    };
    // The other decoders write BGRA words.
    let words = |f: &dyn Fn(&mut [u32]) -> Result<(), &'static str>| {
        let mut out = vec![0u32; w * h];
        f(&mut out).expect("a texture's levels have their size");
        out.iter()
            .flat_map(|p| {
                let [b, g, r, a] = p.to_le_bytes();
                [r, g, b, a]
            })
            .collect()
    };
    match t.format {
        TexFormat::Bc3Srgb => bcn(texpresso::Format::Bc3),
        TexFormat::Bc5 => bcn(texpresso::Format::Bc5),
        TexFormat::Rgba8 | TexFormat::Rgba8Srgb => data.clone(),
        TexFormat::Bc7Srgb => words(&|o| texture2ddecoder::decode_bc7(data, w, h, o)),
        TexFormat::Astc6x6 | TexFormat::Astc6x6Srgb => {
            words(&|o| texture2ddecoder::decode_astc(data, w, h, 6, 6, o))
        }
        TexFormat::Etc2Srgb => words(&|o| texture2ddecoder::decode_etc2_rgba8(data, w, h, o)),
        TexFormat::EacRg => {
            let (x, y) = (eac_half(data, 0, w, h), eac_half(data, 8, w, h));
            x.iter()
                .zip(&y)
                .flat_map(|(x, y)| [*x, *y, 0, 255])
                .collect()
        }
    }
}

/// One channel of an EAC RG level (`at` 0 or 8: its half of each block).
/// The channel's bits are ETC2's alpha block, which is how it is decoded
/// here: texture2ddecoder 0.1.2 reads the indices of its own EAC decoder
/// in the wrong byte order.
fn eac_half(data: &[u8], at: usize, w: usize, h: usize) -> Vec<u8> {
    let mut blocks = Vec::with_capacity(data.len());
    for b in data.as_chunks::<16>().0 {
        blocks.extend_from_slice(&b[at..at + 8]);
        blocks.extend_from_slice(&[0; 8]);
    }
    let mut out = vec![0u32; w * h];
    texture2ddecoder::decode_etc2_rgba8(&blocks, w, h, &mut out)
        .expect("a texture's levels have their size");
    out.iter().map(|p| p.to_le_bytes()[3]).collect()
}

/// How far a texture's level 0 is from the values it was made from: the
/// PSNR (dB) of the colour channels and of the fourth (roughness; `None`
/// for a normal), `want` as stored RGBA8.
pub fn psnr(t: &Texture, want: &[u8]) -> (f64, Option<f64>) {
    let got = decode_level(t, 0);
    let normal = matches!(
        t.format,
        TexFormat::Bc5 | TexFormat::Astc6x6 | TexFormat::EacRg
    );
    let y = if t.format == TexFormat::Astc6x6 { 3 } else { 1 };
    let (mut c, mut a) = (0.0f64, 0.0f64);
    let d = |x: u8, y: u8| f64::from(i32::from(x) - i32::from(y)).powi(2);
    for (g, w) in got.as_chunks::<4>().0.iter().zip(want.as_chunks::<4>().0) {
        if normal {
            c += (d(g[0], w[0]) + d(g[y], w[1])) / 2.0;
        } else {
            c += (d(g[0], w[0]) + d(g[1], w[1]) + d(g[2], w[2])) / 3.0;
            a += d(g[3], w[3]);
        }
    }
    let n = (want.len() / 4) as f64;
    let db = |se: f64| 10.0 * (255.0f64.powi(2) / (se / n).max(1e-9)).log10();
    (db(c), (!normal).then(|| db(a)))
}

/// Decodes an encoded JPEG / PNG source map (`channels`: 3 = RGB, 1 = the
/// first channel / luma).
pub fn decode_image(bytes: &[u8], channels: usize) -> Result<Plane, String> {
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let (w, h) = (img.width(), img.height());
    Ok(match channels {
        1 => Plane::from_u8(w, h, 1, img.to_luma8().as_raw()),
        3 => Plane::from_u8(w, h, 3, img.to_rgb8().as_raw()),
        _ => return Err(format!("{channels} channels")),
    })
}

/// One channel of a decoded RGB plane (Poly Haven's packed AO / rough /
/// metal map: R = AO, G = roughness).
pub fn channel(p: &Plane, c: usize) -> Plane {
    Plane {
        width: p.width,
        height: p.height,
        channels: 1,
        data: p.data.chunks(p.channels).map(|t| t[c]).collect(),
    }
}

#[cfg(test)]
#[allow(clippy::needless_range_loop)] // parallel arrays
mod tests {
    use super::*;
    use crate::stable::Stable;

    /// A synthetic material: stones on a gradient, with bumps.
    fn sample(size: u32) -> SourceMaps {
        let mut albedo = Plane::new(size, size, 3);
        let mut normal = Plane::new(size, size, 3);
        let mut roughness = Plane::new(size, size, 1);
        let mut ao = Plane::new(size, size, 1);
        for y in 0..size {
            for x in 0..size {
                let (u, v) = (x as f32 / size as f32, y as f32 / size as f32);
                let stone = ((u * 8.0).fract() - 0.5).hypot_st((v * 8.0).fract() - 0.5) < 0.35;
                let base = if stone {
                    [0.55, 0.52, 0.48]
                } else {
                    [0.30, 0.42, 0.18]
                };
                for c in 0..3 {
                    albedo.set(x, y, c, base[c] * (0.9 + 0.2 * u));
                }
                let (nx, ny) = ((u * 50.0).sin() * 0.3, (v * 50.0).cos() * 0.3);
                let nz = (1.0 - nx * nx - ny * ny).sqrt();
                for (c, val) in [nx, ny, nz].iter().enumerate() {
                    normal.set(x, y, c, val * 0.5 + 0.5);
                }
                roughness.set(x, y, 0, if stone { 0.6 } else { 0.9 });
                ao.set(x, y, 0, if stone { 1.0 } else { 0.7 });
            }
        }
        SourceMaps {
            albedo,
            normal,
            roughness,
            ao: Some(ao),
        }
    }

    #[test]
    fn srgb_round_trip() {
        for i in 0..=255u8 {
            let c = f32::from(i) / 255.0;
            assert!((to_srgb(to_linear(c)) - c).abs() < 1e-4);
        }
    }

    #[test]
    fn mips_average_in_linear_light_and_resizing_wraps() {
        // A black / white checker averages to 0.5 linear = 0.735 sRGB.
        let mut p = Plane::new(2, 2, 4);
        p.set(0, 0, 0, 1.0);
        p.set(1, 1, 0, 1.0);
        let h = p.half();
        assert_eq!((h.width, h.height), (1, 1));
        assert!((h.at(0, 0, 0) - 0.5).abs() < 1e-6);
        let m = sample(64);
        let r = m.albedo.resized(32, 32);
        assert!((r.mean(1) - m.albedo.mean(1)).abs() < 0.01);
    }

    /// Statistical image test of a material sample (spec Phase 8E): after
    /// block compression, in every family, the albedo keeps its mean colour and detail
    /// (PSNR), the roughness its values, the normals their direction.
    #[test]
    fn compressed_material_sample_keeps_its_look() {
        for (family, size) in [(Family::Bc, 128), (Family::Astc, 192), (Family::Etc2, 128)] {
            sample_keeps_its_look(family, size);
        }
    }

    fn sample_keeps_its_look(family: Family, size: u32) {
        let maps = sample(size);
        let ar = albedo_rough(&maps, size);
        let t = encode_albedo(&ar, "sample", family).unwrap();
        assert_eq!(t.format, family.albedo());
        assert_eq!(t.levels.len(), 8);
        t.check().unwrap();
        let decoded = decode_level(&t, 0);
        // Against the values as they are stored (8 bits): BC7 comes so
        // close that their rounding would be most of the difference.
        let stored = stored_albedo(&ar);
        let mut se = 0.0f64;
        let mut sum = [0.0f64; 3];
        for (i, px) in decoded.chunks(4).enumerate() {
            for c in 0..3 {
                let got = f32::from(px[c]);
                se += f64::from((f32::from(stored[i * 4 + c]) - got).powi(2));
                sum[c] += f64::from(to_linear(got / 255.0));
            }
            let rough = f32::from(px[3]) / 255.0;
            let off = (rough - ar.data[i * 4 + 3]).abs();
            // (The desktop's own as tight as with BC3.)
            let most = if family == Family::Bc { 0.03 } else { 0.08 };
            assert!(off < most, "{family:?}: roughness off by {off}");
        }
        let n = f64::from(size * size);
        let psnr = 10.0 * (255.0f64.powi(2) / (se / (3.0 * n))).log10();
        // (ETC2 is the fallback, and its encoder a fast one.)
        let least = if family == Family::Etc2 { 25.0 } else { 30.0 };
        assert!(psnr > least, "{family:?}: PSNR {psnr:.1} dB");
        let (colour, rough) = super::psnr(&t, &stored);
        assert!((colour - psnr).abs() < 1e-6, "{colour:.1} / {psnr:.1}");
        assert!(rough.unwrap() > 30.0, "{family:?}: {rough:?}");
        for c in 0..3 {
            let mean = sum[c] / n;
            let off = (mean - f64::from(ar.mean(c))).abs();
            assert!(off < 0.01, "{family:?} channel {c}: {off}");
        }
        // The mean colour travels in the metadata.
        let mean: Vec<f32> = t
            .meta(META_MEAN)
            .unwrap()
            .split(' ')
            .map(|v| v.parse().unwrap())
            .collect();
        assert!((mean[1] - ar.mean(1)).abs() < 1e-4);
        // AO darkens the grass between the stones.
        let lit = albedo_rough(
            &SourceMaps {
                ao: None,
                ..sample(size)
            },
            size,
        );
        assert!(lit.mean(1) > ar.mean(1));

        let nt = encode_normal(&normals(&maps, size), "sample", family).unwrap();
        assert_eq!(nt.format, family.normal());
        let nd = decode_level(&nt, 0);
        let src = normals(&maps, size);
        let mut worst = 0.0f32;
        for (i, px) in nd.chunks(4).enumerate() {
            // The shaders' `normal_xy`: y in green, or in alpha where that
            // is not 1 (ASTC).
            let y = if px[3] == 255 { px[1] } else { px[3] };
            assert_eq!(px[3] == 255, family != Family::Astc);
            let x = f32::from(px[0]) / 255.0 * 2.0 - 1.0;
            let y = f32::from(y) / 255.0 * 2.0 - 1.0;
            worst = worst
                .max((x - src.data[i * 3]).abs())
                .max((y - src.data[i * 3 + 1]).abs());
        }
        assert!(worst < 0.12, "{family:?}: normal error {worst}");
        // The smallest levels are flat: the bumps average out.
        let last = decode_level(&nt, nt.levels.len() - 1);
        assert!((i32::from(last[0]) - 128).abs() < 12);
    }

    /// A field of glossy blades standing every way is a dull field from
    /// afar: the smaller levels' highlight is the mean of the blades', where
    /// the blades' own roughness gave a flat, wet-looking sheet (spec 4.6:
    /// a dry slope on Tenerife shone like a mirror).
    #[test]
    fn bumps_too_small_to_see_make_the_ground_rough() {
        let size = 64u32;
        let gloss = 0.26f32;
        let mut colour = Plane::new(size, size, 4);
        let mut bumps = Plane::new(size, size, 3);
        // Normal-distributed slopes (Box – Muller over a small generator).
        let mut seed = 7u64;
        let mut unit = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            ((seed >> 33) as f32 + 1.0) / (1u64 << 31) as f32
        };
        for y in 0..size {
            for x in 0..size {
                colour.set(x, y, 3, gloss);
                let r = 0.28 * (-2.0 * unit().ln()).sqrt();
                let turn = unit() * std::f32::consts::TAU;
                let (a, b) = (r * turn.cos(), r * turn.sin());
                let k = 1.0 / (1.0 + a * a + b * b).sqrt();
                for (c, v) in [a * k, b * k, k].into_iter().enumerate() {
                    bumps.set(x, y, c, v);
                }
            }
        }
        // The highlight (GGX) of a surface that leans by the cosine `c`.
        let shine = |c: f32, rough: f32| {
            let a2 = rough.powi(4);
            a2 / (std::f32::consts::PI * (c * c * (a2 - 1.0) + 1.0).powi(2))
        };
        let levels = rough_levels(&colour, &bumps);
        assert_eq!(levels.len(), full_chain(size, size) as usize);
        assert_eq!(levels[0], colour, "close by: the blades' own");
        let far = levels.last().unwrap().at(0, 0, 3);
        assert!((0.57..0.66).contains(&far), "{far}");
        for lean in [0.0f32, 10.0, 20.0, 30.0] {
            let h = [lean.to_radians().sin(), 0.0, lean.to_radians().cos()];
            let exact = (bumps.data.chunks(3))
                .map(|n| shine((n[0] * h[0] + n[2] * h[2]).max(0.0), gloss))
                .sum::<f32>()
                / (size * size) as f32;
            let drawn = shine(h[2], far);
            assert!(
                (0.65..1.5).contains(&(drawn / exact)),
                "{lean}: {drawn} {exact}"
            );
            if lean == 0.0 {
                assert!(shine(1.0, gloss) > 20.0 * exact, "the wet sheet of before");
            }
        }
        // It only grows with the distance, and a flat picture keeps its own.
        for l in levels.windows(2) {
            assert!(l[1].mean(3) >= l[0].mean(3) - 1e-3);
        }
        let mut flat = Plane::new(size, size, 3);
        flat.data.chunks_mut(3).for_each(|n| n[2] = 1.0);
        for l in rough_levels(&colour, &flat) {
            assert!((l.mean(3) - gloss).abs() < 1e-3);
        }
    }

    #[test]
    fn encoding_is_deterministic_and_survives_ktx2() {
        for (family, px) in [(Family::Bc, 32), (Family::Astc, 24), (Family::Etc2, 32)] {
            let maps = sample(px);
            let ar = albedo_rough(&maps, px);
            let a = encode_albedo(&ar, "x", family).unwrap();
            let b = encode_albedo(&ar, "x", family).unwrap();
            assert_eq!(a, b);
            let back = crate::ktx2::read(&crate::ktx2::write(&a).unwrap()).unwrap();
            assert_eq!(back.levels, a.levels);
            assert_eq!(back.meta(META_ID), Some("x"));
        }
    }

    /// BC7 takes BC3's bytes and comes closer to the source (the desktop's
    /// look may only get better, realism plan E1).
    #[test]
    fn bc7_is_closer_to_the_source_than_bc3() {
        let ar = albedo_rough(&sample(64), 64);
        let rgba = stored_albedo(&ar);
        let of = |format| {
            let level = encode_block(format, &rgba, 64, 64).unwrap();
            let bytes = level.len();
            let t = Texture {
                format,
                width: 64,
                height: 64,
                layers: 1,
                levels: vec![level],
                metadata: vec![],
            };
            (psnr(&t, &rgba).0, bytes)
        };
        let (bc3, bc7) = (of(TexFormat::Bc3Srgb), of(TexFormat::Bc7Srgb));
        assert!(bc7.0 > bc3.0, "{bc7:?} / {bc3:?}");
        assert_eq!(bc7.1, bc3.1);
    }
}
