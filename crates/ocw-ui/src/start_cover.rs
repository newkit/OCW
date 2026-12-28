//! The start cover (spec 3.2 *Start*; 14 Phase 10, 10B *Start*): the app
//! shows nothing of a scene before it is ready.
//!
//! - **Started into the workshop** (the browser's `?open=workshop|mirror`
//!   from the account page, 9.2.1 P6; the desktop with `--cmd "workshop
//!   open"`): an opaque cover lies over the window from the first frame
//!   until the workshop's scene is open and its frames have settled – the
//!   first thing seen is the workshop or the dressing room, never the
//!   rider on the test route behind it (the user, 2026-12-01: "whenever
//!   the game loads for dressing or workshop, for a quick moment the
//!   rider is visible on track").
//! - **A ride in the browser:** the loading screen stays (this cover) and
//!   the virtual trainer holds its power until the frame time has settled
//!   – the pipelines compiled, the first tiles uploaded – so the rider
//!   does not start while the frames stutter (the user, 2026-12-01: "in
//!   browser i noticed a little stuttering when the app just started, so
//!   maybe we should first wait for the image to stabilize before
//!   starting the ride?").
//!
//! [`SettleGate`] is the pure rule: [`SETTLE_FRAMES`] frames in a row
//! none longer than [`SETTLE_RATIO`] × their median plus
//! [`SETTLE_SLACK_S`] (stable, whatever the device's frame rate), at the
//! latest [`MAX_WAIT_S`] after the scene was ready.
//!
//! A ride's cover has no fixed time limit (spec 14 Phase 10, 10G *One
//! loading screen*): it stays until the ride is ready and settled, or
//! until the app shows an error ([`StartCover::fail`]) – a large world
//! on a slow connection may take minutes, and the loading screen says
//! what it is doing meanwhile ([`crate::loading_screen`]). Only the
//! workshop's cover goes after [`MAX_WORKSHOP_COVER_S`] (a sign-in that
//! never comes back must not leave a dark window).

use bevy::prelude::*;

/// Frames in a row that must be steady.
pub const SETTLE_FRAMES: usize = 20;
/// A steady frame is at most this × the median of the window …
pub const SETTLE_RATIO: f64 = 1.6;
/// … plus this (s): a few ms of jitter always count as steady.
pub const SETTLE_SLACK_S: f64 = 0.008;
/// A frame longer than this is never steady (s): a stall.
pub const STALL_S: f64 = 0.25;
/// The cover goes at the latest this long after the scene was ready (s).
pub const MAX_WAIT_S: f64 = 8.0;
/// The workshop's cover goes at the latest this long after the start,
/// ready or not (s; a sign-in that never comes back must not leave a
/// dark window). A ride's cover has no such limit.
pub const MAX_WORKSHOP_COVER_S: f64 = 45.0;
/// … or, while render pipelines still wait to be compiled, this long (s):
/// on WebGL 2 each compiles on the page's thread (1 – 1.6 s each in
/// Firefox on an old GPU, the user's log of 2026-12-14), better under the
/// cover with the trainer held than in the first minute of the ride.
pub const MAX_COMPILE_WAIT_S: f64 = 30.0;

/// The pure rule: is the frame time steady?
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SettleGate {
    /// The last frames' times (s), at most [`SETTLE_FRAMES`].
    window: Vec<f64>,
    /// Time since the scene was ready (s).
    pub ready_s: Option<f64>,
    /// Render pipelines wait to be compiled (set by the app each frame):
    /// the max wait grows to [`MAX_COMPILE_WAIT_S`].
    pub compiling: bool,
    /// Parts of the scene are not drawn yet (their pipelines are compiled
    /// off the frame's thread, so the frames are steady meanwhile): such a
    /// frame does not count as steady.
    pub undrawn: bool,
}

/// Why the cover went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// The frames settled.
    Settled,
    /// [`MAX_WAIT_S`] after the scene was ready.
    MaxWait,
    /// [`MAX_WORKSHOP_COVER_S`] after the start (the workshop only).
    Timeout,
    /// The app shows an error instead of the scene ([`StartCover::fail`]).
    Failed,
}

