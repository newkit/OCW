//! A ride in a published per-region grid of before (spec 4.7.5 *The earth
//! is the only published map*): a last ride, a console line, an option of
//! the start that still names `…/worlds/grid/…` is ridden at the same place
//! on the earth. Where the place is not known the rider is told so
//! ([`ocw_worldstore::retired::GONE`]) and chooses it on the globe.
//!
//! A join is not translated: the server says what it rides, and by which
//! address ([`super::public`]).

use std::path::Path;

use ocw_client::menu::places::{self, Place};
use ocw_world::geo::{Projection, UtmFrame, UtmZone};
use ocw_world::grid::root::RootZone;
use ocw_worldstore::grids::GridWorld;
use ocw_worldstore::retired::{GONE, is_published_grid, on_the_earth};
use ocw_worldstore::stream::grid::{IndexKind, source_of, split_suffix};
use ocw_worldstore::world_list::{ListedWorld, StartAt};

use super::choice::{RideChoice, WorldMode};
use crate::Args;

/// What this device knows of the places in the grids of before.
#[derive(Default)]
pub(super) struct Known {
    /// The catalogue of the site whose earth is ridden instead.
    pub catalogue_url: String,
    /// The listed worlds: a route by its name.
    pub worlds: Vec<ListedWorld>,
    /// The recent and the featured places.
    pub places: Vec<Place>,
    /// The grids kept here, with the zone of their kept root.
    pub grids: Vec<(GridWorld, Option<RootZone>)>,
}

/// What else is kept of a saved ride.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Hint<'a> {
    /// The name of its place.
    pub place: Option<&'a str>,
    /// Where it was.
    pub at: Option<(f64, f64)>,
}

impl Known {
    /// Without an app (the start): what is kept on this device.
    pub(super) fn on_device(args: &Args, catalogue_url: String) -> Self {
        let dir = crate::worlds::cache(args)
            .root()
            .join(ocw_worldstore::stream::disk::STREAM_DIR);
        let grids = super::known_grids(args)
            .map(|k| k.load())
            .unwrap_or_default()
            .into_iter()
            .filter(|g| is_published_grid(&g.spec))
            .map(|g| {
                let zone = g.root_sha256.as_ref().and_then(|sha| {
                    ocw_worldstore::stream::file::kept_root_zone(&dir, sha, &g.spec)
                });
                (g, zone)
            })
            .collect();
        Self {
            catalogue_url,
            worlds: Vec::new(),
            places: places::featured(),
            grids,
        }
    }

    pub(super) fn of(world: &bevy::prelude::World) -> Self {
        let args = world.resource::<Args>();
        let mut k = Self::on_device(args, super::streamed::list_url(world));
        if let Some(m) = world.get_resource::<ocw_ui::world_list::StreamedWorldsMenu>() {
            k.worlds = m.0.globe_worlds().to_vec();
        }
        k.places.splice(0..0, ocw_ui::places::recent(world));
        k
    }

    /// The kept zone of the grid `spec` names: of that version, else (a
    /// `latest`) of the one opened last there.
    fn zone(&self, spec: &str) -> Option<&RootZone> {
        let of = |s: &str| {
            let src = source_of(s)?;
            let site = src.dir.split_once("/worlds/grid/")?.0.to_owned();
            Some((site, src))
        };
        let (site, src) = of(spec)?;
        self.grids.iter().find_map(|(g, z)| {
            let z = z.as_ref()?;
            let (s, kept) = of(&g.spec)?;
            let fits = s == site
                && (src.kind == IndexKind::Latest || kept.dir == src.dir)
                && src.zone.as_ref().is_none_or(|w| *w == z.zone);
            fits.then_some(z)
        })
    }

    fn named(&self, name: &str) -> Option<(f64, f64)> {
        let p = self.places.iter().find(|p| p.name == name)?;
        Some((p.lat, p.lon))
    }

    /// The start of the route `name`: as the earth lists it, else as the
    /// kept root does.
    fn route(&self, spec: &str, name: &str) -> Option<(f64, f64)> {
        let listed = self.worlds.iter().flat_map(|w| &w.routes);
        listed
            .filter(|r| r.name == name)
            .find_map(|r| r.start)
            .or_else(|| {
                let z = self.zone(spec)?;
                Some(z.routes.iter().find(|r| r.name == name)?.start)
            })
    }

