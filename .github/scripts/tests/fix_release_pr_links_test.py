#!/usr/bin/env python3
"""Unit tests for rewriting Release Please /issues/N PR links to /pull/N."""

from __future__ import annotations

import base64
import importlib.util
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
SCRIPT = ROOT / ".github" / "scripts" / "fix_release_pr_links.py"

spec = importlib.util.spec_from_file_location("fix_release_pr_links", SCRIPT)
mod = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(mod)


def fail(message: str) -> None:
    print(f"FAIL: {message}", file=sys.stderr)
    raise SystemExit(1)


# 1. Rewrites verified PR links across repos while leaving real issues and commit links intact.
calls: list[tuple[str, int]] = []
known_prs = {
    ("jdurand/tools", 30),
    ("jdurand/tools", 31),
    ("jdurand/dotfiles", 19),
}


def fake_fetch(repo: str, number: int) -> bool:
    calls.append((repo, number))
    return (repo, number) in known_prs


checker = mod.make_pr_checker(fake_fetch)
sample = (
    "* **redpill:** tail fade ([#30](https://github.com/jdurand/tools/issues/30)) "
    "([103f344](https://github.com/jdurand/tools/commit/103f344))\n"
    "* **redpill:** fixes [#99](https://github.com/jdurand/tools/issues/99) "
    "via [#30](https://github.com/jdurand/tools/issues/30) and "
    "[#31](https://github.com/jdurand/tools/issues/31)\n"
    "* **mux:** old entry ([#19](https://github.com/jdurand/dotfiles/issues/19))\n"
    "* already fixed ([#28](https://github.com/jdurand/tools/pull/28))\n"
)
expected = (
    "* **redpill:** tail fade ([#30](https://github.com/jdurand/tools/pull/30)) "
    "([103f344](https://github.com/jdurand/tools/commit/103f344))\n"
    "* **redpill:** fixes [#99](https://github.com/jdurand/tools/issues/99) "
    "via [#30](https://github.com/jdurand/tools/pull/30) and "
    "[#31](https://github.com/jdurand/tools/pull/31)\n"
    "* **mux:** old entry ([#19](https://github.com/jdurand/dotfiles/pull/19))\n"
    "* already fixed ([#28](https://github.com/jdurand/tools/pull/28))\n"
)
got = mod.rewrite_issue_links_to_pulls(sample, checker)
if got != expected:
    fail(f"rewrite mismatch:\ngot:\n{got}\nexpected:\n{expected}")
if calls.count(("jdurand/tools", 30)) != 1:
    fail(f"expected memoized lookup for #30, got {calls}")
print("ok: rewrites PR links across repos and preserves real issues with memoization")


# 2. Local file rewriting is idempotent.
with tempfile.TemporaryDirectory() as tmp:
    changelog = Path(tmp) / "CHANGELOG.md"
    changelog.write_text(sample, encoding="utf-8")
    changed = mod.fix_local_files([str(changelog)], is_pr=checker)
    if changed != 1 or changelog.read_text(encoding="utf-8") != expected:
        fail("expected local file rewrite on first run")
    changed_again = mod.fix_local_files([str(changelog)], is_pr=checker)
    if changed_again != 0:
        fail("expected second local file pass to be a no-op")
print("ok: local file rewrite is idempotent")


