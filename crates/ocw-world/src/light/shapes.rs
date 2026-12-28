//! The things of one streamed tile the light meets, from the sources the
//! renderer draws them from: the terrain, the land use's colours of the
//! day, the road strips, the houses with their looks, the plants of the
//! day, the bridges, the tunnels and the water. Prepared once per tile
//! ([`TileShapes::of`]), then made into far and near columns
//! ([`super::raster`]).
//!
//! Left out (too thin or too low for the light): fences, railings, trunks,
//! vines, field stands, street furniture.

use std::sync::Arc;

use ocw_sky::season::SeasonDay;

use super::weather::bytes;
use crate::bridges::{Bridge, BridgePiece, BridgeStructure, DECK_TOP_BELOW_M, KERB_M};
use crate::buildings::{Building, RoofShape};
use crate::flora::{Habit, Species};
use crate::graph::{Edge, RoadGraph};
use crate::junction::ledge::{TileLedge, tile_ledges};
use crate::landuse::LandClass;
use crate::looks::bridge_look;
use crate::looks::colour::{linear, mix3};
use crate::looks::ground_map::{GroundColours, SatelliteMap};
use crate::looks::house_style::{HouseLook, HouseSpec, house_specs};
use crate::looks::plants::{
    CrownForm, broadleaf_shape, cone_shape, crown_colour, crown_form, plant_look, twig,
};
use crate::looks::surfaces;
use crate::looks::wall_look::{self, Stand, WallLooks};
use crate::package::{TileKey, WorldPackage};
use crate::passages::{AxisPoint, LowerWays, Passage, SIDE_M, deck_m};
use crate::tunnels::{self, SectionKind, TunnelSections};

/// The colours of the day the renderer draws a tile with
/// (`ocw_render::package::TileLook::light` gives them).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LightLook {
    /// Colour per land class (sRGB), by class code; `None`: the plain
    /// colours without materials.
    pub palette: Option<Vec<[f32; 3]>>,
    /// Road colour per surface (linear); `None`: by category.
    pub road_colours: Option<Vec<[f32; 3]>>,
    /// Blend of the package's seasonal satellite maps (the far colours).
    pub season_weights: Vec<(usize, f32)>,
    pub house: HouseLook,
    pub season: Option<Arc<SeasonDay>>,
    /// The ground near the roads has the orthophoto's colours
    /// (`display.orthophoto`).
    pub photo: bool,
}

/// A straight piece of a road or stream on the ground: from `a` to `b` (x,
/// height, z), `half` wide to each side, less what a wall beside it takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Strip {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub half: f32,
    /// What a wall beside the road takes of its [left, right] at `a` and `b`
    /// (m; [`crate::junction::ledge`]).
    pub cut: [[f32; 2]; 2],
    pub colour: [u8; 3],
    pub water: bool,
}

/// A house, or a part of one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct House {
    pub outline: Vec<[f32; 2]>,
    pub holes: Vec<Vec<[f32; 2]>>,
    /// Foot of the walls where the house does not stand on the ground.
    pub lo: Option<f32>,
    pub eave: f32,
    pub rise: f32,
    /// From the eaves to the ridge (m, level).
    pub inset: f32,
    /// The ridge's direction of a gabled roof (its slopes go down to the
    /// sides only).
    pub ridge: Option<[f32; 2]>,
    pub wall: [u8; 3],
    pub roof: [u8; 3],
}

