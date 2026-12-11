//! The browser's side of the frame profile (spec 14I *Profiling*;
//! [`ocw_ui::profile`] measures and writes the `prof` lines to the page
//! log, the same as the desktop). On by default in the WebXR build
//! (`vrprofile=0` turns it off), `vrprofile=1` turns it on in the others;
//! `vrprofile=sweep` also turns parts of the scene off one after the other.
//! `noplants=1`, `nobuildings=1`, `noriders=1`, `notraffic=1`, `nofar=1`,
//! `renderscale=0.5` (and the bisect switch `noshadow=1`) turn one part off
//! for the visit. `web/ocw-profile.js` counts the GL draw calls and
//! triangles per pass, times the GPU where the browser has
//! `EXT_disjoint_timer_query_webgl2`, and times the copy into the XR layer.

use bevy::prelude::*;
use ocw_client::profile::Options;
use ocw_ui::profile::{ProfileHost, ProfilePlugin};

/// The profile as the browser app adds it.
pub fn plugin(options: Options) -> ProfilePlugin {
    ProfilePlugin {
        options,
        host: ProfileHost {
            vr_build: cfg!(feature = "webxr"),
            in_vr,
            frame: page::frame,
            take: page::take,
            scale: page::scale,
            // The canvas's pixel ratio, in VR the views' viewport.
            can_scale: |_| true,
        },
    }
}

fn in_vr(world: &World) -> bool {
    #[cfg(feature = "webxr")]
    {
        world
            .get_resource::<crate::webxr::WebXr>()
            .is_some_and(|x| x.state.in_session())
    }
    #[cfg(not(feature = "webxr"))]
    {
        let _ = world;
        false
    }
}

/// `web/ocw-profile.js`.
mod page {
    use ocw_client::profile::GlWindow;
    use ocw_ui::profile::HostFrame;

    #[cfg(target_arch = "wasm32")]
    mod js {
        use wasm_bindgen::prelude::*;

        #[wasm_bindgen]
        extern "C" {
            #[wasm_bindgen(js_namespace = ["window", "ocwProfile"], catch)]
            pub fn frame() -> Result<String, JsValue>;
            #[wasm_bindgen(js_namespace = ["window", "ocwProfile"], catch)]
            pub fn take() -> Result<String, JsValue>;
            #[wasm_bindgen(js_namespace = ["window", "ocwProfile"], js_name = setScale, catch)]
            pub fn set_scale(scale: f64) -> Result<(), JsValue>;
        }
    }

    /// The last frame's counts: "copy_ms draws triangles".
    pub fn frame() -> HostFrame {
        #[cfg(target_arch = "wasm32")]
        {
            let text = js::frame().unwrap_or_default();
            let mut n = text.split(' ').map(|v| v.parse::<f64>().unwrap_or(0.0));
            HostFrame {
                copy_ms: n.next().unwrap_or(0.0) as f32,
                draws: n.next().unwrap_or(0.0) as u32,
                tris: n.next().unwrap_or(0.0) as u64,
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        HostFrame::default()
    }

    /// The counts per pass since the last call.
    pub fn take() -> Option<GlWindow> {
        #[cfg(target_arch = "wasm32")]
        {
            serde_json::from_str(&js::take().ok()?).ok()
        }
        #[cfg(not(target_arch = "wasm32"))]
        None
    }

    /// The XR viewports' scale (`XRView.requestViewportScale`); `touched`:
    /// it was changed, so 1 must be asked for too.
    pub fn scale(scale: f32, touched: bool) {
        #[cfg(target_arch = "wasm32")]
        if touched {
            let _ = js::set_scale(f64::from(scale));
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = (scale, touched);
    }
}
