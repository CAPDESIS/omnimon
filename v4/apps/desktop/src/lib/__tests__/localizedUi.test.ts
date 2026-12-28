import { beforeEach, describe, expect, it } from "vitest";

import { locale, t } from "../i18n";
import {
  captureNeedsPrivilegeHint,
  captureBackendUnavailableHint,
  formatCaptureBackendLabel,
  formatConnectionState,
  formatDirectionLabel,
  formatDynamicAlertMessage,
  formatDynamicAlertTitle,
  formatLocalizedLabel,
  formatNetworkAlertDetails,
  formatNetworkAlertMessage,
  formatPluginMetricKind,
  formatPluginStatus,
  formatProcessState,
  formatProcessUptime,
  formatProtocolLabel,
  formatToolResultDetails,
  localizeBackendError,
} from "../localizedUi";

import type { DynamicAlert, NetworkAlert, ToolResult } from "../types";

beforeEach(() => {
  locale.set("en");
});

describe("formatLocalizedLabel", () => {
  it("translates known keys and passes unknown strings through", () => {
    expect(formatLocalizedLabel("processStates.running")).toBe("Running");
    expect(formatLocalizedLabel("no.such.key")).toBe("no.such.key");
    expect(formatLocalizedLabel("plain text")).toBe("plain text");
  });
});

describe("formatProcessState / formatProcessUptime", () => {
  it("maps R/S states and falls back to em dash for missing values", () => {
    expect(formatProcessState("R")).toBe("Running");
    expect(formatProcessState("r")).toBe("Running");
    expect(formatProcessState("S")).toBe("Idle");
    expect(formatProcessState("D")).toBe("D");
    expect(formatProcessState(null)).toBe("\u2014");
    expect(formatProcessState(undefined)).toBe("\u2014");
    expect(formatProcessState("")).toBe("\u2014");
  });

  it("formats parseable uptimes and passes unparseable ones through", () => {
    expect(formatProcessUptime("45s")).toBe("45s");
    expect(formatProcessUptime("5m")).toBe("5m");
    expect(formatProcessUptime(" 10s ")).toBe("10s");
    expect(formatProcessUptime("garbage")).toBe("garbage");
    expect(formatProcessUptime(null)).toBe("\u2014");
    expect(formatProcessUptime(undefined)).toBe("\u2014");
  });
});

describe("formatCaptureBackendLabel", () => {
  it("labels known backends and passes unknown ones through", () => {
    expect(formatCaptureBackendLabel(null)).toBe("Unknown backend");
    expect(formatCaptureBackendLabel(undefined)).toBe("Unknown backend");
    expect(formatCaptureBackendLabel("eBPF")).toBe("eBPF");
    expect(formatCaptureBackendLabel("native libpcap capture")).toBe(
      "Packet Filter (libpcap)",
    );
    expect(formatCaptureBackendLabel("npcap")).toBe("npcap");
  });
});

describe("plugin formatters", () => {
  it("disabled wins over any status", () => {
    expect(formatPluginStatus("error", false)).toBe("Disabled");
    expect(formatPluginStatus("ok", true)).toBe("OK");
    expect(formatPluginStatus("mystery", true)).toBe("mystery");
  });

  it("labels metric kinds and passes unknown ones through", () => {
    expect(formatPluginMetricKind("gauge")).toBe("Gauge");
    expect(formatPluginMetricKind("histogram")).toBe("histogram");
  });
});

describe("network label formatters", () => {
  it("formats protocol and direction labels", () => {
    expect(formatProtocolLabel("tcp")).toBe("TCP");
    expect(formatProtocolLabel("UDP")).toBe(t("networkConnections.protocols.udp"));
    expect(formatProtocolLabel("sctp")).toBe("sctp");
    expect(formatDirectionLabel("Inbound")).toBe("Inbound");
    expect(formatDirectionLabel("sideways")).toBe("sideways");
  });

  it("translates known connection states and passes unknown ones through", () => {
    expect(formatConnectionState("ESTABLISHED")).toBe("Established");
    expect(formatConnectionState("frobnicate")).toBe("frobnicate");
  });
});

