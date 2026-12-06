# Request F2 — Fallout 3 new-game start and "skip to Vault 101 exit" facts (one TOML file)

## Project (context only)
Code (read it freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` is the Vita app + cooker, `nvforever/` the game logic (`nvforever/schemas/` = record and script tables).
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever
engine (Rust). The engine runs the original data (Fallout3.esm), its quests and scripts. We need
the facts the engine must know to start a new game, and a debug start that skips the Vault 101
childhood so we can test the open world early.

## Your task (one deliverable)
Write `fo3_start.toml` with these sections, every value with a `source =` line (URL or file + function):

```toml
[new_game]            # what the original does on "New Game"
start_cell = ""       # editor ID of the first cell the player is placed in
start_marker = ""     # editor ID / form ID of the spawn marker, if known
start_quest = ""      # the quest that runs the opening (editor ID + form ID)
start_quests = []     # every quest flagged "start game enabled" that matters for the opening
chargen_menus = []    # the menus the opening opens, in order (RaceSexMenu, name, SPECIAL book, tag skills…)

[[opening_stage]]     # one per main opening phase, in order: birth, 1st birthday, 10th birthday, G.O.A.T., escape
name = ""
cell = ""             # editor ID
quest = ""; stage = 0 # quest stage that begins this phase

[vault_exit_start]    # a debug start that skips the childhood but leaves the game in the state the original reaches
cell = ""             # outside Vault 101 (editor ID) and marker
quests_completed = [] # quest editor IDs + stages to set
quests_started = []   # e.g. the main quest after the escape, with its stage
player_items = []     # what the player owns on leaving (Pip-Boy, vault suit, 10mm pistol, …) as editor IDs
player_flags = []     # anything else the escape sets (tagged skills done, SPECIAL done, name/face done, …)
```

## Sources (use these, cite them; do not invent)
- UESP Fallout 3 pages for the quests "Baby Steps", "Growing Up Fast", "Future Imperfect", "Escape!" and "Following in His Footsteps".
- The GECK wiki, and the vanilla quest/stage lists in xEdit or FO3Edit documentation.
- How established "skip the vault" / alternate-start mods for Fallout 3 do it (describe what they set; no code copied).

## Rules
- Output only the TOML file. Editor IDs and form IDs only: no dialogue or other game text.
- If something is not documented, leave it empty and add a `# unknown:` comment. Do not guess form IDs.
