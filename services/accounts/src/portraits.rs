//! The rider's portrait (spec 9.2.1 P2, P4): the look the portrait shows,
//! the queue of renders for the portrait worker, its loopback hand-over,
//! the stored PNGs and the public files.
//!
//! - **The look** ([`Portraits::look`]): the account's rider document (the
//!   default look while it has none) and the worn kit's models from the
//!   garage (read only), the helmet taken off unless the rider chose it
//!   (Q3 (c)); [`ocw_account_api::portrait::look_hash`] names the files.
//! - **The queue** ([`Queue`], pure): a change of the look (rider `PUT`, a
//!   worn-kit action, the helmet setting) waits [`PortraitsConfig::
//!   debounce_s`] (changes within it are rendered once), an account is
//!   rendered at most once per `per_account_s`, one render at a time; a job
//!   not answered within `job_timeout_s` is given out again. Without a
//!   worker token nothing is queued: the flat drawing only (P2).
//! - **The hand-over**: the worker (`ocw-portrait serve`) asks `GET
//!   /internal/portrait/next` and answers `PUT /internal/portrait/{job}`
//!   with the three PNGs, on the loopback interface only, with its token
//!   (the routes refuse anything that came through a proxy).
//! - **The files**: `/p/<public id>/<hash>-<size>.png` while `hash` is the
//!   rendered look's, `…-<size>.svg` while it is the current look's;
//!   anything else is 404. A new look is a new name, so the files are
//!   cached for a year (`immutable`).
//! - **Privacy** (Q5, Q6 (c)): the random public id, never the account id;
//!   in rides the picture is always shown (the avatar is visible anyway),
//!   on the public pages only with *Show my picture* on (default off). The
//!   PNGs are in the export and deleted with the account.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use base64::Engine;
use ocw_account_api::portrait::{
    self, PortraitJob, PortraitKind, PortraitState, PortraitUpload, SIZES,
};
use ocw_account_api::workshop::Garage;

use crate::config::PortraitsConfig;
use crate::service::AuthService;
use crate::workshop::ApiFail;

/// The rendered portrait of a look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub hash: String,
    /// The PNGs of [`SIZES`] (512, 128, 64).
    pub png: [Vec<u8>; 3],
    /// When (Unix s).
    pub at: i64,
    pub render_ms: u64,
}

/// An account's portrait as kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortraitRecord {
    /// The random public id (the files' path; never the account id).
    pub public_id: String,
    /// *Show my picture* on the public pages (Q6 (c): default off).
    pub public: bool,
    /// The helmet in the picture (Q3 (c): default off).
    pub helmet: bool,
    pub rendered: Option<Rendered>,
}

/// Where the portraits are kept.
pub trait PortraitStore: Send + Sync {
    fn portrait(&self, account: &str) -> Result<Option<PortraitRecord>, String>;
    /// The account and record of a public id.
    fn by_public_id(&self, public_id: &str) -> Result<Option<(String, PortraitRecord)>, String>;
    /// The account's record, made with `public_id` when it has none.
    fn ensure(&self, account: &str, public_id: &str) -> Result<PortraitRecord, String>;
    fn set_settings(&self, account: &str, public: bool, helmet: bool) -> Result<(), String>;
    fn put_rendered(&self, account: &str, r: &Rendered) -> Result<(), String>;
    fn delete(&self, account: &str) -> Result<(), String>;
}

/// The portraits in memory (development, tests).
#[derive(Default)]
pub struct MemPortraits(Mutex<HashMap<String, PortraitRecord>>);

impl MemPortraits {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, PortraitRecord>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl PortraitStore for MemPortraits {
    fn portrait(&self, account: &str) -> Result<Option<PortraitRecord>, String> {
        Ok(self.map().get(account).cloned())
    }

    fn by_public_id(&self, public_id: &str) -> Result<Option<(String, PortraitRecord)>, String> {
        Ok(self
            .map()
            .iter()
            .find(|(_, r)| r.public_id == public_id)
            .map(|(a, r)| (a.clone(), r.clone())))
    }

    fn ensure(&self, account: &str, public_id: &str) -> Result<PortraitRecord, String> {
        Ok(self
            .map()
            .entry(account.to_owned())
            .or_insert_with(|| PortraitRecord {
                public_id: public_id.to_owned(),
                public: false,
                helmet: false,
                rendered: None,
            })
            .clone())
    }