/// A piece of something long with a flat top: a bridge's deck, a roof on
/// posts, a tunnel. Its cross-section is `half` wide to each side of a – b.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Span {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub half: f32,
    /// Bottom below the axis at both ends; `None`: solid to the ground.
    pub down: Option<[f32; 2]>,
    /// How the piece is shaped.
    pub form: Form,
    pub side: [u8; 3],
    pub top: [u8; 3],
    pub under: [u8; 3],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Form {
    /// A deck; in the middle (this far to each side) a road of this colour.
    Deck { road: f32, colour: [u8; 3] },
    /// A wall or block over its whole width.
    Plain,
    /// The void of a tube with walls and a vault or a flat ceiling this
    /// high; `lining`: its shell where it stands out of the ground.
    Tube {
        ceiling: Ceiling,
        /// The shell's walls left and right (a gallery has one).
        walls: [bool; 2],
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Ceiling {
    Vault,
    Flat(f32),
    /// Open to the sky (a cutting).
    None,
}

/// A plant's crown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Crown {
    pub x: f32,
    pub z: f32,
    /// Lowest and highest point (absolute).
    pub lo: f32,
    pub hi: f32,
    pub r: f32,
    /// Optical depth per metre.
    pub density: f32,
    pub cone: bool,
    pub colour: [u8; 3],
}

/// The things of one tile (x and z in metres from its corner).
#[derive(Debug, Clone, PartialEq)]
pub struct TileShapes {
    pub key: TileKey,
    pub(crate) size: f32,
    /// Terrain vertices per side, their heights.
    pub(crate) n: usize,
    pub(crate) heights: Vec<f32>,
    /// Land-use cells per side; colours near and far (`None`: as near).
    pub(crate) cells: usize,
    pub(crate) near: Vec<[u8; 3]>,
    pub(crate) far: Option<Vec<[u8; 3]>>,
    /// Water level per land-use cell (NaN: no water); empty without water.
    pub(crate) water: Vec<f32>,
    pub(crate) detail: Option<std::sync::Arc<crate::water_detail::WaterTile>>,
    pub(crate) strips: Vec<Strip>,
    pub(crate) houses: Vec<House>,
    pub(crate) spans: Vec<Span>,
    pub(crate) crowns: Vec<Crown>,
}

/// The walls beside a way under a road (m; a near cell's side).
const WALL_M: f64 = 1.0;

/// The pieces of [`ShapesJob`]: rows of land-use cells, buildings, plants.
const ROWS: usize = 16;
const HOUSES: usize = 64;
const PLANTS: usize = 256;

/// [`TileShapes::of`] in pieces, for an app without threads: a piece per
/// frame.
pub struct ShapesJob {
    s: TileShapes,
    stage: u8,
    /// Where in the stage.
    at: usize,
    satellite: Option<SatelliteMap>,
    /// The places of the tree grid.
    sites: Vec<(crate::trees::TreeSite, Option<LandClass>)>,
    photo: Option<crate::ortho::PhotoSums>,
}

impl ShapesJob {
    /// `None`: the tile is not there.
    pub fn new(pkg: &WorldPackage, key: TileKey) -> Option<Self> {
        Some(Self {
            s: TileShapes::empty(pkg, key)?,
            stage: 0,
            at: 0,
            satellite: None,
            sites: Vec::new(),
            photo: None,
        })
    }

    /// Goes on by a piece, with the same package, graph and look each time;
    /// true: done.
    pub fn step(
        &mut self,
        pkg: &WorldPackage,
        graph: Option<&RoadGraph>,
        look: &LightLook,
    ) -> bool {
        let s = &mut self.s;
        let o = s.key.origin(f64::from(pkg.tile_size_m));
        match self.stage {
            0 => {
                if s.colours(pkg, look, None, self.at) {
                    self.at += ROWS;
                    return false;
                }
            }
            1 => self.satellite = SatelliteMap::of_tile(pkg, s.key, &look.season_weights),
            2 => {
                if self.satellite.is_some()
                    && s.colours(pkg, look, self.satellite.as_ref(), self.at)
                {
                    self.at += ROWS;
                    return false;
                }
                self.satellite = None;
            }
            // A chunk of the photo at a time.
            3 => {
                let photo = pkg.look.ortho.as_ref().filter(|_| look.photo);
                let cells = s.cells;
                let sums = self
                    .photo
                    .get_or_insert_with(|| crate::ortho::PhotoSums::new(cells));
                match photo.and_then(|o| sums.step(o, s.key, s.size)) {
                    Some(Ok(true)) => return false,
                    Some(Ok(false)) => {
                        let cells = sums.cells();
                        s.photo(&cells);
                    }
                    // Without a photo, or with a broken one: the plain
                    // colours.
                    Some(Err(_)) | None => {}
                }
                self.photo = None;
            }
            4 => s.water(pkg),
            5 => s.roads(pkg, graph, look, o),
            6 => {
                if s.buildings(pkg, look, o, self.at) {
                    self.at += HOUSES;
                    return false;
                }
            }
            7 => {
                let key = s.key;
                let near = crate::bridges::bridges_near(pkg, key);
                let (ways, passages) = graph.map_or_else(Default::default, |g| {
                    crate::passages::tile_passages(
                        g,
                        pkg.look.tunnels.as_ref(),
                        crate::passages::Stretches::All,
                        key,
                        f64::from(s.size),
                    )
                });
                for b in pkg.bridges.iter().filter_map(|b| b.get(&key)).flatten() {
                    // As drawn: no pier or abutment in a way under it.
                    let own = |e: u32| graph.is_some_and(|g| g.edges[e as usize].id == b.edge);
                    let off = crate::bridge_clip::off_the_ways(b, &ways, &own);
                    s.bridge(off.as_ref().unwrap_or(b), &near, look, o);
                }
                if let Some(g) = graph {
                    s.tunnels(pkg, g, look, o);
                    let walls = WallLooks::of_tile(pkg, key, &near);
                    s.passages(g, (&ways, &passages), &near, &walls, look, o);
                }
            }
            8 => {
                if let Some(tile) = pkg.tiles.get(&s.key) {
                    self.sites = crate::trees::classed_tree_sites(pkg, tile);
                }
            }
            9 => {
                if s.plants(pkg, look, o, &self.sites, self.at) {
                    self.at += PLANTS;
                    return false;
                }
                self.sites = Vec::new();
            }
            _ => return true,
        }
        self.stage += 1;
        self.at = 0;
        self.stage > 9
    }

    /// The things, once [`ShapesJob::step`] said so.
    pub fn done(self) -> TileShapes {
        let mut s = self.s;
        s.spans.shrink_to_fit();
        s.strips.shrink_to_fit();
        s.houses.shrink_to_fit();
        s.crowns.shrink_to_fit();
        s
    }

    /// The piece that is next, for a log.
    pub fn stage(&self) -> u8 {
        self.stage
    }
}

/// Farthest anything of a tile reaches over its border (m): the neighbours
/// a square needs.
pub const REACH_M: f32 = 60.0;

/// Optical depth of a plant's crown in full leaf, from above, as the mean
/// over its footprint: leaf area index times 0.5 for leaves turned any way
/// (beech and spruce let some 3 % of the light through, pine and larch a
/// quarter; the bare twigs as the drawn crowns, `TWIG_OPACITY`).
pub fn crown_depth(sp: Species) -> f32 {
    use Species::*;
    match sp {
        NorwaySpruce | SilverFir | DouglasFir => 3.5,
        Beech | Chestnut | Laurel => 3.2,
        SycamoreMaple | Lime | Oak | Unknown => 2.6,
        ScotsPine | CanaryPine | Larch | Birch | Eucalyptus | Willow | Ash => 1.5,
        DatePalm | SlenderPalm | Banana => 1.0,
        _ => 2.0,
    }
}

impl TileShapes {
    /// The things of tile `key` of `pkg` (a streamed tile with its block's
    /// tunnels; `graph`: the roads the tunnels belong to) in `look`.
    /// `None`: the tile is not there.
    pub fn of(
        pkg: &WorldPackage,
        key: TileKey,
        graph: Option<&RoadGraph>,
        look: &LightLook,
    ) -> Option<Self> {
        let mut job = ShapesJob::new(pkg, key)?;
        while !job.step(pkg, graph, look) {}
        Some(job.done())
    }

    fn empty(pkg: &WorldPackage, key: TileKey) -> Option<Self> {
        let tile = pkg.tiles.get(&key)?;
        Some(Self {
            key,
            size: pkg.tile_size_m,
            n: pkg.samples as usize,
            heights: tile.heights.clone(),
            cells: 1,
            near: vec![[105, 120, 80]],
            far: None,
            water: Vec::new(),
            detail: crate::water_detail::WaterTile::of(pkg, key)
                .and_then(|_| pkg.look.water_detail.get(&key).cloned()),
            strips: Vec::new(),
            houses: Vec::new(),
            spans: Vec::new(),
            crowns: Vec::new(),
        })
    }

    /// Bytes in memory.
    pub fn bytes(&self) -> usize {
        let houses: usize = self
            .houses
            .iter()
            .map(|h| (h.outline.len() + h.holes.iter().map(Vec::len).sum::<usize>()) * 8)
            .sum();
        std::mem::size_of::<Self>()
            + self.heights.capacity() * 4
            + self.near.capacity() * 3
            + self.far.as_ref().map_or(0, |f| f.capacity() * 3)
            + self.water.capacity() * 4
            + self
                .detail
                .as_ref()
                .map_or(0, |d| d.resident_bytes() as usize)
            + self.strips.capacity() * std::mem::size_of::<Strip>()
            + self.houses.capacity() * std::mem::size_of::<House>()
            + houses
            + self.spans.capacity() * std::mem::size_of::<Span>()
            + self.crowns.capacity() * std::mem::size_of::<Crown>()
    }

    /// What the tile has: strips, houses, spans, crowns.
    pub fn counts(&self) -> [usize; 4] {
        [
            self.strips.len(),
            self.houses.len(),
            self.spans.len(),
            self.crowns.len(),
        ]
    }

    /// The drawn terrain's height at (x, z) from the tile's corner
    /// ([`WorldPackage::surface_height`]).
    pub fn height(&self, x: f32, z: f32) -> f32 {
        if let Some(s) = self.detail.as_ref().and_then(|d| d.sample(self.n, x, z)) {
            return s.bed;
        }
        let last = (self.n - 1) as f32;
        let s = self.size / last;
        let (fx, fz) = ((x / s).clamp(0.0, last), (z / s).clamp(0.0, last));
        let (i, k) = ((fx as usize).min(self.n - 2), (fz as usize).min(self.n - 2));
        let (a, b) = (fx - i as f32, fz - k as f32);
        let h = |i: usize, k: usize| self.heights[k * self.n + i];
        let (h10, h01) = (h(i + 1, k), h(i, k + 1));
        if a + b <= 1.0 {
            let h00 = h(i, k);
            h00 + a * (h10 - h00) + b * (h01 - h00)
        } else {
            let h11 = h(i + 1, k + 1);
            h11 + (1.0 - a) * (h01 - h11) + (1.0 - b) * (h10 - h11)
        }
    }

    /// Some rows of the ground's colours without the photo, from cell row
    /// `from` on: near, or far (from the satellite maps, if there are any).
    /// Whether there are more.
    fn colours(
        &mut self,
        pkg: &WorldPackage,
        look: &LightLook,
        satellite: Option<&SatelliteMap>,
        from: usize,
    ) -> bool {
        let (Some(tile), Some((lu, cells))) = (
            pkg.tiles.get(&self.key),
            crate::trees::tile_landuse(pkg, self.key),
        ) else {
            return false;
        };
        let n = cells as usize;
        self.cells = n;
        let out = match satellite {
            Some(_) => self.far.get_or_insert_default(),
            None => &mut self.near,
        };
        if from == 0 {
            out.clear();
            out.reserve_exact(n * n);
        }
        let palette = look.palette.as_deref();
        let season = look.season.as_deref();
        let mut g =
            GroundColours::new(pkg, tile, lu, cells, palette, satellite, season).without_canopy();
        let to = (from + ROWS).min(n);
        out.extend(
            (from * n..to * n)
                .map(|i| g.cell(i % n, i / n).0)
                .map(|c| c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)),
        );
        to < n
    }

    /// The photo's colours over the ground's.
    fn photo(&mut self, photo: &[crate::ortho::PhotoCell]) {
        for ground in [Some(&mut self.near), self.far.as_mut()]
            .into_iter()
            .flatten()
        {
            for (c, (rgb, w)) in ground.iter_mut().zip(photo) {
                if *w > 0.0 {
                    *c = bytes(mix3(super::weather::linear(*c), *rgb, *w));
                }
            }
        }
    }

    /// The water levels.
    fn water(&mut self, pkg: &WorldPackage) {
        let Some((lu, cells)) = crate::trees::tile_landuse(pkg, self.key) else {
            return;
        };
        let n = cells as usize;
        if lu.water.is_empty() {
            return;
        }
        // A cell is under water where its class says so and a vertex near
        // it has a level.
        let mut level = vec![f32::NAN; self.n * self.n];
        for &(i, l) in &lu.water {
            if let Some(v) = level.get_mut(i as usize) {
                *v = l;
            }
        }
        let per = (self.n - 1) as f32 / n as f32;
        let mut water = vec![f32::NAN; n * n];
        let mut any = false;
        for (at, w) in water.iter_mut().enumerate() {
            if lu.classes[at] != LandClass::Water {
                continue;
            }
            let v = |c: usize| (((c as f32 + 0.5) * per) as usize).min(self.n - 2);
            let (i, k) = (v(at % n), v(at / n));
            let l = [(0, 0), (1, 0), (0, 1), (1, 1)]
                .iter()
                .map(|(a, b)| level[(k + b) * self.n + i + a])
                .fold(f32::NAN, f32::max);
            if l.is_finite() {
                *w = l;
                any = true;
            }
        }
        if any {
            self.water = water;
        }
    }

    fn roads(
        &mut self,
        pkg: &WorldPackage,
        graph: Option<&RoadGraph>,
        look: &LightLook,
        o: [f64; 2],
    ) {
        let own = pkg.tiles.get(&self.key).map_or(&[][..], |t| &t.roads);
        let tunnels = match (graph, pkg.look.tunnels.as_ref()) {
            (Some(g), Some(t)) => {
                tunnels::surface_strips(g, t, self.key, f64::from(self.size), own)
            }
            _ => Vec::new(),
        };
        let ledges: Vec<(TileLedge, OnEdge)> = graph.map_or_else(Vec::new, |g| {
            tile_ledges(g, self.key, f64::from(self.size))
                .into_iter()
                .map(|l| {
                    let on = OnEdge::new(&g.edges[l.edge]);
                    (l, on)
                })
                .collect()
        });
        if let Some(g) = graph {
            let near = crate::bridges::bridges_near(pkg, self.key);
            let walls = WallLooks::of_tile(pkg, self.key, &near);
            for (l, _) in &ledges {
                self.ledge(g, l, &walls, look, o);
            }
        }
        for r in own.iter().chain(&tunnels) {
            let colour = road_colour(look, r.class, r.surface);
            for w in r.points.windows(2) {
                let cut = ledges
                    .iter()
                    .find_map(|(l, on)| on.cut(l, r.width_m, w[0], w[1]))
                    .unwrap_or_default();
                self.strips.push(Strip {
                    a: local(w[0], o),
                    b: local(w[1], o),
                    half: r.width_m / 2.0,
                    cut,
                    colour,
                    water: false,
                });
            }
        }
        // The rivers' and streams' ribbons.
        let water = bytes3(surfaces::water_colour());
        let lines = pkg.look.water_lines.as_ref();
        for (i, l) in lines
            .and_then(|w| w.tiles.get(&self.key))
            .into_iter()
            .flatten()
            .enumerate()
        {
            for (j, w) in l.points.windows(2).enumerate() {
                if self
                    .detail
                    .as_ref()
                    .is_some_and(|d| d.replaced.contains(&[i as u32, j as u32]))
                {
                    continue;
                }
                self.strips.push(Strip {
                    a: local([w[0][0], w[0][1], w[0][2]], o),
                    b: local([w[1][0], w[1][1], w[1][2]], o),
                    half: (w[0][3] + w[1][3]) / 4.0,
                    cut: [[0.0; 2]; 2],
                    colour: water,
                    water: true,
                });
            }
        }
    }

    /// The walls between the road of `l` and the higher ones beside it (spec
    /// 4.8.6 *Rule: the wall stands beside the lower road*).
    fn ledge(
        &mut self,
        g: &RoadGraph,
        l: &TileLedge,
        walls: &WallLooks,
        look: &LightLook,
        o: [f64; 2],
    ) {
        let e = &g.edges[l.edge];
        let half = e.width_m / 2.0;
        let cum = crate::junction::cumulative(&e.points);
        let len = cum.last().copied().unwrap_or(0.0);
        let step = len / (l.needs.len().max(2) - 1) as f64;
        // The highest road on each side that room is made for.
        let up = |i: usize, side: usize| {
            l.needs[i]
                .iter()
                .filter(|n| n.side == side && n.given_m > 0.0 && !n.no_room())
                .filter(|n| n.up_m > 0.0)
                .max_by(|a, b| a.up_m.total_cmp(&b.up_m))
        };
        for (i, side) in (1..l.needs.len()).flat_map(|i| [(i, 0), (i, 1)]) {
            let (Some(p), Some(q)) = (up(i - 1, side), up(i, side)) else {
                continue;
            };
            let out = [-1.0, 1.0][side];
            let at = |i: usize, up: f64| {
                let s = step * i as f64;
                let (c, d) = crate::junction::frame_at(&e.points, &cum, s);
                let off = out * (half - l.cuts.at(s)[side] + WALL_M / 2.0);
                let y = crate::junction::height(e, s) + up;
                [(c[0] - d[1] * off), y, (c[1] + d[0] * off)]
            };
            let (a, b) = (at(i - 1, p.up_m), at(i, q.up_m));
            let mid = [(a[0] + b[0]) / 2.0, (a[2] + b[2]) / 2.0];
            if TileKey::containing(mid, f64::from(self.size)) != self.key {
                continue;
            }
            // Of what the drawn wall is built.
            let wall = [mid[0], (a[1] + b[1]) / 2.0, mid[1]].map(|v| v as f32);
            let wall = bytes(walls.at(wall, Stand::Road).colour);
            let class = g.edges[q.other as usize].class;
            let surface = crate::road_surface::RoadSurface::of_class(class);
            self.spans.push(Span {
                a: local(a.map(|v| v as f32), o),
                b: local(b.map(|v| v as f32), o),
                half: (WALL_M / 2.0) as f32,
                down: Some([p.up_m as f32, q.up_m as f32]),
                form: Form::Plain,
                side: wall,
                top: road_colour(look, class, surface),
                under: wall,
            });
        }
    }

    /// Some buildings from the `from`-th on; whether there are more.
    fn buildings(
        &mut self,
        pkg: &WorldPackage,
        look: &LightLook,
        o: [f64; 2],
        from: usize,
    ) -> bool {
        let Some(list) = pkg.buildings.as_ref().and_then(|b| b.get(&self.key)) else {
            return false;
        };
        let none = Vec::new();
        let roofs = pkg
            .look
            .roofs
            .as_ref()
            .and_then(|r| r.get(&self.key))
            .unwrap_or(&none);
        let to = (from + HOUSES).min(list.len());
        let more = to < list.len();
        let list = &list[from..to];
        let roofs = roofs.get(from..).unwrap_or_default();
        let specs = house_specs(pkg, list, roofs, &look.house);
        for (i, b) in list.iter().enumerate() {
            if !(b.parts.cover && !b.parts.is_empty()) {
                self.house(b, &specs.specs[i], o);
            }
            for (p, s) in b.parts.list.iter().zip(&specs.parts[i]) {
                self.house(p, s, o);
            }
        }
        more
    }

    fn house(&mut self, b: &Building, s: &HouseSpec, o: [f64; 2]) {
        let ring = |r: &Vec<[f32; 2]>| -> Vec<[f32; 2]> {
            r.iter()
                .map(|p| {
                    [
                        (f64::from(p[0]) - o[0]) as f32,
                        (f64::from(p[1]) - o[1]) as f32,
                    ]
                })
                .collect()
        };
        let outline = ring(&b.outline);
        if outline.len() < 3 {
            return;
        }
        let area = crate::looks::house_style::outline_area(&outline);
        let around: f32 = sides(&outline).map(|(a, b)| dist(a, b)).sum();
        // A square's middle is at area × 2 / outline; a gabled roof's ridge
        // half the short side from the eaves.
        let mut inset = (2.0 * area / around.max(1.0)).max(0.5);
        let mut ridge = None;
        if s.shape == RoofShape::Gabled && outline.len() == 4 {
            let (a, c) = (dist(outline[0], outline[1]), dist(outline[1], outline[2]));
            let (p, q, short) = if a >= c {
                (outline[0], outline[1], c)
            } else {
                (outline[1], outline[2], a)
            };
            let l = dist(p, q).max(1e-3);
            ridge = Some([(q[0] - p[0]) / l, (q[1] - p[1]) / l]);
            inset = (short / 2.0).max(0.5);
        }
        self.houses.push(House {
            holes: b.holes.iter().map(ring).collect(),
            lo: (s.canopy || b.tags.min_height_m.is_some_and(|h| h > 0.0)).then_some(s.wall_bottom),
            eave: s.eave_y,
            rise: s.roof_h.max(0.0),
            inset,
            ridge,
            // The windows' share of a wall is glass in its frame; from
            // outside it is about as bright as the wall's shaded half, and
            // the light keeps the wall's colour.
            wall: bytes(s.upper.colour),
            roof: bytes(s.roof.colour),
            outline,
        });
    }

    fn bridge(&mut self, b: &Bridge, near: &[&Bridge], look: &LightLook, o: [f64; 2]) {
        if b.points.len() < 2 {
            return;
        }
        // The colours the renderer draws its pieces in.
        let material = bridge_look::drawn_material(b, bridge_look::STONE_ON_SMALL_BRIDGES);
        let paint = bridge_look::paint(bridge_look::paint_seed(b, near));
        let part = |p: BridgePiece| {
            let [r, g, b] = bridge_look::colour(p, material, paint);
            bytes3([r, g, b, 1.0])
        };
        let half = b.width_m / 2.0 + KERB_M;
        // The strips on it are the road; without one near, asphalt.
        let mid = local(b.points[b.points.len() / 2], o);
        let road = self
            .strips
            .iter()
            .filter(|s| !s.water)
            .map(|s| (s.across(mid[0], mid[2]), s))
            .filter(|((d, _, y), s)| *d < s.half && (y - mid[1]).abs() < 1.5)
            .min_by(|a, b| a.0.0.total_cmp(&b.0.0))
            .map_or_else(
                || {
                    road_colour(
                        look,
                        crate::graph::RoadClass::Residential,
                        crate::road_surface::RoadSurface::Asphalt,
                    )
                },
                |(_, s)| s.colour,
            );
        let deck = Form::Deck {
            road: b.width_m / 2.0,
            colour: road,
        };
        let mut along = 0.0;
        for w in b.points.windows(2) {
            let len = (w[1][0] - w[0][0]).hypot(w[1][2] - w[0][2]);
            // In pieces under an arch, whose underside is curved.
            let pieces = if b.arches.is_empty() {
                1
            } else {
                (len / 1.5).ceil().max(1.0) as usize
            };
            for k in 0..pieces {
                let at = |f: f32| -> ([f32; 3], f32) {
                    let p: [f32; 3] = std::array::from_fn(|j| w[0][j] + (w[1][j] - w[0][j]) * f);
                    let s = along + len * f;
                    // Down to the arch where there is one.
                    let down = b
                        .arches
                        .iter()
                        .filter(|a| s >= a.from_m && s <= a.to_m && a.to_m > a.from_m)
                        .map(|a| p[1] - a.underside_y((s - a.from_m) / (a.to_m - a.from_m)))
                        .fold(b.deck_m, f32::max);
                    (p, down + DECK_TOP_BELOW_M)
                };
                let (p, d0) = at(k as f32 / pieces as f32);
                let (q, d1) = at((k + 1) as f32 / pieces as f32);
                self.spans.push(Span {
                    a: local(p, o),
                    b: local(q, o),
                    half,
                    down: Some([d0, d1]),
                    form: deck,
                    side: part(BridgePiece::DeckSide),
                    top: part(BridgePiece::DeckTop),
                    under: part(if b.arches.is_empty() {
                        BridgePiece::Underside
                    } else {
                        BridgePiece::ArchUnderside
                    }),
                });
            }
            along += len;
        }
        // What carries it: blocks up to the deck.
        let mut block = |s: f32, l: [f32; 2], half: f32, p: BridgePiece| {
            let (c, d) = b.at(s);
            let end = |l: f32| local([c[0] + d[0] * l, c[1] - 0.05, c[2] + d[1] * l], o);
            self.spans.push(Span {
                a: end(l[0]),
                b: end(l[1]),
                half,
                down: None,
                form: Form::Plain,
                side: part(p),
                top: part(p),
                under: part(p),
            });
        };
        for (k, (s, l)) in [(0.0, [-1.0, 1.2]), (along, [-1.2, 1.0])]
            .into_iter()
            .enumerate()
        {
            // (Left out: its foot lies over the deck.)
            if b.abutment_foot_y[k] < b.at(s).0[1] {
                block(s, l, half + 0.3, BridgePiece::Abutment);
            }
        }
        for p in &b.piers {
            block(
                p.along_m,
                [-0.7, 0.7],
                (half * 0.75).max(1.0),
                BridgePiece::Pier,
            );
        }
        if b.structure == BridgeStructure::Covered {
            // Its board walls and the roof over them.
            let roof = |p: [f32; 3], up: f32| [p[0], p[1] + up, p[2]];
            let wall = crate::bridges::COVERED_WALL_M;
            for w in b.points.windows(2) {
                let (p, q) = (local(w[0], o), local(w[1], o));
                self.spans.push(Span {
                    a: roof(p, wall + 1.4),
                    b: roof(q, wall + 1.4),
                    half: half + 0.4,
                    down: Some([1.4; 2]),
                    form: Form::Plain,
                    side: part(BridgePiece::Roof),
                    top: part(BridgePiece::Roof),
                    under: part(BridgePiece::Roof),
                });
                let l = dist([p[0], p[2]], [q[0], q[2]]).max(1e-3);
                let right = [-(q[2] - p[2]) / l, (q[0] - p[0]) / l];
                for s in [-1.0, 1.0] {
                    let off = |p: [f32; 3]| {
                        let m = s * (half - 0.3);
                        [p[0] + right[0] * m, p[1] + wall, p[2] + right[1] * m]
                    };
                    self.spans.push(Span {
                        a: off(p),
                        b: off(q),
                        half: 0.5,
                        down: Some([wall; 2]),
                        form: Form::Plain,
                        side: part(BridgePiece::Boards),
                        top: part(BridgePiece::Boards),
                        under: part(BridgePiece::Boards),
                    });
                }
            }
        }
    }

    fn tunnels(&mut self, pkg: &WorldPackage, graph: &RoadGraph, look: &LightLook, o: [f64; 2]) {
        let size = f64::from(self.size);
        let ground = |x: f64, z: f64| pkg.surface_height(x, z);
        for e in graph.edges.iter().filter(|e| e.tunnel) {
            let near =
                |p: &[f64; 2]| (0..2).all(|j| p[j] > o[j] - 20.0 && p[j] < o[j] + size + 20.0);
            if !e.points.iter().any(near) {
                continue;
            }
            let samples = tunnels::probe(e, &ground);
            let secs = TunnelSections::sections_of(pkg.look.tunnels.as_ref(), e, &samples);
            let road = road_colour(
                look,
                e.class,
                crate::road_surface::RoadSurface::of_class(e.class),
            );
            for w in samples.windows(2) {
                // The piece belongs to the tile its middle is in.
                let mid = [(w[0].p[0] + w[1].p[0]) / 2.0, (w[0].p[1] + w[1].p[1]) / 2.0];
                if TileKey::containing(mid, size) != self.key || w[1].s - w[0].s > 3.0 {
                    continue;
                }
                let s = (w[0].s + w[1].s) / 2.0;
                let kind = secs
                    .iter()
                    .find(|c| s >= c.from && s <= c.to)
                    .map_or(SectionKind::Open, |c| c.kind);
                // The painted band up to 1.6 m of some 4 m of wall.
                let bored = 0.4 * surfaces::TUNNEL_BAND + 0.6 * surfaces::TUNNEL_CONCRETE;
                let (ceiling, walls, wall, under) = match kind {
                    SectionKind::Bored => {
                        // The soot over the lanes.
                        let v = surfaces::TUNNEL_CONCRETE * 0.6;
                        (Ceiling::Vault, [true; 2], bored, v)
                    }
                    SectionKind::Box => (
                        Ceiling::Flat(tunnels::BOX_ROOF_M as f32),
                        [true; 2],
                        bored,
                        surfaces::TUNNEL_CONCRETE,
                    ),
                    SectionKind::Gallery { hill_right } => (
                        Ceiling::Flat(tunnels::GALLERY_ROOF_M as f32),
                        [!hill_right, hill_right],
                        surfaces::GALLERY_CONCRETE,
                        surfaces::GALLERY_CONCRETE,
                    ),
                    SectionKind::Open => (
                        Ceiling::None,
                        [false; 2],
                        surfaces::GALLERY_CONCRETE,
                        surfaces::GALLERY_CONCRETE,
                    ),
                };
                let at = |x: &tunnels::AxisSample| {
                    local([x.p[0] as f32, x.road_y as f32, x.p[1] as f32], o)
                };
                self.spans.push(Span {
                    a: at(&w[0]),
                    b: at(&w[1]),
                    half: w[0].half as f32,
                    down: None,
                    form: Form::Tube { ceiling, walls },
                    side: bytes([wall; 3]),
                    top: road,
                    under: bytes([under; 3]),
                });
            }
        }
    }

    /// The decks over the ways passing under other roads and the walls
    /// beside them (spec 4.8.6 *Rule: a way under a road stays open*), as
    /// `ocw_render::passages` draws them. (A tunnel's roofed stretch has
    /// its tube, a bridge its deck.)
    fn passages(
        &mut self,
        graph: &RoadGraph,
        (ways, passages): (&LowerWays, &[Passage]),
        bridges: &[&Bridge],
        walls: &WallLooks,
        look: &LightLook,
        o: [f64; 2],
    ) {
        let concrete = bytes(wall_look::deck().colour);
        let carried = |p: [f64; 2], y: f64| {
            bridges.iter().any(|b| {
                b.points.windows(2).any(|w| {
                    let (d, t, beyond) = axis(w[0], w[1], p[0] as f32, p[1] as f32);
                    let deck = w[0][1] + (w[1][1] - w[0][1]) * t;
                    d.abs() <= b.width_m / 2.0 + KERB_M
                        && beyond <= 0.5
                        && (f64::from(deck) - y).abs() < 1.5
                })
            })
        };
        for p in passages.iter().filter(|p| !p.fork) {
            let half = p.half + SIDE_M;
            let road = p.over.first().map_or(concrete, |&e| {
                let class = graph.edges[e as usize].class;
                let surface = crate::road_surface::RoadSurface::of_class(class);
                road_colour(look, class, surface)
            });
            // The upper road over an axis point and its deck's thickness.
            let over = |a: &AxisPoint| {
                let y = ways.over(a.p, a.y, SIDE_M)?;
                let open = a.covered && !a.roofed && !carried(a.p, y);
                open.then(|| (y, deck_m(y - a.y, p.headroom)))
            };
            for w in p.axis.windows(2) {
                let (Some((ya, da)), Some((yb, db))) = (over(&w[0]), over(&w[1])) else {
                    continue;
                };
                let mid = [0, 1].map(|k| (w[0].p[k] + w[1].p[k]) / 2.0);
                if TileKey::containing(mid, f64::from(self.size)) != self.key {
                    continue;
                }
                let wall = [mid[0], (w[0].y + w[1].y) / 2.0, mid[1]].map(|v| v as f32);
                let wall = bytes(walls.at(wall, Stand::Road).colour);
                let mut put = |l: f64, half: f64, down: [f64; 2], form: Form| {
                    let at = |a: &AxisPoint, y: f64| {
                        let q = a.at(l);
                        local([q[0] as f32, y as f32, q[1] as f32], o)
                    };
                    self.spans.push(Span {
                        a: at(&w[0], ya),
                        b: at(&w[1], yb),
                        half: half as f32,
                        down: Some(down.map(|d| d as f32)),
                        form,
                        side: if form == Form::Plain { wall } else { concrete },
                        top: road,
                        under: concrete,
                    });
                };
                let deck = Form::Deck {
                    road: half as f32,
                    colour: road,
                };
                put(0.0, half, [da, db], deck);
                // The walls, as thick as a cell; none where another way
                // runs beside this one in the same opening.
                for side in [-1.0, 1.0] {
                    let q = w[0].at(side * half);
                    if !ways.beside(q, w[0].y, p.edge) {
                        let l = side * (half + WALL_M / 2.0);
                        let down = [ya - w[0].y, yb - w[1].y];
                        put(l, WALL_M / 2.0, down, Form::Plain);
                    }
                }
            }
        }
    }

    /// Some plants from the `from`-th place of the tree grid on; whether
    /// there are more.
    fn plants(
        &mut self,
        pkg: &WorldPackage,
        look: &LightLook,
        o: [f64; 2],
        sites: &[(crate::trees::TreeSite, Option<LandClass>)],
        from: usize,
    ) -> bool {
        use crate::flora::GridTrees;
        use crate::trees::hash;
        let season = look.season.as_deref();
        let gt = GridTrees::of_tile(pkg, self.key);
        let mut put = |sp: Species, scale: f32, foot: [f32; 3]| {
            let h = sp.height_m() * scale;
            if h < 1.5 {
                return;
            }
            let bits = GridTrees::bits(foot[0], foot[2]);
            let jitter = hash(bits.0, bits.1, 14) * 2.0 - 1.0;
            let p = plant_look(season, sp, f64::from(foot[1]), jitter);
            let (shade, hue) = (hash(bits.0, bits.1, 11), hash(bits.0, bits.1, 15));
            let mut r = sp.crown_radius_m() * scale;
            let mut depth = crown_depth(sp);
            let mut colour = crown_colour(sp, &p, shade, hue);
            let (lo, hi, cone);
            if let Some((start, wide)) = cone_shape(sp, &p) {
                (lo, hi, cone) = (start * h, h, true);
                r *= wide;
                if sp == Species::Larch {
                    depth *= p.leaves.max(0.25);
                    if p.leaves < 0.12 {
                        colour = twig();
                    }
                }
            } else {
                let (_, middle, wide, tall, _, _) = broadleaf_shape(sp);
                (lo, hi, cone) = match sp {
                    // The pines carry theirs high up.
                    Species::ScotsPine | Species::CanaryPine => (0.5 * h, h, false),
                    _ => (
                        (middle - tall).max(0.05) * h,
                        ((middle + tall) * h).min(h),
                        false,
                    ),
                };
                r *= wide;
                if !matches!(sp.habit(), Habit::Conifer) {
                    match crown_form(sp, &p) {
                        CrownForm::Twigs { opacity } => {
                            depth = -(1.0 - opacity).ln();
                            colour = twig();
                        }
                        CrownForm::Leaves { size, opacity } => {
                            r *= size;
                            depth *= opacity;
                        }
                    }
                }
            }
            // The mean height of a cone over its foot is a third, of a ball
            // two thirds.
            let mean = (hi - lo) * if cone { 1.0 / 3.0 } else { 2.0 / 3.0 };
            self.crowns.push(Crown {
                x: (f64::from(foot[0]) - o[0]) as f32,
                z: (f64::from(foot[2]) - o[1]) as f32,
                lo: foot[1] + lo,
                hi: foot[1] + hi,
                r,
                density: depth / mean.max(0.3),
                cone,
                colour: bytes(colour),
            });
        };
        let to = (from + PLANTS).min(sites.len());
        for &((foot, s), class) in &sites[from..to] {
            let foot: [f32; 3] = foot;
            let (sp, scale) = gt.tree(pkg, class, foot, s);
            put(sp, scale, foot);
        }
        if to < sites.len() {
            return true;
        }
        for (foot, t) in crate::plantings::mapped_trees(pkg, self.key) {
            let (sp, scale) = gt.mapped(pkg, foot, &t);
            put(sp, scale, foot);
        }
        for p in crate::plantings::tile_rows(pkg, self.key).1 {
            put(p.species, p.scale * 0.8, p.pos);
        }
        false
    }
}

