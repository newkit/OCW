// The VR profile's view of WebGL (spec 14I *Profiling*): draw calls and
// triangles per pass, the GPU's time per pass where the browser has
// EXT_disjoint_timer_query_webgl2, and the time of the copy into the XR
// layer. Idle until the app asks (apps/web/src/profile.rs): the context's
// methods are wrapped only then.
//
//   ocwProfile.frame()       the app, at each frame's start: "copy_ms draws
//                            triangles" of the frame before
//   ocwProfile.take()        JSON of the counts per pass since the last call
//   ocwProfile.setScale(s)   the XR views' viewport scale (ocw-xr.js asks
//                            XRView.requestViewportScale each frame)
//   ocwProfile.copy(on)      ocw-xr.js around its copy into the layer
//   ocwProfile.state()       for the test
//
// A pass is named by what it draws into: "xr copy"; "canvas"; "shadow maps"
// (a framebuffer without a colour attachment); "scene" (colour and depth;
// "small views" under 256 × 256 pixels, the warm-up eye); "post+UI" (colour
// only). The GPU is timed in one frame of SAMPLE_EVERY, one TIME_ELAPSED
// query per stretch of draws into the same pass.
(function (root) {
  "use strict";
  const doc = root.document;
  const SAMPLE_EVERY = 8, SMALL_PX = 256 * 256, START_AFTER = 10, PENDING_MAX = 256;
  const st = {
    calls: 0, gl: null, ext: null, why: "not started",
    fbos: new WeakMap(), drawFb: null, w: 0, h: 0, pass: "", dirty: true,
    copying: false, copyT0: 0, copyMs: 0, draws: 0, tris: 0,
    sampling: false, query: null, queryPass: "", pending: [], counted: -1,
    win: empty(),
  };

  function empty() { return {frames: 0, passes: {}, gpu: {frames: 0, passes: {}}}; }

  function start() {
    const canvas = doc.getElementById("ocw-canvas");
    // The app's own context (a WebGPU canvas gives null).
    const gl = canvas && canvas.getContext("webgl2");
    if (!gl) { st.why = "not a WebGL 2 page"; return; }
    st.gl = gl;
    st.ext = gl.getExtension("EXT_disjoint_timer_query_webgl2");
    st.why = st.ext ? "" : "this browser has no EXT_disjoint_timer_query_webgl2";
    wrap(gl);
    console.log("ocw-profile: counting draw calls; GPU timer queries " + (st.ext ? "available" : "not available"));
  }

  function wrap(gl) {
    const after = (name, fn) => {
      const real = gl[name];
      if (!real) return;
      gl[name] = function () { fn.apply(null, arguments); return real.apply(this, arguments); };
    };
    const info = () => {
      if (!st.drawFb) return null;
      let i = st.fbos.get(st.drawFb);
      if (!i) { i = {color: false, depth: false, buffers: true}; st.fbos.set(st.drawFb, i); }
      return i;
    };
    const attach = (target, attachment, object) => {
      if (target === gl.READ_FRAMEBUFFER) return;
      const i = info();
      if (!i) return;
      if (attachment === gl.COLOR_ATTACHMENT0) i.color = !!object;
      else if (attachment === gl.DEPTH_ATTACHMENT || attachment === gl.DEPTH_STENCIL_ATTACHMENT) i.depth = !!object;
      st.dirty = true;
    };
    after("bindFramebuffer", (target, fb) => {
      if (target === gl.FRAMEBUFFER || target === gl.DRAW_FRAMEBUFFER) { st.drawFb = fb || null; st.dirty = true; }
    });
    after("framebufferTexture2D", (target, attachment, textarget, texture) => attach(target, attachment, texture));
    after("framebufferTextureLayer", (target, attachment, texture) => attach(target, attachment, texture));
    after("framebufferRenderbuffer", (target, attachment, rbtarget, rb) => attach(target, attachment, rb));
    after("drawBuffers", (list) => {
      const i = info();
      if (i) { i.buffers = list.length > 0 && list[0] !== gl.NONE; st.dirty = true; }
    });
    after("viewport", (x, y, w, h) => { st.w = w; st.h = h; st.dirty = true; });
    after("drawArrays", (mode, first, count) => drawn(mode, count, 1));
    after("drawElements", (mode, count) => drawn(mode, count, 1));
    after("drawRangeElements", (mode, a, b, count) => drawn(mode, count, 1));
    after("drawArraysInstanced", (mode, first, count, instances) => drawn(mode, count, instances));
    after("drawElementsInstanced", (mode, count, type, offset, instances) => drawn(mode, count, instances));
  }

  function passNow() {
    if (st.copying) return "xr copy";
    if (!st.drawFb) return "canvas";
    const i = st.fbos.get(st.drawFb) || {color: true, depth: true, buffers: true};
    if (i.depth && (!i.color || !i.buffers)) return "shadow maps";
    if (i.depth) return st.w * st.h <= SMALL_PX ? "small views" : "scene";
    return "post+UI";
  }

  function drawn(mode, count, instances) {
    const gl = st.gl;
    if (st.dirty) { st.pass = passNow(); st.dirty = false; }
    const per = mode === gl.TRIANGLES ? count / 3 : mode === gl.TRIANGLE_STRIP || mode === gl.TRIANGLE_FAN ? Math.max(0, count - 2) : 0;
    const t = per * instances;
    let p = st.win.passes[st.pass];
    if (!p) p = st.win.passes[st.pass] = {draws: 0, tris: 0};
    p.draws++;
    p.tris += t;
    st.draws++;
    st.tris += t;
    if (st.sampling) timeAs(st.pass);
  }

  function timeAs(pass) {
    if (st.query && st.queryPass === pass) return;
    endQuery();
    const q = st.gl.createQuery();
    st.gl.beginQuery(st.ext.TIME_ELAPSED_EXT, q);
    st.query = q;
    st.queryPass = pass;
  }

  function endQuery() {
    if (!st.query) return;
    st.gl.endQuery(st.ext.TIME_ELAPSED_EXT);
    st.pending.push({q: st.query, pass: st.queryPass, frame: st.calls});
    st.query = null;
  }

  // The results that are in (a few frames late).
  function poll() {
    const gl = st.gl;
    while (st.pending.length) {
      const r = st.pending[0];
      if (st.pending.length <= PENDING_MAX && !gl.getQueryParameter(r.q, gl.QUERY_RESULT_AVAILABLE)) break;
      st.pending.shift();
      if (st.pending.length < PENDING_MAX && !gl.getParameter(st.ext.GPU_DISJOINT_EXT)) {
        const ms = gl.getQueryParameter(r.q, gl.QUERY_RESULT) / 1e6;
        st.win.gpu.passes[r.pass] = (st.win.gpu.passes[r.pass] || 0) + ms;
        if (st.counted !== r.frame) { st.counted = r.frame; st.win.gpu.frames++; }
      }
      gl.deleteQuery(r.q);
    }
  }

  function frame() {
    st.calls++;
    // The renderer has made its context by now.
    if (st.calls === START_AFTER) start();
    if (st.ext) {
      endQuery();
      if (st.pending.length) poll();
    }
    const out = `${st.copyMs.toFixed(3)} ${st.draws} ${Math.round(st.tris)}`;
    st.copyMs = 0;
    st.draws = 0;
    st.tris = 0;
    if (st.gl) st.win.frames++;
    st.sampling = !!st.ext && st.calls % SAMPLE_EVERY === 0;
    return out;
  }

  function take() {
    const w = st.win;
    st.win = empty();
    for (const p of Object.values(w.passes)) p.tris = Math.round(p.tris);
    return JSON.stringify({frames: w.frames, passes: w.passes,
      gpu: {supported: !!st.ext, why: st.why, frames: w.gpu.frames, passes: w.gpu.passes}});
  }

  function copy(on) {
    if (on) {
      st.copying = true;
      st.copyT0 = performance.now();
      if (st.sampling) timeAs("xr copy");
    } else {
      st.copyMs += performance.now() - st.copyT0;
      st.copying = false;
      if (st.sampling) endQuery();
    }
    st.dirty = true;
  }

  const api = {
    viewportScale: null,
    setScale(s) { api.viewportScale = s; },
    frame, take, copy,
    state: () => ({counting: !!st.gl, timer: !!st.ext, why: st.why, calls: st.calls, viewportScale: api.viewportScale}),
  };
  root.ocwProfile = api;
})(window);
