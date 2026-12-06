# Helper requests — FO3 on Vita (fo3 branch)
Send in number order. Answers go to ../answers/<id>_<helper>.<ext>.
01 F1 script function table - ANSWERED, REJECTED: shared opcodes all off by one (0x1000 vs FNV 0x1001), fnv_opcode_same wrongly true, 237 of ~476 names; redo = F12 (queue/)
02 F2 new-game start + vault-exit start (TOML) — open
03 F3 FO3 vs FNV differences - ANSWERED, adopted as notes (action list in STATE.md); a few wiki-based claims doubtful
04 F4 item record layouts FO3 overlay (JSON)  — open; FNV layouts decode FO3 items "ok" but WEAP/AMMO/ARMO differ (no mods, DR vs DT)
05 F5 actor/perk record layouts FO3 overlay (JSON) — open; skills differ (Small/Big Guns), PERK DATA/EPFD + CREA NIFT undecoded
06 F6 world/AI/quest layouts FO3 overlay (JSON) — open; the 3 FO3-only gaps (PACK IDLB, REGN RDMD, NAVI NVER) + navmesh check
07 F7 actor value table (Rust .rs + tests)  — open; FNV indices hard-coded in fnv-game, FO3 skills differ
08 F8 progression formulas - ANSWERED, ADOPTED: nvv-game/src/fo3_progression.rs, 8 tests pass
09 F9 damage/crit/VATS formulas (Rust .rs + tests) — open; FNV uses DT, FO3 DR; combat must feel right in the rough release
10 F10 menu codes, menu files, Pip-Boy 3000 tabs (TOML) — open; FNV-only menus must stay shut, FO3 opening uses chargen menus
11 F11 worldspaces + add-on entry points (TOML) — open; worlds.rs/game profile only know the Mojave; GOTY add-ons
F12 script function table redo (queue/) - follow-up to rejected F1
07 F7 actor values - ANSWERED, ADOPTED: nvv-game/src/fo3_actor_values.rs, 6 tests pass (skills/attrs/indices match GECK)
09 F9 combat formulas - ANSWERED, ADOPTED: nvv-game/src/fo3_combat.rs, 9 tests pass (DR cap 85 ok)
10 F10 menus/Pip-Boy - ANSWERED, ADOPTED: newvitas/data/fo3/menus.toml (parses; many menu files empty, fine)
11 F11 worlds/add-ons - PARTIAL, ADOPTED newvitas/data/fo3/worlds.toml (parses; 16/29 IDs verified vs cooked, 13 empty, 14 cooked worlds missing); follow-up queue/A1
A1 worlds redo (TOML) - follow-up to F11; fill 13 empty worldspace FormIDs, add 14 missing cooked worlds (now 13_)
A2 opening quests CG00-CG04 + MQ01 stage/flow table (TOML) - rough release needs the vault intro to run from QUST data
A3 karma module (Rust + tests) - karma tiers, deltas, GMSTs; dialogue/perk conditions depend on it
A4 perk table with entry points (TOML) - level-up perks must work generically from PERK records
A5 radio stations table (TOML) - GNR/Enclave rotation logic for the radio interpreter
A6 Pip-Boy 3000 page layout spec (TOML) - UI build; complements F10 menu codes
A7 HUD element list vs FNV (TOML) - switch off FNV-only HUD parts, build FO3 HUD
A8 workbench/schematics/repair-merge recipes (TOML) - custom weapons + Repair formula
A9 bobbleheads + skill books effects (TOML) - 20 bobbleheads, 13 skill book series
A10 sleep/wait/rest rules (Rust + tests) - wait/sleep/Well Rested/fast-travel time
B1 companions (Dogmeat/followers) + Broken Steel level cap (TOML) - queued (current is full at 11)
F4 item layouts: ADOPTED (nvforever/schemas/fo3/objects.json): INGR DATA/ENIT fixed (2 unknown->0), no regressions; rest coverage-neutral (unverifiable)
F5 actor layouts: PARTLY (schemas/fo3/actors.json): AVIF.ANAM, CREA.NIFT, PERK DATA/EPFD, VTYP.DNAM fixed (-901 unknown); CLAS.ATTR (+53 trailing) and FACT.DATA (+35 error) dropped -> B2
F6 world/AI layouts: PARTLY (schemas/fo3/world.json): NAVM/NAVI NVER (-7199), PACK IDLB, REGN RDMD fixed; common CTDA dropped (+2422 errors) -> B2
Coverage Fallout3.esm with fnv+fo3 composed: 97.66 % -> 97.97 % (unknown 61553 -> 53448, 0 trailing, 0 error). fo3 files are deltas: loader rejects duplicates, compose per-subrecord (see LOG)

