//! E-mail accounts (spec 9.2 H5): sign-up with an address, a password and
//! the rider name – the account exists only once the mailed link is opened
//! –, sign-in with address and password (on the sign-in page and on the
//! device page), *Forgot your password?*, and adding a password to an
//! account that signs in with Google. Transport-free like the rest of
//! [`AuthService`]; the pages and routes are in [`crate::pages`] and
//! [`crate::routes`].
//!
//! **No answer reveals whether an address has an account:** a wrong
//! password and an unknown address get the same words after the same work
//! (an Argon2id check either way); a sign-up and a reset request answer
//! "we sent a link" in every case (an address that has an account gets a
//! mail saying so instead of a second account). **Abuse protection
//! without a CAPTCHA:** per client address (sign-ups 5 an hour, sign-ins
//! 10 a minute, resets 5 an hour), per mailed address (3 mails an hour,
//! 10 a day), a growing delay after failed sign-ins per account (1 s
//! doubling, at most 15 minutes, never a hard lock), a hidden honeypot
//! field and a signed form time (sent within 2 s or after an hour:
//! refused). Addresses are never logged in full ([`crate::mail::mask`]).

use std::net::IpAddr;
use std::sync::Arc;

use ocw_account_api::rider::RiderDoc;
use ocw_auth::{Provider, token_hash};
use serde_json::json;

use crate::email_store::{EmailStore, EmailToken, NewMail, Purpose};
use crate::mail::mask;
use crate::password::{self, Verified};
use crate::service::{AppRequest, AuthService, Callback, OAuthError, Target};
use crate::store::{Account, Identity, StoreError};
use crate::templates::{self, Change, Lang};
use crate::{AccountHooks, random_token};

/// A sign-up's link lives this long.
pub const CONFIRM_S: i64 = 24 * 3600;
/// A reset link lives this long.
pub const RESET_S: i64 = 3600;
/// Pending sign-ups and used links are forgotten after this long.
pub const FORGET_S: i64 = 48 * 3600;
/// A form sent sooner than this after it was shown is a bot's.
pub const FORM_MIN_S: i64 = 2;
/// A form older than this has expired.
pub const FORM_MAX_S: i64 = 3600;
/// The longest delay after failed sign-ins.
pub const MAX_DELAY_S: i64 = 900;
/// The honeypot field: hidden from people, filled by naive bots.
pub const HONEYPOT: &str = "website";

/// The answer to every failed sign-in (no account enumeration).
pub const SIGN_IN_FAILED: &str = "The e-mail address or the password is wrong. After several wrong tries, wait a little before the next one.";

/// The address as an identity's subject: trimmed, lower-cased.
pub fn email_key(address: &str) -> String {
    address.trim().to_lowercase()
}

/// A plausible address (RFC 5321's limits; the mail proves it).
pub fn valid_email(address: &str) -> bool {
    let a = address.trim();
    let Some((local, domain)) = a.rsplit_once('@') else {
        return false;
    };
    a.len() <= 254
        && !local.is_empty()
        && local.len() <= 64
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
        && a.chars().all(|c| !c.is_whitespace() && !c.is_control())
        && !a.contains(['<', '>', '(', ')', ',', ';', ':', '[', ']', '\\', '"'])
        && a.parse::<lettre::Address>().is_ok()
}

/// The delay after `failed` wrong passwords in a row.
pub fn delay_after(failed: u32) -> i64 {
    if failed == 0 {
        0
    } else {
        (1_i64 << (failed - 1).min(10)).min(MAX_DELAY_S)
    }
}

/// What the sign-in form sent.
#[derive(Clone, Default)]
pub struct SignInForm {
    pub req: String,
    pub email: String,
    pub password: String,
    pub stamp: String,
    pub honeypot: String,
}

impl std::fmt::Debug for SignInForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SignInForm {{ email: {}, password: *** }}",
            mask(&self.email)
        )
    }
}

/// How a sign-in with a password ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignIn {
    /// Signed in: back to the app, or the device's page.
    Done(Callback),
    /// [`SIGN_IN_FAILED`] – for every reason.
    Failed,
    /// The form expired (or came too fast): show it again.
    Expired,
    /// Too many tries from this client address.
    Slow,
}

/// What the sign-up form sent.
#[derive(Clone, Default)]
pub struct SignupForm {
    pub req: Option<String>,
    pub email: String,
    pub password: String,
    pub name: String,
    pub age: bool,
    pub stamp: String,
    pub honeypot: String,
}

impl std::fmt::Debug for SignupForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SignupForm {{ email: {}, name: {:?}, password: *** }}",
            mask(&self.email),
            self.name
        )
    }
}

