//! The part picker (spec §14 Phase 4, 4B *Part picker*, *Compare*,
//! *Actions*), pure: a slot's options in the groups *equipped*, *owned*
//! (spare parts, or on another bike) and *shop* (by tier, cheapest first;
//! only parts that fit), the detail card of the focused row with its
//! effect line, compare with a pinned part, and the action dialogs (Cancel
//! focused). Every action is a console command line, as in the menu.
//!
//! Effects (W3, 4G): the card shows the weight difference, the part's
//! class steps and what it does to the bike's speed at the reference ride
//! (250 W, 75 kg; flat and 6 %), from the build physics the server uses
//! (`ocw_sim::build`, the same pure code and catalogue), capped like the
//! server caps it; the compare card shows the speed difference of the two
//! parts on this bike. Parts count in free ride and *Open* races, not in
//! *Profile* or *Equal* races (the default for races and group rides).
//!
//! The character corner (W4, spec 4C) uses the same picker: the kit slots
//! (jersey … cap) list the worn item, owned and shop items like parts, and
//! the free character slots (body, skin, face, hair, hair colour,
//! glasses) list their choices ([`Kind::Free`], a `character` line, no
//! dialog). The cards show the [`Benefit`] of an item – by speed for aero
//! items (watts at 25 / 35 / 45 km/h), by the climb for light ones.
//!
//! The jersey designer (spec §14 Phase 8 T6, [`super::designer`]) is a
//! picker too: one row per field ([`Kind::Design`]), ← / → change the
//! focused field of a draft look (shown live), Confirm applies it.

use super::wallet::shown as hearts;
use ocw_assets::parts::{Catalogue, Part, Slot};
use ocw_core::Rgb;
use ocw_core::bike::PALETTE;
use ocw_core::character::{
    self as ch, Age, BEARDS, GLASSES, HAIR_COLOURS, HAIR_STYLES, MOUSTACHES, SKIN_TONES,
};
use ocw_core::{BaseBody, BodyShape, Character};
use ocw_sim::build::{self as bike_build, Benefit, Build, PartTable};

use super::designer::{DesignPage, Field};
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

/// The repair buttons of `slot` on `bike` (W6): one per damaged part of
/// the slot the balance covers, and *Repair all* when the bike has more
/// damage than this slot's.
fn repair_buttons(
    cat: &Catalogue,
    garage: &Garage,
    bike: &Bike,
    slot: Slot,
    balance: i64,
) -> Vec<Button> {
    let b = &bike.id;
    let mut out: Vec<Button> = damage_parts(slot)
        .iter()
        .filter(|p| bike.condition(**p) < 1.0)
        .filter_map(|p| {
            let price = repair_quote(cat, garage, bike, *p);
            (i64::from(price) <= balance).then(|| Button {
                label: format!("Repair the {} for {}", p.label(), hearts(i64::from(price))),
                line: Some(format!("workshop.repair {} --bike {b}", p.id())),
            })
        })
        .collect();
    let damaged = bike.damaged();
    let total: u32 = damaged
        .iter()
        .map(|(p, _)| repair_quote(cat, garage, bike, *p))
        .sum();
    if damaged.len() > out.len() && damaged.len() > 1 && i64::from(total) <= balance {
        out.push(Button {
            label: format!("Repair all for {}", hearts(i64::from(total))),
            line: Some(format!("workshop.repair all --bike {b}")),
        });
    }
    out
}

/// What a picker row offers.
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
    /// A field of the jersey designer (Phase 8 T6; free).
    Design(Field),
    /// A jersey design of the dressing room's *Jersey design* tiles
    /// (4C *Dressing room*, v7.96; free): plain, the patterns, the
    /// special newk.it kit.
    Pattern(ocw_core::KitPattern),
    /// The bench catalogue (spec 4D, [`super::bench`]): a page to open.
    Page(super::bench::BenchPage),
    /// A frameset to buy as a new bike (the row's part).
    Frameset,
    /// A complete build: the row's frameset with these parts.
    Build(Vec<String>),
    /// A spare part on the shelf.
    Spare { item: u32 },
    /// A bike to sell whole (garage id).
    SellBike(String),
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
                format!("Face: {}", ocw_client::menu::character::slider_name(v))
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
            Self::Char(
                CharSlot::Glasses
                | CharSlot::GlassesFrame
                | CharSlot::Eyes
                | CharSlot::Lips
                | CharSlot::Eyeliner,
            ) => RiderShot::FaceFront,
            // The kit tiles of the legs (4N Q30 (a)): the shorts from the
            // waist to the knees, the socks with the feet.
            Self::Kit(Slot::Shorts) => RiderShot::Legs,
            Self::Kit(Slot::Socks) => RiderShot::Feet,
            Self::Kit(Slot::Lens) => RiderShot::FaceFront,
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

/// The group a row is shown under.
pub fn group(kind: &Kind) -> &'static str {
    match kind {
        Kind::Equipped { .. } => "Equipped",
        Kind::Owned { .. } => "Owned",
        Kind::Shop => "Shop",
        Kind::Paint(_) => "Paint (free)",
        Kind::Free(_) => "Free choice",
        Kind::Design(_) => "Free design",
        Kind::Pattern(_) => "Jersey designs (free)",
        Kind::Page(_) => "The bench",
        Kind::Frameset => "Framesets – a new bike on a new hook",
        Kind::Build(_) => "Complete builds – one purchase, the sum of the prices",
        Kind::Spare { .. } => "On the shelf",
        Kind::SellBike(_) => "Your bikes bought at the bench",
    }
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
    if let Kind::Design(f) = row.kind {
        return (f.name().into(), "free".into(), false);
    }
    if let Kind::Pattern(p) = row.kind {
        let right = if p == ocw_core::KitPattern::Newkit {
            "free – its colours, your name"
        } else {
            "free"
        };
        return (pattern_name(p), right.into(), false);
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
        Kind::Paint(_) | Kind::Free(_) | Kind::Design(_) | Kind::Pattern(_) => {
            unreachable!("handled above")
        }
        // The bench's rows: `super::bench::row_text`.
        Kind::Page(_)
        | Kind::Frameset
        | Kind::Build(_)
        | Kind::Spare { .. }
        | Kind::SellBike(_) => (left, String::new(), false),
    }
}

fn grams(g: u32) -> String {
    if g >= 1000 {
        format!("{},{:03} g", g / 1000, g % 1000)
    } else {
        format!("{g} g")
    }
}

fn signed_grams(d: i64) -> String {
    match d.cmp(&0) {
        std::cmp::Ordering::Less => format!("−{}", grams(d.unsigned_abs() as u32)),
        std::cmp::Ordering::Equal => "same weight".into(),
        std::cmp::Ordering::Greater => format!("+{}", grams(d as u32)),
    }
}

/// The class line of a part (4G): rolling ±4 % Crr, aero ±0.004 m² CdA,
/// efficiency ±0.3 % per step; kit (spec 4C) in its finer steps: aero
/// ∓0.0008 m², efficiency +0.1 %.
fn classes(p: &Part) -> Vec<String> {
    let mut out = Vec::new();
    if p.rolling != 0 {
        out.push(format!("rolling resistance {:+} %", p.rolling * 4));
    }
    if p.aero != 0 {
        if p.slot.is_kit() {
            out.push(format!(
                "drag {:+.4} m² CdA",
                -f64::from(p.aero) * bike_build::KIT_AERO_STEP_M2
            ));
        } else {
            out.push(format!("drag {:+.3} m² CdA", -f64::from(p.aero) * 0.004));
        }
    }
    if p.efficiency != 0 {
        let step = if p.slot.is_kit() {
            bike_build::KIT_EFFICIENCY_STEP
        } else {
            bike_build::EFFICIENCY_STEP
        };
        out.push(format!(
            "drivetrain {:+.1} %",
            f64::from(p.efficiency) * step * 100.0
        ));
    }
    out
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

/// The physics of a card: the bike as it is and with the part fitted.
#[derive(Debug, Clone)]
pub struct CardPhysics {
    pub now: Build,
    pub with: Build,
}

impl CardPhysics {
    pub fn of(cat: &Catalogue, garage: &Garage, bike: &Bike, part: &Part) -> Self {
        Self {
            now: build_with(cat, garage, bike, None),
            with: build_with(cat, garage, bike, Some(part)),
        }
    }
}

/// The slot's base part on `bike` (frames: the profile's base frameset).
pub fn base_part<'c>(cat: &'c Catalogue, bike: &Bike, slot: Slot) -> Option<&'c Part> {
    match slot {
        Slot::Frame => cat.base_frame(bike.profile()),
        _ => cat.base(slot, bike.profile().bike()),
    }
}