# 3. Open release-please PR body + CHANGELOG.md update (skips non-release PRs).
class FakeGitHub:
    def __init__(self) -> None:
        self.pulls = [
            {
                "number": 29,
                "head": {
                    "ref": "release-please--branches--main--components--redpill",
                    "repo": {"full_name": "jdurand/tools"},
                },
                "body": "See [#30](https://github.com/jdurand/tools/issues/30) and [#99](https://github.com/jdurand/tools/issues/99)",
            },
            {
                "number": 40,
                "head": {
                    "ref": "feat/something-else",
                    "repo": {"full_name": "jdurand/tools"},
                },
                "body": "See [#30](https://github.com/jdurand/tools/issues/30)",
            },
            {
                "number": 41,
                "head": {
                    "ref": "release-please--branches--main--components--redpill",
                    "repo": {"full_name": "fork/tools"},
                },
                "body": "See [#30](https://github.com/jdurand/tools/issues/30)",
            },
        ]
        self.files = {
            29: [
                {"filename": "cli/redpill/Cargo.toml"},
                {"filename": "cli/redpill/CHANGELOG.md"},
            ]
        }
        self.blobs = {
            ("cli/redpill/CHANGELOG.md", "release-please--branches--main--components--redpill"): {
                "sha": "abc123",
                "content": base64.b64encode(
                    b"* feat ([#30](https://github.com/jdurand/tools/issues/30))\n"
                ).decode("ascii"),
            }
        }
        self.releases = [
            {
                "id": 777,
                "draft": True,
                "tag_name": "redpill-v0.4.0",
                "body": "* feat ([#31](https://github.com/jdurand/tools/issues/31))\n",
            }
        ]
        self.pr_body_updates: list[tuple[str, int, str]] = []
        self.file_updates: list[tuple[str, str, str, str, str]] = []
        self.release_updates: list[tuple[str, int, str]] = []

    def list_open_pulls(self, repo: str):
        return self.pulls

    def list_pull_files(self, repo: str, pr_number: int):
        return self.files.get(pr_number, [])

    def update_pull_body(self, repo: str, pr_number: int, body: str):
        self.pr_body_updates.append((repo, pr_number, body))

    def get_file_on_branch(self, repo: str, path: str, ref: str):
        return self.blobs[(path, ref)]

    def update_file_on_branch(self, repo: str, path: str, ref: str, sha: str, content: str):
        self.file_updates.append((repo, path, ref, sha, content))

    def list_recent_releases(self, repo: str):
        return self.releases

    def update_release_body(self, repo: str, release_id: int, body: str):
        self.release_updates.append((repo, release_id, body))


fake = FakeGitHub()
orig = (
    mod.list_open_pulls,
    mod.list_pull_files,
    mod.update_pull_body,
    mod.get_file_on_branch,
    mod.update_file_on_branch,
    mod.list_recent_releases,
    mod.update_release_body,
)
mod.list_open_pulls = fake.list_open_pulls
mod.list_pull_files = fake.list_pull_files
mod.update_pull_body = fake.update_pull_body
mod.get_file_on_branch = fake.get_file_on_branch
mod.update_file_on_branch = fake.update_file_on_branch
mod.list_recent_releases = fake.list_recent_releases
mod.update_release_body = fake.update_release_body
try:
    pr_updates = mod.fix_open_release_prs("jdurand/tools", is_pr=checker)
    release_updates = mod.fix_release_notes(
        "jdurand/tools", ["redpill-v0.4.0", ""], is_pr=checker
    )
finally:
    (
        mod.list_open_pulls,
        mod.list_pull_files,
        mod.update_pull_body,
        mod.get_file_on_branch,
        mod.update_file_on_branch,
        mod.list_recent_releases,
        mod.update_release_body,
    ) = orig

if pr_updates != 2:
    fail(f"expected 2 PR updates (body + changelog), got {pr_updates}")
if len(fake.pr_body_updates) != 1 or fake.pr_body_updates[0][1] != 29:
    fail(f"unexpected PR body updates: {fake.pr_body_updates}")
if "/pull/30" not in fake.pr_body_updates[0][2] or "/issues/99" not in fake.pr_body_updates[0][2]:
    fail(f"unexpected rewritten PR body: {fake.pr_body_updates[0][2]}")
if len(fake.file_updates) != 1 or fake.file_updates[0][1] != "cli/redpill/CHANGELOG.md":
    fail(f"unexpected file updates: {fake.file_updates}")
if "/pull/30" not in fake.file_updates[0][4]:
    fail(f"unexpected rewritten changelog: {fake.file_updates[0][4]}")
if release_updates != 1 or len(fake.release_updates) != 1 or fake.release_updates[0][1] != 777:
    fail(f"unexpected release updates: {fake.release_updates}")
if "/pull/31" not in fake.release_updates[0][2]:
    fail(f"unexpected rewritten release notes: {fake.release_updates[0][2]}")
print("ok: rewrites release-please PR body, branch CHANGELOG.md, and draft release notes")

print("fix_release_pr_links tests passed")
