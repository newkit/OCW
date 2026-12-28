use super::*;
use crate::close_plants::{CLOSE_VARIANTS, close_model, draw_close, has_close};
use crate::flora::{Detail, PlantLook, bark_colour, generate, leaf_type, plant, tube, twig};
use crate::vegetation::{NearPlant, NearPlants, StandCell, VinePiece};
use ocw_sky::season::LeafType;

/// The bark a code says (the crowns' patterns are none).
fn decode(code: f32) -> Option<(usize, f32, f32)> {
    super::decode(code).filter(|c| c.0 < BARK_IDS.len())
}

/// Nothing at all, or a crown's pattern.
fn no_bark(code: f32) -> bool {
    code == 0.0 || super::decode(code).is_some_and(|c| c.0 >= BARK_IDS.len())
}

fn at(x: f32, turn: f32) -> PlantAt {
    PlantAt {
        base: Vec3::new(x, 2.0, -7.0),
        scale: 1.1,
        turn,
        shade: 0.4,
        hue: 0.7,
        pick: 0.3,
    }
}

const BARE: PlantLook = PlantLook {
    leaves: 0.0,
    ..PlantLook::SUMMER
};

fn drawn(sp: Species, at: &PlantAt, look: &PlantLook, detail: Detail) -> MeshArrays {
    let mut m = MeshArrays::default();
    plant(&mut m, sp, at, look, detail);
    m
}

/// The triangles by their middles, in a fixed order.
fn triangles(m: &MeshArrays) -> Vec<[i64; 3]> {
    let mut v: Vec<_> = m
        .indices
        .chunks(3)
        .map(|t| {
            let c: Vec3 = t.iter().map(|i| Vec3::from(m.positions[*i as usize])).sum();
            (c * 300.0).round().to_array().map(|x| x as i64)
        })
        .collect();
    v.sort_unstable();
    v
}

/// How far two lists of triangles are apart (thirds of a millimetre … as
/// [`triangles`] rounds).
fn same(a: &MeshArrays, b: &MeshArrays) -> bool {
    let (a, b) = (triangles(a), triangles(b));
    a.len() == b.len()
        && a.iter()
            .zip(&b)
            .all(|(p, q)| p.iter().zip(q).all(|(x, y)| (x - y).abs() <= 2))
}

#[test]
fn a_code_comes_back_whole() {
    for layer in 0..15 {
        for i in 0..1024 {
            let (around, along) = (
                i as f32 / AROUND_PER_PICTURE,
                (1023 - i) as f32 / ALONG_PER_PICTURE,
            );
            let code = encode(layer, around, along);
            assert!((LAYER_STEP..16_777_216.0).contains(&code));
            assert_eq!(super::decode(code), Some((layer, around, along)));
        }
    }
    // Beyond the ends: the last step, never another layer.
    assert_eq!(
        decode(encode(2, 99.0, -3.0)),
        Some((2, 1023.0 / 128.0, 0.0))
    );
    // Everything small is no bark.
    for v in [0.0, 0.5, 1.0, 40.0] {
        assert_eq!(decode(v), None);
    }
}

/// `bark.wesl` counts as this file does.
#[test]
fn the_shader_has_the_same_numbers() {
    let src = include_str!("../bark.wesl");
    let number = |name: &str| -> f32 {
        let line = src
            .lines()
            .find(|l| l.starts_with(&format!("const {name}:")))
            .unwrap_or_else(|| panic!("{name}"));
        let v = line.split('=').nth(1).unwrap().trim();
        v.trim_end_matches(';').parse().unwrap()
    };
    assert_eq!(number("ALONG_STEPS"), ALONG_STEPS);
    assert_eq!(number("LAYER_STEP"), LAYER_STEP);
    assert_eq!(number("AROUND_PER_PICTURE"), AROUND_PER_PICTURE);
    assert_eq!(number("ALONG_PER_PICTURE"), ALONG_PER_PICTURE);
    // The coordinate round the wood stays within its layer's stretch.
    assert!(ALONG_STEPS / AROUND_PER_PICTURE + 0.5 < number("SPREAD"));
    assert!(src.contains(&format!("const BIRCH: u32 = {}u;", FOOT_LAYER + 1)));
    assert_eq!(BARK_IDS[FOOT_LAYER], "birch_bark");
    // The uniform's layers hold every picture.
    assert!(BARK_IDS.len() + CROWN_IDS.len() < 15);
}

