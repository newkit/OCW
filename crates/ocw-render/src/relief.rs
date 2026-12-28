//! Which way a relief goes (spec 4.6 *Which way a relief goes*): the twins of
//! `maps.wesl` and of what every surface's shader does with it, lit by a sun
//! from the left and from above. A bump must be bright on that side, on
//! whatever it lies and however the camera is held: walls and roads were lit
//! from the wrong side until 2026-12-24.

use bevy::math::{Mat2, Vec2, Vec3, Vec4};

/// `maps::lean` of a normal's x (right) and y (up the picture).
fn lean(right: f32, up: f32) -> Vec2 {
    Vec2::new(right, -up)
}

/// `maps::along`.
fn along(n: Vec3, dp1: Vec3, dp2: Vec3, duv1: Vec2, duv2: Vec2) -> [Vec3; 2] {
    let a = dp2.cross(n);
    let b = n.cross(dp1);
    let t = a * duv1.x + b * duv2.x;
    let s = a * duv1.y + b * duv2.y;
    let most = t.length_squared().max(s.length_squared()).max(1e-20);
    let det = dp1.dot(a);
    let side = if det == 0.0 { 0.0 } else { det.signum() };
    let k = side / most.sqrt();
    [t * k, s * k]
}

/// `terrain_shadow::faces_sun`: how much of the sun's light the relief on a
/// face may take.
fn faces_sun(face: Vec3, to_sun: Vec3) -> f32 {
    let t = (face.dot(to_sun) / FACES_SUN).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

const FACES_SUN: f32 = 0.06;

/// Round domes, one to a picture: the height and the normal (right, up).
fn dome(place: Vec2) -> (f32, Vec2) {
    let d = place - place.floor() - 0.5;
    let q = d / 0.45;
    let h = (1.0 - q.length_squared()).max(0.0);
    if h == 0.0 {
        return (0.0, Vec2::ZERO);
    }
    // (`d.y` runs down the picture.)
    (h, Vec2::new(q.x, -q.y) * 0.7)
}

/// A pixel of a surface: its place, its normal and the steps to the next
/// pixels to the right and down.
struct Pixel {
    p: Vec3,
    n: Vec3,
    dp1: Vec3,
    dp2: Vec3,
}

/// A surface as its shader draws it.
struct Surface {
    name: &'static str,
    /// Where the camera looks from.
    n: Vec3,
    /// Where on the picture (v down) a place is.
    place: Box<dyn Fn(Vec3) -> Vec2>,
    /// The normal the shader gives a pixel.
    shade: Box<dyn Fn(&Pixel) -> Vec3>,
}

fn surface(
    name: &'static str,
    n: Vec3,
    place: impl Fn(Vec3) -> Vec2 + 'static,
    shade: impl Fn(&Pixel) -> Vec3 + 'static,
) -> Surface {
    Surface {
        name,
        n: n.normalize(),
        place: Box::new(place),
        shade: Box::new(shade),
    }
}

/// The relief at a place of a picture, as the shaders read it.
fn read(place: Vec2) -> Vec2 {
    let n = dome(place).1;
    lean(n.x, n.y)
}

/// A picture laid on by coordinates `uv` of the place: sampled at `uv * k`,
/// `side` -1 where the shader mirrors the picture (`structure::lay`).
fn by_uv(name: &'static str, n: Vec3, uv: fn(Vec3) -> Vec2, k: Vec2, side: Vec2) -> Surface {
    surface(
        name,
        n,
        move |p| uv(p) * k * side,
        move |x| {
            let (g1, g2) = (uv(x.p + x.dp1) - uv(x.p), uv(x.p + x.dp2) - uv(x.p));
            let l = read(uv(x.p) * k * side) * side;
            let [t, b] = along(x.n, x.dp1, x.dp2, g1 * k, g2 * k);
            (x.n + t * l.x + b * l.y).normalize()
        },
    )
}

fn rot(v: Vec2) -> Vec2 {
    Vec2::new(0.8 * v.x - 0.6 * v.y, 0.6 * v.x + 0.8 * v.y)
}

fn rot_back(v: Vec2) -> Vec2 {
    Vec2::new(0.8 * v.x + 0.6 * v.y, -0.6 * v.x + 0.8 * v.y)
}

fn wall_uv(p: Vec3) -> Vec2 {
    // Along cross(normal, up) of the wall below, and up it.
    Vec2::new(p.dot(WALL.normalize().cross(Vec3::Y)), p.y)
}

const WALL: Vec3 = Vec3::new(0.3, 0.0, 1.0);
const ROOF: Vec3 = Vec3::new(0.0, 0.8, 0.6);
const UP_ONLY: Vec2 = Vec2::new(1.0, -1.0);

/// Every kind of surface with a relief.
fn surfaces() -> Vec<Surface> {
    let mut out = vec![
        // building.wesl: v up the wall or the slope.
        by_uv("wall", WALL, wall_uv, UP_ONLY / 2.0, Vec2::ONE),
        by_uv(
            "roof",
            ROOF,
            |p| Vec2::new(p.x, p.dot(ROOF.cross(Vec3::X))),
            UP_ONLY / 2.5,
            Vec2::ONE,
        ),
        by_uv(
            "bridge, mirrored panel",
            WALL,
            wall_uv,
            UP_ONLY / 3.0,
            Vec2::new(-1.0, 1.0),
        ),
        by_uv(
            "bridge, turned beam",
            WALL,
            wall_uv,
            UP_ONLY / 3.0,
            Vec2::new(1.0, -1.0),
        ),
        // road.wesl: u across, v along, in metres, not turned.
        by_uv(
            "road",
            Vec3::Y,
            |p| Vec2::new(p.x, p.z),
            Vec2::splat(0.4),
            Vec2::ONE,
        ),
        by_uv(
            "road the other way round",
            Vec3::new(0.1, 1.0, 0.0),
            |p| Vec2::new(p.z, p.x),
            Vec2::splat(0.4),
            Vec2::ONE,
        ),
        // (A retaining wall is the road's: v up it.)
        by_uv("retaining wall", WALL, wall_uv, Vec2::splat(0.8), Vec2::ONE),
        // see_through.wesl: round the trunk (its axis 2 m behind the bark
        // looked at) and up it.
        by_uv(
            "bark",
            Vec3::Z,
            |p| Vec2::new(p.x.atan2(p.z + 2.0) * 2.0, p.y),
            UP_ONLY / 1.5,
            Vec2::ONE,
        ),
    ];
    // ground.wesl: the detail and the turned macro picture from above.
    out.push(surface(
        "ground",
        Vec3::new(0.1, 1.0, 0.1),
        |p| Vec2::new(p.x, p.z) / 3.0,
        |x| {
            let l = read(Vec2::new(x.p.x, x.p.z) / 3.0);
            (x.n + Vec3::new(l.x, 0.0, l.y)).normalize()
        },
    ));
    let macro_place = |p: Vec3| rot(Vec2::new(p.x, p.z)) / 14.0 + Vec2::new(0.37, 0.71);
    out.push(surface(
        "ground, far picture",
        Vec3::Y,
        macro_place,
        move |x| {
            let l = rot_back(read(macro_place(x.p)));
            (x.n + Vec3::new(l.x, 0.0, l.y)).normalize()
        },
    ));
    // Cliffs from the side, as seen from either.
    for s in [1.0, -1.0] {
        let zy = |p: Vec3| Vec2::new(p.z, -p.y) / 3.0;
        out.push(surface("cliff along z", Vec3::X * s, zy, move |x| {
            let l = read(zy(x.p));
            (x.n + Vec3::new(0.0, -l.y, l.x)).normalize()
        }));
        let xy = |p: Vec3| Vec2::new(p.x, -p.y) / 3.0;
        out.push(surface("cliff along x", Vec3::Z * s, xy, move |x| {
            let l = read(xy(x.p));
            (x.n + Vec3::new(l.x, -l.y, 0.0)).normalize()
        }));
        // building.wesl, joinery.wesl: the leaf of a shutter or a door, the
        // hinge left or right.
        let scale = Vec2::new(s, -1.0) / 0.9;
        out.push(surface(
            "shutter",
            WALL,
            move |p| wall_uv(p) * scale,
            move |x| {
                let l = read(wall_uv(x.p) * scale) * scale.signum();
                (x.n + Vec3::new(-x.n.z * l.x, l.y, x.n.x * l.x)).normalize()
            },
        ));
        // gear.wesl: three planes in the part's own coordinates, v up.
        out.push(gear("gear along z", Vec3::X * s, 0));
        out.push(gear("gear from above", Vec3::Y * s, 1));
        out.push(gear("gear along x", Vec3::Z * s, 2));
    }
    // The patterns lean right and up: a palm's leaflets by their own
    // coordinates (v up), a crown's by the plane nearest to it.
    let pattern = |place: Vec2| dome(place * UP_ONLY).1;
    let frond = |p: Vec3| Vec2::new(p.x, -p.z);
    out.push(surface(
        "palm frond",
        Vec3::Y,
        move |p| frond(p) * UP_ONLY,
        move |x| {
            let xy = pattern(frond(x.p));
            let (g1, g2) = (
                frond(x.p + x.dp1) - frond(x.p),
                frond(x.p + x.dp2) - frond(x.p),
            );
            let [t, b] = along(x.n, x.dp1, x.dp2, g1, g2);
            (x.n + t * xy.x + b * xy.y).normalize()
        },
    ));
    for n in [Vec3::new(1.0, 0.1, 0.2), Vec3::new(-0.6, 0.7, 0.4)] {
        let (right, up) = crate::crowns::plane(n.normalize(), Vec2::ZERO);
        let at = move |p: Vec3| Vec2::new(p.dot(right), p.dot(up)) / 2.4;
        out.push(surface(
            "crown",
            n,
            move |p| at(p) * UP_ONLY,
            move |x| {
                let xy = pattern(at(x.p));
                (x.n + right * xy.x + up * xy.y).normalize()
            },
        ));
    }
    out
}

/// `gear.wesl`'s `triplanar` on one of its planes, and its `bump`.
fn gear(name: &'static str, n: Vec3, plane: usize) -> Surface {
    let uv = move |p: Vec3| match plane {
        0 => Vec2::new(p.z, p.y),
        1 => Vec2::new(p.x, p.z),
        _ => Vec2::new(p.x, p.y),
    };
    surface(name, n, uv, move |x| {
        let l = read(uv(x.p));
        let g = match plane {
            0 => Vec3::new(0.0, l.y, l.x),
            1 => Vec3::new(l.x, 0.0, l.y),
            _ => Vec3::new(l.x, l.y, 0.0),
        };
        let (dhx, dhy) = (-g.dot(x.dp1), -g.dot(x.dp2));
        let (r1, r2) = (x.dp2.cross(x.n), x.n.cross(x.dp1));
        let det = x.dp1.dot(r1);
        (x.n * det.abs() - (r1 * dhx + r2 * dhy) * det.signum()).normalize()
    })
}

/// How much brighter the sun from `sun` (a direction on the screen, x right,
/// y up) makes the sides of the domes that face it than the others.
fn lit(s: &Surface, roll: f32, mirrored: bool, sun: Vec2) -> f32 {
    // The camera looks straight at the surface, turned by `roll`.
    let any = if s.n.y.abs() < 0.9 {
        Vec3::Y
    } else {
        Vec3::NEG_Z
    };
    let r0 = any.cross(s.n).normalize();
    let u0 = s.n.cross(r0);
    let (sin, cos) = roll.sin_cos();
    let mut right = r0 * cos + u0 * sin;
    let up = u0 * cos - r0 * sin;
    if mirrored {
        right = -right;
    }
    let toward = right * sun.x + up * sun.y;
    let light = (toward + s.n * 0.6).normalize();
    let (mut bright, mut dark) = ((0.0, 0.0), (0.0, 0.0));
    // Two repeats of the picture across, whatever its size on the surface.
    let repeat = 0.01 / ((s.place)(right * 0.01) - (s.place)(Vec3::ZERO)).length();
    let step = 0.002 * repeat;
    for j in 0..60 {
        for i in 0..60 {
            let at = |k: i32| (k as f32 / 30.0 - 1.0) * repeat;
            let p = right * at(i) + up * at(j);
            let h = |p: Vec3| dome((s.place)(p)).0;
            if h(p) < 0.05 {
                continue;
            }
            // Which way the dome rises: away from the sun on its sunny side.
            let rise = (h(p + toward * step) - h(p - toward * step)) / 0.004;
            let x = Pixel {
                p,
                n: s.n,
                dp1: right * step,
                dp2: up * -step,
            };
            let b = (s.shade)(&x).dot(light).max(0.0);
            let into = if rise < -0.4 {
                &mut bright
            } else if rise > 0.4 {
                &mut dark
            } else {
                continue;
            };
            *into = (into.0 + b, into.1 + 1.0);
        }
    }
    assert!(bright.1 > 50.0 && dark.1 > 50.0, "{}: no domes", s.name);
    bright.0 / bright.1 - dark.0 / dark.1
}

/// The sun from the left lights a bump's left side, from above its upper
/// side: on every surface, however the camera is turned, in a mirror too.
#[test]
fn a_bump_is_bright_on_the_suns_side_on_every_surface() {
    for s in surfaces() {
        for roll in [0.0, 0.7, 2.5, 4.4] {
            for mirrored in [false, true] {
                for (from, sun) in [("left", Vec2::NEG_X), ("above", Vec2::Y)] {
                    let k = lit(&s, roll, mirrored, sun);
                    assert!(
                        k > 0.2,
                        "{}, sun from {from}, turned {roll}, mirrored {mirrored}: {k}",
                        s.name
                    );
                }
            }
        }
    }
}

/// The walls' frame as it was until 2026-12-24 (dpdy taken for a step up the
/// screen) fails that test: a bump looked like a dent.
#[test]
fn the_old_frame_showed_dents() {
    let old = surface(
        "wall before",
        WALL,
        |p| wall_uv(p) * UP_ONLY,
        |x| {
            let (g1, g2) = (
                wall_uv(x.p + x.dp1) - wall_uv(x.p),
                wall_uv(x.p + x.dp2) - wall_uv(x.p),
            );
            let (a, b) = (x.dp2.cross(x.n), x.n.cross(x.dp1));
            let nt = dome(wall_uv(x.p) * UP_ONLY).1;
            let (t, s) = (a * g1.x + b * g2.x, a * g1.y + b * g2.y);
            let k = 1.0 / t.length().max(s.length());
            (x.n + (t * nt.x + s * nt.y) * k).normalize()
        },
    );
    assert!(lit(&old, 0.0, false, Vec2::NEG_X) < -0.2);
    assert!(lit(&old, 0.0, false, Vec2::Y) < -0.2);
}

/// The road's own shapes stand in the same frame (u across, v along): the
/// side of a loose stone leans outwards, of a hole and of a rut inwards, and
/// the bottom of a hole is seen shifted away from the eye.
#[test]
fn the_roads_holes_are_hollow_and_its_stones_are_not() {
    let src = include_str!("road.wesl");
    for line in [
        "return vec4<f32>(cover, unit(hash2(i + 631, j + 7)), d * 0.8 * min(q, 1.0));",
        "let ns = normalize(geo_n + T * st.z + B * st.w);",
        "out.tilt = -normalize(dd + vec2<f32>(1e-5, 0.0)) * (0.4 + 6.0 * depth) * wall;",
        "let nh = normalize(geo_n + T * hole.tilt.x + B * hole.tilt.y);",
        "let vt = vec3<f32>(dot(V, T), dot(V, B), dot(V, geo_n));",
        "var off = vt.xy / max(vt.z, 0.12) * depth;",
        "let ds = dd - off;",
        "let tilt = loose.y * 0.6 * (2.0 * d * g) * sign(u);",
        "N = normalize(N - T * tilt);",
    ] {
        assert!(src.contains(line), "{line}");
    }
    // A rut at 0.8 m, 0.28 m wide: right of its middle the ground rises to
    // the right, so it leans to the left.
    let depth = |u: f32| -(-((u.abs() - 0.8) / 0.28).powi(2)).exp();
    for u in [-1.1f32, -0.9, -0.7, -0.5, 0.5, 0.7, 0.9, 1.1] {
        let d = (u.abs() - 0.8) / 0.28;
        let tilt = 2.0 * d * (-d * d).exp() * u.signum();
        let rise = (depth(u + 1e-3) - depth(u - 1e-3)) / 2e-3;
        assert!(-tilt * rise < 0.0, "{u}");
    }
    // A view from the left (over a road whose u grows to the right) sees the
    // bottom of a hole further right.
    let [t, _] = along(Vec3::Y, Vec3::X, Vec3::Z, Vec2::X, Vec2::Y);
    let v = Vec3::new(-1.0, 1.0, 0.0).normalize();
    let off = v.dot(t) / v.y * 0.05;
    assert!((off + 0.05).abs() < 1e-6);
}

/// The slow bulges of the crowns (`crown.wesl`'s `clump`): the bright places
/// stand out, so their sides lean away from them.
#[test]
fn a_crowns_bright_places_are_bulges() {
    let src = include_str!("crown.wesl");
    assert!(src.contains("vec4<f32>(vec3<f32>(-CLUMP_TILT), CLUMP_LIGHT)"));
    assert!(src.contains("out += vec4<f32>(w * d - 8.0 * h * x[i], w * h) * w * w * w;"));
    // One corner of `waves`: xyz is the slope of w.
    let d = Vec3::new(0.3, -0.7, 0.5);
    let wave = |x: Vec3| {
        let w = (0.5 - x.length_squared()).max(0.0);
        let h = d.dot(x);
        let k = w * w * w;
        Vec4::from(((w * d - 8.0 * h * x) * k, w * h * k))
    };
    let x = Vec3::new(0.2, 0.1, -0.3);
    for a in [Vec3::X, Vec3::Y, Vec3::Z] {
        let rise = (wave(x + a * 1e-2).w - wave(x - a * 1e-2).w) / 2e-2;
        assert!((rise - wave(x).truncate().dot(a)).abs() < 1e-3);
    }
}

/// The shaders have one place that knows which way green goes and one that
/// knows which way dpdy goes, and every surface goes through them with the
/// gradients it reads its picture with.
#[test]
fn every_shader_goes_through_the_one_convention() {
    let maps = include_str!("maps.wesl");
    for line in [
        "return normal_xy(s) * vec2<f32>(1.0, -1.0);",
        "let a = cross(dp2, n);",
        "let b = cross(n, dp1);",
        "let t = a * duv1.x + b * duv2.x;",
        "let s = a * duv1.y + b * duv2.y;",
        "let k = sign(dot(dp1, a)) * inverseSqrt(",
        "return mat2x3<f32>(t * k, s * k);",
    ] {
        assert!(maps.contains(line), "{line}");
    }
    let building = include_str!("building.wesl");
    let road = include_str!("road.wesl");
    let ground = include_str!("ground.wesl");
    let trees = include_str!("see_through.wesl");
    let gear = include_str!("gear.wesl");
    for (src, line) in [
        (
            building,
            "textureSampleGrad(normal_array, array_sampler, uv, i32(layer), g1, g2)",
        ),
        (building, "maps::along(n, dp1, dp2, g1, g2) * nt"),
        (building, "nt = nt * laid.side *"),
        (building, "let l = nt * sign(leaf.scale);"),
        (building, "vec3<f32>(-wall_n.z * l.x, l.y, wall_n.x * l.x)"),
        (
            road,
            "let strip = maps::along(geo_n, dp1, dp2, duv1, duv2);",
        ),
        (road, "let uv = in.uv / s;"),
        (road, "look.mode.w * (strip * nt)"),
        (ground, "let n2 = rot_back(maps::lean("),
        (
            ground,
            "vec3<f32>(0.0, -sx.n.y, sx.n.x) * b.x + vec3<f32>(sz.n.x, -sz.n.y, 0.0) * b.z",
        ),
        (ground, "vec3<f32>(n.x, 0.0, n.y) + tri_n"),
        (trees, "maps::along(n, dp1, dp2, duv1 * flip, duv2 * flip)"),
        (trees, "maps::along(n, dp1, dp2, duv1, duv2) * xy"),
        (trees, "let lean = spot.right * xy.x + spot.up * xy.y"),
        (
            gear,
            "vec3<f32>(0.0, nx.y, nx.x) * w.x + vec3<f32>(ny.x, 0.0, ny.y) * w.y",
        ),
        (gear, "let g = sign(det) * (dhx * r1 + dhy * r2);"),
    ] {
        assert!(src.contains(line), "{line}");
    }
    // Nobody else builds a frame or decodes a normal map.
    for src in [
        building,
        road,
        ground,
        trees,
        gear,
        include_str!("bark.wesl"),
    ] {
        assert!(!src.contains("normal_xy") && !src.contains("dp2perp"));
    }
    // The macro picture's turn and back.
    let m = Mat2::from_cols(rot(Vec2::X), rot(Vec2::Y));
    assert!((m.transpose() * Vec2::new(0.3, 0.7) - rot_back(Vec2::new(0.3, 0.7))).length() < 1e-6);
}

/// A wall in its own shade has no sunlit stones, however steep its relief:
/// the walls of an underpass were full of white dots (Ordino, 2026-12-28).
/// A sunlit wall keeps all of its relief.
#[test]
fn no_stone_on_a_shaded_wall_is_in_the_sun() {
    let lit = |face: Vec3, sun: Vec3| {
        let side = face.cross(Vec3::Y);
        let mut most = 0.0f32;
        for i in 0..64 {
            let t = i as f32 / 64.0 * std::f32::consts::TAU;
            let n = (face + (side * t.cos() + Vec3::Y * t.sin()) * 0.9).normalize();
            most = most.max(n.dot(sun).max(0.0) * faces_sun(face, sun));
        }
        most
    };
    let face = Vec3::Z;
    for (z, y) in [(-0.01, 0.8), (-0.3, 0.6), (-0.6, 0.7), (0.0, 1.0)] {
        assert_eq!(lit(face, Vec3::new(0.3, y, z).normalize()), 0.0, "{y} {z}");
    }
    let sun = Vec3::new(0.3, 0.7, 0.3).normalize();
    assert!(lit(face, sun) > face.dot(sun) && faces_sun(face, sun) == 1.0);
    // The shaders do the same, with shadow maps and without.
    let light = include_str!("terrain_shadow.wesl");
    for line in [
        format!("const FACES_SUN: f32 = {FACES_SUN:.2};"),
        "smoothstep(0.0, FACES_SUN, dot(surface, to_sun))".into(),
        "var sun = v * input.directional_shadow_factor;".into(),
        "sun = v * mix(cascade, 1.0, fade) * input.directional_shadow_factor;".into(),
    ] {
        assert!(light.contains(&line), "{line}");
    }
    let walls = include_str!("building.wesl");
    assert!(walls.contains(
        "pbr_input.directional_shadow_factor = terrain_shadow::faces_sun(normalize(in.world_normal));"
    ));
}
