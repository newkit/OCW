//! The choices of the workshop's slots (spec 14 Phase 4, 4B, 4C), pure: a
//! slot's options in the groups *equipped*, *owned* (spare parts, or on
//! another bike) and *shop* (by tier, cheapest first; only parts that fit) –
//! what `workshop.parts` lists –, the free choices of the character
//! ([`Free`], a `character` line each), the dressing room's slots and body
//! regions, and a bike's build. The pages made from them are
//! [`super::order`] and [`super::pages`] (4T).

use super::wallet::shown as hearts;
use ocw_assets::parts::{Catalogue, Part, Slot};
use ocw_core::Rgb;
use ocw_core::bike::PALETTE;
use ocw_core::character::{
    self as ch, Age, BEARDS, GLASSES, HAIR_COLOURS, HAIR_STYLES, MOUSTACHES, SKIN_TONES,
};
use ocw_core::{BaseBody, BodyShape, Character};
use ocw_sim::build::{self as bike_build, Build, PartTable};

use super::designer::DesignPage;
use super::wallet::{Bike, Garage, fits, repair_quote};
use ocw_sim::damage::Part as DamagePart;

/// The damage parts a slot's repair covers (spec §14 Phase 4 W6; the
/// drivetrain is priced as the groupset).
pub fn damage_parts(slot: Slot) -> &'static [DamagePart] {
    match slot {
        Slot::Wheels => &[DamagePart::FrontWheel, DamagePart::RearWheel],
        Slot::Tyres => &[DamagePart::FrontTyre, DamagePart::RearTyre],
        Slot::Groupset => &[DamagePart::Drivetrain],
        Slot::Cockpit => &[DamagePart::Cockpit],
        Slot::Frame => &[DamagePart::Frame],
        _ => &[],
    }
}

/// The worst damage of `slot` on `bike`: (part, condition).
pub fn slot_damage(bike: &Bike, slot: Slot) -> Option<(DamagePart, f64)> {
    damage_parts(slot)
        .iter()
        .map(|p| (*p, bike.condition(*p)))
        .filter(|(_, c)| *c < 1.0)
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// "rear wheel 60 % – repair 51 ♥" (a frame or wheel below 10 %:
/// "replace").
pub fn repair_line(cat: &Catalogue, garage: &Garage, bike: &Bike, p: DamagePart) -> String {
    let c = bike.condition(p);
    let what = if p.can_be_beyond_repair() && c < ocw_sim::damage::BEYOND_REPAIR {
        "beyond repair: replace"
    } else {
        "repair"
    };
    format!(
        "{} {} {:.0} % – {what} {}",
        ocw_sim::damage::part_status(c).icon(),
        p.label(),
        c * 100.0,
        hearts(i64::from(repair_quote(cat, garage, bike, p)))
    )
}

/// What a row offers.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// On the bike now (an item, or the base part).
    Equipped { item: Option<u32> },
    /// Owned: a spare part, or on another bike (its name).
    Owned { item: u32, on: Option<String> },
    /// In the shop.
    Shop,
    /// A free paint colour (`None`: the rider's look's frame colour).
    Paint(Option<Rgb>),
    /// A free character choice (spec 4C: body, skin, face, hair, glasses).
    Free(Free),
}

/// A free choice of the character (spec 4C, 4N).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Free {
    Base(BaseBody),
    Shape(BodyShape),
    Face(u8),
    Age(Age),
    Skin(u8),
    Hair(u8),
    HairColour(Rgb),
    Moustache(u8),
    Beard(u8),
    Glasses(u8),
    /// The frame of the cycling glasses (4C; `None`: the pair's own).
    GlassesFrame(Option<Rgb>),
    /// The editor's other choices in the dressing room (4C *Dressing
    /// room*, v7.96; before only in the menu's character pages).
    Eyes(u8),
    Greying(bool),
    Hairline(Option<ch::Hairline>),
    FacialHairColour(Option<Rgb>),
    /// The face from female (0) to male (10; 4S F3).
    FaceSlider(u8),
    /// The make-up (4S F3): 0 none, else the colour's number.
    Lips(u8),
    Eyeliner(u8),
    /// The fringe on any style and the hair tie's colour (4S F4).
    Fringe(bool),
    HairTie(u8),
}

impl Free {
    /// The console line that makes the choice (`ocw_ui::character`).
    pub fn line(self) -> String {
        match self {
            Self::Base(b) => format!("character --body {}", b.id()),
            Self::Shape(s) => format!("character --shape {}", s.id()),
            Self::Face(i) => format!("character --face {}", ch::list_id(&ch::FACES, i)),
            Self::Age(a) => format!("character --age {}", a.id()),
            Self::Skin(i) => format!("character --skin {}", i + 1),
            Self::Hair(i) => format!("character --hair {}", ch::hair_id(i)),
            Self::HairColour(c) => format!("character --hair-colour {c}"),
            Self::Moustache(i) => format!("character --moustache {}", ch::list_id(&MOUSTACHES, i)),
            Self::Beard(i) => format!("character --beard {}", ch::list_id(&BEARDS, i)),
            Self::Glasses(i) => format!("character --glasses {}", i + 1),
            Self::GlassesFrame(c) => format!(
                "character --glasses-frame {}",
                c.map_or_else(|| "standard".to_string(), |c| c.to_string())
            ),
            Self::Eyes(i) => format!("character --eyes {}", ch::list_id(&ch::EYES, i)),
            Self::Greying(on) => format!("character --greying {}", if on { "on" } else { "off" }),
            Self::Hairline(h) => format!("character --hairline {}", h.map_or("by-age", |h| h.id())),
            Self::FacialHairColour(c) => format!(
                "character --facial-hair-colour {}",
                c.map_or_else(|| "hair".to_string(), |c| c.to_string())
            ),
            Self::FaceSlider(v) => format!("character --face-slider {v}"),
            Self::Lips(i) => format!("character --lips {}", ch::makeup_id(&ch::LIP_MAKEUP, i)),
            Self::Eyeliner(i) => {
                format!("character --eyeliner {}", ch::makeup_id(&ch::EYELINERS, i))
            }
            Self::Fringe(on) => format!("character --fringe {}", if on { "on" } else { "off" }),
            Self::HairTie(i) => format!("character --hair-tie {}", ch::hair_tie_id(i)),
        }
    }

    /// `c` with this choice.
    pub fn apply(self, c: Character) -> Character {
        match self {
            Self::Base(base) => Character { base, ..c },
            Self::Shape(shape) => Character { shape, ..c },
            Self::Face(i) => Character { face: i, ..c },
            Self::Age(age) => Character { age, ..c },
            Self::Skin(i) => Character { skin: i, ..c },
            Self::Hair(i) => Character { hair: i, ..c },
            Self::HairColour(h) => Character {
                hair_colour: h,
                ..c
            },
            Self::Moustache(i) => Character { moustache: i, ..c },
            Self::Beard(i) => Character { beard: i, ..c },
            Self::Glasses(i) => Character { glasses: i, ..c },
            Self::GlassesFrame(glasses_frame) => Character { glasses_frame, ..c },
            Self::Eyes(i) => Character { eyes: i, ..c },
            Self::Greying(greying) => Character { greying, ..c },
            Self::Hairline(hairline) => Character { hairline, ..c },
            Self::FacialHairColour(facial_hair_colour) => Character {
                facial_hair_colour,
                ..c
            },
            Self::FaceSlider(face_slider) => Character { face_slider, ..c },
            Self::Lips(lip_makeup) => Character { lip_makeup, ..c },
            Self::Eyeliner(eyeliner) => Character { eyeliner, ..c },
            Self::Fringe(fringe) => Character { fringe, ..c },
            Self::HairTie(hair_tie) => Character { hair_tie, ..c },
        }
    }

