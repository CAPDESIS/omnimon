#!/usr/bin/env bash
# release-assets.sh - GitHub release asset helpers for the omnimon release lane.
#
# The release lane creates a DRAFT release, so tag lookups such as
# `gh release download <tag>` or `releases/tags/<tag>` do not see it. Every
# command here resolves the release by listing releases and matching tag_name.
#
# Usage:
#   release-assets.sh release-id <tag>              print the id of the single release for <tag>
#   release-assets.sh list <tag>                    print "id|name" per asset, newest first
#   release-assets.sh download <tag> <dir>          download every asset of the release into <dir>
#   release-assets.sh upload <tag> <file>           upload <file> to the draft, replacing an asset with the same name
#   release-assets.sh check-names                   read asset names from stdin, fail if the set is incomplete
#   release-assets.sh assert-draft <tag>            fail unless the single release for <tag> is a draft
#   release-assets.sh assert-unpublished <tag>      fail if <tag> already has a published release
#   release-assets.sh verify-dir <dir>              verify checksums, every .sig.json, and releases.json against the pinned key
#   release-assets.sh publish <tag>                 publish the draft, only if its asset set is complete and all signatures verify
#
# Requires gh authenticated through GH_TOKEN. REPO defaults to GITHUB_REPOSITORY.
# RELEASE_PINNED_PUBKEY_FILE overrides the pinned-key path (used by tests).
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PINNED_FILE="${RELEASE_PINNED_PUBKEY_FILE:-${ROOT_DIR}/v4/crates/core/src/release-signing.pub}"
REPO="${REPO:-${GITHUB_REPOSITORY:-}}"

die() {
  echo "::error::$*" >&2
  exit 1
}

# Prints "id|draft" for every release whose tag_name is <tag>.
releases_for_tag() {
  [ -n "$REPO" ] || die "REPO or GITHUB_REPOSITORY must be set"
  gh api "repos/${REPO}/releases" --paginate --jq ".[] | select(.tag_name == \"${1}\") | \"\(.id)|\(.draft)\""
}

release_id() {
  local tag="$1" rows count
  rows="$(releases_for_tag "$tag")"
  count="$(printf '%s\n' "$rows" | sed '/^$/d' | wc -l | tr -d ' ')"
  if [ "$count" -gt 1 ]; then
    # A workflow re-run can create a second release object for the same tag
    # (#151). Recovery stays manual and always by id: deleting by tag can
    # resolve to the published release.
    die "expected exactly one release for ${tag}, found ${count}: $(printf '%s\n' "$rows" | sed 's/^/id /; s/|/ draft=/' | paste -sd ',' -). Runbook: never delete a release with draft=false. Inspect each draft with 'gh api repos/${REPO}/releases/<id>', delete only the stale draft with 'gh api -X DELETE repos/${REPO}/releases/<id>', keep the git tag, then re-run."
  fi
  if [ "$count" -ne 1 ]; then
    die "expected exactly one release for ${tag}, found ${count}"
  fi
  printf '%s\n' "$rows" | sed '/^$/d' | cut -d'|' -f1
}

# Every write goes through this check: a published release is immutable here.
require_draft() {
  local id="$1" tag="$2" state
  state="$(gh api "repos/${REPO}/releases/${id}" --jq '"\(.draft)|\(.tag_name)"')"
  [ "$state" = "true|${tag}" ] \
    || die "refusing to modify ${tag}: release ${id} is not a draft for that tag (state: ${state})"
}

list_assets() {
  local id="$1"
  gh api "repos/${REPO}/releases/${id}" --jq '.assets | sort_by(.created_at) | reverse | .[] | "\(.id)|\(.name)"'
}

# Meta files that accompany the binaries. Everything else is a binary.
# releases.cache.json (#160 H8) is an unsigned informational sidecar; it is
# meta for asset-completeness purposes but NOT required (older releases
# without it must still publish).
is_meta() {
  case "$1" in
    SHA256SUMS*|*.sig.json|releases.json|releases.cache.json) return 0 ;;
    *) return 1 ;;
  esac
}

