/** @vitest-environment jsdom */

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import {
  App,
  DIAGNOSTICS_REFRESH_INTERVAL_MS,
  deviceChoiceLabel,
  findVbCableCaptureEndpointId,
  findVbCableEndpointPair,
  formatNativePumpSummary,
  formatRecordingDuration,
  recorderHasCaptureSource,
  WORKSPACE_EVENT_CATEGORIES,
} from "./App";
import { createDisconnectedBackend } from "./backend";
import { DraftConnectionList, insertMixerActionId, removeMixerActionId } from "./DraftConnectionList";
import { appendDraftConnection, insertDraftMixer } from "./draft";
import { demoSession } from "./fixtures";
import { BackendConnectionContext } from "./backendConnectionContext";
import { GraphList } from "./GraphList";
import type { ProcessorDescriptor } from "./processorCatalog";
import { AudioRouterRpcError } from "@audiorouter/contracts";
import type { EventsSubscribeResult, RecordingRow, VirtualDeviceInfo } from "@audiorouter/contracts";

function connectedPreviewBackend() {
  return { ...createDisconnectedBackend(), connected: true };
}

async function preparedDiagnostics() {
  return {
    ...(await createDisconnectedBackend().refreshDiagnostics()),
    nativeSessionId: demoSession.id,
    nativeAdapter: "configured-stopped" as const,
    nativeAdapterKind: "endpoint" as const,
  };
}

