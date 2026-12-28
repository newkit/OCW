//! The pictures of the start room's list (spec 3.2.8): drawn in code like
//! the status line's symbols ([`crate::hud_icons`]), white masks the menu
//! tints. An object on the room's wall has the same picture as its row.

use bevy::prelude::*;

use crate::hud_icons::{Drawing, Ink, cap, disc, image, mask_at, ring, tri};

/// A row's picture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum RowIcon {
    /// *Ride again*: a turning arrow.
    Again,
    /// *Where to ride*: a globe.
    Globe,
    /// *Open rooms*: an open door.
    Door,
    /// *Planned rides*: a calendar sheet.
    Calendar,
    /// *Workshop*: a bike.
    Bike,
    /// *Trainer & sensors*: radio waves.
    Trainer,
    /// *Join with a link*: two links of a chain.
    Link,
    /// *Host a ride*: a house with a flag.
    Host,
    /// *Search*: a magnifying glass.
    Search,
    /// A place: a pin.
    Pin,
    /// A route: a winding line between two points.
    Route,
    /// *With*: two people.
    People,
    /// *Download for offline*: an arrow into a tray.
    Download,
    /// A ride the rider subscribed to: a bell.
    Bell,
    /// *More*: three dots.
    #[default]
    More,
}

impl RowIcon {
    pub const ALL: [RowIcon; 15] = [
        RowIcon::Again,
        RowIcon::Globe,
        RowIcon::Door,
        RowIcon::Calendar,
        RowIcon::Bike,
        RowIcon::Trainer,
        RowIcon::Link,
        RowIcon::Host,
        RowIcon::Search,
        RowIcon::Pin,
        RowIcon::Route,
        RowIcon::People,
        RowIcon::Download,
        RowIcon::Bell,
        RowIcon::More,
    ];
}

/// Texels per icon px: sharp at the list's size on a 4K screen.
const TEXELS: f32 = 6.0;

/// A line of half width `r` through `points`.
fn line(points: &[[f32; 2]], r: f32) -> Vec<Ink> {
    points.windows(2).map(|w| cap(w[0], w[1], r)).collect()
}

/// An arc round `c` from `from` to `to` (degrees clockwise from the top),
/// its radii `rx` and `ry`.
fn arc(c: [f32; 2], rx: f32, ry: f32, from: f32, to: f32, r: f32) -> Vec<Ink> {
    let n = 14;
    let points: Vec<[f32; 2]> = (0..=n)
        .map(|i| {
            let a = (from + (to - from) * i as f32 / n as f32).to_radians();
            [c[0] + rx * a.sin(), c[1] - ry * a.cos()]
        })
        .collect();
    line(&points, r)
}

