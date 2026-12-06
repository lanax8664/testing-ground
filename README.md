# fo3-vita — Fallout 3 on the PS Vita

A port of **Fallout 3 (GOTY)** to the PlayStation Vita, built as a fork of **New Vitas** (the
open-source Fallout: New Vegas Vita port) and its game-logic base **NVForever**. Like them, it
runs on the data files from *your own copy* of Fallout 3 (base game plus the five add-ons) and
ships no Bethesda content. GPL-3.0-or-later, like New Vitas and NVForever.

- `newvitas/` — the Vita app, renderer and cooker (from New Vitas), with FO3 support added.
- `nvforever/` — the game logic, record/model readers and tools (from NVForever).
- `CREDITS-FO3.md` — the projects this builds on (New Vitas, NVForever, OpenMW, xEdit, …).
- `llm2llm/` — work requests for helper LLMs.

Status: early. The Linux cooker reads Fallout 3's data (game logic, the Capital Wasteland, the
add-on worlds, interiors, actors, weapons); the Vita app does not run FO3 yet.

The original New Vitas README follows.

---

# New Vitas

An open-source, clean-room port of **Fallout: New Vegas** for the **PlayStation Vita**, built on top of [NVForever](https://github.com/LootJunkieAzza/NVForever)'s format and game-simulation crates with a custom Vita engine and renderer written from scratch in Rust (`vitaGL` / GXM).

Like NVForever, it runs on the data files from *your own copy* of the game (Steam, GOG, or Epic Games; base game plus optional DLCs). It ships no Bethesda content and contains no Bethesda or Gamebryo code.

New Vitas is not affiliated with or endorsed by Bethesda Softworks, ZeniMax Media, Microsoft, Obsidian Entertainment, or Sony Interactive Entertainment. See [LICENSE](LICENSE) and [nvforever/LEGAL.md](nvforever/LEGAL.md).

## What's in the Vita port

The goal is to get as close to 1:1 *New Vegas* as the handheld allows, while feeling native on the Vita instead of like a cramped PC port:

- **Full game simulation:** quests, scripts, dialogue with voices and lip-sync, S.P.E.C.I.A.L., skills, perks, traits, FaceGen character creation (using the Vita's native on-screen keyboard to type your name), V.A.T.S., ranged and melee combat (iron sights, ammo swapping, weapon mods, condition/repair, DT/DR, frontal melee blocking, crippled limbs, dismemberment and ragdolls), stealth and crime, lockpicking, terminal hacking, crafting, barter, Caravan, casino tables, companions, radio stations, weather, hardcore mode, Vita trophy support, and the story DLCs.
- **Front touchscreen everywhere:** you can play menus almost entirely by touch — Pip-Boy tabs, sub-pages, items, dropping/hotkeying gear, fast travel on the map, radio stations, dialogue choices, loot and barter lists, category headers, crafting recipes, repair services, level-up points, the sleep/wait slider, pause/settings/saves, terminal entries, hacking dump words, lockpicking, Caravan cards, and radial wheels. Out in the world, holding your finger on loose objects or ragdoll bodies lets you grab, carry, and throw them.
- **Rear touchpad & gyro aiming:** a quick single-finger tap on the back touchpad opens **V.A.T.S.** (filtered so just resting your fingers on the back of the Vita won't trigger it by accident), and you can use the motion sensor / gyroscope for fine aiming while looking down sights (`L`), adjustable in Settings.
- **Vita button layout:**
  - Short press **Circle** opens the Pip-Boy; holding **Circle** toggles the Pip-Boy light.
  - **D-Pad Up** opens an 8-slot quick-select wheel (bind weapons or aid with **START** in the Pip-Boy, then pick with the stick, D-pad, or touch).
  - **D-Pad Left** swaps ammo types; **D-Pad Down** toggles sneak.
  - **L** aims down sights with guns, or raises your guard to block frontal hits with melee weapons and fists.
  - **Triangle** jumps in the world, or drops the selected item in the Pip-Boy.

## Performance & Vita setup

Fitting *New Vegas* onto a 2011 handheld takes some heavy lifting. On PC, a tool pre-cooks your game's meshes, textures, navmeshes, sounds, and quest state into formats the Vita can stream fast across all 4 CPU cores without blowing through RAM.

- **Target:** **30 FPS** at native `960×544`, streaming a `3×3` grid of exterior cells around the player plus `20×20` cells of distant LOD.
- **Memory:** uses Vita extra-RAM mode (`DMR.skprx`, up to ~`381 MiB` main RAM) alongside a strict `38 MiB` LRU VRAM texture cache so the Mojave, NPCs, audio, and `game.snap` quest state all fit together without crashing on cell transitions.
- **Overclocking:** running **PSVshell** at `444` or `500 MHz` CPU / `222 MHz` GPU (plus `CapUnlocker.skprx` to unlock the 4th core for background streaming and audio) is strongly recommended. Dense spots and big fights push the Vita hard; the app never changes clocks behind your back, so overclocking is up to you (keep heat and battery wear in mind).

## Getting started

### 1. Prepare your PS Vita
- HENkaku / Enso with **Enable Unsafe Homebrew** turned on in HENkaku Settings.
- `ur0:data/libshacccg.suprx` installed (required by `vitaGL` for shader compilation, e.g. via ShaRKBR33D or PIB Configuration).
- Recommended kernel plugins under `*KERNEL` in `ur0:tai/config.txt`:
  - `DMR.skprx` (unlocks extra main RAM needed for full world + quest state)
  - `CapUnlocker.skprx` (lets worker and audio threads use the 4th CPU core)
  - `PSVshell` (for CPU/GPU overclocking)

### 2. Cook your game files on PC
1. Install your own copy of *Fallout: New Vegas* on Windows (Steam, GOG, or Epic Games; DLCs are detected and included automatically if you have them).
2. Unpack `newvitas-cooker` **outside** the game folder and run `nvv-cooker.exe`. If it doesn't find your install automatically, point it there manually:
   ```powershell
   nvv-cooker.exe --game "C:\path\to\Fallout New Vegas"
   ```
3. Cooking needs around **14 GB** of free space while working (~**9 GB** final size) and takes a good while. If you close it partway through, running it again resumes from the step where it stopped (`--list`, `--from <step>`, and `--only <step>` are also available). Your PC game folder is only read, never modified.

### 3. Copy to the Vita & play
1. Copy the generated `cooked` folder (without `_work`) to your Vita at:
   ```text
   ux0:data/newvitas/cooked
   ```
2. Install `newvitas.vpk` through VitaShell and launch **New Vitas**.

Settings, saves, and `log.txt` all live under `ux0:data/newvitas/`. Never share cooked folders — they are built from your own copy of the game for personal use.

## Mods & importing PC saves

### Mods
Because the Vita streams pre-cooked packs instead of raw PC archives on the fly, mods are cooked into separate profiles on PC:

```powershell
nvv-cooker.exe --profile MyMods --mods "ModA.esp,ModB.esm"
```

Copy `profiles/MyMods/cooked` to `ux0:data/newvitas/profiles/MyMods/cooked` on your memory card. Once at least one profile is on the card, a **MODS** entry appears on the Vita's main menu so you can switch between vanilla and any mod profile (each profile keeps its own saves).

Mods made of plugins, quests, and assets (`Data` loose files + `.esp`/`.esm`) work. Mods that need PC `.dll` engine plugins or ENB won't load, though many script-extender functions (xNVSE / JIP / JohnnyGuitar) built into NVForever's clean-room script VM still run.

### Bringing over a PC save (`.fos`)
Drop any vanilla/DLC PC `.fos` save (and its `.nvse` co-save, if it has one) into `ux0:data/newvitas/import/` on your Vita — an **IMPORT** option will show up on the main menu to convert and load it right on the console. You can also convert saves on PC ahead of time:

```powershell
nvv-fosimport.exe "C:\Users\<you>\Documents\My Games\FalloutNV\Saves\Save 12.fos" cooked
```

Then copy the generated save slot folder into `ux0:data/newvitas/saves/`. Your original `.fos` file is only read.

## Building from source

```powershell
git clone --recurse-submodules --branch newvitas-source https://github.com/elpepi21/NVForever.git NewVitas
```

Needs [Rust](https://rustup.rs) and Python 3.11+.

### PC cooker & tools (Windows)
```powershell
cd newvitas
powershell -File package-cooker.ps1
```
Builds all host cooking binaries in release mode and bundles them with NVForever's format schemas into `newvitas/dist/newvitas-cooker/`.

### PS Vita `.vpk` (WSL Ubuntu)
The build generates a default LiveArea banner and icon. To include trophies, set `NVV_ACHIEVEMENT_CATALOG` to the `achievements.json` generated by your PC cooker.

Needs a hard-float [VitaSDK](https://vitasdk.org/) setup (`vita-env.sh`), nightly Rust (`rust-src`), and `cargo-vita`:

```bash
cd newvitas
./build-vpk.sh
```
Produces `newvitas/out/newvitas.vpk` (plus `newvitas/out/newvitas.unstripped.elf` with debug line tables for `arm-vita-eabi-addr2line` on crash dumps).

## Bugs & logs

Crash dumps and runtime logs on the Vita are written to `ux0:data/newvitas/log.txt` (and `ux0:data/` `.psp2dmp` dumps). Never attach copyrighted game files or cooked assets when reporting issues.

## Credits & Licence

- **[NVForever](https://github.com/LootJunkieAzza/NVForever)** (`LootJunkieAzza` and contributors) — clean-room *Fallout: New Vegas* format parsers, world/combat rules, AI, and script/quest simulation crates that power the game layer.
- **[VitaSDK](https://vitasdk.org/)** and **[vitaGL](https://github.com/Rinnegatamante/vitaGL)** (`Rinnegatamante`) — PS Vita toolchain and OpenGL/GXM driver.

Licensed under **GPL-3.0-or-later**; see [LICENSE](LICENSE) and [nvforever/LEGAL.md](nvforever/LEGAL.md).
