import { describe, expect, it } from "vitest";
import { captureNeedsPrivilegeHint } from "../localizedUi";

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
