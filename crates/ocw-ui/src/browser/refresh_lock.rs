//! The browser's refresh-token handling that survives two loads of the
//! page at once (spec 9.1 *One refresh at a time*).
//!
//! The accounts service rotates the refresh token on every use and
//! revokes the whole sign-in when a rotated one comes back (no grace
//! window). Two tabs, or a page restored from the back/forward cache next
//! to the page that replaced it, would both present the stored token. So
//! refreshing runs under one lock for the origin (Web Locks API
//! `ocw-refresh`, else a timestamped entry in `localStorage`), and inside
//! the lock the page first re-reads the storage and [`decide`]s: use what
//! another tab already refreshed, refresh with the *stored* token (never
//! the page's own, possibly stale one), or drop out when the sign-in is
//! gone. The new token is written to the storage before anything else
//! uses the new access token.
//!
//! This file is pure (the browser glue is in `account.rs`).

use ocw_auth::client::Session;

/// `localStorage`: the lock of the fallback (no Web Locks API).
pub const LOCK_KEY: &str = "ocw.account.lock";
/// `localStorage`: the access token of the stored session ([`Shared`]).
pub const SHARED_KEY: &str = "ocw.account.shared";
/// The name of the Web Lock.
pub const LOCK_NAME: &str = "ocw-refresh";
/// A fallback lock entry older than this (ms) is abandoned.
pub const LOCK_TTL_MS: i64 = 15_000;

/// The access token another tab got with its refresh token (kept in
/// `localStorage` next to the session, so a page that finds a rotated
/// token can use the pair instead of refreshing again).
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Shared {
    /// The refresh token the access token came with.
    pub refresh_token: String,
    pub access_token: String,
    /// Unix seconds.
    pub access_expires_at: i64,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Shared {{ expires_at: {}, tokens: *** }}",
            self.access_expires_at
        )
    }
}

impl Shared {
    pub fn of(s: &Session) -> Option<Self> {
        Some(Self {
            refresh_token: s.refresh_token.clone()?,
            access_token: s.access_token.clone(),
            access_expires_at: s.access_expires_at,
        })
    }
}

/// What to do inside the lock.
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// Another tab already refreshed: this session (stored refresh token
    /// and its access token) is current.
    UseStored(Session),
    /// Ask the server, with this session's (the stored) refresh token.
    Refresh(Session),
    /// The sign-in is gone (another tab signed out) or another account
    /// took its place: this page ends its own session without touching
    /// the storage.
    Dropped(&'static str),
}

/// The decision inside the lock: `own` is the page's session, `stored`
/// what `localStorage` holds now, `shared` the stored access token.
pub fn decide(
    own: &Session,
    stored: Option<&Session>,
    shared: Option<&Shared>,
    now: i64,
) -> Decision {
    let Some(stored) = stored else {
        return Decision::Dropped("Signed out in another tab.");
    };
    if stored.issuer != own.issuer || stored.account_id != own.account_id {
        return Decision::Dropped("Another account signed in in another tab.");
    }
    let Some(rt) = stored.refresh_token.clone() else {
        return Decision::Dropped("Signed out in another tab.");
    };
    if own.refresh_token.as_deref() != Some(rt.as_str())
        && let Some(sh) = shared
        && sh.refresh_token == rt
    {
        let s = Session {
            access_token: sh.access_token.clone(),
            access_expires_at: sh.access_expires_at,
            ..stored.clone()
        };
        if !s.needs_refresh(now) {
            return Decision::UseStored(s);
        }
    }
    Decision::Refresh(stored.clone())
}

/// The fallback lock (no Web Locks API): may this page take it? `entry`
/// is `(owner, taken at ms)` of the lock now in the storage.
pub fn lock_free(entry: Option<(&str, i64)>, me: &str, now_ms: i64) -> bool {
    match entry {
        None => true,
        Some((owner, at)) => owner == me || (now_ms - at).abs() > LOCK_TTL_MS,
    }
}

/// The fallback lock entry as stored: `owner@ms`.
pub fn lock_entry(owner: &str, now_ms: i64) -> String {
    format!("{owner}@{now_ms}")
}