/// A tile's gain (spec 4G *Tiles*): `part` in its slot against the slot's
/// base part, on `bike` as it is (its other parts), within the caps, at
/// the reference ride on the flat and at 6 % – the server's build code
/// (cached builds, [`build_with`]).
pub fn tile_gain(
    cat: &Catalogue,
    garage: &Garage,
    bike: &Bike,
    part: &Part,
) -> Option<bike_build::PartGain> {
    let base = base_part(cat, bike, part.slot)?;
    let mass = bike_build::grams_over_base(PartTable::shipped(), bike.profile(), &part.id)
        .unwrap_or(i64::from(part.weight_g) - i64::from(base.weight_g));
    Some(bike_build::PartGain::between(
        &build_with(cat, garage, bike, Some(base)),
        &build_with(cat, garage, bike, Some(part)),
        mass,
    ))
}

/// Where parts and kit count (the last line of a card).
pub const WHERE_PARTS_COUNT: &str =
    "Counts in free ride and Open races; cosmetic in Profile / Equal races (the default)";

/// "Benefit: …" of going from `from` to `to` (spec 4G, v3.05: aero items
/// by speed, light ones by the climb).
pub fn benefit_line(from: &Build, to: &Build) -> String {
    format!("Benefit: {}", Benefit::between(from, to).line())
}

/// "Bike: 7.42 kg · +1.2 % flat, +1.9 % at 6 % vs stock, capped".
pub fn bike_line(b: &Build) -> String {
    let e = b.effect_from(&Build::stock(b.profile));
    format!(
        "Bike: {:.2} kg · {} vs stock",
        b.params.bike_mass_kg,
        e.line()
    )
}

/// The detail card of `part` against the `equipped` one: the main
/// figures and the effect lines (`physics`: the bike's build now and with
/// the part).
pub fn detail(
    cat: &Catalogue,
    part: &Part,
    equipped: Option<&Part>,
    physics: Option<&CardPhysics>,
) -> Vec<String> {
    let mut out = vec![
        part.name.clone(),
        format!(
            "{} tier · {} · {}",
            part.tier.name(),
            grams(part.weight_g),
            if part.hearts == 0 {
                "free".to_string()
            } else {
                hearts(i64::from(part.hearts))
            }
        ),
    ];
    // The glasses change nothing in the physics (4C): no benefit lines.
    if part.slot == Slot::Glasses {
        out.push(GLASSES_NOTE.into());
        return out;
    }
    if part.slot == Slot::Lens {
        if part.is_base() {
            out.push(FIXED_LENS_NOTE.into());
        } else {
            out.extend(self_tinting_note());
        }
        return out;
    }
    let mut effect = Vec::new();
    if let Some(e) = equipped
        && e.id != part.id
    {
        effect.push(signed_grams(
            i64::from(part.weight_g) - i64::from(e.weight_g),
        ));
    }
    effect.extend(classes(part));
    if !effect.is_empty() {
        out.push(format!("Effect: {}", effect.join(" · ")));
    }
    // Spec 4B: a groupset is fitted with its crankset, cassette and chain.
    let with = included_line(cat, part);
    if !with.is_empty() {
        out.push(with);
    }
    if let Some(ph) = physics {
        let stock = Build::stock(ph.with.profile);
        let shown = if ph.with.parts == ph.now.parts {
            out.push(format!(
                "On the bike now – {}",
                benefit_line(&stock, &ph.with).to_lowercase()
            ));
            Benefit::between(&stock, &ph.with)
        } else {
            out.push(benefit_line(&ph.now, &ph.with));
            Benefit::between(&ph.now, &ph.with)
        };
        // A kit item's score against the standard item of its slot – only
        // when the rest of the bike and kit make it differ from the line
        // above.
        if part.slot.is_kit()
            && !part.is_base()
            && let Some(b) = bike_build::score(PartTable::shipped(), ph.with.profile, &part.id)
            && b.line() != shown.line()
        {
            out.push(format!("Score over the standard item: {}", b.line()));
        }
        out.push(bike_line(&ph.with));
    }
    out.push(WHERE_PARTS_COUNT.into());
    out
}

/// The card of the cycling glasses (4C).
pub const GLASSES_NOTE: &str = "Looks only – changes nothing in the physics; the lens (the row above) and the frame colour are free.";

/// The card of the fixed lenses (4C).
pub const FIXED_LENS_NOTE: &str =
    "One of the nine colours, chosen on the row above the glasses; always free.";

/// The card of the self-tinting lens (4C).
pub fn self_tinting_note() -> [String; 2] {
    [
        "Fits every pair, bought once: clear in the dark and in tunnels, dark in full sun – both ends are shown here.".into(),
        format!(
            "Darkens in {:.0} s, clears in {:.0} s. Looks only; the fixed colours stay free (choosing one takes this lens off).",
            ocw_core::glasses::DARKEN_S,
            ocw_core::glasses::CLEAR_S
        ),
    ]
}

/// A card line's place under the tiles (stable: lines of one rank keep
/// their order): the benefit and the bike first, then the part's figures
/// and its gain against the base part (both on the tile too), the
/// server's word, the classes, the groupset's parts, a kit item's score
/// and where parts count – the renderer leaves out what does not fit
/// (`ocw_render::workshop::fitted_card`; bug 2026-11-17).
pub fn tile_card_rank(line: &str) -> u8 {
    if line.starts_with("Benefit:") || line.starts_with("On the bike now") {
        0
    } else if line.starts_with("Bike:") {
        1
    } else if line.starts_with("Riding now") {
        3
    } else if line.starts_with("Effect:") {
        4
    } else if line.starts_with("Fitted with:") || line.starts_with("Comes with its groupset") {
        5
    } else if line.starts_with("Score over the standard item") {
        6
    } else if line == WHERE_PARTS_COUNT {
        7
    } else {
        2
    }
}

/// The groupset line of a card (spec 4B): "Fitted with: …" for a
/// groupset, "Comes with the groupset …" for its crankset, cassette and
/// chain; empty for other parts.
pub fn included_line(cat: &Catalogue, part: &Part) -> String {
    let inc = cat.included(part);
    if !inc.is_empty() {
        let names: Vec<&str> = inc.iter().map(|p| p.name.as_str()).collect();
        return format!(
            "Fitted with: {} (in the price and weight; the parts they replace go to your spare parts)",
            names.join(" · ")
        );
    }
    if cat.is_included(&part.id) {
        return "Comes with its groupset (in its price and weight): fitted with it, sold with it"
            .into();
    }
    String::new()
}

/// Better / worse in words (never colour alone).
fn better(lower_is_better: bool, a: i64, b: i64) -> &'static str {
    match (a.cmp(&b), lower_is_better) {
        (std::cmp::Ordering::Equal, _) => "same",
        (std::cmp::Ordering::Less, true) | (std::cmp::Ordering::Greater, false) => "better",
        _ => "worse",
    }
}

