//! Sparse detail on the dry side of fitted water. Use the same chunk,
//! draw and clearance paths as the verges. A filled bank never needs
//! a second mesh or another set of world objects.

use ocw_world::bridges::Bridge;
use ocw_world::geo::Projection;
use ocw_world::road_clear::PlantShape;
use ocw_world::water_detail::{Cell, Ends, Surface, Vertex, WaterTile};

use super::*;

const REACH: f32 = 0.5;

/// The upwards triangle winds clockwise in (x,z). Its bank normal is
/// the left perpendicular of the directed edge. A wet face sometimes
/// has a chord at zero depth too. The dry-ground test below rejects it.
fn edges<'a>(
    water: &'a WaterTile,
    cell: &'a Cell,
) -> impl Iterator<Item = (Surface, Vertex, Vertex)> + 'a {
    cell.faces
        .iter()
        .filter(|f| f.surface != Surface::Bank)
        .flat_map(|f| {
            let v = f.indices.map(|i| water.vertices[i as usize]);
            (0..3).filter_map(move |i| {
                let (a, b) = (v[i], v[(i + 1) % 3]);
                (a.shore_m == 0. && b.shore_m == 0.).then_some((f.surface, a, b))
            })
        })
}

pub(super) fn mark(ground: &TileGround, n: u32, near: &mut [bool]) {
    let Some(water) = ground.banks() else { return };
    let step = water.size_m / n as f32;
    let chunk = water.size_m / CHUNKS as f32;
    let range = |i: u32| {
        let lo = ((i as f32 * step - REACH) / chunk) as u32;
        let hi = (((i + 1) as f32 * step + REACH) / chunk) as u32;
        lo..=hi.min(CHUNKS - 1)
    };
    for (&id, cell) in &water.cells {
        if edges(water, cell).next().is_none() {
            continue;
        }
        // An edge and its stones can belong to different chunks.
        for z in range(id / n) {
            for x in range(id % n) {
                near[(z * CHUNKS + x) as usize] = true;
            }
        }
    }
}

// Positive where the tangent turns towards this bank. The inner
// side of a bend gets more gravel. A quiet margin favours reeds.
fn inside(a: Vec2, b: Vec2, along: Vec2) -> f32 {
    if a.length_squared().min(b.length_squared()) < 1e-6 {
        return 0.;
    }
    let turn = (b.normalize() - a.normalize()).dot(along.perp());
    (turn * (a + b).dot(along).signum() * 5.).clamp(-1., 1.)
}

fn kind(pond: bool, bend: f32, slow: bool, roll: f32) -> Kind {
    if roll < 0.055 {
        Kind::Rock
    } else if roll < (if pond { 0.30 } else { 0.66 + 0.25 * bend }) {
        if roll < 0.24 {
            Kind::Pebble
        } else {
            Kind::Gravel
        }
    } else if slow && roll > 0.59 {
        Kind::Stalks
    } else {
        Kind::Tuft
    }
}

// A candidate is selected by shoreline position alone. Chunk clipping,
// quality and clearance only remove candidates, never move them.
struct Site {
    at: Vec2,
    level: f32,
    kind: Kind,
    size: f32,
    yaw: f32,
    shade: f32,
}

