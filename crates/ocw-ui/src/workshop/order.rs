//! The simple workshop's order (spec 14 Phase 4, 4T *One simple workshop*,
//! stage 1), pure – no Bevy, no drawing, nothing of it on the screen yet:
//! **three tabs** ([`Tab`]) with at most seven **rows** each ([`RowId`]), a
//! row's **page** of **groups** ([`GroupId`]) with their **choices**
//! ([`What`]), rare groups folded under *More*. Everything is read from the
//! catalogue, the garage and the rider's look; nothing is listed by hand but
//! which group stands on which row ([`RowId::groups`]).
//!
//! - One thing has one place: every item, colour and setting of today's
//!   workshop is one choice of one group (`order_tests`).
//! - A group with nothing to choose is not there, a row without groups
//!   neither ([`page`], [`rows`]).
//! - What a press on a choice does is [`press`], what the page's one button
//!   says and does [`button`], selling and repairing [`sell`] and
//!   [`repairs`], the box under the pictures [`compare`].
//!
//! Every change is a console line, as everywhere in the workshop.
//!
//! The plan's open questions are answered in [`Answers`], its proposal (a)
//! being the default: another answer is a change there and in the one
//! function that reads it.

use ocw_assets::parts::{Catalogue, Part, Slot};
use ocw_core::character as ch;
use ocw_core::kit::MAX_RACE_NUMBER;
use ocw_core::{BikeType, Finish, KitCut, KitPattern, Rgb, RiderLook};

use super::bench;
use super::designer::{self, Field};
use super::picker::{self, CharSlot, Free};
use super::wallet::{Bike, Garage, Item, MAX_BIKES, UNLIMITED, repair_quote};
use ocw_core::hearts::format as hearts;

/// The answers to the plan's open questions that this order depends on
/// (4T Q45, Q46, Q49); the default is the proposal, (a) of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Answers {
    /// Q45 (b): "Buy?" is asked after every price button, also where the
    /// purchase can be undone.
    pub always_ask: bool,
    /// Q46 (b): three rows of clothes instead of seven.
    pub merged_clothes: bool,
    /// Q49 (b): the cassettes and chains of a second gear set under *More*
    /// (and its crank among the cranks).
    pub loose_drivetrain: bool,
}

/// The three tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tab {
    Bike,
    Clothes,
    Rider,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Bike, Tab::Clothes, Tab::Rider];

    pub fn name(self) -> &'static str {
        match self {
            Self::Bike => "Bike",
            Self::Clothes => "Clothes",
            Self::Rider => "Rider",
        }
    }

    /// Its rows, those with nothing to choose included ([`rows`] leaves
    /// them out).
    pub fn rows(self, a: Answers) -> &'static [RowId] {
        use RowId as R;
        match self {
            Self::Bike => &[
                R::MyBikes,
                R::Frame,
                R::Wheels,
                R::Gears,
                R::Handlebar,
                R::Saddle,
                R::Extras,
            ],
            Self::Clothes if a.merged_clothes => &[R::Jersey, R::Below, R::Head],
            Self::Clothes => &[
                R::Helmet,
                R::Glasses,
                R::Jersey,
                R::Gloves,
                R::Shorts,
                R::Socks,
                R::Shoes,
            ],
            Self::Rider => &[R::Profile, R::Body, R::Face, R::Eyes, R::Hair, R::Beard],
        }
    }
}

/// A row of a tab: one line that says what is on, and opens one page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RowId {
    MyBikes,
    Frame,
    Wheels,
    Gears,
    Handlebar,
    Saddle,
    Extras,
    Helmet,
    Glasses,
    Jersey,
    Gloves,
    Shorts,
    Socks,
    Shoes,
    /// Q46 (b): shorts, gloves, socks and shoes on one page.
    Below,
    /// Q46 (b): helmet and glasses on one page.
    Head,
    /// Opens the rider's own page (name, height, weight).
    Profile,
    Body,
    Face,
    Eyes,
    Hair,
    Beard,
}

/// Where a group stands on its page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fold {
    /// In sight.
    Open,
    /// Under the page's last line, "More".
    More,
    /// My bikes: under "+ New bike".
    NewBike,
}

impl RowId {
    pub fn name(self) -> &'static str {
        match self {
            Self::MyBikes => "My bikes",
            Self::Frame => "Frame & paint",
            Self::Wheels => "Wheels & tyres",
            Self::Gears => "Gears",
            Self::Handlebar => "Handlebar",
            Self::Saddle => "Saddle & pedals",
            Self::Extras => "Extras",
            Self::Helmet => "Helmet & cap",
            Self::Glasses => "Glasses",
            Self::Jersey => "Jersey",
            Self::Gloves => "Gloves",
            Self::Shorts => "Shorts",
            Self::Socks => "Socks",
            Self::Shoes => "Shoes",
            Self::Below => "Shorts, gloves, socks & shoes",
            Self::Head => "Helmet & glasses",
            Self::Profile => "Name, height, weight",
            Self::Body => "Body & skin",
            Self::Face => "Face",
            Self::Eyes => "Eyes & lips",
            Self::Hair => "Hair",
            Self::Beard => "Beard",
        }
    }

    /// The console line that opens this row's page elsewhere (the rider's
    /// own page of the menu over the workshop; Back returns to the list).
    pub fn opens(self) -> Option<&'static str> {
        (self == Self::Profile).then_some("menu own-rider")
    }

    /// The groups of its page, in order. **The one table of the order.**
    pub fn groups(self, a: Answers) -> Vec<(GroupId, Fold)> {
        use CharSlot as C;
        use Fold::{More, NewBike, Open};
        use GroupId as G;
        let join = |rows: &[RowId]| rows.iter().flat_map(|r| r.groups(a)).collect();
        let v: &[(G, Fold)] = match self {
            Self::MyBikes => &[
                (G::Bikes, Open),
                (G::OtherParts, Open),
                (G::NewBike, NewBike),
                (G::With, NewBike),
                (G::SpareFrames, NewBike),
            ],
            Self::Frame => &[
                (G::Part(Slot::Frame), Open),
                (G::Paint, Open),
                (G::OwnColour, More),
            ],
            Self::Wheels => &[(G::Part(Slot::Wheels), Open), (G::Part(Slot::Tyres), Open)],
            Self::Gears if a.loose_drivetrain => &[
                (G::Part(Slot::Groupset), Open),
                (G::Part(Slot::Crankset), Open),
                (G::Part(Slot::Cassette), More),
                (G::Part(Slot::Chain), More),
            ],
            Self::Gears => &[
                (G::Part(Slot::Groupset), Open),
                (G::Part(Slot::Crankset), Open),
            ],
            Self::Handlebar => &[
                (G::Part(Slot::Cockpit), Open),
                (G::Part(Slot::BarTape), Open),
            ],
            Self::Saddle => &[
                (G::Part(Slot::Saddle), Open),
                (G::Part(Slot::Seatpost), Open),
                (G::Part(Slot::Pedals), Open),
            ],
            Self::Extras => &[
                (G::Part(Slot::BottleCages), Open),
                (G::Part(Slot::Lights), Open),
                (G::Part(Slot::Computer), Open),
                (G::Part(Slot::Bag), Open),
            ],
            Self::Helmet => &[
                (G::Part(Slot::Helmet), Open),
                (G::Colour(Field::Helmet), Open),
                (G::Part(Slot::Cap), More),
                (G::Finish(Field::HelmetFinish), More),
                (G::HelmetDesign, More),
            ],
            Self::Glasses => &[
                (G::Part(Slot::Glasses), Open),
                (G::Colour(Field::Lens), Open),
                (G::Char(C::GlassesFrame), More),
            ],
            Self::Jersey => &[
                (G::Part(Slot::Jersey), Open),
                (G::Design, Open),
                (G::Colour(Field::First), Open),
                (G::Colour(Field::Second), Open),
                (G::Number, Open),
                (G::Colour(Field::Third), More),
                (G::Cut, More),
            ],
            Self::Gloves => &[
                (G::Part(Slot::Gloves), Open),
                (G::Colour(Field::Gloves), Open),
            ],
            Self::Shorts => &[
                (G::Part(Slot::Shorts), Open),
                (G::Colour(Field::Shorts), Open),
            ],
            Self::Socks => &[
                (G::Part(Slot::Socks), Open),
                (G::Colour(Field::Socks), Open),
            ],
            Self::Shoes => &[
                (G::Part(Slot::Shoes), Open),
                (G::Colour(Field::Shoes), Open),
                (G::Finish(Field::ShoeFinish), Open),
            ],
            Self::Below => return join(&[Self::Shorts, Self::Gloves, Self::Socks, Self::Shoes]),
            Self::Head => return join(&[Self::Helmet, Self::Glasses]),
            Self::Profile => &[],
            Self::Body => &[
                (G::Char(C::Skin), Open),
                (G::Char(C::Body), Open),
                (G::Char(C::Shape), Open),
            ],
            Self::Face => &[
                (G::Char(C::Face), Open),
                (G::Char(C::FaceSlider), Open),
                (G::Char(C::Age), Open),
            ],
            Self::Eyes => &[
                (G::Char(C::Eyes), Open),
                (G::Char(C::Lips), Open),
                (G::Char(C::Eyeliner), Open),
            ],
            Self::Hair => &[
                (G::Char(C::Hair), Open),
                (G::Char(C::HairColour), Open),
                (G::Char(C::Fringe), More),
                (G::Char(C::HairTie), More),
                (G::Char(C::Greying), More),
                (G::Char(C::Hairline), More),
            ],
            Self::Beard => &[
                (G::Char(C::Beard), Open),
                (G::Char(C::Moustache), Open),
                (G::Char(C::FacialHairColour), Open),
            ],
        };
        v.to_vec()
    }
}

