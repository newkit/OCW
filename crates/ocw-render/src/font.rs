//! The UI font: Fira Mono Regular (SIL OFL 1.1, see
//! `assets/fonts/README.md`), compiled into the binary.
//!
//! Bevy's built-in default font is an ASCII-only subset of Fira Mono, so
//! street names like "Bühelstrasse" showed as "B?helstrasse". The full font
//! replaces it under the default font handle: every `TextFont` that does not
//! name a font (HUD, junction overlay, menu) uses it, with the same look and
//! metrics as before. The egui console has its own fonts (Hack, Ubuntu),
//! which already cover Latin Extended-A.
//!
//! **Headings** (spec 3.2.7 *Brand font*: menu titles, the workshop's titles
//! and name cards) ask for [`HEADING_FAMILIES`]: the brand font **Gobold
//! Uplow** (the newk it typeface) where it is present, else the open
//! fallback **Oswald Bold** (SIL OFL 1.1, compiled in), else Fira Mono for
//! a character neither has. Gobold is licensed commercially and never in
//! the repository: the app hands its bytes to [`ExtraFonts`] at run time
//! (the desktop from its font folders, [`read_font_dir`]; the browser from
//! the public server's `/fonts/`), and [`BrandFont`] says which one the
//! headings use (also for the workshop's posters, 4P).

use std::sync::Arc;

use bevy::prelude::*;
use bevy::text::FontSource;

/// The bundled font file (about 170 KB).
pub const UI_FONT: &[u8] = include_bytes!("../assets/fonts/FiraMono-Regular.ttf");

/// The headings' open fallback: Oswald Bold, subset (SIL OFL 1.1, see
/// `assets/fonts/README.md`; about 31 KB).
pub const HEADING_FALLBACK: &[u8] = include_bytes!("../assets/fonts/Oswald-Bold.ttf");

/// The emoji the UI draws in colour (the workshop's "Go Ride! 🚴🏻", spec
/// 4C *Go Ride*): Noto Color Emoji, subset to the bicyclist and the light
/// skin tone (SIL OFL 1.1, see `assets/fonts/README.md`; about 11 KB).
/// Neither Fira Mono nor Oswald has emoji: without it the bicyclist was
/// a box.
pub const EMOJI_FONT: &[u8] = include_bytes!("../assets/fonts/NotoColorEmoji-Ride.ttf");

/// The family of [`EMOJI_FONT`].
pub const EMOJI_FAMILY: &str = "Noto Color Emoji";

/// The brand font's family: Gobold Uplow (the newk it typeface).
pub const BRAND_FAMILY: &str = "Gobold Uplow";
/// The family of [`HEADING_FALLBACK`].
pub const FALLBACK_FAMILY: &str = "Oswald";
/// The headings' families, first found first: the brand font, its open
/// fallback, the UI font (for characters neither has).
pub const HEADING_FAMILIES: [&str; 3] = [BRAND_FAMILY, FALLBACK_FAMILY, "Fira Mono"];

/// The headings' font list as a CSS family list ([`HEADING_FAMILIES`],
/// then [`EMOJI_FAMILY`] for the emoji none of them has).
pub fn heading_source() -> FontSource {
    FontSource::families(
        HEADING_FAMILIES
            .iter()
            .chain(std::iter::once(&EMOJI_FAMILY))
            .map(|f| format!("\"{f}\""))
            .collect::<Vec<_>>()
            .join(", "),
    )
}

/// A heading's text font at `font_size`: the brand font if present, else
/// Oswald Bold.
pub fn heading(font_size: FontSize) -> TextFont {
    TextFont {
        font: heading_source(),
        font_size,
        ..default()
    }
}

/// A font file the app found at run time (the brand font, or any other
/// font the rider installed): its bytes and where they came from (a path
/// or a URL, for the log).
#[derive(Debug, Clone)]
pub struct FontFile {
    pub source: String,
    pub bytes: Vec<u8>,
}

