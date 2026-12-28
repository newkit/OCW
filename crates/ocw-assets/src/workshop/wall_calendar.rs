//! The start room's wall calendar (spec 3.2.8 stage 7): a paper month
//! between two wooden rails, left of the board of open rooms
//! ([`Layout::wall_places`]), of the board's wood and size. What stands on
//! it ([`Sheet`]) is drawn into one picture ([`render`]): from the sofa a
//! small month with its marked days and the next rides large; without a
//! ride, and beside the page *Planned rides*, the month alone and large.
//!
//! The names are a server's: a line is shrunk to its place, and a letter
//! neither font has is left out.

use tiny_skia::{PathBuilder, Pixmap, Rect};

use super::decor::Mesh;
use super::room_board::{
    BoardModel, FACE_DEPTH, FRAME, FRAME_DEPTH, Pen, WOOD, bar, face, face_size, on_wall,
    primitive, rim,
};
use super::{Layout, WALL_OBJECT};

/// Its place among [`Layout::wall_places`]: the left one, seen from the room.
pub const PLACE: usize = 2;
/// The rides with lines of their own.
pub const NEXT_RIDES: usize = 2;
/// The picture's size (px).
pub const PIXELS: (u32, u32) = (1536, 1038);

/// What stands on the calendar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sheet {
    /// "December 2026".
    pub title: String,
    /// The month's days, Monday first, whole weeks.
    pub days: Vec<Day>,
    /// Whether there is a month before and after it to turn to (‹ ›).
    pub arrows: (bool, bool),
    /// The next rides, large beside a small month; none: the month is large.
    pub next: Vec<NextRide>,
    /// Small at the bottom: "server not reached".
    pub note: String,
}

/// A day of the month.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Day {
    pub number: u32,
    /// Since 1970-01-01.
    pub day: i64,
    /// Of this month, not of its neighbours.
    pub inside: bool,
    pub today: bool,
    /// How many rides it has, and when the first starts ("10:00").
    pub rides: usize,
    pub first: String,
    /// The rider subscribed to one of them: a bell in its corner.
    pub mine: bool,
}

/// A ride's two lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NextRide {
    /// "Sat 10:00".
    pub when: String,
    pub name: String,
    /// Its room is open now.
    pub open: bool,
    /// The rider subscribed to it: a bell before it.
    pub mine: bool,
}

impl Sheet {
    /// Its words, top to bottom (tests, the log).
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![self.title.clone()];
        for d in self.days.iter().filter(|d| d.rides > 0) {
            out.push(format!("{}: {}", d.number, day_text(d)));
        }
        out.extend(self.next.iter().map(|n| format!("{} {}", n.when, n.name)));
        out.extend((!self.note.is_empty()).then(|| self.note.clone()));
        out
    }

    fn weeks(&self) -> usize {
        self.days.len().div_ceil(7).max(1)
    }
}

/// "10:00", "10:00 +2".
fn day_text(d: &Day) -> String {
    match d.rides {
        0 => String::new(),
        1 => d.first.clone(),
        n => format!("{} +{}", d.first, n - 1),
    }
}

/// The calendar at its place on the front wall: the rails, the pages under
/// the sheet and the wire that binds them.
pub fn model(l: &Layout) -> BoardModel {
    let at = l.wall_places()[PLACE];
    let half = WALL_OBJECT * 0.5;
    let f = face_size() * 0.5;
    let (wood, dark) = WOOD;
    let mut frame = Mesh::default();
    bar(
        &mut frame,
        at,
        0.0,
        0.0,
        f.x + 0.006,
        half.y - FRAME,
        FACE_DEPTH - 0.006,
        0xDCD6C6,
    );
    let w = FRAME * 0.5;
    for (s, c) in [(1.0, wood), (-1.0, dark)] {
        let y = s * (half.y - w);
        bar(&mut frame, at, 0.0, y, half.x, w, FRAME_DEPTH, c);
        // Round ends, turned from the same stick.
        for e in [-1.0, 1.0] {
            let x = e * (half.x - 0.012);
            bar(&mut frame, at, x, y, 0.012, w, FRAME_DEPTH + 0.008, dark);
        }
    }
    for i in 0..12 {
        let x = (i as f32 / 11.0 - 0.5) * (2.0 * f.x - 0.16);
        let (a, b) = (f.y - 0.02, f.y + 0.012);
        frame.tube(
            on_wall(at, x, a, FACE_DEPTH + 0.004),
            on_wall(at, x, b, FACE_DEPTH + 0.018),
            0.004,
            0x5B6066,
        );
    }
    BoardModel {
        face: primitive(face(at)),
        frame: primitive(frame),
        rim: primitive(rim(at)),
    }
}

