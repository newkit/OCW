//! Fading of see-through objects (spec §3.2, "Camera and avatar"): trees
//! never move the camera ([`crate::camera::CameraInteraction::SeeThrough`]);
//! instead the parts of them right in front of the lens or between the
//! camera and the rider are faded out.
//!
//! [`SeeThroughMaterial`] is a [`StandardMaterial`] with a small fragment
//! shader (`see_through.wesl`) that discards fragments in a 4 × 4 ordered
//! dither (screen-door transparency) by [`keep`]: no blending, so depth
//! sorting stays as for opaque meshes, and the shadow pass
//! (`see_through_prepass.wesl`) still draws the whole tree – a faded crown
//! keeps its shadow; only see-through crowns of twigs (vertex alpha,
//! [`with_crown_alpha`]) cast part of theirs. [`keep`] is the CPU twin of the shader, for the tests.

use bevy::asset::{AssetPath, embedded_asset, embedded_path};
use bevy::material::descriptor::RenderPipelineDescriptor;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{
    ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline,
    MaterialPlugin,
};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, SpecializedMeshPipelineError};
use bevy::shader::ShaderRef;

use crate::camera::CameraFocus;
use crate::world_globals::{WithGlobals, WorldGlobals};

/// A standard material whose fragments fade out near the camera and in
/// the line of sight to the rider. Use it for see-through objects only.
pub type SeeThroughMaterial = ExtendedMaterial<StandardMaterial, WithGlobals<SeeThroughFade>>;

/// Within this distance of the camera nothing of a see-through object is
/// drawn (m); it fades in over [`FADE_RAMP_M`] beyond.
pub const NEAR_FADE_M: f32 = 3.0;
/// Radius of the faded tube along the line of sight at the camera and at
/// the rider (m): a cone that frames the rider.
pub const SIGHT_RADIUS_EYE_M: f32 = 0.8;
pub const SIGHT_RADIUS_RIDER_M: f32 = 2.0;
/// Width of the soft edge of every faded region (m).
pub const FADE_RAMP_M: f32 = 1.2;
/// The sight tube ends this far before the rider's head (m), so trees
/// right next to the rider stay.
pub const RIDER_GAP_M: f32 = 1.0;

pub struct SeeThroughPlugin;

impl Plugin for SeeThroughPlugin {
    fn build(&self, app: &mut App) {
        bevy::shader::load_shader_library!(app, "tree_path.wesl");
        bevy::shader::load_shader_library!(app, "bark.wesl");
        bevy::shader::load_shader_library!(app, "crown.wesl");
        embedded_asset!(app, "see_through.wesl");
        embedded_asset!(app, "see_through_prepass.wesl");
        app.add_plugins(MaterialPlugin::<SeeThroughMaterial>::default())
            .init_resource::<crate::world_globals::WorldGlobals>()
            .add_systems(PostUpdate, update_focus.after(crate::camera::follow));
    }
}

/// The fade parameters (one uniform, binding 100 after the standard
/// material's bindings).
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, PartialEq)]
#[bind_group_data(SeeThroughKey)]
pub struct SeeThroughFade {
    /// x: [`NEAR_FADE_M`], y/z: sight radius at the eye/at the focus,
    /// w: [`FADE_RAMP_M`].
    #[uniform(100)]
    pub shape: Vec4,
    /// How the vertex shader finds a vertex's height above the tree's foot
    /// for the sway: x 0 = from uv.x (merged package trees), 1 = the
    /// mesh's local y plus y (a part of a route tree). z, w: a wet road
    /// darkens it by the share z and gives it the roughness w
    /// ([`crate::ground_detail::wet_look`]; z 0: not).
    #[uniform(100)]
    pub sway: Vec4,
    /// x: which level this material draws (0 the basic models, 1 the close
    /// ones), y / z the cross-fade bands at the close and the shadow
    /// radius (m), w: 1 draws only the trees the solid pipeline leaves out
    /// ([`crate::tree_path`]).
    #[uniform(100)]
    pub close_side: Vec4,
    /// The mountains' shadow (`terrain_shadow`, bindings 121 – 122; its
    /// transform is in [`crate::world_globals`]).
    #[texture(121)]
    #[sampler(122)]
    pub terrain_shadow_map: Option<Handle<Image>>,
    /// The bark on the wood ([`crate::bark::look`]) and the patterns on the
    /// crowns ([`crate::crowns::put`]): all 0 = none.
    #[uniform(100)]
    pub bark: crate::bark::BarkLook,
    /// The barks' colours, then the crowns' patterns.
    #[texture(101, dimension = "2d_array")]
    #[sampler(102)]
    pub bark_albedo: Option<Handle<Image>>,
    #[texture(103, dimension = "2d_array")]
    pub bark_normal: Option<Handle<Image>>,
    /// Drawn by the pipeline without any discard ([`crate::tree_path`]).
    pub solid: bool,
}

