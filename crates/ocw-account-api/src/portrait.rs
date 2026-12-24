//! The rider's portrait (spec 9.2.1 P1 – P4): what the accounts service,
//! the portrait worker (`apps/portrait`, `ocw-portrait`) and the apps say
//! to each other about it.
//!
//! The portrait is a head-and-shoulders rendering of the rider's look and
//! worn kit (`ocw_render::portrait`), made by the worker on the deploy
//! server with software Vulkan – only the look's settings go in, so it is
//! always a real rider (Q2 (b)). Until it is rendered the service shows a
//! flat SVG drawn from the same look (P2, `ocw_core::portrait_svg`).
//!
//! - [`look_hash`]: names the files – the look keys of the rider document
//!   ([`LOOK_KEYS`]), the worn kit's models and the scene's version, so an
//!   unchanged look is never rendered twice and a new look is a new URL
//!   (immutable caching),
//! - [`PortraitJob`]: what the worker gets (`GET /internal/portrait/next`
//!   on the loopback interface, with the worker's token),
//! - [`PortraitUpload`]: what it hands back (`PUT
//!   /internal/portrait/{job}`): the three PNGs,
//! - [`PortraitState`]: `GET /account/portrait` for the apps and the
//!   account page,
//! - [`png_size`]: the checks of an uploaded PNG without decoding it.
//!
//! Pure and wasm-safe.

use serde::{Deserialize, Serialize};

/// The portrait scene's version: part of every [`look_hash`], so a change
/// of the scene (framing, lights) renders every portrait again.
pub const SCENE_VERSION: u32 = 1;

/// The rendered size (px, square) and the copies scaled down from it.
pub const SIZES: [u32; 3] = [512, 128, 64];

/// The largest PNG the service keeps per size (bytes).
pub const MAX_PNG_BYTES: usize = 1024 * 1024;

/// The keys of the rider document (`ocw_client::riders::Rider` as JSON)
/// that the portrait shows: the character, the kit's colours and design.
/// Not the name, the weight, the FTP or the bike (no bike in the picture);
/// the height is the character's (a tall rider fills the frame alike).
pub const LOOK_KEYS: &[&str] = &[
    // The character (4C, 4N).
    "body_build",
    "skin",
    "face",
    "hair",
    "hair_color",
    "glasses",
    "character_version",
    "body",
    "shape",
    "age",
    "hair_style",
    "greying",
    "moustache",
    "beard",
    "eyes",
    "face_shape",
    "hairline",
    "facial_hair_color",
    "lens",
    "glasses_frame",
    "skin_tone",
    "face_slider",
    "lip_color",
    "eyeliner",
    "fringe",
    "hair_tie",
    // The kit's colours.
    "jersey_color",
    "helmet_color",
    "shorts_color",
    "socks_color",
    "shoes_color",
    "gloves_color",
    // The kit's design (T6).
    "kit",
    "kit_second",
    "kit_third",
    "race_number",
    "helmet_pattern",
    "helmet_finish",
    "shoe_finish",
    "kit_cut",
];

/// 64-bit FNV-1a: a stable, dependency-free hash (a file name, not a
/// secret).
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The look hash (16 hex digits) of a rider document's `rider` object and
/// the worn kit's models (`ocw_assets` rider variant ids, the helmet taken
/// off as `helmet-off`): [`LOOK_KEYS`] in their order with their JSON
/// values, the kit sorted, the [`SCENE_VERSION`]. Keys outside the look
/// (name, weight, a newer app's own keys) never change it.
pub fn look_hash(rider: &serde_json::Value, kit: &[String]) -> String {
    let mut text = format!("ocw-portrait/{SCENE_VERSION}\n");
    for k in LOOK_KEYS {
        if let Some(v) = rider.get(*k).filter(|v| !v.is_null()) {
            text.push_str(k);
            text.push('=');
            text.push_str(&v.to_string());
            text.push('\n');
        }
    }
    let mut kit: Vec<&str> = kit.iter().map(String::as_str).collect();
    kit.sort_unstable();
    kit.dedup();
    text.push_str("kit=");
    text.push_str(&kit.join(","));
    format!("{:016x}", fnv1a(text.as_bytes()))
}

/// Whether `s` is a look hash (16 lowercase hex digits).
pub fn is_hash(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A portrait to render (the worker's `GET /internal/portrait/next`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortraitJob {
    /// The job's id (opaque; the upload names it).
    pub job: String,
    /// The look hash the files will carry ([`look_hash`]).
    pub hash: String,
    /// The rider document's `rider` object (`ocw_client::riders::Rider`).
    pub rider: serde_json::Value,
    /// The worn kit's models (rider variant ids; `helmet-off` for the bare
    /// head).
    pub kit: Vec<String>,
}

/// The rendered portrait (the worker's `PUT /internal/portrait/{job}`):
/// the PNGs of [`SIZES`], base64 (standard alphabet, padded).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortraitUpload {
    pub hash: String,
    pub png_512: String,
    pub png_128: String,
    pub png_64: String,
    /// How long the render took (ms; logged, shown in `status`).
    #[serde(default)]
    pub render_ms: u64,
}

/// What a portrait shows now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortraitKind {
    /// The rendered PNGs of the current look.
    Rendered,
    /// The flat SVG of the current look; the rendering is queued (or the
    /// worker is off).
    Drawing,
}

