//! What each mesh on the GPU is (spec 14 Phase 10, 10G *The first tiles'
//! GPU memory*): the world's meshes are added with a kind ("terrain",
//! "houses near", "plants far", …) so the browser's GPU sum can say which
//! part of a tile takes how many bytes (`window.ocw.gpuMemory()`, the page
//! log's "gpu meshes by kind" line). Meshes added without one count as
//! "other". A small table of asset ids: the sum walks the render world's
//! meshes and looks their kind up here.

use std::collections::HashMap;
use std::sync::Mutex;

use bevy::prelude::*;

static KINDS: Mutex<Option<HashMap<AssetId<Mesh>, &'static str>>> = Mutex::new(None);

/// Adds `mesh` to `meshes` as a mesh of `kind`.
pub fn add(meshes: &mut Assets<Mesh>, mesh: Mesh, kind: &'static str) -> Handle<Mesh> {
    let h = meshes.add(mesh);
    tag(h.id(), kind);
    h
}

/// Marks the mesh `id` as one of `kind`.
pub fn tag(id: AssetId<Mesh>, kind: &'static str) {
    if let Ok(mut k) = KINDS.lock() {
        k.get_or_insert_with(HashMap::new).insert(id, kind);
    }
}

/// The kind of the mesh `id` ("other" when it was added without one).
pub fn kind_of(id: AssetId<Mesh>) -> &'static str {
    KINDS
        .lock()
        .ok()
        .and_then(|k| k.as_ref().and_then(|k| k.get(&id).copied()))
        .unwrap_or("other")
}

/// The kinds of `ids` in one lock, and the table cut to them (the meshes
/// dropped since the last sum leave it).
pub fn kinds_of(ids: &[AssetId<Mesh>]) -> Vec<&'static str> {
    let Ok(mut k) = KINDS.lock() else {
        return vec!["other"; ids.len()];
    };
    let table = k.get_or_insert_with(HashMap::new);
    let out: Vec<&'static str> = ids
        .iter()
        .map(|id| table.get(id).copied().unwrap_or("other"))
        .collect();
    if table.len() > ids.len() + 256 {
        let live: std::collections::HashSet<_> = ids.iter().collect();
        table.retain(|id, _| live.contains(id));
    }
    out
}

/// Drops the kinds of the meshes that left `Assets<Mesh>` (the desktop:
/// only the browser's GPU sum cut the table before, so every streamed
/// tile's meshes stayed in it for the whole ride; spec 11.4.2 S9 *World
/// switch frees the old world*).
pub fn forget_removed(mut events: MessageReader<AssetEvent<Mesh>>) {
    let gone: Vec<AssetId<Mesh>> = events
        .read()
        .filter_map(|e| match e {
            AssetEvent::Removed { id } => Some(*id),
            _ => None,
        })
        .collect();
    if gone.is_empty() {
        return;
    }
    if let Ok(mut k) = KINDS.lock()
        && let Some(table) = k.as_mut()
    {
        for id in gone {
            table.remove(&id);
        }
    }
}

/// The meshes with a kind now.
pub fn tagged() -> usize {
    KINDS
        .lock()
        .ok()
        .and_then(|k| k.as_ref().map(HashMap::len))
        .unwrap_or(0)
}

/// The draws of one kind: entities with a mesh, those drawn this frame
/// (seen by a view) and those of them that cast a shadow (drawn again in
/// the shadow pass), the distinct meshes they use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrawSum {
    pub kind: String,
    pub entities: u32,
    pub visible: u32,
    pub shadow: u32,
    pub meshes: u32,
}

/// The world's mesh entities by kind, most drawn first (spec 14 Phase 10,
/// 10G *Draws by kind*: on WebGL 2 every drawn entity is a draw call of
/// its own, once more per shadow cascade). Meshes of no kind are split by
/// the nearest `Name` on the entity or its ancestors ("other: NAME").
pub fn draw_sums(world: &mut World) -> Vec<DrawSum> {
    let mut q = world.query::<(
        Entity,
        &Mesh3d,
        Option<&ViewVisibility>,
        bevy::ecs::query::Has<bevy::light::NotShadowCaster>,
    )>();
    let rows: Vec<(Entity, AssetId<Mesh>, bool, bool)> = q
        .iter(world)
        .map(|(e, m, v, no_shadow)| (e, m.id(), v.is_some_and(|v| v.get()), !no_shadow))
        .collect();
    let ids: Vec<AssetId<Mesh>> = rows.iter().map(|r| r.1).collect();
    let kinds = {
        let k = KINDS.lock();
        ids.iter()
            .map(|id| {
                k.as_ref()
                    .ok()
                    .and_then(|k| k.as_ref().and_then(|k| k.get(id).copied()))
                    .unwrap_or("other")
            })
            .collect::<Vec<_>>()
    };
    let mut sums: HashMap<String, (DrawSum, std::collections::HashSet<AssetId<Mesh>>)> =
        HashMap::new();
    for ((e, id, visible, shadow), kind) in rows.into_iter().zip(kinds) {
        let key = if kind == "other" {
            format!("other: {}", name_of(world, e))
        } else {
            kind.to_string()
        };
        let s = sums.entry(key.clone()).or_insert_with(|| {
            (
                DrawSum {
                    kind: key,
                    ..default()
                },
                Default::default(),
            )
        });
        s.0.entities += 1;
        s.0.visible += u32::from(visible);
        s.0.shadow += u32::from(visible && shadow);
        s.1.insert(id);
    }
    let mut out: Vec<DrawSum> = sums
        .into_values()
        .map(|(mut s, m)| {
            s.meshes = m.len() as u32;
            s
        })
        .collect();
    out.sort_by(|a, b| (b.visible, b.entities, &a.kind).cmp(&(a.visible, a.entities, &b.kind)));
    out
}