    fn set_settings(&self, account: &str, public: bool, helmet: bool) -> Result<(), String> {
        let mut m = self.map();
        let r = m.get_mut(account).ok_or("no portrait")?;
        r.public = public;
        r.helmet = helmet;
        Ok(())
    }

    fn put_rendered(&self, account: &str, r: &Rendered) -> Result<(), String> {
        let mut m = self.map();
        let rec = m.get_mut(account).ok_or("no portrait")?;
        rec.rendered = Some(r.clone());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        self.map().remove(account);
        Ok(())
    }
}

/// A render waiting for its time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Want {
    due: i64,
}

/// A render given to the worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InFlight {
    pub job: String,
    pub account: String,
    pub hash: String,
    pub started: i64,
}

/// The render queue (pure; the caller passes the time).
#[derive(Debug, Clone, Default)]
pub struct Queue {
    debounce_s: i64,
    per_account_s: i64,
    job_timeout_s: i64,
    wants: HashMap<String, Want>,
    last_start: HashMap<String, i64>,
    in_flight: Option<InFlight>,
}

impl Queue {
    pub fn new(cfg: &PortraitsConfig) -> Self {
        Self {
            debounce_s: cfg.debounce_s.max(0),
            per_account_s: cfg.per_account_s.max(0),
            job_timeout_s: cfg.job_timeout_s.max(1),
            ..Self::default()
        }
    }

    /// The look of `account` changed: rendered after the debounce (a later
    /// change moves it on: one render for a burst of changes).
    pub fn want(&mut self, account: &str, now: i64) {
        self.wants.insert(
            account.to_owned(),
            Want {
                due: now + self.debounce_s,
            },
        );
    }

    /// *Render again*: as soon as the per-account limit allows.
    pub fn want_now(&mut self, account: &str, now: i64) {
        self.wants.insert(account.to_owned(), Want { due: now });
    }

    /// Whether a render of `account` waits or runs.
    pub fn pending(&self, account: &str) -> bool {
        self.wants.contains_key(account)
            || self
                .in_flight
                .as_ref()
                .is_some_and(|f| f.account == account)
    }

    /// The account to render now: none while a render runs (one at a
    /// time; a timed-out one is wanted again), else the earliest due whose
    /// last render started at least `per_account_s` ago.
    pub fn next(&mut self, now: i64) -> Option<String> {
        if let Some(f) = &self.in_flight {
            if now - f.started < self.job_timeout_s {
                return None;
            }
            let f = self.in_flight.take().expect("in flight");
            tracing::warn!(job = %f.job, "portrait: the worker did not answer; again");
            self.wants.entry(f.account).or_insert(Want { due: now });
        }
        let (account, _) = self
            .wants
            .iter()
            .filter(|(a, w)| {
                w.due <= now
                    && self
                        .last_start
                        .get(*a)
                        .is_none_or(|s| now - s >= self.per_account_s)
            })
            .min_by(|(a1, w1), (a2, w2)| w1.due.cmp(&w2.due).then_with(|| a1.cmp(a2)))?;
        let account = account.clone();
        self.wants.remove(&account);
        Some(account)
    }

    /// The render of `account` was given to the worker as `job`.
    pub fn started(&mut self, job: &str, account: &str, hash: &str, now: i64) {
        self.last_start.insert(account.to_owned(), now);
        self.in_flight = Some(InFlight {
            job: job.to_owned(),
            account: account.to_owned(),
            hash: hash.to_owned(),
            started: now,
        });
    }

    /// The worker answered `job`: the render it was (`None`: not the one
    /// running – too late, or unknown).
    pub fn done(&mut self, job: &str) -> Option<InFlight> {
        if self.in_flight.as_ref().is_some_and(|f| f.job == job) {
            return self.in_flight.take();
        }
        None
    }

    /// Forgets an account (deleted).
    pub fn forget(&mut self, account: &str) {
        self.wants.remove(account);
        self.last_start.remove(account);
        if self
            .in_flight
            .as_ref()
            .is_some_and(|f| f.account == account)
        {
            self.in_flight = None;
        }
    }

    /// Renders waiting (the `status` line).
    pub fn waiting(&self) -> usize {
        self.wants.len()
    }
}

/// The look a portrait shows: the rider document, the worn kit's models,
/// its hash.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub rider: serde_json::Value,
    pub kit: Vec<String>,
    pub hash: String,
    pub helmet: bool,
}

