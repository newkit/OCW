//! The rider's imported GPX routes in the page's storage (spec 2.7 *GPX
//! routes for hosted rides*, stage 3; G6 (a)): each route's file text
//! (the shared route text with its origin lines – the kept GPX's name, the
//! world, its version and graph fingerprint, the trim option) and the
//! stripped GPX it was matched from, under their own `localStorage` keys,
//! with an index of them all ([`INDEX_KEY`], JSON) for Navi → Routes.
//! When the world has a new version the route is matched again from the
//! kept GPX and its text replaced ([`GpxRouteStore::replace`]).
//! Natively (the tests) a memory map stands in for `localStorage`.

use serde::{Deserialize, Serialize};

use super::storage::PageStorage;

/// `localStorage`: the index of the imported routes (JSON).
pub const INDEX_KEY: &str = "ocw-gpx-routes";
/// The `localStorage` prefix of a route's file text.
pub const ROUTE_PREFIX: &str = "ocw-gpx-route:";
/// … and of its kept GPX.
pub const SOURCE_PREFIX: &str = "ocw-gpx-source:";

/// One imported route as the index keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptRoute {
    /// Its key in the page's storage (from its name, unique).
    pub key: String,
    pub name: String,
    /// The world it was matched on (`grid/32n/liechtenstein`).
    pub world: String,
    /// The world's version it was matched on.
    pub version: String,
    pub length_m: f64,
    pub climb_m: f64,
}

/// A route to keep.
#[derive(Debug, Clone, PartialEq)]
pub struct NewRoute<'a> {
    pub name: &'a str,
    pub world: &'a str,
    pub version: &'a str,
    pub length_m: f64,
    pub climb_m: f64,
    /// The route's file text (with its origin lines, [`source_file`]).
    pub route_text: &'a str,
    /// The stripped GPX it was matched from.
    pub kept_gpx: &'a str,
}

/// The kept GPX's name in a route's origin lines (`# gpx-source`).
pub fn source_file(key: &str) -> String {
    format!("{key}.source.gpx")
}

/// A key from a route's name: lower-case letters and digits, words joined
/// by `-` ("Ada's strip ride" → `ada-s-strip-ride`).
pub fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    let s = s.trim_end_matches('-').chars().take(40).collect::<String>();
    if s.is_empty() { "route".into() } else { s }
}

/// The imported routes in the page's storage.
#[derive(Clone)]
pub struct GpxRouteStore(pub PageStorage);

