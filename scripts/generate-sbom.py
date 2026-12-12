#!/usr/bin/env python3
"""Generate a deterministic CycloneDX 1.5 JSON SBOM from v4/Cargo.lock and v4/apps/desktop/bun.lock."""

from __future__ import annotations

import argparse
import datetime as dt
import json
import tomllib
import uuid
from pathlib import Path


def parse_cargo_lock(lock_path: Path) -> list[dict]:
    if not lock_path.exists():
        return []
    data = tomllib.loads(lock_path.read_text(encoding="utf-8"))
    components: list[dict] = []
    for pkg in data.get("package", []):
        name = pkg.get("name")
        version = pkg.get("version")
        if not name or not version:
            continue
        purl = f"pkg:cargo/{name}@{version}"
        comp: dict = {
            "type": "library",
            "name": name,
            "version": version,
            "purl": purl,
            "bom-ref": purl,
        }
        checksum = pkg.get("checksum")
        if checksum:
            comp["hashes"] = [{"alg": "SHA-256", "content": checksum}]
        components.append(comp)
    return components


def parse_bun_lock(lock_path: Path) -> list[dict]:
    if not lock_path.exists():
        return []
    # bun.lock is JSONC with trailing commas; strip trailing commas before } or ].
    raw = lock_path.read_text(encoding="utf-8")
    cleaned = []
    in_string = False
    escape = False
    i = 0
    n = len(raw)
    while i < n:
        ch = raw[i]
        if in_string:
            cleaned.append(ch)
            if escape:
                escape = False
            elif ch == "\\":
                escape = True
            elif ch == '"':
                in_string = False
            i += 1
            continue
        if ch == '"':
            in_string = True
            cleaned.append(ch)
            i += 1
            continue
        if ch == ",":
            j = i + 1
            while j < n and raw[j] in " \t\r\n":
                j += 1
            if j < n and raw[j] in "}]":
                i += 1
                continue
        cleaned.append(ch)
        i += 1

    data = json.loads("".join(cleaned))
    packages = data.get("packages", {})
    components: list[dict] = []
    for key, entry in packages.items():
        if not isinstance(entry, list) or not entry:
            continue
        ident = entry[0]
        if not isinstance(ident, str) or "@" not in ident:
            continue
        # Scoped packages start with '@'; split on the last '@'.
        name, version = ident.rsplit("@", 1)
        if not name or not version or name == "omnimon-desktop":
            continue
        purl = f"pkg:npm/{name.replace('@', '%40')}@{version}"
        components.append(
            {
                "type": "library",
                "name": name,
                "version": version,
                "purl": purl,
                "bom-ref": purl,
            }
        )
    return components


def build_sbom(root: Path, version: str) -> dict:
    cargo_components = parse_cargo_lock(root / "v4" / "Cargo.lock")
    bun_components = parse_bun_lock(root / "v4" / "apps" / "desktop" / "bun.lock")

    seen: set[str] = set()
    components: list[dict] = []
    for comp in sorted(
        [*cargo_components, *bun_components],
        key=lambda c: (c["purl"], c["name"], c["version"]),
    ):
        ref = comp["bom-ref"]
        if ref in seen:
            continue
        seen.add(ref)
        components.append(comp)

    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "serialNumber": f"urn:uuid:{uuid.uuid5(uuid.NAMESPACE_URL, f'https://github.com/CAPDESIS/omnimon/releases/tag/v{version}')}",
        "version": 1,
        "metadata": {
            "timestamp": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "tools": [
                {
                    "vendor": "CAPDESIS",
                    "name": "omnimon-generate-sbom",
                    "version": "1.0.0",
                }
            ],
            "component": {
                "type": "application",
                "name": "OmniMon",
                "version": version,
                "purl": f"pkg:github/CAPDESIS/omnimon@v{version}",
                "licenses": [{"license": {"id": "MIT"}}],
            },
        },
        "components": components,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--version", required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()

    sbom = build_sbom(args.root.resolve(), args.version)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(sbom, indent=2) + "\n", encoding="utf-8")
    print(f"Generated CycloneDX SBOM with {len(sbom['components'])} components at {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
