//! The start room's board of open rooms (spec 3.2.8 stage 5): a chalkboard
//! in a pale wooden frame at the middle place of the front wall
//! ([`Layout::wall_places`]), chalk on its ledge – a thing that belongs in a
//! workshop, not a screen. What stands on it ([`Board`]) is drawn into one
//! picture ([`render`]), readable from the sofa: a title, at most
//! [`BOARD_ROOMS`] rooms with their riders, one line for the rest.
//!
//! The names are a server's: whatever they are, a line is shrunk to its
//! place, and a letter neither font has is left out.

use glam::{Quat, Vec2, Vec3};
use tiny_skia::{
    FillRule, LineCap, Paint, Path, PathBuilder, Pixmap, Rect, Stroke, StrokeDash, Transform,
};

use super::decor::Mesh;
use super::{Layout, WALL_OBJECT};
use crate::model::Primitive;

/// The board's place among [`Layout::wall_places`]: the middle one.
pub const PLACE: usize = 1;
/// The rooms with a line of their own.
pub const BOARD_ROOMS: usize = 4;
/// The longest name on it (characters); with the riders a line has 18.
pub const BOARD_NAME_CHARS: usize = 14;
/// The frame's width, and how far the frame and the ledge stand out from the
/// wall (m).
pub(super) const FRAME: f32 = 0.055;
pub(super) const FRAME_DEPTH: f32 = 0.045;
const LEDGE_DEPTH: f32 = 0.085;
pub(super) const FACE_DEPTH: f32 = 0.02;
/// The frame's wood, and its shaded side.
pub(super) const WOOD: (u32, u32) = (0xD6B07A, 0xB98D55);
/// The picture's size (px).
pub const PIXELS: (u32, u32) = (1024, 692);

/// What stands on the board.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Board {
    pub title: String,
    pub rows: Vec<BoardRow>,
    /// Under the rows: "+4 more".
    pub more: String,
    /// Instead of rows (loading, offline, nothing open): big lines.
    pub message: Vec<String>,
}

/// A room's line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardRow {
    pub name: String,
    pub riders: BoardRiders,
}

/// What stands at the right of a room's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardRiders {
    /// Their number and a rider's figure.
    Count(usize),
    /// Nobody yet: "be the first".
    First,
    /// The server does not say: a dash and the figure, never 0.
    Unknown,
    /// It takes nobody more: the whole line is faint.
    Full,
}

impl BoardRiders {
    pub fn text(self) -> String {
        match self {
            Self::Count(n) if n > 999 => "999+".into(),
            Self::Count(n) => n.to_string(),
            Self::First => "be the first".into(),
            Self::Unknown => "–".into(),
            Self::Full => "full".into(),
        }
    }
}

impl Board {
    /// Its lines of text, top to bottom (the readability test, the log).
    pub fn lines(&self) -> Vec<String> {
        std::iter::once(self.title.clone())
            .chain(
                self.rows
                    .iter()
                    .map(|r| format!("{} {}", r.name, r.riders.text())),
            )
            .chain(self.message.iter().cloned())
            .chain((!self.more.is_empty()).then(|| self.more.clone()))
            .collect()
    }
}

/// The written face's size (m).
pub fn face_size() -> Vec2 {
    WALL_OBJECT - Vec2::splat(2.0 * FRAME)
}

/// The board's meshes in the room's frame: the written face (its texture
/// coordinates over the whole picture), the frame with the ledge and the
/// chalk (vertex colours), and the rim round it that shows the focus.
pub struct BoardModel {
    pub face: Primitive,
    pub frame: Primitive,
    pub rim: Primitive,
}

pub(super) fn primitive(m: Mesh) -> Primitive {
    Primitive {
        material: 0,
        positions: m.s.positions.iter().map(|p| p.to_array()).collect(),
        normals: m.s.normals.iter().map(|n| n.to_array()).collect(),
        colors: m.s.colours(),
        uvs: m.s.uv_list(),
        uvs_b: Vec::new(),
        indices: m.s.indices,
        targets: Vec::new(),
    }
}

