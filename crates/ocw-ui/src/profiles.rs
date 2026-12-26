//! The rider profiles and the rider of the running ride, shared by both
//! apps since the workshop is (spec 14 Phase 4, 4O part 3): the desktop
//! keeps them in `ocw.toml [riders]`, the browser only the riding rider
//! (the anonymous default, or the signed-in rider; W5b brings the
//! account's).

use std::sync::Arc;

use bevy::prelude::*;
use ocw_client::riders::{Rider, Riders};

/// Where the profiles are kept (the desktop: a section of `ocw.toml`).
pub trait ProfilesStore: Send + Sync {
    /// Writes the profiles' TOML.
    fn write(&self, text: &str) -> Result<(), String>;
    /// Where, for the rider ("~/.config/ocw/ocw.toml [riders]").
    fn describe(&self) -> String;
}

/// The rider profiles, and the rider of the running ride.
#[derive(Resource, Default)]
pub struct RiderProfiles {
    pub riders: Riders,
    /// Where they are kept (`ocw.toml [riders]`); `None`: not kept.
    pub path: Option<Arc<dyn ProfilesStore>>,
    /// Who rides now: the active profile at the start, or `--rider`.
    /// Changes to the profiles apply from the next start.
    pub riding: Rider,
}

impl RiderProfiles {
    /// Writes the profiles where they are kept.
    pub fn save(&self) -> Result<(), String> {
        match &self.path {
            Some(p) => p.write(&self.riders.to_toml()),
            None => Err("no configuration directory".into()),
        }
    }

    /// Without a ride, after the profiles changed: a riding rider who has
    /// no profile (the default one, or a deleted one) makes place for the
    /// chosen one. `--rider`'s stays: they have one.
    pub(crate) fn ride_a_profile(&mut self) {
        if !self.riders.riders.is_empty() && self.riders.find(&self.riding.name).is_none() {
            self.riding = self.riders.active();
        }
    }
}

/// The physics profile and display name of the local rider: from
/// [`RiderProfiles::riding`], or the default rider.
pub fn local_rider(world: &World) -> Rider {
    world
        .get_resource::<RiderProfiles>()
        .map(|r| r.riding.clone())
        .unwrap_or_default()
}

/// The account's rider (spec 14 Phase 4, 4O W5b): how the app reads and
/// writes it – the desktop's account thread, the browser's `fetch()`.
/// Signed in, the account's rider is the riding rider (name, weight,
/// height, FTP, bike profile, character and kit look); every change of it
/// goes back to the account; signed out, the local rider again.
#[derive(Resource, Clone, Copy)]
pub struct RiderAccount {
    /// The account's rider as last fetched, with a generation that changes
    /// with every answer; `None`: signed out (or not fetched yet), `Some((g,
    /// None))`: the account has no rider yet.
    pub fetched: fn(&World) -> FetchedRider,
    /// Sends the rider to the account (answered by a new generation).
    pub put: fn(&World, RiderDoc),
    /// The account's name as signed in (`None`: not known). An account
    /// without a rider whose riding rider has no valid name yet – the
    /// browser's anonymous "Rider", opened from the account page (spec
    /// 9.2.1 P6) – gets the riding rider under this name, so the
    /// workshop's changes can be saved.
    pub account_name: fn(&World) -> Option<String>,
}

use ocw_account_api::rider::RiderDoc;

/// How the account's rider arrived (spec 9.2.1 P3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrival {
    /// Read (`GET /account/rider`; also after a refused `PUT`).
    Read,
    /// This device's `PUT` was kept: the account's rider with its new
    /// revision.
    Saved,
    /// This device's `PUT` was stale (412): another device saved in
    /// between; the account's rider now, to merge with.
    Stale,
}

/// The account's rider as fetched, with its generation and how it came
/// ([`RiderAccount`]).
pub type FetchedRider = Option<(u64, Option<RiderDoc>, Arrival)>;

