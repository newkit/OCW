//! Buildings (spec §4.1, §4.7): OSM footprints extruded from the terrain,
//! stored per tile in the package section `BLDG`, and the triangulation of
//! their roofs (ear clipping with holes).
//!
//! The OSM facts the houses are styled by (spec §14 Phase 8 T4) – roof
//! shape and height, levels, wall and roof material and colour, the finer
//! building use – are the optional section `BTAG` ([`BuildingTags`], read
//! into [`Building::tags`]); readers that do not know it see the plain
//! `BLDG` buildings (flat or gable roofs). Their parts (`building:part`)
//! are the optional section `BPRT` ([`BuildingParts`], read into
//! [`Building::parts`]).
//!
//! Footprints are in local metres (x, z). The outer ring winds
//! counter-clockwise in the (x, z) plane (positive [`signed_area`]), holes
//! clockwise; rings are open (the first point is not repeated). With this
//! convention the outward normal of an edge `a → b` is `(b.z − a.z, a.x − b.x)`
//! for the outer ring and the holes alike.

use std::collections::BTreeMap;

use crate::package::{Bytes, TileKey};

/// Section tag of the buildings.
pub const BUILDINGS_TAG: &[u8; 4] = b"BLDG";
/// Layout version inside the buildings section.
const BUILDINGS_VERSION: u32 = 1;

/// What a building is used for (its colours). Codes are stored in
/// packages: only add new kinds at the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum BuildingKind {
    #[default]
    Other = 0,
    House = 1,
    Apartments = 2,
    Commercial = 3,
    Industrial = 4,
    Farm = 5,
    Religious = 6,
    Public = 7,
    /// Garages, sheds, huts, carports.
    Small = 8,
}

impl BuildingKind {
    pub const ALL: [BuildingKind; 9] = [
        BuildingKind::Other,
        BuildingKind::House,
        BuildingKind::Apartments,
        BuildingKind::Commercial,
        BuildingKind::Industrial,
        BuildingKind::Farm,
        BuildingKind::Religious,
        BuildingKind::Public,
        BuildingKind::Small,
    ];

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }
}

/// Roof shape in `BLDG`: what every reader draws. The finer shape
/// (hipped, pyramidal, …) is [`BuildingTags::roof_shape`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Roof {
    Flat,
    /// A gable roof over a rectangular footprint (exactly four points):
    /// the ridge runs parallel to the first edge, `height_m` above the eaves.
    Gabled {
        height_m: f32,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Building {
    pub kind: BuildingKind,
    /// Outer ring, counter-clockwise in (x, z).
    pub outline: Vec<[f32; 2]>,
    /// Inner rings (courtyards), clockwise.
    pub holes: Vec<Vec<[f32; 2]>>,
    /// Foot of the walls: a little below the lowest terrain under the footprint.
    pub base_y: f32,
    /// Top of the walls (the eaves, or the flat roof).
    pub eave_y: f32,
    pub roof: Roof,
    /// OSM facts for the style (section `BTAG`; default: none).
    pub tags: BuildingTags,
    /// Its parts (OSM `building:part`, section `BPRT`; default: none).
    pub parts: BuildingParts,
}

/// The parts of a building (OSM `building:part`: church towers, wings of
/// other heights; spec §14 Phase 8 T4, v3.26), each drawn like a building
/// with its own height and roof. Readers that do not know the section
/// `BPRT` draw the outline building alone.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BuildingParts {
    /// The parts, from the ground up (outlines inside the building's).
    pub list: Vec<Building>,
    /// The parts cover the outline (at least [`PARTS_COVER`] of it): they
    /// are drawn instead of it; else they are drawn on top of it.
    pub cover: bool,
}

impl BuildingParts {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// The share of the outline the parts must cover to replace it.
pub const PARTS_COVER: f32 = 0.85;

/// Buildings of a package by tile (a building belongs to the tile of its
/// first outline point's centroid, see `world-builder`).
pub type Buildings = BTreeMap<TileKey, Vec<Building>>;

/// Section tag of the buildings' OSM facts ([`BuildingTags`]).
pub const BUILDING_TAGS_TAG: &[u8; 4] = b"BTAG";
/// Layout version inside the `BTAG` section.
const BUILDING_TAGS_VERSION: u32 = 1;

/// Defines a small enum stored as a byte in `BTAG` (codes are stored in
/// packages: only add new values at the end) with its style-file names.
macro_rules! coded_enum {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $v:ident = $code:literal => $label:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum $name {
            $($(#[$vm])* $v = $code),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];

            pub fn from_code(code: u8) -> Option<Self> {
                Self::ALL.iter().copied().find(|v| *v as u8 == code)
            }

            /// The name used in `assets/building-styles.toml`.
            pub fn name(self) -> &'static str {
                match self {
                    $($name::$v => $label),+
                }
            }

            pub fn from_name(s: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|v| v.name() == s)
            }
        }
    };
}

coded_enum! {
    /// Roof shape (OSM `roof:shape`). Everything but `Flat` needs the
    /// rectangular `BLDG` footprint (`Roof::Gabled`), except a pyramid,
    /// which also sits on a convex polygon (towers).
    RoofShape {
        Flat = 0 => "flat",
        Gabled = 1 => "gabled",
        Hipped = 2 => "hipped",
        HalfHipped = 3 => "half-hipped",
        Pyramidal = 4 => "pyramidal",
        Skillion = 5 => "skillion",
        Mansard = 6 => "mansard",
        Gambrel = 7 => "gambrel",
    }
}

impl RoofShape {
    /// The shape of an OSM `roof:shape` value; similar shapes map to the
    /// nearest one drawn (saltbox and round → gabled, side-hipped →
    /// half-hipped, cone / dome / onion → pyramidal).
    pub fn from_osm(v: &str) -> Option<Self> {
        Some(match v.trim() {
            "flat" => RoofShape::Flat,
            "gabled" | "saltbox" | "round" | "gabled_height_moved" => RoofShape::Gabled,
            "hipped" | "hipped-and-gabled" => RoofShape::Hipped,
            "half-hipped" | "half_hipped" | "side_hipped" | "side_half-hipped" => {
                RoofShape::HalfHipped
            }
            "pyramidal" | "cone" | "dome" | "onion" => RoofShape::Pyramidal,
            "skillion" | "lean_to" => RoofShape::Skillion,
            "mansard" => RoofShape::Mansard,
            "gambrel" => RoofShape::Gambrel,
            _ => return None,
        })
    }

    pub fn is_pitched(self) -> bool {
        self != RoofShape::Flat
    }
}

coded_enum! {
    /// The finer use of a building (OSM `building=*`) beyond its
    /// [`BuildingKind`]: what a style preset may treat differently.
    BuildingUse {
        Unknown = 0 => "unknown",
        Chalet = 1 => "chalet",
        Farmhouse = 2 => "farmhouse",
        Barn = 3 => "barn",
        Garage = 4 => "garage",
        Shed = 5 => "shed",
        Church = 6 => "church",
        Chapel = 7 => "chapel",
        Greenhouse = 8 => "greenhouse",
        /// `building=roof` and carports: a roof on posts.
        Canopy = 9 => "canopy",
        Hut = 10 => "hut",
        Hotel = 11 => "hotel",
        Retail = 12 => "retail",
        Terrace = 13 => "terrace",
        /// An industrial chimney (`building=chimney`, `man_made=chimney`):
        /// a plain concrete shaft, no windows.
        Chimney = 14 => "chimney",
    }
}

