//! The status line's small symbols (spec 3.2 *The status line*, H1): the
//! game's own icons, drawn in code like the heart and the damage icons –
//! signed-distance capsules, rings, discs and triangles, with holes,
//! rasterised to white masks the HUD tints (plain RGBA8 images, so the same
//! on every platform, WebGPU and WebGL 2; never an emoji font).
//!
//! Each icon is [`ICON`] UI px square, drawn at [`TEXELS`] texels per px.
//! The wind arrow points up (ahead) and is turned by the HUD
//! ([`crate::status_line::wind_arrow_deg`]).

use bevy::prelude::*;

use crate::damage_icon::Shape;

/// An icon's side (UI px).
pub const ICON: f32 = 18.0;
/// Texels per UI px.
pub const TEXELS: f32 = 2.0;

/// The status line's icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    /// The gradient: a mountain.
    Grade,
    /// The cadence: a chainring with its crank.
    Cadence,
    /// The ride time: a stopwatch.
    Time,
    /// Climbed: an arrow up over a ground line.
    Climbed,
    /// The distance ridden: a two-headed arrow.
    Distance,
    /// To go: the finish flag.
    ToGo,
    /// The road name: a road in perspective.
    Road,
    Sun,
    Moon,
    /// Sun (or moon) behind a cloud.
    Fair,
    FairNight,
    Cloud,
    Rain,
    Snow,
    Fog,
    Thunder,
    /// The wind: an arrow pointing up (turned by the HUD).
    Wind,
    /// The navi's fields (spec 3.2 H2): the speed (a speedometer) …
    Speed,
    /// … the power (a lightning bolt) …
    Power,
    /// … the heart rate (a heart) …
    Heart,
    /// … the energy (a flame) …
    Energy,
    /// … and the clock (a clock face).
    Clock,
}

impl Icon {
    pub const ALL: [Icon; 22] = [
        Icon::Grade,
        Icon::Cadence,
        Icon::Time,
        Icon::Climbed,
        Icon::Distance,
        Icon::ToGo,
        Icon::Road,
        Icon::Sun,
        Icon::Moon,
        Icon::Fair,
        Icon::FairNight,
        Icon::Cloud,
        Icon::Rain,
        Icon::Snow,
        Icon::Fog,
        Icon::Thunder,
        Icon::Wind,
        Icon::Speed,
        Icon::Power,
        Icon::Heart,
        Icon::Energy,
        Icon::Clock,
    ];
}

/// A filled triangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tri(pub Vec2, pub Vec2, pub Vec2);

impl Tri {
    /// Signed distance from `p` (negative inside; Inigo Quilez's).
    pub fn distance(self, p: Vec2) -> f32 {
        let Tri(a, b, c) = self;
        let (e0, e1, e2) = (b - a, c - b, a - c);
        let (v0, v1, v2) = (p - a, p - b, p - c);
        let pq =
            |v: Vec2, e: Vec2| v - e * (v.dot(e) / e.length_squared().max(1e-6)).clamp(0.0, 1.0);
        let (pq0, pq1, pq2) = (pq(v0, e0), pq(v1, e1), pq(v2, e2));
        let s = (e0.x * e2.y - e0.y * e2.x).signum();
        let d = [
            (pq0.length_squared(), s * (v0.x * e0.y - v0.y * e0.x)),
            (pq1.length_squared(), s * (v1.x * e1.y - v1.y * e1.x)),
            (pq2.length_squared(), s * (v2.x * e2.y - v2.y * e2.x)),
        ];
        let dist = d.iter().map(|x| x.0).fold(f32::MAX, f32::min).sqrt();
        let inside = d.iter().map(|x| x.1).fold(f32::MAX, f32::min);
        -dist * inside.signum()
    }
}

/// A piece of ink: one of the damage icons' shapes or a triangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ink {
    S(Shape),
    T(Tri),
}

impl Ink {
    fn distance(self, p: Vec2) -> f32 {
        match self {
            Ink::S(s) => s.distance(p),
            Ink::T(t) => t.distance(p),
        }
    }
}

/// An icon's drawing: what is inked, the holes cut out of it, and what is
/// drawn over it (not cut).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drawing {
    pub ink: Vec<Ink>,
    pub holes: Vec<Ink>,
    pub over: Vec<Ink>,
}