    /// What the row or tile shows as its text: its name (the base bodies
    /// too: "Body A" …, every tile has a name).
    pub fn caption(self) -> String {
        match self {
            Self::Base(b) => b.name().to_string(),
            f => f.name(),
        }
    }

    /// The row's name (logs and tests; the editor shows [`Self::caption`]).
    pub fn name(self) -> String {
        match self {
            Self::Base(b) => format!("{} – {}", b.name(), b.about()),
            Self::Shape(s) => s.name().to_string(),
            Self::Face(i) => format!("Face: {}", ch::FACES[i as usize]),
            Self::Age(a) => format!("Age: {}", a.id()),
            Self::Skin(i) => format!("Skin tone {} of {}", i + 1, SKIN_TONES.len()),
            Self::Hair(i) => HAIR_STYLES[i as usize].to_string(),
            Self::HairColour(c) => format!(
                "Hair: {}",
                ch::hair_colour_name(c).map_or_else(|| c.to_string(), str::to_string)
            ),
            Self::Moustache(i) => format!("Moustache: {}", MOUSTACHES[i as usize]),
            Self::Beard(i) => format!("Beard: {}", BEARDS[i as usize]),
            Self::Glasses(1) => "Sport wrap (sunglasses)".to_string(),
            Self::Glasses(i) => GLASSES[i as usize].to_string(),
            Self::GlassesFrame(None) => "Frame: the pair's own".to_string(),
            Self::GlassesFrame(Some(c)) => format!(
                "Frame: {}",
                ocw_core::bike::paint_name(c).map_or_else(|| c.to_string(), str::to_string)
            ),
            Self::Eyes(i) => format!("Eyes: {}", ch::EYES[i as usize]),
            Self::Greying(true) => "Grey hair with age".to_string(),
            Self::Greying(false) => "Keep my hair colour".to_string(),
            Self::Hairline(None) => "Hairline by age".to_string(),
            Self::Hairline(Some(h)) => format!("Hairline: {}", h.name()),
            Self::FacialHairColour(None) => "Beard: the hair's colour".to_string(),
            Self::FacialHairColour(Some(c)) => format!(
                "Beard: {}",
                ch::hair_colour_name(c).map_or_else(|| c.to_string(), str::to_string)
            ),
            Self::FaceSlider(v) => {
                format!("Face: {}", slider_name(v))
            }
            Self::Lips(i) => format!("Lips: {}", ch::makeup_names(&ch::LIP_MAKEUP)[i as usize]),
            Self::Eyeliner(i) => {
                format!("Eyeliner: {}", ch::makeup_names(&ch::EYELINERS)[i as usize])
            }
            Self::Fringe(true) => "Fringe".to_string(),
            Self::Fringe(false) => "No fringe".to_string(),
            Self::HairTie(i) => format!("Hair tie: {}", ch::HAIR_TIES[i as usize].0),
        }
    }
}

/// The face slider's place in words (4S F3).
fn slider_name(v: u8) -> String {
    match v {
        0 => "Female".into(),
        ch::FACE_SLIDER_MALE => "Male".into(),
        v => format!("{v} of {}", ch::FACE_SLIDER_MALE),
    }
}

/// The free slots of the character (spec 4C, 4N).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharSlot {
    /// The base body A / B / C (4N Q6b).
    Body,
    /// The seven shapes, within the band of the weight (Q6, Q13).
    Shape,
    /// The face's shape (4N Q35 (b)).
    Face,
    /// The appearance age (N3).
    Age,
    Skin,
    Hair,
    HairColour,
    /// Moustache and beard (N6).
    Moustache,
    Beard,
    /// The three free glasses and the cycling glasses that cost hearts
    /// (4C *Cycling glasses*).
    Glasses,
    /// The cycling glasses' frame colour (free).
    GlassesFrame,
    /// The eye colour, grey hair with age, the hairline and the facial
    /// hair's colour (4C *Dressing room*, v7.96).
    Eyes,
    Greying,
    Hairline,
    FacialHairColour,
    /// The face from female to male and the make-up (4S F3).
    FaceSlider,
    Lips,
    Eyeliner,
    /// The fringe and the hair tie (4S F4).
    Fringe,
    HairTie,
}

impl CharSlot {
    pub fn name(self) -> &'static str {
        match self {
            Self::Body => "Base body",
            Self::Shape => "Body shape",
            Self::Face => "Face shape",
            Self::Age => "Age",
            Self::Skin => "Skin tone",
            Self::Hair => "Hair",
            Self::HairColour => "Hair colour",
            Self::Moustache => "Moustache",
            Self::Beard => "Beard",
            Self::Glasses => "Glasses",
            Self::GlassesFrame => "Frame colour",
            Self::Eyes => "Eye colour",
            Self::Greying => "Grey hair",
            Self::Hairline => "Hairline",
            Self::FacialHairColour => "Beard colour",
            Self::FaceSlider => "Female to male",
            Self::Lips => "Lip colour",
            Self::Eyeliner => "Eyeliner",
            Self::Fringe => "Fringe",
            Self::HairTie => "Hair tie",
        }
    }

    /// The choices, in palette order (every shape for every rider, 4N
    /// Q23).
    pub fn choices(self) -> Vec<Free> {
        let n = |len: usize| 0..len as u8;
        match self {
            Self::Body => BaseBody::ALL.into_iter().map(Free::Base).collect(),
            Self::Shape => BodyShape::ALL.into_iter().map(Free::Shape).collect(),
            Self::Face => n(ch::FACES.len()).map(Free::Face).collect(),
            Self::Age => Age::ALL.into_iter().map(Free::Age).collect(),
            Self::Skin => n(SKIN_TONES.len()).map(Free::Skin).collect(),
            Self::Hair => n(HAIR_STYLES.len()).map(Free::Hair).collect(),
            Self::HairColour => HAIR_COLOURS.into_iter().map(Free::HairColour).collect(),
            Self::Moustache => n(MOUSTACHES.len()).map(Free::Moustache).collect(),
            Self::Beard => n(BEARDS.len()).map(Free::Beard).collect(),
            Self::Glasses => n(GLASSES.len()).map(Free::Glasses).collect(),
            Self::GlassesFrame => std::iter::once(None)
                .chain(PALETTE.into_iter().map(Some))
                .map(Free::GlassesFrame)
                .collect(),
            Self::Eyes => n(ch::EYES.len()).map(Free::Eyes).collect(),
            Self::Greying => vec![Free::Greying(true), Free::Greying(false)],
            Self::Hairline => std::iter::once(None)
                .chain(ch::Hairline::ALL.into_iter().map(Some))
                .map(Free::Hairline)
                .collect(),
            Self::FacialHairColour => std::iter::once(None)
                .chain(HAIR_COLOURS.into_iter().map(Some))
                .map(Free::FacialHairColour)
                .collect(),
            Self::FaceSlider => (0..=ch::FACE_SLIDER_MALE).map(Free::FaceSlider).collect(),
            Self::Lips => n(ch::LIP_MAKEUP.len() + 1).map(Free::Lips).collect(),
            Self::Eyeliner => n(ch::EYELINERS.len() + 1).map(Free::Eyeliner).collect(),
            Self::Fringe => vec![Free::Fringe(false), Free::Fringe(true)],
            Self::HairTie => n(ch::HAIR_TIES.len()).map(Free::HairTie).collect(),
        }
    }

    /// This slot's value in `c` (the row that is "current").
    pub fn current(self, c: &Character) -> Free {
        let c = c.validated();
        match self {
            Self::Body => Free::Base(c.base),
            Self::Shape => Free::Shape(c.shape),
            Self::Face => Free::Face(c.face),
            Self::Age => Free::Age(c.age),
            Self::Skin => Free::Skin(c.skin),
            Self::Hair => Free::Hair(c.hair),
            Self::HairColour => Free::HairColour(c.hair_colour),
            Self::Moustache => Free::Moustache(c.moustache),
            Self::Beard => Free::Beard(c.beard),
            Self::Glasses => Free::Glasses(c.glasses),
            Self::GlassesFrame => Free::GlassesFrame(c.glasses_frame),
            Self::Eyes => Free::Eyes(c.eyes),
            Self::Greying => Free::Greying(c.greying),
            Self::Hairline => Free::Hairline(c.hairline),
            Self::FacialHairColour => Free::FacialHairColour(c.facial_hair_colour),
            Self::FaceSlider => Free::FaceSlider(c.face_slider),
            Self::Lips => Free::Lips(c.lip_makeup),
            Self::Eyeliner => Free::Eyeliner(c.eyeliner),
            Self::Fringe => Free::Fringe(c.fringe),
            Self::HairTie => Free::HairTie(c.hair_tie),
        }
    }
}