impl BuildingUse {
    /// The use of an OSM `building=*` value (`None` when the kind says it all).
    pub fn from_osm(v: &str) -> Option<Self> {
        Some(match v {
            "chalet" => BuildingUse::Chalet,
            "farm" | "farmhouse" => BuildingUse::Farmhouse,
            "barn" | "farm_auxiliary" | "stable" | "cowshed" | "sty" => BuildingUse::Barn,
            "garage" | "garages" => BuildingUse::Garage,
            "shed" | "boathouse" => BuildingUse::Shed,
            "church" | "cathedral" => BuildingUse::Church,
            "chapel" | "shrine" => BuildingUse::Chapel,
            "greenhouse" => BuildingUse::Greenhouse,
            "roof" | "carport" => BuildingUse::Canopy,
            "hut" | "cabin" => BuildingUse::Hut,
            "hotel" => BuildingUse::Hotel,
            "retail" | "supermarket" | "kiosk" => BuildingUse::Retail,
            "terrace" => BuildingUse::Terrace,
            "chimney" => BuildingUse::Chimney,
            _ => return None,
        })
    }
}

coded_enum! {
    /// Wall material (OSM `building:material`, `building:facade:material`).
    WallMaterial {
        Plaster = 1 => "plaster",
        Timber = 2 => "timber",
        Stone = 3 => "stone",
        Brick = 4 => "brick",
        Concrete = 5 => "concrete",
        Glass = 6 => "glass",
        Metal = 7 => "metal",
    }
}

impl WallMaterial {
    pub fn from_osm(v: &str) -> Option<Self> {
        Some(match v.trim() {
            "plaster" | "render" | "stucco" | "plastered" | "cement_block" => WallMaterial::Plaster,
            "wood" | "timber" | "timber_framing" | "log" | "wooden" => WallMaterial::Timber,
            "stone" | "sandstone" | "limestone" | "granite" | "marble" | "masonry" | "tuff"
            | "basalt" | "volcanic_rock" => WallMaterial::Stone,
            "brick" | "bricks" | "clay" | "adobe" => WallMaterial::Brick,
            "concrete" | "reinforced_concrete" | "panel" => WallMaterial::Concrete,
            "glass" | "mirror" => WallMaterial::Glass,
            "metal" | "steel" | "metal_plates" | "aluminium" | "sheet_metal" | "copper" => {
                WallMaterial::Metal
            }
            _ => return None,
        })
    }
}

coded_enum! {
    /// Roof material (OSM `roof:material`).
    RoofMaterial {
        Tiles = 1 => "tiles",
        Slate = 2 => "slate",
        Metal = 3 => "metal",
        Concrete = 4 => "concrete",
        Glass = 5 => "glass",
        Wood = 6 => "wood",
        Grass = 7 => "grass",
    }
}

impl RoofMaterial {
    pub fn from_osm(v: &str) -> Option<Self> {
        Some(match v.trim() {
            "roof_tiles" | "tile" | "tiles" | "clay" | "ceramic" | "clay_tiles" => {
                RoofMaterial::Tiles
            }
            "slate" | "eternit" | "asbestos" | "stone" | "fibre_cement" | "shingle" => {
                RoofMaterial::Slate
            }
            "metal" | "metal_sheet" | "tin" | "copper" | "zinc" | "steel" | "aluminium" => {
                RoofMaterial::Metal
            }
            "concrete" | "tar_paper" | "asphalt" | "bitumen" | "gravel" | "plastic"
            | "pebblestone" | "cement" => RoofMaterial::Concrete,
            "glass" | "acrylic_glass" | "solar_panels" | "pv" => RoofMaterial::Glass,
            "wood" | "wooden" | "wood_shingles" | "thatch" | "reed" => RoofMaterial::Wood,
            "grass" | "plants" | "green" => RoofMaterial::Grass,
            _ => return None,
        })
    }
}

/// What OSM says about a building's look (spec §14 Phase 8 T4), stored in
/// the section `BTAG`. Everything is optional: the client's regional style
/// preset fills in what OSM does not say.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BuildingTags {
    pub building_use: Option<BuildingUse>,
    /// Tagged `roof:shape`. A pitched shape needs the four-point `BLDG`
    /// outline (`Roof::Gabled`), a pyramid alternatively a polygon with a
    /// [`Self::roof_height_m`].
    pub roof_shape: Option<RoofShape>,
    /// Roof height from `roof:height`, `roof:angle` or `roof:levels` (the
    /// `BLDG` gable height is then the same), or the height of a pyramid on
    /// a polygon. `None`: the style may scale the default.
    pub roof_height_m: Option<f32>,
    /// `building:levels` (above ground, without the roof).
    pub levels: Option<u8>,
    /// `roof:levels`.
    pub roof_levels: Option<u8>,
    /// Bottom of the walls above the ground (`min_height`,
    /// `building:min_level`): canopies, buildings over a passage.
    pub min_height_m: Option<f32>,
    pub wall: Option<WallMaterial>,
    /// `building:colour` (sRGB).
    pub wall_colour: Option<[u8; 3]>,
    pub roof_material: Option<RoofMaterial>,
    /// `roof:colour` (sRGB); a measured `ROOF` colour wins.
    pub roof_colour: Option<[u8; 3]>,
    /// A pitched roof over the whole polygon (a footprint that is not
    /// rectangular, `Roof::Flat` in `BLDG`; spec §14 Phase 8 T4, v3.26):
    /// the builder's roof height for it (tagged, or 0.8 × the footprint's
    /// largest inset – a rectangle's 0.4 × the span). The client draws it
    /// with a straight skeleton (`roof_skeleton`), hipped or gabled by the
    /// tagged shape or the regional style; old readers draw it flat.
    pub skeleton_roof_m: Option<f32>,
}

impl BuildingTags {
    pub fn is_empty(&self) -> bool {
        *self == BuildingTags::default()
    }
}

/// Writes the `BTAG` payload; `false` (nothing written): no building has
/// tags, so no section.
///
/// ```text
/// layout version: u32 (1)
/// tile count: u32, then per tile:
///   tile x, z: i32 i32   record count: u32, then per record:
///     building index in the tile's BLDG list: u32
///     record length: u8 (the bytes after it), flags: u16, then the fields
///     whose flag is set, in flag order:
///       0 use u8, 1 roof shape u8, 2 roof height f32, 3 levels u8,
///       4 roof levels u8, 5 min height f32, 6 wall material u8,
///       7 wall colour 3 × u8, 8 roof material u8, 9 roof colour 3 × u8,
///       10 skeleton roof height f32 (v3.26)
/// ```
///
/// Readers skip the flags and bytes they do not know (the record length),
/// so fields can be added without a new layout.
pub fn write_building_tags(t: &Buildings, b: &mut Vec<u8>) -> bool {
    let tiles: Vec<(&TileKey, Vec<(usize, &BuildingTags)>)> = t
        .iter()
        .map(|(k, list)| {
            let recs: Vec<(usize, &BuildingTags)> = list
                .iter()
                .enumerate()
                .filter(|(_, b)| !b.tags.is_empty())
                .map(|(i, b)| (i, &b.tags))
                .collect();
            (k, recs)
        })
        .filter(|(_, v)| !v.is_empty())
        .collect();
    if tiles.is_empty() {
        return false;
    }
    b.extend(BUILDING_TAGS_VERSION.to_le_bytes());
    b.extend((tiles.len() as u32).to_le_bytes());
    for (key, recs) in tiles {
        b.extend(key.x.to_le_bytes());
        b.extend(key.z.to_le_bytes());
        b.extend((recs.len() as u32).to_le_bytes());
        for (i, t) in recs {
            b.extend((i as u32).to_le_bytes());
            write_tag_record(t, b);
        }
    }
    true
}

