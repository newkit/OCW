//! The names of the user's files (spec 3.2.4a *File names – identical on
//! every platform*), Bevy-free and wasm-safe: the game, OCW Studio and the
//! server make them with the same functions, so the same ride gets the same
//! name on Linux, Windows and macOS.
//!
//! ```text
//! ~/OCW/Activities/2026-12-09_10-05_San-Andres-Chamorga/
//!     2026-12-09_10-05_San-Andres-Chamorga.fit
//!     media/
//! ```
//!
//! - [`activity_name`]: `YYYY-MM-DD_HH-MM_<route>` in local time (no
//!   colons), `freeride` in free ride;
//! - [`sanitize`]: only `A–Z a–z 0–9 - _` – `ä` → `ae`, `ö` → `oe`, `ü` →
//!   `ue`, `ß` → `ss` and a few more from [`SPECIAL`], other accents
//!   dropped (Unicode decomposition), every other character `-`, repeated
//!   `-` merged, none at the ends, the route cut to [`ROUTE_MAX_CHARS`];
//! - [`unique`]: `_2`, `_3`, … against the names already there, two names
//!   that differ only in case counting as the same (Windows and macOS).
//!
//! The folder layout's names (`Activities`, `media`, …) are in
//! `ocw_worldstore::home`, which finds the folder.

/// The route part's longest length (characters, after [`sanitize`]).
pub const ROUTE_MAX_CHARS: usize = 60;
/// The route part in free ride.
pub const FREE_RIDE: &str = "freeride";
/// The route part when a name has none left (only symbols).
pub const NO_ROUTE: &str = "ride";
/// The media folder inside an activity's folder.
pub const MEDIA: &str = "media";

/// Letters NFD does not split into a plain letter and an accent, and the
/// German umlauts (written out, as German does).
pub const SPECIAL: &[(char, &str)] = &[
    ('ä', "ae"),
    ('ö', "oe"),
    ('ü', "ue"),
    ('Ä', "Ae"),
    ('Ö', "Oe"),
    ('Ü', "Ue"),
    ('ß', "ss"),
    ('ẞ', "SS"),
    ('æ', "ae"),
    ('Æ', "AE"),
    ('œ', "oe"),
    ('Œ', "OE"),
    ('ø', "o"),
    ('Ø', "O"),
    ('ð', "d"),
    ('Ð', "D"),
    ('þ', "th"),
    ('Þ', "Th"),
    ('ł', "l"),
    ('Ł', "L"),
    ('đ', "d"),
    ('Đ', "D"),
    ('ħ', "h"),
    ('Ħ', "H"),
    ('ı', "i"),
    ('ĳ', "ij"),
    ('Ĳ', "IJ"),
];

/// Plain ASCII letters for `text`: the [`SPECIAL`] letters written out,
/// accents dropped (NFD); every other character kept as it is.
pub fn transliterate(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match SPECIAL.iter().find(|(s, _)| *s == c) {
            Some((_, to)) => out.push_str(to),
            None if c.is_ascii() => out.push(c),
            None => {
                for d in ocw_core::name::nfd(&c.to_string()).chars() {
                    if !ocw_core::name::is_mark(d) {
                        out.push(d);
                    }
                }
            }
        }
    }
    out
}

/// `text` with only `A–Z a–z 0–9 - _`: transliterated, every other
/// character `-`, repeated `-` merged, no `-` or `_` at the ends, at most
/// `max` characters (cut before the ends are trimmed again). Empty when
/// nothing is left.
pub fn sanitize(text: &str, max: usize) -> String {
    let mut out = String::new();
    for c in transliterate(text).chars() {
        let c = if c.is_ascii_alphanumeric() || c == '_' {
            c
        } else {
            '-'
        };
        if c == '-' && (out.is_empty() || out.ends_with('-')) {
            continue;
        }
        out.push(c);
    }
    let cut: String = out.chars().take(max).collect();
    cut.trim_matches(['-', '_']).to_string()
}

/// The route part of a name: the route's name sanitized, [`FREE_RIDE`]
/// without one (free ride), [`NO_ROUTE`] when nothing of it is left.
pub fn route_part(route: Option<&str>) -> String {
    match route {
        None => FREE_RIDE.into(),
        Some(r) => {
            let s = sanitize(r, ROUTE_MAX_CHARS);
            if s.is_empty() { NO_ROUTE.into() } else { s }
        }
    }
}

/// Local date and time to the minute: (year, month, day, hour, minute).
pub type LocalMinute = (i64, u32, u32, u32, u32);

