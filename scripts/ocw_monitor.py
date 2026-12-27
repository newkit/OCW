"""Read-only web monitor for one OCW session (spec 11.4.5).

The game never accepts a connection. A single tailer reads the local files
independently of the recorder. Each viewer samples the most recent image
and dashboard update. A slow tab cannot hold up the game or other tabs.
"""

import base64
import hmac
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import ipaddress
import os
from pathlib import Path
import select
import socket
import ssl
import stat
import sys
import threading
import time
import zipfile
import zlib

from ocw_report import IMAGE, Report, load_manifest, pack, page

MAX_IMAGE = 32 << 20
BOUNDARY = b"ocw-video-frame"
LAN = tuple(map(ipaddress.ip_network, ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "fc00::/7")))


def access(args):
    """Only a deliberate --open-lan can expose a session without a password."""
    address = ipaddress.ip_address(args.bind)
    if not 0 <= args.port <= 65535:
        raise ValueError("--port must be 0–65535")
    if bool(args.cert) != bool(args.key):
        raise ValueError("Provide both --cert and --key for TLS")
    if args.open_lan:
        if not any(address in net for net in LAN) or args.token_file:
            raise ValueError("--open-lan requires a specific private LAN address and no --token-file")
    elif not address.is_loopback and not (args.token_file and args.cert):
        raise ValueError("Remote access requires --token-file, --cert and --key. "
                         "Use --open-lan only for non-sensitive demos on a trusted LAN")
    auth = None
    if args.token_file:
        meta = args.token_file.lstat()
        if (not stat.S_ISREG(meta.st_mode) or meta.st_size > 1024
                or (os.name == "posix" and (meta.st_mode & 0o077 or meta.st_uid != os.getuid()))):
            raise ValueError("Choose your own private --token-file (mode 0600)")
        secret = args.token_file.read_bytes().rstrip(b"\r\n")
        if len(secret) < 16 or not all(33 <= c <= 126 for c in secret):
            raise ValueError("Use a single line of at least 16 printable ASCII characters without spaces")
        auth = b"Basic " + base64.b64encode(b"ocw:" + secret)
    tls = None
    if args.cert:
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(args.cert, args.key, password=lambda: b"")
    return address, auth, tls


def jpeg(folder, name):
    """The viewer can only read a recorded frame, never a request-supplied path."""
    if not IMAGE.fullmatch(name):
        return None
    p = folder / "desktop" / name
    try:
        if p.parent.is_symlink() or p.parent.parent.is_symlink():
            return None
        info = p.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_size > MAX_IMAGE:
            return None
        with p.open("rb") as f:
            if not os.path.samestat(info, os.fstat(f.fileno())):
                return None
            b = f.read(info.st_size + 1)
        if len(b) == info.st_size and b.startswith(b"\xff\xd8") and b.endswith(b"\xff\xd9"):
            return b
    except OSError:
        pass
    return None


