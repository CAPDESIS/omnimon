import { render } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import HelpCenterModal from "../HelpCenterModal.svelte";
import SecurityReportView from "../SecurityReportView.svelte";
import SystemMetricModal from "../SystemMetricModal.svelte";

describe("modal requestAnimationFrame cleanup on unmount (#164)", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("cancels pending focus RAF when HelpCenterModal unmounts", () => {
    const rafSpy = vi.spyOn(globalThis, "requestAnimationFrame").mockReturnValue(1001);
    const cancelSpy = vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation(() => {});

    const { unmount } = render(HelpCenterModal, { props: { onclose: vi.fn() } });
    expect(rafSpy).toHaveBeenCalled();

    unmount();
    expect(cancelSpy).toHaveBeenCalledWith(1001);
  });

  it("cancels pending focus RAF when SecurityReportView unmounts", () => {
    const rafSpy = vi.spyOn(globalThis, "requestAnimationFrame").mockReturnValue(1002);
    const cancelSpy = vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation(() => {});

    const { unmount } = render(SecurityReportView, { props: { onclose: vi.fn() } });
    expect(rafSpy).toHaveBeenCalled();

    unmount();
    expect(cancelSpy).toHaveBeenCalledWith(1002);
  });

  it("cancels pending focus RAF when SystemMetricModal unmounts", () => {
    const rafSpy = vi.spyOn(globalThis, "requestAnimationFrame").mockReturnValue(1003);
    const cancelSpy = vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation(() => {});

    const { unmount } = render(SystemMetricModal, {
      props: { metric: "cpu", onclose: vi.fn() },
    });
    expect(rafSpy).toHaveBeenCalled();

    unmount();
    expect(cancelSpy).toHaveBeenCalledWith(1003);
  });
});
