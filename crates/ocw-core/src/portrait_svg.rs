//! The flat portrait (spec 9.2.1 P2): a small SVG drawing of the rider's
//! head and shoulders from the look's settings – the face's shape, the
//! skin, the hair's style and colour (greyed with the age), the eyes, the
//! moustache and beard, the glasses, the jersey with its collar, the
//! helmet when worn. Shown at once after sign-up and while the rendered
//! portrait (P1, P4) is not ready; the same drawing at every size.
//!
//! Pure and wasm-safe; numbers and `#RRGGBB` colours only: no text, no
//! script, no links, nothing from the rider's own words. The drawing is
//! deterministic (the same look, the same bytes) and small (≤ 8 KB).

use std::fmt::Write;

use crate::bike::{Rgb, RiderLook};
use crate::character::{BEARDS, GLASSES, HAIR_STYLES, Hairline, MOUSTACHES};
use crate::kit::contrast;

/// The largest drawing (bytes).
pub const MAX_SVG_BYTES: usize = 8 * 1024;

/// How a hair style is drawn flat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flat {
    /// No hair (bald).
    None,
    /// A thin cap (shaved, buzz cut, cornrows).
    Thin,
    /// A cap on the head (short styles).
    Cap,
    /// A cap with curls.
    Curly,
    /// A cap and hair down to the shoulders.
    Long,
    /// A cap and a tail behind the head.
    Tail,
    /// A cap and a bun on top.
    Bun,
    /// A large round volume behind the head.
    Afro,
    /// A cap and two braids.
    Braids,
}

fn flat(hair: u8) -> Flat {
    match HAIR_STYLES.get(hair as usize).copied().unwrap_or("Short") {
        "Bald" => Flat::None,
        "Shaved" | "Buzz cut" | "Cornrows" => Flat::Thin,
        "Short curly" => Flat::Curly,
        "Long" | "Mid-length" | "Long curly" | "Half-up" | "Bob" | "Long bob" | "Long wavy" => {
            Flat::Long
        }
        "Ponytail" | "Low ponytail" | "Single braid" | "Locs tied back" | "French braid" => {
            Flat::Tail
        }
        "Bun" | "Low bun" | "Messy bun" | "Braided bun" => Flat::Bun,
        "Afro" => Flat::Afro,
        "Two braids" | "Boxer braids" => Flat::Braids,
        _ => Flat::Cap,
    }
}

/// The face's half width and half height (px in the 128 box) per face
/// shape ([`crate::character::FACES`]).
fn face_size(face: u8) -> (i32, i32) {
    match face {
        1 => (23, 31), // fine
        2 => (27, 30), // square
        3 => (28, 29), // round
        4 => (23, 34), // long
        _ => (25, 31), // classic
    }
}

