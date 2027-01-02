use super::*;
use crate::bark::{BarkLayers, BarkPictures, decode, sync_bark};
use crate::close_plants::{close_model, draw_close, has_close};
use crate::console::ConsoleState;
use crate::flora::{Detail, PlantAt, PlantLook, generate, plant};
use crate::package::MeshArrays;
use crate::quality::{CROWN_FADE_M, CROWN_FADE_PHONE_M, QualityLevel};
use crate::see_through::SeeThroughMaterial;

const AT: PlantAt = PlantAt {
    base: Vec3::new(40.0, 7.0, -12.0),
    scale: 1.2,
    turn: 0.7,
    shade: 0.4,
    hue: 0.6,
    pick: 0.3,
};
const BARE: PlantLook = PlantLook {
    leaves: 0.0,
    ..PlantLook::SUMMER
};

fn drawn(sp: Species, look: &PlantLook, detail: Detail) -> MeshArrays {
    let mut m = MeshArrays::default();
    plant(&mut m, sp, &AT, look, detail);
    m
}

/// The patterns a mesh's vertices carry.
fn patterns(m: &MeshArrays) -> Vec<usize> {
    let mut v: Vec<usize> = (m.uvs.iter())
        .filter_map(|uv| decode(uv[1]).map(|c| c.0))
        .filter(|l| *l >= FIRST_LAYER)
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Every species has its pattern or a reason, and wears it near, far and in
/// its close model; the exported models carry none, bare twigs neither.
#[test]
fn every_species_wears_its_pattern_or_says_why_not() {
    for sp in Species::ALL {
        let own = match layer_of(sp) {
            Ok(l) => vec![l],
            Err(why) => {
                assert!(why.len() > 10, "{sp:?}");
                vec![]
            }
        };
        for detail in [Detail::Near, Detail::Far] {
            let m = drawn(sp, &PlantLook::SUMMER, detail);
            assert_eq!(patterns(&m), own, "{sp:?} {detail:?}");
            let mut file = MeshArrays::default();
            generate(&mut file, sp, &AT, &PlantLook::SUMMER, detail);
            assert!(file.uvs.iter().all(|uv| uv[1] == 0.0), "{sp:?}");
            let evergreen = crate::flora::leaf_type(sp) == ocw_sky::season::LeafType::Evergreen;
            let bare = patterns(&drawn(sp, &BARE, detail));
            if !evergreen {
                assert_eq!(bare, [] as [usize; 0], "{sp:?} bare");
            }
        }
        if has_close(sp) {
            let model = close_model(sp, AT.pick).unwrap();
            let mut m = MeshArrays::default();
            assert!(draw_close(&mut m, &model, sp, &AT, &PlantLook::SUMMER));
            assert_eq!(patterns(&m), own, "{sp:?} close");
        }
    }
    assert_eq!(layer_of(Species::Beech), Ok(LEAF));
    assert_eq!(layer_of(Species::NorwaySpruce), Ok(NEEDLE));
    assert_eq!(layer_of(Species::DatePalm), Ok(PALM));
}

/// The pattern is on the crown only and all over it: what is as green as it.
#[test]
fn the_pattern_lies_on_the_crown_and_not_on_the_wood() {
    for sp in [Species::Beech, Species::NorwaySpruce, Species::ScotsPine] {
        for detail in [Detail::Near, Detail::Far] {
            let m = drawn(sp, &PlantLook::SUMMER, detail);
            for (c, uv) in m.colors.iter().zip(&m.uvs) {
                let crown = decode(uv[1]).is_some_and(|c| c.0 >= FIRST_LAYER);
                assert_eq!(crown, c[1] > c[0], "{sp:?} {detail:?}: {c:?}");
            }
        }
    }
}

/// Read the same constants as the two vertex and fragment stages.
fn shader_number(source: &str, name: &str) -> f32 {
    let prefix = format!("const {name}: f32 = ");
    source
        .lines()
        .find_map(|s| s.strip_prefix(&prefix))
        .unwrap()
        .trim_end_matches(';')
        .parse()
        .unwrap()
}

/// The distance along the trunk shares a varying with the layer.
/// Across a whole projected triangle the layer must stay constant.
#[test]
fn the_bough_height_stays_in_the_needle_layer() {
    let crown = include_str!("../crown.wesl");
    let unit = shader_number(crown, "HEIGHT_UNIT");
    let limit = shader_number(crown, "HEIGHT_LIMIT");
    let spread = shader_number(include_str!("../bark.wesl"), "SPREAD");
    assert!(unit > 0. && limit > 0. && limit + 0.5 < spread);
    let mut samples = 0;
    for sp in Species::ALL {
        if layer_of(sp) != Ok(NEEDLE) {
            continue;
        }
        for detail in [Detail::Near, Detail::Far] {
            let tree = drawn(sp, &PlantLook::SUMMER, detail);
            for [h, code] in tree.uvs {
                let Some((NEEDLE, around, _)) = decode(code) else {
                    continue;
                };
                assert_eq!(around, 0.);
                let slot = (NEEDLE + 1) as f32;
                let x = slot * spread + (h / unit).clamp(0., limit);
                assert_eq!(((x + 0.5) / spread).floor(), slot);
                assert!(((x - slot * spread) * unit - h.max(0.)).abs() < 0.0001);
                samples += 1;
            }
        }
    }
    assert!(samples > 0);
}

/// Exercise actual vertex colours on both sides of the LOD switch,
/// including a spring blossom and an autumn tree.
#[test]
fn the_green_foliage_band_leaves_blossoms_and_autumn_copper_alone() {
    let threshold = |name| shader_number(include_str!("../crown.wesl"), name);
    let (low, high) = (threshold("GREEN_MIN"), threshold("GREEN_FULL"));
    assert!(low > 0.0 && low < high);
    let flowers = PlantLook {
        bloom: 1.0,
        ..PlantLook::SUMMER
    };
    let copper = PlantLook {
        autumn: 1.0,
        ..PlantLook::SUMMER
    };
    for detail in [Detail::Near, Detail::Far] {
        let peak = |sp, look| {
            let m = drawn(sp, look, detail);
            m.colors
                .iter()
                .zip(&m.uvs)
                .filter(|(_, uv)| decode(uv[1]).is_some_and(|c| matches!(c.0, LEAF | NEEDLE)))
                .map(|(c, _)| c[1] - c[0].max(c[2]))
                .reduce(f32::max)
                .expect("a crown")
        };
        assert!(peak(Species::Beech, &PlantLook::SUMMER) >= high);
        assert!(peak(Species::NorwaySpruce, &PlantLook::SUMMER) > low);
        assert!(peak(Species::FruitTree, &flowers) < low);
        assert!(peak(Species::Beech, &copper) < low);
    }
}

/// The sizes the meshes and the shader take are the library's, and leaves
/// are leaves: a picture is about as wide as a few sprays.
#[test]
fn the_sizes_are_the_librarys() {
    let m = ocw_assets::materials::MaterialManifest::shipped().unwrap();
    for (id, size) in CROWN_IDS.into_iter().zip(SIZES_M) {
        let x = m.get(id).expect(id);
        assert_eq!(x.size_m, size, "{id}");
        for c in x.mean.unwrap() {
            assert!((c / PATTERN_LIGHT - 1.0).abs() < 0.01, "{id}: the mean");
        }
    }
}

/// `crown.wesl` counts as this file does.
#[test]
fn the_shader_has_the_same_numbers() {
    let src = include_str!("../crown.wesl");
    let number = |name: &str| -> f32 {
        let line = src
            .lines()
            .find(|l| l.starts_with(&format!("const {name}:")))
            .unwrap_or_else(|| panic!("{name}"));
        let v = line.split('=').nth(1).unwrap().trim();
        v.trim_end_matches(';')
            .trim_end_matches('u')
            .parse()
            .unwrap()
    };
    assert_eq!(number("LEAF") as usize, LEAF + 1);
    assert_eq!(number("PALM") as usize, PALM + 1);
    assert_eq!(NEEDLE, LEAF + 1);
    assert_eq!(number("LOOK") as usize, LOOK);
    assert!((number("SECTOR") - SECTOR).abs() < 1e-6);
    assert_eq!(number("RAGGED"), RAGGED);
    // A piece is smaller than a picture: its repeat is never seen whole.
    assert!(number("PIECE_M") < SIZES_M[0]);
    const { assert!(LOOK < 16) };
}

/// Whatever way a crown's side faces and however its borders stray, the
/// picture lies upright on it and is stretched by less than half.
#[test]
fn nothing_is_stretched() {
    let mut worst = 1.0f32;
    for i in 0..4000 {
        // Even over the sphere.
        let y = 1.0 - 2.0 * (i as f32 + 0.5) / 4000.0;
        let a = i as f32 * 2.399_963;
        let r = (1.0 - y * y).sqrt();
        let n = Vec3::new(r * a.cos(), y, r * a.sin());
        for s in [(-1.0, -1.0), (0.0, 0.0), (1.0, -1.0), (1.0, 1.0)] {
            let (right, up) = plane(n, Vec2::from(s));
            assert!(right.dot(up).abs() < 1e-5 && (up.length() - 1.0).abs() < 1e-5);
            assert_eq!(right.y, 0.0);
            assert!(up.y > -1e-6, "leaves hang down");
            let out = right.cross(up);
            let k = out.dot(n);
            assert!(k > 0.0, "seen from outside, not mirrored");
            worst = worst.max(1.0 / k);
        }
    }
    println!("stretched by at most {worst}");
    assert!(worst < MOST_STRETCH, "{worst}");
}

/// On a palm's frond the pattern has its real size (scaled with the palm),
/// the rib in the middle, on the basic and the far model.
#[test]
fn a_fronds_leaflets_have_their_size() {
    for sp in [Species::DatePalm, Species::SlenderPalm] {
        for detail in [Detail::Near, Detail::Far] {
            let m = drawn(sp, &PlantLook::SUMMER, detail);
            let size = SIZES_M[PALM - FIRST_LAYER] * AT.scale;
            let mut seen = 0;
            for t in m.indices.chunks(3) {
                let v = [0, 1, 2].map(|k| decode(m.uvs[t[k] as usize][1]));
                let [Some(a), Some(b), Some(c)] = v else {
                    assert!(v.iter().all(Option::is_none));
                    continue;
                };
                if a.0 != PALM {
                    continue;
                }
                let p = [0, 1, 2].map(|k| Vec3::from(m.positions[t[k] as usize]));
                for (i, j, x, y) in [(0, 1, a, b), (1, 2, b, c), (0, 2, a, c)] {
                    let real = p[i].distance(p[j]);
                    let on = Vec2::new(x.1 - y.1, x.2 - y.2).length() * size;
                    // (Steps of 5 cm; the frond bends, its chords are drawn.)
                    assert!(
                        (on - real).abs() < 0.06 + 0.12 * real,
                        "{sp:?}: {on} for {real} m"
                    );
                    seen += 1;
                }
                // On one picture's width, about its rib.
                assert!(
                    [a, b, c].iter().all(|v| (1.0..=2.0).contains(&v.1)),
                    "{sp:?}"
                );
            }
            assert!(seen > 50);
        }
    }
}

/// Where the patterns fade: 250 m on High, 150 m on Medium, 100 m on a phone
/// (their slow change on all of them but Medium); plain on
/// the desktop's Low and in the headsets.
#[test]
fn the_levels_fade_the_patterns() {
    let auto = CrownSwitch::default();
    let to = |l, browser| {
        let m = mode(&QualityPreset::of(l), auto, browser);
        m.map(|m| {
            assert_eq!(m.x, 1.0, "full strength (Q-TX8's proposal)");
            m.z
        })
    };
    for browser in [false, true] {
        assert_eq!(to(QualityLevel::High, browser), Some(250.0));
        assert_eq!(to(QualityLevel::Medium, browser), Some(150.0));
        assert_eq!(to(QualityLevel::Quest1, browser), None);
        assert_eq!(to(QualityLevel::Headset, browser), None);
        assert!(to(QualityLevel::Vr, browser).unwrap() < 250.0);
    }
    assert_eq!(to(QualityLevel::Low, true), Some(100.0));
    assert_eq!(to(QualityLevel::Low, false), None);
    assert_eq!((CROWN_FADE_M[1], CROWN_FADE_PHONE_M[1]), (250.0, 100.0));
    for l in [QualityLevel::High, QualityLevel::Vr, QualityLevel::Low] {
        assert!(QualityPreset::of(l).crown_waves, "{l:?}");
    }
    assert!(!QualityPreset::of(QualityLevel::Medium).crown_waves);
    // Half and off by the switch, on where the level has none.
    let high = QualityPreset::of(QualityLevel::High);
    let half = mode(&high, CrownSwitch(Some(50)), false).unwrap();
    assert_eq!((half.x, half.z), (0.5, 250.0));
    assert_eq!(mode(&high, CrownSwitch(Some(0)), false), None);
    let low = QualityPreset::of(QualityLevel::Low);
    assert_eq!(mode(&low, CrownSwitch(Some(100)), false).unwrap().z, 100.0);
}

/// Through the app, the console included: the tree material takes the
/// patterns beside the bark, each at its place in the array, and gives them
/// back when they are switched off; the bark stays.
#[test]
fn the_console_sets_the_strength_of_the_trees_pattern() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        crate::console::ConsoleCorePlugin,
        CrownPlugin,
    ))
    .init_asset::<Image>()
    .init_asset::<SeeThroughMaterial>()
    .init_resource::<crate::bark::BarkSwitch>()
    .init_resource::<BarkPictures>()
    .insert_resource(RenderQuality(QualityPreset::of(QualityLevel::High)))
    .add_systems(Update, sync_bark);
    let tree = {
        let mut a = app.world_mut().resource_mut::<Assets<SeeThroughMaterial>>();
        a.add(crate::see_through::see_through(StandardMaterial::default()))
    };
    let mut means = [Some([0.2; 3]); BARK_IDS.len()];
    means[4] = None;
    let layers = {
        let mut images = app.world_mut().resource_mut::<Assets<Image>>();
        BarkLayers {
            albedo: images.add(Image::default()),
            normal: Some(images.add(Image::default())),
            means,
            crowns: [true, false, true],
        }
    };
    app.world_mut().resource_mut::<BarkPictures>().layers = Some(layers);
    let look = |app: &mut App, line: &str| {
        if !line.is_empty() {
            let mut console = app.world_mut().resource_mut::<ConsoleState>();
            console.queue(line);
        }
        // (The console runs in the first, the materials follow by the second.)
        app.update();
        app.update();
        let a = app.world().resource::<Assets<SeeThroughMaterial>>();
        a.get(&tree).unwrap().extension.bark
    };
    let l = look(&mut app, "");
    assert_eq!(l[0].x, 1.0, "bark");
    assert_eq!(l[LOOK], Vec4::new(1.0, 110.0, 250.0, RELIEF));
    assert_eq!(
        l[LEAF + 1],
        Vec4::new(2.4, PATTERN_LIGHT, 1.0, 9.0),
        "after 8 barks"
    );
    assert_eq!(l[NEEDLE + 1], Vec4::ZERO, "not in this library");
    assert_eq!(l[PALM + 1].w, 10.0);
    assert_eq!(look(&mut app, "plants.crown_pattern 50")[LOOK].x, 0.5);
    let off = look(&mut app, "plants.crown_pattern off");
    assert_eq!((off[LOOK], off[0].x), (Vec4::ZERO, 1.0));
    assert_eq!(look(&mut app, "plants.crown_pattern auto")[LOOK].x, 1.0);
    let before = look(&mut app, "plants.crown_pattern 900");
    assert_eq!(before[LOOK].x, 1.0, "refused");
    // Medium: nearer trees, without the slow change; back on High with it.
    let level = |app: &mut App, l| {
        app.insert_resource(RenderQuality(QualityPreset::of(l)));
        let l = look(app, "");
        (l[LOOK].y, l[LOOK].z, l[LEAF + 1].z, l[LEAF + 1].w)
    };
    let medium = level(&mut app, QualityLevel::Medium);
    assert_eq!(medium, (60.0, 150.0, 0.0, 9.0));
    let high = level(&mut app, QualityLevel::High);
    assert_eq!(high, (110.0, 250.0, 1.0, 9.0));
}

