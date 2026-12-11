//! Atmospheric fog (spec 4.6.4): the distant landscape fades into blue
//! with distance and the haze glows warmer towards the sun. The renderer
//! draws it as Bevy's `FogFalloff::Atmospheric`; here are its numbers: how
//! fast each colour is lost (extinction) and added (inscattering) by the
//! time of day and the weather, how far one sees and the glow around the
//! sun.

/// How the air hazes the view now. The rates are per colour channel (red,
/// green, blue), relative to Koschmieder's coefficient of the visibility:
/// 1 leaves 5 % of that channel's contrast at the visibility, 2 at half of
/// it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Haze {
    /// How fast the light of a distant thing is lost.
    pub extinction: [f32; 3],
    /// How fast the haze's own light is added in front of it.
    pub inscattering: [f32; 3],
    /// The extra light of the haze straight towards the sun (linear, in the
    /// fog's input units), falling off as cos^[`GLOW_EXPONENT`].
    pub glow: [f32; 3],
    /// The haze's colour against the sky's horizon colour (linear factors):
    /// orange at sunrise and sunset, a little bluer by day.
    pub tint: [f32; 3],
    /// How much of the haze's colour is the horizon as Bevy's atmosphere
    /// draws it (pale), where it draws the sky: by day only, and not under
    /// an overcast. The rest is the light model's horizon (blue at noon,
    /// orange at sunset, grey in rain, dark at night).
    pub horizon_share: f32,
}

/// How fast the glow falls off with the angle to the sun (cos^8: half at
/// 23°, a tenth at 41°).
pub const GLOW_EXPONENT: f32 = 8.0;

type Keys = [(f64, [f32; 3]); 4];

/// Extinction rates by sun elevation (°): night, dusk, golden hour, day.
const EXTINCTION: Keys = [
    (-10.0, [0.95, 1.00, 1.10]),
    (0.0, [0.75, 0.95, 1.15]),
    (8.0, [0.75, 0.95, 1.15]),
    (20.0, [0.85, 1.05, 1.35]),
];

/// Inscattering rates: by day blue is added first (the far hills turn
/// blue), at sunrise and sunset red (they turn orange).
const INSCATTERING: Keys = [
    (-10.0, [0.85, 1.00, 1.25]),
    (0.0, [1.30, 0.90, 0.65]),
    (8.0, [1.20, 0.92, 0.72]),
    (20.0, [0.65, 1.05, 1.90]),
];

/// The haze's tint by sun elevation (linear factors).
const TINT: Keys = [
    (-8.0, [1.00, 1.00, 1.00]),
    (0.0, [1.25, 0.92, 0.70]),
    (8.0, [1.18, 0.95, 0.76]),
    (20.0, [0.90, 0.99, 1.08]),
];

/// The most of the atmosphere's pale horizon in the haze's colour, reached
/// at [`HORIZON_SHARE_EL`].1 of sun elevation, none below .0.
const HORIZON_SHARE: f32 = 0.4;
const HORIZON_SHARE_EL: (f64, f64) = (6.0, 22.0);

/// The rates in grey weather (overcast, rain, snow): no colour of its own.
const GREY_RATE: f32 = 1.1;

/// The glow towards the sun by its elevation (°): none below the horizon,
/// orange when low, a faint warm white when high.
const GLOW: [(f64, [f32; 3]); 5] = [
    (-2.0, [0.0, 0.0, 0.0]),
    (1.0, [1.00, 0.38, 0.03]),
    (9.0, [0.85, 0.40, 0.07]),
    (20.0, [0.25, 0.17, 0.08]),
    (45.0, [0.14, 0.12, 0.08]),
];

fn keyed(keys: &[(f64, [f32; 3])], x: f64) -> [f32; 3] {
    if x <= keys[0].0 {
        return keys[0].1;
    }
    for w in keys.windows(2) {
        let ((x0, a), (x1, b)) = (w[0], w[1]);
        if x <= x1 {
            let t = ((x - x0) / (x1 - x0)) as f32;
            return std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
        }
    }
    keys[keys.len() - 1].1
}