/// The comparison of the focused part `b` with the pinned `a`
/// (`physics`: the bike's build with `a` and with `b`).
pub fn compare(a: &Part, b: &Part, physics: Option<(&Build, &Build)>) -> Vec<String> {
    let mut out = vec![
        format!("A: {}", a.name),
        format!("B: {}", b.name),
        format!(
            "Weight: {} vs {} – B {}",
            grams(a.weight_g),
            grams(b.weight_g),
            better(true, i64::from(b.weight_g), i64::from(a.weight_g))
        ),
        format!(
            "Price: {} vs {} – B {}",
            hearts(i64::from(a.hearts)),
            hearts(i64::from(b.hearts)),
            better(true, i64::from(b.hearts), i64::from(a.hearts))
        ),
        format!(
            "Rolling: {:+} vs {:+} – B {}",
            a.rolling,
            b.rolling,
            better(true, i64::from(b.rolling), i64::from(a.rolling))
        ),
        format!(
            "Aero: {:+} vs {:+} – B {}",
            a.aero,
            b.aero,
            better(false, i64::from(b.aero), i64::from(a.aero))
        ),
    ];
    if let Some((with_a, with_b)) = physics {
        let e = Benefit::between(with_a, with_b);
        // Better by the speed on the flat and the climb together (0.01 %).
        let score = ((e.flat + e.climb) * 1e4).round() as i64;
        out.push(format!(
            "B against A: {} – B {}",
            e.line(),
            better(false, score, 0)
        ));
    }
    out
}

/// A dialog button: its label and the command line it runs (none: Cancel).
#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    pub label: String,
    pub line: Option<String>,
}

/// An action dialog: Cancel is focused (as for Restart).
#[derive(Debug, Clone, PartialEq)]
pub struct Dialog {
    pub title: String,
    pub text: String,
    pub buttons: Vec<Button>,
    pub focus: usize,
}

impl Dialog {
    pub(crate) fn new(title: String, text: String, mut buttons: Vec<Button>) -> Self {
        buttons.push(Button {
            label: "Cancel".into(),
            line: None,
        });
        let focus = buttons.len() - 1;
        Self {
            title,
            text,
            buttons,
            focus,
        }
    }

    /// Whether one of its buttons buys something.
    pub fn buys(&self) -> bool {
        self.buttons.iter().any(|b| {
            b.line
                .as_deref()
                .is_some_and(|l| l.starts_with("workshop.buy ") || l.starts_with("bikes.buy "))
        })
    }
}

/// The dialog for `row` on `bike` (or `None`: nothing to do, e.g. the
/// equipped base part, or a shop part the balance does not cover).
pub fn dialog(
    cat: &Catalogue,
    garage: &Garage,
    bike: &Bike,
    slot: Slot,
    row: &Row,
    balance: i64,
) -> Option<Dialog> {
    let b = &bike.id;
    if let Kind::Paint(c) = row.kind {
        let arg = c.map_or("default".to_string(), |c| c.to_string());
        return Some(Dialog::new(
            format!("Paint the {}?", bike.name()),
            format!("{} – free.", colour_name(c)),
            vec![Button {
                label: "Paint".into(),
                line: Some(format!("workshop.paint {arg} --bike {b}")),
            }],
        ));
    }
    let p = cat.get(row.part.as_deref()?)?;
    match &row.kind {
        // A free kit item (spec 4C *Free kit items*): taken and worn.
        Kind::Shop if p.free => Some(Dialog::new(
            format!("Wear the {}?", p.name),
            "Free – yours to keep, it changes nothing in the physics.".into(),
            vec![Button {
                label: "Wear".into(),
                line: Some(format!("workshop.buy {} --bike {b}", p.id)),
            }],
        )),
        Kind::Shop => {
            let price = i64::from(p.hearts);
            if balance < price {
                return None;
            }
            let mut text = if balance >= super::wallet::UNLIMITED / 2 {
                "Free in Training mode.".to_string()
            } else {
                format!(
                    "For {}. Balance {} → {}",
                    hearts(price),
                    hearts(balance),
                    hearts(balance - price)
                )
            };
            let inc = cat.included(p);
            if !inc.is_empty() {
                let names: Vec<&str> = inc.iter().map(|p| p.name.as_str()).collect();
                text.push_str(&format!(
                    ". Fitted with its {}; the parts they replace go to your spare parts.",
                    names.join(", ")
                ));
            }
            Some(Dialog::new(
                format!("Buy {}?", p.name),
                text,
                vec![Button {
                    label: "Buy".into(),
                    line: Some(format!("workshop.buy {} --bike {b}", p.id)),
                }],
            ))
        }
        Kind::Owned { item: 0, .. } => Some(Dialog::new(
            format!("Back to the {}?", p.name),
            "The part on the bike goes to your spare parts.".into(),
            vec![Button {
                label: "Fit base part".into(),
                line: Some(format!("workshop.unequip {} --bike {b}", slot.id())),
            }],
        )),
        Kind::Owned { item, on } => {
            let it = garage.item(*item)?;
            let mut text = match on {
                Some(other) => format!("Now on the {other}: it gets its base part back."),
                None => "From your spare parts.".into(),
            };
            let mut buttons = vec![Button {
                label: "Equip".into(),
                line: Some(format!("workshop.equip {item} --bike {b}")),
            }];
            if it.with.is_some() {
                text.push_str(" It came with a groupset and is sold with it.");
            } else {
                if !p.includes.is_empty() {
                    text.push_str(" Its crankset, cassette and chain are fitted with it.");
                }
                text.push_str(&format!(
                    " Selling gives {}.",
                    hearts(i64::from(it.refund()))
                ));
                buttons.push(Button {
                    label: format!("Sell for {}", hearts(i64::from(it.refund()))),
                    line: Some(format!("workshop.sell {item}")),
                });
            }
            Some(Dialog::new(p.name.clone(), text, buttons))
        }
        Kind::Equipped { item: Some(item) } => {
            let it = garage.item(*item)?;
            let unequip = Button {
                label: "Unequip".into(),
                line: Some(format!("workshop.unequip {} --bike {b}", slot.id())),
            };
            // Damage (W6): the condition and the repair first.
            let mut buttons = repair_buttons(cat, garage, bike, slot, balance);
            let damage: String = damage_parts(slot)
                .iter()
                .filter(|d| bike.condition(**d) < 1.0)
                .map(|d| format!("\n{}", repair_line(cat, garage, bike, *d)))
                .collect();
            if it.with.is_some() {
                buttons.push(unequip);
                return Some(Dialog::new(
                    p.name.clone(),
                    format!(
                        "On the bike, with the groupset; it is sold with the groupset.{damage}"
                    ),
                    buttons,
                ));
            }
            let with = if p.includes.is_empty() {
                ""
            } else {
                " Its crankset, cassette and chain come off and are sold with it."
            };
            buttons.extend([
                unequip,
                Button {
                    label: format!("Sell for {}", hearts(i64::from(it.refund()))),
                    line: Some(format!("workshop.sell {item}")),
                },
            ]);
            Some(Dialog::new(
                p.name.clone(),
                format!(
                    "On the bike{}. Selling gives {}.{with}{damage}",
                    if it.ridden() {
                        ", ridden"
                    } else {
                        ", not ridden yet"
                    },
                    hearts(i64::from(it.refund()))
                ),
                buttons,
            ))
        }
        // The base part: only its repair (W6).
        Kind::Equipped { item: None } => {
            let buttons = repair_buttons(cat, garage, bike, slot, balance);
            let lines: Vec<String> = damage_parts(slot)
                .iter()
                .filter(|d| bike.condition(**d) < 1.0)
                .map(|d| repair_line(cat, garage, bike, *d))
                .collect();
            if lines.is_empty() {
                return None;
            }
            let mut text = lines.join("\n");
            if buttons.is_empty() {
                text.push_str(&format!(
                    "\nThe balance ({}) does not cover the repair.",
                    hearts(balance)
                ));
            }
            Some(Dialog::new(
                format!("Repair the {}?", p.name),
                text,
                buttons,
            ))
        }
        Kind::Paint(_)
        | Kind::Free(_)
        | Kind::Design(_)
        | Kind::Pattern(_)
        | Kind::Page(_)
        | Kind::Frameset
        | Kind::Build(_)
        | Kind::Spare { .. }
        | Kind::SellBike(_) => None,
    }
}

