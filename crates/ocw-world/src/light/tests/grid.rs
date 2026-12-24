//! The light grid: against light known by hand, without leaks, without
//! pumping, and the same however the work is cut.

use super::*;
use crate::light::grid::{BATCH, FASTEST, GridSpec, LightGrid};
use crate::light::texels::unpack;

const SMALL: GridSpec = GridSpec {
    cells: &[2.0, 8.0],
    probes: [20, 10, 20],
    below: 3,
    first: 32,
    full: 96,
    ..GridSpec::BROWSER
};

fn day() -> Lighting {
    Lighting {
        key: Some(KeyLight::new(120.0, 40.0, 12_000.0, [1.0, 0.95, 0.85])),
        ..even(600.0)
    }
}

/// Everything measured and shown for a rider at `p`.
fn settle(g: &mut LightGrid, m: &LightMap, l: &Lighting, p: Vec3) {
    while g.work(m, l, p, 4096).probes > 0 {}
    for _ in 0..200 {
        g.blend(l, 0.1, usize::MAX);
    }
}

fn settled(m: &LightMap, l: &Lighting, p: Vec3) -> LightGrid {
    let mut g = LightGrid::new(SMALL);
    settle(&mut g, m, l, p);
    g
}

fn all_same(a: &LightGrid, b: &LightGrid) -> bool {
    a.texels() == b.texels()
}

#[test]
fn open_ground_shines_as_known_by_hand() {
    let m = block(0.0, GREY, |_, _| Cell::default());
    let l = day();
    let sun = l.key.unwrap();
    let p = Vec3::new(62.3, 1.2, 61.9);
    let g = settled(&m, &l, p);
    for j in 0..3 {
        let ground = linear(GREY)[0] * (600.0 + sun.white[j] * sun.dir.y);
        for (n, want, limit) in [
            (Vec3::Y, 600.0, 0.01),
            (Vec3::NEG_Y, ground, 0.02),
            (Vec3::X, 300.0 + ground / 2.0, 0.03),
            (Vec3::NEG_Z, 300.0 + ground / 2.0, 0.03),
        ] {
            let s = g.shade(p, n, 0.0);
            assert_eq!(s.weight, 1.0);
            assert!(
                (s.rgb[j] / want - 1.0).abs() < limit,
                "{n} {:?} {want}",
                s.rgb
            );
        }
    }
    // Far away it has nothing to say.
    assert_eq!(g.shade(p + Vec3::X * 90.0, Vec3::Y, 0.0).weight, 0.0);
}

/// A chamber in a hill (floor 10 m, ceiling 15 m up, the land at 20 m).
fn chamber() -> LightMap {
    block(20.0, WHITE, |i, k| Cell {
        solids: if (56..64).contains(&i) && (50..70).contains(&k) {
            vec![Solid {
                kind: SolidKind::Void,
                lo: 10.0,
                hi: 15.0,
                side: [230; 3],
                top: [230; 3],
                under: [230; 3],
                ..Solid::default()
            }]
        } else {
            vec![]
        },
        ..Cell::default()
    })
}

#[test]
fn no_light_comes_through_floor_walls_or_ceiling() {
    // White land in the sun on top, a closed chamber 5 m below it: dark
    // everywhere, wherever the probes are. (Of the finest level: the 8 m
    // cells of the next one cannot tell 5 m of rock.)
    let m = chamber();
    let l = day();
    let p = Vec3::new(60.0, 11.2, 62.0);
    for phase in [0.0, 0.3, 0.55, 0.8] {
        let mut g = LightGrid::shifted(SMALL, Vec3::splat(phase));
        settle(&mut g, &m, &l, p);
        for (q, n) in [
            (Vec3::new(60.0, 10.0, 62.0), Vec3::Y),
            (Vec3::new(57.0, 10.0, 52.0), Vec3::Y),
            (Vec3::new(60.0, 15.0, 62.0), Vec3::NEG_Y),
            (Vec3::new(56.0, 12.0, 60.0), Vec3::X),
            (Vec3::new(64.0, 14.5, 66.0), Vec3::NEG_X),
            (Vec3::new(60.0, 13.0, 70.0), Vec3::NEG_Z),
        ] {
            let s = g.shade(q, n, SMALL.lift);
            assert!(s.rgb[1] < 0.5, "{phase} {q} {n} {s:?}");
        }
        for n in SIX {
            let s = g.shade(p, n, 0.0);
            assert!(s.rgb[1] < 0.5, "{phase} rider {n} {s:?}");
        }
        // And the snow on top shines.
        let up = g.shade(Vec3::new(60.0, 20.0, 62.0), Vec3::Y, SMALL.lift);
        assert!((up.rgb[1] / 600.0 - 1.0).abs() < 0.03, "{phase} {up:?}");
    }
}

