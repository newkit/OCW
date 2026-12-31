//! The account's workshop in the browser (spec 14 Phase 4, 4O part 3; B6
//! parity with the desktop): the shared workshop (`crate::workshop`) with
//! the browser's host. Signed in, the garage and the balance are the
//! account's – fetched with `GET /workshop`, kept in `localStorage` for a
//! page opened offline (Q20 (a): read-only then), every purchase, sale and
//! garage change a `fetch()` with an idempotency key whose answer the
//! frame loop applies a frame later, never waiting. Signed out the
//! workshop, the character and the garage are locked (Phase 10 Q5): the
//! browser has no local wallet.
//!
//! The state lives behind a mutex so the `fetch()` futures can answer into
//! it; [`Inner`] is plain Rust and tested natively.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use crate::workshop::{ActAnswer, WorkshopHost, WorkshopUpdate};
use bevy::prelude::*;
use ocw_account_api::offline::{self, OfflineQueue, Synced};
use ocw_account_api::once::{NO_ANSWER, Once, Sent};
use ocw_account_api::rider::RiderDoc;
use ocw_account_api::rides::{RideAnswer, RideSummary};
use ocw_account_api::workshop::{Action, ActionAnswer, WorkshopState};

use super::account::WebAccount;

/// Offline: how often the page tries the backend again (s).
pub const RETRY_S: f64 = 60.0;

/// The `localStorage` key of an account's workshop as last synced.
pub fn cache_key(account: &str) -> String {
    format!("ocw.account.{account}.workshop")
}

/// The `localStorage` key of an account's queued ride summaries (Q20).
pub fn queue_key(account: &str) -> String {
    format!("ocw.account.{account}.rides")
}

/// The account's workshop as the page knows it.
#[derive(Debug, Default)]
pub struct Inner {
    /// Whose (the signed-in account's id).
    pub account: Option<String>,
    pub synced: Option<Synced>,
    /// The backend answered the last call.
    pub online: bool,
    pub answers: Vec<ActAnswer>,
    /// Bumped on every change for the frame loop.
    pub generation: u64,
    /// A `GET /workshop` is on its way.
    pub syncing: bool,
    /// A signed-in session, even after returning to the same account.
    epoch: u64,
    /// When the last sync was tried (page time, s).
    pub last_try_s: f64,
    /// Ride summaries waiting for the backend (kept in `localStorage`).
    pub queue: OfflineQueue,
    /// A ride is being uploaded.
    pub uploading: bool,
    /// Lines for the console.
    pub said: Vec<String>,
    /// The account's rider (W5b) with a generation; `None`: not fetched.
    pub rider: crate::profiles::FetchedRider,
    /// A `GET` / `PUT /account/rider` is on its way.
    pub rider_busy: bool,
    /// A rider not sent yet (offline).
    pub rider_put: Option<RiderDoc>,
    /// The workshop's actions in the order pressed: the first is on its way
    /// or waits to go out again (4T).
    pub acts: VecDeque<Sent>,
    /// The first of them is on its way.
    pub acting: bool,
    /// Its answer got lost: it goes out again in so many seconds, …
    pub act_in: Option<f64>,
    /// … then (the page's clock).
    act_due_s: f64,
    /// The keys of the actions nobody answered.
    once: Once,
    /// An answer may be older than the garage: read it again.
    resync: bool,
    /// Natively (the tests): the actions the page would have sent.
    #[doc(hidden)]
    pub sent: Vec<Action>,
    /// Their keys.
    #[doc(hidden)]
    pub keys: Vec<String>,
}

impl Inner {
    /// Signed in as `account` (its cache, if the page kept one).
    pub fn open(&mut self, account: &str, cached: Option<&str>, queued: Option<&str>) {
        let (queue, warnings) = OfflineQueue::from_jsonl(queued.unwrap_or_default());
        *self = Self {
            account: Some(account.into()),
            synced: cached.and_then(|t| Synced::parse(t, account)),
            queue,
            said: warnings,
            last_try_s: f64::NEG_INFINITY,
            generation: self.generation + 1,
            epoch: self.epoch + 1,
            ..Self::default()
        };
    }

