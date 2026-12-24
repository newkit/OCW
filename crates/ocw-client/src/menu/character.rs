//! The character pages of the in-game menu (spec §14 Phase 4, 4N N10;
//! both apps, B6): Workshop → Character with Body (base body A / B / C,
//! the seven shapes – any of them, weight and height only propose one with
//! the *Match my
//! weight* marker), Face and age, Hair, Facial hair. Every change is a
//! `character …` console line (the same command in both apps; the
//! browser's anonymous rider gets the locked mirror's answer, Phase 10
//! Q5). Looks only, never physics.

use ocw_core::character::{
    self as ch, Age, BEARDS, FACES, GLASSES, HAIR_PALETTE, HAIR_STYLES, MOUSTACHES, SKIN_TONES,
};
use ocw_core::{BaseBody, BodyShape, Rgb};

use super::pages::{Activate, Page, Row};
use crate::riders::Rider;

/// The character's pages, the categories of N10.
pub const PAGES: [Page; 5] = [
    Page::CharacterBody,
    Page::CharacterFace,
    Page::CharacterHair,
    Page::CharacterFacialHair,
    Page::CharacterMakeup,
];

/// The editor's sub-pages under a category (4S F4: grey hair and the
/// hairline under Hair).
pub const SUB_PAGES: [Page; 1] = [Page::CharacterHairAge];

/// A `character` line.
fn line(args: &str) -> String {
    format!("character {args}")
}

/// A row whose ← / → step through `n` choices from `at` (wrapping), each
/// a `character` line from `arg(i)`.
fn stepper(label: &str, value: String, at: usize, n: usize, arg: impl Fn(usize) -> String) -> Row {
    let prev = line(&arg((at + n - 1) % n));
    let next = line(&arg((at + 1) % n));
    Row {
        label: label.into(),
        value: Some(value),
        left: Some(prev),
        right: Some(next.clone()),
        confirm: Some(Activate::Command(next)),
    }
}

/// The shape row: ← / → through all seven (4N Q23: no limit; no wrap
/// from obese to super skinny), the value with the *Match my weight* marker
/// (the shape weight and height propose, Q13).
fn shape_row(now: BodyShape, marker: BodyShape) -> Row {
    let step = |d: isize| {
        let s = BodyShape::at(now.index() as isize + d);
        (s != now).then(|| line(&format!("--shape {}", s.id())))
    };
    let mark = if now == marker {
        " (your weight)".to_string()
    } else {
        format!(" (weight: {})", marker.name())
    };
    Row {
        label: "Shape".into(),
        value: Some(format!("{}{mark}", now.name())),
        left: step(-1),
        right: step(1),
        confirm: None,
    }
}

/// The *Hairline* row of the hair page (4N Q36 (c)): ← / → through
/// *By age* (the age's proposal, named) and the four hairlines picked by
/// hand; on a style it does not apply to the value says so.
fn hairline_row(c: &ocw_core::Character) -> Row {
    use ch::Hairline;
    let at = c
        .hairline
        .and_then(|h| Hairline::ALL.iter().position(|x| *x == h))
        .map_or(0, |i| i + 1);
    let mut value = match c.hairline {
        None => format!(
            "By age: {}",
            ch::proposed_hairline(c.base, c.age).name().to_lowercase()
        ),
        Some(h) => h.name().to_string(),
    };
    if !ch::hairline_applies(c.hair) {
        value.push_str(" (not with this style)");
    }
    let arg = |k: usize| match k {
        0 => "--hairline by-age".to_string(),
        k => format!("--hairline {}", Hairline::ALL[k - 1].id()),
    };
    stepper("Hairline", value, at, Hairline::ALL.len() + 1, arg)
}

/// The face slider's place as the rows and tiles name it (4S F3).
pub fn slider_name(v: u8) -> String {
    match v {
        0 => "Female".into(),
        ch::FACE_SLIDER_MALE => "Male".into(),
        v => format!("{v} of {}", ch::FACE_SLIDER_MALE),
    }
}