#[test]
fn a_house_keeps_its_two_sides_apart() {
    // A house of 8 m between a sunlit white yard and a narrow black one
    // roofed over: the light of one is not in the other.
    let slab = Solid {
        kind: SolidKind::Slab,
        lo: 8.0,
        hi: 9.0,
        side: [1; 3],
        top: [1; 3],
        under: [1; 3],
        ..Solid::default()
    };
    let m = block(0.0, WHITE, |i, _| Cell {
        ground: if i >= 66 { [1; 3] } else { WHITE },
        solids: match i {
            58..=65 => vec![Solid {
                side: WHITE,
                ..house(9.0)
            }],
            66.. => vec![slab],
            _ => vec![],
        },
        ..Cell::default()
    });
    let l = Lighting {
        key: Some(KeyLight::new(270.0, 45.0, 12_000.0, [1.0; 3])),
        ..even(600.0)
    };
    let p = Vec3::new(62.0, 1.2, 62.0);
    for phase in [0.1, 0.4, 0.6, 0.9] {
        let mut g = LightGrid::shifted(SMALL, Vec3::splat(phase));
        settle(&mut g, &m, &l, p);
        let bright = g.shade(Vec3::new(58.0, 2.0, 62.0), Vec3::NEG_X, SMALL.lift);
        let dark = g.shade(Vec3::new(66.0, 2.0, 62.0), Vec3::X, SMALL.lift);
        assert!(bright.rgb[1] > 1000.0, "{phase} {bright:?}");
        assert!(
            dark.rgb[1] < 0.04 * bright.rgb[1],
            "{phase} {bright:?} {dark:?}"
        );
    }
}

#[test]
fn nothing_pumps_while_standing_still() {
    let m = courtyard([200; 3]);
    let (l, p) = (day(), Vec3::new(55.0, 1.2, 55.0));
    let mut g = settled(&m, &l, p);
    let before = g.texels().to_vec();
    g.take_patches();
    for _ in 0..50 {
        assert_eq!(g.work(&m, &l, p, 1000).probes, 0);
        g.blend(&l, 0.02, usize::MAX);
    }
    assert_eq!(g.texels(), before);
    assert!(g.take_patches().is_empty());
    // A step to and fro over the edge of a cell changes nothing either.
    for k in 0..20 {
        let q = p + Vec3::X * if k % 2 == 0 { 0.6 } else { -0.6 };
        assert_eq!(g.work(&m, &l, q, 1000).probes, 0);
    }
}

/// The light's strongest colour on a small thing at `at`, by direction.
fn strongest(g: &LightGrid, at: Vec3) -> [f32; 6] {
    SIX.map(|n| g.shade(at, n, 0.0).rgb.into_iter().fold(0.0, f32::max))
}