/// The picker of one slot: its rows, the focus, the pinned part, the
/// open dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct Picker {
    pub slot: Slot,
    /// A free character slot (the rows are [`Kind::Free`]; `slot` unused,
    /// but [`Slot::Glasses`] for the glasses, whose rows go on with the
    /// pairs that cost hearts, [`glasses_rows`]).
    pub character: Option<CharSlot>,
    pub rows: Vec<Row>,
    pub focus: usize,
    /// The row pinned as *A* for comparing.
    pub pinned: Option<Row>,
    pub dialog: Option<Dialog>,
    /// The jersey designer: its page and the draft look (Phase 8 T6); on
    /// a kit picker the draft of its colour row ([`kit_colour_field`]).
    pub design: Option<(DesignPage, ocw_core::RiderLook)>,
    /// A page of the bench catalogue (spec 4D).
    pub bench: Option<super::bench::BenchPage>,
    /// The swatch row above a kit picker's tiles (shorts, socks, shoes,
    /// gloves; 4N Q30 (a)): the kit's own colours, the selected one shown
    /// live on the rider through `design`'s draft.
    pub swatches: Option<Swatches>,
    /// The look the rider has saved (spec 4R): what the draft goes back to
    /// when the focus leaves a field or a colour, or the pointer leaves.
    /// Set where `design` is; moved on to the draft when a choice is
    /// pressed.
    pub saved_look: Option<ocw_core::RiderLook>,
    /// The race number's on-screen keys are open (4C *Race number*).
    pub keypad: bool,
    /// The race number is being typed: the next digit goes behind the last
    /// one (else it starts a new number).
    pub typing: bool,
}

/// A kit picker's row of colour swatches above its item tiles (spec §14
/// Phase 4, 4N Q30 (a)): the colours of `field` (the standard colour,
/// then the palette) and the focus between the row and the tiles
/// ([`ocw_client::part_tiles::SwatchFocus`]; its `tile` mirrors
/// [`Picker::focus`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Swatches {
    pub field: Field,
    pub colours: Vec<Option<Rgb>>,
    pub focus: ocw_client::part_tiles::SwatchFocus,
    /// The swatch the rider has now (spec 4R: the others are previews
    /// until a press).
    pub saved: usize,
    /// What the standard swatch shows, if not [`Field::standard_colour`]:
    /// the own lens of the glasses worn or focused.
    pub own: Option<Rgb>,
}

impl Swatches {
    /// The row of `field` with the colour of `look` selected.
    pub fn new(field: Field, look: &ocw_core::RiderLook) -> Self {
        let mut colours = field.swatch_colours();
        let now = field.kit_colour(look).flatten();
        // A colour set by `kit.design` (or kept from before) that is not
        // on the palette gets a swatch of its own, selected: else the row
        // showed the standard colour (the designer's pink) as the jersey's.
        if now.is_some() && !colours.contains(&now) {
            colours.push(now);
        }
        let swatch = colours.iter().position(|c| *c == now).unwrap_or(0);
        Self {
            field,
            colours,
            focus: ocw_client::part_tiles::SwatchFocus {
                on_swatches: false,
                swatch,
                tile: 0,
            },
            saved: swatch,
            own: None,
        }
    }

    /// The selected colour (`None`: standard).
    pub fn selected(&self) -> Option<Rgb> {
        self.colours.get(self.focus.swatch).copied().flatten()
    }

    /// The colour a swatch shows (the standard one: the model's own).
    pub fn shown(&self, i: usize) -> Rgb {
        self.colours
            .get(i)
            .copied()
            .flatten()
            .or(self.own)
            .unwrap_or_else(|| self.field.standard_colour())
    }

    /// The name of swatch `i`: "standard (black)", "#1E88E5".
    pub fn name(&self, i: usize) -> String {
        let l = self.field.with_kit_colour(
            ocw_core::RiderLook::default(),
            self.colours.get(i).copied().flatten(),
        );
        self.field.value(&l)
    }
}

/// The colour field of a kit slot (spec 4C: the kit's own colours, looks
/// only): shorts, socks, shoes and gloves; since v7.96 (4C *Dressing
/// room*) the jersey's main colour and the helmet's.
pub fn kit_colour_field(slot: Slot) -> Option<Field> {
    Some(match slot {
        Slot::Jersey => Field::First,
        Slot::Helmet => Field::Helmet,
        Slot::Shorts => Field::Shorts,
        Slot::Socks => Field::Socks,
        Slot::Shoes => Field::Shoes,
        Slot::Gloves => Field::Gloves,
        _ => return None,
    })
}

impl Picker {
    pub fn new(slot: Slot, rows: Vec<Row>) -> Self {
        Self {
            slot,
            character: None,
            rows,
            focus: 0,
            pinned: None,
            dialog: None,
            design: None,
            bench: None,
            swatches: None,
            saved_look: None,
            keypad: false,
            typing: false,
        }
    }

    /// The picker of kit `slot` (spec 4C): its items as tiles and, for
    /// shorts, socks, shoes and gloves, the row of colour swatches above
    /// them (4N Q30 (a)) on a draft of `look`.
    pub fn kit(slot: Slot, rows: Vec<Row>, look: ocw_core::RiderLook) -> Self {
        let field = kit_colour_field(slot);
        Self {
            design: field.map(|_| (DesignPage::Kit, look)),
            swatches: field.map(|f| Swatches::new(f, &look)),
            saved_look: field.map(|_| look),
            ..Self::new(slot, rows)
        }
    }

    /// The focus is on the swatch row.
    pub fn on_swatches(&self) -> bool {
        self.swatches.as_ref().is_some_and(|s| s.focus.on_swatches)
    }

    /// The arrows on a kit picker with a swatch row: between the row and
    /// the tiles, along each; the selected swatch's colour goes on the
    /// draft (shown live on the rider).
    pub fn step_swatched(&mut self, dir: ocw_client::part_tiles::Dir) {
        let n = self.rows.len();
        let focus = self.focus;
        let Some(s) = &mut self.swatches else {
            return self.step_tiles(dir);
        };
        let was_on_row = s.focus.on_swatches;
        s.focus.tile = focus;
        s.focus = s
            .focus
            .step(s.colours.len(), n, ocw_client::part_tiles::COLUMNS, dir);
        self.focus = s.focus.tile;
        self.own_lens();
        let Some(s) = &mut self.swatches else { return };
        // Leaving the colour row puts the rider's colour back (spec 4R).
        if was_on_row && !s.focus.on_swatches {
            s.focus.swatch = s.saved;
        }
        self.sync_swatch();
    }

    /// Swatch `i` focused and selected (the pointer over it, a click).
    pub fn focus_swatch(&mut self, i: usize) {
        if let Some(s) = &mut self.swatches
            && i < s.colours.len()
        {
            s.focus.on_swatches = true;
            s.focus.swatch = i;
        }
        self.sync_swatch();
    }

    /// Tile `i` focused (the swatch row keeps its colour).
    pub fn focus_tile(&mut self, i: usize) {
        self.focus = i;
        if let Some(s) = &mut self.swatches {
            // Leaving the colour row puts the rider's colour back (4R).
            if s.focus.on_swatches {
                s.focus.swatch = s.saved;
            }
            s.focus.on_swatches = false;
            s.focus.tile = i;
        }
        self.own_lens();
        self.sync_swatch();
    }

    /// The swatch row's colour is the rider's now (a press, spec 4R).
    pub fn swatch_chosen(&mut self) {
        if let Some(s) = &mut self.swatches {
            s.saved = s.focus.swatch;
        }
        self.saved_look = self.design.map(|(_, l)| l);
    }

    /// The pointer left the rows or the focus moved off: every preview
    /// ends, the draft shows the rider's saved look again (spec 4R).
    pub fn restore_saved(&mut self) {
        if let Some(s) = &mut self.swatches {
            s.focus.swatch = s.saved;
        }
        if let (Some(saved), Some((_, d))) = (self.saved_look, &mut self.design) {
            *d = saved;
        }
    }

    /// Whether row `i` is what the rider has now (spec 4R: shown ✓ with a
    /// solid frame); the rest of the tiles are previews until pressed.
    pub fn is_chosen(&self, i: usize, look: &ocw_core::RiderLook) -> bool {
        match self.rows.get(i).map(|r| &r.kind) {
            Some(Kind::Equipped { .. }) => true,
            // A worn pair of cycling glasses replaces the free ones.
            Some(Kind::Free(f)) => {
                self.character
                    .is_some_and(|c| c.current(&look.character) == *f)
                    && !self
                        .rows
                        .iter()
                        .any(|r| matches!(r.kind, Kind::Equipped { .. }))
            }
            Some(Kind::Pattern(p)) => look.pattern == *p,
            _ => false,
        }
    }