check_names() {
  local names missing=0 name ext
  names="$(cat)"
  for ext in dmg AppImage deb rpm msi; do
    if ! grep -q "\.${ext}\$" <<< "$names"; then
      echo "::error::release is missing a .${ext} asset" >&2
      missing=1
    fi
  done
  while IFS= read -r name; do
    [ -n "$name" ] || continue
    is_meta "$name" && continue
    if ! grep -qxF "${name}.sig.json" <<< "$names"; then
      echo "::error::binary ${name} has no .sig.json" >&2
      missing=1
    fi
  done <<< "$names"
  # Orphan signatures, duplicates (#151): a .sig.json whose binary is not in
  # the set must never publish, and a repeated name means a re-run mixed two
  # builds into one draft. SBOM sigs pass: their .cdx.json is in the set.
  while IFS= read -r name; do
    case "$name" in
      *.sig.json)
        binary="${name%.sig.json}"
        if ! grep -qxF "$binary" <<< "$names"; then
          echo "::error::orphan signature ${name}: binary ${binary} is not in the release" >&2
          missing=1
        fi
        ;;
    esac
  done <<< "$names"
  dup="$(printf '%s\n' "$names" | LC_ALL=C sort | uniq -d)"
  if [ -n "$dup" ]; then
    echo "::error::duplicate release assets: ${dup}" >&2
    missing=1
  fi
  for name in SHA256SUMS.txt releases.json; do
    if ! grep -qxF "$name" <<< "$names"; then
      echo "::error::release is missing ${name}" >&2
      missing=1
    fi
  done
  [ "$missing" -eq 0 ] || exit 1
  echo "Release asset set is complete."
}