/// The slots of the dressing room (the character corner), each once, in
/// the order of the body's regions ([`Section`] groups them in tabs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MirrorSlot {
    Char(CharSlot),
    Kit(Slot),
    /// A page of the jersey designer (Phase 8 T6).
    Design(DesignPage),
    /// The jersey designs as tiles with the jersey's colour (4C
    /// *Dressing room*, v7.96): plain, the patterns, the newk.it kit.
    Pattern,
    TryOn,
}

impl MirrorSlot {
    pub const ALL: [MirrorSlot; 32] = [
        MirrorSlot::Kit(Slot::Helmet),
        MirrorSlot::Kit(Slot::Cap),
        MirrorSlot::Char(CharSlot::Hair),
        MirrorSlot::Char(CharSlot::Fringe),
        MirrorSlot::Char(CharSlot::HairColour),
        MirrorSlot::Char(CharSlot::HairTie),
        MirrorSlot::Char(CharSlot::Greying),
        MirrorSlot::Char(CharSlot::Hairline),
        MirrorSlot::Char(CharSlot::Glasses),
        MirrorSlot::Char(CharSlot::GlassesFrame),
        MirrorSlot::Kit(Slot::Lens),
        MirrorSlot::Char(CharSlot::Face),
        MirrorSlot::Char(CharSlot::FaceSlider),
        MirrorSlot::Char(CharSlot::Eyes),
        MirrorSlot::Char(CharSlot::Lips),
        MirrorSlot::Char(CharSlot::Eyeliner),
        MirrorSlot::Char(CharSlot::Age),
        MirrorSlot::Char(CharSlot::Skin),
        MirrorSlot::Char(CharSlot::Moustache),
        MirrorSlot::Char(CharSlot::Beard),
        MirrorSlot::Char(CharSlot::FacialHairColour),
        MirrorSlot::Kit(Slot::Jersey),
        MirrorSlot::Pattern,
        MirrorSlot::Design(DesignPage::Jersey),
        MirrorSlot::Char(CharSlot::Body),
        MirrorSlot::Char(CharSlot::Shape),
        MirrorSlot::Kit(Slot::Gloves),
        MirrorSlot::Kit(Slot::Shorts),
        MirrorSlot::Design(DesignPage::Kit),
        MirrorSlot::Kit(Slot::Socks),
        MirrorSlot::Kit(Slot::Shoes),
        MirrorSlot::TryOn,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Char(CharSlot::Glasses) => "Glasses & lenses",
            Self::Char(c) => c.name(),
            Self::Kit(Slot::Jersey) => "Jersey & colour",
            Self::Kit(Slot::Shorts) => "Shorts & colour",
            Self::Kit(Slot::Socks) => "Socks & colour",
            Self::Kit(Slot::Shoes) => "Shoes & colour",
            Self::Kit(Slot::Gloves) => "Gloves & colour",
            Self::Kit(Slot::Helmet) => "Helmet & colour",
            Self::Kit(s) => s.name(),
            Self::Design(p) => p.name(),
            Self::Pattern => "Jersey designs",
            Self::TryOn => "Try on the bike",
        }
    }

    /// Whether its picker frames the head in a close-up (spec §14 Phase 4,
    /// 4N): the head's and the face's slots.
    pub fn frames_face(self) -> bool {
        self.region().is_some_and(Region::on_the_head)
    }

    /// What its tiles' pictures frame (spec §14 Phase 4, 4N).
    pub fn shot(self) -> ocw_render::thumbs::RiderShot {
        use ocw_render::thumbs::RiderShot;
        match self {
            Self::Char(CharSlot::Glasses | CharSlot::GlassesFrame)
            | Self::Kit(Slot::Glasses | Slot::Lens) => RiderShot::Glasses,
            Self::Char(
                CharSlot::Face
                | CharSlot::Eyes
                | CharSlot::Lips
                | CharSlot::Eyeliner
                | CharSlot::FaceSlider,
            ) => RiderShot::FaceFront,
            Self::Char(CharSlot::Body | CharSlot::Shape) => RiderShot::Figure,
            Self::Char(CharSlot::Moustache | CharSlot::Beard | CharSlot::FacialHairColour) => {
                RiderShot::Beard
            }
            Self::Char(
                CharSlot::Hair | CharSlot::HairColour | CharSlot::Greying | CharSlot::Hairline,
            ) => RiderShot::Hair,
            Self::Char(CharSlot::HairTie) => RiderShot::HairBack,
            Self::Kit(Slot::Shorts) => RiderShot::Legs,
            Self::Kit(Slot::Socks) => RiderShot::Socks,
            Self::Kit(_) if self.region().is_some_and(Region::on_the_head) => RiderShot::Helmet,
            s => match s.region() {
                Some(r) if r.on_the_head() => RiderShot::Face,
                Some(Region::Hands) => RiderShot::Hands,
                Some(Region::Socks | Region::Feet) => RiderShot::Feet,
                _ => RiderShot::Body,
            },
        }
    }

    /// The rider's button it belongs to (the hotspot that opens it, or
    /// the one of its category: the hair colour the hair's, the eye colour
    /// the face's; *Try on the bike*: none).
    pub fn region(self) -> Option<Region> {
        use CharSlot as C;
        if let Some(r) = Region::ALL.into_iter().find(|r| r.slot() == self) {
            return Some(r);
        }
        Some(match self {
            Self::Char(C::Fringe | C::HairColour | C::HairTie | C::Greying | C::Hairline) => {
                Region::Hair
            }
            Self::Char(C::FaceSlider | C::Eyes | C::Lips | C::Eyeliner | C::Age | C::Skin) => {
                Region::Face
            }
            Self::Char(C::GlassesFrame) | Self::Kit(Slot::Lens) => Region::Glasses,
            Self::Char(C::FacialHairColour) => Region::Beard,
            Self::Char(C::Shape) => Region::Body,
            Self::Pattern | Self::Design(DesignPage::Jersey) => Region::Torso,
            Self::Design(DesignPage::Kit) => Region::Legs,
            _ => return None,
        })
    }

    /// The slot by its console name (`workshop.dress jersey-designs`): the
    /// name in lower case with dashes, "&" and what follows dropped.
    pub fn parse(s: &str) -> Option<Self> {
        let want = slug(s);
        Self::ALL.into_iter().find(|m| slug(m.name()) == want)
    }
}