impl GpxRouteStore {
    /// Every route kept (an unreadable index reads as none).
    pub fn list(&self) -> Vec<KeptRoute> {
        self.0
            .0
            .get(INDEX_KEY)
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// The routes kept for the world `world_id` (`same_world`: older ids
    /// of the same zone too).
    pub fn for_world(&self, world_id: &str) -> Vec<KeptRoute> {
        self.list()
            .into_iter()
            .filter(|r| ocw_world::grid::same_world(&r.world, world_id))
            .collect()
    }

    pub fn get(&self, key: &str) -> Option<KeptRoute> {
        self.list().into_iter().find(|r| r.key == key)
    }

    /// A route's file text.
    pub fn route_text(&self, key: &str) -> Option<String> {
        self.0.0.get(&format!("{ROUTE_PREFIX}{key}"))
    }

    /// A route's kept GPX.
    pub fn kept_gpx(&self, key: &str) -> Option<String> {
        self.0.0.get(&format!("{SOURCE_PREFIX}{key}"))
    }

    fn write_index(&self, list: &[KeptRoute]) -> Result<(), String> {
        let text = serde_json::to_string(list).map_err(|e| e.to_string())?;
        self.0.0.set(INDEX_KEY, &text)
    }

    /// A key for `name` no kept route has.
    pub fn free_key(&self, name: &str) -> String {
        let list = self.list();
        let base = slug(name);
        let mut key = base.clone();
        let mut n = 2;
        while list.iter().any(|r| r.key == key) {
            key = format!("{base}-{n}");
            n += 1;
        }
        key
    }

    /// Keeps a route under `key` (from [`Self::free_key`]); the route
    /// text's origin names [`source_file`]`(key)`. Nothing is listed when
    /// a part could not be written (the storage is full: the message says
    /// so).
    pub fn keep(&self, key: &str, r: &NewRoute) -> Result<KeptRoute, String> {
        let full = |e: String| format!("not kept in this browser: {e}");
        self.0
            .0
            .set(&format!("{SOURCE_PREFIX}{key}"), r.kept_gpx)
            .map_err(full)?;
        if let Err(e) = self.0.0.set(&format!("{ROUTE_PREFIX}{key}"), r.route_text) {
            self.drop_texts(key);
            return Err(full(e));
        }
        let kept = KeptRoute {
            key: key.to_string(),
            name: r.name.to_string(),
            world: r.world.to_string(),
            version: r.version.to_string(),
            length_m: r.length_m,
            climb_m: r.climb_m,
        };
        let mut list = self.list();
        list.retain(|k| k.key != key);
        list.push(kept.clone());
        if let Err(e) = self.write_index(&list) {
            self.drop_texts(key);
            return Err(full(e));
        }
        Ok(kept)
    }

    /// G6: the route `key` matched again on `version` – its new text,
    /// length and climb.
    pub fn replace(
        &self,
        key: &str,
        version: &str,
        route_text: &str,
        length_m: f64,
        climb_m: f64,
    ) -> Result<(), String> {
        let mut list = self.list();
        let r = list
            .iter_mut()
            .find(|r| r.key == key)
            .ok_or_else(|| format!("no imported route {key:?}"))?;
        self.0.0.set(&format!("{ROUTE_PREFIX}{key}"), route_text)?;
        r.version = version.to_string();
        r.length_m = length_m;
        r.climb_m = climb_m;
        self.write_index(&list)
    }

    fn drop_texts(&self, key: &str) {
        let _ = self.0.0.remove(&format!("{ROUTE_PREFIX}{key}"));
        let _ = self.0.0.remove(&format!("{SOURCE_PREFIX}{key}"));
    }

    /// Forgets the route `key`.
    pub fn remove(&self, key: &str) -> Result<(), String> {
        let mut list = self.list();
        let before = list.len();
        list.retain(|r| r.key != key);
        if list.len() == before {
            return Err(format!("no imported route {key:?}"));
        }
        self.write_index(&list)?;
        self.drop_texts(key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route<'a>(name: &'a str, text: &'a str) -> NewRoute<'a> {
        NewRoute {
            name,
            world: "grid/32n/strip",
            version: "2026.12.15",
            length_m: 12_000.0,
            climb_m: 80.0,
            route_text: text,
            kept_gpx: "<gpx>made up</gpx>",
        }
    }

    #[test]
    fn routes_are_kept_listed_replaced_and_removed() {
        let store = GpxRouteStore(PageStorage::memory());
        assert!(store.list().is_empty());
        let key = store.free_key("Ada's strip ride");
        assert_eq!(key, "ada-s-strip-ride");
        store
            .keep(&key, &route("Ada's strip ride", "ocw-graph-route 1\n"))
            .unwrap();
        // The same name again gets its own key.
        let key2 = store.free_key("Ada's strip ride");
        assert_eq!(key2, "ada-s-strip-ride-2");
        store.keep(&key2, &route("Ada's strip ride", "r2")).unwrap();
        assert_eq!(store.list().len(), 2);
        assert_eq!(store.for_world("grid/32n/strip").len(), 2);
        assert!(store.for_world("grid/33n/elsewhere").is_empty());
        assert_eq!(
            store.route_text(&key).as_deref(),
            Some("ocw-graph-route 1\n")
        );
        assert_eq!(store.kept_gpx(&key).as_deref(), Some("<gpx>made up</gpx>"));
        // A new version: matched again.
        store
            .replace(&key, "2026.12.20", "new text", 12_500.0, 90.0)
            .unwrap();
        let r = store.get(&key).unwrap();
        assert_eq!((r.version.as_str(), r.length_m), ("2026.12.20", 12_500.0));
        assert_eq!(store.route_text(&key).as_deref(), Some("new text"));
        // Forgotten: the texts go with it.
        store.remove(&key).unwrap();
        assert!(store.route_text(&key).is_none() && store.kept_gpx(&key).is_none());
        assert_eq!(store.list().len(), 1);
        assert!(store.remove(&key).is_err());
    }

    /// A full storage keeps nothing half: no listed route without its
    /// texts.
    #[test]
    fn a_full_storage_keeps_nothing_half() {
        use super::super::storage::{MemoryStore, PageStore};
        struct Full(MemoryStore);
        impl PageStore for Full {
            fn get(&self, key: &str) -> Option<String> {
                self.0.get(key)
            }
            fn set(&self, key: &str, value: &str) -> Result<(), String> {
                if key.starts_with(ROUTE_PREFIX) {
                    return Err("localStorage is full or blocked".into());
                }
                self.0.set(key, value)
            }
            fn remove(&self, key: &str) -> Result<(), String> {
                self.0.remove(key)
            }
            fn describe(&self) -> String {
                "full".into()
            }
        }
        let store = GpxRouteStore(PageStorage(std::sync::Arc::new(Full(Default::default()))));
        let e = store.keep("a", &route("A", "text")).unwrap_err();
        assert!(e.contains("full"), "{e}");
        assert!(store.list().is_empty());
        assert!(
            store.kept_gpx("a").is_none(),
            "the kept GPX was dropped again"
        );
    }

    #[test]
    fn keys_are_slugs() {
        assert_eq!(slug("  Vaduz – Malbun!  "), "vaduz-malbun");
        assert_eq!(slug("###"), "route");
    }
}
