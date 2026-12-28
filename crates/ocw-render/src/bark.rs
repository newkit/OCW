//! Bark on trunks and branches (spec 4.6.1 *Bark*, realism plan TX4a): the
//! material library's bark pictures ([`BARK_IDS`]) wrapped round the wood of
//! the near and the close plant models.
//!
//! **Where a vertex lies on the bark** is one number in the otherwise unused
//! `TEXCOORD_0.y` ([`encode`]): which picture, how far round the trunk and
//! how far along it, both counted in pictures. 0 (every number below
//! [`LAYER_STEP`]) is *no picture*: small plants, bare twigs and the far
//! models' trunks are drawn as they were, and no vertex got bigger. The
//! layers after the barks are the crowns' ([`crate::crowns`]).
//!
//! **Scale.** Round the wood a picture has to fit a whole number of times,
//! else its two edges meet in a line; that number is chosen for the wood's
//! girth 2 m up ([`repeats`]), at most 1.4 times off the picture's real size
//! there. A trunk gets thinner, so the picture gets narrower with it, and as
//! much lower ([`Piece::pictures`]): its plates are bigger on the thick foot
//! and smaller towards the crown, as on a real tree. (A trunk's rings are
//! metres apart, a basic model has only two: between them the height is an
//! even one, up to a half off the width; a close trunk's spreading foot gets
//! rings between.) A whole
//! picture round a branch would be far too fine: thinner wood takes the part
//! of the picture its girth has in reality, at the real size, and the line
//! lies on its underside. So a level limb shows the bark of its trunk.
//!
//! **Colour.** The picture is divided by its own mean and multiplied by the
//! trunk's colour of today (`bark_colour`): it brings the detail, never the
//! colour, and beyond [`FADE_M`] the plain colour is all there is.
//!
//! **Variety.** Every tree starts its picture at another place round the
//! trunk and at another height ([`Wrap::of`]); a birch starts at its foot,
//! which the shader darkens ([`FOOT_LAYER`]).
//!
//! The browser draws the wood plain ([`BARK`]): its texture set has no bark
//! yet, and the ring's extra vertex would cost for nothing.

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready};
use ocw_assets::materials::{BARK_IDS, CROWN_IDS};
use ocw_assets::model::Primitive;
use ocw_world::flora::Species;

use crate::crowns::CrownSwitch;
use crate::flora::PlantAt;
use crate::material_stream::MaterialStream;
use crate::materials::MaterialLibrary;
use crate::package::MeshArrays;
use crate::see_through::SeeThroughMaterial;

/// Whether this build's wood carries bark.
pub const BARK: bool = !cfg!(target_arch = "wasm32");

/// [`encode`]: the along steps, the around steps and the layer, from the
/// lowest digits up. All of it is a whole number below 2²⁴, which a 32-bit
/// float holds exactly.
pub const ALONG_STEPS: f32 = 1024.0;
pub const LAYER_STEP: f32 = 1024.0 * 1024.0;
/// A picture's part each step is.
pub const AROUND_PER_PICTURE: f32 = 128.0;
pub const ALONG_PER_PICTURE: f32 = 24.0;
/// The most pictures round a trunk.
pub const MAX_REPEATS: f32 = 6.0;
/// Wood with less girth than this share of a picture takes a part of one.
pub const WHOLE_FROM: f32 = 0.75;
/// The girth that counts is this far along the wood (m), or at its middle.
pub const GIRTH_AT_M: f32 = 2.0;
/// However thin the wood gets, a picture is not drawn lower than this share
/// of its size (it would shimmer).
pub const LEAST_SIZE: f32 = 0.7;

/// The bark pictures fade to the plain colour between these distances (m).
/// Before the near models go ([`crate::vegetation::NEAR_FADE_M`]), and
/// where a picture's details are smaller than a pixel.
pub const FADE_M: [f32; 2] = [50.0, 110.0];
/// How much of the pictures' relief is drawn.
pub const NORMAL_STRENGTH: f32 = 0.9;

