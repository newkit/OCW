//! The simple workshop's order against today's workshop (spec 14 Phase 4,
//! 4T stage 1): every item, colour and setting reachable today is one
//! choice of one page, on every bike; what is hidden has no choice; what a
//! press does and the button says.

use std::collections::BTreeSet;

use ocw_assets::parts::{Catalogue, Slot};
use ocw_core::character::HAIR_STYLES;
use ocw_core::{Finish, KitCut, ProfileId, Rgb, RiderLook};

use super::bench;
use super::designer::{DesignPage, Field};
use super::order::*;
use super::picker::{self, CharSlot, Free, Kind, MirrorSlot};
use super::wallet::{Bike, Garage, UNLIMITED, Wallet};

const ANN: &str = "Ann";

fn cat() -> &'static Catalogue {
    ocw_assets::shipped::catalogue()
}

/// A new rider's garage.
fn new_rider() -> Wallet {
    let mut w = Wallet::in_memory();
    w.now_unix = Some(1_794_000_000);
    w.garage(ANN, ProfileId::Road);
    w
}

/// A rider who owns one of everything on the bikes it fits, several gear
/// sets, two spare frames, bikes of the bench, and wears bought kit.
fn collector() -> Wallet {
    let mut w = new_rider();
    w.grant(ANN, 1_000_000);
    let bikes: Vec<Bike> = w.get(ANN).unwrap().bikes.clone();
    for p in cat().parts.iter().filter(|p| p.hearts > 0 || p.free) {
        for b in bikes.iter().filter(|b| super::wallet::fits(p, b)).take(1) {
            w.buy(cat(), ANN, &b.id, &p.id).unwrap();
        }
    }
    w.buy_bike(cat(), ANN, "frame.gravel.upper", &[]).unwrap();
    w.buy_bike(
        cat(),
        ANN,
        "frame.road-aero.top",
        &["wheels.road-carbon.mid".into()],
    )
    .unwrap();
    w
}

fn here<'a>(g: &'a Garage, bike: &'a Bike, balance: i64) -> Here<'a> {
    Here {
        cat: cat(),
        garage: g,
        bike,
        look: RiderLook::default(),
        weight_kg: 75.0,
        balance,
        access: Access::Open,
        undo: false,
        hang_frames: true,
        swap_frames: true,
        waiting: false,
        tried: None,
        full_build: false,
        answers: Answers::default(),
    }
}

/// Every choice of the pages shown for `here`, with where it is.
fn shown(here: &Here) -> Vec<(RowId, GroupId, Choice)> {
    Tab::ALL
        .into_iter()
        .flat_map(|t| rows(here, t))
        .flat_map(|r| {
            page(here, r.id)
                .groups
                .into_iter()
                .flat_map(move |g| g.choices.into_iter().map(move |c| (r.id, g.id, c)))
        })
        .collect()
}

/// The choice of the new order a row of today's pickers stands for; empty:
/// it stands for a whole group (the *free glasses* and the *fixed lens* of
/// the catalogue are the free choices beside them).
fn today(kind: &Kind, part: Option<&str>) -> Vec<What> {
    let p = part.and_then(|id| cat().get(id));
    match kind {
        Kind::Paint(c) => vec![What::Paint(*c)],
        Kind::Free(f) => vec![What::Free(*f)],
        Kind::Equipped { .. } | Kind::Owned { .. } | Kind::Shop => {
            let p = p.unwrap();
            match p.slot {
                Slot::Glasses if p.is_base() => CharSlot::Glasses
                    .choices()
                    .into_iter()
                    .map(What::Free)
                    .collect(),
                Slot::Lens if p.is_base() => field(Field::Lens),
                Slot::Crankset if p.is_base() => vec![What::GearSetsCrank],
                _ => vec![What::Part(p.id.clone())],
            }
        }
    }
}

/// Everything a field of today's designer and colour rows can be set to.
fn field(f: Field) -> Vec<What> {
    let d = RiderLook::default();
    match f {
        Field::Pattern => ocw_core::KitPattern::ALL.map(What::Pattern).into(),
        Field::Number => (0..=ocw_core::kit::MAX_RACE_NUMBER)
            .map(What::Number)
            .collect(),
        Field::HelmetPattern => vec![What::HelmetDesign(false), What::HelmetDesign(true)],
        Field::HelmetFinish | Field::ShoeFinish => Finish::ALL.map(|x| What::Finish(f, x)).into(),
        Field::Cut => KitCut::ALL.map(What::Cut).into(),
        // Their "standard" is a colour of the palette.
        Field::First | Field::Helmet => f
            .swatch_colours()
            .into_iter()
            .map(|c| {
                let own = if f == Field::First {
                    d.jersey
                } else {
                    d.helmet
                };
                What::Colour(f, Some(c.unwrap_or(own)))
            })
            .collect(),
        f => f
            .swatch_colours()
            .into_iter()
            .map(|c| What::Colour(f, c))
            .collect(),
    }
}

/// The colour an item's list had above it.
fn kit_colour_field(slot: Slot) -> Option<Field> {
    Some(match slot {
        Slot::Jersey => Field::First,
        Slot::Shorts => Field::Shorts,
        Slot::Socks => Field::Socks,
        Slot::Gloves => Field::Gloves,
        Slot::Shoes => Field::Shoes,
        Slot::Helmet => Field::Helmet,
        _ => return None,
    })
}

/// Everything today's workshop, bench and dressing room offer with `bike`
/// on the stand.
fn reachable_today(g: &Garage, bike: &Bike) -> Vec<What> {
    let mut rows = Vec::new();
    for s in Slot::ALL {
        rows.extend(picker::rows(cat(), g, bike, s));
    }
    let mut out = Vec::new();
    for m in MirrorSlot::ALL {
        match m {
            MirrorSlot::Kit(s) => {
                rows.extend(picker::kit_rows(cat(), g, s));
                out.extend(kit_colour_field(s).into_iter().flat_map(field));
            }
            MirrorSlot::Char(CharSlot::Glasses) => {
                rows.extend(picker::glasses_rows(cat(), g));
                out.extend(field(Field::Lens));
            }
            MirrorSlot::Char(c) => rows.extend(picker::free_rows(c)),
            MirrorSlot::Design(p) => out.extend(p.fields().iter().flat_map(|f| field(*f))),
            MirrorSlot::Pattern => out.extend(ocw_core::KitPattern::ALL.map(What::Pattern)),
            // The button "On the bike" beside the rider (stage 3).
            MirrorSlot::TryOn => {}
        }
    }
    // The bench: framesets, complete builds, a spare frame on a hook.
    for f in ocw_core::BikeType::ALL
        .into_iter()
        .flat_map(|t| bench::framesets(cat(), t))
    {
        out.extend([What::NewBike(f.id.clone()), What::With(false)]);
        if !bench::complete_build(cat(), f).is_empty() {
            out.push(What::With(true));
        }
    }
    out.extend(
        g.spares()
            .filter(|i| cat().get(&i.part).is_some_and(|p| p.slot == Slot::Frame))
            .map(|i| What::SpareFrame(i.id)),
    );
    // A picker listed every part of the rider's, on whatever bike it is;
    // for a part that does not fit here the bike it fits had to be on the
    // stand first.
    out.extend(
        g.items
            .iter()
            .filter(|i| cat().get(&i.part).is_some_and(|p| !p.slot.is_kit()))
            .map(|i| What::Item(i.id)),
    );
    // The menu's Bike page.
    let own = std::iter::once(RiderLook::default().frame);
    out.extend(own.chain(ocw_core::bike::PALETTE).map(What::OwnColour));
    out.extend(rows.iter().flat_map(|r| today(&r.kind, r.part.as_deref())));
    out.extend(g.bikes.iter().map(|b| What::Bike(b.id.clone())));
    out
}

