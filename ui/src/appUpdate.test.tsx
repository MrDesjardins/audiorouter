/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  type AppUpdateState,
  backgroundUpdatesEnabled,
  setBackgroundUpdatesEnabled,
  canUpdateInApp,
  downloadPercent,
  type InstallPhase,
  parseInstallPhase,
  UPDATE_BUSY_PREFIX,
  updateTargetFor,
  useAppUpdate,
} from "./appUpdate";
import { installLine, restartFailureMessage, UpdatesPanel, VersionLine } from "./UpdateNotice";
import { CHECK_INTERVAL_MS, type UpdateCheckState } from "./updateCheck";
import { QUIT_UNRESPONSIVE_PREFIX } from "./QuitButton";

type Invoke = (command: string, args?: Record<string, unknown>) => Promise<unknown>;

const update = {
  version: "99.0.0",
  tag: "v99.0.0",
  url: "https://github.com/MrDesjardins/audiorouter/releases/tag/v99.0.0",
};

function installShell(invoke: Invoke) {
  (window as unknown as { __TAURI_INTERNALS__?: { invoke: Invoke } }).__TAURI_INTERNALS__ = { invoke };
}

beforeEach(() => {
  delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
});

describe("parseInstallPhase", () => {
  it("reads every phase the shell sends", () => {
    expect(parseInstallPhase({ state: "unsupported", reason: "notMsiInstall" })).toEqual({
      state: "unsupported",
      reason: "notMsiInstall",
    });
    expect(parseInstallPhase({ state: "unsupported", reason: "noKey" })).toEqual({
      state: "unsupported",
      reason: "noKey",
    });
    expect(parseInstallPhase({ state: "idle" })).toEqual({ state: "idle" });
    expect(parseInstallPhase({ state: "downloading", version: "0.0.36", downloaded: 5, total: 10 })).toEqual({
      state: "downloading",
      version: "0.0.36",
      downloaded: 5,
      total: 10,
    });
    expect(parseInstallPhase({ state: "ready", version: "0.0.36" })).toEqual({ state: "ready", version: "0.0.36" });
    expect(parseInstallPhase({ state: "failed", version: "0.0.36", reason: "notOffered" })).toEqual({
      state: "failed",
      version: "0.0.36",
      reason: "notOffered",
    });
    expect(parseInstallPhase({ state: "installing", version: "0.0.36" })).toEqual({
      state: "installing",
      version: "0.0.36",
    });
  });

  it("treats anything malformed as unavailable", () => {
    for (const value of [
      null,
      "ready",
      [],
      { state: "ready" },
      { state: "ready", version: "<img>" },
      { state: "downloading", version: "0.0.36", downloaded: -1 },
      { state: "mystery" },
    ]) {
      expect(parseInstallPhase(value)).toEqual({ state: "unavailable" });
    }
    expect(parseInstallPhase({ state: "failed", version: "0.0.36", reason: "other" })).toEqual({
      state: "failed",
      version: "0.0.36",
      reason: "download",
    });
  });

  it("reports a bounded percent only for a known size", () => {
    expect(downloadPercent({ state: "downloading", version: "1.0.0", downloaded: 50, total: 200 })).toBe(25);
    expect(downloadPercent({ state: "downloading", version: "1.0.0", downloaded: 300, total: 200 })).toBe(100);
    expect(downloadPercent({ state: "downloading", version: "1.0.0", downloaded: 1, total: null })).toBeNull();
    expect(downloadPercent({ state: "idle" })).toBeNull();
    expect(canUpdateInApp({ state: "unsupported", reason: "notMsiInstall" })).toBe(false);
    expect(canUpdateInApp({ state: "unavailable" })).toBe(false);
    expect(canUpdateInApp({ state: "idle" })).toBe(true);
  });
});

