# Security Policy

## Supported Versions

Only the current release series (v6.8.x, latest: v6.8.2) receives security fixes. Fixes ship as a new release; they are not backported to older series. Please update to the [latest release](https://github.com/CAPDESIS/omnimon/releases/latest) before reporting.

| Version | Supported          |
| ------- | ------------------ |
| v6.8.x  | :white_check_mark: |
| < v6.8  | :x:                |

## Reporting a Vulnerability

Please **DO NOT** open a public Issue to report security vulnerabilities.
Send an email directly to the maintainers or use GitHub's private "Security Advisories" feature. We will respond within a maximum of 48 hours.

## OmniMon Security Measures

### 1. Immutable & Secure Blocklists
OmniMon includes strict, OS-specific blocklists (`#[cfg(target_os)]`) embedded directly into the native Rust core (`v4/crates/core/src/killer.rs`).
*   **macOS:** Protects `kernel_task`, `launchd`, `WindowServer`, `coreaudiod`, etc.
*   **Windows:** Protects `smss.exe`, `csrss.exe`, `svchost.exe`, `lsass.exe`, etc.
*   **Linux:** Protects `systemd`, `init`, `dbus-daemon`, `xorg`, etc.

Even if the user or AI attempts to terminate these processes, the command will be natively denied, preventing kernel panics or OS crashes (Blue Screens).

### 2. Credential Storage (Native Keychain)
API keys for AI providers (OpenRouter, Anthropic, Gemini) and CrabNebula are **never** stored in plain text on disk.
We use the cross-platform `keyring` crate to abstract and delegate secure storage to the OS's cryptographic credential manager:
*   macOS: **Keychain Access**
*   Windows: **Credential Manager**
*   Linux: **Secret Service API (GNOME Keyring/KWallet)**

### 3. Commitment to MITRE ATT&CK
We continuously model our threats based on the MITRE ATT&CK framework to defend the system:
*   **T1059 (Command and Scripting Interpreter):** v4 removed the general dependency on Bash and injected/interpolated AppleScript (present in v3). Process/network introspection and termination run natively via Rust FFI/OS APIs; on macOS, browser tab enumeration and control still invoke `osascript` with strict positional `argv` (`osascript -e ... -- <args>`), avoiding shell/script string interpolation.
*   **T1552 (Unsecured Credentials):** Mitigated through our mandatory implementation of native Keychain/Credential Manager.
*   **T1548.002 (Bypass User Access Control):** OmniMon runs in user-space and does not request privilege escalation (`sudo`/`root`) for regular operations. Its ability to terminate processes is strictly limited to the current user session (UID match).

### 4. Ed25519 Release Signatures and SHA-256 Checksums
Starting with v5.0, every release binary is signed using Ed25519 cryptographic keys. Each artifact is accompanied by a SHA-256 checksum file. Users and automated systems can verify both the signature authenticity and file integrity before installation, ensuring that distributed binaries have not been tampered with.

### 5. Automated CVE Scanning
Our CI/CD lifecycle includes static analysis tools like `cargo-audit` and `bun audit` with an `audit-ci` fallback for continuous detection of Common Vulnerabilities and Exposures (CVEs), plus `Grype` report generation support (`.github/scripts/generate_nist_report.sh`). Both Rust (`cargo audit`) and JavaScript (`bun audit`, or `audit-ci` when Bun audit is unavailable) dependency trees are scanned before merging, blocking compromised transitive dependencies.

### 6. Input Sanitization for System Calls (Frontend -> Backend IPC)
All interactions between the frontend and native backend pass through a secure IPC bridge. This prevents malicious data injected from the frontend from compromising the system:
*   **AppleScript (`osascript`):** Browser tab control on macOS invokes `Command::new("osascript")` solely to enumerate/close/focus tabs (`v4/crates/core/src/browser.rs`). User-provided identifiers are never interpolated into AppleScript strings; they are passed strictly as positional arguments (`osascript -e ... -- <argv>`), eliminating command injection and RCE vectors.
*   **WebSockets (CDP):** Debugging session IDs are rigorously validated to prevent Path Traversal. Characters like `/`, `\`, `?`, and `#` are rejected.

### 7. IPC Rate Limiting (v6.3.0+)
All sensitive IPC commands are protected by a token bucket rate limiter (`rate_limit.rs`). This prevents internal DDoS from rapid frontend invocations:
*   **KILL profile:** 10 burst, 5/sec refill — process termination commands
*   **AI profile:** 10 burst, 2/sec refill — AI chat and analysis commands
*   **BROWSER profile:** 30 burst, 10/sec refill — browser tab control
*   **CONFIG profile:** 5 burst, 2/sec refill — configuration, automations, and plugin operations

### 8. Content Security Policy Hardening (v6.3.0+)
Strict CSP in `v4/apps/desktop/src-tauri/tauri.conf.json`:
`default-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'; script-src 'self'; object-src 'none'; base-uri 'self'; form-action 'none'; frame-ancestors 'none'`

All AI provider calls (OpenRouter, Anthropic, Gemini, and local Ollama at `http://localhost:11434` / `http://127.0.0.1:11434`) and CrabNebula Cloud uploads (`https://api.crabnebula.dev/v1`) originate from native Rust (`core::ai` / `core::cloud`) via Tauri IPC rather than browser `fetch`, so the webview `connect-src` stays restricted to `'self'`. `img-src 'self' data:` permits native process icons and inline SVG UI icons.

Cloud sync is a one-way encrypted telemetry upload: it is **not** a backup and cannot restore settings, rules, or preferences on another machine. Back up the local app data directory yourself if you need portability. In the desktop app it is opt-in: `sync_cloud` refuses to upload unless the saved `cloudSyncEnabled` preference is `true` (off by default), and the uploaded fields are listed in Cloud settings. In the CLI (not part of the downloads; run it from the `v4` folder of the source code), `cargo run -p cli -- cloud sync --report-path <file>` uploads only when you run it. The encryption key is HKDF-derived from the CrabNebula API key, which is also sent as the Bearer credential, so CrabNebula can decrypt the upload: encryption is not confidentiality from the server. For a local restore path, use `cargo run -p cli -- export-backup <path>` / `cargo run -p cli -- import-backup <path>` (settings, automation rules and plugin manifest in one JSON bundle; plugin scripts are not included).

### 9. Lua plugins (restricted stdlib, not a sandbox)
Embedded Lua 5.4 plugins load only `coroutine`/`table`/`string`/`utf8`/`math`. `io`, `os`, `package`, and `debug` are not loaded; `load`/`loadfile`/`dofile` are nilled. Memory (1 MiB) and instruction-budget (150 ms) limits apply. This is **not** a process/seccomp sandbox. Only install scripts you trust.

### 10. Environment Variable Overrides (`OMNIMON_*`)
The following runtime overrides are read by the native binaries and test harnesses (unset in standard production runs):

| Variable | Default | Effect & Egress Surface | Reader |
| --- | --- | --- | --- |
| `OMNIMON_OPENROUTER_API_URL` | `https://openrouter.ai/api/v1/chat/completions` | Overrides OpenRouter endpoint (permits custom/local HTTP test endpoints in Rust) | `v4/crates/core/src/ai.rs` |
| `OMNIMON_GEMINI_API_URL` | `https://generativelanguage.googleapis.com/v1beta/openai/chat/completions` | Overrides Gemini endpoint in Rust | `v4/crates/core/src/ai.rs` |
| `OMNIMON_ANTHROPIC_API_URL` | `https://api.anthropic.com/v1/messages` | Overrides Anthropic endpoint in Rust | `v4/crates/core/src/ai.rs` |
| `OMNIMON_OLLAMA_API_URL` | `http://localhost:11434/v1/chat/completions` | Overrides local Ollama chat endpoint (`http://` loopback by default) | `v4/crates/core/src/ai.rs`, `v4/crates/tui/src/event.rs` |
| `OMNIMON_CN_API_BASE` | `https://api.crabnebula.dev/v1` | Overrides CrabNebula Cloud API base URL (permits local `http://` mock servers) | `v4/crates/core/src/cloud.rs` |
| `OMNIMON_EBPF_OBJECT` | `/opt/omnimon/tcp_udp_sendmsg.bpf.o` | Overrides Linux eBPF object path loaded by `LinuxEbpfCollector`. The resolved file must be a `.bpf.o` under `/opt/omnimon`; anything else is rejected | `v4/crates/core/src/network.rs` |
| `OMNIMON_CLI_STARTUP_WAIT_MS` | `2500` | Maximum time the CLI waits for the first complete watcher sample (ms); `0` skips the wait | `v4/crates/cli/src/lib.rs` |
| `OMNIMON_DATA_DIR` | OS data directory + `com.omnimon.desktop` | Directory the CLI and the TUI read `preferences.json` from (`cargo run -p cli -- doctor` prints it). The desktop app ignores it | `v4/crates/core/src/settings.rs` |
| `OMNIMON_DEMO` | unset (disabled) | Enables synthetic desktop demo telemetry fixture when truthy | `v4/apps/desktop/src-tauri/src/lib.rs` |
| `OMNIMON_E2E_PORT` / `OMNIMON_E2E_REUSE` | `1420` / unset (`0`) | Playwright test-server port and opt-in server reuse | `v4/apps/desktop/playwright.config.ts` |

---

# Política de Seguridad (Español)

## Versiones Soportadas

Solo la serie de release actual (v6.8.x, última: v6.8.2) recibe correcciones de seguridad. Las correcciones se publican como un nuevo release y no se portan a series anteriores. Actualiza al [último release](https://github.com/CAPDESIS/omnimon/releases/latest) antes de reportar.

| Versión | Soportada          |
| ------- | ------------------ |
| v6.8.x  | :white_check_mark: |
| < v6.8  | :x:                |

## Reportar una Vulnerabilidad

Por favor, **NO** abras un Issue público para reportar vulnerabilidades de seguridad.
Envía un correo electrónico directamente a los mantenedores o utiliza la función "Security Advisories" privada de GitHub. Responderemos en un plazo máximo de 48 horas.

## Medidas de Seguridad de OmniMon

### 1. Blocklists Inmutables y Seguras
OmniMon incluye listas de bloqueo estrictas y divididas por plataforma (`#[cfg(target_os)]`) incrustadas directamente en el core nativo de Rust (`v4/crates/core/src/killer.rs`).
*   **macOS:** Protege `kernel_task`, `launchd`, `WindowServer`, `coreaudiod`, etc.
*   **Windows:** Protege `smss.exe`, `csrss.exe`, `svchost.exe`, `lsass.exe`, etc.
*   **Linux:** Protege `systemd`, `init`, `dbus-daemon`, `xorg`, etc.

Incluso si el usuario o la IA intenta terminar estos procesos, el comando será denegado nativamente, previniendo "kernel panics" o cuelgues del SO (Blue Screens).

### 2. Almacenamiento de Credenciales (Keychain Nativo)
Las claves de API de los proveedores de IA (OpenRouter, Anthropic, Gemini) y CrabNebula **nunca** se almacenan en texto plano en el disco.
Utilizamos el crate multiplataforma `keyring` para abstraer y delegar el almacenamiento seguro al manejador de credenciales criptográficas del Sistema Operativo:
*   macOS: **Keychain Access**
*   Windows: **Credential Manager**
*   Linux: **Secret Service API (GNOME Keyring/KWallet)**

### 3. Compromiso con MITRE ATT&CK
Modelamos constantemente nuestras amenazas basándonos en el framework MITRE ATT&CK para defender el sistema:
*   **T1059 (Command and Scripting Interpreter):** La v4 eliminó la dependencia general de Bash y de AppleScript inyectado/interpolado (presentes en v3). La introspección de procesos/red y su terminación se ejecutan de forma nativa mediante FFI/APIs del SO en Rust; en macOS, la enumeración y control de pestañas del navegador sigue invocando `osascript` con `argv` posicional estricto (`osascript -e ... -- <args>`), sin interpolación de cadenas.
*   **T1552 (Unsecured Credentials):** Mitigado a través de nuestra implementación obligatoria de Keychain/Credential Manager nativo.
*   **T1548.002 (Bypass User Access Control):** OmniMon se ejecuta en modo usuario (User-space) y no solicita escalada de privilegios (`sudo`/`root`) para operaciones regulares. Su capacidad de terminar procesos se limita estrictamente a la sesión de usuario actual (UID match).

### 4. Firmas Ed25519 de Release y Checksums SHA-256
A partir de la v5.0, cada binario de release se firma con claves criptográficas Ed25519. Cada artefacto va acompañado de un archivo de checksum SHA-256. Los usuarios y sistemas automatizados pueden verificar tanto la autenticidad de la firma como la integridad del archivo antes de la instalación, asegurando que los binarios distribuidos no han sido manipulados.

### 5. Escaneos de CVEs Automatizados
Nuestro ciclo de CI/CD incluye herramientas de análisis estático como `cargo-audit` y `bun audit` con respaldo de `audit-ci` para la detección continua de Vulnerabilidades y Exposiciones Comunes (CVE), además de soporte de reportes `Grype` (`.github/scripts/generate_nist_report.sh`). Tanto el árbol de dependencias de Rust (`cargo audit`) como el de JavaScript (`bun audit`, o `audit-ci` cuando Bun audit no esté disponible) se escanean antes de fusionar cambios, bloqueando dependencias transitivas comprometidas.

### 6. Sanitización de Entradas para Llamadas al Sistema (Frontend -> Backend IPC)
Todas las interacciones entre el frontend y el backend nativo pasan a través de un puente de IPC Seguro. Esto previene que datos maliciosos inyectados desde el frontend comprometan el sistema:
*   **AppleScript (`osascript`):** El control de pestañas en macOS invoca `Command::new("osascript")` únicamente para listar/cerrar/enfocar pestañas (`v4/crates/core/src/browser.rs`). Los identificadores proporcionados por el usuario nunca se concatenan en cadenas AppleScript; se pasan estrictamente como argumentos posicionales (`osascript -e ... -- <argv>`), eliminando vectores de inyección y RCE.
*   **WebSockets (CDP):** Los IDs de sesión de depuración están rigurosamente validados para evitar el *Path Traversal*. Se rechazan los caracteres como `/`, `\`, `?` y `#`, lo que garantiza que las conexiones solo puedan abrirse contra los *endpoints* permitidos del Chrome Debugging Protocol.

### 7. Rate Limiting en IPC (v6.3.0+)
Todos los comandos IPC sensibles están protegidos por un rate limiter de tipo token bucket (`rate_limit.rs`). Esto previene DDoS interno desde invocaciones rápidas del frontend:
*   **Perfil KILL:** 10 burst, 5/seg refill — comandos de terminación de procesos
*   **Perfil AI:** 10 burst, 2/seg refill — chat y análisis con IA
*   **Perfil BROWSER:** 30 burst, 10/seg refill — control de pestañas del navegador
*   **Perfil CONFIG:** 5 burst, 2/seg refill — configuración, automatizaciones y operaciones de plugins

### 8. Endurecimiento de CSP (v6.3.0+)
CSP estricto en `v4/apps/desktop/src-tauri/tauri.conf.json`:
`default-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'; script-src 'self'; object-src 'none'; base-uri 'self'; form-action 'none'; frame-ancestors 'none'`

Todas las llamadas a proveedores de IA (OpenRouter, Anthropic, Gemini y Ollama local en `http://localhost:11434` / `http://127.0.0.1:11434`) y CrabNebula Cloud (`https://api.crabnebula.dev/v1`) se originan en Rust nativo (`core::ai` / `core::cloud`) vía IPC de Tauri y no mediante `fetch` del webview, manteniendo `connect-src` acotado a `'self'`. `img-src 'self' data:` habilita los iconos nativos de procesos y SVG en línea.

La sincronización cloud es una subida de telemetría cifrada en un solo sentido: **no** es una copia de seguridad y no puede restaurar ajustes, reglas ni preferencias en otra máquina. Haz tu propia copia del directorio de datos local si necesitas portabilidad. En la app de escritorio requiere consentimiento: `sync_cloud` se niega a subir si la preferencia guardada `cloudSyncEnabled` no es `true` (desactivada por defecto), y los campos que se suben se listan en los ajustes de Cloud. En la CLI (no viene en las descargas; se ejecuta desde la carpeta `v4` del código fuente), `cargo run -p cli -- cloud sync --report-path <archivo>` solo sube cuando lo ejecutas. La clave de cifrado se deriva con HKDF de la clave API de CrabNebula, que también viaja como credencial Bearer, así que CrabNebula puede descifrar lo subido: el cifrado no da confidencialidad frente al servidor. Como ruta local de restauración usa `cargo run -p cli -- export-backup <ruta>` / `cargo run -p cli -- import-backup <ruta>` (ajustes, reglas de automatización y manifiesto de plugins en un único bundle JSON; los scripts de plugins no se incluyen).

### 9. Plugins Lua (stdlib restringida, no es sandbox)
Los plugins Lua 5.4 embebidos cargan solo `coroutine`/`table`/`string`/`utf8`/`math`. No se cargan `io`, `os`, `package` ni `debug`; `load`/`loadfile`/`dofile` se anulan. Hay tope de memoria (1 MiB) y presupuesto de instrucciones (150 ms). **No** es un sandbox de proceso/seccomp. Solo instala scripts de confianza.

### 10. Overrides por Variables de Entorno (`OMNIMON_*`)
Consulta la tabla en la sección 10 en inglés (arriba) para el inventario completo de variables `OMNIMON_*`, sus valores por defecto, alcance HTTP/red y archivos lectores.
