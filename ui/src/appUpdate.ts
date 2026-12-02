/**
 * In-app update for the per-user MSI (UI-18; owner decision 2026-11-30).
 * When the daily check finds a newer release, the desktop shell downloads its
 * signed MSI in the background and verifies it. The page only shows progress
 * and offers "Restart to update"; it passes nothing but the release tag, and
 * the shell builds the feed address and checks the signature itself.
 *
 * Copies installed another way (the NSIS setup, development builds) report
 * "unsupported" and keep the release-page link.
 */
import { useCallback, useEffect, useState } from "react";
import type { AvailableUpdate, UpdateCheckState } from "./updateCheck";

export type InstallFailure = "feed" | "notOffered" | "download" | "storage" | "launch";

export type InstallPhase =
  | { state: "unavailable" }
  | { state: "unsupported"; reason: "notMsiInstall" | "noKey" }
  | { state: "idle" }
  | { state: "downloading"; version: string; downloaded: number; total: number | null }
  | { state: "ready"; version: string }
  | { state: "failed"; version: string; reason: InstallFailure }
  | { state: "installing"; version: string };

/** The shell's prefix for an install blocked by other AudioRouter programs. */
export const UPDATE_BUSY_PREFIX = "updateBusy: ";
const BACKGROUND_KEY = "audiorouter.ui.update-background-download";

/**
 * Settings → New versions → "Download new versions in the background".
 * On by default (owner, 2026-11-30). Off restores the notice-only behavior:
 * the header names the new version and links to its release page.
 */
export function backgroundUpdatesEnabled(): boolean {
  if (typeof window === "undefined") return true;
  try {
    return window.localStorage.getItem(BACKGROUND_KEY) !== "off";
  } catch {
    return true;
  }
}

export function setBackgroundUpdatesEnabled(enabled: boolean) {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(BACKGROUND_KEY, enabled ? "on" : "off");
  } catch {
    /* best effort */
  }
}

/** True in the desktop shell, known synchronously so layout never waits on it. */
export function inDesktopShell(): boolean {
  return Boolean(shellInvoke());
}
const POLL_MS = 1000;
const VERSION_PATTERN = /^\d+\.\d+\.\d+$/;
const FAILURES: readonly InstallFailure[] = ["feed", "notOffered", "download", "storage", "launch"];

type Invoke = (command: string, args?: Record<string, unknown>) => Promise<unknown>;

function shellInvoke(): Invoke | undefined {
  return typeof window === "undefined" ? undefined : window.__TAURI_INTERNALS__?.invoke;
}

function count(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null;
}

/** The shell's answer as a phase; anything malformed reads as "unavailable". */
export function parseInstallPhase(value: unknown): InstallPhase {
  if (!value || typeof value !== "object" || Array.isArray(value)) return { state: "unavailable" };
  const record = value as Record<string, unknown>;
  const version = typeof record.version === "string" && VERSION_PATTERN.test(record.version) ? record.version : null;
  switch (record.state) {
    case "unsupported":
      return { state: "unsupported", reason: record.reason === "noKey" ? "noKey" : "notMsiInstall" };
    case "idle":
      return { state: "idle" };
    case "downloading": {
      const downloaded = count(record.downloaded);
      if (!version || downloaded === null) break;
      const total = count(record.total);
      return { state: "downloading", version, downloaded, total: total && total > 0 ? total : null };
    }
    case "ready":
      if (version) return { state: "ready", version };
      break;
    case "failed": {
      const reason = FAILURES.find((failure) => failure === record.reason) ?? "download";
      if (version) return { state: "failed", version, reason };
      break;
    }
    case "installing":
      if (version) return { state: "installing", version };
      break;
  }
  return { state: "unavailable" };
}

/** Whole percent of a known download size, never above 100. */
export function downloadPercent(phase: InstallPhase): number | null {
  if (phase.state !== "downloading" || phase.total === null) return null;
  return Math.min(100, Math.floor((phase.downloaded / phase.total) * 100));
}

/**
 * The release to stage from the daily check's state: its update, `null` only
 * when the check answered "nothing newer" for the chosen channel, and
 * `undefined` while unknown, so a startup or a failed check never discards a
 * staged update.
 */
export function updateTargetFor(
  check: Pick<UpdateCheckState, "status" | "update">,
): AvailableUpdate | null | undefined {
  if (check.status === "current") return null;
  return check.update ?? undefined;
}

/** True when this copy updates itself in the app (the shell supports it). */
export function canUpdateInApp(phase: InstallPhase): boolean {
  return phase.state !== "unavailable" && phase.state !== "unsupported";
}

export type AppUpdateState = {
  phase: InstallPhase;
  /** Background downloads are on; off means notice only. */
  background: boolean;
  /** Finish recordings, stop audio and install. Rejects with the reason it did not. */
  restart: () => Promise<void>;
};

/**
 * The shell's update phase.
 *
 * `target` is the release the daily check wants: an update to stage, `null`
 * when the check found none for the chosen channel, or `undefined` while
 * that is not known yet (before the first answer, or after a failed check).
 *
 * With background downloads on, asks the shell to stage the target and polls
 * while it downloads; a definite "none" (for example after switching to
 * stable releases only) discards what was staged. With them off, or with the
 * daily check off, tells the shell to stop and forget any download, so only
 * the new-version notice remains.
 */
export function useAppUpdate(target: AvailableUpdate | null | undefined, background = true): AppUpdateState {
  const [phase, setPhase] = useState<InstallPhase>({ state: "unavailable" });
  const tag = target === undefined ? undefined : (target?.tag ?? null);

  useEffect(() => {
    const invoke = shellInvoke();
    if (!invoke) return;
    let live = true;
    const apply = (value: unknown) => {
      if (live) setPhase(parseInstallPhase(value));
    };
    const request =
      !background || tag === null
        ? invoke("update_cancel")
        : tag
          ? invoke("update_prepare", { tag })
          : invoke("update_status");
    void request.then(apply, () => undefined);
    return () => {
      live = false;
    };
  }, [tag, background]);

  const downloading = background && phase.state === "downloading";
  useEffect(() => {
    const invoke = shellInvoke();
    if (!invoke || !downloading) return;
    let live = true;
    const timer = window.setInterval(() => {
      void invoke("update_status").then(
        (value) => {
          if (live) setPhase(parseInstallPhase(value));
        },
        () => undefined,
      );
    }, POLL_MS);
    return () => {
      live = false;
      window.clearInterval(timer);
    };
  }, [downloading]);

  const restart = useCallback(async () => {
    const invoke = shellInvoke();
    if (!invoke) throw new Error("Updating needs the AudioRouter desktop app.");
    try {
      // On success the app exits and the installer starts the new version.
      await invoke("update_install");
    } finally {
      const value = await invoke("update_status").catch(() => undefined);
      if (value !== undefined) setPhase(parseInstallPhase(value));
    }
  }, []);

  return { phase, background, restart };
}
