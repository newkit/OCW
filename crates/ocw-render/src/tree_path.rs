//! Which trees are drawn without a test per pixel (spec 4.6.1 *Trees
//! without a pixel test*, realism plan O4a).
//!
//! The tree shader (`see_through.wesl`) can drop any pixel: where the lens
//! or the line of sight to the rider fades a tree, in the band where a tree
//! changes between its basic and its close model, and in see-through crowns
//! (bare twigs, thinning autumn leaves). A shader that can drop pixels keeps
//! the graphics card from rejecting hidden ones before it shades them, and
//! in a forest nearly every pixel is a tree in front of other trees. Most
//! trees need none of these tests.
//!
//! **Two pipelines.** The solid one (`TREE_SOLID`) has no `discard` at all,
//! and in the shadow maps no fragment shader; the tested one is as before.
//! [`choose`] gives every tree mesh its material:
//!
//! - A mesh whose vertices carry their tree's foot ([`encode`]; the near and
//!   close meshes of the desktop) is always drawn solid. While something in
//!   it may need the test ([`needs_test`]) a *twin* – a child entity with the
//!   same mesh and the tested material – is drawn too. The vertex stage of
//!   both decides **per tree** which one draws it ([`path_of`]), from the
//!   same shared values in the same frame, so a tree moves from one to the
//!   other without a pop, and a tree outside the bands never goes through
//!   the tested pipeline. The twin casts no shadow: the solid mesh casts for
//!   all of its trees, as shadows have no band
//!   ([`crate::close_plants::SHADOW_BAND_M`]) and no lens.
//! - A mesh without feet (the far meshes, everything in the browser) is
//!   drawn whole by one of the two.
//! - Where a chunk's near and far mesh fade into each other
//!   ([`cross_fades`]) each draws its share of the pixels: both are tested.
//! - See-through crowns always need the test: on the desktop these parts
//!   are a mesh of their own from the start ([`TreeArrays`]), always on the
//!   tested pipeline, so no vertex is drawn twice for them; in the browser,
//!   where every draw costs, such a mesh stays whole on the tested one.
//!
//! Nothing here changes a material: the pipelines are materials of their
//! own ([`TreeMaterials`]), made once, and an entity gets another one only
//! when its mesh comes into or out of reach.

use std::collections::HashMap;

use bevy::camera::visibility::{VisibilityRange, VisibilitySystems};
use bevy::light::NotShadowCaster;
use bevy::prelude::*;

use crate::package::MeshArrays;
use crate::see_through::{FADE_RAMP_M, NEAR_FADE_M, SIGHT_RADIUS_RIDER_M, SeeThroughMaterial};
use crate::world_globals::WorldGlobals;

/// The dither's first and last threshold (`bayer4`).
pub const FIRST: f32 = 0.5 / 16.0;
pub const LAST: f32 = 15.5 / 16.0;
/// How far beyond the limits the tested pipeline still takes a tree (m, and
/// as a share of the band): twice at the limit, never left out.
pub const EPS_M: f32 = 0.01;
pub const EPS_SHARE: f32 = 0.002;
/// How [`encode`] packs a foot.
pub const CODE_STEP: f32 = 1024.0;
pub const REACH_STEP_M: f32 = 1.5;
/// The reach code of parts wider than the largest step: always tested.
pub const REACH_ANY: u32 = 7;
/// How far a crown sways to the side at the full sway (m;
/// [`crate::see_through::sway_offset`]).
pub const SWAY_M: f32 = 3.8;
/// A mesh gets its twin this much before a tree in it needs the test (m).
pub const MARGIN_M: f32 = 2.0;
/// … and loses it only this much farther away.
pub const HYSTERESIS_M: f32 = 10.0;
/// The far meshes are looked at only for lines of sight longer than this
/// (m): a far mesh is drawn from [`crate::vegetation::NEAR_FADE_M`]'s start
/// to its middle on, so its nearest tree is farther from the lens.
pub const FAR_LINE_M: f32 = 60.0;
/// See-through parts get a mesh of their own ([`TreeArrays`]; else their
/// whole mesh is tested): not in the browser, where every draw costs.
pub const SPLIT_ALPHA: bool = !cfg!(target_arch = "wasm32");

