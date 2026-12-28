/** @vitest-environment jsdom */
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  ApplicationInfo,
  DiagnosticsSnapshot,
  NativeEndpointPumpResult,
  Node,
  ObsStatus,
  Session,
  VirtualCableStatus,
} from "@audiorouter/contracts";
import { createDisconnectedBackend, SnapshotCache, type UiBackend } from "./backend";
import { EDITOR_HIDDEN_EVENT } from "./editorVisibility";
import { demoSession } from "./fixtures";
import { createTelemetryStore } from "./liveTelemetry";
import { useApplicationUsage } from "./useApplicationUsage";
import { useAudioFileStatus } from "./useAudioFileStatus";
import { useDiagnosticsRefresh } from "./useDiagnosticsRefresh";
import { useNativeCounters } from "./useNativeCounters";
import { useObsStatus } from "./useObsStatus";
import { useTimeShiftStatusPolling } from "./useTimeShiftStatusPolling";
import { useVirtualCableStatusPolling } from "./useVirtualCableStatusPolling";
import { useWorkbenchStatus } from "./useWorkbenchStatus";
import { useWorkspaceEvents } from "./useWorkspaceEvents";
import { useSoundboardController } from "./soundboardLive";
import { getVirtualCableStatus, setVirtualCableStatus } from "./virtualCableStatus";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
  delete window.__audiorouterEditorHidden;
  delete (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  setVirtualCableStatus(null);
});

