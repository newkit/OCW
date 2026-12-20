//! In-place letter selection in the menu's text fields (spec 3.2.1 *Text
//! fields*): text without a keyboard – a gamepad, a device with arrows
//! only – typed right in the field's row, as arcade high-score tables do.
//! No panel, no on-screen keyboard: the row shows the text with the
//! **cursor letter** highlighted (the character at the cursor, or an empty
//! slot `_` after the last one).
//!
//! - ↑ / ↓ (d-pad, left stick) turn the cursor letter through the field's
//!   alphabet ([`Letters::alphabet`]), wrapping around; held, they repeat
//!   faster and faster ([`LetterRepeat`]).
//! - → confirms the letter and moves on; on the empty slot after the text
//!   it adds a space (once).
//! - ← moves back; on the empty slot after the text it deletes the last
//!   letter.
//! - Y / Caps Lock turns the cursor letter's case.
//!
//! A new letter (↑ / ↓ on the empty slot) starts at the previous letter or
//! digit of the text (spaces and signs skipped), at the alphabet's first letter when there is
//! none: doubled letters cost one press, and on average the next letter of
//! a word is nearer to the last one (8.7 steps for random letters) than to
//! a fixed `a` (12.5). Capitals: in names and places ([`Letters::Words`])
//! a new letter at the start or after a space or `-` is a capital ("Bad
//! Herrenalb", "Baden-Baden"), the others small; turning a letter keeps
//! its case. Codes are capitals ([`Letters::Upper`]), links small
//! ([`Letters::Lower`]), hex fields have their 16 digits only.
//!
//! Pure and wasm-safe; `ocw_ui::text_entry` feeds it the keys and pad
//! buttons of both apps and draws the highlight.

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

/// The letters of a text field (small; capitals by [`Letters`]' rule or
/// Y): space, a–z, the digits, the common accented letters, the signs of
/// names, links and codes.
pub const TEXT: &str =
    " abcdefghijklmnopqrstuvwxyz0123456789äöüßéèêëàâáçñóòôøíìîúùûåæœ-.,'/&@_:?=%#+!()~;";
/// A hex field's digits: the ANT+ network key.
pub const HEX_UPPER: &str = "0123456789ABCDEF";
/// A certificate fingerprint's digits.
pub const HEX_LOWER: &str = "0123456789abcdef";

/// What a field's letters are and how capitals come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Letters {
    /// Names and places: a new letter at the start or after a space or
    /// `-` is a capital.
    #[default]
    Words,
    /// Links: small letters (Y makes a capital).
    Lower,
    /// Codes (the sign-in code): capitals (Y makes a small one).
    Upper,
    /// Hex digits 0–9 A–F (the ANT+ network key).
    HexUpper,
    /// Hex digits 0–9 a–f (a certificate fingerprint).
    HexLower,
}

impl Letters {
    /// The characters ↑ / ↓ turn through, in order.
    pub fn alphabet(self) -> &'static str {
        match self {
            Letters::Words | Letters::Lower | Letters::Upper => TEXT,
            Letters::HexUpper => HEX_UPPER,
            Letters::HexLower => HEX_LOWER,
        }
    }

    fn hex(self) -> bool {
        matches!(self, Letters::HexUpper | Letters::HexLower)
    }

    /// The letter a new position starts at when the text has none before
    /// it.
    fn first(self) -> char {
        if self.hex() { '0' } else { 'a' }
    }

    /// Whether a new letter after `before` is a capital.
    fn capital_after(self, before: Option<char>) -> bool {
        match self {
            Letters::Words => before.is_none_or(|c| c == ' ' || c == '-'),
            Letters::Upper => true,
            _ => false,
        }
    }

    /// The one-line hint under the field (`search`: the field finds
    /// results under it, X / Tab jumps there).
    pub fn hint(self, search: bool) -> String {
        let mut h = String::from("↑↓ letter · → next · ← back");
        h.push_str(if search { " · A search" } else { " · A done" });
        h.push_str(" · B leave");
        if search {
            h.push_str(" · X results");
        }
        if !self.hex() {
            h.push_str(" · Y Aa");
        }
        h
    }
}

fn chars(f: &TextField) -> Vec<char> {
    f.text.chars().collect()
}

fn set_chars(f: &mut TextField, c: &[char]) {
    f.text = c.iter().collect();
    f.cursor = f.cursor.min(c.len());
}

