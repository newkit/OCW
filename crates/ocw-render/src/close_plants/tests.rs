use super::*;
use crate::flora::{Detail, PlantLook, bark_colour};
use crate::quality::{
    CLOSE_PLANTS_HIGH, CLOSE_PLANTS_MEDIUM, QualityLevel, QualityPreset, close_plants_on,
};
use crate::vegetation::NearPlant;

const CLOSE_SPECIES: [Species; 3] = [Species::Beech, Species::NorwaySpruce, Species::CanaryPine];

fn at(base: Vec3, pick: f32) -> PlantAt {
    PlantAt {
        base,
        scale: 1.1,
        turn: 0.7,
        shade: 0.3,
        hue: 0.6,
        pick,
    }
}

/// Q2 / T2: High 70 m, 300 trees, shadows within 40 m; Medium 50 m, 150,
/// 25 m; Low, VR, the Quest 1 and the headsets off; never in the browser
/// (whose build has no close files, Q3).
#[test]
fn the_presets_turn_the_close_level_on_and_off() {
    let of = |l| QualityPreset::of(l).close_plants;
    assert_eq!(of(QualityLevel::High), Some(CLOSE_PLANTS_HIGH));
    assert_eq!(of(QualityLevel::Medium), Some(CLOSE_PLANTS_MEDIUM));
    assert_eq!(
        (
            CLOSE_PLANTS_HIGH.range_m,
            CLOSE_PLANTS_HIGH.max_trees,
            CLOSE_PLANTS_HIGH.shadow_m
        ),
        (70.0, 300, 40.0)
    );
    assert_eq!(
        (
            CLOSE_PLANTS_MEDIUM.range_m,
            CLOSE_PLANTS_MEDIUM.max_trees,
            CLOSE_PLANTS_MEDIUM.shadow_m
        ),
        (50.0, 150, 25.0)
    );
    for l in [
        QualityLevel::Low,
        QualityLevel::Vr,
        QualityLevel::Quest1,
        QualityLevel::Headset,
    ] {
        assert_eq!(of(l), None, "{l}");
    }
    for l in QualityLevel::NAMED {
        assert_eq!(close_plants_on(&QualityPreset::of(l), true), None, "{l}");
    }
    // The console's switch.
    let high = QualityPreset::of(QualityLevel::High);
    assert_eq!(effective_level(Some(&high), Some(false)), None);
    assert_eq!(effective_level(Some(&high), None), Some(CLOSE_PLANTS_HIGH));
    let low = QualityPreset::of(QualityLevel::Low);
    assert_eq!(effective_level(Some(&low), None), None);
    assert_eq!(
        effective_level(Some(&low), Some(true)),
        Some(CLOSE_PLANTS_HIGH)
    );
}

/// The desktop build has the close files of the three species of T1 (the
/// browser's leaves them out: `ocw-assets/build.rs`, checked by the wasm
/// build of `make test-web-build`), and no others.
#[test]
fn the_close_files_are_in_the_desktop_build() {
    for sp in Species::ALL {
        assert_eq!(has_close(sp), CLOSE_SPECIES.contains(&sp), "{sp:?}");
    }
}

/// The cap: never more than `max_trees` within the radius; without
/// enough trees the range.
#[test]
fn the_radius_keeps_the_cap_and_the_range() {
    let level = ClosePlantLevel {
        range_m: 70.0,
        max_trees: 5,
        shadow_m: 40.0,
    };
    let mut few = vec![10.0, 3.0, 50.0];
    assert_eq!(target_radius(&mut few, &level), 70.0);
    let mut many: Vec<f32> = (0..40).map(|i| 60.0 - i as f32).collect();
    let r = target_radius(&mut many, &level);
    assert_eq!(r, 26.0);
    assert_eq!(many.iter().filter(|d| **d < r).count(), 5);
    // Far trees only: the range.
    let mut far: Vec<f32> = (0..40).map(|i| 100.0 + i as f32).collect();
    assert_eq!(target_radius(&mut far, &level), 70.0);
}