impl Drawing {
    /// Signed distance (negative inside the ink and outside every hole).
    pub fn distance(&self, p: Vec2) -> f32 {
        let ink = self
            .ink
            .iter()
            .map(|s| s.distance(p))
            .fold(f32::MAX, f32::min);
        let hole = self
            .holes
            .iter()
            .map(|s| s.distance(p))
            .fold(f32::MAX, f32::min);
        let over = self
            .over
            .iter()
            .map(|s| s.distance(p))
            .fold(f32::MAX, f32::min);
        ink.max(-hole).min(over)
    }

    pub fn covers(&self, p: Vec2) -> bool {
        self.distance(p) <= 0.0
    }

    /// `other`'s ink drawn over this (not cut by this one's holes).
    fn add(mut self, other: Drawing) -> Self {
        self.over.extend(other.ink);
        self.over.extend(other.over);
        self
    }
}

pub(crate) fn cap(a: [f32; 2], b: [f32; 2], r: f32) -> Ink {
    Ink::S(Shape::Capsule(Vec2::from(a), Vec2::from(b), r))
}
pub(crate) fn disc(c: [f32; 2], r: f32) -> Ink {
    Ink::S(Shape::Disc(Vec2::from(c), r))
}
pub(crate) fn ring(c: [f32; 2], inner: f32, outer: f32) -> Ink {
    Ink::S(Shape::Ring(Vec2::from(c), inner, outer))
}
pub(crate) fn tri(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> Ink {
    Ink::T(Tri(Vec2::from(a), Vec2::from(b), Vec2::from(c)))
}
/// A filled rectangle as two triangles.
fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> [Ink; 2] {
    [
        tri([x0, y0], [x1, y0], [x1, y1]),
        tri([x0, y0], [x1, y1], [x0, y1]),
    ]
}

/// A cloud, its bottom at `y` (icon px).
fn cloud(dx: f32, y: f32, k: f32) -> Vec<Ink> {
    let at = |x: f32, yy: f32| [dx + x * k, y - yy * k];
    vec![
        disc(at(5.6, 3.6), 3.4 * k),
        disc(at(9.6, 6.6), 4.6 * k),
        disc(at(13.2, 3.9), 3.3 * k),
        cap(at(4.4, 2.0), at(14.2, 2.0), 2.0 * k),
    ]
}

/// The same cloud grown by `by` px: the gap cut out of what is behind it.
fn cloud_gap(dx: f32, y: f32, k: f32, by: f32) -> Vec<Ink> {
    cloud(dx, y, k)
        .into_iter()
        .map(|i| match i {
            Ink::S(Shape::Disc(c, r)) => Ink::S(Shape::Disc(c, r + by)),
            Ink::S(Shape::Capsule(a, b, r)) => Ink::S(Shape::Capsule(a, b, r + by)),
            other => other,
        })
        .collect()
}

fn sun(c: [f32; 2], r: f32, rays: f32) -> Vec<Ink> {
    let mut v = vec![disc(c, r)];
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        let d = Vec2::new(a.cos(), a.sin());
        let p = Vec2::from(c);
        v.push(Ink::S(Shape::Capsule(
            p + d * (r + 1.6),
            p + d * (r + 1.6 + rays),
            0.75,
        )));
    }
    v
}

fn moon(c: [f32; 2], r: f32) -> Drawing {
    Drawing {
        ink: vec![disc(c, r)],
        holes: vec![disc([c[0] + r * 0.55, c[1] - r * 0.35], r * 0.85)],
        over: Vec::new(),
    }
}

