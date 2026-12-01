#!/usr/bin/env python3
"""The live check of the public accounts server (spec 9.2 H3), as the apps
see it – no real sign-in, no password anywhere:

    scripts/test-account-live.py [--issuer URL] [--page URL] [--browser] [--form] [--out DIR]

- discovery: the issuer the apps use, its providers (Google), its JWKS
  (Ed25519 keys);
- CORS: the token endpoint's preflight and discovery answer the live page's
  origin, never another one;
- the device flow (client ocw-kiosk, as a kiosk or headset): a code, then
  the token endpoint says "authorization_pending" – nobody confirms it, the
  code expires by itself;
- the browser app's sign-in: /authorize with the live page's exact redirect
  URI, PKCE and provider=google answers with a redirect to Google's
  sign-in page (not followed further); without provider (the apps' generic
  "Sign in") the server's own sign-in page.
- `--browser` (headless Chromium; on a build machine): the page opens
  Settings -> Account (screenshot OUT/account-live-<time>-page.jpg; `--phone`:
  a phone's 390 x 844), its generic "Sign in" (`account signin`, spec 9.1.1,
  2026-12-01) reaches the accounts server's own sign-in page – no
  provider asked for (screenshot …-choice.jpg); the run stops there,
  nothing is pressed.

Exits 0 when every check passed. Network: only the accounts server, the
page and (with --browser) Google's sign-in page.
"""

import argparse
import base64
import datetime
import hashlib
import json
import os
import secrets
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

PUBLIC_ACCOUNT_SERVER = "https://ocw.newk.it:44433/id"  # ocw_client::public
LIVE_PAGE = "https://newkit.github.io/OCW/"
GOOGLE_HOSTS = ("accounts.google.com",)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kw):
        return None


def call(url, data=None, headers=None, method=None, follow=True):
    """(status, headers, body) – HTTP errors are answers too."""
    req = urllib.request.Request(url, data=data.encode() if isinstance(data, str) else data,
                                 headers=headers or {}, method=method)
    opener = urllib.request.build_opener(*([] if follow else [NoRedirect()]))
    try:
        with opener.open(req, timeout=20) as r:
            return r.status, r.headers, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.headers, e.read().decode("utf-8", "replace")


def pkce():
    verifier = base64.urlsafe_b64encode(secrets.token_bytes(48)).rstrip(b"=").decode()
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
    return verifier, challenge


def authorize_url(issuer, page, provider="google"):
    _, challenge = pkce()
    q = urllib.parse.urlencode({
        "response_type": "code", "client_id": "ocw-web", "redirect_uri": page,
        "scope": "openid profile", "state": secrets.token_urlsafe(16),
        "nonce": secrets.token_urlsafe(16), "code_challenge": challenge,
        "code_challenge_method": "S256", **({"provider": provider} if provider else {})})
    return f"{issuer}/authorize?{q}"


def http_checks(issuer, page, check):
    origin = "/".join(page.split("/", 3)[:3])
    st, h, body = call(f"{issuer}/.well-known/openid-configuration", headers={"Origin": origin})
    d = json.loads(body) if st == 200 else {}
    check("discovery answers", st == 200, st)
    check("discovery names the issuer the apps use", d.get("issuer") == issuer, d.get("issuer"))
    check("Google is offered", "google" in d.get("ocw_providers", []), d.get("ocw_providers"))
    check("discovery answers the page's origin (CORS)", h.get("access-control-allow-origin") == origin,
          h.get("access-control-allow-origin"))
    st, _, body = call(d.get("jwks_uri", issuer + "/jwks"))
    keys = json.loads(body).get("keys", []) if st == 200 else []
    check("JWKS has Ed25519 keys", keys and all(k.get("kty") == "OKP" and k.get("crv") == "Ed25519"
                                               for k in keys), f"{len(keys)} key(s)")
    pre = {"Origin": origin, "Access-Control-Request-Method": "POST"}
    _, h, _ = call(f"{issuer}/token", method="OPTIONS", headers=pre)
    check("token preflight allows the page", h.get("access-control-allow-origin") == origin,
          h.get("access-control-allow-origin"))
    _, h, _ = call(f"{issuer}/token", method="OPTIONS", headers=dict(pre, Origin="https://evil.example"))
    check("token preflight refuses another origin", h.get("access-control-allow-origin") is None,
          h.get("access-control-allow-origin"))
    # The device flow up to "authorization pending".
    st, _, body = call(d.get("device_authorization_endpoint", issuer + "/device_authorization"),
                       data="client_id=ocw-kiosk&scope=openid")
    da = json.loads(body) if st == 200 else {}
    check("device code issued", st == 200 and len(da.get("user_code", "")) == 9,
          "code shape %s, verification uri %s" % (
              "XXXX-XXXX" if da.get("user_code") else None, da.get("verification_uri")))
    if da.get("device_code"):
        form = urllib.parse.urlencode({"grant_type": "urn:ietf:params:oauth:grant-type:device_code",
                                       "device_code": da["device_code"], "client_id": "ocw-kiosk"})
        st, _, body = call(d.get("token_endpoint", issuer + "/token"), data=form,
                           headers={"Content-Type": "application/x-www-form-urlencoded"})
        err = json.loads(body).get("error") if body.startswith("{") else body[:80]
        check("device token: authorization pending", err == "authorization_pending", f"HTTP {st} {err}")
    # The browser app's sign-in reaches Google.
    st, h, _ = call(authorize_url(issuer, page), follow=False)
    loc = h.get("location") or ""
    host = urllib.parse.urlsplit(loc).hostname
    check("authorize with the live page's redirect goes to Google", st in (302, 303) and host in GOOGLE_HOSTS,
          f"HTTP {st} -> {host}")
    # The apps' generic "Sign in" (9.1.1, 2026-12-01): no provider, the
    # server's own page with Google and the e-mail form.
    st, _, body = call(authorize_url(issuer, page, provider=None), follow=False)
    check("authorize without a provider shows the server's sign-in page", st == 200 and "<html" in body.lower(),
          f"HTTP {st}")
    st, h, _ = call(authorize_url(issuer, "https://evil.example/"), follow=False)
    check("an unregistered redirect gets no redirect", st not in (301, 302, 303, 307, 308), f"HTTP {st}")


