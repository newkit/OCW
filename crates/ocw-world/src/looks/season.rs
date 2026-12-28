//! The colours of the seasons (spec 14 Phase 9, S8): grass, crops, alpine
//! grass, the canopy from afar and the crowns, by the pure model of
//! `ocw_sky::season`. `ocw-render::season` draws them (its shaders mirror
//! them), the light geometry ([`crate::light`]) uses the same.

use ocw_sky::season::{
    CEREAL, Crop, CropCalendar, FROST_CDD, Foliage, LeafType, MAIZE, SeasonDay, TreeSetting, ramp,
};

use super::colour::{lin3, lum, mix3, smoothstep};
use crate::landuse::LandClass;

// --- Colours ----------------------------------------------------------------

/// How much of the ground's brightness the seasonal colours keep (the
/// imagery's seasonal factor sets it, `region_look::season_factors`).
pub const KEEP_BRIGHTNESS: f32 = 0.65;

/// `base` moved by `t` towards the hue of `target`, at a brightness
/// `keep` of the way from the target's to the base's (linear RGB). The
/// terrain shader's `retint` mirrors it.
pub fn retint(base: [f32; 3], target: [f32; 3], t: f32, keep: f32) -> [f32; 3] {
    if t <= 0.0 {
        return base;
    }
    let lt = lum(target).max(1e-4);
    let k = (lum(base).max(1e-4) / lt).powf(keep);
    mix3(base, target.map(|x| x * k), t)
}

/// The seasonal ground colours (linear RGB), in the order of the terrain
/// uniform's `season_colours`.
pub fn ground_palette() -> [[f32; 3]; 10] {
    static PALETTE: std::sync::OnceLock<[[f32; 3]; 10]> = std::sync::OnceLock::new();
    *PALETTE.get_or_init(palette_srgb)
}

fn palette_srgb() -> [[f32; 3]; 10] {
    [
        lin3(0.50, 0.49, 0.37), // 0 dormant grass (winter, olive straw)
        lin3(0.74, 0.64, 0.40), // 1 dry summer straw
        lin3(0.38, 0.29, 0.21), // 2 ploughed soil
        lin3(0.40, 0.37, 0.26), // 3 sown soil with the first green
        lin3(0.33, 0.50, 0.20), // 4 green cereal
        lin3(0.80, 0.68, 0.36), // 5 ripe cereal
        lin3(0.74, 0.66, 0.46), // 6 stubble
        lin3(0.27, 0.43, 0.15), // 7 green maize
        lin3(0.62, 0.55, 0.33), // 8 dry maize
        lin3(0.55, 0.48, 0.33), // 9 maize stubble
    ]
}

const DORMANT: usize = 0;
pub const STRAW: usize = 1;
const SOIL: usize = 2;
const SOWN: usize = 3;

/// The grass colour of a meadow layer `base` (linear) that is `green`
/// (0 dormant – 1 lush) and `dry` (summer straw).
pub fn grass_colour(base: [f32; 3], green: f32, dry: f32) -> [f32; 3] {
    let p = ground_palette();
    let c = retint(
        base,
        p[DORMANT],
        (1.0 - green) * DORMANT_SHARE,
        KEEP_BRIGHTNESS,
    );
    retint(c, p[STRAW], dry * 0.85, KEEP_BRIGHTNESS * 0.8)
}

/// The colour of a field of `crop` at `gdd` / `cdd` (linear): the stages
/// of its calendar blended in order; fields still standing when the
/// autumn frost comes are cut. The terrain shader's `crop_target`
/// mirrors it.
pub fn crop_target(crop: Crop, gdd: f32, cdd: f32) -> [f32; 3] {
    let p = ground_palette();
    let (cal, start, green, ripe, stubble) = match crop {
        Crop::Cereal => (&CEREAL, p[SOWN], p[4], p[5], p[6]),
        Crop::Maize => (&MAIZE, p[SOIL], p[7], p[8], p[9]),
    };
    crop_path(cal, start, green, ripe, stubble, gdd, cdd)
}

