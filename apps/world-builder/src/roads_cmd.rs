//! The solved roads file of a region (spec 4.7.3 Q7 (C), pass 1): what
//! `world-builder roads` writes and `world-builder package --roads FILE
//! --bbox PIECE` reads – one road graph for the whole region with its
//! solved heights, the junction rules and places (`JNCT`), the roads' OSM
//! layers (`RLYR`), the region, projection and time zone, as a world
//! package without tiles; beside it what a package does not keep but a
//! piece needs to build its ground exactly as the whole region would: the
//! heights and widths at full precision (the package stores them as f32),
//! the detected bridge spans, the vertices the height solve planned a
//! junction surface at, the graph's build statistics and the region's
//! water levels (a river's level runs down its whole chain). The package
//! also carries the region's package-wide traffic parts – the bus stops
//! and lines and the car parks (TRFC without edge rules or signals) – and
//! its aerodromes (AERO): a piece sees only its part of a bus line, so
//! every piece copies them unchanged ([`copy_package_wide`]).

use std::path::Path;

use ocw_world::WorldPackage;
use ocw_world::bridges::BridgeSource;
use ocw_worldgen::bridges::Span;
use ocw_worldgen::build::BuildStats;

/// The file's first bytes (format 1).
pub const MAGIC: &[u8; 8] = b"OCWROAD1";

/// The package-wide parts of a region a piece cannot make alone: the bus
/// stops (the lines refer to them by index), bus lines and car parks of
/// the whole package's tiles (TRFC) and the aerodromes (AERO).
#[derive(Debug, Clone, PartialEq)]
pub struct PackageWide {
    pub stops: Vec<ocw_world::traffic::BusStop>,
    pub bus_routes: Vec<ocw_world::traffic::BusRoute>,
    pub parking: Vec<ocw_world::traffic::ParkingArea>,
    pub aero: Option<ocw_world::aero::Aero>,
}

impl PackageWide {
    /// The parts of a roads file's package (`None`: a roads file without
    /// traffic, e.g. one written before them).
    pub fn of(pkg: &WorldPackage) -> Option<Self> {
        let t = pkg.traffic.as_deref()?;
        Some(Self {
            stops: t.stops.clone(),
            bus_routes: t.bus_routes.clone(),
            parking: t.parking.clone(),
            aero: pkg.aero.clone(),
        })
    }
}

/// Keeps the package-wide parts of `whole` (built on the region's whole
/// tile cover) in the roads file's package `pkg`: the traffic without the
/// edges' rules and signals (those are each piece's) and the aerodromes.
pub fn keep_package_wide(pkg: &mut WorldPackage, whole: &WorldPackage) {
    pkg.traffic = whole.traffic.as_deref().map(|t| {
        std::sync::Arc::new(ocw_world::traffic::TrafficData {
            country: t.country,
            edges: Default::default(),
            controls: Vec::new(),
            stops: t.stops.clone(),
            bus_routes: t.bus_routes.clone(),
            parking: t.parking.clone(),
            blocks: Default::default(),
        })
    });
    pkg.aero = whole.aero.clone();
}

/// A piece takes the region's package-wide parts unchanged: its own
/// traffic keeps the edges' rules and signals, its stops, lines and car
/// parks and its aerodromes are replaced by the region's.
pub fn copy_package_wide(pkg: &mut WorldPackage, wide: &PackageWide) {
    let mut t = pkg.traffic.as_deref().cloned().unwrap_or_default();
    t.stops.clone_from(&wide.stops);
    t.bus_routes.clone_from(&wide.bus_routes);
    t.parking.clone_from(&wide.parking);
    pkg.traffic = Some(std::sync::Arc::new(t));
    pkg.aero.clone_from(&wide.aero);
}

