use ocw_world::RoadSurface;

use super::*;
use crate::quality::{QualityLevel, QualityPreset};

fn place(region: FloraRegion, class: LandClass, alt_m: f64) -> Place {
    Place {
        region,
        class,
        alt_m,
        broadleaf: 0.4,
        surface: RoadSurface::Asphalt,
        sidewalk: false,
    }
}

fn bit(kind: Kind, plant: GroundPlant, i: u32) -> Bit {
    let p = place(FloraRegion::BlackForest, LandClass::Meadow, 500.0);
    Bit {
        kind,
        pos: Vec3::new(10.0 + 1.7 * i as f32, 3.0, -20.0 + 0.9 * i as f32),
        size: 0.4,
        yaw: 0.7 * i as f32,
        normal: Vec3::Y,
        colour: crate::ground_detail::colour(kind, &p, &SeasonFx::SUMMER, 0.5),
        road: false,
        plant: Some(plant),
        bloom: 0.0,
        ring: [[0.0; 3]; crate::ground_detail::RING],
    }
}

const PAIRS: [(Kind, GroundPlant); 6] = [
    (Kind::Tuft, GroundPlant::GrassTuft),
    (Kind::Stalks, GroundPlant::DryStalks),
    (Kind::Fern, GroundPlant::Fern),
    (Kind::Shrub, GroundPlant::Bilberry),
    (Kind::Shrub, GroundPlant::Heather),
    (Kind::Shrub, GroundPlant::SmallShrub),
];

#[test]
fn every_place_has_its_own_plants() {
    let s = SeasonFx::SUMMER;
    let of = |k, r, c, a| plant_of(k, &place(r, c, a), &s, 0.9);
    use FloraRegion::*;
    use GroundPlant as P;
    use LandClass::{Forest, Meadow};
    assert_eq!(
        of(Kind::Tuft, BlackForest, Meadow, 400.0),
        Some(P::GrassTuft)
    );
    assert_eq!(
        of(Kind::Stalks, Tenerife, Meadow, 400.0),
        Some(P::DryStalks)
    );
    assert_eq!(of(Kind::Fern, BlackForest, Forest, 400.0), Some(P::Fern));
    assert_eq!(
        of(Kind::Shrub, BlackForest, Forest, 900.0),
        Some(P::Bilberry)
    );
    assert_eq!(
        of(Kind::Shrub, BlackForest, Meadow, 900.0),
        Some(P::Heather)
    );
    assert_eq!(
        of(Kind::Shrub, BlackForest, Meadow, 300.0),
        Some(P::SmallShrub)
    );
    assert_eq!(
        of(Kind::Shrub, AlpineRhine, Meadow, 900.0),
        Some(P::SmallShrub)
    );
    assert_eq!(
        of(Kind::Shrub, AlpineRhine, Meadow, 1_700.0),
        Some(P::Heather)
    );
    assert_eq!(
        of(Kind::Shrub, Tenerife, Forest, 1_900.0),
        Some(P::SmallShrub)
    );
    for k in Kind::ALL {
        let plant = matches!(k, Kind::Tuft | Kind::Stalks | Kind::Fern | Kind::Shrub);
        assert_eq!(of(k, BlackForest, Forest, 500.0).is_some(), plant, "{k:?}");
    }
}

#[test]
fn flowers_bloom_in_open_summer_meadows_only() {
    let model = ocw_sky::season::SeasonModel::for_place(47.14, 9.52);
    let flowers = |class, region, day: f64| {
        let d = model.day(day);
        let s = SeasonFx::of(Some(&d), 460.0);
        let p = place(region, class, 460.0);
        (0..2_000)
            .filter(|i| {
                plant_of(Kind::Tuft, &p, &s, *i as f32 / 2_000.0) == Some(GroundPlant::DaisyTuft)
            })
            .count()
    };
    use FloraRegion::{AlpineRhine, Tenerife};
    let june = flowers(LandClass::Meadow, AlpineRhine, 170.0);
    assert!((60..=150).contains(&june), "{june} of 2000 in June");
    assert_eq!(flowers(LandClass::Meadow, AlpineRhine, 20.0), 0, "January");
    assert_eq!(flowers(LandClass::Meadow, AlpineRhine, 300.0), 0, "October");
    assert_eq!(flowers(LandClass::Forest, AlpineRhine, 170.0), 0);
    assert_eq!(flowers(LandClass::Meadow, Tenerife, 170.0), 0);
}