beforeAll(() => {
  // jsdom has no transform matrix API; real layout is qualified in Edge.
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

/** Open a right-sidebar tab, as a user does to reach its controls. */
function openTab(name: string) {
  fireEvent.click(screen.getByRole("tab", { name: new RegExp(`^${name}$`) }));
}

async function openSettingsPage(name: string) {
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  // Settings changes route in a transition and loads its first panel lazily.
  // Coverage instruments that cold import; wait for the committed navigation.
  const pages = await screen.findByRole("tablist", { name: "Settings pages" }, { timeout: 10000 });
  fireEvent.click(within(pages).getByRole("tab", { name }));
}

/** A tool's row in its own group; the same tool can also be in the top group. */
async function findTool(name: string | RegExp) {
  for (const closed of document.querySelectorAll('.tool-group-toggle[aria-expanded="false"]')) fireEvent.click(closed);
  const matches = await screen.findAllByRole("button", { name });
  return matches.find((element) => element.classList.contains("tool-card")) ?? matches[0]!;
}

async function renderReady(element: Parameters<typeof render>[0]) {
  let view!: ReturnType<typeof render>;
  await act(async () => {
    view = render(element);
  });
  return view;
}

describe("persistent client diagnostics", () => {
  it(
    "restores graph checkpoints after reload without persisting raw error text or paths",
    { timeout: 20000 },
    async () => {
      const first = await renderReady(<App backend={connectedPreviewBackend()} />);
      await openSettingsPage("Logs and support");
      expect(await screen.findByText(/Graph checkpoint: \d+ nodes, \d+ connections; revision \d+/)).toBeTruthy();

      window.dispatchEvent(
        new ErrorEvent("error", {
          message: "private audio path C:\\private\\voice.wav",
          filename: "C:\\Program Files\\AudioRouter\\assets\\bundle.js",
          lineno: 42,
          colno: 7,
          error: new TypeError("private audio path C:\\private\\voice.wav"),
        }),
      );
      const persisted = window.localStorage.getItem("audiorouter.client-diagnostics.v1") ?? "";
      expect(persisted).toContain("TypeError");
      expect(persisted).toContain("bundle.js:42:7");
      expect(persisted).not.toContain("voice.wav");
      expect(persisted).not.toContain("C:\\Program Files");

      first.unmount();
      await renderReady(<App backend={connectedPreviewBackend()} />);
      await openSettingsPage("Logs and support");
      expect(await screen.findByText(/UI error \(TypeError\) at bundle\.js:42:7/)).toBeTruthy();
    },
  );

  it("keeps the browser's resize notice out of the log, as the packaged app receives it", async () => {
    await renderReady(<App backend={connectedPreviewBackend()} />);
    const before = window.localStorage.getItem("audiorouter.client-diagnostics.v1") ?? "";
    for (let index = 0; index < 5; index += 1) {
      window.dispatchEvent(
        new ErrorEvent("error", {
          message: "ResizeObserver loop completed with undelivered notifications.",
          filename: "http://tauri.localhost/",
        }),
      );
    }
    const after = window.localStorage.getItem("audiorouter.client-diagnostics.v1") ?? "";
    expect(after).toBe(before);
    expect(after).not.toContain("UI error");
  });
});

describe("audio endpoint choices", () => {
  it("makes stereo and 16-channel cable endpoints visibly distinct", () => {
    const common = {
      state: "active" as const,
      direction: "render" as const,
      defaultRoles: [] as [],
      periods: { default100ns: 100000, minimum100ns: 30000 },
    };
    const stereo = {
      ...common,
      id: "cable-b-stereo",
      name: "Cable-B Input",
      format: { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 },
    };
    const surround = {
      ...common,
      id: "cable-b-16",
      name: "Cable B In 16ch",
      format: { sampleRateHz: 48000, channels: 16, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 64 },
    };
    expect(deviceChoiceLabel(stereo)).toBe("Stereo · 2 channels · 48 kHz — Cable-B Input");
    expect(deviceChoiceLabel(surround)).toBe("16-channel multichannel · 48 kHz — Cable B In 16ch");
  });
});

describe("graph revision conflicts", () => {
  it("keeps the unsaved draft and explains that the user must review and plan again", async () => {
    const conflict = new AudioRouterRpcError({
      code: -32010,
      message: "Store(RevisionConflict { expected: 112, actual: 113 })",
      data: {
        code: "revisionConflict",
        fieldPath: null,
        resourceIds: [demoSession.id],
        retryable: true,
        remediation: "read the latest session revision and create a new plan",
      },
    });
    const backend = {
      ...connectedPreviewBackend(),
      planGraph: vi.fn(async () => {
        throw conflict;
      }),
    };
    await renderReady(<App backend={backend} />);

    fireEvent.change(screen.getByRole("textbox", { name: "Session name" }), {
      target: { value: "My preserved draft" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Another save changed this route, so your save was not applied.");
    expect((screen.getByRole("textbox", { name: "Session name" }) as HTMLInputElement).value).toBe(
      "My preserved draft",
    );
    expect(alert.textContent).not.toContain("Retry may succeed");
    expect(alert.textContent).not.toContain("Store(RevisionConflict");
  });
});

describe("VB-Cable endpoint selection", () => {
  it("offers temporary take recording only for Recorder branches fed by a physical or application capture source", async () => {
    const recorder = {
      id: "take-recorder",
      kind: "recorder" as const,
      typeVersion: 1 as const,
      name: "Voice take",
      enabled: true,
      bypass: false,
      parameters: {},
      ports: [
        { name: "in", direction: "input" as const, channels: 1 as const },
        { name: "out", direction: "output" as const, channels: 1 as const },
      ],
    };
    const wired: typeof demoSession = {
      ...demoSession,
      nodes: [...demoSession.nodes, recorder],
      edges: [
        {
          id: "mic-to-recorder",
          sourceNode: "mic",
          sourcePort: "out",
          destinationNode: recorder.id,
          destinationPort: "in",
          matrix: [],
          enabled: true,
        },
      ],
    };
    expect(recorderHasCaptureSource(wired, recorder.id)).toBe(true);
    expect(recorderHasCaptureSource({ ...wired, edges: [] }, recorder.id)).toBe(false);
  });

  it("shows native startup registration status independently of backend capability", async () => {
    await renderReady(
      <App
        backend={{
          ...connectedPreviewBackend(),
          getStartup: async () => ({ enabled: true, registration: "unavailable", reason: "portable backend state" }),
          startupRegistrationStatus: async () => "registered",
        }}
      />,
    );
    await openSettingsPage("When AudioRouter starts");
    // The first visit imports its panel before reading startup.
    // This tests the registration result, not cold module-loading latency.
    await screen.findByRole("heading", { name: "When AudioRouter starts" }, { timeout: 5000 });
    await waitFor(() => expect(screen.getByTestId("startup-state").textContent).toBe("On"));
  });

  it("keeps the native startup result visible while reconciling observed state", async () => {
    let desired = false;
    const backend = {
      ...connectedPreviewBackend(),
      getStartup: vi.fn(async () => ({
        enabled: desired,
        registration: "unavailable" as const,
        reason: "shell-owned",
      })),
      planStartup: vi.fn(async () => ({
        planId: "startup-plan",
        enabled: true,
        registration: "unavailable" as const,
        reason: "shell-owned",
        requiredScopes: ["startupWrite" as const],
        warnings: [],
      })),
      applyStartup: vi.fn(async () => ({
        planId: "startup-plan",
        state: "unavailable" as const,
        registration: "unavailable" as const,
        reason: "shell-owned",
      })),
      registerStartup: vi.fn(async (enabled: boolean) => {
        desired = enabled;
        return '"C:\\Program Files\\AudioRouter\\audiorouter-shell.exe"';
      }),
      startupRegistrationStatus: vi.fn(async () => (desired ? ("registered" as const) : ("unregistered" as const))),
    };
    await renderReady(<App backend={backend} />);
    await openSettingsPage("When AudioRouter starts");
    await waitFor(() => expect(backend.getStartup).toHaveBeenCalled());
    fireEvent.click(screen.getByRole("checkbox", { name: "Start AudioRouter when I sign in to Windows" }));
    expect(await screen.findByText(/will start in the tray when you sign in/)).toBeTruthy();
    await waitFor(() => expect(screen.getByTestId("startup-state").textContent).toBe("On"));
    expect(backend.planStartup).toHaveBeenCalledWith(true);
    expect(backend.applyStartup).toHaveBeenCalledTimes(1);
  });

  it("applies the backend-approved startup plan value to native registration", async () => {
    const registerStartup = vi.fn(async () => "startup-command");
    const backend = {
      ...connectedPreviewBackend(),
      getStartup: vi.fn(async () => ({ enabled: false, registration: "unavailable" as const, reason: "shell-owned" })),
      planStartup: vi.fn(async () => ({
        planId: "startup-plan",
        enabled: false,
        registration: "unavailable" as const,
        reason: "normalized by backend",
        requiredScopes: ["startupWrite" as const],
        warnings: [],
      })),
      applyStartup: vi.fn(async () => ({
        planId: "startup-plan",
        state: "unavailable" as const,
        registration: "unavailable" as const,
        reason: "shell-owned",
      })),
      registerStartup,
    };
    await renderReady(<App backend={backend} />);
    await openSettingsPage("When AudioRouter starts");
    fireEvent.click(screen.getByRole("checkbox", { name: "Start AudioRouter when I sign in to Windows" }));
    await waitFor(() => expect(registerStartup).toHaveBeenCalledWith(false));
    expect(await screen.findByText(/will no longer start when you sign in/)).toBeTruthy();
  });

  it("does not register native startup when backend apply fails", async () => {
    const registerStartup = vi.fn(async () => "startup-command");
    const backend = {
      ...connectedPreviewBackend(),
      getStartup: vi.fn(async () => ({ enabled: false, registration: "unavailable" as const, reason: "shell-owned" })),
      planStartup: vi.fn(async () => ({
        planId: "startup-plan",
        enabled: true,
        registration: "unavailable" as const,
        reason: "shell-owned",
        requiredScopes: ["startupWrite" as const],
        warnings: [],
      })),
      applyStartup: vi.fn(async () => {
        throw new Error("backend apply rejected");
      }),
      registerStartup,
    };
    await renderReady(<App backend={backend} />);
    await openSettingsPage("When AudioRouter starts");
    fireEvent.click(screen.getByRole("checkbox", { name: "Start AudioRouter when I sign in to Windows" }));
    expect(await screen.findByText(/Backend apply rejected\./)).toBeTruthy();
    expect(registerStartup).not.toHaveBeenCalled();
  });

  it("disables the start-at-sign-in toggle after the backend disconnects", async () => {
    const applyStartup = vi.fn(async () => ({
      planId: "startup-plan",
      state: "unavailable" as const,
      registration: "unavailable" as const,
      reason: "shell-owned",
    }));
    const backend = {
      ...connectedPreviewBackend(),
      getStartup: vi.fn(async () => ({ enabled: false, registration: "unavailable" as const, reason: "shell-owned" })),
      planStartup: vi.fn(async () => ({
        planId: "startup-plan",
        enabled: true,
        registration: "unavailable" as const,
        reason: "shell-owned",
        requiredScopes: ["startupWrite" as const],
        warnings: [],
      })),
      applyStartup,
    };
    const { rerender } = await renderReady(<App backend={backend} />);
    await openSettingsPage("When AudioRouter starts");
    const apply = screen.getByRole("checkbox", { name: "Start AudioRouter when I sign in to Windows" });
    await waitFor(() => expect((apply as HTMLInputElement).disabled).toBe(false));
    backend.connected = false;
    rerender(<App backend={backend} />);
    expect((apply as HTMLInputElement).disabled).toBe(true);
    fireEvent.click(apply);
    expect(applyStartup).not.toHaveBeenCalled();
  });

  it("prevents duplicate startup apply while the first request is pending", async () => {
    let releaseApply!: (value: {
      planId: string;
      state: "unavailable";
      registration: "unavailable";
      reason: string;
    }) => void;
    const applyResult = new Promise<{
      planId: string;
      state: "unavailable";
      registration: "unavailable";
      reason: string;
    }>((resolve) => {
      releaseApply = resolve;
    });
    const applyStartup = vi.fn(() => applyResult);
    const backend = {
      ...connectedPreviewBackend(),
      getStartup: vi.fn(async () => ({ enabled: false, registration: "unavailable" as const, reason: "shell-owned" })),
      planStartup: vi.fn(async () => ({
        planId: "startup-plan",
        enabled: true,
        registration: "unavailable" as const,
        reason: "shell-owned",
        requiredScopes: ["startupWrite" as const],
        warnings: [],
      })),
      applyStartup,
    };
    await renderReady(<App backend={backend} />);
    await openSettingsPage("When AudioRouter starts");
    const apply = screen.getByRole("checkbox", { name: "Start AudioRouter when I sign in to Windows" });
    await waitFor(() => expect((apply as HTMLInputElement).disabled).toBe(false));
    fireEvent.click(apply);
    await waitFor(() => expect((apply as HTMLInputElement).disabled).toBe(true));
    fireEvent.click(apply);
    expect(applyStartup).toHaveBeenCalledTimes(1);
    releaseApply({ planId: "startup-plan", state: "unavailable", registration: "unavailable", reason: "shell-owned" });
    await waitFor(() => expect(applyStartup).toHaveBeenCalledTimes(1));
  });

  it("refreshes startup state when the existing backend reconnects", async () => {
    const backend = {
      ...connectedPreviewBackend(),
      connected: false,
      getStartup: vi.fn(async () => ({ enabled: false, registration: "unavailable" as const, reason: "reconnected" })),
    };
    const { rerender } = await renderReady(<App backend={backend} />);
    await openSettingsPage("When AudioRouter starts");
    await waitFor(() => expect(backend.getStartup).toHaveBeenCalledTimes(1));
    backend.connected = true;
    rerender(<App backend={backend} />);
    await waitFor(() => expect(backend.getStartup).toHaveBeenCalledTimes(2));
  });

  it("does not let an older startup refresh overwrite newer observed state", async () => {
    let releaseInitial!: (value: { enabled: boolean; registration: "unavailable"; reason: string }) => void;
    const initial = new Promise<{ enabled: boolean; registration: "unavailable"; reason: string }>((resolve) => {
      releaseInitial = resolve;
    });
    const backend = {
      ...connectedPreviewBackend(),
      getStartup: vi
        .fn()
        .mockReturnValueOnce(initial)
        .mockResolvedValueOnce({ enabled: true, registration: "unavailable" as const, reason: "newer observed state" }),
    };
    await renderReady(<App backend={backend} />);
    await openSettingsPage("When AudioRouter starts");
    const startupPanel = screen.getByRole("region", { name: "Start at sign-in" });
    fireEvent.click(within(startupPanel).getByRole("button", { name: "Refresh" }));
    expect(await screen.findByText("newer observed state")).toBeTruthy();
    releaseInitial({ enabled: false, registration: "unavailable", reason: "stale observed state" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByText("stale observed state")).toBeNull();
    expect(screen.getByText("newer observed state")).toBeTruthy();
  });

  it("keeps workspace events bounded to state categories and excludes meters", async () => {
    expect(WORKSPACE_EVENT_CATEGORIES).toContain("graph.committed");
    expect(WORKSPACE_EVENT_CATEGORIES).toContain("recording.recycled");
    expect(WORKSPACE_EVENT_CATEGORIES).toContain("devices.changed");
    expect(WORKSPACE_EVENT_CATEGORIES).toContain("devices.bindingInvalidated");
    expect(WORKSPACE_EVENT_CATEGORIES).toContain("recovery.safeModeCleared");
    expect(WORKSPACE_EVENT_CATEGORIES.some((category) => category.startsWith("meter"))).toBe(false);
  });

  it("forwards the bounded workspace categories through the live event loop", async () => {
    const subscribe = vi.fn(
      async (_afterSequence?: number, _sessionId?: string, _backendEpoch?: number, _categories?: string[]) => ({
        backendEpoch: 0,
        events: [],
        nextSequence: 0,
      }),
    );
    await renderReady(<App backend={{ ...connectedPreviewBackend(), subscribe }} />);
    await waitFor(() => expect(subscribe).toHaveBeenCalled());
    expect(subscribe.mock.calls[0]?.[3]).toEqual([...WORKSPACE_EVENT_CATEGORIES]);
  });

  it("refreshes the recording library when a live state event arrives", async () => {
    const recording: RecordingRow = {
      id: "take-live",
      sessionId: demoSession.id,
      recorderId: "recorder-1",
      path: "C:\\Audio\\take-live.wav",
      format: "wav",
      channels: 2,
      sampleRate: 48000,
      frames: 480,
      fileBytes: 1964,
      startTime: "2026-09-14T01:00:00Z",
      state: "completed",
      missing: false,
      title: null,
      artist: null,
      comment: null,
      dither: true,
      conversion: "targetSampleRate=48000;channels=2;format=wav",
    };
    let recordingListCalls = 0;
    const listRecordings = vi.fn(async () => {
      recordingListCalls += 1;
      return recordingListCalls < 2 ? [] : [recording];
    });
    let eventSent = false;
    const subscribe = vi.fn(async (): Promise<EventsSubscribeResult> => {
      if (eventSent) return { backendEpoch: 0, events: [], nextSequence: 1 };
      eventSent = true;
      return {
        backendEpoch: 0,
        events: [
          {
            sequence: 1,
            backendEpoch: 0,
            resourceRevision: 1,
            operationId: null,
            category: "recorder.changed",
            sessionId: demoSession.id,
          },
        ],
        nextSequence: 1,
      };
    });
    await renderReady(<App backend={{ ...connectedPreviewBackend(), listRecordings, subscribe }} />);
    openTab("Recording");
    await waitFor(() => expect(screen.getByText("C:\\Audio\\take-live.wav")).toBeTruthy());
    expect(listRecordings).toHaveBeenCalledTimes(2);
  });

  it("shows a bounded recovery notice for a bridge event", async () => {
    let eventSent = false;
    const subscribe = vi.fn(async (): Promise<EventsSubscribeResult> => {
      if (eventSent) return { backendEpoch: 0, events: [], nextSequence: 1 };
      eventSent = true;
      return {
        backendEpoch: 0,
        events: [
          {
            sequence: 1,
            backendEpoch: 0,
            resourceRevision: 0,
            operationId: "voice-bus",
            category: "virtualBridge.expired",
            sessionId: null,
          },
        ],
        nextSequence: 1,
      };
    });
    await renderReady(<App backend={{ ...connectedPreviewBackend(), subscribe }} />);
    const text = await screen.findByText(/virtual cable link for voice-bus timed out, so that audio is silent/i);
    expect(text.closest(".global-action-message")!.classList.contains("is-error")).toBe(true);
  });

  it("shows an explicit rebind notice when the native endpoint binding is invalidated", async () => {
    let eventSent = false;
    const subscribe = vi.fn(async (): Promise<EventsSubscribeResult> => {
      if (eventSent) return { backendEpoch: 0, events: [], nextSequence: 1 };
      eventSent = true;
      return {
        backendEpoch: 0,
        events: [
          {
            sequence: 1,
            backendEpoch: 0,
            resourceRevision: 0,
            operationId: null,
            category: "devices.bindingInvalidated",
            sessionId: demoSession.id,
          },
        ],
        nextSequence: 1,
      };
    });
    await renderReady(<App backend={{ ...connectedPreviewBackend(), subscribe }} />);
    const text = await screen.findByText(/audio device this route uses was disconnected.*reconnect the same device/i);
    // A lost device is a failure: red alert that stays, not a green check that
    // closed itself after 8 s (owner, 2026-11-07).
    const message = text.closest(".global-action-message")!;
    expect(message.classList.contains("is-error")).toBe(true);
    expect(message.getAttribute("role")).toBe("alert");
  });

  it("reports the audio thread's late gaps, not the control thread's, while it pumps", () => {
    const stats = {
      sessionId: demoSession.id,
      generation: 1,
      inputs: 2,
      capturedFrames: 960,
      submittedQuanta: 7,
      outputCount: 1,
      deliveredQuanta: 7,
      renderedFrames: 896,
      renderBackpressureEvents: 0,
      audioService: { active: true, passes: 900, lateGaps: 0, maxGapMicros: 1200 },
      audioThread: { passes: 950, lateGaps: 2, maxGapMicros: 12500, pumpErrors: 0, skippedPasses: 0 },
    };
    expect(formatNativePumpSummary(stats, true)).toBe(
      "native multi-input 960 in / 896 out / 7 quanta / 7 branches / 2 late audio service gaps (max 12.5 ms)",
    );
  });

  it("formats recorder drain telemetry only for a running native route", async () => {
    const stats = {
      sessionId: demoSession.id,
      generation: 1,
      packets: 1,
      capturedFrames: 128,
      processedQuanta: 1,
      renderedFrames: 128,
      droppedRenderFrames: 0,
      renderBackpressureEvents: 0,
      recorderChunksDrained: 3,
    };
    expect(formatNativePumpSummary(stats, true)).toBe("native 128 in / 128 out / 1 quanta / 3 recorder chunks");
    expect(formatNativePumpSummary({ ...stats, recorderChunksDrained: 0 }, true)).toBe(
      "native 128 in / 128 out / 1 quanta",
    );
    expect(formatNativePumpSummary({ ...stats, droppedRenderFrames: 2, renderBackpressureEvents: 1 }, true)).toBe(
      "native 128 in / 128 out / 1 quanta / 3 recorder chunks / 2 dropped / 1 backpressure",
    );
    expect(
      formatNativePumpSummary(
        {
          sessionId: "demo-session",
          generation: 1,
          input: {
            packets: 1,
            capturedFrames: 128,
            processedQuanta: 1,
            renderedFrames: 128,
            droppedRenderFrames: 0,
            renderBackpressureEvents: 0,
          },
          output: {
            packets: 1,
            capturedFrames: 0,
            processedQuanta: 1,
            renderedFrames: 128,
            droppedRenderFrames: 0,
            renderBackpressureEvents: 0,
          },
        },
        true,
      ),
    ).toBe("native 128 in / 128 out / 2 quanta");
    expect(formatNativePumpSummary(stats, false)).toBeNull();
  });

  it("reports output underruns and late backend audio service gaps, and stays quiet when continuous", async () => {
    const stats = {
      sessionId: demoSession.id,
      generation: 1,
      inputs: 1,
      capturedFrames: 480,
      submittedQuanta: 3,
      outputCount: 1,
      deliveredQuanta: 3,
      renderedFrames: 384,
      renderBackpressureEvents: 0,
    };
    const continuous = {
      ...stats,
      outputUnderruns: 0,
      audioService: { active: true, passes: 900, lateGaps: 0, maxGapMicros: 2_400 },
    };
    expect(formatNativePumpSummary(continuous, true)).toBe(
      "native multi-input 480 in / 384 out / 3 quanta / 3 branches",
    );
    expect(formatNativePumpSummary({ ...continuous, outputUnderruns: 2 }, true)).toBe(
      "native multi-input 480 in / 384 out / 3 quanta / 3 branches / 2 output underruns",
    );
    expect(
      formatNativePumpSummary(
        { ...continuous, audioService: { active: true, passes: 900, lateGaps: 1, maxGapMicros: 12_345 } },
        true,
      ),
    ).toBe("native multi-input 480 in / 384 out / 3 quanta / 3 branches / 1 late audio service gap (max 12.3 ms)");
    expect(formatNativePumpSummary(stats, true)).toBe("native multi-input 480 in / 384 out / 3 quanta / 3 branches");
  });

  it("formats standalone render-source telemetry only for a running native route", async () => {
    const stats = {
      sessionId: demoSession.id,
      generation: 4,
      packets: 3,
      processedQuanta: 3,
      renderedFrames: 384,
      droppedRenderFrames: 1,
    };
    expect(formatNativePumpSummary(stats, true)).toBe("native render-source 384 out / 3 quanta / 1 dropped");
    expect(formatNativePumpSummary(stats, false)).toBeNull();
  });

  it("formats recording duration from bounded frame metadata", async () => {
    expect(formatRecordingDuration(480, 48000)).toBe("00:00:00.010");
    expect(formatRecordingDuration(180000, 48000)).toBe("00:00:03.750");
    expect(formatRecordingDuration(-1, 48000)).toBe("unknown");
  });

  it("keeps diagnostics refresh at the 20 Hz default below the 30 Hz ceiling", async () => {
    expect(DIAGNOSTICS_REFRESH_INTERVAL_MS).toBe(50);
  });

  it("exposes explicit resume validation without restarting routes", async () => {
    const osTransition = vi.fn(async () => ({
      transition: "resume" as const,
      action: "revalidateBeforeRestart" as const,
      endpointInventory: "refreshed" as const,
      nativeSessionIds: ["native-session"],
      sessionIds: ["portable-session"],
    }));
    const startSession = vi.fn(async () => ({
      sessionId: "portable-session",
      state: "running" as const,
      generation: 1,
      runtime: "fake" as const,
    }));
    await renderReady(<App backend={{ ...connectedPreviewBackend(), osTransition, startSession }} />);
    openTab("Status");
    // Troubleshooting loads lazily on the first Status visit.
    fireEvent.click(await screen.findByRole("button", { name: "Revalidate after resume" }, { timeout: 5000 }));
    await waitFor(() => expect(osTransition).toHaveBeenCalledWith("resume", expect.any(String)));
    expect(await screen.findByText(/No route was restarted/)).toBeTruthy();
    expect(screen.getByText(/portable routes 1; native routes 1/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Restart validated portable routes" }));
    await waitFor(() => expect(startSession).toHaveBeenCalledWith("portable-session", expect.any(String)));
    expect(await screen.findByText(/Restarted 1 validated portable route/)).toBeTruthy();
  });

  it("keeps the backend-authored audio reason visible in the status summary", async () => {
    await renderReady(<App backend={createDisconnectedBackend()} />);
    expect(await screen.findByText(/Audio unavailable: The control backend is disconnected\./)).toBeTruthy();
  });

  it("shows backend-authored recovery safe mode and recent crash count", async () => {
    const disconnected = createDisconnectedBackend();
    let safeMode = true;
    const clearRecoverySafeMode = vi.fn(async () => {
      safeMode = false;
      return { safeMode: false as const, recentCrashes: 0 as const, persistence: "memory" as const };
    });
    const backend = {
      ...disconnected,
      connected: true,
      clearRecoverySafeMode,
      snapshot: async () => {
        const current = await disconnected.snapshot();
        return {
          ...current,
          status: {
            ...current.status,
            recovery: { safeMode, recentCrashes: safeMode ? 3 : 0, persistence: "memory" as const },
          },
        };
      },
    };
    await renderReady(<App backend={backend} />);
    openTab("Status");
    // The visible Crash recovery panel (Status → Troubleshoot and recover).
    const recovery = (await screen.findByRole("heading", { name: "Crash recovery" })).closest("section") as HTMLElement;
    await waitFor(() => expect(recovery.textContent).toContain("Safe mode is active."));
    expect(within(recovery).getByText("3 recent")).toBeTruthy();
    const clearButton = screen.getByRole("button", { name: "Clear safe mode" });
    expect(clearButton.hasAttribute("disabled")).toBe(false);
    fireEvent.click(clearButton);
    expect(clearRecoverySafeMode).toHaveBeenCalledWith(expect.any(String));
    await waitFor(() => expect(recovery.textContent).toContain("Normal startup mode."));
    expect(within(recovery).getByText("0 recent")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Clear safe mode" }).hasAttribute("disabled")).toBe(true);
  });

  it("keeps privacy mute in Properties and removes the ambiguous top-bar control", async () => {
    const setPrivacyMute = vi.fn(async (muted: boolean) => ({
      muted,
      persistence: "memory" as const,
      audioEffect: "process-local" as const,
    }));
    await renderReady(<App backend={{ ...connectedPreviewBackend(), setPrivacyMute }} />);
    expect(screen.queryByRole("region", { name: "Compact route status" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Show status" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Microphone muted" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Mute microphone" })).toBeNull();
    openTab("Properties");
    const mute = await screen.findByRole("button", { name: "Turn off privacy mute" });
    expect(mute.closest("header")).toBeNull();
    fireEvent.click(mute);
    await waitFor(() => expect(setPrivacyMute).toHaveBeenCalledWith(false, expect.any(String)));
    expect(await screen.findByRole("button", { name: "Turn on privacy mute" })).toBeTruthy();
  });

  it("toggles privacy mute on and off while playing despite a stale full-snapshot status", async () => {
    let muted = false;
    const setPrivacyMute = vi.fn(async (next: boolean) => {
      muted = next;
      return { muted, persistence: "memory" as const, audioEffect: "process-local" as const };
    });
    // Diagnostics (refreshed every 50 ms while playing) carry the live state;
    // the full snapshot's status keeps its initial value.
    const refreshDiagnostics = async () => ({
      ...(await preparedDiagnostics()),
      privacyMute: { muted, persistence: "memory" as const },
    });
    const startSession = vi.fn(async () => ({
      sessionId: "demo-session",
      state: "running" as const,
      runtime: "fake" as const,
      generation: 1,
    }));
    const base = connectedPreviewBackend();
    const snapshot = async () => {
      const value = await base.snapshot();
      return {
        ...value,
        status: {
          ...value.status,
          activeSessionIds: [demoSession.id],
          activeSessionCount: 1,
          privacyMute: { ...value.status.privacyMute, muted: false },
        },
        diagnostics: { ...value.diagnostics, privacyMute: { ...value.diagnostics.privacyMute, muted: false } },
      };
    };
    await renderReady(<App backend={{ ...base, snapshot, setPrivacyMute, startSession, refreshDiagnostics }} />);
    expect(await screen.findByText("Audio running")).toBeTruthy();
    openTab("Properties");
    fireEvent.click(await screen.findByRole("button", { name: "Turn on privacy mute" }));
    await waitFor(() => expect(setPrivacyMute).toHaveBeenLastCalledWith(true, expect.any(String)));
    // Several diagnostics refreshes later the button must still show muted.
    await new Promise((resolve) => setTimeout(resolve, 250));
    fireEvent.click(await screen.findByRole("button", { name: "Turn off privacy mute" }));
    await waitFor(() => expect(setPrivacyMute).toHaveBeenLastCalledWith(false, expect.any(String)));
    await new Promise((resolve) => setTimeout(resolve, 250));
    expect(screen.getByRole("button", { name: "Turn on privacy mute" })).toBeTruthy();
    expect(muted).toBe(false);
  });

  it("prevents duplicate session starts while the first start is pending", async () => {
    let releaseStart!: (value: { sessionId: string; state: "running"; runtime: "fake"; generation: number }) => void;
    const result = new Promise<{ sessionId: string; state: "running"; runtime: "fake"; generation: number }>(
      (resolve) => {
        releaseStart = resolve;
      },
    );
    const startSession = vi.fn(() => result);
    const prepareNativePaths = async (sessionId: string) => ({
      sessionId,
      state: "configured-stopped" as const,
      worker: "endpoint" as const,
      prepared: true,
    });
    await renderReady(
      <App
        backend={{
          ...connectedPreviewBackend(),
          startSession,
          prepareNativePaths,
          refreshDiagnostics: preparedDiagnostics,
        }}
      />,
    );
    // The top bar's Play; a second click while starting must not start twice.
    const play = within(document.querySelector(".topbar") as HTMLElement).getByRole("button", { name: /^Play$/ });
    fireEvent.click(play);
    await screen.findByText("Starting session...");
    fireEvent.click(play);
    expect(startSession).toHaveBeenCalledTimes(1);
    releaseStart({ sessionId: "demo-session", state: "running", runtime: "fake", generation: 1 });
    await waitFor(() => expect(startSession).toHaveBeenCalledTimes(1));
  });

  it("prevents overlapping privacy-mute changes", async () => {
    let releaseMute!: () => void;
    const setPrivacyMute = vi.fn(
      () =>
        new Promise<{ muted: boolean; persistence: "memory"; audioEffect: "process-local" }>((resolve) => {
          releaseMute = () => resolve({ muted: true, persistence: "memory", audioEffect: "process-local" });
        }),
    );
    await renderReady(<App backend={{ ...connectedPreviewBackend(), setPrivacyMute }} />);
    const muteButtons = screen.getAllByRole("button", { name: "Turn off privacy mute" });
    fireEvent.click(muteButtons[0]);
    await screen.findByText("Disabling privacy mute...");
    fireEvent.click(muteButtons[0]);
    expect(setPrivacyMute).toHaveBeenCalledTimes(1);
    releaseMute();
    await waitFor(() => expect(setPrivacyMute).toHaveBeenCalledTimes(1));
  });

  it("adds a verified scanned plugin to the draft, named after its file", async () => {
    const backend = {
      ...connectedPreviewBackend(),
      scanPlugins: async () => ({
        directory: "C:\\Plugins",
        entries: [
          {
            path: "C:\\Plugins\\Effect.dll",
            identity: {
              path: "C:\\Plugins\\Effect.dll",
              binaryPath: "C:\\Plugins\\Effect.dll",
              format: "vst2" as const,
              architecture: "x64" as const,
              fileBytes: 4096,
              sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
              vendor: "Test Vendor",
              version: "1.0",
              classIds: [],
              compatibility: "supportedVst2X64Gated" as const,
              instrument: false,
              role: "effect" as const,
            },
            error: null,
            errorCode: null,
          },
        ],
      }),
      describePluginParameters: async (path: string) => ({
        path,
        sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        format: "vst2" as const,
        parameters: [{ parameterId: 1, title: "1-Gain", defaultValue: 0.25, minimum: 0, maximum: 1 }],
      }),
    };
    await renderReady(<App backend={backend} />);
    await openSettingsPage("Plug-ins");
    fireEvent.change(await screen.findByRole("textbox", { name: "Plugin folder" }), {
      target: { value: "C:\\Plugins" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Scan directory" }));
    fireEvent.click(await screen.findByRole("button", { name: "Select for inspection" }));
    expect(screen.queryByRole("button", { name: "Effect 1 plugin" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Add to route: C:\\Plugins\\Effect.dll" }));
    fireEvent.click(screen.getByRole("button", { name: "Route list" }));
    const pluginNode = await screen.findByRole("button", { name: /Effect 1 VST/ });
    expect(pluginNode).toBeTruthy();
    fireEvent.click(pluginNode);
    const gainSlider = await screen.findByRole("slider", { name: "1-Gain slider" });
    fireEvent.change(gainSlider, { target: { value: "0.75" } });
    expect((gainSlider as HTMLInputElement).value).toBe("0.75");
    // A routine edit raises no notification over the panel: Save at the top says it needs saving.
    await waitFor(() =>
      expect((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(false),
    );
    expect(screen.queryByText(/Draft updated/)).toBeNull();
  });

  it("adds a plugin from the canvas shelf picker, selects it, and shows its identity in the inspector", async () => {
    const backend = {
      ...connectedPreviewBackend(),
      scanPlugins: async () => ({
        directory: "C:\\Plugins",
        entries: [
          {
            path: "C:\\Plugins\\ReaComp.vst3",
            identity: {
              path: "C:\\Plugins\\ReaComp.vst3",
              binaryPath: "C:\\Plugins\\ReaComp.vst3",
              format: "vst3" as const,
              architecture: "x64" as const,
              fileBytes: 8192,
              sha256: "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
              vendor: "Cockos",
              version: "1.0",
              classIds: ["reacomp-class"],
              compatibility: "supportedVst3X64" as const,
              instrument: false,
              role: "effect" as const,
            },
            error: null,
            errorCode: null,
          },
        ],
      }),
    };
    await renderReady(<App backend={backend} />);
    fireEvent.click(await screen.findByRole("button", { name: "Plugin (VST2/VST3)" }));
    const dialog = await screen.findByRole("dialog", { name: "Add a VST2/VST3 plugin" });
    fireEvent.change(within(dialog).getByRole("textbox", { name: "Plugin folder" }), {
      target: { value: "C:\\Plugins" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "Scan directory" }));
    fireEvent.click(await within(dialog).findByRole("button", { name: "Add to route: C:\\Plugins\\ReaComp.vst3" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add a VST2/VST3 plugin" })).toBeNull());
    expect(await screen.findByText(/added but not loaded yet/i)).toBeTruthy();
    expect(screen.getByRole("heading", { name: "ReaComp 1" })).toBeTruthy();
    const identityPanel = within(screen.getByLabelText("VST plugin binding"));
    expect(identityPanel.getByText("VST3 plugin loaded from disk")).toBeTruthy();
    expect(identityPanel.getByText("ReaComp.vst3")).toBeTruthy();
    expect((identityPanel.getByLabelText("Plugin binary path") as HTMLInputElement).value).toBe(
      "C:\\Plugins\\ReaComp.vst3",
    );
  });

  it("lists loaded plugins in the picker and unloads one on confirmation", async () => {
    const backend = {
      ...connectedPreviewBackend(),
      scanPlugins: async () => ({
        directory: "C:\\Plugins",
        entries: [
          {
            path: "C:\\Plugins\\ReaComp.vst3",
            identity: {
              path: "C:\\Plugins\\ReaComp.vst3",
              binaryPath: "C:\\Plugins\\ReaComp.vst3",
              format: "vst3" as const,
              architecture: "x64" as const,
              fileBytes: 8192,
              sha256: "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
              vendor: "Cockos",
              version: "1.0",
              classIds: ["reacomp-class"],
              compatibility: "supportedVst3X64" as const,
              instrument: false,
              role: "effect" as const,
            },
            error: null,
            errorCode: null,
          },
        ],
      }),
    };
    await renderReady(<App backend={backend} />);
    fireEvent.click(await screen.findByRole("button", { name: "Plugin (VST2/VST3)" }));
    let dialog = await screen.findByRole("dialog", { name: "Add a VST2/VST3 plugin" });
    expect(within(dialog).getByText(/no vst2\/vst3 plugin is in this route/i)).toBeTruthy();

    fireEvent.change(within(dialog).getByRole("textbox", { name: "Plugin folder" }), {
      target: { value: "C:\\Plugins" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "Scan directory" }));
    fireEvent.click(await within(dialog).findByRole("button", { name: "Add to route: C:\\Plugins\\ReaComp.vst3" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add a VST2/VST3 plugin" })).toBeNull());

    fireEvent.click(screen.getByRole("button", { name: "Plugin (VST2/VST3)" }));
    dialog = await screen.findByRole("dialog", { name: "Add a VST2/VST3 plugin" });
    const loaded = within(within(dialog).getByRole("list", { name: "Loaded plugins" }));
    expect(loaded.getByText(/ReaComp 1/)).toBeTruthy();
    expect(loaded.getByText(/ReaComp\.vst3/)).toBeTruthy();

    fireEvent.click(loaded.getByRole("button", { name: "Unload" }));
    const question = await screen.findByRole("dialog", { name: /Remove “ReaComp/ });
    fireEvent.click(within(question).getByRole("button", { name: "Remove plugin" }));
    await waitFor(() => expect(within(dialog).getByText(/no vst2\/vst3 plugin is in this route/i)).toBeTruthy());
    expect(await screen.findByText(/removed. Save to keep/i)).toBeTruthy();
  });

  it("closes the plugin picker on Escape without adding anything, and restores focus", async () => {
    await renderReady(<App backend={connectedPreviewBackend()} />);
    const opener = screen.getByRole("button", { name: "Plugin (VST2/VST3)" });
    opener.focus();
    fireEvent.click(opener);
    const dialog = await screen.findByRole("dialog", { name: "Add a VST2/VST3 plugin" });
    expect(document.activeElement).toBe(within(dialog).getByRole("textbox", { name: "Plugin folder" }));
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add a VST2/VST3 plugin" })).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(opener));
    expect(screen.queryByText(/added but not loaded yet/i)).toBeNull();
  });

  it("disables the plugin shelf entry while the backend is disconnected", async () => {
    await renderReady(<App />);
    expect((screen.getByRole("button", { name: "Plugin (VST2/VST3)" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("clears stale plugin inspection when selecting another scan result", async () => {
    let scanCount = 0;
    const backend = {
      ...connectedPreviewBackend(),
      scanPlugins: async () => {
        scanCount += 1;
        if (scanCount > 1) throw new Error("refresh failed");
        return {
          directory: "C:\\Plugins",
          entries: [
            { path: "C:\\Plugins\\one.dll", identity: null, error: "first", errorCode: "io" as const },
            { path: "C:\\Plugins\\two.dll", identity: null, error: "second", errorCode: "io" as const },
          ],
        };
      },
      inspectPlugin: vi.fn(async (path: string) => ({
        path,
        identity: null,
        error: `inspected ${path}`,
        errorCode: "io" as const,
      })),
    };
    await renderReady(<App backend={backend} />);
    await openSettingsPage("Plug-ins");
    fireEvent.change(await screen.findByRole("textbox", { name: "Plugin folder" }), {
      target: { value: "C:\\Plugins" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Scan directory" }));
    const selections = await screen.findAllByRole("button", { name: "Select for inspection" });
    fireEvent.click(selections[0]);
    fireEvent.click(screen.getByRole("button", { name: "Inspect path" }));
    expect(await screen.findByText(/inspected C:\\Plugins\\one\.dll/i)).toBeTruthy();
    fireEvent.click(screen.getAllByRole("button", { name: "Select for inspection" })[1]);
    expect(screen.queryByText(/inspected C:\\Plugins\\one\.dll/i)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Inspect path" }));
    expect(await screen.findByText(/inspected C:\\Plugins\\two\.dll/i)).toBeTruthy();
    fireEvent.change(screen.getByRole("textbox", { name: "Plugin file" }), {
      target: { value: "C:\\Plugins\\manual.dll" },
    });
    expect(screen.queryByText(/inspected C:\\Plugins\\two\.dll/i)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Scan directory" }));
    expect(screen.queryByText(/inspected C:\\Plugins\\two\.dll/i)).toBeNull();
    expect(await screen.findByText("Refresh failed.")).toBeTruthy();
    expect(screen.getAllByRole("button", { name: "Select for inspection" })).toHaveLength(2);
  });

  it("prevents duplicate plugin scans while the first scan is pending", async () => {
    let releaseScan!: (value: { directory: string; entries: never[] }) => void;
    const scanResult = new Promise<{ directory: string; entries: never[] }>((resolve) => {
      releaseScan = resolve;
    });
    const scanPlugins = vi.fn(() => scanResult);
    await renderReady(<App backend={{ ...connectedPreviewBackend(), scanPlugins }} />);
    await openSettingsPage("Plug-ins");
    fireEvent.change(await screen.findByRole("textbox", { name: "Plugin folder" }), {
      target: { value: "C:\\Plugins" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Scan directory" }));
    await screen.findByText("Scanning selected directory...");
    fireEvent.click(screen.getByRole("button", { name: "Scan directory" }));
    expect(scanPlugins).toHaveBeenCalledTimes(1);
    releaseScan({ directory: "C:\\Plugins", entries: [] });
    await waitFor(() => expect(screen.getByText(/Plugin scan completed\. Check the results/)).toBeTruthy());
  });

  it("does not publish a scan result after its directory is edited", async () => {
    let releaseScan!: (value: { directory: string; entries: never[] }) => void;
    const scanResult = new Promise<{ directory: string; entries: never[] }>((resolve) => {
      releaseScan = resolve;
    });
    const scanPlugins = vi.fn(() => scanResult);
    await renderReady(<App backend={{ ...connectedPreviewBackend(), scanPlugins }} />);
    await openSettingsPage("Plug-ins");
    const directory = await screen.findByRole("textbox", { name: "Plugin folder" });
    fireEvent.change(directory, { target: { value: "C:\\Plugins\\old" } });
    fireEvent.click(screen.getByRole("button", { name: "Scan directory" }));
    await screen.findByText("Scanning selected directory...");
    fireEvent.change(directory, { target: { value: "C:\\Plugins\\new" } });
    releaseScan({ directory: "C:\\Plugins\\old", entries: [] });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByText(/Plugin scan completed\. Check the results/)).toBeNull();
  });

  it("returns exact IDs only for one active, unambiguous pair", async () => {
    const format = { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 };
    expect(
      findVbCableEndpointPair([
        {
          id: "capture-vb",
          name: "CABLE Output (VB-Audio Virtual Cable)",
          direction: "capture",
          state: "active",
          defaultRoles: [],
          format,
          periods: { default100ns: 100000, minimum100ns: 30000 },
        },
        {
          id: "render-vb",
          name: "CABLE Input (VB-Audio Virtual Cable)",
          direction: "render",
          state: "active",
          defaultRoles: [],
          format,
          periods: { default100ns: 100000, minimum100ns: 30000 },
        },
        {
          id: "inactive-vb",
          name: "CABLE Output (VB-Audio Virtual Cable)",
          direction: "capture",
          state: "unplugged",
          defaultRoles: [],
        },
      ]),
    ).toEqual({ captureEndpointId: "capture-vb", renderEndpointId: "render-vb" });
    expect(
      findVbCableCaptureEndpointId([
        {
          id: "capture-vb",
          name: "CABLE Output (VB-Audio Virtual Cable)",
          direction: "capture",
          state: "active",
          defaultRoles: [],
          format,
          periods: { default100ns: 100000, minimum100ns: 30000 },
        },
      ]),
    ).toBe("capture-vb");
    expect(
      findVbCableEndpointPair([
        {
          id: "duplicate",
          name: "CABLE Output (VB-Audio Virtual Cable)",
          direction: "capture",
          state: "active",
          defaultRoles: [],
          format,
          periods: { default100ns: 100000, minimum100ns: 30000 },
        },
      ]),
    ).toBeNull();
  });

  it("selects the detected pair without changing defaults or device state", async () => {
    const format = { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 };
    const devices = [
      {
        id: "capture-vb",
        name: "CABLE Output (VB-Audio Virtual Cable)",
        direction: "capture" as const,
        state: "active" as const,
        defaultRoles: [],
        format,
        periods: { default100ns: 100000, minimum100ns: 30000 },
      },
      {
        id: "render-vb",
        name: "CABLE Input (VB-Audio Virtual Cable)",
        direction: "render" as const,
        state: "active" as const,
        defaultRoles: [],
        format,
        periods: { default100ns: 100000, minimum100ns: 30000 },
      },
    ];
    await renderReady(<App backend={{ ...connectedPreviewBackend(), listDevices: async () => devices }} />);
    openTab("Status");
    const button = await screen.findByRole("button", { name: "Select VB-Cable loopback pair" });
    expect(button).toHaveProperty("disabled", false);
    fireEvent.click(button);
    await waitFor(() =>
      expect((screen.getByRole("combobox", { name: "Native capture endpoint" }) as HTMLSelectElement).value).toBe(
        "capture-vb",
      ),
    );
    expect((screen.getByRole("combobox", { name: "Native render endpoint" }) as HTMLSelectElement).value).toBe(
      "render-vb",
    );
    expect(screen.getAllByRole("option", { name: /Stereo · 2 channels.*48 kHz.*CABLE Input/ })).toHaveLength(2);
    expect(JSON.parse(window.localStorage.getItem("audiorouter.ui.endpoint-binding.demo-session") ?? "null")).toEqual({
      captureEndpointId: "capture-vb",
      renderEndpointId: "render-vb",
    });
    expect(
      screen.getByText("VB-Cable pair selected. Review the graph, then prepare and start the session."),
    ).toBeTruthy();
  });

  it("selects VB-Cable capture without silently selecting a render monitor", async () => {
    const format = { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 };
    const devices = [
      {
        id: "capture-vb",
        name: "CABLE Output (VB-Audio Virtual Cable)",
        direction: "capture" as const,
        state: "active" as const,
        defaultRoles: [],
        format,
        periods: { default100ns: 100000, minimum100ns: 30000 },
      },
      {
        id: "render-monitor",
        name: "Headphones",
        direction: "render" as const,
        state: "active" as const,
        defaultRoles: ["console" as const],
        format,
        periods: { default100ns: 100000, minimum100ns: 30000 },
      },
    ];
    await renderReady(<App backend={{ ...connectedPreviewBackend(), listDevices: async () => devices }} />);
    openTab("Status");
    fireEvent.click(await screen.findByRole("button", { name: "Select VB-Cable capture" }));
    await waitFor(() =>
      expect((screen.getByRole("combobox", { name: "Native capture endpoint" }) as HTMLSelectElement).value).toBe(
        "capture-vb",
      ),
    );
    expect((screen.getByRole("combobox", { name: "Native render endpoint" }) as HTMLSelectElement).value).toBe("");
    expect(
      screen.getByText(
        "VB-Cable capture selected. Choose the physical render output, then prepare and start the session.",
      ),
    ).toBeTruthy();
  });

  it("keeps a physical render ownership failure actionable", async () => {
    const format = { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 };
    const devices = [
      {
        id: "capture-vb",
        name: "CABLE Output (VB-Audio Virtual Cable)",
        direction: "capture" as const,
        state: "active" as const,
        defaultRoles: [],
        format,
        periods: { default100ns: 100000, minimum100ns: 30000 },
      },
      {
        id: "render-focusrite",
        name: "Speakers (Focusrite USB Audio)",
        direction: "render" as const,
        state: "active" as const,
        defaultRoles: ["console" as const],
        format,
        periods: { default100ns: 100000, minimum100ns: 30000 },
      },
    ];
    const prepareNativeEndpoint = vi.fn(async () => {
      throw new AudioRouterRpcError({
        code: -32010,
        message: "IAudioClient::Initialize(render) failed.",
        data: {
          code: "deviceInUse",
          fieldPath: null,
          resourceIds: ["render-focusrite"],
          retryable: true,
          remediation: "Identify the owning stream, select another endpoint, or close it and retry.",
          hresult: 0x8889000a,
        },
      });
    });
    await renderReady(
      <App backend={{ ...connectedPreviewBackend(), listDevices: async () => devices, prepareNativeEndpoint }} />,
    );
    openTab("Status");
    fireEvent.click(await screen.findByRole("button", { name: "Select VB-Cable capture" }));
    fireEvent.change(screen.getByRole("combobox", { name: "Native render endpoint" }), {
      target: { value: "render-focusrite" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Prepare native endpoints" }));
    await waitFor(() =>
      expect(prepareNativeEndpoint).toHaveBeenCalledWith("demo-session", "capture-vb", "render-focusrite"),
    );
    expect(await screen.findByText(/selected audio device is in use by another application/i)).toBeTruthy();
    expect(
      screen.getByText(/choose a different device in the Properties of the output tool, or release this exact device/i),
    ).toBeTruthy();
  });

  it("detaches a stopped native worker before deliberate endpoint replacement", async () => {
    const detachNativeEndpoint = vi.fn(async () => ({ sessionId: "demo-session", state: "detached" as const }));
    await renderReady(<App backend={{ ...connectedPreviewBackend(), detachNativeEndpoint }} />);
    openTab("Status");
    fireEvent.click(await screen.findByRole("button", { name: "Detach stopped worker" }));
    await waitFor(() => expect(detachNativeEndpoint).toHaveBeenCalledWith("demo-session"));
    expect(await screen.findByText(/Native worker detached; select new endpoints/i)).toBeTruthy();
  });

  it("offers explicit exact endpoint rebinding while stopped", async () => {
    const format = { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 };
    const devices = [
      {
        id: "capture-vb",
        name: "CABLE Output (VB-Audio Virtual Cable)",
        direction: "capture" as const,
        state: "active" as const,
        defaultRoles: [],
        format,
        periods: { default100ns: 100000, minimum100ns: 30000 },
      },
      {
        id: "render-vb",
        name: "CABLE Input (VB-Audio Virtual Cable)",
        direction: "render" as const,
        state: "active" as const,
        defaultRoles: [],
        format,
        periods: { default100ns: 100000, minimum100ns: 30000 },
      },
    ];
    const rebindNativeEndpoint = vi.fn(async () => ({
      sessionId: "demo-session",
      state: "configured-stopped" as const,
      captureEndpointId: "capture-vb",
      renderEndpointId: "render-vb",
    }));
    await renderReady(
      <App backend={{ ...connectedPreviewBackend(), listDevices: async () => devices, rebindNativeEndpoint }} />,
    );
    openTab("Status");
    fireEvent.click(await screen.findByRole("button", { name: "Select VB-Cable loopback pair" }));
    fireEvent.click(screen.getByRole("button", { name: "Rebind exact endpoints" }));
    await waitFor(() => expect(rebindNativeEndpoint).toHaveBeenCalledWith("demo-session", "capture-vb", "render-vb"));
    expect(await screen.findByText(/Rebound configured-stopped; start the session/i)).toBeTruthy();
  });

  it("prevents duplicate native endpoint preparation while the first request is pending", async () => {
    const format = { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 };
    const devices = [
      {
        id: "capture-vb",
        name: "CABLE Output (VB-Audio Virtual Cable)",
        direction: "capture" as const,
        state: "active" as const,
        defaultRoles: [],
        format,
        periods: { default100ns: 100000, minimum100ns: 30000 },
      },
      {
        id: "render-vb",
        name: "CABLE Input (VB-Audio Virtual Cable)",
        direction: "render" as const,
        state: "active" as const,
        defaultRoles: [],
        format,
        periods: { default100ns: 100000, minimum100ns: 30000 },
      },
    ];
    let releasePrepare!: (value: {
      sessionId: string;
      state: "configured-stopped";
      captureEndpointId: string;
      renderEndpointId: string;
    }) => void;
    const result = new Promise<{
      sessionId: string;
      state: "configured-stopped";
      captureEndpointId: string;
      renderEndpointId: string;
    }>((resolve) => {
      releasePrepare = resolve;
    });
    const prepareNativeEndpoint = vi.fn(() => result);
    await renderReady(
      <App backend={{ ...connectedPreviewBackend(), listDevices: async () => devices, prepareNativeEndpoint }} />,
    );
    openTab("Status");
    fireEvent.click(await screen.findByRole("button", { name: "Select VB-Cable loopback pair" }));
    fireEvent.click(screen.getByRole("button", { name: "Prepare native endpoints" }));
    await screen.findByText("Preparing exact endpoints in stopped state...");
    fireEvent.click(screen.getByRole("button", { name: "Prepare native endpoints" }));
    expect(prepareNativeEndpoint).toHaveBeenCalledTimes(1);
    releasePrepare({
      sessionId: "demo-session",
      state: "configured-stopped",
      captureEndpointId: "capture-vb",
      renderEndpointId: "render-vb",
    });
    await waitFor(() => expect(screen.getByText(/Prepared configured-stopped/)).toBeTruthy());
  });
});

describe("committed history and client authorization", () => {
  it("lists known clients and authorizes a new one", async () => {
    let clients = [{ clientId: "cli-1", role: "operator", revoked: false, allowRecording: false }];
    const listClients = vi.fn(async () => clients);
    const authorizeClient = vi.fn(
      async (clientId: string, role: "observer" | "editor" | "operator", _key: string, allowRecording?: boolean) => {
        clients = [...clients, { clientId, role, revoked: false, allowRecording: allowRecording === true }];
        return { clientId, role, revoked: false as const, allowRecording: allowRecording === true };
      },
    );
    await renderReady(<App backend={{ ...connectedPreviewBackend(), listClients, authorizeClient }} />);
    await openSettingsPage("Connected clients");
    expect(await screen.findByText("cli-1")).toBeTruthy();
    const recordBox = screen.getByRole("checkbox", { name: "Also allow recordings" }) as HTMLInputElement;
    // A1: recording control is off unless the user ticks it.
    expect(recordBox.checked).toBe(false);
    fireEvent.change(screen.getByLabelText("New client ID"), { target: { value: "mcp-2" } });
    fireEvent.change(screen.getByLabelText("New client role"), { target: { value: "editor" } });
    fireEvent.click(screen.getByRole("button", { name: "Authorize client" }));
    await waitFor(() =>
      expect(authorizeClient).toHaveBeenCalledWith("mcp-2", "editor", expect.any(String), false, null),
    );
    expect(await screen.findByText("mcp-2")).toBeTruthy();
    expect(await screen.findByText(/Authorized mcp-2 as editor\.$/)).toBeTruthy();

    fireEvent.change(screen.getByLabelText("New client ID"), { target: { value: "mcp-3" } });
    fireEvent.change(screen.getByLabelText("New client role"), { target: { value: "editor" } });
    fireEvent.click(recordBox);
    fireEvent.click(screen.getByRole("button", { name: "Authorize client" }));
    await waitFor(() =>
      expect(authorizeClient).toHaveBeenCalledWith("mcp-3", "editor", expect.any(String), true, null),
    );
    expect(await screen.findByText(/It can also start and stop recordings/)).toBeTruthy();
    expect(await screen.findByText(/may record/)).toBeTruthy();
    // The box resets after each authorization.
    expect(recordBox.checked).toBe(false);
  });

  it("revokes a known client", async () => {
    let clients = [{ clientId: "cli-1", role: "operator", revoked: false, allowRecording: true }];
    const listClients = vi.fn(async () => clients);
    const revokeClient = vi.fn(async (clientId: string) => {
      clients = clients.map((client) => (client.clientId === clientId ? { ...client, revoked: true } : client));
      return { clientId, revoked: true as const, changed: true };
    });
    await renderReady(<App backend={{ ...connectedPreviewBackend(), listClients, revokeClient }} />);
    await openSettingsPage("Connected clients");
    await screen.findByText("cli-1");
    const id = screen.getByLabelText("New client ID") as HTMLInputElement;
    const role = screen.getByLabelText("New client role") as HTMLSelectElement;
    const record = screen.getByRole("checkbox", { name: "Also allow recordings" }) as HTMLInputElement;
    fireEvent.change(id, { target: { value: "cli-1" } });
    expect(role.value).toBe("operator");
    expect(record.checked).toBe(true);
    fireEvent.change(id, { target: { value: "a-new-client" } });
    expect(role.value).toBe("observer");
    expect(record.checked).toBe(false);
    fireEvent.change(id, { target: { value: "cli-1" } });
    fireEvent.click(await screen.findByRole("button", { name: "Revoke" }));
    await waitFor(() => expect(revokeClient).toHaveBeenCalledWith("cli-1", expect.any(String)));
    expect(await screen.findByText(/Revoked cli-1/)).toBeTruthy();
    expect(await screen.findByText(/revoked/)).toBeTruthy();
    await waitFor(() => expect(role.value).toBe("observer"));
    expect(record.checked).toBe(false);
  });

  it("keeps authorization disabled when a present client row has no version", async () => {
    const listClients = vi.fn(async () => [
      { clientId: "old-client", role: "editor", revoked: false, allowRecording: false },
    ]);
    const authorizeClient = vi.fn();
    await renderReady(<App backend={{ ...connectedPreviewBackend(), listClients, authorizeClient }} />);
    await openSettingsPage("Connected clients");
    await screen.findByText("old-client");
    expect(listClients).toHaveBeenCalledWith({ includeEnrollmentVersion: true });
    fireEvent.change(screen.getByLabelText("New client ID"), { target: { value: "old-client" } });
    const submit = screen.getByRole<HTMLButtonElement>("button", { name: "Authorize client" });
    expect(submit.disabled).toBe(true);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Revoke" }).disabled).toBe(false);
    fireEvent.click(submit);
    expect(authorizeClient).not.toHaveBeenCalled();
  });

  it("does not treat a legacy server rejecting versioned listing as an empty inventory", async () => {
    const listClients = vi.fn(async (params?: { includeEnrollmentVersion?: boolean }) => {
      if (params?.includeEnrollmentVersion) {
        throw new AudioRouterRpcError({ code: -32602, message: "unknown parameter: includeEnrollmentVersion" });
      }
      return [];
    });
    const authorizeClient = vi.fn();
    await renderReady(<App backend={{ ...connectedPreviewBackend(), listClients, authorizeClient }} />);
    await openSettingsPage("Connected clients");
    await waitFor(() => expect(listClients).toHaveBeenCalledExactlyOnceWith({ includeEnrollmentVersion: true }));
    const id = screen.getByLabelText<HTMLInputElement>("New client ID");
    const submit = screen.getByRole<HTMLButtonElement>("button", { name: "Authorize client" });
    expect(id.disabled).toBe(true);
    expect(submit.disabled).toBe(true);
    fireEvent.click(submit);
    expect(authorizeClient).not.toHaveBeenCalled();
  });

  it("reloads a stale permission form for review before authorizing again", async () => {
    const revoked = {
      clientId: "studio-agent",
      role: "operator",
      revoked: true,
      allowRecording: false,
      enrollmentVersion: "revoked-version",
    };
    const renewed = { ...revoked, revoked: false, allowRecording: true, enrollmentVersion: "renewed-version" };
    let resolveReload!: (value: (typeof revoked)[]) => void;
    const listClients = vi
      .fn()
      .mockResolvedValueOnce([revoked])
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveReload = resolve;
          }),
      )
      .mockResolvedValue([renewed]);
    const authorizeClient = vi
      .fn()
      .mockRejectedValueOnce(
        new AudioRouterRpcError({
          code: -32001,
          message: "Enrollment changed",
          data: {
            code: "revisionConflict",
            fieldPath: null,
            resourceIds: [],
            retryable: false,
            remediation: "Read the latest grant.",
          },
        }),
      )
      .mockResolvedValue(renewed);
    await renderReady(<App backend={{ ...connectedPreviewBackend(), listClients, authorizeClient }} />);
    await openSettingsPage("Connected clients");
    await screen.findByText("studio-agent");
    const id = screen.getByLabelText<HTMLInputElement>("New client ID");
    const role = screen.getByLabelText<HTMLSelectElement>("New client role");
    const records = screen.getByRole<HTMLInputElement>("checkbox", { name: "Also allow recordings" });
    const submit = screen.getByRole<HTMLButtonElement>("button", { name: "Authorize client" });
    fireEvent.change(id, { target: { value: "studio-agent" } });
    expect(role.value).toBe("observer");
    expect(records.checked).toBe(false);
    fireEvent.change(role, { target: { value: "editor" } });
    fireEvent.click(submit);
    await waitFor(() => expect(listClients).toHaveBeenCalledTimes(2));
    expect(submit.disabled).toBe(true);
    expect(authorizeClient).toHaveBeenCalledExactlyOnceWith(
      "studio-agent",
      "editor",
      expect.any(String),
      false,
      "revoked-version",
    );
    resolveReload([renewed]);
    expect(await screen.findByText(/Permissions changed elsewhere/)).toBeTruthy();
    expect(id.value).toBe("studio-agent");
    expect(role.value).toBe("operator");
    expect(records.checked).toBe(true);
    expect(authorizeClient).toHaveBeenCalledTimes(1);
    fireEvent.change(role, { target: { value: "editor" } });
    fireEvent.click(submit);
    await waitFor(() =>
      expect(authorizeClient).toHaveBeenLastCalledWith(
        "studio-agent",
        "editor",
        expect.any(String),
        true,
        "renewed-version",
      ),
    );
  });
});

describe("keyboard connection dialog", () => {
  it("adds a real processor draft through the canvas drag-and-drop shelf", async () => {
    await renderReady(<App backend={connectedPreviewBackend()} />);
    const dropSource = await findTool(/^Gain$/);
    const canvas = screen.getByLabelText("Signal-flow graph");
    const values = new Map<string, string>();
    const dataTransfer = {
      types: ["application/x-audiorouter-library-kind"],
      effectAllowed: "copy",
      setData: (type: string, value: string) => values.set(type, value),
      getData: (type: string) => values.get(type) ?? "",
    };
    fireEvent.dragStart(dropSource, { dataTransfer });
    fireEvent.drop(canvas, { dataTransfer, clientX: 240, clientY: 180 });
    await waitFor(() => expect(screen.getByText("Gain 1 added. Save to keep it.")).toBeTruthy());
    expect(JSON.parse(window.localStorage.getItem("audiorouter.ui.layout.demo-session") ?? "null")).toMatchObject({
      "gain-1": { x: 0, y: 0 },
    });
  });

  it("accepts the plain-text fallback used by native WebView drops", async () => {
    await renderReady(<App backend={connectedPreviewBackend()} />);
    const dropSource = await findTool(/^Test Signal$/);
    const canvas = screen.getByLabelText("Signal-flow graph");
    const dataTransfer = {
      types: [],
      effectAllowed: "copy",
      setData: vi.fn(),
      getData: (type: string) => (type === "text/plain" ? "testSignal" : ""),
    };
    fireEvent.dragStart(dropSource, { dataTransfer });
    fireEvent.dragOver(canvas, { dataTransfer });
    fireEvent.drop(canvas, { dataTransfer, clientX: 240, clientY: 180 });
    await waitFor(() => expect(screen.getByText("Test Signal 1 added. Save to keep it.")).toBeTruthy());
  });

  it.each([
    ["Input device", "physicalInput", "Input device 1"],
    ["Output device", "physicalOutput", "Output device 1"],
    ["Recorder", "recorder", "Recorder 1"],
  ])("routes the actual App draft adapter for %s shelf drops", async (label, kind, insertedName) => {
    await renderReady(<App backend={connectedPreviewBackend()} />);
    const dropSource = await findTool(label);
    const canvas = screen.getByLabelText("Signal-flow graph");
    const values = new Map<string, string>();
    const dataTransfer = {
      types: ["application/x-audiorouter-library-kind"],
      effectAllowed: "copy",
      setData: (type: string, value: string) => values.set(type, value),
      getData: (type: string) => values.get(type) ?? "",
    };
    fireEvent.dragStart(dropSource, { dataTransfer });
    fireEvent.drop(canvas, { dataTransfer, clientX: 240, clientY: 180 });
    await waitFor(() => expect(screen.getByText(`${insertedName} added. Save to keep it.`)).toBeTruthy());
  });

  it("keeps cable nodes unavailable until the cable status reports installed cables", async () => {
    await renderReady(<App backend={connectedPreviewBackend()} />);
    expect(await screen.findByRole("button", { name: "Cable output" })).toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Cable input" })).toHaveProperty("disabled", true);
  });

  it("rejects canvas library drops while disconnected", async () => {
    await renderReady(<App backend={createDisconnectedBackend()} />);
    const dropSource = await findTool(/^Gain$/);
    expect(dropSource).toHaveProperty("disabled", true);
    const canvas = screen.getByLabelText("Signal-flow graph");
    const dataTransfer = {
      types: ["application/x-audiorouter-library-kind"],
      setData: vi.fn(),
      getData: (type: string) => (type === "application/x-audiorouter-library-kind" ? "gain" : ""),
    };
    fireEvent.drop(canvas, { dataTransfer });
    expect(screen.queryByText("Gain 1 added. Save to keep it.")).toBeNull();
    expect(await screen.findByText("Reconnect to AudioRouter before editing the route.")).toBeTruthy();
  });

  it("binds only explicitly selected active endpoints and preserves the no-defaults boundary", async () => {
    const capture = {
      id: "capture-active",
      name: "Active capture",
      direction: "capture" as const,
      state: "active" as const,
      defaultRoles: [],
      format: { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 },
      periods: { default100ns: 100000, minimum100ns: 30000 },
    };
    const renderDevice = { ...capture, id: "render-active", name: "Active render", direction: "render" as const };
    const inactive = {
      id: "capture-inactive",
      name: "Inactive capture",
      direction: "capture" as const,
      state: "unplugged" as const,
      defaultRoles: [],
    };
    const prepareNativeEndpoint = vi.fn(
      async (sessionId: string, captureEndpointId: string, renderEndpointId: string) => ({
        sessionId,
        state: "configured-stopped" as const,
        captureEndpointId,
        renderEndpointId,
      }),
    );
    const startSession = vi.fn(async () => ({
      sessionId: "demo-session",
      state: "running" as const,
      runtime: "fake" as const,
      generation: 1,
    }));
    const backend = {
      ...connectedPreviewBackend(),
      listDevices: async () => [inactive, capture, renderDevice],
      prepareNativeEndpoint,
      prepareNativePaths: async (sessionId: string) => ({
        sessionId,
        state: "configured-stopped" as const,
        worker: "endpoint" as const,
        prepared: true,
      }),
      startSession,
      refreshDiagnostics: preparedDiagnostics,
    };

    await renderReady(<App backend={backend} />);
    openTab("Status");

    const endpointPanel = screen.getByRole("region", { name: "Endpoint binding" });
    const captureSelect = await screen.findByRole("combobox", { name: "Native capture endpoint" });
    const renderSelect = screen.getByRole("combobox", { name: "Native render endpoint" });
    expect(within(captureSelect).queryByRole("option", { name: /Inactive capture/ })).toBeNull();
    fireEvent.change(captureSelect, { target: { value: "capture-active" } });
    fireEvent.change(renderSelect, { target: { value: "render-active" } });
    expect((captureSelect as HTMLSelectElement).value).toBe("capture-active");
    expect((renderSelect as HTMLSelectElement).value).toBe("render-active");

    fireEvent.click(screen.getByRole("button", { name: "Prepare native endpoints" }));
    await waitFor(() =>
      expect(prepareNativeEndpoint).toHaveBeenCalledWith("demo-session", "capture-active", "render-active"),
    );
    expect(await screen.findByText("Prepared configured-stopped; start the session to activate audio.")).toBeTruthy();
    expect(screen.getByText(/Endpoint defaults, volume, and mute are never changed/)).toBeTruthy();
    fireEvent.click(within(endpointPanel).getByRole("button", { name: "Start session" }));
    await waitFor(() => expect(startSession).toHaveBeenCalledWith("demo-session", expect.any(String)));
  });

  it("sends the deliberate multi-input source order to the backend", async () => {
    const makeCapture = (id: string, name: string) => ({
      id,
      name,
      direction: "capture" as const,
      state: "active" as const,
      defaultRoles: [],
      format: { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 },
      periods: { default100ns: 100000, minimum100ns: 30000 },
    });
    const prepareNativeMultiInputs = vi.fn(
      async (
        sessionId: string,
        generation: number,
        sources: import("@audiorouter/contracts").NativeMultiInputSourceBinding[],
      ) => ({
        sessionId,
        generation,
        state: "configured-stopped" as const,
        sources: sources.map((source) =>
          source.kind === "physical"
            ? { kind: "physical" as const, endpointId: source.endpointId }
            : source.kind === "generated"
              ? { kind: "generated" as const }
              : { kind: "application" as const, processId: source.processId, executable: source.executable },
        ),
        sourceNodeIds: sources.map((_, index) => `source-${index}`),
        branchNodeIds: ["output"],
      }),
    );
    const backend = {
      ...connectedPreviewBackend(),
      listDevices: async () => [
        makeCapture("capture-first", "First"),
        makeCapture("capture-second", "Second"),
        makeCapture("capture-third", "Third"),
      ],
      prepareNativeMultiInputs,
    };
    await renderReady(<App backend={backend} />);
    openTab("Status");
    const captureSelect = await screen.findByRole("listbox", { name: "Native multi-input capture endpoints" });
    const options = within(captureSelect).getAllByRole("option") as HTMLOptionElement[];
    options[0].selected = true;
    options[1].selected = true;
    fireEvent.change(captureSelect);
    fireEvent.click(await screen.findByRole("button", { name: "Move capture-second up" }));
    fireEvent.click(screen.getByRole("button", { name: "Prepare stopped multi-input" }));
    await waitFor(() =>
      expect(prepareNativeMultiInputs).toHaveBeenCalledWith("demo-session", 1, [
        { kind: "physical", endpointId: "capture-second" },
        { kind: "physical", endpointId: "capture-first" },
      ]),
    );
  });

  it("mixes a physical capture endpoint with an enabled application-capture node into one multi-input binding list", async () => {
    const makeCapture = (id: string, name: string) => ({
      id,
      name,
      direction: "capture" as const,
      state: "active" as const,
      defaultRoles: [],
      format: { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 },
      periods: { default100ns: 100000, minimum100ns: 30000 },
    });
    const prepareNativeMultiInputs = vi.fn(
      async (
        sessionId: string,
        generation: number,
        sources: import("@audiorouter/contracts").NativeMultiInputSourceBinding[],
      ) => ({
        sessionId,
        generation,
        state: "configured-stopped" as const,
        sources: sources.map((source) =>
          source.kind === "physical"
            ? { kind: "physical" as const, endpointId: source.endpointId }
            : source.kind === "generated"
              ? { kind: "generated" as const }
              : { kind: "application" as const, processId: source.processId, executable: source.executable },
        ),
        sourceNodeIds: sources.map((_, index) => `source-${index}`),
        branchNodeIds: ["output"],
      }),
    );
    const sessionWithApplicationNode = {
      ...demoSession,
      nodes: [
        ...demoSession.nodes,
        {
          id: "zoom-capture",
          kind: "applicationCapture" as const,
          typeVersion: 1 as const,
          name: "Zoom capture",
          enabled: true,
          bypass: false,
          parameters: {
            executable: "Zoom.exe",
            executablePath: "C:\\Zoom\\Zoom.exe",
            processPolicy: "selectedInstance",
            processId: 4242,
            creationTime100ns: "999999999",
          },
          ports: [{ name: "out", direction: "output" as const, channels: 2 as const }],
        },
      ],
    };
    const backend = {
      ...createDisconnectedBackend(sessionWithApplicationNode),
      connected: true,
      listDevices: async () => [makeCapture("capture-mic", "Microphone")],
      prepareNativeMultiInputs,
    };
    await renderReady(<App backend={backend} />);
    openTab("Status");

    const physicalSelect = await screen.findByRole("listbox", { name: "Native multi-input capture endpoints" });
    (within(physicalSelect).getAllByRole("option")[0] as HTMLOptionElement).selected = true;
    fireEvent.change(physicalSelect);

    const applicationSelect = screen.getByRole("listbox", { name: "Native multi-input application sources" });
    const applicationOptions = await within(applicationSelect).findAllByRole("option");
    (applicationOptions[0] as HTMLOptionElement).selected = true;
    fireEvent.change(applicationSelect);

    fireEvent.click(screen.getByRole("button", { name: "Prepare stopped multi-input" }));
    await waitFor(() =>
      expect(prepareNativeMultiInputs).toHaveBeenCalledWith(demoSession.id, 1, [
        { kind: "physical", endpointId: "capture-mic" },
        {
          kind: "application",
          processId: 4242,
          executable: "Zoom.exe",
          executablePath: "C:\\Zoom\\Zoom.exe",
          creationTime100ns: "999999999",
          mode: "include",
        },
      ]),
    );
  });

  it("restores endpoint choices only when the exact IDs are still active", async () => {
    window.localStorage.setItem(
      "audiorouter.ui.endpoint-binding.demo-session",
      JSON.stringify({ captureEndpointId: "capture-saved", renderEndpointId: "render-saved" }),
    );
    const capture = {
      id: "capture-saved",
      name: "Saved capture",
      direction: "capture" as const,
      state: "active" as const,
      defaultRoles: [],
      format: { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 },
      periods: { default100ns: 100000, minimum100ns: 30000 },
    };
    const renderDevice = { ...capture, id: "render-saved", name: "Saved render", direction: "render" as const };
    const backend = { ...connectedPreviewBackend(), listDevices: async () => [capture, renderDevice] };
    await renderReady(<App backend={backend} />);
    openTab("Status");
    await waitFor(() =>
      expect((screen.getByRole("combobox", { name: "Native capture endpoint" }) as HTMLSelectElement).value).toBe(
        "capture-saved",
      ),
    );
    expect((screen.getByRole("combobox", { name: "Native render endpoint" }) as HTMLSelectElement).value).toBe(
      "render-saved",
    );
    window.localStorage.removeItem("audiorouter.ui.endpoint-binding.demo-session");
  });

  it("does not silently replace a missing saved endpoint binding", async () => {
    window.localStorage.setItem(
      "audiorouter.ui.endpoint-binding.demo-session",
      JSON.stringify({ captureEndpointId: "capture-gone", renderEndpointId: "render-gone" }),
    );
    const capture = {
      id: "capture-current",
      name: "Current capture",
      direction: "capture" as const,
      state: "active" as const,
      defaultRoles: [],
      format: { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 },
      periods: { default100ns: 100000, minimum100ns: 30000 },
    };
    const renderDevice = { ...capture, id: "render-current", name: "Current render", direction: "render" as const };
    const prepareNativeEndpoint = vi.fn(
      async (sessionId: string, captureEndpointId: string, renderEndpointId: string) => ({
        sessionId,
        state: "configured-stopped" as const,
        captureEndpointId,
        renderEndpointId,
      }),
    );
    const backend = {
      ...connectedPreviewBackend(),
      listDevices: async () => [capture, renderDevice],
      prepareNativeEndpoint,
    };
    await renderReady(<App backend={backend} />);
    openTab("Status");
    const captureSelect = await screen.findByRole("combobox", { name: "Native capture endpoint" });
    const renderSelect = screen.getByRole("combobox", { name: "Native render endpoint" });
    await waitFor(() => expect((captureSelect as HTMLSelectElement).value).toBe(""));
    expect((renderSelect as HTMLSelectElement).value).toBe("");
    expect(screen.getByText("Saved capture endpoint is unavailable. Select a replacement deliberately.")).toBeTruthy();
    expect(screen.getByText("Saved render endpoint is unavailable. Select a replacement deliberately.")).toBeTruthy();
    fireEvent.change(captureSelect, { target: { value: "capture-current" } });
    fireEvent.change(renderSelect, { target: { value: "render-current" } });
    expect(JSON.parse(window.localStorage.getItem("audiorouter.ui.endpoint-binding.demo-session") ?? "null")).toEqual({
      captureEndpointId: "capture-current",
      renderEndpointId: "render-current",
    });
    fireEvent.click(screen.getByRole("button", { name: "Prepare native endpoints" }));
    await waitFor(() =>
      expect(prepareNativeEndpoint).toHaveBeenCalledWith("demo-session", "capture-current", "render-current"),
    );
    window.localStorage.removeItem("audiorouter.ui.endpoint-binding.demo-session");
  });

  it("opens with focus, wraps focus, retains validation errors, and restores focus", async () => {
    const backend = connectedPreviewBackend();
    await renderReady(<App backend={backend} />);

    const opener = screen.getByRole("button", { name: "Keyboard connection dialog" });
    opener.focus();
    fireEvent.click(opener);

    const dialog = await screen.findByRole("dialog", { name: "Keyboard connection" });
    const source = within(dialog).getByRole("combobox", { name: "Keyboard source output port" });
    expect(document.activeElement).toBe(source);

    const close = within(dialog).getByRole("button", { name: "Close keyboard connection dialog" });
    // The confirming button is last (decline first, as in every dialog), so it closes the Tab cycle.
    const add = within(dialog).getByRole("button", { name: "Add connection" });
    add.focus();
    fireEvent.keyDown(window, { key: "Tab" });
    expect(document.activeElement).toBe(close);
    close.focus();
    fireEvent.keyDown(window, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(add);

    fireEvent.click(add);
    expect(screen.getByRole("dialog", { name: "Keyboard connection" })).toBeTruthy();
    expect(screen.getByText("Choose an output and input port first.")).toBeTruthy();

    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Keyboard connection" })).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(opener));
  });

  it("closes after a valid draft connection", async () => {
    const backend = connectedPreviewBackend();
    await renderReady(<App backend={backend} />);

    fireEvent.click(screen.getByRole("button", { name: "Keyboard connection dialog" }));
    const dialog = await screen.findByRole("dialog", { name: "Keyboard connection" });
    fireEvent.change(within(dialog).getByRole("combobox", { name: "Keyboard source output port" }), {
      target: { value: "mic::out" },
    });
    fireEvent.change(within(dialog).getByRole("combobox", { name: "Keyboard destination input port" }), {
      target: { value: "voice::in" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "Add connection" }));

    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Keyboard connection" })).toBeNull());
    expect(screen.getByText("Connection added. Save to keep it.")).toBeTruthy();
  });

  it("plans a keyboard-created connection through the graph backend", async () => {
    const planGraph = vi.fn(async (candidate: typeof demoSession) => ({
      planId: "connection-plan",
      baseRevision: candidate.revision,
      expiresInMs: 30_000,
      diff: [],
      affectedDestinations: [],
      warnings: [],
      requiredScopes: ["graphWrite"],
    }));
    const commitGraph = vi.fn(async () => ({ sessionId: demoSession.id, revision: demoSession.revision + 1 }));
    await renderReady(<App backend={{ ...connectedPreviewBackend(), planGraph, commitGraph }} />);

    fireEvent.click(screen.getByRole("button", { name: "Keyboard connection dialog" }));
    const dialog = await screen.findByRole("dialog", { name: "Keyboard connection" });
    fireEvent.change(within(dialog).getByRole("combobox", { name: "Keyboard source output port" }), {
      target: { value: "mic::out" },
    });
    fireEvent.change(within(dialog).getByRole("combobox", { name: "Keyboard destination input port" }), {
      target: { value: "voice::in" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "Add connection" }));
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));

    await waitFor(() =>
      expect(commitGraph).toHaveBeenCalledWith("connection-plan", demoSession.revision, expect.any(String)),
    );
    expect(planGraph).toHaveBeenCalledWith(
      expect.objectContaining({
        edges: expect.arrayContaining([
          expect.objectContaining({
            sourceNode: "mic",
            sourcePort: "out",
            destinationNode: "voice",
            destinationPort: "in",
          }),
        ]),
      }),
    );
  });

  it("renders named canvas handles for connected graph editing", async () => {
    await renderReady(<App backend={connectedPreviewBackend()} />);

    expect(await screen.findByLabelText("Microphone out output")).toBeTruthy();
    expect(await screen.findByLabelText("Voice gain in input")).toBeTruthy();
  });

  it("renders the read-only persisted recovery checkpoint panel", async () => {
    const backend = {
      ...createDisconnectedBackend(),
      connected: true,
      listRecordingRecovery: async () => ({
        items: [{ recordingId: "take-recovery", status: "invalid" as const }],
        nextCursor: null,
      }),
    };
    await renderReady(<App backend={backend} />);
    openTab("Status");
    expect(await screen.findByRole("heading", { name: "Recovery checkpoints" })).toBeTruthy();
    expect(await screen.findByText("take-recovery")).toBeTruthy();
    expect(await screen.findByText(/invalid/)).toBeTruthy();
    expect(
      screen.getByText(
        "This list is read-only. Recovery inspection does not open, repair, play, or delete audio files.",
      ),
    ).toBeTruthy();
  });

  it("keeps the newest recording inspection result when responses arrive out of order", async () => {
    const recording: RecordingRow = {
      id: "inspection-take",
      sessionId: demoSession.id,
      recorderId: "recorder-1",
      path: "C:\\Audio\\inspection.wav",
      format: "wav",
      channels: 2,
      sampleRate: 48000,
      frames: 480,
      fileBytes: 1000,
      startTime: "2026-09-14T01:00:00Z",
      state: "completed",
      missing: false,
      title: null,
      artist: null,
      comment: null,
      dither: true,
      conversion: "targetSampleRate=48000;channels=2;format=wav",
    };
    let releaseOld!: (value: { preview: { status: string } }) => void;
    const oldResult = new Promise<{ preview: { status: string } }>((resolve) => {
      releaseOld = resolve;
    });
    const previewRecording = vi
      .fn()
      .mockReturnValueOnce(oldResult)
      .mockResolvedValueOnce({ preview: { status: "new" } });
    const backend = { ...connectedPreviewBackend(), listRecordings: async () => [recording], previewRecording };
    await renderReady(<App backend={backend} />);
    openTab("Recording");
    const previewButtons = await screen.findAllByRole("button", { name: "Preview" });
    fireEvent.click(previewButtons[0]);
    fireEvent.click(previewButtons[0]);
    expect(await screen.findByText("new recording preview loaded.")).toBeTruthy();
    releaseOld({ preview: { status: "old" } });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByText("old recording preview loaded.")).toBeNull();
  });

  it("exposes revisioned virtual-route editing in the connected UI", async () => {
    const replaceVirtualRoutes = vi.fn(async (baseRevision: number, routes: unknown[]) => ({
      state: "applied" as const,
      revision: baseRevision + 1,
      routes: routes as [],
    }));
    const backend = {
      ...createDisconnectedBackend(),
      connected: true,
      listVirtualRoutes: async () => ({ revision: 2, routes: [] }),
      replaceVirtualRoutes,
    };
    await renderReady(<App backend={backend} />);
    openTab("Status");
    expect(await screen.findByRole("heading", { name: "Virtual-bus routes" })).toBeTruthy();
    // The panel mounts with the tab; its revision arrives with the route list.
    await waitFor(() =>
      expect((screen.getByRole("textbox", { name: "Virtual-route base revision" }) as HTMLInputElement).value).toBe(
        "2",
      ),
    );
    fireEvent.click(screen.getByRole("button", { name: "Replace routes" }));
    await waitFor(() => expect(replaceVirtualRoutes).toHaveBeenCalledWith(2, [], expect.any(String)));
    expect(await screen.findByText("Virtual routes applied at revision 3.")).toBeTruthy();
  });

  // The backend now answers a stale virtual-route baseRevision with
  // `revisionConflict` (it was a malformed-request error); the panel must say
  // another save won and keep what the user typed.
  it("explains a virtual-route revision conflict and keeps the typed edit", async () => {
    const replaceVirtualRoutes = vi.fn(async () => {
      throw new AudioRouterRpcError({
        code: -32010,
        message: "Store(RevisionConflict { expected: 2, actual: 5 })",
        data: {
          code: "revisionConflict",
          fieldPath: null,
          resourceIds: [],
          retryable: true,
          remediation: "read the latest session revision and create a new plan",
        },
      });
    });
    const backend = {
      ...createDisconnectedBackend(),
      connected: true,
      listVirtualRoutes: async () => ({ revision: 2, routes: [] }),
      replaceVirtualRoutes,
    };
    await renderReady(<App backend={backend} />);
    openTab("Status");
    const revision = (await screen.findByRole("textbox", {
      name: "Virtual-route base revision",
    })) as HTMLInputElement;
    await waitFor(() => expect(revision.value).toBe("2"));
    fireEvent.click(screen.getByRole("button", { name: "Replace routes" }));
    await waitFor(() => expect(replaceVirtualRoutes).toHaveBeenCalledTimes(1));
    expect(await screen.findByText(/Another save changed this route, so your save was not applied/)).toBeTruthy();
    expect(revision.value).toBe("2");
  });

  it("refreshes virtual-route inventory when the same backend reconnects", async () => {
    const listVirtualRoutes = vi.fn(async () => ({ revision: 4, routes: [] }));
    const backend = { ...createDisconnectedBackend(), connected: false, listVirtualRoutes };
    const { rerender } = await renderReady(<App backend={backend} />);
    openTab("Status");
    await waitFor(() => expect(listVirtualRoutes).toHaveBeenCalledTimes(0));
    backend.connected = true;
    rerender(<App backend={backend} />);
    await waitFor(() => expect(listVirtualRoutes).toHaveBeenCalledTimes(1));
    expect((screen.getByRole("textbox", { name: "Virtual-route base revision" }) as HTMLInputElement).value).toBe("4");
  });

  it("clears a virtual-device selection that disappears from inventory", async () => {
    const makeDevice = (id: string, name: string): VirtualDeviceInfo => ({
      id,
      name,
      driverInstanceId: null,
      direction: "bidirectional",
      channels: 2,
      enabled: true,
      availability: { status: "unavailable", reason: "managed driver unavailable" },
      endpointIds: { render: null, capture: null },
      capabilities: { render: false, capture: false, channels: 2 },
      privilege: "deviceAdministration",
      restartRequired: false,
      clientImpacts: [],
      leaseOwner: null,
    });
    const listVirtualDevices = vi
      .fn()
      .mockResolvedValueOnce([makeDevice("old-bus", "Old bus")])
      .mockResolvedValueOnce([makeDevice("new-bus", "New bus")]);
    const backend = { ...connectedPreviewBackend(), listVirtualDevices };
    await renderReady(<App backend={backend} />);
    openTab("Status");
    const panel = await screen.findByRole("region", { name: "Virtual-device lifecycle" });
    await waitFor(() => expect(listVirtualDevices).toHaveBeenCalledTimes(1));
    fireEvent.change(within(panel).getByRole("combobox", { name: "Virtual-device action" }), {
      target: { value: "rename" },
    });
    expect(
      (within(panel).getByRole("combobox", { name: "Existing virtual-device target" }) as HTMLSelectElement).value,
    ).toBe("old-bus");
    fireEvent.click(within(panel).getByRole("button", { name: "Refresh" }));
    await waitFor(() => expect(listVirtualDevices).toHaveBeenCalledTimes(2));
    expect(
      (within(panel).getByRole("combobox", { name: "Existing virtual-device target" }) as HTMLSelectElement).value,
    ).toBe("new-bus");
  });

  it("invalidates a virtual-device plan when inventory is refreshed", async () => {
    const backend = {
      ...connectedPreviewBackend(),
      listVirtualDevices: vi.fn(async () => []),
      planVirtualDevice: vi.fn(async () => ({
        planId: "virtual-plan",
        expiresInMs: 300000,
        operation: { action: "create" as const, id: "virtual-bus", name: "AudioRouter Bus" },
        availability: { status: "unavailable" as const, reason: "managed driver unavailable" },
        requiredScopes: ["deviceAdministration"],
        warnings: [],
      })),
    };
    await renderReady(<App backend={backend} />);
    openTab("Status");
    const panel = await screen.findByRole("region", { name: "Virtual-device lifecycle" });
    fireEvent.click(within(panel).getByRole("button", { name: "Plan create" }));
    expect(await within(panel).findByRole("button", { name: "Apply planned state" })).toBeTruthy();
    fireEvent.click(within(panel).getByRole("button", { name: "Refresh" }));
    await waitFor(() => expect(within(panel).queryByRole("button", { name: "Apply planned state" })).toBeNull());
  });

  it("forwards explicit managed-device provision and removal actions", async () => {
    const device: VirtualDeviceInfo = {
      id: "bus-1",
      name: "Bus 1",
      driverInstanceId: null,
      direction: "bidirectional",
      channels: 2,
      enabled: true,
      availability: { status: "unavailable", reason: "managed driver unavailable" },
      endpointIds: { render: null, capture: null },
      capabilities: { render: false, capture: false, channels: 2 },
      privilege: "deviceAdministration",
      restartRequired: false,
      clientImpacts: [],
      leaseOwner: null,
    };
    const provisionVirtualDevice = vi.fn(async () => ({
      operationId: "operation-1",
      state: "completed" as const,
      busId: device.id,
      driverInstanceId: "SWD\\AudioRouter\\bus-1",
      availability: { status: "unavailable" as const, reason: "requires M03 managed virtual driver" },
    }));
    const removeVirtualDevice = vi.fn(async () => ({
      operationId: "operation-2",
      state: "completed" as const,
      busId: device.id,
      driverInstanceId: null,
      availability: { status: "unavailable" as const, reason: "requires M03 managed virtual driver" },
    }));
    const backend = {
      ...connectedPreviewBackend(),
      listVirtualDevices: async () => [device],
      provisionVirtualDevice,
      removeVirtualDevice,
    };
    await renderReady(<App backend={backend} />);
    openTab("Status");
    const panel = await screen.findByRole("region", { name: "Virtual-device lifecycle" });
    fireEvent.change(within(panel).getByRole("textbox", { name: "Managed device instance ID" }), {
      target: { value: "bus-1" },
    });
    fireEvent.click(within(panel).getByRole("button", { name: "Provision managed device" }));
    await waitFor(() => expect(provisionVirtualDevice).toHaveBeenCalledWith("bus-1", "bus-1", expect.any(String)));
    fireEvent.click(within(panel).getByRole("button", { name: "Remove managed device" }));
    await waitFor(() => expect(removeVirtualDevice).toHaveBeenCalledWith("bus-1", expect.any(String)));
  });

  it("prevents duplicate virtual-route replacement while the first request is pending", async () => {
    let releaseReplace!: (value: { state: "applied"; revision: number; routes: never[] }) => void;
    const result = new Promise<{ state: "applied"; revision: number; routes: never[] }>((resolve) => {
      releaseReplace = resolve;
    });
    const replaceVirtualRoutes = vi.fn(() => result);
    const backend = {
      ...createDisconnectedBackend(),
      connected: true,
      listVirtualRoutes: async () => ({ revision: 2, routes: [] }),
      replaceVirtualRoutes,
    };
    await renderReady(<App backend={backend} />);
    openTab("Status");
    const panel = await screen.findByRole("region", { name: "Virtual-bus routes" });
    const replace = within(panel).getByRole("button", { name: "Replace routes" });
    fireEvent.click(replace);
    await waitFor(() => expect((replace as HTMLButtonElement).disabled).toBe(true));
    fireEvent.click(replace);
    expect(replaceVirtualRoutes).toHaveBeenCalledTimes(1);
    releaseReplace({ state: "applied", revision: 3, routes: [] });
    await waitFor(() => expect(within(panel).getByText("Virtual routes applied at revision 3.")).toBeTruthy());
  });

  it("prevents duplicate graph planning while the first request is pending", async () => {
    let releasePlan!: (value: {
      planId: string;
      baseRevision: number;
      expiresInMs: number;
      diff: never[];
      warnings: never[];
      affectedDestinations: string[];
      requiredScopes: string[];
    }) => void;
    const result = new Promise<{
      planId: string;
      baseRevision: number;
      expiresInMs: number;
      diff: never[];
      warnings: never[];
      affectedDestinations: string[];
      requiredScopes: string[];
    }>((resolve) => {
      releasePlan = resolve;
    });
    const planGraph = vi.fn(() => result);
    const commitGraph = vi.fn(async () => ({ sessionId: demoSession.id, revision: demoSession.revision + 1 }));
    await renderReady(<App backend={{ ...connectedPreviewBackend(), planGraph, commitGraph }} />);
    const plan = screen.getByRole("button", { name: "Save changes" });
    fireEvent.click(plan);
    await waitFor(() => expect(planGraph).toHaveBeenCalledTimes(1));
    fireEvent.click(plan);
    expect(planGraph).toHaveBeenCalledTimes(1);
    releasePlan({
      planId: "graph-plan",
      baseRevision: demoSession.revision,
      expiresInMs: 30000,
      diff: [],
      warnings: [],
      affectedDestinations: [],
      requiredScopes: [],
    });
    await waitFor(() => expect(commitGraph).toHaveBeenCalledTimes(1));
  });

  it("creates an unarmed recorder with the explicit UI configuration", async () => {
    const createRecorder = vi.fn(async (params: { recorderId: string }) => ({
      sessionId: demoSession.id,
      nodeId: null,
      recorderId: params.recorderId,
      format: "wavPcm24" as const,
      path: "C:\\Audio\\take.wav",
      state: "idle" as const,
      armed: false as const,
    }));
    const backend = { ...connectedPreviewBackend(), createRecorder };
    await renderReady(<App backend={backend} />);
    openTab("Recording");
    fireEvent.change(await screen.findByRole("textbox", { name: "Recorder name" }), {
      target: { value: "voice-take" },
    });
    const dither = screen.getByRole("checkbox", { name: "Dither" });
    expect((dither as HTMLInputElement).checked).toBe(true);
    expect(document.getElementById(dither.getAttribute("aria-describedby") ?? "")?.textContent).toBe("On");
    fireEvent.click(dither);
    fireEvent.click(screen.getByRole("button", { name: "Create recorder" }));
    await waitFor(() =>
      expect(createRecorder).toHaveBeenCalledWith(
        expect.objectContaining({
          recorderId: "voice-take",
          format: "wavPcm24",
          channels: 2,
          sampleRate: 48000,
          sequence: 1,
          dither: false,
        }),
      ),
    );
    expect(await screen.findByText(/Recorder voice-take created unarmed/)).toBeTruthy();
  });

  it("binds recorder creation to the selected dropped graph node", async () => {
    const createRecorder = vi.fn(async (params: import("@audiorouter/contracts").MethodParams["recorders.create"]) => ({
      sessionId: demoSession.id,
      nodeId: params.nodeId ?? null,
      recorderId: params.recorderId,
      format: "wavPcm24" as const,
      path: "C:\\Audio\\graph-take.wav",
      state: "idle" as const,
      armed: false as const,
    }));
    const backend = { ...connectedPreviewBackend(), createRecorder };
    await renderReady(<App backend={backend} />);
    openTab("Recording");
    fireEvent.click(await screen.findByRole("button", { name: "Recorder" }));
    expect((screen.getByRole("combobox", { name: "Recorder tool on the canvas" }) as HTMLSelectElement).value).toBe(
      "recorder-1",
    );
    fireEvent.click(screen.getByRole("button", { name: "Create recorder" }));
    await waitFor(() => expect(createRecorder).toHaveBeenCalledWith(expect.objectContaining({ nodeId: "recorder-1" })));
  });

  it("disables dither for Float32 recorder output", async () => {
    const createRecorder = vi.fn(async (params: { recorderId: string }) => ({
      sessionId: demoSession.id,
      nodeId: null,
      recorderId: params.recorderId,
      format: "wavFloat32" as const,
      path: "C:\\Audio\\float.wav",
      state: "idle" as const,
      armed: false as const,
    }));
    const backend = { ...connectedPreviewBackend(), createRecorder };
    await renderReady(<App backend={backend} />);
    openTab("Recording");
    fireEvent.change(await screen.findByRole("combobox", { name: "Recorder format" }), {
      target: { value: "wavFloat32" },
    });
    const dither = screen.getByRole("checkbox", { name: "Dither" }) as HTMLInputElement;
    expect(dither.checked).toBe(false);
    expect(dither.disabled).toBe(true);
    expect(await screen.findByText("Float32 output is not dithered.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Create recorder" }));
    await waitFor(() =>
      expect(createRecorder).toHaveBeenCalledWith(expect.objectContaining({ format: "wavFloat32", dither: false })),
    );
  });

  it("hydrates the recorder panel from the authoritative live state", async () => {
    const backend = {
      ...connectedPreviewBackend(),
      listRecorders: async () => [
        { sessionId: demoSession.id, nodeId: "recorder-node", state: "recording" as const, lastFrame: 480 },
      ],
    };
    await renderReady(<App backend={backend} />);
    openTab("Recording");
    const panel = await screen.findByRole("region", { name: "Recorder" });
    await waitFor(() => expect(within(panel).getByText("recording")).toBeTruthy());
    expect(within(panel).getByText("Attached recorder: recorder-node")).toBeTruthy();
    expect(within(panel).getByText("Backend last frame: 480")).toBeTruthy();
  });

  it("clears recorder state when the selected session has no live recorder", async () => {
    const activeBackend = {
      ...connectedPreviewBackend(),
      listRecorders: async () => [{ sessionId: demoSession.id, state: "recording" as const, lastFrame: 480 }],
    };
    const view = await renderReady(<App backend={activeBackend} />);
    openTab("Recording");
    const panel = await screen.findByRole("region", { name: "Recorder" });
    await waitFor(() => expect(within(panel).getByText("recording")).toBeTruthy());
    view.rerender(<App backend={{ ...connectedPreviewBackend(), listRecorders: async () => [] }} />);
    await waitFor(() =>
      expect(within(screen.getByRole("region", { name: "Recorder" })).getByText("idle")).toBeTruthy(),
    );
    expect(screen.queryByText("Backend last frame: 480")).toBeNull();
  });

  it("reports a rejected recorder action and keeps the last confirmed state", async () => {
    const backend = {
      ...connectedPreviewBackend(),
      armRecorder: async () => {
        throw new Error("disk full");
      },
    };
    await renderReady(<App backend={backend} />);
    openTab("Recording");
    const panel = await screen.findByRole("region", { name: "Recorder" });
    const state = await within(panel).findByText("idle", { exact: true });
    fireEvent.click(within(panel).getByRole("button", { name: "Arm" }));
    const rejection = await within(panel).findByRole("alert");
    expect(rejection.textContent).toContain("Disk full.");
    expect(state.textContent).toBe("idle");
    expect((within(panel).getByRole("button", { name: "Arm" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("prevents duplicate recorder lifecycle actions while one is pending", async () => {
    let releaseArm!: (value: {
      sessionId: string;
      state: "armed";
      parts: never[];
      pauses: never[];
      lastFrame: number;
    }) => void;
    const result = new Promise<{
      sessionId: string;
      state: "armed";
      parts: never[];
      pauses: never[];
      lastFrame: number;
    }>((resolve) => {
      releaseArm = resolve;
    });
    const armRecorder = vi.fn(() => result);
    const backend = { ...connectedPreviewBackend(), armRecorder };
    await renderReady(<App backend={backend} />);
    openTab("Recording");
    const panel = await screen.findByRole("region", { name: "Recorder" });
    fireEvent.click(within(panel).getByRole("button", { name: "Arm" }));
    await within(panel).findByText("Updating recorder…");
    fireEvent.click(within(panel).getByRole("button", { name: "Arm" }));
    expect(armRecorder).toHaveBeenCalledTimes(1);
    releaseArm({ sessionId: "demo-session", state: "armed", parts: [], pauses: [], lastFrame: 0 });
    await waitFor(() => expect(within(panel).getByText("armed")).toBeTruthy());
  });

  it("does not guess idle when recorder state cannot be read", async () => {
    const backend = {
      ...connectedPreviewBackend(),
      listRecorders: async () => {
        throw new Error("control pipe unavailable");
      },
    };
    await renderReady(<App backend={backend} />);
    openTab("Recording");
    const panel = await screen.findByRole("region", { name: "Recorder" });
    await waitFor(() => expect(within(panel).getByText("unavailable")).toBeTruthy());
  });

  it("offers bounded slider and precise entry for numeric processor parameters", async () => {
    const processor: ProcessorDescriptor = {
      id: "gain",
      version: 1,
      category: "effect",
      availability: { status: "available" },
      latencySamples: 0,
      parameters: [{ name: "gainDb", type: "number", unit: "dB", minimum: -60, maximum: 24, default: 0 }],
    };
    const backend = { ...createDisconnectedBackend(), connected: true, listProcessors: async () => [processor] };
    await renderReady(<App backend={backend} />);
    fireEvent.click(await screen.findByLabelText("Voice gain, Gain"));

    const slider = await screen.findByRole("slider", { name: "Gain slider" });
    const precise = screen.getByRole("spinbutton", { name: "Gain precise value" });
    expect(slider.getAttribute("min")).toBe("-60");
    expect(slider.getAttribute("max")).toBe("24");
    expect((precise as HTMLInputElement).value).toBe("0");
    fireEvent.change(slider, { target: { value: "-6" } });
    expect((precise as HTMLInputElement).value).toBe("-6");
    expect(screen.getByText("Unsaved")).toBeTruthy();
    expect(screen.getByRole("button", { name: /^Save$/ }).hasAttribute("disabled")).toBe(false);
  });

  it("renders the backend-derived EQ response for a draft EQ node", { timeout: 20000 }, async () => {
    const processorResponse = vi.fn(async () => ({ frequenciesHz: [20, 1000, 20000], magnitudeDb: [0, -6, 0] }));
    await renderReady(<App backend={{ ...connectedPreviewBackend(), processorResponse }} />);
    // Add it from the Tools tab, as a user does.
    fireEvent.click(screen.getByRole("button", { name: /^Tone and voice/ }));
    fireEvent.click(
      within(screen.getByRole("tabpanel", { name: "Tools" })).getByRole("button", { name: /^Advanced EQ/ }),
    );
    // The response is drawn by the processor catalog (Settings).
    await openSettingsPage("Tool catalog");

    expect(
      await screen.findByRole("img", { name: "Parametric EQ magnitude response" }, { timeout: 10000 }),
    ).toBeTruthy();
    expect(processorResponse).toHaveBeenCalledWith(
      expect.objectContaining({ sampleRateHz: 48000, frequenciesHz: expect.any(Array), bands: expect.any(Array) }),
    );
  });

  it("commits a dropped gate parameter through the graph backend", async () => {
    const planGraph = vi.fn(async (candidate: typeof demoSession) => ({
      planId: "gate-plan",
      baseRevision: candidate.revision,
      expiresInMs: 30_000,
      diff: [],
      affectedDestinations: [],
      warnings: [],
      requiredScopes: ["graphWrite"],
    }));
    const commitGraph = vi.fn(async () => ({ sessionId: demoSession.id, revision: demoSession.revision + 1 }));
    const gate = {
      id: "gate",
      version: 1,
      category: "dynamics" as const,
      availability: { status: "available" as const },
      latencySamples: 0,
      parameters: [
        { name: "thresholdDb", type: "number" as const, unit: "dB", minimum: -80, maximum: 0, default: -45 },
      ],
    };
    const backend = {
      ...connectedPreviewBackend(),
      listProcessors: async () => [gate],
      planGraph,
      commitGraph,
    };
    await renderReady(<App backend={backend} />);

    const dropSource = await findTool(/^Gate$/);
    const canvas = screen.getByLabelText("Signal-flow graph");
    const values = new Map<string, string>();
    const dataTransfer = {
      types: ["application/x-audiorouter-library-kind"],
      effectAllowed: "copy",
      setData: (type: string, value: string) => values.set(type, value),
      getData: (type: string) => values.get(type) ?? "",
    };
    fireEvent.dragStart(dropSource, { dataTransfer });
    fireEvent.drop(canvas, { dataTransfer });
    fireEvent.click(await screen.findByLabelText("Gate 1, Gate"));
    fireEvent.change(await screen.findByRole("spinbutton", { name: "Threshold precise value" }), {
      target: { value: "-30" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));

    await waitFor(() =>
      expect(commitGraph).toHaveBeenCalledWith("gate-plan", demoSession.revision, expect.any(String)),
    );
    expect(planGraph).toHaveBeenCalledWith(
      expect.objectContaining({
        nodes: expect.arrayContaining([
          expect.objectContaining({ kind: "gate", parameters: expect.objectContaining({ thresholdDb: -30 }) }),
        ]),
      }),
    );
    expect(await screen.findByText("Route saved (revision 8). Prepare devices before playing.")).toBeTruthy();
  });

  it("commits a dropped pitch parameter through the graph backend", async () => {
    const planGraph = vi.fn(async (candidate: typeof demoSession) => ({
      planId: "pitch-plan",
      baseRevision: candidate.revision,
      expiresInMs: 30_000,
      diff: [],
      affectedDestinations: [],
      warnings: [],
      requiredScopes: ["graphWrite"],
    }));
    const commitGraph = vi.fn(async () => ({ sessionId: demoSession.id, revision: demoSession.revision + 1 }));
    const pitch = {
      id: "pitch",
      version: 1,
      category: "pitch" as const,
      availability: { status: "available" as const },
      latencySamples: 1024,
      parameters: [{ name: "semitones", type: "number" as const, unit: "st", minimum: -12, maximum: 12, default: 0 }],
    };
    const backend = { ...connectedPreviewBackend(), listProcessors: async () => [pitch], planGraph, commitGraph };
    await renderReady(<App backend={backend} />);

    const dropSource = await findTool(/^Pitch shift$/);
    const canvas = screen.getByLabelText("Signal-flow graph");
    const values = new Map<string, string>();
    const dataTransfer = {
      types: ["application/x-audiorouter-library-kind"],
      effectAllowed: "copy",
      setData: (type: string, value: string) => values.set(type, value),
      getData: (type: string) => values.get(type) ?? "",
    };
    fireEvent.dragStart(dropSource, { dataTransfer });
    fireEvent.drop(canvas, { dataTransfer });
    fireEvent.click(await screen.findByLabelText("Pitch shift 1, Pitch"));
    fireEvent.change(await screen.findByRole("spinbutton", { name: "Semitones precise value" }), {
      target: { value: "5" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));

    await waitFor(() =>
      expect(commitGraph).toHaveBeenCalledWith("pitch-plan", demoSession.revision, expect.any(String)),
    );
    expect(planGraph).toHaveBeenCalledWith(
      expect.objectContaining({
        nodes: expect.arrayContaining([
          expect.objectContaining({ kind: "pitch", parameters: expect.objectContaining({ semitones: 5 }) }),
        ]),
      }),
    );
  });

  it("commits a dropped compressor parameter through the graph backend", async () => {
    const planGraph = vi.fn(async (candidate: typeof demoSession) => ({
      planId: "compressor-plan",
      baseRevision: candidate.revision,
      expiresInMs: 30_000,
      diff: [],
      affectedDestinations: [],
      warnings: [],
      requiredScopes: ["graphWrite"],
    }));
    const commitGraph = vi.fn(async () => ({ sessionId: demoSession.id, revision: demoSession.revision + 1 }));
    const compressor = {
      id: "compressor",
      version: 1,
      category: "dynamics" as const,
      availability: { status: "available" as const },
      latencySamples: 0,
      parameters: [{ name: "ratio", type: "number" as const, unit: ":1", minimum: 1, maximum: 20, default: 3 }],
    };
    const backend = { ...connectedPreviewBackend(), listProcessors: async () => [compressor], planGraph, commitGraph };
    await renderReady(<App backend={backend} />);

    const dropSource = await findTool(/^Compressor$/);
    const canvas = screen.getByLabelText("Signal-flow graph");
    const values = new Map<string, string>();
    const dataTransfer = {
      types: ["application/x-audiorouter-library-kind"],
      effectAllowed: "copy",
      setData: (type: string, value: string) => values.set(type, value),
      getData: (type: string) => values.get(type) ?? "",
    };
    fireEvent.dragStart(dropSource, { dataTransfer });
    fireEvent.drop(canvas, { dataTransfer });
    fireEvent.click(await screen.findByLabelText("Compressor 1, Compressor"));
    fireEvent.change(await screen.findByRole("spinbutton", { name: "Ratio precise value" }), {
      target: { value: "6" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));

    await waitFor(() =>
      expect(commitGraph).toHaveBeenCalledWith("compressor-plan", demoSession.revision, expect.any(String)),
    );
    expect(planGraph).toHaveBeenCalledWith(
      expect.objectContaining({
        nodes: expect.arrayContaining([
          expect.objectContaining({ kind: "compressor", parameters: expect.objectContaining({ ratio: 6 }) }),
        ]),
      }),
    );
  });

  it("commits a dropped limiter parameter through the graph backend", async () => {
    const planGraph = vi.fn(async (candidate: typeof demoSession) => ({
      planId: "limiter-plan",
      baseRevision: candidate.revision,
      expiresInMs: 30_000,
      diff: [],
      affectedDestinations: [],
      warnings: [],
      requiredScopes: ["graphWrite"],
    }));
    const commitGraph = vi.fn(async () => ({ sessionId: demoSession.id, revision: demoSession.revision + 1 }));
    const limiter = {
      id: "limiter",
      version: 1,
      category: "dynamics" as const,
      availability: { status: "available" as const },
      latencySamples: 240,
      parameters: [{ name: "ceilingDb", type: "number" as const, unit: "dBFS", minimum: -12, maximum: 0, default: -1 }],
    };
    const backend = { ...connectedPreviewBackend(), listProcessors: async () => [limiter], planGraph, commitGraph };
    await renderReady(<App backend={backend} />);

    const dropSource = await findTool(/^Limiter$/);
    const canvas = screen.getByLabelText("Signal-flow graph");
    const values = new Map<string, string>();
    const dataTransfer = {
      types: ["application/x-audiorouter-library-kind"],
      effectAllowed: "copy",
      setData: (type: string, value: string) => values.set(type, value),
      getData: (type: string) => values.get(type) ?? "",
    };
    fireEvent.dragStart(dropSource, { dataTransfer });
    fireEvent.drop(canvas, { dataTransfer });
    fireEvent.click(await screen.findByLabelText("Limiter 1, Limiter"));
    fireEvent.change(await screen.findByRole("spinbutton", { name: "Ceiling precise value" }), {
      target: { value: "-3" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));

    await waitFor(() =>
      expect(commitGraph).toHaveBeenCalledWith("limiter-plan", demoSession.revision, expect.any(String)),
    );
    expect(planGraph).toHaveBeenCalledWith(
      expect.objectContaining({
        nodes: expect.arrayContaining([
          expect.objectContaining({ kind: "limiter", parameters: expect.objectContaining({ ceilingDb: -3 }) }),
        ]),
      }),
    );
  });

  it("expands an authoritative EQ preset into a draft node", async () => {
    const backend = {
      ...connectedPreviewBackend(),
      listPresets: async () => ({
        voiceChains: [],
        eq: [
          {
            id: "hum50Hz",
            version: 1,
            name: "50 Hz hum notch",
            description: "Narrow 50 Hz notch starting point for mains hum.",
          },
        ],
      }),
    };
    await renderReady(<App backend={backend} />);
    await openSettingsPage("Tool catalog");
    fireEvent.click(await screen.findByRole("button", { name: "Add EQ" }));
    expect(screen.getByText("Advanced EQ 1 added. Save to keep it.")).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Advanced EQ 1" })).toBeTruthy();
  });

  it("expands a voice-chain preset into ordinary draft processors", async () => {
    const backend = {
      ...connectedPreviewBackend(),
      listPresets: async () => ({
        voiceChains: [
          {
            id: "voiceGateAndCompression",
            version: 1,
            name: "Voice gate and compression",
            description: "Voice neutral with a conservative gate and compression.",
          },
        ],
        eq: [],
      }),
    };
    await renderReady(<App backend={backend} />);
    await openSettingsPage("Tool catalog");
    fireEvent.click(await screen.findByRole("button", { name: "Add voice chain" }));
    expect(screen.getByText("Gate 1, Compressor 1, Limiter 1 added. Save to keep it.")).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Gate 1" })).toBeTruthy();
  });

  it("persists arranged layout positions as presentation state", async () => {
    await renderReady(<App backend={connectedPreviewBackend()} />);

    fireEvent.click(await screen.findByRole("button", { name: "Arrange" }));
    const positions = JSON.parse(window.localStorage.getItem("audiorouter.ui.layout.demo-session") ?? "null");
    expect(Object.keys(positions).sort()).toEqual(demoSession.nodes.map((node) => node.id).sort());
    // Disconnected nodes have separate lanes in the smart layout.
    expect(new Set(Object.values(positions).map((value) => (value as { y: number }).y)).size).toBe(3);
    expect(demoSession.edges).toEqual([]);
  });

  it("exposes previewable mixer topology actions from the draft connection list", async () => {
    const connected = appendDraftConnection(demoSession, "mic", "out", "voice", "in");
    const inserted = insertDraftMixer(connected, "edge-1");
    const onRemove = vi.fn();
    const onToggle = vi.fn();
    render(
      <BackendConnectionContext.Provider value={true}>
        <DraftConnectionList session={inserted} onRemove={onRemove} onToggle={onToggle} />
      </BackendConnectionContext.Provider>,
    );

    fireEvent.click(screen.getAllByRole("button", { name: /Insert mixer on/ })[0]);
    expect(onRemove).toHaveBeenCalledWith(insertMixerActionId("edge-1"));
    fireEvent.click(screen.getByRole("button", { name: "Remove and reconnect Mixer 1" }));
    expect(onRemove).toHaveBeenCalledWith(removeMixerActionId("mixer-1"));
  });

  it("executes mixer topology previews through the connected App draft boundary", async () => {
    await renderReady(<App backend={connectedPreviewBackend()} />);
    fireEvent.click(screen.getByRole("button", { name: "Keyboard connection dialog" }));
    const dialog = await screen.findByRole("dialog", { name: "Keyboard connection" });
    fireEvent.change(within(dialog).getByRole("combobox", { name: "Keyboard source output port" }), {
      target: { value: "mic::out" },
    });
    fireEvent.change(within(dialog).getByRole("combobox", { name: "Keyboard destination input port" }), {
      target: { value: "voice::in" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "Add connection" }));

    fireEvent.click(screen.getByRole("button", { name: "Route list" }));
    fireEvent.click((await screen.findAllByRole("button", { name: /Insert mixer on/ }))[0]);
    expect(screen.getByText("Mixer added. Save to keep it.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Remove and reconnect Mixer 1" }));
    expect(screen.getByText("Mixer removed and its one path reconnected. Save to keep this.")).toBeTruthy();
  });

  it("inserts a built-in processor directly from a connected draft path", async () => {
    await renderReady(<App backend={connectedPreviewBackend()} />);
    fireEvent.click(screen.getByRole("button", { name: "Keyboard connection dialog" }));
    const dialog = await screen.findByRole("dialog", { name: "Keyboard connection" });
    fireEvent.change(within(dialog).getByRole("combobox", { name: "Keyboard source output port" }), {
      target: { value: "mic::out" },
    });
    fireEvent.change(within(dialog).getByRole("combobox", { name: "Keyboard destination input port" }), {
      target: { value: "voice::in" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "Add connection" }));

    fireEvent.click(screen.getByRole("button", { name: "Route list" }));
    fireEvent.click(await screen.findByRole("button", { name: "Insert Gate" }));
    expect(screen.getByText("Gate 1 added. Save to keep it.")).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Gate 1" })).toBeTruthy();
    for (const label of [
      "Volume",
      "Gain",
      "Mute",
      "Advanced EQ",
      "Graphic EQ",
      "Compressor",
      "Gate",
      "Limiter",
      "Sync (delay)",
      "Pitch",
    ]) {
      expect(screen.getAllByRole("button", { name: `Insert ${label}` })).toHaveLength(2);
    }
  });

  it("inserts a scanned VST plugin directly into a connected draft path from the list view", async () => {
    const backend = {
      ...connectedPreviewBackend(),
      scanPlugins: async () => ({
        directory: "C:\\Plugins",
        entries: [
          {
            path: "C:\\Plugins\\ReaComp.vst3",
            identity: {
              path: "C:\\Plugins\\ReaComp.vst3",
              binaryPath: "C:\\Plugins\\ReaComp.vst3",
              format: "vst3" as const,
              architecture: "x64" as const,
              fileBytes: 8192,
              sha256: "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
              vendor: "Cockos",
              version: "1.0",
              classIds: ["reacomp-class"],
              compatibility: "supportedVst3X64" as const,
              instrument: false,
              role: "effect" as const,
            },
            error: null,
            errorCode: null,
          },
        ],
      }),
    };
    await renderReady(<App backend={backend} />);
    fireEvent.click(screen.getByRole("button", { name: "Keyboard connection dialog" }));
    const dialog = await screen.findByRole("dialog", { name: "Keyboard connection" });
    fireEvent.change(within(dialog).getByRole("combobox", { name: "Keyboard source output port" }), {
      target: { value: "mic::out" },
    });
    fireEvent.change(within(dialog).getByRole("combobox", { name: "Keyboard destination input port" }), {
      target: { value: "voice::in" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "Add connection" }));

    fireEvent.click(screen.getByRole("button", { name: "Route list" }));
    fireEvent.click(await screen.findByRole("button", { name: "Insert VST plugin" }));

    const pickerDialog = await screen.findByRole("dialog", { name: "Insert a VST2/VST3 plugin into this connection" });
    fireEvent.change(within(pickerDialog).getByRole("textbox", { name: "Plugin folder" }), {
      target: { value: "C:\\Plugins" },
    });
    fireEvent.click(within(pickerDialog).getByRole("button", { name: "Scan directory" }));
    fireEvent.click(
      await within(pickerDialog).findByRole("button", { name: "Add to route: C:\\Plugins\\ReaComp.vst3" }),
    );

    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "Insert a VST2/VST3 plugin into this connection" })).toBeNull(),
    );
    expect(await screen.findByText(/inserted a stopped plugin placeholder into the connection/i)).toBeTruthy();
    expect(screen.getByRole("heading", { name: "ReaComp 1" })).toBeTruthy();
    expect(screen.getByText(/Microphone:out → ReaComp 1:in/)).toBeTruthy();
    expect(screen.getByText(/ReaComp 1:out → Voice gain:in/)).toBeTruthy();
  });

  it("disables topology mutations when no backend connection context exists", async () => {
    const connected = appendDraftConnection(demoSession, "mic", "out", "voice", "in");
    const inserted = insertDraftMixer(connected, "edge-1");
    render(<DraftConnectionList session={inserted} onRemove={vi.fn()} onToggle={vi.fn()} />);

    expect(screen.getAllByRole("button", { name: /Insert mixer on/ })[0]).toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Remove and reconnect Mixer 1" })).toHaveProperty("disabled", true);
  });

  it("keeps topology actions available in the structured list view", async () => {
    const connected = appendDraftConnection(demoSession, "mic", "out", "voice", "in");
    const onRemove = vi.fn();
    const onToggle = vi.fn();
    const onInsertProcessor = vi.fn();
    render(
      <BackendConnectionContext.Provider value={true}>
        <GraphList
          session={connected}
          selectedNodeId="mic"
          onSelect={vi.fn()}
          onRemoveConnection={onRemove}
          onToggleConnection={onToggle}
          onInsertProcessor={onInsertProcessor}
        />
      </BackendConnectionContext.Provider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Insert mixer on Microphone to Voice gain" }));
    expect(onRemove).toHaveBeenCalledWith(insertMixerActionId("edge-1"));
    for (const label of [
      "Volume",
      "Gain",
      "Mute",
      "Advanced EQ",
      "Graphic EQ",
      "Compressor",
      "Gate",
      "Limiter",
      "Sync (delay)",
      "Pitch",
    ]) {
      expect(screen.getByRole("button", { name: `Insert ${label}` })).toBeTruthy();
    }
    fireEvent.click(screen.getByRole("button", { name: "Insert Advanced EQ" }));
    expect(onInsertProcessor).toHaveBeenCalledWith("edge-1", "parametricEq");
  });

  it("prevents duplicate managed-bus planning while the first request is pending", async () => {
    let releasePlan!: (value: {
      planId: string;
      expiresInMs: number;
      operation: { action: "create"; id: string; name: string };
      availability: { status: "unavailable"; reason: string };
      requiredScopes: string[];
      warnings: string[];
    }) => void;
    const planResult = new Promise<{
      planId: string;
      expiresInMs: number;
      operation: { action: "create"; id: string; name: string };
      availability: { status: "unavailable"; reason: string };
      requiredScopes: string[];
      warnings: string[];
    }>((resolve) => {
      releasePlan = resolve;
    });
    const planVirtualDevice = vi.fn(() => planResult);
    const backend = { ...connectedPreviewBackend(), planVirtualDevice };
    await renderReady(<App backend={backend} />);
    openTab("Status");
    const panel = screen.getByRole("region", { name: "Virtual-device lifecycle" });
    const plan = within(panel).getByRole("button", { name: "Plan create" });
    fireEvent.click(plan);
    await waitFor(() => expect((plan as HTMLButtonElement).disabled).toBe(true));
    fireEvent.click(plan);
    expect(planVirtualDevice).toHaveBeenCalledTimes(1);
    releasePlan({
      planId: "virtual-plan",
      expiresInMs: 30000,
      operation: { action: "create", id: "virtual-bus", name: "AudioRouter Bus" },
      availability: { status: "unavailable", reason: "managed driver unavailable" },
      requiredScopes: ["deviceAdministration"],
      warnings: [],
    });
    await waitFor(() => expect(within(panel).getByText("managed driver unavailable")).toBeTruthy());
  });

  it("edits title, artist, and comment metadata together", async () => {
    const recording: RecordingRow = {
      id: "metadata-take",
      sessionId: demoSession.id,
      recorderId: "recorder-1",
      path: "C:\\Audio\\metadata.wav",
      format: "wav",
      channels: 1,
      sampleRate: 48000,
      frames: 480,
      fileBytes: 1000,
      startTime: "2026-09-14T01:00:00Z",
      state: "completed",
      missing: false,
      title: "Old title",
      artist: "Old artist",
      comment: "Old comment",
      dither: true,
      conversion: "targetSampleRate=48000;channels=1;format=wav",
    };
    const setRecordingMetadata = vi.fn(async () => ({
      updated: true as const,
      recordingId: recording.id,
      title: "New title",
      artist: "New artist",
      comment: "New comment",
    }));
    await renderReady(
      <App backend={{ ...connectedPreviewBackend(), listRecordings: async () => [recording], setRecordingMetadata }} />,
    );
    openTab("Recording");
    await screen.findByDisplayValue("Old title");
    fireEvent.change(screen.getByRole("textbox", { name: "Title for metadata-take" }), {
      target: { value: "New title" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "Artist for metadata-take" }), {
      target: { value: "New artist" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "Comment for metadata-take" }), {
      target: { value: "New comment" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save metadata" }));
    await waitFor(() =>
      expect(setRecordingMetadata).toHaveBeenCalledWith(
        recording.id,
        expect.objectContaining({
          title: "New title",
          artist: "New artist",
          comment: "New comment",
          idempotencyKey: expect.any(String),
        }),
      ),
    );
    expect(await screen.findByText("Recording metadata saved; the audio file was unchanged.")).toBeTruthy();
  });

  it("prevents duplicate recording metadata writes while the first is pending", async () => {
    const recording: RecordingRow = {
      id: "metadata-pending",
      sessionId: demoSession.id,
      recorderId: "recorder-1",
      path: "C:\\Audio\\pending.wav",
      format: "wav",
      channels: 1,
      sampleRate: 48000,
      frames: 480,
      fileBytes: 1000,
      startTime: "2026-09-14T01:00:00Z",
      state: "completed",
      missing: false,
      title: "Title",
      artist: null,
      comment: null,
      dither: true,
      conversion: "targetSampleRate=48000;channels=1;format=wav",
    };
    let releaseMetadata!: () => void;
    const setRecordingMetadata = vi.fn(
      () =>
        new Promise<{ updated: true; recordingId: string; title: string; artist: null; comment: null }>((resolve) => {
          releaseMetadata = () =>
            resolve({ updated: true, recordingId: recording.id, title: "Title", artist: null, comment: null });
        }),
    );
    await renderReady(
      <App backend={{ ...connectedPreviewBackend(), listRecordings: async () => [recording], setRecordingMetadata }} />,
    );
    openTab("Recording");
    await screen.findByDisplayValue("Title");
    const save = screen.getByRole("button", { name: "Save metadata" });
    fireEvent.click(save);
    fireEvent.click(save);
    expect(setRecordingMetadata).toHaveBeenCalledTimes(1);
    releaseMetadata();
    await waitFor(() => expect(setRecordingMetadata).toHaveBeenCalledTimes(1));
  });

  it("validates and explicitly commits a stopped session import", async () => {
    const imported = { ...demoSession, id: "imported-session", name: "Imported voice setup" };
    const planSessionImport = vi.fn(async () => ({ planId: "import-plan", expiresInMs: 300000, session: imported }));
    const commitSessionImport = vi.fn(async () => ({
      session: imported,
      state: "stopped" as const,
      imported: true as const,
    }));
    const backend = { ...connectedPreviewBackend(), planSessionImport, commitSessionImport };
    await renderReady(<App backend={backend} />);
    await openSettingsPage("Session as JSON");

    const transferPanel = await screen.findByRole("region", { name: "Session transfer" });
    const file = new File([JSON.stringify(demoSession)], "voice.audiorouter.json", { type: "application/json" });
    fireEvent.change(within(transferPanel).getByLabelText("Import session configuration"), {
      target: { files: [file] },
    });
    await waitFor(() => expect(planSessionImport).toHaveBeenCalledWith(demoSession));
    expect(await within(transferPanel).findByText(/Validated import: Imported voice setup/)).toBeTruthy();

    fireEvent.click(within(transferPanel).getByRole("button", { name: "Save imported session" }));
    await waitFor(() => expect(commitSessionImport).toHaveBeenCalledWith("import-plan", expect.any(String)));
    expect(await within(transferPanel).findByText(/Imported stopped session Imported voice setup/)).toBeTruthy();
  });

  it("clears pending import plans and blocks duplicate validation while reading a file", async () => {
    const imported = { ...demoSession, id: "pending-import", name: "Pending import" };
    let releasePlan!: (value: { planId: string; expiresInMs: number; session: typeof imported }) => void;
    const planResult = new Promise<{ planId: string; expiresInMs: number; session: typeof imported }>((resolve) => {
      releasePlan = resolve;
    });
    const planSessionImport = vi.fn(() => planResult);
    const backend = { ...connectedPreviewBackend(), planSessionImport };
    await renderReady(<App backend={backend} />);
    await openSettingsPage("Session as JSON");
    const transferPanel = await screen.findByRole("region", { name: "Session transfer" });
    const input = within(transferPanel).getByLabelText("Import session configuration");
    fireEvent.change(input, {
      target: { files: [new File([JSON.stringify(imported)], "pending.json", { type: "application/json" })] },
    });
    await waitFor(() => expect(planSessionImport).toHaveBeenCalledTimes(1));
    expect((input as HTMLInputElement).disabled).toBe(true);
    expect(within(transferPanel).queryByRole("button", { name: "Save imported session" })).toBeNull();
    releasePlan({ planId: "pending-plan", expiresInMs: 300000, session: imported });
    expect(await within(transferPanel).findByRole("button", { name: "Save imported session" })).toBeTruthy();
  });
});