fn sites(
    surface: Surface,
    a: Vertex,
    b: Vertex,
    anchor: [f64; 2],
    p: &Params,
) -> impl Iterator<Item = Site> {
    let from = Vec2::new(a.bed[0], a.bed[2]);
    let delta = Vec2::new(b.bed[0], b.bed[2]) - from;
    let tangent = delta.normalize_or_zero();
    let (u, v) = (Vec2::from(a.flow), Vec2::from(b.flow));
    let bend = inside(u, v, tangent);
    let slow = u.length_squared().max(v.length_squared()) < 0.09;
    let pond = surface == Surface::Pond;
    let length = delta.length();
    let slots = length.ceil().min(16.) as u32;
    // Weight each slot by the length it owns. Extra vertices where a
    // line crosses a cell do not mean extra plants.
    let chance = (if pond { 0.72 } else { 0.48 }) * length / slots.max(1) as f32;
    (0..slots).filter_map(move |i| {
        let mid = from + delta * ((i as f32 + 0.5) / slots as f32);
        let x = ((anchor[0] + f64::from(mid.x)) * 100.).round() as i64;
        let z = ((anchor[1] + f64::from(mid.y)) * 100.).round() as i64;
        let rand = |seed: u64| h01(x, z, 0x7761_7465_7200 + seed);
        if rand(0) >= chance * p.density {
            return None;
        }
        let kind = kind(pond, bend, slow, rand(1));
        let (lo, hi) = kind.size();
        // Even a rock's full footprint must fit a narrow dry margin.
        let limit = if kind == Kind::Rock { 0.23 } else { 0.52 };
        let size = lo + (hi.min(limit) - lo) * rand(2);
        if (p.standing && kind.reach(size) == 0.) || (p.snow && kind.small()) {
            return None;
        }
        let reach = kind.reach(size).max(size.min(0.10));
        let offset = (0.16 + 0.16 * rand(3) + 0.32 * reach).min(REACH);
        let t = (i as f32 + 0.1 + 0.8 * rand(4)) / slots as f32;
        Some(Site {
            at: from + delta * t + tangent.perp() * offset,
            level: a.level + (b.level - a.level) * t,
            kind,
            size,
            yaw: std::f32::consts::TAU * rand(6),
            shade: rand(5),
        })
    })
}

struct Bank<'a> {
    ctx: &'a Ctx<'a>,
    rect: [f64; 4],
    origin: [f64; 2],
    water: &'a WaterTile,
    decks: &'a [&'a Bridge],
    region: FloraRegion,
    ends: Ends,
}

impl Bank<'_> {
    fn dry(&self, q: Vec2) -> Option<f32> {
        self.water
            .sample(self.ctx.pkg.samples as usize, q.x, q.y)
            .filter(|s| s.level.is_none())
            .map(|s| s.bed)
    }

    fn settle(&self, site: Site) -> Option<Bit> {
        let ctx = self.ctx;
        let Site {
            at: q,
            level,
            kind,
            size,
            yaw,
            shade,
        } = site;
        let (x, z) = (
            self.origin[0] + f64::from(q.x),
            self.origin[1] + f64::from(q.y),
        );
        let [lo, top, hi, bottom] = self.rect;
        if x < lo || x >= hi || z < top || z >= bottom || !(ctx.keep)(x, z) {
            return None;
        }
        // Fewer towards a stream's end, none where the plain ribbon begins.
        let thin = h01(
            (x * 100.).round() as i64,
            (z * 100.).round() as i64,
            0x656e_6473,
        );
        if thin >= self.ends.shows(q.x, q.y) {
            return None;
        }
        let mut y = self.dry(q)?;
        if (y - level).abs() > 0.25 {
            return None;
        }
        let class = ctx
            .pkg
            .landuse
            .as_ref()
            .and_then(|lu| lu.class_at(f64::from(self.water.size_m), x, z))
            .unwrap_or_default();
        if matches!(
            class,
            LandClass::Commercial
                | LandClass::Industrial
                | LandClass::Residential
                | LandClass::Glacier
        ) {
            return None;
        }
        let reach = kind.reach(size).max(size.min(0.10));
        if kind == Kind::Rock {
            // Sink to the lowest support. A rock reaching over the
            // water or a cut does not belong at this candidate.
            for i in 0..8 {
                let v = Vec2::from_angle(i as f32 * std::f32::consts::FRAC_PI_4);
                y = y.min(self.dry(q + v * reach)?);
            }
        }
        let pos = Vec3::new(x as f32, y, z as f32);
        let roads = ctx.roads?;
        if roads.near([x, z], 1.5 + f64::from(reach))
            || !roads.clear(
                [x, f64::from(y), z],
                &PlantShape::hedge(f64::from(size), f64::from(reach)),
            )
            || ctx.solid.top_at(x, z).is_some()
            || crate::bridges::on_deck(self.decks, pos.to_array())
        {
            return None;
        }
        // No stones balanced on a steep face or spanning a narrow inlet.
        let d = reach.clamp(0.06, 0.22);
        let hx = self.dry(q - Vec2::X * d)? - self.dry(q + Vec2::X * d)?;
        let hz = self.dry(q - Vec2::Y * d)? - self.dry(q + Vec2::Y * d)?;
        let normal = Vec3::new(hx, 2. * d, hz).normalize();
        if normal.y < 0.8 {
            return None;
        }
        let place = Place {
            region: self.region,
            class,
            alt_m: f64::from(y),
            broadleaf: 0.,
            surface: RoadSurface::Gravel,
            sidewalk: false,
        };
        let fx = SeasonFx::of(ctx.season, place.alt_m);
        if fx.snow >= 0.5 && kind.small() {
            return None;
        }
        // Stalks with living grass's seasonal colour at slow margins.
        let tint = if kind == Kind::Stalks {
            Kind::Tuft
        } else {
            kind
        };
        let mut rgb = colour(tint, &place, &fx, shade);
        if matches!(kind, Kind::Pebble | Kind::Gravel | Kind::Rock) {
            rgb = rgb.map(|c| c * 0.68);
        }
        Some(Bit {
            kind,
            pos,
            size,
            yaw,
            normal,
            colour: rgb,
            road: false,
            plant: None,
            bloom: 0.,
            ring: [[0.; 3]; RING],
        })
    }
}