/// Hysteresis: down at once, up only past [`HYSTERESIS_M`] and at most
/// [`GROW_M_PER_S`]; a target wobbling within the hysteresis leaves the
/// radius alone.
#[test]
fn the_radius_has_hysteresis() {
    assert_eq!(step_radius(60.0, 40.0, 0.016), 40.0);
    assert_eq!(step_radius(40.0, 40.0 + HYSTERESIS_M - 0.5, 0.016), 40.0);
    let up = step_radius(40.0, 70.0, 0.1);
    assert!((up - (40.0 + GROW_M_PER_S * 0.1)).abs() < 1e-4, "{up}");
    assert_eq!(step_radius(40.0, 45.0, 10.0), 45.0);
    let mut r = 40.0;
    for i in 0..200 {
        let wobble = 40.0 + (i as f32 * 0.7).sin() * (HYSTERESIS_M - 0.1);
        r = step_radius(r, wobble.max(r), 0.016);
    }
    assert_eq!(r, 40.0);
}

/// The two levels' dither pixels are complementary: for every distance
/// and dither threshold exactly one level draws the pixel; within
/// `R - band` all close, beyond `R` all basic.
#[test]
fn every_pixel_shows_exactly_one_level() {
    let (r, band) = (70.0, BAND_M);
    for k in 0..400 {
        let d = k as f32 * 0.25;
        let share = basic_share(d, r, band);
        // Over the 16 thresholds of the 4 × 4 dither: the basic model
        // takes `share` of the pixels, the close one the rest.
        let ts: Vec<f32> = (0..16).map(|t| (t as f32 + 0.5) / 16.0).collect();
        let basic = ts.iter().filter(|t| share >= **t).count();
        let close = ts.iter().filter(|t| share < **t).count();
        assert_eq!(basic + close, 16);
        assert!((basic as f32 / 16.0 - share).abs() <= 1.0 / 16.0, "{d}");
        if d <= r - band {
            assert_eq!(share, 0.0, "{d}");
        }
        if d >= r {
            assert_eq!(share, 1.0, "{d}");
        }
    }
    // Off (R = 0): everything basic.
    assert_eq!(basic_share(0.0, 0.0, band), 1.0);
    // Without a band (the shadows) it changes at once, also at radius 0.
    assert_eq!(SHADOW_BAND_M, 0.0);
    let shares = [39.99, 40.0, 40.01].map(|d| basic_share(d, 40.0, SHADOW_BAND_M));
    assert_eq!(shares, [0.0, 1.0, 1.0]);
    assert_eq!(basic_share(0.0, 0.0, SHADOW_BAND_M), 1.0);
}

#[test]
fn sizing_a_close_mesh_keeps_every_tree_and_its_vertex_attributes() {
    let mut plants = NearPlants::default();
    let mut expected = MeshArrays::default();
    for sp in CLOSE_SPECIES {
        for (i, leaves) in [0.0, 0.3, 1.0].into_iter().enumerate() {
            let p = NearPlant {
                sp,
                at: at(
                    Vec3::X * plants.plants.len() as f32,
                    crate::flora_files::variant_pick(i, CLOSE_VARIANTS),
                ),
                look: PlantLook {
                    leaves,
                    ..PlantLook::SUMMER
                },
            };
            let model = close_model(sp, p.at.pick).unwrap();
            draw_close(&mut expected, &model, sp, &p.at, &p.look);
            plants.plants.push(p);
        }
    }
    let mut members: Vec<_> = (0..plants.plants.len() as u32).collect();
    members.push(u32::MAX);
    let reserved = close_arrays(&plants, &members);
    assert!(reserved.positions.capacity() >= expected.positions.len());
    assert!(reserved.indices.capacity() >= expected.indices.len());
    let actual = build_close(&plants, &members);
    assert_eq!(actual.positions, expected.positions);
    assert_eq!(actual.normals, expected.normals);
    assert_eq!(actual.colors, expected.colors);
    assert_eq!(actual.uvs, expected.uvs);
    assert_eq!(actual.uvs_b, expected.uvs_b);
    assert_eq!(actual.indices, expected.indices);
}

/// A tree keeps its shape when it changes level: the close variant of
/// each basic variant's pick is the file that `matches` it (close a ↔
/// basic a, b ↔ c, c ↔ e), and every pick takes a close file of its own
/// species.
#[test]
fn a_tree_keeps_its_variant_on_both_levels() {
    use crate::flora_files::{id, variant_count, variant_pick};
    for sp in CLOSE_SPECIES {
        let n = variant_count(sp);
        assert_eq!(n, 5, "{sp:?}");
        for (basic, close) in [(0, 0), (2, 1), (4, 2)] {
            let pick = variant_pick(basic, n);
            assert_eq!(close_variant(pick), close, "{sp:?} {basic}");
            let m = close_model(sp, pick).unwrap();
            let ocw = m.ocw().unwrap();
            assert_eq!(ocw["matches"].as_str(), Some(id(sp, basic).as_str()));
            assert_eq!(ocw["level"].as_str(), Some("close"));
        }
        for k in 0..=20 {
            let m = close_model(sp, k as f32 / 20.0).unwrap();
            assert_eq!(m.ocw().unwrap()["species"], format!("{sp:?}"));
        }
    }
}

