//! The on-screen letter grid of the menu's text fields (spec 3.2.1 *Text
//! fields*): text without a keyboard – a gamepad, a device with arrows
//! only, a touch screen without the phone keyboard – as on game consoles.
//! Pure and wasm-safe; `ocw_ui::text_entry` draws it as a grid page and
//! feeds it the keys, pad buttons and taps of both apps.
//!
//! Three pages of 40 characters – letters, digits and `- ' . ,`; the
//! common accented letters (ä ö ü ß é è à ç ñ …); the signs of links and
//! codes (`. : / ? = & _ @ %` …) – over one row of controls: *Aa* (the
//! next letter in capitals), the next page, ‹ › (the cursor), *space*,
//! *del* and *OK*. The arrows / d-pad move ([`LetterGrid::step`]; off the
//! top or bottom row the grid hands the move to the menu: down goes on to
//! the rows under the field, the search's results), Enter / A types the
//! focused key ([`LetterGrid::press`]), Backspace / B deletes and on an
//! empty field closes the grid ([`LetterGrid::back`]), Tab / Y turns the
//! page, Start / *OK* ends.

use super::join::TextField;
use super::pages::Activate;

/// The commands of the rows that start typing into a text field: the
/// place search, Ride → Join's link and fingerprint, the imported GPX
/// route's name, the ANT+ network key, the sign-in code. A touch on such a
/// row in the browser raises the phone's keyboard (the page focuses its
/// text input in the touch's own handler, as iOS asks).
pub const TYPING_LINES: [&str; 5] = [
    super::places::TYPE_COMMAND,
    super::gpx_preview::NAME_COMMAND,
    "ant.key.edit",
    "account code",
    "join.edit",
];

/// Whether a row's activation starts typing into a text field.
pub fn starts_typing(a: &Activate) -> bool {
    let Activate::Command(line) = a else {
        return false;
    };
    let line = line.trim();
    TYPING_LINES
        .iter()
        .any(|t| line == *t || (*t == "join.edit" && line.starts_with("join.edit ")))
}

/// Keys per row.
pub const COLUMNS: usize = 10;
/// The character pages.
pub const PAGES: usize = 3;

/// The characters of each page, row by row ([`COLUMNS`] per row).
const PAGE_CHARS: [&str; PAGES] = [
    "abcdefghijklmnopqrstuvwxyz-'.,1234567890",
    "äöüßéèêëàâáãåçñóòôõøíìîïúùûýÿæœ-'.,/&()?",
    "1234567890.:/?=&_@%#+!()[]~;,*$<>|{}^\"`\\",
];

/// The page key's label: the page it turns to.
const PAGE_LABELS: [&str; PAGES] = ["äöß", "#@:", "abc"];

/// One key of the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// The next letter in capitals (once).
    Shift,
    /// The next page.
    Page,
    /// The cursor one character left / right.
    Left,
    Right,
    Space,
    Backspace,
    Ok,
}

/// The controls under the characters.
const CONTROLS: [Key; 7] = [
    Key::Shift,
    Key::Page,
    Key::Left,
    Key::Right,
    Key::Space,
    Key::Backspace,
    Key::Ok,
];

/// How a key, a move or Back ended the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridEnd {
    /// *OK* / Start: the text is done (as Enter).
    Ok,
    /// B / Backspace on an empty field: closed (as Esc).
    Close,
}

/// A move off the grid's top or bottom row: the menu takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Up,
    Down,
}

/// The grid's state: the page, the focused key, Shift.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LetterGrid {
    pub page: usize,
    pub focus: usize,
    pub shift: bool,
}

impl LetterGrid {
    pub fn new() -> Self {
        Self::default()
    }

    /// The keys of the current page in the grid's order.
    pub fn keys(&self) -> Vec<Key> {
        PAGE_CHARS[self.page % PAGES]
            .chars()
            .map(Key::Char)
            .chain(CONTROLS)
            .collect()
    }