    /// The row the rider has now, if the tiles tell.
    pub fn chosen_row(&self, look: &ocw_core::RiderLook) -> Option<usize> {
        (0..self.rows.len()).find(|&i| self.is_chosen(i, look))
    }

    /// Row `i` is shown only as a preview now: the focused tile that is
    /// not the rider's choice (spec 4R).
    pub fn is_previewed(&self, i: usize, look: &ocw_core::RiderLook) -> bool {
        self.tiles()
            && i == self.focus
            && !self.on_swatches()
            && !self.is_chosen(i, look)
            && matches!(
                self.rows.get(i).map(|r| &r.kind),
                Some(Kind::Free(_) | Kind::Pattern(_) | Kind::Owned { .. } | Kind::Shop)
            )
    }

    /// The swatch row's selected colour is not the rider's yet (a preview).
    pub fn swatch_previewed(&self) -> bool {
        self.swatches
            .as_ref()
            .is_some_and(|s| s.focus.on_swatches && s.focus.swatch != s.saved)
    }

    /// The designer's focused field in the draft differs from the saved
    /// look (a preview until pressed).
    pub fn field_previewed(&self) -> bool {
        match (self.design_field(), self.design, self.saved_look) {
            (Some(f), Some((_, draft)), Some(saved)) if self.is_designer() => {
                f.value(&draft) != f.value(&saved)
            }
            _ => false,
        }
    }

    /// Something is previewed now (spec 4R): the hint "Press A / Enter /
    /// click to choose" shows.
    pub fn previewing(&self, look: &ocw_core::RiderLook) -> bool {
        self.swatch_previewed()
            || self.field_previewed()
            || (0..self.rows.len()).any(|i| self.is_previewed(i, look))
    }

    /// The draft takes the selected swatch's colour.
    fn sync_swatch(&mut self) {
        if let (Some(s), Some((_, look))) = (&self.swatches, &mut self.design) {
            *look = s.field.with_kit_colour(*look, s.selected());
        }
    }

    /// The jersey designer's own pages (every row a field), not a kit
    /// picker with a colour row.
    pub fn is_designer(&self) -> bool {
        self.design.is_some() && self.swatches.is_none() && !self.slot.is_kit()
    }

    /// The jersey designer's page `page`, its draft starting from `look`.
    pub fn designer(page: DesignPage, look: ocw_core::RiderLook) -> Self {
        let rows = page
            .fields()
            .iter()
            .map(|f| Row {
                part: None,
                kind: Kind::Design(*f),
            })
            .collect();
        Self {
            design: Some((page, look)),
            saved_look: Some(look),
            ..Self::new(Slot::Paint, rows)
        }
    }

    /// The designer's focused field.
    pub fn design_field(&self) -> Option<Field> {
        match self.focused()?.kind {
            Kind::Design(f) => Some(f),
            _ => None,
        }
    }

    /// The focus is on the designer's race number.
    pub fn on_number(&self) -> bool {
        self.is_designer() && self.design_field() == Some(Field::Number)
    }

    /// The draft's race number set with `f` (kept within 0, none, and
    /// [`ocw_core::kit::MAX_RACE_NUMBER`]).
    fn with_number(&mut self, f: impl FnOnce(i32) -> i32) {
        if self.on_number()
            && let Some((_, look)) = &mut self.design
        {
            let max = i32::from(ocw_core::kit::MAX_RACE_NUMBER);
            look.design.number = f(i32::from(look.design.number)).clamp(0, max) as u16;
        }
    }

    /// A digit typed on the race number: the first one starts a new
    /// number, a fourth one is ignored.
    pub fn type_digit(&mut self, d: u8) {
        let fresh = !std::mem::replace(&mut self.typing, true);
        let max = i32::from(ocw_core::kit::MAX_RACE_NUMBER);
        self.with_number(|n| {
            let next = if fresh { 0 } else { n * 10 } + i32::from(d);
            if next > max { n } else { next }
        });
    }

    /// Backspace on the race number: its last digit away.
    pub fn erase_digit(&mut self) {
        self.typing = true;
        self.with_number(|n| n / 10);
    }

    /// No race number.
    pub fn clear_number(&mut self) {
        self.typing = false;
        self.with_number(|_| 0);
    }

    /// ← / → held on the race number: by one, or on to the next ten; it
    /// stops at none and at the highest number.
    pub fn hold_number(&mut self, h: super::input::HoldStep) {
        self.typing = false;
        self.with_number(|n| match (h.tens, h.dir > 0) {
            (true, true) => (n / 10 + 1) * 10,
            (true, false) => (n - 1).div_euclid(10) * 10,
            (false, up) => n + if up { 1 } else { -1 },
        });
    }

    /// The race number's typing ends (its on-screen keys close).
    pub fn end_typing(&mut self) {
        self.keypad = false;
        self.typing = false;
    }

    /// ← / → on the designer: the focused field of the draft.
    pub fn step_design(&mut self, d: i32) {
        let Some(f) = self.design_field() else { return };
        self.typing = false;
        if let Some((_, look)) = &mut self.design {
            *look = f.step(*look, d);
        }
    }

    /// The picker of a free character slot, the current choice focused;
    /// the glasses with their lenses as a colour row (v7.96).
    pub fn character(slot: CharSlot, look: &ocw_core::RiderLook) -> Self {
        let now = &look.character;
        let rows = free_rows(slot);
        let cur = slot.current(now);
        let focus = rows
            .iter()
            .position(|r| r.kind == Kind::Free(cur))
            .unwrap_or(0);
        let lens = (slot == CharSlot::Glasses).then_some(Field::Lens);
        let mut p = Self {
            character: Some(slot),
            focus,
            design: lens.map(|_| (DesignPage::Kit, *look)),
            saved_look: lens.map(|_| *look),
            swatches: lens.map(|f| Swatches::new(f, look)),
            ..Self::new(Slot::Paint, rows)
        };
        if let Some(s) = &mut p.swatches {
            s.focus.tile = focus;
        }
        p.own_lens();
        p
    }

    /// The glasses' picker with its [`glasses_rows`]: the worn pair, or the
    /// free choice, focused.
    pub fn glasses(rows: Vec<Row>, look: &ocw_core::RiderLook) -> Self {
        let mut p = Self {
            slot: Slot::Glasses,
            rows,
            ..Self::character(CharSlot::Glasses, look)
        };
        let at = p.chosen_row(look).unwrap_or(0);
        p.focus_tile(at);
        p.own_lens();
        p
    }

    /// The standard swatch of the lenses shows the own lens of the focused
    /// glasses.
    fn own_lens(&mut self) {
        if self.character != Some(CharSlot::Glasses) {
            return;
        }
        let own = self.focused().and_then(|r| match r.kind {
            Kind::Free(Free::Glasses(2)) => Some(ch::LENSES[0].1),
            Kind::Free(_) => None,
            _ => ocw_core::glasses::Pair::of_part(r.part.as_deref()?).map(|p| p.lens),
        });
        if let Some(s) = &mut self.swatches {
            s.own = own;
        }
    }

    /// The jersey designs (4C *Dressing room*, v7.96): plain, the
    /// patterns and the special newk.it kit as tiles of the rider, the
    /// jersey's colour as the row above; the worn design focused.
    pub fn patterns(look: ocw_core::RiderLook) -> Self {
        let rows: Vec<Row> = ocw_core::KitPattern::ALL
            .iter()
            .map(|p| Row {
                part: None,
                kind: Kind::Pattern(*p),
            })
            .collect();
        let focus = rows
            .iter()
            .position(|r| r.kind == Kind::Pattern(look.pattern))
            .unwrap_or(0);
        let mut s = Swatches::new(Field::First, &look);
        s.focus.tile = focus;
        Self {
            focus,
            design: Some((DesignPage::Jersey, look)),
            saved_look: Some(look),
            swatches: Some(s),
            ..Self::new(Slot::Jersey, rows)
        }
    }

