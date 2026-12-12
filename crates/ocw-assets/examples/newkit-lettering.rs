//! Traces the "newk it" bike's lettering (spec 14 Phase 15, *The "newk it"
//! bike*) from the owner's artwork of the down tube logo into the committed
//! polygon table `src/livery/newkit_lettering.rs`:
//!
//! ```text
//! cargo run -p ocw-assets --example newkit-lettering -- LOGO.png > crates/ocw-assets/src/livery/newkit_lettering.rs
//! ```
//!
//! Only the magenta letter fills are read (pixels near #E6007D); the
//! boundaries of the filled regions are followed along the pixel edges,
//! smoothed (a moving average over the stair steps) and simplified
//! (Douglas-Peucker, 0.6 px), and written in x-heights: baseline 0 (the
//! bottom of the "n"), x-height 1 (the height of the "n"), the ink's left
//! edge at 0, y up. The artwork is private: it is read from the path given
//! here and never goes into the repository; the table holds only the
//! outlines of the six letters (already leaning, already spaced as drawn).

use std::collections::HashMap;

type P = (f64, f64);

fn is_pink(px: [u8; 4]) -> bool {
    let (r, g, b) = (i32::from(px[0]), i32::from(px[1]), i32::from(px[2]));
    px[3] > 128 && (r - 230).abs() < 70 && g < 90 && (b - 125).abs() < 70
}

/// The closed boundary loops of the set pixels, interior on the left of
/// each directed edge (outer loops one way, holes the other), vertices on
/// the pixel corners.
fn boundaries(mask: &[bool], w: usize, h: usize) -> Vec<Vec<P>> {
    let on = |x: i64, y: i64| {
        x >= 0
            && y >= 0
            && (x as usize) < w
            && (y as usize) < h
            && mask[y as usize * w + x as usize]
    };
    // Edges keyed by their start vertex; y grows downwards, interior on the left.
    let mut next: HashMap<(i64, i64), Vec<(i64, i64)>> = HashMap::new();
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            if !on(x, y) {
                continue;
            }
            if !on(x, y - 1) {
                next.entry((x + 1, y)).or_default().push((x, y)); // top edge, going left
            }
            if !on(x, y + 1) {
                next.entry((x, y + 1)).or_default().push((x + 1, y + 1)); // bottom, going right
            }
            if !on(x - 1, y) {
                next.entry((x, y)).or_default().push((x, y + 1)); // left edge, going down
            }
            if !on(x + 1, y) {
                next.entry((x + 1, y + 1)).or_default().push((x + 1, y)); // right edge, going up
            }
        }
    }
    let mut loops = Vec::new();
    while let Some((&start, _)) = next.iter().find(|(_, v)| !v.is_empty()) {
        let mut pts = vec![(start.0 as f64, start.1 as f64)];
        let mut cur = start;
        let mut dir: Option<(i64, i64)> = None;
        loop {
            let outs = next.get_mut(&cur).expect("a closed boundary");
            // At a pinch point (two ways out) take the one that turns left
            // of the incoming direction, so touching corners stay apart.
            let pick = if let (Some(d), true) = (dir, outs.len() > 1) {
                outs.iter()
                    .position(|o| {
                        let e = (o.0 - cur.0, o.1 - cur.1);
                        d.0 * e.1 - d.1 * e.0 < 0
                    })
                    .unwrap_or(0)
            } else {
                0
            };
            let to = outs.remove(pick);
            dir = Some((to.0 - cur.0, to.1 - cur.1));
            cur = to;
            if cur == start {
                break;
            }
            pts.push((cur.0 as f64, cur.1 as f64));
        }
        loops.push(pts);
    }
    loops
}

/// A closed loop smoothed by a moving average of `2 r + 1` points.
fn smooth(c: &[P], r: usize) -> Vec<P> {
    let n = c.len();
    (0..n)
        .map(|i| {
            let (mut sx, mut sy) = (0.0, 0.0);
            for k in 0..=2 * r {
                let p = c[(i + n + k - r) % n];
                sx += p.0;
                sy += p.1;
            }
            let m = (2 * r + 1) as f64;
            (sx / m, sy / m)
        })
        .collect()
}

fn dist_to_line(p: P, a: P, b: P) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    if len < 1e-12 {
        return (p.0 - a.0).hypot(p.1 - a.1);
    }
    ((p.0 - a.0) * dy - (p.1 - a.1) * dx).abs() / len
}

fn rdp(pts: &[P], tol: f64, out: &mut Vec<P>) {
    let (a, b) = (pts[0], pts[pts.len() - 1]);
    let (mut at, mut far) = (0, 0.0);
    for (i, p) in pts.iter().enumerate().take(pts.len() - 1).skip(1) {
        let d = dist_to_line(*p, a, b);
        if d > far {
            (at, far) = (i, d);
        }
    }
    if far > tol {
        rdp(&pts[..=at], tol, out);
        out.pop();
        rdp(&pts[at..], tol, out);
    } else {
        out.push(a);
        out.push(b);
    }
}

/// A closed loop simplified: split at two far-apart points, each half by DP.
fn simplify(c: &[P], tol: f64) -> Vec<P> {
    let far = (0..c.len())
        .max_by(|&i, &j| {
            let d = |k: usize| (c[k].0 - c[0].0).hypot(c[k].1 - c[0].1);
            d(i).total_cmp(&d(j))
        })
        .unwrap_or(c.len() / 2);
    let mut first = Vec::new();
    rdp(&c[..=far], tol, &mut first);
    let tail: Vec<P> = c[far..].iter().chain(&c[..1]).copied().collect();
    let mut second = Vec::new();
    rdp(&tail, tol, &mut second);
    first.pop();
    second.pop();
    first.extend(second);
    first
}