const PAPER: u32 = 0xF5F1E6;
const RED: u32 = 0xB3261E;
const INK: u32 = 0x23282C;
const FAINT: u32 = 0xB5AFA0;
const GREEN: u32 = 0x1F6B45;
const LINE: u32 = 0xD5CEBD;
const WHITE: u32 = 0xFFFFFF;
/// The bell of a subscribed ride on its green day.
const YELLOW: u32 = 0xFFD23F;

/// The red head's height, and the large month's grid (the face's width is
/// 1): its left edge, the line under the weekdays and its lower edge.
const HEAD: f32 = 0.115;
const LEFT: f32 = 0.03;
const TOP: f32 = 0.185;
const BOTTOM: f32 = 0.655;
/// The small month.
const SMALL: (f32, f32, f32, f32) = (0.03, 0.2, 0.41, 0.6);
/// The next rides: their left edge, the first's line, the way to the next,
/// and the size of both lines.
const NEXT: (f32, f32, f32) = (0.465, 0.225, 0.225);
const NEXT_SIZE: f32 = 0.094;
/// The width a ride's line has.
const NEXT_WIDTH: f32 = 1.0 - NEXT.0 - 0.03;

/// How high the letters of the next rides are on the wall (m; the
/// readability test).
pub fn next_text_m() -> f32 {
    NEXT_SIZE * face_size().x
}

/// The face's height (its width is 1).
fn height() -> f32 {
    PIXELS.1 as f32 / PIXELS.0 as f32
}

/// Where day `i` of the large month is on the face (shares of its width and
/// height: left, top, right, bottom); `None`: no such day, or the small
/// month.
pub fn day_rect(s: &Sheet, i: usize) -> Option<[f32; 4]> {
    (s.next.is_empty() && i < s.days.len()).then(|| {
        let [l, t, r, b] = cell(s, i);
        [l, t / height(), r, b / height()]
    })
}

/// A point of the face (shares of its width and height) in the room.
pub fn on_face(l: &Layout, x: f32, y: f32) -> glam::Vec3 {
    let f = face_size();
    let (x, y) = ((x - 0.5) * f.x, (0.5 - y) * f.y);
    on_wall(l.wall_places()[PLACE], x, y, FACE_DEPTH)
}

/// Where the arrows to the month before and after are on the face.
pub fn arrow_rects() -> [[f32; 4]; 2] {
    let h = HEAD / height();
    [[0.0, 0.0, 0.14, h], [0.86, 0.0, 1.0, h]]
}

/// A day of the large month (the face's width is 1).
fn cell(s: &Sheet, i: usize) -> [f32; 4] {
    let w = (1.0 - 2.0 * LEFT) / 7.0;
    let h = (BOTTOM - TOP) / s.weeks() as f32;
    let (x, y) = (LEFT + (i % 7) as f32 * w, TOP + (i / 7) as f32 * h);
    [x, y, x + w, y + h]
}

/// Draws `sheet`; `fonts`: the headings' font first, then those for the
/// letters it lacks.
pub fn render(sheet: &Sheet, fonts: &[&[u8]]) -> Pixmap {
    let mut c = Pen::new(fonts, PIXELS);
    let h = height();
    boxed(&mut c, [0.0, 0.0, 1.0, h], PAPER);
    boxed(&mut c, [0.0, 0.0, 1.0, HEAD], RED);
    c.centred(&sheet.title, 0.5, 0.086, 0.082, 0.68, WHITE);
    for (there, tip, back) in [
        (sheet.arrows.0, 0.045, 0.085),
        (sheet.arrows.1, 0.955, 0.915),
    ] {
        if there {
            let y = HEAD * 0.52;
            c.stroke(
                &[(back, y - 0.03), (tip, y), (back, y + 0.03)],
                WHITE,
                255,
                0.012,
                false,
            );
        }
    }
    if sheet.next.is_empty() {
        large(&mut c, sheet);
    } else {
        small(&mut c, sheet);
        next(&mut c, sheet);
    }
    c.pm
}

