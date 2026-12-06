/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Node } from "@audiorouter/contracts";
import type { UiBackend } from "./backend";
import { AudioFileNodeEditor } from "./AudioFileNodeEditor";
import { demoSession } from "./fixtures";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function soundCheckFixture() {
  const recorderId = `audio-file-take-${(1_000_000).toString(36)}`;
  const audioNode = {
    id: "audio-file",
    kind: "audioFile",
    typeVersion: 1,
    name: "Sound Check replay",
    enabled: true,
    bypass: false,
    parameters: { fileName: "No file selected", loop: false },
    ports: [{ name: "out", direction: "output", channels: 1 }],
  } as Node;
  const recorder = {
    id: "voice-recorder",
    kind: "recorder",
    typeVersion: 1,
    name: "Voice Recorder",
    enabled: true,
    bypass: false,
    parameters: {},
    ports: [
      { name: "in", direction: "input", channels: 1 },
      { name: "out", direction: "output", channels: 1 },
    ],
  } as Node;
  const stopRecorder = vi.fn(async (): Promise<{ state: string; reason?: string }> => ({ state: "stopped" }));
  const backend = {
    connected: true,
    createRecorder: vi.fn(async () => undefined),
    armRecorder: vi.fn(async () => undefined),
    startRecorder: vi.fn(async () => undefined),
    listRecorders: vi.fn(async () => [{ sessionId: demoSession.id, nodeId: recorder.id, lastFrame: 128 }]),
    stopNodeRecording: stopRecorder,
    stopRecorder,
    listRecordings: vi.fn(async () => [{ id: "take-row", recorderId, state: "completed" }]),
    importTemporaryRecording: vi.fn(async () => ({
      mediaId: "temporary-media",
      fileName: "voice.wav",
      durationMs: 10_000,
    })),
  } as unknown as UiBackend;
  return { audioNode, recorder, recorderId, backend, stopRecorder };
}

