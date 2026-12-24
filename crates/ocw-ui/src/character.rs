//! The `character` console command of both apps (spec §2.6, §14 Phase 4,
//! 4C and 4N; B6: one definition, the apps apply it – the desktop saves
//! the rider profile and sends the look, the browser's anonymous rider
//! gets the locked mirror's answer, Phase 10 Q5). The rows of the menu's
//! character pages (`ocw_client::menu::character`) are lines of it.
//!
//! Every shape can be chosen whatever weight and height say (4N Q23);
//! `--match-weight` takes the shape they propose. Looks only, never
//! physics.

use bevy::prelude::*;
use clap::{Arg, ArgAction, ArgMatches, Command};
use ocw_client::menu::character as editor;
use ocw_client::menu::pages as sub;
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

/// The character editor's live view (spec §14 Phase 4, 4N *Visual
/// editor*; both apps): while a character page of the menu is open the
/// panel is docked at the side (`MenuView::side`), the camera turns to the
/// rider's front – close on the face for face, hair and age, the whole
/// rider for the body – and on a tile page the rider shows the focused
/// tile at once (no apply step); leaving the editor puts the camera back
/// and the rider shows its saved character again.
pub struct CharacterEditorPlugin;

impl Plugin for CharacterEditorPlugin {
    fn build(&self, app: &mut App) {
        crate::configure_sets(app);
        app.init_resource::<SavedOrbit>().add_systems(
            Update,
            (preview_focused_tile, frame_the_rider).in_set(crate::ViewExtrasSet),
        );
    }
}

/// The open menu page and its focus, if the menu is open.
fn open_page(world: &World) -> Option<(ocw_client::menu::model::Page, usize)> {
    let state = world.get_resource::<crate::menu::MenuState>()?;
    let m = &state.menu;
    if !m.is_open() {
        return None;
    }
    m.page().map(|p| (p, m.focus()))
}

/// The editor page open now (a character page of Workshop → Character).
pub fn editor_page(world: &World) -> Option<(sub::Page, usize)> {
    match open_page(world)? {
        (ocw_client::menu::model::Page::Sub(p), focus) if editor::is_editor_page(p) => {
            Some((p, focus))
        }
        _ => None,
    }
}

/// The character the rider beside the panel shows (`None`: the saved
/// one): the focused tile's on a tile page.
pub fn previewed(world: &World) -> Option<Character> {
    let (sub::Page::CharacterPick(attr), focus) = editor_page(world)? else {
        return None;
    };
    let hooks = world
        .get_resource::<crate::menu::MenuHooks>()
        .copied()
        .unwrap_or_default();
    let rider = (hooks.riders)(world).map_or_else(
        ocw_client::riders::Rider::default,
        ocw_client::riders::Riders::active,
    );
    editor::preview(attr, focus, &rider)
}

/// Whether the editor shows the bare head now (spec §14 Phase 4, 4N Q28:
/// the face, hair, facial-hair and glasses pages – the helmet comes off;
/// back on for the body and the editor's first page, and on leaving).
pub fn helmet_off(world: &World) -> bool {
    editor_page(world).is_some_and(|(p, _)| frames_the_face(p))
}

fn preview_focused_tile(world: &mut World) {
    let bare = helmet_off(world);
    if let Some(mut view) = world.get_resource_mut::<ocw_render::RideView>()
        && let Some(r) = view.riders.iter_mut().find(|r| r.is_local)
    {
        let off = ocw_render::thumbs::HELMET_OFF;
        let has = r.parts.iter().any(|p| p == off);
        if bare && !has {
            r.parts.push(off.to_string());
        } else if !bare && has {
            r.parts.retain(|p| p != off);
        }
    }
    let Some(c) = previewed(world) else {
        return;
    };
    let Some(mut view) = world.get_resource_mut::<ocw_render::RideView>() else {
        return;
    };
    if let Some(r) = view.riders.iter_mut().find(|r| r.is_local) {
        let mut look = r.look.unwrap_or_default();
        // The height stays the profile's (and the view's).
        look.character = Character {
            height_cm: look.character.height_cm,
            ..c
        };
        if r.look != Some(look) {
            r.look = Some(look);
        }
    }
}

/// The camera of the editor: in front of the rider, a little to its side
/// (the panel covers the window's left third), the whole rider; on the
/// face pages the close-up of [`editor_close_up`] takes over from it.
pub fn editor_orbit(_page: sub::Page) -> ocw_render::camera::CameraOrbit {
    ocw_render::camera::CameraOrbit {
        yaw: std::f32::consts::PI - 0.45,
        pitch: 0.22,
        distance: 4.4,
    }
}