/// A vertex's second texture coordinates: its plant's foot (relative to the
/// mesh's origin, m; within ±500), how far the plant reaches from it, and
/// whether it has a close model. Every vertex of a plant gets the same
/// numbers, so the whole plant is judged alike; the foot is rounded to
/// 1 / 512 m, which every code holds exactly, so the basic and the close
/// model of a tree have the same one.
pub fn encode(foot: Vec3, reach_m: f32, close: bool) -> [f32; 2] {
    let k = ((reach_m / REACH_STEP_M).ceil().max(1.0) as u32 - 1).min(REACH_ANY);
    let q = |v: f32| (v * 512.0).round() / 512.0;
    [
        q(foot.x) + CODE_STEP * k as f32,
        q(foot.z) + if close { CODE_STEP } else { 0.0 },
    ]
}

/// What a vertex carries ([`encode`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Foot {
    /// Across the ground, relative to the mesh.
    pub at: Vec2,
    /// The plant lies within this distance (m; infinite: always tested).
    pub reach_m: f32,
    pub close: bool,
}

/// The twin of `foot_of` in `tree_path.wesl` (without the mesh's place).
pub fn decode(code: [f32; 2]) -> Foot {
    let c = Vec2::from(code);
    let k = (c / CODE_STEP + 0.5).floor();
    Foot {
        at: c - k * CODE_STEP,
        reach_m: if k.x >= REACH_ANY as f32 {
            f32::INFINITY
        } else {
            (k.x + 1.0) * REACH_STEP_M
        },
        close: k.y > 0.5,
    }
}

/// Gives the vertices of `m` from `from` on the plant at `foot`.
pub fn add_feet(m: &mut MeshArrays, from: usize, foot: Vec3, close: bool) {
    let reach = m.positions[from..]
        .iter()
        .map(|p| Vec2::new(p[0] - foot.x, p[2] - foot.z).length_squared())
        .fold(0.0, f32::max)
        .sqrt();
    m.uvs_b.truncate(from);
    m.uvs_b
        .resize(m.positions.len(), encode(foot, reach, close));
}

/// Which pipeline draws a tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TreePath {
    /// Every pixel belongs to the other level: neither.
    Hidden,
    /// Every pixel is drawn: the solid one.
    Solid,
    /// Some pixels are dropped: the tested one.
    Tested,
}

/// The path of a tree's part in the main view, for the lens at `eye`:
/// `foot` in the world, `alpha` the part's opacity, `close_side` whether the
/// mesh holds the close models. (`tree_path.wesl`: `level_hidden`,
/// `in_band`, `in_sight`; `eps` 0 the solid pipeline's view, 1 the tested
/// one's.)
pub fn path_of(
    foot: &Foot,
    alpha: f32,
    close_side: bool,
    eye: Vec3,
    globals: &WorldGlobals,
    eps: f32,
) -> TreePath {
    let r = globals.close.z;
    let share = share_of(foot, r, crate::close_plants::BAND_M, globals);
    match level_path(share, close_side, eps) {
        TreePath::Solid
            if alpha < LAST || in_sight(foot, eye, globals.focus, globals.wind.y, eps * EPS_M) =>
        {
            TreePath::Tested
        }
        p => p,
    }
}

/// The path of its shadow: by the shadow radius, whatever the lens fades.
pub fn shadow_path_of(
    foot: &Foot,
    alpha: f32,
    close_side: bool,
    globals: &WorldGlobals,
    eps: f32,
) -> TreePath {
    let r = globals.close.w;
    let share = share_of(foot, r, crate::close_plants::SHADOW_BAND_M, globals);
    match level_path(share, close_side, eps) {
        TreePath::Solid if alpha < LAST => TreePath::Tested,
        p => p,
    }
}

fn share_of(foot: &Foot, r: f32, band: f32, g: &WorldGlobals) -> f32 {
    if foot.close {
        crate::close_plants::basic_share(foot.at.distance(g.close.xy()), r, band)
    } else {
        1.0
    }
}

fn level_path(share: f32, close_side: bool, eps: f32) -> TreePath {
    let e = eps * EPS_SHARE;
    let hidden = if close_side {
        share >= LAST
    } else {
        share < FIRST
    };
    if hidden {
        TreePath::Hidden
    } else if share >= FIRST - e && share < LAST + e {
        TreePath::Tested
    } else {
        TreePath::Solid
    }
}