/// A group of choices on a page: of them one is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupId {
    /// The rider's bikes: the one pressed is the one ridden.
    Bikes,
    /// The rider's parts that are not on this bike, whatever they are for:
    /// moved here, fitted or sold.
    OtherParts,
    /// The framesets that make a new bike, …
    NewBike,
    /// … with the basic parts or as a full build.
    With,
    /// Owned frames on no bike: each makes a bike.
    SpareFrames,
    /// The items of a bike's or the kit's slot. The glasses' are the free
    /// ones too; the crank's are *standard* (the gear set's own) and those
    /// sold alone.
    Part(Slot),
    Paint,
    /// The rider's own colour: every bike without a paint has it.
    OwnColour,
    /// The jersey's design.
    Design,
    /// A colour of the kit; the lens (with the self-tinting one beside the
    /// colours).
    Colour(Field),
    /// The race number.
    Number,
    /// Matt or glossy: helmet, shoes.
    Finish(Field),
    /// The jersey's design on the helmet too.
    HelmetDesign,
    Cut,
    /// A free choice of the character.
    Char(CharSlot),
}

/// How a group is shown (the plan's four ways to change something are
/// these and the one button).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Small pictures with their names.
    Pictures,
    /// Colour squares, the name of the one that is on beside the title.
    Colours,
    /// A value with − and +.
    Value,
    /// A value on a line.
    Slider,
}

impl GroupId {
    /// Its title on `row`'s page (in the merged rows of Q46 (b) a group says
    /// whose it is).
    pub fn title(self, row: RowId) -> String {
        let merged = matches!(row, RowId::Below | RowId::Head);
        let of = |what: &str, it: &str| {
            if merged {
                format!("{what} {}", it.to_lowercase())
            } else {
                it.to_string()
            }
        };
        match self {
            Self::Bikes => "Your bikes".into(),
            Self::OtherParts => "Spare or on another bike".into(),
            Self::NewBike => "New bike".into(),
            Self::With => "Comes with".into(),
            Self::SpareFrames => "Spare frames".into(),
            Self::Part(Slot::Jersey) => "Type".into(),
            Self::Part(s @ (Slot::Shorts | Slot::Gloves | Slot::Socks | Slot::Shoes)) => {
                if merged {
                    s_name(s).into()
                } else {
                    "Type".into()
                }
            }
            Self::Part(s) => s_name(s).into(),
            Self::Paint => "Paint".into(),
            Self::OwnColour => "Your colour".into(),
            Self::Design => "Design".into(),
            Self::Colour(f) => match f {
                Field::First => "First colour".into(),
                Field::Second => "Second colour".into(),
                Field::Third => "Third colour".into(),
                Field::Lens => "Lens".into(),
                f => of(f.name().trim_end_matches(" colour"), "Colour"),
            },
            Self::Number => "Race number".into(),
            Self::Finish(Field::HelmetFinish) => of("Helmet", "Shine"),
            Self::Finish(_) => of("Shoes", "Shine"),
            Self::HelmetDesign => "Jersey design on it".into(),
            Self::Cut => "Cut".into(),
            Self::Char(c) => match c {
                CharSlot::Hair => "Style".into(),
                CharSlot::HairColour | CharSlot::FacialHairColour => "Colour".into(),
                CharSlot::Body => "Body type".into(),
                CharSlot::Eyeliner => "Eyeliner".into(),
                c => c.name().into(),
            },
        }
    }

    pub fn how(self) -> How {
        use CharSlot as C;
        match self {
            Self::Bikes
            | Self::OtherParts
            | Self::NewBike
            | Self::SpareFrames
            | Self::Part(_)
            | Self::Design => How::Pictures,
            Self::Paint | Self::OwnColour | Self::Colour(_) => How::Colours,
            Self::With | Self::Number | Self::Finish(_) | Self::HelmetDesign | Self::Cut => {
                How::Value
            }
            Self::Char(c) => match c {
                C::Body | C::Shape | C::Face | C::Hair | C::Moustache | C::Beard | C::Glasses => {
                    How::Pictures
                }
                C::Skin
                | C::HairColour
                | C::GlassesFrame
                | C::Eyes
                | C::FacialHairColour
                | C::Lips
                | C::Eyeliner
                | C::HairTie => How::Colours,
                C::Age | C::FaceSlider => How::Slider,
                C::Greying | C::Hairline | C::Fringe => How::Value,
            },
        }
    }
}

/// A slot's title on the new pages.
fn s_name(s: Slot) -> &'static str {
    match s {
        Slot::Frame => "Frame",
        Slot::Groupset => "Gear set",
        Slot::Crankset => "Crank",
        Slot::Cockpit => "Handlebar",
        Slot::BottleCages => "Bottle cage",
        Slot::Computer => "Computer",
        Slot::Shorts => "Shorts",
        s => s.name(),
    }
}

/// One thing that can be chosen.
#[derive(Debug, Clone, PartialEq)]
pub enum What {
    /// An item of the catalogue.
    Part(String),
    /// The crank of the bike's gear set.
    GearSetsCrank,
    /// One of the rider's own parts that is not on this bike (its item).
    Item(u32),
    Paint(Option<Rgb>),
    /// The colour of every bike without a paint.
    OwnColour(Rgb),
    Free(Free),
    Pattern(KitPattern),
    /// A colour of the kit (`None`: the automatic or the item's own one).
    Colour(Field, Option<Rgb>),
    /// The race number (0: none).
    Number(u16),
    Finish(Field, Finish),
    HelmetDesign(bool),
    Cut(KitCut),
    /// A bike of the garage.
    Bike(String),
    /// A frameset as a new bike.
    NewBike(String),
    /// The new bike as a full build.
    With(bool),
    /// A spare frame (its item) as a new bike.
    SpareFrame(u32),
}