/// The close model stands where the basic one does – the same foot,
/// turn and scale, the same height (within the files' 10 %), the sway
/// height above the foot in uv.x as the basic models carry it, the crown
/// in the plant's own season tint – and every vertex knows its foot.
#[test]
fn the_close_model_is_placed_and_tinted_like_the_basic_one() {
    for sp in CLOSE_SPECIES {
        let pick = 0.1;
        let a = at(Vec3::new(12.0, 3.5, -7.0), pick);
        let look = PlantLook::SUMMER;
        let mut close = MeshArrays::default();
        assert!(draw_close(
            &mut close,
            &close_model(sp, pick).unwrap(),
            sp,
            &a,
            &look
        ));
        let mut basic = MeshArrays::default();
        crate::flora::generate(&mut basic, sp, &a, &look, Detail::Near);
        let top = |m: &MeshArrays| m.positions.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
        let low = |m: &MeshArrays| m.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        let h_close = top(&close) - a.base.y;
        let h_basic = top(&basic) - a.base.y;
        assert!(
            (h_close / h_basic - 1.0).abs() < 0.12,
            "{sp:?}: {h_close} vs {h_basic}"
        );
        assert!(
            (low(&close) - a.base.y).abs() < 0.1,
            "{sp:?}: stands on its foot"
        );
        assert_eq!(close.uvs_b.len(), close.positions.len());
        for f in &close.uvs_b {
            let f = crate::tree_path::decode(*f);
            assert!(f.close && f.at.distance(a.base.xz()) < 2e-3);
        }
        for (p, uv) in close.positions.iter().zip(&close.uvs) {
            assert!(
                (uv[0] - (p[1] - a.base.y)).abs() < 0.05 * h_close.max(1.0),
                "{sp:?}: sway height {} at {}",
                uv[0],
                p[1] - a.base.y
            );
        }
        // The crown's colours are the plant's crown colour, shaded.
        let crown = crown_colour(sp, &look, a.shade, a.hue);
        let crown_like = close
            .colors
            .iter()
            .filter(|c| {
                let k = c[1] / crown[1];
                (c[0] - crown[0] * k).abs() < 2e-3 && (c[2] - crown[2] * k).abs() < 2e-3
            })
            .count();
        assert!(crown_like > close.colors.len() / 3, "{sp:?}");
    }
}

/// Winter: a bare beech draws only its `bark` primitive (the detailed
/// wood is the winter tree) in the bark colour; an evergreen keeps its
/// crown; a thinning crown is smaller and see-through like the basic
/// model's.
#[test]
fn a_bare_crown_draws_the_bark_only() {
    let a = at(Vec3::ZERO, 0.5);
    let bare = PlantLook {
        leaves: 0.0,
        ..PlantLook::SUMMER
    };
    let model = close_model(Species::Beech, 0.5).unwrap();
    let bark = model.nodes[0]
        .primitives
        .iter()
        .find(|p| model.materials[p.material].name == "bark")
        .unwrap();
    let mut m = MeshArrays::default();
    assert!(draw_close(&mut m, &model, Species::Beech, &a, &bare));
    // (Every ring closed by a vertex of its own, for the bark's picture, and
    // a few more rings on the foot.)
    let rings = |model: &Model| -> usize {
        let mut woods = model.nodes[0].primitives.iter();
        let wood = woods.find(|p| model.materials[p.material].name == "bark");
        let tubes = crate::bark::wood_tubes(wood.unwrap()).unwrap();
        tubes.iter().map(|t| t.rings).sum()
    };
    let more = m.positions.len() - bark.positions.len() - rings(&model);
    assert!(more <= 90, "{more}");
    assert!(m.indices.len() - bark.indices.len() <= 6 * more);
    let bc = bark_colour(Species::Beech);
    for c in &m.colors {
        for k in 0..3 {
            assert!(c[k] <= bc[k] * model.shade_scale() + 1e-4);
        }
        assert_eq!(c[3], 1.0);
    }
    // A spruce in winter: needles and bark.
    let spruce = close_model(Species::NorwaySpruce, 0.5).unwrap();
    let mut s = MeshArrays::default();
    draw_close(&mut s, &spruce, Species::NorwaySpruce, &a, &bare);
    let more = s.positions.len() - spruce.vertices() - rings(&spruce);
    assert!(more <= 90, "{more}");
    // Thinning in autumn: fewer pixels (vertex alpha), a smaller crown.
    let thin = PlantLook {
        leaves: 0.3,
        autumn: 0.8,
        ..PlantLook::SUMMER
    };
    let mut t = MeshArrays::default();
    draw_close(&mut t, &model, Species::Beech, &a, &thin);
    let CrownForm::Leaves { opacity, .. } = crown_form(Species::Beech, &thin) else {
        panic!("leaves")
    };
    assert!(t.colors.iter().any(|c| (c[3] - opacity).abs() < 1e-6));
    let mut full = MeshArrays::default();
    draw_close(&mut full, &model, Species::Beech, &a, &PlantLook::SUMMER);
    let width = |m: &MeshArrays| {
        m.positions
            .iter()
            .map(|p| Vec2::new(p[0], p[2]).length())
            .fold(0.0f32, f32::max)
    };
    assert!(width(&t) < width(&full));
}