/// What [`follow_rider`] remembers.
#[derive(Resource, Default)]
pub struct RiderSync {
    seen: u64,
    /// The local riding rider, set aside while the account's rides.
    local: Option<Rider>,
    /// The account's rider as this device last read it (JSON as this app
    /// writes it): the base copy a merge compares both sides with (spec
    /// 9.2.1 P3).
    base: Option<serde_json::Value>,
    /// Its revision (the `If-Match` of the next `PUT`; 0: none yet).
    base_rev: u64,
    /// A `PUT` on its way: what was sent.
    sent: Option<serde_json::Value>,
    /// A change waits this long (s) before it is sent (typing a name, a
    /// slider).
    due_in: Option<f64>,
    /// The last merge's note (a part of this device dropped), shown once.
    pub note: Option<String>,
}

/// How long a change of the rider waits before it goes to the account.
pub const RIDER_PUT_DELAY_S: f64 = 2.0;

/// The rider document of `r` based on `revision` (sent as `If-Match`).
fn doc_of(r: &Rider, revision: u64) -> Option<RiderDoc> {
    Some(RiderDoc {
        name: r.name.clone(),
        rider: serde_json::to_value(r).ok()?,
        updated_at: 0,
        revision,
    })
}

/// Follows the account's rider (spec 14 Phase 4, 4O W5b; 9.2.1 P3): takes
/// it as the riding rider when it arrives – merged field by field with
/// this device's changes that the account has not seen (another device
/// saved in between: `412`, or changes made offline) –, sends the riding
/// rider when the account has none yet or when it changed (with the
/// revision it is based on), and brings the local rider back when signed
/// out.
pub fn follow_rider(world: &mut World) {
    let Some(acc) = world.get_resource::<RiderAccount>().copied() else {
        return;
    };
    let dt = world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.delta_secs_f64());
    let fetched = (acc.fetched)(world);
    let account_name = (acc.account_name)(world).filter(|n| ocw_core::name::check(n).is_ok());
    let riding = local_rider(world);
    let mut put = None;
    let mut take = None;
    let mut note = None;
    {
        let mut sync = world.get_resource_or_insert_with(RiderSync::default);
        match fetched {
            None => {
                // Signed out: the local rider again.
                if let Some(local) = sync.local.take() {
                    take = Some(local);
                }
                sync.seen = 0;
                sync.base = None;
                sync.base_rev = 0;
                sync.sent = None;
                sync.due_in = None;
            }
            Some((g, doc, how)) if g != sync.seen => {
                sync.seen = g;
                let parsed = doc.as_ref().and_then(|d| {
                    serde_json::from_value::<Rider>(d.rider.clone())
                        .ok()
                        .map(|r| (r, d.revision))
                });
                match parsed {
                    Some((theirs, rev)) => {
                        if sync.local.is_none() {
                            sync.local = Some(riding.clone());
                        }
                        // As this app writes it (keys of a newer app are
                        // not ours to compare).
                        let theirs_v = serde_json::to_value(&theirs).unwrap_or_default();
                        let mine_v = serde_json::to_value(&riding).unwrap_or_default();
                        let sent = sync.sent.take();
                        // What the account had when this device's changes
                        // were made: for an answer to our `PUT`, what we
                        // sent; else the base copy.
                        let base = match how {
                            Arrival::Saved => sent.clone().or_else(|| sync.base.clone()),
                            _ => sync.base.clone(),
                        };
                        let refused = how == Arrival::Read && sent.is_some();
                        let merged = match base {
                            // A refused `PUT` (a name taken): the
                            // account's rider again, as before.
                            _ if refused => None,
                            Some(b) if b != mine_v => {
                                Some(ocw_account_api::rider::merge(&b, &mine_v, &theirs_v))
                            }
                            _ => None,
                        };
                        let result = match &merged {
                            Some(m) => {
                                note = m.note();
                                serde_json::from_value::<Rider>(m.rider.clone())
                                    .unwrap_or_else(|_| theirs.clone())
                            }
                            None => theirs.clone(),
                        };
                        sync.base = Some(theirs_v.clone());
                        sync.base_rev = rev;
                        sync.due_in = None;
                        if result != riding {
                            take = Some(result.clone());
                        }
                        // After a conflict the merge goes up at once
                        // (other merges wait for the usual moment).
                        let result_v = serde_json::to_value(&result).unwrap_or_default();
                        if how == Arrival::Stale
                            && result_v != theirs_v
                            && ocw_core::name::check(&result.name).is_ok()
                        {
                            sync.sent = Some(result_v);
                            put = doc_of(&result, rev);
                        }
                    }
                    // None yet: the rider ridden now becomes the account's
                    // – once (a refused one is not offered again until it
                    // changes), and not the default "Rider" (a reserved
                    // name: the rider names themself first, 4N).
                    None => {
                        if sync.local.is_none() {
                            sync.local = Some(riding.clone());
                        }
                        // No valid name yet: the account's (9.2.1 P6).
                        let mut offer = riding.clone();
                        if ocw_core::name::check(&offer.name).is_err()
                            && let Some(n) = account_name
                        {
                            offer.name = n;
                            take = Some(offer.clone());
                        }
                        let now = serde_json::to_value(&offer).ok();
                        sync.sent = None;
                        sync.base_rev = 0;
                        if sync.base != now {
                            sync.base = now.clone();
                            if ocw_core::name::check(&offer.name).is_ok() {
                                sync.sent = now;
                                put = doc_of(&offer, 0);
                            }
                        }
                    }
                }
            }
            Some(_) => {
                // Signed in: a change of the riding rider goes up after a
                // moment (a valid name only; one `PUT` at a time).
                let now = serde_json::to_value(&riding).ok();
                if sync.base.is_some()
                    && sync.sent.is_none()
                    && now != sync.base
                    && ocw_core::name::check(&riding.name).is_ok()
                {
                    let left = sync.due_in.get_or_insert(RIDER_PUT_DELAY_S);
                    *left -= dt;
                    if *left <= 0.0 {
                        sync.due_in = None;
                        sync.sent = now;
                        put = doc_of(&riding, sync.base_rev);
                    }
                }
            }
        }
        if note.is_some() {
            sync.note.clone_from(&note);
        }
    }
    if let Some(r) = take
        && let Some(mut p) = world.get_resource_mut::<RiderProfiles>()
    {
        info!(rider = %r.name, "the riding rider: the account's");
        p.riding = r;
        // The ride shows the look (and the bike) at once.
        if let Some(mut c) = world.get_resource_mut::<ocw_render::console::ConsoleState>() {
            c.queue("workshop.apply");
        }
    }
    if let Some(n) = note {
        // One line where the rider looks: the console and, in the
        // workshop or the changing corner, its caption (spec 9.2.1 P3).
        info!("{n}");
        if let Some(mut c) = world.get_resource_mut::<ocw_render::console::ConsoleState>() {
            c.print(format!("account: {n}"));
        }
        if let Some(mut w) = world.get_resource_mut::<crate::workshop::WorkshopState>()
            && let Some(scene) = w.scene.as_mut()
        {
            scene.caption = Some(n);
        }
    }
    if let Some(d) = put {
        (acc.put)(world, d);
    }
}

