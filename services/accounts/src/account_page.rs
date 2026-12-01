//! The account page on the website (spec 9.2 H6), in English and German
//! (`Accept-Language`): the rider name, the sign-ins (add Google, add an
//! e-mail sign-in, remove – never the last), the password and the e-mail
//! address, the mails' language, where the account is signed in (the
//! browsers' web sessions and the apps) with *Sign out everywhere*, the
//! data export and the deletion. Server-rendered like the other pages:
//! no script, every form with the CSRF token, every value escaped, usable
//! with a keyboard and a screen reader (labels, `role="status"` /
//! `role="alert"`), one column on a phone.
//!
//! **9.2.1:** under the rider a read-only summary (the hearts, the bikes
//! and the one on the stand) and the *Workshop* / *Dressing room* buttons
//! that open the browser app signed in (P5, plain links: no script, the
//! CSP unchanged); the portrait's hook (P1 – P4) stays empty – the hooks
//! are [`Extras`], and what is empty is not drawn.

use ocw_auth::Provider;

use crate::pages::{escape, page_in};
use crate::store::Account;
use crate::templates::Lang;
use crate::web::SessionRow;

/// English or German.
fn t<'a>(lang: Lang, en: &'a str, de: &'a str) -> &'a str {
    match lang {
        Lang::En => en,
        Lang::De => de,
    }
}

/// The day of a Unix time (UTC), `YYYY-MM-DD`: when, not where – the
/// sessions list shows no time of day and no place.
pub fn day(unix: i64) -> String {
    // Howard Hinnant's civil-from-days.
    let z = unix.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{m:02}-{d:02}", if m <= 2 { y + 1 } else { y })
}

/// The 9.2.1 hooks: what is empty is not drawn.
#[derive(Debug, Clone, Default)]
pub struct Extras {
    /// The rider's portrait (an image URL on our origin), when rendered
    /// (P1 – P4: not yet).
    pub portrait: Option<String>,
    /// *Workshop* and *Dressing room*: the browser app's URLs
    /// (`open=workshop` / `open=mirror`, [`ride_links`]).
    pub ride_links: Option<(String, String)>,
    /// The garage, read-only (`None`: the workshop was never opened).
    pub garage: Option<GarageSummary>,
}

/// The garage as the account page shows it (read-only, 9.2.1 P5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GarageSummary {
    pub bikes: usize,
    /// The bike on the stand (its name as the workshop shows it).
    pub current: String,
}

/// The browser app's URLs for *Workshop* and *Dressing room* (9.2.1 P5 /
/// P6): `app` (config `ride_app`, maybe with options of its own) with
/// `open=workshop` / `open=mirror` and `return=` the account page.
pub fn ride_links(app: &str, account_page: &str) -> (String, String) {
    let ret: String = form_urlencoded::byte_serialize(account_page.as_bytes()).collect();
    let sep = if app.contains('?') { '&' } else { '?' };
    let link = |open: &str| format!("{app}{sep}open={open}&return={ret}");
    (link("workshop"), link("mirror"))
}

