#!/usr/bin/env bash
# mkreq.sh <id> <body.md> <path>... → llm2llm/current/<id>_LINKS_PASTE_GPT.md
# = header rules + body + "start here" links + a compiler-accurate wiring map (c-256) + the full repository index
# (every .rs/.toml at the pin), so helpers never need to ask for a file.
# Run scripts/llm/codemap_index.sh once per round first (builds logs/codemap/index.scip + vita.scip).
set -eu; SP=$(cd "$(dirname "$0")" && pwd); id=$1; body=$2; shift 2
R=~/edits/projects/fo-nv-vita; MIR=$R/../fnv-vita-mirror
# c-291: pin = the last PUSHED mirror commit (helpers can only read what is on GitHub); override with PIN=...
PIN=${PIN:-$(git -C "$MIR" rev-parse @{u})}
RAW="https://raw.githubusercontent.com/lanax8664/testing-ground/$PIN"
out=$R/llm2llm/current/${id}_LINKS_PASTE_GPT.md
CM=$R/fnv-vita/target/release/codemap
# Workspace files are indexed in index.scip (paths relative to fnv-vita/); the Vita app is its own cargo project,
# indexed in vita.scip (paths relative to fnv-vita/apps/vita-house/).
WS=(); APP=()
for p in "$@"; do
  case $p in
    fnv-vita/apps/vita-house/*.rs) APP+=("${p#fnv-vita/apps/vita-house/}");;
    fnv-vita/*.rs) WS+=("${p#fnv-vita/}");;
  esac
done
{ cat $SP/hdr.md; cat "$body"; echo
  echo "## Start here (pinned at \`${PIN:0:7}\`; copy context lines EXACTLY)"
  for p in "$@"; do [ -f "$R/$p" ] || { echo "MISSING FILE $p" >&2; exit 1; }; echo "- \`$p\`: $RAW/$p"; done
  if [ ${#WS[@]} -gt 0 ] || [ ${#APP[@]} -gt 0 ]; then
    echo; echo "## Wiring map (callers, callees, call chain up to an entry point; from the compiler index at this commit)"
    echo "Vita-app paths below are relative to \`fnv-vita/apps/vita-house/\`; all others to \`fnv-vita/\`."
    if [ ${#WS[@]} -gt 0 ] && [ -s $R/logs/codemap/index.scip ]; then
      (cd $R/fnv-vita && $CM focus $R/logs/codemap/index.scip "${WS[@]}" 2>/dev/null) | sed 's/^# Codemap — focus//' || true
    fi
    if [ ${#APP[@]} -gt 0 ] && [ -s $R/logs/codemap/vita.scip ]; then
      (cd $R/fnv-vita && $CM focus $R/logs/codemap/vita.scip "${APP[@]}" 2>/dev/null) | sed 's/^# Codemap — focus//' || true
    fi
  fi
  echo; echo "## Repository index — every source file at this commit (read any of them; do not ask for them)"
  git -C "$MIR" ls-tree -r --name-only "$PIN" | grep -E '\.(rs|toml)$' | while read -r p; do echo "- $RAW/$p"; done
} > "$out"
echo "$out $(wc -c < "$out") bytes"
