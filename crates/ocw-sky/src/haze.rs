//! Atmospheric fog (spec 4.6.4): the distant landscape fades into blue
//! with distance and the haze glows warmer towards the sun. The renderer
//! draws it as Bevy's `FogFalloff::Atmospheric`; here are its numbers: how
//! fast each colour is lost (extinction) and added (inscattering) by the
//! time of day and the weather, how far one sees, the glow around the sun
//! and how the haze goes away in very clear weather ([`air_falloff`]).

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

/// The weather's visibility (m) up to which the clear air hazes the view as
/// above (*clear*: 150 km) and from which the atmospheric fog is off (*very
/// clear*: 300 km). Between them the haze goes away with the logarithm of
/// the visibility, as the weather's transitions change it.
pub const VERY_CLEAR_M: (f32, f32) = (150_000.0, 280_000.0);
/// What is left in very clear weather, so the map's end is no hard cut: a
/// fade over this last share of the distance to it, nothing before.
pub const END_FADE_SHARE: f32 = 0.2;
/// The nearest the end of that fade comes (m): beside a package's border the
/// near and middle distance stay clear all the same.
pub const END_FADE_FLOOR_M: f32 = 10_000.0;
/// How much is hazed at the fade's end where the thinned haze hands over to
/// the straight fade: so little that the two curves look the same.
const HANDOVER: f32 = 0.15;
/// Koschmieder's constant: -ln of the 5 % contrast left at the visibility.
const KOSCHMIEDER: f32 = 2.995_732_3;

/// How very clear the weather is: 0 up to *clear*, 1 at *very clear*
/// ([`VERY_CLEAR_M`]); no weather, or its clear air left out: 0.
pub fn very_clear(weather_vis_m: Option<f32>) -> f32 {
    let (lo, hi) = VERY_CLEAR_M;
    weather_vis_m.map_or(0.0, |v| {
        ((v.max(1.0) / lo).ln() / (hi / lo).ln()).clamp(0.0, 1.0)
    })
}

/// The fog the renderer draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AirFalloff {
    /// The atmospheric haze, from the camera on.
    Haze { visibility_m: f32, haze: Haze },
    /// A straight fade, nothing before `start_m`, all fog from `end_m`.
    Fade { start_m: f32, end_m: f32 },
}