/// The part of the material its pipelines depend on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SeeThroughKey {
    pub solid: bool,
}

impl From<&SeeThroughFade> for SeeThroughKey {
    fn from(m: &SeeThroughFade) -> Self {
        Self { solid: m.solid }
    }
}

/// Turns a pipeline of the tree material into the solid one: no test in
/// either stage's shader, and no fragment shader at all in a pass that only
/// writes depth (the shadow maps; WebGL 2 needs it there for the depth).
fn make_solid(d: &mut RenderPipelineDescriptor) {
    let has = |defs: &[bevy::shader::ShaderDefVal], name: &'static str| {
        defs.contains(&bevy::shader::ShaderDefVal::from(name))
    };
    let set = |defs: &mut Vec<bevy::shader::ShaderDefVal>| {
        defs.retain(|v| *v != bevy::shader::ShaderDefVal::from("MAY_DISCARD"));
        defs.push("TREE_SOLID".into());
    };
    set(&mut d.vertex.shader_defs);
    let depth_only = d.fragment.as_ref().is_some_and(|f| {
        f.targets.is_empty() && !has(&f.shader_defs, "UNCLIPPED_DEPTH_ORTHO_EMULATION")
    });
    if depth_only {
        d.fragment = None;
    } else if let Some(f) = d.fragment.as_mut() {
        set(&mut f.shader_defs);
    }
}

impl Default for SeeThroughFade {
    fn default() -> Self {
        Self {
            shape: Vec4::new(
                NEAR_FADE_M,
                SIGHT_RADIUS_EYE_M,
                SIGHT_RADIUS_RIDER_M,
                FADE_RAMP_M,
            ),
            sway: Vec4::new(1.0, 0.0, 0.0, 0.0),
            close_side: Vec4::new(
                0.0,
                crate::close_plants::BAND_M,
                crate::close_plants::SHADOW_BAND_M,
                0.0,
            ),
            terrain_shadow_map: None,
            bark: [Vec4::ZERO; 16],
            bark_albedo: None,
            bark_normal: None,
            solid: false,
        }
    }
}

impl MaterialExtension for SeeThroughFade {
    fn vertex_shader() -> ShaderRef {
        // `nosee=1` (10G): Bevy's standard shaders.
        crate::switches::shader_or_default(
            crate::switches::plain_trees(),
            ShaderRef::Path(
                AssetPath::from_path_buf(embedded_path!("see_through.wesl"))
                    .with_source("embedded"),
            ),
        )
    }

    fn fragment_shader() -> ShaderRef {
        crate::switches::shader_or_default(
            crate::switches::plain_trees(),
            ShaderRef::Path(
                AssetPath::from_path_buf(embedded_path!("see_through.wesl"))
                    .with_source("embedded"),
            ),
        )
    }

    /// The shadows' vertices: without the trees of the other pipeline.
    fn prepass_vertex_shader() -> ShaderRef {
        Self::prepass_fragment_shader()
    }

    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        if key.bind_group_data.solid {
            make_solid(descriptor);
        }
        Ok(())
    }

    /// The shadows of see-through crowns ([`with_crown_alpha`]).
    fn prepass_fragment_shader() -> ShaderRef {
        crate::switches::shader_or_default(
            crate::switches::plain_trees(),
            ShaderRef::Path(
                AssetPath::from_path_buf(embedded_path!("see_through_prepass.wesl"))
                    .with_source("embedded"),
            ),
        )
    }
}

