# I1 - FO3 death, game over and respawn rules as Rust

Goal: put the player/NPC death rules (death force, weapon drop, XP-on-death threshold, knockdown, health on death/reload, cell respawn) into Rust with the real GMST values, so our death handling matches the original.

Deliver ONE file named `fo3_death.rs` (Rust 2021, std only, no crates, no Python), checked with `rustc --edition 2021 --test fo3_death.rs`; exact signatures below; a doc comment per function naming the source (GECK wiki GMST pages, UESP "Fallout 3:Death"/"Game Over", Fallout wiki); 3 `#[test]`s. Undecidable part: most normal choice marked `// CHOICE: <why>`. No game text.

```rust
pub struct DeathGmst { pub drop_weapon_chance: i32, pub xp_reward_health_threshold: i32, pub knockdown_threshold: f32, pub force_dmg_min: f32, pub force_dmg_max: f32, pub force_min: f32, pub force_max: f32, pub knockback_force_max: f32, pub projectile_knock_mult_biped: f32 }
/// The values below (Fallout3.esm), as a const fn.
pub const fn fo3() -> DeathGmst
/// Percent chance (0..=100) that an NPC drops its drawn weapon on death.
pub fn drops_weapon(g: &DeathGmst, roll_percent: i32) -> bool
/// Whether the kill still gives XP: victim's health before the killing blow vs the threshold.
pub fn gives_xp(g: &DeathGmst, health_before: i32) -> bool
/// Ragdoll push on death: interpolate force between force_min/force_max by damage between force_dmg_min/force_dmg_max (clamped); say in the doc what the original does.
pub fn death_force(g: &DeathGmst, damage: f32) -> f32
/// Player death: enum DeathResult { GameOverReloadLastSave } (+ any other outcome the docs show, e.g. Pip-Boy-less "No Auto Save" case); return what the original does.
pub fn on_player_death() -> DeathResult
```
Real GMSTs (Fallout3.esm, raw hex little-endian decoded by us): iDeathDropWeaponChance 100 (0x64); iXPDeathRewardHealthThreshold 40 (0x28); fKnockdownCurrentHealthThreshold 50.0 (0x42480000); fDeathForceDamageMin 0.1 (0x3DCCCCCD); fDeathForceDamageMax 40.0 (0x42200000); fDeathForceForceMin 20.0 (0x41A00000); fDeathForceForceMax 60.0 (0x42700000); fKnockbackForceMax 512.0 (0x44000000); fProjectileKnockMultBiped 0.25 (0x3E800000); sNoTalkUnConscious (text, not sent). Related health GMSTs: fAVDHealthLevelMult 10, fAVDHealthEnduranceMult 20, fAVDHealthEnduranceOffset 0, fAVDNPCHealthLevelMult 5, fAVDNPCHealthEnduranceMult 5, iAICombatRestoreHealthPercentage 60, fCombatFleeWaitTime 30.
Not in the ESM (engine/INI; ask the docs, mark UNSURE if not found): cell respawn hours (iHoursToRespawnCell in the INI), container respawn, player death reload delay, essential-NPC knock-out.
Tests template (the second assumes the threshold works as named; adjust it if the docs say otherwise; write the 3rd with a hand-computed death_force value in a comment):
```rust
#[test] fn weapon_always_dropped() { let g = fo3(); assert!(drops_weapon(&g, 99)); }
#[test] fn low_health_kill_gives_no_xp() { let g = fo3(); assert!(!gives_xp(&g, 10)); }
```
