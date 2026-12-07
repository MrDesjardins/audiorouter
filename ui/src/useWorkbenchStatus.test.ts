/** @vitest-environment jsdom */
import { afterEach, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { useWorkbenchStatus } from "./useWorkbenchStatus";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  delete (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
});

it("records one safe category per failure run and retains the last status", async () => {
  vi.useFakeTimers();
  let fail = false;
  const tunnel = { status: "connected", tunnelId: "private-id" };
  const invoke = vi.fn((command: string) => {
    if (fail) return Promise.reject(new TypeError("private path and credentials"));
    return Promise.resolve(command === "mcp_tunnel_status" ? tunnel : []);
  });
  Object.assign(window, { __TAURI_INTERNALS__: { invoke } });
  const backend = {
    listClients: () => (fail ? Promise.reject(new TypeError("private client data")) : Promise.resolve([])),
  };
  const diagnostic = vi.fn();
  const { result, unmount } = renderHook(() => useWorkbenchStatus("mcp", diagnostic, backend as never));
  await act(async () => {});
  expect(result.current.mcpTunnelStatus).toEqual(tunnel);
  fail = true;
  await act(async () => {
    await vi.advanceTimersByTimeAsync(4000);
  });
  expect(result.current.mcpTunnelStatus).toEqual(tunnel);
  expect(diagnostic.mock.calls).toEqual([
    ["MCP activity read failed (TypeError)"],
    ["MCP tunnel status read failed (TypeError)"],
    ["MCP setup read failed (TypeError)"],
    ["Backend activity read failed (TypeError)"],
    ["MCP client permissions read failed (TypeError)"],
  ]);
  fail = false;
  await act(async () => {
    await vi.advanceTimersByTimeAsync(2000);
  });
  fail = true;
  await act(async () => {
    await vi.advanceTimersByTimeAsync(2000);
  });
  expect(diagnostic).toHaveBeenCalledTimes(10);
  unmount();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(4000);
  });
  expect(diagnostic).toHaveBeenCalledTimes(10);
});

it("reports every initial failure without leaking an unsafe error name", async () => {
  const error = new Error("private path and credentials");
  error.name = "C:/private/secret";
  Object.assign(window, { __TAURI_INTERNALS__: { invoke: () => Promise.reject(error) } });
  const backend = { listClients: () => Promise.reject(error) };
  const diagnostic = vi.fn();
  renderHook(() => useWorkbenchStatus("diagnostics", diagnostic, backend as never));
  await act(async () => {});
  expect(new Set(diagnostic.mock.calls.map(([message]) => message))).toEqual(
    new Set([
      "MCP setup read failed (Error)",
      "MCP tunnel status read failed (Error)",
      "Backend activity read failed (Error)",
      "MCP activity read failed (Error)",
      "MCP client permissions read failed (Error)",
    ]),
  );
  expect(diagnostic).toHaveBeenCalledTimes(5);
});

it("ignores rejections after switching away", async () => {
  let reject!: (error: Error) => void;
  const pending = new Promise((_resolve, rejectPromise) => {
    reject = rejectPromise;
  });
  Object.assign(window, { __TAURI_INTERNALS__: { invoke: () => pending } });
  const backend = { listClients: () => pending as Promise<never[]> };
  const diagnostic = vi.fn();
  const { rerender } = renderHook(({ tab }) => useWorkbenchStatus(tab, diagnostic, backend as never), {
    initialProps: { tab: "mcp" as "mcp" | "tools" },
  });
  rerender({ tab: "tools" });
  await act(async () => {
    reject(new Error("private"));
  });
  expect(diagnostic).not.toHaveBeenCalled();
});

it("ignores setup and grant replies from an earlier backend epoch", async () => {
  const setup = { cliPath: "new-cli", localVerificationAvailable: false };
  const clients = [{ clientId: "local", role: "observer", revoked: true }];
  let resolveSetup!: (value: unknown) => void;
  let resolveClients!: (value: unknown) => void;
  const oldSetup = new Promise((resolve) => {
    resolveSetup = resolve;
  });
  const oldClients = new Promise((resolve) => {
    resolveClients = resolve;
  });
  const setups = vi.fn().mockReturnValueOnce(oldSetup).mockResolvedValue(setup);
  Object.assign(window, {
    __TAURI_INTERNALS__: {
      invoke: (command: string) => (command === "mcp_setup_info" ? setups() : Promise.resolve([])),
    },
  });
  const backend = { listClients: vi.fn().mockReturnValueOnce(oldClients).mockResolvedValue(clients) };
  const diagnostic = vi.fn();
  const { result, rerender } = renderHook(
    ({ epoch }) => useWorkbenchStatus("mcp", diagnostic, backend as never, epoch),
    {
      initialProps: { epoch: 1 },
    },
  );
  rerender({ epoch: 2 });
  await act(async () => {});
  expect(result.current.mcpSetupInfo).toEqual(setup);
  expect(result.current.mcpClients).toEqual(clients);
  await act(async () => {
    resolveSetup({ cliPath: "old-cli", localVerificationAvailable: true });
    resolveClients([{ clientId: "local", role: "editor", revoked: false }]);
  });
  expect(result.current.mcpSetupInfo).toEqual(setup);
  expect(result.current.mcpClients).toEqual(clients);
});
