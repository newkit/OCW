//! What a frame draws, counted for the frame-time recorder (spec 11.4.2
//! *Render counters*): triangles, meshes and draw calls of the main view
//! and the shadow maps, the plants in view by level, and the GPU memory.
//!
//! **How it counts.**
//!
//! - *Triangles and meshes* come from the visibility Bevy computed for the
//!   frame: every `Mesh3d` entity in an active 3D camera's
//!   `VisibleEntities` (the main view) and in a shadow-casting light's
//!   (each directional cascade, each point light face, each spot light: the
//!   shadow maps), each with its mesh's triangles. A mesh's triangles are
//!   taken in the render world when the mesh is extracted (its indices, or
//!   its vertices without indices: a list / 3, a strip − 2; lines and points
//!   0), so meshes kept only for the render world count too. Drawn by
//!   other pipelines (sky, clouds, precipitation, the UI) is not counted.
//! - *Draw calls* come from the vendored `bevy_render`'s counter
//!   (`render_phase::draw_count`, an OCW patch): every command a tracked
//!   render pass records, by its pass's class (main view / shadow / other),
//!   as `calls` (the CPU's commands) and `draws` (the draws they stand for:
//!   a multi-draw of n is n draws). They are those of the frame the render
//!   world finished last (one frame behind with pipelined rendering).
//! - *Plants* are the plant instances of the chunks in the main view by
//!   [`PlantLevel`] (a chunk entity carries [`PlantInstances`]): the near
//!   models, the far ones and a close level (none today – a later close
//!   tree level puts `PlantInstances { level: Close, .. }` on its entities
//!   and is counted with no change here). In the cross-fade band a chunk's
//!   near and far meshes both count.
//! - *GPU memory* is the vendored `bevy_render`'s sum of the textures and
//!   buffers the app made (`render_resource::gpu_allocated`).
//!
//! - *By kind* ([`by_kind`], `perf counters kinds`): the same sums split by
//!   what the meshes are ([`crate::mesh_kind`]: "roads", "roads far",
//!   "terrain", …), made only when asked.
//!
//! The entity sums cost a pass over the visible entities a frame, so they
//! run only while [`RenderCountsOn`] is set (the recorder's log, the
//! performance graph, `perf counters on`); the draw counts and the memory
//! are always there.

use std::any::TypeId;
use std::collections::HashMap;
use std::sync::Mutex;

use bevy::camera::visibility::{
    CascadesVisibleEntities, CubemapVisibleEntities, VisibleMeshEntities,
};
use bevy::mesh::PrimitiveTopology;
use bevy::prelude::*;

/// A plant chunk's level of detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlantLevel {
    /// The near models (up to `vegetation::NEAR_FADE_M`; the detail
    /// chunks' bananas and vines too).
    Near,
    /// The far models.
    Far,
    /// A close level nearer than the near models (detailed close trees; a
    /// later stage).
    Close,
}

/// How many plants a chunk entity draws, and at which level.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlantInstances {
    pub count: u32,
    pub level: PlantLevel,
}

/// The counts of the frame (see the module docs).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct RenderCounts {
    /// Whether the entity sums below were taken this frame.
    pub counted: bool,
    pub tris_main: u64,
    pub tris_shadow: u64,
    pub meshes_main: u32,
    /// Mesh entities summed over every shadow view (an entity in three
    /// cascades counts three times).
    pub meshes_shadow: u32,
    pub plants_near: u32,
    pub plants_far: u32,
    pub plants_close: u32,
    /// The draw calls of the frame the render world finished last: CPU
    /// commands and the draws they stand for, by class.
    pub calls_main: u32,
    pub calls_shadow: u32,
    pub calls_other: u32,
    pub draws_main: u32,
    pub draws_shadow: u32,
    pub draws_other: u32,
    /// The textures and buffers the app has made (bytes).
    pub gpu_bytes: u64,
}

/// Whether the entity sums are taken (they cost a pass a frame).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RenderCountsOn(pub bool);

/// The counting systems (Last): the recorder reads [`RenderCounts`] after.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct RenderCountsSet;

/// The triangles of every extracted mesh (filled in the render world).
static TRIANGLES: Mutex<Option<HashMap<AssetId<Mesh>, u32>>> = Mutex::new(None);

/// The triangles a mesh draws (see the module docs).
pub fn mesh_triangles(mesh: &Mesh) -> u32 {
    let n = match mesh.indices() {
        Some(i) => i.len(),
        None => mesh.count_vertices(),
    } as u32;
    match mesh.primitive_topology() {
        PrimitiveTopology::TriangleList => n / 3,
        PrimitiveTopology::TriangleStrip => n.saturating_sub(2),
        _ => 0,
    }
}