    /// The jersey designs' picker.
    pub fn is_patterns(&self) -> bool {
        self.rows
            .first()
            .is_some_and(|r| matches!(r.kind, Kind::Pattern(_)))
    }

    /// The look the rider shows while this picker is open: the draft of
    /// the designer or the colour row, with the focused jersey design (the
    /// newk.it kit in its colours).
    pub fn draft_look(&self) -> Option<ocw_core::RiderLook> {
        let (_, l) = self.design?;
        Some(match self.focused().map(|r| &r.kind) {
            Some(Kind::Pattern(p)) => with_pattern(l, *p),
            _ => l,
        })
    }

    /// The `kit.design` line of the focused jersey design (with the row's
    /// colour), if this is the jersey designs' picker.
    pub fn pattern_line(&self) -> Option<String> {
        if !self.is_patterns() {
            return None;
        }
        self.draft_look().map(|l| super::designer::line(&l))
    }

    /// The free choice focused (character pickers).
    pub fn preview_free(&self) -> Option<Free> {
        match self.focused()?.kind {
            Kind::Free(f) => Some(f),
            _ => None,
        }
    }

    pub fn focused(&self) -> Option<&Row> {
        self.rows.get(self.focus)
    }

    /// New rows (after a purchase …): the focus stays on the same part.
    pub fn refresh(&mut self, rows: Vec<Row>) {
        let was = self.focused().cloned();
        self.rows = rows;
        self.focus = was
            .and_then(|w| {
                self.rows
                    .iter()
                    .position(|r| r.part == w.part && r.kind == w.kind)
                    .or_else(|| self.rows.iter().position(|r| r.part == w.part))
            })
            .unwrap_or(0)
            .min(self.rows.len().saturating_sub(1));
        self.own_lens();
    }

    /// The rows are tiles (spec 4B *Tiles*): the bike's part slots and its
    /// paint – not the kit, the bench, the character or the designer.
    pub fn tiles(&self) -> bool {
        // The stand's parts and paints (4B) and the mirror's character and
        // kit pickers (4N: the same tile model as the menu's editor; the
        // shorts, socks, shoes and gloves with their swatch row above the
        // tiles, Q30 (a)); the bench's catalogue and the jersey designer
        // stay lists.
        self.bench.is_none() && (self.design.is_none() || self.swatches.is_some())
    }

    /// The mirror's pickers (character and kit): tiles of the rider.
    pub fn of_the_rider(&self) -> bool {
        self.character.is_some() || self.slot.is_kit()
    }

    /// ← / → / ↑ / ↓ on the tiles ([`ocw_client::part_tiles::step`]).
    pub fn step_tiles(&mut self, dir: ocw_client::part_tiles::Dir) {
        self.focus = ocw_client::part_tiles::step(
            self.focus,
            self.rows.len(),
            ocw_client::part_tiles::COLUMNS,
            dir,
        );
    }

    pub fn step(&mut self, d: isize) {
        let n = self.rows.len() as isize;
        if n > 0 {
            self.focus = (self.focus as isize + d).rem_euclid(n) as usize;
        }
    }

    /// Pins the focused row as *A*, or unpins.
    pub fn toggle_pin(&mut self) {
        self.pinned = match self.pinned {
            Some(_) => None,
            None => self.focused().cloned(),
        };
    }

    /// The catalogue part to preview on the bike (paint: none).
    pub fn preview(&self) -> Option<&str> {
        self.focused()?.part.as_deref()
    }

