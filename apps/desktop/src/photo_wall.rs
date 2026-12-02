//! The desktop's photo index for the workshop's photo wall (spec 14
//! Phase 4, 4P W-P4): the ride photographer's sidecars (`photo-N.toml` in
//! `<data dir>/ocw/rides/<ride>/photos/`, the photo itself in the
//! activities folder or beside the sidecar; screenshots have no sidecar
//! and never hang) are indexed into `photo-index.json` in the data folder
//! with a 512 px thumbnail each (`photo-thumbs/<id>.jpg`), on a thread at
//! the start and again after every photo taken; the wall's photos are
//! picked from it by `ocw_world::photo_wall::pick` (Q39: automatically,
//! up to 15) into `ocw_ui::workshop::decor::WallPhotos`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use ocw_assets::workshop::decor::{Thumb, WallPhoto};
use ocw_client::photographer::PhotoMeta;
use ocw_ui::workshop::decor::WallPhotos;
use ocw_world::photo_wall::{self, Candidate};
use serde::{Deserialize, Serialize};

use crate::recording::Recording;

/// The thumbnails' size (px, 16 : 9; Q41: 512 px).
pub const THUMB_W: u32 = 512;
pub const THUMB_H: u32 = 288;

/// One indexed photo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Indexed {
    pub id: String,
    pub sidecar: String,
    pub photo: String,
    pub meta: PhotoMeta,
    /// The thumbnail's mean brightness (the exposure check).
    pub brightness: f32,
}

/// `photo-index.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Index {
    pub photos: Vec<Indexed>,
}

/// Every sidecar below `rides` (`<ride>/photos/photo-*.toml`), with its
/// photo's path (the sidecar's `path`, else its `file` beside it).
pub fn sidecars(rides: &Path) -> Vec<(PathBuf, PathBuf, PhotoMeta)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(rides) else {
        return out;
    };
    let mut ride_dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    ride_dirs.sort();
    for d in ride_dirs {
        let Ok(files) = std::fs::read_dir(d.join("photos")) else {
            continue;
        };
        let mut files: Vec<PathBuf> = files.flatten().map(|e| e.path()).collect();
        files.sort();
        for f in files {
            let name = f.file_name().map(|n| n.to_string_lossy().into_owned());
            if !name.is_some_and(|n| n.starts_with("photo-") && n.ends_with(".toml")) {
                continue;
            }
            let Some(meta) = std::fs::read_to_string(&f)
                .ok()
                .and_then(|t| toml::from_str::<PhotoMeta>(&t).ok())
            else {
                continue;
            };
            let photo = meta.path.as_ref().map_or_else(
                || f.parent().unwrap_or(Path::new(".")).join(&meta.file),
                PathBuf::from,
            );
            out.push((f, photo, meta));
        }
    }
    out
}

/// A photo's thumbnail: scaled and cut to 512 × 288.
pub fn thumbnail(photo: &Path) -> Result<image::RgbaImage, String> {
    let img = image::open(photo).map_err(|e| format!("{}: {e}", photo.display()))?;
    Ok(img
        .resize_to_fill(THUMB_W, THUMB_H, image::imageops::FilterType::Triangle)
        .to_rgba8())
}

fn brightness(t: &image::RgbaImage) -> f32 {
    let n = (t.width() * t.height()).max(1) as f64;
    let sum: f64 = t
        .pixels()
        .map(|p| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64)
        .sum();
    (sum / n / 255.0) as f32
}

/// Builds the index (thumbnails cached in `thumbs`, kept between runs).
pub fn build_index(rides: &Path, thumbs: &Path) -> Index {
    let _ = std::fs::create_dir_all(thumbs);
    let mut photos = Vec::new();
    for (side, photo, meta) in sidecars(rides) {
        let id = photo_wall::photo_id(&meta.ride, meta.time_unix_s, &meta.world);
        let cached = thumbs.join(format!("{id}.jpg"));
        let t = match image::open(&cached) {
            Ok(i) => i.to_rgba8(),
            Err(_) => match thumbnail(&photo) {
                Ok(t) => {
                    let _ = image::DynamicImage::ImageRgba8(t.clone())
                        .to_rgb8()
                        .save(&cached);
                    t
                }
                Err(e) => {
                    debug!("photo wall: {e}");
                    continue;
                }
            },
        };
        photos.push(Indexed {
            id,
            sidecar: side.to_string_lossy().into_owned(),
            photo: photo.to_string_lossy().into_owned(),
            brightness: brightness(&t),
            meta,
        });
    }
    Index { photos }
}

