# OmniMon

[![CI](https://github.com/CAPDESIS/omnimon/actions/workflows/omnimon-ci.yml/badge.svg)](https://github.com/CAPDESIS/omnimon/actions) [![Version](https://img.shields.io/badge/version-6.8.2-brightgreen)](#) [![Rust Core](https://img.shields.io/badge/core-Rust_1.97.1-orange)](#) [![Tauri UI](https://img.shields.io/badge/ui-Tauri_2.13.1_+_Svelte_5.62.0-blue)](#) [![Platform](https://img.shields.io/badge/platform-macOS_|_Windows_|_Linux-lightgray)](#) [![License](https://img.shields.io/badge/license-MIT-green)](LICENSE) [![Sponsor](https://img.shields.io/badge/Sponsor-GitHub-ff69b4)](https://github.com/sponsors/chochy2001)

> **Release status (2026-11-30):** Workspace manifests (`v4/Cargo.toml`, `v4/apps/desktop/package.json`, `v4/apps/desktop/src-tauri/tauri.conf.json`) are at **6.8.2**, and GitHub Release **[`v6.8.2`](https://github.com/CAPDESIS/omnimon/releases/tag/v6.8.2)** is **Latest** (published `2026-11-30`). The Homebrew cask in [`distribution/homebrew/omnimon.rb`](distribution/homebrew/omnimon.rb) is pinned at **6.8.2** with the matching Universal DMG `sha256`. Verify with `gh release view --repo CAPDESIS/omnimon`.

```
  ___  __  __ _   _ ___ __  __  ___  _   _
 / _ \|  \/  | \ | |_ _|  \/  |/ _ \| \ | |
| | | | |\/| |  \| || || |\/| | | | |  \| |
| |_| | |  | | |\  || || |  | | |_| | |\  |
 \___/|_|  |_|_| \_|___|_|  |_|\___/|_| \_|
```

*Scroll down for Spanish / Desplazate hacia abajo para Espanol.*

![OmniMon v6.8.2 - Desktop App](v4/docs/assets/omnimon-screenshot.png)

OmniMon is a cross-platform system monitor built with Rust, Tauri, and Svelte. It provides real-time process telemetry, AI-assisted optimization, network security analysis, and browser tab management from a desktop app, CLI, or TUI.

## Tech Stack

- **Rust workspace (`v4/Cargo.toml`, `6.8.2`)**: Rust edition `2021` (CI toolchain `1.97.1`), `sysinfo 0.30`, `tokio 1`, `reqwest 0.13`, `keyring 3`, `aes-gcm 0.11`, `ed25519-dalek 3`, `pcap 1` (macOS), `aya 0.13` (Linux eBPF), `ratatui 0.30`, `clap 4.5`
- **Desktop host & UI (`v4/apps/desktop/`, `6.8.2`)**: Tauri `2.13.1`, Svelte `5.62.0`, TypeScript `6.0.3`, Vite `8.3.8`, Bun `1.4.x` (`1.4.5` in CI), Vitest `5.1.2`, Playwright `1.65.1`
- **AI standard**: **OpenRouter** preferred fleet AI standard (direct `api.openai.com` removed; enforced by `scripts/openrouter-only-validate.py`)

## Highlights

- **Real-time system monitoring** - CPU, memory, disk I/O, network throughput, and energy impact per process with 2-second refresh
- **AI-powered optimization** - Prefer **OpenRouter** (Capdesis fleet product AI standard, incl. `openai/...` models); desktop also has optional BYO-key paths (Anthropic, Gemini, Ollama) that are not the fleet product standard
- **Network intelligence** - Native packet capture (`pcap` on macOS, eBPF on Linux only when you supply a BPF object, since none is bundled; not available in Windows builds, which do not bundle WinDivert), connection analysis, DNS enrichment, and MITRE ATT&CK correlation
- **Browser tab control** - List, close, and focus tabs across Chrome, Safari, Brave, Edge, and Arc via CDP, AppleScript, and Windows UI Automation
- **Security & compliance** - CVE auditing, NIST SP 800-53 heartbeats, AES-256-GCM audit helpers, Ed25519 release signing
- **User profiles** - Preset configurations with customizable dashboard layouts, refresh intervals, and favorite processes
- **SRE automations** - User-defined rules for alerts and auto-actions with native OS notifications
- **Plugin system** - Extend monitoring with Lua plugins (`mlua`, restricted stdlib, 150ms timeout, 1MB memory limit; not a security sandbox)
- **Three interfaces** - Desktop GUI (`omnimon-desktop`, what the downloads install), plus CLI (`cli`) and interactive TUI (`omnimon-tui`) built from source
- **macOS Memory Guard** - Optional LaunchAgent (`tools/macos-memory-guard/`) that reaps idle leftovers without touching Warp, Chrome, agent CLIs, or `fseventsd`
- **Kill identity** - Desktop, CLI, and TUI kills target `(pid, start_time)`, not PID alone, so a recycled PID is not force-killed

## Directory Layout

```
omnimon/
├── v4/
│   ├── Cargo.toml                  # Workspace (core, cli, tui, omnimon-desktop; v6.8.2)
│   ├── Makefile                    # Dev & release test shortcuts
│   ├── crates/
│   │   ├── core/                   # Shared Rust telemetry, network, AI, security, crypto
│   │   ├── cli/                    # OmniMon CLI binary
│   │   └── tui/                    # Interactive terminal UI (ratatui)
│   └── apps/desktop/               # Svelte 5.62.0 + Vite 8.3.8 + Tauri 2.13.1 app
│       ├── package.json            # Frontend dependencies & scripts (Bun)
│       ├── src/                    # Svelte components, stores, IPC client, tests
│       ├── e2e/                    # Playwright E2E specs
│       └── src-tauri/              # Tauri Rust host & tauri.conf.json
├── tools/macos-memory-guard/       # Optional macOS LaunchAgent & classifier selftest
├── scripts/                        # CI, OpenRouter guard, CVE report, release signing scripts
├── distribution/homebrew/          # Homebrew cask definition (omnimon.rb, currently 6.8.2)
├── docs/                           # Architecture, CLI manual, roadmap, fleet status, audits
├── .github/workflows/              # omnimon-ci.yml, release-policy.yml and brew-audit.yml
└── omnimon_landing/                # Gitignored nested checkout (chochy2001/omnimon_landing)
```

## Quick Start

### macOS (Homebrew)

```bash
brew tap chochy2001/omnimon
brew install --cask omnimon
```

After install, open it from **Spotlight** (`Cmd + Space` -> "OmniMon") or in `/Applications/OmniMon.app`.

### First launch on macOS

The macOS builds are not signed with an Apple Developer ID or notarized yet, so Gatekeeper blocks them the first time (both the DMG and the Homebrew install).

1. Open OmniMon once and close the warning.
2. Open **System Settings**, then **Privacy & Security**, and scroll to **Security**.
3. Click **Open Anyway** next to the OmniMon message and confirm with your password.

If macOS says the app is damaged and shows no **Open Anyway** button, do not disable Gatekeeper or strip the quarantine attribute. Delete the download and [build from source](#build-from-source) until a notarized build is published.

### Windows

Download `OmniMon-6.8.2-Windows.msi` from the [latest release](https://github.com/CAPDESIS/omnimon/releases/latest).

### Linux

```bash
# Debian/Ubuntu - one-liner
curl -fsSL https://raw.githubusercontent.com/CAPDESIS/omnimon/main/scripts/install-web.sh | bash

# Or download .deb / .AppImage / .rpm from the latest release
```

### Build from Source

```bash
git clone https://github.com/CAPDESIS/omnimon.git
cd omnimon/v4
./setup-dev.sh   # Installs Rust, bun, Tauri CLI, OS deps
make dev         # Launches dev mode (Vite + Tauri hot-reload)
```

## Usage

### Desktop GUI

Launch OmniMon from your applications menu or system tray. The app runs in the background with a tray icon.

### CLI

The CLI and TUI are not part of the downloads: the DMG, Homebrew cask, MSI, AppImage, .deb and .rpm ship the desktop app only. To use them, build them from the `v4` folder of the source code (see [Build from Source](#build-from-source)).

```bash
cd omnimon/v4                                                       # cloned source
cargo run -p cli -- status                                          # System overview
cargo run -p cli -- status --format json                            # Machine-readable output
cargo run -p cli -- optimize --ai openrouter --target browsers      # AI optimization
cargo run -p cli -- network --top                                   # Network throughput
cargo run -p cli -- network --connections --filter tcp              # TCP connections
cargo run -p cli -- network --alerts --watch                        # Live alert stream
cargo run -p cli -- chat --ai openrouter "How can I reduce memory use in general?"
cargo run -p cli -- security-scan --cve-db ./cves.json              # CVE audit
cargo run -p cli -- rules list                                      # Security rules
cargo run -p cli -- release sign --version 6.8.2 ./omnimon          # Sign binary
cargo run -p cli -- doctor                                          # Health check
```

### TUI (Terminal UI)

```bash
cargo run -p cli -- tui
```

Interactive htop-style dashboard with process table, system gauges, and built-in AI chat. Keyboard-driven: `s` to sort, `K` to kill, `Tab` to switch panels.

## AI Providers

Capdesis fleet product AI standard is **OpenRouter only** (server-side proxy in cloud products; desktop: prefer OpenRouter user key). Do not treat direct `api.openai.com` / `OPENAI_API_KEY` as the product default.

| Provider | Model (default) | API Key Required | Notes |
|----------|----------------|-----------------|-------|
| **OpenRouter** | llama-3.2-3b (free) | Yes | **Preferred** fleet path (incl. `openai/...` models) |
| Anthropic | claude-haiku-4-5 | Yes | Optional desktop BYO-key residual |
| Gemini | gemini-2.0-flash | Yes | Optional desktop BYO-key residual |
| Ollama | llama3.2 (local) | No | Local only |

Direct OpenAI (`api.openai.com`) is removed fleet-wide: use OpenRouter with an `openai/...` model slug instead. Stored `openai` configs migrate automatically.

Store keys securely: `cargo run -p cli -- apikey --ai <provider> <key>` (stored in OS Keyring).

## Test, Lint, and CI

### Local Validation Commands

From `v4/`:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace -- --test-threads=1
```

From `v4/apps/desktop/`:

```bash
bun install --frozen-lockfile
bun run typecheck
bun run test
bun run test:coverage
bun run build
bun run test:e2e
```

From the repository root:

```bash
python3 scripts/openrouter-only-validate.py --root . --app omnimon
python3 scripts/test_cve_report.py
python3 scripts/test_release_pipeline.py -v
bash scripts/test-release-policy-lib.sh
bash tools/macos-memory-guard/memory-guard.sh selftest
```

### CI/CD Workflows

- [`.github/workflows/omnimon-ci.yml`](.github/workflows/omnimon-ci.yml): Public-repo GitHub-hosted workflow (`ubuntu-latest`, plus `macos-latest` and `windows-latest` on `workflow_dispatch` / releases). Enforces `rustfmt`, `clippy --all-targets -D warnings`, `cargo test --workspace`, `bun run typecheck`, `bun run test`, `bun run build`, Vitest coverage (`>= 85%` lines/functions/statements, `>= 70%` branches), RAW Rust workspace `cargo llvm-cov` (`>= 85%` lines), `openrouter-only-validate.py`, `memory-guard.sh selftest`, `test_release_pipeline.py`, `cargo audit`, `bun audit`, Playwright E2E, Ed25519 signing preflight, and multi-OS release builds.
- [`.github/workflows/release-policy.yml`](.github/workflows/release-policy.yml): Validates release workflow hygiene and runner isolation (`ubuntu-latest` for public repo) on a weekly Sunday schedule (`13 12 * * 0`) and `workflow_dispatch`.
- [`.github/workflows/brew-audit.yml`](.github/workflows/brew-audit.yml): Runs `brew audit --cask --strict` on the Homebrew cask when it changes, weekly (`57 12 * * 1`), and on `workflow_dispatch`.
- [`.github/dependabot.yml`](.github/dependabot.yml): Weekly automated dependency updates for Cargo (`/v4`), Bun (`/v4/apps/desktop`), and GitHub Actions (`/`). Security advisories are triaged against `cargo audit` / `bun audit --prod` and exact lockfile pins (`CVE_REPORT.md`).

### Environment Overrides

Runtime `OMNIMON_*` overrides (AI provider URLs, CrabNebula API base, Linux eBPF object path, CLI startup wait, desktop demo mode, and Playwright E2E port/reuse) are documented in [`SECURITY.md` (Section 10)](SECURITY.md#10-environment-variable-overrides-omnimon_).

## Documentation

| Document | Description |
|----------|-------------|
| [Fleet Status](docs/FLEET_STATUS.md) | Current release, main SHAs, landing parity, and open items |
| [Architecture](docs/ARCHITECTURE.md) | System architecture, data flow, and design decisions |
| [CLI Manual](docs/CLI_MANUAL.md) | Complete CLI reference with all commands and options |
| [Network Analysis](docs/NETWORK_ANALYSIS.md) | Network capture, alerts, and CLI workflows |
| [Commands Reference](COMMANDS_REFERENCE.md) | AI chat actions, CLI commands, and IPC catalog |
| [Roadmap](docs/ROADMAP.md) | Product roadmap and verified milestone status |
| [Contributing](CONTRIBUTING.md) | Development setup, PR guidelines, and conventions |
| [Changelog](CHANGELOG.md) | Version history |
| [Security](SECURITY.md) | Security policy and vulnerability reporting |
| [NIST Compliance](NIST_COMPLIANCE.md) | NIST SP 800-53 controls mapping |
| [CVE Report](CVE_REPORT.md) | Automated dependency CVE tracking |
| [Agent Guide](AGENTS.md) | Repository layout, commands, and agent rules |
| [Claude Instructions](CLAUDE.md) | Project rules, UI opacity ban, and infrastructure notes |

## Architecture Overview

```
+--------------------------------------------------------+
|                    Tauri Desktop App                   |
|  +----------------------+  +-------------------------+ |
|  |   Svelte 5 Frontend  |  |   Rust Backend (Tauri)  | |
|  |  +----------------+  |  |  +------------------+   | |
|  |  | Stores/State   |<-+--+->| IPC Commands     |   | |
|  |  | Components     |  |  |  | Automations      |   | |
|  |  | Virtual Scroll |  |  |  | Plugins (Lua)    |   | |
|  |  +----------------+  |  |  +--------+---------+   | |
|  +----------------------+  +-----------|-------------+ |
+----------------------------------------|---------------+
                                         |
+----------------------------------------v--------------+
|                   macmon_core (Rust)                  |
|  +---------+ +---------+ +----------+ +------------+  |
|  | metrics | | network | | security | |     ai     |  |
|  | watcher | | analysis| | audit    | | rules_eng. |  |
|  | killer  | | alerts  | | crypto   | | browser    |  |
|  +---------+ +---------+ +----------+ +------------+  |
+-------------------------------------------------------+
```

Four Cargo workspace crates in `v4/`: `core` (`macmon_core`), `cli`, `omnimon-tui`, and `omnimon-desktop` (Tauri).

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the full architecture document.

## License

[MIT](LICENSE)

## Support and Sponsorship

OmniMon is open-source software under the MIT license. Free to compile from source for personal use, and the pre-built installers are free to download from [GitHub Releases](https://github.com/CAPDESIS/omnimon/releases/latest). To support development and get premium support:

**[Sponsor OmniMon on GitHub Sponsors](https://github.com/sponsors/chochy2001)**

---

# OmniMon (Espanol)

OmniMon es un monitor de sistema multiplataforma construido con Rust, Tauri y Svelte. Proporciona telemetria de procesos en tiempo real, optimizacion asistida por IA, analisis de seguridad de red y gestion de pestanas del navegador desde una app de escritorio, CLI o TUI.

> **Estado de release (2026-11-30):** Los manifiestos del workspace están en **6.8.2** y el release **[`v6.8.2`](https://github.com/CAPDESIS/omnimon/releases/tag/v6.8.2)** está publicado como **Latest** (`2026-11-30`) en GitHub Releases. El cask de Homebrew en [`distribution/homebrew/omnimon.rb`](distribution/homebrew/omnimon.rb) está en **6.8.2** con el `sha256` del DMG universal correspondiente. Verifica con `gh release view --repo CAPDESIS/omnimon`.

> **Nota:** esta traduccion cubre todo el documento principal en espanol: Stack Tecnologico, Caracteristicas, Estructura del Repositorio, Inicio Rapido, Uso (GUI/CLI/TUI), Proveedores de IA, Pruebas/Lint/CI, Documentacion, Resumen de Arquitectura, Licencia y Apoyo.

## Stack Tecnologico

- **Workspace Rust (`v4/Cargo.toml`, `6.8.2`)**: Rust edition `2021` (toolchain CI `1.97.1`), `sysinfo 0.30`, `tokio 1`, `reqwest 0.13`, `keyring 3`, `aes-gcm 0.11`, `ed25519-dalek 3`, `pcap 1` (macOS), `aya 0.13` (Linux eBPF), `ratatui 0.30`, `clap 4.5`
- **Host de escritorio y UI (`v4/apps/desktop/`, `6.8.2`)**: Tauri `2.13.1`, Svelte `5.62.0`, TypeScript `6.0.3`, Vite `8.3.8`, Bun `1.4.x` (`1.4.5` en CI), Vitest `5.1.2`, Playwright `1.65.1`
- **Estandar de IA**: **OpenRouter** como estandar preferido de producto en la flota (`api.openai.com` directo eliminado; validado por `scripts/openrouter-only-validate.py`)

## Caracteristicas

- **Monitoreo en tiempo real** - CPU, memoria, disco, red y consumo energetico por proceso con refresco de 2 segundos
- **Optimizacion con IA** - Preferir **OpenRouter** (estandar flota Capdesis); rutas desktop BYO-key opcionales no son el estandar de producto
- **Inteligencia de red** - Captura nativa (`pcap` en macOS, eBPF en Linux solo si aportas un objeto BPF, porque no se incluye ninguno; no disponible en builds de Windows, que no incluyen WinDivert), analisis de conexiones, DNS y correlacion MITRE ATT&CK
- **Control de pestanas** - Listar, cerrar y enfocar pestanas en Chrome, Safari, Brave, Edge y Arc (Firefox solo se detecta como proceso; no admite gestion de pestanas)
- **Seguridad y cumplimiento** - Auditoria CVE, heartbeats NIST SP 800-53, utilidades AES-256-GCM, firma Ed25519
- **Perfiles de usuario** - Presets configurables con layouts de dashboard, intervalos de refresco y procesos favoritos
- **Automatizaciones SRE** - Reglas definidas por el usuario para alertas y acciones automaticas
- **Sistema de plugins** - Extiende el monitoreo con plugins Lua (stdlib restringida, 150ms, 1MB; no es un sandbox de seguridad)
- **Tres interfaces** - GUI de escritorio (`omnimon-desktop`, lo que instalan las descargas), más CLI (`cli`) e interfaz TUI interactiva (`omnimon-tui`) compiladas desde el código fuente
- **macOS Memory Guard** - LaunchAgent opcional (`tools/macos-memory-guard/`) que cierra leftovers idle sin tocar Warp, Chrome ni `fseventsd`
- **Identidad al matar** - Escritorio, CLI y TUI usan `(pid, start_time)`, no el PID solo

## Estructura del Repositorio

Consulta el arbol detallado en [Directory Layout](#directory-layout) (`v4/crates/{core,cli,tui}`, `v4/apps/desktop`, `tools/macos-memory-guard/`, `scripts/`, `distribution/homebrew/`, `docs/`, `.github/workflows/`).

## Inicio Rapido

### macOS (Homebrew)

```bash
brew tap chochy2001/omnimon
brew install --cask omnimon
```

El cask de Homebrew está alineado con el release más reciente (`6.8.2`).

### Primer arranque en macOS

Los builds de macOS todavía no están firmados con un Developer ID de Apple ni notarizados, así que Gatekeeper los bloquea la primera vez (tanto el DMG como la instalación con Homebrew).

1. Abre OmniMon una vez y cierra el aviso.
2. Abre **Ajustes del Sistema**, luego **Privacidad y seguridad**, y baja hasta **Seguridad**.
3. Pulsa **Abrir igualmente** junto al mensaje de OmniMon y confirma con tu contraseña.

Si macOS dice que la app está dañada y no aparece **Abrir igualmente**, no desactives Gatekeeper ni quites el atributo de cuarentena. Borra la descarga y [compila desde el código fuente](#compilar-desde-el-codigo-fuente) hasta que se publique un build notarizado.

### Windows

Descarga `OmniMon-6.8.2-Windows.msi` desde el [ultimo release](https://github.com/CAPDESIS/omnimon/releases/latest).

### Linux

```bash
# Debian/Ubuntu
curl -fsSL https://raw.githubusercontent.com/CAPDESIS/omnimon/main/scripts/install-web.sh | bash

# O descarga .deb / .AppImage / .rpm desde el ultimo release
```

### Compilar desde el Codigo Fuente

```bash
git clone https://github.com/CAPDESIS/omnimon.git
cd omnimon/v4
./setup-dev.sh
make dev
```

## Uso (GUI, CLI y TUI)

### GUI de Escritorio

Inicia OmniMon desde el menu de aplicaciones o la bandeja del sistema (`tray`); permanece activo en segundo plano.

### Uso del CLI

La CLI y la TUI no vienen en las descargas: el DMG, el cask de Homebrew, el MSI, el AppImage, el .deb y el .rpm traen solo la app de escritorio. Para usarlas, compílalas desde la carpeta `v4` del código fuente (ver [Compilar desde el Codigo Fuente](#compilar-desde-el-codigo-fuente)).

```bash
cd omnimon/v4                                                       # código clonado
cargo run -p cli -- status                                          # Vista general del sistema
cargo run -p cli -- status --format json                            # Salida estructurada
cargo run -p cli -- optimize --ai openrouter --target browsers      # Optimizacion con IA
cargo run -p cli -- network --top                                   # Throughput de red
cargo run -p cli -- chat --ai openrouter "Como puedo reducir el uso de memoria en general?"
cargo run -p cli -- security-scan                                   # Auditoria de seguridad
cargo run -p cli -- doctor                                          # Diagnostico del sistema
```

### TUI (Interfaz de Terminal)

```bash
cargo run -p cli -- tui
```

Panel interactivo estilo `htop` con tabla de procesos, medidores del sistema y chat IA integrado (`s` ordenar, `K` terminar con confirmacion, `Tab` cambiar panel).

## Proveedores de IA

Estandar de IA de producto Capdesis: **solo OpenRouter**. No usar `OPENAI_API_KEY` / `api.openai.com` como default de producto.

| Proveedor | Modelo (default) | Requiere API Key | Notas |
|-----------|-----------------|-----------------|-------|
| **OpenRouter** | llama-3.2-3b (gratis) | Si | **Preferido** (incl. modelos `openai/...`) |
| Anthropic | claude-haiku-4-5 | Si | Residual desktop BYO-key |
| Gemini | gemini-2.0-flash | Si | Residual desktop BYO-key |
| Ollama | llama3.2 (local) | No | Solo local |

OpenAI directo (`api.openai.com`) se elimino en toda la flota: usa OpenRouter con un slug de modelo `openai/...`. Las configs `openai` guardadas migran solas.

Guarda claves de forma segura: `cargo run -p cli -- apikey --ai <proveedor> <clave>` (almacenado en Keyring del OS).

## Pruebas, Lint y CI

- **Rust (`v4/`)**: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace -- --test-threads=1`
- **Frontend (`v4/apps/desktop/`)**: `bun install --frozen-lockfile`, `bun run typecheck`, `bun run test`, `bun run test:coverage`, `bun run build`, `bun run test:e2e`
- **Contratos y seguridad (raiz)**: `python3 scripts/openrouter-only-validate.py --root . --app omnimon`, `python3 scripts/test_docs_contract.py`, `python3 scripts/test_cve_report.py`, `python3 scripts/test_release_pipeline.py -v`
- **Workflows CI/CD**: ver [CI/CD Workflows](#cicd-workflows) arriba (`.github/workflows/omnimon-ci.yml`, `release-policy.yml`, `brew-audit.yml`, `.github/dependabot.yml`).

## Documentacion

| Documento | Descripcion |
|-----------|-------------|
| [Estado de Flota](docs/FLEET_STATUS.md) | Release publicado, SHAs de main y estado actual |
| [Arquitectura](docs/ARCHITECTURE.md) | Arquitectura del sistema y flujo de datos |
| [Manual CLI](docs/CLI_MANUAL.md) | Referencia completa del CLI |
| [Analisis de Red](docs/NETWORK_ANALYSIS.md) | Captura de red, alertas y workflows |
| [Referencia de Comandos](COMMANDS_REFERENCE.md) | Acciones AI, comandos CLI y catalogo IPC |
| [Roadmap](docs/ROADMAP.md) | Hoja de ruta y estado verificado |
| [Contribuir](CONTRIBUTING.md) | Setup de desarrollo y convenciones |

## Resumen de Arquitectura

Cuatro crates en el workspace Rust de `v4/`: `core` (`macmon_core`), `cli`, `omnimon-tui` y `omnimon-desktop` (host Tauri + frontend Svelte 5). Consulta [Architecture Overview](#architecture-overview) y [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Licencia

[MIT](LICENSE)

## Apoyo y Patrocinio

OmniMon es software de codigo abierto bajo licencia MIT. Gratis para compilar desde la fuente, y los instaladores pre-compilados se descargan gratis desde [GitHub Releases](https://github.com/CAPDESIS/omnimon/releases/latest). Para apoyar el desarrollo y obtener soporte premium:

**[Patrocina OmniMon en GitHub Sponsors](https://github.com/sponsors/chochy2001)**
