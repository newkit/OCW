//! The completeness check of the bike and rider options (spec 14 Phase 4,
//! 4C *Every option built is on the model and in the lists*; decided with
//! the user 2026-12-17: "make a check that all objects that can be
//! selected or changed for both the bikes and the body … all stuff we have
//! built is linked on the model and selectable in the list"):
//!
//! 1. **Model → list:** every option the generators built (the rider's kit
//!    variants [`crate::rider::VARIANTS`], the hair, faces, facial hair,
//!    glasses and bodies; the bike's part variants
//!    [`crate::bikes::VARIANTS`], paints and liveries) is an entry of the
//!    workshop's / character editor's lists (the parts catalogue, the
//!    character lists of `ocw_core::character`, the paint rows). Paid and
//!    locked items count.
//! 2. **List → model:** every list entry resolves to nodes of the near
//!    model and of its far version, and choosing it changes what is shown
//!    (the visible node set or the built bike differs – no silent no-op).
//! 3. **Leftovers:** nodes of the rider model no option shows, model files
//!    no option uses, `hs_*` nodes of the bikes without a workshop slot.
//! 4. **Buttons:** every category with options has its blue button (the
//!    bike's `hs_<slot>` anchors, the rider's [`crate::workshop::RIDER_SPOTS`]).
//!
//! A gap fails the tests (the user's decision) unless it is in
//! [`EXCEPTIONS`] with its reason; the ones that need a decision say "TO
//! DECIDE". The UI side (that the pickers and menu tiles list exactly these
//! entries, that each category's button is shown and reachable) is checked
//! by `ocw-ui`'s workshop tests against [`entries`]. `ocw-assets coverage`
//! prints the table.

use std::collections::BTreeSet;

use ocw_core::character::{self as ch, BaseBody, Character};
use ocw_core::{BikeType, ProfileId};

use crate::model::Model;
use crate::parts::{Catalogue, STOCK_MODEL, Slot};
use crate::rider;

/// The side of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    Rider,
    Bike,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rider => "rider",
            Self::Bike => "bike",
        }
    }
}

/// The result for one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Ok,
    /// Hidden or different on purpose: [`EXCEPTIONS`]' reason.
    Excepted(&'static str),
    /// A gap waiting for the user's decision ([`EXCEPTIONS`], "TO DECIDE").
    ToDecide(&'static str),
    /// A gap: the test fails.
    Gap(String),
}

impl Status {
    pub fn is_gap(&self) -> bool {
        matches!(self, Self::Gap(_))
    }

    pub fn text(&self) -> String {
        match self {
            Self::Ok => "ok".into(),
            Self::Excepted(r) => format!("excepted: {r}"),
            Self::ToDecide(r) => format!("TO DECIDE: {r}"),
            Self::Gap(g) => format!("GAP: {g}"),
        }
    }
}

/// One row of the table: an option (or a leftover node / file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub side: Side,
    /// The category: a kit or part slot ("helmet", "wheels"), a character
    /// list ("hair", "face"), "button", "leftover".
    pub category: String,
    /// The option's id (a variant, a catalogue id, a list entry's name, a
    /// node or file).
    pub item: String,
    /// Where it is listed ("catalogue helmet.light.top (320 hearts,
    /// locked)", "HAIR_STYLES[3]"); empty: nowhere.
    pub list: String,
    /// What it shows on the model (nodes; "near" / "far" found).
    pub nodes: String,
    pub status: Status,
}

impl Entry {
    /// The key [`EXCEPTIONS`] use: `side/category/item`.
    pub fn key(&self) -> String {
        format!("{}/{}/{}", self.side.name(), self.category, self.item)
    }
}

/// Something hidden or different on purpose, or waiting for a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exception {
    /// [`Entry::key`].
    pub key: &'static str,
    pub reason: &'static str,
    /// A gap the user decides on (listed as "TO DECIDE").
    pub to_decide: bool,
}

