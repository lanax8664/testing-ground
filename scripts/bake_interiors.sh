#!/usr/bin/env bash
# bake_interiors.sh — c-280: bake every interior cell listed by `fnv-bake list-interiors` (sequential,
# memory-capped). Skips cells that already have a .vpak unless FORCE=1. FNV_ESM/--data select the game.
#   bash scripts/bake_interiors.sh [fnv|fo3]
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT/fnv-vita"
case "${1:-fnv}" in
  fnv) D="<steam-library>/Fallout New Vegas/Data"; OUT=../logs/bake; ESM=FalloutNV.esm ;;
  fo3) D="<steam-library>/Fallout 3 goty/Data"; OUT=../logs/fo3; ESM=Fallout3.esm; export FNV_MODS=0 ;;
esac
export FNV_ESM=$ESM
LIST=$(mktemp); ./target/release/fnv-bake --data "$D" list-interiors 2>/dev/null > "$LIST"
ok=0; skip=0; fail=0
while read -r cell; do
  if [ -f "$OUT/$cell.vpak" ] && [ "${FORCE:-0}" != 1 ]; then skip=$((skip+1)); continue; fi
  if systemd-run --user --scope -q -p MemoryMax="${MEM:-5G}" -p MemorySwapMax=0 ./target/release/fnv-bake --data "$D" --out "$OUT" bake "$cell" > "$OUT/.interior_last.log" 2>&1; then ok=$((ok+1)); else fail=$((fail+1)); echo "FAIL $cell: $(grep -iE 'error' "$OUT/.interior_last.log" | tail -1 | cut -c1-100)"; fi
done < "$LIST"
rm -f "$LIST"; echo "interiors: baked=$ok skipped=$skip failed=$fail"