/// The worn kit's models (rider variant ids) of a garage: per kit slot the
/// worn item's part, when it is not the free base item (as the apps'
/// changing corner wears it, `ocw_ui` `Scene::rider_look`).
pub fn worn_models(cat: &ocw_assets::parts::Catalogue, g: &Garage) -> Vec<String> {
    let mut out = Vec::new();
    for slot in ocw_assets::parts::Slot::KIT {
        let Some(item) = g
            .kit
            .get(slot.id())
            .and_then(|id| g.items.iter().find(|i| i.id == *id))
        else {
            continue;
        };
        if let Some(p) = cat.get(&item.part)
            && !p.is_base()
            && !out.contains(&p.model)
        {
            out.push(p.model.clone());
        }
    }
    out
}

/// The look of a rider document and worn kit, with the helmet setting.
pub fn look_of(rider: serde_json::Value, mut kit: Vec<String>, helmet: bool) -> Look {
    if !helmet {
        kit.push(ocw_assets::rider::HELMET_OFF.to_owned());
    }
    let hash = portrait::look_hash(&rider, &kit);
    Look {
        rider,
        kit,
        hash,
        helmet,
    }
}

/// The flat drawing of a look (P2).
pub fn drawing(look: &Look) -> String {
    let r: ocw_account_api::profile::Rider =
        serde_json::from_value(look.rider.clone()).unwrap_or_default();
    ocw_core::portrait_svg::portrait_svg(&r.look(), look.helmet)
}

/// Constant-time comparison of two tokens.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// A file of `/p/…`: its type and bytes.
pub struct File {
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

/// The portraits of the service.
pub struct Portraits {
    store: Arc<dyn PortraitStore>,
    queue: Mutex<Queue>,
    token: Option<String>,
}

impl Portraits {
    pub fn new(store: Arc<dyn PortraitStore>, cfg: &PortraitsConfig) -> Self {
        let token = cfg.worker_token();
        if cfg.worker_token_env.is_some() && token.is_none() {
            tracing::info!("portrait worker: no token set – the flat drawing only");
        }
        Self::with_token(store, cfg, token)
    }

    /// With the worker's `token` given (tests; `None`: no worker).
    pub fn with_token(
        store: Arc<dyn PortraitStore>,
        cfg: &PortraitsConfig,
        token: Option<String>,
    ) -> Self {
        Self {
            store,
            queue: Mutex::new(Queue::new(cfg)),
            token,
        }
    }

