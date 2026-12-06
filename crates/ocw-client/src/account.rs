//! The Account page (spec §9.1, Settings → Account), shared by the desktop
//! and the browser: what the app's sign-in glue reports ([`AccountInfo`])
//! → the page's rows (each a console line of the `account` command), its
//! text and status line. Anonymous riding stays (Phase 10 Q5): signing in
//! is optional.
//!
//! One generic *Sign in* (9.1.1, decided 2026-12-01: "the in game function
//! should be generic sign in and use the sign in function of ocw.newk.it"):
//! it opens the account server's own sign-in page (`/authorize` without
//! `provider`), where the rider picks Google, an e-mail address and
//! password, or later Strava – the apps name no provider. Signed in,
//! *Manage account* opens the server's account page (9.2 H6).

pub use ocw_auth::Provider;

use crate::menu::pages::{Activate, Page, Row};

/// The page's explanation: generic, no provider names (the server's page
/// shows the ways to sign in).
pub const NOTE: &str = "Sign in to keep your rider, bikes and hearts on every device - the account server's page lets you choose how. You can always ride without an account.";

/// The account server's account page (9.2 H6): `<issuer>/account`.
pub fn manage_url(issuer: &str) -> String {
    format!("{}/account", issuer.trim_end_matches('/'))
}

/// Where a sign-in stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum AccountState {
    #[default]
    SignedOut,
    /// The browser is open at the server's sign-in page (or a provider's).
    Waiting {
        /// The provider asked for (`account signin google`); `None`: the
        /// server's own page with its choice.
        provider: Option<Provider>,
        /// Linking it to the signed-in account.
        linking: bool,
    },
    /// The device flow (kiosk, headset): the code to confirm on a phone.
    DeviceCode {
        user_code: String,
        /// Where to enter it.
        uri: String,
        /// Unix seconds.
        expires_at: i64,
    },
    SignedIn {
        name: String,
        providers: Vec<Provider>,
    },
}

/// What the Account page shows (the app's sign-in glue fills it in).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountInfo {
    /// The accounts backend (`None`: sign-in is not set up in this app).
    pub issuer: Option<String>,
    pub state: AccountState,
    /// The last notice or error ("Sign-in cancelled").
    pub message: Option<String>,
    /// The ways to sign in the server offers (its discovery's
    /// `ocw_providers`, spec 9.2 H3: the public one has Google and e-mail,
    /// Strava is postponed); `None`: not known yet. It only decides
    /// whether sign-in is offered at all – the server's page shows the
    /// choice.
    pub providers: Option<Vec<Provider>>,
    /// The account page's one-time sign-in code being typed under *Sign
    /// in with a code* (spec 9.2), as the row shows it; `None`: not typing.
    pub code_typing: Option<String>,
}

impl AccountInfo {
    /// Whether the server offers any way to sign in (its discovery names
    /// one, or it is not known yet).
    pub fn offers_sign_in(&self) -> bool {
        self.providers.as_ref().is_none_or(|ps| !ps.is_empty())
    }

    /// The page's explanation: generic, no provider names.
    pub fn note(&self) -> String {
        NOTE.into()
    }

    /// The account server's account page, if sign-in is set up.
    pub fn manage_url(&self) -> Option<String> {
        self.issuer.as_deref().map(manage_url)
    }

    pub fn signed_in(&self) -> bool {
        matches!(self.state, AccountState::SignedIn { .. })
    }

