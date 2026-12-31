#!/usr/bin/env python3
"""Regression tests for the omnimon release lane.

Two kinds of checks:

* Workflow graph (PyYAML): the release jobs gate each other the way the
  release policy needs. A publish must wait for signing, a missing signing key
  must stop the release before any asset exists, and no publishing step may be
  allowed to fail silently.
* Behaviour (real subprocesses, real openssl): the signing script refuses to
  produce unsigned or wrongly-keyed artifacts, writes the signature format that
  `omnimon release verify` reads, and the checksum file only verifies once it is
  written after the renames.

Run: python3 scripts/test_release_pipeline.py -v
"""

from __future__ import annotations

import base64
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORKFLOW = ROOT / ".github" / "workflows" / "omnimon-ci.yml"
SIGN = ROOT / "scripts" / "sign-release.sh"
CHECKSUMS = ROOT / "scripts" / "release-checksums.sh"
ASSETS = ROOT / "scripts" / "release-assets.sh"

RELEASE_IF = "startsWith(github.ref, 'refs/tags/v')"

try:
    import yaml  # type: ignore
except ImportError:  # pragma: no cover - reported as a test error below
    yaml = None


def openssl(*args: str, input_bytes: bytes | None = None) -> bytes:
    proc = subprocess.run(
        ["openssl", *args],
        input=input_bytes,
        capture_output=True,
        check=True,
    )
    return proc.stdout


def make_keypair(workdir: Path) -> tuple[str, str]:
    """Returns (seed_b64, public_b64) in the format omnimon uses."""
    key_pem = workdir / "key.pem"
    openssl("genpkey", "-algorithm", "ED25519", "-out", str(key_pem))
    der = openssl("pkey", "-in", str(key_pem), "-outform", "DER")
    seed_b64 = base64.b64encode(der[-32:]).decode()
    pub_der = openssl("pkey", "-in", str(key_pem), "-pubout", "-outform", "DER")
    public_b64 = base64.b64encode(pub_der[-32:]).decode()
    return seed_b64, public_b64


def run_sign(args: list[str], env_extra: dict[str, str], cwd: Path) -> subprocess.CompletedProcess:
    env = {k: v for k, v in os.environ.items() if k != "ED25519_SIGNING_KEY"}
    env.update(env_extra)
    return subprocess.run(
        ["bash", str(SIGN), *args],
        cwd=cwd,
        env=env,
        capture_output=True,
        text=True,
    )


def sha256_check(directory: Path) -> subprocess.CompletedProcess:
    if shutil.which("sha256sum"):
        cmd = ["sha256sum", "-c", "SHA256SUMS.txt"]
    else:
        cmd = ["shasum", "-a", "256", "-c", "SHA256SUMS.txt"]
    return subprocess.run(cmd, cwd=directory, capture_output=True, text=True)