/// A tree material whose parts with a vertex alpha below 1 are drawn
/// see-through, that share of their pixels in an ordered dither, and cast
/// that share of their shadow (`see_through_prepass.wesl`): the crowns of
/// twigs of bare trees and thinning autumn crowns (`flora::crown_form`).
/// Alpha-masked with a cutoff of 0 so the shadow pass runs the fragment
/// shader; nothing is cut by the mask itself.
pub fn with_crown_alpha(mut m: SeeThroughMaterial) -> SeeThroughMaterial {
    m.base.alpha_mode = AlphaMode::Mask(0.0);
    m
}

/// A see-through material on top of `base`.
pub fn see_through(base: StandardMaterial) -> SeeThroughMaterial {
    ExtendedMaterial {
        base,
        extension: Default::default(),
    }
}

/// A tree material that sways in the wind (spec §14 Phase 9, S4): its
/// meshes carry the height above the tree's foot in uv.x
/// (`package::tree_arrays`), or (`local_y_offset`) are a part of a tree
/// whose foot lies that far below the mesh's origin.
pub fn swaying(mut m: SeeThroughMaterial, local_y_offset: Option<f32>) -> SeeThroughMaterial {
    m.extension.sway = match local_y_offset {
        Some(y) => Vec4::new(1.0, y, 0.0, 0.0),
        None => Vec4::new(0.0, 0.0, 0.0, 0.0),
    };
    m
}

/// How far a vertex `height_m` above the foot of a tree of `tree_m`
/// sways at sway amount `amount` (0–1) and phase `phase` (rad), mirrored by
/// `see_through.wesl`: a steady lean downwind growing with the square of
/// the height, an oscillation on top, and a flutter of the twigs.
pub fn sway_offset(height_m: f32, tree_m: f32, amount: f32, phase: f32) -> f32 {
    if amount <= 0.0 || height_m <= 0.3 {
        return 0.0;
    }
    let k = (height_m / tree_m.max(1.0)).min(1.5);
    let bend = amount * k * k * (0.55 + 0.45 * phase.sin()) * 1.6;
    bend + 0.06 * amount * k * (phase * 4.3).sin()
}

/// The focus in [`WorldGlobals::focus`].
pub(crate) fn focus_uniform(focus: Option<Vec3>) -> Vec4 {
    match focus {
        Some(f) => f.extend(RIDER_GAP_M),
        None => Vec4::new(0.0, 0.0, 0.0, -1.0),
    }
}

/// How much of a see-through fragment at `p` is drawn for a camera at
/// `eye` and the focus `focus` ([`WorldGlobals::focus`]; 0 = none, 1 =
/// all); mirrors `see_through.wesl`.
pub fn keep(p: Vec3, eye: Vec3, focus: Vec4, fade: &SeeThroughFade) -> f32 {
    let shape = fade.shape;
    let ramp = shape.w.max(1e-3);
    let mut keep = ((p.distance(eye) - shape.x) / ramp).clamp(0.0, 1.0);
    if focus.w >= 0.0 {
        let to_focus = focus.truncate() - eye;
        let len = to_focus.length();
        if len > 1e-3 {
            let dir = to_focus / len;
            let along = (p - eye).dot(dir);
            if along > 0.0 {
                let off_axis = (p - eye - dir * along).length();
                let radius = shape.y + (shape.z - shape.y) * (along / len).min(1.0);
                let sight = ((off_axis - radius) / ramp).clamp(0.0, 1.0);
                // Ends softly before the focus.
                let end = ((len - focus.w - along) / ramp).clamp(0.0, 1.0);
                keep = keep.min(1.0 - end * (1.0 - sight));
            }
        }
    }
    keep
}

