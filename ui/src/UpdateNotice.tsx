import { type ReactNode, useEffect, useState } from "react";
import {
  APP_VERSION,
  type AvailableUpdate,
  type ReleaseChannel,
  type UpdateCheckState,
  type UpdateFailure,
} from "./updateCheck";
import { tx } from "./i18n";
import { formatDateTime } from "./i18n/format";
import { useMessages } from "./i18n/useMessages";
import type { MessageKey } from "./i18n/generated/messageKeys";
import { say, type UiMessage } from "./actionMessage";
import { formatUiError } from "./backend";
import { QUIT_UNRESPONSIVE_PREFIX } from "./QuitButton";
import {
  type AppUpdateState,
  canUpdateInApp,
  downloadPercent,
  inDesktopShell,
  type InstallFailure,
  type InstallPhase,
  UPDATE_BUSY_PREFIX,
} from "./appUpdate";

/** Open a release page in the default browser (desktop) or a new tab. */
export function openReleasePage(update: AvailableUpdate) {
  const invoke = window.__TAURI_INTERNALS__?.invoke;
  if (invoke)
    void invoke("open_release_page", { tag: update.tag }).catch(() => window.open(update.url, "_blank", "noopener"));
  else window.open(update.url, "_blank", "noopener");
}

const CONFIRM_MS = 5000;

/** The status-line message for an install the shell did not start. */
export function restartFailureMessage(error: unknown): UiMessage {
  const reason = error instanceof Error ? error.message : String(error);
  if (reason.startsWith(UPDATE_BUSY_PREFIX))
    return say("updates.restartBusyMessage", { programs: reason.slice(UPDATE_BUSY_PREFIX.length) });
  if (reason.startsWith(QUIT_UNRESPONSIVE_PREFIX)) return say("updates.restartUnresponsiveMessage");
  return say("updates.restartRefusedMessage", { reason: formatUiError(error, tx("backendErrors.emptyFailure")) });
}

/**
 * "Restart to update": finishes recordings and stops audio like Quit, then
 * installs the staged, verified update and reopens AudioRouter. The first
 * click asks for confirmation, as Quit does, so a stray click cannot stop
 * audio mid-game.
 */
export function RestartToUpdateButton({
  appUpdate,
  onMessage,
  beforeRestart,
  className,
  label,
}: {
  appUpdate: AppUpdateState;
  onMessage: (message: UiMessage) => void;
  /** Keeps unsaved route edits for the next launch; a failure must not block it. */
  beforeRestart?: () => Promise<void>;
  className: string;
  label: string;
}) {
  const tr = useMessages();
  const [armed, setArmed] = useState(false);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!armed) return;
    const timer = window.setTimeout(() => setArmed(false), CONFIRM_MS);
    return () => window.clearTimeout(timer);
  }, [armed]);
  const { phase } = appUpdate;
  const ready = phase.state === "ready";
  const restart = async () => {
    if (!armed) {
      setArmed(true);
      return;
    }
    setBusy(true);
    try {
      await beforeRestart?.().catch(() => undefined);
      await appUpdate.restart();
      // The app exits when the installer starts; nothing else to update.
    } catch (error) {
      onMessage(restartFailureMessage(error));
      setArmed(false);
    } finally {
      setBusy(false);
    }
  };
  return (
    <button
      type="button"
      className={className}
      disabled={!ready || busy}
      aria-busy={busy}
      title={tr("updates.restartTitle")}
      onClick={() => void restart()}
    >
      {busy || phase.state === "installing" ? tr("updates.restarting") : armed ? tr("updates.restartConfirm") : label}
    </button>
  );
}

/**
 * "AudioRouter 0.0.8" in the header, followed by "0.0.9 available" when a
 * newer release exists, or "Restart to update to 0.0.9" once the shell has
 * downloaded and verified it. It stays on the header's single line, so the
 * notice never moves other content (UI-17).
 */
