//! The completeness check's list side (spec 14 Phase 4, 4C *Every option
//! built is on the model and in the lists*; the user, 2026-12-17): the
//! workshop's pickers, the dressing room's slots and the menu's character
//! tiles hold every option `ocw_assets::coverage` walks on the models –
//! paid items too (locked by their price) –, and every category with
//! options has its button. The pickers and tiles are the same code on the
//! desktop, in the browser and in the browser workshop app (no platform
//! filter: `ocw_client::menu::Platform` hides only the top page's
//! Workshop item for the anonymous browser rider, which leads to the
//! sign-in instead).

use std::collections::BTreeSet;

use ocw_assets::coverage::{self, Side};
use ocw_assets::parts::Slot;
use ocw_client::menu::character::{self as menu_ch, Attr};
use ocw_core::ProfileId;

use super::picker::{self, CharSlot, MirrorSlot, Region};
use super::wallet::Wallet;

fn wallet() -> Wallet {
    let mut w = Wallet::in_memory();
    w.now_unix = Some(1_794_000_000);
    w.garage("Ann", ProfileId::Road);
    w
}

/// The dressing room's slot of a rider category of the check.
fn slot_of(category: &str) -> Option<MirrorSlot> {
    Some(match category {
        "hair" => MirrorSlot::Char(CharSlot::Hair),
        "face" => MirrorSlot::Char(CharSlot::Face),
        "moustache" => MirrorSlot::Char(CharSlot::Moustache),
        "beard" => MirrorSlot::Char(CharSlot::Beard),
        "glasses" => MirrorSlot::Char(CharSlot::Glasses),
        "body" => MirrorSlot::Char(CharSlot::Body),
        "fringe" => MirrorSlot::Char(CharSlot::Fringe),
        "eyeliner" => MirrorSlot::Char(CharSlot::Eyeliner),
        k => MirrorSlot::Kit(Slot::parse(k).filter(|s| s.is_kit())?),
    })
}

/// Every option the check walks on the rider is a row of its picker:
/// the kit's catalogue items in the kit pickers (base and shop), the
/// character lists' entries in the dressing room's choices and in the
/// menu editor's tiles, each slot opened from the dressing room.
#[test]
fn every_rider_option_of_the_check_is_in_the_lists() {
    let cat = ocw_assets::shipped::catalogue();
    let w = wallet();
    let g = w.get("Ann").unwrap();
    let all = coverage::rider_entries();
    let rider = ocw_client::riders::Rider::default();
    // The kit: each catalogue item a row of its slot's picker.
    for slot in Slot::KIT {
        // The glasses' picker is one: the free ones and the pairs (4C).
        let glasses = slot == Slot::Glasses;
        assert!(
            MirrorSlot::ALL.contains(&slot_of(slot.id()).unwrap()),
            "{slot:?} in the dressing room"
        );
        let mut rows: BTreeSet<String> = if glasses {
            picker::glasses_rows(cat, g)
        } else {
            picker::kit_rows(cat, g, slot)
        }
        .into_iter()
        .filter_map(|r| r.part)
        .collect();
        if glasses {
            // The base item is the free choice, three rows of their own.
            assert!(rows.insert(ocw_core::glasses::BASE_PART.into()));
        }
        let items: Vec<_> = all
            .iter()
            .filter(|e| e.category == slot.id() && e.list.starts_with("catalogue"))
            .collect();
        assert_eq!(items.len(), cat.kit(slot).len(), "{slot:?}");
        for e in items {
            assert!(
                rows.contains(&e.item),
                "{} not in the {slot:?} picker",
                e.item
            );
        }
    }
    // The character lists: the dressing room's choices and the menu's
    // tiles, entry for entry.
    for (category, attr) in [
        ("hair", Some(Attr::HairStyle)),
        ("face", Some(Attr::FaceShape)),
        ("moustache", Some(Attr::Moustache)),
        ("beard", Some(Attr::Beard)),
        ("glasses", Some(Attr::Glasses)),
        ("body", Some(Attr::Base)),
        ("fringe", None),
        ("eyeliner", Some(Attr::Eyeliner)),
    ] {
        let n = all
            .iter()
            .filter(|e| e.category == category && e.list.starts_with(&format!("{category}[")))
            .count();
        assert!(n > 1, "{category}: {n}");
        let slot = slot_of(category).unwrap();
        assert!(MirrorSlot::ALL.contains(&slot), "{category}");
        let MirrorSlot::Char(c) = slot else {
            unreachable!()
        };
        assert_eq!(c.choices().len(), n, "{category}: dressing room");
        assert_eq!(picker::free_rows(c).len(), n, "{category}: rows");
        if let Some(a) = attr {
            assert_eq!(menu_ch::tiles(a, &rider).len(), n, "{category}: menu tiles");
        }
    }
}

