#!/usr/bin/env bash
# @IX09 next helper request id
# Prints the next free helper-request id (A1..A10, B1..B10, ... Z10) across llm2llm/current,
# queue and done; files start with the id (`B3_topic.md`). After Z10 the cycle restarts at A1:
# archive the finished cycle in llm2llm/cycleN/ first. Usage: scripts/next-id.sh [count]
set -euo pipefail
cd "$(dirname "$0")/.."
n=${1:-1}
max=$(ls llm2llm/current llm2llm/queue llm2llm/done 2>/dev/null | grep -oE '^[A-Z]([1-9]|10)_' | tr -d _ \
  | awk '{l=index("ABCDEFGHIJKLMNOPQRSTUVWXYZ",substr($0,1,1)); v=(l-1)*10+substr($0,2); if (v>m) m=v} END {print m+0}')
for ((i = 1; i <= n; i++)); do
  v=$((max + i))
  ((v > 260)) && { echo "cycle full: archive llm2llm/* into llm2llm/cycleN/ and restart at A1" >&2; exit 1; }
  l=$(( (v - 1) / 10 )); ABC=ABCDEFGHIJKLMNOPQRSTUVWXYZ
  echo "${ABC:l:1}$(( (v - 1) % 10 + 1 ))"
done
