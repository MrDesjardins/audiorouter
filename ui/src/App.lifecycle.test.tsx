/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import type { DiagnosticsSnapshot, EventsSubscribeResult } from "@audiorouter/contracts";
import type { ProcessorDescriptor } from "./processorCatalog";
import { App } from "./App";
import { AudioRouterRpcError } from "@audiorouter/contracts";
import { createDisconnectedBackend } from "./backend";
import { demoSession } from "./fixtures";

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

async function fixture(savedSession = demoSession) {
  const disconnected = createDisconnectedBackend();
  const initial = await disconnected.snapshot();
  let committed = structuredClone(savedSession);
  let planned = committed;
  let wake: (result: EventsSubscribeResult) => void = () => {};
  const pending = new Promise<EventsSubscribeResult>((resolve) => {
    wake = resolve;
  });
  const backend = {
    ...disconnected,
    connected: true,
    snapshot: vi.fn(async () => structuredClone({ ...initial, session: committed })),
    listSessions: vi.fn(async () => [structuredClone(committed)]),
    subscribe: vi.fn(() => pending),
    refreshDiagnostics: vi.fn(async (): Promise<DiagnosticsSnapshot> => ({
      ...initial.diagnostics,
      nativeSessionId: demoSession.id,
      nativeAdapter: "configured-stopped",
      nativeAdapterKind: "endpoint",
    })),
    planGraph: vi.fn(async (candidate: typeof demoSession) => {
      planned = structuredClone(candidate);
      return {
        planId: "reviewed-plan",
        baseRevision: candidate.revision,
        expiresInMs: 60000,
        diff: [],
        affectedDestinations: [],
        warnings: [],
        requiredScopes: [],
      };
    }),
    commitGraph: vi.fn(async () => {
      committed = { ...planned, revision: planned.revision + 1 };
      return { sessionId: committed.id, revision: committed.revision };
    }),
    startSession: vi.fn(async () => ({
      sessionId: demoSession.id,
      state: "running" as const,
      generation: 1,
      runtime: "native" as const,
    })),
    // The backend picks the worker; the default route is the one-microphone,
    // one-output chain on the single-endpoint worker.
    prepareNativePaths: vi.fn(async (sessionId: string) => ({
      sessionId,
      generation: 1,
      state: "configured-stopped" as const,
      worker: "endpoint" as const,
      prepared: true,
      pathCount: 1,
      sourceNodeIds: ["mic"],
      branchNodeIds: ["headphones"],
      renderEndpointIds: ["focusrite"],
    })),
    rebindNativeEndpoint: vi.fn(async (sessionId: string, captureEndpointId: string, renderEndpointId: string) => ({
      sessionId,
      state: "configured-stopped" as const,
      captureEndpointId,
      renderEndpointId,
    })),
    stopSession: vi.fn(async () => ({
      sessionId: demoSession.id,
      state: "stopped" as const,
      runtime: "native" as const,
      recorders: [],
    })),
  };
  return {
    backend,
    changeSaved: () => {
      committed = { ...committed, name: "Changed externally", revision: committed.revision + 1 };
    },
    refresh: () => wake({ backendEpoch: 1, events: [], nextSequence: 1, resyncRequired: true }),
  };
}

const gainProcessor: ProcessorDescriptor = {
  id: "gain",
  version: 1,
  category: "effect",
  availability: { status: "available" },
  latencySamples: 0,
  parameters: [{ name: "gainDb", type: "number", unit: "dB", minimum: -60, maximum: 24, default: 0 }],
};
const sessionPanel = () => within(document.querySelector<HTMLElement>(".right-workbench")!);
const messageBar = () => within(document.querySelector<HTMLElement>(".global-action-message")!);
function addGain() {
  fireEvent.click(screen.getByRole("tab", { name: "Tools" }));
  // jsdom 30 treats the card's <strong>/<small> as inline (no stylesheet),
  // so the computed name has no space between the title and the help text.
  fireEvent.click(sessionPanel().getByRole("button", { name: /^Gain$/ }));
}
// The top bar's Play (the removed hidden lifecycle panel had the same handler).
function start() {
  fireEvent.click(within(document.querySelector(".topbar") as HTMLElement).getByRole("button", { name: /^Play$/ }));
}

async function renderReady(element: Parameters<typeof render>[0]) {
  let view!: ReturnType<typeof render>;
  await act(async () => {
    view = render(element);
  });
  return view;
}