/// Heather blooms in August and September, only its tips, and the simple bit
/// far away has the same mean colour.
#[test]
fn heather_blooms_in_late_summer() {
    let model = ocw_sky::season::SeasonModel::for_place(47.14, 9.52);
    let at = |alt: f64, day: f64| SeasonFx::of(Some(&model.day(day)), alt).heather;
    for alt in [900.0, 1_600.0] {
        assert_eq!(at(alt, 180.0), 0.0, "{alt} m, end of June");
        assert!(at(alt, 240.0) > 0.9, "{alt} m, end of August");
        assert!(at(alt, 258.0) > 0.3, "{alt} m, mid-September");
        assert_eq!(at(alt, 320.0), 0.0, "{alt} m, mid-November");
        assert_eq!(at(alt, 20.0), 0.0, "{alt} m, January");
    }
    let p = place(FloraRegion::AlpineRhine, LandClass::Meadow, 1_600.0);
    let colour = |bloom| {
        let s = SeasonFx {
            heather: bloom,
            ..SeasonFx::SUMMER
        };
        crate::ground_detail::colour(Kind::Shrub, &p, &s, 0.5)
    };
    let (green, full) = (colour(0.0), colour(1.0));
    assert!(
        green[1] > green[0] && full[0] > full[1],
        "{green:?} {full:?}"
    );
    let (leaf, tips) = heather_parts(full, 1.0);
    for i in 0..3 {
        assert!((leaf[i] - green[i]).abs() < 1e-4, "{leaf:?} {green:?}");
        assert!((tips[i] - HEATHER_FLOWER[i]).abs() < 1e-4, "{tips:?}");
    }
    // The files' flowers are the same colour.
    for m in GroundPlant::Heather.models() {
        let petal = m.materials.iter().find(|m| m.name == "petal").unwrap();
        for (file, ours) in petal.color.iter().zip(HEATHER_FLOWER) {
            assert!((file - ours).abs() < 1e-3);
        }
    }
    // Out of bloom they are twigs like the others.
    let (leaf, tips) = heather_parts(green, 0.0);
    assert_eq!(leaf, tips);
}

/// Snow lies on top of a real shrub, its foot stays dark: the drawn mesh has
/// parts on both sides of the shader's heights (its `uv.x`), a small and a
/// big one.
#[test]
fn a_shrubs_foot_stays_out_of_the_snow() {
    let shader = include_str!("../ground_plants.wesl");
    assert!(shader.contains(&format!("const SNOW_FROM_M: f32 = {SNOW_FROM_M:?};")));
    assert!(shader.contains(&format!("const SNOW_FULL_M: f32 = {SNOW_FULL_M:?};")));
    // (The small shrub stands on bare stems.)
    for plant in [GroundPlant::Heather, GroundPlant::Bilberry] {
        for size in [0.3, 0.6] {
            let mut b = bit(Kind::Shrub, plant, 1);
            b.size = size;
            let m = real_mesh(&[b], Vec3::ZERO);
            let share = |f: &dyn Fn(f32) -> bool| {
                m.uvs.iter().filter(|uv| f(uv[0])).count() as f32 / m.uvs.len() as f32
            };
            let half = (SNOW_FROM_M + SNOW_FULL_M) / 2.0;
            let (foot, top) = (share(&|h| h < half), share(&|h| h > half));
            assert!(foot > 0.1, "{plant:?} {size}: {foot} dark");
            assert!(top > 0.15, "{plant:?} {size}: {top} white");
        }
    }
}

/// The mean colour over the triangles' area (its luminance), the area seen
/// from the side and the triangles of a mesh.
fn look(m: &MeshArrays) -> (f32, f32) {
    let (mut area, mut light) = (0.0, 0.0);
    for t in m.indices.chunks(3) {
        let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(m.positions[t[k] as usize]));
        let s = (b - a).cross(c - a).length() / 2.0;
        let l: f32 = t
            .iter()
            .map(|&i| {
                let c = m.colors[i as usize];
                0.21 * c[0] + 0.72 * c[1] + 0.07 * c[2]
            })
            .sum();
        area += s;
        light += s * l / 3.0;
    }
    (light / area, area)
}

/// The change of level must not show: a real plant has the colour of the
/// simple bit (the shrubs, with their dark inside and bark, a little less)
/// and is about as tall and wide.
#[test]
fn a_real_plant_looks_like_its_simple_bit_from_afar() {
    for (kind, plant) in PAIRS {
        let bits: Vec<Bit> = (0..40).map(|i| bit(kind, plant, i)).collect();
        let (simple, _) = crate::ground_detail::meshes(&bits, Vec3::ZERO, false);
        let real = real_mesh(&bits, Vec3::ZERO);
        let (a, b) = (look(&simple).0, look(&real).0);
        let shrub = kind == Kind::Shrub;
        let least = if shrub { 0.7 } else { 0.9 };
        assert!(
            (least..=1.1).contains(&(b / a)),
            "{plant:?}: brightness {b}, the simple bit {a}"
        );
        let size = |m: &MeshArrays| {
            let mut top = 0.0_f32;
            let mut wide = Vec::new();
            for p in &m.positions {
                let foot = bits
                    .iter()
                    .map(|b| Vec2::new(p[0] - b.pos.x, p[2] - b.pos.z).length())
                    .fold(f32::MAX, f32::min);
                wide.push(foot);
                top = top.max(p[1] - 3.0);
            }
            wide.sort_by(f32::total_cmp);
            (top, wide[wide.len() * 9 / 10])
        };
        let ((ts, ws), (tr, wr)) = (size(&simple), size(&real));
        assert!(
            (0.6..=1.5).contains(&(tr / ts)),
            "{plant:?}: {tr} / {ts} m tall"
        );
        assert!(
            (0.5..=2.2).contains(&(wr / ws)),
            "{plant:?}: {wr} / {ws} m wide"
        );
    }
}