/// Every paid bike part is offered on a bike of the garage it fits, every
/// part variant built has a paid part or the paint row, the paint rows
/// are the palette with the rider's colour and bare carbon (and the
/// livery on the road frames).
#[test]
fn every_bike_option_of_the_check_is_in_the_lists() {
    let cat = ocw_assets::shipped::catalogue();
    let w = wallet();
    let g = w.get("Ann").unwrap();
    let mut offered: BTreeSet<String> = BTreeSet::new();
    for b in &g.bikes {
        for slot in Slot::ALL {
            let rows = picker::rows(cat, g, b, slot);
            if slot == Slot::Paint {
                let road = b.profile().bike() == ocw_core::BikeType::Road;
                assert_eq!(
                    rows.len(),
                    ocw_core::bike::PALETTE.len() + 2 + usize::from(road),
                    "{:?}",
                    b.profile()
                );
            }
            offered.extend(rows.into_iter().filter_map(|r| r.part));
        }
    }
    for p in cat
        .parts
        .iter()
        .filter(|p| !p.slot.is_kit() && p.hearts > 0)
    {
        assert!(offered.contains(&p.id), "{} is offered on no bike", p.id);
    }
    for v in ocw_assets::bikes::VARIANTS {
        assert!(
            v.id == ocw_assets::livery::PAINT_VARIANT
                || cat
                    .parts
                    .iter()
                    .any(|p| p.model == v.id && offered.contains(&p.id)),
            "{}",
            v.id
        );
    }
}

/// Every category with options has its blue button: the rider's
/// buttons are `RIDER_SPOTS` (one per category, in order) and each opens
/// its category; every bike slot with options has an anchor on every
/// bike of the garage.
#[test]
fn every_category_with_options_has_its_button() {
    assert_eq!(
        Region::ALL.map(Region::id),
        ocw_assets::workshop::RIDER_SPOTS,
        "the buttons in RIDER_SPOTS order"
    );
    for c in coverage::rider_categories()
        .into_iter()
        .chain(["fringe", "eyeliner"])
    {
        let button = coverage::rider_button(c);
        let r = Region::ALL
            .into_iter()
            .find(|r| r.id() == button)
            .unwrap_or_else(|| panic!("no button for {c}"));
        let slot = slot_of(c).unwrap();
        assert_eq!(slot.region(), Some(r), "{c}: its button");
        assert!(
            picker::Section::of_region(r).slots().contains(&slot),
            "{c}: in its button's tab"
        );
    }
    let cat = ocw_assets::shipped::catalogue();
    let models = ocw_render::workshop::BikeModels::default();
    for p in ProfileId::ALL {
        let built = models.get(p, &[]);
        let anchors: Vec<&str> = built.anchors.iter().map(|(s, _)| s.as_str()).collect();
        for s in coverage::bike_categories(cat, p.bike()) {
            assert!(anchors.contains(&s.id()), "{p:?}: no button for {s:?}");
        }
    }
    // The check's own button rows pass.
    let rows = coverage::rider_entries();
    for e in rows
        .iter()
        .filter(|e| e.side == Side::Rider && e.category == "button")
    {
        assert!(!e.status.is_gap(), "{}", e.key());
    }
}

