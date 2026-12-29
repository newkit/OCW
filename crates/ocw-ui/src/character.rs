//! The `character` console command of both apps (spec §2.6, §14 Phase 4,
//! 4C and 4N; B6: one definition, the apps apply it – the desktop saves
//! the rider profile and sends the look, the browser's anonymous rider
//! gets the locked mirror's answer, Phase 10 Q5). The choices of the
//! workshop's page *You* (`crate::workshop::order`) are lines of it.
//!
//! Every shape can be chosen whatever weight and height say (4N Q23);
//! `--match-weight` takes the shape they propose. Looks only, never
//! physics.

use bevy::prelude::*;
use clap::{Arg, ArgAction, ArgMatches, Command};
use ocw_core::character::{self as ch, Age, BEARDS, GLASSES, MOUSTACHES, SKIN_TONES};
use ocw_core::{BaseBody, BodyShape, Character, Rgb};

fn index_arg(name: &'static str, n: usize) -> Arg {
    Arg::new(name)
        .long(name)
        .value_name("N")
        .value_parser(clap::value_parser!(u8).range(1..=n as i64))
        .help(format!("1 … {n}"))
}

/// A colour `#RRGGBB` or a name of the natural hair palette ("blond").
fn hair_colour(s: &str) -> Result<Rgb, String> {
    Rgb::parse(s)
        .or_else(|| {
            ch::HAIR_PALETTE
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(s.trim()))
                .map(|(_, c)| *c)
        })
        .ok_or_else(|| format!("{s:?} is not a colour #RRGGBB or a hair colour"))
}

