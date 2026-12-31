use std::sync::Arc;

use glam::Vec3;

use super::columns::*;
use super::map::*;
use super::ray::*;
use super::shapes::*;
use super::trace::*;
use super::weather::*;
use crate::package::TileKey;

mod grid;

const GREY: [u8; 3] = [128; 3];
const RED: [u8; 3] = [200, 40, 40];
const BLUE: [u8; 3] = [40, 40, 200];
const WHITE: [u8; 3] = [255; 3];

const ORIGIN: TileKey = TileKey { x: 0, z: 0 };

/// A map of one near block of 1 m cells on flat ground at height `h`,
/// cells changed by `f`.
fn block(h: f32, ground: [u8; 3], f: impl Fn(usize, usize) -> Cell) -> LightMap {
    let mut p = Packer::new(1.0, &flat_corners(h));
    for k in 0..CELLS {
        for i in 0..CELLS {
            let mut c = f(i, k);
            if c.ground == [0; 3] {
                c.ground = ground;
            }
            p.put(i, k, &c);
        }
    }
    let mut m = LightMap::new(ORIGIN, 1000.0, Reach { far: 0, near: 0 });
    assert!(m.put_near(BlockKey { x: 0, z: 0 }, Arc::new(p.finish())));
    m
}

fn house(hi: f32) -> Solid {
    Solid {
        kind: SolidKind::Block,
        hi,
        side: RED,
        top: BLUE,
        ..Solid::default()
    }
}

fn thin(m: &LightMap, o: [f32; 3], d: [f32; 3]) -> Seen {
    m.trace(
        Vec3::from(o),
        Vec3::from(d).normalize(),
        1000.0,
        Crowns::Thin,
    )
}

#[test]
fn a_ray_finds_flat_ground_where_it_is() {
    let m = block(10.0, GREY, |_, _| Cell::default());
    let s = thin(&m, [50.0, 15.0, 50.0], [0.0, -1.0, 0.0]);
    let h = s.hit.unwrap();
    assert!((h.t - 5.0).abs() < 1e-3, "{h:?}");
    assert_eq!(
        (h.kind, h.colour, h.normal),
        (HitKind::Ground, GREY, Vec3::Y)
    );
    // 5 m down and 12 m along: 13 m, whichever way.
    for d in [
        [12.0, -5.0, 0.0],
        [-12.0, -5.0, 0.0],
        [0.0, -5.0, 12.0],
        [0.0, -5.0, -12.0],
    ] {
        let h = thin(&m, [50.0, 15.0, 50.0], d).hit.unwrap();
        assert!((h.t - 13.0).abs() < 1e-2, "{h:?}");
    }
    assert!(thin(&m, [50.0, 15.0, 50.0], [1.0, 0.1, 0.2]).hit.is_none());
    // Level, above it all, out of the map.
    assert!(thin(&m, [50.0, 15.0, 50.0], [1.0, 0.0, 0.0]).hit.is_none());
}

#[test]
fn a_ray_finds_a_slope_and_its_normal() {
    // Rising 1 in 2 to the east.
    let corners: Vec<f32> = (0..CORNERS * CORNERS)
        .map(|i| (i % CORNERS) as f32 * 0.5)
        .collect();
    let mut p = Packer::new(1.0, &corners);
    let c = Cell {
        ground: GREY,
        ..Cell::default()
    };
    (0..CELLS * CELLS).for_each(|i| p.put(i % CELLS, i / CELLS, &c));
    let mut m = LightMap::new(ORIGIN, 1000.0, Reach { far: 0, near: 0 });
    m.put_near(BlockKey { x: 0, z: 0 }, Arc::new(p.finish()));
    // Level at 20 m from x = 10: the slope is there at x = 40.
    let h = thin(&m, [10.0, 20.0, 60.3], [1.0, 0.0, 0.0]).hit.unwrap();
    assert!((h.t - 30.0).abs() < 0.02, "{h:?}");
    assert!(h.normal.distance(Vec3::new(-0.5, 1.0, 0.0).normalize()) < 0.02);
    // Along the slope, a hand above it: never.
    assert!(thin(&m, [10.0, 5.1, 60.3], [1.0, 0.5, 0.0]).hit.is_none());
    assert!((m.ground(40.25, 7.7).unwrap() - 20.125).abs() < 0.02);
}

