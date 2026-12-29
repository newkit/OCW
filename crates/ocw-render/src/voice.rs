//! The voice indicator of the HUD (spec §2.4, §12 "visible microphone
//! activity"): while the rider is in (or joining) a voice call, a small
//! panel at the bottom left (above the profile) shows the microphone (on / muted), the speaker
//! (on / muted), the connection status and who is talking; riders who talk
//! get a marker above their avatar. All content comes from [`VoiceHud`],
//! written by the app; this only draws it.
//!
//! The call, the microphone, *I hear* and the speakers are shown by the
//! voice status panel at the top right ([`crate::voice_panel`], spec
//! 7.1.13); the box at the lower left drawn here keeps what that panel does
//! not say: the notices (the first call's, "nobody hears you") and the echo
//! test with its level meters.

use bevy::prelude::*;
use ocw_core::RiderId;

use crate::riders::Avatar;

/// What the voice indicator shows.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct VoiceHud {
    /// Show the indicator (in a call, joining, or failed and retrying).
    pub visible: bool,
    pub mic_muted: bool,
    pub speaker_muted: bool,
    /// "connected (3)", "connecting", "reconnecting", "failed …".
    pub status: String,
    /// The local rider is talking (the microphone line lights up).
    pub self_speaking: bool,
    /// Riders talking now (markers above their avatars).
    pub speaking: Vec<RiderId>,
    /// Their names, for the panel.
    pub speaking_names: Vec<String>,
    /// The echo test (spec §7 *Echo bot*), while it is on.
    pub echo: Option<EchoHud>,
    /// What the own rider's status signs say about voice (spec §2.6,
    /// §7.1.7 Q11): sent to the others with the samples.
    pub signs: VoiceSigns,
    /// The voice line (spec §7.1.4, §7.1.7 Q16): the Voice page's two rows,
    /// "MY VOICE: off (everybody) - I HEAR: 3 selected (2 here)".
    pub room: String,
    /// The first call's notice (spec §7.1.2), while it shows.
    pub notice: Option<String>,
    /// The voice status panel's content (spec 7.1.13, top right).
    pub panel: crate::voice_panel::VoicePanelView,
}

/// Riders shown speaking without a voice call (spec 14 Phase 4 Q24: the
/// `dev.speaking` command, for scenes and tests): their lips move as if
/// the call said they speak.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeSpeaking {
    pub riders: Vec<RiderId>,
    /// The own rider.
    pub own: bool,
}

/// Whether rider `id` is heard speaking now (spec 14 Phase 4 Q24, the
/// speaking cue of 7.1.11): another rider while the call lists them as
/// talking, the own rider while the own voice is on and the call hears it
/// ([`VoiceHud::self_speaking`] is false while muted), or faked by
/// [`FakeSpeaking`]. The X mouth (the muted sign) is checked by the caller.
pub fn heard_speaking(
    hud: Option<&VoiceHud>,
    fake: Option<&FakeSpeaking>,
    id: RiderId,
    is_local: bool,
) -> bool {
    let call = hud.is_some_and(|h| {
        h.visible
            && if is_local {
                h.self_speaking && !h.mic_muted
            } else {
                h.speaking.contains(&id)
            }
    });
    let faked = fake.is_some_and(|f| {
        if is_local {
            f.own
        } else {
            f.riders.contains(&id)
        }
    });
    call || faked
}

/// The voice part of the own rider's status signs (spec §2.6, §7.1.7 Q11,
/// Q12): computed by `ocw_client::voice` from the call, sent in
/// `RiderStatus`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoiceSigns {
    /// In the call (connected): can speak and hear at all.
    pub in_voice: bool,
    /// The microphone is muted in the call: the X mouth.
    pub mic_muted: bool,
    /// Hears nobody by own choice: headphones for every viewer in the call.
    pub hears_nobody: bool,
    /// Riders not heard by own choice: each of them sees headphones.
    pub not_hearing: Vec<RiderId>,
    /// Riders set to 0 % volume (spec §7.1.7 Q18): each of them sees
    /// headphones too (sent apart from `not_hearing`, `RiderStatus.silenced`).
    pub silenced: Vec<RiderId>,
}

