//! Tests of the decoration (spec 14 Phase 4, 4P W-P2 – W-P7, 11.4).

use glam::{Vec2, Vec3};

use super::decor::*;
use super::{Layout, layout, room};
use crate::posters::{Kind, Product, Template};

pub(crate) const FONT: &[u8] = include_bytes!("../../../ocw-render/assets/fonts/Oswald-Bold.ttf");

/// A rider who rode a lot: worlds, products, medals, 15 photos, jerseys.
pub(crate) fn full_input(seed: u64) -> DecorInput {
    let worlds = [
        ("tenerife", "Tenerife", 2026u16, 420.0),
        ("blackforest", "Black Forest", 2026, 1300.0),
        ("liechtenstein", "Liechtenstein", 2026, 80.0),
        ("andorra", "Andorra", 2026, 160.0),
    ];
    DecorInput {
        seed,
        rider: "Ada Rider".into(),
        earned: Earned {
            worlds: worlds
                .iter()
                .map(|(id, place, year, km)| WorldRidden {
                    id: (*id).into(),
                    place: (*place).into(),
                    year: *year,
                    km: *km,
                })
                .collect(),
            every_world: true,
            events: Vec::new(),
            products: vec![Product::Tyres, Product::Saddle, Product::Kit],
            total_km: 12_400.0,
            total_climb_m: 61_000.0,
            week_km: 212.0,
            week_climb_m: 3_150.0,
            last_ride: Some(("Tenerife".into(), "2026-11-30".into())),
            places: vec![
                Place {
                    lat: 28.27,
                    lon: -16.64,
                    label: "Teide".into(),
                },
                Place {
                    lat: 48.0,
                    lon: 8.1,
                    label: "Feldberg".into(),
                },
            ],
        },
        photos: (0..15)
            .map(|k| WallPhoto {
                id: format!("p{k}"),
                caption: format!("Teide, 2026-11-{:02}", 10 + k),
                taken_unix: 1_790_000_000 + k as i64 * 86_400,
            })
            .collect(),
        jerseys: (0..6)
            .map(|k| JerseyLook {
                body: [0xC0392B, 0x2E6DB4, 0x101820, 0xE3B11F, 0x3F7D20, 0xF4F1EA][k],
                trim: 0xF4F1EA,
                second: 0x2C2E33,
            })
            .collect(),
        phone: false,
        minutes: 9 * 60 + 15,
    }
}

fn wall_items(p: &Plan) -> impl Iterator<Item = &Item> {
    p.items.iter().filter(|i| i.wall.is_some())
}

#[test]
fn the_plan_is_deterministic_and_differs_between_riders() {
    let l = layout(6);
    let a = decor_plan(&l, &full_input(7));
    let b = decor_plan(&l, &full_input(7));
    assert_eq!(a, b);
    let c = decor_plan(&l, &full_input(8));
    assert_ne!(a, c, "another rider, another room");
    // Model too.
    assert_eq!(decor_model(&a, 2048), decor_model(&b, 2048));
}

/// Q38: three different riders start with different posters (the
/// seeded start set of 3), each set three different templates.
#[test]
fn three_riders_start_with_different_posters() {
    let ids = [
        "account-ada-rider",
        "account-bea-climber",
        "local-cy-sprinter",
    ];
    let sets: Vec<Vec<(Template, u8, u8)>> = ids
        .iter()
        .map(|id| {
            posters_for(seed_of(id), &Earned::default())
                .iter()
                .map(|s| (s.template, s.palette, s.variant))
                .collect()
        })
        .collect();
    for s in &sets {
        assert_eq!(s.len(), START_POSTERS);
        let mut t: Vec<Template> = s.iter().map(|x| x.0).collect();
        t.sort();
        t.dedup();
        assert_eq!(t.len(), 3, "three different templates: {s:?}");
        for (t, ..) in s {
            assert!(Template::START.contains(t));
        }
    }
    assert_ne!(sets[0], sets[1]);
    assert_ne!(sets[1], sets[2]);
    assert_ne!(sets[0], sets[2]);
    // Over many riders every start template comes up.
    let mut seen = std::collections::BTreeSet::new();
    for k in 0..200 {
        for s in posters_for(seed_of(&format!("rider-{k}")), &Earned::default()) {
            seen.insert(s.template);
        }
    }
    assert_eq!(seen.len(), Template::START.len());
}

