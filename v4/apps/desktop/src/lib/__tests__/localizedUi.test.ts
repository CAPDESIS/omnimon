import { describe, expect, it } from "vitest";
import { captureBackendUnavailableHint } from "../localizedUi";

describe("captureBackendUnavailableHint (#201)", () => {
  it("shows unavailable when backend is eBPF and DPI is off", () => {
    expect(captureBackendUnavailableHint("eBPF", false)).toBe(true);
    expect(captureBackendUnavailableHint("ebpf", false)).toBe(true);
    expect(captureBackendUnavailableHint(" eBPF ", false)).toBe(true);
  });

  it("hides it when DPI is active", () => {
    expect(captureBackendUnavailableHint("eBPF", true)).toBe(false);
  });

  it("never shows it for other backends", () => {
    for (const backend of ["Packet Filter (libpcap)", "WinDivert", "Unsupported", "unknown", "unavailable", "", null, undefined]) {
      expect(captureBackendUnavailableHint(backend, false)).toBe(false);
    }
  });
});