describe("localizeBackendError", () => {
  it("maps known backend error codes to localized copy", () => {
    expect(localizeBackendError("rate limited by provider")).toBe("Rate limited");
    expect(localizeBackendError("error_no_api_key: missing")).toBe(
      "No API key found. Open Settings to save one.",
    );
    expect(localizeBackendError("tool_invalid_pid:4243")).toBe("Invalid PID: 4243");
    expect(localizeBackendError("tool_process_not_found:777")).toBe(
      "Process PID 777 not found (may have already exited)",
    );
    expect(localizeBackendError("process not found")).toBe("The process was not found.");
    expect(localizeBackendError("error_cdp_timeout")).toBe(
      "The browser did not answer in time. Check whether the tab changed before trying again.",
    );
    expect(localizeBackendError("tool_process_explanation_unavailable")).toBe(
      "Process explanation unavailable.",
    );
    expect(localizeBackendError("tool_process_missing_start_time:4242")).toBe(
      "Process 4242 has no recorded start time, so it cannot be analyzed.",
    );
    expect(localizeBackendError("no cloud key configured")).toBe(
      "No cloud key saved. Enter your CrabNebula API key and save it first.",
    );
  });

  it("maps the stable kill codes sent by the backend (#134)", () => {
    expect(localizeBackendError("error_process_not_found:42")).toBe("The process was not found.");
    expect(localizeBackendError("error_invalid_pid:1")).toBe("Invalid PID.");
    expect(localizeBackendError("error_blocked:7:rate limited")).toBe("Protected processes cannot be terminated.");
    expect(localizeBackendError("error_kill_failed:42")).toMatch(/could not be terminated/);
    expect(localizeBackendError("error_identity_mismatch:42")).toMatch(/may now belong to another process/);
  });

  it("trims and passes unknown messages through untouched", () => {
    expect(localizeBackendError("  something odd happened  ")).toBe(
      "something odd happened",
    );
    expect(localizeBackendError("")).toBe("");
  });
});

function toolResult(partial: Partial<ToolResult>): ToolResult {
  return { tool: "unknown_tool", success: true, details: "", ...partial };
}

describe("formatToolResultDetails", () => {
  it("failed results always go through localizeBackendError(details)", () => {
    expect(
      formatToolResultDetails(
        toolResult({
          tool: "explain_process",
          success: false,
          details: "tool_process_explanation_unavailable",
        }),
      ),
    ).toBe("Process explanation unavailable.");
    // No tool-specific copy may intercept failures: the details string is
    // what gets localized, whatever the tool is.
    expect(
      formatToolResultDetails(
        toolResult({
          tool: "explain_process",
          success: false,
          details: "backend exploded",
        }),
      ),
    ).toBe("backend exploded");
    expect(
      formatToolResultDetails(
        toolResult({ tool: "kill_process", success: false, details: "  boom  " }),
      ),
    ).toBe("boom");
  });

  it("formats successful tool payloads per tool", () => {
    expect(
      formatToolResultDetails(
        toolResult({
          tool: "explain_process",
          success: true,
          payload: { name: "chrome" },
        }),
      ),
    ).toBe("Process explanation for chrome");
    expect(
      formatToolResultDetails(
        toolResult({
          tool: "run_security_scan",
          success: true,
          payload: { findings: [{}, {}] },
        }),
      ),
    ).toBe("Security scan completed with 2 finding(s)");
    expect(
      formatToolResultDetails(
        toolResult({ tool: "get_network_details", success: true, payload: { connections: [] } }),
      ),
    ).toBe("No active connections.");
    expect(
      formatToolResultDetails(
        toolResult({
          tool: "get_network_details",
          success: true,
          payload: { connections: [{}] },
        }),
      ),
    ).toBe("Found 1 network connection(s)");
    expect(
      formatToolResultDetails(
        toolResult({
          tool: "get_process_details",
          success: true,
          payload: { name: "init", pid: 1 },
        }),
      ),
    ).toBe("Details for init (PID 1)");
    expect(
      formatToolResultDetails(
        toolResult({ tool: "get_process_details", success: true, payload: {} }),
      ),
    ).toBe("Details for (Untitled) (PID ?)");
    expect(
      formatToolResultDetails(toolResult({ tool: "get_system_summary", success: true })),
    ).toBe("Current system summary");
  });

  it("falls back to localized details for unknown successful tools", () => {
    expect(
      formatToolResultDetails(toolResult({ tool: "mystery", success: true, details: "raw details" })),
    ).toBe("raw details");
  });
});

function networkAlert(partial: Partial<NetworkAlert> = {}): NetworkAlert {
  return {
    id: "a1",
    rule_id: "r1",
    rule_name: "Rule One",
    severity: "warning",
    condition_kind: "high_bandwidth",
    message: "raw alert message",
    triggered_at_unix_ms: 0,
    notify_ai: false,
    process_name: null,
    pid: null,
    destination: null,
    bandwidth_mbps: null,
    connection_count: null,
    details: [],
    ...partial,
  };
}

