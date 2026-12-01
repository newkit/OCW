//! The accounts service's mails in English and German (spec 9.2 H4, Q6
//! (a)): confirm an address (the link lives 24 hours), reset the password
//! (1 hour), a sign-in method changed, the account deleted – and the
//! answer to a sign-up with an address that already has an account (so
//! the page never tells). Plain text plus a simple HTML part; transactional
//! only, so no unsubscribe link. The language is the browser's at sign-up
//! (`Accept-Language`), kept with the account.

use ocw_auth::Provider;

use crate::email_store::NewMail;
use crate::pages::escape;

/// The languages of the mails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    De,
}

impl Lang {
    pub fn id(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::De => "de",
        }
    }

    pub fn parse(s: &str) -> Self {
        if s.trim().to_ascii_lowercase().starts_with("de") {
            Self::De
        } else {
            Self::En
        }
    }

    /// The browser's first choice of the two (`Accept-Language`, by its
    /// q-values); English otherwise.
    pub fn from_accept(header: Option<&str>) -> Self {
        let Some(h) = header else {
            return Self::En;
        };
        let mut best: Option<(f32, Self)> = None;
        for part in h.split(',') {
            let mut it = part.split(';');
            let tag = it.next().unwrap_or("").trim().to_ascii_lowercase();
            let q = it
                .find_map(|p| p.trim().strip_prefix("q="))
                .and_then(|q| q.parse::<f32>().ok())
                .unwrap_or(1.0);
            let lang = if tag.starts_with("de") {
                Self::De
            } else if tag.starts_with("en") {
                Self::En
            } else {
                continue;
            };
            if best.is_none_or(|(bq, _)| q > bq) {
                best = Some((q, lang));
            }
        }
        best.map_or(Self::En, |(_, l)| l)
    }
}

/// A change of the account's sign-in methods (the security notice).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    PasswordChanged,
    Linked(Provider),
    Unlinked(Provider),
}

fn mail(to: &str, subject: String, paragraphs: &[String], link: Option<(&str, &str)>) -> NewMail {
    let sign = "Open Cycling World – https://ocw.newk.it";
    let mut text = String::new();
    let mut html = String::from(
        "<!doctype html><html><body style=\"font:16px/1.5 system-ui,sans-serif;max-width:34rem\">",
    );
    for (i, p) in paragraphs.iter().enumerate() {
        text.push_str(p);
        text.push_str("\n\n");
        html.push_str(&format!("<p>{}</p>", escape(p)));
        if i == 0
            && let Some((label, url)) = link
        {
            text.push_str(&format!("{url}\n\n"));
            html.push_str(&format!(
                "<p><a href=\"{u}\" style=\"display:inline-block;padding:.6rem 1rem;background:#ff1472;color:#fff;border-radius:.4rem;text-decoration:none\">{l}</a></p><p style=\"font-size:.85rem;color:#666\">{u}</p>",
                u = escape(url),
                l = escape(label)
            ));
        }
    }
    text.push_str(&format!("-- \n{sign}\n"));
    html.push_str(&format!(
        "<p style=\"font-size:.85rem;color:#666\">{}</p></body></html>",
        escape(sign)
    ));
    NewMail {
        to: to.to_owned(),
        subject,
        text,
        html,
    }
}

/// Confirm the address of a new account (the link: 24 hours, once).
pub fn confirm(lang: Lang, to: &str, rider: &str, link: &str) -> NewMail {
    match lang {
        Lang::En => mail(
            to,
            "Confirm your Open Cycling World account".into(),
            &[
                format!("Hello {rider}, please confirm your e-mail address to create your Open Cycling World account:"),
                "The link works once, for 24 hours. Until you open it, there is no account; an address not confirmed within 48 hours is forgotten.".into(),
                "If you did not sign up, ignore this mail: nothing happens.".into(),
            ],
            Some(("Confirm my address", link)),
        ),
        Lang::De => mail(
            to,
            "Bestätige dein Open-Cycling-World-Konto".into(),
            &[
                format!("Hallo {rider}, bitte bestätige deine E-Mail-Adresse, um dein Open-Cycling-World-Konto anzulegen:"),
                "Der Link funktioniert einmal, 24 Stunden lang. Bis du ihn öffnest, gibt es kein Konto; eine Adresse, die nicht innerhalb von 48 Stunden bestätigt wird, wird vergessen.".into(),
                "Wenn du dich nicht angemeldet hast, ignoriere diese Mail: Es passiert nichts.".into(),
            ],
            Some(("Adresse bestätigen", link)),
        ),
    }
}

