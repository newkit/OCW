//! The console command `weather` (spec §14 Phase 9, S4; extended by the
//! weather machine of S5: presets with field changes, a random weather
//! from a seed, fixing a simulated weather): parsing and applying field
//! changes, pure so the desktop and the browser app share it and the tests
//! run it. The menu *World → Weather* sends the same lines.

use crate::ground::Ground;
use crate::presets::{PRESETS, preset};
use crate::real::{Choice, days};
use crate::state::{CloudType, Precip, WeatherState};

/// The days of `weather day`, one per line.
pub fn days_list() -> String {
    days::DAYS
        .iter()
        .map(|d| {
            let when = if d.date.is_empty() {
                "now".to_owned()
            } else {
                format!("{} {}", d.date, d.time)
            };
            format!("{:<10} {:<20} {when:<17} {}", d.id, d.title, d.about)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Usage of `weather`.
pub const USAGE: &str = "\
weather                      the weather now (weather.status: everything)
weather list                 the presets (weather.list: with the fields)
weather PRESET [in T]        a preset at once, or as a transition over T (90, 30s, 5m)
weather PRESET FIELD=VALUE... [in T]  a preset with some fields changed
weather random [SEED] [in T] a random weather (the same seed, the same weather)
weather auto [SEED]          the weather simulation (fronts, showers) from now
weather fixed                stop the simulation: keep the weather it is heading to
weather FIELD=VALUE... [in T] change fields: clouds=0-1 type=cumulus|stratus|cirrus|cb
                             base=M rain|drizzle|snow|sleet|hail=MM_H precip=none
                             fog=M (10-400000) wind=M_S gust=M_S dir=DEG|SW temp=C
                             humidity=0-1 pressure=HPA lightning=PER_MIN
                             ground: wet=0-1 puddles=0-1 snowcover=0-1
weather strike [DIST_M [BEARING]] a lightning strike now (test)
weather real [SOURCE] [in T] real weather at your place and the clock's time; SOURCE:
                             automatic (default), meteoswiss, dwd, metno, open-meteo
weather day NAME|DATE [TIME] ride a day: the time machine goes there, the weather is real
                             (history from ERA5), e.g. weather day lothar, weather day 1999-12-26 12:00
weather.provider [SOURCE]    the real weather's data source; weather.days: the days
weather physics [on|off]     whether the weather affects the physics: wind, air density,
                             wet roads (on in solo and free ride; events: the organizer)
Who may change it: you (solo), the host (shared ride), nobody (an organizer's event).";

/// One field change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Field {
    Clouds(f32),
    Type(CloudType),
    Base(f32),
    Precip(Precip, f32),
    Fog(f32),
    Wind(f32),
    Gust(f32),
    Dir(f32),
    Temp(f32),
    Humidity(f32),
    Pressure(f32),
    Lightning(f32),
}

/// Ground overrides (factors 0–1).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GroundChange {
    pub wetness: Option<f32>,
    pub puddles: Option<f32>,
    pub snow_cover: Option<f32>,
}

impl GroundChange {
    pub fn is_empty(&self) -> bool {
        self.wetness.is_none() && self.puddles.is_none() && self.snow_cover.is_none()
    }

    /// `g` with the overrides.
    pub fn apply(&self, g: Ground) -> Ground {
        Ground::with_factors(
            self.wetness.unwrap_or(g.wetness()),
            self.puddles.unwrap_or(g.puddles()),
            self.snow_cover.unwrap_or(g.snow_cover()),
        )
    }
}

/// What `weather …` asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum WeatherCommand {
    Show,
    List,
    Preset {
        name: String,
        state: WeatherState,
        transition_s: f64,
    },
    Set {
        fields: Vec<Field>,
        ground: GroundChange,
        transition_s: f64,
    },
    Simulate {
        seed: Option<u64>,
    },
    /// A random weather from a seed ([`crate::machine::random`]; no seed:
    /// the client picks one).
    Random {
        seed: Option<u64>,
        transition_s: f64,
    },
    /// Stop the simulation, keeping the weather it is heading to.
    Fixed,
    /// Real weather from the providers (S7), from the given data source
    /// (`None`: the session's / the machine's).
    Real {
        choice: Option<Choice>,
        transition_s: f64,
    },
    /// Ride a day (S7): these console lines (the time machine, then real
    /// weather) – the app runs them.
    Day {
        title: String,
        lines: Vec<String>,
    },
    Strike {
        distance_m: f32,
        bearing_deg: Option<f32>,
    },
    /// The session's *weather affects physics* switch (S6, Q4; `None`:
    /// show it).
    Physics(Option<bool>),
}

/// "90", "30s", "5m", "1h" → seconds.
pub fn parse_duration(s: &str) -> Result<f64, String> {
    let (num, unit) = match s.char_indices().find(|(_, c)| c.is_ascii_alphabetic()) {
        Some((i, _)) => (&s[..i], &s[i..]),
        None => (s, "s"),
    };
    let v: f64 = num.parse().map_err(|_| format!("not a duration: {s}"))?;
    let k = match unit {
        "s" => 1.0,
        "m" | "min" => 60.0,
        "h" => 3600.0,
        _ => return Err(format!("not a duration: {s} (90, 30s, 5m, 1h)")),
    };
    if !(v >= 0.0 && v.is_finite()) {
        return Err(format!("not a duration: {s}"));
    }
    Ok(v * k)
}

fn number(key: &str, v: &str) -> Result<f32, String> {
    let v = v.trim_end_matches('%');
    v.parse::<f32>()
        .ok()
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("{key}: not a number: {v}"))
}

