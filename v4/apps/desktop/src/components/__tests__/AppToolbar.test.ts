import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { invoke, isTauri } from "@tauri-apps/api/core";
import AppToolbar from "../AppToolbar.svelte";

vi.mock("../AlertPanel.svelte", () => ({
  default: () => ({
    $$render: () => '<div data-testid="alert-panel">alerts</div>',
  }),
}));

describe("AppToolbar", () => {
  function renderToolbar(onsetfont = vi.fn()) {
    return render(AppToolbar, {
      props: {
        searchValue: "chrome",
        onsearch: vi.fn(),
        onclearsearch: vi.fn(),
        selectedCount: 2,
        selectedRamMB: 512,
        grouping: true,
        totalFindings: 3,
        aiLoading: false,
        aiProfile: "developer",
        fontSize: 14,
        onsetfont,
        onselectall: vi.fn(),
        onselectnone: vi.fn(),
        onkillselected: vi.fn(),
        ontogglegrouping: vi.fn(),
        onchangepofile: vi.fn(),
        onanalyze: vi.fn(),
        onopensecurity: vi.fn(),
        ontoggledashboard: vi.fn(),
        dashboardCollapsed: false,
        ontoggleautomations: vi.fn(),
        onopenplugins: vi.fn(),
        onopensettings: vi.fn(),
        onopenhelp: vi.fn(),
        ondecreasefont: vi.fn(),
        onincreasefont: vi.fn(),
      },
    });
  }

  it("lets a two-digit font size be typed and clamps only when done (#132)", async () => {
    const onsetfont = vi.fn();
    renderToolbar(onsetfont);
    const input = screen.getByLabelText<HTMLInputElement>("Font size");

    await fireEvent.input(input, { target: { value: "1" } });
    expect(input.value).toBe("1");
    expect(onsetfont).not.toHaveBeenCalled();
    await fireEvent.input(input, { target: { value: "16" } });
    expect(onsetfont).toHaveBeenLastCalledWith(16);

    await fireEvent.change(input, { target: { value: "99" } });
    expect(onsetfont).toHaveBeenLastCalledWith(48);
    expect(input.value).toBe("48");
  });

  it("opens the sponsor link through the shell plugin on desktop (#164)", async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    vi.mocked(invoke).mockClear();
    try {
      renderToolbar();
      // En desktop no hay anchor navegable: es un botón que delega en Tauri.
      expect(screen.queryByRole("link", { name: /Sponsor/i })).not.toBeInTheDocument();
      await fireEvent.click(screen.getByRole("button", { name: /Sponsor/i }));
      await waitFor(() => {
        expect(invoke).toHaveBeenCalledWith("plugin:shell|open", {
          path: "https://github.com/sponsors/chochy2001",
        });
      });
    } finally {
      vi.mocked(isTauri).mockReturnValue(false);
    }
  });

  it("renders sponsor, grouping and profile controls", () => {
    renderToolbar();
    expect(screen.getByRole("link", { name: /Sponsor/i })).toBeInTheDocument();
    expect(screen.getByText("Groups")).toBeInTheDocument();
    expect(screen.getByDisplayValue("Developer")).toBeInTheDocument();
    expect(screen.getByText("Security")).toBeInTheDocument();
  });

  it("calls profile callback when profile changes", async () => {
    const onchangepofile = vi.fn();
    render(AppToolbar, {
      props: {
        searchValue: "",
        onsearch: vi.fn(),
        onclearsearch: vi.fn(),
        selectedCount: 0,
        selectedRamMB: 0,
        grouping: false,
        totalFindings: 0,
        aiLoading: false,
        aiProfile: "general",
        fontSize: 12,
        onselectall: vi.fn(),
        onselectnone: vi.fn(),
        onkillselected: vi.fn(),
        ontogglegrouping: vi.fn(),
        onchangepofile,
        onanalyze: vi.fn(),
        onopensecurity: vi.fn(),
        ontoggledashboard: vi.fn(),
        dashboardCollapsed: false,
        ontoggleautomations: vi.fn(),
        onopenplugins: vi.fn(),
        onopensettings: vi.fn(),
        onopenhelp: vi.fn(),
        ondecreasefont: vi.fn(),
        onincreasefont: vi.fn(),
      },
    });

    await fireEvent.change(screen.getAllByLabelText("AI profile")[0], { target: { value: "gaming" } });
    expect(onchangepofile).toHaveBeenCalledWith("gaming");
  });

  it("does not emit raw dynamic i18n keys for unknown profile IDs (#155)", () => {
    render(AppToolbar, {
      props: {
        searchValue: "",
        onsearch: vi.fn(),
        onclearsearch: vi.fn(),
        selectedCount: 0,
        selectedRamMB: 0,
        grouping: false,
        totalFindings: 0,
        aiLoading: false,
        aiProfile: "custom_profile",
        fontSize: 12,
        onselectall: vi.fn(),
        onselectnone: vi.fn(),
        onkillselected: vi.fn(),
        ontogglegrouping: vi.fn(),
        onchangepofile: vi.fn(),
        onanalyze: vi.fn(),
        onopensecurity: vi.fn(),
        ontoggledashboard: vi.fn(),
        dashboardCollapsed: false,
        ontoggleautomations: vi.fn(),
        onopenplugins: vi.fn(),
        onopensettings: vi.fn(),
        onopenhelp: vi.fn(),
        ondecreasefont: vi.fn(),
        onincreasefont: vi.fn(),
      },
    });

    expect(screen.queryByText("toolbar.custom_profileDesc")).not.toBeInTheDocument();
  });
});
