# general-tips.md — tips for LLMs building games / ports for low-power hardware (PS Vita-class)

Short, field-tested on this project (Fallout: New Vegas → PS Vita). Add a line when you learn something; delete lines that prove wrong.

## Working style (saves the most tokens)
- **Keep one cheap map file** (`INDEX.md`: `name → path :: grep-needle`) and a script that verifies every pointer. Read the map first; never re-read whole docs to find something.
- **Every claim gets a check.** A Bash script (`scripts/check.sh`) runs all automatic checks and prints PASS/FAIL/TODO per ID. Human/device checks are separate "owner gates". Never mark a milestone done without its check.
- **Delegate research and bulk code to helper LLMs with a self-contained spec**: exact existing APIs, exact byte layouts, acceptance tests. Ask for whole files, one answer file per model. Compile all candidates and pick by tests, not by reading.
- **Size requests to one helper window**: one bigger task plus a batch of small ones, so a model that runs out of room still delivers something.
- **Prove the parser on the whole corpus, not one file.** For formats with per-block sizes (NIF 20.2+), assert `bytes consumed == declared size` for every block of every game file. One scan settles layout arguments that hours of "research" can't.
- **A size check only proves what it asserts.** Check which blocks are asserted; "0 mismatches" on types you never parsed means nothing.
- **Write your own specs carefully**: our vertex layout listed a stray pad (20 bytes vs 16) → shards on screen. Sum field sizes in every struct table you hand out.
- **Never touch the user's game install.** Snapshot size+mtime of every file before/after runs; fail the checks on any change.
- Prefer **Rust + Bash** tooling (one language end-to-end PC + device, no interpreter on the toolchain path).

## Debugging rendered output
- Always produce a **PC-side software render PNG** of baked data plus a coverage % metric. Look at it before going to hardware.
- **Blank image:** check camera/projection axis mapping first (screen axis vs centre index mismatch).
- **Spiky shards:** wrong vertex stride or index base.
- **Near-black but shaped:** lighting or texture decode. Sample baked vertex colours straight from the file (`od`), then check the decoder.
- **DXT decode trap:** `(x as u8) * 255 / 31` and `(a + b) as u8 / 3` overflow silently in release builds. Do the maths in u32, cast last.
- Top-down **cutaway** (drop triangles above ~55 % of the height) is the best automatic sanity view of an interior.

## Vita facts measured / confirmed
- ATTRIBUTE2=12 in param.sfo → ~360 MB user RAM total (newlib heap default 128 MiB comes out of it; set `_newlib_heap_size_user` from Rust). CDRAM 112 MB.
- `std::thread` runs on CPU0–2 only. CPU3 needs CoreUnlocker + affinity mask `0x80000`.
- GXM samples DXT1/3/5 natively (UBC1/2/3). Never transcode. vitaGL `glCompressedTexImage2D` passes them through.
- Clock/IO readings depend on the user's clock plugin profile. Always log the clocks next to benchmarks.
- `0x80024302` / `0x80024309` = no free physical page (USER / CDRAM).

## Bethesda/Gamebryo (FO3/FNV) data facts
- NIF 20.2.0.7, user 11, bsver 34. Header + block sizes + string table verified on 14,936 files. NiAVObject: flags u32, properties live in the node property list (not separate refs).
- ESM: REFR `cell` membership comes from group nesting. Skip deleted (0x20) and initially disabled (0x800). Marker bases have EditorIDs containing `Marker`.
- `XRDS` on FNV light refs is **not** a usable radius (negative values seen). Use the LIGH base DATA radius.
- Big savings in Bethesda meshes: tangents ~31 %, normals ~16 %, f32 vertex colours ~15 % of mesh bytes.
- Most textures are already ≤512² (a 512 cap saves ~30 %). Normal maps are ~45 % of texture bytes.

## Vita runtime traps (hardware-verified by the open-thunder project, same PCH-2000)
- **vitaGL `vglInit*` returns GL_FALSE on success** (it means "resolution fell back"). Init once, ignore FALSE. The boot splash only goes away at the first rendered frame.
- Vita threads start **flush-to-zero** (FPSCR FZ+DN). For deterministic or denormal-sensitive maths, clear FPSCR bits 24–25 per thread.
- Main-thread stack is tiny, and exporting `sceUserMainThreadStackSize` from Rust is dropped by the linker. Run the work on `std::thread::Builder::new().stack_size(8 << 20)`.
- vitaGL on PCH-2000: no `GL_OES_depth_texture` (depth-texture shadow maps fail). RGBA + DEPTH16 renderbuffer FBOs work. DXT/PVRTC/ETC1, VAOs and half-float are advertised. Pools after init: RAM 171 MB, VRAM 85 MB.
- Installing a VPK over the same title id does update it.