def browser_check(issuer, page, out, check, phone=False):
    here = os.path.dirname(os.path.abspath(__file__))
    sys.path.insert(0, here)
    import importlib.util
    spec = importlib.util.spec_from_file_location("test_web", os.path.join(here, "test-web.py"))
    tw = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(tw)
    import tempfile
    import web_browser
    os.makedirs(out, exist_ok=True)
    base = os.path.join(out, "account-live-" + datetime.datetime.now().strftime("%Y%m%d-%H%M%S"))
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    log = open(base + ".log", "w")
    w, h = (390, 844) if phone else (1280, 720)
    proc, cdp = tw.start_browser(web_browser.find(), tw.chromium_flags(profile, w, h), log)
    lines = []
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        target = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget", {"targetId": target["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Page.enable"):
            cdp.call(m)
        cdp.call("Emulation.setDeviceMetricsOverride",
                 {"width": w, "height": h, "deviceScaleFactor": 2 if phone else 1, "mobile": phone})
        if phone:
            cdp.call("Emulation.setTouchEmulationEnabled", {"enabled": True, "maxTouchPoints": 5})
        # The live page names the public server itself (config.json); auth=
        # only when another issuer is checked or the page predates H3.
        query = "?route=hills&name=Ada" + ("" if os.environ.get("OCW_LIVE_PAGE_DEFAULT") else
                                           "&auth=" + urllib.parse.quote(issuer, safe=""))
        cdp.call("Page.navigate", {"url": page + query})

        def console(line):
            cdp.eval(f"window.ocw && window.ocw.console({json.dumps(line)})")

        def menu():
            raw = cdp.eval("window.ocw && window.ocw.menu ? window.ocw.menu() : ''")
            return json.loads(raw) if raw else {}

        end = time.time() + 120
        while time.time() < end and not cdp.eval("!!(window.ocw && window.ocw.menu)"):
            cdp.pump(0.5)
        check("the live page runs", cdp.eval("!!(window.ocw && window.ocw.menu)"), None)
        time.sleep(3)
        for line in ["menu close", "menu open"] + ["menu down"] * 5 + ["menu select", "menu select"]:
            console(line)
            cdp.pump(0.3)
        m = {}
        end = time.time() + 15
        while time.time() < end:
            cdp.pump(0.3)
            m = menu()
            labels = list(m.get("items", []))
            if m.get("title") == "Account" and labels:
                break
        labels = list(m.get("items", []))
        lines.append("account page: %s %s" % (m.get("status"), labels))
        check("Settings -> Account offers one Sign in", m.get("title") == "Account" and "Sign in" in labels,
              labels)
        check("no provider rows (the server's page has the choice)",
              not any(l and ("Google" in l or "Strava" in l or "mail" in l) for l in labels), labels)
        cdp.screenshot(base + "-page.jpg")
        console("menu close")
        console("account signin")
        at, body = "", ""
        end = time.time() + 30
        target = issuer + "/authorize"
        while time.time() < end:
            cdp.pump(0.5)
            try:
                at = cdp.eval("location.href") or ""
                body = cdp.eval("document.body ? document.body.innerText : ''") or ""
            except Exception:  # noqa: BLE001 – the page is navigating
                continue
            if at.startswith(target) and body.strip():
                break
        # Only that a page from the account server loads (its look changes
        # with 9.2 H6); nothing is pressed.
        check("Sign in reaches a page of the account server, no provider asked for",
              at.startswith(target) and "provider=" not in at and bool(body.strip()), at.split("?")[0])
        time.sleep(1)
        cdp.pump(0.5)
        cdp.screenshot(base + "-choice.jpg")
        print(f"screenshots: {base}-page.jpg {base}-choice.jpg")
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        log.write("\n".join(lines) + "\n")
        log.close()


