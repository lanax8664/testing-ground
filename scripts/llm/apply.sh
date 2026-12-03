#!/usr/bin/env bash
# apply.sh <answer> [--dry]: create new files (/dev/null diffs and "New file" rust blocks), then apply hunks via hunkapply
set -u; R=~/edits/projects/fo-nv-vita; S=$(dirname "$0"); a="$1"; dry="${2:-}"
cd "$R"
if grep -q '^```diff' "$a"; then perl "$S/add_headers.pl" "$a" > /tmp/fnv_hdr_$$.md; a=/tmp/fnv_hdr_$$.md; fi # c-247
tmp=/tmp/fnv_apply_$$.md
if grep -q '^```diff' "$a"; then grep -v '^\*\*\* End Patch' "$a" > $tmp; else { echo '```diff'; sed -n '/^diff --git\|^--- /,$p' "$a" | grep -v '^\*\*\* End Patch'; echo '```'; } > $tmp; fi
if [ -z "$dry" ]; then
  perl $S/newfiles.pl "$a" fnv-vita 2>/dev/null
  perl $S/extract_new.pl "$a" fnv-vita 2>/dev/null
  perl $S/headed_files.pl "$a" fnv-vita
fi
fnv-vita/target/release/hunkapply ${dry:+--dry-run} . $tmp 2>&1 | grep -E "FAILED|applied" | grep -v "file not found" | cut -c1-170
# c-255: second pass for answers whose unchanged context lines carry one extra leading space (round 76 A1);
# already-applied hunks simply fail to match again, so this pass only adds hunks that now match.
if [ -z "$dry" ]; then
  perl -ne 'if(/^```diff/){$in=1;print;next} if($in && /^```/){$in=0} if($in && /^  /){s/^ //} print' $tmp > $tmp.sp
  n=$(fnv-vita/target/release/hunkapply . $tmp.sp 2>&1 | grep -cE "^ok")
  [ "$n" -gt 0 ] && echo "extra-space pass: $n more hunk(s) applied"
fi
# c-255: a markdown fence that ended up inside a source file (round 76 A6: "}\`\`\`")
grep -rln --include=*.rs -E '^\s*`{3}|[;})]`{3}\s*$' fnv-vita/crates fnv-vita/apps fnv-vita/tools 2>/dev/null | while read -r f; do grep -nE '^\s*`{3}|[;})]`{3}\s*$' "$f" | grep -v '//' | sed "s|^|WARNING stray fence $f:|"; done