/// The name of make-up choice `i` of `list` (0: none).
fn makeup_name(list: &[(&'static str, Rgb)], i: u8) -> &'static str {
    ch::makeup_names(list)
        .get(usize::from(i))
        .copied()
        .unwrap_or("None")
}

/// The hair palette's name of `c`, or its hex code (a custom colour).
fn colour_name(c: Rgb) -> String {
    ch::hair_colour_name(c).map_or_else(|| format!("custom {c}"), str::to_string)
}

/// The index of `c` in the natural palette (a custom colour: before the
/// first).
fn palette_at(c: Rgb) -> Option<usize> {
    HAIR_PALETTE.iter().position(|(_, p)| *p == c)
}

/// The rows of the character pages for `rider` (the active profile;
/// the default rider without profiles): the categories' rows (Confirm
/// opens an attribute's tiles, ← / → step it) and the tile pages.
pub fn rows(page: Page, rider: &Rider) -> Vec<Row> {
    match page {
        Page::CharacterPick(a) => tile_rows(a, rider),
        p => with_tiles(p, category_rows(p, rider)),
    }
}

fn category_rows(page: Page, rider: &Rider) -> Vec<Row> {
    let c = rider.character();
    let marker = rider.weight_shape();
    match page {
        Page::Character => {
            let open = |label: &str, p: Page, value: String| Row {
                label: label.into(),
                value: Some(value),
                left: None,
                right: None,
                confirm: Some(Activate::Open(p)),
            };
            let facial = match (c.moustache, c.beard) {
                (0, 0) => "none".to_string(),
                (m, 0) => MOUSTACHES[m as usize].to_lowercase(),
                (0, b) => BEARDS[b as usize].to_lowercase(),
                (m, b) => format!(
                    "{}, {}",
                    MOUSTACHES[m as usize].to_lowercase(),
                    BEARDS[b as usize].to_lowercase()
                ),
            };
            vec![
                open(
                    "Body",
                    Page::CharacterBody,
                    format!("{}, {}", c.base.name(), c.shape.name().to_lowercase()),
                ),
                open(
                    "Face and age",
                    Page::CharacterFace,
                    format!(
                        "{}, {}, skin {} of {}",
                        FACES[c.face as usize].to_lowercase(),
                        c.age.id(),
                        c.skin + 1,
                        SKIN_TONES.len()
                    ),
                ),
                open(
                    "Hair",
                    Page::CharacterHair,
                    format!(
                        "{}, {}",
                        HAIR_STYLES[c.hair as usize],
                        colour_name(c.hair_colour).to_lowercase()
                    ),
                ),
                open("Facial hair", Page::CharacterFacialHair, facial),
                // The eyes, the glasses and the make-up (4S F3): no value,
                // so the row stays one line in the side panel.
                Row {
                    label: "Eyes and make-up".into(),
                    value: None,
                    left: None,
                    right: None,
                    confirm: Some(Activate::Open(Page::CharacterMakeup)),
                },
            ]
        }
        Page::CharacterBody => {
            let at = BaseBody::ALL.iter().position(|b| *b == c.base).unwrap_or(0);
            vec![
                stepper(
                    "Base body",
                    c.base.name().into(),
                    at,
                    BaseBody::ALL.len(),
                    |i| format!("--body {}", BaseBody::ALL[i].id()),
                ),
                shape_row(c.shape, marker),
                Row {
                    label: "Match my weight".into(),
                    value: Some(marker.name().into()),
                    left: None,
                    right: None,
                    confirm: if c.shape == marker {
                        Some(Activate::Disabled)
                    } else {
                        Some(Activate::Command(line("--match-weight")))
                    },
                },
                // The height is the profile's (N4): changed on the rider's
                // page, shown here.
                Row {
                    label: "Height".into(),
                    value: Some(format!("{:.2} m (profile)", c.scale() * 1.78)),
                    left: None,
                    right: None,
                    confirm: None,
                },
            ]
        }
        Page::CharacterFace => {
            let age_at = Age::ALL.iter().position(|a| *a == c.age).unwrap_or(1);
            vec![
                // The face's shape (4N Q35 (b)): Confirm opens its tiles.
                stepper(
                    "Shape",
                    FACES[c.face as usize].into(),
                    c.face as usize,
                    FACES.len(),
                    |i| format!("--face {}", ch::list_id(&FACES, i as u8)),
                ),
                // Its female-to-male slider (4S F3): ← / → a step, no
                // wrap from male to female.
                {
                    let v = c.face_slider;
                    let step = |d: i8| {
                        let n = v as i8 + d;
                        (0..=ch::FACE_SLIDER_MALE as i8)
                            .contains(&n)
                            .then(|| line(&format!("--face-slider {n}")))
                    };
                    Row {
                        label: "Female – male".into(),
                        value: Some(slider_name(v)),
                        left: step(-1),
                        right: step(1),
                        confirm: None,
                    }
                },
                stepper("Age", c.age.id().into(), age_at, Age::ALL.len(), |i| {
                    format!("--age {}", Age::ALL[i].id())
                }),
                stepper(
                    "Skin tone",
                    format!("{} of {}", c.skin + 1, SKIN_TONES.len()),
                    c.skin as usize,
                    SKIN_TONES.len(),
                    |i| format!("--skin {}", i + 1),
                ),
            ]
        }
        Page::CharacterHair => {
            let colour_at = palette_at(c.hair_colour);
            let n = HAIR_PALETTE.len();
            let colour = |i: usize| format!("--hair-colour {}", HAIR_PALETTE[i].1);
            let on = |b: bool| if b { "on" } else { "off" };
            vec![
                stepper(
                    "Hair style",
                    HAIR_STYLES[c.hair as usize].into(),
                    c.hair as usize,
                    HAIR_STYLES.len(),
                    |i| format!("--hair {}", ch::hair_id(i as u8)),
                ),
                // The fringe on any style (4S F4): a press switches it.
                Row {
                    label: "Fringe".into(),
                    value: Some(on(c.fringe).into()),
                    left: None,
                    right: None,
                    confirm: Some(Activate::Command(line(&format!(
                        "--fringe {}",
                        on(!c.fringe)
                    )))),
                },
                Row {
                    label: "Hair colour".into(),
                    value: Some(colour_name(c.hair_colour)),
                    left: Some(line(&colour(colour_at.map_or(n - 1, |i| (i + n - 1) % n)))),
                    right: Some(line(&colour(colour_at.map_or(0, |i| (i + 1) % n)))),
                    confirm: None,
                },
                // The hair tie's colour (4S F4: tails, braids and buns).
                stepper(
                    "Hair tie",
                    ch::HAIR_TIES[c.hair_tie as usize].0.into(),
                    c.hair_tie as usize,
                    ch::HAIR_TIES.len(),
                    |i| format!("--hair-tie {}", ch::hair_tie_id(i as u8)),
                ),
                // Grey hair and the hairline on their own page (4S F4: the
                // side panel holds five rows and Back at 16:9).
                // (No value: the row stays one line in the side panel.)
                Row {
                    label: "Hair with age".into(),
                    value: None,
                    left: None,
                    right: None,
                    confirm: Some(Activate::Open(Page::CharacterHairAge)),
                },
            ]
        }
        Page::CharacterHairAge => {
            vec![
                // (On the face page until the face shapes took its place
                // there, 4N Q35; on the hair page until 4S F4.)
                Row {
                    label: "Grey hair with age".into(),
                    value: Some(if c.greying { "on" } else { "off" }.into()),
                    left: None,
                    right: None,
                    confirm: Some(Activate::Command(line(if c.greying {
                        "--greying off"
                    } else {
                        "--greying on"
                    }))),
                },
                hairline_row(&c),
            ]
        }
        Page::CharacterFacialHair => {
            let follows = c.facial_hair_colour.is_none();
            let n = HAIR_PALETTE.len();
            // ← / →: "follows the hair", then the palette.
            let at = c
                .facial_hair_colour
                .and_then(palette_at)
                .map_or(0, |i| i + 1);
            let pick = |k: usize| {
                if k == 0 {
                    "--facial-hair-colour hair".to_string()
                } else {
                    format!("--facial-hair-colour {}", HAIR_PALETTE[k - 1].1)
                }
            };
            vec![
                stepper(
                    "Moustache",
                    MOUSTACHES[c.moustache as usize].into(),
                    c.moustache as usize,
                    MOUSTACHES.len(),
                    |i| format!("--moustache {}", ch::list_id(&MOUSTACHES, i as u8)),
                ),
                stepper(
                    "Beard",
                    BEARDS[c.beard as usize].into(),
                    c.beard as usize,
                    BEARDS.len(),
                    |i| format!("--beard {}", ch::list_id(&BEARDS, i as u8)),
                ),
                stepper(
                    "Colour",
                    if follows {
                        "the hair's".into()
                    } else {
                        c.facial_hair_colour.map_or_else(String::new, colour_name)
                    },
                    at,
                    n + 1,
                    pick,
                ),
            ]
        }
        // The eyes and the make-up (4S F3; the eye colour was on the face
        // page until the slider took its place: the side panel holds five
        // rows and Back).
        Page::CharacterMakeup => vec![
            stepper(
                "Eye colour",
                ocw_core::character::EYES[c.eyes as usize].into(),
                c.eyes as usize,
                ocw_core::character::EYES.len(),
                |i| {
                    format!(
                        "--eyes {}",
                        ocw_core::character::list_id(&ocw_core::character::EYES, i as u8)
                    )
                },
            ),
            // The glasses beside the eyes (moved from the face page, 4S F3).
            stepper(
                "Glasses",
                GLASSES[c.glasses as usize].into(),
                c.glasses as usize,
                GLASSES.len(),
                |i| format!("--glasses {}", i + 1),
            ),
            // The make-up (4S F3): none, then its colours.
            stepper(
                "Lip colour",
                makeup_name(&ch::LIP_MAKEUP, c.lip_makeup).into(),
                usize::from(c.lip_makeup),
                ch::LIP_MAKEUP.len() + 1,
                |i| format!("--lips {}", ch::makeup_id(&ch::LIP_MAKEUP, i as u8)),
            ),
            stepper(
                "Eyeliner",
                makeup_name(&ch::EYELINERS, c.eyeliner).into(),
                usize::from(c.eyeliner),
                ch::EYELINERS.len() + 1,
                |i| format!("--eyeliner {}", ch::makeup_id(&ch::EYELINERS, i as u8)),
            ),
        ],
        _ => Vec::new(),
    }
}

/// One attribute of the character, chosen on a page of tiles (spec §14
/// Phase 4, 4N *Visual editor*: every choice a picture or a swatch, the
/// rider beside the panel showing the focused one at once).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Attr {
    Base,
    Shape,
    FaceShape,
    Age,
    Skin,
    Glasses,
    HairStyle,
    HairColour,
    Moustache,
    Beard,
    FacialColour,
    /// The face from female to male (4S F3).
    FaceSlider,
    /// The make-up (4S F3).
    LipColour,
    Eyeliner,
    /// The hair tie's colour (4S F4).
    HairTie,
}

impl Attr {
    pub const ALL: [Attr; 15] = [
        Attr::Base,
        Attr::Shape,
        Attr::FaceShape,
        Attr::Age,
        Attr::Skin,
        Attr::Glasses,
        Attr::HairStyle,
        Attr::HairColour,
        Attr::Moustache,
        Attr::Beard,
        Attr::FacialColour,
        Attr::FaceSlider,
        Attr::LipColour,
        Attr::Eyeliner,
        Attr::HairTie,
    ];

    /// The row of the category pages that opens its tiles.
    pub fn row_label(self) -> &'static str {
        match self {
            Attr::Base => "Base body",
            Attr::Shape => "Shape",
            Attr::FaceShape => "Shape",
            Attr::Age => "Age",
            Attr::Skin => "Skin tone",
            Attr::Glasses => "Glasses",
            Attr::HairStyle => "Hair style",
            Attr::HairColour => "Hair colour",
            Attr::Moustache => "Moustache",
            Attr::Beard => "Beard",
            Attr::FacialColour => "Colour",
            Attr::FaceSlider => "Female – male",
            Attr::LipColour => "Lip colour",
            Attr::Eyeliner => "Eyeliner",
            Attr::HairTie => "Hair tie",
        }
    }

    /// The tiles' page title.
    pub fn title(self) -> &'static str {
        match self {
            Attr::Base => "Base body",
            Attr::Shape => "Body shape",
            Attr::FaceShape => "Face shape",
            Attr::Age => "Age",
            Attr::Skin => "Skin tone",
            Attr::Glasses => "Glasses",
            Attr::HairStyle => "Hair style",
            Attr::HairColour => "Hair colour",
            Attr::Moustache => "Moustache",
            Attr::Beard => "Beard",
            Attr::FacialColour => "Beard colour",
            Attr::FaceSlider => "Face: female to male",
            Attr::LipColour => "Lip colour",
            Attr::Eyeliner => "Eyeliner",
            Attr::HairTie => "Hair tie",
        }
    }

    /// The category page it belongs to.
    pub fn page(self) -> Page {
        match self {
            Attr::Base | Attr::Shape => Page::CharacterBody,
            Attr::FaceShape | Attr::FaceSlider | Attr::Age | Attr::Skin => Page::CharacterFace,
            Attr::HairStyle | Attr::HairColour | Attr::HairTie => Page::CharacterHair,
            Attr::Moustache | Attr::Beard | Attr::FacialColour => Page::CharacterFacialHair,
            Attr::Glasses | Attr::LipColour | Attr::Eyeliner => Page::CharacterMakeup,
        }
    }

    /// The columns of its tiles: [`TILE_COLUMNS`], six for the 29 hair
    /// styles (4S F4: five rows and Back fit a 16:9 window).
    pub fn columns(self) -> usize {
        match self {
            Attr::HairStyle => 6,
            _ => TILE_COLUMNS,
        }
    }

    /// Whether the camera frames the face (else the whole rider).
    pub fn face(self) -> bool {
        !matches!(self, Attr::Base | Attr::Shape)
    }

    fn of_row(label: &str, page: Page) -> Option<Attr> {
        Attr::ALL
            .into_iter()
            .find(|a| a.row_label() == label && a.page() == page)
    }
}