/// Whether the lens or the line of sight can fade a part of the tree,
/// judged across the ground (`tree_path.wesl`'s `in_sight`).
fn in_sight(foot: &Foot, eye: Vec3, focus: Vec4, sway: f32, eps: f32) -> bool {
    let reach = foot.reach_m + SWAY_M * sway + FADE_RAMP_M + eps;
    let d = foot.at - eye.xz();
    if d.length() < NEAR_FADE_M + reach {
        return true;
    }
    focus.w >= 0.0 && line_distance(foot.at, eye.xz(), focus.xz()) < SIGHT_RADIUS_RIDER_M + reach
}

fn line_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let line = b - a;
    let t = ((p - a).dot(line) / line.length_squared().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + line * t)
}

/// A mesh of trees: what [`choose`] needs to know of it.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct TreeMesh {
    /// The tested material of its level for the whole mesh.
    pub base: Handle<SeeThroughMaterial>,
    pub info: TreeInfo,
    /// Its see-through parts, drawn beside it on the tested pipeline
    /// ([`TreeArrays::thin`]).
    pub thin: Option<Handle<Mesh>>,
}

/// A tree mesh as its task leaves it: a bare or thinning crown needs the
/// test wherever it stands, so these parts are a mesh of their own and the
/// trunks and full crowns beside them are not tested for them (nor is any
/// vertex drawn twice).
#[derive(Default)]
pub struct TreeArrays {
    pub mesh: MeshArrays,
    pub info: TreeInfo,
    pub thin: Option<MeshArrays>,
}

impl TreeArrays {
    pub fn of(m: MeshArrays) -> Self {
        Self::split(m, SPLIT_ALPHA)
    }

    /// Finish the native worker's mesh after the split has read the raw
    /// colours and feet. Only the handles and the visibility data are
    /// needed when the result reaches the main thread.
    pub(crate) fn for_upload(m: MeshArrays) -> Self {
        let mut arrays = Self::of(m);
        if !cfg!(target_arch = "wasm32") {
            arrays.mesh.pack();
            if let Some(thin) = &mut arrays.thin {
                thin.pack();
            }
        }
        arrays
    }

    fn split(mut mesh: MeshArrays, split_alpha: bool) -> Self {
        let mut info = TreeInfo::of(&mesh);
        let mut thin = None;
        if split_alpha && info.always {
            let part: Vec<bool> = (0..mesh.positions.len())
                .map(|i| {
                    mesh.colors.get(i).is_some_and(|c| c[3] < LAST)
                        || mesh
                            .uvs_b
                            .get(i)
                            .is_some_and(|c| decode(*c).reach_m.is_infinite())
                })
                .collect();
            // (All of it: the whole mesh is the tested one.)
            if part.iter().any(|t| !t) {
                thin = Some(part_of(&mesh, &part, true));
                mesh = part_of(&mesh, &part, false);
                info = TreeInfo::of(&mesh);
            }
        }
        Self { mesh, info, thin }
    }

    pub fn bytes(&self) -> usize {
        self.mesh.bytes() + self.thin.as_ref().map_or(0, MeshArrays::bytes)
    }

    pub fn vertices(&self) -> usize {
        let thin = self.thin.as_ref().map_or(0, |m| m.places().len());
        self.mesh.places().len() + thin
    }

    /// The components of the mesh's entity.
    pub fn components(
        self,
        meshes: &mut Assets<Mesh>,
        base: Handle<SeeThroughMaterial>,
        kind: &'static str,
    ) -> (Mesh3d, TreeMesh) {
        let mut add = |m: MeshArrays| crate::mesh_kind::add(meshes, m.mesh(), kind);
        let mesh = Mesh3d(add(self.mesh));
        let tree = TreeMesh {
            base,
            info: self.info,
            thin: self.thin.map(add),
        };
        (mesh, tree)
    }
}