@unittest.skipIf(yaml is None, "PyYAML is required for the workflow graph checks")
class WorkflowGraphTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        with WORKFLOW.open() as f:
            cls.wf = yaml.safe_load(f)
        # PyYAML parses the bare key `on` as boolean True.
        cls.triggers = cls.wf.get("on", cls.wf.get(True, {}))
        cls.jobs = cls.wf["jobs"]

    def needs(self, job: str) -> list[str]:
        value = self.jobs[job].get("needs", [])
        return [value] if isinstance(value, str) else list(value)

    def test_push_to_main_and_develop_runs_validation_and_no_tag_trigger(self) -> None:
        # PR #585 intentionally runs this workflow on develop as well as main
        # (fleet develop rollout); the exact list keeps any further branch
        # addition a deliberate, reviewed contract change.
        self.assertIn("push", self.triggers)
        self.assertEqual(self.triggers["push"].get("branches"), ["main", "develop"])
        self.assertEqual(self.triggers["pull_request"].get("branches"), ["main", "develop"])
        self.assertNotIn("tags", self.triggers["push"])

    def test_push_concurrency_is_isolated_per_sha(self) -> None:
        group = self.wf["concurrency"]["group"]
        self.assertIn("github.sha", group)
        self.assertIn("event_name == 'push'", group)

    def test_signing_key_preflight_gates_the_release_build(self) -> None:
        self.assertIn("signing-key-preflight", self.jobs)
        self.assertIn("signing-key-preflight", self.needs("release"))
        self.assertIn(RELEASE_IF, self.jobs["signing-key-preflight"]["if"])
        steps = self.jobs["signing-key-preflight"]["steps"]
        self.assertTrue(any("--check-key" in str(s.get("run", "")) for s in steps))

    def test_published_tag_is_refused_before_any_build(self) -> None:
        runs = [str(s.get("run", "")) for s in self.jobs["signing-key-preflight"]["steps"]]
        self.assertTrue(any("assert-unpublished" in run for run in runs), runs)
        first = next(s for s in self.jobs["rename-assets"]["steps"] if "run" in s)
        self.assertIn("assert-draft", first["run"])

    def test_release_build_does_not_use_a_cached_bun(self) -> None:
        # The signed build downloads its toolchain instead of trusting a cache
        # that any earlier run on main could have written.
        step = next(s for s in self.jobs["release"]["steps"] if "setup-bun" in str(s.get("uses", "")))
        self.assertIs(step["with"].get("no-cache"), True)

    def test_release_waits_for_the_test_job(self) -> None:
        self.assertIn("test", self.needs("release"))

    def test_other_os_compile_check_gates_pull_requests(self) -> None:
        # #203: cfg(windows)/cfg(macos) code must compile on every PR, not
        # only at release-build time. No `if` may skip the job or a step and
        # nothing may carry continue-on-error, so a deliberate compile error
        # in OS-specific code turns the PR red.
        self.assertIn("compile-check-other-os", self.jobs)
        job = self.jobs["compile-check-other-os"]
        self.assertNotIn("continue-on-error", job)
        self.assertNotIn("if", job)
        self.assertEqual(job["runs-on"], "${{ matrix.os }}")
        legs = job["strategy"]["matrix"]["include"]
        # Runner architecture can differ from the Rust compilation target.
        self.assertEqual(len(legs), 2)
        self.assertEqual(
            {leg["platform"]: (leg["os"], leg.get("target")) for leg in legs},
            {
                "macos": ("macos-26-intel", "aarch64-apple-darwin"),
                "windows": ("windows-latest", "x86_64-pc-windows-msvc"),
            },
        )
        setup, = [s for s in job["steps"] if s.get("name") == "Set up Rust"]
        self.assertEqual(setup["with"]["targets"], "${{ matrix.target }}")
        clippy, = [s for s in job["steps"] if "cargo clippy" in s.get("run", "")]
        self.assertEqual(clippy["env"]["CARGO_BUILD_TARGET"], "${{ matrix.target }}")
        self.assertIn("lint", self.needs("compile-check-other-os"))
        runs = [str(s.get("run", "")).strip() for s in job["steps"]]
        self.assertIn("cargo clippy --workspace --all-targets -- -D warnings", runs)
        # #510: each OS names saved credentials its own way.
        self.assertIn("cargo test -p core credential_store -- --test-threads=1", runs)
        for step in job["steps"]:
            self.assertNotIn("continue-on-error", step, step.get("name"))
            self.assertNotIn("if", step, step.get("name"))

    def test_no_dead_nsis_asset_branch(self) -> None:
        # tauri.conf.json bundles msi/appimage/deb/rpm/dmg only; an NSIS
        # branch can never match and hides real packaging mistakes.
        # Word boundary: a bare substring check would also reject ordinary
        # words such as "consistent" in a future comment.
        text = WORKFLOW.read_text()
        self.assertIsNone(re.search(r"\bnsis\b", text, re.IGNORECASE))

    def test_linux_release_builds_on_the_old_glibc_baseline(self) -> None:
        legs = self.jobs["release"]["strategy"]["matrix"]["include"]
        linux = [leg for leg in legs if leg["platform"] == "linux"]
        self.assertEqual([leg["os"] for leg in linux], ["ubuntu-22.04"])

    def test_publish_waits_for_every_gate(self) -> None:
        needs = set(self.needs("publish-release"))
        self.assertTrue({"release", "rename-assets", "sign-release"} <= needs, needs)

    def test_checksums_and_signatures_run_after_rename(self) -> None:
        self.assertEqual(self.needs("rename-assets"), ["release"])
        self.assertIn("rename-assets", self.needs("sign-release"))
        names = [s.get("name", "") for s in self.jobs["sign-release"]["steps"]]
        checksum_idx = next(i for i, n in enumerate(names) if "checksum" in n.lower())
        sign_idx = next(i for i, n in enumerate(names) if n.lower().startswith("sign every"))
        self.assertLess(checksum_idx, sign_idx)

    def test_release_is_created_as_draft(self) -> None:
        steps = self.jobs["release"]["steps"]
        tauri = [s for s in steps if str(s.get("uses", "")).startswith("tauri-apps/tauri-action")]
        self.assertEqual(len(tauri), 1)
        self.assertIs(tauri[0]["with"]["releaseDraft"], True)

    def test_no_continue_on_error_in_release_path(self) -> None:
        for job_name in ("signing-key-preflight", "release", "rename-assets", "sign-release", "publish-release"):
            job = self.jobs[job_name]
            self.assertNotIn("continue-on-error", job, job_name)
            for step in job.get("steps", []):
                self.assertNotIn("continue-on-error", step, f"{job_name}: {step.get('name')}")

    def test_local_guard_suites_run_in_release_pipeline_contract(self) -> None:
        job = self.jobs["release-pipeline-contract"]
        runs = "\n".join(str(step.get("run", "")) for step in job.get("steps", []))
        for command in (
            "bash scripts/test-demo-mode.sh",
            "python3 scripts/test_cve_report.py",
            "python3 scripts/check-e2e-ci.py",
        ):
            self.assertIn(command, runs)
        self.assertNotIn("continue-on-error", job)
        self.assertIn(job.get("if"), (None, E2eGuardTests.FORK_GUARD))
        for step in job.get("steps", []):
            self.assertNotIn("continue-on-error", step, str(step.get("name")))
            self.assertNotIn("if", step, str(step.get("name")))

    def test_security_audit_denies_yanked_crates(self) -> None:
        job = next(j for j in self.jobs.values() if j.get("name") == "Security Audit")
        step = next(s for s in job["steps"] if s.get("name") == "Cargo Audit (CVE Scan)")
        self.assertIn("cargo audit --deny yanked", step["run"])
        self.assertNotIn("continue-on-error", step)

    def test_run_all_tests_resolves_the_repository_root(self) -> None:
        script = (ROOT / "scripts" / "run-all-tests.sh").read_text(encoding="utf-8")
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / "calls"
            for tool in ("cargo", "bun", "bash", "python3"):
                stub = Path(tmp) / tool
                stub.write_text(f'#!/bin/sh\necho "{tool} $PWD $*" >> "{log}"\n', encoding="utf-8")
                stub.chmod(0o755)
            env = {**os.environ, "PATH": f"{tmp}{os.pathsep}{os.environ['PATH']}"}
            result = subprocess.run(
                [shutil.which("bash"), str(ROOT / "scripts" / "run-all-tests.sh")],
                env=env, capture_output=True, text=True, timeout=30,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            calls = log.read_text(encoding="utf-8")
        self.assertIn(f"--manifest-path {ROOT}/v4/Cargo.toml", calls)
        self.assertIn(f"bun {ROOT}/v4/apps/desktop run test:e2e", calls)
        self.assertIn(f"{ROOT}/scripts/test-demo-mode.sh", calls)
        self.assertNotIn("npm", script)

    def test_release_matrix_has_no_experimental_legs(self) -> None:
        matrix = self.jobs["release"]["strategy"]["matrix"]["include"]
        self.assertEqual({leg["platform"] for leg in matrix}, {"linux", "macos-universal", "windows"})
        for leg in matrix:
            self.assertNotIn("experimental", leg, leg)

    def test_no_signing_step_is_skipped_on_missing_secret(self) -> None:
        for job_name in ("release", "sign-release", "publish-release"):
            for step in self.jobs[job_name].get("steps", []):
                condition = str(step.get("if", ""))
                self.assertNotIn("ED25519", condition, f"{job_name}: {step.get('name')}")

    def test_public_repo_avoids_pull_request_target_and_guards_fork_prs(self) -> None:
        self.assertNotIn("pull_request_target", self.triggers)
        self.assertNotIn("fork-policy", self.jobs)
        for job_name, job in self.jobs.items():
            if job.get("needs"):
                continue
            condition = str(job.get("if", ""))
            if RELEASE_IF in condition:
                continue
            self.assertIn(
                "github.event.pull_request.head.repo.full_name == github.repository",
                condition,
                f"Root job {job_name!r} must guard pull_request against forks",
            )

    def test_coverage_uses_rust_cache_and_single_llvm_cov_pass(self) -> None:
        steps = self.jobs["coverage"]["steps"]
        self.assertTrue(
            any(str(s.get("uses", "")).startswith("Swatinem/rust-cache@") for s in steps),
            "coverage job must cache Rust artifacts with Swatinem/rust-cache",
        )
        cov_step = next(s for s in steps if "Rust coverage check" in str(s.get("name", "")))
        run_script = str(cov_step.get("run", ""))
        self.assertEqual(run_script.count("cargo llvm-cov --workspace"), 1)
        self.assertIn("cargo llvm-cov report --summary-only", run_script)

    def test_capabilities_schema_drift_guard_runs_after_build_rs(self) -> None:
        # #153: build.rs (tauri_build) regenerates gen/schemas/capabilities.json,
        # so only a post-build `git diff --exit-code` can catch a stale copy.
        steps = self.jobs["test"]["steps"]
        names = [str(s.get("name", "")) for s in steps]
        guard_idx = next(i for i, n in enumerate(names) if "capabilities schema" in n)
        backend_idx = names.index("Run Backend Tests")
        self.assertGreater(guard_idx, backend_idx, "guard must run after cargo built the desktop crate")
        guard = steps[guard_idx]
        self.assertEqual(guard.get("if"), "matrix.platform == 'linux'")
        self.assertNotIn("continue-on-error", guard)
        run_script = str(guard.get("run", ""))
        self.assertIn(
            "git diff --exit-code -- v4/apps/desktop/src-tauri/gen/schemas/capabilities.json",
            run_script,
        )
        # Platform-dependent generated files must not be compared.
        for platform_file in ("desktop-schema.json", "macOS-schema.json", "windows-schema.json", "acl-manifests.json"):
            self.assertNotIn(platform_file, run_script)

    def test_security_is_not_serialized_behind_coverage(self) -> None:
        self.assertNotIn("coverage", self.needs("security"))

    def test_sign_release_generates_sbom_and_attests_provenance(self) -> None:
        sign_job = self.jobs["sign-release"]
        perms = sign_job.get("permissions", {})
        self.assertEqual(perms.get("id-token"), "write")
        self.assertEqual(perms.get("attestations"), "write")
        steps = sign_job.get("steps", [])
        uses = [str(s.get("uses", "")) for s in steps]
        self.assertTrue(
            any(re.fullmatch(r"actions/attest-build-provenance@[0-9a-f]{40}(?:\s+#.*)?", u) for u in uses),
            f"actions/attest-build-provenance must be SHA-pinned, got: {uses}",
        )
        self.assertTrue(
            any(re.fullmatch(r"actions/attest-sbom@[0-9a-f]{40}(?:\s+#.*)?", u) for u in uses),
            f"actions/attest-sbom must be SHA-pinned, got: {uses}",
        )
        self.assertTrue(any("generate-sbom.py" in str(s.get("run", "")) for s in steps))


@unittest.skipIf(yaml is None, "PyYAML is required")
class E2eGuardTests(unittest.TestCase):
    """Runs scripts/check-e2e-ci.py against edited copies of the CI workflow."""

    FORK_GUARD = (
        "github.event_name != 'pull_request' || "
        "github.event.pull_request.head.repo.full_name == github.repository"
    )
    COMMANDS = ("bun run test:e2e", "bun run test:e2e:csp")

    def run_guard(self, edit=None) -> subprocess.CompletedProcess:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for relative in (
                "scripts/check-e2e-ci.py",
                ".github/workflows/omnimon-ci.yml",
                "v4/apps/desktop/playwright.config.ts",
            ):
                (root / relative).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(ROOT / relative, root / relative)
            if edit:
                workflow = root / ".github" / "workflows" / "omnimon-ci.yml"
                doc = yaml.safe_load(workflow.read_text(encoding="utf-8"))
                edit(doc["jobs"])
                workflow.write_text(yaml.safe_dump(doc, sort_keys=False), encoding="utf-8")
            return subprocess.run(
                [sys.executable, str(root / "scripts" / "check-e2e-ci.py")],
                capture_output=True,
                text=True,
                timeout=30,
            )

    def assert_rejected(self, edit, message: str) -> None:
        result = self.run_guard(edit)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(message, result.stdout)

    def test_current_workflow_passes(self) -> None:
        result = self.run_guard()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_fork_guard_written_as_expression_passes(self) -> None:
        def edit(jobs) -> None:
            jobs["e2e"]["if"] = "${{ " + self.FORK_GUARD + " }}"

        result = self.run_guard(edit)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_job_skipped_by_its_if_is_rejected(self) -> None:
        for condition in (
            False,
            "github.event_name == 'workflow_dispatch'",
            self.FORK_GUARD + " && false",
        ):
            with self.subTest(condition=condition):
                self.assert_rejected(
                    lambda jobs: jobs["e2e"].update({"if": condition}),
                    "jobs.e2e can be skipped by its `if:`",
                )

    def test_job_skipped_through_a_needed_job_is_rejected(self) -> None:
        def edit(jobs) -> None:
            jobs["gate"] = {"if": False, "runs-on": "ubuntu-latest", "steps": []}
            jobs["middle"] = {"needs": "gate", "runs-on": "ubuntu-latest", "steps": []}
            jobs["e2e"]["needs"] = ["middle"]

        self.assert_rejected(edit, "jobs.gate can be skipped by its `if:`")

    def test_e2e_step_skipped_by_its_if_is_rejected(self) -> None:
        for command in self.COMMANDS:
            for condition in (False, "github.event_name == 'push'"):
                with self.subTest(command=command, condition=condition):

                    def edit(jobs) -> None:
                        step = next(
                            s for s in jobs["e2e"]["steps"] if s.get("run") == command
                        )
                        step["if"] = condition

                    self.assert_rejected(edit, f"no step running `{command}`")


class SbomTests(unittest.TestCase):
    def test_generate_sbom_produces_valid_cyclonedx_json(self) -> None:
        tmp = Path(tempfile.mkdtemp(prefix="omnimon-sbom-test-"))
        try:
            out = tmp / "sbom.cdx.json"
            proc = subprocess.run(
                [
                    "python3",
                    str(ROOT / "scripts" / "generate-sbom.py"),
                    "--root",
                    str(ROOT),
                    "--version",
                    "6.8.2",
                    "--output",
                    str(out),
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            data = json.loads(out.read_text(encoding="utf-8"))
            self.assertEqual(data["bomFormat"], "CycloneDX")
            self.assertEqual(data["specVersion"], "1.5")
            self.assertEqual(data["metadata"]["component"]["version"], "6.8.2")
            self.assertGreater(len(data["components"]), 50)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)


class SigningScriptTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="omnimon-sign-test-"))
        self.seed, self.public = make_keypair(self.tmp)
        self.pinned = self.tmp / "release-signing.pub"
        self.pinned.write_text(self.public + "\n")
        self.artifact = self.tmp / "OmniMon-6.8.0-Linux.deb"
        self.artifact.write_bytes(b"omnimon release bytes\n")
        self.env = {"RELEASE_PINNED_PUBKEY_FILE": str(self.pinned)}

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_missing_key_fails_instead_of_skipping(self) -> None:
        result = run_sign([str(self.artifact), "6.8.0"], self.env, self.tmp)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("ED25519_SIGNING_KEY is not set", result.stderr)
        self.assertFalse(Path(str(self.artifact) + ".sig.json").exists())

    def test_empty_pin_fails_closed(self) -> None:
        self.pinned.write_text("")
        result = run_sign(
            [str(self.artifact), "6.8.0"],
            {**self.env, "ED25519_SIGNING_KEY": self.seed},
            self.tmp,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("no release public key is pinned", result.stderr)

    def test_key_not_matching_the_pin_is_refused(self) -> None:
        other_seed, _ = make_keypair(Path(tempfile.mkdtemp(dir=self.tmp)))
        result = run_sign(
            [str(self.artifact), "6.8.0"],
            {**self.env, "ED25519_SIGNING_KEY": other_seed},
            self.tmp,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not match the pinned release public key", result.stderr)
        self.assertFalse(Path(str(self.artifact) + ".sig.json").exists())

    def test_check_key_accepts_the_pinned_key(self) -> None:
        result = run_sign(["--check-key"], {**self.env, "ED25519_SIGNING_KEY": self.seed}, self.tmp)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_signature_file_matches_verifier_format_and_verifies(self) -> None:
        result = run_sign(
            [str(self.artifact), "6.8.0"],
            {**self.env, "ED25519_SIGNING_KEY": self.seed},
            self.tmp,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        sig = json.loads(Path(str(self.artifact) + ".sig.json").read_text())
        # Fields of crypto::ReleaseSignature in v4/crates/core/src/crypto.rs.
        for field in ("version", "sha256", "signature_b64", "public_key_b64"):
            self.assertIn(field, sig)
        self.assertEqual(sig["public_key_b64"], self.public)
        self.assertEqual(sig["version"], "6.8.0")
        self.assertEqual(sig["artifact"], self.artifact.name)

        # Independent check with openssl against the pinned public key.
        pub_pem = self.tmp / "pinned.pem"
        der = base64.b64decode(self.public)
        # SubjectPublicKeyInfo for Ed25519: 12-byte prefix + 32-byte key.
        spki = bytes.fromhex("302a300506032b6570032100") + der
        spki_file = self.tmp / "pinned.der"
        spki_file.write_bytes(spki)
        openssl("pkey", "-pubin", "-inform", "DER", "-in", str(spki_file), "-out", str(pub_pem))
        sig_bytes = base64.b64decode(sig["signature_b64"])
        sig_file = self.tmp / "check.sig"
        sig_file.write_bytes(sig_bytes)
        verify = subprocess.run(
            ["openssl", "pkeyutl", "-verify", "-pubin", "-inkey", str(pub_pem), "-rawin",
             "-in", str(self.artifact), "-sigfile", str(sig_file)],
            capture_output=True,
            text=True,
        )
        self.assertEqual(verify.returncode, 0, verify.stderr + verify.stdout)

    def test_resign_same_sha_is_logged_idempotent(self) -> None:
        env = {**self.env, "ED25519_SIGNING_KEY": self.seed}
        first = run_sign([str(self.artifact), "6.8.0"], env, self.tmp)
        self.assertEqual(first.returncode, 0, first.stderr)
        second = run_sign([str(self.artifact), "6.8.0"], env, self.tmp)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertIn("Re-sign (idempotent)", second.stdout)

    def test_resign_changed_sha_warns_and_backs_up(self) -> None:
        env = {**self.env, "ED25519_SIGNING_KEY": self.seed}
        first = run_sign([str(self.artifact), "6.8.0"], env, self.tmp)
        self.assertEqual(first.returncode, 0, first.stderr)
        runner_temp = self.tmp / "runner-temp"
        self.artifact.write_bytes(b"changed release bytes\n")
        second = run_sign(
            [str(self.artifact), "6.8.0"],
            {**env, "RUNNER_TEMP": str(runner_temp)},
            self.tmp,
        )
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertIn("Re-sign CHANGED sha256", second.stdout)
        self.assertIn("::warning::", second.stdout)
        backup = runner_temp / (self.artifact.name + ".sig.json.bak")
        self.assertTrue(backup.is_file(), "superseded signature backup missing")

    def test_resign_backup_survives_without_runner_temp(self) -> None:
        env = {**self.env, "ED25519_SIGNING_KEY": self.seed, "TMPDIR": str(self.tmp)}
        env.pop("RUNNER_TEMP", None)
        first = run_sign([str(self.artifact), "6.8.0"], env, self.tmp)
        self.assertEqual(first.returncode, 0, first.stderr)
        previous = Path(str(self.artifact) + ".sig.json").read_text()
        self.artifact.write_bytes(b"changed release bytes\n")
        second = run_sign([str(self.artifact), "6.8.0"], env, self.tmp)
        self.assertEqual(second.returncode, 0, second.stderr)
        match = re.search(r"backed up to ([^)]+)\)", second.stdout)
        self.assertIsNotNone(match, second.stdout)
        self.assertEqual(Path(match.group(1)).read_text(), previous)

    def test_resign_stops_when_the_backup_cannot_be_written(self) -> None:
        env = {**self.env, "ED25519_SIGNING_KEY": self.seed}
        first = run_sign([str(self.artifact), "6.8.0"], env, self.tmp)
        self.assertEqual(first.returncode, 0, first.stderr)
        sig = Path(str(self.artifact) + ".sig.json")
        previous = sig.read_text()
        self.artifact.write_bytes(b"changed release bytes\n")
        blocked = self.tmp / "not-a-dir"
        blocked.write_text("file")
        second = run_sign(
            [str(self.artifact), "6.8.0"], {**env, "RUNNER_TEMP": str(blocked)}, self.tmp
        )
        self.assertNotEqual(second.returncode, 0)
        self.assertEqual(sig.read_text(), previous)

    def test_manifest_is_signed_over_the_verifier_payload(self) -> None:
        sign = run_sign(
            [str(self.artifact), "6.8.0"],
            {**self.env, "ED25519_SIGNING_KEY": self.seed},
            self.tmp,
        )
        self.assertEqual(sign.returncode, 0, sign.stderr)
        sig = json.loads(Path(str(self.artifact) + ".sig.json").read_text())
        manifest = self.tmp / "releases.json"
        fixtures = Path(__file__).resolve().parents[1] / "v4/crates/core/tests/fixtures"
        manifest.write_bytes((fixtures / "manifest-v2.json").read_bytes())
        result = run_sign(["--manifest", str(manifest)], {**self.env, "ED25519_SIGNING_KEY": self.seed}, self.tmp)
        self.assertEqual(result.returncode, 0, result.stderr)
        signed = json.loads(manifest.read_text())
        self.assertNotEqual(signed["manifest_signature"], "")
        self.assertNotIn("GENERATED_BY_CI", signed["manifest_signature"])

        # Verify the shell signature against bytes shared with the Rust test.
        payload_file = self.tmp / "payload.bin"
        payload_file.write_bytes((fixtures / "manifest-v2.payload").read_bytes())
        sig_file = self.tmp / "manifest.sig"
        sig_file.write_bytes(base64.b64decode(signed["manifest_signature"]))
        pub_pem = self.tmp / "pinned.pem"
        spki = bytes.fromhex("302a300506032b6570032100") + base64.b64decode(self.public)
        spki_file = self.tmp / "pinned.der"
        spki_file.write_bytes(spki)
        openssl("pkey", "-pubin", "-inform", "DER", "-in", str(spki_file), "-out", str(pub_pem))
        verify = subprocess.run(
            ["openssl", "pkeyutl", "-verify", "-pubin", "-inkey", str(pub_pem), "-rawin",
             "-in", str(payload_file), "-sigfile", str(sig_file)],
            capture_output=True,
            text=True,
        )
        self.assertEqual(verify.returncode, 0, verify.stderr + verify.stdout)


class ChecksumOrderTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="omnimon-sums-test-"))

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def write_assets(self, names: dict[str, bytes]) -> None:
        for name, body in names.items():
            (self.tmp / name).write_bytes(body)

    def test_checksums_written_before_rename_do_not_verify(self) -> None:
        self.write_assets({"OmniMon_6.8.0_amd64.deb": b"deb bytes"})
        subprocess.run(["bash", str(CHECKSUMS), str(self.tmp)], check=True, capture_output=True)
        (self.tmp / "OmniMon_6.8.0_amd64.deb").rename(self.tmp / "OmniMon-6.8.0-Linux.deb")
        self.assertNotEqual(sha256_check(self.tmp).returncode, 0)

    def test_checksums_written_after_rename_verify(self) -> None:
        self.write_assets({"OmniMon_6.8.0_amd64.deb": b"deb bytes"})
        (self.tmp / "OmniMon_6.8.0_amd64.deb").rename(self.tmp / "OmniMon-6.8.0-Linux.deb")
        result = subprocess.run(["bash", str(CHECKSUMS), str(self.tmp)], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        check = sha256_check(self.tmp)
        self.assertEqual(check.returncode, 0, check.stdout + check.stderr)
        self.assertIn("OmniMon-6.8.0-Linux.deb: OK", check.stdout)

    def test_checksums_skip_meta_files(self) -> None:
        self.write_assets({
            "OmniMon-6.8.0-Linux.deb": b"deb bytes",
            "OmniMon-6.8.0-Linux.deb.sig.json": b"{}",
            "releases.json": b"{}",
        })
        subprocess.run(["bash", str(CHECKSUMS), str(self.tmp)], check=True, capture_output=True)
        listed = (self.tmp / "SHA256SUMS.txt").read_text()
        self.assertIn("OmniMon-6.8.0-Linux.deb", listed)
        self.assertNotIn("sig.json", listed)
        self.assertNotIn("releases.json", listed)

    def test_checksums_sorted_byte_order_regardless_of_locale(self) -> None:
        # LC_ALL=C order: 10.deb < 2.deb < B.deb < a.deb. Under en_US
        # collation a.deb would sort before B.deb; the script pins C (#151).
        self.write_assets({"a.deb": b"a", "B.deb": b"B", "10.deb": b"1", "2.deb": b"2"})
        env = {**os.environ, "LC_ALL": "en_US.UTF-8"}
        result = subprocess.run(
            ["bash", str(CHECKSUMS), str(self.tmp)], capture_output=True, text=True, env=env
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        names = [line.split()[-1] for line in (self.tmp / "SHA256SUMS.txt").read_text().splitlines()]
        self.assertEqual(names, ["10.deb", "2.deb", "B.deb", "a.deb"])

    def test_checksums_refuse_an_empty_directory(self) -> None:
        result = subprocess.run(["bash", str(CHECKSUMS), str(self.tmp)], capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)


class AssetCompletenessTests(unittest.TestCase):
    FULL = [
        "OmniMon-6.8.0-macOS-Universal.dmg", "OmniMon-6.8.0-Windows.msi",
        "OmniMon-6.8.0-Linux.AppImage", "OmniMon-6.8.0-Linux.deb", "OmniMon-6.8.0-Linux.rpm",
    ]

    def names(self, names: list[str]) -> subprocess.CompletedProcess:
        return subprocess.run(
            ["bash", str(ASSETS), "check-names"],
            input="\n".join(names) + "\n",
            capture_output=True,
            text=True,
        )

    def with_sigs(self, binaries: list[str]) -> list[str]:
        out = list(binaries)
        out += [b + ".sig.json" for b in binaries]
        out += ["SHA256SUMS.txt", "releases.json"]
        return out

    def test_complete_set_passes(self) -> None:
        self.assertEqual(self.names(self.with_sigs(self.FULL)).returncode, 0)

    def test_missing_platform_binary_blocks_publication(self) -> None:
        partial = [n for n in self.FULL if not n.endswith(".rpm")]
        result = self.names(self.with_sigs(partial))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(".rpm", result.stderr)

    def test_orphan_signature_blocks_publication(self) -> None:
        names = self.with_sigs(self.FULL) + ["OmniMon-9.9.9-Linux.deb.sig.json"]
        result = self.names(names)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("orphan signature", result.stderr)
        self.assertIn("OmniMon-9.9.9-Linux.deb", result.stderr)

    def test_duplicate_asset_blocks_publication(self) -> None:
        names = self.with_sigs(self.FULL) + [self.FULL[0]]
        result = self.names(names)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("duplicate", result.stderr)

    def test_binary_without_signature_blocks_publication(self) -> None:
        names = self.with_sigs(self.FULL)
        names.remove("OmniMon-6.8.0-Windows.msi.sig.json")
        result = self.names(names)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("OmniMon-6.8.0-Windows.msi has no .sig.json", result.stderr)


class SignatureVerificationTests(unittest.TestCase):
    FULL = [
        "OmniMon-6.8.0-macOS-Universal.dmg", "OmniMon-6.8.0-Windows.msi",
        "OmniMon-6.8.0-Linux.AppImage", "OmniMon-6.8.0-Linux.deb", "OmniMon-6.8.0-Linux.rpm",
    ]

    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="omnimon-verify-test-"))
        self.release_dir = self.tmp / "release"
        self.release_dir.mkdir()
        self.seed, self.public = make_keypair(self.tmp)
        self.pinned = self.tmp / "release-signing.pub"
        self.pinned.write_text(self.public + "\n", encoding="utf-8")
        self.env = {
            "ED25519_SIGNING_KEY": self.seed,
            "RELEASE_PINNED_PUBKEY_FILE": str(self.pinned),
        }
        self._build_signed_release(self.release_dir, self.seed, self.pinned)

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _build_signed_release(self, target: Path, seed: str, pinned: Path) -> None:
        env = {"ED25519_SIGNING_KEY": seed, "RELEASE_PINNED_PUBKEY_FILE": str(pinned)}
        for name in self.FULL:
            (target / name).write_bytes(f"binary-bytes:{name}\n".encode("utf-8"))
        subprocess.run(["bash", str(CHECKSUMS), str(target)], check=True, capture_output=True)
        artifacts = []
        for name in sorted(self.FULL):
            res = run_sign([name, "6.8.0"], env, target)
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            sig = json.loads((target / f"{name}.sig.json").read_text(encoding="utf-8"))
            artifacts.append({
                "filename": name,
                "platform": "linux",
                "arch": "x86_64",
                "sha256": sig["sha256"],
                "signature_b64": sig["signature_b64"],
                "size_bytes": (target / name).stat().st_size,
            })
        manifest = {
            "schema_version": 2,
            "version": "6.8.0",
            "date": "2026-12-23",
            "artifacts": artifacts,
            "manifest_signature": "",
        }
        (target / "releases.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
        res = run_sign(["--manifest", "releases.json"], env, target)
        self.assertEqual(res.returncode, 0, res.stderr + res.stdout)

    def _run_verify(self, directory: Path | None = None, pinned: Path | None = None) -> subprocess.CompletedProcess:
        env = dict(os.environ)
        env["RELEASE_PINNED_PUBKEY_FILE"] = str(pinned or self.pinned)
        return subprocess.run(
            ["bash", str(ASSETS), "verify-dir", str(directory or self.release_dir)],
            env=env,
            capture_output=True,
            text=True,
        )

    def test_valid_signed_release_passes_verification(self) -> None:
        res = self._run_verify()
        self.assertEqual(res.returncode, 0, res.stderr + res.stdout)

    def test_signature_from_other_key_is_rejected(self) -> None:
        other_dir = self.tmp / "other-key"
        other_dir.mkdir()
        other_seed, other_pub = make_keypair(other_dir)
        other_pinned = other_dir / "other.pub"
        other_pinned.write_text(other_pub + "\n", encoding="utf-8")
        forged_dir = self.tmp / "forged-release"
        forged_dir.mkdir()
        self._build_signed_release(forged_dir, other_seed, other_pinned)

        res = self._run_verify(forged_dir, pinned=self.pinned)
        self.assertNotEqual(res.returncode, 0, "signature made by another key must fail")
        self.assertIn("pinned release key", res.stderr)

    def test_one_altered_byte_in_artifact_signature_is_rejected(self) -> None:
        sig_path = self.release_dir / f"{self.FULL[0]}.sig.json"
        sig = json.loads(sig_path.read_text(encoding="utf-8"))
        raw = bytearray(base64.b64decode(sig["signature_b64"]))
        raw[0] ^= 0x01
        sig["signature_b64"] = base64.b64encode(bytes(raw)).decode("ascii")
        sig_path.write_text(json.dumps(sig, indent=2), encoding="utf-8")

        res = self._run_verify()
        self.assertNotEqual(res.returncode, 0, "altered signature byte must fail")
        self.assertIn("verification failed", res.stderr)

    def test_one_altered_byte_in_binary_is_rejected_even_with_updated_sha256(self) -> None:
        import hashlib
        bin_path = self.release_dir / self.FULL[0]
        data = bytearray(bin_path.read_bytes())
        data[0] ^= 0x01
        bin_path.write_bytes(bytes(data))
        new_sha = hashlib.sha256(bytes(data)).hexdigest()

        # Tamper with both .sig.json sha256 and SHA256SUMS.txt while keeping signature_b64.
        sig_path = self.release_dir / f"{self.FULL[0]}.sig.json"
        sig = json.loads(sig_path.read_text(encoding="utf-8"))
        sig["sha256"] = new_sha
        sig_path.write_text(json.dumps(sig, indent=2), encoding="utf-8")
        subprocess.run(["bash", str(CHECKSUMS), str(self.release_dir)], check=True, capture_output=True)

        res = self._run_verify()
        self.assertNotEqual(res.returncode, 0, "altered binary byte must fail signature verification")
        self.assertIn("verification failed", res.stderr)

    def test_one_altered_byte_in_manifest_signature_is_rejected(self) -> None:
        manifest_path = self.release_dir / "releases.json"
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        raw = bytearray(base64.b64decode(manifest["manifest_signature"]))
        raw[-1] ^= 0x01
        manifest["manifest_signature"] = base64.b64encode(bytes(raw)).decode("ascii")
        manifest_path.write_text(json.dumps(manifest, indent=2), encoding="utf-8")

        res = self._run_verify()
        self.assertNotEqual(res.returncode, 0, "altered manifest signature byte must fail")
        self.assertIn("releases.json", res.stderr)

    def test_publish_refuses_to_flip_draft_on_corrupt_signature(self) -> None:
        # Corrupt one signature byte and ensure `publish` never calls PATCH draft=false.
        sig_path = self.release_dir / f"{self.FULL[0]}.sig.json"
        sig = json.loads(sig_path.read_text(encoding="utf-8"))
        raw = bytearray(base64.b64decode(sig["signature_b64"]))
        raw[10] ^= 0x01
        sig["signature_b64"] = base64.b64encode(bytes(raw)).decode("ascii")
        sig_path.write_text(json.dumps(sig, indent=2), encoding="utf-8")

        bin_dir = self.tmp / "fake-bin"
        bin_dir.mkdir()
        log_file = self.tmp / "gh.log"
        fake_gh = bin_dir / "gh"
        assets = sorted(p.name for p in self.release_dir.iterdir() if p.is_file())
        fake_gh.write_text(
            "#!/usr/bin/env python3\n"
            "import json, subprocess, sys\n"
            "from pathlib import Path\n"
            f"log = Path({str(log_file)!r})\n"
            f"rdir = Path({str(self.release_dir)!r})\n"
            f"names = {assets!r}\n"
            "args = sys.argv[1:]\n"
            "with log.open('a') as f: f.write(' '.join(args) + '\\n')\n"
            "if 'PATCH' in args:\n"
            "    sys.exit(0)\n"
            "path = next(a for a in args if 'repos/' in a)\n"
            "if '/assets/' in path:\n"
            "    idx = int(path.rsplit('/', 1)[-1])\n"
            "    sys.stdout.buffer.write((rdir / names[idx - 1]).read_bytes())\n"
            "elif path.endswith('/releases'):\n"
            "    state = [{'id': 42, 'draft': True, 'tag_name': 'v6.8.0'}]\n"
            "    sys.exit(subprocess.run(['jq', '-r', args[args.index('--jq') + 1]], input=json.dumps(state), text=True).returncode)\n"
            "elif path.endswith('/releases/42'):\n"
            "    body = {'id': 42, 'draft': True, 'tag_name': 'v6.8.0', 'assets': [{'id': i, 'name': n, 'created_at': '2026-12-23T00:00:00Z'} for i, n in enumerate(names, 1)]}\n"
            "    sys.exit(subprocess.run(['jq', '-r', args[args.index('--jq') + 1]], input=json.dumps(body), text=True).returncode)\n"
            "else:\n"
            "    sys.exit(2)\n",
            encoding="utf-8",
        )
        fake_gh.chmod(0o755)
        env = dict(os.environ)
        env["PATH"] = f"{bin_dir}:{env['PATH']}"
        env["REPO"] = "CAPDESIS/omnimon"
        env["RELEASE_PINNED_PUBKEY_FILE"] = str(self.pinned)

        res = subprocess.run(["bash", str(ASSETS), "publish", "v6.8.0"], env=env, capture_output=True, text=True)
        self.assertNotEqual(res.returncode, 0, "publish must refuse corrupt signature")
        self.assertNotIn("PATCH", log_file.read_text(encoding="utf-8"))
        self.assertIn("verification failed", res.stderr)


class PublishedReleaseSafetyTests(unittest.TestCase):
    """Runs release-assets.sh against a fake `gh` that logs every write (#151)."""

    FAKE_GH = """#!/usr/bin/env python3
import json, os, subprocess, sys
from pathlib import Path
args = sys.argv[1:]
state = json.load(open(os.environ["FAKE_GH_STATE"]))
method = "GET"
for flag in ("-X", "--method"):
    if flag in args:
        method = args[args.index(flag) + 1]
path = next(a for a in args if "repos/" in a)
if method != "GET":
    with open(os.environ["FAKE_GH_LOG"], "a") as f:
        f.write(method + " " + path + "\\n")
    sys.exit(0)
if "/assets/" in path:
    aid = int(path.rsplit("/", 1)[-1])
    name = next(a["name"] for r in state for a in r["assets"] if a["id"] == aid)
    sys.stdout.buffer.write((Path(os.environ["FAKE_GH_ASSETS_DIR"]) / name).read_bytes())
    sys.exit(0)
tail = path.split("/releases", 1)[1].strip("/")
body = state if not tail else next(r for r in state if str(r["id"]) == tail)
sys.exit(subprocess.run(["jq", "-r", args[args.index("--jq") + 1]], input=json.dumps(body), text=True).returncode)
"""

    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="omnimon-gh-"))
        gh = self.tmp / "gh"
        gh.write_text(self.FAKE_GH)
        gh.chmod(0o755)
        self.log = self.tmp / "writes.log"

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def release(self, rid: int, draft: bool, names: list[str] | None = None) -> dict:
        if names is None:
            full = AssetCompletenessTests.FULL
            names = full + [n + ".sig.json" for n in full] + ["SHA256SUMS.txt", "releases.json"]
        assets = [
            {"id": rid * 100 + i, "name": n, "created_at": "2026-12-23T00:00:00Z"}
            for i, n in enumerate(names)
        ]
        return {"id": rid, "draft": draft, "tag_name": "v6.8.0", "assets": assets}

    def run_assets(self, state: list[dict], *args: str, extra_env: dict[str, str] | None = None) -> tuple[subprocess.CompletedProcess, str]:
        (self.tmp / "state.json").write_text(json.dumps(state))
        self.log.write_text("")
        env = {
            **os.environ,
            "PATH": f"{self.tmp}{os.pathsep}{os.environ['PATH']}",
            "REPO": "o/r",
            "FAKE_GH_STATE": str(self.tmp / "state.json"),
            "FAKE_GH_LOG": str(self.log),
        }
        if extra_env:
            env.update(extra_env)
        result = subprocess.run(["bash", str(ASSETS), *args], capture_output=True, text=True, env=env)
        return result, self.log.read_text()

    def test_complete_draft_is_published(self) -> None:
        rdir = self.tmp / "signed-release"
        rdir.mkdir()
        seed, pub = make_keypair(self.tmp)
        pinned = self.tmp / "pinned.pub"
        pinned.write_text(pub + "\n", encoding="utf-8")
        senv = {"ED25519_SIGNING_KEY": seed, "RELEASE_PINNED_PUBKEY_FILE": str(pinned)}
        for name in AssetCompletenessTests.FULL:
            (rdir / name).write_bytes(f"bytes:{name}\n".encode("utf-8"))
        subprocess.run(["bash", str(CHECKSUMS), str(rdir)], check=True, capture_output=True)
        artifacts = []
        for name in sorted(AssetCompletenessTests.FULL):
            res = run_sign([name, "6.8.0"], senv, rdir)
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            sig = json.loads((rdir / f"{name}.sig.json").read_text(encoding="utf-8"))
            artifacts.append({
                "filename": name,
                "platform": "linux",
                "arch": "x86_64",
                "sha256": sig["sha256"],
                "signature_b64": sig["signature_b64"],
                "size_bytes": (rdir / name).stat().st_size,
            })
        manifest = {
            "schema_version": 2,
            "version": "6.8.0",
            "date": "2026-12-23",
            "artifacts": artifacts,
            "manifest_signature": "",
        }
        (rdir / "releases.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
        res = run_sign(["--manifest", "releases.json"], senv, rdir)
        self.assertEqual(res.returncode, 0, res.stderr + res.stdout)

        result, writes = self.run_assets(
            [self.release(1, True)],
            "publish",
            "v6.8.0",
            extra_env={"FAKE_GH_ASSETS_DIR": str(rdir), "RELEASE_PINNED_PUBKEY_FILE": str(pinned)},
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(writes, "PATCH repos/o/r/releases/1\n")

    def test_draft_without_a_signature_is_not_published(self) -> None:
        names = [a["name"] for a in self.release(1, True)["assets"]]
        names.remove("OmniMon-6.8.0-Linux.deb.sig.json")
        result, writes = self.run_assets([self.release(1, True, names)], "publish", "v6.8.0")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(writes, "")

    def test_published_release_is_never_written(self) -> None:
        payload = self.tmp / "SHA256SUMS.txt"
        payload.write_text("x")
        for args in (("publish", "v6.8.0"), ("upload", "v6.8.0", str(payload)), ("assert-draft", "v6.8.0")):
            with self.subTest(command=args[0]):
                result, writes = self.run_assets([self.release(1, False)], *args)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("not a draft", result.stderr)
                self.assertEqual(writes, "")

    def test_draft_upload_replaces_the_same_name(self) -> None:
        payload = self.tmp / "SHA256SUMS.txt"
        payload.write_text("x")
        result, writes = self.run_assets([self.release(1, True)], "upload", "v6.8.0", str(payload))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([line.split()[0] for line in writes.splitlines()], ["DELETE", "POST"])

    def test_assert_unpublished_stops_a_rerun_of_a_published_tag(self) -> None:
        for state, ok in (([], True), ([self.release(1, True)], True),
                          ([self.release(1, False)], False),
                          ([self.release(1, False), self.release(2, True)], False)):
            with self.subTest(state=[r["draft"] for r in state]):
                result, _ = self.run_assets(state, "assert-unpublished", "v6.8.0")
                self.assertEqual(result.returncode == 0, ok, result.stderr)

    def test_duplicate_runbook_never_suggests_deleting_by_tag(self) -> None:
        # `gh release delete <tag>` can resolve to the published release, and
        # --cleanup-tag also drops the tag.
        for state in ([self.release(1, False), self.release(2, True)],
                      [self.release(1, True), self.release(2, True)]):
            result, writes = self.run_assets(state, "publish", "v6.8.0")
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn("gh release delete", result.stderr)
            self.assertNotIn("--cleanup-tag", result.stderr)
            self.assertIn("id 2 draft=true", result.stderr)
            self.assertEqual(writes, "")


class InstallerChecksumTests(unittest.TestCase):
    """Runs verify_artifact from install-web.sh on a local checksum file (#152)."""

    NAME = "OmniMon Test.dmg"

    def verify(self, sums: str) -> subprocess.CompletedProcess:
        text = (ROOT / "scripts" / "install-web.sh").read_text()
        body = re.search(r"^verify_artifact\(\) \{\n.*?^\}\n", text, re.S | re.M)
        self.assertIsNotNone(body)
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, self.NAME).write_bytes(b"dmg")
            Path(tmp, "published").write_text(sums)
            script = (
                "set -euo pipefail\n"
                'info() { echo "$1"; }\n'
                'error() { echo "Error: $1" >&2; exit 1; }\n'
                "get_asset_url() { echo http://unused; }\n"
                'curl() { cp "$TMPDIR_INSTALL/published" "$3"; }\n'
                + body.group(0)
                + 'verify_artifact "$TMPDIR_INSTALL/$1"\n'
            )
            return subprocess.run(
                ["bash", "-c", script, "bash", self.NAME],
                capture_output=True, text=True, env={**os.environ, "TMPDIR_INSTALL": tmp},
            )

    def test_only_the_exact_hash_is_accepted(self) -> None:
        good = hashlib.sha256(b"dmg").hexdigest()
        for sums in (f"{good}  {self.NAME}\n", f"{good.upper()} *{self.NAME}\n"):
            result = self.verify(sums)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("Checksum OK", result.stdout)

    def test_bad_entries_are_refused_with_a_message(self) -> None:
        good = hashlib.sha256(b"dmg").hexdigest()
        cases = {
            "mismatch": f"{'0' * 64}  {self.NAME}\n",
            "empty hash": f"  {self.NAME}\n",
            "short hash": f"{good[:10]}  {self.NAME}\n",
            "no entry": f"{good}  other.dmg\n",
            "empty file": "",
            "two entries": f"{good}  {self.NAME}\n" * 2,
        }
        for label, sums in cases.items():
            with self.subTest(case=label):
                result = self.verify(sums)
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn("Checksum OK", result.stdout)
                self.assertIn("Error:", result.stderr)


class InstallerEndToEndTests(unittest.TestCase):
    """Runs the whole install-web.sh with stubbed system commands (#141).

    PATH holds only the listed tools, so jq can really be absent.
    """

    TOOLS = ("bash", "awk", "cat", "cp", "grep", "head", "mktemp", "rm", "sed", "tr")
    LINUX = ["OmniMon-6.8.2-Linux.deb.sig.json", "OmniMon-6.8.2-Linux.deb"]

    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="omnimon-installer-"))
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        for tool in self.TOOLS:
            (self.bin / tool).symlink_to(shutil.which(tool))
        self.stub("sha256sum", f'"{shutil.which("openssl")}" dgst -sha256 -r "$1"')
        self.stub("sudo", '"$@"')
        self.stub("curl", """
out=""
while [ $# -gt 0 ]; do case "$1" in -o) out="$2"; shift ;; http*) url="$1" ;; esac; shift; done
case "$url" in
  */releases/latest) cat "$FIX/release.json" ;;
  */SHA256SUMS.txt) cp "$FIX/sums" "$out" ;;
  *) printf payload > "$out" ;;
esac""")

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def stub(self, name: str, body: str) -> None:
        path = self.bin / name
        path.write_text("#!/bin/bash\n" + body + "\n")
        path.chmod(0o755)

    def install(self, assets: list[str], *args: str, system: str = "Linux", arch: str = "x86_64",
                jq: bool = True, release: str | None = None, digest: str | None = None
                ) -> subprocess.CompletedProcess:
        self.stub("uname", f'[ "$1" = -s ] && echo {system} || echo {arch}')
        (self.bin / "jq").unlink(missing_ok=True)
        if jq:
            (self.bin / "jq").symlink_to(shutil.which("jq"))
        base = "https://github.com/CAPDESIS/omnimon/releases/download/v6.8.2/"
        body = {
            "tag_name": "v6.8.2",
            "assets": [{"browser_download_url": base + n} for n in assets + ["SHA256SUMS.txt"]],
        }
        (self.tmp / "release.json").write_text(release if release is not None else json.dumps(body))
        digest = digest or hashlib.sha256(b"payload").hexdigest()
        (self.tmp / "sums").write_text(
            "".join(f"{digest}  {n}\n" for n in assets if not n.endswith(".sig.json"))
        )
        env = {"PATH": str(self.bin), "HOME": str(self.tmp), "TMPDIR": str(self.tmp),
               "FIX": str(self.tmp), "LOG": str(self.tmp / "log")}
        return subprocess.run(
            ["bash", str(ROOT / "scripts" / "install-web.sh"), *args],
            capture_output=True, text=True, env=env,
        )

    def test_picks_the_installer_and_never_its_signature(self) -> None:
        cases = (
            ("Linux", "x86_64", self.LINUX, "OmniMon-6.8.2-Linux.deb"),
            ("Darwin", "arm64", ["x-Apple-Silicon.dmg.sig.json", "x-x86_64.dmg", "x-Apple-Silicon.dmg"],
             "x-Apple-Silicon.dmg"),
            ("Darwin", "x86_64", ["x-Apple-Silicon.dmg", "x-x86_64.dmg"], "x-x86_64.dmg"),
            ("Darwin", "arm64", ["x-Universal.dmg.sig.json", "x-Universal.dmg"], "x-Universal.dmg"),
        )
        for system, arch, assets, expected in cases:
            for jq in (True, False):
                with self.subTest(system=system, arch=arch, jq=jq):
                    result = self.install(assets, "--dry-run", system=system, arch=arch, jq=jq)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertIn(f"Checksum OK: {expected}\n", re.sub(r"\x1b\[[0-9;]*m", "", result.stdout))

    def test_hash_is_still_checked_without_jq(self) -> None:
        for jq in (True, False):
            with self.subTest(jq=jq):
                result = self.install(self.LINUX, "--dry-run", jq=jq, digest="0" * 64)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("SHA256 mismatch", result.stderr)

    def test_unreadable_release_info_fails_with_a_message(self) -> None:
        for release in ("not json", "{}"):
            for jq in (True, False):
                with self.subTest(release=release, jq=jq):
                    result = self.install([], "--dry-run", jq=jq, release=release)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("Could not parse release tag", result.stderr)

    def test_deb_is_retried_after_dependencies_and_failure_is_reported(self) -> None:
        self.stub("apt-get", "exit 0")
        self.stub("dpkg", 'echo x >> "$LOG"; [ "$(grep -c x "$LOG")" -ge 2 ]')
        result = self.install(self.LINUX)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.stub("dpkg", "exit 1")
        result = self.install(self.LINUX)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Error:", result.stderr)
        self.assertNotIn("installed successfully", result.stdout)

    def test_windows_runs_msiexec_before_the_download_is_removed(self) -> None:
        # MSYS rewrites a bare /i or /c into a drive path, and a detached
        # installer would outlive the temporary directory.
        self.stub("cygpath", 'echo "WIN:$2"')
        self.stub("cmd.exe", 'echo "cmd $*" >> "$LOG"')
        self.stub("msiexec", 'echo "$MSYS2_ARG_CONV_EXCL $1 $2" >> "$LOG"; [ -f "${2#WIN:}" ]')
        result = self.install(["OmniMon-6.8.2-Windows.msi"], system="MINGW64_NT-10.0")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertRegex((self.tmp / "log").read_text(), r"^\* /i WIN:.*OmniMon-6\.8\.2-Windows\.msi\n$")
        self.stub("msiexec", "exit 66")
        result = self.install(["OmniMon-6.8.2-Windows.msi"], system="MINGW64_NT-10.0")
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("Complete!", result.stdout)


