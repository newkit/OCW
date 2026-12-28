#!/usr/bin/env python3
"""A made-up public server's list of open rooms for picture runs (spec 3.2.8
stage 5), on this computer only: http://127.0.0.1:PORT/STATE/join.json with
STATE one of the keys below; `slow` never answers in time, `once` answers
one time (`normal`) and then with an error, `odd` says of each of its rooms
that it has ended, by a title nobody can read.

Its planned rides (stage 7) are at STATE/id/rides.json: `planned` has some,
the first one's room open, the times counted from now; `empty` has none, `planned-once` answers the
first question only, `planned-moved` moves a ride by three hours once its
calendar file was taken, `planned-full` has a full room, the other states are servers without a calendar. Their calendar files are at
STATE/id/rides/N.ics, and join.json?room=ride-N says when a room opens
(as the real server, for rides within seven days).

`wait-WHAT-T` (stage 8) has one ride somebody waits for; T is a moment in
Unix seconds. WHAT `open` and `full`: its room opens at T. `moved`,
`cancelled`, `failed`, `ended`, `gone` and `offline`: it would open five
minutes after T, and at T that happens to it. `late`: it should
have opened at T and never does. `then`: it opens at T and is moved 25
seconds later, `off`: it opens at T and is cancelled then. Two others wait too. With
UPSTREAM (the join info of a real server on this computer that has the room
ride-51) an `open` one can be joined.

  fake-rooms.py PORT [UPSTREAM]
"""
import http.server
import json
import sys
import time
import urllib.error
import urllib.request

PLACES = [("Vaduz", 47.141, 9.521), ("Freiburg", 47.995, 7.850),
          ("Andorra la Vella", 42.508, 1.522), ("Puerto de la Cruz", 28.414, -16.549)]


def room(i, title, riders, full=False):
    name, lat, lon = PLACES[i % len(PLACES)]
    return {"id": f"room{i}", "title": title, "state": "open", "riders": riders,
            "full": full, "any_start": True, "earth_version": "2026.12.21.1", "start": {"lat": lat, "lon": lon, "name": name}}


NAMES = ["Tuesday ride", "Morning spin", "Climbers' hour", "Sunday social", "Lunch loop",
         "Easy legs", "Hill repeats", "Coffee ride", "Night owls", "Tempo train",
         "Valley cruise", "Lake tour", "Two passes"]
ODD = ["The longest name anybody ever gave to a Sunday morning group ride", "東京サイクリング",
       "\u202eevil\u202c\n\tride", "Zalgo\u0335\u0321\u0300\u0301 loop", "Grüße aus Łódź 🚴"]


# A planned ride: days from today and its local time (None: in ten minutes),
# name, world, route, km, climb, kind.
PLANNED = [(0, None, "Lunch loop", "Liechtenstein", "Vaduz - Malbun", 13.3, 1148, "group"),
           (1, 10, "Valley climbers", "Andorra", "Andorra la Vella - Coll d'Ordino", 21.6, 962, "group"),
           (1, 18, "Easy legs", "Liechtenstein", None, None, None, "group"),
           (4, 14, "New year's ride", "Black Forest north", "Freudenstadt - Kniebis", 31.2, 640, "group"),
           (8, 19, "Teide time trial", "Tenerife", "Puerto de la Cruz - Teide", 43.7, 2320, "tt"),
           (15, 9, "Two passes", "Andorra", "Pas de la Casa - Envalira", 18.4, 705, "race")]


WITH_RIDES = ("planned", "planned-once", "planned-moved", "planned-full")
filed = set()  # rides of `planned-moved` whose file was taken