/// The near mesh of a chunk with a close model in it carries every
/// vertex's foot, and which plants have one.
#[test]
fn near_meshes_carry_the_feet() {
    let plants = NearPlants {
        plants: vec![
            NearPlant {
                sp: Species::Beech,
                at: at(Vec3::new(5.0, 1.0, 5.0), 0.2),
                look: PlantLook::SUMMER,
            },
            NearPlant {
                sp: Species::Birch,
                at: at(Vec3::new(-5.0, 1.0, 5.0), 0.2),
                look: PlantLook::SUMMER,
            },
        ],
        ..Default::default()
    };
    let m = plants.build();
    assert_eq!(m.uvs_b.len(), m.positions.len());
    let mut beech = MeshArrays::default();
    crate::flora::plant(
        &mut beech,
        Species::Beech,
        &plants.plants[0].at,
        &PlantLook::SUMMER,
        Detail::Near,
    );
    let n = beech.positions.len();
    for (i, f) in m.uvs_b.iter().enumerate() {
        let f = crate::tree_path::decode(*f);
        let x = if i < n { 5.0 } else { -5.0 };
        assert_eq!((f.at, f.close), (Vec2::new(x, 5.0), i < n));
    }
    // Only birches: no feet at all.
    let birches = NearPlants {
        plants: vec![plants.plants[1]],
        ..Default::default()
    };
    assert!(birches.build().uvs_b.is_empty());
}