## Next run (queue)
B3 VATS flow/UI params (TOML) - AP costs, body parts, GMSTs, camera
B4 dialogue menu mechanics (TOML) - speech % display, check tags, INFO flags
B5 loading screens + LSCR conditions (TOML)
B6 map markers + fast-travel discovery rules (TOML)
B7 lockpicking + hacking (Rust + tests)
B8 crime/ownership/stealing (Rust + tests)
B9 creature types + AI combat styles (TOML)
B10 chems/rads/addiction/explosives (Rust + tests)
C2 DLC entry: ADOPTED w/ UNVERIFIED (data/fo3/dlc_entry.toml): 40/40 EDIDs verify, WRLD/markers empty, stages unchecked -> re-asked as E6
A3 karma: ADOPTED (nvv-game/src/fo3_karma.rs; 12 tests, tiers +-250/+-750 ok; GMST EDIDs not grepped in ESM)
A10 rest: ADOPTED with fixes (fo3_rest.rs; Well Rested needs >=6 h sleep, lasts 8 h; EDIDs unverified); fo3_ tests 45 pass
F12 script functions: PARTLY (nvforever/schemas/script/fo3_functions.json; opcodes now right, 221/223 shared match FNV; only 254 entries, 222 in_fnv null) -> queue/C1
A1 worlds: ADOPTED (data/fo3/worlds.toml): 42/42 IDs verify vs WRLD records (38 given + 4 empties filled from ESM); parses
A2 opening quests: WEAK, not adopted: 7/7 IDs ok but all stage actions empty, tables incomplete -> queue/C4
A4 perks: REJECTED: 126/216 IDs exist, only 4/108 editor_id+form_id pairs match (names guessed) -> queue/C3 with the real PERK list
A5 radio: ADOPTED (data/fo3/radio.toml): 70/70 EDIDs verify
A6 pipboy layout: ADOPTED (data/fo3/pipboy_layout.toml): no ESM IDs; pixel rects are estimates (stated by helper)
A7 HUD: ADOPTED (data/fo3/hud.toml): no ESM IDs; coordinates are estimates
A8 workbench: ADOPTED (data/fo3/workbench.toml): 42/43 verify (8/8 id+edid pairs); NV perk ID marked UNVERIFIED
A9 bobbleheads: ADOPTED (data/fo3/bobbleheads.toml): 130 IDs, 127 verify + BookSkillGuns fixed to BookSkillSmallGuns; 2 alternates marked UNVERIFIED
E4 FACT/CTDA: CLOSED, empty delta correct (FO3 coverage: 0 errors, FACT/CTDA not in work queue)
E5 encounters: ADOPTED (data/fo3/encounters.toml): 18/18 EDID+FormID verified (6 LVLC + 12 ECZN); list contents/placement unverified (unsure); replaces D2 placeholder
E6 DLC entry: ADOPTED (data/fo3/dlc_entry.toml): 9/9 quest+world EDIDs verified, stage 10 exists for 3 DLCs; Pitt/BrokenSteel stage blank; replaces placeholder
E7 sneak: ADOPTED as fo3_sneak::gmst (3 tests, real 15 GMSTs; sneak_attack_mult 2 vs crit 4 is CHOICE); old API kept
C5 Megaton: late answer ALTERNATIVE, WEAK (invented stages 1,2,3,20; ~25% verified); D9 has own answer, judged elsewhere
C6 GNR: late answer ALTERNATIVE, WEAK (MQ02 form ID wrong, stages invented; ~50%); D10 has own answer, judged elsewhere
C7 limbs: late answer ADOPTED (fo3_limbs.rs, 13 tests ok); E1 withdrawn: answered by late C7 answer
C8 condition/repair: no answer -> re-asked as E2
C9 barter: late answer = ALTERNATIVE (not adopted by this judge): GMSTs ok vs ESM, 2 tests fail from f32 rounding (fix: f64 consts); E3 re-ask stays for the other judge
C3 perks redo: late answer 115/115 IDs ok but level/ranks all 0, superseded by D7
C4 opening quests redo: late answer too thin, superseded by D8
D7 perks: ADOPTED D7_r2 (data/fo3/perks.toml): 115/115 IDs verified, level/ranks 98/106 right before ESM patch, 1 empty effect (r1: 95/106, 14 empty)
D8 opening quests: ADOPTED r1+r2 merged (data/fo3/opening_quests.txt): stage lists match ESM; 31/170 stages with meaning; C4 answered by late D8
D9 Megaton: ADOPTED (data/fo3/megaton.txt): EDID/FormID/stage IDs 100% ok; meanings only MS11 50 ESM-confirmed, rest UNVERIFIED walkthrough guesses
D10 GNR: ADOPTED (data/fo3/gnr_flags.txt): all IDs ok incl MQ02 0x14E88; MQ02 10-50 meanings match ESM; judge added MS03 100-250 from ESM; effects column thin
E1 limbs: answered by late C7 answer (withdrawn)
E2 condition: ADOPTED (fo3_condition.rs; 1 test fixed; GMST list replaced by 5 ESM-verified names; armor DR + vendor repair cost still placeholders)
E3 barter: ADOPTED (nvv-game fo3_barter.rs; 7 tests; GMST names ok, fItemConditionValueExp not in ESM = UNSURE; exact signatures)
C10 sneak: ADOPTED w/ fixes (nvv-game fo3_sneak.rs; 6 tests; 5 of 8 GMSTs invented, real ones now documented) -> re-asked as E7
D1 levlists: ADOPTED (nvv-game fo3_levels.rs; 10 tests; iLevItemLevelDifferenceMax not in ESM, UNSURE)
D2 encounters: WEAK, adopted as placeholder (data/fo3/encounters.toml): only 2 EDIDs verify, rest empty -> re-asked as E5
B7 lock/hack: ADOPTED (nvv-game/src/fo3_lockhack.rs; 11 tests; lock 0/25/50/75/100, 4 hack attempts ok; fixed const-fn compile error; GMSTs hardcoded in exe, not in ESM)
B8 crime: ADOPTED (fo3_crime.rs; 10 tests; crime GMST names (iCrimeGold*) not in ESM, unverified, gold values UNSURE)
B10 chems: ADOPTED (fo3_chems.rs; 7 tests; rad tiers 200/400/600/800 ok; fixed EDID FragGrenadeExplosion->FragExplosion; Med-X/MedX naming unchecked)
B1 companions: ADOPTED (data/fo3/companions.toml): 48 EDIDs/34 hex IDs verify; iXPBase unverified (marked)
B2 CLAS/FACT/CTDA: REJECTED again: CLAS no change, FACT +35 errors (real DATA is 4 or 1 byte), CTDA +2422 errors -> re-asked as E4
B3 vats: ADOPTED (data/fo3/vats.toml): parses; 7 invented fVATS* GMST names marked UNVERIFIED
B4 dialogue rules: ADOPTED (data/fo3/dialogue.toml): parses; 15 non-existent GMST names marked UNVERIFIED, rest is documented structure
B5 loading screens: ADOPTED (data/fo3/loadscreens.toml): helper had no IDs (0 verified); lead appended 171 real LSCR records (150+6+15) from the ESMs; GMST names unverified
B6 map rules: ADOPTED (data/fo3/map_rules.toml): parses; 2 invented iMapMarker* GMSTs marked UNVERIFIED
B9 creatures/AI: ADOPTED (data/fo3/creatures_ai.toml): 15 EDIDs + 4 hex IDs verify; 6 invented GMSTs marked UNVERIFIED
C1 script function table - answered by the lead from the exe (fnvtool exe commands: 568 functions 0x1000-0x1237, 252 console cmds; 433 shared with FNV all same opcode, 135 FO3-only)
E8 FO3-only functions: ADOPTED, merged into fo3_functions.json: 117/117 names+opcodes match; 63 got returns+note, 54 left empty (helper had nothing)

