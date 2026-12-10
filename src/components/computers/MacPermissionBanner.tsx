import { useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useKvmStore } from "@/stores/kvmStore";
import type { PlatformPermissions } from "@/types/kvm";

/**
 * macOS TCC onboarding (SPEC-36 §5.5). Renders nothing on Windows/Linux and
 * nothing once both required grants are present, so the Windows Computers tab is
 * byte-identical to before.
 */
export function macPermissionsNeeded(permissions: PlatformPermissions): boolean {
  if (permissions.platform !== "macos") return false;
  return (
    permissions.accessibility !== "granted" ||
    permissions.inputMonitoring !== "granted"
  );
}

const ACCESSIBILITY_DEEP_LINK =
  "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
const INPUT_MONITORING_DEEP_LINK =
  "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent";

function PermissionRow({
  title,
  status,
  deepLink,
  action,
}: {
  title: string;
  status: string;
  deepLink: string;
  action: string;
}) {
  const granted = status === "granted";
  return (
    <div className="flex flex-wrap items-center justify-between gap-2 py-1.5">
      <div className="flex items-center gap-2">
        <span
          aria-hidden="true"
          className={`inline-block h-2 w-2 rounded-full ${
            granted ? "bg-gold-400" : "bg-status-danger"
          }`}
        />
        <span className="text-sm text-text-strong">{title}</span>
        <span className="font-mono text-[11px] uppercase tracking-wide text-text-muted">
          {granted ? "granted" : "needed"}
        </span>
      </div>
      {!granted && (
        <button
          type="button"
          onClick={() => void openUrl(deepLink).catch(() => {})}
          className="btn-tactile shrink-0 cursor-pointer rounded-lg border border-ink-700 bg-ink-800 px-3 py-1.5 text-xs font-medium text-text-strong hover:border-text-muted focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-gold-400"
        >
          {action}
        </button>
      )}
    </div>
  );
}

export function MacPermissionBanner() {
  const permissions = useKvmStore((s) => s.platformPermissions);
  const refreshPermissions = useKvmStore((s) => s.refreshPlatformPermissions);
  const [checking, setChecking] = useState(false);

  if (!macPermissionsNeeded(permissions)) return null;

  const checkAgain = async () => {
    setChecking(true);
    try {
      await refreshPermissions();
    } finally {
      setChecking(false);
    }
  };

  return (
    <section
      data-testid="mac-permission-banner"
      className="rounded-xl border border-ink-700 bg-ink-900 p-4"
      aria-labelledby="mac-permission-title"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 id="mac-permission-title" className="text-sm font-semibold text-text-strong">
          Allow AnyLeap to control this Mac
        </h3>
        <button
          type="button"
          onClick={() => void checkAgain()}
          disabled={checking}
          className="btn-tactile shrink-0 cursor-pointer rounded-lg border border-gold-400 bg-ink-800 px-3 py-1.5 text-xs font-medium text-gold-400 hover:bg-ink-700 disabled:cursor-wait disabled:opacity-70 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-gold-400"
        >
          {checking ? "Checking…" : "Check again"}
        </button>
      </div>
      <p className="mt-1 text-[11px] leading-snug text-text-muted">
        macOS asks for permission before any app can drive the pointer or read
        the keyboard. Grant both, then come back and press Check again — no
        restart needed.
      </p>
      <div className="mt-2 divide-y divide-ink-800">
        <PermissionRow
          title="Accessibility"
          status={permissions.accessibility}
          deepLink={ACCESSIBILITY_DEEP_LINK}
          action="Open Accessibility Settings"
        />
        <PermissionRow
          title="Input Monitoring"
          status={permissions.inputMonitoring}
          deepLink={INPUT_MONITORING_DEEP_LINK}
          action="Open Input Monitoring Settings"
        />
      </div>
      <p className="mt-2 text-[11px] leading-snug text-text-muted">
        On macOS Sequoia and later, also check{" "}
        <span className="text-text-strong">Privacy &amp; Security → Local Network</span>{" "}
        if no PCs appear in discovery.
      </p>
    </section>
  );
}