/// The picture has its real size, whatever the wood's thickness: at most
/// 1.42 times off, for a trunk, a level limb and a twig alike.
#[test]
fn a_picture_keeps_its_size_on_every_wood() {
    for size in SIZES_M {
        for i in 1..=110 {
            let r = i as f32 / 100.0;
            let k = repeats(r, size);
            let wide = std::f32::consts::TAU * r / k;
            assert!(
                (0.70..=1.42).contains(&(wide / size)) || k == MAX_REPEATS,
                "radius {r}: a picture of {size} m is {wide} m wide"
            );
            assert!(k < WHOLE_FROM || k.fract() == 0.0);
        }
    }
    // As high as wide: a trunk, a level limb and a twig of one tree.
    let w = Wrap::of(Species::Beech, &at(0.0, 1.0)).unwrap();
    for (r, len) in [(0.45, 20.0), (0.08, 3.0), (0.03, 3.0)] {
        let p = w.piece(r, len, len > 10.0);
        let high = 2.0 / p.pictures(r, r, 2.0);
        let wide = std::f32::consts::TAU * r / repeats(r, w.size_m);
        assert!((high / wide - 1.0).abs() < 0.01, "{high} x {wide}");
        // Thinner wood: smaller pictures, down to a limit.
        assert!(p.pictures(r, 0.7 * r, 2.0) > p.pictures(r, r, 2.0));
        let most = 2.0 / (w.size_m * LEAST_SIZE) + 1e-3;
        assert!(p.pictures(r, 0.0, 2.0) <= most);
    }
    // The tallest trunk with the smallest picture still fits the code.
    let tall = Wrap::of(Species::Larch, &at(0.0, 1.0)).unwrap();
    let p = tall.piece(0.4, 30.0, true);
    let [a, b] = [29.0, 30.0].map(|h| p.code(0.0, p.pictures(0.4, 0.1, h)));
    assert!(decode(b).unwrap().2 > decode(a).unwrap().2 + 0.5);
}

/// The sizes the meshes are made with are the library's.
#[test]
fn the_sizes_are_the_librarys() {
    let m = ocw_assets::materials::MaterialManifest::shipped().unwrap();
    for (id, size) in BARK_IDS.into_iter().zip(SIZES_M) {
        assert_eq!(m.get(id).expect(id).size_m, size, "{id}");
    }
}

/// The trunks have their bark's real colour (`assets/plants.toml`), so the
/// plain ones far away and on a phone look like the pictured ones close by.
#[test]
fn the_trunks_have_their_barks_colour() {
    use Species::*;
    let m = ocw_assets::materials::MaterialManifest::shipped().unwrap();
    let mut named = 0;
    for sp in [
        NorwaySpruce,
        SilverFir,
        Beech,
        ScotsPine,
        Oak,
        Unknown,
        Larch,
        CanaryPine,
    ] {
        let id = BARK_IDS[layer_of(sp).unwrap()];
        let Some(real) = m.get(id).unwrap().colour else {
            continue;
        };
        named += 1;
        for (a, b) in bark_colour(sp).into_iter().zip(real) {
            assert!((a / b - 1.0).abs() < 0.1, "{sp:?}: {a} for {b}");
        }
    }
    assert_eq!(named, 8);
}

/// A Scots pine is grey-brown below and orange-brown towards the crown, the
/// same near and far and without one vertex more; other trunks have one
/// colour.
#[test]
fn a_scots_pine_turns_orange_towards_its_crown() {
    let a = at(0.0, 1.2);
    for detail in [Detail::Near, Detail::Far] {
        let m = drawn(Species::ScotsPine, &a, &PlantLook::SUMMER, detail);
        let mut plain = MeshArrays::default();
        generate(
            &mut plain,
            Species::ScotsPine,
            &a,
            &PlantLook::SUMMER,
            detail,
        );
        assert_eq!(m.indices.len(), plain.indices.len());
        // How much redder than green the wood is, by its height.
        let low = bark_colour(Species::ScotsPine);
        let red = |c: &[f32; 4]| c[0] / c[1];
        let wood: Vec<_> = m
            .colors
            .iter()
            .zip(&m.uvs)
            .filter(|(c, _)| red(c) > 1.2)
            .map(|(c, uv)| (uv[0], red(c)))
            .collect();
        let foot = wood.iter().filter(|w| w.0 < 0.1).map(|w| w.1);
        assert!(foot.clone().count() > 3);
        for r in foot {
            assert!((r - low[0] / low[1]).abs() < 1e-3);
        }
        let top = wood.iter().max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        assert!(top.0 > 10.0 && top.1 > 2.0, "{top:?}");
    }
    assert!(crate::flora::upper_bark_colour(Species::CanaryPine).is_none());
}

