#!/usr/bin/env bash
# @IX07 memory/core cap for heavy jobs
# c-380 (owner 2026-12-06, after a full-system OOM freeze): run any heavy job (cargo build, bakes, cooks)
# so at least 1.5 GiB RAM + the desktop's own use and one CPU core stay free for userspace.
#   bash scripts/capped.sh <command...>
# Cap = MemTotal − 1.5 GiB − 1.5 GiB desktop reserve; no swap (zram thrashing froze the laptop);
# CPUs 1..N-1 (core 0 free); low priority; cargo gets CARGO_BUILD_JOBS = N-2 unless already set.
set -euo pipefail
total_mb=$(awk '/MemTotal/ {print int($2/1024)}' /proc/meminfo)
cap_mb=$(( total_mb - 3072 ))
n=$(nproc)
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-$(( n > 8 ? 4 : 2 ))}
exec systemd-run --user --scope --quiet \
  -p MemoryMax=${cap_mb}M -p MemorySwapMax=0 \
  taskset -c 1-$(( n - 1 )) nice -n 10 "$@"
