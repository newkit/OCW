//! Junction overlay in free ride (spec §2.2.1): a fan of arrows at the
//! lower centre of the screen, one per exit at its real turn angle; the
//! selected one highlighted (solid green once locked), with the distance
//! to the junction, the street name and icons for dead end, unpaved and
//! steep climb.

use bevy::prelude::*;
use bevy::text::Justify;

use crate::hud::RideKeys;
use crate::touch_hud::TouchHud;
use crate::{JunctionView, RideView};

pub struct JunctionPlugin;

impl Plugin for JunctionPlugin {
    fn build(&self, app: &mut App) {
        crate::junction_clear::plugin(app);
        app.add_systems(Startup, (spawn_overlay, crate::junction_clear::spawn_strip))
            .add_systems(
                Update,
                (
                    // With the navi's layout: the picker and the full navi
                    // never share a frame on an upright phone.
                    update_overlay.after(crate::navi_map::MapFitSet),
                    update_notice,
                    place_notice,
                    place_fan,
                    crate::junction_clear::update_strip,
                ),
            );
    }
}

/// Overlay size and the arrows' pivot in UI px (spec 2.2.1 *The junction
/// way picker*, 2026-12-20: larger for touch – 300 × 182 with arms of
/// 92 px, was 300 × 160 with 82 px; the street line moved to the top so
/// the lower arms – sharp turns, a way back – have room under the pivot;
/// not taller, so the photo preview keeps its room on small windows).
const WIDTH: f32 = 300.0;
const HEIGHT: f32 = 182.0;
const PIVOT_Y: f32 = 116.0;
const ARROW_LEN: f32 = 92.0;
/// The arms pointing down (sharp turns, a way back) are this much of an
/// arm.
const DOWN_ARM: f32 = 0.7;

/// The overlay appears within this distance, or within [`LOOKAHEAD_S`] of
/// riding, whichever is larger (spec 2.2.1).
pub const LOOKAHEAD_M: f64 = 150.0;
pub const LOOKAHEAD_S: f64 = 10.0;

/// How far before a junction the overlay appears at `speed` (m/s).
pub fn lookahead_m(speed: f64) -> f64 {
    LOOKAHEAD_M.max(LOOKAHEAD_S * speed)
}

/// The overlay's distance from the window's bottom (px).
const BOTTOM: f32 = 6.0;
/// Room kept to the bottom-left column (the elevation profile) and to the
/// window's right edge when the fan moves aside (UI px).
const SIDE_GAP: f32 = 8.0;
const RIGHT_EDGE: f32 = 4.0;

/// The symbolic directions the arms are drawn in (degrees, clockwise from
/// straight up): sharp left, left, half left, straight, half right, right,
/// sharp right, and straight down for a way back (spec 2.2.1, user
/// 2026-12-20: "they don't have to use the exact angle, just be
/// symbolically correct").
pub const SLOT_DEG: f64 = 45.0;
/// A slot this close to ±180° is the way back (the U-turn arm).
const BACK_DEG: f64 = 179.0;

/// Where each exit's arm is drawn (degrees, clockwise from straight up;
/// `angles_deg` are the real turn angles, leftmost first, as in
/// [`JunctionView::exits`]): each exit snaps to one of the eight 45°
/// directions ([`SLOT_DEG`]) – left ones to the left, straight on up,
/// right ones to the right, a way back down –, no two on the same one,
/// the order around the junction kept, the real angles as near as that
/// allows (least squares). So arms 10° apart in reality are 45° apart on
/// screen. More than eight exits (never seen) spread evenly.
pub fn fan_slots(angles_deg: &[f64]) -> Vec<f64> {
    let n = angles_deg.len();
    if n == 0 {
        return Vec::new();
    }
    if n > 8 {
        let step = 300.0 / (n - 1) as f64;
        return (0..n).map(|i| -150.0 + step * i as f64).collect();
    }
    // The circular difference of slot k (k × 45°) to angle a.
    let cost = |k: i32, a: f64| {
        let d = (f64::from(k) * SLOT_DEG - a + 540.0).rem_euclid(360.0) - 180.0;
        d * d
    };
    // Strictly increasing slots in lo..=hi (±4 is the same place, down,
    // so one range holds -4, the other 4): a small dynamic programme.
    let best = |lo: i32, hi: i32| -> Option<(f64, Vec<i32>)> {
        let m = (hi - lo + 1) as usize;
        if n > m {
            return None;
        }
        // table[i][s]: least cost of exits 0..=i with exit i at slot lo + s.
        let mut table = vec![vec![f64::INFINITY; m]; n];
        let mut from = vec![vec![0usize; m]; n];
        for (s, c) in table[0].iter_mut().enumerate() {
            *c = cost(lo + s as i32, angles_deg[0]);
        }
        for i in 1..n {
            let mut run = (f64::INFINITY, 0usize);
            for s in 1..m {
                if table[i - 1][s - 1] < run.0 {
                    run = (table[i - 1][s - 1], s - 1);
                }
                table[i][s] = run.0 + cost(lo + s as i32, angles_deg[i]);
                from[i][s] = run.1;
            }
        }
        let (mut s, total) = table[n - 1]
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(b.1))
            .map(|(s, c)| (s, *c))?;
        let mut out = vec![0; n];
        for i in (0..n).rev() {
            out[i] = lo + s as i32;
            s = from[i][s];
        }
        Some((total, out))
    };
    let pick = match (best(-3, 4), best(-4, 3)) {
        (Some(a), Some(b)) => {
            if b.0 < a.0 {
                b.1
            } else {
                a.1
            }
        }
        (Some(a), None) | (None, Some(a)) => a.1,
        (None, None) => return Vec::new(),
    };
    pick.into_iter().map(|k| f64::from(k) * SLOT_DEG).collect()
}

