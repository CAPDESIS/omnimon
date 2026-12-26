# OmniMon Architecture

Version: 6.8.2 (latest published release `v6.8.2`, 2026-11-30)

This document describes the high-level architecture of OmniMon, covering the Cargo workspace layout, data flow, key subsystems, and security design.

## Workspace Layout

OmniMon is organized as a Cargo workspace with four crates plus a Svelte frontend:

```mermaid
graph TD
    subgraph "Cargo Workspace (v4/)"
        CORE[macmon_core<br/>Engine & telemetry]
        CLI[cli<br/>Terminal interface]
        TUI[tui<br/>Interactive terminal UI]
        TAURI[desktop/src-tauri<br/>Tauri 2 backend]
    end

    subgraph "Frontend (v4/apps/desktop/src/)"
        SVELTE[Svelte 5 + TypeScript]
    end

    CLI --> CORE
    TUI --> CORE
    TAURI --> CORE
    SVELTE -- IPC --> TAURI
```

| Crate | Path | Purpose |
|-------|------|---------|
| `macmon_core` | `crates/core/` | All native monitoring logic: metrics, network, AI, security, crypto |
| `cli` | `crates/cli/` | Binary with 17+ subcommands (clap) |
| `tui` | `crates/tui/` | Interactive terminal dashboard (ratatui + crossterm) |
| `desktop` | `apps/desktop/src-tauri/` | Tauri 2 backend: IPC commands, automations, plugins |
| Frontend | `apps/desktop/src/` | Svelte 5 components, stores, and TypeScript types |

## Data Flow

```mermaid
sequenceDiagram
    participant W as Watcher (poll-interval loop, default 2s)
    participant C as Core Cache
    participant IPC as Tauri IPC
    participant S as Svelte Stores
    participant UI as Components

    W->>W: Collect metrics (sysinfo)
    W->>W: Sample network engine
    W->>W: Evaluate security rules
    W->>W: Run AI rules + network alerts
    W->>C: Write SystemState (RwLock)

    IPC->>C: Read cached state
    IPC->>S: Emit "metrics-update" event
    S->>S: Diff-merge processes
    S->>UI: Reactive re-render
```

### Watcher Loop (every poll interval; default 2s)

The background watcher thread (`core::watcher`) is the heartbeat of OmniMon:

1. **Sample network engine** — Capture packets via native backend (250ms windows)
2. **Evaluate security observations** — Map network events to MITRE ATT&CK techniques
3. **Collect system state** — Memory, CPU, swap via `sysinfo` + native FFI
4. **Aggregate processes** — Group by binary identity (bundle ID, exec name)
5. **Network analysis** (every 3 ticks): full connection snapshot via lsof/proc/netstat
6. **Evaluate AI rules** — Match against dynamic rule set
7. **Evaluate network alert rules** — Check bandwidth, ports, spikes
8. **Build security heartbeat** — NIST-compliant status
9. **Write to cache** — `RwLock<SystemState>` for zero-copy reads

**Performance:** Pre-allocated buffers are reused across ticks (zero-allocation hot path). Network engine runs in a separate thread with 250ms capture windows.

## Core Modules

```mermaid
graph LR
    subgraph "macmon_core"
        M[metrics] --> W[watcher]
        N[network] --> W
        NA[network_analysis] --> W
        S[security] --> W
        RE[rules_engine] --> W
        NAL[network_alerts] --> W

        AI[ai] -.-> CLI_CRATE[cli/tui/tauri]
        B[browser] -.-> CLI_CRATE
        K[killer] -.-> CLI_CRATE
        A[audit] -.-> CLI_CRATE
        CR[crypto] -.-> A
        CR -.-> AT[audit_trail]
        RL[rate_limit] -.-> CLI_CRATE
        PI[process_identity] --> M
        ON[os_native] --> M
        ON --> K
    end
```

