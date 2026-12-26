//! God mode's inspection (spec §14 Phase 13D, milestone G3): the panel
//! (I: position in package metres, latitude / longitude, tile, local
//! time, and what the middle of the view points at: a ray from the camera
//! into the world, [`ocw_world::inspect`]; nothing is drawn there, spec
//! §14 Phase 13D *No crosshair*), and the pins (B: kept
//! for the ride; `god.pins` lists them with a ready-to-copy `--start X,Z`).
//!
//! The texts and the pins are pure ([`panel_lines`], [`Pins`]); the Bevy
//! system [`inspect`] casts the ray a few times a second (both apps,
//! through [`crate::RideAccess`]).

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::client::ClientCore;
use ocw_render::RideView;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_world::TileKey;
use ocw_world::geo::Projection;
use ocw_world::inspect::{self as world_inspect, Inspection};

/// The panel and what it names are refreshed this often (Hz).
pub const INSPECT_HZ: f64 = 5.0;

/// A pin (B; P until the photo key took it, 2026-11-29): where and
/// what was there.
#[derive(Debug, Clone, PartialEq)]
pub struct Pin {
    pub number: u32,
    /// Local metres (x, y, z): on the ground (or roof) the view's ray hit.
    pub pos: [f64; 3],
    /// What the inspection named there (its first line).
    pub label: String,
}

/// The pins of the ride.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pins {
    pins: Vec<Pin>,
}

impl Pins {
    /// Puts a pin; returns its number.
    pub fn add(&mut self, pos: [f64; 3], label: impl Into<String>) -> u32 {
        let number = self.pins.last().map_or(1, |p| p.number + 1);
        self.pins.push(Pin {
            number,
            pos,
            label: label.into(),
        });
        number
    }

    pub fn list(&self) -> &[Pin] {
        &self.pins
    }

    pub fn clear(&mut self) {
        self.pins.clear();
    }

    /// One line per pin: number, coordinates, latitude / longitude (with a
    /// projection, spec 4.7.3 KP), what was there and the `--start X,Z` to
    /// ride from it (free ride).
    pub fn lines(&self, geo: Option<Projection>) -> Vec<String> {
        if self.pins.is_empty() {
            return vec![
                "no pins yet (B in unicorn mode puts one in the middle of the view)".into(),
            ];
        }
        self.pins
            .iter()
            .map(|p| {
                let geo = geo
                    .map(|g| {
                        let (lat, lon) = g.unproject([p.pos[0], p.pos[2]]);
                        format!("  {}", lat_lon(lat, lon))
                    })
                    .unwrap_or_default();
                format!(
                    "pin {}: x {:.0} z {:.0}, {:.0} m{geo}  {}  --start {:.0},{:.0}",
                    p.number, p.pos[0], p.pos[2], p.pos[1], p.label, p.pos[0], p.pos[2]
                )
            })
            .collect()
    }
}

/// "47.14123° N 9.52151° E".
pub fn lat_lon(lat: f64, lon: f64) -> String {
    format!(
        "{:.5}° {} {:.5}° {}",
        lat.abs(),
        if lat >= 0.0 { "N" } else { "S" },
        lon.abs(),
        if lon >= 0.0 { "E" } else { "W" }
    )
}

/// What the panel shows besides the flight line (altitude, speed, factor
/// and heading are in the big line, `hud::flight_line`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PanelFacts {
    /// The unicorn (local metres).
    pub pos: [f64; 3],
    pub height_m: f64,
    pub speed_mps: f64,
    pub scale: f64,
    /// Compass heading (degrees, 0 = north).
    pub heading_deg: f64,
    /// The projection of the world's metres (spec 4.7.3 KP).
    pub geo: Option<Projection>,
    /// The package and tile under the unicorn.
    pub tile: Option<(String, TileKey)>,
    /// The local time of the place (Phase 9): hour, minute, UTC offset (s).
    pub local_time: Option<(u32, u32, i32)>,
    pub pins: usize,
}

/// The inspection panel's lines (spec §14 Phase 13D).
pub fn panel_lines(f: &PanelFacts) -> Vec<String> {
    let mut out = vec![
        format!(
            "Altitude {:.0} m ASL · {:.0} m above ground",
            f.pos[1],
            f.height_m.max(0.0)
        ),
        format!(
            "Speed {:.0} km/h · speed factor x{:.2} · heading {:03.0}° {}",
            f.speed_mps * 3.6,
            f.scale,
            f.heading_deg,
            ocw_render::hud::compass(f.heading_deg)
        ),
        format!("Position x {:.0} z {:.0} m", f.pos[0], f.pos[2]),
    ];
    if let Some(g) = f.geo {
        let (lat, lon) = g.unproject([f.pos[0], f.pos[2]]);
        out.push(lat_lon(lat, lon));
    }
    if let Some((pkg, key)) = &f.tile {
        out.push(format!("Tile {}, {} of {pkg}", key.x, key.z));
    }
    if let Some((h, m, offset)) = f.local_time {
        let sign = if offset < 0 { '-' } else { '+' };
        let o = offset.unsigned_abs();
        out.push(format!(
            "Local time {h:02}:{m:02} (UTC{sign}{:02}:{:02})",
            o / 3600,
            (o / 60) % 60
        ));
    }
    out.push(format!(
        "Pins: {} · B: pin · I: hide · god.pins lists them",
        f.pins
    ));
    out
}