/// The drawing of an icon (icon px, y down, [`ICON`] square).
pub fn drawing(icon: Icon) -> Drawing {
    let ink = |v: Vec<Ink>| Drawing {
        ink: v,
        ..Default::default()
    };
    match icon {
        // Two peaks, the higher one in front.
        Icon::Grade => ink(vec![
            tri([7.5, 16.5], [12.6, 7.4], [17.4, 16.5]),
            tri([0.6, 16.5], [6.6, 3.2], [12.8, 16.5]),
        ]),
        Icon::Cadence => ink(vec![
            ring([7.6, 9.0], 3.9, 5.9),
            disc([7.6, 9.0], 1.5),
            cap([7.6, 9.0], [13.4, 14.4], 1.25),
            cap([11.0, 15.4], [15.6, 15.4], 1.2),
        ]),
        Icon::Time => ink(vec![
            ring([9.0, 10.4], 5.4, 7.0),
            cap([9.0, 10.4], [9.0, 6.4], 1.0),
            cap([9.0, 10.4], [11.6, 12.0], 0.9),
            cap([6.8, 1.6], [11.2, 1.6], 1.1),
            cap([9.0, 1.8], [9.0, 3.6], 1.0),
            cap([14.3, 4.0], [15.4, 2.9], 0.9),
        ]),
        Icon::Climbed => ink(vec![
            cap([9.0, 14.0], [9.0, 3.2], 1.3),
            cap([9.0, 2.6], [4.4, 7.2], 1.3),
            cap([9.0, 2.6], [13.6, 7.2], 1.3),
            cap([2.0, 16.6], [16.0, 16.6], 1.0),
        ]),
        Icon::Distance => ink(vec![
            cap([2.2, 9.0], [15.8, 9.0], 1.2),
            cap([1.8, 9.0], [5.6, 5.2], 1.2),
            cap([1.8, 9.0], [5.6, 12.8], 1.2),
            cap([16.2, 9.0], [12.4, 5.2], 1.2),
            cap([16.2, 9.0], [12.4, 12.8], 1.2),
        ]),
        // A pole and a chequered flag (three by two squares, outlined).
        Icon::ToGo => {
            let (x0, y0, w, h) = (4.6, 1.8, 12.0, 8.4);
            let (cw, ch) = (w / 3.0, h / 2.0);
            let mut v = vec![
                cap([3.4, 1.6], [3.4, 16.4], 1.0),
                cap([x0, y0], [x0 + w, y0], 0.45),
                cap([x0 + w, y0], [x0 + w, y0 + h], 0.45),
                cap([x0 + w, y0 + h], [x0, y0 + h], 0.45),
            ];
            for (cx, cy) in [(0.0, 0.0), (2.0, 0.0), (1.0, 1.0)] {
                v.extend(rect(
                    x0 + cx * cw,
                    y0 + cy * ch,
                    x0 + (cx + 1.0) * cw,
                    y0 + (cy + 1.0) * ch,
                ));
            }
            ink(v)
        }
        Icon::Road => ink(vec![
            cap([1.8, 16.6], [6.8, 1.6], 1.1),
            cap([16.2, 16.6], [11.2, 1.6], 1.1),
            cap([9.0, 16.4], [9.0, 12.8], 0.95),
            cap([9.0, 9.8], [9.0, 7.4], 0.8),
            cap([9.0, 4.6], [9.0, 3.0], 0.65),
        ]),
        Icon::Sun => ink(sun([9.0, 9.0], 3.8, 2.2)),
        Icon::Moon => moon([8.4, 9.4], 6.6),
        Icon::Fair => Drawing {
            ink: sun([7.2, 7.2], 3.0, 1.3),
            holes: cloud_gap(1.0, 17.0, 0.95, 1.4),
            over: Vec::new(),
        }
        .add(ink(cloud(1.0, 17.0, 0.95))),
        Icon::FairNight => {
            let mut m = moon([7.0, 6.8], 5.2);
            m.holes.extend(cloud_gap(1.0, 17.0, 0.95, 1.4));
            m.add(ink(cloud(1.0, 17.0, 0.95)))
        }
        Icon::Cloud => ink(cloud(0.0, 14.6, 1.0)),
        Icon::Rain => {
            let mut v = cloud(0.7, 11.8, 0.92);
            for x in [5.0f32, 9.0, 13.0] {
                v.push(cap([x, 13.6], [x - 1.4, 16.8], 0.85));
            }
            ink(v)
        }
        Icon::Snow => {
            let mut v = cloud(0.7, 11.8, 0.92);
            for (x, y) in [(4.6f32, 14.6f32), (9.0, 15.6), (13.4, 14.6)] {
                v.push(cap([x - 1.3, y], [x + 1.3, y], 0.6));
                v.push(cap([x - 0.7, y - 1.15], [x + 0.7, y + 1.15], 0.6));
                v.push(cap([x + 0.7, y - 1.15], [x - 0.7, y + 1.15], 0.6));
            }
            ink(v)
        }
        Icon::Fog => ink(vec![
            cap([2.0, 4.6], [14.0, 4.6], 1.0),
            cap([4.0, 8.2], [16.0, 8.2], 1.0),
            cap([2.0, 11.8], [14.0, 11.8], 1.0),
            cap([4.0, 15.4], [16.0, 15.4], 1.0),
        ]),
        Icon::Thunder => {
            let mut v = cloud(0.7, 11.6, 0.92);
            v.push(tri([10.4, 10.2], [6.0, 14.6], [9.4, 14.6]));
            v.push(tri([9.8, 13.0], [8.4, 17.2], [12.6, 13.0]));
            ink(v)
        }
        Icon::Wind => ink(vec![
            cap([9.0, 15.8], [9.0, 7.0], 1.6),
            tri([9.0, 0.8], [3.2, 8.4], [14.8, 8.4]),
        ]),
        // The upper part of a dial, its needle to the right of the top.
        Icon::Speed => Drawing {
            ink: vec![ring([9.0, 11.6], 5.6, 7.4)],
            holes: rect(0.0, 12.6, 18.0, 18.0).to_vec(),
            over: vec![
                cap([9.0, 11.6], [12.8, 6.4], 1.1),
                disc([9.0, 11.6], 1.8),
                cap([3.0, 15.2], [15.0, 15.2], 0.9),
            ],
        },
        Icon::Power => ink(vec![
            tri([11.6, 1.0], [3.6, 10.4], [9.6, 10.4]),
            tri([8.4, 7.6], [14.4, 7.6], [6.4, 17.0]),
        ]),
        Icon::Heart => ink(vec![
            disc([5.8, 6.6], 3.9),
            disc([12.2, 6.6], 3.9),
            tri([2.0, 7.8], [16.0, 7.8], [9.0, 15.8]),
        ]),
        Icon::Energy => Drawing {
            ink: vec![
                disc([9.0, 11.6], 5.2),
                tri([3.9, 10.6], [14.1, 10.6], [9.6, 1.0]),
            ],
            holes: vec![
                disc([9.0, 13.2], 2.4),
                tri([6.8, 12.6], [11.2, 12.6], [9.4, 7.4]),
            ],
            over: Vec::new(),
        },
        Icon::Clock => ink(vec![
            ring([9.0, 9.0], 6.0, 7.6),
            cap([9.0, 9.0], [9.0, 4.4], 1.0),
            cap([9.0, 9.0], [12.6, 9.0], 1.0),
            disc([9.0, 9.0], 1.3),
        ]),
    }
}