#[test]
fn time_and_weather_change_the_light_slowly() {
    let m = courtyard([200; 3]);
    let p = Vec3::new(55.0, 1.2, 55.0);
    let mut g = settled(&m, &day(), p);
    let dt = 1.0 / 60.0;
    let run = |g: &mut LightGrid, l: &Lighting, seconds: f32, what: &str| {
        let goal = strongest(&settled(&m, l, p), p);
        let mut last = strongest(g, p);
        for _ in 0..(seconds / dt) as u32 {
            g.work(&m, l, p, 64);
            g.blend(l, dt, usize::MAX);
            let now = strongest(g, p);
            for i in 0..6 {
                // The bound holds per probe; the format's steps (0.4 %) of
                // the old and the new value more.
                let c = (now[i] - last[i]).abs() / now[i].max(last[i]).max(goal[i]);
                assert!(c <= FASTEST * dt + 0.01, "{what} {i}: {c}");
            }
            last = now;
        }
    };
    // A cloud takes the sun away, the time machine turns it, the night
    // falls with the moon up, snow lies in the morning.
    let sun = day().key.unwrap();
    let cloud = Lighting { key: None, ..day() };
    run(&mut g, &cloud, 4.0, "cloud");
    let turned = Lighting {
        key: Some(KeyLight::new(250.0, 20.0, 9_000.0, [1.0, 0.8, 0.5])),
        ..day()
    };
    run(&mut g, &turned, 4.0, "time machine");
    let night = Lighting {
        key: Some(KeyLight::new(60.0, 30.0, 1.0, [0.7, 0.82, 1.0])),
        ..even(0.2)
    };
    run(&mut g, &night, 12.0, "night");
    // The format holds the moonlight as finely as the day's.
    settle(&mut g, &m, &night, p);
    let mut fresh = settled(&m, &night, p);
    settle(&mut fresh, &m, &night, p);
    for n in SIX {
        let (a, b) = (g.shade(p, n, 0.0).rgb, fresh.shade(p, n, 0.0).rgb);
        assert!(b[2] > 0.02 && b[2] < 0.5, "{b:?}");
        assert!((a[2] / b[2] - 1.0).abs() < 0.03, "{n} {a:?} {b:?}");
        assert!(b[2] > b[0], "moonlight is blue: {b:?}");
    }
    let snow = Lighting {
        weather: SurfaceWeather {
            snow: 1.0,
            ..SurfaceWeather::default()
        },
        key: Some(sun),
        ..day()
    };
    run(&mut g, &snow, 4.0, "snow");
}

#[test]
fn a_cloud_before_the_sun_costs_no_ray() {
    let m = courtyard([200; 3]);
    let p = Vec3::new(55.0, 1.2, 55.0);
    let mut g = settled(&m, &day(), p);
    let sun = day().key.unwrap();
    let dim = Lighting {
        key: Some(KeyLight {
            white: sun.white.map(|v| v * 0.2),
            ..sun
        }),
        sky: Sky::Even([300.0, 320.0, 340.0]),
        ..day()
    };
    assert_eq!(g.work(&m, &dim, p, 1000).probes, 0);
    for _ in 0..100 {
        g.blend(&dim, 0.1, usize::MAX);
    }
    // The same as measured under the cloud.
    let fresh = settled(&m, &dim, p);
    for n in SIX {
        let (a, b) = (g.shade(p, n, 0.0).rgb, fresh.shade(p, n, 0.0).rgb);
        for j in 0..3 {
            assert!((a[j] / b[j] - 1.0).abs() < 0.01, "{n} {a:?} {b:?}");
        }
    }
}

#[test]
fn the_sun_moves_and_the_rays_go_again() {
    let m = courtyard([200; 3]);
    let p = Vec3::new(55.0, 1.2, 55.0);
    let at = |deg: f64| Lighting {
        key: Some(KeyLight::new(
            120.0 + deg,
            40.0,
            12_000.0,
            [1.0, 0.95, 0.85],
        )),
        ..even(600.0)
    };
    let mut g = settled(&m, &at(0.0), p);
    assert_eq!(g.work(&m, &at(0.5), p, 1000).probes, 0);
    assert!(g.work(&m, &at(0.8), p, 1000).probes > 0);
    settle(&mut g, &m, &at(60.0), p);
    let fresh = settled(&m, &at(60.0), p);
    for n in SIX {
        let (a, b) = (g.shade(p, n, 0.0).rgb, fresh.shade(p, n, 0.0).rgb);
        assert!((a[1] / b[1] - 1.0).abs() < 0.03, "{n} {a:?} {b:?}");
    }
}