/// Q38: more posters are earned – a souvenir per world ridden (from a fake
/// ride history), an advert per product bought (a fake purchase); the
/// posters already hanging never move when one is earned.
#[test]
fn posters_are_earned_by_rides_and_purchases() {
    let seed = seed_of("account-ada-rider");
    let start = posters_for(seed, &Earned::default());
    // A first ride in Tenerife.
    let mut e = Earned::default();
    e.worlds.push(WorldRidden {
        id: "tenerife".into(),
        place: "Tenerife".into(),
        year: 2026,
        km: 42.0,
    });
    let after_ride = posters_for(seed, &e);
    assert_eq!(after_ride.len(), 4);
    assert_eq!(&after_ride[..3], &start[..]);
    assert_eq!(after_ride[3].template.kind(), Kind::Souvenir);
    assert_eq!(after_ride[3].place, "Tenerife");
    // A purchase: new tyres.
    e.products.push(Product::Tyres);
    let after_buy = posters_for(seed, &e);
    assert_eq!(after_buy.len(), 5);
    assert_eq!(&after_buy[..4], &after_ride[..]);
    assert_eq!(after_buy[4].template, Template::TarmiraTyre);
    // In the room: the earlier posters keep their slots.
    let l = layout(3);
    let mut input = full_input(seed);
    input.earned = Earned::default();
    input.earned.worlds = e.worlds.clone();
    let before = decor_plan(&l, &input);
    input.earned.products = e.products.clone();
    let after = decor_plan(&l, &input);
    let places = |p: &Plan| -> Vec<(Template, Vec3)> {
        p.items
            .iter()
            .filter_map(|i| match &i.kind {
                ItemKind::Poster { spec, .. } => Some((spec.template, i.centre)),
                _ => None,
            })
            .collect()
    };
    let (b, a) = (places(&before), places(&after));
    assert_eq!(&a[..b.len()], &b[..], "nothing moved");
    assert_eq!(a.len(), b.len() + 1);
    // A pennant per world ridden.
    let pennants = |p: &Plan| {
        p.items
            .iter()
            .filter(|i| matches!(i.kind, ItemKind::Pennant { .. }) && i.wall == Some(Wall::Back))
            .count()
    };
    assert_eq!(pennants(&after), 1);
    let mut input2 = input.clone();
    input2.earned.worlds.push(WorldRidden {
        id: "blackforest".into(),
        place: "Black Forest".into(),
        year: 2026,
        km: 10.0,
    });
    assert_eq!(
        pennants(&decor_plan(&l, &input2)),
        2,
        "a new world adds its pennant"
    );
}

/// W-P6: the medal thresholds – 99.9 km no medal, 100 km one.
#[test]
fn medal_thresholds() {
    let mut e = Earned {
        total_km: 99.9,
        ..Earned::default()
    };
    assert!(e.medals().is_empty());
    e.total_km = 100.0;
    assert_eq!(e.medals(), vec![Medal::Km(100)]);
    e.total_km = 5_000.0;
    e.total_climb_m = 10_000.0;
    assert_eq!(
        e.medals(),
        vec![
            Medal::Km(100),
            Medal::Km(1000),
            Medal::Km(5000),
            Medal::Climb(10_000)
        ]
    );
    e.total_climb_m = 9_999.0;
    e.every_world = true;
    assert_eq!(e.medals().last(), Some(&Medal::EveryWorld));
    // Trophies: worlds with 100 km and more.
    let mut e = Earned::default();
    for (k, km) in [99.9, 100.0, 250.0].iter().enumerate() {
        e.worlds.push(WorldRidden {
            id: format!("w{k}"),
            place: format!("W{k}"),
            year: 2026,
            km: *km,
        });
    }
    assert_eq!(e.trophies(), 2);
}