/// One `BTAG` record after the building index: its length (u8), the flags
/// (u16) and the flagged fields (also the tags of a part in `BPRT`).
fn write_tag_record(t: &BuildingTags, b: &mut Vec<u8>) {
    let mut flags = 0u16;
    let mut f = Vec::new();
    let mut field = |bit: u16, bytes: &[u8]| {
        flags |= 1 << bit;
        f.extend_from_slice(bytes);
    };
    if let Some(u) = t.building_use {
        field(0, &[u as u8]);
    }
    if let Some(s) = t.roof_shape {
        field(1, &[s as u8]);
    }
    if let Some(h) = t.roof_height_m {
        field(2, &h.to_le_bytes());
    }
    if let Some(l) = t.levels {
        field(3, &[l]);
    }
    if let Some(l) = t.roof_levels {
        field(4, &[l]);
    }
    if let Some(h) = t.min_height_m {
        field(5, &h.to_le_bytes());
    }
    if let Some(m) = t.wall {
        field(6, &[m as u8]);
    }
    if let Some(c) = t.wall_colour {
        field(7, &c);
    }
    if let Some(m) = t.roof_material {
        field(8, &[m as u8]);
    }
    if let Some(c) = t.roof_colour {
        field(9, &c);
    }
    if let Some(h) = t.skeleton_roof_m {
        field(10, &h.to_le_bytes());
    }
    b.push((f.len() + 2) as u8);
    b.extend(flags.to_le_bytes());
    b.extend(f);
}

/// Reads one record of [`write_tag_record`]: unknown codes become `None`,
/// unknown (later) fields are skipped with the rest of the record.
fn read_tag_record(r: &mut Bytes) -> Result<BuildingTags, String> {
    let len = usize::from(r.u8()?);
    let mut f = Bytes::new(r.take(len)?);
    let flags = u16::from_le_bytes(f.arr()?);
    let has = |bit: u16| flags & (1 << bit) != 0;
    let mut t = BuildingTags::default();
    if has(0) {
        t.building_use = BuildingUse::from_code(f.u8()?);
    }
    if has(1) {
        t.roof_shape = RoofShape::from_code(f.u8()?);
    }
    if has(2) {
        t.roof_height_m = Some(f.f32()?);
    }
    if has(3) {
        t.levels = Some(f.u8()?);
    }
    if has(4) {
        t.roof_levels = Some(f.u8()?);
    }
    if has(5) {
        t.min_height_m = Some(f.f32()?);
    }
    if has(6) {
        t.wall = WallMaterial::from_code(f.u8()?);
    }
    if has(7) {
        t.wall_colour = Some(f.arr()?);
    }
    if has(8) {
        t.roof_material = RoofMaterial::from_code(f.u8()?);
    }
    if has(9) {
        t.roof_colour = Some(f.arr()?);
    }
    if has(10) {
        t.skeleton_roof_m = Some(f.f32()?);
    }
    // Later fields (higher flags) are skipped with the rest of the record.
    Ok(t)
}

/// Building tags per tile: (index in the tile's `BLDG` list, tags).
pub type BuildingTagRecords = BTreeMap<TileKey, Vec<(usize, BuildingTags)>>;

/// Reads a `BTAG` payload written by [`write_building_tags`]. Unknown
/// codes become `None`; unknown fields are skipped.
pub fn read_building_tags(bytes: &[u8]) -> Result<BuildingTagRecords, String> {
    let mut r = Bytes::new(bytes);
    let version = r.u32()?;
    if version != BUILDING_TAGS_VERSION {
        return Err(format!("building tags layout {version} is not supported"));
    }
    let mut out = BuildingTagRecords::new();
    for _ in 0..r.u32()? {
        let key = TileKey {
            x: r.i32()?,
            z: r.i32()?,
        };
        let n = r.u32()?;
        let mut list = Vec::with_capacity(n.min(1 << 16) as usize);
        for _ in 0..n {
            let index = r.u32()? as usize;
            list.push((index, read_tag_record(&mut r)?));
        }
        out.insert(key, list);
    }
    r.finish("building tags section")?;
    Ok(out)
}

/// Puts the tags read from `BTAG` on their buildings; records of buildings
/// that do not exist are dropped (returns how many).
pub fn apply_building_tags(buildings: &mut Buildings, tags: BuildingTagRecords) -> usize {
    let mut dropped = 0;
    for (key, recs) in tags {
        let Some(list) = buildings.get_mut(&key) else {
            dropped += recs.len();
            continue;
        };
        for (i, t) in recs {
            match list.get_mut(i) {
                Some(b) => b.tags = t,
                None => dropped += 1,
            }
        }
    }
    dropped
}

/// Twice the signed area of a ring in the (x, z) plane (positive:
/// counter-clockwise).
pub fn signed_area<T: Copy + Into<f64>>(ring: &[[T; 2]]) -> f64 {
    let n = ring.len();
    (0..n)
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            a[0].into() * b[1].into() - b[0].into() * a[1].into()
        })
        .sum::<f64>()
}