pub(super) fn scatter(
    ctx: &Ctx,
    rect: [f64; 4],
    p: &Params,
    decks: &[&Bridge],
    out: &mut Vec<Bit>,
) {
    let Some(water) = ctx.ground.banks() else {
        return;
    };
    let pkg = ctx.pkg;
    let origin = ctx.key.origin(f64::from(water.size_m));
    let n = pkg.samples - 1;
    let step = f64::from(water.size_m) / f64::from(n);
    let extent = |i: usize| {
        let index = |v: f64| (((v - origin[i]) / step).floor() as u32).min(n - 1);
        index(rect[i] - f64::from(REACH))..=index(rect[i + 2] + f64::from(REACH))
    };
    let cols = extent(0);
    // UTM coordinates identify the same position after a frame shift
    // and when a client first enters the region from another tile.
    let anchor = match pkg.projection() {
        Projection::Utm(f) => [origin[0] + f.easting0, origin[1] - f.northing0],
        Projection::Local(_) => origin,
    };
    let bank = Bank {
        ctx,
        rect,
        origin,
        water,
        decks,
        region: FloraRegion::at(pkg.origin.0, pkg.origin.1),
        ends: water.ends(),
    };
    for row in extent(1) {
        let base = row * n;
        for (_, cell) in water.cells.range(base + cols.start()..=base + cols.end()) {
            for (surface, a, b) in edges(water, cell) {
                out.extend(sites(surface, a, b, anchor, p).filter_map(|q| bank.settle(q)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gravel_favours_the_inside_of_a_turn_in_either_direction() {
        let a = Vec2::X;
        let b = Vec2::new(1., 0.15);
        let inner = inside(a, b, Vec2::X);
        let outer = inside(b, a, Vec2::NEG_X);
        assert!(inner > 0. && outer < 0.);
        assert_eq!(inner, inside(-a, -b, Vec2::X));
        assert_eq!(inside(a, Vec2::ZERO, Vec2::X), 0.);
        assert_eq!(kind(false, inner, false, 0.68), Kind::Gravel);
        assert_eq!(kind(false, outer, false, 0.68), Kind::Tuft);
    }
}
