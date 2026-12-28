// Waiting for a hosted ride's room (spec 6.2 *Waiting for a ride's room*;
// R2 – R5 of 2026-12-16): the page's copy of ocw_client::room_wait (Rust).
//
// The page joins a ride's room before the app's module starts (index.html,
// joinTogether): the join info's WebTransport address and certificate go
// into the address the app reads. A room that is not open yet answers 404,
// so the waiting happens there too, before any module is fetched – loading
// the 20+ MB app only to show a countdown, maybe for an hour, would cost
// every waiting rider the download and the memory up front. So this file
// mirrors the Rust state machine rule for rule; the two are held equal by
// the shared cases (crates/ocw-client/src/room_wait_cases.json: the Rust
// test and scripts/test_web_scripts.py with Node run the same inputs to the
// same cards and poll delays). The start room's cards of
// planned rides (3.2.8 stage 8) use the Rust one.
//
//   ocwRoomWait.fromHttp(status, body, room)   → reply
//   ocwRoomWait.networkError(text)             → reply (cannot be reached)
//   ocwRoomWait.clockOffset(serverNow, sent, received) → ms (server − client)
//   ocwRoomWait.phase(reply, serverNow)
//   ocwRoomWait.pollDelay(reply, serverNow, jitter)    → ms or null
//   ocwRoomWait.card(reply, serverNow, tz)     → {phase, heading, about, big,
//                                                 small, waiting, note, links}
//   ocwRoomWait.pollUrl(joinInfo, room, token), token(), validToken(t)
(function (root) {
  "use strict";
  const LIVE_BEFORE_MS = 3600000;
  const POLL_MS = 30000;
  const FAST_WINDOW_MS = 60000;
  const FAST_POLL_MS = 1500;
  const FAST_JITTER_MS = 1000;
  const FAST_SPREAD_MS = 5000;
  const LATE_FAST_MS = 120000;
  const LATE_POLL_MS = 10000;
  const FAR_JITTER_MS = 30000;
  const TEXT_MAX = 80;
  const TOKEN_MAX = 32;
  const STATES = ["planned", "ended", "cancelled", "failed", "unknown"];

  // Rust's char::is_control: the C0 and C1 controls and DEL.
  const isControl = (ch) => { const c = ch.codePointAt(0); return c < 0x20 || (c >= 0x7f && c <= 0x9f); };
  const isSpace = (ch) => /\s/u.test(ch) && ch !== "﻿";
  const trimChars = (a) => {
    let i = 0, j = a.length;
    while (i < j && isSpace(a[i])) i++;
    while (j > i && isSpace(a[j - 1])) j--;
    return a.slice(i, j);
  };
  function clean(s, max) {
    if (typeof s !== "string") return null;
    const kept = trimChars(Array.from(s).filter((ch) => !isControl(ch)));
    if (!kept.length) return null;
    if (kept.length > max) return trimChars(kept.slice(0, max - 1)).join("") + "…";
    return kept.join("");
  }
  function link(s) {
    if (typeof s !== "string") return null;
    const okChars = !Array.from(s).some((ch) => isSpace(ch) || isControl(ch) || "\"'<>\\`".includes(ch));
    const okStart = (s.startsWith("https://") && s.length > 8) || (s.startsWith("/") && !s.startsWith("//"));
    // Rust's len() is in bytes.
    return okChars && okStart && new TextEncoder().encode(s).length <= 2048 ? s : null;
  }
  const isNum = (x) => typeof x === "number" && Number.isFinite(x);
  const int = (v, k) => isNum(v[k]) && Math.abs(v[k]) < 1e15 ? roundHalfAway(v[k]) : null;
  const num = (v, k) => isNum(v[k]) && v[k] >= 0 && v[k] < 1e7 ? v[k] : null;
  const text = (v, k) => typeof v[k] === "string" ? clean(v[k], TEXT_MAX) : null;
  // f64::round: halves away from zero.
  const roundHalfAway = (x) => (x < 0 ? -Math.round(-x) : Math.round(x)) + 0;

  function fromJson(v, room) {
    if (!v || typeof v !== "object" || Array.isArray(v) || !STATES.includes(v.state)) return null;
    const waiting = int(v, "waiting");
    return {
      room, state: v.state, legacy: false,
      now: int(v, "now"), opens_at: int(v, "opens_at"), starts_at: int(v, "starts_at"),
      ends_at: int(v, "ends_at"), ended_at: int(v, "ended_at"),
      title: text(v, "title"), world: text(v, "world"), route: text(v, "route"),
      km: num(v, "km"), climb_m: num(v, "climb_m"), kind: text(v, "kind"),
      reason: clean(typeof v.reason === "string" ? v.reason : "", 200),
      results: link(v.results), calendar: link(v.calendar), page: link(v.page),
      waiting: waiting !== null && waiting >= 0 && waiting < 1000000 ? waiting : null,
    };
  }

  function fromHttp(status, body, room) {
    if (status >= 200 && status < 300) return {kind: "open"};
    if (status >= 500 || status < 400) return {kind: "unreachable", why: `HTTP ${status}`};
    let v = null;
    try { v = JSON.parse(body); } catch (e) { v = null; }
    const answer = fromJson(v, room) || {room, state: "unknown", legacy: true, waiting: null};
    return {kind: "room", answer};
  }
  const networkError = (e) => ({kind: "unreachable", why: clean(String(e || ""), 200) || "no answer"});

  // server = client + offset; the server's `now` is taken as the middle of
  // the request.
  const clockOffset = (serverNow, sent, received) =>
    serverNow === null || serverNow === undefined ? 0 : serverNow - (sent + Math.trunc(Math.max(0, received - sent) / 2));

  function phase(reply, now) {
    if (reply.kind === "open") return "joining";
    if (reply.kind === "unreachable") return "unreachable";
    const a = reply.answer;
    if (a.state === "planned") return a.opens_at !== null && now < a.opens_at - LIVE_BEFORE_MS ? "far" : "live";
    return a.state;
  }
  const waits = (p) => p === "far" || p === "live";

  function pollDelay(reply, now, jitter) {
    const j = isNum(jitter) ? Math.min(1, Math.max(0, jitter)) : 0.5;
    if (reply.kind !== "room" || reply.answer.state !== "planned") return null;
    const a = reply.answer;
    const around = (ms) => ms * (0.9 + 0.2 * j);
    let d;
    if (a.opens_at === null) d = around(POLL_MS);
    else {
      const rem = a.opens_at - now;
      if (rem > LIVE_BEFORE_MS) d = (rem - LIVE_BEFORE_MS) + j * FAR_JITTER_MS;
      else if (rem > FAST_WINDOW_MS) d = Math.max(Math.min(around(POLL_MS), rem - FAST_WINDOW_MS + j * FAST_SPREAD_MS), 1000);
      else if (rem > -LATE_FAST_MS) d = FAST_POLL_MS + j * FAST_JITTER_MS;
      else d = around(LATE_POLL_MS);
    }
    return Math.max(0, roundHalfAway(d));
  }

  const pad2 = (n) => String(n).padStart(2, "0");
  function countdown(ms) {
    const s = Math.floor((Math.max(0, ms) + 999) / 1000);
    const h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60, r = s % 60;
    return h > 0 ? `${h}:${pad2(m)}:${pad2(r)}` : `${m}:${pad2(r)}`;
  }
  const WEEKDAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
  const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September",
    "October", "November", "December"];
  const divE = (a, b) => Math.floor(a / b);
  const modE = (a, b) => ((a % b) + b) % b;
  function local(ms, tzMin) {
    const t = divE(ms, 60000) + tzMin;
    const day = divE(t, 1440), min = modE(t, 1440);
    const z = day + 719468;
    const era = divE(z, 146097);
    const doe = z - era * 146097;
    const yoe = Math.trunc((doe - Math.trunc(doe / 1460) + Math.trunc(doe / 36524) - Math.trunc(doe / 146096)) / 365);
    const doy = doe - (365 * yoe + Math.trunc(yoe / 4) - Math.trunc(yoe / 100));
    const mp = Math.trunc((5 * doy + 2) / 153);
    const mday = doy - Math.trunc((153 * mp + 2) / 5) + 1;
    const month = mp < 10 ? mp + 3 : mp - 9;
    const year = yoe + era * 400 + (month <= 2 ? 1 : 0);
    return {day, year, month, mday, weekday: modE(day + 3, 7), hour: Math.floor(min / 60), minute: min % 60};
  }
  const hhmm = (l) => `${pad2(l.hour)}:${pad2(l.minute)}`;
  const date = (l, now) => `${WEEKDAYS[l.weekday % 7]} ${l.mday} ${MONTHS[(l.month + 11) % 12]}` + (l.year === now.year ? "" : ` ${l.year}`);
  function when(l, now) {
    const d = l.day - now.day;
    if (d === 0) return `today at ${hhmm(l)}`;
    if (d === 1) return `tomorrow at ${hhmm(l)}`;
    if (d === -1) return `yesterday at ${hhmm(l)}`;
    return `on ${date(l, now)} at ${hhmm(l)}`;
  }
  // The server's kinds (group, race, tt) in words; another as given.
  const KINDS = {group: "Group ride", race: "Race", tt: "Time trial"};
  function kindLabel(k) {
    if (Object.prototype.hasOwnProperty.call(KINDS, k)) return KINDS[k];
    const c = Array.from(k);
    return c.length ? (/[a-z]/.test(c[0]) ? c[0].toUpperCase() : c[0]) + c.slice(1).join("") : "";
  }
  function about(a) {
    const parts = [];
    if (a.kind) parts.push(kindLabel(a.kind));
    if (a.world) parts.push(a.world);
    if (a.route) parts.push(a.route);
    if (a.km !== null && a.km !== undefined) {
      const tenths = roundHalfAway(a.km * 10);
      parts.push(tenths >= 100 || tenths % 10 === 0 ? `${Math.trunc((tenths + 5) / 10)} km` : `${Math.trunc(tenths / 10)}.${tenths % 10} km`);
    }
    if (a.climb_m !== null && a.climb_m !== undefined) parts.push(`${roundHalfAway(a.climb_m)} m climb`);
    return parts.join(" · ");
  }
  const waitingText = (n) => n === 1 ? "1 rider waiting" : n > 1 ? `${n} riders waiting` : "";
  const name = (a) => a.title || clean(a.room, TEXT_MAX) || "this ride";
  const l = (label, url) => ({label, url});

  // tz: (ms) → the zone's offset in minutes east of UTC at that instant.
  function card(reply, now, tz) {
    const ph = phase(reply, now);
    const at = (ms) => local(ms, tz(ms));
    const today = at(now);
    const c = {phase: ph, heading: "", about: "", big: "", small: "", waiting: "", note: "", links: []};
    const rides = l("Rides", "./");
    if (reply.kind === "open") { c.heading = "The room is open – joining …"; return c; }
    if (reply.kind === "unreachable") {
      c.heading = "The public server cannot be reached right now.";
      c.note = reply.why;
      c.links = [l("Try again", ""), l("Rides (riding alone works without it)", "./")];
      return c;
    }
    const a = reply.answer, nm = name(a);
    if (ph === "far") {
      c.heading = nm; c.about = about(a);
      const o = at(a.opens_at);
      c.big = `Room opens ${when(o, today)}`;
      if (a.starts_at !== null) { const s = at(a.starts_at); c.small = s.day === o.day ? `Start ${hhmm(s)}` : `Start ${when(s, today)}`; }
      const live = at(a.opens_at - LIVE_BEFORE_MS);
      c.note = `The countdown starts an hour before the room opens (${live.day === today.day ? hhmm(live) : when(live, today)}); `
        + "this page then joins the ride by itself when the room opens. Keep it open, or come back then.";
      if (a.calendar) c.links.push(l("Add to calendar", a.calendar));
      if (a.page) c.links.push(l("The ride's page (e-mail reminder)", a.page));
      c.links.push(rides);
    } else if (ph === "live") {
      c.heading = nm; c.about = about(a);
      const o = a.opens_at;
      c.big = o === null ? "The room is not open yet" : o > now ? `Room opens in ${countdown(o - now)}` : "Room opening …";
      if (a.starts_at !== null) {
        const s = a.starts_at;
        c.small = s > now ? `Start ${hhmm(at(s))} · in ${countdown(s - now)}` : `Start ${hhmm(at(s))} · started`;
      }
      c.waiting = waitingText(a.waiting);
      c.note = "This page joins the ride by itself when the room opens – keep it open.";
      c.links = [l("Cancel", "#cancel"), rides];
    } else if (ph === "ended") {
      const e = a.ended_at !== null ? a.ended_at : a.ends_at;
      if (e !== null) { const le = at(e); c.heading = le.day === today.day ? `${nm} ended at ${hhmm(le)}` : `${nm} ended ${when(le, today)}`; }
      else c.heading = `${nm} has ended`;
      c.about = about(a);
      if (a.results) c.links.push(l("Results", a.results));
      c.links.push(rides);
    } else if (ph === "cancelled") {
      c.heading = `${nm} was cancelled`; c.about = about(a); c.note = a.reason || "";
      if (a.page) c.links.push(l("The ride's page", a.page));
      c.links.push(rides);
    } else if (ph === "failed") {
      c.heading = a.reason ? `${nm} did not open: ${a.reason}` : `${nm} did not open`; c.about = about(a);
      if (a.page) c.links.push(l("The ride's page", a.page));
      c.links.push(rides);
    } else if (ph === "unknown") {
      const room = clean(a.room, TEXT_MAX) || "";
      if (a.legacy) { c.heading = `The ride “${room}” is not open on the server (any more).`; c.links = [l("Try again", ""), rides]; }
      else { c.heading = `There is no ride “${room}”`; c.note = "Check the link, or pick a ride from the list."; c.links = [rides]; }
    }
    return c;
  }

  const validToken = (t) => typeof t === "string" && t.length >= 1 && t.length <= TOKEN_MAX && /^[A-Za-z0-9_-]+$/.test(t);
  function token() {
    const b = new Uint8Array(16);
    (root.crypto || globalThis.crypto).getRandomValues(b);
    return Array.from(b, (x) => "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"[x & 63]).join("");
  }
  function pollUrl(joinInfo, room, tok) {
    if (!room || room === "main") return joinInfo;
    let u = joinInfo + (joinInfo.includes("?") ? "&" : "?") + "room=" + encodeURIComponent(room);
    if (validToken(tok)) u += "&wait=" + tok;
    return u;
  }

  // Lean form of a reply for the cases (the Rust test's JSON).
  const api = {kindLabel, fromHttp, networkError, clockOffset, phase, waits, pollDelay, card, countdown, local, about, clean, link,
    pollUrl, token, validToken, LIVE_BEFORE_MS};
  root.ocwRoomWait = api;
  if (typeof module !== "undefined" && module.exports) module.exports = api;
})(typeof window !== "undefined" ? window : globalThis);