/// Columns of the tile pages.
pub const TILE_COLUMNS: usize = 5;

/// One choice shown as a tile: its label, a colour swatch (colours) or
/// none (a named choice), whether it is the current one, the console line
/// that applies it and the character it shows (the preview).
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    pub label: String,
    pub swatch: Option<Rgb>,
    pub current: bool,
    pub line: String,
    pub preview: ocw_core::Character,
}

/// The tiles of `attr` for `rider` (the active profile), in list order.
/// The shape's tile that weight and height propose says so (*Match my
/// weight*, 4N Q13 / Q23); every tile can be chosen.
pub fn tiles(attr: Attr, rider: &Rider) -> Vec<Tile> {
    let c = rider.character();
    let marker = rider.weight_shape();
    let tile =
        |label: String, swatch: Option<Rgb>, args: String, preview: ocw_core::Character| Tile {
            current: preview == c,
            label,
            swatch,
            line: line(&args),
            preview,
        };
    use ocw_core::Character as C;
    match attr {
        Attr::Base => BaseBody::ALL
            .into_iter()
            .map(|b| {
                // Every tile has a name ("Body A" …).
                tile(
                    b.name().to_string(),
                    None,
                    format!("--body {}", b.id()),
                    C { base: b, ..c },
                )
            })
            .collect(),
        Attr::Shape => BodyShape::ALL
            .into_iter()
            .map(|s| {
                let label = if s == marker {
                    format!("{} (Match my weight)", s.name())
                } else {
                    s.name().into()
                };
                tile(
                    label,
                    None,
                    format!("--shape {}", s.id()),
                    C { shape: s, ..c },
                )
            })
            .collect(),
        Attr::FaceShape => (0..FACES.len() as u8)
            .map(|i| {
                tile(
                    FACES[i as usize].into(),
                    None,
                    format!("--face {}", ch::list_id(&FACES, i)),
                    C { face: i, ..c },
                )
            })
            .collect(),
        Attr::Age => Age::ALL
            .into_iter()
            .map(|a| {
                tile(
                    format!("Age {}", a.id()),
                    None,
                    format!("--age {}", a.id()),
                    C { age: a, ..c },
                )
            })
            .collect(),
        Attr::Skin => (0..SKIN_TONES.len() as u8)
            .map(|i| {
                let p = C { skin: i, ..c };
                tile(
                    format!("{}", i + 1),
                    Some(p.skin_colour()),
                    format!("--skin {}", i + 1),
                    p,
                )
            })
            .collect(),
        Attr::Glasses => (0..GLASSES.len() as u8)
            .map(|i| {
                tile(
                    GLASSES[i as usize].into(),
                    None,
                    format!("--glasses {}", i + 1),
                    C { glasses: i, ..c },
                )
            })
            .collect(),
        Attr::HairStyle => (0..HAIR_STYLES.len() as u8)
            .map(|i| {
                tile(
                    HAIR_STYLES[i as usize].into(),
                    None,
                    format!("--hair {}", ch::hair_id(i)),
                    C { hair: i, ..c },
                )
            })
            .collect(),
        Attr::HairColour => HAIR_PALETTE
            .iter()
            .map(|(name, rgb)| {
                tile(
                    (*name).into(),
                    Some(*rgb),
                    format!("--hair-colour {rgb}"),
                    C {
                        hair_colour: *rgb,
                        ..c
                    },
                )
            })
            .collect(),
        Attr::Moustache => (0..MOUSTACHES.len() as u8)
            .map(|i| {
                tile(
                    MOUSTACHES[i as usize].into(),
                    None,
                    format!("--moustache {}", ch::list_id(&MOUSTACHES, i)),
                    C { moustache: i, ..c },
                )
            })
            .collect(),
        Attr::Beard => (0..BEARDS.len() as u8)
            .map(|i| {
                tile(
                    BEARDS[i as usize].into(),
                    None,
                    format!("--beard {}", ch::list_id(&BEARDS, i)),
                    C { beard: i, ..c },
                )
            })
            .collect(),
        Attr::FaceSlider => (0..=ch::FACE_SLIDER_MALE)
            .map(|v| {
                tile(
                    slider_name(v),
                    None,
                    format!("--face-slider {v}"),
                    C {
                        face_slider: v,
                        ..c
                    },
                )
            })
            .collect(),
        // The make-up's swatches: "None" shows the lips' own colour, or
        // the skin without a liner.
        Attr::LipColour => (0..=ch::LIP_MAKEUP.len() as u8)
            .map(|i| {
                let p = C { lip_makeup: i, ..c };
                tile(
                    makeup_name(&ch::LIP_MAKEUP, i).into(),
                    Some(p.lip_colour()),
                    format!("--lips {}", ch::makeup_id(&ch::LIP_MAKEUP, i)),
                    p,
                )
            })
            .collect(),
        Attr::Eyeliner => (0..=ch::EYELINERS.len() as u8)
            .map(|i| {
                let p = C { eyeliner: i, ..c };
                tile(
                    makeup_name(&ch::EYELINERS, i).into(),
                    Some(p.liner_colour().unwrap_or_else(|| p.skin_colour())),
                    format!("--eyeliner {}", ch::makeup_id(&ch::EYELINERS, i)),
                    p,
                )
            })
            .collect(),
        // The hair tie: "Hair colour" is the hair's own, darker.
        Attr::HairTie => (0..ch::HAIR_TIES.len() as u8)
            .map(|i| {
                let p = C { hair_tie: i, ..c };
                tile(
                    ch::HAIR_TIES[i as usize].0.into(),
                    Some(p.hair_tie_colour()),
                    format!("--hair-tie {}", ch::hair_tie_id(i)),
                    p,
                )
            })
            .collect(),
        Attr::FacialColour => std::iter::once(tile(
            "Hair's".into(),
            Some(
                C {
                    facial_hair_colour: None,
                    ..c
                }
                .facial_hair_shown(),
            ),
            "--facial-hair-colour hair".into(),
            C {
                facial_hair_colour: None,
                ..c
            },
        ))
        .chain(HAIR_PALETTE.iter().map(|(name, rgb)| {
            tile(
                (*name).into(),
                Some(*rgb),
                format!("--facial-hair-colour {rgb}"),
                C {
                    facial_hair_colour: Some(*rgb),
                    ..c
                },
            )
        }))
        .collect(),
    }
}