/// The board at its place on the front wall.
pub fn model(l: &Layout) -> BoardModel {
    let at = l.wall_places()[PLACE];
    let half = WALL_OBJECT * 0.5;
    let bar = |m: &mut Mesh, x, y, hx, hy, depth, c| bar(m, at, x, y, hx, hy, depth, c);
    let p = |x: f32, y: f32, out: f32| on_wall(at, x, y, out);
    let (wood, dark) = WOOD;
    let w = FRAME * 0.5;
    let mut frame = Mesh::default();
    for s in [-1.0, 1.0] {
        bar(
            &mut frame,
            s * (half.x - w),
            0.0,
            w,
            half.y,
            FRAME_DEPTH,
            wood,
        );
        let c = if s > 0.0 { wood } else { dark };
        bar(
            &mut frame,
            0.0,
            s * (half.y - w),
            half.x - FRAME,
            w,
            FRAME_DEPTH,
            c,
        );
    }
    // The ledge with its chalk and the sponge.
    bar(
        &mut frame,
        0.0,
        -half.y + 0.012,
        half.x,
        0.012,
        LEDGE_DEPTH,
        wood,
    );
    let on = -half.y + 0.024;
    for (x, len, c) in [
        (-0.32, 0.075, 0xF6F3E8),
        (-0.2, 0.05, 0xF2C94C),
        (0.5, 0.06, 0xF6F3E8),
    ] {
        let out = 0.066;
        frame.tube(p(x, on + 0.008, out), p(x + len, on + 0.008, out), 0.008, c);
    }
    let sponge = Vec3::new(0.055, 0.02, 0.018);
    frame.cuboid(p(0.3, on + 0.02, 0.064), sponge, Quat::IDENTITY, 0xC9A27A);
    BoardModel {
        face: primitive(face(at)),
        frame: primitive(frame),
        rim: primitive(rim(at)),
    }
}

/// The point `x`, `y` of a wall object at `at`, `out` before the wall: seen
/// from the room +X is on the left; the wall's face looks at −Z.
pub(super) fn on_wall(at: Vec3, x: f32, y: f32, out: f32) -> Vec3 {
    at + Vec3::new(-x, y, -out)
}

/// A box on the wall round `x`, `y`.
#[allow(clippy::too_many_arguments)]
pub(super) fn bar(m: &mut Mesh, at: Vec3, x: f32, y: f32, hx: f32, hy: f32, depth: f32, c: u32) {
    let h = Vec3::new(hx, hy, depth * 0.5);
    m.cuboid(on_wall(at, x, y, depth * 0.5), h, Quat::IDENTITY, c);
}

/// The face with its picture.
pub(super) fn face(at: Vec3) -> Mesh {
    let f = face_size() * 0.5;
    let p = |x: f32, y: f32| on_wall(at, x, y, FACE_DEPTH);
    let mut face = Mesh::default();
    face.quad(
        [p(-f.x, f.y), p(-f.x, -f.y), p(f.x, -f.y), p(f.x, f.y)],
        -Vec3::Z,
        Some([[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]]),
        None,
    );
    face
}

/// The rim round a wall object.
pub(super) fn rim(at: Vec3) -> Mesh {
    let half = WALL_OBJECT * 0.5;
    let mut rim = Mesh::default();
    let (r, gold) = (0.011, 0xFFFFFF);
    for s in [-1.0, 1.0] {
        let x = s * (half.x + r);
        bar(&mut rim, at, x, 0.0, r, half.y + 2.0 * r, 0.03, gold);
        bar(&mut rim, at, 0.0, s * (half.y + r), half.x, r, 0.03, gold);
    }
    rim
}

/// The face's height in the picture's units (its width is 1).
fn height() -> f32 {
    PIXELS.1 as f32 / PIXELS.0 as f32
}

/// The text sizes (the face's width is 1): the title, a room, the rest, a
/// message.
const TITLE: f32 = 0.105;
const ROW: f32 = 0.094;
const MORE: f32 = 0.075;
const MESSAGE: f32 = 0.105;
const MARGIN: f32 = 0.05;