/// The echo test's line: a hint and two level meters.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EchoHud {
    /// Near the Echo rider: "speak now".
    pub near: bool,
    /// "echo test - speak now", "Echo rider 120 m away", …
    pub text: String,
    /// The microphone and the echo as played (0 … 1, linear RMS).
    pub input: f32,
    pub echo: f32,
}

/// How full a level meter is drawn (0 … 1): −60 dBFS empty, 0 dBFS full.
pub fn meter_fraction(level: f32) -> f32 {
    if level <= 0.0 || !level.is_finite() {
        return 0.0;
    }
    ((20.0 * level.log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// Whether the lower-left box shows: a notice or the echo test.
pub fn box_shown(v: &VoiceHud) -> bool {
    v.notice.is_some() || v.echo.is_some()
}

pub struct VoiceHudPlugin;

impl Plugin for VoiceHudPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<crate::voice_panel::VoicePanelPlugin>() {
            app.add_plugins(crate::voice_panel::VoicePanelPlugin);
        }
        app.init_resource::<VoiceHud>()
            .init_resource::<FakeSpeaking>()
            .add_systems(Startup, spawn_panel)
            .add_systems(Update, (update_panel, place_panel, speaking_markers));
    }
}

#[derive(Component)]
pub(crate) struct Panel;

/// A text of the panel (its width follows the panel's).
#[derive(Component)]
struct PanelText;

/// The two meters: one under the other, side by side on a phone.
#[derive(Component)]
struct Meters;

/// A meter's bar.
#[derive(Component)]
struct MeterBar;

#[derive(Component)]
struct StatusLine;

#[derive(Component)]
struct EchoLine;

#[derive(Component)]
struct EchoRow;

/// The fill of a level meter: the input (false) or the echo (true).
#[derive(Component)]
struct MeterFill(bool);

/// A marker above a talking rider's avatar.
#[derive(Component)]
struct SpeakingMarker(RiderId);

const LIVE: Color = Color::srgb(0.45, 1.0, 0.55);

/// The panel's place at the lower left, above the profile, its largest
/// width and its side padding (UI px; `placePreviewBar` in the browser
/// page's `index.html` keeps its line under [`PANEL_BOTTOM`]). With the GPS
/// line under the profile both stand [`crate::hud::GPS_ROW`] higher.
const PANEL_LEFT: f32 = 12.0;
const PANEL_BOTTOM: f32 = 120.0;
const PANEL_W: f32 = 420.0;
const PANEL_PAD: f32 = 10.0;
/// The gap to the junction fan and the navi, and the least width beside
/// them (UI px).
const PANEL_GAP: f32 = 8.0;
const PANEL_MIN_W: f32 = 240.0;
/// A meter's length, and beside the other one on a phone (UI px).
const METER_W: f32 = 140.0;
const METER_W_COMPACT: f32 = 70.0;
/// How high the panel is reckoned when looking for what is beside it.
const PANEL_REACH: f32 = 130.0;

/// The panel's distance from the lower edge and its largest width (UI px)
/// in a UI area of `ui` UI px: left of the junction fan's box `fan`
/// (`crate::junction::fan_box`) – also while the fan does not show, so the
/// panel never jumps. An upright phone has no room there: the panel stands
/// above the fan, left of the navi (`navi`), or above both.
pub fn panel_place(ui: Vec2, fan: Rect, navi: Option<Rect>) -> (f32, f32) {
    let beside = |x: f32| (x - PANEL_GAP - PANEL_LEFT).min(PANEL_W);
    if beside(fan.min.x) >= PANEL_MIN_W || ui.x > ui.y {
        return (PANEL_BOTTOM, beside(fan.min.x).max(PANEL_MIN_W));
    }
    let foot = fan.min.y - PANEL_GAP;
    let whole = (ui.x - 2.0 * PANEL_LEFT).min(PANEL_W);
    match navi.filter(|n| n.min.y < foot && n.max.y > foot - PANEL_REACH) {
        Some(n) if beside(n.min.x) >= PANEL_MIN_W => (ui.y - foot, beside(n.min.x)),
        Some(n) => (ui.y - (n.min.y - PANEL_GAP), whole),
        None => (ui.y - foot, whole),
    }
}

fn spawn_panel(mut commands: Commands) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                bottom: px(PANEL_BOTTOM),
                left: px(PANEL_LEFT),
                max_width: px(PANEL_W),
                padding: UiRect::axes(px(PANEL_PAD), px(6)),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::FlexStart,
                row_gap: px(2),
                border_radius: BorderRadius::all(px(6)),
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
            Panel,
            crate::workout::WorkoutAvoid,
        ))
        .with_children(|p| {
            p.spawn((
                Text::new(""),
                PanelText,
                TextFont {
                    font_size: 13.0.into(),
                    ..default()
                },
                TextColor(Color::srgb(0.85, 0.85, 0.85)),
                StatusLine,
            ));
            p.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(2),
                    display: Display::None,
                    ..default()
                },
                EchoRow,
            ))
            .with_children(|e| {
                e.spawn((
                    Text::new(""),
                    PanelText,
                    TextFont {
                        font_size: 14.0.into(),
                        ..default()
                    },
                    TextColor(LIVE),
                    EchoLine,
                ));
                e.spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: px(2),
                        column_gap: px(10),
                        ..default()
                    },
                    Meters,
                ))
                .with_children(|m| {
                    spawn_meter(m, "mic ", false);
                    spawn_meter(m, "echo", true);
                });
            });
        });
}

