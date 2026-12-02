//! The photo wall's pictures in the account (spec 14 Phase 4, 4P; Q41
//! (b), decided 2026-12-01: "yes, keep them in the account"): up to 15
//! thumbnails of 512 px, at most 1 MB per rider, so every device –
//! desktop, browser, phone – shows the same wall; the full photos stay on
//! the device that took them. Visible only to the rider (the account's
//! token, never a public URL), in the account's export, deleted with the
//! account.
//!
//! `GET /account/wall` lists them ([`WallList`]), `GET
//! /account/wall/{id}` answers one JPEG, `PUT /account/wall/{id}` keeps one
//! ([`WallPut`]), `DELETE /account/wall/{id}` drops it.
//!
//! **Two devices** (the merge): the wall is a set of photos by id, not a
//! document with revisions – each device puts the photos of its own wall
//! and reads the account's; the account keeps the best [`MAX_PHOTOS`] by
//! their iconic score ([`merge`], the same rule on the backend and in the
//! apps), so the walls of both devices end up the same and nothing of
//! either is lost that would have hung.

use serde::{Deserialize, Serialize};

/// At most this many photos per rider (Q39: the computer's wall).
pub const MAX_PHOTOS: usize = 15;
/// The longest side of a thumbnail (px).
pub const MAX_SIDE: u32 = 512;
/// All of a rider's thumbnails together (bytes).
pub const MAX_BYTES: usize = 1_000_000;

/// One photo of the wall (its sidecar's summary; never a rider's name).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WallPhotoDoc {
    /// The photo's id (the hash of its ride, time and world).
    pub id: String,
    /// "Teide, 2026-11-18".
    pub caption: String,
    pub taken_unix: i64,
    /// The iconic score it was picked by.
    pub score: f64,
    #[serde(default)]
    pub world: String,
    #[serde(default)]
    pub ride: String,
    /// The JPEG's size (bytes; set by the backend).
    #[serde(default)]
    pub bytes: usize,
}

/// `PUT /account/wall/{id}`: the photo and its thumbnail (JPEG, base64).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WallPut {
    pub photo: WallPhotoDoc,
    pub jpeg_b64: String,
}

/// `GET /account/wall`: the photos (best first) and their bytes together.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WallList {
    pub photos: Vec<WallPhotoDoc>,
    pub bytes: usize,
}

/// The size (width, height) of a baseline or progressive JPEG, from its
/// SOF marker; `None`: no JPEG.
pub fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 4 || b[0] != 0xFF || b[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xFF {
            i += 1;
            continue;
        }
        let m = b[i + 1];
        if m == 0xD8 || m == 0x01 || (0xD0..=0xD7).contains(&m) || m == 0xFF {
            i += if m == 0xFF { 1 } else { 2 };
            continue;
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if matches!(m, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
            let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
            return Some((w, h));
        }
        i += 2 + len;
    }
    None
}

/// Checks a thumbnail: a JPEG, its longest side at most [`MAX_SIDE`].
pub fn check_thumb(jpeg: &[u8]) -> Result<(u32, u32), String> {
    let (w, h) = jpeg_size(jpeg).ok_or("not a JPEG")?;
    if w.max(h) > MAX_SIDE || w == 0 || h == 0 {
        return Err(format!("{w} × {h} px: at most {MAX_SIDE} px a side"));
    }
    Ok((w, h))
}

/// The wall of two devices (or the account's and a new photo): the
/// photos of both by id (the later copy of one id wins), the best
/// [`MAX_PHOTOS`] by score, the newer first on a tie.
pub fn merge(a: &[WallPhotoDoc], b: &[WallPhotoDoc]) -> Vec<WallPhotoDoc> {
    let mut all: Vec<WallPhotoDoc> = Vec::new();
    for p in a.iter().chain(b) {
        match all.iter_mut().find(|q| q.id == p.id) {
            Some(q) => *q = p.clone(),
            None => all.push(p.clone()),
        }
    }
    all.sort_by(|x, y| {
        y.score
            .total_cmp(&x.score)
            .then(y.taken_unix.cmp(&x.taken_unix))
            .then(x.id.cmp(&y.id))
    });
    all.truncate(MAX_PHOTOS);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn p(id: &str, score: f64, t: i64) -> WallPhotoDoc {
        WallPhotoDoc {
            id: id.into(),
            caption: format!("Teide, {id}"),
            taken_unix: t,
            score,
            world: "tenerife".into(),
            ride: id.into(),
            bytes: 0,
        }
    }

    /// Two devices' walls merge into the same wall either way: the best
    /// 15 of both, nothing that would hang lost.
    #[test]
    fn two_devices_merge_into_one_wall() {
        let desktop: Vec<_> = (0..12)
            .map(|k| p(&format!("d{k}"), 0.5 + k as f64 * 0.01, k))
            .collect();
        let phone: Vec<_> = (0..6)
            .map(|k| p(&format!("p{k}"), 0.9 - k as f64 * 0.1, 100 + k))
            .collect();
        let a = merge(&desktop, &phone);
        let b = merge(&phone, &desktop);
        assert_eq!(a, b);
        assert_eq!(a.len(), MAX_PHOTOS);
        assert_eq!(a[0].id, "p0", "the best first");
        assert!(a.iter().any(|x| x.id == "d11"));
        assert!(
            !a.iter().any(|x| x.id == "p5"),
            "0.4: weaker than every desktop photo"
        );
        // The same id twice: one copy.
        let c = merge(&[p("x", 0.5, 1)], &[p("x", 0.6, 1)]);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].score, 0.6);
    }

    #[test]
    fn jpeg_sizes() {
        // A minimal SOF0 header: 512 × 288.
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
        j.extend([0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01, 0x20, 0x02, 0x00, 0x03]);
        j.extend([0u8; 16]);
        assert_eq!(jpeg_size(&j), Some((512, 288)));
        assert_eq!(check_thumb(&j), Ok((512, 288)));
        let mut big = j.clone();
        big[16] = 0x04; // 516 wide
        assert!(check_thumb(&big).is_err());
        assert!(check_thumb(b"not a jpeg").is_err());
    }
}
