<!-- fleet-develop:start -->
## Integración de cambios

Todo cambio va por PR a `develop`, con la rama creada desde `origin/develop`. `main`
solo recibe la tanda diaria `develop` -> `main`, donde corre toda la CI, cobertura y
despliegue. No lances CI pesada para develop: prueba en local y adjunta comandos y
resultados al PR.
Comando local: los que corre `.github/workflows/` para la parte que cambias.
Espera `Verify integration diff` y fusiona con `safe-merge.sh` y squash. Nunca
despliegues desde develop. Las ramas `fleet-release/` son del supervisor.
Hotfix directo a main: solo urgencias de producción, con toda la batería; después
lleva el mismo cambio a develop.
Alta pendiente: si `gh variable get FLEET_DEVELOP --repo CAPDESIS/omnimon` no existe, la
admisión de develop falla y nadie promueve. Hasta el alta, el PR va a main con su
CI completa; no acumules cambios en develop.
<!-- fleet-develop:end -->

# OmniMon macmon Agent Guide

This repository contains the main OmniMon workspace. The real source of truth
for most product code lives under `v4/`.

## Repo layout

- `v4/apps/desktop/`: Svelte + TypeScript + Vite desktop frontend
- `v4/apps/desktop/src-tauri/`: Tauri host app
- `v4/crates/core/`: shared Rust logic
- `v4/crates/cli/`: CLI crate
- `v4/crates/tui/`: terminal UI crate
- `omnimon_landing/`: Astro landing site, nested checkout with its own git
  repo (`chochy2001/omnimon_landing`, own `.git`/remote; validated with
  `bun run test` / `bun run build` in that dir)
- `tools/macos-memory-guard/`: optional macOS LaunchAgent (`omnimon-memory-guard`).
  Validate with `bash tools/macos-memory-guard/memory-guard.sh selftest`. Do not
  auto-kill Warp, Chrome, agents, or `fseventsd`.

## Commands

### Frontend (`v4/apps/desktop`)

- `bun install`
- `bun run build`
- `bun run test`
- `bun run test:e2e`
- `bun run tauri build -- --debug --no-bundle`

### Rust workspace (`v4`)

- `cargo fmt --all`
- `cargo check --workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`

## Rules

- Use `bun`, not npm or yarn, for the desktop frontend.
- Keep user-facing replies in Spanish, but keep code and comments aligned with
  the repo's existing language conventions.
- Do not rename legacy paths like `macmon/` unless explicitly requested.
- If the landing-site source is incomplete locally, document that clearly and do
  not invent missing commands.

## Shared UI library: capdesis-ui

The Capdesis fleet library (`@capdesis/ui-astro`, `package:capdesis_ui`) is
**not required** for this desktop app. OmniMon desktop UI is Svelte 5 inside
Tauri; do not add `capdesis-ui` or a second Sentry SDK here. Landing
(`omnimon_landing`, separate git repo) stays Astro + Tailwind without
capdesis-ui unless a later product decision says otherwise.
