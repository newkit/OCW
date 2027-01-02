//! Rider and bike materials (spec §14 Phase 8 T6): every part of the near
//! models gets a real material instead of a flat paint slot – carbon weave
//! under a clear coat, spun / brushed metal, rubber with a tread, grips,
//! saddle leather, jersey knit with mesh side panels, lycra, plastics with
//! a gloss or matte finish – and the garments carry the jersey designer's
//! pattern, colours and race number (`ocw_core::kit`). One material type,
//! [`GearMaterial`]: the standard PBR material with the `gear.wesl`
//! fragment shader.
//!
//! The kind of a part comes from its paint slot and node ([`kind_of`]),
//! its colours and finish from the look ([`surface`]). The far LOD (the
//! bike's `lod1`, past `riders::LOD_DISTANCE_M`) keeps plain
//! [`StandardMaterial`]s in the kit's colours (the jersey in its dominant
//! colour): cheap at a distance. Meshes for the shader carry their rest
//! coordinates ([`gear_mesh`]). With the material library's gear layers
//! (`ocw_assets::materials::GEAR_IDS`, CC0) knit, carbon and leather are
//! textured; without them they are procedural.

use bevy::asset::{AssetPath, RenderAssetUsages, embedded_asset, embedded_path};
use bevy::math::Affine3A;
use bevy::mesh::PrimitiveTopology;
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialPlugin};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;
use ocw_assets::model::{Model, Primitive};
use ocw_assets::slots;
use ocw_core::kit::Garment;
use ocw_core::{Finish, KitPattern};

use crate::materials::MaterialLibrary;
use crate::riders::{AvatarColours, tint_color};

pub type GearMaterial = ExtendedMaterial<StandardMaterial, GearExtension>;

/// `OCW_GEAR=off`: riders and bikes in plain materials everywhere, as
/// before T6 (frame-time comparisons, slow GPUs).
pub fn off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("OCW_GEAR").is_ok_and(|v| v == "off"))
}

/// What a part is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GearKind {
    /// Skin, hair, lenses, lights, small details: the slot's colour.
    Plain,
    /// Painted frame and decals: a clear coat.
    Paint,
    /// Bare carbon: the weave under a clear coat (frames, rims, bars).
    Carbon,
    /// Brushed / spun metal (cassette, chainrings, spokes, hubs) and the
    /// anodised components (stems, posts, derailleurs).
    Metal,
    /// Tyres: the tread and the walls.
    Tyre,
    /// Bar tape and grips.
    Grip,
    /// The saddle.
    Leather,
    /// Jersey, socks: knit.
    Knit,
    /// Shorts, skinsuit, gloves, overshoes: lycra.
    Lycra,
    /// Helmet shell, shoe uppers, bottles: gloss or matte.
    Plastic,
    /// The padded palm of gel gloves.
    Pad,
    /// The "newk it" livery's paint (spec 14 Phase 15, *The "newk it"
    /// bike*): at the front a deep glossy black with holographic slivers –
    /// short needles, each glinting a rainbow colour by the angle –, fading
    /// towards the rear into a colour-shift pearl without flakes (magenta
    /// face on, burgundy, then gold to green at grazing angles), all under
    /// a high-gloss clear coat.
    Flake,
    /// Hair, eyebrows, moustaches and beards (4N *Faces*): fine strands,
    /// and where the mesh carries a density (vertex colours) the hair
    /// thins into the skin's colour.
    Hair,
    /// The lens of a rider's glasses (4C): a smooth shell that reflects
    /// the surroundings (computed from the scene's sky colour and sun, no
    /// texture) over what it lets through of the eyes.
    Lens,
}

impl GearKind {
    /// The shader's code (`gear.wesl`, KIND_*).
    pub fn code(self) -> u32 {
        self as u32
    }
}

/// The material of a mesh in paint slot `slot` on the model node `node`.
pub fn kind_of(slot: &str, node: &str) -> GearKind {
    match slot {
        // (Not the time-trial helmet's visor, nor a bike's lamp.)
        "lens" | "lens_clear" if node.starts_with("glasses") => GearKind::Lens,
        "frame" | "decal" => GearKind::Paint,
        "flake" => GearKind::Flake,
        s if s.starts_with("livery_") => GearKind::Paint,
        "carbon" | "rim" => GearKind::Carbon,
        "metal" | "alloy" | "anodised_green" | "spoke_black" | "chrome" => GearKind::Metal,
        "component" if node == ocw_assets::pose::bike_nodes::SADDLE => GearKind::Leather,
        "component" => GearKind::Metal,
        "tyre" | "tyre_wall" | "tyre_colour" => GearKind::Tyre,
        "bar_tape" | "bar_tape_pink" | "grip" => GearKind::Grip,
        "jersey" if node.starts_with("suit_") => GearKind::Lycra,
        "jersey" | "sock" | "sock_aero" => GearKind::Knit,
        "shorts" | "overshoe" | "glove" => GearKind::Lycra,
        "glove_pad" => GearKind::Pad,
        "helmet" | "shoe" | "shoe_race" | "bottle" | "bottle_black" => GearKind::Plastic,
        "hair" | "facial_hair" => GearKind::Hair,
        _ => GearKind::Plain,
    }
}

/// How much a clear lens covers what is behind it (its alpha).
pub const CLEAR_LENS_COVER: f32 = 0.16;

/// How much a light lens chosen in the dressing room (clear, yellow,
/// rose) covers the eyes behind it (4C, v7.96).
pub const LIGHT_LENS_COVER: f32 = 0.35;

/// How much a dark and a mirrored lens cover: the eyes stay a darker
/// shade behind a dark one, a mirror hides nearly all.
pub const DARK_LENS_COVER: f32 = 0.96;
pub const MIRROR_LENS_COVER: f32 = 0.98;

/// What a lens reflects face on (at a grazing angle all of them mirror):
/// a coated dark or light lens, a mirrored one.
pub const LENS_REFLECTS: f32 = 0.09;
pub const MIRROR_LENS_REFLECTS: f32 = 0.7;

/// The steps of the self-tinting lens' level and of the sky's share: few
/// enough that riders share their materials, too many to see one.
pub const TINT_STEPS: f32 = 32.0;
pub const SKY_STEPS: f32 = 4.0;

/// The holographic slivers' cell (m; `gear.wesl`, KIND_FLAKE): one sliver
/// per cell in each of two offset layers, a share of the cells holding one.
pub const FLAKE_SIZE_M: f32 = 0.0016;

/// The "newk it" fade (`gear.wesl`, KIND_FLAKE): along the bike's rest
/// coordinates z + 0.35 (y − 0.7) (+z is the rear) from the black at −0.06
/// to the colour-shift pearl at 0.2 – the head tube, fork and down tube
/// black, the top tube turning from its middle, the seat tube, stays and
/// chainstays pearl; w: the share of cells with a sliver on the black.
pub const FLAKE_FADE: Vec4 = Vec4::new(-0.06, 0.2, 0.35, 0.5);

/// A sliver's length as a share of its cell (shortest, longest): 1.0 –
/// 1.4 mm, the needles of a holographic flake paint at bike scale.
pub const SLIVER_LEN: Vec2 = Vec2::new(0.6, 0.9);

/// A sliver's half width (m): 0.07 mm, a needle 7 – 10 times as long as
/// it is wide.
pub const SLIVER_HALF_W_M: f32 = 0.00007;

/// How far a sliver's centre strays from its cell's centre (share of the
/// cell; the slivers poking out of their cell are cut there).
pub const SLIVER_JITTER: f32 = 0.2;

/// How far a sliver's own facet tilts from the surface (tangent share):
/// each one catches the light at its own angle, so they glint densely
/// round a highlight and few glint in the shade.
pub const SLIVER_TILT: f32 = 0.6;

/// The roughness of a sliver's foil.
pub const SLIVER_ROUGH: f32 = 0.18;

/// How much of the room a sliver's foil reflects unless its facet faces
/// the eye (the lamps' and the sun's highlights come from the lighting):
/// the black stays black between the glints.
pub const SLIVER_DIM: f32 = 0.08;

/// The black's and the pearl's base layer under the clear coat: metallic,
/// roughness (`gear.wesl`'s twins).
pub const BLACK_ROUGH: f32 = 0.2;
pub const PEARL_METALLIC: f32 = 0.7;
pub const PEARL_ROUGH: f32 = 0.3;

/// The colour-shift pearl (linear; `gear.wesl`'s twins): face on (fuchsia
/// #E01CB8), the deep purple-burgundy (#5A0C48), the gold-olive (#B0A030)
/// and the green at grazing angles (#3C8A3C).
pub const PEARL_FACE: Vec3 = Vec3::new(0.7454, 0.0116, 0.4793);
pub const PEARL_MID: Vec3 = Vec3::new(0.1022, 0.0037, 0.0648);
pub const PEARL_GOLD: Vec3 = Vec3::new(0.4341, 0.3515, 0.0296);
pub const PEARL_GRAZE: Vec3 = Vec3::new(0.0452, 0.2542, 0.0452);

/// The view angles (degrees from the surface's normal) of the pearl's
/// colours: the face colour up to x, the burgundy at y, the gold at z, the
/// green from w.
pub const PEARL_STOPS: Vec4 = Vec4::new(8.0, 30.0, 55.0, 75.0);

/// The pearl's grain (m): a fine metallic shimmer, no glitter.
pub const PEARL_GRAIN_M: f32 = 0.0003;

/// WGSL's `smoothstep`.
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much of the "newk it" paint is the pearl at fade coordinate `fz`
/// (0: the black, 1: the pearl; `gear.wesl`, KIND_FLAKE).
pub fn pearl_share(fz: f32) -> f32 {
    smoothstep(FLAKE_FADE.x, FLAKE_FADE.y, fz)
}

/// The share of cells holding a sliver at fade coordinate `fz`: the
/// flake's own on the black, fading out faster than the black, none on
/// the pearl.
pub fn flake_share(fz: f32) -> f32 {
    let black = 1.0 - pearl_share(fz);
    FLAKE_FADE.w * black * black * black
}

/// The colour-shift pearl's colour (linear) seen at `cos_view` (the
/// cosine between the surface's normal and the eye).
pub fn pearl_colour(cos_view: f32) -> Vec3 {
    let deg = cos_view.clamp(0.0, 1.0).acos().to_degrees();
    let s = PEARL_STOPS;
    let c = PEARL_FACE.lerp(PEARL_MID, smoothstep(s.x, s.y, deg));
    let c = c.lerp(PEARL_GOLD, smoothstep(s.y, s.z, deg));
    c.lerp(PEARL_GRAZE, smoothstep(s.z, s.w, deg))
}

/// How much of a pixel `px` (m) wide a sliver covers at `q` (m, from its
/// centre in the surface's plane) when it runs along `dir` (unit) with
/// half length `half_len` (m): a needle of [`SLIVER_HALF_W_M`], soft over
/// one pixel and thinned when it is finer than the pixel.
pub fn sliver_cover(q: Vec2, dir: Vec2, half_len: f32, px: f32) -> f32 {
    let along = q.dot(dir).clamp(-half_len, half_len);
    let dist = (q - dir * along).length();
    let hw = SLIVER_HALF_W_M.max(px * 0.5);
    let edge = 1.0 - smoothstep(hw - px * 0.5, hw + px * 0.5, dist);
    edge * (SLIVER_HALF_W_M * 2.0 / px.max(1e-9)).min(1.0)
}

/// Bare carbon's share of the ambient light (`gear.wesl`'s
/// `CARBON_AMBIENT`): with all of the warm ambient light its specular on
/// the dark base read grey-brown in the bright workshop; the lamps'
/// highlights on the clear coat and the weave stay.
pub const CARBON_AMBIENT: f32 = 0.3;

/// The base layer's reflectance under bare carbon's clear coat (0.5 is
/// the 4 % of most dielectrics; 0.2 gives 0.6 %).
pub const CARBON_REFLECTANCE: f32 = 0.2;

/// The brightest bare carbon base (linear, per channel): near-black.
pub const CARBON_MAX_LINEAR: f32 = 0.006;

/// The base colour of bare carbon: the part's colour darkened to
/// near-black ([`CARBON_MAX_LINEAR`]) with a cool tint, as the resin over
/// the black fibres looks.
pub fn carbon_base(c: Color) -> Color {
    let l = c.to_linear();
    let max = l.red.max(l.green).max(l.blue).max(1e-6);
    let k = (CARBON_MAX_LINEAR / max).min(1.0);
    let lum = (l.red + l.green + l.blue) / 3.0 * k;
    Color::linear_rgb(lum * 0.92, lum * 0.96, lum * 1.08)
}

