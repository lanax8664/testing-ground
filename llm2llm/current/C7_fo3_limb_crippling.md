# Request C7 — Limb condition and crippled effects

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma.rs`, `fo3_progression.rs` as format models; `newvitas/data/fo3/*.toml` for data models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable: `fo3_limbs.rs`)
Rust module (std only) for FO3 body-part condition: limb list per actor type (humanoid head/torso/arms/legs, robots, creatures), damage-to-limb-condition accumulation, cripple threshold, and the effects of crippled limbs (arm: aim spread/AP, leg: move speed/fall, head: Perception, torso: ...), repair by Doctor's Bag/stimpak/sleeping, and the matching actor values (e.g. PerceptionCondition, EnduranceCondition, LeftAttackCondition... as in the FO3 actor-value table, see fo3_actor_values.rs). Interface: `pub enum Limb{...}`, `pub struct LimbState`, `pub fn apply_limb_damage(...)`, `pub fn is_crippled(...)`, `pub fn effects(...)->Vec<(ActorValue,f32)>`.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_limbs.rs && ./fo3_limbs` passes with no warnings; tests per limb; every GMST/AV EDID named exists in Fallout3.esm.

## Rules
- Rust (std only, no unsafe, no deps) or TOML as stated; no Python. Output only the one deliverable file. Rough-but-sourced beats complete-but-guessed.
- **Source per ID/formula**: give a source for every editor ID, FormID and GMST (Fallout3.esm record, GECK wiki, UESP, xEdit wbDefinitionsFO3.pas) in a comment / `source` field. Earlier helpers guessed editor IDs and were rejected: if you are unsure of an ID or number, mark it `// UNSURE: reason` (or `unsure = true`) instead of inventing it. Partial output with correct sources is preferred over full output with guesses; refusing to fabricate is fine.
- No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
