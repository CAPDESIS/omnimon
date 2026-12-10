# OmniMon Roadmap

## Status Update (v6.8.2)

The sections below started as a v4.1 roadmap and were reconciled against `origin/main` (v6.8.2).
Current implementation status for core security/network stack:

- [x] Native network telemetry backends: `libpcap` (macOS) and `eBPF/aya` (Linux) with `network-capture` enabled; on Windows `network-capture` is disabled in `v4/apps/desktop/src-tauri/Cargo.toml` and `v4/crates/core/src/network.rs` reports `NetworkCaptureBackend::Unsupported` (aggregate RX/TX via `sysinfo::Networks` remains active; WinDivert is only behind an unenabled `cfg` stub)
- [x] Per-process network throughput and recent connection events (IP/port/protocol) on macOS/Linux
- [x] SuperProcess aggregation enriched with network throughput
- [x] MITRE ATT&CK mapping for suspicious memory/network behavior
- [x] NIST 800-53 Security Heartbeat generation + encrypted persistence (AES-256-GCM)
- [x] Dynamic AI Rules Engine with versioned JSON schema (`schema_version: 1`)
- [x] Tauri IPC bridge: `apply_ai_rules`, `get_ai_rules_schema`, and `security-alert` event emission

Reference files:

- `v4/crates/core/AI_RULES_SCHEMA.v1.json`
- `v4/crates/core/src/rules_engine.rs`
- `v4/crates/core/src/network.rs`
- `v4/crates/core/src/watcher.rs`

## Implemented Features

### Core Process Monitor
- [x] Real-time process table with Name, Detail, Group, RAM, CPU, Uptime, PID, State columns
- [x] Virtual scroll rendering 2000+ processes at 60 FPS
- [x] Process search/filter by name, PID, or group (150ms debounce)
- [x] Process grouping (collapsible groups with aggregate RAM/CPU)
- [x] Browser process aggregation (all Chrome helpers grouped under "Chrome" with total RAM)
- [x] Select all / select none / multi-select processes
- [x] Kill selected processes with confirmation dialog
- [x] Kill single process with confirmation dialog
- [x] Process detail modal (Cmd+I or double-click)
- [x] Column visibility customization (show/hide columns)
- [x] Column reorder (drag up/down in settings)
- [x] Keyboard shortcuts: Cmd+F (search), Cmd+I (detail), Cmd+=/- (zoom), Del (close)

### Browser Tab Management
- [x] Live browser tab listing (Chrome, Safari, Brave, Edge, Arc)
- [x] Tab display with title, domain, and URL
- [x] Close individual tabs with confirmation
- [x] Select multiple tabs and close selected with confirmation
- [x] Close all tabs for a browser with confirmation
- [x] Click tab title to focus/navigate to it in the browser
- [x] Tab search/filter (shared with process search)
- [x] Browser sections with tab count and RAM usage
- [x] Sticky browser headers and column headers when scrolling
- [x] Resize divider for tab panel height (persisted across restarts)

### AI Integration
- [x] Multi-provider support: OpenRouter (preferred fleet standard, including `openai/...` slugs), Anthropic, Gemini, Ollama (direct OpenAI API removed)
- [x] AI Analyze button in toolbar (process optimization suggestions)
- [x] AI profile selection: General, Developer, Gaming, Battery Saver
- [x] Ask AI in process detail modal (contextual analysis with tab info)
- [x] AI suggestions panel with per-suggestion kill button
- [x] API key validation before saving (test request to provider)
- [x] API key whitespace trimming
- [x] Secure credential storage via native OS keychain

### Network, UI & CLI (Implemented Since v4.1)
- [x] Network traffic monitoring: `sysinfo::Networks` throughput cross-platform plus `NetworkDashboard.svelte`, `ProcessNetworkView.svelte`, and `omnimon network` CLI (packet capture enabled on macOS/Linux; `Unsupported` on Windows)
- [x] Window resizing: main window configured with `resizable: true`, `minWidth: 800`, `minHeight: 400` in `v4/apps/desktop/src-tauri/tauri.conf.json`
- [x] Text overflow / overlap prevention: `text-overflow: ellipsis` truncation in `ProcessTable.svelte` and `ChromeTabManager.svelte`
- [x] Multi-language UI: English and Spanish UI localization via `v4/apps/desktop/src/lib/i18n.ts` (`locales/en.json`, `locales/es.json`) with `#locale-select` in settings
- [x] CLI interactive TUI mode (`omnimon tui`, `v4/crates/tui/`) and JSON output (`--format json` on `status` and `network` in `v4/crates/cli/src/lib.rs`)