/// How a metal surface is brushed (the twin of `gear.wesl`'s `brush`):
/// round parts about an axle are spun (rings), tubes elsewhere brushed
/// along their length, flat faces plain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brush {
    Spun,
    Linear,
    Plain,
}

/// Within this distance (m) of the node's x axis a tube along it is an
/// axle part (hub barrel, bottom bracket): spun.
pub const AXLE_R: f32 = 0.03;

/// The brushing at rest point `q` with rest normal `normal` on a surface
/// curved round `axis` (rest coordinates; `None`: a flat face).
pub fn brush(normal: Vec3, axis: Option<Vec3>, q: Vec3) -> Brush {
    if normal.x.abs() > 0.7 {
        // A face across the axle: discs, flanges, rings, rotors.
        return Brush::Spun;
    }
    let Some(a) = axis else {
        return Brush::Plain;
    };
    if a.x.abs() > 0.9 && Vec2::new(q.y, q.z).length() < AXLE_R {
        Brush::Spun
    } else {
        Brush::Linear
    }
}

/// A unit vector across the unit normal `n` (the twin of `gear.wesl`'s
/// `any_tangent`): the tangent of a brushed metal's flat faces, which have
/// no brushing but are lit by the anisotropic highlight like the rest of
/// their material – with strength 0 any frame gives the plain highlight,
/// none at all (zero vectors) a division by zero.
pub fn any_tangent(n: Vec3) -> Vec3 {
    let a = if n.x.abs() > 0.7 { Vec3::Y } else { Vec3::X };
    n.cross(a).normalize()
}

/// The garment whose pattern a slot carries.
pub fn garment_of(slot: &str) -> Option<Garment> {
    match slot {
        "jersey" => Some(Garment::Jersey),
        "shorts" => Some(Garment::Shorts),
        "helmet" => Some(Garment::Helmet),
        "sock" | "sock_aero" => Some(Garment::Socks),
        _ => None,
    }
}

/// How the self-tinting lens (4C) is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LensTint {
    /// At this level (0 clear … 1 dark, `ocw_core::glasses::tint`).
    Level(f32),
    /// Its picture in the dressing room: the rider's left half dark, the
    /// right half clear – both ends at once.
    Halves,
}

/// Whether the model's part in slot `slot` on `node` is the lens of a
/// rider's glasses.
pub fn is_lens(slot: &str, node: &str) -> bool {
    kind_of(slot, node) == GearKind::Lens
}

/// Uniform of `gear.wesl`.
#[derive(Debug, Clone, Copy, PartialEq, Reflect, ShaderType)]
pub struct GearLook {
    /// x: kind; y: garment (0 none, 1 jersey, 2 shorts, 3 helmet); z:
    /// pattern. The w component packs the FLAG_* bits, including the
    /// skin marker used to select the near model's vertex shader.
    pub mode: Vec4,
    /// x: race number; y: detail strength; z: detail size (m); w:
    /// anisotropy.
    pub params: Vec4,
    /// Linear colours: the garment's own, first, second, third.
    pub base: Vec4,
    pub first: Vec4,
    pub second: Vec4,
    pub third: Vec4,
    /// Per texture layer: mean albedo (linear), repeat size (m).
    pub layers: [Vec4; 3],
    /// The rider's name on the newk.it kit's jersey and shorts
    /// (`ocw_core::kit::newkit::pack_name`; zero on everything else, so
    /// other parts still share their materials across riders).
    pub name: UVec4,
}

pub const FLAG_THREE: u32 = 1;
pub const FLAG_TEXTURED: u32 = 2;
pub const FLAG_MESH_PANELS: u32 = 4;
/// A bike's part: it mirrors the sky and the ground (`gear.wesl`,
/// `bike_world`), and its vertices say their finish
/// ([`ocw_assets::finish`]).
pub const FLAG_BIKE: u32 = 8;
/// The finishes in this paint slot have their own colours (bare metal and
/// black parts); the others – paint, anodising, coloured tape and tyres –
/// keep the slot's and take the finish's gloss and detail only.
pub const FLAG_OWN_TONES: u32 = 16;

/// Skin and the details on it share the hair and kit's eye-relative
/// projection. The flag selects the vertex stage even on plain parts.
const FLAG_SKIN: u32 = 32;

/// The flags of a bike part's paint slot (0: not one).
fn bike_flags(slot: &str, node: &str) -> u32 {
    // (The wire glasses' metal and the letters on a hat are the rider's.)
    if node.starts_with("glasses") || node.starts_with("helmet") {
        return 0;
    }
    match slot {
        "metal" | "alloy" | "component" | "chrome" | "bar_tape" | "tyre" => {
            FLAG_BIKE | FLAG_OWN_TONES
        }
        "frame" | "decal" | "flake" | "carbon" | "rim" | "anodised_green" | "spoke_black"
        | "tyre_wall" | "tyre_colour" | "bar_tape_pink" | "grip" | "bottle" | "bottle_black" => {
            FLAG_BIKE
        }
        s if s.starts_with("livery_") => FLAG_BIKE,
        _ => 0,
    }
}

/// The layers' repeats without the library (the shader fades by them).
const DEFAULT_LAYERS: [Vec4; 3] = [
    Vec4::new(0.3, 0.3, 0.3, 0.06),
    Vec4::new(0.05, 0.05, 0.05, 0.04),
    Vec4::new(0.05, 0.05, 0.05, 0.15),
];

impl GearLook {
    pub fn kind(&self) -> u32 {
        self.mode.x as u32
    }

    pub fn flags(&self) -> u32 {
        self.mode.w as u32
    }

    fn set_flag(&mut self, flag: u32, on: bool) {
        let f = if on {
            self.flags() | flag
        } else {
            self.flags() & !flag
        };
        self.mode.w = f as f32;
    }
}

/// The shader's part of [`GearMaterial`]. Bindless where the platform
/// has it (`gear.wesl`: the index table at binding 100, the looks at 101;
/// bindings 50–53 otherwise): the materials of all riders share a slab, so
/// their draws batch – with a bind group per rider and part, 30 riders
/// cost several milliseconds per frame.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
#[data(50, GearLook, binding_array(101))]
#[bindless(index_table(range(50..54), binding(100)))]
pub struct GearExtension {
    pub look: GearLook,
    #[texture(51, dimension = "2d_array")]
    #[sampler(52)]
    pub albedo: Option<Handle<Image>>,
    #[texture(53, dimension = "2d_array")]
    pub normal: Option<Handle<Image>>,
}

impl GearExtension {
    /// A plain part without a kit or textures (the pipeline warm-up's
    /// specimens).
    pub fn plain() -> Self {
        Self {
            look: GearLook {
                mode: Vec4::ZERO,
                params: Vec4::ZERO,
                base: Vec4::ONE,
                first: Vec4::ONE,
                second: Vec4::ONE,
                third: Vec4::ONE,
                layers: DEFAULT_LAYERS,
                name: UVec4::ZERO,
            },
            albedo: None,
            normal: None,
        }
    }
}

impl From<&GearExtension> for GearLook {
    fn from(e: &GearExtension) -> Self {
        e.look
    }
}

impl MaterialExtension for GearExtension {
    /// The clip position relative to the eye: a decal's lift survives far
    /// from the world's origin (`gear.wesl`, `local_to_clip`).
    fn vertex_shader() -> ShaderRef {
        crate::switches::shader_or_default(
            crate::switches::plain_arrays(),
            ShaderRef::Path(
                AssetPath::from_path_buf(embedded_path!("gear.wesl")).with_source("embedded"),
            ),
        )
    }

    fn fragment_shader() -> ShaderRef {
        // The bisect switch (10G): Bevy's standard shader.
        crate::switches::shader_or_default(
            crate::switches::plain_arrays(),
            ShaderRef::Path(
                AssetPath::from_path_buf(embedded_path!("gear.wesl")).with_source("embedded"),
            ),
        )
    }
}

/// What one part is drawn with: the base material's values and the
/// shader's uniform (Bevy-free values; tests).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GearSurface {
    pub kind: GearKind,
    pub garment: Option<Garment>,
    pub base: Color,
    pub metallic: f32,
    pub roughness: f32,
    pub clearcoat: f32,
    pub clearcoat_roughness: f32,
    /// The base layer's specular (StandardMaterial `reflectance`, 0.5 = 4 %).
    pub reflectance: f32,
    /// See-through (the round glasses' clear lenses, 4N *Faces*): drawn
    /// blended, the base colour's alpha its cover.
    pub clear: bool,
    /// A livery decal: it lies a fraction of a millimetre above a part in
    /// the gear shader, so it is drawn by the same vertex stage.
    pub livery: bool,
    pub look: GearLook,
}

fn lin(c: Color) -> Vec4 {
    let l = c.to_linear();
    Vec4::new(l.red, l.green, l.blue, 1.0)
}

