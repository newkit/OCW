//! One-time sign-in codes from the account page (spec 9.2 *Sign-in from
//! the account page*): the signed-in page asks for a code, the app it
//! launches (or a kiosk the rider types it into) exchanges it at `/token`
//! for its own session.
//!
//! A code is 12 characters of [`CHARS`] (consonants only, so no words; 20
//! ^ 12 ≈ 2^52), shown as `XXXX-XXXX-XXXX`; typed in any case, with or
//! without dashes and spaces. It is kept only as its SHA-256, used once
//! (a refused attempt uses it up too), valid [`CODE_S`] seconds, and bound
//! to the account that made it and to the kind of app it was made for
//! ([`AppKind::accepts`]). `/token` is rate-limited per address like
//! every sign-in.

use ocw_auth::{CLIENT_DESKTOP, CLIENT_KIOSK, CLIENT_WEB};

/// How long a code is valid (spec 9.2: about two minutes).
pub const CODE_S: i64 = 120;

/// The characters of a code (as the device flow's user codes).
pub const CHARS: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";

/// Characters in a code.
pub const LEN: usize = 12;

/// The grant type of the exchange at `/token`.
pub use ocw_auth::oidc::GRANT_SIGNIN_CODE;

/// The kind of app a code was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AppKind {
    /// *Ride in the browser*: the browser app (code in the link's
    /// fragment).
    Web,
    /// *Open in the desktop app*: `ocw://signin?code=…` or
    /// `--signin-code`.
    Desktop,
    /// *Sign in a kiosk or another device*: typed or scanned into any app.
    Device,
}

impl AppKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "web" | "browser" => Some(Self::Web),
            "desktop" => Some(Self::Desktop),
            "device" | "kiosk" => Some(Self::Device),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Desktop => "desktop",
            Self::Device => "device",
        }
    }

    /// The app clients that may exchange the code: the browser app's code
    /// only the browser app, the desktop's only the desktop; a code for
    /// another device any of the apps (a kiosk, a headset, a phone's
    /// browser). Never the account pages' own client.
    pub fn accepts(self, client_id: &str) -> bool {
        match self {
            Self::Web => client_id == CLIENT_WEB,
            Self::Desktop => client_id == CLIENT_DESKTOP,
            Self::Device => [CLIENT_WEB, CLIENT_DESKTOP, CLIENT_KIOSK].contains(&client_id),
        }
    }
}

/// A code waiting to be used (by its hash).
#[derive(Debug, Clone)]
pub struct SigninCode {
    pub account: String,
    pub kind: AppKind,
    pub created: i64,
    /// The account page's sign-in time (a deletion still wants a fresh
    /// sign-in).
    pub auth_time: i64,
}

/// A new code from 12 random bytes: [`LEN`] characters of [`CHARS`].
pub fn from_random(r: &[u8; LEN]) -> String {
    r.iter()
        .map(|b| CHARS[*b as usize % CHARS.len()] as char)
        .collect()
}

/// The code as typed (case, spaces and dashes ignored), if it can be one.
pub fn normalize(input: &str) -> Option<String> {
    let c: String = input
        .chars()
        .filter(|c| !matches!(c, '-' | ' ' | '\u{2013}' | '\u{2011}'))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (c.len() == LEN && c.bytes().all(|b| CHARS.contains(&b))).then_some(c)
}

/// `XXXX-XXXX-XXXX` (how the page shows it).
pub fn shown(code: &str) -> String {
    code.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

/// The words for a refused code (the apps show them as they are).
pub const REFUSED: &str =
    "This sign-in code was used already or has expired. Make a new one on your account page.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_typed_in_any_form() {
        let c = from_random(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
        assert_eq!(c.len(), LEN);
        assert_eq!(shown(&c), format!("{}-{}-{}", &c[..4], &c[4..8], &c[8..]));
        assert_eq!(normalize(&shown(&c)).as_deref(), Some(c.as_str()));
        assert_eq!(normalize(&c.to_lowercase()).as_deref(), Some(c.as_str()));
        assert_eq!(
            normalize(&format!(" {} {} {} ", &c[..4], &c[4..8], &c[8..])).as_deref(),
            Some(c.as_str())
        );
        assert_eq!(normalize("BCDF-GHJK"), None, "too short");
        assert_eq!(
            normalize("BCDF-GHJK-LMNA"),
            None,
            "a vowel is no code character"
        );
        assert_eq!(normalize(""), None);
    }

    #[test]
    fn each_kind_is_bound_to_its_apps() {
        assert!(AppKind::Web.accepts(CLIENT_WEB));
        assert!(!AppKind::Web.accepts(CLIENT_DESKTOP));
        assert!(AppKind::Desktop.accepts(CLIENT_DESKTOP));
        assert!(!AppKind::Desktop.accepts(CLIENT_WEB));
        assert!(!AppKind::Desktop.accepts(CLIENT_KIOSK));
        for c in [CLIENT_WEB, CLIENT_DESKTOP, CLIENT_KIOSK] {
            assert!(AppKind::Device.accepts(c), "{c}");
        }
        for k in [AppKind::Web, AppKind::Desktop, AppKind::Device] {
            assert!(!k.accepts(ocw_auth::CLIENT_ACCOUNT_WEB));
            assert_eq!(AppKind::parse(k.id()), Some(k));
        }
    }
}