/// `c` in capitals or small (a letter whose capital is more than one
/// character, `ß`, stays as it is).
fn with_case(c: char, upper: bool) -> char {
    let mut it: Box<dyn Iterator<Item = char>> = if upper {
        Box::new(c.to_uppercase())
    } else {
        Box::new(c.to_lowercase())
    };
    match (it.next(), it.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

fn has_case(c: char) -> bool {
    with_case(c, true) != with_case(c, false)
}

/// Where `c` is in `alphabet`, in either case.
fn index_of(alphabet: &[char], c: char) -> Option<usize> {
    let (small, big) = (with_case(c, false), with_case(c, true));
    alphabet
        .iter()
        .position(|a| *a == c || *a == small || *a == big)
}

/// The cursor letter: the character at the cursor (`None`: the empty slot
/// after the text).
pub fn cursor_letter(f: &TextField) -> Option<char> {
    f.text.chars().nth(f.cursor)
}

/// ↑ (`dir` +1) / ↓ (−1), `steps` times: turns the cursor letter through
/// the alphabet, wrapping; on the empty slot the first step puts a new
/// letter there (the previous letter of the text, see the module).
pub fn cycle(f: &mut TextField, letters: Letters, dir: i32, steps: u32) {
    if steps == 0 || dir == 0 {
        return;
    }
    let mut c = chars(f);
    let alphabet: Vec<char> = letters.alphabet().chars().collect();
    let n = alphabet.len() as i32;
    let at = f.cursor.min(c.len());
    let before = at.checked_sub(1).map(|i| c[i]);
    let mut steps = steps;
    let (mut i, upper) = if at == c.len() {
        // A new letter: from the previous one in the alphabet (spaces
        // skipped), or the first.
        let first = index_of(&alphabet, letters.first()).unwrap_or(0);
        let i = c[..at]
            .iter()
            .rev()
            .filter(|ch| ch.is_alphanumeric())
            .find_map(|&ch| index_of(&alphabet, ch))
            .unwrap_or(first) as i32;
        c.push(alphabet[i as usize]);
        steps -= 1;
        (i, letters.capital_after(before))
    } else {
        let cur = c[at];
        let small = with_case(cur, false);
        let i = index_of(&alphabet, cur).map_or(-1, |i| i as i32);
        let upper = if has_case(cur) {
            cur != small
        } else {
            letters.capital_after(before)
        };
        (i, upper)
    };
    i = (i + dir * steps as i32).rem_euclid(n);
    let ch = alphabet[i as usize];
    c[at] = if letters.hex() {
        ch
    } else {
        with_case(ch, upper)
    };
    set_chars(f, &c);
    f.cursor = at;
}

/// →: confirms the cursor letter and moves on; on the empty slot after a
/// text that does not end in a space, adds one.
pub fn next(f: &mut TextField) {
    let c = chars(f);
    if f.cursor < c.len() {
        f.cursor += 1;
    } else if c.last().is_some_and(|l| *l != ' ') {
        f.text.push(' ');
        f.cursor = c.len() + 1;
    }
}

/// ←: moves back; on the empty slot after the text it deletes the last
/// letter.
pub fn back(f: &mut TextField) {
    let n = f.text.chars().count();
    if f.cursor >= n {
        f.backspace();
    } else {
        f.left();
    }
}

/// Y / Caps Lock: the cursor letter in the other case (hex fields keep
/// theirs).
pub fn toggle_case(f: &mut TextField, letters: Letters) {
    if letters.hex() {
        return;
    }
    let mut c = chars(f);
    let Some(cur) = c.get(f.cursor).copied() else {
        return;
    };
    let small = with_case(cur, false);
    c[f.cursor] = with_case(cur, cur == small);
    set_chars(f, &c);
}

/// Held before the first repeat (s).
pub const REPEAT_DELAY_S: f64 = 0.4;
/// The first repeats' interval (s); each repeat is [`REPEAT_SPEEDUP`]
/// shorter, down to [`REPEAT_FASTEST_S`].
pub const REPEAT_FIRST_S: f64 = 0.16;
pub const REPEAT_SPEEDUP: f64 = 0.85;
pub const REPEAT_FASTEST_S: f64 = 0.035;

/// The repeat of a held ↑ / ↓: one step at once, after [`REPEAT_DELAY_S`]
/// one per interval, the interval shrinking with every repeat (a long
/// hold races through the alphabet, a tap is one letter).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LetterRepeat {
    dir: i32,
    wait_s: f64,
    interval_s: f64,
}

impl LetterRepeat {
    /// This frame's steps (signed: + up, − down) for `held` (the
    /// direction held now, 0 none) and `tapped` (pressed this frame, for a
    /// tap shorter than a frame).
    pub fn update(&mut self, held: i32, tapped: i32, dt: f64) -> i32 {
        if held == 0 {
            self.dir = 0;
            return tapped;
        }
        if held != self.dir {
            self.dir = held;
            self.wait_s = REPEAT_DELAY_S;
            self.interval_s = REPEAT_FIRST_S;
            return held;
        }
        self.wait_s -= dt;
        let mut steps = 0;
        while self.wait_s <= 0.0 && steps < 8 {
            steps += 1;
            self.wait_s += self.interval_s;
            self.interval_s = (self.interval_s * REPEAT_SPEEDUP).max(REPEAT_FASTEST_S);
        }
        held * steps
    }

    pub fn reset(&mut self) {
        *self = Self::default();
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

    fn up(f: &mut TextField, l: Letters, n: u32) {
        cycle(f, l, 1, n);
    }

    fn down(f: &mut TextField, l: Letters, n: u32) {
        cycle(f, l, -1, n);
    }

    /// The alphabet: space, a–z, the digits, the accented letters, the
    /// signs; every character once.
    #[test]
    fn the_alphabet_has_letters_digits_accents_and_signs() {
        let a: Vec<char> = TEXT.chars().collect();
        assert_eq!(a[0], ' ');
        assert_eq!(&TEXT[1..27], "abcdefghijklmnopqrstuvwxyz");
        assert_eq!(&TEXT[27..37], "0123456789");
        for c in "äöüßéèàçñ-.,'/&@_".chars() {
            assert!(a.contains(&c), "{c}");
        }
        let mut sorted = a.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), a.len(), "no character twice");
    }

    /// ↑ / ↓ turn the cursor letter and wrap around the alphabet; the
    /// first step on the empty slot puts the start letter there.
    #[test]
    fn up_and_down_cycle_the_letter_and_wrap() {
        let l = Letters::Lower;
        let mut f = TextField::default();
        up(&mut f, l, 1);
        assert_eq!((f.text.as_str(), f.cursor), ("a", 0), "the start: a");
        up(&mut f, l, 2);
        assert_eq!(f.text, "c");
        down(&mut f, l, 3);
        assert_eq!(f.text, " ", "a, then the space");
        down(&mut f, l, 1);
        assert_eq!(f.text, ";", "wraps to the last sign");
        up(&mut f, l, 2);
        assert_eq!(f.text, "a");
        // A whole turn comes back.
        let n = TEXT.chars().count() as u32;
        up(&mut f, l, n);
        assert_eq!(f.text, "a");
        // Digits and accents are in the turn.
        up(&mut f, l, 26);
        assert_eq!(f.text, "0");
        up(&mut f, l, 10);
        assert_eq!(f.text, "ä");
    }

    /// → confirms and moves on (a new letter starts at the previous one),
    /// → on the empty slot adds one space; ← moves back, on the empty slot
    /// it deletes the last letter.
    #[test]
    fn right_and_left_move_add_spaces_and_delete() {
        let l = Letters::Lower;
        let mut f = TextField::default();
        up(&mut f, l, 2); // b
        next(&mut f);
        assert_eq!((f.text.as_str(), f.cursor), ("b", 1));
        up(&mut f, l, 1);
        assert_eq!(f.text, "bb", "a new letter starts at the previous one");
        down(&mut f, l, 1);
        assert_eq!(f.text, "ba");
        next(&mut f);
        next(&mut f);
        assert_eq!(
            (f.text.as_str(), f.cursor),
            ("ba ", 3),
            "→ on the slot: a space"
        );
        next(&mut f);
        assert_eq!(f.text, "ba ", "only one");
        up(&mut f, l, 1);
        assert_eq!(f.text, "ba a", "after a space: the last letter before it");
        // ← moves back onto the letters, then turns the one there.
        back(&mut f);
        back(&mut f);
        assert_eq!(f.cursor, 1);
        up(&mut f, l, 1);
        assert_eq!(f.text, "bb a");
        // ← on the slot deletes.
        f.end();
        back(&mut f);
        assert_eq!((f.text.as_str(), f.cursor), ("bb ", 3));
        back(&mut f);
        back(&mut f);
        assert_eq!(f.text, "b");
        back(&mut f);
        back(&mut f);
        assert_eq!((f.text.as_str(), f.cursor), ("", 0));
        back(&mut f);
        assert_eq!(f.text, "", "nothing left to delete");
    }

    /// Names: capitals at the start and after a space or `-`, small
    /// otherwise; turning keeps the case; Y turns it.
    #[test]
    fn capitals_start_the_words_of_names_and_y_turns_them() {
        let l = Letters::Words;
        let mut f = TextField::default();
        up(&mut f, l, 2);
        assert_eq!(f.text, "B");
        up(&mut f, l, 1);
        assert_eq!(f.text, "C", "turning keeps the capital");
        down(&mut f, l, 1);
        next(&mut f);
        down(&mut f, l, 2); // from b: b, a
        assert_eq!(f.text, "Ba");
        next(&mut f);
        up(&mut f, l, 4); // a b c d
        next(&mut f);
        next(&mut f); // a space
        up(&mut f, l, 5); // d e f g h
        assert_eq!(f.text, "Bad H");
        toggle_case(&mut f, l);
        assert_eq!(f.text, "Bad h");
        toggle_case(&mut f, l);
        next(&mut f);
        f.insert("-");
        down(&mut f, l, 2);
        assert_eq!(f.text, "Bad H-G", "after - a capital, from the h");
        // ß has no single capital: it stays.
        let mut f = TextField::new("ß");
        f.home();
        toggle_case(&mut f, l);
        assert_eq!(f.text, "ß");
        // Links are small, codes capitals.
        let mut f = TextField::default();
        up(&mut f, Letters::Lower, 1);
        assert_eq!(f.text, "a");
        let mut f = TextField::default();
        up(&mut f, Letters::Upper, 1);
        next(&mut f);
        up(&mut f, Letters::Upper, 1);
        assert_eq!(f.text, "AA");
    }

    /// A hex field turns through 0–9 A–F only; Y does nothing.
    #[test]
    fn a_hex_field_has_its_sixteen_digits_only() {
        let l = Letters::HexUpper;
        let mut f = TextField::default();
        up(&mut f, l, 1);
        assert_eq!(f.text, "0");
        down(&mut f, l, 1);
        assert_eq!(f.text, "F", "wraps");
        up(&mut f, l, 11);
        assert_eq!(f.text, "A");
        toggle_case(&mut f, l);
        assert_eq!(f.text, "A");
        next(&mut f);
        up(&mut f, l, 2);
        assert_eq!(f.text, "AB", "from the A");
        // A letter typed by the keyboard outside the alphabet: the turn
        // starts at the first digit.
        let mut f = TextField::new("z");
        f.home();
        up(&mut f, l, 1);
        assert_eq!(f.text, "0");
        let mut f = TextField::default();
        down(&mut f, Letters::HexLower, 2);
        assert_eq!(f.text, "f");
    }

    /// A held ↑ / ↓: one step, then after the delay faster and faster; a
    /// tap shorter than a frame is one step; letting go stops.
    #[test]
    fn a_held_key_repeats_faster_and_faster() {
        let mut r = LetterRepeat::default();
        assert_eq!(r.update(1, 1, 0.016), 1);
        let mut t = 0.0;
        let mut steps = 0;
        while t < REPEAT_DELAY_S - 0.02 {
            steps += r.update(1, 0, 0.016);
            t += 0.016;
        }
        assert_eq!(steps, 0, "nothing during the delay");
        // The next second: the intervals shrink.
        let mut first_half = 0;
        let mut second_half = 0;
        for k in 0..60 {
            let s = r.update(1, 0, 1.0 / 60.0);
            if k < 30 {
                first_half += s;
            } else {
                second_half += s;
            }
        }
        assert!(first_half >= 3, "{first_half}");
        assert!(second_half > first_half, "{first_half} {second_half}");
        // Long holds cap at the fastest rate.
        for _ in 0..600 {
            r.update(1, 0, 1.0 / 60.0);
        }
        let s: i32 = (0..60).map(|_| r.update(1, 0, 1.0 / 60.0)).sum();
        assert!((25..=30).contains(&s), "{s}");
        assert_eq!(r.update(0, 0, 0.016), 0);
        assert_eq!(r.update(0, -1, 0.016), -1, "a tap");
        assert_eq!(r.update(-1, -1, 0.016), -1);
        assert_eq!(r.update(-1, 0, 0.016), 0);
    }

    #[test]
    fn the_hint_names_the_controls() {
        assert_eq!(
            Letters::Words.hint(true),
            "↑↓ letter · → next · ← back · A search · B leave · X results · Y Aa"
        );
        assert_eq!(
            Letters::HexUpper.hint(false),
            "↑↓ letter · → next · ← back · A done · B leave"
        );
    }
}