#[test]
fn a_ray_finds_walls_and_roofs() {
    // A house of 20 × 20 m, 8 m high, on ground at 0.
    let m = block(0.0, GREY, |i, k| Cell {
        solids: if (50..70).contains(&i) && (50..70).contains(&k) {
            vec![house(8.0)]
        } else {
            vec![]
        },
        ..Cell::default()
    });
    let wall = thin(&m, [30.0, 2.0, 60.5], [1.0, 0.0, 0.0]).hit.unwrap();
    assert!((wall.t - 20.0).abs() < 1e-2);
    assert_eq!((wall.kind, wall.colour), (HitKind::Wall, RED));
    assert_eq!(wall.normal, -Vec3::X);
    let wall = thin(&m, [60.5, 2.0, 100.0], [0.0, 0.0, -1.0]).hit.unwrap();
    assert!((wall.t - 30.0).abs() < 1e-2);
    assert_eq!(wall.normal, Vec3::Z);
    let roof = thin(&m, [60.0, 20.0, 60.0], [0.0, -1.0, 0.0]).hit.unwrap();
    assert!((roof.t - 12.0).abs() < 1e-2);
    assert_eq!(
        (roof.kind, roof.colour, roof.normal),
        (HitKind::Roof, BLUE, Vec3::Y)
    );
    // Just over the roof's edge and on to the ground.
    let over = thin(&m, [65.0, 9.0, 60.0], [50.0, -9.0, 0.0]).hit.unwrap();
    assert_eq!(over.kind, HitKind::Ground);
    assert!((over.t - 50.0f32.hypot(9.0)).abs() < 0.02, "{over:?}");
    assert!(m.inside(Vec3::new(60.0, 3.0, 60.0)));
    assert!(!m.inside(Vec3::new(60.0, 9.0, 60.0)));
    assert!(!m.inside(Vec3::new(45.0, 3.0, 60.0)));
    assert!(m.inside(Vec3::new(45.0, -1.0, 60.0)));
}

/// The sun reaches all of a roof that faces it, though the roof is made of
/// steps; a roof steeper than the sun is dark, and so is what stands
/// beside a wall.
#[test]
fn a_roof_of_steps_does_not_shade_itself() {
    let m = block(0.0, GREY, |i, k| Cell {
        solids: match i {
            _ if !(20..90).contains(&k) => vec![],
            40..=49 => vec![house(6.0 + (i - 40) as f32)],
            50..=59 => vec![house(15.0 - (i - 50) as f32)],
            60 => vec![house(40.0)],
            _ => vec![],
        },
        ..Cell::default()
    });
    let lit = |x: f32, y: f32, d: [f32; 3]| {
        m.light_through(
            Vec3::new(x, y + 0.02, 50.3),
            Vec3::from(d).normalize(),
            500.0,
        )
    };
    for i in 0..10 {
        for x in [0.1, 0.5, 0.9] {
            // The west slope (45 degrees), the sun from the west and from
            // the east over the ridge, not over the tower behind.
            let (x, y) = (40.0 + i as f32 + x, 6.0 + i as f32);
            assert_eq!(lit(x, y, [-1.0, 0.5, 0.1]), 1.0, "{x}");
            assert_eq!(lit(x, y, [0.3, 1.0, 0.9]), 1.0, "{x}");
            assert_eq!(lit(x, y, [1.0, 0.8, 0.0]), 0.0, "{x}");
        }
    }
    // Rays from outside meet the slope, also at the steps' risers, and what
    // they meet is in the light.
    let mut rng = Rng::new(3);
    let sun = Vec3::new(-0.3, 1.0, 0.2).normalize();
    for _ in 0..500 {
        let o = Vec3::new(5.0, 2.0 + 25.0 * rng.unit(), 30.0 + 40.0 * rng.unit());
        let to = Vec3::new(41.0 + 8.0 * rng.unit(), 0.0, 45.0 + 10.0 * rng.unit());
        let to = to + Vec3::Y * (to.x - 40.0 + 5.5);
        let d = (to - o).normalize();
        let h = m.trace(o, d, 200.0, Crowns::Shade).hit.unwrap();
        if h.kind == HitKind::Roof {
            let p = o + d * h.t + h.normal * 0.01;
            assert_eq!(m.light_through(p, sun, 200.0), 1.0, "{o} {d} {h:?}");
        }
    }
    // The ground beside the wall.
    assert_eq!(lit(39.5, 0.0, [1.0, 1.5, 0.0]), 0.0);
    assert_eq!(lit(39.5, 0.0, [-1.0, 1.5, 0.0]), 1.0);
}

