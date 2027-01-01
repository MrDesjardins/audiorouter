// Properties editor of an Audio File node (moved from App.tsx).
import { useEffect, useRef, useState } from "react";
import type { Node } from "@audiorouter/contracts";
import { say, type UiMessage } from "./actionMessage";
import { uiError, type RecorderStatus, type UiBackend } from "./backend";
import { audioUploadProblem, uploadAudioMedia } from "./audioUpload";
import { audioFileMediaProblem } from "./audioFileMedia";
import { uiIdempotencyKey } from "./idempotency";
import { PanelMessage } from "./PanelMessage";
import { BooleanField } from "./BooleanField";
import { useMessages } from "./i18n/useMessages";
import { FileField } from "./FileField";

export function AudioFileNodeEditor(props: Parameters<typeof AudioFileNodeEditorContent>[0]) {
  return <AudioFileNodeEditorContent key={JSON.stringify([props.sessionId, props.node.id])} {...props} />;
}

function AudioFileNodeEditorContent({
  node,
  backend,
  disabled,
  transportDisabled,
  sessionRunning,
  state,
  sessionId,
  currentSessionIdRef,
  recorderNodes,
  recorderStatuses,
  onChange,
  onSetMedia,
  onTransport,
}: {
  node: Node;
  backend: UiBackend;
  disabled: boolean;
  transportDisabled: boolean;
  sessionRunning: boolean;
  state: "playing" | "paused" | "stopped";
  sessionId: string;
  currentSessionIdRef: { current: string };
  recorderNodes: Node[];
  recorderStatuses: RecorderStatus[];
  onChange: (name: string, value: boolean | number | string) => void;
  /** Replaces the media ID and display name as one undoable binding. */
  onSetMedia: (mediaId: string, fileName: string) => boolean;
  onTransport: (nodeId: string, action: "play" | "pause" | "stop") => void;
}) {
  const tr = useMessages();
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<UiMessage | null>(() => say("g2.afChoosePrompt"));
  const [selectedRecorder, setSelectedRecorder] = useState("");
  const [takeState, setTakeState] = useState<"idle" | "recording" | "importing" | "retry">("idle");
  const activeTake = useRef<{ recorderId: string; nodeId: string; stopped: boolean; stopKey: string } | null>(null);
  const takeBusy = useRef(false);
  const stopTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const assignMedia = (mediaId: string, fileName: string) => {
    if (audioFileMediaProblem(mediaId, fileName) || !onSetMedia(mediaId, fileName))
      throw new Error(tr("g1.appInvalidAudioSource"));
  };
  const status = recorderStatuses.find((item) => item.sessionId === sessionId && item.nodeId === selectedRecorder);
  const recorderNode = recorderNodes.find((item) => item.id === selectedRecorder);
  useEffect(() => {
    if (!recorderNodes.some((item) => item.id === selectedRecorder)) setSelectedRecorder(recorderNodes[0]?.id ?? "");
  }, [recorderNodes, selectedRecorder]);
  const stopAndImportTake = async () => {
    const take = activeTake.current;
    if (!take || takeBusy.current) return;
    takeBusy.current = true;
    if (stopTimer.current) clearTimeout(stopTimer.current);
    stopTimer.current = null;
    setBusy(true);
    setTakeState("importing");
    let refusal: string | null = null;
    try {
      // Stop at the backend's current frame, but only when this exact take still
      // owns the node. No inventory read may delay the deadline.
      if (!take.stopped) {
        const result = await backend.stopNodeRecording(sessionId, take.nodeId, take.stopKey, take.recorderId);
        take.stopped = true;
        if (result.state === "failed" || result.state === "mismatch")
          refusal = result.reason ?? tr("g2.afImportFailedTake");
      }
      const recordings = await backend.listRecordings(sessionId);
      const recording = [...recordings]
        .reverse()
        .find((item) => item.recorderId === take.recorderId && item.state === "completed");
      if (!recording) {
        if (refusal) {
          // A definitive refusal is not retried: another take now owns the node.
          // The original take never finished, so there is nothing to import.
          setMessage(uiError(new Error(refusal), tr("g2.afImportFailedTake")));
          activeTake.current = null;
          setTakeState("idle");
          return;
        }
        throw new Error(tr("g2.afTakeNotFinal"));
      }
      const media = await backend.importTemporaryRecording(recording.id);
      if (currentSessionIdRef.current === sessionId) assignMedia(media.mediaId, media.fileName);
      setMessage(say("g2.afSoundCheckReady", { sec: Math.round(media.durationMs / 1000) }));
      activeTake.current = null;
      setTakeState("idle");
    } catch (error) {
      setMessage(uiError(error, tr("g2.afImportFailedTake")));
      setTakeState("retry");
      if (!take.stopped) {
        // Keep trying to stop the original take even if Properties was left.
        stopTimer.current = setTimeout(() => void stopAndImportTake(), 1000);
      }
    } finally {
      takeBusy.current = false;
      setBusy(false);
    }
  };
  const startTemporaryTake = async () => {
    if (!selectedRecorder || busy || takeBusy.current || activeTake.current || !backend.connected || !sessionRunning)
      return;
    takeBusy.current = true;
    const recorderId = `audio-file-take-${Date.now().toString(36)}`;
    setBusy(true);
    setMessage(say("g2.afPreparing"));
    try {
      const channels = recorderNode?.ports.find((port) => port.direction === "input")?.channels ?? 2;
      await backend.createRecorder({
        sessionId,
        nodeId: selectedRecorder,
        recorderId,
        format: "wavPcm16",
        sequence: Date.now(),
        channels,
        sampleRate: 48000,
        dither: false,
        queueCapacity: 8,
        maximumChunksPerPass: 1,
        idempotencyKey: uiIdempotencyKey("temporary-take-create"),
      });
      await backend.armRecorder(sessionId, uiIdempotencyKey("temporary-take-arm"), selectedRecorder);
      const frame = status?.lastFrame ?? 0;
      await backend.startRecorder(sessionId, frame, uiIdempotencyKey("temporary-take-start"), selectedRecorder);
      activeTake.current = {
        recorderId,
        nodeId: selectedRecorder,
        stopped: false,
        stopKey: uiIdempotencyKey("temporary-take-stop"),
      };
      setTakeState("recording");
      setMessage(say("g2.afRecording"));
      stopTimer.current = setTimeout(() => {
        void stopAndImportTake();
      }, 10_000);
    } catch (error) {
      setMessage(uiError(error, tr("g2.afTakeStartFailed")));
      setTakeState("idle");
    } finally {
      takeBusy.current = false;
      setBusy(false);
    }
  };
  const importFile = async (file?: File) => {
    if (!file) return;
    const problem = audioUploadProblem(file);
    if (problem) {
      setMessage(problem);
      return;
    }
    setBusy(true);
    setMessage(say("g2.afImporting", { name: file.name }));
    try {
      const media = await uploadAudioMedia(backend, file);
      if (currentSessionIdRef.current !== sessionId) return;
      assignMedia(media.mediaId, media.fileName);
      setMessage(
        say("g2.afImported", {
          name: media.fileName,
          sec: Math.round(media.durationMs / 1000),
          channels: media.channels === 1 ? tr("g2.afChannelOne") : tr("g2.afChannelMany", { n: media.channels }),
        }),
      );
    } catch (error) {
      setMessage(uiError(error, tr("g2.afImportFailed")));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="node-binding-editor audio-file-editor" aria-label={tr("g2.afSettingsAria")}>
      <div>
        <p className="eyebrow">{tr("g2.afSource")}</p>
        <strong>{String(node.parameters.fileName ?? tr("g2.afNoFile"))}</strong>
      </div>
      <label>
        {tr("g2.afChooseFile")}
        <FileField
          aria-label={tr("g2.afChooseFile")}
          accept="audio/wav,audio/mpeg,.wav,.mp3"
          disabled={disabled || busy || takeState !== "idle"}
          onChange={(event) => {
            void importFile(event.target.files?.[0]);
            event.currentTarget.value = "";
          }}
        />
      </label>
      <section className="temporary-take" aria-label={tr("g2.afSoundCheck")}>
        <p className="eyebrow">{tr("g2.afSoundCheck")}</p>
        <label>
          {tr("g2.afVoiceRecorder")}
          <select
            aria-label={tr("g2.afRecorderAria")}
            value={selectedRecorder}
            disabled={!backend.connected || busy || takeState !== "idle" || recorderNodes.length === 0}
            onChange={(event) => setSelectedRecorder(event.target.value)}
          >
            <option value="">{tr("g2.afChooseRecorder")}</option>
            {recorderNodes.map((item) => (
              <option key={item.id} value={item.id}>
                {item.name || item.id}
              </option>
            ))}
          </select>
        </label>
        {takeState === "recording" || takeState === "retry" ? (
          <button type="button" className="secondary" disabled={busy} onClick={() => void stopAndImportTake()}>
            {tr("g2.afStopPrepare")}
          </button>
        ) : (
          <button
            type="button"
            className="secondary"
            disabled={!backend.connected || !sessionRunning || busy || !selectedRecorder}
            onClick={() => void startTemporaryTake()}
          >
            {takeState === "importing" ? tr("g2.afPreparingBtn") : tr("g2.afRecordBtn")}
          </button>
        )}
        <small>{tr("g2.afTakeHelp")}</small>
      </section>
      <div className="audio-file-inspector-transport" aria-label={tr("g2.afTransportAria")}>
        <button
          type="button"
          className="secondary"
          disabled={transportDisabled || !node.parameters.mediaId || state === "playing"}
          onClick={() => onTransport(node.id, "play")}
        >
          {tr("g2.afPlay")}
        </button>
        <button
          type="button"
          className="secondary"
          disabled={transportDisabled || !node.parameters.mediaId || state !== "playing"}
          onClick={() => onTransport(node.id, "pause")}
        >
          {tr("g2.afPause")}
        </button>
        <button
          type="button"
          className="secondary"
          disabled={transportDisabled || !node.parameters.mediaId || state === "stopped"}
          onClick={() => onTransport(node.id, "stop")}
        >
          {tr("g2.afStop")}
        </button>
        <span className="audio-file-node-state" role="status">
          {tr(
            state === "playing" ? "g2.afStatePlaying" : state === "paused" ? "g2.afStatePaused" : "g2.afStateStopped",
          )}
        </span>
      </div>
      <BooleanField
        label={tr("g2.afLoop")}
        checked={node.parameters.loop === true}
        disabled={!backend.connected || busy}
        onChange={(checked) => onChange("loop", checked)}
      />
      <div className="audio-file-editor-status">
        <PanelMessage message={message} />
      </div>
      <small>{tr("g2.afLimits")}</small>
    </div>
  );
}