/// "Jersey & colour" → "jersey", "Try on the bike" → "try-on-the-bike".
pub fn slug(s: &str) -> String {
    let s = s.split('&').next().unwrap_or(s).trim().to_lowercase();
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// The rider's buttons in the dressing room – one per category with
/// options (spec 14 Phase 4, 4C *A button for every category*; the user,
/// 2026-12-17: "make sure that every category where the parts go (on the
/// bike/torso) has a blue selectable button"; before, v7.96: six regions):
/// a click or a tap on one opens its category in its region's tab. In
/// `ocw_assets::workshop::RIDER_SPOTS` order (head to feet: the helmet
/// first, the shoes last).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Helmet,
    Cap,
    Hair,
    Glasses,
    Face,
    Moustache,
    Beard,
    /// The jersey (the torso's tab).
    Torso,
    /// The base body and its shape.
    Body,
    /// The gloves.
    Hands,
    /// The shorts.
    Legs,
    Socks,
    /// The shoes.
    Feet,
}

impl Region {
    pub const ALL: [Region; 13] = [
        Region::Helmet,
        Region::Cap,
        Region::Hair,
        Region::Glasses,
        Region::Face,
        Region::Moustache,
        Region::Beard,
        Region::Torso,
        Region::Body,
        Region::Hands,
        Region::Legs,
        Region::Socks,
        Region::Feet,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Helmet => "Helmet",
            Self::Cap => "Cap",
            Self::Hair => "Hair",
            Self::Glasses => "Glasses",
            Self::Face => "Face & eyes",
            Self::Moustache => "Moustache",
            Self::Beard => "Beard",
            Self::Torso => "Jersey",
            Self::Body => "Body",
            Self::Hands => "Gloves",
            Self::Legs => "Shorts",
            Self::Socks => "Socks",
            Self::Feet => "Shoes",
        }
    }

    /// Its `ocw_assets::workshop::RIDER_SPOTS` name (the category).
    pub fn id(self) -> &'static str {
        match self {
            Self::Helmet => "helmet",
            Self::Cap => "cap",
            Self::Hair => "hair",
            Self::Glasses => "glasses",
            Self::Face => "face",
            Self::Moustache => "moustache",
            Self::Beard => "beard",
            Self::Torso => "jersey",
            Self::Body => "body",
            Self::Hands => "gloves",
            Self::Legs => "shorts",
            Self::Socks => "socks",
            Self::Feet => "shoes",
        }
    }

    /// The slot its button opens.
    pub fn slot(self) -> MirrorSlot {
        use CharSlot as C;
        match self {
            Self::Helmet => MirrorSlot::Kit(Slot::Helmet),
            Self::Cap => MirrorSlot::Kit(Slot::Cap),
            Self::Hair => MirrorSlot::Char(C::Hair),
            Self::Glasses => MirrorSlot::Char(C::Glasses),
            Self::Face => MirrorSlot::Char(C::Face),
            Self::Moustache => MirrorSlot::Char(C::Moustache),
            Self::Beard => MirrorSlot::Char(C::Beard),
            Self::Torso => MirrorSlot::Kit(Slot::Jersey),
            Self::Body => MirrorSlot::Char(C::Body),
            Self::Hands => MirrorSlot::Kit(Slot::Gloves),
            Self::Legs => MirrorSlot::Kit(Slot::Shorts),
            Self::Socks => MirrorSlot::Kit(Slot::Socks),
            Self::Feet => MirrorSlot::Kit(Slot::Shoes),
        }
    }

    /// A button on the head (its picker frames the face).
    pub fn on_the_head(self) -> bool {
        matches!(
            self,
            Self::Helmet
                | Self::Cap
                | Self::Hair
                | Self::Glasses
                | Self::Face
                | Self::Moustache
                | Self::Beard
        )
    }

    /// Its slot's index in [`MirrorSlot::ALL`].
    pub fn first_slot(self) -> usize {
        MirrorSlot::ALL
            .iter()
            .position(|s| *s == self.slot())
            .unwrap_or(0)
    }
}

/// The dressing room's tabs (4C *Dressing room*, v7.96; the user,
/// 2026-12-01: "i miss the character editor in the dressing room …
/// link that all onto the torso"): the whole character editor in one tab,
/// then one tab per region of the body – what a click on that part of
/// the rider opens – and *Try on the bike*.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Character,
    Head,
    Face,
    Torso,
    Hands,
    Legs,
    Feet,
    TryOn,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::Character,
        Section::Head,
        Section::Face,
        Section::Torso,
        Section::Hands,
        Section::Legs,
        Section::Feet,
        Section::TryOn,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Character => "Character",
            Self::Head => "Head",
            Self::Face => "Face & eyes",
            Self::Torso => "Torso",
            Self::Hands => "Hands",
            Self::Legs => "Legs",
            Self::Feet => "Feet",
            Self::TryOn => "Try on",
        }
    }

    /// Its slots, in tab order.
    pub fn slots(self) -> &'static [MirrorSlot] {
        use CharSlot as C;
        use MirrorSlot as M;
        match self {
            // Everything of the menu's character editor (4N): body, face,
            // hair, facial hair, glasses.
            Self::Character => &[
                M::Char(C::Body),
                M::Char(C::Shape),
                M::Char(C::Skin),
                M::Char(C::Face),
                M::Char(C::FaceSlider),
                M::Char(C::Age),
                M::Char(C::Eyes),
                M::Char(C::Lips),
                M::Char(C::Eyeliner),
                M::Char(C::Hair),
                M::Char(C::Fringe),
                M::Char(C::HairColour),
                M::Char(C::HairTie),
                M::Char(C::Greying),
                M::Char(C::Hairline),
                M::Char(C::Moustache),
                M::Char(C::Beard),
                M::Char(C::FacialHairColour),
                M::Char(C::Glasses),
                M::Char(C::GlassesFrame),
                M::Kit(Slot::Lens),
            ],
            Self::Head => &[
                M::Kit(Slot::Helmet),
                M::Kit(Slot::Cap),
                M::Char(C::Hair),
                M::Char(C::Fringe),
                M::Char(C::HairColour),
                M::Char(C::HairTie),
                M::Char(C::Greying),
                M::Char(C::Hairline),
            ],
            Self::Face => &[
                M::Char(C::Glasses),
                M::Char(C::GlassesFrame),
                M::Kit(Slot::Lens),
                M::Char(C::Face),
                M::Char(C::FaceSlider),
                M::Char(C::Eyes),
                M::Char(C::Lips),
                M::Char(C::Eyeliner),
                M::Char(C::Age),
                M::Char(C::Skin),
                M::Char(C::Moustache),
                M::Char(C::Beard),
                M::Char(C::FacialHairColour),
            ],
            Self::Torso => &[
                M::Kit(Slot::Jersey),
                M::Pattern,
                M::Design(DesignPage::Jersey),
                M::Char(C::Body),
                M::Char(C::Shape),
            ],
            Self::Hands => &[M::Kit(Slot::Gloves)],
            Self::Legs => &[M::Kit(Slot::Shorts), M::Design(DesignPage::Kit)],
            Self::Feet => &[M::Kit(Slot::Socks), M::Kit(Slot::Shoes)],
            Self::TryOn => &[M::TryOn],
        }
    }

    /// The tab of a button of the body.
    pub fn of_region(r: Region) -> Self {
        match r {
            Region::Helmet | Region::Cap | Region::Hair => Self::Head,
            Region::Glasses | Region::Face | Region::Moustache | Region::Beard => Self::Face,
            Region::Torso | Region::Body => Self::Torso,
            Region::Hands => Self::Hands,
            Region::Legs => Self::Legs,
            Region::Socks | Region::Feet => Self::Feet,
        }
    }

    /// The first button of this tab (the character editor and *Try on*:
    /// none).
    pub fn region(self) -> Option<Region> {
        Region::ALL
            .into_iter()
            .find(|r| Self::of_region(*r) == self)
    }

    /// The tab by its console name ("character", "face", "torso" …).
    pub fn parse(s: &str) -> Option<Self> {
        let want = slug(s);
        Self::ALL
            .into_iter()
            .find(|x| slug(x.name()) == want || (want == "eyes" && *x == Self::Face))
    }
}

