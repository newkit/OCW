//! What the big plants look like on a day (spec 4.6.1): leaves, autumn,
//! blossom, the crown and bark colours and the forms of the crowns per
//! species. `ocw-render::flora` models them, the light geometry
//! ([`crate::light`]) takes its crowns from the same numbers.

use ocw_sky::season::{LeafType, SeasonDay, Timing};

use super::colour::{lin3, mix3, shade3};
use crate::flora::{Habit, Species};

/// What a plant looks like on the day.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlantLook {
    /// How much of the crown is in leaf (0 bare – 1 full).
    pub leaves: f32,
    /// Young spring green.
    pub fresh: f32,
    /// Autumn colour.
    pub autumn: f32,
    /// In flower (fruit trees, broom).
    pub bloom: f32,
    /// Dried in the summer drought (tabaiba drops its leaves).
    pub dry: f32,
}

impl PlantLook {
    /// Full summer leaves, the look without a season.
    pub const SUMMER: PlantLook = PlantLook {
        leaves: 1.0,
        fresh: 0.0,
        autumn: 0.0,
        bloom: 0.0,
        dry: 0.0,
    };
}

/// The leaf type the seasons give a species.
pub fn leaf_type(sp: Species) -> LeafType {
    match sp.habit() {
        Habit::Deciduous => LeafType::Deciduous,
        Habit::Larch => LeafType::Larch,
        _ => LeafType::Evergreen,
    }
}

/// When a species leafs out and turns (spec §4.6.1 table 5).
pub fn timing(sp: Species) -> Timing {
    let (spring, autumn) = match sp {
        Species::Birch => (0.8, 0.95),
        Species::Willow => (0.75, 1.15),
        Species::Ash => (1.35, 0.85),
        Species::Oak => (1.25, 1.15),
        Species::SycamoreMaple => (0.95, 0.95),
        Species::Alder | Species::GreenAlder => (0.9, 1.15),
        Species::Lime => (0.95, 0.9),
        Species::FruitTree => (0.92, 1.0),
        Species::Chestnut => (1.15, 1.05),
        _ => (1.0, 1.0),
    };
    Timing { spring, autumn }
}

/// A bump from 0 to 1 and back over `lo … hi` (smooth edges a fifth wide).
fn bump(x: f64, lo: f64, hi: f64) -> f32 {
    let e = (hi - lo) / 5.0;
    let up = ((x - lo) / e).clamp(0.0, 1.0);
    let down = ((hi - x) / e).clamp(0.0, 1.0);
    (up.min(down)) as f32
}

/// The look of a plant of `sp` at `alt_m` on `day` (`jitter` −1 … 1, its
/// own: not every tree turns on the same day).
pub fn plant_look(day: Option<&SeasonDay>, sp: Species, alt_m: f64, jitter: f32) -> PlantLook {
    let Some(day) = day else {
        return PlantLook::SUMMER;
    };
    let leaf = leaf_type(sp);
    let f = day.foliage_timed(leaf, alt_m, jitter, timing(sp));
    let st = day.state(alt_m);
    let gdd = f64::from(st.gdd) * (1.0 + 0.08 * f64::from(jitter));
    let bloom = match sp {
        // Apple, pear and cherry blossom: from budburst to full leaf.
        Species::FruitTree => bump(gdd, 60.0, 240.0),
        // The Teide broom flowers in May and June.
        Species::Broom => bump(day.day + 6.0 * f64::from(jitter), 128.0, 178.0),
        _ => 0.0,
    };
    let grass = day.grass(alt_m);
    let dry = match sp {
        Species::Tabaiba => grass.dry,
        _ => 0.0,
    };
    PlantLook {
        leaves: f.leaves,
        fresh: f.fresh,
        autumn: f.autumn,
        bloom,
        dry,
    }
}

/// The summer crown colour of a species (sRGB).
fn summer_srgb(sp: Species) -> [f32; 3] {
    use Species::*;
    match sp {
        NorwaySpruce => [0.11, 0.25, 0.13],
        SilverFir => [0.11, 0.25, 0.17],
        DouglasFir => [0.17, 0.33, 0.17],
        ScotsPine => [0.20, 0.33, 0.17],
        MountainPine => [0.14, 0.27, 0.13],
        Larch => [0.36, 0.52, 0.22],
        Beech => [0.25, 0.43, 0.15],
        SycamoreMaple => [0.24, 0.42, 0.16],
        Ash => [0.28, 0.43, 0.18],
        Oak => [0.23, 0.38, 0.14],
        Alder => [0.17, 0.32, 0.12],
        Willow => [0.42, 0.52, 0.34],
        GreenAlder => [0.30, 0.48, 0.17],
        Birch => [0.36, 0.52, 0.20],
        Unknown | Lime => [0.25, 0.44, 0.17],
        FruitTree => [0.27, 0.45, 0.18],
        Chestnut => [0.24, 0.40, 0.14],
        CanaryPine => [0.30, 0.42, 0.17],
        Laurel => [0.13, 0.28, 0.11],
        FayaHeath => [0.21, 0.30, 0.14],
        DatePalm => [0.25, 0.40, 0.15],
        SlenderPalm => [0.28, 0.43, 0.18],
        DragonTree => [0.24, 0.36, 0.20],
        Broom => [0.38, 0.44, 0.26],
        Tabaiba => [0.40, 0.48, 0.24],
        Cardon => [0.30, 0.40, 0.22],
        PricklyPear => [0.33, 0.45, 0.24],
        Agave => [0.40, 0.50, 0.44],
        Eucalyptus => [0.36, 0.44, 0.32],
        Banana => [0.33, 0.52, 0.17],
        SubtropicalFruit => [0.15, 0.31, 0.12],
    }
}

