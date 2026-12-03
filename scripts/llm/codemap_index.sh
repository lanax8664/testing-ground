#!/usr/bin/env bash
# codemap_index.sh: rebuild the SCIP index + CODEMAP.md once per round, before mkreq.sh (c-256). ~30 s.
set -eu; R=~/edits/projects/fo-nv-vita; mkdir -p $R/logs/codemap
cd $R/fnv-vita && cargo build --release -q -p codemap
rust-analyzer scip . --output $R/logs/codemap/index.scip > $R/logs/codemap/scip.log 2>&1
./target/release/codemap repo $R/logs/codemap/index.scip > $R/CODEMAP.md
echo "index $(du -h $R/logs/codemap/index.scip | cut -f1), CODEMAP.md $(wc -l < $R/CODEMAP.md) lines"
