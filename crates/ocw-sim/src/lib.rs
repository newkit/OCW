//! Bicycle physics, rider state and session logic (spec §5).
//!
//! The same code runs in three places (spec §6.1):
//! - on the **server** (remote or in-process local server) for all riders, as the authority,
//! - on the **client** for its own rider only, as a prediction ([`Predictor`]),
//! - on the client to smooth other riders between snapshots ([`SnapshotBuffer`]).
//!
//! No engine, OS or network dependencies; must build for `wasm32-unknown-unknown`.

pub mod air;
pub mod avoid;
pub mod build;
pub mod bunch;
pub mod collide;
pub mod damage;
pub mod drafting;
pub mod estimate;
pub mod event;
pub mod freeride;
pub mod god;
pub mod interpolation;
pub mod leaves;
pub mod offroad;
pub mod physics;
pub mod playback;
pub mod prediction;
pub mod ride;
pub mod road_feel;
pub mod session;
pub mod smoothing;
pub mod traffic;
pub mod trainer;
pub mod ufo;
pub mod weather;
pub mod wild;
pub mod workout;

pub use build::{Build, PartTable, PhysicsMode};
pub use event::{Event, EventKind, EventSpec, GhostTrace, Phase as EventPhase, Standing};
pub use freeride::TurnChoice;
pub use interpolation::SnapshotBuffer;
pub use physics::{Environment, RiderState, Steering};
pub use prediction::Predictor;
pub use session::{
    BikeApplied, FreeRideStart, GodLeave, GodRider, LateTurn, PathChange, RefuseReason, RiderInput,
    RiderSnapshot, Session, TurnRefusal,
};
pub use trainer::{ErgController, ErgSettings, SimController, SimSettings, SimTarget};
