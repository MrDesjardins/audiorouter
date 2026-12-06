import { describe, expect, it, vi } from "vitest";
import type { JsonRpcRequest, JsonRpcResponse } from "@audiorouter/contracts";
import { createInitialBackend, TauriRpcTransport, WebView2RpcTransport, type WebView2Webview } from "./host";

const response: JsonRpcResponse = { jsonrpc: "2.0", id: 1, result: {} };

describe("native host bridge", () => {
  it("uses the bounded Tauri command transport", async () => {
    const tauriResponse = { jsonrpc: "2.0" as const, id: 1, result: { ok: true } };
    const core = { invoke: vi.fn().mockResolvedValue(tauriResponse) };
    await expect(
      new TauriRpcTransport(core).send({ jsonrpc: "2.0", id: 1, method: "session.snapshot" }),
    ).resolves.toEqual(tauriResponse);
    expect(core.invoke).toHaveBeenCalledWith("rpc_request", {
      request: { jsonrpc: "2.0", id: 1, method: "session.snapshot" },
    });
  });

  it("rejects a Tauri response with a mismatched request ID", async () => {
    const transport = new TauriRpcTransport({
      invoke: vi.fn().mockResolvedValue({ jsonrpc: "2.0", id: 2, result: {} }),
    });
    await expect(transport.send({ jsonrpc: "2.0", id: 1, method: "session.snapshot" })).rejects.toThrow(
      "invalid response",
    );
  });

  it("refuses matching IDs without JSON-RPC 2.0", async () => {
    for (const reply of [
      { id: 1, result: {} },
      { jsonrpc: "1.0", id: 1, result: {} },
      { id: 1, error: { code: -1, message: "failed" } },
      { jsonrpc: "1.0", id: 1, error: { code: -1, message: "failed" } },
    ]) {
      const transport = new TauriRpcTransport({ invoke: vi.fn().mockResolvedValue(reply) });
      await expect(transport.send({ jsonrpc: "2.0", id: 1, method: "session.snapshot" })).rejects.toThrow(
        "invalid response",
      );
    }
    const valid = new TauriRpcTransport({
      invoke: vi.fn().mockResolvedValue({ jsonrpc: "2.0", id: 1, result: { ok: true } }),
    });
    await expect(valid.send({ jsonrpc: "2.0", id: 1, method: "session.snapshot" })).resolves.toEqual({
      jsonrpc: "2.0",
      id: 1,
      result: { ok: true },
    });
  });

  it("rejects a response that arrives after disposal", async () => {
    let resolveInvocation: ((value: unknown) => void) | undefined;
    const core = {
      invoke: vi.fn(
        () =>
          new Promise((resolve) => {
            resolveInvocation = resolve;
          }),
      ),
    };
    const transport = new TauriRpcTransport(core);
    const pending = transport.send({ jsonrpc: "2.0", id: 1, method: "session.snapshot" });
    transport.dispose();
    resolveInvocation?.({ jsonrpc: "2.0", id: 1, result: {} });
    await expect(pending).rejects.toThrow("closed");
  });

  it("rejects a pending Tauri request immediately on disposal", async () => {
    const core = { invoke: vi.fn(() => new Promise(() => undefined)) };
    const transport = new TauriRpcTransport(core, 1000);
    const pending = transport.send({ jsonrpc: "2.0", id: 1, method: "session.snapshot" });
    transport.dispose();
    await expect(pending).rejects.toThrow("closed");
  });

  it("turns a synchronous Tauri invoke failure into a rejected request", async () => {
    const transport = new TauriRpcTransport({
      invoke: vi.fn(() => {
        throw new Error("bridge unavailable");
      }),
    });
    await expect(transport.send({ jsonrpc: "2.0", id: 1, method: "session.snapshot" })).rejects.toThrow(
      "bridge unavailable",
    );
  });

  it("bounds pending Tauri requests and rejects duplicate IDs", async () => {
    const resolveInvocations: Array<(value: unknown) => void> = [];
    const core = {
      invoke: vi.fn(
        () =>
          new Promise((resolve) => {
            resolveInvocations.push(resolve);
          }),
      ),
    };
    const transport = new TauriRpcTransport(core, 1000, 2);
    const first = transport.send({ jsonrpc: "2.0", id: 1, method: "session.snapshot" });
    const second = transport.send({ jsonrpc: "2.0", id: 2, method: "session.snapshot" });
    await expect(transport.send({ jsonrpc: "2.0", id: 1, method: "session.snapshot" })).rejects.toThrow(
      "already pending",
    );
    await expect(transport.send({ jsonrpc: "2.0", id: 3, method: "session.snapshot" })).rejects.toThrow(
      "pending request limit",
    );
    transport.dispose();
    for (const resolve of resolveInvocations) resolve({ jsonrpc: "2.0", id: 1, result: {} });
    await expect(first).rejects.toThrow("closed");
    await expect(second).rejects.toThrow("closed");
  });

  it("uses an injected typed transport and session identity", () => {
    const transport = { send: async (_request: JsonRpcRequest) => response };
    const backend = createInitialBackend({ transport, sessionId: "session-1" });
    expect(backend.connected).toBe(true);
  });

  it("keeps native startup registration when the shell injects a host bridge too", async () => {
    // The desktop shell provides both; 0.0.10 and earlier dropped the
    // registration, so Start at sign-in reported "unavailable in this host".
    const transport = { send: async (_request: JsonRpcRequest) => response };
    const core = {
      invoke: vi
        .fn()
        .mockImplementation((command: string) =>
          command === "startup_register"
            ? Promise.resolve('"C:\\AudioRouter\\audiorouter-shell.exe" --tray')
            : Promise.resolve("unregistered"),
        ),
    };
    const backend = createInitialBackend(
      { transport, sessionId: "desktop-session" },
      core,
      "desktop-session",
      "http://tauri.localhost",
    );
    expect(backend.connected).toBe(true);
    await expect(backend.startupRegistrationStatus?.()).resolves.toBe("unregistered");
    await expect(backend.registerStartup?.(true)).resolves.toContain("--tray");
    expect(core.invoke).toHaveBeenCalledWith("startup_register", { enabled: true });
    // A host without the shell's core still has no registration.
    expect(createInitialBackend({ transport, sessionId: "desktop-session" }).registerStartup).toBeUndefined();
  });

  it("exposes cable management only through the native shell bridge", async () => {
    const transport = { send: async (_request: JsonRpcRequest) => response };
    const core = {
      invoke: vi.fn().mockResolvedValue({ ok: true, command: "install" }),
    };
    const backend = createInitialBackend(
      { transport, sessionId: "desktop-session" },
      core,
      "desktop-session",
      "http://tauri.localhost",
    );
    await expect(backend.manageVirtualCable?.({ operation: "install" })).resolves.toMatchObject({ ok: true });
    expect(core.invoke).toHaveBeenCalledWith("manage_virtual_cable", { operation: "install" });
    expect(createInitialBackend({ transport, sessionId: "desktop-session" }).manageVirtualCable).toBeUndefined();
  });

  it("passes the helper's restart request from the shell to the Setup panel", async () => {
    const transport = { send: async (_request: JsonRpcRequest) => response };
    const helper = { command: "remove", ok: true, exitCode: 5, restartRequired: true };
    const core = { invoke: vi.fn().mockResolvedValue(helper) };
    const backend = createInitialBackend(
      { transport, sessionId: "desktop-session" },
      core,
      "desktop-session",
      "http://tauri.localhost",
    );
    await expect(backend.manageVirtualCable?.({ operation: "remove" })).resolves.toEqual(helper);
  });

  it("exposes explicit native startup registration through Tauri", async () => {
    const core = {
      invoke: vi
        .fn()
        .mockImplementation((command: string) =>
          command === "startup_register"
            ? Promise.resolve('"C:\\Program Files\\AudioRouter\\audiorouter-shell.exe"')
            : Promise.resolve(response),
        ),
    };
    const backend = createInitialBackend(undefined, core, "session-1", "https://tauri.local");
    await expect(backend.registerStartup?.(true)).resolves.toContain("AudioRouter");
    expect(core.invoke).toHaveBeenCalledWith("startup_register", { enabled: true });
  });

  it("fails closed to the disconnected preview for malformed injection", () => {
    expect(createInitialBackend(null).connected).toBe(false);
    expect(createInitialBackend({ transport: {}, sessionId: "session-1" }).connected).toBe(false);
    expect(createInitialBackend({ transport: { send: () => response }, sessionId: "" }).connected).toBe(false);
  });

  it("correlates bounded WebView2 requests and ignores unrelated messages", async () => {
    const listeners = new Set<(event: { data: unknown }) => void>();
    const sent: unknown[] = [];
    const webview: WebView2Webview = {
      postMessage: (message) => sent.push(message),
      addEventListener: (_type, listener) => {
        listeners.add(listener);
      },
      removeEventListener: (_type, listener) => {
        listeners.delete(listener);
      },
    };
    const transport = new WebView2RpcTransport(webview, 1000, 2);
    const pending = transport.send({ jsonrpc: "2.0", id: 7, method: "status.get" });
    expect(sent).toHaveLength(1);
    for (const listener of listeners) listener({ data: { type: "other" } });
    const matchingResponse = { ...response, id: 7 };
    for (const listener of listeners)
      listener({ data: { type: "audiorouter.rpc.response", response: matchingResponse } });
    await expect(pending).resolves.toEqual(matchingResponse);
    transport.dispose();
  });

  it("requires the configured WebView2 response origin", async () => {
    const listeners = new Set<(event: { data: unknown; origin?: string }) => void>();
    const webview: WebView2Webview = {
      postMessage: () => undefined,
      addEventListener: (_type, listener) => {
        listeners.add(listener);
      },
      removeEventListener: (_type, listener) => {
        listeners.delete(listener);
      },
    };
    const transport = new WebView2RpcTransport(webview, 1000, 2, "https://app.audiorouter.local");
    const pending = transport.send({ jsonrpc: "2.0", id: 9, method: "status.get" });
    const emit = (origin: string | undefined) => {
      for (const listener of listeners)
        listener({ origin, data: { type: "audiorouter.rpc.response", response: { ...response, id: 9 } } });
    };
    emit("https://untrusted.example");
    emit(undefined);
    let settled = false;
    void pending.then(() => {
      settled = true;
    });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(settled).toBe(false);
    emit("https://app.audiorouter.local");
    await expect(pending).resolves.toEqual({ ...response, id: 9 });
    transport.dispose();
  });

  it("does not resolve requests from malformed or ambiguous responses", async () => {
    const listeners = new Set<(event: { data: unknown }) => void>();
    const webview: WebView2Webview = {
      postMessage: () => undefined,
      addEventListener: (_type, listener) => {
        listeners.add(listener);
      },
      removeEventListener: (_type, listener) => {
        listeners.delete(listener);
      },
    };
    const transport = new WebView2RpcTransport(webview, 20);
    const pending = transport.send({ jsonrpc: "2.0", id: 8, method: "status.get" });
    const emit = (response: unknown) => {
      for (const listener of listeners) listener({ data: { type: "audiorouter.rpc.response", response } });
    };
    emit({ jsonrpc: "2.0", id: 8, result: {}, error: { code: -1, message: "ambiguous" } });
    emit({ jsonrpc: "2.0", id: 8, error: { code: "-1", message: "wrong code" } });
    await expect(pending).rejects.toThrow("timed out");
    transport.dispose();
  });

  it("rejects unbounded or non-JSON-RPC outbound requests before posting", async () => {
    const posted: unknown[] = [];
    const webview: WebView2Webview = {
      postMessage: (message) => posted.push(message),
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
    };
    const transport = new WebView2RpcTransport(webview);
    await expect(transport.send({ jsonrpc: "2.0", id: 1.5, method: "status.get" } as JsonRpcRequest)).rejects.toThrow(
      "request shape",
    );
    await expect(transport.send({ jsonrpc: "2.0", id: 1, method: "x".repeat(257) })).rejects.toThrow("request shape");
    expect(posted).toHaveLength(0);
    transport.dispose();
  });

  it("rejects duplicate IDs and cleans pending requests on disposal", async () => {
    const listeners = new Set<(event: { data: unknown }) => void>();
    const webview: WebView2Webview = {
      postMessage: () => undefined,
      addEventListener: (_type, listener) => {
        listeners.add(listener);
      },
      removeEventListener: (_type, listener) => {
        listeners.delete(listener);
      },
    };
    const transport = new WebView2RpcTransport(webview);
    const first = transport.send({ jsonrpc: "2.0", id: 1, method: "status.get" });
    await expect(transport.send({ jsonrpc: "2.0", id: 1, method: "status.get" })).rejects.toThrow("already pending");
    transport.dispose();
    await expect(first).rejects.toThrow("disposed");
    expect(listeners).toHaveLength(0);
  });

  it("selects the WebView2 transport when the session ID is injected", () => {
    const webview: WebView2Webview = {
      postMessage: () => undefined,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
    };
    const backend = createInitialBackend(null, webview, "session-2", "https://app.audiorouter.local");
    expect(backend.connected).toBe(true);
    expect(createInitialBackend(null, webview, "").connected).toBe(false);
    expect(createInitialBackend(null, webview, "x".repeat(129)).connected).toBe(false);
    expect(createInitialBackend(null, webview, "session-2").connected).toBe(false);
    expect(createInitialBackend(null, webview, "session-2", "null").connected).toBe(false);
  });
});