/// The local time of `unix_s` at `offset_s` (s east of UTC).
pub fn local_minute(unix_s: i64, offset_s: i32) -> LocalMinute {
    let (y, mo, d, h, mi, _) = ocw_core::timestamp::civil(unix_s + i64::from(offset_s));
    (y, mo, d, h, mi)
}

/// `YYYY-MM-DD_HH-MM_<route>` (spec 3.2.4a): an activity's folder and its
/// FIT file's stem. `route`: the route's name, `None` in free ride.
pub fn activity_name(local: LocalMinute, route: Option<&str>) -> String {
    let (y, mo, d, h, mi) = local;
    format!("{y:04}-{mo:02}-{d:02}_{h:02}-{mi:02}_{}", route_part(route))
}

/// [`activity_name`] of the moment `unix_s` at `offset_s`.
pub fn activity_name_at(unix_s: i64, offset_s: i32, route: Option<&str>) -> String {
    activity_name(local_minute(unix_s, offset_s), route)
}

/// Whether two names are the same file on a system that ignores case
/// (Windows, macOS).
pub fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// `base`, or `base_2`, `base_3`, … – the first that is none of
/// `existing` (case ignored).
pub fn unique<S: AsRef<str>>(base: &str, existing: &[S]) -> String {
    let taken = |n: &str| existing.iter().any(|e| same_name(e.as_ref(), n));
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|n| !taken(n))
        .expect("a free name")
}

/// The FIT file's name of the activity `name`.
pub fn fit_name(name: &str) -> String {
    format!("{name}.fit")
}

/// Photo `n` (from 1) of an activity's recording, in its `media/`.
pub fn photo_name(name: &str, n: usize) -> String {
    format!("{name}_photo-{n}.jpg")
}

/// A file name made safe like the activities' (the extension kept, lower
/// case): for files moved in from older versions.
pub fn sanitize_file_name(name: &str) -> String {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
        _ => (name, None),
    };
    let stem = match sanitize(stem, 120) {
        s if s.is_empty() => "file".to_string(),
        s => s,
    };
    match ext.map(|e| sanitize(e, 10).to_ascii_lowercase()) {
        Some(e) if !e.is_empty() => format!("{stem}.{e}"),
        _ => stem,
    }
}

/// `YYYY-MM-DD` at the start of `s` (as numbers), and the rest.
fn date_prefix(s: &str) -> Option<((i64, u32, u32), &str)> {
    let b = s.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y = s.get(0..4)?.parse().ok()?;
    let m = s.get(5..7)?.parse().ok()?;
    let d = s.get(8..10)?.parse().ok()?;
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then_some(((y, m, d), &s[10..]))
}

/// `HH-MM` at the start of `s`, and the rest.
fn time_prefix(s: &str) -> Option<((u32, u32), &str)> {
    let b = s.as_bytes();
    if b.len() < 5 || b[2] != b'-' {
        return None;
    }
    let h = s.get(0..2)?.parse().ok()?;
    let m = s.get(3..5)?.parse().ok()?;
    (h < 24 && m < 60).then_some(((h, m), &s[5..]))
}

/// An old file `OCW YYYY-MM-DD HH-MM <place>.fit` or `… photo N.jpg`:
/// its time and, for a photo, N.
pub fn old_recording_file(name: &str) -> Option<((u32, u32), Option<usize>)> {
    let rest = name.strip_prefix("OCW ")?;
    let (_, rest) = date_prefix(rest)?;
    let (time, rest) = time_prefix(rest.strip_prefix(' ')?)?;
    if rest.to_ascii_lowercase().ends_with(".fit") {
        return Some((time, None));
    }
    let stem = rest.rsplit_once('.')?.0;
    let n = stem.rsplit_once(" photo ")?.1.parse().ok()?;
    Some((time, Some(n)))
}

