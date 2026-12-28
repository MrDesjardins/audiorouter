/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import {
  AudioRouterRpcError,
  type EventsSubscribeResult,
  type RecordingRow,
  type Session,
  type SetupCheckResult,
  type StateEvent,
} from "@audiorouter/contracts";
import { App } from "./App";
import { createDisconnectedBackend } from "./backend";
import { rememberDeviceNames } from "./endpointBinding";
import { demoSession } from "./fixtures";

/** An error the backend answered with, as opposed to no answer at all. */
const answered = (message: string) => new AudioRouterRpcError({ code: -32000, message });

beforeAll(() => {
  Object.defineProperty(window, "DOMMatrixReadOnly", {
    configurable: true,
    value: class {
      m22 = 1;
    },
  });
  Object.defineProperty(globalThis, "ResizeObserver", {
    configurable: true,
    value: class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  });
});
afterEach(() => {
  cleanup();
  window.localStorage.clear();
});

const later = <T,>(value: () => T, ms = 4) => new Promise<T>((resolve) => setTimeout(() => resolve(value()), ms));

/**
 * A backend like the real one: the shell's default session is
 * `desktop-session`, the database remembers another active session, every
 * `sessions.active.set` emits `session.selectionChanged`, and calls take a
 * few milliseconds.
 */
async function backendWithSavedActiveSession() {
  const disconnected = createDisconnectedBackend();
  const initial = await disconnected.snapshot();
  const sessions: Record<string, Session> = {
    "desktop-session": { ...structuredClone(demoSession), id: "desktop-session", name: "Desktop session" },
    "main-session": { ...structuredClone(demoSession), id: "main-session", name: "Main session", revision: 50 },
  };
  let active = "main-session";
  let sequence = 10;
  const events: StateEvent[] = [];
  const backend = {
    ...disconnected,
    connected: true,
    snapshot: vi.fn((sessionId = "desktop-session") =>
      later(() =>
        structuredClone({
          ...initial,
          status: { ...initial.status, eventCursor: { backendEpoch: 1, latestSequence: sequence } },
          session: sessions[sessionId] ?? sessions["desktop-session"],
        }),
      ),
    ),
    listSessions: vi.fn(() => later(() => Object.values(sessions).map((session) => structuredClone(session)))),
    getActiveSession: vi.fn(() => later(() => ({ sessionId: active }))),
    setActiveSession: vi.fn((sessionId: string) =>
      later(() => {
        active = sessionId;
        sequence += 1;
        events.push({
          sequence,
          backendEpoch: 1,
          resourceRevision: 0,
          operationId: null,
          category: "session.selectionChanged",
          sessionId,
        });
        return { sessionId };
      }),
    ),
    subscribe: vi.fn((afterSequence = 0): Promise<EventsSubscribeResult> =>
      later(() => ({
        backendEpoch: 1,
        events: events.filter((event) => event.sequence > afterSequence),
        nextSequence: sequence,
      })),
    ),
  };
  return { backend, active: () => active, sessions };
}