    pub fn store(&self) -> &Arc<dyn PortraitStore> {
        &self.store
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether a worker may render (a token is set).
    pub fn worker(&self) -> bool {
        self.token.is_some()
    }

    /// Whether `bearer` is the worker's token.
    pub fn worker_token_ok(&self, bearer: Option<&str>) -> bool {
        match (&self.token, bearer) {
            (Some(t), Some(b)) => same(t, b),
            _ => false,
        }
    }

    /// The account's record (made with a fresh public id when it has none).
    pub fn record(&self, account: &str) -> Option<PortraitRecord> {
        let pid = crate::random_token()[..22].to_owned();
        match self.store.ensure(account, &pid) {
            Ok(r) => Some(r),
            Err(e) => {
                tracing::warn!(error = %e, "portrait storage");
                None
            }
        }
    }

    /// The account's look now.
    pub fn look(&self, auth: &AuthService, account: &str, helmet: bool) -> Look {
        let rider = auth
            .rider_store()
            .rider(account)
            .ok()
            .flatten()
            .map_or_else(|| serde_json::json!({}), |d| d.rider);
        let kit = crate::workshop::garage_read(auth.workshop_store().as_ref(), account, auth.now())
            .map(|g| worn_models(ocw_assets::shipped::catalogue(), &g))
            .unwrap_or_default();
        look_of(rider, kit, helmet)
    }

    /// The look changed (the rider, the worn kit, the helmet): rendered
    /// after the debounce when it is not the rendered one.
    pub fn look_changed(&self, auth: &AuthService, account: &str) {
        if !self.worker() {
            return;
        }
        let Some(rec) = self.record(account) else {
            return;
        };
        let look = self.look(auth, account, rec.helmet);
        if rec.rendered.as_ref().map(|r| r.hash.as_str()) != Some(look.hash.as_str()) {
            self.queue().want(account, auth.now());
        }
    }

    /// *Render again*: the account's portrait rendered anew soon (at most
    /// once a minute).
    pub fn render_again(&self, auth: &AuthService, account: &str) -> bool {
        if !self.worker() {
            return false;
        }
        self.queue().want_now(account, auth.now());
        true
    }

    /// *Show my picture* and the helmet (the Profile form).
    pub fn set_settings(
        &self,
        auth: &AuthService,
        account: &str,
        public: bool,
        helmet: bool,
    ) -> Result<bool, String> {
        let rec = self.record(account).ok_or("portrait storage")?;
        if (rec.public, rec.helmet) == (public, helmet) {
            return Ok(false);
        }
        self.store.set_settings(account, public, helmet)?;
        if rec.helmet != helmet {
            self.look_changed(auth, account);
        }
        Ok(true)
    }

    /// `GET /account/portrait` and the account page: what shows now. A
    /// look not rendered yet is queued (also after a restart of the
    /// service, which forgets its queue).
    pub fn state(&self, auth: &AuthService, account: &str) -> Option<PortraitState> {
        let rec = self.record(account)?;
        let look = self.look(auth, account, rec.helmet);
        let rendered = rec.rendered.as_ref().is_some_and(|r| r.hash == look.hash);
        let mut rendering = false;
        if !rendered && self.worker() {
            let mut q = self.queue();
            if !q.pending(account) {
                q.want(account, auth.now());
            }
            rendering = true;
        }
        let base = format!("{}/p/{}", auth.issuer(), rec.public_id);
        let url = |size: u32| {
            format!(
                "{base}/{}",
                portrait::file_name(&look.hash, size, !rendered)
            )
        };
        Some(PortraitState {
            public_id: rec.public_id.clone(),
            hash: look.hash.clone(),
            kind: if rendered {
                PortraitKind::Rendered
            } else {
                PortraitKind::Drawing
            },
            url_512: url(512),
            url_128: url(128),
            url_64: url(64),
            rendering,
            public: rec.public,
            helmet: rec.helmet,
        })
    }

    /// The worker's next job (`None`: nothing to render now).
    pub fn next_job(&self, auth: &AuthService) -> Option<PortraitJob> {
        let now = auth.now();
        loop {
            let account = self.queue().next(now)?;
            let Some(rec) = self.record(&account) else {
                continue;
            };
            // The look as it is now (a *Render again* of the rendered look
            // renders it again too).
            let look = self.look(auth, &account, rec.helmet);
            let job = crate::random_token()[..22].to_owned();
            self.queue().started(&job, &account, &look.hash, now);
            return Some(PortraitJob {
                job,
                hash: look.hash,
                rider: look.rider,
                kit: look.kit,
            });
        }
    }

    /// The worker's answer to `job`: the PNGs checked (type, size,
    /// dimensions) and kept.
    pub fn upload(&self, auth: &AuthService, job: &str, body: &[u8]) -> Result<(), ApiFail> {
        let up: PortraitUpload = serde_json::from_slice(body)
            .map_err(|e| ApiFail::new(400, "invalid_request", e.to_string()))?;
        let b64 = base64::engine::general_purpose::STANDARD;
        let mut png: [Vec<u8>; 3] = Default::default();
        for (i, (size, text)) in SIZES
            .iter()
            .zip([&up.png_512, &up.png_128, &up.png_64])
            .enumerate()
        {
            let bytes = b64
                .decode(text)
                .map_err(|e| ApiFail::new(400, "invalid_request", format!("{size}: {e}")))?;
            portrait::check_png(&bytes, *size)
                .map_err(|e| ApiFail::new(400, "invalid_image", format!("{size}: {e}")))?;
            png[i] = bytes;
        }
        let Some(f) = self.queue().done(job) else {
            return Err(ApiFail::new(409, "unknown_job", "not the job running"));
        };
        if f.hash != up.hash {
            return Err(ApiFail::new(400, "invalid_request", "another look's hash"));
        }
        let r = Rendered {
            hash: f.hash,
            png,
            at: auth.now(),
            render_ms: up.render_ms,
        };
        self.store.put_rendered(&f.account, &r).map_err(|e| {
            tracing::warn!(error = %e, "portrait storage");
            ApiFail::new(500, "server_error", "storage error")
        })?;
        tracing::info!(render_ms = up.render_ms, "portrait rendered");
        // Changed again while it rendered: once more (after the limit).
        let rec = self.record(&f.account);
        if let Some(rec) = rec {
            let now = self.look(auth, &f.account, rec.helmet);
            if now.hash != r.hash {
                self.queue().want(&f.account, auth.now());
            }
        }
        Ok(())
    }

    /// `GET /p/<public id>/<file>`: the rendered PNG of the rendered look,
    /// the drawing of the current look; anything else `None` (404).
    pub fn file(&self, auth: &AuthService, public_id: &str, name: &str) -> Option<File> {
        let (hash, size, svg) = portrait::parse_file_name(name)?;
        if public_id.len() > 64
            || !public_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return None;
        }
        let (account, rec) = self.store.by_public_id(public_id).ok().flatten()?;
        // Only the current look: an old name is 404 (the picture changed).
        let look = self.look(auth, &account, rec.helmet);
        if look.hash != hash {
            return None;
        }
        if svg {
            return Some(File {
                content_type: "image/svg+xml",
                bytes: drawing(&look).into_bytes(),
            });
        }
        let r = rec.rendered.filter(|r| r.hash == hash)?;
        let i = SIZES.iter().position(|s| *s == size)?;
        Some(File {
            content_type: "image/png",
            bytes: r.png[i].clone(),
        })
    }