/// The drawing (icon px, y down, [`ICON`] square).
pub fn drawing(icon: RowIcon) -> Drawing {
    let mut ink = Vec::new();
    let mut holes = Vec::new();
    match icon {
        RowIcon::Again => {
            ink.extend(arc([9.0, 9.6], 6.2, 6.2, 40.0, 320.0, 1.0));
            ink.push(tri([9.2, 3.0], [3.4, 1.6], [4.8, 7.6]));
        }
        RowIcon::Globe => {
            ink.push(ring([9.0, 9.0], 6.6, 8.0));
            ink.push(cap([1.8, 9.0], [16.2, 9.0], 0.55));
            ink.push(cap([9.0, 1.8], [9.0, 16.2], 0.55));
            ink.extend(arc([9.0, 9.0], 3.8, 7.2, 0.0, 360.0, 0.55));
        }
        RowIcon::Door => {
            ink.extend(line(
                &[[14.6, 15.8], [14.6, 1.8], [4.0, 1.8], [4.0, 15.8]],
                0.8,
            ));
            ink.push(cap([1.4, 15.8], [16.6, 15.8], 0.8));
            ink.push(tri([4.0, 1.8], [10.6, 4.2], [10.6, 17.4]));
            ink.push(tri([4.0, 1.8], [10.6, 17.4], [4.0, 15.8]));
            holes.push(disc([8.9, 10.4], 0.95));
        }
        RowIcon::Calendar => {
            ink.extend(line(
                &[
                    [2.4, 4.0],
                    [15.6, 4.0],
                    [15.6, 15.8],
                    [2.4, 15.8],
                    [2.4, 4.0],
                ],
                0.8,
            ));
            ink.push(cap([3.0, 5.4], [15.0, 5.4], 1.7));
            ink.push(cap([5.6, 1.8], [5.6, 4.0], 0.8));
            ink.push(cap([12.4, 1.8], [12.4, 4.0], 0.8));
            for y in [9.8, 13.0] {
                for x in [5.6, 9.0, 12.4] {
                    ink.push(disc([x, y], 1.0));
                }
            }
        }
        RowIcon::Bike => {
            ink.push(ring([4.2, 12.2], 2.6, 3.8));
            ink.push(ring([13.8, 12.2], 2.6, 3.8));
            ink.extend(line(
                &[
                    [4.2, 12.2],
                    [6.9, 6.8],
                    [12.2, 6.8],
                    [8.7, 12.2],
                    [4.2, 12.2],
                ],
                0.6,
            ));
            ink.push(cap([8.7, 12.2], [6.4, 5.4], 0.6));
            ink.push(cap([13.8, 12.2], [11.8, 4.2], 0.6));
            ink.push(cap([5.0, 5.0], [7.8, 5.0], 0.8));
            ink.push(cap([11.8, 4.2], [14.0, 4.2], 0.7));
        }
        RowIcon::Trainer => {
            ink.push(disc([9.0, 14.4], 1.9));
            for r in [5.4, 9.2, 12.8] {
                ink.extend(arc([9.0, 14.4], r, r, -40.0, 40.0, 0.9));
            }
        }
        RowIcon::Link => {
            for (a, b) in [([4.2, 13.8], [8.0, 10.0]), ([10.0, 8.0], [13.8, 4.2])] {
                for d in [-1.9, 1.9] {
                    ink.push(cap([a[0] + d, a[1] + d], [b[0] + d, b[1] + d], 0.8));
                }
                ink.push(cap([a[0] - 1.9, a[1] - 1.9], [a[0] + 1.9, a[1] + 1.9], 0.8));
                ink.push(cap([b[0] - 1.9, b[1] - 1.9], [b[0] + 1.9, b[1] + 1.9], 0.8));
            }
            ink.push(cap([6.6, 11.4], [11.4, 6.6], 0.9));
        }
        RowIcon::Host => {
            ink.push(tri([1.6, 10.2], [9.0, 4.6], [16.4, 10.2]));
            ink.push(cap([5.4, 11.4], [5.4, 14.8], 1.6));
            ink.push(cap([12.6, 11.4], [12.6, 14.8], 1.6));
            ink.push(cap([5.4, 11.0], [12.6, 11.0], 1.2));
            ink.push(cap([9.0, 4.6], [9.0, 1.4], 0.55));
            ink.push(tri([9.0, 0.9], [13.6, 2.2], [9.0, 3.5]));
        }
        RowIcon::Search => {
            ink.push(ring([7.4, 7.4], 4.0, 5.8));
            ink.push(cap([11.8, 11.8], [15.8, 15.8], 1.3));
        }
        RowIcon::Pin => {
            ink.push(disc([9.0, 6.8], 5.4));
            ink.push(tri([4.1, 9.0], [13.9, 9.0], [9.0, 17.0]));
            holes.push(disc([9.0, 6.8], 2.1));
        }
        RowIcon::Route => {
            ink.push(disc([3.8, 14.6], 2.2));
            ink.push(disc([14.2, 3.4], 2.2));
            ink.extend(line(
                &[
                    [3.8, 14.6],
                    [9.6, 14.6],
                    [12.0, 12.6],
                    [10.4, 10.2],
                    [7.4, 8.4],
                    [6.4, 5.8],
                    [8.6, 3.4],
                    [14.2, 3.4],
                ],
                0.8,
            ));
        }
        RowIcon::People => {
            for (x, y, k) in [(6.2, 5.6, 1.0), (13.0, 6.8, 0.8)] {
                ink.push(disc([x, y], 2.7 * k));
                ink.push(cap(
                    [x - 2.2 * k, y + 6.6 * k],
                    [x + 2.2 * k, y + 6.6 * k],
                    2.5 * k,
                ));
            }
        }
        RowIcon::Download => {
            ink.push(cap([9.0, 2.2], [9.0, 8.6], 1.1));
            ink.push(tri([4.6, 7.4], [13.4, 7.4], [9.0, 12.4]));
            ink.extend(line(
                &[[2.4, 11.4], [2.4, 15.6], [15.6, 15.6], [15.6, 11.4]],
                0.9,
            ));
        }
        RowIcon::Bell => {
            ink.push(disc([9.0, 2.5], 1.3));
            ink.push(disc([9.0, 7.0], 4.4));
            ink.push(cap([9.0, 7.0], [9.0, 10.0], 4.4));
            ink.push(tri([4.6, 8.6], [13.4, 8.6], [1.8, 13.2]));
            ink.push(tri([13.4, 8.6], [16.2, 13.2], [1.8, 13.2]));
            ink.push(cap([2.4, 13.4], [15.6, 13.4], 0.9));
            ink.push(disc([9.0, 15.6], 1.6));
        }
        RowIcon::More => {
            for x in [3.4, 9.0, 14.6] {
                ink.push(disc([x, 9.0], 2.0));
            }
        }
    }
    Drawing {
        ink,
        holes,
        over: Vec::new(),
    }
}

/// The pictures as images (made when the list is first drawn).
pub fn row_image(icon: RowIcon) -> Image {
    let (dim, data) = mask_at(&drawing(icon), TEXELS);
    image(dim, data)
}

/// The images made so far.
pub(crate) type RowImages = std::collections::HashMap<RowIcon, Handle<Image>>;

/// `icon`'s image, drawn once.
pub(crate) fn cached(
    icon: RowIcon,
    cache: &mut RowImages,
    images: &mut Assets<Image>,
) -> Handle<Image> {
    cache
        .entry(icon)
        .or_insert_with(|| images.add(row_image(icon)))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud_icons::ICON;

    /// Every picture has ink, stays in its box and differs from the others.
    #[test]
    fn the_rows_have_their_own_pictures() {
        let masks: Vec<Vec<u8>> = RowIcon::ALL
            .into_iter()
            .map(|i| mask_at(&drawing(i), 2.0).1)
            .collect();
        for (i, m) in masks.iter().enumerate() {
            let icon = RowIcon::ALL[i];
            let share = m.chunks(4).filter(|p| p[3] > 127).count() as f32 / (m.len() / 4) as f32;
            assert!((0.08..0.7).contains(&share), "{icon:?}: {share}");
            let d = drawing(icon);
            for k in 0..=36 {
                let t = k as f32 * 0.5;
                for p in [
                    Vec2::new(t, -0.3),
                    Vec2::new(t, ICON + 0.3),
                    Vec2::new(-0.3, t),
                    Vec2::new(ICON + 0.3, t),
                ] {
                    assert!(!d.covers(p), "{icon:?} leaves its box at {p}");
                }
            }
            for other in &masks[i + 1..] {
                assert_ne!(m, other, "{icon:?}");
            }
        }
    }
}