/// The exit drawn straight down (the way back), if any.
pub fn back_exit(slots: &[f64]) -> Option<usize> {
    slots.iter().position(|s| s.abs() >= BACK_DEG)
}

/// The exit `steps` exits clockwise (negative: counterclockwise) around
/// the junction from `current`, on the symbolic fan `slots` (spec 2.2.1,
/// 2026-12-20: the left key / button turns the choice counterclockwise,
/// the right one clockwise). It wraps around: clockwise past the
/// rightmost exit comes the leftmost, counterclockwise past the leftmost
/// the rightmost. The way back (the arm drawn down) is left out of the
/// turn – a key never sends the rider back by passing through it – unless
/// it is the only other way; a tap still chooses it.
pub fn rotate_exit(slots: &[f64], current: usize, steps: i32) -> usize {
    let n = slots.len();
    if n == 0 {
        return 0;
    }
    let back = back_exit(slots).filter(|_| n > 2);
    let mut i = current.min(n - 1);
    for _ in 0..steps.unsigned_abs() {
        loop {
            i = if steps > 0 {
                (i + 1) % n
            } else {
                (i + n - 1) % n
            };
            if Some(i) != back || i == current {
                break;
            }
        }
    }
    i
}

/// Where the fan is on a window of `window` logical px with the HUD scale
/// `ui_scale` (Bevy's `UiScale`): its rectangle, the arrows' pivot (all
/// in logical px) and the arrows' length. Touch taps on the arrows choose
/// the exit (spec §3.2.3 Q5); this is the layout that is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FanGeometry {
    pub min: Vec2,
    pub max: Vec2,
    pub pivot: Vec2,
    pub arrow_len: f32,
}

/// The width left of the fan moved all the way right, in a UI area `w` UI
/// px wide.
pub(crate) fn room_beside_fan(w: f32) -> f32 {
    w - RIGHT_EDGE - WIDTH - SIDE_GAP
}

/// The fan's box in UI px on a UI area of `window` UI px: bottom centre,
/// or – where it would cover the elevation profile's box (`left`, UI px;
/// a phone in portrait) – right of it, as far as the window allows. It
/// moves only when the navigation map, right of it, keeps room
/// (`crate::navi_map::fit_map`'s least map), or has none anyway: on a
/// small desktop window with a large HUD the fan stays in the centre (the
/// map keeps its corner; the fan shows only near a junction).
pub fn fan_box(window: Vec2, left: Option<Rect>) -> Rect {
    let (w, h) = (window.x, window.y);
    let mut min = Vec2::new(w / 2.0 - WIDTH / 2.0, h - BOTTOM - HEIGHT);
    if let Some(l) = left
        && l.max.y > min.y
        && l.min.y < h - BOTTOM
        && l.max.x + SIDE_GAP > min.x
        && l.min.x < min.x + WIDTH
    {
        let moved = (l.max.x + SIDE_GAP).min(w - RIGHT_EDGE - WIDTH).max(min.x);
        // The room a map right of a fan ending at `x` has.
        let map_room = |x: f32| {
            use crate::navi_map::{GAP_PX, MAP_MIN_W, RIGHT_PX, bezel_extra};
            w - RIGHT_PX - (x + GAP_PX) - bezel_extra().x >= MAP_MIN_W
        };
        if map_room(moved + WIDTH) || !map_room(min.x + WIDTH) {
            min.x = moved;
        }
    }
    Rect::from_corners(min, min + Vec2::new(WIDTH, HEIGHT))
}

pub fn fan_geometry(window: Vec2, ui_scale: f32) -> FanGeometry {
    fan_geometry_beside(window, ui_scale, None)
}

/// [`fan_geometry`] with the elevation profile's box (`left`, logical px
/// in the same space as `window`) kept clear ([`fan_box`]).
pub fn fan_geometry_beside(window: Vec2, ui_scale: f32, left: Option<Rect>) -> FanGeometry {
    let s = ui_scale.max(0.1);
    let left = left.map(|l| Rect::from_corners(l.min / s, l.max / s));
    let b = fan_box(window / s, left);
    FanGeometry {
        min: b.min * s,
        max: b.max * s,
        pivot: Vec2::new(b.min.x + WIDTH / 2.0, b.min.y + PIVOT_Y) * s,
        arrow_len: ARROW_LEN * s,
    }
}

impl FanGeometry {
    /// The geometry of the fan drawn in the box `min` – `max`.
    pub fn of_box(b: Rect) -> Self {
        let s = b.width() / WIDTH;
        Self {
            min: b.min,
            max: b.max,
            pivot: b.min + Vec2::new(WIDTH / 2.0, PIVOT_Y) * s,
            arrow_len: ARROW_LEN * s,
        }
    }

    /// A point on the arm drawn in the direction `slot` ([`fan_slots`]),
    /// two thirds out: where a finger meets it.
    pub fn on_arm(&self, slot: f64) -> Vec2 {
        let len = if slot.abs() > 120.0 { DOWN_ARM } else { 1.0 };
        let (sin, cos) = (slot as f32).to_radians().sin_cos();
        self.pivot + Vec2::new(sin, -cos) * self.arrow_len * len * 0.67
    }
}

