#!/usr/bin/python3 -I
"""Receiving mail on the OCW deploy server (spec 9.2 H4, 11.6;
deploy/server/README.md *Mail: sending and receiving*): copies new messages
of one IMAP mailbox (machines.toml imap_user, e.g. the relay's sender) into a
local Maildir, records delivery-status reports (bounces) as JSON lines, and
lists / shows what arrived. Installed as /usr/local/lib/ocw/ocw-mail-fetch by
mail-setup.sh (mail_imap = "on").

  ocw-mail-fetch fetch            (the timer, as the user ocw-mail) new messages
                                  into DIR/inbox, bounces into DIR/bounces.jsonl,
                                  older than OCW_IMAP_KEEP_DAYS pruned here
  ocw-mail-fetch list [--last N]  date, masked sender, subject (no bodies)
  ocw-mail-fetch show ID          one message's plain-text body

The mailbox stays the master copy: it is opened read-only (EXAMINE) and read
with BODY.PEEK – nothing is deleted, moved or flagged there. The password is
read only from systemd's credential (LoadCredential=imap-password, the root
0600 file /etc/ocw/mail/imap-password) – never from the environment, an
argument or this script's output.

DIR/bounces.jsonl, one line per recipient of a delivery-status report
(multipart/report; report-type=delivery-status, RFC 3464):
  {"time": "2026-11-30T12:00:00Z",       the report's arrival (UTC)
   "id": "1234",                          its message here (`show ID`)
   "recipient": "a***@example.org",       Final-Recipient, masked
   "recipient_sha256": "…",               SHA-256 of the lower-case address
   "action": "failed",                    failed | delayed | delivered | relayed | expanded
   "status": "5.1.1",                     the enhanced status code
   "diagnostic": "smtp; 550 5.1.1 …",     Diagnostic-Code, addresses masked, ≤ 200 characters
   "original_message_id": "<…@…>"}        Message-ID of the mail that bounced ("" if not given)
"""

from __future__ import annotations

import email
import email.errors
import email.header
import email.parser
import email.policy
import email.utils
import hashlib
import imaplib
import json
import os
import re
import ssl
import sys
import time
from datetime import datetime, timedelta, timezone
from pathlib import Path

ENV_FILE = "/etc/ocw/mail-imap.env"  # OCW_MAIL_IMAP_ENV overrides it (tests)
MAX_PER_RUN = 200
MAX_SIZE = 25 * 1024 * 1024  # larger messages are skipped (named in the state)
MAX_BODY = 64 * 1024  # `show` prints at most this many characters
_ADDR = re.compile(r"[A-Za-z0-9._%+=-]+@([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+)")
_NAME = re.compile(r"^\d+\.V(\d+)I(\d+)\.ocw$")


# ---- pure helpers (tested on the coordinator) -----------------------------

def mask_address(addr: str) -> str:
    """a***@domain: the first character of the local part, the domain."""
    addr = (addr or "").strip().strip("<>")
    if "@" not in addr:
        return "***" if addr else ""
    local, dom = addr.rsplit("@", 1)
    return "%s***@%s" % (local[:1], dom.lower())


def mask_text(text: str) -> str:
    """Every e-mail address in a text masked."""
    return _ADDR.sub(lambda m: mask_address(m.group(0)), text or "")


def decode(value) -> str:
    """A header value as text (RFC 2047 words decoded), on one line."""
    if value is None:
        return ""
    try:
        s = str(email.header.make_header(email.header.decode_header(str(value))))
    except (UnicodeError, LookupError, email.errors.HeaderParseError):
        s = str(value)
    return " ".join(s.split())


def load_env(path: str = ENV_FILE) -> dict:
    """KEY="value" lines (the rendered mail-imap.env; no secrets in it)."""
    out = {}
    try:
        text = Path(path).read_text(encoding="utf-8")
    except OSError:
        return out
    for line in text.splitlines():
        m = re.match(r'^([A-Z_][A-Z0-9_]*)="(.*)"$', line.strip())
        if m:
            out[m.group(1)] = m.group(2)
    return out


def is_dsn(msg) -> bool:
    return (msg.get_content_type() == "multipart/report"
            and (msg.get_param("report-type") or "").lower() == "delivery-status")


def _fields(block: str) -> dict:
    """One header block of a message/delivery-status part (continuations
    joined, names lower-case)."""
    out, last = {}, None
    for line in block.splitlines():
        if line[:1] in (" ", "\t") and last:
            out[last] += " " + line.strip()
            continue
        if ":" in line:
            k, v = line.split(":", 1)
            last = k.strip().lower()
            out[last] = v.strip()
    return out


