//! The scene by category for the VR profile (spec 14I *Profiling*): which
//! meshes are terrain, plants, buildings, riders …, how many of them are
//! visible, and switches that hide a category to find what it costs
//! ([`HiddenParts`], the page's `noplants=1` … and the profile's sweep).
//!
//! A mesh's category comes from a [`ProfileGroup`] on it or an ancestor
//! (riders: [`crate::riders::Avatar`]; vehicles), else from its mesh kind
//! ([`crate::mesh_kind`]). Hiding moves a mesh to no render layer, so no
//! camera and no shadow map draws it; its own visibility (levels of
//! detail) stays as the game sets it.

use std::collections::{HashMap, HashSet};

use bevy::camera::visibility::{RenderLayers, VisibilitySystems};
use bevy::light::SimulationLightSystems;
use bevy::prelude::*;

/// What a mesh is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Terrain,
    /// The far terrain and the far view.
    Far,
    Roads,
    Buildings,
    Plants,
    Riders,
    Traffic,
    /// Sky, weather, the bike computer, signs and the rest.
    Other,
}

impl Category {
    pub const ALL: [Category; 8] = [
        Self::Terrain,
        Self::Far,
        Self::Roads,
        Self::Buildings,
        Self::Plants,
        Self::Riders,
        Self::Traffic,
        Self::Other,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Terrain => "terrain",
            Self::Far => "far terrain",
            Self::Roads => "roads",
            Self::Buildings => "buildings",
            Self::Plants => "plants",
            Self::Riders => "riders",
            Self::Traffic => "traffic",
            Self::Other => "other",
        }
    }

    /// The category of a mesh kind ([`crate::mesh_kind`]).
    pub fn of_kind(kind: &str) -> Self {
        match kind {
            "terrain" | "water" => Self::Terrain,
            "far terrain" | "far view" => Self::Far,
            "roads" | "road overlays" | "road walls" | "bridges" | "lamps" | "obstacles" => {
                Self::Roads
            }
            "plants near" | "plants far" | "plants close" | "ground detail" | "ground plants" => {
                Self::Plants
            }
            k if k.starts_with("houses") => Self::Buildings,
            _ => Self::Other,
        }
    }
}

/// Puts an entity and its children in a category.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProfileGroup(pub Category);

/// The categories not drawn, and the shadows.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct HiddenParts {
    pub categories: HashSet<Category>,
    pub shadows: bool,
}

/// The category of a mesh entity, once found.
#[derive(Component, Debug, Clone, Copy)]
struct Classified(Category);

/// A mesh hidden by the switches, with the layers it had.
#[derive(Component, Debug, Clone)]
struct HiddenByProfile(Option<RenderLayers>);

/// A light whose shadows the switches turned off.
#[derive(Component, Debug, Clone, Copy)]
struct ShadowsHidden;

pub struct ProfilePartsPlugin;

impl Plugin for ProfilePartsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HiddenParts>().add_systems(
            PostUpdate,
            (hide_meshes, hide_shadows)
                .after(crate::quality::apply_quality)
                .before(VisibilitySystems::CheckVisibility)
                .before(SimulationLightSystems::UpdateDirectionalLightCascades),
        );
    }
}

/// The category of `entity` with the mesh `mesh`.
pub fn category_of(
    entity: Entity,
    mesh: AssetId<Mesh>,
    parents: &Query<&ChildOf>,
    groups: &Query<(Option<&ProfileGroup>, Has<crate::riders::Avatar>)>,
) -> Category {
    let mut at = entity;
    loop {
        if let Ok((group, avatar)) = groups.get(at) {
            if let Some(g) = group {
                return g.0;
            }
            if avatar {
                return Category::Riders;
            }
        }
        match parents.get(at) {
            Ok(p) => at = p.parent(),
            Err(_) => break,
        }
    }
    Category::of_kind(crate::mesh_kind::kind_of(mesh))
}

#[allow(clippy::type_complexity)] // a Bevy system
fn hide_meshes(
    mut commands: Commands,
    hidden: Res<HiddenParts>,
    new: Query<
        (Entity, &Mesh3d, Option<&RenderLayers>, Option<&Classified>),
        Without<HiddenByProfile>,
    >,
    gone: Query<(Entity, &Classified, &HiddenByProfile)>,
    parents: Query<&ChildOf>,
    groups: Query<(Option<&ProfileGroup>, Has<crate::riders::Avatar>)>,
) {
    for (e, class, was) in &gone {
        if !hidden.categories.contains(&class.0) {
            let mut entity = commands.entity(e);
            match &was.0 {
                Some(layers) => entity.insert(layers.clone()),
                None => entity.remove::<RenderLayers>(),
            };
            entity.remove::<HiddenByProfile>();
        }
    }
    // Nothing to hide: nothing to walk.
    if hidden.categories.is_empty() {
        return;
    }
    for (e, mesh, layers, class) in &new {
        let category = match class {
            Some(c) => c.0,
            None => {
                let c = category_of(e, mesh.id(), &parents, &groups);
                commands.entity(e).insert(Classified(c));
                c
            }
        };
        if hidden.categories.contains(&category) {
            commands.entity(e).insert((
                Classified(category),
                HiddenByProfile(layers.cloned()),
                RenderLayers::none(),
            ));
        }
    }
}

#[allow(clippy::type_complexity)] // a Bevy system
fn hide_shadows(
    mut commands: Commands,
    hidden: Res<HiddenParts>,
    mut suns: Query<(Entity, &mut DirectionalLight, Has<ShadowsHidden>)>,
) {
    for (e, mut light, was) in &mut suns {
        if hidden.shadows {
            if light.shadow_maps_enabled {
                light.shadow_maps_enabled = false;
                commands.entity(e).insert(ShadowsHidden);
            }
        } else if was {
            light.shadow_maps_enabled = true;
            commands.entity(e).remove::<ShadowsHidden>();
        }
    }
}

