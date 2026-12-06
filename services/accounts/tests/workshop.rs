//! The workshop, the hearts ledger and the ride credits over HTTP (spec 14
//! Phase 4, 4O; Q18–Q21), end to end on the loopback interface: the apps'
//! requests, the backend, the fake Google for the sign-ins.
//!
//! Every scenario runs twice: on the memory store and on PostgreSQL
//! (`OCW_TEST_DATABASE_URL`, set by `make test-accounts` with a
//! throw-away cluster; without it the PostgreSQL runs are skipped, unless
//! `OCW_REQUIRE_POSTGRES=1` makes them fail).

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};

use ocw_account_api::START_HEARTS;
use ocw_account_api::offline::{OfflineQueue, UploadError};
use ocw_account_api::rides::{
    Device, DeviceKind, RIDE_CREDIT_CONTEXT, RIDE_CREDIT_KIND, RideAnswer, RideCredit, RideStatus,
    RideSummary,
};
use ocw_account_api::workshop::{Action, ActionAnswer, Reason, STARTER_BIKE, WorkshopState};
use ocw_accounts::AuthService;
use ocw_accounts::config::{Config, StorageKind};
use ocw_accounts::fake::{FakeGoogle, TestBrowser};
use ocw_accounts::workshop::rules::Booking;
use ocw_accounts::workshop::store::{Change, Tx};
use ocw_auth::client::{self, Callback, PendingLogin, Session};
use ocw_auth::{CLIENT_DESKTOP, Provider};
use ocw_world::manifest::{RootKeyPair, SigningKeyPair, TrustStore};

const APP: &str = "http://127.0.0.1:5999/callback";

/// The balance [`Env::fund`] gives a test that buys framesets (more than
/// the 1,000 ♥ start).
const FUNDS: i64 = 5_000;

struct Env {
    _rt: tokio::runtime::Runtime,
    svc: Arc<AuthService>,
    issuer: String,
    google: FakeGoogle,
    clock: Arc<AtomicI64>,
    browser: TestBrowser,
    root: RootKeyPair,
    server: SigningKeyPair,
}

fn real_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn seed() -> [u8; 32] {
    let mut s = [0u8; 32];
    getrandom::fill(&mut s).unwrap();
    s
}