class Feed:
    """One bounded latest-value channel per stream. No per-viewer queues."""

    def __init__(self, folder, logs):
        self.folder = folder.resolve(strict=True)
        for name in ("manifest.json", "desktop", "desktop/frames", "server"):
            if (self.folder / name).is_symlink():
                raise ValueError("Choose a recording without linked streams")
        self.report = Report(self.folder)
        self.logs = logs
        self.changed = threading.Condition()
        self.stopped = threading.Event()
        self.allowed = set()
        self.latest = None
        self.data = None
        self.offline = None
        self.live = True
        self.last = time.monotonic()
        self.refresh = 0
        self.error = None
        fps = self.report.manifest.get("video_fps", 0)
        self.video = bool(fps)
        self.period = 1 / max(5, min(60, fps * 2))
        self.poll()

    def poll(self):
        r = self.report
        prev = len(r.images)
        now = time.monotonic()
        positions = dict(r.readers)
        update = now >= self.refresh
        if update:
            r.manifest = load_manifest(self.folder)
        done = "end_us" in r.manifest
        r.poll(live=not done, logs=self.logs)
        if positions != r.readers:
            self.last = now
        # A combined session has no end_us. A killed recorder may have
        # neither end records nor a final manifest. Show the partial replay.
        if not done and (set(r.ends) == set(r.manifest["roles"]) or now - self.last > 12):
            # A large log may still have more than the live poll's byte limit.
            r.poll(logs=self.logs)
            done = True
        new = r.images[prev:]
        picture = None
        if new and not done:
            t, name, frame, _ = max(new)
            if self.latest is None or t > self.latest[0]:
                content = jpeg(self.folder, name)
                if content:
                    picture = (t, part(t, frame, content))
        data = None
        if update or done:
            payload = r.payload(live=not done)
            payload["logs_hidden"] = not self.logs
            # Keep machine-local home directories out of shared log excerpts.
            home = str(Path.home())
            payload["logs"] = [[t, role, text.replace(home, "~")] for t, role, text in payload["logs"]]
            if done:
                # The downloaded viewer reads local images and opens no sockets.
                self.offline = pack(payload)
            payload["remote"] = True
            data = pack(payload)
            self.refresh = now + 1
        if data is not None or new:
            with self.changed:
                self.allowed.update(row[1] for row in new)
                if picture:
                    self.latest = picture
                if data is not None:
                    self.data = data
                    self.live = not done
                self.changed.notify_all()

    def run(self):
        try:
            while self.live and not self.stopped.wait(self.period):
                self.poll()
        except (ValueError, OSError, TypeError, KeyError, OverflowError) as e:
            self.error = e
            self.stop()

    def stop(self):
        self.stopped.set()
        with self.changed:
            self.changed.notify_all()

    def updates(self, video):
        previous = None

        def available():
            return self.latest if video else self.data

        while not self.stopped.is_set():
            with self.changed:
                ready = self.changed.wait_for(
                    lambda: available() is not previous or not self.live or self.stopped.is_set(),
                    timeout=3)
                if self.stopped.is_set() or (not self.live and available() is previous):
                    return
                if ready:
                    previous = available()
            # Never hold the feed lock during a network write. During a render
            # stall the handler still needs to notice a disconnected client.
            yield (previous[1] if video else previous) if ready else None

    def replay(self):
        images = sorted(self.report.images)
        start = time.monotonic()
        for at, name, number, _ in images:
            if self.stopped.wait((at - images[0][0]) / 1000 - (time.monotonic() - start)):
                return
            content = jpeg(self.folder, name)
            if content:
                yield part(at, number, content)


def part(at, number, b):
    return (b"--" + BOUNDARY + b"\r\nContent-Type: image/jpeg\r\n"
            + f"Content-Length: {len(b)}\r\nX-OCW-Time-Ms: {at:d}\r\nX-OCW-Frame: {number:d}\r\n\r\n".encode("ascii")
            + b + b"\r\n")


class Viewer(BaseHTTPRequestHandler):
    """No file server, command channels, client data storage or raw request logs."""

    server_version = "OCW"
    sys_version = ""
    timeout = 8

    def log_message(self, *args):
        pass

    def end_headers(self):
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header("Content-Security-Policy", "default-src 'none'; img-src 'self'; connect-src 'self'; "
                         "script-src 'unsafe-inline'; style-src 'unsafe-inline'; frame-ancestors 'none'; "
                         "base-uri 'none'; form-action 'none'")
        super().end_headers()

    def reply(self, body=b"", mime="text/plain", status=200):
        self.send_response(status)
        if status == 401:
            self.send_header("WWW-Authenticate", 'Basic realm="OCW monitor"')
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def stream(self, feed, video):
        self.send_response(200)
        # A rolling two-minute trace has many repeated metric names. Flush
        # each event separately so a browser can display it immediately.
        compressor = None
        if not video:
            self.send_header("Vary", "Accept-Encoding")
            accepted = self.headers.get("Accept-Encoding", "").lower().split(",")
            if any(coding.strip() == "gzip" for coding in accepted):
                compressor = zlib.compressobj(3, wbits=16 + zlib.MAX_WBITS)
                self.send_header("Content-Encoding", "gzip")
        self.send_header("Content-Type", "multipart/x-mixed-replace; boundary=" + BOUNDARY.decode()
                         if video else "text/event-stream; charset=utf-8")
        self.send_header("X-Accel-Buffering", "no")
        self.end_headers()
        if self.command == "HEAD":
            return
        stream = feed.replay() if video and not feed.live else feed.updates(video)
        for item in stream:
            if item is None:
                if select.select([self.connection], [], [], 0)[0]:
                    return
            elif video:
                self.wfile.write(item)
            else:
                event = b"data: " + item.encode("utf-8") + b"\n\n"
                if compressor:
                    event = compressor.compress(event) + compressor.flush(zlib.Z_SYNC_FLUSH)
                self.wfile.write(event)
        if compressor:
            self.wfile.write(compressor.flush())
        if video:
            self.wfile.write(b"--" + BOUNDARY + b"--\r\n")

    def download(self, feed):
        if feed.live:
            return self.reply(b"Wait for the recording to finish", status=409)
        self.send_response(200)
        self.send_header("Content-Type", "application/zip")
        self.send_header("Content-Disposition", 'attachment; filename="ocw-replay.zip"')
        self.end_headers()
        if self.command == "HEAD":
            return
        # Stream the same sanitized view the browser can see. Never copy a
        # session directory, the original HTML, raw event streams or log files.
        with zipfile.ZipFile(self.wfile, "w") as archive:
            archive.writestr("report.html", page(feed.offline), zipfile.ZIP_DEFLATED)
            archive.writestr("timeline.json", feed.offline, zipfile.ZIP_DEFLATED)
            for name in sorted(feed.allowed):
                if body := jpeg(feed.folder, name):
                    archive.writestr("desktop/" + name, body)

    def do_GET(self):
        auth = self.server.auth
        if auth is not None:
            if not hmac.compare_digest(self.headers.get("Authorization", "").encode("latin-1"), auth):
                return self.reply(status=401)
        else:
            # Refuse arbitrary host names on unauthenticated listeners.
            host = self.headers.get("Host", "").lower()
            name, sep, port = host.rpartition(":")
            if sep and port.isdigit() and not host.endswith("]"):
                host = name
            if host.strip("[]") not in self.server.hosts:
                return self.reply(status=403)
        feed = self.server.feed
        if self.path in ("/", "/report.html"):
            return self.reply(page(feed.data).encode(), "text/html; charset=utf-8")
        if self.path == "/snapshot.json":
            return self.reply(feed.data.encode(), "application/json")
        if self.path == "/replay.zip":
            return self.download(feed)
        if self.path == "/events":
            return self.stream(feed, False)
        if self.path == "/video.mjpg" and feed.video:
            return self.stream(feed, True)
        if self.path.startswith("/desktop/"):
            name = self.path[len("/desktop/"):]
            with feed.changed:
                allowed = name in feed.allowed
            if allowed and (body := jpeg(feed.folder, name)):
                return self.reply(body, "image/jpeg")
        if self.path == "/favicon.ico":
            return self.reply(status=204)
        self.reply(status=404)

    do_HEAD = do_GET