    /// What each key shows (letters in capitals while Shift is on).
    pub fn labels(&self) -> Vec<String> {
        self.keys()
            .into_iter()
            .map(|k| match k {
                Key::Char(c) if self.shift => c.to_uppercase().collect(),
                Key::Char(c) => c.to_string(),
                Key::Shift => if self.shift { "AA" } else { "Aa" }.into(),
                Key::Page => PAGE_LABELS[self.page % PAGES].into(),
                Key::Left => "‹".into(),
                Key::Right => "›".into(),
                Key::Space => "space".into(),
                Key::Backspace => "del".into(),
                Key::Ok => "OK".into(),
            })
            .collect()
    }

    fn len(&self) -> usize {
        self.keys().len()
    }

    fn rows(&self) -> usize {
        self.len().div_ceil(COLUMNS)
    }

    /// The keys in row `r`.
    fn row_len(&self, r: usize) -> usize {
        (self.len() - r * COLUMNS).min(COLUMNS)
    }

    /// Moves the focus by `dx` columns (wrapping in the row) or `dy` rows
    /// (a short last row: its last key). Off the top or bottom row the
    /// focus stays and the move is the menu's ([`Edge`]).
    pub fn step(&mut self, dx: i32, dy: i32) -> Option<Edge> {
        let (mut r, mut c) = (self.focus / COLUMNS, self.focus % COLUMNS);
        if dy < 0 {
            if r == 0 {
                return Some(Edge::Up);
            }
            r -= 1;
        } else if dy > 0 {
            if r + 1 >= self.rows() {
                return Some(Edge::Down);
            }
            r += 1;
        }
        let n = self.row_len(r) as i32;
        c = (c as i32).min(n - 1).max(0) as usize;
        if dx != 0 {
            c = (c as i32 + dx).rem_euclid(n) as usize;
        }
        self.focus = r * COLUMNS + c;
        None
    }

    /// Turns to the next page (Tab / Y); the focus stays where it is.
    pub fn next_page(&mut self) {
        self.page = (self.page + 1) % PAGES;
        self.focus = self.focus.min(self.len() - 1);
    }

    /// Types the focused key into `f` (Enter / A).
    pub fn press(&mut self, f: &mut TextField) -> Option<GridEnd> {
        self.press_at(self.focus, f)
    }

    /// Types key `i` (a tap or a click on it; it takes the focus).
    pub fn press_at(&mut self, i: usize, f: &mut TextField) -> Option<GridEnd> {
        let key = *self.keys().get(i)?;
        self.focus = i;
        match key {
            Key::Char(c) => {
                let s: String = if self.shift {
                    c.to_uppercase().collect()
                } else {
                    c.to_string()
                };
                f.insert(&s);
                self.shift = false;
            }
            Key::Shift => self.shift = !self.shift,
            Key::Page => self.next_page(),
            Key::Left => f.left(),
            Key::Right => f.right(),
            Key::Space => f.insert(" "),
            Key::Backspace => f.backspace(),
            Key::Ok => return Some(GridEnd::Ok),
        }
        None
    }

    /// B / Backspace: deletes the character before the cursor; on an
    /// empty field it closes the grid.
    pub fn back(&mut self, f: &mut TextField) -> Option<GridEnd> {
        if f.text.is_empty() {
            return Some(GridEnd::Close);
        }
        f.backspace();
        None
    }

