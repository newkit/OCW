//! The backend's few HTML pages: the provider choice with the e-mail
//! sign-in, the sign-up, the mailed links' pages and the new password (9.2
//! H5), the device-code entry and confirmation (RFC 8628 §3.3), and the
//! messages after a sign-in. Plain HTML, no scripts; every form carries a
//! CSRF token (a `SameSite=Strict` cookie against the field; a mailed
//! link's page, opened from a webmail, a field bound to the link), the e-mail
//! forms also a signed time and a hidden honeypot field; every value is
//! escaped, the pages are never cached or framed (see `routes`).

use ocw_auth::Provider;

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn page(title: &str, body: &str) -> String {
    page_in("en", title, body, false)
}

/// A page in `lang` (`en`, `de`); `wide` for the account page's sections.
pub(crate) fn page_in(lang: &str, title: &str, body: &str, wide: bool) -> String {
    page_full(lang, title, "", body, wide)
}

/// The look of every page: the home page's colours (deploy/server/home,
/// `home.css`: the same tokens, light and dark), inline – the CSP allows
/// inline styles only. Headings in the brand font Gobold Uplow from the
/// site's own `/fonts/` (spec 3.2.7 *Brand font*: served next to the home
/// page, `deploy-server.sh fonts-sync`; the CSP's `font-src 'self'`), else
/// its open fallback Oswald Bold from there, else the system's sans.
const CSS: &str = r#"@font-face{font-family:"Gobold Uplow";src:url(/fonts/gobold-uplow.woff2) format("woff2");font-weight:400 900;font-display:swap}
@font-face{font-family:"OCW Heading";src:url(/fonts/Oswald-Bold.ttf) format("truetype");font-weight:400 900;font-display:swap}
:root{--bg:#fbfaf7;--fg:#1d1a24;--muted:#5d5670;--card:#fff;--line:#e4e0ea;--accent:#c2185b;--accent-fg:#fff;--soft:#f3eff8;--error:#b3261e;color-scheme:light dark}
@media (prefers-color-scheme:dark){:root{--bg:#15121d;--fg:#ece8f4;--muted:#a99fbd;--card:#1f1a2b;--line:#3a3150;--accent:#ff5c9d;--accent-fg:#15121d;--soft:#2a2338;--error:#ff8a80}}
*{box-sizing:border-box}
html{-webkit-text-size-adjust:100%}
body{font:17px/1.55 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif;margin:0;display:grid;place-items:center;min-height:100vh;background:var(--bg);color:var(--fg)}
body.wide{display:block}
main{max-width:28rem;padding:1.5rem}
main.wide{max-width:46rem;width:100%;margin:0 auto;padding:0 16px 2.5rem}
h1{font-size:1.9rem;line-height:1.15;margin:.4rem 0 1rem;letter-spacing:.01em}
h1,h2,.brand b{font-family:"Gobold Uplow","OCW Heading",system-ui,-apple-system,"Segoe UI",Roboto,sans-serif;font-weight:700}
.code{font:700 2rem/1.2 ui-monospace,monospace;letter-spacing:.15em;margin:.5rem 0 1rem}
button,a.button{display:block;width:100%;margin:.6rem 0;padding:.75rem 1rem;font:inherit;font-weight:600;border-radius:10px;border:2px solid var(--accent);background:transparent;color:var(--accent);text-align:center;text-decoration:none;cursor:pointer}
button.primary,a.primary{background:var(--accent);border-color:var(--accent);color:var(--accent-fg)}
input{font:inherit;width:100%;padding:.6rem;border-radius:8px;border:1px solid var(--line);background:var(--card);color:var(--fg)}
input.code{font:700 1.5rem ui-monospace,monospace;letter-spacing:.1em;text-transform:uppercase}
input[type=checkbox]{width:auto;margin:0 .5rem 0 0}
label{display:block;margin:.8rem 0 .2rem;font-weight:600}
label.tick{display:flex;align-items:flex-start;font-weight:normal}
.hp{position:absolute;left:-10000px;width:1px;height:1px;overflow:hidden}
.or{display:flex;align-items:center;gap:.6rem;color:var(--muted);margin:1.2rem 0 .2rem;font-size:.9rem}
.or::before,.or::after{content:"";flex:1;border-top:1px solid var(--line)}
.links{display:flex;justify-content:space-between;gap:1rem;flex-wrap:wrap;font-size:.95rem}
a{color:var(--accent)}
.note{color:var(--muted);font-size:.9rem}
.hint{color:var(--muted);font-size:.85rem;margin:.2rem 0 0}
.off{color:var(--muted);border-color:var(--line);border-style:dashed;cursor:default}
.error{color:var(--error)}
p.error{margin:.3rem 0 0;font-size:.95rem}
section{border-top:1px solid var(--line);margin:1.6rem 0 0;padding:.4rem 0 0}
h2{font-size:1.2rem;margin:.8rem 0 .4rem}
ul.rows{list-style:none;padding:0;margin:.4rem 0}
ul.rows li{display:flex;justify-content:space-between;align-items:center;gap:.8rem;flex-wrap:wrap;padding:.55rem 0;border-bottom:1px dashed var(--line)}
ul.rows li form{margin:0}
button.small,a.button.small{display:inline-block;width:auto;margin:0;padding:.35rem .8rem;font-size:.95rem}
button.danger,a.danger{border-color:var(--error);color:var(--error);background:transparent}
.notice{border:1px solid var(--accent);background:var(--soft);border-radius:10px;padding:.6rem .8rem}
select{font:inherit;width:100%;padding:.55rem;border-radius:8px;border:1px solid var(--line);background:var(--card);color:var(--fg)}
details summary{cursor:pointer;color:var(--accent);margin:.6rem 0}
:focus-visible{outline:3px solid var(--accent);outline-offset:2px}
header.bar{display:flex;align-items:center;justify-content:space-between;gap:10px 16px;flex-wrap:wrap;padding:18px 0 6px}
.brand{display:flex;align-items:center;gap:10px;text-decoration:none;color:var(--fg)}
.brand svg{width:40px;height:40px;flex:none}
.brand b{font-size:22px}
.who{display:flex;align-items:center;gap:10px;flex-wrap:wrap;color:var(--muted);font-size:.95rem}
.who form{margin:0}
nav.tabs{display:flex;flex-wrap:wrap;gap:2px 4px;margin:6px 0 0;border-bottom:1px solid var(--line)}
nav.tabs a{padding:8px 10px;text-decoration:none;color:var(--muted);border-bottom:3px solid transparent;font-weight:600;margin-bottom:-1px}
nav.tabs a[aria-current=page]{color:var(--accent);border-bottom-color:var(--accent)}
.card{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:4px 16px 12px;margin:.8rem 0}
.card h2{margin-top:.6rem}
.dl{display:flex;flex-wrap:wrap;gap:8px}
.dl a.button{margin:0}
.mine{border-color:var(--accent)}
.tag{display:inline-block;font-size:.8rem;font-weight:600;color:var(--accent-fg);background:var(--accent);border-radius:999px;padding:0 .55rem;margin-left:.4rem;vertical-align:1px}
.save{margin-top:1.2rem}
.lead{font-size:1.1rem;margin:.2rem 0 0}
.hello{display:flex;align-items:center;gap:16px;flex-wrap:wrap;margin:.8rem 0 0}
.portrait{margin:0;flex:none}
.portrait img{display:block;width:160px;height:160px;border-radius:16px;background:linear-gradient(180deg,var(--soft),var(--card));border:1px solid var(--line)}
.portrait figcaption{font-size:.85rem;color:var(--muted);max-width:160px;margin:.3rem 0 0}
.portrait form{margin:.3rem 0 0}"#;

/// A page with a header above its title (the account pages' bar and tabs).
pub(crate) fn page_full(lang: &str, title: &str, header: &str, body: &str, wide: bool) -> String {
    format!(
        r#"<!doctype html>
<html lang="{lang}"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>{t} – Open Cycling World</title>
<style>
{CSS}
</style></head>
<body{bwide}><main{wide}>
{header}<h1>{t}</h1>
{body}
</main></body></html>
"#,
        t = escape(title),
        bwide = if wide { r#" class="wide""# } else { "" },
        wide = if wide { r#" class="wide""# } else { "" },
    )
}

/// The hidden fields every e-mail form carries: the CSRF token, the signed
/// time, the honeypot (hidden from people and screen readers).
fn guards(csrf: &str, stamp: &str) -> String {
    format!(
        r#"<input type="hidden" name="csrf" value="{csrf}">
<input type="hidden" name="t" value="{stamp}">
<div class="hp" aria-hidden="true"><label>Leave this empty <input name="{hp}" tabindex="-1" autocomplete="off"></label></div>"#,
        csrf = escape(csrf),
        stamp = escape(stamp),
        hp = crate::email::HONEYPOT,
    )
}

fn field_error(errors: &[(&'static str, String)], field: &str) -> String {
    errors
        .iter()
        .filter(|(f, _)| *f == field)
        .map(|(_, e)| format!(r#"<p class="error">{}</p>"#, escape(e)))
        .collect()
}

/// The e-mail sign-in form (9.2 H5) of the sign-in page.
#[derive(Debug, Clone, Default)]
pub struct EmailForm {
    /// The issuer: forms post under it.
    pub base: String,
    /// The sign-in this form belongs to (`req`).
    pub req: String,
    pub csrf: String,
    pub stamp: String,
    /// The address typed before (shown again after a failure).
    pub email: String,
    pub error: Option<String>,
}

/// The e-mail form of the Log in page (9.2 H6, the user's decision of
/// 2026-12-01: "Login -> new formular: enter email and password. button
/// there: no account? create"): address, password, *Log in*, *Forgot your
/// password?* and the button *No account? Create one* (the sign-in's own
/// `req`, so an app's or device's sign-in goes on after the detour).
fn email_form(f: &EmailForm) -> String {
    let err = f
        .error
        .as_deref()
        .map(|e| format!(r#"<p class="error" role="alert">{}</p>"#, escape(e)))
        .unwrap_or_default();
    format!(
        r#"{err}<form method="post" action="{action}">
<input type="hidden" name="req" value="{req}">
{guards}
<label for="email">E-mail address</label>
<input id="email" type="email" name="email" autocomplete="username" required maxlength="254" value="{email}">
<label for="password">Password</label>
<input id="password" type="password" name="password" autocomplete="current-password" required maxlength="512">
<button class="primary" type="submit">Log in</button>
</form>
<p class="links"><a href="{reset}">Forgot your password?</a></p>
<a class="button" href="{create}">No account? Create one</a>"#,
        action = escape(&format!("{}/login", f.base)),
        req = escape(&f.req),
        guards = guards(&f.csrf, &f.stamp),
        email = escape(&f.email),
        reset = escape(&format!("{}/reset", f.base)),
        create = escape(&create_url(&f.base, Some(&f.req))),
    )
}

/// The *Create an account* choice page's URL (with the sign-in's `req`).
pub fn create_url(base: &str, req: Option<&str>) -> String {
    match req.filter(|r| !r.is_empty()) {
        Some(r) => format!("{base}/create?{}", ocw_auth::client::form(&[("req", r)])),
        None => format!("{base}/create"),
    }
}

/// "Continue as …" (9.2 H6): the browser is signed in on the website, so
/// the app's sign-in needs one button – a form (CSRF token, `req`) that
/// posts to `/authorize/continue`.
#[derive(Debug, Clone, Default)]
pub struct ContinueAs {
    pub base: String,
    pub req: String,
    pub csrf: String,
    /// The account's rider name.
    pub name: String,
}

fn continue_as(c: Option<&ContinueAs>) -> String {
    let Some(c) = c else {
        return String::new();
    };
    format!(
        r#"<form method="post" action="{action}">
<input type="hidden" name="req" value="{req}">
<input type="hidden" name="csrf" value="{csrf}">
<button class="primary" type="submit">Continue as {name}</button>
</form>
<p class="note">Not you? Log in with another account below.</p>
<div class="or">or</div>"#,
        action = escape(&format!("{}/authorize/continue", c.base)),
        req = escape(&c.req),
        csrf = escape(&c.csrf),
        name = escape(&c.name),
    )
}

/// `/authorize?provider=password`: only the e-mail sign-in.
pub fn password_sign_in(client: &str, form: &EmailForm, cont: Option<&ContinueAs>) -> String {
    page(
        "Log in",
        &format!(
            "<p>Log in to <b>{}</b> with your e-mail address.</p>{}{}",
            escape(client),
            continue_as(cont),
            email_form(form)
        ),
    )
}

/// The **Log in** page (`/authorize` without `provider` – the website's and
/// every app's sign-in; 9.2 H6, the user's decision of 2026-12-01): with
/// e-mail accounts on, the e-mail form first (*Log in*, *Forgot your
/// password?*, *No account? Create one*), then smaller *Sign in with
/// Google* for accounts made with Google; the configured providers that
/// cannot be used yet (`unavailable`) are named without a link. Without
/// e-mail accounts, the providers alone.
pub fn choose(
    client: &str,
    links: &[(Provider, String)],
    unavailable: &[Provider],
    form: Option<&EmailForm>,
    cont: Option<&ContinueAs>,
) -> String {
    let mut body = format!("<p>Log in to <b>{}</b>.</p>", escape(client));
    body.push_str(&continue_as(cont));
    let primary = form.is_none() && cont.is_none();
    if let Some(f) = form {
        body.push_str(&email_form(f));
        if !links.is_empty() || !unavailable.is_empty() {
            body.push_str(r#"<div class="or">or, if you made your account with it</div>"#);
        }
    }
    for (i, (p, url)) in links.iter().enumerate() {
        body.push_str(&format!(
            r#"<a class="button{}" href="{}">Sign in with {}</a>"#,
            if i == 0 && primary { " primary" } else { "" },
            escape(url),
            escape(p.name())
        ));
    }
    for p in unavailable {
        body.push_str(&format!(
            r#"<span class="button off" aria-disabled="true">{} – not available yet</span>"#,
            escape(p.name())
        ));
    }
    if form.is_none() && links.is_empty() {
        body.push_str(
            r#"<p class="note">No sign-in is available yet. You can ride without an account.</p>"#,
        );
    }
    body.push_str(
        r#"<p class="note">Open Cycling World keeps only your rider name, how you sign in (the provider's account id, your e-mail address) and the game's data. You can ride without an account too.</p>"#,
    );
    page("Log in", &body)
}

/// **Create an account** (`/create`, the user's decision of 2026-12-01:
/// "no account? create. new dialog: use email, use google"): *Use e-mail*
/// (the sign-up form, `/signup`) or *Use Google* (Google's sign-in, which
/// makes the account the first time), both keeping the sign-in's `req`.
pub fn create_choice(base: &str, req: Option<&str>, google: bool, back: Option<&str>) -> String {
    let q = req
        .filter(|r| !r.is_empty())
        .map(|r| format!("?{}", ocw_auth::client::form(&[("req", r)])))
        .unwrap_or_default();
    let mut body = String::from("<p>How do you want to sign in to your new account?</p>");
    body.push_str(&format!(
        r#"<a class="button primary" href="{}">Use e-mail</a>"#,
        escape(&format!("{base}/signup{q}"))
    ));
    if google {
        body.push_str(&format!(
            r#"<a class="button" href="{}">Use Google</a>
<p class="note">With Google, your account is made the first time you sign in; we keep your Google account's id, its e-mail address and the rider name you choose.</p>"#,
            escape(&format!("{base}/create/google{q}"))
        ));
    }
    if let Some(b) = back {
        body.push_str(&format!(
            r#"<p class="links"><a href="{}">I have an account</a></p>"#,
            escape(b)
        ));
    }
    page("Create an account", &body)
}

/// The sign-up form (`/signup`, 9.2 H5): address, password, rider name,
/// the age tick and the privacy policy's link.
#[derive(Debug, Clone, Default)]
pub struct SignupPage {
    pub base: String,
    /// The app's sign-in it came from (`req`), if any.
    pub req: Option<String>,
    pub csrf: String,
    pub stamp: String,
    pub email: String,
    pub name: String,
    pub errors: Vec<(&'static str, String)>,
    /// The home page's privacy policy.
    pub privacy: String,
}

pub fn signup(p: &SignupPage) -> String {
    let req = p
        .req
        .as_deref()
        .map(|r| format!(r#"<input type="hidden" name="req" value="{}">"#, escape(r)))
        .unwrap_or_default();
    let general = field_error(&p.errors, "form");
    page(
        "Create an account",
        &format!(
            r#"<p>With an account, your rider, bikes and hearts follow you to every app.</p>{general}
<form method="post" action="{action}">
{req}
{guards}
<label for="email">E-mail address</label>
<input id="email" type="email" name="email" autocomplete="email" required maxlength="254" value="{email}">
{e_email}
<label for="password">Password</label>
<input id="password" type="password" name="password" autocomplete="new-password" required minlength="12" maxlength="512" aria-describedby="pw-hint">
<p class="hint" id="pw-hint">At least 12 characters – a few words in a row are easy to remember and hard to guess.</p>
{e_password}
<label for="name">Rider name</label>
<input id="name" type="text" name="name" autocomplete="nickname" required maxlength="64" value="{name}" aria-describedby="name-hint">
<p class="hint" id="name-hint">What other riders see: 2 – 20 characters. No real name needed.</p>
{e_name}
<label class="tick"><input type="checkbox" name="age" value="yes" required> I am at least 16 years old.</label>
{e_age}
<button class="primary" type="submit">Create the account</button>
</form>
<p class="note">We mail you a link; the account exists once you open it. We keep your address, a hash of your password and your rider name – see the <a href="{privacy}">privacy policy</a>.</p>{login}"#,
            action = escape(&format!("{}/signup", p.base)),
            guards = guards(&p.csrf, &p.stamp),
            email = escape(&p.email),
            name = escape(&p.name),
            e_email = field_error(&p.errors, "email"),
            e_password = field_error(&p.errors, "password"),
            e_name = field_error(&p.errors, "name"),
            e_age = field_error(&p.errors, "age"),
            privacy = escape(&p.privacy),
            login = match &p.req {
                Some(r) => format!(
                    r#"<p class="links"><a href="{}">I have an account</a></p>"#,
                    escape(&format!(
                        "{}/login?{}",
                        p.base,
                        ocw_auth::client::form(&[("req", r)])
                    ))
                ),
                None => String::new(),
            },
        ),
    )
}

/// After a sign-up: the same words whether or not the address has an
/// account.
pub fn signup_sent(email: &str) -> String {
    page(
        "Check your mail",
        &format!(
            r#"<p>We sent a link to <b>{}</b>. Open it within 24 hours to create your account.</p>
<p class="note">No mail? Look in the spam folder. The link works once; without it, nothing is kept after 48 hours.</p>"#,
            escape(email)
        ),
    )
}

/// The link of a confirmation mail: a button that uses it (opening the
/// link changes nothing, so a mail scanner that follows it does no harm).
pub fn confirm(base: &str, token: &str, csrf: &str) -> String {
    page(
        "Confirm your address",
        &format!(
            r#"<p>One step left: confirm your e-mail address.</p>
<form method="post" action="{action}">
<input type="hidden" name="csrf" value="{csrf}">
<input type="hidden" name="token" value="{token}">
<button class="primary" type="submit">Confirm my address</button>
</form>"#,
            action = escape(&format!("{base}/confirm")),
            csrf = escape(csrf),
            token = escape(token),
        ),
    )
}

/// *Forgot your password?*: the address.
pub fn reset_request(base: &str, csrf: &str, stamp: &str, error: Option<&str>) -> String {
    let err = error
        .map(|e| format!(r#"<p class="error" role="alert">{}</p>"#, escape(e)))
        .unwrap_or_default();
    page(
        "Forgot your password?",
        &format!(
            r#"<p>Enter the address of your account; we mail you a link to set a new password.</p>{err}
<form method="post" action="{action}">
{guards}
<label for="email">E-mail address</label>
<input id="email" type="email" name="email" autocomplete="email" required maxlength="254">
<button class="primary" type="submit">Send the link</button>
</form>"#,
            action = escape(&format!("{base}/reset")),
            guards = guards(csrf, stamp),
        ),
    )
}

/// After a reset request: the same words for every address.
pub fn reset_sent() -> String {
    message(
        "Check your mail",
        "If an account uses this address, we sent it a link to set a new password. It works once, for one hour.",
    )
}

/// The reset link: the new password.
pub fn reset_new(base: &str, token: &str, csrf: &str, error: Option<&str>) -> String {
    let err = error
        .map(|e| format!(r#"<p class="error" role="alert">{}</p>"#, escape(e)))
        .unwrap_or_default();
    page(
        "Set a new password",
        &format!(
            r#"<p>Choose a new password. Every app and browser signed in to your account is signed out.</p>{err}
<form method="post" action="{action}">
<input type="hidden" name="csrf" value="{csrf}">
<input type="hidden" name="token" value="{token}">
<label for="password">New password</label>
<input id="password" type="password" name="password" autocomplete="new-password" required minlength="12" maxlength="512" aria-describedby="pw-hint">
<p class="hint" id="pw-hint">At least 12 characters – a few words in a row are easy to remember and hard to guess.</p>
<button class="primary" type="submit">Save the password</button>
</form>"#,
            action = escape(&format!("{base}/reset/new")),
            csrf = escape(csrf),
            token = escape(token),
        ),
    )
}

/// The code entry of the device flow. `base` is the issuer: every form
/// posts to an absolute URL under it, so the page works at any path (the
/// deploy server's `/id` prefix, and shown again from `/device/confirm`).
pub fn device_enter(base: &str, error: Option<&str>) -> String {
    let err = error
        .map(|e| format!(r#"<p class="error">{}</p>"#, escape(e)))
        .unwrap_or_default();
    page(
        "Connect a device",
        &format!(
            r#"<p>Enter the code your kiosk or headset shows.</p>{err}
<form method="get" action="{action}">
<input class="code" name="user_code" autocomplete="off" autocapitalize="characters" placeholder="XXXX-XXXX" maxlength="12" required>
<button class="primary" type="submit">Continue</button>
</form>"#,
            action = escape(&format!("{base}/device"))
        ),
    )
}

/// The confirmation: which device, which code, then the Log in page's
/// parts (9.2 H6): with `email` (e-mail accounts on; the device sign-in's
/// `req` for *No account? Create one*) the e-mail form first, *Forgot your
/// password?*, *No account? Create one*, then the providers smaller;
/// `error` the e-mail form's last failure. *Cancel* denies the device.
pub fn device_confirm(
    base: &str,
    client: &str,
    user_code: &str,
    csrf: &str,
    providers: &[Provider],
    email: Option<&str>,
    error: Option<&str>,
) -> String {
    let mut buttons = String::new();
    for (i, p) in providers.iter().enumerate() {
        buttons.push_str(&format!(
            r#"<button{} type="submit" name="action" value="{}">Sign in with {}</button>"#,
            if i == 0 && email.is_none() {
                r#" class="primary""#
            } else {
                ""
            },
            p.id(),
            escape(p.name())
        ));
    }
    let email_form = if let Some(req) = email {
        let err = error
            .map(|e| format!(r#"<p class="error" role="alert">{}</p>"#, escape(e)))
            .unwrap_or_default();
        format!(
            r#"{err}<form method="post" action="{action}">
<input type="hidden" name="csrf" value="{csrf}">
<input type="hidden" name="user_code" value="{code}">
<label for="email">E-mail address</label>
<input id="email" type="email" name="email" autocomplete="username" required maxlength="254">
<label for="password">Password</label>
<input id="password" type="password" name="password" autocomplete="current-password" required maxlength="512">
<button class="primary" type="submit">Log in</button>
</form>
<p class="links"><a href="{reset}">Forgot your password?</a></p>
<a class="button" href="{create}">No account? Create one</a>
{or}"#,
            action = escape(&format!("{base}/device/password")),
            csrf = escape(csrf),
            code = escape(user_code),
            reset = escape(&format!("{base}/reset")),
            create = escape(&create_url(base, Some(req))),
            or = if providers.is_empty() {
                ""
            } else {
                r#"<div class="or">or, if you made your account with it</div>"#
            },
        )
    } else {
        String::new()
    };
    page(
        "Connect a device",
        &format!(
            r#"<p><b>{client}</b> asks to sign in to your Open Cycling World account.</p>
<div class="code">{code}</div>
<p class="note">Only continue if you started this on a device in front of you and it shows this code.</p>
{email_form}<form method="post" action="{action}">
<input type="hidden" name="csrf" value="{csrf}">
<input type="hidden" name="user_code" value="{code}">
{buttons}
<button type="submit" name="action" value="deny">Cancel</button>
</form>"#,
            client = escape(client),
            code = escape(user_code),
            csrf = escape(csrf),
            action = escape(&format!("{base}/device/confirm")),
        ),
    )
}

pub fn message(title: &str, text: &str) -> String {
    page(title, &format!("<p>{}</p>", escape(text)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec 3.2.7 *Brand font*: the headings ask for the brand font, then its
    /// open fallback – both from the site's own /fonts/, nothing else.
    #[test]
    fn headings_take_the_brand_font_then_the_fallback_from_our_fonts() {
        let urls: Vec<&str> = CSS
            .split("url(")
            .skip(1)
            .map(|r| r.split(')').next().unwrap())
            .collect();
        assert_eq!(
            urls,
            ["/fonts/gobold-uplow.woff2", "/fonts/Oswald-Bold.ttf"]
        );
        assert!(
            CSS.contains("h1,h2,.brand b{font-family:\"Gobold Uplow\",\"OCW Heading\",system-ui")
        );
        assert!(!CSS.contains("@import") && !CSS.contains("//"));
        let p = page("Log in", "<p>x</p>");
        assert!(p.contains("@font-face") && p.contains("<h1>Log in</h1>"));
    }

    #[test]
    fn values_are_escaped() {
        let p = device_confirm(
            "https://ocw.example.org/id",
            "<script>x</script>",
            "BCDF-GHJK",
            "c\"srf",
            &[Provider::Google],
            None,
            None,
        );
        assert!(!p.contains("<script>x"), "{p}");
        assert!(p.contains("&lt;script&gt;") && p.contains("c&quot;srf"));
        assert!(
            choose(
                "OCW",
                &[(Provider::Strava, "/authorize?a=1&provider=strava".into())],
                &[],
                None,
                None
            )
            .contains("a=1&amp;provider=strava")
        );
        assert!(device_enter("https://ocw.example.org/id", Some("<b>")).contains("&lt;b&gt;"));
    }

    /// Forms post to absolute URLs under the issuer (spec 9.2 H2: the
    /// service behind the `/id` prefix; a relative `device` from
    /// `/device/confirm` went to `/device/device`).
    #[test]
    fn forms_post_under_the_issuer() {
        let base = "https://ocw.example.org:44433/id";
        assert!(
            device_enter(base, None)
                .contains(r#"action="https://ocw.example.org:44433/id/device""#)
        );
        let p = device_confirm(
            base,
            "Kiosk",
            "BCDF-GHJK",
            "t",
            &[Provider::Google],
            None,
            None,
        );
        assert!(p.contains(r#"action="https://ocw.example.org:44433/id/device/confirm""#));
        assert!(!p.contains(r#"action="device"#));
    }

    /// A provider on placeholders is named as not available, without a link.
    #[test]
    fn unavailable_providers_have_no_link() {
        let p = choose(
            "OCW",
            &[],
            &[Provider::Google, Provider::Strava],
            None,
            None,
        );
        assert!(
            p.contains("Google – not available yet") && p.contains("Strava – not available yet")
        );
        assert!(!p.contains("href="), "{p}");
        assert!(p.contains("No sign-in is available yet"));
        let p = choose(
            "OCW",
            &[(
                Provider::Strava,
                "https://x.example/id/authorize?provider=strava".into(),
            )],
            &[Provider::Google],
            None,
            None,
        );
        assert_eq!(p.matches("href=").count(), 1);
        assert!(!p.contains("No sign-in"));
    }

    fn form() -> EmailForm {
        EmailForm {
            base: "https://ocw.example.org:44433/id".into(),
            req: "r\"q".into(),
            csrf: "c1".into(),
            stamp: "100.ab".into(),
            email: "<ada@example.org>".into(),
            error: Some("<wrong>".into()),
        }
    }

    /// The e-mail forms (9.2 H5): under the issuer, the CSRF token, the
    /// signed time and the honeypot in each, values escaped, no script.
    #[test]
    fn email_forms() {
        let f = form();
        let p = choose("OCW", &[], &[Provider::Google], Some(&f), None);
        assert!(
            p.contains(r#"action="https://ocw.example.org:44433/id/login""#),
            "{p}"
        );
        assert!(!p.contains("No sign-in is available"));
        assert!(p.contains("No account? Create one") && p.contains("/create?req="));
        for page in [
            p,
            password_sign_in("OCW", &f, None),
            signup(&SignupPage {
                base: f.base.clone(),
                req: Some("r\"q".into()),
                csrf: "c1".into(),
                stamp: "100.ab".into(),
                email: "<ada@example.org>".into(),
                name: "<Ada>".into(),
                errors: vec![("password", "<weak>".into())],
                privacy: "https://ocw.example.org:44433/privacy".into(),
            }),
            reset_request(&f.base, "c1", "100.ab", Some("<wrong>")),
        ] {
            assert!(page.contains(r#"name="csrf" value="c1""#), "{page}");
            assert!(page.contains(r#"name="t" value="100.ab""#));
            assert!(page.contains(r#"name="website""#) && page.contains(r#"class="hp""#));
            assert!(!page.contains("<script") && !page.contains("javascript:"));
            assert!(
                !page.contains("<wrong>") && !page.contains("<weak>") && !page.contains("<Ada>")
            );
            assert!(!page.contains("<ada@"));
        }
        let s = signup(&SignupPage {
            base: f.base.clone(),
            errors: vec![("name", "taken".into())],
            ..SignupPage::default()
        });
        assert!(s.contains(r#"action="https://ocw.example.org:44433/id/signup""#));
        assert!(s.contains(r#"name="age""#) && s.contains("16 years"));
        assert!(!s.contains("I have an account"), "no app to go back to");
        let r = reset_new(&f.base, "tok", "c1", None);
        assert!(r.contains(r#"action="https://ocw.example.org:44433/id/reset/new""#));
        assert!(r.contains(r#"name="token" value="tok""#));
        let c = confirm(&f.base, "tok", "c1");
        assert!(c.contains(r#"action="https://ocw.example.org:44433/id/confirm""#));
        assert!(signup_sent("<x@example.org>").contains("&lt;x@example.org&gt;"));
        // The device page's e-mail form.
        let d = device_confirm(
            &f.base,
            "Kiosk",
            "BCDF-GHJK",
            "t",
            &[],
            Some("dreq"),
            Some("<no>"),
        );
        assert!(d.contains("/create?req=dreq") && d.contains("No account? Create one"));
        assert!(d.contains(r#"action="https://ocw.example.org:44433/id/device/password""#));
        assert!(d.contains("&lt;no&gt;"));
        assert!(
            !device_confirm(&f.base, "Kiosk", "BCDF-GHJK", "t", &[], None, None)
                .contains("device/password")
        );
    }
}