/// A field of a form and what is wrong with it.
pub type FieldError = (&'static str, String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signup {
    /// "We sent a link to …" (also when the address has an account).
    Sent {
        email: String,
    },
    /// Fix these fields (the form is shown again with them).
    Invalid(Vec<FieldError>),
    Expired,
    Slow,
}

/// What a link from a mail leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirmed {
    /// Signed in for the app that started it, or a device approved.
    Done(Callback),
    /// The account is ready (opened without an app – the home page's
    /// sign-up): this browser is signed in to the account page (9.2 H6).
    Ready { name: String, account: String },
    /// Signed up from the account page's sign-in (9.2 H6): a web session
    /// for the new account.
    Website { account: String, auth_time: i64 },
    /// The address now signs in to the account (a password added).
    Linked,
    /// The account's address changed to this one (9.2 H6).
    Changed,
    /// The link is unknown, used or expired.
    Invalid,
    /// The rider name was taken meanwhile: sign up again.
    NameTaken,
    /// The address got an account meanwhile.
    AddressTaken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResetDone {
    Done,
    Invalid,
    Weak(String),
}

/// The e-mail accounts' data in the account's export and deletion.
pub struct EmailHooks {
    pub store: Arc<dyn EmailStore>,
}

impl AccountHooks for EmailHooks {
    fn name(&self) -> &str {
        "email"
    }

    fn export(&self, account: &str) -> serde_json::Value {
        // Never the hash: only that there is a password and when it changed.
        let pw = self.store.password(account).ok().flatten();
        json!({
            "password": pw.map(|p| json!({ "set": true, "changed_at": p.changed_at })),
            "locale": self.store.locale(account).ok().flatten(),
        })
    }

