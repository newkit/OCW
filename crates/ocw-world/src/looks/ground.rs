//! The ground layers and what the land classes look like (spec 4.6, Phase 8
//! T2): the layer mix of every class, the alpine ground, rock on slopes and
//! the class colours. The renderer (`ocw-render::ground`) draws with them,
//! the light geometry ([`crate::light`]) takes its ground colours from them.

use crate::landuse::LandClass;

/// Number of ground materials (texture array layers), in the order of
/// `ocw_assets::materials::GROUND_IDS`.
pub const GROUND_LAYERS: usize = 9;
pub const MEADOW: usize = 0;
pub const FARMLAND: usize = 1;
pub const FOREST_FLOOR: usize = 2;
pub const ROCK: usize = 3;
pub const SCREE: usize = 4;
pub const GRAVEL: usize = 5;
pub const SAND: usize = 6;
pub const SNOW: usize = 7;
pub const WETLAND: usize = 8;

/// The mix of ground materials a land class is drawn with (sums to 1).
pub fn class_weights(class: LandClass) -> [f32; GROUND_LAYERS] {
    let mut w = [0.0; GROUND_LAYERS];
    let mut put = |i: usize, v: f32| w[i] = v;
    match class {
        LandClass::Default | LandClass::Meadow | LandClass::Orchard | LandClass::Park => {
            put(MEADOW, 1.0)
        }
        LandClass::Farmland => {
            put(FARMLAND, 0.55);
            put(MEADOW, 0.45);
        }
        LandClass::Vineyard => {
            put(FARMLAND, 0.6);
            put(MEADOW, 0.4);
        }
        // Needles and litter with moss (first renders: needles alone read
        // as a bright orange desert between the trees).
        LandClass::Forest => {
            put(FOREST_FLOOR, 0.6);
            put(WETLAND, 0.4);
        }
        LandClass::Scrub => {
            put(MEADOW, 0.5);
            put(FOREST_FLOOR, 0.3);
            put(WETLAND, 0.2);
        }
        LandClass::Residential => {
            put(MEADOW, 0.8);
            put(GRAVEL, 0.2);
        }
        LandClass::Commercial => {
            put(GRAVEL, 0.6);
            put(MEADOW, 0.4);
        }
        LandClass::Industrial => {
            put(GRAVEL, 0.7);
            put(MEADOW, 0.3);
        }
        LandClass::Water => {
            put(GRAVEL, 0.5);
            put(SAND, 0.5);
        }
        LandClass::Wetland => put(WETLAND, 1.0),
        LandClass::Rock => put(ROCK, 1.0),
        LandClass::Scree => put(SCREE, 1.0),
        LandClass::Glacier => put(SNOW, 1.0),
        LandClass::Bare => {
            put(GRAVEL, 0.6);
            put(SAND, 0.4);
        }
    }
    w
}

/// The ground-layer mix of every land class, by class code: the default
/// ([`default_mix`]) or a regional set's (`assets/materials.toml`,
/// `[[region]]` `classes`).
pub type ClassMix = [[f32; GROUND_LAYERS]; 17];

/// [`class_weights`] of every class.
pub fn default_mix() -> ClassMix {
    std::array::from_fn(|i| class_weights(LandClass::ALL[i]))
}

/// The alpine ground (spec 4.6, v6.58): above the tree line the grass of
/// the land use (no land use, meadows, grassland, heath, parks) is short
/// turf between scree and rock outcrops, not a lowland meadow – before, the
/// high slopes of Andorra, the Alps and the Teide came out as one sandy
/// sheet of dormant straw. The layer mix there (the height blend turns it
/// into patches): turf, scree, rock and gravel.
pub fn alpine_mix() -> [f32; GROUND_LAYERS] {
    let mut w = [0.0; GROUND_LAYERS];
    w[MEADOW] = 0.5;
    w[SCREE] = 0.25;
    w[ROCK] = 0.15;
    w[GRAVEL] = 0.1;
    w
}

/// The stony share of [`alpine_mix`] (scree, rock, gravel).
pub const ALPINE_STONE: f32 = 0.5;

/// The classes whose ground turns alpine above the tree line.
pub fn turns_alpine(class: LandClass) -> bool {
    matches!(
        class,
        LandClass::Default | LandClass::Meadow | LandClass::Park | LandClass::Scrub
    )
}

/// How alpine the ground is at `alt_m` (0 … 1): from 400 m below the
/// region's tree line `tree_line_m` (the open pastures above the forest's
/// closed edge) to 100 m above it.
pub fn alpine_share(alt_m: f64, tree_line_m: f64) -> f32 {
    smoothstep(
        (tree_line_m - 400.0) as f32,
        (tree_line_m + 100.0) as f32,
        alt_m as f32,
    )
}

/// The layer mix of `class` (its mix `w`) where the ground is `alpine`
/// (0 … 1, [`alpine_share`]).
pub fn alpine_weights(
    class: LandClass,
    w: [f32; GROUND_LAYERS],
    alpine: f32,
) -> [f32; GROUND_LAYERS] {
    if !turns_alpine(class) || alpine <= 0.0 {
        return w;
    }
    let a = alpine_mix();
    std::array::from_fn(|i| w[i] + (a[i] - w[i]) * alpine.clamp(0.0, 1.0))
}

/// Slope (rise over run) where rock starts to show, and where it is all
/// rock: 75 % … 120 % (37° … 50°). The flat colour map used 60 … 100 %,
/// but with the limestone texture the steep alpine meadows of the 10 m
/// grid read as bare cliffs (first renders above Vaduz); grass holds on
/// slopes of up to about 40°.
pub const ROCK_SLOPE: (f32, f32) = (0.75, 1.2);

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much of the ground is bare rock at a slope (rise over run).
pub fn rock_weight(slope: f32) -> f32 {
    smoothstep(ROCK_SLOPE.0, ROCK_SLOPE.1, slope)
}

