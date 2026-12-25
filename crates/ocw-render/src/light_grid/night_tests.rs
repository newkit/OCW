//! The night in the grid (realism plan stage GI5a): the real sky – date,
//! place, clouds, night brightness – through the app's sky system, the
//! engine and the shader's twin, to what a rider sees.

use ocw_sky::{Sky as DaySky, Zone, zone::DEFAULT_PLACE};

use super::*;
use crate::hemisphere::HemisphereLight;
use crate::night_sky::LightPollution;
use crate::sky::{ExposureState, SkyMode, SkyPlugin, SkySettings, SkyView, Sun};

const WHITE_LAND: SurfaceWeather = SurfaceWeather {
    wet: 0.0,
    snow: 1.0,
    ramp: Ramp { a: 0.0, b: 0.0 },
};
/// The look tests' limit between two frames (`scripts/flash_detect.py`,
/// `THRESHOLD`; grey levels of 255).
const FLASH: f32 = 20.0;
/// A step of the light around nobody sees at a minute a second.
const STEP: f32 = 2.0;

type Local = ((i32, u32, u32), (u32, u32, u32));

fn ms(at: Local) -> i64 {
    Zone::get("Europe/Vaduz")
        .unwrap()
        .instant(at.0, at.1)
        .unwrap()
        .0
}

/// The sky of the ride as the app has it.
struct Ride {
    app: App,
    sun: Entity,
    floor: f32,
}

impl Ride {
    fn new(dt: f32, floor: f32, weather: Option<&str>) -> Self {
        let mut view = RideView::new(ocw_world::Route::test_loop());
        view.weather = weather.map(crate::weather::tests::view_of);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                Duration::from_secs_f32(dt),
            ))
            .insert_resource(view)
            .insert_resource(GlobalAmbientLight::default())
            .insert_resource(ClearColor::default())
            .init_resource::<Feed>()
            .insert_resource(LightPollution(0.0))
            .add_plugins(crate::console::ConsoleCorePlugin)
            .add_plugins(SkyPlugin);
        let mut settings = app.world_mut().resource_mut::<SkySettings>();
        settings.night_floor = floor;
        // The key light as it reaches the ground: with the atmosphere it is
        // the one above the air, which the card dims.
        settings.mode = SkyMode::Simple;
        let sun = app
            .world_mut()
            .spawn((Sun, DirectionalLight::default(), Transform::default()))
            .id();
        Self { app, sun, floor }
    }

    /// In the middle of a town.
    fn in_town(mut self) -> Self {
        self.app.insert_resource(LightPollution(1.0));
        self
    }

    /// The light at the instant `ms`.
    fn at(&mut self, ms: i64) -> Seen {
        let zone = Zone::get("Europe/Vaduz").unwrap();
        let sky = DaySky::at(ms, &zone, DEFAULT_PLACE, self.floor);
        let sun_el = sky.sun.elevation_deg;
        let moon_el = sky.moon.elevation_deg;
        self.app.world_mut().resource_mut::<RideView>().sky = Some(SkyView {
            hud: String::new(),
            sky,
        });
        self.app.update();
        let w = self.app.world();
        let l = w.get::<DirectionalLight>(self.sun).unwrap();
        let c = l.color.to_linear();
        Seen {
            feed: *w.resource::<Feed>(),
            sources: w.resource::<HemisphereLight>().sources.unwrap(),
            direct: white(l.illuminance, Vec3::new(c.red, c.green, c.blue)),
            ev: w.resource::<ExposureState>().0.unwrap(),
            sun_el,
            moon_el,
        }
    }
}

#[derive(Clone, Copy)]
struct Seen {
    feed: Feed,
    sources: Sources,
    /// The sun or the moon on a white surface facing it.
    direct: Vec3,
    ev: f32,
    sun_el: f64,
    moon_el: f64,
}

impl Seen {
    fn order(
        &self,
        pkg: &Arc<WorldPackage>,
        at: Vec3,
        weather: SurfaceWeather,
        dt: f32,
        budget: Budget,
    ) -> Order {
        let sides = [self.feed.towards, self.feed.sky_side];
        Order {
            light: lighting(&self.feed, sides, weather, &mut None),
            ..order(pkg, &self.feed, at, dt, budget)
        }
    }

    /// How bright a light grey surface in this light is on the screen (0 –
    /// 255).
    fn grey(&self, light: Vec3) -> f32 {
        self.rgb(Vec3::splat(lum(light.to_array()))).x
    }

