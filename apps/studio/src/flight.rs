//! The 3D view's camera: the **unicorn flight controls** of Phase 13
//! (spec §14 Phase 16, 16A) – the same input mapping as the game's god
//! mode (`ocw_ui::god::input`: arrows, + / −, Shift, Ctrl, the wheel, the
//! gamepads) and the same flight model (`ocw_sim::god::Flight`, over the
//! terrain and the buildings, inside the world's bounds), without the
//! unicorn: the renderer's first-person flight camera ([`RideView::flight`]
//! with `first_person`), and no unicorn in [`RideView::unicorns`]. The
//! mouse looks around while a button is held over the 3D view.

use bevy::input::keyboard::KeyboardInput;
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;
use ocw_render::RideView;
use ocw_sim::god::{Bounds, Flight, FlightModel};
use ocw_ui::god::input::{FlightKeys, LayoutKeys, PadFlight, flight_input, look_delta_feel};
use ocw_ui::god::{flight_keys, pad_flight};

/// The keys line of the studio's flight HUD.
pub const KEYS_HOVER: &str = "arrows: fly, +/-: up/down, drag in the view: look, Shift: boost, Ctrl: precise, wheel: speed, double-click the map: fly there | ` or F12: console";
pub const KEYS_PLANE: &str = "Up/Down: faster/slower, Left/Right: bank, +/-: climb/descend, drag in the view: look, L: ahead, Shift: boost, Ctrl: precise, wheel: speed | ` or F12: console";

/// The height above the ground a fresh view starts at (m).
pub const START_HEIGHT_M: f64 = 250.0;
/// The start view's pitch (rad, down).
pub const START_PITCH: f64 = -0.45;

/// How far behind (south of) and above a selection the camera looks at it
/// from (m).
pub const LOOK_BACK_M: f64 = 140.0;
pub const LOOK_UP_M: f64 = 90.0;

/// A camera that looks north at `target` (x, height, z) from
/// [`LOOK_BACK_M`] south of it and [`LOOK_UP_M`] above it: (eye, yaw,
/// pitch).
pub fn look_at(target: [f64; 3]) -> ([f64; 3], f64, f64) {
    (
        [target[0], target[1] + LOOK_UP_M, target[2] + LOOK_BACK_M],
        0.0,
        -(LOOK_UP_M.atan2(LOOK_BACK_M)),
    )
}

/// The speed of a glide when none is given (m/s).
pub const GLIDE_SPEED_MPS: f64 = 100.0;
/// How quickly a glide's height follows the ground (s, time constant):
/// the camera rides over hills and valleys smoothly, not step by step.
pub const GLIDE_HEIGHT_TAU_S: f64 = 2.5;
/// A glide never comes closer to the ground than this share of its height.
pub const GLIDE_MIN_CLEARANCE: f64 = 0.4;

/// A straight, steady flight from `from` to `to` (package x, z) at
/// `height_m` above the ground and `speed_mps` (`studio glide`; videos of
/// the streaming): the camera heads along the line, looks
/// [`START_PITCH`] down and stops at the end. Any flight input ends it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glide {
    pub from: [f64; 2],
    pub to: [f64; 2],
    pub height_m: f64,
    pub speed_mps: f64,
    /// Metres flown along the line.
    pub flown_m: f64,
    /// The camera's height (m above sea level), smoothed; `None` until the
    /// first step.
    pub y: Option<f64>,
}

/// Where a glide step put the camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlideStep {
    pub pos: [f64; 3],
    pub yaw: f64,
    /// Velocity (m/s; x, y, z): the HUD's speed and the stream's look
    /// ahead.
    pub vel: [f64; 3],
    pub done: bool,
}

