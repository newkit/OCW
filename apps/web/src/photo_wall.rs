//! The browser's photos for the workshop's photo wall (spec 14 Phase 4,
//! 4P W-P4): the browser keeps nothing of a photo it could show later (it
//! goes out as a download or into the chosen folder), so for every photo
//! it takes it keeps a **512 px thumbnail and the sidecar in IndexedDB**
//! (the page's `window.ocwPhotoWall`: database `ocw-photo-wall`, at most
//! 200 photos, the oldest dropped), and reads them back on start; the
//! wall's photos are picked from them by `ocw_world::photo_wall::pick`
//! (the phone's best 9 of the same choice).

use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use ocw_assets::workshop::decor::{Thumb, WallPhoto};
use ocw_client::photographer::PhotoMeta;
use ocw_ui::workshop::decor::{WallPhotos, place_of};
use ocw_world::photo_wall::{self, Candidate};

/// The thumbnails' size (px).
pub const THUMB_W: u32 = 512;
pub const THUMB_H: u32 = 288;

/// A stored photo: its sidecar and its thumbnail (JPEG).
#[derive(Debug, Clone)]
pub struct Stored {
    pub id: String,
    pub meta: PhotoMeta,
    pub jpeg: Vec<u8>,
}

/// The photos read back from IndexedDB, when they come.
#[derive(Resource, Default, Clone)]
pub struct StoredPhotos(pub Arc<Mutex<Option<Vec<Stored>>>>);

/// A thumbnail of a photo's RGB pixels: scaled and cut to 512 × 288, as a
/// JPEG.
pub fn thumbnail_jpeg(rgb: &image::RgbImage) -> Option<Vec<u8>> {
    let t = image::DynamicImage::ImageRgb8(rgb.clone())
        .resize_to_fill(THUMB_W, THUMB_H, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80)
        .encode_image(&t)
        .ok()?;
    Some(out)
}

/// The wall of the stored photos (picked; thumbnails decoded).
pub fn wall(stored: &[Stored], now_unix: i64, max: usize) -> WallPhotos {
    let thumbs: Vec<Option<image::RgbaImage>> = stored
        .iter()
        .map(|s| image::load_from_memory(&s.jpeg).ok().map(|i| i.to_rgba8()))
        .collect();
    let cands: Vec<Candidate> = stored
        .iter()
        .zip(&thumbs)
        .map(|(s, t)| Candidate {
            id: s.id.clone(),
            ride: s.meta.ride.clone(),
            world: s.meta.world.clone(),
            taken_unix: s.meta.time_unix_s,
            lat: s.meta.lat,
            lon: s.meta.lon,
            score: s.meta.score.total,
            landmark: s.meta.score.landmark,
            light: s.meta.score.light,
            sun_deg: s.meta.sun_deg,
            riders_in_frame: s.meta.riders_in_frame,
            drone: s.meta.camera.carrier == "drone",
            brightness: t.as_ref().map(mean_brightness),
        })
        .collect();
    WallPhotos {
        photos: photo_wall::pick(&cands, max, now_unix)
            .into_iter()
            .map(|i| {
                let s = &stored[i];
                let place = if s.meta.world.is_empty() {
                    s.meta.route.clone()
                } else {
                    place_of(&s.meta.world)
                };
                (
                    WallPhoto {
                        id: s.id.clone(),
                        caption: format!("{place}, {}", s.meta.time.get(..10).unwrap_or("")),
                        taken_unix: s.meta.time_unix_s,
                    },
                    thumbs[i].as_ref().map(|t| Thumb {
                        w: t.width(),
                        h: t.height(),
                        rgba: t.as_raw().clone(),
                    }),
                )
            })
            .collect(),
    }
}

fn mean_brightness(t: &image::RgbaImage) -> f32 {
    let n = (t.width() * t.height()).max(1) as f64;
    let s: f64 = t
        .pixels()
        .map(|p| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64)
        .sum();
    (s / n / 255.0) as f32
}