/// `crown.wesl`'s `waves`.
fn waves(p: Vec3) -> (Vec3, f32) {
    let corner = |c: Vec3| {
        let mut v = c.to_array().map(|x| {
            (x as i32 as u32)
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223)
        });
        let mix = |v: &mut [u32; 3]| {
            v[0] = v[0].wrapping_add(v[1].wrapping_mul(v[2]));
            v[1] = v[1].wrapping_add(v[2].wrapping_mul(v[0]));
            v[2] = v[2].wrapping_add(v[0].wrapping_mul(v[1]));
        };
        mix(&mut v);
        v = v.map(|x| x ^ (x >> 16));
        mix(&mut v);
        Vec3::from_array(v.map(|x| (x >> 16) as f32 / 32767.5 - 1.0))
    };
    let c0 = (p + p.element_sum() / 3.0).floor();
    let x0 = p - c0 + c0.element_sum() / 6.0;
    let step = |a: f32, b: f32| if b >= a { 1.0 } else { 0.0 };
    let g = Vec3::new(step(x0.y, x0.x), step(x0.z, x0.y), step(x0.x, x0.z));
    let l = Vec3::ONE - g;
    let lz = Vec3::new(l.z, l.x, l.y);
    let (c1, c2) = (g.min(lz), g.max(lz));
    let corners = [
        (c0, x0),
        (c0 + c1, x0 - c1 + 1.0 / 6.0),
        (c0 + c2, x0 - c2 + 1.0 / 3.0),
        (c0 + 1.0, x0 - 0.5),
    ];
    let (mut steep, mut high) = (Vec3::ZERO, 0.0);
    for (c, x) in corners {
        let w = (0.5 - x.length_squared()).max(0.0);
        let d = corner(c);
        let h = d.dot(x);
        steep += (w * d - 8.0 * h * x) * w * w * w;
        high += w * h * w * w * w;
    }
    (steep * 90.0, high * 90.0)
}