#[test]
fn the_grid_does_not_depend_on_how_the_work_is_cut() {
    let m = courtyard([200; 3]);
    let l = day();
    let at = |i: u32| Vec3::new(50.0 + i as f32 * 0.7, 1.2, 55.0);
    let run = |cut: usize| {
        let mut g = LightGrid::new(SMALL);
        for i in 0..12 {
            let mut left = 40 * BATCH;
            while left > 0 {
                g.work(&m, &l, at(i), cut);
                left -= cut;
            }
            g.blend(&l, 0.1, usize::MAX);
        }
        g
    };
    let whole = run(40 * BATCH);
    assert!(all_same(&whole, &run(BATCH)));
    assert!(all_same(&whole, &run(5)));
    // Measured by several threads.
    let mut g = LightGrid::new(SMALL);
    for i in 0..12 {
        g.follow(&m, &l, at(i));
        for _ in 0..40 {
            let jobs = g.batch();
            let got: Vec<_> = std::thread::scope(|s| {
                let work: Vec<_> = jobs
                    .iter()
                    .map(|&j| {
                        s.spawn({
                            let (g, m) = (&g, &m);
                            move || g.measure(m, j)
                        })
                    })
                    .collect();
                work.into_iter().map(|w| w.join().unwrap()).collect()
            });
            for (j, m) in jobs.into_iter().zip(got) {
                g.apply(j, m);
            }
        }
        g.blend(&l, 0.1, usize::MAX);
    }
    assert!(all_same(&whole, &g));
}

#[test]
fn riding_there_or_starting_there_is_the_same() {
    // Houses and open land; the rider comes from 60 m away, the 1 m block
    // goes and comes again meanwhile.
    let town = |i: usize, k: usize| Cell {
        solids: if (i / 10 + k / 14).is_multiple_of(3) && i % 10 > 2 {
            vec![house(9.0)]
        } else {
            vec![]
        },
        ..Cell::default()
    };
    let m = block(0.0, GREY, town);
    let l = day();
    let end = Vec3::new(71.0, 1.2, 62.0);
    let mut g = LightGrid::new(SMALL);
    let away = LightMap::new(ORIGIN, 1000.0, Reach { far: 0, near: 0 });
    for i in 0..=60 {
        let p = end - Vec3::X * (60 - i) as f32;
        let map = if (20..30).contains(&i) { &away } else { &m };
        g.work(map, &l, p, 256);
        g.blend(&l, 0.1, usize::MAX);
    }
    settle(&mut g, &m, &l, end);
    let fresh = settled(&m, &l, end);
    for n in SIX {
        let (a, b) = (g.shade(end, n, 0.0).rgb[1], fresh.shade(end, n, 0.0).rgb[1]);
        assert!((a / b - 1.0).abs() < 0.03, "{n} {a} {b}");
    }
}

#[test]
fn the_start_shows_the_flat_light_until_the_grid_is_filled() {
    let m = courtyard([200; 3]);
    let l = day();
    let p = Vec3::new(55.0, 1.2, 55.0);
    let mut g = LightGrid::new(SMALL);
    let (mut last, mut frames) = (0.0, 0);
    while g.mix() < 1.0 {
        g.work(&m, &l, p, BATCH);
        g.blend(&l, 0.02, 512);
        assert!(g.mix() - last < 0.02, "no jump");
        if g.mix() > 0.0 && last == 0.0 {
            // What it shows then is near what it shows in the end.
            let end = settled(&m, &l, p).shade(p, Vec3::Y, 0.0).rgb[1];
            let now = g.shade(p, Vec3::Y, 0.0).rgb[1];
            assert!((now / end - 1.0).abs() < 0.25, "{now} {end}");
        }
        last = g.mix();
        frames += 1;
        assert!(frames < 5000);
    }
    assert!(frames > 60, "{frames}");
    // Another place far off: from the start again.
    g.work(&m, &l, p + Vec3::new(3000.0, 0.0, 0.0), BATCH);
    assert_eq!(g.mix(), 0.0);
}

#[test]
fn a_new_origin_moves_nothing() {
    let m = courtyard([200; 3]);
    let l = day();
    let p = Vec3::new(55.0, 1.2, 55.0);
    let mut g = settled(&m, &l, p);
    let before = g.shade(p, Vec3::X, 0.0);
    // The window hangs over its seam: the probes' numbers do not start at 0.
    let by = Vec3::new(1000.0, 0.0, -2000.0);
    g.rebase(by);
    let after = g.shade(p - by, Vec3::X, 0.0);
    assert!((after.rgb[1] / before.rgb[1] - 1.0).abs() < 1e-3);
    // The map with it: the squares are the same, nothing is measured again.
    let mut m = m.clone();
    let to = TileKey {
        x: m.origin.x + 1,
        z: m.origin.z - 2,
    };
    assert_eq!(m.rebase(to), by);
    assert_eq!(m.ground(p.x - by.x, p.z - by.z), Some(0.0));
    assert_eq!(g.work(&m, &l, p - by, 1000).probes, 0);
}