#[test]
fn random_rays_agree_with_a_box_computed_by_hand() {
    let m = block(0.0, GREY, |i, k| Cell {
        solids: if (40..80).contains(&i) && (55..65).contains(&k) {
            vec![house(6.0)]
        } else {
            vec![]
        },
        ..Cell::default()
    });
    let (lo, hi) = (Vec3::new(40.0, -1.0, 55.0), Vec3::new(80.0, 6.0, 65.0));
    let mut rng = Rng::new(3);
    let mut met = [0; 3];
    for _ in 0..20_000 {
        let o = Vec3::new(
            rng.unit() * 125.0,
            0.01 + rng.unit() * 15.0,
            rng.unit() * 125.0,
        );
        if o.cmpge(lo).all() && o.cmple(hi).all() {
            continue;
        }
        let d = cosine(Vec3::Y, [rng.unit(), rng.unit()]);
        let d = if rng.unit() < 0.6 { -d } else { d };
        let (a, b) = ((lo - o) / d, (hi - o) / d);
        let (t0, t1) = (a.min(b).max_element(), a.max(b).min_element());
        let in_box = (t0 <= t1 && t0 > 0.0).then_some(t0);
        let ground = (d.y < 0.0).then(|| -o.y / d.y).filter(|t| {
            let p = o + d * *t;
            (0.0..125.0).contains(&p.x) && (0.0..125.0).contains(&p.z)
        });
        let want = match (in_box, ground) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let got = m.trace(o, d, 1000.0, Crowns::Thin).hit;
        met[match (want, got.map(|h| h.kind)) {
            (None, _) => 0,
            (_, Some(HitKind::Ground)) => 1,
            _ => 2,
        }] += 1;
        match (want, got) {
            (None, None) => {}
            (Some(w), Some(g)) => assert!((w - g.t).abs() < 0.02, "{o} {d}: {w} {g:?}"),
            // Past an edge by a hair.
            (Some(w), None) | (None, Some(Hit { t: w, .. })) => {
                let p = o + d * w;
                let edge = (p - lo).abs().min((p - hi).abs()).min_element();
                let border = p.x.min(p.z).min(125.0 - p.x).min(125.0 - p.z);
                assert!(edge < 0.02 || border < 0.02, "{o} {d}: {want:?} {got:?}");
            }
        }
    }
    assert!(met.iter().all(|&n| n > 300), "{met:?}");
}

#[test]
fn light_comes_in_under_a_bridge_from_its_sides() {
    // A deck 10 m wide, 5.0 – 5.8 m over the road.
    let m = block(0.0, GREY, |i, _| Cell {
        solids: if (50..60).contains(&i) {
            vec![Solid {
                kind: SolidKind::Slab,
                lo: 5.0,
                hi: 5.8,
                side: RED,
                top: BLUE,
                under: WHITE,
                floor: Some(GroundKind::Road),
                ..Solid::default()
            }]
        } else {
            vec![]
        },
        ..Cell::default()
    });
    let o = [55.0, 1.0, 60.0];
    let up = thin(&m, o, [0.0, 1.0, 0.0]).hit.unwrap();
    assert_eq!(
        (up.kind, up.colour, up.normal),
        (HitKind::Under, WHITE, -Vec3::Y)
    );
    assert!((up.t - 4.0).abs() < 1e-2);
    assert!(
        thin(&m, o, [1.0, 0.5, 0.0]).hit.is_none(),
        "out to the side"
    );
    let on = thin(&m, [55.0, 9.0, 60.0], [0.0, -1.0, 0.0]).hit.unwrap();
    assert_eq!((on.kind, on.colour), (HitKind::Road, BLUE));
    assert!((on.t - 3.2).abs() < 1e-2);
    let side = thin(&m, [30.0, 5.4, 60.0], [1.0, 0.0, 0.0]).hit.unwrap();
    assert_eq!((side.kind, side.colour), (HitKind::Wall, RED));
    assert!(!m.inside(Vec3::from(o)) && m.inside(Vec3::new(55.0, 5.4, 60.0)));
}

#[test]
fn a_tunnel_is_open_inside_the_hill() {
    // A hill at 30 m, a tube at 10 – 15 m through it, 8 m wide.
    let m = block(30.0, GREY, |i, _| Cell {
        solids: if (50..58).contains(&i) {
            vec![Solid {
                kind: SolidKind::Void,
                lo: 10.0,
                hi: 15.0,
                side: RED,
                top: BLUE,
                under: WHITE,
                floor: Some(GroundKind::Road),
                ..Solid::default()
            }]
        } else {
            vec![]
        },
        ..Cell::default()
    });
    let o = [54.0, 12.0, 60.0];
    assert!(!m.inside(Vec3::from(o)));
    assert!(m.inside(Vec3::new(54.0, 20.0, 60.0)) && m.inside(Vec3::new(45.0, 12.0, 60.0)));
    let get = |d| thin(&m, o, d).hit.unwrap();
    let up = get([0.0, 1.0, 0.0]);
    assert_eq!((up.kind, up.colour), (HitKind::Under, WHITE));
    assert!((up.t - 3.0).abs() < 1e-2);
    let down = get([0.0, -1.0, 0.0]);
    assert_eq!((down.kind, down.colour), (HitKind::Road, BLUE));
    assert!((down.t - 2.0).abs() < 1e-2);
    let side = get([1.0, 0.0, 0.0]);
    assert_eq!(
        (side.kind, side.colour, side.normal),
        (HitKind::Wall, RED, -Vec3::X)
    );
    assert!((side.t - 4.0).abs() < 1e-2);
    // Along the tube, out of the map.
    assert!(thin(&m, o, [0.0, 0.0, 1.0]).hit.is_none());
    // On top it is a hill like any other.
    let top = thin(&m, [54.0, 40.0, 60.0], [0.0, -1.0, 0.0]).hit.unwrap();
    assert!((top.t - 10.0).abs() < 1e-2 && top.kind == HitKind::Ground);
}