export function VersionLine({
  update,
  appUpdate,
  onMessage,
  beforeRestart,
}: {
  update: AvailableUpdate | null;
  appUpdate?: AppUpdateState;
  onMessage?: (message: UiMessage) => void;
  beforeRestart?: () => Promise<void>;
}) {
  const tr = useMessages();
  const phase = appUpdate?.phase;
  // With background downloads off, the header is the plain notice.
  const staged =
    appUpdate?.background && phase && (phase.state === "ready" || phase.state === "installing") ? phase.version : null;
  // The download finishing swaps the notice for the restart button with no
  // user action, so while it can happen both share one slot sized to the
  // longer label (UI-17): the header never moves.
  const downloadsHere = Boolean(appUpdate?.background && phase && canUpdateInApp(phase));
  const notice = update && (
    <button
      type="button"
      className="update-link"
      title={tr("version.openRelease", { version: update.version })}
      onClick={() => openReleasePage(update)}
    >
      {tr("version.available", { version: update.version })}
    </button>
  );
  const restart = appUpdate && (staged || (downloadsHere && update)) && (
    <RestartToUpdateButton
      appUpdate={appUpdate}
      onMessage={onMessage ?? (() => undefined)}
      beforeRestart={beforeRestart}
      className="update-link"
      label={tr("version.restartToUpdate", { version: staged ?? update?.version ?? "" })}
    />
  );
  let slot: ReactNode = null;
  if (restart && (downloadsHere || staged)) {
    slot = (
      <span className="update-slot" data-staged={staged ? "true" : "false"}>
        <span className="update-slot-item" data-shown={staged ? "true" : "false"} aria-hidden={!staged} inert={!staged}>
          {restart}
        </span>
        {notice && (
          <span
            className="update-slot-item"
            data-shown={staged ? "false" : "true"}
            aria-hidden={Boolean(staged)}
            inert={Boolean(staged)}
          >
            {notice}
          </span>
        )}
      </span>
    );
  } else if (notice) {
    slot = notice;
  }
  return (
    <p className="eyebrow app-version-line">
      <span lang="en">AudioRouter</span>{" "}
      <span className="app-version" aria-label={tr("version.versionLabel", { version: APP_VERSION })}>
        {APP_VERSION}
      </span>
      {slot && <> · {slot}</>}
    </p>
  );
}

/** One reserved line in Settings → New versions about the in-app update. */
export function installLine(phase: InstallPhase, background = true): string {
  switch (phase.state) {
    case "unavailable":
      return "";
    case "unsupported":
      return tx("updates.installUnsupported");
    case "idle":
      return background ? tx("updates.installIdle") : tx("updates.installNoticeOnly");
    case "downloading": {
      const percent = downloadPercent(phase);
      return percent === null
        ? tx("updates.installDownloading", { version: phase.version })
        : tx("updates.installDownloadingPercent", { version: phase.version, percent });
    }
    case "ready":
      return tx("updates.installReady", { version: phase.version });
    case "failed":
      return tx("updates.installFailed", {
        version: phase.version,
        reason: tx(FAILURE_KEYS[phase.reason]),
      });
    case "installing":
      return tx("updates.installInstalling", { version: phase.version });
  }
}

const FAILURE_KEYS = {
  feed: "updates.installReasonFeed",
  notOffered: "updates.installReasonNotOffered",
  download: "updates.installReasonDownload",
  storage: "updates.installReasonStorage",
  launch: "updates.installReasonLaunch",
} as const satisfies Record<InstallFailure, MessageKey>;

export function checkedAtLabel(lastCheckedAt: number | null, now = Date.now()): string {
  if (lastCheckedAt === null) return tx("updates.notChecked");
  const minutes = Math.max(0, Math.floor((now - lastCheckedAt) / 60_000));
  if (minutes < 1) return tx("updates.checkedJustNow");
  if (minutes < 60) return tx("updates.checkedMinutes", { count: minutes });
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return tx("updates.checkedHours", { count: hours });
  const days = Math.floor(hours / 24);
  return tx("updates.checkedDays", { count: days });
}