/// Confirm an address added to an existing account (its password).
pub fn confirm_link(lang: Lang, to: &str, name: &str, link: &str) -> NewMail {
    match lang {
        Lang::En => mail(
            to,
            "Confirm the e-mail sign-in of your Open Cycling World account".into(),
            &[
                format!(
                    "Hello {name}, please confirm this address to sign in to your Open Cycling World account with it and your new password:"
                ),
                "The link works once, for 24 hours.".into(),
                "If you did not ask for this, ignore this mail: nothing changes.".into(),
            ],
            Some(("Confirm my address", link)),
        ),
        Lang::De => mail(
            to,
            "Bestätige die E-Mail-Anmeldung deines Open-Cycling-World-Kontos".into(),
            &[
                format!(
                    "Hallo {name}, bitte bestätige diese Adresse, um dich damit und mit deinem neuen Passwort bei deinem Open-Cycling-World-Konto anzumelden:"
                ),
                "Der Link funktioniert einmal, 24 Stunden lang.".into(),
                "Wenn du das nicht angefordert hast, ignoriere diese Mail: Es ändert sich nichts."
                    .into(),
            ],
            Some(("Adresse bestätigen", link)),
        ),
    }
}

/// Confirm the new address of an account (the account page's *Change
/// e-mail address*, 9.2 H6; the link: 24 hours, once).
pub fn confirm_change(lang: Lang, to: &str, name: &str, link: &str) -> NewMail {
    match lang {
        Lang::En => mail(
            to,
            "Confirm the new address of your Open Cycling World account".into(),
            &[
                format!(
                    "Hello {name}, please confirm this address: once you do, you sign in to your Open Cycling World account with it instead of the old one:"
                ),
                "The link works once, for 24 hours. Your password stays the same.".into(),
                "If you did not ask for this, ignore this mail: nothing changes.".into(),
            ],
            Some(("Confirm my address", link)),
        ),
        Lang::De => mail(
            to,
            "Bestätige die neue Adresse deines Open-Cycling-World-Kontos".into(),
            &[
                format!(
                    "Hallo {name}, bitte bestätige diese Adresse: Danach meldest du dich damit statt mit der alten bei deinem Open-Cycling-World-Konto an:"
                ),
                "Der Link funktioniert einmal, 24 Stunden lang. Dein Passwort bleibt gleich."
                    .into(),
                "Wenn du das nicht angefordert hast, ignoriere diese Mail: Es ändert sich nichts."
                    .into(),
            ],
            Some(("Adresse bestätigen", link)),
        ),
    }
}

/// To the old address after an address change (9.2 H6): where the account
/// went (the new address masked).
pub fn address_changed(lang: Lang, old: &str, new: &str) -> NewMail {
    let new = crate::mail::mask(new);
    match lang {
        Lang::En => mail(
            old,
            "Your Open Cycling World sign-in changed".into(),
            &[
                format!("Your Open Cycling World account now signs in with the address {new} instead of this one."),
                "If this was you, nothing to do. If not, write to the contact address in the imprint at once.".into(),
            ],
            None,
        ),
        Lang::De => mail(
            old,
            "Die Anmeldung deines Open-Cycling-World-Kontos hat sich geändert".into(),
            &[
                format!("Dein Open-Cycling-World-Konto meldet sich jetzt mit der Adresse {new} statt mit dieser an."),
                "Wenn du das warst, ist nichts zu tun. Wenn nicht, schreibe sofort an die Kontaktadresse im Impressum.".into(),
            ],
            None,
        ),
    }
}