/// The heart of stage 1: on every bike, for a new rider and for one who owns
/// everything, what today's workshop can choose is on the new pages once;
/// what is missing has no choice (it is the only one and it is on), or comes
/// with its gear set (Q49 (a)).
#[test]
fn everything_of_today_is_reachable_exactly_once_on_every_bike() {
    for (who, w) in [("new", new_rider()), ("collector", collector())] {
        let g = w.get(ANN).unwrap();
        let kinds: BTreeSet<&str> = g.bikes.iter().map(|b| b.profile().bike().id()).collect();
        assert_eq!(
            kinds.len(),
            ocw_core::BikeType::ALL.len(),
            "every bike type"
        );
        for bike in &g.bikes {
            for answers in [
                Answers::default(),
                Answers {
                    merged_clothes: true,
                    ..Answers::default()
                },
            ] {
                let h = Here {
                    answers,
                    ..here(g, bike, 1000)
                };
                let new = shown(&h);
                for (i, (row, group, c)) in new.iter().enumerate() {
                    for (row2, group2, d) in &new[i + 1..] {
                        assert!(
                            c.what != d.what,
                            "{who} {}: {:?} on {row:?} {group:?} and {row2:?} {group2:?}",
                            bike.id,
                            c.what
                        );
                    }
                }
                let has = |x: &What| new.iter().any(|(_, _, c)| c.what == *x);
                for x in reachable_today(g, bike) {
                    if has(&x) {
                        continue;
                    }
                    let why = format!("{who} {}: {x:?} is not reachable", bike.id);
                    match &x {
                        // The frame's colour: only a pair of glasses has one.
                        What::Free(Free::GlassesFrame(_)) => {
                            assert!(picker::worn_glasses(cat(), g).is_none(), "{why}");
                        }
                        What::Part(id) => {
                            let p = cat().get(id).unwrap();
                            // A bought bike keeps a frame that was bought: no
                            // basic one, and no choice where its own is the
                            // only other one.
                            if p.slot == Slot::Frame && !bike.starter {
                                let all = choices(&h, GroupId::Part(Slot::Frame));
                                let own = all.iter().find(|c| c.status == Status::OnNow);
                                assert!(
                                    own.is_some_and(|c| !cat()
                                        .get(match &c.what {
                                            What::Part(p) => p,
                                            _ => panic!("{why}"),
                                        })
                                        .unwrap()
                                        .is_base()),
                                    "{why}"
                                );
                                assert!(p.is_base() || all.len() == 1, "{why}");
                                continue;
                            }
                            let with_gears = cat().is_included(id)
                                || (p.is_base() && matches!(p.slot, Slot::Cassette | Slot::Chain));
                            if !with_gears {
                                only_one(&h, p.slot, &why);
                            }
                        }
                        What::GearSetsCrank => only_one(&h, Slot::Crankset, &why),
                        // On this bike it is a choice of its row; a frame is
                        // its bike, or makes one; the parts of a gear set
                        // come with it.
                        What::Item(i) => {
                            let item = g.item(*i).unwrap();
                            let here = g.bike_of(*i).is_some_and(|b| b.id == bike.id);
                            let frame = cat().get(&item.part).unwrap().slot == Slot::Frame;
                            assert!(here || frame || item.with.is_some(), "{why}");
                        }
                        What::OwnColour(c) => {
                            assert_eq!(*c, RiderLook::default().frame, "{why}");
                        }
                        _ => panic!("{why}"),
                    }
                }
            }
        }
    }
}

/// `slot` has one item for this bike, and that is on: nothing to choose
/// (beside the cranks of other gear sets, which come with those).
fn only_one(h: &Here, slot: Slot, why: &str) {
    let mut rows = if slot.is_kit() {
        picker::kit_rows(h.cat, h.garage, slot)
    } else {
        picker::rows(h.cat, h.garage, h.bike, slot)
    };
    rows.retain(|r| {
        let p = h.cat.get(r.part.as_ref().unwrap()).unwrap();
        let gears = slot == Slot::Crankset && (p.is_base() || h.cat.is_included(&p.id));
        matches!(r.kind, Kind::Equipped { .. }) || !gears
    });
    assert_eq!(rows.len(), 1, "{why}");
    assert!(matches!(rows[0].kind, Kind::Equipped { .. }), "{why}");
}

/// The other way round: the pages offer nothing today's workshop has not.
#[test]
fn the_pages_invent_nothing() {
    for w in [new_rider(), collector()] {
        let g = w.get(ANN).unwrap();
        for bike in &g.bikes {
            let today = reachable_today(g, bike);
            for (row, _, c) in shown(&here(g, bike, 1000)) {
                // (A paint nobody can choose, as it came with the bike, is
                // there while it is on.)
                let on = c.status == Status::OnNow;
                assert!(on || today.contains(&c.what), "{row:?}: {:?}", c.what);
            }
        }
    }
}

/// What came with a gear set (Q49 (a)): its cassette, chain and crank are
/// fitted with it, and each of these gear sets is on the Gears page of a
/// bike.
#[test]
fn cassettes_and_chains_come_with_a_gear_set_of_the_page() {
    let w = new_rider();
    let g = w.get(ANN).unwrap();
    for bike in &g.bikes {
        let sets: Vec<String> = choices(&here(g, bike, 0), GroupId::Part(Slot::Groupset))
            .into_iter()
            .filter_map(|c| match c.what {
                What::Part(id) => Some(id),
                _ => None,
            })
            .collect();
        for slot in [Slot::Cassette, Slot::Chain, Slot::Crankset] {
            for p in cat().for_slot(slot, bike.profile().bike()) {
                let from_a_set = cat().get(&p.id).is_some_and(|p| cat().is_included(&p.id));
                // (A race chain of a road set fits a gravel bike too; it is
                // on the page of the bike its gear set fits.)
                let its_set_fits = cat()
                    .parts
                    .iter()
                    .any(|s| s.includes.contains(&p.id) && s.fits(bike.profile().bike()));
                if from_a_set && its_set_fits {
                    assert!(
                        sets.iter()
                            .any(|s| cat().get(s).is_some_and(|s| s.includes.contains(&p.id))),
                        "{} on {}",
                        p.id,
                        bike.id
                    );
                }
            }
        }
    }
}

/// Q49 (b) puts them under *More*, for a rider with a second one only.
#[test]
fn the_other_answer_to_q7_shows_owned_cassettes_and_chains() {
    let answers = Answers {
        loose_drivetrain: true,
        ..Answers::default()
    };
    let cassettes = |w: &Wallet| {
        let g = w.get(ANN).unwrap();
        let h = Here {
            answers,
            ..here(g, g.active_bike(), 0)
        };
        page(&h, RowId::Gears)
            .under(Fold::More)
            .find(|g| g.id == GroupId::Part(Slot::Cassette))
            .map_or(0, |g| g.choices.len())
    };
    assert_eq!(cassettes(&new_rider()), 0, "nothing to choose");
    assert!(cassettes(&collector()) > 2);
}