/// A birch's trunk starts its picture at the ground, where the shader makes
/// it dark; its branches never do.
#[test]
fn a_birch_is_dark_at_the_foot_only() {
    let a = at(4.0, 1.0);
    let m = drawn(Species::Birch, &a, &BARE, Detail::Near);
    let mut feet = 0;
    for (p, uv) in m.positions.iter().zip(&m.uvs) {
        if let Some((_, _, along)) = decode(uv[1]) {
            let height = p[1] - a.base.y;
            assert_eq!(along < 1.9, height < 1.9, "{along} at {height} m");
            feet += usize::from(along == 0.0);
        }
    }
    assert!(feet > 5);
}

/// Bark changes no shape: the near model of every species has the same
/// triangles with and without it, a few more vertices, and only its wood
/// carries a code.
#[test]
fn bark_lies_on_the_wood_of_the_same_model() {
    for sp in Species::ALL {
        for look in [PlantLook::SUMMER, BARE] {
            let a = at(12.0, 0.8);
            let with = drawn(sp, &a, &look, Detail::Near);
            let mut plain = MeshArrays::default();
            generate(&mut plain, sp, &a, &look, Detail::Near);
            assert!(same(&with, &plain), "{sp:?}");
            assert!(plain.uvs.iter().all(|uv| uv[1] == 0.0), "{sp:?}: exported");
            let more = with.positions.len() as f32 / plain.positions.len() as f32;
            assert!(more < 1.25, "{sp:?}: {more} × the vertices");
            let woods = [bark_colour(sp), twig()];
            let mut n = 0;
            for (c, uv) in with.colors.iter().zip(&with.uvs) {
                match decode(uv[1]) {
                    Some((layer, ..)) => {
                        n += 1;
                        assert_eq!(Some(layer), layer_of(sp));
                        // (A Scots pine's turns to another towards the crown.)
                        let one = crate::flora::upper_bark_colour(sp).is_none();
                        let c3 = [c[0], c[1], c[2]];
                        assert!(!one || woods.contains(&c3), "{sp:?}: {c:?}");
                        assert_eq!(c[3], 1.0, "{sp:?}: solid wood");
                    }
                    None => assert!(no_bark(uv[1]), "{sp:?}"),
                }
            }
            assert_eq!(n > 0, layer_of(sp).is_some(), "{sp:?}");
        }
    }
}

/// No side shows a picture backwards or squeezed: round a trunk every side
/// takes the same part of a picture, the last one too, and one layer.
fn sides_are_even(m: &MeshArrays, what: &str) {
    let mut seen = 0;
    for t in m.indices.chunks(3) {
        let v = [0, 1, 2].map(|k| decode(m.uvs[t[k] as usize][1]));
        let Some((l, ..)) = v[0] else {
            assert!(v.iter().all(Option::is_none), "{what}: half a bark");
            continue;
        };
        let v = v.map(|x| x.expect("one bark a triangle"));
        assert!(v.iter().all(|x| x.0 == l), "{what}");
        let p = [0, 1, 2].map(|k| Vec3::from(m.positions[t[k] as usize]));
        // (The caps, in the ground and inside the crown: a middle whose
        // normal is the wood's direction.)
        let n = [0, 1, 2].map(|k| Vec3::from(m.normals[t[k] as usize]));
        if (0..3).any(|i| (1..3).all(|k| n[i].dot(n[(i + k) % 3]).abs() < 1e-3)) {
            continue;
        }
        let around = |i: usize, j: usize| (v[i].1 - v[j].1).abs();
        let widest = around(0, 1).max(around(1, 2)).max(around(0, 2));
        // The widest a side can be: its length across in pictures, and the
        // third a picture may be off.
        let long = (p[0].distance(p[1]))
            .max(p[1].distance(p[2]))
            .max(p[0].distance(p[2]));
        assert!(
            widest <= MAX_REPEATS / 3.0 && widest * SIZES_M[l] <= 2.0 * long + 0.1,
            "{what}: {widest} pictures over {long} m"
        );
        seen += 1;
    }
    assert!(seen > 0, "{what}");
}

