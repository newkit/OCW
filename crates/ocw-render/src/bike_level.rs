//! The bikes' close level (the realism plan's bikes, stage BK1; spec 14
//! Phase 15, *Realistic bikes*): which bikes show it, and how it fades.
//!
//! A bike file holds three levels: the **close** one (`close_<node>`
//! meshes under the rig nodes: turned tyres and rims, laced spokes, cogs
//! with teeth), the **group** one (the near model every reader knows) and
//! the **far** one (`lod1`). The close level is for the few bikes a rider
//! can look at: the nearest within [`CLOSE_M`] of the camera, at most as
//! many as the quality level allows ([`cap`]: 8 on High, 4 on Medium, the
//! own bike alone on Low, on phones, on WebGL 2 and in headsets).
//!
//! Each such bike has a **limit** (m): nearer than it the close level
//! shows, farther the group level, cross-faded over ∓ [`CLOSE_FADE_M`]
//! with the dither the near and far models always used. A bike that may
//! show its close level has the limit [`CLOSE_M`] – it fades by its
//! distance, 10.5 – 13.5 m; one that loses its place (a nearer bike took
//! it) or gains one has its limit run through its own distance in
//! [`RANK_FADE_S`], which is the same fade.
//!
//! The rules here are pure; `crate::riders` applies them to the avatars.

use bevy::camera::visibility::VisibilityRange;
use bevy::prelude::*;

use crate::quality::{QualityLevel, QualityPreset};

/// Nearer than this (m from the camera) a bike shows its close level.
pub const CLOSE_M: f32 = 12.0;
/// Half the width of the cross-fade between the close and the group
/// level (m): 10.5 – 13.5 m.
pub const CLOSE_FADE_M: f32 = 1.5;
/// How long a bike takes to change its level when its rank changes (s).
pub const RANK_FADE_S: f32 = 0.4;
/// A bike that shows its close level counts as this much nearer when the
/// nearest are picked (m): two bikes side by side do not swap every frame.
pub const KEEP_M: f32 = 0.5;
/// The limits are applied in steps of this (m): few different ranges.
pub const LIMIT_STEP_M: f32 = 0.25;
/// With `riders.bike_level close` every bike shows its close level up to
/// here (m; below the switch to the far model).
pub const FORCED_CLOSE_M: f32 = 30.0;

/// Which level the bikes show (`riders.bike_level`): by the rules, or
/// one level for all (measuring, pictures).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BikeLevelMode {
    #[default]
    Auto,
    /// Every bike its close level (up to [`FORCED_CLOSE_M`]).
    Close,
    /// No bike its close level.
    Group,
    /// Every bike (and rider) the far model, at any distance.
    Far,
}

impl BikeLevelMode {
    pub const ALL: [(&'static str, BikeLevelMode); 4] = [
        ("auto", BikeLevelMode::Auto),
        ("close", BikeLevelMode::Close),
        ("group", BikeLevelMode::Group),
        ("far", BikeLevelMode::Far),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, m)| *m == self)
            .map_or("auto", |(n, _)| n)
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.iter().find(|(n, _)| *n == s).map(|(_, m)| *m)
    }
}

/// A cap on the bikes at the close level below the quality level's (the
/// measured cost decides it; `None`: the level's own).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CloseBikeCap(pub Option<usize>);

/// The bikes at the close level at most, the own bike among them: the
/// quality level's ([`QualityPreset::close_bikes`]); the own bike alone on
/// WebGL 2 and where the riders' memory is short (phones:
/// `RiderBudget::full` is set).
pub fn cap(preset: &QualityPreset, on_gl: bool, short_memory: bool) -> usize {
    if on_gl || short_memory {
        preset.close_bikes.min(1)
    } else {
        preset.close_bikes
    }
}

/// The quality levels' caps (the table of the spec).
pub fn cap_of(level: QualityLevel) -> usize {
    QualityPreset::of(level).close_bikes
}