describe("startup session selection", () => {
  it("does not enumerate inactive devices when setup has no missing-device findings", async () => {
    const { backend } = await backendWithSavedActiveSession();
    backend.listDevices = vi.fn(async () => []);
    backend.checkSetup = vi.fn(async () => ({
      sessionsChecked: 2,
      devicesChecked: 0,
      truncated: 0,
      notChecked: [],
      findings: [],
    }));
    const view = render(<App backend={backend} />);
    await waitFor(() => expect(backend.checkSetup).toHaveBeenCalled());
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 50));
    });
    view.rerender(<App backend={backend} />);
    await act(async () => {
      await Promise.resolve();
    });
    expect(vi.mocked(backend.listDevices).mock.calls.filter(([includeInactive]) => includeInactive)).toHaveLength(0);
  });

  it("rebinds all four matching inputs across ten stopped saved sessions without starting audio", async () => {
    const { backend, sessions } = await backendWithSavedActiveSession();
    const affectedSessionIds = ["main-session", "missing-voice-2", "missing-voice-3", "missing-voice-4"];
    for (const id of [
      ...affectedSessionIds.slice(1),
      "saved-5",
      "saved-6",
      "saved-7",
      "saved-8",
      "saved-9",
      "saved-10",
    ]) {
      sessions[id] = { ...structuredClone(sessions["main-session"]), id, name: id, revision: 50 };
    }
    for (const id of affectedSessionIds) {
      const input = sessions[id].nodes.find((node) => node.kind === "physicalInput")!;
      input.parameters = { endpointId: "old-mic-id" };
    }
    const oldDevice = {
      id: "old-mic-id",
      name: "Studio Microphone",
      direction: "capture" as const,
      state: "active" as const,
      defaultRoles: [],
      format: {
        sampleRateHz: 48000,
        channels: 1,
        bitsPerSample: 32,
        formatTag: 3,
        isFloat32: true,
        bytesPerFrame: 4,
      },
      periods: { default100ns: 100000, minimum100ns: 30000 },
    };
    rememberDeviceNames([oldDevice]);
    const planned = new Map<string, Session>();
    const candidate = vi.fn(async (session: Session) => session);
    backend.planGraph = vi.fn(async (session: Session) => {
      await candidate(session);
      const planId = `name-rebind-${session.id}`;
      planned.set(planId, session);
      return {
        planId,
        baseRevision: session.revision,
        expiresInMs: 300_000,
        diff: [],
        affectedDestinations: [],
        warnings: [],
        requiredScopes: [],
      };
    });
    const commit = vi.fn(async (planId: string) => {
      const session = planned.get(planId)!;
      sessions[session.id] = { ...session, revision: session.revision + 1 };
      return { sessionId: session.id, revision: session.revision + 1 };
    });
    backend.commitGraph = commit;
    backend.listDevices = vi.fn(async () => [{ ...oldDevice, id: "new-mic-id", name: "studio microphone" }]);
    const startSession = vi.spyOn(backend, "startSession");
    const stopSession = vi.spyOn(backend, "stopSession");
    backend.checkSetup = vi.fn<() => Promise<SetupCheckResult>>(async () => ({
      sessionsChecked: Object.keys(sessions).length,
      devicesChecked: 1,
      truncated: 0,
      notChecked: [],
      findings: affectedSessionIds.map((sessionId) => ({
        code: "deviceMissing" as const,
        severity: "problem" as const,
        sessionId,
        sessionName: sessions[sessionId].name,
        nodeId: sessions[sessionId].nodes[0].id,
        nodeName: sessions[sessionId].nodes[0].name,
        deviceId: "old-mic-id",
        suggestedEndpointId: "new-mic-id",
        suggestedEndpointName: "studio microphone",
        message: "The selected device is not active.",
        fix: "Use the suggested input.",
      })),
    }));
    render(<App backend={backend} />);
    await waitFor(() => expect(commit).toHaveBeenCalledTimes(4), { timeout: 30_000 });
    expect(candidate).toHaveBeenCalledTimes(4);
    for (const id of affectedSessionIds) {
      expect(sessions[id].nodes.find((node) => node.kind === "physicalInput")?.parameters.endpointId).toBe(
        "new-mic-id",
      );
    }
    expect(startSession).not.toHaveBeenCalled();
    expect(stopSession).not.toHaveBeenCalled();
    expect(screen.getByText(/route remains stopped/i)).toBeTruthy();
  }, 15_000);

  it("opens a setup finding by node ID and focuses Properties without stopping audio", async () => {
    const { backend } = await backendWithSavedActiveSession();
    backend.listDevices = vi.fn(async () => [
      {
        id: "test-microphone",
        name: "Test microphone",
        direction: "capture" as const,
        state: "active" as const,
        defaultRoles: [],
        format: {
          sampleRateHz: 48000,
          channels: 1,
          bitsPerSample: 32,
          formatTag: 3,
          isFloat32: true,
          bytesPerFrame: 4,
        },
        periods: { default100ns: 100000, minimum100ns: 30000 },
      },
    ]);
    const stopSession = vi.fn(backend.stopSession);
    const node = demoSession.nodes[0];
    render(
      <App
        backend={{
          ...backend,
          stopSession,
          checkSetup: async () => ({
            sessionsChecked: 2,
            devicesChecked: 1,
            truncated: 0,
            notChecked: [],
            findings: [
              {
                code: "deviceMissing",
                severity: "problem",
                sessionId: "main-session",
                sessionName: "Stale name",
                nodeId: node.id,
                nodeName: "Stale tool name",
                message: "Missing test device",
                fix: "Inspect the tool",
              },
            ],
          }),
        }}
      />,
    );
    await waitFor(() => expect(backend.snapshot.mock.calls.some(([id]) => id === "main-session")).toBe(true));
    fireEvent.click(screen.getByRole("tab", { name: /Status/ }));
    // The Status tab loads its panel lazily; a cold import on a busy runner can
    // take longer than the 1 s default.
    fireEvent.click(await screen.findByRole("button", { name: "Open affected tool" }, { timeout: 15000 }));
    await waitFor(() =>
      expect(screen.getByRole("tab", { name: /Properties/ }).getAttribute("aria-selected")).toBe("true"),
    );
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("Input device endpoint")));
    expect(document.querySelector(".node-binding-editor.is-focus-target")).toBeTruthy();
    expect(stopSession).not.toHaveBeenCalled();
    expect(screen.getByText(/Opened the affected tool/)).toBeTruthy();
  }, 15_000);

  it("focuses the input binding panel without opening the select when audio is running", async () => {
    const { backend } = await backendWithSavedActiveSession();
    const snapshot = backend.snapshot;
    backend.snapshot = vi.fn(async (id?: string) => {
      const value = await snapshot(id);
      return { ...value, status: { ...value.status, activeSessionIds: ["main-session"] } };
    });
    const mic = demoSession.nodes[0];
    render(
      <App
        backend={{
          ...backend,
          checkSetup: async () => ({
            sessionsChecked: 2,
            devicesChecked: 1,
            truncated: 0,
            notChecked: [],
            findings: [
              {
                code: "deviceMissing",
                severity: "problem",
                sessionId: "main-session",
                sessionName: "Main session",
                nodeId: mic.id,
                nodeName: mic.name,
                deviceId: "old-mic",
                message: "The selected input is missing.",
                fix: "Stop audio and review the input.",
              },
            ],
          }),
        }}
      />,
    );
    fireEvent.click(await screen.findByRole("tab", { name: /Status/ }, { timeout: 15000 }));
    fireEvent.click(await screen.findByRole("button", { name: "Open affected tool" }, { timeout: 15000 }));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("Input device binding")));
    expect((screen.getByLabelText("Input device endpoint") as HTMLSelectElement).disabled).toBe(true);
    expect(screen.getByText(/Stop audio before changing its input device/)).toBeTruthy();
  }, 15_000);
  it("opens the saved active session and does not flip between sessions", async () => {
    // A fresh WebView profile (first launch, or cleared data): nothing remembered.
    const { backend, active } = await backendWithSavedActiveSession();
    await act(async () => {
      render(<App backend={backend} />);
    });
    // Let several event polls (1 s apart) run.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 3500));
    });
    await waitFor(() => expect(active()).toBe("main-session"));
    // Startup must not overwrite the saved active session with the shell's default.
    expect(backend.setActiveSession.mock.calls.map(([id]) => id)).not.toContain("desktop-session");
    // No back-and-forth: once the main session is loaded, the default is never requested again.
    const loaded = backend.snapshot.mock.calls.map(([id]) => id ?? "desktop-session");
    const firstMain = loaded.indexOf("main-session");
    expect(firstMain).toBeGreaterThanOrEqual(0);
    expect(loaded.slice(firstMain)).not.toContain("desktop-session");
    expect(backend.setActiveSession.mock.calls.length).toBeLessThanOrEqual(1);
  }, 10_000);

  it("opens the active route when the remembered one no longer exists", async () => {
    window.localStorage.setItem("audiorouter.ui.last-session", "removed-session");
    const { backend, active } = await backendWithSavedActiveSession();
    const answer = backend.snapshot.getMockImplementation()!;
    backend.snapshot.mockImplementation((sessionId = "desktop-session") =>
      sessionId === "removed-session" ? Promise.reject(answered("session not found")) : answer(sessionId),
    );
    render(<App backend={backend} />);
    expect(
      await screen.findByText(/no longer saved, so AudioRouter opened Main session/, {}, { timeout: 15000 }),
    ).toBeTruthy();
    expect(screen.queryByText(/Unable to load your saved session/)).toBeNull();
    expect(active()).toBe("main-session");
    await waitFor(() => expect(window.localStorage.getItem("audiorouter.ui.last-session")).toBe("main-session"));
  }, 10_000);

  it("keeps offering Reconnect when the remembered route still exists but will not load", async () => {
    window.localStorage.setItem("audiorouter.ui.last-session", "desktop-session");
    const { backend } = await backendWithSavedActiveSession();
    backend.snapshot.mockImplementation(() => Promise.reject(answered("backend busy")));
    render(<App backend={backend} />);
    expect(await screen.findByText(/Unable to load your saved session/, {}, { timeout: 15000 })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Reconnect" })).toBeTruthy();
    expect(window.localStorage.getItem("audiorouter.ui.last-session")).toBe("desktop-session");
  }, 10_000);

  it("keeps a remembered session and makes it active once", async () => {
    window.localStorage.setItem("audiorouter.ui.last-session", "desktop-session");
    const { backend, active } = await backendWithSavedActiveSession();
    await act(async () => {
      render(<App backend={backend} />);
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 3500));
    });
    await waitFor(() => expect(active()).toBe("desktop-session"));
    expect(backend.setActiveSession.mock.calls.map(([id]) => id)).toEqual(["desktop-session"]);
  }, 10_000);
});