/// What a picture says about its choice.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// It is on.
    OnNow,
    /// A free choice of the look: nothing to say.
    Look,
    /// The rider's, not in use (the item; `None`: what every bike and rider
    /// has).
    Yours(Option<u32>),
    /// An item that costs nothing.
    Free,
    /// The rider's, on another bike.
    OnBike {
        item: u32,
        bike: String,
    },
    Price(i64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub what: What,
    /// Its short name.
    pub name: String,
    pub status: Status,
    /// The colour square's colour, if it is one.
    pub swatch: Option<Rgb>,
}

impl Choice {
    /// No colour of its own: none, the automatic or the item's – its square
    /// shows the same colour as another one and needs a mark.
    pub fn is_automatic(&self) -> bool {
        matches!(
            self.what,
            What::Paint(None)
                | What::Colour(_, None)
                | What::Free(
                    Free::GlassesFrame(None)
                        | Free::FacialHairColour(None)
                        | Free::HairTie(0)
                        | Free::Lips(0)
                        | Free::Eyeliner(0)
                )
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub id: GroupId,
    pub fold: Fold,
    pub title: String,
    pub choices: Vec<Choice>,
}

impl Group {
    /// The choice that is on (none: something is on that no choice stands
    /// for, e.g. a fixed colour while the self-tinting lens is worn).
    pub fn on(&self) -> Option<usize> {
        self.choices.iter().position(|c| c.status == Status::OnNow)
    }

    /// Nothing to choose: all there is is on already.
    pub fn is_idle(&self) -> bool {
        self.choices.iter().all(|c| c.status == Status::OnNow)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub row: RowId,
    pub groups: Vec<Group>,
}

impl Page {
    pub fn under(&self, f: Fold) -> impl Iterator<Item = &Group> {
        self.groups.iter().filter(move |g| g.fold == f)
    }

    /// "More: third colour, cut", if something is folded there.
    pub fn more_label(&self) -> Option<String> {
        let names: Vec<String> = self
            .under(Fold::More)
            .map(|g| g.title.to_lowercase())
            .collect();
        (!names.is_empty()).then(|| format!("More: {}", names.join(", ")))
    }
}

/// A row as its tab shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: RowId,
    /// What is on now, in few words.
    pub now: String,
    /// The colour of it, if its page has one.
    pub swatch: Option<Rgb>,
    /// Something here is damaged (the red mark).
    pub damaged: bool,
}

/// Whether the rider may change things here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Access {
    #[default]
    Open,
    /// An account is needed and nobody is signed in: look only.
    SignedOut,
    /// Signed in, no connection: look only.
    Offline,
}

/// What the pages are made from.
#[derive(Clone, Copy)]
pub struct Here<'a> {
    pub cat: &'a Catalogue,
    pub garage: &'a Garage,
    /// The bike being worked on.
    pub bike: &'a Bike,
    /// The rider's look with the character.
    pub look: RiderLook,
    /// The rider's weight: with the height it proposes a body shape.
    pub weight_kg: f64,
    pub balance: i64,
    pub access: Access,
    /// A purchase can be undone (stage 2; not with an account until the
    /// accounts service can give everything back in one request).
    pub undo: bool,
    /// A spare frame can be made a bike (not with an account yet).
    pub hang_frames: bool,
    /// Another frame can go on a bike. With an account a frame is a bike of
    /// its own: it is bought under *New bike* and stays on its bike.
    pub swap_frames: bool,
    /// The account has not answered the last purchase, sale or repair:
    /// until then nothing else is paid.
    pub waiting: bool,
    /// What is being tried on, and whether the new bike is a full build.
    pub tried: Option<&'a What>,
    pub full_build: bool,
    pub answers: Answers,
}

impl Here<'_> {
    /// Training mode (spec 3.2.4 Q4): every part is there for nothing, and
    /// nothing is said about hearts.
    pub fn no_hearts(&self) -> bool {
        self.balance >= UNLIMITED / 2
    }

    /// What giving something back is called.
    pub fn sell_word(&self) -> &'static str {
        if self.no_hearts() { "Remove" } else { "Sell" }
    }

    fn price(&self, hearts: u32) -> Status {
        if hearts == 0 || self.no_hearts() {
            Status::Free
        } else {
            Status::Price(i64::from(hearts))
        }
    }

    /// The item of `part` the rider would take: a spare one, else one on
    /// another bike.
    fn owned(&self, part: &str) -> Option<&Item> {
        let here = |i: &Item| {
            let b = self.garage.bike_of(i.id);
            b.is_some_and(|b| b.id == self.bike.id)
        };
        self.garage
            .items
            .iter()
            .filter(|i| i.part == part && !here(i))
            // (A bought bike's frame stays on it: another one is bought.)
            .filter(|i| self.garage.bike_of_frame(i.id).is_none())
            .min_by_key(|i| self.elsewhere(i).is_some())
    }

    /// The other bike that would lose a part if `item` came here: the one
    /// it is on, or that has a crank, cassette or chain of this gear set.
    fn elsewhere(&self, item: &Item) -> Option<&Bike> {
        std::iter::once(item)
            .chain(self.garage.with_groupset(item.id))
            .filter_map(|i| self.garage.bike_of(i.id))
            .find(|b| b.id != self.bike.id)
    }

    /// What a press on the owned `item` means: put on, or – never at once –
    /// taken off another bike.
    fn owned_status(&self, item: &Item) -> Status {
        match self.elsewhere(item) {
            Some(b) => Status::OnBike {
                item: item.id,
                bike: self.garage.label(self.cat, b),
            },
            None => Status::Yours(Some(item.id)),
        }
    }

    /// The rider's part `item`, if it can go on this bike.
    fn fitting(&self, item: u32) -> Option<&Part> {
        let p = self.cat.get(&self.garage.item(item)?.part)?;
        (p.slot != Slot::Frame && super::wallet::fits(p, self.bike)).then_some(p)
    }

    fn part_status(&self, p: &Part) -> Status {
        let on = if p.slot.is_kit() {
            self.garage.kit_on(self.cat, p.slot)
        } else {
            self.garage.part_on(self.cat, self.bike, p.slot)
        };
        if on.is_some_and(|o| o.id == p.id) {
            return Status::OnNow;
        }
        if let Some(i) = self.owned(&p.id) {
            return self.owned_status(i);
        }
        if p.is_base() {
            return Status::Yours(None);
        }
        self.price(p.hearts)
    }

    /// The pair of cycling glasses worn or tried on.
    fn pair(&self) -> Option<&'static ocw_core::glasses::Pair> {
        match self.tried {
            Some(What::Part(id)) if ocw_core::glasses::Pair::of_part(id).is_some() => {
                ocw_core::glasses::Pair::of_part(id)
            }
            Some(What::Free(Free::Glasses(_))) => None,
            _ => picker::worn_glasses(self.cat, self.garage),
        }
    }

    /// The crank of the bike's gear set: its item, if it is not the stock
    /// one.
    fn gear_sets_crank(&self) -> Option<&Item> {
        let set = self.garage.equipped(&self.bike.id, Slot::Groupset)?;
        self.garage.with_groupset(set.id).find(|i| {
            self.cat
                .get(&i.part)
                .is_some_and(|p| p.slot == Slot::Crankset)
        })
    }
}