/// The triangles of `m` whose vertices' `part` is `which`, with their
/// vertices (the three of a triangle have the same).
fn part_of(m: &MeshArrays, part: &[bool], which: bool) -> MeshArrays {
    fn pick<T: Copy>(v: &[T], part: &[bool], which: bool) -> Vec<T> {
        v.iter()
            .zip(part)
            .filter(|(_, p)| **p == which)
            .map(|(x, _)| *x)
            .collect()
    }
    let mut n = 0;
    let to: Vec<u32> = part
        .iter()
        .map(|p| {
            n += u32::from(*p == which);
            n.saturating_sub(1)
        })
        .collect();
    let mut out = MeshArrays {
        positions: pick(&m.positions, part, which),
        normals: pick(&m.normals, part, which),
        colors: pick(&m.colors, part, which),
        uvs: pick(&m.uvs, part, which),
        uvs_b: pick(&m.uvs_b, part, which),
        indices: m
            .indices
            .iter()
            .filter(|i| part[**i as usize] == which)
            .map(|i| to[*i as usize])
            .collect(),
        packed: None,
    };
    out.shrink_to_fit();
    out
}

/// What a tree mesh holds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TreeInfo {
    /// Its bounds across the ground, relative to the mesh (m).
    pub lo: Vec2,
    pub hi: Vec2,
    /// Its vertices carry their feet.
    pub feet: bool,
    /// Some parts need the test wherever they stand: see-through ones, or
    /// wider than the reach codes.
    pub always: bool,
    /// The farthest any plant reaches from its foot (m).
    pub reach_m: f32,
}

impl TreeInfo {
    /// Of a mesh's arrays (on the task that made them).
    pub fn of(m: &MeshArrays) -> Self {
        let (mut lo, mut hi) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
        for p in &m.positions {
            let q = Vec2::new(p[0], p[2]);
            lo = lo.min(q);
            hi = hi.max(q);
        }
        if m.positions.is_empty() {
            return Self::default();
        }
        let feet = !m.uvs_b.is_empty();
        let mut reach_m = 0.0f32;
        let mut any = false;
        let mut last = [f32::NAN; 2];
        for c in &m.uvs_b {
            if *c != last {
                last = *c;
                let f = decode(*c);
                lo = lo.min(f.at);
                hi = hi.max(f.at);
                if f.reach_m.is_finite() {
                    reach_m = reach_m.max(f.reach_m);
                } else {
                    any = true;
                }
            }
        }
        Self {
            lo,
            hi,
            feet,
            always: any || m.colors.iter().any(|c| c[3] < LAST),
            reach_m,
        }
    }
}

/// Whether a pixel of the mesh may need the test for one of the lenses
/// `eyes`, `margin` m ahead: no tree of a mesh for which this is false has
/// the path [`TreePath::Tested`] (but for [`TreeInfo::always`]).
/// `rect`: the bounds in the world; `feet`: the info's.
pub fn needs_test(
    (lo, hi): (Vec2, Vec2),
    info: &TreeInfo,
    eyes: &[Vec3],
    globals: &WorldGlobals,
    margin: f32,
) -> bool {
    let r = globals.close.z.max(globals.close.w);
    if info.feet && r > 0.0 && rect_distance(lo, hi, globals.close.xy()) < r + margin {
        return true;
    }
    let reach = info.reach_m + SWAY_M * globals.wind.y + FADE_RAMP_M + margin;
    eyes.iter().any(|eye| {
        rect_distance(lo, hi, eye.xz()) < NEAR_FADE_M + reach
            || globals.focus.w >= 0.0
                && rect_line_distance(lo, hi, eye.xz(), globals.focus.xz())
                    < SIGHT_RADIUS_RIDER_M + reach
    })
}

/// The distance of `p` to the rectangle (0 inside).
fn rect_distance(lo: Vec2, hi: Vec2, p: Vec2) -> f32 {
    p.distance(p.clamp(lo, hi))
}

/// The distance of the line a – b to the rectangle (0: it crosses it).
fn rect_line_distance(lo: Vec2, hi: Vec2, a: Vec2, b: Vec2) -> f32 {
    // Does it cross? (The slab test.)
    let d = b - a;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    let mut out = false;
    for i in 0..2 {
        if d[i].abs() < 1e-6 {
            out |= a[i] < lo[i] || a[i] > hi[i];
        } else {
            let (u, v) = ((lo[i] - a[i]) / d[i], (hi[i] - a[i]) / d[i]);
            t0 = t0.max(u.min(v));
            t1 = t1.min(u.max(v));
        }
    }
    if !out && t0 <= t1 {
        return 0.0;
    }
    // Else at one of the line's ends or one of the rectangle's corners.
    [lo, hi, Vec2::new(lo.x, hi.y), Vec2::new(hi.x, lo.y)]
        .iter()
        .map(|c| line_distance(*c, a, b))
        .chain([rect_distance(lo, hi, a), rect_distance(lo, hi, b)])
        .fold(f32::INFINITY, f32::min)
}