/// The backend on `pg` (a PostgreSQL URL) or in memory.
fn env(pg: Option<&str>) -> Env {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let clock = Arc::new(AtomicI64::new(real_now()));
    let c = clock.clone();
    // The project's root key and a game server's signing key it certified.
    let root = RootKeyPair::from_seed("Test project root", seed());
    let server_seed = seed();
    let now = real_now();
    let cert = root.certify(
        "test game server",
        SigningKeyPair::public_key_of(server_seed),
        now - 86_400,
        now + 30 * 86_400,
    );
    let server = SigningKeyPair::new(server_seed, cert).unwrap();
    let trust = TrustStore::new([root.public()]);
    let pg = pg.map(str::to_owned);
    let (svc, issuer, google) = rt.block_on(async move {
        let google = FakeGoogle::start().await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer = format!("http://{}", listener.local_addr().unwrap());
        let mut cfg = Config::dev(&issuer);
        cfg.google = Some(google.config());
        cfg.rate_limit.per_minute = 10_000;
        if let Some(url) = pg {
            cfg.storage.kind = StorageKind::Postgres;
            cfg.storage.url = Some(url);
        }
        let svc = tokio::task::spawn_blocking(move || {
            AuthService::with_clock(cfg, Arc::new(move || c.load(Ordering::SeqCst)))
                .unwrap()
                .with_hearts_trust(trust)
                .with_portrait_worker(WORKER)
        })
        .await
        .unwrap();
        let svc = Arc::new(svc);
        let s = svc.clone();
        tokio::spawn(async move { ocw_accounts::serve(s, listener).await });
        (svc, issuer, google)
    });
    Env {
        _rt: rt,
        svc,
        issuer,
        google,
        clock,
        browser: TestBrowser::new(),
        root,
        server,
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into()
}

static SUBJECT: AtomicU32 = AtomicU32::new(1);

impl Env {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.issuer)
    }

    fn now(&self) -> i64 {
        self.clock.load(Ordering::SeqCst)
    }

    /// A new account (a fresh fake Google user) and its access token.
    fn sign_in(&self, name: &str) -> String {
        self.sign_in_as(&Self::new_subject(), name)
    }

    /// A fresh fake Google subject.
    fn new_subject() -> String {
        let n = SUBJECT.fetch_add(1, Ordering::SeqCst);
        format!("ws-{}-{n}-{}", std::process::id(), real_now())
    }

    /// Signs in as the Google user `sub` (again: the same account, as a
    /// second device or a repeated sign-in) and returns a new token.
    fn sign_in_as(&self, sub: &str, name: &str) -> String {
        self.google
            .set_user(sub, name, &format!("rider-{sub}@example.org"));
        let mut r = [0u8; 96];
        getrandom::fill(&mut r).unwrap();
        let p = PendingLogin::new(&r, APP, Some(Provider::Google));
        let url = p.authorize_url(&self.url("/authorize"), CLIENT_DESKTOP);
        let redirect = self.browser.open_until(&url, APP).unwrap();
        let target = redirect.strip_prefix("http://127.0.0.1:5999").unwrap();
        let Callback::Code(code) =
            client::parse_callback(target, client::LOOPBACK_PATH, &p, &self.issuer)
        else {
            panic!("no code: {redirect}");
        };
        let (s, b) = self.post_form("/token", &p.code_form(CLIENT_DESKTOP, &code));
        let t = client::parse_token_response(s, &b).unwrap();
        Session::from_response(
            &t,
            self.now(),
            &self.issuer,
            CLIENT_DESKTOP,
            Some(&p.nonce),
            None,
        )
        .unwrap()
        .access_token
    }

    fn post_form(&self, path: &str, body: &str) -> (u16, String) {
        let mut r = agent()
            .post(&self.url(path))
            .header("content-type", "application/x-www-form-urlencoded")
            .send(body)
            .unwrap();
        (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
    }

    fn get(&self, path: &str, token: Option<&str>) -> (u16, String) {
        let mut req = agent().get(&self.url(path));
        if let Some(t) = token {
            req = req.header("authorization", &format!("Bearer {t}"));
        }
        let mut r = req.call().unwrap();
        (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
    }

    fn post(
        &self,
        path: &str,
        token: Option<&str>,
        key: Option<&str>,
        body: &str,
    ) -> (u16, String) {
        let mut req = agent()
            .post(&self.url(path))
            .header("content-type", "application/json");
        if let Some(t) = token {
            req = req.header("authorization", &format!("Bearer {t}"));
        }
        if let Some(k) = key {
            req = req.header("idempotency-key", k);
        }
        let mut r = req.send(body).unwrap();
        (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
    }

    fn state(&self, token: &str) -> WorkshopState {
        let (s, b) = self.get("/workshop", Some(token));
        assert_eq!(s, 200, "{b}");
        serde_json::from_str(&b).unwrap()
    }

    fn act(&self, token: &str, key: Option<&str>, a: &Action) -> (u16, String) {
        let path = a.endpoint().path();
        self.post(path, Some(token), key, &serde_json::to_string(a).unwrap())
    }

    fn act_ok(&self, token: &str, key: &str, a: &Action) -> ActionAnswer {
        let (s, b) = self.act(token, Some(key), a);
        assert_eq!(s, 200, "{b}");
        serde_json::from_str(&b).unwrap()
    }

    fn account_of(&self, token: &str) -> String {
        self.state(token).account
    }

    /// Hearts for a test that buys dear things: a `grant` straight in the
    /// store (the account's workshop started first), so the balance is
    /// [`FUNDS`].
    fn fund(&self, token: &str) {
        let st = self.state(token);
        let more = FUNDS - st.hearts;
        self.svc
            .workshop_store()
            .transact(
                Tx {
                    account: &st.account,
                    key: None,
                    window: None,
                    now: self.now(),
                },
                &mut |_| {
                    Ok(Change {
                        bookings: vec![Booking::new(more, Reason::Grant, "test funds")],
                        ..Change::default()
                    })
                },
            )
            .unwrap();
        assert_eq!(self.state(token).hearts, FUNDS);
    }

    /// The ledger's sum equals the cached balance; never negative.
    fn assert_books(&self, token: &str) {
        let st = self.state(token);
        let sum = self.svc.workshop_store().ledger_sum(&st.account).unwrap();
        assert_eq!(sum, st.hearts, "ledger sum vs balance");
        assert!(st.hearts >= 0);
    }

    fn credit(&self, c: &RideCredit, key: &SigningKeyPair) -> (u16, String) {
        let doc = key.sign_document(RIDE_CREDIT_CONTEXT, c);
        self.post(
            "/rides/credit",
            None,
            None,
            &serde_json::to_string(&doc).unwrap(),
        )
    }

    fn summary(&self, token: &str, s: &RideSummary) -> (u16, String) {
        self.post(
            "/rides/summary",
            Some(token),
            None,
            &serde_json::to_string(s).unwrap(),
        )
    }
}

/// A plausible hour on a trainer.
fn hour_ride(id: &str, start: i64) -> RideSummary {
    let n = 3600;
    let power: Vec<u16> = (0..n)
        .map(|i| (200.0 + 70.0 * ((i as f64) / 90.0).sin()) as u16)
        .collect();
    RideSummary {
        ride_id: id.into(),
        started_unix_s: start,
        duration_s: n as u32,
        distance_m: 30_000.0,
        climb_m: 300.0,
        work_j: power.iter().map(|p| f64::from(*p)).sum(),
        weight_kg: 72.0,
        bike: None,
        devices: vec![Device {
            kind: DeviceKind::Trainer,
            name: "Test trainer".into(),
        }],
        cadence_rpm: (0..n).map(|i| 85 + (i % 11) as u16).collect(),
        heart_bpm: power.iter().map(|p| 90 + p / 4).collect(),
        power_w: power,
    }
}

fn credit_for(account: &str, ride: &str, start: i64, now: i64) -> RideCredit {
    let work_j = 600_000.0;
    let climb_m = 200.0;
    RideCredit {
        kind: RIDE_CREDIT_KIND.into(),
        account: account.into(),
        ride_id: ride.into(),
        started_unix_s: start,
        ended_unix_s: start + 3000,
        distance_m: 25_000.0,
        work_j,
        climb_m,
        hearts: ocw_core::hearts::earned(work_j, climb_m),
        bike: None,
        issued_unix_s: now,
    }
}

// ---- the scenarios --------------------------------------------------------

fn start_balance_and_base_parts(e: &Env) {
    let t = e.sign_in("Ada Rider");
    let st = e.state(&t);
    assert_eq!(st.hearts, START_HEARTS);
    assert_eq!(st.ledger.len(), 1);
    assert_eq!(st.ledger[0].reason, Reason::Start);
    assert_eq!(st.ledger[0].delta, START_HEARTS);
    // Nothing owned: the starter bikes with base parts – the folding one
    // on the stand, every other profile's on the wall (the user,
    // 2026-12-05: "show all the other bikes from the beginning") – the
    // base kit.
    assert_eq!(st.garage.bikes.len(), ocw_core::ProfileId::ALL.len());
    assert!(
        st.garage
            .bikes
            .iter()
            .all(|b| b.starter && b.parts.is_empty())
    );
    assert_eq!(st.garage.active, STARTER_BIKE);
    assert!(st.garage.items.is_empty() && st.garage.kit.is_empty());
    assert_eq!(st.garage.rider, "Ada Rider");
    // The start is booked once.
    let again = e.state(&t);
    assert_eq!((again.hearts, again.ledger.len()), (START_HEARTS, 1));
    e.assert_books(&t);
    // 1,000 ♥ do not buy a frameset (2,839 ♥).
    let (s, b) = e.act(
        &t,
        Some("k-dear"),
        &Action::BuyBike {
            frame: "frame.road.upper".into(),
            with: vec![],
        },
    );
    assert_eq!(s, 409, "{b}");
    e.fund(&t);
    // A frameset comes with its base parts: one item, a complete bike.
    let a = e.act_ok(
        &t,
        "k-bike",
        &Action::BuyBike {
            frame: "frame.road.upper".into(),
            with: vec![],
        },
    );
    let bike = a.bike.unwrap();
    assert_eq!(a.hearts, FUNDS - 2839);
    let b = a.garage.bikes.iter().find(|b| b.id == bike).unwrap();
    assert_eq!(b.parts.len(), 1);
    // No bearer, no workshop.
    assert_eq!(e.get("/workshop", None).0, 401);
}

fn buying_selling_and_idempotency(e: &Env) {
    let t = e.sign_in("Bea Climber");
    e.fund(&t);
    let buy = Action::BuyBike {
        frame: "frame.road.mid".into(),
        with: vec!["wheels.road-alloy.entry".into()],
    };
    // A purchase needs a key.
    assert_eq!(e.act(&t, None, &buy).0, 400);
    let a = e.act_ok(&t, "k1", &buy);
    assert_eq!(a.paid, 1390 + 299);
    assert_eq!(a.hearts, FUNDS - 1689);
    // The same request again: the first answer, nothing booked twice.
    let again = e.act_ok(&t, "k1", &buy);
    assert_eq!(again.hearts, a.hearts);
    assert_eq!(again.bike, a.bike);
    let st = e.state(&t);
    assert_eq!(st.hearts, FUNDS - 1689);
    assert_eq!(st.garage.bikes.len(), ocw_core::ProfileId::ALL.len() + 1);
    let purchases = st
        .ledger
        .iter()
        .filter(|l| l.reason == Reason::Purchase)
        .count();
    assert_eq!(purchases, 2, "frame and wheels, once");
    // The key with another request is refused.
    let other = Action::BuyPart {
        bike: STARTER_BIKE.into(),
        part: "tyres.road.race".into(),
    };
    assert_eq!(e.act(&t, Some("k1"), &other).0, 422);
    // Wrong endpoint.
    let (s, _) = e.post(
        "/workshop/sell",
        Some(&t),
        Some("k2"),
        &serde_json::to_string(&other).unwrap(),
    );
    assert_eq!(s, 400);
    // Kit: worn at once.
    let k = e.act_ok(
        &t,
        "k3",
        &Action::BuyPart {
            bike: STARTER_BIKE.into(),
            part: "helmet.aero-road.top".into(),
        },
    );
    assert!(k.garage.kit.contains_key("helmet"));
    // Select and paint (no key needed, no hearts).
    let bike = a.bike.clone().unwrap();
    let (s, b) = e.act(&t, None, &Action::Select { bike: bike.clone() });
    assert_eq!(s, 200, "{b}");
    // Sell the new bike, unridden: everything back.
    let sold = e.act_ok(&t, "k4", &Action::SellBike { bike: bike.clone() });
    assert_eq!(sold.refund, 1689);
    assert_eq!(sold.garage.active, STARTER_BIKE);
    assert_eq!(sold.hearts, FUNDS - 268);
    // Selling it again: not found, nothing changes.
    assert_eq!(e.act(&t, Some("k5"), &Action::SellBike { bike }).0, 404);
    // The starter bike is not for sale.
    assert_eq!(
        e.act(
            &t,
            Some("k6"),
            &Action::SellBike {
                bike: STARTER_BIKE.into()
            }
        )
        .0,
        422
    );
    e.assert_books(&t);
}

fn balance_never_negative(e: &Env) {
    let t = e.sign_in("Cleo Sprinter");
    let (s, b) = e.act(
        &t,
        Some("too-much"),
        &Action::BuyBike {
            frame: "frame.tt.top".into(),
            with: vec![],
        },
    );
    assert_eq!(s, 409, "{b}");
    assert!(b.contains("insufficient_hearts"));
    assert_eq!(e.state(&t).hearts, START_HEARTS);
    e.fund(&t);
    // Eight purchases at once of 1,390 ♥ each: three fit in 5,000 ♥.
    let ok = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..8)
            .map(|i| {
                let t = t.clone();
                sc.spawn(move || {
                    e.act(
                        &t,
                        Some(&format!("race-{i}")),
                        &Action::BuyBike {
                            frame: "frame.road.mid".into(),
                            with: vec![],
                        },
                    )
                    .0
                })
            })
            .collect();
        hs.into_iter()
            .map(|h| h.join().unwrap())
            .filter(|s| *s == 200)
            .count()
    });
    assert_eq!(ok, 3);
    assert_eq!(e.state(&t).hearts, FUNDS - 3 * 1390);
    e.assert_books(&t);
}