### Settings & Preferences (Persisted)
- [x] Font size A+/A- with actual UI scaling (all components use calc())
- [x] Max font size raised to 24 for accessibility
- [x] Light/Dark/Auto theme toggle
- [x] Configurable IDLE threshold (CPU% to define idle, 0.1-10.0)
- [x] AI provider and model configuration
- [x] Column visibility and order
- [x] Tab panel height
- [x] All preferences saved to disk and restored on launch

### Security
- [x] Per-OS immutable blocklists (macOS/Windows/Linux critical processes)
- [x] Native keychain for API key storage (never plain text)
- [x] IPC type validation on every response
- [x] AppleScript RCE mitigation (positional args, no string interpolation)
- [x] CDP WebSocket path traversal prevention
- [x] User-space execution only (no sudo/root)
- [x] MITRE ATT&CK compliance (T1059, T1552, T1548.002)
- [x] Automated CVE scanning via `cargo-audit` and `bun audit` / `audit-ci` (no `.github/dependabot.yml` configured)

### Documentation
- [~] PARTIAL: bilingual documentation (English + Spanish) for `README.md`, `CONTRIBUTING.md`, `SECURITY.md`, and `v4/docs/ROADMAP.md` (`CHANGELOG.md` uses mixed single-language entries by release: English for 1.x-6.0.1 and 6.8.x, Spanish for 6.1.0-6.7.0; `AUDIT_ARCHITECTURE.md` is Spanish-only; no root `ARCHITECTURE.md`)
- [x] License: pure MIT license (`LICENSE`; no Commons Clause)
- [x] No AI attribution in repository

### Testing & CI
- [x] Frontend test suite (`vitest` + `@testing-library/svelte`)
- [x] Rust test suite (unit + integration + `mockito` servers)
- [x] Zero build warnings (`vite build`)
- [x] CI/CD: `cargo fmt`, `clippy`, and test jobs on macOS/Windows/Linux

---

## Pending / Future Features

### High Priority

#### [ ] PENDIENTE — Safari Tab Detection Debugging
Safari tabs are implemented in the Rust backend (`v4/crates/core/src/browser.rs`) but may not appear in the frontend for some users without macOS Automation permissions (`System Settings > Privacy & Security > Automation`) or `Allow JavaScript from Apple Events` in Safari's Develop menu.

#### [ ] PENDIENTE — AI-Powered Contextual Tab Closing
Allow users to describe what they were working on (e.g., "I was studying React") and have the AI analyze all open tabs to suggest which ones to close, grouping them by relevance with a selectable confirmation list.

### Medium Priority

#### [ ] PENDIENTE — Tab Enrichment
- [ ] PENDIENTE: Show how long each tab has been open
- [ ] PENDIENTE: Show if the tab is actively loading or idle
- [ ] PENDIENTE: Show estimated memory usage per tab (when available via CDP)

#### [ ] PENDIENTE — Full Desktop Export Functionality
Export full process lists and browser tab data as JSON or CSV from the desktop UI with historical/peak tracking (CLI `--format json` and `NetworkMap` snapshot export already exist).

#### [ ] PENDIENTE — Custom Application Logo
Design and implement a dedicated OmniMon brand logo replacing the existing Tauri bundle icon set (`v4/apps/desktop/src-tauri/icons/`).

### Low Priority / Future Releases

#### [ ] PENDIENTE — SaaS Hosting
- [ ] PENDIENTE: Hosted version where users pay a subscription instead of managing their own API keys
- [ ] PENDIENTE: Domain and landing page for the service
- [ ] PENDIENTE: Managed AI provider integration (no user API key needed)
- [ ] PENDIENTE: Self-hosting option for advanced users

