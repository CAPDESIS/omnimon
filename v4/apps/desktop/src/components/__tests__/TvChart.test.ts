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
});