    /// `choice`, on the earth when it names a published grid; [`GONE`]
    /// when its place is not known.
    pub(super) fn on_the_earth(
        &self,
        choice: RideChoice,
        hint: Hint,
    ) -> Result<RideChoice, String> {
        let RideChoice::World { world: spec, mode } = choice else {
            return Ok(choice);
        };
        if !is_published_grid(&spec) {
            return Ok(RideChoice::World { world: spec, mode });
        }
        let hinted = || hint.at.or_else(|| self.named(hint.place?));
        let (at, mode) = match mode {
            WorldMode::FreeRide { start } => {
                let at = match start {
                    Some(StartAt::LatLon(lat, lon)) => Some((lat, lon)),
                    Some(StartAt::Local(p)) => self
                        .zone(&spec)
                        .and_then(|z| {
                            let frame = UtmFrame {
                                zone: UtmZone::parse(&z.zone)?,
                                easting0: z.easting0,
                                northing0: z.northing0,
                            };
                            Some(Projection::Utm(frame).unproject(p))
                        })
                        .or_else(hinted),
                    None => split_suffix(&spec).2.or_else(hinted),
                };
                (at, WorldMode::FreeRide { start: None })
            }
            // A route file of before names the grid's own roads: the GPX it
            // was made from (kept beside it) is matched again.
            WorldMode::Route(r) if Path::new(&r).is_file() => {
                let gpx = Path::new(&r).with_extension("source.gpx");
                (gpx_start(&gpx), WorldMode::Gpx(gpx))
            }
            WorldMode::Route(r) => (self.route(&spec, &r).or(hint.at), WorldMode::Route(r)),
            WorldMode::Gpx(g) => (gpx_start(&g), WorldMode::Gpx(g)),
            // The world alone, with a test route: its place at most.
            WorldMode::RouteFile(_) | WorldMode::TestRoute(_) => {
                (hinted(), WorldMode::FreeRide { start: None })
            }
        };
        let at = at.ok_or(GONE)?;
        Ok(RideChoice::World {
            world: on_the_earth(&self.catalogue_url, at),
            mode,
        })
    }
}

/// The first point of a GPX file.
fn gpx_start(file: &Path) -> Option<(f64, f64)> {
    let text = std::fs::read_to_string(file).ok()?;
    let gpx = ocw_world::gpx::Gpx::parse(&text).ok()?;
    let p = gpx.points.first()?;
    Some((p.lat, p.lon))
}