fn wood(density: f32) -> LightMap {
    block(0.0, GREY, |_, _| Cell {
        crown: Some(CrownCell {
            lo: 5.0,
            hi: 15.0,
            density,
            colour: [30, 90, 30],
        }),
        ..Cell::default()
    })
}

#[test]
fn crowns_let_through_what_their_depth_says() {
    let m = wood(0.125);
    let s = thin(&m, [60.0, 1.0, 60.0], [0.0, 1.0, 0.0]);
    assert!(s.hit.is_none());
    assert!((s.through - (-1.25f32).exp()).abs() < 1e-3, "{s:?}");
    // The light is taken in the crowns, a little nearer than their middle.
    assert!(s.crown_t > 7.0 && s.crown_t < 9.0, "{s:?}");
    assert!((s.crown_colour[1] - linear([30, 90, 30])[1]).abs() < 0.01);
    // Slanting: a longer way.
    let s = thin(&m, [60.0, 1.0, 60.0], [0.6, 0.8, 0.0]);
    assert!((s.through - (-1.25f32 / 0.8).exp()).abs() < 2e-3);
    // Under them, level: nothing in the way.
    assert_eq!(thin(&m, [60.0, 1.0, 60.0], [1.0, 0.0, 0.0]).through, 1.0);
    let o = Vec3::new(60.0, 1.0, 60.0);
    let stop = m.trace(o, Vec3::Y, 100.0, Crowns::Stop(0.5)).hit.unwrap();
    assert_eq!(stop.kind, HitKind::Crown);
    assert!((stop.t - 8.0).abs() < 1e-2, "{stop:?}");
    assert!(m.trace(o, Vec3::Y, 100.0, Crowns::Stop(2.0)).hit.is_none());
    assert!((m.light_through(o, Vec3::Y, 100.0) - s.through.powf(0.8)).abs() < 2e-3);
}

fn even(sky: f32) -> Lighting {
    Lighting {
        key: None,
        sky: Sky::Even([sky; 3]),
        weather: SurfaceWeather::default(),
        base: [0.0; 3],
    }
}

/// A courtyard of white walls 10 m high, 10 × 10 m, black around it.
fn courtyard(walls: [u8; 3]) -> LightMap {
    block(0.0, [1; 3], |i, k| {
        let (a, b) = ((50..60).contains(&i), (50..60).contains(&k));
        let ring = (48..62).contains(&i) && (48..62).contains(&k);
        Cell {
            ground: if a && b { walls } else { [1; 3] },
            solids: if ring && !(a && b) {
                vec![Solid {
                    side: walls,
                    top: walls,
                    ..house(10.0)
                }]
            } else {
                vec![]
            },
            ..Cell::default()
        }
    })
}

#[test]
fn a_white_box_loses_no_light() {
    // White all round under an even sky: every surface in it shines like
    // the sky, however often the light bounced.
    let m = courtyard(WHITE);
    let t = Tracer::new(&m, even(600.0));
    for (p, n) in [
        (Vec3::new(55.0, 0.0, 55.0), Vec3::Y),
        (Vec3::new(50.0, 1.0, 55.0), Vec3::X),
        (Vec3::new(55.0, 5.0, 60.0), -Vec3::Z),
    ] {
        let l = t.on(p, n, 1024, 1);
        assert!((l.value() - 600.0).abs() < 1.0, "{p} {l:?}");
    }
    // The sun's light that falls in through the top comes out again: down
    // into the opening one sees the mean of it.
    let sun = KeyLight::new(120.0, 50.0, 12_000.0, [1.0; 3]);
    let t = Tracer::new(
        &m,
        Lighting {
            key: Some(sun),
            ..even(600.0)
        },
    );
    let (mut sum, n) = (0.0, 10);
    for k in 0..n {
        for i in 0..n {
            let p = Vec3::new(50.5 + i as f32, 9.999, 50.5 + k as f32);
            sum += t.on(p, Vec3::NEG_Y, 256, (k * n + i) as u64).value();
        }
    }
    let got = sum / (n * n) as f32;
    let want = 600.0 + sun.white[0] * sun.dir.y;
    assert!((got / want - 1.0).abs() < 0.02, "{got} {want}");
}

