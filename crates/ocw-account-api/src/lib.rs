//! The account API of Open Cycling World (spec 14 Phase 4, 4O): what the
//! accounts backend and the apps say to each other about an account's
//! workshop – its bikes, parts and kit, the hearts balance and its ledger –
//! and about rides that earn hearts.
//!
//! - [`workshop`]: the garage document (the same shape as the desktop's
//!   local garage, so the workshop shows either), the ledger, the actions
//!   (`POST /workshop/purchase`, `/sell`, `/garage`) and their answers,
//! - [`rides`]: the signed credit of a game server whose key the
//!   project's root key certified (Q19 (a), `POST /rides/credit`), the
//!   ride summary the app uploads for any other ride (`POST /rides/summary`)
//!   and the answer,
//! - [`plausibility`]: the checks of spec 6.4 a summary must pass before
//!   its hearts are credited (power curve, spikes, cadence, constant power,
//!   heart rate, device trust),
//! - [`portrait`]: the rider's portrait – the look hash, the worker's
//!   jobs and uploads, `GET /account/portrait` (spec 9.2.1),
//! - [`offline`]: the apps' side of Q20 (a) – the garage last synced for
//!   read-only riding offline and the queue of ride summaries uploaded once
//!   the backend answers.
//!
//! Pure and wasm-safe: no clock, no I/O; callers pass the time.

pub mod offline;
pub mod once;
pub mod plausibility;
// The rider's portrait (spec 9.2.1 P1 – P4).
pub mod portrait;
// The rider profile (moved from ocw_client::riders, spec 9.2.1 P2 / P3).
pub mod profile;
pub mod rider;
pub mod rides;
pub mod wall;
pub mod workshop;

/// Hearts every account starts with (4O, Q21 (a): everybody starts fresh,
/// nothing imported; 1,000 ♥ since the user's "give him 1000 hearts as a
/// start", 2026-12-01 – before 5,000 ♥). Accounts that had fewer get a
/// one-time top-up to this ([`TOP_UP_REFERENCE`]).
pub const START_HEARTS: i64 = ocw_core::hearts::START_HEARTS as i64;

/// The ledger reference of the one-time top-up to [`START_HEARTS`] of the
/// accounts that existed before 2026-12-01 with fewer hearts (reason
/// `grant`; migration `0009_start_hearts.sql`, at most one per account).
pub const TOP_UP_REFERENCE: &str = "start-top-up-1000";
