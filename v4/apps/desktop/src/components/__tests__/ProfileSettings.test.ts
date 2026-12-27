import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, fireEvent, screen, waitFor } from "@testing-library/svelte";
import { invoke } from "@tauri-apps/api/core";
import ProfileSettings from "../ProfileSettings.svelte";
import {
  displayName,
  profilePreset,
  dashboardLayout,
  refreshInterval,
  favoriteProcesses,
  notificationLevel,
  aiPrivacyMode,
  aiDailyLimit,
} from "../../stores/preferences";
import { get } from "svelte/store";
import { tick } from "svelte";

const mockedInvoke = vi.mocked(invoke);
const { mockConfirmAction, mockIsPermissionGranted, mockRequestPermission } = vi.hoisted(() => ({
  mockConfirmAction: vi.fn(async () => true),
  mockIsPermissionGranted: vi.fn(async () => false),
  mockRequestPermission: vi.fn(async () => "denied" as NotificationPermission),
}));

vi.mock("@tauri-apps/plugin-notification", () => ({
  isPermissionGranted: mockIsPermissionGranted,
  requestPermission: mockRequestPermission,
}));

vi.mock("../../lib/confirm", () => ({
  confirmAction: mockConfirmAction,
}));

describe("ProfileSettings", () => {
  beforeEach(() => {
    displayName.set("Test User");
    profilePreset.set("balanced");
    dashboardLayout.set("standard");
    refreshInterval.set(500);
    favoriteProcesses.set(["chrome"]);
    notificationLevel.set("all");
    aiPrivacyMode.set(false);
    aiDailyLimit.set(null);
    mockedInvoke.mockReset();
    mockedInvoke.mockResolvedValue([0, 200]);
    mockConfirmAction.mockReset();
    mockConfirmAction.mockResolvedValue(true);
    mockIsPermissionGranted.mockReset();
    mockIsPermissionGranted.mockResolvedValue(false);
    mockRequestPermission.mockReset();
    mockRequestPermission.mockResolvedValue("denied");
  });

  it("renders all controls", () => {
    render(ProfileSettings);
    expect(screen.getByLabelText(/Display Name/i)).toBeInTheDocument();
    expect(screen.getByLabelText(/Display Name/i)).toHaveValue("Test User");
    expect(screen.getByText(/Balanced/i)).toBeInTheDocument();
    expect(screen.getByLabelText(/Layout/i)).toBeInTheDocument();
    expect(screen.getByLabelText(/Layout/i)).toHaveValue("standard");
    expect(screen.getByLabelText(/Refresh Interval/i)).toBeInTheDocument();
    expect(screen.getByLabelText(/Notifications/i)).toBeInTheDocument();
    expect(screen.getByLabelText(/Favorite Processes/i)).toBeInTheDocument();
    expect(screen.getByText("chrome")).toBeInTheDocument();
  });

  it("explains blocked system notifications unless they are off", async () => {
    render(ProfileSettings);
    const help = /allow notifications for OmniMon in your system settings/i;
    expect(screen.getByText(help)).toBeInTheDocument();
    await fireEvent.change(screen.getByLabelText(/Notifications/i), { target: { value: "off" } });
    expect(get(notificationLevel)).toBe("off");
    expect(screen.queryByText(help)).not.toBeInTheDocument();
  });

  it("changes preset and verifies options update", async () => {
    render(ProfileSettings);
    const minimalBtn = screen.getByText("Minimal");
    await fireEvent.click(minimalBtn);

    expect(get(profilePreset)).toBe("minimal");
    expect(get(dashboardLayout)).toBe("compact");
    expect(get(refreshInterval)).toBe(5000);
    expect(get(notificationLevel)).toBe("off");

    const balancedBtn = screen.getByText("Balanced");
    await fireEvent.click(balancedBtn);
    expect(get(profilePreset)).toBe("balanced");
    expect(get(refreshInterval)).toBe(2000);
  });

  it("adds and removes favorite processes", async () => {
    render(ProfileSettings);
    const input = screen.getByLabelText(/Favorite Processes/i);
    await fireEvent.input(input, { target: { value: "firefox" } });
    const addBtn = screen.getByLabelText("Add");
    await fireEvent.click(addBtn);

    expect(get(favoriteProcesses)).toContain("firefox");
    expect(screen.getByText("firefox")).toBeInTheDocument();

    const removeBtns = screen.getAllByLabelText("Remove favorite process");
    await fireEvent.click(removeBtns[1]); // Remove firefox

    expect(get(favoriteProcesses)).not.toContain("firefox");
  });

  it("reset to defaults requires confirmation and works when confirmed", async () => {
    aiPrivacyMode.set(true);
    aiDailyLimit.set(50);
    render(ProfileSettings);
    const resetBtn = screen.getByText(/Reset to Defaults/i);

    mockConfirmAction.mockResolvedValueOnce(false);
    await fireEvent.click(resetBtn);
    await waitFor(() => {
      expect(mockConfirmAction).toHaveBeenCalledTimes(1);
    });
    expect(get(aiPrivacyMode)).toBe(true);
    expect(get(displayName)).toBe("Test User");

    await new Promise((resolve) => setTimeout(resolve, 550));
    mockConfirmAction.mockResolvedValueOnce(true);
    await fireEvent.click(resetBtn);
    await waitFor(() => {
      expect(get(displayName)).toBe("");
      expect(get(profilePreset)).toBe("balanced");
      expect(get(dashboardLayout)).toBe("standard");
      expect(get(refreshInterval)).toBe(2000);
      expect(get(favoriteProcesses)).toEqual([]);
      expect(get(notificationLevel)).toBe("all");
      expect(get(aiPrivacyMode)).toBe(false);
      expect(get(aiDailyLimit)).toBeNull();
    });
  });

  it("toggles AI privacy mode", async () => {
    render(ProfileSettings);
    const toggle = document.getElementById("aiPrivacyMode") as HTMLInputElement;
    expect(toggle).toBeInTheDocument();
    expect(toggle.checked).toBe(false);

    await fireEvent.click(toggle);
    expect(get(aiPrivacyMode)).toBe(true);

    await fireEvent.click(toggle);
    expect(get(aiPrivacyMode)).toBe(false);
  });

  it("accepts a valid AI daily limit and clearing it to null", async () => {
    render(ProfileSettings);
    const input = document.getElementById("aiDailyLimit") as HTMLInputElement;
    expect(input).toBeInTheDocument();

    await fireEvent.input(input, { target: { value: "150" } });
    expect(get(aiDailyLimit)).toBe(150);

    await fireEvent.input(input, { target: { value: "0" } });
    expect(get(aiDailyLimit)).toBe(0);

    await fireEvent.input(input, { target: { value: "  " } });
    expect(get(aiDailyLimit)).toBeNull();
  });

  it("ignores out-of-range or non-integer AI daily limit inputs", async () => {
    aiDailyLimit.set(42);
    render(ProfileSettings);
    const input = document.getElementById("aiDailyLimit") as HTMLInputElement;

    await fireEvent.input(input, { target: { value: "-5" } });
    expect(get(aiDailyLimit)).toBe(42);

    await fireEvent.input(input, { target: { value: "999999" } });
    expect(get(aiDailyLimit)).toBe(42);

    await fireEvent.input(input, { target: { value: "3.14" } });
    expect(get(aiDailyLimit)).toBe(42);
  });

  it("invokes get_ai_daily_usage on mount and on refresh click", async () => {
    mockedInvoke.mockResolvedValueOnce([3, 200]);
    render(ProfileSettings);
    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("get_ai_daily_usage");
    });

    mockedInvoke.mockResolvedValueOnce([7, 200]);
    const refreshBtn = screen.getByRole("button", {
      name: /refresh/i,
    });
    await fireEvent.click(refreshBtn);
    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledTimes(2);
    });
  });

  it("tolerates get_ai_daily_usage rejection without throwing", async () => {
    mockedInvoke.mockRejectedValueOnce(new Error("rate_limited"));
    // Should render without throwing even if the IPC fails.
    expect(() => render(ProfileSettings)).not.toThrow();
    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("get_ai_daily_usage");
    });
  });

  // The desktop plugin answers "granted" whatever the system settings say (#190).
  it("does not claim a permission the desktop plugin cannot know", async () => {
    mockIsPermissionGranted.mockResolvedValueOnce(true);
    render(ProfileSettings);
    await waitFor(() => {
      expect(mockIsPermissionGranted).toHaveBeenCalledTimes(1);
    });
    await tick();
    expect(screen.getByText(/allow notifications for OmniMon in your system settings/i)).toBeInTheDocument();
    expect(screen.queryByText(/permission is granted/i)).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Request permission/i })).not.toBeInTheDocument();
  });

  it("prompts for OS notification permission on click and drops the warning", async () => {
    mockIsPermissionGranted.mockResolvedValueOnce(false);
    mockRequestPermission.mockResolvedValueOnce("granted");
    render(ProfileSettings);

    const requestBtn = await screen.findByRole("button", { name: /Request permission/i });
    expect(screen.getByTestId("notif-permission-status")).toHaveTextContent(
      /permission is not granted/i,
    );

    await fireEvent.click(requestBtn);
    await waitFor(() => {
      expect(mockRequestPermission).toHaveBeenCalledTimes(1);
      expect(screen.queryByTestId("notif-permission-status")).not.toBeInTheDocument();
    });
  });

  it("keeps denied status when permission request is declined", async () => {
    mockIsPermissionGranted.mockResolvedValueOnce(false);
    mockRequestPermission.mockResolvedValueOnce("denied");
    render(ProfileSettings);

    const requestBtn = await screen.findByRole("button", { name: /Request permission/i });
    await fireEvent.click(requestBtn);
    await waitFor(() => {
      expect(mockRequestPermission).toHaveBeenCalledTimes(1);
      expect(screen.getByTestId("notif-permission-status")).toHaveTextContent(
        /permission is not granted/i,
      );
    });
    expect(
      screen.getByText(/allow notifications for OmniMon in your system settings/i),
    ).toBeInTheDocument();
  });

  it("falls back to system help when isPermissionGranted fails", async () => {
    mockIsPermissionGranted.mockRejectedValueOnce(new Error("plugin unavailable"));
    expect(() => render(ProfileSettings)).not.toThrow();
    await waitFor(() => {
      expect(mockIsPermissionGranted).toHaveBeenCalledTimes(1);
    });
    expect(
      screen.getByText(/allow notifications for OmniMon in your system settings/i),
    ).toBeInTheDocument();
    expect(screen.queryByTestId("notif-permission-status")).not.toBeInTheDocument();
  });

  it("checks OS notification permission when switched from off to critical", async () => {
    notificationLevel.set("off");
    mockIsPermissionGranted.mockResolvedValueOnce(true);
    render(ProfileSettings);
    expect(mockIsPermissionGranted).not.toHaveBeenCalled();

    await fireEvent.click(screen.getByText("Power"));
    expect(get(notificationLevel)).toBe("critical");
    await waitFor(() => {
      expect(mockIsPermissionGranted).toHaveBeenCalledTimes(1);
      expect(screen.queryByTestId("notif-permission-status")).not.toBeInTheDocument();
    });
  });
});