/// A share: 0–1, or a percentage (`80%`, or anything above 1).
fn share(key: &str, v: &str) -> Result<f32, String> {
    let x = number(key, v)?;
    let x = if v.ends_with('%') || x > 1.0 {
        x / 100.0
    } else {
        x
    };
    if (0.0..=1.0).contains(&x) {
        Ok(x)
    } else {
        Err(format!("{key}: 0-1 or 0-100 %"))
    }
}

fn direction(v: &str) -> Result<f32, String> {
    const POINTS: [&str; 16] = [
        "n", "nne", "ne", "ene", "e", "ese", "se", "sse", "s", "ssw", "sw", "wsw", "w", "wnw",
        "nw", "nnw",
    ];
    if let Some(i) = POINTS.iter().position(|p| *p == v.to_ascii_lowercase()) {
        return Ok(i as f32 * 22.5);
    }
    number("dir", v).map(|d| d.rem_euclid(360.0))
}

/// Parses the arguments of `weather`.
pub fn parse(args: &[&str]) -> Result<WeatherCommand, String> {
    let (args, transition_s) = match args {
        [rest @ .., "in", t] => (rest, parse_duration(t)?),
        _ => (args, 0.0),
    };
    match args {
        [] if transition_s == 0.0 => Ok(WeatherCommand::Show),
        [] => Err("weather in T: which weather?".into()),
        ["list"] => Ok(WeatherCommand::List),
        ["auto" | "simulate"] => Ok(WeatherCommand::Simulate { seed: None }),
        ["auto" | "simulate", seed] => Ok(WeatherCommand::Simulate {
            seed: Some(seed.parse().map_err(|_| format!("not a seed: {seed}"))?),
        }),
        ["fixed" | "fix"] => Ok(WeatherCommand::Fixed),
        ["physics"] => Ok(WeatherCommand::Physics(None)),
        ["physics", v] => Ok(WeatherCommand::Physics(Some(match *v {
            "on" | "true" | "1" => true,
            "off" | "false" | "0" => false,
            _ => return Err(format!("weather physics on|off, not {v}")),
        }))),
        ["real"] => Ok(WeatherCommand::Real {
            choice: None,
            transition_s,
        }),
        ["real", source] => Ok(WeatherCommand::Real {
            choice: Some(Choice::parse(source).ok_or_else(|| {
                format!(
                    "unknown data source {source:?}; one of: {}",
                    Choice::ALL.map(|c| c.id()).join(", ")
                )
            })?),
            transition_s,
        }),
        ["day"] => Err(format!(
            "weather day NAME or DATE [TIME]; the days:\n{}",
            days_list()
        )),
        ["day", rest @ ..] => {
            let (title, lines) = match rest {
                [id] if days::day(id).is_some() => {
                    let d = days::day(id).expect("checked");
                    (d.title.to_owned(), days::lines(d))
                }
                [date] | [date, _] => {
                    let time = rest.get(1).copied().unwrap_or("12:00");
                    let (date, time) = days::check(date, time)?;
                    let title = format!("{date} {time}");
                    let lines = vec![format!("time {date} {time}"), "weather real".into()];
                    (title, lines)
                }
                _ => return Err("weather day NAME or DATE [TIME]".into()),
            };
            Ok(WeatherCommand::Day { title, lines })
        }
        ["random"] => Ok(WeatherCommand::Random {
            seed: None,
            transition_s,
        }),
        ["random", seed] => Ok(WeatherCommand::Random {
            seed: Some(seed.parse().map_err(|_| format!("not a seed: {seed}"))?),
            transition_s,
        }),
        ["strike", rest @ ..] => {
            let distance_m = match rest.first() {
                Some(d) => number("distance", d)?,
                None => 1500.0,
            };
            let bearing_deg = rest.get(1).map(|b| direction(b)).transpose()?;
            Ok(WeatherCommand::Strike {
                distance_m,
                bearing_deg,
            })
        }
        [name, fields @ ..] if !name.contains('=') => {
            let state = preset(name).ok_or_else(|| {
                let names: Vec<&str> = PRESETS.iter().map(|p| p.0).collect();
                format!("unknown weather {name:?}; presets: {}", names.join(", "))
            })?;
            // A preset with some fields changed ("rain temp=5").
            let state = match fields {
                [] => state,
                _ => match parse(fields)? {
                    WeatherCommand::Set { fields, ground, .. } if ground.is_empty() => {
                        apply(&fields, state)
                    }
                    _ => {
                        return Err(format!(
                            "{name} FIELD=VALUE...: fields of the weather (not the ground)"
                        ));
                    }
                },
            };
            Ok(WeatherCommand::Preset {
                name: (*name).to_owned(),
                state,
                transition_s,
            })
        }
        fields => {
            let mut out = Vec::new();
            let mut ground = GroundChange::default();
            for f in fields {
                let Some((k, v)) = f.split_once('=') else {
                    return Err(format!(
                        "{f}: FIELD=VALUE expected (weather list: the presets)"
                    ));
                };
                let k = k.to_ascii_lowercase();
                let field = match k.as_str() {
                    "clouds" | "cover" => Field::Clouds(share(&k, v)?),
                    "type" => {
                        Field::Type(CloudType::parse(v).ok_or_else(|| {
                            format!("type: cumulus, stratus, cirrus or cb, not {v}")
                        })?)
                    }
                    "base" => Field::Base(number(&k, v)?),
                    "precip" if v == "none" => Field::Precip(Precip::None, 0.0),
                    "rain" | "drizzle" | "snow" | "sleet" | "hail" => {
                        Field::Precip(Precip::parse(&k).expect("listed"), number(&k, v)?.max(0.0))
                    }
                    "fog" | "visibility" | "vis" => Field::Fog(number(&k, v)?),
                    "wind" => Field::Wind(number(&k, v)?.max(0.0)),
                    "gust" | "gusts" => Field::Gust(number(&k, v)?.max(0.0)),
                    "dir" | "from" => Field::Dir(direction(v)?),
                    "temp" | "temperature" => Field::Temp(number(&k, v)?),
                    "humidity" => Field::Humidity(share(&k, v)?),
                    "pressure" => Field::Pressure(number(&k, v)?),
                    "lightning" => Field::Lightning(number(&k, v)?.max(0.0)),
                    "wet" | "wetness" => {
                        ground.wetness = Some(share(&k, v)?);
                        continue;
                    }
                    "puddles" => {
                        ground.puddles = Some(share(&k, v)?);
                        continue;
                    }
                    "snowcover" | "snow_cover" => {
                        ground.snow_cover = Some(share(&k, v)?);
                        continue;
                    }
                    _ => return Err(format!("unknown field {k:?}\n{USAGE}")),
                };
                out.push(field);
            }
            Ok(WeatherCommand::Set {
                fields: out,
                ground,
                transition_s,
            })
        }
    }
}