    /// The control hint under the grid.
    pub fn hint(&self) -> &'static str {
        "Arrows move  Enter/A type  Bksp/B delete  Tab/Y page  Start OK"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows of the text fields are known by their commands (the
    /// browser's page focuses its input on a touch there).
    #[test]
    fn the_text_field_rows_are_known() {
        let c = |l: &str| Activate::Command(l.into());
        for l in [
            "place.type",
            "join.edit link",
            "join.edit fingerprint",
            "gpx.name",
            "ant.key.edit",
            "account code",
        ] {
            assert!(starts_typing(&c(l)), "{l}");
        }
        for l in [
            "place.search x",
            "gpx.name Tour",
            "account signin",
            "join.editor",
        ] {
            assert!(!starts_typing(&c(l)), "{l}");
        }
        assert!(!starts_typing(&Activate::Run("place.type".into())));
    }

    fn typed(g: &mut LetterGrid, f: &mut TextField, keys: &[usize]) {
        for &k in keys {
            g.press_at(k, f);
        }
    }

    /// Every page has 40 characters in four full rows, then the seven
    /// controls; the second page has the common accented letters, the
    /// third the signs of links.
    #[test]
    fn the_pages_have_their_characters_and_the_controls() {
        for (p, chars) in PAGE_CHARS.iter().enumerate() {
            let g = LetterGrid {
                page: p,
                ..Default::default()
            };
            assert_eq!(chars.chars().count(), 4 * COLUMNS, "page {p}");
            let keys = g.keys();
            assert_eq!(keys.len(), 47);
            assert_eq!(&keys[40..], &CONTROLS);
        }
        let all: String = PAGE_CHARS.concat();
        for c in "abcdefghijklmnopqrstuvwxyz0123456789-' äöüßéèàçñ.:/?=&_@%".chars() {
            assert!(c == ' ' || all.contains(c), "{c}");
        }
        assert!(PAGE_CHARS[1].contains('ß') && PAGE_CHARS[1].contains('ñ'));
        let labels = LetterGrid::new().labels();
        assert_eq!(labels[0], "a");
        assert_eq!(&labels[40..], ["Aa", "äöß", "‹", "›", "space", "del", "OK"]);
    }

    /// The arrows move inside the grid (wrapping in a row, the short last
    /// row's last key from under its end); off the top or the bottom the
    /// menu gets the move.
    #[test]
    fn the_arrows_move_and_hand_the_edges_to_the_menu() {
        let mut g = LetterGrid::new();
        assert_eq!(g.step(-1, 0), None);
        assert_eq!(g.focus, 9, "wraps to the row's end");
        assert_eq!(g.step(1, 0), None);
        assert_eq!(g.focus, 0);
        assert_eq!(g.step(0, -1), Some(Edge::Up));
        assert_eq!(g.focus, 0);
        g.focus = 39; // "0", the last digit
        assert_eq!(g.step(0, 1), None);
        assert_eq!(g.focus, 46, "OK: the last of the seven controls");
        assert_eq!(g.step(0, 1), Some(Edge::Down));
        assert_eq!(g.step(1, 0), None);
        assert_eq!(g.focus, 40, "wraps in the short row");
        assert_eq!(g.step(0, -1), None);
        assert_eq!(g.focus, 30);
    }

    /// Enter / a tap types; Shift capitalises one letter; space, the
    /// cursor keys, del; OK ends; B deletes, then closes on an empty field.
    #[test]
    fn keys_type_into_the_field() {
        let mut g = LetterGrid::new();
        let mut f = TextField::default();
        g.press_at(40, &mut f); // Shift
        typed(&mut g, &mut f, &[1, 0, 3]); // B a d
        assert_eq!(f.text, "Bad");
        g.press_at(44, &mut f); // space
        g.next_page();
        typed(&mut g, &mut f, &[0]); // ä
        assert_eq!(f.text, "Bad ä");
        g.press_at(42, &mut f); // ‹
        g.press_at(45, &mut f); // del: the space
        assert_eq!(f.text, "Badä");
        g.press_at(43, &mut f); // ›
        g.focus = 41;
        assert_eq!(g.press(&mut f), None);
        assert_eq!(g.page, 2, "the page key turns the page");
        assert_eq!(g.press_at(46, &mut f), Some(GridEnd::Ok));
        assert_eq!(g.back(&mut f), None);
        assert_eq!(f.text, "Bad");
        f.clear();
        assert_eq!(g.back(&mut f), Some(GridEnd::Close));
        assert_eq!(g.press_at(99, &mut f), None, "no key there");
    }
}