#### [ ] PENDIENTE — App Store Distribution
- [ ] PENDIENTE: macOS App Store (Apple Developer account, notarization)
- [ ] PENDIENTE: Microsoft Store (Windows)
- [ ] PENDIENTE: Snap Store / Flathub (Linux)

#### [ ] PENDIENTE — iOS / Android Support
Explore feasibility of a Tauri v2 mobile companion app for remote system monitoring.

#### [ ] PENDIENTE — Full Cross-Platform Deep Network Analysis
Wireshark-style packet inspection across all OSes, including Windows (currently `network-capture` is disabled on Windows and falls back to `NetworkCaptureBackend::Unsupported`).

#### [ ] PENDIENTE — Remaining CLI Enhancements
- [ ] PENDIENTE: Remote monitoring via SSH tunnel
- [ ] PENDIENTE: Daemon mode with alerts

#### [ ] PENDIENTE — Linux Distribution Testing
Verify compatibility across major distros (Ubuntu, Fedora, Arch, Debian) and document distro-specific setup requirements (`libwebkit2gtk` versions, Secret Service availability).

---

# Hoja de Ruta de OmniMon (Espanol)

## Actualizacion de Estado (v6.8.2)

Las secciones siguientes comenzaron como hoja de ruta v4.1 y fueron conciliadas contra `origin/main` (v6.8.2):

- [x] Backends nativos de telemetria de red: `libpcap` (macOS) y `eBPF/aya` (Linux) con `network-capture` habilitado; en Windows `network-capture` esta deshabilitado en `v4/apps/desktop/src-tauri/Cargo.toml` y `v4/crates/core/src/network.rs` reporta `NetworkCaptureBackend::Unsupported` (el trafico agregado RX/TX via `sysinfo::Networks` sigue activo; WinDivert solo existe detras de un `cfg` deshabilitado)
- [x] Throughput de red por proceso y eventos de conexion recientes (IP/puerto/protocolo) en macOS/Linux
- [x] Agregacion SuperProcess enriquecida con throughput de red
- [x] Mapeo MITRE ATT&CK para comportamiento sospechoso de memoria/red
- [x] Generacion de Heartbeat de Seguridad NIST 800-53 + persistencia cifrada (AES-256-GCM)
- [x] Motor dinamico de reglas de IA con esquema JSON versionado (`schema_version: 1`)
- [x] Puente IPC de Tauri: `apply_ai_rules`, `get_ai_rules_schema` y emision de eventos `security-alert`

## Funcionalidades Implementadas

### Monitor de Procesos
- [x] Tabla de procesos en tiempo real con columnas: Nombre, Detalle, Grupo, RAM, CPU, Tiempo, PID, Estado
- [x] Scroll virtual renderizando 2000+ procesos a 60 FPS
- [x] Busqueda/filtro de procesos por nombre, PID o grupo (debounce 150ms)
- [x] Agrupacion de procesos (grupos colapsables con RAM/CPU agregado)
- [x] Agregacion de procesos del navegador (todos los helpers de Chrome agrupados bajo "Chrome" con RAM total)
- [x] Seleccionar todo / deseleccionar / multi-seleccion de procesos
- [x] Cerrar procesos seleccionados con dialogo de confirmacion
- [x] Cerrar proceso individual con dialogo de confirmacion
- [x] Modal de detalle de proceso (Cmd+I o doble clic)
- [x] Personalizacion de visibilidad de columnas (mostrar/ocultar)
- [x] Reordenamiento de columnas (mover arriba/abajo en ajustes)
- [x] Atajos de teclado: Cmd+F (buscar), Cmd+I (detalle), Cmd+=/- (zoom), Del (cerrar)

