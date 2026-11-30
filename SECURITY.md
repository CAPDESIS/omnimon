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
*   **T1059 (Command and Scripting Interpreter):** v4 removed the general dependency on Bash and injected AppleScript (present in v3). All introspection and process termination are done natively at the FFI/OS API level with Rust, mitigating command injection attacks.
*   **T1552 (Unsecured Credentials):** Mitigated through our mandatory implementation of native Keychain/Credential Manager.
*   **T1548.002 (Bypass User Access Control):** OmniMon runs in user-space and does not request privilege escalation (`sudo`/`root`) for regular operations. Its ability to terminate processes is strictly limited to the current user session (UID match).

### 4. Ed25519 Release Signatures and SHA-256 Checksums
Starting with v5.0, every release binary is signed using Ed25519 cryptographic keys. Each artifact is accompanied by a SHA-256 checksum file. Users and automated systems can verify both the signature authenticity and file integrity before installation, ensuring that distributed binaries have not been tampered with.

### 5. Automated CVE Scanning
Our CI/CD lifecycle includes static analysis tools like `cargo-audit` and `bun audit` with an `audit-ci` fallback for continuous detection of Common Vulnerabilities and Exposures (CVEs), plus `Grype` report generation support (`.github/scripts/generate_nist_report.sh`). Both Rust (`cargo audit`) and JavaScript (`bun audit`, or `audit-ci` when Bun audit is unavailable) dependency trees are scanned before merging, blocking compromised transitive dependencies.

### 6. Input Sanitization for System Calls (Frontend -> Backend IPC)
All interactions between the frontend and native backend pass through a secure IPC bridge. This prevents malicious data injected from the frontend from compromising the system:
*   **AppleScript:** User-provided identifiers are never directly concatenated into AppleScript strings. They are passed as positional arguments, eliminating Remote Code Execution (RCE) vectors.
*   **WebSockets (CDP):** Debugging session IDs are rigorously validated to prevent Path Traversal. Characters like `/`, `\`, `?`, and `#` are rejected.

### 7. IPC Rate Limiting (v6.3.0+)
All sensitive IPC commands are protected by a token bucket rate limiter (`rate_limit.rs`). This prevents internal DDoS from rapid frontend invocations:
*   **KILL profile:** 10 burst, 5/sec refill — process termination commands
*   **AI profile:** 10 burst, 2/sec refill — AI chat and analysis commands
*   **BROWSER profile:** 30 burst, 10/sec refill — browser tab control
*   **CONFIG profile:** 5 burst, 2/sec refill — configuration, automations, and plugin operations

### 8. Content Security Policy Hardening (v6.3.0+)
Strict CSP in `tauri.conf.json`: `object-src 'none'; base-uri 'self'`. Only `self` plus explicitly allowed LLM API domains (OpenRouter, Anthropic, Gemini) are permitted for network connections.

### 9. Lua plugins (restricted stdlib, not a sandbox)
Embedded Lua 5.4 plugins load only `coroutine`/`table`/`string`/`utf8`/`math`. `io`, `os`, `package`, and `debug` are not loaded; `load`/`loadfile`/`dofile` are nilled. Memory (1 MiB) and instruction-budget (150 ms) limits apply. This is **not** a process/seccomp sandbox. Only install scripts you trust.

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
*   **T1059 (Command and Scripting Interpreter):** La v4 eliminó la dependencia general de Bash y AppleScript inyectado (presentes en v3). Toda la introspección y finalización de procesos se hace a nivel de FFI/OS API con Rust de forma nativa, mitigando ataques de inyección de comandos.
*   **T1552 (Unsecured Credentials):** Mitigado a través de nuestra implementación obligatoria de Keychain/Credential Manager nativo.
*   **T1548.002 (Bypass User Access Control):** OmniMon se ejecuta en modo usuario (User-space) y no solicita escalada de privilegios (`sudo`/`root`) para operaciones regulares. Su capacidad de terminar procesos se limita estrictamente a la sesión de usuario actual (UID match).

### 4. Firmas Ed25519 de Release y Checksums SHA-256
A partir de la v5.0, cada binario de release se firma con claves criptográficas Ed25519. Cada artefacto va acompañado de un archivo de checksum SHA-256. Los usuarios y sistemas automatizados pueden verificar tanto la autenticidad de la firma como la integridad del archivo antes de la instalación, asegurando que los binarios distribuidos no han sido manipulados.

### 5. Escaneos de CVEs Automatizados
Nuestro ciclo de CI/CD incluye herramientas de análisis estático como `cargo-audit` y `bun audit` con respaldo de `audit-ci` para la detección continua de Vulnerabilidades y Exposiciones Comunes (CVE), además de soporte de reportes `Grype` (`.github/scripts/generate_nist_report.sh`). Tanto el árbol de dependencias de Rust (`cargo audit`) como el de JavaScript (`bun audit`, o `audit-ci` cuando Bun audit no esté disponible) se escanean antes de fusionar cambios, bloqueando dependencias transitivas comprometidas.

### 6. Sanitización de Entradas para Llamadas al Sistema (Frontend -> Backend IPC)
Todas las interacciones entre el frontend y el backend nativo pasan a través de un puente de IPC Seguro. Esto previene que datos maliciosos inyectados desde el frontend comprometan el sistema:
*   **AppleScript:** Los identificadores proporcionados por el usuario (como IDs de pestañas o URLs) nunca se concatenan directamente en cadenas de AppleScript. En su lugar, se pasan como argumentos posicionales (vía `osascript -e` y `on run argv`), eliminando vectores de Remote Code Execution (RCE).
*   **WebSockets (CDP):** Los IDs de sesión de depuración están rigurosamente validados para evitar el *Path Traversal*. Se rechazan los caracteres como `/`, `\`, `?` y `#`, lo que garantiza que las conexiones solo puedan abrirse contra los *endpoints* permitidos del Chrome Debugging Protocol.

### 7. Rate Limiting en IPC (v6.3.0+)
Todos los comandos IPC sensibles están protegidos por un rate limiter de tipo token bucket (`rate_limit.rs`). Esto previene DDoS interno desde invocaciones rápidas del frontend:
*   **Perfil KILL:** 10 burst, 5/seg refill — comandos de terminación de procesos
*   **Perfil AI:** 10 burst, 2/seg refill — chat y análisis con IA
*   **Perfil BROWSER:** 30 burst, 10/seg refill — control de pestañas del navegador
*   **Perfil CONFIG:** 5 burst, 2/seg refill — configuración, automatizaciones y operaciones de plugins

### 8. Endurecimiento de CSP (v6.3.0+)
CSP estricto en `tauri.conf.json`: `object-src 'none'; base-uri 'self'`. Solo `self` y los dominios de API de LLM explícitamente permitidos (OpenRouter, Anthropic, Gemini) se permiten para conexiones de red.

### 9. Plugins Lua (stdlib restringida, no es sandbox)
Los plugins Lua 5.4 embebidos cargan solo `coroutine`/`table`/`string`/`utf8`/`math`. No se cargan `io`, `os`, `package` ni `debug`; `load`/`loadfile`/`dofile` se anulan. Hay tope de memoria (1 MiB) y presupuesto de instrucciones (150 ms). **No** es un sandbox de proceso/seccomp. Solo instala scripts de confianza.