/// Notes a mesh's triangles (tests; the render world does it itself).
pub fn note_mesh(id: AssetId<Mesh>, mesh: &Mesh) {
    let mut t = TRIANGLES.lock().unwrap_or_else(|e| e.into_inner());
    t.get_or_insert_with(HashMap::new)
        .insert(id, mesh_triangles(mesh));
}

/// A mesh's triangles as last extracted (0: not known).
pub fn triangles_of(id: AssetId<Mesh>) -> u32 {
    TRIANGLES
        .lock()
        .ok()
        .and_then(|t| t.as_ref().and_then(|t| t.get(&id).copied()))
        .unwrap_or(0)
}

pub struct RenderCountsPlugin;

impl Plugin for RenderCountsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RenderCounts>()
            .init_resource::<RenderCountsOn>()
            .add_systems(Last, count_frame.in_set(RenderCountsSet));
        if let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) {
            use bevy::render::{Render, RenderSystems};
            render
                .add_systems(
                    Render,
                    note_extracted_meshes
                        .after(RenderSystems::ExtractCommands)
                        .before(RenderSystems::PrepareAssets),
                )
                .add_systems(Render, finish_draws.in_set(RenderSystems::Cleanup));
        }
    }
}

/// The meshes extracted this frame: their triangles (render world).
fn note_extracted_meshes(
    extracted: Option<
        Res<bevy::render::render_asset::ExtractedAssets<bevy::render::mesh::RenderMesh>>,
    >,
) {
    let Some(ex) = extracted else {
        return;
    };
    if ex.extracted.is_empty() && ex.removed.is_empty() {
        return;
    }
    let mut t = TRIANGLES.lock().unwrap_or_else(|e| e.into_inner());
    let t = t.get_or_insert_with(HashMap::new);
    for id in &ex.removed {
        t.remove(id);
    }
    for (id, mesh) in &ex.extracted {
        t.insert(*id, mesh_triangles(mesh));
    }
}

/// The frame's passes are recorded: its draw counts become the last ones.
fn finish_draws() {
    bevy::render::render_phase::draw_count::finish_frame();
}

/// What one view saw: triangles, meshes and plants by level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ViewSum {
    pub tris: u64,
    pub meshes: u32,
    pub plants: [u32; 3],
}

/// Sums `entities` with their mesh's triangles (`tris`) and plants.
pub fn sum_view<'a>(
    entities: impl IntoIterator<Item = &'a Entity>,
    mut of: impl FnMut(Entity) -> Option<(AssetId<Mesh>, Option<PlantInstances>)>,
    tris: &HashMap<AssetId<Mesh>, u32>,
) -> ViewSum {
    let mut s = ViewSum::default();
    for &e in entities {
        let Some((mesh, plants)) = of(e) else {
            continue;
        };
        s.meshes += 1;
        s.tris += u64::from(tris.get(&mesh).copied().unwrap_or(0));
        if let Some(p) = plants {
            let i = match p.level {
                PlantLevel::Near => 0,
                PlantLevel::Far => 1,
                PlantLevel::Close => 2,
            };
            s.plants[i] += p.count;
        }
    }
    s
}

/// What one kind of mesh draws in the main view and the shadow maps
/// ([`by_kind`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KindSum {
    pub kind: &'static str,
    pub tris_main: u64,
    pub meshes_main: u32,
    pub tris_shadow: u64,
    pub meshes_shadow: u32,
}

/// The last frame's sums split by mesh kind ([`crate::mesh_kind`]), the
/// most triangles (main and shadow) first: where a scene's triangles are.
/// A pass over every view's visible entities, on request only.
pub fn by_kind(world: &mut World) -> Vec<KindSum> {
    let mesh3d = TypeId::of::<Mesh3d>();
    let mut main: Vec<Entity> = Vec::new();
    let mut shadow: Vec<Entity> = Vec::new();
    let mut cameras = world
        .query_filtered::<(&Camera, &bevy::camera::visibility::VisibleEntities), With<Camera3d>>();
    for (cam, visible) in cameras.iter(world) {
        if cam.is_active {
            main.extend(visible.get(mesh3d).iter().copied());
        }
    }
    for cv in world.query::<&CascadesVisibleEntities>().iter(world) {
        for list in cv.entities.values().flatten() {
            shadow.extend(&list.entities);
        }
    }
    for cube in world.query::<&CubemapVisibleEntities>().iter(world) {
        for list in cube.iter() {
            shadow.extend(&list.entities);
        }
    }
    let mut spots = world.query_filtered::<&VisibleMeshEntities, Without<Camera>>();
    for list in spots.iter(world) {
        shadow.extend(&list.entities);
    }
    let mut sums: HashMap<&'static str, KindSum> = HashMap::new();
    for (list, casts) in [(main, false), (shadow, true)] {
        for e in list {
            let Some(id) = world.get::<Mesh3d>(e).map(|m| m.id()) else {
                continue;
            };
            let kind = crate::mesh_kind::kind_of(id);
            let s = sums
                .entry(kind)
                .or_insert_with(|| KindSum { kind, ..default() });
            let tris = u64::from(triangles_of(id));
            if casts {
                s.tris_shadow += tris;
                s.meshes_shadow += 1;
            } else {
                s.tris_main += tris;
                s.meshes_main += 1;
            }
        }
    }
    let mut out: Vec<KindSum> = sums.into_values().collect();
    out.sort_by(|a, b| {
        (b.tris_main + b.tris_shadow, a.kind).cmp(&(a.tris_main + a.tris_shadow, b.kind))
    });
    out
}