verify_dir() {
  local dir="$1"
  [ -d "$dir" ] || die "not a directory: $dir"
  command -v openssl >/dev/null 2>&1 || die "openssl is required to verify release signatures"
  command -v python3 >/dev/null 2>&1 || die "python3 is required to verify release manifests"

  local names
  names="$(find "$dir" -maxdepth 1 -type f -exec basename {} \; | sort)"
  printf '%s\n' "$names" | check_names >/dev/null || die "refusing release directory ${dir}: asset set incomplete"

  local tmp
  tmp="$(mktemp -d)"
  chmod 700 "$tmp"
  python3 - "$dir" "$PINNED_FILE" "$tmp" <<'PY' || { rm -rf "$tmp"; return 1; }
import base64
import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path

release_dir = Path(sys.argv[1])
pinned_file = Path(sys.argv[2])
tmp_dir = Path(sys.argv[3])

def fail(msg: str) -> None:
    print(f"::error::{msg}", file=sys.stderr)
    raise SystemExit(1)

def unique_object(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        fail("duplicate JSON field in release metadata")
    return obj

def is_meta(name: str) -> bool:
    return (
        name.startswith("SHA256SUMS")
        or name.endswith(".sig.json")
        or name == "releases.json"
        or name == "releases.cache.json"
    )

def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()

def verify_ed25519(pub_pem: Path, data_path: Path, sig_b64: str, label: str) -> None:
    try:
        sig_bytes = base64.b64decode(sig_b64.strip(), validate=True)
    except Exception:
        fail(f"{label}: signature_b64 is not valid base64")
    if len(sig_bytes) != 64:
        fail(f"{label}: Ed25519 signature must be 64 bytes, got {len(sig_bytes)}")
    sig_path = tmp_dir / "sig.bin"
    sig_path.write_bytes(sig_bytes)
    res = subprocess.run(
        ["openssl", "pkeyutl", "-verify", "-pubin", "-inkey", str(pub_pem),
         "-rawin", "-in", str(data_path), "-sigfile", str(sig_path)],
        capture_output=True,
    )
    if res.returncode != 0:
        fail(f"{label}: Ed25519 signature verification failed against pinned key")

if not pinned_file.is_file():
    fail(f"pinned release public key not found: {pinned_file}")
pinned_b64 = "".join(pinned_file.read_text(encoding="utf-8").split())
if not pinned_b64:
    fail(f"pinned release public key is empty: {pinned_file}")
try:
    pinned_raw = base64.b64decode(pinned_b64, validate=True)
except Exception:
    fail(f"pinned release public key is not valid base64: {pinned_file}")
if len(pinned_raw) != 32:
    fail(f"pinned release public key must decode to 32 bytes, got {len(pinned_raw)}")

# SubjectPublicKeyInfo DER prefix for Ed25519 (RFC 8410) + 32-byte raw public key.
pub_der = bytes.fromhex("302a300506032b6570032100") + pinned_raw
pub_der_path = tmp_dir / "pub.der"
pub_pem_path = tmp_dir / "pub.pem"
pub_der_path.write_bytes(pub_der)
conv = subprocess.run(
    ["openssl", "pkey", "-pubin", "-inform", "DER", "-in", str(pub_der_path), "-out", str(pub_pem_path)],
    capture_output=True,
)
if conv.returncode != 0:
    fail("could not load pinned Ed25519 public key")

files = sorted(p for p in release_dir.iterdir() if p.is_file())
binaries = [p for p in files if not is_meta(p.name)]
sig_files = [p for p in files if p.name.endswith(".sig.json")]
if not binaries:
    fail("no release binaries found to verify")

binary_names = {p.name for p in binaries}
for sf in sig_files:
    target = sf.name[:-len(".sig.json")]
    if target not in binary_names:
        fail(f"orphan signature file {sf.name} has no matching binary")

verified_artifacts = {}
for bin_path in binaries:
    sig_path = release_dir / f"{bin_path.name}.sig.json"
    if not sig_path.is_file():
        fail(f"binary {bin_path.name} is missing {sig_path.name}")
    try:
        sig = json.loads(sig_path.read_text(encoding="utf-8"), object_pairs_hook=unique_object)
    except Exception as exc:
        fail(f"{sig_path.name}: invalid JSON ({exc})")
    if not isinstance(sig, dict):
        fail(f"{sig_path.name}: expected JSON object")
    for key in ("version", "sha256", "signature_b64", "public_key_b64", "artifact"):
        if not isinstance(sig.get(key), str) or not sig[key]:
            fail(f"{sig_path.name}: missing or invalid field {key}")
    if sig["artifact"] != bin_path.name:
        fail(f"{sig_path.name}: artifact field {sig['artifact']} does not match {bin_path.name}")
    if sig["public_key_b64"].strip() != pinned_b64:
        fail(f"{sig_path.name}: public_key_b64 does not match pinned release key")
    actual_sha = sha256_file(bin_path)
    if sig["sha256"].lower() != actual_sha:
        fail(f"{sig_path.name}: sha256 mismatch (expected {actual_sha}, got {sig['sha256']})")
    verify_ed25519(pub_pem_path, bin_path, sig["signature_b64"], sig_path.name)
    verified_artifacts[bin_path.name] = {
        "sha256": actual_sha,
        "signature_b64": sig["signature_b64"],
        "size_bytes": bin_path.stat().st_size,
    }

# Verify SHA256SUMS.txt matches every binary on disk.
sums_path = release_dir / "SHA256SUMS.txt"
if not sums_path.is_file():
    fail("missing SHA256SUMS.txt")
sums_seen = {}
for raw_line in sums_path.read_text(encoding="utf-8").splitlines():
    line = raw_line.strip()
    if not line:
        continue
    parts = line.split(None, 1)
    if len(parts) != 2:
        fail(f"malformed SHA256SUMS.txt line: {line}")
    digest, name = parts[0].lower(), parts[1].lstrip("*").strip()
    if name in sums_seen:
        fail(f"duplicate SHA256SUMS.txt entry for {name}")
    sums_seen[name] = digest
if set(sums_seen) != binary_names:
    fail(f"SHA256SUMS.txt entries {sorted(sums_seen)} do not match binaries {sorted(binary_names)}")
for name, digest in sums_seen.items():
    if digest != verified_artifacts[name]["sha256"]:
        fail(f"SHA256SUMS.txt checksum mismatch for {name}")

# Verify releases.json schema v2 payload and signature against pinned key.
manifest_path = release_dir / "releases.json"
if not manifest_path.is_file():
    fail("missing releases.json")
try:
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"), object_pairs_hook=unique_object)
except Exception as exc:
    fail(f"releases.json: invalid JSON ({exc})")
if not isinstance(manifest, dict) or set(manifest) != {"schema_version", "version", "date", "artifacts", "manifest_signature"}:
    fail("releases.json: unknown or missing manifest fields")
if type(manifest["schema_version"]) is not int or manifest["schema_version"] != 2:
    fail("releases.json: schema_version must be 2")
if not all(isinstance(manifest[k], str) and manifest[k] for k in ("version", "date", "manifest_signature")):
    fail("releases.json: version, date and manifest_signature must be non-empty strings")
if not isinstance(manifest["artifacts"], list):
    fail("releases.json: artifacts must be an array")

artifact_fields = ("filename", "platform", "arch", "sha256", "signature_b64")
manifest_names = set()
for artifact in manifest["artifacts"]:
    if not isinstance(artifact, dict) or set(artifact) != set(artifact_fields) | {"size_bytes"}:
        fail("releases.json: unknown or missing artifact fields")
    if not all(isinstance(artifact[k], str) for k in artifact_fields):
        fail("releases.json: artifact metadata fields must be strings")
    size = artifact["size_bytes"]
    if type(size) is not int or not 0 <= size < 2**64:
        fail("releases.json: size_bytes must be an unsigned 64-bit integer")
    fname = artifact["filename"]
    if fname in manifest_names:
        fail(f"releases.json: duplicate artifact {fname}")
    if fname not in verified_artifacts:
        fail(f"releases.json: lists unknown artifact {fname}")
    expected = verified_artifacts[fname]
    if artifact["sha256"].lower() != expected["sha256"]:
        fail(f"releases.json: sha256 mismatch for {fname}")
    if artifact["signature_b64"] != expected["signature_b64"]:
        fail(f"releases.json: signature_b64 mismatch for {fname}")
    if size != expected["size_bytes"]:
        fail(f"releases.json: size_bytes mismatch for {fname}")
    manifest_names.add(fname)
if manifest_names != binary_names:
    fail(f"releases.json artifacts {sorted(manifest_names)} do not match binaries {sorted(binary_names)}")

payload = bytearray(b"omnimon-manifest:v2\n")
def field(value):
    b = str(value).encode("utf-8")
    payload.extend(str(len(b)).encode("ascii") + b"#" + b)
field(manifest["version"])
field(manifest["date"])
field(len(manifest["artifacts"]))
for a in manifest["artifacts"]:
    for key in (*artifact_fields, "size_bytes"):
        field(a[key])
payload_path = tmp_dir / "payload.bin"
payload_path.write_bytes(payload)
verify_ed25519(pub_pem_path, payload_path, manifest["manifest_signature"], "releases.json")
print(f"Verified {len(binaries)} release artifacts and releases.json against pinned key.")
PY
  rm -rf "$tmp"
}

cmd="${1:-}"
case "$cmd" in
  release-id)
    [ $# -eq 2 ] || die "usage: $0 release-id <tag>"
    release_id "$2"
    ;;

  list)
    [ $# -eq 2 ] || die "usage: $0 list <tag>"
    list_assets "$(release_id "$2")"
    ;;

  download)
    [ $# -eq 3 ] || die "usage: $0 download <tag> <dir>"
    id="$(release_id "$2")"
    mkdir -p "$3"
    list_assets "$id" | while IFS='|' read -r asset_id name; do
      [ -n "$name" ] || continue
      gh api -H 'Accept: application/octet-stream' "repos/${REPO}/releases/assets/${asset_id}" > "${3}/${name}"
    done
    ls -l "$3"
    ;;

  upload)
    [ $# -eq 3 ] || die "usage: $0 upload <tag> <file>"
    [ -f "$3" ] || die "not a file: $3"
    id="$(release_id "$2")"
    require_draft "$id" "$2"
    name="$(basename "$3")"
    list_assets "$id" | while IFS='|' read -r asset_id existing; do
      if [ "$existing" = "$name" ]; then
        gh api -X DELETE "repos/${REPO}/releases/assets/${asset_id}" >/dev/null
      fi
    done
    gh api --method POST \
      -H "Content-Type: application/octet-stream" \
      "https://uploads.github.com/repos/${REPO}/releases/${id}/assets?name=${name}" \
      --input "$3" >/dev/null
    echo "Uploaded ${name} to ${2}"
    ;;

  check-names)
    check_names
    ;;

  assert-draft)
    [ $# -eq 2 ] || die "usage: $0 assert-draft <tag>"
    id="$(release_id "$2")"
    require_draft "$id" "$2"
    ;;

  assert-unpublished)
    [ $# -eq 2 ] || die "usage: $0 assert-unpublished <tag>"
    rows="$(releases_for_tag "$2")"
    if grep -q '|false$' <<< "$rows"; then
      die "${2} is already published. Published releases are never rebuilt or re-signed; ship a new version instead."
    fi
    ;;

  verify-dir)
    [ $# -eq 2 ] || die "usage: $0 verify-dir <dir>"
    verify_dir "$2"
    ;;

  publish)
    [ $# -eq 2 ] || die "usage: $0 publish <tag>"
    id="$(release_id "$2")"
    require_draft "$id" "$2"
    names="$(list_assets "$id" | cut -d'|' -f2)"
    printf '%s\n' "$names" | check_names >/dev/null || die "refusing to publish ${2}: asset set incomplete"
    verify_tmp="$(mktemp -d)"
    trap 'rm -rf "$verify_tmp"' EXIT
    list_assets "$id" | while IFS='|' read -r asset_id name; do
      [ -n "$name" ] || continue
      case "$name" in
        */*|.|..) die "unsafe asset name: ${name}" ;;
      esac
      gh api -H 'Accept: application/octet-stream' "repos/${REPO}/releases/assets/${asset_id}" > "${verify_tmp}/${name}"
    done
    verify_dir "$verify_tmp" || die "refusing to publish ${2}: signature verification failed"
    # Re-read right before flipping (#151): publishing an already-published
    # release must fail loudly instead of reporting a no-op as a publish.
    require_draft "$id" "$2"
    gh api -X PATCH "repos/${REPO}/releases/${id}" -F draft=false >/dev/null
    echo "Published ${2} (release ${id})."
    ;;

  *)
    die "usage: $0 {release-id|list|download|upload|check-names|assert-draft|assert-unpublished|verify-dir|publish} ..."
    ;;
esac
