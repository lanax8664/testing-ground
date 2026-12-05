#!/usr/bin/env bash
# gate.sh — ordered integration gate. Run from any directory inside the checkout.
# Full logs are retained under logs/gate_<timestamp>_<pid>/; stdout stays summary-only.
export RUST_MIN_STACK=${RUST_MIN_STACK:-33554432} # c-256: GameState-sized test fixtures overflow the 2 MiB default test stack in debug
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT" || exit 1

VITA_DIR="$ROOT/fnv-vita"
APP_DIR="$VITA_DIR/apps/vita-house"
LOG_ROOT="$ROOT/logs"
RUN_DIR="$LOG_ROOT/gate_$(date +%Y%m%d_%H%M%S)_$$"
SUMMARY_FILE="$RUN_DIR/summary.txt"
LAST_FILE="$LOG_ROOT/.gate_last"
mkdir -p "$RUN_DIR" "$LOG_ROOT" || exit 1
: > "$SUMMARY_FILE"

# Cargo resolves a relative CARGO_TARGET_DIR from the fnv-vita workspace cwd.
if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
    case "$CARGO_TARGET_DIR" in
        /*) HOST_TARGET_DIR="$CARGO_TARGET_DIR" ;;
        *)  HOST_TARGET_DIR="$VITA_DIR/$CARGO_TARGET_DIR" ;;
    esac
else
    HOST_TARGET_DIR="$VITA_DIR/target"
fi
BAKE_BIN="$HOST_TARGET_DIR/release/fnv-bake"
CODEMAP_BIN="$HOST_TARGET_DIR/release/codemap"

summary() {
    printf '%s\n' "$1" | tee -a "$SUMMARY_FILE"
}

LAST_LOG=""
LAST_STATUS=0
capture_step() {
    local name="$1"
    shift
    LAST_LOG="$RUN_DIR/$name.log"
    "$@" > "$LAST_LOG" 2>&1
    LAST_STATUS=$?
}

print_first_error_block() {
    local file="$1"
    local line
    line="$(grep -nEi -m1 '^(error(:|\[)|---- .* stdout ----|.*panicked at.*|.*could not compile.*|.*command not found.*|.*no such file.*|.*failed to run.*|.*build failed.*)' "$file" | cut -d: -f1 || true)"
    if [[ -n "$line" ]]; then
        sed -n "${line},$((line + 29))p" "$file"
    elif [[ -s "$file" ]]; then
        sed -n '1,30p' "$file"
    else
        printf '%s\n' '[no command output]'
    fi
}

fail_gate() {
    local message="$1"
    local file="$2"
    local status="${3:-1}"
    [[ "$status" -gt 0 ]] || status=1
    summary "$message"
    printf '%s\n' 'first error block (maximum 30 lines):'
    print_first_error_block "$file"
    summary "gate stopped; full logs: ${RUN_DIR#"$ROOT/"}"
    exit "$status"
}
step_release_tools() {
    (cd "$VITA_DIR" && cargo build --release -p fnv-bake -p codemap)
}

step_build() {
    (cd "$VITA_DIR" && cargo build)
}

step_tests() {
    # These are the six crates linked by vita-house. The PC-only NIF parser is
    # built as part of the host workspace, but is not part of this app test set.
    (cd "$VITA_DIR" && cargo test -p game -p ui -p physics -p vpak -p collide -p cells) || return $?
    # c-269 (I1): PC-side crates too; release profile reuses the fnv-bake/codemap
    # release build from step_release_tools (the debug fnv-bake test build is slow).
    (cd "$VITA_DIR" && cargo test --release -p fnv-bake -p nif -p codemap)
}

step_vita() {
    (cd "$APP_DIR" && cargo vita build vpk --release) && return 0
    # c-264: ELF segment gap too small → grow ELF_GAP_PAD once and retry
    bash "$ROOT/scripts/elf_gap_fix.sh" && (cd "$APP_DIR" && cargo vita build vpk --release)
}


step_questrun() {
    (
        cd "$VITA_DIR" || exit 1
        local -a common=(--out ../logs/bake)
        mkdir -p ../logs/bake || exit 1
        rm -f ../logs/bake/cmdtable.ct1 ../logs/bake/quests.qpk
        if [[ -n "${FNV_DATA:-}" ]]; then
            local data_dir="$FNV_DATA"
            [[ "$data_dir" = /* ]] || data_dir="$ROOT/$data_dir"
            if [[ ! -d "$data_dir" ]]; then
                printf 'error: FNV_DATA is not a directory: %s\n' "$data_dir" >&2
                exit 2
            fi
            common=(--data "$data_dir" --out ../logs/bake)
        fi
        if [[ ! -x "$BAKE_BIN" ]]; then
            printf 'error: fnv-bake binary not found: %s (cargo build should create it)\n' "$BAKE_BIN" >&2
            exit 127
        fi
        "$BAKE_BIN" "${common[@]}" cmdtable || exit $?
        if [[ ! -s ../logs/bake/cmdtable.ct1 ]]; then
            printf 'error: fnv-bake cmdtable did not produce cmdtable.ct1\n' >&2
            exit 1
        fi
        "$BAKE_BIN" "${common[@]}" qpack || exit $?
        if [[ ! -s ../logs/bake/quests.qpk ]]; then
            printf 'error: fnv-bake qpack did not produce quests.qpk\n' >&2
            exit 1
        fi
        # all must really mean all quests; do not inherit a developer's quick-run cap.
        unset FNV_QR_LIMIT
        "$BAKE_BIN" "${common[@]}" questrun all
    )
}

step_menu_prepare() {
    (
        cd "$VITA_DIR" || exit 1
        local -a common=(--out ../logs/bake)
        if [[ -n "${FNV_DATA:-}" ]]; then
            local data_dir="$FNV_DATA"
            [[ "$data_dir" = /* ]] || data_dir="$ROOT/$data_dir"
            if [[ ! -d "$data_dir" ]]; then
                printf 'error: FNV_DATA is not a directory: %s\n' "$data_dir" >&2
                exit 2
            fi
            common=(--data "$data_dir" --out ../logs/bake)
        fi
        if [[ ! -x "$BAKE_BIN" ]]; then
            printf 'error: fnv-bake binary not found: %s (cargo build should create it)\n' "$BAKE_BIN" >&2
            exit 127
        fi
        mkdir -p ../logs/bake/menu-shots ../logs/bake/ui || exit 1
        rm -f ../logs/bake/ui/font_[1-9].vfn # c-257: never delete gmst.gms1 (a fresh gmst-bake yields only ~650 of ~3.7k entries)
        rm -f ../logs/bake/ui/hud_main_menu.vui ../logs/bake/ui/inventory_menu.vui ../logs/bake/ui/dialog_menu.vui ../logs/bake/ui/container_menu.vui ../logs/bake/ui/start_menu.vui

        [[ -s ../logs/bake/gmst.gms1 ]] || "$BAKE_BIN" "${common[@]}" gmst-bake || exit $?
        if [[ ! -s ../logs/bake/gmst.gms1 ]]; then
            printf 'error: gmst-bake did not produce gmst.gms1\n' >&2
            exit 1
        fi
        "$BAKE_BIN" "${common[@]}" font-bake || exit $?
        for slot in {1..9}; do
            if [[ ! -s "../logs/bake/ui/font_${slot}.vfn" ]]; then
                printf 'error: font-bake did not produce ui/font_%s.vfn\n' "$slot" >&2
                exit 1
            fi
        done

        while IFS='|' read -r kind menu_xml; do
            [[ -n "$kind" ]] || continue
            "$BAKE_BIN" "${common[@]}" ui-bake "$menu_xml" || exit $?
            local stem="${menu_xml##*\\}"
            stem="${stem%.*}"
            if [[ ! -s "../logs/bake/ui/${stem}.vui" ]]; then
                printf 'error: ui-bake did not produce ui/%s.vui\n' "$stem" >&2
                exit 1
            fi
        done <<'MENUS'
hud|menus\main\hud_main_menu.xml
inventory|menus\main\inventory_menu.xml
dialog|menus\dialog\dialog_menu.xml
container|menus\container_menu.xml
start|menus\options\start_menu.xml
MENUS
    )
}

step_menu_shot() {
    local kind="$1"
    rm -f "$LOG_ROOT/bake/menu-shots/$kind.png"
    (
        cd "$VITA_DIR" || exit 1
        local -a common=(--out ../logs/bake)
        if [[ -n "${FNV_DATA:-}" ]]; then
            local data_dir="$FNV_DATA"
            [[ "$data_dir" = /* ]] || data_dir="$ROOT/$data_dir"
            if [[ ! -d "$data_dir" ]]; then
                printf 'error: FNV_DATA is not a directory: %s\n' "$data_dir" >&2
                exit 2
            fi
            common=(--data "$data_dir" --out ../logs/bake)
        fi
        "$BAKE_BIN" "${common[@]}" menu-shot "$kind" ../logs/bake/ui "../logs/bake/menu-shots/${kind}.png"
    )
}
step_anim_check() {
    local cell="$1"
    (
        cd "$VITA_DIR" || exit 1
        local remaining=$((REAL_CHECK_DEADLINE - SECONDS))
        if (( remaining <= 0 )); then
            printf 'error: real-data check time budget exhausted before anim-check %s\n' "$cell" >&2
            exit 124
        fi
        timeout --kill-after=1s "$remaining" "$BAKE_BIN" --out ../logs/bake anim-check "$cell"
    )
}
step_frame_cost() {
    local cell="$1"
    local yaw="$2"
    (
        cd "$VITA_DIR" || exit 1
        local spawn_file="../logs/bake/${cell}.spawn"
        local vpak_file="../logs/bake/${cell}.vpak"
        if [[ ! -s "$spawn_file" ]]; then
            printf 'error: spawn sidecar missing: %s\n' "$spawn_file" >&2
            exit 1
        fi
        if [[ ! -s "$vpak_file" ]]; then
            printf 'error: VPAK missing: %s\n' "$vpak_file" >&2
            exit 1
        fi
        local x y z extra
        read -r x y z extra < "$spawn_file" || {
            printf 'error: cannot read spawn sidecar: %s\n' "$spawn_file" >&2
            exit 1
        }
        if [[ -z "$x" || -z "$y" || -z "$z" || -n "${extra:-}" ]]; then
            printf 'error: invalid spawn sidecar (expected exactly three coordinates): %s\n' "$spawn_file" >&2
            exit 1
        fi
        local remaining=$((REAL_CHECK_DEADLINE - SECONDS))
        if (( remaining <= 0 )); then
            printf 'error: real-data check time budget exhausted before frame-cost %s\n' "$cell" >&2
            exit 124
        fi
        # The sidecar stores xyz only; use the requested yaw, neutral pitch, and Vita's 960x544 viewport.
        timeout --kill-after=1s "$remaining" "$BAKE_BIN" --out ../logs/bake --w 960 --h 544 frame-cost "$vpak_file" "$x" "$y" "$z" "$yaw" 0
    )
}
# 0. Refresh release tools before any gate command can use fnv-bake.
capture_step release_tools step_release_tools
if [[ "$LAST_STATUS" -ne 0 ]]; then
    fail_gate "release tools FAILED (exit $LAST_STATUS)" "$LAST_LOG" "$LAST_STATUS"
fi
if [[ ! -x "$BAKE_BIN" || ! -x "$CODEMAP_BIN" ]]; then
    fail_gate "release tools missing: fnv-bake or codemap" "$LAST_LOG" 1
fi
summary 'release tools ok (fnv-bake, codemap)'
# 1. Host workspace build.
capture_step build step_build
if [[ "$LAST_STATUS" -ne 0 ]]; then
    fail_gate "build FAILED (exit $LAST_STATUS)" "$LAST_LOG" "$LAST_STATUS"
fi
summary 'build ok'

# 2. Test the six crates that are dependencies of vita-house, then fnv-bake, nif, codemap.
capture_step tests step_tests
TEST_COUNTS="$(awk '
    /^test result:/ {
        for (i = 1; i <= NF; i++) {
            if ($i == "passed;") passed += $(i - 1)
            if ($i == "failed;") failed += $(i - 1)
        }
    }
    END { printf "%d %d\n", passed, failed }
' "$LAST_LOG")"
read -r TEST_PASSED TEST_FAILED <<< "$TEST_COUNTS"
FIRST_FAILED_TEST="$(grep -m1 -E '^test .* \.\.\. FAILED$' "$LAST_LOG" | sed -E 's/^test (.*) \.\.\. FAILED$/\1/' || true)"
if [[ "$LAST_STATUS" -ne 0 || "$TEST_FAILED" -ne 0 ]]; then
    if [[ "$TEST_FAILED" -gt 0 ]]; then
        [[ -n "$FIRST_FAILED_TEST" ]] || FIRST_FAILED_TEST='see failures block'
        fail_gate "tests $TEST_PASSED ok / $TEST_FAILED FAILED: $FIRST_FAILED_TEST" "$LAST_LOG" "$LAST_STATUS"
    fi
    fail_gate "tests FAILED (cargo exit $LAST_STATUS; no test summary)" "$LAST_LOG" "$LAST_STATUS"
fi
summary "tests $TEST_PASSED ok / 0 FAILED"

# 3. Vita release VPK build (same target as scripts/vita_house.sh).
capture_step vita step_vita
if [[ "$LAST_STATUS" -ne 0 ]]; then
    fail_gate "vita FAILED (exit $LAST_STATUS)" "$LAST_LOG" "$LAST_STATUS"
fi
summary 'vita ok'

# 4. Rebuild CT1 + QPK prerequisites, then execute the complete packed quest run.
capture_step questrun step_questrun
if [[ "$LAST_STATUS" -ne 0 ]]; then
    fail_gate "questrun FAILED (exit $LAST_STATUS)" "$LAST_LOG" "$LAST_STATUS"
fi
QUEST_TOTALS="$(sed -nE 's/.*totals quests=([0-9]+) quests_all_steps_clean=([0-9]+).* clean_percent=([0-9]+([.][0-9]+)?)%.*/\1 \2 \3/p' "$LAST_LOG" | tail -n 1)"
if [[ -z "$QUEST_TOTALS" ]]; then
    fail_gate 'questrun FAILED (totals line missing from output)' "$LAST_LOG" 1