/// A sign-up with an address that already has an account: the page says
/// the same as for a new address, the mail tells the owner.
pub fn already_registered(lang: Lang, to: &str, reset_link: &str) -> NewMail {
    match lang {
        Lang::En => mail(
            to,
            "Your Open Cycling World account".into(),
            &[
                "Someone – probably you – tried to create an Open Cycling World account with this address. It already has one. If you forgot your password, set a new one here:".into(),
                "If it was not you, ignore this mail: nothing changed.".into(),
            ],
            Some(("Set a new password", reset_link)),
        ),
        Lang::De => mail(
            to,
            "Dein Open-Cycling-World-Konto".into(),
            &[
                "Jemand – wahrscheinlich du – wollte mit dieser Adresse ein Open-Cycling-World-Konto anlegen. Sie hat schon eines. Wenn du dein Passwort vergessen hast, setze hier ein neues:".into(),
                "Wenn du es nicht warst, ignoriere diese Mail: Es hat sich nichts geändert.".into(),
            ],
            Some(("Neues Passwort setzen", reset_link)),
        ),
    }
}

/// Reset the password (the link: 1 hour, once).
pub fn reset(lang: Lang, to: &str, link: &str) -> NewMail {
    match lang {
        Lang::En => mail(
            to,
            "Set a new password for Open Cycling World".into(),
            &[
                "Someone asked to set a new password for the Open Cycling World account of this address. To choose one, open:".into(),
                "The link works once, for one hour. A new password signs out every app and browser.".into(),
                "If you did not ask for it, ignore this mail: your password stays.".into(),
            ],
            Some(("Set a new password", link)),
        ),
        Lang::De => mail(
            to,
            "Neues Passwort für Open Cycling World".into(),
            &[
                "Jemand hat ein neues Passwort für das Open-Cycling-World-Konto dieser Adresse angefordert. Um eines zu wählen, öffne:".into(),
                "Der Link funktioniert einmal, eine Stunde lang. Ein neues Passwort meldet alle Apps und Browser ab.".into(),
                "Wenn du es nicht angefordert hast, ignoriere diese Mail: Dein Passwort bleibt.".into(),
            ],
            Some(("Neues Passwort setzen", link)),
        ),
    }
}

/// A sign-in method of the account changed.
pub fn changed(lang: Lang, to: &str, change: Change) -> NewMail {
    let what = match (lang, change) {
        (Lang::En, Change::PasswordChanged) => {
            "Your password was changed; every app and browser was signed out.".to_owned()
        }
        (Lang::En, Change::Linked(p)) => format!(
            "{} was added as a way to sign in to your account.",
            label(lang, p)
        ),
        (Lang::En, Change::Unlinked(p)) => format!(
            "{} was removed as a way to sign in to your account.",
            label(lang, p)
        ),
        (Lang::De, Change::PasswordChanged) => {
            "Dein Passwort wurde geändert; alle Apps und Browser wurden abgemeldet.".to_owned()
        }
        (Lang::De, Change::Linked(p)) => format!(
            "{} wurde als Anmeldung zu deinem Konto hinzugefügt.",
            label(lang, p)
        ),
        (Lang::De, Change::Unlinked(p)) => format!(
            "{} wurde als Anmeldung von deinem Konto entfernt.",
            label(lang, p)
        ),
    };
    match lang {
        Lang::En => mail(
            to,
            "Your Open Cycling World sign-in changed".into(),
            &[
                what,
                "If this was you, nothing to do. If not, set a new password with \"Forgot your password?\" on the sign-in page, or write to the contact address in the imprint.".into(),
            ],
            None,
        ),
        Lang::De => mail(
            to,
            "Die Anmeldung deines Open-Cycling-World-Kontos hat sich geändert".into(),
            &[
                what,
                "Wenn du das warst, ist nichts zu tun. Wenn nicht, setze auf der Anmeldeseite mit \"Passwort vergessen?\" ein neues Passwort oder schreibe an die Kontaktadresse im Impressum.".into(),
            ],
            None,
        ),
    }
}