/// Fonts waiting to be added (the app pushes them; [`load_extra_fonts`]
/// adds them before the next layout) and the handles of those added.
#[derive(Resource, Default)]
pub struct ExtraFonts {
    pub queue: Vec<FontFile>,
    handles: Vec<Handle<Font>>,
}

/// The font the headings use: the brand font's bytes once one was loaded,
/// else the open fallback ([`HEADING_FALLBACK`]).
#[derive(Resource, Default, Clone, Debug)]
pub struct BrandFont {
    bytes: Option<Arc<[u8]>>,
    source: Option<String>,
}

impl BrandFont {
    /// Whether the brand font is loaded.
    pub fn present(&self) -> bool {
        self.bytes.is_some()
    }

    /// The family the headings are drawn with now.
    pub fn family(&self) -> &'static str {
        if self.present() {
            BRAND_FAMILY
        } else {
            FALLBACK_FAMILY
        }
    }

    /// The headings' font file (for text drawn outside Bevy's text, e.g.
    /// the workshop's posters, 4P).
    pub fn heading_bytes(&self) -> &[u8] {
        self.bytes.as_deref().unwrap_or(HEADING_FALLBACK)
    }

    /// Where the brand font came from (path or URL), if loaded.
    pub fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }
}

/// The family name of a font file (the typographic family, else the
/// family), or `None` when the bytes are no font.
pub fn font_family(bytes: &[u8]) -> Option<String> {
    let face = ttf_parser::Face::parse(bytes, 0).ok()?;
    for id in [
        ttf_parser::name_id::TYPOGRAPHIC_FAMILY,
        ttf_parser::name_id::FAMILY,
    ] {
        if let Some(n) = face
            .names()
            .into_iter()
            .filter(|n| n.name_id == id)
            .find_map(|n| n.to_string())
        {
            return Some(n);
        }
    }
    None
}

/// Adds the queued fonts as font assets (Bevy registers each under its
/// family, so a heading asking for [`BRAND_FAMILY`] takes it at once);
/// bytes that are no font are skipped with a warning.
pub fn load_extra_fonts(
    mut extra: ResMut<ExtraFonts>,
    mut fonts: ResMut<Assets<Font>>,
    mut brand: ResMut<BrandFont>,
) {
    if extra.queue.is_empty() {
        return;
    }
    for f in std::mem::take(&mut extra.queue) {
        let Some(family) = font_family(&f.bytes) else {
            warn!("font: {} is no font file; skipped", f.source);
            continue;
        };
        if family.eq_ignore_ascii_case(BRAND_FAMILY) {
            info!(
                "font: the brand font {family} for the headings ({})",
                f.source
            );
            brand.bytes = Some(Arc::from(f.bytes.as_slice()));
            brand.source = Some(f.source.clone());
        } else {
            info!("font: {family} ({})", f.source);
        }
        let h = fonts.add(Font::from_bytes(f.bytes));
        extra.handles.push(h);
    }
}

/// The font files (`.otf`, `.ttf`) in `dir`, sorted by name; nothing when
/// the folder is missing. Files over 20 MB are skipped.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_font_dir(dir: &std::path::Path) -> Vec<FontFile> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "otf" | "ttf"))
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter(|p| p.metadata().is_ok_and(|m| m.len() <= 20 << 20))
        .filter_map(|p| {
            std::fs::read(&p).ok().map(|bytes| FontFile {
                source: p.display().to_string(),
                bytes,
            })
        })
        .collect()
}