/// The mask of a drawing: white RGBA8 with the coverage as alpha, row-major
/// from the top, `(ICON × TEXELS)²` texels.
pub fn mask(d: &Drawing) -> (UVec2, Vec<u8>) {
    mask_at(d, TEXELS)
}

/// [`mask`] with `texels` texels per icon px.
pub(crate) fn mask_at(d: &Drawing, texels: f32) -> (UVec2, Vec<u8>) {
    let n = (ICON * texels).round() as u32;
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / texels;
            let a = (0.5 - d.distance(p) * texels).clamp(0.0, 1.0);
            out.extend_from_slice(&[255, 255, 255, (a * 255.0).round() as u8]);
        }
    }
    (UVec2::splat(n), out)
}

pub(crate) fn image(dim: UVec2, data: Vec<u8>) -> Image {
    use bevy::asset::RenderAssetUsages;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    Image::new(
        Extent3d {
            width: dim.x,
            height: dim.y,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    )
}

/// An icon's image for the UI.
pub fn icon_image(icon: Icon) -> Image {
    let (dim, data) = mask(&drawing(icon));
    image(dim, data)
}

/// The whole bike of the damage icon in one mask (the status line shows
/// it in one colour).
pub fn bike_image() -> Image {
    use crate::damage_icon::{BIKE_ICON, BIKE_LAYERS, bike_shapes, mask_image};
    let shapes: Vec<Shape> = BIKE_LAYERS.into_iter().flat_map(bike_shapes).collect();
    mask_image(&shapes, BIKE_ICON)
}

/// The rider of the damage icon.
pub fn rider_image() -> Image {
    use crate::damage_icon::{RIDER_ICON, mask_image, rider_shapes};
    mask_image(&rider_shapes(), RIDER_ICON)
}

/// The icons' images (made at startup; absent without an asset server).
#[derive(Resource, Debug, Clone)]
pub struct HudIcons {
    pub icons: Vec<(Icon, Handle<Image>)>,
    pub rider: Handle<Image>,
    pub bike: Handle<Image>,
}

impl HudIcons {
    pub fn get(&self, icon: Icon) -> Option<&Handle<Image>> {
        self.icons.iter().find(|(i, _)| *i == icon).map(|(_, h)| h)
    }
}

pub(crate) fn make_icons(mut commands: Commands, images: Option<ResMut<Assets<Image>>>) {
    let Some(mut images) = images else { return };
    let icons = Icon::ALL
        .into_iter()
        .map(|i| (i, images.add(icon_image(i))))
        .collect();
    commands.insert_resource(HudIcons {
        icons,
        rider: images.add(rider_image()),
        bike: images.add(bike_image()),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn share(d: &Drawing) -> f32 {
        let (dim, data) = mask(d);
        data.chunks(4).filter(|p| p[3] > 128).count() as f32 / (dim.x * dim.y) as f32
    }

    /// Every icon draws something inside its box (nothing on the border),
    /// neither a speck nor a filled square, and no two look the same.
    #[test]
    fn every_icon_is_drawn_inside_its_box_and_differs() {
        let mut seen: Vec<(Icon, Vec<u8>)> = Vec::new();
        let mut touching = Vec::new();
        for icon in Icon::ALL {
            let d = drawing(icon);
            let s = share(&d);
            assert!((0.08..0.6).contains(&s), "{icon:?}: {s}");
            let (dim, data) = mask(&d);
            for (i, p) in data.chunks(4).enumerate() {
                let (x, y) = (i as u32 % dim.x, i as u32 / dim.x);
                let border = x == 0 || y == 0 || x == dim.x - 1 || y == dim.y - 1;
                if border && p[3] >= 128 {
                    touching.push(format!("{icon:?} at {x},{y}"));
                }
            }
            for (other, o) in &seen {
                let diff = data
                    .chunks(4)
                    .zip(o.chunks(4))
                    .filter(|(a, b)| (a[3] > 128) != (b[3] > 128))
                    .count();
                assert!(diff > 20, "{icon:?} looks like {other:?}");
            }
            seen.push((icon, data));
        }
        assert!(
            touching.is_empty(),
            "icons touch their border: {touching:?}"
        );
    }

    /// The triangle's distance: inside negative, outside positive, zero on
    /// the edge.
    #[test]
    fn triangles_have_signed_distances() {
        let t = Tri(Vec2::ZERO, Vec2::new(10.0, 0.0), Vec2::new(0.0, 10.0));
        assert!(t.distance(Vec2::new(2.0, 2.0)) < -1.9);
        assert!((t.distance(Vec2::new(5.0, -3.0)) - 3.0).abs() < 1e-4);
        assert!(t.distance(Vec2::new(5.0, 0.0)).abs() < 1e-4);
        // The other winding gives the same.
        let u = Tri(Vec2::ZERO, Vec2::new(0.0, 10.0), Vec2::new(10.0, 0.0));
        assert!((u.distance(Vec2::new(2.0, 2.0)) - t.distance(Vec2::new(2.0, 2.0))).abs() < 1e-4);
    }

    /// The pictures say what they are: the mountain's peak at the top and
    /// its foot wide, the flag chequered, the moon a crescent, the wind
    /// arrow's head up, the sun behind the cloud cut free.
    #[test]
    fn the_icons_read_as_what_they_show() {
        let g = drawing(Icon::Grade);
        assert!(g.covers(Vec2::new(6.6, 4.5)) && g.covers(Vec2::new(2.0, 16.0)));
        assert!(!g.covers(Vec2::new(1.5, 4.0)));
        let f = drawing(Icon::ToGo);
        let (cw, ch) = (4.0, 4.2);
        assert!(
            f.covers(Vec2::new(4.6 + cw * 0.5, 1.8 + ch * 0.5)),
            "black square"
        );
        assert!(
            !f.covers(Vec2::new(4.6 + cw * 1.5, 1.8 + ch * 0.5)),
            "white square"
        );
        let m = drawing(Icon::Moon);
        assert!(m.covers(Vec2::new(3.0, 11.0)) && !m.covers(Vec2::new(11.0, 7.0)));
        let w = drawing(Icon::Wind);
        assert!(w.covers(Vec2::new(9.0, 3.0)) && !w.covers(Vec2::new(3.5, 15.0)));
        // Fair: a gap between the sun's rays and the cloud.
        let fair = drawing(Icon::Fair);
        let plain = Drawing {
            ink: sun([6.6, 6.6], 3.0, 1.6),
            ..Default::default()
        };
        assert!(share(&fair) > share(&plain));
        let cut = Drawing {
            ink: sun([6.6, 6.6], 3.0, 1.6),
            holes: cloud_gap(1.6, 17.0, 1.0, 1.4),
            ..Default::default()
        };
        assert!(share(&cut) < share(&plain), "the cloud cuts the sun");
    }
}