impl Glide {
    /// A glide; an error for a line without length or a speed or height
    /// that is not positive.
    pub fn new(
        from: [f64; 2],
        to: [f64; 2],
        height_m: f64,
        speed_mps: f64,
    ) -> Result<Self, String> {
        if !(speed_mps > 0.0 && speed_mps.is_finite()) {
            return Err(format!("glide: speed {speed_mps} m/s is not positive"));
        }
        if !(height_m > 0.0 && height_m.is_finite()) {
            return Err(format!("glide: height {height_m} m is not positive"));
        }
        let g = Self {
            from,
            to,
            height_m,
            speed_mps,
            flown_m: 0.0,
            y: None,
        };
        if g.length_m() < 1.0 {
            return Err("glide: start and end are the same place".into());
        }
        Ok(g)
    }

    /// The line's length (m).
    pub fn length_m(&self) -> f64 {
        (self.to[0] - self.from[0]).hypot(self.to[1] - self.from[1])
    }

    /// Seconds the whole glide takes.
    pub fn duration_s(&self) -> f64 {
        self.length_m() / self.speed_mps
    }

    /// The heading along the line (the flight's yaw: 0 north, -z).
    pub fn yaw(&self) -> f64 {
        let (dx, dz) = (self.to[0] - self.from[0], self.to[1] - self.from[1]);
        (-dx).atan2(-dz)
    }

    /// Flies `dt` seconds on; `ground` gives the surface's height (m) at a
    /// point when known, `y_now` is the camera's height (the start when the
    /// ground is not there yet).
    pub fn step(
        &mut self,
        dt: f64,
        ground: impl Fn(f64, f64) -> Option<f64>,
        y_now: f64,
    ) -> GlideStep {
        let len = self.length_m();
        let before = self.flown_m;
        self.flown_m = (self.flown_m + self.speed_mps * dt.max(0.0)).min(len);
        let t = self.flown_m / len;
        let x = self.from[0] + (self.to[0] - self.from[0]) * t;
        let z = self.from[1] + (self.to[1] - self.from[1]) * t;
        let prev_y = self.y.unwrap_or(y_now);
        let y = match ground(x, z) {
            Some(g) => {
                let target = g + self.height_m;
                let y = match self.y {
                    // The first step with the ground: straight at the height.
                    None => target,
                    Some(y) => y + (target - y) * (1.0 - (-dt.max(0.0) / GLIDE_HEIGHT_TAU_S).exp()),
                };
                y.max(g + GLIDE_MIN_CLEARANCE * self.height_m)
            }
            None => prev_y,
        };
        self.y = Some(y);
        let done = self.flown_m >= len;
        let vel = if done || dt <= 0.0 {
            [0.0; 3]
        } else {
            let along = (self.flown_m - before) / dt / len;
            [
                (self.to[0] - self.from[0]) * along,
                (y - prev_y) / dt,
                (self.to[1] - self.from[1]) * along,
            ]
        };
        GlideStep {
            pos: [x, y, z],
            yaw: self.yaw(),
            vel,
            done,
        }
    }
}

/// The studio camera's flight.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct StudioFlight {
    pub flight: Flight,
    /// Height above the ground below (m), from the last step.
    pub height_m: f64,
    /// A glide in progress (`studio glide`).
    pub glide: Option<Glide>,
}

impl Default for StudioFlight {
    fn default() -> Self {
        Self::at([0.0, START_HEIGHT_M, 0.0], 0.0, FlightModel::Hover)
    }
}

impl StudioFlight {
    /// A still flight at `pos` looking along `yaw`, a little down.
    pub fn at(pos: [f64; 3], yaw: f64, model: FlightModel) -> Self {
        let mut flight = Flight::hover(pos, yaw);
        flight.model = model;
        flight.pitch = START_PITCH;
        Self {
            flight,
            height_m: START_HEIGHT_M,
            glide: None,
        }
    }

    /// Starts `glide`: the camera at its start, heading along it, looking
    /// [`START_PITCH`] down (its height is set by the first step).
    pub fn start_glide(&mut self, glide: Glide) {
        let y = self.flight.pos[1];
        self.jump([glide.from[0], y, glide.from[1]], glide.yaw(), START_PITCH);
        self.glide = Some(glide);
    }