/// A bike asking for the close level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    /// From the camera (m).
    pub distance: f32,
    /// The own bike: first, whatever its distance among the near ones.
    pub own: bool,
    /// It shows its close level now.
    pub has: bool,
}

/// Which of `bikes` show their close level: within the range, the own
/// bike first, then the nearest (those that have it [`KEEP_M`] ahead), at
/// most `cap`; in the `Close` mode all within [`FORCED_CLOSE_M`], in the
/// `Group` and `Far` modes none.
pub fn wanted(bikes: &[Candidate], cap: usize, mode: BikeLevelMode) -> Vec<bool> {
    let mut out = vec![false; bikes.len()];
    let (range, cap) = match mode {
        BikeLevelMode::Auto => (CLOSE_M + CLOSE_FADE_M, cap),
        BikeLevelMode::Close => (FORCED_CLOSE_M + CLOSE_FADE_M, usize::MAX),
        BikeLevelMode::Group | BikeLevelMode::Far => return out,
    };
    let mut order: Vec<usize> = (0..bikes.len())
        .filter(|i| bikes[*i].distance < range)
        .collect();
    let key = |i: &usize| {
        let b = &bikes[*i];
        (!b.own, b.distance - if b.has { KEEP_M } else { 0.0 })
    };
    order.sort_by(|a, b| {
        let (ka, kb) = (key(a), key(b));
        ka.0.cmp(&kb.0).then(ka.1.total_cmp(&kb.1))
    });
    for i in order.into_iter().take(cap) {
        out[i] = true;
    }
    out
}

/// The limit of a mode's bikes that may show the close level (m).
pub fn full_limit(mode: BikeLevelMode) -> f32 {
    match mode {
        BikeLevelMode::Close => FORCED_CLOSE_M,
        _ => CLOSE_M,
    }
}

/// A bike's limit `dt` s later (0: the group level alone): towards
/// `full` while it is `wanted`, else down through its own `distance` to
/// 0 – starting where the fade is seen, so a change of rank takes
/// [`RANK_FADE_S`] wherever the bike is.
pub fn step_limit(limit: f32, wanted: bool, distance: f32, full: f32, dt: f32) -> f32 {
    let step = 2.0 * CLOSE_FADE_M / RANK_FADE_S * dt.max(0.0);
    if wanted {
        let from = limit.max((distance - CLOSE_FADE_M).min(full));
        (from + step).min(full)
    } else {
        let to = limit.min(distance + CLOSE_FADE_M) - step;
        if to <= distance - CLOSE_FADE_M || to <= 0.0 {
            0.0
        } else {
            to
        }
    }
}

/// `limit` in the steps the ranges are made of (0: none).
pub fn quantised(limit: f32) -> u16 {
    (limit / LIMIT_STEP_M).round().clamp(0.0, 65_535.0) as u16
}

/// The close level's range for the limit step `q`: up to the limit.
pub fn close_range(q: u16) -> VisibilityRange {
    let l = f32::from(q) * LIMIT_STEP_M;
    VisibilityRange {
        start_margin: 0.0..0.0,
        end_margin: (l - CLOSE_FADE_M).max(0.0)..l + CLOSE_FADE_M,
        use_aabb: false,
    }
}

/// The range of the group meshes the close level replaces, for the limit
/// step `q`: from the limit to the switch to the far model (0: the near
/// model's own range).
pub fn group_range(q: u16) -> VisibilityRange {
    let near = crate::riders::near_range();
    if q == 0 {
        return near;
    }
    VisibilityRange {
        start_margin: close_range(q).end_margin,
        ..near
    }
}

/// Whether a bike at `distance` with `limit` casts its shadow with the
/// close level (else with the group level): exactly one of the two casts
/// (the shadow pass does not dither), switched in the middle of the fade
/// where both are in range – as the near and the far model do.
pub fn shadow_from_close(limit: f32, distance: f32) -> bool {
    limit > 0.0 && distance < limit
}