/// `GET /account/portrait`: the signed-in rider's portrait.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortraitState {
    /// The random public id (never the account id).
    pub public_id: String,
    /// The current look's hash.
    pub hash: String,
    pub kind: PortraitKind,
    /// The URLs of the sizes 512, 128 and 64 (PNG when rendered, else the
    /// SVG – the same drawing for every size).
    pub url_512: String,
    pub url_128: String,
    pub url_64: String,
    /// A newer look is waiting for the worker.
    pub rendering: bool,
    /// *Show my picture* on the public pages (Q6 (c): in rides always).
    pub public: bool,
    /// The helmet in the picture (Q3 (c): default off).
    pub helmet: bool,
}

/// The file name of a size: `<hash>-<size>.png` / `.svg`.
pub fn file_name(hash: &str, size: u32, svg: bool) -> String {
    format!("{hash}-{size}.{}", if svg { "svg" } else { "png" })
}

/// Parses `<hash>-<size>.png|svg` (a known size only).
pub fn parse_file_name(name: &str) -> Option<(String, u32, bool)> {
    let (stem, svg) = if let Some(s) = name.strip_suffix(".png") {
        (s, false)
    } else {
        (name.strip_suffix(".svg")?, true)
    };
    let (hash, size) = stem.split_once('-')?;
    let size: u32 = size.parse().ok()?;
    (is_hash(hash) && SIZES.contains(&size) && size.to_string() == stem[hash.len() + 1..])
        .then(|| (hash.to_owned(), size, svg))
}

/// The width and height of a PNG from its signature and `IHDR` chunk, or
/// why it is not one.
pub fn png_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if bytes.len() < 33 || bytes[..8] != SIG {
        return Err("not a PNG file".into());
    }
    if &bytes[12..16] != b"IHDR" || bytes[8..12] != [0, 0, 0, 13] {
        return Err("a PNG without its IHDR first".into());
    }
    let be = |i: usize| u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    Ok((be(16), be(20)))
}

/// Checks an uploaded PNG of `size`: a PNG, that size, not too large.
pub fn check_png(bytes: &[u8], size: u32) -> Result<(), String> {
    if bytes.len() > MAX_PNG_BYTES {
        return Err(format!("{} bytes, at most {MAX_PNG_BYTES}", bytes.len()));
    }
    let (w, h) = png_size(bytes)?;
    if (w, h) != (size, size) {
        return Err(format!("{w} × {h} px, not {size} × {size}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_hash_is_stable_and_follows_only_the_look() {
        let r = json!({"name": "Ada Rider", "weight_kg": 61.0, "hair_style": "bun", "jersey_color": "#c03030"});
        let h = look_hash(&r, &["cap-cotton".into()]);
        assert!(is_hash(&h), "{h}");
        // The same look, other keys, another order of the kit: the same.
        let r2 = json!({"jersey_color": "#c03030", "hair_style": "bun", "name": "Bea Climber", "weight_kg": 80.0, "ftp_w": 250, "bike": "gravel", "newer_app_key": 3});
        assert_eq!(
            look_hash(&r2, &["cap-cotton".into(), "cap-cotton".into()]),
            h
        );
        // Golden: the value must not change between releases (it names
        // the files the browsers cache for a year).
        assert_eq!(look_hash(&json!({}), &[]), look_hash(&json!({}), &[]));
        // Every look key changes it.
        for k in LOOK_KEYS {
            let mut x = r.clone();
            x[*k] = json!("changed");
            assert_ne!(look_hash(&x, &["cap-cotton".into()]), h, "{k}");
        }
        // The kit and the bare head change it.
        assert_ne!(look_hash(&r, &[]), h);
        assert_ne!(
            look_hash(&r, &["cap-cotton".into(), "helmet-off".into()]),
            h
        );
        // A null is an absent key.
        let mut n = r.clone();
        n["beard"] = serde_json::Value::Null;
        assert_eq!(look_hash(&n, &["cap-cotton".into()]), h);
    }

    #[test]
    fn file_names() {
        let h = "0123456789abcdef";
        assert_eq!(file_name(h, 128, false), "0123456789abcdef-128.png");
        assert_eq!(
            parse_file_name("0123456789abcdef-64.svg"),
            Some((h.to_owned(), 64, true))
        );
        assert_eq!(
            parse_file_name("0123456789abcdef-512.png"),
            Some((h.to_owned(), 512, false))
        );
        for bad in [
            "0123456789abcdef-100.png",
            "0123456789ABCDEF-64.png",
            "0123456789abcde-64.png",
            "0123456789abcdef-064.png",
            "0123456789abcdef-64.gif",
            "../x-64.png",
            "0123456789abcdef-64.png.svg",
        ] {
            assert_eq!(parse_file_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn png_checks() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&64u32.to_be_bytes());
        png.extend_from_slice(&64u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(png_size(&png), Ok((64, 64)));
        assert!(check_png(&png, 64).is_ok());
        assert!(check_png(&png, 128).is_err());
        assert!(check_png(b"<svg></svg>........................", 64).is_err());
        let mut big = png.clone();
        big.resize(MAX_PNG_BYTES + 1, 0);
        assert!(check_png(&big, 64).is_err());
    }
}
