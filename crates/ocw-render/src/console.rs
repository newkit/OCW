//! In-game console (spec §2.9).
//!
//! Plugins register commands with [`ConsoleAppExt::console_command`]. Each
//! command has a clap argument definition, help text, a permission level and a
//! handler that gets exclusive access to the [`World`]. Commands can be typed in
//! the overlay (toggle with `` ` `` or F12), queued programmatically with
//! [`ConsoleState::queue`], or run from a file with `exec <file>`.
//!
//! Tab completes the word before the cursor (command names, subcommands,
//! long flags, values; [`crate::completion`] has the rule): from the clap
//! definitions, and from the value providers commands register with
//! [`ConsoleAppExt::console_values`] for values only known at run time.
//! Only commands the session may run are offered.

use std::collections::{BTreeMap, VecDeque};

use bevy::app::AppExit;
use bevy::camera::RenderTarget;
use bevy::prelude::*;
use bevy::render::view::screenshot::Screenshot;
use bevy::window::{PrimaryWindow, WindowRef};
use bevy_egui::{
    EguiContext, EguiContexts, EguiPlugin, EguiPrimaryContextPass, EguiSchedule,
    PrimaryEguiContext, egui,
};
use clap::{Arg, ArgMatches, Command, value_parser};

use crate::camera::{
    CameraMode, CameraOrbit, CameraTilt, MAX_DISTANCE, MAX_PITCH, MIN_DISTANCE, MIN_PITCH,
};
use crate::completion::{TabCompleter, ValueQuery};
use crate::hud::{ShowFps, ShowGps, ShowHud, ShowProfile, Units};

/// Console with its egui overlay (toggle with `` ` `` or F12).
pub struct ConsolePlugin;

impl Plugin for ConsolePlugin {
    fn build(&self, app: &mut App) {
        // `noegui=1` (spec 14 Phase 10, 10G): no overlay, the commands
        // still run (queued, the page's `window.ocw.console`).
        if app
            .world()
            .get_resource::<crate::switches::RenderSwitches>()
            .is_some_and(|s| s.no_egui)
        {
            app.add_plugins(ConsoleCorePlugin)
                .add_systems(Update, toggle_console.before(run_pending_commands));
            return;
        }
        if !app.is_plugin_added::<EguiPlugin>() {
            app.add_plugins(EguiPlugin::default());
        }
        app.add_plugins(ConsoleCorePlugin)
            .add_systems(Update, toggle_console.before(run_pending_commands))
            .add_systems(PostUpdate, console_on_top)
            .add_systems(EguiPrimaryContextPass, console_ui);
    }
}

/// The camera the console (the primary egui context) draws on: the active
/// camera with the highest order that renders into the primary window.
/// While the workshop is open the world camera renders into the small ride
/// window (an image) and the workshop camera is the one on screen, so the
/// console is drawn over the workshop, not into the ride window (spec §14
/// Phase 4, 4M). `cams`: (entity, order, active, renders to the primary
/// window).
pub fn console_host(cams: impl IntoIterator<Item = (Entity, isize, bool, bool)>) -> Option<Entity> {
    cams.into_iter()
        .filter(|(_, _, active, window)| *active && *window)
        .max_by_key(|(e, order, _, _)| (*order, std::cmp::Reverse(*e)))
        .map(|(e, ..)| e)
}

/// Keeps the primary egui context on [`console_host`]: a fresh one on the
/// camera that becomes the one on screen (bevy_egui keeps a context's
/// textures – the font atlas – per camera entity: a moved context only sent
/// partial updates of an atlas the new camera never had, and drew nothing),
/// also when its camera was despawned (the workshop's, on closing). The old
/// camera keeps bevy_egui's (now empty) output components: its render
/// entity links an egui view that is only refreshed while they are there
/// (removing them left a stale link, and bevy_egui's transforms panicked).
#[allow(clippy::type_complexity)] // a Bevy system query
fn console_on_top(
    mut commands: Commands,
    // Not the safe area's UI camera (spec §3.2.3): the console stays on
    // the world's (or the workshop's) camera.
    cams: Query<(Entity, &Camera, Option<&RenderTarget>), Without<crate::safe_area::SafeUiCamera>>,
    hosts: Query<Entity, With<PrimaryEguiContext>>,
    primary: Query<Entity, With<PrimaryWindow>>,
) {
    let primary = primary.single().ok();
    let to_window = |t: Option<&RenderTarget>| match t {
        None | Some(RenderTarget::Window(WindowRef::Primary)) => true,
        Some(RenderTarget::Window(WindowRef::Entity(e))) => Some(*e) == primary,
        _ => false,
    };
    let Some(host) = console_host(
        cams.iter()
            .map(|(e, c, t)| (e, c.order, c.is_active, to_window(t))),
    ) else {
        return;
    };
    if hosts.iter().any(|e| e == host) && hosts.iter().count() == 1 {
        return;
    }
    for e in &hosts {
        if e != host {
            commands
                .entity(e)
                .remove::<(PrimaryEguiContext, EguiContext, EguiSchedule)>();
        }
    }
    if !hosts.iter().any(|e| e == host) {
        // A fresh context has no textures: whatever was loaded into the
        // old one must be loaded again (the studio's land-use map did not).
        let order = cams.get(host).map_or(0, |(_, c, _)| c.order);
        let was: Vec<String> = hosts.iter().map(|e| e.to_string()).collect();
        info!(
            "egui primary context: a fresh one on camera {host} (order {order}), was on [{}]",
            was.join(", ")
        );
        commands
            .entity(host)
            .insert((EguiContext::default(), PrimaryEguiContext));
    }
}

/// Command registry, state and execution without any UI or input handling.
/// Usable headless (tests, `--cmd` automation).
pub struct ConsoleCorePlugin;

impl Plugin for ConsoleCorePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ConsoleCommands>()
            .init_resource::<ConsoleValues>()
            .init_resource::<ConsoleState>()
            .init_resource::<ShowFps>()
            .init_resource::<crate::net_overlay::NetOverlay>()
            .init_resource::<crate::perf_graph::PerfGraph>()
            .init_resource::<ShowProfile>()
            .init_resource::<ShowGps>()
            .init_resource::<crate::hud::HudDetails>()
            .init_resource::<crate::navi_map::ShowMap>()
            .init_resource::<crate::navi_map::MapZoom>()
            .init_resource::<crate::navi_screens::NaviScreens>()
            .init_resource::<crate::navi_map::NaviMapInfo>()
            .init_resource::<crate::photo_preview::PhotoPreview>()
            .init_resource::<crate::voice_panel::VoicePanelMode>()
            .init_resource::<crate::voice_panel::FakeVoicePanel>()
            .init_resource::<crate::hud::HudBoxes>()
            .init_resource::<ShowHud>()
            .init_resource::<Units>()
            .init_resource::<CameraMode>()
            .init_resource::<CameraOrbit>()
            .init_resource::<crate::camera::FlightOrbit>()
            .init_resource::<crate::camera::SkyLook>()
            .init_resource::<crate::camera::CameraLens>()
            .init_resource::<CameraTilt>()
            .init_resource::<crate::drone_camera::DroneCamera>()
            .add_systems(
                Update,
                (
                    run_tab_request,
                    run_pending_commands.in_set(RunConsoleLines),
                )
                    .chain(),
            );
        register_builtin_commands(app);
    }
}

/// Who may run a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Permission {
    /// Always available.
    User,
    /// Only with a local server or in debug builds.
    Dev,
    /// Organizers / staff on a remote server; executed on the server.
    Admin,
}

/// A command handler. Returns the text to print, or an error message.
pub type Handler = fn(&mut World, &ArgMatches) -> Result<String, String>;

pub struct ConsoleCommand {
    pub level: Permission,
    pub command: Command,
    pub handler: Handler,
}

impl ConsoleCommand {
    /// A command with the given clap definition (its name is the command name).
    pub fn new(level: Permission, command: Command, handler: Handler) -> Self {
        Self {
            level,
            command: command.no_binary_name(false),
            handler,
        }
    }
}

#[derive(Resource, Default)]
pub struct ConsoleCommands(BTreeMap<String, ConsoleCommand>);

/// A value provider for Tab completion: the values an argument can take
/// now (setting keys, world ids, presets, …), unfiltered – the console
/// keeps the ones that match the typed word. It may look at the words
/// before ([`ValueQuery`]).
pub type ValueProvider = fn(&mut World, &ValueQuery) -> Vec<String>;

/// The value providers by (command path, argument id).
#[derive(Resource, Default)]
pub struct ConsoleValues(BTreeMap<(String, String), ValueProvider>);

pub trait ConsoleAppExt {
    fn console_command(&mut self, command: ConsoleCommand) -> &mut Self;