/// The surface of a part in slot `slot` on node `node` (model colour
/// `model_color`, linear RGBA) for a rider in `colours`.
pub fn surface(
    slot: &str,
    node: &str,
    model_color: [f32; 4],
    colours: &AvatarColours,
) -> GearSurface {
    let s = slots::get(slot).unwrap_or(&slots::ALL[0]);
    // A frame painted "bare carbon" shows its weave (T6).
    let kind = if slot == "frame" && is_bare_carbon(colours.frame) {
        GearKind::Carbon
    } else {
        kind_of(slot, node)
    };
    let kit = &colours.kit;
    let mut base = tint_color(slot, model_color, colours);
    let mut metallic = s.metallic;
    let mut roughness = s.roughness;
    let (mut clearcoat, mut clearcoat_roughness) = (0.0, 0.5);
    let mut reflectance = 0.5;
    let finish = |f: Finish| match f {
        Finish::Gloss => (0.28, 0.85, 0.08),
        Finish::Matte => (0.7, 0.0, 0.5),
    };
    // Detail strength, size (m), anisotropy.
    let (mut strength, mut size, mut aniso) = (0.0, 0.01, 0.0);
    match kind {
        GearKind::Paint => {
            roughness = 0.38;
            clearcoat = 1.0;
            clearcoat_roughness = 0.06;
        }
        GearKind::Carbon => {
            metallic = 0.0;
            roughness = 0.4;
            clearcoat = 1.0;
            clearcoat_roughness = 0.05;
            (strength, size) = (1.0, 0.003);
            // The resin under the coat reflects little: the workshop's warm
            // lamps made a broad grey-brown sheen of the base layer; the
            // coat's sharp highlights stay.
            reflectance = CARBON_REFLECTANCE;
            // Black carbon near-black; a part that has its own lighter
            // colour (an alloy rim) keeps it.
            let l = base.to_linear();
            if slot == "frame" || l.red.max(l.green).max(l.blue) <= 0.04 {
                base = carbon_base(base);
            }
        }
        GearKind::Metal => {
            let anodised = matches!(slot, "component" | "alloy");
            (strength, size, aniso) = if anodised {
                (0.6, 0.0008, 0.35)
            } else {
                (1.0, 0.0008, 0.6)
            };
        }
        GearKind::Tyre => {
            roughness = roughness.max(0.82);
            (strength, size) = (1.0, 0.004);
        }
        GearKind::Grip => {
            roughness = 0.82;
            // A fine grain: the tape's turns are shapes of their own (15T).
            (strength, size) = (0.35, 0.0025);
        }
        GearKind::Leather => {
            roughness = 0.5;
            metallic = 0.0;
            (strength, size) = (1.0, 0.002);
        }
        GearKind::Knit => {
            roughness = 0.8;
            (strength, size) = (1.0, 0.004);
        }
        GearKind::Lycra => {
            roughness = 0.42;
            (strength, size) = (1.0, 0.003);
        }
        GearKind::Pad => {
            roughness = 0.75;
            (strength, size) = (1.0, 0.004);
        }
        GearKind::Flake => {
            // The shader sets the base layer per pixel (black, pearl,
            // slivers); the high-gloss clear coat over all of it.
            metallic = 0.0;
            roughness = BLACK_ROUGH;
            clearcoat = 1.0;
            clearcoat_roughness = 0.03;
            (strength, size) = (1.0, FLAKE_SIZE_M);
        }
        GearKind::Plastic => {
            let f = match slot {
                "helmet" => Some(kit.helmet_finish),
                "shoe" | "shoe_race" => Some(kit.shoe_finish),
                _ => None,
            };
            if let Some(f) = f {
                (roughness, clearcoat, clearcoat_roughness) = finish(f);
                metallic = 0.0;
            }
        }
        GearKind::Hair => {
            // The strands' width (m).
            (strength, size) = (1.0, 0.0012);
        }
        // Set with the lens' colour below.
        GearKind::Plain | GearKind::Lens => {}
    }
    // Socks carry a design only in the newk.it kit (its pink band); in
    // the others they stay one shared material.
    let garment = match garment_of(slot) {
        Some(Garment::Socks) if kit.pattern != KitPattern::Newkit => None,
        g => g,
    };
    let jersey = colours.jersey;
    let mut pattern = KitPattern::Plain;
    let mut number = 0;
    let mut first = jersey;
    match garment {
        Some(Garment::Jersey) => {
            pattern = kit.pattern;
            number = kit.number;
            base = jersey;
        }
        Some(Garment::Shorts) => {
            pattern = kit.pattern;
            number = kit.number;
        }
        Some(Garment::Helmet) => {
            if kit.helmet_pattern {
                pattern = kit.pattern;
            } else {
                first = base;
            }
        }
        Some(Garment::Socks) => pattern = kit.pattern,
        None => {}
    }
    // The newk.it kit prints the rider's name (jersey and shorts only).
    let name = if pattern == KitPattern::Newkit
        && matches!(garment, Some(Garment::Jersey | Garment::Shorts))
    {
        UVec4::from_array(kit.name)
    } else {
        UVec4::ZERO
    };
    let mut flags = 0;
    if kit.three && garment.is_some() {
        flags |= FLAG_THREE;
    }
    flags |= bike_flags(slot, node);
    // The scalp sits millimetres under the hair, as do the calves
    // under the socks. Projecting one layer via an f32 world position
    // can reverse their depth order far from the origin. Carry the
    // features laid on the face along with it.
    if matches!(
        slot,
        "skin" | "skin_line" | "eye" | "eye_white" | "eye_glint" | "iris" | "liner" | "lips"
    ) {
        flags |= FLAG_SKIN;
    }
    // Only garments carry the design's colours: everything else is shared
    // by every rider in the same colour (one material, batched draws; a
    // material per rider and part cost 10× the frame time with 30 riders).
    let (mut first, mut second, mut third) = if garment.is_some() {
        (lin(first), lin(kit.second), lin(kit.third))
    } else if kind == GearKind::Hair {
        // The skin the hair thins into at its edges; on the hair pieces
        // (not the brows and beards) how far it thins with the hairline
        // (4N Q36: x receding, y the crown).
        let thinning = if slot == "hair" && node.starts_with("hair") {
            Vec4::new(colours.hairline.0, colours.hairline.1, 0.0, 0.0)
        } else {
            Vec4::ZERO
        };
        (lin(colours.skin), thinning, Vec4::ZERO)
    } else if kind == GearKind::Flake {
        // The pearl's face colour (the shader's PEARL_FACE) and where the
        // fade runs (`gear.wesl`, KIND_FLAKE).
        (PEARL_FACE.extend(1.0), FLAKE_FADE, Vec4::ZERO)
    } else {
        (Vec4::ZERO, Vec4::ZERO, Vec4::ZERO)
    };
    // The mesh side panels (not under the newk.it kit's lettering).
    if kind == GearKind::Knit && garment == Some(Garment::Jersey) && pattern != KitPattern::Newkit {
        flags |= FLAG_MESH_PANELS;
    }
    // The lens chosen in the dressing room (4C, v7.96) on the glasses
    // (not the time-trial visor or a bike's lamp): its tint; a light lens
    // shows the eyes, a dark one lets little through, a mirror lens hides
    // them behind the sky it reflects; the self-tinting lens has the
    // colour of its level instead.
    // The cycling glasses that cost hearts (4C) come with their own lens
    // and frame colour.
    let pair = ocw_core::glasses::Pair::of_node(node);
    if let Some(p) = pair
        && slot == "glasses_frame"
        && colours.glasses_frame.is_none()
    {
        base = crate::riders::rgb(p.frame);
    }
    let own = pair.map(|p| {
        (
            crate::riders::rgb(p.lens),
            ocw_core::character::lens_mirrored(p.lens),
        )
    });
    let mut clear = false;
    if kind == GearKind::Lens {
        clear = true;
        let level = |t: f32| {
            let (c, cover) = ocw_core::glasses::tint((t * TINT_STEPS).round() / TINT_STEPS);
            crate::riders::rgb(c).with_alpha(cover)
        };
        let mut mirrored = false;
        base = match (colours.self_tint, colours.lens.or(own)) {
            (Some(LensTint::Level(t)), _) => level(t),
            // The dark half; the clear one is `third`.
            (Some(LensTint::Halves), _) => level(1.0),
            (None, Some((tint, m))) => {
                mirrored = m;
                let [r, g, b, _] = tint.to_srgba().to_u8_array();
                let light = ocw_core::character::lens_light(ocw_core::Rgb(
                    (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b),
                ));
                tint.with_alpha(if m {
                    MIRROR_LENS_COVER
                } else if light {
                    LIGHT_LENS_COVER
                } else {
                    DARK_LENS_COVER
                })
            }
            // The free glasses' own: the round ones' faint tint, the sport
            // wrap's smoke.
            (None, None) if slot == "lens_clear" => base.with_alpha(CLEAR_LENS_COVER),
            (None, None) => base.with_alpha(DARK_LENS_COVER),
        };
        (metallic, roughness, clearcoat, clearcoat_roughness) = (0.0, 0.12, 1.0, 0.04);
        // The reflection's colour (a mirror coat's own, bright; else a
        // neutral one) and its share face on.
        first = if mirrored {
            let c = lin(base).truncate();
            (c / c.max_element().max(0.05))
                .lerp(Vec3::ONE, 0.12)
                .extend(MIRROR_LENS_REFLECTS)
        } else {
            Vec3::ONE.extend(LENS_REFLECTS)
        };
        let halves = colours.self_tint == Some(LensTint::Halves);
        second = Vec4::new(
            (colours.open_sky * SKY_STEPS).round() / SKY_STEPS,
            f32::from(u8::from(halves)),
            0.0,
            0.0,
        );
        if halves {
            let c = level(0.0);
            third = lin(c).truncate().extend(c.alpha());
        }
    }
    GearSurface {
        kind,
        garment,
        base,
        clear,
        livery: slot.starts_with("livery_"),
        metallic,
        roughness,
        clearcoat,
        clearcoat_roughness,
        reflectance,
        look: GearLook {
            mode: Vec4::new(
                kind.code() as f32,
                garment.map_or(0.0, |g| (g.wire() + 1) as f32),
                pattern.wire() as f32,
                flags as f32,
            ),
            params: Vec4::new(f32::from(number), strength, size, aniso),
            base: lin(base),
            first,
            second,
            third,
            layers: DEFAULT_LAYERS,
            name,
        },
    }
}

/// Whether a frame colour is [`ocw_core::bike::BARE_CARBON`].
pub fn is_bare_carbon(c: Color) -> bool {
    let [r, g, b] = ocw_core::bike::BARE_CARBON.channels();
    c.to_srgba().to_u8_array()[..3] == [r, g, b]
}

impl GearSurface {
    /// The material (`glow`: lamps lit, the workshop's light set).
    pub fn material(&self, glow: bool) -> GearMaterial {
        GearMaterial {
            base: StandardMaterial {
                base_color: self.base,
                metallic: self.metallic,
                perceptual_roughness: self.roughness,
                clearcoat: self.clearcoat,
                clearcoat_perceptual_roughness: self.clearcoat_roughness,
                reflectance: self.reflectance,
                alpha_mode: if self.clear {
                    AlphaMode::Blend
                } else {
                    AlphaMode::Opaque
                },
                // Turns on the anisotropic lighting; the shader sets the
                // direction and strength (Bevy's own shader has no direction
                // to light with: these meshes have no tangents).
                anisotropy_strength: if crate::switches::plain_arrays() {
                    0.0
                } else {
                    self.look.params.w
                },
                emissive: if glow {
                    LinearRgba::from(self.base) * 8.0
                } else {
                    LinearRgba::BLACK
                },
                ..default()
            },
            extension: GearExtension {
                look: self.look,
                albedo: None,
                normal: None,
            },
        }
    }

    /// A key for sharing materials: equal surfaces, equal keys.
    pub fn key(&self, glow: bool) -> Vec<u32> {
        let l = &self.look;
        let mut k: Vec<u32> = [l.mode, l.params, l.base, l.first, l.second, l.third]
            .iter()
            .flat_map(|v| v.to_array())
            .map(f32::to_bits)
            .collect();
        k.extend(l.name.to_array());
        k.extend(
            [
                self.metallic,
                self.roughness,
                self.clearcoat,
                self.clearcoat_roughness,
                self.reflectance,
            ]
            .map(f32::to_bits),
        );
        k.extend(lin(self.base).to_array().map(f32::to_bits));
        k.push(u32::from(glow));
        k.push(u32::from(self.clear));
        k.push(self.base.alpha().to_bits());
        k
    }

    /// Whether the part needs the gear shader: its detail (carbon, metal,
    /// rubber, fabrics, leather) or the design's pattern, or what it
    /// mirrors (a bike's paint and bottles), or its position under
    /// another layer (skin and decals). Other plain and plastic parts
    /// are standard materials with their finish: they batch across riders
    /// (a material of its own per rider and part costs a draw of its own in
    /// every pass).
    pub fn needs_shader(&self) -> bool {
        match self.kind {
            GearKind::Plain => self.look.flags() & FLAG_SKIN != 0,
            _ if self.look.flags() & FLAG_BIKE != 0 => true,
            GearKind::Paint => self.livery,
            GearKind::Plastic => self.garment == Some(Garment::Helmet) && self.look.mode.z != 0.0,
            _ => true,
        }
    }

    /// The standard material of a part that needs no shader.
    pub fn plain_material(&self) -> StandardMaterial {
        StandardMaterial {
            base_color: self.base,
            metallic: self.metallic,
            perceptual_roughness: self.roughness,
            clearcoat: self.clearcoat,
            clearcoat_perceptual_roughness: self.clearcoat_roughness,
            reflectance: self.reflectance,
            alpha_mode: if self.clear {
                AlphaMode::Blend
            } else {
                AlphaMode::Opaque
            },
            ..default()
        }
    }

    /// The far LOD's plain material in the same colours.
    pub fn far_material(&self, colours: &AvatarColours, slot: &str) -> StandardMaterial {
        let base = if slot == "jersey" {
            colours.far_jersey
        } else {
            self.base
        };
        StandardMaterial {
            base_color: base,
            metallic: self.metallic,
            perceptual_roughness: self.roughness,
            ..default()
        }
    }
}

/// The rest coordinates of model node `i` for the shader: the rider's
/// rest pose (model space) and its body region; bike parts their node's
/// own coordinates.
///
/// A bike's part has no region: [`BIKE_PART`].
pub fn rest_frame(model: &Model, i: usize, rider: bool) -> (Affine3A, u32) {
    if rider {
        (
            model.world(i),
            ocw_assets::rider::body_region(model, i).code(),
        )
    } else {
        (Affine3A::IDENTITY, BIKE_PART)
    }
}

/// [`rest_frame`]'s region of a bike's part: its vertices carry their
/// finish there instead ([`ocw_assets::finish::pack`]).
pub const BIKE_PART: u32 = u32::MAX;

/// Where a head part's `uv_b.y` carries the hair's thinning rank instead
/// of the region (4N Q36): this + the rank (−1 … 1; `gear.wesl`
/// `HAIR_RANK_BASE`). The head is no garment, so its region is not read.
pub const HAIR_RANK_BASE: f32 = 8.0;

