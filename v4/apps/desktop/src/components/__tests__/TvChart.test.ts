import { cleanup, render, screen, waitFor } from "@testing-library/svelte";
import TvChart from "../TvChart.svelte";

const { mockCreateChart } = vi.hoisted(() => ({
  mockCreateChart: vi.fn(),
}));

vi.mock("lightweight-charts", () => ({
  createChart: mockCreateChart,
  AreaSeries: "AreaSeries",
  ColorType: { Solid: "solid" },
  CrosshairMode: { Magnet: 1 },
  LineStyle: { Dotted: 1 },
}));

describe("TvChart", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  beforeEach(() => {
    mockCreateChart.mockReset();
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      cb(0);
      return 1;
    });
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(400);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(180);
  });

  it("cancels the pending RAF on unmount (#164)", async () => {
    const cancelSpy = vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation(() => {});
    const { unmount } = render(TvChart, {
      props: {
        series: [{ data: [{ time: 1, value: 10 }], color: "#3b82f6" }],
      },
    });
    unmount();
    expect(cancelSpy).toHaveBeenCalled();
  });

  it("shows visible alert when chart initialization throws", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    mockCreateChart.mockImplementation(() => {
      throw new Error("webgl context lost");
    });

    render(TvChart, {
      props: {
        series: [{ data: [{ time: 1, value: 10 }], color: "#3b82f6" }],
      },
    });

    await waitFor(() => {
      expect(screen.getByRole("alert")).toBeInTheDocument();
    });
    expect(errorSpy).toHaveBeenCalled();
  });

  function mockWorkingChart() {
    const seriesApi = { setData: vi.fn(), update: vi.fn(), applyOptions: vi.fn() };
    const addSeries = vi.fn((_type: unknown, _options: Record<string, any>) => seriesApi);
    mockCreateChart.mockReturnValue({
      addSeries,
      applyOptions: vi.fn(),
      remove: vi.fn(),
      timeScale: () => ({ fitContent: vi.fn() }),
    });
    return { seriesApi, addSeries };
  }

  // Lightweight Charts asks for a credit link. Full charts carry it in the logo;
  // sparklines sit inside buttons and rely on the Help Center link.
  it("keeps the attribution logo on full charts and drops it only on sparklines (#156)", async () => {
    mockWorkingChart();
    const series = [{ data: [{ time: 1, value: 10 }], color: "#3b82f6" }];

    render(TvChart, { props: { series } });
    render(TvChart, { props: { series, sparkline: true } });

    await waitFor(() => expect(mockCreateChart).toHaveBeenCalledTimes(2));
    expect(mockCreateChart.mock.calls.map((call) => call[1].layout.attributionLogo)).toEqual([true, false]);
  });

  it("formats every rate tick with the same precision (#166)", async () => {
    const { addSeries } = mockWorkingChart();
    render(TvChart, {
      props: { series: [{ data: [{ time: 1, value: 10 }], color: "#3b82f6" }], priceFormat: "bytes" },
    });

    await waitFor(() => expect(addSeries).toHaveBeenCalled());
    const { priceFormat } = addSeries.mock.calls[0][1];
    expect(priceFormat.tickmarksFormatter([1536, 1536, 1536])).toEqual(["1.5 KB/s", "1.5 KB/s", "1.5 KB/s"]);
  });

  it("redraws the latest sample when it is replaced within the same second (#166)", async () => {
    const { seriesApi, addSeries } = mockWorkingChart();
    const { rerender } = render(TvChart, {
      props: { series: [{ data: [{ time: 1, value: 10 }], color: "#3b82f6" }] },
    });
    await waitFor(() => expect(addSeries).toHaveBeenCalled());

    await rerender({ series: [{ data: [{ time: 1, value: 42 }], color: "#3b82f6" }] });
    expect(seriesApi.update).toHaveBeenLastCalledWith({ time: 1, value: 42 });
  });
});
