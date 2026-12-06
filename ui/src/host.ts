import { METHOD_DEADLINES } from "@audiorouter/contracts";
import type { JsonRpcRequest, JsonRpcResponse, RpcTransport } from "@audiorouter/contracts";
import {
  createDisconnectedBackend,
  createLiveBackendFromTransport,
  type CableManagementRequest,
  type UiBackend,
} from "./backend";

/** The narrow object a native shell may inject before loading the UI bundle. */
export type AudioRouterHostBridge = {
  transport: RpcTransport;
  sessionId: string;
};

/** Minimal Tauri 2 core surface used by the native shell adapter. */
export interface TauriCore {
  invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
}

export interface WebView2Webview {
  postMessage(message: unknown): void;
  addEventListener(type: "message", listener: (event: { data: unknown; origin?: string }) => void): void;
  removeEventListener(type: "message", listener: (event: { data: unknown; origin?: string }) => void): void;
}

type PendingRequest = {
  resolve: (response: JsonRpcResponse) => void;
  reject: (error: Error) => void;
  timeout: ReturnType<typeof setTimeout>;
};

/**
 * The transport's upper bound, for methods the contracts mark "long"
 * (RES-6): state changes and slow work such as plugin loads (the backend
 * allows a plugin 30 s), recorder finalization (10 s) and session bundles.
 * A UI that gave up sooner reported a failure for a change the backend then
 * made. Reads keep the ordinary deadline. An unknown method is treated as
 * long, so a missing table entry can only make the UI wait longer.
 */
export const SLOW_REQUEST_TIMEOUT_MS = 60_000;
export function requestTimeoutMs(method: string, ordinaryMs: number): number {
  const deadline = (METHOD_DEADLINES as Readonly<Record<string, string | undefined>>)[method];
  const slow = deadline !== "quick";
  return slow ? Math.max(ordinaryMs, SLOW_REQUEST_TIMEOUT_MS) : ordinaryMs;
}

function requestKey(id: JsonRpcRequest["id"]): string {
  return `${typeof id}:${String(id)}`;
}

/** Bounded JSON-RPC transport for a WebView2 `chrome.webview` bridge. */
export class WebView2RpcTransport implements RpcTransport {
  private readonly pending = new Map<string, PendingRequest>();
  private readonly listener: (event: { data: unknown; origin?: string }) => void;
  private closed = false;

  constructor(
    private readonly webview: WebView2Webview,
    private readonly timeoutMs = 5000,
    private readonly maxPending = 64,
    private readonly allowedOrigin?: string,
  ) {
    if (!Number.isInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 60_000)
      throw new Error("WebView2 transport timeout is out of bounds");
    if (!Number.isInteger(maxPending) || maxPending < 1 || maxPending > 256)
      throw new Error("WebView2 transport pending limit is out of bounds");
    if (allowedOrigin !== undefined && !isTrustedWebView2Origin(allowedOrigin))
      throw new Error("WebView2 allowed origin is invalid");
    this.listener = (event) => this.receive(event.data, event.origin);
    webview.addEventListener("message", this.listener);
  }

  send(request: JsonRpcRequest): Promise<JsonRpcResponse> {
    if (this.closed) return Promise.reject(new Error("WebView2 transport is closed"));
    if (!isWebView2Request(request)) return Promise.reject(new Error("WebView2 transport rejected the request shape"));
    if (this.pending.size >= this.maxPending)
      return Promise.reject(new Error("WebView2 transport pending request limit reached"));
    const key = requestKey(request.id);
    if (this.pending.has(key)) return Promise.reject(new Error("WebView2 request ID is already pending"));
    return new Promise<JsonRpcResponse>((resolve, reject) => {
      const timeout = setTimeout(
        () => {
          this.pending.delete(key);
          reject(new Error("WebView2 request timed out"));
        },
        requestTimeoutMs(request.method, this.timeoutMs),
      );
      this.pending.set(key, { resolve, reject, timeout });
      try {
        this.webview.postMessage({ type: "audiorouter.rpc.request", request });
      } catch (error) {
        clearTimeout(timeout);
        this.pending.delete(key);
        reject(error instanceof Error ? error : new Error("WebView2 request could not be sent"));
      }
    });
  }

  dispose(): void {
    if (this.closed) return;
    this.closed = true;
    this.webview.removeEventListener("message", this.listener);
    for (const [key, pending] of this.pending) {
      clearTimeout(pending.timeout);
      pending.reject(new Error("WebView2 transport disposed"));
      this.pending.delete(key);
    }
  }