const fn hidden(key: &'static str, reason: &'static str) -> Exception {
    Exception {
        key,
        reason,
        to_decide: false,
    }
}

#[allow(dead_code)] // for the gaps that wait for the user's decision
const fn decide(key: &'static str, reason: &'static str) -> Exception {
    Exception {
        key,
        reason,
        to_decide: true,
    }
}

/// The one list of things hidden on purpose (with the reason) and of the
/// gaps that need the user's decision ("TO DECIDE").
pub const EXCEPTIONS: &[Exception] = &[
    hidden(
        "rider/leftover/kit_band",
        "W4's chest band: the kit patterns are drawn by the gear shader since Phase 8 T6; kept in the model for older apps",
    ),
    hidden(
        "rider/leftover/kit_sash",
        "W4's sash: the kit patterns are drawn by the gear shader since Phase 8 T6; kept in the model for older apps",
    ),
    hidden(
        "rider/leftover-file/wear/headphones-over-ear.glb",
        "a voice status sign (\"cannot hear you\", spec 7.1.7), not a look option",
    ),
    hidden(
        "rider/leftover-file/wear/mark-mouth-cross.glb",
        "a voice status sign (muted, spec 7.1.7), not a look option",
    ),
    hidden(
        "rider/leftover-file/wear/headset-vr-visor.glb",
        "the VR rider's headset (Phase 11 / 14), shown by the VR state, not a look option",
    ),
];

/// The exception of `key`.
pub fn exception(key: &str) -> Option<&'static Exception> {
    EXCEPTIONS.iter().find(|e| e.key == key)
}

/// The far (low-detail) model's name of a near node: the face shapes
/// after Classic have their own nodes only in the near model (4N Q35 (b);
/// `face_features_round` → `face_features`), the far model has Classic's.
pub fn far_name(node: &str) -> &str {
    for k in 1..crate::faces::SHAPES {
        let id = crate::faces::CASTS[k].id;
        if let Some(base) = node.strip_suffix(id).and_then(|b| b.strip_suffix('_')) {
            return base;
        }
    }
    node
}

/// Whether near node `node` has its far version: the node itself or its
/// Classic name ([`far_name`]); the face's own node is empty in the far
/// model (no face drawn at a distance), so it is never missing there.
fn in_far(low: &Model, node: &str) -> bool {
    low.node(node).is_some()
        || low.node(far_name(node)).is_some()
        || rider::all_face_nodes().any(|f| f.features == node)
}

/// "a, b (+3)": a short list of nodes for the table.
fn short(nodes: &[&str]) -> String {
    match nodes.len() {
        0 => "–".into(),
        1..=3 => nodes.join(", "),
        n => format!("{} (+{})", nodes[..3].join(", "), n - 3),
    }
}

/// The table's node column and the gap (missing nodes) of `nodes`.
fn resolve(nodes: &[&str], near: &Model, low: &Model) -> (String, Option<String>) {
    let miss_near: Vec<&str> = nodes
        .iter()
        .copied()
        .filter(|n| near.node(n).is_none())
        .collect();
    let miss_far: Vec<&str> = nodes.iter().copied().filter(|n| !in_far(low, n)).collect();
    let col = format!(
        "{} [near {}, far {}]",
        short(nodes),
        if miss_near.is_empty() {
            "ok"
        } else {
            "MISSING"
        },
        if miss_far.is_empty() { "ok" } else { "MISSING" },
    );
    let gap = if !miss_near.is_empty() {
        Some(format!("not in the near model: {}", miss_near.join(", ")))
    } else if !miss_far.is_empty() {
        Some(format!("not in the far model: {}", miss_far.join(", ")))
    } else {
        None
    };
    (col, gap)
}

fn listed(p: &crate::parts::Part) -> String {
    if p.hearts > 0 {
        format!(
            "catalogue {} ({} hearts, locked until bought)",
            p.id, p.hearts
        )
    } else {
        format!("catalogue {} (free)", p.id)
    }
}