/// The fog now: the haze `haze` as far as [`visibility_m`] says, and in
/// very clear weather ([`very_clear`]) only a fade before the end of the
/// terrain or the render distance at `reach_m`.
///
/// The way there is continuous in the weather's visibility: in its first
/// half the haze thins out (its channels coming together) until only
/// [`HANDOVER`] of the end is hazed; that is as good as a straight line, so
/// in the second half a straight fade takes over and draws back to the last
/// [`END_FADE_SHARE`] of the way, growing there until it hides the end.
pub fn air_falloff(
    haze: &Haze,
    weather_vis_m: Option<f32>,
    reach_m: f32,
    under_atmosphere: bool,
) -> AirFalloff {
    let vis = visibility_m(weather_vis_m, reach_m, under_atmosphere);
    let haze = haze.at_visibility(vis);
    let clear = very_clear(weather_vis_m);
    if clear <= 0.0 {
        return AirFalloff::Haze {
            visibility_m: vis,
            haze,
        };
    }
    let end = reach_m.max(END_FADE_FLOOR_M);
    if clear < 0.5 {
        let t = 2.0 * clear;
        let thin = KOSCHMIEDER * end / -(1.0 - HANDOVER).ln();
        let density = 1.0 / vis + (1.0 / thin - 1.0 / vis) * t;
        let together = |c: [f32; 3]| c.map(|v| v + (1.0 - v) * t);
        AirFalloff::Haze {
            visibility_m: 1.0 / density,
            haze: Haze {
                extinction: together(haze.extinction),
                inscattering: together(haze.inscattering),
                ..haze
            },
        }
    } else {
        let u = (2.0 * clear - 1.0).min(1.0);
        let start_m = (1.0 - END_FADE_SHARE) * end * u;
        let at_end = HANDOVER + (1.0 - HANDOVER) * u * u;
        AirFalloff::Fade {
            start_m,
            end_m: start_m + (end - start_m) / at_end,
        }
    }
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

    /// How much of a thing `d` metres away is fog, per channel (the light it
    /// loses and the haze's light in front of it, as the shader adds them).
    fn hazed(f: &AirFalloff, d: f32) -> [f32; 6] {
        match f {
            AirFalloff::Haze { visibility_m, haze } => {
                let at = |rate: f32| 1.0 - (-KOSCHMIEDER * rate * d / visibility_m).exp();
                let [a, b, c] = haze.extinction.map(at);
                let [x, y, z] = haze.inscattering.map(at);
                [a, b, c, x, y, z]
            }
            AirFalloff::Fade { start_m, end_m } => {
                [((d - start_m) / (end_m - start_m)).clamp(0.0, 1.0); 6]
            }
        }
    }

    const REACHES: [f32; 6] = [1_800.0, 6_000.0, 14_000.0, 30_000.0, 120_000.0, 400_000.0];

    /// The user, 2026-12-11: "in very clear weather, the atmospheric fog
    /// should be almost off or entirely off" – also where the map ends near.
    #[test]
    fn very_clear_weather_has_no_haze_before_the_maps_end() {
        let noon = haze(50.0, 0.0);
        for reach in REACHES {
            for under in [false, true] {
                let f = air_falloff(&noon, Some(300_000.0), reach, under);
                let end = reach.max(END_FADE_FLOOR_M);
                for share in [0.01, 0.1, 0.25, 0.5, 0.75, 0.79] {
                    assert_eq!(hazed(&f, share * end), [0.0; 6], "{reach} {share}");
                }
                // The end itself is still hidden.
                assert!(hazed(&f, end)[0] > 0.99, "{reach}: {f:?}");
            }
        }
        // A short map: nothing within 8 km, where the haze of before took
        // most of the view.
        let v = visibility_m(Some(150_000.0), 1_800.0, true);
        let before = AirFalloff::Haze {
            visibility_m: v,
            haze: noon.at_visibility(v),
        };
        assert!(hazed(&before, 3_000.0)[4] > 0.7);
        let now = air_falloff(&noon, Some(300_000.0), 1_800.0, true);
        assert_eq!(hazed(&now, 7_900.0), [0.0; 6]);
    }

    /// *Clear* and everything below it look as approved.
    #[test]
    fn clear_weather_and_worse_are_unchanged() {
        let noon = haze(50.0, 0.0);
        for vis in [
            None,
            Some(80.0),
            Some(4_000.0),
            Some(80_000.0),
            Some(150_000.0),
        ] {
            for reach in REACHES {
                for under in [false, true] {
                    let v = visibility_m(vis, reach, under);
                    assert_eq!(
                        air_falloff(&noon, vis, reach, under),
                        AirFalloff::Haze {
                            visibility_m: v,
                            haze: noon.at_visibility(v)
                        },
                        "{vis:?} {reach}"
                    );
                }
            }
        }
    }

    /// No pop while the weather drifts or changes, and clearer air never
    /// hazes the near and middle distance more.
    #[test]
    fn the_haze_goes_away_smoothly_with_the_visibility() {
        for el in [50.0, 2.0] {
            let h = haze(el, 0.0);
            for reach in REACHES {
                for under in [false, true] {
                    let end = reach.max(END_FADE_FLOOR_M);
                    let at = |vis: f32| air_falloff(&h, Some(vis), reach, under);
                    let mut vis = 150_000.0_f32;
                    let mut last = at(vis);
                    while vis < 310_000.0 {
                        vis *= 1.001;
                        let now = at(vis);
                        for share in [0.02, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0] {
                            let (a, b) = (hazed(&last, share * end), hazed(&now, share * end));
                            for c in 0..6 {
                                assert!(
                                    (a[c] - b[c]).abs() < 0.03,
                                    "{vis} m, reach {reach}, {share}: {} to {}",
                                    a[c],
                                    b[c]
                                );
                                if share <= 0.5 {
                                    assert!(b[c] < a[c] + 0.005, "{vis} {reach} {share}");
                                }
                            }
                        }
                        last = now;
                    }
                }
            }
        }
    }
}