/// Whether one of the lenses `eyes` is, or is about to be (`margin` m
/// ahead), where the mesh at `at` fades into its other level of detail: the
/// two share the pixels there, so both need the test. (The distance is the
/// shader's: to the mesh's origin.)
pub fn cross_fades(range: &VisibilityRange, at: Vec3, eyes: &[Vec3], margin: f32) -> bool {
    [&range.start_margin, &range.end_margin].iter().any(|m| {
        m.start < m.end
            && eyes.iter().any(|e| {
                let d = e.distance(at);
                d > m.start - margin && d < m.end + margin
            })
    })
}

/// The rectangle across the ground of a mesh at `g`.
pub fn world_rect(info: &TreeInfo, g: &GlobalTransform) -> (Vec2, Vec2) {
    let (mut lo, mut hi) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
    for (x, z) in [
        (info.lo.x, info.lo.y),
        (info.hi.x, info.lo.y),
        (info.lo.x, info.hi.y),
        (info.hi.x, info.hi.y),
    ] {
        let p = g.transform_point(Vec3::new(x, 0.0, z)).xz();
        lo = lo.min(p);
        hi = hi.max(p);
    }
    (lo, hi)
}

/// How a mesh is drawn now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drawn {
    /// Whole on the tested pipeline.
    Tested,
    /// Whole on the solid one.
    Solid,
    /// Solid, and a twin for the trees that need the test.
    Both,
}

/// How a mesh is drawn, given whether something in it needs the test.
pub fn drawn(info: &TreeInfo, needs: bool, mode: Mode) -> Drawn {
    match mode {
        Mode::All => Drawn::Tested,
        Mode::Auto if info.always => Drawn::Tested,
        Mode::Auto if !needs => Drawn::Solid,
        Mode::Auto if info.feet => Drawn::Both,
        Mode::Auto => Drawn::Tested,
    }
}

/// `plants.test`: which trees are tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Those that need it.
    #[default]
    Auto,
    /// All, as before O4a (comparisons).
    All,
}

/// The materials beside a level's own (the tested one for whole meshes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Solid,
    Rest,
}

/// The tree pipelines' materials and what [`choose`] did last.
#[derive(Resource, Debug, Default)]
pub struct TreeMaterials {
    made: HashMap<(AssetId<SeeThroughMaterial>, Kind), Handle<SeeThroughMaterial>>,
    pub mode: Mode,
    mode_was: Mode,
    /// A far mesh is on the tested pipeline because of the line of sight.
    far_tested: bool,
    /// Where the lenses were when all far meshes were looked at last.
    far_eyes: Vec<Vec3>,
    /// Near and close meshes in the last frame by [`Drawn`].
    pub near: [usize; 3],
}

impl TreeMaterials {
    /// Makes the materials beside `base` (a material made in the frame it is
    /// first drawn with would leave its trees out for that frame).
    pub fn prepare(
        &mut self,
        assets: &mut Assets<SeeThroughMaterial>,
        base: &Handle<SeeThroughMaterial>,
    ) {
        self.get(assets, base, Kind::Solid);
        self.get(assets, base, Kind::Rest);
    }

    /// The solid material beside `base`.
    pub fn solid(&self, base: &Handle<SeeThroughMaterial>) -> Option<Handle<SeeThroughMaterial>> {
        self.made.get(&(base.id(), Kind::Solid)).cloned()
    }

    fn get(
        &mut self,
        assets: &mut Assets<SeeThroughMaterial>,
        base: &Handle<SeeThroughMaterial>,
        kind: Kind,
    ) -> Handle<SeeThroughMaterial> {
        if let Some(h) = self.made.get(&(base.id(), kind)) {
            return h.clone();
        }
        let mut m = assets.get(base).cloned().unwrap_or_default();
        match kind {
            Kind::Solid => m.extension.solid = true,
            Kind::Rest => m.extension.close_side.w = 1.0,
        }
        let h = assets.add(m);
        self.made.insert((base.id(), kind), h.clone());
        h
    }
}