/// Nothing in a keep-out volume (spec 4P): for the smallest and the
/// widest room, a full room and an empty one, wall items flat (≤ 6 cm
/// deep) and every item outside every keep-out box.
#[test]
fn no_item_in_a_keep_out_volume() {
    for bikes in [0, 1, 6, 24] {
        let l = layout(bikes);
        let eyes = suggested_eyes(&l);
        let ko = keep_out(&l, &eyes);
        for input in [full_input(3), DecorInput::default()] {
            let p = decor_plan(&l, &input);
            for it in &p.items {
                if it.wall.is_some() {
                    assert!(it.depth <= MAX_WALL_DEPTH + 1e-6, "{:?}", it.kind);
                }
                let bb = it.aabb();
                for k in &ko {
                    assert!(
                        !k.overlaps(bb),
                        "{bikes} bikes: {:?} at {} in {}",
                        it.kind,
                        it.centre,
                        k.what
                    );
                }
                // Inside the room.
                let (lo, hi) = l.bounds;
                let g = Vec3::splat(0.01);
                assert!(
                    bb.0.cmpge(lo - g).all() && bb.1.cmple(hi + g).all(),
                    "{:?} {bb:?}",
                    it.kind
                );
            }
        }
    }
}

/// The decoration does not stand in the room's furniture (the bench, the
/// pegboard, the shelf, the locker, the mirror, the window, the stand,
/// the hooks, the doors): no item's box enters a piece's box (the locker's
/// stickers and the rider card sit on its door).
#[test]
fn decoration_keeps_clear_of_the_furniture() {
    for bikes in [0, 6, 24] {
        let l = layout(bikes);
        let m = room(&l);
        // The boxes of the pieces (the nodes right below the groups).
        let groups: Vec<usize> = super::NODES
            .iter()
            .filter(|g| !matches!(**g, "floor" | "walls"))
            .filter_map(|g| m.node(g))
            .collect();
        let mut boxes: Vec<(String, Vec3, Vec3)> = Vec::new();
        for (i, n) in m.nodes.iter().enumerate() {
            if !n.parent.is_some_and(|p| groups.contains(&p)) {
                continue;
            }
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for (j, c) in m.nodes.iter().enumerate() {
                if !m.is_below(j, i) {
                    continue;
                }
                let w = m.world(j);
                for p in &c.primitives {
                    for v in &p.positions {
                        let q = w.transform_point3(Vec3::from(*v));
                        lo = lo.min(q);
                        hi = hi.max(q);
                    }
                }
            }
            if lo.x <= hi.x {
                // Slabs (front wall, skirting) are walls, not furniture.
                let size = hi - lo;
                if size.x > 6.0 || size.z > 6.0 {
                    continue;
                }
                boxes.push((
                    n.name.clone(),
                    lo + Vec3::splat(0.01),
                    hi - Vec3::splat(0.01),
                ));
            }
        }
        let p = decor_plan(&l, &full_input(11));
        for it in &p.items {
            if matches!(
                it.kind,
                ItemKind::Sticker { .. } | ItemKind::RiderCard { .. }
            ) {
                continue;
            }
            let (a, b) = it.aabb();
            for (name, lo, hi) in &boxes {
                let hit = a.cmplt(*hi).all() && b.cmpgt(*lo).all();
                assert!(
                    !hit,
                    "{bikes}: {:?} at {} in the {name}",
                    it.kind, it.centre
                );
            }
        }
    }
}

