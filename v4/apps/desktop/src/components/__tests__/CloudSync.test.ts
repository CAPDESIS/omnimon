import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { invoke } from "@tauri-apps/api/core";

import CloudSync from "../CloudSync.svelte";

const mockInvoke = vi.mocked(invoke);

const PLACEHOLDER_SAVED = "Key saved. Enter a new one to replace it";

describe("CloudSync", () => {
  afterEach(() => {
    cleanup();
  });

  beforeEach(() => {
    mockInvoke.mockReset();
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
    // has_cloud_key resolves async through the ipc wrapper (#156), so
    // wait for the saved-state placeholder instead of racing it.
    await waitFor(() => {
      expect(input).toHaveAttribute("placeholder", PLACEHOLDER_SAVED);
    });
    expect(input).toHaveValue("");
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