fn boxed(c: &mut Pen, [l, t, r, b]: [f32; 4], colour: u32) {
    let rect = Rect::from_ltrb(l, t, r, b);
    c.fill(rect.map(PathBuilder::from_rect), colour);
}

fn outline(c: &mut Pen, [l, t, r, b]: [f32; 4], colour: u32, width: f32) {
    let pts = [(l, t), (r, t), (r, b), (l, b), (l, t)];
    c.stroke(&pts, colour, 255, width, false);
}

/// A bell, `h` high, its middle at (`x`, `y`).
fn bell(c: &mut Pen, x: f32, y: f32, h: f32, colour: u32) {
    let at = |u: f32, v: f32| (x + u * h, y + v * h);
    let mut b = PathBuilder::new();
    let (px, py) = at(-0.42, 0.3);
    b.move_to(px, py);
    let mut curve = |c1: (f32, f32), c2: (f32, f32), to: (f32, f32)| {
        b.cubic_to(c1.0, c1.1, c2.0, c2.1, to.0, to.1);
    };
    curve(at(-0.2, 0.1), at(-0.36, -0.42), at(0.0, -0.44));
    curve(at(0.36, -0.42), at(0.2, 0.1), at(0.42, 0.3));
    b.close();
    c.fill(b.finish(), colour);
    let (cx, cy) = at(0.0, 0.41);
    c.fill(PathBuilder::from_circle(cx, cy, 0.1 * h), colour);
    let (cx, cy) = at(0.0, -0.44);
    c.fill(PathBuilder::from_circle(cx, cy, 0.07 * h), colour);
}

fn weekday_colour(i: usize) -> u32 {
    if i == 6 { RED } else { 0x6B675C }
}

fn large(c: &mut Pen, s: &Sheet) {
    for (i, name) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        .into_iter()
        .enumerate()
    {
        let [l, _, r, _] = cell(s, i);
        c.centred(
            name,
            (l + r) * 0.5,
            TOP - 0.016,
            0.044,
            0.1,
            weekday_colour(i),
        );
    }
    for (i, d) in s.days.iter().enumerate() {
        let at = cell(s, i);
        let [l, t, r, b] = at;
        let marked = d.rides > 0;
        let inner = [l + 0.004, t + 0.004, r - 0.004, b - 0.004];
        if marked {
            boxed(c, inner, if d.inside { GREEN } else { 0x7FA38F });
        }
        outline(c, at, LINE, 0.002);
        let ink = match (marked, d.inside, i % 7) {
            (true, ..) => WHITE,
            (_, false, _) => FAINT,
            (_, _, 6) => RED,
            _ => INK,
        };
        // The number, and under it the first ride's time.
        let (x, y) = ((l + r) * 0.5, (t + b) * 0.5);
        if marked {
            let k = ((b - t) / 0.094).min(1.0);
            c.centred(&d.number.to_string(), x, y - 0.001 * k, 0.042 * k, 0.1, ink);
            let room = r - l - 0.024;
            c.centred(&day_text(d), x, y + 0.034 * k, 0.037 * k, room, 0xFFE9A8);
            if d.mine {
                bell(c, r - 0.021, t + 0.025 * k, 0.03 * k, YELLOW);
            }
        } else {
            c.centred(&d.number.to_string(), x, y + 0.018, 0.05, 0.1, ink);
        }
        if d.today {
            outline(c, inner, RED, 0.007);
        }
    }
    c.centred(&s.note, 0.5, 0.672, 0.02, 0.9, 0x6B675C);
}