fn signed_server_credits(e: &Env) {
    let t = e.sign_in("Dana Tempo");
    let account = e.account_of(&t);
    let now = e.now();
    let c = credit_for(&account, "ride-1", now - 3600, now);
    let (s, b) = e.credit(&c, &e.server);
    assert_eq!(s, 200, "{b}");
    let a: RideAnswer = serde_json::from_str(&b).unwrap();
    assert_eq!(a.status, RideStatus::Credited);
    assert_eq!(a.hearts, c.hearts);
    assert_eq!(a.balance, START_HEARTS + i64::from(c.hearts));
    // Sent again: the first answer, credited once.
    let (s, b) = e.credit(&c, &e.server);
    assert_eq!(s, 200, "{b}");
    let r: RideAnswer = serde_json::from_str(&b).unwrap();
    assert!(r.repeated);
    assert_eq!(e.state(&t).hearts, START_HEARTS + i64::from(c.hearts));
    // A server whose key no trusted root certified: refused.
    let rogue_root = RootKeyPair::from_seed("Rogue root", seed());
    let rs = seed();
    let rogue = SigningKeyPair::new(
        rs,
        rogue_root.certify(
            "rogue",
            SigningKeyPair::public_key_of(rs),
            now - 10,
            now + 86_400,
        ),
    )
    .unwrap();
    let (s, b) = e.credit(&credit_for(&account, "ride-2", now - 7200, now), &rogue);
    assert_eq!(s, 403, "{b}");
    assert!(b.contains("untrusted_server"));
    // Unsigned / tampered: refused.
    let doc = e.server.sign_document(
        RIDE_CREDIT_CONTEXT,
        &credit_for(&account, "ride-3", now - 9000, now),
    );
    let tampered = serde_json::to_string(&doc)
        .unwrap()
        .replace("\"ride-3\"", "\"ride-4\"");
    assert_eq!(e.post("/rides/credit", None, None, &tampered).0, 403);
    assert_eq!(e.post("/rides/credit", None, None, "{}").0, 400);
    // Hearts the work does not earn: refused.
    let mut greedy = credit_for(&account, "ride-5", now - 12_000, now);
    greedy.hearts += 100;
    assert_eq!(e.credit(&greedy, &e.server).0, 422);
    // Another root's server and the trusted one: the trusted one counts.
    assert!(e.root.public().key_id != rogue_root.public().key_id);
    // An unknown account.
    assert_eq!(
        e.credit(
            &credit_for("no-such-account", "r", now - 100, now),
            &e.server
        )
        .0,
        404
    );
    assert_eq!(e.state(&t).hearts, START_HEARTS + i64::from(c.hearts));
    e.assert_books(&t);
}

fn summaries_and_plausibility(e: &Env) {
    let t = e.sign_in("Eli Rouleur");
    let now = e.now();
    // A plausible hour: credited.
    let s1 = hour_ride("app-ride-1", now - 4 * 3600);
    let (st, b) = e.summary(&t, &s1);
    assert_eq!(st, 200, "{b}");
    let a: RideAnswer = serde_json::from_str(&b).unwrap();
    assert_eq!(a.status, RideStatus::Credited, "{a:?}");
    let earned = ocw_core::hearts::earned(s1.work_j, s1.climb_m);
    assert_eq!(a.hearts, earned);
    // A power spike: held for review, no hearts.
    let mut s2 = hour_ride("app-ride-2", now - 8 * 3600);
    s2.power_w[100] = 2400;
    s2.work_j = s2.power_w.iter().map(|p| f64::from(*p)).sum();
    let a: RideAnswer = serde_json::from_str(&e.summary(&t, &s2).1).unwrap();
    assert_eq!(a.status, RideStatus::Flagged);
    assert_eq!(a.hearts, 0);
    assert!(!a.reasons.is_empty());
    // Virtual power: refused.
    let mut s3 = hour_ride("app-ride-3", now - 12 * 3600);
    s3.devices[0].kind = DeviceKind::Virtual;
    let a: RideAnswer = serde_json::from_str(&e.summary(&t, &s3).1).unwrap();
    assert_eq!(a.status, RideStatus::Refused);
    // The same hour sent under another id: overlaps, refused.
    let mut s4 = s1.clone();
    s4.ride_id = "app-ride-1-again".into();
    let a: RideAnswer = serde_json::from_str(&e.summary(&t, &s4).1).unwrap();
    assert_eq!(a.status, RideStatus::Refused);
    assert!(a.reasons.iter().any(|r| r.contains("overlaps")), "{a:?}");
    // The first summary again: answered before, not credited twice.
    let a: RideAnswer = serde_json::from_str(&e.summary(&t, &s1).1).unwrap();
    assert!(a.repeated);
    assert_eq!(e.state(&t).hearts, START_HEARTS + i64::from(earned));
    // Signed in only; a malformed body.
    assert_eq!(e.post("/rides/summary", None, None, "{}").0, 401);
    assert_eq!(e.post("/rides/summary", Some(&t), None, "{").0, 400);
    // The ride made the starter's parts ridden: a part bought and ridden
    // sells for half.
    let w = e.act_ok(
        &t,
        "w",
        &Action::BuyPart {
            bike: STARTER_BIKE.into(),
            part: "computer.top".into(),
        },
    );
    let mut s5 = hour_ride("app-ride-5", now - 2 * 3600 + 1);
    s5.duration_s = 1200;
    s5.power_w.truncate(1200);
    s5.cadence_rpm.truncate(1200);
    s5.heart_bpm.truncate(1200);
    s5.work_j = s5.power_w.iter().map(|p| f64::from(*p)).sum();
    s5.distance_m = 10_000.0;
    s5.climb_m = 50.0;
    let a: RideAnswer = serde_json::from_str(&e.summary(&t, &s5).1).unwrap();
    assert_eq!(a.status, RideStatus::Credited, "{a:?}");
    let sold = e.act_ok(
        &t,
        "sw",
        &Action::Sell {
            item: w.item.unwrap(),
        },
    );
    assert_eq!(sold.refund, 660 / 2);
    e.assert_books(&t);
}

