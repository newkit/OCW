// A headset's side of the picture for the WebXR test (scripts/test-web-xr.py;
// spec 14I). Injected after the emulator (iwer), which draws into no
// framebuffer of its own: here the browser's targets are real textures that
// exist only inside the XR frame, and what lands in them – "what the headset
// got" – is read at the end of each frame, independently of the app's own
// checks.
//
//   window.ocwFakeHeadset (before this script):
//     opaque: "ok"       XRWebGLLayer.framebuffer gets its colour attachment
//                        at the start of each XR frame and loses it after
//                        (what the WebXR spec says)
//             "noattach" it never has one: the Meta Quest 3 of 2026-12-09
//                        (checkFramebufferStatus 0x8CD7, draws give 0x506)
//     layers: false      no projection layers (iwer's XRWebGLBinding)
//             "ok"       XRWebGLBinding with a projection layer: one texture
//                        per eye, handed out inside the frame
//             "broken"   getViewSubImage throws
//     pack: true         at the start of each XR frame the pack state is left
//                        as the app's own GPU readback leaves it (a buffer
//                        bound, a row length set): the page must still read
//                        its picture
//   window.ocwHeadset    {frames, got, lit, way}; picture() → a PNG data
//                        URL of the next frame's textures side by side
(() => {
  const cfg = window.ocwFakeHeadset;
  const P = WebGL2RenderingContext.prototype;
  const EYE = [640, 680];
  const H = window.ocwHeadset = {frames: 0, got: 0, lit: 0, way: "", active: false, proj: null,
    wanted: null, png: "", picture() { H.png = ""; H.wanted = true; }};
  const opaque = new Map(); // XRWebGLLayer → {gl, fb, tex, w, h}

  // Runs fn without leaving a binding changed behind the app's back.
  function keeping(gl, fn) {
    const draw = gl.getParameter(gl.DRAW_FRAMEBUFFER_BINDING), read = gl.getParameter(gl.READ_FRAMEBUFFER_BINDING);
    const tex = gl.getParameter(gl.TEXTURE_BINDING_2D), scissor = gl.isEnabled(gl.SCISSOR_TEST);
    const clear = gl.getParameter(gl.COLOR_CLEAR_VALUE), mask = gl.getParameter(gl.COLOR_WRITEMASK);
    const pack = gl.getParameter(gl.PIXEL_PACK_BUFFER_BINDING), row = gl.getParameter(gl.PACK_ROW_LENGTH);
    try { return fn(); } finally {
      P.bindFramebuffer.call(gl, gl.DRAW_FRAMEBUFFER, draw);
      P.bindFramebuffer.call(gl, gl.READ_FRAMEBUFFER, read);
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.bindBuffer(gl.PIXEL_PACK_BUFFER, pack);
      gl.pixelStorei(gl.PACK_ROW_LENGTH, row);
      if (scissor) gl.enable(gl.SCISSOR_TEST);
      gl.clearColor(clear[0], clear[1], clear[2], clear[3]);
      gl.colorMask(mask[0], mask[1], mask[2], mask[3]);
    }
  }

  function texture(gl, w, h) {
    const t = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, t);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, w, h);
    return t;
  }

  function attach(gl, fb, tex) {
    P.bindFramebuffer.call(gl, gl.FRAMEBUFFER, fb);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);
  }

  function black(gl, fb) {
    P.bindFramebuffer.call(gl, gl.FRAMEBUFFER, fb);
    gl.disable(gl.SCISSOR_TEST);
    gl.colorMask(true, true, true, true);
    gl.clearColor(0, 0, 0, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
  }

  function read(gl, tex, w, h) {
    const fb = gl.createFramebuffer();
    attach(gl, fb, tex);
    const px = new Uint8Array(w * h * 4);
    gl.bindBuffer(gl.PIXEL_PACK_BUFFER, null);
    gl.pixelStorei(gl.PACK_ROW_LENGTH, 0);
    gl.readPixels(0, 0, w, h, gl.RGBA, gl.UNSIGNED_BYTE, px);
    gl.deleteFramebuffer(fb);
    return px;
  }

  function entry(layer) {
    let e = opaque.get(layer);
    if (!e) {
      const gl = layer.context;
      opaque.set(layer, e = {gl, fb: gl.createFramebuffer(), tex: null, w: 0, h: 0});
      // A framebuffer object exists once it was bound.
      keeping(gl, () => P.bindFramebuffer.call(gl, gl.FRAMEBUFFER, e.fb));
    }
    return e;
  }

  Object.defineProperty(window.XRWebGLLayer.prototype, "framebuffer", {configurable: true, get() { return entry(this).fb; }});

  if (cfg.layers) {
    window.XRWebGLBinding = class {
      constructor(session, gl) { this.session = session; this.gl = gl; }
      createProjectionLayer() {
        return {gl: this.gl, textureWidth: EYE[0], textureHeight: EYE[1], textures: [null, null], fixedFoveation: 0};
      }
      getViewSubImage(layer, view) {
        if (cfg.layers === "broken") throw new Error("getViewSubImage: no sub image (the test's broken layer)");
        if (!H.active) throw new Error("getViewSubImage outside an XR frame");
        const i = view.eye === "right" ? 1 : 0;
        return {colorTexture: layer.textures[i], textureWidth: EYE[0], textureHeight: EYE[1],
          viewport: {x: 0, y: 0, width: EYE[0], height: EYE[1]}};
      }
    };
  }

  const proto = window.XRSession.prototype;
  const update = proto.updateRenderState;
  proto.updateRenderState = function (state) {
    if (state && state.layers) {
      const proj = state.layers[0];
      H.proj = proj;
      // The emulator runs frames only with a base layer: one of its own.
      return update.call(this, {baseLayer: new window.XRWebGLLayer(this, proj.gl), depthNear: state.depthNear, depthFar: state.depthFar});
    }
    if (state && state.baseLayer) H.proj = null;
    return update.call(this, state);
  };

  const raf = proto.requestAnimationFrame;
  proto.requestAnimationFrame = function (cb) {
    const session = this;
    return raf.call(this, (t, frame) => {
      const proj = H.proj;
      let target = null;
      if (proj) {
        const gl = proj.gl;
        keeping(gl, () => {
          const fb = gl.createFramebuffer();
          for (let i = 0; i < 2; i++) {
            if (!proj.textures[i]) proj.textures[i] = texture(gl, EYE[0], EYE[1]);
            attach(gl, fb, proj.textures[i]);
            black(gl, fb);
          }
          gl.deleteFramebuffer(fb);
        });
        target = {gl, textures: proj.textures, w: EYE[0], h: EYE[1]};
        H.way = "projection";
      } else {
        const layer = session.renderState.baseLayer;
        H.way = "webgl";
        if (layer && cfg.opaque === "ok") {
          const e = entry(layer), gl = e.gl;
          const w = layer.framebufferWidth, h = layer.framebufferHeight;
          keeping(gl, () => {
            if (e.w !== w || e.h !== h) {
              if (e.tex) gl.deleteTexture(e.tex);
              e.tex = texture(gl, w, h);
              e.w = w; e.h = h;
            }
            attach(gl, e.fb, e.tex);
            black(gl, e.fb);
          });
          target = {gl, textures: [e.tex], w, h, fb: e.fb};
        }
      }
      if (cfg.pack && target) {
        const gl = target.gl;
        const b = H.packBuffer || (H.packBuffer = gl.createBuffer());
        gl.bindBuffer(gl.PIXEL_PACK_BUFFER, b);
        gl.bufferData(gl.PIXEL_PACK_BUFFER, 16, gl.STREAM_READ);
        gl.pixelStorei(gl.PACK_ROW_LENGTH, 2560);
      }
      H.active = true;
      try {
        cb(t, frame);
      } finally {
        H.active = false;
        H.frames++;
        if (target) {
          const gl = target.gl;
          keeping(gl, () => {
            if (H.wanted || H.frames % 10 === 0) {
              const pictures = target.textures.map((tex) => read(gl, tex, target.w, target.h));
              let n = 0, all = 0;
              for (const px of pictures) {
                for (let i = 0; i < px.length; i += 4 * 97) {
                  all++;
                  if (Math.max(px[i], px[i + 1], px[i + 2]) > 8) n++;
                }
              }
              H.lit = n / Math.max(1, all);
              if (H.lit > 0.2) H.got++;
              if (H.wanted) {
                H.wanted = false;
                const c = document.createElement("canvas");
                c.width = target.w * pictures.length;
                c.height = target.h;
                const ctx = c.getContext("2d");
                pictures.forEach((px, k) => {
                  const img = ctx.createImageData(target.w, target.h);
                  for (let y = 0; y < target.h; y++) {
                    img.data.set(px.subarray((target.h - 1 - y) * target.w * 4, (target.h - y) * target.w * 4), y * target.w * 4);
                  }
                  for (let i = 3; i < img.data.length; i += 4) img.data[i] = 255;
                  ctx.putImageData(img, k * target.w, 0);
                });
                H.png = c.toDataURL("image/png");
              }
            }
            // After the frame the browser takes its texture back.
            if (target.fb) attach(gl, target.fb, null);
          });
        } else {
          H.lit = 0;
          if (H.wanted) { H.wanted = false; H.png = "none"; }
        }
      }
    });
  };
})();