## Run E9–F9
E9 opening stages CG00-CG02 meanings (fo3_opening_a.txt) - ANSWERED, ADOPTED: stages match data; 44 meanings (unverified, wiki-sourced)
E10 opening stages CG03/CG04/MQ01 meanings (fo3_opening_b.txt) - ANSWERED, ADOPTED: stages match data; 47 meanings (unverified); opening_quests.txt now 122/170
F1 armor DR by condition + vendor repair price (Rust fo3_armor_repair.rs) - ANSWERED, ADOPTED: GMSTs match ESM; fo3_condition.rs placeholders now delegate (DR 0.2..1.0, repair fee); curve UNSURE
F2 MQ03-MQ05 stage meanings (fo3_mq03_05.txt) - queued (MQ02 is in D10)
F3 speech challenge chance on real GMSTs (Rust fo3_speech.rs) - ANSWERED, ADOPTED: GMSTs match ESM; chance formula + failure penalty UNSURE (dialogue.toml names still to replace)
F4 AI package types + flags (fo3_ai_packages.txt) - queued
F5 V.A.T.S. hit chance/AP on real GMSTs (Rust fo3_vats.rs) - ANSWERED, ADOPTED: GMSTs/AP costs match ESM; hit_chance approximate UNSURE (95 cap, no GMST); fo3_combat fake names re-documented/pointed at fo3_vats::HIT_CAP
F6 radiation rates + sickness tiers (Rust fo3_radiation.rs) - ANSWERED, ADOPTED: GMSTs + SPEL IDs match ESM; decay/avoid not applied (UNSURE)
F7 Pip-Boy world map coordinates (Rust fo3_worldmap.rs) - ANSWERED, ADOPTED with fix: map rect must be inclusive of NW+SE cells (51x51) or the template test fails; WRLD MNAM/ONAM verified; ONAM composition UNSURE
F8 creature/NPC combat style CSTY rules (Rust fo3_combat_style.rs) - ANSWERED, ADOPTED: all 14 CSTY IDs exist; arbitration approximate UNSURE; fire_min/CSAD unused
F9 Broken Steel quests BS1-BS3 + level cap 30 changes (fo3_broken_steel.txt) - ANSWERED, ADOPTED: 23 stages + 9 change rows (unverified) -> broken_steel.txt; stage 10 BS1 etc. wiki-only
F4 AI package types: PARTLY adopted -> newvitas/data/fo3/ai_packages.txt (13/16 types with type numbers matching xEdit's order, flags with sources; missing Flee Not Combat, Use Item At, Use Weapon)

## Run F10–G10 (queued, in llm2llm/queue/)
F10 MS11/MS12 stage meanings (fo3_ms11_ms12.txt) - ANSWERED, ADOPTED: 19/19 stage numbers match ESM; meanings partly UNVERIFIED -> ms11_ms12.txt (supersedes megaton.txt MS11 40/60)
G1 GNR news flags per quest (fo3_gnr_news.txt) - ANSWERED, ADOPTED weak: 55 rows, vars match, only ~3 set-by stages (MQ02Clear row is a template copy); meanings generic UNVERIFIED -> gnr_news.txt
G2 The Pitt + Broken Steel start stages (fo3_dlc_start.txt) - queued
G3 meanings of 54 undocumented FO3-only script functions (fo3_functions54.txt) - ANSWERED, ADOPTED: 54/54 names+opcodes match; 40 with meaning (UESP/GECK), 14 unknown; merged returns+note into fo3_functions.json
G4 encounter zones ECZN + LVLC lists (fo3_encounters.txt) - ANSWERED, ADOPTED: 129 ECZN + 10 LVLC, all FormID/min/flags/LVLC ids match request+ESM; regions EDID-derived UNVERIFIED -> encounters_zones.txt; XEZN cell placement still missing
G5 MQ06-MQ08 stage meanings (fo3_mq06_08.txt) - ANSWERED, ADOPTED: stage lists match ESM; next-stage column guessed, UNVERIFIED -> mq06_08.txt
G6 MQ09-MQ12 stage meanings (fo3_mq09_11.txt) - ANSWERED, ADOPTED: MQ09/MQ11 stage lists match ESM; MQ10/MQ12 cut content, thin; UNVERIFIED -> mq09_12.txt
G7 side quests MS06/MS08/MS13 + HD02 gating (fo3_side_gating.txt) - ANSWERED, ADOPTED with warnings: stage lists match ESM; MS13 15/25/35/45 and HD02 100 gate wrong/doubtful; gates UNVERIFIED -> side_gating.txt
G8 follower hire/fire variables and calls (fo3_followers.txt) - ANSWERED, ADOPTED weak: 25 vars match, meanings tautological; real set/clear points missing -> followers.txt
G9 Pip-Boy radio station enable/disable + Enclave Radio switch (fo3_radio_switch.txt) - ANSWERED, ADOPTED weak: 19 stations, mostly boilerplate, truncated URLs; enable conditions missing -> radio_switch.txt
G10 karma hit squads Regulators/Talon (Rust fo3_hit_squads.rs) - ANSWERED, ADOPTED: fo3_hit_squads.rs, 3 tests pass (karma <=-250/>=250, level>=6, perk, dist<=4000, DoOnce)

## Run H1–I1 (queued, in llm2llm/queue/)
H1 AI package gaps: Flee Not Combat / Use Item At / Use Weapon fields+flags (fo3_ai_package_gaps.txt) - queued
H2 Operation Anchorage stages OA1-OA4+Fin (fo3_anchorage_stages.txt) - queued
H3 The Pitt stages Quest01-03 (fo3_pitt_stages.txt) - queued
H4 Point Lookout main quest stages MQ01-MQ05b (fo3_lookout_stages.txt) - queued
H5 Mothership Zeta stages MZ1-MZ3 (fo3_zeta_stages.txt) - queued
H6 side quests MS04/MS03/MS17/MS10 stages (fo3_side_stages.txt) - queued
H7 BPTD per-limb hit chance/damage/cripple on real BPND data (Rust fo3_bptd.rs) - queued
H8 unique weapons: base weapon + effect for 52 WeapUnique* (fo3_unique_weapons.txt) - queued
H9 skill books + Comprehension entry point (Rust fo3_skill_books.rs) - queued
H10 AddAchievement ids to meaning (fo3_achievements.txt) - queued
I1 death/knockdown/XP-on-death GMSTs + respawn rules (Rust fo3_death.rs) - queued; workbench (recipes) and fast travel already in workbench.toml / map_rules.toml, skipped
