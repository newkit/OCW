//! The crash panel's breadcrumb (spec 14 Phase 4, 4C *The crash panel*;
//! the user's iPhone, 2026-12-02: "the dressing room still crashes on
//! ios"): the step the app is in – "workshop: page Jersey open,
//! thumbnails 2 rendering, 4 waiting" – handed to the page log's
//! `ocwLog.step` whenever it changes. The page writes it at once with the
//! memory and the last lines; when iOS kills the page in that step, the
//! next load shows "The last visit ended unexpectedly at: …".

use bevy::prelude::*;
use ocw_render::thumbs::Thumbnails;
use ocw_render::workshop::WorkshopView;

/// The step of the workshop now ("" outside it: nothing risky runs).
pub fn workshop_step(v: &WorkshopView, rendering: usize, queued: usize, kept: usize) -> String {
    if !v.open {
        return String::new();
    }
    let mut s = if v.to_workshop.is_some() {
        "dressing room".to_string()
    } else {
        "workshop room".to_string()
    };
    if let Some(p) = &v.page {
        s = "workshop".to_string();
        s += &match &p.title {
            Some(t) => format!(": page {t} open"),
            None => format!(": list {} open", p.tabs.0[p.tabs.1]),
        };
    }
    // The dressing room on arrival (the user's iPhone, 2026-12-02: the
    // page closed 1 – 2 s after the dressing room appeared, nothing
    // selected): "camera flying" while it moves in, then "arrived".
    if v.moving {
        s += ", camera flying";
    } else if v.to_workshop.is_some() && v.page.is_none() {
        s += ": arrived";
    }
    if rendering + queued > 0 {
        s += &format!(", thumbnails {rendering} rendering, {queued} waiting");
    }
    s + &format!(" ({kept} kept)")
}

/// Hands the step to the page whenever it changes.
fn publish_step(
    view: Option<Res<WorkshopView>>,
    thumbs: Option<Res<Thumbnails>>,
    mut last: Local<Option<String>>,
) {
    let (rendering, queued, kept) = thumbs.as_deref().map_or((0, 0, 0), |t| {
        (t.cache.rendering(), t.cache.queued(), t.cache.len())
    });
    let now = view
        .as_deref()
        .map_or_else(String::new, |v| workshop_step(v, rendering, queued, kept));
    if last.as_deref() == Some(now.as_str()) {
        return;
    }
    page_step(&now);
    *last = Some(now);
}

/// `window.ocwLog.step(text)` (no-op natively and without the page log).
fn page_step(text: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        let Some(w) = web_sys::window() else { return };
        let Ok(log) = js_sys::Reflect::get(&w, &"ocwLog".into()) else {
            return;
        };
        if log.is_undefined() || log.is_null() {
            return;
        }
        if let Ok(f) = js_sys::Reflect::get(&log, &"step".into())
            && let Some(f) = f.dyn_ref::<js_sys::Function>()
        {
            let _ = f.call1(&log, &text.into());
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = text;
}

/// The breadcrumb's system (after the workshop wrote its view).
pub struct CrashStepPlugin;

impl Plugin for CrashStepPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Last, publish_step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The steps the crash panel names (spec 4C *The crash panel*): none
    /// outside the workshop; the dressing room, a page, the
    /// flight and the thumbnails under way.
    #[test]
    fn the_steps_name_the_room_the_page_and_the_thumbnails() {
        let mut v = WorkshopView::default();
        assert_eq!(workshop_step(&v, 0, 0, 0), "");
        v.open = true;
        assert_eq!(workshop_step(&v, 0, 0, 3), "workshop room (3 kept)");
        v.to_workshop = Some(false);
        assert_eq!(
            workshop_step(&v, 0, 0, 0),
            "dressing room: arrived (0 kept)"
        );
        v.moving = true;
        assert_eq!(
            workshop_step(&v, 0, 0, 3),
            "dressing room, camera flying (3 kept)"
        );
        v.moving = false;
        v.page = Some(ocw_render::workshop_page::PageView {
            title: Some("Jersey".into()),
            ..Default::default()
        });
        assert_eq!(
            workshop_step(&v, 2, 4, 9),
            "workshop: page Jersey open, thumbnails 2 rendering, 4 waiting (9 kept)"
        );
    }
}
