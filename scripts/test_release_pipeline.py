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
import json
import os
import re
import shutil
import subprocess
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

    def test_push_to_main_runs_validation_and_no_tag_trigger(self) -> None:
        self.assertIn("push", self.triggers)
        self.assertEqual(self.triggers["push"].get("branches"), ["main"])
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
        self.assertEqual({leg["os"] for leg in legs}, {"macos-latest", "windows-latest"})
        self.assertIn("lint", self.needs("compile-check-other-os"))
        runs = [str(s.get("run", "")).strip() for s in job["steps"]]
        self.assertIn("cargo clippy --workspace --all-targets -- -D warnings", runs)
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
        for step in job.get("steps", []):
            self.assertNotIn("continue-on-error", step, str(step.get("name")))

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