def _status_text(part) -> str:
    """The raw text of a message/delivery-status part (the email package may
    hand it over as sub-messages, one per field block)."""
    payload = part.get_payload()
    if isinstance(payload, list):
        return "\n\n".join(m.as_string() if hasattr(m, "as_string") else str(m) for m in payload)
    raw = part.get_payload(decode=True)
    if raw is not None:
        return raw.decode("utf-8", "replace")
    return str(payload or "")


def parse_dsn(msg) -> list:
    """The per-recipient entries of a delivery-status report (RFC 3464):
    [{recipient, action, status, diagnostic, original_message_id}] with the
    plain recipient (mask it before writing it anywhere); [] for another
    message."""
    if not is_dsn(msg):
        return []
    orig_id = ""
    status = None
    for part in msg.walk():
        ct = part.get_content_type()
        if ct == "message/delivery-status" and status is None:
            status = _status_text(part)
        elif ct in ("text/rfc822-headers", "message/rfc822", "message/rfc822-headers") and not orig_id:
            if ct == "message/rfc822" and isinstance(part.get_payload(), list) and part.get_payload():
                orig_id = decode(part.get_payload()[0].get("Message-ID"))
            else:
                raw = part.get_payload(decode=True) or str(part.get_payload() or "").encode()
                orig_id = decode(email.message_from_bytes(raw).get("Message-ID"))
    if status is None:
        return []
    blocks = [b for b in re.split(r"\r?\n\s*\r?\n", status.strip()) if b.strip()]
    out = []
    for b in blocks[1:] if len(blocks) > 1 else blocks:
        f = _fields(b)
        rcpt = f.get("final-recipient") or f.get("original-recipient") or ""
        if not rcpt:
            continue
        rcpt = rcpt.split(";", 1)[-1].strip().strip("<>")
        out.append({"recipient": rcpt, "action": (f.get("action") or "").lower(),
                    "status": (f.get("status") or "").split()[0] if f.get("status") else "",
                    "diagnostic": f.get("diagnostic-code") or "", "original_message_id": orig_id})
    return out