/// Finds the places of a road's strips along its edge.
struct OnEdge<'a> {
    edge: &'a Edge,
    cum: Vec<f64>,
}

impl<'a> OnEdge<'a> {
    fn new(edge: &'a Edge) -> Self {
        Self {
            edge,
            cum: crate::junction::cumulative(&edge.points),
        }
    }

    /// The metres along the edge of a strip's point `p`; `None`: not its.
    fn at(&self, p: [f32; 3]) -> Option<f64> {
        let s = crate::junction::project(self.edge, &self.cum, p);
        let c = crate::junction::frame_at(&self.edge.points, &self.cum, s).0;
        let off = (c[0] - f64::from(p[0])).hypot(c[1] - f64::from(p[2]));
        let up = crate::junction::height(self.edge, s) - f64::from(p[1]);
        (off < 0.1 && up.abs() < 0.15).then_some(s)
    }

    /// What the walls of `l` take of a strip `width` wide from `a` to `b`
    /// ([`Strip::cut`]); `None`: it is another road's.
    fn cut(&self, l: &TileLedge, width: f32, a: [f32; 3], b: [f32; 3]) -> Option<[[f32; 2]; 2]> {
        if (f64::from(width) - self.edge.width_m).abs() > 0.05 {
            return None;
        }
        let (s, t) = (self.at(a)?, self.at(b)?);
        Some([s, t].map(|at| {
            let [left, right] = l.cuts.at(at).map(|c| c as f32);
            if s <= t { [left, right] } else { [right, left] }
        }))
    }
}