def form_check(issuer, page, out, check):
    """A real browser's form post (9.2 H5's fix, 2026-11-30): the e-mail
    sign-in page reached through /authorize?provider=password, a made-up
    address with a wrong password, submitted after a few seconds – the
    answer must be the normal "wrong address or password" page (401), not
    "The page expired" (the CSRF / form-time check refusing the browser)."""
    here = os.path.dirname(os.path.abspath(__file__))
    sys.path.insert(0, here)
    import importlib.util
    import tempfile
    spec = importlib.util.spec_from_file_location("test_web", os.path.join(here, "test-web.py"))
    tw = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(tw)
    import web_browser
    os.makedirs(out, exist_ok=True)
    base = os.path.join(out, "account-live-form-" + datetime.datetime.now().strftime("%Y%m%d-%H%M%S"))
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    log = open(base + ".log", "w")
    proc, cdp = tw.start_browser(web_browser.find(), tw.chromium_flags(profile, 900, 900, gpu="webgl2"), log)
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        target = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget", {"targetId": target["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Page.enable", "Network.enable"):
            cdp.call(m)
        cdp.call("Page.navigate", {"url": authorize_url(issuer, page, provider="password")})
        end = time.time() + 30
        while time.time() < end and not cdp.eval("!!document.querySelector('input[name=password]')"):
            cdp.pump(0.5)
        check("the e-mail sign-in form opens", cdp.eval("!!document.querySelector('input[name=password]')"),
              cdp.eval("location.pathname"))
        time.sleep(5)  # a person's typing time (the form's time check)
        cdp.eval("document.querySelector('input[name=email]').value='ada.rider@example.org';"
                 "document.querySelector('input[name=password]').value='not-the-password-4711';"
                 "document.querySelector('form').querySelector('button[type=submit]').click(); true")
        status, text = None, ""
        end = time.time() + 30
        while time.time() < end:
            for m in cdp.pump(0.5):
                if m.get("method") == "Network.responseReceived" and m["params"]["type"] == "Document" \
                        and m["params"]["response"]["url"].endswith("/login"):
                    status = m["params"]["response"]["status"]
            if status:
                time.sleep(1)
                cdp.pump(0.3)
                text = cdp.eval("document.body ? document.body.innerText : ''") or ""
                break
        cdp.screenshot(base + ".jpg")
        check("the form post is answered as a sign-in (not 'page expired')",
              status == 401 and "expired" not in text.lower(),
              "HTTP %s: %s" % (status, " ".join(text.split())[:120]))
        print(f"screenshot: {base}.jpg")
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        log.close()


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--issuer", default=PUBLIC_ACCOUNT_SERVER)
    p.add_argument("--page", default=LIVE_PAGE)
    p.add_argument("--browser", action="store_true")
    p.add_argument("--phone", action="store_true", help="--browser at a phone's size (390 x 844, touch)")
    p.add_argument("--form", action="store_true",
                   help="a real browser's e-mail sign-in form post with a wrong password (expects 401)")
    p.add_argument("--out", default="test-output/account-live")
    a = p.parse_args()
    results = []

    def check(name, ok, detail):
        results.append(bool(ok))
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {detail}")

    http_checks(a.issuer.rstrip("/"), a.page, check)
    if a.browser:
        try:
            browser_check(a.issuer.rstrip("/"), a.page, a.out, check, a.phone)
        except Exception as e:  # noqa: BLE001 – reported
            check("browser run", False, repr(e))
    if a.form:
        try:
            form_check(a.issuer.rstrip("/"), a.page, a.out, check)
        except Exception as e:  # noqa: BLE001 – reported
            check("form run", False, repr(e))
    sys.exit(0 if all(results) else 1)


if __name__ == "__main__":
    main()