#[test]
fn a_real_plant_stands_where_its_bit_does_and_on_the_slope() {
    let n = Vec3::new(-0.4, 1.0, 0.2).normalize();
    for (kind, plant) in PAIRS {
        for i in 0..6 {
            let b = Bit {
                normal: n,
                ..bit(kind, plant, i)
            };
            let origin = Vec3::new(4.0, 1.0, 2.0);
            let m = real_mesh(&[b], origin);
            assert!(!m.indices.is_empty());
            assert_eq!(m.uvs.len(), m.positions.len());
            assert!(m.uvs_b.is_empty());
            assert!(m.colors.iter().all(|c| c[3] == 1.0));
            let mut lowest = f32::MAX;
            for (p, uv) in m.positions.iter().zip(&m.uvs) {
                let p = Vec3::from(*p) + origin - b.pos;
                assert!(p.length() < 2.0 * b.size, "{plant:?}: {p}");
                // The ground at the vertex: the plane through the foot.
                let ground = -(n.x * p.x + n.z * p.z) / n.y;
                assert!((p.y - ground - uv[0]).abs() < 1e-3, "{plant:?}: {p}");
                assert!(uv[0] >= -1e-4);
                // 0: no bark (the picture coordinates stay in the file).
                assert_eq!(uv[1], 0.0);
                lowest = lowest.min(uv[0]);
            }
            assert!(lowest < 0.02, "{plant:?} floats {lowest} m over the ground");
            for t in m.indices.chunks(3) {
                for k in 0..3 {
                    let [a, b] =
                        [t[k], t[(k + 1) % 3]].map(|i| Vec3::from(m.positions[i as usize]));
                    assert!(a.distance(b) < REACH_M);
                }
            }
        }
    }
}

/// The bits keep their distance from the road's edge ([`Kind::band`]); the
/// largest real plant at the nearest place does not reach over the edge
/// line (0.15 m in from the edge) either.
#[test]
fn no_real_plant_leans_over_the_road() {
    for (kind, plant) in PAIRS {
        let size = kind.size().1;
        for i in 0..30 {
            let b = Bit {
                size,
                ..bit(kind, plant, i)
            };
            let reach = real_mesh(&[b], b.pos)
                .positions
                .iter()
                .map(|p| Vec2::new(p[0], p[2]).length())
                .fold(0.0, f32::max);
            let near = kind.band().0;
            assert!(
                reach - near < 0.15,
                "{plant:?}: reaches {reach} m, stands {near} m off the road"
            );
        }
    }
}

/// Only the plants are marked, and without the mark the mesh is the old
/// one: nothing changes where the real plants are off.
#[test]
fn the_mark_is_on_the_plants_alone() {
    let mut bits: Vec<Bit> = PAIRS
        .iter()
        .enumerate()
        .map(|(i, (k, p))| bit(*k, *p, i as u32))
        .collect();
    bits.push(Bit {
        plant: None,
        bloom: 0.0,
        ..bit(Kind::Rock, GroundPlant::Fern, 30)
    });
    let (plain, _) = crate::ground_detail::meshes(&bits, Vec3::ZERO, false);
    let (marked, _) = crate::ground_detail::meshes(&bits, Vec3::ZERO, true);
    assert_eq!(plain.positions, marked.positions);
    assert_eq!(plain.indices, marked.indices);
    // Never in uv.y: that means bark in the trees' material.
    assert_eq!(plain.uvs, marked.uvs);
    assert!(plain.uvs.iter().all(|uv| uv[1] == 0.0));
    assert!(plain.colors.iter().all(|c| c[3] == 1.0));
    let (rock, _) = crate::ground_detail::meshes(&bits[PAIRS.len()..], Vec3::ZERO, true);
    let n = marked.uvs.len() - rock.uvs.len();
    assert!(marked.colors[..n].iter().all(|c| c[3] == MARK));
    assert!(marked.colors[n..].iter().all(|c| c[3] == 1.0));
    // No triangle of a simple bit is longer than the shader assumes.
    for t in marked.indices.chunks(3).filter(|t| (t[0] as usize) < n) {
        for k in 0..3 {
            let [a, b] = [t[k], t[(k + 1) % 3]].map(|i| Vec3::from(marked.positions[i as usize]));
            assert!(a.distance(b) < REACH_M);
        }
    }
}