    /// Signed out: nothing kept in memory.
    pub fn close(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            epoch: self.epoch + 1,
            ..Self::default()
        };
    }

    /// `GET /workshop` answered: the cache's new text (to keep).
    pub fn synced_ok(&mut self, state: WorkshopState, now_unix_s: i64) -> Option<String> {
        if self.account.as_deref() != Some(state.account.as_str()) {
            return None;
        }
        let s = Synced {
            state,
            synced_at: now_unix_s,
        };
        let json = s.to_json();
        self.once.synced(&s.state.garage);
        self.synced = Some(s);
        self.online = true;
        self.syncing = false;
        self.resync = false;
        self.generation += 1;
        Some(json)
    }

    /// A call got no answer (`offline`) or was refused.
    pub fn failed(&mut self, offline: bool) {
        self.syncing = false;
        self.resync = false;
        if offline {
            self.online = false;
        }
        self.generation += 1;
    }

    /// An action for the account: behind those before it, with its key.
    pub fn press(&mut self, id: u64, action: Action, fresh_key: String) {
        self.acts.push_back(self.once.send(id, action, fresh_key));
    }

    /// The action to send now, if one is due.
    pub fn next_act(&mut self, now_s: f64) -> Option<Sent> {
        if let Some(wait) = self.act_in.take() {
            self.act_due_s = now_s + wait;
        }
        if self.acting || self.syncing || self.resync || self.uploading || now_s < self.act_due_s {
            return None;
        }
        while let Some(s) = self.acts.front() {
            // (One sent before goes out again whatever a sync said.)
            if let Err(e) = offline::allowed(&s.action, self.online || s.lost > 0) {
                let id = s.id;
                self.acts.pop_front();
                self.answered(id, Err((false, e)), 0);
                continue;
            }
            self.acting = true;
            return self.acts.front().cloned();
        }
        None
    }

    /// What became of the action sent for `account`: answered, refused
    /// (`Err((false, why))`) or lost – then it goes out again with the same
    /// key ([`ocw_account_api::once`]). The cache's new text.
    pub fn acted(
        &mut self,
        account: &str,
        key: &str,
        result: Result<ActionAnswer, (bool, String)>,
        now_unix_s: i64,
    ) -> Option<String> {
        // The rider can sign out and back into the same account while a
        // request is on its way. A late reply cannot settle the next press.
        if self.account.as_deref() != Some(account)
            || !self.acting
            || self.acts.front().is_none_or(|a| a.key != key)
        {
            return None;
        }
        self.acting = false;
        let mut sent = self.acts.pop_front()?;
        let result = match result {
            Err((true, why)) => {
                debug!("a workshop action without an answer: {why}");
                let garage = self.synced.as_ref().map(|s| &s.state.garage);
                if let Some(wait) = self.once.lost(&mut sent, garage) {
                    self.acts.push_front(sent);
                    self.act_in = Some(wait);
                    return None;
                }
                // The garage says it, as soon as it can be read.
                self.last_try_s = f64::NEG_INFINITY;
                Err((true, NO_ANSWER.into()))
            }
            r => {
                self.once.answered(&sent);
                self.resync |= sent.replayed() && r.is_ok();
                r
            }
        };
        self.answered(sent.id, result, now_unix_s)
    }

    /// An action's answer: the garage and balance it left (the cache's
    /// new text when it changed).
    pub fn answered(
        &mut self,
        id: u64,
        result: Result<ActionAnswer, (bool, String)>,
        now_unix_s: i64,
    ) -> Option<String> {
        let mut keep = None;
        let result = match result {
            Ok(a) => {
                self.online = true;
                if let Some(s) = &mut self.synced {
                    s.state.garage = a.garage.clone();
                    s.state.hearts = a.hearts;
                    s.synced_at = now_unix_s;
                    keep = Some(s.to_json());
                }
                Ok(a)
            }
            Err((offline, m)) => {
                if offline {
                    self.online = false;
                }
                Err(m)
            }
        };
        self.answers.push(ActAnswer { id, result });
        self.generation += 1;
        keep
    }

    /// The account's rider arrived (`None`: it has none yet).
    pub fn rider_arrived(&mut self, doc: Option<RiderDoc>) {
        self.rider_came(doc, crate::profiles::Arrival::Read);
    }

    /// The account's rider as a `PUT` left it (`Saved`), or as another
    /// device saved it in between (`Stale`, spec 9.2.1 P3: merged by the
    /// app and sent again).
    pub fn rider_came(&mut self, doc: Option<RiderDoc>, how: crate::profiles::Arrival) {
        self.rider_busy = false;
        self.generation += 1;
        self.rider = Some((self.generation, doc, how));
    }

    /// What to do about the rider now: a `PUT` waiting, or the first
    /// `GET` (online, nothing on its way).
    pub fn rider_due(&mut self) -> Option<Option<RiderDoc>> {
        if self.rider_busy || !self.online || self.account.is_none() {
            return None;
        }
        if let Some(d) = self.rider_put.take() {
            self.rider_busy = true;
            return Some(Some(d));
        }
        if self.rider.is_none() {
            self.rider_busy = true;
            return Some(None);
        }
        None
    }

    /// Queues a ride's summary: the queue's new text (to keep).
    pub fn queue_ride(&mut self, s: RideSummary) -> String {
        self.queue.push(s);
        self.generation += 1;
        self.queue.to_jsonl()
    }

    /// The next ride to upload (online, none on its way).
    pub fn next_ride(&mut self) -> Option<RideSummary> {
        if !self.online || self.uploading || self.syncing || !self.acts.is_empty() {
            return None;
        }
        let s = self.queue.pending.first().cloned()?;
        self.uploading = true;
        Some(s)
    }

    /// A ride's answer (`Err((offline, why))`): answered or refused rides
    /// leave the queue, offline keeps it. The queue's new text.
    pub fn ride_answered(
        &mut self,
        ride_id: &str,
        result: Result<RideAnswer, (bool, String)>,
    ) -> String {
        self.uploading = false;
        match result {
            Ok(a) => {
                self.queue.pending.retain(|p| p.ride_id != ride_id);
                if let Some(s) = &mut self.synced {
                    s.state.hearts = a.balance;
                }
                self.said.push(format!(
                    "account: ride {} {:?}{}",
                    a.ride_id,
                    a.status,
                    if a.hearts > 0 {
                        format!(", {} ♥", a.hearts)
                    } else {
                        String::new()
                    }
                ));
            }
            Err((true, _)) => self.online = false,
            Err((false, why)) => {
                self.queue.pending.retain(|p| p.ride_id != ride_id);
                self.said
                    .push(format!("account: ride {ride_id} not taken: {why}"));
            }
        }
        self.generation += 1;
        self.queue.to_jsonl()
    }

    /// What changed since `seen` (the answers taken).
    pub fn update(&mut self, signed_in: bool, seen: u64) -> WorkshopUpdate {
        WorkshopUpdate {
            signed_in: signed_in && self.synced.is_some(),
            synced: (self.generation != seen)
                .then(|| self.synced.clone())
                .flatten(),
            online: self.online,
            queued: self.queue.len(),
            generation: self.generation,
            answers: std::mem::take(&mut self.answers),
        }
    }

    /// A garage read and an action must not race. Each can replace both
    /// garage and balance. Repeated reads in the same frame are one read.
    fn start_sync(&mut self, now_s: f64) -> Option<u64> {
        if !self.sync_due(now_s) {
            return None;
        }
        self.syncing = true;
        self.last_try_s = now_s;
        Some(self.epoch)
    }

    /// Whether a sync is due: after a replay, when asked, or offline and
    /// a minute passed.
    pub fn sync_due(&self, now_s: f64) -> bool {
        self.account.is_some()
            && !self.syncing
            && !self.acting
            && !self.uploading
            && (self.resync
                || (self.synced.is_none() || !self.online) && now_s - self.last_try_s >= RETRY_S)
    }
}