/// A free choice's name where the group's title says what it is ("Oval",
/// not "Face: Oval").
fn free_name(f: Free) -> String {
    match f {
        Free::Base(b) => b.name().replace('-', " "),
        Free::Skin(i) => format!("Tone {}", i + 1),
        Free::Glasses(1) => "Sport wrap".into(),
        Free::GlassesFrame(None) => "The pair's own".into(),
        Free::Greying(on) | Free::Fringe(on) => if on { "Yes" } else { "No" }.into(),
        Free::FacialHairColour(None) => "Like the hair".into(),
        Free::Beard(2) => "Short stubble".into(),
        Free::Age(a) => {
            let id = a.id();
            id[..1].to_uppercase() + &id[1..]
        }
        f => {
            let n = f.name();
            let n = n.split_once(": ").map_or(n.as_str(), |(_, x)| x);
            if n.starts_with('#') {
                "Your own".into()
            } else {
                n.to_string()
            }
        }
    }
}

/// The colour a free choice stands for.
fn free_swatch(f: Free, here: &Here) -> Option<Rgb> {
    let c = f.apply(here.look.character);
    Some(match f {
        Free::Skin(_) => c.skin_colour(),
        Free::HairColour(h) => h,
        Free::FacialHairColour(h) => h.unwrap_or_else(|| c.hair_shown()),
        Free::Eyes(_) => c.eye_colour(),
        Free::Lips(_) => c.lip_colour(),
        Free::Eyeliner(_) => c.liner_colour().unwrap_or_else(|| c.skin_colour()),
        Free::HairTie(_) => c.hair_tie_colour(),
        Free::GlassesFrame(g) => {
            g.unwrap_or(here.pair().unwrap_or(&ocw_core::glasses::PAIRS[0]).frame)
        }
        _ => return None,
    })
}

fn colour_name(f: Field, c: Option<Rgb>) -> String {
    match (f, c) {
        (Field::Second, None) => "Automatic".into(),
        (Field::Third, None) => "None".into(),
        (Field::Lens, None) => "The pair's own".into(),
        (_, None) => "Standard".into(),
        (Field::Lens, Some(c)) => ch::lens_name(c).unwrap_or("Your own").into(),
        (_, Some(c)) => ocw_core::bike::paint_name(c).unwrap_or("Your own").into(),
    }
}

/// The colour of `f` in `l` as [`What::Colour`] names it: the jersey and the
/// helmet always have one, the others may have the standard (`None`).
fn colour_on(f: Field, l: &RiderLook) -> Option<Rgb> {
    match f {
        Field::First => Some(l.jersey),
        Field::Helmet => Some(l.helmet),
        Field::Second => l.design.second,
        Field::Third => l.design.third,
        f => f.kit_colour(l).flatten(),
    }
}

fn with_colour(f: Field, mut l: RiderLook, c: Option<Rgb>) -> RiderLook {
    match f {
        Field::Second => l.design.second = c,
        Field::Third => l.design.third = c,
        f => return f.with_kit_colour(l, c),
    }
    l
}

/// What a colour square shows.
fn colour_shown(f: Field, c: Option<Rgb>, here: &Here) -> Rgb {
    let l = with_colour(f, here.look, c);
    match f {
        Field::Second => l.kit_colours()[1],
        Field::Third => l.kit_colours()[2],
        Field::Lens => c
            .or_else(|| here.pair().map(|p| p.lens))
            .unwrap_or_else(|| f.standard_colour()),
        f => c.unwrap_or_else(|| f.standard_colour()),
    }
}

