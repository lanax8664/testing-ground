#!/usr/bin/env bash
# @VA03 Vita3K install + run + log capture
# Installs the VPK into Vita3K's ux0 (unzip into ux0/app/<TITLEID>) and runs it with a timeout; logs -> /tmp/vita3k-run/.
#   bash scripts/vita3k-run.sh [vpk] [seconds]     (defaults: newvitas/out/newvitas.vpk, 60)
# Env: V3K_INPUT=<autoinput file>, V3K_RECORD=1 (record the pad, no time limit), V3K_FRONTEND=sdl|qt (sdl), V3K_LOGLEVEL=0..6 (2), V3K_NOINSTALL=1 to just run.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
vpk="${1:-$root/newvitas/out/newvitas.vpk}"; secs="${2:-60}"
emu="$HOME/tools/vita3k/Vita3K-x86_64.AppImage"
pref="$(sed -n 's/^pref-path: *//p' "$HOME/.config/Vita3K/config.yml")"; pref="${pref:-$HOME/.local/share/Vita3K/Vita3K}"
tid="$(sed -n 's/^title_id *= *"\(.*\)"/\1/p' "$root/newvitas/Cargo.toml" | head -1)"
out=/tmp/vita3k-run; mkdir -p "$out"
if [[ -z "${V3K_NOINSTALL:-}" ]]; then
    [[ -f "$vpk" ]] || { echo "no VPK: $vpk"; exit 1; }
    rm -rf "$pref/ux0/app/$tid"; mkdir -p "$pref/ux0/app/$tid"
    unzip -qo "$vpk" -d "$pref/ux0/app/$tid"
    echo "installed $tid -> $pref/ux0/app/$tid"
fi
applog="$pref/ux0/data/fo3-vita/log.txt"
# V3K_INPUT=<file>: copied to the card as ux0:data/fo3-vita/autoinput.txt for this run (@VA04), removed after.
autoin="$pref/ux0/data/fo3-vita/autoinput.txt"; rm -f "$autoin"
if [[ -n "${V3K_INPUT:-}" ]]; then cp -f "$V3K_INPUT" "$autoin"; echo "autoinput: $V3K_INPUT"; fi
# V3K_RECORD=1 (@VA06): record the pad (ux0:data/fo3-vita/record-input.txt flag), no time limit (close
# the emulator when done); the recording is copied to scripts/autoinput/recorded_<date>.txt.
recflag="$pref/ux0/data/fo3-vita/record-input.txt"; recout="$pref/ux0/data/fo3-vita/autoinput-recorded.txt"; rm -f "$recflag"
if [[ -n "${V3K_RECORD:-}" ]]; then echo on > "$recflag"; rm -f "$recout"; echo "recording input: close the emulator when done"; fi
[[ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]] || echo "warning: no display"
set +e
# V3K_SHOTS="20 40 60": grim screenshots (seconds after start) -> $out/shot_<s>.png
# V3K_FULLSCREEN=1: fullscreen, so screenshots show only the game (they are whole-desktop grabs otherwise; local only).
for s in ${V3K_SHOTS:-}; do (sleep "$s"; grim "$out/shot_$s.png" 2>/dev/null) & done
if [[ -n "${V3K_RECORD:-}" ]]; then tlimit=(); else tlimit=(timeout -k 5 "$secs"); fi
"${tlimit[@]}" "$emu" -w ${V3K_FULLSCREEN:+-F} --frontend "${V3K_FRONTEND:-sdl}" -l "${V3K_LOGLEVEL:-2}" -r "$tid" > "$out/vita3k.out" 2>&1
rc=$?; set -e
rm -f "$autoin"
if [[ -n "${V3K_RECORD:-}" ]]; then
    rm -f "$recflag"
    if [[ -f "$recout" ]]; then dst="$root/scripts/autoinput/recorded_$(date +%Y%m%d_%H%M).txt"; cp -f "$recout" "$dst"; echo "recording: $dst ($(grep -vc '^#' "$dst") inputs)"; else echo "recording: none written"; fi
fi
echo "vita3k exit=$rc (124 = timeout, app still running)"
cp -f "$HOME/.cache/AppImage-Cache/Vita3K/vita3k.log" "$out/vita3k.log" 2>/dev/null || true
cp -f "$applog" "$out/app-log.txt" 2>/dev/null || echo "no app log at $applog"
echo "--- emulator (errors/last lines): $out/vita3k.out"; grep -iE 'error|critical|unimpl|abort|crash' "$out/vita3k.out" | sort | uniq -c | sort -rn | head -15; tail -5 "$out/vita3k.out"
echo "--- app log: $out/app-log.txt"; tail -25 "$out/app-log.txt" 2>/dev/null