| Module | LOC | Responsibility |
|--------|-----|---------------|
| `ai` | 2,300+ | Multi-provider LLM integration (OpenRouter, Anthropic, Gemini, Ollama). Tool calling, prompt injection detection, response caching |
| `network_analysis` | 2,600+ | Cross-platform connection capture (lsof/proc/netstat), DNS caching, per-process summaries, snapshot history |
| `network` | 1,200+ | Packet capture engine: eBPF (Linux, needs an operator-supplied BPF object because none is bundled, #201), libpcap (macOS, needs BPF permissions). Windows builds ship without capture (WinDivert collector exists behind `network-capture` but the feature is disabled for Windows and no binaries are bundled, #200). Per-process throughput where supported |
| `browser` | 1,000 | Chrome DevTools Protocol + AppleScript for tab management across 5 browsers (Chrome, Safari, Brave, Edge, and Arc) |
| `crypto` | 800+ | AES-256-GCM encryption, Ed25519 signing, SHA-256 hashing, HKDF key derivation |
| `rules_engine` | 700 | AI-driven dynamic rules: GeoIP CIDR, temporal correlation, process memory thresholds |
| `killer` | 580 | Safe process termination with immutable OS-specific blocklists |
| `watcher` | 500 | Background monitoring daemon with 2-second interval |
| `metrics` | 440 | Process telemetry: CPU, memory, disk I/O, energy impact scoring |
| `security` | 300 | MITRE ATT&CK behavior mapping, network policy enforcement |
| `audit` | 280 | CVE matching against local databases, NIST heartbeat generation |
| `rate_limit` | 220 | Token bucket rate limiter for IPC protection |
| `os_native` | 210 | Platform FFI: vm_stat (macOS), Win32 (Windows), libc (Linux) |

## Network Architecture

```mermaid
graph TB
    subgraph "Capture Layer"
        PCAP[libpcap<br/>macOS]
        EBPF[eBPF/aya<br/>Linux]
        WD[WinDivert<br/>Windows, not enabled]
    end

    subgraph "Analysis Layer"
        NE[NetworkTelemetryEngine<br/>250ms windows]
        NA2[network_analysis<br/>lsof/proc/netstat]
        DNS[DNS Cache<br/>TTL 300s]
        GEO[GeoIP CIDR DB]
    end

    subgraph "Evaluation Layer"
        SEC[MITRE ATT&CK<br/>Behavior mapping]
        RE2[AI Rules Engine<br/>Dynamic rules]
        NAL2[Network Alerts<br/>Threshold rules]
    end

    PCAP --> NE
    EBPF --> NE
    WD --> NE
    NE --> SEC
    NA2 --> DNS
    NA2 --> GEO
    SEC --> RE2
    RE2 --> NAL2
```

**Capture backends** are auto-detected per platform. The engine falls back to `sysinfo` network data when native capture is unavailable.

**Network alert types:** `high_bandwidth`, `new_external_connection`, `unusual_port`, `process_network_spike`, `connection_count_exceeded`, `suspicious_destination`.

## AI Integration

```mermaid
graph LR
    USER[User prompt] --> CHAT[ai_chat IPC]
    CHAT --> SYS[System state injection]
    SYS --> LLM[LLM Provider]
    LLM --> TC{Tool call?}
    TC -->|Yes| TOOL[Execute tool<br/>kill/tabs/rules]
    TC -->|No| REPLY[Text response]
    TOOL --> REPLY
```

**Supported providers:** OpenRouter, Anthropic, Gemini, Ollama (local). Direct OpenAI was removed fleet-wide; OpenAI models are reached through OpenRouter (`openai/...` slugs).

**Tool calling:** The AI can execute `kill_process`, `kill_by_name`, `close_tabs`, `add_automation_rule`, `remove_automation_rule`, `close_connection` (destructive, gated by confirmation in the frontend) and the read-only `get_process_details`, `get_network_details`, `run_security_scan`, `get_system_summary`, `explain_process`. Catalog: `COMMANDS_REFERENCE.md`.

**Security:** Prompt injection detection via `check_prompt_injection()`. API keys stored in native OS keyrings (never in plain text). Rate limited with token bucket.

## Plugin System

```mermaid
graph LR
    LUA[Lua Plugin<br/>collect fn] --> LIMITS[Restricted stdlib<br/>150ms / 1MB]
    LIMITS --> METRICS[Custom Metrics]
    METRICS --> UI[Frontend Display]
```

Plugins are Lua scripts with a `collect(ctx)` entry point. Each plugin runs in an embedded Lua 5.4 VM with a **restricted standard library** (no `io`/`os`/`package`/`debug`, and `load`/`loadfile`/`dofile` removed), plus:
- **150ms** instruction-budget timeout (does not interrupt blocking C calls; those APIs are not loaded)
- **1MB** memory limit
- **64** max metrics per plugin
- **32** max plugins total

This is **not** a process or seccomp sandbox. Only load scripts you trust.

Managed via IPC: `install_plugin`, `list_plugins`, `set_plugin_enabled`, `remove_plugin`.

## Automations Engine

```mermaid
graph LR
    RULE[AutomationRule<br/>process + metric + threshold] --> EVAL[Evaluate every 5s]
    EVAL --> CHECK{Threshold<br/>exceeded for<br/>duration?}
    CHECK -->|Yes, action=kill| KILL[Kill process]
    CHECK -->|Yes, action=alert| ALERT[OS Notification]
    CHECK -->|No| SKIP[Skip]
```

Rules define: `process_pattern`, `metric` (cpu/ram), `threshold`, `duration_secs`, `action` (kill/alert). Persisted in `automations.json`.

## Tauri IPC Bridge

The frontend communicates with Rust through Tauri's IPC bus. All commands are defined in `apps/desktop/src-tauri/src/lib.rs`.

The normative command catalog (signatures and return shapes) is `COMMANDS_REFERENCE.md` at the repo root; this section only summarizes rate limiting and events. Cache maintenance commands such as `clear_ai_cache` are intentionally unrated (no profile bucket) and listed there.

**Rate limiting profiles:**

| Profile | Capacity | Refill/sec | Commands |
|---------|----------|-----------|----------|
| KILL | 10 | 5.0 | `kill_process`, `kill_processes` |
| AI | 10 | 2.0 | `validate_api_key`, `analyze_*`, `ai_chat` |
| BROWSER | 30 | 10.0 | `close_browser_tab`, `focus_browser_tab` |
| CONFIG | 5 | 2.0 | `save_ai_config`, `apply_ai_rules`, `add_automation_rule`, plugin ops |

**Emitted events:**

| Event | Interval | Payload |
|-------|----------|---------|
| `metrics-update` | Poll interval (`pollIntervalMs`, 1s to 10s) | Full metrics snapshot |
| `network-update` | 5s | Network analysis snapshot |
| `security-alert` | 900ms (deduped) | Dynamic rule alerts |
| `network-alert` | 900ms (deduped) | Network threshold alerts |

## Frontend Architecture

```mermaid
graph TD
    subgraph "Svelte 5 Frontend"
        EVT[Tauri Events] --> STORES[Reactive Stores]
        IPC2[IPC Calls] --> STORES
        STORES --> DERIVED[Derived Stores<br/>filtered, selectedCount]
        DERIVED --> COMPONENTS[39+ Components]
    end

    subgraph "Key Stores"
        P[processes]
        S2[stats]
        BT[browserTabs]
        SEL[selectedPids]
        AI2[aiSuggestions]
    end
```

**Store pattern:** Writable stores for raw data, derived stores for computed views. Diff-based updates minimize re-renders.

**Virtual scrolling:** The process table renders 2000+ processes at 60 FPS using windowed rendering.

**User profiles:** Three presets (minimal/balanced/power) control dashboard section visibility, refresh intervals, and notification levels. Favorite processes are pinned to the top of the process table.

**i18n:** Internationalization support via locale files (EN/ES).

## Testing Architecture

**Measured on 2026-12-23 at `27e7b27c`** (GitHub Actions run [51310912607](https://github.com/CAPDESIS/omnimon/actions/runs/51310912607), Linux; later commits change these figures):
- Frontend: 950 tests in 66 files, all passed (`bun run test` in `v4/apps/desktop`)
- Rust workspace: 887 tests passed, 1 ignored (`cargo test --workspace -- --test-threads=1` in `v4/`: core 485 unit + 98 integration + 1 shutdown, desktop 179 + 2, cli 64 + 18, tui 40). Platform-specific tests make the total differ on macOS and Windows.
- Coverage (Rust, `cargo llvm-cov --workspace`, RAW workspace total, gated in CI at >= 85%): 87.46% lines (20195/23091)
- Coverage (frontend v8, `bun run test:coverage` in `v4/apps/desktop`): 89.88% statements (9353/10406), 75.96% branches (3442/4531), 91.29% functions (2223/2435), 91.53% lines (5905/6451)

Older dated snapshots with other totals live under `docs/audits/` (marked SUPERSEDED where applicable); do not cite them as current.

**E2E tests (10 total):**
- Framework: Playwright (standalone, no Tauri WebDriver), counted with `bunx playwright test --list`
- 6 spec files: app-loads, ai-chat, dialog-accessibility, navigation, process-table, settings
- Fixtures mock Tauri IPC (metrics, tabs, network, AI)

## Security Design

### Credential Storage
All API keys and secrets are stored in native OS keyrings:
- **macOS:** Keychain
- **Windows:** Credential Manager
- **Linux:** Secret Service (libsecret)

### Process Protection
Immutable blocklists prevent killing critical OS processes (`launchd`, `csrss.exe`, `systemd`, etc.). Path validation ensures only trusted OS directories are protected.

### Content Security Policy
Strict CSP in `tauri.conf.json`: `connect-src 'self'` only. LLM provider calls originate from native Rust via Tauri IPC, never from the webview (see `SECURITY.md` §8).

### External Links (shell.open)

External URLs never navigate the webview. Markdown/chat anchors are intercepted in the capture phase (`src/lib/externalLinks.ts`): only `https:`, `http:`, and `mailto:` URLs pass `safeExternalUrl`, and they open through `plugin:shell|open` in the system browser (plain `window.open` outside Tauri). Two layers enforce this: the frontend allowlist, and the `plugins.shell.open` regex in `tauri.conf.json`, which the shell plugin applies in Rust to every `open` call and which accepts only the same three schemes. The `shell:allow-open` capability grants the command and carries no URL scope of its own. Keep both layers, and do not add raw anchor navigation in chat markdown (see also the #300 defense-in-depth guard in the same module).

### Cryptographic Operations
- **AES-256-GCM:** Encryption for security reports and the audit-trail primitive (tested library; no production writer yet, see `NIST_COMPLIANCE.md` AU-9)
- **Ed25519:** Digital signatures for release binaries
- **SHA-256:** Integrity checksums
- **HKDF:** Key derivation

### IPC Security
- Runtime type validation on all IPC responses (`ipc.ts`)
- Rate limiting on all sensitive commands
- Input sanitization for tab IDs, URLs, and AI payloads
- Prompt injection detection in AI chat

### AppleScript RCE Mitigation
OmniMon avoids string interpolation of user data into AppleScript. Arguments are passed as positional parameters via `on run argv`, preventing injection attacks.

### CDP WebSocket Validation
Tab IDs from the frontend are validated before constructing WebSocket URLs. Characters like `/`, `\`, `?`, and `#` are rejected to prevent path traversal.

## Release & Distribution

| Platform | Format | Channel |
|----------|--------|---------|
| macOS | .dmg, Homebrew | `brew tap chochy2001/omnimon` |
| Windows | .msi | GitHub Releases |
| Linux | .deb, .rpm, .AppImage | GitHub Releases + install script |
| Auto-update | Disabled (not integrated) | Reserved in `tauri.conf.json`; no plugin or updater artifacts (see #196, #229, #262) |

**Release profile:** LTO enabled, single codegen unit, panic=unwind (the default — `catch_unwind` boundaries in the watcher tick, tab-cache refresh, and zombie_killer tick must be able to recover from transient panics in release; `panic = "abort"` would turn any such panic into a full app abort), stripped symbols, size-optimized (`opt-level = "z"`).

**CI/CD:** GitHub Actions matrix (Ubuntu, macOS, Windows). Coverage minimum: 85% (Linux).