#[derive(Component)]
pub(crate) struct Overlay;

#[derive(Component)]
struct Fan;

#[derive(Component)]
struct Label;

/// The exit keys above the fan (spec 3.2.5: "Del/Q  < exit >  PgDn/E").
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct KeyHint;

#[derive(Component)]
struct NoticeText;

/// The exit keys over the fan now: "" where the rider steers by touch or
/// has no keyboard in use ([`TouchHud::key_hints`]; a tap on an arrow
/// chooses it).
pub fn exit_keys<'a>(keys: Option<&'a RideKeys>, touch: Option<&TouchHud>) -> &'a str {
    match keys {
        _ if touch.is_some_and(|t| !t.key_hints()) => "",
        Some(k) => &k.junction,
        None => crate::hud::JUNCTION_KEYS,
    }
}

/// The exit keys' font and their gap to the fan (UI px).
const HINT_FONT: f32 = 14.0;
const HINT_GAP: f32 = 2.0;

/// The height the exit keys `text` take over the fan (UI px; 0: none):
/// the navi above the fan keeps clear of it on a phone
/// ([`crate::navi_map::fit_map_compact`]).
pub fn hint_height(text: &str) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let wide = text.chars().count() as f32 * HINT_FONT * crate::navi_unit::EM;
    HINT_GAP + (wide / WIDTH).ceil() * HINT_FONT * 1.2
}

/// The notice's box (hidden while there is no notice).
#[derive(Component)]
struct NoticeBox;

/// The notice's row (placed under the bike computer's panel).
#[derive(Component)]
struct NoticeRow;

/// The gap between the bike computer's panel and the notice (px).
const NOTICE_GAP_PX: f32 = 8.0;

/// Where the notice starts (UI px from the top): under the bike computer's
/// panel (`panel_bottom`, UI px; `None` while the HUD is hidden or not laid
/// out yet), never higher than [`NOTICE_TOP_PX`]. The panel grows with the
/// damage widget, always shown while damage is on (spec 14 Phase 12F): a
/// fixed place ran over its meters and labels.
pub fn notice_top(panel_bottom: Option<f32>) -> f32 {
    panel_bottom.map_or(NOTICE_TOP_PX, |b| (b + NOTICE_GAP_PX).max(NOTICE_TOP_PX))
}

/// Where the notice box starts (px from the top): below the bike
/// computer's panel with the damage widget (about 220 px), never over it.
pub const NOTICE_TOP_PX: f32 = 240.0;
/// The notice's shadow offset (px): small, so the text never reads as a
/// doubled, garbled line (it did at Bevy's default 4 px over a light sky).
pub const NOTICE_SHADOW_PX: f32 = 1.5;

fn spawn_overlay(mut commands: Commands) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                bottom: px(BOTTOM),
                left: percent(50),
                margin: UiRect::left(px(-WIDTH / 2.0)),
                width: px(WIDTH),
                height: px(HEIGHT),
                border_radius: BorderRadius::all(px(10)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.3)),
            Visibility::Hidden,
            Overlay,
            crate::junction_clear::JunctionPart,
        ))
        .with_children(|o| {
            o.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    top: px(0),
                    width: px(WIDTH),
                    height: px(HEIGHT),
                    ..default()
                },
                Fan,
            ));
            // The street line at the top (the lower arms take the bottom).
            o.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    width: px(WIDTH),
                    top: px(4),
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                children![(
                    Text::new(""),
                    TextFont {
                        font_size: 16.0.into(),
                        ..default()
                    },
                    TextColor(Color::WHITE),
                    TextLayout::justify(Justify::Center),
                    Label,
                )],
            ));
            // The exit keys just above the fan, while the choice is open.
            o.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    width: px(WIDTH),
                    bottom: px(HEIGHT + HINT_GAP),
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                children![(
                    Text::new(""),
                    TextFont {
                        font_size: HINT_FONT.into(),
                        ..default()
                    },
                    TextColor(Color::srgba(0.95, 0.95, 0.95, 0.85)),
                    TextShadow::default(),
                    TextLayout::justify(Justify::Center),
                    KeyHint,
                )],
            ));
        });
    // Notices ("Dead end in 800 m", "U-turn", "Crash! …") below the HUD
    // panel, on a dark box so they read over any sky.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: px(NOTICE_TOP_PX),
                left: px(0),
                right: px(0),
                justify_content: JustifyContent::Center,
                ..default()
            },
            NoticeRow,
        ))
        .with_children(|row| {
            row.spawn((
                Node {
                    display: Display::None,
                    padding: UiRect::axes(px(14), px(6)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.6)),
                NoticeBox,
            ))
            .with_child((
                Text::new(""),
                TextFont {
                    font_size: 22.0.into(),
                    ..default()
                },
                TextColor(Color::srgb(1.0, 0.85, 0.3)),
                TextShadow {
                    offset: Vec2::splat(NOTICE_SHADOW_PX),
                    ..default()
                },
                NoticeText,
            ));
        });
}

/// The line under the arrows: distance, street of the selected exit, icons.
pub fn label(j: &JunctionView, units: crate::hud::Units) -> String {
    let e = &j.exits[j.selected];
    let mut s = if j.distance_m > 0.5 {
        format!("{}  {}", units.short_text(j.distance_m), e.name)
    } else {
        e.name.clone()
    };
    for (on, icon) in [
        (e.not_built, "not built yet"),
        (e.dead_end && !e.not_built, "dead end"),
        (e.unpaved, "unpaved"),
        (e.steep, "steep"),
    ] {
        if on {
            s.push_str(&format!("  [{icon}]"));
        }
    }
    match j.route {
        Some(r) if r == j.selected => s.push_str("  [route]"),
        Some(_) => s.push_str("  [leaves the route]"),
        None => {}
    }
    s
}