/// The choices of a group.
pub fn choices(here: &Here, id: GroupId) -> Vec<Choice> {
    let look = |what: What, name: String, on: bool, swatch: Option<Rgb>| Choice {
        what,
        name,
        status: if on { Status::OnNow } else { Status::Look },
        swatch,
    };
    let part = |p: &Part| Choice {
        what: What::Part(p.id.clone()),
        name: p.short_name().to_string(),
        status: here.part_status(p),
        swatch: None,
    };
    let (cat, garage, bike) = (here.cat, here.garage, here.bike);
    match id {
        GroupId::Bikes => garage
            .bikes
            .iter()
            .map(|b| Choice {
                what: What::Bike(b.id.clone()),
                name: garage.label(cat, b),
                status: if b.id == bike.id {
                    Status::OnNow
                } else {
                    Status::Yours(None)
                },
                swatch: None,
            })
            .collect(),
        // (What came with a gear set moves and is sold with it; a frame is
        // its bike. A frame on no bike makes one, below – or, where it
        // cannot, is sold here.)
        GroupId::OtherParts => garage
            .items
            .iter()
            .filter(|i| i.with.is_none())
            .filter(|i| garage.bike_of(i.id).is_none_or(|b| b.id != bike.id))
            .filter_map(|i| Some((i, cat.get(&i.part)?)))
            .filter(|(i, p)| match p.slot {
                Slot::Frame => !here.hang_frames && garage.bike_of(i.id).is_none(),
                s => !s.is_kit(),
            })
            .map(|(i, p)| Choice {
                what: What::Item(i.id),
                name: p.short_name().to_string(),
                status: match garage.bike_of(i.id) {
                    Some(b) => Status::OnBike {
                        item: i.id,
                        bike: garage.label(cat, b),
                    },
                    None => here.owned_status(i),
                },
                swatch: None,
            })
            .collect(),
        GroupId::NewBike => BikeType::ALL
            .into_iter()
            .flat_map(|t| bench::framesets(cat, t))
            .map(|f| Choice {
                what: What::NewBike(f.id.clone()),
                name: f.short_name().to_string(),
                status: here.price(new_bike_price(here, f) as u32),
                swatch: None,
            })
            .collect(),
        GroupId::With => [false, true]
            .map(|full| {
                let name = if full { "Full build" } else { "Basic parts" };
                look(What::With(full), name.into(), full == here.full_build, None)
            })
            .into(),
        GroupId::SpareFrames if !here.hang_frames => Vec::new(),
        GroupId::SpareFrames => garage
            .spare_frames(cat)
            .into_iter()
            .map(|(item, p)| Choice {
                what: What::SpareFrame(item),
                name: p.short_name().to_string(),
                status: Status::Yours(Some(item)),
                swatch: None,
            })
            .collect(),
        GroupId::Part(Slot::Glasses) => {
            let pair = picker::worn_glasses(cat, garage).is_some();
            CharSlot::Glasses
                .choices()
                .into_iter()
                .map(|f| {
                    let on = !pair && CharSlot::Glasses.current(&here.look.character) == f;
                    look(What::Free(f), free_name(f), on, None)
                })
                .chain(
                    cat.kit(Slot::Glasses)
                        .into_iter()
                        .filter(|p| !p.is_base())
                        .map(part),
                )
                .collect()
        }
        GroupId::Part(Slot::Crankset) => {
            let on = garage.part_on(cat, bike, Slot::Crankset).map(|p| &p.id);
            let own = here.gear_sets_crank().map_or_else(
                || {
                    cat.base(Slot::Crankset, bike.profile().bike())
                        .map(|p| &p.id)
                },
                |i| Some(&i.part),
            );
            let standard = Choice {
                what: What::GearSetsCrank,
                name: "Standard".into(),
                status: if on == own {
                    Status::OnNow
                } else {
                    here.gear_sets_crank()
                        .map_or(Status::Yours(None), |i| here.owned_status(i))
                },
                swatch: None,
            };
            let sold = cat
                .for_slot(Slot::Crankset, bike.profile().bike())
                .into_iter()
                .filter(|p| {
                    let second_set = here.answers.loose_drivetrain
                        && Some(&p.id) != own
                        && garage.items.iter().any(|i| i.part == p.id);
                    !p.is_base() && (!cat.is_included(&p.id) || second_set)
                });
            std::iter::once(standard).chain(sold.map(part)).collect()
        }
        // Q49 (b): what the rider owns of them.
        GroupId::Part(s @ (Slot::Cassette | Slot::Chain)) => cat
            .for_slot(s, bike.profile().bike())
            .into_iter()
            .filter(|p| p.is_base() || garage.items.iter().any(|i| i.part == p.id))
            .map(part)
            .collect(),
        GroupId::Part(s) if s.is_kit() => cat.kit(s).into_iter().map(part).collect(),
        GroupId::Part(s) => {
            let all = if s == Slot::Frame {
                cat.frames(bike.profile())
            } else {
                cat.for_slot(s, bike.profile().bike())
            };
            // (A bought bike has no basic frame to go back to.)
            let own = |p: &&Part| s != Slot::Frame || bike.starter || !p.is_base();
            let now = |p: &&Part| here.part_status(p) == Status::OnNow;
            all.into_iter()
                .filter(|p| own(p) || now(p))
                .map(part)
                .filter(|c| s != Slot::Frame || here.swap_frames || c.status == Status::OnNow)
                .collect()
        }
        GroupId::Paint => {
            let now = bike.paint();
            let own = here.look.frame;
            let mut all: Vec<Option<Rgb>> = std::iter::once(None)
                .chain(ocw_core::bike::PALETTE.map(Some))
                .chain([Some(ocw_core::bike::BARE_CARBON)])
                .collect();
            if bike.profile().bike() == BikeType::Road {
                all.push(Some(ocw_core::bike::NEWKIT_LIVERY));
            }
            if !all.contains(&now) {
                all.push(now);
            }
            all.into_iter()
                .map(|c| {
                    let name = match c {
                        None => "Your colour",
                        Some(ocw_core::bike::NEWKIT_LIVERY) => "newk it",
                        // (The folding bike comes in a blue of its own.)
                        c if c == bike.profile().default_paint() => "Factory blue",
                        Some(c) => ocw_core::bike::paint_name(c).unwrap_or("Your own"),
                    };
                    look(
                        What::Paint(c),
                        name.into(),
                        c == now,
                        Some(c.unwrap_or(own)),
                    )
                })
                .collect()
        }
        GroupId::OwnColour => {
            let now = here.look.frame;
            let mut all: Vec<Rgb> = ocw_core::bike::PALETTE.into();
            if !all.contains(&now) {
                all.push(now);
            }
            all.into_iter()
                .map(|c| {
                    let name = ocw_core::bike::paint_name(c).unwrap_or("Your own");
                    look(What::OwnColour(c), name.into(), c == now, Some(c))
                })
                .collect()
        }
        GroupId::Design => KitPattern::ALL
            .map(|p| {
                let name = match p {
                    KitPattern::Band => "Band",
                    p => p.name(),
                };
                look(What::Pattern(p), name.into(), here.look.pattern == p, None)
            })
            .into(),
        GroupId::Colour(f) => {
            let now = colour_on(f, &here.look);
            // The self-tinting lens takes the fixed colours' place.
            let tinting = f == Field::Lens && garage.kit.contains_key(Slot::Lens.id());
            let mut all = f.swatch_colours();
            // The jersey and the helmet have a colour, never none.
            if matches!(f, Field::First | Field::Helmet) {
                all.retain(Option::is_some);
            }
            if !all.contains(&now) {
                all.push(now);
            }
            let mut v: Vec<Choice> = all
                .into_iter()
                .map(|c| {
                    look(
                        What::Colour(f, c),
                        colour_name(f, c),
                        c == now && !tinting,
                        Some(colour_shown(f, c, here)),
                    )
                })
                .collect();
            if f == Field::Lens {
                v.extend(
                    cat.kit(Slot::Lens)
                        .into_iter()
                        .filter(|p| !p.is_base())
                        .map(part),
                );
            }
            v
        }
        GroupId::Number => (0..=MAX_RACE_NUMBER)
            .map(|n| {
                let name = if n == 0 { "None".into() } else { n.to_string() };
                look(What::Number(n), name, here.look.design.number == n, None)
            })
            .collect(),
        GroupId::Finish(f) => {
            let now = match f {
                Field::ShoeFinish => here.look.design.shoe_finish,
                _ => here.look.design.helmet_finish,
            };
            [(Finish::Gloss, "Glossy"), (Finish::Matte, "Matt")]
                .map(|(x, name)| look(What::Finish(f, x), name.into(), x == now, None))
                .into()
        }
        GroupId::HelmetDesign => [false, true]
            .map(|on| {
                let name = if on { "Yes" } else { "No" };
                let now = here.look.design.helmet_pattern == on;
                look(What::HelmetDesign(on), name.into(), now, None)
            })
            .into(),
        GroupId::Cut => KitCut::ALL
            .map(|c| {
                let name = match c {
                    KitCut::Auto => "Automatic",
                    KitCut::Standard => "Standard",
                    KitCut::Women => "Women's",
                };
                look(What::Cut(c), name.into(), here.look.design.cut == c, None)
            })
            .into(),
        // Only a pair of cycling glasses has a frame of another colour.
        GroupId::Char(CharSlot::GlassesFrame) if here.pair().is_none() => Vec::new(),
        GroupId::Char(c) => {
            let now = c.current(&here.look.character);
            let mut all = c.choices();
            if !all.contains(&now) {
                all.push(now);
            }
            all.into_iter()
                .map(|f| {
                    let name = match f {
                        // What the age proposes, by name.
                        Free::Hairline(None) => {
                            let l = here.look.character;
                            let h = ch::proposed_hairline(l.base, l.age);
                            format!("By age: {}", h.name().to_lowercase())
                        }
                        f => free_name(f),
                    };
                    look(What::Free(f), name, f == now, free_swatch(f, here))
                })
                .collect()
        }
    }
}

/// The page of `row`: its groups with something to choose, or to repair.
pub fn page(here: &Here, row: RowId) -> Page {
    let groups = row
        .groups(here.answers)
        .into_iter()
        .map(|(id, fold)| Group {
            id,
            fold,
            title: id.title(row),
            choices: choices(here, id),
        })
        .filter(|g| !g.is_idle() || damaged(here, g.id))
        .collect();
    Page { row, groups }
}

/// Whether the parts of a group are damaged.
fn damaged(here: &Here, id: GroupId) -> bool {
    matches!(id, GroupId::Part(s) if picker::slot_damage(here.bike, s).is_some())
}

/// The rows of `tab` as shown: those with something to choose.
pub fn rows(here: &Here, tab: Tab) -> Vec<Row> {
    tab.rows(here.answers)
        .iter()
        .filter_map(|&id| {
            let p = page(here, id);
            // (A square takes some of the line's room.)
            let swatch = p
                .under(Fold::Open)
                .find(|g| g.id.how() == How::Colours)
                .and_then(|g| g.choices[g.on()?].swatch);
            let now = now(here, &p, now_letters(swatch.is_some()));
            (id.opens().is_some() || !p.groups.is_empty()).then(|| Row {
                id,
                // (No beard has no colour.)
                swatch: swatch.filter(|_| now != NOTHING),
                now,
                damaged: p.groups.iter().any(|g| damaged(here, g.id)),
            })
        })
        .collect()
}

/// Nothing of it is on.
const NOTHING: &str = "None";

/// The letters a row's second line has room for, beside a colour square or
/// alone (the list as drawn: `ocw_render::workshop_page::row_letters`, held
/// together by a test).
pub const fn now_letters(square: bool) -> usize {
    if square { 22 } else { 27 }
}

/// The letters the word under a picture has room for (a card of four on a
/// phone of 360 px; `ocw_render::workshop_page::word_letters`).
pub const WORD_LETTERS: usize = 10;

/// `text` in at most `letters`, cut with "…".
fn cut(text: &str, letters: usize) -> String {
    if text.chars().count() <= letters {
        return text.to_string();
    }
    let kept: String = text.chars().take(letters.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end_matches([' ', '·']))
}