/// The real width of a picture (m), in [`BARK_IDS`] order: the meshes are
/// made without the library, so it is known here (a test compares it with
/// the library's list).
pub const SIZES_M: [f32; BARK_IDS.len()] = [1.2, 1.4, 2.0, 1.4, 1.2, 1.1, 2.0, 1.2, 1.3];

/// The birch (index in [`BARK_IDS`]): dark and rough at the foot, which no
/// repeating picture can show. Its trunks start their picture at the ground,
/// every other piece of birch wood at least two pictures up.
pub const FOOT_LAYER: usize = 4;

/// The bark of a species (index in [`BARK_IDS`]), as `assets/plants.toml`
/// names them, the others by the look of their bark; `None`: no wood to see.
pub fn layer_of(sp: Species) -> Option<usize> {
    use Species::*;
    Some(match sp {
        NorwaySpruce | SilverFir | DouglasFir => 0,
        // Smooth bark.
        Beech | SycamoreMaple | FruitTree | SubtropicalFruit | Laurel | Eucalyptus => 1,
        ScotsPine => 2,
        // Ridged bark.
        Oak | Ash | Alder | Willow | Lime | Chestnut | FayaHeath | Unknown => 3,
        Birch => 4,
        Larch => 5,
        CanaryPine => 6,
        DatePalm => 7,
        // Rings of leaf scars.
        SlenderPalm | DragonTree => 8,
        MountainPine | GreenAlder | Broom | Tabaiba | Cardon | PricklyPear | Agave | Banana => {
            return None;
        }
    })
}

/// A vertex's place on the bark `layer`: `around` and `along` in pictures.
pub fn encode(layer: usize, around: f32, along: f32) -> f32 {
    let q = |v: f32, per: f32| (v * per).round().clamp(0.0, ALONG_STEPS - 1.0);
    (layer + 1) as f32 * LAYER_STEP
        + q(around, AROUND_PER_PICTURE) * ALONG_STEPS
        + q(along, ALONG_PER_PICTURE)
}

/// What a vertex carries: the layer, around and along (`bark.wesl`'s
/// `decode`); `None`: no bark.
pub fn decode(code: f32) -> Option<(usize, f32, f32)> {
    let layer = (code / LAYER_STEP).floor();
    if layer < 1.0 {
        return None;
    }
    let rest = code - layer * LAYER_STEP;
    let around = (rest / ALONG_STEPS).floor();
    let along = rest - around * ALONG_STEPS;
    Some((
        layer as usize - 1,
        around / AROUND_PER_PICTURE,
        along / ALONG_PER_PICTURE,
    ))
}

/// How many pictures of `size_m` go round wood of the radius `r_m`: a whole
/// number, or its girth's part of one picture.
pub fn repeats(r_m: f32, size_m: f32) -> f32 {
    let k = std::f32::consts::TAU * r_m / size_m;
    if k < WHOLE_FROM {
        k
    } else {
        // (The number that leaves the picture nearest its size, as a ratio.)
        let n = k.floor().max(1.0);
        let up = k > (n * (n + 1.0)).sqrt();
        (n + f32::from(u8::from(up))).min(MAX_REPEATS)
    }
}

/// How a plant's bark is laid on its wood.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wrap {
    layer: usize,
    size_m: f32,
    /// The plant's own start round and along the wood (0 – 1 pictures).
    start: Vec2,
}

fn fract_hash(x: f32) -> f32 {
    let v = (x * 12.9898 + 4.137).sin() * 43_758.547;
    v - v.floor()
}

impl Wrap {
    /// Of a plant of `sp` at `at`; `None`: plain (no bark, or not in this
    /// build). The same for its basic and its close model.
    pub fn of(sp: Species, at: &PlantAt) -> Option<Self> {
        if BARK { Self::laid(sp, at) } else { None }
    }

