//! The page as a Windows dialog template: made here, so its layout is
//! tested on every system. A standard dialog brings the keyboard, Narrator,
//! high contrast and the scaling of the display by itself.

use crate::data::Kind;
use crate::text::Text;

pub const ID_OK: u16 = 1;
pub const ID_CANCEL: u16 = 2;
/// The checkbox of the n-th kind; its places are at `ID_PLACES + n`.
pub const ID_KIND: u16 = 100;
pub const ID_PLACES: u16 = 200;
const ID_TEXT: u16 = 300;

/// The page's size in dialog units.
pub const WIDTH: i16 = 330;

const WS_VISIBLE: u32 = 0x1000_0000;
const STYLE: u32 = 0x80 | 0x0800 | 0x40 | 0x8000_0000 | 0x00C0_0000 | 0x0008_0000 | WS_VISIBLE;

const BUTTON: u16 = 0x80;
const STATIC: u16 = 0x82;
const WS_CHILD_VISIBLE: u32 = 0x5000_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const BS_DEFPUSHBUTTON: u32 = 1;
const BS_AUTOCHECKBOX: u32 = 3;
const SS_NOPREFIX: u32 = 0x80;
const SS_EDITCONTROL: u32 = 0x2000;

/// One control.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub class: u16,
    pub style: u32,
    pub x: i16,
    pub y: i16,
    pub w: i16,
    pub h: i16,
    pub id: u16,
    pub text: String,
}

/// The controls and the page's height.
pub fn layout(t: &Text, moved: Option<&str>) -> (Vec<Item>, i16) {
    let mut items = Vec::new();
    let mut add = |class, style, (x, y, w, h), id, text: &str| {
        items.push(Item {
            class,
            style: style | WS_CHILD_VISIBLE,
            x,
            y,
            w,
            h,
            id,
            text: text.to_string(),
        });
    };
    let text = SS_NOPREFIX;
    let inner = WIDTH - 20;
    let mut y = 10;
    add(STATIC, text, (10, y, inner, 26), ID_TEXT, t.intro);
    y += 32;
    for (i, k) in Kind::ALL.into_iter().enumerate() {
        let i = i as u16;
        // Disabled until what is there is known.
        add(
            BUTTON,
            BS_AUTOCHECKBOX | WS_TABSTOP | WS_DISABLED,
            (10, y, inner, 10),
            ID_KIND + i,
            &format!("{} \u{2013} {}", t.kind(k), t.measuring),
        );
        add(
            STATIC,
            text | SS_EDITCONTROL,
            (22, y + 11, inner - 12, 18),
            ID_PLACES + i,
            "",
        );
        y += 34;
    }
    add(STATIC, text, (10, y, inner, 9), ID_TEXT + 1, t.keys);
    y += 13;
    if let Some(m) = moved {
        let s = t.moved.replace("{}", m);
        add(
            STATIC,
            text | SS_EDITCONTROL,
            (10, y, inner, 26),
            ID_TEXT + 2,
            &s,
        );
        y += 30;
    }
    y += 4;
    let (bw, bh) = (70, 14);
    add(
        BUTTON,
        BS_DEFPUSHBUTTON | WS_TABSTOP | WS_DISABLED,
        (WIDTH - 10 - 2 * bw - 5, y, bw, bh),
        ID_OK,
        t.uninstall,
    );
    add(
        BUTTON,
        WS_TABSTOP,
        (WIDTH - 10 - bw, y, bw, bh),
        ID_CANCEL,
        t.cancel,
    );
    (items, y + bh + 8)
}

/// The page as a `DLGTEMPLATEEX` (Segoe UI 9), in 32-bit words: the memory
/// has to be aligned to four bytes.
pub fn template(t: &Text, moved: Option<&str>) -> Vec<u32> {
    // Modal frame, centred, title bar with a close button, own font,
    // visible.
    let (items, height) = layout(t, moved);
    let mut w: Vec<u16> = Vec::new();
    let long = |w: &mut Vec<u16>, v: u32| w.extend([v as u16, (v >> 16) as u16]);
    let text = |w: &mut Vec<u16>, s: &str| w.extend(s.encode_utf16().chain([0]));
    w.extend([1, 0xFFFF]);
    long(&mut w, 0); // help id
    long(&mut w, 0); // extended style
    long(&mut w, STYLE);
    w.extend([items.len() as u16, 0, 0, WIDTH as u16, height as u16]);
    w.extend([0, 0]); // no menu, the standard class
    text(&mut w, t.title);
    w.extend([9, 400, 0x0100]); // points, weight, not italic + default charset
    text(&mut w, "Segoe UI");
    for i in &items {
        if w.len() % 2 == 1 {
            w.push(0);
        }
        long(&mut w, 0);
        long(&mut w, 0);
        long(&mut w, i.style);
        w.extend([i.x as u16, i.y as u16, i.w as u16, i.h as u16]);
        long(&mut w, u32::from(i.id));
        w.extend([0xFFFF, i.class]);
        text(&mut w, &i.text);
        w.push(0); // no creation data
    }
    if w.len() % 2 == 1 {
        w.push(0);
    }
    w.as_chunks::<2>()
        .0
        .iter()
        .map(|p| u32::from(p[0]) | (u32::from(p[1]) << 16))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{ENGLISH, GERMAN};

    /// Everything on the page, nothing on another control, a checkbox and
    /// its places per kind, two buttons.
    #[test]
    fn the_controls_fit() {
        for t in [&ENGLISH, &GERMAN] {
            for moved in [None, Some("D:\\Rides\\OCW")] {
                let (items, height) = layout(t, moved);
                for (n, a) in items.iter().enumerate() {
                    assert!(a.x >= 0 && a.y >= 0 && a.x + a.w <= WIDTH && a.y + a.h <= height);
                    for b in &items[n + 1..] {
                        let apart = a.x + a.w <= b.x
                            || b.x + b.w <= a.x
                            || a.y + a.h <= b.y
                            || b.y + b.h <= a.y;
                        assert!(apart, "{a:?} on {b:?}");
                        assert_ne!(a.id, b.id);
                    }
                }
                for n in 0..4 {
                    assert!(items.iter().any(|i| i.id == ID_KIND + n));
                    assert!(items.iter().any(|i| i.id == ID_PLACES + n));
                }
                // A line of the page holds about 80 characters of Segoe UI 9.
                assert!(t.intro.chars().count() <= 3 * 85, "{}", t.intro.len());
                assert_eq!(
                    items.iter().any(|i| i.text.contains("D:\\")),
                    moved.is_some()
                );
            }
        }
    }

    #[test]
    fn the_template_has_its_header() {
        let w = template(&ENGLISH, None);
        assert_eq!(w[0], 0xFFFF_0001);
        assert_ne!(w[3] & WS_VISIBLE, 0, "the page has to be seen");
        assert_eq!(w[4] & 0xFFFF, layout(&ENGLISH, None).0.len() as u32);
    }
}
