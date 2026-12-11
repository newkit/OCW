//! The log in the headset (spec 14 Phase 14, 14I *The log in VR*), in both
//! VR versions: the browser's log window is HTML, which an immersive
//! session does not show, and the desktop's is a terminal or a file, so the
//! lines are drawn on a panel in the 3D view.
//!
//! - **Open / close**: **hold the right stick's click** for
//!   [`HOLD_S`] (every Touch button has a job; the short click stays the
//!   recentre of spec 3.2.6 C7, which a hold does too, harmlessly), the
//!   menu's Settings → Display → HUD → VR headset → *VR log*, or
//!   `vr.log [on|off]`.
//! - **Scroll**: the **left stick** up (older) and down (newer), the
//!   further the faster; at the newest line the panel follows the log
//!   again.
//! - Errors and warnings stand out (red and amber, a tinted row).
//!
//! The app gives the lines through [`VrLogSource`] (the browser: the page
//! log, `window.ocwLog.tail`; the desktop: [`crate::log_ring`]). While the panel is closed it has no
//! entities, no camera and no texture, and the source is never asked; the
//! one system left reads one button. While the menu is open the panel makes
//! way for the menu's.

use bevy::camera::RenderTarget;
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::transform::TransformSystems;
use clap::{Arg, Command};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_render::menu::MenuView;
use ocw_render::vr::{VR_LAYER, VrSession, VrState};
use ocw_xr::controllers::Input;

use crate::menu::MenuState;

/// The right stick's click held this long opens or closes the panel (s).
pub const HOLD_S: f32 = 0.6;
/// The panel's picture (px).
pub const PANEL_PX: [u32; 2] = [1280, 800];
/// The panel's width in the world (m; the height follows the picture).
pub const PANEL_WIDTH_M: f32 = 1.25;
/// Where it floats in PC VR: this far ahead of the rider's eye point and
/// this far below it (where the browser's menu and log panels are).
pub const PANEL_AHEAD_M: f32 = 1.1;
pub const PANEL_BELOW_M: f32 = 0.12;
/// Rows of text on the panel, and characters in a row: 32 px text, about
/// 1.3° a row at the panel's distance – readable in a standalone headset's
/// smaller eye pictures.
pub const ROWS: usize = 17;
pub const COLS: usize = 66;
const FONT_PX: f32 = 30.0;
const ROW_PX: f32 = 39.0;
/// A line takes at most this many rows (an error's stack is long).
pub const LINE_ROWS: usize = 3;
/// How often the open panel asks for the newest lines (s).
pub const REFRESH_S: f32 = 0.25;
/// The stick scrolls from this deflection on …
pub const SCROLL_DEAD_ZONE: f32 = 0.35;
/// … up to this many lines a second at its end.
pub const SCROLL_LINES_S: f32 = 30.0;

/// What a line is (the page log's level letter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Level {
    /// `E` an error, `!` uncaught or a failed load.
    Error,
    Warning,
    #[default]
    Info,
    Debug,
    /// `P`: the page's life, memory, frames.
    Page,
}

/// One row on the panel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    pub level: Level,
    pub text: String,
}

/// A part of the log, as the source gives it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LogTail {
    /// Lines ever added (it grows; a view scrolled back stays on its lines).
    pub added: u64,
    /// Lines the log holds now (how far back one can scroll).
    pub kept: usize,
    pub errors: usize,
    pub warnings: usize,
    /// The asked lines, oldest first.
    pub lines: Vec<String>,
}

/// Where the lines come from: `count` lines ending `back` lines before the
/// newest.
#[derive(Resource, Clone, Copy)]
pub struct VrLogSource(pub fn(count: usize, back: usize) -> LogTail);

/// The panel's state.
#[derive(Resource, Debug, Default)]
pub struct VrLog {
    pub open: bool,
    /// The panel is there (open, in the headset, no menu in front).
    pub shown: bool,
    /// Lines scrolled back from the newest (0: following).
    pub back: usize,
    /// What the panel shows.
    pub rows: Vec<Row>,
    pub errors: usize,
    pub warnings: usize,
    /// How often the source was asked (a test: never while closed).
    pub asked: u64,
    added: u64,
    kept: usize,
    scroll_rest: f32,
    /// How long the right stick's click has been held (s), and whether
    /// this press has toggled already.
    held_s: f32,
    toggled: bool,
    next_refresh_s: f32,
}

