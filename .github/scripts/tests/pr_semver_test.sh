#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SH="$ROOT/pr-semver.sh"
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

out="$("$SH" rewrite --title "mux: foo" --labels "semver:minor")"
[ "$out" = "feat(mux): foo" ] || fail "minor rewrite: $out"

out="$("$SH" rewrite --title "mux: foo" --labels "semver:patch")"
[ "$out" = "fix(mux): foo" ] || fail "patch rewrite: $out"

out="$("$SH" rewrite --title "feat(mux): foo" --labels "semver:minor")"
[ "$out" = "feat(mux): foo" ] || fail "idempotent rewrite: $out"

out="$("$SH" rewrite --title "redpill: foo" --labels "semver:minor" --files "cli/redpill/src/main.rs")"
[ "$out" = "feat(redpill): foo" ] || fail "redpill minor rewrite: $out"

out="$("$SH" rewrite --title "feat(redpill): foo" --labels "semver:minor" --files "cli/redpill/src/main.rs,cli/mux/Makefile")"
[ "$out" = "feat(redpill): foo" ] || fail "preserve explicit scope rewrite: $out"

"$SH" check --title "feat(mux): add filter" --labels "" --files "cli/mux/src/main.rs" >/dev/null
"$SH" check --title "fix: crash" --labels "" --files "lib/update/src/lib.rs" >/dev/null
"$SH" check --title "whatever" --labels "" --files "README.md" >/dev/null
"$SH" rewrite --title "whatever" --labels "semver:major" --files "README.md" >/dev/null
"$SH" check --title "chore(main): release mux 0.1.0" --labels "" --files "cli/mux/Cargo.toml" >/dev/null

if "$SH" check --title "feat(mux)!: break api" --labels "" --files "cli/mux/src/main.rs" >/dev/null 2>&1; then
  fail "breaking title should fail"
fi

if "$SH" check --title "mux: foo" --labels "" --files "cli/mux/Makefile" >/dev/null 2>&1; then
  fail "non-conventional title should fail"
fi

if "$SH" check --title "feat(mux): foo" --labels "semver:major" --files "cli/mux/Makefile" >/tmp/pr-semver-major.out 2>&1; then
  fail "semver:major should fail"
fi
grep -q "Jim's manual decision" /tmp/pr-semver-major.out || fail "major message missing"

echo "pr-semver.sh tests passed"