/// A level meter with its label: the input (false) or the echo (true).
fn spawn_meter(parent: &mut ChildSpawnerCommands, label: &str, echo: bool) {
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(6),
            ..default()
        })
        .with_children(|row| {
            row.spawn((
                Text::new(label),
                TextFont {
                    font_size: 12.0.into(),
                    ..default()
                },
                TextColor(Color::srgb(0.85, 0.85, 0.85)),
            ));
            row.spawn((
                Node {
                    width: px(METER_W),
                    height: px(8),
                    ..default()
                },
                BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.15)),
                MeterBar,
            ))
            .with_children(|bar| {
                bar.spawn((
                    Node {
                        width: Val::Percent(0.0),
                        height: Val::Percent(100.0),
                        ..default()
                    },
                    BackgroundColor(if echo {
                        Color::srgb(0.4, 0.75, 1.0)
                    } else {
                        LIVE
                    }),
                    MeterFill(echo),
                ));
            });
        });
}

/// Puts the panel at its place ([`panel_place`]) every frame.
#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system: disjoint UI queries
fn place_panel(
    layout: Option<Res<crate::hud_fit::HudLayout>>,
    scale: Option<Res<UiScale>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    safe: Option<Res<crate::safe_area::SafeArea>>,
    boxes: Option<Res<crate::hud::HudBoxes>>,
    navi: Option<Res<crate::navi_map::NaviMapInfo>>,
    gps: Option<Res<crate::hud::HudGpsLine>>,
    mut nodes: ParamSet<(
        Query<&mut Node, With<Panel>>,
        Query<&mut Node, With<PanelText>>,
        Query<&mut Node, With<Meters>>,
        Query<&mut Node, With<MeterBar>>,
    )>,
) {
    let Some(layout) = layout else {
        return;
    };
    let k = scale.map_or(1.0, |s| s.0).max(0.1);
    let off = crate::safe_area::ui_offset(windows.single().ok(), safe.as_deref());
    let ui_rect = |[x, y, w, h]: [f32; 4]| {
        let min = (Vec2::new(x, y) - off) / k;
        Rect::from_corners(min, min + Vec2::new(w, h) / k)
    };
    let profile = boxes.and_then(|b| b.profile).map(ui_rect);
    let navi = navi
        .and_then(|n| n.rect.or(n.bar.as_ref().map(|b| b.screen)))
        .map(ui_rect);
    let fan = crate::junction::fan_box(layout.ui_px, profile);
    let (bottom, width) = panel_place(layout.ui_px, fan, navi);
    let bottom = if gps.is_some_and(|g| g.0.is_some()) {
        bottom.max(PANEL_BOTTOM + crate::hud::GPS_ROW)
    } else {
        bottom
    };
    for mut n in &mut nodes.p0() {
        if n.bottom != px(bottom) || n.max_width != px(width) {
            n.bottom = px(bottom);
            n.max_width = px(width);
        }
    }
    // The lines break inside the padding by themselves: measured at the
    // panel's own width a long line was counted one row too few, and the
    // meters stood below the box (under the browser page's footer line).
    let text = px(width - 2.0 * PANEL_PAD);
    for mut n in &mut nodes.p1() {
        if n.max_width != text {
            n.max_width = text;
        }
    }
    let (way, meter) = if layout.compact {
        (FlexDirection::Row, px(METER_W_COMPACT))
    } else {
        (FlexDirection::Column, px(METER_W))
    };
    for mut n in &mut nodes.p3() {
        if n.width != meter {
            n.width = meter;
        }
    }
    for mut n in &mut nodes.p2() {
        if n.flex_direction != way {
            n.flex_direction = way;
        }
    }
}