fn offline_queue_uploads_once(e: &Env) {
    let t = e.sign_in("Fay Descender");
    let now = e.now();
    let mut q = OfflineQueue::default();
    q.push(hour_ride("offline-1", now - 30 * 3600));
    q.push(hour_ride("offline-2", now - 26 * 3600));
    let online = std::sync::atomic::AtomicBool::new(false);
    let send = |s: &RideSummary| -> Result<RideAnswer, UploadError> {
        if !online.load(Ordering::SeqCst) {
            return Err(UploadError::Offline("no network".into()));
        }
        let (st, b) = e.summary(&t, s);
        match st {
            200 => Ok(serde_json::from_str(&b).unwrap()),
            401 => Err(UploadError::SignedOut),
            s if s >= 500 => Err(UploadError::Offline(b)),
            _ => Err(UploadError::Rejected(b)),
        }
    };
    // Offline: nothing leaves the queue, nothing is credited.
    let r = q.upload(send);
    assert_eq!((r.kept, r.answers.len()), (2, 0));
    assert_eq!(e.state(&t).hearts, START_HEARTS);
    // Online: both credited, the queue empty.
    online.store(true, Ordering::SeqCst);
    let r = q.upload(send);
    assert_eq!(r.answers.len(), 2);
    assert!(r.answers.iter().all(|a| a.status == RideStatus::Credited));
    assert!(q.is_empty());
    let after = e.state(&t).hearts;
    let each = ocw_core::hearts::earned(hour_ride("x", 0).work_j, hour_ride("x", 0).climb_m);
    assert_eq!(after, START_HEARTS + 2 * i64::from(each));
    // The answer got lost and the app sends the ride again: no change.
    q.push(hour_ride("offline-1", now - 30 * 3600));
    let r = q.upload(send);
    assert!(r.answers[0].repeated);
    assert_eq!(e.state(&t).hearts, after);
    e.assert_books(&t);
}

fn export_and_deletion(e: &Env) {
    let t = e.sign_in("Gil Puncheur");
    e.act_ok(
        &t,
        "x",
        &Action::BuyPart {
            bike: STARTER_BIKE.into(),
            part: "socks.tall.entry".into(),
        },
    );
    let (s, b) = e.get("/account/export", Some(&t));
    assert_eq!(s, 200, "{b}");
    let v: serde_json::Value = serde_json::from_str(&b).unwrap();
    assert_eq!(v["modules"]["workshop"]["hearts"], START_HEARTS - 20);
    let account = e.account_of(&t);
    let mut r = agent()
        .delete(&e.url("/account"))
        .header("authorization", &format!("Bearer {t}"))
        .call()
        .unwrap();
    assert_eq!(
        r.status().as_u16(),
        204,
        "{}",
        r.body_mut().read_to_string().unwrap()
    );
    assert!(
        e.svc
            .workshop_store()
            .ledger(&account, 10)
            .unwrap()
            .is_empty()
    );
}

impl Env {
    fn put(&self, path: &str, token: &str, body: &str) -> (u16, String) {
        let mut r = agent()
            .put(&self.url(path))
            .header("content-type", "application/json")
            .header("authorization", &format!("Bearer {token}"))
            .send(body)
            .unwrap();
        (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
    }
}

/// The ride's damage kept with the account and repaired over HTTP (4O
/// part 4): `/workshop/garage` keeps it, `/workshop/repair` charges the
/// local rule's price, once per idempotency key.
fn damage_and_repairs(e: &Env) {
    let t = e.sign_in("Hal Headwind");
    let damage = Action::Damage {
        bike: STARTER_BIKE.into(),
        condition: [("rear_wheel".to_string(), 500)].into(),
        injury: Some(ocw_account_api::workshop::Injury {
            condition_pm: 800,
            at_unix: e.now(),
        }),
    };
    e.act_ok(&t, "d1", &damage);
    let st = e.state(&t);
    let bike = st.garage.bike(STARTER_BIKE).unwrap();
    assert_eq!(bike.condition.get("rear_wheel"), Some(&500));
    assert_eq!(st.garage.injury.map(|i| i.condition_pm), Some(800));
    let repair = Action::Repair {
        bike: STARTER_BIKE.into(),
        part: Some("rear_wheel".into()),
    };
    let (s, _) = e.act(&t, None, &repair);
    assert_eq!(s, 400, "a repair needs an idempotency key");
    let a = e.act_ok(&t, "r1", &repair);
    assert!(
        a.paid > 0 && a.hearts == START_HEARTS - i64::from(a.paid),
        "{a:?}"
    );
    // The same key again: the first answer, nothing charged twice.
    let again = e.act_ok(&t, "r1", &repair);
    assert_eq!(again.hearts, a.hearts);
    let st = e.state(&t);
    assert!(st.garage.bike(STARTER_BIKE).unwrap().condition.is_empty());
    assert!(st.ledger.iter().any(|l| l.reason == Reason::Repair));
    let (s, b) = e.act(&t, Some("r2"), &repair);
    assert!(s >= 400 && b.contains("needs no repair"), "{s} {b}");
    e.assert_books(&t);
}

/// The portrait worker's token in the tests (spec 9.2.1 P4).
const WORKER: &str = "test-portrait-worker-token-0123456789abcdef";

impl Env {
    /// A `PUT` with an optional `If-Match`: (status, body, `ETag`).
    fn put_if(
        &self,
        path: &str,
        token: &str,
        body: &str,
        if_match: Option<&str>,
    ) -> (u16, String, Option<String>) {
        let mut req = agent()
            .put(&self.url(path))
            .header("content-type", "application/json")
            .header("authorization", &format!("Bearer {token}"));
        if let Some(m) = if_match {
            req = req.header("if-match", m);
        }
        let mut r = req.send(body).unwrap();
        let etag = r
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        (
            r.status().as_u16(),
            r.body_mut().read_to_string().unwrap(),
            etag,
        )
    }