/// The twin of a tree mesh ([`Drawn::Both`]), its child.
#[derive(Component, Debug)]
pub struct Twin(pub Entity);

/// On the twin itself.
#[derive(Component, Debug)]
pub struct TwinOf;

/// The mesh of the see-through parts ([`TreeMesh::thin`]), a child too.
#[derive(Component, Debug)]
pub struct Thin(pub Entity);

/// A far mesh ([`crate::render_counts::PlantLevel::Far`]): looked at only
/// when it comes, when a lens has moved a metre and for long lines of sight.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct FarTrees;

type Tree<'a> = (
    Entity,
    Ref<'a, TreeMesh>,
    Option<Ref<'a, Mesh3d>>,
    &'a MeshMaterial3d<SeeThroughMaterial>,
    &'a GlobalTransform,
    (Option<&'a Twin>, Option<&'a Thin>),
    Option<Ref<'a, VisibilityRange>>,
);

/// Gives every tree mesh its pipeline for this frame (PostUpdate, when the
/// cameras stand where they draw from and the shared values are set, before
/// the visibility is worked out).
#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
pub fn choose(
    mut commands: Commands,
    mut state: ResMut<TreeMaterials>,
    globals: Res<WorldGlobals>,
    cameras: Query<(&Camera, &GlobalTransform), With<Camera3d>>,
    near: Query<Tree, Without<FarTrees>>,
    far: Query<Tree, With<FarTrees>>,
    bare: Query<
        (Entity, Option<&Twin>, Option<&Thin>),
        (Or<(With<Twin>, With<Thin>)>, Without<Mesh3d>),
    >,
    materials: Option<ResMut<Assets<SeeThroughMaterial>>>,
) {
    let Some(mut materials) = materials else {
        return;
    };
    let state = &mut *state;
    let eyes = crate::tile_swap::eyes(&cameras);
    // Meshes taken away: their twins too.
    for (e, twin, thin) in &bare {
        for c in twin.map(|t| t.0).into_iter().chain(thin.map(|t| t.0)) {
            commands.entity(c).try_despawn();
        }
        commands.entity(e).try_remove::<(Twin, Thin)>();
    }
    let switched = std::mem::replace(&mut state.mode_was, state.mode) != state.mode;
    let long = globals.focus.w >= 0.0
        && eyes
            .iter()
            .any(|e| e.xz().distance(globals.focus.xz()) > FAR_LINE_M);
    // (The cross-fades: a look every metre is ahead of them by [`MARGIN_M`].)
    let moved = state.far_eyes.len() != eyes.len()
        || (state.far_eyes.iter().zip(&eyes)).any(|(a, b)| a.distance(*b) > 0.5 * MARGIN_M);
    if moved {
        state.far_eyes.clone_from(&eyes);
    }
    let look_far = long || state.far_tested || switched || moved;
    state.near = [0; 3];
    let mut far_tested = false;
    let trees = near
        .iter()
        .map(|t| (t, false))
        .chain(far.iter().map(|t| (t, true)));
    for ((e, tree, mesh, material, g, (twin, thin), range), is_far) in trees {
        let Some(mesh) = mesh else { continue };
        if is_far
            && !look_far
            && !mesh.is_changed()
            && !tree.is_changed()
            && !range.as_ref().is_some_and(|r| r.is_changed())
        {
            continue;
        }
        let was_tested = twin.is_some() || material.0 == tree.base;
        let margin = MARGIN_M + if was_tested { HYSTERESIS_M } else { 0.0 };
        let sight = (!is_far || long)
            && needs_test(
                world_rect(&tree.info, g),
                &tree.info,
                &eyes,
                &globals,
                margin,
            );
        far_tested |= is_far && sight;
        let needs = sight
            || (range.as_deref()).is_some_and(|r| cross_fades(r, g.translation(), &eyes, margin));
        let how = drawn(&tree.info, needs, state.mode);
        if !is_far {
            state.near[how as usize] += 1;
        }
        let want = match how {
            Drawn::Tested => tree.base.clone(),
            _ => state.get(&mut materials, &tree.base, Kind::Solid),
        };
        if material.0 != want {
            commands.entity(e).try_insert(MeshMaterial3d(want));
        }
        let new_range = range.as_ref().filter(|r| r.is_changed());
        match (&tree.thin, thin) {
            (Some(m), Some(t)) => {
                if tree.is_changed() {
                    commands.entity(t.0).try_insert(Mesh3d(m.clone()));
                }
                if let Some(r) = new_range {
                    commands.entity(t.0).try_insert((**r).clone());
                }
            }
            (Some(m), None) => {
                let t = beside(
                    &mut commands,
                    e,
                    (m.clone(), tree.base.clone(), "plants see-through"),
                    g,
                    range.as_deref(),
                );
                commands.entity(e).try_insert(Thin(t));
            }
            (None, Some(t)) => {
                commands.entity(t.0).try_despawn();
                commands.entity(e).try_remove::<Thin>();
            }
            (None, None) => {}
        }
        match (how, twin) {
            (Drawn::Both, Some(t)) => {
                if mesh.is_changed() {
                    commands.entity(t.0).try_insert(Mesh3d(mesh.0.clone()));
                }
                if let Some(r) = new_range {
                    commands.entity(t.0).try_insert((**r).clone());
                }
            }
            (Drawn::Both, None) => {
                let rest = state.get(&mut materials, &tree.base, Kind::Rest);
                let t = beside(
                    &mut commands,
                    e,
                    (mesh.0.clone(), rest, "plants tested"),
                    g,
                    range.as_deref(),
                );
                commands.entity(t).insert((TwinOf, NotShadowCaster));
                commands.entity(e).try_insert(Twin(t));
            }
            (_, Some(t)) => {
                commands.entity(t.0).try_despawn();
                commands.entity(e).try_remove::<Twin>();
            }
            (_, None) => {}
        }
    }
    state.far_tested = far_tested;
}