/// The rows of a tile page: one per tile (Confirm applies it), then the
/// Back the menu adds.
pub fn tile_rows(attr: Attr, rider: &Rider) -> Vec<Row> {
    tiles(attr, rider)
        .into_iter()
        .map(|t| Row {
            label: t.label,
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::Command(t.line)),
        })
        .collect()
}

/// What a tile's picture frames (spec §14 Phase 4, 4N: a rendering of
/// the model for every choice that is not a colour); `None`: a colour
/// swatch.
pub fn thumb_shot(attr: Attr) -> Option<ocw_render::thumbs::RiderShot> {
    use ocw_render::thumbs::RiderShot;
    match attr {
        Attr::Base | Attr::Shape => Some(RiderShot::Body),
        Attr::Glasses => Some(RiderShot::FaceFront),
        Attr::FaceShape
        | Attr::FaceSlider
        | Attr::Age
        | Attr::HairStyle
        | Attr::Moustache
        | Attr::Beard => Some(RiderShot::Face),
        Attr::Skin
        | Attr::HairColour
        | Attr::FacialColour
        | Attr::LipColour
        | Attr::Eyeliner
        | Attr::HairTie => None,
    }
}

/// The picture of tile `t` of `attr`: the rider standing with `look` (its
/// kit colours) and the tile's character, wearing `kit`.
pub fn tile_thumb(
    attr: Attr,
    t: &Tile,
    look: &ocw_core::RiderLook,
    kit: &[String],
) -> Option<ocw_render::thumbs::ThumbKey> {
    use ocw_render::thumbs::{RiderThumb, ThumbKey};
    let shot = thumb_shot(attr)?;
    let mut kit = kit.to_vec();
    // The free glasses' pictures without a worn pair of cycling glasses.
    if attr == Attr::Glasses {
        kit.retain(|k| ocw_core::glasses::Pair::of_model(k).is_none());
    }
    // The face's pictures without the helmet (4N Q28: the hair as it is).
    if matches!(
        shot,
        ocw_render::thumbs::RiderShot::Face | ocw_render::thumbs::RiderShot::FaceFront
    ) && !kit.iter().any(|k| k == ocw_render::thumbs::HELMET_OFF)
    {
        kit.push(ocw_render::thumbs::HELMET_OFF.to_string());
    }
    Some(ThumbKey::Rider(RiderThumb {
        look: ocw_core::RiderLook {
            character: t.preview,
            ..*look
        },
        kit,
        shot,
    }))
}

