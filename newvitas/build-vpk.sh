#!/usr/bin/env bash
# Builds out/newvitas.vpk. Run inside WSL (Ubuntu):
#   bash ./newvitas/build-vpk.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/../vita-env.sh"
# Build on the Linux filesystem: much faster than /mnt/c.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/newvitas-target}"
cd "$here"
# NVForever's NIF block layouts ship inside the VPK (app0:schemas/nif).
mkdir -p static/schemas/nif
cp "$here/../nvforever/schemas/nif/"*.json static/schemas/nif/
python3 tools/build_livearea.py static
catalog="${NVV_ACHIEVEMENT_CATALOG:-$here/cooked/achievements.json}"
if [[ -f "$catalog" ]]; then
    python3 tools/build_trophy_pack.py "$catalog" static/sce_sys/trophy/NVTS00001_00/TROPHY.TRP
fi
# The Vita build alone links with full LTO (the PC tools keep the quick thin one).
export CARGO_PROFILE_RELEASE_LTO=fat
mkdir -p out
# Preserve unstripped ELF (.debug_line for arm-vita-eabi-addr2line on .psp2dmp crash dumps)
# before `cargo vita build vpk` strips it in place.
cargo +nightly vita build elf -- --release -p newvitas
cp "$CARGO_TARGET_DIR/armv7-sony-vita-newlibeabihf/release/newvitas.elf" out/newvitas.unstripped.elf
cargo +nightly vita build vpk -- --release -p newvitas
cp "$CARGO_TARGET_DIR/armv7-sony-vita-newlibeabihf/release/newvitas.vpk" out/newvitas.vpk
ls -lh out/newvitas.vpk out/newvitas.unstripped.elf