/// A row's second line: what is on, in few words and at most `letters`.
fn now(here: &Here, p: &Page, letters: usize) -> String {
    // A name of any length keeps what stands behind it in sight.
    let named = |name: &str, rest: String| {
        let room = letters.saturating_sub(rest.chars().count());
        format!("{}{rest}", cut(name, room))
    };
    match p.row {
        RowId::MyBikes => named(
            &here.garage.label(here.cat, here.bike),
            format!(" · {} bikes", here.garage.bikes.len()),
        ),
        RowId::Profile => named(
            &here.garage.rider,
            format!(" · {} cm", here.look.character.height_cm),
        ),
        row => {
            let on = |how: How| {
                p.under(Fold::Open)
                    .filter(move |g| g.id.how() == how)
                    .filter_map(|g| Some(g.choices[g.on()?].name.clone()))
            };
            let mut names: Vec<String> = on(How::Pictures)
                .filter(|n| n != "None" && !n.starts_with("No "))
                .collect();
            // (The bike has one frame to choose, the eyes have no pictures:
            // the colour says it.)
            if names.is_empty() && matches!(row, RowId::Eyes | RowId::Frame) {
                names = on(How::Colours).take(1).collect();
            }
            names.dedup();
            names.truncate(2);
            for n in names.iter_mut().skip(1) {
                *n = n.to_lowercase();
            }
            if names.is_empty() {
                NOTHING.into()
            } else {
                cut(&names.join(" · "), letters)
            }
        }
    }
}

/// What a new bike of frameset `f` costs (with the basic parts, or the full
/// build's).
pub fn new_bike_price(here: &Here, f: &Part) -> i64 {
    let parts = if here.full_build {
        bench::complete_build(here.cat, f)
    } else {
        Vec::new()
    };
    bench::price(f, &parts)
}

/// What a press on a choice does.
#[derive(Debug, Clone, PartialEq)]
pub enum Press {
    /// It is on already.
    Nothing,
    /// Puts it on at once: this console line.
    PutOn(String),
    /// Shows it on the bike or the rider; [`button`] says what next.
    Try,
    /// Changes only the page (basic parts or full build).
    Page,
}

/// The look with a free choice on it (`None`: not a choice of the look).
pub fn look_with(mut l: RiderLook, what: &What) -> Option<RiderLook> {
    match what {
        What::Free(f) => l.character = f.apply(l.character),
        What::Pattern(p) => return Some(picker::with_pattern(l, *p)),
        What::Colour(f, x) => return Some(with_colour(*f, l, *x)),
        What::Number(n) => l.design.number = *n,
        What::Finish(Field::ShoeFinish, x) => l.design.shoe_finish = *x,
        What::Finish(_, x) => l.design.helmet_finish = *x,
        What::HelmetDesign(on) => l.design.helmet_pattern = *on,
        What::Cut(x) => l.design.cut = *x,
        _ => return None,
    }
    Some(l)
}

/// The console line that puts `c` on, or takes it.
fn line(here: &Here, c: &Choice) -> Option<String> {
    let b = &here.bike.id;
    let look = || look_with(here.look, &c.what);
    match &c.what {
        What::Part(id) => {
            let slot = here.cat.get(id)?.slot;
            Some(match &c.status {
                Status::OnNow => return None,
                Status::Yours(None) => format!("workshop.unequip {} --bike {b}", slot.id()),
                Status::Yours(Some(i)) | Status::OnBike { item: i, .. } => {
                    format!("workshop.equip {i} --bike {b}")
                }
                _ => format!("workshop.buy {id} --bike {b}"),
            })
        }
        What::GearSetsCrank => Some(match here.gear_sets_crank() {
            Some(i) => format!("workshop.equip {} --bike {b}", i.id),
            None => format!("workshop.unequip {} --bike {b}", Slot::Crankset.id()),
        }),
        What::Item(i) => {
            here.fitting(*i)?;
            Some(format!("workshop.equip {i} --bike {b}"))
        }
        What::OwnColour(c) => Some(format!("workshop.paint {c} --own")),
        What::Paint(p) => Some(format!(
            "workshop.paint {} --bike {b}",
            p.map_or("default".to_string(), |c| c.to_string())
        )),
        What::Free(f) => Some(f.line()),
        What::Colour(f, _) => Some(f.apply_line(&look()?)),
        What::Pattern(_)
        | What::Number(_)
        | What::Finish(..)
        | What::HelmetDesign(_)
        | What::Cut(_) => Some(designer::line(&look()?)),
        What::Bike(id) => Some(format!("bikes.select {id}")),
        What::NewBike(id) => {
            let f = here.cat.get(id)?;
            let mut s = format!("bikes.buy {id}");
            if here.full_build {
                for p in bench::complete_build(here.cat, f) {
                    s.push_str(&format!(" --with {}", p.id));
                }
            }
            Some(s)
        }
        What::SpareFrame(i) => Some(format!("bikes.hang {i}")),
        What::With(_) => None,
    }
}

/// What a press on `c` does.
pub fn press(here: &Here, c: &Choice) -> Press {
    match (&c.what, &c.status) {
        (What::With(_), Status::OnNow) | (_, Status::OnNow) => Press::Nothing,
        (What::With(_), _) => Press::Page,
        // A bike is taken by the button, also where it costs nothing.
        // One of the other parts is only looked at first: it can be sold as
        // well as fitted.
        (What::NewBike(_) | What::SpareFrame(_) | What::Item(_), _) => Press::Try,
        _ if here.access != Access::Open => Press::Try,
        (_, Status::Look | Status::Yours(_) | Status::Free) => {
            line(here, c).map_or(Press::Nothing, Press::PutOn)
        }
        (_, Status::Price(_) | Status::OnBike { .. }) => Press::Try,
    }
}

/// What the page's button does.
#[derive(Debug, Clone, PartialEq)]
pub enum Does {
    /// Runs this console line.
    Run(String),
    /// Asks first, then runs it.
    Ask(String),
    /// Opens the sign-in.
    SignIn,
    /// Cannot be pressed.
    Nothing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    pub label: String,
    pub does: Does,
}

impl Button {
    fn off(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            does: Does::Nothing,
        }
    }
}

/// What the box's button says until the account has answered.
pub const WAITING: &str = "Waiting for your account …";

/// The button of the choice that is tried on; none where a press did it
/// already.
pub fn button(here: &Here, c: &Choice) -> Option<Button> {
    if press(here, c) != Press::Try {
        return None;
    }
    match here.access {
        Access::Open => {}
        Access::SignedOut => {
            return Some(Button {
                label: "Sign in to change".into(),
                does: Does::SignIn,
            });
        }
        Access::Offline => return Some(Button::off("Offline: look only")),
    }
    if here.waiting {
        return Some(Button::off(WAITING));
    }
    let new_bike = matches!(c.what, What::NewBike(_) | What::SpareFrame(_));
    if new_bike && here.garage.bikes.len() >= MAX_BIKES {
        return Some(Button::off("No free hook: sell a bike first"));
    }
    if let What::Item(i) = c.what
        && here.fitting(i).is_none()
    {
        return Some(Button::off("Does not fit"));
    }
    let line = line(here, c)?;
    if let Status::Price(p) = c.status {
        if p > here.balance {
            return Some(Button::off(format!("{} short", hearts(p - here.balance))));
        }
        let verb = match &c.what {
            What::NewBike(_) => "Buy this bike",
            What::Part(id) if here.cat.get(id).is_some_and(|p| p.slot.is_kit()) => "Buy and wear",
            _ => "Buy and fit",
        };
        return Some(Button {
            label: format!("{verb} · {}", hearts(p)),
            // Asked where it cannot be undone (Q45 (a)), or always (b). A
            // bike bought is not undone: it can be sold.
            does: if here.undo && !new_bike && !here.answers.always_ask {
                Does::Run(line)
            } else {
                Does::Ask(line)
            },
        });
    }
    Some(Button {
        label: match c.what {
            What::SpareFrame(_) => "Make it a bike",
            What::NewBike(_) => "Take this bike",
            What::Item(_) if !matches!(c.status, Status::OnBike { .. }) => "Fit it",
            _ => "Move it here",
        }
        .into(),
        does: Does::Run(line),
    })
}