/// Colour of the route's arrow when another exit is selected.
const ROUTE_COLOUR: Color = Color::srgb(0.3, 0.75, 1.0);

/// Colour and width of exit `i`'s arrow: selected (green when locked,
/// yellow before; on a route ride the route's arrow is blue, and so is the
/// selected one while it is the route's), others grey; dead ends reddish.
pub fn arrow_style(j: &JunctionView, i: usize) -> (Color, f32) {
    let e = &j.exits[i];
    let on_route = j.route == Some(i);
    if i == j.selected {
        let c = if j.locked {
            Color::srgb(0.2, 0.95, 0.35)
        } else if on_route {
            ROUTE_COLOUR
        } else {
            Color::srgb(1.0, 0.9, 0.25)
        };
        (c, 16.0)
    } else {
        let (c, w) = if on_route {
            (ROUTE_COLOUR.with_alpha(0.85), 13.0)
        } else if e.not_built {
            // Out of the built world: dimmed (spec 4.7.5 W3 (a)).
            (Color::srgba(0.6, 0.6, 0.62, 0.55), 9.0)
        } else if e.dead_end {
            (Color::srgba(0.95, 0.4, 0.35, 0.8), 11.0)
        } else {
            (Color::srgba(0.85, 0.85, 0.85, 0.7), 11.0)
        };
        // Locked: the choice is fixed, the other arms fade back.
        if j.locked {
            (c.with_alpha(c.alpha() * 0.4), w * 0.8)
        } else {
            (c, w)
        }
    }
}

/// One arrow of the fan: (drawn direction in degrees, selected, locked, dead end or
/// out of the built world, the route's).
type FanArrow = (i32, bool, bool, (bool, bool), bool);

/// What the fan shows (to respawn the arrows only when it changes).
fn fan_key(j: &JunctionView) -> Vec<FanArrow> {
    j.exits
        .iter()
        .enumerate()
        .zip(fan_slots(
            &j.exits.iter().map(|e| e.angle_deg).collect::<Vec<_>>(),
        ))
        .map(|((i, e), slot)| {
            (
                slot.round() as i32,
                i == j.selected,
                j.locked,
                (e.dead_end, e.not_built),
                j.route == Some(i),
            )
        })
        .collect()
}

/// Moves the notice under the bike computer's panel ([`notice_top`]).
fn place_notice(
    show: Option<Res<crate::hud::ShowHud>>,
    panel: Query<(&ComputedNode, &UiGlobalTransform), With<crate::hud::HudTopPanel>>,
    mut row: Query<&mut Node, With<NoticeRow>>,
) {
    let bottom = panel
        .single()
        .ok()
        .filter(|_| show.is_none_or(|s| s.0))
        .filter(|(c, _)| c.size().y > 0.0)
        .map(|(c, t)| (t.translation.y + c.size().y * 0.5) * c.inverse_scale_factor());
    let want = px(notice_top(bottom));
    for mut n in &mut row {
        if n.top != want {
            n.top = want;
        }
    }
}

/// Moves the fan right of the elevation profile where the bottom centre
/// would cover it ([`fan_box`]: a phone in portrait, a large HUD).
#[allow(clippy::type_complexity)] // a Bevy system: disjoint UI queries
fn place_fan(
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    safe: Option<Res<crate::safe_area::SafeArea>>,
    scale: Option<Res<UiScale>>,
    profile: Query<
        (
            Entity,
            &ComputedNode,
            &UiGlobalTransform,
            &InheritedVisibility,
        ),
        (With<crate::hud::ProfilePanel>, Without<Overlay>),
    >,
    made_way: Res<crate::junction_clear::MadeWay>,
    mut overlay: Query<&mut Node, With<Overlay>>,
) {
    let (Ok(window), Ok(mut node)) = (windows.single(), overlay.single_mut()) else {
        return;
    };
    let k = scale.map_or(1.0, |s| s.0).max(0.1);
    let win = crate::safe_area::ui_area(window, safe.as_deref()).1 / k;
    let left = profile
        .iter()
        // (Hidden for the fan itself: its place still counts, else the fan
        // would jump to and fro.)
        .find(|(e, c, _, v)| (v.get() || made_way.contains(*e)) && c.size().x > 0.0)
        .map(|(_, c, t, _)| {
            let inv = c.inverse_scale_factor();
            let centre = t.translation * inv;
            let half = c.size() * inv * 0.5;
            Rect::from_corners(centre - half, centre + half)
        });
    let b = fan_box(win, left);
    let (l, m) = (px(b.min.x), UiRect::ZERO);
    if node.left != l || node.margin != m {
        node.left = l;
        node.margin = m;
    }
}

/// The notice line and its box (hidden without a notice).
fn update_notice(
    view: Res<RideView>,
    mut notice: Query<&mut Text, With<NoticeText>>,
    mut notice_box: Query<&mut Node, With<NoticeBox>>,
) {
    // In the pen a separate notice would cover the event's start time.
    // Keep the text available to the bike computer, draw it only once here.
    let want = view
        .notice
        .as_deref()
        .filter(|line| {
            !view.event.as_ref().is_some_and(|event| {
                event.results.is_none() && event.lines.iter().any(|message| message == *line)
            })
        })
        .unwrap_or_default();
    if let Ok(mut t) = notice.single_mut()
        && t.0 != want
    {
        t.0 = want.to_owned();
    }
    if let Ok(mut n) = notice_box.single_mut() {
        let d = if want.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if n.display != d {
            n.display = d;
        }
    }
}

