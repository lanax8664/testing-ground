//! c-073 game logic shared by the baker (PC tests) and the Vita app: pure Rust, std only, fixed capacity.
pub mod conditions;
pub mod packages; // c-184 (52-A)
pub mod dialogue;
pub mod inventory;
pub mod quests;

pub mod forms;
pub mod vm;
pub mod world;
pub mod expr;
pub mod params;
pub mod host;
pub mod factions;
pub mod qpack;