### Gestion de Pestanas del Navegador
- [x] Listado de pestanas en vivo (Chrome, Safari, Brave, Edge, Arc)
- [x] Visualizacion de pestanas con titulo, dominio y URL
- [x] Cerrar pestanas individuales con confirmacion
- [x] Seleccionar multiples pestanas y cerrar seleccionadas con confirmacion
- [x] Cerrar todas las pestanas de un navegador con confirmacion
- [x] Clic en titulo de pestana para navegar/enfocar en el navegador
- [x] Busqueda/filtro de pestanas (compartido con busqueda de procesos)
- [x] Secciones por navegador con conteo de pestanas y uso de RAM
- [x] Encabezados fijos (sticky) al hacer scroll
- [x] Divisor redimensionable para panel de pestanas (persistido entre reinicios)

### Integracion con IA
- [x] Soporte multi-proveedor: OpenRouter (estandar de la flota, incluyendo modelos `openai/...`), Anthropic, Gemini, Ollama (API directa de OpenAI eliminada)
- [x] Boton "AI Analyze" en barra de herramientas (sugerencias de optimizacion)
- [x] Seleccion de perfil de IA: General, Desarrollador, Gaming, Ahorro de Bateria
- [x] "Ask AI" en modal de detalle (analisis contextual con info de pestanas)
- [x] Panel de sugerencias de IA con boton de cerrar por sugerencia
- [x] Validacion de API key antes de guardar (peticion de prueba al proveedor)
- [x] Limpieza de espacios en API key
- [x] Almacenamiento seguro de credenciales via keychain nativo del SO

### Red, UI y CLI (Implementado Desde v4.1)
- [x] Monitoreo de trafico de red: metricas de `sysinfo::Networks` multiplataforma mas `NetworkDashboard.svelte`, `ProcessNetworkView.svelte` y CLI `omnimon network` (captura de paquetes en macOS/Linux; `Unsupported` en Windows)
- [x] Redimensionamiento de ventana: ventana principal configurada con `resizable: true`, `minWidth: 800`, `minHeight: 400` en `v4/apps/desktop/src-tauri/tauri.conf.json`
- [x] Prevencion de superposicion de texto: truncado con `text-overflow: ellipsis` en `ProcessTable.svelte` y `ChromeTabManager.svelte`
- [x] UI multi-idioma: interfaz localizada en ingles y espanol mediante `v4/apps/desktop/src/lib/i18n.ts` (`locales/en.json`, `locales/es.json`) con selector `#locale-select` en ajustes
- [x] Modo TUI interactivo en CLI (`omnimon tui`, `v4/crates/tui/`) y salida JSON (`--format json` en `status` y `network` en `v4/crates/cli/src/lib.rs`)

### Ajustes y Preferencias (Persistidas)
- [x] Tamano de fuente A+/A- con escalado real de UI (todos los componentes usan calc())
- [x] Tamano maximo de fuente aumentado a 24 para accesibilidad
- [x] Selector de tema Claro/Oscuro/Automatico
- [x] Umbral IDLE configurable (% de CPU para definir inactivo, 0.1-10.0)
- [x] Configuracion de proveedor y modelo de IA
- [x] Visibilidad y orden de columnas
- [x] Altura del panel de pestanas
- [x] Todas las preferencias guardadas en disco y restauradas al iniciar

### Seguridad
- [x] Blocklists inmutables por SO (procesos criticos de macOS/Windows/Linux)
- [x] Keychain nativo para almacenamiento de API keys (nunca en texto plano)
- [x] Validacion de tipos IPC en cada respuesta
- [x] Mitigacion de RCE en AppleScript (argumentos posicionales, sin interpolacion)
- [x] Prevencion de Path Traversal en WebSocket CDP
- [x] Ejecucion en espacio de usuario (sin sudo/root)
- [x] Cumplimiento MITRE ATT&CK (T1059, T1552, T1548.002)
- [x] Escaneo automatizado de CVEs via `cargo-audit` y `bun audit` / `audit-ci` (sin `.github/dependabot.yml` configurado)

### Documentacion
- [x] Documentacion bilingue (ingles + espanol) para `README.md`, `CONTRIBUTING.md`, `SECURITY.md` y `v4/docs/ROADMAP.md` (`CHANGELOG.md` usa entradas mixtas de un solo idioma por version: ingles para 1.x-6.0.1 y 6.8.x, espanol para 6.1.0-6.7.0; `AUDIT_ARCHITECTURE.md` solo en espanol; sin `ARCHITECTURE.md` raiz)
- [x] Licencia: MIT pura (`LICENSE`; sin Commons Clause)
- [x] Sin atribucion de IA en el repositorio

