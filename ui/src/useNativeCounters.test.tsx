// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { NativeEndpointPumpResult, Session } from "@audiorouter/contracts";
import type { UiBackend, UiSnapshotState } from "./backend";
import { demoSession } from "./fixtures";
import { useNativeCounters } from "./useNativeCounters";

afterEach(cleanup);

const sessionA: Session = { ...demoSession, id: "session-a" };
const sessionB: Session = { ...demoSession, id: "session-b", revision: 2 };
const snapshot = (ids: string[]) => ({ status: { activeSessionIds: ids } }) as UiSnapshotState["snapshot"];

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((onResolve, onReject) => {
    resolve = onResolve;
    reject = onReject;
  });
  return { promise, resolve, reject };
}

const stats = {} as NativeEndpointPumpResult;

it("retired counters cannot overwrite the selected route", async () => {
  const reads: Array<ReturnType<typeof deferred<NativeEndpointPumpResult>>> = [];
  const backend = {
    connected: true,
    pumpNativeEndpoint: vi.fn(() => {
      const read = deferred<NativeEndpointPumpResult>();
      reads.push(read);
      return read.promise;
    }),
  } as unknown as UiBackend;
  const setNativePumpStats = vi.fn();
  const nativeGenerations = { "session-a": { generation: 1, kind: "endpoint" } };
  const view = renderHook((props: Parameters<typeof useNativeCounters>[0]) => useNativeCounters(props), {
    initialProps: {
      backend,
      nativeGenerations,
      snapshot: snapshot(["session-a"]),
      session: sessionA,
      setNativePumpStats,
      recordUiDiagnostic: vi.fn(),
    },
  });
  await act(async () => {
    await Promise.resolve();
  });
  expect(reads).toHaveLength(1);

  view.rerender({
    backend,
    nativeGenerations,
    snapshot: snapshot(["session-a"]),
    session: sessionB,
    setNativePumpStats,
    recordUiDiagnostic: vi.fn(),
  });
  await act(async () => {
    await Promise.resolve();
  });
  await act(async () => {
    reads[0]!.resolve(stats);
    await Promise.resolve();
  });
  expect(setNativePumpStats).not.toHaveBeenCalled();
  view.unmount();
});

it("a retired read rejecting after a switch cannot clear the selected route", async () => {
  const reads: Array<ReturnType<typeof deferred<NativeEndpointPumpResult>>> = [];
  const backend = {
    connected: true,
    pumpNativeEndpoint: vi.fn(() => {
      const read = deferred<NativeEndpointPumpResult>();
      reads.push(read);
      return read.promise;
    }),
  } as unknown as UiBackend;
  const setNativePumpStats = vi.fn();
  const nativeGenerations = { "session-a": { generation: 1, kind: "endpoint" } };
  const view = renderHook((props: Parameters<typeof useNativeCounters>[0]) => useNativeCounters(props), {
    initialProps: {
      backend,
      nativeGenerations,
      snapshot: snapshot(["session-a"]),
      session: sessionA,
      setNativePumpStats,
      recordUiDiagnostic: vi.fn(),
    },
  });
  await act(async () => {
    await Promise.resolve();
  });
  view.rerender({
    backend,
    nativeGenerations,
    snapshot: snapshot(["session-a"]),
    session: sessionB,
    setNativePumpStats,
    recordUiDiagnostic: vi.fn(),
  });
  await act(async () => {
    reads[0]!.reject(new Error("old route failed"));
    await Promise.resolve();
  });
  expect(setNativePumpStats).not.toHaveBeenCalled();
  view.unmount();
});

it("an equal active-session list in a new array does not restart the poll", async () => {
  const backend = {
    connected: true,
    pumpNativeEndpoint: vi.fn(async () => stats),
  } as unknown as UiBackend;
  const nativeGenerations = { "session-a": { generation: 1, kind: "endpoint" } };
  const view = renderHook((props: Parameters<typeof useNativeCounters>[0]) => useNativeCounters(props), {
    initialProps: {
      backend,
      nativeGenerations,
      snapshot: snapshot(["session-a"]),
      session: sessionA,
      setNativePumpStats: vi.fn(),
      recordUiDiagnostic: vi.fn(),
    },
  });
  await act(async () => {
    await Promise.resolve();
  });
  expect(backend.pumpNativeEndpoint).toHaveBeenCalledTimes(1);
  view.rerender({
    backend,
    nativeGenerations,
    snapshot: snapshot(["session-a"]),
    session: sessionA,
    setNativePumpStats: vi.fn(),
    recordUiDiagnostic: vi.fn(),
  });
  await act(async () => {
    await Promise.resolve();
  });
  expect(backend.pumpNativeEndpoint).toHaveBeenCalledTimes(1);
  view.unmount();
});
