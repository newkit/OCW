"""netcup's DNS API for the deploy server's mail records (spec 9.2 Q2, 11.6;
`scripts/deploy-server.sh mail-dns`). Runs on the coordinator with the keys
of config/secrets.toml [netcup] – the legacy CCP API (API key, API password,
customer number), the one that manages domains on netcup's classic DNS
(the same keys acme.sh's dns_netcup uses on the server for the certificates).

The rules: the zone is read first and saved as a backup (never printed –
it holds addresses); only the wanted TXT records are added or updated, by
host; **nothing is ever deleted**, no other record is touched, and a host
with two candidate records is refused rather than guessed. The planning is
pure (`plan_changes`) and unit-tested; the client takes a transport, so the
tests run without network.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import time
import urllib.request
from pathlib import Path

ENDPOINT = "https://ccp.netcup.net/run/webservice/servers/endpoint.php?JSON"
PUBLIC_RESOLVERS = ("1.1.1.1", "9.9.9.9")


class NetcupError(RuntimeError):
    pass


# --------------------------------------------------------------------------
# The records (pure)
# --------------------------------------------------------------------------


def rel_host(name: str, zone: str) -> str:
    """ocw.newk.it in newk.it → "ocw"; the zone itself → "@"."""
    name, zone = name.rstrip(".").lower(), zone.rstrip(".").lower()
    if name == zone:
        return "@"
    if not name.endswith("." + zone):
        raise ValueError("%s is not in the zone %s" % (name, zone))
    return name[: -len(zone) - 1]


def fqdn(host: str, zone: str) -> str:
    return zone if host == "@" else "%s.%s" % (host, zone)


DMARC = "v=DMARC1; p=quarantine; adkim=s; aspf=s; pct=100"


def mail_records(domain: str, zone: str, selector: str, dkim_value: str) -> list:
    """The three TXT records for sending as `domain` (dicts: host relative
    to the zone, value, and `match`, the prefix that marks an existing
    record of the same kind at that host).

    - SPF at the domain: `a:DOMAIN` follows the domain's A record, so it
      stays right when the address changes; `-all` refuses everything else.
    - DKIM at SELECTOR._domainkey.DOMAIN: the public key made on the server.
    - DMARC at _dmarc.DOMAIN: quarantine what fails, strict alignment of
      DKIM and SPF; no rua= (aggregate reports need a mailbox chosen for them;
      the sender domain itself receives nothing).
    """
    if not re.fullmatch(r"v=DKIM1;.*p=[A-Za-z0-9+/=]{200,}", dkim_value.strip()):
        raise ValueError("the DKIM record does not look like a public key record")
    h = rel_host(domain, zone)
    sub = lambda p: p if h == "@" else "%s.%s" % (p, h)  # noqa: E731
    return [
        {"host": h, "value": "v=spf1 a:%s -all" % domain, "match": "v=spf1"},
        {"host": sub("%s._domainkey" % selector), "value": dkim_value.strip(), "match": "v=DKIM1"},
        {"host": sub("_dmarc"), "value": DMARC, "match": "v=DMARC1"},
    ]


def norm_txt(v: str) -> str:
    """A TXT value as netcup or dig shows it → the plain text: the quoted
    pieces joined ("a" "b" → ab), else the text without outer quotes."""
    v = (v or "").strip()
    parts = re.findall(r'"((?:[^"\\]|\\.)*)"', v)
    if parts and re.fullmatch(r'(\s*"(?:[^"\\]|\\.)*"\s*)+', v):
        return "".join(parts).replace('\\"', '"')
    return v


def plan_changes(existing: list, wanted: list) -> list:
    """(action, wanted, record) for each wanted record: "ok" (there as it
    should be), "update" (the one record of its kind at that host, with a
    different value: its id kept) or "add". A host with two records of the
    kind is an error (never guessed). Only TXT records at the wanted hosts
    are ever looked at; nothing is deleted."""
    out = []
    for w in wanted:
        same = [r for r in existing if str(r.get("type", "")).upper() == "TXT"
                and str(r.get("hostname", "")).lower() == w["host"].lower()
                and norm_txt(r.get("destination", "")).startswith(w["match"])]
        if len(same) > 1:
            raise NetcupError("%d %s records at %s: fix that by hand first (nothing changed)"
                              % (len(same), w["match"], w["host"]))
        if not same:
            out.append(("add", w, None))
        elif norm_txt(same[0].get("destination", "")) == w["value"]:
            out.append(("ok", w, same[0]))
        else:
            out.append(("update", w, same[0]))
    return out


def update_set(changes: list) -> list:
    """The dnsrecords for updateDnsRecords: only the adds and updates, all
    TXT, never deleterecord – checked again here."""
    recs = []
    for action, w, r in changes:
        if action == "add":
            recs.append({"hostname": w["host"], "type": "TXT", "priority": "", "destination": w["value"],
                         "deleterecord": False})
        elif action == "update":
            recs.append({"id": str(r["id"]), "hostname": r["hostname"], "type": "TXT",
                         "priority": str(r.get("priority") or ""), "destination": w["value"], "deleterecord": False})
    for x in recs:
        assert x["type"] == "TXT" and x["deleterecord"] is False
    return recs


# --------------------------------------------------------------------------
# The CCP API client
# --------------------------------------------------------------------------


def http_post(url: str, body: dict, timeout: float = 30) -> dict:
    req = urllib.request.Request(url, data=json.dumps(body).encode(), method="POST",
                                 headers={"Content-Type": "application/json", "User-Agent": "ocw-deploy"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read().decode("utf-8"))


class Client:
    """netcup's CCP API (JSON): login, infoDnsZone, infoDnsRecords,
    updateDnsRecords, logout. Errors name the action and netcup's short
    message – never a key."""

    def __init__(self, customer: str, key: str, password: str, post=http_post, url: str = ENDPOINT):
        if not (customer and key and password):
            raise NetcupError("config/secrets.toml [netcup] needs customer_number, api_key and api_password "
                              "(the legacy CCP API; config/secrets.example.toml)")
        self.customer, self.key, self.password = customer, key, password
        self.post, self.url, self.session = post, url, None

    def call(self, action: str, **param) -> dict:
        p = {"customernumber": self.customer, "apikey": self.key}
        if action == "login":
            p["apipassword"] = self.password
        else:
            p["apisessionid"] = self.session
        p.update(param)
        r = self.post(self.url, {"action": action, "param": p})
        if r.get("status") != "success":
            raise NetcupError("netcup %s: %s (%s)" % (action, r.get("shortmessage") or "failed", r.get("statuscode")))
        return r.get("responsedata") or {}

    def __enter__(self):
        self.session = self.call("login")["apisessionid"]
        return self

    def __exit__(self, *exc):
        try:
            self.call("logout")
        except Exception:  # noqa: BLE001  (logging out is best effort)
            pass
        self.session = None

    def zone(self, domain: str) -> dict:
        return self.call("infoDnsZone", domainname=domain)

    def records(self, domain: str) -> list:
        return list(self.call("infoDnsRecords", domainname=domain).get("dnsrecords") or [])

    def update(self, domain: str, recs: list) -> list:
        return list(self.call("updateDnsRecords", domainname=domain,
                              dnsrecordset={"dnsrecords": recs}).get("dnsrecords") or [])


def backup(zone: str, info: dict, records: list, folder: Path) -> Path:
    """The zone as read, to FOLDER/ZONE-TIME.json (0600 in a 0700 folder)."""
    folder.mkdir(parents=True, exist_ok=True)
    os.chmod(folder, 0o700)
    stamp, n = time.strftime("%Y%m%dT%H%M%S"), 0
    while True:  # two runs in one second: a second file, never an overwrite
        p = folder / ("%s-%s%s.json" % (zone, stamp, "-%d" % n if n else ""))
        try:
            fd = os.open(p, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            break
        except FileExistsError:
            n += 1
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        json.dump({"zone": zone, "saved": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "info": info, "records": records}, f,
                  indent=1, sort_keys=True)
    return p


# --------------------------------------------------------------------------
# Checks with dig
# --------------------------------------------------------------------------


def dig_txt(name: str, server: str, run=subprocess.run) -> list:
    """The TXT values of NAME at SERVER (each with its pieces joined)."""
    r = run(["dig", "+short", "+time=3", "+tries=2", "TXT", name, "@" + server], capture_output=True, text=True)
    return [norm_txt(line) for line in r.stdout.splitlines() if line.strip() and not line.startswith(";")]


def nameservers(zone: str, run=subprocess.run) -> list:
    """The zone's authoritative name servers, asked of public resolvers (the
    local resolver may answer for the zone itself, e.g. a router's LAN DNS)."""
    for res in PUBLIC_RESOLVERS:
        r = run(["dig", "+short", "+time=3", "+tries=2", "NS", zone, "@" + res], capture_output=True, text=True)
        ns = sorted(x.rstrip(".") for x in r.stdout.split() if re.fullmatch(r"[A-Za-z0-9.-]+\.?", x))
        if ns:
            return ns
    return []


def verify(zone: str, wanted: list, run=subprocess.run) -> dict:
    """{server: {host: True/False}} for every authoritative server and the
    public resolvers (a resolver may still have the old answer cached)."""
    out = {}
    for server in nameservers(zone, run) + list(PUBLIC_RESOLVERS):
        out[server] = {w["host"]: w["value"] in dig_txt(fqdn(w["host"], zone), server, run) for w in wanted}
    return out