impl Opened {
    pub fn id(self) -> &'static str {
        match self {
            Self::Settled => "settled",
            Self::MaxWait => "max wait",
            Self::Timeout => "timeout",
            Self::Failed => "failed",
        }
    }
}

impl SettleGate {
    /// Whether the last frames are steady.
    pub fn steady(&self) -> bool {
        if self.window.len() < SETTLE_FRAMES {
            return false;
        }
        let mut sorted = self.window.clone();
        sorted.sort_by(f64::total_cmp);
        let median = sorted[sorted.len() / 2];
        let limit = (median * SETTLE_RATIO + SETTLE_SLACK_S).min(STALL_S);
        self.window.iter().all(|dt| *dt <= limit)
    }

    /// One frame of `dt_s`; `ready`: the scene is there (the workshop
    /// open, the ride's world loaded). Returns why the gate opens now, or
    /// `None` while it holds.
    pub fn frame(&mut self, dt_s: f64, ready: bool) -> Option<Opened> {
        if !ready {
            self.window.clear();
            self.ready_s = None;
            return None;
        }
        let waited = self.ready_s.map_or(0.0, |w| w + dt_s);
        self.ready_s = Some(waited);
        // The frame the scene became ready does not count (it may hold
        // the scene's whole spawn).
        if self.undrawn {
            self.window.clear();
        } else if waited > 0.0 {
            self.window.push(dt_s);
            if self.window.len() > SETTLE_FRAMES {
                self.window.remove(0);
            }
        }
        if self.steady() {
            Some(Opened::Settled)
        } else if waited >= MAX_WAIT_S && !(self.compiling && waited < MAX_COMPILE_WAIT_S) {
            Some(Opened::MaxWait)
        } else {
            None
        }
    }
}

/// What the cover waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverFor {
    /// The workshop's scene (or the dressing room).
    Workshop,
    /// A ride: its world, and the trainer holds until the frames settle.
    Ride,
}

impl CoverFor {
    pub fn id(self) -> &'static str {
        match self {
            Self::Workshop => "workshop",
            Self::Ride => "ride",
        }
    }
}

/// The start cover's state (insert it to cover the start; without it
/// nothing is covered).
#[derive(Resource, Debug, Clone)]
pub struct StartCover {
    pub cover: CoverFor,
    pub gate: SettleGate,
    /// Since the start (s).
    pub elapsed_s: f64,
    /// Frames drawn under the cover.
    pub frames: u32,
    /// The cover went: when (s since the start) and why.
    pub opened: Option<(f64, Opened)>,
    /// The scene the first uncovered frame showed (the browser test: in
    /// `?open=` mode always the workshop).
    pub first_shown: Option<&'static str>,
    /// The frames' times while covered and the first seconds after (ms,
    /// at most [`TRACE_FRAMES`]; the browser test's chart).
    pub trace_ms: Vec<f32>,
    /// Render pipelines compiled when the cover went
    /// ([`ocw_render::switches::compiled_total`]): the ones after it are
    /// the ride's stalls (14 Phase 10, 10G *Pipelines under the cover*).
    pub compiled_at_open: Option<u64>,
    /// The pipeline warm-up holds the cover (set each frame from
    /// [`ocw_render::warmup::PipelineWarmup::holds`]): the frames may have
    /// settled, the cover stays until the warm-up is done.
    pub warming: bool,
    /// The warm-up's state as the page reads it.
    pub warmup: Option<serde_json::Value>,
}

/// Frame times kept in [`StartCover::trace_ms`].
pub const TRACE_FRAMES: usize = 1200;

impl StartCover {
    pub fn new(cover: CoverFor) -> Self {
        Self {
            cover,
            gate: SettleGate::default(),
            elapsed_s: 0.0,
            frames: 0,
            opened: None,
            first_shown: None,
            trace_ms: Vec::new(),
            compiled_at_open: None,
            warming: false,
            warmup: None,
        }
    }