describe("session switch interruption consent", () => {
  it("keeps an unsaved draft when the session picker requests another session", async () => {
    const { backend } = await backendWithSavedActiveSession();
    const snapshot = backend.snapshot;
    backend.snapshot = vi.fn(async (id?: string) => {
      const value = await snapshot(id);
      return { ...value, status: { ...value.status, activeSessionIds: ["main-session"] } };
    });
    const stop = vi.fn(backend.stopSession);
    backend.stopSession = stop;
    render(<App backend={backend} />);
    fireEvent.click(await screen.findByRole("tab", { name: "Session" }));
    await waitFor(() =>
      expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("main-session"),
    );
    const panel = within(document.querySelector<HTMLElement>(".right-workbench")!);
    fireEvent.click(panel.getByRole("button", { name: "Rename" }));
    fireEvent.change(panel.getByLabelText("Session name"), { target: { value: "Unsaved voice setup" } });
    fireEvent.change(screen.getByLabelText("Choose session"), { target: { value: "desktop-session" } });
    await screen.findByText(/Save or discard your edits in Session before switching sessions/);
    expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("main-session");
    fireEvent.click(panel.getByRole("button", { name: "Rename" }));
    expect((panel.getByLabelText("Session name") as HTMLInputElement).value).toBe("Unsaved voice setup");
    expect(backend.setActiveSession).not.toHaveBeenCalled();
    expect(stop).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("keeps an unsaved draft when another client selects a different session", async () => {
    const { backend } = await backendWithSavedActiveSession();
    render(<App backend={backend} />);
    fireEvent.click(await screen.findByRole("tab", { name: "Session" }));
    await waitFor(() =>
      expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("main-session"),
    );
    const panel = within(document.querySelector<HTMLElement>(".right-workbench")!);
    fireEvent.click(panel.getByRole("button", { name: "Rename" }));
    fireEvent.change(panel.getByLabelText("Session name"), { target: { value: "Unsaved voice setup" } });
    await backend.setActiveSession("desktop-session");
    await screen.findByText(/Another app selected a different session.*edits are kept/, {}, { timeout: 4000 });
    expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("main-session");
    expect((panel.getByLabelText("Session name") as HTMLInputElement).value).toBe("Unsaved voice setup");
  });

  it("keeps a cross-session setup finding behind interruption consent", async () => {
    const { backend } = await backendWithSavedActiveSession();
    const snapshot = backend.snapshot;
    backend.snapshot = vi.fn(async (id?: string) => {
      const value = await snapshot(id);
      return { ...value, status: { ...value.status, activeSessionIds: ["main-session"] } };
    });
    const stop = vi.fn(backend.stopSession);
    render(
      <App
        backend={{
          ...backend,
          stopSession: stop,
          checkSetup: async () => ({
            sessionsChecked: 2,
            devicesChecked: 1,
            truncated: 0,
            notChecked: [],
            findings: [
              {
                code: "deviceMissing",
                severity: "problem",
                sessionId: "desktop-session",
                sessionName: "Desktop session",
                nodeId: demoSession.nodes[1].id,
                nodeName: "Affected tool",
                message: "Missing device",
                fix: "Inspect the tool",
              },
            ],
          }),
        }}
      />,
    );
    fireEvent.click(await screen.findByRole("tab", { name: "Session" }));
    await waitFor(() =>
      expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("main-session"),
    );
    fireEvent.click(screen.getByRole("tab", { name: /Status/ }));
    // The Status tab loads its panel lazily; a cold import on a busy runner can
    // take longer than the 1 s default.
    fireEvent.click(await screen.findByRole("button", { name: "Open affected tool" }, { timeout: 15000 }));
    await screen.findByRole("dialog", { name: "Stop audio and switch session?" });
    expect(stop).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(stop).not.toHaveBeenCalled();
    expect(screen.getByRole("tab", { name: /Status/ }).getAttribute("aria-selected")).toBe("true");
  }, 15_000);

  async function fixture() {
    const { backend } = await backendWithSavedActiveSession();
    let running = ["main-session", "desktop-session"];
    const snapshot = backend.snapshot;
    backend.snapshot = vi.fn(async (id?: string) => {
      const value = await snapshot(id);
      return { ...value, status: { ...value.status, activeSessionIds: [...running] } };
    });
    const stop = vi.fn(async (id: string) => {
      running = running.filter((value) => value !== id);
      return { sessionId: id, state: "stopped" as const, runtime: "fake" as const, recorders: [] };
    });
    backend.stopSession = stop;
    render(<App backend={backend} />);
    fireEvent.click(await screen.findByRole("tab", { name: "Session" }));
    await waitFor(() =>
      expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("main-session"),
    );
    fireEvent.change(screen.getByLabelText("Choose session"), { target: { value: "desktop-session" } });
    await screen.findByRole("dialog", { name: "Stop audio and switch session?" });
    return {
      backend,
      stop,
      setRunning: (ids: string[]) => {
        running = ids;
      },
    };
  }

  it("lists both affected sessions and recording effects; Cancel makes zero stop calls", async () => {
    const { stop } = await fixture();
    const dialog = screen.getByRole("dialog");
    expect(dialog.textContent).toContain("Main session");
    expect(dialog.textContent).toContain("Desktop session");
    expect(dialog.textContent).toContain("recordings will stop and finalize");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" }));
    fireEvent.keyDown(document.activeElement!, { key: "Tab" });
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Stop and switch" }));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(stop).not.toHaveBeenCalled();
    expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("main-session");
  });

  it("retains the stop-all policy on confirmation", async () => {
    const { stop } = await fixture();
    fireEvent.click(screen.getByRole("button", { name: "Stop and switch" }));
    await waitFor(() => expect(stop).toHaveBeenCalledTimes(2));
    expect(stop.mock.calls.map(([id]) => id)).toEqual(["main-session", "desktop-session"]);
    await waitFor(() =>
      expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("desktop-session"),
    );
  });

  it("asks again when the running set changes before confirmation", async () => {
    const { stop, setRunning } = await fixture();
    setRunning(["newly-running"]);
    fireEvent.click(screen.getByRole("button", { name: "Stop and switch" }));
    await waitFor(() => expect(screen.getByRole("dialog").textContent).toContain("newly-running"));
    expect(stop).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  });

  it("reports completed stops without switching or restarting after a partial failure", async () => {
    const { stop } = await fixture();
    stop.mockResolvedValueOnce({ sessionId: "main-session", state: "stopped", runtime: "fake", recorders: [] });
    stop.mockRejectedValueOnce(new Error("Recorder finalization failed"));
    fireEvent.click(screen.getByRole("button", { name: "Stop and switch" }));
    await screen.findByText(/Session was not switched\. Other sessions or recordings may have changed/);
    expect(stop).toHaveBeenCalledTimes(2);
    expect(screen.getByText(/Stop completed for: Main session\./)).toBeTruthy();
    expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("main-session");
  });

  it("does not stop from stale state when the confirmation refresh fails", async () => {
    const { backend, stop } = await fixture();
    backend.snapshot.mockRejectedValueOnce(new Error("Backend disconnected"));
    fireEvent.click(screen.getByRole("button", { name: "Stop and switch" }));
    await screen.findByText(/Session was not switched\. Other sessions or recordings may have changed/);
    expect(stop).not.toHaveBeenCalled();
    expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("main-session");
  });

  it("keeps one switch exclusive through stopped-adapter cleanup", async () => {
    const { backend } = await backendWithSavedActiveSession();
    let releaseCleanup: (() => void) | undefined;
    const originalDiagnostics = backend.refreshDiagnostics.bind(backend);
    backend.refreshDiagnostics = vi.fn(
      () =>
        new Promise<Awaited<ReturnType<typeof originalDiagnostics>>>((resolve) => {
          releaseCleanup = () => resolve(originalDiagnostics());
        }),
    );
    const start = vi.spyOn(backend, "startSession");
    render(<App backend={backend} />);

    fireEvent.click(await screen.findByRole("tab", { name: "Session" }));
    await waitFor(() =>
      expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("main-session"),
    );
    fireEvent.change(screen.getByLabelText("Choose session"), { target: { value: "desktop-session" } });
    await waitFor(() => expect(backend.refreshDiagnostics).toHaveBeenCalled());

    const topbar = within(document.querySelector<HTMLElement>(".topbar")!);
    expect((topbar.getByRole("button", { name: "Play" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Choose session"), { target: { value: "desktop-session" } });
    expect(screen.getByText(/Wait for the current audio action to finish/)).toBeTruthy();

    await act(async () => {
      releaseCleanup?.();
      await Promise.resolve();
    });
    await waitFor(() =>
      expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("desktop-session"),
    );
    expect(start).not.toHaveBeenCalled();
  });
});

describe("unsaved edits kept across a restart", () => {
  afterEach(() => {
    delete window.__TAURI_INTERNALS__;
  });

  it("restores them on the real route, and Undo returns to the saved route", async () => {
    const { backend } = await backendWithSavedActiveSession();
    backend.subscribe = vi.fn(async () => ({ backendEpoch: 1, events: [], nextSequence: 0 }));
    const saved = await backend.snapshot("main-session");
    const invoke = vi.fn(async (command: string) =>
      command === "get_ui_draft"
        ? {
            version: 1,
            sessionId: "main-session",
            baseRevision: saved.session.revision,
            draft: { ...saved.session, name: "Edited offline" },
          }
        : null,
    );
    window.__TAURI_INTERNALS__ = { invoke } as unknown as typeof window.__TAURI_INTERNALS__;
    render(<App backend={backend} />);

    expect(await screen.findByRole("heading", { name: "Edited offline" }, { timeout: 15000 })).toBeTruthy();
    expect(screen.getByText(/Your unsaved edits from last time are back/)).toBeTruthy();

    const topbar = within(document.querySelector<HTMLElement>(".topbar")!);
    fireEvent.click(topbar.getByRole("button", { name: "Undo" }));
    expect(await screen.findByRole("heading", { name: "Main session" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: demoSession.name })).toBeNull();
  }, 60_000);

  it("an older recovery copy can only be applied or forgotten on its route", async () => {
    const { backend } = await backendWithSavedActiveSession();
    backend.subscribe = vi.fn(async () => ({ backendEpoch: 1, events: [], nextSequence: 0 }));
    const saved = await backend.snapshot("main-session");
    const invoke = vi.fn(async (command: string, _args?: { draft: unknown }) =>
      command === "get_ui_draft"
        ? {
            version: 1,
            sessionId: "main-session",
            baseRevision: saved.session.revision - 1,
            draft: { ...saved.session, name: "Edited offline", revision: saved.session.revision - 1 },
          }
        : null,
    );
    window.__TAURI_INTERNALS__ = { invoke } as unknown as typeof window.__TAURI_INTERNALS__;
    render(<App backend={backend} />);

    expect(await screen.findByRole("button", { name: "Use my edits" }, { timeout: 15000 })).toBeTruthy();
    fireEvent.click(await screen.findByRole("tab", { name: "Session" }));
    fireEvent.change(screen.getByLabelText("Choose session"), { target: { value: "desktop-session" } });
    // The picker reflects the selection before the editor adopts its draft.
    // Switching again in that gap hits the unsaved-edits guard. Wait for the
    // same visible route change a user would see, not just the select value.
    await screen.findByRole("heading", { name: "Desktop session" }, { timeout: 15000 });
    await waitFor(
      () => expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("desktop-session"),
      { timeout: 15000 },
    );
    expect(screen.queryByRole("button", { name: "Use my edits" })).toBeNull();
    expect(
      invoke.mock.calls.filter(([command, args]) => command === "set_ui_draft" && args?.draft === null),
    ).toHaveLength(0);

    fireEvent.change(screen.getByLabelText("Choose session"), { target: { value: "main-session" } });
    await screen.findByRole("heading", { name: "Main session" }, { timeout: 15000 });
    await waitFor(
      () => expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("main-session"),
      { timeout: 15000 },
    );
    fireEvent.click(await screen.findByRole("button", { name: "Use my edits" }, { timeout: 15000 }));
    expect(await screen.findByRole("heading", { name: "Edited offline" })).toBeTruthy();
  }, 60_000);

  it("late recording inventory cannot replace the selected route's library", async () => {
    const recording = (id: string, sessionId: string, title: string): RecordingRow => ({
      id,
      sessionId,
      recorderId: "recorder",
      path: `C:/${id}.wav`,
      format: "wav",
      channels: 2,
      sampleRate: 48000,
      frames: 48000,
      fileBytes: 1000,
      startTime: "2026-12-05T00:00:00Z",
      state: "completed",
      missing: false,
      title,
      artist: null,
      comment: null,
      dither: false,
      conversion: "none",
    });
    const { backend } = await backendWithSavedActiveSession();
    const pending = new Map<string, Array<(rows: RecordingRow[]) => void>>();
    backend.listRecordings = vi.fn(
      (sessionId: string) =>
        new Promise<RecordingRow[]>((resolve) => {
          const list = pending.get(sessionId) ?? [];
          list.push(resolve);
          pending.set(sessionId, list);
        }),
    );
    render(<App backend={backend} />);
    fireEvent.click(await screen.findByRole("tab", { name: "Session" }));
    await waitFor(() =>
      expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("main-session"),
    );
    fireEvent.change(screen.getByLabelText("Choose session"), { target: { value: "desktop-session" } });
    await waitFor(() =>
      expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe("desktop-session"),
    );
    await waitFor(() => expect(pending.get("main-session")?.length ?? 0).toBeGreaterThan(0));
    await waitFor(() => expect(pending.get("desktop-session")?.length ?? 0).toBeGreaterThan(0));
    await act(async () => {
      for (const resolve of pending.get("desktop-session") ?? [])
        resolve([recording("b-row", "desktop-session", "B current take")]);
      await Promise.resolve();
    });
    fireEvent.click(await screen.findByRole("tab", { name: "Recording" }));
    expect(await screen.findByRole("article", { name: "B current take" })).toBeTruthy();

    await act(async () => {
      for (const resolve of pending.get("main-session") ?? [])
        resolve([recording("a-row", "main-session", "A late take")]);
      await Promise.resolve();
    });
    expect(screen.queryByRole("article", { name: "A late take" })).toBeNull();
    expect(screen.getByRole("article", { name: "B current take" })).toBeTruthy();
  }, 60_000);
});
