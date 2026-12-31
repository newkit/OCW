//! Magnetic declination from the World Magnetic Model (WMM2025, degree 12;
//! `assets/geomag/`): how far a compass's north lies east of true north.
//! Computed on the device – no place leaves it.

use std::sync::OnceLock;

const N: usize = 12;
/// The model's reference radius (km).
const REFERENCE_KM: f64 = 6371.2;
const BUNDLED: &str = include_str!("../../../../assets/geomag/WMM2025.COF");

struct Model {
    epoch: f64,
    /// `[n][m]` = g, h (nT) and their change per year.
    c: [[[f64; 4]; N + 1]; N + 1],
}

fn parse(text: &str) -> Option<Model> {
    let mut lines = text.lines();
    let epoch = lines.next()?.split_whitespace().next()?.parse().ok()?;
    let mut c = [[[0.0; 4]; N + 1]; N + 1];
    for line in lines {
        let f: Vec<&str> = line.split_whitespace().collect();
        let [n, m, rest @ ..] = f.as_slice() else {
            break;
        };
        // The file ends with lines of nines.
        let (Ok(n), Ok(m)) = (n.parse::<usize>(), m.parse::<usize>()) else {
            break;
        };
        if n > N || m > n || rest.len() < 4 {
            break;
        }
        for (to, from) in c[n][m].iter_mut().zip(rest) {
            *to = from.parse().ok()?;
        }
    }
    Some(Model { epoch, c })
}

/// The declination (degrees, east positive) at a place at sea level in the
/// decimal `year`. Outside the model's five years the nearest valid year
/// is used: it drifts by about 0.2° a year in Europe.
pub fn declination_deg(lat: f64, lon: f64, year: f64) -> f64 {
    static MODEL: OnceLock<Option<Model>> = OnceLock::new();
    match MODEL.get_or_init(|| parse(BUNDLED)) {
        Some(m) => m.declination_deg(lat, lon, 0.0, year),
        None => 0.0,
    }
}

impl Model {
    fn declination_deg(&self, lat: f64, lon: f64, alt_km: f64, year: f64) -> f64 {
        let dt = (year - self.epoch).clamp(0.0, 5.0);
        // Geodetic → geocentric (WGS84); the poles themselves have no
        // declination, so stay a hair away from them.
        let phi = lat.clamp(-89.999, 89.999).to_radians();
        let a = ocw_world::geo::WGS84_A / 1000.0;
        let f = ocw_world::geo::WGS84_F;
        let e2 = f * (2.0 - f);
        let rc = a / (1.0 - e2 * phi.sin().powi(2)).sqrt();
        let p = (rc + alt_km) * phi.cos();
        let z = (rc * (1.0 - e2) + alt_km) * phi.sin();
        let r = p.hypot(z);
        let geocentric = z.atan2(p);
        // cos and sin of the colatitude.
        let (ct, st) = (geocentric.sin(), geocentric.cos());

        // Schmidt semi-normalised Legendre functions and their derivatives
        // by the colatitude.
        let mut leg = [[0.0f64; N + 1]; N + 1];
        let mut der = [[0.0f64; N + 1]; N + 1];
        leg[0][0] = 1.0;
        for n in 1..=N {
            for m in 0..=n {
                if n == m {
                    let k = if m == 1 {
                        1.0
                    } else {
                        ((2 * m - 1) as f64 / (2 * m) as f64).sqrt()
                    };
                    leg[n][m] = k * st * leg[n - 1][m - 1];
                    der[n][m] = k * (st * der[n - 1][m - 1] + ct * leg[n - 1][m - 1]);
                } else {
                    let (nf, mf) = (n as f64, m as f64);
                    let k2 = if n >= 2 && m <= n - 2 {
                        ((nf - 1.0).powi(2) - mf * mf).sqrt()
                    } else {
                        0.0
                    };
                    let (l2, d2) = if n >= 2 {
                        (leg[n - 2][m], der[n - 2][m])
                    } else {
                        (0.0, 0.0)
                    };
                    let q = (nf * nf - mf * mf).sqrt();
                    let k1 = 2.0 * nf - 1.0;
                    leg[n][m] = (k1 * ct * leg[n - 1][m] - k2 * l2) / q;
                    der[n][m] = (k1 * (ct * der[n - 1][m] - st * leg[n - 1][m]) - k2 * d2) / q;
                }
            }
        }
        let lam = lon.to_radians();
        let (mut north, mut east, mut down) = (0.0, 0.0, 0.0);
        for n in 1..=N {
            let ratio = (REFERENCE_KM / r).powi(n as i32 + 2);
            for m in 0..=n {
                let [g, h, gd, hd] = self.c[n][m];
                let (g, h) = (g + dt * gd, h + dt * hd);
                let (s, c) = (m as f64 * lam).sin_cos();
                north += ratio * (g * c + h * s) * der[n][m];
                east += ratio * m as f64 * (g * s - h * c) * leg[n][m] / st;
                down -= ratio * (n + 1) as f64 * (g * c + h * s) * leg[n][m];
            }
        }
        // Back to the ellipsoid's own north.
        let psi = geocentric - phi;
        let x = north * psi.cos() - down * psi.sin();
        east.atan2(x).to_degrees()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NOAA's own test values (WMM2025_TestValues.txt of the same archive):
    /// year, height (km), latitude, longitude, declination.
    const NOAA: [[f64; 5]; 13] = [
        [2025.0, 28.0, 89.0, -121.0, -99.77],
        [2025.0, 48.0, 80.0, -96.0, -29.91],
        [2025.0, 66.0, 14.0, 143.0, -0.19],
        [2025.5, 22.0, -37.0, 140.0, 9.28],
        [2026.0, 47.0, -72.0, -22.0, -6.32],
        [2026.5, 44.0, -46.0, -42.0, -11.36],
        [2027.0, 37.0, -66.0, -5.0, -17.22],
        [2027.0, 61.0, 59.0, -77.0, -16.48],
        [2027.5, 96.0, -46.0, -85.0, 17.93],
        [2028.0, 30.0, -36.0, -64.0, -4.65],
        [2028.5, 39.0, -65.0, -88.0, 29.45],
        [2029.0, 41.0, 42.0, -19.0, -4.13],
        [2029.5, 18.0, 9.0, -172.0, 9.24],
    ];

    #[test]
    fn matches_noaas_test_values() {
        let m = parse(BUNDLED).unwrap();
        for [year, alt, lat, lon, want] in NOAA {
            let got = m.declination_deg(lat, lon, alt, year);
            assert!((got - want).abs() < 0.006, "{lat} {lon}: {got} for {want}");
        }
    }

    #[test]
    fn a_year_outside_the_model_uses_its_nearest_one() {
        let at = |y| declination_deg(47.14, 9.52, y);
        assert_eq!(at(1990.0), at(2025.0));
        assert_eq!(at(2040.0), at(2030.0));
        assert!((2.0..5.0).contains(&at(2027.0)), "{}", at(2027.0));
    }

    #[test]
    fn the_poles_give_a_number() {
        assert!(declination_deg(90.0, 0.0, 2027.0).is_finite());
        assert!(declination_deg(-90.0, 0.0, 2027.0).is_finite());
    }

    #[test]
    fn every_file_has_a_licence_entry() {
        let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/geomag");
        let manifest = std::fs::read_to_string(d.join("manifest.toml")).unwrap();
        for f in std::fs::read_dir(d).unwrap() {
            let name = f.unwrap().file_name().into_string().unwrap();
            assert!(
                name == "manifest.toml" || manifest.contains(&format!("path = \"{name}\"")),
                "{name}"
            );
        }
    }
}
