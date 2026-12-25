//! The test places of the light: small maps cut from streamed tiles
//! (`tests/fixtures/light/PLACE.map`, © OpenStreetMap contributors, ODbL)
//! and the reference table (`reference.csv`) the light grid is tested
//! against. `world-builder light-places` writes both.

use glam::Vec3;

use super::trace::{KeyLight, Lighting, Sky};
use super::weather::SurfaceWeather;
use ocw_sky::season::Ramp;

/// One line of the reference table: the indirect light on a surface.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The place's name.
    pub place: String,
    /// What the surface is: `east` … `north` at rider height, `road`,
    /// `wall`, `ceiling`.
    pub surface: String,
    /// In the map's metres.
    pub at: Vec3,
    pub normal: Vec3,
    /// The light on it (linear RGB), its luminance's standard error.
    pub rgb: [f32; 3],
    pub noise: f32,
    /// The part that comes straight from the sky (luminance).
    pub sky_only: f32,
    /// Today's flat ambient light there (luminance).
    pub flat: f32,
}

/// How a place is lit, with its rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub name: String,
    /// The map's file name without `.map` (places at the same spot share
    /// one).
    pub map: String,
    pub light: Lighting,
    pub rows: Vec<Row>,
}

const HEAD: &str = "place,surface,x,y,z,nx,ny,nz,r,g,b,noise,sky_only,flat";
const LIGHT: &str = "# light";

/// The table as text.
pub fn write(places: &[Place]) -> String {
    use std::fmt::Write;
    let mut s = String::from(
        "# Indirect light (sky and every bounce, not the sun itself) in the light map's test\n\
         # places, by path tracing (spec 4.6, global illumination). Unit: what a white matt\n\
         # surface shines. Maps: (c) OpenStreetMap contributors, ODbL.\n",
    );
    for p in places {
        let k = p.light.key.unwrap_or(KeyLight {
            dir: Vec3::Y,
            white: [0.0; 3],
            moon: false,
        });
        let m = p.light.sky.mean();
        let w = p.light.weather;
        let kind = match p.light.sky {
            Sky::Even(_) => "even",
            Sky::Clear { .. } => "clear",
        };
        let _ = writeln!(
            s,
            "{LIGHT},{},{},{},{},{},{},{},{kind},{},{},{},{},{},{},{},{}",
            p.name,
            k.dir.x,
            k.dir.y,
            k.dir.z,
            k.white[0],
            k.white[1],
            k.white[2],
            m[0],
            m[1],
            m[2],
            w.wet,
            w.snow,
            w.ramp.a,
            w.ramp.b,
            p.map,
        );
    }
    s.push_str(HEAD);
    s.push('\n');
    for r in places.iter().flat_map(|p| &p.rows) {
        let _ = writeln!(
            s,
            "{},{},{:.2},{:.2},{:.2},{},{},{},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4}",
            r.place,
            r.surface,
            r.at.x,
            r.at.y,
            r.at.z,
            r.normal.x,
            r.normal.y,
            r.normal.z,
            r.rgb[0],
            r.rgb[1],
            r.rgb[2],
            r.noise,
            r.sky_only,
            r.flat,
        );
    }
    s
}

/// Reads [`write`]'s text.
pub fn read(text: &str) -> Result<Vec<Place>, String> {
    let mut out: Vec<Place> = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split(',').collect();
        let num = |i: usize| -> Result<f32, String> {
            f.get(i)
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| format!("light table: number {i} of {line:?}"))
        };
        if f[0] == LIGHT {
            let dir = Vec3::new(num(2)?, num(3)?, num(4)?);
            let white = [num(5)?, num(6)?, num(7)?];
            let mean = [num(9)?, num(10)?, num(11)?];
            out.push(Place {
                name: f[1].to_owned(),
                map: f.get(16).copied().unwrap_or(f[1]).to_owned(),
                light: Lighting {
                    key: (white != [0.0; 3]).then_some(KeyLight {
                        dir,
                        white,
                        moon: false,
                    }),
                    sky: match f[8] {
                        "clear" => Sky::clear(mean, dir),
                        _ => Sky::Even(mean),
                    },
                    weather: SurfaceWeather {
                        wet: num(12)?,
                        snow: num(13)?,
                        ramp: Ramp {
                            a: num(14)?,
                            b: num(15)?,
                        },
                    },
                    base: [0.0; 3],
                },
                rows: Vec::new(),
            });
        } else if !line.starts_with('#') && line != HEAD {
            let p = out
                .iter_mut()
                .find(|p| p.name == f[0])
                .ok_or_else(|| format!("light table: no light for {line:?}"))?;
            p.rows.push(Row {
                place: f[0].to_owned(),
                surface: f.get(1).copied().unwrap_or_default().to_owned(),
                at: Vec3::new(num(2)?, num(3)?, num(4)?),
                normal: Vec3::new(num(5)?, num(6)?, num(7)?),
                rgb: [num(8)?, num(9)?, num(10)?],
                noise: num(11)?,
                sky_only: num(12)?,
                flat: num(13)?,
            });
        }
    }
    Ok(out)
}
