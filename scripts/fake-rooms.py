#!/usr/bin/env python3
"""A made-up public server's list of open rooms for picture runs (spec 3.2.8
stage 5), on this computer only: http://127.0.0.1:PORT/STATE/join.json with
STATE one of the keys below; `slow` never answers in time, `once` answers
one time (`normal`) and then with an error, `odd` says of each of its rooms
that it has ended, by a title nobody can read.

  fake-rooms.py PORT
"""
import http.server
import json
import sys
import time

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


def rooms(state):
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
        if state == "slow":
            time.sleep(60)
        if state == "once" and state in asked:
            return self.send_error(503)
        asked.add(state)
        gone = state == "odd" and "room=" in self.path
        ended = {"state": "ended", "title": ODD[3] + " " + ODD[1]}
        body = json.dumps(ended if gone else answer(state)).encode()
        self.send_response(404 if gone else 200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass


http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
