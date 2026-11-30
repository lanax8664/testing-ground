# RELEASE_STRIP — everything that must be removed, replaced or credited before any release or public share

Owner decision (2026-11-28): for testing we may use any asset the owner can obtain for personal use (game files, mods),
**marked here as non-release**, so nothing is missed if the project is ever released. Same convention as open-thunder
(`~/edits/projects/open-thunder/docs/RELEASE_STRIP.md`). **Rule:** every time something third-party, non-shippable or
"testing only" enters the project (on disk or in git), add a row here in the same change. Before a release (or any
public share of the repo or a build), walk the list top to bottom.
Status: `local` = only on this machine (git-ignored) · `IN GIT` = committed (needs removal / history rewrite) ·
`ships` = may ship with the credit shown.

## 1. Must be removed (not ours, not licensed for release)
| What | Where | Status | Why | Replace with |
|---|---|---|---|---|
| Everything baked from Bethesda's game data (FNV / FO3: meshes, textures, records, LOD) | `logs/bake/*.vpak`, `*.vcol`, `*.doors`, `*.spawn`, `*.fog`, `*.glb`, `*_render.png`; the VPKs in `dist/`, `vpk/` | local | Bethesda / ZeniMax IP; the project ships tools only, each user bakes from their own install | — (users bake their own) |
| Screenshots of game content | `archive-of-development/`, `logs/screens/` | local | show game assets | — |
| Owner's mod assets used for testing | `mods-test/<mod>/` (one folder per mod, Data layout; read by fnv-bake on top of the game) | local | third-party mods, personal use only; add a row per mod: name, URL, author | own or permission-granted assets |
| Helper-LLM answers quoting game data / file names | `llm2llm/round*/answers/` | IN GIT | mostly technical text; review before a public share | redact if needed |

## 2. May ship, with credit
| What | Licence | Used for | Credit |
|---|---|---|---|
| meshoptimizer (via the `meshopt` crate), PC baker only | MIT | LOD simplification in `fnv-bake` | "meshoptimizer by Arseny Kapoulkine (MIT)" |
| nv-rs crates (`esm`, `bsa`) under `ref/nv-rs` | check its LICENSE before release | ESM / BSA reading | per its licence |

## 3. Testing-only code paths (fine to ship, but off by default)
| What | Where | Note |
|---|---|---|
| CRUSH experiment (`FNV_CRUSH`) | `fnv-vita/tools/fnv-bake/src/bake.rs` | measurement only |
| Swap list entries | `fnv-vita/tools/fnv-bake/swaps.txt` | refer to vanilla model paths only; review choices before release |