/// The command's definition (the same in both apps).
pub fn command() -> Command {
    Command::new("character")
        .about("The rider's character: free choices, never physics (no options: the current one)")
        .arg(
            Arg::new("seeded")
                .long("seeded")
                .value_name("N")
                .value_parser(clap::value_parser!(u32))
                .help(
                    "The N-th show rider's seeded look (body, face, hair, make-up; by pairs \
                     every other one female, 4S F5); the other options apply on top",
                ),
        )
        .arg(
            Arg::new("body")
                .long("body")
                .value_name("a|b|b-athletic|b-curvy|c")
                .value_parser(|s: &str| {
                    BaseBody::parse(s)
                        .ok_or_else(|| format!("{s:?}: body a, b, b-athletic, b-curvy or c"))
                })
                .help(
                    "Base body: a (broader shoulders), b (a waist, wider hips, a chest), \
                     b-athletic (flatter chest, muscular legs), b-curvy (wide hips, full chest), \
                     c (in between)",
                ),
        )
        .arg(
            Arg::new("shape")
                .long("shape")
                .value_name("SHAPE")
                .value_parser(|s: &str| {
                    BodyShape::parse(s).ok_or_else(|| {
                        format!("{s:?}: super-skinny, skinny, slim, normal, ample, fat or obese")
                    })
                })
                .help("Body shape (any; --match-weight: the one your weight and height propose)"),
        )
        .arg(
            Arg::new("build")
                .long("build")
                .value_parser(ocw_core::BodyBuild::ALL.map(|b| b.id()))
                .hide(true),
        )
        .arg(
            Arg::new("match_weight")
                .long("match-weight")
                .action(ArgAction::SetTrue)
                .conflicts_with_all(["shape", "build"])
                .help("The shape your weight and height give"),
        )
        .arg(
            Arg::new("age")
                .long("age")
                .value_name("20s … 70+")
                .value_parser(|s: &str| {
                    Age::parse(s).ok_or_else(|| format!("{s:?}: 20s, 30s, 40s, 50s, 60s or 70+"))
                }),
        )
        .arg(index_arg("skin", SKIN_TONES.len()))
        .arg(
            Arg::new("face")
                .long("face")
                .value_name("SHAPE")
                .value_parser(|s: &str| {
                    // 1-based numbers, as the other index options, or the
                    // shape's id (4N Q35).
                    match s.trim().parse::<u8>() {
                        Ok(n) if (1..=ch::FACES.len() as u8).contains(&n) => Ok(n - 1),
                        Ok(_) => Err(format!("1 … {}", ch::FACES.len())),
                        Err(_) => ch::list_parse(&ch::FACES, s).ok_or_else(|| {
                            format!("no face shape {s:?}: classic, fine, square, round or long")
                        }),
                    }
                })
                .help("Face shape: classic, fine, square, round or long (or 1 … 5)"),
        )
        .arg(
            Arg::new("hair")
                .long("hair")
                .value_name("STYLE")
                .value_parser(|s: &str| {
                    // 1-based numbers, as the other index options.
                    match s.trim().parse::<u8>() {
                        Ok(n) if (1..=ch::HAIR_STYLES.len() as u8).contains(&n) => Ok(n - 1),
                        Ok(_) => Err(format!("1 … {}", ch::HAIR_STYLES.len())),
                        Err(_) => ch::hair_parse(s).ok_or_else(|| format!("no hair style {s:?}")),
                    }
                }),
        )
        .arg(
            Arg::new("hair_colour")
                .long("hair-colour")
                .value_name("#RRGGBB")
                .value_parser(hair_colour),
        )
        .arg(
            Arg::new("greying")
                .long("greying")
                .value_parser(["on", "off"])
                .help("off: keep my hair colour"),
        )
        .arg(
            Arg::new("moustache")
                .long("moustache")
                .value_parser(|s: &str| {
                    ch::list_parse(&MOUSTACHES, s).ok_or_else(|| format!("no moustache {s:?}"))
                }),
        )
        .arg(Arg::new("beard").long("beard").value_parser(|s: &str| {
            ch::list_parse(&BEARDS, s).ok_or_else(|| format!("no beard {s:?}"))
        }))
        .arg(
            Arg::new("facial_hair_colour")
                .long("facial-hair-colour")
                .value_name("#RRGGBB|hair")
                .value_parser(|s: &str| {
                    if s.trim().eq_ignore_ascii_case("hair") {
                        Ok(None)
                    } else {
                        hair_colour(s).map(Some)
                    }
                }),
        )
        .arg(
            Arg::new("hairline")
                .long("hairline")
                .value_name("by-age|full|receding|thinning-crown|both")
                .value_parser(|s: &str| {
                    if s.trim().eq_ignore_ascii_case("by-age") {
                        Ok(None)
                    } else {
                        ch::Hairline::parse(s).map(Some).ok_or_else(|| {
                            format!("{s:?}: by-age, full, receding, thinning-crown or both")
                        })
                    }
                })
                .help("The hairline (by-age: the one the age proposes)"),
        )
        .arg(index_arg("glasses", GLASSES.len()))
        .arg(
            Arg::new("lens")
                .long("lens")
                .value_name("LENS|#RRGGBB|standard")
                .value_parser(|s: &str| {
                    if s.trim().eq_ignore_ascii_case("standard") {
                        Ok(None)
                    } else {
                        ch::lens_parse(s).map(Some).ok_or_else(|| {
                            format!(
                                "{s:?}: standard, {} or #RRGGBB",
                                ch::LENSES
                                    .map(|(n, _)| n.to_lowercase().replace(' ', "-"))
                                    .join(", ")
                            )
                        })
                    }
                })
                .help("The glasses' lens (standard: the glasses' own; a dark lens on round frames makes sunglasses)"),
        )
        // The cycling glasses' frame (4C *Cycling glasses*).
        .arg(
            Arg::new("glasses_frame")
                .long("glasses-frame")
                .value_name("#RRGGBB|standard")
                .value_parser(|s: &str| {
                    if s.trim().eq_ignore_ascii_case("standard") {
                        Ok(None)
                    } else {
                        Rgb::parse(s)
                            .map(Some)
                            .ok_or_else(|| format!("{s:?}: standard or a colour #RRGGBB"))
                    }
                })
                .help("The frame of the cycling glasses that cost hearts (standard: the pair's own)"),
        )
        .arg(Arg::new("eyes").long("eyes").value_parser(|s: &str| {
            ch::list_parse(&ch::EYES, s).ok_or_else(|| {
                format!("no eye colour {s:?}: brown, dark-brown, hazel, amber, green, blue or grey")
            })
        }))
        // The face's female-to-male slider and the make-up (4S F3).
        .arg(
            Arg::new("face_slider")
                .long("face-slider")
                .value_name("0-10")
                .value_parser(
                    clap::value_parser!(u8).range(0..=i64::from(ch::FACE_SLIDER_MALE)),
                )
                .help("The face from female (0) to male (10, the default)"),
        )
        .arg(
            Arg::new("lips")
                .long("lips")
                .value_name("COLOUR")
                .value_parser(|s: &str| {
                    ch::makeup_parse(&ch::LIP_MAKEUP, s).ok_or_else(|| {
                        format!(
                            "no lip colour {s:?}: {}",
                            ch::makeup_names(&ch::LIP_MAKEUP).join(", ").to_lowercase()
                        )
                    })
                })
                .help("The lip colour of the make-up (none: the lips' own)"),
        )
        .arg(
            Arg::new("eyeliner")
                .long("eyeliner")
                .value_name("COLOUR")
                .value_parser(|s: &str| {
                    ch::makeup_parse(&ch::EYELINERS, s).ok_or_else(|| {
                        format!(
                            "no eyeliner {s:?}: {}",
                            ch::makeup_names(&ch::EYELINERS).join(", ").to_lowercase()
                        )
                    })
                })
                .help("The eyeliner of the make-up (none, or its colour)"),
        )
        .arg(
            Arg::new("fringe")
                .long("fringe")
                .value_parser(["on", "off"])
                .help("A fringe over the forehead, on any hair style"),
        )
        .arg(
            Arg::new("hair_tie")
                .long("hair-tie")
                .value_name("COLOUR")
                .value_parser(|s: &str| {
                    ch::hair_tie_parse(s).ok_or_else(|| {
                        format!(
                            "no hair tie {s:?}: {}",
                            (0..ch::HAIR_TIES.len() as u8)
                                .map(ch::hair_tie_id)
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })
                })
                .help("The hair tie's colour (hair-colour: the hair's own, darker)"),
        )
}

/// Applies the options to `c` for a rider of `weight_kg` and
/// `height_cm` (the profile's: they give `--match-weight`'s shape). The
/// result is validated.
pub fn apply(
    c: &mut Character,
    m: &ArgMatches,
    weight_kg: f64,
    height_cm: Option<f64>,
) -> Result<(), String> {
    let marker = ch::weight_shape(weight_kg, height_cm);
    if let Some(n) = m.get_one::<u32>("seeded") {
        // The height stays the profile's.
        let height = c.height_cm;
        *c = ocw_core::looks::member(ocw_core::looks::Group::Show, *n);
        c.height_cm = height;
    }
    if let Some(b) = m.get_one::<BaseBody>("body") {
        c.base = *b;
    }
    let shape = m.get_one::<BodyShape>("shape").copied().or_else(|| {
        m.get_one::<String>("build")
            .and_then(|b| ocw_core::BodyBuild::parse(b))
            .map(BodyShape::from_build)
    });
    if let Some(s) = shape {
        c.shape = s;
    }
    if m.get_flag("match_weight") {
        c.shape = marker;
    }
    if let Some(a) = m.get_one::<Age>("age") {
        c.age = *a;
    }
    let idx = |k: &str| m.get_one::<u8>(k).map(|v| v - 1);
    if let Some(v) = idx("skin") {
        c.skin = v;
    }
    if let Some(v) = m.get_one::<u8>("face") {
        c.face = *v;
    }
    if let Some(v) = m.get_one::<u8>("hair") {
        c.hair = *v;
    }
    if let Some(v) = m.get_one::<Rgb>("hair_colour") {
        c.hair_colour = *v;
    }
    if let Some(g) = m.get_one::<String>("greying") {
        c.greying = g == "on";
    }
    if let Some(v) = m.get_one::<u8>("moustache") {
        c.moustache = *v;
    }
    if let Some(v) = m.get_one::<u8>("beard") {
        c.beard = *v;
    }
    if let Some(v) = m.get_one::<Option<Rgb>>("facial_hair_colour") {
        c.facial_hair_colour = *v;
    }
    if let Some(v) = m.get_one::<Option<ch::Hairline>>("hairline") {
        c.hairline = *v;
    }
    if let Some(v) = idx("glasses") {
        c.glasses = v;
    }
    if let Some(v) = m.get_one::<Option<Rgb>>("lens") {
        c.lens = *v;
    }
    if let Some(v) = m.get_one::<Option<Rgb>>("glasses_frame") {
        c.glasses_frame = *v;
    }
    if let Some(v) = m.get_one::<u8>("eyes") {
        c.eyes = *v;
    }
    if let Some(v) = m.get_one::<u8>("face_slider") {
        c.face_slider = *v;
    }
    if let Some(v) = m.get_one::<u8>("lips") {
        c.lip_makeup = *v;
    }
    if let Some(v) = m.get_one::<u8>("eyeliner") {
        c.eyeliner = *v;
    }
    if let Some(f) = m.get_one::<String>("fringe") {
        c.fringe = f == "on";
    }
    if let Some(v) = m.get_one::<u8>("hair_tie") {
        c.hair_tie = *v;
    }
    *c = c.validated();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(c: &mut Character, line: &str, kg: f64) -> Result<(), String> {
        let args = std::iter::once("character").chain(line.split_whitespace());
        let m = command()
            .try_get_matches_from(args)
            .map_err(|e| e.to_string())?;
        apply(c, &m, kg, Some(178.0))
    }

    #[test]
    fn the_seeded_look_of_a_show_rider() {
        use ocw_core::looks::{self, Group};
        let mut a = Character::default();
        run(&mut a, "--seeded 0", 75.0).unwrap();
        let mut b = Character::default();
        run(&mut b, "--seeded 1", 75.0).unwrap();
        assert_eq!(a.height_cm, Character::default().height_cm);
        let want = Character {
            height_cm: a.height_cm,
            ..looks::member(Group::Show, 0)
        };
        assert_eq!(a, want);
        assert_ne!(looks::reads_female(&a), looks::reads_female(&b));
        let mut c = Character::default();
        run(&mut c, "--seeded 4 --glasses 3", 75.0).unwrap();
        assert_eq!(c.glasses, 2);
        assert_eq!(c.hair, looks::member(Group::Show, 4).hair);
    }

    #[test]
    fn the_command_sets_every_4n_choice() {
        let mut c = Character::default();
        run(
            &mut c,
            "--body b --shape slim --age 60s --hair single-braid --hair-colour blond \
             --greying off --moustache handlebar --beard short-boxed \
             --facial-hair-colour #6B4426 --skin 8 --glasses 3",
            75.0,
        )
        .unwrap();
        assert_eq!(c.base, BaseBody::B);
        assert_eq!(c.shape, BodyShape::Slim);
        assert_eq!(c.age, Age::Sixties);
        assert_eq!(ch::HAIR_STYLES[c.hair as usize], "Single braid");
        assert_eq!(c.hair_colour, Rgb(0xD8B27A));
        assert!(!c.greying);
        assert_eq!(MOUSTACHES[c.moustache as usize], "Handlebar");
        assert_eq!(BEARDS[c.beard as usize], "Short boxed");
        assert_eq!(c.facial_hair_colour, Some(Rgb(0x6B4426)));
        assert_eq!((c.skin, c.glasses), (7, 2));
        run(&mut c, "--facial-hair-colour hair --hair 4", 75.0).unwrap();
        assert_eq!(c.facial_hair_colour, None);
        assert_eq!(c.hair, 3, "1-based numbers");
        assert!(run(&mut c, "--hair mohawk", 75.0).is_err());
        // The hairline (4N Q36): picked by hand, or back to the age's.
        run(&mut c, "--hairline thinning-crown", 75.0).unwrap();
        assert_eq!(c.hairline, Some(ch::Hairline::ThinningCrown));
        run(&mut c, "--hairline by-age", 75.0).unwrap();
        assert_eq!(c.hairline, None);
        assert!(run(&mut c, "--hairline mullet", 75.0).is_err());
        // The lens (the dressing room's glasses, v7.96): by name, by
        // colour, back to the glasses' own.
        run(&mut c, "--lens mirror-blue", 75.0).unwrap();
        assert_eq!(c.lens, Some(Rgb(0x2F6FD6)));
        assert!(ch::lens_mirrored(c.lens.unwrap()));
        run(&mut c, "--lens #112233", 75.0).unwrap();
        assert_eq!(c.lens, Some(Rgb(0x112233)));
        run(&mut c, "--lens standard", 75.0).unwrap();
        assert_eq!(c.lens, None);
        assert!(run(&mut c, "--lens tinfoil", 75.0).is_err());
        // The cycling glasses' frame (4C).
        run(&mut c, "--glasses-frame #D8402A", 75.0).unwrap();
        assert_eq!(c.glasses_frame, Some(Rgb(0xD8402A)));
        run(&mut c, "--glasses-frame standard", 75.0).unwrap();
        assert_eq!(c.glasses_frame, None);
        assert!(run(&mut c, "--glasses-frame shiny", 75.0).is_err());
        // The face's slider and the make-up (4S F3).
        assert_eq!(c.face_slider, ch::FACE_SLIDER_MALE, "today's face");
        run(&mut c, "--face-slider 2 --lips berry --eyeliner navy", 75.0).unwrap();
        assert_eq!((c.face_slider, c.lip_makeup, c.eyeliner), (2, 4, 3));
        run(&mut c, "--lips none --eyeliner none --face-slider 10", 75.0).unwrap();
        assert_eq!((c.face_slider, c.lip_makeup, c.eyeliner), (10, 0, 0));
        assert!(run(&mut c, "--face-slider 11", 75.0).is_err());
        assert!(run(&mut c, "--lips glitter", 75.0).is_err());
        // The F4 styles, the fringe and the hair tie (4S F4).
        run(
            &mut c,
            "--hair boxer-braids --fringe on --hair-tie pink",
            75.0,
        )
        .unwrap();
        assert_eq!(ch::HAIR_STYLES[c.hair as usize], "Boxer braids");
        assert!(c.fringe);
        assert_eq!(ch::HAIR_TIES[c.hair_tie as usize].0, "Pink");
        run(
            &mut c,
            "--hair long-wavy --fringe off --hair-tie hair-colour",
            75.0,
        )
        .unwrap();
        assert_eq!(ch::HAIR_STYLES[c.hair as usize], "Long wavy");
        assert_eq!((c.fringe, c.hair_tie), (false, 0));
        assert!(run(&mut c, "--hair-tie glitter", 75.0).is_err());
        assert!(run(&mut c, "--fringe maybe", 75.0).is_err());
        assert!(run(&mut c, "--age 90s", 75.0).is_err());
    }

    /// Every shape can be chosen for any weight and height (4N Q23);
    /// `--match-weight` takes the proposed one.
    #[test]
    fn every_shape_is_selectable_and_match_weight_proposes() {
        for kg in [45.0, 75.0, 130.0] {
            for s in BodyShape::ALL {
                let mut c = Character::default();
                run(&mut c, &format!("--shape {}", s.id()), kg).unwrap();
                assert_eq!(c.shape, s, "{kg} kg");
            }
        }
        let mut c = Character::default();
        run(&mut c, "--match-weight", 75.0).unwrap();
        assert_eq!(c.shape, BodyShape::Normal);
        run(&mut c, "--match-weight", 120.0).unwrap();
        assert_eq!(c.shape, BodyShape::Obese);
        run(&mut c, "--match-weight", 45.0).unwrap();
        assert_eq!(c.shape, BodyShape::SuperSkinny);
        // An older line (W4 builds) still works.
        run(&mut c, "--build strong", 50.0).unwrap();
        assert_eq!(c.shape, BodyShape::Ample);
    }
}
