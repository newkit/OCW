//! The page's storage for what a signed-out rider keeps in the browser
//! (spec 14 Phase 4, 4Q: "signed out, local riders and bikes in the
//! browser's storage, as in an offline ride"): the rider profiles and the
//! local wallet (garage and hearts) under their own `localStorage` keys.
//! Natively (the tests) a memory map stands in for `localStorage`, so the
//! same code path is tested headless.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use ocw_client::riders::{Rider, Riders};

use crate::profiles::{ProfilesStore, RiderProfiles};
use crate::settings::TextStore;
use crate::workshop::wallet::{WalletStore, WalletTexts};

/// `localStorage`: the rider profiles (the TOML of `ocw.toml [riders]`).
pub const RIDERS_KEY: &str = "ocw-riders";
/// `localStorage`: the local garage (the TOML of `workshop.toml`).
pub const WORKSHOP_KEY: &str = "ocw-workshop";
/// `localStorage`: the local hearts ledger (JSON lines).
pub const LEDGER_KEY: &str = "ocw-hearts-ledger";

/// Text values by key: the page's `localStorage`, or a memory map.
pub trait PageStore: Send + Sync {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    /// Forgets the text under `key` (none there: nothing happens).
    fn remove(&self, key: &str) -> Result<(), String>;
    /// "this browser (localStorage)", "memory".
    fn describe(&self) -> String;
}

/// The app's page storage.
#[derive(Resource, Clone)]
pub struct PageStorage(pub Arc<dyn PageStore>);

impl PageStorage {
    /// The page's `localStorage` (natively: a new memory map).
    pub fn local() -> Self {
        #[cfg(target_arch = "wasm32")]
        return Self(Arc::new(LocalStore));
        #[cfg(not(target_arch = "wasm32"))]
        Self::memory()
    }

    /// A memory map (tests; a page without `localStorage`).
    pub fn memory() -> Self {
        Self(Arc::new(MemoryStore::default()))
    }

    /// The text under `key` as a [`TextStore`].
    pub fn text(&self, key: &str) -> KeyText {
        KeyText {
            storage: self.clone(),
            key: key.to_owned(),
        }
    }

    /// The local wallet's store (garage and ledger).
    pub fn wallet(&self) -> WalletStore {
        WalletStore(Arc::new(StorageWallet(self.clone())))
    }

    /// The rider profiles kept here, and the riding one: the active
    /// profile; without any, a new rider with a made-up name from the
    /// dice (4N N1), kept at once so the dressing room's changes are
    /// saved with it.
    pub fn profiles(&self) -> (RiderProfiles, Vec<String>) {
        let mut warnings = Vec::new();
        let mut riders = match self.0.get(RIDERS_KEY) {
            Some(text) => match Riders::parse(&text) {
                Ok((r, w)) => {
                    warnings.extend(w);
                    r
                }
                Err(e) => {
                    warnings.push(format!("rider profiles: {e} (started anew)"));
                    Riders::default()
                }
            },
            None => Riders::default(),
        };
        if riders.riders.is_empty() {
            let rider = Rider {
                name: riders.new_name(),
                ..Rider::default()
            };
            if let Err(e) = riders.add(rider) {
                warnings.push(format!("rider profiles: {e}"));
            }
        }
        let store = Arc::new(self.text(RIDERS_KEY));
        let p = RiderProfiles {
            riding: riders.active(),
            riders,
            path: Some(store),
        };
        if let Err(e) = p.save() {
            warnings.push(format!("rider profiles: {e}"));
        }
        (p, warnings)
    }
}

/// The text under one key.
#[derive(Clone)]
pub struct KeyText {
    storage: PageStorage,
    key: String,
}

impl TextStore for KeyText {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.storage.0.get(&self.key))
    }
    fn save(&mut self, text: &str) -> Result<(), String> {
        self.storage.0.set(&self.key, text)
    }
    fn describe(&self) -> String {
        format!("{} {:?}", self.storage.0.describe(), self.key)
    }
}

impl ProfilesStore for KeyText {
    fn write(&self, text: &str) -> Result<(), String> {
        self.storage.0.set(&self.key, text)
    }
    fn describe(&self) -> String {
        TextStore::describe(self)
    }
}

struct StorageWallet(PageStorage);

impl WalletTexts for StorageWallet {
    fn load(&self) -> (Option<String>, Option<String>) {
        (self.0.0.get(WORKSHOP_KEY), self.0.0.get(LEDGER_KEY))
    }
    fn save(&self, workshop: &str, ledger: &str) -> Result<(), String> {
        self.0.0.set(WORKSHOP_KEY, workshop)?;
        self.0.0.set(LEDGER_KEY, ledger)
    }
}

/// A memory map (tests).
#[derive(Default)]
pub struct MemoryStore(Mutex<BTreeMap<String, String>>);

impl PageStore for MemoryStore {
    fn get(&self, key: &str) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.to_owned(), value.to_owned());
        Ok(())
    }
    fn remove(&self, key: &str) -> Result<(), String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
        Ok(())
    }
    fn describe(&self) -> String {
        "memory".into()
    }
}

/// The page's `localStorage`.
#[cfg(target_arch = "wasm32")]
pub struct LocalStore;

#[cfg(target_arch = "wasm32")]
impl PageStore for LocalStore {
    fn get(&self, key: &str) -> Option<String> {
        web_sys::window()?
            .local_storage()
            .ok()??
            .get_item(key)
            .ok()?
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        web_sys::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .ok_or("no localStorage on this page")?
            .set_item(key, value)
            .map_err(|_| "localStorage is full or blocked".to_string())
    }
    fn remove(&self, key: &str) -> Result<(), String> {
        web_sys::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .ok_or("no localStorage on this page")?
            .remove_item(key)
            .map_err(|_| "localStorage is blocked".to_string())
    }
    fn describe(&self) -> String {
        "saved in this browser (localStorage)".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new page gets one rider with a made-up name, kept at once; the
    /// next visit rides the same rider.
    #[test]
    fn a_new_page_keeps_one_made_up_rider() {
        let s = PageStorage::memory();
        let (p, w) = s.profiles();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(p.riders.riders.len(), 1);
        assert!(
            ocw_core::name::check(&p.riding.name).is_ok(),
            "{}",
            p.riding.name
        );
        assert!(s.0.get(RIDERS_KEY).unwrap().contains(&p.riding.name));
        let (again, _) = s.profiles();
        assert_eq!(again.riding, p.riding);
        // A broken text: a new rider, warned.
        s.0.set(RIDERS_KEY, "rider = [[[").unwrap();
        let (fresh, w) = s.profiles();
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(fresh.riders.riders.len(), 1);
    }
}