/// The fan's street line and its key hint (two texts of one overlay).
type LabelText<'w, 's> =
    Query<'w, 's, &'static mut Text, (With<Label>, Without<NoticeText>, Without<KeyHint>)>;
type HintText<'w, 's> =
    Query<'w, 's, &'static mut Text, (With<KeyHint>, Without<NoticeText>, Without<Label>)>;

#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn update_overlay(
    mut commands: Commands,
    view: Res<RideView>,
    mut overlay: Query<&mut Visibility, With<Overlay>>,
    fan: Query<Entity, With<Fan>>,
    mut label_text: LabelText,
    mut hint_text: HintText,
    mut shown: Local<Option<Vec<FanArrow>>>,
    hud: Option<Res<crate::hud::ShowHud>>,
    keys: Option<Res<RideKeys>>,
    touch: Option<Res<TouchHud>>,
    units: Option<Res<crate::hud::Units>>,
) {
    let (Ok(mut vis), Ok(fan)) = (overlay.single_mut(), fan.single()) else {
        return;
    };
    // `hud off` hides the fan too (clean pictures and videos).
    let hud_off = hud.is_some_and(|h| !h.0);
    let Some(j) = view.junction.as_ref().filter(|_| !hud_off) else {
        vis.set_if_neq(Visibility::Hidden);
        *shown = None;
        return;
    };
    vis.set_if_neq(Visibility::Inherited);
    if let Ok(mut t) = label_text.single_mut() {
        let l = label(j, units.map_or_else(Default::default, |u| *u));
        if t.0 != l {
            t.0 = l;
        }
    }
    if let Ok(mut t) = hint_text.single_mut() {
        // Not once locked (nothing to choose).
        let hint = if j.locked {
            String::new()
        } else {
            exit_keys(keys.as_deref(), touch.as_deref()).to_string()
        };
        if t.0 != hint {
            t.0 = hint;
        }
    }
    let key = fan_key(j);
    if shown.as_ref() == Some(&key) {
        return;
    }
    *shown = Some(key);
    commands.entity(fan).despawn_children();
    let centre = WIDTH / 2.0;
    let slots = fan_slots(&j.exits.iter().map(|e| e.angle_deg).collect::<Vec<_>>());
    let back = back_exit(&slots);
    commands.entity(fan).with_children(|f| {
        // The rider's own way in: a short stub below the pivot (not under
        // an arm drawn down, a way back).
        if back.is_none() {
            f.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(centre - 5.0),
                    top: px(PIVOT_Y),
                    width: px(10),
                    height: px(20),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.85, 0.85, 0.85, 0.7)),
            ));
        }
        for (i, slot) in slots.iter().enumerate() {
            let (colour, w) = arrow_style(j, i);
            let l = ARROW_LEN;
            // The arms pointing down are shorter (the room under the
            // pivot).
            let tip = if slot.abs() > 120.0 {
                l - l * DOWN_ARM
            } else {
                0.0
            };
            f.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(centre - l),
                    top: px(PIVOT_Y - l),
                    width: px(2.0 * l),
                    height: px(2.0 * l),
                    ..default()
                },
                // Clockwise = to the right, like the turn angle; the
                // symbolic direction, not the real angle.
                UiTransform::from_rotation(Rot2::degrees(*slot as f32)),
                // The selected arrow on top.
                ZIndex(i32::from(i == j.selected)),
            ))
            .with_children(|a| {
                a.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(l - w / 2.0),
                        top: px(tip + 22.0),
                        width: px(w),
                        height: px(l - tip - 22.0),
                        ..default()
                    },
                    BackgroundColor(colour),
                ));
                a.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(l - w * 1.2),
                        top: px(tip + 12.0),
                        width: px(w * 2.4),
                        height: px(w * 2.4),
                        ..default()
                    },
                    UiTransform::from_rotation(Rot2::degrees(45.0)),
                    BackgroundColor(colour),
                ));
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExitView;

    /// Regression (K4 / K5 screenshots): the crash line looked doubled –
    /// Bevy's default 4 px shadow under yellow text on a light sky, partly
    /// under the HUD panel. Now one line on a dark box below the panel,
    /// a hair of shadow, and no box without a notice.
    #[test]
    fn wild_denial_in_the_race_panel_does_not_cover_the_start_time() {
        let mut app = App::new();
        let mut view = RideView::new(ocw_world::Route::test_loop());
        let denial = "Wild mode is disabled by the event host".to_owned();
        view.notice = Some(denial.clone());
        view.event = Some(crate::EventView {
            lines: vec!["Start in 0:45".into(), denial],
            ..default()
        });
        app.add_plugins(MinimalPlugins)
            .insert_resource(view)
            .add_plugins(JunctionPlugin);
        app.update();
        let shown = |app: &mut App| {
            let w = app.world_mut();
            w.query_filtered::<&Node, With<NoticeBox>>()
                .single(w)
                .unwrap()
                .display
        };
        assert_eq!(shown(&mut app), Display::None);
        app.world_mut().resource_mut::<RideView>().notice = Some("Disconnected".into());
        app.update();
        assert_eq!(shown(&mut app), Display::Flex);
    }

    #[test]
    fn the_notice_is_one_line_on_a_box_below_the_hud() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(RideView::new(ocw_world::Route::test_loop()))
            .add_plugins(JunctionPlugin);
        app.update();
        let state = |app: &mut App| {
            let w = app.world_mut();
            let shown = w
                .query_filtered::<&Node, With<NoticeBox>>()
                .single(w)
                .unwrap()
                .display;
            let (text, shadow) = w
                .query_filtered::<(&Text, &TextShadow), With<NoticeText>>()
                .single(w)
                .map(|(t, s)| (t.0.clone(), s.offset))
                .unwrap();
            (shown, text, shadow)
        };
        assert_eq!(state(&mut app).0, Display::None);
        app.world_mut().resource_mut::<RideView>().notice =
            Some("Crash! (wheel touch) - back on the bike in 3.4 s".into());
        app.update();
        let (shown, text, shadow) = state(&mut app);
        assert_eq!(shown, Display::Flex);
        assert_eq!(text, "Crash! (wheel touch) - back on the bike in 3.4 s");
        assert!(shadow.x <= 2.0 && shadow.y <= 2.0, "{shadow:?}");
        let w = app.world_mut();
        assert_eq!(
            w.query_filtered::<&Text, With<NoticeText>>()
                .iter(w)
                .count(),
            1,
            "one notice text"
        );
        app.world_mut().resource_mut::<RideView>().notice = None;
        app.update();
        assert_eq!(state(&mut app).0, Display::None);
    }

    /// Regression (spec 14 Phase 12F, 2026-11-19 screenshots): with the
    /// damage widget always shown the bike computer's panel reaches below
    /// 240 px, and the puncture notice ran over the widget's words. The
    /// notice now starts under the panel (never higher than before).
    #[test]
    fn the_notice_moves_under_a_taller_hud_panel() {
        assert_eq!(notice_top(None), NOTICE_TOP_PX);
        assert_eq!(notice_top(Some(150.0)), NOTICE_TOP_PX, "a short panel");
        assert_eq!(notice_top(Some(296.0)), 296.0 + NOTICE_GAP_PX);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(RideView::new(ocw_world::Route::test_loop()))
            .insert_resource(crate::hud::ShowHud(true))
            .add_plugins(JunctionPlugin);
        app.update();
        // A laid-out panel 284 px high whose centre is at 154 px (from 12
        // to 296 px), at a scale factor of 1.
        let computed = ComputedNode {
            size: Vec2::new(820.0, 284.0),
            inverse_scale_factor: 1.0,
            ..default()
        };
        app.world_mut().spawn((
            crate::hud::HudTopPanel,
            computed,
            UiGlobalTransform::from_translation(Vec2::new(422.0, 154.0)),
        ));
        app.update();
        let top = |app: &mut App| {
            let w = app.world_mut();
            w.query_filtered::<&Node, With<NoticeRow>>()
                .single(w)
                .unwrap()
                .top
        };
        assert_eq!(top(&mut app), px(296.0 + NOTICE_GAP_PX));
        // With the HUD off the notice goes back to its place.
        app.world_mut().resource_mut::<crate::hud::ShowHud>().0 = false;
        app.update();
        assert_eq!(top(&mut app), px(NOTICE_TOP_PX));
    }

    /// Regression (drone videos, 2026-11-17): the fan stayed on screen
    /// with `hud off`.
    #[test]
    fn hud_off_hides_the_fan() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(RideView::new(ocw_world::Route::test_loop()))
            .insert_resource(crate::hud::ShowHud(true))
            .add_plugins(JunctionPlugin);
        app.world_mut().resource_mut::<RideView>().junction = Some(view());
        app.update();
        app.update();
        let vis = |app: &mut App| {
            let w = app.world_mut();
            *w.query_filtered::<&Visibility, With<Overlay>>()
                .single(w)
                .unwrap()
        };
        assert_eq!(vis(&mut app), Visibility::Inherited);
        app.world_mut().resource_mut::<crate::hud::ShowHud>().0 = false;
        app.update();
        assert_eq!(vis(&mut app), Visibility::Hidden);
        app.world_mut().resource_mut::<crate::hud::ShowHud>().0 = true;
        app.update();
        assert_eq!(vis(&mut app), Visibility::Inherited);
    }

    fn view() -> JunctionView {
        let exit = |angle: f64, name: &str| ExitView {
            angle_deg: angle,
            name: name.into(),
            dead_end: false,
            unpaved: false,
            steep: false,
            not_built: false,
        };
        JunctionView {
            distance_m: 84.6,
            exits: vec![
                exit(-90.0, "Feldweg"),
                ExitView {
                    dead_end: true,
                    steep: true,
                    ..exit(2.0, "Talstrasse")
                },
                exit(95.0, "Landstrasse"),
            ],
            selected: 1,
            default: 2,
            locked: false,
            route: None,
        }
    }

    #[test]
    fn route_rides_mark_the_route_exit_and_leaving_it() {
        let mut j = view();
        j.route = Some(2);
        j.default = 2;
        assert!(
            label(&j, crate::hud::Units::Metric).ends_with("[leaves the route]"),
            "{}",
            label(&j, crate::hud::Units::Metric)
        );
        let (route_arrow, _) = arrow_style(&j, 2);
        let (plain, _) = arrow_style(&j, 0);
        assert_ne!(route_arrow, plain);
        j.selected = 2;
        assert!(label(&j, crate::hud::Units::Metric).ends_with("[route]"));
        assert_eq!(arrow_style(&j, 2).0, ROUTE_COLOUR);
        assert_ne!(fan_key(&j), fan_key(&view()));
        // Locked: green as always.
        j.locked = true;
        assert_ne!(arrow_style(&j, 2).0, ROUTE_COLOUR);
    }

    /// The touch targets are where the fan is drawn (spec §3.2.3 Q5):
    /// bottom centre, scaled with the HUD.
    #[test]
    fn the_fan_geometry_follows_the_window_and_the_hud_scale() {
        let g = fan_geometry(Vec2::new(1280.0, 720.0), 1.0);
        assert_eq!(g.min, Vec2::new(490.0, 720.0 - BOTTOM - HEIGHT));
        assert_eq!(g.max, Vec2::new(790.0, 714.0));
        assert_eq!(g.pivot, Vec2::new(640.0, 720.0 - BOTTOM - HEIGHT + PIVOT_Y));
        assert_eq!(g.arrow_len, ARROW_LEN);
        let big = fan_geometry(Vec2::new(1280.0, 720.0), 1.5);
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(near(big.max.y, 720.0 - 1.5 * BOTTOM), "{big:?}");
        assert!(near(big.max.x - big.min.x, 1.5 * WIDTH), "{big:?}");
        assert!(near(big.pivot.x, 640.0), "{big:?}");
    }

    /// Spec 2.2.1 (2026-12-20, "just be symbolically correct"): the arms
    /// snap to the 45° directions in their order around the junction –
    /// left ones left, straight on up, right ones right, a way back down –
    /// never two on one direction, so real roads 10° apart are drawn 45°
    /// apart.
    #[test]
    fn the_fan_lays_the_exits_out_symbolically_and_spread() {
        assert_eq!(fan_slots(&[-90.0, 0.0, 90.0]), vec![-90.0, 0.0, 90.0]);
        assert_eq!(fan_slots(&[-80.0, 5.0, 100.0]), vec![-90.0, 0.0, 90.0]);
        // Three ways within 20°: half left, straight, half right.
        assert_eq!(fan_slots(&[-10.0, 0.0, 10.0]), vec![-45.0, 0.0, 45.0]);
        // Two close ways: the straighter one keeps straight on.
        assert_eq!(fan_slots(&[-5.0, 15.0]), vec![0.0, 45.0]);
        assert_eq!(fan_slots(&[-15.0, 5.0]), vec![-45.0, 0.0]);
        // A way back is drawn straight down, on either side.
        assert_eq!(
            fan_slots(&[-90.0, 0.0, 90.0, 170.0]),
            vec![-90.0, 0.0, 90.0, 180.0]
        );
        assert_eq!(
            fan_slots(&[-170.0, -90.0, 0.0, 90.0]),
            vec![-180.0, -90.0, 0.0, 90.0]
        );
        assert_eq!(back_exit(&fan_slots(&[-170.0, -90.0, 0.0])), Some(0));
        assert_eq!(back_exit(&fan_slots(&[-150.0, -90.0, 0.0])), None);
        // Every case: order kept, at least 45° apart, never two down.
        let cases: [&[f64]; 7] = [
            &[-100.0, -95.0, -90.0, 0.0],
            &[-20.0, -10.0, 0.0, 10.0, 20.0],
            &[-175.0, 175.0],
            &[-178.0, -175.0, 0.0, 175.0, 178.0],
            &[
                -130.0, -125.0, -120.0, -115.0, -110.0, -105.0, -100.0, -95.0,
            ],
            &[30.0],
            &[],
        ];
        for angles in cases {
            let slots = fan_slots(angles);
            assert_eq!(slots.len(), angles.len(), "{angles:?}");
            for w in slots.windows(2) {
                assert!(w[1] - w[0] >= SLOT_DEG - 1e-9, "{angles:?}: {slots:?}");
            }
            assert!(
                slots.iter().filter(|s| s.abs() >= 179.0).count() <= 1,
                "{angles:?}: {slots:?}"
            );
            assert!(slots.iter().all(|s| s.abs() <= 180.0), "{slots:?}");
        }
        // One exit keeps its class: a slight right is drawn straight on.
        assert_eq!(fan_slots(&[30.0]), vec![45.0]);
        assert_eq!(fan_slots(&[20.0]), vec![0.0]);
    }

    /// Spec 2.2.1 (2026-12-20): the left key / button turns the choice
    /// counterclockwise, the right one clockwise, wrapping around; the
    /// way back is left out of the turn unless it is the only other way.
    #[test]
    fn the_keys_turn_around_the_exits_and_wrap() {
        let cw = |slots: &[f64], from: usize, n: usize| {
            let mut i = from;
            let mut out = vec![];
            for _ in 0..n {
                i = rotate_exit(slots, i, 1);
                out.push(i);
            }
            out
        };
        let ccw = |slots: &[f64], from: usize, n: usize| {
            let mut i = from;
            let mut out = vec![];
            for _ in 0..n {
                i = rotate_exit(slots, i, -1);
                out.push(i);
            }
            out
        };
        // Two exits: straight and right.
        let two = [0.0, 90.0];
        assert_eq!(cw(&two, 0, 3), vec![1, 0, 1]);
        assert_eq!(ccw(&two, 0, 3), vec![1, 0, 1]);
        // Two, the other a way back: it is the only other way.
        let back2 = [0.0, 180.0];
        assert_eq!(cw(&back2, 0, 2), vec![1, 0]);
        // Three: left, straight, right.
        let three = [-90.0, 0.0, 90.0];
        assert_eq!(cw(&three, 1, 4), vec![2, 0, 1, 2]);
        assert_eq!(ccw(&three, 1, 4), vec![0, 2, 1, 0]);
        // Four.
        let four = [-90.0, -45.0, 0.0, 90.0];
        assert_eq!(cw(&four, 2, 4), vec![3, 0, 1, 2]);
        assert_eq!(ccw(&four, 2, 4), vec![1, 0, 3, 2]);
        // Five with a way back (right side): skipped in both directions.
        let five = [-90.0, -45.0, 0.0, 90.0, 180.0];
        assert_eq!(cw(&five, 2, 4), vec![3, 0, 1, 2]);
        assert_eq!(ccw(&five, 0, 2), vec![3, 2]);
        // … and on the left side.
        let five_l = [-180.0, -90.0, 0.0, 45.0, 90.0];
        assert_eq!(cw(&five_l, 4, 2), vec![1, 2]);
        assert_eq!(ccw(&five_l, 1, 2), vec![4, 3]);
        // From the way back (chosen by a tap) the keys move on.
        assert_eq!(rotate_exit(&five, 4, 1), 0);
        assert_eq!(rotate_exit(&five, 4, -1), 3);
        // Several steps at once; nothing to turn.
        assert_eq!(rotate_exit(&three, 1, 2), 0);
        assert_eq!(rotate_exit(&three, 1, 0), 1);
        assert_eq!(rotate_exit(&[0.0], 0, 1), 0);
        assert_eq!(rotate_exit(&[], 0, 1), 0);
    }

    /// Spec 2.2.1 (2026-12-20, touch friendly): on a phone in portrait
    /// (430 × 932 CSS px, `UiScale` 0.75 as `hud_fit` makes it) the fan
    /// moves right of the elevation profile instead of covering it, stays
    /// on screen, and neighbouring arm tips are at least 44 CSS px apart.
    #[test]
    fn the_fan_fits_a_phone_beside_the_profile_with_big_targets() {
        let (window, k) = (Vec2::new(430.0, 932.0), 0.75);
        let ui = window / k;
        // The compact profile: 40 % of the width, bottom left (UI px),
        // with its caption and the GPS line.
        let profile = Rect::new(
            12.0,
            ui.y - 12.0 - 110.0,
            12.0 + (ui.x * 0.4).floor() + 16.0,
            ui.y - 12.0,
        );
        let b = fan_box(ui, Some(profile));
        assert!(b.intersect(profile).is_empty(), "{b:?} {profile:?}");
        assert!(
            b.min.x >= 0.0 && b.max.x <= ui.x && b.max.y <= ui.y,
            "{b:?} in {ui:?}"
        );
        // The same through the logical-px geometry the touch glue uses.
        let lp = Rect::from_corners(profile.min * k, profile.max * k);
        let g = fan_geometry_beside(window, k, Some(lp));
        assert!((g.min - b.min * k).length() < 1e-3, "{g:?}");
        assert!(g.max.x <= window.x, "{g:?}");
        // Arm tips 45° apart at the arm's length, in CSS px.
        let chord = 2.0 * g.arrow_len * (SLOT_DEG as f32 / 2.0).to_radians().sin();
        assert!(chord >= 44.0, "{chord}");
        // Larger than before (82 px arms on a 300 × 160 box).
        const { assert!(ARROW_LEN > 82.0 && HEIGHT > 160.0) };
        // A desktop window keeps the fan at the bottom centre.
        let wide = fan_box(
            Vec2::new(1280.0, 720.0),
            Some(Rect::new(12.0, 560.0, 328.0, 708.0)),
        );
        assert_eq!(wide.min.x, 640.0 - WIDTH / 2.0);
        // Room under the pivot for the arms drawn down.
        const { assert!(HEIGHT - PIVOT_Y >= ARROW_LEN * DOWN_ARM) };
    }

    /// The picker shows the state: until the lock every arm keeps its
    /// colour; locked, the choice turns green and the others fade back.
    #[test]
    fn the_locked_choice_stands_out_and_the_others_fade() {
        let mut j = view();
        let (open, open_w) = arrow_style(&j, 0);
        j.locked = true;
        let (faded, faded_w) = arrow_style(&j, 0);
        assert!(faded.alpha() < open.alpha() * 0.5, "{faded:?}");
        assert!(faded_w < open_w);
        let (chosen, _) = arrow_style(&j, j.selected);
        assert_eq!(chosen, Color::srgb(0.2, 0.95, 0.35));
    }

    #[test]
    fn label_shows_distance_street_and_icons() {
        let mut j = view();
        assert_eq!(
            label(&j, crate::hud::Units::Metric),
            "85 m  Talstrasse  [dead end]  [steep]"
        );
        j.selected = 2;
        j.distance_m = 0.0;
        assert_eq!(label(&j, crate::hud::Units::Metric), "Landstrasse");
    }

    #[test]
    fn selected_arrow_is_highlighted_and_turns_green_when_locked() {
        let mut j = view();
        let (sel, w) = arrow_style(&j, 1);
        let (other, w2) = arrow_style(&j, 0);
        assert!(w > w2);
        assert_ne!(sel, other);
        j.locked = true;
        assert_ne!(arrow_style(&j, 1).0, sel);
        // Dead ends that are not selected are reddish.
        j.selected = 0;
        let (dead, _) = arrow_style(&j, 1);
        assert!(dead.to_srgba().red > dead.to_srgba().green);
        assert_ne!(fan_key(&j), fan_key(&view()));
    }
}