/// The inspection: shown or not (I), what the middle of the view points at, the pins.
#[derive(Resource, Debug, Clone)]
pub struct Inspector {
    pub shown: bool,
    pub centre: Option<Inspection>,
    pub panel: Vec<String>,
    pub pins: Pins,
    last_s: f64,
}

impl Default for Inspector {
    fn default() -> Self {
        Self {
            shown: true,
            centre: None,
            panel: Vec::new(),
            pins: Pins::default(),
            last_s: f64::NEG_INFINITY,
        }
    }
}

/// The package and tile at `p` (home metres).
pub fn tile_at(set: &ocw_world::WorldSet, p: [f64; 2]) -> Option<(String, TileKey)> {
    let i = set.owner(p)?;
    let m = &set.members()[i];
    let pkg = m.package()?;
    Some((
        m.id.clone(),
        TileKey::containing(m.frame.invert(p), f64::from(pkg.tile_size_m)),
    ))
}

/// What the world offers to the ray: terrain and buildings (the camera's
/// solid obstacles), the water of the packages.
pub type RayWorld<'a> = (
    Option<&'a ocw_render::Ground>,
    &'a ocw_render::camera::CameraObstacles,
    Option<&'a ocw_render::package::PackageWorld>,
    // The session's metres → the drawn ones (spec 4.7.5 E3 part 2):
    // the flight is in the former, the world in the latter.
    ocw_world::world_set::Frame,
);