/// Whether `page` frames the head (face and age, hair, facial hair,
/// glasses and the other face tiles); the others frame the whole rider.
pub fn frames_the_face(page: sub::Page) -> bool {
    match page {
        sub::Page::CharacterPick(a) => a.face(),
        sub::Page::CharacterFace
        | sub::Page::CharacterHair
        | sub::Page::CharacterHairAge
        | sub::Page::CharacterFacialHair
        | sub::Page::CharacterMakeup => true,
        _ => false,
    }
}

/// The close-up of the head on a face page (spec §14 Phase 4, 4N: the
/// eyes, ears, lips and the age clearly visible): straight from the front
/// for the glasses, from a three-quarter view for the rest (the ears, the
/// hair's side and its tail); `None`: the whole rider.
pub fn editor_close_up(page: sub::Page) -> Option<ocw_render::camera::CloseUpShot> {
    use ocw_render::camera::CloseUpShot;
    frames_the_face(page).then_some(match page {
        sub::Page::CharacterPick(editor::Attr::Glasses) => CloseUpShot::FRONT,
        _ => CloseUpShot::THREE_QUARTER,
    })
}

/// The camera's orbit before the editor opened (put back on leaving).
#[derive(Resource, Default)]
struct SavedOrbit(Option<ocw_render::camera::CameraOrbit>);

/// The close-up the editor set last.
#[derive(Resource, Default)]
struct EditorCloseUp(Option<ocw_render::camera::CloseUpShot>);

fn frame_the_rider(world: &mut World) {
    let page = editor_page(world).map(|(p, _)| p);
    let saved = world.get_resource::<SavedOrbit>().and_then(|s| s.0);
    let Some(orbit) = world
        .get_resource::<ocw_render::camera::CameraOrbit>()
        .copied()
    else {
        return;
    };
    // Only when the editor's page changes: `camera.closeup` may set it
    // too while the editor is closed.
    let close = page.and_then(editor_close_up);
    let last = world.get_resource::<EditorCloseUp>().and_then(|e| e.0);
    if close != last {
        world.insert_resource(EditorCloseUp(close));
        if let Some(mut c) = world.get_resource_mut::<ocw_render::camera::CloseUp>() {
            c.0 = close;
        }
    }
    match (page, saved) {
        (Some(p), _) => {
            if saved.is_none() {
                world.insert_resource(SavedOrbit(Some(orbit)));
            }
            let want = editor_orbit(p);
            if orbit != want {
                *world.resource_mut::<ocw_render::camera::CameraOrbit>() = want;
            }
        }
        (None, Some(o)) => {
            *world.resource_mut::<ocw_render::camera::CameraOrbit>() = o;
            world.insert_resource(SavedOrbit(None));
        }
        (None, None) => {}
    }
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

    /// The camera per editor page (spec §14 Phase 4, 4N): the head in a
    /// close-up on every face, hair, facial-hair and glasses page (from
    /// the front for the glasses), the whole rider on the body pages and
    /// the editor's first page.
    #[test]
    fn each_editor_page_frames_the_face_or_the_whole_rider() {
        use editor::Attr;
        use ocw_render::camera::CloseUpShot;
        for p in [
            sub::Page::CharacterFace,
            sub::Page::CharacterHair,
            sub::Page::CharacterHairAge,
            sub::Page::CharacterFacialHair,
            sub::Page::CharacterMakeup,
        ] {
            assert_eq!(
                editor_close_up(p),
                Some(CloseUpShot::THREE_QUARTER),
                "{p:?}"
            );
        }
        for a in Attr::ALL {
            let want = match a {
                Attr::Base | Attr::Shape => None,
                Attr::Glasses => Some(CloseUpShot::FRONT),
                _ => Some(CloseUpShot::THREE_QUARTER),
            };
            assert_eq!(editor_close_up(sub::Page::CharacterPick(a)), want, "{a:?}");
        }
        for p in [sub::Page::Character, sub::Page::CharacterBody] {
            assert_eq!(editor_close_up(p), None, "{p:?}");
            // The whole rider (1.8 m) in the picture from the orbit.
            let o = editor_orbit(p);
            let half = (ocw_render::camera::DEFAULT_FOV * 0.5).tan() * o.distance;
            assert!(half * 2.0 > 1.9, "{p:?}");
            assert!(o.yaw > 2.0, "in front");
        }
    }

    /// `character --seeded N` (4S F5): the N-th show rider's look, the
    /// profile's height kept, other options on top; show riders 0 and 1
    /// are one woman and one man.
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