/// `base` with the field changes.
pub fn apply(fields: &[Field], base: WeatherState) -> WeatherState {
    let mut w = base;
    for f in fields {
        match *f {
            Field::Clouds(v) => w.cloud_cover = v,
            Field::Type(t) => w.cloud_type = t,
            Field::Base(m) => w.cloud_base_m = m,
            Field::Precip(p, mm) => {
                w.precip = if mm > 0.0 { p } else { Precip::None };
                w.precip_mm_h = mm;
            }
            Field::Fog(v) => w.fog_visibility_m = v,
            Field::Wind(v) => {
                w.wind_mps = v;
                w.gust_mps = w.gust_mps.max(v);
            }
            Field::Gust(v) => w.gust_mps = v.max(w.wind_mps),
            Field::Dir(d) => w.wind_from_deg = d,
            Field::Temp(c) => w.temperature_c = c,
            Field::Humidity(h) => w.humidity = h,
            Field::Pressure(p) => w.pressure_hpa = p,
            Field::Lightning(l) => w.lightning_per_min = l,
        }
    }
    w.clamped()
}

/// The presets, one per line, for `weather list`.
pub fn list() -> String {
    PRESETS
        .iter()
        .map(|(n, about)| format!("{n:<13} {about}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The field words of `weather FIELD=VALUE` for Tab completion (the
/// values only where the set is known).
const FIELD_WORDS: &[&str] = &[
    "clouds=",
    "type=",
    "type=cumulus",
    "type=stratus",
    "type=cirrus",
    "type=cb",
    "base=",
    "precip=none",
    "rain=",
    "drizzle=",
    "snow=",
    "sleet=",
    "hail=",
    "fog=",
    "wind=",
    "gust=",
    "dir=",
    "temp=",
    "humidity=",
    "pressure=",
    "lightning=",
    "wet=",
    "puddles=",
    "snowcover=",
];

/// What the next word of `weather` can be after the words `before` (the
/// console's Tab completion, spec §2.9): the presets, the subcommands and
/// the fields first; a data source after `real`, a day after `day`, on /
/// off after `physics`; more fields (and `in`) after a preset or a field.
pub fn completions(before: &[&str]) -> Vec<String> {
    let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    // `in T` ends the line.
    if before.contains(&"in") {
        return Vec::new();
    }
    match before {
        [] => {
            let mut out: Vec<String> = PRESETS.iter().map(|p| p.0.to_owned()).collect();
            out.extend(words(&[
                "list", "random", "auto", "fixed", "real", "day", "strike", "physics", "in",
            ]));
            out.extend(words(FIELD_WORDS));
            out
        }
        ["real"] => {
            let mut out: Vec<String> = Choice::ALL.iter().map(|c| c.id().to_owned()).collect();
            out.push("in".into());
            out
        }
        ["day"] => days::DAYS.iter().map(|d| d.id.to_owned()).collect(),
        ["physics"] => words(&["on", "off"]),
        [
            "list" | "auto" | "simulate" | "fixed" | "fix" | "physics" | "day" | "strike",
            ..,
        ] => Vec::new(),
        ["random", ..] | ["real", _] => words(&["in"]),
        [first, ..] if preset(first).is_some() || first.contains('=') => {
            let mut out = words(FIELD_WORDS);
            out.push("in".into());
            out
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    /// Tab completion's words (spec 3.40) are the parser's: each one, with
    /// a value where it needs one, parses.
    #[test]
    fn completions_parse() {
        let first = super::completions(&[]);
        assert!(first.iter().any(|w| w == "rain") && first.iter().any(|w| w == "clouds="));
        for w in &first {
            let line = match w.as_str() {
                "in" => continue,
                "type=" => "type=cumulus".into(),
                w if w.ends_with('=') => format!("{w}1"),
                "day" => "day lothar".into(),
                w => w.to_owned(),
            };
            let words: Vec<&str> = line.split(' ').collect();
            assert!(super::parse(&words).is_ok(), "{line}");
        }
        for w in super::completions(&["real"]) {
            if w != "in" {
                assert!(super::parse(&["real", &w]).is_ok(), "{w}");
            }
        }
        for w in super::completions(&["day"]) {
            assert!(super::parse(&["day", &w]).is_ok(), "{w}");
        }
        assert_eq!(super::completions(&["physics"]), ["on", "off"]);
        assert!(super::completions(&["rain"]).iter().any(|w| w == "temp="));
        assert!(super::completions(&["rain", "in"]).is_empty());
        assert!(super::completions(&["list"]).is_empty());
    }

    use super::*;

    /// `weather physics on|off` (spec §14 Phase 9, S6).
    #[test]
    fn the_physics_switch() {
        assert_eq!(parse(&["physics"]), Ok(WeatherCommand::Physics(None)));
        assert_eq!(
            parse(&["physics", "on"]),
            Ok(WeatherCommand::Physics(Some(true)))
        );
        assert_eq!(
            parse(&["physics", "off"]),
            Ok(WeatherCommand::Physics(Some(false)))
        );
        assert!(parse(&["physics", "maybe"]).is_err());
        assert!(USAGE.contains("weather physics"));
    }

    /// Spec 4.7.4 Q13 (b): `weather very-clear` is a preset; `fog=` takes
    /// the clear air up to 400 km, and an older line's 40 km stays 40 km.
    #[test]
    fn very_clear_and_far_clear_air_from_the_console() {
        let WeatherCommand::Preset { name, state, .. } = parse(&["very-clear"]).unwrap() else {
            panic!()
        };
        assert_eq!(name, "very-clear");
        assert_eq!(state.fog_visibility_m, 300_000.0);
        let WeatherCommand::Set { fields, .. } = parse(&["fog=250000"]).unwrap() else {
            panic!()
        };
        assert_eq!(
            apply(&fields, WeatherState::default())
                .clamped()
                .fog_visibility_m,
            250_000.0
        );
        let WeatherCommand::Set { fields, .. } = parse(&["fog=40000"]).unwrap() else {
            panic!()
        };
        assert_eq!(
            apply(&fields, WeatherState::default())
                .clamped()
                .fog_visibility_m,
            40_000.0
        );
        assert!(list().contains("very-clear"));
    }

    #[test]
    fn presets_transitions_and_simulation() {
        assert_eq!(parse(&[]).unwrap(), WeatherCommand::Show);
        assert_eq!(parse(&["list"]).unwrap(), WeatherCommand::List);
        let WeatherCommand::Preset {
            name,
            state,
            transition_s,
        } = parse(&["thunderstorm", "in", "2m"]).unwrap()
        else {
            panic!()
        };
        assert_eq!((name.as_str(), transition_s), ("thunderstorm", 120.0));
        assert_eq!(state, preset("thunderstorm").unwrap());
        assert!(matches!(
            parse(&["fog"]).unwrap(),
            WeatherCommand::Preset {
                transition_s: 0.0,
                ..
            }
        ));
        assert!(parse(&["tornado"]).unwrap_err().contains("presets: clear"));
        assert_eq!(
            parse(&["auto", "7"]).unwrap(),
            WeatherCommand::Simulate { seed: Some(7) }
        );
        assert_eq!(
            parse(&["auto"]).unwrap(),
            WeatherCommand::Simulate { seed: None }
        );
        assert_eq!(
            parse(&["strike", "800", "SW"]).unwrap(),
            WeatherCommand::Strike {
                distance_m: 800.0,
                bearing_deg: Some(225.0)
            }
        );
        assert!(parse(&["in", "5"]).is_err());
        // S5: a preset with fields, a random weather, fixing the simulation.
        let WeatherCommand::Preset { state, .. } =
            parse(&["rain", "temp=5", "wind=12", "in", "1m"]).unwrap()
        else {
            panic!()
        };
        assert_eq!((state.temperature_c, state.wind_mps), (5.0, 12.0));
        assert_eq!(state.precip, Precip::Rain);
        assert!(parse(&["rain", "wet=1"]).is_err(), "the ground is separate");
        assert!(parse(&["rain", "colour=blue"]).is_err());
        assert_eq!(
            parse(&["random", "42", "in", "5m"]).unwrap(),
            WeatherCommand::Random {
                seed: Some(42),
                transition_s: 300.0
            }
        );
        assert_eq!(
            parse(&["random"]).unwrap(),
            WeatherCommand::Random {
                seed: None,
                transition_s: 0.0
            }
        );
        assert!(parse(&["random", "x"]).is_err());
        assert_eq!(parse(&["fixed"]).unwrap(), WeatherCommand::Fixed);
        // Real weather (S7), with a data source; ride a day.
        assert_eq!(
            parse(&["real"]).unwrap(),
            WeatherCommand::Real {
                choice: None,
                transition_s: 0.0
            }
        );
        assert_eq!(
            parse(&["real", "MeteoSwiss", "in", "30"]).unwrap(),
            WeatherCommand::Real {
                choice: Some(Choice::Only(crate::real::Provider::MeteoSwiss)),
                transition_s: 30.0
            }
        );
        assert!(parse(&["real", "bbc"]).unwrap_err().contains("open-meteo"));
        assert_eq!(
            parse(&["day", "lothar"]).unwrap(),
            WeatherCommand::Day {
                title: "Storm Lothar".into(),
                lines: vec!["time 1999-12-26 12:00".into(), "weather real".into()]
            }
        );
        let WeatherCommand::Day { lines, .. } = parse(&["day", "2003-8-8", "15:30"]).unwrap()
        else {
            panic!()
        };
        assert_eq!(lines[0], "time 2003-08-08 15:30");
        let WeatherCommand::Day { lines, .. } = parse(&["day", "2010-02-01"]).unwrap() else {
            panic!()
        };
        assert_eq!(lines[0], "time 2010-02-01 12:00");
        assert!(parse(&["day"]).unwrap_err().contains("lothar"));
        assert!(parse(&["day", "someday"]).is_err());
        assert!(days_list().lines().count() >= 5);
        assert_eq!(parse_duration("90").unwrap(), 90.0);
        assert_eq!(parse_duration("1h").unwrap(), 3600.0);
        assert!(parse_duration("5 parsecs").is_err());
        assert!(list().lines().count() == PRESETS.len());
    }

    #[test]
    fn fields_change_the_state_and_the_ground() {
        let WeatherCommand::Set {
            fields,
            ground,
            transition_s,
        } = parse(&[
            "rain=6",
            "wind=12",
            "dir=sw",
            "clouds=90%",
            "wet=1",
            "in",
            "30s",
        ])
        .unwrap()
        else {
            panic!()
        };
        assert_eq!(transition_s, 30.0);
        assert_eq!(ground.wetness, Some(1.0));
        let w = apply(&fields, WeatherState::default());
        assert_eq!((w.precip, w.precip_mm_h), (Precip::Rain, 6.0));
        assert_eq!((w.wind_mps, w.wind_from_deg), (12.0, 225.0));
        assert!(w.gust_mps >= 12.0, "gusts at least the wind");
        assert!((w.cloud_cover - 0.9).abs() < 1e-6);
        // Stopping the precipitation.
        let WeatherCommand::Set { fields, .. } = parse(&["rain=0"]).unwrap() else {
            panic!()
        };
        assert_eq!(apply(&fields, w).precip, Precip::None);
        let WeatherCommand::Set { fields, .. } = parse(&["precip=none", "type=cb"]).unwrap() else {
            panic!()
        };
        let w2 = apply(&fields, w);
        assert!(!w2.precipitating() && w2.cloud_type == CloudType::Cumulonimbus);
        assert!(parse(&["clouds=170"]).unwrap_err().contains("0-1"));
        assert!(
            parse(&["colour=blue"])
                .unwrap_err()
                .contains("unknown field")
        );
        assert!(parse(&["wind=fast"]).is_err());
        let g = GroundChange {
            snow_cover: Some(1.0),
            ..Default::default()
        };
        assert!(!g.is_empty());
        assert_eq!(g.apply(Ground::default()).snow_cover(), 1.0);
        assert!(GroundChange::default().is_empty());
    }
}
