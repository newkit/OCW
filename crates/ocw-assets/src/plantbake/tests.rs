use super::canvas::{Rng, Sprite, Stamp};
use super::*;

/// A sheet of thin, slanted blades with soft edges: what plain means lose
/// first.
fn blades() -> Img {
    let mut img = Img::new(256, 256);
    let mut rng = Rng::new(3);
    for cell in 0..4usize {
        let (x0, y0) = (cell % 2 * 128, cell / 2 * 128);
        for _ in 0..(6 + 5 * cell) {
            let (foot, lean) = (rng.range(20.0, 108.0), rng.range(-0.12, 0.12));
            let half = rng.range(0.7, 1.3);
            for y in 10 + rng.pick(50)..120 {
                let mid = foot + lean * (120 - y) as f64;
                for x in 4..124 {
                    let a = (half + 0.5 - (x as f64 + 0.5 - mid).abs()).clamp(0.0, 1.0) as f32;
                    let t = &mut img.px[(y0 + y) * 256 + x0 + x];
                    if a > t[A] {
                        *t = [0.1 * a, 0.4 * a, 0.05 * a, a, 0.0, 0.0, a, 0.5 * a];
                    }
                }
            }
        }
    }
    img
}

fn covered(p: &Plane) -> f32 {
    let n = p.data.len() / 4;
    p.data.chunks(4).filter(|t| t[3] >= 0.5).count() as f32 / n as f32
}

#[test]
fn smaller_sizes_keep_a_sheets_coverage() {
    let img = blades();
    let l = levels(Kind::Sheet, &img, 256);
    let full = covered(&l.colour[0]);
    assert!((full - l.coverage.unwrap()).abs() < 1e-3);
    // Down to 16 px: a texel there is 0.4 % of the sheet.
    for (i, p) in l.colour.iter().enumerate().take(5) {
        let got = covered(p);
        assert!((got - full).abs() < 0.02, "level {i}: {got} against {full}");
    }
    // Plain means lose them: the reason for all this.
    let mut plain = img.clone();
    for _ in 0..3 {
        plain = half(&plain);
    }
    let thin = plain.px.iter().filter(|t| t[A] >= 0.5).count() as f32 / plain.px.len() as f32;
    assert!(thin < 0.6 * full, "{thin} {full}");
}

/// And after the block formats too, in every family.
#[test]
fn encoded_sheets_keep_their_coverage() {
    let img = blades();
    let l = levels(Kind::Sheet, &img, 96);
    for family in Family::ALL {
        let t = convert::encode_levels(&l.colour, family.albedo(), vec![], convert::stored_albedo)
            .unwrap();
        for i in 0..3 {
            let got = convert::decode_level(&t, i);
            let n = got.len() / 4;
            let got = got.chunks(4).filter(|p| p[3] >= 128).count() as f32 / n as f32;
            let want = covered(&l.colour[i]);
            assert!((got - want).abs() < 0.03, "{family:?} {i}: {got} {want}");
        }
    }
}

#[test]
fn empty_texels_have_the_colour_of_the_leaves_beside_them() {
    let l = levels(Kind::Sheet, &blades(), 256);
    for p in &l.colour {
        for t in p.data.chunks(4) {
            assert!(
                (t[1] - 0.4).abs() < 0.02 && (t[0] - 0.1).abs() < 0.02,
                "{t:?}"
            );
        }
    }
    assert!((l.mean[1] - 0.4).abs() < 1e-3);
}

#[test]
fn drawn_pictures_tile_and_come_out_the_same_every_time() {
    for (paint, across) in [
        (bark::birch as fn(usize, f64, u64) -> Img, true),
        (bark::date_palm, true),
        // (A frond is never wider than its picture.)
        (sprays::palm_frond, false),
    ] {
        let img = paint(256, 1.2, 7);
        assert_eq!(img, paint(256, 1.2, 7), "the same input, the same picture");
        assert_ne!(img, paint(256, 1.2, 8), "the seed counts");
        // The step over the edge is no larger than the steps inside.
        let step = |a: usize, b: usize| -> f32 {
            (0..256)
                .map(|k| {
                    f32::from(u8::from(across)) * (img.at(a, k)[1] - img.at(b, k)[1]).abs()
                        + (img.at(k, a)[1] - img.at(k, b)[1]).abs()
                })
                .sum()
        };
        let inside = (10..240)
            .step_by(10)
            .map(|k| step(k, k + 1))
            .fold(0.0, f32::max);
        assert!(step(255, 0) <= 1.3 * inside, "{} {inside}", step(255, 0));
    }
}