describe("formatNetworkAlertMessage", () => {
  it("formats high_bandwidth with process and bandwidth, defaulting both", () => {
    expect(
      formatNetworkAlertMessage(
        networkAlert({ process_name: "chrome", bandwidth_mbps: 12.5 }),
      ),
    ).toBe("chrome exceeded the bandwidth threshold with 12.50 Mbps");
    expect(formatNetworkAlertMessage(networkAlert())).toBe(
      "System exceeded the bandwidth threshold with 0.00 Mbps",
    );
  });

  it("falls back to Unknown (N/A) when destination is missing", () => {
    const message = formatNetworkAlertMessage(
      networkAlert({ condition_kind: "new_external_connection" }),
    );
    expect(message).toContain("Unknown (N/A)");
    expect(
      formatNetworkAlertMessage(
        networkAlert({ condition_kind: "new_external_connection", destination: "1.2.3.4" }),
      ),
    ).toContain("1.2.3.4");
  });

  it("passes the raw message through for unknown condition kinds", () => {
    expect(
      formatNetworkAlertMessage(networkAlert({ condition_kind: "something_else" })),
    ).toBe("raw alert message");
  });
});

describe("formatNetworkAlertDetails", () => {
  it("joins present segments and is empty when nothing is present", () => {
    expect(
      formatNetworkAlertDetails(
        networkAlert({ bandwidth_mbps: 3.5, connection_count: 7, destination: "1.2.3.4" }),
      ),
    ).toBe("3.50 Mbps - 7 connections - 1.2.3.4");
    expect(formatNetworkAlertDetails(networkAlert())).toBe("");
  });
});

describe("dynamic alert formatters", () => {
  const alert: DynamicAlert = {
    rule_id: "r1",
    rule_name: "my.rule",
    pid: 42,
    process_name: "chrome",
    dst_ip: "1.2.3.4",
    dst_port: 443,
    country_code: null,
    mitre_technique_id: "",
    message: "unused",
  };

  it("interpolates process, pid, and rule (unknown rule key passes through)", () => {
    expect(formatDynamicAlertMessage(alert)).toBe(
      'chrome (PID 42) triggered rule "my.rule"',
    );
    expect(formatDynamicAlertTitle(alert)).toBe("Rule: my.rule");
  });
});

describe("captureNeedsPrivilegeHint (#202)", () => {
  it("shows the hint for PacketFilter without privileges or DPI", () => {
    // Real label from NetworkCaptureBackend::as_str() in core network.rs.
    expect(captureNeedsPrivilegeHint("Packet Filter (libpcap)", false, false)).toBe(true);
    expect(captureNeedsPrivilegeHint("libpcap", false, false)).toBe(true);
    expect(captureNeedsPrivilegeHint("pcap", false, false)).toBe(true);
  });

  it("hides the hint when privileged or already inspecting", () => {
    expect(captureNeedsPrivilegeHint("Packet Filter (libpcap)", true, false)).toBe(false);
    expect(captureNeedsPrivilegeHint("Packet Filter (libpcap)", false, true)).toBe(false);
    expect(captureNeedsPrivilegeHint("Packet Filter (libpcap)", true, true)).toBe(false);
  });

  it("never shows the hint for non-pcap backends", () => {
    for (const backend of ["eBPF", "WinDivert", "Unsupported", "unknown", "unavailable", "", null, undefined]) {
      expect(captureNeedsPrivilegeHint(backend, false, false)).toBe(false);
    }
  });

  it("is case-insensitive on the backend label", () => {
    expect(captureNeedsPrivilegeHint("PACKET FILTER (LIBPCAP)", false, false)).toBe(true);
    expect(captureNeedsPrivilegeHint("LibPcap", false, false)).toBe(true);
  });
});

describe("captureBackendUnavailableHint (#201)", () => {
  it("shows unavailable when backend is eBPF and DPI is off", () => {
    expect(captureBackendUnavailableHint("eBPF", false)).toBe(true);
    expect(captureBackendUnavailableHint("ebpf", false)).toBe(true);
    expect(captureBackendUnavailableHint(" eBPF ", false)).toBe(true);
  });

  it("shows unavailable for the honest Unsupported fallback on Linux (#201)", () => {
    // core make_collector reports Unsupported when the eBPF collector
    // cannot be constructed; NetworkMap picks the Windows chip only on
    // Windows, so other platforms show this unavailable hint.
    expect(captureBackendUnavailableHint("Unsupported", false)).toBe(true);
    expect(captureBackendUnavailableHint(" unsupported ", false)).toBe(true);
  });

  it("hides it when DPI is active", () => {
    expect(captureBackendUnavailableHint("eBPF", true)).toBe(false);
    expect(captureBackendUnavailableHint("Unsupported", true)).toBe(false);
  });

  it("never shows it for other backends", () => {
    for (const backend of ["Packet Filter (libpcap)", "WinDivert", "unknown", "unavailable", "", null, undefined]) {
      expect(captureBackendUnavailableHint(backend, false)).toBe(false);
    }
  });
});