/// The solved roads of a region.
pub struct SolvedRoads {
    /// The graph (exact heights), `junctions` with the index only, the
    /// region, projection, time zone and `look.road_layers`, the
    /// package-wide traffic ([`PackageWide`]); no tiles.
    pub pkg: WorldPackage,
    pub spans: Vec<Span>,
    pub plan_vertices: Option<Vec<bool>>,
    pub stats: BuildStats,
    /// The region's water levels (rivers by whole chains, lakes by id):
    /// `None` when built without the cleaning.
    pub water: Option<ocw_worldgen::water::SolvedWater>,
}

fn source_code(s: BridgeSource) -> u8 {
    match s {
        BridgeSource::Tagged => 0,
        BridgeSource::Outline => 1,
        BridgeSource::Water => 2,
        BridgeSource::Gap => 3,
    }
}

fn source_of(c: u8) -> Result<BridgeSource, String> {
    Ok(match c {
        0 => BridgeSource::Tagged,
        1 => BridgeSource::Outline,
        2 => BridgeSource::Water,
        3 => BridgeSource::Gap,
        _ => return Err(format!("unknown bridge source {c}")),
    })
}

/// The file's bytes.
pub fn to_bytes(r: &SolvedRoads) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(MAGIC);
    let pkg = r.pkg.to_bytes();
    b.extend((pkg.len() as u64).to_le_bytes());
    b.extend(pkg);
    let edges = r.pkg.graph.as_ref().map_or(&[][..], |g| g.edges.as_slice());
    b.extend((edges.len() as u32).to_le_bytes());
    for e in edges {
        b.extend(e.width_m.to_le_bytes());
        b.extend((e.profile.len() as u32).to_le_bytes());
        for h in &e.profile {
            b.extend(h.to_le_bytes());
        }
    }
    b.extend((r.spans.len() as u32).to_le_bytes());
    for s in &r.spans {
        b.extend((s.edge as u32).to_le_bytes());
        b.extend(s.from_m.to_le_bytes());
        b.extend(s.to_m.to_le_bytes());
        b.push(source_code(s.source));
    }
    match &r.plan_vertices {
        Some(v) => {
            b.push(1);
            b.extend((v.len() as u32).to_le_bytes());
            b.extend(v.iter().map(|&x| u8::from(x)));
        }
        None => b.push(0),
    }
    let s = &r.stats;
    for n in [
        s.highway_ways,
        s.rideable_ways,
        s.raw_edges,
        s.components,
        s.edges,
        s.vertices,
        s.dead_end_edges,
        s.boundary_edges,
    ] {
        b.extend((n as u64).to_le_bytes());
    }
    b.extend(s.length_km.to_le_bytes());
    match &r.water {
        Some(w) => {
            b.push(1);
            b.extend(w.spacing.to_le_bytes());
            b.extend((w.rivers.len() as u32).to_le_bytes());
            for river in &w.rivers {
                b.extend(river.width_m.to_le_bytes());
                b.extend(river.osm_way.to_le_bytes());
                b.extend((river.points.len() as u32).to_le_bytes());
                for (p, l) in river.points.iter().zip(&river.levels) {
                    b.extend(p[0].to_le_bytes());
                    b.extend(p[1].to_le_bytes());
                    b.extend(l.to_le_bytes());
                }
            }
            b.extend((w.lakes.len() as u32).to_le_bytes());
            for (id, h) in &w.lakes {
                b.extend(id.to_le_bytes());
                b.push(u8::from(h.is_some()));
                b.extend(h.unwrap_or(0.0).to_le_bytes());
            }
        }
        None => b.push(0),
    }
    b
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.b.len());
        let end = end.ok_or("the roads file ends early")?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("4")))
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().expect("8")))
    }
    fn f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_le_bytes(self.take(8)?.try_into().expect("8")))
    }
}

