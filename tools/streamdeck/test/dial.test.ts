import { expect, it, vi } from "vitest";
import { ValueDial } from "../src/actions/dial.js";
import { AudioRouterStore } from "../src/store.js";

function fixture() {
  const store = new AudioRouterStore();
  store.state = "online";
  const node = { id: "voice", kind: "gain", name: "Mic", enabled: true, bypass: false };
  store.summary = { sessionId: "s", name: "Voice", playing: true, revision: 1, nodes: [node], privacyMuted: false };
  store.catalog = [{ kind: "gain", name: "Gain", parameters: [{ name: "gainDb", type: "number", minimum: -24, maximum: 12, unit: "dB", default: 0 }] }];
  const dial = new ValueDial(store);
  const action = { id: "dial", isDial: () => true, setFeedback: vi.fn().mockResolvedValue(undefined), showAlert: vi.fn().mockResolvedValue(undefined) };
  const settings = { nodeId: "voice", parameter: "gainDb", step: 0.5 };
  const turn = (ticks: number) => dial.onDialRotate({ action, payload: { settings, ticks } } as never);
  dial.onWillAppear({ action, payload: { settings } } as never);
  return { action, store, turn, dial };
}

it("serializes different dials even when reading the same session takes longer than the rate limit", async () => {
  const { action, store, turn, dial } = fixture();
  store.catalog[0].parameters.push({ name: "level", type: "number", default: 0 });
  const writes: unknown[] = [];
  vi.spyOn(store, "call").mockImplementation(async (method, params) => {
    if (method === "sessions.get") {
      const revision = writes.length;
      await new Promise(resolve => setTimeout(resolve, 160));
      return { revision, nodes: [{ id: "voice", parameters: {} }] };
    }
    if (params?.baseRevision !== writes.length) throw new Error("revisionConflict");
    writes.push(params?.parameters);
    return {};
  });
  await Promise.all([turn(2), dial.onDialRotate({ action: { ...action, id: "second" }, payload: {
    settings: { nodeId: "voice", parameter: "level" }, ticks: 3,
  } } as never)]);
  expect(writes).toHaveLength(2);
  expect(writes).toEqual(expect.arrayContaining([{ gainDb: 1 }, { level: 3 }]));
  expect(action.showAlert).not.toHaveBeenCalled();
});

it("shows the value and coalesces signed dial ticks against the saved value, bounded by the catalog", async () => {
  const { action, store, turn } = fixture();
  expect(action.setFeedback).toHaveBeenCalledWith({ title: "Mic", value: "0 dB" });
  let value = 10.25;
  const writes: number[] = [];
  vi.spyOn(store, "call").mockImplementation(async (method, params) => {
    if (method === "sessions.get") return { revision: writes.length, nodes: [{ id: "voice", parameters: { gainDb: value } }] };
    expect(method).toBe("nodes.set");
    expect(params).toEqual({ sessionId: "s", node: "voice", parameters: { gainDb: expect.any(Number) }, baseRevision: writes.length, idempotencyKey: expect.any(String) });
    value = (params?.parameters as { gainDb: number }).gainDb;
    writes.push(value);
    return {};
  });
  await Promise.all([turn(2), turn(3), turn(-2)]);
  await turn(2);
  await turn(-100);
  expect(writes).toEqual([11.75, 12, -24]);
  expect(action.showAlert).not.toHaveBeenCalled();
});

it("waits for the gesture to end, then refuses to overwrite a newer desktop revision", async () => {
  const { action, store, turn } = fixture();
  const call = vi.spyOn(store, "call").mockResolvedValueOnce({ revision: 7, nodes: [{ id: "voice", parameters: {} }] })
    .mockRejectedValueOnce(new Error("revisionConflict"));
  vi.useFakeTimers();
  try {
    const first = turn(1);
    for (let i = 0; i < 8; i++) {
      await vi.advanceTimersByTimeAsync(150);
      await turn(1);
    }
    expect(call).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(260);
    await first;
    expect(call.mock.calls[1][1]).toMatchObject({ baseRevision: 7, parameters: { gainDb: 4.5 } });
    expect(call).toHaveBeenCalledTimes(2);
    expect(action.showAlert).toHaveBeenCalledOnce();
  } finally { vi.useRealTimers(); }
});

it("rejects discrete parameters and missing defaults before sending a request", async () => {
  const { action, store, turn } = fixture();
  const call = vi.spyOn(store, "call");
  const spec = store.catalog[0].parameters[0];
  spec.step = 1;
  await turn(1);
  delete spec.step;
  spec.namePattern = "inputVolume:<upstreamNodeId>";
  await turn(1);
  delete spec.namePattern;
  delete spec.default;
  await turn(1);
  expect(call).not.toHaveBeenCalled();
  expect(action.showAlert).toHaveBeenCalledTimes(3);
});

it("drops queued turns when the connection is replaced", async () => {
  const { store, turn } = fixture();
  const call = vi.spyOn(store, "call");
  const pending = turn(-1);
  store.configure(null);
  await pending;
  expect(call).not.toHaveBeenCalled();
});