class Monitor(ThreadingHTTPServer):
    """Bind before attaching, serve a single recording until interrupted."""

    request_queue_size = 24

    def __init__(self, args):
        address, self.auth, self.tls = access(args)
        self.address_family = socket.AF_INET6 if address.version == 6 else socket.AF_INET
        self.hosts = {str(address)}
        if address.is_loopback:
            self.hosts.add("localhost")
        self.slots = threading.BoundedSemaphore(24)
        self.open_lan = args.open_lan
        self.logs = args.logs
        self.feed = None
        self.http = None
        super().__init__((str(address), args.port), Viewer)

    def process_request(self, request, client_address):
        if not self.slots.acquire(blocking=False):
            self.shutdown_request(request)
            return
        try:
            super().process_request(request, client_address)
        except Exception:
            self.slots.release()
            raise

    def process_request_thread(self, request, client_address):
        try:
            super().process_request_thread(request, client_address)
        finally:
            self.slots.release()

    def finish_request(self, request, client_address):
        # A stalled handshake must not block other connections or the recorder.
        try:
            if self.tls:
                request.settimeout(Viewer.timeout)
                with self.tls.wrap_socket(request, server_side=True) as conn:
                    super().finish_request(conn, client_address)
            else:
                super().finish_request(request, client_address)
        except OSError:
            pass  # Disconnected viewer, bad handshake or slow socket.

    def start(self, folder):
        self.feed = Feed(folder, self.logs)
        if self.open_lan:
            print("Anyone who can reach this address can watch and download the replay.", file=sys.stderr)
        if self.logs:
            print("The dashboard and downloaded replay include application log excerpts.", file=sys.stderr)
        self.reader = threading.Thread(target=self.feed.run, daemon=True)
        self.reader.start()
        self.http = threading.Thread(target=self.serve_forever, kwargs={"poll_interval": .1}, daemon=True)
        self.http.start()
        host, port = self.server_address[:2]
        if self.address_family == socket.AF_INET6:
            host = "[" + host + "]"
        print(f"Monitor at {'https' if self.tls else 'http'}://{host}:{port}/", flush=True)

    def wait(self):
        # Stay available for immediate replay once the capture finishes.
        while not self.feed.stopped.wait(.5):
            if not self.http.is_alive():
                raise OSError("HTTP monitor stopped")
        if self.feed.error:
            raise self.feed.error

    def __exit__(self, *exc):
        if self.feed:
            self.feed.stop()
            self.reader.join(timeout=3)
        if self.http:
            self.shutdown()
            self.http.join()
        super().__exit__(*exc)