/// Everything the account page shows.
#[derive(Debug, Clone)]
pub struct AccountView {
    pub lang: Lang,
    /// The issuer: forms post under it.
    pub base: String,
    pub csrf: String,
    pub account: Account,
    pub rows: Vec<SessionRow>,
    pub hearts: Option<i64>,
    /// Google can be added (configured and registered).
    pub google: bool,
    /// E-mail accounts are on (the service sends mail).
    pub email_accounts: bool,
    pub mail_lang: Lang,
    /// What just happened (`role="status"`).
    pub notice: Option<String>,
    /// A form's field and what is wrong (`role="alert"`).
    pub errors: Vec<(&'static str, String)>,
    /// The rider name as typed (shown again after an error).
    pub name_typed: Option<String>,
    pub extras: Extras,
}

/// The words of the notices after an action (`/account?m=…`).
pub fn notice(lang: Lang, key: &str) -> Option<&'static str> {
    Some(match key {
        "renamed" => t(
            lang,
            "Your rider name is saved.",
            "Dein Fahrername ist gespeichert.",
        ),
        "linked" => t(
            lang,
            "Google is added: you can sign in with it now.",
            "Google ist hinzugefügt: Du kannst dich jetzt damit anmelden.",
        ),
        "unlinked" => t(
            lang,
            "The sign-in is removed.",
            "Die Anmeldung ist entfernt.",
        ),
        "password" => t(
            lang,
            "Your password is changed. Every other app and browser was signed out.",
            "Dein Passwort ist geändert. Alle anderen Apps und Browser wurden abgemeldet.",
        ),
        "email" => t(
            lang,
            "We sent a link to the new address. Your address changes when you open it (within 24 hours).",
            "Wir haben einen Link an die neue Adresse geschickt. Deine Adresse ändert sich, sobald du ihn öffnest (innerhalb von 24 Stunden).",
        ),
        "added" => t(
            lang,
            "We sent a link to the address. Open it to sign in with it and your password.",
            "Wir haben einen Link an die Adresse geschickt. Öffne ihn, um dich damit und mit deinem Passwort anzumelden.",
        ),
        "ended" => t(
            lang,
            "That sign-in is ended.",
            "Diese Anmeldung ist beendet.",
        ),
        "language" => t(
            lang,
            "The language is saved.",
            "Die Sprache ist gespeichert.",
        ),
        "welcome" => t(
            lang,
            "Welcome! Your account is ready. Sign in with the same e-mail address and password in the apps.",
            "Willkommen! Dein Konto ist bereit. Melde dich in den Apps mit derselben E-Mail-Adresse und demselben Passwort an.",
        ),
        "reauth" => t(
            lang,
            "You signed in again: you can delete the account in the next 15 minutes.",
            "Du hast dich neu angemeldet: Du kannst das Konto in den nächsten 15 Minuten löschen.",
        ),
        _ => return None,
    })
}

