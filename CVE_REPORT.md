# OmniMon CVE Report

Date: 2026-12-23
Command: `python3 scripts/cve_report.py` (wraps `cargo audit` and `bun audit`; exit 0 clean, 1 findings, 2 incomplete)
Result: **Rust: 0 advisories, 0 yanked, 3 unmaintained warnings listed below. Bun: 0 advisories.** (`cargo audit` and `bun audit` run on 2026-12-23, both available, so the run is complete; `bun audit --prod --audit-level=high` is also clean, and there is no advisory for `reqwest` 0.13.5 or `rustls` 0.23.46.)
Warnings (`cargo audit`, 2026-12-23): `zbus_names` 4.3.5, `zvariant` 5.15.1, `zvariant_derive` 5.15.1, all `unmaintained`, transitive via the Tauri/Zbus Linux stack. The yanked pins `serde`/`serde_core`/`serde_derive` 1.0.229 and `pin-project-lite` 0.2.17 were replaced on 2026-12-20 (serde family 1.0.230, `pin-project-lite` 0.2.19).
Lockfile SoT: `v4/Cargo.lock`, `v4/apps/desktop/bun.lock`

## Mitigations carried by the lockfiles

These advisories were reported against older versions in earlier revisions of this file. The resolved versions below are read from the current lockfiles.

| Crate / package | Resolved version | Why it matters |
| --- | --- | --- |
| `time` | 0.3.55 | `CVE-2026-25727` / `RUSTSEC-2026-0009` needs `>= 0.3.47` |
| `h2` | 0.4.20 | `RUSTSEC-2026-0258` needs `>= 0.4.16` |
| `url`, `cookie` | 2.5.9, 0.18.3 | `RUSTSEC-2026-0592` / `0594` mitigations (PR #114) |
| `ed25519-dalek`, `curve25519-dalek` | 3.0.0, 5.1.0 | `RUSTSEC-2026-0620` is in `curve25519-dalek`, needs `>= 5.1.0`; it arrives through `ed25519-dalek` (PR #119) |
| `glib`, `tauri` | 0.22.11, 2.13.1 | `GHSA-wrw7-89jp-8q8g` mitigation (CHANGELOG 6.8.2) |
| `ws`, `undici`, `vite` | pinned `8.23.0`, `7.30.2`, `8.3.8` in `v4/apps/desktop/package.json` | exact pins protect against stale HIGH advisories |

## Caveats

- `cargo audit` in CI (`.github/workflows/omnimon-ci.yml`) gates on vulnerabilities and on yanked versions (`--deny yanked`); the other warnings are printed in the step log and captured in the JSON artifact. Known remaining warnings (2026-12-20): the `unmaintained` zbus stack above, transitive through Tauri's Linux bindings, not fixable from this repository without an upstream Tauri move. A new yanked pin fails the job until the lock is updated or a dated exception is recorded in the workflow.
- Exact pins freeze versions: re-check `ws`, `undici` and `vite` on each audit instead of assuming they are current.
- Regenerate this report with the command above after every dependency bump; the date at the top is the date of the last run.