/// The visible meshes of one category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategoryCount {
    pub category: Category,
    pub entities: u64,
    /// Distinct meshes among them.
    pub meshes: u64,
    pub triangles: u64,
}

/// The visible meshes by category; `triangles` gives a mesh's (the render
/// world knows them: a mesh's data leaves the main world once uploaded).
pub fn count_visible(
    world: &mut World,
    triangles: &HashMap<AssetId<Mesh>, u64>,
) -> Vec<CategoryCount> {
    let mut state = bevy::ecs::system::SystemState::<(
        Query<(Entity, &Mesh3d, &ViewVisibility)>,
        Query<&ChildOf>,
        Query<(Option<&ProfileGroup>, Has<crate::riders::Avatar>)>,
    )>::new(world);
    let Ok((meshes, parents, groups)) = state.get(world) else {
        return Vec::new();
    };
    let mut sums: HashMap<Category, (u64, HashSet<AssetId<Mesh>>, u64)> = HashMap::new();
    for (e, mesh, visible) in &meshes {
        if !visible.get() {
            continue;
        }
        let id = mesh.id();
        let s = sums
            .entry(category_of(e, id, &parents, &groups))
            .or_default();
        s.0 += 1;
        s.1.insert(id);
        s.2 += triangles.get(&id).copied().unwrap_or(0);
    }
    Category::ALL
        .into_iter()
        .filter_map(|c| {
            sums.get(&c).map(|s| CategoryCount {
                category: c,
                entities: s.0,
                meshes: s.1.len() as u64,
                triangles: s.2,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mesh handle of `kind` with an id of its own: the kinds' table is
    /// shared with the other tests, whose `Assets` hand out the same ids.
    fn mesh_of(n: u128, kind: &'static str) -> Handle<Mesh> {
        let h = Handle::<Mesh>::from(bevy::asset::uuid::Uuid::from_u128(
            0x0c3a_6b1d_9f0f_0000_0000_0000_0000_0000 + n,
        ));
        crate::mesh_kind::tag(h.id(), kind);
        h
    }

    #[test]
    fn mesh_kinds_have_categories() {
        for (kind, want) in [
            ("terrain", Category::Terrain),
            ("far view", Category::Far),
            ("roads", Category::Roads),
            ("houses mid", Category::Buildings),
            ("plants far", Category::Plants),
            ("ground detail", Category::Plants),
            ("ground plants", Category::Plants),
            ("other", Category::Other),
        ] {
            assert_eq!(Category::of_kind(kind), want, "{kind}");
        }
    }

    /// Hiding a category takes its meshes (also a vehicle's children) off
    /// every layer and puts back what they had; the shadows too.
    #[test]
    fn a_hidden_category_is_on_no_layer_and_comes_back() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<HiddenParts>()
            .add_systems(Update, (hide_meshes, hide_shadows));
        let house = mesh_of(1, "houses near");
        let road = mesh_of(2, "roads");
        let w = app.world_mut();
        let house = w.spawn(Mesh3d(house)).id();
        let road_e = w.spawn((Mesh3d(road.clone()), RenderLayers::layer(3))).id();
        let car = w.spawn(ProfileGroup(Category::Traffic)).id();
        let wheel = w.spawn((Mesh3d(road), ChildOf(car))).id();
        let sun = w
            .spawn(DirectionalLight {
                shadow_maps_enabled: true,
                ..default()
            })
            .id();
        app.world_mut().insert_resource(HiddenParts {
            categories: [Category::Buildings, Category::Traffic].into(),
            shadows: true,
        });
        app.update();
        let w = app.world();
        assert_eq!(w.get::<RenderLayers>(house), Some(&RenderLayers::none()));
        assert_eq!(w.get::<RenderLayers>(wheel), Some(&RenderLayers::none()));
        assert_eq!(w.get::<RenderLayers>(road_e), Some(&RenderLayers::layer(3)));
        assert!(!w.get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled);
        app.world_mut().insert_resource(HiddenParts::default());
        app.update();
        let w = app.world();
        assert_eq!(w.get::<RenderLayers>(house), None);
        assert_eq!(w.get::<RenderLayers>(wheel), None);
        assert!(w.get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled);
        // A road hidden keeps its layer for later.
        app.world_mut().insert_resource(HiddenParts {
            categories: [Category::Roads].into(),
            shadows: false,
        });
        app.update();
        assert_eq!(
            app.world().get::<RenderLayers>(road_e),
            Some(&RenderLayers::none())
        );
        app.world_mut().insert_resource(HiddenParts::default());
        app.update();
        assert_eq!(
            app.world().get::<RenderLayers>(road_e),
            Some(&RenderLayers::layer(3))
        );
    }

    #[test]
    fn visible_meshes_are_counted_by_category() {
        let mut world = World::new();
        let tree = mesh_of(3, "plants near");
        let seen = ViewVisibility::VISIBLE;
        world.spawn((Mesh3d(tree.clone()), seen));
        world.spawn((Mesh3d(tree.clone()), seen));
        world.spawn((Mesh3d(tree.clone()), ViewVisibility::HIDDEN));
        let tris = HashMap::from([(tree.id(), 12)]);
        assert_eq!(
            count_visible(&mut world, &tris),
            [CategoryCount {
                category: Category::Plants,
                entities: 2,
                meshes: 1,
                triangles: 24,
            }]
        );
    }
}
