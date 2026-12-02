//! The network overlay (spec 6.2.1 N12): four small lines under the FPS
//! counter (top right) with what the network does to the ride – the round
//! trip, jitter, loss and the newest snapshot's age; the others' playback
//! delay, how long they are guessed, their largest jump and stops; the own
//! rider's corrections and snaps; the inputs the server applied and
//! missed. Off by default: console `net.overlay on|off`, setting
//! `display.net_overlay`; the same in both apps. The app writes the text
//! ([`NetOverlay::text`], from `ClientCore::net_overlay_text`) while it is
//! shown; this module only draws it.

use bevy::prelude::*;

/// Whether the overlay shows and its text (the app renews it twice a
/// second while shown).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct NetOverlay {
    pub show: bool,
    pub text: String,
}

/// Marks the overlay's node.
#[derive(Component)]
pub(crate) struct NetOverlayNode;

pub struct NetOverlayPlugin;

impl Plugin for NetOverlayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<NetOverlay>()
            .add_systems(Update, update_node);
    }
}

/// The overlay's node, a child of the top-right column (under the FPS
/// counter).
pub(crate) fn bundle() -> impl Bundle {
    (
        Node {
            display: Display::None,
            padding: UiRect::axes(px(8), px(4)),
            border_radius: BorderRadius::all(px(6)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.7)),
        Text::new(""),
        TextFont {
            font_size: 13.0.into(),
            ..default()
        },
        TextColor(Color::srgb(0.75, 0.92, 1.0)),
        NetOverlayNode,
    )
}

fn update_node(
    overlay: Res<NetOverlay>,
    mut node: Query<(&mut Node, &mut Text), With<NetOverlayNode>>,
) {
    if !overlay.is_changed() {
        return;
    }
    for (mut n, mut t) in &mut node {
        let display = if overlay.show && !overlay.text.is_empty() {
            Display::Flex
        } else {
            Display::None
        };
        if n.display != display {
            n.display = display;
        }
        if overlay.show && t.0 != overlay.text {
            t.0.clone_from(&overlay.text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The node follows the switch and shows the app's text; empty text
    /// (no network numbers yet) hides it.
    #[test]
    fn the_overlay_shows_the_apps_text_while_on() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(NetOverlayPlugin)
            .add_systems(Startup, |mut c: Commands| {
                c.spawn(bundle());
            });
        app.update();
        let shown = |app: &mut App| {
            let w = app.world_mut();
            let mut q = w.query_filtered::<(&Node, &Text), With<NetOverlayNode>>();
            let (n, t) = q.single(w).unwrap();
            (n.display, t.0.clone())
        };
        assert_eq!(shown(&mut app).0, Display::None);
        {
            let mut o = app.world_mut().resource_mut::<NetOverlay>();
            o.show = true;
            o.text = "net  rtt 40 ms".into();
        }
        app.update();
        assert_eq!(shown(&mut app), (Display::Flex, "net  rtt 40 ms".into()));
        app.world_mut().resource_mut::<NetOverlay>().show = false;
        app.update();
        assert_eq!(shown(&mut app).0, Display::None);
    }
}