    fn laid(sp: Species, at: &PlantAt) -> Option<Self> {
        let layer = layer_of(sp)?;
        Some(Self {
            layer,
            size_m: SIZES_M[layer],
            start: Vec2::new(
                fract_hash(at.turn + 3.0 * at.pick),
                fract_hash(at.hue + 5.0 * at.shade + 7.0 * at.pick),
            ),
        })
    }

    /// For one piece of wood: `radius_m` its radius where it counts
    /// ([`GIRTH_AT_M`]), `length_m` how long it is (another start for each),
    /// `stands` whether it is a trunk on the ground.
    pub fn piece(&self, radius_m: f32, length_m: f32, stands: bool) -> Piece {
        let own = fract_hash(length_m);
        let start = |v: f32| (v + own).fract();
        let around = repeats(radius_m, self.size_m);
        let up = match (self.layer == FOOT_LAYER, stands) {
            (true, true) => 0.0,
            (true, false) => 2.0 + start(self.start.y),
            _ => start(self.start.y),
        };
        Piece {
            layer: self.layer,
            around,
            least_m: self.size_m * LEAST_SIZE,
            start: Vec2::new(start(self.start.x), up),
        }
    }
}

/// One piece of wood with its bark.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    layer: usize,
    /// Pictures round it.
    around: f32,
    /// The lowest a picture gets (m).
    least_m: f32,
    start: Vec2,
}

impl Piece {
    /// The pictures along `len_m` of the wood between the radii `ra` and
    /// `rb`: each as high as it is wide there.
    pub fn pictures(&self, ra: f32, rb: f32, len_m: f32) -> f32 {
        let (ra, rb) = (ra.max(1e-3), rb.max(1e-3));
        // (The mean of 1 / radius over an even taper.)
        let r = if (ra / rb - 1.0).abs() < 0.01 {
            ra
        } else {
            (ra - rb) / (ra / rb).ln()
        };
        let wide = std::f32::consts::TAU * r / self.around.max(1e-3);
        len_m / wide.max(self.least_m)
    }

    /// The code of a vertex at the share `turn` (0 – 1) round the wood and
    /// `along` pictures along it.
    pub fn code(&self, turn: f32, along: f32) -> f32 {
        encode(
            self.layer,
            self.start.x + turn * self.around,
            self.start.y + along,
        )
    }
}

/// The radius that counts of wood with the radii `ra` … `rb` over `len` m.
pub fn girth_radius(ra: f32, rb: f32, len: f32) -> f32 {
    let t = (GIRTH_AT_M / len.max(1e-3)).min(0.5);
    ra + (rb - ra) * t
}

/// The vertex of a ring its bark starts at: the lowest side, where the line
/// of a part of a picture is least seen. `heights`: the normals' y.
pub fn seam(heights: impl Iterator<Item = f32>) -> usize {
    heights
        .enumerate()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0, |(j, _)| j)
}

/// A tube of a close model's wood: `rings` rings of `sides` vertices each,
/// from vertex `first` on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WoodTube {
    pub first: usize,
    pub sides: usize,
    pub rings: usize,
}

/// The tubes a close model's wood is made of (`tools/plantgen`'s
/// `woodMesh`: ring after ring, two triangles a side); `None` for any other
/// mesh, which is then drawn plain.
pub fn wood_tubes(p: &Primitive) -> Option<Vec<WoodTube>> {
    let mut out = Vec::new();
    let (mut at, mut first) = (0, 0);
    while at < p.indices.len() {
        // The first triangle: a vertex, the next one round, the one above.
        let t = p.indices.get(at..at + 3)?;
        let sides = (t[2] as usize).checked_sub(t[0] as usize)?;
        if t[0] as usize != first || sides < 3 {
            return None;
        }
        let row = |k: usize| {
            (0..sides).flat_map(move |j| {
                let (a, b) = (first + k * sides + j, first + k * sides + (j + 1) % sides);
                [a, b, a + sides, b, b + sides, a + sides]
            })
        };
        let mut rings = 1;
        while p
            .indices
            .get(at..at + 6 * sides)
            .is_some_and(|is| is.iter().map(|i| *i as usize).eq(row(rings - 1)))
        {
            rings += 1;
            at += 6 * sides;
        }
        if rings < 2 {
            return None;
        }
        out.push(WoodTube {
            first,
            sides,
            rings,
        });
        first += sides * rings;
    }
    (first == p.positions.len() && p.normals.len() == first && !out.is_empty()).then_some(out)
}

