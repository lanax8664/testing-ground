//! c-073 game logic shared by the baker (PC tests) and the Vita app: pure Rust, std only, fixed capacity.
pub mod actor_base; // c-276: ABT1 actor base data for conditions
pub mod anm; // ANM1 borrowed sidecar reader (no allocation)
pub mod actor_values;
pub mod combat_damage;
pub mod conditions;
pub mod packages; // c-184 (52-A)
pub mod dialogue;
pub mod dialogue_timer;
pub mod containers;
pub mod inventory;
pub mod quests;
pub mod forms;
pub mod vm;
pub mod world;
pub mod expr;
pub mod params;
pub mod host;
pub mod factions;
pub mod reputation;
pub mod qpack;
pub mod operands; // c-190 (53-B2)
pub mod items; // c-191 (54-B)
pub mod nav; // c-192 (54-C)
pub mod clock; // c-206 (57-A2b)
pub mod save;
pub mod info_run; // c-294
pub mod object_scripts; // c-296
pub mod triggers; // c-296
pub mod terminals; // c-308 L2
pub mod barter; // c-311 L11
pub mod leveling;
pub mod fast_travel; // c-318 M5
pub mod combat_ai; // c-322 round N
pub mod game_time; // c-322 round N
pub mod process_level; // c-342 T3 part 1
pub mod far_process; // c-342 T3 part 2
pub mod sky_colors; // c-340 S10 (provisional blend; exact FillColorBlend = S10b)
pub mod respawn; // c-322 round N
pub mod weapon_fire; // c-322 round N
pub mod move_anim; // c-357 A1 movement anim group selection (NVForever locomotion approach; exe parity unverified)
pub mod target_select; // c-357 C1 actor-to-actor hostility + target selection
