//! The Earth the globe draws (spec 4.7.4 R-3, Q2 (a)): Natural Earth's
//! 1:50m land polygons (their rings are the coastlines) and land borders
//! between countries, public domain ("No permission is needed to use
//! Natural Earth. Crediting the authors is unnecessary." – we credit it
//! anyway: "Made with Natural Earth"). Packed by
//! `tools/globe-data/pack_natural_earth.py` into
//! `assets/globe/natural-earth-50m.bin` (about 200 kB, licence in
//! `assets/globe/manifest.toml`) and compiled into both apps, so the globe
//! works offline and in the browser.
//!
//! Format: `OCWGLB01`, then zlib of: land rings, border strips; each a
//! varint count, then per ring / strip a varint point count and the points
//! as zigzag-varint deltas of (lon, lat) in 1/1000 degree.

use std::sync::{Arc, OnceLock};

/// The packed file shipped with the apps.
pub const BUNDLED: &[u8] = include_bytes!("../../../../assets/globe/natural-earth-50m.bin");
const MAGIC: &[u8; 8] = b"OCWGLB01";
/// Units per degree of the packed points.
const SCALE: f64 = 1000.0;
/// The most bytes the packed body may inflate to (a damaged file).
const MAX_INFLATED: usize = 16 << 20;

/// Natural Earth's land and borders, points as (lat, lon) degrees.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NaturalEarth {
    /// Land polygons' rings (closed implicitly); holes are rings too (the
    /// fill is even-odd).
    pub land: Vec<Vec<[f32; 2]>>,
    /// Land borders between countries (open strips).
    pub borders: Vec<Vec<[f32; 2]>>,
}

/// The shipped data, decoded once.
pub fn bundled() -> Arc<NaturalEarth> {
    static DATA: OnceLock<Arc<NaturalEarth>> = OnceLock::new();
    DATA.get_or_init(|| Arc::new(decode(BUNDLED).expect("the shipped Natural Earth file decodes")))
        .clone()
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn varint(&mut self) -> Result<u64, String> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *self.b.get(self.at).ok_or("globe data: cut short")?;
            self.at += 1;
            v |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err("globe data: bad varint".into())
    }

    fn zigzag(&mut self) -> Result<i64, String> {
        let v = self.varint()?;
        Ok((v >> 1) as i64 ^ -((v & 1) as i64))
    }

    fn parts(&mut self) -> Result<Vec<Vec<[f32; 2]>>, String> {
        let n = self.varint()? as usize;
        if n > self.b.len() {
            return Err("globe data: bad count".into());
        }
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            let m = self.varint()? as usize;
            if m > self.b.len() {
                return Err("globe data: bad count".into());
            }
            let (mut x, mut y) = (0i64, 0i64);
            let mut part = Vec::with_capacity(m);
            for _ in 0..m {
                x += self.zigzag()?;
                y += self.zigzag()?;
                part.push([(y as f64 / SCALE) as f32, (x as f64 / SCALE) as f32]);
            }
            out.push(part);
        }
        Ok(out)
    }
}

/// Reads a packed file.
pub fn decode(bytes: &[u8]) -> Result<NaturalEarth, String> {
    let body = bytes
        .strip_prefix(MAGIC.as_slice())
        .ok_or("globe data: not an OCWGLB01 file")?;
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(body, MAX_INFLATED)
        .map_err(|e| format!("globe data: {e:?}"))?;
    let mut r = Reader { b: &raw, at: 0 };
    let land = r.parts()?;
    let borders = r.parts()?;
    if r.at != raw.len() {
        return Err("globe data: trailing bytes".into());
    }
    Ok(NaturalEarth { land, borders })
}

/// Whether a land ring's edge is a cut of the data, not a coast: along
/// the date line (Russia, Fiji, Antarctica are split there) or the south
/// pole's edge of Antarctica.
pub fn is_cut_edge(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[1].abs() >= 179.99 && b[1].abs() >= 179.99) || (a[0] <= -89.9 && b[0] <= -89.9)
}

impl NaturalEarth {
    pub fn points(&self) -> usize {
        self.land.iter().chain(&self.borders).map(Vec::len).sum()
    }

