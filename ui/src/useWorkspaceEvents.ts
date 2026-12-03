// Backend state-event subscription of the workspace (moved from App.tsx).
import { useEffect, useEffectEvent, type Dispatch, type RefObject, type SetStateAction } from "react";
import type { RecordingRow, Session, StateEventCategory } from "@audiorouter/contracts";
import {
  formatUiError,
  type RecorderStatus,
  type SnapshotCache,
  type UiBackend,
  type UiSnapshotState,
} from "./backend";
import { say, type UiMessage } from "./actionMessage";

/** State categories that can invalidate the workspace snapshot. Meter events
 * are intentionally excluded; diagnostics use the bounded snapshot path. */
export const WORKSPACE_EVENT_CATEGORIES = [
  "session.selectionChanged",
  "graph.committed",
  "runtime.crashed",
  "runtime.started",
  "runtime.activated",
  "runtime.stopped",
  "devices.changed",
  "devices.bindingInvalidated",
  "recovery.safeModeCleared",
  "virtualDevice.changed",
  "virtualBridge.failed",
  "virtualBridge.expired",
  "recorder.changed",
  "recording.metadataChanged",
  "recording.renamed",
  "recording.entryRemoved",
  "recording.recycled",
  "application.captureStateChanged",
  "runtime.recovered",
  "runtime.recoveryFailed",
  "comparison.restoreFailed",
] as const satisfies readonly StateEventCategory[];

/** Polls the backend's state events once a second; an event or a resync
 * refreshes the snapshot and the inventories it may have changed. */