/// A close trunk's foot spreads up to this height (m).
const FLARE_M: f32 = 4.0;

/// In how many steps the wood between the radii `ra` and `rb` is drawn on a
/// foot: a side is two triangles, the lower with its picture as wide as the
/// lower ring, the other as the upper one, so the rings may not differ much.
fn foot_rings(ra: f32, rb: f32) -> usize {
    let ratio = (ra / rb.max(1e-3)).max(rb / ra.max(1e-3));
    ((ratio.ln() / 1.2f32.ln()).ceil() as usize).clamp(1, 5)
}

/// Draws the wood `p` of a close model with its bark into `m`: every ring
/// with its first vertex again at its end, so no picture runs backwards
/// over the last side. `place` gives a vertex of `p` (position, normal,
/// height above the foot, colour), `scale` is the plant's.
pub fn draw_wood(
    m: &mut MeshArrays,
    p: &Primitive,
    tubes: &[WoodTube],
    wrap: &Wrap,
    scale: f32,
    place: impl Fn(usize) -> (Vec3, Vec3, f32, [f32; 4]),
) {
    for t in tubes {
        // Each ring's middle and radius, and how far along it is.
        let mut along = Vec::with_capacity(t.rings);
        let mut radii = Vec::with_capacity(t.rings);
        let (mut len, mut last) = (0.0, None);
        for k in 0..t.rings {
            let v = &p.positions[t.first + k * t.sides..][..t.sides];
            let n = t.sides as f32;
            let c = v.iter().map(|q| Vec3::from(*q)).sum::<Vec3>() / n;
            let r = v.iter().map(|q| Vec3::from(*q).distance(c)).sum::<f32>() / n;
            len += last.map_or(0.0, |l: Vec3| l.distance(c)) * scale;
            last = Some(c);
            along.push(len);
            radii.push(r * scale);
        }
        let want = GIRTH_AT_M.min(len / 2.0);
        let k = along.iter().position(|a| *a >= want).unwrap_or(0).max(1);
        let s = (want - along[k - 1]) / (along[k] - along[k - 1]).max(1e-6);
        let radius = radii[k - 1] + (radii[k] - radii[k - 1]) * s;
        let low = |q: &[f32; 3]| q[1] < 0.05;
        let stands = p.positions[t.first..][..t.sides].iter().any(low);
        let piece = wrap.piece(radius, len, stands);
        let mid = t.first + (t.rings / 2) * t.sides;
        // The rings drawn: those of the file, and on a trunk's spreading foot
        // some between them (on the same flat sides).
        let mut rings = Vec::with_capacity(t.rings + 4);
        for k in 0..t.rings - 1 {
            let n = if stands && along[k] < FLARE_M {
                foot_rings(radii[k], radii[k + 1])
            } else {
                1
            };
            rings.extend((0..n).map(|i| (k, i as f32 / n as f32)));
        }
        rings.push((t.rings - 2, 1.0));
        let at = |v: &[f32], (k, f): (usize, f32)| v[k] + (v[k + 1] - v[k]) * f;
        // The pictures up to each.
        let mut up = vec![0.0; rings.len()];
        for i in 1..rings.len() {
            let (a, b) = (rings[i - 1], rings[i]);
            let len = at(&along, b) - at(&along, a);
            up[i] = up[i - 1] + piece.pictures(at(&radii, a), at(&radii, b), len);
        }
        let start = seam((0..t.sides).map(|j| p.normals[mid + j][1]));
        let b = m.positions.len() as u32;
        for ((k, f), up) in rings.iter().zip(&up) {
            for j in 0..=t.sides {
                let v = t.first + k * t.sides + (start + j) % t.sides;
                let (mut pos, mut normal, mut height, mut colour) = place(v);
                if *f > 0.0 {
                    let (p1, n1, h1, c1) = place(v + t.sides);
                    pos = pos.lerp(p1, *f);
                    normal = normal.lerp(n1, *f).normalize_or(normal);
                    height += (h1 - height) * f;
                    colour = std::array::from_fn(|i| colour[i] + (c1[i] - colour[i]) * f);
                }
                m.positions.push(pos.to_array());
                m.normals.push(normal.to_array());
                m.uvs
                    .push([height, piece.code(j as f32 / t.sides as f32, *up)]);
                m.colors.push(colour);
            }
        }
        let n = t.sides as u32 + 1;
        for k in 0..rings.len() as u32 - 1 {
            for j in 0..t.sides as u32 {
                let a = b + k * n + j;
                m.indices.extend([a, a + 1, a + n, a + 1, a + 1 + n, a + n]);
            }
        }
    }
}