#[test]
fn a_closed_box_is_dark() {
    // The tunnel closed at both ends: no light gets in anywhere.
    let m = block(30.0, WHITE, |i, k| Cell {
        solids: if (50..58).contains(&i) && (50..70).contains(&k) {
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
    });
    let sun = KeyLight::new(200.0, 40.0, 12_000.0, [1.0; 3]);
    let t = Tracer::new(
        &m,
        Lighting {
            key: Some(sun),
            ..even(600.0)
        },
    );
    for l in t.six(Vec3::new(54.0, 12.0, 60.0), 512, 5) {
        assert_eq!(l.value(), 0.0);
    }
}

#[test]
fn open_ground_gets_what_the_sky_and_the_bounce_give() {
    // Known by hand: half the sky and half the lit ground from the side,
    // all of the ground from below.
    let m = block(0.0, GREY, |_, _| Cell::default());
    let sun = KeyLight::new(90.0, 30.0, 12_000.0, [1.0; 3]);
    let t = Tracer::new(
        &m,
        Lighting {
            key: Some(sun),
            ..even(600.0)
        },
    );
    let [east, _, up, down, ..] = t.six(Vec3::new(62.0, 1.0, 62.0), 4096, 9);
    let ground = linear(GREY)[0] * (600.0 + sun.white[0] * 0.5);
    assert!((up.value() - 600.0).abs() < 1.0);
    assert!(
        (down.value() / ground - 1.0).abs() < 0.01,
        "{down:?} {ground}"
    );
    let side = 300.0 + ground / 2.0;
    assert!((east.value() / side - 1.0).abs() < 0.03, "{east:?} {side}");
    assert!(east.noise < side * 0.02);
}

#[test]
fn a_deep_wood_reflects_its_colour() {
    // Seen from above, a wood too thick to see the ground through has the
    // colour its trees are drawn with (the leaves are lighter).
    let m = block(0.0, [1; 3], |_, _| Cell {
        crown: Some(CrownCell {
            lo: 0.0,
            hi: 30.0,
            density: 1.0,
            colour: [90; 3],
        }),
        ..Cell::default()
    });
    let t = Tracer::new(&m, even(600.0));
    let l = t.on(Vec3::new(62.0, 31.0, 62.0), Vec3::NEG_Y, 8192, 2);
    let r = l.value() / 600.0;
    let want = linear([90; 3])[0];
    assert!((r / want - 1.0).abs() < 0.12, "{r} {want}");
}

#[test]
fn the_clear_sky_gives_open_ground_its_mean() {
    let sun = KeyLight::new(150.0, 45.0, 12_000.0, [1.0; 3]);
    let sky = Sky::clear([500.0, 600.0, 700.0], sun.dir);
    let m = block(0.0, [1; 3], |_, _| Cell::default());
    let t = Tracer::new(&m, Lighting { sky, ..even(0.0) });
    let up = t.on(Vec3::new(62.0, 1.0, 62.0), Vec3::Y, 8192, 4);
    assert!((up.rgb[2] / 700.0 - 1.0).abs() < 0.02, "{up:?}");
    let [a, b] = [sun.dir, Vec3::new(-sun.dir.x, sun.dir.y, -sun.dir.z)].map(|d| sky.towards(d)[1]);
    assert!(a > 3.0 * b, "round the sun {a}, opposite {b}");
}

#[test]
fn snow_whitens_the_land_and_leaves_the_road() {
    let hit = |kind, up: f32| Hit {
        t: 0.0,
        kind,
        normal: Vec3::new((1.0 - up * up).sqrt(), up, 0.0),
        colour: [70, 90, 50],
    };
    let w = SurfaceWeather {
        snow: 1.0,
        ..Default::default()
    };
    assert!(w.reflectance(&hit(HitKind::Ground, 1.0), 0.0)[1] > 0.88);
    assert!(w.reflectance(&hit(HitKind::Ground, 0.5), 0.0)[1] < 0.2);
    assert!(w.reflectance(&hit(HitKind::Road, 1.0), 0.0)[1] < 0.2);
    assert!(w.reflectance(&hit(HitKind::Roof, 1.0), 0.0)[1] > 0.88);
    assert!(w.reflectance(&hit(HitKind::Wall, 0.0), 0.0)[1] < 0.2);
    let wet = SurfaceWeather {
        wet: 1.0,
        ..Default::default()
    };
    let dry = linear([70, 90, 50])[1];
    assert!((wet.reflectance(&hit(HitKind::Road, 1.0), 0.0)[1] / dry - WET_ROAD).abs() < 1e-3);
    // The season's snow by altitude.
    let high = SurfaceWeather {
        ramp: ocw_sky::season::Ramp { a: -2.0, b: 0.002 },
        ..Default::default()
    };
    assert!(high.snow_at(1000.0) < 1e-6);
    assert!(high.snow_at(1500.0) > 0.999);
}

// --- From a package ----------------------------------------------------------

mod tiles {
    use std::collections::BTreeMap;

    use super::super::raster::Around;
    use super::*;
    use crate::bridges::{Bridge, BridgeMaterial, BridgeSource, BridgeStructure, Railing};
    use crate::buildings::{Building, BuildingKind, Roof};
    use crate::graph::{EdgeId, RoadClass};
    use crate::package::{RoadStrip, Tile, WorldPackage};

    const N: usize = 201;
    const SIZE: f64 = 1000.0;

    fn hill(x: f64, z: f64) -> f64 {
        300.0 + 30.0 * (x / 170.0).sin() + 20.0 * (z / 130.0).cos()
    }

    fn rect(x: f32, z: f32, w: f32, d: f32) -> Vec<[f32; 2]> {
        vec![[x, z], [x + w, z], [x + w, z + d], [x, z + d]]
    }

    /// Two tiles side by side on hills with a house, a road and a bridge
    /// across their border.
    fn package() -> WorldPackage {
        let mut p = crate::woods::fixture::wood_package();
        p.samples = N as u32;
        p.landuse = None;
        p.look = Default::default();
        p.tiles.clear();
        for x in 0..2 {
            let key = TileKey { x, z: 0 };
            let o = key.origin(SIZE);
            let step = SIZE / (N - 1) as f64;
            let heights = (0..N * N)
                .map(|i| hill(o[0] + (i % N) as f64 * step, (i / N) as f64 * step) as f32)
                .collect();
            p.tiles.insert(
                key,
                Tile {
                    key,
                    heights,
                    roads: Vec::new(),
                },
            );
        }
        let y = |x: f64, z: f64| hill(x, z) as f32;
        let strip = |a: f64, b: f64, z: f64| {
            let points = (0..=20)
                .map(|i| a + (b - a) * f64::from(i) / 20.0)
                .map(|x| [x as f32, y(x, z), z as f32])
                .collect();
            RoadStrip {
                class: RoadClass::Secondary,
                width_m: 6.0,
                points,
                surface: crate::road_surface::RoadSurface::Asphalt,
                dress: crate::road_dress::RoadDress::of_class(RoadClass::Secondary, 6.0),
                lit: Default::default(),
                condition: Default::default(),
            }
        };
        let (a, b) = (TileKey { x: 0, z: 0 }, TileKey { x: 1, z: 0 });
        p.tiles
            .get_mut(&a)
            .unwrap()
            .roads
            .push(strip(900.0, 1000.0, 500.0));
        p.tiles
            .get_mut(&b)
            .unwrap()
            .roads
            .push(strip(1000.0, 1100.0, 500.0));
        let base = y(1000.0, 200.0);
        let house = Building {
            kind: BuildingKind::House,
            outline: rect(992.0, 194.0, 14.0, 12.0),
            holes: Vec::new(),
            base_y: base - 1.0,
            eave_y: base + 6.0,
            roof: Roof::Flat,
            tags: Default::default(),
            parts: Default::default(),
        };
        p.buildings = Some(BTreeMap::from([(a, vec![house])]));
        let deck = y(1000.0, 800.0) + 8.0;
        let bridge = Bridge {
            edge: EdgeId(1),
            osm_way: 1,
            structure: BridgeStructure::Beam,
            material: BridgeMaterial::Concrete,
            source: BridgeSource::Tagged,
            railing: Railing::Rail,
            width_m: 6.0,
            deck_m: 0.8,
            points: vec![[980.0, deck, 800.0], [1020.0, deck, 800.0]],
            abutment_foot_y: [deck - 9.0; 2],
            piers: Vec::new(),
            arches: Vec::new(),
            rails: None,
            sides: Default::default(),
        };
        p.bridges = Some(BTreeMap::from([(a, vec![bridge])]));
        p
    }

    fn shapes(p: &WorldPackage) -> Vec<TileShapes> {
        [0, 1]
            .map(|x| TileShapes::of(p, TileKey { x, z: 0 }, None, &LightLook::default()).unwrap())
            .into()
    }

    fn map(p: &WorldPackage, near: bool) -> LightMap {
        let s = shapes(p);
        let around = |i: usize| Around::new(&s[i], |k| s.iter().find(|s| s.key == k));
        let mut m = LightMap::new(ORIGIN, SIZE as f32, Reach { far: 1, near: 4 });
        m.follow(Vec3::new(1000.0, 0.0, 500.0));
        for (i, tile) in s.iter().enumerate() {
            assert!(m.put_far(tile.key, Arc::new(around(i).far())));
            for k in m.missing().1 {
                if near && let Some(c) = around(i).block(k) {
                    m.put_near(k, Arc::new(c));
                }
            }
        }
        m
    }

    #[test]
    fn the_columns_stand_where_the_package_says() {
        let p = package();
        let m = map(&p, true);
        for (x, z) in [
            (700.3, 300.2),
            (1000.4, 420.0),
            (1249.9, 611.1),
            (600.0, 100.0),
        ] {
            let got = m.ground(x, z).unwrap();
            let want = p.surface_height(f64::from(x), f64::from(z)).unwrap() as f32;
            assert!((got - want).abs() < 0.05, "{x} {z}: {got} {want}");
        }
        let down = |x: f32, z: f32| thin(&m, [x, 600.0, z], [0.0, -1.0, 0.0]).hit.unwrap();
        // The house on both sides of the border, the road and the deck.
        let top = 600.0 - hill(1000.0, 200.0) as f32 - 6.0;
        for x in [993.5, 999.5, 1000.5, 1005.0] {
            let h = down(x, 200.5);
            assert_eq!(h.kind, HitKind::Roof, "{x}");
            assert!((h.t - top).abs() < 0.05, "{x} {h:?}");
        }
        assert_eq!(down(990.5, 200.5).kind, HitKind::Ground);
        assert_eq!(down(1007.5, 200.5).kind, HitKind::Ground);
        for x in [950.5, 999.5, 1000.5, 1050.5] {
            assert_eq!(down(x, 500.5).kind, HitKind::Road, "{x}");
            assert_eq!(down(x, 505.5).kind, HitKind::Ground, "{x}");
        }
        for x in [990.5, 999.5, 1000.5, 1010.5] {
            let h = down(x, 800.5);
            assert_eq!(h.kind, HitKind::Road, "{x}");
            let under = Vec3::new(x, m.ground(x, 800.5).unwrap() + 1.0, 800.5);
            assert!(!m.inside(under), "open under the deck at {x}");
            let up = m.trace(under, Vec3::Y, 50.0, Crowns::Thin).hit.unwrap();
            assert_eq!(up.kind, HitKind::Under);
        }
    }

    /// A street under a road without a bridge of the package (spec 4.8.6
    /// *Rule: a way under a road stays open*): open along its lane, the
    /// deck over it, walls beside it. (The road's own bank filled it: a
    /// rider under it stood in the dark.) The same whether the street is
    /// tagged as a tunnel, runs in a cutting or on settled ground.
    #[test]
    fn a_street_under_a_road_is_open_and_has_a_roof() {
        use crate::passages::fixture::{AT, GAP_M, LOWER_Y, Shape, world};
        let square = Shape {
            angle_deg: 90.0,
            ..Shape::default()
        };
        for shape in [
            square,
            Shape {
                tunnel: None,
                ..square
            },
            Shape {
                hill_m: Some(-0.5),
                ..square
            },
        ] {
            let p = world(&shape);
            let key = TileKey { x: 0, z: 0 };
            let look = LightLook::default();
            let s = TileShapes::of(&p, key, p.graph.as_deref(), &look).unwrap();
            let around = Around::new(&s, |_| None);
            let mut m = LightMap::new(ORIGIN, SIZE as f32, Reach { far: 1, near: 2 });
            m.follow(Vec3::new(AT[0] as f32, 0.0, AT[1] as f32));
            assert!(m.put_far(key, Arc::new(around.far())));
            for k in m.missing().1 {
                if let Some(c) = around.block(k) {
                    m.put_near(k, Arc::new(c));
                }
            }
            let eye = LOWER_Y as f32 + 1.5;
            let see = |x: f64, z: f64, d: [f32; 3]| {
                thin(&m, [(AT[0] + x) as f32, eye, (AT[1] + z) as f32], d).hit
            };
            let up = see(0.3, 0.3, [0.0, 1.0, 0.0]).expect("a roof");
            let deck = crate::passages::deck_m(GAP_M, 4.5) as f32;
            assert_eq!(up.kind, HitKind::Under, "{shape:?}");
            assert!((up.t - (GAP_M as f32 - 1.5 - deck)).abs() < 0.1, "{up:?}");
            for side in [-1.0, 1.0] {
                let wall = see(0.3, 0.3, [side, 0.0, 0.0]).expect("a wall");
                assert_eq!(wall.kind, HitKind::Wall, "{shape:?} {side}");
                assert!((2.0..5.0).contains(&wall.t), "{shape:?} {wall:?}");
                let lane = see(0.3, 0.3, [0.0, 0.0, side]);
                assert!(lane.is_none_or(|h| h.t > 30.0), "{shape:?} {lane:?}");
            }
            // Before the opening: the sky.
            assert_eq!(see(0.3, 15.3, [0.0, 1.0, 0.0]), None, "{shape:?}");
        }
    }

    /// Two roads beside each other at different heights (spec 4.8.6 *Rule:
    /// the wall stands beside the lower road*): the light sees the wall
    /// where it is drawn, beside the lower road's lanes and not in them.
    #[test]
    fn the_wall_between_two_roads_stands_beside_the_lower_one() {
        use crate::junction::ledge::fixture::{LOWER, LOWER_Y, LOWER_Z, Shape, world};
        let shape = Shape::default();
        let p = world(&shape);
        let g = p.graph.as_deref().unwrap();
        let key = TileKey { x: 0, z: 0 };
        let s = TileShapes::of(&p, key, Some(g), &LightLook::default()).unwrap();
        let around = Around::new(&s, |_| None);
        let mut m = LightMap::new(ORIGIN, SIZE as f32, Reach { far: 1, near: 2 });
        let x = 450.0f32;
        m.follow(Vec3::new(x, 0.0, LOWER_Z as f32));
        assert!(m.put_far(key, Arc::new(around.far())));
        for k in m.missing().1 {
            if let Some(c) = around.block(k) {
                m.put_near(k, Arc::new(c));
            }
        }
        let set = crate::junction::JunctionSet::new(g);
        // The lower road runs east: the upper one lies to its left.
        let edge = set.edge_span(g, LOWER[0], 150.0)[0] as f32;
        assert!(edge < 3.4, "it is narrower there: {edge}");
        let from = [x + 0.5, LOWER_Y as f32 + 0.6, LOWER_Z as f32];
        let wall = thin(&m, from, [0.0, 0.0, -1.0]).hit.expect("a wall");
        assert!(
            (wall.t - edge).abs() <= 1.0,
            "at {} m, drawn at {edge}",
            wall.t
        );
        // Over the wall the way is free.
        let over = [x + 0.5, LOWER_Y as f32 + shape.up_m as f32 + 0.6, from[2]];
        let far = thin(&m, over, [0.0, 0.0, -1.0]).hit;
        assert!(far.is_none_or(|h| h.t > 12.0), "{far:?}");
    }

    #[test]
    fn tiles_and_blocks_meet_without_a_seam() {
        let p = package();
        for near in [false, true] {
            let m = map(&p, near);
            // The shared edge has the same heights in both squares.
            let (w, x) = if near { (&m.near, 8) } else { (&m.far, 1) };
            for k in 0..5 {
                let (Some(a), Some(b)) = (w.get(x - 1, k), w.get(x, k)) else {
                    continue;
                };
                for j in 0..CORNERS {
                    let (l, r) = (a.corner(CELLS, j), b.corner(0, j));
                    assert!((l - r).abs() < 1e-3, "{near} {k} {j}: {l} {r}");
                }
            }
            // Rays skimming the ground over the border find no step.
            for i in 0..400 {
                let z = 420.0 + i as f32 * 0.37;
                let g = |x: f32| m.ground(x, z).unwrap();
                for (from, to) in [(998.0, 1002.0), (1002.0, 998.0)] {
                    let (a, b) = (g(from) + 0.12, g(to) + 0.12);
                    let o = Vec3::new(from, a, z);
                    let way = Vec3::new(to, b, z) - o;
                    let l = way.length();
                    let s = m.trace(o, way / l, l, Crowns::Thin);
                    assert!(s.hit.is_none(), "{near} {z} {from}: {:?}", s.hit);
                }
            }
        }
    }

    #[test]
    fn the_map_keeps_its_memory_limit() {
        let p = package();
        let s = shapes(&p);
        let around = Around::new(&s[0], |k| s.iter().find(|s| s.key == k));
        // Every cell something else: the worst there can be in practice is
        // a forest over a village.
        let mut worst = Packer::new(1.0, &flat_corners(0.0));
        for k in 0..CELLS {
            for i in 0..CELLS {
                worst.put(
                    i,
                    k,
                    &Cell {
                        ground: GREY,
                        solids: if i % 3 == 0 {
                            vec![house(5.0 + (i / 3 + k * 42) as f32 * 0.01)]
                        } else {
                            vec![]
                        },
                        crown: Some(CrownCell {
                            lo: 1.0,
                            hi: 9.0,
                            density: 0.3,
                            colour: [i as u8, k as u8, 40],
                        }),
                        ..Cell::default()
                    },
                );
            }
        }
        let worst = worst.finish().bytes();
        let far = around.far().bytes();
        let near = around.near([7, 1]).bytes();
        assert!(
            worst < 340_000 && far < worst && near < worst,
            "{worst} {far} {near}"
        );
        let all = |r: Reach| ((2 * r.far + 1).pow(2) + (2 * r.near + 1).pow(2)) as usize;
        // Even with nothing but such squares.
        assert!(all(Reach::DESKTOP) * worst < DESKTOP_LIMIT);
        assert!(all(Reach::BROWSER) * worst < BROWSER_LIMIT);
        assert!(map(&p, true).bytes() < 83 * worst);
    }

    #[test]
    fn a_map_survives_its_bytes() {
        let m = map(&package(), true);
        let b = m.pack();
        let back = LightMap::unpack(&b).unwrap();
        assert_eq!(m, back);
        assert!(LightMap::unpack(&b[..b.len() / 2]).is_err());
    }

    /// The same tile gives the same map on every platform: heights and
    /// solids to the bit, which this number says (Linux, macOS, Windows,
    /// wasm).
    #[test]
    fn the_map_is_the_same_everywhere() {
        let m = map(&package(), true);
        let mut b = Vec::new();
        for c in m.far.slots.iter().chain(&m.near.slots).flatten() {
            b.extend(c.corners.iter().flat_map(|h| h.to_le_bytes()));
            b.extend(c.solid.iter().flat_map(|h| h.to_le_bytes()));
            for s in &c.solids {
                b.extend(s.lo.to_le_bytes());
                b.extend(s.hi.to_le_bytes());
            }
            b.extend(c.ground.iter().flatten());
        }
        assert_eq!(
            format!("{:016x}", crate::graph::fnv1a(&b)),
            "f1a892fc6a691b71"
        );
    }
}
