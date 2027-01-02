#!/usr/bin/env python3
"""Rewrite Release Please GitHub /issues/N links to /pull/N when N is a PR.

Works around googleapis/release-please#2975, where conventional-changelog
converts squash-merge PR references like (#33) into /issues/33 links that
break GitHub client-side navigation.
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import re
import subprocess
import sys
import urllib.parse
from pathlib import Path
from typing import Any, Callable

RELEASE_PLEASE_BRANCH_PREFIX = "release-please--branches--"
ISSUE_URL_RE = re.compile(
    r"https://github\.com/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)/issues/([0-9]+)(?![0-9])"
)


def gh_api_json(
    path: str, *, method: str = "GET", payload: dict[str, Any] | None = None
) -> Any:
    cmd = ["gh", "api", "--method", method, path]
    input_data: str | None = None
    if payload is not None:
        cmd.extend(["--input", "-"])
        input_data = json.dumps(payload)
    result = subprocess.run(
        cmd,
        input=input_data,
        check=True,
        capture_output=True,
        text=True,
    )
    if not result.stdout.strip():
        return None
    return json.loads(result.stdout)


def fetch_is_pull_request(repo: str, number: int) -> bool:
    """Return True when issue #number in repo is a pull request."""
    result = subprocess.run(
        ["gh", "api", f"repos/{repo}/issues/{number}"],
        check=False,
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        return False
    try:
        data = json.loads(result.stdout)
    except json.JSONDecodeError:
        return False
    return bool(isinstance(data, dict) and data.get("pull_request"))


def make_pr_checker(
    fetcher: Callable[[str, int], bool] = fetch_is_pull_request,
) -> Callable[[str, int], bool]:
    cache: dict[tuple[str, int], bool] = {}

    def check(repo: str, number: int) -> bool:
        key = (repo.lower(), number)
        if key not in cache:
            cache[key] = fetcher(repo, number)
        return cache[key]

    return check


def rewrite_issue_links_to_pulls(
    text: str, is_pr: Callable[[str, int], bool]
) -> str:
    """Replace /issues/N with /pull/N only for verified pull requests."""

    def replace(match: re.Match[str]) -> str:
        repo = match.group(1)
        number = int(match.group(2))
        if is_pr(repo, number):
            return f"https://github.com/{repo}/pull/{number}"
        return match.group(0)

    return ISSUE_URL_RE.sub(replace, text)


def is_changelog_path(path: str) -> bool:
    return path == "CHANGELOG.md" or path.endswith("/CHANGELOG.md")


def is_release_please_pr(pr: dict[str, Any], repo: str) -> bool:
    head = pr.get("head") or {}
    ref = str(head.get("ref") or "")
    head_repo = ((head.get("repo") or {}).get("full_name") or "").lower()
    return ref.startswith(RELEASE_PLEASE_BRANCH_PREFIX) and head_repo == repo.lower()


def list_open_pulls(repo: str) -> list[dict[str, Any]]:
    data = gh_api_json(f"repos/{repo}/pulls?state=open&per_page=100")
    return list(data) if isinstance(data, list) else []


def list_pull_files(repo: str, pr_number: int) -> list[dict[str, Any]]:
    data = gh_api_json(f"repos/{repo}/pulls/{pr_number}/files?per_page=100")
    return list(data) if isinstance(data, list) else []


def update_pull_body(repo: str, pr_number: int, body: str) -> None:
    gh_api_json(
        f"repos/{repo}/pulls/{pr_number}",
        method="PATCH",
        payload={"body": body},
    )


def get_file_on_branch(repo: str, path: str, ref: str) -> dict[str, Any]:
    encoded_path = urllib.parse.quote(path, safe="/")
    encoded_ref = urllib.parse.quote(ref, safe="")
    data = gh_api_json(f"repos/{repo}/contents/{encoded_path}?ref={encoded_ref}")
    if not isinstance(data, dict):
        raise RuntimeError(f"unexpected contents payload for {path}@{ref}")
    return data


def update_file_on_branch(
    repo: str, path: str, ref: str, sha: str, content: str
) -> None:
    encoded_path = urllib.parse.quote(path, safe="/")
    encoded_content = base64.b64encode(content.encode("utf-8")).decode("ascii")
    gh_api_json(
        f"repos/{repo}/contents/{encoded_path}",
        method="PUT",
        payload={
            "message": "chore(release): link merged PRs in changelog",
            "content": encoded_content,
            "sha": sha,
            "branch": ref,
        },
    )


def list_recent_releases(repo: str) -> list[dict[str, Any]]:
    data = gh_api_json(f"repos/{repo}/releases?per_page=30")
    return list(data) if isinstance(data, list) else []


def update_release_body(repo: str, release_id: int, body: str) -> None:
    gh_api_json(
        f"repos/{repo}/releases/{release_id}",
        method="PATCH",
        payload={"body": body},
    )


def fix_local_files(
    paths: list[str],
    *,
    is_pr: Callable[[str, int], bool],
    dry_run: bool = False,
) -> int:
    changed = 0
    for raw_path in paths:
        path = Path(raw_path)
        original = path.read_text(encoding="utf-8")
        updated = rewrite_issue_links_to_pulls(original, is_pr)
        if updated != original:
            changed += 1
            if dry_run:
                print(f"dry-run: would rewrite PR links in {path}")
            else:
                path.write_text(updated, encoding="utf-8")
                print(f"rewrote PR links in {path}")
        else:
            print(f"no changes needed in {path}")
    return changed


def fix_open_release_prs(
    repo: str,
    *,
    is_pr: Callable[[str, int], bool],
    dry_run: bool = False,
) -> int:
    updates = 0
    for pr in list_open_pulls(repo):
        if not is_release_please_pr(pr, repo):
            continue
        pr_number = int(pr["number"])
        head_ref = str(pr["head"]["ref"])

        body = pr.get("body") or ""
        new_body = rewrite_issue_links_to_pulls(body, is_pr)
        if new_body != body:
            updates += 1
            if dry_run:
                print(f"dry-run: would update PR #{pr_number} description")
            else:
                update_pull_body(repo, pr_number, new_body)
                print(f"updated PR #{pr_number} description")

        for item in list_pull_files(repo, pr_number):
            path = str(item.get("filename") or "")
            if not is_changelog_path(path):
                continue
            blob = get_file_on_branch(repo, path, head_ref)
            original = base64.b64decode(blob["content"]).decode("utf-8")
            updated = rewrite_issue_links_to_pulls(original, is_pr)
            if updated != original:
                updates += 1
                if dry_run:
                    print(f"dry-run: would update {path} on {head_ref}")
                else:
                    update_file_on_branch(repo, path, head_ref, blob["sha"], updated)
                    print(f"updated {path} on {head_ref}")
    return updates


def fix_release_notes(
    repo: str,
    tags: list[str],
    *,
    is_pr: Callable[[str, int], bool],
    dry_run: bool = False,
) -> int:
    wanted = {tag.strip() for tag in tags if tag.strip()}
    if not wanted:
        return 0
    updates = 0
    for release in list_recent_releases(repo):
        tag = str(release.get("tag_name") or "")
        if tag not in wanted:
            continue
        body = release.get("body") or ""
        new_body = rewrite_issue_links_to_pulls(body, is_pr)
        if new_body != body:
            updates += 1
            release_id = int(release["id"])
            if dry_run:
                print(f"dry-run: would update release {tag} (id={release_id})")
            else:
                update_release_body(repo, release_id, new_body)
                print(f"updated release {tag} (id={release_id})")
    return updates


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--repo",
        default=os.environ.get("GITHUB_REPOSITORY", ""),
        help="GitHub repository (owner/name) for release PR and release updates",
    )
    parser.add_argument(
        "--release-tags",
        nargs="*",
        default=[],
        help="Optional release tags whose GitHub Release notes should also be rewritten",
    )
    parser.add_argument(
        "--files",
        nargs="*",
        default=[],
        help="Rewrite local changelog files in place instead of querying open release PRs",
    )
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args(argv)

    is_pr = make_pr_checker()

    if args.files:
        fix_local_files(args.files, is_pr=is_pr, dry_run=args.dry_run)
        return 0

    if not args.repo:
        print("GITHUB_REPOSITORY or --repo is required", file=sys.stderr)
        return 2

    pr_updates = fix_open_release_prs(args.repo, is_pr=is_pr, dry_run=args.dry_run)
    release_updates = fix_release_notes(
        args.repo, args.release_tags, is_pr=is_pr, dry_run=args.dry_run
    )
    print(f"done: {pr_updates} PR update(s), {release_updates} release update(s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