impl VrLog {
    pub fn set_open(&mut self, open: bool) {
        if self.open != open {
            self.open = open;
            // Opening starts at the newest line.
            self.back = 0;
            self.scroll_rest = 0.0;
            self.next_refresh_s = 0.0;
        }
    }

    /// The right stick's click is `down` for `dt` more seconds: `true`
    /// when this press has just been held for [`HOLD_S`] and so opened or
    /// closed the panel (once per press).
    pub fn hold(&mut self, down: bool, dt: f32) -> bool {
        if !down {
            self.held_s = 0.0;
            self.toggled = false;
            return false;
        }
        self.held_s += dt;
        if self.toggled || self.held_s < HOLD_S {
            return false;
        }
        self.toggled = true;
        let open = !self.open;
        self.set_open(open);
        true
    }

    /// Scrolls by `lines` (+ older), within what the log holds.
    pub fn scroll(&mut self, lines: isize) {
        let max = self.kept.saturating_sub(1);
        let to = self.back.saturating_add_signed(lines).min(max);
        if to != self.back {
            self.back = to;
            self.next_refresh_s = 0.0;
        }
    }

    /// The stick held at `y` (+ up: older) for `dt` s.
    pub fn stick(&mut self, y: f32, dt: f32) {
        let over = (y.abs() - SCROLL_DEAD_ZONE) / (1.0 - SCROLL_DEAD_ZONE);
        if over <= 0.0 {
            self.scroll_rest = 0.0;
            return;
        }
        // Gentle near the dead zone (a line at a time), fast at the end.
        self.scroll_rest +=
            y.signum() * (2.0 + (SCROLL_LINES_S - 2.0) * over.min(1.0).powi(2)) * dt;
        let whole = self.scroll_rest.trunc();
        self.scroll_rest -= whole;
        if whole != 0.0 {
            self.scroll(whole as isize);
        }
    }

    /// Takes the source's lines. Scrolled back, the view stays on the same
    /// lines while new ones arrive.
    fn refresh(&mut self, source: VrLogSource) {
        let mut tail = (source.0)(ROWS, self.back);
        self.asked += 1;
        if self.back > 0 && tail.added > self.added && self.added > 0 {
            let new = usize::try_from(tail.added - self.added).unwrap_or(usize::MAX);
            self.back = self
                .back
                .saturating_add(new)
                .min(tail.kept.saturating_sub(1));
            tail = (source.0)(ROWS, self.back);
            self.asked += 1;
        }
        self.added = tail.added;
        self.kept = tail.kept;
        self.errors = tail.errors;
        self.warnings = tail.warnings;
        self.rows = layout(&tail.lines, ROWS, COLS);
    }

    /// The panel's head line.
    pub fn title(&self) -> String {
        let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        let place = if self.back == 0 {
            "newest".to_string()
        } else {
            format!("{} back", plural(self.back, "line"))
        };
        format!(
            "Log · {} · {} · {place}",
            plural(self.errors, "error"),
            plural(self.warnings, "warning")
        )
    }
}

/// The panel's foot line.
pub const HELP: &str = "Hold right stick click: close · Left stick up / down: scroll";

/// A page log line (`"+  12.345 E text"`) as its level and the short form
/// shown: `"12.3 E text"`; the app's lines keep the file's name only.
pub fn parse_line(line: &str) -> Row {
    let flat = line.replace(['\n', '\r', '\t'], " ");
    let parsed = flat.strip_prefix('+').and_then(|rest| {
        let (time, rest) = rest.trim_start().split_once(' ')?;
        let (letter, text) = rest.split_once(' ')?;
        Some((time.parse::<f64>().ok()?, letter, text))
    });
    let Some((time, letter, text)) = parsed else {
        return Row {
            level: Level::Info,
            text: flat,
        };
    };
    let level = match letter {
        "E" | "!" => Level::Error,
        "W" => Level::Warning,
        "D" => Level::Debug,
        "P" => Level::Page,
        _ => Level::Info,
    };
    Row {
        level,
        text: format!("{time:.1} {letter} {}", short_source(text)),
    }
}

/// `"rs cargo:bevy_render-0.20/src/view/mod.rs:12 message"` →
/// `"rs mod.rs:12 message"`.
fn short_source(text: &str) -> String {
    if let Some(rest) = text.strip_prefix("rs ")
        && let Some((source, message)) = rest.split_once(' ')
        && source.contains(".rs:")
    {
        let file = source.rsplit(['/', '\\']).next().unwrap_or(source);
        return format!("rs {file} {message}");
    }
    text.to_string()
}