/// `l` in jersey design `p` (the newk.it kit comes in its colours).
pub fn with_pattern(l: ocw_core::RiderLook, p: ocw_core::KitPattern) -> ocw_core::RiderLook {
    ocw_core::kit::newkit::on_pattern_change(l.pattern, ocw_core::RiderLook { pattern: p, ..l })
}

/// A jersey design's tile name.
pub fn pattern_name(p: ocw_core::KitPattern) -> String {
    match p {
        ocw_core::KitPattern::Newkit => "newk.it kit (special)".into(),
        ocw_core::KitPattern::Plain => "Plain".into(),
        p => p.name().to_string(),
    }
}

/// The rows of a free character slot; the current choice first is not
/// moved – the picker focuses it ([`Picker::focus_current`]).
pub fn free_rows(slot: CharSlot) -> Vec<Row> {
    slot.choices()
        .into_iter()
        .map(|f| Row {
            part: None,
            kind: Kind::Free(f),
        })
        .collect()
}

/// The pair of cycling glasses worn (4C), if any.
pub fn worn_glasses(cat: &Catalogue, garage: &Garage) -> Option<&'static ocw_core::glasses::Pair> {
    ocw_core::glasses::Pair::of_part(&garage.kit_on(cat, Slot::Glasses)?.id)
}

/// The rows of the glasses' picker (4C *Cycling glasses*): the three free
/// choices, then the pairs that cost hearts, cheapest first – worn, owned
/// or in the shop – always in the same place.
pub fn glasses_rows(cat: &Catalogue, garage: &Garage) -> Vec<Row> {
    let kit = kit_rows(cat, garage, Slot::Glasses);
    let mut out = free_rows(CharSlot::Glasses);
    out.extend(
        cat.kit(Slot::Glasses)
            .into_iter()
            .filter(|p| !p.is_base())
            .filter_map(|p| {
                // The worn or owned item before the shop's.
                kit.iter()
                    .find(|r| r.part.as_deref() == Some(&p.id))
                    .cloned()
            }),
    );
    out
}

/// The rows of kit `slot` (spec 4C): the worn item, owned items, the base
/// item to go back to, the shop (by tier, cheapest first).
pub fn kit_rows(cat: &Catalogue, garage: &Garage, slot: Slot) -> Vec<Row> {
    let mut out = Vec::new();
    let worn = garage.kit.get(slot.id()).copied();
    if let Some(p) = garage.kit_on(cat, slot) {
        out.push(Row {
            part: Some(p.id.clone()),
            kind: Kind::Equipped { item: worn },
        });
    }
    // The kit's own colour (free, looks only, whatever item is worn) is
    // the picker's swatch row above these tiles ([`Swatches`], 4N Q30).
    for it in &garage.items {
        let Some(p) = cat.get(&it.part) else { continue };
        if p.slot != slot || Some(it.id) == worn {
            continue;
        }
        out.push(Row {
            part: Some(p.id.clone()),
            kind: Kind::Owned {
                item: it.id,
                on: None,
            },
        });
    }
    if worn.is_some()
        && let Some(base) = cat.base_kit(slot)
    {
        out.push(Row {
            part: Some(base.id.clone()),
            kind: Kind::Owned { item: 0, on: None },
        });
    }
    // The shop: the paid items and the free ones not taken yet (spec 4C
    // *Free kit items*: free first).
    let mut shop: Vec<&Part> = cat
        .kit(slot)
        .into_iter()
        .filter(|p| p.hearts > 0 || (p.free && !garage.items.iter().any(|i| i.part == p.id)))
        .collect();
    shop.sort_by_key(|p| (!p.free, p.tier, p.hearts));
    out.extend(shop.into_iter().map(|p| Row {
        part: Some(p.id.clone()),
        kind: Kind::Shop,
    }));
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The catalogue id (paint rows: none).
    pub part: Option<String>,
    pub kind: Kind,
}

/// The rows for `bike`'s `slot`.
pub fn rows(cat: &Catalogue, garage: &Garage, bike: &Bike, slot: Slot) -> Vec<Row> {
    if slot.is_kit() {
        return kit_rows(cat, garage, slot);
    }
    if slot == Slot::Paint {
        let now = bike.paint();
        let mut out = vec![Row {
            part: None,
            kind: Kind::Paint(None),
        }];
        out.extend(PALETTE.iter().map(|c| Row {
            part: None,
            kind: Kind::Paint(Some(*c)),
        }));
        // Bare carbon under a clear coat (spec §14 Phase 8 T6).
        out.push(Row {
            part: None,
            kind: Kind::Paint(Some(ocw_core::bike::BARE_CARBON)),
        });
        // The "newk it" livery on the road frames (spec 14 Phase 15, *The
        // "newk it" bike*: the user's design, used with permission).
        if bike.profile().bike() == ocw_core::BikeType::Road {
            out.push(Row {
                part: None,
                kind: Kind::Paint(Some(ocw_core::bike::NEWKIT_LIVERY)),
            });
        }
        // The current colour first.
        if let Some(i) = out.iter().position(|r| r.kind == Kind::Paint(now)) {
            let r = out.remove(i);
            out.insert(0, r);
        }
        return out;
    }
    let mut out = Vec::new();
    let equipped = bike.parts.get(slot.id()).copied();
    if let Some(p) = garage.part_on(cat, bike, slot) {
        out.push(Row {
            part: Some(p.id.clone()),
            kind: Kind::Equipped { item: equipped },
        });
    }
    // Owned parts of this slot that fit, not on this bike.
    for it in &garage.items {
        let Some(p) = cat.get(&it.part) else { continue };
        if p.slot != slot || !fits(p, bike) || Some(it.id) == equipped {
            continue;
        }
        let on = garage.bike_of(it.id).map(|b| b.name().to_string());
        out.push(Row {
            part: Some(p.id.clone()),
            kind: Kind::Owned { item: it.id, on },
        });
    }
    // The base part when something else is on the bike (unequip).
    if equipped.is_some()
        && let Some(base) = match slot {
            Slot::Frame => cat.base_frame(bike.profile()),
            _ => cat.base(slot, bike.profile().bike()),
        }
    {
        out.push(Row {
            part: Some(base.id.clone()),
            kind: Kind::Owned { item: 0, on: None },
        });
    }
    let mut shop: Vec<&Part> = match slot {
        Slot::Frame => cat.frames(bike.profile()),
        _ => cat.for_slot(slot, bike.profile().bike()),
    }
    .into_iter()
    .filter(|p| p.hearts > 0 && fits(p, bike))
    .collect();
    shop.sort_by_key(|p| (p.tier, p.hearts));
    out.extend(shop.into_iter().map(|p| Row {
        part: Some(p.id.clone()),
        kind: Kind::Shop,
    }));
    out
}

