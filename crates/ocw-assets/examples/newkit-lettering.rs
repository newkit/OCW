//! Traces the "newk it" bike's lettering (spec 14 Phase 15, *The "newk it"
//! bike*; spec 3.2.7 *Exception – lettering as geometry*) from the brand
//! font into the committed polygon table `src/livery/newkit_lettering.rs`:
//!
//! ```text
//! cargo run -p ocw-assets --example newkit-lettering -- FONT.otf > crates/ocw-assets/src/livery/newkit_lettering.rs
//! ```
//!
//! The font is licensed, not open: it is read from the path given here
//! (a build machine's git-ignored `config/fonts/`), never from the
//! repository, and only the outlines of the six letters of this one word,
//! laid out as the word, go into the table – no glyph table, nothing that
//! could set other text. `--svg OUT` writes a preview of the traced word
//! (keep it out of the repository too); `--compare OTHER.otf` prints how
//! far OTHER's outlines (the italic face) are from FONT's sheared by
//! OTHER's italic angle.

use ttf_parser::{Face, GlyphId, OutlineBuilder};

/// The word, and the flattening tolerance (x-heights).
const WORD: &str = "newk it";
const TOLERANCE: f32 = 0.004;

/// A letter and its closed contours (x-heights).
type Letter = (char, Vec<Vec<(f32, f32)>>);

#[derive(Default)]
struct Flatten {
    contours: Vec<Vec<(f32, f32)>>,
    cur: Vec<(f32, f32)>,
    scale: f32,
    dx: f32,
}

impl Flatten {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.scale + self.dx, y * self.scale)
    }
    fn last(&self) -> (f32, f32) {
        *self.cur.last().unwrap_or(&(0.0, 0.0))
    }
    /// Pieces for a curve whose control polygon is `len` long.
    fn pieces(len: f32) -> u32 {
        ((len / TOLERANCE).sqrt().ceil() as u32).clamp(1, 64)
    }
}