/// Reads the file's bytes.
pub fn from_bytes(bytes: &[u8]) -> Result<SolvedRoads, String> {
    let mut r = Reader { b: bytes, at: 0 };
    if r.take(8)? != MAGIC {
        return Err("not a solved roads file (OCWROAD1)".into());
    }
    let n = r.u64()? as usize;
    let mut pkg = WorldPackage::from_bytes(r.take(n)?)?;
    let count = r.u32()? as usize;
    let mut exact = Vec::with_capacity(count);
    for _ in 0..count {
        let w = r.f64()?;
        let n = r.u32()? as usize;
        let p = (0..n)
            .map(|_| r.f64())
            .collect::<Result<Vec<f64>, String>>()?;
        exact.push((w, p));
    }
    if let Some(g) = pkg.graph.as_mut() {
        if g.edges.len() != count {
            return Err(format!(
                "{count} exact profiles for {} edges",
                g.edges.len()
            ));
        }
        let g = std::sync::Arc::make_mut(g);
        for (e, (w, p)) in g.edges.iter_mut().zip(exact) {
            if p.len() != e.profile.len() || (w as f32) != (e.width_m as f32) {
                return Err(format!("edge {}: exact profile does not fit", e.id.0));
            }
            e.width_m = w;
            e.profile = p;
        }
    }
    let spans = (0..r.u32()?)
        .map(|_| {
            Ok(Span {
                edge: r.u32()? as usize,
                from_m: r.f64()?,
                to_m: r.f64()?,
                source: source_of(r.u8()?)?,
            })
        })
        .collect::<Result<Vec<Span>, String>>()?;
    let plan_vertices = match r.u8()? {
        0 => None,
        _ => {
            let n = r.u32()? as usize;
            Some(r.take(n)?.iter().map(|&x| x != 0).collect())
        }
    };
    let mut n = [0usize; 8];
    for x in &mut n {
        *x = r.u64()? as usize;
    }
    let stats = BuildStats {
        highway_ways: n[0],
        rideable_ways: n[1],
        raw_edges: n[2],
        components: n[3],
        edges: n[4],
        vertices: n[5],
        dead_end_edges: n[6],
        boundary_edges: n[7],
        length_km: r.f64()?,
    };
    let water = match r.u8()? {
        0 => None,
        _ => {
            let spacing = r.f64()?;
            let rivers = (0..r.u32()?)
                .map(|_| {
                    let width_m = r.f64()?;
                    let osm_way = r.u64()? as i64;
                    let n = r.u32()? as usize;
                    let (mut points, mut levels) = (Vec::with_capacity(n), Vec::with_capacity(n));
                    for _ in 0..n {
                        points.push([r.f64()?, r.f64()?]);
                        levels.push(r.f64()?);
                    }
                    Ok(ocw_worldgen::water::RiverLevels {
                        points,
                        levels,
                        width_m,
                        osm_way,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            let lakes = (0..r.u32()?)
                .map(|_| {
                    let id = r.u64()? as i64;
                    let has = r.u8()? != 0;
                    let h = r.f64()?;
                    Ok((id, has.then_some(h)))
                })
                .collect::<Result<Vec<_>, String>>()?;
            Some(ocw_worldgen::water::SolvedWater {
                spacing,
                rivers,
                lakes,
            })
        }
    };
    if r.at != bytes.len() {
        return Err("trailing bytes after the roads file".into());
    }
    Ok(SolvedRoads {
        pkg,
        spans,
        plan_vertices,
        stats,
        water,
    })
}

pub fn write(r: &SolvedRoads, path: &Path) -> Result<usize, String> {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let b = to_bytes(r);
    std::fs::write(path, &b).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(b.len())
}

pub fn read(path: &Path) -> Result<SolvedRoads, String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    from_bytes(&b).map_err(|e| format!("{}: {e}", path.display()))
}

/// Only the roads file's package, as a package stores it (heights and
/// widths as f32, without the exact ones): the graph the pieces carry, for
/// `world-builder grid --roads` (pass 3).
pub fn read_package(path: &Path) -> Result<WorldPackage, String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut r = Reader { b: &b, at: 0 };
    if r.take(8)? != MAGIC {
        return Err(format!(
            "{}: not a solved roads file (OCWROAD1)",
            path.display()
        ));
    }
    let n = r.u64()? as usize;
    WorldPackage::from_bytes(r.take(n)?).map_err(|e| format!("{}: {e}", path.display()))
}

/// Whether tile `key` (in the frame of `proj`) is a piece's own: its
/// centre lies in `bbox` (south, west, north, east in degrees). Every
/// tile of a region belongs to exactly one piece of a partition of its
/// box along lines of latitude and longitude.
pub fn own_tile(
    proj: &ocw_world::geo::Projection,
    bbox: (f64, f64, f64, f64),
    key: ocw_world::package::TileKey,
    tile_m: f64,
) -> bool {
    let o = key.origin(tile_m);
    let (lat, lon) = proj.unproject([o[0] + tile_m / 2.0, o[1] + tile_m / 2.0]);
    let (s, w, n, e) = bbox;
    lat >= s && lat < n && lon >= w && lon < e
}

/// Whether tile `key` is in a piece: its own, or within `margin` tiles of
/// one of its own (the margin the ground stages of the own tiles read).
pub fn piece_tile(
    proj: &ocw_world::geo::Projection,
    bbox: (f64, f64, f64, f64),
    margin: i32,
    key: ocw_world::package::TileKey,
    tile_m: f64,
) -> bool {
    (-margin..=margin).any(|dz| {
        (-margin..=margin).any(|dx| {
            own_tile(
                proj,
                bbox,
                ocw_world::package::TileKey {
                    x: key.x + dx,
                    z: key.z + dz,
                },
                tile_m,
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};

    fn graph() -> RoadGraph {
        let edge = |id, a: u32, b: u32, pts: Vec<[f64; 2]>| Edge {
            id: EdgeId(id),
            from: VertexId(a),
            to: VertexId(b),
            points: pts,
            class: RoadClass::Secondary,
            name: Some("Testweg".into()),
            width_m: 6.123_456_789,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            oneway: Oneway::No,
            bike: Default::default(),
            boundary: false,
            osm_way: id as i64,
            profile: (0..21)
                .map(|i| 400.0 + 0.123_456_789 * f64::from(i))
                .collect(),
        };
        RoadGraph {
            vertices: vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0]],
            edges: vec![
                edge(1, 0, 1, vec![[0.0, 0.0], [100.0, 0.0]]),
                edge(2, 1, 2, vec![[100.0, 0.0], [100.0, 100.0]]),
            ],
            boundary_vertices: Default::default(),
        }
    }

    /// The file keeps the graph's heights and widths to the last bit (the
    /// package's f32 would move a piece's terrain against the whole
    /// region's), the spans, the plan's vertices and the statistics.
    #[test]
    fn roads_file_keeps_everything_exactly() {
        let g = graph();
        let mut pkg = ocw_worldgen::package::build_package(
            "roads",
            (47.1, 9.5),
            &g,
            |_, _| 0.0,
            1000.0,
            11,
            0,
        );
        pkg.tiles.clear();
        pkg.time_zone = Some("Europe/Vaduz".into());
        keep_package_wide(&mut pkg, &whole_traffic());
        let r = SolvedRoads {
            pkg,
            spans: vec![Span {
                edge: 1,
                from_m: 10.25,
                to_m: 61.0 / 3.0,
                source: BridgeSource::Gap,
            }],
            plan_vertices: Some(vec![true, false, true]),
            stats: BuildStats {
                edges: 2,
                length_km: 0.2,
                dead_end_edges: 1,
                ..Default::default()
            },
            water: Some(ocw_worldgen::water::SolvedWater {
                spacing: 10.0,
                rivers: vec![ocw_worldgen::water::RiverLevels {
                    points: vec![[1.0, 2.0], [11.0, 2.5]],
                    levels: vec![430.123_456_789, 430.1],
                    width_m: 25.5,
                    osm_way: -42,
                }],
                lakes: vec![(7, Some(455.5)), (-8, None)],
            }),
        };
        let back = from_bytes(&to_bytes(&r)).expect("read back");
        assert_eq!(back.pkg.graph.as_deref(), Some(&g));
        assert_eq!(
            back.pkg.graph.as_ref().map(|g| g.fingerprint()),
            Some(g.fingerprint())
        );
        assert_eq!(back.spans, r.spans);
        assert_eq!(back.plan_vertices, r.plan_vertices);
        assert_eq!(back.water, r.water);
        assert_eq!(back.stats.edges, 2);
        assert_eq!(back.stats.dead_end_edges, 1);
        assert_eq!(back.pkg.time_zone.as_deref(), Some("Europe/Vaduz"));
        assert!(back.pkg.tiles.is_empty());
        // The package-wide traffic and the aerodromes, without the edges'
        // rules and signals.
        let wide = PackageWide::of(&back.pkg).expect("traffic");
        assert_eq!(Some(wide.clone()), PackageWide::of(&whole_traffic()));
        assert_eq!(wide.bus_routes[0].stops, vec![1, 0]);
        let t = back.pkg.traffic.as_deref().expect("TRFC");
        assert!(t.edges.is_empty() && t.controls.is_empty());
        assert_eq!(t.country, ocw_world::traffic::Country::Ch);
        // Cut short or with something else after it: an error, no panic.
        let b = to_bytes(&r);
        assert!(from_bytes(&b[..b.len() - 3]).is_err());
        assert!(from_bytes(&[b.as_slice(), &[0]].concat()).is_err());
        assert!(from_bytes(b"OCWPKG02").is_err());
    }

    /// A piece copies the region's stops, lines, car parks and aerodromes
    /// unchanged (bytes of its sections too) and keeps its own edges'
    /// rules and signals.
    #[test]
    fn pieces_copy_the_package_wide_parts_unchanged() {
        let whole = whole_traffic();
        let mut roads = small_pkg();
        keep_package_wide(&mut roads, &whole);
        let roads = WorldPackage::from_bytes(&roads.to_bytes()).expect("read back");
        let wide = PackageWide::of(&roads).expect("traffic");
        // A piece saw only its own stop and a part of the line.
        let mut piece = small_pkg();
        let mut own = whole.traffic.as_deref().cloned().expect("TRFC");
        own.stops.truncate(1);
        own.bus_routes[0].stops = vec![0];
        own.bus_routes[0].legs.truncate(1);
        own.parking.clear();
        piece.traffic = Some(std::sync::Arc::new(own.clone()));
        piece.aero = None;
        copy_package_wide(&mut piece, &wide);
        let t = piece.traffic.as_deref().expect("TRFC");
        let w = whole.traffic.as_deref().expect("TRFC");
        assert_eq!(t.edges, own.edges, "the piece's own rules");
        assert_eq!(t.controls, own.controls);
        assert_eq!(
            (&t.stops, &t.bus_routes, &t.parking),
            (&w.stops, &w.bus_routes, &w.parking)
        );
        assert_eq!(piece.aero, whole.aero);
        // The joined package's sections are the whole package's, byte for
        // byte, whichever piece they come from.
        let mut whole_like = whole.clone();
        whole_like.traffic = Some(std::sync::Arc::new(ocw_world::traffic::TrafficData {
            edges: own.edges.clone(),
            controls: own.controls.clone(),
            ..w.clone()
        }));
        assert_eq!(piece.to_bytes(), whole_like.to_bytes());
        // A roads file without traffic: nothing to copy.
        assert!(PackageWide::of(&small_pkg()).is_none());
    }

    fn small_pkg() -> WorldPackage {
        let mut p = ocw_worldgen::package::build_package(
            "roads",
            (47.1, 9.5),
            &graph(),
            |_, _| 0.0,
            1000.0,
            11,
            0,
        );
        p.tiles.clear();
        p
    }

    /// A region's traffic: two stops, a line through both (in the other
    /// order), a car park, an edge rule and an aerodrome.
    fn whole_traffic() -> WorldPackage {
        use ocw_world::traffic::*;
        let mut p = small_pkg();
        let mut t = TrafficData {
            country: Country::Ch,
            ..Default::default()
        };
        t.edges.insert(
            EdgeId(1),
            EdgeRules::implied(RoadClass::Secondary, Country::Ch, true),
        );
        let stop = |n: i64, x: f32| BusStop {
            osm_node: n,
            pos: [x, 5.0],
            name: format!("Halt {n}"),
            edge: Some(EdgeId(1)),
            along_m: x,
            side: Side::Right,
        };
        t.stops = vec![stop(11, 10.0), stop(12, 90.0)];
        t.bus_routes = vec![BusRoute {
            osm_relation: 7,
            reference: "12".into(),
            name: "Vaduz – Schaan".into(),
            legs: vec![(EdgeId(2), false), (EdgeId(1), false)],
            stops: vec![1, 0],
        }];
        t.parking = vec![ParkingArea {
            osm_id: -5,
            pos: [50.0, 20.0],
            capacity: 40,
            estimated: true,
            public: true,
            kind: ParkingKind::Surface,
            edge: Some(EdgeId(2)),
            along_m: 3.0,
        }];
        p.traffic = Some(std::sync::Arc::new(t));
        p.aero = Some(ocw_world::aero::Aero {
            aerodromes: vec![ocw_world::aero::Aerodrome {
                osm_id: 99,
                name: "Testfeld".into(),
                icao: String::new(),
                iata: String::new(),
                kind: ocw_world::aero::AerodromeKind::Regional,
                lat_lon: (47.123_456_789, 9.512_345_678),
                pos: [120.5, -30.25],
                ele_m: Some(455.0),
                outside: false,
            }],
            ..Default::default()
        });
        p
    }

    /// The pieces of a partition own every tile exactly once; a piece
    /// takes its own tiles and a ring of `margin` around them.
    #[test]
    fn pieces_own_each_tile_once() {
        let proj = ocw_world::geo::Projection::Utm(ocw_world::geo::UtmFrame::around(47.15, 9.55));
        let (s, w, n, e) = (47.05, 9.47, 47.27, 9.64);
        let cut = 47.15;
        let parts = [(s, w, cut, e), (cut, w, n, e)];
        let mut seen = 0;
        for z in -14..14 {
            for x in -8..8 {
                let key = ocw_world::package::TileKey { x, z };
                let owners = parts
                    .iter()
                    .filter(|b| own_tile(&proj, **b, key, 1000.0))
                    .count();
                assert!(owners <= 1, "{key:?}");
                if own_tile(&proj, (s, w, n, e), key, 1000.0) {
                    assert_eq!(owners, 1, "{key:?}");
                    seen += 1;
                }
                // Own tiles are in their piece; the margin ring only.
                for b in parts {
                    if own_tile(&proj, b, key, 1000.0) {
                        assert!(piece_tile(&proj, b, 1, key, 1000.0));
                    }
                }
            }
        }
        assert!(seen > 100, "{seen}");
        // A tile 2 km south of the northern piece: not in it with a 1 km
        // margin.
        let north = parts[1];
        let edge_tile = (-14..14)
            .map(|z| ocw_world::package::TileKey { x: 0, z })
            .filter(|k| own_tile(&proj, north, *k, 1000.0))
            .max_by_key(|k| k.z)
            .expect("a tile of the northern piece");
        let below = |d| ocw_world::package::TileKey {
            x: 0,
            z: edge_tile.z + d,
        };
        assert!(piece_tile(&proj, north, 1, below(1), 1000.0));
        assert!(!piece_tile(&proj, north, 1, below(2), 1000.0));
    }
}