    /// Forgets a deleted account's queue entries.
    pub fn forget(&self, account: &str) {
        self.queue().forget(account);
    }

    /// Renders waiting (`status`).
    pub fn waiting(&self) -> usize {
        self.queue().waiting()
    }
}

/// The portrait in the account's export (the PNGs, base64) and deletion.
pub struct PortraitHooks {
    pub store: Arc<dyn PortraitStore>,
}

impl crate::AccountHooks for PortraitHooks {
    fn name(&self) -> &str {
        "portrait"
    }

    fn export(&self, account: &str) -> serde_json::Value {
        let b64 = base64::engine::general_purpose::STANDARD;
        match self.store.portrait(account).ok().flatten() {
            None => serde_json::Value::Null,
            Some(r) => serde_json::json!({
                "public_id": r.public_id,
                "show_on_public_pages": r.public,
                "helmet": r.helmet,
                "rendered": r.rendered.map(|x| serde_json::json!({
                    "hash": x.hash,
                    "at": x.at,
                    "png_512": b64.encode(&x.png[0]),
                    "png_128": b64.encode(&x.png[1]),
                    "png_64": b64.encode(&x.png[2]),
                })),
            }),
        }
    }

    fn delete(&self, account: &str) {
        if let Err(e) = self.store.delete(account) {
            tracing::warn!(error = %e, "deleting the portrait");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> PortraitsConfig {
        PortraitsConfig::default()
    }

    /// Debounce: a burst of changes is rendered once, after the last one
    /// waited 10 s.
    #[test]
    fn a_burst_is_rendered_once_after_the_debounce() {
        let mut q = Queue::new(&cfg());
        q.want("ada", 100);
        q.want("ada", 104);
        assert_eq!(q.next(110), None, "still within 10 s of the last change");
        assert_eq!(q.next(114).as_deref(), Some("ada"));
        assert_eq!(q.next(200), None, "once");
    }

    /// One a minute per account, one render at a time, timeouts.
    #[test]
    fn limits_and_one_at_a_time() {
        let mut q = Queue::new(&cfg());
        q.want_now("ada", 0);
        q.want_now("bea", 0);
        let first = q.next(0).unwrap();
        q.started("j1", &first, "h1", 0);
        assert_eq!(q.next(1), None, "one at a time");
        assert!(q.pending(&first));
        assert_eq!(q.done("other"), None);
        assert_eq!(q.done("j1").unwrap().account, first);
        let second = q.next(2).unwrap();
        assert_ne!(first, second);
        q.started("j2", &second, "h2", 2);
        q.done("j2");
        // The first again at once: the per-account minute waits.
        q.want_now(&first, 3);
        assert_eq!(q.next(30), None);
        assert_eq!(q.next(60).as_deref(), Some(first.as_str()));
        q.started("j3", &first, "h3", 60);
        // The worker never answers: given out again after the timeout.
        assert_eq!(q.next(100), None);
        assert_eq!(q.next(180).as_deref(), Some(first.as_str()));
        assert_eq!(q.done("j3"), None, "a late answer is not taken");
        q.forget(&first);
        assert!(!q.pending(&first));
    }

    #[test]
    fn the_look_takes_the_helmet_off_by_default() {
        let r = serde_json::json!({"name": "Ada Rider", "hair_style": "bun"});
        let off = look_of(r.clone(), vec!["cap-cotton".into()], false);
        assert!(off.kit.contains(&ocw_assets::rider::HELMET_OFF.to_owned()));
        let on = look_of(r, vec!["cap-cotton".into()], true);
        assert_ne!(on.hash, off.hash);
        let svg = drawing(&off);
        assert!(svg.starts_with("<svg") && svg.len() <= 8192);
    }

    #[test]
    fn tokens_compare() {
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "abcd"));
    }
}