/// How high a room's letters are on the wall (m; the readability test).
pub fn row_text_m() -> f32 {
    ROW * face_size().x
}

const CHALK: u32 = 0xF4F1E6;
const YELLOW: u32 = 0xF5D05B;
const FAINT: u32 = 0x93A79B;

/// Draws `board`; `fonts`: the headings' font first, then the one for the
/// letters it lacks.
pub fn render(board: &Board, fonts: &[&[u8]]) -> Pixmap {
    let mut c = Pen::new(fonts, PIXELS);
    c.surface();
    let h = height();
    c.centred(&board.title, 0.5, 0.108, TITLE, 0.8, CHALK);
    c.line(&[(0.26, 0.135), (0.5, 0.131), (0.74, 0.134)], CHALK, 0.004);
    let pitch = 0.107;
    for (i, r) in board.rows.iter().take(BOARD_ROOMS).enumerate() {
        let y = 0.235 + i as f32 * pitch;
        let full = r.riders == BoardRiders::Full;
        let (name, count) = if full {
            (FAINT, FAINT)
        } else {
            (CHALK, YELLOW)
        };
        let mut right = 1.0 - MARGIN;
        if matches!(r.riders, BoardRiders::Count(_) | BoardRiders::Unknown) {
            c.figure(right - 0.028, y, count);
            right -= 0.075;
        }
        let size = match r.riders {
            BoardRiders::First => ROW * 0.72,
            _ => ROW,
        };
        let text = r.riders.text();
        let w = c.width(&text, size).min(0.32);
        c.at(&text, right - w, y, size, 0.32, count);
        c.at(&r.name, MARGIN, y, ROW, right - w - 0.03 - MARGIN, name);
    }
    let n = board.message.len() as f32;
    for (i, m) in board.message.iter().enumerate() {
        let y = 0.14 + (h - 0.14) * 0.5 + (i as f32 - (n - 1.0) * 0.5) * 0.135 + 0.03;
        c.centred(m, 0.5, y, MESSAGE, 0.9, if i == 0 { CHALK } else { YELLOW });
    }
    c.centred(&board.more, 0.5, h - 0.027, MORE, 0.8, YELLOW);
    c.pm
}

/// The picture in the making: x 0 … 1 across, y down.
pub(super) struct Pen<'a> {
    pub(super) pm: Pixmap,
    tf: Transform,
    faces: Vec<ttf_parser::Face<'a>>,
}