/// A mesh of `p` with the gear shader's coordinates: uv = rest (x, y),
/// uv_b = (rest z, body region); a head part with texture coordinates
/// (the hair pieces) has its thinning rank there instead of the region:
/// [`HAIR_RANK_BASE`] + `u`; a bike's part its finish.
pub fn gear_mesh(p: &Primitive, rest: Affine3A, region: u32) -> Mesh {
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    let r: Vec<Vec3> = p
        .positions
        .iter()
        .map(|v| rest.transform_point3(Vec3::from(*v)))
        .collect();
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, p.positions.clone());
    m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, p.normals.clone());
    m.insert_attribute(
        Mesh::ATTRIBUTE_UV_0,
        r.iter().map(|v| [v.x, v.y]).collect::<Vec<_>>(),
    );
    let ranked = region == ocw_core::kit::BodyRegion::Head.code()
        && !p.uvs.is_empty()
        && p.uvs.len() == p.positions.len();
    m.insert_attribute(
        Mesh::ATTRIBUTE_UV_1,
        r.iter()
            .enumerate()
            .map(|(i, v)| {
                if region == BIKE_PART {
                    [
                        v.z,
                        p.uvs.get(i).map_or(0.0, |uv| ocw_assets::finish::pack(*uv)),
                    ]
                } else if ranked {
                    [v.z, HAIR_RANK_BASE + p.uvs[i][0]]
                } else {
                    [v.z, region as f32]
                }
            })
            .collect::<Vec<_>>(),
    );
    // The faces' vertex colours (4N *Faces*): a shade on skin, eyes and
    // lips, the hair's density on brows and beards (`gear.wesl`).
    if p.colors.len() == p.positions.len() {
        m.insert_attribute(Mesh::ATTRIBUTE_COLOR, p.colors.clone());
    }
    // 16-bit where they fit: in the browser all meshes share one index
    // buffer that only grows (WebGL 2), and phones count it.
    m.insert_indices(crate::package::indices(
        p.indices.clone(),
        p.positions.len(),
    ));
    m
}

/// The library's gear layers, for materials made from now on.
#[derive(Resource, Clone)]
pub struct GearTextures {
    pub albedo: Handle<Image>,
    pub normal: Handle<Image>,
    pub layers: [Vec4; 3],
}

impl GearTextures {
    /// Gives a material the textures (knit, carbon and leather only).
    pub fn apply(&self, m: &mut GearMaterial) {
        let kind = m.extension.look.kind();
        let textured = [GearKind::Knit, GearKind::Carbon, GearKind::Leather]
            .iter()
            .any(|k| k.code() == kind);
        if !textured {
            return;
        }
        m.extension.albedo = Some(self.albedo.clone());
        m.extension.normal = Some(self.normal.clone());
        m.extension.look.layers = self.layers;
        m.extension.look.set_flag(FLAG_TEXTURED, true);
    }

    /// Takes the textures off again: the procedural detail is back.
    pub fn remove(m: &mut GearMaterial) {
        m.extension.albedo = None;
        m.extension.normal = None;
        m.extension.look.set_flag(FLAG_TEXTURED, false);
    }
}

pub struct GearMaterialPlugin;

impl Plugin for GearMaterialPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "gear.wesl");
        // What `gear.wesl` reads beside Bevy's own; the workshop app has
        // none of the world's renderers, which bring it too.
        crate::hemisphere::replace_bevys_ambient_light(app);
        crate::maps_library::add(app);
        app.add_plugins(MaterialPlugin::<GearMaterial>::default())
            .add_systems(PostUpdate, sync_gear_textures);
    }
}