/// The status of a row: the gap unless excepted.
fn status(key: &str, gap: Option<String>) -> Status {
    match (gap, exception(key)) {
        (_, Some(e)) if e.to_decide => Status::ToDecide(e.reason),
        (Some(_), Some(e)) => Status::Excepted(e.reason),
        (Some(g), None) => Status::Gap(g),
        (None, _) => Status::Ok,
    }
}

fn push(
    out: &mut Vec<Entry>,
    side: Side,
    category: &str,
    item: &str,
    list: String,
    nodes: String,
    gap: Option<String>,
) {
    let mut e = Entry {
        side,
        category: category.into(),
        item: item.into(),
        list,
        nodes,
        status: Status::Ok,
    };
    e.status = status(&e.key(), gap);
    out.push(e);
}

/// A character list: its name, its entries' names and the character with
/// entry `i` chosen.
struct CharList {
    category: &'static str,
    names: Vec<String>,
    with: fn(u8) -> Character,
    /// The colour an entry gives its node (the eyeliner's: one node, a
    /// colour each), compared with the node set.
    tint: fn(&Character) -> Option<ocw_core::Rgb>,
}

/// The character lists whose entries are nodes of the model (the others –
/// colours, the body shape, the age's lines, the face slider's morph –
/// change materials or shapes; they are checked for distinct entries).
fn char_lists() -> Vec<CharList> {
    let names = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    vec![
        CharList {
            category: "hair",
            names: names(&ch::HAIR_STYLES),
            with: |i| Character {
                hair: i,
                ..Character::default()
            },
            tint: |_| None,
        },
        CharList {
            category: "face",
            names: names(&ch::FACES),
            with: |i| Character {
                face: i,
                ..Character::default()
            },
            tint: |_| None,
        },
        CharList {
            category: "moustache",
            names: names(&ch::MOUSTACHES),
            with: |i| Character {
                moustache: i,
                ..Character::default()
            },
            tint: |_| None,
        },
        CharList {
            category: "beard",
            names: names(&ch::BEARDS),
            with: |i| Character {
                beard: i,
                ..Character::default()
            },
            tint: |_| None,
        },
        CharList {
            category: "glasses",
            names: names(&ch::GLASSES),
            with: |i| Character {
                glasses: i,
                ..Character::default()
            },
            tint: |_| None,
        },
        CharList {
            category: "body",
            names: BaseBody::ALL.iter().map(|b| b.id().to_string()).collect(),
            with: |i| Character {
                base: BaseBody::ALL[usize::from(i) % BaseBody::ALL.len()],
                ..Character::default()
            },
            tint: |_| None,
        },
        CharList {
            category: "fringe",
            names: vec!["off".into(), "on".into()],
            with: |i| Character {
                fringe: i == 1,
                ..Character::default()
            },
            tint: |_| None,
        },
        CharList {
            category: "eyeliner",
            names: ch::makeup_names(&ch::EYELINERS)
                .into_iter()
                .map(str::to_string)
                .collect(),
            with: |i| Character {
                eyeliner: i,
                ..Character::default()
            },
            tint: Character::liner_colour,
        },
    ]
}