#[test]
fn no_picture_runs_backwards_over_the_last_side() {
    for sp in Species::ALL {
        if layer_of(sp).is_some() {
            let m = drawn(sp, &at(0.0, 2.0), &BARE, Detail::Near);
            sides_are_even(&m, &format!("{sp:?}"));
        }
    }
    // Round a trunk the picture closes: whole pictures.
    let w = Wrap::of(Species::NorwaySpruce, &at(0.0, 2.0)).unwrap();
    let p = w.piece(0.36, 20.0, true);
    let turns = decode(p.code(1.0, 0.0)).unwrap().1 - decode(p.code(0.0, 0.0)).unwrap().1;
    assert_eq!(turns, 2.0);
}

/// Every close model's wood is known as the tubes it was made of, and keeps
/// its shape, its colours and its sway height with the bark on it.
#[test]
fn the_close_models_wear_bark() {
    let mut models = 0;
    for sp in Species::ALL.into_iter().filter(|sp| has_close(*sp)) {
        for i in 0..CLOSE_VARIANTS {
            let mut a = at(3.0, 0.5);
            a.pick = (i as f32 + 0.5) / CLOSE_VARIANTS as f32;
            let model = close_model(sp, a.pick).unwrap();
            let wood = model.nodes[0]
                .primitives
                .iter()
                .find(|p| model.materials[p.material].name == "bark")
                .unwrap();
            let tubes = wood_tubes(wood).unwrap_or_else(|| panic!("{sp:?} {i}: other wood"));
            assert!(tubes[0].sides >= 8, "{sp:?}: the trunk first");
            let mut m = MeshArrays::default();
            assert!(draw_close(&mut m, &model, sp, &a, &PlantLook::SUMMER));
            assert_eq!(m.uvs.len(), m.positions.len());
            sides_are_even(&m, &format!("{sp:?} close {i}"));
            let coded = (m.uvs.iter().filter(|uv| decode(uv[1]).is_some())).count();
            let rings: usize = tubes.iter().map(|t| t.rings).sum();
            let more = coded - wood.positions.len() - rings;
            println!("{sp:?} {i}: {more} vertices more on the foot");
            assert!(more <= 90, "{sp:?}: {more}");
            assert!(
                m.uvs
                    .iter()
                    .all(|uv| no_bark(uv[1]) || decode(uv[1]).is_some())
            );
            // The file's surface on the plant's place: all its vertices, the
            // same area.
            let rot = Quat::from_rotation_y(-a.turn);
            let mut plain = MeshArrays::default();
            for p in &model.nodes[0].primitives {
                let b = plain.positions.len() as u32;
                plain.positions.extend(
                    p.positions
                        .iter()
                        .map(|q| (a.base + rot * (Vec3::from(*q) * a.scale)).to_array()),
                );
                plain.indices.extend(p.indices.iter().map(|i| b + i));
            }
            let area = |m: &MeshArrays| -> f32 {
                let p = |i: u32| Vec3::from(m.positions[i as usize]);
                (m.indices.chunks(3))
                    .map(|t| (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0])).length() / 2.0)
                    .sum()
            };
            let (was, is) = (area(&plain), area(&m));
            assert!((is / was - 1.0).abs() < 1e-3, "{sp:?} {i}: {was} → {is} m²");
            let near = |q: &[f32; 3]| {
                (Vec3::from(*q) * 200.0)
                    .round()
                    .to_array()
                    .map(|x| x as i64)
            };
            let there: std::collections::HashSet<_> = m.positions.iter().map(near).collect();
            let gone = plain.positions.iter().filter(|q| !there.contains(&near(q)));
            assert!(
                gone.count() * 50 < plain.positions.len(),
                "{sp:?} {i}: another shape"
            );
            models += 1;
        }
    }
    assert!(models >= 9);
}

