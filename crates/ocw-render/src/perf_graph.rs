//! The performance graph (spec 11.4.2 Q6 (c)): a small frame-time graph
//! under the FPS counter (top right) – the last [`GRAPH_BARS`] frames as
//! bars, green within the target period, yellow up to twice it, red for a
//! hitch – with lines of numbers (p50, p99, 1 % low; hitches a minute; the
//! render counters) over it. The box has one width, the bars'; the text
//! breaks inside it. Off by default: console `perf graph on|off`, setting
//! `display.perf_graph`; the same in both apps, in screenshots only while
//! it is on. The app fills [`PerfGraph`] from its frame-time recorder
//! (`ocw_ui::perf`) while it shows; this module only draws it.

use bevy::prelude::*;

/// Bars drawn (frames).
pub const GRAPH_BARS: usize = 120;
/// The graph's height (px) shows up to this many target periods.
pub const GRAPH_SPAN: f32 = 3.0;
const BAR_W: f32 = 2.0;
const GRAPH_H: f32 = 48.0;
/// The row of bars (px), one pixel between them: single frames stay apart.
const BARS_W: f32 = (BAR_W + 1.0) * GRAPH_BARS as f32 - 1.0;
const PAD_X: f32 = 6.0;
/// The box's width (UI px), whatever the text says.
pub const GRAPH_W: f32 = BARS_W + 2.0 * PAD_X;
const FONT: f32 = 12.0;
/// Characters of a line of the text (the UI font's are 0.6 of its size
/// wide), one to spare: longer lines are broken.
pub const GRAPH_CHARS: usize = (BARS_W / (FONT * 0.6)) as usize - 1;

/// Whether the graph shows, its frames (ms, oldest first), the target
/// period, the hitch threshold and the lines of numbers.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct PerfGraph {
    pub show: bool,
    pub bars: Vec<f32>,
    pub target_ms: f32,
    pub hitch_ms: f32,
    pub text: String,
}

impl Default for PerfGraph {
    fn default() -> Self {
        Self {
            show: false,
            bars: Vec::with_capacity(GRAPH_BARS),
            target_ms: 1000.0 / 60.0,
            hitch_ms: 2000.0 / 60.0,
            text: String::new(),
        }
    }
}

/// A bar's height (px) and colour band: 0 within the target, 1 up to the
/// hitch threshold, 2 a hitch.
pub fn bar(ms: f32, target_ms: f32, hitch_ms: f32) -> (f32, u8) {
    let full = (GRAPH_SPAN * target_ms).max(1.0);
    let h = (ms.max(0.0) / full).min(1.0) * GRAPH_H;
    let band = if ms > hitch_ms {
        2
    } else if ms > target_ms * 1.05 {
        1
    } else {
        0
    };
    (h.max(1.0), band)
}

fn band_colour(band: u8) -> Color {
    match band {
        0 => Color::srgb(0.45, 0.9, 0.4),
        1 => Color::srgb(0.95, 0.85, 0.3),
        _ => Color::srgb(1.0, 0.3, 0.25),
    }
}

/// Marks the graph's node, its text and its bars.
#[derive(Component)]
pub(crate) struct PerfGraphNode;
#[derive(Component)]
pub(crate) struct PerfGraphText;
#[derive(Component, Clone)]
pub(crate) struct PerfGraphBar(usize);

pub struct PerfGraphPlugin;

impl Plugin for PerfGraphPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PerfGraph>()
            .add_systems(Update, update_graph);
    }
}

/// The graph's node, a child of the top-right column (under the network
/// overlay).
pub(crate) fn spawn(parent: &mut ChildSpawnerCommands) {
    parent
        .spawn((
            Node {
                display: Display::None,
                flex_direction: FlexDirection::Column,
                width: px(GRAPH_W),
                flex_shrink: 0.0,
                padding: UiRect::axes(px(PAD_X), px(4)),
                border_radius: BorderRadius::all(px(6)),
                row_gap: px(2),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.7)),
            PerfGraphNode,
        ))
        .with_children(|g| {
            g.spawn((
                Text::new(""),
                TextFont {
                    font_size: FONT.into(),
                    ..default()
                },
                TextColor(Color::srgb(0.85, 0.95, 0.85)),
                PerfGraphText,
            ));
            g.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::FlexEnd,
                column_gap: px(1),
                width: px(BARS_W),
                height: px(GRAPH_H),
                ..default()
            })
            .with_children(|row| {
                for i in 0..GRAPH_BARS {
                    row.spawn((
                        Node {
                            width: px(BAR_W),
                            height: px(1.0),
                            ..default()
                        },
                        BackgroundColor(band_colour(0)),
                        PerfGraphBar(i),
                    ));
                }
            });
        });
}