/// The candidates of an index.
pub fn candidates(index: &Index) -> Vec<Candidate> {
    index
        .photos
        .iter()
        .map(|p| Candidate {
            id: p.id.clone(),
            ride: p.meta.ride.clone(),
            world: p.meta.world.clone(),
            taken_unix: p.meta.time_unix_s,
            lat: p.meta.lat,
            lon: p.meta.lon,
            score: p.meta.score.total,
            landmark: p.meta.score.landmark,
            light: p.meta.score.light,
            sun_deg: p.meta.sun_deg,
            riders_in_frame: p.meta.riders_in_frame,
            drone: p.meta.camera.carrier == "drone",
            brightness: Some(p.brightness),
        })
        .collect()
}

/// The wall's caption of a photo: the place (the world) and the date –
/// never a rider's name.
pub fn caption(m: &PhotoMeta) -> String {
    let place = if m.world.is_empty() {
        m.route.clone()
    } else {
        ocw_ui::workshop::decor::place_of(&m.world)
    };
    format!("{place}, {}", m.time.get(..10).unwrap_or(""))
}

/// The wall's photos of an index (picked, with their thumbnails).
pub fn wall(index: &Index, thumbs: &Path, now_unix: i64) -> WallPhotos {
    let c = candidates(index);
    let picked = photo_wall::pick(&c, ocw_assets::workshop::decor::PHOTOS_DESKTOP, now_unix);
    WallPhotos {
        photos: picked
            .into_iter()
            .map(|i| {
                let p = &index.photos[i];
                let thumb = image::open(thumbs.join(format!("{}.jpg", p.id)))
                    .ok()
                    .map(|im| {
                        let t = im.to_rgba8();
                        Thumb {
                            w: t.width(),
                            h: t.height(),
                            rgba: t.into_raw(),
                        }
                    });
                (
                    WallPhoto {
                        id: p.id.clone(),
                        caption: caption(&p.meta),
                        taken_unix: p.meta.time_unix_s,
                    },
                    thumb,
                )
            })
            .collect(),
    }
}

/// The wall's photos as the account keeps them (their iconic score).
pub fn wall_docs(index: &Index, w: &WallPhotos) -> Vec<ocw_account_api::wall::WallPhotoDoc> {
    let c = candidates(index);
    w.photos
        .iter()
        .filter_map(|(p, _)| {
            let i = index.photos.iter().position(|x| x.id == p.id)?;
            Some(ocw_account_api::wall::WallPhotoDoc {
                id: p.id.clone(),
                caption: p.caption.clone(),
                taken_unix: p.taken_unix,
                score: photo_wall::iconic(&c[i]),
                world: index.photos[i].meta.world.clone(),
                ride: index.photos[i].meta.ride.clone(),
                bytes: 0,
            })
        })
        .collect()
}

/// Syncs the wall with the account (spec 4P, Q41): this computer's
/// photos that hang go up as 512 px thumbnails, the other devices' come
/// down; both end with the same wall. Off the frame (the index's thread).
pub fn sync_with_account(
    issuer: &str,
    token: &str,
    local: WallPhotos,
    docs: &[ocw_account_api::wall::WallPhotoDoc],
    thumbs: &Path,
) -> Result<WallPhotos, String> {
    use base64::Engine;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(std::time::Duration::from_secs(20)))
        .build()
        .into();
    let auth = format!("Bearer {token}");
    let mut r = agent
        .get(&format!("{issuer}/account/wall"))
        .header("authorization", &auth)
        .call()
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() != 200 {
        return Err(format!("GET /account/wall: {}", r.status()));
    }
    let account: ocw_account_api::wall::WallList =
        serde_json::from_str(&r.body_mut().read_to_string().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let plan = ocw_ui::workshop::decor::plan_wall_sync(docs, &account.photos);
    for id in &plan.upload {
        let (Some(doc), Ok(jpeg)) = (
            docs.iter().find(|d| &d.id == id),
            std::fs::read(thumbs.join(format!("{id}.jpg"))),
        ) else {
            continue;
        };
        let body = serde_json::json!({
            "photo": doc,
            "jpeg_b64": base64::engine::general_purpose::STANDARD.encode(&jpeg),
        });
        let r = agent
            .put(&format!("{issuer}/account/wall/{id}"))
            .header("authorization", &auth)
            .header("content-type", "application/json")
            .send(body.to_string());
        if let Ok(r) = r
            && r.status().as_u16() != 200
        {
            debug!(id, status = r.status().as_u16(), "photo wall upload");
        }
    }
    let mut out = WallPhotos::default();
    for d in &plan.wall {
        if let Some(p) = local.photos.iter().find(|(p, _)| p.id == d.id) {
            out.photos.push(p.clone());
            continue;
        }
        let thumb = agent
            .get(&format!("{issuer}/account/wall/{}", d.id))
            .header("authorization", &auth)
            .call()
            .ok()
            .filter(|r| r.status().as_u16() == 200)
            .and_then(|mut r| r.body_mut().read_to_vec().ok())
            .and_then(|b| image::load_from_memory(&b).ok())
            .map(|i| {
                let t = i.to_rgba8();
                Thumb {
                    w: t.width(),
                    h: t.height(),
                    rgba: t.into_raw(),
                }
            });
        out.photos.push((
            WallPhoto {
                id: d.id.clone(),
                caption: d.caption.clone(),
                taken_unix: d.taken_unix,
            },
            thumb,
        ));
    }
    Ok(out)
}