describe("slow plugin requests", () => {
  it("gives plugin and Play preparation calls the long timeout and leaves ordinary calls short", async () => {
    const { requestTimeoutMs, SLOW_REQUEST_TIMEOUT_MS } = await import("./host");
    for (const method of ["plugins.scan", "plugins.parameters", "plugins.saveState", "nativeEndpoints.prepare"])
      expect(requestTimeoutMs(method, 5000)).toBe(SLOW_REQUEST_TIMEOUT_MS);
    expect(requestTimeoutMs("status.get", 5000)).toBe(5000);
  });

  it("never gives up on a state change before the backend's own deadlines (RES-6)", async () => {
    const { requestTimeoutMs, SLOW_REQUEST_TIMEOUT_MS } = await import("./host");
    // Recorder finalization is allowed 10 s; bundles and setup checks can be slow.
    for (const method of [
      "session.stop",
      "recorders.stop",
      "sessions.importFile",
      "sessions.exportFile",
      "audioMedia.finishUpload",
      "system.checkSetup",
      "virtualDevices.provision",
    ])
      expect(requestTimeoutMs(method, 5000)).toBe(SLOW_REQUEST_TIMEOUT_MS);
    // Reads and 1 Hz polls stay short so a hung backend is noticed.
    for (const method of ["status.get", "events.subscribe", "timeShift.transport", "nativeMultiInputs.pump"])
      expect(requestTimeoutMs(method, 5000)).toBe(5000);
    expect(requestTimeoutMs("not.a.method", 5000)).toBe(SLOW_REQUEST_TIMEOUT_MS);
  });

  it("keeps a slow plugin scan pending past the ordinary transport timeout", async () => {
    vi.useFakeTimers();
    try {
      let answer: (value: unknown) => void = () => undefined;
      const core = { invoke: () => new Promise((resolve) => (answer = resolve)) };
      const transport = new TauriRpcTransport(core, 20);
      let settled = false;
      const pending = transport
        .send({ jsonrpc: "2.0", id: 1, method: "plugins.scan", params: { directory: "C:/VST3" } })
        .finally(() => (settled = true));
      await vi.advanceTimersByTimeAsync(30_000);
      expect(settled).toBe(false);
      answer({ jsonrpc: "2.0", id: 1, result: { directory: "C:/VST3", entries: [] } });
      await expect(pending).resolves.toMatchObject({ id: 1 });
    } finally {
      vi.useRealTimers();
    }
  });
});