#[test]
fn the_texture_says_what_the_probes_say() {
    // Over the seams of the wrapped window too.
    let m = courtyard([200; 3]);
    let l = day();
    let p = Vec3::new(55.0, 1.2, 55.0);
    let g = settled(&m, &l, p);
    let strength = [l.sky.mean(), l.key.unwrap().white];
    for i in 0..400 {
        let f = |k: u32| (i as f32 * 0.1031 * k as f32).fract() - 0.5;
        // Where the finest level alone counts.
        let q = p + Vec3::new(f(1) * 12.0, f(3) * 1.8, f(7) * 12.0);
        let n = SIX[i % 6];
        let s = g.shade(q, n, 0.0);
        let mut faces = [0.0; 6];
        faces[i % 6] = 1.0;
        let [sky, key] = g.levels[0].mixed(q, faces).unwrap();
        for j in 0..3 {
            let want = sky[j] * strength[0][j] + key[j] * strength[1][j];
            assert!((s.rgb[j] - want).abs() < 0.01 * want + 0.5, "{q} {n}");
        }
    }
    assert!(g.texels().iter().any(|t| unpack(*t)[0] > 0.0));
    assert!(g.bytes() < 2 << 20);
}

#[test]
fn the_patches_bring_the_whole_texture() {
    // A copy fed by nothing but the patches, as the graphics card's is:
    // through the fill, a ride over the windows' seams and a change of the
    // light.
    let m = courtyard([200; 3]);
    let mut g = LightGrid::new(GridSpec::BROWSER);
    let [w, h, d] = g.layout().size();
    let mut card = vec![!0u32; (w * h * d) as usize];
    let mut l = day();
    let (mut sent, mut most) = (0, 0);
    for i in 0..400 {
        let p = Vec3::new(35.0 + i as f32 * 0.15, 1.2, 55.0 - i as f32 * 0.08);
        if i == 200 {
            l.key.as_mut().unwrap().white = [3000.0; 3];
        }
        g.work(&m, &l, p, 200);
        g.blend(&l, 0.02, 4000);
        let patches = g.take_patches();
        let n = patches.iter().map(|p| p.texels.len()).sum::<usize>();
        if i > 0 {
            sent += n;
            most = most.max(n);
        }
        for p in patches {
            let [a, b, c] = p.size;
            assert_eq!(p.texels.len(), (a * b * c) as usize);
            for (k, row) in p.texels.chunks(a as usize).enumerate() {
                let (y, z) = (p.at[1] + k as u32 % b, p.at[2] + k as u32 / b);
                let from = ((z * h + y) * w + p.at[0]) as usize;
                card[from..from + a as usize].copy_from_slice(row);
            }
        }
        assert_eq!(card, g.texels(), "{i}");
    }
    assert!(sent > 0 && most <= card.len());
    // Standing still in the same light nothing is sent.
    let p = Vec3::new(95.0, 1.2, 23.0);
    while !g.settled() || g.mix() < 1.0 {
        g.work(&m, &l, p, 4000);
        g.blend(&l, 0.1, usize::MAX);
    }
    for _ in 0..200 {
        g.blend(&l, 0.1, usize::MAX);
    }
    g.take_patches();
    g.work(&m, &l, p, 100);
    g.blend(&l, 0.02, usize::MAX);
    assert!(g.take_patches().is_empty());
}

#[test]
fn a_grid_keeps_its_memory_limit() {
    // Map and grid together (map: `the_map_keeps_its_memory_limit`).
    let grid = |s| LightGrid::new(s).bytes();
    assert!(
        grid(GridSpec::DESKTOP) < 10 << 20,
        "{}",
        grid(GridSpec::DESKTOP)
    );
    assert!(
        grid(GridSpec::BROWSER) < 5 << 19,
        "{}",
        grid(GridSpec::BROWSER)
    );
}