/// Runs `f` with the world's ray surfaces (none registered: no obstacles).
fn with_ray_world<R>(world: &World, f: impl FnOnce(&RayWorld<'_>) -> R) -> R {
    let none = ocw_render::camera::CameraObstacles::default();
    let ray = (
        world.get_resource::<ocw_render::Ground>(),
        world
            .get_resource::<ocw_render::camera::CameraObstacles>()
            .unwrap_or(&none),
        world.get_resource::<ocw_render::package::PackageWorld>(),
        world
            .get_resource::<ocw_render::drawn::DrawnFrame>()
            .map_or(ocw_world::world_set::Frame::IDENTITY, |d| d.from_session()),
    );
    f(&ray)
}

/// Casts the view's ray from the camera along the view; returns the
/// hit and what is there (in the drawn metres).
pub fn cast(
    client: &ClientCore,
    (ground, obstacles, packages, to_view): &RayWorld<'_>,
) -> Option<Inspection> {
    let g = client.god();
    let f = g.flight();
    let solid = |x: f64, z: f64| ocw_render::camera::solid_height(*ground, obstacles, x, z);
    let view = ocw_render::FlightView {
        pos: to_view.apply3(f.pos),
        yaw: ocw_render::drawn::yaw_ccw(to_view, f.view_yaw()),
        pitch: f.view_pitch(),
        first_person: g.first_person(),
        ..Default::default()
    };
    let (eye, target) = ocw_render::camera::flight_eye(&view, &solid);
    let dir = (target - eye).normalize_or_zero();
    let set = packages.map(|p| p.set.as_ref());
    let surface = |x: f64, z: f64| {
        let water = set.and_then(|s| world_inspect::set_water_level(s, [x, z]));
        match (solid(x, z), water) {
            (Some(a), Some(w)) => Some(a.max(w)),
            (a, w) => a.or(w),
        }
    };
    let hit = world_inspect::raycast(
        [f64::from(eye.x), f64::from(eye.y), f64::from(eye.z)],
        [f64::from(dir.x), f64::from(dir.y), f64::from(dir.z)],
        world_inspect::MAX_RAY_M,
        &surface,
    )?;
    let heading = {
        let h = f64::from(dir.x).hypot(f64::from(dir.z));
        (h > 1e-6).then(|| [f64::from(dir.x) / h, f64::from(dir.z) / h])
    };
    Some(match set {
        Some(s) => world_inspect::inspect(s, [hit[0], hit[2]], hit[1], heading),
        None => Inspection {
            point: hit,
            elevation_m: ground.and_then(|g| (g.0)(hit[0], hit[2])),
            ..Default::default()
        },
    })
}

/// The pin key of unicorn flight: B (it was P until P became the photo
/// key, which also works in flight: 2026-11-29, spec 3.2.5).
pub const PIN_KEY: KeyCode = KeyCode::KeyB;

/// I toggles the inspection, B puts a pin ([`PIN_KEY`]); a few times a second the ray
/// and the panel are refreshed.
pub(crate) fn inspect(world: &mut World) {
    let now = crate::now(world);
    let keys = super::ride_keys(world)
        .then(|| world.get_resource::<ButtonInput<KeyCode>>())
        .flatten();
    let toggle = keys.is_some_and(|k| k.just_pressed(KeyCode::KeyI));
    let pin = keys.is_some_and(|k| k.just_pressed(PIN_KEY));
    let line = world.resource_scope(|world, mut inspector: Mut<Inspector>| {
        let world: &World = world;
        let Some(c) = crate::client(world).filter(|c| c.god().flying()) else {
            inspector.centre = None;
            inspector.panel.clear();
            return None;
        };
        with_ray_world(world, |ray| {
            if toggle {
                inspector.shown = !inspector.shown;
                inspector.last_s = f64::NEG_INFINITY;
            }
            let line = pin.then(|| put_pin(c, ray, &mut inspector));
            if !inspector.shown {
                inspector.centre = None;
                inspector.panel.clear();
                return line;
            }
            if now - inspector.last_s < 1.0 / INSPECT_HZ {
                return line;
            }
            inspector.last_s = now;
            inspector.centre = cast(c, ray);
            let g = c.god();
            let f = g.flight();
            let facts = PanelFacts {
                pos: f.pos,
                height_m: g.height_m(),
                speed_mps: f.speed(),
                scale: f.scale,
                heading_deg: ocw_sim::god::heading_deg(f.yaw),
                geo: c.geo_projection(),
                tile: ray.2.and_then(|p| tile_at(&p.set, [f.pos[0], f.pos[2]])),
                local_time: world
                    .get_resource::<RideView>()
                    .and_then(|v| v.sky.as_ref())
                    .map(|s| (s.sky.local.hour, s.sky.local.minute, s.sky.local.offset_s)),
                pins: inspector.pins.list().len(),
            };
            inspector.panel = panel_lines(&facts);
            line
        })
    });
    if let Some(l) = line {
        super::print(world, l);
    }
}

/// Puts a pin where the middle of the view points (below the unicorn when it
/// points at the sky).
fn put_pin(c: &ClientCore, world: &RayWorld<'_>, inspector: &mut Inspector) -> String {
    // Pins are kept in the session's metres (spec 4.7.5 E3 part 2).
    let (pos, label) = match cast(c, world) {
        Some(i) => (
            world.3.inverse().apply3(i.point),
            i.lines().first().cloned().unwrap_or_default(),
        ),
        None => {
            let p = c.god().flight().pos;
            let q = world.3.apply3(p);
            let y = world.0.and_then(|g| (g.0)(q[0], q[2])).unwrap_or(p[1]);
            ([p[0], y, p[2]], "below the unicorn".into())
        }
    };
    let n = inspector.pins.add(pos, label);
    inspector.last_s = f64::NEG_INFINITY;
    let line = inspector
        .pins
        .lines(c.geo_projection())
        .pop()
        .unwrap_or_default();
    info!("unicorn mode: {line}");
    format!("pin {n} put: {line}")
}

/// The panel's lines for what the middle of the view points at.
fn centre_lines(hit: Option<&Inspection>) -> Vec<String> {
    let mut lines = hit.map(Inspection::lines).unwrap_or_default();
    if lines.is_empty() {
        lines.push("sky".into());
    }
    let mut out = vec!["In the middle of the view:".to_string()];
    out.extend(lines.into_iter().map(|l| format!("  {l}")));
    out
}

/// The panel (with what the middle of the view points at; no mark there)
/// and the pins for the renderer.
pub(crate) fn update_view(
    inspector: Res<Inspector>,
    view: Option<ResMut<RideView>>,
    drawn: Option<Res<ocw_render::drawn::DrawnFrame>>,
) {
    let Some(mut view) = view else { return };
    let mut pins: Vec<ocw_render::PinView> = inspector
        .pins
        .list()
        .iter()
        .map(|p| ocw_render::PinView {
            number: p.number,
            pos: p.pos,
        })
        .collect();
    // Into the drawn metres (spec 4.7.5 E3 part 2).
    if let Some(d) = drawn.as_deref() {
        d.map(&mut pins);
    }
    if view.pins != pins {
        view.pins = pins;
    }
    if let Some(f) = view.flight.as_mut() {
        f.panel.clone_from(&inspector.panel);
        if !inspector.panel.is_empty() {
            f.panel.extend(centre_lines(inspector.centre.as_ref()));
        }
    }
}

pub(crate) fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("god.pins")
            .about("Unicorn mode: list the pins (B) with coordinates and a ready-to-copy --start X,Z; 'god.pins clear' removes them")
            .arg(Arg::new("action").value_parser(["list", "clear"]).default_value("list")),
        |world, m| {
            if m.get_one::<String>("action").is_some_and(|a| a == "clear") {
                world.resource_mut::<Inspector>().pins.clear();
                return Ok("pins removed".into());
            }
            let origin = crate::client(world).and_then(|c| c.geo_projection());
            Ok(world.resource::<Inspector>().pins.lines(origin).join("\n"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("god.pin").about("Unicorn mode: put a pin where the middle of the view points (B)"),
        |world, _| {
            if !crate::client(world).is_some_and(|c| c.god().flying()) {
                return Err("not flying (god on first)".into());
            }
            let line = world.resource_scope(|world, mut inspector: Mut<Inspector>| {
                let world: &World = world;
                let c = crate::client(world).expect("flying");
                with_ray_world(world, |ray| put_pin(c, ray, &mut inspector))
            });
            Ok(line)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("god.inspect")
            .about("Unicorn mode: the inspection panel (I); without an argument: what the middle of the view points at")
            .arg(Arg::new("state").value_parser(["on", "off"])),
        |world, m| {
            if let Some(s) = m.get_one::<String>("state") {
                let on = s == "on";
                let mut i = world.resource_mut::<Inspector>();
                i.shown = on;
                i.last_s = f64::NEG_INFINITY;
                return Ok(format!("inspection {}", if on { "on" } else { "off" }));
            }
            let i = world.resource::<Inspector>();
            match &i.centre {
                Some(c) => Ok(c.lines().join("\n")),
                None => Err("nothing in the middle of the view (flying with the inspection on?)".into()),
            }
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_are_numbered_and_listed_with_a_start() {
        let mut p = Pins::default();
        assert!(p.lines(None)[0].starts_with("no pins"));
        assert_eq!(p.add([1234.4, 455.0, -567.6], "Landstrasse · way 4711"), 1);
        assert_eq!(p.add([10.0, 400.0, 20.0], "Area: forest"), 2);
        let lines = p.lines(Some(Projection::local(47.14, 9.52)));
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].starts_with("pin 1: x 1234 z -568, 455 m"),
            "{}",
            lines[0]
        );
        assert!(lines[0].contains("Landstrasse · way 4711"), "{}", lines[0]);
        assert!(lines[0].ends_with("--start 1234,-568"), "{}", lines[0]);
        assert!(
            lines[0].contains("° N") && lines[0].contains("° E"),
            "{}",
            lines[0]
        );
        assert!(lines[1].ends_with("--start 10,20"));
        p.clear();
        assert!(p.list().is_empty());
        assert_eq!(p.add([0.0; 3], ""), 1, "numbers start again");
    }

    #[test]
    fn the_panel_shows_position_geo_tile_and_local_time() {
        let f = PanelFacts {
            pos: [1500.0, 1234.4, -2500.0],
            height_m: 380.0,
            speed_mps: 100.0,
            scale: 2.0,
            heading_deg: 45.0,
            geo: Some(Projection::local(47.14, 9.52)),
            tile: Some(("li-vaduz".into(), TileKey { x: 1, z: -3 })),
            local_time: Some((14, 5, 3600)),
            pins: 2,
        };
        let l = panel_lines(&f);
        assert_eq!(l[0], "Altitude 1234 m ASL · 380 m above ground");
        assert_eq!(
            l[1],
            "Speed 360 km/h · speed factor x2.00 · heading 045° NE"
        );
        assert_eq!(l[2], "Position x 1500 z -2500 m");
        // 2.5 km north (−z) and 1.5 km east of the origin.
        assert!(
            l[3].starts_with("47.162") && l[3].contains("° N 9.53"),
            "{}",
            l[3]
        );
        assert_eq!(l[4], "Tile 1, -3 of li-vaduz");
        assert_eq!(l[5], "Local time 14:05 (UTC+01:00)");
        assert!(l[6].starts_with("Pins: 2"));
        // Without a geographic origin, package or clock: those lines go.
        let bare = panel_lines(&PanelFacts {
            local_time: Some((23, 0, -3 * 3600 - 1800)),
            ..Default::default()
        });
        assert_eq!(bare.len(), 5);
        assert_eq!(bare[3], "Local time 23:00 (UTC-03:30)");
        assert_eq!(lat_lon(-33.5, -70.25), "33.50000° S 70.25000° W");
    }
}