/// The tile page as a grid of cells (renderings for the shapes, styles,
/// beards …, swatches for the colours, the current choice framed), Back
/// last – for the default look without kit ([`grid_for`]: the rider's).
pub fn grid(attr: Attr, rider: &Rider) -> ocw_render::menu::MenuGrid {
    grid_for(attr, rider, &ocw_core::RiderLook::default(), &[])
}

/// [`grid`] with the pictures of the rider's `look` and worn `kit`.
pub fn grid_for(
    attr: Attr,
    rider: &Rider,
    look: &ocw_core::RiderLook,
    kit: &[String],
) -> ocw_render::menu::MenuGrid {
    use ocw_render::menu::{GridCell, MenuGrid};
    MenuGrid {
        columns: attr.columns(),
        cells: tiles(attr, rider)
            .into_iter()
            .map(|t| GridCell {
                thumb: tile_thumb(attr, &t, look, kit),
                icon: None,
                swatch: t.swatch.map(|c| c.channels()),
                marked: t.current,
                label: t.label,
            })
            .chain([GridCell {
                label: "Back".into(),
                ..Default::default()
            }])
            .collect(),
    }
}

/// The status line of a tile page: the focused tile's name where the
/// pictures stand without names (a large grid of renderings, the hair
/// styles), else empty.
pub fn status(attr: Attr, rider: &Rider, focus: usize) -> String {
    let g = grid(attr, rider);
    if ocw_render::menu::grid_labels(&g) {
        return String::new();
    }
    g.cells
        .get(focus)
        .filter(|c| c.thumb.is_some())
        .map(|c| c.label.clone())
        .unwrap_or_default()
}

/// The character the rider beside the panel shows while tile `focus` of
/// `attr` has the focus (the live preview; `None` on Back: the saved
/// character).
pub fn preview(attr: Attr, focus: usize, rider: &Rider) -> Option<ocw_core::Character> {
    tiles(attr, rider).get(focus).map(|t| t.preview)
}

/// Whether `page` is one of the character editor's pages (the side panel
/// and the framed rider).
pub fn is_editor_page(page: Page) -> bool {
    matches!(
        page,
        Page::Character
            | Page::CharacterBody
            | Page::CharacterFace
            | Page::CharacterHair
            | Page::CharacterHairAge
            | Page::CharacterFacialHair
            | Page::CharacterMakeup
            | Page::CharacterPick(_)
    )
}

