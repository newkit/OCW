//! The grade of "Vivid color mode" (spec 11.4.5): `vivid.json` has its few
//! numbers, fitted by `make fit-colour` to the pictures the user graded by
//! hand; here they become the graded table ([`Table`]). The twin of
//! `scripts/colour_fit.py` (`display_grade`, `bake`), which writes the file:
//! `check` in it holds texels both have to make. Pure.
//!
//! Three hundred numbers instead of a 2 MB table: nothing to download, and
//! a new fit is a readable change.

use bevy::image::Image;
use serde::Deserialize;
use std::f32::consts::TAU;

use super::table::{Rgb, Table, from_oklab, to_oklab};

/// The committed look.
const VIVID: &str = include_str!("vivid.json");

/// Lightness and chroma where the curves have their points.
const L_KNOTS: [f32; 11] = [
    0.0, 0.12, 0.22, 0.32, 0.42, 0.52, 0.62, 0.72, 0.82, 0.91, 1.0,
];
const GAIN_L_KNOTS: [f32; 8] = [0.0, 0.25, 0.4, 0.55, 0.7, 0.82, 0.92, 1.0];
const GAIN_C_KNOTS: [f32; 7] = [0.0, 0.03, 0.06, 0.1, 0.15, 0.22, 0.32];
/// Oklab chroma at which a hue counts half: a grey has none.
const HUE_FROM: f32 = 0.02;
/// The share of the largest chroma from which colours are eased in.
const KNEE: f32 = 0.8;

#[derive(Debug, Deserialize)]
struct File {
    look: Look,
    #[cfg(test)]
    check: Vec<Check>,
}

/// A texel (red, green, blue index) and its colour.
#[cfg(test)]
#[derive(Debug, Deserialize)]
struct Check {
    at: [usize; 3],
    rgb: Rgb,
}

#[derive(Debug, Deserialize)]
struct Look {
    tonemapper: String,
    carrier: String,
    key: f32,
    exposure: f32,
    grade: Grade,
}

/// A grade of the finished picture, in Oklab (`colour_fit.display_grade`).
#[derive(Debug, Clone, Deserialize)]
pub struct Grade {
    lightness: [f32; 11],
    gain_by_lightness: [f32; 8],
    gain_by_chroma: [f32; 7],
    gain_by_hue: [f32; 12],
    turn_by_hue: [f32; 12],
    tint: [f32; 2],
    /// The largest chroma gain of blue-green to blue in the middle
    /// lightnesses: distant forest in haze stays forest.
    blue_cap: f32,
    /// The largest chroma gain of skin, whose hue does not turn either: it
    /// keeps its colour and does not go ochre.
    skin_cap: f32,
}

/// "Vivid color mode" at 100 % as a table; `tony`: Bevy's TonyMcMapface
/// table.
pub fn table(tony: &Image) -> Result<Table, String> {
    let file: File = serde_json::from_str(VIVID).map_err(|e| format!("vivid.json: {e}"))?;
    let look = file.look;
    if look.tonemapper != "TonyMcMapface" || look.carrier != "table" {
        return Err(format!("vivid.json: {} {}", look.tonemapper, look.carrier));
    }
    let mut t = Table::of_tony_at(tony, look.exposure - look.key)?;
    let grade = Grader::new(&look.grade);
    for c in &mut t.0 {
        *c = grade.apply(*c);
    }
    Table::new(t.0)
}

/// A smooth curve through points, ready to be read (monotone cubic,
/// Fritsch–Carlson: it never overshoots them); flat outside.
struct Curve {
    x: &'static [f32],
    y: Vec<f32>,
    slope: Vec<f32>,
}

impl Curve {
    fn new(x: &'static [f32], y: &[f32]) -> Self {
        let n = x.len();
        let h: Vec<f32> = x.windows(2).map(|w| w[1] - w[0]).collect();
        let d: Vec<f32> = (0..n - 1).map(|i| (y[i + 1] - y[i]) / h[i]).collect();
        let mut slope = vec![0.0; n];
        for i in 1..n - 1 {
            if d[i] * d[i - 1] > 0.0 {
                let (w1, w2) = (2.0 * h[i] + h[i - 1], h[i] + 2.0 * h[i - 1]);
                slope[i] = (w1 + w2) / (w1 / d[i - 1] + w2 / d[i]);
            }
        }
        slope[0] = d[0];
        slope[n - 1] = d[n - 2];
        Self {
            x,
            y: y.to_vec(),
            slope,
        }
    }

    fn at(&self, x: f32) -> f32 {
        let n = self.x.len();
        let x = x.clamp(self.x[0], self.x[n - 1]);
        let i = self.x[1..n - 1].iter().take_while(|k| x >= **k).count();
        let h = self.x[i + 1] - self.x[i];
        let t = (x - self.x[i]) / h;
        let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * self.y[i]
            + (t3 - 2.0 * t2 + t) * h * self.slope[i]
            + (3.0 * t2 - 2.0 * t3) * self.y[i + 1]
            + (t3 - t2) * h * self.slope[i + 1]
    }
}

