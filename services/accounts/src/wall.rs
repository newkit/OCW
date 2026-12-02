//! The photo wall's thumbnails in the account (spec 14 Phase 4, 4P, Q41
//! (b)): `GET /account/wall`, `GET` / `PUT` / `DELETE /account/wall/{id}`
//! with the account's token – only the rider sees them, never on a public
//! URL; in the export (as base64), deleted with the account. Limits: at
//! most 15 photos, 512 px a side, 1 MB per rider together; a photo put
//! into a full wall replaces the weakest when it scores higher (the same
//! rule as the apps' merge, `ocw_account_api::wall::merge`), else it is
//! refused (`409 full`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use base64::Engine;
use ocw_account_api::wall::{self, MAX_BYTES, MAX_PHOTOS, WallList, WallPhotoDoc, WallPut};

use crate::service::AuthService;
use crate::workshop::ApiFail;

/// A kept photo: its summary and its JPEG.
#[derive(Debug, Clone, PartialEq)]
pub struct WallEntry {
    pub photo: WallPhotoDoc,
    pub jpeg: Vec<u8>,
}

/// Where the walls are kept.
pub trait WallStore: Send + Sync {
    fn wall(&self, account: &str) -> Result<Vec<WallEntry>, String>;
    fn put_photo(&self, account: &str, e: &WallEntry) -> Result<(), String>;
    fn delete_photo(&self, account: &str, id: &str) -> Result<(), String>;
    fn delete_wall(&self, account: &str) -> Result<(), String>;
}

/// The walls in memory (development, tests).
#[derive(Default)]
pub struct MemWall(Mutex<HashMap<String, Vec<WallEntry>>>);

impl WallStore for MemWall {
    fn wall(&self, account: &str) -> Result<Vec<WallEntry>, String> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(account)
            .cloned()
            .unwrap_or_default())
    }

    fn put_photo(&self, account: &str, e: &WallEntry) -> Result<(), String> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let w = m.entry(account.to_owned()).or_default();
        w.retain(|x| x.photo.id != e.photo.id);
        w.push(e.clone());
        Ok(())
    }

    fn delete_photo(&self, account: &str, id: &str) -> Result<(), String> {
        if let Some(w) = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(account)
        {
            w.retain(|x| x.photo.id != id);
        }
        Ok(())
    }

    fn delete_wall(&self, account: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(account);
        Ok(())
    }
}

fn storage(e: String) -> ApiFail {
    tracing::warn!(error = %e, "wall storage");
    ApiFail::new(500, "server_error", "storage error")
}

/// A photo id: 1 – 64 letters, digits, `-` or `_`.
fn check_id(id: &str) -> Result<(), ApiFail> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(ApiFail::new(400, "invalid_request", "a photo id"))
    }
}

/// The wall's requests of the account.
pub struct Wall {
    auth: Arc<AuthService>,
}

impl Wall {
    pub fn new(auth: Arc<AuthService>) -> Self {
        Self { auth }
    }

    fn store(&self) -> &Arc<dyn WallStore> {
        self.auth.wall_store()
    }

    /// `GET /account/wall`: the photos, best first.
    pub fn list(&self, authorization: Option<&str>) -> Result<WallList, ApiFail> {
        let c = self.auth.bearer(authorization)?;
        let w = self.store().wall(&c.sub).map_err(storage)?;
        let photos: Vec<WallPhotoDoc> =
            wall::merge(&[], &w.iter().map(|e| e.photo.clone()).collect::<Vec<_>>());
        Ok(WallList {
            bytes: w.iter().map(|e| e.jpeg.len()).sum(),
            photos,
        })
    }

