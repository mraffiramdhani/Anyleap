// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useKvmStore, defaultPlatformPermissions } from "@/stores/kvmStore";
import { MacPermissionBanner, macPermissionsNeeded } from "@/components/computers/MacPermissionBanner";
import { MouseKeyboardSection } from "@/components/settings/MouseKeyboardSection";
import { ClipboardFilesSection } from "@/components/settings/ClipboardFilesSection";
import { AudioMediaPowerSection } from "@/components/settings/AudioMediaPowerSection";

vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn().mockResolvedValue(undefined),
  openPath: vi.fn().mockResolvedValue(undefined),
  revealItemInDir: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn().mockResolvedValue(null),
}));

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT =
  true;

const macDenied = {
  platform: "macos" as const,
  accessibility: "denied" as const,
  inputMonitoring: "denied" as const,
  screenAudioRecording: "not_applicable" as const,
};

const macGranted = {
  platform: "macos" as const,
  accessibility: "granted" as const,
  inputMonitoring: "granted" as const,
  screenAudioRecording: "denied" as const,
};

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  useKvmStore.setState({ platformPermissions: defaultPlatformPermissions });
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

function render(node: React.ReactNode) {
  act(() => root.render(node));
}

const showAll = () => true;

describe("MacPermissionBanner (SPEC-36 P1.6)", () => {
  it("renders nothing on Windows and keeps every permission not_applicable", () => {
    expect(macPermissionsNeeded(defaultPlatformPermissions)).toBe(false);
    render(<MacPermissionBanner />);
    expect(host.querySelector('[data-testid="mac-permission-banner"]')).toBeNull();
  });

  it("renders both TCC rows and the Local Network hint on macOS when denied", () => {
    useKvmStore.setState({ platformPermissions: macDenied });
    render(<MacPermissionBanner />);
    const banner = host.querySelector('[data-testid="mac-permission-banner"]');
    expect(banner).not.toBeNull();
    expect(banner?.textContent).toContain("Accessibility");
    expect(banner?.textContent).toContain("Input Monitoring");
    expect(banner?.textContent).toContain("Local Network");
    expect(banner?.textContent).toContain("Open Accessibility Settings");
    expect(banner?.textContent).toContain("Open Input Monitoring Settings");
  });

  it("disappears once both required permissions are granted", () => {
    useKvmStore.setState({ platformPermissions: macGranted });
    expect(macPermissionsNeeded(macGranted)).toBe(false);
    render(<MacPermissionBanner />);
    expect(host.querySelector('[data-testid="mac-permission-banner"]')).toBeNull();
  });

  it("asks for Accessibility alone while only Input Monitoring is granted", () => {
    useKvmStore.setState({
      platformPermissions: { ...macGranted, accessibility: "denied" },
    });
    render(<MacPermissionBanner />);
    const banner = host.querySelector('[data-testid="mac-permission-banner"]');
    expect(banner?.textContent).toContain("Open Accessibility Settings");
    expect(banner?.textContent).not.toContain("Open Input Monitoring Settings");
  });

  it("Check again re-invokes the backend permission probe", () => {
    const refresh = vi.fn().mockResolvedValue(undefined);
    useKvmStore.setState({
      platformPermissions: macDenied,
      refreshPlatformPermissions: refresh,
    });
    render(<MacPermissionBanner />);
    const button = Array.from(host.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Check again")
    );
    expect(button).toBeDefined();
    act(() => button?.click());
    expect(refresh).toHaveBeenCalledTimes(1);
  });
});

describe("macOS capability gating (SPEC-36 P1.7)", () => {
  it("shows the cross-OS modifier and pointer controls only on macOS", () => {
    useKvmStore.setState({ platformPermissions: defaultPlatformPermissions });
    render(<MouseKeyboardSection show={showAll} />);
    expect(host.textContent).not.toContain("Modifier mapping to Windows PCs");
    expect(host.textContent).not.toContain("Pointer speed to other PCs");
    act(() => root.unmount());
    root = createRoot(host);

    useKvmStore.setState({ platformPermissions: macDenied });
    render(<MouseKeyboardSection show={showAll} />);
    expect(host.textContent).toContain("Modifier mapping to Windows PCs");
    expect(host.textContent).toContain("Pointer speed to other PCs");
    expect(host.textContent).toContain("Control + Option + Esc");
  });

  it("hides Windows-only clipboard, drag & drop, and pointer scheme rows on macOS", () => {
    useKvmStore.setState({ platformPermissions: defaultPlatformPermissions });
    render(<ClipboardFilesSection show={showAll} />);
    expect(host.textContent).toContain("Share copied text");
    expect(host.textContent).toContain("Drag and drop files between PCs");
    act(() => root.unmount());
    root = createRoot(host);

    useKvmStore.setState({ platformPermissions: macDenied });
    render(<ClipboardFilesSection show={showAll} />);
    expect(host.textContent).not.toContain("Share copied text");
    expect(host.textContent).not.toContain("Drag and drop files between PCs");
    expect(host.textContent).not.toContain("Match pointer style");
  });

  it("renders no audio/media/power controls on macOS", () => {
    useKvmStore.setState({ platformPermissions: defaultPlatformPermissions });
    render(<AudioMediaPowerSection show={showAll} />);
    expect(host.textContent).toContain("Play Linked PC audio on this PC");
    act(() => root.unmount());
    root = createRoot(host);

    useKvmStore.setState({ platformPermissions: macDenied });
    render(<AudioMediaPowerSection show={showAll} />);
    expect(host.textContent).toBe("");
  });
});
