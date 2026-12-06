# Request F11 — Fallout 3 worldspaces and add-on entry points (one TOML file)

## Project (context only)
Code (read it freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` is the Vita app + cooker, `nvforever/` the game logic (`nvforever/schemas/` = record and script tables).
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever
engine (Rust), written for Fallout: New Vegas. The Vita app keeps a table of worldspaces (which one is
the main map, which child worlds project onto it, which add-on world has its own map) and a load order.
FO3 GOTY load order: Fallout3.esm, Anchorage.esm, ThePitt.esm, BrokenSteel.esm, PointLookout.esm, Zeta.esm.

- How the app describes worlds today (FNV examples in the tests): https://github.com/lanax8664/testing-ground/blob/fo3-vita/newvitas/crates/nvv-cooked/src/worlds.rs
- Game profile (FO3 main world Wasteland 0000003C): https://github.com/lanax8664/testing-ground/blob/fo3-vita/newvitas/crates/nvv-cooked/src/game_profile.rs

## Your task (one deliverable)
Write `fo3_worlds.toml`:

```toml
[[world]]
plugin = "Fallout3.esm"
edid = "Wasteland"
object_id = "00003C"        # the 6 low hex digits of the FormID inside its own plugin
parent = ""                 # parent worldspace edid (WNAM), "" if none
own_map = true              # has its own Pip-Boy world map, or uses the parent's
kind = "main"               # main | city | addon | test | unused
reached_from = ""           # door/cell/quest that takes the player there (editor IDs)
source = ""

[[addon]]
plugin = "Anchorage.esm"
start_quest = ""            # editor ID + object id of the quest that starts the add-on
unlocked_by = ""            # how it begins (radio signal, quest stage, level), editor IDs only
entry_cell = ""             # editor ID of the first cell/world, and the return point
changes = []                # what it changes in the base game (e.g. Broken Steel: level cap 30, ending continues; editor IDs of the quests)
source = ""
```

List **every** worldspace of the six plugins (Fallout3.esm has many small ones: DC ruins, Megaton/Tenpenny,
Rivet City… plus test worlds — mark those `test`/`unused`).

## Sources (use these, cite them; do not invent)
UESP "Fallout 3:Places" and each add-on's page, the GECK wiki, xEdit/FO3Edit documentation, the Fallout wiki
(fallout.fandom.com) pages that list worldspace editor IDs and form IDs.

## Acceptance (the lead checks)
- Parses as TOML; edid unique per plugin; the lead checks every edid/object_id against the real ESMs
  (`fnvtool` record lookup): a wrong id counts as a failure, so leave unknown ids empty with `# unknown:`.

## Rules
- Output only the TOML file. Editor IDs and form IDs only, no game text (no in-game names or descriptions).