    /// One line for the page's status strip and the console.
    pub fn status(&self) -> String {
        if self.issuer.is_none() {
            return "Sign-in is not set up (no account server): riding anonymously".into();
        }
        match &self.state {
            AccountState::SignedOut => "Not signed in: riding anonymously".into(),
            AccountState::Waiting { provider, linking } => match (provider, linking) {
                (Some(p), true) => format!("Linking {} in your browser ...", p.name()),
                (Some(p), false) => format!("Signing in with {} in your browser ...", p.name()),
                (None, _) => "Signing in in your browser ...".into(),
            },
            AccountState::DeviceCode { user_code, .. } => {
                format!("Waiting for the code {user_code} ...")
            }
            AccountState::SignedIn { name, providers } => format!(
                "Signed in as {name} ({})",
                providers
                    .iter()
                    .map(|p| p.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// The text under the title: the code to enter while the device flow
    /// waits, and the last message.
    pub fn text(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let AccountState::DeviceCode { user_code, uri, .. } = &self.state {
            out.push(format!("On your phone, open {uri}"));
            out.push(format!("and enter the code   {user_code}"));
        }
        if let Some(m) = &self.message {
            out.push(m.clone());
        }
        out
    }
}

fn info_row(label: &str, value: Option<String>) -> Row {
    Row {
        label: label.into(),
        value,
        left: None,
        right: None,
        confirm: Some(Activate::Disabled),
    }
}

/// The rows of the Account page. `desktop`: the desktop app (the device
/// flow for kiosks, the rider profiles).
pub fn rows(info: &AccountInfo, desktop: bool) -> Vec<Row> {
    let mut out = Vec::new();
    if info.issuer.is_none() {
        out.push(info_row("Sign-in", Some("not set up in this app".into())));
    } else {
        match &info.state {
            AccountState::SignedOut if !info.offers_sign_in() => {
                out.push(info_row(
                    "Sign-in",
                    Some("not offered by the server yet".into()),
                ));
            }
            AccountState::SignedOut => {
                // One generic row: the server's page offers the ways to
                // sign in (Google, e-mail, later Strava).
                out.push(Row::action("Sign in", "account signin"));
                // The account page's one-time code typed in (spec 9.2: a
                // kiosk or another device), in both apps.
                let mut code = Row::action("Sign in with a code", "account code");
                code.value = info.code_typing.clone();
                out.push(code);
                if desktop {
                    // The device flow: this app shows a code, a phone
                    // confirms it (its page on the server offers the same
                    // ways).
                    out.push(Row::action(
                        "Sign in on a phone (kiosk)",
                        "account signin --code",
                    ));
                }
            }
            AccountState::Waiting { .. } | AccountState::DeviceCode { .. } => {
                out.push(info_row("Status", Some(info.status())));
                out.push(Row::action("Cancel the sign-in", "account cancel"));
            }
            AccountState::SignedIn { name, providers } => {
                out.push(info_row(
                    "Signed in",
                    Some(format!(
                        "{name} ({})",
                        providers
                            .iter()
                            .map(|p| p.name())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                ));
                // Linking, unlinking, the password and the rest: the
                // server's account page (9.2 H6).
                out.push(Row::action("Manage account", "account manage"));
                out.push(Row::action("Sign out", "account signout"));
            }
        }
    }
    if desktop {
        out.push(Row {
            label: "Rider profiles".into(),
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::Open(Page::Riders)),
        });
        // The activities folder: everything OCW saves (spec §2.8.1; the
        // Settings page is full).
        out.push(Row {
            label: "Folders".into(),
            value: Some("~/Activities/OCW".into()),
            left: None,
            right: None,
            confirm: Some(Activate::Open(Page::Folders)),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match &r.confirm {
                Some(Activate::Command(l)) => l.clone(),
                Some(Activate::Open(p)) => format!("open {p:?}"),
                Some(Activate::Disabled) => format!("({})", r.label),
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn info(state: AccountState) -> AccountInfo {
        AccountInfo {
            issuer: Some("https://accounts.example.org".into()),
            state,
            message: None,
            providers: None,
            code_typing: None,
        }
    }

    /// Signed out: one generic *Sign in* (the server's page offers the
    /// choice) and on the desktop the code – whatever the server offers.
    #[test]
    fn signed_out_offers_one_sign_in_and_the_code() {
        let mut i = info(AccountState::SignedOut);
        for providers in [
            None,
            Some(vec![Provider::Google]),
            Some(vec![Provider::Google, Provider::Password]),
            Some(Provider::EVERY.to_vec()),
        ] {
            i.providers = providers;
            assert_eq!(
                lines(&rows(&i, true)),
                [
                    "account signin",
                    "account code",
                    "account signin --code",
                    "open Riders",
                    "open Folders"
                ]
            );
            assert_eq!(lines(&rows(&i, false)), ["account signin", "account code"]);
            assert_eq!(rows(&i, true)[0].label, "Sign in");
            // The account page's code typed in (spec 9.2), both apps.
            assert_eq!(rows(&i, false)[1].label, "Sign in with a code");
            assert_eq!(rows(&i, true)[2].label, "Sign in on a phone (kiosk)");
            for r in rows(&i, true) {
                for p in Provider::EVERY {
                    assert!(!r.label.contains(p.name()), "{}", r.label);
                }
            }
        }
        assert!(i.status().contains("anonymously"));
        // While the code is typed the row shows it.
        i.code_typing = Some("BCDF-GH|".into());
        assert_eq!(rows(&i, false)[1].value.as_deref(), Some("BCDF-GH|"));
        i.code_typing = None;
        // A server that offers no way to sign in says so.
        i.providers = Some(vec![]);
        assert_eq!(
            lines(&rows(&i, true)),
            ["(Sign-in)", "open Riders", "open Folders"]
        );
        assert_eq!(lines(&rows(&i, false)), ["(Sign-in)"]);
        assert_eq!(
            rows(&i, false)[0].value.as_deref(),
            Some("not offered by the server yet")
        );
    }

    /// Signed in: the name with the linked providers, *Manage account*
    /// (the server's account page) and *Sign out* – no link rows.
    #[test]
    fn signed_in_manages_the_account_on_the_server() {
        for providers in [
            vec![Provider::Google],
            vec![Provider::Password],
            vec![Provider::Google, Provider::Strava],
        ] {
            let i = info(AccountState::SignedIn {
                name: "Ada Rider".into(),
                providers,
            });
            assert_eq!(
                lines(&rows(&i, false)),
                ["(Signed in)", "account manage", "account signout"]
            );
            assert_eq!(rows(&i, false)[1].label, "Manage account");
            assert_eq!(
                lines(&rows(&i, true)),
                [
                    "(Signed in)",
                    "account manage",
                    "account signout",
                    "open Riders",
                    "open Folders"
                ]
            );
        }
        let i = info(AccountState::SignedIn {
            name: "Ada Rider".into(),
            providers: vec![Provider::Google, Provider::Password],
        });
        assert_eq!(
            rows(&i, false)[0].value.as_deref(),
            Some("Ada Rider (Google, E-mail)")
        );
        assert_eq!(i.status(), "Signed in as Ada Rider (Google, E-mail)");
        assert_eq!(
            i.manage_url().as_deref(),
            Some("https://accounts.example.org/account")
        );
        assert_eq!(
            manage_url("https://ocw.example.org:44433/id/"),
            "https://ocw.example.org:44433/id/account"
        );
        assert_eq!(AccountInfo::default().manage_url(), None);
    }

    /// The note is generic: no provider names (the server's page has the
    /// choice; 9.1.1, 2026-12-01).
    #[test]
    fn the_note_names_no_provider() {
        let mut i = info(AccountState::SignedOut);
        for providers in [
            None,
            Some(vec![Provider::Google]),
            Some(Provider::EVERY.to_vec()),
        ] {
            i.providers = providers;
            let n = i.note();
            assert!(
                n.starts_with("Sign in to keep your rider, bikes and hearts"),
                "{n}"
            );
            for p in Provider::EVERY {
                assert!(!n.contains(p.name()), "{n}");
            }
            assert!(n.is_ascii());
        }
    }

    #[test]
    fn waiting_names_a_provider_only_when_one_was_asked_for() {
        let mut w = info(AccountState::Waiting {
            provider: None,
            linking: false,
        });
        assert_eq!(w.status(), "Signing in in your browser ...");
        w.state = AccountState::Waiting {
            provider: Some(Provider::Google),
            linking: false,
        };
        assert_eq!(w.status(), "Signing in with Google in your browser ...");
        w.state = AccountState::Waiting {
            provider: Some(Provider::Strava),
            linking: true,
        };
        assert_eq!(w.status(), "Linking Strava in your browser ...");
    }

    #[test]
    fn waiting_and_the_device_code() {
        let d = info(AccountState::DeviceCode {
            user_code: "BCDF-GHJK".into(),
            uri: "https://accounts.example.org/device".into(),
            expires_at: 0,
        });
        assert_eq!(
            lines(&rows(&d, true)),
            ["(Status)", "account cancel", "open Riders", "open Folders"]
        );
        assert_eq!(
            d.text(),
            [
                "On your phone, open https://accounts.example.org/device",
                "and enter the code   BCDF-GHJK"
            ]
        );
        let none = AccountInfo::default();
        assert_eq!(lines(&rows(&none, false)), ["(Sign-in)"]);
        // The ten-foot rule: at most six rows (the shared menu adds
        // *Trusted world keys*, so five here).
        for s in [
            AccountState::SignedOut,
            AccountState::SignedIn {
                name: "x".into(),
                providers: Provider::EVERY.to_vec(),
            },
        ] {
            assert!(rows(&info(s), true).len() <= 5);
        }
    }
}