fn label(lang: Lang, p: Provider) -> &'static str {
    match (lang, p) {
        (Lang::En, Provider::Password) => "Your e-mail address with a password",
        (Lang::De, Provider::Password) => "Deine E-Mail-Adresse mit Passwort",
        (_, p) => p.name(),
    }
}

/// The account was deleted.
pub fn deleted(lang: Lang, to: &str) -> NewMail {
    match lang {
        Lang::En => mail(
            to,
            "Your Open Cycling World account was deleted".into(),
            &[
                "Your Open Cycling World account and everything kept with it – the rider, the workshop, the hearts, the sign-ins – were deleted. Backups roll over within 30 days.".into(),
                "Thank you for riding with us. You can always ride without an account, or create a new one.".into(),
            ],
            None,
        ),
        Lang::De => mail(
            to,
            "Dein Open-Cycling-World-Konto wurde gelöscht".into(),
            &[
                "Dein Open-Cycling-World-Konto und alles, was dazu gespeichert war – der Fahrer, die Werkstatt, die Herzen, die Anmeldungen –, wurden gelöscht. Sicherungen werden innerhalb von 30 Tagen überschrieben.".into(),
                "Danke, dass du mit uns gefahren bist. Du kannst jederzeit ohne Konto fahren oder ein neues anlegen.".into(),
            ],
            None,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "https://ocw.example.org/id/confirm?token=abc&x=1";

    #[test]
    fn languages_from_the_browser() {
        assert_eq!(Lang::from_accept(None), Lang::En);
        assert_eq!(Lang::from_accept(Some("de-DE,de;q=0.9,en;q=0.8")), Lang::De);
        assert_eq!(Lang::from_accept(Some("fr-FR,en;q=0.5,de;q=0.4")), Lang::En);
        assert_eq!(Lang::from_accept(Some("en;q=0.3, de-AT;q=0.7")), Lang::De);
        assert_eq!(Lang::from_accept(Some("fr")), Lang::En);
        assert_eq!(Lang::parse("de"), Lang::De);
        assert_eq!(Lang::parse("en-GB"), Lang::En);
    }

    #[test]
    fn every_mail_in_both_languages_with_its_link() {
        let to = "ada.rider@example.org";
        for lang in [Lang::En, Lang::De] {
            let with_link = [
                confirm(lang, to, "Ada Rider", LINK),
                confirm_link(lang, to, "Ada Rider", LINK),
                already_registered(lang, to, LINK),
                reset(lang, to, LINK),
                confirm_change(lang, to, "Ada Rider", LINK),
            ];
            for m in &with_link {
                assert!(m.text.contains(LINK), "{}", m.text);
                // Escaped in the HTML part.
                assert!(m.html.contains("token=abc&amp;x=1"), "{}", m.html);
                assert!(!m.html.contains("<script"));
            }
            for m in [
                changed(lang, to, Change::PasswordChanged),
                changed(lang, to, Change::Linked(Provider::Google)),
                changed(lang, to, Change::Unlinked(Provider::Password)),
                deleted(lang, to),
                address_changed(lang, to, "bea.climber@example.org"),
            ] {
                assert!(!m.text.contains("http://"));
                assert_eq!(m.to, to);
            }
        }
        assert!(
            confirm(Lang::En, "a@example.org", "x", LINK)
                .text
                .contains("24 hours")
        );
        assert!(
            confirm(Lang::De, "a@example.org", "x", LINK)
                .text
                .contains("24 Stunden")
        );
        assert!(
            reset(Lang::En, "a@example.org", LINK)
                .text
                .contains("one hour")
        );
        assert!(
            reset(Lang::De, "a@example.org", LINK)
                .text
                .contains("eine Stunde")
        );
        // The old address sees the new one only masked.
        let m = address_changed(Lang::De, "ada.rider@example.org", "bea.climber@example.org");
        assert!(m.text.contains("b***@e***.org") && !m.text.contains("bea.climber"));
        // A rider name with markup stays text.
        let m = confirm(Lang::En, "a@example.org", "<b>Ada</b>", LINK);
        assert!(m.html.contains("&lt;b&gt;Ada"));
    }
}