fn cross(o: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn in_triangle(p: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> bool {
    cross(a, b, p) >= 0.0 && cross(b, c, p) >= 0.0 && cross(c, a, p) >= 0.0
}

/// Whether segments `p1 p2` and `q1 q2` cross in their interiors.
fn segments_cross(p1: [f64; 2], p2: [f64; 2], q1: [f64; 2], q2: [f64; 2]) -> bool {
    let (d1, d2) = (cross(q1, q2, p1), cross(q1, q2, p2));
    let (d3, d4) = (cross(p1, p2, q1), cross(p1, p2, q2));
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

/// Largest relative error of the triangles' area against the footprint's
/// (outline minus holes) that [`triangulate`] accepts from ear clipping;
/// above it the constrained Delaunay fallback runs (spec 4.8 roofs).
pub const ROOF_AREA_TOLERANCE: f64 = 0.01;

/// Area of the footprint: the outline minus its holes (m2).
pub fn footprint_area(outer: &[[f32; 2]], holes: &[Vec<[f32; 2]>]) -> f64 {
    let h: f64 = holes.iter().map(|h| signed_area(h).abs() / 2.0).sum();
    (signed_area(outer).abs() / 2.0 - h).max(0.0)
}

/// Relative error of the triangles' total area against the footprint's
/// (`0.0` when the footprint is empty and so are the triangles). Indices
/// refer to the outer ring followed by the holes, as from [`triangulate`].
pub fn roof_area_error(outer: &[[f32; 2]], holes: &[Vec<[f32; 2]>], tris: &[[u32; 3]]) -> f64 {
    let target = footprint_area(outer, holes);
    let pts: Vec<[f64; 2]> = outer
        .iter()
        .chain(holes.iter().flatten())
        .map(|p| p.map(f64::from))
        .collect();
    let got: f64 = tris
        .iter()
        .map(|t| {
            let g = |i: u32| pts.get(i as usize).copied();
            match (g(t[0]), g(t[1]), g(t[2])) {
                (Some(a), Some(b), Some(c)) => cross(a, b, c).abs() / 2.0,
                _ => 0.0,
            }
        })
        .sum();
    if target <= 0.0 {
        return if got > 0.0 { f64::INFINITY } else { 0.0 };
    }
    (got - target).abs() / target
}

/// Triangulates a polygon with holes: ear clipping with the holes bridged
/// into the outer ring, and where its triangles do not cover the footprint
/// (area off by more than [`ROOF_AREA_TOLERANCE`]: failed bridges,
/// overlaps) a constrained Delaunay triangulation (spade) instead, if that
/// fits better. Vertex indices refer to the outer ring followed by the
/// holes in order. Triangles wind like the outer ring (counter-clockwise
/// in (x, z)). Rings may wind either way; degenerate input yields fewer
/// triangles, never a panic.
pub fn triangulate(outer: &[[f32; 2]], holes: &[Vec<[f32; 2]>]) -> Vec<[u32; 3]> {
    triangulate_checked(outer, holes).0
}

/// [`triangulate`] and whether the fallback made the result.
pub fn triangulate_checked(outer: &[[f32; 2]], holes: &[Vec<[f32; 2]>]) -> (Vec<[u32; 3]>, bool) {
    let clipped = ear_clip(outer, holes);
    let err = roof_area_error(outer, holes, &clipped);
    if err <= ROOF_AREA_TOLERANCE {
        return (clipped, false);
    }
    match delaunay(outer, holes) {
        Some(d) if roof_area_error(outer, holes, &d) < err => (d, true),
        _ => (clipped, false),
    }
}

/// Whether `p` lies inside the ring (even-odd rule).
fn inside_ring(ring: &[[f32; 2]], p: [f64; 2]) -> bool {
    let n = ring.len();
    let mut inside = false;
    for i in 0..n {
        let (a, b) = (ring[i].map(f64::from), ring[(i + 1) % n].map(f64::from));
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
    }
    inside
}

/// Constrained Delaunay triangulation (spade) of the footprint: the
/// triangles inside the outline and outside the holes, same indexing as
/// [`ear_clip`] (a repeated point maps to its first index). `None` if the
/// input cannot be inserted.
fn delaunay(outer: &[[f32; 2]], holes: &[Vec<[f32; 2]>]) -> Option<Vec<[u32; 3]>> {
    use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};
    if outer.len() < 3 {
        return None;
    }
    let mut cdt: ConstrainedDelaunayTriangulation<Point2<f64>> =
        ConstrainedDelaunayTriangulation::new();
    // Original index of each vertex handle, and the handle of each point.
    let mut orig: Vec<u32> = Vec::new();
    let mut handle = Vec::new();
    let mut rings: Vec<(usize, usize)> = Vec::new();
    let mut at = 0usize;
    let all: Vec<&[[f32; 2]]> = std::iter::once(outer)
        .chain(holes.iter().map(|h| h.as_slice()))
        .collect();
    for r in &all {
        rings.push((at, r.len()));
        for p in r.iter() {
            if !p[0].is_finite() || !p[1].is_finite() {
                return None;
            }
            let h = cdt
                .insert(Point2::new(f64::from(p[0]), f64::from(p[1])))
                .ok()?;
            if h.index() == orig.len() {
                orig.push(at as u32);
            }
            handle.push(h);
            at += 1;
        }
    }
    for &(start, len) in &rings {
        if len < 3 {
            continue;
        }
        for k in 0..len {
            let (a, b) = (handle[start + k], handle[start + (k + 1) % len]);
            if a != b && cdt.can_add_constraint(a, b) {
                cdt.add_constraint(a, b);
            }
        }
    }
    let mut out = Vec::new();
    for f in cdt.inner_faces() {
        let v = f.vertices();
        let q = v.map(|h| {
            let p = h.position();
            [p.x, p.y]
        });
        let c = [
            (q[0][0] + q[1][0] + q[2][0]) / 3.0,
            (q[0][1] + q[1][1] + q[2][1]) / 3.0,
        ];
        if !inside_ring(outer, c) || holes.iter().any(|h| h.len() >= 3 && inside_ring(h, c)) {
            continue;
        }
        let mut t = v.map(|h| orig[h.fix().index()]);
        if cross(q[0], q[1], q[2]) < 0.0 {
            t.swap(1, 2);
        }
        out.push(t);
    }
    Some(out)
}

/// Ear clipping with bridged holes (see [`triangulate`]).
pub fn ear_clip(outer: &[[f32; 2]], holes: &[Vec<[f32; 2]>]) -> Vec<[u32; 3]> {
    let mut pts: Vec<[f64; 2]> = outer.iter().map(|p| p.map(f64::from)).collect();
    let mut poly: Vec<u32> = (0..outer.len() as u32).collect();
    if signed_area(outer) < 0.0 {
        poly.reverse();
    }
    // Holes, rightmost first, each wound clockwise and bridged from its
    // rightmost vertex to the nearest visible vertex of the polygon so far.
    let mut hole_rings: Vec<Vec<u32>> = Vec::new();
    for h in holes {
        let start = pts.len() as u32;
        pts.extend(h.iter().map(|p| p.map(f64::from)));
        if h.len() < 3 {
            continue;
        }
        let mut ring: Vec<u32> = (start..start + h.len() as u32).collect();
        if signed_area(h) > 0.0 {
            ring.reverse();
        }
        hole_rings.push(ring);
    }
    let max_x = |r: &Vec<u32>| {
        r.iter()
            .map(|&i| pts[i as usize][0])
            .fold(f64::NEG_INFINITY, f64::max)
    };
    hole_rings.sort_by(|a, b| max_x(b).total_cmp(&max_x(a)));
    for (hi, ring) in hole_rings.iter().enumerate() {
        let m_pos = (0..ring.len())
            .max_by(|&a, &b| pts[ring[a] as usize][0].total_cmp(&pts[ring[b] as usize][0]))
            .expect("hole has points");
        let m = pts[ring[m_pos] as usize];
        // All edges that a bridge must not cross: the polygon and the holes
        // not yet bridged.
        let mut edges: Vec<(u32, u32)> = (0..poly.len())
            .map(|i| (poly[i], poly[(i + 1) % poly.len()]))
            .collect();
        for r in &hole_rings[hi..] {
            edges.extend((0..r.len()).map(|i| (r[i], r[(i + 1) % r.len()])));
        }
        let visible = |v: u32| {
            let p = pts[v as usize];
            edges.iter().all(|&(a, b)| {
                a == v
                    || b == v
                    || a == ring[m_pos]
                    || b == ring[m_pos]
                    || !segments_cross(m, p, pts[a as usize], pts[b as usize])
            })
        };
        let best = (0..poly.len())
            .filter(|&i| visible(poly[i]))
            .min_by(|&a, &b| {
                let d = |i: usize| {
                    let p = pts[poly[i] as usize];
                    (p[0] - m[0]).powi(2) + (p[1] - m[1]).powi(2)
                };
                d(a).total_cmp(&d(b))
            });
        let Some(at) = best else {
            continue; // no visible vertex: the hole is dropped
        };
        // poly[..=at], hole from m around back to m, poly[at], poly[at+1..]
        let mut spliced = Vec::with_capacity(poly.len() + ring.len() + 2);
        spliced.extend_from_slice(&poly[..=at]);
        for j in 0..=ring.len() {
            spliced.push(ring[(m_pos + j) % ring.len()]);
        }
        spliced.push(poly[at]);
        spliced.extend_from_slice(&poly[at + 1..]);
        poly = spliced;
    }
    // Ear clipping.
    let mut tris = Vec::new();
    let mut guard = 0;
    // Fixed once: the polygon shrinks with every ear, a bound taken anew each
    // round stopped polygons of 36 points and more early.
    let bound = poly.len() * poly.len() + 16;
    while poly.len() > 3 && guard < bound {
        guard += 1;
        let n = poly.len();
        let mut clipped = false;
        for i in 0..n {
            let (ia, ib, ic) = (poly[(i + n - 1) % n], poly[i], poly[(i + 1) % n]);
            let (a, b, c) = (pts[ia as usize], pts[ib as usize], pts[ic as usize]);
            let turn = cross(a, b, c);
            if turn < 0.0 {
                continue; // reflex
            }
            if turn == 0.0 {
                // Collinear (or a bridge's doubled vertex): drop it.
                poly.remove(i);
                clipped = true;
                break;
            }
            let blocked = poly.iter().any(|&j| {
                let p = pts[j as usize];
                p != a && p != b && p != c && in_triangle(p, a, b, c)
            });
            if !blocked {
                tris.push([ia, ib, ic]);
                poly.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            break; // self-intersecting input: give up on the rest
        }
    }
    if poly.len() == 3 {
        let (a, b, c) = (
            pts[poly[0] as usize],
            pts[poly[1] as usize],
            pts[poly[2] as usize],
        );
        if cross(a, b, c) > 0.0 {
            tris.push([poly[0], poly[1], poly[2]]);
        }
    }
    tris
}

/// Writes the buildings section payload:
///
/// ```text
/// layout version: u32 (1)
/// tile count: u32, then per tile:
///   tile x, z: i32 i32   building count: u32, then per building:
///     kind: u8   roof: u8 (0 flat, 1 gabled)   [roof height: f32]
///     base y, eave y: f32 f32
///     ring count: u16 (outline first), per ring: point count: u32, points: [f32; 2]
/// ```
pub fn write_buildings(t: &Buildings, b: &mut Vec<u8>) {
    b.extend(BUILDINGS_VERSION.to_le_bytes());
    b.extend((t.len() as u32).to_le_bytes());
    for (key, list) in t {
        b.extend(key.x.to_le_bytes());
        b.extend(key.z.to_le_bytes());
        b.extend((list.len() as u32).to_le_bytes());
        for bl in list {
            write_building_record(bl, b);
        }
    }
}

/// One building as in `BLDG` (also a part in `BPRT`).
fn write_building_record(bl: &Building, b: &mut Vec<u8>) {
    b.push(bl.kind as u8);
    match bl.roof {
        Roof::Flat => b.push(0),
        Roof::Gabled { height_m } => {
            b.push(1);
            b.extend(height_m.to_le_bytes());
        }
    }
    b.extend(bl.base_y.to_le_bytes());
    b.extend(bl.eave_y.to_le_bytes());
    let rings = bl.holes.len().min(usize::from(u16::MAX) - 1) + 1;
    b.extend((rings as u16).to_le_bytes());
    for ring in std::iter::once(&bl.outline).chain(&bl.holes).take(rings) {
        b.extend((ring.len() as u32).to_le_bytes());
        for p in ring {
            b.extend(p[0].to_le_bytes());
            b.extend(p[1].to_le_bytes());
        }
    }
}

fn read_building_record(r: &mut Bytes) -> Result<Building, String> {
    let code = r.u8()?;
    let kind = BuildingKind::from_code(code).ok_or(format!("unknown building kind {code}"))?;
    let roof = match r.u8()? {
        0 => Roof::Flat,
        1 => Roof::Gabled { height_m: r.f32()? },
        x => return Err(format!("unknown roof shape {x}")),
    };
    let (base_y, eave_y) = (r.f32()?, r.f32()?);
    let rings = u16::from_le_bytes(r.arr()?);
    if rings == 0 {
        return Err("building without an outline".into());
    }
    let mut ring_list = Vec::with_capacity(usize::from(rings));
    for _ in 0..rings {
        let np = r.u32()?;
        let ring = (0..np)
            .map(|_| Ok([r.f32()?, r.f32()?]))
            .collect::<Result<Vec<_>, String>>()?;
        if ring.len() < 3 {
            return Err("building ring with fewer than three points".into());
        }
        ring_list.push(ring);
    }
    let outline = ring_list.remove(0);
    if matches!(roof, Roof::Gabled { .. }) && outline.len() != 4 {
        return Err("gabled roof needs a rectangular footprint".into());
    }
    Ok(Building {
        kind,
        outline,
        holes: ring_list,
        base_y,
        eave_y,
        roof,
        tags: BuildingTags::default(),
        parts: BuildingParts::default(),
    })
}

/// Reads a buildings section payload written by [`write_buildings`].
pub fn read_buildings(bytes: &[u8]) -> Result<Buildings, String> {
    let mut r = Bytes::new(bytes);
    let version = r.u32()?;
    if version != BUILDINGS_VERSION {
        return Err(format!("buildings layout {version} is not supported"));
    }
    let mut out = Buildings::new();
    for _ in 0..r.u32()? {
        let key = TileKey {
            x: r.i32()?,
            z: r.i32()?,
        };
        let n = r.u32()?;
        let mut list = Vec::with_capacity(n.min(1 << 16) as usize);
        for _ in 0..n {
            list.push(read_building_record(&mut r)?);
        }
        out.insert(key, list);
    }
    r.finish("buildings section")?;
    Ok(out)
}

/// Section tag of the buildings' parts ([`BuildingParts`]).
pub const BUILDING_PARTS_TAG: &[u8; 4] = b"BPRT";
/// Layout version inside the `BPRT` section.
const BUILDING_PARTS_VERSION: u32 = 1;

/// Writes the `BPRT` payload; `false` (nothing written): no building has
/// parts, so no section.
///
/// ```text
/// layout version: u32 (1)
/// tile count: u32, then per tile:
///   tile x, z: i32 i32   record count: u32, then per building with parts:
///     building index in the tile's BLDG list: u32
///     flags: u8 (bit 0: the parts cover the outline)   part count: u16
///     per part: length u32 (the bytes after it), the part as a BLDG
///     building, then its tags as a BTAG record (length, flags, fields)
/// ```
///
/// Readers skip what follows a part's tags (its length), so fields can be
/// added without a new layout.
pub fn write_building_parts(t: &Buildings, b: &mut Vec<u8>) -> bool {
    let tiles: Vec<(&TileKey, Vec<(usize, &BuildingParts)>)> = t
        .iter()
        .map(|(k, list)| {
            let recs: Vec<(usize, &BuildingParts)> = list
                .iter()
                .enumerate()
                .filter(|(_, b)| !b.parts.is_empty())
                .map(|(i, b)| (i, &b.parts))
                .collect();
            (k, recs)
        })
        .filter(|(_, v)| !v.is_empty())
        .collect();
    if tiles.is_empty() {
        return false;
    }
    b.extend(BUILDING_PARTS_VERSION.to_le_bytes());
    b.extend((tiles.len() as u32).to_le_bytes());
    for (key, recs) in tiles {
        b.extend(key.x.to_le_bytes());
        b.extend(key.z.to_le_bytes());
        b.extend((recs.len() as u32).to_le_bytes());
        for (i, parts) in recs {
            b.extend((i as u32).to_le_bytes());
            b.push(u8::from(parts.cover));
            let n = parts.list.len().min(usize::from(u16::MAX));
            b.extend((n as u16).to_le_bytes());
            for p in parts.list.iter().take(n) {
                let mut rec = Vec::new();
                write_building_record(p, &mut rec);
                write_tag_record(&p.tags, &mut rec);
                b.extend((rec.len() as u32).to_le_bytes());
                b.extend(rec);
            }
        }
    }
    true
}

/// Building parts per tile: (index in the tile's `BLDG` list, parts).
pub type BuildingPartRecords = BTreeMap<TileKey, Vec<(usize, BuildingParts)>>;

/// Reads a `BPRT` payload written by [`write_building_parts`].
pub fn read_building_parts(bytes: &[u8]) -> Result<BuildingPartRecords, String> {
    let mut r = Bytes::new(bytes);
    let version = r.u32()?;
    if version != BUILDING_PARTS_VERSION {
        return Err(format!("building parts layout {version} is not supported"));
    }
    let mut out = BuildingPartRecords::new();
    for _ in 0..r.u32()? {
        let key = TileKey {
            x: r.i32()?,
            z: r.i32()?,
        };
        let n = r.u32()?;
        let mut list = Vec::with_capacity(n.min(1 << 16) as usize);
        for _ in 0..n {
            let index = r.u32()? as usize;
            let cover = r.u8()? & 1 != 0;
            let count = u16::from_le_bytes(r.arr()?);
            let mut parts = BuildingParts {
                list: Vec::with_capacity(usize::from(count)),
                cover,
            };
            for _ in 0..count {
                let len = r.u32()? as usize;
                let mut p = Bytes::new(r.take(len)?);
                let mut part = read_building_record(&mut p)?;
                part.tags = read_tag_record(&mut p)?;
                // Later fields are skipped with the rest of the record.
                parts.list.push(part);
            }
            list.push((index, parts));
        }
        out.insert(key, list);
    }
    r.finish("building parts section")?;
    Ok(out)
}

/// Puts the parts read from `BPRT` on their buildings; records of
/// buildings that do not exist are dropped (returns how many).
pub fn apply_building_parts(buildings: &mut Buildings, parts: BuildingPartRecords) -> usize {
    let mut dropped = 0;
    for (key, recs) in parts {
        let Some(list) = buildings.get_mut(&key) else {
            dropped += recs.len();
            continue;
        };
        for (i, p) in recs {
            match list.get_mut(i) {
                Some(b) => b.parts = p,
                None => dropped += 1,
            }
        }
    }
    dropped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area_of(pts: &[[f64; 2]], tris: &[[u32; 3]]) -> f64 {
        tris.iter()
            .map(|t| cross(pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]) / 2.0)
            .sum()
    }

    fn all_points(outer: &[[f32; 2]], holes: &[Vec<[f32; 2]>]) -> Vec<[f64; 2]> {
        outer
            .iter()
            .chain(holes.iter().flatten())
            .map(|p| p.map(f64::from))
            .collect()
    }

    #[test]
    fn regular_polygons_of_any_size_give_n_minus_two_triangles() {
        // The ear-clipping loop bound used to shrink with the polygon: from
        // 36 points on the last ears were missing (roof holes).
        for n in 3..=200usize {
            let ring: Vec<[f32; 2]> = (0..n)
                .map(|i| {
                    let a = i as f32 / n as f32 * std::f32::consts::TAU;
                    [20.0 * a.cos(), 20.0 * a.sin()]
                })
                .collect();
            let tris = triangulate(&ring, &[]);
            assert_eq!(tris.len(), n - 2, "{n}-gon");
            assert!(roof_area_error(&ring, &[], &tris) < 1e-4, "{n}-gon area");
            let (_, fell_back) = triangulate_checked(&ring, &[]);
            assert!(!fell_back, "{n}-gon needs no fallback");
        }
    }

    /// Courtyard buildings of Tenerife (tile (-16, 21) #70: 14 points, 2
    /// holes; tile (19, -23) #658: 10 points, 2 holes) whose bridges fail.
    #[allow(clippy::type_complexity)]
    fn courtyard_fixtures() -> Vec<(String, Vec<[f32; 2]>, Vec<Vec<[f32; 2]>>)> {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/roof-courtyards.json"))
                .expect("fixture json");
        let ring = |r: &serde_json::Value| -> Vec<[f32; 2]> {
            r.as_array()
                .expect("ring")
                .iter()
                .map(|p| {
                    [
                        p[0].as_f64().expect("x") as f32,
                        p[1].as_f64().expect("z") as f32,
                    ]
                })
                .collect()
        };
        v.as_object()
            .expect("object")
            .iter()
            .map(|(k, b)| {
                let holes = b["holes"]
                    .as_array()
                    .expect("holes")
                    .iter()
                    .map(ring)
                    .collect();
                (k.clone(), ring(&b["outline"]), holes)
            })
            .collect()
    }

    #[test]
    fn courtyard_buildings_of_tenerife_are_fully_covered() {
        let f = courtyard_fixtures();
        assert_eq!(f.len(), 2);
        for (name, outer, holes) in f {
            let (tris, _) = triangulate_checked(&outer, &holes);
            let err = roof_area_error(&outer, &holes, &tris);
            assert!(err < 1e-3, "{name}: area off by {:.2} %", err * 100.0);
            // No triangle inside a hole or outside the outline.
            let all = all_points(&outer, &holes);
            for t in &tris {
                let c = t.map(|i| all[i as usize]);
                let m = [
                    (c[0][0] + c[1][0] + c[2][0]) / 3.0,
                    (c[0][1] + c[1][1] + c[2][1]) / 3.0,
                ];
                assert!(inside_ring(&outer, m), "{name}: triangle outside");
                assert!(
                    !holes.iter().any(|h| inside_ring(h, m)),
                    "{name}: triangle in a hole"
                );
            }
        }
    }

    #[test]
    fn delaunay_fallback_covers_what_ear_clipping_misses() {
        // A block with two light wells whose rightmost points sit so that
        // bridging fails: whatever ear clipping does, the result covers the
        // footprint, and the fallback alone does too.
        let outer = vec![[0.0, 0.0], [30.0, 0.0], [30.0, 20.0], [0.0, 20.0]];
        let holes = vec![
            vec![[5.0, 5.0], [5.0, 8.0], [8.0, 8.0], [8.0, 5.0]],
            vec![[15.0, 5.0], [15.0, 15.0], [25.0, 15.0], [25.0, 5.0]],
        ];
        let d = delaunay(&outer, &holes).expect("fallback triangulates");
        assert!(roof_area_error(&outer, &holes, &d) < 1e-9);
        let all = all_points(&outer, &holes);
        assert!(d.iter().all(|t| cross(
            all[t[0] as usize],
            all[t[1] as usize],
            all[t[2] as usize]
        ) > 0.0));
        let t = triangulate(&outer, &holes);
        assert!(roof_area_error(&outer, &holes, &t) <= ROOF_AREA_TOLERANCE);
    }

    #[test]
    fn delaunay_fallback_survives_repeated_and_degenerate_points() {
        let outer = vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
        ];
        let d = delaunay(&outer, &[]).expect("repeated point");
        assert!(roof_area_error(&outer, &[], &d) < 1e-9);
        assert!(delaunay(&[[f32::NAN, 0.0], [1.0, 0.0], [0.0, 1.0]], &[]).is_none());
        assert!(triangulate(&[[0.0, 0.0], [1.0, 1.0]], &[]).is_empty());
    }

    #[test]
    fn convex_and_concave_polygons_are_triangulated() {
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let t = triangulate(&square, &[]);
        assert_eq!(t.len(), 2);
        assert!((area_of(&all_points(&square, &[]), &t) - 100.0).abs() < 1e-9);
        // Clockwise input gives counter-clockwise triangles of the same area.
        let mut cw = square;
        cw.reverse();
        let t = triangulate(&cw, &[]);
        assert!((area_of(&all_points(&cw, &[]), &t) - 100.0).abs() < 1e-9);
        // An L shape (concave): 6 points, 4 triangles, area 75.
        let l = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 5.0],
            [5.0, 5.0],
            [5.0, 10.0],
            [0.0, 10.0],
        ];
        let t = triangulate(&l, &[]);
        assert_eq!(t.len(), 4);
        assert!((area_of(&all_points(&l, &[]), &t) - 75.0).abs() < 1e-9);
        // Collinear points are dropped, not turned into slivers.
        let c = [
            [0.0, 0.0],
            [5.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
        ];
        let t = triangulate(&c, &[]);
        assert!((area_of(&all_points(&c, &[]), &t) - 100.0).abs() < 1e-9);
        // Degenerate input does not panic.
        assert!(triangulate(&[[0.0, 0.0], [1.0, 1.0]], &[]).is_empty());
        assert!(triangulate(&[[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]], &[]).is_empty());
    }

    #[test]
    fn holes_are_left_open() {
        // 20 × 20 courtyard building with two 4 × 4 courtyards: area 368.
        let outer = [[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]];
        let holes = vec![
            vec![[4.0, 4.0], [8.0, 4.0], [8.0, 8.0], [4.0, 8.0]],
            vec![[12.0, 12.0], [12.0, 16.0], [16.0, 16.0], [16.0, 12.0]],
        ];
        let t = triangulate(&outer, &holes);
        let pts = all_points(&outer, &holes);
        assert!(
            (area_of(&pts, &t) - 368.0).abs() < 1e-9,
            "{}",
            area_of(&pts, &t)
        );
        // No triangle covers the courtyard centres.
        for c in [[6.0, 6.0], [14.0, 14.0]] {
            assert!(!t.iter().any(|tr| in_triangle(
                c,
                pts[tr[0] as usize],
                pts[tr[1] as usize],
                pts[tr[2] as usize]
            )));
        }
        // All triangles wind counter-clockwise.
        assert!(t.iter().all(|tr| cross(
            pts[tr[0] as usize],
            pts[tr[1] as usize],
            pts[tr[2] as usize]
        ) > 0.0));
    }

    #[test]
    fn section_round_trip() {
        let house = Building {
            kind: BuildingKind::House,
            outline: vec![[0.0, 0.0], [12.0, 0.0], [12.0, 8.0], [0.0, 8.0]],
            holes: vec![],
            base_y: 449.5,
            eave_y: 456.0,
            roof: Roof::Gabled { height_m: 3.0 },
            tags: BuildingTags::default(),
            parts: Default::default(),
        };
        let block = Building {
            kind: BuildingKind::Apartments,
            outline: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            holes: vec![vec![[4.0, 4.0], [4.0, 8.0], [8.0, 8.0]]],
            base_y: 450.0,
            eave_y: 465.0,
            roof: Roof::Flat,
            tags: BuildingTags::default(),
            parts: Default::default(),
        };
        let t = Buildings::from([
            (TileKey { x: 0, z: 0 }, vec![house.clone(), block]),
            (TileKey { x: 3, z: -1 }, vec![]),
        ]);
        let mut b = Vec::new();
        write_buildings(&t, &mut b);
        assert_eq!(read_buildings(&b).unwrap(), t);
        assert!(read_buildings(&b[..b.len() - 2]).is_err());
        // A gabled roof on anything but four points is rejected.
        let bad = Buildings::from([(
            TileKey { x: 0, z: 0 },
            vec![Building {
                outline: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
                ..house
            }],
        )]);
        let mut b = Vec::new();
        write_buildings(&bad, &mut b);
        assert!(read_buildings(&b).unwrap_err().contains("rectangular"));
    }

    #[test]
    fn building_tags_round_trip_sparse_and_forward_compatible() {
        let plain = Building {
            kind: BuildingKind::House,
            outline: vec![[0.0, 0.0], [12.0, 0.0], [12.0, 8.0], [0.0, 8.0]],
            holes: vec![],
            base_y: 449.5,
            eave_y: 456.0,
            roof: Roof::Gabled { height_m: 3.0 },
            tags: BuildingTags::default(),
            parts: Default::default(),
        };
        let full = BuildingTags {
            building_use: Some(BuildingUse::Farmhouse),
            roof_shape: Some(RoofShape::HalfHipped),
            roof_height_m: Some(6.5),
            levels: Some(2),
            roof_levels: Some(1),
            min_height_m: Some(0.0),
            wall: Some(WallMaterial::Timber),
            wall_colour: Some([200, 180, 150]),
            roof_material: Some(RoofMaterial::Slate),
            roof_colour: Some([60, 60, 66]),
            skeleton_roof_m: Some(7.25),
        };
        let tower = BuildingTags {
            roof_shape: Some(RoofShape::Pyramidal),
            roof_height_m: Some(9.0),
            ..Default::default()
        };
        let mut t = Buildings::from([
            (
                TileKey { x: 0, z: 0 },
                vec![
                    plain.clone(),
                    Building {
                        tags: full,
                        ..plain.clone()
                    },
                ],
            ),
            (TileKey { x: 1, z: 0 }, vec![plain.clone()]),
            (
                TileKey { x: 2, z: 0 },
                vec![Building {
                    tags: tower,
                    ..plain.clone()
                }],
            ),
        ]);
        let mut b = Vec::new();
        assert!(write_building_tags(&t, &mut b));
        let recs = read_building_tags(&b).unwrap();
        // Only buildings with tags, only tiles with such buildings.
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[&TileKey { x: 0, z: 0 }], vec![(1, full)]);
        assert_eq!(recs[&TileKey { x: 2, z: 0 }], vec![(0, tower)]);
        // Applied onto tag-less buildings they give the original back.
        let mut bare = t.clone();
        for l in bare.values_mut() {
            for b in l {
                b.tags = BuildingTags::default();
            }
        }
        assert_eq!(apply_building_tags(&mut bare, recs.clone()), 0);
        assert_eq!(bare, t);
        // Records of missing buildings are dropped, not fatal.
        t.remove(&TileKey { x: 2, z: 0 });
        assert_eq!(apply_building_tags(&mut t, recs), 1);
        // No tags: no section.
        let none = Buildings::from([(TileKey { x: 0, z: 0 }, vec![plain.clone()])]);
        assert!(!write_building_tags(&none, &mut Vec::new()));
        // A newer writer's extra field (flag 15, two more bytes) is skipped.
        let mut newer = Vec::new();
        newer.extend(1u32.to_le_bytes());
        newer.extend(1u32.to_le_bytes());
        newer.extend(0i32.to_le_bytes());
        newer.extend(0i32.to_le_bytes());
        newer.extend(1u32.to_le_bytes());
        newer.extend(0u32.to_le_bytes()); // building 0
        newer.push(2 + 1 + 2); // flags, levels, the unknown field
        newer.extend((1u16 << 3 | 1 << 15).to_le_bytes());
        newer.push(4);
        newer.extend([0xAB, 0xCD]);
        let r = read_building_tags(&newer).unwrap();
        assert_eq!(r[&TileKey { x: 0, z: 0 }][0].1.levels, Some(4));
        assert!(read_building_tags(&newer[..newer.len() - 1]).is_err());
        // Unknown codes (a newer shape) read as untagged.
        assert_eq!(RoofShape::from_code(200), None);
    }

    /// An industrial chimney's use (code 14, v8.15) goes through `BTAG`
    /// and back; a reader that does not know a use code reads it as
    /// untagged use (an industrial block).
    #[test]
    fn chimney_use_round_trips_through_btag() {
        let chimney = Building {
            kind: BuildingKind::Industrial,
            outline: vec![[0.0, 0.0], [6.0, 0.0], [6.0, 6.0], [0.0, 6.0]],
            holes: vec![],
            base_y: 100.0,
            eave_y: 172.0,
            roof: Roof::Flat,
            tags: BuildingTags {
                building_use: Some(BuildingUse::Chimney),
                ..Default::default()
            },
            parts: Default::default(),
        };
        let t = Buildings::from([(TileKey { x: 3, z: -1 }, vec![chimney.clone()])]);
        let mut b = Vec::new();
        assert!(write_building_tags(&t, &mut b));
        let recs = read_building_tags(&b).unwrap();
        assert_eq!(
            recs[&TileKey { x: 3, z: -1 }][0].1.building_use,
            Some(BuildingUse::Chimney)
        );
        let mut bare = t.clone();
        bare.get_mut(&TileKey { x: 3, z: -1 }).unwrap()[0].tags = BuildingTags::default();
        assert_eq!(apply_building_tags(&mut bare, recs), 0);
        assert_eq!(bare, t);
        assert_eq!(BuildingUse::from_code(15), None);
    }

    /// Parts (section `BPRT`, v3.26) come back on their buildings with
    /// their own heights, roofs and tags; buildings without parts are left
    /// out; newer part fields are skipped; records of missing buildings
    /// are dropped.
    #[test]
    fn building_parts_round_trip_and_skip_newer_fields() {
        let church = Building {
            kind: BuildingKind::Religious,
            outline: vec![[0.0, 0.0], [30.0, 0.0], [30.0, 12.0], [0.0, 12.0]],
            holes: vec![],
            base_y: 449.5,
            eave_y: 462.0,
            roof: Roof::Gabled { height_m: 6.0 },
            tags: BuildingTags {
                building_use: Some(BuildingUse::Church),
                ..Default::default()
            },
            parts: Default::default(),
        };
        let nave = Building {
            outline: vec![[6.0, 0.0], [30.0, 0.0], [30.0, 12.0], [6.0, 12.0]],
            ..church.clone()
        };
        let tower = Building {
            outline: vec![[0.0, 2.0], [6.0, 2.0], [6.0, 8.0], [0.0, 8.0]],
            eave_y: 480.0,
            roof: Roof::Gabled { height_m: 12.0 },
            tags: BuildingTags {
                roof_shape: Some(RoofShape::Pyramidal),
                roof_height_m: Some(12.0),
                ..Default::default()
            },
            ..church.clone()
        };
        let spire = Building {
            outline: vec![[1.0, 3.0], [5.0, 3.0], [5.0, 7.0], [3.0, 8.0], [1.0, 7.0]],
            roof: Roof::Flat,
            tags: BuildingTags {
                min_height_m: Some(30.5),
                roof_shape: Some(RoofShape::Pyramidal),
                roof_height_m: Some(10.0),
                ..Default::default()
            },
            ..church.clone()
        };
        let with_parts = Building {
            parts: BuildingParts {
                list: vec![nave, tower, spire],
                cover: true,
            },
            ..church.clone()
        };
        let t = Buildings::from([
            (
                TileKey { x: 0, z: 0 },
                vec![church.clone(), with_parts.clone()],
            ),
            (TileKey { x: 5, z: -2 }, vec![church.clone()]),
        ]);
        let mut b = Vec::new();
        assert!(write_building_parts(&t, &mut b));
        let recs = read_building_parts(&b).unwrap();
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[&TileKey { x: 0, z: 0 }].len(), 1);
        assert_eq!(recs[&TileKey { x: 0, z: 0 }][0].0, 1);
        let mut bare = t.clone();
        bare.values_mut()
            .flatten()
            .for_each(|b| b.parts = BuildingParts::default());
        assert_eq!(apply_building_parts(&mut bare, recs.clone()), 0);
        assert_eq!(bare, t);
        assert!(read_building_parts(&b[..b.len() - 1]).is_err());
        // Missing buildings: dropped.
        let mut short = Buildings::from([(TileKey { x: 0, z: 0 }, vec![church.clone()])]);
        assert_eq!(apply_building_parts(&mut short, recs), 1);
        // No parts: no section.
        assert!(!write_building_parts(
            &Buildings::from([(TileKey { x: 0, z: 0 }, vec![church.clone()])]),
            &mut Vec::new()
        ));
        // A newer writer's part with two more bytes after its tags.
        let one = Buildings::from([(
            TileKey { x: 0, z: 0 },
            vec![Building {
                parts: BuildingParts {
                    list: vec![church.clone()],
                    cover: false,
                },
                ..church.clone()
            }],
        )]);
        let mut b = Vec::new();
        write_building_parts(&one, &mut b);
        // version, tiles, x, z, records, index, flags, count, then the length.
        let at = 4 + 4 + 8 + 4 + 4 + 1 + 2;
        let len = u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        b[at..at + 4].copy_from_slice(&(len + 2).to_le_bytes());
        b.extend([0xAB, 0xCD]);
        let r = read_building_parts(&b).unwrap();
        assert_eq!(r[&TileKey { x: 0, z: 0 }][0].1.list[0].tags, church.tags);
        assert!(!r[&TileKey { x: 0, z: 0 }][0].1.cover);
        // An unknown layout is an error the package reader skips.
        let mut v2 = b.clone();
        v2[..4].copy_from_slice(&2u32.to_le_bytes());
        assert!(
            read_building_parts(&v2)
                .unwrap_err()
                .contains("not supported")
        );
    }

    #[test]
    fn osm_values_map_to_shapes_uses_and_materials() {
        assert_eq!(RoofShape::from_osm("hipped"), Some(RoofShape::Hipped));
        assert_eq!(
            RoofShape::from_osm("half-hipped"),
            Some(RoofShape::HalfHipped)
        );
        assert_eq!(
            RoofShape::from_osm("side_hipped"),
            Some(RoofShape::HalfHipped)
        );
        assert_eq!(RoofShape::from_osm("saltbox"), Some(RoofShape::Gabled));
        assert_eq!(RoofShape::from_osm("onion"), Some(RoofShape::Pyramidal));
        assert_eq!(RoofShape::from_osm("lean_to"), Some(RoofShape::Skillion));
        assert_eq!(RoofShape::from_osm("cylinder"), None);
        assert!(!RoofShape::Flat.is_pitched() && RoofShape::Mansard.is_pitched());
        for s in RoofShape::ALL {
            assert_eq!(RoofShape::from_code(*s as u8), Some(*s));
            assert_eq!(RoofShape::from_name(s.name()), Some(*s));
        }
        assert_eq!(BuildingUse::from_osm("barn"), Some(BuildingUse::Barn));
        assert_eq!(BuildingUse::from_osm("carport"), Some(BuildingUse::Canopy));
        assert_eq!(BuildingUse::from_osm("chimney"), Some(BuildingUse::Chimney));
        assert_eq!(BuildingUse::from_code(14), Some(BuildingUse::Chimney));
        assert_eq!(BuildingUse::Chimney.name(), "chimney");
        assert_eq!(BuildingUse::from_osm("house"), None);
        assert_eq!(WallMaterial::from_osm("wood"), Some(WallMaterial::Timber));
        assert_eq!(
            WallMaterial::from_osm("sandstone"),
            Some(WallMaterial::Stone)
        );
        assert_eq!(WallMaterial::from_osm("unobtainium"), None);
        assert_eq!(
            RoofMaterial::from_osm("roof_tiles"),
            Some(RoofMaterial::Tiles)
        );
        assert_eq!(RoofMaterial::from_osm("eternit"), Some(RoofMaterial::Slate));
        assert_eq!(
            RoofMaterial::from_osm("tar_paper"),
            Some(RoofMaterial::Concrete)
        );
    }

    /// The buildings with parts and the pitched roofs over polygons of a
    /// package, for picking scene positions (not run by default):
    /// `OCW_PACKAGE=data/pilot/liechtenstein.ocwpkg cargo test -p ocw-world
    /// --lib list_building_parts -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a world package"]
    fn list_building_parts() {
        let path = std::env::var("OCW_PACKAGE").expect("OCW_PACKAGE");
        let p = crate::WorldPackage::from_bytes(&std::fs::read(path).unwrap()).unwrap();
        let proj = p.projection();
        let (mut skeleton, mut parts, mut covered) = (0, 0, 0);
        for list in p.buildings.as_ref().unwrap().values() {
            for b in list {
                skeleton += usize::from(b.tags.skeleton_roof_m.is_some());
                if b.parts.is_empty() {
                    continue;
                }
                parts += 1;
                covered += usize::from(b.parts.cover);
                let n = b.outline.len() as f32;
                let c = b
                    .outline
                    .iter()
                    .fold([0.0, 0.0], |a, q| [a[0] + q[0] / n, a[1] + q[1] / n]);
                let (lat, lon) = proj.unproject([f64::from(c[0]), f64::from(c[1])]);
                let top = b
                    .parts
                    .list
                    .iter()
                    .map(|q| q.eave_y)
                    .fold(f32::MIN, f32::max);
                println!(
                    "parts {:>2} cover {} {:?} {:?} at {:.0},{:.0} ({lat:.5}, {lon:.5}) base {:.0} top eave {:.0}",
                    b.parts.list.len(),
                    b.parts.cover,
                    b.kind,
                    b.tags.building_use,
                    c[0],
                    c[1],
                    b.base_y,
                    top
                );
            }
        }
        println!(
            "{skeleton} pitched roofs over polygons, {parts} buildings with parts ({covered} covered)"
        );
    }
}