## PC-first development for a Vita target (open-thunder's experience, 2026-11-28)
- **Run the exact Vita GL path on the desktop every day**: GLES 2.0 / GLSL ES 1.00 (Mesa `libGLESv2`), not desktop GL. Then shader dialect never surprises you on the device. Before using any GL call, grep `vitaGL.h` for it (`glDetachShader` is missing → black screen, no crash dialog).
- **The GPU cost profile is different, not just slower**: per-pixel lighting that's free on a PC GPU halved the SGX frame rate. Default GPU clock 111 MHz ≈ 30 fps, 222 MHz ≈ 60. Prefer per-vertex (or baked) lighting and measure each effect on the device.
- **CPU ratio ≠ clock ratio**: budget each hot call by measuring it on the Vita.
- **Audio**: the output queue must exceed the longest frame (160 ms worked, 60 ms stuttered at 23 fps). Mixing at 48 kHz cost 5.4 ms/frame; 24 kHz on `SCE_AUDIO_OUT_PORT_TYPE_BGM` (MAIN is 48 kHz only) fixed it.
- **Pacing**: vitaGL's own vsync settled at 50 fps for them; calling `sceDisplayWaitVblankStart` yourself gave 60.
- **f32 min/max/clamp become NEON `vmin`/`vmax`** (denormals flushed regardless of FPSCR). For bit-exact x86 ↔ Vita simulation build with `-C target-feature=-neon` in RUSTFLAGS (cargo-vita ignores config rustflags).
- Not a problem for them: unaligned loads, `std::time` resolution, `std::fs` on `ux0:`. But read packs sequentially into one buffer (random 4 KB reads ≈ 5 ms each).
- **Cadence that worked**: every change on the PC (tests, golden hashes, a muted desktop run); the device once per batch (1–3 builds per session), each build writing a report file at exit; on-device determinism tests only when sim code or codegen flags change.
- **Vita advantages**: fixed hardware makes numbers repeat run to run (good for A/B tests); vblank-locked pacing is steadier than desktop compositors; installing over the same title id updates in seconds.

## File-format traps we hit in our own tools
- Minimal PNG writer: the chunk CRC must run over type+data with one init (0xFFFFFFFF) and one final XOR. Finalising after the type and continuing gives files that lenient viewers open but feh/GNOME reject. Verify with `magick identify -regard-warnings`.
- Rust + vitaGL linking: declare GL externs yourself if you like, but add `use vitagl_sys as _;`. Without it the crate isn't linked and its build script never adds libvitaGL/vitashark/mathneon/stubs ("unused dependency" + undefined GL symbols). There is no `-lmath` on VitaSDK.
- The VitaSDK libvitaGL.a from 2026-11-16 does **not** export `vglUseVram`. Check with `arm-vita-eabi-nm libvitaGL.a | grep ' T vgl'` before relying on API docs.
- **Present a frame before any other GL work.** vitaGL keeps a splash thread drawing until the first `vglSwapBuffers`. Uploading textures during the splash crashed us at random (v1 ran, v2 crashed on the same data). Clear + swap twice right after init.
- **Drawing from client-side arrays is a trap**: vitaGL copies them every frame (10 MB/frame → 12 fps). Upload static geometry once into VBO/IBO.
- Crash dumps without Python: `gzip -dc` the `.psp2dmp` → ELF core; `readelf -n` lists THREAD_INFO/THREAD_REG_INFO; `od -t x4` gives r0–r15. Keep an unstripped ELF per build (cargo-vita `strip_symbols = false`) and check whether the PC lies in text or data (data = bad function pointer).
- **Vita analog sticks read as centred until you call `sceCtrlSetSamplingMode(SCE_CTRL_MODE_ANALOG)`** (=1, `SceCtrl_stub`). Buttons work without it, which hides the bug. We shipped 6 builds without working sticks.
- **Measure per-call cost on the device, not the PC.** Our collision move was 0.26 ms on the PC but ~20 ms on the Vita (80×, far more than the clock ratio): an O(n²) `Vec::contains` dedupe plus re-gathering candidates every pass. Fixes: sort+dedup, gather candidates once per move, precomputed triangle AABBs to reject before exact tests, and an XY-only grid reach → 262 → 10 µs on the PC.