fn small(c: &mut Pen, s: &Sheet) {
    let (l, t, r, b) = SMALL;
    let w = (r - l) / 7.0;
    for (i, name) in ["M", "T", "W", "T", "F", "S", "S"].into_iter().enumerate() {
        let x = l + (i as f32 + 0.5) * w;
        c.centred(name, x, t - 0.018, 0.04, w, weekday_colour(i));
    }
    let h = (b - t) / s.weeks().max(5) as f32;
    for (i, d) in s.days.iter().enumerate().filter(|(_, d)| d.inside) {
        let (x, y) = (l + (i % 7) as f32 * w, t + (i / 7) as f32 * h);
        let at = [x + 0.003, y + 0.004, x + w - 0.003, y + h - 0.004];
        if d.rides > 0 {
            boxed(c, at, GREEN);
        }
        if d.mine {
            // (Too small for a bell: a yellow edge at its foot.)
            boxed(c, [at[0], at[3] - 0.012, at[2], at[3]], YELLOW);
        }
        if d.today {
            outline(c, at, RED, 0.007);
        }
        let ink = match (d.rides > 0, i % 7) {
            (true, _) => WHITE,
            (_, 6) => RED,
            _ => INK,
        };
        c.centred(
            &d.number.to_string(),
            x + w * 0.5,
            y + h * 0.5 + 0.016,
            0.044,
            w,
            ink,
        );
    }
}