/// The slow change over a crown makes it neither lighter nor darker on
/// average, leans it to no side, has no jumps and stays small.
#[test]
fn the_slow_change_keeps_the_mean() {
    let n = 60_000;
    let (mut sum, mut lean, mut most, mut squares) = (0.0f64, Vec3::ZERO, 0.0f32, 0.0f64);
    for i in 0..n {
        let i = i as f32 + 0.3;
        let p = Vec3::new(
            (i * 0.618_034).fract() * 60.0 - 30.0,
            (i * 0.754_877_7).fract() * 60.0,
            (i * 0.569_840_3).fract() * 60.0 - 30.0,
        );
        let (steep, high) = waves(p);
        sum += f64::from(high);
        squares += f64::from(high * high);
        lean += steep / n as f32;
        most = most.max(high.abs());
        // The slope is the height's.
        if i < 2000.0 {
            let e = 0.004;
            for (k, axis) in Vec3::AXES.into_iter().enumerate() {
                let d = (waves(p + axis * e).1 - waves(p - axis * e).1) / (2.0 * e);
                assert!((d - steep[k]).abs() < 0.1, "{p}: {d} {}", steep[k]);
            }
        }
    }
    let (mean, spread) = (sum / f64::from(n), (squares / f64::from(n)).sqrt());
    assert!(mean.abs() < 0.01, "{mean}");
    assert!(lean.length() < 0.05, "{lean}");
    assert!((0.15..0.5).contains(&spread), "{spread}");
    assert!(most < 1.6, "{most}");
}