    /// Completes the values of argument `arg` (its clap id) of `command`
    /// (the command with its subcommands: `"world switch"`) with
    /// `provider` instead of the argument's `PossibleValue`s.
    fn console_values(&mut self, command: &str, arg: &str, provider: ValueProvider) -> &mut Self;
}

impl ConsoleAppExt for App {
    fn console_command(&mut self, command: ConsoleCommand) -> &mut Self {
        let name = command.command.get_name().to_owned();
        self.world_mut()
            .get_resource_or_insert_with(ConsoleCommands::default)
            .0
            .insert(name, command);
        self
    }

    fn console_values(&mut self, command: &str, arg: &str, provider: ValueProvider) -> &mut Self {
        self.world_mut()
            .get_resource_or_insert_with(ConsoleValues::default)
            .0
            .insert((command.to_owned(), arg.to_owned()), provider);
        self
    }
}

#[derive(Resource)]
pub struct ConsoleState {
    open: bool,
    input: String,
    log: Vec<String>,
    history: Vec<String>,
    history_pos: Option<usize>,
    pending: VecDeque<String>,
    /// Highest permission level the current session allows.
    pub permission: Permission,
    /// Tab completion: the cycle, the candidates listed under the input
    /// line and the one inserted.
    completer: TabCompleter,
    candidates: Vec<String>,
    selected: Option<usize>,
    /// A Tab to complete next frame: (cursor in bytes, Shift held).
    tab_request: Option<(usize, bool)>,
    /// Where the input line's cursor goes (bytes) after a completion.
    cursor_to: Option<usize>,
}

impl Default for ConsoleState {
    fn default() -> Self {
        Self {
            open: false,
            input: String::new(),
            log: vec!["Open Cycling World console – type 'help'".into()],
            history: Vec::new(),
            history_pos: None,
            pending: VecDeque::new(),
            permission: Permission::User,
            completer: TabCompleter::default(),
            candidates: Vec::new(),
            selected: None,
            tab_request: None,
            cursor_to: None,
        }
    }
}

impl ConsoleState {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    /// Queues a command line to run in the next frame.
    pub fn queue(&mut self, line: impl Into<String>) {
        self.pending.push_back(line.into());
    }

    /// No line waits to run.
    pub fn is_idle(&self) -> bool {
        self.pending.is_empty()
    }

    /// Appends a line to the console output (also logged).
    pub fn print(&mut self, line: impl Into<String>) {
        let line = line.into();
        info!(target: "console", "{line}");
        self.log.push(line);
        if self.log.len() > 500 {
            self.log.drain(..100);
        }
    }

    pub fn log(&self) -> &[String] {
        &self.log
    }

    /// The command line being typed.
    pub fn input(&self) -> &str {
        &self.input
    }

    /// Replaces the command line (the cursor goes to its end); ends a
    /// completion cycle.
    pub fn set_input(&mut self, line: impl Into<String>) {
        self.input = line.into();
        self.cursor_to = Some(self.input.len());
        self.end_completion();
    }

    /// The completion candidates listed under the input line, and the one
    /// inserted while cycling through them.
    pub fn candidates(&self) -> (&[String], Option<usize>) {
        (&self.candidates, self.selected)
    }

    /// Tab (Shift+Tab: `backwards`) with the cursor at byte `cursor` of
    /// the input line (`None`: at its end), completed next frame.
    pub fn request_tab(&mut self, cursor: Option<usize>, backwards: bool) {
        self.tab_request = Some((cursor.unwrap_or(self.input.len()), backwards));
    }

    fn end_completion(&mut self) {
        self.completer.reset();
        self.candidates.clear();
        self.selected = None;
    }
}

/// The commands this session may run (name, clap definition).
fn allowed_commands(world: &World) -> Vec<(String, Command)> {
    let allowed = world.resource::<ConsoleState>().permission;
    world
        .resource::<ConsoleCommands>()
        .0
        .iter()
        .filter(|(_, c)| c.level <= allowed)
        .map(|(n, c)| (n.clone(), c.command.clone()))
        .collect()
}

/// Tab on the console's input line at byte `cursor` (see
/// [`crate::completion`]): the line, the cursor and the listed candidates
/// change in [`ConsoleState`].
pub fn tab_complete(world: &mut World, cursor: usize, backwards: bool) {
    let (line, mut completer) = {
        let mut s = world.resource_mut::<ConsoleState>();
        (s.input.clone(), std::mem::take(&mut s.completer))
    };
    let cursor = (0..=cursor.min(line.len()))
        .rev()
        .find(|&i| line.is_char_boundary(i))
        .unwrap_or(0);
    let r = completer.tab(&line, cursor, backwards, |before| {
        let commands = allowed_commands(world);
        let refs: Vec<(&str, &Command)> = commands.iter().map(|(n, c)| (n.as_str(), c)).collect();
        let providers = world.resource::<ConsoleValues>().0.clone();
        crate::completion::complete(before, &refs, &mut |q| {
            let p = providers.get(&(q.path.to_owned(), q.arg.to_owned()))?;
            Some(p(world, q))
        })
    });
    let mut s = world.resource_mut::<ConsoleState>();
    s.completer = completer;
    s.input = r.line;
    s.cursor_to = Some(r.cursor);
    s.candidates = r.candidates;
    s.selected = r.selected;
}

/// Runs the Tab the overlay saw last frame.
fn run_tab_request(world: &mut World) {
    if let Some((cursor, backwards)) = world.resource_mut::<ConsoleState>().tab_request.take() {
        tab_complete(world, cursor, backwards);
    }
}

/// Splits a command line into words; double quotes group words.
pub fn split_line(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut has_word = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                has_word = true;
            }
            c if c.is_whitespace() && !quoted => {
                if has_word {
                    words.push(std::mem::take(&mut current));
                    has_word = false;
                }
            }
            c => {
                current.push(c);
                has_word = true;
            }
        }
    }
    if has_word {
        words.push(current);
    }
    words
}

/// The queued lines run here; what queues before it runs in the same frame.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct RunConsoleLines;

fn run_pending_commands(world: &mut World) {
    while let Some(line) = world.resource_mut::<ConsoleState>().pending.pop_front() {
        let words = split_line(&line);
        if words.is_empty() || words[0].starts_with('#') {
            continue;
        }
        world
            .resource_mut::<ConsoleState>()
            .print(format!("> {line}"));
        let result = execute(world, &words);
        let mut state = world.resource_mut::<ConsoleState>();
        match result {
            Ok(out) if out.is_empty() => {}
            Ok(out) => out.lines().for_each(|l| state.print(l)),
            Err(err) => err.lines().for_each(|l| state.print(format!("error: {l}"))),
        }
    }
}

fn execute(world: &mut World, words: &[String]) -> Result<String, String> {
    let name = &words[0];
    let found = world
        .resource::<ConsoleCommands>()
        .0
        .get(name)
        .map(|c| (c.level, c.command.clone(), c.handler));
    let Some((level, command, handler)) = found else {
        return Err(format!("unknown command '{name}' – type 'help'"));
    };
    let allowed = world.resource::<ConsoleState>().permission;
    if level > allowed {
        return Err(format!(
            "'{name}' needs {level:?} permission (this session allows {allowed:?})"
        ));
    }
    let matches = command
        .try_get_matches_from(words)
        .map_err(|e| e.render().to_string().trim_end().to_owned())?;
    handler(world, &matches)
}

/// Whether `line` would run: a registered command, its arguments valid
/// for its definition – without running it (the tests that check a
/// setting's apply line reaches its consumer, spec 11.4.3 T8). The error
/// is the one the console would print.
pub fn check_line(world: &World, line: &str) -> Result<(), String> {
    let words = split_line(line);
    let name = words.first().ok_or("an empty line")?;
    let command = world
        .get_resource::<ConsoleCommands>()
        .and_then(|c| c.0.get(name))
        .ok_or_else(|| format!("unknown command '{name}' – type 'help'"))?;
    command
        .command
        .clone()
        .try_get_matches_from(&words)
        .map(|_| ())
        .map_err(|e| e.render().to_string().trim_end().to_owned())
}

fn toggle_console(keys: Res<ButtonInput<KeyCode>>, mut state: ResMut<ConsoleState>) {
    if keys.just_pressed(KeyCode::Backquote) || keys.just_pressed(KeyCode::F12) {
        state.open = !state.open;
        state.input.retain(|c| c != '`');
    }
}

/// The input line's egui id (its cursor is set after a completion).
const INPUT_ID: &str = "ocw-console-input";

/// How many completion candidates the list under the input line shows.
const MAX_LISTED: usize = 80;

/// The height of the console's printed lines (egui points): 260, less where
/// a junction's arrows start higher (`choice_top`) – they stay in sight and
/// under the finger (spec 2.2.1). `below`: what stands under the lines.
fn log_height(choice_top: Option<f32>, below: f32) -> f32 {
    // The window's place from the top, its margins and a gap.
    const AROUND: f32 = 8.0 + 2.0 * 8.0 + 8.0;
    choice_top
        .map_or(260.0, |top| (top - AROUND - below).min(260.0))
        .max(20.0)
}