    /// The same by colour.
    fn rgb(&self, light: Vec3) -> Vec3 {
        (light * 0.4 * (-self.ev).exp2() / 1.2).map(|v| {
            let v = v.clamp(0.0, 1.0);
            255.0
                * if v <= 0.003_130_8 {
                    12.92 * v
                } else {
                    1.055 * v.powf(1.0 / 2.4) - 0.055
                }
        })
    }

    /// As shares of the night brightness.
    fn of_floor(&self, light: Vec3) -> f32 {
        lum(light.to_array()) / lum(self.sources.floor.to_array())
    }
}

/// The ambient light on a surface, in the renderer's units.
fn ambient(u: &LightGridUniform, card: &Card, s: &Seen, p: Vec3, n: Vec3) -> Vec3 {
    let far = Hemisphere::new(&s.sources, &Ground::default());
    let g = read(u, card, p, n, n);
    far.factor(n.y, 1.0).lerp(g.xyz(), g.w) * s.sources.flat
}

/// The grid at rest in the light `s`.
fn rest(
    pkg: &Arc<WorldPackage>,
    s: &Seen,
    at: Vec3,
    weather: SurfaceWeather,
) -> (LightGridUniform, Card) {
    let (mut e, mut card) = (Engine::new(SMALL), Card::new(&SMALL));
    let mut shown = Shown::default();
    for _ in 0..80 {
        shown = e.step(&s.order(pkg, at, weather, 0.1, Budget::Probes(1 << 20)));
        card.write(&shown.patches);
    }
    assert_eq!((shown.stats.waiting, shown.mix), ([0, 0], 1.0));
    let u = LightGridUniform::new(&shown, &SMALL, &Frame::IDENTITY, &s.feed, 1.0);
    (u, card)
}

/// Where the rider stands in [`town`]: in the alley's mouth.
const HERE: Vec3 = Vec3::new(500.0, Y + 1.2, 512.0);

