//! The `ocw-account` thread: every network call of the sign-in, the
//! stored session and its refresh in the background. The Bevy side sends
//! [`Command`]s, reads [`Shared`] (the Account page, the token for the
//! hello) and prints the messages.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ocw_account_api::offline;
use ocw_account_api::once::{NO_ANSWER, Sent};
use ocw_account_api::workshop::ActionAnswer;
use ocw_auth::Provider;
use ocw_auth::client::Session;
use ocw_client::account::{AccountInfo, AccountState};

use super::flow::{AuthClient, BROWSER_TIMEOUT, FlowError, now_s};
use super::store::TokenStore;
use super::workshop::{ActAnswer, NotDone, RETRY_S, WorkshopShared, WorkshopSync};

/// Opens a URL in the browser.
pub type OpenUrl = fn(&str) -> Result<(), String>;

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    SignIn(Option<Provider>),
    /// The device flow (kiosk).
    Code,
    /// The account page's one-time sign-in code, typed in or handed over
    /// (spec 9.2).
    SigninCode(String),
    Link(Provider),
    Unlink(Provider),
    SignOut,
    Export(PathBuf),
    Delete,
    /// Fetch the account's workshop now (spec 14 Phase 4, 4O).
    WorkshopSync,
    /// A workshop action; its answer lands in [`Shared::workshop`].
    WorkshopAct {
        /// The account that presented this offer to the rider.
        account: String,
        id: u64,
        action: ocw_account_api::workshop::Action,
    },
    /// A ride's summary: queued, uploaded when the backend answers (Q20).
    Ride(Box<ocw_account_api::rides::RideSummary>),
    /// The riding rider for the account (W5b).
    PutRider(Box<ocw_account_api::rider::RiderDoc>),
}

/// What the app reads.
#[derive(Debug, Default)]
pub struct Shared {
    pub info: AccountInfo,
    /// The access token for the next hello and its expiry (Unix s).
    pub access: Option<(String, i64)>,
    /// The account's workshop (signed in), spec 14 Phase 4, 4O.
    pub workshop: WorkshopShared,
    /// The account's rider (W5b) with a generation; `None`: not fetched
    /// (signed out).
    pub rider: ocw_ui::profiles::FetchedRider,
}

pub struct Worker {
    tx: Sender<Command>,
    pub shared: Arc<Mutex<Shared>>,
    pub messages: Mutex<Receiver<String>>,
    /// Ends a waiting sign-in (browser or code).
    pub cancel: Arc<AtomicBool>,
}

pub struct WorkerConfig {
    /// `<data dir>/ocw`: the account's workshop cache and ride queue
    /// (`None`: in memory only).
    pub data_dir: Option<PathBuf>,
    pub issuer: String,
    pub client_id: String,
    pub store: TokenStore,
    pub open_url: OpenUrl,
    /// The account page's one-time sign-in code of this start (spec 9.2:
    /// `--signin-code`, `ocw://signin?code=`): exchanged before the kept
    /// sign-in is used, which it replaces.
    pub signin_code: Option<String>,
}

impl Worker {
    pub fn send(&self, cmd: Command) {
        self.cancel.store(false, Ordering::Relaxed);
        let _ = self.tx.send(cmd);
    }