/// The menu had a second editor (Workshop → Character with its pages of
/// tiles, and a rider's Bike page) until 4T stage 4. Everything a row or a
/// tile of it could set, line by line as it sent them, is a choice of the
/// workshop's pages: pressed, the rider looks the same.
#[test]
fn all_of_the_menus_second_editor_is_on_the_pages() {
    use ocw_core::character::{self as ch, Character};
    use ocw_core::{Age, BaseBody, BodyShape, Hairline};
    let mut old: Vec<String> = Vec::new();
    let mut add = |flag: &str, values: Vec<String>| {
        assert!(!values.is_empty());
        old.extend(values.into_iter().map(|v| format!("--{flag} {v}")));
    };
    let list = |names: &[&str]| -> Vec<String> {
        let ids = (0..names.len()).map(|i| ch::list_id(names, i as u8));
        ids.map(|i| i.to_string()).collect()
    };
    let makeup = |list: &[(&'static str, Rgb)]| -> Vec<String> {
        let ids = (0..=list.len()).map(|i| ch::makeup_id(list, i as u8));
        ids.map(|i| i.to_string()).collect()
    };
    let hair = || ch::HAIR_PALETTE.iter().map(|(_, c)| c.to_string());
    let on_off = || vec!["on".to_string(), "off".into()];
    add("body", BaseBody::ALL.map(|b| b.id().into()).into());
    add("shape", BodyShape::ALL.map(|s| s.id().into()).into());
    add("face", list(&ch::FACES));
    let slider = 0..=ch::FACE_SLIDER_MALE;
    add("face-slider", slider.map(|v| v.to_string()).collect());
    add("age", Age::ALL.map(|a| a.id().into()).into());
    let skins = 1..=ch::SKIN_TONES.len();
    add("skin", skins.map(|i| i.to_string()).collect());
    let glasses = 1..=ch::GLASSES.len();
    add("glasses", glasses.map(|i| i.to_string()).collect());
    let styles = 0..HAIR_STYLES.len();
    add(
        "hair",
        styles.map(|i| ch::hair_id(i as u8).to_string()).collect(),
    );
    add("fringe", on_off());
    add("hair-colour", hair().collect());
    let ties = 0..ch::HAIR_TIES.len();
    add(
        "hair-tie",
        ties.map(|i| ch::hair_tie_id(i as u8).to_string()).collect(),
    );
    add("greying", on_off());
    let lines = Hairline::ALL.map(|h| h.id().to_string());
    add(
        "hairline",
        std::iter::once("by-age".into()).chain(lines).collect(),
    );
    add("moustache", list(&ch::MOUSTACHES));
    add("beard", list(&ch::BEARDS));
    let beard = std::iter::once("hair".to_string()).chain(hair());
    add("facial-hair-colour", beard.collect());
    add("eyes", list(&ch::EYES));
    add("lips", makeup(&ch::LIP_MAKEUP));
    add("eyeliner", makeup(&ch::EYELINERS));
    old.push("--match-weight".into());
    assert!(old.len() > 150, "{}", old.len());

    let set = |c: &Character, line: &str| -> Character {
        let words = std::iter::once("character").chain(line.split_whitespace());
        let m = crate::character::command()
            .try_get_matches_from(words)
            .unwrap_or_else(|e| panic!("{line}: {e}"));
        let mut c = *c;
        let height = f64::from(c.height_cm);
        crate::character::apply(&mut c, &m, 75.0, Some(height)).unwrap();
        c
    };
    let w = new_rider();
    let g = w.get(ANN).unwrap();
    let h = here(g, g.active_bike(), 0);
    let start = h.look.character;
    let pressed: Vec<Character> = shown(&h)
        .iter()
        .filter_map(|(_, _, c)| match press(&h, c) {
            Press::PutOn(l) => l.strip_prefix("character ").map(|l| set(&start, l)),
            _ => None,
        })
        .collect();
    for line in &old {
        let want = set(&start, line);
        assert!(
            want == start || pressed.contains(&want),
            "character {line}: on no page"
        );
    }

    // The Bike page: `riders.edit --bike, --frame-color, --jersey-color,
    // --helmet-color, --kit`, and the bike in numbers.
    let there: Vec<What> = shown(&h).into_iter().map(|(_, _, c)| c.what).collect();
    for p in ProfileId::ALL {
        let bikes = g.bikes.iter().filter(|b| b.profile() == p);
        let mut on_page = bikes.map(|b| What::Bike(b.id.clone()));
        assert!(on_page.any(|b| there.contains(&b)), "{p:?}");
    }
    for c in ocw_core::bike::PALETTE {
        for what in [
            What::OwnColour(c),
            What::Colour(Field::First, Some(c)),
            What::Colour(Field::Helmet, Some(c)),
        ] {
            assert!(there.contains(&what), "{what:?}");
        }
    }
    for k in ocw_core::KitPattern::ALL {
        assert!(there.contains(&What::Pattern(k)), "{k:?}");
    }
    let n = numbers(&h);
    assert!(
        n.contains(" kg · CdA 0.") && n.contains(" · Crr 0.00"),
        "{n}"
    );
}

/// What the plan promises of the lists: three tabs, at most seven rows, 20
/// in all; the folding bike has three, mountain and time trial bikes no
/// handlebar row; nothing shown is idle.
#[test]
fn rows_without_a_choice_are_hidden() {
    let w = new_rider();
    let g = w.get(ANN).unwrap();
    let all: usize = Tab::ALL
        .iter()
        .map(|t| t.rows(Answers::default()).len())
        .sum();
    assert_eq!(all, 20);
    for bike in &g.bikes {
        let h = here(g, bike, 1000);
        for t in Tab::ALL {
            assert!(t.rows(Answers::default()).len() <= 7);
            let there: Vec<RowId> = rows(&h, t).iter().map(|r| r.id).collect();
            for r in t.rows(Answers::default()) {
                let p = page(&h, *r);
                assert!(p.groups.iter().all(|g| !g.is_idle()), "{r:?}");
                if !there.contains(r) {
                    // Hidden: every group is one choice, and that is on.
                    for (id, _) in r.groups(Answers::default()) {
                        let c = choices(&h, id);
                        assert!(c.len() < 2, "{} {r:?} {id:?}: {c:?}", bike.id);
                        assert!(c.iter().all(|c| c.status == Status::OnNow));
                    }
                }
            }
        }
        let bikes: Vec<RowId> = rows(&h, Tab::Bike).iter().map(|r| r.id).collect();
        match bike.profile().bike() {
            ocw_core::BikeType::Folding => {
                assert_eq!(bikes, [RowId::MyBikes, RowId::Frame, RowId::Extras]);
            }
            ocw_core::BikeType::Mountain | ocw_core::BikeType::TimeTrial => {
                assert!(!bikes.contains(&RowId::Handlebar), "{bikes:?}");
            }
            ocw_core::BikeType::Road => assert_eq!(bikes.len(), 7),
            ocw_core::BikeType::Gravel => {}
        }
        assert_eq!(rows(&h, Tab::Clothes).len(), 7);
        assert_eq!(rows(&h, Tab::Rider).len(), 6);
    }
}

/// A damaged part has its row and its repair even where there is nothing to
/// choose (the folding bike's wheels).
#[test]
fn a_damaged_part_shows_its_row() {
    use ocw_sim::damage::Part as D;
    let mut w = new_rider();
    for id in ["folding", "road"] {
        let g = w.garage(ANN, ProfileId::Road);
        let b = g.bikes.iter_mut().find(|b| b.id == id).unwrap();
        b.condition = D::ALL.map(|p| (p.id().to_string(), 500)).into();
        let g = w.get(ANN).unwrap();
        let b = g.bike(id).unwrap();
        let h = here(g, b, 10_000);
        for d in D::ALL {
            let slot = Slot::parse(d.slot()).unwrap();
            let row = rows(&h, Tab::Bike)
                .into_iter()
                .find(|r| {
                    page(&h, r.id)
                        .groups
                        .iter()
                        .any(|g| g.id == GroupId::Part(slot))
                })
                .unwrap_or_else(|| panic!("{id}: no row for {d:?}"));
            assert!(row.damaged, "{id} {d:?}");
            let line = format!("workshop.repair {} --bike {id}", d.id());
            let fixes = repairs(&h, GroupId::Part(slot));
            assert!(
                fixes.iter().any(|(_, b)| b.does == Does::Run(line.clone())),
                "{fixes:?}"
            );
        }
        let all = repairs(&h, GroupId::Bikes);
        assert_eq!(
            all[0].1.does,
            Does::Run(format!("workshop.repair all --bike {id}"))
        );
        assert!(all[0].1.label.starts_with("Repair all · "), "{all:?}");
        let poor = repairs(&Here { balance: 1, ..h }, GroupId::Bikes);
        assert_eq!(poor[0].1.does, Does::Nothing);
        assert!(poor[0].1.label.ends_with("♥ short"), "{poor:?}");
    }
}

fn find(h: &Here, id: GroupId, part: &str) -> Choice {
    choices(h, id)
        .into_iter()
        .find(|c| c.what == What::Part(part.into()))
        .unwrap()
}

/// The plan's table *What a press does*, line by line.
#[test]
fn a_press_does_what_the_picture_says() {
    let mut w = new_rider();
    w.grant(ANN, 10_000);
    w.buy(cat(), ANN, "road", "wheels.road-alloy.entry")
        .unwrap();
    w.buy(cat(), ANN, "road-climbing", "wheels.road-alloy.mid")
        .unwrap();
    w.unequip(ANN, "road", Slot::Wheels).unwrap();
    let g = w.get(ANN).unwrap();
    let wheels = GroupId::Part(Slot::Wheels);
    let h = here(g, g.bike("road").unwrap(), 1000);
    // On now: nothing.
    let c = find(&h, wheels, "wheels.road.base");
    assert_eq!(
        (word(&h, &c).0.as_str(), press(&h, &c)),
        ("on now", Press::Nothing)
    );
    assert_eq!(button(&h, &c), None);
    // Yours: on at once.
    let c = find(&h, wheels, "wheels.road-alloy.entry");
    let Status::Yours(Some(item)) = c.status else {
        panic!("{c:?}")
    };
    assert_eq!(word(&h, &c).0, "yours");
    assert_eq!(
        press(&h, &c),
        Press::PutOn(format!("workshop.equip {item} --bike road"))
    );
    assert_eq!(button(&h, &c), None);
    // On another bike: shown, the button moves it.
    let c = find(&h, wheels, "wheels.road-alloy.mid");
    assert_eq!(word(&h, &c).0, "other bike");
    assert_eq!(place(&h, &c).unwrap(), "Now on: Road - climbing");
    assert_eq!(press(&h, &c), Press::Try);
    let b = button(&h, &c).unwrap();
    assert_eq!(b.label, "Move it here");
    assert!(matches!(b.does, Does::Run(l) if l.starts_with("workshop.equip ")));
    // A price: tried on, the button buys – asked while there is no undo.
    let h = Here { balance: 1500, ..h };
    let c = find(&h, wheels, "wheels.road-carbon.mid");
    assert_eq!(word(&h, &c), ("1,415 ♥".into(), Tone::Price));
    assert_eq!(press(&h, &c), Press::Try);
    let buy = "workshop.buy wheels.road-carbon.mid --bike road".to_string();
    let b = button(&h, &c).unwrap();
    assert_eq!(
        (b.label.as_str(), b.does),
        ("Buy and fit · 1,415 ♥", Does::Ask(buy.clone()))
    );
    let undo = Here { undo: true, ..h };
    assert_eq!(button(&undo, &c).unwrap().does, Does::Run(buy.clone()));
    let ask = Here {
        answers: Answers {
            always_ask: true,
            ..Answers::default()
        },
        ..undo
    };
    assert_eq!(button(&ask, &c).unwrap().does, Does::Ask(buy), "Q45 (b)");
    let tried = Here {
        tried: Some(&c.what),
        ..h
    };
    assert_eq!(word(&tried, &c).0, "trying on");
    // Too dear: tried on, the button says how much is missing.
    let h = Here { balance: 1000, ..h };
    assert_eq!(word(&h, &c).1, Tone::Short);
    assert_eq!(press(&h, &c), Press::Try);
    let b = button(&h, &c).unwrap();
    assert_eq!((b.label.as_str(), b.does), ("415 ♥ short", Does::Nothing));
    // Free: a hat costs nothing, a colour and a hair style neither.
    let c = find(&h, GroupId::Part(Slot::Helmet), "helmet.red-fedora.entry");
    assert_eq!(word(&h, &c).0, "free");
    assert!(matches!(press(&h, &c), Press::PutOn(l) if l.starts_with("workshop.buy helmet.")));
    let hair = &choices(&h, GroupId::Char(CharSlot::Hair))[1];
    assert_eq!(
        press(&h, hair),
        Press::PutOn("character --hair buzz-cut".into())
    );
    // Kit is worn.
    let c = find(&h, GroupId::Part(Slot::Jersey), "jersey.thermal.mid");
    assert_eq!(button(&h, &c).unwrap().label, "Buy and wear · 130 ♥");
    // Training mode: everything is free and on at once.
    let free = Here {
        balance: UNLIMITED,
        ..h
    };
    let c = find(&free, wheels, "wheels.road-carbon.top");
    assert_eq!(word(&free, &c).0, "free");
    assert!(matches!(press(&free, &c), Press::PutOn(_)));
}

/// Signed out where an account is needed, and offline: everything can be
/// looked at, nothing changes, and the button says why.
#[test]
fn look_only_changes_nothing() {
    let w = collector();
    let g = w.get(ANN).unwrap();
    for (access, label, does) in [
        (Access::SignedOut, "Sign in to change", Does::SignIn),
        (Access::Offline, "Offline: look only", Does::Nothing),
    ] {
        let h = Here {
            access,
            ..here(g, g.active_bike(), 100_000)
        };
        for (_, _, c) in shown(&h) {
            if matches!(c.what, What::Number(n) if n > 9) {
                continue;
            }
            assert!(!matches!(press(&h, &c), Press::PutOn(_)), "{c:?}");
            assert_eq!(sell(&h, &c), None);
            if press(&h, &c) == Press::Try {
                let b = button(&h, &c).unwrap();
                assert_eq!((b.label.as_str(), &b.does), (label, &does));
            }
        }
    }
}

/// Every line a press or a button would run puts that choice on: run on the
/// wallet, the choice is on now.
#[test]
fn the_lines_put_the_choice_on() {
    let w = collector();
    let g = w.get(ANN).unwrap().clone();
    for bike in &g.bikes {
        let h = here(&g, bike, 1_000_000);
        for (row, group, c) in shown(&h) {
            let l = match press(&h, &c) {
                Press::PutOn(l) => l,
                Press::Try => match button(&h, &c).unwrap().does {
                    Does::Run(l) | Does::Ask(l) => l,
                    // Another bike's part that this one cannot take.
                    Does::Nothing if matches!(c.what, What::Item(_)) => {
                        let What::Item(i) = c.what else {
                            unreachable!()
                        };
                        let mut w = w.clone();
                        assert!(w.equip(cat(), ANN, &bike.id, i).is_err(), "{c:?}");
                        continue;
                    }
                    d => panic!("{c:?}: {d:?}"),
                },
                Press::Nothing | Press::Page => continue,
            };
            let words: Vec<&str> = l.split_whitespace().collect();
            let mut after = w.clone();
            match words[..] {
                ["workshop.equip", i, "--bike", b] => {
                    after.equip(cat(), ANN, b, i.parse().unwrap()).unwrap();
                }
                ["workshop.unequip", s, "--bike", b] => {
                    after.unequip(ANN, b, Slot::parse(s).unwrap()).unwrap();
                }
                ["workshop.buy", p, "--bike", b] => {
                    after.buy(cat(), ANN, b, p).unwrap();
                }
                ["bikes.select", b] => {
                    after.select(ANN, b).unwrap();
                    assert_eq!(after.get(ANN).unwrap().active, b);
                    continue;
                }
                ["workshop.paint", _, "--own"] => continue,
                ["workshop.paint", p, "--bike", b] => {
                    after.paint(ANN, b, Rgb::parse(p)).unwrap();
                }
                ["bikes.buy", frame] => {
                    let r = after.buy_bike(cat(), ANN, frame, &[]).unwrap();
                    let b = after.get(ANN).unwrap().bike(&r.bike).unwrap().clone();
                    assert_eq!(
                        after
                            .get(ANN)
                            .unwrap()
                            .part_on(cat(), &b, Slot::Frame)
                            .unwrap()
                            .id,
                        frame
                    );
                    continue;
                }
                ["bikes.hang", i] => {
                    let i = i.parse().unwrap();
                    let id = after.hang_frame(cat(), ANN, i).unwrap();
                    let g = after.get(ANN).unwrap();
                    assert!(g.bike_of(i).is_some_and(|b| b.id == id));
                    continue;
                }
                // (The look's lines: the workshop app's tests, through the
                // console.)
                _ => {
                    let look = matches!(words[0], "character" | "kit.design" | "kit.colours");
                    assert!(look, "nothing tests {l}");
                    continue;
                }
            }
            let g2 = after.get(ANN).unwrap();
            // (Moved here it is no longer one of the others.)
            if let What::Item(i) = c.what {
                assert!(g2.bike_of(i).is_some_and(|b| b.id == bike.id), "{l}");
                continue;
            }
            let h2 = here(g2, g2.bike(&bike.id).unwrap(), 0);
            let now = choices(&h2, group)
                .into_iter()
                .find(|d| d.what == c.what)
                .unwrap();
            assert_eq!(now.status, Status::OnNow, "{} {row:?}: {l}", bike.id);
        }
    }
}

/// *Standard* is the crank of the bike's gear set, not the stock one.
#[test]
fn the_standard_crank_is_the_gear_sets() {
    let mut w = new_rider();
    w.grant(ANN, 10_000);
    w.buy(cat(), ANN, "road", "groupset.road-mech.mid").unwrap();
    w.buy(cat(), ANN, "road", "crankset.road.power").unwrap();
    let g = w.get(ANN).unwrap();
    let h = here(g, g.bike("road").unwrap(), 0);
    let c = choices(&h, GroupId::Part(Slot::Crankset)).remove(0);
    assert_eq!(
        (&c.what, c.name.as_str()),
        (&What::GearSetsCrank, "Standard")
    );
    let Press::PutOn(l) = press(&h, &c) else {
        panic!("{c:?}")
    };
    let item: u32 = l.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert_eq!(g.item(item).unwrap().part, "crankset.road-endurance.mid");
}

/// A rider with two gear sets on two bikes, the crank of the road bike's
/// taken to the climbing bike (today's workshop allows it).
fn mixed() -> Wallet {
    let mut w = new_rider();
    w.grant(ANN, 10_000);
    w.buy(cat(), ANN, "road", "groupset.road-mech.mid").unwrap();
    let crank = item_of(&w, "crankset.road-endurance.mid");
    w.equip(cat(), ANN, "road-climbing", crank).unwrap();
    w
}

fn item_of(w: &Wallet, part: &str) -> u32 {
    let g = w.get(ANN).unwrap();
    g.items.iter().find(|i| i.part == part).unwrap().id
}

/// *Standard* never takes a crank off another bike with one press: it is
/// shown, the button moves it, and the box says from where.
#[test]
fn a_standard_crank_on_another_bike_is_only_shown() {
    let mut w = mixed();
    let crank = item_of(&w, "crankset.road-endurance.mid");
    {
        let g = w.get(ANN).unwrap();
        let h = here(g, g.bike("road").unwrap(), 0);
        let c = choices(&h, GroupId::Part(Slot::Crankset)).remove(0);
        assert_eq!(c.what, What::GearSetsCrank);
        assert_eq!(press(&h, &c), Press::Try, "{c:?}");
        assert_eq!(place(&h, &c).unwrap(), "Now on: Road - climbing");
        let b = button(&h, &c).unwrap();
        assert_eq!(b.label, "Move it here");
        assert_eq!(
            b.does,
            Does::Run(format!("workshop.equip {crank} --bike road"))
        );
        // The box compares it like any other part.
        let part = find_part(&h, "crankset.road-endurance.mid");
        assert_eq!(compare(&h, &c), part);
    }
    // The gear set taken off: the crank is still on the other bike, so
    // putting the set back asks for the button too.
    w.unequip(ANN, "road", Slot::Groupset).unwrap();
    let g = w.get(ANN).unwrap();
    assert!(g.bike_of(crank).is_some_and(|b| b.id == "road-climbing"));
    let h = here(g, g.bike("road").unwrap(), 0);
    let c = find(&h, GroupId::Part(Slot::Groupset), "groupset.road-mech.mid");
    assert_eq!(press(&h, &c), Press::Try, "{c:?}");
    assert_eq!(
        place(&h, &c).unwrap(),
        "Some of its parts are on: Road - climbing"
    );
}

/// The box of a catalogue part, whatever page it is on.
fn find_part(h: &Here, id: &str) -> Compare {
    compare(
        h,
        &Choice {
            what: What::Part(id.into()),
            name: String::new(),
            status: Status::Yours(None),
            swatch: None,
        },
    )
}

/// No press takes anything off another bike, on any bike of a rider who
/// mixed gear sets: that is the button's.
#[test]
fn a_press_never_robs_another_bike() {
    for w in [mixed(), collector()] {
        let g = w.get(ANN).unwrap().clone();
        for bike in &g.bikes {
            let h = here(&g, bike, 1000);
            for (_, _, c) in shown(&h) {
                let Press::PutOn(l) = press(&h, &c) else {
                    continue;
                };
                let words: Vec<&str> = l.split_whitespace().collect();
                let ["workshop.equip", i, "--bike", b] = words[..] else {
                    continue;
                };
                let mut after = w.clone();
                after.equip(cat(), ANN, b, i.parse().unwrap()).unwrap();
                for other in g.bikes.iter().filter(|x| x.id != b) {
                    let now = after.get(ANN).unwrap().bike(&other.id).unwrap();
                    assert_eq!(now.parts, other.parts, "{}: {l}", bike.id);
                }
            }
        }
    }
}

/// A bike with a named frame has that name everywhere, as in today's
/// workshop ("newk it 2").
#[test]
fn a_named_bike_keeps_its_name() {
    let mut w = new_rider();
    w.grant(ANN, 50_000);
    let named = cat()
        .parts
        .iter()
        .find(|p| p.model == ocw_assets::livery::FRAME_VARIANT)
        .unwrap();
    let id = w.buy_bike(cat(), ANN, &named.id, &[]).unwrap().bike;
    w.buy(cat(), ANN, &id, "wheels.road-alloy.mid").unwrap();
    let g = w.get(ANN).unwrap();
    let bike = g.bike(&id).unwrap();
    let name = g.label(cat(), bike);
    assert!(name.starts_with(ocw_assets::livery::NAME), "{name}");
    assert_ne!(name, bike.label());
    let h = here(g, bike, 0);
    let mine = choices(&h, GroupId::Bikes);
    assert!(mine.iter().any(|c| c.name == name), "{mine:?}");
    let row = &rows(&h, Tab::Bike)[0];
    assert!(row.now.starts_with(&name), "{row:?}");
    let h = here(g, g.bike("road").unwrap(), 0);
    let c = find(&h, GroupId::Part(Slot::Wheels), "wheels.road-alloy.mid");
    assert_eq!(place(&h, &c).unwrap(), format!("Now on: {name}"));
}

/// The words fit where they are drawn: under a picture on the narrowest
/// phone, in a row's second line with any rider's name, and in the *More*
/// line.
#[test]
fn the_words_fit_their_places() {
    use ocw_render::workshop_page as drawn;
    for square in [false, true] {
        assert!(
            now_letters(square) <= drawn::row_letters(square),
            "{square}"
        );
    }
    let sizes = [None, Some(360.0), Some(390.0)];
    for at in sizes {
        assert!(WORD_LETTERS <= drawn::word_letters(at), "{at:?}");
    }
    let mut w = collector();
    w.garage("Maximiliane Berghoferin", ProfileId::Road);
    let long = w.get("Maximiliane Berghoferin").unwrap();
    let g = w.get(ANN).unwrap();
    for (g, bike) in g
        .bikes
        .iter()
        .map(|b| (g, b))
        .chain([(long, long.active_bike())])
    {
        for balance in [0, 1000, UNLIMITED] {
            let h = here(g, bike, balance);
            for (_, group, c) in shown(&h) {
                let (w, tone) = word(&h, &c);
                // (The one that is on has a tick before it.)
                let n = w.chars().count() + if tone == Tone::On { 2 } else { 0 };
                assert!(n <= WORD_LETTERS, "{group:?}: {w}");
            }
            for r in Tab::ALL.into_iter().flat_map(|t| rows(&h, t)) {
                let n = r.now.chars().count();
                assert!(n <= now_letters(r.swatch.is_some()), "{r:?}");
                if let Some(m) = page(&h, r.id).more_label() {
                    for at in sizes {
                        assert!(m.chars().count() <= drawn::more_letters(at), "{at:?} {m}");
                    }
                }
            }
        }
    }
    let row = &rows(&here(long, long.active_bike(), 0), Tab::Rider)[0];
    assert_eq!(row.now, "Maximiliane Bergh… · 178 cm");
}

/// Everything today's workshop sells and hangs is still sold and hung: each
/// owned item and bike has its *Sell*, one press after the other.
#[test]
fn everything_owned_can_be_sold() {
    let mut w = collector();
    let mut sold = 0;
    loop {
        let g = w.get(ANN).unwrap().clone();
        let next = g.bikes.iter().find_map(|b| {
            let h = here(&g, b, 0);
            shown(&h)
                .iter()
                .find_map(|(_, _, c)| match sell(&h, c)?.does {
                    Does::Ask(l) => Some(l),
                    d => panic!("selling always asks: {d:?}"),
                })
        });
        let Some(l) = next else { break };
        match l.split_whitespace().collect::<Vec<_>>()[..] {
            ["workshop.sell", i] => {
                w.sell(ANN, i.parse().unwrap()).unwrap();
            }
            ["bikes.sell", b] => {
                w.sell_bike(ANN, b).unwrap();
            }
            _ => panic!("{l}"),
        }
        sold += 1;
    }
    assert!(sold > 40, "{sold}");
    let g = w.get(ANN).unwrap();
    assert!(g.items.iter().all(|i| i.paid == 0), "{:?}", g.items);
    assert_eq!(g.bikes.len(), ProfileId::ALL.len());
}

fn item_id(c: &Choice) -> u32 {
    match c.what {
        What::Item(i) => i,
        _ => panic!("{c:?}"),
    }
}

/// *My bikes*: the parts that are spare or on another bike are there, moved
/// or fitted with the button – never with the press –, and a sale says what
/// goes and what is lost before it asks for the answer.
#[test]
fn my_bikes_moves_parts_and_says_what_a_sale_loses() {
    let mut w = new_rider();
    w.grant(ANN, 20_000);
    w.buy(cat(), ANN, "road", "wheels.road-alloy.mid").unwrap();
    w.buy(cat(), ANN, "road", "groupset.road-mech.mid").unwrap();
    let wheels = item_of(&w, "wheels.road-alloy.mid");
    let others = |w: &Wallet, bike: &str| {
        let g = w.get(ANN).unwrap();
        choices(&here(g, g.bike(bike).unwrap(), 0), GroupId::OtherParts)
    };
    assert!(others(&w, "road").is_empty(), "all are on it");
    {
        let g = w.get(ANN).unwrap();
        let h = here(g, g.bike("road-climbing").unwrap(), 0);
        let all = others(&w, "road-climbing");
        assert_eq!(all.len(), 2, "the gear set's own parts go with it: {all:?}");
        let c = all.iter().find(|c| c.what == What::Item(wheels)).unwrap();
        assert_eq!(press(&h, c), Press::Try);
        assert_eq!(place(&h, c).unwrap(), "Now on: Road - standard");
        let b = button(&h, c).unwrap();
        assert_eq!(b.label, "Move it here");
        let line = format!("workshop.equip {wheels} --bike road-climbing");
        assert_eq!(b.does, Does::Run(line));
        assert_eq!(
            compare(&h, c),
            find_part(&h, "wheels.road-alloy.mid"),
            "compared like any other part"
        );
        assert_eq!(
            lost(&h, c),
            [
                "Road - standard gets its basic part back.",
                "You get back all you paid, 600 ♥."
            ]
        );
        // On a bike it does not fit it is only sold.
        let h = here(g, g.bike("folding").unwrap(), 0);
        let c = others(&w, "folding");
        let c = c.iter().find(|c| c.what == What::Item(wheels)).unwrap();
        let b = button(&h, c).unwrap();
        assert_eq!((b.label.as_str(), b.does), ("Does not fit", Does::Nothing));
        assert!(sell(&h, c).is_some());
        // The gear set: what came with it goes too.
        let set = What::Part("groupset.road-mech.mid".into());
        let h = here(g, g.bike("road").unwrap(), 0);
        let c = choices(&h, GroupId::Part(Slot::Groupset));
        let c = c.iter().find(|c| c.what == set).unwrap();
        let l = lost(&h, c);
        assert_eq!(l[0], "Its crank, cassette and chain go with it.");
        assert_eq!(l[1], "Road - standard gets its basic parts back.");
    }
    // Off the bike it is spare: the button fits it.
    w.unequip(ANN, "road", Slot::Wheels).unwrap();
    let g = w.get(ANN).unwrap();
    let h = here(g, g.bike("road").unwrap(), 0);
    let c = &others(&w, "road")[0];
    assert_eq!(word(&h, c).0, "yours");
    assert_eq!(button(&h, c).unwrap().label, "Fit it");
    assert_eq!(lost(&h, c), ["You get back all you paid, 600 ♥."]);
    // Ridden, it gives half.
    let mut w = w;
    let g = w.garage(ANN, ProfileId::Road);
    g.items
        .iter_mut()
        .find(|i| i.id == wheels)
        .unwrap()
        .ridden_m = 1.0e6;
    let g = w.get(ANN).unwrap();
    let h = here(g, g.bike("road").unwrap(), 0);
    let l = lost(&h, &others(&w, "road")[0]);
    assert!(
        l[0].starts_with("You paid 600 ♥ and lose ") && l[0].contains("half"),
        "{l:?}"
    );
    // A bike: every part on it is named.
    let id = w
        .buy_bike(cat(), ANN, "frame.gravel.upper", &[])
        .unwrap()
        .bike;
    w.buy(cat(), ANN, &id, "pedals.spd.mid")
        .or_else(|_| {
            let g = w.get(ANN).unwrap().clone();
            let b = g.bike(&id).unwrap();
            let p = cat()
                .parts
                .iter()
                .find(|p| p.hearts > 0 && p.slot == Slot::Wheels && super::wallet::fits(p, b));
            w.buy(cat(), ANN, &id, &p.unwrap().id)
        })
        .unwrap();
    let g = w.get(ANN).unwrap();
    let h = here(g, g.bike("road").unwrap(), 0);
    let c = choices(&h, GroupId::Bikes);
    let c = c.iter().find(|c| c.what == What::Bike(id.clone())).unwrap();
    let l = lost(&h, c);
    assert!(l[0].starts_with("With it goes: "), "{l:?}");
    let what = ["pedals (", "wheels ("];
    assert!(what.iter().any(|w| l[0].contains(w)), "{l:?}");
    assert!(l[1].starts_with("You get back all you paid, "), "{l:?}");
}

/// Regression (a free bike): the frame of a bought bike is the bike – not
/// sold on its own, not taken to another bike, not put back to a basic one.
/// Another frame can still go on it, and then the first one is spare.
#[test]
fn a_bought_bikes_frame_is_not_sold_without_it() {
    let mut w = new_rider();
    w.grant(ANN, 20_000);
    let frame = "frame.road.upper";
    let bike = w.buy_bike(cat(), ANN, frame, &[]).unwrap().bike;
    let group = GroupId::Part(Slot::Frame);
    let g = w.get(ANN).unwrap().clone();
    let on_it = here(&g, g.bike(&bike).unwrap(), 20_000);
    let c = find(&on_it, group, frame);
    assert_eq!(c.status, Status::OnNow);
    assert_eq!(sell(&on_it, &c), None);
    let basic = |h: &Here| {
        let all = choices(h, group);
        all.iter()
            .any(|c| matches!(&c.what, What::Part(p) if cat().get(p).unwrap().is_base()))
    };
    assert!(!basic(&on_it), "no basic frame to go back to");
    // Elsewhere the shop has it, at its price.
    let road = here(&g, g.bike("road").unwrap(), 20_000);
    assert!(basic(&road));
    let c = find(&road, group, frame);
    assert!(matches!(c.status, Status::Price(_)), "{c:?}");
    assert_eq!(sell(&road, &c), None);
    // The bike itself is sold.
    let b = choices(&road, GroupId::Bikes);
    let b = b.iter().find(|c| c.what == What::Bike(bike.clone()));
    assert!(sell(&road, b.unwrap()).is_some());
    // Another frame on it: the first one is on the shelf, and sold there.
    w.buy(cat(), ANN, &bike, "frame.road.mid").unwrap();
    let g = w.get(ANN).unwrap();
    let on_it = here(g, g.bike(&bike).unwrap(), 20_000);
    assert!(sell(&on_it, &find(&on_it, group, frame)).is_some());
    assert_eq!(sell(&on_it, &find(&on_it, group, "frame.road.mid")), None);
}

/// The line of numbers is about the bike on the stand: a new one that is
/// tried on, basic or as a full build, and the rider's own again after it –
/// and it is what the bike has once it is bought.
#[test]
fn the_numbers_are_those_of_the_bike_on_the_stand() {
    let mut w = new_rider();
    w.grant(ANN, 50_000);
    let frame = "frame.gravel.upper";
    let what = What::NewBike(frame.into());
    for full_build in [false, true] {
        let g = w.get(ANN).unwrap().clone();
        let own = here(&g, g.bike("road-aero").unwrap(), 50_000);
        let tried = Here {
            tried: Some(&what),
            full_build,
            ..own
        };
        assert_ne!(numbers(&tried), numbers(&own));
        let f = cat().get(frame).unwrap();
        let mut with = Vec::new();
        if full_build {
            let parts = bench::complete_build(cat(), f);
            with.extend(parts.iter().map(|p| p.id.clone()));
        }
        let mut then = w.clone();
        let id = then.buy_bike(cat(), ANN, frame, &with).unwrap().bike;
        let g = then.get(ANN).unwrap();
        let bought = here(g, g.bike(&id).unwrap(), 0);
        assert_eq!(numbers(&tried), numbers(&bought), "full {full_build}");
    }
}

/// More than one broken part: all at once, or one by one.
#[test]
fn my_bikes_repairs_all_or_one() {
    use ocw_sim::damage::Part as D;
    let mut w = new_rider();
    let g = w.garage(ANN, ProfileId::Road);
    let b = g.bikes.iter_mut().find(|b| b.id == "road").unwrap();
    b.condition = [(D::ALL[0].id().to_string(), 500)].into();
    {
        let g = w.get(ANN).unwrap();
        let h = here(g, g.bike("road").unwrap(), 1000);
        // One: it says which, in its own place.
        let one = repairs(&h, GroupId::Bikes);
        let label = format!("Repair the {} · ", D::ALL[0].label());
        assert!(one.len() == 1 && one[0].0 == 1, "{one:?}");
        assert!(one[0].1.label.starts_with(&label), "{one:?}");
        // From another bike the page says which one is damaged.
        let h = here(g, g.bike("folding").unwrap(), 1000);
        let c = choices(&h, GroupId::Bikes);
        let c = c.iter().find(|c| c.what == What::Bike("road".into()));
        assert_eq!(word(&h, c.unwrap()).0, "damaged");
    }
    let g = w.garage(ANN, ProfileId::Road);
    let b = g.bikes.iter_mut().find(|b| b.id == "road").unwrap();
    b.condition = D::ALL.map(|p| (p.id().to_string(), 500)).into();
    let g = w.get(ANN).unwrap();
    let h = here(g, g.bike("road").unwrap(), 1000);
    let r = repairs(&h, GroupId::Bikes);
    assert_eq!(r.len(), 1 + D::ALL.len());
    for (d, (_, b)) in D::ALL.iter().zip(&r[1..]) {
        let line = format!("workshop.repair {} --bike road", d.id());
        assert_eq!(b.does, Does::Run(line));
        assert!(b.label.starts_with("Repair the "), "{b:?}");
    }
}

/// The menu's *Match my weight*: the shape for the rider's weight and
/// height says so under its picture.
#[test]
fn the_shape_for_the_riders_weight_is_marked() {
    let w = new_rider();
    let g = w.get(ANN).unwrap();
    for (kg, height) in [(48.0, 178), (75.0, 178), (110.0, 178), (75.0, 158)] {
        let mut look = RiderLook::default();
        look.character.height_cm = height;
        let want = ocw_core::character::weight_shape(kg, Some(f64::from(height)));
        // (The one that is on says that instead.)
        look.character.shape = *ocw_core::BodyShape::ALL
            .iter()
            .find(|s| **s != want)
            .unwrap();
        let h = Here {
            look,
            weight_kg: kg,
            ..here(g, g.active_bike(), 0)
        };
        let marked: Vec<What> = choices(&h, GroupId::Char(CharSlot::Shape))
            .into_iter()
            .filter(|c| word(&h, c).0 == format!("for {kg:.0} kg"))
            .map(|c| c.what)
            .collect();
        assert_eq!(marked, [What::Free(Free::Shape(want))]);
    }
}

/// The folding bike has one frame and no paint of its own: its row names the
/// colour it has, not "None".
#[test]
fn the_folding_bikes_frame_row_says_its_colour() {
    let w = new_rider();
    let g = w.get(ANN).unwrap();
    let h = here(g, g.bike("folding").unwrap(), 0);
    let all = rows(&h, Tab::Bike);
    let row = all.iter().find(|r| r.id == RowId::Frame).unwrap();
    assert_ne!(row.now, "None");
    assert!(row.now.chars().count() > 2, "{row:?}");
}

/// A new bike: eight framesets, basic or as a full build with its price;
/// asked, as it cannot be undone; a full wall says so.
#[test]
fn a_new_bike_basic_or_full() {
    let w = new_rider();
    let g = w.get(ANN).unwrap();
    let h = Here {
        undo: true,
        ..here(g, g.active_bike(), 20_000)
    };
    let frames = choices(&h, GroupId::NewBike);
    assert_eq!(frames.len(), 8);
    let c = &frames[0];
    assert_eq!(press(&h, c), Press::Try);
    let basic = button(&h, c).unwrap();
    assert!(basic.label.starts_with("Buy this bike · "), "{basic:?}");
    let full = Here {
        full_build: true,
        ..h
    };
    let f = &choices(&full, GroupId::NewBike)[0];
    let Does::Ask(l) = button(&full, f).unwrap().does else {
        panic!("asks")
    };
    assert_eq!(l.matches(" --with ").count(), 2, "{l}");
    let (Status::Price(a), Status::Price(b)) = (&c.status, &f.status) else {
        panic!("{c:?} {f:?}")
    };
    assert!(b > a);
    // Without the request in the accounts service: no spare frames.
    let w = {
        let mut w = collector();
        w.unequip(ANN, "road", Slot::Frame).unwrap();
        w
    };
    let g = w.get(ANN).unwrap();
    let h = here(g, g.active_bike(), 0);
    assert!(!choices(&h, GroupId::SpareFrames).is_empty());
    let account = Here {
        hang_frames: false,
        swap_frames: false,
        ..h
    };
    assert!(choices(&account, GroupId::SpareFrames).is_empty());
    let frames = choices(&account, GroupId::Part(Slot::Frame));
    assert!(
        frames.iter().all(|c| c.status == Status::OnNow),
        "{frames:?}"
    );
    assert!(
        page(&account, RowId::Frame)
            .groups
            .iter()
            .all(|g| matches!(g.id, GroupId::Paint | GroupId::OwnColour))
    );
    // … but the frame on the shelf can be sold.
    let loose = choices(&account, GroupId::OtherParts);
    let frame = loose
        .iter()
        .find(|c| g.bike_of(item_id(c)).is_none() && sell(&account, c).is_some())
        .expect("the spare frame");
    assert_eq!(button(&account, frame).unwrap().does, Does::Nothing);
    assert_eq!(choices(&account, GroupId::NewBike).len(), 8, "sold there");
}

/// The box: what is different against what is on now, nothing where nothing
/// is, and the note about races only where the speed changes.
#[test]
fn the_box_compares_with_what_is_on() {
    let w = new_rider();
    let g = w.get(ANN).unwrap();
    let h = here(g, g.bike("road").unwrap(), 0);
    let c = compare(
        &h,
        &find(&h, GroupId::Part(Slot::Wheels), "wheels.road-alloy.mid"),
    );
    assert!(
        c.text.contains(" g lighter · ") && c.text.contains(" % faster "),
        "{c:?}"
    );
    assert!(c.speed);
    let on = find(&h, GroupId::Part(Slot::Wheels), "wheels.road.base");
    assert_eq!(compare(&h, &on), Compare::default());
    let specs = find(&h, GroupId::Part(Slot::Glasses), "glasses.budget.entry");
    assert_eq!(compare(&h, &specs), Compare::default());
    for (_, _, c) in shown(&h) {
        let t = compare(&h, &c).text;
        assert!(
            !t.contains("0.0 %") && !t.split(" · ").any(|x| x.starts_with("0 ")),
            "{c:?}: {t}"
        );
    }
    assert_eq!(bought(false, 1000, 400), "Bought and fitted. 1,000 → 400 ♥");
}

/// Names: short, no code, no two alike in a group; the rows say what is on.
#[test]
fn names_are_short_words() {
    // A colour nobody named.
    let mut l = RiderLook {
        jersey: Rgb(0x123456),
        ..RiderLook::default()
    };
    l.design.second = Some(Rgb(0x223344));
    let w = collector();
    let g = w.get(ANN).unwrap();
    for bike in &g.bikes {
        let h = Here {
            look: l,
            ..here(g, bike, 1000)
        };
        for t in Tab::ALL {
            for r in rows(&h, t) {
                assert!(!r.now.is_empty() && !r.now.contains('#'), "{r:?}");
                for g in page(&h, r.id).groups {
                    let mut seen = BTreeSet::new();
                    for c in &g.choices {
                        let own_bike = matches!(c.what, What::Bike(_));
                        assert!(
                            c.name.chars().count() <= if own_bike { 24 } else { 17 },
                            "{c:?}"
                        );
                        assert!(!c.name.contains(['#', '_']), "{c:?}");
                        assert!(
                            seen.insert(c.name.clone())
                                || matches!(
                                    c.what,
                                    What::SpareFrame(_) | What::Bike(_) | What::Item(_)
                                ),
                            "{:?} {}: twice",
                            g.id,
                            c.name
                        );
                        assert_eq!(
                            c.swatch.is_some(),
                            g.id.how() == How::Colours && !matches!(c.what, What::Part(_)),
                            "{c:?}"
                        );
                    }
                }
            }
        }
    }
    let h = here(g, g.active_bike(), 0);
    let first = &page(&h, RowId::Jersey).groups[2];
    assert_eq!(first.choices[first.on().unwrap()].name, "Hot pink");
    let jersey = page(&h, RowId::Jersey);
    assert_eq!(jersey.more_label().unwrap(), "More: third colour, cut");
    let hair = page(&h, RowId::Hair);
    assert_eq!(
        hair.more_label().unwrap(),
        "More: fringe, hair tie, grey hair, hairline"
    );
}

/// The frame's colour is there with a pair of glasses worn or tried on, not
/// with the free ones.
#[test]
fn the_frame_colour_needs_a_pair() {
    let w = new_rider();
    let g = w.get(ANN).unwrap();
    let h = here(g, g.active_bike(), 0);
    let has = |h: &Here| page(h, RowId::Glasses).under(Fold::More).count() == 1;
    assert!(!has(&h));
    let pair = What::Part("glasses.retro.mid".into());
    assert!(has(&Here {
        tried: Some(&pair),
        ..h
    }));
    let w = collector();
    let g = w.get(ANN).unwrap();
    let h = here(g, g.active_bike(), 0);
    assert!(has(&h));
    let none = What::Free(Free::Glasses(0));
    assert!(!has(&Here {
        tried: Some(&none),
        ..h
    }));
}

/// The hair's 29 styles are four sheets of eight; the sheet with the
/// rider's own opens.
#[test]
fn the_sheet_with_what_is_on_opens() {
    let w = new_rider();
    let g = w.get(ANN).unwrap();
    let mut look = RiderLook::default();
    look.character.hair = 26;
    let h = Here {
        look,
        ..here(g, g.active_bike(), 0)
    };
    let hair = &page(&h, RowId::Hair).groups[0];
    assert_eq!(hair.choices.len(), HAIR_STYLES.len());
    assert_eq!(sheets(hair.choices.len(), 8), 4);
    assert_eq!(first_sheet(&h, hair, 8), 3);
    assert_eq!(sheets(0, 8), 1);
}

/// The designer's pages stay one source: every field has its group.
#[test]
fn every_field_of_the_designer_has_a_group() {
    for p in [DesignPage::Jersey, DesignPage::Kit] {
        for f in p.fields() {
            let g = match f {
                Field::Pattern => GroupId::Design,
                Field::Number => GroupId::Number,
                Field::HelmetPattern => GroupId::HelmetDesign,
                Field::Cut => GroupId::Cut,
                Field::HelmetFinish | Field::ShoeFinish => GroupId::Finish(*f),
                f => GroupId::Colour(*f),
            };
            let n = Tab::ALL
                .iter()
                .flat_map(|t| t.rows(Answers::default()))
                .flat_map(|r| r.groups(Answers::default()))
                .filter(|(x, _)| *x == g)
                .count();
            assert_eq!(n, 1, "{f:?}");
        }
    }
}

/// The order stays free of the engine, like the picker's rows.
#[test]
fn the_order_is_free_of_bevy() {
    let src = include_str!("order.rs");
    assert!(!src.contains("use bevy") && !src.contains("bevy::"));
}