impl OutlineBuilder for Flatten {
    fn move_to(&mut self, x: f32, y: f32) {
        self.close();
        let p = self.p(x, y);
        self.cur.push(p);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.cur.push(p);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b, c) = (self.last(), self.p(x1, y1), self.p(x, y));
        let len = dist(a, b) + dist(b, c);
        let n = Self::pieces(len);
        for k in 1..=n {
            let t = k as f32 / n as f32;
            let u = 1.0 - t;
            self.cur.push((
                u * u * a.0 + 2.0 * u * t * b.0 + t * t * c.0,
                u * u * a.1 + 2.0 * u * t * b.1 + t * t * c.1,
            ));
        }
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, c, d) = (self.last(), self.p(x1, y1), self.p(x2, y2), self.p(x, y));
        let len = dist(a, b) + dist(b, c) + dist(c, d);
        let n = Self::pieces(len);
        for k in 1..=n {
            let t = k as f32 / n as f32;
            let u = 1.0 - t;
            let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.cur.push((
                w0 * a.0 + w1 * b.0 + w2 * c.0 + w3 * d.0,
                w0 * a.1 + w1 * b.1 + w2 * c.1 + w3 * d.1,
            ));
        }
    }
    fn close(&mut self) {
        let mut c = std::mem::take(&mut self.cur);
        if c.len() > 1 && dist(c[0], *c.last().unwrap()) < 1e-6 {
            c.pop();
        }
        let c = simplify(c);
        if c.len() >= 3 {
            self.contours.push(c);
        }
    }
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// Drops repeated points and points within a tenth of the tolerance of
/// the line through their neighbours.
fn simplify(mut c: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    loop {
        let n = c.len();
        if n < 4 {
            return c;
        }
        let drop = (0..n).find(|&i| {
            let (a, p, b) = (c[(i + n - 1) % n], c[i], c[(i + 1) % n]);
            let ab = dist(a, b);
            if ab < 1e-6 || dist(a, p) < 1e-5 {
                return true;
            }
            let cross = (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
            (cross / ab).abs() < TOLERANCE * 0.1
        });
        match drop {
            Some(i) => {
                c.remove(i);
            }
            None => return c,
        }
    }
}

/// The word's letters laid out (x-heights: baseline 0, x-height 1; the
/// font's advances and its `kern` table if it has one).
fn trace(face: &Face) -> Vec<Letter> {
    let xh = face
        .x_height()
        .filter(|h| *h > 0)
        .map(f32::from)
        .or_else(|| {
            let g = face.glyph_index('x')?;
            face.glyph_bounding_box(g).map(|r| f32::from(r.y_max))
        })
        .expect("the font has no x-height");
    let scale = 1.0 / xh;
    let kern = |l: GlyphId, r: GlyphId| -> f32 {
        face.tables()
            .kern
            .iter()
            .flat_map(|k| k.subtables)
            .filter(|s| s.horizontal && !s.variable)
            .find_map(|s| s.glyphs_kerning(l, r))
            .map_or(0.0, f32::from)
    };
    let mut x = 0.0f32;
    let mut prev: Option<GlyphId> = None;
    let mut out = Vec::new();
    for ch in WORD.chars() {
        let g = face
            .glyph_index(ch)
            .unwrap_or_else(|| panic!("the font has no {ch:?}"));
        if let Some(p) = prev {
            x += kern(p, g);
        }
        prev = Some(g);
        if ch != ' ' {
            let mut f = Flatten {
                scale,
                dx: x * scale,
                ..Default::default()
            };
            face.outline_glyph(g, &mut f);
            f.close();
            out.push((ch, f.contours));
        }
        x += f32::from(face.glyph_hor_advance(g).unwrap_or(0));
    }
    // The ink's left edge at 0.
    let left = out
        .iter()
        .flat_map(|(_, cs)| cs.iter().flatten())
        .map(|p| p.0)
        .fold(f32::INFINITY, f32::min);
    for (_, cs) in &mut out {
        for p in cs.iter_mut().flatten() {
            p.0 -= left;
        }
    }
    out
}

fn table(letters: &[Letter]) -> String {
    let mut s = String::new();
    s.push_str(
        "//! The \"newk it\" lettering of the user's bike as polygons (spec 14 Phase 15,\n\
         //! *The \"newk it\" bike*; spec 3.2.7 *Exception – lettering as geometry*):\n\
         //! the six letters of this one word in the brand font Gobold Uplow, laid\n\
         //! out as the word and flattened, in x-heights (baseline 0, x-height 1,\n\
         //! the ink's left edge at 0). Generated once by\n\
         //! `cargo run -p ocw-assets --example newkit-lettering -- FONT.otf` from\n\
         //! the licensed font file (never in the repository); the bike's\n\
         //! generator needs only this table.\n\n\
         /// A closed contour: points in x-heights.\n\
         pub type Contour = &'static [(f32, f32)];\n\n\
         /// Each letter with its closed contours (outer outlines and counters,\n\
         /// in the font's winding).\n",
    );
    s.push_str("#[rustfmt::skip]\npub const LETTERS: &[(char, &[Contour])] = &[\n");
    for (ch, cs) in letters {
        s.push_str(&format!("    ({ch:?}, &[\n"));
        for c in cs {
            s.push_str("        &[");
            for (i, p) in c.iter().enumerate() {
                if i > 0 {
                    s.push_str(", ");
                }
                s.push_str(&format!("({}, {})", fmt(p.0), fmt(p.1)));
            }
            s.push_str("],\n");
        }
        s.push_str("    ]),\n");
    }
    s.push_str("];\n");
    s
}

/// Three decimals, always with a point (f32 literals).
fn fmt(v: f32) -> String {
    let r = (v * 1000.0).round() / 1000.0;
    let r = if r == 0.0 { 0.0 } else { r };
    let t = format!("{r:.3}");
    let t = t.trim_end_matches('0');
    if t.ends_with('.') {
        format!("{t}0")
    } else {
        t.to_string()
    }
}

fn svg(letters: &[Letter]) -> String {
    let mut d = String::new();
    for c in letters.iter().flat_map(|(_, cs)| cs) {
        for (i, p) in c.iter().enumerate() {
            d.push_str(&format!(
                "{}{:.3},{:.3} ",
                if i == 0 { "M" } else { "L" },
                p.0 * 100.0 + 20.0,
                180.0 - p.1 * 100.0
            ));
        }
        d.push('Z');
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"900\" height=\"240\">\
         <rect width=\"100%\" height=\"100%\" fill=\"white\"/>\
         <path d=\"{d}\" fill=\"#ff2a93\" fill-rule=\"nonzero\" stroke=\"black\" stroke-width=\"0.5\"/></svg>\n"
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut font = None;
    let mut svg_out = None;
    let mut compare = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--svg" => svg_out = args.next(),
            "--compare" => compare = args.next(),
            _ => font = Some(a),
        }
    }
    let font = font.expect("usage: newkit-lettering FONT.otf [--svg OUT] [--compare ITALIC.otf]");
    let data = std::fs::read(&font).unwrap_or_else(|e| panic!("{font}: {e}"));
    let face = Face::parse(&data, 0).expect("not a font");
    let letters = trace(&face);
    let points: usize = letters.iter().flat_map(|(_, c)| c).map(Vec::len).sum();
    eprintln!(
        "newkit-lettering: {} letters, {} contours, {points} points, italic angle {}, kern table {}",
        letters.len(),
        letters.iter().map(|(_, c)| c.len()).sum::<usize>(),
        face.italic_angle(),
        face.tables().kern.is_some()
    );
    if let Some(out) = svg_out {
        std::fs::write(&out, svg(&letters)).unwrap_or_else(|e| panic!("{out}: {e}"));
    }
    if let Some(other) = compare {
        let data2 = std::fs::read(&other).unwrap_or_else(|e| panic!("{other}: {e}"));
        let face2 = Face::parse(&data2, 0).expect("not a font");
        let it = trace(&face2);
        let slant = (-face2.italic_angle()).to_radians().tan();
        eprintln!(
            "compare: italic angle {} (slant {slant:.3})",
            face2.italic_angle()
        );
        for ((c, a), (_, b)) in letters.iter().zip(&it) {
            // Distance of every italic point to the nearest sheared
            // upright point (both left-aligned per word).
            let up: Vec<(f32, f32)> = a
                .iter()
                .flatten()
                .map(|p| (p.0 + slant * p.1, p.1))
                .collect();
            let worst = b
                .iter()
                .flatten()
                .map(|q| {
                    up.iter()
                        .map(|p| dist(*p, *q))
                        .fold(f32::INFINITY, f32::min)
                })
                .fold(0.0f32, f32::max);
            eprintln!(
                "  {c:?}: upright {} pts, italic {} pts, worst distance {worst:.3} x-heights",
                a.iter().map(Vec::len).sum::<usize>(),
                b.iter().map(Vec::len).sum::<usize>()
            );
        }
        if let Some(out) = std::env::var_os("OCW_LETTERING_ITALIC_SVG") {
            std::fs::write(&out, svg(&it)).expect("italic svg");
        }
    }
    print!("{}", table(&letters));
}