    pub fn spawn(cfg: WorkerConfig) -> std::io::Result<Self> {
        let (tx, rx) = channel();
        let (msg_tx, msg_rx) = channel();
        let shared = Arc::new(Mutex::new(Shared {
            info: AccountInfo {
                issuer: Some(cfg.issuer.clone()),
                ..AccountInfo::default()
            },
            access: None,
            workshop: WorkshopShared::default(),
            rider: None,
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let mut t = Thread {
            client: AuthClient::new(&cfg.issuer, &cfg.client_id),
            store: cfg.store,
            open_url: cfg.open_url,
            session: None,
            shared: shared.clone(),
            messages: msg_tx,
            cancel: cancel.clone(),
            data_dir: cfg.data_dir,
            ws: None,
            generation: 0,
            rider_put: None,
            providers_tried: None,
            acts: Default::default(),
            act_due: None,
        };
        let code = cfg.signin_code;
        if code.is_some() {
            // Waiting from the first frame: the kept account is not shown.
            shared.lock().unwrap_or_else(|e| e.into_inner()).info.state = AccountState::Waiting {
                provider: None,
                linking: false,
            };
        }
        std::thread::Builder::new()
            .name("ocw-account".into())
            .spawn(move || t.run(&rx, code))?;
        Ok(Self {
            tx,
            shared,
            messages: Mutex::new(msg_rx),
            cancel,
        })
    }
}

struct Thread {
    client: AuthClient,
    store: TokenStore,
    open_url: OpenUrl,
    session: Option<Session>,
    shared: Arc<Mutex<Shared>>,
    messages: Sender<String>,
    cancel: Arc<AtomicBool>,
    data_dir: Option<PathBuf>,
    /// The signed-in account's workshop.
    ws: Option<WorkshopSync>,
    generation: u64,
    /// A rider not sent yet (the backend did not answer).
    rider_put: Option<ocw_account_api::rider::RiderDoc>,
    /// When the server's providers were last asked for (Unix s; `None`:
    /// never).
    providers_tried: Option<i64>,
    /// The workshop's actions in the order pressed: the first is on its way
    /// (4T: its answer lost, it goes out again at `act_due`).
    acts: std::collections::VecDeque<Sent>,
    act_due: Option<Instant>,
}

fn idempotency_key() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the OS random source works");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Thread {
    /// The workshop of the session's account (opened on first use).
    fn workshop(&mut self) -> Option<(&mut WorkshopSync, &AuthClient, &Session)> {
        let s = self.session.as_ref()?;
        if self.ws.as_ref().is_none_or(|w| w.account != s.account_id) {
            let (w, warnings) = WorkshopSync::open(self.data_dir.as_deref(), &s.account_id);
            for w in warnings {
                let _ = self.messages.send(format!("account: {w}"));
            }
            self.ws = Some(w);
        }
        Some((self.ws.as_mut()?, &self.client, self.session.as_ref()?))
    }

    fn publish_workshop(&mut self) {
        self.generation += 1;
        let g = self.generation;
        let Some(w) = &self.ws else { return };
        let mut fresh = w.shared(g);
        let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        fresh.answers = std::mem::take(&mut sh.workshop.answers);
        sh.workshop = fresh;
    }

    /// Syncs the workshop and uploads queued rides (signed in).
    fn workshop_round(&mut self) {
        let now = now_s();
        let mut said = Vec::new();
        let Some((w, c, s)) = self.workshop() else {
            return;
        };
        // A backend woken from sleep (a hosted one that stops when idle)
        // answers after a few seconds: one more try before going offline.
        if let Err(e) = w.sync(c, s, now) {
            tracing::debug!(%e, "workshop sync");
            if matches!(e, super::flow::ApiError::Offline(_)) {
                std::thread::sleep(Duration::from_secs(3));
                if let Err(e) = w.sync(c, s, now_s()) {
                    tracing::debug!(%e, "workshop sync, second try");
                }
            }
        }
        let r = w.upload(c, s);
        for a in &r.answers {
            said.push(format!(
                "account: ride {} {:?}{}{}",
                a.ride_id,
                a.status,
                if a.hearts > 0 {
                    format!(", {} ♥", a.hearts)
                } else {
                    String::new()
                },
                if a.reasons.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", a.reasons.join("; "))
                }
            ));
        }
        for (id, why) in &r.dropped {
            said.push(format!("account: ride {id} not taken: {why}"));
        }
        if !r.answers.is_empty() {
            // The balance changed: fetch it again.
            let _ = w.sync(c, s, now);
        }
        for m in said {
            self.say(m);
        }
        self.publish_workshop();
    }

    fn publish_rider(
        &mut self,
        doc: Option<ocw_account_api::rider::RiderDoc>,
        how: ocw_ui::profiles::Arrival,
    ) {
        self.generation += 1;
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).rider =
            Some((self.generation, doc, how));
    }

    /// Fetches the account's rider (W5b); offline: tried again later.
    fn rider_round(&mut self) {
        let Some(s) = self.session.clone() else {
            return;
        };
        // A change made offline goes first.
        if let Some(doc) = self.rider_put.take() {
            self.put_rider(doc);
            return;
        }
        match self.client.rider(&s) {
            Ok(doc) => self.publish_rider(doc, ocw_ui::profiles::Arrival::Read),
            Err(e) => tracing::debug!(%e, "account rider"),
        }
    }

