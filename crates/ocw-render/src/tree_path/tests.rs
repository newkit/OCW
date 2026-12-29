use super::*;
use crate::flora::{PlantAt, PlantLook};
use crate::see_through::{SeeThroughFade, keep, see_through, with_crown_alpha};
use crate::vegetation::{LazyPlants, NearPlant, NearPlants};
use ocw_world::flora::Species;

/// A seeded sequence of numbers in 0 – 1.
struct Seq(u64);

impl Seq {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn within(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
}

fn globals(eye: Vec3, focus: Option<Vec3>, r: f32, shadow: f32, sway: f32) -> WorldGlobals {
    WorldGlobals {
        close: Vec4::new(eye.x, eye.z, r, shadow),
        focus: crate::see_through::focus_uniform(focus),
        wind: Vec4::new(1.0, sway, 0.0, 0.0),
        ..Default::default()
    }
}

/// Which of the 16 dither pixels of a tree the shader's own test keeps.
fn kept(share: f32, close_side: bool, keep: f32) -> usize {
    (0..16)
        .map(|t| (t as f32 + 0.5) / 16.0)
        .filter(|t| if close_side { share < *t } else { share >= *t } && keep >= *t)
        .count()
}

fn shares(f: &Foot, g: &WorldGlobals) -> f32 {
    share_of(f, g.close.z, crate::close_plants::BAND_M, g)
}

#[test]
fn a_foot_comes_back_from_its_code() {
    let mut s = Seq(3);
    for i in 0..2000 {
        let foot = Vec3::new(s.within(-140.0, 140.0), 3.0, s.within(-140.0, 140.0));
        let reach = s.within(0.0, 14.0);
        let close = i % 2 == 0;
        let f = decode(encode(foot, reach, close));
        assert!(f.at.distance(foot.xz()) < 2e-3, "{foot} {f:?}");
        assert_eq!(f.close, close);
        assert!(f.reach_m >= reach, "{reach} {f:?}");
        assert!(f.reach_m.is_infinite() || f.reach_m < reach + REACH_STEP_M + 1e-3);
        // The foot is the same with another reach: the basic and the close
        // model of a tree change over together, to the bit.
        assert_eq!(decode(encode(foot, 9.0, true)).at, f.at);
    }
    assert!(
        decode(encode(Vec3::ZERO, 50.0, false))
            .reach_m
            .is_infinite()
    );
}

/// The rule of O4a: a tree on the solid path has no pixel the test would
/// have dropped, a hidden one none it would have drawn – for lenses,
/// riders, radii and winds of all kinds, on both levels – and no tree is
/// left out between the two pipelines.
#[test]
fn a_solid_tree_has_no_pixel_to_test() {
    let fade = SeeThroughFade::default();
    let mut s = Seq(17);
    let mut seen = HashMap::new();
    for _ in 0..60_000 {
        let eye = Vec3::new(
            s.within(-20.0, 20.0),
            s.within(1.0, 12.0),
            s.within(-20.0, 20.0),
        );
        let far = if s.next() < 0.2 { 300.0 } else { 15.0 };
        let focus = (s.next() < 0.8).then(|| {
            eye + Vec3::new(
                s.within(-far, far),
                s.within(-8.0, 1.0),
                s.within(-far, far),
            )
        });
        let sway = s.next();
        let r = s.within(0.0, 80.0);
        let g = globals(eye, focus, r, r.min(40.0), sway);
        let foot = Foot {
            at: Vec2::new(s.within(-120.0, 120.0), s.within(-120.0, 120.0)),
            reach_m: REACH_STEP_M * (1.0 + (s.next() * 6.0).floor()),
            close: s.next() < 0.7,
        };
        let close_side = foot.close && s.next() < 0.5;
        let alpha = if s.next() < 0.2 { s.next() } else { 1.0 };
        let share = shares(&foot, &g);
        // A pixel of the tree: within its reach, blown downwind.
        let a = s.within(0.0, std::f32::consts::TAU);
        let d = s.next() * foot.reach_m;
        let h = s.within(0.0, 30.0);
        let blown = crate::see_through::sway_offset(h, 9.0, sway, s.within(0.0, 7.0));
        assert!(blown <= SWAY_M * sway + 1e-4);
        let p = Vec3::new(foot.at.x + d * a.cos() + blown, h, foot.at.y + d * a.sin());
        let k = keep(p, eye, g.focus, &fade).min(alpha);
        let solid = path_of(&foot, alpha, close_side, eye, &g, 0.0);
        let tested = path_of(&foot, alpha, close_side, eye, &g, 1.0);
        let pixels = kept(share, close_side, k);
        match solid {
            TreePath::Solid => assert_eq!(pixels, 16, "{foot:?} {eye} {focus:?} at {p}"),
            TreePath::Hidden => assert_eq!(pixels, 0, "{foot:?} {eye}"),
            // The solid pipeline leaves it out: the tested one draws it.
            TreePath::Tested => assert_eq!(tested, TreePath::Tested),
        }
        *seen.entry(solid).or_insert(0) += 1;
        // The shadow, by its own radius.
        let share = share_of(&foot, g.close.w, crate::close_plants::SHADOW_BAND_M, &g);
        let cast = kept(share, close_side, alpha);
        match shadow_path_of(&foot, alpha, close_side, &g, 0.0) {
            TreePath::Solid => assert_eq!(cast, 16),
            TreePath::Hidden => assert_eq!(cast, 0),
            TreePath::Tested => assert_eq!(
                shadow_path_of(&foot, alpha, close_side, &g, 1.0),
                TreePath::Tested
            ),
        }
    }
    for p in [TreePath::Hidden, TreePath::Solid, TreePath::Tested] {
        assert!(seen[&p] > 3000, "{seen:?}");
    }
}

/// At the edges of the band: within `R` less the band the basic model is
/// left out whole and the close one drawn whole, beyond `R` the other way
/// round, and only in the band both are tested.
#[test]
fn only_the_trees_in_the_band_are_tested() {
    let eye = Vec3::new(0.0, 2.0, 0.0);
    let g = globals(eye, None, 70.0, 40.0, 0.0);
    let at = |d: f32| Foot {
        at: Vec2::new(d, 0.0),
        reach_m: 4.5,
        close: true,
    };
    let paths = |d: f32| [false, true].map(|close| path_of(&at(d), 1.0, close, eye, &g, 0.0));
    use TreePath::*;
    for d in [20.0, 50.0, 64.0, 64.1] {
        assert_eq!(paths(d), [Hidden, Solid], "{d}");
    }
    for d in [64.3, 67.0, 69.7] {
        assert_eq!(paths(d), [Tested, Tested], "{d}");
    }
    for d in [69.9, 70.0, 90.0, 300.0] {
        assert_eq!(paths(d), [Solid, Hidden], "{d}");
    }
    // Next to the lens: the close model is tested, the basic one still not.
    assert_eq!(paths(8.0), [Hidden, Tested]);
    // A bare crown is tested wherever it is drawn.
    assert_eq!(path_of(&at(200.0), 0.4, false, eye, &g, 0.0), Tested);
    assert_eq!(path_of(&at(30.0), 0.4, false, eye, &g, 0.0), Hidden);
    // The shadows change over at their own radius,
    let shadow = |d: f32| [false, true].map(|c| shadow_path_of(&at(d), 1.0, c, &g, 0.0));
    // at once: every tree casts one of its two models, and none is tested.
    for d in [35.0, 39.0, 39.999] {
        assert_eq!(shadow(d), [Hidden, Solid], "{d}");
    }
    for d in [40.0, 40.001, 41.0] {
        assert_eq!(shadow(d), [Solid, Hidden], "{d}");
    }
    // The lens does not matter there.
    assert_eq!(shadow(5.0), [Hidden, Solid]);
}

/// A mesh [`needs_test`] says no to has no tree to test: without a twin
/// nothing is missing.
#[test]
fn a_mesh_without_a_twin_has_no_tree_to_test() {
    let mut s = Seq(5);
    let (mut yes, mut no) = (0, 0);
    for _ in 0..4000 {
        let mid = Vec2::new(s.within(-400.0, 400.0), s.within(-400.0, 400.0));
        let feet: Vec<Foot> = (0..40)
            .map(|_| Foot {
                at: mid + Vec2::new(s.within(-100.0, 100.0), s.within(-100.0, 100.0)),
                reach_m: REACH_STEP_M * (1.0 + (s.next() * 6.0).floor()),
                close: s.next() < 0.7,
            })
            .collect();
        let lo = feet.iter().fold(Vec2::INFINITY, |a, f| a.min(f.at));
        let hi = feet.iter().fold(Vec2::NEG_INFINITY, |a, f| a.max(f.at));
        let info = TreeInfo {
            lo,
            hi,
            feet: true,
            always: false,
            reach_m: feet.iter().map(|f| f.reach_m).fold(0.0, f32::max),
        };
        let eyes: Vec<Vec3> = (0..2)
            .map(|_| Vec3::new(s.within(-60.0, 60.0), 5.0, s.within(-60.0, 60.0)))
            .collect();
        let focus = Vec3::new(s.within(-300.0, 300.0), 1.5, s.within(-300.0, 300.0));
        let g = globals(eyes[0], Some(focus), s.within(0.0, 70.0), 30.0, s.next());
        if needs_test((lo, hi), &info, &eyes, &g, MARGIN_M) {
            yes += 1;
            continue;
        }
        no += 1;
        for f in &feet {
            for side in [false, true] {
                for eye in &eyes {
                    let p = path_of(f, 1.0, side, *eye, &g, 1.0);
                    assert_ne!(p, TreePath::Tested, "{f:?} {eye} {focus}");
                }
                assert_ne!(shadow_path_of(f, 1.0, side, &g, 1.0), TreePath::Tested);
            }
        }
    }
    assert!(yes > 500 && no > 500, "{yes} {no}");
}

fn look(leaves: f32) -> PlantLook {
    PlantLook {
        leaves,
        ..PlantLook::SUMMER
    }
}

fn plant(sp: Species, x: f32, z: f32, leaves: f32) -> NearPlant {
    NearPlant {
        sp,
        at: PlantAt {
            base: Vec3::new(x, 0.0, z),
            scale: 1.2,
            turn: 0.9,
            shade: 0.4,
            hue: 0.5,
            pick: 0.3,
        },
        look: look(leaves),
    }
}

/// The vertex stage judges a triangle by one of its vertices: all three
/// must carry the same foot and the same side of the opacity's limit, for
/// every species, level and season.
#[test]
fn every_triangle_is_judged_as_one() {
    for sp in Species::ALL {
        for leaves in [0.0, 0.3, 0.7, 1.0] {
            // A beech beside it: the mesh has feet.
            let plants = NearPlants {
                plants: vec![
                    plant(sp, 10.0, -20.0, leaves),
                    plant(Species::Beech, -40.0, 5.0, leaves),
                ],
                ..Default::default()
            };
            let close = crate::close_plants::build_close(&plants, &[0, 1]);
            for (what, m) in [
                ("near", plants.build()),
                ("far", plants.build_far()),
                ("close", close),
            ] {
                assert_eq!(what != "far", !m.uvs_b.is_empty(), "{sp:?} {what}");
                for t in m.indices.chunks(3) {
                    let [a, b, c] = [t[0], t[1], t[2]].map(|i| i as usize);
                    if !m.uvs_b.is_empty() {
                        assert_eq!(m.uvs_b[a], m.uvs_b[b]);
                        assert_eq!(m.uvs_b[a], m.uvs_b[c]);
                    }
                    let see = |i: usize| m.colors[i][3] < LAST;
                    assert!(see(a) == see(b) && see(a) == see(c), "{sp:?} {what}");
                }
                for (p, c) in m.positions.iter().zip(&m.uvs_b) {
                    let f = decode(*c);
                    assert!(f.at.distance(Vec2::new(p[0], p[2])) <= f.reach_m + 1e-2);
                }
                let info = TreeInfo::of(&m);
                assert_eq!(
                    info.always,
                    m.colors.iter().any(|c| c[3] < LAST),
                    "{sp:?} {what}: no plant is wider than the codes"
                );
                the_split_keeps_every_triangle(m);
            }
        }
    }
}

/// Splitting a mesh moves its see-through triangles to a mesh of their own
/// and loses, doubles or bends none; the browser's stays whole.
fn the_split_keeps_every_triangle(m: MeshArrays) {
    let triangles = |m: &MeshArrays| {
        let mut v: Vec<String> = m
            .indices
            .chunks(3)
            .map(|t| {
                let corner = |i: u32| {
                    let i = i as usize;
                    let b = m.uvs_b.get(i);
                    format!(
                        "{:?} {:?} {:?} {:?} {b:?}",
                        m.positions[i], m.normals[i], m.colors[i], m.uvs[i]
                    )
                };
                format!("{} {} {}", corner(t[0]), corner(t[1]), corner(t[2]))
            })
            .collect();
        v.sort();
        v
    };
    let before = triangles(&m);
    let vertices = m.positions.len();
    let see = |m: &MeshArrays| m.colors.iter().filter(|c| c[3] < LAST).count();
    let (seen, all) = (see(&m), m.colors.len());
    let whole = TreeArrays::split(m, false);
    assert!(whole.thin.is_none() && whole.info.always == (seen > 0));
    let t = TreeArrays::split(whole.mesh, true);
    assert_eq!(t.vertices(), vertices);
    assert_eq!(t.thin.is_some(), seen > 0 && seen < all);
    if let Some(thin) = &t.thin {
        assert!(!t.info.always && see(&t.mesh) == 0);
        assert_eq!(see(thin), thin.colors.len());
    }
    let mut after = triangles(&t.mesh);
    after.extend(t.thin.iter().flat_map(triangles));
    after.sort();
    assert!(before == after);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn worker_upload_preserves_both_tree_paths() {
    let m = MeshArrays {
        positions: (0..6).map(|i| [i as f32, 1.0, 0.0]).collect(),
        normals: vec![[0.0, 1.0, 0.0]; 6],
        colors: (0..6)
            .map(|i| [0.2, 0.5, 0.3, if i < 3 { 1.0 } else { 0.5 }])
            .collect(),
        uvs: vec![[0.0, 1.0]; 6],
        indices: (0..6).collect(),
        ..Default::default()
    };
    let direct = TreeArrays::of(m.clone());
    let worker = TreeArrays::for_upload(m);
    assert_eq!(direct.info, worker.info);
    assert_eq!(worker.vertices(), 6);
    let check = |a: MeshArrays, b: MeshArrays| {
        assert!(b.packed.is_some());
        let (a, b) = (a.mesh(), b.mesh());
        assert_eq!(
            a.create_packed_vertex_buffer_data(),
            b.create_packed_vertex_buffer_data()
        );
        assert_eq!(a.get_index_buffer_bytes(), b.get_index_buffer_bytes());
    };
    check(direct.mesh, worker.mesh);
    check(direct.thin.unwrap(), worker.thin.unwrap());
}

/// The start compiles both pipelines for every layout the tiles' trees
/// have (`warmup::SPECIMENS`), so the first tree that comes to the other
/// one does not stop the picture.
#[test]
fn the_warm_up_has_both_pipelines_for_every_tree_mesh() {
    use crate::warmup::{SPECIMENS, SpecimenMaterial::*, specimen_mesh, tests::attr_set};
    let formats = |m: &Mesh| {
        let mut v: Vec<String> = m
            .attributes()
            .map(|(a, _)| format!("{:?} {:?}", a.id, a.format))
            .collect();
        v.sort();
        v
    };
    let plants = NearPlants {
        plants: vec![plant(Species::Beech, 0.3, 0.7, 0.3)],
        ..Default::default()
    };
    let near = plants.build().mesh();
    let far = plants.build_far().mesh();
    let close = crate::close_plants::build_close(&plants, &[0]).mesh();
    for (mesh, ranged) in [(near, true), (far, true), (close, false)] {
        for material in [TreeSolid, TreeTested] {
            assert!(
                SPECIMENS.iter().any(|s| s.material == material
                    && s.ranged == ranged
                    && formats(&specimen_mesh(s)) == formats(&mesh)),
                "{material:?} {:?}",
                attr_set(&mesh)
            );
        }
    }
}

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        crate::frame_load::FrameLoadPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<SeeThroughMaterial>()
    .init_resource::<WorldGlobals>()
    .init_resource::<crate::camera::CameraFocus>()
    .init_resource::<crate::close_plants::ClosePlants>()
    .init_resource::<TreeMaterials>()
    .insert_resource(crate::quality::RenderQuality(
        crate::quality::QualityPreset::of(crate::quality::QualityLevel::High),
    ))
    .add_systems(
        Update,
        (
            crate::vegetation::lazy_plants,
            crate::close_plants::close_plants,
        )
            .chain(),
    )
    .add_systems(
        PostUpdate,
        (
            (
                crate::see_through::update_focus,
                crate::close_plants::close_view,
            ),
            choose,
        )
            .chain(),
    );
    app
}

fn base(app: &mut App) -> Handle<SeeThroughMaterial> {
    app.world_mut()
        .resource_scope(|w, mut paths: Mut<TreeMaterials>| {
            let mut a = w.resource_mut::<Assets<SeeThroughMaterial>>();
            let h = a.add(with_crown_alpha(see_through(StandardMaterial::default())));
            paths.prepare(&mut a, &h);
            h
        })
}

fn camera(app: &mut App, at: Vec3) -> Entity {
    app.world_mut()
        .spawn((
            Camera3d::default(),
            Camera::default(),
            crate::camera::FollowCamera,
            Transform::from_translation(at),
            GlobalTransform::from_translation(at),
        ))
        .id()
}

fn put(app: &mut App, camera: Entity, at: Vec3) {
    let mut e = app.world_mut().entity_mut(camera);
    e.insert((
        Transform::from_translation(at),
        GlobalTransform::from_translation(at),
    ));
    app.world_mut()
        .resource_mut::<crate::camera::CameraFocus>()
        .0 = Some(at + Vec3::new(5.0, -1.0, 0.0));
}

/// Solid?, and the side of the twin (0 basic, 1 close) if it has one.
fn how(app: &App, e: Entity) -> (bool, Option<f32>) {
    let w = app.world();
    let mats = w.resource::<Assets<SeeThroughMaterial>>();
    let of = |e: Entity| {
        mats.get(&w.get::<MeshMaterial3d<SeeThroughMaterial>>(e).unwrap().0)
            .unwrap()
            .clone()
    };
    let twin = w.get::<Twin>(e).map(|t| {
        assert_eq!(w.get::<ChildOf>(t.0).unwrap().parent(), e);
        assert_eq!(w.get::<Mesh3d>(t.0), w.get::<Mesh3d>(e), "the same mesh");
        // The solid one casts for all of its trees: no shadow drawn twice.
        assert!(w.get::<NotShadowCaster>(t.0).is_some());
        assert!(w.get::<NotShadowCaster>(e).is_none());
        let m = of(t.0);
        assert!(!m.extension.solid && m.extension.close_side.w == 1.0);
        m.extension.close_side.x
    });
    (of(e).extension.solid, twin)
}

/// Through the app's systems: riding past a wood the far trees stay on the
/// solid pipeline, a chunk gets its twin before the camera is near and
/// loses it behind it, the close trees have theirs – and in none of the
/// frames a material changes (what O5 removed) nor a mesh is built or
/// touched for it (O1, O7).
#[test]
fn a_ride_past_a_wood_changes_no_material() {
    let mut app = app();
    let trees = base(&mut app);
    let wood = |x: f32| NearPlants {
        plants: (0..30)
            .map(|i| {
                let i = i as f32;
                plant(
                    Species::NorwaySpruce,
                    x + (i * 7.3) % 90.0 - 45.0,
                    12.0 + i * 2.5,
                    1.0,
                )
            })
            .collect(),
        ..Default::default()
    };
    let spawn = |app: &mut App, x: f32| {
        app.world_mut()
            .spawn((
                LazyPlants::near(wood(0.0), trees.clone()),
                GlobalTransform::from_translation(Vec3::new(x, 0.0, 0.0)),
            ))
            .id()
    };
    let (near, ahead) = (spawn(&mut app, 0.0), spawn(&mut app, 200.0));
    let far_info = TreeInfo::of(&wood(0.0).build_far());
    let far = app
        .world_mut()
        .spawn((
            FarTrees,
            TreeMesh {
                base: trees.clone(),
                info: far_info,
                thin: None,
            },
            Mesh3d(Handle::default()),
            MeshMaterial3d(trees.clone()),
            GlobalTransform::from_translation(Vec3::new(400.0, 0.0, 0.0)),
        ))
        .id();
    let cam = camera(&mut app, Vec3::new(0.0, 2.0, 0.0));
    put(&mut app, cam, Vec3::new(0.0, 2.0, 0.0));
    for _ in 0..4 {
        app.update();
    }
    assert!(how(&app, near).0 && how(&app, near).1.is_some());
    assert_eq!(how(&app, ahead), (true, None), "200 m ahead");
    assert_eq!(how(&app, far), (true, None));
    let close = app
        .world()
        .get::<crate::close_plants::CloseChild>(near)
        .unwrap()
        .0;
    assert_eq!(how(&app, close), (true, Some(1.0)));
    let ids = |app: &App| {
        let mut v: Vec<_> = app
            .world()
            .resource::<Assets<SeeThroughMaterial>>()
            .ids()
            .collect();
        v.sort();
        v
    };
    let made = ids(&app);
    let mut swapped = 0;
    let mut had = how(&app, ahead).1.is_some();
    for i in 0..300 {
        put(&mut app, cam, Vec3::new(i as f32, 2.0, 0.0));
        app.update();
        let load = app.world().resource::<crate::frame_load::FrameLoad>();
        assert_eq!(load.materials, 0, "frame {i}");
        let now = how(&app, ahead).1.is_some();
        swapped += usize::from(now != had);
        had = now;
        // No tree of the chunk ahead needs the test before it has its twin.
        assert!(now || i < 95, "{i}");
    }
    assert_eq!(swapped, 1, "the chunk gets its twin once");
    assert_eq!(how(&app, near), (true, None), "300 m behind");
    assert_eq!(how(&app, far), (true, None), "a far mesh stays solid");
    assert_eq!(ids(&app), made, "no material made on the way");
    // `plants.test all`: as before O4a.
    app.world_mut().resource_mut::<TreeMaterials>().mode = Mode::All;
    app.update();
    app.update();
    for e in [near, ahead, far] {
        assert_eq!(how(&app, e), (false, None));
        assert_eq!(
            app.world()
                .get::<MeshMaterial3d<SeeThroughMaterial>>(e)
                .unwrap()
                .0,
            trees
        );
    }
}

/// A far mesh between a camera far away and the rider is tested whole
/// while the line of sight crosses it; one with bare crowns gives them to
/// a twin.
#[test]
fn far_meshes_are_tested_for_long_lines_of_sight_and_bare_crowns() {
    let mut app = app();
    let trees = base(&mut app);
    let spawn = |app: &mut App, beech: f32, x: f32| {
        let m = NearPlants {
            plants: vec![
                plant(Species::NorwaySpruce, 0.0, 0.0, 1.0),
                plant(Species::Beech, 30.0, 20.0, beech),
            ],
            ..Default::default()
        }
        .build_far();
        let base = trees.clone();
        let parts = app
            .world_mut()
            .resource_scope(|_, mut meshes: Mut<Assets<Mesh>>| {
                TreeArrays::of(m).components(&mut meshes, base, "plants far")
            });
        app.world_mut()
            .spawn((
                FarTrees,
                parts,
                MeshMaterial3d(trees.clone()),
                GlobalTransform::from_translation(Vec3::new(x, 0.0, 0.0)),
            ))
            .id()
    };
    let green = spawn(&mut app, 1.0, 200.0);
    let bare = spawn(&mut app, 0.0, 600.0);
    let cam = camera(&mut app, Vec3::new(0.0, 40.0, 0.0));
    put(&mut app, cam, Vec3::new(0.0, 40.0, 0.0));
    app.update();
    app.update();
    assert_eq!(how(&app, green), (true, None));
    // The winter beech's crown: a mesh beside the solid one, on the tested
    // pipeline as before O4a.
    assert_eq!(how(&app, bare), (true, None));
    assert!(app.world().get::<Thin>(green).is_none());
    let crown = app.world().get::<Thin>(bare).unwrap().0;
    let w = app.world();
    assert_eq!(w.get::<ChildOf>(crown).unwrap().parent(), bare);
    assert_eq!(
        w.get::<MeshMaterial3d<SeeThroughMaterial>>(crown)
            .unwrap()
            .0,
        trees
    );
    let meshes = w.resource::<Assets<Mesh>>();
    let count = |e: Entity| {
        meshes
            .get(&w.get::<Mesh3d>(e).unwrap().0)
            .unwrap()
            .count_vertices()
    };
    assert!(count(crown) > 0 && count(bare) > 0);
    // A drone looks at the rider from 400 m, over the spruces.
    let focus = |app: &mut App, x: f32| {
        app.world_mut()
            .resource_mut::<crate::camera::CameraFocus>()
            .0 = Some(Vec3::new(x, 1.5, 0.0));
        app.update();
        app.update();
    };
    focus(&mut app, 400.0);
    assert_eq!(how(&app, green), (false, None), "whole: it has no feet");
    focus(&mut app, 5.0);
    assert_eq!(how(&app, green), (true, None));
}

/// Through the app's systems: where a chunk's near and far mesh fade into
/// each other (230 – 310 m) both are on the pipeline that shares the pixels
/// between them – both were drawn in full, one over the other, although the
/// text said they cross-fade (found in O4a) –, nearer and farther only one
/// is seen and it is solid; and the shader does the sharing.
#[test]
fn the_near_and_the_far_mesh_cross_fade() {
    use crate::vegetation::NEAR_FADE_M;
    let mut app = app();
    let trees = base(&mut app);
    // All on one side of the chunk: the two levels are judged from the
    // chunk's origin all the same, or neither would draw some pixels.
    let plants = NearPlants {
        plants: vec![plant(Species::NorwaySpruce, 80.0, 60.0, 1.0)],
        ..Default::default()
    };
    let far_mesh = app
        .world_mut()
        .resource_scope(|_, mut meshes: Mut<Assets<Mesh>>| {
            let m = TreeArrays::of(plants.build_far());
            m.components(&mut meshes, trees.clone(), "plants far")
        });
    let near = app
        .world_mut()
        .spawn((
            LazyPlants::near(plants, trees.clone()),
            GlobalTransform::IDENTITY,
            crate::quality::near_tree_range(),
        ))
        .id();
    let far = app
        .world_mut()
        .spawn((
            FarTrees,
            far_mesh,
            MeshMaterial3d(trees.clone()),
            GlobalTransform::IDENTITY,
            crate::quality::far_tree_range(None),
        ))
        .id();
    let range = |app: &App, e: Entity| app.world().get::<VisibilityRange>(e).unwrap().clone();
    let (a, b) = (range(&app, near), range(&app, far));
    assert!(!a.use_aabb && !b.use_aabb, "one distance for both");
    assert_eq!(a.end_margin, b.start_margin);
    let cam = camera(&mut app, Vec3::new(500.0, 2.0, 0.0));
    let mut shared = 0;
    // Riding towards it.
    for d in (0..=500).rev() {
        let d = d as f32;
        put(&mut app, cam, Vec3::new(d, 2.0, 0.0));
        app.update();
        // The near mesh is built on another thread, and this ride takes a
        // tenth of a second: wait for it, a busy machine is no fault.
        while app
            .world()
            .get::<crate::vegetation::LazyBuild>(near)
            .is_some_and(|b| !b.is_finished())
        {
            std::thread::yield_now();
        }
        if app.world().get::<Mesh3d>(near).is_none() {
            assert!(d > NEAR_FADE_M.end + 15.0, "{d} m: no near mesh yet");
            continue;
        }
        let fades = d > NEAR_FADE_M.start && d < NEAR_FADE_M.end;
        let (n, f) = (how(&app, near), how(&app, far));
        if fades {
            assert!(n.1.is_some(), "{d} m: the near trees by the twin");
            assert!(!f.0, "{d} m: the far mesh tested whole");
            shared += 1;
        } else if d > NEAR_FADE_M.end + 15.0 || (150.0..NEAR_FADE_M.start - 15.0).contains(&d) {
            assert_eq!((n, f), ((true, None), (true, None)), "{d} m");
        }
    }
    assert_eq!(shared, 79);
    let src = include_str!("../see_through.wesl");
    let fragment = &src[src.find("@fragment").unwrap()..];
    assert!(fragment.contains("visibility_range_dither(in.position, in.visibility_range_dither);"));
    let vertex = &src[..src.find("@fragment").unwrap()];
    assert!(vertex.contains("tested = tested || level != 0;"));
}

/// The rule for a mesh, and the browser's (no split crowns, no feet).
#[test]
fn a_mesh_is_drawn_solid_unless_something_in_it_needs_the_test() {
    let info = |feet, always| TreeInfo {
        feet,
        always,
        ..Default::default()
    };
    let d = |feet, always, needs| drawn(&info(feet, always), needs, Mode::Auto);
    use Drawn::*;
    assert_eq!(d(true, false, false), Solid);
    assert_eq!(d(false, false, false), Solid);
    assert_eq!(d(true, false, true), Both);
    assert_eq!(d(false, false, true), Tested);
    // Nothing but bare crowns, or the browser's whole mesh with some.
    for (feet, needs) in [(false, false), (false, true), (true, false), (true, true)] {
        assert_eq!(d(feet, true, needs), Tested);
    }
}

/// The two shaders and this file agree, and nothing of the solid pipeline
/// can drop a pixel: every `discard` stands in a block that `TREE_SOLID`
/// takes out.
#[test]
fn the_solid_shader_cannot_discard() {
    let lib = include_str!("../tree_path.wesl");
    let value = |name: &str| -> f32 {
        let at = lib.find(&format!("const {name}: f32 = ")).unwrap();
        let v = lib[at..].split(['=', ';']).nth(1).unwrap();
        v.split('/')
            .map(|p| p.trim().parse::<f32>().unwrap())
            .reduce(|a, b| a / b)
            .unwrap()
    };
    for (name, want) in [
        ("FIRST", FIRST),
        ("LAST", LAST),
        ("EPS_M", EPS_M),
        ("EPS_SHARE", EPS_SHARE),
        ("CODE_STEP", CODE_STEP),
        ("REACH_STEP_M", REACH_STEP_M),
        ("REACH_ANY", REACH_ANY as f32),
        ("SWAY_M", SWAY_M),
    ] {
        assert_eq!(value(name), want, "{name}");
    }
    assert!(!lib.contains("discard;"));
    for src in [
        include_str!("../see_through.wesl"),
        include_str!("../see_through_prepass.wesl"),
    ] {
        // The stack of open blocks; a line starting with `@if(…) {` opens
        // one under a condition.
        let mut open: Vec<bool> = Vec::new();
        let mut found = 0;
        // Functions only tested code calls.
        let mut tested_fn = false;
        for line in src.lines() {
            let code = line.split("//").next().unwrap();
            if let Some(f) = code.trim().strip_prefix("fn ") {
                tested_fn = f.starts_with("close_shadow(");
            }
            let solid_out = code.trim_start().starts_with("@if(") && code.contains("!TREE_SOLID");
            if code.contains("discard;") {
                found += 1;
                assert!(open.iter().any(|t| *t) || tested_fn, "{line}");
            }
            for c in code.chars() {
                match c {
                    '{' => open.push(solid_out),
                    '}' => {
                        open.pop();
                    }
                    _ => {}
                }
            }
        }
        assert!(found >= 2 && open.is_empty());
    }
    // `close_shadow` is called from inside such a block.
    let p = include_str!("../see_through_prepass.wesl");
    assert!(p.contains("@if(!TREE_SOLID) {\n    close_shadow(in);"));
}

/// What [`choose`] costs the main thread (`--ignored --nocapture`): a wood
/// as on High, 60 near and close meshes and 1500 far ones, the camera
/// riding.
#[test]
#[ignore = "prints a time"]
fn what_the_choice_costs() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<SeeThroughMaterial>()
        .init_resource::<WorldGlobals>()
        .init_resource::<TreeMaterials>()
        .add_systems(PostUpdate, choose);
    let trees = base(&mut app);
    let info = TreeInfo {
        lo: Vec2::splat(-100.0),
        hi: Vec2::splat(100.0),
        feet: true,
        always: false,
        reach_m: 6.0,
    };
    for i in 0..1560 {
        let far = i >= 60;
        let i = i as f32;
        let mut e = app.world_mut().spawn((
            TreeMesh {
                base: trees.clone(),
                info: TreeInfo { feet: !far, ..info },
                thin: None,
            },
            Mesh3d(Handle::default()),
            MeshMaterial3d(trees.clone()),
            GlobalTransform::from_translation(Vec3::new(
                (i * 37.0) % 600.0,
                0.0,
                (i * 91.0) % 600.0,
            )),
        ));
        if far {
            e.insert(FarTrees);
        }
    }
    let cam = app
        .world_mut()
        .spawn((
            Camera3d::default(),
            Camera::default(),
            GlobalTransform::default(),
        ))
        .id();
    let mut times = Vec::new();
    for i in 0..3000 {
        let at = Vec3::new(i as f32 * 0.2, 2.0, 100.0);
        *app.world_mut().get_mut::<GlobalTransform>(cam).unwrap() =
            GlobalTransform::from_translation(at);
        *app.world_mut().resource_mut::<WorldGlobals>() =
            globals(at, Some(at + Vec3::X * 5.0), 70.0, 40.0, 0.3);
        let t = std::time::Instant::now();
        app.world_mut().run_schedule(PostUpdate);
        times.push(t.elapsed().as_secs_f64() * 1e6);
    }
    times.sort_by(f64::total_cmp);
    println!(
        "choose: median {:.1} µs, p95 {:.1}, max {:.1}",
        times[1500], times[2850], times[2999]
    );
}
