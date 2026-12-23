use super::*;

const CLEAR_M: f32 = 150_000.0;

fn table(el: f64) -> SkyTable {
    SkyTable::new(SkyKey::new(el, CLEAR_M))
}

fn at(t: &SkyTable, el: f32, from_sun: f32) -> [f32; 3] {
    t.clear(from_sun.to_radians(), el.to_radians())
}

/// A unit vector from elevation and bearing (°).
fn dir(el: f32, az: f32) -> [f32; 3] {
    let (el, az) = (el.to_radians(), az.to_radians());
    [el.cos() * az.sin(), el.sin(), -el.cos() * az.cos()]
}

/// The same air followed with many more steps, light scattered often summed
/// over 64 directions, ten times as many heights (a numpy copy of the model;
/// sun, elevation, bearing from the sun, colour with the mean's luminance 1).
#[test]
fn the_coarse_steps_come_close_to_fine_ones() {
    #[rustfmt::skip]
    let fine: [(f64, f32, f32, [f32; 3]); 20] = [
        (50.0, 1.0, 90.0, [3.0832, 4.3557, 5.0548]),
        (50.0, 10.0, 20.0, [1.4297, 2.8212, 5.1138]),
        (50.0, 10.0, 180.0, [1.2406, 2.4733, 4.5640]),
        (50.0, 45.0, 60.0, [0.4138, 0.9122, 2.1100]),
        (50.0, 90.0, 0.0, [0.2953, 0.6591, 1.5687]),
        (15.0, 1.0, 90.0, [3.2285, 3.9335, 3.6550]),
        (15.0, 10.0, 20.0, [2.0370, 3.4964, 5.4061]),
        (15.0, 10.0, 180.0, [1.8930, 3.3109, 5.1764]),
        (15.0, 45.0, 60.0, [0.4004, 0.8078, 1.7513]),
        (15.0, 90.0, 0.0, [0.2483, 0.5129, 1.1716]),
        (3.0, 1.0, 90.0, [4.1467, 2.8506, 1.2996]),
        (3.0, 10.0, 20.0, [3.0405, 3.5259, 3.7502]),
        (3.0, 10.0, 180.0, [2.9275, 3.2431, 3.3014]),
        (3.0, 45.0, 60.0, [0.5350, 0.7482, 1.2904]),
        (3.0, 90.0, 0.0, [0.3381, 0.4846, 0.8894]),
        (0.0, 1.0, 90.0, [4.7773, 1.6739, 0.7356]),
        (0.0, 10.0, 20.0, [4.3407, 3.4625, 3.2637]),
        (0.0, 45.0, 60.0, [0.7419, 0.7084, 1.1454]),
        (-4.0, 10.0, 20.0, [8.9654, 5.1471, 6.5604]),
        (-4.0, 90.0, 0.0, [0.6205, 0.4192, 1.0209]),
    ];
    let mut worst = 0.0f32;
    for (sun, el, az, want) in fine {
        let got = at(&table(sun), el, az);
        for c in 0..3 {
            let off = (got[c] / want[c] - 1.0).abs();
            worst = worst.max(off);
            assert!(
                off < 0.15,
                "sun {sun}°, {el}° up, {az}° round: {got:?}, not {want:?}"
            );
        }
    }
    println!("worst {worst}");
}

#[test]
fn by_day_the_zenith_is_bluer_and_darker_than_the_horizon() {
    let t = table(50.0);
    let blue = |c: [f32; 3]| c[2] / c[0];
    let (up, low) = (at(&t, 90.0, 0.0), at(&t, 1.0, 90.0));
    assert!(blue(up) > 2.5 * blue(low), "{up:?} {low:?}");
    assert!(luminance(low) > 3.0 * luminance(up));
}

#[test]
fn at_sunset_the_horizon_is_red_towards_the_sun_and_the_zenith_blue() {
    let t = table(0.0);
    let west = at(&t, 1.0, 0.0);
    assert!(
        west[0] > 2.0 * west[1] && west[1] > 2.0 * west[2],
        "{west:?}"
    );
    let up = at(&t, 90.0, 0.0);
    assert!(up[2] > up[0], "{up:?}");
    assert!(luminance(west) > 1.5 * luminance(at(&t, 1.0, 90.0)));
}

#[test]
fn after_sunset_the_earths_shadow_rises_opposite_the_sun() {
    let t = table(-3.0);
    let east = |el| luminance(at(&t, el, 180.0));
    assert!(east(2.0) < 0.5 * east(15.0), "{} {}", east(2.0), east(15.0));
    // The bright band towards the sun stays.
    assert!(luminance(at(&t, 2.0, 0.0)) > 5.0 * east(2.0));
}

/// Displayed at the night's exposure (the eye opens by 8 stops at most).
#[test]
fn below_18_degrees_the_sky_is_black() {
    let night = crate::light::light(-18.5, 0.1);
    let exposure = 2f32.powf(-night.ev100) / 1.2;
    let k = night.sun_lux_space * level(-18.5) * exposure;
    let t = table(-18.5);
    for c in &t.texels {
        assert!(
            c.iter().all(|v| v.is_finite() && v * k < 1.0 / 4096.0),
            "{c:?}"
        );
    }
    assert_eq!(SkyKey::new(-40.0, CLEAR_M), SkyKey::new(-18.0, CLEAR_M));
}

