#!/usr/bin/env bash

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

STRICT_FLAG="${1:-}"
if [[ "${STRICT_FLAG}" == "--strict-e2e" ]]; then
  export E2E_STRICT=1
fi

echo "[1/8] cargo fmt --check"
cargo fmt --all --check --manifest-path "${ROOT_DIR}/v4/Cargo.toml"

echo "[2/8] cargo clippy -D warnings"
cargo clippy --workspace --all-targets --manifest-path "${ROOT_DIR}/v4/Cargo.toml" -- -D warnings

echo "[3/8] cargo test"
cargo test --manifest-path "${ROOT_DIR}/v4/Cargo.toml"

echo "[4/8] bun run test (frontend)"
(cd "${ROOT_DIR}/v4/apps/desktop" && bun run test)

echo "[5/8] bun run test:e2e"
(cd "${ROOT_DIR}/v4/apps/desktop" && bun run test:e2e)

echo "[6/8] demo-mode gate (debug-assertions on/off)"
bash "${ROOT_DIR}/scripts/test-demo-mode.sh"

echo "[7/8] CVE report tests"
python3 "${ROOT_DIR}/scripts/test_cve_report.py" -v

echo "[8/8] E2E CI wiring guard"
python3 "${ROOT_DIR}/scripts/check-e2e-ci.py"

echo "All checks passed."