describe("useAppUpdate", () => {
  it("stays unavailable without the desktop shell", () => {
    const { result } = renderHook(() => useAppUpdate(update));
    expect(result.current.phase).toEqual({ state: "unavailable" });
  });

  it("asks the shell to stage a found release by tag only, then polls the download", async () => {
    const calls: [string, Record<string, unknown> | undefined][] = [];
    let downloaded = 0;
    installShell(async (command, args) => {
      calls.push([command, args]);
      if (command === "update_prepare") return { state: "downloading", version: "99.0.0", downloaded: 0, total: 100 };
      downloaded += 50;
      return downloaded >= 100
        ? { state: "ready", version: "99.0.0" }
        : { state: "downloading", version: "99.0.0", downloaded, total: 100 };
    });
    const { result } = renderHook(() => useAppUpdate(update));
    await waitFor(() => expect(result.current.phase.state).toBe("downloading"));
    expect(calls[0]).toEqual(["update_prepare", { tag: "v99.0.0" }]);
    await waitFor(() => expect(result.current.phase).toEqual({ state: "ready", version: "99.0.0" }), {
      timeout: 4000,
    });
    expect(calls.slice(1).every(([command]) => command === "update_status")).toBe(true);
  });

  it("only reads the status while the check has no answer yet", async () => {
    const invoke = vi.fn<Invoke>(async () => ({ state: "ready", version: "99.0.0" }));
    installShell(invoke);
    const { result } = renderHook(() => useAppUpdate(undefined));
    await waitFor(() => expect(result.current.phase.state).toBe("ready"));
    expect(invoke).toHaveBeenCalledWith("update_status");
    expect(invoke).not.toHaveBeenCalledWith("update_prepare", expect.anything());
    expect(invoke).not.toHaveBeenCalledWith("update_cancel");
  });

  it("discards a staged update once the check finds nothing newer", async () => {
    const invoke = vi.fn<Invoke>(async () => ({ state: "idle" }));
    installShell(invoke);
    const { result } = renderHook(() => useAppUpdate(null));
    await waitFor(() => expect(result.current.phase.state).toBe("idle"));
    expect(invoke).toHaveBeenCalledWith("update_cancel");
    expect(invoke).not.toHaveBeenCalledWith("update_prepare", expect.anything());
  });

  it("derives the target from the daily check without guessing", () => {
    expect(updateTargetFor({ status: "available", update })).toBe(update);
    expect(updateTargetFor({ status: "current", update: null })).toBeNull();
    // A failed check keeps the last found update, or knows nothing.
    expect(updateTargetFor({ status: "failed", update })).toBe(update);
    expect(updateTargetFor({ status: "failed", update: null })).toBeUndefined();
    expect(updateTargetFor({ status: "idle", update: null })).toBeUndefined();
    expect(updateTargetFor({ status: "checking", update: null })).toBeUndefined();
    expect(updateTargetFor({ status: "off", update: null })).toBeUndefined();
  });

  it("refreshes the phase after a refused install and passes the reason on", async () => {
    installShell(async (command) => {
      if (command === "update_install") throw `${UPDATE_BUSY_PREFIX}audiorouter-cli.exe`;
      return { state: "ready", version: "99.0.0" };
    });
    const { result } = renderHook(() => useAppUpdate(update));
    await waitFor(() => expect(result.current.phase.state).toBe("ready"));
    await expect(act(() => result.current.restart())).rejects.toBe(`${UPDATE_BUSY_PREFIX}audiorouter-cli.exe`);
    expect(result.current.phase.state).toBe("ready");
  });
});

function appUpdate(phase: InstallPhase, restart = vi.fn(async () => undefined), background = true): AppUpdateState {
  return { phase, background, restart };
}

function checkState(values: Partial<UpdateCheckState> = {}): UpdateCheckState {
  return {
    status: "available",
    update,
    lastCheckedAt: Date.now(),
    lastAttemptAt: Date.now(),
    nextCheckAt: Date.now() + CHECK_INTERVAL_MS,
    retrying: false,
    failure: null,
    failureCount: 0,
    checkNow: vi.fn(),
    ...values,
  };
}

