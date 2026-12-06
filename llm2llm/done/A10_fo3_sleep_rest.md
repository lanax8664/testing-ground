# Request A10 — FO3 sleep / wait / rest rules module (Rust)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic. Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_rest.rs` (Rust, std only): the rules of waiting and sleeping in Fallout 3 as pure functions + constants: time scale (timescale global), wait hours 1..24, sleep options, which GMSTs apply (EDIDs only), HP healing per hour of sleeping/waiting (is there any?), Well Rested bonus (which perk/ENCH/effect, duration, magnitude), sleeping preconditions (owned bed trespass, hostile actors nearby, radiation ignoring), rad accumulation and resistance while waiting, how many game hours pass for fast travel (distance-based formula with the travel speed GMST), and the 'Rad-X vs sleeping' interaction. Interface: `pub struct WaitResult{hours:u32, hp_gain:f32, rads_delta:f32, well_rested:bool}`, `pub fn wait(state:&RestState, hours:u32, sleeping:bool)->WaitResult`, `pub fn fast_travel_hours(distance_units:f32)->f32`.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_rest.rs && ./fo3_rest` passes, no warnings; tests: 1h wait, 8h sleep with and without Well Rested, fast travel over 10000 units. GMST EDIDs exist in Fallout3.esm.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