/// A smooth closed curve through values at equal hue steps (cubic
/// B-spline weights).
fn ring(v: &[f32; 12], h: f32) -> f32 {
    let x = (h / TAU).rem_euclid(1.0) * 12.0;
    let i = x as usize;
    let t = x - i as f32;
    let at = |k: usize| v[(i + 11 + k) % 12];
    let (t2, t3) = (t * t, t * t * t);
    ((1.0 - t).powi(3) * at(0)
        + (3.0 * t3 - 6.0 * t2 + 4.0) * at(1)
        + (-3.0 * t3 + 3.0 * t2 + 3.0 * t + 1.0) * at(2)
        + t3 * at(3))
        / 6.0
}

fn fade(x: f32, a: f32, b: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 0 where the blue cap holds, 1 where it does not (lightness, hue in
/// radians); soft in between.
fn free_of_cap(l: f32, h: f32) -> f32 {
    let deg = h.to_degrees().rem_euclid(360.0);
    1.0 - fade(deg, 170.0, 195.0)
        * (1.0 - fade(deg, 255.0, 280.0))
        * fade(l, 0.30, 0.42)
        * (1.0 - fade(l, 0.66, 0.78))
}

/// 0 for skin of every tone in every light (Oklab hue 42 – 74, chroma up to
/// 0.1), 1 for other hues, greys and strong orange; soft in between.
fn free_of_skin(c: f32, h: f32) -> f32 {
    let deg = h.to_degrees().rem_euclid(360.0);
    1.0 - fade(deg, 15.0, 42.0)
        * (1.0 - fade(deg, 74.0, 98.0))
        * fade(c, 0.006, 0.03)
        * (1.0 - fade(c, 0.1, 0.16))
}

const GAMUT: (usize, usize) = (129, 360);

/// The largest Oklab chroma sRGB can show, by lightness and hue.
struct Gamut(Vec<f32>);

impl Gamut {
    fn new() -> Self {
        let mut top = Vec::with_capacity(GAMUT.0 * GAMUT.1);
        let sides: Vec<(f32, f32)> = (0..GAMUT.1)
            .map(|j| (j as f32 * TAU / GAMUT.1 as f32).sin_cos())
            .collect();
        for i in 0..GAMUT.0 {
            let l = i as f32 / (GAMUT.0 - 1) as f32;
            for (sin, cos) in &sides {
                let (mut lo, mut hi) = (0.0f32, 0.4f32);
                for _ in 0..18 {
                    let c = (lo + hi) / 2.0;
                    if from_oklab([l, c * cos, c * sin])
                        .iter()
                        .all(|v| (-1e-5..=1.0 + 1e-5).contains(v))
                    {
                        lo = c;
                    } else {
                        hi = c;
                    }
                }
                top.push(lo.max(1e-4));
            }
        }
        Self(top)
    }

    fn at(&self, l: f32, h: f32) -> f32 {
        let y = l.clamp(0.0, 1.0) * (GAMUT.0 - 1) as f32;
        let x = (h / TAU).rem_euclid(1.0) * GAMUT.1 as f32;
        let (i, j) = ((y as usize).min(GAMUT.0 - 2), (x as usize).min(GAMUT.1 - 1));
        let (v, u) = (y - i as f32, x - j as f32);
        let g = |i: usize, j: usize| self.0[i * GAMUT.1 + j % GAMUT.1];
        (g(i, j) * (1.0 - u) + g(i, j + 1) * u) * (1.0 - v)
            + (g(i + 1, j) * (1.0 - u) + g(i + 1, j + 1) * u) * v
    }
}

struct Grader<'a> {
    g: &'a Grade,
    lightness: Curve,
    by_lightness: Curve,
    by_chroma: Curve,
    gamut: Gamut,
}

impl<'a> Grader<'a> {
    fn new(g: &'a Grade) -> Self {
        Self {
            g,
            lightness: Curve::new(&L_KNOTS, &g.lightness),
            by_lightness: Curve::new(&GAIN_L_KNOTS, &g.gain_by_lightness),
            by_chroma: Curve::new(&GAIN_C_KNOTS, &g.gain_by_chroma),
            gamut: Gamut::new(),
        }
    }

    fn apply(&self, rgb: Rgb) -> Rgb {
        let [l, a, b] = to_oklab(rgb.map(|v| v.clamp(0.0, 1.0)));
        let c = a.hypot(b);
        let h = b.atan2(a);
        let coloured = c * c / (c * c + HUE_FROM * HUE_FROM);
        let l2 = (l + self.lightness.at(l)).clamp(0.0, 1.0);
        let mut gain = self.by_lightness.at(l)
            + self.by_chroma.at(c)
            + ring(&self.g.gain_by_hue, h) * coloured;
        let cap = self.g.blue_cap.ln();
        if gain > cap {
            gain = cap + free_of_cap(l, h) * (gain - cap);
        }
        let cap = self.g.skin_cap.ln();
        let free = free_of_skin(c, h);
        if gain > cap {
            gain = cap + free * (gain - cap);
        }
        let h2 = h + ring(&self.g.turn_by_hue, h) * coloured * free;
        let c2 = c * gain.exp();
        let tint = (4.0 * l2 * (1.0 - l2)).clamp(0.0, 1.0);
        let a2 = c2 * h2.cos() + self.g.tint[0] * tint;
        let b2 = c2 * h2.sin() + self.g.tint[1] * tint;
        // What sRGB cannot show loses chroma, not hue or lightness.
        let t = a2.hypot(b2) / self.gamut.at(l2, b2.atan2(a2));
        let knee = (c / self.gamut.at(l, h)).clamp(KNEE, 0.999);
        let k = if t > knee {
            (knee + (1.0 - knee) * (1.0 - ((knee - t) / (1.0 - knee)).exp())) / t.max(1e-6)
        } else {
            1.0
        };
        from_oklab([l2, a2 * k, b2 * k]).map(|v| v.clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour::table::{SIZE, tests::tony};
    use bevy::color::Color;

    /// The game makes the table the fitter makes (`colour_fit.py vivid`).
    #[test]
    fn the_table_is_the_fitters() {
        let t = table(&tony()).unwrap();
        let file: File = serde_json::from_str(VIVID).unwrap();
        assert!(file.check.len() >= 40);
        for c in file.check {
            let got = t.at(c.at[0], c.at[1], c.at[2]);
            for (g, w) in got.iter().zip(c.rgb) {
                // In steps of the eye (the display's curve), not of light.
                let step = |v: f32| v.max(0.0).powf(1.0 / 2.2);
                assert!(
                    (step(*g) - step(w)).abs() < 0.004,
                    "{:?}: {got:?} instead of {:?}",
                    c.at,
                    c.rgb
                );
            }
        }
    }

    /// Black stays black, greys rise without a step and stay grey, white
    /// clothes and snow stay white.
    #[test]
    fn greys_stay_greys() {
        let t = table(&tony()).unwrap();
        assert!(t.at(0, 0, 0).iter().all(|v| *v < 1e-3));
        for i in 1..SIZE {
            let (a, b) = (to_oklab(t.at(i - 1, i - 1, i - 1)), to_oklab(t.at(i, i, i)));
            assert!(
                b[0] >= a[0] - 1e-4,
                "grey {i} is darker than the one before"
            );
            assert!(b[1].hypot(b[2]) < 0.02, "grey {i} has a colour: {b:?}");
        }
        assert!(to_oklab(t.at(63, 63, 63))[0] > 0.95);
    }

    /// Distant forest in haze (a dull blue-green in the middle lightnesses)
    /// gets at most `blue_cap` of its chroma; it once turned blue.
    #[test]
    fn hazy_forest_stays_forest() {
        let file: File = serde_json::from_str(VIVID).unwrap();
        let g = Grader::new(&file.look.grade);
        for l in [0.45, 0.5, 0.55, 0.6] {
            for c in [0.03f32, 0.048, 0.07] {
                for deg in [200.0f32, 220.0, 240.0] {
                    let (sin, cos) = deg.to_radians().sin_cos();
                    let v = to_oklab(g.apply(from_oklab([l, c * cos, c * sin])));
                    let gain = v[1].hypot(v[2]) / c;
                    assert!(
                        gain < file.look.grade.blue_cap * 1.15,
                        "{l} {c} {deg}: × {gain}"
                    );
                }
            }
        }
    }
    /// Skin of every tone, in the sun, the shade and under cloud, keeps its
    /// hue and gets a little colour; it once turned ochre (chroma × 2.2).
    /// The first five are the game's own pixels (sRGB) without the look.
    #[test]
    fn skin_stays_skin() {
        let file: File = serde_json::from_str(VIVID).unwrap();
        let g = Grader::new(&file.look.grade);
        for srgb in [
            [104, 81, 63],   // dark skin under cloud
            [71, 50, 37],    // in low sun, its shaded side
            [129, 97, 77],   // at dusk in the snow
            [152, 119, 82],  // a face in low sun
            [196, 147, 112], // an arm at noon
            [226, 184, 160], // light skin
            [92, 58, 42],    // dark skin in the sun
            [48, 33, 26],    // and in the shade
        ] {
            let c = srgb.map(|v: i32| Color::srgb_u8(v as u8, 0, 0).to_linear().red);
            let (was, now) = (to_oklab(c), to_oklab(g.apply(c)));
            let polar = |v: Rgb| (v[1].hypot(v[2]), v[2].atan2(v[1]).to_degrees());
            let ((c0, h0), (c1, h1)) = (polar(was), polar(now));
            let gain = c1 / c0;
            assert!(gain > 0.8 && gain < 1.35, "{srgb:?}: chroma × {gain}");
            assert!((h1 - h0).abs() < 6.0, "{srgb:?}: hue {h0} → {h1}");
        }
    }
}
