//! Where the e-mail accounts' data lives (spec 9.2 H4 / H5): passwords
//! (only their Argon2id PHC string), the mailed links (only their SHA-256)
//! with the pending sign-ups, each account's mail language, and the mail
//! outbox. [`MemEmail`] in memory (tests, development); PostgreSQL in
//! [`crate::pg`] (migrations `0005` – `0007`).

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// An account's password.
#[derive(Clone, PartialEq, Eq)]
pub struct PasswordRecord {
    /// Argon2id, PHC string with its parameters.
    pub phc: String,
    pub changed_at: i64,
    /// Failed sign-ins since the last good one.
    pub failed: u32,
    /// No sign-in is checked before this time (the growing delay).
    pub next_try_at: i64,
}

impl std::fmt::Debug for PasswordRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "PasswordRecord {{ phc: ***, changed_at: {}, failed: {}, next_try_at: {} }}",
            self.changed_at, self.failed, self.next_try_at
        )
    }
}

/// What a mailed link is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Purpose {
    /// Confirm the address of a sign-up (creates the account).
    Confirm,
    /// Set a new password.
    Reset,
    /// Confirm an address added to an existing account (its password).
    Link,
}

impl Purpose {
    pub fn id(self) -> &'static str {
        match self {
            Self::Confirm => "confirm",
            Self::Reset => "reset",
            Self::Link => "link",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Confirm, Self::Reset, Self::Link]
            .into_iter()
            .find(|p| p.id() == s)
    }
}

/// A mailed link (by the SHA-256 of its token).
#[derive(Debug, Clone, PartialEq)]
pub struct EmailToken {
    pub hash: String,
    pub purpose: Purpose,
    /// The account (reset, link); `None` for a pending sign-up.
    pub account: Option<String>,
    /// The address as typed.
    pub email: String,
    /// The address lower-cased (the identity's subject).
    pub email_key: String,
    /// A sign-up's rider name, password hash, language and the app it came
    /// from; a link's password hash.
    pub data: serde_json::Value,
    pub created_at: i64,
    pub expires_at: i64,
}

/// A mail to send.
#[derive(Clone, PartialEq, Eq)]
pub struct NewMail {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: String,
}

impl std::fmt::Debug for NewMail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the address in full, never the body (it holds links).
        write!(
            f,
            "NewMail {{ to: {}, subject: {:?} }}",
            crate::mail::mask(&self.to),
            self.subject
        )
    }
}

/// A mail in the outbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxMail {
    pub id: i64,
    pub mail: NewMail,
    pub created_at: i64,
    pub attempts: u32,
}

/// The storage of the e-mail accounts and the outbox.
pub trait EmailStore: Send + Sync {
    fn password(&self, account: &str) -> Result<Option<PasswordRecord>, String>;
    /// Sets (or replaces) the password; failures are reset.
    fn set_password(&self, account: &str, phc: &str, now: i64) -> Result<(), String>;
    /// Counts a failed sign-in.
    fn password_failed(&self, account: &str, failed: u32, next_try_at: i64) -> Result<(), String>;
    /// A good sign-in: failures reset.
    fn password_ok(&self, account: &str) -> Result<(), String>;
    fn delete_password(&self, account: &str) -> Result<(), String>;

    /// The language of the account's mails (`en`, `de`).
    fn locale(&self, account: &str) -> Result<Option<String>, String>;
    fn set_locale(&self, account: &str, locale: &str) -> Result<(), String>;

    fn put_token(&self, token: EmailToken) -> Result<(), String>;
    /// The token, if unused and not expired (it stays usable).
    fn peek_token(
        &self,
        hash: &str,
        purpose: Purpose,
        now: i64,
    ) -> Result<Option<EmailToken>, String>;
    /// Uses the token: returns it once if it was unused and not expired
    /// (atomic: of two uses only one gets it).
    fn take_token(
        &self,
        hash: &str,
        purpose: Purpose,
        now: i64,
    ) -> Result<Option<EmailToken>, String>;
    /// Forgets every token created before `before` (pending sign-ups after
    /// 48 hours); the number forgotten.
    fn purge_tokens(&self, before: i64) -> Result<u64, String>;
    /// Forgets the account's unused tokens of `purpose` (a new reset
    /// link replaces the old ones).
    fn drop_tokens(&self, account: &str, purpose: Purpose) -> Result<(), String>;
    /// The account's password and tokens (its deletion).
    fn delete_account_data(&self, account: &str) -> Result<(), String>;

    fn enqueue(&self, mail: NewMail, now: i64) -> Result<(), String>;
    /// Claims up to `limit` mails that are due: each is held back for
    /// `lease_s` (so another mailer never sends it at the same time) and
    /// returned.
    fn claim_due(&self, now: i64, lease_s: i64, limit: usize) -> Result<Vec<OutboxMail>, String>;
    /// Sent: deleted.
    fn mail_sent(&self, id: i64) -> Result<(), String>;
    /// Not sent: tried again at `next_try_at`.
    fn mail_failed(
        &self,
        id: i64,
        attempts: u32,
        next_try_at: i64,
        error: &str,
    ) -> Result<(), String>;
    /// Gives up on a mail (deleted unsent).
    fn mail_dropped(&self, id: i64) -> Result<(), String>;
    /// When the oldest unsent mail was written (monitoring).
    fn outbox_oldest(&self) -> Result<Option<i64>, String>;
    /// Mails waiting (tests, monitoring).
    fn outbox_len(&self) -> Result<usize, String>;
}