fn error_of(errors: &[(&'static str, String)], field: &str) -> String {
    errors
        .iter()
        .filter(|(f, _)| *f == field)
        .map(|(_, e)| format!(r#"<p class="error" role="alert">{}</p>"#, escape(e)))
        .collect()
}

fn csrf_field(csrf: &str) -> String {
    format!(
        r#"<input type="hidden" name="csrf" value="{}">"#,
        escape(csrf)
    )
}

fn provider_label(lang: Lang, p: Provider) -> &'static str {
    match p {
        Provider::Password => t(lang, "E-mail and password", "E-Mail und Passwort"),
        p => p.name(),
    }
}

/// The 9.2.1 portrait (nothing while it is empty).
fn portrait(v: &AccountView) -> String {
    match &v.extras.portrait {
        Some(src) => format!(
            r#"<p><img src="{}" alt="{}" width="256" height="256"></p>"#,
            escape(src),
            escape(t(v.lang, "Your rider", "Dein Fahrer"))
        ),
        None => String::new(),
    }
}

/// Under the rider (9.2.1 P5): the hearts, the bikes, and the buttons
/// into the browser app's workshop and changing corner – or, without
/// them, where the workshop is.
fn rider_summary(v: &AccountView) -> String {
    let l = v.lang;
    let mut rows = Vec::new();
    if let Some(h) = v.hearts {
        rows.push(format!(
            "<li><span>{}</span> <b>{h}</b></li>",
            t(l, "Hearts", "Herzen")
        ));
    }
    if let Some(g) = &v.extras.garage {
        rows.push(format!(
            "<li><span>{}</span> <b>{}</b></li>",
            t(l, "Bikes", "Räder"),
            g.bikes
        ));
        rows.push(format!(
            "<li><span>{}</span> <b>{}</b></li>",
            t(l, "On the stand", "Auf dem Montageständer"),
            escape(&g.current)
        ));
    }
    let mut out = String::new();
    if !rows.is_empty() {
        out.push_str(&format!(
            r#"<ul class="rows summary" aria-label="{}">{}</ul>"#,
            t(l, "Your rider in the apps", "Dein Fahrer in den Apps"),
            rows.concat()
        ));
    }
    match &v.extras.ride_links {
        Some((workshop, mirror)) => out.push_str(&format!(
            r#"<p class="ride-links"><a class="button primary" href="{}">{}</a><a class="button" href="{}">{}</a></p>
<p class="note">{}</p>"#,
            escape(workshop),
            t(l, "Workshop", "Werkstatt"),
            escape(mirror),
            t(l, "Dressing room", "Umkleide"),
            t(
                l,
                "They open the browser app signed in: your bikes and parts, your rider's look and kit. Changes are saved to your account; Back to my account brings you here again. The desktop app has the same workshop.",
                "Sie öffnen die Browser-App angemeldet: deine Räder und Teile, Aussehen und Trikot deines Fahrers. Änderungen werden in deinem Konto gespeichert; „Zurück zu meinem Konto“ bringt dich hierher zurück. Die Desktop-App hat dieselbe Werkstatt."
            ),
        )),
        None => out.push_str(&format!(
            r#"<p class="note">{}</p>"#,
            t(
                l,
                "Your rider's look, the bikes and the workshop are in the apps.",
                "Das Aussehen deines Fahrers, die Räder und die Werkstatt findest du in den Apps."
            )
        )),
    }
    out
}

/// `/account`.
pub fn account(v: &AccountView) -> String {
    let l = v.lang;
    let a = &v.account;
    let post = |path: &str| escape(&format!("{}{path}", v.base));
    let csrf = csrf_field(&v.csrf);
    let mut b = String::new();
    b.push_str(&format!(
        r#"<div class="top"><p>{} <b>{}</b></p><form method="post" action="{}">{csrf}<button class="small" type="submit">{}</button></form></div>"#,
        t(l, "Signed in as", "Angemeldet als"),
        escape(&a.display_name),
        post("/account/signout"),
        t(l, "Sign out", "Abmelden"),
    ));
    if let Some(n) = &v.notice {
        b.push_str(&format!(
            r#"<p class="notice" role="status">{}</p>"#,
            escape(n)
        ));
    }
    b.push_str(&error_of(&v.errors, "form"));
    // 9.2.1: the portrait (P1 – P4, empty until then).
    b.push_str(&portrait(v));

    // The rider.
    let name = v.name_typed.as_deref().unwrap_or(&a.display_name);
    b.push_str(&format!(
        r#"<section aria-labelledby="h-rider"><h2 id="h-rider">{h}</h2>
<form method="post" action="{action}">{csrf}
<label for="name">{label}</label>
<input id="name" type="text" name="name" autocomplete="nickname" required maxlength="64" value="{name}" aria-describedby="name-hint">
<p class="hint" id="name-hint">{hint}</p>
{err}
<button type="submit">{save}</button>
</form>
{summary}</section>"#,
        h = t(l, "Your rider", "Dein Fahrer"),
        action = post("/account/rider"),
        label = t(l, "Rider name", "Fahrername"),
        name = escape(name),
        hint = t(
            l,
            "What other riders see: 2 – 20 characters. No real name needed.",
            "Was andere Fahrer sehen: 2 – 20 Zeichen. Kein echter Name nötig."
        ),
        err = error_of(&v.errors, "name"),
        save = t(l, "Save the name", "Namen speichern"),
        summary = rider_summary(v),
    ));

    // Sign-ins.
    let only_one = a.identities.len() <= 1;
    let mut rows = String::new();
    for i in &a.identities {
        let what = match (&i.email, i.provider) {
            (Some(e), _) => e.clone(),
            (None, _) => i.name.clone(),
        };
        let remove = if only_one {
            String::new()
        } else {
            format!(
                r#"<form method="post" action="{}">{csrf}<input type="hidden" name="provider" value="{}"><button class="small" type="submit" aria-label="{} {}">{}</button></form>"#,
                post("/account/unlink"),
                i.provider.id(),
                t(l, "Remove", "Entfernen"),
                escape(provider_label(l, i.provider)),
                t(l, "Remove", "Entfernen"),
            )
        };
        rows.push_str(&format!(
            "<li><span><b>{}</b><br>{}</span>{remove}</li>",
            escape(provider_label(l, i.provider)),
            escape(&what)
        ));
    }
    let has = |p: Provider| a.identities.iter().any(|i| i.provider == p);
    let mut add = String::new();
    if v.google && !has(Provider::Google) {
        add.push_str(&format!(
            r#"<form method="post" action="{}">{csrf}<input type="hidden" name="provider" value="google"><button type="submit">{}</button></form>"#,
            post("/account/add-provider"),
            t(l, "Add Google", "Google hinzufügen"),
        ));
    }
    if v.email_accounts && !has(Provider::Password) {
        add.push_str(&format!(
            r#"<details{open}><summary>{summary}</summary>
<form method="post" action="{action}">{csrf}
<label for="add-email">{email}</label>
<input id="add-email" type="email" name="email" autocomplete="email" required maxlength="254">
<label for="add-password">{pw}</label>
<input id="add-password" type="password" name="password" autocomplete="new-password" required minlength="12" maxlength="512" aria-describedby="add-hint">
<p class="hint" id="add-hint">{hint}</p>
{err}
<button type="submit">{send}</button>
</form></details>"#,
            open = if v.errors.iter().any(|(f, _)| *f == "add") {
                " open"
            } else {
                ""
            },
            summary = t(
                l,
                "Add an e-mail address and password",
                "E-Mail-Adresse und Passwort hinzufügen"
            ),
            action = post("/account/add-email"),
            email = t(l, "E-mail address", "E-Mail-Adresse"),
            pw = t(l, "Password", "Passwort"),
            hint = t(
                l,
                "At least 12 characters. We mail a link to the address; it signs in once you open it.",
                "Mindestens 12 Zeichen. Wir schicken einen Link an die Adresse; sie meldet an, sobald du ihn öffnest."
            ),
            err = error_of(&v.errors, "add"),
            send = t(l, "Send the link", "Link senden"),
        ));
    }
    b.push_str(&format!(
        r#"<section aria-labelledby="h-signins"><h2 id="h-signins">{h}</h2>
<ul class="rows">{rows}</ul>{err}{last}{add}</section>"#,
        h = t(l, "How you sign in", "Wie du dich anmeldest"),
        err = error_of(&v.errors, "signins"),
        last = if only_one {
            format!(
                r#"<p class="hint">{}</p>"#,
                t(
                    l,
                    "Your only sign-in cannot be removed: add another one first.",
                    "Deine einzige Anmeldung kann nicht entfernt werden: Füge zuerst eine weitere hinzu."
                )
            )
        } else {
            String::new()
        },
    ));

    // Password and address (an e-mail sign-in).
    if has(Provider::Password) {
        b.push_str(&format!(
            r#"<section aria-labelledby="h-password"><h2 id="h-password">{h}</h2>
<form method="post" action="{action}">{csrf}
<label for="pw-current">{cur}</label>
<input id="pw-current" type="password" name="current" autocomplete="current-password" required maxlength="512">
<label for="pw-new">{new}</label>
<input id="pw-new" type="password" name="password" autocomplete="new-password" required minlength="12" maxlength="512" aria-describedby="pw-hint">
<p class="hint" id="pw-hint">{hint}</p>
{err}
<button type="submit">{save}</button>
</form></section>"#,
            h = t(l, "Password", "Passwort"),
            action = post("/account/password/change"),
            cur = t(l, "Current password", "Aktuelles Passwort"),
            new = t(l, "New password", "Neues Passwort"),
            hint = t(
                l,
                "At least 12 characters. Every other app and browser is signed out.",
                "Mindestens 12 Zeichen. Alle anderen Apps und Browser werden abgemeldet."
            ),
            err = error_of(&v.errors, "password"),
            save = t(l, "Change the password", "Passwort ändern"),
        ));
        b.push_str(&format!(
            r#"<section aria-labelledby="h-email"><h2 id="h-email">{h}</h2>
<form method="post" action="{action}">{csrf}
<label for="email-new">{new}</label>
<input id="email-new" type="email" name="email" autocomplete="email" required maxlength="254">
<label for="email-pw">{cur}</label>
<input id="email-pw" type="password" name="current" autocomplete="current-password" required maxlength="512">
<p class="hint">{hint}</p>
{err}
<button type="submit">{send}</button>
</form></section>"#,
            h = t(l, "E-mail address", "E-Mail-Adresse"),
            action = post("/account/email"),
            new = t(l, "New e-mail address", "Neue E-Mail-Adresse"),
            cur = t(l, "Current password", "Aktuelles Passwort"),
            hint = t(
                l,
                "We mail a link to the new address; it replaces the old one once you open it. The old address is told.",
                "Wir schicken einen Link an die neue Adresse; sie ersetzt die alte, sobald du ihn öffnest. Die alte Adresse bekommt eine Nachricht."
            ),
            err = error_of(&v.errors, "email"),
            send = t(l, "Send the link", "Link senden"),
        ));
    }

    // The mails' language.
    let opt = |lang: Lang, label: &str| {
        format!(
            r#"<option value="{}"{}>{}</option>"#,
            lang.id(),
            if v.mail_lang == lang { " selected" } else { "" },
            label
        )
    };
    b.push_str(&format!(
        r#"<section aria-labelledby="h-lang"><h2 id="h-lang">{h}</h2>
<form method="post" action="{action}">{csrf}
<label for="lang">{label}</label>
<select id="lang" name="lang">{en}{de}</select>
<button type="submit">{save}</button>
</form></section>"#,
        h = t(l, "Language", "Sprache"),
        action = post("/account/language"),
        label = t(l, "Language of our mails", "Sprache unserer Mails"),
        en = opt(Lang::En, "English"),
        de = opt(Lang::De, "Deutsch"),
        save = t(l, "Save", "Speichern"),
    ));

    // Sessions.
    let mut list = String::new();
    for r in &v.rows {
        let name = if r.current {
            format!(
                "{} ({})",
                escape(&r.name),
                t(l, "this browser", "dieser Browser")
            )
        } else {
            escape(&r.name)
        };
        let kind = if r.web {
            t(l, "Website", "Webseite")
        } else {
            t(l, "App", "App")
        };
        let end = if r.current {
            String::new()
        } else {
            format!(
                r#"<form method="post" action="{}">{csrf}<input type="hidden" name="id" value="{}"><button class="small" type="submit" aria-label="{} {}">{}</button></form>"#,
                post("/account/sessions/end"),
                escape(&r.id),
                t(l, "Sign out", "Abmelden"),
                name,
                t(l, "Sign out", "Abmelden"),
            )
        };
        list.push_str(&format!(
            r#"<li><span><b>{name}</b> · {kind}<br><span class="note">{signed} {first} · {used} {last}</span></span>{end}</li>"#,
            signed = t(l, "signed in", "angemeldet"),
            first = day(r.signed_in),
            used = t(l, "last used", "zuletzt"),
            last = day(r.last_used),
        ));
    }
    b.push_str(&format!(
        r#"<section aria-labelledby="h-sessions"><h2 id="h-sessions">{h}</h2>
<ul class="rows">{list}</ul>
<form method="post" action="{action}">{csrf}<button type="submit">{all}</button></form>
<p class="hint">{hint}</p></section>"#,
        h = t(l, "Where you are signed in", "Wo du angemeldet bist"),
        action = post("/account/signout-everywhere"),
        all = t(l, "Sign out everywhere", "Überall abmelden"),
        hint = t(
            l,
            "Ends every sign-in, this browser's too. Apps stop within 10 minutes.",
            "Beendet jede Anmeldung, auch die dieses Browsers. Apps hören innerhalb von 10 Minuten auf."
        ),
    ));

    // Your data.
    b.push_str(&format!(
        r#"<section aria-labelledby="h-data"><h2 id="h-data">{h}</h2>
<form method="post" action="{export}">{csrf}<button type="submit">{dl}</button></form>
<a class="button danger" href="{delete}">{del}</a>
<p class="note">{privacy}</p></section>"#,
        h = t(l, "Your data", "Deine Daten"),
        export = post("/account/export"),
        dl = t(
            l,
            "Download my data (JSON)",
            "Meine Daten herunterladen (JSON)"
        ),
        delete = post("/account/delete"),
        del = t(l, "Delete the account …", "Konto löschen …"),
        privacy = t(
            l,
            "We keep your rider name, how you sign in and the game's data – nothing else.",
            "Wir speichern deinen Fahrernamen, wie du dich anmeldest, und die Daten des Spiels – sonst nichts."
        ),
    ));
    page_in(l.id(), t(l, "Your account", "Dein Konto"), &b, true)
}

/// `/account/delete`: the tick, and – when the last sign-in is older than
/// 15 minutes – the password or a new sign-in.
pub fn delete(
    lang: Lang,
    base: &str,
    csrf: &str,
    recent: bool,
    has_password: bool,
    error: Option<&str>,
) -> String {
    let l = lang;
    let proof = if recent {
        String::new()
    } else if has_password {
        format!(
            r#"<label for="del-pw">{}</label>
<input id="del-pw" type="password" name="password" autocomplete="current-password" required maxlength="512">"#,
            t(l, "Your password", "Dein Passwort")
        )
    } else {
        String::new()
    };
    let again = if recent {
        String::new()
    } else {
        format!(
            r#"<p class="note">{} <a href="{}">{}</a></p>"#,
            if has_password {
                t(
                    l,
                    "Or, instead of the password:",
                    "Oder statt des Passworts:",
                )
            } else {
                t(
                    l,
                    "For your safety, sign in again first:",
                    "Zu deiner Sicherheit melde dich zuerst neu an:",
                )
            },
            escape(&format!("{base}/account/reauth")),
            t(l, "Sign in again", "Neu anmelden"),
        )
    };
    let err = error
        .map(|e| format!(r#"<p class="error" role="alert">{}</p>"#, escape(e)))
        .unwrap_or_default();
    let button = if recent || has_password {
        format!(
            r#"<button class="danger" type="submit">{}</button>"#,
            t(l, "Delete my account", "Mein Konto löschen")
        )
    } else {
        String::new()
    };
    page_in(
        l.id(),
        t(l, "Delete the account", "Konto löschen"),
        &format!(
            r#"<p>{what}</p>{err}
<form method="post" action="{action}">{csrf}
<label class="tick"><input type="checkbox" name="confirm" value="yes" required> {tick}</label>
{proof}
{button}
</form>{again}
<p class="links"><a href="{export}">{back}</a></p>"#,
            what = t(
                l,
                "This deletes your account and everything kept with it at once: the rider, the workshop, the hearts, the sign-ins. Backups roll over within 30 days. Download your data first if you want to keep it.",
                "Das löscht dein Konto und alles, was dazu gespeichert ist, sofort: den Fahrer, die Werkstatt, die Herzen, die Anmeldungen. Sicherungen werden innerhalb von 30 Tagen überschrieben. Lade vorher deine Daten herunter, wenn du sie behalten willst."
            ),
            action = escape(&format!("{base}/account/delete")),
            csrf = csrf_field(csrf),
            tick = t(
                l,
                "I understand: this cannot be undone.",
                "Ich verstehe: Das lässt sich nicht rückgängig machen."
            ),
            export = escape(&format!("{base}/account")),
            back = t(l, "Back to the account", "Zurück zum Konto"),
        ),
        false,
    )
}

/// A short page in the reader's language with a link onwards.
pub fn note(
    lang: Lang,
    title: (&str, &str),
    text: (&str, &str),
    link: Option<(&str, &str, &str)>,
) -> String {
    let l = lang;
    let link = link
        .map(|(href, en, de)| {
            format!(
                r#"<p><a class="button primary" href="{}">{}</a></p>"#,
                escape(href),
                t(l, en, de)
            )
        })
        .unwrap_or_default();
    page_in(
        l.id(),
        t(l, title.0, title.1),
        &format!("<p>{}</p>{link}", escape(t(l, text.0, text.1))),
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Identity;

    fn view(lang: Lang) -> AccountView {
        AccountView {
            lang,
            base: "https://ocw.example.org:44433/id".into(),
            csrf: "c\"1".into(),
            account: Account {
                id: "acc_1".into(),
                display_name: "<Ada Rider>".into(),
                created_at: 0,
                identities: vec![Identity {
                    provider: Provider::Password,
                    subject: "ada.rider@example.org".into(),
                    name: "ada.rider@example.org".into(),
                    email: Some("ada.rider@example.org".into()),
                    linked_at: 0,
                    upload: false,
                }],
            },
            rows: vec![
                SessionRow {
                    id: "r1".into(),
                    name: "Firefox on Linux".into(),
                    web: true,
                    signed_in: 1_764_547_200,
                    last_used: 1_764_633_600,
                    current: true,
                },
                SessionRow {
                    id: "r2".into(),
                    name: "Open Cycling World".into(),
                    web: false,
                    signed_in: 0,
                    last_used: 0,
                    current: false,
                },
            ],
            hearts: Some(120),
            google: true,
            email_accounts: true,
            mail_lang: Lang::De,
            notice: Some("<saved>".into()),
            errors: vec![("name", "<taken>".into())],
            name_typed: None,
            extras: Extras::default(),
        }
    }

    #[test]
    fn days_are_utc_dates() {
        assert_eq!(day(0), "1970-01-01");
        assert_eq!(day(1_764_547_200), "2025-12-01");
        assert_eq!(day(951_782_400), "2000-02-29");
        assert_eq!(day(1_798_761_599), "2026-12-31");
    }

    #[test]
    fn the_page_escapes_and_posts_every_form_with_its_token() {
        for lang in [Lang::En, Lang::De] {
            let p = account(&view(lang));
            assert!(!p.contains("<Ada") && p.contains("&lt;Ada Rider&gt;"));
            assert!(!p.contains("<saved>") && !p.contains("<taken>"));
            assert!(!p.contains("<script") && !p.contains("javascript:"));
            let forms = p.matches("<form ").count();
            assert!(forms >= 8, "{forms}");
            assert_eq!(p.matches(r#"name="csrf" value="c&quot;1""#).count(), forms);
            assert_eq!(
                p.matches(r#"method="post" action="https://ocw.example.org:44433/id/account"#)
                    .count(),
                forms,
                "every form posts under the issuer"
            );
            // The only sign-in has no remove button; Google can be added.
            assert!(!p.contains("/account/unlink"));
            assert!(p.contains("/account/add-provider"));
            // This browser's row cannot be ended on its own (Sign out).
            assert_eq!(p.matches("/account/sessions/end").count(), 1);
            assert!(p.contains(r#"<option value="de" selected>"#));
            assert!(p.contains("2025-12-01"));
            // 9.2.1 not shown yet.
            assert!(!p.contains("<img") && !p.contains("open=mirror"));
            assert!(p.contains(r#"role="status""#) && p.contains(r#"role="alert""#));
        }
        assert!(account(&view(Lang::De)).contains(r#"<html lang="de">"#));
        assert!(account(&view(Lang::De)).contains("Überall abmelden"));
        assert!(account(&view(Lang::En)).contains("Sign out everywhere"));
        let mut v = view(Lang::En);
        v.extras = Extras {
            portrait: Some("/id/account/portrait.png".into()),
            ride_links: Some((
                "https://ride.example.org/?open=workshop".into(),
                "https://ride.example.org/?open=mirror".into(),
            )),
            garage: None,
        };
        let p = account(&v);
        assert!(p.contains("Dressing room") && p.contains("portrait.png"));
    }

    /// 9.2.1 P5: the links into the browser app, built from its page and
    /// the account page (encoded), also when the page has options.
    #[test]
    fn the_ride_links_open_the_app_and_come_back() {
        let (w, m) = ride_links(
            "https://newkit.github.io/OCW/",
            "https://ocw.newk.it:44433/id/account",
        );
        assert_eq!(
            w,
            "https://newkit.github.io/OCW/?open=workshop&return=https%3A%2F%2Focw.newk.it%3A44433%2Fid%2Faccount"
        );
        assert_eq!(
            m,
            "https://newkit.github.io/OCW/?open=mirror&return=https%3A%2F%2Focw.newk.it%3A44433%2Fid%2Faccount"
        );
        let (w, _) = ride_links(
            "http://127.0.0.1:8000/?auth=http://127.0.0.1:9000",
            "http://127.0.0.1:9000/account",
        );
        assert_eq!(
            w,
            "http://127.0.0.1:8000/?auth=http://127.0.0.1:9000&open=workshop&return=http%3A%2F%2F127.0.0.1%3A9000%2Faccount"
        );
    }

    /// 9.2.1 P5: under the rider the summary (hearts, bikes, the bike on
    /// the stand) and the two buttons, in both languages; plain links –
    /// no script, no form, no image (the portrait comes with P1 – P4).
    #[test]
    fn the_rider_summary_and_the_buttons() {
        for (lang, words) in [
            (
                Lang::En,
                [
                    "Hearts",
                    "Bikes",
                    "On the stand",
                    "Workshop",
                    "Dressing room",
                ],
            ),
            (
                Lang::De,
                [
                    "Herzen",
                    "Räder",
                    "Auf dem Montageständer",
                    "Werkstatt",
                    "Umkleide",
                ],
            ),
        ] {
            let mut v = view(lang);
            v.extras = Extras {
                portrait: None,
                ride_links: Some(ride_links(
                    "https://newkit.github.io/OCW/",
                    "https://ocw.example.org:44433/id/account",
                )),
                garage: Some(GarageSummary {
                    bikes: 3,
                    current: "Road – <aero> 2".into(),
                }),
            };
            let plain = account(&view(lang));
            let p = account(&v);
            for w in words {
                assert!(p.contains(w), "{lang:?}: {w}");
            }
            assert!(p.contains("<b>120</b>") && p.contains("<b>3</b>"));
            assert!(p.contains("Road – &lt;aero&gt; 2"), "escaped");
            assert!(p.contains(
                r#"href="https://newkit.github.io/OCW/?open=workshop&amp;return=https%3A%2F%2Focw.example.org%3A44433%2Fid%2Faccount""#
            ));
            assert!(p.contains("?open=mirror&amp;return="));
            // Inside the rider's section, after the name.
            let rider = p.find(r#"id="h-rider""#).unwrap();
            let next = p[rider..].find("<section").map_or(p.len(), |i| rider + i);
            let at = p.find("open=workshop").unwrap();
            assert!(at > rider && at < next);
            // No script and no new form; no image until the portrait.
            assert!(!p.contains("<script") && !p.contains("<img"));
            assert_eq!(p.matches("<form ").count(), plain.matches("<form ").count());
            // Without the buttons the page says where the workshop is.
            assert!(
                !plain.contains("open=workshop")
                    && plain.contains(if lang == Lang::En {
                        "in the apps"
                    } else {
                        "in den Apps"
                    })
            );
        }
    }

    #[test]
    fn the_delete_page_asks_for_proof_when_the_sign_in_is_old() {
        let base = "https://ocw.example.org/id";
        let recent = delete(Lang::En, base, "c", true, true, None);
        assert!(!recent.contains(r#"name="password""#) && recent.contains("Delete my account"));
        let old = delete(Lang::En, base, "c", false, true, Some("<wrong>"));
        assert!(old.contains(r#"name="password""#) && old.contains("/account/reauth"));
        assert!(old.contains("&lt;wrong&gt;"));
        let google = delete(Lang::De, base, "c", false, false, None);
        assert!(!google.contains("Mein Konto löschen") && google.contains("Neu anmelden"));
    }
}
