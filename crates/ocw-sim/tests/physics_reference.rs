//! The physics reference table (spec 5.1 *Physics reference and model
//! version*): steady speeds of today's model over power × grade × weight ×
//! altitude, golden in `data/physics-reference.csv`, with the model of
//! Martin et al. 1998 beside it for comparison. A change of the physics
//! model raises `physics::MODEL_VERSION` and rewrites the table:
//! `OCW_PRINT_GOLDEN=1 cargo test -p ocw-sim --test physics_reference --
//! --nocapture`.

use ocw_core::{GRAVITY, ProfileId, RiderProfile};
use ocw_sim::physics::{Environment, MODEL_VERSION, steady_speed};
use ocw_weather::{Ground, WeatherPhysics, WeatherState};

const POWERS_W: [f64; 3] = [150.0, 250.0, 400.0];
const GRADES_PCT: [f64; 4] = [-10.0, 0.0, 6.0, 10.0];
const RIDERS_KG: [f64; 3] = [55.0, 75.0, 100.0];
const ALTITUDES_M: [f64; 3] = [0.0, 1000.0, 2350.0];

const GOLDEN: &str = include_str!("data/physics-reference.csv");
/// Allowed difference from the golden speeds (0.1 %).
const TOLERANCE: f64 = 0.001;

/// Air density at `altitude_m` with "weather affects physics" on in the
/// standard weather (15 °C and 1013.25 hPa at sea level, dry, still). With
/// it off the sim rides sea-level density at every altitude.
fn density_at(altitude_m: f64) -> f64 {
    let weather = WeatherState {
        temperature_c: 15.0,
        pressure_hpa: 1013.25,
        humidity: 0.0,
        ..WeatherState::default()
    };
    WeatherPhysics::new(&weather, 0.0, &Ground::default(), 0.0).density_at(altitude_m)
}

/// Martin et al. 1998 (*Validation of a mathematical model for road cycling
/// power*), steady state: the profile's CdA plus the wheels' rotation drag
/// Fw = 0.0044 m², its Crr, its drivetrain efficiency, and the wheel
/// bearings' friction (91 + 8.7·v)·10⁻³ N.
fn martin_power_w(p: &RiderProfile, grade: f64, rho: f64, v: f64) -> f64 {
    const WHEEL_ROTATION_AREA_M2: f64 = 0.0044;
    let m = p.total_mass_kg();
    let angle = grade.atan();
    let aero = 0.5 * rho * (p.cda_m2 + WHEEL_ROTATION_AREA_M2) * v * v;
    let rolling = p.crr * m * GRAVITY * angle.cos();
    let gravity = m * GRAVITY * angle.sin();
    let bearings = (91.0 + 8.7 * v) * 1e-3;
    (aero + rolling + gravity + bearings) * v / p.drivetrain_efficiency
}

fn martin_speed(p: &RiderProfile, grade: f64, rho: f64, power_w: f64) -> f64 {
    let (mut lo, mut hi) = (0.0, 40.0);
    for _ in 0..80 {
        let v = 0.5 * (lo + hi);
        if martin_power_w(p, grade, rho, v) > power_w {
            hi = v;
        } else {
            lo = v;
        }
    }
    lo
}

/// The table as the code computes it today, in km/h.
fn table() -> String {
    let road = RiderProfile::curated(ProfileId::Road, 75.0);
    let mut out = format!(
        "# physics model {MODEL_VERSION}; road bike {} kg, CdA {} m2, Crr {}, drivetrain {}; \
         Martin 1998: the same, plus Fw 0.0044 m2 and bearings (91+8.7v)e-3 N\n\
         power_w,grade_pct,rider_kg,altitude_m,ocw_kmh,ocw_weather_kmh,martin_kmh,martin_diff_pct\n",
        road.bike_mass_kg, road.cda_m2, road.crr, road.drivetrain_efficiency
    );
    for power in POWERS_W {
        for grade_pct in GRADES_PCT {
            for kg in RIDERS_KG {
                for altitude in ALTITUDES_M {
                    let p = RiderProfile::curated(ProfileId::Road, kg);
                    let grade = grade_pct / 100.0;
                    let rho = density_at(altitude);
                    let off = Environment::with_grade(grade);
                    let on = off.in_weather(0.0, rho, 1.0);
                    let off_kmh = 3.6 * steady_speed(&p, &off, power);
                    let on_kmh = 3.6 * steady_speed(&p, &on, power);
                    let martin = 3.6 * martin_speed(&p, grade, rho, power);
                    out.push_str(&format!(
                        "{power},{grade_pct},{kg},{altitude},{off_kmh:.4},{on_kmh:.4},{martin:.4},{:.2}\n",
                        100.0 * (martin / on_kmh - 1.0)
                    ));
                }
            }
        }
    }
    out
}

/// Every row's speeds within 0.1 % of the golden table, for the same model
/// version.
#[test]
fn the_golden_table_matches_the_model() {
    let now = table();
    if std::env::var_os("OCW_PRINT_GOLDEN").is_some() {
        println!("-----BEGIN GOLDEN-----\n{now}-----END GOLDEN-----");
        return;
    }
    let (mut golden, mut now) = (GOLDEN.lines(), now.lines());
    assert_eq!(golden.next(), now.next(), "model version or parameters");
    assert_eq!(golden.next(), now.next(), "columns");
    let (golden, now): (Vec<_>, Vec<_>) = (golden.collect(), now.collect());
    assert_eq!(golden.len(), 108);
    assert_eq!(golden.len(), now.len());
    for (g, n) in golden.iter().zip(&now) {
        let parse = |row: &str| -> Vec<f64> {
            row.split(',').map(|x| x.parse().expect("number")).collect()
        };
        let (g_row, n_row) = (parse(g), parse(n));
        assert_eq!(g_row[..4], n_row[..4], "rows in order");
        for i in 4..7 {
            assert!(
                (n_row[i] / g_row[i] - 1.0).abs() <= TOLERANCE,
                "column {i}: golden {g}, now {n}"
            );
        }
    }
}