impl Strip {
    /// How wide it is on the `side` (0 left, 1 right) `along` it (0 – 1), and
    /// whether a wall stands there.
    #[inline]
    pub(crate) fn reach(&self, side: usize, along: f32) -> (f32, bool) {
        let [a, b] = self.cut.map(|c| c[side]);
        let cut = a + (b - a) * along;
        (self.half - cut, cut > 0.0)
    }

    /// Distance of (x, z) from the axis, how far along (0 – 1) and the
    /// axis' height there.
    #[inline]
    pub(crate) fn across(&self, x: f32, z: f32) -> (f32, f32, f32) {
        let (d, t, _) = axis(self.a, self.b, x, z);
        (d.abs(), t, self.a[1] + (self.b[1] - self.a[1]) * t)
    }
}

/// (x, z) against the axis a – b: how far to its right (negative: left; at
/// the ends the straight distance), how far along (0 – 1), and by how much
/// (m) it lies beyond an end.
#[inline]
pub(crate) fn axis(a: [f32; 3], b: [f32; 3], x: f32, z: f32) -> (f32, f32, f32) {
    let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
    let len = (dx * dx + dz * dz).sqrt().max(1e-6);
    let (ux, uz) = (dx / len, dz / len);
    let (px, pz) = (x - a[0], z - a[2]);
    let s = px * ux + pz * uz;
    let side = pz * ux - px * uz;
    let beyond = (-s).max(s - len).max(0.0);
    let d = if beyond > 0.0 {
        side.hypot(beyond).copysign(side)
    } else {
        side
    };
    (d, (s / len).clamp(0.0, 1.0), beyond)
}

fn local(p: [f32; 3], o: [f64; 2]) -> [f32; 3] {
    [
        (f64::from(p[0]) - o[0]) as f32,
        p[1],
        (f64::from(p[2]) - o[1]) as f32,
    ]
}

fn bytes3(c: [f32; 4]) -> [u8; 3] {
    bytes([c[0], c[1], c[2]])
}

fn road_colour(
    look: &LightLook,
    class: crate::graph::RoadClass,
    surface: crate::road_surface::RoadSurface,
) -> [u8; 3] {
    let own = look
        .road_colours
        .as_ref()
        .and_then(|c| c.get(surface as usize).copied());
    match own {
        Some(c) => bytes(c),
        None => bytes3(surfaces::road_colour(class, surface)),
    }
}

pub(crate) fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The sides of a ring.
pub(crate) fn sides(r: &[[f32; 2]]) -> impl Iterator<Item = ([f32; 2], [f32; 2])> + '_ {
    (0..r.len()).map(|i| (r[i], r[(i + 1) % r.len()]))
}

/// The colour of the ground's `rgb` (sRGB 0 – 1) in linear light.
pub(crate) fn lin(c: [u8; 3]) -> [f32; 3] {
    linear(c.map(|v| f32::from(v) / 255.0))
}
