//! The camera's right-stick feel (spec 3.2.6 C1): the pure maths of the
//! stick's shaping, the rate ramp, the orbit step, the spring back and the
//! eased reset. It lives in [`ocw_render::camera_stick`], next to the
//! camera that runs it every frame (as `motion::camera` re-exports
//! `ocw_render::camera_smooth`); the client, the shared UI and the
//! renderer use the one module.

pub use ocw_render::camera_stick::*;