/// The SVG drawing of `look` (128 × 128, scalable; transparent
/// background). `helmet`: the helmet on (Q3: off by default).
pub fn portrait_svg(look: &RiderLook, helmet: bool) -> String {
    let c = look.character.validated();
    let d = look.design.validated();
    let skin = c.skin_colour();
    let line = c.skin_line_colour();
    let hair = c.hair_shown();
    let facial = c.facial_hair_shown();
    let jersey = look.jersey;
    let collar = d.second.unwrap_or_else(|| contrast(jersey));
    let (fw, fh) = face_size(c.face);
    // The head's middle and the chin.
    let (cx, cy) = (64, 52);
    let top = cy - fh;
    let chin = cy + fh;
    let mut s = String::with_capacity(2048);
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128" width="128" height="128">"#
    );
    // Hair behind the head (long, tails, afro).
    let style = flat(c.hair);
    match style {
        Flat::Afro => {
            let _ = write!(
                s,
                r#"<circle cx="{cx}" cy="{}" r="{}" fill="{hair}"/>"#,
                cy - 6,
                fw + 14
            );
        }
        Flat::Long => {
            let _ = write!(
                s,
                r#"<rect x="{}" y="{}" width="{}" height="{}" rx="14" fill="{hair}"/>"#,
                cx - fw - 6,
                top - 2,
                2 * fw + 12,
                chin - top + 18
            );
        }
        Flat::Tail => {
            let _ = write!(
                s,
                r#"<ellipse cx="{}" cy="{}" rx="7" ry="16" fill="{hair}"/>"#,
                cx + fw + 2,
                cy + 8
            );
        }
        Flat::Braids => {
            for x in [cx - fw - 3, cx + fw - 3] {
                let _ = write!(
                    s,
                    r#"<rect x="{x}" y="{cy}" width="7" height="{}" rx="3" fill="{hair}"/>"#,
                    fh + 14
                );
            }
        }
        _ => {}
    }
    // The shoulders in the jersey, the collar, the neck.
    let _ = write!(
        s,
        r#"<path d="M8 128 C10 100 30 {sh} 64 {sh} C98 {sh} 118 100 120 128 Z" fill="{jersey}"/>"#,
        sh = chin + 12
    );
    let _ = write!(
        s,
        r#"<rect x="{}" y="{}" width="22" height="18" fill="{skin}"/>"#,
        cx - 11,
        chin - 6
    );
    let _ = write!(
        s,
        r#"<path d="M{} {} Q64 {} {} {}" fill="none" stroke="{collar}" stroke-width="5"/>"#,
        cx - 16,
        chin + 12,
        chin + 22,
        cx + 16,
        chin + 12
    );
    // The face.
    if c.face == 2 {
        let _ = write!(
            s,
            r#"<rect x="{}" y="{top}" width="{}" height="{}" rx="12" fill="{skin}"/>"#,
            cx - fw,
            2 * fw,
            2 * fh
        );
    } else {
        let _ = write!(
            s,
            r#"<ellipse cx="{cx}" cy="{cy}" rx="{fw}" ry="{fh}" fill="{skin}"/>"#
        );
    }
    // Ears.
    for x in [cx - fw, cx + fw] {
        let _ = write!(
            s,
            r#"<ellipse cx="{x}" cy="{}" rx="4" ry="7" fill="{skin}"/>"#,
            cy + 2
        );
    }
    // Eyes and brows.
    let eye_y = cy - 2;
    for x in [cx - 10, cx + 10] {
        let _ = write!(
            s,
            r##"<circle cx="{x}" cy="{eye_y}" r="4" fill="#FFFFFF"/><circle cx="{x}" cy="{eye_y}" r="2.2" fill="{}"/>"##,
            c.eye_colour()
        );
        let _ = write!(
            s,
            r#"<path d="M{} {} h10" stroke="{hair}" stroke-width="2.4" stroke-linecap="round"/>"#,
            x - 5,
            eye_y - 8
        );
    }
    // Nose and mouth.
    let _ = write!(
        s,
        r#"<path d="M{cx} {} l-3 9 h5" fill="none" stroke="{line}" stroke-width="1.6"/>"#,
        eye_y + 3
    );
    let _ = write!(
        s,
        r#"<path d="M{} {} Q{cx} {} {} {}" fill="none" stroke="{}" stroke-width="3" stroke-linecap="round"/>"#,
        cx - 8,
        cy + 18,
        cy + 23,
        cx + 8,
        cy + 18,
        c.lip_colour()
    );
    // Beard and moustache.
    let beard = BEARDS.get(c.beard as usize).copied().unwrap_or("None");
    match beard {
        "None" => {}
        "Stubble" | "Short stubble beard" => {
            let _ = write!(
                s,
                r#"<path d="M{} {cy} Q{} {} {cx} {} Q{} {} {} {cy}" fill="{facial}" fill-opacity="0.35"/>"#,
                cx - fw + 2,
                cx - fw + 4,
                chin + 2,
                chin + 2,
                cx + fw - 4,
                chin + 2,
                cx + fw - 2
            );
        }
        "Goatee" => {
            let _ = write!(
                s,
                r#"<ellipse cx="{cx}" cy="{}" rx="8" ry="7" fill="{facial}"/>"#,
                chin - 3
            );
        }
        "Chin strap" => {
            let _ = write!(
                s,
                r#"<path d="M{} {cy} Q{} {} {cx} {} Q{} {} {} {cy}" fill="none" stroke="{facial}" stroke-width="4"/>"#,
                cx - fw,
                cx - fw + 2,
                chin + 2,
                chin + 1,
                cx + fw - 2,
                chin + 2,
                cx + fw
            );
        }
        _ => {
            // Short boxed, full, long: below the mouth to the chin (long:
            // further).
            let extra = if beard == "Long" { 14 } else { 4 };
            let _ = write!(
                s,
                r#"<path d="M{} {} Q{} {} {cx} {} Q{} {} {} {} L{} {} Q{cx} {} {} {} Z" fill="{facial}"/>"#,
                cx - fw + 1,
                cy + 4,
                cx - fw + 2,
                chin + extra,
                chin + extra,
                cx + fw - 2,
                chin + extra,
                cx + fw - 1,
                cy + 4,
                cx + 9,
                cy + 15,
                cy + 25,
                cx - 9,
                cy + 15
            );
        }
    }
    if MOUSTACHES
        .get(c.moustache as usize)
        .copied()
        .unwrap_or("None")
        != "None"
    {
        let _ = write!(
            s,
            r#"<path d="M{} {} Q{cx} {} {} {}" fill="none" stroke="{facial}" stroke-width="4" stroke-linecap="round"/>"#,
            cx - 9,
            cy + 16,
            cy + 10,
            cx + 9,
            cy + 16
        );
    }
    // The hair on the head (or the helmet).
    if helmet {
        let _ = write!(
            s,
            r#"<path d="M{} {} C{} {} {} {} {} {} Z" fill="{}"/>"#,
            cx - fw - 5,
            cy - 6,
            cx - fw - 2,
            top - 22,
            cx + fw + 2,
            top - 22,
            cx + fw + 5,
            cy - 6,
            look.helmet
        );
    } else {
        let recede = matches!(c.hairline_shown(), Hairline::Receding | Hairline::Both);
        let front = if recede { top + 6 } else { top + 12 };
        match style {
            Flat::None => {}
            Flat::Thin => {
                let _ = write!(
                    s,
                    r#"<path d="M{} {} C{} {} {} {} {} {} Q{cx} {} {} {} Z" fill="{hair}" fill-opacity="0.55"/>"#,
                    cx - fw,
                    cy - 6,
                    cx - fw,
                    top - 4,
                    cx + fw,
                    top - 4,
                    cx + fw,
                    cy - 6,
                    front - 4,
                    cx - fw,
                    cy - 6
                );
            }
            _ => {
                let lift = if style == Flat::Afro { 6 } else { 0 };
                let _ = write!(
                    s,
                    r#"<path d="M{} {} C{} {} {} {} {} {} Q{cx} {} {} {} Z" fill="{hair}"/>"#,
                    cx - fw - 3,
                    cy - 2,
                    cx - fw - 3,
                    top - 10 - lift,
                    cx + fw + 3,
                    top - 10 - lift,
                    cx + fw + 3,
                    cy - 2,
                    front,
                    cx - fw - 3,
                    cy - 2
                );
                if style == Flat::Bun {
                    let _ = write!(
                        s,
                        r#"<circle cx="{cx}" cy="{}" r="9" fill="{hair}"/>"#,
                        top - 8
                    );
                }
                if style == Flat::Curly {
                    for i in 0..5 {
                        let _ = write!(
                            s,
                            r#"<circle cx="{}" cy="{}" r="6" fill="{hair}"/>"#,
                            cx - 20 + 10 * i,
                            top - 2 - (i % 2) * 3
                        );
                    }
                }
            }
        }
    }
    // The glasses over everything on the face.
    match GLASSES.get(c.glasses as usize).copied().unwrap_or("None") {
        "Sport wrap" => {
            let _ = write!(
                s,
                r##"<rect x="{}" y="{}" width="{}" height="9" rx="4.5" fill="#1E1E22" fill-opacity="0.85"/>"##,
                cx - fw + 2,
                eye_y - 5,
                2 * fw - 4
            );
        }
        "Round" => {
            for x in [cx - 10, cx + 10] {
                let _ = write!(
                    s,
                    r##"<circle cx="{x}" cy="{eye_y}" r="7" fill="none" stroke="#2A2A2E" stroke-width="2"/>"##
                );
            }
            let _ = write!(
                s,
                r##"<path d="M{} {eye_y} h6" stroke="#2A2A2E" stroke-width="2"/>"##,
                cx - 3
            );
        }
        _ => {}
    }
    s.push_str("</svg>");
    s
}