export function useWorkspaceEvents({
  backend,
  hasSnapshot,
  session,
  snapshotCache,
  eventCursor,
  setSnapshotState,
  followBackendActiveSession,
  setActionMessage,
  refreshApplications,
  refreshDevices,
  refreshSessions,
  setRecordings,
  setRecordingsError,
  setRecorderStatuses,
  setRecorderStatusAvailable,
  reconnecting = false,
}: {
  backend: UiBackend;
  hasSnapshot: boolean;
  session: Session;
  snapshotCache: SnapshotCache;
  eventCursor: RefObject<{ backendEpoch: number; sequence: number }>;
  setSnapshotState: Dispatch<SetStateAction<UiSnapshotState>>;
  /** Adopts an active-session change made elsewhere (MCP, Stream Deck). */
  followBackendActiveSession: (sessionId: string) => boolean;
  setActionMessage: Dispatch<SetStateAction<UiMessage | null>>;
  refreshApplications: () => void;
  refreshDevices: (options?: { announce?: boolean }) => void;
  refreshSessions: () => Promise<unknown>;
  setRecordings: Dispatch<SetStateAction<RecordingRow[]>>;
  setRecordingsError: Dispatch<SetStateAction<string | null>>;
  setRecorderStatuses: Dispatch<SetStateAction<RecorderStatus[]>>;
  setRecorderStatusAvailable: Dispatch<SetStateAction<boolean>>;
  /** A user reconnect is running; the poll must not supersede its snapshot request. */
  reconnecting?: boolean;
}) {
  // Callbacks from the caller: always the latest, never a reason to restart polling.
  const reconnectRunning = useEffectEvent(() => reconnecting);
  const follow = useEffectEvent((sessionId: string) => followBackendActiveSession(sessionId));
  const showMessage = useEffectEvent((message: UiMessage) => setActionMessage(message));
  const boundEndpointIds = useEffectEvent(
    () => new Set(session.nodes.filter((node) => node.enabled).map((node) => node.parameters.endpointId)),
  );
  const updateSnapshot = useEffectEvent((update: SetStateAction<UiSnapshotState>) => setSnapshotState(update));
  const refreshInventories = useEffectEvent(() => {
    refreshApplications();
    refreshDevices({ announce: false });
    void refreshSessions();
  });
  const showRecordings = useEffectEvent((items: RecordingRow[]) => {
    setRecordings(items);
    setRecordingsError(null);
  });
  const showRecordingsError = useEffectEvent((message: string) => setRecordingsError(message));
  const showRecorders = useEffectEvent((items: RecorderStatus[] | null) => {
    if (items) setRecorderStatuses(items);
    setRecorderStatusAvailable(items !== null);
  });
  useEffect(() => {
    if (!backend.connected || !hasSnapshot) return;
    let active = true;
    let polling = false;
    let subscriptionFailed = false;
    const poll = async () => {
      if (!active || polling || reconnectRunning()) return;
      polling = true;
      try {
        const result = await backend.subscribe(
          eventCursor.current.sequence,
          session.id,
          eventCursor.current.backendEpoch,
          [...WORKSPACE_EVENT_CATEGORIES],
        );
        if (!active || reconnectRunning()) return;
        const selectionChangedEvent = result.events.find((event) => event.category === "session.selectionChanged");
        const activeSession =
          selectionChangedEvent && backend.getActiveSession ? await backend.getActiveSession() : null;
        if (!active || reconnectRunning()) return;
        const adoptedSessionId =
          activeSession?.sessionId && follow(activeSession.sessionId) ? activeSession.sessionId : session.id;
        const routeOutcome = result.events
          .filter(
            (event) =>
              event.category === "devices.bindingInvalidated" ||
              event.category === "runtime.recovered" ||
              event.category === "runtime.recoveryFailed",
          )
          .at(-1);
        const bridgeEvent = result.events.find(
          (event) => event.category === "virtualBridge.failed" || event.category === "virtualBridge.expired",
        );
        const comparisonRestoreFailed = result.events.some((event) => event.category === "comparison.restoreFailed");
        // Declared as errors in MESSAGE_TONES: "stopped" otherwise reads as a
        // success, which showed a green check and closed itself after 8 s
        // (owner, 2026-11-07).
        // The latest outcome wins: a recovery reported in the same batch as
        // the device change that caused it.
        if (routeOutcome?.category === "runtime.recoveryFailed") {
          showMessage(say("workspaceEvents.recoveryFailed"));
        } else if (routeOutcome?.category === "runtime.recovered") {
          showMessage(say("workspaceEvents.recovered"));
        } else if (routeOutcome?.category === "devices.bindingInvalidated") {
          // Include inactive endpoints: the removed microphone is no longer
          // in the active list. Inventory failure must not hide the warning.
          const devices = await backend.listDevices(true).catch(() => []);
          if (!active || reconnectRunning()) return;
          const boundIds = boundEndpointIds();
          const missing = devices.filter((device) => boundIds.has(device.id) && device.state !== "active");
          showMessage(
            missing.length
              ? say("workspaceEvents.deviceChangedNamed", { devices: missing.map((device) => device.name).join(", ") })
              : say("workspaceEvents.deviceChanged"),
          );
        } else if (bridgeEvent) {
          const bus = bridgeEvent.operationId;
          const expired = bridgeEvent.category === "virtualBridge.expired";
          // Whole sentences with and without the bus name: a translated noun
          // is never spliced into a sentence.
          if (bus)
            showMessage(say(expired ? "workspaceEvents.bridgeTimedOut" : "workspaceEvents.bridgeFailed", { bus }));
          else
            showMessage(say(expired ? "workspaceEvents.bridgeTimedOutUnnamed" : "workspaceEvents.bridgeFailedUnnamed"));
        } else if (comparisonRestoreFailed) {
          showMessage(say("workspaceEvents.comparisonRestoreFailed"));
        }
        if (subscriptionFailed || result.resyncRequired || result.events.length > 0) {
          const nextState = await snapshotCache.refresh(backend, adoptedSessionId);
          if (active && !reconnectRunning()) {
            updateSnapshot(nextState);
            refreshInventories();
            void backend
              .listRecordings(session.id)
              .then((items) => {
                if (active) showRecordings(items);
              })
              .catch((error) => {
                if (active) showRecordingsError(formatUiError(error, "Recording library unavailable"));
              });
            void backend
              .listRecorders()
              .then((items) => {
                if (active) showRecorders(items);
              })
              .catch(() => {
                if (active) showRecorders(null);
              });
            subscriptionFailed = nextState.stale;
            if (!nextState.stale)
              eventCursor.current = { backendEpoch: result.backendEpoch, sequence: result.nextSequence };
          }
        } else {
          eventCursor.current = { backendEpoch: result.backendEpoch, sequence: result.nextSequence };
        }
      } catch (error) {
        subscriptionFailed = true;
        if (active && !reconnectRunning())
          updateSnapshot((current) => ({
            ...current,
            stale: true,
            error: formatUiError(error, "Event subscription failed"),
          }));
      } finally {
        polling = false;
      }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 1000);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [backend, session.id, snapshotCache, hasSnapshot, eventCursor]);
}