#[derive(Default)]
struct OutboxRow {
    mail: Option<NewMail>,
    created_at: i64,
    attempts: u32,
    next_try_at: i64,
}

#[derive(Default)]
struct MemData {
    passwords: HashMap<String, PasswordRecord>,
    locales: HashMap<String, String>,
    /// hash → (token, used)
    tokens: HashMap<String, (EmailToken, bool)>,
    outbox: BTreeMap<i64, OutboxRow>,
    next_id: i64,
}

/// In memory (tests, development, the file store's companion).
#[derive(Default)]
pub struct MemEmail(Mutex<MemData>);

impl MemEmail {
    fn with<R>(&self, f: impl FnOnce(&mut MemData) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl EmailStore for MemEmail {
    fn password(&self, account: &str) -> Result<Option<PasswordRecord>, String> {
        Ok(self.with(|d| d.passwords.get(account).cloned()))
    }

    fn set_password(&self, account: &str, phc: &str, now: i64) -> Result<(), String> {
        self.with(|d| {
            d.passwords.insert(
                account.to_owned(),
                PasswordRecord {
                    phc: phc.to_owned(),
                    changed_at: now,
                    failed: 0,
                    next_try_at: 0,
                },
            )
        });
        Ok(())
    }

    fn password_failed(&self, account: &str, failed: u32, next_try_at: i64) -> Result<(), String> {
        self.with(|d| {
            if let Some(p) = d.passwords.get_mut(account) {
                p.failed = failed;
                p.next_try_at = next_try_at;
            }
        });
        Ok(())
    }

    fn password_ok(&self, account: &str) -> Result<(), String> {
        self.password_failed(account, 0, 0)
    }

    fn delete_password(&self, account: &str) -> Result<(), String> {
        self.with(|d| d.passwords.remove(account));
        Ok(())
    }

    fn locale(&self, account: &str) -> Result<Option<String>, String> {
        Ok(self.with(|d| d.locales.get(account).cloned()))
    }

    fn set_locale(&self, account: &str, locale: &str) -> Result<(), String> {
        self.with(|d| d.locales.insert(account.to_owned(), locale.to_owned()));
        Ok(())
    }

    fn put_token(&self, token: EmailToken) -> Result<(), String> {
        self.with(|d| d.tokens.insert(token.hash.clone(), (token, false)));
        Ok(())
    }

    fn peek_token(
        &self,
        hash: &str,
        purpose: Purpose,
        now: i64,
    ) -> Result<Option<EmailToken>, String> {
        Ok(self.with(|d| {
            d.tokens
                .get(hash)
                .filter(|(t, used)| !used && t.purpose == purpose && now < t.expires_at)
                .map(|(t, _)| t.clone())
        }))
    }

    fn take_token(
        &self,
        hash: &str,
        purpose: Purpose,
        now: i64,
    ) -> Result<Option<EmailToken>, String> {
        Ok(self.with(|d| {
            let (t, used) = d.tokens.get_mut(hash)?;
            if *used || t.purpose != purpose || now >= t.expires_at {
                return None;
            }
            *used = true;
            Some(t.clone())
        }))
    }

    fn purge_tokens(&self, before: i64) -> Result<u64, String> {
        Ok(self.with(|d| {
            let n = d.tokens.len();
            d.tokens.retain(|_, (t, _)| t.created_at >= before);
            (n - d.tokens.len()) as u64
        }))
    }

    fn drop_tokens(&self, account: &str, purpose: Purpose) -> Result<(), String> {
        self.with(|d| {
            d.tokens.retain(|_, (t, used)| {
                *used || t.purpose != purpose || t.account.as_deref() != Some(account)
            })
        });
        Ok(())
    }

    fn delete_account_data(&self, account: &str) -> Result<(), String> {
        self.with(|d| {
            d.passwords.remove(account);
            d.locales.remove(account);
            d.tokens
                .retain(|_, (t, _)| t.account.as_deref() != Some(account));
        });
        Ok(())
    }

    fn enqueue(&self, mail: NewMail, now: i64) -> Result<(), String> {
        self.with(|d| {
            d.next_id += 1;
            let id = d.next_id;
            d.outbox.insert(
                id,
                OutboxRow {
                    mail: Some(mail),
                    created_at: now,
                    attempts: 0,
                    next_try_at: now,
                },
            );
        });
        Ok(())
    }

    fn claim_due(&self, now: i64, lease_s: i64, limit: usize) -> Result<Vec<OutboxMail>, String> {
        Ok(self.with(|d| {
            let mut out = Vec::new();
            for (id, row) in d.outbox.iter_mut() {
                if out.len() >= limit {
                    break;
                }
                if row.next_try_at <= now
                    && let Some(m) = &row.mail
                {
                    row.next_try_at = now + lease_s;
                    out.push(OutboxMail {
                        id: *id,
                        mail: m.clone(),
                        created_at: row.created_at,
                        attempts: row.attempts,
                    });
                }
            }
            out
        }))
    }

    fn mail_sent(&self, id: i64) -> Result<(), String> {
        self.with(|d| d.outbox.remove(&id));
        Ok(())
    }

    fn mail_failed(
        &self,
        id: i64,
        attempts: u32,
        next_try_at: i64,
        _error: &str,
    ) -> Result<(), String> {
        self.with(|d| {
            if let Some(r) = d.outbox.get_mut(&id) {
                r.attempts = attempts;
                r.next_try_at = next_try_at;
            }
        });
        Ok(())
    }

    fn mail_dropped(&self, id: i64) -> Result<(), String> {
        self.mail_sent(id)
    }

    fn outbox_oldest(&self) -> Result<Option<i64>, String> {
        Ok(self.with(|d| d.outbox.values().map(|r| r.created_at).min()))
    }

    fn outbox_len(&self) -> Result<usize, String> {
        Ok(self.with(|d| d.outbox.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(hash: &str, purpose: Purpose, account: Option<&str>, at: i64) -> EmailToken {
        EmailToken {
            hash: hash.into(),
            purpose,
            account: account.map(str::to_owned),
            email: "Ada.Rider@example.org".into(),
            email_key: "ada.rider@example.org".into(),
            data: serde_json::json!({}),
            created_at: at,
            expires_at: at + 3600,
        }
    }

    #[test]
    fn tokens_are_single_use_and_expire() {
        let s = MemEmail::default();
        s.put_token(token("h", Purpose::Reset, Some("a"), 100))
            .unwrap();
        assert!(s.peek_token("h", Purpose::Confirm, 200).unwrap().is_none());
        assert!(s.peek_token("h", Purpose::Reset, 200).unwrap().is_some());
        assert!(
            s.take_token("h", Purpose::Reset, 3700).unwrap().is_none(),
            "expired"
        );
        assert!(s.take_token("h", Purpose::Reset, 200).unwrap().is_some());
        assert!(
            s.take_token("h", Purpose::Reset, 201).unwrap().is_none(),
            "used"
        );
        assert!(s.peek_token("h", Purpose::Reset, 201).unwrap().is_none());
        s.put_token(token("p", Purpose::Confirm, None, 100))
            .unwrap();
        s.put_token(token("q", Purpose::Confirm, None, 5000))
            .unwrap();
        assert_eq!(s.purge_tokens(1000).unwrap(), 2);
        assert!(s.peek_token("q", Purpose::Confirm, 5001).unwrap().is_some());
        s.put_token(token("r", Purpose::Reset, Some("a"), 5000))
            .unwrap();
        s.drop_tokens("a", Purpose::Reset).unwrap();
        assert!(s.peek_token("r", Purpose::Reset, 5001).unwrap().is_none());
    }

    #[test]
    fn the_outbox_claims_each_mail_once() {
        let s = MemEmail::default();
        let m = NewMail {
            to: "bea.climber@example.org".into(),
            subject: "Hi".into(),
            text: "t".into(),
            html: "h".into(),
        };
        assert!(!format!("{m:?}").contains("bea.climber"));
        s.enqueue(m.clone(), 10).unwrap();
        let due = s.claim_due(10, 300, 10).unwrap();
        assert_eq!(due.len(), 1);
        assert!(s.claim_due(11, 300, 10).unwrap().is_empty(), "leased");
        s.mail_failed(due[0].id, 1, 70, "451").unwrap();
        assert!(s.claim_due(69, 300, 10).unwrap().is_empty());
        let again = s.claim_due(70, 300, 10).unwrap();
        assert_eq!(again[0].attempts, 1);
        assert_eq!(s.outbox_oldest().unwrap(), Some(10));
        s.mail_sent(again[0].id).unwrap();
        assert_eq!(s.outbox_len().unwrap(), 0);
        assert!(s.claim_due(1000, 300, 10).unwrap().is_empty());
    }

    #[test]
    fn passwords_never_print_their_hash() {
        let s = MemEmail::default();
        s.set_password("a", "$argon2id$v=19$m=8,t=1,p=1$c2FsdA$aGFzaA", 5)
            .unwrap();
        let p = s.password("a").unwrap().unwrap();
        assert!(!format!("{p:?}").contains("argon2"));
        s.password_failed("a", 3, 99).unwrap();
        assert_eq!(s.password("a").unwrap().unwrap().failed, 3);
        s.password_ok("a").unwrap();
        assert_eq!(s.password("a").unwrap().unwrap().next_try_at, 0);
        s.delete_account_data("a").unwrap();
        assert!(s.password("a").unwrap().is_none());
    }
}