@unittest.skipIf(yaml is None, "PyYAML is required to extract the manifest generator")
class ManifestGenerationTests(unittest.TestCase):
    """Executes the inline manifest generator from omnimon-ci.yml (#151).

    The generator classifies platform/arch by substring and used to emit
    "unknown" silently; it must now fail closed on unclassifiable names,
    non-semver VERSION, duplicate artifacts and orphan signatures.
    """

    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="omnimon-manifest-gen-"))
        doc = yaml.safe_load(WORKFLOW.read_text())
        steps = doc["jobs"]["sign-release"]["steps"]
        run_block = next(
            s["run"] for s in steps if s.get("name") == "Generate and sign the releases.json manifest"
        )
        code = run_block.split("<<'PY'\n", 1)[1].split("\nPY", 1)[0]
        self.generator = self.tmp / "gen.py"
        self.generator.write_text(code)

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def write_artifact_with_sig(self, name: str) -> None:
        (self.tmp / name).write_bytes(b"artifact bytes\n")
        sig = {
            "artifact": name,
            "sha256": "0" * 64,
            "signature_b64": "AAAA",
        }
        (self.tmp / (name + ".sig.json")).write_text(json.dumps(sig))

    def run_generator(self, version: str = "6.8.0") -> subprocess.CompletedProcess:
        env = {**os.environ, "VERSION": version, "DATE": "2026-12-23"}
        return subprocess.run(
            ["python3", str(self.generator)], cwd=self.tmp, env=env,
            capture_output=True, text=True,
        )

    def test_valid_artifact_generates_classified_manifest(self) -> None:
        self.write_artifact_with_sig("OmniMon-6.8.0-macOS-Universal.dmg")
        result = self.run_generator()
        self.assertEqual(result.returncode, 0, result.stderr)
        manifest = json.loads((self.tmp / "releases.json").read_text())
        self.assertEqual(manifest["artifacts"][0]["platform"], "macos")
        self.assertEqual(manifest["artifacts"][0]["arch"], "universal")

    def test_every_published_asset_name_is_classified(self) -> None:
        # The names rename-assets really publishes carry no arch for Linux and
        # Windows. Rejecting them would block every release.
        expected = {
            "OmniMon-6.8.0-macOS-Universal.dmg": ("macos", "universal"),
            "OmniMon-6.8.0-macOS-Apple-Silicon.dmg": ("macos", "aarch64"),
            "OmniMon-6.8.0-Linux.AppImage": ("linux", "x86_64"),
            "OmniMon-6.8.0-Linux.deb": ("linux", "x86_64"),
            "OmniMon-6.8.0-Linux.rpm": ("linux", "x86_64"),
            "OmniMon-6.8.0-Windows.msi": ("windows", "x86_64"),
        }
        renamed = set(re.findall(r'NEW_NAME="OmniMon-\$\{TAG#v\}(-[^"]+)"', WORKFLOW.read_text()))
        self.assertEqual({"OmniMon-6.8.0" + suffix for suffix in renamed}, set(expected))
        for name in expected:
            self.write_artifact_with_sig(name)
        result = self.run_generator()
        self.assertEqual(result.returncode, 0, result.stderr)
        manifest = json.loads((self.tmp / "releases.json").read_text())
        self.assertEqual(
            {a["filename"]: (a["platform"], a["arch"]) for a in manifest["artifacts"]}, expected
        )

    def test_unknown_arch_fails_closed(self) -> None:
        self.write_artifact_with_sig("OmniMon-6.8.0-Linux-riscv64.deb")
        result = self.run_generator()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("cannot classify arch", result.stderr)

    def test_semver_prerelease_with_build_metadata_is_accepted(self) -> None:
        self.write_artifact_with_sig("OmniMon-7.0.0-rc.1+b5-macOS-Universal.dmg")
        result = self.run_generator(version="7.0.0-rc.1+b5")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_unclassifiable_platform_fails_closed(self) -> None:
        self.write_artifact_with_sig("Mystery-6.8.0.bin")
        result = self.run_generator()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("cannot classify platform", result.stderr)

    def test_non_semver_version_fails_closed(self) -> None:
        self.write_artifact_with_sig("OmniMon-6.8.0-macOS-Universal.dmg")
        result = self.run_generator(version="6.8")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("not semver", result.stderr)

    def test_orphan_signature_fails_closed(self) -> None:
        sig = {"artifact": "Ghost-6.8.0-Linux.deb", "sha256": "0" * 64, "signature_b64": "AAAA"}
        (self.tmp / "Ghost-6.8.0-Linux.deb.sig.json").write_text(json.dumps(sig))
        self.write_artifact_with_sig("OmniMon-6.8.0-macOS-Universal.dmg")
        result = self.run_generator()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("orphan signature", result.stderr)

    def test_manifest_declares_cache_policy_h8(self) -> None:
        # #160 H8: the serving policy for the signed manifest must be
        # published without breaking published clients. releases.json is
        # deserialized by released builds with deny_unknown_fields
        # (crates/core/src/crypto.rs ReleaseManifest), so the policy rides
        # in a SEPARATE sidecar (releases.cache.json), never inside the
        # signed manifest. The sidecar must declare: short updater
        # max-age + stale-while-revalidate (a stale manifest delays every
        # update), ETag from the manifest content sha256 (unchanged polls
        # answer 304), and immutable versioned manifest/artifacts.
        self.write_artifact_with_sig("OmniMon-6.8.0-macOS-Universal.dmg")
        result = self.run_generator()
        self.assertEqual(result.returncode, 0, result.stderr)
        manifest = json.loads((self.tmp / "releases.json").read_text())
        self.assertNotIn(
            "cache_policy", manifest,
            "signed manifest must stay compatible with published clients",
        )
        policy = json.loads((self.tmp / "releases.cache.json").read_text())
        self.assertEqual(policy["updater_max_age_seconds"], 60)
        self.assertEqual(policy["updater_stale_while_revalidate_seconds"], 300)
        self.assertEqual(policy["updater_etag"], "sha256-of-manifest-content")
        self.assertEqual(policy["manifest_cache"], "immutable-per-version")
        self.assertEqual(policy["artifact_cache"], "immutable")


