# Helper requests — FO3 on Vita (fo3 branch)
Send in number order. Answers go to ../answers/<id>_<helper>.<ext>.
01 F1 script function table (JSON)          — open
02 F2 new-game start + vault-exit start (TOML) — open
03 F3 FO3 vs FNV engine differences (MD)    — open
04 F4 item record layouts FO3 overlay (JSON)  — open; FNV layouts decode FO3 items "ok" but WEAP/AMMO/ARMO differ (no mods, DR vs DT)
05 F5 actor/perk record layouts FO3 overlay (JSON) — open; skills differ (Small/Big Guns), PERK DATA/EPFD + CREA NIFT undecoded
06 F6 world/AI/quest layouts FO3 overlay (JSON) — open; the 3 FO3-only gaps (PACK IDLB, REGN RDMD, NAVI NVER) + navmesh check
07 F7 actor value table (Rust .rs + tests)  — open; FNV indices hard-coded in fnv-game, FO3 skills differ
08 F8 progression formulas (Rust .rs + tests) — open; levelup/xp are FNV's (perk every 2 levels, cap, health)
09 F9 damage/crit/VATS formulas (Rust .rs + tests) — open; FNV uses DT, FO3 DR; combat must feel right in the rough release
10 F10 menu codes, menu files, Pip-Boy 3000 tabs (TOML) — open; FNV-only menus must stay shut, FO3 opening uses chargen menus
11 F11 worldspaces + add-on entry points (TOML) — open; worlds.rs/game profile only know the Mojave; GOTY add-ons