/// Signed in, a change of the riding rider that has not reached the
/// account yet (waiting its [`RIDER_PUT_DELAY_S`], or on its way): a page
/// leaving for the account page waits for it (spec 9.2.1 P6).
pub fn rider_unsent(world: &World) -> bool {
    let Some(sync) = world.get_resource::<RiderSync>() else {
        return false;
    };
    if sync.due_in.is_some() || sync.sent.is_some() {
        return true;
    }
    let Some(base) = &sync.base else {
        return false;
    };
    let riding = local_rider(world);
    serde_json::to_value(&riding).ok().as_ref() != Some(base)
        && ocw_core::name::check(&riding.name).is_ok()
}

/// The account's rider rides now (signed in, W5b): the local riding rider
/// is set aside until signed out.
pub fn account_rider(world: &World) -> bool {
    world
        .get_resource::<RiderSync>()
        .is_some_and(|s| s.local.is_some())
}

/// Adds [`follow_rider`] (an app with a [`RiderAccount`]).
pub struct RiderAccountPlugin;

impl Plugin for RiderAccountPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RiderSync>()
            .add_systems(PreUpdate, follow_rider);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use bevy::time::TimeUpdateStrategy;

    use super::*;

    static FETCHED: Mutex<FetchedRider> = Mutex::new(None);
    static PUT: Mutex<Vec<RiderDoc>> = Mutex::new(Vec::new());

    fn rider(name: &str, kg: f64) -> Rider {
        Rider {
            name: name.into(),
            weight_kg: kg,
            ..Rider::default()
        }
    }

    /// The account's rider (spec 14 Phase 4, 4O W5b): an account without
    /// one gets the local rider; the account's arrives as the riding
    /// rider; a change goes back after a moment; signed out, the local
    /// rider again.
    #[test]
    fn the_account_rider_rides_when_signed_in() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                500,
            )))
            .insert_resource(RiderProfiles {
                riding: rider("Kai Local", 80.0),
                ..RiderProfiles::default()
            })
            .insert_resource(RiderAccount {
                fetched: |_| FETCHED.lock().unwrap().clone(),
                put: |_, d| PUT.lock().unwrap().push(d),
                account_name: |_| None,
            })
            .add_plugins(RiderAccountPlugin);
        let riding = |app: &App| app.world().resource::<RiderProfiles>().riding.clone();
        app.update();
        // The reserved default name is never offered.
        app.world_mut().resource_mut::<RiderProfiles>().riding = rider("Rider", 80.0);
        *FETCHED.lock().unwrap() = Some((1, None, Arrival::Read));
        app.update();
        assert!(PUT.lock().unwrap().is_empty(), "\"Rider\" is not offered");
        *FETCHED.lock().unwrap() = None;
        app.update();
        app.world_mut().resource_mut::<RiderProfiles>().riding = rider("Kai Local", 80.0);
        app.update();
        assert!(PUT.lock().unwrap().is_empty(), "signed out: nothing sent");
        // Signed in, the account has no rider yet: the local one goes up.
        *FETCHED.lock().unwrap() = Some((1, None, Arrival::Read));
        app.update();
        let sent = PUT.lock().unwrap().pop().expect("the local rider sent");
        assert_eq!(sent.name, "Kai Local");
        assert_eq!(sent.rider["weight_kg"], 80.0);
        // The account's rider arrives (another computer saved it).
        let lea = rider("Lea Account", 58.0);
        *FETCHED.lock().unwrap() = Some((
            2,
            Some(RiderDoc {
                name: lea.name.clone(),
                rider: serde_json::to_value(&lea).unwrap(),
                updated_at: 1,
                revision: 4,
            }),
            Arrival::Read,
        ));
        app.update();
        assert_eq!(riding(&app), lea);
        // A change goes back after a moment, once.
        app.world_mut()
            .resource_mut::<RiderProfiles>()
            .riding
            .weight_kg = 59.0;
        app.update();
        assert!(PUT.lock().unwrap().is_empty(), "not at once");
        for _ in 0..8 {
            app.update();
        }
        let sent = PUT.lock().unwrap().clone();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].rider["weight_kg"], 59.0);
        // Based on the revision read (sent as If-Match, spec 9.2.1 P3).
        assert_eq!(sent[0].revision, 4);
        // Signed out: the local rider again.
        *FETCHED.lock().unwrap() = None;
        app.update();
        assert_eq!(riding(&app).name, "Kai Local");
    }

    // ---- two devices editing at once (spec 9.2.1 P3) -------------------

    /// The account's rider with its revision, as the backend keeps it:
    /// `If-Match` of an older revision is refused with the current one.
    static BACKEND: Mutex<Option<RiderDoc>> = Mutex::new(None);
    static FETCHED_A: Mutex<FetchedRider> = Mutex::new(None);
    static FETCHED_B: Mutex<FetchedRider> = Mutex::new(None);
    static PUT_A: Mutex<Vec<RiderDoc>> = Mutex::new(Vec::new());
    static PUT_B: Mutex<Vec<RiderDoc>> = Mutex::new(Vec::new());

    fn backend_put(d: RiderDoc) -> (Option<RiderDoc>, Arrival) {
        let mut b = BACKEND.lock().unwrap();
        let cur = b.clone().expect("a rider");
        if d.revision > 0 && d.revision != cur.revision {
            return (Some(cur), Arrival::Stale);
        }
        let kept = RiderDoc {
            revision: cur.revision + 1,
            ..d
        };
        *b = Some(kept.clone());
        (Some(kept), Arrival::Saved)
    }

    fn device(
        fetched: fn(&World) -> FetchedRider,
        put: fn(&World, RiderDoc),
        riding: Rider,
    ) -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                500,
            )))
            .insert_resource(RiderProfiles {
                riding,
                ..RiderProfiles::default()
            })
            .insert_resource(RiderAccount {
                fetched,
                put,
                account_name: |_| None,
            })
            .add_plugins(RiderAccountPlugin);
        app
    }

    /// Answers a device's waiting `PUT`s from the backend (`deliver`:
    /// false keeps them queued – the device offline).
    fn answer(app: &mut App, puts: &Mutex<Vec<RiderDoc>>, fetched: &Mutex<FetchedRider>) -> usize {
        let docs: Vec<RiderDoc> = std::mem::take(&mut *puts.lock().unwrap());
        let n = docs.len();
        for d in docs {
            let (doc, how) = backend_put(d);
            let g = fetched.lock().unwrap().as_ref().map_or(0, |f| f.0) + 1;
            *fetched.lock().unwrap() = Some((g, doc, how));
            app.update();
        }
        n
    }

    fn settle(app: &mut App) {
        for _ in 0..8 {
            app.update();
        }
    }

    fn hair(app: &App) -> Option<String> {
        app.world()
            .resource::<RiderProfiles>()
            .riding
            .hair_style
            .clone()
    }

    fn jersey(app: &App) -> Option<String> {
        app.world()
            .resource::<RiderProfiles>()
            .riding
            .jersey_color
            .clone()
    }

    fn set(app: &mut App, f: impl FnOnce(&mut Rider)) {
        f(&mut app.world_mut().resource_mut::<RiderProfiles>().riding);
    }

    /// Two devices change the same rider at once (spec 9.2.1 P3): the
    /// second `PUT` is stale; the app merges field by field – what only
    /// it changed is kept, what only the other changed is taken, the same
    /// part changed on both keeps the account's and says so in one line –
    /// and sends the merge again; nothing is lost silently, both devices
    /// end on the account's rider.
    #[test]
    fn two_devices_editing_at_once_are_merged() {
        let ada = Rider {
            name: "Ada Rider".into(),
            hair_style: Some("bob".into()),
            jersey_color: Some("#C62828".into()),
            ..Rider::default()
        };
        let first = RiderDoc {
            name: ada.name.clone(),
            rider: serde_json::to_value(&ada).unwrap(),
            updated_at: 1,
            revision: 1,
        };
        *BACKEND.lock().unwrap() = Some(first.clone());
        let mut a = device(
            |_| FETCHED_A.lock().unwrap().clone(),
            |_, d| PUT_A.lock().unwrap().push(d),
            Rider::default(),
        );
        let mut b = device(
            |_| FETCHED_B.lock().unwrap().clone(),
            |_, d| PUT_B.lock().unwrap().push(d),
            Rider::default(),
        );
        // Both read the account's rider (revision 1).
        *FETCHED_A.lock().unwrap() = Some((1, Some(first.clone()), Arrival::Read));
        *FETCHED_B.lock().unwrap() = Some((1, Some(first), Arrival::Read));
        a.update();
        b.update();
        assert_eq!(hair(&a).as_deref(), Some("bob"));
        assert_eq!(hair(&b).as_deref(), Some("bob"));
        // A changes the hair, B the jersey – at the same time.
        set(&mut a, |r| r.hair_style = Some("bun".into()));
        set(&mut b, |r| r.jersey_color = Some("#1565C0".into()));
        settle(&mut a);
        settle(&mut b);
        assert!(rider_unsent(a.world()) && rider_unsent(b.world()));
        // A's PUT first: kept (revision 2).
        assert_eq!(answer(&mut a, &PUT_A, &FETCHED_A), 1);
        assert_eq!(BACKEND.lock().unwrap().as_ref().unwrap().revision, 2);
        // B's PUT is stale: merged (A's hair taken, B's jersey kept) and
        // sent again at once, based on revision 2.
        assert_eq!(answer(&mut b, &PUT_B, &FETCHED_B), 1);
        assert_eq!(
            hair(&b).as_deref(),
            Some("bun"),
            "the other device's hair taken"
        );
        assert_eq!(
            jersey(&b).as_deref(),
            Some("#1565C0"),
            "this device's jersey kept"
        );
        assert!(
            b.world().resource::<RiderSync>().note.is_none(),
            "no conflict"
        );
        assert_eq!(PUT_B.lock().unwrap().last().unwrap().revision, 2);
        assert_eq!(answer(&mut b, &PUT_B, &FETCHED_B), 1);
        let acc = BACKEND.lock().unwrap().clone().unwrap();
        assert_eq!(acc.revision, 3);
        assert_eq!(acc.rider["hair_style"], "bun");
        assert_eq!(acc.rider["jersey_color"], "#1565C0");
        settle(&mut b);
        assert!(!rider_unsent(b.world()));
        // A sees B's jersey at its next read.
        *FETCHED_A.lock().unwrap() = Some((9, Some(acc.clone()), Arrival::Read));
        a.update();
        assert_eq!(jersey(&a).as_deref(), Some("#1565C0"));
        assert!(!rider_unsent(a.world()));

        // The same part on both: B offline changes the hair, A changes it
        // too and saves first; B's queued change comes back stale – the
        // account's hair wins, B says so once, and nothing goes up again.
        set(&mut b, |r| r.hair_style = Some("pixie".into()));
        settle(&mut b);
        assert_eq!(PUT_B.lock().unwrap().len(), 1, "queued while offline");
        set(&mut a, |r| r.hair_style = Some("afro".into()));
        settle(&mut a);
        answer(&mut a, &PUT_A, &FETCHED_A);
        assert_eq!(answer(&mut b, &PUT_B, &FETCHED_B), 1);
        assert_eq!(hair(&b).as_deref(), Some("afro"), "the account's wins");
        assert_eq!(
            b.world().resource::<RiderSync>().note.as_deref(),
            Some("Your character change from another device kept; this one dropped")
        );
        assert!(PUT_B.lock().unwrap().is_empty(), "nothing left to send");
        settle(&mut b);
        assert!(PUT_B.lock().unwrap().is_empty() && !rider_unsent(b.world()));
        let acc = BACKEND.lock().unwrap().clone().unwrap();
        assert_eq!(acc.rider["hair_style"], "afro");
        assert_eq!(acc.rider["jersey_color"], "#1565C0");
    }
}