    /// Jumps to `pos` (a saved view, a map double-click), still.
    pub fn jump(&mut self, pos: [f64; 3], yaw: f64, pitch: f64) {
        self.glide = None;
        self.flight.pos = pos;
        self.flight.yaw = yaw;
        self.flight.pitch = pitch;
        self.flight.stop();
    }

    /// What the renderer draws: the first-person flight camera.
    pub fn view(&self) -> ocw_render::FlightView {
        let f = &self.flight;
        ocw_render::FlightView {
            pos: f.pos,
            yaw: f.view_yaw(),
            pitch: f.view_pitch(),
            roll: f.camera_roll(),
            speed_mps: f.speed(),
            height_m: self.height_m,
            scale: f.scale,
            first_person: true,
            keys: match f.model {
                FlightModel::Hover => KEYS_HOVER,
                FlightModel::Plane => KEYS_PLANE,
            }
            .into(),
            velocity: [f.vel[0], f.vel[2]],
            ..Default::default()
        }
    }
}

/// Whether the UI has the keyboard or the pointer this frame (written by
/// the panels; the flight then ignores them).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct UiFocus {
    /// A text field has the keyboard.
    pub keyboard: bool,
    /// The pointer is over the 3D view (not over a panel).
    pub over_view: bool,
}

/// The `+` / `−` keys of the keyboard's layout (the god mode's
/// [`LayoutKeys`]).
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct StudioLayout(pub LayoutKeys);

pub struct FlightPlugin;

impl Plugin for FlightPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<StudioFlight>()
            .init_resource::<UiFocus>()
            .init_resource::<StudioLayout>()
            .add_systems(Update, (layout_keys, fly).chain());
    }
}

fn layout_keys(mut events: MessageReader<KeyboardInput>, mut layout: ResMut<StudioLayout>) {
    for e in events.read() {
        layout
            .0
            .on_key(e.key_code, &e.logical_key, e.state.is_pressed());
    }
}

/// The world's bounds for the flight's soft stop: the world set's tiles.
fn bounds(world: Option<&ocw_render::package::PackageWorld>) -> Option<Bounds> {
    let (min, max) = world?.set.bounds();
    (min[0] <= max[0] && min[1] <= max[1]).then_some(Bounds { min, max })
}

/// What the flight flies over: terrain, buildings, tree crowns, bounds.
type WorldParams<'w> = (
    Option<Res<'w, ocw_render::Ground>>,
    Option<Res<'w, ocw_render::camera::CameraObstacles>>,
    Option<Res<'w, ocw_render::flight_world::FlightObstacles>>,
    Option<Res<'w, ocw_render::package::PackageWorld>>,
);

/// Who else has the input: the panels' focus, the console, the trust
/// dialog (the shared menu); and the layout's `+` / `−` keys.
type InputParams<'w> = (
    Res<'w, UiFocus>,
    Res<'w, StudioLayout>,
    Option<Res<'w, ocw_render::console::ConsoleState>>,
    Option<Res<'w, ocw_render::menu::MenuView>>,
);

