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
        match = re.search(r'include_str!\("([^"]+\.pub)"\)', core)
        self.assertIsNotNone(match)
        key_path = Path("v4/crates/core/src") / match.group(1)
        encoded = read(key_path).strip()
        decoded = base64.b64decode(encoded, validate=True)
        self.assertEqual(len(decoded), 32)
        self.assertEqual(base64.b64encode(decoded).decode(), encoded)
        self.assertIn(str(key_path).replace("\\", "/"), doc)
        self.assertIn(match.group(1), signer)
        config_path = "v4/apps/desktop/src-tauri/tauri.conf.json"
        config = json.loads(read(config_path))
        updater = config["plugins"]["updater"]["pubkey"]
        self.assertNotEqual(updater.strip(), encoded)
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
        enum = re.search(r"pub enum BrowserKind\s*\{(.*?)\}", source, re.S)
        self.assertIsNotNone(enum)
        kinds = re.findall(r"^\s*(\w+)\s*,", enum.group(1), re.M)
        manual = read("docs/CLI_MANUAL.md")
        line = next(line for line in manual.splitlines() if line.startswith("Manage browser tabs across "))
        listed = line.split(".", 1)[0]
        for kind in kinds:
            with self.subTest(kind=kind):
                self.assertEqual(bool(re.search(r"\b" + re.escape(kind) + r"\b", listed)), kind in supported)
        self.assertIn("Firefox process detection does not provide tab management", line)

if __name__ == "__main__":
    unittest.main()