    /// What a ride's cover still waits for, in plain words (the loading
    /// strip's step); `ready`: the ride's scene is there.
    pub fn waits_for(&self, ready: bool) -> &'static str {
        if !ready {
            "taking you to the start"
        } else if self.warming || self.gate.undrawn || self.gate.compiling {
            "preparing the picture"
        } else {
            "almost there"
        }
    }

    /// Covered now.
    pub fn covered(&self) -> bool {
        self.opened.is_none()
    }

    /// One frame: `ready` the scene is there. Returns `true` while it
    /// stays covered.
    pub fn frame(&mut self, dt_s: f64, ready: bool) -> bool {
        self.elapsed_s += dt_s;
        if self.trace_ms.len() < TRACE_FRAMES {
            self.trace_ms.push((dt_s * 1000.0) as f32);
        }
        if self.opened.is_some() {
            return false;
        }
        self.frames += 1;
        // The warm-up holds the cover whatever the frames do (it ends by
        // itself, at the latest after `warmup::MAX_S`).
        let warming = self.warming;
        let why = self
            .gate
            .frame(dt_s, ready)
            .filter(|_| !warming)
            .or_else(|| {
                (self.cover == CoverFor::Workshop && self.elapsed_s >= MAX_WORKSHOP_COVER_S)
                    .then_some(Opened::Timeout)
            });
        if let Some(w) = why {
            self.opened = Some((self.elapsed_s, w));
            return false;
        }
        true
    }

    /// The app shows an error instead of the scene (a world that failed
    /// to load): the cover goes, the error is what the rider reads.
    pub fn fail(&mut self) {
        if self.opened.is_none() {
            self.opened = Some((self.elapsed_s, Opened::Failed));
        }
    }

    /// The state as JSON (`window.ocw.startCover()` in the browser).
    pub fn json(&self) -> String {
        serde_json::json!({
            "for": self.cover.id(),
            "covered": self.covered(),
            "frames": self.frames,
            "elapsed_s": self.elapsed_s,
            "opened_s": self.opened.map(|(t, _)| t),
            "why": self.opened.map(|(_, w)| w.id()),
            "first_shown": self.first_shown,
            "trace_ms": self.trace_ms,
            "pipelines_compiled": ocw_render::switches::compiled_total(),
            "compiled_at_open": self.compiled_at_open,
            "compiled_after_open": self
                .compiled_at_open
                .map(ocw_render::switches::compiles_since),
            "compiles": ocw_render::switches::compiles_since(0),
            "warming": self.warming,
            "warmup": self.warmup,
        })
        .to_string()
    }
}

/// Whether the trainer holds its power now (a ride's cover is on).
pub fn holds_ride(world: &World) -> bool {
    world
        .get_resource::<StartCover>()
        .is_some_and(|c| c.cover == CoverFor::Ride && c.covered())
}

/// What the cover waits for this frame: the app's readiness for a ride
/// (its world loaded; the app sets it), the workshop's from the scene.
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct RideReady(pub bool);

/// The cover's UI node.
#[derive(Component)]
struct CoverNode;

/// The start cover: a full-window opaque node over everything while
/// [`StartCover`] is covered.
pub struct StartCoverPlugin;

/// The cover's step (the loading screen runs after it).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct StartCoverSet;

impl Plugin for StartCoverPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RideReady>().add_systems(
            Update,
            step_cover
                .in_set(StartCoverSet)
                .after(ocw_render::workshop::WorkshopDrawSet),
        );
        app.add_systems(
            Update,
            (hold_key_help, begin_ride, warm_ahead).after(StartCoverSet),
        );
    }
}

/// The room is seen this long before the ride's pipelines are compiled (s).
const WARM_AHEAD_S: f64 = 1.5;

/// The ride's render pipelines are compiled while the rider is in the start
/// room (spec 3.2.8 stage 10), once in an app's life: off the frame's
/// thread, the room goes on.
fn warm_ahead(world: &mut World, mut seen_s: Local<f64>, mut done: Local<bool>) {
    use ocw_render::tiles_ahead::{self, WarmAhead};
    if *done {
        return;
    }
    let Some(warm) = world.get_resource::<ocw_render::warmup::PipelineWarmup>() else {
        return;
    };
    let on = world.get_resource::<WarmAhead>().is_some_and(|o| o.0);
    let finished = on && warm.done;
    let cover = world.get_resource::<StartCover>();
    let in_room = crate::room::in_room(world)
        && cover.is_some_and(|c| c.cover == CoverFor::Workshop && !c.covered());
    if on && (finished || !in_room) {
        // (A ride came first: its cover does the rest.)
        *done = true;
        tiles_ahead::warm_ahead(world, false);
        return;
    }
    if !in_room {
        return;
    }
    *seen_s += (world.get_resource::<Time>()).map_or(0.0, |t| t.delta_secs_f64());
    if *seen_s >= WARM_AHEAD_S && !on {
        tiles_ahead::warm_ahead(world, true);
    }
}