#[allow(clippy::type_complexity)] // a Bevy system
fn update_panel(
    hud: Res<VoiceHud>,
    mut panel: Query<
        &mut Node,
        (
            With<Panel>,
            Without<EchoRow>,
            Without<MeterFill>,
            Without<StatusLine>,
        ),
    >,
    mut status: Query<(&mut Text, &mut Node), (With<StatusLine>, Without<EchoLine>)>,
    mut echo_text: Query<(&mut Text, &mut TextColor), (With<EchoLine>, Without<StatusLine>)>,
    mut echo_row: Query<
        &mut Node,
        (
            With<EchoRow>,
            Without<Panel>,
            Without<MeterFill>,
            Without<StatusLine>,
        ),
    >,
    mut fills: Query<
        (&mut Node, &MeterFill),
        (Without<Panel>, Without<EchoRow>, Without<StatusLine>),
    >,
) {
    if !hud.is_changed() {
        return;
    }
    for mut n in &mut panel {
        n.display = if box_shown(&hud) {
            Display::Flex
        } else {
            Display::None
        };
    }
    for mut n in &mut echo_row {
        n.display = if hud.echo.is_some() {
            Display::Flex
        } else {
            Display::None
        };
    }
    if let Some(e) = &hud.echo {
        for (mut t, mut c) in &mut echo_text {
            t.0 = e.text.clone();
            c.0 = if e.near {
                LIVE
            } else {
                Color::srgb(0.85, 0.85, 0.85)
            };
        }
        for (mut n, m) in &mut fills {
            let level = if m.0 { e.echo } else { e.input };
            n.width = Val::Percent(100.0 * meter_fraction(level));
        }
    }
    // The notice (the first call's, "nobody hears you"); the call itself
    // is the voice status panel's.
    for (mut t, mut n) in &mut status {
        t.0 = hud.notice.clone().unwrap_or_default();
        n.display = if hud.notice.is_some() {
            Display::Flex
        } else {
            Display::None
        };
    }
}