/// A mesh drawn beside the tree mesh `e`: its child, where it stands and
/// over the same distances.
fn beside(
    commands: &mut Commands,
    e: Entity,
    (mesh, material, name): (Handle<Mesh>, Handle<SeeThroughMaterial>, &'static str),
    g: &GlobalTransform,
    range: Option<&VisibilityRange>,
) -> Entity {
    let mut t = commands.spawn((
        Mesh3d(mesh),
        MeshMaterial3d(material),
        Transform::IDENTITY,
        // (The transforms are done for this frame.)
        *g,
        Visibility::default(),
        crate::camera::CameraInteraction::SeeThrough,
        ChildOf(e),
        Name::new(name),
    ));
    if let Some(r) = range {
        t.insert(r.clone());
    }
    t.id()
}

/// `plants.test [auto|all]`.
fn register_commands(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("plants.test")
            .about("Which trees are drawn with a test per pixel (spec 4.6.1): auto (those that need it) or all (as before, for comparisons); without an argument: how the near and close tree meshes are drawn now")
            .arg(clap::Arg::new("state").value_parser(["auto", "all"])),
        |world, m| {
            let mut s = world.get_resource_or_insert_with(TreeMaterials::default);
            if let Some(v) = m.get_one::<String>("state") {
                s.mode = if v == "all" { Mode::All } else { Mode::Auto };
                return Ok(format!("trees tested per pixel: {v} from the next frame"));
            }
            let [tested, solid, both] = s.near;
            Ok(format!(
                "trees tested per pixel: {}; near and close meshes: {solid} without the test, {both} partly, {tested} whole",
                match s.mode {
                    Mode::All => "all",
                    _ => "where needed",
                }
            ))
        },
    ));
}

pub struct TreePathPlugin;

impl Plugin for TreePathPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TreeMaterials>().add_systems(
            PostUpdate,
            choose
                .after(TransformSystems::Propagate)
                .after(crate::close_plants::close_view)
                .after(crate::see_through::update_focus)
                // A material changed after these is drawn a frame late.
                .before(bevy::mesh::mark_3d_meshes_as_changed_if_their_assets_changed)
                .before(bevy::pbr::check_entities_needing_specialization::<SeeThroughMaterial>)
                .before(VisibilitySystems::VisibilityPropagate)
                .before(VisibilitySystems::CalculateBounds),
        );
        register_commands(app);
    }
}

#[cfg(test)]
#[path = "tree_path/tests.rs"]
mod tests;