fn crop_path(
    cal: &CropCalendar,
    start: [f32; 3],
    green: [f32; 3],
    ripe: [f32; 3],
    stubble: [f32; 3],
    gdd: f32,
    cdd: f32,
) -> [f32; 3] {
    let p = ground_palette();
    let r = |x: f32, lohi: (f32, f32)| {
        ramp(f64::from(x), (f64::from(lohi.0), f64::from(lohi.1))) as f32
    };
    let mut c = mix3(start, green, r(gdd, cal.sprout));
    c = mix3(c, ripe, r(gdd, cal.ripen));
    c = mix3(c, stubble, r(gdd, cal.harvest));
    c = mix3(c, p[SOIL], r(gdd, cal.plough));
    c = mix3(c, p[SOWN], r(gdd, cal.sow));
    let cut = r(cdd, FROST_CDD) * (1.0 - r(gdd, cal.harvest));
    mix3(c, stubble, cut)
}

// --- Dormant and dry alpine grass (spec 4.6.3, v6.72) ------------------------

/// The dormant and dry grass of the high pastures (sRGB): a rust brown and
/// a darker brown. Mat-grass, fescue and sedge turf above the tree line
/// turns russet in autumn, in winters without snow and in dry summers –
/// darker and redder than the straw of a lowland meadow (the measured
/// palette's tan-ochre is the imagery's haze and light on it).
pub const RUSSET_SRGB: [[f32; 3]; 2] = [[0.36, 0.20, 0.12], [0.28, 0.18, 0.12]];

/// [`RUSSET_SRGB`] in linear light.
pub fn russet_palette() -> [[f32; 3]; 2] {
    RUSSET_SRGB.map(|c| lin3(c[0], c[1], c[2]))
}

/// How far dormant / dry alpine grass turns russet (0 … 1).
pub const RUSSET_WEIGHT: f32 = 0.9;
/// How much of the layer's brightness russet grass keeps (little: its own
/// darker brightness wins; the meadows' [`KEEP_BRIGHTNESS`] is 0.65).
pub const RUSSET_KEEP: f32 = 0.1;
/// Where the grass turns russet, around the region's tree line (m): from
/// this far below it …
pub const RUSSET_BELOW_M: f64 = 300.0;
/// … to this far above it (all of it).
pub const RUSSET_ABOVE_M: f64 = 50.0;

/// How alpine the grass is at `alt_m` for the russet (0 … 1): from
/// [`RUSSET_BELOW_M`] under the tree line `tree_line_m` to
/// [`RUSSET_ABOVE_M`] above it. The terrain shader's `russet_share`
/// mirrors it.
pub fn russet_share(alt_m: f64, tree_line_m: f64) -> f32 {
    let (a, b) = (tree_line_m - RUSSET_BELOW_M, tree_line_m + RUSSET_ABOVE_M);
    let t = ((alt_m - a) / (b - a)).clamp(0.0, 1.0) as f32;
    t * t * (3.0 - 2.0 * t)
}

/// How brown the grass is (0 green … 1): dormant, dried by summer heat or,
/// on high pastures, by the first frosts or a dry summer.
pub fn brown_grass(green: f32, dry: f32, high_brown: f32) -> f32 {
    (1.0 - green).max(dry).max(high_brown).clamp(0.0, 1.0)
}

/// The russet of dormant / dry alpine grass over a grass colour `c`
/// (linear): `share` the alpine share ([`russet_share`]), `brown`
/// ([`brown_grass`]), `var` (0 … 1) between the rust and the darker brown
/// (the shader's noise; 0.5 for the colour maps' mean). The terrain
/// shader's `alpine_grass` mirrors it.
pub fn alpine_grass(c: [f32; 3], brown: f32, share: f32, var: f32) -> [f32; 3] {
    let t = brown * share * RUSSET_WEIGHT;
    if t <= 0.0 {
        return c;
    }
    let r = russet_palette();
    retint(c, mix3(r[0], r[1], var), t, RUSSET_KEEP)
}

