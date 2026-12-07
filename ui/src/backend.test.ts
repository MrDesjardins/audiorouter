import { describe, expect, expectTypeOf, it, vi } from "vitest";
import {
  createDisconnectedBackend,
  createLiveBackend,
  createLiveBackendFromTransport,
  formatUiError,
  isRevisionConflict,
  isSessionNotStopped,
  rememberDeviceNames,
  SnapshotCache,
  type UiBackend,
  notReadyNode,
  lostBackend,
  plainErrors,
  plainSentence,
} from "./backend";
import { AudioRouterRpcError, type MethodParams } from "@audiorouter/contracts";
import { demoSession } from "./fixtures";
import { isDeviceAccessDenied } from "./DeviceAccess";
import { applyGraphDraft, describeDraftChanges, setNodeDraftFlag, setNodeDraftParameter } from "./draft";

describe("disconnected backend", () => {
  it("returns safe local state and an empty event cursor", async () => {
    const backend = createDisconnectedBackend();
    const snapshot = await backend.snapshot();
    expect(backend.connected).toBe(false);
    expect(snapshot.status.privacyMute.muted).toBe(true);
    expect(snapshot.diagnostics.schedulerTelemetry).toBeNull();
    expect(snapshot.session.id).toBe(demoSession.id);
    expect(await backend.listRecordings()).toEqual([]);
    expect(await backend.listSessions()).toEqual(expect.arrayContaining([demoSession]));
    expect(await backend.listApplications()).toEqual([]);
    await expect(backend.previewRecording("recording")).rejects.toThrow("recording preview is unavailable");
    await expect(backend.clearRecoverySafeMode()).rejects.toThrow("recovery safe-mode clearing is unavailable");
    expect(await backend.subscribe()).toEqual({ backendEpoch: 0, events: [], nextSequence: 0 });
    await expect(backend.planGraph(demoSession)).rejects.toThrow("backend is disconnected");
    await expect(backend.commitGraph("plan-1", demoSession.revision, "ui-op")).rejects.toThrow(
      "backend is disconnected",
    );
  });
});