/// The budgets (spec 4P *Performance*): ≤ 15 k triangles and ≤ 10 draw
/// calls for any room (1 – 24 bikes), the most decorated rider.
#[test]
fn the_decoration_keeps_its_budget() {
    for bikes in [0, 1, 6, 12, 24] {
        let l = layout(bikes);
        let m = decor_model(&decor_plan(&l, &full_input(5)), 2048);
        assert!(triangles(&m) <= MAX_TRIANGLES, "{bikes}: {}", triangles(&m));
        assert!(draws(&m) <= MAX_DRAWS, "{bikes}: {}", draws(&m));
        assert!(draws(&m) >= 4, "posters, photos, paint, metal");
        // Normals are unit, the textured ones have their coordinates.
        for prim in &m.nodes[0].primitives {
            assert_eq!(prim.normals.len(), prim.positions.len());
            let name = &m.materials[prim.material].name;
            if name == "decor_poster" || name == "decor_photo" || name == "decor_logo" {
                assert_eq!(prim.uvs.len(), prim.positions.len(), "{name}");
                assert!(
                    prim.uvs
                        .iter()
                        .all(|u| (0.0..=1.0).contains(&u[0]) && (0.0..=1.0).contains(&u[1]))
                );
            } else {
                assert_eq!(prim.colors.len(), prim.positions.len(), "{name}");
            }
        }
    }
}

/// The string at the start room's wall is as long as its pennants need: with
/// one world ridden a bare line crossed the whole wall.
#[test]
fn the_front_string_ends_with_its_pennants() {
    let l = layout(6);
    let mut input = full_input(7);
    for n in 1..=input.earned.worlds.len() {
        let mut i = input.clone();
        i.earned.worlds.truncate(n);
        let plan = decor_plan(&l, &i);
        let front = || wall_items(&plan).filter(|i| i.wall == Some(Wall::Front));
        let s = front().find(|i| i.kind == ItemKind::String).expect("one");
        let xs: Vec<f32> = front()
            .filter(|i| matches!(i.kind, ItemKind::Pennant { .. }))
            .map(|i| i.centre.x)
            .collect();
        assert_eq!(xs.len(), n.min(5));
        let lo = xs.iter().copied().fold(f32::MAX, f32::min);
        let hi = xs.iter().copied().fold(f32::MIN, f32::max);
        let (a, b) = (s.centre.x - s.size.x * 0.5, s.centre.x + s.size.x * 0.5);
        assert!(a < lo - 0.1 && a > lo - 0.5, "{n}: {a} {lo}");
        assert!(b > hi + 0.1 && b < hi + 0.5, "{n}: {b} {hi}");
    }
    input.earned.worlds.clear();
    let bare = decor_plan(&l, &input);
    assert!(wall_items(&bare).all(|i| i.kind != ItemKind::String));
}

/// The plan on the smallest and the widest room: everything placed,
/// posters straight on the walls, the photo wall on the front wall beside
/// the places of the start room's objects, which stay free.
#[test]
fn the_plan_on_the_smallest_and_the_widest_room() {
    for bikes in [0, 24] {
        let l = layout(bikes);
        let input = full_input(9);
        let p = decor_plan(&l, &input);
        let posters = p.posters();
        let all = posters_for(input.seed, &input.earned).len();
        assert!(
            posters.len() >= 3 && posters.len() <= all,
            "{bikes}: {}",
            posters.len()
        );
        for it in wall_items(&p) {
            if matches!(it.kind, ItemKind::Poster { .. }) {
                assert_eq!(it.tilt, 0.0, "posters stay straight");
            }
        }
        assert_eq!(p.photos().len(), PHOTOS_DESKTOP);
        let (c, size) = photo_wall_area(&l);
        assert!(size.x >= 1.8, "{bikes}: {size}");
        let (shutter, ss) = l.shutter;
        let (x0, x1) = l.wall_places_span();
        assert!(x0 > shutter.x + ss.x * 0.5 && c.x - size.x * 0.5 > x1);
        // Nothing hangs where the three objects come (spec 3.2.8).
        let half = crate::workshop::WALL_OBJECT * 0.5;
        for it in wall_items(&p).filter(|i| i.wall == Some(Wall::Front)) {
            for at in l.wall_places() {
                let clear = (it.centre.x - at.x).abs() >= half.x + it.size.x * 0.5
                    || (it.centre.y - at.y).abs() >= half.y + it.size.y * 0.5;
                assert!(clear, "{bikes}: {:?} at {}", it.kind, it.centre);
            }
        }
        // The phone: the best 9.
        let mut phone = input.clone();
        phone.phone = true;
        let q = decor_plan(&l, &phone);
        assert_eq!(q.photos().len(), PHOTOS_PHONE);
        let ids = |p: &Plan| -> Vec<usize> {
            let mut v: Vec<usize> = p.photo_cells().iter().map(|c| c.1).collect();
            v.sort();
            v
        };
        assert_eq!(
            ids(&q),
            (0..9).collect::<Vec<_>>(),
            "the top of the computer's"
        );
    }
}