/// `text` in rows of at most `cols` characters, broken at spaces where
/// there is one in the row's second half; at most `max` rows (the last ends
/// with "…" when cut).
pub fn wrap(text: &str, cols: usize, max: usize) -> Vec<String> {
    let mut rest: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    // Continuation rows are indented by two.
    while out.len() < max {
        let indent = if out.is_empty() { "" } else { "  " };
        let room = cols.saturating_sub(indent.len()).max(1);
        if rest.len() <= room {
            out.push(format!("{indent}{}", rest.iter().collect::<String>()));
            return out;
        }
        let cut = rest[..=room]
            .iter()
            .rposition(|c| *c == ' ')
            .filter(|i| *i > room / 2)
            .unwrap_or(room);
        out.push(format!(
            "{indent}{}",
            rest[..cut].iter().collect::<String>()
        ));
        rest.drain(..cut);
        while rest.first() == Some(&' ') {
            rest.remove(0);
        }
        if rest.is_empty() {
            return out;
        }
    }
    if let Some(last) = out.last_mut() {
        let keep: String = last.chars().take(cols.saturating_sub(1)).collect();
        *last = format!("{keep}…");
    }
    out
}

/// The newest of `lines` (oldest first) that fit `rows` rows, wrapped; the
/// newest line is whole at the bottom, the oldest may lose its first rows.
pub fn layout(lines: &[String], rows: usize, cols: usize) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    for line in lines.iter().rev() {
        let r = parse_line(line);
        for text in wrap(&r.text, cols, LINE_ROWS).into_iter().rev() {
            if out.len() == rows {
                break;
            }
            out.push(Row {
                level: r.level,
                text,
            });
        }
        if out.len() == rows {
            break;
        }
    }
    out.reverse();
    out
}

/// A level's text colour and its row's background.
pub fn colours(level: Level) -> (Color, Color) {
    let none = Color::NONE;
    match level {
        Level::Error => (Color::srgb(1.0, 0.80, 0.76), Color::srgb(0.48, 0.07, 0.06)),
        Level::Warning => (Color::srgb(1.0, 0.84, 0.38), Color::srgb(0.27, 0.18, 0.01)),
        Level::Info => (Color::srgb(0.90, 0.92, 0.95), none),
        Level::Debug => (Color::srgb(0.58, 0.63, 0.72), none),
        Level::Page => (Color::srgb(0.66, 0.82, 0.60), none),
    }
}

/// The panel in the world, ahead of the rider: in PC VR placed here
/// ([`panel_at`]), in the browser by its WebXR backend.
#[derive(Component, Debug)]
pub struct VrLogPanel;

/// Everything the open panel is made of (despawned on closing).
#[derive(Component, Debug)]
struct VrLogPart;

#[derive(Component, Debug)]
struct TitleText;

/// A row's box and its text.
#[derive(Component, Debug)]
struct RowBox(usize);

#[derive(Component, Debug)]
struct RowText(usize);

/// The panel, its controls and `vr.log`. The app inserts [`VrLogSource`].
pub struct VrLogPlugin;

impl Plugin for VrLogPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<VrLog>()
            .add_systems(Update, (controls, panel, text).chain())
            .add_systems(
                PostUpdate,
                place_on_pc
                    .after(ocw_render::vr::place_vr)
                    .before(TransformSystems::Propagate),
            )
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new("vr.log")
                    .about("The log on a panel in the headset (spec 14I; hold the right stick's click): on, off, toggle (default), up / down (a page older / newer), newest")
                    .arg(
                        Arg::new("action")
                            .value_parser(["on", "off", "toggle", "up", "down", "newest"])
                            .default_value("toggle"),
                    ),
                |world, m| {
                    let action = m.get_one::<String>("action").map_or("toggle", String::as_str);
                    let mut log = world.resource_mut::<VrLog>();
                    let opening = match action {
                        "on" => !log.open,
                        "toggle" => !log.open,
                        _ => false,
                    };
                    match action {
                        "on" => log.set_open(true),
                        "off" => log.set_open(false),
                        "toggle" => {
                            let open = !log.open;
                            log.set_open(open);
                        }
                        "up" => log.scroll(ROWS as isize / 2),
                        "down" => log.scroll(-(ROWS as isize) / 2),
                        _ => log.scroll(isize::MIN),
                    }
                    let open = log.open;
                    // The menu would be in front of it.
                    if opening
                        && world.get_resource::<MenuView>().is_some_and(|m| m.open)
                        && let Some(mut menu) = world.get_resource_mut::<MenuState>()
                    {
                        menu.queue(ocw_client::menu::model::Action::Close);
                    }
                    Ok(format!(
                        "vr.log: {} (the panel shows in the headset)",
                        if open { "on" } else { "off" }
                    ))
                },
            ));
    }
}

