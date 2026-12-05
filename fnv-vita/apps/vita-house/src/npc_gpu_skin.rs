//! GPU skinning data + shader: the pure code lives in `nif::gpu_skin` (c-269,
//! host-tested by the gate); this module re-exports it for the app.
pub use nif::gpu_skin::*;