/// The ride begins when the rider sees it (spec 3.2.8 stage 10): with the
/// first frame without a ride's cover the client's clock and recording
/// start, and the server lets the rider go.
fn begin_ride(world: &mut World) {
    let Some(access) = world.get_resource::<crate::RideAccess>().copied() else {
        return;
    };
    let covered = holds_ride(world);
    let Some(waits) = (access.client)(world).map(|c| c.waits_at_start()) else {
        return;
    };
    let now = world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.elapsed_secs_f64());
    let message = (access.client_mut)(world).and_then(|mut c| {
        // (Looked at every frame: no change unless there is one.)
        let c = c.bypass_change_detection();
        if covered {
            return c.still_loading_message(now);
        }
        if waits {
            c.begin_ride(now);
        }
        c.ready_message()
    });
    if let Some(bytes) = message {
        (access.send)(world, bytes);
    }
    if waits && !covered {
        info!("the ride begins: the rider sees it");
    }
}

/// The short key line's seconds begin when the ride comes in sight, not
/// under the cover or behind the workshop (spec 3.2 *The key help*): on a
/// slow start it was gone before anybody could read it.
fn hold_key_help(
    cover: Option<Res<StartCover>>,
    view: Option<Res<ocw_render::workshop::WorkshopView>>,
    help: Option<ResMut<ocw_render::hud::KeyHelp>>,
) {
    let Some(mut help) = help else { return };
    let held = cover.is_some_and(|c| c.covered()) || view.is_some_and(|v| v.open);
    if help.held != held {
        help.held = held;
    }
}

/// The cover's colour: the page's background (`index.html`: #10141a),
/// so the browser's loading screen and the cover are one.
pub const COVER_RGB: [u8; 3] = [0x10, 0x14, 0x1a];

