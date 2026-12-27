//! The junction choice's box for the page (spec 2.2.1 *The junction choice
//! is never covered*): the page's HTML lies over the canvas, so the page
//! itself clears what would touch the arrows (`web/ocw-junction.js`). This
//! side says where they are, in CSS px, every frame – the page takes a
//! silent app for a stopped one.

use bevy::prelude::*;
use ocw_render::junction_clear::JunctionBox;
use ocw_render::menu::InputContext;

/// The box for the page (left, top, right, bottom; CSS px, `s` per logical
/// px of the window), `None` while no choice shows – or the open menu lies
/// over it, which says itself what it hides.
pub fn page_box(junction: &JunctionBox, context: Option<InputContext>, s: f32) -> Option<[f32; 4]> {
    let r = junction
        .rect
        .filter(|_| context != Some(InputContext::Menu))?;
    Some([r.min.x * s, r.min.y * s, r.max.x * s, r.max.y * s])
}

/// What `window.ocwJunction` gets (whole tenths of a px: a box that stands
/// still reads the same).
pub fn page_box_json(b: Option<[f32; 4]>) -> String {
    match b {
        Some(b) => {
            let v = b.map(|v| format!("{v:.1}"));
            format!("[{}]", v.join(","))
        }
        None => "null".into(),
    }
}

#[cfg(target_arch = "wasm32")]
fn tell_page(
    junction: Res<JunctionBox>,
    context: Option<Res<InputContext>>,
    css: Option<Res<crate::pointer_scale::CanvasCss>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut told_none: Local<bool>,
) {
    use wasm_bindgen::JsCast;
    let s = crate::pointer_scale::css_per_logical(
        windows.single().ok(),
        css.as_deref().and_then(|c| c.0),
    );
    let b = page_box(&junction, context.map(|c| *c), s);
    if b.is_none() && *told_none {
        return;
    }
    *told_none = b.is_none();
    if let Some(f) = web_sys::window()
        .and_then(|w| js_sys::Reflect::get(&w, &"ocwJunction".into()).ok())
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
    {
        let _ = f.call1(&wasm_bindgen::JsValue::NULL, &page_box_json(b).into());
    }
}

pub struct JunctionBoxPlugin;

impl Plugin for JunctionBoxPlugin {
    fn build(&self, app: &mut App) {
        #[cfg(target_arch = "wasm32")]
        app.add_systems(Last, tell_page.run_if(resource_exists::<JunctionBox>));
        #[cfg(not(target_arch = "wasm32"))]
        let _ = app;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_gets_the_choice_s_box_in_css_px() {
        let j = JunctionBox {
            rect: Some(Rect::new(400.0, 600.0, 700.0, 780.0)),
            ..default()
        };
        assert_eq!(
            page_box(&j, Some(InputContext::Ride), 0.5),
            Some([200.0, 300.0, 350.0, 390.0])
        );
        assert_eq!(
            page_box_json(page_box(&j, Some(InputContext::Console), 0.5)),
            "[200.0,300.0,350.0,390.0]"
        );
        // Under the open menu there is nothing to tap: the menu's own line
        // names the junction.
        assert_eq!(page_box(&j, Some(InputContext::Menu), 0.5), None);
        assert_eq!(page_box(&JunctionBox::default(), None, 1.0), None);
        assert_eq!(page_box_json(None), "null");
    }
}