class ExampleManifestTests(unittest.TestCase):
    """The only committed manifest is an example, and it says so by its name.

    The real, signed releases.json is generated and attached to each GitHub
    Release by omnimon-ci.yml and is never committed. A committed file named
    releases.json full of PLACEHOLDER_ hashes (v4/releases.json, 6.0.1) looked
    like a real manifest to anyone browsing the tree.
    """

    EXAMPLE = ROOT / "v4" / "releases.example.json"

    def tracked_files(self) -> list[str]:
        listing = subprocess.run(
            ["git", "-C", str(ROOT), "ls-files", "-z"],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(listing.returncode, 0, listing.stderr)
        return [path for path in listing.stdout.split("\0") if path]

    def test_no_manifest_named_releases_json_is_committed(self) -> None:
        tracked = self.tracked_files()
        self.assertGreater(len(tracked), 0)
        offenders = [p for p in tracked if p.split("/")[-1] == "releases.json"]
        self.assertEqual(offenders, [])

    def test_example_manifest_holds_only_placeholders(self) -> None:
        manifest = json.loads(self.EXAMPLE.read_text(encoding="utf-8"))
        self.assertTrue(manifest["manifest_signature"].startswith("PLACEHOLDER_"))
        self.assertGreater(len(manifest["artifacts"]), 0)
        for artifact in manifest["artifacts"]:
            self.assertTrue(artifact["sha256"].startswith("PLACEHOLDER_"), artifact)
            self.assertTrue(artifact["signature_b64"].startswith("PLACEHOLDER_"), artifact)
            self.assertEqual(artifact["size_bytes"], 0, artifact)


if __name__ == "__main__":
    unittest.main()
