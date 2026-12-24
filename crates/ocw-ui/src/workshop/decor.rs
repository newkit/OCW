//! What the room's decoration is made of, for both apps (spec 14 Phase 4,
//! 4P): the seed, the rider's name, what was earned (derived from the
//! training history and the garage each time the workshop opens – never
//! stored, Q38), the jerseys of the garage, and the wall's photos the app
//! put into [`WallPhotos`] (the desktop's photo index, the browser's
//! IndexedDB thumbnails, the account's wall: W-P4, Q41).

use std::sync::Arc;

use bevy::prelude::*;
use ocw_assets::parts::{Catalogue, Slot};
use ocw_assets::posters::Product;
use ocw_assets::workshop::decor::{
    self, CardLook, DecorInput, Earned, JerseyLook, Place, Thumb, WallPhoto, WorldRidden,
};
use ocw_client::history::{History, RideEntry};
use ocw_render::workshop_decor::{DecorData, DecorView};

use super::wallet::Garage;

/// The room's decoration while the workshop is open.
#[derive(Resource, Default)]
pub struct WorkshopDecor {
    pub view: Option<DecorView>,
}

/// The photos for the wall, best first (the app's; at most 15).
#[derive(Resource, Default, Clone)]
pub struct WallPhotos {
    pub photos: Vec<(WallPhoto, Option<Thumb>)>,
}

/// What syncing the wall with the account does (spec 4P, Q41): the
/// wall of both (the best 15 by score), the local photos to put into the
/// account, the account's photos to fetch.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WallSync {
    pub wall: Vec<ocw_account_api::wall::WallPhotoDoc>,
    pub upload: Vec<String>,
    pub download: Vec<String>,
}

/// Plans a sync of this device's wall with the account's
/// (`ocw_account_api::wall::merge`: both devices end with the same wall).
pub fn plan_wall_sync(
    local: &[ocw_account_api::wall::WallPhotoDoc],
    account: &[ocw_account_api::wall::WallPhotoDoc],
) -> WallSync {
    let wall = ocw_account_api::wall::merge(account, local);
    let has = |v: &[ocw_account_api::wall::WallPhotoDoc], id: &str| v.iter().any(|p| p.id == id);
    WallSync {
        upload: wall
            .iter()
            .filter(|p| has(local, &p.id) && !has(account, &p.id))
            .map(|p| p.id.clone())
            .collect(),
        download: wall
            .iter()
            .filter(|p| !has(local, &p.id))
            .map(|p| p.id.clone())
            .collect(),
        wall,
    }
}

/// A world's place as its souvenir names it.
pub fn place_of(world: &str) -> String {
    let w = world.to_lowercase();
    if w.contains("tenerife") {
        "Tenerife".into()
    } else if ["blackforest", "black-forest", "black forest", "schwarzwald"]
        .iter()
        .any(|k| w.contains(k))
    {
        "Black Forest".into()
    } else if w.contains("liechtenstein") {
        "Liechtenstein".into()
    } else if w.contains("andorra") {
        "Andorra".into()
    } else {
        let mut c = world.chars();
        c.next()
            .map(|f| f.to_uppercase().chain(c).collect())
            .unwrap_or_default()
    }
}

/// The civil date of a Unix time (UTC): (year, month, day).
pub fn ymd(unix: i64) -> (i32, u32, u32) {
    let days = unix.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = (yoe + era * 400 + i64::from(m <= 2)) as i32;
    (y, m, d)
}

fn date(unix: i64) -> String {
    let (y, m, d) = ymd(unix);
    format!("{y:04}-{m:02}-{d:02}")
}

/// What the rider earned by riding (Q38; W-P6): the worlds in the order
/// first ridden, the totals, this week's numbers at `now_unix`, the last
/// ride, the places for the map. Rides without a world (the test routes)
/// count for the totals only.
pub fn earned_from(history: &History, now_unix: i64) -> Earned {
    let mut e = Earned::default();
    let mut rides: Vec<&RideEntry> = history.rides.iter().collect();
    rides.sort_by_key(|r| r.start_unix_s);
    for r in &rides {
        let km = r.distance_m / 1000.0;
        e.total_km += km;
        e.total_climb_m += r.ascent_m;
        if now_unix - r.start_unix_s < 7 * 86_400 && r.start_unix_s <= now_unix {
            e.week_km += km;
            e.week_climb_m += r.ascent_m;
        }
        if r.world.is_empty() {
            continue;
        }
        // One souvenir per place (a world's neighbouring packages, e.g. the
        // Black Forest's north and middle, are one place).
        let place = place_of(&r.world);
        match e.worlds.iter_mut().find(|w| w.place == place) {
            Some(w) => w.km += km,
            None => {
                e.worlds.push(WorldRidden {
                    id: place.to_lowercase().replace(' ', "-"),
                    place: place.clone(),
                    year: ymd(r.start_unix_s).0.clamp(2000, 2100) as u16,
                    km,
                });
                if let Some(p) = r.track.first() {
                    e.places.push(Place {
                        lat: p[0],
                        lon: p[1],
                        label: place,
                    });
                }
            }
        }
    }
    if let Some(r) = rides.last() {
        let label = if r.world.is_empty() {
            r.route.clone()
        } else {
            place_of(&r.world)
        };
        e.last_ride = Some((label, date(r.start_unix_s)));
    }
    e
}