#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn fly(
    time: Res<Time>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    buttons: Option<Res<ButtonInput<MouseButton>>>,
    motion: Option<Res<AccumulatedMouseMotion>>,
    scroll: Option<Res<AccumulatedMouseScroll>>,
    pads: Query<(Entity, &Gamepad)>,
    mut trigger_rest: Local<bevy::platform::collections::HashMap<Entity, [Option<f32>; 2]>>,
    (focus, layout, console, menu): InputParams,
    (ground, obstacles, trees, package): WorldParams,
    (mut state, feel): (
        ResMut<StudioFlight>,
        Option<Res<ocw_render::camera::CameraFeel>>,
    ),
    mut view: ResMut<RideView>,
) {
    let dt = time.delta_secs_f64();
    // The trust dialog (the shared menu) has the keys, the pad and the
    // mouse while it is open.
    let dialog = menu.is_some_and(|m| m.open);
    let typing = focus.keyboard || console.is_some_and(|c| c.is_open()) || dialog;
    trigger_rest.retain(|e, _| pads.contains(*e));
    let pad_list: Vec<PadFlight> = pads
        .iter()
        .filter(|_| !dialog)
        .map(|(e, p)| pad_flight(p, trigger_rest.entry(e).or_default()))
        .collect();
    let input = match keys.as_deref() {
        Some(k) if !typing => flight_input(&flight_keys(k, &layout.0), &pad_list),
        _ => flight_input(&FlightKeys::default(), &pad_list),
    };
    let held = buttons
        .as_deref()
        .is_some_and(|b| b.pressed(MouseButton::Left) || b.pressed(MouseButton::Right));
    let mouse = match motion.as_deref() {
        Some(m) if held && focus.over_view && !dialog => (m.delta.x, m.delta.y),
        _ => (0.0, 0.0),
    };
    // The shared stick feel (spec 3.2.6 C5): dead zone, curve, the
    // sensitivity and invert Y of the shared settings.
    let feel = feel.map(|f| f.settings.feel).unwrap_or_default();
    let look = look_delta_feel(mouse, &pad_list, &feel, dt);
    let wheel = match scroll.as_deref() {
        Some(s) if focus.over_view && !dialog => f64::from(match s.unit {
            MouseScrollUnit::Line => s.delta.y,
            MouseScrollUnit::Pixel => s.delta.y / 40.0,
        }),
        _ => 0.0,
    };
    let empty = ocw_render::camera::CameraObstacles::default();
    let obstacles = obstacles.as_deref().unwrap_or(&empty);
    let surface = |x: f64, z: f64| {
        let solid = ocw_render::camera::solid_height(ground.as_deref(), obstacles, x, z);
        let tree = trees
            .as_deref()
            .and_then(|t| ocw_render::camera::solid_height(None, &t.0, x, z));
        match (solid, tree) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    };
    let st: &mut StudioFlight = &mut state;
    if !typing
        && keys
            .as_deref()
            .is_some_and(|k| k.just_pressed(KeyCode::KeyL))
    {
        st.flight.recentre_look();
    }
    // A glide flies the camera until it ends or any input takes over.
    let steering = input.forward != 0.0 || input.side != 0.0 || input.climb != 0.0;
    if steering && st.glide.take().is_some() {
        st.flight.stop();
    }
    let f = &mut st.flight;
    if let Some(g) = &mut st.glide {
        let s = g.step(dt, surface, f.pos[1]);
        f.pos = s.pos;
        f.yaw = s.yaw;
        f.vel = s.vel;
        f.look(look.0, look.1);
        if s.done {
            f.stop();
            st.glide = None;
            info!("studio: glide ended at {:.0}, {:.0}", s.pos[0], s.pos[2]);
        }
    } else {
        f.look(look.0, look.1);
        if wheel != 0.0 {
            f.scroll(wheel);
        }
        f.step(&input, dt, &surface, bounds(package.as_deref()));
    }
    let p = st.flight.pos;
    state.height_m = surface(p[0], p[2]).map_or(p[1], |h| p[1] - h);
    view.flight = Some(state.view());
    // No unicorn: the studio flies the camera only.
    view.unicorns.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_is_the_first_person_camera_without_a_unicorn() {
        let s = StudioFlight::at([10.0, 500.0, -20.0], 1.0, FlightModel::Hover);
        let v = s.view();
        assert!(v.first_person);
        assert_eq!(v.pos, [10.0, 500.0, -20.0]);
        assert!((v.pitch - START_PITCH).abs() < 1e-9);
        assert_eq!(v.keys, KEYS_HOVER);
        assert_eq!(v.landing, None);
        let p = StudioFlight::at([0.0; 3], 0.0, FlightModel::Plane).view();
        assert_eq!(p.keys, KEYS_PLANE);
    }

    #[test]
    fn the_camera_looks_at_a_selection_from_the_south() {
        let (eye, yaw, pitch) = look_at([100.0, 400.0, 50.0]);
        assert_eq!(eye, [100.0, 490.0, 190.0]);
        assert_eq!(yaw, 0.0, "north");
        // The view's line goes through the target.
        let drop = -pitch.tan() * LOOK_BACK_M;
        assert!((drop - LOOK_UP_M).abs() < 1e-9);
    }

    #[test]
    fn a_jump_stops_the_flight() {
        let mut s = StudioFlight::default();
        s.flight.vel = [5.0, 1.0, 2.0];
        s.jump([1.0, 2.0, 3.0], 0.5, -0.2);
        assert_eq!(s.flight.pos, [1.0, 2.0, 3.0]);
        assert_eq!(s.flight.speed(), 0.0);
        assert_eq!(s.view().yaw, 0.5);
    }

    #[test]
    fn the_arrow_keys_fly_like_the_unicorn() {
        let mut k = ButtonInput::<KeyCode>::default();
        k.press(KeyCode::ArrowUp);
        k.press(KeyCode::ShiftLeft);
        let keys = flight_keys(&k, &LayoutKeys::default());
        assert!(keys.up && keys.shift && !keys.down);
        let input = flight_input(&keys, &[]);
        assert_eq!(input.forward, 1.0);
        assert!(input.boost);
        // Hover: forward flies along the view.
        let mut s = StudioFlight::at([0.0, 300.0, 0.0], 0.0, FlightModel::Hover);
        for _ in 0..60 {
            s.flight.step(&input, 1.0 / 30.0, &|_, _| Some(0.0), None);
        }
        assert!(s.flight.pos[2] < -1.0, "north is -z: {:?}", s.flight.pos);
    }

    #[test]
    fn a_glide_flies_the_line_at_its_speed_and_heads_along_it() {
        // 8 km east to west at 150 m/s.
        let mut g = Glide::new([4000.0, 100.0], [-4000.0, 100.0], 250.0, 150.0).unwrap();
        assert!((g.length_m() - 8000.0).abs() < 1e-9);
        assert!((g.duration_s() - 8000.0 / 150.0).abs() < 1e-9);
        // West: the flight's forward of the yaw is -x.
        let fwd = ocw_sim::god::forward(g.yaw());
        assert!(
            (fwd[0] + 1.0).abs() < 1e-9 && fwd[1].abs() < 1e-9,
            "{fwd:?}"
        );
        let flat = |_: f64, _: f64| Some(300.0);
        let s = g.step(1.0, flat, 0.0);
        assert!((s.pos[0] - 3850.0).abs() < 1e-9 && (s.pos[2] - 100.0).abs() < 1e-9);
        // The first step with the ground: right at the height above it.
        assert!((s.pos[1] - 550.0).abs() < 1e-9);
        assert!((s.vel[0] + 150.0).abs() < 1e-9 && s.vel[2].abs() < 1e-9);
        assert!(!s.done);
        // 25 fps for the rest: it ends exactly at the end, still.
        let mut last = s;
        let mut steps = 1;
        while !last.done {
            last = g.step(0.04, flat, 0.0);
            steps += 1;
            assert!(steps < 10_000);
        }
        assert_eq!([last.pos[0], last.pos[2]], [-4000.0, 100.0]);
        assert_eq!(last.vel, [0.0; 3]);
        // 1 s + 52.33 s at 25 frames per second.
        assert_eq!(
            steps,
            1 + ((8000.0 - 150.0) / 150.0 / 0.04_f64).ceil() as i32
        );
    }

    #[test]
    fn a_glide_follows_the_ground_smoothly_and_keeps_clear_of_it() {
        let mut g = Glide::new([0.0, 0.0], [0.0, -10_000.0], 200.0, 100.0).unwrap();
        // North: yaw 0.
        assert!(g.yaw().abs() < 1e-12);
        let s = g.step(0.04, |_, _| Some(0.0), 0.0);
        assert!((s.pos[1] - 200.0).abs() < 1e-9);
        // A 100 m rise: the camera climbs towards 300 m over a few
        // seconds, not at once.
        let hill = |_: f64, _: f64| Some(100.0);
        let s = g.step(0.04, hill, 0.0);
        assert!(s.pos[1] > 200.0 && s.pos[1] < 210.0, "{}", s.pos[1]);
        assert!(s.vel[1] > 0.0);
        for _ in 0..500 {
            g.step(0.04, hill, 0.0);
        }
        let s = g.step(0.04, hill, 0.0);
        assert!((s.pos[1] - 300.0).abs() < 0.1, "{}", s.pos[1]);
        // A cliff of 250 m: never closer than 40 % of the height.
        let s = g.step(0.04, |_, _| Some(350.0), 0.0);
        assert!((s.pos[1] - (350.0 + GLIDE_MIN_CLEARANCE * 200.0)).abs() < 1e-9);
        // No ground there (a tile not streamed in yet): the height stays.
        let y = s.pos[1];
        let s = g.step(0.04, |_, _| None, 0.0);
        assert_eq!(s.pos[1], y);
    }

    #[test]
    fn a_glide_before_the_ground_keeps_the_cameras_height() {
        let mut g = Glide::new([0.0, 0.0], [1000.0, 0.0], 200.0, 100.0).unwrap();
        let s = g.step(0.04, |_, _| None, 640.0);
        assert_eq!(s.pos[1], 640.0);
        // The ground comes: it eases from there, it does not jump.
        let s = g.step(0.04, |_, _| Some(0.0), 640.0);
        assert!(s.pos[1] < 640.0 && s.pos[1] > 600.0, "{}", s.pos[1]);
    }

    #[test]
    fn a_bad_glide_is_refused() {
        assert!(Glide::new([0.0; 2], [0.0; 2], 200.0, 100.0).is_err());
        assert!(Glide::new([0.0; 2], [10.0, 0.0], 200.0, 0.0).is_err());
        assert!(Glide::new([0.0; 2], [10.0, 0.0], 200.0, -5.0).is_err());
        assert!(Glide::new([0.0; 2], [10.0, 0.0], 0.0, 50.0).is_err());
        assert!(Glide::new([0.0; 2], [10.0, 0.0], f64::NAN, 50.0).is_err());
    }

    #[test]
    fn starting_a_glide_puts_the_camera_at_its_start_and_a_jump_ends_it() {
        let mut s = StudioFlight::default();
        s.flight.vel = [3.0, 0.0, 0.0];
        let g = Glide::new([500.0, -200.0], [-500.0, -200.0], 250.0, 120.0).unwrap();
        s.start_glide(g);
        assert_eq!(s.flight.pos[0], 500.0);
        assert_eq!(s.flight.pos[2], -200.0);
        assert_eq!(s.flight.speed(), 0.0);
        assert!((s.flight.yaw - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        assert_eq!(s.flight.pitch, START_PITCH);
        assert!(s.glide.is_some());
        s.jump([0.0; 3], 0.0, 0.0);
        assert!(s.glide.is_none(), "a jump (a view, the map) ends the glide");
    }

    /// The system: the glide moves the camera frame by frame (at the
    /// frame time, as the capture steps it), and the arrow keys end it.
    #[test]
    fn the_fly_system_glides_and_the_keys_take_over() {
        use std::time::Duration;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                Duration::from_millis(40),
            ))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .insert_resource(ButtonInput::<KeyCode>::default())
            .add_message::<KeyboardInput>()
            .add_plugins(FlightPlugin);
        let g = Glide::new([1000.0, 0.0], [-1000.0, 0.0], 250.0, 100.0).unwrap();
        app.world_mut()
            .resource_mut::<StudioFlight>()
            .start_glide(g);
        // The first update starts the clock (no time passes).
        for _ in 0..26 {
            app.update();
        }
        let s = app.world().resource::<StudioFlight>();
        assert!((s.flight.pos[0] - 900.0).abs() < 1e-6, "{:?}", s.flight.pos);
        assert!((s.flight.speed() - 100.0).abs() < 1e-6);
        assert!(s.glide.is_some());
        let v = app.world().resource::<RideView>().flight.clone().unwrap();
        assert!((v.velocity[0] + 100.0).abs() < 1e-3 && v.velocity[1].abs() < 1e-3);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowUp);
        app.update();
        assert!(app.world().resource::<StudioFlight>().glide.is_none());
    }
}