/// The page's account workshop (shared with the `fetch()` futures).
#[derive(Resource, Clone, Default)]
pub struct WebWorkshop(pub Arc<Mutex<Inner>>);

impl WebWorkshop {
    pub fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The signed-in session: (issuer, access token, account id).
pub fn session(world: &World) -> Option<(String, String, String)> {
    let a = world.get_resource::<WebAccount>()?;
    if !matches!(a.state, ocw_client::account::AccountState::SignedIn { .. }) {
        return None;
    }
    let s = a.session.as_ref()?;
    Some((
        s.issuer.clone(),
        s.access_token.clone(),
        s.account_id.clone(),
    ))
}

fn signed_in(world: &World) -> bool {
    session(world).is_some()
}

#[cfg(target_arch = "wasm32")]
fn now_unix_s() -> i64 {
    crate::browser::unix_now_s()
}

/// The browser's host: `local` – the page's own (frame-stepped) server.
/// Signed out the browser app's workshop is locked (Phase 10 Q5).
pub fn host(local: bool) -> WorkshopHost {
    host_for(local, true)
}

/// The host; `requires_account: false` – the workshop app's local wallet
/// in the page's storage when signed out (spec 14 Phase 4, 4Q).
pub fn host_for(local: bool, requires_account: bool) -> WorkshopHost {
    WorkshopHost {
        local_server: local,
        capture: false,
        no_hearts: false,
        requires_account,
        // The workshop app (no account needed) has no ride of its own:
        // "Go Ride!" on the door opens the ride app, `/ride/` from the
        // workshop's `/ride/workshop/` (spec 4Q).
        ride_url: (!requires_account).then_some("../"),
        session_start: |_| 0.0,
        signed_in,
        workshop_update: |w, seen| {
            let signed = signed_in(w);
            match w.get_resource::<WebWorkshop>() {
                Some(ws) => ws.lock().update(signed, seen),
                None => WorkshopUpdate::default(),
            }
        },
        send_action,
        sync_workshop: |w| {
            if let Some(ws) = w.get_resource::<WebWorkshop>() {
                ws.lock().resync = true;
            }
        },
        ..WorkshopHost::default()
    }
}

/// Sends an action (answered into [`Inner::answers`]).
fn send_action(world: &World, id: u64, action: Action) -> bool {
    let (Some(ws), Some(s)) = (world.get_resource::<WebWorkshop>(), session(world)) else {
        return false;
    };
    {
        let mut i = ws.lock();
        if i.account.as_deref() != Some(&s.2) {
            return false;
        }
        i.press(id, action, new_key());
    }
    send_next(world, ws, &s);
    true
}

/// Sends the workshop's next action, if one is due.
fn send_next(world: &World, ws: &WebWorkshop, s: &(String, String, String)) {
    let next = {
        let mut i = ws.lock();
        // (Signed in this very frame: the page has not followed yet.)
        if i.account.as_deref() != Some(s.2.as_str()) {
            return;
        }
        i.next_act(page_s(world))
    };
    if let Some(sent) = next {
        act(ws.clone(), s.clone(), sent);
    }
}

/// The page's clock (s).
fn page_s(world: &World) -> f64 {
    world
        .get_resource::<Time<Real>>()
        .map_or(0.0, |t| t.elapsed_secs_f64())
}

/// Follows the sign-in: the account's cache at once, then the backend's;
/// offline, a new try every minute.
pub fn follow(world: &mut World) {
    let Some(ws) = world.get_resource::<WebWorkshop>().cloned() else {
        return;
    };
    let now = page_s(world);
    let s = session(world);
    let mut inner = ws.lock();
    match &s {
        Some((_, _, account)) if inner.account.as_deref() != Some(account.as_str()) => {
            let cached = load(&cache_key(account));
            let queued = load(&queue_key(account));
            inner.open(account, cached.as_deref(), queued.as_deref());
        }
        None if inner.account.is_some() => inner.close(),
        _ => {}
    }
    let said = std::mem::take(&mut inner.said);
    let sync_now = inner.start_sync(now);
    let ride = s.as_ref().and_then(|_| inner.next_ride());
    let rider = s.as_ref().and_then(|_| inner.rider_due());
    drop(inner);
    if let Some(s) = s {
        send_next(world, &ws, &s);
        if let Some(epoch) = sync_now {
            sync(ws.clone(), s.clone(), epoch);
        }
        match rider {
            Some(Some(doc)) => put_rider(ws.clone(), s.clone(), doc),
            Some(None) => get_rider(ws.clone(), s.clone()),
            None => {}
        }
        if let Some(r) = ride {
            upload(ws, s, r);
        }
    }
    if !said.is_empty()
        && let Some(mut c) = world.get_resource_mut::<ocw_render::console::ConsoleState>()
    {
        for m in said {
            info!("{m}");
            c.print(m);
        }
    }
}

/// Queues a ride's summary for the account (spec 14 Phase 4, 4O Q19 /
/// Q20): signed in, on a server that does not credit the hearts itself;
/// uploaded when the backend answers. `None`: not queued (why).
pub fn queue_ride(
    world: &World,
    activity: &ocw_fit::Activity,
    virtual_s: &[bool],
    credited: bool,
) -> Result<String, String> {
    let ws = world
        .get_resource::<WebWorkshop>()
        .ok_or("no account workshop")?;
    let Some((_, _, account)) = session(world) else {
        return Err("signed out".into());
    };
    if !ocw_client::ride_summary::uploads(true, credited, false, false, false) {
        return Err("this server credits the hearts itself".into());
    }
    let rider = crate::profiles::local_rider(world);
    let bike = world
        .get_resource::<crate::workshop::WorkshopState>()
        .and_then(|s| s.wallet.get(&rider.name).map(|g| g.active.clone()));
    let id = format!(
        "{}-web-{}",
        ocw_client::recording::file_stem(activity.start_unix_s),
        ride_suffix()
    );
    let summary =
        ocw_client::ride_summary::summary(activity, virtual_s, &id, rider.weight_kg, bike)
            .ok_or("no real power in this ride: nothing to credit")?;
    let text = ws.lock().queue_ride(summary);
    keep(&queue_key(&account), &text);
    Ok(id)
}

pub struct WebWorkshopPlugin {
    /// The ride runs on the page's own server.
    pub local: bool,
    /// Signed out, the rider profiles and a local wallet in the page's
    /// storage ([`super::storage`]; the workshop app, spec 14 Phase 4, 4Q);
    /// `false`: the anonymous rider's workshop is locked (the browser app,
    /// Phase 10 Q5).
    pub local_wallet: bool,
}

impl Plugin for WebWorkshopPlugin {
    fn build(&self, app: &mut App) {
        // The account's rider is the riding rider when signed in (W5b).
        app.insert_resource(crate::profiles::RiderAccount {
            fetched: |w| {
                session(w)?;
                w.get_resource::<WebWorkshop>()?.lock().rider.clone()
            },
            put: |w, d| {
                if let Some(ws) = w.get_resource::<WebWorkshop>() {
                    let mut i = ws.lock();
                    i.rider_put = Some(d);
                }
            },
            // The browser's anonymous "Rider" takes the account's name
            // when the account has no rider yet (9.2.1 P6).
            account_name: |w| {
                session(w)?;
                Some(
                    w.get_resource::<WebAccount>()?
                        .session
                        .as_ref()?
                        .name
                        .clone(),
                )
            },
        })
        .add_plugins(crate::profiles::RiderAccountPlugin);
        if self.local_wallet {
            let storage = app
                .world()
                .get_resource::<super::storage::PageStorage>()
                .cloned()
                .unwrap_or_else(super::storage::PageStorage::local);
            if !app
                .world()
                .contains_resource::<crate::profiles::RiderProfiles>()
            {
                let (profiles, warnings) = storage.profiles();
                for w in warnings {
                    warn!("{w}");
                }
                app.insert_resource(profiles);
            }
            app.insert_resource(storage.wallet())
                .insert_resource(storage);
        }
        app.insert_resource(host_for(self.local, !self.local_wallet))
            .init_resource::<WebWorkshop>()
            .init_resource::<crate::profiles::RiderProfiles>()
            .add_plugins(crate::workshop::WorkshopPlugin)
            .add_systems(PreUpdate, follow);
    }
}

#[cfg(target_arch = "wasm32")]
fn load(key: &str) -> Option<String> {
    super::account::local_get(key)
}

#[cfg(target_arch = "wasm32")]
fn keep(key: &str, text: &str) {
    super::account::local_set(key, text);
}

#[cfg(target_arch = "wasm32")]
fn new_key() -> String {
    super::account::random_key()
}

#[cfg(target_arch = "wasm32")]
fn ride_suffix() -> String {
    super::account::random_key()[..12].to_string()
}

#[cfg(target_arch = "wasm32")]
fn get_rider(ws: WebWorkshop, (issuer, token, _): (String, String, String)) {
    wasm_bindgen_futures::spawn_local(async move {
        let r = super::account::call_json(
            "GET",
            &format!("{issuer}/account/rider"),
            None,
            &token,
            None,
        )
        .await;
        let mut inner = ws.lock();
        match r {
            Ok((200, body)) => match serde_json::from_str::<RiderDoc>(&body) {
                Ok(d) => inner.rider_arrived(Some(d)),
                Err(e) => {
                    inner.rider_busy = false;
                    warn!("account rider: {e}");
                }
            },
            Ok((404, _)) => inner.rider_arrived(None),
            _ => inner.rider_busy = false,
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn put_rider(ws: WebWorkshop, (issuer, token, _): (String, String, String), doc: RiderDoc) {
    wasm_bindgen_futures::spawn_local(async move {
        let body = serde_json::to_string(&doc).unwrap_or_default();
        // The revision the change is based on (spec 9.2.1 P3).
        let if_match = (doc.revision > 0).then(|| ocw_account_api::rider::etag(doc.revision));
        let r = super::account::call_json_if_match(
            "PUT",
            &format!("{issuer}/account/rider"),
            Some(&body),
            &token,
            None,
            if_match.as_deref(),
        )
        .await;
        let mut inner = ws.lock();
        match r {
            Ok((200, body)) => match serde_json::from_str::<RiderDoc>(&body) {
                Ok(d) => inner.rider_came(Some(d), crate::profiles::Arrival::Saved),
                Err(_) => inner.rider_busy = false,
            },
            // Another device saved in between: the account's rider, merged.
            Ok((412, body)) => match serde_json::from_str::<ocw_account_api::rider::Stale>(&body) {
                Ok(st) => inner.rider_came(Some(st.rider), crate::profiles::Arrival::Stale),
                Err(_) => {
                    inner.rider_busy = false;
                    inner.rider = None;
                }
            },
            Ok((s, body)) if s < 500 && s != 429 => {
                // Refused (a name taken): the account's rider again.
                inner.said.push(format!(
                    "account: the rider was not saved: {}",
                    refusal(s, &body)
                ));
                inner.rider_busy = false;
                inner.rider = None;
            }
            _ => {
                inner.rider_busy = false;
                inner.rider_put = Some(doc);
                inner.online = false;
            }
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn upload(ws: WebWorkshop, (issuer, token, account): (String, String, String), r: RideSummary) {
    wasm_bindgen_futures::spawn_local(async move {
        let body = serde_json::to_string(&r).unwrap_or_default();
        let res = super::account::call_json(
            "POST",
            &format!("{issuer}/rides/summary"),
            Some(&body),
            &token,
            None,
        )
        .await;
        let result = match res {
            Ok((200, body)) => {
                serde_json::from_str::<RideAnswer>(&body).map_err(|e| (true, e.to_string()))
            }
            Ok((s, body)) => Err((s >= 500 || s == 429 || s == 401, refusal(s, &body))),
            Err(e) => Err((true, e)),
        };
        let text = ws.lock().ride_answered(&r.ride_id, result);
        keep(&queue_key(&account), &text);
    });
}

#[cfg(target_arch = "wasm32")]
fn sync(ws: WebWorkshop, (issuer, token, account): (String, String, String), epoch: u64) {
    wasm_bindgen_futures::spawn_local(async move {
        let r = super::account::call_json("GET", &format!("{issuer}/workshop"), None, &token, None)
            .await;
        let mut inner = ws.lock();
        if inner.epoch != epoch {
            return;
        }
        match r {
            Ok((200, body)) => match serde_json::from_str::<WorkshopState>(&body) {
                Ok(state) if state.account == account => {
                    if let Some(text) = inner.synced_ok(state, now_unix_s()) {
                        keep(&cache_key(&account), &text);
                    }
                }
                Ok(_) => inner.failed(true),
                Err(e) => {
                    warn!("workshop: {e}");
                    inner.failed(true);
                }
            },
            Ok((s, _)) => inner.failed(s >= 500 || s == 429),
            Err(_) => inner.failed(true),
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn act(ws: WebWorkshop, (issuer, token, account): (String, String, String), sent: Sent) {
    wasm_bindgen_futures::spawn_local(async move {
        let body = serde_json::to_string(&sent.action).unwrap_or_default();
        let url = format!("{issuer}{}", sent.action.endpoint().path());
        let r = super::account::call_json("POST", &url, Some(&body), &token, Some(&sent.key)).await;
        let result = action_result(&sent, r);
        let mut inner = ws.lock();
        if let Some(text) = inner.acted(&account, &sent.key, result, now_unix_s()) {
            keep(&cache_key(&account), &text);
        }
    });
}

/// A 401 on a retry says only that the session expired. The account
/// could already have booked the first request.
#[cfg(any(test, target_arch = "wasm32"))]
fn action_result(
    sent: &Sent,
    r: Result<(u16, String), String>,
) -> Result<ActionAnswer, (bool, String)> {
    match r {
        Ok((200, body)) => serde_json::from_str(&body).map_err(|e| (true, e.to_string())),
        Ok((s, body)) => Err((
            s >= 500 || matches!(s, 408 | 429) || (s == 401 && sent.replayed()),
            refusal(s, &body),
        )),
        Err(e) => Err((true, e)),
    }
}

/// The backend's sentence for a refusal.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn refusal(status: u16, body: &str) -> String {
    serde_json::from_str::<ocw_account_api::workshop::ApiError>(body)
        .ok()
        .and_then(|e| e.error_description.or(Some(e.error)))
        .unwrap_or_else(|| format!("refused (HTTP {status})"))
}

// Natively (the tests) there is no page and no backend.
#[cfg(not(target_arch = "wasm32"))]
fn load(_: &str) -> Option<String> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn keep(_: &str, _: &str) {}

#[cfg(not(target_arch = "wasm32"))]
fn ride_suffix() -> String {
    "native".into()
}

#[cfg(not(target_arch = "wasm32"))]
fn get_rider(ws: WebWorkshop, _: (String, String, String)) {
    ws.lock().rider_busy = false;
}

#[cfg(not(target_arch = "wasm32"))]
fn put_rider(ws: WebWorkshop, _: (String, String, String), doc: RiderDoc) {
    let mut i = ws.lock();
    i.rider_busy = false;
    i.rider_put = Some(doc);
    i.online = false;
}

#[cfg(not(target_arch = "wasm32"))]
fn upload(ws: WebWorkshop, _: (String, String, String), r: RideSummary) {
    ws.lock()
        .ride_answered(&r.ride_id, Err((true, "needs the browser".into())));
}

#[cfg(not(target_arch = "wasm32"))]
fn sync(ws: WebWorkshop, _: (String, String, String), _: u64) {
    ws.lock().failed(true);
}

#[cfg(not(target_arch = "wasm32"))]
fn new_key() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!("native-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// (It stays on its way: a test answers it with [`Inner::acted`].)
#[cfg(not(target_arch = "wasm32"))]
fn act(ws: WebWorkshop, _: (String, String, String), sent: Sent) {
    let mut i = ws.lock();
    i.sent.push(sent.action);
    i.keys.push(sent.key);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_account_api::workshop::Garage;

    fn state(account: &str, hearts: i64) -> WorkshopState {
        WorkshopState {
            account: account.into(),
            hearts,
            garage: Garage::starter("Cleo Cadence"),
            ledger: vec![],
            at: 5,
        }
    }

    fn done(hearts: i64) -> ActionAnswer {
        ActionAnswer {
            hearts,
            garage: Garage::starter("Cleo Cadence"),
            message: "Repaired".into(),
            fitted: vec![],
            item: None,
            bike: None,
            paid: 20,
            refund: 0,
        }
    }

    #[test]
    fn an_expired_session_on_the_retry_does_not_settle_the_original_charge() {
        let mut i = Inner::default();
        i.open("acc-c", None, None);
        i.synced_ok(state("acc-c", 100), 0);
        let action = Action::Sell { item: 1 };
        i.press(1, action.clone(), "original".into());
        let first = i.next_act(0.0).unwrap();
        let expired = |s: &Sent| action_result(s, Ok((401, String::new())));
        assert!(!expired(&first).unwrap_err().0);
        i.acted(
            "acc-c",
            &first.key,
            Err((true, "connection lost".into())),
            1,
        );
        for now in [2.0, 7.0] {
            assert!(i.next_act(now).is_none());
            let again = i.next_act(now + 4.0).unwrap();
            assert_eq!(again.key, first.key);
            assert_eq!(again.action, first.action);
            i.acted("acc-c", &again.key, expired(&again), 2);
        }
        assert_eq!(i.answers[0].result, Err(NO_ANSWER.to_string()));
        i.synced_ok(state("acc-c", 120), 3);
        i.press(2, action.clone(), "other".into());
        let manual = i.next_act(12.0).unwrap();
        assert_eq!((manual.key.as_str(), manual.action), ("original", action));
    }

    #[test]
    fn a_refresh_and_a_charge_never_overwrite_each_other() {
        let mut i = Inner::default();
        i.open("acc-c", None, None);
        let epoch = i.start_sync(1.0).unwrap();
        i.press(1, Action::Sell { item: 1 }, "sale".into());
        assert!(i.next_act(1.0).is_none());
        i.synced_ok(state("acc-c", 100), 1);
        assert!(i.next_act(2.0).is_some());
        i.resync = true;
        assert!(i.start_sync(3.0).is_none());
        i.acted("acc-c", "sale", Ok(done(120)), 4);
        i.press(2, Action::Sell { item: 2 }, "second".into());
        assert!(i.next_act(4.0).is_none());
        assert_eq!(i.start_sync(4.0), Some(epoch));
        assert!(i.next_act(5.0).is_none());
        assert!(i.start_sync(5.0).is_none());
        i.synced_ok(state("acc-c", 125), 6);
        assert_eq!(i.next_act(6.0).unwrap().key, "second");
        i.acted("acc-c", "second", Ok(done(145)), 7);
        assert_eq!(i.synced.as_ref().unwrap().state.hearts, 145);
        i.close();
        i.open("acc-c", None, None);
        assert_ne!(i.start_sync(7.0).unwrap(), epoch);
    }

    #[test]
    fn a_late_reply_after_signing_back_in_does_not_settle_a_new_press() {
        let mut i = Inner::default();
        for key in ["old", "new"] {
            i.open("acc-c", None, None);
            i.synced_ok(state("acc-c", 100), 1);
            i.press(1, Action::Sell { item: 1 }, key.into());
            assert_eq!(i.next_act(0.0).unwrap().key, key);
            if key == "old" {
                i.close();
            }
        }
        assert!(i.acted("acc-c", "old", Ok(done(1)), 4).is_none());
        assert!(i.acting && i.answers.is_empty());
        assert_eq!(i.synced.as_ref().unwrap().state.hearts, 100);
        assert!(i.acted("acc-c", "new", Ok(done(120)), 5).is_some());
        assert_eq!(i.synced.as_ref().unwrap().state.hearts, 120);
        assert_eq!(i.answers.len(), 1);
    }

    /// One press, one payment (4T): a lost answer is asked for with the same
    /// key, first by the page, then by the rider's next press; the actions
    /// behind it wait; another account never sends them.
    #[test]
    fn an_action_whose_answer_got_lost_keeps_its_key() {
        let lost = || Err((true, "down".to_string()));
        let mut i = Inner::default();
        i.open("acc-c", None, None);
        i.synced_ok(state("acc-c", 100), 1);
        let repair = Action::Repair {
            bike: "road".into(),
            part: None,
        };
        i.press(1, repair.clone(), "k1".into());
        i.press(2, Action::Sell { item: 1 }, "k2".into());
        assert_eq!(i.next_act(0.0).unwrap().key, "k1");
        assert!(i.next_act(9.0).is_none(), "one at a time");
        i.acted("acc-c", "k1", lost(), 2);
        assert!(i.online && i.answers.is_empty(), "nobody knows yet");
        assert!(i.next_act(10.0).is_none() && i.next_act(10.9).is_none());
        assert_eq!(i.next_act(11.1).unwrap().key, "k1", "again, the same");
        i.acted("acc-c", "k1", lost(), 3);
        assert!(i.next_act(12.0).is_none());
        assert_eq!(i.next_act(16.1).unwrap().key, "k1");
        i.acted("acc-c", "k1", lost(), 4);
        // Given up: said so, the garage read as soon as possible.
        assert!(!i.online && i.sync_due(17.0));
        assert_eq!(i.answers[0].result, Err(NO_ANSWER.to_string()));
        // The sale behind it is not sent now.
        assert!(i.next_act(17.0).is_none());
        assert!(
            i.answers[1]
                .result
                .as_ref()
                .unwrap_err()
                .contains("offline")
        );
        // A change elsewhere cannot settle this repair.
        let mut change = state("acc-c", 100);
        change.garage.rider = "Ada".into();
        i.synced_ok(change, 5);
        i.press(3, repair.clone(), "k3".into());
        assert_eq!(i.next_act(20.0).unwrap().key, "k1");
        i.acted("acc-c", "k1", Ok(done(80)), 6);
        assert_eq!(i.synced.as_ref().unwrap().state.hearts, 80);
        // The reply can be older than another device's changes.
        assert!(i.sync_due(21.0));
        i.synced_ok(state("acc-c", 80), 7);
        // Damaged again another day: a new repair, a new key.
        i.press(4, repair.clone(), "k4".into());
        assert_eq!(i.next_act(30.0).unwrap().key, "k4");
        // Another account signs in: nothing goes out again, a late answer
        // is not its.
        i.open("acc-d", None, None);
        i.synced_ok(state("acc-d", 7), 7);
        assert!(i.next_act(99.0).is_none());
        i.press(5, repair, "k5".into());
        assert_eq!(i.next_act(99.0).unwrap().key, "k5");
        assert!(i.acted("acc-c", "k4", Ok(done(1)), 8).is_none());
        assert_eq!(i.synced.as_ref().unwrap().state.hearts, 7);
    }

    /// The page's side of Q20 (a): the cache first, the backend's answer
    /// replaces it, offline nothing is bought (read-only), an action's
    /// answer leaves its garage and balance, another account sees nothing
    /// of this one's.
    #[test]
    fn the_page_follows_the_accounts_workshop() {
        let mut i = Inner::default();
        assert!(!i.sync_due(0.0), "signed out: nothing to sync");
        let cached = Synced {
            state: state("acc-c", 4200),
            synced_at: 1,
        }
        .to_json();
        i.open("acc-c", Some(&cached), None);
        assert_eq!(i.synced.as_ref().unwrap().state.hearts, 4200);
        assert!(!i.online && i.sync_due(0.0));
        let u = i.update(true, 0);
        assert!(u.signed_in && !u.online, "the cache, read-only");
        assert_eq!(u.synced.unwrap().state.hearts, 4200);
        // The backend answers.
        let text = i.synced_ok(state("acc-c", 5000), 10).unwrap();
        assert!(text.contains("acc-c") && i.online && !i.sync_due(100.0));
        // Another account's answer is not this one's.
        assert!(i.synced_ok(state("acc-x", 1), 11).is_none());
        let seen = i.generation;
        assert!(i.update(true, seen).synced.is_none(), "nothing new");
        // A purchase answered.
        let mut g = Garage::starter("Cleo Cadence");
        g.rider = "changed".into();
        let kept = i.answered(
            7,
            Ok(ActionAnswer {
                hearts: 4400,
                garage: g,
                message: "bought".into(),
                fitted: vec![],
                item: None,
                bike: None,
                paid: 600,
                refund: 0,
            }),
            12,
        );
        assert!(kept.unwrap().contains("4400"));
        let u = i.update(true, seen);
        assert_eq!(u.answers.len(), 1);
        assert_eq!(u.synced.unwrap().state.hearts, 4400);
        // Offline: the next call fails, read-only, a new try after 60 s.
        i.answered(8, Err((true, "down".into())), 13);
        assert!(!i.online && i.sync_due(1_000.0));
        assert!(offline::allowed(&Action::Sell { item: 1 }, i.online).is_err());
        // A ride queued while offline waits; online it goes up once.
        let ride = |id: &str| RideSummary {
            ride_id: id.into(),
            started_unix_s: 1_800_000_000,
            duration_s: 2,
            distance_m: 10.0,
            climb_m: 0.0,
            work_j: 400.0,
            weight_kg: 70.0,
            bike: None,
            devices: vec![],
            power_w: vec![200, 200],
            cadence_rpm: vec![],
            heart_bpm: vec![],
        };
        let text = i.queue_ride(ride("r1"));
        assert!(text.contains("r1") && i.update(true, 0).queued == 1);
        assert!(i.next_ride().is_none(), "offline: kept");
        i.synced_ok(state("acc-c", 4400), 20);
        let r = i.next_ride().unwrap();
        assert!(i.next_ride().is_none(), "one at a time");
        i.ride_answered(&r.ride_id, Err((true, "down".into())));
        assert!(!i.online && i.queue.len() == 1, "offline again: kept");
        i.synced_ok(state("acc-c", 4400), 21);
        let r = i.next_ride().unwrap();
        let text = i.ride_answered(
            &r.ride_id,
            Ok(RideAnswer {
                ride_id: "r1".into(),
                status: ocw_account_api::rides::RideStatus::Credited,
                hearts: 3,
                reasons: vec![],
                balance: 4403,
                repeated: false,
            }),
        );
        assert!(text.is_empty() && i.queue.is_empty());
        assert_eq!(i.synced.as_ref().unwrap().state.hearts, 4403);
        assert!(i.said.iter().any(|l| l.contains("3 ♥")));
        i.queue_ride(ride("r2"));
        let r = i.next_ride().unwrap();
        i.ride_answered(&r.ride_id, Err((false, "malformed".into())));
        assert!(i.queue.is_empty(), "refused as a request: dropped");
        assert_eq!(queue_key("acc-c"), "ocw.account.acc-c.rides");
        // Signed out: nothing kept.
        i.close();
        assert!(i.account.is_none() && i.synced.is_none());
        assert!(!i.update(false, 0).signed_in);
        assert_eq!(cache_key("acc-c"), "ocw.account.acc-c.workshop");
    }
}