describe("UI error formatting", () => {
  const PLAIN_ERRORS = plainErrors();
  const rpc = (message: string, code: string | null, hresult?: number) =>
    new AudioRouterRpcError({
      code: code ? -32000 : -32602,
      message,
      ...(code
        ? {
            data: {
              code,
              fieldPath: null,
              resourceIds: [],
              retryable: false,
              remediation: "inspect the error code and correct or explicitly retry the operation",
              ...(hresult === undefined ? {} : { hresult }),
            },
          }
        : {}),
    });
  // A shown error is a sentence with no code, HRESULT or Rust wrapper (owner, first-time
  // walk-through: "select a running application…" and "…does not match the enabled node's
  // identity" reached the screen as raw backend text).
  const plain = (text: string) => {
    expect(text).toMatch(/^["“A-Z]/);
    expect(text).toMatch(/[.!?]$/);
    expect(text).not.toMatch(/\[[a-z]+[A-Za-z]*[,\]]|0x[0-9A-F]{8}|HRESULT|\w+\("|InvalidRequest|Store\(/);
  };
  it("shows every backend error code as a plain sentence with a next step", () => {
    const codes = [...Object.keys(PLAIN_ERRORS), "invalidRequest", "invalidGraph", "nodeNotReady", "someFutureCode"];
    for (const code of codes) {
      const text = formatUiError(
        rpc("IAudioClient::Initialize failed with Windows audio HRESULT 0x88890008: format", code, 0x88890008),
        "fallback",
      );
      if (code in PLAIN_ERRORS) plain(text);
      expect(text, code).not.toContain("[");
      expect(text, code).not.toContain("inspect the error code");
    }
  });
  it("reads a plain string rejection from the desktop shell", () => {
    expect(formatUiError("a recording is still finishing", "fallback")).toBe("A recording is still finishing.");
    expect(formatUiError("  ", "fallback")).toBe("fallback");
  });

  it("treats inherited object property names as unknown wire error codes", () => {
    for (const code of ["constructor", "__proto__", "toString"])
      expect(formatUiError(rpc("operation failed", code), "fallback")).toBe(
        "Operation failed. Try again. If it keeps happening, Settings → Logs and support has the details to send with a report.",
      );
  });

  it("turns raw and debug-wrapped backend text into a sentence", () => {
    expect(
      formatUiError(rpc("application capture binding does not match the enabled node's identity", null), "x"),
    ).toBe("Application capture binding does not match the enabled node's identity.");
    expect(formatUiError(rpc('Store(InvalidGraph("edge e1 has no source"))', "invalidGraph"), "x")).toBe(
      "Edge e1 has no source. The route was not saved. Fix it on the canvas, then press Save.",
    );
    plain(formatUiError(rpc('Json("expected value at line 1")', "someFutureCode"), "x"));
    expect(formatUiError(rpc("Play stopped", "someFutureCode"), "x")).toContain("Settings → Logs and support");
    // A plain Error can still begin with a bare wire code; never show the code.
    const rawRoot = formatUiError(new Error("invalidRoot C:\\plugins"), "Plugin scan failed");
    expect(rawRoot).toBe(plainErrors().invalidRoot);
    expect(rawRoot).not.toContain("invalidRoot");
    // A normal sentence starting with a capital is not mistaken for a code.
    expect(formatUiError(new Error("Other things changed"), "x")).toBe("Other things changed.");
    expect(plainSentence("")).toBe("Something went wrong.");
    expect(plainSentence("already a sentence!")).toBe("Already a sentence!");
  });
  it("names the device in a plain audio error when the device list knows it", () => {
    rememberDeviceNames([{ id: "usb-mic", name: "USB Mic", direction: "capture" }] as never);
    const error = new AudioRouterRpcError({
      code: -32000,
      message: "IAudioClient::Initialize failed",
      data: {
        code: "unsupportedFormat",
        fieldPath: null,
        resourceIds: ["usb-mic"],
        retryable: false,
        remediation: "",
        hresult: 0x88890008,
      },
    });
    expect(formatUiError(error, "x")).toMatch(/^"USB Mic": This device uses a sound format/);
  });
  it("explains a save rejected because an audio file is still importing", () => {
    // CI flake on 720a6d9d: Save during an upload showed this raw backend text.
    const message = formatUiError(new Error("nodes[3].parameters.mediaId: parameter is invalid"), "Save failed");
    expect(message).toContain("An audio file is not ready yet");
    expect(message).not.toContain("nodes[");
    expect(formatUiError(new Error("nodes[0].parameters.gainDb: parameter is invalid"), "Save failed")).toContain(
      "A tool setting (gainDb)",
    );
  });
  it("explains an already-prepared worker without guessing a second process", () => {
    const message = formatUiError(new Error("native worker is already attached"), "Start failed");
    expect(message).toContain("Stop playback, then try Play again");
    expect(message).not.toContain("worker");
    expect(message).not.toContain("instance");
  });
  it("explains how to recover an invalidated exact endpoint", () => {
    const error = new AudioRouterRpcError({
      code: -32000,
      message: "Windows audio error 0x88890004",
      data: {
        code: "deviceInvalidated",
        fieldPath: null,
        resourceIds: [],
        retryable: true,
        remediation: "Refresh endpoint inventory.",
        hresult: 0x88890004,
      },
    });
    expect(formatUiError(error, "Start failed")).toContain("select the exact input and output again");
  });

  it("gives an actionable explanation for an occupied audio endpoint", () => {
    const error = new AudioRouterRpcError({
      code: -32010,
      message: "Windows audio endpoint enumeration failed.",
      data: {
        code: "deviceInUse",
        fieldPath: null,
        resourceIds: [],
        retryable: true,
        remediation: "Retry after the owning stream releases the endpoint.",
        hresult: 0x8889000a,
      },
    });
    expect(formatUiError(error, "fallback")).toBe(
      "The selected audio device is in use by another application. Choose a different device in the Properties of the output tool, or release this exact device in the application using it, then prepare it again.",
    );
  });

  it("names the exact device another application holds, from the last device list", () => {
    const busy = (resourceIds: string[]) =>
      new AudioRouterRpcError({
        code: -32000,
        message: "audio endpoint is busy",
        data: {
          code: "deviceInUse",
          fieldPath: null,
          resourceIds,
          retryable: true,
          remediation: "",
          hresult: 0x8889000a,
        },
      });
    const format = {
      tag: 3,
      channels: 2,
      sampleRateHz: 48000,
      bitsPerSample: 32,
      bytesPerFrame: 8,
      channelMask: 3,
      subformat: null,
    } as never;
    rememberDeviceNames([
      {
        id: "cable-input",
        name: "CABLE Input (VB-Audio Virtual Cable)",
        direction: "render",
        state: "active",
        defaultRoles: [],
        format,
        periods: null as never,
      },
      {
        id: "mic",
        name: "Microphone (PD200X)",
        direction: "capture",
        state: "active",
        defaultRoles: [],
        format,
        periods: null as never,
      },
    ]);
    expect(formatUiError(busy(["cable-input"]), "fallback")).toContain(
      '"CABLE Input (VB-Audio Virtual Cable)" is in use by another application',
    );
    expect(formatUiError(busy(["cable-input"]), "fallback")).toContain(
      "Playback → CABLE Input (VB-Audio Virtual Cable) → Properties → Advanced",
    );
    expect(formatUiError(busy(["mic"]), "fallback")).toContain("Recording → Microphone (PD200X)");
    // An unknown device keeps the generic guidance.
    expect(formatUiError(busy(["gone"]), "fallback")).toContain(
      "The selected audio device is in use by another application.",
    );
    // No 16ch twin in the list: no VB-Cable twin hint.
    expect(formatUiError(busy(["cable-input"]), "fallback")).not.toContain("twin");
  });

  it("points at the VB-Cable 16ch twin of the same cable when it exists", () => {
    const busy = new AudioRouterRpcError({
      code: -32000,
      message: "audio endpoint is busy",
      data: {
        code: "deviceInUse",
        fieldPath: null,
        resourceIds: ["cable-input"],
        retryable: true,
        remediation: "",
        hresult: 0x8889000a,
      },
    });
    const format = {
      tag: 3,
      channels: 2,
      sampleRateHz: 48000,
      bitsPerSample: 32,
      bytesPerFrame: 8,
      channelMask: 3,
      subformat: null,
    } as never;
    const render = (id: string, name: string) => ({
      id,
      name,
      direction: "render" as const,
      state: "active" as const,
      defaultRoles: [],
      format,
      periods: null as never,
    });
    rememberDeviceNames([
      render("cable-input", "CABLE Input (VB-Audio Virtual Cable)"),
      render("cable-16", "CABLE In 16ch (VB-Audio Virtual Cable)"),
      render("cable-a-16", "CABLE-A In 16ch (VB-Audio Virtual Cable A)"),
    ]);
    const text = formatUiError(busy, "fallback");
    expect(text).toContain('its twin "CABLE In 16ch (VB-Audio Virtual Cable)" (the same cable)');
    expect(text).toContain('set that application to "CABLE Input (VB-Audio Virtual Cable)"');
    // Another cable's 16ch endpoint is not this cable's twin.
    expect(text).not.toContain("CABLE-A In 16ch");
  });

  it("explains an unsupported audio route without blaming channel counts", () => {
    expect(formatUiError(new Error("native graph rejected: UnsupportedTopology"), "Start failed")).toContain(
      "audio combination",
    );
  });

  it("uses the fallback for non-error failures", () => {
    expect(formatUiError({ reason: "bad failure" }, "Inventory unavailable")).toBe("Inventory unavailable");
    expect(formatUiError(undefined, "Inventory unavailable")).toBe("Inventory unavailable");
  });

  it("recognizes revision conflicts from structured error data", () => {
    const error = new AudioRouterRpcError({
      code: -32010,
      message: "The graph revision changed.",
      data: {
        code: "revisionConflict",
        fieldPath: null,
        resourceIds: ["session"],
        retryable: true,
        remediation: "Refresh the session and review the draft.",
      },
    });
    expect(isRevisionConflict(error)).toBe(true);
    expect(formatUiError(error, "Graph update failed")).toBe(
      "Another save changed this route, so your save was not applied. Your edits are kept. Compare them with the latest saved route, then save again.",
    );
    expect(isRevisionConflict(new Error("revisionConflict"))).toBe(false);
  });

  it("recognizes the stopped-session refusal from structured data", () => {
    const error = new AudioRouterRpcError({
      code: -32602,
      message: "this graph commit requires its session to be stopped",
      data: {
        code: "sessionNotStopped",
        fieldPath: null,
        resourceIds: [],
        retryable: false,
        remediation: "stop the named session",
      },
    });
    expect(isSessionNotStopped(error)).toBe(true);
    expect(isSessionNotStopped(new Error("this graph commit requires its session to be stopped"))).toBe(false);
    expect(isSessionNotStopped(new Error("session to be stopped"))).toBe(false);
  });

  it("names the required permission once when the message has no scope", () => {
    const error = new AudioRouterRpcError({
      code: -32001,
      message: "refused",
      data: {
        code: "permissionDenied",
        fieldPath: null,
        resourceIds: [],
        retryable: false,
        remediation: "request the required permission scope",
      },
    });
    expect(formatUiError(error, "fallback")).toBe(
      "Permission denied: this app is not granted the required permission needed for this action, so the backend refused it. Nothing was changed.",
    );
  });
});

describe("structured errors through the transport", () => {
  it("keeps the permission scope from the transport response to the consent check", async () => {
    const transport = {
      send: async (request: { id?: unknown }) => ({
        jsonrpc: "2.0",
        id: request.id ?? null,
        error: {
          code: -32001,
          message: "permission denied: DeviceAdministration",
          data: {
            code: "permissionDenied",
            fieldPath: null,
            resourceIds: [],
            retryable: false,
            remediation: "request the required permission scope for the target operation",
            permissionScope: "deviceAdministration",
          },
        },
      }),
    };
    const backend = createLiveBackendFromTransport(transport as never, "session");
    let caught: unknown;
    try {
      await backend.prepareNativeEndpoint!("session", "capture", "render");
    } catch (error) {
      caught = error;
    }
    expect(caught).toBeInstanceOf(AudioRouterRpcError);
    expect((caught as AudioRouterRpcError).data?.permissionScope).toBe("deviceAdministration");
    expect(isDeviceAccessDenied(caught)).toBe(true);
  });
});

describe("snapshot cache", () => {
  it("shows an error the backend answered at startup without the thirty-second wait", async () => {
    vi.useFakeTimers();
    try {
      const cache = new SnapshotCache();
      const backend: UiBackend = {
        ...createDisconnectedBackend(),
        snapshot: vi.fn().mockRejectedValue(new AudioRouterRpcError({ code: -32000, message: "Worker unavailable" })),
      };
      const pending = cache.refresh(backend, undefined, { startup: true });
      await vi.advanceTimersByTimeAsync(1_000);
      await expect(pending).resolves.toMatchObject({ stale: true, error: "Worker unavailable." });
      expect(backend.snapshot).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });
  it("ends startup retries after thirty seconds and preserves the last error", async () => {
    vi.useFakeTimers();
    try {
      const cache = new SnapshotCache();
      const backend: UiBackend = {
        ...createDisconnectedBackend(),
        snapshot: vi.fn().mockRejectedValue(new Error("backend unavailable")),
      };
      const pending = cache.refresh(backend, undefined, { startup: true });
      await vi.advanceTimersByTimeAsync(29_999);
      expect(cache.current().error).toBeNull();
      await vi.advanceTimersByTimeAsync(1);
      await expect(pending).resolves.toMatchObject({ stale: true, error: "Backend unavailable." });
      const calls = vi.mocked(backend.snapshot).mock.calls.length;
      await vi.advanceTimersByTimeAsync(10_000);
      expect(backend.snapshot).toHaveBeenCalledTimes(calls);
    } finally {
      vi.useRealTimers();
    }
  });

  it("abandons startup retries when a newer refresh succeeds", async () => {
    vi.useFakeTimers();
    try {
      const cache = new SnapshotCache();
      const snapshot = await createDisconnectedBackend().snapshot();
      const backend: UiBackend = {
        ...createDisconnectedBackend(),
        snapshot: vi.fn().mockRejectedValueOnce(new Error("starting")).mockResolvedValue(snapshot),
      };
      const startup = cache.refresh(backend, undefined, { startup: true });
      await vi.advanceTimersByTimeAsync(0);
      await cache.refresh(backend);
      await vi.advanceTimersByTimeAsync(30_000);
      await expect(startup).resolves.toMatchObject({ stale: false, snapshot });
      expect(backend.snapshot).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps startup pending while a healthy backend takes two seconds to open", async () => {
    vi.useFakeTimers();
    try {
      const cache = new SnapshotCache();
      const base = createDisconnectedBackend();
      const expected = await base.snapshot();
      const started = Date.now();
      const backend: UiBackend = {
        ...base,
        connected: true,
        snapshot: vi.fn(async () => {
          if (Date.now() - started < 2000) throw new Error("pipe is starting");
          return expected;
        }),
      };
      const pending = cache.refresh(backend, undefined, { startup: true });
      await vi.advanceTimersByTimeAsync(1900);
      expect(cache.current().error).toBeNull();
      await vi.advanceTimersByTimeAsync(2000);
      await expect(pending).resolves.toMatchObject({ stale: false, error: null, snapshot: expected });
    } finally {
      vi.useRealTimers();
    }
  });

  it("retries a startup pipe race with bounded asynchronous attempts", async () => {
    const cache = new SnapshotCache();
    const disconnected = createDisconnectedBackend();
    const expected = await disconnected.snapshot();
    let attempts = 0;
    const flaky: UiBackend = {
      ...disconnected,
      connected: true,
      snapshot: async () => {
        attempts += 1;
        if (attempts < 3) throw new Error("pipe is still starting");
        return expected;
      },
    };
    const result = await cache.refresh(flaky);
    expect(attempts).toBe(3);
    expect(result.stale).toBe(false);
    expect(result.snapshot?.session.id).toBe(demoSession.id);
  });

  it("retains the last snapshot when refresh fails", async () => {
    const cache = new SnapshotCache();
    const first = await cache.refresh(createDisconnectedBackend());
    const failing: UiBackend = {
      connected: true,
      snapshot: async () => {
        throw new Error("pipe closed");
      },
      refreshDiagnostics: async () => {
        throw new Error("pipe closed");
      },
      subscribe: async () => ({ backendEpoch: 0, events: [], nextSequence: 0 }),
      inspectRoute: async () => null,
      planGraph: async () => {
        throw new Error("not connected");
      },
      commitGraph: async () => {
        throw new Error("not connected");
      },
      listRecordings: async () => [],
      listRecorders: async () => [],
      listRecordingRecovery: async () => ({ items: [], nextCursor: null }),
      listSessions: async () => [],
      listApplications: async () => [],
      listDevices: async () => [],
      listProcessors: async () => [],
      processorResponse: async () => ({ frequenciesHz: [], magnitudeDb: [] }),
      listPresets: async () => {
        throw new Error("not connected");
      },
      scanPlugins: async () => {
        throw new Error("not connected");
      },
      listPlugins: async () => {
        throw new Error("not connected");
      },
      retryPlugins: async () => {
        throw new Error("not connected");
      },
      inspectPlugin: async () => {
        throw new Error("not connected");
      },
      describePluginParameters: async () => {
        throw new Error("not connected");
      },
      preparePluginUpdate: async () => {
        throw new Error("not connected");
      },
      listVirtualDevices: async () => [],
      planVirtualDevice: async () => {
        throw new Error("not connected");
      },
      applyVirtualDevice: async () => {
        throw new Error("not connected");
      },
      provisionVirtualDevice: async () => {
        throw new Error("not connected");
      },
      removeVirtualDevice: async () => {
        throw new Error("not connected");
      },
      listVirtualRoutes: async () => ({ revision: 0, routes: [] }),
      replaceVirtualRoutes: async () => {
        throw new Error("not connected");
      },
      previewRecording: async () => {
        throw new Error("not connected");
      },
      setPrivacyMute: async () => {
        throw new Error("not connected");
      },
      clearRecoverySafeMode: async () => {
        throw new Error("not connected");
      },
      removeRecordingEntry: async () => {
        throw new Error("not connected");
      },
      recycleRecording: async () => {
        throw new Error("not connected");
      },
      createRecorder: async () => {
        throw new Error("not connected");
      },
      startNodeRecording: async () => {
        throw new Error("not connected");
      },
      stopNodeRecording: async () => {
        throw new Error("not connected");
      },
      armRecorder: async () => {
        throw new Error("not connected");
      },
      startRecorder: async () => {
        throw new Error("not connected");
      },
      pauseRecorder: async () => {
        throw new Error("not connected");
      },
      resumeRecorder: async () => {
        throw new Error("not connected");
      },
      splitRecorder: async () => {
        throw new Error("not connected");
      },
      stopRecorder: async () => {
        throw new Error("not connected");
      },
      createSession: async () => {
        throw new Error("not connected");
      },
      duplicateSession: async () => {
        throw new Error("not connected");
      },
      deleteSession: async () => {
        throw new Error("not connected");
      },
      startSession: async () => {
        throw new Error("not connected");
      },
      stopSession: async () => {
        throw new Error("not connected");
      },
      exportSession: async () => {
        throw new Error("not connected");
      },
      exportSessionFile: async () => {
        throw new Error("not connected");
      },
      importSessionFile: async () => {
        throw new Error("not connected");
      },
      planSessionImport: async () => {
        throw new Error("not connected");
      },
      commitSessionImport: async () => {
        throw new Error("not connected");
      },
      getStartup: async () => ({ enabled: false, registration: "unavailable", reason: "not connected" }),
      planStartup: async () => {
        throw new Error("not connected");
      },
      applyStartup: async () => {
        throw new Error("not connected");
      },
      getRecordingRecovery: async () => {
        throw new Error("not connected");
      },
      revealRecording: async () => {
        throw new Error("not connected");
      },
      setRecordingMetadata: async () => {
        throw new Error("not connected");
      },
      renameRecording: async () => {
        throw new Error("not connected");
      },
      listGraphHistory: async () => ({ items: [], nextCursor: null }),
      undoGraphPlan: async () => {
        throw new Error("not connected");
      },
      beginAudioUpload: async () => {
        throw new Error("not connected");
      },
      uploadAudioChunk: async () => {
        throw new Error("not connected");
      },
      finishAudioUpload: async () => {
        throw new Error("not connected");
      },
      importTemporaryRecording: async () => {
        throw new Error("not connected");
      },
      transportAudioSource: async () => {
        throw new Error("not connected");
      },
      listClients: async () => [],
      authorizeClient: async () => {
        throw new Error("not connected");
      },
      revokeClient: async () => {
        throw new Error("not connected");
      },
    };
    const second = await cache.refresh(failing);
    expect(first.snapshot?.session.id).toBe(demoSession.id);
    expect(second.snapshot?.session.id).toBe(demoSession.id);
    expect(second.stale).toBe(true);
    expect(second.error).toBe(lostBackend());
  });

  it("does not publish an older concurrent snapshot after a newer refresh", async () => {
    const cache = new SnapshotCache();
    const base = await createDisconnectedBackend().snapshot();
    let releaseOld!: (value: typeof base) => void;
    const oldSnapshot = new Promise<typeof base>((resolve) => {
      releaseOld = resolve;
    });
    const newer = { ...base, session: { ...base.session, name: "new snapshot" } };
    const backend: UiBackend = {
      ...createDisconnectedBackend(),
      snapshot: vi.fn().mockReturnValueOnce(oldSnapshot).mockResolvedValueOnce(newer),
    };
    const oldRefresh = cache.refresh(backend);
    await expect(cache.refresh(backend)).resolves.toMatchObject({ snapshot: { session: { name: "new snapshot" } } });
    releaseOld(base);
    await oldRefresh;
    expect(cache.current().snapshot?.session.name).toBe("new snapshot");
  });

  it("retains structured audio diagnostics when the status refresh fails", async () => {
    const cache = new SnapshotCache();
    const failing: UiBackend = {
      ...createDisconnectedBackend(),
      connected: true,
      snapshot: async () => {
        throw new AudioRouterRpcError({
          code: -32010,
          message: "Audio status unavailable.",
          data: {
            code: "accessDenied",
            fieldPath: null,
            resourceIds: [],
            retryable: false,
            remediation: "Check endpoint access and microphone privacy permissions.",
            hresult: 0x80070005,
          },
        });
      },
    };
    await expect(cache.refresh(failing)).resolves.toMatchObject({
      stale: true,
      error: plainErrors().accessDenied,
    });
  });
});

describe("live event cursor", () => {
  it("loads diagnostics with the live workspace snapshot", async () => {
    const requests: string[] = [];
    const diagnostics = {
      build: "test",
      backend: "control-plane",
      storage: "memory",
      audio: { state: "available", reason: "test" },
      nativeAdapter: "running",
      nativeAdapterKind: "endpoint",
      nativeSessionId: demoSession.id,
      schedulerTelemetry: {
        activeGeneration: 3,
        activeSampleRateHz: 48_000,
        inputOverruns: 0,
        inputUnderruns: 0,
        outputOverruns: 0,
        outputUnderruns: 0,
        processedQuanta: 4,
        repairedSamples: 0,
        xruns: 0,
        processingTimeNsTotal: 12,
        processingTimeNsMax: 4,
        deadlineMisses: 0,
        deadlineLatenessNsTotal: 0,
        deadlineLatenessNsMax: 0,
      },
      privacyMute: { muted: false, persistence: "memory" },
      recovery: { safeMode: false, recentCrashes: 0, persistence: "memory" },
      eventLog: { latestSequence: 2, retained: 2 },
      redacted: true,
    } as const;
    const disconnectedSnapshot = await createDisconnectedBackend().snapshot();
    const client = {
      request: async (method: string) => {
        requests.push(method);
        if (method === "status.get") return { ...disconnectedSnapshot.status, audio: "available" };
        if (method === "system.diagnostics") return diagnostics;
        if (method === "system.describe") return {};
        return demoSession;
      },
    } as never;
    const snapshot = await createLiveBackend(client, demoSession.id).snapshot();
    expect(snapshot.diagnostics.schedulerTelemetry?.processedQuanta).toBe(4);
    expect(requests).toEqual(["status.get", "system.diagnostics", "system.describe", "sessions.get"]);
    const refreshed = await createLiveBackend(client, demoSession.id).refreshDiagnostics();
    expect(refreshed).toEqual(diagnostics);
    expect(requests.at(-1)).toBe("system.diagnostics");
  });

  it("targets the selected session for snapshots, plans, and route inspection", async () => {
    const requests: { method: string; params: unknown }[] = [];
    const client = {
      request: async (method: string, params: unknown) => {
        requests.push({ method, params });
        return {};
      },
    } as never;
    const backend = createLiveBackend(client, "startup-session");
    const candidate = { ...demoSession, id: "selected-session" };
    await backend.snapshot(candidate.id);
    await backend.planGraph(candidate);
    await backend.inspectRoute("out", candidate.id);
    expect(requests.find((request) => request.method === "sessions.get")?.params).toEqual({ sessionId: candidate.id });
    expect(requests.find((request) => request.method === "graph.plan")?.params).toEqual({
      sessionId: candidate.id,
      baseRevision: candidate.revision,
      candidate,
    });
    expect(requests.find((request) => request.method === "routes.inspect")?.params).toEqual({
      sessionId: candidate.id,
      destinationNode: "out",
    });
  });

  it("forwards the backend epoch and bounded cursor to the shared client", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { backendEpoch: 8, events: [], nextSequence: 12 };
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await backend.subscribe(7, demoSession.id, 8, ["graph.committed"]);
    expect(received).toEqual({
      method: "events.subscribe",
      params: {
        afterSequence: 7,
        limit: 500,
        backendEpoch: 8,
        sessionId: demoSession.id,
        categories: ["graph.committed"],
      },
    });
  });

  it("constructs the typed live backend from a host transport", async () => {
    let method = "";
    const backend = createLiveBackendFromTransport(
      {
        send: async (request) => {
          method = request.method;
          return { jsonrpc: "2.0", id: request.id ?? null, result: { backendEpoch: 1, events: [], nextSequence: 0 } };
        },
      },
      demoSession.id,
    );
    await backend.subscribe();
    expect(method).toBe("events.subscribe");
  });

  it("requests a versioned client list only when the caller opts in", async () => {
    const send = vi.fn(async (request) => ({ jsonrpc: "2.0" as const, id: request.id ?? null, result: [] }));
    const backend = createLiveBackendFromTransport({ send }, demoSession.id);
    await backend.listClients();
    await backend.listClients({ includeEnrollmentVersion: true });
    expect(send.mock.calls.map(([request]) => [request.method, request.params])).toEqual([
      ["clients.list", undefined],
      ["clients.list", { includeEnrollmentVersion: true }],
    ]);
  });

  it("sends grant versions and explicit no-row expectations without changing unguarded callers", async () => {
    const send = vi.fn(async (request) => ({
      jsonrpc: "2.0" as const,
      id: request.id ?? null,
      result: { clientId: "studio", role: "observer", revoked: false, allowRecording: false },
    }));
    const backend = createLiveBackendFromTransport({ send }, demoSession.id);
    await backend.authorizeClient("studio", "observer", "legacy");
    await backend.authorizeClient("studio", "observer", "new", false, null);
    await backend.authorizeClient("studio", "editor", "edit", true, "generation-1");
    expect(send.mock.calls.map(([request]) => [request.method, request.params])).toEqual([
      ["clients.authorize", { clientId: "studio", role: "observer", idempotencyKey: "legacy" }],
      [
        "clients.authorize",
        { clientId: "studio", role: "observer", idempotencyKey: "new", expectedEnrollmentVersion: null },
      ],
      [
        "clients.authorize",
        {
          clientId: "studio",
          role: "editor",
          idempotencyKey: "edit",
          allowRecording: true,
          expectedEnrollmentVersion: "generation-1",
        },
      ],
    ]);
  });

  it("lists recordings through the authorized session-scoped API", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return [];
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await backend.listRecordings();
    expect(received).toEqual({ method: "recordings.list", params: { sessionId: demoSession.id, limit: 500 } });
  });

  it("forwards native output fan-out preparation through the shared API", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return {
          sessionId: demoSession.id,
          generation: 3,
          state: "configured-stopped",
          renderEndpointIds: ["render-a", "render-b"],
          outputCount: 2,
        };
      },
    } as never;
    await expect(
      createLiveBackend(client, demoSession.id).prepareNativeOutputs!(demoSession.id, 3, ["render-a", "render-b"]),
    ).resolves.toMatchObject({ outputCount: 2 });
    expect(received).toEqual({
      method: "nativeOutputs.prepare",
      params: { sessionId: demoSession.id, generation: 3, renderEndpointIds: ["render-a", "render-b"] },
    });
  });

  it("normalizes a paged recording response for the existing UI row contract", async () => {
    const row = { id: "take-1" };
    const client = {
      request: async () => ({ items: [row], nextCursor: null }),
    } as never;
    await expect(createLiveBackend(client, demoSession.id).listRecordings()).resolves.toEqual([row]);
  });

  it("follows inventory cursors instead of dropping later pages", async () => {
    const requests: unknown[] = [];
    const client = {
      request: async (method: string, params: unknown) => {
        requests.push({ method, params });
        return requests.length === 1
          ? { items: [demoSession], nextCursor: "session-1" }
          : { items: [{ ...demoSession, id: "session-2" }], nextCursor: null };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).listSessions()).resolves.toEqual([
      demoSession,
      { ...demoSession, id: "session-2" },
    ]);
    expect(requests).toEqual([
      { method: "sessions.list", params: { limit: 500 } },
      { method: "sessions.list", params: { limit: 500, cursor: "session-1" } },
    ]);
  });

  it("rejects a non-advancing inventory cursor", async () => {
    const client = {
      request: async () => ({ items: [demoSession], nextCursor: "same" }),
    } as never;
    await expect(createLiveBackend(client, demoSession.id).listDevices()).rejects.toThrow(
      "non-advancing inventory cursor",
    );
  });

  it("normalizes the bounded session inventory through the shared API", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { items: [demoSession], nextCursor: null };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).listSessions()).resolves.toEqual([demoSession]);
    expect(received).toEqual({ method: "sessions.list", params: { limit: 500 } });
  });

  it("forwards the dedicated processor catalog method", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return [];
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).listProcessors()).resolves.toEqual([]);
    expect(received).toEqual({ method: "processors.list", params: undefined });
  });

  it("forwards the dedicated preset catalog method", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { voiceChains: [], eq: [] };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).listPresets()).resolves.toEqual({ voiceChains: [], eq: [] });
    expect(received).toEqual({ method: "presets.list", params: undefined });
  });

  it("maps application inventory to the canonical read method", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return [];
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    expect(await backend.listApplications()).toEqual([]);
    expect(received).toEqual({ method: "applications.list", params: undefined });
  });

  it("normalizes a paged device response through the bounded discovery API", async () => {
    const device = {
      id: "device-1",
      name: "Test render",
      direction: "render",
      state: "active",
      defaultRoles: [],
      format: { sampleRateHz: 48000, channels: 2, bitsPerSample: 32, formatTag: 65534, bytesPerFrame: 8 },
      periods: { default100ns: 100000, minimum100ns: 20000 },
    };
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { items: [device], nextCursor: null };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).listDevices()).resolves.toEqual([device]);
    expect(received).toEqual({ method: "devices.list", params: { limit: 500 } });
  });

  it("forwards native endpoint detachment for the exact session", async () => {
    let received: unknown;
    const result = { sessionId: demoSession.id, state: "detached" as const };
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return result;
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await expect(backend.detachNativeEndpoint?.(demoSession.id)).resolves.toEqual(result);
    expect(received).toEqual({ method: "nativeEndpoints.detach", params: { sessionId: demoSession.id } });
  });

  it("forwards native endpoint rebinding with exact endpoint IDs", async () => {
    let received: unknown;
    const result = {
      sessionId: demoSession.id,
      state: "configured-stopped" as const,
      captureEndpointId: "capture-1",
      renderEndpointId: "render-1",
    };
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return result;
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await expect(backend.rebindNativeEndpoint?.(demoSession.id, "capture-1", "render-1")).resolves.toEqual(result);
    expect(received).toEqual({
      method: "nativeEndpoints.rebind",
      params: { sessionId: demoSession.id, captureEndpointId: "capture-1", renderEndpointId: "render-1" },
    });
  });

  it("forwards native duplex detachment for the exact session", async () => {
    let received: unknown;
    const result = { sessionId: demoSession.id, state: "detached" as const };
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return result;
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await expect(backend.detachNativeDuplex?.(demoSession.id)).resolves.toEqual(result);
    expect(received).toEqual({ method: "nativeDuplex.detach", params: { sessionId: demoSession.id } });
  });

  it("forwards the bounded native pump with the exact session generation", async () => {
    let received: unknown;
    const result = {
      sessionId: demoSession.id,
      generation: 7,
      packets: 2,
      capturedFrames: 256,
      processedQuanta: 2,
      renderedFrames: 256,
      droppedRenderFrames: 0,
      renderBackpressureEvents: 0,
      recorderChunksDrained: 0,
    };
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return result;
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await expect(backend.pumpNativeEndpoint?.(demoSession.id, 7, 2)).resolves.toEqual(result);
    expect(received).toEqual({
      method: "nativeEndpoints.pump",
      params: { sessionId: demoSession.id, generation: 7, maxPackets: 2 },
    });
  });

  it("forwards independent duplex pump budgets with the exact session generation", async () => {
    let received: unknown;
    const result = {
      sessionId: demoSession.id,
      generation: 8,
      input: {
        packets: 1,
        capturedFrames: 128,
        processedQuanta: 1,
        renderedFrames: 128,
        droppedRenderFrames: 0,
        renderBackpressureEvents: 0,
      },
      output: {
        packets: 2,
        capturedFrames: 256,
        processedQuanta: 2,
        renderedFrames: 256,
        droppedRenderFrames: 0,
        renderBackpressureEvents: 0,
      },
    };
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return result;
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await expect(backend.pumpNativeDuplex?.(demoSession.id, 8, 1, 2)).resolves.toEqual(result);
    expect(received).toEqual({
      method: "nativeDuplex.pump",
      params: { sessionId: demoSession.id, generation: 8, maxInputQuanta: 1, maxOutputPackets: 2 },
    });
  });

  it("forwards the bounded render-source pump with the exact session generation", async () => {
    let received: unknown;
    const result = {
      sessionId: demoSession.id,
      generation: 9,
      packets: 2,
      processedQuanta: 2,
      renderedFrames: 256,
      droppedRenderFrames: 0,
    };
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return result;
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await expect(backend.pumpNativeRenderSource?.(demoSession.id, 9, 2)).resolves.toEqual(result);
    expect(received).toEqual({
      method: "nativeRenderSources.pump",
      params: { sessionId: demoSession.id, generation: 9, maxQuanta: 2 },
    });
  });

  it("forwards explicit plugin scan and inspection requests", async () => {
    const requests: unknown[] = [];
    const client = {
      request: async (method: string, params: unknown) => {
        requests.push({ method, params });
        return method === "plugins.scan"
          ? { directory: "C:\\Plugins", entries: [] }
          : { path: "C:\\Plugins\\demo.vst3", identity: null, error: "NotPe", errorCode: "notPe" };
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await backend.scanPlugins("C:\\Plugins");
    await backend.listPlugins("C:\\Plugins");
    await backend.retryPlugins("C:\\Plugins", "retry-key");
    await backend.inspectPlugin("C:\\Plugins\\demo.vst3");
    expect(requests).toEqual([
      { method: "plugins.scan", params: { directory: "C:\\Plugins" } },
      { method: "plugins.list", params: { directory: "C:\\Plugins" } },
      { method: "plugins.retry", params: { directory: "C:\\Plugins", idempotencyKey: "retry-key" } },
      { method: "plugins.inspect", params: { path: "C:\\Plugins\\demo.vst3" } },
    ]);
  });

  it("normalizes the managed virtual-device inventory through the shared API", async () => {
    const bus = { id: "bus-1", name: "Desktop", direction: "bidirectional", channels: 2, enabled: true };
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { items: [bus], nextCursor: null };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).listVirtualDevices()).resolves.toEqual([bus]);
    expect(received).toEqual({ method: "virtualDevices.list", params: { limit: 500 } });
  });

  it("forwards virtual-device lifecycle plans and applies through typed methods", async () => {
    const operation = { action: "create", id: "bus-1", name: "Desktop In" } as const;
    const calls: unknown[] = [];
    const client = {
      request: async (method: string, params: unknown) => {
        calls.push({ method, params });
        return method === "virtualDevices.plan"
          ? {
              planId: "plan-1",
              expiresInMs: 300000,
              operation,
              availability: { status: "unavailable", reason: "driver" },
              requiredScopes: ["deviceAdministration"],
              warnings: [],
            }
          : {
              planId: "plan-1",
              state: "applied",
              operation,
              availability: { status: "unavailable", reason: "driver" },
            };
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await expect(backend.planVirtualDevice(operation)).resolves.toMatchObject({ planId: "plan-1" });
    await expect(backend.applyVirtualDevice("plan-1", "key-1")).resolves.toMatchObject({ state: "applied" });
    expect(calls).toEqual([
      { method: "virtualDevices.plan", params: { operation } },
      { method: "virtualDevices.apply", params: { planId: "plan-1", idempotencyKey: "key-1" } },
    ]);
  });

  it("forwards revisioned virtual-route list and replacement through the shared API", async () => {
    const calls: unknown[] = [];
    const client = {
      request: async (method: string, params: unknown) => {
        calls.push({ method, params });
        return method === "virtualRoutes.list"
          ? { revision: 3, routes: [] }
          : { state: "applied", revision: 4, routes: [] };
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await expect(backend.listVirtualRoutes()).resolves.toEqual({ revision: 3, routes: [] });
    await expect(backend.replaceVirtualRoutes(3, [], "route-key")).resolves.toEqual({
      state: "applied",
      revision: 4,
      routes: [],
    });
    expect(calls).toEqual([
      { method: "virtualRoutes.list", params: undefined },
      { method: "virtualRoutes.replace", params: { baseRevision: 3, routes: [], idempotencyKey: "route-key" } },
    ]);
  });

  it("forwards recording preview through the read-only API", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { recordingId: "take-1", preview: { status: "missing" } };
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await expect(backend.previewRecording("take-1")).resolves.toEqual({
      recordingId: "take-1",
      preview: { status: "missing" },
    });
    expect(received).toEqual({ method: "recordings.preview", params: { recordingId: "take-1" } });
  });

  it("forwards typed recorder creation through the shared API", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return {
          sessionId: "session-1",
          nodeId: null,
          recorderId: "recorder-1",
          format: "wavPcm24",
          path: "C:\\Audio\\take.wav",
          state: "idle",
          armed: false,
        };
      },
    } as never;
    const params = {
      sessionId: "session-1",
      recorderId: "recorder-1",
      format: "wavPcm24" as const,
      sequence: 1,
      channels: 2 as const,
      sampleRate: 48000 as const,
      queueCapacity: 8,
      maximumChunksPerPass: 1,
      idempotencyKey: "create-recorder",
    };
    await expect(createLiveBackend(client, demoSession.id).createRecorder(params)).resolves.toMatchObject({
      recorderId: "recorder-1",
      armed: false,
    });
    expect(received).toEqual({ method: "recorders.create", params });
  });

  it("forwards authoritative recorder state listing through the shared API", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return [{ sessionId: "session-1", nodeId: "recorder-node", state: "recording", lastFrame: 480 }];
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).listRecorders()).resolves.toEqual([
      { sessionId: "session-1", nodeId: "recorder-node", state: "recording", lastFrame: 480 },
    ]);
    expect(received).toEqual({ method: "recorders.list", params: undefined });
  });

  it("forwards the privacy safety latch through the live API", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { muted: true, persistence: "memory", audioEffect: "process-local" };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).setPrivacyMute(true)).resolves.toEqual({
      muted: true,
      persistence: "memory",
      audioEffect: "process-local",
    });
    expect(received).toEqual({ method: "safety.setPrivacyMute", params: { muted: true } });
  });

  it("forwards OS transitions through the shared contract", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return {
          transition: "resume",
          action: "revalidateBeforeRestart",
          endpointInventory: "refreshed",
          nativeSessionIds: ["native-1"],
          sessionIds: ["portable-1"],
        };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).osTransition?.("resume", "resume-key")).resolves.toEqual({
      transition: "resume",
      action: "revalidateBeforeRestart",
      endpointInventory: "refreshed",
      nativeSessionIds: ["native-1"],
      sessionIds: ["portable-1"],
    });
    expect(received).toEqual({
      method: "system.osTransition",
      params: { transition: "resume", idempotencyKey: "resume-key" },
    });
  });

  it("forwards authorized recovery safe-mode clearing through the live API", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { safeMode: false, recentCrashes: 0, persistence: "durable" };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).clearRecoverySafeMode()).resolves.toMatchObject({
      safeMode: false,
    });
    expect(received).toEqual({ method: "recovery.clearSafeMode", params: undefined });
  });

  it("forwards the explicit startup status and plan/apply boundary", async () => {
    const calls: unknown[] = [];
    const client = {
      request: async (method: string, params: unknown) => {
        calls.push({ method, params });
        if (method === "startup.get")
          return { enabled: false, registration: "unavailable", reason: "native registration unavailable" };
        if (method === "startup.plan")
          return {
            planId: "startup-plan",
            enabled: true,
            registration: "unavailable",
            reason: "native registration unavailable",
            requiredScopes: ["startupWrite"],
            warnings: [],
          };
        return {
          planId: "startup-plan",
          state: "unavailable",
          registration: "unavailable",
          reason: "native registration unavailable",
        };
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await expect(backend.getStartup()).resolves.toMatchObject({ registration: "unavailable" });
    await expect(backend.planStartup(true)).resolves.toMatchObject({ planId: "startup-plan" });
    await expect(backend.applyStartup("startup-plan", "startup-key")).resolves.toMatchObject({ state: "unavailable" });
    expect(calls).toEqual([
      { method: "startup.get", params: undefined },
      { method: "startup.plan", params: { enabled: true } },
      { method: "startup.apply", params: { planId: "startup-plan", idempotencyKey: "startup-key" } },
    ]);
  });

  it("forwards metadata-only recording entry removal", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { recordingId: "take-1", removed: true, fileAction: "none" };
      },
    } as never;
    await expect(
      createLiveBackend(client, demoSession.id).removeRecordingEntry("take-1", "remove-key"),
    ).resolves.toEqual({ recordingId: "take-1", removed: true, fileAction: "none" });
    expect(received).toEqual({
      method: "recordings.removeEntry",
      params: { recordingId: "take-1", idempotencyKey: "remove-key" },
    });
  });

  it("forwards recording recovery inspection without file actions", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { recordingId: "take-1", status: "missing" };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).getRecordingRecovery("take-1")).resolves.toEqual({
      recordingId: "take-1",
      status: "missing",
    });
    expect(received).toEqual({ method: "recordings.recovery", params: { recordingId: "take-1" } });
  });

  it("forwards bounded recording recovery listing", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { items: [], nextCursor: null };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).listRecordingRecovery()).resolves.toEqual({
      items: [],
      nextCursor: null,
    });
    expect(received).toEqual({ method: "recordings.recovery", params: { limit: 500 } });
  });

  it("forwards recording reveal without opening the path in the UI adapter", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { recordingId: "take-1", path: "C:\\approved\\take.wav", fileAction: "none", reason: "missing" };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).revealRecording("take-1")).resolves.toMatchObject({
      reason: "missing",
    });
    expect(received).toEqual({ method: "recordings.reveal", params: { recordingId: "take-1" } });
  });

  it("forwards explicit recording recycle confirmation through the API", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { recordingId: "take-1", path: "C:\\approved\\take.wav", fileAction: "recycle", preview: true };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).recycleRecording("take-1", false)).resolves.toMatchObject({
      preview: true,
    });
    expect(received).toEqual({ method: "recordings.recycle", params: { recordingId: "take-1", confirm: false } });
  });

  it("forwards metadata edits without changing the recording path", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { recordingId: "take-1", path: "C:\\approved\\take.wav", title: "Edited" };
      },
    } as never;
    await expect(
      createLiveBackend(client, demoSession.id).setRecordingMetadata("take-1", { title: "Edited" }),
    ).resolves.toMatchObject({ title: "Edited" });
    expect(received).toEqual({ method: "recordings.setMetadata", params: { recordingId: "take-1", title: "Edited" } });
  });

  it("rejects oversized recording metadata before dispatch", async () => {
    let dispatched = false;
    const client = {
      request: async () => {
        dispatched = true;
        return { recordingId: "take-1", updated: true };
      },
    } as never;
    const title = "😀".repeat(257);
    await expect(createLiveBackend(client, demoSession.id).setRecordingMetadata("take-1", { title })).rejects.toThrow(
      "256 characters",
    );
    expect(dispatched).toBe(false);
  });

  it("forwards recording renames as an explicit file operation", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return {
          recordingId: "take-1",
          oldPath: "C:\\approved\\take.wav",
          newPath: "C:\\approved\\renamed.wav",
          renamed: true,
          fileAction: "renamed",
        };
      },
    } as never;
    await expect(
      createLiveBackend(client, demoSession.id).renameRecording("take-1", "C:\\approved\\renamed.wav"),
    ).resolves.toMatchObject({ renamed: true });
    expect(received).toEqual({
      method: "recordings.rename",
      params: { recordingId: "take-1", newPath: "C:\\approved\\renamed.wav" },
    });
  });

  it("forwards session lifecycle actions through the shared API", async () => {
    const received: unknown[] = [];
    const client = {
      request: async (method: string, params: unknown) => {
        received.push({ method, params });
        return method === "session.start"
          ? { sessionId: demoSession.id, state: "running", generation: 1, runtime: "fake" }
          : { sessionId: demoSession.id, state: "stopped", runtime: "fake" };
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await expect(backend.startSession(demoSession.id)).resolves.toMatchObject({ state: "running" });
    const candidate = { ...demoSession, name: "temporary preview" };
    await expect(backend.startSession(demoSession.id, "preview-key", candidate)).resolves.toMatchObject({
      state: "running",
    });
    await expect(backend.stopSession(demoSession.id)).resolves.toMatchObject({ state: "stopped" });
    expect(received).toEqual([
      { method: "session.start", params: { sessionId: demoSession.id } },
      { method: "session.start", params: { sessionId: demoSession.id, idempotencyKey: "preview-key", candidate } },
      { method: "session.stop", params: { sessionId: demoSession.id } },
    ]);
  });

  it("requires a key on every recorder lifecycle method and guards Stop", () => {
    expectTypeOf<MethodParams["recorders.arm"]["idempotencyKey"]>().toEqualTypeOf<string>();
    expectTypeOf<MethodParams["recorders.start"]["idempotencyKey"]>().toEqualTypeOf<string>();
    expectTypeOf<MethodParams["recorders.pause"]["idempotencyKey"]>().toEqualTypeOf<string>();
    expectTypeOf<MethodParams["recorders.resume"]["idempotencyKey"]>().toEqualTypeOf<string>();
    expectTypeOf<MethodParams["recorders.split"]["idempotencyKey"]>().toEqualTypeOf<string>();
    expectTypeOf<MethodParams["recorders.stop"]["idempotencyKey"]>().toEqualTypeOf<string>();
    expectTypeOf<MethodParams["recorders.stopRecording"]>().toHaveProperty("expectedRecorderId");
  });
  it("forwards frame-accurate recorder actions with retry keys", async () => {
    const received: unknown[] = [];
    const client = {
      request: async (method: string, params: unknown) => {
        received.push({ method, params });
        return {
          sessionId: demoSession.id,
          state: method.endsWith("arm") ? "armed" : "recording",
          parts: [],
          pauses: [],
          lastFrame: 12,
        };
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await backend.armRecorder(demoSession.id, "arm-key");
    await backend.startRecorder(demoSession.id, 12, "start-key");
    expect(received).toEqual([
      { method: "recorders.arm", params: { sessionId: demoSession.id, idempotencyKey: "arm-key" } },
      { method: "recorders.start", params: { sessionId: demoSession.id, frame: 12, idempotencyKey: "start-key" } },
    ]);
  });

  it("always sends a key with every recorder lifecycle action", async () => {
    const received: Array<{ method: string; params: Record<string, unknown> }> = [];
    const client = {
      request: async (method: string, params: Record<string, unknown>) => {
        received.push({ method, params });
        return { sessionId: demoSession.id, state: "recording", parts: [], pauses: [] };
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await backend.armRecorder(demoSession.id, "arm-key");
    await backend.startRecorder(demoSession.id, 1, "start-key");
    await backend.pauseRecorder(demoSession.id, 2, "pause-key");
    await backend.resumeRecorder(demoSession.id, 3, "resume-key");
    await backend.splitRecorder(demoSession.id, 4, "split-key");
    await backend.stopRecorder(demoSession.id, 5, "stop-key");
    expect(received).toHaveLength(6);
    for (const { params } of received) expect(params.idempotencyKey).toMatch(/-key$/);
  });

  it("passes the expected temporary take to stopRecording", async () => {
    const received: unknown[] = [];
    const client = {
      request: async (method: string, params: unknown) => {
        received.push({ method, params });
        return { sessionId: demoSession.id, nodeId: "voice-recorder", state: "completed", parts: [], pauses: [] };
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await backend.stopNodeRecording(demoSession.id, "voice-recorder", "stop-key", "take-7");
    expect(received).toEqual([
      {
        method: "recorders.stopRecording",
        params: {
          sessionId: demoSession.id,
          nodeId: "voice-recorder",
          idempotencyKey: "stop-key",
          expectedRecorderId: "take-7",
        },
      },
    ]);
  });

  it("routes graph-recorder commands by node and imports temporary takes through the backend", async () => {
    const received: unknown[] = [];
    const client = {
      request: async (method: string, params: unknown) => {
        received.push({ method, params });
        return method === "audioMedia.importTemporaryRecording"
          ? {
              mediaId: "audio-media-temp",
              fileName: "Temporary voice take.wav",
              format: "wav",
              durationMs: 1200,
              channels: 1,
              sampleRateHz: 48000,
              expiresAt: 1,
              sourceRemoved: true,
            }
          : { sessionId: demoSession.id, state: "recording", parts: [], pauses: [], lastFrame: 12 };
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await backend.startRecorder(demoSession.id, 12, "take-start", "voice-recorder");
    await backend.stopRecorder(demoSession.id, 60, "take-stop", "voice-recorder");
    await backend.importTemporaryRecording("recording-temp");
    expect(received).toEqual([
      {
        method: "recorders.start",
        params: { sessionId: demoSession.id, frame: 12, nodeId: "voice-recorder", idempotencyKey: "take-start" },
      },
      {
        method: "recorders.stop",
        params: { sessionId: demoSession.id, frame: 60, nodeId: "voice-recorder", idempotencyKey: "take-stop" },
      },
      { method: "audioMedia.importTemporaryRecording", params: { recordingId: "recording-temp" } },
    ]);
  });

  it("forwards session export and stopped import planning through the shared API", async () => {
    const received: unknown[] = [];
    const client = {
      request: async (method: string, params: unknown) => {
        received.push({ method, params });
        if (method === "sessions.export") return demoSession;
        if (method === "sessions.importPlan")
          return { planId: "import-plan-1", expiresInMs: 300000, session: demoSession };
        return { session: demoSession, state: "stopped", imported: true };
      },
    } as never;
    const backend = createLiveBackend(client, demoSession.id);
    await expect(backend.exportSession(demoSession.id)).resolves.toEqual(demoSession);
    await expect(backend.planSessionImport(demoSession)).resolves.toMatchObject({ planId: "import-plan-1" });
    await expect(backend.commitSessionImport("import-plan-1", "import-key")).resolves.toMatchObject({ imported: true });
    expect(received).toEqual([
      { method: "sessions.export", params: { sessionId: demoSession.id } },
      { method: "sessions.importPlan", params: { session: demoSession } },
      { method: "sessions.importCommit", params: { planId: "import-plan-1", idempotencyKey: "import-key" } },
    ]);
  });

  it("creates a stopped session through the shared API", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { session: { ...demoSession, id: "new-session", name: "New", revision: 0 }, state: "stopped" };
      },
    } as never;
    const candidate = { ...demoSession, id: "new-session", name: "New", revision: 0 };
    await expect(
      createLiveBackend(client, demoSession.id).createSession(candidate, "create-key"),
    ).resolves.toMatchObject({ state: "stopped" });
    expect(received).toEqual({
      method: "sessions.create",
      params: { session: candidate, idempotencyKey: "create-key" },
    });
  });

  it("duplicates a stopped session through the shared API", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { session: { ...demoSession, id: "copy", name: "Copy", revision: 0 }, state: "stopped" };
      },
    } as never;
    await expect(
      createLiveBackend(client, demoSession.id).duplicateSession(demoSession.id, "copy", "Copy", "duplicate-key"),
    ).resolves.toMatchObject({ state: "stopped" });
    expect(received).toEqual({
      method: "sessions.duplicate",
      params: { sourceSessionId: demoSession.id, sessionId: "copy", name: "Copy", idempotencyKey: "duplicate-key" },
    });
  });

  it("deletes a session through the shared API", async () => {
    let received: unknown;
    const client = {
      request: async (method: string, params: unknown) => {
        received = { method, params };
        return { deleted: true, state: "stopped" };
      },
    } as never;
    await expect(createLiveBackend(client, demoSession.id).deleteSession("copy", "delete-key")).resolves.toEqual({
      deleted: true,
      state: "stopped",
    });
    expect(received).toEqual({
      method: "sessions.delete",
      params: { sessionId: "copy", idempotencyKey: "delete-key" },
    });
  });
});

describe("plan-only drafts", () => {
  it("changes a node flag without changing the revision", () => {
    const candidate = setNodeDraftFlag(demoSession, "voice", "bypass", true);
    expect(candidate.revision).toBe(demoSession.revision);
    expect(describeDraftChanges(demoSession, candidate)).toEqual([{ path: "/nodes/1/bypass", value: true }]);
  });

  it("rejects unknown nodes", () => {
    expect(() => setNodeDraftFlag(demoSession, "missing", "enabled", false)).toThrow("Unknown node");
  });

  it("edits a processor parameter and includes it in the deterministic plan", () => {
    const candidate = setNodeDraftParameter(demoSession, "voice", "gainDb", -6);
    expect(candidate.revision).toBe(demoSession.revision);
    expect(candidate.nodes[1].parameters.gainDb).toBe(-6);
    expect(describeDraftChanges(demoSession, candidate)).toEqual([{ path: "/nodes/1/parameters/gainDb", value: -6 }]);
  });

  it("edits a boolean Mute parameter without changing the revision", () => {
    const muteSession = {
      ...demoSession,
      nodes: demoSession.nodes.map((node) =>
        node.id === "voice" ? { ...node, kind: "mute" as const, parameters: {} } : node,
      ),
    };
    const candidate = setNodeDraftParameter(muteSession, "voice", "muted", true);
    expect(candidate.revision).toBe(muteSession.revision);
    expect(candidate.nodes[1].parameters.muted).toBe(true);
    expect(describeDraftChanges(muteSession, candidate)).toEqual([{ path: "/nodes/1/parameters/muted", value: true }]);
  });

  it("plans before committing and forwards the revision/key", async () => {
    const calls: string[] = [];
    const backend: Pick<UiBackend, "planGraph" | "commitGraph"> = {
      planGraph: async (candidate) => {
        calls.push(`plan:${candidate.revision}`);
        return {
          planId: "plan-ui",
          baseRevision: candidate.revision,
          expiresInMs: 30_000,
          diff: [],
          affectedDestinations: [],
          warnings: [],
          requiredScopes: ["graph.write"],
        };
      },
      commitGraph: async (planId, revision, key) => {
        calls.push(`commit:${planId}:${revision}:${key}`);
        return { sessionId: demoSession.id, revision: revision + 1 };
      },
    };
    await expect(applyGraphDraft(backend, demoSession, "ui-operation")).resolves.toEqual({
      sessionId: demoSession.id,
      revision: demoSession.revision + 1,
    });
    expect(calls).toEqual([`plan:${demoSession.revision}`, `commit:plan-ui:${demoSession.revision}:ui-operation`]);
  });

  it("rejects a plan whose base revision does not match the draft", async () => {
    const backend: Pick<UiBackend, "planGraph" | "commitGraph"> = {
      planGraph: async () => ({
        planId: "plan-stale",
        baseRevision: demoSession.revision + 1,
        expiresInMs: 30_000,
        diff: [],
        affectedDestinations: [],
        warnings: [],
        requiredScopes: ["graph.write"],
      }),
      commitGraph: async () => ({ sessionId: demoSession.id, revision: 1 }),
    };
    await expect(applyGraphDraft(backend, demoSession, "stale-operation")).rejects.toThrow(
      "different session revision",
    );
  });

  it("requires and forwards explicit acknowledgments for warning plans", async () => {
    const calls: unknown[][] = [];
    const backend: Pick<UiBackend, "planGraph" | "commitGraph"> = {
      planGraph: async () => ({
        planId: "warn-plan",
        baseRevision: demoSession.revision,
        expiresInMs: 30_000,
        diff: [],
        affectedDestinations: [],
        warnings: ["audible change"],
        requiredScopes: ["graph.write"],
      }),
      commitGraph: async (...args) => {
        calls.push(args);
        return { sessionId: demoSession.id, revision: 2 };
      },
    };
    await expect(applyGraphDraft(backend, demoSession, "warning-operation")).rejects.toThrow("requires acknowledgment");
    await expect(applyGraphDraft(backend, demoSession, "warning-operation", ["audible change"])).resolves.toMatchObject(
      { revision: 2 },
    );
    expect(calls).toEqual([["warn-plan", demoSession.revision, "warning-operation", ["audible change"]]]);
  });
});

describe("permission errors", () => {
  it("explain which permission is missing and read as an error", async () => {
    const { actionMessageTone } = await import("./actionMessage");
    const { uiError } = await import("./backend");
    const failure = uiError(
      new Error(
        "permission denied: PluginScan [permissionDenied] request the required permission scope for the target operation",
      ),
      "fallback",
    );
    const message = formatUiError(
      new Error(
        "permission denied: PluginScan [permissionDenied] request the required permission scope for the target operation",
      ),
      "fallback",
    );
    expect(message).toBe(
      "Permission denied: this app is not granted the PluginScan permission needed for this action, so the backend refused it. Nothing was changed.",
    );
    expect(failure.text).toBe(message);
    expect(actionMessageTone(failure)).toBe("error");
  });
});

describe("a refused Play that names its node (nodeNotReady)", () => {
  const error = new AudioRouterRpcError({
    code: -32000,
    message: '"Audio file 1" cannot play: AudioRouter no longer has "Temporary voice take.wav".',
    data: {
      code: "nodeNotReady",
      fieldPath: "nodes/audioFile-1",
      resourceIds: ["audioFile-1"],
      retryable: false,
      remediation: "open the named node's Properties, fix it, then press Play again",
    },
  });

  it("gives the node to mark on the canvas", () => {
    expect(notReadyNode(error)).toEqual({ nodeId: "audioFile-1", message: error.message });
    expect(notReadyNode(new Error("other"))).toBeNull();
  });

  it("shows the backend's sentence without the error code", () => {
    const text = formatUiError(error, "Unable to start session.");
    expect(text).toContain('"Audio file 1" cannot play');
    expect(text).not.toContain("nodeNotReady");
  });
});
