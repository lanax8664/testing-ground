# Request F7 — Fallout 3 actor value table as a small Rust module (one .rs file)

## Project (context only)
Code (read it freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` is the Vita app + cooker, `nvforever/` the game logic (`nvforever/schemas/` = record and script tables).
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever
engine (Rust), written for Fallout: New Vegas. Actor values (S.P.E.C.I.A.L., skills, health, resistances,
limb conditions…) are addressed by index in records, scripts and conditions. FO3 and FNV share most
indices but not all: FNV's **Guns** (41) and **Survival** (44) are FO3's **Small Guns** and **Throwing**
(unused), Big Guns (33) is unused in FNV, and FNV added values at the end (hardcore needs, …).

- FNV's current table (names, indices, style): https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-game/src/actor_values.rs

## Your task (one deliverable)
Write `fo3_actor_values.rs`: pure Rust, std only, no `unsafe`, no dependencies, with this interface:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvKind { Ai, Special, Derived, Skill, Limb, Resistance, Other }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AvInfo {
    pub index: u16,
    pub name: &'static str,          // FO3 script name, e.g. "SmallGuns"
    pub kind: AvKind,
    pub fnv_index: Option<u16>,      // FNV index with the same meaning, None if FNV has none
    pub shown_in_pipboy: bool,       // a skill/stat the FO3 Pip-Boy lists
}

pub const FO3_ACTOR_VALUES: &[AvInfo];            // every FO3 actor value, sorted by index
pub fn by_index(index: u16) -> Option<&'static AvInfo>;
pub fn by_name(name: &str) -> Option<&'static AvInfo>;   // ASCII case-insensitive; accepts spaces ("Small Guns")
pub fn fo3_skills() -> &'static [u16];                    // the 13 skills FO3 shows, in Pip-Boy order
pub fn fnv_to_fo3(fnv_index: u16) -> Option<u16>;         // same meaning, else None
pub fn fo3_to_fnv(fo3_index: u16) -> Option<u16>;
```

Also the FO3 governing S.P.E.C.I.A.L. of each skill: `pub fn governing_special(skill: u16) -> Option<u16>`.

## Sources (use these, cite them in a comment per block; do not invent)
1. GECK wiki "Actor Value Codes" / "Actor Value Indices" (Fallout 3 and New Vegas pages).
2. xEdit `Core/wbDefinitionsFO3.pas` / `wbDefinitionsFNV.pas` actor value enums (`wbActorValueEnum`).
3. UESP "Fallout 3:Skills" for governing attributes and Pip-Boy order.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_actor_values.rs && ./fo3_actor_values` passes, no warnings.
- Tests include at least: Small Guns = 41, Big Guns = 33, Strength = 5, Karma = 23; `by_name("small guns")`;
  `fnv_to_fo3` of FNV Guns (41) = 41 and of an FNV-only value (e.g. hardcore Hunger) = None; table sorted, no
  duplicate index or name; `fo3_skills().len() == 13`.

## Rules
- Output only the .rs file. Mark anything unsure with `// UNSURE: reason`. No game text.
