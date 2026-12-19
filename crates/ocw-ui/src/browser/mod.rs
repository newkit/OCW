//! The browser apps' shared page glue (spec 14 Phase 10, B6; 14 Phase 4,
//! 4Q): sign-in ([`account`]), the account's workshop ([`workshop`]) and the
//! page's storage ([`storage`]), used by the browser app (`ocw-web`) and
//! the workshop app (`ocw-workshop`) alike – one client, no copies.
//!
//! Natively (the tests) nothing is sent and the storage is a memory map;
//! on wasm32 the page's `fetch()`, `localStorage` and `sessionStorage`.

pub mod account;
// The imported GPX routes (spec 2.7, stage 3).
pub mod gpx_routes;
// The page's first window size and device facts (both apps).
pub mod page;
pub mod refresh_lock;
pub mod return_url;
pub mod storage;
pub mod workshop;

/// The time now (UTC Unix s): the browser's clock on wasm32 (std's
/// panics there).
pub fn unix_now_s() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}