  private receive(value: unknown, origin: string | undefined): void {
    if (this.allowedOrigin !== undefined && origin !== this.allowedOrigin) return;
    if (
      typeof value !== "object" ||
      value === null ||
      (value as { type?: unknown }).type !== "audiorouter.rpc.response"
    )
      return;
    const response = (value as { response?: unknown }).response;
    if (typeof response !== "object" || response === null || (response as { jsonrpc?: unknown }).jsonrpc !== "2.0")
      return;
    const id = (response as { id?: unknown }).id;
    if ((typeof id !== "string" && typeof id !== "number") || !isJsonRpcResponse(response)) return;
    const key = requestKey(id);
    const pending = this.pending.get(key);
    if (!pending) return;
    this.pending.delete(key);
    clearTimeout(pending.timeout);
    pending.resolve(response as JsonRpcResponse);
  }
}

/** Bounded JSON-RPC transport for a Tauri 2 command bridge. */
export class TauriRpcTransport implements RpcTransport {
  private readonly pending = new Map<string, (error: Error) => void>();
  private closed = false;
  private generation = 0;

  constructor(
    private readonly core: TauriCore,
    private readonly timeoutMs = 5000,
    private readonly maxPending = 64,
  ) {
    if (!Number.isInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 60_000)
      throw new Error("Tauri transport timeout is out of bounds");
    if (!Number.isInteger(maxPending) || maxPending < 1 || maxPending > 256)
      throw new Error("Tauri transport pending limit is out of bounds");
  }

  send(request: JsonRpcRequest): Promise<JsonRpcResponse> {
    if (this.closed) return Promise.reject(new Error("Tauri transport is closed"));
    if (!isWebView2Request(request)) return Promise.reject(new Error("Tauri transport rejected the request shape"));
    const key = requestKey(request.id);
    if (this.pending.has(key)) return Promise.reject(new Error("Tauri request ID is already pending"));
    if (this.pending.size >= this.maxPending)
      return Promise.reject(new Error("Tauri transport pending request limit reached"));
    const generation = this.generation;
    let rejectDisposed: (error: Error) => void = () => undefined;
    const disposedPromise = new Promise<JsonRpcResponse>((_, reject) => {
      rejectDisposed = reject;
    });
    this.pending.set(key, rejectDisposed);
    let invocation: Promise<unknown>;
    try {
      invocation = Promise.resolve(this.core.invoke("rpc_request", { request }));
    } catch (error) {
      this.pending.delete(key);
      return Promise.reject(error instanceof Error ? error : new Error("Tauri request could not be sent"));
    }
    let timeout: ReturnType<typeof setTimeout>;
    const timeoutPromise = new Promise<JsonRpcResponse>((_, reject) => {
      timeout = setTimeout(
        () => reject(new Error("Tauri request timed out")),
        requestTimeoutMs(request.method, this.timeoutMs),
      );
    });
    return Promise.race([
      invocation.then((response) => {
        if (this.closed || this.generation !== generation) throw new Error("Tauri transport is closed");
        if (
          typeof response !== "object" ||
          response === null ||
          !isJsonRpcResponse(response) ||
          response.id !== request.id
        )
          throw new Error("Tauri transport received an invalid response");
        return response;
      }),
      timeoutPromise,
      disposedPromise,
    ]).finally(() => {
      clearTimeout(timeout);
      this.pending.delete(key);
    });
  }

  dispose(): void {
    if (this.closed) return;
    this.closed = true;
    this.generation += 1;
    const pending = [...this.pending.values()];
    this.pending.clear();
    for (const reject of pending) reject(new Error("Tauri transport is closed"));
  }
}

function isJsonRpcResponse(value: object): value is JsonRpcResponse {
  if ((value as { jsonrpc?: unknown }).jsonrpc !== "2.0") return false;
  const hasResult = "result" in value;
  const error = (value as { error?: unknown }).error;
  const hasError = error !== undefined;
  if (hasResult === hasError) return false;
  if (!hasError) return true;
  if (typeof error !== "object" || error === null) return false;
  const candidate = error as { code?: unknown; message?: unknown };
  return typeof candidate.code === "number" && Number.isFinite(candidate.code) && typeof candidate.message === "string";
}

function isWebView2Request(value: unknown): value is JsonRpcRequest {
  if (typeof value !== "object" || value === null) return false;
  const request = value as { jsonrpc?: unknown; id?: unknown; method?: unknown };
  return (
    request.jsonrpc === "2.0" &&
    typeof request.method === "string" &&
    request.method.length > 0 &&
    request.method.length <= 256 &&
    ((typeof request.id === "string" && request.id.length > 0 && request.id.length <= 128) ||
      (typeof request.id === "number" && Number.isFinite(request.id) && Number.isSafeInteger(request.id)))
  );
}