/// A colour's name for the paint rows.
pub fn colour_name(c: Option<Rgb>) -> String {
    match c {
        None => "Rider's frame colour".into(),
        Some(ocw_core::bike::BARE_CARBON) => "Bare carbon (clear coat)".into(),
        Some(ocw_core::bike::NEWKIT_LIVERY) => "\"newk it\" livery (flake, unicorn)".into(),
        Some(c) => ocw_core::bike::paint_name(c)
            .map_or_else(|| format!("Custom paint {c}"), str::to_string),
    }
}

/// The row as shown: (left text, right text, locked).
pub fn row_text(cat: &Catalogue, row: &Row, balance: i64) -> (String, String, bool) {
    if let Kind::Paint(c) = row.kind {
        return (colour_name(c), "free".into(), false);
    }
    if let Kind::Free(f) = row.kind {
        return (f.caption(), "free".into(), false);
    }
    let Some(p) = row.part.as_deref().and_then(|id| cat.get(id)) else {
        return ("?".into(), String::new(), false);
    };
    let left = format!("{}  [{}]  {}", p.name, p.tier.name(), grams(p.weight_g));
    // The crankset, cassette and chain of a groupset (spec 4B).
    let with = if cat.is_included(&p.id) {
        ", with the groupset"
    } else {
        ""
    };
    match &row.kind {
        Kind::Equipped { .. } => (left, format!("equipped{with}"), false),
        Kind::Owned { item: 0, .. } => (left, "base part".into(), false),
        Kind::Owned { on: Some(b), .. } => (left, format!("owned, on the {b}{with}"), false),
        Kind::Owned { .. } => (left, format!("owned{with}"), false),
        Kind::Shop => {
            let price = i64::from(p.hearts);
            if p.free || balance >= super::wallet::UNLIMITED / 2 {
                (left, "free".into(), false)
            } else if balance < price {
                (
                    left,
                    format!(
                        "{}  (needs {} more)",
                        hearts(price),
                        hearts(price - balance)
                    ),
                    true,
                )
            } else {
                (left, hearts(price), false)
            }
        }
        Kind::Paint(_) | Kind::Free(_) => {
            unreachable!("handled above")
        }
    }
}

fn grams(g: u32) -> String {
    if g >= 1000 {
        format!("{},{:03} g", g / 1000, g % 1000)
    } else {
        format!("{g} g")
    }
}

/// The part ids that count on `bike` with `part` in its slot (`None`: as
/// it is).
pub fn ids_with(cat: &Catalogue, garage: &Garage, bike: &Bike, part: Option<&Part>) -> Vec<String> {
    let mut ids: Vec<String> = garage
        .riding_ids(bike)
        .into_iter()
        .filter(|id| part.is_none_or(|p| cat.get(id).is_none_or(|q| q.slot != p.slot)))
        .collect();
    if let Some(p) = part
        && !p.is_base()
    {
        ids.push(p.id.clone());
    }
    ids
}

