#!/usr/bin/env python3
"""Check documented release keys and browser support against source."""
import base64
import json
import os
import plistlib
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

def read(path):
    return (ROOT / path).read_text(encoding="utf-8")

def generate_release_notes():
    """Run the generator in a throwaway repository and return what it writes."""
    script = ROOT / ".github" / "scripts" / "generate_release_notes.sh"
    env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    with tempfile.TemporaryDirectory() as workdir:
        def run(*command):
            subprocess.run(command, cwd=workdir, env=env, check=True, capture_output=True)

        run("git", "init", "-q")
        run("git", "-c", "user.name=t", "-c", "user.email=t@example.invalid",
            "commit", "-q", "--allow-empty", "-m", "initial")
        run("bash", str(script))
        return (Path(workdir) / "RELEASE_NOTES.md").read_text(encoding="utf-8")

# Enough of the cask DSL to load distribution/homebrew/omnimon.rb without Homebrew.
CASK_STUB = """
require "json"
$stanzas = {}
def method_missing(name, *args, **options)
  $stanzas[name] = options.empty? ? args.first : options
end
def version(value = nil)
  value ? @version = value : @version
end
def cask(_token) = yield
load ARGV.fetch(0)
puts JSON.generate($stanzas)
"""

def cask_stanzas():
    """Return the stanzas the cask declares, as Ruby evaluates them."""
    out = subprocess.run(
        ["ruby", "-e", CASK_STUB, str(ROOT / "distribution" / "homebrew" / "omnimon.rb")],
        check=True, capture_output=True, text=True,
    )
    return json.loads(out.stdout)

def install_memory_guard():
    """Run the real installer on a throwaway HOME.

    Returns the files and OmniMon folders it leaves and the launchd label it loads.
    """
    with tempfile.TemporaryDirectory() as work:
        work = Path(work)
        tools, stubs, home = work / "tools", work / "bin", work / "home"
        for directory in (tools, stubs, home):
            directory.mkdir()
        shutil.copy(ROOT / "tools" / "macos-memory-guard" / "install-memory-guard.sh", tools)
        # Stand-ins: the installer only self-tests and queries the guard, and
        # must never reach the launchctl of the machine running this test.
        (tools / "memory-guard.sh").write_text("#!/bin/bash\necho daemon=running\n")
        (stubs / "launchctl").write_text("#!/bin/sh\nexit 0\n")
        (stubs / "launchctl").chmod(0o755)
        subprocess.run(
            ["bash", str(tools / "install-memory-guard.sh")],
            env={"HOME": str(home), "PATH": f"{stubs}:/usr/bin:/bin"},
            check=True, capture_output=True,
        )
        left = {
            "~/" + path.relative_to(home).as_posix()
            for path in home.rglob("*")
            if path.is_symlink() or path.is_file() or "omnimon" in path.name
        }
        (plist,) = (home / "Library" / "LaunchAgents").glob("*.plist")
        return left, plistlib.loads(plist.read_bytes())["Label"]

