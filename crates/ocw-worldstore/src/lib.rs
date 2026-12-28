//! World packages on disk and on the wire (spec §4.7, §12): key files,
//! the trusted roots, the local package cache, loading with verification
//! and downloading over HTTP(S).
//!
//! The verification itself is pure and lives in [`ocw_world::manifest`];
//! this crate adds the file system, the clock and the network, so most of
//! it is used by the desktop app, the server and the tools. The browser
//! app (wasm32, spec §14 Phase 10 B2) uses only [`stream`], [`trust`] and
//! [`userkeys`].
//!
//! - [`keys`]: key files (secret ones readable only by their owner)
//! - [`trust`]: which root keys a build trusts (development roots, files)
//! - [`userkeys`]: the user keys the user trusted (shared, unofficial
//!   worlds, spec §4.7 *User keys*), the trust dialog's decision
//! - [`cache`]: `<cache>/<id>/<version>/{manifest.json, files}`
//! - [`load`]: `--world PATH | ID[@VERSION]` with verify-on-load
//! - [`fetch`]: download a package into the cache, resumable, verified
//! - [`neighbours`]: installed neighbour packages joined to a world set
//! - [`details`]: what a loaded world is, for people (World menu, studio)
//! - [`discover`]: the worlds that can be ridden here (the World menu)
//! - [`stream`]: a package streamed by chunk over HTTP range requests,
//!   verified chunk by chunk, cached behind a [`stream::ChunkStore`]
//!   (the browser's OPFS, the desktop's [`stream::disk::DiskStore`]),
//!   with the tiles kept resident around the rider
//! - [`catalogue`]: the signed world catalogue of the files site (4.7.1)
//! - [`grids`]: the streamed grid worlds this app knows (ridden now, kept
//!   on this device, listed) – what Host a ride offers (4.7.4)
//! - [`http`]: HTTP(S) with pinned hosts, `If-Range`, back-off and
//!   mirrors (4.7.1, 4.7.4 S-2); [`download`]: whole packages into the
//!   cache with progress, pause, cancel and the disk check (4.7.1 W1)
//! - [`serve`]: a local range server for tests and app runs
//! - [`route_library`]: the signed `routes.json` of the files site, its
//!   routes for the route lists, cached and checked by SHA-256 (2.7)
//! - [`regions`]: region downloads for offline rides (spec 4.7.4 R-2):
//!   an area's chunks of its packages, content-addressed, pause, resume,
//!   cancel, update, delete

#[cfg(not(target_arch = "wasm32"))]
pub mod cache;
pub mod catalogue;
#[cfg(not(target_arch = "wasm32"))]
pub mod details;
#[cfg(not(target_arch = "wasm32"))]
pub mod discover;
#[cfg(not(target_arch = "wasm32"))]
pub mod download;
pub mod farview;
#[cfg(not(target_arch = "wasm32"))]
pub mod fetch;
pub mod globe_blocks;
pub mod grids;
#[cfg(not(target_arch = "wasm32"))]
pub mod home;
#[cfg(not(target_arch = "wasm32"))]
pub mod http;
#[cfg(not(target_arch = "wasm32"))]
pub mod keys;
#[cfg(not(target_arch = "wasm32"))]
pub mod load;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod made_up_site;
// The name index of the streamed worlds for the globe (spec 4.7.5 E4).
pub mod names;
#[cfg(not(target_arch = "wasm32"))]
pub mod neighbours;
// Region downloads for offline rides (spec 4.7.4, R-2).
#[cfg(not(target_arch = "wasm32"))]
pub mod region_http;
pub mod regions;
// The published per-region grids of before (spec 4.7.5): their places are
// on the earth.
pub mod retired;
pub mod retry;
// The route library of the files site (spec 2.7, 4.7.1 *Routes*).
pub mod route_library;
#[cfg(not(target_arch = "wasm32"))]
pub mod serve;
pub mod shown;
pub mod stream;
pub mod trust;
pub mod userkeys;
// The streamed worlds a server offers (World → Change world, spec 3.2.1).
pub mod world_list;

#[cfg(not(target_arch = "wasm32"))]
pub use cache::{CacheEntry, WorldCache};
#[cfg(not(target_arch = "wasm32"))]
pub use fetch::{FileTransport, Transport, UreqTransport, fetch};
#[cfg(not(target_arch = "wasm32"))]
pub use load::{
    LoadError, LoadOptions, LoadedWorld, consent_needed, load_world, load_world_skeleton,
    manifest_path_for,
};
#[cfg(not(target_arch = "wasm32"))]
pub use neighbours::{Neighbourhood, neighbourhood};

/// Seconds since the Unix epoch (0 if the clock is before it).
#[cfg(not(target_arch = "wasm32"))]
pub fn now_unix_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}
