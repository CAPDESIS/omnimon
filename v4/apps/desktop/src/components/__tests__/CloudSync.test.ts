import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { invoke } from "@tauri-apps/api/core";

import CloudSync from "../CloudSync.svelte";
import { cloudSyncEnabled } from "../../stores/preferences";

const mockInvoke = vi.mocked(invoke);

const PLACEHOLDER_SAVED = "Key saved. Enter a new one to replace it";

describe("CloudSync", () => {
  afterEach(() => {
    cleanup();
  });

  beforeEach(() => {
    mockInvoke.mockReset();
    cloudSyncEnabled.set(true);
  });

  afterEach(() => {
    cloudSyncEnabled.set(false);
  });

  it("never receives the stored secret: has_cloud_key bool + saved placeholder (#340)", async () => {
    mockInvoke.mockImplementation(async (command, payload) => {
      if (command === "has_cloud_key") return true;
      if (command === "save_cloud_key") return undefined;
      if (command === "sync_cloud") return { uploaded_bytes: 123, sha256: "a".repeat(64) };
      throw new Error(`Unexpected command: ${String(command)} ${JSON.stringify(payload)}`);
    });

    render(CloudSync);

    const input = await screen.findByLabelText("API Key:");
    // The key stays in the Rust keyring: the input must be empty, with
    // only the saved-state placeholder hinting that a key exists.
    expect(input).toHaveValue("");
    expect(input).toHaveAttribute("placeholder", PLACEHOLDER_SAVED);
    expect(mockInvoke).not.toHaveBeenCalledWith("get_cloud_key");

    await fireEvent.click(screen.getByText("Sync now"));

    expect(await screen.findByText("Sync completed (123 bytes uploaded).")).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith("sync_cloud");
  });

  it("shows the entry placeholder when no key is stored (#340)", async () => {
    mockInvoke.mockImplementation(async (command) => {
      if (command === "has_cloud_key") return false;
      throw new Error(`Unexpected command: ${String(command)}`);
    });

    render(CloudSync);

    const input = await screen.findByLabelText("API Key:");
    expect(input).toHaveValue("");
    expect(input).toHaveAttribute("placeholder", "Enter your CrabNebula API key");
    expect(screen.getByText("Save key")).toBeDisabled();
  });

  it("keeps Sync disabled until cloud consent is granted (#241)", async () => {
    cloudSyncEnabled.set(false);
    mockInvoke.mockImplementation(async (command) => {
      if (command === "has_cloud_key") return false;
      throw new Error(`Unexpected command: ${String(command)}`);
    });

    render(CloudSync);

    // Field declaration is always visible, consent starts off.
    expect(await screen.findByText(/uploads a telemetry snapshot to CrabNebula/)).toBeInTheDocument();
    expect(screen.getByText("Sync now")).toBeDisabled();

    const consent = screen.getByLabelText(/Allow cloud sync/);
    expect(consent).not.toBeChecked();
    await fireEvent.click(consent);

    expect(screen.getByText("Sync now")).toBeEnabled();
    expect(mockInvoke).not.toHaveBeenCalledWith("sync_cloud");
  });

  it("saves a typed key, then clears the input and shows the saved placeholder (#340)", async () => {
    mockInvoke.mockImplementation(async (command) => {
      if (command === "has_cloud_key") return false;
      if (command === "save_cloud_key") return undefined;
      throw new Error(`Unexpected command: ${String(command)}`);
    });

    render(CloudSync);

    const input = await screen.findByLabelText("API Key:");
    await fireEvent.input(input, { target: { value: "cn_live_new_key" } });
    await fireEvent.click(screen.getByText("Save key"));

    expect(await screen.findByText("Key saved successfully!")).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith("save_cloud_key", { key: "cn_live_new_key" });
    // The secret must not linger in webview state after saving.
    expect(input).toHaveValue("");
    expect(input).toHaveAttribute("placeholder", PLACEHOLDER_SAVED);
  });

  it("muestra error limpio sin clave al sincronizar", async () => {
    mockInvoke.mockImplementation(async (command) => {
      if (command === "has_cloud_key") return true;
      if (command === "sync_cloud") throw "no cloud key configured";
      return undefined;
    });

    render(CloudSync);
    await screen.findByLabelText("API Key:");
    await fireEvent.click(screen.getByText("Sync now"));

    expect(await screen.findByText("Error: no cloud key configured")).toBeInTheDocument();
  });

  it("maneja estado offline", async () => {
    mockInvoke.mockRejectedValueOnce(new Error("offline"));

    render(CloudSync);

    await waitFor(() => {
      const input = screen.getByLabelText("API Key:");
      expect(input).toHaveValue("");
      expect(screen.getByText("Save key")).toBeDisabled();
      expect(screen.getByRole("status")).toHaveTextContent("Error: offline");
    });
  });
});
