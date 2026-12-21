<!-- fleet-develop:start -->
## Integración de cambios

Comprueba `gh variable get FLEET_DEVELOP --repo CAPDESIS/omnimon` y las ramas remotas.
En modo `active`, crea tu rama desde `origin/develop` y dirige allí cada PR ordinario.
Prueba localmente el cambio y la regresión. Adjunta comandos y resultados al PR.
Espera el job `Verify integration diff` correcto para la base y cabecera vigentes.
Usa `safe-merge.sh` con squash para entrar a develop. Nunca despliegues desde esa rama.

El supervisor forma un lote diario o al reunir diez cambios. Reserva
`fleet-release/` para el supervisor. La promoción requiere la suite completa sobre
el candidato, merge con historial, CI del push exacto y comprobación de la entrega.
Corrige en develop con una regresión. Ante un fallo persistente detén la promoción.
No relajes pruebas, no compres capacidad y no publiques en tiendas por este flujo.

Durante el piloto conserva la ruta de entrega anterior para el trabajo ordinario.
Si el estado es desconocido o contradictorio, consulta al supervisor antes de integrar.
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
