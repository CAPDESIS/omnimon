#!/usr/bin/env python3
"""Check documented release keys and browser support against source."""
import base64
import json
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

def read(path):
    return (ROOT / path).read_text(encoding="utf-8")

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

if __name__ == "__main__":
    unittest.main()