    fn delete(&self, account: &str) {
        if let Err(e) = self.store.delete_account_data(account) {
            tracing::warn!(error = %e, "deleting the e-mail data");
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl AuthService {
    // ---- forms -----------------------------------------------------------

    /// A form's signed time (`t`): when the page was shown.
    pub fn form_stamp(&self) -> String {
        let now = self.now();
        format!("{now}.{}", self.stamp_sig(now))
    }

    fn stamp_sig(&self, at: i64) -> String {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        h.update(self.form_key);
        h.update(b"ocw-form-time:");
        h.update(at.to_string().as_bytes());
        hex(&h.finalize()[..16])
    }

    /// The CSRF field of a mailed link's page (the confirmation, the new
    /// password): bound to the link's own token, not to a cookie and not to
    /// a time – the page is opened from a webmail (a navigation from
    /// another site, so no `SameSite=Strict` cookie comes along) and its
    /// one button may be pressed at once or hours later; the link's own
    /// validity (24 hours, an hour) is the only limit. Another site's form
    /// is refused by its `Origin` / `Sec-Fetch-Site` (see `routes`).
    pub fn link_form_token(&self, token: &str) -> String {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        h.update(self.form_key);
        h.update(b"ocw-link-form:");
        h.update(token.as_bytes());
        hex(&h.finalize()[..16])
    }

    /// The field is the one [`Self::link_form_token`] made for `token`.
    pub fn link_form_ok(&self, token: &str, field: &str) -> bool {
        ocw_auth::constant_time_eq(field, &self.link_form_token(token))
    }

    /// The form came from our page, not too fast and not too late.
    pub fn stamp_ok(&self, stamp: &str) -> bool {
        let Some((at, sig)) = stamp.split_once('.') else {
            return false;
        };
        let Ok(at) = at.parse::<i64>() else {
            return false;
        };
        let age = self.now() - at;
        ocw_auth::constant_time_eq(sig, &self.stamp_sig(at))
            && (FORM_MIN_S..=FORM_MAX_S).contains(&age)
    }

    /// A sign-in form's id for `target` (kept with the other short-lived
    /// state for the sign-in's lifetime).
    pub(crate) fn new_form(&self, target: Target) -> String {
        let id = random_token();
        let now = self.now();
        self.eph().forms.insert(id.clone(), (target, now));
        id
    }

    fn form_target(&self, id: &str) -> Option<Target> {
        self.eph().forms.get(id).map(|(t, _)| t.clone())
    }

    /// "Continue as …" (9.2 H6): an app's sign-in (`req` of its choice
    /// page) finished with the browser's web session – the account and the
    /// session's sign-in time, so a deletion still wants a fresh sign-in.
    pub(crate) fn continue_as(&self, req: &str, account: &str, auth_time: i64) -> Option<Callback> {
        let target = self.form_target(req)?;
        if !matches!(&target, Target::App(r) if r.link.is_none()) {
            return None;
        }
        self.eph().forms.remove(req);
        tracing::info!(%account, "signed in to an app with the web session");
        Some(self.finish(target, account.to_owned(), auth_time, None))
    }

    /// The device page's sign-in as a form id (its *No account? Create
    /// one*, 9.2 H6), while the code is pending.
    pub(crate) fn device_form(&self, user_code: &str) -> Option<String> {
        let hash = self.device_target(user_code)?;
        Some(self.new_form(Target::Device(hash)))
    }

    /// *Create an account* → *Use Google* for a sign-in in progress (an
    /// app's or a device's `req`): Google's sign-in for that target, which
    /// makes the account the first time. `None`: unknown sign-in or
    /// provider.
    pub(crate) fn provider_for_form(
        &self,
        req: &str,
        provider: Provider,
    ) -> Option<Result<String, String>> {
        let target = self.form_target(req)?;
        if matches!(&target, Target::App(r) if r.link.is_some()) {
            return None;
        }
        let up = self.upstream(provider)?;
        Some(self.start_provider(up, target))
    }

    /// The app's name for a form (the page's heading), if it is known.
    pub fn form_client(&self, id: &str) -> Option<String> {
        match self.form_target(id)? {
            Target::App(r) => self.client(&r.client_id).map(|c| c.name.clone()),
            Target::Device(_) => Some("your device".into()),
        }
    }

    fn per_ip(&self, ip: IpAddr, what: &str, limit: u32, window_s: i64) -> bool {
        self.windows
            .allow(&format!("{what}:{ip}"), &[(limit, window_s)], self.now())
    }

    // ---- mail ------------------------------------------------------------

    /// Writes a mail to the outbox and wakes the mailer.
    pub(crate) fn queue_mail(&self, mail: NewMail) {
        let Some(m) = &self.mailer else {
            tracing::warn!(to = %mask(&mail.to), "no [mail]: mail not sent");
            return;
        };
        match self.email.enqueue(mail, self.now()) {
            Ok(()) => m.wake.notify_one(),
            Err(e) => tracing::warn!(error = %e, "mail outbox"),
        }
    }

    /// A mail that a request caused (a link): at most 3 an hour and 10 a
    /// day to one address; more are dropped without telling anyone.
    fn queue_limited(&self, mail: NewMail) {
        let (hour, day) = self
            .cfg_mail()
            .map_or((3, 10), |m| (m.per_address_hour, m.per_address_day));
        let key = format!("mail:{}", token_hash(&email_key(&mail.to)));
        if self
            .windows
            .allow(&key, &[(hour, 3600), (day, 86_400)], self.now())
        {
            self.queue_mail(mail);
        } else {
            tracing::warn!(to = %mask(&mail.to), "mail limit of the address reached: not sent");
        }
    }

    fn cfg_mail(&self) -> Option<&crate::config::MailConfig> {
        self.config().mail.as_ref()
    }

    /// The account's address for notices and its language: the e-mail
    /// sign-in's, else Google's.
    pub(crate) fn contact(&self, account: &str) -> Option<(String, Lang)> {
        let a = self.store().account(account)?;
        let to = [Provider::Password, Provider::Google]
            .into_iter()
            .find_map(|p| {
                a.identities
                    .iter()
                    .find(|i| i.provider == p)
                    .and_then(|i| i.email.clone())
            })?;
        let lang = self
            .email
            .locale(account)
            .ok()
            .flatten()
            .map_or(Lang::En, |l| Lang::parse(&l));
        Some((to, lang))
    }

    /// The security notice: a sign-in method of the account changed.
    pub(crate) fn notify_change(&self, account: &str, change: Change) {
        if let Some((to, lang)) = self.contact(account) {
            self.queue_mail(templates::changed(lang, &to, change));
        }
    }

    /// One round of the mailer: the due mails to the SMTP server (blocking).
    pub fn deliver_mail(&self) -> crate::mail::Delivery {
        let Some(m) = &self.mailer else {
            return crate::mail::Delivery::default();
        };
        let retry_s = self.cfg_mail().map_or(24, |c| c.retry_hours) * 3600;
        crate::mail::deliver(
            self.email.as_ref(),
            m.sender.as_ref(),
            &m.from,
            retry_s,
            self.now(),
        )
    }

    /// Housekeeping: pending sign-ups and old links forgotten after 48 h.
    pub fn forget_old_links(&self) {
        match self.email.purge_tokens(self.now() - FORGET_S) {
            Ok(0) => {}
            Ok(n) => tracing::info!(n, "old sign-up and reset links forgotten"),
            Err(e) => tracing::warn!(error = %e, "forgetting old links"),
        }
    }

    /// Waits until a mail is written or `poll` passes (the mailer task).
    pub async fn mail_wait(&self, poll: std::time::Duration) {
        if let Some(m) = &self.mailer {
            let _ = tokio::time::timeout(poll, m.wake.notified()).await;
        } else {
            tokio::time::sleep(poll).await;
        }
    }

    fn link(&self, path: &str, token: &str) -> String {
        format!("{}{path}?token={token}", self.issuer())
    }

    // ---- sign-in ---------------------------------------------------------

    /// The account of an address and password, with the same work and the
    /// same answer for every failure. `Ok(account)` when right.
    fn check_password(&self, email: &str, pw: &str) -> Option<String> {
        let Some(account) = self
            .store()
            .find_identity(Provider::Password, &email_key(email))
        else {
            self.hasher.waste(pw);
            return None;
        };
        self.account_password_ok(&account, pw).then_some(account)
    }

    /// The account's password is `pw` – with the growing delay after
    /// failures and the same work when it has none (the sign-in, and the
    /// account page asking for the current password, 9.2 H6).
    pub(crate) fn account_password_ok(&self, account: &str, pw: &str) -> bool {
        let now = self.now();
        let account = account.to_owned();
        let rec = match self.email.password(&account) {
            Ok(Some(r)) => r,
            _ => {
                self.hasher.waste(pw);
                return false;
            }
        };
        if now < rec.next_try_at {
            // In the delay: not even a right password counts.
            self.hasher.waste(pw);
            return false;
        }
        match self.hasher.verify(pw, &rec.phc) {
            Verified::No => {
                let failed = rec.failed.saturating_add(1);
                let _ = self
                    .email
                    .password_failed(&account, failed, now + delay_after(failed));
                tracing::info!(account = %account, failed, "wrong password");
                false
            }
            Verified::Yes => {
                if rec.failed > 0 {
                    let _ = self.email.password_ok(&account);
                }
                true
            }
            Verified::YesRehashed(phc) => {
                // Stronger parameters since: the new hash replaces it.
                let _ = self.email.set_password(&account, &phc, rec.changed_at);
                true
            }
        }
    }

    /// `POST /login`: the e-mail form of the sign-in page (blocking).
    pub fn password_sign_in(&self, f: &SignInForm, ip: IpAddr) -> SignIn {
        if !self.per_ip(ip, "signin", self.config().rate_limit.signin_per_minute, 60) {
            return SignIn::Slow;
        }
        let Some(target) = self.form_target(&f.req) else {
            return SignIn::Expired;
        };
        if !self.stamp_ok(&f.stamp) {
            return SignIn::Expired;
        }
        if !f.honeypot.is_empty() {
            self.hasher.waste(&f.password);
            return SignIn::Failed;
        }
        self.sign_in_target(target, &f.email, &f.password)
    }

    fn sign_in_target(&self, target: Target, email: &str, pw: &str) -> SignIn {
        match self.check_password(email, pw) {
            Some(account) => {
                if let Target::App(req) = &target
                    && req.link.is_some()
                {
                    // Linking happens with the provider's sign-in, not here.
                    return SignIn::Failed;
                }
                self.eph()
                    .forms
                    .retain(|_, (t, _)| !same_target(t, &target));
                tracing::info!(account = %account, "signed in with a password");
                SignIn::Done(self.finish(target, account, self.now(), None))
            }
            None => SignIn::Failed,
        }
    }

    /// `POST /device/password`: the device page's e-mail form (blocking).
    pub fn device_password(&self, user_code: &str, email: &str, pw: &str, ip: IpAddr) -> SignIn {
        if !self.per_ip(ip, "signin", self.config().rate_limit.signin_per_minute, 60) {
            return SignIn::Slow;
        }
        let Some(hash) = self.device_target(user_code) else {
            self.hasher.waste(pw);
            return SignIn::Expired;
        };
        self.sign_in_target(Target::Device(hash), email, pw)
    }

    // ---- sign-up ---------------------------------------------------------

    /// `POST /signup` (blocking: hashes the password).
    pub fn signup(&self, f: &SignupForm, ip: IpAddr, lang: Lang) -> Signup {
        if !self.stamp_ok(&f.stamp) {
            return Signup::Expired;
        }
        let email = f.email.trim().to_owned();
        let mut errors: Vec<FieldError> = Vec::new();
        if !valid_email(&email) {
            errors.push((
                "email",
                "Enter your e-mail address (name@example.org).".into(),
            ));
        }
        let name = match ocw_core::name::check(&f.name) {
            Ok(n) => {
                let taken = self
                    .rider_store()
                    .name_holder(&ocw_core::name::key(&n))
                    .ok()
                    .flatten()
                    .is_some();
                if taken {
                    errors.push((
                        "name",
                        format!("{n} is taken by another rider: choose another name."),
                    ));
                }
                n
            }
            Err(e) => {
                let e = e.to_string();
                let mut c = e.chars();
                let first = c.next().map(|f| f.to_uppercase().collect::<String>());
                errors.push((
                    "name",
                    format!("{}{}.", first.unwrap_or_default(), c.as_str()),
                ));
                String::new()
            }
        };
        if let Err(w) = password::check(&f.password, &email, &name) {
            errors.push(("password", w.to_string()));
        }
        if !f.age {
            errors.push(("age", "You need to be at least 16 years old.".into()));
        }
        if !errors.is_empty() {
            return Signup::Invalid(errors);
        }
        if !self.per_ip(ip, "signup", self.config().rate_limit.signup_per_hour, 3600) {
            return Signup::Slow;
        }
        // The same work and answer whether or not the address has an
        // account (and for a bot that filled the honeypot).
        let phc = self.hasher.hash(&f.password);
        if !f.honeypot.is_empty() {
            tracing::info!("sign-up with the honeypot filled: ignored");
            return Signup::Sent { email };
        }
        let key = email_key(&email);
        if self
            .store()
            .find_identity(Provider::Password, &key)
            .is_some()
        {
            // The owner gets a mail with a reset link instead.
            if let Some(t) = self.put_link(Purpose::Reset, None, &email, json!({}), RESET_S) {
                self.queue_limited(templates::already_registered(
                    lang,
                    &email,
                    &self.link("/reset/new", &t),
                ));
            }
            tracing::info!(to = %mask(&email), "sign-up with an address that has an account");
            return Signup::Sent { email };
        }
        let mut data = json!({ "name": name, "phc": phc, "lang": lang.id() });
        if let Some(target) = f.req.as_deref().and_then(|r| self.form_target(r)) {
            match target {
                Target::App(req) if req.link.is_none() => {
                    data["app"] = serde_json::to_value(&req).unwrap_or_default();
                }
                Target::Device(hash) => data["device"] = json!(hash),
                _ => {}
            }
        }
        if let Some(t) = self.put_link(Purpose::Confirm, None, &email, data, CONFIRM_S) {
            self.queue_limited(templates::confirm(
                lang,
                &email,
                &name,
                &self.link("/confirm", &t),
            ));
            tracing::info!(to = %mask(&email), "sign-up: confirmation mailed");
        }
        Signup::Sent { email }
    }

    /// A new link (its token; only the hash is kept). A reset link of an
    /// address that has an account carries the account.
    fn put_link(
        &self,
        purpose: Purpose,
        account: Option<&str>,
        email: &str,
        data: serde_json::Value,
        ttl: i64,
    ) -> Option<String> {
        let key = email_key(email);
        let account = account.map(str::to_owned).or_else(|| {
            (purpose == Purpose::Reset)
                .then(|| self.store().find_identity(Provider::Password, &key))
                .flatten()
        });
        if purpose == Purpose::Reset {
            let account = account.as_deref()?;
            // One reset link at a time.
            let _ = self.email.drop_tokens(account, Purpose::Reset);
        }
        let token = random_token();
        let now = self.now();
        let r = self.email.put_token(EmailToken {
            hash: token_hash(&token),
            purpose,
            account,
            email: email.to_owned(),
            email_key: key,
            data,
            created_at: now,
            expires_at: now + ttl,
        });
        match r {
            Ok(()) => Some(token),
            Err(e) => {
                tracing::warn!(error = %e, "storing a mailed link");
                None
            }
        }
    }

    /// The link of a mail is valid (the page with the button; nothing used
    /// yet, so a mail scanner opening it does no harm).
    pub fn link_valid(&self, token: &str, purpose: Purpose) -> bool {
        self.email
            .peek_token(&token_hash(token), purpose, self.now())
            .ok()
            .flatten()
            .is_some()
    }

    /// `POST /confirm`: a sign-up's or an added address's link used.
    pub fn confirm(&self, token: &str) -> Confirmed {
        let hash = token_hash(token);
        let now = self.now();
        for purpose in [Purpose::Confirm, Purpose::Link] {
            if let Ok(Some(t)) = self.email.take_token(&hash, purpose, now) {
                return match purpose {
                    Purpose::Link => self.confirm_link(t),
                    _ => self.confirm_signup(t),
                };
            }
        }
        Confirmed::Invalid
    }

    fn confirm_signup(&self, t: EmailToken) -> Confirmed {
        let now = self.now();
        let d = &t.data;
        let name = d["name"].as_str().unwrap_or_default().to_owned();
        let phc = d["phc"].as_str().unwrap_or_default().to_owned();
        let lang = d["lang"].as_str().unwrap_or("en").to_owned();
        if self
            .store()
            .find_identity(Provider::Password, &t.email_key)
            .is_some()
        {
            return Confirmed::AddressTaken;
        }
        let id = format!("acc_{}", &token_hash(&random_token())[..24]);
        let created = self.store().create_account(Account {
            id: id.clone(),
            display_name: name.clone(),
            created_at: now,
            identities: vec![Identity {
                provider: Provider::Password,
                subject: t.email_key.clone(),
                name: t.email.clone(),
                email: Some(t.email.clone()),
                linked_at: now,
                upload: false,
            }],
        });
        match created {
            Ok(()) => {}
            Err(StoreError::LinkedElsewhere(_)) => return Confirmed::AddressTaken,
            Err(e) => {
                tracing::warn!(error = %e, "creating an e-mail account");
                return Confirmed::Invalid;
            }
        }
        let doc = RiderDoc {
            name: name.clone(),
            rider: json!({ "name": name, "weight_kg": 75.0 }),
            updated_at: now,
            revision: 0,
        };
        if self
            .rider_store()
            .put_rider(&id, &ocw_core::name::key(&name), &doc, None)
            .is_err()
        {
            // Taken meanwhile: no half-made account.
            let _ = self.store().delete_account(&id);
            return Confirmed::NameTaken;
        }
        let stored = self
            .email
            .set_password(&id, &phc, now)
            .and_then(|()| self.email.set_locale(&id, &lang));
        if let Err(e) = stored {
            tracing::warn!(error = %e, "storing the password");
            let _ = self.rider_store().delete_rider(&id);
            let _ = self.store().delete_account(&id);
            return Confirmed::Invalid;
        }
        tracing::info!(account = %id, to = %mask(&t.email), "e-mail account created");
        // Back to the app or device that started the sign-up, while it waits.
        if let Some(req) = d
            .get("app")
            .and_then(|a| serde_json::from_value::<AppRequest>(a.clone()).ok())
            && self.client(&req.client_id).is_some()
        {
            if req.client_id == ocw_auth::CLIENT_ACCOUNT_WEB {
                // The website's own sign-in: no code to wait for (it may
                // be long gone) – the session is made at once.
                return Confirmed::Website {
                    account: id,
                    auth_time: now,
                };
            }
            return Confirmed::Done(self.finish(Target::App(req), id, now, None));
        }
        if let Some(hash) = d.get("device").and_then(|h| h.as_str())
            && let Callback::Page { title, text } =
                self.finish(Target::Device(hash.to_owned()), id.clone(), now, None)
            && title == "Device connected"
        {
            return Confirmed::Done(Callback::Page { title, text });
        }
        Confirmed::Ready { name, account: id }
    }

    fn confirm_link(&self, t: EmailToken) -> Confirmed {
        let Some(account) = t.account.clone() else {
            return Confirmed::Invalid;
        };
        let now = self.now();
        // An e-mail change (9.2 H6): the old address, told afterwards.
        let change = t.data["change"].as_str().map(str::to_owned);
        if change.is_some() {
            let has_password = self.store().account(&account).is_some_and(|a| {
                a.identities
                    .iter()
                    .any(|i| i.provider == Provider::Password)
            });
            if !has_password {
                // Removed meanwhile: nothing to change.
                return Confirmed::Invalid;
            }
        }
        let r = self.store().link(
            &account,
            Identity {
                provider: Provider::Password,
                subject: t.email_key.clone(),
                name: t.email.clone(),
                email: Some(t.email.clone()),
                linked_at: now,
                upload: false,
            },
        );
        match r {
            Ok(()) => {}
            Err(StoreError::LinkedElsewhere(_)) => return Confirmed::AddressTaken,
            Err(_) => return Confirmed::Invalid,
        }
        if let Some(phc) = t.data["phc"].as_str() {
            let _ = self.email.set_password(&account, phc, now);
        }
        if let Some(old) = change {
            tracing::info!(account = %account, "e-mail address changed");
            let lang = self
                .email
                .locale(&account)
                .ok()
                .flatten()
                .map_or(Lang::En, |l| Lang::parse(&l));
            // The old address learns where the account went; the new one
            // has just proved itself.
            self.queue_mail(templates::address_changed(lang, &old, &t.email));
            return Confirmed::Changed;
        }
        tracing::info!(account = %account, "e-mail sign-in added");
        self.notify_change(&account, Change::Linked(Provider::Password));
        Confirmed::Linked
    }

    /// The account page's *Change e-mail address* (9.2 H6): the current
    /// password, then a link to the new address; the address changes when
    /// it is opened, and the old one is told. The same answer when the new
    /// address belongs to another account (no link then).
    pub(crate) fn change_email(
        &self,
        account: &str,
        new: &str,
        current_pw: &str,
        lang: Lang,
    ) -> Result<String, &'static str> {
        let new = new.trim().to_owned();
        if !valid_email(&new) {
            return Err("email");
        }
        let Some(a) = self.store().account(account) else {
            return Err("account");
        };
        let Some(old) = a
            .identities
            .iter()
            .find(|i| i.provider == Provider::Password)
            .and_then(|i| i.email.clone())
        else {
            return Err("account");
        };
        if email_key(&old) == email_key(&new) {
            return Err("same");
        }
        if !self.account_password_ok(account, current_pw) {
            return Err("password");
        }
        if self
            .store()
            .find_identity(Provider::Password, &email_key(&new))
            .is_some()
        {
            tracing::info!(to = %mask(&new), "an address change to another account's address: no link");
            return Ok(new);
        }
        let _ = self.email.drop_tokens(account, Purpose::Link);
        if let Some(t) = self.put_link(
            Purpose::Link,
            Some(account),
            &new,
            json!({ "change": old }),
            CONFIRM_S,
        ) {
            let lang = self
                .email
                .locale(account)
                .ok()
                .flatten()
                .map_or(lang, |l| Lang::parse(&l));
            self.queue_limited(templates::confirm_change(
                lang,
                &new,
                &a.display_name,
                &self.link("/confirm", &t),
            ));
            tracing::info!(%account, to = %mask(&new), "address change: link mailed");
        }
        Ok(new)
    }

    /// The account page's *Change password* (9.2 H6): the current one
    /// asked again; every other sign-in ends (the apps' refresh tokens,
    /// the other web sessions; this one stays) and a notice is mailed.
    pub(crate) fn change_password(
        &self,
        account: &str,
        keep_session: &str,
        current: &str,
        new: &str,
    ) -> Result<(), String> {
        let Some(a) = self.store().account(account) else {
            return Err("account".into());
        };
        let Some(email) = a
            .identities
            .iter()
            .find(|i| i.provider == Provider::Password)
            .and_then(|i| i.email.clone())
        else {
            return Err("account".into());
        };
        if !self.account_password_ok(account, current) {
            return Err("current".into());
        }
        password::check(new, &email, &a.display_name).map_err(|w| w.to_string())?;
        let phc = self.hasher.hash(new);
        self.email
            .set_password(account, &phc, self.now())
            .map_err(|e| {
                tracing::warn!(error = %e, "storing the new password");
                "storage".to_owned()
            })?;
        let _ = self.email.drop_tokens(account, Purpose::Reset);
        let _ = self.store().revoke_account(account);
        let _ = self.sessions.end_sessions(account, Some(keep_session));
        tracing::info!(%account, "password changed: every other sign-in ended");
        self.notify_change(account, Change::PasswordChanged);
        Ok(())
    }

    // ---- reset -----------------------------------------------------------

    /// `POST /reset`: a link to set a new password, if the address has an
    /// account – the same answer either way (blocking).
    pub fn reset_request(
        &self,
        email: &str,
        stamp: &str,
        honeypot: &str,
        ip: IpAddr,
        lang: Lang,
    ) -> Result<(), SignIn> {
        if !self.stamp_ok(stamp) {
            return Err(SignIn::Expired);
        }
        if !self.per_ip(ip, "reset", self.config().rate_limit.reset_per_hour, 3600) {
            return Err(SignIn::Slow);
        }
        let email = email.trim();
        if !honeypot.is_empty() || !valid_email(email) {
            return Ok(());
        }
        if let Some(t) = self.put_link(Purpose::Reset, None, email, json!({}), RESET_S) {
            let lang = self
                .store()
                .find_identity(Provider::Password, &email_key(email))
                .and_then(|a| self.email.locale(&a).ok().flatten())
                .map_or(lang, |l| Lang::parse(&l));
            self.queue_limited(templates::reset(lang, email, &self.link("/reset/new", &t)));
            tracing::info!(to = %mask(email), "password reset mailed");
        }
        Ok(())
    }

    /// `POST /reset/new`: the new password; every sign-in of the account
    /// ends (refresh tokens revoked) and a notice is mailed (blocking).
    pub fn reset_finish(&self, token: &str, new_password: &str) -> ResetDone {
        let hash = token_hash(token);
        let now = self.now();
        let Ok(Some(peek)) = self.email.peek_token(&hash, Purpose::Reset, now) else {
            return ResetDone::Invalid;
        };
        let Some(account) = peek.account.clone() else {
            return ResetDone::Invalid;
        };
        let name = self
            .store()
            .account(&account)
            .map(|a| a.display_name)
            .unwrap_or_default();
        if let Err(w) = password::check(new_password, &peek.email, &name) {
            return ResetDone::Weak(w.to_string());
        }
        let phc = self.hasher.hash(new_password);
        if !matches!(
            self.email.take_token(&hash, Purpose::Reset, now),
            Ok(Some(_))
        ) {
            return ResetDone::Invalid;
        }
        if let Err(e) = self.email.set_password(&account, &phc, now) {
            tracing::warn!(error = %e, "storing the new password");
            return ResetDone::Invalid;
        }
        let _ = self.store().revoke_account(&account);
        let _ = self.sessions.end_sessions(&account, None);
        tracing::info!(account = %account, "password reset: every sign-in ended");
        self.notify_change(&account, Change::PasswordChanged);
        ResetDone::Done
    }

    // ---- add a password to an account (Google) -----------------------------

    /// `POST /account/password` (bearer; `email`, `password`): adds an
    /// e-mail sign-in to the account once the address is confirmed by a
    /// mailed link. Answers 202 in every case (no enumeration); an address
    /// that belongs to another account gets no link.
    pub fn add_password(
        &self,
        authorization: Option<&str>,
        form: &[(String, String)],
        lang: Lang,
    ) -> Result<(), OAuthError> {
        let c = self.bearer(authorization)?;
        let get = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        self.add_password_to(
            &c.sub,
            get("email").unwrap_or_default(),
            get("password").unwrap_or_default(),
            lang,
        )
    }

    /// Adds an e-mail sign-in to the account once the address is confirmed
    /// (the API and the account page, 9.2 H6): the link goes out only when
    /// the address belongs to no account, the answer is the same.
    pub(crate) fn add_password_to(
        &self,
        account_id: &str,
        email: &str,
        pw: &str,
        lang: Lang,
    ) -> Result<(), OAuthError> {
        let email = email.trim().to_owned();
        let bad = |d: String| {
            (
                400,
                ocw_auth::oidc::ErrorResponse::new("invalid_request", d),
            )
        };
        if !valid_email(&email) {
            return Err(bad("not an e-mail address".into()));
        }
        let account = self
            .store()
            .account(account_id)
            .ok_or_else(|| bad("no account".into()))?;
        if account
            .identities
            .iter()
            .any(|i| i.provider == Provider::Password)
        {
            return Err((
                409,
                ocw_auth::oidc::ErrorResponse::new(
                    "conflict",
                    "the account has an e-mail sign-in already",
                ),
            ));
        }
        password::check(pw, &email, &account.display_name).map_err(|w| bad(w.to_string()))?;
        let phc = self.hasher.hash(pw);
        match self
            .store()
            .find_identity(Provider::Password, &email_key(&email))
        {
            Some(_) => {
                tracing::info!(to = %mask(&email), "adding an address of another account: no link")
            }
            None => {
                if let Some(t) = self.put_link(
                    Purpose::Link,
                    Some(account_id),
                    &email,
                    json!({ "phc": phc }),
                    CONFIRM_S,
                ) {
                    let lang = self
                        .email
                        .locale(account_id)
                        .ok()
                        .flatten()
                        .map_or(lang, |l| Lang::parse(&l));
                    self.queue_limited(templates::confirm_link(
                        lang,
                        &email,
                        &account.display_name,
                        &self.link("/confirm", &t),
                    ));
                }
            }
        }
        Ok(())
    }
}

fn same_target(a: &Target, b: &Target) -> bool {
    match (a, b) {
        (Target::App(x), Target::App(y)) => x.state == y.state && x.challenge == y.challenge,
        (Target::Device(x), Target::Device(y)) => x == y,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert!(valid_email("ada.rider@example.org"));
        assert!(valid_email(" Bea+ocw@mail.example.de "));
        for bad in [
            "",
            "ada",
            "ada@",
            "@example.org",
            "ada@example",
            "ada@.example.org",
            "ada@example..org",
            "ada rider@example.org",
            "Ada <ada@example.org>",
            "ada@example.org\r\nBcc: x@example.org",
        ] {
            assert!(!valid_email(bad), "{bad:?}");
        }
        assert!(!valid_email(&format!("{}@example.org", "a".repeat(65))));
        assert_eq!(
            email_key(" Ada.Rider@Example.ORG "),
            "ada.rider@example.org"
        );
    }

    #[test]
    fn the_delay_doubles_to_fifteen_minutes() {
        assert_eq!(
            (0..=12).map(delay_after).collect::<Vec<_>>(),
            [0, 1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 900, 900]
        );
        assert_eq!(delay_after(u32::MAX), 900);
    }
}