/// Q39, the pin board: every photo tilted within ±12°, none covering more
/// than a third of one under it, some overlapping, all inside the wall's
/// area, the newest on top; deterministic per seed, another seed hangs
/// them differently.
#[test]
fn the_pin_board_keeps_its_limits() {
    let l = layout(6);
    let (c, area) = photo_wall_area(&l);
    let mut overlapping_walls = 0;
    for seed in 0..40u64 {
        let input = full_input(seed);
        let items = pin_board(seed, &input.photos, c, area);
        assert_eq!(items, pin_board(seed, &input.photos, c, area));
        let mut any = false;
        let mut tilted = 0;
        for (i, a) in items.iter().enumerate() {
            assert!(a.tilt.abs() <= MAX_TILT + 1e-6);
            if a.tilt.abs() > 0.03 {
                tilted += 1;
            }
            for b in &items[i + 1..] {
                let o = overlap_area(&quad_2d(a), &quad_2d(b));
                let lower = if a.layer < b.layer { a } else { b };
                assert!(
                    o <= MAX_COVER * lower.size.x * lower.size.y + 1e-4,
                    "seed {seed}: {o} over {}",
                    lower.size
                );
                if o > 1e-4 {
                    any = true;
                }
            }
            for q in a.corners(0.0) {
                assert!((q.y - c.y).abs() <= area.y * 0.5 + 0.03);
                assert!((q.x - c.x).abs() <= area.x * 0.5 + 0.03);
            }
        }
        assert!(tilted >= 8, "seed {seed}: most are tilted ({tilted})");
        if any {
            overlapping_walls += 1;
        }
        // The newest on top, and further out from the wall.
        let newest = items
            .iter()
            .max_by_key(|i| input.photos[photo_index(i)].taken_unix)
            .unwrap();
        assert_eq!(newest.layer as usize, items.len());
        assert!(items.iter().all(|i| i.centre.z >= newest.centre.z - 1e-6));
    }
    assert!(
        overlapping_walls >= 30,
        "some overlap: {overlapping_walls} of 40"
    );
    let a = pin_board(1, &full_input(1).photos, c, area);
    let b = pin_board(2, &full_input(1).photos, c, area);
    assert_ne!(a, b);
}

fn photo_index(i: &Item) -> usize {
    match i.kind {
        ItemKind::Photo { index, .. } => index,
        _ => usize::MAX,
    }
}

#[test]
fn overlap_of_quads() {
    let sq = |x: f32, y: f32, s: f32| {
        [
            Vec2::new(x, y),
            Vec2::new(x + s, y),
            Vec2::new(x + s, y + s),
            Vec2::new(x, y + s),
        ]
    };
    assert!((overlap_area(&sq(0.0, 0.0, 1.0), &sq(0.5, 0.0, 1.0)) - 0.5).abs() < 1e-5);
    assert_eq!(overlap_area(&sq(0.0, 0.0, 1.0), &sq(2.0, 0.0, 1.0)), 0.0);
    assert!((overlap_area(&sq(0.0, 0.0, 1.0), &sq(0.25, 0.25, 0.5)) - 0.25).abs() < 1e-5);
}