/// A photographed bark comes out even: no slow change across the tile, its
/// colour differences reduced, its mean kept.
#[test]
fn a_photographed_bark_is_evened_out() {
    let n = 128u32;
    let mut albedo = Plane::new(n, n, 3);
    for (i, t) in albedo.data.chunks_mut(3).enumerate() {
        let (x, y) = (i as u32 % n, i as u32 / n);
        let slow = 0.5 + 0.2 * (f64::from(x) / f64::from(n) * std::f64::consts::TAU).sin() as f32;
        let ridge = if (x / 3 + y / 11) % 2 == 0 {
            0.08
        } else {
            -0.08
        };
        t.copy_from_slice(&[slow + ridge, 0.45 + ridge, 0.35 + ridge]);
    }
    let mut normal = Plane::new(n, n, 3);
    normal
        .data
        .chunks_mut(3)
        .for_each(|t| t.copy_from_slice(&[0.5, 0.5, 1.0]));
    let mut roughness = Plane::new(n, n, 1);
    roughness.data.fill(0.8);
    let maps = convert::SourceMaps {
        albedo,
        normal,
        roughness,
        ao: None,
    };
    let make = |flatten, saturation| {
        let how = bark::Photo {
            saturation,
            flatten,
            contrast: 1.0,
            heal: &[],
            cap: None,
        };
        bark::photo(&maps, &how).unwrap()
    };
    let (plain, even) = (make(0.0, 1.0), make(1.0, 0.5));
    let spread = |img: &Img| {
        let s = img.shrunk(8, 8);
        let v = s.px.iter().map(|t| t[0]);
        v.clone().fold(0.0, f32::max) - v.fold(1.0, f32::min)
    };
    assert!(
        spread(&even) < 0.25 * spread(&plain),
        "{} {}",
        spread(&even),
        spread(&plain)
    );
    let (a, b) = (bark::mean(&plain), bark::mean(&even));
    assert!(
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.03),
        "{a:?} {b:?}"
    );
}

/// Pale resin comes down to the cap, the rest of the bark stays.
#[test]
fn a_bark_has_no_glaring_spot() {
    let n = 64u32;
    let mut albedo = Plane::new(n, n, 3);
    for (i, t) in albedo.data.chunks_mut(3).enumerate() {
        let spot = (i as u32 % n) < 4 && i as u32 / n < 8;
        t.fill(if spot { 0.95 } else { 0.4 });
    }
    let mut normal = Plane::new(n, n, 3);
    normal
        .data
        .chunks_mut(3)
        .for_each(|t| t.copy_from_slice(&[0.5, 0.5, 1.0]));
    let mut roughness = Plane::new(n, n, 1);
    roughness.data.fill(0.8);
    let maps = convert::SourceMaps {
        albedo,
        normal,
        roughness,
        ao: None,
    };
    let how = |cap| bark::Photo {
        saturation: 1.0,
        flatten: 0.0,
        contrast: 1.0,
        heal: &[],
        cap,
    };
    let ratio = |img: &Img| img.at(1, 1)[0] / img.at(40, 40)[0];
    assert!(ratio(&bark::photo(&maps, &how(None)).unwrap()) > 6.0);
    let img = bark::photo(&maps, &how(Some(1.6))).unwrap();
    assert!((1.2..=1.8).contains(&ratio(&img)), "{}", ratio(&img));
}

/// A sprite's normals turn with it, and it stays inside its cell.
#[test]
fn a_stamp_turns_its_normals() {
    let leaf = Img::filled(16, 32, [0.2, 0.2, 0.2, 1.0, 0.0, 0.6, 0.8, 0.5]);
    let sprite = Sprite::new(leaf, (8.0, 32.0));
    let mut img = Img::new(128, 128);
    let stamp = Stamp {
        x: 64.0,
        y: 64.0,
        turn: std::f64::consts::FRAC_PI_2,
        scale: 1.0,
        narrow: 1.0,
        lean: 0.0,
        tint: [1.0; 3],
        shadow: 0.0,
        drop: 0.0,
        tiles: false,
    };
    img.stamp(&sprite, &stamp);
    // Upright turned clockwise: it points right, and so does its normal.
    let t = img.at(80, 64);
    assert!(
        t[A] > 0.99 && (t[4] - 0.6).abs() < 1e-3 && t[5].abs() < 1e-3,
        "{t:?}"
    );
    assert_eq!(img.at(50, 64)[A], 0.0);
    assert_eq!(img.at(64, 90)[A], 0.0);
}