describe("Audio File Sound Check", () => {
  it("automatically stops and prepares the take after 10 seconds", async () => {
    vi.useFakeTimers();
    vi.spyOn(Date, "now").mockReturnValue(1_000_000);
    const { audioNode, recorder, backend, stopRecorder } = soundCheckFixture();
    const onChange = vi.fn();
    const onSetMedia = vi.fn(() => true);
    render(
      <AudioFileNodeEditor
        node={audioNode}
        backend={backend}
        disabled={false}
        transportDisabled={false}
        sessionRunning
        state="stopped"
        sessionId={demoSession.id}
        currentSessionIdRef={{ current: demoSession.id }}
        recorderNodes={[recorder]}
        recorderStatuses={[]}
        onChange={onChange}
        onSetMedia={onSetMedia}
        onTransport={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Record Sound Check" }));
    await act(async () => {
      for (let index = 0; index < 8; index += 1) await Promise.resolve();
    });
    expect(screen.getByText(/stops automatically after 10 seconds/)).toBeTruthy();
    expect(stopRecorder).not.toHaveBeenCalled();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(9_999);
    });
    expect(stopRecorder).not.toHaveBeenCalled();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
      for (let index = 0; index < 12; index += 1) await Promise.resolve();
    });
    expect(stopRecorder).toHaveBeenCalledOnce();
    expect(backend.importTemporaryRecording).toHaveBeenCalledWith("take-row");
    expect(onSetMedia).toHaveBeenCalledTimes(1);
    expect(onSetMedia).toHaveBeenCalledWith("temporary-media", "voice.wav");
    expect(onChange).not.toHaveBeenCalledWith("mediaId", expect.anything());
    expect(onChange).not.toHaveBeenCalledWith("fileName", expect.anything());
    expect(screen.getByText(/Sound Check ready · 10 sec · expires in 24 hours/)).toBeTruthy();
    expect(screen.getByText(/Save this Audio File source before replaying it through the effects/)).toBeTruthy();
  });

  it("refuses an over-limit imported file name without changing either field", async () => {
    vi.useFakeTimers();
    vi.spyOn(Date, "now").mockReturnValue(1_000_000);
    const { audioNode, recorder, backend } = soundCheckFixture();
    (backend.importTemporaryRecording as ReturnType<typeof vi.fn>).mockResolvedValueOnce({
      mediaId: "temporary-media",
      fileName: "x".repeat(256),
      durationMs: 10_000,
    });
    const onChange = vi.fn();
    const onSetMedia = vi.fn(() => true);
    render(
      <AudioFileNodeEditor
        node={audioNode}
        backend={backend}
        disabled={false}
        transportDisabled={false}
        sessionRunning
        state="stopped"
        sessionId={demoSession.id}
        currentSessionIdRef={{ current: demoSession.id }}
        recorderNodes={[recorder]}
        recorderStatuses={[]}
        onChange={onChange}
        onSetMedia={onSetMedia}
        onTransport={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Record Sound Check" }));
    await act(async () => {
      for (let index = 0; index < 8; index += 1) await Promise.resolve();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
      for (let index = 0; index < 12; index += 1) await Promise.resolve();
    });
    expect(onSetMedia).not.toHaveBeenCalled();
    expect(onChange).not.toHaveBeenCalled();
  });

  it("the deadline stops only the Sound Check take", async () => {
    vi.useFakeTimers();
    vi.spyOn(Date, "now").mockReturnValue(1_000_000);
    const { audioNode, recorder, recorderId, backend, stopRecorder } = soundCheckFixture();
    render(
      <AudioFileNodeEditor
        node={audioNode}
        backend={backend}
        disabled={false}
        transportDisabled={false}
        sessionRunning
        state="stopped"
        sessionId={demoSession.id}
        currentSessionIdRef={{ current: demoSession.id }}
        recorderNodes={[recorder]}
        recorderStatuses={[]}
        onChange={vi.fn()}
        onSetMedia={vi.fn(() => true)}
        onTransport={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Record Sound Check" }));
    await act(async () => {
      for (let index = 0; index < 8; index += 1) await Promise.resolve();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
      for (let index = 0; index < 12; index += 1) await Promise.resolve();
    });
    expect(stopRecorder).toHaveBeenCalledOnce();
    expect(stopRecorder).toHaveBeenCalledWith(demoSession.id, recorder.id, expect.any(String), recorderId);
  });

  it("does not retry a definitive refusal that another take already owns the node", async () => {
    vi.useFakeTimers();
    vi.spyOn(Date, "now").mockReturnValue(1_000_000);
    const { audioNode, recorder, backend, stopRecorder } = soundCheckFixture();
    stopRecorder.mockResolvedValueOnce({ state: "failed", reason: "another take owns this recorder" });
    (backend.listRecordings as ReturnType<typeof vi.fn>).mockResolvedValueOnce([
      { id: "replacement-row", recorderId: "another-take", state: "completed" },
    ]);
    const onSetMedia = vi.fn(() => true);
    render(
      <AudioFileNodeEditor
        node={audioNode}
        backend={backend}
        disabled={false}
        transportDisabled={false}
        sessionRunning
        state="stopped"
        sessionId={demoSession.id}
        currentSessionIdRef={{ current: demoSession.id }}
        recorderNodes={[recorder]}
        recorderStatuses={[]}
        onChange={vi.fn()}
        onSetMedia={onSetMedia}
        onTransport={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Record Sound Check" }));
    await act(async () => {
      for (let index = 0; index < 8; index += 1) await Promise.resolve();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
      for (let index = 0; index < 12; index += 1) await Promise.resolve();
    });
    expect(stopRecorder).toHaveBeenCalledOnce();
    expect(onSetMedia).not.toHaveBeenCalled();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    expect(stopRecorder).toHaveBeenCalledOnce();
  });

  it("keeps Loop editable while the session is running", () => {
    const { audioNode, backend, recorder } = soundCheckFixture();
    const onChange = vi.fn();
    render(
      <AudioFileNodeEditor
        node={audioNode}
        backend={backend}
        disabled
        transportDisabled={false}
        sessionRunning
        state="playing"
        sessionId={demoSession.id}
        currentSessionIdRef={{ current: demoSession.id }}
        recorderNodes={[recorder]}
        recorderStatuses={[]}
        onChange={onChange}
        onSetMedia={vi.fn(() => true)}
        onTransport={vi.fn()}
      />,
    );

    const loop = screen.getByRole("checkbox", { name: "Loop" });
    expect((loop as HTMLInputElement).disabled).toBe(false);
    fireEvent.click(loop);
    expect(onChange).toHaveBeenCalledWith("loop", true);
  });
});