/// Gives every gear material the library's layers once they are loaded
/// (materials made before and after), and takes them off when they go
/// (a phone short of memory, `material_stream`).
fn sync_gear_textures(
    mut commands: Commands,
    library: Option<Res<MaterialLibrary>>,
    textures: Option<Res<GearTextures>>,
    mut materials: ResMut<Assets<GearMaterial>>,
    mut events: MessageReader<AssetEvent<GearMaterial>>,
) {
    let gear = library.as_ref().and_then(|l| l.gear.as_ref());
    let maps = gear.and_then(|g| Some((g, g.maps.as_ref()?)));
    let have = textures.as_ref().map(|t| &t.albedo);
    if have != maps.map(|(_, m)| &m.albedo) {
        events.clear();
        let Some((g, m)) = maps else {
            for (_, m) in materials.iter_mut() {
                GearTextures::remove(m);
            }
            commands.remove_resource::<GearTextures>();
            return;
        };
        let t = GearTextures {
            albedo: m.albedo.clone(),
            normal: m.normal.clone(),
            layers: std::array::from_fn(|i| {
                let m = g.means[i];
                Vec4::new(m[0], m[1], m[2], g.sizes[i])
            }),
        };
        for (_, m) in materials.iter_mut() {
            t.apply(m);
        }
        commands.insert_resource(t);
        return;
    }
    let Some(textures) = textures else {
        events.clear();
        return;
    };
    let added: Vec<AssetId<GearMaterial>> = events
        .read()
        .filter_map(|e| match e {
            AssetEvent::Added { id } => Some(*id),
            _ => None,
        })
        .collect();
    for id in added {
        // (By the handle: WebGL 2 fills empty slots with a placeholder.)
        let bare = materials
            .get(id)
            .is_some_and(|m| m.extension.albedo.as_ref() != Some(&textures.albedo));
        if bare && let Some(mut m) = materials.get_mut(id) {
            textures.apply(&mut m);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::riders::avatar_colours;
    use ocw_core::{KitDesign, Rgb, RiderId, RiderLook};

    /// The riders' and bikes' plugin brings every shader library of ours
    /// that its shader reads: the workshop app has none of the world's
    /// renderers and drew neither bike nor rider (2026-12-29).
    #[test]
    fn the_material_brings_the_shader_libraries_it_reads() {
        let src = include_str!("gear.wesl");
        assert!(src.contains("pbr_ambient::sky_light("));
        // (A new one has to be added by the plugin, and here.)
        let ours: Vec<_> = src
            .lines()
            .filter(|l| l.starts_with("import ocw_render::"))
            .collect();
        assert_eq!(ours, ["import ocw_render::maps;"]);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Shader>()
            .init_asset::<Mesh>()
            .add_plugins(GearMaterialPlugin);
        assert!(app.is_plugin_added::<crate::hemisphere::AmbientLightPlugin>());
        assert!(app.is_plugin_added::<crate::maps_library::MapsLibraryPlugin>());
        // The ride's renderers ask for them again.
        crate::hemisphere::replace_bevys_ambient_light(&mut app);
        crate::maps_library::add(&mut app);
    }

    /// Every slot of the shipped models has its material kind, by node
    /// where the slot is shared (the saddle among the components, the
    /// skinsuit among the jersey's parts).
    #[test]
    fn materials_are_assigned_per_slot_and_node() {
        use GearKind::*;
        for (slot, node, want) in [
            ("frame", "bike", Paint),
            ("carbon", "bike", Carbon),
            ("rim", "wheel_front", Carbon),
            ("metal", "crank", Metal),
            ("metal", "wheel_rear", Metal),
            ("component", "handlebar", Metal),
            ("component", ocw_assets::pose::bike_nodes::SADDLE, Leather),
            ("tyre", "wheel_front", Tyre),
            ("tyre_wall", "wheel_rear", Tyre),
            ("bar_tape", "handlebar", Grip),
            ("jersey", "torso", Knit),
            ("jersey", "suit_pelvis", Lycra),
            ("jersey", "sleeve_upper_l", Knit),
            ("shorts", "pelvis", Lycra),
            ("sock", "shin_l", Knit),
            ("glove", "glove_full_r", Lycra),
            ("glove_pad", "glove_gel_l", Pad),
            ("helmet", "helmet_road", Plastic),
            ("shoe_race", "shoe_race_l", Plastic),
            ("skin", "head", Plain),
            ("hair", "hair_cap", Hair),
            ("hair", "face_features", Hair),
            ("facial_hair", "beard_full", Hair),
            ("iris", "face_features", Plain),
            ("lips", "face_lips", Plain),
            ("lens", "glasses_sport", Lens),
            ("lens", "glasses_casual", Lens),
            ("lens_clear", "glasses_round", Lens),
            ("lens", "helmet_tt", Plain),
            ("light_front", "bike", Plain),
        ] {
            assert_eq!(kind_of(slot, node), want, "{slot} on {node}");
        }
        // Every paint slot has a kind (Plain is a choice, not a gap).
        for s in slots::ALL {
            let _ = kind_of(s.name, "x");
        }
        assert_eq!(garment_of("jersey"), Some(Garment::Jersey));
        assert_eq!(garment_of("accent"), None);
    }

    /// The "newk it" livery's slots (spec 14 Phase 15, 15Q): the flake
    /// in the gear shader with its fade colour and range, the decals as
    /// clear-coated paint in the same shader (the same vertex stage: see
    /// `decals_keep_their_lift_far_from_the_origin`), anodised green, black
    /// spokes, pink tape.
    #[test]
    fn the_newkit_livery_has_its_materials() {
        assert_eq!(kind_of("flake", "bike"), GearKind::Flake);
        for s in ["livery_pink", "livery_light", "livery_ink", "livery_white"] {
            assert_eq!(kind_of(s, "bike"), GearKind::Paint, "{s}");
        }
        assert_eq!(
            kind_of("livery", "bike"),
            GearKind::Plain,
            "the bus's livery"
        );
        assert_eq!(kind_of("anodised_green", "wheel_front"), GearKind::Metal);
        assert_eq!(kind_of("spoke_black", "wheel_front"), GearKind::Metal);
        assert_eq!(kind_of("bar_tape_pink", "handlebar"), GearKind::Grip);
        assert_eq!(kind_of("bottle_black", "bike"), GearKind::Plastic);
        let c = colours(&RiderLook::default());
        let f = surface("flake", "bike", [0.004, 0.003, 0.006, 1.0], &c);
        assert!(f.needs_shader());
        assert_eq!(f.look.mode.x, GearKind::Flake.code() as f32);
        assert_eq!(f.look.second, FLAKE_FADE);
        assert_eq!(f.look.params.z, FLAKE_SIZE_M);
        assert!(f.clearcoat > 0.9);
        let m = f.look.first;
        assert!(m.x > m.y && m.z > m.y, "magenta: {m}");
        // The same surface for every rider: one material.
        let other = colours(&RiderLook {
            frame: ocw_core::Rgb(0x43A047),
            ..Default::default()
        });
        let g = surface("flake", "bike", [0.004, 0.003, 0.006, 1.0], &other);
        assert_eq!(f.key(false), g.key(false));
    }

    #[test]
    fn skin_and_the_layers_on_it_share_the_eye_relative_projection() {
        let c = colours(&RiderLook::default());
        let skin = surface("skin", "head", [1.0; 4], &c);
        assert_eq!(skin.kind, GearKind::Plain);
        assert_eq!(skin.base, c.skin);
        for (slot, node) in [
            ("skin", "head"),
            ("hair", "hair_cap"),
            ("skin_line", "face_lines"),
            ("eye_white", "face_features"),
            ("lips", "face_lips"),
            ("skin", "thigh_l"),
            ("shorts", "thigh_l"),
            ("skin", "shin_r"),
            ("sock", "shin_r"),
        ] {
            let s = surface(slot, node, [1.0; 4], &c);
            assert!(s.needs_shader(), "{slot} on {node}");
            if slot == "skin" {
                assert_eq!(s.key(false), skin.key(false), "one material per skin tone");
            }
        }
        assert!(!surface("felt", "hat", [1.0; 4], &c).needs_shader());
    }

    /// The down tube's "newk it" stays in front of the paint 25 km from a
    /// world's origin (user, 2026-12-21: only scraps of the word were left
    /// in Tenerife's pine forest). By way of the world position a vertex
    /// lands on 2 mm steps there, more than the decals' lift; relative to
    /// the eye (`gear.wesl`, `local_to_clip`, its twin here) none is lost.
    /// The decals must go through that shader too.
    #[test]
    fn decals_keep_their_lift_far_from_the_origin() {
        use ocw_assets::{bikes, livery, shipped};
        let figure = ocw_assets::figure::Figure::default();
        let m = bikes::build_with(
            ocw_core::bike::ProfileId::RoadAero,
            shipped::rider_model(),
            shipped::rider_low_model_for(figure),
            &[livery::FRAME_VARIANT],
        );
        let c = colours(&RiderLook::default());
        for s in [livery::PINK, livery::LIGHT, livery::YELLOW, livery::INK] {
            let s = surface(s, "bike", [1.0; 4], &c);
            assert!(s.needs_shader(), "in another vertex stage than the paint");
        }
        let wesl = include_str!("gear.wesl");
        assert!(wesl.contains("out.position = local_to_clip(world_from_local, vertex.position);"));
        assert!(wesl.contains("let node = world_from_local[3].xyz - view.world_position;"));
        // The surface's slopes too: static on the metal otherwise.
        assert!(!wesl.contains("dpdx(in.world_position"));
        assert!(!wesl.contains("dpdy(in.world_position"));

        let root = m.node(ocw_assets::pose::bike_nodes::ROOT).unwrap();
        let tris = |slot: &str| -> Vec<[Vec3; 3]> {
            m.nodes[root]
                .primitives
                .iter()
                .filter(|p| m.materials[p.material].name == slot)
                .flat_map(|p| {
                    p.indices
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|t| [0, 1, 2].map(|i| Vec3::from(p.positions[t[i] as usize])))
                })
                .collect()
        };
        // The outline is only on the down tube.
        let (word, paint) = (tris(livery::LIGHT), tris(livery::FLAKE));
        type ToClip = fn(&Mat4, &Mat4, &Mat4, Vec3) -> Vec4;
        let by_eye: ToClip = |world, eye, proj, v| {
            let node = world.w_axis.truncate() - eye.w_axis.truncate();
            let rel = node + Mat3::from_mat4(*world) * v;
            *proj * (Mat3::from_mat4(eye.inverse()) * rel).extend(1.0)
        };
        let by_world: ToClip = |world, eye, proj, v| {
            let p = *world * v.extend(1.0);
            (*proj * eye.inverse()) * p.truncate().extend(1.0)
        };
        // Bevy's camera: reversed depth, no far plane.
        let projection = |fov: f32, aspect: f32, near: f32| {
            let f = 1.0 / (fov * 0.5).tan();
            Mat4::from_cols(
                Vec4::new(f / aspect, 0.0, 0.0, 0.0),
                Vec4::new(0.0, f, 0.0, 0.0),
                Vec4::new(0.0, 0.0, 0.0, -1.0),
                Vec4::new(0.0, 0.0, near, 0.0),
            )
        };
        // The share of the word's triangles behind the paint.
        let hidden = |to_clip: ToClip, heading: f32, side: f32, away: f32| -> f32 {
            let world = Mat4::from_rotation_translation(
                Quat::from_rotation_y(heading),
                Vec3::new(-25_020.37, 1_340.21, -980.73),
            );
            let look = world.transform_point3(Vec3::new(0.0, 0.5, 0.0));
            let at = world.transform_point3(Vec3::new(side * away, 0.7, 0.0));
            let eye = Transform::from_translation(at)
                .looking_at(look, Vec3::Y)
                .to_matrix();
            let proj = projection(45f32.to_radians(), 16.0 / 9.0, 0.1);
            let clip = |t: &[Vec3; 3]| t.map(|v| to_clip(&world, &eye, &proj, v));
            let ndc = |v: Vec4| v.truncate() / v.w;
            let covers: Vec<[Vec3; 3]> = paint.iter().map(|t| clip(t).map(ndc)).collect();
            let (mut all, mut behind) = (0, 0);
            for t in word.iter().filter(|t| t[0].x * side > 0.0) {
                let q = clip(t);
                let p = ndc(q[0] + q[1] + q[2]);
                all += 1;
                // (Reversed depth: the nearer, the larger.)
                let in_front = covers.iter().any(|t| {
                    let [a, b, c] = *t;
                    let cross = |a: Vec3, b: Vec3| a.x * b.y - a.y * b.x;
                    let area = cross(b - a, c - a);
                    let (u, v) = (cross(p - a, c - a) / area, cross(b - a, p - a) / area);
                    area > 0.0
                        && u >= 0.0
                        && v >= 0.0
                        && u + v <= 1.0
                        && a.z + (b.z - a.z) * u + (c.z - a.z) * v > p.z
                });
                behind += usize::from(in_front);
            }
            assert!(all > 200, "{all}");
            behind as f32 / all as f32
        };
        let mut worst = 0.0f32;
        for heading in [0.0, 0.4, 1.1, 1.571, 2.6] {
            for side in [-1.0, 1.0] {
                for away in [2.0, 3.0, 8.0, 15.0] {
                    let h = hidden(by_eye, heading, side, away);
                    assert_eq!(h, 0.0, "heading {heading}, side {side}, {away} m");
                    worst = worst.max(hidden(by_world, heading, side, away));
                }
            }
        }
        // What the rider saw.
        assert!(worst > 0.2, "{worst}");
    }

    /// The "newk it" paint as the real one (user, 2026-12-12): the
    /// colour-shift pearl is fuchsia face on, deep burgundy at a mid angle
    /// and green at grazing angles (gold between); the holographic slivers
    /// lie only on the black and are needles; the shader carries the same
    /// numbers.
    #[test]
    fn the_newkit_paint_shifts_colour_and_flakes_only_the_black() {
        let face = pearl_colour(1.0);
        assert!(
            face.x > 0.5 && face.z > 0.3 && face.y < 0.05,
            "fuchsia: {face}"
        );
        let mid = pearl_colour(PEARL_STOPS.y.to_radians().cos());
        assert!(mid.x > mid.z && mid.z > mid.y, "purple-burgundy: {mid}");
        assert!(mid.length() < face.length() * 0.3, "deep: {mid}");
        let gold = pearl_colour(PEARL_STOPS.z.to_radians().cos());
        assert!(
            gold.x > gold.z && gold.y > gold.z * 5.0,
            "gold-olive: {gold}"
        );
        let graze = pearl_colour(0.05);
        assert!(
            graze.y > graze.x * 3.0 && graze.y > graze.z * 3.0,
            "green: {graze}"
        );
        // The colours as the reference paint's (sRGB).
        for (v, hex) in [
            (PEARL_FACE, [0xE0, 0x1C, 0xB8]),
            (PEARL_MID, [0x5A, 0x0C, 0x48]),
            (PEARL_GOLD, [0xB0, 0xA0, 0x30]),
            (PEARL_GRAZE, [0x3C, 0x8A, 0x3C]),
        ] {
            let l = Color::srgb_u8(hex[0], hex[1], hex[2]).to_linear();
            assert!(
                (Vec3::new(l.red, l.green, l.blue) - v).abs().max_element() < 1e-3,
                "{hex:?}: {v}"
            );
        }
        // No slivers on the pearl; the full share on the black, fading out
        // faster than the black.
        assert_eq!(flake_share(FLAKE_FADE.y), 0.0);
        assert_eq!(flake_share(0.5), 0.0);
        assert_eq!(flake_share(FLAKE_FADE.x - 0.1), FLAKE_FADE.w);
        let half = (FLAKE_FADE.x + FLAKE_FADE.y) / 2.0;
        assert!((pearl_share(half) - 0.5).abs() < 1e-5);
        assert!(flake_share(half) < FLAKE_FADE.w * 0.3);
        // Needles of 1 – 1.5 mm, 7 – 10 times as long as wide.
        let (short, long) = (SLIVER_LEN.x * FLAKE_SIZE_M, SLIVER_LEN.y * FLAKE_SIZE_M);
        assert!(short >= 0.0009 && long <= 0.0015, "{short} … {long}");
        assert!(
            short / (2.0 * SLIVER_HALF_W_M) >= 6.0,
            "a needle, not a dot"
        );
        // Its cover: full on the needle seen close, none beside it, along it
        // to its tip; thinned (not gone) when finer than a pixel.
        let dir = Vec2::X;
        let hl = long / 2.0;
        let px = 0.00002;
        assert!(sliver_cover(Vec2::ZERO, dir, hl, px) > 0.99);
        assert!(sliver_cover(Vec2::new(hl * 0.9, 0.0), dir, hl, px) > 0.99);
        assert_eq!(sliver_cover(Vec2::new(0.0, 0.0003), dir, hl, px), 0.0);
        assert_eq!(sliver_cover(Vec2::new(hl + 0.0003, 0.0), dir, hl, px), 0.0);
        let far = sliver_cover(Vec2::ZERO, dir, hl, 0.0007);
        assert!(far > 0.1 && far < 0.3, "{far}");
        // The shader's twins.
        let wesl = include_str!("gear.wesl");
        let v3 = |v: Vec3| format!("vec3<f32>({}, {}, {})", v.x, v.y, v.z);
        for line in [
            format!("const PEARL_FACE: vec3<f32> = {};", v3(PEARL_FACE)),
            format!("const PEARL_MID: vec3<f32> = {};", v3(PEARL_MID)),
            format!("const PEARL_GOLD: vec3<f32> = {};", v3(PEARL_GOLD)),
            format!("const PEARL_GRAZE: vec3<f32> = {};", v3(PEARL_GRAZE)),
            format!(
                "const PEARL_STOPS: vec4<f32> = vec4<f32>({:.1}, {:.1}, {:.1}, {:.1});",
                PEARL_STOPS.x, PEARL_STOPS.y, PEARL_STOPS.z, PEARL_STOPS.w
            ),
            format!(
                "const SLIVER_LEN: vec2<f32> = vec2<f32>({}, {});",
                SLIVER_LEN.x, SLIVER_LEN.y
            ),
            format!("const SLIVER_HALF_W_M: f32 = {SLIVER_HALF_W_M};"),
            format!("const SLIVER_JITTER: f32 = {SLIVER_JITTER};"),
            format!("const SLIVER_TILT: f32 = {SLIVER_TILT};"),
            format!("const SLIVER_ROUGH: f32 = {SLIVER_ROUGH};"),
            format!("const SLIVER_DIM: f32 = {SLIVER_DIM};"),
            format!("const BLACK_ROUGH: f32 = {BLACK_ROUGH};"),
            format!("const PEARL_METALLIC: f32 = {PEARL_METALLIC};"),
            format!("const PEARL_ROUGH: f32 = {PEARL_ROUGH};"),
            format!("const PEARL_GRAIN_M: f32 = {PEARL_GRAIN_M};"),
        ] {
            assert!(wesl.contains(&line), "gear.wesl lacks {line}");
        }
    }

    fn colours(look: &RiderLook) -> AvatarColours {
        avatar_colours(RiderId(1), true, Some(look))
    }

    /// The glasses' lens of the dressing room (4C, v7.96): none keeps the
    /// glasses' own; a light lens is see-through over the eyes, a dark
    /// one an opaque sunglass lens (round frames too), a mirror lens
    /// metallic and shiny; the time-trial visor and a bike's lamp keep
    /// theirs.
    #[test]
    fn the_glasses_lens_is_tinted_light_dark_or_mirrored() {
        use ocw_core::character::LENSES;
        let with = |lens| {
            colours(&RiderLook {
                character: ocw_core::Character {
                    lens,
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        let model = [0.006, 0.007, 0.009, 1.0];
        let own = surface("lens", "glasses_sport", model, &with(None));
        // Every lens goes through the shader, blended over the eyes.
        assert!(own.clear && own.needs_shader() && own.kind == GearKind::Lens);
        assert_eq!(own.base.alpha(), DARK_LENS_COVER);
        assert_eq!(own.look.first, Vec3::ONE.extend(LENS_REFLECTS));
        let blue = Some(LENSES[5].1);
        let m = surface("lens", "glasses_sport", model, &with(blue));
        assert_eq!(
            m.base,
            Color::srgb_u8(0x2F, 0x6F, 0xD6).with_alpha(MIRROR_LENS_COVER)
        );
        // A mirror: most of the surroundings, in its own colour.
        let r = m.look.first;
        assert_eq!(r.w, MIRROR_LENS_REFLECTS);
        assert!(r.z > r.x * 2.0, "blue: {r}");
        assert_ne!(m.key(false), own.key(false));
        let clear = surface(
            "lens_clear",
            "glasses_round",
            model,
            &with(Some(LENSES[0].1)),
        );
        assert!(clear.clear);
        assert_eq!(clear.base.alpha(), LIGHT_LENS_COVER);
        let smoke = surface(
            "lens_clear",
            "glasses_round",
            model,
            &with(Some(LENSES[1].1)),
        );
        assert_eq!(smoke.base.alpha(), DARK_LENS_COVER, "round sunglasses");
        assert_eq!(smoke.material(false).base.alpha_mode, AlphaMode::Blend);
        // The cycling glasses: their own lens and frame, or the chosen.
        for p in &ocw_core::glasses::PAIRS {
            let own = surface("lens", p.node, model, &with(None));
            let same = surface("lens", p.node, model, &with(Some(p.lens)));
            assert_eq!(own.key(false), same.key(false), "{}", p.kind);
            assert_eq!(surface("lens", p.node, model, &with(blue)).base, m.base);
            let frame = |c| {
                let look = RiderLook {
                    character: ocw_core::Character {
                        glasses_frame: c,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                surface("glasses_frame", p.node, model, &colours(&look)).base
            };
            assert_eq!(frame(None), crate::riders::rgb(p.frame), "{}", p.kind);
            let red = Rgb(0xD81E3A);
            assert_eq!(frame(Some(red)), crate::riders::rgb(red));
        }
        // Not the visor of the time-trial helmet, not a lamp's lens.
        let visor = surface("lens", "helmet_tt", model, &with(blue));
        assert_eq!(
            visor.key(false),
            surface("lens", "helmet_tt", model, &with(None)).key(false)
        );
        let lamp = surface("lens", "bike", model, &with(blue));
        assert_eq!(
            lamp.key(false),
            surface("lens", "bike", model, &with(None)).key(false)
        );
    }

    /// The self-tinting lens (4C): on every pair, old and new, whatever
    /// lens colour is chosen; clear to dark by its level, both at once in
    /// its picture; a level step has one material, the sky's share too.
    #[test]
    fn the_self_tinting_lens_goes_from_clear_to_dark_on_every_pair() {
        let mut c = colours(&RiderLook {
            character: ocw_core::Character {
                lens: Some(ocw_core::character::LENSES[5].1),
                ..Default::default()
            },
            ..Default::default()
        });
        let model = [0.006, 0.007, 0.009, 1.0];
        let nodes = ocw_core::glasses::PAIRS
            .iter()
            .map(|p| ("lens", p.node))
            .chain([("lens", "glasses_sport"), ("lens_clear", "glasses_round")]);
        for (slot, node) in nodes {
            let mut at = |t: LensTint| {
                c.self_tint = Some(t);
                surface(slot, node, model, &c)
            };
            let (clear, half, dark) = (
                at(LensTint::Level(0.0)),
                at(LensTint::Level(0.5)),
                at(LensTint::Level(1.0)),
            );
            assert!(
                clear.base.alpha() < 0.2 && dark.base.alpha() > 0.8,
                "{node}"
            );
            assert!((clear.base.alpha()..dark.base.alpha()).contains(&half.base.alpha()));
            assert!(half.base.luminance() < clear.base.luminance());
            assert!(dark.base.luminance() < half.base.luminance());
            assert_eq!(dark.look.first.w, LENS_REFLECTS, "no mirror");
            // Too small a change to see: the same material.
            assert_eq!(
                at(LensTint::Level(0.5)).key(false),
                at(LensTint::Level(0.505)).key(false)
            );
            assert_ne!(clear.key(false), dark.key(false));
            let both = at(LensTint::Halves);
            assert_eq!(both.base, dark.base);
            assert_eq!(both.look.second.y, 1.0);
            assert!((both.look.third.w - clear.base.alpha()).abs() < 1e-6);
        }
        c.self_tint = None;
        let out = surface("lens", "glasses_sport", model, &c);
        c.open_sky = 0.0;
        let tunnel = surface("lens", "glasses_sport", model, &c);
        assert_eq!((out.look.second.x, tunnel.look.second.x), (1.0, 0.0));
        assert_ne!(out.key(false), tunnel.key(false));
    }

    /// The surfaces carry the look: the jersey's pattern, colours and
    /// number, the shorts' colour with the pattern's side panels, the
    /// helmet's finish and (optionally) the pattern, the free kit colours;
    /// carbon and paint under a clear coat, metal anisotropic.
    #[test]
    fn surfaces_carry_the_design() {
        let look = RiderLook {
            jersey: Rgb(0x1E88E5),
            helmet: Rgb(0xF2F2EE),
            pattern: KitPattern::Chevrons,
            design: KitDesign {
                second: Some(Rgb(0xFDD835)),
                third: Some(Rgb(0x1E1E22)),
                number: 42,
                shorts: Some(Rgb(0x3949AB)),
                gloves: Some(Rgb(0xE53935)),
                helmet_finish: Finish::Matte,
                ..Default::default()
            },
            ..Default::default()
        };
        let c = colours(&look);
        let j = surface("jersey", "torso", [1.0; 4], &c);
        assert_eq!(j.look.mode.y, 1.0, "jersey");
        assert_eq!(j.look.mode.z, KitPattern::Chevrons.wire() as f32);
        assert_eq!(j.look.params.x, 42.0);
        assert_eq!(j.look.flags() & FLAG_THREE, FLAG_THREE);
        assert_eq!(j.look.flags() & FLAG_MESH_PANELS, FLAG_MESH_PANELS);
        assert_eq!(j.look.base, lin(Color::srgb_u8(0x1E, 0x88, 0xE5)));
        assert_eq!(j.look.second, lin(Color::srgb_u8(0xFD, 0xD8, 0x35)));
        let s = surface("shorts", "pelvis", [0.01, 0.01, 0.01, 1.0], &c);
        assert_eq!(s.look.base, lin(Color::srgb_u8(0x39, 0x49, 0xAB)));
        assert_eq!(s.look.params.x, 42.0, "the hip numbers");
        let h = surface("helmet", "helmet_road", [1.0; 4], &c);
        assert_eq!(h.clearcoat, 0.0, "matte");
        assert!(h.roughness > 0.6);
        assert_eq!(h.look.mode.z, 0.0, "the pattern stays off the helmet");
        let g = surface("glove", "glove_mitt_l", [0.01, 0.01, 0.01, 1.0], &c);
        assert_eq!(g.base, Color::srgb_u8(0xE5, 0x39, 0x35));
        // Gloss helmet with the pattern.
        let both = RiderLook {
            design: KitDesign {
                helmet_pattern: true,
                helmet_finish: Finish::Gloss,
                ..look.design
            },
            ..look
        };
        let h = surface("helmet", "helmet_road", [1.0; 4], &colours(&both));
        assert!(h.clearcoat > 0.5 && h.roughness < 0.4);
        assert_eq!(h.look.mode.z, KitPattern::Chevrons.wire() as f32);
        assert_eq!(h.look.first, j.look.base, "the shell in the jersey colour");
        // The face (4N *Faces*): hair and beards go through the shader
        // with the skin they thin into; the iris has the eye's colour; the
        // round glasses' lenses are see-through, everything else opaque.
        let beard = surface("facial_hair", "beard_full", [1.0; 4], &c);
        assert!(beard.needs_shader() && beard.kind == GearKind::Hair);
        assert_eq!(beard.look.first, lin(c.skin), "the skin under the hair");
        assert_eq!(beard.look.base, lin(c.facial_hair));
        let brows = surface("hair", "face_features", [1.0; 4], &c);
        assert_eq!(brows.look.first, lin(c.skin));
        let iris = surface("iris", "face_features", [1.0; 4], &c);
        assert_eq!(iris.base, c.eye);
        assert!(iris.needs_shader() && !iris.clear);
        assert_eq!(iris.material(false).base.alpha_mode, AlphaMode::Opaque);
        let lens = surface("lens_clear", "glasses_round", [0.8, 0.9, 0.95, 1.0], &c);
        assert!(lens.clear && lens.needs_shader());
        let m = lens.material(false).base;
        assert_eq!(m.alpha_mode, AlphaMode::Blend);
        assert_eq!(m.base_color.alpha(), CLEAR_LENS_COVER);
        assert_ne!(
            lens.key(false),
            surface("lens", "glasses_sport", [0.8, 0.9, 0.95, 1.0], &c).key(false)
        );
        // Bike parts.
        let carbon = surface("carbon", "bike", [0.0, 0.0, 0.0, 1.0], &c);
        assert_eq!(carbon.clearcoat, 1.0);
        let frame = surface("frame", "bike", [0.0, 0.0, 0.0, 1.0], &c);
        assert_eq!(frame.clearcoat, 1.0);
        assert_eq!(frame.kind, GearKind::Paint);
        // The paint mirrors the sky in its clear coat (15T, *Finishes*).
        assert!(frame.needs_shader() && frame.look.flags() & FLAG_BIKE != 0);
        assert!(frame.plain_material().clearcoat == 1.0);
        assert!(j.needs_shader() && carbon.needs_shader());
        // Painted "bare carbon": the weave.
        let bare = RiderLook {
            frame: ocw_core::bike::BARE_CARBON,
            ..look
        };
        let frame = surface("frame", "bike", [0.0, 0.0, 0.0, 1.0], &colours(&bare));
        assert_eq!(frame.kind, GearKind::Carbon);
        // Regression (spec §14 Phase 8 T6): near-black with a cool tint,
        // not grey-brown – the base darkened, little ambient light in the
        // shader (the same constant there), the clear coat and the weave
        // kept.
        let l = frame.base.to_linear();
        assert!(
            l.red.max(l.green).max(l.blue) <= CARBON_MAX_LINEAR + 1e-6,
            "{l:?}"
        );
        assert!(l.blue > l.red && l.blue > l.green, "cool, not brown: {l:?}");
        assert!(frame.clearcoat == 1.0 && frame.look.params.y > 0.0);
        assert!(frame.reflectance < 0.3 && frame.material(false).base.reflectance < 0.3);
        assert_eq!(
            surface("frame", "bike", [0.0, 0.0, 0.0, 1.0], &c).reflectance,
            0.5
        );
        assert!(
            include_str!("gear.wesl")
                .contains(&format!("const CARBON_AMBIENT: f32 = {CARBON_AMBIENT};"))
        );
        let grey = surface("carbon", "bike", [0.02, 0.018, 0.015, 1.0], &c)
            .base
            .to_linear();
        assert!(
            grey.blue > grey.red && grey.red <= CARBON_MAX_LINEAR,
            "{grey:?}"
        );
        // An alloy rim keeps its colour.
        let alloy = surface("rim", "wheel_front", [0.5, 0.5, 0.5, 1.0], &c)
            .base
            .to_linear();
        assert!(alloy.red > 0.4, "{alloy:?}");
        assert_eq!(
            surface("decal", "bike", [1.0; 4], &colours(&bare)).kind,
            GearKind::Paint
        );
        let metal = surface("metal", "crank", [0.6, 0.6, 0.6, 1.0], &c);
        assert!(metal.look.params.w > 0.0 && metal.material(false).base.anisotropy_strength > 0.0);
        // Equal surfaces share a material; another design does not.
        assert_eq!(
            j.key(false),
            surface("jersey", "torso", [1.0; 4], &c).key(false)
        );
        let renumbered = RiderLook {
            design: KitDesign {
                number: 43,
                ..look.design
            },
            ..look
        };
        assert_ne!(
            j.key(false),
            surface("jersey", "torso", [1.0; 4], &colours(&renumbered)).key(false)
        );
        // Parts without a garment are the same for every design (shared
        // materials: one draw batch for all riders).
        for (slot, node) in [
            ("metal", "crank"),
            ("tyre", "wheel_front"),
            ("skin", "head"),
        ] {
            assert_eq!(
                surface(slot, node, [0.5; 4], &c).key(false),
                surface(slot, node, [0.5; 4], &colours(&RiderLook::default())).key(false),
                "{slot}"
            );
        }
        // The helmet's design does not touch the jersey's material.
        assert_eq!(
            j.key(false),
            surface("jersey", "torso", [1.0; 4], &colours(&both)).key(false)
        );
    }

    /// The neck has the head's skin (bug 2026-11-28: a second shade at the
    /// throat): for every skin tone the neck's skin is the head's material,
    /// colour and kind.
    #[test]
    fn the_neck_has_the_heads_skin() {
        for skin in 0..ocw_core::character::SKIN_TONES.len() as u8 {
            let look = RiderLook {
                character: ocw_core::Character {
                    skin,
                    ..Default::default()
                },
                ..RiderLook::default()
            };
            let c = colours(&look);
            let head = surface("skin", ocw_assets::pose::nodes::HEAD, [1.0; 4], &c);
            let neck = surface("skin", ocw_assets::pose::nodes::NECK, [1.0; 4], &c);
            assert_eq!(head.key(false), neck.key(false), "skin {skin}");
            assert_eq!(head.kind, neck.kind, "skin {skin}");
            assert_eq!(head.base, neck.base, "skin {skin}");
        }
    }

    /// The default (and anonymous) look: plain kit, no number, model
    /// colours; the far jersey is the dominant colour of the pattern.
    /// Regression (spec §14 Phase 8 T6): spun rings were used on every
    /// metal part, fork stanchions included; now only round parts about an
    /// axle are spun, tubes are brushed along their length, flat faces
    /// plain (the shader's twin: the same rules and constant).
    #[test]
    fn metal_is_spun_about_axles_and_brushed_along_tubes() {
        use Brush::*;
        let steer = Vec3::new(0.0, -0.95, 0.31).normalize();
        // A fork stanchion: the normal across, the tube along the steerer.
        let n = steer.cross(Vec3::X).normalize();
        assert_eq!(brush(n, Some(steer), Vec3::new(0.06, 0.5, -0.3)), Linear);
        // A spoke: radial in the wheel's node.
        let radial = Vec3::new(0.0, 0.6, 0.8);
        assert_eq!(
            brush(Vec3::X.cross(radial), Some(radial), radial * 0.2),
            Linear
        );
        // The cassette's and the chainrings' faces, a brake rotor.
        assert_eq!(brush(Vec3::X, None, Vec3::new(0.04, 0.03, 0.0)), Spun);
        assert_eq!(brush(-Vec3::X, None, Vec3::new(-0.05, 0.0, 0.07)), Spun);
        // The hub barrel and the bottom-bracket axle: about the x axle.
        assert_eq!(
            brush(Vec3::Y, Some(Vec3::X), Vec3::new(0.02, 0.016, 0.0)),
            Spun
        );
        // A tube along x away from the axle (a pedal's body): brushed.
        assert_eq!(
            brush(Vec3::Y, Some(Vec3::X), Vec3::new(0.0, 0.15, 0.1)),
            Linear
        );
        // A flat side face: plain.
        assert_eq!(brush(Vec3::Z, None, Vec3::ZERO), Plain);
        let src = include_str!("gear.wesl");
        assert!(src.contains(&format!("const AXLE_R: f32 = {AXLE_R};")));
        assert!(src.contains("fn h_brushed(") && src.contains("mode == BRUSH_LINEAR"));
    }

    /// Bevy's anisotropic highlight times the light on the face
    /// (`pbr_lighting.wesl`: `D_GGX_anisotropic`, `V_GGX_anisotropic`,
    /// `specular_anisotropy`; without the Fresnel term) for the frame
    /// (`t`, `b`, `n`).
    fn highlight(t: Vec3, b: Vec3, n: Vec3, v: Vec3, l: Vec3, rough: f32, strength: f32) -> f32 {
        let h = (l + v).normalize();
        let n_l = n.dot(l).clamp(0.0, 1.0);
        let n_h = n.dot(h).clamp(0.0, 1.0);
        let n_v = n.dot(v).max(1e-4);
        let ab = rough * rough;
        let at = ab + (1.0 - ab) * strength * strength;
        let a2 = at * ab;
        let f = Vec3::new(ab * t.dot(h), at * b.dot(h), a2 * n_h);
        let w2 = a2 / f.dot(f);
        let d = a2 * w2 * w2 * std::f32::consts::FRAC_1_PI;
        let ggx_v = n_l * Vec3::new(at * t.dot(v), ab * b.dot(v), n_v).length();
        let ggx_l = n_v * Vec3::new(at * t.dot(l), ab * b.dot(l), n_l).length();
        // WGSL's saturate: min(max(x, 0), 1).
        let vis = (0.5 / (ggx_v + ggx_l)).clamp(0.0, 1.0);
        d * vis * n_l
    }

    /// Regression (black dots on pedals, brake blocks and mechs, 27 – 233
    /// pixels a picture; the look suite's HDR captures, 2026-12-22): the
    /// flat faces of the brushed metals were lit without a tangent frame.
    /// The highlight was then not a number wherever the half vector is
    /// behind the face, and hundreds of times too bright elsewhere. With
    /// the frame the shader gives them now it is finite for every light
    /// and eye, and exactly the plain (isotropic) highlight.
    #[test]
    fn flat_metal_is_lit_with_a_tangent_frame() {
        let dirs: Vec<Vec3> = (0..400)
            .map(|i| {
                // Evenly over the sphere (golden spiral).
                let y = 1.0 - (i as f32 + 0.5) / 200.0;
                let a = i as f32 * 2.399_963;
                let r = (1.0 - y * y).sqrt();
                Vec3::new(r * a.cos(), y, r * a.sin())
            })
            .collect();
        let normals = [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z]
            .into_iter()
            .chain(dirs.iter().step_by(40).copied());
        let rough = 0.35 * 0.35;
        let (mut nan, mut too_bright, mut lit) = (0, 0, 0);
        for n in normals {
            let t = any_tangent(n);
            let b = n.cross(t);
            assert!(t.is_normalized() && b.is_normalized(), "{n}");
            assert!(t.dot(n).abs() < 1e-5, "{n}");
            for &v in dirs.iter().filter(|v| v.dot(n) > 0.0) {
                for &l in &dirs {
                    let h = highlight(t, b, n, v, l, rough, 0.0);
                    assert!(h.is_finite() && h >= 0.0, "{n} {v} {l}: {h}");
                    // The isotropic distribution (`D_GGX`).
                    let n_h = n.dot((l + v).normalize()).clamp(0.0, 1.0);
                    let a = rough * rough;
                    let k = a / (1.0 - n_h * n_h + (n_h * a).powi(2));
                    let d = k * k * std::f32::consts::FRAC_1_PI;
                    assert!(h <= d * 1.02 + 1e-4, "{n} {v} {l}: {h}, plain {d}");
                    // As it was: no frame.
                    let was = highlight(Vec3::ZERO, Vec3::ZERO, n, v, l, rough, 0.0);
                    nan += usize::from(was.is_nan());
                    if n.dot(l) > 0.0 {
                        lit += 1;
                        too_bright += usize::from(was > 100.0 * h.max(1e-3));
                    }
                }
            }
        }
        assert!(nan > 1000, "the fault this test is about: {nan}");
        assert!(too_bright > lit / 2, "{too_bright} of {lit}");
        // The shader sets the frame before any material's branch, for every
        // pixel of the pipelines that use it, and the brushed branches
        // only turn it.
        let src = include_str!("gear.wesl");
        let frame = src
            .find(
                "@if(STANDARD_MATERIAL_ANISOTROPY) {\n    // Every pixel of a brushed metal's pipeline",
            )
            .expect("gear.wesl sets a frame");
        let set = src[frame..]
            .find("pbr_input.anisotropy_T = any_tangent(n);\n    pbr_input.anisotropy_B = cross(n, pbr_input.anisotropy_T);\n}")
            .expect("both vectors");
        let metal = src.find("kind == KIND_METAL {\n        // Spun").unwrap();
        assert!(frame + set < metal);
        assert!(src.contains(
            "let a = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.x) > 0.7);"
        ));
    }

    /// The same fault from the meshes: every vertex normal of the riders,
    /// their shoes, clothes, helmets and hair, of the bikes and their parts
    /// is a unit vector, and no triangle's three normals cancel out
    /// somewhere between its corners (a zero normal is not a number once
    /// the shader normalises it) – as shipped, for every figure, and with
    /// the faces' slider at both ends.
    #[test]
    fn no_mesh_of_rider_and_bike_has_a_zero_normal() {
        let mut bad = Vec::new();
        let mut seen = 0usize;
        let mut check = |what: String, p: &Primitive| {
            assert_eq!(p.normals.len(), p.positions.len(), "{what}");
            seen += 1;
            let n: Vec<Vec3> = p.normals.iter().map(|n| Vec3::from(*n)).collect();
            let zero = n.iter().filter(|n| !(n.length() > 0.9 && n.length() < 1.1));
            let zero = zero.count();
            let cancel = p
                .indices
                .chunks(3)
                .filter(|t| {
                    let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(p.positions[t[k] as usize]));
                    if (b - a).cross(c - a).length_squared() < 1e-18 {
                        return false; // draws nothing
                    }
                    let [a, b, c] = [0, 1, 2].map(|k| n[t[k] as usize]);
                    (0..=10).any(|i| {
                        (0..=10 - i).any(|j| {
                            let (u, v) = (i as f32 / 10.0, j as f32 / 10.0);
                            (a * (1.0 - u - v) + b * u + c * v).length() < 1e-3
                        })
                    })
                })
                .count();
            if zero + cancel > 0 {
                bad.push(format!("{what}: {zero} normals, {cancel} triangles"));
            }
        };
        for (file, bytes) in ocw_assets::shipped::files() {
            if !["riders/", "bikes/", "parts/", "wear/"]
                .iter()
                .any(|d| file.starts_with(d))
            {
                continue;
            }
            let m = ocw_assets::glb::read(bytes).unwrap_or_else(|e| panic!("{file}: {e}"));
            for node in &m.nodes {
                for p in &node.primitives {
                    check(format!("{file} {}", node.name), p);
                    if !p.targets.is_empty() {
                        check(format!("{file} {} morphed", node.name), &p.morphed(&[1.0]));
                    }
                }
            }
        }
        for f in ocw_assets::figure::Figure::all() {
            for (i, prims) in ocw_assets::shipped::figure_nodes(f) {
                for p in prims {
                    check(format!("{f:?} node {i}"), p);
                }
            }
        }
        assert!(seen > 200, "{seen}");
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// The newk.it kit (spec 14 Phase 8, 8E): the jersey and the shorts
    /// carry the rider's name (riders in it get their own materials, all
    /// other parts stay shared), no texture of its own (the procedural
    /// pattern: nothing for the phone's texture budget, 16 bytes per
    /// material), and the shader has the Rust twin's layout and font.
    #[test]
    fn the_newkit_kit_prints_each_riders_name() {
        use ocw_core::kit::newkit::{self, NAME_GLYPHS, layout as nl};
        let look = newkit::dress(RiderLook::default());
        let named = |n: &str| {
            let mut c = colours(&look);
            c.kit.name = crate::riders::kit_name(Some(&look), n);
            c
        };
        let (ada, bea) = (named("Ada Rider"), named("Bea Climber"));
        let j = |c: &AvatarColours| surface("jersey", "torso", [1.0; 4], c);
        assert_eq!(
            j(&ada).look.name,
            UVec4::from_array(newkit::pack_name("Ada Rider"))
        );
        assert_eq!(j(&ada).look.mode.z, KitPattern::Newkit.wire() as f32);
        // No mesh side panels under the lettering (no seam cuts it).
        assert_eq!(j(&ada).look.flags() & FLAG_MESH_PANELS, 0);
        assert_ne!(j(&ada).key(false), j(&bea).key(false));
        let s = surface("shorts", "pelvis", [0.01, 0.01, 0.01, 1.0], &bea);
        assert_eq!(s.look.name.w, 11);
        assert_eq!(s.look.third, lin(Color::srgb_u8(0xCE, 0x0F, 0x69)), "pink");
        // The socks: the pink band, no name.
        let sock = surface("sock", "shin_l", [1.0; 4], &ada);
        assert_eq!(sock.garment, Some(Garment::Socks));
        assert_eq!(sock.look.mode.y, 4.0);
        assert_eq!(sock.look.name, UVec4::ZERO);
        assert_eq!(
            surface("sock", "shin_l", [1.0; 4], &colours(&RiderLook::default())).garment,
            None,
            "plain socks in other kits"
        );
        for (slot, node) in [
            ("sock", "shin_l"),
            ("helmet", "helmet_road"),
            ("skin", "head"),
        ] {
            let a = surface(slot, node, [1.0; 4], &ada);
            assert_eq!(a.look.name, UVec4::ZERO, "{slot}");
            assert_eq!(a.key(false), surface(slot, node, [1.0; 4], &bea).key(false));
        }
        assert_eq!(
            crate::riders::kit_name(Some(&RiderLook::default()), "Ada"),
            [0; 4]
        );
        // No texture of its own.
        let m = j(&ada).material(false);
        assert!(m.extension.albedo.is_none() && m.extension.normal.is_none());
        assert_eq!(std::mem::size_of::<UVec4>(), 16);
        // The shader's twin: the font, the layout.
        let src = include_str!("gear.wesl");
        let table = NAME_GLYPHS
            .iter()
            .map(|g| format!("{g}u"))
            .collect::<Vec<_>>()
            .join(", ");
        assert!(src.contains(&table), "the name font");
        for (name, v) in [
            ("NK_END", nl::END),
            ("NK_DOT_CENTRE", nl::DOT_CENTRE),
            ("NK_AXIS_Z", nl::AXIS_Z),
            ("NK_ROUND", nl::ROUND),
            ("NK_CELL_GAP", nl::CELL_GAP),
            ("NK_CELL_STROKE", nl::CELL_STROKE),
            ("NK_CELL_RADIUS", nl::CELL_RADIUS),
            ("NK_COLLAR", nl::COLLAR),
            ("NK_COLLAR_X", nl::COLLAR_X),
            ("NK_CHEST_XH", nl::CHEST_XH),
            ("NK_CHEST_BASE", nl::CHEST_BASE),
            ("NK_OUTLINE", nl::OUTLINE),
            ("NK_BACK_XH", nl::BACK_XH),
            ("NK_BACK_TOP", nl::BACK_TOP),
            ("NK_BACK_BASE", nl::BACK_BASE),
            ("NK_BACK_IT_XH", nl::BACK_IT_XH),
            ("NK_BACK_IT_TOP", nl::BACK_IT_TOP),
            ("NK_BACK_IT_BASE", nl::BACK_IT_BASE),
            ("NK_SLEEVE_LINE", nl::SLEEVE_LINE),
            ("NK_SLEEVE_LINE_HALF", nl::SLEEVE_LINE_HALF),
            ("NK_CUFF", nl::CUFF),
            ("NK_SLEEVE_R", nl::SLEEVE_R),
            ("NK_THIGH_R", nl::THIGH_R),
            ("NK_LEG_XH", nl::LEG_XH),
            ("NK_LEG_BOTTOM", nl::LEG_BOTTOM),
            ("NK_LEG_BASE", nl::LEG_BASE),
            ("NK_SQUARE_HALF", nl::SQUARE_HALF),
            ("NK_SQUARE_RADIUS", nl::SQUARE_RADIUS),
            ("NK_SQUARE_STROKE", nl::SQUARE_STROKE),
            ("NK_SHORTS_BACK_Z", nl::SHORTS_BACK_Z),
            ("NK_CHEST_SQUEEZE", nl::CHEST_SQUEEZE),
            ("NK_SOCK_BAND", nl::SOCK_BAND),
            ("NK_SOCK_BAND_HALF", nl::SOCK_BAND_HALF),
        ] {
            assert!(
                src.contains(&format!("const {name}: f32 = {v};")),
                "{name} {v}"
            );
        }
        let starts = nl::STARTS.map(|v| format!("{v:.2}")).join(", ");
        assert!(
            src.contains(&format!("array<f32, 7>({starts})")),
            "{starts}"
        );
        for (name, v) in [
            ("NK_SEMI", nl::SEMI),
            ("NK_COLS", nl::COLS),
            ("NK_SLEEVE_AXIS", nl::SLEEVE_AXIS),
            ("NK_THIGH_AXIS", nl::THIGH_AXIS),
        ] {
            let a = |x: f32| {
                if x.fract() == 0.0 {
                    format!("{x:.1}")
                } else {
                    format!("{x}")
                }
            };
            let want = format!(
                "const {name}: vec2<f32> = vec2<f32>({}, {});",
                a(v[0]),
                a(v[1])
            );
            assert!(src.contains(&want), "{want}");
        }
    }

    /// Start number 13 is worn upside down: the shader turns each paper's
    /// digits like the Rust twin (`ocw_core::kit::number_ink`).
    #[test]
    fn the_shader_mounts_number_13_upside_down() {
        let src = include_str!("gear.wesl");
        let n = ocw_core::kit::layout::UPSIDE_DOWN_NUMBER;
        for code in [
            format!("const UPSIDE_DOWN_NUMBER: u32 = {n}u;"),
            "let turn = select(1.0, -1.0, number == UPSIDE_DOWN_NUMBER);".into(),
            "digits_cover(number, turn * uv.x, turn * uv.y, BIB_DIGIT, aa)".into(),
            "let v = turn * (p.y - HIP_CENTRE.y);".into(),
            "digits_cover(number, turn * u, v, HIP_DIGIT, aa)".into(),
        ] {
            assert!(src.contains(&code), "{code}");
        }
    }

    #[test]
    fn plain_looks_stay_plain() {
        for look in [RiderLook::default(), RiderLook::anonymous()] {
            let c = colours(&look);
            let j = surface("jersey", "torso", [1.0; 4], &c);
            assert_eq!(j.look.mode.z, 0.0);
            assert_eq!(j.look.params.x, 0.0);
            let s = surface("shorts", "pelvis", ocw_assets::model::srgb(0x141416), &c);
            assert_eq!(s.base.to_srgba().to_u8_array()[..3], [0x14, 0x14, 0x16]);
            assert_eq!(c.far_jersey, c.jersey);
        }
    }

    #[test]
    fn meshes_carry_their_rest_coordinates_and_region() {
        let rider = ocw_assets::shipped::rider_model();
        let i = rider.node(ocw_assets::pose::nodes::TORSO).unwrap();
        let (rest, region) = rest_frame(rider, i, true);
        assert_eq!(region, ocw_core::kit::BodyRegion::Torso.code());
        let p = &rider.nodes[i].primitives[0];
        let m = gear_mesh(p, rest, region);
        let Some(bevy::mesh::VertexAttributeValues::Float32x2(uv)) =
            m.attribute(Mesh::ATTRIBUTE_UV_0)
        else {
            panic!("uv");
        };
        let w = rest.transform_point3(Vec3::from(p.positions[0]));
        assert_eq!(uv[0], [w.x, w.y]);
        // The torso's points are in the rider's rest pose: above the hips.
        assert!(uv.iter().all(|v| v[1] > -0.1 && v[1] < 0.7));
        let Some(bevy::mesh::VertexAttributeValues::Float32x2(uvb)) =
            m.attribute(Mesh::ATTRIBUTE_UV_1)
        else {
            panic!("uv_b");
        };
        assert!(uvb.iter().all(|v| v[1] == region as f32));
        let bike = ocw_assets::shipped::bike_model(ocw_core::ProfileId::Road);
        let w = bike
            .node(ocw_assets::pose::bike_nodes::WHEEL_FRONT)
            .unwrap();
        assert_eq!(rest_frame(bike, w, false), (Affine3A::IDENTITY, BIKE_PART));
    }

    /// The finishes (15T): the shader has the generator's codes and
    /// measures, every bike's mesh carries what its file says, and no part
    /// of a rider is taken for a bike's (its regions are not finishes).
    #[test]
    fn bikes_carry_their_finishes_and_riders_none() {
        use ocw_assets::finish::{self, Finish};
        let src = include_str!("gear.wesl");
        for f in Finish::ALL.into_iter().skip(1) {
            let line = format!("const {}: u32 = {}u;", f.shader_name(), f.code());
            assert!(src.contains(&line), "{line}");
        }
        assert!(src.contains(&format!("const FINISH_PACK: f32 = {:.1};", finish::PACK)));
        for (name, value) in [
            ("COG_STEP", finish::COG_STEP),
            ("CHAIN_PITCH", finish::CHAIN_PITCH),
            ("ROTOR_BAND", finish::ROTOR_BAND),
            ("TAPE_WINDING", finish::TAPE_WINDING),
        ] {
            assert!(
                src.contains(&format!("const {name}: f32 = {value};")),
                "{name}"
            );
        }
        for (name, value) in [
            ("TRAIL_BLOCKS", finish::TRAIL_BLOCKS),
            ("GRAVEL_BLOCKS", finish::GRAVEL_BLOCKS),
        ] {
            assert!(
                src.contains(&format!("const {name}: f32 = {value}.0;")),
                "{name}"
            );
        }
        let c = colours(&RiderLook::default());
        for id in ocw_core::ProfileId::ALL {
            let mut seen = std::collections::BTreeSet::new();
            let levels = [
                Some(ocw_assets::shipped::bike_model(id)),
                ocw_assets::shipped::bike_close(id),
            ];
            let nodes = levels
                .into_iter()
                .flatten()
                .flat_map(|m| m.nodes.iter().enumerate().map(move |n| (m, n)));
            for (bike, (i, node)) in nodes {
                let (rest, region) = rest_frame(bike, i, false);
                for p in &node.primitives {
                    let slot = bike.materials[p.material].name.as_str();
                    let flags = surface(slot, &node.name, [1.0; 4], &c).look.flags();
                    let m = gear_mesh(p, rest, region);
                    let Some(bevy::mesh::VertexAttributeValues::Float32x2(uvb)) =
                        m.attribute(Mesh::ATTRIBUTE_UV_1)
                    else {
                        panic!("uv_b");
                    };
                    for (k, uv) in uvb.iter().enumerate() {
                        let [code, _] = finish::unpack(uv[1]);
                        let f = Finish::from_code(code).expect("a finish");
                        assert_eq!(code, p.uvs.get(k).map_or(0.0, |u| u[0]));
                        seen.insert(format!("{f:?}"));
                        // Coloured parts keep their colours.
                        if flags & FLAG_OWN_TONES != 0 {
                            assert!(flags & FLAG_BIKE != 0);
                        }
                    }
                    // (The far level is drawn with plain materials.)
                    let far = bike.node(ocw_assets::pose::bike_nodes::LOD1) == Some(i);
                    if !far && !slot.starts_with("light_") && !matches!(slot, "lens" | "paint_red")
                    {
                        assert!(flags & FLAG_BIKE != 0, "{slot} mirrors nothing");
                    }
                }
            }
            for f in ["Chain", "Tyre", "Cover", "Bolt"] {
                assert!(seen.contains(f), "{id:?}: no {f}: {seen:?}");
            }
            // (Not every bike has hoods.)
            if id == ocw_core::ProfileId::Road {
                assert!(seen.contains("Rubber"), "{id:?}: {seen:?}");
            }
        }
        let rider = ocw_assets::shipped::rider_model();
        for node in &rider.nodes {
            for p in &node.primitives {
                let slot = rider.materials[p.material].name.as_str();
                let flags = surface(slot, &node.name, [1.0; 4], &c).look.flags();
                assert_eq!(flags & FLAG_BIKE, 0, "{slot} on {}", node.name);
            }
        }
        // The "newk it" colours stay what they are.
        for slot in [
            "anodised_green",
            "spoke_black",
            "livery_light",
            "bar_tape_pink",
        ] {
            let flags = surface(slot, "wheel_front", [1.0; 4], &c).look.flags();
            assert_eq!(flags & (FLAG_BIKE | FLAG_OWN_TONES), FLAG_BIKE, "{slot}");
        }
    }

    /// The hairline with age (4N Q36 (c)): a hair piece's mesh carries
    /// its thinning rank in `uv_b.y` (from the file's `TEXCOORD_0`, both
    /// patterns present), the hair pieces' material says how far the
    /// look's hairline thins it – the age's proposal or the one picked –
    /// and the brows and beards never thin.
    #[test]
    fn the_hair_thins_by_its_rank_and_the_looks_hairline() {
        use ocw_core::character::{Age, Hairline};
        let src = include_str!("gear.wesl");
        assert!(src.contains(&format!("const HAIR_RANK_BASE: f32 = {HAIR_RANK_BASE:.1};")));
        let rider = ocw_assets::shipped::rider_model();
        let i = rider.node(ocw_assets::rider::opt::HAIR_CAP).unwrap();
        let (rest, region) = rest_frame(rider, i, true);
        assert_eq!(region, ocw_core::kit::BodyRegion::Head.code());
        let p = &rider.nodes[i].primitives[0];
        assert_eq!(p.uvs.len(), p.positions.len(), "the file carries the rank");
        let m = gear_mesh(p, rest, region);
        let Some(bevy::mesh::VertexAttributeValues::Float32x2(uvb)) =
            m.attribute(Mesh::ATTRIBUTE_UV_1)
        else {
            panic!("uv_b");
        };
        let ranks: Vec<f32> = uvb.iter().map(|v| v[1] - HAIR_RANK_BASE).collect();
        assert!(ranks.iter().all(|r| (-1.0..=1.0).contains(r)));
        assert!(ranks.iter().any(|r| *r < -0.5) && ranks.iter().any(|r| *r > 0.5));
        let at = |age: Age, hairline: Option<Hairline>| {
            colours(&RiderLook {
                character: ocw_core::Character {
                    age,
                    hairline,
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        let thin = |c: &AvatarColours, slot: &str, node: &str| {
            let s = surface(slot, node, [1.0; 4], c);
            (s.look.second.x, s.look.second.y)
        };
        let young = at(Age::Thirties, None);
        let old = at(Age::Seventies, None);
        assert_eq!(thin(&young, "hair", "hair_cap"), (0.0, 0.0));
        assert_eq!(thin(&old, "hair", "hair_cap"), (1.0, 1.0), "body A at 70+");
        let picked = at(Age::Seventies, Some(Hairline::ThinningCrown));
        assert_eq!(thin(&picked, "hair", "hair_long"), (0.0, 1.0));
        assert_eq!(thin(&old, "hair", "face_features"), (0.0, 0.0), "brows");
        assert_eq!(thin(&old, "facial_hair", "beard_full"), (0.0, 0.0));
        assert_ne!(
            surface("hair", "hair_cap", [1.0; 4], &young).key(false),
            surface("hair", "hair_cap", [1.0; 4], &old).key(false)
        );
        // A part without the rank keeps its region.
        let torso = rider.node(ocw_assets::pose::nodes::TORSO).unwrap();
        let (rest, region) = rest_frame(rider, torso, true);
        let m = gear_mesh(&rider.nodes[torso].primitives[0], rest, region);
        let Some(bevy::mesh::VertexAttributeValues::Float32x2(uvb)) =
            m.attribute(Mesh::ATTRIBUTE_UV_1)
        else {
            panic!("uv_b");
        };
        assert!(uvb.iter().all(|v| v[1] == region as f32));
    }
}