describe("Restart to update", () => {
  it("keeps the release link until the update is staged", () => {
    render(
      <VersionLine
        update={update}
        appUpdate={appUpdate({ state: "downloading", version: "99.0.0", downloaded: 1, total: 2 })}
      />,
    );
    expect(screen.getByRole("button", { name: "99.0.0 available" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Restart to update/ })).toBeNull();
  });

  it("asks for a second click, saves edits first, then restarts", async () => {
    const restart = vi.fn(async () => undefined);
    const beforeRestart = vi.fn(async () => undefined);
    render(
      <VersionLine
        update={update}
        appUpdate={appUpdate({ state: "ready", version: "99.0.0" }, restart)}
        beforeRestart={beforeRestart}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Restart to update to 99.0.0" }));
    expect(restart).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Click again to restart" }));
    await waitFor(() => expect(restart).toHaveBeenCalledTimes(1));
    expect(beforeRestart).toHaveBeenCalledTimes(1);
  });

  it("reports why nothing was installed", async () => {
    const onMessage = vi.fn();
    const restart = vi.fn(async () => {
      throw new Error(`${UPDATE_BUSY_PREFIX}audiorouter-cli.exe`);
    });
    render(
      <VersionLine
        update={update}
        appUpdate={appUpdate({ state: "ready", version: "99.0.0" }, restart)}
        onMessage={onMessage}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Restart to update to 99.0.0" }));
    fireEvent.click(screen.getByRole("button", { name: "Click again to restart" }));
    await waitFor(() => expect(onMessage).toHaveBeenCalledTimes(1));
    expect(onMessage.mock.calls[0][0].tone).toBe("error");
    expect(onMessage.mock.calls[0][0].text).toContain("audiorouter-cli.exe");
    expect(screen.getByRole("button", { name: "Restart to update to 99.0.0" })).toBeTruthy();
  });

  it("names refusals and an unanswered backend distinctly", () => {
    expect(restartFailureMessage(new Error(`${QUIT_UNRESPONSIVE_PREFIX}timeout`)).key).toBe(
      "updates.restartUnresponsiveMessage",
    );
    expect(restartFailureMessage("a recording is still finishing").key).toBe("updates.restartRefusedMessage");
  });

  it("enables the panel action only when this copy has an update staged", () => {
    installShell(async () => ({ state: "idle" }));
    const { rerender } = render(
      <UpdatesPanel
        enabled
        channel="prerelease"
        onChange={vi.fn()}
        onChannelChange={vi.fn()}
        updateState={checkState()}
        appUpdate={appUpdate({ state: "unsupported", reason: "notMsiInstall" })}
      />,
    );
    expect((screen.getByRole("button", { name: "Restart to update" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText(/wasn't installed from the \.msi package/)).toBeTruthy();
    rerender(
      <UpdatesPanel
        enabled
        channel="prerelease"
        onChange={vi.fn()}
        onChannelChange={vi.fn()}
        updateState={checkState()}
        appUpdate={appUpdate({ state: "downloading", version: "99.0.0", downloaded: 30, total: 120 })}
      />,
    );
    expect((screen.getByRole("button", { name: "Restart to update" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText("Downloading 99.0.0… 25%")).toBeTruthy();
    rerender(
      <UpdatesPanel
        enabled
        channel="prerelease"
        onChange={vi.fn()}
        onChannelChange={vi.fn()}
        updateState={checkState()}
        appUpdate={appUpdate({ state: "ready", version: "99.0.0" })}
      />,
    );
    expect((screen.getByRole("button", { name: "Restart to update" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("shows the plain notice when background downloads are off, even with an update staged", () => {
    render(
      <VersionLine update={update} appUpdate={appUpdate({ state: "ready", version: "99.0.0" }, undefined, false)} />,
    );
    expect(screen.getByRole("button", { name: "99.0.0 available" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Restart to update/ })).toBeNull();
  });

  it("words every install phase", () => {
    expect(installLine({ state: "unavailable" })).toBe("");
    expect(installLine({ state: "idle" })).toContain("background");
    expect(installLine({ state: "ready", version: "99.0.0" })).toContain("99.0.0");
    expect(installLine({ state: "failed", version: "99.0.0", reason: "download" })).toContain("signature");
    expect(installLine({ state: "installing", version: "99.0.0" })).toBe("Installing 99.0.0…");
  });
});

describe("background download preference", () => {
  beforeEach(() => window.localStorage.clear());

  it("is on by default and remembers off", () => {
    expect(backgroundUpdatesEnabled()).toBe(true);
    setBackgroundUpdatesEnabled(false);
    expect(backgroundUpdatesEnabled()).toBe(false);
    setBackgroundUpdatesEnabled(true);
    expect(backgroundUpdatesEnabled()).toBe(true);
  });

  /** The shell as the hook sees it: prepare stages, cancel forgets. */
  function fakeShell() {
    const calls: string[] = [];
    let phase: Record<string, unknown> = { state: "idle" };
    installShell(async (command) => {
      calls.push(command);
      if (command === "update_prepare") phase = { state: "ready", version: "99.0.0" };
      if (command === "update_cancel") phase = { state: "idle" };
      return phase;
    });
    return calls;
  }

  /** Wired like App: one preference feeding the hook, the header and the panel. */
  function Harness({ check = checkState(), checks = true }: { check?: UpdateCheckState; checks?: boolean }) {
    const [background, setBackground] = useState(backgroundUpdatesEnabled);
    const state = useAppUpdate(updateTargetFor(check), checks && background);
    return (
      <>
        <VersionLine update={check.update} appUpdate={state} />
        <UpdatesPanel
          enabled={checks}
          channel="prerelease"
          onChange={vi.fn()}
          onChannelChange={vi.fn()}
          updateState={check}
          appUpdate={state}
          onBackgroundChange={(enabled) => {
            setBackgroundUpdatesEnabled(enabled);
            setBackground(enabled);
          }}
        />
      </>
    );
  }

  it("by default downloads in the background and offers the restart", async () => {
    const calls = fakeShell();
    render(<Harness />);
    await screen.findByRole("button", { name: "Restart to update to 99.0.0" });
    expect(calls).toContain("update_prepare");
    expect(calls).not.toContain("update_cancel");
    const toggle = screen.getByRole("checkbox", {
      name: "Download new versions in the background",
    }) as HTMLInputElement;
    expect(toggle.checked).toBe(true);
    expect((screen.getByRole("button", { name: "Restart to update" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("when off, never downloads and shows only the new-version notice", async () => {
    setBackgroundUpdatesEnabled(false);
    const calls = fakeShell();
    render(<Harness />);
    await waitFor(() => expect(calls).toContain("update_cancel"));
    expect(calls).not.toContain("update_prepare");
    expect(screen.getByRole("button", { name: "99.0.0 available" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Restart to update to 99.0.0" })).toBeNull();
    expect((screen.getByRole("button", { name: "Restart to update" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText(/Background downloads are off/)).toBeTruthy();
  });

  it("turning it off discards a staged update; turning it on stages again", async () => {
    const calls = fakeShell();
    render(<Harness />);
    await screen.findByRole("button", { name: "Restart to update to 99.0.0" });
    const toggle = () => screen.getByRole("checkbox", { name: "Download new versions in the background" });

    fireEvent.click(toggle());
    await screen.findByRole("button", { name: "99.0.0 available" });
    expect(calls.at(-1)).toBe("update_cancel");
    expect(backgroundUpdatesEnabled()).toBe(false);
    expect(screen.queryByRole("button", { name: /Restart to update to/ })).toBeNull();

    fireEvent.click(toggle());
    await screen.findByRole("button", { name: "Restart to update to 99.0.0" });
    expect(calls.at(-1)).toBe("update_prepare");
    expect(backgroundUpdatesEnabled()).toBe(true);
  });

  it("cannot be turned on for a copy that does not update in the app", async () => {
    installShell(async () => ({ state: "unsupported", reason: "notMsiInstall" }));
    render(<Harness />);
    await screen.findByText(/wasn't installed from the \.msi package/);
    const toggle = screen.getByRole("checkbox", {
      name: "Download new versions in the background",
    }) as HTMLInputElement;
    expect(toggle.disabled).toBe(true);
    expect(screen.getByRole("button", { name: "99.0.0 available" })).toBeTruthy();
  });

  it("hides the in-app controls outside the desktop app", () => {
    render(<Harness />);
    expect(screen.queryByRole("checkbox", { name: "Download new versions in the background" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Restart to update" })).toBeNull();
  });
});

describe("daily check and channel interplay", () => {
  beforeEach(() => window.localStorage.clear());

  function trackingShell() {
    const calls: string[] = [];
    let phase: Record<string, unknown> = { state: "idle" };
    installShell(async (command) => {
      calls.push(command);
      if (command === "update_prepare") phase = { state: "ready", version: "99.0.0" };
      if (command === "update_cancel") phase = { state: "idle" };
      return phase;
    });
    return calls;
  }

  function Wired({ check, checks }: { check: UpdateCheckState; checks: boolean }) {
    const state = useAppUpdate(updateTargetFor(check), checks && backgroundUpdatesEnabled());
    return <VersionLine update={check.update} appUpdate={state} />;
  }

  it("turning the daily check off stops downloads and forgets the staged update", async () => {
    const calls = trackingShell();
    const { rerender } = render(<Wired check={checkState()} checks />);
    await screen.findByRole("button", { name: "Restart to update to 99.0.0" });
    rerender(<Wired check={checkState({ status: "off", update: null })} checks={false} />);
    await waitFor(() => expect(calls.at(-1)).toBe("update_cancel"));
    expect(screen.queryByRole("button", { name: /Restart to update/ })).toBeNull();
  });

  it("switching to stable releases only discards a staged prerelease", async () => {
    const calls = trackingShell();
    const { rerender } = render(<Wired check={checkState()} checks />);
    await screen.findByRole("button", { name: "Restart to update to 99.0.0" });
    rerender(<Wired check={checkState({ status: "current", update: null })} checks />);
    await waitFor(() => expect(calls.at(-1)).toBe("update_cancel"));
    expect(screen.queryByRole("button", { name: /Restart to update/ })).toBeNull();
  });

  it("a startup before the first answer keeps the staged update", async () => {
    const calls = trackingShell();
    render(<Wired check={checkState({ status: "idle", update: null })} checks />);
    await waitFor(() => expect(calls).toContain("update_status"));
    expect(calls).not.toContain("update_cancel");
  });
});