export function nextCheckLabel(nextCheckAt: number, now = Date.now()): string {
  if (nextCheckAt <= now) return tx("updates.nextNow");
  const target = new Date(nextCheckAt);
  const current = new Date(now);
  const time = formatDateTime(target, { hour: "numeric", minute: "2-digit" });
  if (target.toDateString() === current.toDateString()) return tx("updates.nextAt", { time });
  const tomorrow = new Date(now);
  tomorrow.setDate(tomorrow.getDate() + 1);
  if (target.toDateString() === tomorrow.toDateString()) return tx("updates.nextTomorrow", { time });
  return tx("updates.nextOn", {
    date: formatDateTime(target, { month: "short", day: "numeric" }),
    time,
  });
}

function failureDetail(
  failure: UpdateFailure | null,
  retrying: boolean,
  nextCheckAt: number | null,
  now: number,
): string {
  const reason =
    failure === "offline"
      ? tx("updates.failureOffline")
      : failure === "rate-limited"
        ? tx("updates.failureRateLimited")
        : tx("updates.failureUnfinished");
  if (nextCheckAt === null) return reason;
  const when = nextCheckLabel(nextCheckAt, now);
  return retrying ? tx("updates.retryingSuffix", { reason, when }) : tx("updates.nextCheckSuffix", { reason, when });
}

function statusHeadline(
  status: UpdateCheckState["status"],
  update: AvailableUpdate | null,
  channel: ReleaseChannel,
): string {
  switch (status) {
    case "off":
      return tx("updates.offHeadline");
    case "idle":
      return tx("updates.idleHeadline");
    case "checking":
      return tx("updates.checkingHeadline");
    case "available":
      return update ? tx("updates.availableHeadline", { version: update.version }) : tx("updates.availableGeneric");
    case "current":
      return channel === "stable" ? tx("updates.currentStable") : tx("updates.currentNewest");
    case "failed":
      return tx("updates.failedHeadline");
  }
}

function nextCheckSuffix(nextCheckAt: number | null, now: number): string {
  return nextCheckAt === null ? "" : ` ${tx("updates.nextCheckOnly", { when: nextCheckLabel(nextCheckAt, now) })}`;
}

function statusDetail(state: UpdateCheckState, channel: ReleaseChannel, now: number): string {
  switch (state.status) {
    case "off":
      return tx("updates.offDetail");
    case "idle":
      return tx("updates.idleDetail");
    case "checking":
      return tx("updates.checkingDetail");
    case "available":
      return `${tx("updates.haveVersion", { version: APP_VERSION })}${nextCheckSuffix(state.nextCheckAt, now)}`;
    case "current":
      return (
        (channel === "stable"
          ? tx("updates.installedStableOnly", { version: APP_VERSION })
          : tx("updates.upToDate", { version: APP_VERSION })) + nextCheckSuffix(state.nextCheckAt, now)
      );
    case "failed":
      return failureDetail(state.failure, state.retrying, state.nextCheckAt, now);
  }
}

/**
 * Settings → New versions. The status slot, action row and controls all keep
 * their space so an asynchronous result never moves the page (UI-17).
 */