#[test]
fn the_levels_change_over_the_band() {
    assert_eq!(simple_share(5.0, 15.0), 0.0);
    assert_eq!(simple_share(15.0 - BAND_M, 15.0), 0.0);
    assert!((simple_share(15.0 - BAND_M / 2.0, 15.0) - 0.5).abs() < 1e-6);
    assert_eq!(simple_share(15.0, 15.0), 1.0);
    assert!(within(15.0 + CHUNK_REACH_M, 15.0) && !within(40.0, 15.0) && !within(0.0, 0.0));
}

#[test]
fn only_the_desktops_high_and_medium_have_real_plants() {
    let s = GroundPlants::default();
    let r = |l| s.range(&QualityPreset::of(l));
    assert_eq!(r(QualityLevel::High), 15.0);
    assert_eq!(r(QualityLevel::Medium), 12.0);
    for l in [
        QualityLevel::Low,
        QualityLevel::Vr,
        QualityLevel::Quest1,
        QualityLevel::Headset,
    ] {
        assert_eq!(r(l), 0.0, "{l:?}");
    }
    for l in [QualityLevel::High, QualityLevel::Medium] {
        assert_eq!(
            crate::quality::ground_plants_on(&QualityPreset::of(l), true),
            0.0,
            "the browser"
        );
    }
    let off = GroundPlants {
        forced: Some(false),
        ..default()
    };
    assert_eq!(off.range(&QualityPreset::of(QualityLevel::High)), 0.0);
}

/// The shader's copies are the tree shader's functions word for word, and
/// every function it calls is declared, imported or built in (a call without
/// its declaration leaves the ground detail undrawn, seen only on a GPU).
#[test]
fn the_shader_copies_the_tree_shader_and_declares_what_it_calls() {
    let own = include_str!("../ground_plants.wesl");
    let trees = include_str!("../see_through.wesl");
    let body = |src: &str, name: &str| -> String {
        let from = src
            .find(&format!("fn {name}("))
            .unwrap_or_else(|| panic!("{name}"));
        let end = from + src[from..].find("\n}").unwrap();
        src[from..end].to_owned()
    };
    for f in ["see_through_keep", "sway_offset"] {
        assert_eq!(body(own, f), body(trees, f), "{f}");
    }
    const BUILT_IN: [&str; 21] = [
        "if",
        "clamp",
        "max",
        "min",
        "distance",
        "length",
        "dot",
        "sin",
        "floor",
        "mix",
        "normalize",
        "smoothstep",
        "uniform",
        "location",
        "builtin",
        "group",
        "binding",
        "vec2",
        "vec3",
        "vec4",
        "array",
    ];
    let code: String = own
        .lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    let mut called = 0;
    for (at, _) in code.match_indices('(') {
        let head = &code[..at];
        let start = head
            .rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .map_or(0, |i| i + 1);
        let name = &head[start..];
        if name.is_empty() || head[..start].ends_with("::") || BUILT_IN.contains(&name) {
            continue;
        }
        called += 1;
        let imported = code
            .split(';')
            .any(|s| s.trim_start().starts_with("import") && s.contains(name));
        assert!(
            code.contains(&format!("fn {name}(")) || imported,
            "`{name}` is not declared"
        );
    }
    assert!(called > 5, "{called} calls");
}

/// The start compiles the pipelines of the simple bits and of the real
/// plants (`warmup::SPECIMENS`): the specimens have their vertex layouts.
#[test]
fn the_warm_up_specimens_have_the_plants_layouts() {
    let layout = |m: &Mesh| {
        m.attributes()
            .map(|(a, _)| (a.id, a.format))
            .collect::<Vec<_>>()
    };
    let specimen = |name: &str| {
        let s = crate::warmup::SPECIMENS.iter().find(|s| s.name == name);
        layout(&crate::warmup::specimen_mesh(s.expect(name)))
    };
    let bits: Vec<Bit> = PAIRS
        .iter()
        .enumerate()
        .map(|(i, (k, p))| bit(*k, *p, i as u32))
        .collect();
    let (simple, _) = crate::ground_detail::meshes(&bits, Vec3::ZERO, true);
    assert_eq!(layout(&simple.mesh()), specimen("ground plants, simple"));
    let real = real_mesh(&bits, Vec3::ZERO).mesh();
    assert_eq!(layout(&real), specimen("ground plants"));
}