/// `plants.bark`: whether the bark pictures are drawn (`None`: as the
/// quality level has it).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BarkSwitch(pub Option<bool>);

/// The bark in the tree material's uniform (`see_through.wesl`): x drawn (1)
/// or not, y / z where it fades out (m), w the relief; then per layer its
/// picture's mean colour and, in w, its place in the texture array + 1
/// (0: no picture, the wood stays plain). After the barks the crowns'
/// patterns ([`crate::crowns::put`]).
pub type BarkLook = [Vec4; 16];

/// The bark pictures as texture arrays: those of [`BARK_IDS`] the library
/// has, in that order, and after them the crowns' patterns, which have no
/// normals of their own.
#[derive(Clone)]
pub struct BarkLayers {
    pub albedo: Handle<Image>,
    pub normal: Option<Handle<Image>>,
    /// Mean albedo of each picture (linear RGB); `None`: not in the library.
    pub means: [Option<[f32; 3]>; BARK_IDS.len()],
    /// Which patterns of [`CROWN_IDS`] there are.
    pub crowns: [bool; CROWN_IDS.len()],
}

/// Which pictures are wanted: the barks, the crowns' patterns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Wanted {
    bark: bool,
    crowns: bool,
}

/// The bark pictures (25 MB of the card's memory) and the crowns' patterns
/// (4 MB) of the library. They are read only where they are drawn: on Low
/// and in the headset levels never, and changing to such a level gives them
/// back.
#[derive(Resource, Default)]
pub struct BarkPictures {
    pub layers: Option<BarkLayers>,
    /// What they were read for.
    has: Wanted,
    load: Option<(Wanted, Task<Result<Read, String>>)>,
    /// The library folder without any of these pictures.
    without: Option<(String, Wanted)>,
}

/// The read pictures: albedo and normals, the means, the patterns.
struct Read {
    albedo: Image,
    normal: Option<Image>,
    means: [Option<[f32; 3]>; BARK_IDS.len()],
    crowns: [bool; CROWN_IDS.len()],
}

/// Reads the wanted pictures of a library folder.
fn read(dir: &std::path::Path, wanted: Wanted) -> Result<Read, String> {
    let bark =
        |m: &ocw_assets::materials::Material| wanted.bark && BARK_IDS.contains(&m.id.as_str());
    let lib = ocw_assets::materials::load_library_of(dir, bark).map_err(|e| e.join("; "))?;
    let found = BARK_IDS.map(|id| lib.get(id));
    let patterns = if wanted.crowns {
        ocw_assets::materials::load_crowns(dir)
    } else {
        [const { None }; CROWN_IDS.len()]
    };
    let layers: Vec<_> = found.iter().flatten().collect();
    let albedo: Vec<_> = (layers.iter().map(|l| &l.albedo))
        .chain(patterns.iter().flatten())
        .collect();
    if albedo.is_empty() {
        return Err("not in this library (run scripts/fetch-materials.sh)".into());
    }
    let normal: Vec<_> = layers.iter().map(|l| &l.normal).collect();
    let normal = (!normal.is_empty())
        .then(|| crate::materials::array_image(&normal, "bark normal"))
        .transpose()?;
    Ok(Read {
        albedo: crate::materials::array_image(&albedo, "bark and crowns")?,
        normal,
        means: found.map(|l| l.map(|l| l.mean)),
        crowns: patterns.map(|p| p.is_some()),
    })
}

