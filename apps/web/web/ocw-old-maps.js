// Links to the published per-region grids of before (spec 4.7.5 *The earth
// is the only published map*): `?world=https://…/worlds/grid/<version>/
// root.json#ZONE&…` without a server – a bookmark, a shared page. The page
// opens the same place on the site's earth where the link says it (`at=`,
// `pick=`), the earth lists its route – by its name or, as the start lists
// write it, its slug – or, for a free ride that names no start, has the
// region the grid became. Else it says that the map is gone and links the
// earth, whose menu has the globe; an earth that does not answer is said as
// that, never as a map that is gone.
// The page's copy of ocw_worldstore::retired. A page that joins a server
// never comes here: the server says what it rides, and where that is.
//
//   ocwOldMaps.isPublishedGrid(url)          → boolean
//   ocwOldMaps.open(query, base, getJson)    → Promise<{query} | {gone: true, globe} | {unreachable: true}>
//                                              (globe: a query that opens the earth, "": it has none)
(function (root) {
  "use strict";
  const HEADING = "This map is no longer available";
  const NOTE = "Choose the place on the globe.";
  const HOW = "Open the map, then choose the place on the globe: Menu, World, Where to ride.";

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

  const regionsOf = (earth) => earth && earth.signed && Array.isArray(earth.signed.regions)
    ? earth.signed.regions.filter((r) => r && typeof r === "object") : [];
  const routesOf = (region) => (Array.isArray(region.routes) ? region.routes : [])
    .filter((t) => t && typeof t.name === "string" && Array.isArray(t.start) && place(t.start[0], t.start[1]));
  const startOf = (t) => [t.start[0], t.start[1]];

  // The region the grid `version` was merged as: of that very version, else
  // the only one whose version begins alike ("andorra-…").
  function regionOf(earth, version) {
    const regions = regionsOf(earth);
    const first = (v) => String(v || "").split("-")[0].toLowerCase();
    const alike = regions.filter((r) => first(version) && first(r.version) === first(version));
    return regions.find((r) => version && r.version === version) || (alike.length === 1 ? alike[0] : null);
  }

  // The route a link names, in the grid's own region first.
  function findRoute(earth, version, wanted) {
    const w = wanted.trim().toLowerCase();
    const own = regionOf(earth, version);
    const all = (own ? [own] : []).concat(regionsOf(earth)).flatMap(routesOf);
    return all.find((t) => t.name.toLowerCase() === w) || all.find((t) => String(t.slug || "").toLowerCase() === w) || null;
  }

  // Regions without a listed route: their featured place
  // (ocw_client::menu::places::featured; a test keeps the two equal).
  const FEATURED = {"black-forest-north": [48.7606, 8.2398]};

  function regionStart(region) {
    if (!region) return null;
    const routes = routesOf(region);
    return routes.length ? startOf(routes[0]) : FEATURED[region.name] || null;
  }

  // The earth's address below `grid`'s site, at `at`.
  const spec = (earth, at) => earth + "#" + at[0].toFixed(6) + "," + at[1].toFixed(6);

  async function open(query, base, getJson) {
    const old = new URL(query.get("world"), base);
    const [site, below] = old.href.split("/worlds/grid/");
    const version = below.split(/[/?#]/)[0];
    const url = site + "/worlds/earth/root.json";
    const translated = (at, route) => {
      const q = new URLSearchParams(query);
      for (const k of ["near", "at", "pick", "farview"]) q.delete(k);
      q.set("world", spec(url, at));
      // By its name: the app knows a route by that in every language.
      if (route) q.set("route", route);
      return q;
    };
    const said = parsePlace(query.get("at")) || parsePlace(query.get("pick"));
    if (said) return {query: translated(said)};
    let earth;
    try {
      earth = await getJson(url);
    } catch (e) {
      // (A site without an earth answers 404.)
      return e && e.status === 404 ? {gone: true, globe: ""} : {unreachable: true};
    }
    const route = query.get("route");
    if (route) {
      const found = findRoute(earth, version, route);
      if (found) return {query: translated(startOf(found), found.name)};
    } else if (!query.has("near")) {
      // (`near=` is a place in the grid's own metres: not known any more.)
      const at = regionStart(regionOf(earth, version));
      if (at) return {query: translated(at)};
    }
    const any = regionStart(regionOf(earth, version)) || regionsOf(earth).map(regionStart).find(Boolean);
    if (!any) return {gone: true, globe: ""};
    const q = translated(any);
    q.delete("route");
    q.set("free", "1");
    return {gone: true, globe: "?" + q.toString()};
  }

  const api = {isPublishedGrid, open, HEADING, NOTE, HOW, FEATURED};
  root.ocwOldMaps = api;
  if (typeof module !== "undefined" && module.exports) module.exports = api;
})(typeof window !== "undefined" ? window : globalThis);