/// Category rows open their tiles on Confirm (← / → still step).
fn with_tiles(page: Page, rows: Vec<Row>) -> Vec<Row> {
    rows.into_iter()
        .map(|mut r| {
            if let Some(a) = Attr::of_row(&r.label, page) {
                r.confirm = Some(Activate::Open(Page::CharacterPick(a)));
            }
            r
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The skin tone selector (asked 2026-11-17: "add skin tone selector
    /// to character editor"): the face page's row opens a page of all 16
    /// tones as swatches, light to dark, the current one framed; each tile
    /// previews its tone on the rider (the lips and the age's tone follow
    /// it) and applies with one `character --skin N` line; Back previews
    /// nothing.
    #[test]
    fn the_skin_tone_page_is_a_grid_of_every_tone() {
        let r = Rider::default();
        let row = rows(Page::CharacterFace, &r)
            .into_iter()
            .find(|row| row.label == "Skin tone")
            .expect("the face page's skin row");
        assert_eq!(
            row.confirm,
            Some(Activate::Open(Page::CharacterPick(Attr::Skin)))
        );
        let g = grid(Attr::Skin, &r);
        assert_eq!(g.cells.len(), SKIN_TONES.len() + 1, "16 tones and Back");
        for (i, (cell, tone)) in g.cells.iter().zip(SKIN_TONES).enumerate() {
            assert_eq!(cell.swatch, Some(tone.channels()), "{i}");
            assert!(cell.thumb.is_none(), "a swatch, not a rendering");
            assert_eq!(cell.marked, i == usize::from(r.character().skin));
        }
        let ts = tiles(Attr::Skin, &r);
        for (i, t) in ts.iter().enumerate() {
            assert_eq!(t.line, format!("character --skin {}", i + 1));
            let c = preview(Attr::Skin, i, &r).expect("a preview");
            assert_eq!(usize::from(c.skin), i);
            assert_eq!(c.skin_colour(), SKIN_TONES[i], "30s: the tone itself");
            // The lips and an older face follow the tone.
            assert_ne!(c.lip_colour(), c.skin_colour());
            let old = ocw_core::Character {
                age: Age::Seventies,
                ..c
            };
            assert_ne!(old.skin_colour(), c.skin_colour());
            if i > 0 {
                let prev = preview(Attr::Skin, i - 1, &r).unwrap();
                assert_ne!(prev.lip_colour(), c.lip_colour());
            }
        }
        assert_eq!(preview(Attr::Skin, SKIN_TONES.len(), &r), None, "Back");
        assert_eq!(thumb_shot(Attr::Skin), None, "colours stay swatches");
    }

    /// The tiles' pictures (spec §14 Phase 4, 4N): every choice that is
    /// not a colour shows a rendering of the rider with that choice – the
    /// face for hair, facial hair and age, the face from the front for the
    /// glasses, the whole rider for the bodies and shapes – keyed by the
    /// look with the tile's character, the rider's kit colours and its
    /// worn kit; colours stay swatches; Back is a name.
    #[test]
    fn every_non_colour_tile_shows_a_rendering_of_its_look() {
        use ocw_render::thumbs::{RiderShot, ThumbKey};
        let r = Rider::default();
        let look = ocw_core::RiderLook {
            jersey: Rgb(0x2266AA),
            ..Default::default()
        };
        let kit = vec!["helmet-road".to_string()];
        for a in Attr::ALL {
            let g = grid_for(a, &r, &look, &kit);
            let ts = tiles(a, &r);
            assert_eq!(g.cells.len(), ts.len() + 1, "{a:?}");
            let back = g.cells.last().unwrap();
            assert!(back.thumb.is_none() && back.swatch.is_none());
            for (cell, t) in g.cells.iter().zip(&ts) {
                match thumb_shot(a) {
                    None => {
                        assert!(cell.thumb.is_none() && cell.swatch.is_some(), "{a:?}")
                    }
                    Some(shot) => {
                        let Some(ThumbKey::Rider(k)) = &cell.thumb else {
                            panic!("{a:?}: a rendering");
                        };
                        assert!(cell.swatch.is_none());
                        assert_eq!(k.shot, shot);
                        assert_eq!(k.look.character, t.preview, "{a:?}: the tile's look");
                        assert_eq!(k.look.jersey, look.jersey, "the rider's kit colours");
                        assert!(k.kit.starts_with(&kit), "the worn kit");
                        let face = matches!(shot, RiderShot::Face | RiderShot::FaceFront);
                        assert_eq!(
                            k.kit.iter().any(|k| k == ocw_render::thumbs::HELMET_OFF),
                            face,
                            "{a:?}: the face's pictures bare-headed (Q28)"
                        );
                    }
                }
            }
            // Each tile its own picture.
            let mut keys: Vec<_> = g.cells.iter().filter_map(|c| c.thumb.clone()).collect();
            let n = keys.len();
            keys.dedup();
            assert_eq!(keys.len(), n, "{a:?}");
        }
        assert_eq!(thumb_shot(Attr::Shape), Some(RiderShot::Body));
        assert_eq!(thumb_shot(Attr::Glasses), Some(RiderShot::FaceFront));
        assert_eq!(thumb_shot(Attr::HairStyle), Some(RiderShot::Face));
        // The 21 hair styles stand without names: the status names the
        // focused one; the shapes keep theirs (the *Match my weight* one).
        assert_eq!(status(Attr::HairStyle, &r, 3), HAIR_STYLES[3]);
        assert_eq!(status(Attr::Shape, &r, 3), "");
        assert_eq!(status(Attr::HairStyle, &r, HAIR_STYLES.len()), "", "Back");
    }

    fn rider(kg: f64, cm: Option<f64>) -> Rider {
        Rider {
            name: "Ada Rider".into(),
            weight_kg: kg,
            height_cm: cm,
            ..Rider::default()
        }
    }

    fn row<'a>(rows: &'a [Row], label: &str) -> &'a Row {
        rows.iter().find(|r| r.label == label).expect(label)
    }

    #[test]
    fn the_character_pages_have_their_rows() {
        let r = rider(75.0, Some(178.0));
        let top = rows(Page::Character, &r);
        let labels: Vec<&str> = top.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Body",
                "Face and age",
                "Hair",
                "Facial hair",
                "Eyes and make-up"
            ]
        );
        for (row, page) in top.iter().zip(PAGES) {
            assert_eq!(row.confirm, Some(Activate::Open(page)));
            assert!(!rows(page, &r).is_empty(), "{page:?}");
            // The ten-foot rule: Back makes at most seven items; the
            // side panel holds five rows and Back at 16:9 (4S F3).
            assert!(rows(page, &r).len() <= 5, "{page:?}");
        }
        assert_eq!(top[0].value.as_deref(), Some("Body A, normal"));
        assert_eq!(top[1].value.as_deref(), Some("classic, 30s, skin 5 of 16"));
        let face = rows(Page::CharacterFace, &r);
        // The face's shape (4N Q35 (b)): first on the face page, ← / →
        // through the seven (4S F3: Oval and Heart last), Confirm opens
        // their tiles.
        assert_eq!(face[0].label, "Shape");
        assert_eq!(face[0].value.as_deref(), Some("Classic"));
        assert_eq!(face[0].right.as_deref(), Some("character --face fine"));
        assert_eq!(face[0].left.as_deref(), Some("character --face heart"));
        // The slider (4S F3) under it: male by default, ← towards female,
        // no step past male; Confirm opens its tiles.
        let slider = row(&face, "Female – male");
        assert_eq!(slider.value.as_deref(), Some("Male"));
        assert_eq!(slider.left.as_deref(), Some("character --face-slider 9"));
        assert_eq!(slider.right, None);
        assert_eq!(
            slider.confirm,
            Some(Activate::Open(Page::CharacterPick(Attr::FaceSlider)))
        );
        assert_eq!(
            face[0].confirm,
            Some(Activate::Open(Page::CharacterPick(Attr::FaceShape)))
        );
        assert_eq!(
            row(&face, "Age").right.as_deref(),
            Some("character --age 40s")
        );
        assert_eq!(
            row(&face, "Age").left.as_deref(),
            Some("character --age 20s")
        );
        let hair = rows(Page::CharacterHair, &r);
        let age = rows(Page::CharacterHairAge, &r);
        assert_eq!(
            row(&age, "Grey hair with age").confirm,
            Some(Activate::Command("character --greying off".into()))
        );
        assert_eq!(row(&hair, "Hair style").value.as_deref(), Some("Short"));
        assert_eq!(
            row(&hair, "Hair style").right.as_deref(),
            Some("character --hair buzz-cut")
        );
        assert_eq!(
            row(&hair, "Hair style").left.as_deref(),
            Some("character --hair long-wavy")
        );
        assert_eq!(
            row(&hair, "Hair colour").value.as_deref(),
            Some("Dark brown")
        );
        assert_eq!(
            row(&hair, "Hair colour").right.as_deref(),
            Some("character --hair-colour #6B4426")
        );
        // The hairline (4N Q36 (c)): by age in the 30s – full –, then
        // picked by hand.
        assert_eq!(row(&age, "Hairline").value.as_deref(), Some("By age: full"));
        assert_eq!(
            row(&age, "Hairline").right.as_deref(),
            Some("character --hairline full")
        );
        assert_eq!(
            row(&age, "Hairline").left.as_deref(),
            Some("character --hairline both")
        );
        // The fringe, the hair tie and the page with grey hair and the
        // hairline (4S F4).
        let labels: Vec<_> = hair.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Hair style",
                "Fringe",
                "Hair colour",
                "Hair tie",
                "Hair with age"
            ]
        );
        assert_eq!(
            row(&hair, "Fringe").confirm,
            Some(Activate::Command("character --fringe on".into()))
        );
        assert_eq!(row(&hair, "Hair tie").value.as_deref(), Some("Hair colour"));
        assert_eq!(
            row(&hair, "Hair tie").right.as_deref(),
            Some("character --hair-tie black")
        );
        assert_eq!(
            row(&hair, "Hair tie").confirm,
            Some(Activate::Open(Page::CharacterPick(Attr::HairTie)))
        );
        assert_eq!(
            row(&hair, "Hair with age").confirm,
            Some(Activate::Open(Page::CharacterHairAge))
        );
        assert_eq!(row(&hair, "Hair with age").value, None);
        assert_eq!(Page::CharacterHairAge.parent(), Some(Page::CharacterHair));
        for page in SUB_PAGES {
            assert!(rows(page, &r).len() <= 5, "{page:?}");
        }
        let ties = tiles(Attr::HairTie, &r);
        assert_eq!(ties.len(), ch::HAIR_TIES.len());
        assert!(ties[0].current && ties.iter().all(|t| t.swatch.is_some()));
        let facial = rows(Page::CharacterFacialHair, &r);
        assert_eq!(
            row(&facial, "Beard").right.as_deref(),
            Some("character --beard stubble")
        );
        assert_eq!(row(&facial, "Colour").value.as_deref(), Some("the hair's"));
        // The make-up (4S F3): none by default, ← / → through the colours.
        let makeup = rows(Page::CharacterMakeup, &r);
        assert_eq!(row(&makeup, "Eye colour").value.as_deref(), Some("Brown"));
        // The glasses beside the eyes (from the face page, so both pages
        // fit the side panel at 16:9).
        assert_eq!(
            row(&makeup, "Glasses").confirm,
            Some(Activate::Open(Page::CharacterPick(Attr::Glasses)))
        );
        assert_eq!(Attr::Glasses.page(), Page::CharacterMakeup);
        assert!(face.iter().all(|r| r.label != "Glasses"));
        assert_eq!(top[4].value, None);
        let lips = row(&makeup, "Lip colour");
        assert_eq!(lips.value.as_deref(), Some("None"));
        assert_eq!(lips.right.as_deref(), Some("character --lips nude"));
        assert_eq!(lips.left.as_deref(), Some("character --lips coral"));
        let liner = row(&makeup, "Eyeliner");
        assert_eq!(liner.value.as_deref(), Some("None"));
        assert_eq!(liner.right.as_deref(), Some("character --eyeliner black"));
    }

    /// The shape row reaches every shape for any weight (4N Q23) and
    /// shows the *Match my weight* proposal.
    #[test]
    fn the_shape_row_reaches_every_shape_and_marks_the_proposal() {
        let r = rider(75.0, Some(178.0));
        let body = rows(Page::CharacterBody, &r);
        let shape = row(&body, "Shape");
        assert_eq!(shape.value.as_deref(), Some("Normal (your weight)"));
        assert_eq!(shape.left.as_deref(), Some("character --shape slim"));
        assert_eq!(shape.right.as_deref(), Some("character --shape ample"));
        assert_eq!(
            row(&body, "Match my weight").confirm,
            Some(Activate::Disabled)
        );
        // At the band's edge the row does not go further.
        let mut ample = r.clone();
        ample.set_character(ocw_core::Character {
            shape: BodyShape::Ample,
            ..r.character()
        });
        let body = rows(Page::CharacterBody, &ample);
        let shape = row(&body, "Shape");
        assert_eq!(shape.value.as_deref(), Some("Ample (weight: Normal)"));
        assert_eq!(shape.right.as_deref(), Some("character --shape fat"));
        assert_eq!(
            row(&body, "Match my weight").confirm,
            Some(Activate::Command("character --match-weight".into()))
        );
        // The weight and the height move the band.
        let heavy = rider(120.0, Some(178.0));
        let shape = row(&rows(Page::CharacterBody, &heavy), "Shape").clone();
        assert!(shape.value.unwrap().contains("(weight: Obese)"));
        let tall = rider(75.0, Some(200.0));
        assert_eq!(tall.weight_shape(), BodyShape::Slim);
        // Walking the row from super skinny reaches obese at 75 kg.
        let mut walk = r.clone();
        walk.set_character(ocw_core::Character {
            shape: BodyShape::SuperSkinny,
            ..r.character()
        });
        assert_eq!(row(&rows(Page::CharacterBody, &walk), "Shape").left, None);
        let mut seen = vec![walk.character().shape];
        while let Some(next) = row(&rows(Page::CharacterBody, &walk), "Shape")
            .right
            .clone()
        {
            let id = next.trim_start_matches("character --shape ");
            let shape = BodyShape::parse(id).unwrap();
            walk.set_character(ocw_core::Character {
                shape,
                ..walk.character()
            });
            seen.push(shape);
        }
        assert_eq!(seen, BodyShape::ALL);
    }

    #[test]
    fn the_base_body_row_cycles_a_b_c() {
        let r = rider(70.0, None);
        let body = rows(Page::CharacterBody, &r);
        let base = row(&body, "Base body");
        assert!(base.value.as_deref().unwrap().starts_with("Body A"));
        assert_eq!(base.right.as_deref(), Some("character --body b"));
        assert_eq!(base.left.as_deref(), Some("character --body c"));
    }

    /// The tile model (4N *Visual editor*): every attribute's choices as
    /// tiles – colours as swatches, the current one marked, the shape that
    /// weight and height propose labelled *Match my weight* –, each with
    /// the line that applies it and the character it previews.
    #[test]
    fn every_attribute_has_its_tiles() {
        let r = rider(75.0, Some(178.0));
        let c = r.character();
        let counts = [
            (Attr::Base, 5),
            (Attr::Shape, 7),
            (Attr::FaceShape, 7),
            (Attr::Age, 6),
            (Attr::Skin, 16),
            (Attr::Glasses, 3),
            (Attr::HairStyle, 29),
            (Attr::HairColour, 12),
            (Attr::Moustache, 6),
            (Attr::Beard, 8),
            (Attr::FacialColour, 13),
            (Attr::FaceSlider, 11),
            (Attr::LipColour, 6),
            (Attr::Eyeliner, 5),
            (Attr::HairTie, 8),
        ];
        for (a, n) in counts {
            let t = tiles(a, &r);
            assert_eq!(t.len(), n, "{a:?}");
            assert_eq!(t.iter().filter(|t| t.current).count(), 1, "{a:?}");
            let colours = matches!(
                a,
                Attr::Skin
                    | Attr::HairColour
                    | Attr::FacialColour
                    | Attr::LipColour
                    | Attr::Eyeliner
                    | Attr::HairTie
            );
            assert!(t.iter().all(|t| t.swatch.is_some() == colours), "{a:?}");
            assert!(t.iter().all(|t| t.line.starts_with("character --")));
            // Each tile previews a different character; the current one is
            // the saved character.
            let previews: std::collections::BTreeSet<String> =
                t.iter().map(|t| format!("{:?}", t.preview)).collect();
            assert_eq!(previews.len(), n, "{a:?}");
            assert!(t.iter().any(|t| t.preview == c));
            // The grid: one cell per tile, Back last, the current framed.
            let g = grid(a, &r);
            assert_eq!(g.cells.len(), n + 1);
            assert_eq!(g.cells.last().unwrap().label, "Back");
            assert_eq!(g.columns, a.columns());
            assert!(
                (n + 1).div_ceil(g.columns) <= 5,
                "{a:?}: five rows with Back at most"
            );
            assert_eq!(tile_rows(a, &r).len(), n);
            assert_eq!(preview(a, n, &r), None, "Back previews nothing");
            // Each attribute's row opens its tiles.
            let row_ = rows(a.page(), &r)
                .into_iter()
                .find(|row| row.label == a.row_label())
                .expect("its row");
            assert_eq!(row_.confirm, Some(Activate::Open(Page::CharacterPick(a))));
            assert_eq!(Page::CharacterPick(a).parent(), Some(a.page()));
        }
        let shape = tiles(Attr::Shape, &rider(120.0, Some(178.0)));
        assert_eq!(shape[6].label, "Obese (Match my weight)");
        assert!(shape.iter().filter(|t| t.label.contains("Match")).count() == 1);
        let skin = tiles(Attr::Skin, &r);
        assert_eq!(skin[3].swatch, Some(SKIN_TONES[3]));
        assert_eq!(skin[3].line, "character --skin 4");
        assert_eq!(
            preview(Attr::HairStyle, 16, &r).map(|c| c.hair),
            Some(16),
            "the focused tile is what the rider shows"
        );
    }

    /// The Workshop page's *Character* row opens the dressing room's
    /// Character tab (4C *Dressing room*, v7.96): the menu closes and runs
    /// `workshop.dress character`; the tiles are chosen there with every
    /// input (`ocw_ui::workshop` tests).
    #[test]
    fn the_character_row_opens_the_dressing_room() {
        use crate::menu::model::{Action, Effect, Menu, Page as M};
        use crate::riders::Riders;
        let s = crate::settings::Settings::default();
        let mut riders = Riders::default();
        riders.add(rider(75.0, Some(178.0))).unwrap();
        let act = |m: &mut Menu, a: Action| {
            m.apply_with(a, |p| super::super::pages::rows(p, &s, &riders))
        };
        let mut m = Menu::default();
        act(&mut m, Action::RiderPage);
        assert_eq!(m.page(), Some(M::Sub(Page::Workshop)));
        // Workshop: the rider, Bike, Character, Edit riders.
        assert_eq!(
            act(&mut m, Action::Click(2)),
            Effect::Command(super::super::pages::DRESSING_ROOM_LINE.into())
        );
        assert!(!m.is_open());
    }
}
