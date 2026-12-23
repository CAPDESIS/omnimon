# OmniMon CVE Report

Date: 2026-12-23
Command: `python3 scripts/cve_report.py` (wraps `cargo audit` and `bun audit`; exit 0 clean, 1 findings, 2 incomplete)
Result: **Rust: 0 advisories. Bun: 0 advisories.** (`cargo-audit` and `bun` were both available, so the run is complete; `bun audit --prod --audit-level=high` also clean. `cargo audit` reports warnings only: 3 `unmaintained`, 4 `yanked` — no vulnerabilities, including none for `reqwest` 0.13.5 / `rustls` 0.23.46.)
Lockfile SoT: `v4/Cargo.lock`, `v4/apps/desktop/bun.lock`

## Mitigations carried by the lockfiles

These advisories were reported against older versions in earlier revisions of this file. The resolved versions below are read from the current lockfiles.

| Crate / package | Resolved version | Why it matters |
| --- | --- | --- |
| `time` | 0.3.55 | `CVE-2026-25727` / `RUSTSEC-2026-0009` needs `>= 0.3.47` |
| `h2` | 0.4.20 | `RUSTSEC-2026-0258` needs `>= 0.4.16` |
| `url`, `cookie` | 2.5.9, 0.18.3 | `RUSTSEC-2026-0592` / `0594` mitigations (PR #114) |
| `ed25519-dalek` | 3.0.0 | `RUSTSEC-2026-0620` mitigation (PR #119) |
| `glib`, `tauri` | 0.22.11, 2.13.0 | `GHSA-wrw7-89jp-8q8g` mitigation (CHANGELOG 6.8.2) |
| `ws`, `undici`, `vite` | pinned `8.23.0`, `7.30.2`, `8.3.8` in `v4/apps/desktop/package.json` | exact pins protect against stale HIGH advisories |

## Caveats

- `cargo audit` in CI (`.github/workflows/omnimon-ci.yml`) is the gate; it deliberately ignores the `unmaintained`/`unsound` class caused by Tauri's GTK3 stack.
- Exact pins freeze versions: re-check `ws`, `undici` and `vite` on each audit instead of assuming they are current.
- Regenerate this report with the command above after every dependency bump; the date at the top is the date of the last run.