/// The product a catalogue slot stands for (an advert poster, Q38).
pub fn product_of(slot: Slot) -> Option<Product> {
    match slot {
        Slot::Frame => Some(Product::Bike),
        Slot::Tyres => Some(Product::Tyres),
        Slot::Saddle => Some(Product::Saddle),
        Slot::Groupset | Slot::Crankset | Slot::Cassette | Slot::Chain => Some(Product::Drivetrain),
        Slot::Jersey
        | Slot::Shorts
        | Slot::Socks
        | Slot::Shoes
        | Slot::Gloves
        | Slot::Helmet
        | Slot::Cap
        | Slot::Glasses
        | Slot::Lens => Some(Product::Kit),
        _ => None,
    }
}

/// The products the rider bought (items paid for with hearts), in the
/// order bought.
pub fn products_of(g: &Garage, cat: &Catalogue) -> Vec<Product> {
    let mut items: Vec<_> = g.items.iter().filter(|i| i.paid > 0).collect();
    items.sort_by(|a, b| a.bought.cmp(&b.bought).then(a.id.cmp(&b.id)));
    items
        .iter()
        .filter_map(|i| cat.get(&i.part).and_then(|p| product_of(p.slot)))
        .collect()
}

/// A jersey's colours on the rail: the base jersey in the rider's jersey
/// colour, the newk it kit in its own, others from their id.
pub fn jersey_look(part: &str, rider_jersey: u32) -> JerseyLook {
    if part.contains("newkit") || part.contains("newk") {
        return JerseyLook {
            body: 0x101820,
            trim: 0x2D7DD2,
            second: 0x2D7DD2,
        };
    }
    if part.ends_with(".base") || part.is_empty() {
        return JerseyLook {
            body: rider_jersey,
            trim: 0xF4F1EA,
            second: rider_jersey,
        };
    }
    const BODIES: [u32; 6] = [0xC0392B, 0x2E6DB4, 0xE3B11F, 0x3F7D20, 0x6D597A, 0xE76F51];
    let k = decor::seed_of(part);
    let body = BODIES[(k % 6) as usize];
    JerseyLook {
        body,
        trim: BODIES[((k >> 8) % 6) as usize],
        second: if (k >> 16).is_multiple_of(2) {
            body
        } else {
            0x2C2E33
        },
    }
}

/// The jerseys the rider owns: the base one and every bought jersey.
pub fn jerseys_of(g: &Garage, cat: &Catalogue, rider_jersey: u32) -> Vec<JerseyLook> {
    let mut out = vec![jersey_look("", rider_jersey)];
    for i in &g.items {
        if cat.get(&i.part).is_some_and(|p| p.slot == Slot::Jersey) {
            out.push(jersey_look(&i.part, rider_jersey));
        }
    }
    out
}

/// The room's decoration of `rider` (the name: the seed – unique per
/// account and the same on every device – and the door's sign).
#[allow(clippy::too_many_arguments)]
pub fn decor_data(
    rider: &str,
    g: &Garage,
    cat: &Catalogue,
    history: Option<&History>,
    photos: &WallPhotos,
    look: CardLook,
    small: bool,
    now_unix: i64,
    minutes: u32,
) -> DecorData {
    let mut earned = history
        .map(|h| earned_from(h, now_unix))
        .unwrap_or_default();
    earned.products = products_of(g, cat);
    let max = if small {
        decor::PHOTOS_PHONE
    } else {
        decor::PHOTOS_DESKTOP
    };
    let shown: Vec<_> = photos.photos.iter().take(max).collect();
    DecorData {
        input: DecorInput {
            seed: decor::seed_of(rider),
            rider: rider.to_owned(),
            earned,
            photos: shown.iter().map(|(p, _)| p.clone()).collect(),
            jerseys: jerseys_of(g, cat, look.jersey),
            phone: small,
            minutes,
        },
        look,
        thumbs: shown.iter().map(|(_, t)| t.clone()).collect(),
        small,
    }
}