fn console_ui(
    mut contexts: EguiContexts,
    mut state: ResMut<ConsoleState>,
    junction: Option<Res<crate::junction_clear::JunctionBox>>,
) -> Result {
    if !state.open {
        return Ok(());
    }
    let ctx = contexts.ctx_mut()?;
    let width = ctx.content_rect().width() - 24.0;
    let state = &mut *state;
    let listing = !state.candidates.is_empty();
    // The input line, and the candidates under it.
    let below = if listing { 120.0 } else { 40.0 };
    let lines = log_height(junction.and_then(|j| j.rect).map(|r| r.min.y), below);
    let input_id = egui::Id::new(INPUT_ID);
    // After a completion (or `console input`): the cursor where it ends.
    if let Some(at) = state.cursor_to.take() {
        let at = if state.input.is_char_boundary(at) {
            at
        } else {
            state.input.len()
        };
        let chars = state.input[..at].chars().count();
        let mut edit = egui::text_edit::TextEditState::load(ctx, input_id).unwrap_or_default();
        edit.cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(chars),
            )));
        edit.store(ctx, input_id);
    }
    egui::Window::new("Console")
        .title_bar(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 8.0])
        .fixed_size([width, lines + below])
        .frame(
            egui::Frame::new()
                .fill(egui::Color32::from_black_alpha(220))
                .inner_margin(8.0)
                .corner_radius(6.0),
        )
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .max_height(lines)
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for line in &state.log {
                        ui.label(
                            egui::RichText::new(line)
                                .monospace()
                                .color(egui::Color32::LIGHT_GRAY),
                        );
                    }
                });
            // Tab and Shift+Tab stay in the line (no focus change, no tab
            // character): they complete.
            let output = egui::TextEdit::singleline(&mut state.input)
                .id(input_id)
                .font(egui::TextStyle::Monospace)
                .desired_width(f32::INFINITY)
                .hint_text("command (Tab completes)")
                .event_filter(egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: false,
                })
                .show(ui);
            let response = &output.response.response;
            response.request_focus();
            let typed = response.changed();
            state.input.retain(|c| c != '`');
            let cursor_chars = output
                .cursor_range
                .map_or(usize::MAX, |r| r.primary.index.0);
            let (enter, up, down, tab, shift) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::Enter),
                    i.key_pressed(egui::Key::ArrowUp),
                    i.key_pressed(egui::Key::ArrowDown),
                    i.key_pressed(egui::Key::Tab),
                    i.modifiers.shift,
                )
            });
            if typed {
                state.end_completion();
            }
            if enter && !state.input.trim().is_empty() {
                let line = std::mem::take(&mut state.input);
                state.history.push(line.clone());
                state.history_pos = None;
                state.pending.push_back(line);
                state.end_completion();
            } else if tab {
                let cursor = state
                    .input
                    .char_indices()
                    .nth(cursor_chars)
                    .map_or(state.input.len(), |(b, _)| b);
                state.request_tab(Some(cursor), shift);
            } else if up && !state.history.is_empty() {
                let pos = state
                    .history_pos
                    .map_or(state.history.len() - 1, |p| p.saturating_sub(1));
                state.history_pos = Some(pos);
                state.input = state.history[pos].clone();
                state.end_completion();
            } else if down && let Some(p) = state.history_pos {
                if p + 1 < state.history.len() {
                    state.history_pos = Some(p + 1);
                    state.input = state.history[p + 1].clone();
                } else {
                    state.history_pos = None;
                    state.input.clear();
                }
                state.end_completion();
            }
            if listing {
                candidate_list(ui, &state.candidates, state.selected);
            }
        });
    Ok(())
}

/// The completion candidates under the input line, the inserted one
/// highlighted.
fn candidate_list(ui: &mut egui::Ui, candidates: &[String], selected: Option<usize>) {
    egui::ScrollArea::vertical()
        .id_salt("ocw-console-candidates")
        .max_height(64.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                for (i, c) in candidates.iter().take(MAX_LISTED).enumerate() {
                    let text = egui::RichText::new(c).monospace();
                    let text = if Some(i) == selected {
                        text.color(egui::Color32::BLACK)
                            .background_color(egui::Color32::from_rgb(240, 200, 80))
                    } else {
                        text.color(egui::Color32::from_rgb(150, 200, 255))
                    };
                    ui.label(text);
                }
                if candidates.len() > MAX_LISTED {
                    ui.label(
                        egui::RichText::new(format!("… {} more", candidates.len() - MAX_LISTED))
                            .monospace()
                            .color(egui::Color32::GRAY),
                    );
                }
            });
        });
}

/// `camera.fov`'s argument: degrees within [`crate::camera::LENS_FOV_DEG`]
/// (radians out), or `default` (`None`: the default 45°).
fn parse_lens_fov(v: &str) -> Result<Option<f32>, String> {
    if v == "default" {
        return Ok(None);
    }
    let deg: f32 = v
        .parse()
        .map_err(|_| format!("'{v}': degrees or 'default'"))?;
    let (lo, hi) = crate::camera::LENS_FOV_DEG;
    if !(lo..=hi).contains(&deg) {
        return Err(format!("{deg}°: the field of view is {lo}-{hi}°"));
    }
    Ok(Some(deg.to_radians()))
}