/// The autumn colour of a species (sRGB; `hue` 0 – 1 its own).
fn autumn_srgb(sp: Species, hue: f32) -> [f32; 3] {
    use Species::*;
    match sp {
        // Beech: copper to orange-brown.
        Beech => {
            if hue < 0.5 {
                [0.72, 0.42, 0.14]
            } else {
                [0.62, 0.33, 0.12]
            }
        }
        // Sycamore: yellow to orange.
        SycamoreMaple => {
            if hue < 0.6 {
                [0.84, 0.66, 0.18]
            } else {
                [0.86, 0.46, 0.12]
            }
        }
        Larch => [0.86, 0.62, 0.20],
        Ash => [0.56, 0.56, 0.24],
        Oak => [0.58, 0.40, 0.18],
        Birch | Willow | Lime => [0.86, 0.72, 0.22],
        Alder | GreenAlder => [0.33, 0.38, 0.16],
        Chestnut => [0.74, 0.56, 0.18],
        FruitTree => {
            if hue < 0.5 {
                [0.82, 0.55, 0.16]
            } else {
                [0.72, 0.26, 0.12]
            }
        }
        _ => summer_srgb(sp),
    }
}

/// The colour of the bare twigs of a crown (linear).
pub fn twig() -> [f32; 3] {
    lin3(0.36, 0.31, 0.27)
}

/// The crown colour (linear) of a plant of `sp` with `look`; `shade` (0 –
/// 1) its own brightness, `hue` (0 – 1) its own autumn tone.
pub fn crown_colour(sp: Species, look: &PlantLook, shade: f32, hue: f32) -> [f32; 3] {
    let summer = summer_srgb(sp);
    let s = lin3(summer[0], summer[1], summer[2]);
    let mut c = shade3(s, 0.86 + 0.28 * shade);
    if leaf_type(sp) != LeafType::Evergreen {
        let fresh = lin3(0.46, 0.64, 0.24);
        c = mix3(c, fresh, look.fresh * 0.7);
        let a = autumn_srgb(sp, hue);
        c = mix3(c, lin3(a[0], a[1], a[2]), look.autumn);
    }
    match sp {
        Species::FruitTree => {
            // White (apple, pear, cherry) or pink (some apples) blossom.
            let b = if hue < 0.7 {
                lin3(0.93, 0.92, 0.88)
            } else {
                lin3(0.93, 0.76, 0.80)
            };
            c = mix3(c, b, look.bloom * 0.85);
        }
        Species::Broom => {
            c = mix3(c, lin3(0.92, 0.88, 0.86), look.bloom * 0.8);
        }
        Species::Tabaiba => {
            c = mix3(c, lin3(0.52, 0.48, 0.42), look.dry * 0.8);
        }
        _ => {}
    }
    c
}

/// The bark colour of a species (linear): the mean colour of its real bark
/// (`assets/plants.toml`), near and far, with the bark pictures and without
/// them. A Scots pine's lower trunk ([`upper_bark_colour`]).
pub fn bark_colour(sp: Species) -> [f32; 3] {
    use Species::*;
    match sp {
        NorwaySpruce | SilverFir | DouglasFir => lin3(0.36, 0.31, 0.27),
        Larch => lin3(0.42, 0.37, 0.33),
        Beech | Ash | SycamoreMaple => lin3(0.48, 0.48, 0.45),
        Birch => lin3(0.86, 0.85, 0.80),
        ScotsPine => lin3(0.41, 0.35, 0.30),
        CanaryPine => lin3(0.41, 0.30, 0.23),
        Eucalyptus => lin3(0.70, 0.66, 0.58),
        DatePalm => lin3(0.47, 0.42, 0.37),
        SlenderPalm => lin3(0.62, 0.57, 0.52),
        DragonTree => lin3(0.58, 0.55, 0.48),
        Banana => lin3(0.40, 0.48, 0.20),
        Cardon | PricklyPear | Agave | Tabaiba => lin3(0.42, 0.40, 0.33),
        // Oak and the other grey-brown barks.
        _ => lin3(0.40, 0.37, 0.33),
    }
}