/// Hands the camera focus to the see-through materials.
pub(crate) fn update_focus(focus: Res<CameraFocus>, mut globals: ResMut<WorldGlobals>) {
    globals.focus = focus_uniform(focus.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keep(p: Vec3, eye: Vec3, focus: &Option<Vec3>) -> f32 {
        super::keep(p, eye, focus_uniform(*focus), &SeeThroughFade::default())
    }

    #[test]
    fn fades_right_in_front_of_the_lens() {
        let fade = None;
        let eye = Vec3::new(5.0, 2.0, 5.0);
        assert_eq!(keep(eye + Vec3::X, eye, &fade), 0.0);
        assert_eq!(keep(eye + Vec3::X * NEAR_FADE_M, eye, &fade), 0.0);
        let half = keep(
            eye + Vec3::X * (NEAR_FADE_M + FADE_RAMP_M / 2.0),
            eye,
            &fade,
        );
        assert!((half - 0.5).abs() < 1e-4, "{half}");
        assert_eq!(keep(eye + Vec3::X * 10.0, eye, &fade), 1.0);
    }

    #[test]
    fn fades_between_the_camera_and_the_rider_only() {
        let eye = Vec3::new(0.0, 3.0, 8.0);
        let head = Vec3::new(0.0, 1.2, -4.0);
        let fade = Some(head);
        // Half way, on the line of sight: gone; 3 m beside it: drawn.
        let mid = eye.lerp(head, 0.5);
        assert_eq!(keep(mid, eye, &fade), 0.0);
        assert!(keep(mid + Vec3::X * 0.9, eye, &fade) < 0.5);
        assert_eq!(keep(mid + Vec3::X * 3.5, eye, &fade), 1.0);
        // Behind the rider and behind the camera (beyond the near fade): drawn.
        assert_eq!(keep(head + (head - eye) * 0.5, eye, &fade), 1.0);
        assert_eq!(keep(eye + (eye - head) * 0.5, eye, &fade), 1.0);
        // Right at the rider (inside the gap): drawn.
        let at_rider = head + (eye - head).normalize() * 0.2;
        assert_eq!(keep(at_rider, eye, &fade), 1.0);
        // Without a focus, only the near fade.
        assert_eq!(keep(mid, eye, &None), 1.0);
    }

    /// Every function the tree shaders call is declared in them, imported
    /// or built in: a call without its declaration (the close level's
    /// first build, 2026-12-21) leaves the trees undrawn, and only a run
    /// with a GPU says so. Both shaders share the uniform's layout and do
    /// the close level's test (spec 4.6.1 T2).
    #[test]
    fn the_tree_shaders_declare_what_they_call() {
        const BUILT_IN: [&str; 40] = [
            "abs",
            "saturate",
            "select",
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
            "vec3",
            "vec4",
            "vec2",
            "array",
            "dpdx",
            "dpdy",
            "cross",
            "inverseSqrt",
            "textureSampleGrad",
            "f32",
            "u32",
            "i32",
            "atan2",
            "asin",
            "cos",
            "round",
            "fract",
            "sqrt",
            "step",
            // (A condition of two parts.)
            "VISIBILITY_RANGE_DITHER",
        ];
        let main = include_str!("see_through.wesl");
        let prepass = include_str!("see_through_prepass.wesl");
        let paths = include_str!("tree_path.wesl");
        let bark = include_str!("bark.wesl");
        let crown = include_str!("crown.wesl");
        for (file, src) in [
            ("main", main),
            ("prepass", prepass),
            ("paths", paths),
            ("bark", bark),
            ("crown", crown),
        ] {
            let code: String = src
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
                let declared = code.contains(&format!("fn {name}("));
                let imported = code
                    .split(';')
                    .any(|s| s.trim_start().starts_with("import") && s.contains(name));
                assert!(declared || imported, "{file}: `{name}` is not declared");
            }
            assert!(
                called > 3 || file == "bark" || file == "crown",
                "{file}: {called} calls"
            );
        }
        // The same uniform, field by field (the shadows leave out the bark
        // at its end).
        let fields = |src: &str| -> Vec<String> {
            let from = src.find("struct SeeThroughFade {").unwrap();
            let body = &src[from..from + src[from..].find('}').unwrap()];
            body.lines()
                .filter(|l| l.contains(": vec4<f32>,"))
                .map(|l| l.trim().to_owned())
                .collect()
        };
        assert_eq!(fields(main), fields(prepass));
        assert_eq!(fields(main).len(), 3);
    }

    #[test]
    fn the_focus_reaches_the_globals() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<CameraFocus>()
            .init_resource::<WorldGlobals>()
            .add_systems(Update, update_focus);
        app.update();
        assert_eq!(app.world().resource::<WorldGlobals>().focus.w, -1.0);
        let head = Vec3::new(1.0, 2.0, 3.0);
        app.world_mut().resource_mut::<CameraFocus>().0 = Some(head);
        app.update();
        assert_eq!(
            app.world().resource::<WorldGlobals>().focus,
            head.extend(RIDER_GAP_M)
        );
    }
}

crate::terrain_shadowed!(SeeThroughFade);
