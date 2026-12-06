# Request F10 — Fallout 3 menu codes, menu files and Pip-Boy 3000 tabs vs New Vegas (one TOML file)

## Project (context only)
Code (read it freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` is the Vita app + cooker, `nvforever/` the game logic (`nvforever/schemas/` = record and script tables).
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever
engine (Rust), written for Fallout: New Vegas. The engine runs the game's menu XML files and answers
the script condition `MenuMode <code>`. FNV added menus (Caravan, casino games, companion wheel, weapon
mods, recipes, traits, hardcore) that FO3 does not have; FO3's codes and files may differ for the rest.

- FNV menu codes used by the engine: https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-game/src/game.rs (module `menus`, near line 1120),
  plus constants in `companion_wheel.rs`, `crafting.rs`, `caravan.rs`, `repair.rs`, `blackjack.rs`, `slots.rs`,
  `roulette.rs` in https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-game/src/

## Your task (one deliverable)
Write `fo3_menus.toml`:

```toml
[[menu]]
code = 1027                 # MenuMode code in Fallout 3
name = "LevelUpMenu"        # engine menu name
file = "menus/levelup_menu.xml"   # path inside FO3's archives, "" if none
opened_by = ["AdvancePCLevel"]    # script functions / events that open it
fnv_code = 1027             # same menu in FNV, or -1 if FO3-only
status = "same"             # same | changed | fo3_only
note = ""
source = ""

[[fnv_only]]                # FNV menus FO3 lacks (the engine must never open them for FO3)
code = 1083
name = "CaravanMenu"
source = ""

[pipboy]                    # the FO3 Pip-Boy 3000: tabs and sub-tabs in order, with their menu
tabs = [ { name = "STATS", menu = 1003, sub = ["Status", "S.P.E.C.I.A.L.", "Skills", "Perks", "General"] }, … ]
# per sub-tab: what it lists (e.g. Status → CND/RAD/EFF), what FNV has instead (Reputation, Challenges, …)

[hud]                       # FO3 HUD elements vs FNV (compass, HP, AP, ammo, karma pop-ups, no hardcore bars)
```

Cover every FO3 `MenuMode` code (1001–10xx) including the opening's menus (RaceSexMenu, SPECIAL book,
tag skills, name), terminals, lockpick, hacking, barter, container, repair, sleep/wait, loading, V.A.T.S.,
book, quantity, message boxes, map, level up, tutorial.

## Sources (use these, cite them; do not invent)
GECK wiki "MenuMode" (Fallout 3 and New Vegas lists), GECK wiki function pages (`ShowRaceMenu`, `ShowSPECIALBookMenu`,
`ShowTagSkillMenu`/equivalents, `ShowNameMenu`), UESP "Fallout 3:Pip-Boy 3000", FO3 UI mod documentation
(DarNified UI F3, MTUI) for menu file names.

## Acceptance (the lead checks)
- Parses as TOML; no two `[[menu]]` with the same code; every FNV code listed in the linked Rust files appears
  either in `[[menu]]` (as fnv_code) or in `[[fnv_only]]`.

## Rules
- Output only the TOML file. Menu/file/function names only, no game text. Unknown: empty + `# unknown:` comment.