/// The bark colour (linear) towards the crown, where it differs from the
/// lower trunk's [`bark_colour`]: a Scots pine turns orange-brown.
pub fn upper_bark_colour(sp: Species) -> Option<[f32; 3]> {
    (sp == Species::ScotsPine).then(|| lin3(0.50, 0.32, 0.20))
}

/// Below this many leaves a deciduous crown is bare: only its twigs.
pub const BARE_LEAVES: f32 = 0.12;
/// The bare crown of twigs: its width (share of the crown radius) and how
/// much of it covers what is behind (the rest shows through, dithered).
pub const TWIG_CROWN: f32 = 0.85;
pub const TWIG_OPACITY: f32 = 0.45;

/// The crown of a broadleaf on the day, the same in both details.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CrownForm {
    /// Bare: the haze of its twigs.
    Twigs { opacity: f32 },
    /// In leaf: the crown at `size` (share of the full crown), thinning
    /// crowns more see-through.
    Leaves { size: f32, opacity: f32 },
}

impl CrownForm {
    pub fn opacity(self) -> f32 {
        match self {
            CrownForm::Twigs { opacity } | CrownForm::Leaves { opacity, .. } => opacity,
        }
    }
}

/// The crown of a broadleaf of `sp` with `look` (both details draw it).
pub fn crown_form(sp: Species, look: &PlantLook) -> CrownForm {
    let leaves = if leaf_type(sp) == LeafType::Evergreen {
        1.0
    } else {
        look.leaves
    };
    let blossom = sp == Species::FruitTree && look.bloom > 0.3;
    if leaves < BARE_LEAVES && !blossom {
        return CrownForm::Twigs {
            opacity: TWIG_OPACITY,
        };
    }
    // Blossom before the leaves: the crown at least half grown.
    let size = (0.55 + 0.45 * leaves).max(if blossom { 0.8 } else { 0.0 });
    let opacity = if blossom {
        1.0
    } else {
        (0.35 + 1.3 * leaves).min(1.0)
    };
    CrownForm::Leaves { size, opacity }
}

/// The conifers' canopy from afar (sRGB) in `region`: spruce and fir
/// (`far_terrain::CANOPY`), the Canary pine's open, lighter crowns on
/// Tenerife.
pub fn far_conifers(region: crate::flora::FloraRegion) -> [f32; 3] {
    match region {
        crate::flora::FloraRegion::Tenerife => [0.17, 0.27, 0.12],
        _ => super::season::CANOPY,
    }
}

/// The cone of a conifer with one: where the crown starts (share of the
/// height) and its width on the day (share of the crown radius; the larch
/// is thinner without its needles). `None`: no cone.
pub fn cone_shape(sp: Species, look: &PlantLook) -> Option<(f32, f32)> {
    match sp {
        Species::SilverFir => Some((0.16, 1.0)),
        Species::DouglasFir => Some((0.2, 1.0)),
        Species::Larch => Some((0.2, 0.45 + 0.55 * look.leaves.max(0.15))),
        Species::NorwaySpruce => Some((0.1, 1.0)),
        _ => None,
    }
}

/// The crown shape of a broadleaf: (trunk height, crown centre, radii
/// x / y, number of lumps, lump spread) as shares of the height and the
/// crown radius.
pub fn broadleaf_shape(sp: Species) -> (f32, f32, f32, f32, u32, f32) {
    use Species::*;
    match sp {
        Beech => (0.3, 0.62, 1.0, 0.36, 4, 0.45),
        SycamoreMaple => (0.32, 0.62, 0.95, 0.36, 4, 0.4),
        Ash => (0.38, 0.66, 0.9, 0.3, 5, 0.6),
        Oak => (0.25, 0.6, 1.0, 0.32, 5, 0.6),
        Alder => (0.2, 0.58, 0.7, 0.42, 3, 0.25),
        Willow => (0.22, 0.58, 1.0, 0.38, 4, 0.45),
        Birch => (0.3, 0.64, 0.75, 0.38, 3, 0.35),
        Unknown | Lime => (0.25, 0.6, 0.95, 0.42, 3, 0.3),
        FruitTree => (0.25, 0.6, 1.0, 0.38, 3, 0.4),
        Chestnut => (0.25, 0.58, 1.0, 0.38, 4, 0.45),
        Laurel => (0.12, 0.55, 1.0, 0.45, 5, 0.5),
        FayaHeath => (0.15, 0.58, 0.9, 0.42, 4, 0.5),
        Eucalyptus => (0.5, 0.75, 0.85, 0.24, 5, 0.6),
        SubtropicalFruit => (0.1, 0.5, 1.0, 0.48, 3, 0.35),
        _ => (0.25, 0.6, 1.0, 0.38, 3, 0.4),
    }
}
