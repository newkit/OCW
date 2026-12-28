//! *Add to my calendar* (spec 3.2.8 stage 7): the ride as a calendar file
//! (RFC 5545). The server's own is taken where it has one ([`readable_file`]),
//! else [`file`] makes it from what the list says of the ride: no end, which
//! nobody has said.

use ocw_sky::UnixMs;
use ocw_sky::time::{MS_PER_DAY, civil_from_days};

/// The largest calendar file taken from a server (bytes; one ride's has
/// about one kilobyte).
const LARGEST: usize = 65_536;

/// What a calendar file says of a ride.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub starts: UnixMs,
    /// More about it, a line each.
    pub about: Vec<String>,
    /// The server's name: with the ride's id the entry's own, so that a
    /// second file replaces the first.
    pub host: &'a str,
    pub now: UnixMs,
}

/// Its name in the folder: the same ride has the same.
pub fn file_name(id: &str) -> String {
    let id: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(40)
        .collect();
    format!("ocw-ride-{id}.ics")
}

/// Whether a server's answer is one whole calendar file with a date.
pub fn readable_file(text: &str) -> bool {
    let t = text.trim_start_matches('\u{feff}').trim();
    text.len() <= LARGEST
        && t.starts_with("BEGIN:VCALENDAR")
        && t.ends_with("END:VCALENDAR")
        && t.contains("BEGIN:VEVENT")
        && t.contains("DTSTART")
}

/// The calendar file of a ride.
pub fn file(e: &Entry) -> String {
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_owned(),
        "VERSION:2.0".into(),
        "PRODID:-//Open Cycling World//Planned rides//EN".into(),
        "CALSCALE:GREGORIAN".into(),
        "METHOD:PUBLISH".into(),
        "BEGIN:VEVENT".into(),
        format!("UID:ride-{}@{}", text(e.id), text(e.host)),
        format!("DTSTAMP:{}", stamp(e.now)),
        format!("DTSTART:{}", stamp(e.starts)),
        format!("SUMMARY:{}", text(e.title)),
    ];
    if !e.about.is_empty() {
        lines.push(format!("DESCRIPTION:{}", text(&e.about.join("\n"))));
    }
    lines.extend(["STATUS:CONFIRMED", "END:VEVENT", "END:VCALENDAR"].map(str::to_owned));
    lines.iter().map(|l| fold(l)).collect()
}

/// "20270102T090000Z".
fn stamp(ms: UnixMs) -> String {
    let (y, m, d) = civil_from_days(ms.div_euclid(MS_PER_DAY));
    let s = ms.rem_euclid(MS_PER_DAY) / 1000;
    let (h, min, s) = (s / 3600, s / 60 % 60, s % 60);
    format!("{y:04}{m:02}{d:02}T{h:02}{min:02}{s:02}Z")
}

/// A text as the format wants it.
fn text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' | ';' | ',' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// One line, broken after at most 75 bytes, a further part behind a space.
fn fold(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    let mut used = 0;
    for c in line.chars() {
        if used + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            used = 1;
        }
        out.push(c);
        used += c.len_utf8();
    }
    out.push_str("\r\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_of_a_ride() {
        let e = Entry {
            id: "7",
            title: "Hills; long, and\u{7} steep\\",
            starts: 1_798_880_400_000,
            about: vec!["Route: Vaduz – Malbun".into(), "ä".repeat(90)],
            host: "ride.invalid",
            now: 1_798_800_000_000,
        };
        let f = file(&e);
        assert!(readable_file(&f));
        assert!(f.lines().all(|l| l.len() <= 75));
        assert!(f.split("\r\n").all(|l| !l.contains(['\r', '\n'])));
        let flat = f.replace("\r\n ", "");
        for l in [
            "UID:ride-7@ride.invalid",
            "DTSTART:20270102T090000Z",
            "DTSTAMP:20270101T104000Z",
            "SUMMARY:Hills\\; long\\, and steep\\\\",
        ] {
            assert!(flat.lines().any(|x| x == l), "{l}\n{flat}");
        }
        assert!(flat.contains("Malbun\\nää"));
        // Nobody said how long it is.
        assert!(!flat.contains("DTEND"));
    }

    #[test]
    fn only_a_whole_file_is_taken() {
        let good = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:20270102T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert!(readable_file(good));
        for bad in ["", "<html>no such ride</html>", &good[..60]] {
            assert!(!readable_file(bad), "{bad}");
        }
        assert!(!readable_file(
            &good.replace("DTSTART", &"X".repeat(70_000))
        ));
        assert_eq!(file_name("7"), "ocw-ride-7.ics");
        assert_eq!(file_name("../a b"), "ocw-ride----a-b.ics");
    }
}