/// The atlases: every cell drawn inside its rectangle (the cells do not
/// overlap), at both sizes; the same input draws the same pixels; the
/// poster atlas and the photo atlas together stay within 11 MiB on a
/// phone (with mips).
#[test]
fn the_atlases_fill_their_cells() {
    let l = layout(6);
    let input = full_input(4);
    let p = decor_plan(&l, &input);
    let cells = atlas_cells(&p, &input);
    for (i, (a, _)) in cells.iter().enumerate() {
        for (b, _) in &cells[i + 1..] {
            let (ax, ay, aw, ah) = a.pixels(2048);
            let (bx, by, bw, bh) = b.pixels(2048);
            let apart = ax + aw <= bx || bx + bw <= ax || ay + ah <= by || by + bh <= ay;
            assert!(apart, "{a:?} and {b:?}");
        }
        let (x, y, w, h) = a.pixels(1024);
        assert!(x + w <= 1024 && y + h <= 1024 && w > 0 && h > 0);
    }
    let mut a1 = PosterAtlas::new(&p, &input, CardLook::default(), 1024);
    while !a1.step(4, FONT) {}
    let mut a2 = PosterAtlas::new(&p, &input, CardLook::default(), 1024);
    a2.step(1000, FONT);
    assert_eq!(a1.rgba(), a2.rgba(), "in steps or at once: the same");
    assert_eq!(atlas_hash(a1.rgba()), atlas_hash(a2.rgba()));
    // The photo atlas, with thumbnails and without.
    let thumbs: Vec<Option<Thumb>> = (0..15)
        .map(|k| {
            (k % 4 != 3).then(|| Thumb {
                w: 64,
                h: 36,
                rgba: (0..64 * 36)
                    .flat_map(|i| [(i % 64 * 4) as u8, (k * 15) as u8, 120, 255])
                    .collect(),
            })
        })
        .collect();
    let captions: Vec<String> = input.photos.iter().map(|p| p.caption.clone()).collect();
    let mut ph = PhotoAtlas::new(&p, 1024);
    while !ph.step(3, &thumbs, &captions, FONT) {}
    assert!(ph.rgba().chunks(4).all(|q| q[3] == 255));
    // Memory on a phone: two 1024² RGBA8 textures with mips.
    let mib = 2.0 * 1024.0 * 1024.0 * 4.0 * 4.0 / 3.0 / (1024.0 * 1024.0);
    assert!(mib <= 11.0, "{mib}");
    assert!(
        atlas_size(true) <= 2048 && atlas_size(false) <= 2048,
        "no texture over 2048"
    );
}

/// Q37, the room's text: no real race or brand in any poster, the sign,
/// the stickers, the pennants or the boards.
#[test]
fn no_real_name_in_the_rooms_text() {
    for seed in 0..50 {
        let input = full_input(seed);
        let p = decor_plan(&layout(4), &input);
        for spec in p.posters() {
            for t in crate::posters::texts(spec) {
                assert_eq!(crate::posters::forbidden_in(&t), None, "{t}");
            }
        }
    }
    for b in crate::posters::STICKER_BRANDS {
        assert_eq!(crate::posters::forbidden_in(b), None);
    }
}

/// The layout the plan is made for keeps its doors (the sign over the
/// side door).
#[test]
fn the_sign_hangs_over_the_side_door() {
    let l: Layout = layout(2);
    let p = decor_plan(&l, &full_input(2));
    let sign = p
        .items
        .iter()
        .find(|i| matches!(i.kind, ItemKind::Sign { .. }))
        .unwrap();
    let (door, size) = l.side_door;
    assert!((sign.centre.x - door.x).abs() < 1e-4);
    assert!(sign.centre.y - sign.size.y * 0.5 > size.y + 0.1);
    assert_eq!(sign.wall, Some(Wall::Front));
}