function isTrustedWebView2Origin(value: unknown): value is string {
  return typeof value === "string" && value.length >= 1 && value.length <= 256 && value !== "null";
}

declare global {
  interface Window {
    __AUDIO_ROUTER_HOST__?: unknown;
    __AUDIO_ROUTER_SESSION_ID__?: unknown;
    __AUDIO_ROUTER_FRONTEND_PROBE__?: boolean;
    __TAURI__?: unknown;
    __TAURI_INTERNALS__?: { invoke?: (command: string, args?: Record<string, unknown>) => Promise<unknown> };
    chrome?: { webview?: unknown };
  }
}

function isHostBridge(value: unknown): value is AudioRouterHostBridge {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as { transport?: unknown; sessionId?: unknown };
  return (
    typeof candidate.sessionId === "string" &&
    candidate.sessionId.length > 0 &&
    candidate.sessionId.length <= 128 &&
    typeof candidate.transport === "object" &&
    candidate.transport !== null &&
    typeof (candidate.transport as { send?: unknown }).send === "function"
  );
}

function isWebView2Webview(value: unknown): value is WebView2Webview {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Partial<WebView2Webview>;
  return (
    typeof candidate.postMessage === "function" &&
    typeof candidate.addEventListener === "function" &&
    typeof candidate.removeEventListener === "function"
  );
}

function isTauriCore(value: unknown): value is TauriCore {
  if (typeof value !== "object" || value === null) return false;
  return typeof (value as { invoke?: unknown }).invoke === "function";
}

/** The desktop shell's Windows sign-in registration commands. */
function shellStartupRegistration(core: TauriCore) {
  return [
    (enabled: boolean) =>
      Promise.resolve(core.invoke("startup_register", { enabled })).then((value) => {
        if (typeof value !== "string") throw new Error("native startup registration returned an invalid response");
        return value;
      }),
    () =>
      Promise.resolve(core.invoke("startup_status")).then((value) => {
        if (value !== "registered" && value !== "unregistered")
          throw new Error("native startup status returned an invalid response");
        return value;
      }),
  ] as const;
}

/** Presentation-only: the shell stores the choice and refreshes its tray. */
function shellLanguage(core: TauriCore) {
  return (language: string | null) =>
    Promise.resolve(core.invoke("set_ui_language", { language })).then(() => undefined);
}

/** Cable mutations are deliberately available only through the native shell,
 * and only when this installation ships the driver helper and package. */
function shellCableManagement(core: TauriCore) {
  return [
    async (request: CableManagementRequest): Promise<unknown> => {
      let result: unknown;
      try {
        result = await core.invoke("manage_virtual_cable", request);
      } catch (error) {
        // Tauri rejects with the command's error string, not an Error.
        if (typeof error === "string" && error.length > 0) throw new Error(error, { cause: error });
        throw error;
      }
      if (typeof result !== "object" || result === null || (result as { ok?: unknown }).ok !== true)
        throw new Error("The cable helper returned an invalid result.");
      return result;
    },
    () => Promise.resolve(core.invoke("virtual_cable_management_available")).then((value) => value === true),
  ] as const;
}

/** Select the injected native backend, or remain safely disconnected. */
export function createInitialBackend(
  host: unknown,
  webview: unknown = undefined,
  sessionId: unknown = undefined,
  webviewOrigin: unknown = undefined,
): UiBackend {
  // The desktop shell injects a host bridge and also exposes its Tauri
  // core; sign-in registration lives in the shell, so pass it on. Without
  // it the Start at sign-in panel reported "unavailable in this host".
  if (isHostBridge(host)) {
    return isTauriCore(webview)
      ? createLiveBackendFromTransport(
          host.transport,
          host.sessionId,
          ...shellStartupRegistration(webview),
          ...shellCableManagement(webview),
          shellLanguage(webview),
        )
      : createLiveBackendFromTransport(host.transport, host.sessionId);
  }
  if (isTauriCore(webview) && typeof sessionId === "string" && sessionId.length > 0 && sessionId.length <= 128) {
    return createLiveBackendFromTransport(
      new TauriRpcTransport(webview),
      sessionId,
      ...shellStartupRegistration(webview),
      ...shellCableManagement(webview),
      shellLanguage(webview),
    );
  }
  if (isWebView2Webview(webview) && typeof sessionId === "string" && sessionId.length > 0 && sessionId.length <= 128) {
    if (!isTrustedWebView2Origin(webviewOrigin)) return createDisconnectedBackend();
    return createLiveBackendFromTransport(new WebView2RpcTransport(webview, 5000, 64, webviewOrigin), sessionId);
  }
  return createDisconnectedBackend();
}
