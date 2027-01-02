#!/usr/bin/env python3
"""Sanity-check the CI workflow triggers, draft gating, and target matrix."""

from __future__ import annotations

import sys
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[3]
CI = ROOT / ".github" / "workflows" / "ci.yml"


def fail(message: str) -> None:
    print(f"FAIL: {message}", file=sys.stderr)
    raise SystemExit(1)


with CI.open() as handle:
    ci = yaml.safe_load(handle)

if not isinstance(ci, dict):
    fail("ci.yml did not parse as a mapping")

on_block = ci.get("on") or ci.get(True)
if not isinstance(on_block, dict):
    fail("ci.yml missing on: block")

pr = on_block.get("pull_request") or {}
pr_types = set(pr.get("types") or [])
for required in ("opened", "synchronize", "reopened", "ready_for_review"):
    if required not in pr_types:
        fail(f"pull_request.types missing {required!r}: {pr_types}")
if "branches" in pr:
    fail("pull_request should not restrict branches so stacked PRs also run CI")

if on_block.get("push", {}).get("branches") != ["main"]:
    fail(f"push.branches expected ['main'], got {on_block.get('push')}")

if ci.get("permissions") != {"contents": "read", "pull-requests": "read"}:
    fail(f"ci.yml should use least-privilege read permissions, got {ci.get('permissions')}")

jobs = ci.get("jobs") or {}
for required_job in ("changes", "scripts", "lib-update", "redpill", "mux", "ci"):
    if required_job not in jobs:
        fail(f"ci.yml missing job {required_job!r}")

changes_if = jobs["changes"].get("if", "")
if "draft == false" not in changes_if:
    fail(f"changes job must skip draft PRs, got if: {changes_if!r}")

for target, output_key in (
    ("scripts", "scripts"),
    ("lib-update", "lib_update"),
    ("redpill", "redpill"),
    ("mux", "mux"),
):
    job = jobs[target]
    if job.get("needs") != "changes":
        fail(f"job {target!r} must need 'changes'")
    cond = job.get("if", "")
    if f"needs.changes.outputs.{output_key} == 'true'" not in cond:
        fail(f"job {target!r} missing target gate in if: {cond!r}")

print("ci workflow YAML checks passed")
