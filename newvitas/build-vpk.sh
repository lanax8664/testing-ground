#!/usr/bin/env bash
# @VA02 Vita VPK build (Linux-native, no Python)
# Builds newvitas/out/newvitas.vpk (+ unstripped ELF for addr2line). Linux, no Python:
#   bash newvitas/build-vpk.sh            (runs cargo through scripts/capped.sh)
# Needs: VitaSDK (/usr/local/vitasdk), nightly + rust-src, cargo-vita, ImageMagick (only if LiveArea PNGs are missing).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
capped="$here/../scripts/capped.sh"
source "$here/../vita-env.sh"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/newvitas-target}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
cd "$here"
# NVForever's NIF block layouts ship inside the VPK (app0:schemas/nif).
mkdir -p static/schemas/nif
cp "$here/../nvforever/schemas/nif/"*.json static/schemas/nif/
# Default LiveArea images (replaces tools/build_livearea.py): only made when missing; 8-bit palette PNGs as the Vita wants.
sce="static/sce_sys"
mk_png() { # file w h label
    [[ -f "$1" ]] && return 0
    mkdir -p "$(dirname "$1")"
    local args=(-size "${2}x${3}" "xc:#1c1a16")
    [[ -n "$4" ]] && args+=(-fill "#f1bd6e" -gravity center -pointsize $(( $3 / 3 )) -annotate +0+0 "$4")
    magick "${args[@]}" -colors 16 "PNG8:$1" 2>/dev/null || magick -size "${2}x${3}" "xc:#1c1a16" "PNG8:$1"
}
mk_png "$sce/icon0.png" 128 128 "FO3"
mk_png "$sce/livearea/contents/bg.png" 840 500 ""
mk_png "$sce/livearea/contents/startup.png" 280 158 "START"
mk_png "$sce/livearea/contents/mods.png" 260 260 "MODS"
# Trophy pack (tools/build_trophy_pack.py) is optional and not ported: skipped (no Python).
catalog="${NVV_ACHIEVEMENT_CATALOG:-$here/cooked/achievements.json}"
[[ -f "$catalog" ]] && echo "note: trophy pack skipped (python builder not ported)"
# The Vita build links with full LTO by default (needs ~7 GB RAM for the final crate; OOM-killed 12-06 with a cook running).
# Low-RAM / quick test build: NVV_VITA_LTO=thin NVV_VITA_CGU=16 bash newvitas/build-vpk.sh
export CARGO_PROFILE_RELEASE_LTO="${NVV_VITA_LTO:-fat}"
[[ -n "${NVV_VITA_CGU:-}" ]] && export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="$NVV_VITA_CGU"
mkdir -p out
# Keep the unstripped ELF (.debug_line for arm-vita-eabi-addr2line on .psp2dmp crash dumps)
# before `cargo vita build vpk` strips it in place.
bash "$capped" cargo +nightly vita build elf -- --release -p newvitas
cp "$CARGO_TARGET_DIR/armv7-sony-vita-newlibeabihf/release/newvitas.elf" out/newvitas.unstripped.elf
bash "$capped" cargo +nightly vita build vpk -- --release -p newvitas
cp "$CARGO_TARGET_DIR/armv7-sony-vita-newlibeabihf/release/newvitas.vpk" out/newvitas.vpk
ls -lh out/newvitas.vpk out/newvitas.unstripped.elf