def planned(state):
    if state == "empty":
        return []
    if state not in WITH_RIDES:
        return None
    out = []
    for i, (days, hour, title, world, route, km, climb, kind) in enumerate(PLANNED):
        t = time.localtime(time.time() + 600)
        at = time.mktime((t.tm_year, t.tm_mon, t.tm_mday + days, hour if hour else t.tm_hour,
                          0 if hour else t.tm_min // 5 * 5 + 5, 0, 0, 0, -1))
        if state == "planned-moved" and 41 + i in filed:
            at += 3 * 3600
        out.append({"id": 41 + i, "title": title, "starts_at": int(at), "world": world, "route": route,
                    "km": km, "climb_m": climb, "kind": kind,
                    "join": f"/ride/?together=1&room=ride-{41 + i}"})
    return out


def calendar_file(ride):
    stamp = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(ride["starts_at"]))
    return "\r\n".join(["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Made up//EN", "BEGIN:VEVENT",
                        f"UID:ride-{ride['id']}@127.0.0.1", f"DTSTAMP:{stamp}", f"DTSTART:{stamp}",
                        f"SUMMARY:{ride['title']}", "END:VEVENT", "END:VCALENDAR", ""])


def rooms(state):
    if state in WITH_RIDES:
        full = state == "planned-full"
        first = room(0, PLANNED[0][2], 40 if full else 3, full)
        first["id"] = "ride-41"
        return [first, room(1, NAMES[1], 1)]
    if state in ("normal", "once"):
        return [room(0, NAMES[0], 3), room(1, NAMES[1], 1), room(2, NAMES[2], 0)]
    if state == "many":
        return [room(i, n, max(0, 14 - 2 * i)) for i, n in enumerate(NAMES)]
    if state == "full":
        return [room(0, NAMES[0], 40, True), room(1, NAMES[1], 6), room(2, NAMES[2], 40, True)]
    if state == "empty":
        return [room(i, NAMES[i], 0) for i in range(3)]
    if state == "odd":
        return [room(i, n, 9 - i) for i, n in enumerate(ODD)]
    return []


WAIT_TITLE = "Evening spin"
tokens = set()  # those who wait


def waited(state):
    """WHAT, whether T has come, the ride of the list and when its room opens."""
    _, what, at = state.split("-")
    come = time.time() >= int(at)
    opens = int(at) if what in ("open", "full", "late") else int(at) + 300
    if what in ("then", "off"):
        opens = int(at)
        if what == "then" and time.time() >= opens + 25:
            opens += 2400
    if what == "moved" and come:
        opens += 1800
    return what, come, {"id": 51, "title": WAIT_TITLE, "starts_at": opens + 900, "world": "Liechtenstein",
                        "route": "Vaduz - Malbun", "km": 13.3, "climb_m": 1148, "kind": "group",
                        "join": "/ride/?together=1&room=ride-51"}, opens


def upstream(query):
    try:
        with urllib.request.urlopen(sys.argv[2] + query, timeout=5) as r:
            return r.status, json.load(r)
    except urllib.error.HTTPError as e:
        return e.code, {}
    except OSError:  # (not running)
        return 200, answer("normal")


def answer(state):
    info = {"webtransport": "https://127.0.0.1:9", "cert_hashes": ["ab" * 32],
            "any_start": True, "earth_version": "2026.12.21.1",
            "start": {"lat": 47.141, "lon": 9.521, "name": "Vaduz"},
            "rooms": rooms(state)}
    if state == "unknown":  # a server that does not say its riders
        info["any_start"] = False
        info["route"] = "Vaduz - Malbun"
    return info


asked = set()


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        state = self.path.strip("/").split("/")[0]
        if state.startswith("wait-"):
            return self.wait(state)
        if state == "slow":
            time.sleep(60)
        where = self.path.split("?")[0]
        key = where if state == "planned-once" else state
        if state.endswith("once") and key in asked:
            return self.send_error(503)
        asked.add(key)
        rides = planned(state)
        ride = next((r for r in rides or [] if f"ride-{r['id']}" in self.path or f"/{r['id']}.ics" in where), None)
        if "/id/" in where:
            if rides is None or (where.endswith(".ics") and not ride):
                return self.send_error(404)
            ics = where.endswith(".ics")
            if ics and state == "planned-moved":
                filed.add(ride["id"])
            return self.say(200, calendar_file(ride) if ics else json.dumps(rides),
                            "text/calendar" if ics else "application/json")
        # (As the real server: only of the rides of the next seven days.)
        soon = ride and ride["starts_at"] - time.time() <= 7 * 86400
        if ride and ride["id"] != 41 and not soon and "room=" in self.path:
            return self.send_error(404)
        if ride and ride["id"] != 41 and "room=" in self.path:
            at = ride["starts_at"] * 1000
            return self.say(404, json.dumps({"room": f"ride-{ride['id']}", "state": "planned",
                                             "now": int(time.time() * 1000), "opens_at": at - 900_000,
                                             "starts_at": at, "title": ride["title"]}))
        gone = state == "odd" and "room=" in self.path
        ended = {"state": "ended", "title": ODD[3] + " " + ODD[1]}
        self.say(404 if gone else 200, json.dumps(ended if gone else answer(state)))

    def wait(self, state):
        what, come, ride, opens = waited(state)
        shut = time.time() >= int(state.split("-")[2]) + 25
        path, _, query = self.path.partition("?")
        if what == "offline" and come:
            return self.send_error(503)
        if path.endswith("/id/rides.json"):
            return self.say(200, json.dumps([] if what == "gone" and come or what == "off" and shut else [ride]))
        if "/id/" in path:
            return self.say(200, calendar_file(ride), "text/calendar")
        is_open = come and (what in ("open", "full") or what in ("then", "off") and not shut)
        if "room=" not in query:
            info = answer("normal")
            if is_open:
                info["rooms"].insert(0, {**room(0, WAIT_TITLE, 40 if what == "full" else 3, what == "full"), "id": "ride-51"})
            return self.say(200, json.dumps(info))
        if is_open:
            status, info = upstream("?room=ride-51") if len(sys.argv) > 2 else (200, answer("normal"))
            return self.say(status, json.dumps({**info, "full": what == "full"}))
        said = {"room": "ride-51", "state": "planned", "now": int(time.time() * 1000), "opens_at": opens * 1000,
                "starts_at": ride["starts_at"] * 1000, "title": WAIT_TITLE}
        what = "cancelled" if what == "off" else what
        if come and what in ("cancelled", "failed", "ended"):
            said["state"] = what
            # (The real server's own sentences.)
            said["reason"] = {"cancelled": "This ride was cancelled by the organiser.",
                              "failed": "This ride's room did not open.",
                              "ended": "This ride is over \u2013 thank you for riding!"}[what]
        if come and what == "gone":
            said = {"room": "ride-51", "state": "unknown", "now": said["now"]}
        tokens.update(p[5:] for p in query.split("&") if p.startswith("wait="))
        said["waiting"] = 2 + len(tokens)
        return self.say(404, json.dumps(said))

    def say(self, status, text, kind="application/json"):
        body = text.encode()
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass


http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