fi
read -r QUESTS QUESTS_CLEAN QUEST_PERCENT <<< "$QUEST_TOTALS"
if [[ ! "$QUESTS" =~ ^[0-9]+$ || ! "$QUESTS_CLEAN" =~ ^[0-9]+$ || "$QUESTS" -eq 0 || ! "$QUEST_PERCENT" =~ ^[0-9]+([.][0-9]+)?$ ]]; then
    fail_gate 'questrun FAILED (invalid totals in output)' "$LAST_LOG" 1
fi
if [[ -s "$LAST_FILE" ]]; then
    read -r OLD_CLEAN OLD_TOTAL < "$LAST_FILE" || true
else
    OLD_CLEAN=""
    OLD_TOTAL=""
fi
if [[ "${OLD_CLEAN:-}" =~ ^[0-9]+$ && "${OLD_TOTAL:-}" =~ ^[0-9]+$ ]]; then
    QUEST_DELTA=$((QUESTS_CLEAN - OLD_CLEAN))
    printf -v DELTA_TEXT '%+d' "$QUEST_DELTA"
    QUEST_DELTA_TEXT="Δ${DELTA_TEXT} vs last"
else
    QUEST_DELTA_TEXT='Δnew baseline'
fi
LAST_TMP="$LOG_ROOT/.gate_last.tmp.$$"
printf '%s %s\n' "$QUESTS_CLEAN" "$QUESTS" > "$LAST_TMP" && mv "$LAST_TMP" "$LAST_FILE"
summary "questrun $QUESTS_CLEAN/$QUESTS ($QUEST_PERCENT %) $QUEST_DELTA_TEXT"