    /// The paint colour to preview (paint rows only).
    pub fn preview_paint(&self) -> Option<Option<Rgb>> {
        match self.focused()?.kind {
            Kind::Paint(c) => Some(c),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workshop::wallet::Wallet;
    use ocw_core::ProfileId;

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
    /// 0 ♥); its dialog wears it; once taken it is an owned row.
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
        let d = dialog(cat(), &g, &bike, Slot::Helmet, &shown[k], 0).expect("a dialog at 0 ♥");
        assert_eq!(d.buttons[0].label, "Wear");
        let line = format!("workshop.buy {id} --bike road");
        assert_eq!(d.buttons[0].line.as_deref(), Some(line.as_str()));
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
        // A locked part has no buy dialog; an affordable one does.
        let g = w.get("Ann").unwrap();
        let b = g.bike("road").unwrap();
        assert!(dialog(cat(), g, b, Slot::Wheels, dear, 500).is_none());
        let d = dialog(cat(), g, b, Slot::Wheels, dear, 1_000_000).unwrap();
        assert_eq!(d.buttons[d.focus].label, "Cancel", "Cancel is focused");
        assert_eq!(
            d.buttons[0].line.as_deref(),
            Some(format!("workshop.buy {} --bike road", dear.part.as_deref().unwrap()).as_str())
        );
        assert!(d.text.contains("Balance 1,000,000 ♥ →"), "{}", d.text);
        // The equipped base part: nothing to do.
        assert!(dialog(cat(), g, b, Slot::Wheels, &r[0], 500).is_none());
    }

    #[test]
    fn every_action_is_a_console_line() {
        let mut w = wallet();
        w.grant("Ann", 100_000);
        let r = picker(&w, "road", Slot::Saddle);
        let shop = r.iter().find(|r| r.kind == Kind::Shop).unwrap().clone();
        let item = w
            .buy(cat(), "Ann", "road", shop.part.as_deref().unwrap())
            .unwrap()
            .item;
        let g = w.get("Ann").unwrap();
        let b = g.bike("road").unwrap();
        let r = picker(&w, "road", Slot::Saddle);
        let lines =
            |d: Dialog| -> Vec<String> { d.buttons.into_iter().filter_map(|b| b.line).collect() };
        assert_eq!(
            lines(dialog(cat(), g, b, Slot::Saddle, &r[0], 0).unwrap()),
            vec![
                "workshop.unequip saddle --bike road".to_string(),
                format!("workshop.sell {item}")
            ]
        );
        assert_eq!(
            lines(dialog(cat(), g, b, Slot::Saddle, &r[1], 0).unwrap()),
            vec!["workshop.unequip saddle --bike road".to_string()]
        );
        let aero = g.bike("road-aero").unwrap();
        let r = rows(cat(), g, aero, Slot::Saddle);
        let owned = r
            .iter()
            .find(|r| matches!(r.kind, Kind::Owned { item: i, .. } if i == item))
            .unwrap();
        assert_eq!(
            lines(dialog(cat(), g, aero, Slot::Saddle, owned, 0).unwrap()),
            vec![
                format!("workshop.equip {item} --bike road-aero"),
                format!("workshop.sell {item}")
            ]
        );
        let paint = rows(cat(), g, b, Slot::Paint);
        assert_eq!(
            paint.len(),
            15,
            "the palette, the rider's colour, bare carbon, the \"newk it\" livery"
        );
        assert_eq!(paint[0].kind, Kind::Paint(None), "the current colour first");
        assert_eq!(
            lines(dialog(cat(), g, b, Slot::Paint, &paint[1], 0).unwrap()),
            vec![format!("workshop.paint {} --bike road", PALETTE[0])]
        );
    }

    /// Spec 4B: the picker shows a groupset's crankset, cassette and chain
    /// (on its card, in the buy dialog, on the rows of those slots), never
    /// offers them alone and sells them only with the groupset.
    #[test]
    fn the_picker_shows_the_parts_a_groupset_fits() {
        let mut w = wallet();
        w.grant("Ann", 100_000);
        let gs = "groupset.road-electronic.top";
        let r = picker(&w, "road", Slot::Groupset);
        let shop = r
            .iter()
            .find(|r| r.part.as_deref() == Some(gs))
            .unwrap()
            .clone();
        {
            let g = w.get("Ann").unwrap();
            let b = g.bike("road").unwrap();
            let d = dialog(cat(), g, b, Slot::Groupset, &shop, 100_000).unwrap();
            assert!(
                d.text
                    .contains("Fitted with its Race 12-speed crankset 52/36"),
                "{}",
                d.text
            );
            let card = detail(cat(), cat().get(gs).unwrap(), None, None);
            assert!(
                card.iter().any(|l| l.starts_with("Fitted with:")
                    && l.contains("12-speed race cassette 11-30")
                    && l.contains("12-speed race chain")),
                "{card:?}"
            );
        }
        // The shop never offers a groupset's parts alone.
        for slot in [Slot::Crankset, Slot::Cassette, Slot::Chain] {
            for r in picker(&w, "road", slot) {
                if r.kind == Kind::Shop {
                    assert!(!cat().is_included(r.part.as_deref().unwrap()), "{r:?}");
                }
            }
        }
        let gid = w.buy(cat(), "Ann", "road", gs).unwrap().item;
        let r = picker(&w, "road", Slot::Crankset);
        assert_eq!(r[0].part.as_deref(), Some("crankset.road-race.top"));
        let (_, right, _) = row_text(cat(), &r[0], 0);
        assert_eq!(right, "equipped, with the groupset");
        let g = w.get("Ann").unwrap();
        let b = g.bike("road").unwrap();
        let card = detail(
            cat(),
            cat().get("crankset.road-race.top").unwrap(),
            None,
            None,
        );
        assert!(
            card.iter()
                .any(|l| l.starts_with("Comes with its groupset")),
            "{card:?}"
        );
        let lines =
            |d: Dialog| -> Vec<String> { d.buttons.into_iter().filter_map(|b| b.line).collect() };
        // Its crankset: unequip only (it is sold with the groupset).
        assert_eq!(
            lines(dialog(cat(), g, b, Slot::Crankset, &r[0], 0).unwrap()),
            vec!["workshop.unequip crankset --bike road".to_string()]
        );
        // The groupset itself: unequip or sell, as any part.
        let r = picker(&w, "road", Slot::Groupset);
        let d = dialog(cat(), g, b, Slot::Groupset, &r[0], 0).unwrap();
        assert!(
            d.text.contains("come off and are sold with it"),
            "{}",
            d.text
        );
        assert_eq!(
            lines(d),
            vec![
                "workshop.unequip groupset --bike road".to_string(),
                format!("workshop.sell {gid}")
            ]
        );
        // Taken off, the crankset is an owned spare without a sell button.
        w.unequip("Ann", "road", Slot::Groupset).unwrap();
        let g = w.get("Ann").unwrap();
        let b = g.bike("road").unwrap();
        let r = picker(&w, "road", Slot::Crankset);
        let owned = r
            .iter()
            .find(|r| r.part.as_deref() == Some("crankset.road-race.top"))
            .unwrap();
        assert_eq!(row_text(cat(), owned, 0).1, "owned, with the groupset");
        let d = dialog(cat(), g, b, Slot::Crankset, owned, 0).unwrap();
        assert_eq!(lines(d).len(), 1, "equip only");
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

    #[test]
    fn detail_compare_and_preview() {
        let w = wallet();
        let r = picker(&w, "road", Slot::Tyres);
        let base = cat().get(r[0].part.as_deref().unwrap()).unwrap();
        let fast = r
            .iter()
            .filter_map(|r| cat().get(r.part.as_deref()?))
            .find(|p| p.rolling < 0)
            .unwrap();
        let g = w.get("Ann").unwrap();
        let b = g.bike("road").unwrap();
        let ph = CardPhysics::of(cat(), g, b, fast);
        let d = detail(cat(), fast, Some(base), Some(&ph));
        assert!(
            d.iter()
                .any(|l| l.starts_with("Effect:") && l.contains("rolling resistance -")),
            "{d:?}"
        );
        // The benefit from the build physics (W3, v3.05): race tyres are
        // lighter and roll better – shown by the climb first.
        let speed = d
            .iter()
            .find(|l| l.starts_with("Benefit: −"))
            .expect("a benefit line");
        assert!(
            speed.contains("% flat") && speed.contains("at 6 %"),
            "{speed}"
        );
        assert!(
            d.iter()
                .any(|l| l.starts_with("Bike: ") && l.contains("kg")),
            "{d:?}"
        );
        assert_eq!(d.last().unwrap(), WHERE_PARTS_COUNT);
        assert!(!d.iter().any(|l| l.contains("W3")), "{d:?}");
        // The equipped base part: what the bike does now.
        let now = CardPhysics::of(cat(), g, b, base);
        assert!(
            detail(cat(), base, Some(base), Some(&now))
                .iter()
                .any(|l| l.starts_with("On the bike now – benefit:"))
        );
        let c = compare(base, fast, Some((&now.with, &ph.with)));
        assert!(
            c.iter()
                .any(|l| l.starts_with("B against A: ") && l.ends_with("B better")),
            "{c:?}"
        );
        let back = compare(fast, base, Some((&ph.with, &now.with)));
        assert!(
            back.iter()
                .any(|l| l.starts_with("B against A: ") && l.ends_with("B worse")),
            "{back:?}"
        );
        assert!(
            c.iter()
                .any(|l| l.starts_with("Rolling") && l.ends_with("B better")),
            "{c:?}"
        );
        assert!(
            c.iter()
                .any(|l| l.starts_with("Price") && l.ends_with("B worse")),
            "{c:?}"
        );
        // Pin, move, unpin; the preview follows the focus.
        let mut p = Picker::new(Slot::Tyres, r.clone());
        assert_eq!(p.preview(), Some(base.id.as_str()));
        p.toggle_pin();
        p.step(1);
        assert_eq!(p.pinned.as_ref(), Some(&r[0]));
        assert_eq!(p.preview(), r[1].part.as_deref());
        p.toggle_pin();
        assert!(p.pinned.is_none());
        p.step(-2);
        assert_eq!(p.focus, r.len() - 1, "wraps");
        // A refresh keeps the focused part.
        let at = p.focused().cloned();
        p.refresh(r.clone());
        assert_eq!(p.focused().cloned(), at);
    }

    /// The kit's cards (spec 4C): kit rows (equipped base, shop with
    /// locks), the kit's own class steps on the effect line, the benefit by
    /// speed, the score line only when it differs; free rows apply as a
    /// `character` line.
    #[test]
    fn kit_cards_and_free_rows() {
        let mut w = wallet();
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
        let b = g.bike("road").unwrap();
        let part = cat().get("helmet.tt.top").unwrap();
        let base = cat().get("helmet.road.base").unwrap();
        let ph = CardPhysics::of(cat(), g, b, part);
        let d = detail(cat(), part, Some(base), Some(&ph));
        assert!(
            d.iter()
                .any(|l| l.starts_with("Effect:") && l.contains("drag -0.0032 m² CdA")),
            "{d:?}"
        );
        assert!(
            d.iter()
                .any(|l| l.starts_with("Benefit: +") && l.contains("W @45 km/h")),
            "{d:?}"
        );
        assert!(
            !d.iter().any(|l| l.starts_with("Score over")),
            "the same as the benefit on a stock bike: {d:?}"
        );
        // With the skinsuit on, the TT helmet's benefit on this rider is
        // capped differently from its score alone: still at most one line each.
        w.grant("Ann", 5000);
        w.buy(cat(), "Ann", "road", "jersey.skinsuit.top").unwrap();
        let g = w.get("Ann").unwrap();
        let shoes = cat().get("shoes.race.top").unwrap();
        let d = detail(
            cat(),
            shoes,
            g.kit_on(cat(), Slot::Shoes),
            Some(&CardPhysics::of(cat(), g, g.bike("road").unwrap(), shoes)),
        );
        assert!(d.iter().any(|l| l.contains("drivetrain +0.1 %")), "{d:?}");
        assert_eq!(d.iter().filter(|l| l.starts_with("Benefit:")).count(), 1);
        // Free rows: the current choice focused, a character line.
        let p = Picker::character(CharSlot::Skin, &ocw_core::RiderLook::default());
        assert_eq!(p.preview_free(), Some(Free::Skin(4)));
        assert_eq!(Free::Skin(4).line(), "character --skin 5");
        assert_eq!(Free::Glasses(2).apply(Character::default()).glasses, 2);
        let (left, right, _) = row_text(cat(), &p.rows[0], 0);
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
        use ocw_client::menu::character::Attr;
        // Every choice of the menu's editor (its tiles) is in the
        // Character tab.
        let tab = Section::Character.slots();
        for a in Attr::ALL {
            let want = match a {
                Attr::Base => CharSlot::Body,
                Attr::Shape => CharSlot::Shape,
                Attr::FaceShape => CharSlot::Face,
                Attr::Age => CharSlot::Age,
                Attr::Skin => CharSlot::Skin,
                Attr::Glasses => CharSlot::Glasses,
                Attr::HairStyle => CharSlot::Hair,
                Attr::HairColour => CharSlot::HairColour,
                Attr::Moustache => CharSlot::Moustache,
                Attr::Beard => CharSlot::Beard,
                Attr::FacialColour => CharSlot::FacialHairColour,
                Attr::FaceSlider => CharSlot::FaceSlider,
                Attr::LipColour => CharSlot::Lips,
                Attr::Eyeliner => CharSlot::Eyeliner,
                Attr::HairTie => CharSlot::HairTie,
            };
            assert!(tab.contains(&MirrorSlot::Char(want)), "{a:?}");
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

    /// The colour rows of the dressing room: the jersey's main colour on
    /// the jerseys, the socks' on the socks, the lenses on the glasses;
    /// each applies as one line, live on the rider before.
    #[test]
    fn jerseys_socks_and_glasses_have_their_colour_rows() {
        use ocw_core::RiderLook;
        let look = RiderLook::default();
        // The jersey: its items with the jersey colour above.
        let mut p = Picker::kit(Slot::Jersey, Vec::new(), look);
        let s = p.swatches.as_ref().unwrap();
        assert_eq!(s.field, Field::First);
        assert_eq!(s.selected(), None, "the standard colour");
        p.focus_swatch(3);
        let draft = p.draft_look().unwrap();
        assert_eq!(draft.jersey, PALETTE[2]);
        assert!(
            Field::First
                .apply_line(&draft)
                .contains(&format!("--jersey {}", PALETTE[2]))
        );
        // The socks: their own colour.
        let mut p = Picker::kit(Slot::Socks, Vec::new(), look);
        p.focus_swatch(5);
        let draft = p.draft_look().unwrap();
        assert_eq!(draft.design.socks, Some(PALETTE[4]));
        assert!(
            Field::Socks
                .apply_line(&draft)
                .contains(&format!("--socks {}", PALETTE[4]))
        );
        // The glasses: sport wrap, round, none – and the lenses.
        let mut p = Picker::character(CharSlot::Glasses, &look);
        let s = p.swatches.as_ref().unwrap();
        assert_eq!(s.field, Field::Lens);
        assert_eq!(s.colours.len(), ocw_core::character::LENSES.len() + 1);
        assert_eq!(
            p.preview_free(),
            Some(Free::Glasses(1)),
            "the worn sport wrap"
        );
        let blue = 1 + ocw_core::character::LENSES
            .iter()
            .position(|(n, _)| *n == "Mirror blue")
            .unwrap();
        p.focus_swatch(blue);
        let draft = p.draft_look().unwrap();
        assert!(ocw_core::character::lens_mirrored(
            draft.character.lens.unwrap()
        ));
        assert_eq!(
            Field::Lens.apply_line(&draft),
            "character --lens mirror-blue"
        );
        p.focus_swatch(0);
        assert_eq!(
            Field::Lens.apply_line(&p.draft_look().unwrap()),
            "character --lens standard"
        );
        assert_eq!(Free::Glasses(1).name(), "Sport wrap (sunglasses)");
    }

    /// The glasses' picker (4C *Cycling glasses*): the three free choices,
    /// then the pairs cheapest first with their prices, each in the same
    /// place whether in the shop, owned or worn; a worn pair is the chosen
    /// one, not the free glasses kept under it; the card says looks only;
    /// the actions are the workshop's lines; the standard lens is the
    /// focused pair's own.
    #[test]
    fn the_glasses_picker_goes_on_with_the_pairs_that_cost_hearts() {
        use ocw_core::glasses::PAIRS;
        let look = ocw_core::RiderLook::default();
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
        let p = Picker::glasses(before.clone(), &look);
        assert_eq!(p.chosen_row(&look), Some(1), "the free sport wrap");
        assert_eq!((p.focus, p.slot), (1, Slot::Glasses));
        // The row, the card and the purchase.
        let at = free + 1;
        let row = &before[at];
        let retro = cat().get("glasses.retro.mid").unwrap();
        assert_eq!(row.part.as_deref(), Some(retro.id.as_str()));
        let (left, right, locked) = row_text(cat(), row, 500);
        assert!(left.contains("Retro"), "{left}");
        assert_eq!((right, locked), (hearts(i64::from(retro.hearts)), false));
        assert!(row_text(cat(), row, 10).2, "locked without the hearts");
        let card = detail(cat(), retro, None, None);
        assert!(card.iter().any(|l| l.contains("Looks only")), "{card:?}");
        assert!(!card.iter().any(|l| l.contains("Benefit")), "{card:?}");
        let g = w.get("Ann").unwrap();
        let bike = g.active_bike().clone();
        let d = dialog(cat(), g, &bike, Slot::Glasses, row, 500).unwrap();
        let line = d.buttons.iter().find_map(|b| b.line.clone()).unwrap();
        assert!(line.starts_with("workshop.buy glasses.retro.mid"), "{line}");
        assert!(dialog(cat(), g, &bike, Slot::Glasses, row, 10).is_none());
        // Bought and worn: the same rows, the pair chosen.
        w.buy(cat(), "Ann", &bike.id, &retro.id).unwrap();
        let worn = rows(&w);
        assert_eq!(
            worn.iter().map(|r| &r.part).collect::<Vec<_>>(),
            before.iter().map(|r| &r.part).collect::<Vec<_>>()
        );
        assert!(matches!(worn[at].kind, Kind::Equipped { item: Some(_) }));
        let mut p = Picker::glasses(worn, &look);
        assert_eq!((p.focus, p.chosen_row(&look)), (at, Some(at)));
        assert_eq!(p.swatches.as_ref().unwrap().shown(0), PAIRS[1].lens);
        p.focus_tile(1);
        assert_eq!(p.swatches.as_ref().unwrap().shown(0), ch::LENSES[1].1);
        assert!(p.is_previewed(1, &look), "the free ones are a preview now");
        // Taken off: owned.
        w.unequip("Ann", &bike.id, Slot::Glasses).unwrap();
        assert!(matches!(rows(&w)[at].kind, Kind::Owned { .. }));
    }

    /// The jersey designs (4C *Dressing room*, v7.96): plain, the
    /// patterns and the newk.it kit as tiles, the worn one focused; the
    /// focused design is the draft (the newk.it kit in its colours), its
    /// line a `kit.design` line.
    #[test]
    fn the_jersey_designs_offer_the_newkit_kit() {
        use ocw_core::{KitPattern, RiderLook};
        let look = RiderLook {
            pattern: KitPattern::Stripes,
            ..RiderLook::default()
        };
        let mut p = Picker::patterns(look);
        assert!(p.is_patterns() && p.tiles() && p.of_the_rider());
        assert_eq!(p.rows.len(), KitPattern::ALL.len());
        assert_eq!(
            p.focused().unwrap().kind,
            Kind::Pattern(KitPattern::Stripes)
        );
        let newkit = p
            .rows
            .iter()
            .position(|r| r.kind == Kind::Pattern(KitPattern::Newkit))
            .expect("the newk.it kit is a jersey design");
        let (left, right, locked) = row_text(cat(), &p.rows[newkit], 0);
        assert!(left.contains("newk.it") && right.starts_with("free") && !locked);
        p.focus_tile(newkit);
        let draft = p.draft_look().unwrap();
        assert_eq!(draft.pattern, KitPattern::Newkit);
        assert_eq!(draft.jersey, ocw_core::kit::newkit::BLACK, "in its colours");
        let line = p.pattern_line().unwrap();
        assert!(line.starts_with("kit.design --pattern newkit"), "{line}");
        // Not a pattern picker: no pattern line.
        assert!(
            Picker::kit(Slot::Jersey, Vec::new(), look)
                .pattern_line()
                .is_none()
        );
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