/// `riders.bike_level [auto|close|group|far]`.
pub(crate) fn register_commands(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.console_command(ConsoleCommand::new(
        Permission::Dev,
        clap::Command::new("riders.bike_level")
            .about("Which level of detail the bikes show: auto (the nearest their close level, spec 14 Phase 15), close (all, up to 30 m), group (none the close level) or far (all the far model); without an argument: the mode and how many bikes show the close level")
            .arg(
                clap::Arg::new("level")
                    .value_name("auto|close|group|far")
                    .value_parser(["auto", "close", "group", "far"]),
            )
            .arg(
                clap::Arg::new("cap")
                    .long("cap")
                    .value_name("BIKES|auto")
                    .help("The bikes at the close level at most (auto: the quality level's)"),
            ),
        |world, m| {
            let mut said = Vec::new();
            if let Some(v) = m.get_one::<String>("cap") {
                let cap = match v.as_str() {
                    "auto" => None,
                    n => Some(
                        n.parse::<usize>()
                            .map_err(|_| format!("`{v}`: a number of bikes or auto"))?,
                    ),
                };
                world.insert_resource(CloseBikeCap(cap));
                said.push(match cap {
                    Some(n) => format!("at most {n} bikes at the close level"),
                    None => "the quality level's cap".to_string(),
                });
            }
            if let Some(v) = m.get_one::<String>("level") {
                let mode = BikeLevelMode::parse(v).ok_or_else(|| format!("`{v}`"))?;
                world.insert_resource(mode);
                said.push(format!("bike level: {}", mode.name()));
            }
            if !said.is_empty() {
                return Ok(said.join("; "));
            }
            let mode = world
                .get_resource::<BikeLevelMode>()
                .copied()
                .unwrap_or_default();
            let shown = crate::riders::close_bikes_shown(world);
            Ok(format!(
                "bike level: {} ({shown} bikes show the close level)",
                mode.name()
            ))
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(distance: f32, own: bool, has: bool) -> Candidate {
        Candidate { distance, own, has }
    }

    /// The caps (8 on High, 4 on Medium, the own bike alone on Low, in
    /// headsets, on WebGL 2 and on phones).
    #[test]
    fn the_cap_follows_the_quality_level() {
        assert_eq!(cap_of(QualityLevel::High), 8);
        assert_eq!(cap_of(QualityLevel::Medium), 4);
        for l in [
            QualityLevel::Low,
            QualityLevel::Vr,
            QualityLevel::Quest1,
            QualityLevel::Headset,
        ] {
            assert_eq!(cap_of(l), 1, "{l:?}");
        }
        let high = QualityPreset::of(QualityLevel::High);
        assert_eq!(cap(&high, false, false), 8);
        assert_eq!(cap(&high, true, false), 1, "WebGL 2");
        assert_eq!(cap(&high, false, true), 1, "phones");
    }

    /// The nearest within 12 m (to the end of the fade), the own bike
    /// first, at most the cap; one that has the level keeps it against a
    /// bike beside it.
    #[test]
    fn the_nearest_bikes_show_the_close_level() {
        let bikes = [
            c(3.0, false, false),
            c(9.0, true, false),
            c(5.0, false, false),
            c(13.0, false, false),
            c(14.0, false, false),
            c(40.0, false, false),
        ];
        assert_eq!(
            wanted(&bikes, 8, BikeLevelMode::Auto),
            [true, true, true, true, false, false]
        );
        // Two places: the own bike and the nearest other.
        assert_eq!(
            wanted(&bikes, 2, BikeLevelMode::Auto),
            [true, true, false, false, false, false]
        );
        // The own bike alone – but not from far away (a free camera).
        assert_eq!(
            wanted(&bikes, 1, BikeLevelMode::Auto),
            [false, true, false, false, false, false]
        );
        assert_eq!(
            wanted(&[c(20.0, true, false)], 1, BikeLevelMode::Auto),
            [false]
        );
        // Side by side: the one that has it keeps it.
        let pair = [c(5.0, false, false), c(5.3, false, true)];
        assert_eq!(wanted(&pair, 1, BikeLevelMode::Auto), [false, true]);
        let pair = [c(5.0, false, false), c(5.6, false, true)];
        assert_eq!(wanted(&pair, 1, BikeLevelMode::Auto), [true, false]);
        // The modes.
        assert_eq!(
            wanted(&bikes, 1, BikeLevelMode::Close),
            [true, true, true, true, true, false]
        );
        assert!(wanted(&bikes, 8, BikeLevelMode::Group).iter().all(|w| !w));
        assert!(wanted(&bikes, 8, BikeLevelMode::Far).iter().all(|w| !w));
    }

    /// A bike that may show the level has the limit 12 m: it fades by its
    /// distance over 10.5 – 13.5 m. A change of rank runs the limit
    /// through the bike's own distance in 0.4 s, wherever it is.
    #[test]
    fn the_limit_fades_by_distance_and_by_rank() {
        // Wanted and near: the limit starts where the bike is seen and
        // ends at 12 m.
        let mut l = 0.0;
        let mut steps = 0;
        while l < CLOSE_M {
            let next = step_limit(l, true, 5.0, CLOSE_M, 0.02);
            assert!(next > l);
            if next > 5.0 - CLOSE_FADE_M && l < 5.0 + CLOSE_FADE_M {
                steps += 1;
            }
            l = next;
        }
        assert_eq!(l, CLOSE_M);
        // 0.4 s at 50 frames a second through the bike's fade band.
        assert!((19..=21).contains(&steps), "{steps}");
        // Losing the place: down through the distance, then gone.
        let mut l = CLOSE_M;
        let mut steps = 0;
        while l > 0.0 {
            l = step_limit(l, false, 5.0, CLOSE_M, 0.02);
            steps += 1;
            assert!(l == 0.0 || l > 5.0 - CLOSE_FADE_M);
        }
        assert!((19..=21).contains(&steps), "{steps}");
        // Riding away: beyond the fade the level is gone at once.
        assert_eq!(step_limit(CLOSE_M, false, 14.0, CLOSE_M, 0.02), 0.0);
        // Riding up: the limit is 12 m while the bike is still outside.
        assert_eq!(step_limit(0.0, true, 13.4, CLOSE_M, 0.02), CLOSE_M);
    }

    /// The two levels cross-fade over the same band, the group level
    /// ends where the near model always did; without a limit the group
    /// meshes have the near model's range.
    #[test]
    fn close_and_group_meet_in_one_fade() {
        let q = quantised(CLOSE_M);
        assert_eq!(close_range(q).end_margin, 10.5..13.5);
        assert_eq!(group_range(q).start_margin, 10.5..13.5);
        assert_eq!(
            group_range(q).end_margin,
            crate::riders::near_range().end_margin
        );
        assert!(group_range(0) == crate::riders::near_range());
        assert_eq!(quantised(0.0), 0);
        assert_eq!(quantised(0.1), 0);
        assert!(quantised(0.2) > 0);
        // One caster: the close level inside the limit, the group level
        // beyond it and without one.
        assert!(shadow_from_close(12.0, 5.0));
        assert!(!shadow_from_close(12.0, 12.5));
        assert!(!shadow_from_close(0.0, 0.0));
    }

    #[test]
    fn the_modes_have_names() {
        for (n, m) in BikeLevelMode::ALL {
            assert_eq!(BikeLevelMode::parse(n), Some(m));
            assert_eq!(m.name(), n);
        }
        assert_eq!(BikeLevelMode::parse("near"), None);
        assert_eq!(full_limit(BikeLevelMode::Close), FORCED_CLOSE_M);
        assert_eq!(full_limit(BikeLevelMode::Auto), CLOSE_M);
    }
}