/// Wood that is not rings of tubes is left plain, not drawn wrong.
#[test]
fn other_wood_is_not_taken_for_tubes() {
    let ring = |n: u32| (0..n).map(|_| [0.0; 3]).collect::<Vec<_>>();
    let mut p = Primitive {
        positions: ring(3),
        normals: ring(3),
        indices: vec![0, 1, 2],
        ..Default::default()
    };
    assert_eq!(wood_tubes(&p), None);
    let mut m = MeshArrays::default();
    tube(&mut m, Vec3::ZERO, Vec3::Y, 0.2, 0.1, 5, 0.0, [0.3; 3]);
    p.positions = m.positions;
    p.normals = m.normals;
    p.indices = m.indices;
    assert_eq!(wood_tubes(&p), None, "a tube with caps");
}

/// Each tree starts its picture elsewhere, its basic and close model alike.
#[test]
fn no_two_trees_wear_the_same_bark() {
    let starts: Vec<Vec2> = (0..40)
        .map(|i| {
            let i = i as f32;
            let a = PlantAt {
                turn: (i * 0.618).fract() * std::f32::consts::TAU,
                hue: (i * 0.317).fract(),
                shade: (i * 0.713).fract(),
                pick: (i * 0.441).fract(),
                ..at(i, 0.0)
            };
            Wrap::of(Species::Beech, &a).unwrap().start
        })
        .collect();
    for (i, a) in starts.iter().enumerate() {
        assert!(starts[..i].iter().all(|b| a.distance(*b) > 0.005), "{i}");
    }
    for axis in 0..2 {
        let low = starts.iter().filter(|s| s[axis] < 0.5).count();
        assert!((10..=30).contains(&low), "{low} of 40 in the lower half");
    }
}

/// `TEXCOORD_0.y` is 0 on everything the tree material draws that has no
/// picture: vines, field stands, and what lies on the ground; and no far
/// model, shrub or crown carries a bark. A later kind of plant belongs in
/// this list.
#[test]
fn everything_without_bark_carries_none() {
    let none = |m: &MeshArrays, what: &str| {
        assert!(!m.positions.is_empty(), "{what}: nothing drawn");
        assert_eq!(m.uvs.len(), m.positions.len(), "{what}");
        assert!(m.uvs.iter().all(|uv| uv[1] == 0.0), "{what} carries a code");
    };
    let barkless = |m: &MeshArrays, what: &str| {
        assert!(!m.positions.is_empty(), "{what}: nothing drawn");
        assert!(m.uvs.iter().all(|uv| no_bark(uv[1])), "{what} has bark");
    };
    for sp in Species::ALL {
        for look in [PlantLook::SUMMER, BARE] {
            let a = at(5.0, 0.3);
            barkless(&drawn(sp, &a, &look, Detail::Far), &format!("{sp:?} far"));
            if layer_of(sp).is_none() {
                barkless(&drawn(sp, &a, &look, Detail::Near), &format!("{sp:?}"));
            }
            if leaf_type(sp) == LeafType::Evergreen {
                break;
            }
        }
    }
    let vines = NearPlants {
        vines: vec![VinePiece {
            a: Vec3::ZERO,
            b: Vec3::X * 12.0,
            height: 1.9,
            look: PlantLook::SUMMER,
            colour: [0.2, 0.4, 0.1],
        }],
        ..Default::default()
    };
    none(&vines.build(), "vines");
    let stand = NearPlants {
        stands: vec![StandCell {
            centre: Vec3::ZERO,
            size: 10.0,
            ys: [0.0; 5],
            tops: [2.0; 5],
            shades: [1.0; 5],
            open: [true; 4],
            colour: [0.2, 0.4, 0.1],
        }],
        ..Default::default()
    };
    none(&stand.build(), "a field stand");
    // (The ground detail: `ground_detail::tests::the_models_stay_low_poly`.)
    let mut twig = MeshArrays::default();
    tube(&mut twig, Vec3::ZERO, Vec3::X, 0.02, 0.01, 3, 0.0, [0.3; 3]);
    none(&twig, "a twig on the ground");
}

/// The bark reaches a chunk's near mesh beside the trees' feet.
#[test]
fn a_chunks_near_mesh_carries_it() {
    let plants = NearPlants {
        plants: [Species::Beech, Species::Oak, Species::Banana]
            .into_iter()
            .map(|sp| NearPlant {
                sp,
                at: at(1.0, 0.0),
                look: PlantLook::SUMMER,
            })
            .collect(),
        ..Default::default()
    };
    let m = plants.build();
    let layers: std::collections::BTreeSet<_> = (m.uvs.iter())
        .filter_map(|uv| decode(uv[1]).map(|d| d.0))
        .collect();
    assert_eq!(layers.into_iter().collect::<Vec<_>>(), [1, 3]);
    assert_eq!(m.uvs_b.len(), m.positions.len());
}