    /// Sends the rider (W5b): kept (its name may be refused – then the
    /// account's again), or kept for later when the backend is away.
    fn put_rider(&mut self, doc: ocw_account_api::rider::RiderDoc) {
        let Some(s) = self.session.clone() else {
            return;
        };
        match self.client.put_rider(&s, &doc) {
            Ok(super::flow::PutRider::Kept(kept)) => {
                self.publish_rider(Some(kept), ocw_ui::profiles::Arrival::Saved)
            }
            // Another device saved in between (spec 9.2.1 P3): the
            // account's rider, merged by the app and sent again.
            Ok(super::flow::PutRider::Stale(current)) => {
                self.publish_rider(Some(current), ocw_ui::profiles::Arrival::Stale)
            }
            Err(super::flow::ApiError::Offline(e)) => {
                tracing::debug!(%e, "account rider: later");
                self.rider_put = Some(doc);
            }
            Err(e) => {
                self.say(format!("account: the rider was not saved: {e}"));
                match self.client.rider(&s) {
                    Ok(d) => self.publish_rider(d, ocw_ui::profiles::Arrival::Read),
                    Err(e) => tracing::debug!(%e, "account rider"),
                }
            }
        }
    }

    /// Offline: try again now and then; queued rides go up when online.
    fn workshop_tick(&mut self) {
        let now = now_s();
        let due = match &self.ws {
            None => self.session.is_some(),
            Some(w) => {
                (!w.online && now - w.last_try >= RETRY_S) || (w.online && !w.queue.is_empty())
            }
        };
        if due && self.session.is_some() {
            self.workshop_round();
        }
        let rider_due = self
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .rider
            .is_none()
            || self.rider_put.is_some();
        if rider_due && self.session.is_some() && self.ws.as_ref().is_some_and(|w| w.online) {
            self.rider_round();
        }
    }
    fn say(&self, m: impl Into<String>) {
        let _ = self.messages.send(m.into());
    }

    fn publish(&self, state: AccountState, message: Option<String>) {
        let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.info.state = state;
        sh.info.message = message;
        sh.access = self
            .session
            .as_ref()
            .map(|s| (s.access_token.clone(), s.access_expires_at));
    }

    fn signed_in_state(&self) -> AccountState {
        match &self.session {
            Some(s) => AccountState::SignedIn {
                name: s.name.clone(),
                providers: s
                    .providers
                    .iter()
                    .filter_map(|p| Provider::parse(p))
                    .collect(),
            },
            None => AccountState::SignedOut,
        }
    }

    fn keep(&mut self, s: Session) {
        let other = |o: &Session| o.account_id != s.account_id;
        if self.session.as_ref().is_some_and(other) {
            self.drop_acts();
        }
        match self.store.save(&s) {
            Ok(_) => {}
            Err(e) => self.say(format!("account: the sign-in is not kept ({e})")),
        }
        self.session = Some(s);
    }

    /// Another account, or none: nothing of this one is sent any more.
    fn drop_acts(&mut self) {
        self.acts.clear();
        self.act_due = None;
    }

    fn forget(&mut self, why: Option<String>) {
        self.session = None;
        self.ws = None;
        self.drop_acts();
        self.rider_put = None;
        {
            let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.workshop = WorkshopShared::default();
            sh.rider = None;
        }
        self.store.delete();
        self.publish(AccountState::SignedOut, why);
    }

    /// The providers the server offers (its discovery, spec 9.2 H3), for
    /// the Account page; asked again a minute later while it is away.
    fn learn_providers(&mut self) {
        let now = now_s();
        if self.providers_tried.is_some_and(|t| now - t < 60)
            || self
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .info
                .providers
                .is_some()
        {
            return;
        }
        self.providers_tried = Some(now);
        match self.client.discovery() {
            Ok(d) => {
                self.shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .info
                    .providers = Some(d.ocw_providers);
            }
            Err(e) => tracing::debug!(%e, "account server discovery; asked again later"),
        }
    }