/// Where the panel is for the rig's `anchor` (the rider's eye point on the
/// bike, looking ahead).
pub fn panel_at(anchor: &ocw_xr::Pose) -> Transform {
    let ahead = Vec3::new(0.0, -PANEL_BELOW_M, -PANEL_AHEAD_M);
    Transform::from_translation(anchor.position + anchor.orientation * ahead)
        .with_rotation(anchor.orientation)
}

/// PC VR (OpenXR, `--vr-sim`): the panel stays ahead of the rider, turned
/// with the bike. The browser has no [`VrState`] and places it itself.
fn place_on_pc(vr: Option<Res<VrState>>, mut panels: Query<&mut Transform, With<VrLogPanel>>) {
    let Some(anchor) = vr.and_then(|v| v.anchor) else {
        return;
    };
    for mut t in &mut panels {
        *t = panel_at(&anchor);
    }
}

/// The right stick's click, held, opens and closes; the left stick
/// scrolls.
fn controls(
    time: Res<Time<Real>>,
    vr: Res<VrSession>,
    mut log: ResMut<VrLog>,
    menu: Option<Res<MenuView>>,
) {
    let pads = vr.controllers.filter(|c| c.active && vr.shown);
    let down = pads.is_some_and(|c| c.button(Input::RightStickClick));
    // A long frame (a stall) does not turn a click into a hold.
    let dt = time.delta_secs().min(0.1);
    if (down || log.held_s > 0.0) && log.hold(down, dt) {
        info!("vr.log: {}", if log.open { "opened" } else { "closed" });
    }
    // In the menu the left stick moves through the menu.
    if log.shown
        && !menu.is_some_and(|m| m.open)
        && let Some(c) = pads
    {
        let y = c.stick(Input::LeftStick)[1];
        if y.abs() > SCROLL_DEAD_ZONE {
            log.stick(y, dt);
        }
    }
}

/// Builds the panel when it is to be seen, takes it away when not.
#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system
fn panel(
    mut commands: Commands,
    time: Res<Time<Real>>,
    vr: Res<VrSession>,
    mut log: ResMut<VrLog>,
    source: Option<Res<VrLogSource>>,
    menu: Option<Res<MenuView>>,
    parts: Query<Entity, With<VrLogPart>>,
    assets: (
        Option<ResMut<Assets<Image>>>,
        Option<ResMut<Assets<Mesh>>>,
        Option<ResMut<Assets<StandardMaterial>>>,
    ),
) {
    let want = log.open && vr.shown && !menu.is_some_and(|m| m.open);
    if !want {
        if log.shown {
            log.shown = false;
            for e in &parts {
                commands.entity(e).despawn();
            }
        }
        return;
    }
    let (Some(mut images), Some(mut meshes), Some(mut materials)) = assets else {
        return;
    };
    if !log.shown {
        log.shown = true;
        log.next_refresh_s = 0.0;
        spawn(&mut commands, &mut images, &mut meshes, &mut materials);
    }
    let now = time.elapsed_secs();
    if now >= log.next_refresh_s
        && let Some(source) = source
    {
        log.refresh(*source);
        log.next_refresh_s = now + REFRESH_S;
    }
}