fn layers(means: [Option<[f32; 3]>; BARK_IDS.len()], images: &mut Assets<Image>) -> BarkLayers {
    BarkLayers {
        albedo: images.add(Image::default()),
        normal: Some(images.add(Image::default())),
        means,
        crowns: [false; CROWN_IDS.len()],
    }
}

/// A picture the library lacks leaves its layer plain and the others at
/// their places in the array.
#[test]
fn a_missing_picture_leaves_its_trees_plain() {
    let mut means = [Some([0.2, 0.1, 0.05]); BARK_IDS.len()];
    means[1] = None;
    let bark = layers(means, &mut Assets::default());
    let l = look(Some(&bark), true, None, true);
    assert_eq!(l[0].x, 1.0);
    assert_eq!(l[1], Vec4::new(0.2, 0.1, 0.05, 1.0));
    assert_eq!(l[2], Vec4::ZERO, "beech");
    assert_eq!(l[3].w, 2.0, "pine: the second picture there is");
    assert_eq!(l[BARK_IDS.len()].w, BARK_IDS.len() as f32 - 1.0);
    assert_eq!(look(None, true, None, true), [Vec4::ZERO; 16]);
    assert_eq!(look(Some(&bark), false, None, true), [Vec4::ZERO; 16]);
}

/// Through the app: the tree materials take the pictures when the library
/// is there, also one made later (the close trees' own), leave them on Low
/// and with the switch off, and are not touched while nothing changes.
#[test]
fn the_tree_materials_take_the_bark() {
    use crate::quality::{QualityLevel, QualityPreset, RenderQuality};
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<SeeThroughMaterial>()
        .init_resource::<BarkSwitch>()
        .init_resource::<BarkPictures>()
        .init_resource::<CrownSwitch>()
        .add_systems(Update, sync_bark);
    let add = |app: &mut App| {
        let m = crate::see_through::see_through(StandardMaterial::default());
        app.world_mut()
            .resource_mut::<Assets<SeeThroughMaterial>>()
            .add(m)
    };
    let shown = |app: &App, h: &Handle<SeeThroughMaterial>| {
        let e = &app
            .world()
            .resource::<Assets<SeeThroughMaterial>>()
            .get(h)
            .unwrap()
            .extension;
        assert_eq!(e.bark_albedo.is_some(), e.bark[0].x > 0.5);
        assert_eq!(e.bark_normal.is_some(), e.bark[0].x > 0.5);
        e.bark[0].x > 0.5
    };
    let trees = add(&mut app);
    app.update();
    assert!(!shown(&app, &trees), "no pictures");
    let bark = {
        let mut images = app.world_mut().resource_mut::<Assets<Image>>();
        layers([Some([0.2; 3]); BARK_IDS.len()], &mut images)
    };
    app.world_mut().resource_mut::<BarkPictures>().layers = Some(bark);
    app.update();
    assert!(shown(&app, &trees));
    let close = add(&mut app);
    app.update();
    assert!(shown(&app, &close));
    // Nothing changes: no material is uploaded again.
    app.update();
    app.world_mut()
        .resource_mut::<Messages<AssetEvent<SeeThroughMaterial>>>()
        .clear();
    app.update();
    app.update();
    let events = app
        .world()
        .resource::<Messages<AssetEvent<SeeThroughMaterial>>>();
    assert_eq!(events.len(), 0);
    for (level, on) in [
        (QualityLevel::Low, false),
        (QualityLevel::Medium, true),
        (QualityLevel::High, true),
    ] {
        app.insert_resource(RenderQuality(QualityPreset::of(level)));
        app.update();
        assert_eq!(shown(&app, &trees), on, "{level:?}");
    }
    app.insert_resource(BarkSwitch(Some(false)));
    app.update();
    assert!(!shown(&app, &trees) && !shown(&app, &close));
}