/// Reads an entry written by [`lock_entry`].
pub fn parse_lock_entry(v: &str) -> Option<(&str, i64)> {
    let (o, t) = v.rsplit_once('@')?;
    Some((o, t.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn session(rt: &str, at: &str, exp: i64) -> Session {
        Session {
            issuer: "https://accounts.example.org".into(),
            client_id: "ocw-web".into(),
            access_token: at.into(),
            access_expires_at: exp,
            refresh_token: Some(rt.into()),
            account_id: "acc-ada".into(),
            name: "Ada Rider".into(),
            providers: vec![],
        }
    }

    /// The accounts service: rotation, reuse revokes the family.
    #[derive(Default)]
    struct Server {
        used: HashMap<String, bool>,
        revoked: bool,
        n: u32,
        calls: u32,
    }

    impl Server {
        fn issue(&mut self, now: i64) -> Session {
            self.n += 1;
            let rt = format!("rt{}", self.n);
            self.used.insert(rt.clone(), false);
            session(&rt, &format!("at{}", self.n), now + 600)
        }
        fn refresh(&mut self, rt: &str, now: i64) -> Result<Session, &'static str> {
            self.calls += 1;
            let revoked = self.revoked;
            match self.used.get_mut(rt) {
                None => Err("unknown"),
                Some(_) if revoked => Err("revoked"),
                Some(used) if *used => {
                    self.revoked = true;
                    Err("refresh token reused")
                }
                Some(used) => {
                    *used = true;
                    Ok(self.issue(now))
                }
            }
        }
    }

    /// The origin's `localStorage`.
    #[derive(Default)]
    struct Storage {
        session: Option<Session>,
        shared: Option<Shared>,
    }

    impl Storage {
        fn keep(&mut self, s: &Session) {
            self.session = Some(crate::browser::account::stored(s));
            self.shared = Shared::of(s);
        }
    }

    /// One locked refresh of a page holding `own`.
    fn locked_refresh(
        own: &Session,
        st: &mut Storage,
        srv: &mut Server,
        now: i64,
    ) -> Result<Session, String> {
        match decide(own, st.session.as_ref(), st.shared.as_ref(), now) {
            Decision::UseStored(s) => Ok(s),
            Decision::Dropped(w) => Err(w.into()),
            Decision::Refresh(base) => {
                let n = srv
                    .refresh(base.refresh_token.as_deref().unwrap(), now)
                    .map_err(String::from)?;
                st.keep(&n); // before the access token is used
                Ok(n)
            }
        }
    }

    #[test]
    fn two_tabs_with_the_same_token_stay_signed_in() {
        let mut srv = Server::default();
        let mut st = Storage::default();
        let s0 = srv.issue(0);
        st.keep(&s0);
        // Both tabs find the access token due and queue for the lock.
        let now = 560;
        let a = locked_refresh(&s0, &mut st, &mut srv, now).unwrap();
        let b = locked_refresh(&s0, &mut st, &mut srv, now).unwrap();
        assert!(!srv.revoked);
        // The second tab used the first one's pair: one server call.
        assert_eq!(srv.calls, 1);
        assert_eq!(a.refresh_token, b.refresh_token);
        assert_eq!(b.access_token, a.access_token);
        assert_eq!(st.session.as_ref().unwrap().refresh_token, a.refresh_token);
    }

    #[test]
    fn without_the_lock_the_second_use_would_revoke() {
        let mut srv = Server::default();
        let _ = srv.issue(0);
        assert!(srv.refresh("rt1", 10).is_ok());
        assert!(srv.refresh("rt1", 10).is_err());
        assert!(srv.revoked);
    }

    #[test]
    fn a_page_out_of_the_bfcache_refreshes_with_the_stored_token() {
        let mut srv = Server::default();
        let mut st = Storage::default();
        let s0 = srv.issue(0);
        st.keep(&s0);
        // The new load refreshes at the start ...
        let new_load = locked_refresh(&s0, &mut st, &mut srv, 570).unwrap();
        // ... while the old page, restored from the bfcache, still holds s0
        // and finds its access token due.
        let old = locked_refresh(&s0, &mut st, &mut srv, 600).unwrap();
        assert!(!srv.revoked);
        assert_eq!(old.refresh_token, new_load.refresh_token);
        // Later, the stale page refreshes again: the stored token, a new
        // rotation, still no reuse.
        let later = locked_refresh(&s0, &mut st, &mut srv, 1300).unwrap();
        assert!(!srv.revoked);
        assert_ne!(later.refresh_token, new_load.refresh_token);
    }

    #[test]
    fn an_expired_shared_access_token_is_refreshed_with_the_stored_token() {
        let mut srv = Server::default();
        let mut st = Storage::default();
        let s0 = srv.issue(0);
        st.keep(&s0);
        let a = locked_refresh(&s0, &mut st, &mut srv, 100).unwrap();
        // Ten minutes on, the stored pair is old too.
        let b = locked_refresh(&s0, &mut st, &mut srv, a.access_expires_at + 5).unwrap();
        assert!(!srv.revoked);
        assert_ne!(a.refresh_token, b.refresh_token);
    }

    #[test]
    fn signed_out_in_another_tab_ends_without_a_call() {
        let mut srv = Server::default();
        let s0 = srv.issue(0);
        let d = decide(&s0, None, None, 10);
        assert!(matches!(d, Decision::Dropped(_)));
        assert_eq!(srv.calls, 0);
        let mut other = s0.clone();
        other.account_id = "acc-bea".into();
        assert!(matches!(
            decide(&s0, Some(&other), None, 10),
            Decision::Dropped(_)
        ));
    }

    #[test]
    fn the_fallback_lock() {
        assert!(lock_free(None, "a", 1000));
        assert!(!lock_free(Some(("b", 900)), "a", 1000));
        assert!(lock_free(Some(("a", 900)), "a", 1000));
        assert!(lock_free(Some(("b", 1000 - LOCK_TTL_MS - 1)), "a", 1000));
        let e = lock_entry("x1", 42);
        assert_eq!(parse_lock_entry(&e), Some(("x1", 42)));
        assert_eq!(parse_lock_entry("junk"), None);
    }
}