fn spawn(
    commands: &mut Commands,
    images: &mut Assets<Image>,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
) {
    let [w, h] = PANEL_PX;
    let picture = images.add(Image::new_target_texture(
        w,
        h,
        TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    let camera = commands
        .spawn((
            Camera2d,
            Camera {
                order: -11,
                clear_color: ClearColorConfig::Custom(Color::srgb(0.02, 0.025, 0.035)),
                ..default()
            },
            RenderTarget::Image(picture.clone().into()),
            VrLogPart,
        ))
        .id();
    let line = |s: &str, color: Color| {
        (
            Text::new(s),
            TextFont {
                font_size: FONT_PX.into(),
                ..default()
            },
            TextColor(color),
            TextLayout::no_wrap(),
        )
    };
    let blue = Color::srgb(0.53, 0.75, 0.82);
    commands
        .spawn((
            Node {
                width: px(w as f32),
                height: px(h as f32),
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(px(14)),
                border: UiRect::all(px(3)),
                ..default()
            },
            BorderColor::all(blue),
            UiTargetCamera(camera),
            VrLogPart,
        ))
        .with_children(|p| {
            p.spawn((
                Node {
                    height: px(52),
                    flex_shrink: 0.0,
                    ..default()
                },
                children![(line("Log", blue), TitleText)],
            ));
            // The newest line at the bottom.
            p.spawn(Node {
                flex_grow: 1.0,
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::FlexEnd,
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|body| {
                for i in 0..ROWS {
                    body.spawn((
                        Node {
                            height: px(ROW_PX),
                            flex_shrink: 0.0,
                            align_items: AlignItems::Center,
                            padding: UiRect::horizontal(px(6)),
                            overflow: Overflow::clip(),
                            display: Display::None,
                            ..default()
                        },
                        BackgroundColor(Color::NONE),
                        RowBox(i),
                        children![(line("", Color::WHITE), RowText(i))],
                    ));
                }
            });
            p.spawn((
                Node {
                    height: px(40),
                    flex_shrink: 0.0,
                    align_items: AlignItems::FlexEnd,
                    ..default()
                },
                children![line(HELP, blue)],
            ));
        });
    let height = PANEL_WIDTH_M * h as f32 / w as f32;
    commands.spawn((
        Mesh3d(meshes.add(Rectangle::new(PANEL_WIDTH_M, height))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color_texture: Some(picture),
            unlit: true,
            ..default()
        })),
        Transform::default(),
        GlobalTransform::default(),
        RenderLayers::layer(VR_LAYER),
        bevy::light::NotShadowCaster,
        VrLogPanel,
        VrLogPart,
    ));
}

/// Writes the rows into the panel.
#[allow(clippy::type_complexity)] // Bevy system queries
fn text(
    log: Res<VrLog>,
    mut title: Query<&mut Text, (With<TitleText>, Without<RowText>)>,
    mut boxes: Query<(&RowBox, &mut Node, &mut BackgroundColor)>,
    mut texts: Query<(&RowText, &mut Text, &mut TextColor), Without<TitleText>>,
) {
    if !log.shown {
        return;
    }
    let want = log.title();
    for mut t in &mut title {
        if t.0 != want {
            t.0.clone_from(&want);
        }
    }
    for (b, mut node, mut bg) in &mut boxes {
        let row = log.rows.get(b.0);
        let display = if row.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        let back = row.map_or(Color::NONE, |r| colours(r.level).1);
        if bg.0 != back {
            bg.0 = back;
        }
    }
    for (i, mut t, mut c) in &mut texts {
        let Some(row) = log.rows.get(i.0) else {
            continue;
        };
        if t.0 != row.text {
            t.0.clone_from(&row.text);
        }
        let colour = colours(row.level).0;
        if c.0 != colour {
            c.0 = colour;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_xr::controllers::{ControllerState, InputValue};

    /// A made-up log of 100 lines; line 97 an error, line 98 a warning.
    fn source(count: usize, back: usize) -> LogTail {
        let all: Vec<String> = (0..100)
            .map(|i| {
                let letter = match i {
                    97 => "E",
                    98 => "W",
                    _ => "I",
                };
                format!("+{i:8}.000 {letter} line {i}")
            })
            .collect();
        let end = all.len() - back.min(all.len());
        LogTail {
            added: 100,
            kept: 100,
            errors: 1,
            warnings: 1,
            lines: all[end.saturating_sub(count)..end].to_vec(),
        }
    }

    #[test]
    fn a_page_log_line_has_its_level_and_a_short_form() {
        let r = parse_line("+  12.345 E rs cargo:bevy_render-0.20/src/view/mod.rs:12 no surface");
        assert_eq!(r.level, Level::Error);
        assert_eq!(r.text, "12.3 E rs mod.rs:12 no surface");
        assert_eq!(parse_line("+   1.000 ! uncaught x").level, Level::Error);
        assert_eq!(parse_line("+   1.000 W careful").level, Level::Warning);
        assert_eq!(parse_line("+   1.000 P page hidden").level, Level::Page);
        assert_eq!(parse_line("+   1.000 D detail").level, Level::Debug);
        assert_eq!(parse_line("+   1.000 L ocw-web: x").level, Level::Info);
        // Anything else is shown as it is, on one line.
        assert_eq!(parse_line("a\nstack").text, "a stack");
    }

    #[test]
    fn errors_and_warnings_stand_out() {
        let (e, w, i) = (
            colours(Level::Error),
            colours(Level::Warning),
            colours(Level::Info),
        );
        assert!(e.0 != i.0 && w.0 != i.0 && e.0 != w.0);
        assert!(e.1 != Color::NONE && w.1 != Color::NONE && i.1 == Color::NONE);
    }

    #[test]
    fn long_lines_wrap_and_are_cut_after_three_rows() {
        let rows = wrap("one two three four five six", 10, 3);
        assert_eq!(rows, ["one two", "  three", "  four fi…"]);
        assert!(rows.iter().all(|r| r.chars().count() <= 10));
        assert_eq!(wrap("short", 10, 3), ["short"]);
        // No space to break at: broken in the word.
        assert_eq!(
            wrap("abcdefghijklmnop", 8, 3),
            ["abcdefgh", "  ijklmn", "  op"]
        );
        assert_eq!(wrap("", 8, 3), [""]);
    }

    #[test]
    fn the_newest_lines_fill_the_panel_from_the_bottom() {
        let lines: Vec<String> = (0..40).map(|i| format!("+  {i}.0 I line {i}")).collect();
        let rows = layout(&lines, ROWS, COLS);
        assert_eq!(rows.len(), ROWS);
        assert!(rows.last().unwrap().text.ends_with("line 39"));
        assert!(rows[0].text.ends_with(&format!("line {}", 40 - ROWS)));
        // A long newest line takes rows; older ones leave at the top.
        let mut long = lines.clone();
        long.push(format!("+  40.0 E {}", "word ".repeat(60)));
        let rows = layout(&long, ROWS, COLS);
        assert_eq!(rows.len(), ROWS);
        assert_eq!(rows.iter().filter(|r| r.level == Level::Error).count(), 3);
        assert_eq!(layout(&[], ROWS, COLS), []);
    }

    #[test]
    fn the_stick_scrolls_back_and_forward_within_the_log() {
        let mut log = VrLog::default();
        log.set_open(true);
        log.refresh(VrLogSource(source));
        // A resting thumb does nothing.
        log.stick(0.2, 1.0);
        assert_eq!(log.back, 0);
        // Pushed up for a second: far back; a little: a few lines.
        log.stick(1.0, 1.0);
        assert_eq!(log.back, 30);
        log.refresh(VrLogSource(source));
        assert!(log.rows.last().unwrap().text.ends_with("line 69"));
        assert!(log.title().ends_with("30 lines back"), "{}", log.title());
        log.stick(-0.5, 1.0);
        assert!(log.back < 30 && log.back > 25, "{}", log.back);
        // Never past either end.
        log.stick(-1.0, 100.0);
        assert_eq!(log.back, 0);
        log.stick(1.0, 100.0);
        assert_eq!(log.back, 99);
        // Opened again: at the newest.
        log.set_open(false);
        log.set_open(true);
        assert_eq!(log.back, 0);
        assert_eq!(log.title(), "Log · 1 error · 1 warning · newest");
    }

    #[test]
    fn scrolled_back_the_view_stays_on_its_lines() {
        fn grown(count: usize, back: usize) -> LogTail {
            let mut t = source(count, back.saturating_sub(5));
            t.added = 105;
            t.kept = 105;
            t
        }
        let mut log = VrLog::default();
        log.set_open(true);
        log.refresh(VrLogSource(source));
        log.scroll(20);
        log.refresh(VrLogSource(grown));
        assert_eq!(log.back, 25, "five new lines, five further back");
        // Following (back 0) stays at the newest.
        log.scroll(isize::MIN);
        log.added = 100;
        log.refresh(VrLogSource(grown));
        assert_eq!(log.back, 0);
    }

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            ocw_render::console::ConsoleCorePlugin,
        ))
        .init_asset::<Image>()
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .init_resource::<VrSession>()
        .insert_resource(VrLogSource(source))
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_millis(100),
        ))
        .add_plugins(VrLogPlugin);
        app
    }

    /// The right stick's click `down` for `frames` frames of 0.1 s.
    fn click(app: &mut App, down: bool, frames: usize) {
        let mut c = ControllerState::at_rest(true);
        c.set(Input::RightStickClick, InputValue::Button(down));
        let mut vr = app.world_mut().resource_mut::<VrSession>();
        vr.shown = true;
        vr.controllers = Some(c);
        for _ in 0..frames {
            app.update();
        }
    }

    fn parts(app: &mut App) -> usize {
        let mut q = app.world_mut().query_filtered::<(), With<VrLogPart>>();
        q.iter(app.world()).count()
    }

    #[test]
    fn only_a_held_click_toggles_and_once_per_press() {
        let mut log = VrLog::default();
        // A short click (the recentre) leaves the panel closed.
        assert!(!log.hold(true, 0.2));
        assert!(!log.hold(false, 0.2));
        assert!(!log.hold(true, 0.5));
        assert!(!log.open);
        assert!(log.hold(true, 0.2), "held 0.7 s");
        assert!(log.open);
        assert!(!log.hold(true, 5.0), "still held: no second toggle");
        log.hold(false, 0.1);
        assert!(log.hold(true, 1.0));
        assert!(!log.open);
    }

    /// Holding the right stick's click opens the panel and the next hold
    /// closes it; closed it has no entities and never asks for lines.
    #[test]
    fn holding_the_right_stick_click_opens_and_closes_the_panel() {
        let mut app = app();
        click(&mut app, false, 3);
        click(&mut app, true, 3);
        click(&mut app, false, 2);
        assert_eq!(parts(&mut app), 0, "a short click is not for the log");
        assert_eq!(app.world().resource::<VrLog>().asked, 0);
        click(&mut app, true, 12);
        assert!(app.world().resource::<VrLog>().shown);
        assert_eq!(parts(&mut app), 3, "camera, picture's root, panel");
        assert_eq!(app.world().resource::<VrLog>().rows.len(), ROWS);
        let mut q = app.world_mut().query::<(&RowText, &Text)>();
        assert!(q.iter(app.world()).any(|(_, t)| t.0.ends_with("E line 97")));
        click(&mut app, false, 2);
        click(&mut app, true, 12);
        assert!(!app.world().resource::<VrLog>().open);
        assert_eq!(parts(&mut app), 0);
        let asked = app.world().resource::<VrLog>().asked;
        click(&mut app, false, 5);
        assert_eq!(app.world().resource::<VrLog>().asked, asked);
    }

    /// PC VR: the panel floats ahead of the rider's eye point, turned with
    /// the bike.
    #[test]
    fn in_pc_vr_the_panel_floats_ahead_of_the_rider() {
        let mut app = app();
        // A rider at (10, 1.5, 20), turned a quarter to the left.
        let anchor = ocw_xr::Pose::new(
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Vec3::new(10.0, 1.5, 20.0),
        );
        app.insert_resource(VrState {
            anchor: Some(anchor),
            ..default()
        });
        app.world_mut().resource_mut::<VrSession>().shown = true;
        app.world_mut().resource_mut::<VrLog>().set_open(true);
        app.update();
        app.update();
        let mut q = app
            .world_mut()
            .query_filtered::<&Transform, With<VrLogPanel>>();
        let t = *q.single(app.world()).unwrap();
        // Ahead is −X after that turn.
        let want = Vec3::new(10.0 - PANEL_AHEAD_M, 1.5 - PANEL_BELOW_M, 20.0);
        assert!(t.translation.distance(want) < 1e-5, "{}", t.translation);
        assert!(t.rotation.angle_between(anchor.orientation) < 1e-3);
    }

    /// Outside the headset there is no panel; with the menu open it makes
    /// way.
    #[test]
    fn the_panel_is_only_in_the_headset_and_not_over_the_menu() {
        let mut app = app();
        app.world_mut().resource_mut::<VrLog>().set_open(true);
        app.update();
        assert_eq!(parts(&mut app), 0, "not in the headset");
        app.world_mut().resource_mut::<VrSession>().shown = true;
        app.update();
        app.update();
        assert!(parts(&mut app) > 0);
        app.insert_resource(MenuView {
            open: true,
            ..default()
        });
        app.update();
        app.update();
        assert_eq!(parts(&mut app), 0);
        assert!(app.world().resource::<VrLog>().open, "back after the menu");
    }
}