/// The nearest `Name` of `e` or its ancestors ("?" when none has one).
fn name_of(world: &World, mut e: Entity) -> String {
    for _ in 0..16 {
        if let Some(n) = world.get::<Name>(e) {
            // Numbered names ("tile 12 3") are one group.
            let s: String = n
                .as_str()
                .chars()
                .map(|c| if c.is_ascii_digit() { '#' } else { c })
                .collect();
            return s;
        }
        match world.get::<ChildOf>(e) {
            Some(p) => e = p.parent(),
            None => break,
        }
    }
    "?".into()
}

/// "entities: 22509 (with Transform 20000, UI nodes 527): NAME 1234, …" –
/// every entity grouped by its nearest `Name` ([`draw_sums`]' rule), the
/// `n` biggest groups: what the per-entity systems (transforms,
/// visibility) walk.
pub fn entities_line(world: &mut World, n: usize) -> String {
    let all: Vec<(Entity, bool, bool)> = world
        .query::<(Entity, Has<Transform>, Has<bevy::ui::Node>)>()
        .iter(world)
        .collect();
    let mut groups: HashMap<String, u32> = HashMap::new();
    let (mut with_transform, mut ui) = (0, 0);
    for (e, t, u) in &all {
        with_transform += u32::from(*t);
        ui += u32::from(*u);
        if *u {
            continue;
        }
        *groups.entry(name_of(world, *e)).or_default() += 1;
    }
    let mut groups: Vec<(String, u32)> = groups.into_iter().collect();
    groups.sort_by(|a, b| (b.1, &a.0).cmp(&(a.1, &b.0)));
    let parts: Vec<String> = groups
        .iter()
        .take(n)
        .map(|(k, c)| format!("{k} {c}"))
        .collect();
    format!(
        "entities: {} (with Transform {with_transform}, UI nodes {ui}): {}",
        all.len(),
        parts.join(", ")
    )
}

/// "draws: 1234 of 5678 entities (shadow 345): roads 30/40 …" – the
/// kinds with drawn entities, most first, the first `n`.
pub fn draws_line(sums: &[DrawSum], n: usize) -> String {
    let visible: u32 = sums.iter().map(|s| s.visible).sum();
    let all: u32 = sums.iter().map(|s| s.entities).sum();
    let shadow: u32 = sums.iter().map(|s| s.shadow).sum();
    let parts: Vec<String> = sums
        .iter()
        .filter(|s| s.visible > 0)
        .take(n)
        .map(|s| {
            format!(
                "{} {}/{} (shadow {}, meshes {})",
                s.kind, s.visible, s.entities, s.shadow, s.meshes
            )
        })
        .collect();
    format!(
        "draws: {visible} of {all} mesh entities (shadow {shadow}): {}",
        parts.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (Ids of their own: the table is shared with the other tests, whose
    /// meshes get the same asset indices.)
    #[test]
    fn meshes_keep_their_kind_and_others_are_other() {
        let id = |n: u128| AssetId::<Mesh>::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(0x0c3a_6b1d_0000_0000_0000_0000_0000_0000 + n),
        };
        tag(id(1), "terrain");
        assert_eq!(kind_of(id(1)), "terrain");
        assert_eq!(kind_of(id(2)), "other");
        assert_eq!(kinds_of(&[id(2), id(1)]), ["other", "terrain"]);
        // `add` tags the mesh it adds.
        let mut meshes = Assets::<Mesh>::default();
        let h = add(&mut meshes, Mesh::from(Cuboid::default()), "roads");
        assert!(meshes.get(&h).is_some());
    }
}