/// The word under a picture, and how it is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    On,
    Trying,
    Plain,
    Price,
    /// More than the rider has.
    Short,
}

pub fn word(here: &Here, c: &Choice) -> (String, Tone) {
    // (What does not fit is not on the stand.)
    let shown = !matches!(c.what, What::Item(i) if here.fitting(i).is_none());
    if c.status != Status::OnNow && here.tried == Some(&c.what) && shown {
        return ("trying on".into(), Tone::Trying);
    }
    match &c.status {
        Status::OnNow => ("on now".into(), Tone::On),
        // The shape that weight and height propose.
        Status::Look if proposed(here, c) => (format!("for {:.0} kg", here.weight_kg), Tone::Plain),
        Status::Look => (String::new(), Tone::Plain),
        Status::Yours(_) if damaged_bike(here, c) => ("damaged".into(), Tone::Short),
        Status::Yours(_) => ("yours".into(), Tone::Plain),
        Status::Free => ("free".into(), Tone::Plain),
        // (Which one: [`place`], in the box; a bike's name has no room.)
        Status::OnBike { .. } => ("other bike".into(), Tone::Plain),
        Status::Price(p) if *p > here.balance => (hearts(*p), Tone::Short),
        Status::Price(p) => (hearts(*p), Tone::Price),
    }
}

/// Whether `c` is the body shape that the rider's weight and height give.
fn proposed(here: &Here, c: &Choice) -> bool {
    let height = f64::from(here.look.character.height_cm);
    matches!(c.what, What::Free(Free::Shape(s))
        if s == ch::weight_shape(here.weight_kg, Some(height)))
}

/// Whether `c` is a bike of the garage with something broken on it.
fn damaged_bike(here: &Here, c: &Choice) -> bool {
    matches!(&c.what, What::Bike(id)
        if here.garage.bike(id).is_some_and(|b| !b.damaged().is_empty()))
}

/// The box's line for a part of another bike: which bike it is that gives
/// it up.
pub fn place(here: &Here, c: &Choice) -> Option<String> {
    let Status::OnBike { item, bike } = &c.status else {
        return None;
    };
    Some(if here.garage.bike_of(*item).is_some() {
        format!("Now on: {bike}")
    } else {
        // A spare gear set whose crank, cassette or chain rides elsewhere.
        format!("Some of its parts are on: {bike}")
    })
}

/// The item that *Sell* of `c` is about.
fn sold<'a>(here: &Here<'a>, c: &Choice) -> Option<&'a Item> {
    here.garage
        .items
        .iter()
        .filter(|i| match &c.what {
            What::SpareFrame(id) | What::Item(id) => i.id == *id,
            What::Part(id) => i.part == *id,
            _ => false,
        })
        .filter(|i| i.with.is_none() && i.paid > 0)
        .filter(|i| here.garage.bike_of_frame(i.id).is_none())
        .min_by_key(|i| match here.garage.bike_of(i.id) {
            None if !here.garage.worn(i.id) => 0,
            Some(b) if b.id != here.bike.id => 2,
            _ => 1,
        })
}

/// What a sale of `c` takes away, for its question: what goes with it, what
/// is on the bike or the rider afterwards, and why it is not the whole
/// price that comes back. A sale has no *Undo*.
pub fn lost(here: &Here, c: &Choice) -> Vec<String> {
    let (cat, g) = (here.cat, here.garage);
    // (What it is, too: "wheels (Carbon)" – "carbon" alone says nothing.)
    let name = |i: &Item| match cat.get(&i.part) {
        Some(p) => format!("{} ({})", p.slot.name().to_lowercase(), p.short_name()),
        None => i.part.clone(),
    };
    // What came with a gear set, by the bike it rides on.
    let of_set = |set: u32, but: Option<&str>| -> Vec<String> {
        let mut on: Vec<String> = g
            .with_groupset(set)
            .filter_map(|i| g.bike_of(i.id))
            .filter(|b| Some(b.id.as_str()) != but)
            .map(|b| g.label(cat, b))
            .collect();
        on.dedup();
        on
    };
    let mut out = Vec::new();
    let mut items: Vec<&Item> = Vec::new();
    match &c.what {
        What::Bike(id) => {
            let Some(b) = g.bike(id) else { return out };
            items.extend(b.parts.values().filter_map(|i| g.item(*i)));
            // (The frame is the bike; what came with a gear set is it.)
            let parts: Vec<String> = items
                .iter()
                .filter(|i| i.with.is_none())
                .filter(|i| cat.get(&i.part).is_none_or(|p| p.slot != Slot::Frame))
                .map(|i| name(i))
                .collect();
            if !parts.is_empty() {
                out.push(format!("With it goes: {}.", parts.join(", ")));
            }
            for set in items.iter().map(|i| i.id) {
                for b in of_set(set, Some(id)) {
                    out.push(format!("{b} loses a part of its gear set."));
                }
            }
        }
        _ => {
            let Some(i) = sold(here, c) else { return out };
            items.push(i);
            let set = g.with_groupset(i.id).next().is_some();
            if set {
                out.push("Its crank, cassette and chain go with it.".into());
            }
            let on = g.bike_of(i.id).map(|b| (b.id.as_str(), g.label(cat, b)));
            if let Some((_, b)) = &on {
                let part = if set { "parts" } else { "part" };
                out.push(format!("{b} gets its basic {part} back."));
            } else if g.worn(i.id) {
                out.push("You wear the basic one again.".into());
            }
            for b in of_set(i.id, on.as_ref().map(|b| b.0)) {
                out.push(format!("{b} loses a part of this gear set."));
            }
        }
    }
    if here.no_hearts() {
        return out;
    }
    let sum = |f: fn(&Item) -> u32| items.iter().map(|i| i64::from(f(i))).sum::<i64>();
    let (paid, back) = (sum(|i| i.paid), sum(Item::refund));
    out.push(if back < paid {
        let what = if matches!(c.what, What::Bike(_)) {
            "ridden parts give half"
        } else {
            "it has been ridden, so it gives half"
        };
        format!(
            "You paid {} and lose {}: {what}.",
            hearts(paid),
            hearts(paid - back)
        )
    } else {
        format!("You get back all you paid, {}.", hearts(paid))
    });
    out
}

/// What a purchase leaves, for its question.
pub fn costs(here: &Here, c: &Choice) -> String {
    let Status::Price(p) = c.status else {
        return String::new();
    };
    let left = format!("Leaves you {}.", hearts(here.balance - p));
    if matches!(c.what, What::NewBike(_)) {
        format!("{left} It cannot be undone, only sold again.")
    } else {
        left
    }
}

/// Selling what the rider owns of `c` – always asked. A spare one goes
/// first, then the one here, then another bike's; what came with a gear set
/// goes with it.
pub fn sell(here: &Here, c: &Choice) -> Option<Button> {
    if here.access != Access::Open || here.waiting {
        return None;
    }
    let (refund, line) = match &c.what {
        What::Bike(id) => {
            let b = here.garage.bike(id)?;
            here.garage.can_sell_bike(b).ok()?;
            (here.garage.bike_refund(b), format!("bikes.sell {id}"))
        }
        _ => {
            let i = sold(here, c)?;
            (i.refund(), format!("workshop.sell {}", i.id))
        }
    };
    Some(Button {
        label: if here.no_hearts() {
            here.sell_word().into()
        } else {
            format!("{} · {}", here.sell_word(), hearts(i64::from(refund)))
        },
        does: Does::Ask(line),
    })
}