def bounce_lines(msg, msg_id: str, arrived: float) -> list:
    """The bounces.jsonl lines (JSON text, no newline) for one message."""
    out = []
    when = datetime.fromtimestamp(arrived, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    for e in parse_dsn(msg):
        out.append(json.dumps({
            "time": when, "id": msg_id, "recipient": mask_address(e["recipient"]),
            "recipient_sha256": hashlib.sha256(e["recipient"].lower().encode()).hexdigest(),
            "action": e["action"], "status": e["status"],
            "diagnostic": mask_text(" ".join(e["diagnostic"].split()))[:200],
            "original_message_id": e["original_message_id"]}, sort_keys=False))
    return out


def plain_body(msg) -> str:
    """The first text/plain part (not an attachment), decoded; else a note."""
    for part in msg.walk():
        if part.get_content_type() == "text/plain" and part.get_content_disposition() != "attachment":
            raw = part.get_payload(decode=True) or b""
            charset = part.get_content_charset() or "utf-8"
            try:
                text = raw.decode(charset, "replace")
            except LookupError:
                text = raw.decode("utf-8", "replace")
            if len(text) > MAX_BODY:
                text = text[:MAX_BODY] + "\n[… cut at %d characters]" % MAX_BODY
            return text
    return "[no plain-text part]"


# ---- the local Maildir ----------------------------------------------------

class Store:
    def __init__(self, root: Path):
        self.root = root
        self.inbox = root / "inbox"
        self.state_file = root / "state.json"
        self.bounces = root / "bounces.jsonl"

    def ensure(self):
        for d in (self.inbox, self.inbox / "tmp", self.inbox / "new", self.inbox / "cur"):
            d.mkdir(parents=True, exist_ok=True)
            os.chmod(d, 0o700)

    def state(self) -> dict:
        try:
            return json.loads(self.state_file.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return {}

    def save_state(self, st: dict):
        tmp = self.state_file.with_suffix(".tmp")
        tmp.write_text(json.dumps(st, indent=1) + "\n", encoding="utf-8")
        os.chmod(tmp, 0o640)
        os.replace(tmp, self.state_file)

    def files(self) -> list:
        out = []
        for sub in ("new", "cur"):
            d = self.inbox / sub
            if d.is_dir():
                out += [p for p in d.iterdir() if _NAME.match(p.name.split(":", 1)[0])]
        return out

    def message_ids(self) -> set:
        ids = set()
        for p in self.files():
            with open(p, "rb") as fh:
                h = email.parser.BytesHeaderParser(policy=email.policy.compat32).parse(fh)
            if h.get("Message-ID"):
                ids.add(str(h.get("Message-ID")).strip())
        return ids

    def add(self, raw: bytes, uidvalidity: int, uid: int, arrived: float) -> Path:
        name = "%d.V%dI%d.ocw" % (int(arrived), uidvalidity, uid)
        tmp = self.inbox / "tmp" / name
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "wb") as fh:
            fh.write(raw)
        os.utime(tmp, (arrived, arrived))
        dst = self.inbox / "new" / name
        os.replace(tmp, dst)
        return dst

    def add_bounces(self, lines: list):
        if not lines:
            return
        new = not self.bounces.exists()
        with open(self.bounces, "a", encoding="utf-8") as fh:
            for line in lines:
                fh.write(line + "\n")
        if new:
            os.chmod(self.bounces, 0o640)

    def prune(self, keep_days: int, now: float | None = None) -> int:
        """Removes local messages and bounce lines older than keep_days
        (the IMAP server keeps its copy)."""
        cut = (now or time.time()) - keep_days * 86400
        n = 0
        for p in self.files():
            if p.stat().st_mtime < cut:
                p.unlink()
                n += 1
        if self.bounces.exists():
            keep = []
            limit = datetime.fromtimestamp(cut, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
            lines = self.bounces.read_text(encoding="utf-8").splitlines()
            for line in lines:
                try:
                    if json.loads(line).get("time", "") >= limit:
                        keep.append(line)
                except ValueError:
                    pass
            if len(keep) != len(lines):
                tmp = self.bounces.with_suffix(".tmp")
                tmp.write_text("".join(x + "\n" for x in keep), encoding="utf-8")
                os.chmod(tmp, 0o640)
                os.replace(tmp, self.bounces)
        return n

    def listing(self, last: int) -> list:
        """[(id, arrived, masked sender, subject, bounce)] newest last."""
        rows = []
        for p in self.files():
            m = _NAME.match(p.name.split(":", 1)[0])
            with open(p, "rb") as fh:
                h = email.parser.BytesHeaderParser(policy=email.policy.compat32).parse(fh)
            sender = email.utils.parseaddr(decode(h.get("From")))[1]
            bounce = (h.get_content_type() == "multipart/report"
                      and (h.get_param("report-type") or "").lower() == "delivery-status")
            rows.append((m.group(2), p.stat().st_mtime, mask_address(sender),
                         mask_text(decode(h.get("Subject")))[:100], bounce))
        rows.sort(key=lambda r: (r[1], int(r[0])))
        return rows[-last:] if last > 0 else rows

    def find(self, msg_id: str) -> Path | None:
        hits = [p for p in self.files() if _NAME.match(p.name.split(":", 1)[0]).group(2) == msg_id]
        return max(hits, key=lambda p: p.stat().st_mtime) if hits else None


# ---- IMAP -----------------------------------------------------------------

def connect(env: dict, password: str):
    host = env["OCW_IMAP_HOST"]
    port = int(env.get("OCW_IMAP_PORT") or 993)
    ctx = ssl.create_default_context()
    if env.get("OCW_IMAP_TLS_VERIFY", "true") == "false":
        ctx.check_hostname = False
        ctx.verify_mode = ssl.CERT_NONE
    if port == 143:  # STARTTLS, required
        m = imaplib.IMAP4(host, port, timeout=60)
        m.starttls(ssl_context=ctx)
    else:
        m = imaplib.IMAP4_SSL(host, port, ssl_context=ctx, timeout=60)
    m.login(env["OCW_IMAP_USER"], password)
    return m


def _uids(data) -> list:
    return [int(x) for x in b" ".join(x for x in data if x).split()] if data else []


def uidvalidity(m) -> int:
    """The mailbox's UIDVALIDITY from SELECT's response code, else STATUS."""
    v = (m.response("UIDVALIDITY")[1] or [None])[-1]
    if not v:
        typ, data = m.status("INBOX", "(UIDVALIDITY)")
        hit = re.search(rb"UIDVALIDITY (\d+)", b" ".join(x for x in data or [] if isinstance(x, bytes)))
        v = hit.group(1) if hit else b"0"
    return int(v)


def fetch(env: dict, password: str, store: Store, now: float | None = None) -> dict:
    """New messages of INBOX into the store (read-only on the server)."""
    now = now or time.time()
    keep = int(env.get("OCW_IMAP_KEEP_DAYS") or 30)
    store.ensure()
    st = store.state()
    m = connect(env, password)
    got = 0
    skipped = []
    try:
        typ, _ = m.select("INBOX", readonly=True)
        if typ != "OK":
            raise RuntimeError("INBOX cannot be opened")
        uv = uidvalidity(m)
        known = set()
        if st.get("uidvalidity") != uv:
            st = {"uidvalidity": uv, "last_uid": 0}
            known = store.message_ids()  # the server renumbered: no duplicates
        last = int(st.get("last_uid") or 0)
        since = (datetime.fromtimestamp(now, timezone.utc) - timedelta(days=keep)).strftime("%d-%b-%Y")
        typ, data = m.uid("SEARCH", None, "UID", "%d:*" % (last + 1), "SINCE", since)
        uids = sorted(u for u in _uids(data) if u > last)[:MAX_PER_RUN]
        for uid in uids:
            # The size and arrival first, the body (PEEK: not flagged) only when small enough.
            typ, data = m.uid("FETCH", str(uid), "(RFC822.SIZE INTERNALDATE)")
            meta = b" ".join(x[0] if isinstance(x, tuple) else x for x in data or [] if x)
            size = re.search(rb"RFC822\.SIZE (\d+)", meta)
            if size and int(size.group(1)) > MAX_SIZE:
                skipped.append(uid)
                last = uid
                continue
            typ, data = m.uid("FETCH", str(uid), "(BODY.PEEK[])")
            raw = next((x[1] for x in data or [] if isinstance(x, tuple)), None)
            if raw is None:
                skipped.append(uid)
                last = uid
                continue
            idate = imaplib.Internaldate2tuple(meta)
            arrived = time.mktime(idate) if idate else now
            msg = email.message_from_bytes(raw, policy=email.policy.compat32)
            mid = str(msg.get("Message-ID") or "").strip()
            if not (mid and mid in known):
                store.add(raw, uv, uid, arrived)
                store.add_bounces(bounce_lines(msg, str(uid), arrived))
                got += 1
            last = uid
        st.update(last_uid=last)
    finally:
        try:
            m.logout()
        except (imaplib.IMAP4.error, OSError):
            pass
    pruned = store.prune(keep, now)
    st.update(last_ok=datetime.fromtimestamp(now, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
              fetched=got, pruned=pruned, skipped_too_large=skipped[-20:], error="")
    store.save_state(st)
    return st


def read_password() -> str:
    d = os.environ.get("CREDENTIALS_DIRECTORY")
    if not d:
        raise SystemExit("ocw-mail-fetch fetch: no credential (run it through ocw-mail-fetch.service)")
    pw = (Path(d) / "imap-password").read_text(encoding="utf-8").rstrip("\n")
    if not pw:
        raise SystemExit("ocw-mail-fetch fetch: the IMAP password is empty")
    return pw


def main(argv=None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    env = load_env(os.environ.get("OCW_MAIL_IMAP_ENV") or ENV_FILE)
    store = Store(Path(env.get("OCW_MAIL_DIR") or "/srv/ocw/mail"))
    cmd = argv[0] if argv else ""
    if cmd == "fetch":
        try:
            st = fetch(env, read_password(), store)
        except (imaplib.IMAP4.error, OSError, RuntimeError, ssl.SSLError) as e:
            st = store.state()
            # The error class and a masked text only (never the password).
            st["error"] = mask_text("%s: %s" % (type(e).__name__, e))[:300]
            st["last_error"] = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
            try:
                store.save_state(st)
            except OSError:
                pass
            print("ocw-mail-fetch: %s" % st["error"], file=sys.stderr)
            return 1
        print("ocw-mail-fetch: %d new, %d pruned" % (st.get("fetched", 0), st.get("pruned", 0)))
        return 0
    if cmd == "list":
        last = 20
        if len(argv) >= 3 and argv[1] == "--last":
            if not argv[2].isdigit() or not 1 <= int(argv[2]) <= 1000:
                print("--last: a number 1 – 1000", file=sys.stderr)
                return 2
            last = int(argv[2])
        st = store.state()
        print("mailbox %s – last fetch %s%s" % (mask_address(env.get("OCW_IMAP_USER", "")), st.get("last_ok") or "never",
                                               ("; last error %s: %s" % (st.get("last_error"), st["error"]))
                                               if st.get("error") else ""))
        rows = store.listing(last)
        if not rows:
            print("(no messages here)")
        for mid, arrived, sender, subject, bounce in rows:
            print("%-8s %s  %-28s %s%s" % (mid, time.strftime("%Y-%m-%d %H:%M", time.gmtime(arrived)), sender,
                                           "[bounce] " if bounce else "", subject))
        return 0
    if cmd == "show" and len(argv) == 2:
        if not argv[1].isdigit():
            print("show: the ID is a number from `list`", file=sys.stderr)
            return 2
        p = store.find(argv[1])
        if p is None:
            print("show: no message %s here" % argv[1], file=sys.stderr)
            return 1
        msg = email.message_from_bytes(p.read_bytes(), policy=email.policy.compat32)
        print("Date:    %s" % decode(msg.get("Date")))
        print("From:    %s" % mask_text(decode(msg.get("From"))))
        print("Subject: %s" % mask_text(decode(msg.get("Subject"))))
        print()
        print(plain_body(msg))
        return 0
    print(__doc__.split("\n\n")[1], file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