/// Through the app's glue: a chunk with beeches 30 m and 120 m from the
/// ride's camera at High gets a close mesh with the near tree only, the
/// near mesh with both and their feet, the radius at the range and the
/// tree material the camera and the radii; off by the console, the close
/// mesh goes and the radius is 0 (all basic).
#[test]
fn trees_at_30_and_120_m_are_drawn_close_and_basic() {
    let tree = |x: f32| NearPlant {
        sp: Species::Beech,
        at: at(Vec3::new(x, 0.0, 0.0), 0.5),
        look: PlantLook::SUMMER,
    };
    let near = NearPlants {
        plants: vec![tree(30.0), tree(120.0)],
        ..Default::default()
    };
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<SeeThroughMaterial>()
        .init_resource::<ClosePlants>()
        .init_resource::<crate::tree_path::TreeMaterials>()
        .init_resource::<crate::world_globals::WorldGlobals>()
        .insert_resource(crate::quality::RenderQuality(QualityPreset::of(
            QualityLevel::High,
        )))
        .add_systems(
            Update,
            (crate::vegetation::lazy_plants, close_plants).chain(),
        )
        .add_systems(PostUpdate, close_view);
    let material = app
        .world_mut()
        .resource_mut::<Assets<SeeThroughMaterial>>()
        .add(crate::see_through::see_through(StandardMaterial::default()));
    let eye = Vec3::new(0.0, 1.6, 0.0);
    app.world_mut().spawn((
        Camera3d::default(),
        Camera::default(),
        crate::camera::FollowCamera,
        Transform::from_translation(eye),
        GlobalTransform::from_translation(eye),
    ));
    let chunk = app
        .world_mut()
        .spawn((
            LazyPlants::near(near.clone(), material.clone()),
            GlobalTransform::IDENTITY,
        ))
        .id();
    for _ in 0..3 {
        app.update();
    }
    let w = app.world();
    assert!(w.get::<Mesh3d>(chunk).is_some(), "the near mesh");
    let state = w.resource::<ClosePlants>();
    assert_eq!(state.r_m, 70.0);
    assert_eq!(state.shadow_m, 40.0);
    assert_eq!((state.drawn, state.candidates), (1, 1));
    let child = w.get::<CloseChild>(chunk).expect("a close mesh").0;
    let cm = w.get::<CloseMesh>(child).unwrap();
    assert_eq!(cm.members, vec![0]);
    assert!(w.get::<Mesh3d>(child).is_some(), "built in the frame");
    assert_eq!(w.get::<ChildOf>(child).unwrap().parent(), chunk);
    // The materials: the close one marked; the camera and radii for both.
    let mats = w.resource::<Assets<SeeThroughMaterial>>();
    let close_mat = &w
        .get::<MeshMaterial3d<SeeThroughMaterial>>(child)
        .unwrap()
        .0;
    assert_eq!(mats.get(close_mat).unwrap().extension.close_side.x, 1.0);
    assert_eq!(mats.get(&material).unwrap().extension.close_side.x, 0.0);
    assert_eq!(
        w.resource::<crate::world_globals::WorldGlobals>().close,
        Vec4::new(eye.x, eye.z, 70.0, 40.0)
    );
    // What the shader then draws: the tree at 30 m close, at 120 m basic.
    assert_eq!(basic_share(30.0, state.r_m, BAND_M), 0.0);
    assert_eq!(basic_share(120.0, state.r_m, BAND_M), 1.0);
    // Off: no close mesh, the radius 0 (the basic models draw all).
    app.world_mut().resource_mut::<ClosePlants>().forced = Some(false);
    app.update();
    app.update();
    let w = app.world();
    assert!(w.get::<CloseChild>(chunk).is_none());
    assert!(w.get_entity(child).is_err());
    assert_eq!(w.resource::<ClosePlants>().r_m, 0.0);
    assert_eq!(
        w.resource::<crate::world_globals::WorldGlobals>().close.z,
        0.0
    );
}

/// The frame of a jump draws the basic models everywhere: the new place
/// has no close meshes yet, its trees would be holes.
#[test]
fn a_jump_draws_the_basic_models_for_its_frame() {
    let state = ClosePlants {
        r_m: 70.0,
        shadow_m: 40.0,
        ..Default::default()
    };
    let at = Vec3::new(100.0, 5.0, 40.0);
    let near = at + Vec3::X * 2.0;
    assert_eq!(drawn_radii(&state, Some(at), near), (70.0, 40.0));
    let far = at + Vec3::X * 500.0;
    assert_eq!(drawn_radii(&state, Some(at), far), (0.0, 0.0));
    assert_eq!(drawn_radii(&state, None, at), (0.0, 0.0));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn urgent_and_background_builds_keep_the_requested_members() {
    use bevy::tasks::{ComputeTaskPool, TaskPool, block_on};

    AsyncComputeTaskPool::get_or_init(TaskPool::new);
    ComputeTaskPool::get_or_init(TaskPool::new);
    let mut group = NearPlants::default();
    for (i, sp) in CLOSE_SPECIES.into_iter().enumerate() {
        group.plants.push(NearPlant {
            sp,
            at: at(Vec3::X * (i as f32 * 7.0), 0.3),
            look: PlantLook::SUMMER,
        });
    }
    let plants = Arc::new(group);
    let members = [0, 2];
    let direct = TreeArrays::of(build_close(&plants, &members));
    let jobs = [false, true].map(|urgent| build_ahead(&plants, &members, urgent));
    drop(plants);
    let bytes = |a: TreeArrays| {
        std::iter::once(a.mesh)
            .chain(a.thin)
            .map(|arrays| {
                let mesh = arrays.mesh();
                (
                    mesh.create_packed_vertex_buffer_data(),
                    mesh.get_index_buffer_bytes().unwrap().to_vec(),
                )
            })
            .collect::<Vec<_>>()
    };
    let info = direct.info;
    let expected = bytes(direct);
    for job in jobs {
        let result = block_on(job);
        assert_eq!(result.info, info);
        assert_eq!(bytes(result), expected);
    }
}