# 5. Bake the five menus + fonts/GMST prerequisites, then render and inspect each PNG.
capture_step menu_prepare step_menu_prepare
if [[ "$LAST_STATUS" -ne 0 ]]; then
    fail_gate "menu-shot preparation FAILED (exit $LAST_STATUS)" "$LAST_LOG" "$LAST_STATUS"
fi
summary 'menu-shot preparation ok'

for kind in hud inventory dialog dialog-topics container start; do
    capture_step "menu_shot_$kind" step_menu_shot "$kind"
    # c-256: a menu that cannot render is a finding, not a broken build: report it and keep going.
    if [[ "$LAST_STATUS" -ne 0 ]]; then
        summary "menu-shot $kind FAILED: $(grep -m1 -E "^error" "$LAST_LOG" | cut -c1-140)"; continue
    fi
    MISSING_TEXTURES="$(sed -nE 's/^menu-shot: ([0-9]+) visible image texture\(s\) not present in the supplied VUI1 bundles.*/\1/p' "$LAST_LOG" | tail -n 1)"
    summary "menu-shot $kind missing textures: ${MISSING_TEXTURES:-0}"
done
anim_check_summary() {
    local cell="$1"
    local log_file="$2"
    awk -v cell="$cell" '
        /^anim-check .*: actors=/ {
            have_totals = 1
            for (i = 1; i <= NF; i++) {
                if ($i ~ /^pass=/) { passes = $i; sub(/^pass=/, "", passes) }
                if ($i ~ /^fail=/) { fails = $i; sub(/^fail=/, "", fails) }
            }
        }
        /verts=/ && /max=/ && /worstBone=/ {
            actor = ""
            for (i = 3; i <= NF && $i !~ /^verts=/; i++) {
                actor = actor (actor == "" ? "" : " ") $i
            }
            actor_max = ""
            bone = ""
            for (i = 1; i <= NF; i++) {
                if ($i ~ /^max=/) { actor_max = $i; sub(/^max=/, "", actor_max) }
                if ($i ~ /^worstBone=/) { bone = $i; sub(/^worstBone=/, "", bone) }
            }
            if (actor_max ~ /^[0-9]+([.][0-9]+)?$/ && (worst_actor == "" || actor_max + 0 > worst_value)) {
                worst_actor = actor
                worst_value = actor_max + 0
                worst_max = actor_max
                worst_bone = bone
            }
        }
        END {
            if (!have_totals) exit 1
            if (passes == "") passes = "?"
            if (fails == "") fails = "?"
            if (worst_actor == "") {
                worst_actor = "<none>"
                worst_max = "n/a"
                worst_bone = "<none>"
            }
            printf "anim-check %s: pass %s / fail %s, worst %s max=%s worst bone %s\n", cell, passes, fails, worst_actor, worst_max, worst_bone
        }
    ' "$log_file"
}
frame_cost_totals() {
    awk '
        /^total:/ {
            for (i = 1; i <= NF; i++) {
                if ($i ~ /^raw_pixels=/) { pixels = $i; sub(/^raw_pixels=/, "", pixels) }
                if ($i ~ /^blended_pixels=/) { blended = $i; sub(/^blended_pixels=/, "", blended) }
            }
        }
        END {
            if (pixels !~ /^[0-9]+$/ || blended !~ /^[0-9]+$/) exit 1
            printf "%s %s\n", pixels, blended
        }
    ' "$1"
}
# 6. These real-data diagnostics are findings, not gate blockers (like menu-shot).
REAL_CHECK_SECONDS="${FNV_REAL_CHECK_SECONDS:-600}"
if [[ ! "$REAL_CHECK_SECONDS" =~ ^[0-9]+$ ]] || (( REAL_CHECK_SECONDS < 1 )); then
    REAL_CHECK_SECONDS=600
