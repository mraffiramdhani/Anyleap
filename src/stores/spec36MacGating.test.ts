import { beforeEach, describe, expect, it, vi } from "vitest";

const fetchReleasesList = vi.fn();
const getCurrentAppVersion = vi.fn();

vi.mock("../services/updateChecker", () => ({
  fetchReleasesList: (...args: unknown[]) => fetchReleasesList(...args),
  calculateVersionDistance: vi.fn(),
  getCurrentAppVersion: (...args: unknown[]) => getCurrentAppVersion(...args),
}));

vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));

import {
  useAppUpdateStore,
  isUpdateSupportedOnPlatform,
} from "@/stores/appUpdateStore";
import { useKvmStore, defaultPlatformPermissions } from "@/stores/kvmStore";

describe("SPEC-36 macOS auto-updater gate", () => {
  beforeEach(() => {
    fetchReleasesList.mockReset();
    getCurrentAppVersion.mockReset();
    useAppUpdateStore.getState().reset();
    useKvmStore.setState({ platformPermissions: defaultPlatformPermissions });
  });

  it("supports updates on Windows/Linux and not on macOS", () => {
    expect(isUpdateSupportedOnPlatform("windows")).toBe(true);
    expect(isUpdateSupportedOnPlatform("linux")).toBe(true);
    expect(isUpdateSupportedOnPlatform("macos")).toBe(false);
  });

  it("does not hit the release feed on macOS and stays quiet", async () => {
    useKvmStore.setState({
      platformPermissions: { ...defaultPlatformPermissions, platform: "macos" },
    });
    await useAppUpdateStore.getState().checkForUpdates(true);
    expect(fetchReleasesList).not.toHaveBeenCalled();
    const state = useAppUpdateStore.getState();
    expect(state.phase).toBe("idle");
    expect(state.error).toBeNull();
    expect(state.hasUpdate).toBe(false);
  });

  it("still checks and surfaces errors on Windows", async () => {
    getCurrentAppVersion.mockResolvedValue("1.3.0");
    fetchReleasesList.mockRejectedValue(new Error("network down"));
    await useAppUpdateStore.getState().checkForUpdates(false);
    expect(fetchReleasesList).toHaveBeenCalledTimes(1);
    expect(useAppUpdateStore.getState().phase).toBe("error");
    expect(useAppUpdateStore.getState().error).toContain("network down");
  });

  it("refuses to install on macOS with an explicit message", async () => {
    useKvmStore.setState({
      platformPermissions: { ...defaultPlatformPermissions, platform: "macos" },
    });
    await useAppUpdateStore.getState().installUpdate();
    const state = useAppUpdateStore.getState();
    expect(state.phase).toBe("error");
    expect(state.error).toContain("not available on macOS");
  });
});

describe("SPEC-36 macOS input settings defaults", () => {
  it("defaults to os_native mapping at 1.0x sensitivity", () => {
    const settings = useKvmStore.getState().settings;
    expect(settings.crossOsModifierMap).toBe("os_native");
    expect(settings.macPointerSensitivity).toBe(1.0);
  });

  it("round-trips values through a persisted settings blob", () => {
    const before = useKvmStore.getState().settings;
    useKvmStore.getState().updateSettings({
      crossOsModifierMap: "physical",
      macPointerSensitivity: 1.75,
    });
    const after = useKvmStore.getState().settings;
    expect(after.crossOsModifierMap).toBe("physical");
    expect(after.macPointerSensitivity).toBe(1.75);
    // Restore so other suites see pristine defaults.
    useKvmStore.getState().updateSettings({
      crossOsModifierMap: before.crossOsModifierMap,
      macPointerSensitivity: before.macPointerSensitivity,
    });
    const raw = localStorage.getItem("anyleap_kvm_settings");
    expect(raw).toBeTruthy();
    expect(JSON.parse(raw as string).crossOsModifierMap).toBeDefined();
  });

  it("marks Windows/Linux permission probes as not_applicable", () => {
    expect(defaultPlatformPermissions).toEqual({
      platform: "windows",
      accessibility: "not_applicable",
      inputMonitoring: "not_applicable",
      screenAudioRecording: "not_applicable",
    });
  });
});