function nativeVisibility(hidden: boolean) {
  window.__audiorouterEditorHidden = hidden;
  return act(async () => {
    window.dispatchEvent(new CustomEvent(EDITOR_HIDDEN_EVENT, { detail: hidden }));
  });
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

const node = (id: string, kind: Node["kind"]): Node => ({
  id,
  name: id,
  kind,
  typeVersion: 1,
  enabled: true,
  bypass: false,
  parameters: {},
  ports: [{ name: "out", direction: "output", channels: 2 }],
});

const obsStatus: ObsStatus = {
  installed: true,
  connection: "connected",
  source: "live",
  sceneCollection: "Streaming",
  inputs: [],
  passwordSource: null,
  lastChange: { state: "none", changed: 0, restorable: false, error: null },
};

const cableStatus: VirtualCableStatus = {
  state: "installed",
  driverVersion: "0.1.4.0",
  protocol: "1.1",
  defaultPeriodFrames: 480,
  cableCount: 1,
  maxCables: 8,
  cables: [
    {
      busId: "cable-a",
      name: "Cable A",
      renderEndpointId: "{render}",
      captureEndpointId: "{capture}",
      present: true,
    },
  ],
};

const application = { processId: 7, executable: "Discord.exe" } as ApplicationInfo;

describe("visibility-aware polling", () => {
  it("suspends the 20 Hz diagnostics refresh and refreshes immediately on restore", async () => {
    vi.useFakeTimers();
    const diagnostics = await createDisconnectedBackend().refreshDiagnostics();
    const refreshDiagnostics = vi.fn(async () => diagnostics);
    const backend = { connected: true, refreshDiagnostics } as unknown as UiBackend;
    const telemetryStore = createTelemetryStore();
    const diagnosticsRef = { current: diagnostics };
    const recordUiDiagnostic = vi.fn();
    const setSnapshotState = vi.fn();
    const hook = renderHook(() =>
      useDiagnosticsRefresh({
        backend,
        sessionRunning: true,
        telemetryStore,
        diagnosticsRef,
        setSnapshotState,
        recordUiDiagnostic,
      }),
    );
    await act(async () => {});
    expect(refreshDiagnostics).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    expect(refreshDiagnostics.mock.calls.length).toBeGreaterThanOrEqual(3);

    await nativeVisibility(true);
    const hiddenCalls = refreshDiagnostics.mock.calls.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(refreshDiagnostics).toHaveBeenCalledTimes(hiddenCalls);

    await nativeVisibility(false);
    expect(refreshDiagnostics.mock.calls.length).toBe(hiddenCalls + 1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    expect(refreshDiagnostics.mock.calls.length).toBe(hiddenCalls + 2);

    hook.unmount();
    const afterUnmount = refreshDiagnostics.mock.calls.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    await nativeVisibility(true);
    await nativeVisibility(false);
    expect(refreshDiagnostics).toHaveBeenCalledTimes(afterUnmount);
  });

  it("polls at the refresh period it is given, so a large route reads less often (#260)", async () => {
    vi.useFakeTimers();
    const diagnostics = {} as DiagnosticsSnapshot;
    const refreshDiagnostics = vi.fn().mockResolvedValue(diagnostics);
    const backend = { ...createDisconnectedBackend(), connected: true, refreshDiagnostics } as UiBackend;
    const render = (intervalMs: number) =>
      renderHook(
        ({ intervalMs }) =>
          useDiagnosticsRefresh({
            backend,
            sessionRunning: true,
            telemetryStore: createTelemetryStore(),
            diagnosticsRef: { current: diagnostics },
            setSnapshotState: vi.fn(),
            recordUiDiagnostic: vi.fn(),
            intervalMs,
          }),
        { initialProps: { intervalMs } },
      );
    const fast = render(50);
    await act(async () => {});
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    const fastReads = refreshDiagnostics.mock.calls.length;
    fast.unmount();
    refreshDiagnostics.mockClear();
    const large = render(100);
    await act(async () => {});
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    // About 20 reads a second at 50 ms and 10 at 100 ms.
    expect(fastReads).toBeGreaterThanOrEqual(18);
    expect(refreshDiagnostics.mock.calls.length).toBeGreaterThanOrEqual(9);
    expect(refreshDiagnostics.mock.calls.length).toBeLessThanOrEqual(12);
    expect(refreshDiagnostics.mock.calls.length).toBeLessThan(fastReads * 0.65);
    large.unmount();
  });

  it("discards a diagnostics response that lands after the editor hides", async () => {
    vi.useFakeTimers();
    const diagnostics = await createDisconnectedBackend().refreshDiagnostics();
    const updated = { ...diagnostics, build: "restored" };
    const pending = deferred<DiagnosticsSnapshot>();
    const refreshDiagnostics = vi
      .fn<() => Promise<DiagnosticsSnapshot>>()
      .mockReturnValueOnce(pending.promise)
      .mockResolvedValue(updated);
    const backend = { connected: true, refreshDiagnostics } as unknown as UiBackend;
    const telemetryStore = createTelemetryStore();
    const diagnosticsRef = { current: diagnostics };
    const setSnapshotState = vi.fn();
    renderHook(() =>
      useDiagnosticsRefresh({
        backend,
        sessionRunning: true,
        telemetryStore,
        diagnosticsRef,
        setSnapshotState,
        recordUiDiagnostic: vi.fn(),
      }),
    );
    await act(async () => {});
    expect(refreshDiagnostics).toHaveBeenCalledTimes(1);
    await nativeVisibility(true);
    await act(async () => {
      pending.resolve(diagnostics);
    });
    expect(setSnapshotState).not.toHaveBeenCalled();
    await nativeVisibility(false);
    expect(refreshDiagnostics).toHaveBeenCalledTimes(2);
    await act(async () => {});
    expect(setSnapshotState).toHaveBeenCalled();
  });

  it("pauses Soundboard polling while hidden and still sends a user trigger", async () => {
    vi.useFakeTimers();
    const status = vi.fn(async () => ({ slots: [], ignoredTriggers: 0 }));
    const trigger = vi.fn(async () => ({ accepted: true }));
    const backend = {
      connected: true,
      soundboardStatus: status,
      soundboardTrigger: trigger,
    } as unknown as UiBackend;
    const session: Session = { ...demoSession, nodes: [node("board", "soundboard")] };
    const hook = renderHook(() =>
      useSoundboardController({
        backend,
        session,
        sessionRunning: true,
        startSession: async () => true,
        report: vi.fn(),
      }),
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    expect(status).toHaveBeenCalledTimes(1);

    await nativeVisibility(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(status).toHaveBeenCalledTimes(1);

    await act(async () => {
      hook.result.current.trigger("board", 1, "press");
    });
    expect(trigger).toHaveBeenCalledWith(session.id, "board", 1, "press");

    await nativeVisibility(false);
    expect(status).toHaveBeenCalledTimes(2);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    expect(status).toHaveBeenCalledTimes(3);
    hook.unmount();
  });

  it("pauses audio source status polling while hidden and refreshes on restore", async () => {
    vi.useFakeTimers();
    const transportAudioSource = vi.fn(async () => ({ state: "playing" }));
    const backend = { connected: true, transportAudioSource } as unknown as UiBackend;
    const session: Session = { ...demoSession, nodes: [node("a0", "audioFile")] };
    const states = {} as Record<string, "playing" | "paused" | "stopped">;
    const setStates = vi.fn();
    const hook = renderHook(() => {
      useAudioFileStatus({
        backend,
        draft: session,
        session,
        sessionRunning: true,
        audioSourceStates: states,
        setAudioSourceStates: setStates,
        recordUiDiagnostic: vi.fn(),
      });
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(750);
    });
    expect(transportAudioSource).toHaveBeenCalledTimes(1);

    await nativeVisibility(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3_000);
    });
    expect(transportAudioSource).toHaveBeenCalledTimes(1);

    await nativeVisibility(false);
    expect(transportAudioSource).toHaveBeenCalledTimes(2);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(750);
    });
    expect(transportAudioSource).toHaveBeenCalledTimes(3);
    hook.unmount();
  });

  it("pauses native counter reads while hidden and refreshes on restore", async () => {
    vi.useFakeTimers();
    const stats = {} as NativeEndpointPumpResult;
    const pumpNativeEndpoint = vi.fn(async () => stats);
    const backend = { connected: true, pumpNativeEndpoint } as unknown as UiBackend;
    const snapshot = { status: { activeSessionIds: [demoSession.id] } } as never;
    const hook = renderHook(() =>
      useNativeCounters({
        backend,
        nativeGenerations: { [demoSession.id]: { generation: 1, kind: "endpoint" } },
        snapshot,
        session: demoSession,
        setNativePumpStats: vi.fn(),
        recordUiDiagnostic: vi.fn(),
      }),
    );
    await act(async () => {});
    expect(pumpNativeEndpoint).toHaveBeenCalledTimes(1);

    await nativeVisibility(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    expect(pumpNativeEndpoint).toHaveBeenCalledTimes(1);

    await nativeVisibility(false);
    expect(pumpNativeEndpoint).toHaveBeenCalledTimes(2);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(pumpNativeEndpoint).toHaveBeenCalledTimes(3);
    hook.unmount();
  });

  it.each([true, false])("restores authoritative state after event expiry (can switch: %s)", async (canSwitch) => {
    vi.useFakeTimers();
    const base = createDisconnectedBackend();
    const snapshot = await base.snapshot();
    const subscribe = vi.fn().mockResolvedValue({
      backendEpoch: 1,
      nextSequence: 0,
      events: [],
      resyncRequired: false,
    });
    const getActiveSession = vi.fn().mockResolvedValue({ sessionId: "external" });
    const follow = vi.fn(() => canSwitch);
    const update = vi.fn();
    const backend = {
      ...base,
      connected: true,
      snapshot: vi.fn().mockResolvedValue(snapshot),
      subscribe,
      getActiveSession,
    };
    const cache = new SnapshotCache();
    await cache.refresh(backend);
    const hook = renderHook(() =>
      useWorkspaceEvents({
        backend,
        hasSnapshot: true,
        session: demoSession,
        snapshotCache: cache,
        eventCursor: { current: { backendEpoch: 1, sequence: 0 } },
        setSnapshotState: update,
        followBackendActiveSession: follow,
        setActionMessage: vi.fn(),
        refreshApplications: vi.fn(),
        refreshDevices: vi.fn(),
        refreshSessions: async () => [],
        refreshRecordings: vi.fn(),
        setRecorderStatuses: vi.fn(),
        setRecorderStatusAvailable: vi.fn(),
      }),
    );
    await act(async () => {});
    expect(subscribe).toHaveBeenCalledTimes(1);

    await nativeVisibility(true);
    const hiddenCalls = subscribe.mock.calls.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(16 * 60_000);
    });
    expect(subscribe).toHaveBeenCalledTimes(hiddenCalls);

    await nativeVisibility(false);
    expect(subscribe.mock.calls.length).toBe(hiddenCalls + 1);
    expect(follow).toHaveBeenCalledWith("external");
    expect(backend.snapshot).toHaveBeenLastCalledWith(canSwitch ? "external" : demoSession.id);
    expect(update).toHaveBeenCalledWith(expect.objectContaining({ snapshot, stale: false }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(subscribe.mock.calls.length).toBe(hiddenCalls + 2);
    expect(getActiveSession).toHaveBeenCalledTimes(1);
    hook.unmount();
  });

  it("pauses MCP workbench status reads while hidden and refreshes on restore", async () => {
    vi.useFakeTimers();
    const invoke = vi.fn(async () => []);
    const listClients = vi.fn(async () => []);
    const diagnostic = vi.fn();
    const backend = { listClients } as unknown as UiBackend;
    Object.assign(window, { __TAURI_INTERNALS__: { invoke } });
    const hook = renderHook(() => useWorkbenchStatus("mcp", diagnostic, backend));
    await act(async () => {});
    const initialInvoke = invoke.mock.calls.length;
    const initialClients = listClients.mock.calls.length;
    expect(initialInvoke).toBeGreaterThan(0);
    expect(initialClients).toBe(1);

    await nativeVisibility(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(6_000);
    });
    expect(invoke).toHaveBeenCalledTimes(initialInvoke);
    expect(listClients).toHaveBeenCalledTimes(initialClients);

    await nativeVisibility(false);
    expect(listClients.mock.calls.length).toBe(initialClients + 1);
    expect(invoke.mock.calls.length).toBe(initialInvoke + 4);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(listClients).toHaveBeenCalledTimes(initialClients + 2);
    hook.unmount();
  });

  it("does not start an OBS fallback read when a pending refresh fails after hide", async () => {
    const pending = deferred<void>();
    const obs = {
      obsStatus: vi.fn(async () => obsStatus),
      obsRefresh: async () => {
        await pending.promise;
        throw Error("late failure");
      },
    };
    renderHook(() => useObsStatus(obs, { active: true }));
    await nativeVisibility(true);
    await act(async () => pending.resolve());
    expect(obs.obsStatus).toHaveBeenCalledTimes(1);
  });

  it("pauses OBS polling while hidden without duplicate restore refreshes", async () => {
    vi.useFakeTimers();
    const obsStatusRequest = vi.fn(async () => obsStatus);
    const obsRefresh = vi.fn(async () => ({ queued: true as const }));
    const obs = { obsStatus: obsStatusRequest, obsRefresh };
    const hook = renderHook(() => useObsStatus(obs, { active: true }));
    await act(async () => {});
    expect(obsRefresh).toHaveBeenCalledTimes(1);

    await nativeVisibility(true);
    const statusCalls = obsStatusRequest.mock.calls.length;
    const refreshCalls = obsRefresh.mock.calls.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30_000);
    });
    expect(obsStatusRequest).toHaveBeenCalledTimes(statusCalls);
    expect(obsRefresh).toHaveBeenCalledTimes(refreshCalls);

    await nativeVisibility(false);
    expect(obsRefresh).toHaveBeenCalledTimes(refreshCalls + 1);
    expect(obsStatusRequest).toHaveBeenCalledTimes(statusCalls);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(obsStatusRequest.mock.calls.length).toBeGreaterThan(statusCalls);
    hook.unmount();
  });

  it("pauses application usage polling while hidden and refreshes once on restore", async () => {
    vi.useFakeTimers();
    const list = vi.fn(async () => [application]);
    const hook = renderHook(() => useApplicationUsage(list, { polling: true }));
    await act(async () => {});
    expect(list).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(list).toHaveBeenCalledTimes(2);

    await nativeVisibility(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30_000);
    });
    expect(list).toHaveBeenCalledTimes(2);

    await nativeVisibility(false);
    expect(list).toHaveBeenCalledTimes(3);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(list).toHaveBeenCalledTimes(4);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(list).toHaveBeenCalledTimes(6);
    hook.unmount();
  });

  it("accepts slow cable reads but discards a response from before hide", async () => {
    vi.useFakeTimers();
    const slow = deferred<VirtualCableStatus>();
    const stale = deferred<VirtualCableStatus>();
    const fresh = deferred<VirtualCableStatus>();
    const read = vi
      .fn()
      .mockReturnValueOnce(slow.promise)
      .mockReturnValueOnce(stale.promise)
      .mockReturnValueOnce(fresh.promise);
    const backend = { connected: true, getVirtualCableStatus: read };
    renderHook(() => useVirtualCableStatusPolling(backend, vi.fn()));
    await vi.advanceTimersByTimeAsync(3000);
    expect(read).toHaveBeenCalledTimes(1);
    await act(async () => slow.resolve(cableStatus));
    expect(getVirtualCableStatus()).toEqual(cableStatus);
    await vi.advanceTimersByTimeAsync(1000);
    await nativeVisibility(true);
    await nativeVisibility(false);
    expect(read).toHaveBeenCalledTimes(2);
    await act(async () => stale.resolve({ ...cableStatus, cableCount: 2 }));
    expect(getVirtualCableStatus()).toEqual(cableStatus);
    expect(read).toHaveBeenCalledTimes(3);
    await act(async () => fresh.resolve({ ...cableStatus, cableCount: 3 }));
    expect(getVirtualCableStatus()?.cableCount).toBe(3);
  });

  it("pauses cable and time-shift status polls while hidden and refreshes on restore", async () => {
    vi.useFakeTimers();
    const getVirtualCableStatus = vi.fn(async () => cableStatus);
    const diagnostic = vi.fn();
    const cableBackend = { connected: true, getVirtualCableStatus };
    const cable = renderHook(() => useVirtualCableStatusPolling(cableBackend, diagnostic));
    await act(async () => {});
    expect(getVirtualCableStatus).toHaveBeenCalledTimes(1);

    const pollStatus = vi.fn();
    const shift = renderHook(() => useTimeShiftStatusPolling({ enabled: true, nodeIds: "ts", pollStatus }));
    expect(pollStatus).toHaveBeenCalledWith("ts");

    await nativeVisibility(true);
    const cableCalls = getVirtualCableStatus.mock.calls.length;
    const shiftCalls = pollStatus.mock.calls.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    expect(getVirtualCableStatus).toHaveBeenCalledTimes(cableCalls);
    expect(pollStatus).toHaveBeenCalledTimes(shiftCalls);

    await nativeVisibility(false);
    expect(getVirtualCableStatus.mock.calls.length).toBe(cableCalls + 1);
    expect(pollStatus.mock.calls.length).toBe(shiftCalls + 1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(getVirtualCableStatus.mock.calls.length).toBe(cableCalls + 2);
    expect(pollStatus.mock.calls.length).toBeGreaterThanOrEqual(shiftCalls + 2);
    cable.unmount();
    shift.unmount();
  });
});
