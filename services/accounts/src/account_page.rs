//! The account pages on the website (spec 9.2 H6), in English and German
//! (`Accept-Language`), in four parts with a small navigation (the user,
//! 2026-12-01: "restructure the account site in a reasonable way"):
//!
//! - **Overview** (`/account`): the greeting, the rider's read-only
//!   summary (hearts, bikes, the bike on the stand) with *Workshop* and
//!   *Dressing room* (9.2.1 P5 / P6), the portrait's hook, and *Download
//!   OCW* (the latest release per platform, the visitor's system first).
//! - **Profile** (`/account/profile`): every plain setting – the rider
//!   name, the mails' language – in **one form with one *Save changes***
//!   (the user, 2026-12-01: "instead of having multiple save buttons in
//!   there, reduce it to one, saving all changes").
//! - **Sign-in & security** (`/account/security`): the sign-ins (add
//!   Google, add an e-mail sign-in, remove – never the last), the password,
//!   the e-mail address, where the account is signed in with *Sign out
//!   everywhere*. These keep their own buttons: they are actions, not
//!   settings, and each needs its own proof (the current password, a
//!   mailed link, a sign-in at the provider).
//! - **Your data** (`/account/data`): the export and the deletion.
//!
//! Every page has the bar (the logo to the home page, who is signed in,
//! *Sign out*) and the tabs. Server-rendered like the other pages: no
//! script, every form with the CSRF token, every value escaped, usable
//! with a keyboard and a screen reader (labels, `aria-current`,
//! `role="status"` / `role="alert"`), one column on a phone.

use ocw_auth::Provider;

use crate::downloads::{Offer, Platform};
use crate::pages::{escape, page_full, page_in};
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

/// The four parts of the account pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Profile,
    Security,
    Data,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Overview, Tab::Profile, Tab::Security, Tab::Data];

    /// The page's path under the issuer.
    pub fn path(self) -> &'static str {
        match self {
            Tab::Overview => "/account",
            Tab::Profile => "/account/profile",
            Tab::Security => "/account/security",
            Tab::Data => "/account/data",
        }
    }

    fn label(self, l: Lang) -> &'static str {
        match self {
            Tab::Overview => t(l, "Overview", "Übersicht"),
            Tab::Profile => t(l, "Profile", "Profil"),
            Tab::Security => t(l, "Sign-in & security", "Anmeldung & Sicherheit"),
            Tab::Data => t(l, "Your data", "Deine Daten"),
        }
    }

    /// The page's title.
    fn title(self, l: Lang) -> &'static str {
        match self {
            Tab::Overview => t(l, "Your account", "Dein Konto"),
            _ => self.label(l),
        }
    }

    /// The page a notice (`?m=…`) belongs to: after an action the browser
    /// comes back to the page of its form.
    pub fn of_notice(key: &str) -> Tab {
        match key {
            "saved" | "unchanged" | "renamed" | "language" => Tab::Profile,
            "linked" | "unlinked" | "password" | "email" | "added" | "ended" => Tab::Security,
            _ => Tab::Overview,
        }
    }
}

/// What every account page has: the bar and the tabs.
#[derive(Debug, Clone)]
pub struct Shell {
    pub lang: Lang,
    /// The issuer: forms post under it.
    pub base: String,
    /// The home page (the game domain's root).
    pub home: String,
    pub csrf: String,
    /// The rider name (who is signed in).
    pub name: String,
}

/// The home page of an issuer: its origin's root
/// (`https://ocw.example.org:44433/id` → `https://ocw.example.org:44433/`).
pub fn home_of(issuer: &str) -> String {
    let after = issuer.find("://").map_or(0, |i| i + 3);
    match issuer[after..].find('/') {
        Some(i) => format!("{}/", &issuer[..after + i]),
        None => format!("{issuer}/"),
    }
}

/// The logo (`artwork/logos/ocw.svg`) inline: the CSP loads no image.
fn logo() -> String {
    const SVG: &str = include_str!("../../../artwork/logos/ocw.svg");
    let at = SVG.find("<svg").unwrap_or(0);
    SVG[at..].trim_end().replacen(
        r#"width="512" height="512""#,
        r#"width="40" height="40" aria-hidden="true" focusable="false""#,
        1,
    )
}

/// The bar (logo → home page, who, *Sign out*) and the tabs.
fn bar(s: &Shell, tab: Tab) -> String {
    let l = s.lang;
    let tabs: String = Tab::ALL
        .iter()
        .map(|tb| {
            format!(
                r#"<a href="{}"{}>{}</a>"#,
                escape(&format!("{}{}", s.base, tb.path())),
                if *tb == tab {
                    r#" aria-current="page""#
                } else {
                    ""
                },
                escape(tb.label(l))
            )
        })
        .collect();
    format!(
        r#"<header class="bar"><a class="brand" href="{home}">{logo}<b>Open Cycling World</b></a>
<div class="who"><span>{as_} <b>{name}</b></span><form method="post" action="{out}">{csrf}<button class="small" type="submit">{sign_out}</button></form></div></header>
<nav class="tabs" aria-label="{nav}">{tabs}</nav>
"#,
        home = escape(&s.home),
        logo = logo(),
        as_ = t(l, "Signed in as", "Angemeldet als"),
        name = escape(&s.name),
        out = escape(&format!("{}/account/signout", s.base)),
        csrf = csrf_field(&s.csrf),
        sign_out = t(l, "Sign out", "Abmelden"),
        nav = t(l, "Your account", "Dein Konto"),
    )
}

/// An account page: the bar, the tabs, the title, the body.
fn shell_page(s: &Shell, tab: Tab, title: &str, body: &str) -> String {
    page_full(s.lang.id(), title, &bar(s, tab), body, true)
}

/// The rider's portrait as the overview shows it (spec 9.2.1 P4 / P5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PortraitView {
    /// The 512 px picture on our origin (`/id/p/<public id>/…`): the
    /// rendered PNG, or the drawing while the render waits.
    pub src: String,
    /// The flat drawing is shown (not rendered yet, or no worker).
    pub drawing: bool,
    /// A render of the current look waits for the worker.
    pub rendering: bool,
    /// *Render again* is offered (a worker renders on this server).
    pub render_again: bool,
    /// *Show my picture* on the public pages (Q6 (c), default off).
    pub public: bool,
    /// The helmet in the picture (Q3 (c), default off).
    pub helmet: bool,
}