describe("session refresh and playback regressions", () => {
  it("clears draft-preview provenance after Save applies the running graph", async () => {
    const { backend } = await fixture();
    let generation = 1;
    let running = false;
    const snapshot = backend.snapshot;
    const telemetry = () => ({
      activeGeneration: generation,
      activeSampleRateHz: 48000,
      inputOverruns: 0,
      inputUnderruns: 0,
      outputOverruns: 0,
      outputUnderruns: 0,
      processedQuanta: 1,
      repairedSamples: 0,
      xruns: 0,
      processingTimeNsTotal: 0,
      processingTimeNsMax: 0,
      deadlineMisses: 0,
      deadlineLatenessNsTotal: 0,
      deadlineLatenessNsMax: 0,
    });
    const refreshDiagnostics = async () => ({
      ...(await snapshot()).diagnostics,
      nativeSessionId: demoSession.id,
      nativeAdapter: running ? ("running" as const) : ("configured-stopped" as const),
      nativeAdapterKind: "endpoint" as const,
      schedulerTelemetry: telemetry(),
      // The demo data starts muted, and the mute note outranks the preview note.
      privacyMute: { muted: false, persistence: "memory" as const },
    });
    backend.snapshot = vi.fn(async () => {
      const value = await snapshot();
      return {
        ...value,
        status: { ...value.status, activeSessionIds: running ? [demoSession.id] : [] },
        diagnostics: await refreshDiagnostics(),
      };
    });
    const commit = backend.commitGraph;
    const view = await renderReady(
      <App
        backend={{
          ...backend,
          refreshDiagnostics,
          startSession: async () => {
            running = true;
            return { sessionId: demoSession.id, state: "running", generation, runtime: "native", preview: true };
          },
          commitGraph: async () => {
            const result = await commit();
            generation = 2;
            return {
              ...result,
              activation: {
                state: "running",
                generation,
                runtime: "native",
                native: { state: "applied", adapter: "endpoint" },
              },
            };
          },
        }}
      />,
    );
    await waitFor(() => expect(backend.listSessions).toHaveBeenCalled());
    start();
    await waitFor(() =>
      expect(view.container.querySelector(".audio-run-state")?.textContent).toContain("Unsaved preview"),
    );
    addGain();
    fireEvent.click(within(document.querySelector(".topbar")!).getByRole("button", { name: /^Save$/ }));
    await messageBar().findByText(/applied to the playing audio/);
    await waitFor(() => expect(view.container.querySelector(".audio-run-state")?.textContent).toBe("Audio running"));
  });

  it("opens Apps after a delayed initial snapshot without changing hook order", { timeout: 20000 }, async () => {
    const { backend } = await fixture();
    const initial = await backend.snapshot();
    let resolve!: (value: typeof initial) => void;
    backend.snapshot.mockReturnValueOnce(
      new Promise((done) => {
        resolve = done;
      }),
    );
    render(<App backend={backend} />);
    expect(screen.queryByRole("tab", { name: "Status" })).toBeNull();
    await act(async () => {
      resolve(initial);
    });
    fireEvent.click(await screen.findByRole("tab", { name: "Status" }));
    // Status loads lazily; a cold worker must finish that transition first.
    fireEvent.click(await screen.findByRole("tab", { name: "Apps" }, { timeout: 10000 }));
    // Apps also loads lazily, independently of the Status panel above.
    expect(await screen.findByRole("heading", { name: "Discord" }, { timeout: 10000 })).toBeTruthy();
    expect(await screen.findByRole("heading", { name: "OBS Studio" }, { timeout: 10000 })).toBeTruthy();
  });

  it("asks the backend to prepare the route before Play, which replaces a stopped worker itself", async () => {
    const { backend } = await fixture();
    await renderReady(<App backend={backend} />);
    await waitFor(() => expect(backend.listSessions).toHaveBeenCalled());
    start();
    await waitFor(() => expect(backend.startSession).toHaveBeenCalled());
    expect(backend.prepareNativePaths).toHaveBeenCalledWith(demoSession.id, undefined);
    expect(backend.prepareNativePaths.mock.invocationCallOrder[0]).toBeLessThan(
      backend.startSession.mock.invocationCallOrder[0],
    );
    // The desktop no longer rebinds or detaches an endpoint worker on its own.
    expect(backend.rebindNativeEndpoint).not.toHaveBeenCalled();
  });

  const pathNode = (
    id: string,
    kind: "physicalInput" | "physicalOutput" | "gain",
    endpointId?: string,
  ): (typeof demoSession.nodes)[number] => ({
    id,
    kind,
    typeVersion: 1,
    name: id,
    enabled: true,
    bypass: false,
    parameters: endpointId ? { endpointId } : kind === "gain" ? { gainDb: 0 } : {},
    ports:
      kind === "physicalInput"
        ? [{ name: "out", direction: "output", channels: 2 }]
        : kind === "physicalOutput"
          ? [{ name: "in", direction: "input", channels: 2 }]
          : [
              { name: "in", direction: "input", channels: 2 },
              { name: "out", direction: "output", channels: 2 },
            ],
  });
  const pathEdge = (id: string, sourceNode: string, destinationNode: string) => ({
    id,
    sourceNode,
    sourcePort: "out",
    destinationNode,
    destinationPort: "in",
    matrix: [1, 0, 0, 1],
    enabled: true,
  });
  const voiceAndGame = (scarlett?: string): typeof demoSession => ({
    ...demoSession,
    name: "Patrick Main Session",
    nodes: [
      pathNode("mic", "physicalInput", "pd200x"),
      pathNode("voice", "gain"),
      pathNode("cable-a", "physicalOutput", "cable-a-input"),
      pathNode("cable-b", "physicalInput", "cable-b-output"),
      pathNode("game-eq", "gain"),
      pathNode("scarlett", "physicalOutput", scarlett),
    ],
    edges: [
      pathEdge("e1", "mic", "voice"),
      pathEdge("e2", "voice", "cable-a"),
      pathEdge("e3", "cable-b", "game-eq"),
      pathEdge("e4", "game-eq", "scarlett"),
    ],
  });

  it("plays a saved session with independent paths through one multi-path preparation", async () => {
    const { backend } = await fixture(voiceAndGame("focusrite"));
    const prepareNativePaths = vi.fn(async (sessionId: string) => ({
      sessionId,
      generation: 1,
      state: "configured-stopped" as const,
      worker: "paths" as const,
      prepared: true,
      pathCount: 2,
      sourceNodeIds: ["mic", "cable-b"],
      branchNodeIds: ["cable-a", "scarlett"],
      renderEndpointIds: ["cable-a-input", "focusrite"],
    }));
    const prepareNativeEndpoint = vi.fn();
    await renderReady(<App backend={{ ...backend, prepareNativePaths, prepareNativeEndpoint }} />);
    await waitFor(() => expect(backend.listSessions).toHaveBeenCalled());
    await screen.findByRole("heading", { name: "Patrick Main Session" });
    start();
    await waitFor(() => expect(backend.startSession).toHaveBeenCalledWith(demoSession.id, expect.any(String)));
    expect(prepareNativePaths).toHaveBeenCalledWith(demoSession.id, undefined);
    expect(prepareNativePaths.mock.invocationCallOrder[0]).toBeLessThan(
      backend.startSession.mock.invocationCallOrder[0],
    );
    expect(prepareNativeEndpoint).not.toHaveBeenCalled();
    expect(backend.rebindNativeEndpoint).not.toHaveBeenCalled();
  });

  it("plays a standalone Instrument through native paths without opening an input, even with a remembered microphone", async () => {
    const synth = {
      ...pathNode("synth", "physicalInput"),
      kind: "instrument" as const,
      ports: [{ name: "out", direction: "output" as const, channels: 2 as const }],
    };
    const { backend } = await fixture({
      ...demoSession,
      name: "Synth check",
      nodes: [synth, pathNode("speakers", "physicalOutput", "focusrite")],
      edges: [pathEdge("e1", "synth", "speakers")],
    });
    window.localStorage.setItem(
      `audiorouter.ui.endpoint-binding.${demoSession.id}`,
      JSON.stringify({ captureEndpointId: "remembered-mic", renderEndpointId: "focusrite" }),
    );
    const prepareNativePaths = vi.fn(async (sessionId: string) => ({
      sessionId,
      generation: 1,
      state: "configured-stopped" as const,
      worker: "paths" as const,
      prepared: true,
      pathCount: 1,
      sourceNodeIds: ["synth"],
      branchNodeIds: ["speakers"],
      renderEndpointIds: ["focusrite"],
    }));
    const prepareNativeEndpoint = vi.fn();
    await renderReady(<App backend={{ ...backend, prepareNativePaths, prepareNativeEndpoint }} />);
    await screen.findByRole("heading", { name: "Synth check" });
    start();
    await waitFor(() => expect(backend.startSession).toHaveBeenCalledWith(demoSession.id, expect.any(String)));
    expect(prepareNativePaths).toHaveBeenCalledWith(demoSession.id, undefined);
    expect(prepareNativeEndpoint).not.toHaveBeenCalled();
    expect(backend.rebindNativeEndpoint).not.toHaveBeenCalled();
  });

  it("plays a saved Test Signal route to its chosen output without any input device", async () => {
    const tone = {
      ...pathNode("tone", "physicalInput"),
      kind: "testSignal" as const,
      name: "Tone",
      parameters: { frequencyHz: 440 },
    };
    const { backend } = await fixture({
      ...demoSession,
      name: "Tone check",
      nodes: [tone, pathNode("speakers", "physicalOutput", "focusrite")],
      edges: [pathEdge("e1", "tone", "speakers")],
    });
    const prepareNativePaths = vi.fn(async (sessionId: string) => ({
      sessionId,
      generation: 1,
      state: "configured-stopped" as const,
      worker: "paths" as const,
      prepared: true,
      pathCount: 1,
      sourceNodeIds: ["tone"],
      branchNodeIds: ["speakers"],
      renderEndpointIds: ["focusrite"],
    }));
    const prepareNativeEndpoint = vi.fn();
    await renderReady(<App backend={{ ...backend, prepareNativePaths, prepareNativeEndpoint }} />);
    await screen.findByRole("heading", { name: "Tone check" });
    start();
    await waitFor(() => expect(backend.startSession).toHaveBeenCalledWith(demoSession.id, expect.any(String)));
    expect(prepareNativePaths).toHaveBeenCalledWith(demoSession.id, undefined);
    expect(prepareNativeEndpoint).not.toHaveBeenCalled();
  });

  it("marks the device node the backend says still needs a device, and starts nothing", async () => {
    const { backend } = await fixture(voiceAndGame());
    const prepareNativePaths = vi.fn(async () => {
      throw new AudioRouterRpcError({
        code: -32000,
        message: "choose the device for scarlett in its Properties",
        data: {
          code: "nodeNotReady",
          fieldPath: null,
          resourceIds: ["scarlett"],
          retryable: false,
          remediation: "choose the device",
        },
      });
    });
    await renderReady(<App backend={{ ...backend, prepareNativePaths }} />);
    await waitFor(() => expect(backend.listSessions).toHaveBeenCalled());
    await screen.findByRole("heading", { name: "Patrick Main Session" });
    start();
    await messageBar().findByText(/choose the device for scarlett in its Properties/i);
    expect(prepareNativePaths).toHaveBeenCalledTimes(1);
    expect(backend.startSession).not.toHaveBeenCalled();
  });

  it("applies live bypass without Save or Stop and preserves an unsaved name", async () => {
    const saved = voiceAndGame("focusrite");
    const { backend } = await fixture(saved);
    let running = false;
    const snapshot = backend.snapshot;
    backend.snapshot = vi.fn(async () => {
      const value = await snapshot();
      return { ...value, status: { ...value.status, activeSessionIds: running ? [saved.id] : [] } };
    });
    const startSession = backend.startSession;
    backend.startSession = vi.fn(async () => {
      running = true;
      return startSession();
    });
    const commit = backend.commitGraph;
    backend.commitGraph = vi.fn(async () => ({
      ...(await commit()),
      activation: {
        state: "running" as const,
        generation: 2,
        runtime: "native" as const,
        native: { state: "applied" as const, adapter: "multi-input" },
      },
    }));
    const prepareNativePaths = vi.fn(async (sessionId: string) => ({
      sessionId,
      generation: 1,
      state: "configured-stopped" as const,
      worker: "paths" as const,
      prepared: true,
      pathCount: 2,
      sourceNodeIds: ["mic", "cable-b"],
      branchNodeIds: ["cable-a", "scarlett"],
      renderEndpointIds: ["cable-a-input", "focusrite"],
    }));
    const view = await renderReady(<App backend={{ ...backend, prepareNativePaths }} />);
    await screen.findByRole("heading", { name: "Patrick Main Session" });
    start();
    await messageBar().findByText(/Audio session is running/);
    fireEvent.click(screen.getByRole("tab", { name: "Properties" }));
    fireEvent.click(view.container.querySelector('[data-id="game-eq"]')!);
    fireEvent.click(await screen.findByRole("button", { name: "Rename game-eq" }));
    const name = await screen.findByLabelText("Tool name");
    fireEvent.change(name, { target: { value: "Unsaved name" } });
    fireEvent.blur(name);
    fireEvent.click(screen.getByLabelText("Bypass"));
    await waitFor(() =>
      expect(backend.commitGraph, document.querySelector(".global-action-message")?.textContent).toHaveBeenCalledTimes(
        1,
      ),
    );
    const submitted = backend.planGraph.mock.calls[0][0];
    expect(submitted.nodes.find((node) => node.id === "game-eq")).toMatchObject({ name: "game-eq", bypass: true });
    await messageBar().findByText(/applied to the playing audio/);
    expect(screen.getByRole("button", { name: "Rename Unsaved name" })).toBeTruthy();
    expect((screen.getByLabelText("Bypass") as HTMLInputElement).checked).toBe(true);
    expect(backend.stopSession).not.toHaveBeenCalled();
    expect(backend.startSession).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByLabelText("Bypass"));
    await waitFor(() => expect(backend.commitGraph).toHaveBeenCalledTimes(2));
    expect(backend.planGraph.mock.calls[1][0].nodes.find((node) => node.id === "game-eq")?.bypass).toBe(false);
  });

  it("turns Bypass and Enabled on and off from a card's right-click menu", async () => {
    const saved = voiceAndGame("focusrite");
    const { backend } = await fixture(saved);
    const snapshot = backend.snapshot;
    backend.snapshot = vi.fn(async () => {
      const value = await snapshot();
      return { ...value, status: { ...value.status, activeSessionIds: [saved.id] } };
    });
    const view = await renderReady(<App backend={backend} />);
    await screen.findByRole("heading", { name: "Patrick Main Session" });
    const openMenu = async () => {
      fireEvent.contextMenu(view.container.querySelector('[data-id="game-eq"]')!);
      return within(await screen.findByRole("menu", { name: "Tool actions" }));
    };
    let menu = await openMenu();
    expect(menu.getAllByRole("menuitemcheckbox").map((item) => item.textContent)).toEqual(["Bypass", "Enabled✓"]);
    // Arrow keys and End reach the new items.
    fireEvent.keyDown(menu.getByRole("menuitem", { name: /Copy tool/ }), { key: "End" });
    expect(document.activeElement).toBe(menu.getByRole("menuitemcheckbox", { name: "Enabled" }));
    fireEvent.click(menu.getByRole("menuitemcheckbox", { name: "Bypass" }));
    await waitFor(() => expect(backend.commitGraph).toHaveBeenCalledTimes(1));
    const sent = backend.planGraph.mock.calls[0][0].nodes;
    expect(sent.filter((node) => node.bypass).map((node) => node.id)).toEqual(["game-eq"]);

    menu = await openMenu();
    const bypass = menu.getByRole("menuitemcheckbox", { name: "Bypass" });
    await waitFor(() => expect((bypass as HTMLButtonElement).disabled).toBe(false));
    expect(bypass.getAttribute("aria-checked")).toBe("true");
    fireEvent.click(menu.getByRole("menuitemcheckbox", { name: "Enabled" }));
    await waitFor(() => expect(backend.commitGraph).toHaveBeenCalledTimes(2));
    expect(backend.planGraph.mock.calls[1][0].nodes.find((node) => node.id === "game-eq")).toMatchObject({
      enabled: false,
      bypass: true,
    });
  });

  it("autosaves a parameter change while playing", async () => {
    const saved = demoSession;
    const { backend } = await fixture(saved);
    let running = false;
    const snapshot = backend.snapshot;
    backend.snapshot = vi.fn(async () => {
      const value = await snapshot();
      return { ...value, status: { ...value.status, activeSessionIds: running ? [saved.id] : [] } };
    });
    const startSession = backend.startSession;
    backend.startSession = vi.fn(async () => {
      running = true;
      return startSession();
    });
    const prepareNativePaths = vi.fn(async (sessionId: string) => ({
      sessionId,
      generation: 1,
      state: "configured-stopped" as const,
      worker: "paths" as const,
      prepared: true,
      pathCount: 2,
      sourceNodeIds: ["mic"],
      branchNodeIds: ["voice", "headphones"],
      renderEndpointIds: ["headphones"],
    }));
    await renderReady(
      <App backend={{ ...backend, prepareNativePaths, listProcessors: async () => [gainProcessor] }} />,
    );
    await screen.findByRole("heading", { name: saved.name });
    start();
    await messageBar().findByText(/Audio session is running/);
    fireEvent.click(await screen.findByLabelText("Voice gain, Gain"));
    fireEvent.change(await screen.findByRole("slider", { name: "Gain slider" }), {
      target: { value: "-6" },
    });
    await waitFor(() => expect(backend.commitGraph).toHaveBeenCalledTimes(1), { timeout: 3000 });
    expect(backend.planGraph.mock.calls[0][0].nodes.find((node) => node.id === "voice")?.parameters.gainDb).toBe(-6);
  });

  it("keeps parameter changes as a draft when live autosave is off", async () => {
    window.localStorage.setItem("audiorouter.ui.live-autosave", "off");
    const saved = demoSession;
    const { backend } = await fixture(saved);
    let running = false;
    const snapshot = backend.snapshot;
    backend.snapshot = vi.fn(async () => {
      const value = await snapshot();
      return { ...value, status: { ...value.status, activeSessionIds: running ? [saved.id] : [] } };
    });
    const startSession = backend.startSession;
    backend.startSession = vi.fn(async () => {
      running = true;
      return startSession();
    });
    const prepareNativePaths = vi.fn(async (sessionId: string) => ({
      sessionId,
      generation: 1,
      state: "configured-stopped" as const,
      worker: "paths" as const,
      prepared: true,
      pathCount: 2,
      sourceNodeIds: ["mic"],
      branchNodeIds: ["voice", "headphones"],
      renderEndpointIds: ["headphones"],
    }));
    await renderReady(
      <App backend={{ ...backend, prepareNativePaths, listProcessors: async () => [gainProcessor] }} />,
    );
    await screen.findByRole("heading", { name: saved.name });
    start();
    await messageBar().findByText(/Audio session is running/);
    fireEvent.click(await screen.findByLabelText("Voice gain, Gain"));
    fireEvent.change(await screen.findByRole("slider", { name: "Gain slider" }), {
      target: { value: "-6" },
    });
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 700));
    });
    expect(backend.commitGraph).not.toHaveBeenCalled();
    expect((screen.getByRole("button", { name: "Save changes" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it.each(["planning", "committing"])(
    "coalesces edits during automatic save %s without a review warning",
    async (phase) => {
      const saved = demoSession;
      const { backend } = await fixture(saved);
      let running = false;
      const snapshot = backend.snapshot;
      backend.snapshot = vi.fn(async () => {
        const value = await snapshot();
        return { ...value, status: { ...value.status, activeSessionIds: running ? [saved.id] : [] } };
      });
      const startSession = backend.startSession;
      backend.startSession = vi.fn(async () => {
        running = true;
        return startSession();
      });
      let releasePlan: () => void = () => {};
      const planGate = new Promise<void>((resolve) => {
        releasePlan = resolve;
      });
      const planGraph = backend.planGraph;
      let planCalls = 0;
      backend.planGraph = vi.fn(async (candidate: typeof demoSession) => {
        planCalls += 1;
        if (phase === "planning" && planCalls === 1) await planGate;
        return planGraph(candidate);
      });
      const commitGraph = backend.commitGraph;
      let commitCalls = 0;
      backend.commitGraph = vi.fn(async (...args: Parameters<typeof commitGraph>) => {
        commitCalls += 1;
        if (phase === "committing" && commitCalls === 1) await planGate;
        return commitGraph(...args);
      });
      await renderReady(
        <App
          backend={{
            ...backend,
            prepareNativePaths: async (sessionId: string) => ({
              sessionId,
              generation: 1,
              state: "configured-stopped" as const,
              worker: "paths" as const,
              prepared: true,
              pathCount: 2,
              sourceNodeIds: ["mic"],
              branchNodeIds: ["voice", "headphones"],
              renderEndpointIds: ["headphones"],
            }),
            listProcessors: async () => [gainProcessor],
          }}
        />,
      );
      await screen.findByRole("heading", { name: saved.name });
      start();
      await messageBar().findByText(/Audio session is running/);
      fireEvent.click(await screen.findByLabelText("Voice gain, Gain"));
      const slider = await screen.findByRole("slider", { name: "Gain slider" });
      fireEvent.change(slider, { target: { value: "-3" } });
      await waitFor(() => expect(backend.planGraph).toHaveBeenCalledTimes(1), { timeout: 3000 });
      if (phase === "committing") await waitFor(() => expect(backend.commitGraph).toHaveBeenCalledTimes(1));
      // The first automatic save is still in flight; this edit must not trigger
      // a second concurrent save or a review warning.
      fireEvent.change(slider, { target: { value: "-9" } });
      releasePlan();
      await waitFor(() => expect(backend.commitGraph).toHaveBeenCalledTimes(phase === "committing" ? 2 : 1), {
        timeout: 4000,
      });
      expect(
        backend.planGraph.mock.calls.at(-1)?.[0].nodes.find((node) => node.id === "voice")?.parameters.gainDb,
      ).toBe(-9);
      expect(document.body.textContent).not.toMatch(/Your edits changed during review/);
      expect(document.body.textContent).not.toMatch(/Checking route before saving/);
    },
  );

  it("hydrates a real saved session even when its revision is below the preview revision", async () => {
    const { backend } = await fixture({ ...demoSession, revision: 0, name: "Real saved session" });
    await renderReady(<App backend={backend} />);
    fireEvent.click(screen.getByRole("tab", { name: "Session" }));
    await waitFor(() =>
      expect((sessionPanel().getByLabelText("Choose session") as HTMLSelectElement).selectedOptions[0].text).toBe(
        "Real saved session",
      ),
    );
    expect(screen.getByRole("heading", { name: "Real saved session" })).toBeTruthy();
  });

  it("preserves local edits and shows a conflict when an external commit arrives", async () => {
    const { backend, changeSaved, refresh } = await fixture();
    await renderReady(<App backend={backend} />);
    await waitFor(() => expect(backend.subscribe).toHaveBeenCalled());
    fireEvent.click(screen.getByRole("tab", { name: "Session" }));
    fireEvent.click(sessionPanel().getByRole("button", { name: "Rename" }));
    fireEvent.change(sessionPanel().getByLabelText("Session name"), { target: { value: "My unsaved name" } });
    changeSaved();
    await act(async () => refresh());
    await messageBar().findByText(/Your edits are kept/);
    expect((sessionPanel().getByLabelText("Session name") as HTMLInputElement).value).toBe("My unsaved name");
    fireEvent.click(sessionPanel().getByRole("button", { name: "Revert edits" }));
    expect((sessionPanel().getByLabelText("Session name") as HTMLInputElement).value).toBe("Changed externally");
  });

  it("previews an unsaved graph without saving it and preserves it across snapshots", async () => {
    const { backend, refresh } = await fixture();
    const view = await renderReady(<App backend={backend} />);
    await waitFor(() => expect(backend.listSessions).toHaveBeenCalled());
    addGain();
    const count = view.container.querySelectorAll(".react-flow__node").length;
    start();
    await waitFor(() =>
      expect(backend.startSession).toHaveBeenCalledWith(
        demoSession.id,
        expect.any(String),
        expect.objectContaining({ nodes: expect.arrayContaining([expect.objectContaining({ kind: "gain" })]) }),
      ),
    );
    await messageBar().findByText(/Temporary preview is running.*saved session is unchanged/);
    await act(async () => refresh());
    await waitFor(() => expect(backend.snapshot.mock.calls.length).toBeGreaterThan(1));
    expect(view.container.querySelectorAll(".react-flow__node").length).toBe(count);
    expect(messageBar().getByText(/Temporary preview is running/)).toBeTruthy();
    expect((await backend.snapshot()).session.revision).toBe(demoSession.revision);
  });

  it("commits a changed graph, immediately reconciles its revision, and starts without losing nodes", async () => {
    const { backend, refresh } = await fixture();
    const view = await renderReady(<App backend={backend} />);
    await waitFor(() => expect(backend.listSessions).toHaveBeenCalled());
    addGain();
    const count = view.container.querySelectorAll(".react-flow__node").length;
    fireEvent.click(screen.getByRole("tab", { name: "Session" }));
    fireEvent.click(within(document.querySelector<HTMLElement>(".topbar")!).getByRole("button", { name: "Save" }));
    await messageBar().findByText(/Route saved/);
    start();
    await waitFor(() => expect(backend.startSession).toHaveBeenCalledWith(demoSession.id, expect.any(String)));
    await messageBar().findByText(/Audio session is running/);
    await act(async () => refresh());
    expect(view.container.querySelectorAll(".react-flow__node").length).toBe(count);
    expect(messageBar().getByText(/Audio session is running/)).toBeTruthy();
  });

  it("points users to the device in Properties without starting a simulated session when audio is unprepared", async () => {
    const { backend } = await fixture();
    backend.prepareNativePaths = vi.fn(async () => {
      throw new AudioRouterRpcError({
        code: -32000,
        message: "choose the device for headphones in its Properties",
        data: {
          code: "nodeNotReady",
          fieldPath: null,
          resourceIds: ["headphones"],
          retryable: false,
          remediation: "choose the device",
        },
      });
    });
    await renderReady(<App backend={backend} />);
    await waitFor(() => expect(backend.listSessions).toHaveBeenCalled());
    start();
    await messageBar().findByText(/choose the device for headphones in its Properties/i);
    expect(backend.startSession).not.toHaveBeenCalled();
  });

  it("stops an unexpected simulated runtime and never calls it audio success", async () => {
    const { backend } = await fixture();
    await renderReady(
      <App
        backend={{
          ...backend,
          startSession: async () => ({ sessionId: demoSession.id, state: "running", generation: 1, runtime: "fake" }),
        }}
      />,
    );
    await waitFor(() => expect(backend.listSessions).toHaveBeenCalled());
    start();
    await messageBar().findByText(/No audio played/);
    expect(backend.stopSession).toHaveBeenCalledWith(demoSession.id, expect.any(String));
    expect(screen.queryByText(/Audio session is running/)).toBeNull();
  });
});

describe("switching sessions", () => {
  const other = { ...structuredClone(demoSession), id: "other-session", name: "Other Session" };
  // One backend audio adapter, attached to whichever session prepared it, as
  // in the control plane: it stays attached after Stop until detached.
  async function twoSessions() {
    const { backend } = await fixture();
    const native = { sessionId: demoSession.id as string | null, adapter: "configured-stopped" as string };
    let running: string | null = null;
    const snapshot = backend.snapshot;
    const diagnostics = backend.refreshDiagnostics;
    const audio = {
      ...backend,
      listSessions: vi.fn(async () => [structuredClone(demoSession), structuredClone(other)]),
      snapshot: vi.fn(async () => {
        const value = await snapshot();
        return { ...value, status: { ...value.status, activeSessionIds: running ? [running] : [] } };
      }),
      refreshDiagnostics: vi.fn(async (): Promise<DiagnosticsSnapshot> => ({
        ...(await diagnostics()),
        nativeSessionId: native.sessionId,
        nativeAdapter: (native.sessionId
          ? native.adapter
          : "implemented-not-activated") as DiagnosticsSnapshot["nativeAdapter"],
        nativeAdapterKind: native.sessionId ? "endpoint" : null,
      })),
      prepareNativePaths: vi.fn(async (sessionId: string) => {
        if (native.sessionId && native.sessionId !== sessionId)
          throw new Error("native endpoint worker limit reached or session is already attached");
        native.sessionId = sessionId;
        native.adapter = "configured-stopped";
        return {
          sessionId,
          state: "configured-stopped" as const,
          worker: "endpoint" as const,
          prepared: true,
          generation: 1,
          pathCount: 1,
          sourceNodeIds: ["mic"],
          branchNodeIds: ["headphones"],
          renderEndpointIds: ["headphones"],
        };
      }),
      detachNativeEndpoint: vi.fn(async (sessionId: string) => {
        if (native.sessionId !== sessionId) throw new Error("native endpoint worker is not attached to this session");
        native.sessionId = null;
        return { sessionId, state: "detached" as const };
      }),
      startSession: vi.fn(async (sessionId: string) => {
        if (native.sessionId !== sessionId) throw new Error("native worker is already attached");
        running = sessionId;
        native.adapter = "running";
        return { sessionId, state: "running" as const, generation: 1, runtime: "native" as const };
      }),
      stopSession: vi.fn(async (sessionId: string) => {
        if (running === sessionId) running = null;
        native.adapter = "configured-stopped";
        return { sessionId, state: "stopped" as const, runtime: "native" as const, recorders: [] };
      }),
    };
    for (const id of [demoSession.id, other.id])
      window.localStorage.setItem(
        `audiorouter.ui.endpoint-binding.${id}`,
        JSON.stringify({ captureEndpointId: "microphone", renderEndpointId: "headphones" }),
      );
    return { audio, native };
  }
  const chooseSession = (id: string) => {
    fireEvent.click(screen.getByRole("tab", { name: "Session" }));
    fireEvent.change(screen.getByLabelText("Choose session"), { target: { value: id } });
  };

  it("stops the running session and releases its audio, then plays the new one on Play", async () => {
    const { audio, native } = await twoSessions();
    await renderReady(<App backend={audio} />);
    await waitFor(() => expect(audio.listSessions).toHaveBeenCalled());
    start();
    await messageBar().findByText(/Audio session is running/);
    chooseSession(other.id);
    fireEvent.click(await screen.findByRole("button", { name: "Stop and switch" }));
    await messageBar().findByText(/Check Recordings for finalization results\. Press Play to start "Other Session"/);
    expect(audio.stopSession).toHaveBeenCalledWith(demoSession.id, expect.any(String));
    expect(audio.detachNativeEndpoint).toHaveBeenCalledWith(demoSession.id);
    expect(audio.startSession).toHaveBeenCalledTimes(1);
    expect(native.sessionId).toBeNull();
    start();
    await messageBar().findByText(/Audio session is running/);
    expect(audio.startSession).toHaveBeenLastCalledWith(other.id, expect.any(String));
    // Going back works the same way.
    chooseSession(demoSession.id);
    fireEvent.click(await screen.findByRole("button", { name: "Stop and switch" }));
    await messageBar().findByText(/Check Recordings for finalization results\. Press Play to start/);
    start();
    await waitFor(() => expect(audio.startSession).toHaveBeenLastCalledWith(demoSession.id, expect.any(String)));
  });

  it("Play releases a stopped adapter that another session left attached", async () => {
    const { audio, native } = await twoSessions();
    native.sessionId = other.id;
    await renderReady(<App backend={audio} />);
    await waitFor(() => expect(audio.listSessions).toHaveBeenCalled());
    start();
    await messageBar().findByText(/Audio session is running/);
    expect(audio.detachNativeEndpoint).toHaveBeenCalledWith(other.id);
    expect(audio.detachNativeEndpoint.mock.invocationCallOrder[0]).toBeLessThan(
      audio.startSession.mock.invocationCallOrder[0],
    );
  });

  it("Play does not take over audio another session is playing", async () => {
    const { audio, native } = await twoSessions();
    native.sessionId = other.id;
    native.adapter = "running";
    await renderReady(<App backend={audio} />);
    await waitFor(() => expect(audio.listSessions).toHaveBeenCalled());
    start();
    await messageBar().findByText(/"Other Session" is playing\. Stop it first/);
    expect(audio.detachNativeEndpoint).not.toHaveBeenCalled();
    expect(audio.startSession).not.toHaveBeenCalled();
  });

  it("keeps the session when the running one cannot be stopped", async () => {
    const { audio } = await twoSessions();
    audio.stopSession = vi.fn(async () => {
      throw new Error("stop refused");
    });
    await renderReady(<App backend={audio} />);
    await waitFor(() => expect(audio.listSessions).toHaveBeenCalled());
    start();
    await messageBar().findByText(/Audio session is running/);
    chooseSession(other.id);
    fireEvent.click(await screen.findByRole("button", { name: "Stop and switch" }));
    await messageBar().findByText(/stop refused/i);
    expect((screen.getByLabelText("Choose session") as HTMLSelectElement).value).toBe(demoSession.id);
  });
});

describe("Reconnect", () => {
  it("shows that it is reconnecting and reports the result", async () => {
    const { backend, refresh } = await fixture();
    await renderReady(<App backend={backend} />);
    await waitFor(() => expect(backend.listSessions).toHaveBeenCalled());
    const working = backend.snapshot.getMockImplementation()!;
    const reconnect = await loseConnection(backend, refresh);
    backend.snapshot.mockImplementation(working);
    const calls = backend.snapshot.mock.calls.length;
    fireEvent.click(reconnect);
    await messageBar().findByText(/Reconnected\. Sessions, devices and audio status are up to date\./);
    expect(backend.snapshot.mock.calls.length).toBeGreaterThan(calls);
    expect(reconnectButtons()).toHaveLength(0);
  }, 20000);

  it("reports a failed reconnect instead of doing nothing visible", async () => {
    const { backend, refresh } = await fixture();
    await renderReady(<App backend={backend} />);
    await waitFor(() => expect(backend.listSessions).toHaveBeenCalled());
    const reconnect = await loseConnection(backend, refresh);
    fireEvent.click(reconnect);
    await messageBar().findByText(/Reconnect failed/, undefined, { timeout: 15000 });
  }, 20000);

  it("does not offer Reconnect while the connection is healthy", async () => {
    const { backend } = await fixture();
    await renderReady(<App backend={backend} />);
    await waitFor(() => expect(backend.listSessions).toHaveBeenCalled());
    expect(reconnectButtons()).toHaveLength(0);
  });
});

const reconnectButtons = () =>
  within(document.querySelector(".topbar") as HTMLElement).queryAllByRole("button", { name: "Reconnect" });

/** Makes the next snapshot fail, which is what brings the Reconnect button up. */
async function loseConnection(backend: { snapshot: ReturnType<typeof vi.fn> }, refresh: () => void) {
  backend.snapshot.mockImplementation(async () => {
    throw new Error("pipe closed");
  });
  refresh();
  return within(document.querySelector(".topbar") as HTMLElement).findByRole(
    "button",
    { name: "Reconnect" },
    { timeout: 15000 },
  );
}
