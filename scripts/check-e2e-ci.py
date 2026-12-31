#!/usr/bin/env python3
"""Regression guard: the desktop Playwright E2E suite must stay wired in CI.

Fails if .github/workflows/omnimon-ci.yml loses the e2e job, the push
trigger, the per-SHA push concurrency group, one of the Playwright steps
(run from v4/apps/desktop), gains a continue-on-error on the job or on
those steps, or can be skipped by an `if:` (on those steps, on the job, or
on a job it needs; only the fork pull request guard is allowed on jobs).
Run: python3 scripts/check-e2e-ci.py
"""
import sys
from pathlib import Path, PurePosixPath

try:
    import yaml
except ImportError:
    sys.exit(
        "PyYAML required: install it (`pip install pyyaml` in a venv, or "
        "`apt-get install python3-yaml`) and re-run with the same interpreter"
    )

# The one condition that may skip a job: pull requests opened from forks.
FORK_GUARD = (
    "github.event_name != 'pull_request' || "
    "github.event.pull_request.head.repo.full_name == github.repository"
)


def expression(condition) -> str:
    text = str(condition).strip().removeprefix("${{").removesuffix("}}")
    return " ".join(text.split())


wf = Path(__file__).resolve().parent.parent / ".github" / "workflows" / "omnimon-ci.yml"
doc = yaml.safe_load(wf.read_text())
# YAML 1.1 parses bare `on` as True.
triggers = doc.get(True) or doc.get("on") or {}
errors = []

if "main" not in (triggers.get("push") or {}).get("branches", []):
    errors.append("push trigger on main missing")

group = str((doc.get("concurrency") or {}).get("group", ""))
if "github.event_name == 'push'" not in group or "github.sha" not in group:
    errors.append("concurrency group is not per-SHA on push")

jobs = doc.get("jobs") or {}
job = jobs.get("e2e")
if job is None:
    errors.append("jobs.e2e missing")
else:
    if "continue-on-error" in job:
        errors.append("jobs.e2e must not set continue-on-error")
    # A false `if:` reports a skip, not a failure, and skipping a needed job
    # skips the jobs that depend on it.
    pending, seen = ["e2e"], set()
    while pending:
        name = pending.pop()
        if name in seen:
            continue
        seen.add(name)
        current = jobs.get(name) or {}
        if "if" in current and expression(current["if"]) != FORK_GUARD:
            errors.append(
                f"jobs.{name} can be skipped by its `if:`; only the fork pull"
                " request guard is allowed"
            )
        needs = current.get("needs") or []
        pending += [needs] if isinstance(needs, str) else needs
    # Exact command per step: "test:e2e" is a substring of "test:e2e:csp", and
    # package.json only exists in the desktop directory.
    for command in ("bun run test:e2e", "bun run test:e2e:csp"):
        if not any(
            str(step.get("run", "")).strip() == command
            and PurePosixPath(str(step.get("working-directory", "")))
            == PurePosixPath("v4/apps/desktop")
            and "continue-on-error" not in step
            and "if" not in step
            for step in job.get("steps", [])
        ):
            errors.append(
                f"jobs.e2e has no step running `{command}` in v4/apps/desktop"
                " without continue-on-error or `if:`"
            )

pw = Path(__file__).resolve().parent.parent / "v4/apps/desktop/playwright.config.ts"
pw_text = pw.read_text() if pw.exists() else ""
if "retries: process.env.CI ? 1 : 0" not in pw_text:
    errors.append("playwright.config.ts retries must stay pinned to `process.env.CI ? 1 : 0` (#152)")
if "workers: process.env.CI ? 1 : undefined" not in pw_text:
    errors.append("playwright.config.ts workers must stay pinned to `process.env.CI ? 1 : undefined` (#152)")

if errors:
    print("E2E CI guard FAILED:")
    [print(f" - {e}") for e in errors]
    sys.exit(1)
print("E2E CI guard OK: push=main, concurrency per-SHA on push, jobs.e2e runs test:e2e and test:e2e:csp in v4/apps/desktop, no continue-on-error, no skipping `if:`, playwright retries/workers pinned")