/// Reads the pictures (beside the frames) when there are trees and a level
/// that draws them, and lets them go when there is none.
#[allow(clippy::too_many_arguments)] // a Bevy system
pub(crate) fn load_bark(
    library: Option<Res<MaterialLibrary>>,
    stream: Option<Res<MaterialStream>>,
    (switch, crowns): (Res<BarkSwitch>, Res<CrownSwitch>),
    quality: Option<Res<crate::quality::RenderQuality>>,
    trees: Option<Res<Assets<SeeThroughMaterial>>>,
    mut pictures: ResMut<BarkPictures>,
    images: Option<ResMut<Assets<Image>>>,
) {
    let level = quality.as_deref().map(|q| q.0).unwrap_or_default();
    // (Switched off for a comparison they stay.)
    let wanted = Wanted {
        bark: BARK && (level.bark || switch.0 == Some(true)),
        crowns: crate::crowns::wanted(&level, *crowns, false),
    };
    // (The browser's come with the other textures, [`MaterialStream`].)
    let any = (wanted.bark || wanted.crowns)
        && !crate::crowns::in_browser(stream.as_deref())
        && trees.is_some_and(|t| !t.is_empty());
    let dir = library
        .as_deref()
        .filter(|l| any && !l.flat && !l.dir.is_empty())
        .map(|l| l.dir.as_str());
    let (Some(dir), Some(mut images)) = (dir, images) else {
        if pictures.layers.is_some() || pictures.load.is_some() {
            *pictures = BarkPictures::default();
        }
        return;
    };
    let nothing = |w: &(String, Wanted)| w.0 == dir && w.1 == wanted;
    if (pictures.layers.is_some() && pictures.has == wanted)
        || pictures.without.as_ref().is_some_and(nothing)
    {
        return;
    }
    let Some((what, task)) = &mut pictures.load else {
        let dir = std::path::PathBuf::from(dir);
        let task = AsyncComputeTaskPool::get().spawn(async move { read(&dir, wanted) });
        pictures.load = Some((wanted, task));
        return;
    };
    let what = *what;
    let Some(done) = check_ready(task) else {
        return;
    };
    pictures.load = None;
    match done {
        Ok(r) => {
            pictures.has = what;
            pictures.layers = Some(BarkLayers {
                albedo: images.add(r.albedo),
                normal: r.normal.map(|i| images.add(i)),
                means: r.means,
                crowns: r.crowns,
            });
        }
        Err(e) => {
            info!("trees without bark and leaf pictures: {e}");
            pictures.layers = None;
            pictures.without = Some((dir.to_owned(), what));
        }
    }
}

/// The look for the pictures there are ([`BarkLook`]): `bark` whether the
/// wood's are drawn, `crowns` how the crowns' are, `waves` with their slow
/// change.
pub fn look(
    pictures: Option<&BarkLayers>,
    bark: bool,
    crowns: Option<Vec4>,
    waves: bool,
) -> BarkLook {
    let mut look = [Vec4::ZERO; 16];
    let Some(pictures) = pictures else {
        return look;
    };
    if let Some(mode) = crowns.filter(|_| pictures.crowns.contains(&true)) {
        let before = pictures.means.iter().flatten().count();
        crate::crowns::put(&mut look, mode, pictures.crowns, before, waves);
    }
    if !bark || pictures.normal.is_none() {
        return look;
    }
    let bark = pictures;
    look[0] = Vec4::new(1.0, FADE_M[0], FADE_M[1], NORMAL_STRENGTH);
    let mut slot = 0.0;
    for (i, l) in look[1..=BARK_IDS.len()].iter_mut().enumerate() {
        let Some(mean) = bark.means[i] else {
            continue;
        };
        slot += 1.0;
        // The picture is divided by this and multiplied by the wood's colour.
        *l = Vec3::from(mean).extend(slot);
    }
    look
}

