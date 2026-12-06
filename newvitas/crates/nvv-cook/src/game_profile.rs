//! @GP01 game profile (cook side)
//! fo3 branch: which game a cook is for. The profile itself lives in `nvv-cooked` (@GP02),
//! shared with the app; this module re-exports it for the cook tools.

pub use nvv_cooked::game_profile::*;