fi
REAL_CHECK_DEADLINE=$((SECONDS + REAL_CHECK_SECONDS))
for cell in GSDocMitchellHouse GSProspectorSaloonInterior; do
    capture_step "anim_check_$cell" step_anim_check "$cell"
    if ANIM_SUMMARY="$(anim_check_summary "$cell" "$LAST_LOG")"; then
        if [[ "$LAST_STATUS" -eq 0 ]]; then
            summary "$ANIM_SUMMARY"
        else
            summary "$ANIM_SUMMARY (exit $LAST_STATUS)"
        fi
    else
        ANIM_DETAIL="$(grep -m1 '^error:' "$LAST_LOG" | cut -c1-160 || true)"
        [[ -n "$ANIM_DETAIL" ]] || ANIM_DETAIL='summary line missing'
        summary "anim-check $cell FAILED (exit $LAST_STATUS): $ANIM_DETAIL"
    fi
    for yaw_spec in "0 0" "pi 3.141592653589793"; do
        read -r yaw_label yaw_value <<< "$yaw_spec"
        capture_step "frame_cost_${cell}_${yaw_label}" step_frame_cost "$cell" "$yaw_value"
        FRAME_TOTALS="$(frame_cost_totals "$LAST_LOG" || true)"
        if [[ -n "$FRAME_TOTALS" ]]; then
            read -r PIXELS_DRAWN BLENDED_PIXELS <<< "$FRAME_TOTALS"
            if [[ "$LAST_STATUS" -eq 0 ]]; then
                summary "frame-cost $cell yaw=$yaw_label pixels_drawn=$PIXELS_DRAWN blended_pixels=$BLENDED_PIXELS"
            else
                summary "frame-cost $cell yaw=$yaw_label pixels_drawn=$PIXELS_DRAWN blended_pixels=$BLENDED_PIXELS (exit $LAST_STATUS)"
            fi
        else
            FRAME_DETAIL="$(grep -m1 '^error:' "$LAST_LOG" | cut -c1-160 || true)"
            [[ -n "$FRAME_DETAIL" ]] || FRAME_DETAIL='total metrics missing'
            summary "frame-cost $cell yaw=$yaw_label FAILED (exit $LAST_STATUS): $FRAME_DETAIL"
        fi
    done
done
summary "gate ok; full logs: ${RUN_DIR#"$ROOT/"}"