/// Adds a small glowing marker above the avatars of talking riders and
/// removes it when they stop.
fn speaking_markers(
    mut commands: Commands,
    hud: Res<VoiceHud>,
    avatars: Query<(Entity, &Avatar)>,
    markers: Query<(Entity, &SpeakingMarker)>,
    mut meshes: Option<ResMut<Assets<Mesh>>>,
    mut materials: Option<ResMut<Assets<StandardMaterial>>>,
) {
    if !hud.is_changed() {
        return;
    }
    let talking = |id: RiderId| hud.visible && hud.speaking.contains(&id);
    let mut have = Vec::new();
    for (e, m) in &markers {
        if talking(m.0) {
            have.push(m.0);
        } else {
            commands.entity(e).despawn();
        }
    }
    let (Some(meshes), Some(materials)) = (meshes.as_deref_mut(), materials.as_deref_mut()) else {
        return;
    };
    for (e, a) in &avatars {
        if a.is_local || !talking(a.id) || have.contains(&a.id) {
            continue;
        }
        let mesh = meshes.add(Sphere::new(0.12));
        let material = materials.add(StandardMaterial {
            base_color: LIVE,
            emissive: LinearRgba::rgb(0.6, 2.0, 0.8),
            unlit: true,
            ..default()
        });
        let marker = commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::from_xyz(0.0, 2.15, 0.0),
                SpeakingMarker(a.id),
            ))
            .id();
        commands.entity(e).add_child(marker);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meters_in_decibels() {
        assert_eq!(meter_fraction(0.0), 0.0);
        assert_eq!(meter_fraction(f32::NAN), 0.0);
        assert_eq!(meter_fraction(1.0), 1.0);
        assert!((meter_fraction(0.001) - 0.0).abs() < 1e-6, "-60 dB");
        assert!((meter_fraction(0.0316) - 0.5).abs() < 0.01, "-30 dB");
        assert!(meter_fraction(0.1) > meter_fraction(0.01));
    }

    /// The panel never lies on the junction fan or the navi (a phone's
    /// picture, 2026-12-23: the echo test's text on the street's name):
    /// upright it stands above the fan, sideways and on the desktop left
    /// of it, there above the browser page's footer line.
    #[test]
    fn the_panel_keeps_clear_of_the_junction_fan_and_the_navi() {
        use crate::hud_fit::HudLayout;
        for (w, h) in [
            (320.0, 568.0),
            (360.0, 640.0),
            (390.0, 763.0),
            (402.0, 781.0),
            (430.0, 839.0),
            (667.0, 375.0),
            (756.0, 381.0),
            (814.0, 409.0),
            (1280.0, 720.0),
            (1920.0, 1080.0),
        ] {
            let l = HudLayout::of(Vec2::new(w, h), 1.0);
            let ui = l.ui_px;
            let ps = crate::hud::profile_size(ui, l.compact);
            let profile = Rect::new(12.0, ui.y - 80.0, 28.0 + ps.x, ui.y - 12.0);
            let fan = crate::junction::fan_box(ui, Some(profile));
            // The navi right above the fan: a small one, a wide one, none.
            for navi_w in [Some(150.0), Some(ui.x * 0.7), None] {
                let navi = navi_w.map(|n| {
                    let right = ui.x - 12.0;
                    Rect::new(right - n, fan.min.y - 60.0, right, fan.min.y - 8.0)
                });
                let (bottom, width) = panel_place(ui, fan, navi);
                let foot = ui.y - bottom;
                let panel = Rect::new(PANEL_LEFT, foot - 110.0, PANEL_LEFT + width, foot);
                let what = format!("{w} x {h}, navi {navi_w:?}: {panel:?}");
                assert!(panel.intersect(fan).is_empty(), "{what} fan {fan:?}");
                assert!(panel.intersect(profile).is_empty(), "{what}");
                assert!(panel.max.x <= ui.x - 12.0 + 0.1, "{what}");
                assert!(width >= PANEL_MIN_W, "{what}");
                if h > w
                    && let Some(n) = navi
                {
                    assert!(panel.intersect(n).is_empty(), "{what} navi {n:?}");
                }
                assert!(bottom >= PANEL_BOTTOM, "{what}");
            }
        }
    }

    /// The lips' speaking state (Phase 4 Q24): from the call's speaking
    /// cue per rider, the own rider only while the own voice is on and
    /// heard, nothing outside a call, or faked for scenes.
    #[test]
    fn riders_heard_speaking() {
        let (a, b, me) = (RiderId(2), RiderId(3), RiderId(1));
        let mut hud = VoiceHud {
            visible: true,
            speaking: vec![a],
            ..Default::default()
        };
        assert!(heard_speaking(Some(&hud), None, a, false));
        assert!(!heard_speaking(Some(&hud), None, b, false));
        assert!(!heard_speaking(Some(&hud), None, me, true));
        hud.self_speaking = true;
        assert!(heard_speaking(Some(&hud), None, me, true));
        hud.mic_muted = true;
        assert!(!heard_speaking(Some(&hud), None, me, true), "muted");
        hud.visible = false;
        assert!(!heard_speaking(Some(&hud), None, a, false), "not in a call");
        assert!(!heard_speaking(None, None, a, false));
        let fake = FakeSpeaking {
            riders: vec![b],
            own: true,
        };
        assert!(heard_speaking(None, Some(&fake), b, false));
        assert!(heard_speaking(None, Some(&fake), me, true));
        assert!(!heard_speaking(None, Some(&fake), a, false));
    }

    #[test]
    fn the_box_shows_only_notices_and_the_echo_test() {
        let mut v = VoiceHud {
            visible: true,
            status: "connected (2)".into(),
            room: "MY VOICE: off (everybody) - I HEAR: everybody".into(),
            ..Default::default()
        };
        // The call's state is the voice status panel's (top right).
        assert!(!box_shown(&v));
        v.notice = Some("Voice: My voice is off - M turns it on.".into());
        assert!(box_shown(&v));
        v.notice = None;
        v.echo = Some(EchoHud::default());
        assert!(box_shown(&v));
    }
}