/// The neutral silhouette (anonymous riders, a picture that failed).
pub fn silhouette_svg() -> String {
    let grey = Rgb(0x9A9EA6);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128" width="128" height="128"><path d="M8 128 C10 100 30 95 64 95 C98 95 118 100 120 128 Z" fill="{grey}"/><ellipse cx="64" cy="52" rx="25" ry="31" fill="{grey}"/></svg>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::character::{Character, EYES, FACES, SKIN_TONES};

    fn look(f: impl FnOnce(&mut Character)) -> RiderLook {
        let mut l = RiderLook::default();
        f(&mut l.character);
        l
    }

    /// Well-formed enough for a browser's image decoder: one root, every
    /// element closed, only the elements and attributes we write.
    fn check(svg: &str) {
        assert!(svg.len() <= MAX_SVG_BYTES, "{} bytes", svg.len());
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(svg.ends_with("</svg>"));
        let lower = svg.to_lowercase();
        for bad in [
            "<script",
            "<text",
            "<a ",
            "href",
            "<image",
            "<foreignobject",
            "on",
            "style",
        ] {
            let found = if bad == "on" {
                // No event handler attributes (` onload=` …).
                lower.contains(" on")
            } else {
                lower.contains(bad)
            };
            assert!(!found, "{bad} in {svg}");
        }
        let mut depth = 0i32;
        let mut rest = svg;
        while let Some(i) = rest.find('<') {
            let end = rest[i..].find('>').expect("closed tag") + i;
            let tag = &rest[i + 1..end];
            if tag.starts_with('/') {
                depth -= 1;
            } else if !tag.ends_with('/') {
                depth += 1;
            }
            let name: String = tag
                .trim_start_matches('/')
                .chars()
                .take_while(|c| c.is_ascii_alphabetic())
                .collect();
            assert!(
                ["svg", "path", "rect", "circle", "ellipse"].contains(&name.as_str()),
                "{name}"
            );
            rest = &rest[end + 1..];
        }
        assert_eq!(depth, 0, "{svg}");
    }

    #[test]
    fn every_choice_draws_a_small_valid_svg() {
        for h in 0..HAIR_STYLES.len() as u8 {
            check(&portrait_svg(&look(|c| c.hair = h), false));
        }
        for b in 0..BEARDS.len() as u8 {
            check(&portrait_svg(&look(|c| c.beard = b), false));
        }
        for m in 0..MOUSTACHES.len() as u8 {
            check(&portrait_svg(&look(|c| c.moustache = m), false));
        }
        for g in 0..GLASSES.len() as u8 {
            check(&portrait_svg(&look(|c| c.glasses = g), false));
        }
        for t in 0..SKIN_TONES.len() as u8 {
            check(&portrait_svg(&look(|c| c.skin = t), false));
        }
        for f in 0..FACES.len() as u8 {
            check(&portrait_svg(&look(|c| c.face = f), true));
        }
        for e in 0..EYES.len() as u8 {
            check(&portrait_svg(&look(|c| c.eyes = e), false));
        }
        check(&silhouette_svg());
    }

    #[test]
    fn deterministic_and_following_the_look() {
        let a = look(|c| {
            c.hair = 4;
            c.beard = 4;
            c.glasses = 2;
        });
        assert_eq!(portrait_svg(&a, false), portrait_svg(&a, false));
        let mut b = a;
        b.jersey = Rgb(0x123456);
        assert!(portrait_svg(&b, false).contains("#123456"));
        assert_ne!(portrait_svg(&a, false), portrait_svg(&b, false));
        // The helmet hides the hair.
        assert!(portrait_svg(&a, true).contains(&a.helmet.to_string()));
        let skin = a.character.skin_colour().to_string();
        assert!(portrait_svg(&a, false).contains(&skin));
    }
}
