#!/usr/bin/env bash
# @IX08 push to GitLab + GitHub mirror
# Push main to both homes: GitLab fo3-vita (private, the main repo) and the GitHub mirror for
# helpers (testing-ground, branch fo3-vita; its main is the old fnv-vita mirror: never pushed).
set -euo pipefail
cd "$(dirname "$0")/.."
git push origin main
git push github main:fo3-vita