    /// `GET /account/wall/{id}`: the JPEG.
    pub fn jpeg(&self, authorization: Option<&str>, id: &str) -> Result<Vec<u8>, ApiFail> {
        let c = self.auth.bearer(authorization)?;
        check_id(id)?;
        self.store()
            .wall(&c.sub)
            .map_err(storage)?
            .into_iter()
            .find(|e| e.photo.id == id)
            .map(|e| e.jpeg)
            .ok_or_else(|| ApiFail::new(404, "not_found", "no such photo"))
    }

    /// `PUT /account/wall/{id}`: keeps the photo (the limits checked; a
    /// full wall takes it only in place of a weaker one).
    pub fn put(
        &self,
        authorization: Option<&str>,
        id: &str,
        body: &[u8],
    ) -> Result<WallList, ApiFail> {
        let c = self.auth.bearer(authorization)?;
        check_id(id)?;
        let p: WallPut = serde_json::from_slice(body)
            .map_err(|e| ApiFail::new(400, "invalid_request", e.to_string()))?;
        if p.photo.id != id {
            return Err(ApiFail::new(400, "invalid_request", "the id differs"));
        }
        let jpeg = base64::engine::general_purpose::STANDARD
            .decode(p.jpeg_b64.as_bytes())
            .map_err(|_| ApiFail::new(400, "invalid_request", "the JPEG's base64"))?;
        wall::check_thumb(&jpeg).map_err(|e| ApiFail::new(400, "invalid_request", e))?;
        let mut photo = p.photo.clone();
        photo.bytes = jpeg.len();
        let have = self.store().wall(&c.sub).map_err(storage)?;
        let docs: Vec<WallPhotoDoc> = have.iter().map(|e| e.photo.clone()).collect();
        let merged = wall::merge(&docs, std::slice::from_ref(&photo));
        if !merged.iter().any(|x| x.id == photo.id) {
            return Err(ApiFail::new(
                409,
                "full",
                format!("the wall has {MAX_PHOTOS} better photos"),
            ));
        }
        // The bytes of what stays, with the new one.
        let bytes: usize = merged
            .iter()
            .map(|x| {
                if x.id == photo.id {
                    jpeg.len()
                } else {
                    have.iter()
                        .find(|e| e.photo.id == x.id)
                        .map_or(0, |e| e.jpeg.len())
                }
            })
            .sum();
        if bytes > MAX_BYTES {
            return Err(ApiFail::new(
                413,
                "too_large",
                format!("{bytes} bytes: at most {MAX_BYTES} a rider"),
            ));
        }
        // The weakest that fell off goes.
        for old in &docs {
            if !merged.iter().any(|x| x.id == old.id) {
                self.store()
                    .delete_photo(&c.sub, &old.id)
                    .map_err(storage)?;
            }
        }
        self.store()
            .put_photo(&c.sub, &WallEntry { photo, jpeg })
            .map_err(storage)?;
        self.list(authorization)
    }

    /// `DELETE /account/wall/{id}`.
    pub fn delete(&self, authorization: Option<&str>, id: &str) -> Result<WallList, ApiFail> {
        let c = self.auth.bearer(authorization)?;
        check_id(id)?;
        self.store().delete_photo(&c.sub, id).map_err(storage)?;
        self.list(authorization)
    }
}

/// The wall in the account's export (base64 JPEGs) and deletion.
pub struct WallHooks {
    pub store: Arc<dyn WallStore>,
}

impl crate::AccountHooks for WallHooks {
    fn name(&self) -> &str {
        "photo_wall"
    }

    fn export(&self, account: &str) -> serde_json::Value {
        let w = self.store.wall(account).unwrap_or_default();
        serde_json::Value::Array(
            w.iter()
                .map(|e| {
                    serde_json::json!({
                        "photo": e.photo,
                        "jpeg_b64": base64::engine::general_purpose::STANDARD.encode(&e.jpeg),
                    })
                })
                .collect(),
        )
    }

    fn delete(&self, account: &str) {
        if let Err(e) = self.store.delete_wall(account) {
            tracing::warn!(error = %e, "deleting the photo wall");
        }
    }
}