/// Gives the tree materials the bark pictures as they are here now: when the
/// library comes or goes, the quality level or the switch changes, or a
/// material is new. A material that has them already is not touched.
pub(crate) fn sync_bark(
    pictures: Res<BarkPictures>,
    library: Option<Res<MaterialLibrary>>,
    stream: Option<Res<MaterialStream>>,
    (switch, crowns): (Res<BarkSwitch>, Res<CrownSwitch>),
    quality: Option<Res<crate::quality::RenderQuality>>,
    materials: Option<ResMut<Assets<SeeThroughMaterial>>>,
) {
    let Some(mut materials) = materials else {
        return;
    };
    let level = quality.as_deref().map(|q| q.0).unwrap_or_default();
    let on = BARK && switch.0.unwrap_or(level.bark);
    let browser = crate::crowns::in_browser(stream.as_deref());
    // The browser's crowns: a pack of their own, alone in the array.
    let streamed = (library.as_deref())
        .filter(|_| browser)
        .and_then(|l| l.crowns.clone())
        .map(|albedo| BarkLayers {
            albedo,
            normal: None,
            means: [None; BARK_IDS.len()],
            crowns: [true; CROWN_IDS.len()],
        });
    let pictures = streamed.as_ref().or(pictures.layers.as_ref());
    let crowns = crate::crowns::mode(&level, *crowns, browser);
    let look = look(pictures, on, crowns, level.crown_waves);
    let drawn = pictures.filter(|_| look != [Vec4::ZERO; 16]);
    let albedo = drawn.map(|b| b.albedo.clone());
    let normal = drawn
        .filter(|_| look[0].x > 0.0)
        .and_then(|b| b.normal.clone());
    let stale: Vec<_> = materials
        .iter()
        .filter(|(_, m)| m.extension.bark != look || m.extension.bark_albedo != albedo)
        .map(|(id, _)| id)
        .collect();
    for id in stale {
        if let Some(mut m) = materials.get_mut(id) {
            m.extension.bark = look;
            m.extension.bark_albedo = albedo.clone();
            m.extension.bark_normal = normal.clone();
        }
    }
}

/// `plants.bark [on|off|auto]`.
fn register_commands(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("plants.bark")
            .about("The bark pictures on trunks and branches (spec 4.6.1): on, off or auto (the quality level's); without an argument: what is drawn")
            .arg(clap::Arg::new("state").value_parser(["on", "off", "auto"])),
        |world, m| {
            if let Some(v) = m.get_one::<String>("state") {
                world.insert_resource(BarkSwitch(match v.as_str() {
                    "on" => Some(true),
                    "off" => Some(false),
                    _ => None,
                }));
                return Ok(format!("bark: {v} from the next frame"));
            }
            let pictures = world
                .resource::<BarkPictures>()
                .layers
                .as_ref()
                .map_or(0, |b| b.means.iter().flatten().count());
            let level = world
                .get_resource::<crate::quality::RenderQuality>()
                .map(|q| q.0)
                .unwrap_or_default();
            let on = world.resource::<BarkSwitch>().0.unwrap_or(level.bark);
            Ok(format!(
                "bark {}: {pictures} of {} pictures loaded, drawn up to {} m",
                if on && BARK { "on" } else { "off" },
                BARK_IDS.len(),
                FADE_M[1]
            ))
        },
    ));
}

pub struct BarkPlugin;

impl Plugin for BarkPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BarkSwitch>()
            .init_resource::<BarkPictures>()
            .add_systems(
                Update,
                (load_bark, sync_bark)
                    .chain()
                    .after(crate::materials::sync_maps)
                    .after(crate::close_plants::close_plants),
            );
        register_commands(app);
    }
}

#[cfg(test)]
mod tests;