/// The 9.2.1 hooks: what is empty is not drawn.
#[derive(Debug, Clone, Default)]
pub struct Extras {
    /// The rider's portrait (P4: the worker's rendering, or the drawing).
    pub portrait: Option<PortraitView>,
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

/// Where the browser app goes with a one-time sign-in code (spec 9.2
/// *Sign-in from the account page*): `app` – with `open=` and `return=`
/// the account page for the workshop ([`ride_links`]) – and the code in
/// the fragment (`#signin=CODE`: never sent to a server, never in a log;
/// the app takes it out of the address bar at once).
pub fn web_launch(app: &str, open: Option<&str>, account_page: &str, code: &str) -> String {
    let base = match open {
        Some("mirror") => ride_links(app, account_page).1,
        Some(_) => ride_links(app, account_page).0,
        None => app.split('#').next().unwrap_or(app).to_owned(),
    };
    format!("{base}#signin={code}")
}

/// The desktop's link for a code (its URL handler, spec 9.2).
pub fn desktop_link(code: &str) -> String {
    format!("ocw://signin?code={code}")
}

/// A form of the signed-in page that makes a one-time sign-in code for
/// `app` (`web`, `desktop`, `device`) and goes on with it
/// (`POST /account/signin-code`).
fn code_form(s: &Shell, app: &str, open: Option<&str>, label: &str, class: &str) -> String {
    format!(
        r#"<form method="post" action="{action}" class="launch">{csrf}<input type="hidden" name="app" value="{app}">{open}<button class="{class}" type="submit">{label}</button></form>"#,
        action = escape(&format!("{}/account/signin-code", s.base)),
        csrf = csrf_field(&s.csrf),
        open = open
            .map(|o| format!(r#"<input type="hidden" name="open" value="{}">"#, escape(o)))
            .unwrap_or_default(),
        label = escape(label),
    )
}

/// *Sign in an app*: the overview's buttons that sign an app in as this
/// account with a one-time code (spec 9.2).
fn sign_in_apps(v: &AccountView) -> String {
    let l = v.shell.lang;
    let s = &v.shell;
    let mut buttons = String::new();
    if v.extras.ride_links.is_some() {
        buttons.push_str(&code_form(
            s,
            "web",
            None,
            t(l, "Ride in the browser", "Im Browser fahren"),
            "primary",
        ));
    }
    buttons.push_str(&code_form(
        s,
        "desktop",
        None,
        t(l, "Open in the desktop app", "In der Desktop-App öffnen"),
        "",
    ));
    buttons.push_str(&code_form(
        s,
        "device",
        None,
        t(
            l,
            "Sign in a kiosk or another device",
            "Einen Kiosk oder ein anderes Gerät anmelden",
        ),
        "",
    ));
    format!(
        r#"<section aria-labelledby="h-apps"><h2 id="h-apps">{h}</h2>{buttons}<p class="note">{note}</p></section>"#,
        h = t(l, "Sign in an app", "Eine App anmelden"),
        note = t(
            l,
            "Each button makes a one-time sign-in code for this account, valid for 2 minutes: the app opened with it is signed in as you, and an account it kept before is signed out there.",
            "Jeder Knopf erzeugt einen einmaligen Anmeldecode für dieses Konto, 2 Minuten gültig: Die damit geöffnete App ist mit deinem Konto angemeldet, ein dort gespeichertes anderes Konto wird abgemeldet."
        ),
    )
}

/// The page after *Open in the desktop app*: the `ocw://` link (the
/// installed app's handler), the code and the command line as the fallback.
pub fn desktop_code_page(l: Lang, code: &str) -> String {
    let shown = crate::signin_code::shown(code);
    page_in(
        l.id(),
        t(l, "Open the desktop app", "Die Desktop-App öffnen"),
        &format!(
            r#"<p>{intro}</p>
<p><a class="button primary" href="{link}">{open}</a></p>
<p>{or}</p>
<p class="code" aria-label="{code_label}"><b>{shown}</b></p>
<p>{cmd}</p><pre>ocw-desktop --signin-code {code}</pre>
<p class="note">{valid}</p>"#,
            intro = t(
                l,
                "Your one-time sign-in code is ready. Open Open Cycling World with it – the app signs in as you.",
                "Dein einmaliger Anmeldecode ist fertig. Öffne Open Cycling World damit – die App meldet sich mit deinem Konto an."
            ),
            link = escape(&desktop_link(code)),
            open = t(l, "Open Open Cycling World", "Open Cycling World öffnen"),
            or = t(
                l,
                "Nothing happens? Type the code in the app under Settings → Account → Sign in with a code:",
                "Passiert nichts? Gib den Code in der App unter Einstellungen → Konto → Mit einem Code anmelden ein:"
            ),
            code_label = t(l, "Sign-in code", "Anmeldecode"),
            shown = escape(&shown),
            cmd = t(l, "Or start the app with it:", "Oder starte die App damit:"),
            code = escape(code),
            valid = t(
                l,
                "The code works once, for 2 minutes. Never give it to anyone.",
                "Der Code gilt einmal, 2 Minuten lang. Gib ihn niemandem weiter."
            ),
        ),
        false,
    )
}

/// The page after *Sign in a kiosk or another device*: the code as text
/// and as a QR code (`qr`: what it holds – the browser app's link with
/// the code when there is one, else the code).
pub fn device_code_page(l: Lang, code: &str, qr: &str) -> String {
    let shown = crate::signin_code::shown(code);
    page_in(
        l.id(),
        t(l, "Sign in another device", "Ein anderes Gerät anmelden"),
        &format!(
            r#"<p>{intro}</p>
<p class="code" aria-label="{code_label}" style="font-size:2rem;letter-spacing:.08em"><b>{shown}</b></p>
<figure class="qr" style="max-width:240px;margin:1rem 0">{svg}<figcaption class="note">{scan}</figcaption></figure>
<p class="note">{valid}</p>"#,
            intro = t(
                l,
                "In the app on the kiosk or the other device, open Settings → Account → Sign in with a code and type this code:",
                "Öffne in der App auf dem Kiosk oder dem anderen Gerät Einstellungen → Konto → Mit einem Code anmelden und gib diesen Code ein:"
            ),
            code_label = t(l, "Sign-in code", "Anmeldecode"),
            shown = escape(&shown),
            svg = qr_svg(qr, t(l, "QR code of the sign-in", "QR-Code der Anmeldung")),
            scan = t(
                l,
                "On a phone: scan it to ride in the browser, signed in.",
                "Auf einem Telefon: scannen, um angemeldet im Browser zu fahren."
            ),
            valid = t(
                l,
                "The code works once, for 2 minutes. Never give it to anyone.",
                "Der Code gilt einmal, 2 Minuten lang. Gib ihn niemandem weiter."
            ),
        ),
        false,
    )
}

/// `text` as a QR code in inline SVG (squares; the CSP loads no image).
pub fn qr_svg(text: &str, label: &str) -> String {
    let Ok(code) = qrcode::QrCode::new(text.as_bytes()) else {
        return String::new();
    };
    let n = code.width();
    let colors = code.to_colors();
    let quiet = 4;
    let size = n + 2 * quiet;
    let mut path = String::new();
    for y in 0..n {
        for x in 0..n {
            if colors[y * n + x] == qrcode::Color::Dark {
                path.push_str(&format!("M{} {}h1v1h-1z", x + quiet, y + quiet));
            }
        }
    }
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" role="img" aria-label="{label}" shape-rendering="crispEdges"><rect width="{size}" height="{size}" fill="#fff"/><path d="{path}" fill="#000"/></svg>"##,
        label = escape(label),
    )
}

/// *Download OCW* as the overview shows it: what to offer and the
/// visitor's system (first).
#[derive(Debug, Clone)]
pub struct DownloadView {
    pub offer: Offer,
    pub first: Platform,
}

/// Everything the account pages show.
#[derive(Debug, Clone)]
pub struct AccountView {
    pub shell: Shell,
    pub tab: Tab,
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
    /// The Profile form as typed (shown again after an error): the rider
    /// name and the language.
    pub name_typed: Option<String>,
    pub lang_typed: Option<String>,
    pub extras: Extras,
    /// *Download OCW* (the overview).
    pub download: Option<DownloadView>,
}

/// The words of the notices after an action (`?m=…`).
pub fn notice(lang: Lang, key: &str) -> Option<&'static str> {
    Some(match key {
        "portrait" => t(
            lang,
            "Your picture will be rendered again in a minute.",
            "Dein Bild wird in einer Minute neu erstellt.",
        ),
        "renamed" => t(
            lang,
            "Your rider name is saved.",
            "Dein Fahrername ist gespeichert.",
        ),
        "unchanged" => t(
            lang,
            "Nothing changed: there was nothing to save.",
            "Nichts geändert: Es gab nichts zu speichern.",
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

/// *Saved* after the Profile form, with what changed (`changed`: the
/// fields `name`, `lang`, comma-separated; unknown ones are left out).
pub fn saved(lang: Lang, changed: &str) -> String {
    let what: Vec<&str> = changed
        .split(',')
        .filter_map(|f| match f {
            "name" => Some(t(lang, "rider name", "Fahrername")),
            "lang" => Some(t(lang, "language of our mails", "Sprache unserer Mails")),
            "portrait" => Some(t(lang, "your picture", "dein Bild")),
            _ => None,
        })
        .collect();
    if what.is_empty() {
        t(lang, "Saved.", "Gespeichert.").to_owned()
    } else {
        format!("{}: {}.", t(lang, "Saved", "Gespeichert"), what.join(", "))
    }
}

fn error_of(errors: &[(&'static str, String)], field: &str) -> String {
    errors
        .iter()
        .filter(|(f, _)| *f == field)
        .map(|(_, e)| {
            format!(
                r#"<p class="error" role="alert" id="{field}-error">{}</p>"#,
                escape(e)
            )
        })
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

/// The 9.2.1 portrait beside the greeting (nothing without one): the
/// picture on the theme's backdrop (the PNG is transparent: one file for
/// the light and the dark page), a line while a new one is rendered, and
/// *Render again*.
fn portrait(v: &AccountView) -> String {
    let Some(p) = &v.extras.portrait else {
        return String::new();
    };
    let l = v.shell.lang;
    let caption = if p.rendering {
        t(
            l,
            "Your new picture is being rendered – reload in a minute.",
            "Dein neues Bild wird gerade erstellt – lade die Seite in einer Minute neu.",
        )
    } else if p.drawing {
        t(
            l,
            "A drawing of your rider's look.",
            "Eine Zeichnung vom Aussehen deines Fahrers.",
        )
    } else {
        t(
            l,
            "Your rider, as you dressed them.",
            "Dein Fahrer, so wie du ihn angezogen hast.",
        )
    };
    let again = if p.render_again && !p.rendering {
        format!(
            r#"<form method="post" action="{}">{}<button class="small" type="submit">{}</button></form>"#,
            escape(&format!("{}/account/portrait/again", v.shell.base)),
            csrf_field(&v.shell.csrf),
            t(l, "Render again", "Neu erstellen")
        )
    } else {
        String::new()
    };
    format!(
        r#"<figure class="portrait"><img src="{src}" alt="{alt}" width="160" height="160" data-kind="{kind}"><figcaption role="status">{caption}</figcaption>{again}</figure>"#,
        src = escape(&p.src),
        alt = escape(&format!(
            "{} – {}",
            t(l, "Portrait of your rider", "Bild deines Fahrers"),
            v.account.display_name
        )),
        kind = if p.drawing { "drawing" } else { "rendered" },
    )
}

/// Under the rider (9.2.1 P5): the hearts, the bikes, and the buttons
/// into the browser app's workshop and changing corner – or, without
/// them, where the workshop is.
fn rider_summary(v: &AccountView) -> String {
    let l = v.shell.lang;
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
        // One button for both (the user, 2026-12-01: "combine workshop
        // and dressing room as one button in the account page"): the room
        // opens, the mirror is one tap away; `open=mirror` links still work.
        // A form, not a link (spec 9.2 *Sign-in from the account page*):
        // it makes a one-time sign-in code, so the app opens as this
        // account – never as one it kept from before.
        Some(_) => out.push_str(&format!(
            r#"<div class="ride-links">{}</div>
<p class="note">{}</p>"#,
            code_form(
                &v.shell,
                "web",
                Some("workshop"),
                t(l, "Workshop & dressing room", "Werkstatt & Umkleide"),
                "primary"
            ),
            t(
                l,
                "It opens the browser app signed in: your bikes and parts at the stand, your rider's look and kit at the mirror. Changes are saved to your account; Back to my account brings you here again. The desktop app has the same workshop.",
                "Er öffnet die Browser-App angemeldet: deine Räder und Teile am Montageständer, Aussehen und Trikot deines Fahrers am Spiegel. Änderungen werden in deinem Konto gespeichert; „Zurück zu meinem Konto“ bringt dich hierher zurück. Die Desktop-App hat dieselbe Werkstatt."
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

fn platform_name(l: Lang, p: Platform) -> &'static str {
    match p {
        Platform::Linux => "Linux",
        Platform::Windows => "Windows",
        Platform::MacOs => "macOS",
        Platform::Browser => t(l, "In the browser", "Im Browser"),
    }
}

/// A file's size in MB (decimal, as the release page shows it).
fn mb(bytes: u64) -> String {
    format!("{} MB", (bytes + 500_000) / 1_000_000)
}

/// *Download OCW*: the version, per platform its files (the visitor's
/// system first, marked), *Play in the browser*, and the release page.
/// Without `latest.json`: the latest release's page.
fn download(v: &AccountView, d: &DownloadView) -> String {
    let l = v.shell.lang;
    let o = &d.offer;
    let mut rows = String::new();
    for p in Platform::order(d.first) {
        let links: String = match p {
            // Signed in with a one-time code (spec 9.2) when the page
            // knows the browser app; else the plain link.
            Platform::Browser if v.extras.ride_links.is_some() => code_form(
                &v.shell,
                "web",
                None,
                t(l, "Ride in the browser", "Im Browser fahren"),
                if p == d.first {
                    "small primary"
                } else {
                    "small"
                },
            ),
            Platform::Browser => match &o.play {
                Some(play) => format!(
                    r#"<a class="button small{}" href="{}">{}</a>"#,
                    if p == d.first { " primary" } else { "" },
                    escape(play),
                    t(l, "Play in the browser", "Im Browser spielen")
                ),
                None => continue,
            },
            _ => {
                let Some(r) = &o.release else { continue };
                let files: Vec<_> = r.files.iter().filter(|f| f.platform == p).collect();
                if files.is_empty() {
                    continue;
                }
                files
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        format!(
                            r#"<a class="button small{}" href="{}" title="{}">{} · {}</a>"#,
                            if p == d.first && i == 0 {
                                " primary"
                            } else {
                                ""
                            },
                            escape(&f.url),
                            escape(&f.name),
                            f.kind,
                            mb(f.size)
                        )
                    })
                    .collect()
            }
        };
        let mine = if p == d.first {
            format!(
                r#"<span class="tag">{}</span>"#,
                t(l, "your system", "dein System")
            )
        } else {
            String::new()
        };
        rows.push_str(&format!(
            r#"<li data-platform="{id}"><span><b>{name}</b>{mine}</span><span class="dl">{links}</span></li>"#,
            id = match p {
                Platform::Linux => "linux",
                Platform::Windows => "windows",
                Platform::MacOs => "macos",
                Platform::Browser => "browser",
            },
            name = platform_name(l, p),
        ));
    }
    let head = match &o.release {
        Some(r) => format!(
            r#"<p>{} <b>{}</b> – {}</p>"#,
            t(l, "The latest release:", "Die neueste Version:"),
            escape(&r.version),
            t(
                l,
                "free, for Linux, Windows and macOS, or right here in the browser.",
                "kostenlos, für Linux, Windows und macOS oder gleich hier im Browser."
            )
        ),
        None => format!(
            r#"<p>{}</p><p><a class="button primary" href="{}">{}</a></p>"#,
            t(
                l,
                "Get the app for Linux, Windows and macOS from the release page, or ride right here in the browser.",
                "Hol dir die App für Linux, Windows und macOS von der Release-Seite oder fahr gleich hier im Browser."
            ),
            escape(&o.release_page),
            t(
                l,
                "Download the latest release",
                "Neueste Version herunterladen"
            )
        ),
    };
    let list = if rows.is_empty() {
        String::new()
    } else {
        format!(r#"<ul class="rows downloads">{rows}</ul>"#)
    };
    let all = if o.release.is_some() {
        format!(
            r#"<p class="links"><a href="{}">{}</a></p>"#,
            escape(&o.release_page),
            t(
                l,
                "All files and release notes",
                "Alle Dateien und Versionshinweise"
            )
        )
    } else {
        String::new()
    };
    format!(
        r#"<section aria-labelledby="h-download"><h2 id="h-download">{h}</h2>
{head}{list}{all}<p class="note">{sign}</p></section>"#,
        h = t(l, "Download OCW", "OCW herunterladen"),
        sign = t(
            l,
            "Sign in with this account in the app too: your rider, workshop and hearts come along.",
            "Melde dich auch in der App mit diesem Konto an: Fahrer, Werkstatt und Herzen kommen mit."
        ),
    )
}

/// The notice and the page's own errors (`form`).
fn status(v: &AccountView) -> String {
    let mut b = String::new();
    if let Some(n) = &v.notice {
        b.push_str(&format!(
            r#"<p class="notice" role="status">{}</p>"#,
            escape(n)
        ));
    }
    b.push_str(&error_of(&v.errors, "form"));
    b
}

/// Overview: the rider, the 9.2.1 parts, *Download OCW*.
fn overview(v: &AccountView) -> String {
    let l = v.shell.lang;
    let mut b = status(v);
    // 9.2.1: the portrait beside the greeting (P4 / P5).
    b.push_str(&format!(
        r#"<div class="hello">{}<p class="lead">{} <b>{}</b>!</p></div>"#,
        portrait(v),
        t(l, "Hello,", "Hallo,"),
        escape(&v.account.display_name)
    ));
    b.push_str(&format!(
        r#"<section aria-labelledby="h-rider"><h2 id="h-rider">{h}</h2>
{summary}<p class="links"><a href="{profile}">{change}</a></p></section>"#,
        h = t(l, "Your rider", "Dein Fahrer"),
        summary = rider_summary(v),
        profile = escape(&format!("{}{}", v.shell.base, Tab::Profile.path())),
        change = t(
            l,
            "Change the rider name and language in Profile",
            "Fahrername und Sprache änderst du im Profil"
        ),
    ));
    // Spec 9.2: sign an app in as this account (one-time codes).
    b.push_str(&sign_in_apps(v));
    if let Some(d) = &v.download {
        b.push_str(&download(v, d));
    }
    b
}

/// Profile: every plain setting in one form, one *Save changes*.
fn profile(v: &AccountView) -> String {
    let l = v.shell.lang;
    let name = v.name_typed.as_deref().unwrap_or(&v.account.display_name);
    let chosen = v
        .lang_typed
        .as_deref()
        .unwrap_or(v.mail_lang.id())
        .to_owned();
    let opt = |id: &str, label: &str| {
        format!(
            r#"<option value="{id}"{}>{label}</option>"#,
            if chosen == id { " selected" } else { "" },
        )
    };
    let described = |field: &str, hint: &str| {
        if v.errors.iter().any(|(f, _)| *f == field) {
            format!(r#" aria-describedby="{hint} {field}-error" aria-invalid="true""#)
        } else {
            format!(r#" aria-describedby="{hint}""#)
        }
    };
    let mut b = status(v);
    b.push_str(&format!(
        r#"<form method="post" action="{action}" class="profile">{csrf}
<section aria-labelledby="h-rider"><h2 id="h-rider">{rider}</h2>
<label for="name">{label}</label>
<input id="name" type="text" name="name" autocomplete="nickname" required maxlength="64" value="{name}"{name_desc}>
<p class="hint" id="name-hint">{hint}</p>
{name_err}</section>
<section aria-labelledby="h-lang"><h2 id="h-lang">{lang_h}</h2>
<label for="lang">{lang_label}</label>
<select id="lang" name="lang"{lang_desc}>{en}{de}</select>
<p class="hint" id="lang-hint">{lang_hint}</p>
{lang_err}</section>
{picture}<button class="primary save" type="submit">{save}</button>
</form>
<p class="note">{other}</p>"#,
        action = escape(&format!("{}{}", v.shell.base, Tab::Profile.path())),
        csrf = csrf_field(&v.shell.csrf),
        rider = t(l, "Your rider", "Dein Fahrer"),
        label = t(l, "Rider name", "Fahrername"),
        name = escape(name),
        name_desc = described("name", "name-hint"),
        hint = t(
            l,
            "What other riders see: 2 – 20 characters. No real name needed.",
            "Was andere Fahrer sehen: 2 – 20 Zeichen. Kein echter Name nötig."
        ),
        name_err = error_of(&v.errors, "name"),
        lang_h = t(l, "Language", "Sprache"),
        lang_label = t(l, "Language of our mails", "Sprache unserer Mails"),
        lang_desc = described("lang", "lang-hint"),
        en = opt("en", "English"),
        de = opt("de", "Deutsch"),
        lang_hint = t(
            l,
            "The mails we send you: links to confirm an address, a new password, notices about your account.",
            "Die Mails, die wir dir schicken: Links zum Bestätigen einer Adresse, ein neues Passwort, Hinweise zu deinem Konto."
        ),
        lang_err = error_of(&v.errors, "lang"),
        picture = picture_settings(v),
        save = t(l, "Save changes", "Änderungen speichern"),
        other = t(
            l,
            "Password, e-mail address and sign-ins are under Sign-in & security: each has its own button there, since it needs your current password or a confirmation.",
            "Passwort, E-Mail-Adresse und Anmeldungen findest du unter Anmeldung & Sicherheit: Jede hat dort einen eigenen Knopf, weil sie dein aktuelles Passwort oder eine Bestätigung braucht."
        ),
    ));
    b
}

/// The picture's settings in the Profile form (spec 9.2.1 Q3 (c), Q6 (c)):
/// *Show my picture* on the public pages and the helmet, saved with the
/// other settings by the one *Save changes* (`portrait=1` says the form
/// had them: an unticked box sends nothing).
fn picture_settings(v: &AccountView) -> String {
    let Some(p) = &v.extras.portrait else {
        return String::new();
    };
    let l = v.shell.lang;
    let tick = |name: &str, on: bool, label: &str, hint: &str| {
        format!(
            r#"<label class="tick"><input type="checkbox" name="{name}" value="1"{}>{label}</label><p class="hint">{hint}</p>"#,
            if on { " checked" } else { "" },
        )
    };
    format!(
        r#"<section aria-labelledby="h-picture"><h2 id="h-picture">{h}</h2><input type="hidden" name="portrait" value="1">{public}{helmet}</section>
"#,
        h = t(l, "Your picture", "Dein Bild"),
        public = tick(
            "portrait_public",
            p.public,
            t(
                l,
                "Show my picture on the public pages",
                "Mein Bild auf den öffentlichen Seiten zeigen"
            ),
            t(
                l,
                "Beside your rider name on the home page and the status page. In rides the others always see your rider.",
                "Neben deinem Fahrernamen auf der Startseite und der Statusseite. In Fahrten sehen die anderen deinen Fahrer immer."
            ),
        ),
        helmet = tick(
            "portrait_helmet",
            p.helmet,
            t(l, "Helmet on in my picture", "Helm im Bild aufsetzen"),
            t(
                l,
                "Off, your picture shows your face and hair; glasses and a cap stay as worn.",
                "Ohne Helm zeigt dein Bild Gesicht und Haare; Brille und Kappe bleiben wie getragen."
            ),
        ),
    )
}

/// Sign-in & security: the sign-ins, the password and the address, the
/// sessions.
fn security(v: &AccountView) -> String {
    let l = v.shell.lang;
    let a = &v.account;
    let post = |path: &str| escape(&format!("{}{path}", v.shell.base));
    let csrf = csrf_field(&v.shell.csrf);
    let mut b = status(v);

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
    b
}

/// Your data: the export and the deletion.
fn data(v: &AccountView) -> String {
    let l = v.shell.lang;
    let post = |path: &str| escape(&format!("{}{path}", v.shell.base));
    let mut b = status(v);
    b.push_str(&format!(
        r#"<p>{privacy}</p>
<section aria-labelledby="h-export"><h2 id="h-export">{h1}</h2>
<p class="note">{what}</p>
<form method="post" action="{export}">{csrf}<button type="submit">{dl}</button></form></section>
<section aria-labelledby="h-delete"><h2 id="h-delete">{h2}</h2>
<p class="note">{gone}</p>
<a class="button danger" href="{delete}">{del}</a></section>"#,
        privacy = t(
            l,
            "We keep your rider name, how you sign in and the game's data – nothing else.",
            "Wir speichern deinen Fahrernamen, wie du dich anmeldest, und die Daten des Spiels – sonst nichts."
        ),
        h1 = t(l, "Download your data", "Deine Daten herunterladen"),
        what = t(
            l,
            "One JSON file: the account, the sign-ins (no passwords), the rider, the workshop and the hearts, where you are signed in.",
            "Eine JSON-Datei: das Konto, die Anmeldungen (ohne Passwörter), der Fahrer, die Werkstatt und die Herzen, wo du angemeldet bist."
        ),
        export = post("/account/export"),
        csrf = csrf_field(&v.shell.csrf),
        dl = t(
            l,
            "Download my data (JSON)",
            "Meine Daten herunterladen (JSON)"
        ),
        h2 = t(l, "Delete the account", "Konto löschen"),
        gone = t(
            l,
            "Deletes the account and everything kept with it at once. You confirm on the next page.",
            "Löscht das Konto und alles, was dazu gespeichert ist, sofort. Du bestätigst es auf der nächsten Seite."
        ),
        delete = post("/account/delete"),
        del = t(l, "Delete the account …", "Konto löschen …"),
    ));
    b
}

/// An account page (`v.tab`).
pub fn account(v: &AccountView) -> String {
    let body = match v.tab {
        Tab::Overview => overview(v),
        Tab::Profile => profile(v),
        Tab::Security => security(v),
        Tab::Data => data(v),
    };
    shell_page(&v.shell, v.tab, v.tab.title(v.shell.lang), &body)
}

/// `/account/delete` (under *Your data*): the tick, and – when the last
/// sign-in is older than 15 minutes – the password or a new sign-in.
pub fn delete(shell: &Shell, recent: bool, has_password: bool, error: Option<&str>) -> String {
    let l = shell.lang;
    let base = &shell.base;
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
    shell_page(
        shell,
        Tab::Data,
        t(l, "Delete the account", "Konto löschen"),
        &format!(
            r#"<p>{what}</p>{err}
<form method="post" action="{action}">{csrf}
<label class="tick"><input type="checkbox" name="confirm" value="yes" required> {tick}</label>
{proof}
{button}
</form>{again}
<p class="links"><a href="{back}">{back_t}</a></p>"#,
            what = t(
                l,
                "This deletes your account and everything kept with it at once: the rider, the workshop, the hearts, the sign-ins. Backups roll over within 30 days. Download your data first if you want to keep it.",
                "Das löscht dein Konto und alles, was dazu gespeichert ist, sofort: den Fahrer, die Werkstatt, die Herzen, die Anmeldungen. Sicherungen werden innerhalb von 30 Tagen überschrieben. Lade vorher deine Daten herunter, wenn du sie behalten willst."
            ),
            action = escape(&format!("{base}/account/delete")),
            csrf = csrf_field(&shell.csrf),
            tick = t(
                l,
                "I understand: this cannot be undone.",
                "Ich verstehe: Das lässt sich nicht rückgängig machen."
            ),
            back = escape(&format!("{base}{}", Tab::Data.path())),
            back_t = t(l, "Back to your data", "Zurück zu deinen Daten"),
        ),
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
    use crate::downloads::{File, Release};
    use crate::store::Identity;

    fn view(lang: Lang, tab: Tab) -> AccountView {
        AccountView {
            shell: Shell {
                lang,
                base: "https://ocw.example.org:44433/id".into(),
                home: home_of("https://ocw.example.org:44433/id"),
                csrf: "c\"1".into(),
                name: "<Ada Rider>".into(),
            },
            tab,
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
            lang_typed: None,
            extras: Extras::default(),
            download: None,
        }
    }

    fn release() -> Offer {
        let f = |platform, kind, name: &str| File {
            platform,
            kind,
            name: name.into(),
            url: format!("https://files.example.org/releases/v0.2.9/{name}"),
            size: 150_161_912,
        };
        Offer {
            release: Some(Release {
                version: "0.2.9".into(),
                files: vec![
                    f(
                        Platform::Linux,
                        "AppImage",
                        "OpenCyclingWorld-0.2.9-x86_64.AppImage",
                    ),
                    f(
                        Platform::Linux,
                        "tar.xz",
                        "OpenCyclingWorld-0.2.9-linux-x86_64.tar.xz",
                    ),
                    f(
                        Platform::Windows,
                        "zip",
                        "OpenCyclingWorld-0.2.9-windows-x86_64.zip",
                    ),
                    f(
                        Platform::MacOs,
                        "dmg",
                        "OpenCyclingWorld-0.2.9-macos-arm64.dmg",
                    ),
                ],
            }),
            release_page: "https://github.com/newkit/OCW/releases/tag/v0.2.9".into(),
            play: Some("https://ride.example.org/".into()),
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
    fn home_is_the_issuers_root() {
        assert_eq!(
            home_of("https://ocw.example.org:44433/id"),
            "https://ocw.example.org:44433/"
        );
        assert_eq!(home_of("http://127.0.0.1:9000"), "http://127.0.0.1:9000/");
    }

    /// Every page: escaped, every form with the token under the issuer,
    /// the bar (logo → home, Sign out) and the four tabs, this one marked.
    #[test]
    fn every_page_escapes_and_posts_every_form_with_its_token() {
        for lang in [Lang::En, Lang::De] {
            for tab in Tab::ALL {
                let p = account(&view(lang, tab));
                assert!(
                    !p.contains("<Ada") && p.contains("&lt;Ada Rider&gt;"),
                    "{tab:?}"
                );
                assert!(!p.contains("<saved>") && !p.contains("<taken>"));
                assert!(!p.contains("<script") && !p.contains("javascript:"));
                let forms = p.matches("<form ").count();
                assert!(forms >= 1, "{tab:?}");
                assert_eq!(p.matches(r#"name="csrf" value="c&quot;1""#).count(), forms);
                assert_eq!(
                    p.matches(r#"method="post" action="https://ocw.example.org:44433/id/account"#)
                        .count(),
                    forms,
                    "every form posts under the issuer"
                );
                // The bar and the tabs.
                assert!(p.contains(r#"<a class="brand" href="https://ocw.example.org:44433/">"#));
                assert!(p.contains("<svg") && !p.contains("<img src=\"/ocw.svg"));
                assert!(p.contains("/account/signout"));
                for other in Tab::ALL {
                    assert!(p.contains(&format!(
                        r#"href="https://ocw.example.org:44433/id{}""#,
                        other.path()
                    )));
                }
                assert_eq!(p.matches(r#"aria-current="page""#).count(), 1);
                let cur = p.find(r#"aria-current="page""#).unwrap();
                assert!(p[..cur].trim_end().ends_with(&format!(
                    r#"href="https://ocw.example.org:44433/id{}""#,
                    tab.path()
                )));
                assert!(p.contains(r#"role="status""#));
            }
        }
        // What each page has, and has not.
        let o = account(&view(Lang::En, Tab::Overview));
        assert!(o.contains("<b>120</b>") && !o.contains("/account/unlink"));
        assert!(!o.contains(r#"name="name""#) && !o.contains("Sign out everywhere"));
        let s = account(&view(Lang::En, Tab::Security));
        assert!(!s.contains("/account/unlink"), "the only sign-in");
        assert!(s.contains("/account/add-provider"));
        assert_eq!(s.matches("/account/sessions/end").count(), 1);
        assert!(s.contains("2025-12-01") && s.contains("Sign out everywhere"));
        assert!(s.contains("/account/password/change") && s.contains("/account/email"));
        assert!(!s.contains(r#"name="lang""#));
        let d = account(&view(Lang::En, Tab::Data));
        assert!(d.contains("/account/export") && d.contains("/account/delete"));
        let de = account(&view(Lang::De, Tab::Security));
        assert!(de.contains(r#"<html lang="de">"#) && de.contains("Überall abmelden"));
        assert!(de.contains("Anmeldung &amp; Sicherheit"));
    }

    /// The Profile page: one form with every plain setting and one button;
    /// the errors next to their field.
    #[test]
    fn the_profile_is_one_form_with_one_save_button() {
        for (lang, save) in [
            (Lang::En, "Save changes"),
            (Lang::De, "Änderungen speichern"),
        ] {
            let p = account(&view(lang, Tab::Profile));
            // Two forms: Sign out in the bar and the profile.
            assert_eq!(p.matches("<form ").count(), 2, "{p}");
            let at = p.find(r#"class="profile""#).unwrap();
            let form = &p[at..p[at..].find("</form>").unwrap() + at];
            assert!(form.contains(r#"name="name""#) && form.contains(r#"name="lang""#));
            assert_eq!(form.matches("<button").count(), 1);
            assert!(form.contains(save));
            assert!(p.contains(r#"action="https://ocw.example.org:44433/id/account/profile""#));
            assert!(p.contains(r#"<option value="de" selected>"#));
            // The name's error under the name, the field marked.
            let name = form.find(r#"id="name""#).unwrap();
            let err = form.find("&lt;taken&gt;").unwrap();
            let lang_at = form.find(r#"id="lang""#).unwrap();
            assert!(name < err && err < lang_at);
            assert!(
                form.contains(r#"aria-describedby="name-hint name-error" aria-invalid="true""#)
            );
            // No password, address or sign-in here.
            assert!(!p.contains(r#"type="password""#) && !p.contains("/account/unlink"));
        }
        // As typed after an error.
        let mut v = view(Lang::En, Tab::Profile);
        v.name_typed = Some("Bea <Climber>".into());
        v.lang_typed = Some("en".into());
        let p = account(&v);
        assert!(p.contains(r#"value="Bea &lt;Climber&gt;""#));
        assert!(p.contains(r#"<option value="en" selected>"#));
        assert_eq!(
            saved(Lang::En, "name,lang"),
            "Saved: rider name, language of our mails."
        );
        assert_eq!(
            saved(Lang::De, "lang"),
            "Gespeichert: Sprache unserer Mails."
        );
        assert_eq!(saved(Lang::En, "<x>"), "Saved.");
        assert_eq!(Tab::of_notice("saved"), Tab::Profile);
        assert_eq!(Tab::of_notice("password"), Tab::Security);
        assert_eq!(Tab::of_notice("welcome"), Tab::Overview);
    }

    /// *Download OCW*: the version, the files per platform with the
    /// visitor's system first, Play in the browser, the release page; the
    /// fallback without latest.json.
    #[test]
    fn the_download_section() {
        let mut v = view(Lang::En, Tab::Overview);
        v.download = Some(DownloadView {
            offer: release(),
            first: Platform::Windows,
        });
        let p = account(&v);
        assert!(p.contains("Download OCW") && p.contains("<b>0.2.9</b>"));
        let order: Vec<usize> = ["windows", "linux", "macos", "browser"]
            .iter()
            .map(|id| p.find(&format!(r#"data-platform="{id}""#)).unwrap())
            .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
        assert_eq!(p.matches("your system").count(), 1);
        assert!(p.contains(
            r#"<a class="button small primary" href="https://files.example.org/releases/v0.2.9/OpenCyclingWorld-0.2.9-windows-x86_64.zip""#
        ));
        assert!(p.contains("AppImage · 150 MB") && p.contains("tar.xz") && p.contains("dmg"));
        assert!(p.contains(r#"href="https://ride.example.org/">Play in the browser</a>"#));
        assert!(p.contains(
            r#"<a href="https://github.com/newkit/OCW/releases/tag/v0.2.9">All files and release notes</a>"#
        ));
        // The fallback: the latest release's page.
        v.download = Some(DownloadView {
            offer: Offer {
                release: None,
                release_page: "https://github.com/newkit/OCW/releases/latest".into(),
                play: Some("https://ride.example.org/".into()),
            },
            first: Platform::Linux,
        });
        let p = account(&v);
        assert!(p.contains(r#"href="https://github.com/newkit/OCW/releases/latest">Download the latest release</a>"#));
        assert!(
            !p.contains(r#"data-platform="linux""#) && p.contains(r#"data-platform="browser""#)
        );
        let de = {
            v.shell.lang = Lang::De;
            account(&v)
        };
        assert!(de.contains("OCW herunterladen") && de.contains("Neueste Version herunterladen"));
        // Spec 9.2: with the browser app known, the row signs it in with a
        // one-time code (a form), never a plain link.
        v.shell.lang = Lang::En;
        v.extras.ride_links = Some(ride_links(
            "https://ride.example.org/",
            "https://ocw.example.org:44433/id/account",
        ));
        let p = account(&v);
        let row = &p[p.find(r#"data-platform="browser""#).unwrap()..];
        let row = &row[..row.find("</li>").unwrap()];
        assert!(row.contains("/account/signin-code") && row.contains(r#"name="app" value="web""#));
        assert!(
            row.contains("Ride in the browser") && !row.contains("href="),
            "{row}"
        );
    }

    /// Spec 9.2 *Sign-in from the account page*: the launch URLs carry the
    /// code only in the fragment; the desktop's link; the pages show the
    /// code, the command line, the QR code (inline SVG, no script).
    #[test]
    fn the_sign_in_code_links_and_pages() {
        let back = "https://ocw.example.org:44433/id/account";
        assert_eq!(
            web_launch("https://ride.example.org/", None, back, "BCDFGHJKLMNP"),
            "https://ride.example.org/#signin=BCDFGHJKLMNP"
        );
        assert_eq!(
            web_launch(
                "https://ride.example.org/?auth=x",
                Some("workshop"),
                back,
                "BCDF"
            ),
            "https://ride.example.org/?auth=x&open=workshop&return=https%3A%2F%2Focw.example.org%3A44433%2Fid%2Faccount#signin=BCDF"
        );
        assert!(
            web_launch("https://ride.example.org/", Some("mirror"), back, "BCDF")
                .contains("open=mirror&")
        );
        assert_eq!(desktop_link("BCDF"), "ocw://signin?code=BCDF");
        for l in [Lang::En, Lang::De] {
            let d = desktop_code_page(l, "BCDFGHJKLMNP");
            assert!(d.contains(r#"href="ocw://signin?code=BCDFGHJKLMNP""#));
            assert!(d.contains("BCDF-GHJK-LMNP") && d.contains("--signin-code BCDFGHJKLMNP"));
            let k = device_code_page(
                l,
                "BCDFGHJKLMNP",
                "https://ride.example.org/#signin=BCDFGHJKLMNP",
            );
            assert!(
                k.contains("BCDF-GHJK-LMNP") && k.contains("<svg") && k.contains("<path d=\"M")
            );
            for p in [d, k] {
                assert!(!p.contains("<script"));
            }
        }
        // The overview's three buttons (two without the browser app).
        let mut v = view(Lang::En, Tab::Overview);
        let p = account(&v);
        assert!(
            p.contains("Open in the desktop app")
                && p.contains("Sign in a kiosk or another device")
        );
        assert!(!p.contains("Ride in the browser"));
        v.extras.ride_links = Some(ride_links("https://ride.example.org/", back));
        let p = account(&v);
        assert!(p.contains("Ride in the browser"));
        for app in ["web", "desktop", "device"] {
            assert!(p.contains(&format!(r#"name="app" value="{app}""#)), "{app}");
        }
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

    /// 9.2.1 P5: on the overview the summary (hearts, bikes, the bike on
    /// the stand) and the button, in both languages: a form that makes a
    /// one-time sign-in code (spec 9.2), no script, no image (the portrait
    /// comes with P1 – P4).
    #[test]
    fn the_rider_summary_and_the_buttons() {
        for (lang, words) in [
            (
                Lang::En,
                [
                    "Hearts",
                    "Bikes",
                    "On the stand",
                    "Workshop &amp; dressing room",
                    "Workshop",
                ],
            ),
            (
                Lang::De,
                [
                    "Herzen",
                    "Räder",
                    "Auf dem Montageständer",
                    "Werkstatt &amp; Umkleide",
                    "Werkstatt",
                ],
            ),
        ] {
            let mut v = view(lang, Tab::Overview);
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
            let plain = account(&view(lang, Tab::Overview));
            let p = account(&v);
            for w in words {
                assert!(p.contains(w), "{lang:?}: {w}");
            }
            assert!(p.contains("<b>120</b>") && p.contains("<b>3</b>"));
            assert!(p.contains("Road – &lt;aero&gt; 2"), "escaped");
            // A form that makes a one-time sign-in code for the browser
            // app's workshop (spec 9.2), not a plain link.
            assert!(p.contains(r#"name="open" value="workshop""#));
            assert!(!p.contains("open=workshop"), "no plain link");
            // One button (the user, 2026-12-01): the room, not the mirror.
            assert!(!p.contains(r#"value="mirror""#), "no second button");
            assert_eq!(p.matches(r#"value="workshop""#).count(), 1);
            // Inside the rider's section.
            let rider = p.find(r#"id="h-rider""#).unwrap();
            let next = p[rider..].find("<section").map_or(p.len(), |i| rider + i);
            let at = p.find(r#"value="workshop""#).unwrap();
            assert!(at > rider && at < next);
            // No script; no image until the portrait; two more forms (the
            // workshop and *Ride in the browser*).
            assert!(!p.contains("<script") && !p.contains("<img"));
            assert_eq!(
                p.matches("<form ").count(),
                plain.matches("<form ").count() + 2
            );
            // Without the buttons the page says where the workshop is.
            assert!(
                !plain.contains(r#"value="workshop""#)
                    && plain.contains(if lang == Lang::En {
                        "in the apps"
                    } else {
                        "in den Apps"
                    })
            );
        }
    }

    /// 9.2.1 P4 / P5: the portrait beside the greeting – the picture (an
    /// image of our origin: the CSP's `img-src 'self'`), the line while a
    /// new one renders, *Render again* as a CSRF form; its settings in the
    /// Profile form with the one *Save changes*; escaped; no script.
    #[test]
    fn the_portrait_on_the_overview_and_its_settings() {
        let pv = PortraitView {
            src: "/id/p/AbC_dEf-123/0123456789abcdef-512.png".into(),
            drawing: false,
            rendering: false,
            render_again: true,
            public: false,
            helmet: false,
        };
        for lang in [Lang::En, Lang::De] {
            let mut v = view(lang, Tab::Overview);
            v.extras.portrait = Some(pv.clone());
            let p = account(&v);
            assert!(p.contains(r#"<img src="/id/p/AbC_dEf-123/0123456789abcdef-512.png""#));
            assert!(p.contains(r#"data-kind="rendered""#));
            assert!(p.contains("/account/portrait/again") && p.contains(r#"name="csrf""#));
            assert!(!p.contains("<script"));
            // Before the greeting's name, inside the hello row.
            assert!(p.find("<figure").unwrap() < p.find("class=\"lead\"").unwrap());
            // While a render waits: the line, no *Render again*.
            v.extras.portrait = Some(PortraitView {
                drawing: true,
                rendering: true,
                src: "/id/p/x/0123456789abcdef-512.svg".into(),
                ..pv.clone()
            });
            let p = account(&v);
            assert!(p.contains(r#"data-kind="drawing""#));
            assert!(p.contains(if lang == Lang::En {
                "reload in a minute"
            } else {
                "in einer Minute neu"
            }));
            assert!(!p.contains("/account/portrait/again"));
            // The settings: in the one Profile form, unticked by default.
            let mut pr = view(lang, Tab::Profile);
            pr.extras.portrait = Some(pv.clone());
            let p = account(&pr);
            assert_eq!(
                p.matches("<form ").count() - 1,
                view_forms(lang, Tab::Profile)
            );
            assert!(p.contains(r#"name="portrait" value="1""#));
            assert!(p.contains(r#"name="portrait_public" value="1">"#));
            assert!(p.contains(r#"name="portrait_helmet" value="1">"#));
            pr.extras.portrait = Some(PortraitView {
                public: true,
                helmet: true,
                ..pv.clone()
            });
            let p = account(&pr);
            assert!(p.contains(r#"name="portrait_public" value="1" checked>"#));
            assert!(p.contains(r#"name="portrait_helmet" value="1" checked>"#));
        }
        // No portrait: nothing drawn, no settings.
        let p = account(&view(Lang::En, Tab::Profile));
        assert!(!p.contains("portrait_public") && !p.contains("<img"));
    }

    /// The forms of a page without the portrait (the Profile's one plus
    /// the bar's *Sign out*).
    fn view_forms(lang: Lang, tab: Tab) -> usize {
        account(&view(lang, tab)).matches("<form ").count() - 1
    }

    #[test]
    fn the_delete_page_asks_for_proof_when_the_sign_in_is_old() {
        let shell = view(Lang::En, Tab::Data).shell;
        let recent = delete(&shell, true, true, None);
        assert!(!recent.contains(r#"name="password""#) && recent.contains("Delete my account"));
        assert!(recent.contains(r#"aria-current="page""#) && recent.contains("Your data"));
        let old = delete(&shell, false, true, Some("<wrong>"));
        assert!(old.contains(r#"name="password""#) && old.contains("/account/reauth"));
        assert!(old.contains("&lt;wrong&gt;"));
        let mut de = shell.clone();
        de.lang = Lang::De;
        let google = delete(&de, false, false, None);
        assert!(!google.contains("Mein Konto löschen") && google.contains("Neu anmelden"));
    }
}