impl<'a> Pen<'a> {
    pub(super) fn new(fonts: &[&'a [u8]], px: (u32, u32)) -> Self {
        let s = px.0 as f32;
        Self {
            pm: Pixmap::new(px.0, px.1).expect("a picture"),
            tf: Transform::from_scale(s, s),
            faces: fonts
                .iter()
                .filter_map(|f| ttf_parser::Face::parse(f, 0).ok())
                .collect(),
        }
    }

    fn paint(c: u32, alpha: u8) -> Paint<'static> {
        let mut p = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        p.set_color_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, alpha);
        p
    }

    pub(super) fn fill(&mut self, path: Option<Path>, c: u32) {
        if let Some(p) = path {
            let paint = Self::paint(c, 255);
            self.pm
                .fill_path(&p, &paint, FillRule::Winding, self.tf, None);
        }
    }

    pub(super) fn stroke(&mut self, pts: &[(f32, f32)], c: u32, alpha: u8, width: f32, dash: bool) {
        let mut b = PathBuilder::new();
        for (i, (x, y)) in pts.iter().enumerate() {
            if i == 0 {
                b.move_to(*x, *y);
            } else {
                b.line_to(*x, *y);
            }
        }
        let st = Stroke {
            width,
            line_cap: LineCap::Round,
            dash: dash
                .then(|| StrokeDash::new(vec![0.16, 0.012, 0.09, 0.02], 0.0))
                .flatten(),
            ..Stroke::default()
        };
        if let Some(p) = b.finish() {
            self.pm
                .stroke_path(&p, &Self::paint(c, alpha), &st, self.tf, None);
        }
    }

    fn line(&mut self, pts: &[(f32, f32)], c: u32, width: f32) {
        self.stroke(pts, c, 230, width, true);
    }

    /// The green slate with what the sponge left on it.
    fn surface(&mut self) {
        let h = height();
        self.fill(
            Rect::from_xywh(0.0, 0.0, 1.0, h).map(PathBuilder::from_rect),
            0x2C4A3E,
        );
        for (k, (x, y)) in [
            (0.02, 0.5),
            (0.3, 0.62),
            (0.55, 0.3),
            (0.1, 0.25),
            (0.68, 0.56),
        ]
        .into_iter()
        .enumerate()
        {
            let dy = 0.05 - 0.02 * k as f32;
            let to = (x + 0.3, y + dy);
            self.stroke(&[(x, y), to], 0xDDE8DF, 7, 0.1, false);
        }
    }

    /// The glyphs of `s`: face, glyph, advance (em).
    fn glyphs(&self, s: &str) -> Vec<(usize, ttf_parser::GlyphId, f32)> {
        s.chars()
            .filter_map(|c| {
                self.faces.iter().enumerate().find_map(|(k, f)| {
                    let g = f.glyph_index(c)?;
                    let adv = f.glyph_hor_advance(g).unwrap_or(0) as f32;
                    Some((k, g, adv / f.units_per_em() as f32))
                })
            })
            .collect()
    }

    pub(super) fn width(&self, s: &str, size: f32) -> f32 {
        self.glyphs(s).iter().map(|(_, _, a)| a * size).sum()
    }

    /// `s` from `x` on the line `y`, narrowed to `max_w` where it is longer.
    pub(super) fn at(&mut self, s: &str, x: f32, y: f32, size: f32, max_w: f32, c: u32) {
        let glyphs = self.glyphs(s);
        let w: f32 = glyphs.iter().map(|(_, _, a)| a * size).sum();
        if w <= 0.0 {
            return;
        }
        let size = size * (max_w / w).min(1.0);
        let mut b = PathBuilder::new();
        let mut at = x;
        for (k, g, adv) in glyphs {
            let f = &self.faces[k];
            let mut o = crate::posters::Outline {
                b: &mut b,
                x: at,
                y,
                s: size / f.units_per_em() as f32,
            };
            f.outline_glyph(g, &mut o);
            at += adv * size;
        }
        self.fill(b.finish(), c);
    }

    pub(super) fn centred(&mut self, s: &str, x: f32, y: f32, size: f32, max_w: f32, c: u32) {
        let w = self.width(s, size).min(max_w);
        self.at(s, x - w * 0.5, y, size, max_w, c);
    }

    /// A rider's head and shoulders standing on the line `y`.
    fn figure(&mut self, x: f32, y: f32, c: u32) {
        self.fill(PathBuilder::from_circle(x, y - 0.052, 0.0165), c);
        let mut b = PathBuilder::new();
        b.move_to(x - 0.028, y);
        b.cubic_to(x - 0.028, y - 0.042, x + 0.028, y - 0.042, x + 0.028, y);
        b.close();
        self.fill(b.finish(), c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FONTS: [&[u8]; 2] = [
        include_bytes!("../../../ocw-render/assets/fonts/Oswald-Bold.ttf"),
        include_bytes!("../../../ocw-render/assets/fonts/FiraMono-Regular.ttf"),
    ];

    fn row(name: &str, riders: BoardRiders) -> BoardRow {
        BoardRow {
            name: name.into(),
            riders,
        }
    }

    fn board(rows: Vec<BoardRow>) -> Board {
        Board {
            title: "Open rooms".into(),
            rows,
            ..Board::default()
        }
    }

    /// Pixels of nearly `c` in the part of the picture (fractions).
    fn ink(p: &Pixmap, c: u32, x: (f32, f32), y: (f32, f32)) -> usize {
        let (w, h) = (p.width(), p.height());
        let near = |v: u8, s: u32| (i32::from(v) - ((c >> s) & 0xFF) as i32).abs() < 24;
        let mut n = 0;
        for py in (y.0 * h as f32) as u32..(y.1 * h as f32) as u32 {
            for px in (x.0 * w as f32) as u32..(x.1 * w as f32) as u32 {
                let q = p.pixel(px, py).unwrap();
                n += usize::from(near(q.red(), 16) && near(q.green(), 8) && near(q.blue(), 0));
            }
        }
        n
    }

    /// The face looks into the room and reads from left to right there, at
    /// the middle place, inside its size.
    #[test]
    fn the_board_hangs_at_the_middle_place_and_faces_the_room() {
        let l = super::super::layout(3);
        let m = model(&l);
        let at = l.wall_places()[PLACE];
        assert!(m.face.normals.iter().all(|n| *n == [0.0, 0.0, -1.0]));
        // Seen from the room (looking at +Z) +X is on the left.
        let left = m.face.uvs.iter().position(|uv| uv[0] == 0.0).unwrap();
        assert!(m.face.positions[left][0] > at.x);
        let v = |i: u32| Vec3::from(m.face.positions[i as usize]);
        let t = &m.face.indices;
        let n = (v(t[1]) - v(t[0])).cross(v(t[2]) - v(t[0]));
        assert!(n.z < 0.0, "the front of the face");
        for p in m.frame.positions.iter().chain(&m.face.positions) {
            assert!((p[0] - at.x).abs() <= WALL_OBJECT.x * 0.5 + 1e-3);
            assert!((p[1] - at.y).abs() <= WALL_OBJECT.y * 0.5 + 1e-3);
            assert!(p[2] <= at.z + 1e-4 && p[2] >= at.z - 0.1, "{p:?}");
        }
    }

    /// Every look is its own picture: numbers and figures in yellow, a full
    /// room faint, a dash where the number is not known.
    #[test]
    fn every_state_has_its_look() {
        let right = (0.7, 1.0);
        let first = (0.24, 0.37);
        let of = |r| render(&board(vec![row("Tuesday ride", r)]), &FONTS);
        let three = of(BoardRiders::Count(3));
        assert!(ink(&three, YELLOW, right, first) > 400);
        assert!(ink(&three, CHALK, (0.0, 0.7), first) > 1500);
        let unknown = of(BoardRiders::Unknown);
        assert!(ink(&unknown, YELLOW, right, first) > 300);
        assert_ne!(unknown.data(), of(BoardRiders::Count(0)).data());
        let full = of(BoardRiders::Full);
        assert_eq!(ink(&full, YELLOW, (0.0, 1.0), (0.0, 1.0)), 0);
        assert!(ink(&full, FAINT, (0.0, 0.7), first) > 1500);
        assert!(ink(&of(BoardRiders::First), YELLOW, right, first) > 400);
        let offline = render(
            &Board {
                message: vec!["Server not reached".into(), "last seen 14:32".into()],
                ..board(Vec::new())
            },
            &FONTS,
        );
        assert!(ink(&offline, CHALK, (0.0, 1.0), (0.3, 1.0)) > 2000);
    }

    /// A server's name never leaves its place: the longest and widest, one
    /// in letters no font here has, and an empty one.
    #[test]
    fn any_name_stays_in_its_line() {
        for name in [
            "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW",
            "東京サイクリング",
            "",
            "\u{202e}x\n\u{0}",
        ] {
            for n in [BoardRiders::Count(1_000_000), BoardRiders::First] {
                let rows = vec![row(name, n); 9];
                let p = render(&board(rows), &FONTS);
                assert_eq!(ink(&p, CHALK, (0.0, 0.04), (0.2, 1.0)), 0, "{name:?}");
                assert_eq!(ink(&p, YELLOW, (0.965, 1.0), (0.2, 1.0)), 0, "{name:?}");
            }
        }
    }

    /// Without a font (its file is broken) the board is empty, not a panic.
    #[test]
    fn a_broken_font_draws_no_text() {
        render(&board(vec![row("A", BoardRiders::First)]), &[b"no font"]);
    }
}