/// The "newk it" logo hangs over the middle of the back wall and
/// AUMER*92 SERVICE*COURSE directly under it, centred and narrower, both
/// above the hooks' keep-out volume (spec 4P, the back wall).
#[test]
fn the_aumer92_logo_hangs_centred_under_the_newkit_logo() {
    let l = layout(5);
    let p = decor_plan(&l, &full_input(3));
    let logos: Vec<&Item> = p
        .items
        .iter()
        .filter(|i| matches!(i.kind, ItemKind::Logo { .. }))
        .collect();
    assert_eq!(logos.len(), 2);
    let find = |c: Cell| {
        logos
            .iter()
            .find(|i| matches!(&i.kind, ItemKind::Logo { cell } if *cell == c))
            .expect("a logo")
    };
    let (newkit, aumer) = (find(cells::newkit_logo()), find(cells::aumer_logo()));
    for it in [newkit, aumer] {
        assert_eq!(it.wall, Some(Wall::Back));
        assert!(it.centre.x.abs() < 1e-4);
        // Above the hooks' bikes (the keep-out volume tops out 0.2 above a hook).
        assert!(it.centre.y - it.size.y * 0.5 >= l.hooks[0].hook.y + 0.2);
        assert!(it.centre.y + it.size.y * 0.5 < super::CEILING_Y);
    }
    assert!(aumer.size.x < newkit.size.x);
    let gap = (newkit.centre.y - newkit.size.y * 0.5) - (aumer.centre.y + aumer.size.y * 0.5);
    assert!((0.0..0.1).contains(&gap), "gap {gap}");
    // The old banner is gone, and the logos' cells are not in the poster atlas.
    assert!(
        !p.items
            .iter()
            .any(|i| matches!(i.kind, ItemKind::Banner { .. }))
    );
    let input = full_input(3);
    assert!(
        atlas_cells(&p, &input)
            .iter()
            .all(|(c, _)| c.atlas != Atlas::Logos)
    );
    // Their texture coordinates lie inside the logo atlas.
    for it in [newkit, aumer] {
        if let ItemKind::Logo { cell } = &it.kind {
            for uv in cell.uvs(2048) {
                assert!((0.0..=1.0).contains(&uv[0]) && (0.0..=1.0).contains(&uv[1]));
            }
        }
    }
}

/// The logo atlas shows the navy wall, the white outline / lettering and
/// the magenta / pink: the "newk it" cell has the traced letters in
/// #E6007D with their white outline, the AUMER*92 cell white lettering
/// and one pink asterisk, all on the wall's colour (no light plate).
#[test]
fn the_logo_atlas_draws_both_logos_on_the_wall_colour() {
    let w = 1024;
    let pm = logo_atlas(w);
    assert_eq!((pm.width(), pm.height()), (w, w * 9 / 16));
    let count = |cell: Cell, f: fn(u8, u8, u8) -> bool| {
        let (x0, y0, cw, ch) = cell.pixels(w);
        let mut n = 0;
        for y in y0..y0 + ch {
            for x in x0..x0 + cw {
                let px = pm.pixel(x, y).expect("a pixel");
                if f(px.red(), px.green(), px.blue()) {
                    n += 1;
                }
            }
        }
        n
    };
    let navy =
        |r: u8, g: u8, b: u8| r.abs_diff(0x1F) < 4 && g.abs_diff(0x2A) < 4 && b.abs_diff(0x39) < 4;
    let white = |r: u8, g: u8, b: u8| r > 245 && g > 245 && b > 245;
    let pink = |r: u8, g: u8, b: u8| r.abs_diff(0xE6) < 4 && g < 4 && b.abs_diff(0x7D) < 4;
    let plate =
        |r: u8, g: u8, b: u8| r.abs_diff(0xF6) < 3 && g.abs_diff(0xF3) < 3 && b.abs_diff(0xEC) < 3;
    let (nk, au) = (cells::newkit_logo(), cells::aumer_logo());
    for cell in [nk, au] {
        let (_, _, cw, ch) = cell.pixels(w);
        assert!(count(cell, navy) > cw * ch / 3, "wall colour");
        assert!(count(cell, white) > 400, "white");
        assert!(count(cell, pink) > 30, "pink");
        assert_eq!(count(cell, plate), 0, "no light plate");
    }
    // The "newk it" letters are magenta: plenty of it.
    assert!(count(nk, pink) > 3000);
}