/// Shrinking keeps what there is, for sizes that are no fraction too.
#[test]
fn shrinking_keeps_the_mean() {
    let mut img = Img::new(100, 100);
    let mut rng = Rng::new(1);
    img.px.iter_mut().for_each(|t| t[A] = rng.f() as f32);
    let mean = |i: &Img| i.px.iter().map(|t| f64::from(t[A])).sum::<f64>() / i.px.len() as f64;
    for n in [50, 33, 7, 1] {
        assert!((mean(&img.shrunk(n, n)) - mean(&img)).abs() < 1e-4, "{n}");
    }
}

/// The stored picture is the same on every platform (the rounding to
/// sRGB once was not): a drawn bark's fingerprint, found on Linux and macOS.
#[test]
fn a_drawn_bark_is_the_same_everywhere() {
    let m = PlantManifest::parse(crate::plants::SHIPPED).unwrap();
    let p = m.get("date_palm_bark").unwrap();
    let img = bark::date_palm(512, f64::from(p.size_m), 5);
    assert_eq!(&fingerprint(p, &img, 256)[..16], "2e43b6b1b2516df6");
}

/// A pattern is one texture: its brightness keeps its mean in every size
/// and family (so a crown keeps its colour near and far), its slopes and
/// its roughness come back.
#[test]
fn a_pattern_is_one_texture_that_keeps_its_mean() {
    let m = PlantManifest::parse(crate::plants::SHIPPED).unwrap();
    let p = m.get("crown_palm").unwrap();
    let img = sprays::palm_frond(512, f64::from(p.size_m), 61);
    let linear = |b: u8| {
        let v = f32::from(b) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let want = crate::plants::PATTERN_LIGHT;
    for family in Family::ALL {
        let (t, normal) = textures(p, &img, 96, family).unwrap();
        assert!(normal.is_none());
        assert_eq!(t.meta(META_PATTERN), Some(PATTERN_LAYOUT));
        assert_eq!(t.format, family.albedo());
        for i in 0..5 {
            let got = convert::decode_level(&t, i);
            let n = (got.len() / 4) as f32;
            let mean = |c: usize| got.chunks(4).map(|q| linear(q[c])).sum::<f32>() / n;
            // (ETC2 has one colour ramp a block: less exact, on few phones.)
            let off = if family == Family::Etc2 { 0.07 } else { 0.03 };
            assert!(
                (mean(0) / want - 1.0).abs() < off,
                "{family:?} {i}: {}",
                mean(0)
            );
            // Slopes to both sides alike.
            assert!((mean(1) - 0.5).abs() < 0.03, "{family:?} {i}: {}", mean(1));
            let rough = got.chunks(4).map(|q| f32::from(q[3])).sum::<f32>() / n / 255.0;
            assert!((0.6..0.95).contains(&rough), "{rough}");
        }
    }
}

/// The frond is real size: a leaflet every few centimetres on each side of
/// the rib, dark between them, none across the rib.
#[test]
fn a_palm_frond_has_its_leaflets_beside_the_rib() {
    let (n, size) = (512usize, 1.15);
    let img = sprays::palm_frond(n, size, 61);
    for x in [0.30, 0.70] {
        let x = (x * n as f64) as usize;
        let mean = (0..n).map(|y| img.at(x, y)[0]).sum::<f32>() / n as f32;
        let ups = (0..n)
            .filter(|&y| img.at(x, y)[0] < 0.6 * mean && img.at(x, (y + 1) % n)[0] >= 0.6 * mean)
            .count();
        let every = size / ups as f64;
        assert!((0.02..0.09).contains(&every), "one every {every} m");
    }
    let mid = (0..n).map(|y| img.at(n / 2, y)[0]);
    assert!(mid.fold(1.0, f32::min) > 0.15, "the rib is whole");
}
