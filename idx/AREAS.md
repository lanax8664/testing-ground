# Index — areas (@IX01)
Every topic, crate, file or key function has a permanent code `@AA00` (area + number; `@AA00.n` = a
point inside it). Codes are never reused or renumbered. Look one up: `scripts/idx.sh find @CK03`.
Full list: `idx/INDEX.md` (generated). Wiring: `idx/WIRE.md` (generated). Registry: `idx/codes.tsv`.

| Area | Scope |
|---|---|
| IX | index, docs, process, rules |
| GP | game profile: FO3 vs FNV switches |
| CK | cooker: PC tools that turn game data into Vita data |
| VA | Vita app: boot, main loop, frame, input |
| RN | rendering, meshes, cooked cells |
| ES | records, schemas, archives, virtual file system, snapshots |
| FM | file formats: NIF, DDS, SpeedTree, fonts, zlib |
| GM | game rules, world, simulation |
| SC | scripts (bytecode, functions) |
| AC | actors, AI packages, navmesh, ragdolls |
| CB | combat, VATS |
| PH | physics, collision |
| DL | dialogue, voice, audio, music |
| UI | menus, HUD |
| SV | saves |
| TL | PC tools (fnvtool, verify, util, install) |
| PC | NVForever's PC engine/launcher/co-op: reference only, not built for the Vita |
| HR | helper requests |

Mark code with one comment line: `// @CK03 title` at the top of a file or above a function. Optional
wiring: `// @CK03 uses @GP01 @ES02`. Upstream files we do not edit are registered by path only.