/// The repairs of a group's damaged parts; on *My bikes* the whole bike's.
/// Each with its place among all the parts the group can have damaged, which
/// stays its own when another one is repaired.
pub fn repairs(here: &Here, id: GroupId) -> Vec<(usize, Button)> {
    let button = |label: &str, price: u32, line: String| {
        let price = i64::from(price);
        match here.access {
            Access::SignedOut => Button {
                label: "Sign in to change".into(),
                does: Does::SignIn,
            },
            Access::Offline => Button::off("Offline: look only"),
            Access::Open if here.waiting => Button::off(WAITING),
            Access::Open if price > here.balance => {
                Button::off(format!("{label}: {} short", hearts(price - here.balance)))
            }
            Access::Open => Button {
                label: format!("{label} · {}", hearts(price)),
                does: Does::Run(line),
            },
        }
    };
    let quote = |p| repair_quote(here.cat, here.garage, here.bike, p);
    let b = &here.bike.id;
    match id {
        GroupId::Bikes => {
            let all = here.bike.damaged();
            if all.is_empty() {
                return Vec::new();
            }
            let sum = all.iter().map(|(p, _)| quote(*p)).sum();
            let whole = button("Repair all", sum, format!("workshop.repair all --bike {b}"));
            // One by one too: the last one says which it is.
            let each = ocw_sim::damage::Part::ALL
                .iter()
                .enumerate()
                .filter(|(_, p)| here.bike.condition(**p) < 1.0)
                .map(|(at, p)| {
                    let line = format!("workshop.repair {} --bike {b}", p.id());
                    let one = button(&format!("Repair the {}", p.label()), quote(*p), line);
                    (at + 1, one)
                });
            let whole = (all.len() > 1).then_some((0, whole));
            whole.into_iter().chain(each).collect()
        }
        GroupId::Part(s) => picker::damage_parts(s)
            .iter()
            .enumerate()
            .filter(|(_, p)| here.bike.condition(**p) < 1.0)
            .map(|(at, p)| {
                let b = button(
                    &format!("Repair the {}", p.label()),
                    quote(*p),
                    format!("workshop.repair {} --bike {b}", p.id()),
                );
                (at, b)
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The box under the pictures: the tried part against what is on now.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Compare {
    /// "400 g lighter · 0.4 % faster uphill"; empty: no difference.
    pub text: String,
    /// It changes the speed: "No effect in Profile and Equal races" stands
    /// above the button.
    pub speed: bool,
}

/// A new bike that is tried on, with the parts it comes with.
fn new_bike(here: &Here) -> Option<(Garage, Bike)> {
    let (frame, with) = match here.tried? {
        What::NewBike(id) => {
            let f = here.cat.get(id)?;
            let with = here.full_build.then(|| bench::complete_build(here.cat, f));
            (f, with.unwrap_or_default())
        }
        What::SpareFrame(i) => {
            let f = here.cat.get(&here.garage.item(*i)?.part)?;
            (f, Vec::new())
        }
        _ => return None,
    };
    let mut bike = Bike::starter(frame.profile?);
    let mut garage = here.garage.clone();
    // (Its gear set's crank, cassette and chain with it.)
    let set = with.iter().flat_map(|p| &p.includes);
    let set = set.filter_map(|id| here.cat.get(id));
    let parts: Vec<&Part> = std::iter::once(frame)
        .chain(with.iter().copied())
        .chain(set)
        .collect();
    for p in parts {
        let id = garage.next_item;
        garage.next_item += 1;
        garage.items.push(Item {
            id,
            part: p.id.clone(),
            paid: 0,
            bought: String::new(),
            ridden_m: 0.0,
            with: None,
        });
        bike.parts.insert(p.slot.id().into(), id);
    }
    Some((garage, bike))
}

/// The bike on the stand in numbers, for *My bikes*: its weight, air drag
/// and rolling resistance with the parts it has; a new one that is tried on
/// stands there in place of the rider's.
pub fn numbers(here: &Here) -> String {
    let p = match new_bike(here) {
        Some((garage, bike)) => picker::build_with(here.cat, &garage, &bike, None),
        None => picker::build_with(here.cat, here.garage, here.bike, None),
    }
    .params;
    format!(
        "{:.1} kg · CdA {:.3} m² · Crr {:.4}",
        p.bike_mass_kg, p.cda_m2, p.crr
    )
}

/// The line above the button of a part that changes the speed.
pub const NO_EFFECT: &str = "No effect in Profile and Equal races";

pub fn compare(here: &Here, c: &Choice) -> Compare {
    let p = match &c.what {
        What::Part(id) => here.cat.get(id),
        What::Item(i) => here.fitting(*i),
        What::GearSetsCrank => match here.gear_sets_crank() {
            Some(i) => here.cat.get(&i.part),
            None => here.cat.base(Slot::Crankset, here.bike.profile().bike()),
        },
        _ => None,
    };
    let Some(p) = p else {
        return Compare::default();
    };
    if matches!(p.slot, Slot::Glasses | Slot::Lens) || c.status == Status::OnNow {
        return Compare::default();
    }
    let built = |part| picker::build_with(here.cat, here.garage, here.bike, part);
    let (now, with) = (built(None), built(Some(p)));
    let grams = ((with.params.bike_mass_kg - now.params.bike_mass_kg) * 1000.0).round();
    let mut out = Vec::new();
    if grams != 0.0 {
        let than = if grams < 0.0 { "lighter" } else { "heavier" };
        out.push(format!("{} g {than}", grams.abs()));
    }
    let mut speeds = [
        (with.flat_gain - now.flat_gain, "on the flat"),
        (with.climb_gain - now.climb_gain, "uphill"),
    ];
    // The bigger one; the other only where it goes the other way.
    speeds.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
    let seen = |v: f64| v.abs() >= 0.0005;
    let mut speed = false;
    for (i, (v, at)) in speeds.into_iter().enumerate() {
        if seen(v) && (i == 0 || v.signum() != speeds[0].0.signum()) {
            let than = if v > 0.0 { "faster" } else { "slower" };
            out.push(format!("{:.1} % {than} {at}", v.abs() * 100.0));
            speed = true;
        }
    }
    Compare {
        text: out.join(" · "),
        speed,
    }
}

/// What the box says after a purchase; with [`Here::undo`] an *Undo*
/// stands behind it.
pub fn bought(kit: bool, before: i64, after: i64) -> String {
    let did = if kit { "worn" } else { "fitted" };
    let from = hearts(before);
    format!(
        "Bought and {did}. {} → {}",
        from.trim_end_matches(" ♥"),
        hearts(after)
    )
}

/// What leaving a page with something tried on says.
pub const NOT_BOUGHT: &str = "Not bought";
/// The same for what costs nothing, but was only looked at (signed out,
/// offline).
pub const NOT_KEPT: &str = "Not kept";

/// The pages of a group's pictures, `per` on each.
pub fn sheets(n: usize, per: usize) -> usize {
    n.div_ceil(per.max(1)).max(1)
}

/// The first sheet shown: the one with what is on, or tried.
pub fn first_sheet(here: &Here, g: &Group, per: usize) -> usize {
    let at = here
        .tried
        .and_then(|t| g.choices.iter().position(|c| c.what == *t))
        .or(g.on())
        .unwrap_or(0);
    at / per.max(1)
}