/// The index being built on a thread, and when to build it again.
#[derive(Resource, Default)]
pub struct PhotoIndexer {
    pending: Option<Arc<Mutex<Option<WallPhotos>>>>,
    /// Build again now.
    pub dirty: bool,
    /// Build again in this many seconds (a photo is being written).
    pub later: Option<f32>,
}

pub struct PhotoWallPlugin;

impl Plugin for PhotoWallPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(PhotoIndexer {
            pending: None,
            dirty: true,
            later: None,
        })
        .add_systems(Update, index_photos);
    }
}

fn index_photos(
    time: Res<Time<Real>>,
    mut idx: ResMut<PhotoIndexer>,
    rec: Option<Res<Recording>>,
    mut wall_res: Option<ResMut<WallPhotos>>,
    account: Option<Res<crate::account::Account>>,
) {
    if let Some(t) = idx.later {
        let t = t - time.delta_secs();
        if t <= 0.0 {
            idx.later = None;
            idx.dirty = true;
        } else {
            idx.later = Some(t);
        }
    }
    if let Some(p) = idx.pending.clone() {
        let ready = p.lock().ok().and_then(|mut s| s.take());
        if let Some(w) = ready {
            info!(photos = w.photos.len(), "photo wall indexed");
            if let Some(r) = wall_res.as_mut() {
                **r = w;
            }
            idx.pending = None;
        }
        return;
    }
    if !idx.dirty {
        return;
    }
    let Some(rides) = rec.and_then(|r| r.dir.clone()) else {
        return;
    };
    idx.dirty = false;
    // Signed in: the wall syncs with the account's (Q41).
    let account = account.and_then(|a| Some((a.issuer()?.to_owned(), a.access_token()?)));
    let data = rides
        .parent()
        .map_or_else(|| rides.clone(), Path::to_path_buf);
    let slot = Arc::new(Mutex::new(None));
    idx.pending = Some(slot.clone());
    let spawned = std::thread::Builder::new()
        .name("photo-index".into())
        .spawn(move || {
            let thumbs = data.join("photo-thumbs");
            let index = build_index(&rides, &thumbs);
            if let Ok(text) = serde_json::to_string_pretty(&index) {
                let _ = std::fs::write(data.join("photo-index.json"), text);
            }
            let mut w = wall(&index, &thumbs, crate::recording::unix_now());
            if let Some((issuer, token)) = account {
                let docs = wall_docs(&index, &w);
                match sync_with_account(&issuer, &token, w.clone(), &docs, &thumbs) {
                    Ok(synced) => w = synced,
                    Err(e) => debug!("photo wall: the account's wall: {e}"),
                }
            }
            if let Ok(mut s) = slot.lock() {
                *s = Some(w);
            }
        });
    if spawned.is_err() {
        idx.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_photo(
        dir: &Path,
        ride: &str,
        n: usize,
        world: &str,
        shade: u8,
        in_activities: Option<&Path>,
    ) {
        let side = dir.join(ride).join("photos");
        std::fs::create_dir_all(&side).unwrap();
        let (photo_dir, path) = match in_activities {
            Some(a) => (a.to_path_buf(), true),
            None => (side.clone(), false),
        };
        std::fs::create_dir_all(&photo_dir).unwrap();
        let file = format!("OCW-{ride}-photo-{n}.jpg");
        let img = image::RgbImage::from_pixel(640, 360, image::Rgb([shade, shade, shade]));
        img.save(photo_dir.join(&file)).unwrap();
        let mut meta = crate::photos::tests::meta(
            n,
            file.clone(),
            path.then(|| photo_dir.join(&file).to_string_lossy().into_owned()),
            &ocw_render::media::MediaTime {
                unix_s: 1_794_822_000 + n as i64 * 3600,
                offset_s: 0,
            },
        );
        meta.ride = ride.into();
        meta.world = world.into();
        // Places kilometres apart (no two of the same place hang).
        meta.lat = Some(40.0 + f64::from(shade) * 0.05);
        std::fs::write(
            side.join(format!("photo-{n}.toml")),
            toml::to_string_pretty(&meta).unwrap(),
        )
        .unwrap();
    }

    /// W-P4: the index finds the photos of the rides' sidecars – in an S
    /// recording's or a day's folder of the activities folder and beside
    /// the sidecar – and skips screenshots (no sidecar); too dark photos
    /// stay off the wall; the thumbnails are 512 × 288 and cached.
    #[test]
    fn the_index_finds_the_photos_and_skips_screenshots() {
        let base = std::env::temp_dir().join(format!("ocw-photo-wall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let rides = base.join("ocw/rides");
        let acts = base.join("Activities/OCW/2026-11-18");
        let s_folder = base.join("Activities/OCW/2026-11-18 Puerto de la Cruz");
        write_photo(
            &rides,
            "2026-11-18_09-00-00",
            1,
            "tenerife",
            140,
            Some(&acts),
        );
        write_photo(
            &rides,
            "2026-11-18_09-00-00",
            2,
            "tenerife",
            120,
            Some(&s_folder),
        );
        write_photo(
            &rides,
            "2026-11-19_09-00-00",
            1,
            "Black Forest - north",
            100,
            None,
        );
        write_photo(
            &rides,
            "2026-11-20_09-00-00",
            1,
            "Black Forest - north",
            10,
            None,
        );
        // A screenshot in the day's folder: no sidecar, never indexed.
        image::RgbImage::new(64, 36)
            .save(acts.join("OCW-2026-11-18_10-00-00-screenshot.jpg"))
            .unwrap();
        let thumbs = base.join("ocw/photo-thumbs");
        let index = build_index(&rides, &thumbs);
        assert_eq!(index.photos.len(), 4);
        assert!(index.photos.iter().all(|p| !p.photo.contains("screenshot")));
        assert!(thumbs.join(format!("{}.jpg", index.photos[0].id)).exists());
        let w = wall(&index, &thumbs, 1_795_000_000);
        // The dark one is left out; one per ride.
        assert_eq!(
            w.photos.len(),
            2,
            "{:?}",
            w.photos.iter().map(|p| &p.0.caption).collect::<Vec<_>>()
        );
        let t = w.photos[0].1.as_ref().unwrap();
        assert_eq!((t.w, t.h), (THUMB_W, THUMB_H));
        assert!(
            w.photos
                .iter()
                .any(|p| p.0.caption.starts_with("Black Forest, "))
        );
        assert!(
            w.photos
                .iter()
                .any(|p| p.0.caption.starts_with("Tenerife, 2026-11-"))
        );
        // Again: from the cache, the same.
        assert_eq!(build_index(&rides, &thumbs), index);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Older sidecars without the new fields read as 0 riders and no sun.
    #[test]
    fn older_sidecars_read_as_no_riders() {
        let m = crate::photos::tests::meta(
            1,
            "x.jpg".into(),
            None,
            &ocw_render::media::MediaTime {
                unix_s: 1,
                offset_s: 0,
            },
        );
        let mut text = toml::to_string_pretty(&m).unwrap();
        text = text
            .lines()
            .filter(|l| !l.starts_with("riders_in_frame") && !l.starts_with("sun_deg"))
            .collect::<Vec<_>>()
            .join("\n");
        let back: PhotoMeta = toml::from_str(&text).unwrap();
        assert_eq!(back.riders_in_frame, 0);
        assert_eq!(back.sun_deg, None);
    }
}