/// The kit slots with options on the rider and the character lists whose
/// entries are model nodes: each needs its blue button in the dressing
/// room ([`crate::workshop::RIDER_SPOTS`]). The fringe belongs to the
/// hair's button, the eyeliner to the face's.
pub fn rider_categories() -> Vec<&'static str> {
    let cat = crate::shipped::catalogue();
    let mut out: Vec<&'static str> = Slot::KIT
        .iter()
        .filter(|s| cat.kit(**s).len() > 1)
        .map(|s| s.id())
        .collect();
    // (The glasses are both: three free choices and the cycling glasses of
    // the catalogue, 4C – one button.)
    for c in ["hair", "face", "moustache", "beard", "glasses", "body"] {
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// The button of a rider category ([`rider_categories`], the fringe,
/// eyeliner and lens included): its [`crate::workshop::RIDER_SPOTS`] name.
pub fn rider_button(category: &str) -> &str {
    match category {
        "fringe" => "hair",
        "eyeliner" => "face",
        "lens" => "glasses",
        c => c,
    }
}

/// The bike slots with options for `bike` (more than one catalogue part,
/// or the paint): each needs its `hs_<slot>` button.
pub fn bike_categories(cat: &Catalogue, bike: BikeType) -> Vec<Slot> {
    Slot::ALL
        .into_iter()
        .filter(|s| {
            *s == Slot::Paint
                || match s {
                    Slot::Frame => ProfileId::ALL
                        .iter()
                        .filter(|p| p.bike() == bike)
                        .any(|p| cat.frames(*p).len() > 1),
                    _ => cat.for_slot(*s, bike).len() > 1,
                }
        })
        .collect()
}

/// Every row: the rider's and the bike's options, buttons and leftovers.
pub fn entries() -> Vec<Entry> {
    let mut out = rider_entries();
    out.extend(bike_entries());
    out
}

/// The rider's rows.
pub fn rider_entries() -> Vec<Entry> {
    let cat = crate::shipped::catalogue();
    let near = crate::shipped::rider_model();
    let low = crate::shipped::rider_low_model();
    let mut out = Vec::new();
    let mut used: BTreeSet<&str> = BTreeSet::new();
    let base_char = Character::default();
    let base_vis = rider::visible(&base_char, &[]);
    used.extend(base_vis.iter().copied());
    // 1. The kit: every catalogue item (list → model) …
    for slot in Slot::KIT {
        for p in cat.kit(slot) {
            let (nodes, gap, change) = if p.model == STOCK_MODEL {
                let n = rider::base_nodes(slot.id());
                let (col, gap) = resolve(n, near, low);
                (col, gap, None)
            } else {
                match rider::variant(&p.model) {
                    None => (
                        "–".into(),
                        Some(format!("unknown rider variant {:?}", p.model)),
                        None,
                    ),
                    Some(v) if v.slot != slot.id() => (
                        "–".into(),
                        Some(format!("{} is a {} variant", v.id, v.slot)),
                        None,
                    ),
                    Some(v) => {
                        let (col, gap) = resolve(v.nodes, near, low);
                        let vis = rider::visible(&base_char, &[v.id]);
                        used.extend(vis.iter().copied());
                        // (The self-tinting lens, 4C, changes the lens'
                        // paint, not the nodes: `ocw-render`'s gear tests.)
                        let change = (vis == base_vis && slot != Slot::Lens)
                            .then(|| format!("{}: no visible change", v.id));
                        (format!("{} → {col}", v.id), gap, change)
                    }
                }
            };
            push(
                &mut out,
                Side::Rider,
                slot.id(),
                &p.id,
                listed(p),
                nodes,
                gap.or(change),
            );
        }
    }
    // … and every kit variant has an entry (model → list).
    for v in rider::VARIANTS {
        if cat.parts.iter().any(|p| p.model == v.id) {
            continue;
        }
        let (col, _) = resolve(v.nodes, near, low);
        push(
            &mut out,
            Side::Rider,
            v.slot,
            v.id,
            String::new(),
            col,
            Some("built, but no catalogue entry lists it".into()),
        );
    }
    // The pseudo kit ids: the helmet off, only the helmet hidden.
    for (id, what) in [
        (rider::HELMET_OFF, "the helmet on its hook (4N Q28)"),
        (
            rider::HELMET_HIDDEN,
            "the portrait without a helmet (9.2.1 Q3)",
        ),
    ] {
        let vis = rider::visible(&base_char, &[id]);
        used.extend(vis.iter().copied());
        // Bare heads of every style (the helmet off).
        for i in 0..ch::HAIR_STYLES.len() as u8 {
            let c = Character {
                hair: i,
                fringe: true,
                ..base_char
            };
            used.extend(rider::visible(&c, &[id]));
        }
        let gap = (vis == base_vis).then(|| "no visible change".to_string());
        push(
            &mut out,
            Side::Rider,
            "helmet",
            id,
            format!("pseudo kit id: {what}"),
            short(
                &vis.iter()
                    .copied()
                    .filter(|n| !base_vis.contains(n))
                    .collect::<Vec<_>>(),
            ),
            gap,
        );
    }
    // 2. The character lists whose entries are nodes.
    for l in char_lists() {
        let all: Vec<Vec<&'static str>> = (0..l.names.len() as u8)
            .map(|i| rider::visible(&(l.with)(i).validated(), &[]))
            .collect();
        let tints: Vec<Option<ocw_core::Rgb>> = (0..l.names.len() as u8)
            .map(|i| (l.tint)(&(l.with)(i).validated()))
            .collect();
        let common: BTreeSet<&str> =
            all.iter()
                .skip(1)
                .fold(all[0].iter().copied().collect(), |acc, v| {
                    acc.intersection(&v.iter().copied().collect())
                        .copied()
                        .collect()
                });
        for (i, vis) in all.iter().enumerate() {
            used.extend(vis.iter().copied());
            let own: Vec<&str> = vis
                .iter()
                .copied()
                .filter(|n| !common.contains(n))
                .collect();
            let (col, gap) = resolve(vis, near, low);
            let col = col.replacen(&short(vis), &short(&own), 1);
            let same = all
                .iter()
                .enumerate()
                .find(|(j, w)| *j != i && sorted(w) == sorted(vis) && tints[*j] == tints[i])
                .map(|(j, _)| format!("shows the same as {:?}", l.names[j]));
            push(
                &mut out,
                Side::Rider,
                l.category,
                &l.names[i],
                format!("{}[{i}]", l.category),
                col,
                gap.or(same),
            );
        }
    }
    // Every face shape with every moustache, beard, the eyeliner and the
    // age's lines: their nodes are in the near model (and the far one has
    // Classic's).
    for (k, f) in rider::all_face_nodes().enumerate() {
        let nodes: Vec<&str> = std::iter::once(f.features)
            .chain(f.moustaches)
            .chain(f.beards)
            .chain(f.lines)
            .chain([f.jaw, f.liner])
            .collect();
        used.extend(nodes.iter().copied());
        let (_, gap) = resolve(&nodes, near, low);
        if let Some(g) = gap {
            push(
                &mut out,
                Side::Rider,
                "face",
                &format!("{} with its facial hair, lines and liner", ch::FACES[k]),
                format!("face[{k}]"),
                short(&nodes),
                Some(g),
            );
        }
    }
    // The renderer's extras: the race number's hip plates and the
    // pockets' band in the jersey designer's second colour.
    used.extend(rider::opt::HIP_NUMBER);
    used.insert(rider::POCKET_BAND);
    // The materials of the colour lists: each tints a slot of the model.
    for (category, tint, entries) in [
        ("skin tone", crate::slots::Tint::Skin, ch::SKIN_TONES.len()),
        (
            "hair colour",
            crate::slots::Tint::Hair,
            ch::HAIR_PALETTE.len(),
        ),
        ("eye colour", crate::slots::Tint::Eye, ch::EYE_COLOURS.len()),
        (
            "lip colour",
            crate::slots::Tint::Lips,
            ch::LIP_MAKEUP.len() + 1,
        ),
        ("hair tie", crate::slots::Tint::HairTie, ch::HAIR_TIES.len()),
        (
            "beard colour",
            crate::slots::Tint::FacialHair,
            ch::HAIR_PALETTE.len() + 1,
        ),
        (
            "eyeliner colour",
            crate::slots::Tint::Liner,
            ch::EYELINERS.len(),
        ),
    ] {
        let mats: Vec<&str> = near
            .materials
            .iter()
            .filter(|m| crate::slots::get(&m.name).is_some_and(|s| s.tint == tint))
            .map(|m| m.name.as_str())
            .collect();
        let gap = mats
            .is_empty()
            .then(|| format!("no material of the model takes the {tint:?} tint"));
        push(
            &mut out,
            Side::Rider,
            category,
            &format!("{entries} colours"),
            format!("{category} swatches"),
            format!("material {}", short(&mats)),
            gap,
        );
    }
    // 3. Buttons: every category with options has its marker.
    for c in rider_categories() {
        let gap = (!crate::workshop::RIDER_SPOTS.contains(&rider_button(c)))
            .then(|| "no blue button in the dressing room".to_string());
        push(
            &mut out,
            Side::Rider,
            "button",
            c,
            format!("dressing room marker {:?}", rider_button(c)),
            String::new(),
            gap,
        );
    }
    // 4. Leftovers: optional nodes of the model no option shows …
    for n in rider::optional() {
        if used.contains(n) || near.node(n).is_none() {
            continue;
        }
        push(
            &mut out,
            Side::Rider,
            "leftover",
            n,
            String::new(),
            "a node no option shows".into(),
            Some("in the model, shown by no option".into()),
        );
    }
    // … and rider part files no model takes.
    let taken: BTreeSet<String> = crate::rider_split::part_files()
        .into_iter()
        .map(|p| p.file)
        .chain(
            crate::helmet::Helmet::ALL
                .iter()
                .map(|h| crate::export::helmet_file(*h).to_string()),
        )
        .collect();
    for (file, _) in crate::shipped::files() {
        if !file.starts_with("wear/") || taken.contains(*file) {
            continue;
        }
        push(
            &mut out,
            Side::Rider,
            "leftover-file",
            file,
            String::new(),
            "a file no option uses".into(),
            Some("a wear file the rider model does not take".into()),
        );
    }
    out
}

fn sorted(v: &[&'static str]) -> Vec<&'static str> {
    let mut v = v.to_vec();
    v.sort_unstable();
    v.dedup();
    v
}

/// The first profile of a bike type the variant fits.
fn profile_for(fits: &[BikeType]) -> Option<ProfileId> {
    ProfileId::ALL
        .into_iter()
        .find(|p| fits.contains(&p.bike()))
}

/// The bike's rows.
pub fn bike_entries() -> Vec<Entry> {
    let cat = crate::shipped::catalogue();
    let rider = crate::shipped::rider_model();
    let low = crate::shipped::rider_low_model();
    let mut out = Vec::new();
    let stock: Vec<(ProfileId, Vec<u8>)> = ProfileId::ALL
        .iter()
        .map(|p| (*p, crate::glb::write(&crate::bikes::build(*p, rider, low))))
        .collect();
    let bytes_of = |p: ProfileId| &stock.iter().find(|(q, _)| *q == p).expect("all").1;
    // 1. Every catalogue part (list → model).
    for p in cat.parts.iter().filter(|p| !p.slot.is_kit()) {
        let gap = if p.model == STOCK_MODEL {
            None
        } else if p.slot == Slot::Frame {
            let ok = p.model == crate::livery::FRAME_VARIANT
                || p.profile
                    .is_some_and(|q| p.model == format!("bike-{}", q.id()));
            (!ok).then(|| format!("unknown frame model {:?}", p.model))
        } else {
            match crate::bikes::variant(&p.model) {
                None => Some(format!("unknown bike variant {:?}", p.model)),
                Some(v) if v.slot != p.slot.id() => {
                    Some(format!("{} is a {} variant", v.id, v.slot))
                }
                Some(_) => None,
            }
        };
        let nodes = if p.model == STOCK_MODEL {
            "the bike's own part".to_string()
        } else {
            p.model.clone()
        };
        push(
            &mut out,
            Side::Bike,
            p.slot.id(),
            &p.id,
            listed(p),
            nodes,
            gap,
        );
    }
    // 2. Every part variant (model → list) and its change on the bike.
    for v in crate::bikes::VARIANTS {
        let list = if v.id == crate::livery::PAINT_VARIANT {
            "paint row: the \"newk it\" livery (road frames)".to_string()
        } else {
            cat.parts
                .iter()
                .filter(|p| p.model == v.id)
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let Some(prof) = profile_for(v.fits) else {
            push(
                &mut out,
                Side::Bike,
                v.slot,
                v.id,
                list,
                "–".into(),
                Some("fits no bike".into()),
            );
            continue;
        };
        let m = crate::bikes::build_with(prof, rider, low, &[v.id]);
        let hs = crate::bikes::hotspot_node(v.slot);
        let changed = crate::glb::write(&m) != *bytes_of(prof);
        let gap = if list.is_empty() {
            Some("built, but no list entry".to_string())
        } else if m.node(&hs).is_none() {
            Some(format!("no {hs} on the {}", prof.id()))
        } else if !changed {
            Some(format!("no visible change on the {}", prof.id()))
        } else {
            None
        };
        push(
            &mut out,
            Side::Bike,
            v.slot,
            v.id,
            list,
            format!("built on the {} ({hs})", prof.id()),
            gap,
        );
    }
    // The paints: the frame's tinted material on every bike.
    for p in ProfileId::ALL {
        let m = crate::shipped::bike_model(p);
        let tinted = m.materials.iter().any(|x| {
            crate::slots::get(&x.name).is_some_and(|s| s.tint == crate::slots::Tint::Frame)
        });
        push(
            &mut out,
            Side::Bike,
            "paint",
            &format!(
                "{} colours on the {}",
                ocw_core::bike::PALETTE.len() + 2,
                p.id()
            ),
            "paint rows (palette, rider's colour, bare carbon)".into(),
            "material frame".into(),
            (!tinted).then(|| "no frame-tinted material".to_string()),
        );
    }
    // 3. Buttons: every slot with options has its `hs_<slot>` on every
    // bike of its type.
    for p in ProfileId::ALL {
        let m = crate::shipped::bike_model(p);
        for s in bike_categories(cat, p.bike()) {
            let hs = crate::bikes::hotspot_node(s.id());
            push(
                &mut out,
                Side::Bike,
                "button",
                &format!("{} on the {}", s.id(), p.id()),
                format!("stand marker {hs}"),
                String::new(),
                m.node(&hs).is_none().then(|| format!("no {hs}")),
            );
        }
        // 4. Leftovers: `hs_*` nodes without a slot.
        for n in &m.nodes {
            if let Some(slot) = n.name.strip_prefix("hs_")
                && !crate::bikes::HOTSPOT_SLOTS.contains(&slot)
            {
                push(
                    &mut out,
                    Side::Bike,
                    "leftover",
                    &format!("{} on the {}", n.name, p.id()),
                    String::new(),
                    "a marker anchor without a slot".into(),
                    Some("no workshop slot".into()),
                );
            }
        }
    }
    out
}

/// The gaps (the test fails on any).
pub fn gaps(entries: &[Entry]) -> Vec<&Entry> {
    entries.iter().filter(|e| e.status.is_gap()).collect()
}

/// The exceptions no row uses any more (stale entries fail too).
pub fn unused_exceptions(entries: &[Entry]) -> Vec<&'static str> {
    EXCEPTIONS
        .iter()
        .filter(|x| !entries.iter().any(|e| e.key() == x.key))
        .map(|x| x.key)
        .collect()
}

/// The table: side | category | item | list | nodes | status.
pub fn table(entries: &[Entry]) -> String {
    let mut s = String::from("side\tcategory\titem\tlist\tnodes\tstatus\n");
    for e in entries {
        s.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\n",
            e.side.name(),
            e.category,
            e.item,
            if e.list.is_empty() { "–" } else { &e.list },
            if e.nodes.is_empty() { "–" } else { &e.nodes },
            e.status.text()
        ));
    }
    let gaps = gaps(entries).len();
    let decide = entries
        .iter()
        .filter(|e| matches!(e.status, Status::ToDecide(_)))
        .count();
    s.push_str(&format!(
        "{} entries, {gaps} gaps, {decide} to decide\n",
        entries.len()
    ));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The user's decision (2026-12-17): a gap fails the test – every
    /// option built is listed, every list entry resolves to the near and
    /// far model and changes what is shown, no leftovers, every category
    /// has its button; hidden on purpose only with a reason in
    /// [`EXCEPTIONS`].
    #[test]
    fn every_bike_and_rider_option_is_on_the_model_and_in_the_lists() {
        let all = entries();
        let gaps = gaps(&all);
        assert!(
            gaps.is_empty(),
            "{} gaps:\n{}",
            gaps.len(),
            gaps.iter()
                .map(|e| format!("{} – {}", e.key(), e.status.text()))
                .collect::<Vec<_>>()
                .join("\n")
        );
        assert_eq!(
            unused_exceptions(&all),
            Vec::<&str>::new(),
            "stale exceptions"
        );
        // Each kind of row is there (the walk did not skip a side).
        for c in [
            "helmet", "jersey", "hair", "face", "glasses", "body", "button",
        ] {
            assert!(
                all.iter().any(|e| e.side == Side::Rider && e.category == c),
                "{c}"
            );
        }
        for c in ["frame", "wheels", "paint", "button"] {
            assert!(
                all.iter().any(|e| e.side == Side::Bike && e.category == c),
                "{c}"
            );
        }
        // Every kit variant and bike variant has a row.
        for v in rider::VARIANTS {
            assert!(
                all.iter().any(|e| e.nodes.contains(v.id) || e.item == v.id),
                "{}",
                v.id
            );
        }
        for v in crate::bikes::VARIANTS {
            assert!(all.iter().any(|e| e.item == v.id), "{}", v.id);
        }
    }

    /// The check finds a gap: an option without a list entry, a node
    /// missing from the model, an option that changes nothing.
    #[test]
    fn a_gap_is_found() {
        let near = crate::shipped::rider_model();
        let low = crate::shipped::rider_low_model();
        let (_, gap) = resolve(&["helmet_light", "no_such_node"], near, low);
        assert!(gap.unwrap().contains("no_such_node"));
        assert_eq!(resolve(&[rider::opt::HELMET_LIGHT], near, low).1, None);
        // A face shape's own moustache resolves to Classic's in the far
        // model.
        let round = rider::face_nodes(1).moustaches[0];
        assert_ne!(round, far_name(round));
        assert_eq!(far_name(round), rider::opt::MOUSTACHE[0]);
        assert_eq!(resolve(&[round], near, low).1, None);
        // Statuses: a gap unless excepted.
        assert!(status("rider/x/y", Some("g".into())).is_gap());
        assert!(matches!(
            status("rider/leftover/kit_band", Some("g".into())),
            Status::Excepted(_)
        ));
        assert_eq!(status("rider/x/y", None), Status::Ok);
    }

    #[test]
    fn every_exception_has_a_reason_and_a_unique_key() {
        for (i, e) in EXCEPTIONS.iter().enumerate() {
            assert!(!e.reason.trim().is_empty(), "{}", e.key);
            assert!(e.key.split('/').count() >= 3, "{}", e.key);
            assert!(
                EXCEPTIONS[i + 1..].iter().all(|f| f.key != e.key),
                "{}",
                e.key
            );
        }
    }

    #[test]
    fn the_table_has_a_line_per_entry() {
        let e = vec![Entry {
            side: Side::Rider,
            category: "helmet".into(),
            item: "helmet-light".into(),
            list: "catalogue helmet.light.top".into(),
            nodes: "helmet_light".into(),
            status: Status::Ok,
        }];
        let t = table(&e);
        assert!(
            t.contains("rider\thelmet\thelmet-light\tcatalogue helmet.light.top\thelmet_light\tok")
        );
        assert!(t.ends_with("1 entries, 0 gaps, 0 to decide\n"));
    }
}