    /// The land as an equirectangular mask (`width` × `height`, row 0 at
    /// 90° N, column 0 at 180° W; 255 land, 0 sea): even-odd scanlines
    /// through the pixel centres.
    pub fn land_mask(&self, width: usize, height: usize) -> Vec<u8> {
        let mut rows: Vec<Vec<f32>> = vec![Vec::new(); height];
        let to_row = |lat: f32| (90.0 - lat) / 180.0 * height as f32 - 0.5;
        let to_col = |lon: f32| (lon + 180.0) / 360.0 * width as f32;
        for ring in &self.land {
            let n = ring.len();
            for i in 0..n {
                let (a, b) = (ring[i], ring[(i + 1) % n]);
                let (ya, yb) = (to_row(a[0]), to_row(b[0]));
                if ya == yb {
                    continue;
                }
                let (lo, hi) = if ya < yb { (ya, yb) } else { (yb, ya) };
                // Rows whose centre y = j lies in [lo, hi).
                let first = lo.ceil().max(0.0) as isize;
                let last = (hi.ceil() as isize - 1).min(height as isize - 1);
                for j in first..=last {
                    let t = (j as f32 - ya) / (yb - ya);
                    let lon = a[1] + t * (b[1] - a[1]);
                    rows[j as usize].push(to_col(lon));
                }
            }
        }
        let mut mask = vec![0u8; width * height];
        for (j, xs) in rows.iter_mut().enumerate() {
            xs.sort_by(f32::total_cmp);
            for &[a, b] in xs.as_chunks::<2>().0 {
                // Pixels whose centre lies inside [a, b).
                let x0 = (a - 0.5).ceil().max(0.0) as usize;
                let x1 = ((b - 0.5).ceil().max(0.0) as usize).min(width);
                if x0 < x1 {
                    mask[j * width + x0..j * width + x1].fill(255);
                }
            }
        }
        mask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_data_decodes() {
        let ne = bundled();
        assert!(ne.land.len() > 1000, "{} rings", ne.land.len());
        assert!(ne.borders.len() > 300, "{} strips", ne.borders.len());
        assert!(ne.points() > 70_000 && ne.points() < 120_000);
        for p in ne.land.iter().chain(&ne.borders).flatten() {
            assert!(p[0].abs() <= 90.0 && p[1].abs() <= 180.0);
        }
        assert!(BUNDLED.len() < 300_000, "small: {} B", BUNDLED.len());
    }

    #[test]
    fn damaged_files_are_refused() {
        assert!(decode(b"nope").is_err());
        assert!(decode(&BUNDLED[..BUNDLED.len() / 2]).is_err());
        let mut trailing = BUNDLED[..8].to_vec();
        trailing.extend(miniz_oxide::deflate::compress_to_vec_zlib(&[0, 0, 7], 6));
        assert!(decode(&trailing).is_err());
    }

    #[test]
    fn land_mask_knows_land_from_sea() {
        let ne = bundled();
        let (w, h) = (1024, 512);
        let m = ne.land_mask(w, h);
        let at = |lat: f64, lon: f64| {
            let x = (((lon + 180.0) / 360.0) * w as f64) as usize;
            let y = (((90.0 - lat) / 180.0) * h as f64) as usize;
            m[y.min(h - 1) * w + x.min(w - 1)]
        };
        // The Black Forest, the Sahara, Siberia beyond the date line,
        // Antarctica; the Atlantic, the Pacific, the Mediterranean, the
        // Caspian Sea (a hole in Eurasia).
        for (lat, lon) in [
            (48.0, 8.2),
            (23.0, 10.0),
            (66.0, 178.5),
            (-80.0, 0.0),
            (-85.0, 179.0),
        ] {
            assert_eq!(at(lat, lon), 255, "land at {lat} {lon}");
        }
        for (lat, lon) in [(30.0, -40.0), (0.0, -150.0), (35.0, 18.0), (42.0, 50.5)] {
            assert_eq!(at(lat, lon), 0, "sea at {lat} {lon}");
        }
        let land = m.iter().filter(|v| **v > 0).count() as f64 / m.len() as f64;
        // About 29 % of the surface, more in this projection (the poles).
        assert!(land > 0.25 && land < 0.40, "{land}");
    }

    #[test]
    fn cut_edges_are_not_coasts() {
        assert!(is_cut_edge([60.0, 180.0], [65.0, 180.0]));
        assert!(is_cut_edge([-90.0, 10.0], [-90.0, 20.0]));
        assert!(!is_cut_edge([47.0, 7.0], [47.1, 7.2]));
    }
}
