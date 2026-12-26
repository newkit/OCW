// The browser app's GPU choice and its watchdog (spec §14 Phase 10 B7,
// B8a; §3.5). Bevy is compiled for WebGPU or for WebGL 2, so the page loads
// one of two modules; this file decides which, and makes sure a WebGPU that
// fails never leaves a silent black screen.
//
//   ocwGpuChoice.facts(nav, win)        the browser facts the choice uses
//   ocwGpuChoice.choose({query, facts, gpu, webgl2, storage})
//                                       → {api, reason, forced, note}
//   ocwGpuChoice.recall / remember / forget (storage, …)
//                                       the remembered WebGPU failure
//   ocwGpuChoice.fallbackUrl(href, why) the same ride on WebGL 2
//   ocwGpuChoice.startPage(facts, remembered, hasGpu)
//                                       the start page's checkbox
//   ocwGpuChoice.uniform(rgba)          a sampled canvas of one colour
//   ocwGpuChoice.watch({...})           the WebGPU watchdog (below)
//   ocwLight                            the light version of phones and
//                                       tablets (its own part, at the end)
//   ocwGpuChoice.adapterRule(info, facts)
//                                       WebGL 2 by default for this GPU?
//                                       (Adreno / Quest: a reason, else null)
//   ocwGpuChoice.guardErrors(win, log)  WebGPU errors wgpu cannot take
//                                       (GPUInternalError) made into ones
//                                       it can, the failing pipeline named
//   ocwGpuChoice.firstVertex(gl)        a WebGL 2 context's provoking vertex
//                                       is the first (installed for every
//                                       canvas of the page, below)
//   ocwGpuChoice.simd(WebAssembly)      WebAssembly SIMD there? (Q10 (a):
//                                       both builds use it; the page says
//                                       "too old" without, TOO_OLD)
//
// The rules (in this order):
//   1. `?gpu=webgl2` / `?gpu=webgpu` choose (a test can force WebGPU);
//   2. a WebGPU failure remembered in this browser (localStorage, the same
//      user agent: an update of the browser tries WebGPU again) → WebGL 2;
//   3. Safari's WebGPU (WebKit: Safari on macOS, every browser on iOS and
//      iPadOS) → WebGL 2. Safari 26 ships WebGPU on by default, and the
//      WebGPU build gave an iPhone 15 on iOS 26 sound but no image
//      (2026-11-15); WebKit's WebGL 2 build draws (checked in WebKit);
//   4. an Adreno GPU (Qualcomm; the Meta Quest's browser) → WebGL 2: the
//      Quest 3 (Oculus Browser 158, Adreno 740, Dawn on Vulkan) failed one
//      PBR pipeline in the driver – CreateGraphicsPipelines returned
//      VK_ERROR_UNKNOWN after 53 good ones (2026-12-19); no shader of ours
//      is wrong, so there is nothing to change in them (`adapterRule`);
//   5. the light version (phones and tablets, `ocwLight`) → WebGL 2;
//   6. a WebGPU adapter → WebGPU; else WebGL 2; else neither.
//
// The watchdog (WebGPU only) reports a failure when the device is lost or
// reports an uncaptured error, `requestDevice` fails, the module does not
// start, Bevy's renderer reports an error (`window.ocwRenderFailed`, called
// by the app), no frame was drawn after 20 s of a visible page, or the
// canvas stays one colour once the ride shows. The page then remembers it
// and reloads the ride on WebGL 2 with a note – also when `gpu=webgpu`
// forced WebGPU (the Quest 3's log, 2026-12-19: the forced WebGPU failed
// in the ride and only showed the error); the note then says that the
// forced choice failed. A fallback page never falls back again.
(function (root) {
  "use strict";
  const KEY = "ocw.gpu.webgpu-failed";
  const FAILED_PARAM = "webgpu-failed";
  // The fallback of a WebGPU that `gpu=webgpu` forced (the note says so).
  const FORCED_PARAM = "webgpu-forced";

  // WebAssembly SIMD (spec 14 Phase 10, Q10 (a)): both modules are built
  // with `+simd128`, and a browser without SIMD cannot compile them – so
  // the page validates this tiny module first (a function that returns a
  // v128: i32.const 0, i8x16.splat, i8x16.popcnt; the test of
  // wasm-feature-detect) and tells such a browser it is too old instead of
  // a failed load. Safari 16.4, Chrome 91 and Firefox 89 have it.
  const SIMD_TEST = [0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 123, 3, 2, 1, 0,
    10, 10, 1, 8, 0, 65, 0, 253, 15, 253, 98, 11];
  const TOO_OLD = "This browser is too old for Open Cycling World – please update "
    + "(Safari 16.4 / Chrome 91 / Firefox 89 or newer).";

  function simd(wa) {
    try {
      return !!(wa && typeof wa.validate === "function" && wa.validate(new Uint8Array(SIMD_TEST)));
    } catch (e) {
      return false;
    }
  }

  // What the browser says about the device. `kind`: "phone", "tablet",
  // "headset" (the Meta Quest's browser) or "computer"; `phone`: a phone or
  // a tablet. A touch laptop is a computer, also folded into a tablet (its
  // system says so); an Android tablet that asks for desktop pages ("X11;
  // Linux") is found by its touch screen as the main pointer.
  function facts(nav, win) {
    nav = nav || {};
    win = win || {};
    const ua = String(nav.userAgent || "");
    const touch = Number(nav.maxTouchPoints || 0);
    // iPadOS asks for desktop pages: a "Mac" with a touch screen.
    const ios = /iPhone|iPad|iPod/.test(ua) || ((nav.platform === "MacIntel" || /Macintosh/.test(ua)) && touch > 1);
    // navigator.vendor is "Apple Computer, Inc." in WebKit only (Safari,
    // and every browser on iOS); Chromium says "Google Inc.", Firefox "".
    const webkit = /^Apple/.test(String(nav.vendor || "")) || ios;
    const coarse = !!(win.matchMedia && win.matchMedia("(pointer: coarse)").matches);
    const uaMobile = !!(nav.userAgentData && nav.userAgentData.mobile) || /Mobile/i.test(ua);
    const mobile = ios || (nav.userAgentData && nav.userAgentData.mobile) || /Android|Mobile/i.test(ua);
    // The Meta Quest's own browser ("OculusBrowser/…", "Quest 3").
    const quest = /OculusBrowser|\bQuest\b/.test(ua);
    const pc = /Windows NT|CrOS|Macintosh/.test(ua) && !ios;
    const kind = quest ? "headset"
      : /iPhone|iPod/.test(ua) || (uaMobile && !ios) ? "phone"
      : ios || mobile || (coarse && touch > 0 && !pc) ? "tablet" : "computer";
    return {ua, ios, webkit, mobile: !!mobile, coarse, quest, kind, phone: kind === "phone" || kind === "tablet"};
  }

  // What the quality preset's `auto` and the phone's memory need to know
  // about this device (both browser apps' `window.ocwDeviceInfo`, read by
  // the app as JSON: `ocw_client::quality::DeviceInfo`). The pixel ratio
  // is the device's, before any cap (`pixelRatioCap`).
  function deviceInfo(nav, win) {
    nav = nav || {};
    win = win || {};
    const scr = win.screen || {};
    const dpr = win.devicePixelRatio || 1;
    const touch = Number(nav.maxTouchPoints || 0);
    return {
      mobile: !!(nav.userAgentData ? nav.userAgentData.mobile
        : /Android|iPhone|iPad|iPod|Mobile/i.test(String(nav.userAgent || ""))),
      coarse_pointer: !!(win.matchMedia && win.matchMedia("(pointer: coarse)").matches),
      // The page's word for the device (`facts`): what the app goes by.
      kind: facts(nav, win).kind,
      // Touch steering's hints (spec 3.2.3): a touch-first device, an
      // iPad that reports a Mac.
      max_touch_points: touch,
      ipad_as_mac: nav.platform === "MacIntel" && touch > 1,
      // iOS / iPadOS WebKit (spec 14 Phase 10, 10G: no shadows there on
      // WebGL 2, the saver memory mode): the app reads these two with the
      // touch points (`ocw_client::quality::is_ios_webkit`).
      user_agent: String(nav.userAgent || ""),
      platform: String(nav.platform || ""),
      cores: nav.hardwareConcurrency || 0,
      memory_gb: nav.deviceMemory || 0,
      screen_px: [(scr.width || 0) * dpr, (scr.height || 0) * dpr],
      pixel_ratio: dpr,
    };
  }

  function storageGet(storage, key) {
    try { return storage ? storage.getItem(key) : null; } catch (e) { return null; }
  }
  function storageSet(storage, key, value) {
    try { if (storage) { storage.setItem(key, value); return true; } } catch (e) { /* private mode, blocked */ }
    return false;
  }
  function storageDel(storage, key) {
    try { if (storage) storage.removeItem(key); } catch (e) { /* ignore */ }
  }

  // The remembered WebGPU failure of this browser, or null (another user
  // agent – the browser was updated – forgets it).
  function recall(storage, ua) {
    const text = storageGet(storage, KEY);
    if (!text) return null;
    let e;
    try { e = JSON.parse(text); } catch (err) { return null; }
    if (!e || typeof e !== "object" || e.ua !== ua) return null;
    return {reason: String(e.reason || "unknown"), at: String(e.at || ""), build: String(e.build || "")};
  }
  function remember(storage, ua, reason, at, build) {
    return storageSet(storage, KEY, JSON.stringify({ua, reason: String(reason).slice(0, 300), at, build: build || ""}));
  }
  function forget(storage) { storageDel(storage, KEY); }

  // WebGL 2 by default on this GPU? `info`: the adapter's GPUAdapterInfo
  // (vendor, architecture, device, description; may be empty), `f`: facts.
  // A reason, or null. Adreno (Qualcomm), and the Quest's browser whatever
  // its adapter says: Dawn's Vulkan pipelines fail in the Adreno driver
  // (the Quest 3, 2026-12-19, spec 14 Phase 10 B7).
  function adapterRule(info, f) {
    const i = info || {};
    const text = [i.vendor, i.architecture, i.device, i.description].map((v) => String(v || "")).join(" ");
    const adreno = /adreno/i.test(text) || /^qualcomm/i.test(String(i.vendor || ""));
    if (adreno || (f && f.quest)) {
      return (adreno ? "an Adreno GPU" : "the Meta Quest's browser")
        + ": WebGPU pipelines fail in its Vulkan driver (VK_ERROR_UNKNOWN on the Quest 3)"
        + " – WebGL 2 by default; ?gpu=webgpu tries it";
    }
    return null;
  }

  async function probeAdapter(gpu) {
    if (!gpu) return {ok: false, why: "no WebGPU in this browser (navigator.gpu)"};
    try {
      const adapter = await gpu.requestAdapter();
      if (adapter) return {ok: true, why: "WebGPU adapter found", info: adapter.info || null};
      return {ok: false, why: "WebGPU without an adapter (blocklisted or disabled GPU)"};
    } catch (e) {
      return {ok: false, why: "WebGPU failed: " + e};
    }
  }

  // The GPU API for this visit. `query`: URLSearchParams; `gpu`:
  // navigator.gpu; `webgl2`: () => bool; `storage`: localStorage or null;
  // `light`: the light version rides (`ocwLight.decide`).
  async function choose(o) {
    const q = o.query;
    const f = o.facts;
    const want = q.get("gpu");
    const failedBefore = q.has(FAILED_PARAM);
    const remembered = recall(o.storage, f.ua);
    const webgl2 = () => { try { return !!o.webgl2(); } catch (e) { return false; } };
    // Phones and tablets take WebGL 2 anyway: an old failure is no news.
    const note = failedBefore || (remembered && !o.light)
      ? (q.has(FORCED_PARAM) ? "WebGPU (forced by gpu=webgpu) failed" : "WebGPU failed in this browser")
        + (remembered ? " (" + remembered.reason + ")" : "")
        + " – using WebGL 2. ?gpu=webgpu tries WebGPU again."
      : null;
    if (want === "webgl2") return {api: "webgl2", reason: "page option gpu=webgl2", forced: true, note};
    if (want === "webgpu") {
      const a = await probeAdapter(o.gpu);
      if (a.ok) return {api: "webgpu", reason: "page option gpu=webgpu (" + a.why + ")", forced: true, note: null};
      return {api: null, reason: a.why + "; gpu=webgpu asked for it", forced: true, note: null};
    }
    if (!webgl2()) {
      // Nothing to fall back to: WebGPU is the only chance.
      const a = await probeAdapter(o.gpu);
      if (a.ok) return {api: "webgpu", reason: a.why + " (no WebGL 2)", forced: false, note: null};
      return {api: null, reason: a.why + "; no WebGL 2 either", forced: false, note: null};
    }
    if (remembered) {
      return {api: "webgl2", forced: false, note,
        reason: "WebGPU failed in this browser before: " + remembered.reason
          + (remembered.at ? " (" + remembered.at + ")" : "")};
    }
    if (f.webkit && o.gpu) {
      return {api: "webgl2", forced: false, note: null,
        reason: "Safari's WebGPU (WebKit" + (f.ios ? ", iOS / iPadOS" : "")
          + ") is not used yet – no image on iOS 26 (spec §14 Phase 10 B7); ?gpu=webgpu tries it"};
    }
    if (o.light) {
      return {api: "webgl2", forced: false, note: null,
        reason: "the light version of phones and tablets draws with WebGL 2; ?gpu=webgpu tries WebGPU"};
    }
    const a = await probeAdapter(o.gpu);
    const rule = a.ok ? adapterRule(a.info, f) : null;
    if (rule) return {api: "webgl2", reason: rule, forced: false, note: null};
    if (a.ok) return {api: "webgpu", reason: a.why, forced: false, note: null};
    return {api: "webgl2", reason: a.why, forced: false, note};
  }

  // The same ride on WebGL 2 with low graphics, marked as a fallback
  // (`forced`: of a WebGPU that gpu=webgpu forced).
  function fallbackUrl(href, forced) {
    const u = new URL(href);
    u.searchParams.set("gpu", "webgl2");
    u.searchParams.set("quality", "low");
    u.searchParams.set(FAILED_PARAM, "1");
    if (forced) u.searchParams.set(FORCED_PARAM, "1");
    else u.searchParams.delete(FORCED_PARAM);
    return u.toString();
  }

  // Whether a failure of `gpu` may reload the page on WebGL 2: a WebGPU
  // the page chose or `gpu=webgpu` forced (a forced choice that fails in
  // the ride still switches, v10.84), never from WebGL 2, never a second
  // time (the URL already is a fallback) – else the error shows (no loop).
  function mayFallBack(gpu, href, hasWebgl2) {
    if (!gpu || gpu.api !== "webgpu" || !hasWebgl2) return false;
    let q;
    try { q = new URL(href).searchParams; } catch (e) { return false; }
    return !q.has(FAILED_PARAM) && q.get("gpu") !== "webgl2";
  }

  // The page's own automatic reloads after a lost WebGL context (the
  // WebGPU fallback cannot loop: `mayFallBack`): at most one in RELOAD_WINDOW_MS per tab (sessionStorage, it
  // survives the reload), so a failure that comes back shows a message
  // instead of reloading forever. `now`: ms (Date.now()). True: reload
  // (and the reload is recorded); false: show the message.
  const RELOAD_KEY = "ocw.page.auto-reload";
  const RELOAD_WINDOW_MS = 10 * 60 * 1000;
  function mayReload(storage, now, why) {
    let last = null;
    try { last = JSON.parse(storageGet(storage, RELOAD_KEY) || "null"); } catch (e) { last = null; }
    if (last && typeof last.at === "number" && now - last.at >= 0 && now - last.at < RELOAD_WINDOW_MS) return false;
    // Without a storage the page cannot know it reloaded before: no reload.
    return storageSet(storage, RELOAD_KEY, JSON.stringify({at: now, why: String(why || "").slice(0, 200)}));
  }

  // The canvas' pixel ratio for the app on a phone (spec 14 Phase 10 B7,
  // the iPhone's memory). WebKit (Safari, every browser on iOS) has no
  // `devicePixelContentBoxSize`, so winit sizes the canvas at the full
  // device pixel ratio (3 on an iPhone: 1179 × 2556 px) and the app's own
  // cap (the quality preset's) cannot apply there – every render target
  // (main target, depth, the canvas' buffers) is 9 × that of a 1 × canvas,
  // and iOS counts it against the tab. So the page tells the app a smaller
  // `devicePixelRatio` before it starts: the drawing buffer shrinks, the
  // CSS size stays (the browser scales the picture up). `?pixel-ratio=N`
  // (0.5 – 4) chooses; else phones and tablets in WebKit get their level's
  // (`ocwLight.PIXEL_RATIO`; no level: 1.5); elsewhere `null` (the
  // device's own: desktops and Chromium phones, where the preset's cap
  // works, are unchanged).
  function pixelRatioCap(f, query, dpr, hasDeviceBox, level) {
    const q = Number(query && query.get ? query.get("pixel-ratio") : NaN);
    let cap = null;
    if (q >= 0.5 && q <= 4) cap = q;
    else if (!hasDeviceBox && f && f.phone) cap = PIXEL_RATIO[level] || 1.5;
    return cap !== null && Number(dpr || 1) > cap ? cap : null;
  }

  // The start page's graphics box. Computers and headsets: "WebGL 2 with
  // low graphics", ticked where the page would take WebGL 2 anyway
  // (Safari, the Quest's browser, a remembered failure, no WebGPU).
  // Phones and tablets ride the light version by themselves: their box is
  // "Full version", never ticked for them. `query(checked)`: what a ride
  // card adds to its options – the first box unticked where the page would
  // take WebGL 2 means "try WebGPU".
  function startPage(f, remembered, hasGpu) {
    const webgpuLabel = f.webkit && hasGpu ? "WebGPU (not used in Safari yet)" : "WebGPU";
    if (f.phone) {
      return {ticked: false, label: "Full version (more detail; many phones and tablets close the page then)",
        name: "Full version", query: (checked) => checked ? "&light=off" : "", webgpuLabel};
    }
    const webgl2Anyway = !hasGpu || !!remembered || f.webkit || !!f.quest;
    return {
      ticked: webgl2Anyway, label: "WebGL 2 with low graphics (Safari, older GPUs)", name: "WebGL 2",
      query: (checked) => checked ? "&gpu=webgl2&quality=low" : (webgl2Anyway && hasGpu ? "&gpu=webgpu" : ""),
      webgpuLabel,
    };
  }

  // A sampled canvas (RGBA bytes) of one colour: nothing was drawn.
  function uniform(rgba, tolerance) {
    const tol = tolerance == null ? 2 : tolerance;
    if (!rgba || rgba.length < 8) return false;
    for (let i = 4; i < rgba.length; i += 4) {
      for (let c = 0; c < 3; c++) if (Math.abs(rgba[i + c] - rgba[c]) > tol) return false;
    }
    return true;
  }

  // WebGPU errors that wgpu cannot take (spec 14 Phase 10 B7, the Quest 3
  // of 2026-12-19). wgpu 30's WebGPU backend knows GPUValidationError and
  // GPUOutOfMemoryError only and panics on any other (`Error::from_js`:
  // "Unexpected error") – Dawn reports a driver failure such as
  // CreateGraphicsPipelines' VK_ERROR_UNKNOWN as a GPUInternalError, and
  // the panic in the handler poisoned the module (a dozen panics,
  // "RuntimeError: unreachable"). So the handlers wgpu sets
  // (`onuncapturederror`) and the scopes it pops get such an error as a
  // GPUValidationError whose message starts with "GPUInternalError: "; Bevy
  // then stops rendering with a validation error and the page falls back.
  // The render pipelines' descriptors of the last moments are kept, so the
  // first error that names a pipeline (or any internal one) is logged once
  // with that pipeline's vertex layout, targets, multisampling and the
  // features its shader uses – the next run on the device names the
  // variant. `log(line)`: console.error. Returns the guard's state.
  const PIPELINES_KEPT = 16;
  const SHADER_HINTS = [
    ["skinned", /\bjoint_matrices\b|\bskin_model\b/], ["morph", /\bmorph_weights\b|\bmorph_targets\b/],
    ["vertex colour", /\bVERTEX_COLORS\b|\bin\.color\b|\bvertex\.color\b/],
    ["clustered", /\bclusterable_objects\b|\bcluster_offsets_and_counts\b/],
    ["shadows", /\bdirectional_shadow_textures\b/], ["lightmap", /\blightmaps?_texture\b/],
    ["visibility ranges", /\bvisibility_ranges\b/], ["texture arrays", /texture_2d_array/],
    ["storage buffers", /var<storage/], ["prepass", /\bprepass\b/], ["alpha mask", /\balpha_cutoff\b/],
  ];
  function describePipeline(d, code) {
    const parts = [];
    const vb = (d && d.vertex && d.vertex.buffers) || [];
    const layout = [];
    for (const b of vb) {
      if (!b) { layout.push("-"); continue; }
      const attrs = Array.from(b.attributes || []).map((a) => a.shaderLocation + ":" + a.format).join(",");
      layout.push((b.arrayStride || 0) + "B" + (b.stepMode === "instance" ? " inst" : "") + " [" + attrs + "]");
    }
    parts.push("vertex " + (layout.join(" | ") || "none") + " entry " + ((d.vertex && d.vertex.entryPoint) || "default"));
    const frag = d.fragment;
    if (frag) {
      const t = Array.from(frag.targets || []).map((x) => !x ? "-" : x.format
        + (x.blend ? " blend " + (x.blend.color && x.blend.color.dstFactor) : "")).join(", ");
      parts.push("fragment " + (frag.entryPoint || "default") + " → " + t);
    } else parts.push("no fragment");
    if (d.depthStencil) parts.push("depth " + d.depthStencil.format + " " + (d.depthStencil.depthCompare || ""));
    parts.push("msaa " + ((d.multisample && d.multisample.count) || 1));
    const pr = d.primitive || {};
    parts.push((pr.topology || "triangle-list") + " cull " + (pr.cullMode || "none"));
    if (code) {
      const hints = SHADER_HINTS.filter(([, re]) => re.test(code)).map(([n]) => n);
      parts.push("shader " + code.length + " chars" + (hints.length ? " (" + hints.join(", ") + ")" : ""));
    }
    return parts.join("; ");
  }
  function guardErrors(win, log) {
    if (win && win.ocwGpuGuard) return win.ocwGpuGuard;
    const state = {converted: 0, logged: null, pipelines: []};
    if (!win || !win.GPUDevice) return state;
    const known = (err) => !err
      || (win.GPUValidationError && err instanceof win.GPUValidationError)
      || (win.GPUOutOfMemoryError && err instanceof win.GPUOutOfMemoryError);
    const kind = (err) => (err && err.constructor && err.constructor.name) || "GPUError";
    const validation = (message) => {
      try { return new win.GPUValidationError(message); } catch (e) { /* no constructor */ }
      const v = Object.create(win.GPUValidationError.prototype);
      Object.defineProperty(v, "message", {value: message});
      return v;
    };
    const shaders = new WeakMap();
    const name = (d) => (d && d.label) || "(no label)";
    // The first error that names a pipeline, or the first internal one:
    // logged once, with the pipeline (the newest of that label).
    const report = (err, internal) => {
      if (state.logged) return;
      const msg = String((err && err.message) || err || "");
      const m = /RenderPipeline "([^"]*)"/.exec(msg);
      if (!m && !internal) return;
      const ps = state.pipelines;
      let p = null;
      for (let i = ps.length - 1; i >= 0; i--) if (!m || ps[i].label === m[1]) { p = ps[i]; break; }
      const first = msg.split("\n")[0].slice(0, 300);
      state.logged = (internal ? kind(err) + ": " : "") + first
        + (p ? " – pipeline #" + p.n + " \"" + p.label + "\": " + p.text : " – no pipeline of that name kept");
      try { log("ocw-web: WebGPU pipeline failed: " + state.logged); } catch (e) { /* ignore */ }
    };
    const convert = (err) => {
      if (known(err)) {
        if (err) report(err, false);
        return err;
      }
      state.converted++;
      report(err, true);
      return validation(kind(err) + ": " + String((err && err.message) || err));
    };
    state.convert = convert;
    const P = win.GPUDevice.prototype;
    let n = 0;
    if (P.createShaderModule) {
      const csm = P.createShaderModule;
      P.createShaderModule = function (d) {
        const m = csm.call(this, d);
        try { if (m && d && typeof d.code === "string") shaders.set(m, d.code); } catch (e) { /* ignore */ }
        return m;
      };
    }
    if (P.createRenderPipeline) {
      const crp = P.createRenderPipeline;
      P.createRenderPipeline = function (d) {
        n++;
        try {
          const code = [d && d.vertex && d.vertex.module, d && d.fragment && d.fragment.module]
            .map((m) => (m && shaders.get(m)) || "").join("\n");
          state.pipelines.push({n, label: name(d), text: describePipeline(d || {}, code)});
          if (state.pipelines.length > PIPELINES_KEPT) state.pipelines.shift();
        } catch (e) { /* never in the way of the pipeline */ }
        return crp.call(this, d);
      };
    }
    if (P.popErrorScope) {
      const pes = P.popErrorScope;
      P.popErrorScope = function () {
        return Promise.resolve(pes.call(this)).then(convert);
      };
    }
    const attr = Object.getOwnPropertyDescriptor(P, "onuncapturederror");
    if (attr && attr.set) {
      const handlers = new WeakMap();
      Object.defineProperty(P, "onuncapturederror", {
        configurable: true, enumerable: attr.enumerable,
        get() { return handlers.has(this) ? handlers.get(this) : attr.get.call(this); },
        set(fn) {
          handlers.set(this, fn);
          if (typeof fn !== "function") { attr.set.call(this, fn); return; }
          attr.set.call(this, function (e) {
            const err = e && e.error;
            const c = convert(err);
            if (c === err) return fn.call(this, e);
            let ev;
            try { ev = new win.GPUUncapturedErrorEvent("uncapturederror", {error: c}); } catch (x) { ev = {error: c, type: "uncapturederror"}; }
            return fn.call(this, ev);
          });
        },
      });
    }
    state.installed = true;
    win.ocwGpuGuard = state;
    return state;
  }

  // The WebGPU watchdog. o: {win, canvas, started: () => bool (the module
  // runs), ready: () => bool (the ride shows), onFail(reason), onOk(),
  // frameSeconds (20), sampleEvery (2), samples (3)}. Installed before the
  // module requests its device; `state.fail(why)` reports a failure found
  // elsewhere (the module's start, Bevy's renderer).
  function watch(o) {
    const win = o.win;
    const state = {frames: 0, failed: null, ok: false, visibleS: 0, uniformRuns: 0, samples: [], device: false};
    // A failure ends the watch; a drawn frame ends only the checks of the
    // start (the device's errors are watched for the whole ride).
    let failed = false;
    const fail = (why) => {
      if (failed) return;
      failed = true;
      state.failed = String(why);
      try { o.onFail(state.failed); } catch (e) { /* the page's handler */ }
    };
    const pass = () => {
      if (failed || state.ok) return;
      state.ok = true;
      try { if (o.onOk) o.onOk(); } catch (e) { /* ignore */ }
    };
    state.fail = fail;
    // wgpu must never see an error it panics on (guardErrors, above).
    state.guard = guardErrors(win, o.log || ((t) => { try { win.console.error(t); } catch (e) { /* none */ } }));
    if (win.GPUAdapter && win.GPUAdapter.prototype.requestDevice) {
      const rd = win.GPUAdapter.prototype.requestDevice;
      win.GPUAdapter.prototype.requestDevice = function (desc) {
        const p = rd.call(this, desc);
        return Promise.resolve(p).then((dev) => {
          state.device = true;
          try {
            dev.addEventListener("uncapturederror", (e) => {
              const err = e && e.error;
              const internal = err && win.GPUInternalError && err instanceof win.GPUInternalError;
              fail("WebGPU error: " + (internal ? "GPUInternalError: " : "")
                + ((err && err.message) || String(err)).replace(/\s*\n\s*/g, " ").slice(0, 300));
            });
            dev.lost.then((info) => {
              if (info && info.reason === "destroyed") return;
              fail("WebGPU device lost: " + ((info && info.message) || (info && info.reason) || "unknown"));
            });
          } catch (e) { /* a device without the events */ }
          return dev;
        }, (e) => {
          fail("WebGPU requestDevice failed: " + e);
          throw e;
        });
      };
    }
    let sampleWanted = false;
    const sample = () => {
      sampleWanted = false;
      let rgba;
      try {
        const c = win.document.createElement("canvas");
        c.width = 32;
        c.height = 18;
        const g = c.getContext("2d", {willReadFrequently: true});
        g.drawImage(o.canvas, 0, 0, c.width, c.height);
        rgba = g.getImageData(0, 0, c.width, c.height).data;
      } catch (e) {
        state.samples.push("unreadable: " + e);
        return;
      }
      const one = uniform(rgba);
      state.samples.push(one ? "uniform" : "drawn");
      if (!one) pass();
      else if (++state.uniformRuns >= (o.samples || 3)) {
        fail("nothing drawn: the canvas stayed one colour (rgb " + rgba[0] + ", " + rgba[1] + ", " + rgba[2] + ")");
      }
    };
    if (win.GPUCanvasContext && win.GPUCanvasContext.prototype.getCurrentTexture) {
      const gct = win.GPUCanvasContext.prototype.getCurrentTexture;
      win.GPUCanvasContext.prototype.getCurrentTexture = function () {
        const t = gct.call(this);
        state.frames++;
        // After this frame's commands (the same task, before the browser
        // presents): the canvas still holds the frame.
        // The sample runs in a microtask after the app's frame (Bevy draws
        // in one call into the module): drawImage then reads this frame's
        // texture, before the browser presents it.
        if (sampleWanted && this.canvas === o.canvas) {
          sampleWanted = false;
          Promise.resolve().then(sample);
        }
        return t;
      };
    }
    // Seconds counted while the page is visible and the module has started
    // (a slow download is no failure; a hidden tab draws nothing).
    const every = o.sampleEvery || 2;
    let lastSample = -every;
    const timer = win.setInterval(() => {
      if (failed || state.ok) { win.clearInterval(timer); return; }
      if (win.document.visibilityState !== "visible" || !o.started()) return;
      state.visibleS += 1;
      if (state.frames === 0 && state.visibleS >= (o.frameSeconds || 20)) {
        fail("no frame drawn in " + state.visibleS + " s");
        return;
      }
      if (state.frames > 0 && o.ready() && state.visibleS - lastSample >= every) {
        lastSample = state.visibleS;
        sampleWanted = true;
      }
    }, 1000);
    return state;
  }

  // ---- The light version (spec 14 Phase 10, 10G *The light version*) ----
  //
  // Phones and tablets ride a light version by themselves, whatever link
  // they came by: WebGL 2, the Low graphics (the quality setting's `auto`),
  // and one of the memory levels below (`ocw_web::memory::MemoryMode` has
  // what each keeps). Computers ride the full version, headsets what the
  // app decides for them. This is the only place that decides it.
  //
  //   ocwLight.decide({facts, query, kind, record, saved, after, anyway})
  //        → {level, light, memory, quality, gpuLight, stop, why}
  //   ocwLight.rides({...})   what this device remembers of its rides
  //   ocwLight.living(locks)  which tabs' rides live
  //
  // What the rider chose wins: a saved quality other than `auto`, and in
  // the address `light=off|on|phone|saver|minimal`, `memory=`, `quality=`,
  // `gpu=`.
  //
  // A ride the browser closed (iOS ends a page that takes too much memory
  // and loads it again) leaves its mark in the page's own storage: that
  // level is not used again for that kind of ride (a test route or a real
  // map) until the app is updated, so the next ride starts at a level that
  // may hold instead of dying down the same steps. Nothing is sent.

  // The levels, the most detail first.
  const LEVELS = ["full", "phone", "saver", "minimal"];
  // Where a first ride starts on iPhones and iPads, and on other phones
  // and tablets. Change it here, nowhere else.
  const START = {ios: "saver", other: "phone"};
  // The picture's pixels per point in WebKit (`pixelRatioCap`).
  const PIXEL_RATIO = {full: 1.5, phone: 1.5, saver: 1.5, minimal: 1};
  // The lightest level is not given up after a ride this long (s).
  const LONG_RIDE_S = 300;
  // A ride open in another tab, seen last this long ago, has died (ms;
  // it is seen every 5 s, and a page in the background says so).
  const STALE_MS = 20 * 1000;
  const RECORD_KEY = "ocw.light";
  const OPEN_KEY = "ocw.light.open";
  const TAB_KEY = "ocw.light.tab";

  const startLevel = (f) => !(f && f.phone) ? "full" : f.ios ? START.ios : START.other;
  // The next lighter level (null: there is none).
  function nextLevel(level, f) {
    if (level === "full") return f && f.phone ? startLevel(f) : "saver";
    return LEVELS[LEVELS.indexOf(level) + 1] || null;
  }

  // The level the address asks for (`light=`, `memory=`), else null.
  function askedLevel(query, f) {
    const light = query && query.get("light");
    if (/^(off|0|no|false|full)$/.test(light || "")) return "full";
    if (/^(on|1|yes|true)$/.test(light || "")) return f && f.phone ? startLevel(f) : START.other;
    if (LEVELS.includes(light)) return light;
    const memory = query && query.get("memory");
    if (memory === "normal") return "full";
    return LEVELS.indexOf(memory) > 0 ? memory : null;
  }

  // `display.quality` as the rider saved it (the settings' text in
  // localStorage `ocw-settings`, TOML), else "auto".
  function savedQuality(storage) {
    let section = "";
    for (const line of String(storageGet(storage, "ocw-settings") || "").split("\n")) {
      const head = /^\s*\[([^\]]+)\]/.exec(line);
      if (head) section = head[1].trim();
      const q = section === "display" && /^\s*quality\s*=\s*"([a-z0-9]+)"/.exec(line);
      if (q) return q[1];
    }
    return "auto";
  }
  const heavy = (q) => !!q && q !== "auto" && q !== "low";

  // The tabs whose ride lives (their ids), from the browser's own locks: a
  // ride holds one, and the browser drops it with the page, however the
  // page ended. null: this browser cannot say (no Web Locks, no answer).
  const LOCK = "ocw.light.ride.";
  async function living(locks) {
    try {
      const got = await Promise.race([locks.query(), new Promise((res) => setTimeout(res, 500, null))]);
      return got && new Set(got.held.map((l) => l.name).filter((n) => n.startsWith(LOCK)).map((n) => n.slice(LOCK.length)));
    } catch (e) { return null; }
  }

  // What this device remembers of its rides. `o`: {facts, local
  // (localStorage), tab (sessionStorage), locks (navigator.locks), build
  // (the app's version; an update forgets), now}. Phones and tablets
  // remember in localStorage; a computer only within the tab, until a ride
  // is closed normally. Each tab's ride has its own mark ({kind, level,
  // quality, at, seen, rode, hidden, locked}), so no ride writes over
  // another tab's.
  function rides(o) {
    const now = o.now || (() => Date.now());
    const build = String(o.build || "");
    const phone = !!(o.facts && o.facts.phone);
    const store = phone && storageSet(o.local, RECORD_KEY + ".test", "1") ? o.local : o.tab;
    if (store === o.local) storageDel(store, RECORD_KEY + ".test");
    const read = (key) => {
      try {
        const v = JSON.parse(storageGet(store, key) || "null");
        return v && typeof v === "object" && v.build === build ? v : null;
      } catch (e) { return null; }
    };
    const write = (key, v) => storageSet(store, key, JSON.stringify(Object.assign({build}, v)));
    let id = storageGet(o.tab, TAB_KEY);
    if (!id) {
      id = Math.random().toString(36).slice(2) + now().toString(36);
      storageSet(o.tab, TAB_KEY, id);
    }
    const open = () => (read(OPEN_KEY) || {}).rides || {};
    const mark = (all) => Object.keys(all).length ? write(OPEN_KEY, {rides: all}) : storageDel(store, OPEN_KEY);
    // This page's ride, and the end of its lock.
    let mine = null, release = null;
    const save = () => { if (mine) mark(Object.assign(open(), {[id]: mine})); };
    const record = () => {
      const r = read(RECORD_KEY) || {};
      return {died: r.died || {}, quality: r.quality || [], held: r.held || {}};
    };
    const hold = () => {
      const ride = mine;
      try {
        o.locks.request(LOCK + id, () => {
          if (mine !== ride) return null;
          mine.locked = true;
          save();
          return new Promise((res) => { release = res; });
        }).catch(() => { /* the page goes: no lock */ });
      } catch (e) { /* no Web Locks */ }
    };
    // One ride the browser closed, noted in `rec`.
    const note = (r, rec) => {
      const out = {what: "level", level: r.level, kind: r.kind, rode: Math.round(r.rode)};
      if (r.hidden) return Object.assign(out, {what: "background"});
      if (phone && heavy(r.quality)) {
        // Too much for any level: it says nothing about this one.
        if (!rec.quality.includes(r.quality)) rec.quality.push(r.quality);
        return Object.assign(out, {what: "quality", quality: r.quality});
      }
      if (r.level === LEVELS[LEVELS.length - 1] && r.rode >= LONG_RIDE_S) return Object.assign(out, {what: "long"});
      const list = rec.died[r.kind] || (rec.died[r.kind] = []);
      if (!list.includes(r.level)) list.push(r.level);
      return out;
    };
    const self = {
      record,
      forget() { storageDel(store, RECORD_KEY); storageDel(store, OPEN_KEY); },
      // A ride starts (before its module: a page may die there too).
      // `hidden`: the page is in the background (opened in a new tab).
      start(ride, hidden) {
        const at = now();
        mine = {kind: ride.kind, level: ride.level, quality: ride.quality, at, seen: at, rode: 0, hidden: !!hidden};
        save();
        if (o.locks) hold();
      },
      // Every few seconds: `rode`: the ride is on the screen.
      beat(rode) {
        if (!mine) return;
        const at = now();
        if (rode && !mine.hidden) mine.rode += Math.min(Math.max(at - mine.seen, 0), 15000) / 1000;
        mine.seen = at;
        save();
      },
      // The page goes to the background: a page closed there says nothing
      // about its memory (the phone took the browser away).
      hidden(on) {
        if (!mine) return;
        mine.hidden = !!on;
        mine.seen = now();
        save();
      },
      // The rider chose a graphics quality in the ride (the app says so):
      // the ride goes on with it, and one that closed a page before is
      // tried again.
      quality(q) {
        if (!mine) return;
        mine.quality = String(q);
        save();
        const rec = record();
        if (!rec.quality.includes(mine.quality)) return;
        rec.quality = rec.quality.filter((x) => x !== mine.quality);
        write(RECORD_KEY, rec);
      },
      // The ride ends normally (pagehide, a failed start).
      close() {
        const r = mine;
        if (!r) return;
        mine = null;
        if (release) release();
        release = null;
        const all = open();
        delete all[id];
        mark(all);
        if (!phone) { storageDel(store, RECORD_KEY); return; }
        if (r.rode < LONG_RIDE_S) return;
        const rec = record();
        rec.held[r.kind] = {level: r.level, s: Math.round(r.rode)};
        write(RECORD_KEY, rec);
      },
      // At the start of a ride: the one before, if the browser closed its
      // page, noted in the record. null: none; else {what, level, kind,
      // rode}, `what`: "background" (nothing learned), "quality" (the
      // graphics quality it ran was too much), "long" (the lightest level,
      // after a long ride) or "level". `alive`: `living()` now. This tab's
      // mark is a closed ride's; another tab's once its lock is gone or it
      // was not seen for STALE_MS (else it stays for the next start).
      died(alive) {
        const all = open(), rec = record();
        let out = null;
        const news = (n) => n && n.what !== "background";
        const others = Object.keys(all).filter((t) => t !== id).sort((x, y) => all[x].seen - all[y].seen);
        for (const t of [...others, id]) {
          const r = all[t];
          if (!r) continue;
          // In the background: no news, and a ride that comes back marks
          // itself again.
          const gone = t === id || r.hidden || (alive && r.locked && !alive.has(t)) || now() - r.seen >= STALE_MS;
          if (!gone) continue;
          delete all[t];
          const n = t === id || !r.hidden ? note(r, rec) : null;
          if (news(n) || !news(out)) out = n || out;
        }
        mark(all);
        if (news(out)) write(RECORD_KEY, rec);
        return out;
      },
    };
    return self;
  }

  // The version for this ride. `o`: facts; query (URLSearchParams); kind
  // ("route": a test route, "world": a real map); record
  // (`rides().record()`); saved (`savedQuality`); after (`rides().died()`);
  // anyway (the rider pressed "Try again" after the last level).
  // → level; light (the light version runs: say so); memory (the app's
  // memory mode, null: the app's own rule); quality ("low" in place of the
  // chosen one, else null); gpuLight (WebGL 2 by default); stop (no level
  // is left: show `stopCard`); less (what the closed ride changes in this
  // one: "level", "quality", "long" or null, for `deathNote`); why.
  function decide(o) {
    const f = o.facts || {};
    const record = o.record || {died: {}, quality: [], held: {}};
    const died = record.died[o.kind] || [];
    const after = o.after && o.after.kind === o.kind ? o.after : null;
    const asked = askedLevel(o.query, f);
    let level = asked || startLevel(f);
    let why = asked ? "the address asks for it" : f.phone ? "a " + f.kind : "a " + (f.kind || "computer");
    let stop = false;
    // The next level that did not close a page: none as heavy as the
    // lightest one that did.
    const lowest = Math.max(-1, ...died.map((l) => LEVELS.indexOf(l)));
    const holds = (l) => {
      while (l && LEVELS.indexOf(l) <= lowest) l = nextLevel(l, f);
      return l;
    };
    if (after && after.what === "level") {
      const next = holds(nextLevel(after.level, f));
      if (!next) stop = true;
      else if (LEVELS.indexOf(next) > LEVELS.indexOf(level)) level = next;
      why = "the browser closed the page at the level " + after.level;
    } else if (!asked) {
      level = holds(level);
      if (level !== startLevel(f)) why = "the browser closed rides with more detail here before";
      if (!level) stop = true;
    }
    if (stop) level = LEVELS[LEVELS.length - 1];
    // A ride that once held at the lightest level is worth its try.
    const held = record.held[o.kind];
    if (stop && (o.anyway || (!after && held && held.level === level))) stop = false;
    const full = level === "full";
    const explicit = o.query && o.query.get("quality");
    const wanted = explicit || o.saved || "auto";
    const closed = !!after && (after.what === "level" || after.what === "quality");
    const quality = (heavy(wanted) && (closed || (!explicit && record.quality.includes(wanted))))
      || (!full && !f.phone && !explicit) || (closed && !f.phone) ? "low" : null;
    const less = after && after.what !== "quality" && after.what !== "background" ? after.what
      : o.after && o.after.what === "quality" && quality === "low" ? "quality" : null;
    const lightDevice = !full && (!!f.phone || !!(o.query && o.query.get("light")));
    return {level, stop, why, quality, less, gpuLight: lightDevice, light: lightDevice && !heavy(quality || wanted),
      memory: !full ? level : asked || f.phone ? "normal" : null};
  }

  // The quiet line of the loading screen ("": nothing to say).
  function line(d) {
    if (!d.light || d.stop) return "";
    return "Light version · more detail: Settings → Display";
  }

  // What the page says after the browser closed the last ride (`after`:
  // `rides().died()`, `d`: this ride's decision; "": nothing). On iPhones
  // and iPads with WebGL 2 the shadows are off already (10G), so nothing
  // is promised about them there.
  function deathNote(d, after, f, query) {
    if (!after || !d.less || d.stop) return "";
    const CLOSED = "The browser closed the last ride, probably because it took too much memory. ";
    if (d.less === "long") {
      return "The browser closed the ride after " + Math.round(after.rode / 60) + " minutes. It goes on in the lightest version.";
    }
    if (d.less === "quality") return CLOSED + "This ride uses the low graphics quality instead of " + after.quality + ".";
    const q = (k) => (query && query.get ? query.get(k) : null);
    const shadowsOff = q("noshadow") === "1" || q("ios") === "safe"
      || (!!(f && f.ios) && q("gpu") !== "webgpu" && q("noshadow") !== "0" && !q("shadowmap"));
    const parts = d.level === "minimal"
      ? ["only the map around you", "fewer trees", shadowsOff ? null : "the smallest shadows", "a coarser picture"]
      : ["a smaller piece of the map", "fewer trees", shadowsOff ? null : "smaller shadows"];
    return CLOSED + "This ride shows less: " + parts.filter(Boolean).join(", ") + ".";
  }

  // The card when no level is left: always with something that works – the
  // smallest test route in the lightest version (unless that was it); the
  // link for a computer; the same ride once more. `href`: this ride's
  // address.
  function stopCard(kind, f, href) {
    const device = f.kind === "tablet" ? "tablet" : f.kind === "phone" ? "phone" : "device";
    const u = new URL(href);
    const smallest = u.searchParams.get("route") === "loop" && u.searchParams.get("bots") === "0";
    for (const k of ["light", "memory", "quality", "gpu"]) u.searchParams.delete(k);
    return {
      heading: kind === "world" ? "This map needs more memory" : "This ride needs more memory",
      text: "The browser closed the ride on this " + device + ", also in the lightest version. That happens when a page takes "
        + "more memory than the browser allows.",
      links: [
        !smallest ? {label: "Ride a small test route", href: "?route=loop&bots=0&light=minimal", main: true} : null,
        {label: "Copy the link for a computer", copy: u.toString()},
        {label: "Try again", again: true},
      ].filter(Boolean),
    };
  }

  // The first vertex of a triangle provokes (spec 14 Phase 10, 10G *The
  // index copies*). WebGL's default is the last one, Metal only knows the
  // first – so for every draw whose shader has a `flat` input (each of
  // Bevy's meshes: `instance_index`) ANGLE in WebKit rewrites the indices
  // into a buffer of its own, as big as the draw's offset in the index
  // buffer plus its indices. All meshes share one index buffer of 3 – 5
  // MB, so that was one more of these per draw: 200 of them, 1.2 GB in
  // WebKit's GPU process, which none of our counters saw and which iOS
  // counts for the page (the iPhone that closed the ride after 292 s,
  // 2026-12-26). Our `flat` values are the same at all three corners, so
  // the picture does not change. In every WebKit since Safari 16.4; a
  // browser without the extension keeps the default.
  function firstVertex(gl) {
    try {
      const e = gl && gl.getExtension("WEBGL_provoking_vertex");
      if (!e) return false;
      e.provokingVertexWEBGL(e.FIRST_VERTEX_CONVENTION_WEBGL);
      return true;
    } catch (e) {
      return false;
    }
  }

  // Every WebGL 2 context a canvas of this page makes gets it, before the
  // app draws with it (wgpu makes the ride's inside the module).
  function installFirstVertex(win) {
    const proto = win.HTMLCanvasElement && win.HTMLCanvasElement.prototype;
    if (!proto || !proto.getContext) return;
    const get = proto.getContext, seen = new WeakSet();
    proto.getContext = function (type) {
      const gl = get.apply(this, arguments);
      if (gl && type === "webgl2" && !seen.has(gl)) {
        seen.add(gl);
        const first = firstVertex(gl);
        if (this.id) console.log("webgl 2: " + (first ? "the first vertex provokes (no index copies)"
                                                      : "no WEBGL_provoking_vertex here"));
      }
      return gl;
    };
  }
  installFirstVertex(root);

  root.ocwGpuChoice = {firstVertex, installFirstVertex, adapterRule, guardErrors, describePipeline, FORCED_PARAM, facts, deviceInfo, choose, recall, remember, forget, fallbackUrl, startPage, uniform, watch, KEY, FAILED_PARAM,
    mayFallBack, mayReload, RELOAD_KEY, RELOAD_WINDOW_MS, pixelRatioCap, simd, SIMD_TEST, TOO_OLD};
  root.ocwLight = {START, LEVELS, PIXEL_RATIO, LONG_RIDE_S, STALE_MS, RECORD_KEY, OPEN_KEY, startLevel, nextLevel, askedLevel,
    savedQuality, living, rides, decide, line, deathNote, stopCard};
})(typeof window !== "undefined" ? window : globalThis);