#[allow(clippy::type_complexity)] // a Bevy system
fn update_graph(
    graph: Res<PerfGraph>,
    mut node: Query<&mut Node, (With<PerfGraphNode>, Without<PerfGraphBar>)>,
    mut text: Query<&mut Text, With<PerfGraphText>>,
    mut bars: Query<(&PerfGraphBar, &mut Node, &mut BackgroundColor), Without<PerfGraphNode>>,
) {
    if !graph.is_changed() {
        return;
    }
    let display = if graph.show {
        Display::Flex
    } else {
        Display::None
    };
    for mut n in &mut node {
        if n.display != display {
            n.display = display;
        }
    }
    if !graph.show {
        return;
    }
    let lines = crate::hud::wrap_hud_lines(&graph.text, GRAPH_CHARS);
    for mut t in &mut text {
        if t.0 != lines {
            t.0.clone_from(&lines);
        }
    }
    // The newest frame at the right.
    let skip = GRAPH_BARS.saturating_sub(graph.bars.len());
    for (b, mut n, mut c) in &mut bars {
        let (h, band) = match b.0.checked_sub(skip).and_then(|i| graph.bars.get(i)) {
            Some(ms) => bar(*ms, graph.target_ms, graph.hitch_ms),
            None => (0.0, 0),
        };
        if n.height != px(h) {
            n.height = px(h);
        }
        let colour = band_colour(band);
        if c.0 != colour {
            c.0 = colour;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_are_coloured_by_the_target() {
        let t = 1000.0 / 60.0;
        assert_eq!(bar(16.0, t, 2.0 * t).1, 0);
        assert_eq!(bar(25.0, t, 2.0 * t).1, 1);
        assert_eq!(bar(40.0, t, 2.0 * t).1, 2);
        // Three periods fill the graph; longer frames are clipped.
        assert!((bar(3.0 * t, t, 2.0 * t).0 - GRAPH_H).abs() < 1e-3);
        assert_eq!(bar(500.0, t, 2.0 * t).0, GRAPH_H);
        assert_eq!(bar(0.0, t, 2.0 * t).0, 1.0);
    }

    /// The node follows the switch; the bars the frames, newest at the
    /// right.
    #[test]
    fn the_graph_shows_the_frames_while_on() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(PerfGraphPlugin)
            .add_systems(Startup, |mut c: Commands| {
                c.spawn(Node::default()).with_children(spawn);
            });
        app.update();
        let display = |app: &mut App| {
            let w = app.world_mut();
            let mut q = w.query_filtered::<&Node, With<PerfGraphNode>>();
            q.single(w).unwrap().display
        };
        assert_eq!(display(&mut app), Display::None);
        {
            let mut g = app.world_mut().resource_mut::<PerfGraph>();
            g.show = true;
            g.bars = vec![16.0, 40.0];
            g.text = "p50 16.0 ms".into();
        }
        app.update();
        assert_eq!(display(&mut app), Display::Flex);
        let w = app.world_mut();
        let mut q = w.query::<(&PerfGraphBar, &Node, &BackgroundColor)>();
        let mut bars: Vec<(usize, Val, Color)> =
            q.iter(w).map(|(b, n, c)| (b.0, n.height, c.0)).collect();
        bars.sort_by_key(|b| b.0);
        assert_eq!(bars.len(), GRAPH_BARS);
        assert_eq!(bars[GRAPH_BARS - 1].2, band_colour(2));
        assert_eq!(bars[GRAPH_BARS - 2].2, band_colour(0));
        assert_eq!(bars[0].1, px(0.0));
        let mut t = w.query_filtered::<&Text, With<PerfGraphText>>();
        assert_eq!(t.single(w).unwrap().0, "p50 16.0 ms");
    }
}