/// [`decor_data`] as the view's.
pub fn decor_view(d: DecorData) -> DecorView {
    DecorView(Arc::new(d))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_client::history::RideEntry;

    fn ride(id: &str, world: &str, start: i64, km: f64, up: f64) -> RideEntry {
        let mut r: RideEntry = serde_json::from_value(serde_json::json!({
            "id": id, "start_unix_s": start, "world": world, "route": "test",
            "distance_m": km * 1000.0, "elapsed_s": 3600.0, "moving_s": 3600.0,
            "ascent_m": up, "work_kj": 500.0,
        }))
        .expect("a ride entry");
        if world == "tenerife" {
            r.track = vec![[28.3, -16.6]];
        }
        r
    }

    /// W-P6 from a fake ride history: the worlds in the order first
    /// ridden (a new world appends), the totals and medals, this week's
    /// numbers, the last ride, the map's pins at the rides' places.
    #[test]
    fn earned_from_a_ride_history() {
        let now = 1_796_000_000;
        let mut h = History::new("Ada Rider");
        h.rides
            .push(ride("a", "tenerife", now - 20 * 86_400, 60.0, 1500.0));
        h.rides.push(ride("b", "", now - 3 * 86_400, 39.9, 200.0));
        let e = earned_from(&h, now);
        assert_eq!(e.worlds.len(), 1);
        assert_eq!(e.worlds[0].place, "Tenerife");
        assert!((e.total_km - 99.9).abs() < 1e-9);
        assert!(e.medals().is_empty(), "99.9 km: no medal");
        assert!((e.week_km - 39.9).abs() < 1e-9);
        assert_eq!(e.places.len(), 1);
        assert_eq!(e.places[0].lat, 28.3);
        h.rides
            .push(ride("c", "blackforest-north", now - 86_400, 0.1, 0.0));
        let e = earned_from(&h, now);
        assert_eq!(
            e.worlds
                .iter()
                .map(|w| w.place.as_str())
                .collect::<Vec<_>>(),
            ["Tenerife", "Black Forest"]
        );
        assert_eq!(e.medals(), vec![decor::Medal::Km(100)], "100 km: a medal");
        assert_eq!(
            e.last_ride,
            Some(("Black Forest".into(), date(now - 86_400)))
        );
        assert_eq!(ymd(0), (1970, 1, 1));
        assert_eq!(ymd(1_764_547_200), (2025, 12, 1));
    }

    /// Q41, two devices: the desktop's wall and the phone's merge through
    /// the account – each uploads what of its own hangs, fetches what of
    /// the other's hangs, and both end with the same wall.
    #[test]
    fn two_devices_end_with_the_same_wall() {
        use ocw_account_api::wall::WallPhotoDoc;
        let p = |id: &str, score: f64| WallPhotoDoc {
            id: id.into(),
            caption: id.into(),
            taken_unix: 0,
            score,
            world: String::new(),
            ride: id.into(),
            bytes: 0,
        };
        let desktop: Vec<_> = (0..10)
            .map(|k| p(&format!("d{k}"), 0.5 + k as f64 * 0.01))
            .collect();
        let phone: Vec<_> = (0..8)
            .map(|k| p(&format!("p{k}"), 0.8 - k as f64 * 0.05))
            .collect();
        // The desktop syncs first (the account is empty).
        let a = plan_wall_sync(&desktop, &[]);
        assert_eq!(a.upload.len(), 10);
        assert!(a.download.is_empty());
        // The phone next: it uploads its best, fetches the desktop's.
        let b = plan_wall_sync(&phone, &a.wall);
        assert_eq!(b.wall.len(), 15);
        assert!(b.upload.iter().all(|id| id.starts_with('p')));
        assert!(b.download.iter().all(|id| id.starts_with('d')));
        // The desktop again: the same wall, it fetches the phone's.
        let c = plan_wall_sync(&desktop, &b.wall);
        assert_eq!(c.wall, b.wall);
        assert!(c.upload.is_empty());
        assert_eq!(c.download, b.upload);
    }

    /// Q38 from a fake purchase: tyres bought with hearts make a Tarmira
    /// advert; the starter garage's free items make none.
    #[test]
    fn a_purchase_earns_its_advert() {
        let cat = super::super::cat();
        let mut g = Garage::starter("Ada Rider", ocw_core::ProfileId::Road);
        assert!(products_of(&g, cat).is_empty(), "the starter garage");
        let tyre = cat
            .parts
            .iter()
            .find(|p| p.slot == Slot::Tyres && !p.is_base())
            .expect("a tyre");
        g.items.push(super::super::wallet::Item {
            id: 900,
            part: tyre.id.clone(),
            paid: 120,
            bought: "2026-12-01".into(),
            ridden_m: 0.0,
            with: None,
        });
        assert_eq!(products_of(&g, cat), vec![Product::Tyres]);
        let d = decor_data(
            "Ada Rider",
            &g,
            cat,
            None,
            &WallPhotos::default(),
            CardLook::default(),
            false,
            0,
            600,
        );
        let posters = decor::posters_for(d.input.seed, &d.input.earned);
        assert_eq!(posters.len(), 4);
        assert_eq!(
            posters[3].template,
            ocw_assets::posters::Template::TarmiraTyre
        );
        assert_eq!(d.input.jerseys.len(), 1, "the base jersey");
    }
}