/// Keeps a photo for the wall (the page's IndexedDB).
pub fn keep(meta: &PhotoMeta, rgb: &image::RgbImage) {
    let Some(jpeg) = thumbnail_jpeg(rgb) else {
        return;
    };
    let id = photo_wall::photo_id(&meta.ride, meta.time_unix_s, &meta.world);
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsValue;
        let Ok(text) = serde_json::to_string(meta) else {
            return;
        };
        let bytes = js_sys::Uint8Array::from(jpeg.as_slice());
        if let Err(e) = crate::browser::call_page(
            "ocwPhotoWall",
            "put",
            &[
                JsValue::from_str(&id),
                JsValue::from_str(&text),
                bytes.into(),
            ],
        ) {
            warn!("photo wall: {e}");
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (id, jpeg);
}

/// Reads the stored photos back (once, at the start).
#[cfg(target_arch = "wasm32")]
fn load(slot: Arc<Mutex<Option<Vec<Stored>>>>) {
    use wasm_bindgen::JsCast;
    wasm_bindgen_futures::spawn_local(async move {
        let Ok(p) = crate::browser::call_page("ocwPhotoWall", "all", &[]) else {
            return;
        };
        let Ok(p) = p.dyn_into::<js_sys::Promise>() else {
            return;
        };
        let Ok(list) = wasm_bindgen_futures::JsFuture::from(p).await else {
            return;
        };
        let mut out = Vec::new();
        for row in js_sys::Array::from(&list).iter() {
            let row = js_sys::Array::from(&row);
            let id = row.get(0).as_string().unwrap_or_default();
            let meta = row
                .get(1)
                .as_string()
                .and_then(|t| serde_json::from_str::<PhotoMeta>(&t).ok());
            let jpeg = js_sys::Uint8Array::new(&row.get(2)).to_vec();
            if let Some(meta) = meta {
                out.push(Stored { id, meta, jpeg });
            }
        }
        if let Ok(mut s) = slot.lock() {
            *s = Some(out);
        }
    });
}

pub struct WebPhotoWallPlugin;

impl Plugin for WebPhotoWallPlugin {
    fn build(&self, app: &mut App) {
        let stored = StoredPhotos::default();
        #[cfg(target_arch = "wasm32")]
        load(stored.0.clone());
        app.insert_resource(stored)
            .init_resource::<KeptHere>()
            .init_resource::<AccountWall>()
            .add_systems(Update, (take_stored, sync_wall).chain());
    }
}

fn take_stored(
    stored: Res<StoredPhotos>,
    mut kept: ResMut<KeptHere>,
    mut aw: ResMut<AccountWall>,
    wall_res: Option<ResMut<WallPhotos>>,
) {
    let Some(mut w) = wall_res else { return };
    let got = stored.0.lock().ok().and_then(|mut s| s.take());
    if let Some(mut list) = got {
        list.append(&mut kept.0);
        kept.0 = list.clone();
        aw.due = true;
        let now = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        *w = wall(&list, now, ocw_assets::workshop::decor::PHOTOS_DESKTOP);
        info!(
            stored = list.len(),
            wall = w.photos.len(),
            "photo wall from IndexedDB"
        );
    }
}

/// A photo just taken joins the wall (without a reload).
pub fn add_taken(world: &mut World, meta: PhotoMeta, rgb: &image::RgbImage) {
    let Some(jpeg) = thumbnail_jpeg(rgb) else {
        return;
    };
    let id = photo_wall::photo_id(&meta.ride, meta.time_unix_s, &meta.world);
    let mut all: Vec<Stored> = world
        .get_resource::<KeptHere>()
        .map(|k| k.0.clone())
        .unwrap_or_default();
    all.push(Stored { id, meta, jpeg });
    let now = all.last().map_or(0, |s| s.meta.time_unix_s);
    let w = wall(&all, now, ocw_assets::workshop::decor::PHOTOS_DESKTOP);
    world.insert_resource(KeptHere(all));
    if let Some(mut a) = world.get_resource_mut::<AccountWall>() {
        a.due = true;
    }
    if let Some(mut r) = world.get_resource_mut::<WallPhotos>() {
        *r = w;
    }
}

/// The wall synced with the account (spec 4P, Q41), when it comes; and
/// whether a sync is due.
#[derive(Resource, Default, Clone)]
pub struct AccountWall {
    pub synced: Arc<Mutex<Option<WallPhotos>>>,
    pub due: bool,
    pub busy: bool,
}

/// The stored photos as the account keeps them (their iconic score).
pub fn docs_of(stored: &[Stored], w: &WallPhotos) -> Vec<ocw_account_api::wall::WallPhotoDoc> {
    w.photos
        .iter()
        .filter_map(|(p, _)| {
            let s = stored.iter().find(|s| s.id == p.id)?;
            let c = Candidate {
                id: s.id.clone(),
                ride: s.meta.ride.clone(),
                world: s.meta.world.clone(),
                taken_unix: s.meta.time_unix_s,
                lat: s.meta.lat,
                lon: s.meta.lon,
                score: s.meta.score.total,
                landmark: s.meta.score.landmark,
                light: s.meta.score.light,
                sun_deg: s.meta.sun_deg,
                riders_in_frame: s.meta.riders_in_frame,
                drone: s.meta.camera.carrier == "drone",
                brightness: None,
            };
            Some(ocw_account_api::wall::WallPhotoDoc {
                id: p.id.clone(),
                caption: p.caption.clone(),
                taken_unix: p.taken_unix,
                score: photo_wall::iconic(&c),
                world: s.meta.world.clone(),
                ride: s.meta.ride.clone(),
                bytes: 0,
            })
        })
        .collect()
}

/// Signed in, the wall syncs with the account's once its photos are read
/// (and after each photo taken): up go this browser's photos that hang,
/// down come the other devices'.
fn sync_wall(world: &mut World) {
    let Some(mut aw) = world.get_resource::<AccountWall>().cloned() else {
        return;
    };
    if let Some(w) = aw.synced.lock().ok().and_then(|mut s| s.take()) {
        info!(
            photos = w.photos.len(),
            "photo wall synced with the account"
        );
        if let Some(mut r) = world.get_resource_mut::<WallPhotos>() {
            *r = w;
        }
        aw.busy = false;
        world.insert_resource(aw);
        return;
    }
    if !aw.due || aw.busy {
        return;
    }
    let Some((issuer, token, _)) = crate::workshop::session(world) else {
        return;
    };
    aw.due = false;
    aw.busy = true;
    let stored = world
        .get_resource::<KeptHere>()
        .map(|k| k.0.clone())
        .unwrap_or_default();
    let local = world
        .get_resource::<WallPhotos>()
        .cloned()
        .unwrap_or_default();
    let docs = docs_of(&stored, &local);
    #[cfg(target_arch = "wasm32")]
    {
        let slot = aw.synced.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let w = sync_async(&issuer, &token, local, &docs, &stored).await;
            if let (Some(w), Ok(mut s)) = (w, slot.lock()) {
                *s = Some(w);
            }
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (issuer, token, local, docs, stored);
    world.insert_resource(aw);
}

#[cfg(target_arch = "wasm32")]
async fn sync_async(
    issuer: &str,
    token: &str,
    local: WallPhotos,
    docs: &[ocw_account_api::wall::WallPhotoDoc],
    stored: &[Stored],
) -> Option<WallPhotos> {
    use crate::account::call_json;
    use base64::Engine;
    let (s, body) = call_json("GET", &format!("{issuer}/account/wall"), None, token, None)
        .await
        .ok()?;
    if s != 200 {
        return None;
    }
    let account: ocw_account_api::wall::WallList = serde_json::from_str(&body).ok()?;
    let plan = ocw_ui::workshop::decor::plan_wall_sync(docs, &account.photos);
    for id in &plan.upload {
        let (Some(doc), Some(st)) = (
            docs.iter().find(|d| &d.id == id),
            stored.iter().find(|s| &s.id == id),
        ) else {
            continue;
        };
        let body = serde_json::json!({
            "photo": doc,
            "jpeg_b64": base64::engine::general_purpose::STANDARD.encode(&st.jpeg),
        })
        .to_string();
        let _ = call_json(
            "PUT",
            &format!("{issuer}/account/wall/{id}"),
            Some(&body),
            token,
            None,
        )
        .await;
    }
    let mut out = WallPhotos::default();
    for d in &plan.wall {
        if let Some(p) = local.photos.iter().find(|(p, _)| p.id == d.id) {
            out.photos.push(p.clone());
            continue;
        }
        let thumb = match call_json(
            "GET",
            &format!("{issuer}/account/wall/{}?as=json", d.id),
            None,
            token,
            None,
        )
        .await
        {
            Ok((200, b)) => serde_json::from_str::<serde_json::Value>(&b)
                .ok()
                .and_then(|v| v["jpeg_b64"].as_str().map(str::to_owned))
                .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
                .and_then(|j| image::load_from_memory(&j).ok())
                .map(|i| {
                    let t = i.to_rgba8();
                    Thumb {
                        w: t.width(),
                        h: t.height(),
                        rgba: t.into_raw(),
                    }
                }),
            _ => None,
        };
        out.photos.push((
            WallPhoto {
                id: d.id.clone(),
                caption: d.caption.clone(),
                taken_unix: d.taken_unix,
            },
            thumb,
        ));
    }
    Some(out)
}

/// This page's photos (with those read back).
#[derive(Resource, Default, Clone)]
pub struct KeptHere(pub Vec<Stored>);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_photos_make_the_wall() {
        let rgb = image::RgbImage::from_pixel(1280, 720, image::Rgb([120, 130, 140]));
        let jpeg = thumbnail_jpeg(&rgb).unwrap();
        let t = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((t.width(), t.height()), (THUMB_W, THUMB_H));
        assert!(jpeg.len() < 60_000, "≤ 60 KB: {}", jpeg.len());
        let meta: PhotoMeta = serde_json::from_value(serde_json::json!({
            "n": 1, "file": "x.jpg", "time_unix_s": 1_794_822_000, "time": "2026-11-18T10:00:00+00:00",
            "ride_s": 10.0, "ride": "2026-11-18_09-00-00", "world": "tenerife", "route": "Teide",
            "height_m": 2000.0, "heading_deg": 0.0, "pitch_deg": 0.0,
            "score": {"total": 0.6, "open": 0.5, "relief": 0.5, "water": 0.0, "landmark": 1.0,
                      "light": 0.5, "weather": 1.0, "framing": 1.0, "reach_m": 1000.0},
            "camera": {"kind": "side", "carrier": "drone", "eye": [0.0,0.0,0.0], "look": [0.0,0.0,1.0], "feet": [0.0,0.0,0.0]}
        }))
        .unwrap();
        assert_eq!(meta.riders_in_frame, 0, "older sidecars: 0");
        let w = wall(
            &[Stored {
                id: "a".into(),
                meta,
                jpeg,
            }],
            1_795_000_000,
            9,
        );
        assert_eq!(w.photos.len(), 1);
        assert_eq!(w.photos[0].0.caption, "Tenerife, 2026-11-18");
        assert!(w.photos[0].1.is_some());
    }
}
