// Links to the published per-region grids of before (spec 4.7.5 *The earth
// is the only published map*): `?world=https://…/worlds/grid/<version>/
// root.json#ZONE&…` without a server – a bookmark, a shared page. The page
// opens the same place on the site's earth where the link says it (`at=`,
// `pick=`) or the earth lists its route; else it says that the map is gone.
// The page's copy of ocw_worldstore::retired. A page that joins a server
// never comes here: the server says what it rides, and where that is.
//
//   ocwOldMaps.isPublishedGrid(url)          → boolean
//   ocwOldMaps.open(query, base, getJson)    → Promise<{query} | {gone: true}>
(function (root) {
  "use strict";
  const HEADING = "This map is no longer available";
  const NOTE = "Choose the place on the globe.";

  const isLocal = (host) => host === "localhost" || host === "[::1]" || /^127\./.test(host);

  function isPublishedGrid(url) {
    try {
      const u = new URL(url);
      return u.protocol === "https:" && !isLocal(u.hostname) && u.pathname.includes("/worlds/grid/");
    } catch (e) { return false; }
  }

  function place(lat, lon) {
    return Number.isFinite(lat) && Number.isFinite(lon) && Math.abs(lat) <= 90 && Math.abs(lon) <= 180
      ? [lat, lon] : null;
  }

  function parsePlace(v) {
    const m = /^\s*(-?[\d.]+)\s*,\s*(-?[\d.]+)\s*$/.exec(v || "");
    return m ? place(Number(m[1]), Number(m[2])) : null;
  }

  // Where the route `name` starts on the earth (its root's `regions`).
  function routeStart(earth, name) {
    const regions = earth && earth.signed && Array.isArray(earth.signed.regions) ? earth.signed.regions : [];
    for (const r of regions) {
      for (const t of Array.isArray(r.routes) ? r.routes : []) {
        if (t && t.name === name && Array.isArray(t.start)) return place(t.start[0], t.start[1]);
      }
    }
    return null;
  }

  async function open(query, base, getJson) {
    const old = new URL(query.get("world"), base);
    const earth = old.href.split("/worlds/grid/")[0] + "/worlds/earth/root.json";
    const route = query.get("route");
    let at = parsePlace(query.get("at")) || parsePlace(query.get("pick"));
    if (!at && route) {
      try { at = routeStart(await getJson(earth), route); } catch (e) { /* offline: not known */ }
    }
    if (!at) return {gone: true};
    const q = new URLSearchParams(query);
    for (const k of ["near", "at", "pick", "farview"]) q.delete(k);
    q.set("world", earth + "#" + at[0].toFixed(6) + "," + at[1].toFixed(6));
    return {query: q};
  }

  const api = {isPublishedGrid, open, HEADING, NOTE};
  root.ocwOldMaps = api;
  if (typeof module !== "undefined" && module.exports) module.exports = api;
})(typeof window !== "undefined" ? window : globalThis);