/// The start's options (`--world …`): a published grid becomes its place on
/// the earth. Not known: the options of that ride go, the app starts without
/// it and the sentence is given back for the rider. With `--join` or
/// `--server` they stay: the server says what is ridden.
pub fn at_the_start(args: &mut Args) -> Option<String> {
    let old = args.world.as_deref().is_some_and(is_published_grid);
    if !old || args.server.is_some() || args.join.is_some() {
        return None;
    }
    let known = Known::on_device(args, super::streamed::default_list_url());
    let hint = Hint {
        place: None,
        at: args.start_at,
    };
    match known.on_the_earth(RideChoice::from_args(args), hint) {
        Ok(choice) => {
            choice.apply_to(args);
            None
        }
        Err(e) => {
            args.world = None;
            args.route = None;
            args.route_gpx = None;
            args.route_file = None;
            args.free_ride = false;
            args.start = None;
            args.start_at = None;
            Some(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use ocw_worldstore::made_up_site::{CATALOGUE, EARTH, Region, Site};

    const OLD: &str = "https://files.invalid/worlds/grid/v1/root.json#32N";

    fn frame() -> UtmFrame {
        UtmFrame {
            zone: UtmZone::parse("32N").unwrap(),
            easting0: 454_000.0,
            northing0: 5_414_000.0,
        }
    }

    /// A device that rode the grid `v1` once and has the server's list.
    fn known() -> Known {
        let start = (48.8, 8.3);
        let earth = Site::earth(&[
            Region::new("Made-up Forest", &["32N/448/5408/16"]).with_route(
                "Listed climb",
                start,
                (48.9, 8.4),
            ),
        ]);
        let zone: RootZone = serde_json::from_value(serde_json::json!({
            "zone": "32N", "easting0": 454_000.0, "northing0": 5_414_000.0,
            "name": "Made-up Forest", "origin": [48.877, 8.373],
            "tile_size_m": 1000.0, "samples": 101, "blocks": ["32N/448/5408/16"],
            "routes": [{"name": "Kept climb", "slug": "kept-climb", "length_km": 3.0,
                "climb_m": 100.0, "start_block": "32N/448/5408/16",
                "start": [48.81, 8.31], "end": [48.82, 8.32]}],
        }))
        .unwrap();
        let grid = GridWorld::opened(OLD, "Made-up Forest", "v1", "32N", None, vec![]).unwrap();
        Known {
            catalogue_url: CATALOGUE.into(),
            worlds: earth.listed(),
            places: vec![Place::new("Ada Town", "town", 48.7, 8.2)],
            grids: vec![(grid, Some(zone))],
        }
    }

    fn line(l: &str) -> RideChoice {
        let words = ocw_render::console::split_line(l);
        let m = super::super::choice::command()
            .try_get_matches_from(&words)
            .unwrap();
        RideChoice::from_switch(&super::super::choice::SwitchArgs::from_matches(&m)).unwrap()
    }

    /// The start and the mode of the ride `l` becomes.
    fn becomes(l: &str, hint: Hint) -> Result<((f64, f64), WorldMode), String> {
        let c = known().on_the_earth(line(l), hint)?;
        let RideChoice::World { world, mode } = c else {
            panic!("{c:?}")
        };
        assert!(world.starts_with(EARTH), "{world}");
        Ok((source_of(&world).unwrap().start.unwrap(), mode))
    }

    fn near(a: (f64, f64), b: (f64, f64)) {
        assert!(
            (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5,
            "{a:?} {b:?}"
        );
    }

    /// Every way a saved ride names its place opens that place.
    #[test]
    fn an_old_ride_is_ridden_at_its_place_on_the_earth() {
        let free = WorldMode::FreeRide { start: None };
        let none = Hint::default();
        let w = format!("ride.switch --world \"{OLD}\"");
        let (at, mode) = becomes(&format!("{w} --free-ride --at 47.141,9.521"), none).unwrap();
        near(at, (47.141, 9.521));
        assert_eq!(mode, free);
        // The zone's metres, by the root kept from the ride of then; a
        // `latest` by the version opened last.
        for spec in [OLD, "https://files.invalid/worlds/grid/latest#32N"] {
            let l = format!("ride.switch --world \"{spec}\" --free-ride --start 1380,300");
            let (at, mode) = becomes(&l, none).unwrap();
            near(at, frame().unproject([1380.0, 300.0]));
            assert_eq!(mode, free);
        }
        for (name, start) in [("Listed climb", (48.8, 8.3)), ("Kept climb", (48.81, 8.31))] {
            let (at, mode) = becomes(&format!("{w} --route \"{name}\""), none).unwrap();
            near(at, start);
            assert_eq!(mode, WorldMode::Route(name.into()));
        }
        // Without a start: what is kept beside the line.
        let hint = Hint {
            place: Some("Ada Town"),
            at: None,
        };
        near(becomes(&w, hint).unwrap().0, (48.7, 8.2));
        let hint = Hint {
            place: None,
            at: Some((47.0, 9.0)),
        };
        near(becomes(&w, hint).unwrap().0, (47.0, 9.0));
    }

    #[test]
    fn a_gpx_ride_starts_where_its_track_does() {
        let dir = tempfile::tempdir().unwrap();
        let gpx = r#"<gpx version="1.1"><trk><name>Made up</name><trkseg>
            <trkpt lat="48.75" lon="8.25"/><trkpt lat="48.76" lon="8.26"/></trkseg></trk></gpx>"#;
        let route = dir.path().join("mine.ocw-graph-route");
        let source = dir.path().join("mine.source.gpx");
        std::fs::write(&route, "ocw-graph-route 1\n").unwrap();
        let l = format!(
            "ride.switch --world \"{OLD}\" --route \"{}\"",
            route.display()
        );
        assert_eq!(
            becomes(&l, Hint::default()).unwrap_err(),
            GONE,
            "no GPX beside it"
        );
        std::fs::write(&source, gpx).unwrap();
        let (at, mode) = becomes(&l, Hint::default()).unwrap();
        near(at, (48.75, 8.25));
        assert_eq!(mode, WorldMode::Gpx(source));
    }

    #[test]
    fn an_unknown_place_is_said_and_everything_else_is_left_alone() {
        let w = format!("ride.switch --world \"{OLD}\"");
        for l in [w.clone(), format!("{w} --route \"Nobody's climb\"")] {
            assert_eq!(becomes(&l, Hint::default()).unwrap_err(), GONE);
        }
        let other = "https://files.invalid/worlds/grid/v9/root.json#32N";
        let l = format!("ride.switch --world \"{other}\" --free-ride --start 1,2");
        assert_eq!(becomes(&l, Hint::default()).unwrap_err(), GONE);
        for l in [
            "ride.switch --route hills".to_owned(),
            format!("ride.switch --world \"{EARTH}#48.8,8.3\" --free-ride"),
            "ride.switch --world \"build/worlds/grid/v1/root.json#32N\" --free-ride".into(),
            "ride.switch --world \"http://127.0.0.1:9/worlds/grid/latest#32N\" --free-ride".into(),
        ] {
            let c = line(&l);
            assert_eq!(known().on_the_earth(c.clone(), Hint::default()), Ok(c));
        }
    }

    /// The start's options: translated, or gone with a sentence; a join
    /// keeps what its server is said to ride.
    #[test]
    fn the_start_s_options_open_the_earth_or_say_it() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().to_str().unwrap().to_owned();
        let args = |v: &[&str]| {
            let base = ["ocw-desktop", "--world-cache", &cache, "--world", OLD];
            Args::parse_from(base.into_iter().chain(v.iter().copied()))
        };
        let mut a = args(&["--free-ride", "--start-at", "47.141,9.521"]);
        assert_eq!(at_the_start(&mut a), None);
        let src = source_of(a.world.as_deref().unwrap()).unwrap();
        assert_eq!(src.start, Some((47.141, 9.521)));
        assert!(a.free_ride && !is_published_grid(a.world.as_deref().unwrap()));
        let mut a = args(&["--free-ride"]);
        assert_eq!(at_the_start(&mut a).as_deref(), Some(GONE));
        assert_eq!(crate::start::start_mode(&a), crate::start::StartMode::Room);
        for join in [
            &["--join", "ocw://127.0.0.1:47800"][..],
            &["--server", "127.0.0.1:47800"],
        ] {
            let mut a = args(join);
            assert_eq!(at_the_start(&mut a), None);
            assert_eq!(a.world.as_deref(), Some(OLD));
        }
    }
}
