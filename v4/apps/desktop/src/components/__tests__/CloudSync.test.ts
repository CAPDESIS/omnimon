import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { invoke } from "@tauri-apps/api/core";

import CloudSync from "../CloudSync.svelte";
import { cloudSyncEnabled } from "../../stores/preferences";

const { mockStore } = vi.hoisted(() => ({
  mockStore: { get: vi.fn(), set: vi.fn(), save: vi.fn() },
}));
vi.mock("@tauri-apps/plugin-store", () => ({ load: vi.fn(async () => mockStore) }));

const mockInvoke = vi.mocked(invoke);

const PLACEHOLDER_SAVED = "Key saved. Enter a new one to replace it";

describe("CloudSync", () => {
  afterEach(() => {
    cleanup();
  });

  beforeEach(() => {
    mockInvoke.mockReset();
    mockStore.set.mockReset();
    mockStore.save.mockReset();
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
    await waitFor(() => expect(input).toHaveAttribute("placeholder", PLACEHOLDER_SAVED));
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

  it("tells users with a saved key that sync needs consent, and saves it before uploading (#241)", async () => {
    cloudSyncEnabled.set(false);
    const steps: string[] = [];
    let savedConsent: unknown;
    mockStore.set.mockImplementation(async (key: string, value: unknown) => {
      if (key === "cloudSyncEnabled") savedConsent = value;
    });
    mockInvoke.mockImplementation(async (command) => {
      if (command === "save_preferences") {
        steps.push(`save:${String(savedConsent)}`);
        return undefined;
      }
      if (command === "has_cloud_key") return true;
      if (command === "sync_cloud") {
        steps.push("sync");
        return { uploaded_bytes: 5, sha256: "a".repeat(64) };
      }
      return undefined;
    });

    render(CloudSync);
    expect(await screen.findByText(/now needs your permission/)).toBeInTheDocument();

    const consent = screen.getByLabelText(/Allow cloud sync/);
    await fireEvent.click(consent);
    await waitFor(() => expect(steps).toEqual(["save:true"]));
    expect(screen.queryByText(/now needs your permission/)).not.toBeInTheDocument();

    await fireEvent.click(screen.getByText("Sync now"));
    await screen.findByText("Sync completed (5 bytes uploaded).");
    expect(steps).toEqual(["save:true", "save:true", "sync"]);

    // Revoking is persisted at once too.
    await fireEvent.click(consent);
    await waitFor(() => expect(steps.at(-1)).toBe("save:false"));
    expect(screen.getByText("Sync now")).toBeDisabled();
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

    expect(await screen.findByText("Error: No cloud key saved. Enter your CrabNebula API key and save it first.")).toBeInTheDocument();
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