/// Through the app: the pictures are read from the library's folder only
/// where a level draws them, and given back when it does not.
#[test]
fn low_and_the_headsets_never_load_the_pictures() {
    use crate::quality::{QualityLevel, QualityPreset, RenderQuality};
    use ocw_assets::ktx2::{TexFormat, Texture, full_chain, write};
    use ocw_assets::materials::{
        LIBRARY_MANIFEST, META_MEAN, MaterialManifest, SHIPPED, TEXTURE_SIZE,
    };
    let dir = std::env::temp_dir().join(format!("ocw-bark-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(LIBRARY_MANIFEST), SHIPPED).unwrap();
    let plants = dir.join(ocw_assets::plants::PLANT_MANIFEST);
    std::fs::write(plants, ocw_assets::plants::SHIPPED).unwrap();
    let manifest = MaterialManifest::shipped().unwrap();
    let beech = manifest.get("beech_bark").unwrap();
    let pattern = vec![(
        ocw_assets::plants::META_PATTERN.into(),
        ocw_assets::plants::PATTERN_LAYOUT.into(),
    )];
    let files = [
        (beech.albedo_file(), TexFormat::Bc7Srgb, vec![]),
        (beech.normal_file(), TexFormat::Bc5, vec![]),
        ("crown_leaf.albedo.ktx2".into(), TexFormat::Bc7Srgb, vec![]),
        (
            "crown_needle.albedo.ktx2".into(),
            TexFormat::Bc7Srgb,
            pattern,
        ),
    ];
    for (name, format, mut metadata) in files {
        metadata.push((META_MEAN.into(), "0.3 0.2 0.1".into()));
        let n = TEXTURE_SIZE;
        let level = |i: u32| vec![0u8; format.level_bytes((n >> i).max(1), (n >> i).max(1))];
        let t = Texture {
            format,
            width: n,
            height: n,
            layers: 1,
            levels: (0..full_chain(n, n)).map(level).collect(),
            metadata,
        };
        std::fs::write(dir.join(name), write(&t).unwrap()).unwrap();
    }
    let mut lib = MaterialLibrary::look_only(&MaterialManifest::parse(SHIPPED).unwrap(), |m| {
        m.mean.unwrap()
    })
    .unwrap();
    lib.dir = dir.display().to_string();

    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<SeeThroughMaterial>()
        .init_resource::<BarkSwitch>()
        .init_resource::<BarkPictures>()
        .init_resource::<CrownSwitch>()
        .insert_resource(lib)
        .add_systems(Update, load_bark);
    let set = |app: &mut App, level| {
        app.insert_resource(RenderQuality(QualityPreset::of(level)));
        app.update();
        let p = app.world().resource::<BarkPictures>();
        (p.layers.is_some(), p.load.is_some())
    };
    assert_eq!(
        set(&mut app, QualityLevel::High),
        (false, false),
        "no trees"
    );
    let _tree = (app.world_mut())
        .resource_mut::<Assets<SeeThroughMaterial>>()
        .add(crate::see_through::see_through(StandardMaterial::default()));
    for level in [
        QualityLevel::Low,
        QualityLevel::Quest1,
        QualityLevel::Headset,
    ] {
        assert_eq!(set(&mut app, level), (false, false), "{level:?}");
    }
    for level in [QualityLevel::High, QualityLevel::Medium] {
        assert_eq!(set(&mut app, level), (false, true), "{level:?}");
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !set(&mut app, level).0 {
            assert!(std::time::Instant::now() < end, "never read");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let p = app.world().resource::<BarkPictures>();
        let means = p.layers.as_ref().unwrap().means;
        assert_eq!(means.iter().flatten().count(), 1);
        // The needles' pattern beside it, not the plain picture there is
        // under the leaves' name.
        assert_eq!(p.layers.as_ref().unwrap().crowns, [false, true, false]);
        assert!(means[1].is_some(), "the beech's");
        // Another level: the memory is given back.
        assert_eq!(set(&mut app, QualityLevel::Low), (false, false));
        app.update();
        assert!(app.world().resource::<Assets<Image>>().is_empty());
    }
    // In front of a PC's headset: the patterns without the bark.
    assert_eq!(set(&mut app, QualityLevel::Vr), (false, true));
    while !set(&mut app, QualityLevel::Vr).0 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let p = app.world().resource::<BarkPictures>();
    let l = p.layers.as_ref().unwrap();
    assert!(l.normal.is_none() && l.means.iter().all(Option::is_none));
    assert_eq!(l.crowns, [false, true, false]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// How wide and how high a picture is on a trunk in metres, measured on the
/// triangles there are at this height (the median).
fn picture_m(m: &MeshArrays, base: Vec3, height: f32) -> Option<(f32, f32)> {
    let (mut wide, mut tall) = (Vec::new(), Vec::new());
    for t in m.indices.chunks(3) {
        let c = [0, 1, 2].map(|k| decode(m.uvs[t[k] as usize][1]));
        let [Some(a), Some(b), Some(c)] = c else {
            continue;
        };
        let p = [0, 1, 2].map(|k| Vec3::from(m.positions[t[k] as usize]) - base);
        // (The trunk only: not the limbs, not the caps.)
        let ys = p.map(|q| q.y);
        let from = ys.into_iter().fold(f32::MAX, f32::min);
        let to = ys.into_iter().fold(f32::MIN, f32::max);
        if height < from || height > to || p.iter().any(|q| q.xz().length() > 1.6) {
            continue;
        }
        let (e, f) = (p[1] - p[0], p[2] - p[0]);
        let n = e.cross(f);
        if n.normalize_or_zero().y.abs() > 0.5 {
            continue;
        }
        // The gradients of the picture's two directions on the triangle.
        let grad = |de: f32, df: f32| (de * f.cross(n) + df * n.cross(e)) / n.length_squared();
        let (u, v) = (grad(b.1 - a.1, c.1 - a.1), grad(b.2 - a.2, c.2 - a.2));
        if u.length() > 1e-4 && v.length() > 1e-4 {
            wide.push(1.0 / u.length());
            tall.push(1.0 / v.length());
        }
    }
    wide.sort_by(f32::total_cmp);
    tall.sort_by(f32::total_cmp);
    (!wide.is_empty()).then(|| (wide[wide.len() / 2], tall[tall.len() / 2]))
}

/// The size in metres on the trunks themselves, the basic and the close
/// models: at breast height as in reality (at most 1.75 times off, the sides'
/// flat chords included), and not much wider on the thick foot.
#[test]
fn a_picture_has_its_size_in_metres_on_the_trunks() {
    let mut seen = 0;
    for sp in Species::ALL {
        let Some(l) = layer_of(sp) else {
            continue;
        };
        for scale in [0.8, 1.0, 1.3] {
            let a = PlantAt {
                scale,
                ..at(0.0, 0.0)
            };
            let mut kinds = vec![("basic", drawn(sp, &a, &BARE, Detail::Near))];
            if has_close(sp) {
                let mut m = MeshArrays::default();
                let model = close_model(sp, a.pick).unwrap();
                assert!(draw_close(&mut m, &model, sp, &a, &PlantLook::SUMMER));
                kinds.push(("close", m));
            }
            for (kind, m) in kinds {
                let up = picture_m(&m, a.base, 2.0);
                let foot = picture_m(&m, a.base, 0.3);
                println!(
                    "{sp:?} {kind} × {scale}: real {} m, trunk {up:.2?}, foot {foot:.2?}",
                    SIZES_M[l]
                );
                let Some((wide, tall)) = up else {
                    continue;
                };
                seen += 1;
                let square = (wide / tall).max(tall / wide);
                assert!(square < 1.6, "{sp:?} {kind} × {scale}: {wide} x {tall} m");
                let off = (wide / SIZES_M[l]).max(SIZES_M[l] / wide);
                assert!(off < 1.75, "{sp:?} {kind} × {scale}: {wide} m");
            }
        }
    }
    assert!(seen > 60, "{seen} trunks");
}

/// The species `assets/plants.toml` names for a bark wear it.
#[test]
fn the_species_wear_the_bark_drawn_for_them() {
    let list = ocw_assets::plants::PlantManifest::parse(ocw_assets::plants::SHIPPED).unwrap();
    let mut named = 0;
    for sp in Species::ALL {
        // NorwaySpruce -> norway_spruce
        let name = format!("{sp:?}").chars().fold(String::new(), |mut s, c| {
            if c.is_uppercase() && !s.is_empty() {
                s.push('_');
            }
            s.extend(c.to_lowercase());
            s
        });
        let own = (BARK_IDS.iter())
            .position(|id| (list.plants.iter()).any(|p| p.id == *id && p.species.contains(&name)));
        // (The mountain pine is a bush here: no trunk to see.)
        if own.is_some() && sp != Species::MountainPine {
            assert_eq!(layer_of(sp), own, "{name}");
            named += 1;
        }
    }
    assert!(named >= 14, "{named}");
}