/// The haze at a sun elevation (°) under a sky `grey` (0 clear … 1
/// overcast: the clouds' grey, also in rain and snow).
pub fn haze(sun_el_deg: f64, grey: f32) -> Haze {
    let g = grey.clamp(0.0, 1.0);
    let greyed = |c: [f32; 3]| c.map(|v| v + (GREY_RATE - v) * g);
    let (lo, hi) = HORIZON_SHARE_EL;
    let day = ((sun_el_deg - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
    Haze {
        extinction: greyed(keyed(&EXTINCTION, sun_el_deg)),
        inscattering: greyed(keyed(&INSCATTERING, sun_el_deg)),
        glow: keyed(&GLOW, sun_el_deg).map(|c| c * (1.0 - g)),
        tint: keyed(&TINT, sun_el_deg).map(|c| c + (1.0 - c) * g),
        horizon_share: HORIZON_SHARE * day * (1.0 - g),
    }
}

/// The visibility (m) up to which only [`NEAR_COLOUR`] of the haze's colour
/// is left, and from which it has all of it: where one does not see far (a
/// package's terrain ending a few kilometres away) a strong blue would dye
/// the trees beside the road.
pub const FULL_COLOUR_M: (f32, f32) = (6_000.0, 60_000.0);
/// The share of the difference between the channels left at a short
/// visibility.
pub const NEAR_COLOUR: f32 = 0.25;

impl Haze {
    /// The haze for a visibility of `visibility_m`: the channels' rates
    /// closer together where one does not see far ([`FULL_COLOUR_M`]).
    pub fn at_visibility(&self, visibility_m: f32) -> Haze {
        let (lo, hi) = FULL_COLOUR_M;
        let far = ((visibility_m - lo) / (hi - lo)).clamp(0.0, 1.0);
        let keep = NEAR_COLOUR + (1.0 - NEAR_COLOUR) * far;
        let near = |c: [f32; 3]| c.map(|v| 1.0 + (v - 1.0) * keep);
        Haze {
            extinction: near(self.extinction),
            inscattering: near(self.inscattering),
            ..*self
        }
    }
}

/// Where Bevy's atmosphere draws the sky it hazes the land itself (its
/// aerial perspective): in clear air the fog is only this share as dense,
/// so the view is not hazed twice.
pub const UNDER_ATMOSPHERE_SHARE: f32 = 0.65;
/// The weather's visibility (m) up to which the weather's haze, rain or fog
/// outweighs the atmosphere's (full density) and from which it is clear air
/// ([`UNDER_ATMOSPHERE_SHARE`]); linear between.
pub const WEATHER_TO_CLEAR_M: (f32, f32) = (10_000.0, 60_000.0);

/// Where the terrain or the render distance ends, the fog's visibility is
/// this times that distance: about 90 % hazed there, so no edge stands out,
/// without the near world drowning (this haze, unlike a linear fog, starts
/// at the camera).
pub const END_STRETCH: f32 = 1.4;
/// The least visibility (m) an end of the terrain brings it down to.
pub const END_FLOOR_M: f32 = 6_000.0;

/// How far one sees through the fog (m, 5 % contrast): the weather's
/// visibility (`None`: no weather, or the clear air left out), and not much
/// farther than `reach_m`, where the terrain or the render distance ends
/// ([`END_STRETCH`], [`END_FLOOR_M`]).
pub fn visibility_m(weather_vis_m: Option<f32>, reach_m: f32, under_atmosphere: bool) -> f32 {
    let air = weather_vis_m.map_or(f32::INFINITY, |v| {
        if !under_atmosphere {
            return v;
        }
        let (lo, hi) = WEATHER_TO_CLEAR_M;
        let clear = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        v / (1.0 + (UNDER_ATMOSPHERE_SHARE - 1.0) * clear)
    });
    air.min((reach_m * END_STRETCH).max(END_FLOOR_M)).max(10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blue_at_noon_orange_at_sunset_and_neutral_in_rain() {
        let noon = haze(50.0, 0.0);
        let [r, g, b] = noon.inscattering;
        assert!(b > g && g > r, "blue first: {noon:?}");
        for el in [0.0, 5.0] {
            let [r, g, b] = haze(el, 0.0).inscattering;
            assert!(r > g && g > b, "red first at {el}°");
        }
        assert!(noon.tint[2] > noon.tint[0], "bluer by day");
        let dusk = haze(2.0, 0.0);
        assert!(dusk.tint[0] > dusk.tint[2], "orange at sunset");
        assert_eq!(dusk.horizon_share, 0.0);
        assert!(noon.horizon_share > 0.0);
        let night = haze(-20.0, 0.0);
        assert_eq!(night.tint, [1.0; 3]);
        assert_eq!(night.horizon_share, 0.0);
        let rain = haze(50.0, 1.0);
        assert_eq!(rain.tint, [1.0; 3]);
        assert_eq!(rain.horizon_share, 0.0);
        assert_eq!(rain.inscattering, [GREY_RATE; 3]);
        assert_eq!(rain.extinction, [GREY_RATE; 3]);
        assert_eq!(rain.glow, [0.0; 3], "no sun glow under an overcast");
    }

    /// Regression (first pictures, Andorra and Malbun): near a package's
    /// end the trees beside the road turned blue.
    #[test]
    fn a_short_view_has_little_colour_of_its_own() {
        let noon = haze(50.0, 0.0);
        let near = noon.at_visibility(END_FLOOR_M);
        let spread = |h: &Haze| h.inscattering[2] - h.inscattering[0];
        assert!(spread(&near) < 0.3 * spread(&noon));
        assert_eq!(noon.at_visibility(150_000.0), noon);
    }

    #[test]
    fn the_haze_glows_towards_a_low_sun_and_not_at_night() {
        let low = haze(3.0, 0.0).glow;
        assert!(low[0] > low[1] && low[1] > low[2], "warm: {low:?}");
        assert!(low[0] > haze(50.0, 0.0).glow[0] * 3.0);
        for el in [-2.0, -20.0] {
            assert_eq!(haze(el, 0.0).glow, [0.0; 3], "{el}°");
        }
    }

    /// No jumps while the sun moves.
    #[test]
    fn the_haze_changes_smoothly_with_the_sun() {
        let mut last = haze(-20.0, 0.0);
        for i in -80..=360 {
            let now = haze(f64::from(i) * 0.25, 0.0);
            for c in 0..3 {
                assert!((now.inscattering[c] - last.inscattering[c]).abs() < 0.05);
                assert!((now.extinction[c] - last.extinction[c]).abs() < 0.05);
                assert!((now.glow[c] - last.glow[c]).abs() < 0.1);
            }
            last = now;
        }
    }

    #[test]
    fn the_weather_says_how_far_one_sees_up_to_the_terrains_end() {
        // The weather's visibility.
        assert_eq!(visibility_m(Some(4_000.0), 400_000.0, false), 4_000.0);
        assert_eq!(visibility_m(Some(150_000.0), 400_000.0, false), 150_000.0);
        // Not much beyond the terrain's end or the render distance, and a
        // near end never drowns the road.
        let end = 8_000.0 * END_STRETCH;
        assert_eq!(visibility_m(Some(150_000.0), 8_000.0, false), end);
        assert_eq!(visibility_m(Some(150_000.0), 8_000.0, true), end);
        assert_eq!(visibility_m(None, 30_000.0, true), 30_000.0 * END_STRETCH);
        assert_eq!(visibility_m(None, 1_800.0, true), END_FLOOR_M);
        // A dense fog is the weather's, whatever the floor.
        assert_eq!(visibility_m(Some(80.0), 1_800.0, true), 80.0);
        // Under the atmosphere the clear air is thinner (not hazed twice),
        // rain and fog as they are.
        assert_eq!(visibility_m(Some(4_000.0), 400_000.0, true), 4_000.0);
        let clear = visibility_m(Some(150_000.0), 400_000.0, true);
        assert!((clear - 150_000.0 / UNDER_ATMOSPHERE_SHARE).abs() < 1.0);
    }
}