/// How russet the grass of a place is (0 … 1, [`alpine_grass`]'s `t`
/// without the weight): for the satellite colour, which must not pull it
/// back to beige ([`super::region_look::far_colour_alpine`]).
pub fn russet_amount(day: &SeasonDay, alt_m: f64, tree_line_m: f64) -> f32 {
    let share = russet_share(alt_m, tree_line_m);
    if share <= 0.0 {
        return 0.0;
    }
    let g = day.grass(alt_m);
    brown_grass(g.green, g.dry, g.high_brown) * share
}

/// How strongly the crop colour replaces a farmland layer.
pub const CROP_WEIGHT: f32 = 0.85;
/// How much of the layer's brightness a field keeps (less than the
/// grass: ploughed soil is darker than any crop).
pub const CROP_KEEP: f32 = 0.45;
/// How far a dormant meadow turns to straw (lowland meadows keep some
/// green over winter).
pub const DORMANT_SHARE: f32 = 0.8;

/// A farmland layer `base` (linear) with the crop of the season: a mix
/// of cereal and maize fields by `maize` share.
pub fn crop_colour(base: [f32; 3], gdd: f32, cdd: f32, maize: f32) -> [f32; 3] {
    let t = mix3(
        crop_target(Crop::Cereal, gdd, cdd),
        crop_target(Crop::Maize, gdd, cdd),
        maize,
    );
    retint(base, t, CROP_WEIGHT, CROP_KEEP)
}

/// The colour of a land class in the colour map / far terrain (sRGB) with
/// the season at `alt_m`: its meadow share as the grass, its farmland
/// share as the fields (cereal and maize mixed).
/// Above the region's tree line `tree_line_m` dormant and dry grass is
/// russet ([`alpine_grass`]).
pub fn ground_colour(
    class: LandClass,
    srgb: [f32; 3],
    alt_m: f64,
    season: &SeasonDay,
    tree_line_m: f64,
) -> [f32; 3] {
    ground_colour_with(
        class,
        srgb,
        alt_m,
        season,
        season.climate.maize_share as f32,
        tree_line_m,
    )
}

/// The colour map under a plantation of section `VEGE` (sRGB): banana
/// plantations and avocado / citrus groves darker green from afar (their
/// plants are drawn only near).
pub fn plantation_ground(crop: crate::vegetation::FieldCrop, srgb: [f32; 3]) -> [f32; 3] {
    use crate::vegetation::FieldCrop;
    let (target, t) = match crop {
        FieldCrop::Banana => ([0.24, 0.38, 0.13], 0.6),
        FieldCrop::Subtropical => ([0.16, 0.29, 0.12], 0.5),
        FieldCrop::Orchard => ([0.26, 0.40, 0.17], 0.25),
        _ => return srgb,
    };
    mix3(srgb, target, t)
}

/// [`ground_colour`] with the field's own share of summer crops (`maize`:
/// 1 maize, potatoes, sunflowers; 0 winter cereals, rapeseed).
pub fn ground_colour_with(
    class: LandClass,
    srgb: [f32; 3],
    alt_m: f64,
    season: &SeasonDay,
    maize: f32,
    tree_line_m: f64,
) -> [f32; 3] {
    let w = super::ground::class_weights(class);
    let (wm, wf) = (w[super::ground::MEADOW], w[super::ground::FARMLAND]);
    if wm <= 0.0 && wf <= 0.0 {
        return srgb;
    }
    let base = super::colour::linear(srgb);
    let s = season.state(alt_m);
    let g = ocw_sky::season::grass(&season.climate, &s);
    let grass = alpine_grass(
        grass_colour(base, g.green, g.dry),
        brown_grass(g.green, g.dry, g.high_brown),
        russet_share(alt_m, tree_line_m),
        0.5,
    );
    let mut c = mix3(base, grass, wm);
    c = mix3(c, crop_colour(c, s.gdd, s.cdd, maize), wf);
    super::colour::srgb(c)
}