export function UpdatesPanel({
  enabled,
  channel,
  onChange,
  onChannelChange,
  updateState,
  appUpdate,
  onMessage,
  beforeRestart,
  onBackgroundChange,
}: {
  enabled: boolean;
  channel: ReleaseChannel;
  onChange: (enabled: boolean) => void;
  onChannelChange: (channel: ReleaseChannel) => void;
  updateState: UpdateCheckState;
  appUpdate?: AppUpdateState;
  onMessage?: (message: UiMessage) => void;
  beforeRestart?: () => Promise<void>;
  onBackgroundChange?: (enabled: boolean) => void;
}) {
  const tr = useMessages();
  // Refresh the relative "Checked ... ago" line while the page stays open.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 60_000);
    return () => window.clearInterval(timer);
  }, []);
  const checking = updateState.status === "checking";
  const update = updateState.update;
  const installPhase: InstallPhase = appUpdate?.phase ?? { state: "unavailable" };
  const background = appUpdate?.background ?? true;
  const desktop = inDesktopShell();
  return (
    <section className="panel updates-panel" aria-labelledby="updates-heading">
      <h3 id="updates-heading">{tr("updates.heading")}</h3>
      <div className="updates-status" data-status={updateState.status}>
        <div className="updates-announcement" role="status" aria-live="polite" aria-atomic="true">
          <p className="updates-headline">{statusHeadline(updateState.status, update, channel)}</p>
          <p className="updates-detail">{statusDetail(updateState, channel, now)}</p>
        </div>
        <p className="updates-last-checked">
          {enabled ? checkedAtLabel(updateState.lastCheckedAt, now) : tr("updates.offStored")}
        </p>
        {/* Always rendered (UI-17): progress swaps text, never the layout. */}
        <p className="updates-install" role="status" aria-live="polite" data-install={installPhase.state}>
          {installLine(installPhase, background)}
        </p>
      </div>
      <div className="updates-actions">
        <button
          type="button"
          className="secondary"
          onClick={updateState.checkNow}
          disabled={!enabled || checking}
          aria-busy={checking}
        >
          {checking ? tr("updates.checking") : tr("updates.checkNow")}
        </button>
        <button
          type="button"
          className="secondary"
          disabled={!update}
          title={update ? tr("version.openRelease", { version: update.version }) : tr("updates.noRelease")}
          onClick={() => {
            if (update) openReleasePage(update);
          }}
        >
          {tr("updates.openReleasePage")}
        </button>
        {/* Present for the whole run in the desktop app (UI-17); enabled only
            once a verified update is staged. */}
        {appUpdate && desktop && (
          <RestartToUpdateButton
            appUpdate={appUpdate}
            onMessage={onMessage ?? (() => undefined)}
            beforeRestart={beforeRestart}
            className="secondary"
            label={tr("updates.restart")}
          />
        )}
      </div>
      {desktop && (
        <div className="setting-toggle-row">
          <label className="updates-toggle">
            <span className="setting-toggle-label">{tr("updates.backgroundDownload")}</span>
            <span className="setting-toggle-control">
              <input
                type="checkbox"
                aria-label={tr("updates.backgroundDownload")}
                checked={background}
                disabled={!enabled || installPhase.state === "unsupported"}
                aria-describedby="update-background-state"
                onChange={(event) => onBackgroundChange?.(event.target.checked)}
              />
              <span className="setting-toggle-state" id="update-background-state">
                {background ? tr("common.on") : tr("common.off")}
              </span>
            </span>
          </label>
        </div>
      )}
      <div className="setting-toggle-row">
        <label className="updates-toggle">
          <span className="setting-toggle-label">{tr("updates.dailyCheck")}</span>
          <span className="setting-toggle-control">
            <input
              type="checkbox"
              aria-label={tr("updates.dailyCheck")}
              checked={enabled}
              aria-describedby="update-check-state"
              onChange={(event) => onChange(event.target.checked)}
            />
            <span className="setting-toggle-state" id="update-check-state">
              {enabled ? tr("common.on") : tr("common.off")}
            </span>
          </span>
        </label>
      </div>
      <label className="updates-channel">
        <span>{tr("updates.channelLabel")}</span>
        <select
          aria-label={tr("updates.channelLabel")}
          value={channel}
          onChange={(event) => onChannelChange(event.target.value === "stable" ? "stable" : "prerelease")}
        >
          <option value="prerelease">{tr("updates.stableAndPrerelease")}</option>
          <option value="stable">{tr("updates.stableOnly")}</option>
        </select>
      </label>
      <small className="muted">{tr("updates.privacyNote")}</small>
    </section>
  );
}
