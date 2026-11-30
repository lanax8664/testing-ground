#!/usr/bin/env bash
# check.sh — automatic project checks (docu §14). Run from repo root: bash scripts/check.sh [quick]
#   quick = skip the slow full-archive scans (C-03 scan-nifs rerun).
# C-01 game Data/ unchanged (size+mtime of every file vs baseline; first run creates the baseline)
# C-02 fnv-vita builds in release with no warnings
# C-03 every FNV NIF header+block-size check passes (>= 99.9 %) and 0 parse failures for geometry/texture-set/BSX blocks
# C-04 house inventory: 0 parse errors, 0 missing meshes/textures, projected pack <= 80 MiB (CDRAM budget, docu §13)
# C-05 no Python in the project tree (RULE-1)
# C-06 every pointer in INDEX.md resolves (file exists, needle found)
# C-07 nif::scene layouts vs all NIFs · C-08 house vpak valid+deterministic+size · C-09 PC render coverage · C-10 draw calls (TODO allowed)
set -u
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT" || exit 1
DATA="${FNV_DATA:-<steam-library>/Fallout New Vegas/Data}"
MODE="${1:-full}"; mkdir -p logs; LOG="logs/check_$(date +%Y%m%d_%H%M%S).log"
INV="fnv-vita/target/release/fnv-inventory"; FAILS=0
res(){ printf '%-5s %-4s %s\n' "$1" "$2" "$3"; case "$2" in PASS|TODO) ;; *) FAILS=$((FAILS+1)) ;; esac; }
snap(){ find "$DATA" -type f -printf '%s %T@ %p\n' | sort -k3; }
{
echo "check.sh mode=$MODE date=$(date -Is) git=$(git rev-parse --short HEAD 2>/dev/null)"

# C-01
if [ ! -f logs/data_baseline.txt ]; then snap > logs/data_baseline.txt; res C-01 PASS "baseline created ($(wc -l < logs/data_baseline.txt) files)"
elif snap | cmp -s - logs/data_baseline.txt; then res C-01 PASS "Data/ unchanged ($(wc -l < logs/data_baseline.txt) files)"
else res C-01 FAIL "Data/ differs from baseline: $(snap | diff - logs/data_baseline.txt | head -3 | tr '\n' ' ')"; fi
# C-01b (c-037) Fallout 3 Data/ unchanged, same method (owner: never modify the original game files)
FO3_DATA="${FO3_DATA:-<steam-library>/Fallout 3 goty/Data}"
snap3(){ find "$FO3_DATA" -type f -printf '%s %T@ %p\n' | sort -k3; }
if [ ! -d "$FO3_DATA" ]; then res C-01b PASS "no Fallout 3 install (nothing to protect)"
elif [ ! -f logs/data_baseline_fo3.txt ]; then snap3 > logs/data_baseline_fo3.txt; res C-01b PASS "FO3 baseline created ($(wc -l < logs/data_baseline_fo3.txt) files)"
elif snap3 | cmp -s - logs/data_baseline_fo3.txt; then res C-01b PASS "FO3 Data/ unchanged ($(wc -l < logs/data_baseline_fo3.txt) files)"
else res C-01b FAIL "FO3 Data/ differs from baseline: $(snap3 | diff - logs/data_baseline_fo3.txt | head -3 | tr '\n' ' ')"; fi

# C-02
W=$(cd fnv-vita && cargo build --release 2>&1); if echo "$W" | grep -qE '^(warning|error)'; then
  res C-02 FAIL "$(echo "$W" | grep -E '^(warning|error)' | head -3 | tr '\n' ' ')"; else res C-02 PASS "release build clean"; fi

# C-03
if [ "$MODE" != quick ] && [ -x "$INV" ]; then "$INV" --out logs/inventory scan-nifs >/dev/null 2>&1; fi
S=logs/inventory/scan-nifs
if [ -f $S/summary.txt ]; then
  PCT=$(grep -oE '\(([0-9.]+)% ok\)' $S/summary.txt | tr -dc '0-9.')
  BAD=$(awk -F, '$1~/^(NiTriShapeData|NiTriStripsData|BSShaderTextureSet|BSXFlags)$/ {s+=$4} END{print s+0}' $S/blocks.csv)
  if awk -v p="$PCT" 'BEGIN{exit !(p>=99.9)}' && [ "$BAD" = 0 ]; then res C-03 PASS "NIF ok ${PCT}%, key-block parse fails 0"
  else res C-03 FAIL "NIF ok ${PCT}%, key-block parse fails $BAD"; fi
else res C-03 FAIL "no scan-nifs output"; fi

# C-04
[ -x "$INV" ] && "$INV" --out logs/inventory cell >/dev/null 2>&1
H=logs/inventory/GSDocMitchellHouse/summary.txt
if [ -f "$H" ]; then
  PE=$(grep -oE 'parse error count [0-9]+' "$H" | grep -oE '[0-9]+$'); MM=$(grep -oE 'missing meshes [0-9]+' "$H" | grep -oE '[0-9]+$')
  MT=$(grep -oE 'textures unique [0-9]+ +missing [0-9]+' "$H" | grep -oE '[0-9]+$'); PK=$(grep -oE 'projected pack bytes [^0-9]*[0-9]+' "$H" | grep -oE '[0-9]+$')
  if [ "$PE" = 0 ] && [ "$MM" = 0 ] && [ "$MT" = 0 ] && [ "$PK" -le $((80*1024*1024)) ]; then
    res C-04 PASS "house: errors 0, missing 0/0, pack $((PK/1048576)) MiB <= 80"; else res C-04 FAIL "house: errors $PE missing $MM/$MT pack $PK"; fi
else res C-04 FAIL "no house summary"; fi

# C-05
PY=$(find . -path ./ref -prune -o -path ./fnv-vita/target -prune -o -path ./probe/target -prune -o -path ./target-vita-test -prune -o -name '*.py' -print | head -5)
[ -z "$PY" ] && res C-05 PASS "no .py files" || res C-05 FAIL "python found: $PY"


# C-07  nif::scene layouts vs every game NIF (scan-scene). Nodes/shapes/geometry must be exact; properties <= 0.1 % mismatch
BAKE="fnv-vita/target/release/fnv-bake"; SC=logs/bake/scan-scene.csv; mkdir -p logs/bake
if [ "$MODE" != quick ] || [ ! -f $SC ]; then [ -x "$BAKE" ] && "$BAKE" --out logs/bake scan-scene 2>/dev/null | grep ',' > $SC; fi
if [ -s $SC ]; then
  HARD=$(awk -F, '$1~/^(NiNode|BSFadeNode|NiTriShape|NiTriStrips|NiTriShapeData|NiTriStripsData)$/ {s+=$3} END{print s+0}' $SC)
  PROP=$(awk -F, '$1~/Property$/ {n+=$2; m+=$3} END{printf "%d %d", m, n}' $SC)
  if [ "$HARD" = 0 ] && awk -v p="$PROP" 'BEGIN{split(p,a," "); exit !(a[1] <= a[2]*0.001)}'; then res C-07 PASS "scene layouts: node/shape/geom mismatches 0, property mismatches ${PROP% *}/${PROP#* }"
  else res C-07 FAIL "node/shape/geom mismatches $HARD, property ${PROP% *}/${PROP#* }"; fi
else res C-07 FAIL "no scan-scene output"; fi

# C-08  house bake: validates, deterministic (2 bakes same sha256), <= 80 MiB
V=logs/bake/GSDocMitchellHouse.vpak
if [ -x "$BAKE" ] && "$BAKE" --out logs/bake bake >/dev/null 2>&1 && "$BAKE" check $V > logs/bake/check.txt 2>&1; then
  H1=$(sha256sum $V | cut -c1-64); "$BAKE" --out logs/bake/.again bake >/dev/null 2>&1; H2=$(sha256sum logs/bake/.again/GSDocMitchellHouse.vpak | cut -c1-64); rm -rf logs/bake/.again
  SZ=$(stat -c %s $V)
  if [ "$H1" = "$H2" ] && [ "$SZ" -le $((80*1024*1024)) ]; then res C-08 PASS "vpak valid, deterministic, $((SZ/1048576)) MiB"; else res C-08 FAIL "hash same? $([ "$H1" = "$H2" ] && echo y || echo n), size $SZ"; fi
else res C-08 FAIL "bake or check failed (logs/bake/check.txt)"; fi

# C-09  PC software render of the vpak (top-down cutaway) covers >= 30 % of the frame
COV=$("$BAKE" --out logs/bake render $V 2>/dev/null | grep -oE '[0-9.]+$')
if awk -v c="${COV:-0}" 'BEGIN{exit !(c>=30)}' && magick identify -regard-warnings logs/bake/GSDocMitchellHouse_render.png >/dev/null 2>&1; then res C-09 PASS "render coverage ${COV}%, PNG decodes strictly"; else res C-09 FAIL "render coverage ${COV:-none}% or PNG invalid (magick identify)"; fi

# C-10  perf target: draw calls <= 150 (TODO until chunk merging is improved, round 7)
DC=$(grep -oE 'draw_calls: [0-9]+' logs/bake/check.txt | grep -oE '[0-9]+')
[ "${DC:-999}" -le 150 ] && res C-10 PASS "draw calls $DC" || res C-10 TODO "draw calls ${DC:-?} > 150"

# C-11  shared LLM chat read? (TODO = thunder or the owner changed it since mitchell last ran chat_seen.sh mark)
if bash scripts/chat_seen.sh >/dev/null 2>&1; then res C-11 PASS "shared chat: no unread changes"; else res C-11 TODO "shared chat changed: read mitchel-thunder-chat.md, act, then bash scripts/chat_seen.sh mark"; fi

# C-12  collide + cells crates: collide self-test, scenarios, house walk; cells load/unload leak + rollback on real packs, .doors parsing (M-16, M-17)
if (cd fnv-vita && cargo test -q -p collide -p cells >/dev/null 2>&1); then res C-12 PASS "collide + cells tests pass (walk, no GL leaks, rollback)"; else res C-12 FAIL "cargo test -p collide -p cells failed"; fi

# C-06
BROKEN=0
while IFS= read -r rest; do
  while IFS= read -r ptr; do
    ptr="$(echo "$ptr" | sed 's/^ *//;s/ *$//')"; [ -z "$ptr" ] && continue
    path="${ptr%% :: *}"; needle=""; [[ "$ptr" == *" :: "* ]] && needle="${ptr#* :: }"
    if [ ! -e "$path" ]; then echo "  broken: $path"; BROKEN=$((BROKEN+1))
    elif [ -n "$needle" ] && ! grep -qF -- "$needle" "$path"; then echo "  needle not found: $path :: $needle"; BROKEN=$((BROKEN+1)); fi
  done < <(echo "$rest" | sed 's/ · /\n/g')
done < <(grep -E '^- .*→ ' INDEX.md | sed 's/^[^→]*→ //')
[ "$BROKEN" = 0 ] && res C-06 PASS "INDEX.md pointers all resolve" || res C-06 FAIL "$BROKEN broken INDEX pointers"

echo; [ "$FAILS" = 0 ] && echo "RESULT: ALL PASS" || echo "RESULT: $FAILS FAIL"
} 2>&1 | tee "$LOG"
cp "$LOG" logs/check_latest.log