#[allow(clippy::too_many_arguments)] // Bevy system parameters
fn step_cover(
    mut commands: Commands,
    time: Res<Time>,
    cover: Option<ResMut<StartCover>>,
    ride: Res<RideReady>,
    view: Option<Res<ocw_render::workshop::WorkshopView>>,
    nodes: Query<Entity, With<CoverNode>>,
    gpu: Option<Res<crate::quality::QualityContext>>,
    warmup: Option<ResMut<ocw_render::warmup::PipelineWarmup>>,
    ahead: Option<Res<ocw_render::tiles_ahead::WarmAhead>>,
    (access, whereabouts): (
        Option<Res<crate::room::RoomAccess>>,
        Option<Res<crate::room::Whereabouts>>,
    ),
    light: Option<ResMut<ocw_render::light_grid::GridLight>>,
) {
    let Some(mut cover) = cover else {
        for e in &nodes {
            commands.entity(e).despawn();
        }
        return;
    };
    let workshop_open = view.as_ref().is_some_and(|v| v.open);
    let ready = match cover.cover {
        CoverFor::Workshop => workshop_open,
        CoverFor::Ride => ride.0,
    };
    let was = cover.covered();
    // WebGL 2 compiles on the page's thread: the frames stall until the
    // pipelines are done (WebGPU compiles off it).
    cover.gate.compiling = gpu.is_some_and(|g| g.api == ocw_client::quality::GpuApi::WebGl2)
        && ocw_render::switches::pipelines_pending() > 0;
    // The desktop's workshop: whole at the first sight of it, so that the
    // start room's camera flight (3.2.8) does not go through a room whose
    // walls and lights still come in.
    cover.gate.undrawn = cfg!(not(target_arch = "wasm32"))
        && cover.cover == CoverFor::Workshop
        && ocw_render::switches::pipelines_pending() > 0;
    // The pipeline warm-up (10G *Pipelines under the cover*): from the
    // first frame of a ride's cover; the cover waits for it.
    if let Some(mut w) = warmup {
        // Each ride's own start: what the start room compiled ahead
        // ([`warm_ahead`]) is done at once, what its scene needs besides is
        // still waited for.
        if cover.cover == CoverFor::Ride && was && cover.frames == 0 {
            *w = default();
        }
        let ahead = ahead.is_some_and(|a| a.0);
        let ready = ready || ahead;
        let wanted = cover.cover == CoverFor::Ride && was || ahead;
        if w.wanted != wanted {
            w.wanted = wanted;
        }
        if w.scene_ready != ready {
            w.scene_ready = ready;
        }
        cover.warming = w.holds();
        if wanted || cover.warmup.is_none() || w.is_changed() {
            cover.warmup = Some(w.json());
        }
    }
    let covered = cover.frame(time.delta_secs_f64(), ready);
    // The light round the rider is measured faster under it.
    if let Some(mut l) = light {
        l.cover(covered);
    }
    if was && !covered {
        cover.first_shown = Some(if workshop_open { "workshop" } else { "ride" });
        cover.compiled_at_open = Some(ocw_render::switches::compiled_total());
        info!(
            "start cover off after {:.2} s ({}; {} frames, {} pipelines compiled)",
            cover.elapsed_s,
            cover.opened.map_or("", |(_, w)| w.id()),
            cover.frames,
            ocw_render::switches::compiled_total()
        );
    }
    match (covered, nodes.iter().next()) {
        (true, None) => {
            let [r, g, b] = COVER_RGB;
            commands
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(0.0),
                        top: Val::Px(0.0),
                        width: Val::Vw(100.0),
                        height: Val::Vh(100.0),
                        justify_content: JustifyContent::Center,
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    BackgroundColor(Color::srgb_u8(r, g, b)),
                    GlobalZIndex(i32::MAX - 8),
                    CoverNode,
                ))
                .with_children(|c| {
                    // Out of the start room the loading strip goes on over
                    // the cover ([`crate::room::follow_load`]).
                    if cover.cover == CoverFor::Ride
                        && (access.is_some_and(|a| *a == crate::room::RoomAccess::Home)
                            || whereabouts.is_some_and(|w| *w == crate::room::Whereabouts::Room))
                    {
                        return;
                    }
                    c.spawn((
                        Text::new(match cover.cover {
                            CoverFor::Workshop => "Opening the workshop …",
                            CoverFor::Ride => "Getting ready …",
                        }),
                        TextFont {
                            font_size: bevy::text::FontSize::Px(16.0),
                            ..default()
                        },
                        TextColor(Color::srgb_u8(0xd8, 0xde, 0xe9)),
                    ));
                });
        }
        (false, Some(_)) => {
            for e in &nodes {
                commands.entity(e).despawn();
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slow start through the app's systems: the short key line waits
    /// under the cover (its 8 s were over before anybody saw the ride) and
    /// behind the workshop, and its seconds run once the ride is in sight.
    #[test]
    fn the_short_key_line_waits_for_the_ride_in_sight() {
        use ocw_render::hud::{HelpLine, KeyHelp};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StartCoverPlugin))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(100),
            ))
            .init_resource::<KeyHelp>()
            .init_resource::<ocw_render::workshop::WorkshopView>()
            .insert_resource(StartCover::new(CoverFor::Ride))
            .add_systems(Last, |time: Res<Time>, mut help: ResMut<KeyHelp>| {
                let t = time.elapsed_secs_f64();
                help.update(t, true, t);
            });
        let run = |app: &mut App, frames: u32| {
            for _ in 0..frames {
                app.update();
            }
            app.world().resource::<KeyHelp>().shown
        };
        assert_eq!(run(&mut app, 300), HelpLine::Short, "30 s under the cover");
        assert!(app.world().resource::<StartCover>().covered());
        // The world is there, the frames settle: the ride shows.
        app.world_mut().resource_mut::<RideReady>().0 = true;
        while app.world().resource::<StartCover>().covered() {
            app.update();
        }
        // The workshop opens over the ride: the seconds wait again.
        app.world_mut()
            .resource_mut::<ocw_render::workshop::WorkshopView>()
            .open = true;
        assert_eq!(run(&mut app, 300), HelpLine::Short, "30 s in the workshop");
        app.world_mut()
            .resource_mut::<ocw_render::workshop::WorkshopView>()
            .open = false;
        run(&mut app, 1);
        while app.world().resource::<StartCover>().covered() {
            app.update();
        }
        assert_eq!(run(&mut app, 70), HelpLine::Short, "7 s in sight");
        assert_eq!(run(&mut app, 20), HelpLine::None, "gone after 8 s");
    }

    /// Steady frames open the gate after [`SETTLE_FRAMES`], stutter holds
    /// it, and [`MAX_WAIT_S`] opens it anyway.
    #[test]
    fn the_gate_waits_for_steady_frames_and_never_longer_than_the_max() {
        let mut g = SettleGate::default();
        // Not ready: never opens.
        for _ in 0..500 {
            assert_eq!(g.frame(1.0 / 60.0, false), None);
        }
        // Ready, stuttering (a long frame every 5th: pipelines compiling).
        let mut opened = None;
        for i in 0..100 {
            let dt = if i % 5 == 0 { 0.12 } else { 1.0 / 60.0 };
            opened = opened.or(g.frame(dt, true).map(|o| (i, o)));
        }
        assert_eq!(opened, None, "stutter holds the gate");
        // Then steady: open after SETTLE_FRAMES steady frames.
        let mut n = 0;
        let o = loop {
            n += 1;
            if let Some(o) = g.frame(1.0 / 60.0 + 0.001 * (n % 3) as f64, true) {
                break o;
            }
            assert!(n < 100);
        };
        assert_eq!(o, Opened::Settled);
        assert!(
            n <= SETTLE_FRAMES,
            "once the window holds only steady frames: {n}"
        );
        // A slow but steady device (12 fps) settles too.
        let mut slow = SettleGate::default();
        let opened = (0..40).find_map(|_| slow.frame(1.0 / 12.0, true));
        assert_eq!(opened, Some(Opened::Settled));
        // Never steady: the max wait opens it.
        let mut bad = SettleGate::default();
        let mut t = 0.0;
        let o = loop {
            let dt = if (t * 10.0) as i32 % 2 == 0 {
                0.3
            } else {
                0.02
            };
            t += dt;
            if let Some(o) = bad.frame(dt, true) {
                break o;
            }
        };
        assert_eq!(o, Opened::MaxWait);
        assert!((MAX_WAIT_S..MAX_WAIT_S + 0.7).contains(&t), "{t}");
    }

    /// The user's log of 2026-12-14 (Firefox, WebGL 2, an old GPU): each
    /// pipeline took 1 – 1.6 s to compile on the page's thread, and the
    /// cover went after its 8 s while they still came – the ride began at
    /// 3 – 4 fps. While pipelines wait the gate holds up to
    /// [`MAX_COMPILE_WAIT_S`]; once they are compiled it opens as before.
    #[test]
    fn the_gate_waits_for_the_pipelines() {
        let mut g = SettleGate {
            compiling: true,
            ..Default::default()
        };
        let mut t = 0.0;
        // A compile a frame: 1.2 s frames between short ones.
        let mut i = 0;
        let o = loop {
            i += 1;
            let dt = if i % 2 == 0 { 1.2 } else { 0.02 };
            t += dt;
            if t > 15.0 {
                g.compiling = false;
            }
            if let Some(o) = g.frame(dt, true) {
                break o;
            }
        };
        assert_eq!(o, Opened::MaxWait);
        assert!((15.0..17.0).contains(&t), "after the compiles: {t}");
        // Pipelines that never finish: no longer than the compile wait.
        let mut g = SettleGate {
            compiling: true,
            ..Default::default()
        };
        let mut t = 0.0;
        while g.frame(0.5, true).is_none() && t < 100.0 {
            t += 0.5;
        }
        assert!(
            (MAX_COMPILE_WAIT_S - 1.0..MAX_COMPILE_WAIT_S + 1.0).contains(&t),
            "{t}"
        );
    }

    /// The start room (spec 3.2.8): with no shaders kept from an earlier
    /// start its frames were steady while its pipelines were still being
    /// compiled beside them, and the camera flew through an empty picture.
    #[test]
    fn steady_frames_of_a_room_not_drawn_yet_do_not_count() {
        let mut g = SettleGate {
            undrawn: true,
            ..Default::default()
        };
        for _ in 0..60 {
            assert_eq!(g.frame(1.0 / 60.0, true), None);
        }
        g.undrawn = false;
        let n = (1..100).find(|_| g.frame(1.0 / 60.0, true).is_some());
        assert_eq!(n, Some(SETTLE_FRAMES), "all of them with the room drawn");
        // Pipelines that never come: the wait ends all the same.
        let mut g = SettleGate {
            undrawn: true,
            ..Default::default()
        };
        let n = (1..10_000).find(|_| g.frame(0.1, true).is_some()).unwrap();
        assert!((80..83).contains(&n), "{n}");
    }

    /// The user's Firefox log of 2026-12-14 (WebGL 2): about 30
    /// pipelines compiled during the ride, 1 – 1.8 s each – the cover had
    /// gone after its 8 s, and houses and water compiled minutes later.
    /// Now the ride's cover starts the pipeline warm-up: its specimens
    /// stand in front of the follow camera, the cover stays while
    /// pipelines wait – the frames may settle meanwhile –, the loading
    /// screen says so, and once nothing waits the specimens go with it.
    #[test]
    fn the_ride_cover_waits_for_the_pipeline_warm_up() {
        use ocw_render::warmup::{
            PendingProbe, PipelineWarmup, PipelineWarmupPlugin, WarmSpecimen,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        static PENDING: AtomicUsize = AtomicUsize::new(0);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<ocw_render::far_terrain::FarMaterial>()
            .init_asset::<ocw_render::weather::precipitation::PrecipMaterial>()
            .init_asset::<ocw_render::weather::spray::SprayMaterial>()
            .insert_resource(ocw_render::building_material::HouseMaterial {
                handle: Handle::default(),
                textured: false,
                night: 0.0,
            })
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                Duration::from_millis(16),
            ))
            .insert_resource(StartCover::new(CoverFor::Ride))
            .add_plugins((StartCoverPlugin, PipelineWarmupPlugin))
            .insert_resource(PendingProbe(|| PENDING.load(Ordering::Relaxed)));
        let cam = app
            .world_mut()
            .spawn((Transform::default(), ocw_render::camera::FollowCamera))
            .id();
        let specimens = |app: &mut App| {
            app.world_mut()
                .query::<(&WarmSpecimen, &ChildOf, &Transform)>()
                .iter(app.world())
                .map(|(s, c, t)| (s.0, c.parent(), t.translation))
                .collect::<Vec<_>>()
        };
        // The world loads: the specimens stand already (their pipelines
        // compile while the world downloads).
        PENDING.store(3, Ordering::Relaxed);
        for _ in 0..10 {
            app.update();
        }
        let s = specimens(&mut app);
        // Houses, bridges, fences, the far view and far plants, rain, spray
        // (the package's materials come with a package).
        assert_eq!(s.len(), 7, "{s:?}");
        assert!(
            s.iter().all(|(_, p, at)| *p == cam && at.z < 0.0),
            "in front: {s:?}"
        );
        // Ready, the frames steady, pipelines still compiling: covered.
        app.insert_resource(RideReady(true));
        for _ in 0..(3 * SETTLE_FRAMES) {
            app.update();
        }
        let c = app.world().resource::<StartCover>().clone();
        assert!(c.covered() && c.warming, "{c:?}");
        assert!(c.gate.steady(), "the frames alone would have opened it");
        let screen = crate::loading_screen::LoadingScreen::at(
            &crate::loading_screen::StartStage {
                world: crate::loading_screen::WorldStage::Started,
                dialog: false,
                link: None,
                cover: Some(&c),
            },
            &mut None,
            9.0,
        );
        assert!(
            screen.text().contains("Preparing the graphics …"),
            "{screen:?}"
        );
        // Compiled: the warm-up ends, the cover goes, the specimens too.
        PENDING.store(0, Ordering::Relaxed);
        for _ in 0..(ocw_render::warmup::CLEAR_FRAMES + 3) {
            app.update();
        }
        let c = app.world().resource::<StartCover>().clone();
        assert!(!c.covered() && !c.warming, "{c:?}");
        assert_eq!(c.opened.map(|o| o.1), Some(Opened::Settled));
        let w = app.world().resource::<PipelineWarmup>();
        assert!(w.done && !w.gave_up, "{w:?}");
        assert!(specimens(&mut app).is_empty());
        assert!(c.json().contains("\"warmup\""));
    }

    /// The cover: covered until ready and settled, the trace kept; a
    /// ride's cover waits as long as the ride takes (no fixed time), an
    /// error ends it, the workshop's times out.
    #[test]
    fn the_cover_holds_until_the_scene_is_ready_and_times_out() {
        let mut c = StartCover::new(CoverFor::Ride);
        for _ in 0..100 {
            assert!(c.frame(1.0 / 60.0, false));
        }
        assert!(c.covered());
        let n = (0..100).take_while(|_| c.frame(1.0 / 60.0, true)).count();
        assert_eq!(n, SETTLE_FRAMES, "the ready frame and the window");
        assert!(!c.covered());
        assert_eq!(c.opened.map(|o| o.1), Some(Opened::Settled));
        assert!(!c.frame(0.5, true), "stays open");
        assert!(c.trace_ms.len() > 100);
        let mut never = StartCover::new(CoverFor::Workshop);
        let mut t = 0.0;
        while never.frame(0.1, false) {
            t += 0.1;
            assert!(t < MAX_WORKSHOP_COVER_S + 1.0);
        }
        assert_eq!(never.opened.map(|o| o.1), Some(Opened::Timeout));
        // A ride that takes ten minutes to load (a large world, a slow
        // line) stays covered all the time, then opens once settled.
        let mut slow = StartCover::new(CoverFor::Ride);
        for _ in 0..6000 {
            assert!(slow.frame(0.1, false), "no fixed time limit");
        }
        assert!(slow.covered() && slow.elapsed_s > 599.0);
        let n = (0..100)
            .take_while(|_| slow.frame(1.0 / 60.0, true))
            .count();
        assert_eq!(n, SETTLE_FRAMES);
        assert_eq!(slow.opened.map(|o| o.1), Some(Opened::Settled));
        // An error ends it at once, and it stays open.
        let mut failed = StartCover::new(CoverFor::Ride);
        assert!(failed.frame(0.1, false));
        failed.fail();
        assert!(!failed.covered());
        assert_eq!(failed.opened.map(|o| o.1), Some(Opened::Failed));
        assert!(!failed.frame(0.1, true));
        assert!(failed.json().contains("\"why\":\"failed\""));
    }

    /// In the app: the cover node is there from the first frame, goes
    /// once the workshop is open and steady, and the first uncovered
    /// frame is the workshop's.
    #[test]
    fn the_cover_node_goes_when_the_workshop_is_open() {
        use std::time::Duration;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                Duration::from_millis(16),
            ))
            .init_resource::<ocw_render::workshop::WorkshopView>()
            .insert_resource(StartCover::new(CoverFor::Workshop))
            .add_plugins(StartCoverPlugin);
        let nodes = |app: &mut App| {
            app.world_mut()
                .query_filtered::<(), With<CoverNode>>()
                .iter(app.world())
                .count()
        };
        for _ in 0..30 {
            app.update();
        }
        assert_eq!(nodes(&mut app), 1, "covered while the workshop is not open");
        app.world_mut()
            .resource_mut::<ocw_render::workshop::WorkshopView>()
            .open = true;
        for _ in 0..(SETTLE_FRAMES + 3) {
            app.update();
        }
        let c = app.world().resource::<StartCover>().clone();
        assert!(!c.covered(), "{c:?}");
        assert_eq!(c.first_shown, Some("workshop"));
        assert_eq!(nodes(&mut app), 0);
        assert!(c.json().contains("\"first_shown\":\"workshop\""));
    }
}
