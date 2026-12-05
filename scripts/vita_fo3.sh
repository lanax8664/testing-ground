#!/usr/bin/env bash
# vita_fo3.sh — c-278: build the Fallout 3 demo VPK from the same engine (owner: "FO3 sneak peek").
# Copies apps/vita-house → apps/fo3-house (untracked build copy), rewrites only identity/config:
# title id FO3HOUSE1, data folder ux0:data/fo3house, start cell MegatonPlayerHouse; builds dist/fo3house.vpk.
# Data: bake with FNV_ESM=Fallout3.esm --data "<FO3 Data>" --out logs/fo3 (see context c-278), copy logs/fo3 → ux0:data/fo3house.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT"
SRC=fnv-vita/apps/vita-house; DST=fnv-vita/apps/fo3-house
mkdir -p "$DST"
rsync -a --delete --exclude target "$SRC/" "$DST/"
sed -i 's/^title_id = "FNVHOUSE1"/title_id = "FO3HOUSE1"/; s/^title_name = "FNV House"/title_name = "FO3 Demo"/; s/^name = "vita-house"/name = "fo3-house"/' "$DST/Cargo.toml"
grep -rl 'ux0:data/fnvhouse' "$DST/src" | xargs sed -i 's#ux0:data/fnvhouse#ux0:data/fo3house#g'
sed -i 's/^pub(crate) const CELL_CYCLE: \[&str; 4\] = \[.*\];/pub(crate) const CELL_CYCLE: [\&str; 4] = ["MegatonPlayerHouse", "MegatonPlayerHouse", "MegatonPlayerHouse", "MegatonPlayerHouse"];/' "$DST/src/cell_loading.rs"
grep -q '"MegatonPlayerHouse"' "$DST/src/cell_loading.rs" || { echo "start cell rewrite failed"; exit 1; }
(cd "$DST" && cargo vita build vpk --release 2>&1 | grep -E '^error|Building vpk' | cut -c1-120)
cp "$DST/target/armv7-sony-vita-newlibeabihf/release/fo3-house.vpk" dist/fo3house.vpk && ls -la dist/fo3house.vpk