/// What an old folder of the activities folder becomes (spec 3.2.4a
/// *First start*): an S recording's `YYYY-MM-DD <place>[ N]` the new
/// `YYYY-MM-DD_HH-MM_<place>` (the time of its earliest file named
/// `OCW … HH-MM …`), a day's folder of screenshots `YYYY-MM-DD` the
/// session-like `YYYY-MM-DD_00-00_photos`; `None`: another folder (kept
/// under its name).
pub fn old_folder_name(folder: &str, files: &[&str]) -> Option<String> {
    let ((y, mo, d), rest) = date_prefix(folder)?;
    if rest.is_empty() {
        return Some(activity_name((y, mo, d, 0, 0), Some("photos")));
    }
    let place = rest.strip_prefix(' ')?;
    // A second recording's ` 2`: not part of the place.
    let place = match place.rsplit_once(' ') {
        Some((p, n)) if n.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => p,
        _ => place,
    };
    let (h, mi) = files
        .iter()
        .filter_map(|f| old_recording_file(f).map(|(t, _)| t))
        .min()
        .unwrap_or((0, 0));
    Some(activity_name((y, mo, d, h, mi), Some(place)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: LocalMinute = (2026, 12, 9, 10, 5);

    #[test]
    fn the_name_is_date_time_and_route() {
        assert_eq!(
            activity_name(AT, Some("San Andrés – Chamorga")),
            "2026-12-09_10-05_San-Andres-Chamorga"
        );
        assert_eq!(activity_name(AT, None), "2026-12-09_10-05_freeride");
        assert_eq!(
            activity_name((2027, 1, 2, 0, 0), Some("Loop")),
            "2027-01-02_00-00_Loop"
        );
        // Local time: 23:30 UTC is the next day at UTC+1.
        let t = 1_795_044_600; // 2026-11-18 23:30 UTC
        assert_eq!(activity_name_at(t, 0, None), "2026-11-18_23-30_freeride");
        assert_eq!(activity_name_at(t, 3600, None), "2026-11-19_00-30_freeride");
        assert_eq!(
            activity_name_at(t, -5 * 3600, Some("Ö")),
            "2026-11-18_18-30_Oe"
        );
        // No colon anywhere (Windows refuses them).
        assert!(!activity_name(AT, Some("10:05 ride")).contains(':'));
    }

    /// Umlauts, accents, symbols and other scripts (spec 3.2.4a).
    #[test]
    fn many_names_sanitized() {
        let cases: &[(&str, &str)] = &[
            ("Puerto de la Cruz", "Puerto-de-la-Cruz"),
            ("Puerto – Teide", "Puerto-Teide"),
            (
                "Schauinsland über Hofsgrund",
                "Schauinsland-ueber-Hofsgrund",
            ),
            ("Kandel-Höhenweg", "Kandel-Hoehenweg"),
            ("Straße", "Strasse"),
            ("ÄÖÜ äöü", "AeOeUe-aeoeue"),
            ("Café crème", "Cafe-creme"),
            ("Señora Ñandú", "Senora-Nandu"),
            ("Çakıl", "Cakil"),
            ("Łódź", "Lodz"),
            ("Ærø Øresund", "AEro-Oresund"),
            ("Þingvellir", "Thingvellir"),
            ("Dvořák čšž", "Dvorak-csz"),
            // Other scripts have no plain letters (no table for them).
            ("Ἀθῆναι", ""),
            ("東京 loop", "loop"),
            ("a/b\\c:d*e?f\"g<h>i|j", "a-b-c-d-e-f-g-h-i-j"),
            ("  --spaced--  out  ", "spaced-out"),
            ("tab\tnew\nline", "tab-new-line"),
            ("under_score kept", "under_score-kept"),
            ("_lead and trail_", "lead-and-trail"),
            ("Route #3 (hills!)", "Route-3-hills"),
            ("50% gradient 😀", "50-gradient"),
            ("", ""),
            ("–", ""),
        ];
        for (input, want) in cases {
            assert_eq!(sanitize(input, ROUTE_MAX_CHARS), *want, "{input:?}");
            assert!(
                sanitize(input, ROUTE_MAX_CHARS)
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
                "{input:?}"
            );
        }
        // Only symbols: the route part is "ride".
        assert_eq!(route_part(Some("!!!")), "ride");
        assert_eq!(route_part(Some("")), "ride");
        assert_eq!(route_part(None), "freeride");
    }

    #[test]
    fn the_route_is_cut_to_60_characters() {
        let long = "Ein sehr langer Routenname über viele Hügel und Täler bis hinauf zum Gipfel";
        let r = route_part(Some(long));
        assert!(r.chars().count() <= ROUTE_MAX_CHARS, "{r}");
        assert!(r.starts_with("Ein-sehr-langer-Routenname-ueber-viele-Huegel"));
        assert!(!r.ends_with('-'), "{r}");
        // A cut that lands on a '-' leaves none at the end.
        let s = format!("{}-b", "a".repeat(59));
        assert_eq!(sanitize(&s, 60), "a".repeat(59));
        let n = activity_name(AT, Some(&"x".repeat(200)));
        assert_eq!(n.len(), "2026-12-09_10-05_".len() + 60);
    }

    /// A second ride in the same minute gets `_2`; names that differ only
    /// in case are the same (Windows, macOS).
    #[test]
    fn unique_names_ignore_case() {
        let none: [&str; 0] = [];
        assert_eq!(
            unique("2026-12-09_10-05_Loop", &none),
            "2026-12-09_10-05_Loop"
        );
        let there = ["2026-12-09_10-05_loop", "2026-12-09_10-05_LOOP_2"];
        assert_eq!(
            unique("2026-12-09_10-05_Loop", &there),
            "2026-12-09_10-05_Loop_3"
        );
        assert_eq!(
            unique("x", &["X".to_string(), "x_2".into()]),
            "x_3".to_string()
        );
        assert!(same_name("Ärger", "äRGER"));
        assert!(!same_name("a", "b"));
    }

    /// The same ride gives the same name on every system: the function
    /// has no platform-dependent part (path separators, case folding by
    /// the file system, the locale); the expected bytes are fixed here.
    #[test]
    fn the_same_on_linux_windows_and_macos() {
        let n = activity_name_at(1_796_810_700, 3600, Some("San Andrés – Chamorga"));
        assert_eq!(n, "2026-12-09_11-05_San-Andres-Chamorga");
        assert_eq!(n.as_bytes(), b"2026-12-09_11-05_San-Andres-Chamorga");
        // Valid on every system: ASCII, no reserved character, no
        // trailing dot or space, under Windows' 255 per name.
        for c in ['<', '>', ':', '"', '/', '\\', '|', '?', '*', ' ', '.'] {
            assert!(!n.contains(c), "{c}");
        }
        assert!(fit_name(&n).len() < 255);
        // NFC and NFD input give the same name (macOS file names are NFD).
        let nfc = "Café";
        let nfd = "Cafe\u{301}";
        assert_eq!(route_part(Some(nfc)), route_part(Some(nfd)));
    }

    #[test]
    fn file_names_inside_an_activity() {
        let n = activity_name(AT, None);
        assert_eq!(fit_name(&n), "2026-12-09_10-05_freeride.fit");
        assert_eq!(photo_name(&n, 2), "2026-12-09_10-05_freeride_photo-2.jpg");
        assert_eq!(
            sanitize_file_name("OCW-2026-11-18 Ü.JPG"),
            "OCW-2026-11-18-Ue.jpg"
        );
        assert_eq!(sanitize_file_name(".hidden"), "hidden");
        assert_eq!(sanitize_file_name("noext"), "noext");
        assert_eq!(sanitize_file_name("???.png"), "file.png");
    }

    /// The S folders of v4.85 and the day folders are renamed to the new
    /// scheme at the first-start move.
    #[test]
    fn old_folders_get_new_names() {
        let files = [
            "OCW 2026-11-18 10-05 Puerto de la Cruz photo 1.jpg",
            "OCW 2026-11-18 10-05 Puerto de la Cruz.fit",
        ];
        assert_eq!(
            old_folder_name("2026-11-18 Puerto de la Cruz", &files).as_deref(),
            Some("2026-11-18_10-05_Puerto-de-la-Cruz")
        );
        assert_eq!(
            old_folder_name(
                "2026-11-18 Puerto de la Cruz 2",
                &["OCW 2026-11-18 14-40 Puerto de la Cruz.fit"]
            )
            .as_deref(),
            Some("2026-11-18_14-40_Puerto-de-la-Cruz")
        );
        // A place that is only a number stays the place.
        assert_eq!(
            old_folder_name("2026-11-18 2", &[]).as_deref(),
            Some("2026-11-18_00-00_2")
        );
        assert_eq!(
            old_folder_name("2026-11-18 Höhe", &[]).as_deref(),
            Some("2026-11-18_00-00_Hoehe")
        );
        // A day's folder of screenshots.
        assert_eq!(
            old_folder_name("2026-11-19", &["OCW-x.jpg"]).as_deref(),
            Some("2026-11-19_00-00_photos")
        );
        // Anything else keeps its name.
        assert_eq!(old_folder_name("My rides", &[]), None);
        assert_eq!(old_folder_name("2026-13-01 x", &[]), None);
        assert_eq!(
            old_recording_file("OCW 2026-11-18 10-05 Puerto photo 12.jpg"),
            Some(((10, 5), Some(12)))
        );
        assert_eq!(
            old_recording_file("OCW 2026-11-18 10-05 Puerto.FIT"),
            Some(((10, 5), None))
        );
        assert_eq!(old_recording_file("OCW-20261118.jpg"), None);
    }
}