/// [`by_kind`] in one line: `kind triangles/meshes (+ shadow
/// triangles/meshes)`.
pub fn kinds_line(sums: &[KindSum]) -> String {
    sums.iter()
        .map(|s| {
            let mut t = format!("{} {}/{}", s.kind, s.tris_main, s.meshes_main);
            if s.meshes_shadow > 0 {
                t += &format!(" (+ shadow {}/{})", s.tris_shadow, s.meshes_shadow);
            }
            t
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[allow(clippy::type_complexity)] // a Bevy system
fn count_frame(
    on: Res<RenderCountsOn>,
    mut counts: ResMut<RenderCounts>,
    cameras: Query<(&Camera, &bevy::camera::visibility::VisibleEntities), With<Camera3d>>,
    cascades: Query<&CascadesVisibleEntities>,
    cubes: Query<&CubemapVisibleEntities>,
    spots: Query<&VisibleMeshEntities, Without<Camera>>,
    meshes: Query<(&Mesh3d, Option<&PlantInstances>)>,
) {
    let draws = bevy::render::render_phase::draw_count::last();
    let gpu = bevy::render::render_resource::gpu_allocated();
    let u = |v: u64| v.min(u64::from(u32::MAX)) as u32;
    use bevy::render::render_phase::draw_count::PassClass as P;
    let mut c = RenderCounts {
        calls_main: u(draws.calls(P::Main)),
        calls_shadow: u(draws.calls(P::Shadow)),
        calls_other: u(draws.calls(P::Other)),
        draws_main: u(draws.draws(P::Main)),
        draws_shadow: u(draws.draws(P::Shadow)),
        draws_other: u(draws.draws(P::Other)),
        gpu_bytes: gpu.total_bytes(),
        ..RenderCounts::default()
    };
    if on.0 {
        let guard = TRIANGLES.lock().unwrap_or_else(|e| e.into_inner());
        let empty = HashMap::new();
        let tris = guard.as_ref().unwrap_or(&empty);
        let of = |e: Entity| meshes.get(e).ok().map(|(m, p)| (m.id(), p.copied()));
        let mesh3d = TypeId::of::<Mesh3d>();
        for (cam, visible) in &cameras {
            if !cam.is_active {
                continue;
            }
            let s = sum_view(visible.get(mesh3d), of, tris);
            c.tris_main += s.tris;
            c.meshes_main += s.meshes;
            c.plants_near += s.plants[0];
            c.plants_far += s.plants[1];
            c.plants_close += s.plants[2];
        }
        let mut shadow = |list: &VisibleMeshEntities| {
            let s = sum_view(&list.entities, of, tris);
            c.tris_shadow += s.tris;
            c.meshes_shadow += s.meshes;
        };
        for cv in &cascades {
            for list in cv.entities.values().flatten() {
                shadow(list);
            }
        }
        for cube in &cubes {
            for list in cube.iter() {
                shadow(list);
            }
        }
        for list in &spots {
            shadow(list);
        }
        c.counted = true;
    }
    *counts = c;
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::RenderAssetUsages;
    use bevy::mesh::Indices;

    fn tri_mesh(tris: u32, indexed: bool) -> Mesh {
        let n = (tris * 3) as usize;
        let mut m = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; n]);
        if indexed {
            m.insert_indices(Indices::U32((0..n as u32).collect()));
        }
        m
    }

    #[test]
    fn a_mesh_counts_its_triangles_by_topology() {
        assert_eq!(mesh_triangles(&tri_mesh(7, true)), 7);
        assert_eq!(mesh_triangles(&tri_mesh(5, false)), 5);
        let mut strip = Mesh::new(
            PrimitiveTopology::TriangleStrip,
            RenderAssetUsages::default(),
        );
        strip.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 6]);
        assert_eq!(mesh_triangles(&strip), 4);
        let mut lines = Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default());
        lines.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 6]);
        assert_eq!(mesh_triangles(&lines), 0);
    }

    /// The vendored draw counter classes passes by Bevy's labels (its own
    /// tests are not run by the workspace's).
    #[test]
    fn draws_are_classed_by_the_passes_labels() {
        use bevy::render::render_phase::draw_count::PassClass as P;
        for (label, class) in [
            (Some("main_opaque_pass_3d"), P::Main),
            (Some("main_transparent_pass_3d"), P::Main),
            (Some("prepass"), P::Main),
            (Some("shadow_directional_light_0_cascade_1"), P::Shadow),
            (Some("main_opaque_pass_2d"), P::Other),
            (Some("ui"), P::Other),
            (None, P::Other),
        ] {
            assert_eq!(P::of_label(label), class, "{label:?}");
        }
    }

    #[test]
    fn a_view_sums_its_meshes_and_plants_by_level() {
        let a = AssetId::<Mesh>::from(bevy::asset::uuid::Uuid::from_u128(1));
        let b = AssetId::<Mesh>::from(bevy::asset::uuid::Uuid::from_u128(2));
        let tris: HashMap<AssetId<Mesh>, u32> = [(a, 100), (b, 1000)].into();
        let e: Vec<Entity> = (1..=5).map(|i| Entity::from_raw_u32(i).unwrap()).collect();
        let near = PlantInstances {
            count: 40,
            level: PlantLevel::Near,
        };
        let far = PlantInstances {
            count: 300,
            level: PlantLevel::Far,
        };
        let close = PlantInstances {
            count: 3,
            level: PlantLevel::Close,
        };
        let of = |x: Entity| match x.index().index() {
            1 => Some((a, None)),
            2 => Some((b, Some(near))),
            3 => Some((b, Some(far))),
            4 => Some((a, Some(close))),
            // Not a mesh any more (despawned since): left out.
            _ => None,
        };
        let s = sum_view(&e, of, &tris);
        assert_eq!(s.meshes, 4);
        assert_eq!(s.tris, 100 + 1000 + 1000 + 100);
        assert_eq!(s.plants, [40, 300, 3]);
        // An unknown mesh counts as a mesh without triangles.
        let s = sum_view(&e[..1], |_| Some((AssetId::default(), None)), &tris);
        assert_eq!((s.meshes, s.tris), (1, 0));
    }

    /// The counts in an app without a render world: the entity sums only
    /// while on, from the cameras' and lights' visible lists.
    #[test]
    fn the_frame_counts_the_cameras_and_shadow_views() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(RenderCountsPlugin);
        let mut meshes = Assets::<Mesh>::default();
        let small = meshes.add(tri_mesh(10, true));
        let big = meshes.add(tri_mesh(500, true));
        note_mesh(small.id(), &tri_mesh(10, true));
        note_mesh(big.id(), &tri_mesh(500, true));
        let w = app.world_mut();
        let tree = w
            .spawn((
                Mesh3d(big.clone()),
                PlantInstances {
                    count: 25,
                    level: PlantLevel::Near,
                },
            ))
            .id();
        let road = w.spawn(Mesh3d(small.clone())).id();
        let mut visible = bevy::camera::visibility::VisibleEntities::default();
        visible.get_mut(TypeId::of::<Mesh3d>()).extend([tree, road]);
        w.spawn((Camera3d::default(), Camera::default(), visible));
        let mut cascades = CascadesVisibleEntities::default();
        let cam = Entity::from_raw_u32(999).unwrap();
        cascades.entities.insert(
            cam,
            vec![
                VisibleMeshEntities {
                    entities: vec![tree],
                },
                VisibleMeshEntities {
                    entities: vec![tree, road],
                },
            ],
        );
        w.spawn(cascades);
        app.update();
        let c = *app.world().resource::<RenderCounts>();
        assert!(!c.counted, "off by default");
        assert_eq!(c.tris_main, 0);
        app.world_mut().resource_mut::<RenderCountsOn>().0 = true;
        app.update();
        let c = *app.world().resource::<RenderCounts>();
        assert!(c.counted);
        assert_eq!((c.meshes_main, c.tris_main), (2, 510));
        assert_eq!((c.meshes_shadow, c.tris_shadow), (3, 1010));
        assert_eq!((c.plants_near, c.plants_far, c.plants_close), (25, 0, 0));

        // Split by kind, the most triangles first.
        crate::mesh_kind::tag(big.id(), "plants near");
        crate::mesh_kind::tag(small.id(), "roads");
        let k = by_kind(app.world_mut());
        assert_eq!(
            k,
            [
                KindSum {
                    kind: "plants near",
                    tris_main: 500,
                    meshes_main: 1,
                    tris_shadow: 1000,
                    meshes_shadow: 2,
                },
                KindSum {
                    kind: "roads",
                    tris_main: 10,
                    meshes_main: 1,
                    tris_shadow: 10,
                    meshes_shadow: 1,
                },
            ]
        );
        assert_eq!(
            kinds_line(&k),
            "plants near 500/1 (+ shadow 1000/2); roads 10/1 (+ shadow 10/1)"
        );
    }
}