fn next(c: &mut Pen, s: &Sheet) {
    let (x, y0, pitch) = NEXT;
    c.stroke(&[(0.437, 0.145), (0.437, 0.645)], LINE, 255, 0.004, false);
    for (i, n) in s.next.iter().take(NEXT_RIDES).enumerate() {
        let y = y0 + i as f32 * pitch;
        let when = if n.open { GREEN } else { RED };
        let mut left = x;
        if n.mine {
            bell(c, x + 0.03, y - 0.032, 0.066, RED);
            left += 0.075;
        }
        c.at(&n.when, left, y, NEXT_SIZE, NEXT_WIDTH - (left - x), when);
        c.at(&n.name, x, y + 0.1, NEXT_SIZE, NEXT_WIDTH, INK);
        if i == 0 && s.next.len() > 1 {
            let y = y + 0.128;
            c.stroke(&[(x, y), (1.0 - 0.03, y)], LINE, 255, 0.003, false);
        }
    }
    c.centred(&s.note, 0.22, 0.655, 0.044, 0.38, 0x6B675C);
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    const FONTS: [&[u8]; 2] = [
        include_bytes!("../../../ocw-render/assets/fonts/Oswald-Bold.ttf"),
        include_bytes!("../../../ocw-render/assets/fonts/FiraMono-Regular.ttf"),
    ];

    /// A month of `weeks` weeks that starts on a Tuesday, a ride on its 12th.
    fn month(weeks: usize) -> Sheet {
        let days = (0..weeks * 7).map(|i| Day {
            number: if i == 0 { 30 } else { i as u32 },
            day: 20_000 + i as i64,
            inside: i > 0 && i <= 31,
            today: i == 10,
            rides: usize::from(i == 12),
            first: if i == 12 {
                "10:00".into()
            } else {
                String::new()
            },
            mine: false,
        });
        Sheet {
            title: "December 2026".into(),
            days: days.collect(),
            ..Sheet::default()
        }
    }

    /// Pixels of nearly `c` in the part of the face (shares).
    fn ink(p: &Pixmap, c: u32, [l, t, r, b]: [f32; 4]) -> usize {
        let (w, h) = (p.width() as f32, p.height() as f32);
        let near = |v: u8, s: u32| (i32::from(v) - ((c >> s) & 0xFF) as i32).abs() < 24;
        let mut n = 0;
        for y in (t * h) as u32..(b * h) as u32 {
            for x in (l * w) as u32..(r * w) as u32 {
                let q = p.pixel(x, y).unwrap();
                n += usize::from(near(q.red(), 16) && near(q.green(), 8) && near(q.blue(), 0));
            }
        }
        n
    }

    /// It hangs left of the board, inside its place, and reads from left to
    /// right in the room.
    #[test]
    fn it_hangs_at_its_place_and_faces_the_room() {
        let l = super::super::layout(3);
        let m = model(&l);
        let at = l.wall_places()[PLACE];
        assert!(at.x > l.wall_places()[super::super::room_board::PLACE].x);
        assert!(m.face.normals.iter().all(|n| *n == [0.0, 0.0, -1.0]));
        let left = m.face.uvs.iter().position(|uv| uv[0] == 0.0).unwrap();
        assert!(m.face.positions[left][0] > at.x);
        for p in m.frame.positions.iter().chain(&m.face.positions) {
            let d = Vec3::from(*p) - at;
            assert!(d.x.abs() <= WALL_OBJECT.x * 0.5 + 2e-3, "{d}");
            assert!(d.y.abs() <= WALL_OBJECT.y * 0.5 + 2e-3, "{d}");
            assert!(d.z <= 1e-4 && d.z >= -0.1, "{d}");
        }
    }

    /// The large month: the marked day is green where [`day_rect`] says, in
    /// months of four to six weeks; no day lies on another or off the face.
    #[test]
    fn the_marked_day_is_where_the_target_is() {
        for weeks in [4, 5, 6] {
            let s = month(weeks);
            let p = render(&s, &FONTS);
            let of = |i| ink(&p, GREEN, day_rect(&s, i).unwrap());
            assert!(of(12) > 4000, "{weeks}: {}", of(12));
            assert!(of(11) < 60 && of(13) < 60, "{weeks}");
            assert!(ink(&p, RED, day_rect(&s, 10).unwrap()) > 800, "today");
            let last = day_rect(&s, weeks * 7 - 1).unwrap();
            assert!(last[2] < 1.0 && last[3] < 1.0, "{last:?}");
            assert_eq!(day_rect(&s, weeks * 7), None);
        }
        let mut s = month(5);
        let head = [0.0, 0.0, 0.14, HEAD / height()];
        assert_eq!(ink(&render(&s, &FONTS), WHITE, head), 0);
        s.arrows.0 = true;
        assert!(ink(&render(&s, &FONTS), WHITE, arrow_rects()[0]) > 500);
        assert_eq!(s.lines(), ["December 2026", "12: 10:00"]);
    }

    /// A day with a subscribed ride has a bell in its corner, on the large
    /// month and the small one, and its line begins with one.
    #[test]
    fn a_subscribed_ride_has_a_bell() {
        for weeks in [4, 5, 6] {
            let mut s = month(weeks);
            let day = day_rect(&s, 12).unwrap();
            let plain = ink(&render(&s, &FONTS), YELLOW, day);
            s.days[12].mine = true;
            let marked = ink(&render(&s, &FONTS), YELLOW, day);
            assert!(marked > plain + 300, "{weeks}: {plain} {marked}");
        }
        let mut s = month(5);
        s.next = vec![NextRide {
            when: "Sat 10:00".into(),
            name: "Tuesday ride".into(),
            ..NextRide::default()
        }];
        let small = [0.0, 0.2, 0.42, 1.0];
        assert_eq!(ink(&render(&s, &FONTS), YELLOW, small), 0);
        s.days[12].mine = true;
        s.next[0].mine = true;
        let p = render(&s, &FONTS);
        assert!(ink(&p, YELLOW, small) > 400);
        assert!(ink(&p, RED, [0.46, 0.24, 0.53, 0.36]) > 500);
    }

    /// With rides the month is small and they stand large beside it, any
    /// name inside its line.
    #[test]
    fn the_next_rides_stand_beside_a_small_month() {
        for name in [
            "Tuesday ride",
            "WWWWWWWWWWWWWWWWWWWWWWWW",
            "東京",
            "\u{202e}\n",
        ] {
            let mut s = month(6);
            s.next = vec![
                NextRide {
                    when: "Sat 10:00".into(),
                    name: name.into(),
                    open: false,
                    mine: false,
                };
                5
            ];
            let p = render(&s, &FONTS);
            assert!(ink(&p, RED, [0.46, 0.18, 1.0, 0.98]) > 6000, "{name:?}");
            assert_eq!(ink(&p, INK, [0.975, 0.18, 1.0, 1.0]), 0, "{name:?}");
            assert!(ink(&p, GREEN, [0.0, 0.2, 0.42, 1.0]) > 1000);
            assert_eq!(day_rect(&s, 12), None, "no targets there");
        }
        render(&month(5), &[b"no font"]);
    }
}