#[test]
fn the_sky_is_the_same_on_both_sides_of_the_sun() {
    let t = table(20.0);
    let sun = dir(20.0, 230.0);
    for (el, off) in [(5.0, 30.0), (40.0, 100.0), (2.0, 170.0)] {
        let l = t.radiance(dir(el, 230.0 - off), sun, 0.0);
        let r = t.radiance(dir(el, 230.0 + off), sun, 0.0);
        for c in 0..3 {
            assert!((l[c] - r[c]).abs() < 1e-3 * l[c], "{l:?} {r:?}");
        }
        assert!((t.clear(-0.5, 0.3)[0] - t.clear(0.5, 0.3)[0]).abs() < 1e-6);
    }
}

/// Light on level ground from any table, clear or clouded: that of an even
/// sky of luminance 1; and the colours without a table are the tables'.
#[test]
fn level_ground_gets_the_light_of_an_even_sky() {
    let n = 4000;
    for el in [60.0, 15.0, 0.0, -5.0] {
        let t = table(el);
        let sun = dir(el as f32, 0.0);
        for clouds in [0.0, 1.0] {
            let mut sum = [0.0f32; 3];
            for i in 0..n {
                let up = ((i as f32 + 0.5) / n as f32).sqrt();
                let az = 137.507_77 * i as f32;
                let c = t.radiance(dir(up.asin().to_degrees(), az), sun, clouds);
                for k in 0..3 {
                    sum[k] += c[k] / n as f32;
                }
            }
            assert!((luminance(sum) - 1.0).abs() < 0.05, "sun {el}°: {sum:?}");
        }
    }
    for el in [-10.0, -6.0, -3.0, 0.0, 4.0, 15.0, 50.0] {
        let (a, b) = (table(el).mean, mean_colour(el, 0.0));
        for c in 0..3 {
            assert!((a[c] / b[c] - 1.0).abs() < 0.08, "sun {el}°: {a:?} {b:?}");
        }
    }
    assert_eq!(mean_colour(30.0, 1.0), [1.0; 3]);
}

/// The scattering model's own brightness by day is the light model's: the
/// constant of [`level`].
#[test]
fn the_brightness_by_day_is_the_models_own() {
    let key = SkyKey::new(60.0, CLEAR_M);
    let mut b = SkyBuild::new(key, None);
    while !b.work(1) {}
    let up = b.texels[COLUMNS * (ROWS - 1)];
    let t = b.finish();
    let own = up[1] / t.texels[COLUMNS * (ROWS - 1)][1];
    let want = level(60.0);
    assert!((own / want - 1.0).abs() < 0.05, "{own} {want}");
}

/// Made row by row or at once, with the scattered light of an earlier table
/// or its own: the same table.
#[test]
fn pieces_make_the_same_table() {
    let first = table(10.0);
    let key = SkyKey::new(10.25, CLEAR_M);
    let mut b = SkyBuild::new(key, Some(&first));
    let mut n = 0;
    while !b.work(3) {
        n += 1;
    }
    assert!(n < 12, "the scattered light is taken over: {n}");
    assert_eq!(b.finish(), SkyTable::new(key));
    // Another air makes its own.
    let hazy = SkyKey::new(10.25, 20_000.0);
    assert_eq!(
        SkyBuild::new(hazy, Some(&first)).finish(),
        SkyTable::new(hazy)
    );
}

/// From one step of the sun to the next no direction changes much: what a
/// cross-fade has to hide (the brightness follows [`level`] smoothly).
#[test]
fn a_step_of_the_sun_changes_little() {
    for el in [40.0, 10.0, 2.0, 0.0, -1.0] {
        let (a, b) = (table(el), table(el - SUN_STEP_DEG));
        let worst = a
            .texels
            .iter()
            .zip(&b.texels)
            .map(|(a, b)| (luminance(*a) - luminance(*b)).abs() / luminance(*a).max(0.2))
            .fold(0.0, f32::max);
        assert!(worst < 0.35, "sun {el}°: {worst}");
    }
}

#[test]
fn haze_brightens_the_sky_around_the_sun() {
    let (clear, hazy) = (table(30.0), SkyTable::new(SkyKey::new(30.0, 20_000.0)));
    let glow = |t: &SkyTable| luminance(at(t, 30.0, 8.0)) / luminance(at(t, 30.0, 120.0));
    assert!(
        glow(&hazy) > 1.8 * glow(&clear),
        "{} {}",
        glow(&hazy),
        glow(&clear)
    );
    assert_eq!(aerosol(f32::INFINITY), 1.0);
    assert_eq!(aerosol(100.0), 10.0);
    let same = SkyKey::new(30.0, 145_000.0);
    assert_eq!(same, SkyKey::new(30.05, 150_000.0));
}

/// How long the pieces take (`--ignored --nocapture`, release).
#[test]
#[ignore = "a measurement"]
fn how_long_a_table_takes() {
    let first = table(30.0);
    let n = 40;
    let t0 = std::time::Instant::now();
    for i in 0..n {
        std::hint::black_box(SkyTable::new(SkyKey::new(f64::from(i), CLEAR_M)));
    }
    let whole = t0.elapsed() / n as u32;
    let mut longest = std::time::Duration::ZERO;
    let t0 = std::time::Instant::now();
    for i in 0..n {
        let mut b = SkyBuild::new(SkyKey::new(f64::from(i), CLEAR_M), Some(&first));
        loop {
            let t = std::time::Instant::now();
            let done = b.work(1);
            longest = longest.max(t.elapsed());
            if done {
                break;
            }
        }
        std::hint::black_box(b.finish());
    }
    println!(
        "a table: {whole:?}, with the same air {:?}, the longest piece {longest:?}",
        t0.elapsed() / n as u32
    );
}
