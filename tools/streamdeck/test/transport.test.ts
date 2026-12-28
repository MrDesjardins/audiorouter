import { expect, it, vi } from "vitest";
import { PlayAction } from "../src/actions/play.js";
import { AudioRouterStore } from "../src/store.js";
import { ApiError } from "../src/api.js";

it.each([true, false])("can only stop after device access is withdrawn (playing=%s)", async playing => {
  const store = new AudioRouterStore();
  store.state = "online";
  store.summary = { sessionId: "s", name: "Voice", playing: !playing, revision: 1, nodes: [], privacyMuted: false };
  const call = vi.spyOn(store, "call").mockRejectedValueOnce(new ApiError("denied", 403)).mockResolvedValueOnce({ playing }).mockResolvedValue({});
  const showAlert = vi.fn().mockResolvedValue(undefined);
  await new PlayAction(store).onKeyDown({ action: { id: "key", showAlert }, payload: { settings: {} } } as never);
  expect(call.mock.calls.map(([method]) => method)).toEqual(["sessions.togglePlay", "sessions.summary", ...(playing ? ["session.stop"] : [])]);
  expect(showAlert).toHaveBeenCalledTimes(playing ? 0 : 1);
});

it("can restart immediately after stopping before the next summary arrives", async () => {
  const store = new AudioRouterStore();
  store.state = "online";
  store.summary = { sessionId: "s", name: "Voice", playing: true, revision: 1, nodes: [], privacyMuted: false };
  let running = true;
  const call = vi.spyOn(store, "call").mockImplementation(async method => {
    running = method === "sessions.togglePlay" ? !running : method === "sessions.play";
    return { state: running ? "running" : "stopped" };
  });
  const play = new PlayAction(store);
  const press = (mode: string) => play.onKeyDown({ action: { id: "key" }, payload: { settings: { press: mode } } } as never);
  await press("toggle");
  expect(running).toBe(false);
  await press("toggle");
  expect(running).toBe(true);
  await press("stop");
  await press("play");
  expect(call.mock.calls.map(([method]) => method)).toEqual(["sessions.togglePlay", "sessions.togglePlay", "session.stop", "sessions.play"]);
  expect(new Set(call.mock.calls.map(([, params]) => params?.idempotencyKey)).size).toBe(4);
});
