#!/usr/bin/env bash
# waker_tick.sh — c-357: the lead's 30-min self-waker counter (owner rule 12-06).
# Each wake: increments llm2llm/.waker_count and prints CONTINUE, or MAINTENANCE on every 6th wake (= 3 h):
# then recheck/fix INDEX.md + scripts/check.sh, repo QoL for the lead + helpers, update handoff.md §6, log a c-entry.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; F="$ROOT/llm2llm/.waker_count"
n=$(( $(cat "$F" 2>/dev/null || echo 0) + 1 )); echo "$n" > "$F"
if (( n % 6 == 0 )); then echo "MAINTENANCE wake $n"; else echo "CONTINUE wake $n ($(( 6 - n % 6 )) to maintenance)"; fi