/// The snow colour of the far terrain (sRGB).
pub const FAR_SNOW: [f32; 3] = [0.90, 0.92, 0.95];

/// Snow on a far ground colour (sRGB) where `cover` lies on a slope
/// (rise over run): only on the ground that faces up (not on cliffs, as
/// the terrain shader), less where trees stand out of it (`trees`, their
/// cover 0 – 1).
pub fn far_snow(srgb: [f32; 3], cover: f32, slope: f32, trees: f32) -> [f32; 3] {
    if cover <= 0.0 {
        return srgb;
    }
    let up = 1.0 / (1.0 + slope * slope).sqrt();
    let s = smoothstep(0.62, 0.86, up) * cover * (1.0 - 0.55 * trees.clamp(0.0, 1.0));
    mix3(srgb, FAR_SNOW, s)
}

/// A bare deciduous wood from afar (sRGB): grey-brown twigs over the
/// litter.
pub const BARE_WOOD: [f32; 3] = [0.36, 0.31, 0.26];

/// The deciduous and larch crowns from afar are shaded like the conifers'
/// [`CANOPY`]: their sides and the shadows between
/// them (the canopy's mean colour is about two thirds of a sunlit crown's).
/// Before (v6.58) they were their sunlit leaf colour: a broadleaf wood
/// 3 km away in October came out as bright as a sand dune.
pub const FAR_CROWN_SHADE: f32 = 0.66;

/// The colour of the forest canopy from afar (sRGB) at `alt_m`: the
/// conifers' `conifer` green with the deciduous and larch shares of the
/// region's mix in their seasonal colour.
pub fn canopy_colour(conifer: [f32; 3], alt_m: f64, season: &SeasonDay) -> [f32; 3] {
    CanopyTones::new(conifer, alt_m, season).fallback()
}

/// The far canopy's colours at one altitude and date: the conifers', the
/// deciduous trees' and the larches' (sRGB), and the region's fallback
/// shares there; mixed per point by the measured broadleaf share where the
/// package has the forest type (spec §14 Phase 8 T3, [`CanopyTones::at`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanopyTones {
    conifer: [f32; 3],
    deciduous: [f32; 3],
    larch: [f32; 3],
    /// (deciduous, larch) of the fallback mix.
    fallback: (f64, f64),
    /// The region's larch share among its conifers at this altitude.
    larch_of_conifers: f64,
    evergreen_broadleaves: bool,
}

impl CanopyTones {
    pub fn new(conifer: [f32; 3], alt_m: f64, season: &SeasonDay) -> Self {
        let mix = &season.climate.trees;
        let tone = |leaf: LeafType| {
            let f = season.foliage(leaf, alt_m, 0.0);
            let leafy = super::colour::srgb(tree_colour(leaf, &f, 0.5, 0.35));
            mix3(BARE_WOOD, leafy, f.leaves).map(|c| c * FAR_CROWN_SHADE)
        };
        let fallback = mix.shares(TreeSetting::Forest, alt_m);
        Self {
            conifer,
            deciduous: tone(LeafType::Deciduous),
            larch: tone(LeafType::Larch),
            fallback,
            larch_of_conifers: mix.measured_shares(TreeSetting::Forest, alt_m, 0.0).1,
            evergreen_broadleaves: mix.evergreen_broadleaves,
        }
    }

    fn mix(&self, (d, l): (f64, f64)) -> [f32; 3] {
        if d + l <= 0.0 {
            return self.conifer;
        }
        std::array::from_fn(|i| {
            self.conifer[i] * (1.0 - d - l) as f32
                + self.deciduous[i] * d as f32
                + self.larch[i] * l as f32
        })
    }

    /// The canopy by the region's mix (no measured forest type).
    pub fn fallback(&self) -> [f32; 3] {
        self.mix(self.fallback)
    }

