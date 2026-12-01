#!/usr/bin/env bash
# publish_src.sh — copy OUR source + docs (never game data) into the public mirror next to the project. (c-173)
#   bash scripts/publish_src.sh            # sync ../fnv-vita-mirror and list the files (no push)
#   bash scripts/publish_src.sh push "msg" # sync, commit, push (only after the owner approved the remote)
# Excluded on purpose: game files and anything derived from them (baked packs, voice, dialogue tables, extracted XML,
# GMST tables), logs/, dist/, mods-test/, dropin/, ref/, llm2llm/ (helper pastes), chat histories, build targets.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
M="${MIRROR:-$ROOT/../fnv-vita-mirror}"
mkdir -p "$M"
rsync -a --delete --delete-excluded \
  --filter 'P .git/' \
  --exclude 'target/' --exclude '*.vpak' --exclude '*.vpk' --exclude '*.pcm' --exclude '*.dialogue' \
  --exclude '*.bsa' --exclude '*.esm' --exclude '*.esp' --exclude '*.nif' --exclude '*.kf' --exclude '*.dds' --exclude '*.tsv' \
  --exclude 'fnv-vita/tools/fnv-bake/data/' \
  --include 'fnv-vita/' --include 'fnv-vita/Cargo.toml' --include 'fnv-vita/Cargo.lock' \
  --include 'fnv-vita/crates/***' --include 'fnv-vita/tools/***' --include 'fnv-vita/apps/***' \
  --include 'scripts/***' --include 'llm2llm/' --include 'llm2llm/shared/***' \
  --include 'CLAUDE.md' --include 'WORKFLOW.md' --include 'INDEX.md' --include 'README.md' --include 'handoff.md' --include 'docu-fo-nv-vita.md' \
  --include 'context-fo-nv-vita.md' --include 'fo3-notes.md' --include 'general-tips.md' --include 'RELEASE_STRIP.md' \
  --exclude '*' \
  "$ROOT/" "$M/"

# Scrub local details in the MIRROR copy only (home path, LAN address, data drive / Steam library path).
scrub() {
  sed -i \
    -e 's|/home/lana|~|g' \
    -e 's|192\.168\.[0-9]\{1,3\}\.[0-9]\{1,3\}|<vita-ip>|g' \
    -e 's|/mnt/internal-dsk/SteamLibrary/steamapps/common|<steam-library>|g' \
    -e 's|/mnt/internal-dsk|<data-drive>|g' \
    "$1"
}
while IFS= read -r f; do
  case "$f" in */scripts/publish_src.sh) continue ;; esac
  scrub "$f"
done < <(grep -rlE '/home/lana|192\.168\.[0-9]|/mnt/internal-dsk' --exclude-dir=.git --include='*.md' --include='*.sh' --include='*.txt' "$M" 2>/dev/null || true)
# c-184: source files are NOT scrubbed (a scrubbed code line made helper hunks mismatch our real files)

cd "$M"
[ -d .git ] || git init -q -b main
if [ "${1:-}" = push ]; then
  git add -A
  git commit -qm "${2:-sync}" || echo "nothing to commit"
  # c-185: GitHub is the main remote (helpers reach raw.githubusercontent.com; many cannot resolve gitlab.com)
  git push -u github main
  git push origin main 2>/dev/null || echo "note: GitLab push failed (optional mirror)"
else
  git add -A -n | sed "s/^add '//; s/'\$//" | sort
fi