### Pruebas y CI
- [x] Suite de pruebas frontend (`vitest` + `@testing-library/svelte`)
- [x] Suite de pruebas Rust (unitarias + integracion + servidores `mockito`)
- [x] Cero advertencias de build (`vite build`)
- [x] CI/CD: `cargo fmt`, `clippy` y pruebas en macOS/Windows/Linux

---

## Funcionalidades Pendientes / Futuras

### Alta Prioridad

#### [ ] PENDIENTE — Depuracion de Deteccion de Pestanas de Safari
Las pestanas de Safari estan implementadas en el backend Rust (`v4/crates/core/src/browser.rs`) pero pueden no aparecer para algunos usuarios sin permisos de Automatizacion en macOS (`Ajustes del Sistema > Privacidad y Seguridad > Automatizacion`) o "Permitir JavaScript de Apple Events" en el menu Desarrollador de Safari.

#### [ ] PENDIENTE — Cierre Contextual de Pestanas con IA
Permitir a los usuarios describir en que estaban trabajando (ej. "Estaba estudiando React") y que la IA analice todas las pestanas abiertas para sugerir cuales cerrar, agrupandolas por relevancia con una lista seleccionable para confirmacion.

### Prioridad Media

#### [ ] PENDIENTE — Enriquecimiento de Pestanas
- [ ] PENDIENTE: Mostrar cuanto tiempo lleva abierta cada pestana
- [ ] PENDIENTE: Mostrar si la pestana esta cargando activamente o inactiva
- [ ] PENDIENTE: Mostrar uso estimado de memoria por pestana (cuando este disponible via CDP)

#### [ ] PENDIENTE — Funcionalidad Completa de Exportacion en Desktop
Exportar lista completa de procesos y datos de pestanas como JSON o CSV desde la interfaz desktop con historial y picos (la salida `--format json` del CLI y el snapshot de `NetworkMap` ya existen).

#### [ ] PENDIENTE — Logo Personalizado
Disenar e implementar un logo propio de OmniMon para reemplazar el conjunto actual de iconos del bundle de Tauri (`v4/apps/desktop/src-tauri/icons/`).

### Baja Prioridad / Futuras Versiones

#### [ ] PENDIENTE — Hosting SaaS
- [ ] PENDIENTE: Version hosteada donde los usuarios pagan suscripcion en vez de gestionar sus propias API keys
- [ ] PENDIENTE: Dominio y landing page del servicio
- [ ] PENDIENTE: Integracion administrada de proveedores de IA (sin API key del usuario)
- [ ] PENDIENTE: Opcion de auto-hosting para usuarios avanzados

#### [ ] PENDIENTE — Distribucion en Tiendas de Aplicaciones
- [ ] PENDIENTE: macOS App Store (requiere cuenta Apple Developer y notarizacion)
- [ ] PENDIENTE: Microsoft Store (Windows)
- [ ] PENDIENTE: Snap Store / Flathub (Linux)

#### [ ] PENDIENTE — Soporte iOS / Android
Explorar viabilidad de app companera movil con targets moviles de Tauri v2 para monitoreo remoto.

#### [ ] PENDIENTE — Analisis Profundo de Red Multiplataforma
Inspeccion de paquetes estilo Wireshark en todos los SO, incluyendo Windows (actualmente `network-capture` esta deshabilitado en Windows y reporta `NetworkCaptureBackend::Unsupported`).

#### [ ] PENDIENTE — Mejoras Restantes del CLI
- [ ] PENDIENTE: Monitoreo remoto via tunel SSH
- [ ] PENDIENTE: Modo daemon con alertas

#### [ ] PENDIENTE — Pruebas en Distribuciones Linux
Verificar compatibilidad en distros principales (Ubuntu, Fedora, Arch, Debian) y documentar requisitos especificos por distro (versiones de `libwebkit2gtk`, disponibilidad de Secret Service).