class DocumentationContracts(unittest.TestCase):
    def test_release_keys(self):
        doc = read("v4/docs/RELEASE_SIGNING.md")
        security = read("v4/docs/SECURITY_KEYS.md")
        core = read("v4/crates/core/src/crypto.rs")
        signer = read("scripts/sign-release.sh")
        match = re.search(r'RELEASE_SIGNING_PUBLIC_KEY_B64: &str = include_str!\("([^"]+\.pub)"\)', core)
        self.assertIsNotNone(match)
        key_path = Path("v4/crates/core/src") / match.group(1)
        encoded = read(key_path).strip()
        decoded = base64.b64decode(encoded, validate=True)
        self.assertEqual(len(decoded), 32)
        self.assertEqual(base64.b64encode(decoded).decode(), encoded)
        self.assertIn(key_path.as_posix(), doc)
        self.assertIn("${ROOT_DIR}/" + key_path.as_posix(), signer)
        config_path = "v4/apps/desktop/src-tauri/tauri.conf.json"
        config = json.loads(read(config_path))
        updater = config["plugins"]["updater"]["pubkey"]
        header, key_line = base64.b64decode(updater, validate=True).splitlines()
        self.assertTrue(header.startswith(b"untrusted comment: minisign public key: "))
        updater_key = base64.b64decode(key_line, validate=True)
        self.assertEqual(updater_key[:2], b"Ed")
        self.assertEqual(len(updater_key), 42)
        self.assertNotEqual(updater_key[10:], decoded)
        self.assertIn(config_path, doc)
        self.assertIn("plugins.updater.pubkey", doc)
        self.assertIn("minisign", doc.lower())
        self.assertIn("minisign", security.lower())
        self.assertIn("Ed25519", doc)

    def test_updater_stays_off_until_its_signing_key_is_provisioned(self):
        # #229: enabling updater artifacts without the Actions secrets breaks
        # the release build. Whoever turns them on must also update the doc
        # that declares the key missing.
        config = json.loads(read("v4/apps/desktop/src-tauri/tauri.conf.json"))
        enabled = bool(config["bundle"].get("createUpdaterArtifacts"))
        plugin = "tauri-plugin-updater" in read("v4/apps/desktop/src-tauri/Cargo.toml")
        declared_missing = "aún no provisionada" in read("v4/docs/RELEASE_SIGNING.md")
        self.assertNotEqual(enabled or plugin, declared_missing)
        arch = read("docs/ARCHITECTURE.md")
        sec_keys = read("v4/docs/SECURITY_KEYS.md")
        if not (enabled or plugin):
            self.assertNotIn("| Auto-update | CrabNebula CDN | Ed25519 signed |", arch)
            self.assertIn("Disabled (not integrated)", arch)
            self.assertIn("no está habilitado actualmente", sec_keys)

    def test_dev_scripts_use_bun_and_relative_paths(self):
        dev_files = [
            "v4/run-dev.ps1",
            "v4/run-dev-auto.ps1",
            "v4/setup-dev.ps1",
            "v4/setup-dev.sh",
            "v4/README.md",
            "v4/EJECUTAR_DEV.md",
            "v4/INSTALACION_PREREQUISITOS.md",
            "v4/instalar-bun.ps1",
            "v4/instalar-todo.ps1",
        ]
        for path in dev_files:
            content = read(path)
            self.assertNotIn("ohcho", content, path)
            self.assertNotIn("npm install", content, path)
            self.assertNotIn("npx tauri", content, path)
            self.assertNotRegex(content, r"(?i)\bnpm (--version|funciona|sera usado|tambien)", path)
        for path in ("v4/run-dev.ps1", "v4/run-dev-auto.ps1"):
            self.assertIn('Join-Path $PSScriptRoot "apps\\desktop"', read(path))
        readme = read("v4/README.md")
        block = readme.split("## Desarrollo", 1)[1].split("---", 1)[0]
        self.assertLess(block.index("apps/desktop"), block.index("bun run test"))
        workspace = read("v4/Cargo.toml").split("[workspace.package]", 1)[1].split("[", 1)[0]
        version = re.search(r'version = "([^"]+)"', workspace).group(1)
        self.assertIn("Compiling omnimon-desktop v" + version, read("v4/EJECUTAR_DEV.md"))

    def test_cli_manual_tracks_preset_ids_and_optional_args(self):
        settings_source = read("v4/crates/core/src/settings.rs")
        self.assertIn('id: "battery".to_string()', settings_source)
        cli_source = read("v4/crates/cli/src/args.rs")
        self.assertIn("pubkey: Option<String>", cli_source)
        manual = read("docs/CLI_MANUAL.md")
        reference = read("COMMANDS_REFERENCE.md")
        for doc in (manual, reference):
            self.assertNotIn("battery-saver", doc)
        self.assertIn("omnimon settings use battery\n", manual)
        self.assertIn("`omnimon settings use battery`", reference)
        self.assertIn("verify-manifest [--pubkey <KEY>] <FILE>", manual)

    def test_distribution_doc_matches_pipeline_reality(self):
        dist = read("docs/v6_global_distribution.md")
        workflow = read(".github/workflows/omnimon-ci.yml")
        self.assertNotIn("APPLE_CERTIFICATE", workflow)
        self.assertNotIn("notarytool", workflow)
        self.assertIn("TAURI_SIGNING_PRIVATE_KEY", workflow)
        conf = json.loads(read("v4/apps/desktop/src-tauri/tauri.conf.json"))
        targets = conf["bundle"]["targets"]
        self.assertIn("msi", targets)
        self.assertNotIn("msix", targets)
        self.assertIn('cask "omnimon" do', read("distribution/homebrew/omnimon.rb"))
        for stale in (
            "Notarización automática",
            "APPLE_CERTIFICATE",
            "Soporte `msix` habilitado",
            "brew install omnimon",
        ):
            self.assertNotIn(stale, dist)
        self.assertIn("pendiente", dist)
        self.assertIn("brew install --cask omnimon", dist)
        self.assertIn("ROADMAP.md", dist)

    def test_root_readme_tracks_toolchain_and_policy_versions(self):
        readme = read("README.md")
        lock = read("v4/apps/desktop/bun.lock")
        locked_ts = re.search(r'"typescript@(\d+\.\d+\.\d+)"', lock).group(1)
        self.assertEqual(readme.count(f"TypeScript `{locked_ts}`"), 2)
        for label, package in (("Svelte", "svelte"), ("Vite", "vite"), ("Vitest", "vitest")):
            locked = re.search(rf'"{package}": \["{package}@([^"]+)"', lock).group(1)
            self.assertEqual(readme.count(f"{label} `{locked}`"), 2, label)
        tauri = re.search(r'name = "tauri"\nversion = "([^"]+)"', read("v4/Cargo.lock")).group(1)
        self.assertEqual(readme.count(f"Tauri `{tauri}`"), 2)
        cask_version = re.search(
            r'version "([^"]+)"', read("distribution/homebrew/omnimon.rb")
        ).group(1)
        self.assertIn(f"currently {cask_version}", readme)
        cron = re.search(
            r"cron: '([^']+)'", read(".github/workflows/release-policy.yml")
        ).group(1)
        self.assertNotIn("on daily schedule", readme)
        self.assertIn(f"`{cron}`", readme)

    def test_cask_removes_what_omnimon_leaves_on_macos(self):
        conf = json.loads(read("v4/apps/desktop/src-tauri/tauri.conf.json"))
        stanzas = cask_stanzas()
        identifier = conf["identifier"]
        # The string form (">= :ventura") is rejected by brew style.
        minimum = conf["bundle"]["macOS"]["minimumSystemVersion"].split(".")[0]
        self.assertEqual(stanzas["depends_on"]["macos"], {"13": "ventura"}[minimum])

        zap = stanzas["zap"]
        trash = set(zap["trash"])
        left_by_app = {
            # tauri-plugin-autostart names the login entry after the product.
            f"~/Library/LaunchAgents/{conf['productName']}.plist",
            f"~/Library/Application Support/{identifier}",
            f"~/Library/Caches/{identifier}",
            f"~/Library/Logs/{identifier}",
            f"~/Library/Preferences/{identifier}.plist",
            f"~/Library/Saved Application State/{identifier}.savedState",
            f"~/Library/WebKit/{identifier}",
        }
        self.assertEqual(sorted(left_by_app - trash), [])

        left_by_guard, label = install_memory_guard()
        removed_if_empty = {zap.get("rmdir")}
        kept = sorted(
            path for path in left_by_guard - removed_if_empty
            if not any(path == entry or path.startswith(entry + "/") for entry in trash)
        )
        self.assertEqual(kept, [], "brew zap would leave these memory guard files")
        # Its LaunchAgent has KeepAlive: deleting the files does not stop it.
        self.assertEqual(zap.get("launchctl"), label)

    def test_homebrew_readme_matches_cask_only_distribution(self):
        readme = read("distribution/homebrew/README.md")
        self.assertIn('cask "omnimon" do', read("distribution/homebrew/omnimon.rb"))
        self.assertFalse(
            (ROOT / "distribution" / "homebrew" / "Formula" / "omnimon.rb").exists()
        )
        self.assertNotIn("Formula/omnimon.rb", readme)
        self.assertNotIn("brew install omnimon", readme)
        self.assertIn("brew install --cask omnimon", readme)

    def test_architecture_and_e2e_docs_match_csp_and_ci_reality(self):
        conf = json.loads(read("v4/apps/desktop/src-tauri/tauri.conf.json"))
        csp = conf["app"]["security"]["csp"]
        self.assertIn("connect-src 'self';", csp)
        self.assertNotIn("openrouter", csp.lower())
        self.assertNotIn("anthropic", csp.lower())
        architecture = read("docs/ARCHITECTURE.md")
        self.assertNotIn("explicitly allowed LLM API domains", architecture)
        self.assertIn("connect-src 'self'", architecture)
        workflow = read(".github/workflows/omnimon-ci.yml")
        # CI splits deps (always) from the cached browser download (#141);
        # the local-dev instruction in e2e/README keeps --with-deps.
        self.assertIn("bunx playwright install-deps chromium", workflow)
        self.assertIn("bunx playwright install chromium", workflow)
        self.assertIn("actions/cache@", workflow)
        self.assertIn("steps.playwright-browsers.outputs.cache-hit != 'true'", workflow)
        self.assertIn("bun run test:e2e", workflow)
        e2e_readme = read("v4/apps/desktop/e2e/README.md")
        self.assertNotIn("are not installed automatically in CI", e2e_readme)
        self.assertIn("bunx playwright install --with-deps chromium", e2e_readme)

    def test_audit_trail_claims_match_production_reality(self):
        nist = read("NIST_COMPLIANCE.md")
        self.assertIn("not yet written in production", nist)
        self.assertIn("Encrypted security heartbeat persistence", nist)
        architecture = read("docs/ARCHITECTURE.md")
        self.assertNotIn(
            "Encryption for security reports and audit trails", architecture
        )
        self.assertIn("no production writer yet", architecture)
        roadmap = read("docs/security_crypto_roadmap.md")
        self.assertNotIn("AES-256-GCM encrypted audit trails, OS keychain", roadmap)
        self.assertIn("production writer pending", roadmap)

    def test_browser_documentation_tracks_source(self):
        source = read("v4/crates/core/src/browser.rs")
        block = re.search(r"pub fn all\(\)[^{]*\{\s*&\[(.*?)\]", source, re.S)
        self.assertIsNotNone(block)
        supported = re.findall(r"BrowserKind::(\w+)", block.group(1))
        self.assertTrue(supported)
        command = r"^\| `omnimon tabs list` \| List tabs in (?P<browsers>[^;|]+);"
        docs = {
            "README.md": r"^- \*\*Browser tab control\*\* .*? across (?P<browsers>.+?) via ",
            "docs/CLI_MANUAL.md": r"^Manage browser tabs across (?P<browsers>[^.]+)\.",
            "COMMANDS_REFERENCE.md": command,
            "docs/audits/COMMANDS_REFERENCE.md": command,
            "README.md#es": r"^- \*\*Control de pestanas\*\* .*? en (?P<browsers>.+?) \(Firefox",
            "docs/ARCHITECTURE.md": (
                r"^\| `browser` \| .*? across (?P<count>\d+) browsers \((?P<browsers>[^)]+)\)"
            ),
        }
        for path, pattern in docs.items():
            with self.subTest(path=path):
                match = re.search(pattern, read(path.split("#")[0]), re.M)
                self.assertIsNotNone(match)
                listed = re.split(r",\s*(?:and\s+)?|\s+(?:and|y)\s+", match["browsers"])
                self.assertCountEqual(listed, supported)
                if "count" in match.groupdict():
                    self.assertEqual(int(match["count"]), len(supported))
        self.assertIn(
            "Firefox process detection does not provide tab management",
            read("docs/CLI_MANUAL.md"),
        )

    def test_ai_tools_and_security_docs_match_source(self):
        ai_src = (
            (ROOT / "v4/crates/core/src/ai/validation.rs")
            .read_bytes()
            .decode("utf-8", errors="replace")
            .replace("\r\n", "\n")
        )
        # Extract canonical tool names handled in validate_tool_call
        validate_match = re.search(
            r"match call\.tool\.as_str\(\)\s*\{(.*?)\n    \}", ai_src, re.S
        )
        self.assertIsNotNone(validate_match)
        tools = sorted(
            {
                name
                for line in validate_match.group(1).splitlines()
                if line.startswith('        "') and "=>" in line
                for name in re.findall(r'"([a-z_]+)"', line.split("=>", 1)[0])
            }
        )
        self.assertEqual(len(tools), 11, f"expected 11 tools, found {tools}")

        cmds_ref = read("COMMANDS_REFERENCE.md")
        arch_doc = read("docs/ARCHITECTURE.md")
        for tool in tools:
            with self.subTest(tool=tool):
                self.assertIn(f"`{tool}`", cmds_ref)
                self.assertIn(f"`{tool}`", arch_doc)

        # Deprecated MITRE T1043 and per-artifact .sha256 claims must stay out of active docs
        roadmap = read("docs/security_crypto_roadmap.md")
        self.assertNotIn("T1043", roadmap)
        self.assertNotIn("`.sha256`", roadmap)
        self.assertIn("SHA256SUMS.txt", roadmap)

        # Coverage gates named in the roadmap must match the live CI
        # thresholds, not stale copies (issue #328).
        ci = read(".github/workflows/omnimon-ci.yml")
        min_raw = re.search(r"MIN_RAW=(\d+)", ci)
        self.assertIsNotNone(min_raw, "omnimon-ci.yml no longer pins MIN_RAW")
        self.assertIn(f">= {min_raw.group(1)}%", roadmap)
        self.assertIn("fail-under-lines", roadmap)
        vitest = read("v4/apps/desktop/vitest.config.ts")
        for metric in ("lines", "functions", "statements", "branches"):
            match = re.search(rf"{metric}:\s*(\d+)", vitest)
            self.assertIsNotNone(match, f"vitest thresholds lost {metric}")
            self.assertIn(f"{match.group(1)}%", roadmap)
        self.assertIn("bun audit --prod --audit-level=high", ci)
        self.assertIn("bun audit --prod --audit-level=high", roadmap)
        self.assertNotIn(">= 70% line coverage", roadmap)
        self.assertNotIn(">= 75% line coverage", roadmap)

        # COMMANDS_REFERENCE release table must match CLI flags
        self.assertIn("--sync-keychain", cmds_ref)
        self.assertIn("--key-file", cmds_ref)
        self.assertIn("--output", cmds_ref)
        self.assertIn("`omnimon release verify-manifest [--pubkey <KEY>] <FILE>`", cmds_ref)

        # SECURITY.md must match tauri.conf.json CSP and document OMNIMON_* overrides & osascript
        config = json.loads(read("v4/apps/desktop/src-tauri/tauri.conf.json"))
        csp = config["app"]["security"]["csp"]
        sec = read("SECURITY.md")
        self.assertIn(csp, sec)
        self.assertIn("OMNIMON_CN_API_BASE", sec)
        self.assertIn("OMNIMON_OLLAMA_API_URL", sec)
        self.assertIn("osascript", sec)

    def test_release_custody_attestation_and_sbom_docs(self):
        rel = read("v4/docs/RELEASE_SIGNING.md")
        sec_keys = read("v4/docs/SECURITY_KEYS.md")
        self.assertIn("Key Escrow", rel)
        self.assertIn("Key Escrow", sec_keys)
        self.assertIn("gh attestation verify", rel)
        self.assertIn("sbom.cdx.json", rel)

    def test_historical_docs_have_status_banners(self):
        historical = sorted(
            list((ROOT / "docs/audits").glob("*.md"))
            + [
                ROOT / "v4/docs/V4.3_ARCHITECTURE_PROPOSAL.md",
                ROOT / "v4/docs/gap_analysis_opus.md",
                ROOT / "v4/docs/gap_analysis_gemini.md",
                ROOT / "v4/docs/gap_analysis_gpt.md",
                ROOT / "docs/ui_ai_ux_overhaul.md",
            ]
        )
        for path in historical:
            head = "\n".join(path.read_text(encoding="utf-8").splitlines()[:5])
            self.assertRegex(
                head,
                r"SUPERSEDED|PARTIALLY",
                f"Historical doc missing status banner in top 5 lines: {path.relative_to(ROOT)}",
            )
        self.assertNotIn("--ai openai", read("docs/audits/COMMANDS_REFERENCE.md"))

    def test_cve_report_changelog_and_prereqs_track_lock_and_ci(self):
        # Issue #162: CVE_REPORT versions must equal the lock, the 6.8.2
        # CHANGELOG entry must cite the RUSTSEC IDs, and the install guide
        # must not send developers to a Node major that CI no longer pins.
        lock = read("v4/Cargo.lock")
        lock_versions = {}
        for name in ("time", "h2", "url", "cookie", "ed25519-dalek", "curve25519-dalek", "glib"):
            match = re.search(rf'name = "{name}"\nversion = "([^"]+)"', lock)
            self.assertIsNotNone(match, f"{name} missing from Cargo.lock")
            lock_versions[name] = match.group(1)
        report = read("CVE_REPORT.md")
        for name, version in lock_versions.items():
            with self.subTest(package=name):
                row = re.search(rf"\|[^|\n]*`{name}`[^|\n]*\|([^|]+)\|", report)
                self.assertIsNotNone(row, f"{name} row missing in CVE_REPORT.md")
                resolved = [token.strip(" `,") for token in row.group(1).split(",")]
                self.assertIn(version, resolved)

        changelog = read("CHANGELOG.md")
        section_682 = changelog.split("## 6.8.2", 1)[1].split("## ", 1)[0]
        for advisory in ("RUSTSEC-2026-0592", "RUSTSEC-2026-0594", "RUSTSEC-2026-0620"):
            with self.subTest(advisory=advisory):
                self.assertIn(advisory, section_682)

        ci = read(".github/workflows/omnimon-ci.yml")
        prereqs = read("v4/INSTALACION_PREREQUISITOS.md")
        for tool, key in (("Node.js", "node-version"), ("Rust", "toolchain"), ("Bun", "bun-version")):
            with self.subTest(tool=tool):
                pins = set(re.findall(rf'\b{key}:\s*"([^"]+)"', ci))
                self.assertEqual(len(pins), 1, f"omnimon-ci.yml must pin one {key}: {pins}")
                row = re.search(rf"^\| \*\*{re.escape(tool)}\*\* \|([^|]+)\|", prereqs, re.M)
                self.assertIsNotNone(row, f"{tool} row missing in prerequisites")
                self.assertIn(pins.pop(), row.group(1))
        self.assertNotIn("setup_22.x", prereqs)

    def test_macos_install_text_keeps_gatekeeper_on(self):
        """#197: the release and the docs never tell users to bypass Gatekeeper."""
        workflow = read(".github/workflows/omnimon-ci.yml")
        release_body = re.search(
            r"^( +)releaseBody: \|\n((?:\1 +.*\n| *\n)+)", workflow, re.M
        )
        self.assertIsNotNone(release_body, "release job no longer sets releaseBody")
        readme_en, readme_es = read("README.md").split("# OmniMon (Espanol)", 1)
        tap = read("distribution/homebrew/README.md")
        texts = {
            "release body": release_body.group(2),
            "README (en)": readme_en,
            "README (es)": readme_es,
            "tap README": tap,
            "cask": read("distribution/homebrew/omnimon.rb"),
        }
        bypasses = re.compile(
            r"xattr\s+-\w*[crd]|com\.apple\.quarantine|--no-quarantine|"
            r"spctl\s+--(master|global)-disable"
        )
        for name, text in texts.items():
            with self.subTest(name):
                self.assertIsNone(bypasses.search(text), f"{name} bypasses Gatekeeper")
        self.assertIn("Privacy & Security", texts["release body"])
        self.assertIn("**Open Anyway**", texts["release body"])
        self.assertIn("**Privacy & Security**", readme_en)
        self.assertIn("**Open Anyway**", readme_en)
        self.assertIn("**Privacidad y seguridad**", readme_es)
        self.assertIn("**Abrir igualmente**", readme_es)

    def test_release_notes_match_what_the_downloads_install(self):
        bundle = json.loads(read("v4/apps/desktop/src-tauri/tauri.conf.json"))["bundle"]
        # Every download is the Tauri bundle of the desktop app. If the CLI is
        # ever shipped inside it, the release notes and the README change too.
        self.assertNotIn("externalBin", bundle)
        notes = generate_release_notes()
        self.assertNotRegex(notes, r"`omnimon\b")
        self.assertIn("The CLI and TUI are not part of the downloads", notes)
        self.assertIn("build them from the v4 folder of the source code", notes)
        self.assertIn("`cargo run -p cli -- doctor`", notes)
        self.assertIn("`cargo run -p cli -- auth login <key>`", notes)
        extensions = {"dmg": ".dmg", "msi": ".msi", "deb": ".deb",
                      "rpm": ".rpm", "appimage": ".AppImage"}
        for target in bundle["targets"]:
            with self.subTest(target=target):
                self.assertIn(f"`{extensions[target]}`", notes)
        self.assertNotIn("`.exe`", notes)

    def test_release_notes_claim_only_what_the_build_does(self):
        notes = generate_release_notes()
        bundle = json.loads(read("v4/apps/desktop/src-tauri/tauri.conf.json"))["bundle"]
        workflows = "\n".join(
            line
            for path in sorted((ROOT / ".github" / "workflows").glob("*.yml"))
            for line in path.read_text(encoding="utf-8").splitlines()
            if not line.lstrip().startswith("#")
        )
        with self.subTest("every scanner named is run by a workflow"):
            for tool in ("grype", "trivy", "cargo audit", "bun audit"):
                if tool in notes.lower():
                    self.assertIn(tool, workflows)
            self.assertIn("`cargo audit`", notes)
            self.assertIn("`bun audit`", notes)
        with self.subTest("auto-updater"):
            updater = bool(bundle.get("createUpdaterArtifacts")) or (
                "tauri-plugin-updater" in read("v4/apps/desktop/src-tauri/Cargo.toml")
            )
            self.assertEqual("OmniMon does not update itself" in notes, not updater)
            if not updater:
                self.assertNotRegex(notes, r"(?i)auto-?updater|updates securely")
        with self.subTest("eBPF object"):
            ships_object = ".bpf.o" in json.dumps(bundle)
            self.assertEqual("no BPF object is bundled" in notes, not ships_object)
            self.assertNotIn("parity", notes.lower())
        with self.subTest("country rules cover only the built-in ranges"):
            engine = read("v4/crates/core/src/rules_engine.rs")
            table = engine.split("fn default_geo_db()", 1)[1].split("\n}", 1)[0]
            built_in = re.findall(
                r'cidr:\s*"([^"]+)"\.to_string\(\),\s*country_code:\s*"([A-Z]{2})"',
                table,
            )
            self.assertTrue(built_in)
            # An entry written some other way must not slip past the parser.
            self.assertEqual(len(built_in), table.count("GeoIpCidr {"))
            claimed = [
                (cidr, country)
                for ranges, country in re.findall(
                    r"((?:[\d.]+/\d+(?: and )?)+) as ([A-Z]{2})\b", notes
                )
                for cidr in re.findall(r"[\d.]+/\d+", ranges)
            ]
            self.assertEqual(sorted(claimed), sorted(built_in))
            self.assertNotRegex(notes, r"(?i)country rules do not match|no GeoIP database")
        with self.subTest("no full GeoIP database is loaded"):
            loads_geoip = any(
                "replace_geoip_db_from_json" in path.read_text(encoding="utf-8", errors="replace")
                for folder in ("v4/crates/cli/src", "v4/crates/tui/src",
                               "v4/crates/core/src", "v4/apps/desktop/src-tauri/src")
                for path in (ROOT / folder).rglob("*.rs")
                if path.name != "rules_engine.rs"
            )
            self.assertEqual("does not load a full GeoIP database" in notes, not loads_geoip)
        with self.subTest("packet capture on Windows"):
            manifest = read("v4/apps/desktop/src-tauri/Cargo.toml")
            section = manifest.split(
                """[target.'cfg(target_os = "windows")'.dependencies]""", 1
            )[1].split("\n[", 1)[0]
            core = re.search(r"^macmon_core\s*=.*$", section, re.M).group(0)
            self.assertEqual(
                "Windows: builds ship without packet capture" in notes,
                "network-capture" not in core,
            )
        with self.subTest("build profile"):
            profile = read("v4/Cargo.toml").split("[profile.release]", 1)[1]
            level = re.search(r'^opt-level\s*=\s*"?(\w+)', profile, re.M).group(1)
            self.assertEqual(re.findall(r'opt-level\s*=\s*"?(\w+)', notes), [level])
        with self.subTest("installers carry no platform code signature"):
            self.assertNotIn("APPLE_CERTIFICATE", workflows)
            self.assertNotIn("windows", bundle)
            self.assertIn("not signed with an Apple Developer ID", notes)

    def test_security_policy_runs_the_cli_from_source(self):
        security = read("SECURITY.md")
        self.assertNotRegex(security, r"`omnimon [a-z]")
        for part in security.split("# Política de Seguridad (Español)", 1):
            self.assertIn("`cargo run -p cli -- export-backup", part)
            self.assertIn("`cargo run -p cli -- cloud sync", part)

    def test_readme_runs_the_cli_from_source(self):
        readme = read("README.md")
        self.assertNotRegex(readme, r"(?m)^omnimon |`omnimon [a-z-]+ ")
        for part in readme.split("# OmniMon (Espanol)", 1):
            self.assertIn("cargo run -p cli -- tui", part)
            self.assertIn("cargo run -p cli -- doctor", part)

    def test_readme_en_es_section_parity(self):
        readme = read("README.md")
        en_part, es_part = readme.split("# OmniMon (Espanol)", 1)
        en_sections = re.findall(r"^## .+$", en_part, re.M)
        es_sections = re.findall(r"^## .+$", es_part, re.M)
        self.assertGreaterEqual(
            len(es_sections),
            len(en_sections),
            f"Spanish README has fewer sections ({len(es_sections)}) than English ({len(en_sections)})",
        )

if __name__ == "__main__":
    unittest.main()