    fn run(&mut self, rx: &Receiver<Command>, code: Option<String>) {
        self.learn_providers();
        // Started from the account page with a one-time code (spec 9.2):
        // its account, never the kept one.
        if let Some(code) = code {
            self.session = self.store.load().filter(|s| s.issuer == self.client.issuer);
            self.sign_in_with_code(&code);
        } else if let Some(s) = self.store.load()
            && s.issuer == self.client.issuer
        {
            self.session = Some(s);
            self.publish(self.signed_in_state(), None);
            self.refresh_if_due(true);
            // The cached workshop at once (riding offline), then the
            // backend's.
            if self.workshop().is_some() {
                self.publish_workshop();
            }
            self.workshop_round();
            self.rider_round();
        }
        loop {
            let wait = self.act_due.map_or(Duration::from_secs(5), |t| {
                t.saturating_duration_since(Instant::now())
            });
            match rx.recv_timeout(wait) {
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) if self.act_due.is_some() => {
                    self.act_due = None;
                    self.send_acts();
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.learn_providers();
                    self.refresh_if_due(false);
                    self.workshop_tick();
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn refresh_if_due(&mut self, force: bool) {
        let Some(s) = self.session.clone() else {
            return;
        };
        if !force && !s.needs_refresh(now_s()) {
            return;
        }
        match self.client.refresh(&s) {
            Ok(new) => {
                self.keep(new);
                self.publish(self.signed_in_state(), None);
            }
            Err(FlowError::SignInAgain(e)) => {
                self.say(format!(
                    "account: signed out ({e}); sign in again in Settings -> Account"
                ));
                self.forget(Some("Your sign-in expired: sign in again.".into()));
            }
            // Offline: keep the session, try again later.
            Err(e) => {
                tracing::debug!(%e, "token refresh failed; retrying later");
            }
        }
    }

    fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::SignIn(p) => {
                self.publish(
                    AccountState::Waiting {
                        provider: p,
                        linking: false,
                    },
                    None,
                );
                let r = self
                    .client
                    .sign_in(p, None, &self.open_url, &self.cancel, BROWSER_TIMEOUT);
                self.finish(r, "signed in");
            }
            Command::Link(p) => {
                self.refresh_if_due(false);
                let Some(s) = self.session.clone() else {
                    self.say("account: sign in first");
                    return;
                };
                self.publish(
                    AccountState::Waiting {
                        provider: Some(p),
                        linking: true,
                    },
                    None,
                );
                let r = self.client.sign_in(
                    Some(p),
                    Some(&s),
                    &self.open_url,
                    &self.cancel,
                    BROWSER_TIMEOUT,
                );
                self.finish(r, "linked");
            }
            Command::SigninCode(code) => self.sign_in_with_code(&code),
            Command::Code => match self.client.device_start() {
                Ok(d) => {
                    self.say(format!(
                        "account: on your phone open {} and enter {}",
                        d.verification_uri, d.user_code
                    ));
                    self.publish(
                        AccountState::DeviceCode {
                            user_code: d.user_code.clone(),
                            uri: d.verification_uri.clone(),
                            expires_at: now_s() + d.expires_in,
                        },
                        None,
                    );
                    let r = self
                        .client
                        .device_wait(&d, &self.cancel, &std::thread::sleep);
                    self.finish(r, "signed in");
                }
                Err(e) => {
                    self.say(format!("account: {e}"));
                    self.publish(self.signed_in_state(), Some(e.to_string()));
                }
            },
            Command::Unlink(p) => {
                self.refresh_if_due(false);
                let Some(s) = self.session.clone() else {
                    return;
                };
                match self.client.unlink(&s, p) {
                    Ok(_) => {
                        // New tokens name the providers now linked.
                        self.refresh_if_due(true);
                        self.say(format!("account: {p} unlinked"));
                        self.publish(self.signed_in_state(), Some(format!("{p} unlinked.")));
                    }
                    Err(e) => {
                        self.say(format!("account: {e}"));
                        self.publish(self.signed_in_state(), Some(e.to_string()));
                    }
                }
            }
            Command::SignOut => {
                if let Some(s) = self.session.clone()
                    && let Err(e) = self.client.revoke(&s)
                {
                    tracing::debug!(%e, "revocation failed (signed out here anyway)");
                }
                self.say("account: signed out");
                self.forget(Some("Signed out.".into()));
            }
            Command::Export(path) => {
                let Some(s) = self.session.clone() else {
                    self.say("account: sign in first");
                    return;
                };
                self.refresh_if_due(false);
                let s = self.session.clone().unwrap_or(s);
                match self.client.export(&s).and_then(|json| {
                    std::fs::write(&path, json)
                        .map_err(|e| FlowError::Failed(format!("{}: {e}", path.display())))
                }) {
                    Ok(()) => self.say(format!("account: data exported to {}", path.display())),
                    Err(e) => self.say(format!("account: export failed: {e}")),
                }
            }
            Command::WorkshopSync => {
                self.refresh_if_due(false);
                self.workshop_round();
            }
            Command::WorkshopAct {
                id,
                action,
                account,
            } => {
                // A sign-in command may already be ahead of this press.
                let sent = match self.workshop() {
                    Some((w, ..)) if w.account == account => {
                        w.once.send(id, action, idempotency_key())
                    }
                    Some(_) => {
                        self.answer(id, Err("account changed".into()));
                        return;
                    }
                    None => {
                        self.answer(id, Err("sign in first".into()));
                        return;
                    }
                };
                self.acts.push_back(sent);
                // (One after the other: behind one that waits for its
                // answer it goes out later.)
                if self.act_due.is_none() {
                    self.send_acts();
                }
            }
            Command::PutRider(doc) => {
                self.refresh_if_due(false);
                self.put_rider(*doc);
            }
            Command::Ride(summary) => {
                let id = summary.ride_id.clone();
                match self.workshop() {
                    Some((w, ..)) => w.queue_ride(*summary),
                    None => {
                        self.say(format!("account: ride {id} not kept: signed out"));
                        return;
                    }
                }
                self.refresh_if_due(false);
                self.workshop_round();
            }
            Command::Delete => {
                let Some(s) = self.session.clone() else {
                    self.say("account: sign in first");
                    return;
                };
                match self.client.delete_account(&s) {
                    Ok(()) => {
                        self.say("account: the account and its data are deleted");
                        self.forget(Some("Account deleted.".into()));
                    }
                    Err(e) => {
                        self.say(format!("account: not deleted: {e}"));
                        self.publish(self.signed_in_state(), Some(e.to_string()));
                    }
                }
            }
        }
    }

    fn answer(&mut self, id: u64, result: Result<ActionAnswer, String>) {
        if let Err(e) = &result {
            self.say(format!("account: {e}"));
        }
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .workshop
            .answers
            .push(ActAnswer { id, result });
        self.publish_workshop();
    }

    /// Sends the workshop's actions, until one's answer gets lost: that one
    /// goes out again with its own key ([`ocw_account_api::once`]).
    fn send_acts(&mut self) {
        while let Some(mut sent) = self.acts.pop_front() {
            self.refresh_if_due(false);
            let now = now_s();
            let Some((w, c, s)) = self.workshop() else {
                self.answer(sent.id, Err("sign in first".into()));
                continue;
            };
            let allowed = offline::allowed(&sent.action, w.online || sent.lost > 0);
            let result = match allowed {
                Err(e) => Err(e),
                Ok(()) => match w.act(c, s, &sent, now) {
                    Ok(a) => Ok(a),
                    Err(NotDone::Refused(e)) => Err(e),
                    Err(NotDone::Lost(e)) => {
                        tracing::debug!(%e, "a workshop action without an answer");
                        let garage = w.synced.as_ref().map(|s| &s.state.garage);
                        if let Some(wait) = w.once.lost(&mut sent, garage) {
                            self.acts.push_front(sent);
                            self.act_due = Some(Instant::now() + Duration::from_secs_f64(wait));
                            return;
                        }
                        // The garage says it, as soon as it can be read.
                        w.online = false;
                        self.answer(sent.id, Err(NO_ANSWER.into()));
                        self.workshop_round();
                        continue;
                    }
                },
            };
            // (An answer given before may be older than the garage.)
            let old = sent.replayed() && result.is_ok();
            self.answer(sent.id, result);
            if old {
                self.workshop_round();
            }
        }
    }

    /// The account page's one-time sign-in code (spec 9.2): the new session
    /// replaces the kept one, which is ended at the backend; a refused code
    /// ends the kept one too (a start from the account page never goes on
    /// as another account) and says why.
    fn sign_in_with_code(&mut self, code: &str) {
        self.publish(
            AccountState::Waiting {
                provider: None,
                linking: false,
            },
            None,
        );
        let old = self.session.take();
        let r = self.client.sign_in_with_code(code);
        if let Some(o) = &old
            && r.as_ref()
                .map_or(true, |s| s.refresh_token != o.refresh_token)
            && let Err(e) = self.client.revoke(o)
        {
            tracing::debug!(%e, "revoking the replaced sign-in failed");
        }
        match r {
            Ok(s) => {
                if old.as_ref().is_some_and(|o| o.account_id != s.account_id) {
                    self.say("account: the sign-in code's account replaces the kept one");
                }
                self.ws = None;
                self.drop_acts();
                self.rider_put = None;
                {
                    let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                    sh.workshop = WorkshopShared::default();
                    sh.rider = None;
                }
                self.finish(Ok(s), "signed in with the code");
            }
            Err(e) => {
                self.say(format!("account: {e}"));
                self.forget(Some(e.to_string()));
            }
        }
    }

    fn finish(&mut self, r: Result<Session, FlowError>, what: &str) {
        match r {
            Ok(s) => {
                let name = s.name.clone();
                self.keep(s);
                self.say(format!("account: {what} as {name}"));
                self.publish(self.signed_in_state(), None);
                self.workshop_round();
                self.rider_round();
            }
            Err(e) => {
                self.say(format!("account: {e}"));
                self.publish(self.signed_in_state(), Some(e.to_string()));
            }
        }
    }
}
