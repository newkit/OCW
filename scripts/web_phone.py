"""Network isolation for the phone tests of spec 3.2.9.

The page is a local build. Its map files come from the same directory
(or, with --site, the static test site). Even a menu which normally lists
public rooms never contacts a game server.
"""
import re
from pathlib import Path
from urllib.parse import urlsplit

TEST_SITE = "https://ocw-test.newk.it"
IPHONE = ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 "
          "(KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1")
ANDROID = ("Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) "
           "Chrome/140.0.0.0 Mobile Safari/537.36")


def page_values(page, when):
    """Values exposed by the page, including what the log's Share action would send.

    Only prepare the text locally. Never open a share sheet in a test.
    """
    values = page.evaluate("""async () => {
      const out = {url: location.href, links: JSON.stringify(Array.from(document.links, a => a.href)),
                   state: JSON.stringify(history.state), cookie: document.cookie};
      for (const s of ['localStorage', 'sessionStorage']) for (let i = 0; i < window[s].length; i++) {
        const k = window[s].key(i); out[s + ':' + k] = window[s].getItem(k);
      }
      if (window.ocwLog) out.report = await window.ocwLog.report();
      if (window.ocw && window.ocw.heap) out.heap = window.ocw.heap();
      return out;
    }""")
    return {f"{when}:{k}": v for k, v in values.items()}


def reading_in(text, readings):
    """Find a simulated sensor angle, allowing three-place decimal rounding.

    Comparing the first decimal digit also matched unrelated log timestamps
    and missed readings whose next digit rounded up.
    """
    for token in re.finditer(r"(?<![\d.])[+-]?\d{1,3}\.\d{2,}", text):
        if round(float(token[0]), 3) in readings:
            return True
    return False


def map_site(site, page):
    if not site:
        return page.rstrip("/")
    parts = urlsplit(site)
    if site.rstrip("/") == TEST_SITE or (
        parts.scheme in ("http", "https") and parts.hostname in ("127.0.0.1", "localhost", "::1")
        and parts.username is None and not parts.query and not parts.fragment
    ):
        return site.rstrip("/")
    raise ValueError("--site needs a local map server or the static test site")


def check_maps(args, cases):
    """Make a missing test fixture clear before starting a browser."""
    if args.site or not {k.strip() for k in args.cases.split(",")}.intersection(cases):
        return
    root = Path(args.dir) / "worlds/earth/root.json"
    if not root.is_file():
        raise SystemExit(f"No signed test map in {root.parent}. Supply a local copy or pass --site {TEST_SITE}")


def launch(pw, wb, args):
    """As in the junction checks, keep the page on WebGL 2."""
    if args.engine == "webkit":
        return wb.mute_browser(pw.webkit.launch())
    gl = (["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--enable-gpu-rasterization"]
          if args.gl == "swiftshader" else ["--enable-features=Vulkan", "--use-angle=vulkan"])
    return wb.mute_browser(pw.chromium.launch(executable_path=wb.find(), args=[
        "--ignore-gpu-blocklist", "--no-proxy-server", "--password-store=basic",
        "--disable-features=WebGPU,WebGPUService", "--disable-blink-features=WebGPU",
        *gl, *wb.MUTE_FLAGS]))


def draw_frames(page, count, timeout):
    """Wait for actual frames, including on a software renderer."""
    target = page.evaluate("window.ocwFrames") + count
    page.wait_for_function("n => window.ocwFrames >= n", arg=target, timeout=timeout * 1000)


def close_phone_context(context):
    """Stop the stream, then let outstanding map reads finish before closing their request client."""
    try:
        # Keep interception in place until the pages stop issuing requests.
        # A late context.request.get error can otherwise fail the next case.
        for page in context.pages:
            page.close()
        context.unroute_all(behavior="wait")
    finally:
        context.close()


def route_maps(context, page, site):
    """Serve the browser's normal catalogue from the test files too."""
    def intercept(route):
        url = route.request.url
        if url.startswith(page):
            route.continue_()
            return
        headers = {"Access-Control-Allow-Origin": page.rstrip("/"),
                   "Cross-Origin-Resource-Policy": "cross-origin"}
        if url.startswith("https://ocw.newk.it/join.json"):
            route.fulfill(status=404, headers=headers)
            return
        for origin in ("https://ocw-files.newk.it", site):
            if url.startswith(origin + "/worlds/") and route.request.method == "GET":
                # Never follow a redirect from the test site, forward a
                # query or pass credentials to another host.
                path = urlsplit(url).path
                req_headers = {k: v for k, v in route.request.headers.items() if k == "range"}
                response = context.request.get(site + path, headers=req_headers, max_redirects=0)
                if 300 <= response.status < 400:
                    route.abort()
                else:
                    route.fulfill(response=response, headers={**response.headers, **headers})
                response.dispose()
                return
        route.abort()

    context.route("**/*", intercept)
    # The only multiplayer case uses a local WebTransport server. No test
    # needs a camera, microphone, voice socket or external game transport.
    context.route_web_socket("**/*", lambda ws: ws.close())
    context.add_init_script("""(() => {
      window.__askedForCamera = false;
      if (navigator.mediaDevices) navigator.mediaDevices.getUserMedia = (c) => {
        if (c.video) window.__askedForCamera = true;
        return Promise.reject(new Error("No media in a phone test"));
      };
      if (window.WebTransport) window.WebTransport = new Proxy(window.WebTransport, {
        construct(target, args) {
          if (!['127.0.0.1', 'localhost', '[::1]'].includes(new URL(args[0]).hostname)) throw new Error('Only local game servers in a phone test');
          return Reflect.construct(target, args);
        }
      });
    })();""")