fn area(c: &[P]) -> f64 {
    (0..c.len())
        .map(|i| {
            let (a, b) = (c[i], c[(i + 1) % c.len()]);
            a.0 * b.1 - b.0 * a.1
        })
        .sum::<f64>()
        / 2.0
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: newkit-lettering LOGO.png > newkit_lettering.rs");
    let img = image::open(&path).expect("the artwork").to_rgba8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mask: Vec<bool> = img.pixels().map(|p| is_pink(p.0)).collect();
    let mut loops: Vec<Vec<P>> = boundaries(&mask, w, h)
        .into_iter()
        .filter(|l| l.len() > 12)
        .map(|l| simplify(&smooth(&smooth(&l, 3), 3), 0.6))
        .collect();
    // Outer loops (the larger-area, same sign as the biggest) first by x.
    let outer_sign = loops
        .iter()
        .map(|l| area(l))
        .max_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap()
        .signum();
    loops.retain(|l| l.len() >= 4 && area(l).abs() > 20.0);
    let bbox = |l: &Vec<P>| {
        l.iter().fold(
            (
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ),
            |m, p| (m.0.min(p.0), m.1.max(p.0), m.2.min(p.1), m.3.max(p.1)),
        )
    };
    // Letters: the outer loops sorted by x; holes go with the outer loop
    // that encloses them; an outer loop overlapping another's x range
    // (the i's dot over its stem) joins it.
    let mut outers: Vec<Vec<Vec<P>>> = loops
        .iter()
        .filter(|l| area(l).signum() == outer_sign)
        .map(|l| vec![l.clone()])
        .collect();
    for l in loops.iter().filter(|l| area(l).signum() != outer_sign) {
        let c = l[0];
        let i = outers
            .iter()
            .position(|o| {
                let b = bbox(&o[0]);
                c.0 > b.0 && c.0 < b.1 && c.1 > b.2 && c.1 < b.3
            })
            .expect("a hole inside a letter");
        outers[i].push(l.clone());
    }
    outers.sort_by(|a, b| bbox(&a[0]).0.total_cmp(&bbox(&b[0]).0));
    let mut letters: Vec<Vec<Vec<P>>> = Vec::new();
    for o in outers {
        let b = bbox(&o[0]);
        if let Some(last) = letters.last_mut() {
            let lb = last
                .iter()
                .map(bbox)
                .fold((f64::INFINITY, f64::NEG_INFINITY), |m, b| {
                    (m.0.min(b.0), m.1.max(b.1))
                });
            if b.0 < lb.1 - 0.2 * (lb.1 - lb.0) {
                last.extend(o);
                continue;
            }
        }
        letters.push(o);
    }
    assert_eq!(letters.len(), 6, "n e w k i t: {} letters", letters.len());
    // Units: x-height = the height of the "n", baseline = its bottom.
    let nb = letters[0].iter().map(bbox).fold(
        (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ),
        |m, b| (m.0.min(b.0), m.1.max(b.1), m.2.min(b.2), m.3.max(b.3)),
    );
    let (xh, base) = (nb.3 - nb.2, nb.3);
    let left = letters
        .iter()
        .flatten()
        .map(|l| bbox(l).0)
        .fold(f64::INFINITY, f64::min);
    let fmt = |v: f64| {
        let s = format!("{v:.3}");
        let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
        if s == "-0" || s.is_empty() {
            "0".to_string()
        } else {
            s
        }
    };
    println!("//! The \"newk it\" lettering of the user's bike as polygons (spec 14 Phase 15,");
    println!("//! *The \"newk it\" bike*): the six letters of this one word traced from the");
    println!("//! owner's artwork of the down tube logo - leaning and spaced as drawn - in");
    println!("//! x-heights (baseline 0 = the bottom of the n, x-height 1 = its height, the");
    println!("//! ink's left edge at 0, y up). Generated once by");
    println!("//! `cargo run -p ocw-assets --example newkit-lettering -- LOGO.png` from the");
    println!("//! artwork (never in the repository); the bike's generator needs only this");
    println!("//! table.\n");
    println!("/// A closed contour: points in x-heights.");
    println!("pub type Contour = &'static [(f32, f32)];\n");
    println!("/// Each letter with its closed contours (outer outlines and counters).");
    println!(
        "#[rustfmt::skip]\n#[allow(clippy::approx_constant)]\npub const LETTERS: &[(char, &[Contour])] = &["
    );
    let mut points = 0;
    for (ch, l) in "newkit".chars().zip(&letters) {
        println!("    ({ch:?}, &[");
        for c in l {
            // Orient the outer loops counter-clockwise in y-up, holes the other way.
            let pts: Vec<P> = c
                .iter()
                .map(|p| ((p.0 - left) / xh, (base - p.1) / xh))
                .collect();
            let is_outer = area(c).signum() == outer_sign;
            let ccw = area(&pts) > 0.0;
            let pts: Vec<P> = if ccw == is_outer {
                pts
            } else {
                pts.into_iter().rev().collect()
            };
            points += pts.len();
            let body: Vec<String> = pts
                .iter()
                .map(|p| format!("({}, {})", fmt(p.0), fmt(p.1)))
                .collect();
            println!("        &[{}],", body.join(", "));
        }
        println!("    ]),");
    }
    println!("];");
    eprintln!(
        "newkit-lettering: 6 letters, {} contours, {points} points",
        letters.iter().map(Vec::len).sum::<usize>()
    );
}