/// The handle that keeps the headings' fallback font loaded.
#[derive(Resource)]
struct HeadingFallback(#[allow(dead_code)] Vec<Handle<Font>>);

/// Puts [`UI_FONT`] under the default font handle, adds the headings'
/// fallback ([`HEADING_FALLBACK`]) and loads the fonts queued in
/// [`ExtraFonts`] (the brand font).
pub struct UiFontPlugin;

impl Plugin for UiFontPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ExtraFonts>()
            .init_resource::<BrandFont>()
            .add_systems(PreUpdate, load_extra_fonts);
    }

    // `finish` runs after every plugin's `build`, so this overwrites the font
    // Bevy's `TextPlugin` inserted, and before the first update, when the
    // text pipeline registers the font assets (it does not pick up a later
    // replacement under the same id).
    fn finish(&self, app: &mut App) {
        let fallback = app
            .world_mut()
            .get_resource_mut::<Assets<Font>>()
            .map(|mut fonts| {
                fonts
                    .insert(AssetId::default(), Font::from_bytes(UI_FONT.to_vec()))
                    .expect("the default font handle is a valid asset id");
                vec![
                    fonts.add(Font::from_bytes(HEADING_FALLBACK.to_vec())),
                    fonts.add(Font::from_bytes(EMOJI_FONT.to_vec())),
                ]
            });
        if let Some(h) = fallback {
            app.insert_resource(HeadingFallback(h));
        }
    }
}

/// Whether the bundled font has a glyph for every character of `text`
/// (line breaks need none).
pub fn covers(text: &str) -> bool {
    missing(text).is_empty()
}

/// The characters of `text` the bundled font has no glyph for.
pub fn missing(text: &str) -> Vec<char> {
    let face = ttf_parser::Face::parse(UI_FONT, 0).expect("bundled font parses");
    text.chars()
        .filter(|&c| c != '\n' && face.glyph_index(c).is_none())
        .collect()
}