/// Forests hold on steep slopes: the rock weight is reduced where the
/// splat says forest floor (`forest`, its weight 0 … 1).
pub fn rock_weight_under(slope: f32, forest: f32) -> f32 {
    rock_weight(slope) * (1.0 - FOREST_KEEPS * forest.clamp(0.0, 1.0))
}

/// How much of the rock a full forest floor keeps out.
pub const FOREST_KEEPS: f32 = 0.7;

/// Albedo factor of the ground under a full forest canopy (first renders:
/// the sunlit needle litter read as a bright desert between the trees).
pub const CANOPY_SHADE: f32 = 0.55;

/// The canopy-shade factor for a forest-floor weight 0 … 1.
pub fn canopy_shade(forest: f32) -> f32 {
    1.0 + (CANOPY_SHADE - 1.0) * forest.clamp(0.0, 1.0)
}

/// The final weights at a point (CPU twin of `ground.wesl`): the splat
/// weights `w`, rock on steep slopes, sharpened by per-material `noise`
/// (0 … 1; "height blend"): materials with a higher weight + noise win
/// within `contrast`, so mixes become patches. Normalised.
#[allow(clippy::needless_range_loop)] // parallel weight arrays
pub fn blend_weights(
    w: [f32; GROUND_LAYERS],
    slope: f32,
    noise: [f32; GROUND_LAYERS],
    contrast: f32,
) -> [f32; GROUND_LAYERS] {
    let r = rock_weight_under(slope, w[FOREST_FLOOR]);
    let mut v = w.map(|x| x * (1.0 - r));
    v[ROCK] += r;
    let h: Vec<f32> = (0..GROUND_LAYERS)
        .map(|i| {
            if v[i] > 0.0 {
                v[i] + noise[i] * 0.5
            } else {
                -1.0
            }
        })
        .collect();
    let top = h.iter().copied().fold(f32::MIN, f32::max);
    let mut out = [0.0; GROUND_LAYERS];
    for i in 0..GROUND_LAYERS {
        out[i] = (h[i] - (top - contrast)).max(0.0) * v[i].max(0.0);
    }
    let sum: f32 = out.iter().sum();
    if sum <= 0.0 {
        return v;
    }
    out.map(|x| x / sum)
}

/// Splat weights at the cell corners of a tile: `(cells + 1)²` corners,
/// each the mean of the class weights of the four cells around it.
/// `class(c, r)` is the class of cell (column, row) of this tile, also for
/// −1 and `cells` (the neighbour tiles' cells; `None` if there is no
/// neighbour: the nearest cell of this tile counts instead). Returns two
/// RGBA8 planes: layers 0–3 and 4–7 (layer 8, wetland, is the rest).
#[allow(clippy::needless_range_loop)] // parallel weight arrays
pub fn splat_corners(
    cells: usize,
    mix: &ClassMix,
    class: impl Fn(i64, i64) -> Option<LandClass>,
) -> (Vec<[u8; 4]>, Vec<[u8; 4]>) {
    splat_corners_alpine(cells, mix, class, |_, _| 0.0)
}

/// [`splat_corners`] with the alpine ground ([`alpine_weights`]) at each
/// corner by `alpine(c, r)` (0 … 1).
pub fn splat_corners_alpine(
    cells: usize,
    mix: &ClassMix,
    class: impl Fn(i64, i64) -> Option<LandClass>,
    alpine: impl Fn(i64, i64) -> f32,
) -> (Vec<[u8; 4]>, Vec<[u8; 4]>) {
    let n = cells as i64;
    let at = |c: i64, r: i64| {
        class(c, r)
            .unwrap_or_else(|| class(c.clamp(0, n - 1), r.clamp(0, n - 1)).unwrap_or_default())
    };
    let mut a = Vec::with_capacity((cells + 1).pow(2));
    let mut b = Vec::with_capacity((cells + 1).pow(2));
    for r in 0..=n {
        for c in 0..=n {
            let mut w = [0.0f32; GROUND_LAYERS];
            let high = alpine(c, r);
            for (dc, dr) in [(-1, -1), (0, -1), (-1, 0), (0, 0)] {
                let cl = at(c + dc, r + dr);
                let cw = alpine_weights(cl, mix[cl as usize], high);
                for i in 0..GROUND_LAYERS {
                    w[i] += cw[i] / 4.0;
                }
            }
            let q = |x: f32| (x * 255.0).round().clamp(0.0, 255.0) as u8;
            a.push([q(w[0]), q(w[1]), q(w[2]), q(w[3])]);
            b.push([q(w[4]), q(w[5]), q(w[6]), q(w[7])]);
        }
    }
    (a, b)
}

/// The far colour of every land class (sRGB): the class's material mix of
/// the materials' mean colours (`means`, linear RGB, by layer) times the
/// class tint (`tint`, the T3 hook, 1 = neutral).
pub fn class_palette(
    means: &[[f32; 3]; GROUND_LAYERS],
    mix: &ClassMix,
    tint: impl Fn(LandClass) -> [f32; 3],
) -> Vec<(LandClass, [f32; 3])> {
    LandClass::ALL
        .iter()
        .map(|&c| {
            let w = mix[c as usize];
            let t = tint(c);
            let shade = canopy_shade(w[FOREST_FLOOR]);
            let lin: [f32; 3] = std::array::from_fn(|ch| {
                (0..GROUND_LAYERS).map(|i| w[i] * means[i][ch]).sum::<f32>() * t[ch] * shade
            });
            (c, super::colour::srgb(lin))
        })
        .collect()
}