fn register_builtin_commands(app: &mut App) {
    use Permission::*;
    app.console_command(ConsoleCommand::new(
        User,
        Command::new("help")
            .about("List commands, or show help for one command")
            .arg(Arg::new("command")),
        |world, m| {
            let commands = world.resource::<ConsoleCommands>();
            if let Some(name) = m.get_one::<String>("command") {
                let c = commands
                    .0
                    .get(name)
                    .ok_or(format!("unknown command '{name}'"))?;
                return Ok(c.command.clone().render_long_help().to_string());
            }
            let allowed = world.resource::<ConsoleState>().permission;
            Ok(commands
                .0
                .iter()
                .filter(|(_, c)| c.level <= allowed)
                .map(|(name, c)| {
                    let about = c
                        .command
                        .get_about()
                        .map(|a| a.to_string())
                        .unwrap_or_default();
                    format!("{name:<20} {about}")
                })
                .collect::<Vec<_>>()
                .join("\n"))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("console")
            .about("Open, close or toggle the console overlay; 'input TEXT' types TEXT into it, 'tab' presses Tab (scripts, tests)")
            .arg(
                Arg::new("action")
                    .value_parser(["open", "close", "toggle", "input", "tab"])
                    .default_value("toggle"),
            )
            .arg(Arg::new("text").help("input: the command line to type")),
        |world, m| {
            let action = m.get_one::<String>("action").map(String::as_str);
            if action == Some("tab") {
                // After this command's own line went into the log.
                let at = world.resource::<ConsoleState>().input.len();
                tab_complete(world, at, false);
                world.resource_mut::<ConsoleState>().open = true;
                return Ok(String::new());
            }
            let mut state = world.resource_mut::<ConsoleState>();
            state.open = match action {
                Some("open") => true,
                Some("close") => false,
                Some("input") => {
                    let text = m.get_one::<String>("text").cloned().unwrap_or_default();
                    state.set_input(text);
                    true
                }
                _ => !state.open,
            };
            Ok(String::new())
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("clear").about("Clear the console output"),
        |world, _| {
            world.resource_mut::<ConsoleState>().log.clear();
            Ok(String::new())
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("echo")
            .about("Print text")
            .arg(Arg::new("text").num_args(0..)),
        |_, m| {
            Ok(m.get_many::<String>("text")
                .map(|v| v.cloned().collect::<Vec<_>>().join(" "))
                .unwrap_or_default())
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("exec")
            .about("Run the commands in a file, one per line")
            .arg(Arg::new("file").required(true)),
        |world, m| {
            let path = m.get_one::<String>("file").expect("required");
            let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
            let mut state = world.resource_mut::<ConsoleState>();
            // Run the file's commands next, before anything queued after `exec`.
            for line in text.lines().rev() {
                state.pending.push_front(line.to_owned());
            }
            Ok(String::new())
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("fps")
            .about("Show or hide the FPS counter")
            .arg(Arg::new("on").value_parser(["on", "off"])),
        |world, m| {
            let mut show = world.resource_mut::<ShowFps>();
            show.0 = match m.get_one::<String>("on").map(String::as_str) {
                Some("on") => true,
                Some(_) => false,
                None => !show.0,
            };
            Ok(format!("fps counter {}", if show.0 { "on" } else { "off" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("net.overlay")
            .about("Show or hide the network overlay (round trip, jitter, loss, playback delay, snapshot age, corrections, guessing, inputs; spec 6.2.1 N12)")
            .arg(Arg::new("on").value_parser(["on", "off"])),
        |world, m| {
            let mut o = world.resource_mut::<crate::net_overlay::NetOverlay>();
            o.show = match m.get_one::<String>("on").map(String::as_str) {
                Some("on") => true,
                Some(_) => false,
                None => !o.show,
            };
            Ok(format!("network overlay {}", if o.show { "on" } else { "off" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud")
            .about("Show or hide the HUD")
            .arg(Arg::new("on").value_parser(["on", "off"])),
        |world, m| {
            let mut show = world.resource_mut::<ShowHud>();
            show.0 = match m.get_one::<String>("on").map(String::as_str) {
                Some("on") => true,
                Some(_) => false,
                None => !show.0,
            };
            Ok(format!("HUD {}", if show.0 { "on" } else { "off" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.units")
            .about("Units of speed and distance in the HUD")
            .arg(
                Arg::new("units")
                    .required(true)
                    .value_parser(["metric", "imperial"]),
            ),
        |world, m| {
            let units: Units = m.get_one::<String>("units").expect("required").parse()?;
            *world.resource_mut::<Units>() = units;
            Ok(format!("HUD units {units:?}"))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.profile")
            .about("Show or hide the elevation profile of the road ahead")
            .arg(Arg::new("on").value_parser(["on", "off"])),
        |world, m| {
            let mut show = world.resource_mut::<ShowProfile>();
            show.0 = match m.get_one::<String>("on").map(String::as_str) {
                Some("on") => true,
                Some(_) => false,
                None => !show.0,
            };
            Ok(format!(
                "elevation profile {}",
                if show.0 { "on" } else { "off" }
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.gps")
            .about("Show or hide the GPS line (bottom left: latitude, longitude, altitude)")
            .arg(Arg::new("on").value_parser(["on", "off"])),
        |world, m| {
            let mut show = world.resource_mut::<ShowGps>();
            show.0 = match m.get_one::<String>("on").map(String::as_str) {
                Some("on") => true,
                Some(_) => false,
                None => !show.0,
            };
            Ok(format!("GPS line {}", if show.0 { "on" } else { "off" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.details")
            .about("Show or hide the HUD details: a grid ride's road blocks, the timestamp, on a phone the GPS line (debug; setting display.hud_details)")
            .arg(Arg::new("on").value_parser(["on", "off"])),
        |world, m| {
            let mut show = world.resource_mut::<crate::hud::HudDetails>();
            show.0 = match m.get_one::<String>("on").map(String::as_str) {
                Some("on") => true,
                Some(_) => false,
                None => !show.0,
            };
            Ok(format!("HUD details {}", if show.0 { "on" } else { "off" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        Dev,
        Command::new("dev.hud_credit")
            .about("A made-up credit line in the HUD's top panel, as real weather has one (tests, pictures); without a text: none")
            .arg(Arg::new("text").num_args(0..).trailing_var_arg(true)),
        |world, m| {
            let text = m
                .get_many::<String>("text")
                .map(|t| t.cloned().collect::<Vec<_>>().join(" "))
                .filter(|t| !t.is_empty());
            let said = text.clone().unwrap_or_else(|| "none".into());
            world.insert_resource(crate::hud::FakeCredit(text));
            Ok(format!("HUD credit: {said}"))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.map")
            .about("Show or hide the navigation map (bottom right; setting display.map)")
            .arg(Arg::new("on").value_parser(["on", "off"])),
        |world, m| {
            let mut show = world.resource_mut::<crate::navi_map::ShowMap>();
            show.0 = match m.get_one::<String>("on").map(String::as_str) {
                Some("on") => true,
                Some(_) => false,
                None => !show.0,
            };
            Ok(format!(
                "navigation map {}",
                if show.0 { "on" } else { "off" }
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.navi")
            .about("The navi's screens: next (as N: after the last the navi hides), a screen that is on (map, ride, climb, totals, status, own1 - own8) or its number; without a word the one shown")
            .arg(Arg::new("screen")),
        |world, m| {
            use crate::navi_map::ShowMap;
            use crate::navi_screens::{NaviScreen, NaviScreens};
            let visible = world.resource::<ShowMap>().0;
            let visible = match m.get_one::<String>("screen").map(String::as_str) {
                None => visible,
                Some("next") => world.resource_mut::<NaviScreens>().press(visible),
                Some(s) => {
                    let s = world
                        .resource::<NaviScreens>()
                        .find(s)
                        .map_err(|e| format!("hud.navi: {e}"))?;
                    world.resource_mut::<NaviScreens>().choose(s);
                    true
                }
            };
            world.resource_mut::<ShowMap>().0 = visible;
            Ok(format!(
                "navi {}",
                world
                    .resource::<NaviScreens>()
                    .shown(visible)
                    .map_or("hidden", NaviScreen::word)
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.navi.auto")
            .about("When the navi switches by itself: off, crashes (Status for 5 s), climbs (Climb until the top) or both (setting display.navi_auto)")
            .arg(Arg::new("when").value_parser(["off", "crashes", "climbs", "both"])),
        |world, m| {
            use crate::navi_screens::{AutoSwitch, NaviScreens};
            let mut s = world.resource_mut::<NaviScreens>();
            if let Some(a) = m
                .get_one::<String>("when")
                .and_then(|w| AutoSwitch::parse(w))
            {
                s.auto = a;
            }
            Ok(format!("navi switches automatically: {}", s.auto.word()))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.navi.screens")
            .about("The navi's screens in their order with commas, NAME:off for one N leaves out: map, ride, climb, totals, status, own1 - own8 (setting display.navi_screens)")
            .arg(Arg::new("screens")),
        |world, m| {
            use crate::navi_screens::NaviScreens;
            let mut s = world.resource_mut::<NaviScreens>();
            if let Some(list) = m.get_one::<String>("screens") {
                s.configure(|c| c.set_screens(list))?;
            }
            Ok(format!(
                "navi screens: {}",
                crate::navi_config::screens_text(s.config().screens())
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.navi.fields")
            .about("What the navi's screen ride, totals or own1 - own8 shows: 1, 2, 4, 6 or 8 values with commas (settings display.navi_ride, display.navi_totals, display.navi_own1 - 8)")
            .arg(Arg::new("screen").required(true))
            .arg(Arg::new("fields")),
        |world, m| {
            use crate::navi_screens::{NaviScreen, NaviScreens};
            let word = m.get_one::<String>("screen").expect("required");
            let screen = NaviScreen::parse(word)
                .ok_or_else(|| format!("ride, totals or own1 - own8, not {word}"))?;
            let mut s = world.resource_mut::<NaviScreens>();
            if let Some(list) = m.get_one::<String>("fields") {
                s.configure(|c| c.set_fields(screen, list))?;
            }
            Ok(format!(
                "navi screen {}: {}",
                screen.word(),
                crate::navi_config::fields_text(s.config().fields(screen))
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.navi.max_hr")
            .about("The maximum heart rate the navi's heart rate zone is worked out from (bpm; setting display.navi_max_heart_rate)")
            .arg(Arg::new("bpm").value_parser(clap::value_parser!(u32).range(120..=220))),
        |world, m| {
            use crate::navi_screens::NaviScreens;
            let mut s = world.resource_mut::<NaviScreens>();
            if let Some(bpm) = m.get_one::<u32>("bpm") {
                s.configure(|c| c.max_heart_rate = *bpm);
            }
            Ok(format!(
                "maximum heart rate {} bpm",
                s.config().max_heart_rate
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.map.zoom")
            .about("The navigation map's zoom: auto, 1 (closest) - 7, in, out or next (the zoom key; setting display.map_zoom)")
            .arg(Arg::new("zoom")),
        |world, m| {
            use ocw_map::navi::ZoomMode;
            let now = world.resource::<crate::navi_map::MapZoom>().0;
            let shown = world
                .resource::<crate::navi_map::NaviMapInfo>()
                .level
                .saturating_sub(1);
            let mode = match m.get_one::<String>("zoom").map(String::as_str) {
                None => {
                    let i = world.resource::<crate::navi_map::NaviMapInfo>().level;
                    return Ok(format!("map zoom {} (showing {i})", now.label()));
                }
                Some("next") => now.cycle(),
                Some("in") => now.step(true, shown),
                Some("out") => now.step(false, shown),
                Some(v) => ZoomMode::parse(v)
                    .ok_or_else(|| format!("map zoom: auto, 1-7, in, out or next, not {v}"))?,
            };
            world.resource_mut::<crate::navi_map::MapZoom>().0 = mode;
            Ok(format!("map zoom {}", mode.label()))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.photo_preview")
            .about("Show or hide the 3-second preview of a photo just saved (screenshot, ride photographer)")
            .arg(Arg::new("on").value_parser(["on", "off"])),
        |world, m| {
            let mut p = world.resource_mut::<crate::photo_preview::PhotoPreview>();
            p.enabled = match m.get_one::<String>("on").map(String::as_str) {
                Some("on") => true,
                Some(_) => false,
                None => !p.enabled,
            };
            Ok(format!(
                "photo preview {}",
                if p.enabled { "on" } else { "off" }
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("hud.voice")
            .about("The voice status panel (top right, spec 7.1.13): off, compact (folds to icons when nothing changes) or full; no word: the next of them")
            .arg(Arg::new("mode").value_parser(crate::voice_panel::VoicePanelMode::NAMES)),
        |world, m| {
            use crate::voice_panel::VoicePanelMode;
            let now = *world.resource::<VoicePanelMode>();
            let mode = match m.get_one::<String>("mode") {
                Some(v) => VoicePanelMode::parse(v).ok_or_else(|| {
                    format!("voice HUD: off, compact or full, not {v}")
                })?,
                None => now.next(),
            };
            *world.resource_mut::<VoicePanelMode>() = mode;
            Ok(format!("voice HUD {}", mode.name()))
        },
    ))
    .console_command(ConsoleCommand::new(
        Dev,
        Command::new("dev.voice_hud")
            .about("Dev (scenes, tests): show the voice status panel in a made-up state without a voice call; none: the call's own again; no word: what shows and whether it lies clear under the top-right lines")
            .arg(Arg::new("state").value_parser(crate::voice_panel::DEMO_STATES)),
        |world, m| {
            use crate::voice_panel::{FakeVoicePanel, VoicePanelInfo, demo};
            match m.get_one::<String>("state") {
                Some(v) => {
                    world.resource_mut::<FakeVoicePanel>().0 = demo(v);
                    Ok(format!("voice HUD shows: {v}"))
                }
                None => {
                    let boxes = world.resource::<crate::hud::HudBoxes>();
                    let layout = match (boxes.voice_panel, boxes.voice_clear()) {
                        (None, _) => "not shown".to_owned(),
                        (Some(p), Ok(())) => format!(
                            "at {:.0},{:.0} {:.0}x{:.0}, clear under {} line(s)",
                            p[0],
                            p[1],
                            p[2],
                            p[3],
                            boxes.top_right_lines.len()
                        ),
                        (Some(_), Err(e)) => format!("LAYOUT: {e}"),
                    };
                    let rows = world
                        .get_resource::<VoicePanelInfo>()
                        .map(|i| i.rows.join(" | "))
                        .unwrap_or_default();
                    Ok(format!("voice HUD {layout}: {rows}"))
                }
            }
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("rider.gps")
            .about("Show the rider's GPS position (lat, lon, altitude; the HUD's GPS line)"),
        |world, _| match world
            .get_resource::<crate::RideView>()
            .and_then(|v| v.position)
        {
            Some((lat, lon, alt)) => Ok(format!(
                "{}\n{lat:.6}, {lon:.6}",
                crate::hud::gps_line(lat, lon, alt, crate::hud::Units::Metric)
            )),
            None => Err("no GPS position (this route has no geographic origin)".into()),
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("camera.tilt")
            .about("Tilt the chase camera with the road: on, off, or the fraction of the slope angle (0-1)")
            .arg(Arg::new("value")),
        |world, m| {
            let mut tilt = world.resource_mut::<CameraTilt>();
            match m.get_one::<String>("value").map(String::as_str) {
                None => tilt.enabled = !tilt.enabled,
                Some("on") => tilt.enabled = true,
                Some("off") => tilt.enabled = false,
                Some(v) => {
                    let f: f32 = v
                        .parse()
                        .map_err(|_| format!("'{v}': expected on, off or 0-1"))?;
                    if !(0.0..=1.0).contains(&f) {
                        return Err(format!("'{v}': the fraction is 0-1"));
                    }
                    tilt.fraction = f;
                    tilt.enabled = f > 0.0;
                }
            }
            Ok(if tilt.enabled {
                format!(
                    "camera tilt on ({:.0} % of the slope, at most {:.0} degrees)",
                    tilt.fraction * 100.0,
                    tilt.max.to_degrees()
                )
            } else {
                "camera tilt off".into()
            })
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("camera.mode")
            .about("Set the camera perspective")
            .arg(
                Arg::new("mode")
                    .required(true)
                    .value_parser(["chase", "side", "top"]),
            ),
        |world, m| {
            let mode: CameraMode = m.get_one::<String>("mode").expect("required").parse()?;
            *world.resource_mut::<CameraMode>() = mode;
            Ok(format!("camera mode {mode:?}"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("camera.drone")
            .about("Dev (videos, spec §2.11): the camera on the ride photographer's drone while it flies – pov (its camera's view), follow (behind and aside of it) or off")
            .arg(Arg::new("mode").value_parser(["pov", "follow", "off"])),
        |world, m| {
            use crate::drone_camera::{DroneCamera, drone_of};
            if let Some(v) = m.get_one::<String>("mode") {
                *world.resource_mut::<DroneCamera>() = v.parse()?;
            }
            let mode = *world.resource::<DroneCamera>();
            let flying = world
                .get_resource::<crate::RideView>()
                .and_then(drone_of)
                .is_some();
            Ok(format!(
                "drone camera {}{}",
                mode.label(),
                match (mode, flying) {
                    (DroneCamera::Off, _) => "",
                    (_, true) => " (a drone is out)",
                    (_, false) => " (waits for a drone: `photographer drone`)",
                }
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("camera.closeup")
            .about("A close-up of the own rider (scenes, spec §14 Phase 4, 4N): the face, a hand, or off; yaw (0 = behind, 180 = in front) and pitch in degrees, distance in m")
            .arg(Arg::new("on").required(true).value_parser(["face", "left-hand", "right-hand", "off"]))
            .arg(Arg::new("yaw").allow_negative_numbers(true).value_parser(value_parser!(f32)))
            .arg(Arg::new("pitch").allow_negative_numbers(true).value_parser(value_parser!(f32)))
            .arg(Arg::new("distance").value_parser(value_parser!(f32)))
            .arg(
                Arg::new("rider")
                    .long("rider")
                    .value_parser(value_parser!(u32))
                    .help("Another rider's face (a rider id; scenes, Phase 4 Q24)"),
            ),
        |world, m| {
            use crate::camera::{CloseUp, CloseUpOn, CloseUpShot};
            let rider = m.get_one::<u32>("rider").map(|r| ocw_core::RiderId(*r));
            let on = m.get_one::<String>("on").expect("required").clone();
            let yaw = m.get_one::<f32>("yaw").copied().unwrap_or(150.0).to_radians();
            let pitch = m.get_one::<f32>("pitch").copied().unwrap_or(15.0).to_radians();
            let distance = m.get_one::<f32>("distance").copied().unwrap_or(0.5).clamp(0.2, 3.0);
            let shot = match on.as_str() {
                "face" => Some(CloseUpShot {
                    yaw,
                    pitch,
                    distance,
                    screen_x: 0.0,
                    on: CloseUpOn::Face,
                    rider,
                }),
                "left-hand" => Some(CloseUpShot::hand(0, yaw, pitch, distance)),
                "right-hand" => Some(CloseUpShot::hand(1, yaw, pitch, distance)),
                _ => None,
            };
            world.insert_resource(CloseUp(shot));
            Ok(match shot {
                Some(_) => format!(
                    "close-up on the {on}: yaw {:.0}, pitch {:.0}, {distance:.2} m",
                    yaw.to_degrees(),
                    pitch.to_degrees()
                ),
                None => "close-up off".into(),
            })
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("blink")
            .about("The riders' blinks (scenes and tests, spec 14 Phase 4 Q33 (b)): auto (every 3 – 6 s within 6 m), off (eyes open), closed, or a share 0 … 1 held")
            .arg(Arg::new("mode").required(true).value_parser(|s: &str| {
                ocw_assets::blink::Control::parse(s)
                    .ok_or_else(|| format!("{s:?}: auto, off, closed or 0 … 1"))
            })),
        |world, m| {
            let mode = *m
                .get_one::<ocw_assets::blink::Control>("mode")
                .expect("required");
            world.insert_resource(crate::riders::BlinkControl(mode));
            Ok(match mode {
                ocw_assets::blink::Control::Auto => "riders blink (within 6 m)".into(),
                ocw_assets::blink::Control::Open => "riders' eyes stay open".into(),
                ocw_assets::blink::Control::Held(k) => {
                    format!("riders' eyes held {:.0} % closed (within 6 m)", k * 100.0)
                }
            })
        },
    ))
    .console_command(ConsoleCommand::new(
        Dev,
        Command::new("dev.grip")
            .about("Hold a grip on the road hoods (scenes, spec 14 Phase 4 Q31): draped, handshake, or auto (the schedule)")
            .arg(Arg::new("grip").required(true).value_parser(["draped", "handshake", "auto"])),
        |world, m| {
            let grip = m.get_one::<String>("grip").expect("required");
            let held = match grip.as_str() {
                "draped" => Some(false),
                "handshake" => Some(true),
                _ => None,
            };
            world.insert_resource(crate::riders::GripOverride(held));
            Ok(match held {
                Some(_) => format!("every rider holds the hoods {grip}"),
                None => "the hoods' grip follows the schedule".into(),
            })
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("camera.orbit")
            .about("Orbit the chase camera (in unicorn mode: around the unicorn, until you look around): yaw (0 = behind, 180 = in front) and pitch in degrees, distance in m")
            .arg(Arg::new("yaw").required(true).allow_negative_numbers(true).value_parser(value_parser!(f32)))
            .arg(Arg::new("pitch").required(true).allow_negative_numbers(true).value_parser(value_parser!(f32)))
            .arg(Arg::new("distance").value_parser(value_parser!(f32))),
        |world, m| {
            let mut orbit = world.resource_mut::<CameraOrbit>();
            orbit.yaw = m.get_one::<f32>("yaw").expect("required").to_radians();
            orbit.pitch = m
                .get_one::<f32>("pitch")
                .expect("required")
                .to_radians()
                .clamp(MIN_PITCH, MAX_PITCH);
            if let Some(d) = m.get_one::<f32>("distance") {
                orbit.distance = d.clamp(MIN_DISTANCE, MAX_DISTANCE);
            }
            let orbit = *orbit;
            // In flight around the unicorn, until the rider looks around.
            if world
                .get_resource::<crate::RideView>()
                .is_some_and(|v| v.flight.is_some())
            {
                world.resource_mut::<crate::camera::FlightOrbit>().0 = Some(orbit);
            }
            Ok(format!(
                "camera orbit yaw {:.0}, pitch {:.0}, distance {:.1} m",
                orbit.yaw.to_degrees(),
                orbit.pitch.to_degrees(),
                orbit.distance
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("camera.fov")
            .about("The ride camera's vertical field of view in degrees (10-120; a photo's, to repeat it), or 'default' (45)")
            .arg(Arg::new("degrees").required(true)),
        |world, m| {
            let v = m.get_one::<String>("degrees").expect("required");
            let mut lens = world.resource_mut::<crate::camera::CameraLens>();
            lens.fov_y = parse_lens_fov(v)?;
            Ok(format!("camera field of view {:.1}° (vertical)", lens.fov().to_degrees()))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("camera.aim")
            .about("Turn the chase camera's view off the rider, in degrees: yaw (right +) and pitch (up +), to frame the rider like a photo; 'camera.aim 0 0' looks at the rider again")
            .arg(Arg::new("yaw").required(true).allow_negative_numbers(true).value_parser(value_parser!(f32)))
            .arg(Arg::new("pitch").allow_negative_numbers(true).value_parser(value_parser!(f32))),
        |world, m| {
            let max = crate::camera::LENS_AIM_MAX_DEG;
            let yaw = m.get_one::<f32>("yaw").copied().unwrap_or(0.0).clamp(-max, max);
            let pitch = m.get_one::<f32>("pitch").copied().unwrap_or(0.0).clamp(-max, max);
            let mut lens = world.resource_mut::<crate::camera::CameraLens>();
            lens.aim_yaw = yaw.to_radians();
            lens.aim_pitch = pitch.to_radians();
            Ok(format!("camera aim yaw {yaw:.1}°, pitch {pitch:.1}°"))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("camera.look")
            .about("Look at the sky from just behind the rider: azimuth (0 = north, 90 = east) and elevation in degrees; 'camera.look off' returns to the chase camera")
            .arg(Arg::new("azimuth").required(true).allow_negative_numbers(true))
            .arg(Arg::new("elevation").allow_negative_numbers(true).value_parser(value_parser!(f32))),
        |world, m| {
            let az = m.get_one::<String>("azimuth").expect("required");
            let mut look = world.resource_mut::<crate::camera::SkyLook>();
            if az == "off" {
                look.0 = None;
                return Ok("camera: chase".into());
            }
            let az: f32 = az.parse().map_err(|_| format!("azimuth: not a number: {az}"))?;
            let el = m.get_one::<f32>("elevation").copied().unwrap_or(20.0).clamp(-10.0, 90.0);
            look.0 = Some((az.rem_euclid(360.0), el));
            Ok(format!("camera looking at azimuth {:.0}°, elevation {el:.0}°", az.rem_euclid(360.0)))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("screenshot")
            .about("Save a screenshot of the window (in a headset session: the left eye): JPEG with its time in EXIF (a .png path: PNG), by default OCW-<time>.jpg in media/ of the ride's folder in the OCW folder (OCW/Activities/YYYY-MM-DD_HH-MM_<route>/media); in the browser into the chosen activities folder or a download; previewed in the HUD")
            .arg(Arg::new("path")),
        |world, m| {
            use crate::photo_preview::{Caption, PhotoShot};
            let meta = crate::stamp::ShotMeta::of(world);
            // The browser app (spec §14 Phase 10 B6, §2.11 Q3): the photos
            // folder or a download.
            if let Some(sink) = world.get_resource::<crate::stamp::ShotSink>().cloned() {
                let name = m
                    .get_one::<String>("path")
                    .cloned()
                    .unwrap_or_else(|| crate::stamp::photo_name(&meta.time, "jpg"));
                world
                    .commands()
                    .spawn((Screenshot::primary_window(), PhotoShot))
                    .observe(crate::stamp::sink_shot(name.clone(), meta, sink));
                return Ok(format!("screenshot: saving {name}"));
            }
            let folder = world.get_resource::<crate::stamp::PhotoFolder>().cloned();
            let (path, caption) = match (m.get_one::<String>("path"), folder) {
                (Some(p), _) => {
                    let name = std::path::Path::new(p)
                        .file_name()
                        .map_or(p.clone(), |n| n.to_string_lossy().into_owned());
                    (p.into(), Caption::screenshot(format!("Saved as {name}")))
                }
                (None, Some(f)) => (
                    f.new_file(&crate::stamp::photo_name(&meta.time, "jpg"))?,
                    Caption::screenshot(format!("Saved to {}", f.label)),
                ),
                (None, None) => (
                    std::path::PathBuf::from("screenshot.jpg"),
                    Caption::screenshot("Saved as screenshot.jpg"),
                ),
            };
            // A headset session: the left eye, as `--screenshot` (the
            // window is the mirror, with the flat HUD over it).
            let headset = world
                .get_resource::<crate::vr::VrConfig>()
                .is_some_and(|c| c.mode == crate::vr::VrMode::Headset);
            let eye = world
                .get_resource::<crate::vr::EyeImages>()
                .map(|e| e.eyes[0].clone());
            let (source, what) = match (eye, crate::autoshot::shot_from(true, headset, true)) {
                (Some(eye), crate::autoshot::ShotFrom::LeftEye) if headset => {
                    (Screenshot::image(eye), "the left eye")
                }
                _ => (Screenshot::primary_window(), "the window"),
            };
            world
                .commands()
                .spawn((source, PhotoShot))
                .observe(crate::stamp::save_photo_shot(path.clone(), meta, caption));
            Ok(format!("saving a screenshot of {what} to {}", path.display()))
        },
    ))
    .console_command(ConsoleCommand::new(
        User,
        Command::new("quit").about("Exit the application"),
        |world, _| {
            world.write_message(AppExit::Success);
            Ok("bye".into())
        },
    ))
    // `help COMMAND`: the commands this session may run.
    .console_values("help", "command", |world, _| {
        let allowed = world.resource::<ConsoleState>().permission;
        world
            .resource::<ConsoleCommands>()
            .0
            .iter()
            .filter(|(_, c)| c.level <= allowed)
            .map(|(n, _)| n.clone())
            .collect()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_line_handles_quotes() {
        assert_eq!(
            split_line("  echo a  \"b c\" d"),
            vec!["echo", "a", "b c", "d"]
        );
        assert_eq!(split_line("echo \"\""), vec!["echo", ""]);
        assert!(split_line("   ").is_empty());
    }

    /// Regression (spec §14 Phase 4, 4M): while the workshop is open the
    /// console was drawn into the ride window (the world camera renders
    /// into an image then); it must follow the camera on screen.
    #[test]
    fn the_console_is_drawn_by_the_camera_on_screen() {
        let mut ids = World::new();
        let ids: Vec<Entity> = (0..4).map(|_| ids.spawn_empty().id()).collect();
        let e = |i: usize| ids[i];
        // The world camera alone; then the workshop's camera on top while
        // the world camera renders into the ride window (an image).
        assert_eq!(console_host([(e(1), 0, true, true)]), Some(e(1)));
        assert_eq!(
            console_host([
                (e(1), 0, true, false),
                (e(2), 1, true, true),
                (e(3), 0, true, false)
            ]),
            Some(e(2))
        );
        assert_eq!(console_host([(e(1), 0, false, true)]), None);
        assert_eq!(console_host([(e(1), 0, true, false)]), None);

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_systems(PostUpdate, console_on_top);
        let world_cam = app
            .world_mut()
            .spawn((
                Camera::default(),
                RenderTarget::Window(WindowRef::Primary),
                EguiContext::default(),
                PrimaryEguiContext,
            ))
            .id();
        app.update();
        let has = |app: &App, cam| app.world().get::<PrimaryEguiContext>(cam).is_some();
        assert!(has(&app, world_cam));
        // The workshop opens: the world camera into the ride window, the
        // workshop camera (order 1) on screen.
        *app.world_mut().get_mut::<RenderTarget>(world_cam).unwrap() =
            RenderTarget::Image(Handle::<Image>::default().into());
        let workshop = app
            .world_mut()
            .spawn((Camera {
                order: 1,
                ..default()
            },))
            .id();
        app.update();
        assert!(has(&app, workshop), "the console is over the workshop");
        assert!(!has(&app, world_cam));
        let w = app.world();
        assert!(w.get::<EguiContext>(world_cam).is_none());
        assert!(w.get::<EguiSchedule>(world_cam).is_none(), "one pass only");
        // Its (empty) output stays: bevy_egui's render view of the camera.
        assert!(w.get::<bevy_egui::EguiRenderOutput>(world_cam).is_some());
        assert!(w.get::<EguiContext>(workshop).is_some());
        assert!(w.get::<EguiSchedule>(workshop).is_some());
        // Closed: the workshop camera goes, the world camera is on screen.
        app.world_mut().despawn(workshop);
        *app.world_mut().get_mut::<RenderTarget>(world_cam).unwrap() =
            RenderTarget::Window(WindowRef::Primary);
        app.update();
        assert!(has(&app, world_cam));
        assert_eq!(
            app.world_mut()
                .query_filtered::<Entity, With<PrimaryEguiContext>>()
                .iter(app.world())
                .count(),
            1
        );
    }

    #[test]
    fn permissions_are_ordered() {
        assert!(Permission::User < Permission::Dev && Permission::Dev < Permission::Admin);
    }

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin));
        app.console_command(ConsoleCommand::new(
            Permission::Dev,
            Command::new("dev.thing"),
            |_, _| Ok("did it".into()),
        ));
        app
    }

    fn run(app: &mut App, line: &str) -> Vec<String> {
        app.world_mut().resource_mut::<ConsoleState>().log.clear();
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        app.world().resource::<ConsoleState>().log().to_vec()
    }

    #[test]
    fn runs_commands_and_checks_permissions() {
        let mut app = app();
        assert_eq!(
            run(&mut app, "echo hello world"),
            vec!["> echo hello world", "hello world"]
        );
        assert!(run(&mut app, "fps on")[1].contains("on"));
        assert!(app.world().resource::<ShowFps>().0);
        assert_eq!(run(&mut app, "net.overlay on")[1], "network overlay on");
        assert!(
            app.world()
                .resource::<crate::net_overlay::NetOverlay>()
                .show
        );
        assert_eq!(run(&mut app, "net.overlay")[1], "network overlay off");
        assert_eq!(run(&mut app, "hud off")[1], "HUD off");
        assert!(!app.world().resource::<ShowHud>().0);
        assert_eq!(run(&mut app, "hud")[1], "HUD on");
        assert_eq!(run(&mut app, "hud.units imperial")[1], "HUD units Imperial");
        assert_eq!(*app.world().resource::<Units>(), Units::Imperial);
        assert!(run(&mut app, "hud.units furlongs")[1].starts_with("error:"));
        assert!(run(&mut app, "nope")[1].starts_with("error: unknown command"));
        assert!(run(&mut app, "dev.thing")[1].contains("needs Dev permission"));
        app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
        assert_eq!(run(&mut app, "dev.thing")[1], "did it");
        // clap validation errors are shown, not panicked on.
        assert!(run(&mut app, "fps maybe")[1].starts_with("error:"));
        // camera.mode parses and sets the resource; bad values are errors.
        assert!(run(&mut app, "camera.mode top")[1].contains("Top"));
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::Top);
        assert!(run(&mut app, "camera.mode sideways")[1].starts_with("error:"));
        // camera.drone is a dev command (spec §2.11, videos).
        {
            use crate::drone_camera::DroneCamera;
            app.world_mut().resource_mut::<ConsoleState>().permission = Permission::User;
            assert!(run(&mut app, "camera.drone pov")[1].contains("needs Dev permission"));
            assert_eq!(*app.world().resource::<DroneCamera>(), DroneCamera::Off);
            app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
            assert!(run(&mut app, "camera.drone pov")[1].starts_with("drone camera pov"));
            assert_eq!(*app.world().resource::<DroneCamera>(), DroneCamera::Pov);
            assert!(run(&mut app, "camera.drone follow")[1].starts_with("drone camera follow"));
            assert_eq!(*app.world().resource::<DroneCamera>(), DroneCamera::Follow);
            assert!(run(&mut app, "camera.drone")[1].starts_with("drone camera follow"));
            assert!(run(&mut app, "camera.drone sideways")[1].starts_with("error:"));
            assert!(run(&mut app, "camera.drone off")[1].starts_with("drone camera off"));
            assert_eq!(*app.world().resource::<DroneCamera>(), DroneCamera::Off);
        }
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::Top);
        // camera.orbit sets the orbit in degrees, clamped.
        assert!(run(&mut app, "camera.orbit 90 30 12")[1].starts_with("camera orbit yaw 90"));
        let o = *app.world().resource::<CameraOrbit>();
        assert!((o.yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-5 && o.distance == 12.0);
        run(&mut app, "camera.orbit -45 200");
        assert_eq!(app.world().resource::<CameraOrbit>().pitch, MAX_PITCH);
        // camera.fov and camera.aim set the lens (photo matching); limits
        // and bad values are errors, 'default' and 0 0 undo them.
        {
            use crate::camera::{CameraLens, DEFAULT_FOV};
            assert_eq!(*app.world().resource::<CameraLens>(), CameraLens::default());
            assert!(run(&mut app, "camera.fov 67")[1].starts_with("camera field of view 67.0°"));
            let fov = app.world().resource::<CameraLens>().fov();
            assert!((fov - 67f32.to_radians()).abs() < 1e-5);
            assert!(run(&mut app, "camera.fov 5")[1].starts_with("error:"));
            assert!(run(&mut app, "camera.fov wide")[1].starts_with("error:"));
            assert!(
                (app.world().resource::<CameraLens>().fov() - fov).abs() < 1e-6,
                "kept"
            );
            assert!(run(&mut app, "camera.aim -9.5 1.5")[1].starts_with("camera aim yaw -9.5°"));
            let lens = *app.world().resource::<CameraLens>();
            assert!((lens.aim_yaw + 9.5f32.to_radians()).abs() < 1e-6);
            assert!((lens.aim_pitch - 1.5f32.to_radians()).abs() < 1e-6);
            run(&mut app, "camera.aim 300 -300");
            let lens = *app.world().resource::<CameraLens>();
            assert!((lens.aim_yaw - 60f32.to_radians()).abs() < 1e-6, "clamped");
            assert!(
                (lens.aim_pitch + 60f32.to_radians()).abs() < 1e-6,
                "clamped"
            );
            run(&mut app, "camera.fov default");
            run(&mut app, "camera.aim 0 0");
            let lens = *app.world().resource::<CameraLens>();
            assert_eq!(lens, CameraLens::default());
            assert_eq!(lens.fov(), DEFAULT_FOV);
        }
        // hud.profile toggles or sets the elevation profile.
        assert!(app.world().resource::<ShowProfile>().0, "on by default");
        assert!(run(&mut app, "hud.profile")[1].ends_with("off"));
        assert!(!app.world().resource::<ShowProfile>().0);
        assert!(run(&mut app, "hud.profile on")[1].ends_with("on"));
        assert!(app.world().resource::<ShowProfile>().0);
        assert!(run(&mut app, "hud.profile maybe")[1].starts_with("error:"));
        // hud.map toggles or sets the navigation map; hud.map.zoom.
        use crate::navi_map::{MapZoom, ShowMap};
        use ocw_map::navi::ZoomMode;
        assert!(app.world().resource::<ShowMap>().0, "on by default");
        assert_eq!(run(&mut app, "hud.map")[1], "navigation map off");
        assert!(!app.world().resource::<ShowMap>().0);
        assert_eq!(run(&mut app, "hud.map on")[1], "navigation map on");
        assert_eq!(app.world().resource::<MapZoom>().0, ZoomMode::Auto);
        assert_eq!(run(&mut app, "hud.map.zoom 3")[1], "map zoom 3");
        assert_eq!(app.world().resource::<MapZoom>().0, ZoomMode::Fixed(2));
        assert_eq!(run(&mut app, "hud.map.zoom in")[1], "map zoom 2");
        assert_eq!(run(&mut app, "hud.map.zoom next")[1], "map zoom 3");
        assert_eq!(run(&mut app, "hud.map.zoom auto")[1], "map zoom auto");
        assert!(run(&mut app, "hud.map.zoom 9")[1].starts_with("error:"));
        // hud.navi: the navi's screens; hud.navi.auto the switching.
        assert_eq!(run(&mut app, "hud.navi")[1], "navi map");
        assert_eq!(run(&mut app, "hud.navi next")[1], "navi ride");
        assert_eq!(run(&mut app, "hud.navi 5")[1], "navi status");
        assert_eq!(run(&mut app, "hud.navi next")[1], "navi hidden");
        assert!(!app.world().resource::<ShowMap>().0);
        assert_eq!(run(&mut app, "hud.navi totals")[1], "navi totals");
        assert!(app.world().resource::<ShowMap>().0);
        assert!(run(&mut app, "hud.navi 6")[1].starts_with("error:"));
        assert!(run(&mut app, "hud.navi.auto")[1].ends_with("both"));
        assert!(run(&mut app, "hud.navi.auto climbs")[1].ends_with("climbs"));
        assert!(run(&mut app, "hud.navi.auto often")[1].starts_with("error:"));
        // camera.tilt: on/off, or the fraction of the slope angle.
        assert!(app.world().resource::<CameraTilt>().enabled);
        assert_eq!(run(&mut app, "camera.tilt off")[1], "camera tilt off");
        assert!(!app.world().resource::<CameraTilt>().enabled);
        assert!(run(&mut app, "camera.tilt 0.5")[1].starts_with("camera tilt on (50 %"));
        let t = *app.world().resource::<CameraTilt>();
        assert!(t.enabled && t.fraction == 0.5);
        assert!(run(&mut app, "camera.tilt 2")[1].starts_with("error:"));
        assert!(run(&mut app, "camera.tilt steep")[1].starts_with("error:"));
        assert_eq!(app.world().resource::<CameraTilt>().fraction, 0.5);
        run(&mut app, "camera.tilt");
        assert!(!app.world().resource::<CameraTilt>().enabled);
        // help lists commands.
        assert!(run(&mut app, "help").iter().any(|l| l.starts_with("echo")));
    }

    fn tab(app: &mut App, line: &str) -> (String, Vec<String>) {
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .set_input(line);
        tab_complete(app.world_mut(), line.len(), false);
        let s = app.world().resource::<ConsoleState>();
        (s.input().to_owned(), s.candidates().0.to_vec())
    }

    /// Tab in the console: names, values from the clap definition and
    /// from a provider, and never a command the session may not run
    /// (spec §2.9: no dev commands on a remote server).
    #[test]
    fn tab_completes_by_permission_and_providers() {
        let mut app = app();
        app.console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("pick").arg(Arg::new("thing")),
            |_, _| Ok(String::new()),
        ))
        .console_values("pick", "thing", |_, q| {
            assert_eq!(q.words, ["pick"]);
            vec!["apple".into(), "apricot".into(), "banana".into()]
        });
        assert_eq!(tab(&mut app, "hud.u").0, "hud.units ");
        assert_eq!(tab(&mut app, "hud.units i").0, "hud.units imperial ");
        assert_eq!(tab(&mut app, "pick b").0, "pick banana ");
        let (line, listed) = tab(&mut app, "pick a");
        assert_eq!((line.as_str(), listed.len()), ("pick ap", 2));
        // The next Tab inserts the first of the list.
        tab_complete(app.world_mut(), line.len(), false);
        assert_eq!(
            app.world().resource::<ConsoleState>().input(),
            "pick apple "
        );
        assert_eq!(
            app.world().resource::<ConsoleState>().candidates().1,
            Some(0)
        );
        // Dev commands: only where they can run.
        assert_eq!(tab(&mut app, "dev.").0, "dev.");
        assert!(tab(&mut app, "help dev.").1.is_empty());
        app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
        assert_eq!(tab(&mut app, "dev.t").0, "dev.thing ");
        assert_eq!(tab(&mut app, "help dev.t").0, "help dev.thing ");
        // Typing ends the list.
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .set_input("x");
        assert!(
            app.world()
                .resource::<ConsoleState>()
                .candidates()
                .0
                .is_empty()
        );
        // The overlay's Tab is run the next frame; `console input` / `tab`
        // do the same from scripts.
        run(&mut app, "console input \"hud.pr\"");
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .request_tab(None, false);
        app.update();
        assert_eq!(
            app.world().resource::<ConsoleState>().input(),
            "hud.profile "
        );
        run(&mut app, "console input hud");
        run(&mut app, "console tab");
        let s = app.world().resource::<ConsoleState>();
        assert!(s.is_open());
        assert_eq!(s.input(), "hud");
        assert_eq!(
            s.candidates().0,
            [
                "hud",
                "hud.details",
                "hud.gps",
                "hud.map",
                "hud.map.zoom",
                "hud.navi",
                "hud.navi.auto",
                "hud.navi.fields",
                "hud.navi.max_hr",
                "hud.navi.screens",
                "hud.photo_preview",
                "hud.profile",
                "hud.units",
                "hud.voice"
            ]
        );
    }

    /// The GPS line's commands (shared by both apps since spec 3.40):
    /// `hud.gps` switches the line, `rider.gps` prints the position.
    #[test]
    fn gps_commands() {
        let mut app = app();
        assert!(app.world().resource::<ShowGps>().0, "on by default");
        assert_eq!(run(&mut app, "hud.gps off")[1], "GPS line off");
        assert!(!app.world().resource::<ShowGps>().0);
        assert_eq!(run(&mut app, "hud.gps")[1], "GPS line on");
        assert!(run(&mut app, "rider.gps")[1].starts_with("error: no GPS position"));
        // The photo preview's switch (setting display.photo_preview).
        assert!(
            app.world()
                .resource::<crate::photo_preview::PhotoPreview>()
                .enabled,
            "on by default"
        );
        assert_eq!(
            run(&mut app, "hud.photo_preview off")[1],
            "photo preview off"
        );
        assert!(
            !app.world()
                .resource::<crate::photo_preview::PhotoPreview>()
                .enabled
        );
        assert_eq!(run(&mut app, "hud.photo_preview")[1], "photo preview on");
        // The voice status panel's switch (setting display.voice_hud).
        use crate::voice_panel::{FakeVoicePanel, VoicePanelMode};
        assert_eq!(
            *app.world().resource::<VoicePanelMode>(),
            VoicePanelMode::Compact,
            "on (compact) by default"
        );
        assert_eq!(run(&mut app, "hud.voice full")[1], "voice HUD full");
        assert_eq!(run(&mut app, "hud.voice")[1], "voice HUD off", "the next");
        assert_eq!(
            *app.world().resource::<VoicePanelMode>(),
            VoicePanelMode::Off
        );
        assert_eq!(run(&mut app, "hud.voice compact")[1], "voice HUD compact");
        assert!(run(&mut app, "hud.voice loud")[1].starts_with("error"));
        app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
        assert_eq!(
            run(&mut app, "dev.voice_hud others")[1],
            "voice HUD shows: others"
        );
        assert_eq!(
            app.world().resource::<FakeVoicePanel>().0,
            crate::voice_panel::demo("others")
        );
        assert!(run(&mut app, "dev.voice_hud")[1].starts_with("voice HUD not shown"));
        run(&mut app, "dev.voice_hud none");
        assert_eq!(app.world().resource::<FakeVoicePanel>().0, None);
        app.world_mut().resource_mut::<ConsoleState>().permission = Permission::User;
        let mut view = crate::RideView::new(ocw_world::Route::test_loop());
        view.position = Some((47.139961, 9.521512, 455.2));
        app.insert_resource(view);
        let out = run(&mut app, "rider.gps");
        assert_eq!(out[1], "47.13996° N  9.52151° E  455 m");
        assert_eq!(out[2], "47.139961, 9.521512");
    }

    /// `check_line` says whether a line would run without running it
    /// (spec 11.4.3 T8).
    #[test]
    fn check_line_checks_without_running() {
        let app = app();
        assert_eq!(check_line(app.world(), "hud.units imperial"), Ok(()));
        assert_eq!(*app.world().resource::<Units>(), Units::Metric, "not run");
        assert!(check_line(app.world(), "hud.units furlongs").is_err());
        let e = check_line(app.world(), "no.such.command 1").unwrap_err();
        assert!(e.starts_with("unknown command"), "{e}");
        assert!(check_line(app.world(), "").is_err());
    }
}
