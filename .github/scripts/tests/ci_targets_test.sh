#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
SCRIPT="$ROOT/.github/scripts/ci-targets.sh"

assert_targets() {
  local name="$1"
  local files="$2"
  local expected="$3"
  local actual
  actual="$(printf '%s\n' "$files" | "$SCRIPT")"
  if [ "$actual" != "$expected" ]; then
    printf 'FAIL (%s):\nexpected:\n%s\nactual:\n%s\n' "$name" "$expected" "$actual" >&2
    exit 1
  fi
  printf 'ok: %s\n' "$name"
}

assert_targets "redpill-only change" \
  "cli/redpill/src/matrix.rs" \
  "scripts=false
lib_update=false
redpill=true
mux=false"

assert_targets "mux-only change" \
  "cli/mux/src/main.rs" \
  "scripts=false
lib_update=false
redpill=false
mux=true"

assert_targets "shared lib/update change tests both CLIs" \
  "lib/update/src/lib.rs" \
  "scripts=false
lib_update=true
redpill=true
mux=true"

assert_targets "release script change runs scripts only" \
  ".github/scripts/pr-semver.sh" \
  "scripts=true
lib_update=false
redpill=false
mux=false"

assert_targets "ci.yml change runs all targets" \
  ".github/workflows/ci.yml" \
  "scripts=true
lib_update=true
redpill=true
mux=true"

assert_targets "docs-only change skips all targets" \
  "README.md" \
  "scripts=false
lib_update=false
redpill=false
mux=false"

assert_targets "multiple packages" \
  "$(printf 'cli/redpill/README.md\n.github/workflows/release-cli.yml')" \
  "scripts=true
lib_update=false
redpill=true
mux=false"

echo "ci-targets.sh tests passed"