/// `text` from outside (a server's room name) as the UI can show it: on one
/// line, without control characters, letters stacked on others or signs that
/// turn the reading direction, and without what the bundled font has no
/// glyph for; empty when nothing is left.
pub fn readable(text: &str) -> String {
    let face = ttf_parser::Face::parse(UI_FONT, 0).expect("bundled font parses");
    let stacked = |c: char| {
        matches!(c, '\u{ad}' | '\u{300}'..='\u{36f}' | '\u{483}'..='\u{489}'
            | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{20d0}'..='\u{20ff}'
            | '\u{fe00}'..='\u{fe2f}' | '\u{feff}')
    };
    let kept: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|&c| !c.is_control() && !stacked(c) && face.glyph_index(c).is_some())
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_from_outside_is_one_readable_line() {
        for (from, to) in [
            ("Tuesday  ride", "Tuesday ride"),
            ("Höhenweg – Süd", "Höhenweg – Süd"),
            ("a\nb\tc\u{0}\u{7f}", "a b c"),
            ("\u{202e}evil\u{202c}", "evil"),
            ("Z\u{335}\u{321}a\u{300}\u{301}lgo", "Zalgo"),
            ("Tour 東京 🚴", "Tour"),
            ("東京", ""),
            ("\u{200b}\u{feff} ", ""),
        ] {
            assert_eq!(readable(from), to, "{from:?}");
        }
    }

    #[test]
    fn covers_street_names_and_ui_symbols() {
        for s in [
            "Bühelstrasse",
            "Schaan–Vaduz",
            "47.1° N",
            "← ↑ → ↓",
            "• ● ·",
            "ÄÖÜäöüß àáâãåæçèéêëìíîïñòóôõøùúûýÿ",
            // Latin Extended-A: Czech, Polish, Hungarian, Croatian, Turkish.
            "Łódź Kraków Žižkov Šibenik Đakovo Győr İstanbul Ćevapi œ Œ",
            "Free ride: Landstrasse | 12.3 km/h",
        ] {
            assert!(covers(s), "{s}: no glyph for {:?}", missing(s));
        }
        // All of Latin-1 and Latin Extended-A (except U+017F long s, which
        // Fira Mono lacks and no current street name uses).
        for c in ('\u{a0}'..='\u{17e}').chain(' '..='~') {
            assert!(covers(&c.to_string()), "U+{:04X}", c as u32);
        }
    }

    #[test]
    fn reports_missing_glyphs() {
        // CJK is not in Fira Mono.
        assert_eq!(missing("Vaduz 東京"), vec!['東', '京']);
        assert!(covers("line 1\nline 2"));
    }

    #[test]
    fn plugin_replaces_the_default_font() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Font>()
            .add_plugins(UiFontPlugin);
        app.finish();
        let fonts = app.world().resource::<Assets<Font>>();
        let font = fonts.get(AssetId::default()).expect("default font");
        assert_eq!(font.data.data(), UI_FONT);
    }

    /// An app with the text's font collection, as the apps have it.
    fn font_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Font>()
            .init_resource::<bevy::text::FontCx>()
            .add_plugins(UiFontPlugin)
            .add_systems(
                PostUpdate,
                bevy::text::load_font_assets_into_font_collection,
            );
        app.finish();
        app
    }

    /// The first of [`HEADING_FAMILIES`] the app's font collection has:
    /// the family a heading is drawn with.
    fn heading_family(app: &mut App) -> Option<&'static str> {
        let mut cx = app.world_mut().resource_mut::<bevy::text::FontCx>();
        HEADING_FAMILIES
            .into_iter()
            .find(|f| cx.collection.family_id(f).is_some())
    }

    #[test]
    fn the_fallback_is_oswald_and_covers_the_titles() {
        assert_eq!(font_family(HEADING_FALLBACK).as_deref(), Some("Oswald"));
        assert_eq!(font_family(UI_FONT).as_deref(), Some("Fira Mono"));
        let face = ttf_parser::Face::parse(HEADING_FALLBACK, 0).unwrap();
        for s in [
            "Settings – Weather presets",
            "Ada's workshop",
            "Łódź Kraków Žižkov Bühelstrasse ÄÖÜß",
            "November 2026 · 1,000 ♥",
        ] {
            let missing: Vec<char> = s
                .chars()
                .filter(|&c| c != '♥' && face.glyph_index(c).is_none())
                .collect();
            assert!(missing.is_empty(), "{s}: {missing:?}");
        }
        // The heart is not in Oswald: Fira Mono, the list's last, draws it.
        assert!(covers("♥"));
        let FontSource::Families(list) = heading_source() else {
            panic!("a family list")
        };
        assert_eq!(
            list.as_str(),
            "\"Gobold Uplow\", \"Oswald\", \"Fira Mono\", \"Noto Color Emoji\""
        );
    }

    /// The workshop's "Go Ride! 🚴🏻" (spec 4C *Go Ride*): every character
    /// of the label has a glyph in the headings' list – the bicyclist and
    /// its skin tone in the bundled emoji font, whose ligature draws them
    /// as one picture – and the emoji font is in the app's collection
    /// under its family, so no box is drawn.
    #[test]
    fn the_go_ride_label_has_every_glyph() {
        assert_eq!(font_family(EMOJI_FONT).as_deref(), Some(EMOJI_FAMILY));
        let faces = [HEADING_FALLBACK, UI_FONT, EMOJI_FONT]
            .map(|f| ttf_parser::Face::parse(f, 0).expect("a font"));
        let label = crate::workshop::GO_RIDE;
        assert_eq!(label, "Go Ride! 🚴🏻");
        for c in label.chars() {
            assert!(
                faces.iter().any(|f| f.glyph_index(c).is_some()),
                "{c:?} has no glyph"
            );
        }
        let emoji = &faces[2];
        assert!(emoji.glyph_index('🚴').is_some() && emoji.glyph_index('🏻').is_some());
        // The colour pictures are there (CBDT, not outlines).
        assert!(emoji.tables().cbdt.is_some(), "the colour bitmaps");
        // Neither Oswald nor Fira Mono has the bicyclist.
        assert!(faces[..2].iter().all(|f| f.glyph_index('🚴').is_none()));
        let mut app = font_app();
        app.update();
        let mut cx = app.world_mut().resource_mut::<bevy::text::FontCx>();
        assert!(cx.collection.family_id(EMOJI_FAMILY).is_some());
    }

    #[test]
    fn headings_use_the_fallback_without_the_brand_font() {
        let mut app = font_app();
        app.update();
        assert_eq!(heading_family(&mut app), Some(FALLBACK_FAMILY));
        let brand = app.world().resource::<BrandFont>();
        assert!(!brand.present());
        assert_eq!(brand.family(), FALLBACK_FAMILY);
        assert_eq!(brand.heading_bytes(), HEADING_FALLBACK);
        // A heading names the list, not a handle.
        let t = heading(FontSize::Px(20.0));
        assert!(matches!(t.font, FontSource::Families(_)));
    }

    #[test]
    fn queued_fonts_are_added_and_only_the_brand_family_counts() {
        let mut app = font_app();
        app.world_mut().resource_mut::<ExtraFonts>().queue.extend([
            FontFile {
                source: "junk.otf".into(),
                bytes: b"not a font at all".to_vec(),
            },
            FontFile {
                source: "fira.ttf".into(),
                bytes: UI_FONT.to_vec(),
            },
        ]);
        let before = app.world().resource::<Assets<Font>>().len();
        app.update();
        // The junk is skipped, the other font is added – and is no brand.
        assert_eq!(app.world().resource::<Assets<Font>>().len(), before + 1);
        assert!(app.world().resource::<ExtraFonts>().queue.is_empty());
        assert!(!app.world().resource::<BrandFont>().present());
        assert_eq!(heading_family(&mut app), Some(FALLBACK_FAMILY));
    }

    #[test]
    fn reads_only_font_files_from_a_folder() {
        let dir = std::env::temp_dir().join(format!("ocw-font-dir-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b-heading.TTF"), HEADING_FALLBACK).unwrap();
        std::fs::write(dir.join("a-ui.otf"), UI_FONT).unwrap();
        std::fs::write(dir.join("notes.txt"), "no font").unwrap();
        let files = read_font_dir(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        let names: Vec<_> = files
            .iter()
            .map(|f| f.source.rsplit(['/', '\\']).next().unwrap().to_string())
            .collect();
        assert_eq!(names, ["a-ui.otf", "b-heading.TTF"]);
        assert!(read_font_dir(std::path::Path::new("/no/such/ocw/fonts")).is_empty());
    }

    /// The real brand font, where this machine has it (the private copy
    /// step, spec 3.2.7 *Brand font*: `OCW_BRAND_FONT_DIR`, else the
    /// checkout's git-ignored `config/fonts/brand/`); skipped elsewhere.
    #[test]
    fn headings_use_the_brand_font_when_present() {
        let dir = std::env::var_os("OCW_BRAND_FONT_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/fonts/brand")
            });
        let files = read_font_dir(&dir);
        if !files
            .iter()
            .any(|f| font_family(&f.bytes).as_deref() == Some(BRAND_FAMILY))
        {
            eprintln!("no brand font in {}: skipped", dir.display());
            return;
        }
        let mut app = font_app();
        app.world_mut()
            .resource_mut::<ExtraFonts>()
            .queue
            .extend(files);
        app.update();
        assert_eq!(heading_family(&mut app), Some(BRAND_FAMILY));
        let brand = app.world().resource::<BrandFont>();
        assert!(brand.present());
        assert_eq!(brand.family(), BRAND_FAMILY);
        assert_eq!(
            font_family(brand.heading_bytes()).as_deref(),
            Some(BRAND_FAMILY)
        );
    }

    /// The brand font is licensed, not open (spec 3.2.7 *Brand font*): no
    /// Gobold file, nor any font made from it, may ever be tracked. Fails
    /// on a tracked path naming it, on a tracked font file (by extension
    /// or by its first bytes) whose names or bytes name it or its author,
    /// and on any tracked WOFF / WOFF2 / EOT (compressed: not checkable
    /// here – open fonts go in as TTF / OTF).
    #[test]
    fn no_private_font_is_tracked() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let files = tracked_files(&root);
        assert!(files.len() > 100, "only {} files found", files.len());
        let mut bad = Vec::new();
        for rel in &files {
            if let Some(why) = private_font_problem(rel, &root.join(rel)) {
                bad.push(format!("{rel}: {why}"));
            }
        }
        assert!(
            bad.is_empty(),
            "private font files tracked:\n{}",
            bad.join("\n")
        );
    }

    #[test]
    fn the_private_font_check_finds_them() {
        let dir = std::env::temp_dir().join(format!("ocw-font-guard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let check = |name: &str, bytes: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            private_font_problem(name, &p)
        };
        assert!(check("Gobold Uplow.otf", b"OTTO").is_some());
        assert!(check("brand.woff2", b"wOF2 compressed").is_some());
        assert!(check("renamed.bin", b"wOFF compressed").is_some());
        // Its name inside a renamed file (UTF-16BE, as in a name table).
        let mut named = b"\x00\x01\x00\x00".to_vec();
        named.extend("Gobold Uplow".encode_utf16().flat_map(u16::to_be_bytes));
        assert!(check("heading.ttf", &named).is_some());
        assert!(check("Oswald-Bold.ttf", HEADING_FALLBACK).is_none());
        assert!(check("notes.md", b"Gobold Uplow is the brand font").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The files git tracks (relative paths); without git (a build
    /// machine's synced copy) every file under `root` except build output,
    /// machine config and data.
    fn tracked_files(root: &std::path::Path) -> Vec<String> {
        if let Ok(out) = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["ls-files", "-z"])
            .output()
            && out.status.success()
            && !out.stdout.is_empty()
        {
            let listed: Vec<String> = out
                .stdout
                .split(|&b| b == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .collect();
            // A stale repository under a synced tree (a build machine's old
            // `.git`) lists other files: trust git only if it lists this one.
            if listed.iter().any(|f| f == "crates/ocw-render/src/font.rs") {
                return listed;
            }
        }
        let mut found = Vec::new();
        let mut todo = vec![std::path::PathBuf::new()];
        while let Some(rel) = todo.pop() {
            let Ok(entries) = std::fs::read_dir(root.join(&rel)) else {
                continue;
            };
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let r = rel.join(&name);
                let Ok(t) = e.file_type() else { continue };
                if t.is_dir() {
                    let skip = ["target", "config", "test-output", "data", "node_modules"];
                    if rel.as_os_str().is_empty() && skip.contains(&name.as_str())
                        || (name.starts_with('.') && name != ".github")
                    {
                        continue;
                    }
                    todo.push(r);
                } else if t.is_file() {
                    found.push(r.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        found
    }

    /// Why the file at `path` (tracked as `rel`) is the private font or made
    /// from it, if it is.
    fn private_font_problem(rel: &str, path: &std::path::Path) -> Option<String> {
        const NAMES: [&str; 2] = ["gobold", "situjuh"];
        let lower = rel.to_ascii_lowercase();
        if NAMES.iter().any(|n| lower.contains(n)) {
            return Some("its name names the private font".into());
        }
        let ext = lower.rsplit_once('.').map_or("", |(_, e)| e);
        let mut head = [0u8; 4];
        let n = {
            use std::io::Read;
            let mut f = std::fs::File::open(path).ok()?;
            f.read(&mut head).ok()?
        };
        let magic = &head[..n];
        let compressed =
            matches!(ext, "woff" | "woff2" | "eot") || magic == b"wOFF" || magic == b"wOF2";
        if compressed {
            return Some(
                "a compressed web font (cannot be checked; open fonts go in as TTF/OTF)".into(),
            );
        }
        let font = matches!(ext, "otf" | "ttf" | "ttc" | "otc" | "dfont" | "pfb" | "pfa")
            || [b"OTTO", b"true", b"ttcf", b"\x00\x01\x00\x00"]
                .iter()
                .any(|m| magic == *m);
        if !font {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        let low: Vec<u8> = bytes.iter().map(u8::to_ascii_lowercase).collect();
        for name in NAMES {
            let utf16: Vec<u8> = name.bytes().flat_map(|b| [0, b]).collect();
            if low.windows(name.len()).any(|w| w == name.as_bytes())
                || low.windows(utf16.len()).any(|w| w == utf16.as_slice())
            {
                return Some(format!("a font file naming {name:?}"));
            }
        }
        if font_family(&bytes).is_some_and(|f| f.to_ascii_lowercase().contains("gobold")) {
            return Some("a font of the Gobold family".into());
        }
        None
    }
}