    /// A `GET` with headers: (status, headers, body bytes).
    fn fetch(&self, url: &str, headers: &[(&str, &str)]) -> (u16, ureq::http::HeaderMap, Vec<u8>) {
        let mut req = agent().get(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let mut r = req.call().unwrap();
        let h = r.headers().clone();
        (r.status().as_u16(), h, r.body_mut().read_to_vec().unwrap())
    }

    /// The worker's `GET /internal/portrait/next` (204: none).
    fn next_job(&self) -> Option<ocw_account_api::portrait::PortraitJob> {
        let (s, _, b) = self.fetch(
            &self.url("/internal/portrait/next"),
            &[("authorization", &format!("Bearer {WORKER}"))],
        );
        match s {
            204 => None,
            200 => Some(serde_json::from_slice(&b).unwrap()),
            s => panic!("{s} {}", String::from_utf8_lossy(&b)),
        }
    }

    fn portrait(&self, token: &str) -> ocw_account_api::portrait::PortraitState {
        let (s, b) = self.get("/account/portrait", Some(token));
        assert_eq!(s, 200, "{b}");
        serde_json::from_str(&b).unwrap()
    }

    fn advance(&self, secs: i64) {
        self.clock.fetch_add(secs, Ordering::SeqCst);
    }
}

/// A PNG's signature and `IHDR` of `size` (what the service checks; the
/// rest is the worker's real image).
fn fake_png(size: u32, fill: u8) -> Vec<u8> {
    let mut p = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
    p.extend_from_slice(b"IHDR");
    p.extend_from_slice(&size.to_be_bytes());
    p.extend_from_slice(&size.to_be_bytes());
    p.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    p.extend(std::iter::repeat_n(fill, 64));
    p
}

fn upload_of(hash: &str, sizes: [u32; 3]) -> String {
    use base64::Engine;
    let b = base64::engine::general_purpose::STANDARD;
    serde_json::to_string(&ocw_account_api::portrait::PortraitUpload {
        hash: hash.into(),
        png_512: b.encode(fake_png(sizes[0], 1)),
        png_128: b.encode(fake_png(sizes[1], 2)),
        png_64: b.encode(fake_png(sizes[2], 3)),
        render_ms: 1234,
    })
    .unwrap()
}

/// Rider revisions over HTTP (spec 9.2.1 P3): the `ETag` grows with every
/// save; a stale `If-Match` is refused (412 `stale`) with the account's
/// rider; a `PUT` without one keeps working (older apps: last write wins);
/// two devices saving at once over the same revision – one is kept, the
/// other told; the name rules still apply.
fn rider_revisions_and_two_devices(e: &Env) {
    let sub = Env::new_subject();
    let phone = e.sign_in_as(&sub, "Kim Revision");
    let laptop = e.sign_in_as(&sub, "Kim Revision");
    let name = format!("Kim R{}", SUBJECT.load(Ordering::SeqCst));
    let doc = |hair: &str, jersey: &str| {
        serde_json::json!({
            "name": name,
            "rider": {"name": name, "weight_kg": 64.0, "hair_style": hair, "jersey_color": jersey},
        })
        .to_string()
    };
    // The first rider (no If-Match): revision 1.
    let (s, b, tag) = e.put_if("/account/rider", &phone, &doc("bob", "#C62828"), None);
    assert_eq!(s, 200, "{b}");
    assert_eq!(tag.as_deref(), Some("\"r1\""));
    let r: ocw_account_api::rider::RiderDoc = serde_json::from_str(&b).unwrap();
    assert_eq!(r.revision, 1);
    // Both devices read it.
    let (s, h, _) = e.fetch(
        &e.url("/account/rider"),
        &[("authorization", &format!("Bearer {laptop}"))],
    );
    assert_eq!(s, 200);
    assert_eq!(h.get("etag").unwrap(), "\"r1\"");
    // The phone saves over r1: kept, r2.
    let (s, b, tag) = e.put_if(
        "/account/rider",
        &phone,
        &doc("bun", "#C62828"),
        Some("\"r1\""),
    );
    assert_eq!((s, tag.as_deref()), (200, Some("\"r2\"")), "{b}");
    // The laptop's change over r1 is stale: 412 with the account's rider.
    let (s, b, tag) = e.put_if(
        "/account/rider",
        &laptop,
        &doc("bob", "#1565C0"),
        Some("\"r1\""),
    );
    assert_eq!(s, 412, "{b}");
    assert_eq!(tag.as_deref(), Some("\"r2\""));
    let st: ocw_account_api::rider::Stale = serde_json::from_str(&b).unwrap();
    assert_eq!(st.error, "stale");
    assert_eq!(st.rider.revision, 2);
    assert_eq!(st.rider.rider["hair_style"], "bun");
    // The laptop merges (its jersey, the phone's hair) and saves over r2.
    let (s, b, tag) = e.put_if(
        "/account/rider",
        &laptop,
        &doc("bun", "#1565C0"),
        Some("\"r2\""),
    );
    assert_eq!((s, tag.as_deref()), (200, Some("\"r3\"")), "{b}");
    // An older app without If-Match: last write wins, the revision grows.
    let (s, b, tag) = e.put_if("/account/rider", &phone, &doc("bun", "#1565C0"), None);
    assert_eq!((s, tag.as_deref()), (200, Some("\"r4\"")), "{b}");
    // The name rules still apply over the right revision.
    let bad =
        serde_json::json!({"name": "x", "rider": {"name": "x", "weight_kg": 64.0}}).to_string();
    let (s, _, _) = e.put_if("/account/rider", &phone, &bad, Some("\"r4\""));
    assert_eq!(s, 400);
    // Two devices at the very same moment over r4: one kept, one stale.
    let results: Vec<u16> = std::thread::scope(|sc| {
        let hs: Vec<_> = [(&phone, "afro"), (&laptop, "pixie")]
            .into_iter()
            .map(|(t, hair)| {
                let body = doc(hair, "#1565C0");
                sc.spawn(move || e.put_if("/account/rider", t, &body, Some("\"r4\"")).0)
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut sorted = results.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, [200, 412], "{results:?}");
    let (_, b) = e.get("/account/rider", Some(&phone));
    let now: ocw_account_api::rider::RiderDoc = serde_json::from_str(&b).unwrap();
    assert_eq!(now.revision, 5);
    // The browser app may send If-Match (CORS preflight).
    let r = agent().options(&e.url("/account/rider")).call().unwrap();
    let allow = r
        .headers()
        .get("access-control-allow-headers")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(allow.contains("if-match"), "{allow}");
}

/// The portrait over HTTP (spec 9.2.1 P2, P4): the drawing at once (SVG,
/// small, no script), the render queued with the debounce and handed to
/// the worker only on the loopback with its token (never through the
/// proxy), the PNGs checked (type, size) and served immutable with CORP,
/// CORS `*` and nosniff; a new look is a new name (the old one 404), one
/// render a minute per account; the export holds the PNGs; deleted with
/// the account.
fn portraits_over_http(e: &Env) {
    let t = e.sign_in("Lou Portrait");
    let name = format!("Lou P{}", SUBJECT.load(Ordering::SeqCst));
    let doc = |hair: &str| {
        serde_json::json!({
            "name": name,
            "rider": {"name": name, "weight_kg": 70.0, "hair_style": hair, "jersey_color": "#2E7D32"},
        })
        .to_string()
    };
    let (s, b, _) = e.put_if("/account/rider", &t, &doc("bun"), None);
    assert_eq!(s, 200, "{b}");
    let p = e.portrait(&t);
    assert_eq!(p.kind, ocw_account_api::portrait::PortraitKind::Drawing);
    assert!(p.rendering && !p.public && !p.helmet, "{p:?}");
    assert!(
        p.url_64.ends_with(&format!("{}-64.svg", p.hash)),
        "{}",
        p.url_64
    );
    assert!(p.url_512.starts_with(&e.url("/p/")));
    assert!(!p.public_id.is_empty() && !p.url_512.contains(&e.account_of(&t)));
    // The drawing: the current look's, with the file headers.
    let (s, h, svg) = e.fetch(&p.url_64, &[]);
    assert_eq!(s, 200);
    assert_eq!(h.get("content-type").unwrap(), "image/svg+xml");
    assert_eq!(
        h.get("cache-control").unwrap(),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(
        h.get("cross-origin-resource-policy").unwrap(),
        "cross-origin"
    );
    assert_eq!(h.get("access-control-allow-origin").unwrap(), "*");
    assert_eq!(h.get("x-content-type-options").unwrap(), "nosniff");
    let svg = String::from_utf8(svg).unwrap();
    assert!(svg.starts_with("<svg") && svg.len() <= 8192 && !svg.contains("<script"));
    // No PNG yet; unknown ids and names 404.
    let png_url = p.url_512.clone();
    assert!(png_url.ends_with(".svg"));
    let png_url = png_url.replace("-512.svg", "-512.png");
    assert_eq!(e.fetch(&png_url, &[]).0, 404);
    assert_eq!(
        e.fetch(&e.url("/p/nobody/0123456789abcdef-64.svg"), &[]).0,
        404
    );
    assert_eq!(
        e.fetch(&p.url_64.replace(&p.hash, "0123456789abcdef"), &[])
            .0,
        404
    );
    // The worker's door: the token, the loopback, never through the proxy.
    let next = e.url("/internal/portrait/next");
    assert_eq!(e.fetch(&next, &[]).0, 403, "no token");
    assert_eq!(
        e.fetch(
            &next,
            &[(
                "authorization",
                "Bearer wrong-token-wrong-token-wrong-token"
            )]
        )
        .0,
        403
    );
    assert_eq!(
        e.fetch(
            &next,
            &[
                ("authorization", &format!("Bearer {WORKER}")),
                ("x-forwarded-for", "198.51.100.7")
            ]
        )
        .0,
        403,
        "through the proxy"
    );
    // The debounce: nothing within 10 s of the change.
    assert!(e.next_job().is_none());
    e.advance(11);
    let job = e.next_job().expect("a job after the debounce");
    assert_eq!(job.hash, p.hash);
    assert_eq!(job.rider["hair_style"], "bun");
    assert!(job.kit.iter().any(|k| k == "helmet-off"), "{:?}", job.kit);
    assert!(e.next_job().is_none(), "one at a time");
    // A wrong size is refused; the right one kept.
    let put = |body: &str, job: &str, extra: Option<(&str, &str)>| {
        let mut req = agent()
            .put(&e.url(&format!("/internal/portrait/{job}")))
            .header("authorization", &format!("Bearer {WORKER}"))
            .header("content-type", "application/json");
        if let Some((k, v)) = extra {
            req = req.header(k, v);
        }
        let mut r = req.send(body).unwrap();
        (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
    };
    let (s, _) = put(
        &upload_of(&job.hash, [512, 128, 64]),
        &job.job,
        Some(("x-forwarded-for", "198.51.100.7")),
    );
    assert_eq!(s, 403);
    let (s, b) = put(&upload_of(&job.hash, [256, 128, 64]), &job.job, None);
    assert_eq!(s, 400, "{b}");
    let (s, b) = put(&upload_of(&job.hash, [512, 128, 64]), &job.job, None);
    assert_eq!(s, 200, "{b}");
    let (s, _) = put(&upload_of(&job.hash, [512, 128, 64]), &job.job, None);
    assert_eq!(s, 409, "the job is done");
    let p2 = e.portrait(&t);
    assert_eq!(p2.kind, ocw_account_api::portrait::PortraitKind::Rendered);
    assert!(!p2.rendering && p2.url_512.ends_with(&format!("{}-512.png", p.hash)));
    let (s, h, png) = e.fetch(&p2.url_512, &[]);
    assert_eq!(s, 200);
    assert_eq!(h.get("content-type").unwrap(), "image/png");
    assert_eq!(png, fake_png(512, 1));
    assert_eq!(e.fetch(&p2.url_64, &[]).2, fake_png(64, 3));
    // A new look: a new name; the old PNG is 404, the drawing shows.
    let (s, b, _) = e.put_if("/account/rider", &t, &doc("afro"), None);
    assert_eq!(s, 200, "{b}");
    let p3 = e.portrait(&t);
    assert_ne!(p3.hash, p.hash);
    assert_eq!(p3.kind, ocw_account_api::portrait::PortraitKind::Drawing);
    assert_eq!(e.fetch(&p2.url_512, &[]).0, 404, "the old look");
    // One render a minute per account: the debounce passed, the minute not.
    e.advance(11);
    assert!(e.next_job().is_none(), "at most one a minute");
    e.advance(50);
    let job = e.next_job().expect("after the minute");
    assert_eq!(job.hash, p3.hash);
    let (s, _) = put(&upload_of(&job.hash, [512, 128, 64]), &job.job, None);
    assert_eq!(s, 200);
    // The export holds the PNGs.
    let (s, b) = e.get("/account/export", Some(&t));
    assert_eq!(s, 200);
    let v: serde_json::Value = serde_json::from_str(&b).unwrap();
    assert_eq!(
        v["modules"]["portrait"]["rendered"]["hash"],
        p3.hash.as_str()
    );
    assert!(
        v["modules"]["portrait"]["rendered"]["png_512"]
            .as_str()
            .unwrap()
            .len()
            > 40
    );
    // Gone with the account.
    let url = e.portrait(&t).url_512;
    assert_eq!(e.fetch(&url, &[]).0, 200);
    let r = agent()
        .delete(&e.url("/account"))
        .header("authorization", &format!("Bearer {t}"))
        .call()
        .unwrap();
    assert_eq!(r.status().as_u16(), 204);
    assert_eq!(e.fetch(&url, &[]).0, 404, "deleted with the account");
}

/// The rider of an account (4O W5b): none at first, kept with its name
/// checked and unique on the backend, the account's name follows it (the
/// next token carries it), in the export, gone with the account.
fn rider_of_the_account(e: &Env) {
    let t = e.sign_in("Ines Echelon");
    let (s, _) = e.get("/account/rider", Some(&t));
    assert_eq!(s, 404, "no rider yet");
    let doc = |name: &str| {
        serde_json::json!({
            "name": name,
            "rider": {"name": "old", "weight_kg": 61.5, "height_cm": 168.0, "skin": 4},
        })
        .to_string()
    };
    let name = format!("Ines E{}", SUBJECT.load(Ordering::SeqCst));
    let (s, b) = e.put("/account/rider", &t, &doc(&format!("  {name} ")));
    assert_eq!(s, 200, "{b}");
    let kept: ocw_account_api::rider::RiderDoc = serde_json::from_str(&b).unwrap();
    assert_eq!(kept.name, name, "trimmed");
    assert_eq!(kept.rider["name"], name.as_str());
    assert_eq!(kept.rider["skin"], 4);
    let (s, b) = e.get("/account/rider", Some(&t));
    assert_eq!(s, 200, "{b}");
    assert!(b.contains("61.5"));
    let account = e.account_of(&t);
    assert_eq!(
        e.svc.store().account(&account).unwrap().display_name,
        name,
        "the account's name follows"
    );
    // Another account cannot take it (any case); a bad name is refused.
    let t2 = e.sign_in("Jun Breakaway");
    let (s, b) = e.put("/account/rider", &t2, &doc(&name.to_uppercase()));
    assert_eq!(s, 409, "{b}");
    assert!(b.contains("taken"));
    let (s, _) = e.put("/account/rider", &t2, &doc("x"));
    assert_eq!(s, 400, "too short");
    let (s, _) = e.put("/account/rider", &t2, "[1]");
    assert_eq!(s, 400);
    // In the export; gone with the account (the name free again).
    let (s, b) = e.get("/account/export", Some(&t));
    assert_eq!(s, 200);
    let v: serde_json::Value = serde_json::from_str(&b).unwrap();
    assert_eq!(v["modules"]["rider"]["name"], name.as_str());
    let r = agent()
        .delete(&e.url("/account"))
        .header("authorization", &format!("Bearer {t}"))
        .call()
        .unwrap();
    assert_eq!(r.status().as_u16(), 204);
    let (s, b) = e.put("/account/rider", &t2, &doc(&name));
    assert_eq!(s, 200, "{b}");
}

/// A new account (the user, 2026-12-01: "make the default bike for a new
/// rider the foldable bike. give him 1000 hearts as a start"): the folding
/// bike on the stand and one `start` entry of 1,000 ♥ – once, however
/// often the rider signs in again and the workshop is fetched, retries
/// included.
fn a_new_account_gets_the_folding_bike_and_1000_hearts_once(e: &Env) {
    let sub = Env::new_subject();
    let t = e.sign_in_as(&sub, "Kai Cadence");
    let st = e.state(&t);
    assert_eq!(st.hearts, 1_000);
    assert_eq!(st.garage.active, STARTER_BIKE);
    let bike = st.garage.bike(STARTER_BIKE).unwrap();
    assert_eq!(bike.profile, "folding");
    assert!(bike.starter && bike.parts.is_empty());
    assert_eq!(bike.paint.as_deref(), Some("#6FB3E0"), "its sky blue");
    // Signed in again (another token, the same account), fetched in
    // parallel as retries would: still one start.
    let t2 = e.sign_in_as(&sub, "Kai Cadence");
    assert_eq!(e.account_of(&t2), st.account);
    std::thread::scope(|sc| {
        for tok in [&t, &t2, &t, &t2] {
            sc.spawn(move || assert_eq!(e.state(tok).hearts, 1_000));
        }
    });
    let st = e.state(&t2);
    let starts: Vec<_> = st
        .ledger
        .iter()
        .filter(|l| l.reason == Reason::Start)
        .collect();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].delta, 1_000);
    assert_eq!(st.hearts, 1_000);
    e.assert_books(&t2);
}

/// What the rider buys and equips is the account's (4O): a purchase is a
/// server action that debits the ledger and adds the item, equipping and
/// the bike on the stand are kept, and a second device signing in to the
/// same account sees the same items, worn kit, bikes, parts and hearts –
/// and the rider with its folding bike.
fn a_second_device_sees_the_same_workshop(e: &Env) {
    let sub = Env::new_subject();
    let a = e.sign_in_as(&sub, "Lea Lanterne");
    assert_eq!(e.state(&a).hearts, 1_000);
    // Device A: a bike computer for the folding bike (660 ♥) and a cap
    // (30 ♥, worn at once).
    let computer = e.act_ok(
        &a,
        "a-computer",
        &Action::BuyPart {
            bike: STARTER_BIKE.into(),
            part: "computer.top".into(),
        },
    );
    assert_eq!(computer.paid, 660);
    assert_eq!(computer.hearts, 1_000 - 660);
    let cap = e.act_ok(
        &a,
        "a-cap",
        &Action::BuyPart {
            bike: STARTER_BIKE.into(),
            part: "cap.cotton.entry".into(),
        },
    );
    assert_eq!(cap.hearts, 1_000 - 690);
    assert!(cap.garage.kit.contains_key("cap"), "worn");
    // Take the computer off and put it on again: kept on the account.
    let item = computer.item.unwrap();
    let (s, b) = e.act(
        &a,
        None,
        &Action::Unequip {
            bike: STARTER_BIKE.into(),
            slot: "computer".into(),
        },
    );
    assert_eq!(s, 200, "{b}");
    assert!(
        !e.state(&a)
            .garage
            .bike(STARTER_BIKE)
            .unwrap()
            .parts
            .contains_key("computer")
    );
    let (s, b) = e.act(
        &a,
        None,
        &Action::Equip {
            bike: STARTER_BIKE.into(),
            item,
        },
    );
    assert_eq!(s, 200, "{b}");
    // The ledger has the start and both purchases.
    let purchases: i64 = e
        .state(&a)
        .ledger
        .iter()
        .filter(|l| l.reason == Reason::Purchase)
        .map(|l| l.delta)
        .sum();
    assert_eq!(purchases, -690);
    e.assert_books(&a);
    // The rider, kept by device A.
    let name = format!("Lea L{}", SUBJECT.load(Ordering::SeqCst));
    let doc = serde_json::json!({
        "name": name,
        "rider": {"name": name, "weight_kg": 58.0, "bike": "folding"},
    })
    .to_string();
    let (s, b) = e.put("/account/rider", &a, &doc);
    assert_eq!(s, 200, "{b}");
    let on_a = e.state(&a);
    // Device B: a new sign-in to the same account.
    let b_tok = e.sign_in_as(&sub, "Lea Lanterne");
    let on_b = e.state(&b_tok);
    assert_eq!(on_b.account, on_a.account);
    assert_eq!(on_b.hearts, 310);
    assert_eq!(on_b.garage, on_a.garage, "the same garage");
    let bike = on_b.garage.bike(STARTER_BIKE).unwrap();
    assert_eq!(bike.profile, "folding");
    assert_eq!(bike.parts.get("computer"), Some(&item), "equipped");
    assert_eq!(on_b.garage.items.len(), 2);
    assert!(on_b.garage.kit.contains_key("cap"));
    let (s, body) = e.get("/account/rider", Some(&b_tok));
    assert_eq!(s, 200, "{body}");
    let r: ocw_account_api::rider::RiderDoc = serde_json::from_str(&body).unwrap();
    assert_eq!(r.rider["bike"], "folding");
}

// ---- memory and PostgreSQL ------------------------------------------------

fn pg_url() -> Option<String> {
    match std::env::var("OCW_TEST_DATABASE_URL") {
        Ok(u) if !u.is_empty() => Some(u),
        _ => {
            assert!(
                std::env::var("OCW_REQUIRE_POSTGRES").as_deref() != Ok("1"),
                "OCW_REQUIRE_POSTGRES=1 but no OCW_TEST_DATABASE_URL"
            );
            eprintln!("skipped: no OCW_TEST_DATABASE_URL (make test-accounts)");
            None
        }
    }
}

/// A small JPEG of `w` × `h` (a valid SOF0 header, filler bytes).
fn fake_jpeg(w: u16, h: u16, pad: usize) -> Vec<u8> {
    let mut j = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
    j.extend([0xFF, 0xC0, 0x00, 0x11, 0x08]);
    j.extend(h.to_be_bytes());
    j.extend(w.to_be_bytes());
    j.extend(vec![0u8; 9 + pad]);
    j.extend([0xFF, 0xD9]);
    j
}

fn wall_put(e: &Env, token: &str, id: &str, score: f64, jpeg: &[u8]) -> (u16, String) {
    use base64::Engine;
    let body = serde_json::json!({
        "photo": {"id": id, "caption": format!("Teide, {id}"), "taken_unix": 1_794_822_000,
                  "score": score, "world": "tenerife", "ride": id},
        "jpeg_b64": base64::engine::general_purpose::STANDARD.encode(jpeg),
    });
    let mut r = agent()
        .put(&e.url(&format!("/account/wall/{id}")))
        .header("authorization", &format!("Bearer {token}"))
        .header("content-type", "application/json")
        .send(body.to_string())
        .unwrap();
    (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
}

/// The photo wall in the account (spec 14 Phase 4, 4P, Q41): the limits
/// (512 px a side, 15 photos, 1 MB a rider), only with the rider's token
/// (another account sees nothing, no token: 401), two devices' photos
/// merged into the best 15, in the export, gone with the account.
fn photo_wall_in_the_account(e: &Env) {
    let sub = Env::new_subject();
    let t = e.sign_in_as(&sub, "Uma Sprocket");
    let (s, b) = e.get("/account/wall", Some(&t));
    assert_eq!(s, 200, "{b}");
    let empty: ocw_account_api::wall::WallList = serde_json::from_str(&b).unwrap();
    assert!(empty.photos.is_empty());
    assert_eq!(e.get("/account/wall", None).0, 401, "only with the token");
    // Too big a thumbnail; not a JPEG; a bad id.
    assert_eq!(wall_put(e, &t, "big", 0.5, &fake_jpeg(1024, 576, 0)).0, 400);
    assert_eq!(wall_put(e, &t, "nojpeg", 0.5, b"hello").0, 400);
    assert_eq!(wall_put(e, &t, "a/b", 0.5, &fake_jpeg(512, 288, 0)).0, 404);
    // The desktop puts 12, the phone 6 (another device, the same token's
    // account): the wall keeps the best 15 of both.
    for k in 0..12 {
        let (s, b) = wall_put(
            e,
            &t,
            &format!("d{k}"),
            0.5 + k as f64 * 0.01,
            &fake_jpeg(512, 288, 100),
        );
        assert_eq!(s, 200, "{b}");
    }
    let phone = e.sign_in_as(&sub, "Uma Sprocket");
    for k in 0..6 {
        let (s, _) = wall_put(
            e,
            &phone,
            &format!("p{k}"),
            0.9 - k as f64 * 0.1,
            &fake_jpeg(512, 288, 100),
        );
        // p4 (0.5) and p5 (0.4) are weaker than every photo of the full wall.
        assert_eq!(s, if k >= 4 { 409 } else { 200 }, "p{k}");
    }
    let (_, b) = e.get("/account/wall", Some(&t));
    let w: ocw_account_api::wall::WallList = serde_json::from_str(&b).unwrap();
    assert_eq!(w.photos.len(), 15);
    assert_eq!(w.photos[0].id, "p0");
    assert!(!w.photos.iter().any(|p| p.id == "d0"), "the weakest went");
    assert!(w.photos.iter().any(|p| p.id == "d1"));
    let (s, jpeg) = {
        let mut r = agent()
            .get(&e.url("/account/wall/p0"))
            .header("authorization", &format!("Bearer {phone}"))
            .call()
            .unwrap();
        (r.status().as_u16(), r.body_mut().read_to_vec().unwrap())
    };
    assert_eq!(s, 200);
    assert_eq!(jpeg, fake_jpeg(512, 288, 100));
    // Another rider sees none of it.
    let other = e.sign_in("Vik Derailleur");
    assert_eq!(e.get("/account/wall/p0", Some(&other)).0, 404);
    // 1 MB a rider: a big thumbnail that would pass it is refused.
    assert_eq!(
        wall_put(e, &t, "huge", 0.99, &fake_jpeg(512, 288, 1_000_500)).0,
        413
    );
    // Delete one.
    let r = agent()
        .delete(&e.url("/account/wall/p1"))
        .header("authorization", &format!("Bearer {t}"))
        .call()
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    // In the export; gone with the account.
    let (s, b) = e.get("/account/export", Some(&t));
    assert_eq!(s, 200);
    let v: serde_json::Value = serde_json::from_str(&b).unwrap();
    let ex = v["modules"]["photo_wall"]
        .as_array()
        .expect("the wall in the export");
    assert_eq!(ex.len(), 14);
    assert!(ex[0]["jpeg_b64"].as_str().unwrap().len() > 100);
    let account = e.account_of(&t);
    assert_eq!(e.svc.wall_store().wall(&account).unwrap().len(), 14);
    let r = agent()
        .delete(&e.url("/account"))
        .header("authorization", &format!("Bearer {t}"))
        .call()
        .unwrap();
    assert_eq!(r.status().as_u16(), 204);
    assert!(
        e.svc.wall_store().wall(&account).unwrap().is_empty(),
        "deleted with the account"
    );
}

/// A request with a body that no route takes (a bad photo id `a/b`, a
/// wrong method) is answered with its status, never a broken connection:
/// the server reads the body before it answers. Before, axum answered 404
/// / 405 without reading it and hyper closed the connection over the
/// unread bytes; on Windows the client then saw `ConnectionAborted`
/// (os error 10053) instead of the 404 (`photo_wall_in_the_account`,
/// Win11Builder, 2026-12-06).
#[test]
fn unrouted_requests_with_a_body_get_their_status() {
    let e = env(None);
    let body = "x".repeat(256 * 1024);
    for k in 0..40 {
        let r = agent()
            .put(&e.url("/account/wall/a/b"))
            .header("content-type", "application/json")
            .send(body.as_str())
            .unwrap_or_else(|err| panic!("PUT {k}: {err}"));
        assert_eq!(r.status().as_u16(), 404, "PUT {k}");
        // `/health` takes only GET.
        let r = agent()
            .post(&e.url("/health"))
            .send(body.as_str())
            .unwrap_or_else(|err| panic!("POST {k}: {err}"));
        assert_eq!(r.status().as_u16(), 405, "POST {k}");
        let allow = r.headers().get("allow").map(|v| v.to_str().unwrap());
        assert!(allow.is_some_and(|a| a.contains("GET")), "{allow:?}");
    }
}

macro_rules! both {
    ($($name:ident),* $(,)?) => {
        mod memory {
            $(#[test] fn $name() { let e = super::env(None); super::$name(&e); })*
        }
        mod postgres {
            $(#[test] fn $name() {
                let Some(url) = super::pg_url() else { return };
                let e = super::env(Some(&url));
                super::$name(&e);
            })*
        }
    };
}

both!(
    start_balance_and_base_parts,
    buying_selling_and_idempotency,
    balance_never_negative,
    signed_server_credits,
    summaries_and_plausibility,
    offline_queue_uploads_once,
    export_and_deletion,
    damage_and_repairs,
    rider_of_the_account,
    a_new_account_gets_the_folding_bike_and_1000_hearts_once,
    a_second_device_sees_the_same_workshop,
    rider_revisions_and_two_devices,
    portraits_over_http,
    photo_wall_in_the_account,
);