/// What they see there: open ground, the houses' two fronts, a wall in the
/// alley, the ground in it and the underside of the bridge. With whether the
/// moon or the sun reaches it.
fn spots() -> [(&'static str, Vec3, Vec3, bool); 7] {
    [
        ("ground", Vec3::new(515.0, Y, 540.0), Vec3::Y, true),
        (
            "south front",
            Vec3::new(465.0, Y + 4.0, 524.0),
            Vec3::Z,
            true,
        ),
        (
            "north front",
            Vec3::new(465.0, Y + 4.0, 500.0),
            Vec3::NEG_Z,
            true,
        ),
        (
            "east front",
            Vec3::new(490.0, Y + 4.0, 505.0),
            Vec3::X,
            true,
        ),
        (
            "alley wall",
            Vec3::new(470.0, Y + 3.0, 510.0),
            Vec3::Z,
            false,
        ),
        ("alley", Vec3::new(470.0, Y, 512.0), Vec3::Y, false),
        (
            "bridge",
            Vec3::new(545.0, Y + 5.2, 512.0),
            Vec3::NEG_Y,
            false,
        ),
    ]
}

/// Runs from `from` to `to` at `speed` on white land and holds every step on
/// every spot under the look tests' limit; the largest one (of the light around
/// alone once the sun is down, and of all light on the whole way) and the lights on
/// the way.
fn through(from: i64, to: i64, speed: f64) -> ([f32; 2], Vec<Seen>) {
    const DT: f32 = 1.0 / 15.0;
    let pkg = Arc::new(town());
    let mut ride = Ride::new(DT, ocw_sky::light::DEFAULT_NIGHT_FLOOR, None);
    let (mut e, mut card) = (Engine::new(SMALL), Card::new(&SMALL));
    let start = ride.at(from);
    let o = start.order(&pkg, HERE, WHITE_LAND, 0.1, Budget::Probes(1 << 20));
    for _ in 0..80 {
        card.write(&e.step(&o).patches);
    }
    let mut last: Vec<[f32; 2]> = Vec::new();
    let (mut most, mut way) = ([0.0f32; 2], Vec::new());
    let frames = ((to - from) as f64 / 1000.0 / speed / f64::from(DT)) as i64;
    for i in 0..=frames {
        let now = from + (i as f64 * f64::from(DT) * speed * 1000.0) as i64;
        let s = ride.at(now);
        // What the thread does in a frame of 15 a second.
        let shown = e.step(&s.order(&pkg, HERE, WHITE_LAND, DT, Budget::Probes(160)));
        card.write(&shown.patches);
        let u = LightGridUniform::new(&shown, &SMALL, &Frame::IDENTITY, &s.feed, 1.0);
        let grey: Vec<[f32; 2]> = spots()
            .iter()
            .map(|&(_, p, n, open)| {
                let direct = s.direct * n.dot(s.feed.towards).max(0.0) * f32::from(open);
                let around = ambient(&u, &card, &s, p, n);
                [s.grey(around), s.grey(around + direct)]
            })
            .collect();
        for ((a, b), spot) in last.iter().zip(&grey).zip(spots()) {
            let step = [0, 1].map(|i| (a[i] - b[i]).abs());
            assert!(
                step[1] < FLASH,
                "{}, sun {:.2}°, moon {:.2}°: {a:?} {b:?}",
                spot.0,
                s.sun_el,
                s.moon_el
            );
            // From the sun's last limb on.
            if s.sun_el < -1.0 {
                most[0] = most[0].max(step[0]);
            }
            most[1] = most[1].max(step[1]);
        }
        last = grey;
        way.push(s);
    }
    println!(
        "x{speed}: largest step {:.2} of 255 in the light around at night, {:.2} in all, in {frames} frames",
        most[0], most[1]
    );
    (most, way)
}

/// From the sun to the moon through a whole dusk, a minute a second, and in
/// a hurry, ten minutes a second.
#[test]
fn no_step_through_a_dusk() {
    let (from, to) = (
        ms(((2026, 11, 22), (16, 10, 0))),
        ms(((2026, 11, 22), (18, 50, 0))),
    );
    let (most, way) = through(from, to, 60.0);
    assert!(most[0] < STEP, "{most:?}");
    let (a, b) = (way[0], way[way.len() - 1]);
    assert!(!a.feed.moon && b.feed.moon && b.feed.towards.y > 0.3);
    assert!(
        a.sun_el > 1.0 && b.sun_el < -18.0,
        "{} {}",
        a.sun_el,
        b.sun_el
    );
    through(from, to, 600.0);
}

/// From the moon to the sun through a whole dawn.
#[test]
fn no_step_through_a_dawn() {
    let (from, to) = (
        ms(((2026, 11, 26), (5, 40, 0))),
        ms(((2026, 11, 26), (8, 20, 0))),
    );
    let (most, way) = through(from, to, 60.0);
    assert!(most[0] < STEP, "{most:?}");
    let (a, b) = (way[0], way[way.len() - 1]);
    assert!(a.feed.moon && !b.feed.moon);
    assert!(
        a.sun_el < -18.0 && b.sun_el > 3.0,
        "{} {}",
        a.sun_el,
        b.sun_el
    );
}

/// The moon goes down in the night: what it did fades, nothing is left.
#[test]
fn no_step_through_a_moonset() {
    let evening = ms(((2026, 11, 20), (22, 0, 0)));
    let mut ride = Ride::new(0.1, 0.1, None);
    let set = (0..720)
        .map(|m| evening + m * 60_000)
        .find(|&t| ride.at(t).moon_el < 0.0)
        .unwrap();
    let (most, way) = through(set - 45 * 60_000, set + 30 * 60_000, 60.0);
    assert!(most[0] < STEP, "{most:?}");
    let (a, b) = (way[0], way[way.len() - 1]);
    assert!(a.feed.moon && a.feed.key.y > 0.0, "{:?}", a.feed);
    assert!(!b.feed.moon && b.feed.key == Vec3::ZERO, "{:?}", b.feed);
}

const FULL_MOON: Local = ((2026, 11, 25), (0, 0, 0));
const NEW_MOON: Local = ((2026, 12, 9), (0, 0, 0));

/// Full moon: snow sends more of it up a wall than dark land, bluish, and
/// more than the hemisphere light of the night brightness has in the shade.
#[test]
fn the_full_moon_shines_back_from_snow() {
    let pkg = Arc::new(town());
    let s = Ride::new(0.1, 0.1, None).at(ms(FULL_MOON));
    assert!(s.feed.moon);
    let at = |weather| {
        let (u, card) = rest(&pkg, &s, HERE, weather);
        spots().map(|(_, p, n, _)| ambient(&u, &card, &s, p, n))
    };
    let (snow, land) = (at(WHITE_LAND), at(SurfaceWeather::default()));
    for (i, spot) in spots().iter().enumerate() {
        let (a, b) = (s.of_floor(snow[i]), s.of_floor(land[i]));
        println!(
            "{:12} snow {a:.2}, land {b:.2} of the night brightness",
            spot.0
        );
        assert!(a > 1.0 && b > 0.999, "{} {a} {b}", spot.0);
        assert!(
            snow[i].z > 1.3 * snow[i].x,
            "moonlight is blue: {}",
            snow[i]
        );
    }
    for i in [1, 2, 3] {
        assert!(
            s.of_floor(snow[i]) > 1.2 * s.of_floor(land[i]),
            "{}",
            spots()[i].0
        );
    }
}

/// New moon, and a full moon behind thick clouds: nothing bounces, the light
/// is the night brightness, no less anywhere.
#[test]
fn without_a_moon_nothing_bounces() {
    let pkg = Arc::new(town());
    let dark = Ride::new(0.1, 0.1, None).at(ms(NEW_MOON));
    assert!(!dark.feed.moon && dark.feed.key == Vec3::ZERO);
    let (u, card) = rest(&pkg, &dark, HERE, WHITE_LAND);
    for (name, p, n, _) in spots() {
        let k = dark.of_floor(ambient(&u, &card, &dark, p, n));
        println!("new moon {name}: {k:.3} of the night brightness");
        assert!((0.999..1.06).contains(&k), "{name} {k}");
    }
    let storm = Ride::new(0.1, 0.1, Some("overcast")).at(ms(FULL_MOON));
    let clear = Ride::new(0.1, 0.1, None).at(ms(FULL_MOON));
    let (a, b) = (storm.feed.key.length(), clear.feed.key.length());
    assert!(a < 0.05 * b, "{a} {b}");
}

/// In a forest at new moon no side of a rider or of the ground gets less than
/// the night brightness they have set, whatever it is.
#[test]
fn the_night_brightness_holds_in_a_forest() {
    let pkg = Arc::new(ocw_world::woods::fixture::wood_package());
    let ground = pkg.height(600.0, 500.0).unwrap() as f32;
    let at = Vec3::new(600.0, ground + 1.2, 500.0);
    for floor in [0.05, 0.1, 0.3] {
        let s = Ride::new(0.1, floor, None).at(ms(NEW_MOON));
        let (u, card) = rest(&pkg, &s, at, SurfaceWeather::default());
        let far = Hemisphere::new(&s.sources, &Ground::default());
        let shown = |light: Vec3| lum(light.to_array()) * (9.7 - s.ev).exp2() / 600.0;
        for (p, n) in sides(at) {
            let g = shown(on_rider(&u, &card, &far, p, n) * s.sources.flat);
            // (The night's blue is darker than white: two thirds.)
            assert!(g >= 0.65 * floor, "{floor} {n}: {g}");
            assert!(s.of_floor(on_rider(&u, &card, &far, p, n) * s.sources.flat) > 0.999);
        }
        // The shader's lower limit alone would hold that too. Without it the
        // base still brings all but what the trees take of the stars' light.
        let mut bare = u;
        bare.floor = Vec4::ZERO.with_w(u.floor.w);
        for (p, n) in sides(at) {
            let k = s.of_floor(on_rider(&bare, &card, &far, p, n) * s.sources.flat);
            assert!(k > 0.9, "without the limit: {floor} {n}: {k}");
        }
        let k = s.of_floor(ambient(&u, &card, &s, at.with_y(ground), Vec3::Y));
        assert!(k > 0.999, "{floor}: {k}");
    }
}

/// Open land has the same light in the grid as beyond it, in brightness and
/// in colour: by day, in the twilight and at night, with and without a moon,
/// in the country and in a town, under a clear and a closed sky, at every
/// night brightness from the menu's "realistic darkness" on.
#[test]
fn no_ring_where_the_grid_ends() {
    for floor in [0.0, 0.01, 0.05, 0.1, 0.3] {
        for weather in [None, Some("overcast")] {
            for town in [false, true] {
                let ride = Ride::new(0.1, floor, weather);
                let mut ride = if town { ride.in_town() } else { ride };
                for t in [
                    ((2026, 11, 22), (12, 0, 0)),
                    ((2026, 11, 22), (17, 10, 0)),
                    ((2026, 11, 22), (17, 40, 0)),
                    FULL_MOON,
                    NEW_MOON,
                ] {
                    let s = ride.at(ms(t));
                    let f = s.feed;
                    let (open, far) = (f.sky + f.base, s.sources.sky);
                    assert!(
                        (open - far).abs().max_element() <= 1e-3 * far.max_element(),
                        "{floor}, {weather:?}, town {town}, {t:?}: {open} beyond {far}"
                    );
                    // The flat light of before: the brightness is its, whatever
                    // the colour, and the lower limit is never above it.
                    let a = ride.app.world().resource::<GlobalAmbientLight>();
                    let c = a.color.to_linear();
                    let flat = Vec3::new(c.red, c.green, c.blue) * a.brightness;
                    assert!((flat - s.sources.flat).length() <= 1e-5 * flat.length());
                    let k = lum(far.to_array()) / lum(flat.to_array()).max(1e-9);
                    assert!(flat == Vec3::ZERO || (0.999..1.001).contains(&k), "{k}");
                    assert!(f.floor.cmple(far * 1.000_01).all());
                }
            }
        }
    }
}

/// The same as drawn, on open ground beside the town's houses at new moon: the
/// darkness of 0 % stays dark in the grid, and a town's warm glow under
/// closed clouds has one colour in the grid and beyond it.
#[test]
fn a_towns_glow_is_the_same_beyond_the_grid() {
    let pkg = Arc::new(town());
    for floor in [0.0, 0.1] {
        for weather in [None, Some("overcast")] {
            let s = Ride::new(0.1, floor, weather).in_town().at(ms(NEW_MOON));
            let (u, card) = rest(&pkg, &s, HERE, SurfaceWeather::default());
            let (p, up) = (Vec3::new(515.0, Y, 540.0), Vec3::Y);
            let near = s.rgb(ambient(&u, &card, &s, p, up));
            let far = s.rgb(s.sources.sky.max(s.sources.floor));
            println!("{floor} {weather:?}: {near} in the grid, {far} beyond it");
            let apart = (near - far).abs().max_element();
            assert!(apart < 1.5, "{floor} {weather:?}: {near}, {far}");
            if floor == 0.0 {
                assert!(near.max_element() < 1.0, "{near}");
            }
        }
    }
    // The glow is there: warmer than the country's night.
    let red = |ride: Ride| {
        let c = { ride }.at(ms(NEW_MOON)).sources.sky;
        c.x / c.z
    };
    let town = red(Ride::new(0.1, 0.1, Some("overcast")).in_town());
    let country = red(Ride::new(0.1, 0.1, Some("overcast")));
    assert!(town > 1.3 * country, "{town} {country}");
}

/// Clouds close before the full moon from one frame to the next: what it lit
/// goes softly.
#[test]
fn no_step_when_clouds_cover_the_moon() {
    const DT: f32 = 1.0 / 30.0;
    let pkg = Arc::new(town());
    let clear = Ride::new(DT, 0.1, None).at(ms(FULL_MOON));
    let closed = Ride::new(DT, 0.1, Some("overcast")).at(ms(FULL_MOON));
    let (mut e, mut card) = (Engine::new(SMALL), Card::new(&SMALL));
    for _ in 0..80 {
        let o = clear.order(&pkg, HERE, WHITE_LAND, 0.1, Budget::Probes(1 << 20));
        card.write(&e.step(&o).patches);
    }
    let mut last: Vec<f32> = Vec::new();
    let mut most = 0.0f32;
    for i in 0..240 {
        let s = if i < 10 { &clear } else { &closed };
        let shown = e.step(&s.order(&pkg, HERE, WHITE_LAND, DT, Budget::Probes(160)));
        card.write(&shown.patches);
        // The grid's own light, seen with one exposure.
        let u = LightGridUniform::new(&shown, &SMALL, &Frame::IDENTITY, &clear.feed, 1.0);
        let grey: Vec<f32> = spots()
            .iter()
            .map(|&(_, p, n, _)| clear.grey(ambient(&u, &card, &clear, p, n)))
            .collect();
        for (a, b) in last.iter().zip(&grey) {
            most = most.max((a - b).abs());
        }
        last = grey;
    }
    println!("clouds over the moon: largest step {most:.2} of 255");
    assert!(most > 0.01 && most < 2.0 * STEP, "{most}");
}

/// The first frame of a recording comes before the first sky: the engine
/// measures it and goes on (it hung there, its sky had no direction).
#[test]
fn a_recording_starts_before_the_first_sky() {
    let feed = Feed::default();
    assert_eq!(feed.sky_side, Vec3::ZERO);
    let light = lighting(
        &feed,
        [feed.towards, feed.sky_side],
        Default::default(),
        &mut None,
    );
    let Sky::Clear { sun, .. } = light.sky else {
        panic!("{:?}", light.sky);
    };
    assert_eq!(sun, Vec3::Y);
    let mut e = Engine::new(SMALL);
    let at = Vec3::new(500.0, Y + 1.2, 512.0);
    let shown = e.step(&order(
        &Arc::new(town()),
        &feed,
        at,
        1.0 / 60.0,
        Budget::Probes(96),
    ));
    assert!(shown.stats.probes > 0);
}