    /// The canopy where `broadleaf` (0 … 1) of the trees were measured
    /// broadleaved (`None`: not measured, the fallback mix).
    pub fn at(&self, broadleaf: Option<f32>) -> [f32; 3] {
        match broadleaf {
            Some(b) => {
                let b = f64::from(b.clamp(0.0, 1.0));
                let d = if self.evergreen_broadleaves { 0.0 } else { b };
                self.mix((d, (1.0 - b) * self.larch_of_conifers))
            }
            None => self.fallback(),
        }
    }
}

// --- Trees --------------------------------------------------------------------

/// The twigs and branches of a bare tree (linear).
pub fn twig() -> [f32; 3] {
    lin3(0.36, 0.31, 0.27)
}

/// The crown colour (linear) of a tree of `leaf` type with `f` leaves;
/// `shade` (0 – 1) picks its own green, `hue` (0 – 1) its autumn colour
/// (beech gold, maple orange and red, oak brown).
pub fn tree_colour(leaf: LeafType, f: &Foliage, shade: f32, hue: f32) -> [f32; 3] {
    let pick = |c: &[[f32; 3]]| c[((shade * c.len() as f32) as usize).min(c.len() - 1)];
    let (summer, fresh, autumn) = match leaf {
        LeafType::Evergreen => {
            return pick(&[
                lin3(0.13, 0.33, 0.15),
                lin3(0.11, 0.28, 0.13),
                lin3(0.17, 0.36, 0.14),
                lin3(0.20, 0.38, 0.17),
            ]);
        }
        LeafType::Deciduous => (
            pick(&[
                lin3(0.22, 0.40, 0.15),
                lin3(0.26, 0.44, 0.17),
                lin3(0.20, 0.36, 0.13),
                lin3(0.29, 0.45, 0.19),
            ]),
            lin3(0.47, 0.64, 0.24),
            if hue < 0.4 {
                lin3(0.82, 0.63, 0.17)
            } else if hue < 0.7 {
                lin3(0.84, 0.46, 0.12)
            } else if hue < 0.9 {
                lin3(0.56, 0.39, 0.19)
            } else {
                lin3(0.68, 0.22, 0.10)
            },
        ),
        LeafType::Larch => (
            lin3(0.33, 0.48, 0.20),
            lin3(0.56, 0.70, 0.28),
            lin3(0.86, 0.64, 0.18),
        ),
    };
    let mut c = mix3(summer, fresh, f.fresh);
    c = mix3(c, autumn, f.autumn);
    // Thinning autumn crowns turn browner.
    mix3(c, lin3(0.50, 0.36, 0.22), (1.0 - f.leaves) * f.autumn * 0.5)
}

/// The setting of a tree for the leaf-type fallback, by its land class
/// (`None`: the provisional patches – forest).
pub fn tree_setting(class: Option<LandClass>) -> TreeSetting {
    crate::flora::tree_setting(class)
}

/// The measured leaf type in `ocw_sky`'s terms.
pub fn measured(m: Option<crate::trees::DominantLeaf>) -> Option<ocw_sky::season::MeasuredLeaf> {
    crate::flora::measured_leaf_type(m)
}

/// The tree crowns seen from afar (sRGB): the mean crown colour of
/// `package::tree_arrays`, shaded (their sides and shadows).
pub const CANOPY: [f32; 3] = [0.11, 0.25, 0.11];

/// How much of the ground the trees of a land class hide from afar
/// (their chance per cell, `package::tree_density`, seen at a slant).
pub fn tree_cover(class: LandClass) -> f32 {
    (crate::trees::tree_density(class).0 * 1.1).min(0.95)
}

/// [`tree_cover`] where the package measured the tree cover density
/// (`density` 0 … 100 %, spec §14 Phase 8 T3): the chance of the near
/// trees there (`crate::trees::chance_with_density`), seen the same.
pub fn measured_tree_cover(class: LandClass, density: Option<u8>) -> f32 {
    match density {
        Some(d) => {
            (crate::trees::chance_with_density(class, crate::trees::tree_density(class).0, d) * 1.1)
                .min(0.95)
        }
        None => tree_cover(class),
    }
}