/// What is wrong with a tile's name, if anything: empty, no letter, a
/// hex code or an id (no space, with dots, dashes or underscores).
fn name_problem(name: &str) -> Option<String> {
    let t = name.trim();
    if t.is_empty() {
        return Some("empty".into());
    }
    if !t.chars().any(char::is_alphabetic) {
        return Some(format!("{t:?} has no letters"));
    }
    if t.contains('#') {
        return Some(format!("{t:?} shows a colour code"));
    }
    if !t.contains(' ') && t.contains(['.', '_']) {
        return Some(format!("{t:?} looks like an id"));
    }
    None
}

/// Every item of the workshop and the dressing room has a proper name
/// (the user, 2026-12-19: "make sure all the items in the dressing room
/// and workshop have a name"): the catalogue's parts and kit, every
/// picker row of every slot on every bike (parts, paints, the kit, the
/// free character choices) and every tile of the menu's editor – each
/// non-empty, no id or colour code, and no two rows of one list with the
/// same name.
#[test]
fn every_item_of_the_workshop_and_the_dressing_room_has_a_name() {
    let cat = ocw_assets::shipped::catalogue();
    let w = wallet();
    let g = w.get("Ann").unwrap();
    assert_eq!(
        g.bikes.len(),
        ProfileId::ALL.len(),
        "a bike of every profile"
    );
    let check = |what: &str, names: Vec<String>| {
        let mut seen = BTreeSet::new();
        for n in &names {
            if let Some(why) = name_problem(n) {
                panic!("{what}: {why}");
            }
            assert!(seen.insert(n.clone()), "{what}: two tiles named {n:?}");
        }
    };
    let balance = 1_000_000;
    // The bike's pickers, on every profile's bikes.
    {
        for b in &g.bikes {
            for slot in Slot::ALL {
                let names = picker::rows(cat, g, b, slot)
                    .iter()
                    .map(|r| picker::row_text(cat, r, balance).0)
                    .collect();
                check(&format!("{:?} {slot:?}", b.profile()), names);
            }
        }
        // The kit's pickers.
        for slot in Slot::KIT {
            let names = picker::kit_rows(cat, g, slot)
                .iter()
                .map(|r| picker::row_text(cat, r, balance).0)
                .collect();
            check(&format!("kit {slot:?}"), names);
        }
    }
    // The dressing room's free choices and the menu editor's tiles.
    for slot in MirrorSlot::ALL {
        if let MirrorSlot::Char(c) = slot {
            let names = picker::free_rows(c)
                .iter()
                .map(|r| picker::row_text(cat, r, balance).0)
                .collect();
            check(&format!("dressing room {c:?}"), names);
        }
    }
    let rider = ocw_client::riders::Rider::default();
    for a in Attr::ALL {
        // The skin tones are numbered swatches (a longer label does not
        // fit the page); every other tile has a name, and the large
        // grids of renderings (the hair styles) name the focused one in
        // the status line.
        if a == Attr::Skin {
            continue;
        }
        let names: Vec<String> = menu_ch::tiles(a, &rider)
            .into_iter()
            .map(|t| t.label)
            .collect();
        check(&format!("menu {a:?}"), names.clone());
        let g = menu_ch::grid(a, &rider);
        if !ocw_render::menu::grid_labels(&g) {
            for (i, n) in names.iter().enumerate() {
                assert_eq!(
                    &menu_ch::status(a, &rider, i),
                    n,
                    "{a:?}: the status names it"
                );
            }
        }
    }
}

/// The paint rows' names are the colours' names, never a code.
#[test]
fn the_paint_tiles_are_named_colours() {
    for c in ocw_core::bike::PALETTE {
        let n = picker::colour_name(Some(c));
        assert!(!n.contains('#'), "{n}");
    }
    assert_eq!(
        picker::colour_name(Some(ocw_core::bike::PALETTE[0])),
        "Hot pink"
    );
}