/// The build of `bike` (with `part` in its slot), as the server makes it.
/// The cards are drawn every frame: each build is computed once (the caps
/// take a few hundred steady-state solutions).
pub fn build_with(cat: &Catalogue, garage: &Garage, bike: &Bike, part: Option<&Part>) -> Build {
    type Key = (ocw_core::ProfileId, Vec<String>);
    static BUILDS: std::sync::Mutex<Option<std::collections::HashMap<Key, Build>>> =
        std::sync::Mutex::new(None);
    let mut ids = ids_with(cat, garage, bike, part);
    ids.sort();
    let key = (bike.profile(), ids);
    let mut cache = BUILDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let map = cache.get_or_insert_with(Default::default);
    if map.len() > 512 {
        map.clear();
    }
    map.entry(key)
        .or_insert_with_key(|(profile, ids)| bike_build::build(PartTable::shipped(), *profile, ids))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workshop::wallet::Wallet;
    use ocw_core::ProfileId;

    #[test]
    fn compare_faces_straight_on_and_builds_at_the_same_scale() {
        use ocw_render::thumbs::RiderShot;
        let shot = |s| MirrorSlot::Char(s).shot();
        assert_eq!(shot(CharSlot::Face), RiderShot::FaceFront);
        for slot in [CharSlot::Body, CharSlot::Shape] {
            assert_eq!(shot(slot), RiderShot::Figure);
        }
        assert_eq!(MirrorSlot::Kit(Slot::Jersey).shot(), RiderShot::Body);
    }

    fn cat() -> &'static Catalogue {
        ocw_assets::shipped::catalogue()
    }

    fn wallet() -> Wallet {
        let mut w = Wallet::in_memory();
        w.now_unix = Some(1_794_000_000);
        w.garage("Ann", ProfileId::Road);
        w
    }

    /// The red fedora in the helmet picker (spec 4C *Free kit items*): a
    /// shop row at the top of the shop, "free" and never locked (also at
    /// 0 ♥); once taken it is an owned row.
    #[test]
    fn the_red_fedora_is_a_free_row_of_the_helmet_picker() {
        let id = "helmet.red-fedora.entry";
        let mut w = wallet();
        let g = w.get("Ann").unwrap().clone();
        let bike = g.bike("road").unwrap().clone();
        let shown = rows(cat(), &g, &bike, Slot::Helmet);
        let k = shown
            .iter()
            .position(|r| r.part.as_deref() == Some(id))
            .expect("the fedora's row");
        assert_eq!(shown[k].kind, Kind::Shop);
        // Free first: every shop row above it is a free item too (the
        // Christmas hat, v-next).
        let free = |r: &Row| {
            r.part
                .as_deref()
                .and_then(|p| cat().get(p))
                .is_some_and(|p| p.free)
        };
        let first_paid = shown
            .iter()
            .position(|r| r.kind == Kind::Shop && !free(r))
            .unwrap_or(shown.len());
        assert!(k < first_paid, "free first");
        assert!(shown[..k].iter().filter(|r| r.kind == Kind::Shop).all(free));
        let (left, right, locked) = row_text(cat(), &shown[k], 0);
        assert!(left.starts_with("Red fedora"), "{left}");
        assert_eq!(right, "free");
        assert!(!locked);
        w.buy(cat(), "Ann", "road", id).unwrap();
        let g = w.get("Ann").unwrap();
        let after = rows(cat(), g, &bike, Slot::Helmet);
        assert_eq!(after[0].part.as_deref(), Some(id));
        assert!(matches!(after[0].kind, Kind::Equipped { item: Some(_) }));
        assert!(
            after
                .iter()
                .all(|r| r.kind != Kind::Shop || r.part.as_deref() != Some(id))
        );
    }

    fn picker(w: &Wallet, bike: &str, slot: Slot) -> Vec<Row> {
        let g = w.get("Ann").unwrap();
        rows(cat(), g, g.bike(bike).unwrap(), slot)
    }

    #[test]
    fn groups_equipped_owned_shop_and_only_fitting_parts() {
        let mut w = wallet();
        let r = picker(&w, "road", Slot::Tyres);
        assert!(matches!(r[0].kind, Kind::Equipped { item: None }));
        assert!(cat().get(r[0].part.as_deref().unwrap()).unwrap().is_base());
        let shop: Vec<&Part> = r[1..]
            .iter()
            .map(|r| {
                assert_eq!(r.kind, Kind::Shop);
                cat().get(r.part.as_deref().unwrap()).unwrap()
            })
            .collect();
        assert!(!shop.is_empty());
        assert!(shop.iter().all(|p| p.fits(ocw_core::BikeType::Road)));
        // By tier, then the cheapest first.
        assert!(
            shop.windows(2)
                .all(|w| (w[0].tier, w[0].hearts) <= (w[1].tier, w[1].hearts))
        );
        // MTB tyres are not offered on the road bike.
        assert!(
            r.iter()
                .all(|r| !r.part.as_deref().unwrap().contains("mtb"))
        );
        // After buying: equipped is the item, the base part can come back.
        let id = shop[0].id.clone();
        let item = w.buy(cat(), "Ann", "road", &id).unwrap().item;
        let r = picker(&w, "road", Slot::Tyres);
        assert_eq!(r[0].kind, Kind::Equipped { item: Some(item) });
        assert_eq!(r[1].kind, Kind::Owned { item: 0, on: None });
        // On another bike it is "owned, on the Road – standard".
        let r = picker(&w, "road-aero", Slot::Tyres);
        assert!(
            r.iter()
                .any(|r| matches!(&r.kind, Kind::Owned { item: i, on: Some(_) } if *i == item)),
            "{r:?}"
        );
    }

    #[test]
    fn rows_show_prices_locks_and_states() {
        let w = wallet();
        let r = picker(&w, "road", Slot::Wheels);
        let dear = r.iter().rfind(|r| r.kind == Kind::Shop).unwrap();
        let (_, right, locked) = row_text(cat(), dear, 500);
        assert!(
            locked && right.contains("needs") && right.contains('♥'),
            "{right}"
        );
        let (_, right, locked) = row_text(cat(), &r[0], 500);
        assert_eq!((right.as_str(), locked), ("equipped", false));
    }

    #[test]
    fn the_paints_start_with_the_current_one() {
        let w = wallet();
        let paint = picker(&w, "road", Slot::Paint);
        assert_eq!(
            paint.len(),
            15,
            "the palette, the rider's colour, bare carbon, the \"newk it\" livery"
        );
        assert_eq!(paint[0].kind, Kind::Paint(None), "the current colour first");
    }

    /// Spec 4B: the rows of a groupset's crankset, cassette and chain say
    /// they come with it; they are never offered alone.
    #[test]
    fn the_picker_shows_the_parts_a_groupset_fits() {
        let mut w = wallet();
        w.grant("Ann", 100_000);
        let gs = "groupset.road-electronic.top";
        // The shop never offers a groupset's parts alone.
        for slot in [Slot::Crankset, Slot::Cassette, Slot::Chain] {
            for r in picker(&w, "road", slot) {
                if r.kind == Kind::Shop {
                    assert!(!cat().is_included(r.part.as_deref().unwrap()), "{r:?}");
                }
            }
        }
        w.buy(cat(), "Ann", "road", gs).unwrap();
        let r = picker(&w, "road", Slot::Crankset);
        assert_eq!(r[0].part.as_deref(), Some("crankset.road-race.top"));
        let (_, right, _) = row_text(cat(), &r[0], 0);
        assert_eq!(right, "equipped, with the groupset");
        // Taken off, the crankset is an owned spare.
        w.unequip("Ann", "road", Slot::Groupset).unwrap();
        let r = picker(&w, "road", Slot::Crankset);
        let owned = r
            .iter()
            .find(|r| r.part.as_deref() == Some("crankset.road-race.top"))
            .unwrap();
        assert_eq!(row_text(cat(), owned, 0).1, "owned, with the groupset");
    }

    /// The server's catalogue copy (`ocw_sim::build::PartTable`) and the
    /// workshop's catalogue read the same file the same way: the cards
    /// show what the server applies.
    #[test]
    fn the_server_table_matches_the_catalogue() {
        let table = PartTable::shipped();
        assert_eq!(table.parts().len(), cat().parts.len());
        for p in &cat().parts {
            let s = table.get(&p.id).expect("in the server's table");
            assert_eq!(s.slot, p.slot.id(), "{}", p.id);
            assert_eq!(s.base, p.is_base(), "{}", p.id);
            assert_eq!(s.weight_g, p.weight_g, "{}", p.id);
            assert_eq!(s.fits, p.fits, "{}", p.id);
            assert_eq!(s.profile, p.profile, "{}", p.id);
            assert_eq!(
                (s.rolling, s.aero, s.efficiency),
                (p.rolling, p.aero, p.efficiency),
                "{}",
                p.id
            );
        }
    }

    /// The kit's rows (spec 4C): equipped base, shop with locks; free rows
    /// apply as a `character` line.
    #[test]
    fn kit_and_free_rows() {
        let w = wallet();
        let g = w.get("Ann").unwrap();
        let r = kit_rows(cat(), g, Slot::Helmet);
        assert!(matches!(r[0].kind, Kind::Equipped { item: None }));
        assert_eq!(r[0].part.as_deref(), Some("helmet.road.base"));
        let tt = r
            .iter()
            .find(|r| r.part.as_deref() == Some("helmet.tt.top"))
            .unwrap();
        let (_, right, locked) = row_text(cat(), tt, 400);
        assert!(locked && right.contains("needs 100 ♥ more"), "{right}");
        assert_eq!(Free::Skin(4).line(), "character --skin 5");
        assert_eq!(Free::Glasses(2).apply(Character::default()).glasses, 2);
        let (left, right, _) = row_text(cat(), &free_rows(CharSlot::Skin)[0], 0);
        assert_eq!(
            (left.as_str(), right.as_str()),
            ("Skin tone 1 of 16", "free")
        );
        // Every slot of the corner has a region but Try on the bike.
        for s in MirrorSlot::ALL {
            assert_eq!(s.region().is_none(), s == MirrorSlot::TryOn, "{s:?}");
        }
        for r in Region::ALL {
            assert_eq!(MirrorSlot::ALL[r.first_slot()].region(), Some(r));
        }
    }

    /// The dressing room's tabs (4C *Dressing room*, v7.96; the user,
    /// 2026-12-01: "i miss the character editor in the dressing room …"):
    /// the Character tab holds every choice of the menu's character
    /// editor, every slot is in exactly one region's tab, a click on the
    /// torso opens the jerseys (items with their colour, the designs with
    /// the newk.it kit, the designer), the legs the shorts, the feet the
    /// socks with their colour, the face the glasses with their lenses.
    #[test]
    fn the_dressing_rooms_tabs_hold_the_editor_and_the_kit_by_region() {
        // Every choice of the menu's editor (its tiles, 4N; gone since 4T
        // stage 4) is in the Character tab.
        let tab = Section::Character.slots();
        for c in [
            CharSlot::Body,
            CharSlot::Shape,
            CharSlot::Face,
            CharSlot::Age,
            CharSlot::Skin,
            CharSlot::Glasses,
            CharSlot::Hair,
            CharSlot::HairColour,
            CharSlot::Moustache,
            CharSlot::Beard,
            CharSlot::FacialHairColour,
            CharSlot::FaceSlider,
            CharSlot::Lips,
            CharSlot::Eyeliner,
            CharSlot::HairTie,
        ] {
            assert!(tab.contains(&MirrorSlot::Char(c)), "{c:?}");
        }
        // And the rows of its pages (eyes, grey hair, the hairline).
        for c in [
            CharSlot::Eyes,
            CharSlot::Greying,
            CharSlot::Hairline,
            CharSlot::GlassesFrame,
        ] {
            assert!(tab.contains(&MirrorSlot::Char(c)), "{c:?}");
        }
        // Each slot in one region's tab (and the free ones in Character).
        for s in MirrorSlot::ALL {
            let n = Section::ALL
                .iter()
                .filter(|t| t.region().is_some() && t.slots().contains(&s))
                .count();
            assert_eq!(n, usize::from(s != MirrorSlot::TryOn), "{s:?}");
            if let MirrorSlot::Char(_) = s {
                assert!(tab.contains(&s), "{s:?} in the Character tab");
            }
            // Its button's tab holds it.
            if let Some(r) = s.region() {
                assert!(Section::of_region(r).slots().contains(&s), "{s:?} {r:?}");
            }
        }
        // Each button opens its own category, in its region's tab.
        for r in Region::ALL {
            assert!(Section::of_region(r).slots().contains(&r.slot()), "{r:?}");
            assert_eq!(r.slot().region(), Some(r));
        }
        let first = |r: Region| Section::of_region(r).slots()[0];
        assert_eq!(first(Region::Torso), MirrorSlot::Kit(Slot::Jersey));
        assert!(Section::Torso.slots().contains(&MirrorSlot::Pattern));
        assert_eq!(Region::Legs.slot(), MirrorSlot::Kit(Slot::Shorts));
        assert_eq!(Region::Socks.slot(), MirrorSlot::Kit(Slot::Socks));
        assert_eq!(Region::Feet.slot(), MirrorSlot::Kit(Slot::Shoes));
        assert_eq!(Region::Glasses.slot(), MirrorSlot::Char(CharSlot::Glasses));
        assert_eq!(first(Region::Helmet), MirrorSlot::Kit(Slot::Helmet));
        // The console names.
        assert_eq!(Section::parse("torso"), Some(Section::Torso));
        assert_eq!(Section::parse("Face & eyes"), Some(Section::Face));
        assert_eq!(Section::parse("eyes"), Some(Section::Face));
        assert_eq!(Section::parse("try-on"), Some(Section::TryOn));
        assert_eq!(
            MirrorSlot::parse("jersey-designs"),
            Some(MirrorSlot::Pattern)
        );
        assert_eq!(
            MirrorSlot::parse("socks"),
            Some(MirrorSlot::Kit(Slot::Socks))
        );
        assert_eq!(
            MirrorSlot::parse("glasses"),
            Some(MirrorSlot::Char(CharSlot::Glasses))
        );
        for s in MirrorSlot::ALL {
            assert_eq!(MirrorSlot::parse(&slug(s.name())), Some(s), "{s:?}");
        }
    }

    /// The glasses' picker (4C *Cycling glasses*): the three free choices,
    /// then the pairs cheapest first with their prices, each in the same
    /// place whether in the shop, owned or worn.
    #[test]
    fn the_glasses_picker_goes_on_with_the_pairs_that_cost_hearts() {
        use ocw_core::glasses::PAIRS;
        let mut w = wallet();
        w.grant("Ann", 500);
        let rows = |w: &Wallet| glasses_rows(cat(), w.get("Ann").unwrap());
        let free = GLASSES.len();
        let before = rows(&w);
        assert_eq!(before.len(), free + PAIRS.len());
        assert!(
            before[..free]
                .iter()
                .all(|r| matches!(r.kind, Kind::Free(_)))
        );
        let price: Vec<u32> = before[free..]
            .iter()
            .map(|r| {
                assert_eq!(r.kind, Kind::Shop, "{:?}", r.part);
                cat().get(r.part.as_deref().unwrap()).unwrap().hearts
            })
            .collect();
        assert!(price[0] > 0 && price.is_sorted(), "{price:?}");
        let at = free + 1;
        let row = &before[at];
        let retro = cat().get("glasses.retro.mid").unwrap();
        assert_eq!(row.part.as_deref(), Some(retro.id.as_str()));
        let (left, right, locked) = row_text(cat(), row, 500);
        assert!(left.contains("Retro"), "{left}");
        assert_eq!((right, locked), (hearts(i64::from(retro.hearts)), false));
        assert!(row_text(cat(), row, 10).2, "locked without the hearts");
        let bike = w.get("Ann").unwrap().active_bike().clone();
        // Bought and worn: the same rows, the pair chosen.
        w.buy(cat(), "Ann", &bike.id, &retro.id).unwrap();
        let worn = rows(&w);
        assert_eq!(
            worn.iter().map(|r| &r.part).collect::<Vec<_>>(),
            before.iter().map(|r| &r.part).collect::<Vec<_>>()
        );
        assert!(matches!(worn[at].kind, Kind::Equipped { item: Some(_) }));
        // Taken off: owned.
        w.unequip("Ann", &bike.id, Slot::Glasses).unwrap();
        assert!(matches!(rows(&w)[at].kind, Kind::Owned { .. }));
    }

    /// The editor's choices that were only in the menu: the eye colour,
    /// grey hair, the hairline and the beard's colour – each a
    /// `character` line that the command takes.
    #[test]
    fn the_editors_other_choices_are_character_lines() {
        let c = Character::default();
        for slot in [
            CharSlot::Eyes,
            CharSlot::Greying,
            CharSlot::Hairline,
            CharSlot::FacialHairColour,
            CharSlot::FaceSlider,
            CharSlot::Lips,
            CharSlot::Eyeliner,
            CharSlot::GlassesFrame,
        ] {
            let choices = slot.choices();
            assert!(choices.len() >= 2, "{slot:?}");
            assert!(choices.contains(&slot.current(&c)), "{slot:?}");
            for f in choices {
                let line = f.line();
                let args = line.split_whitespace();
                let m = crate::character::command()
                    .try_get_matches_from(args)
                    .unwrap_or_else(|e| panic!("{line}: {e}"));
                let mut got = c;
                crate::character::apply(&mut got, &m, 75.0, Some(178.0)).unwrap();
                assert_eq!(got, f.apply(c).validated(), "{line}");
            }
        }
    }
}
