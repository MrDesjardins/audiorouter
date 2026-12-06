import type { Edge, Node, Port, Session } from "@audiorouter/contracts";
import { useCallback, useEffect, useEffectEvent, useRef, useState } from "react";
import { sameSessionDraft } from "./sessionInventory";
import { isNodeKind } from "./toolGroups";

/**
 * Unsaved route edits survive quitting. Tray Quit and the window's Quit both
 * exit without asking the page, and a crash cannot ask at all, so the page keeps
 * a copy in a file beside the database while edits are unsaved, and offers it
 * back on the next launch. Only the desktop shell has that file; elsewhere this
 * does nothing.
 */

const WRITE_DELAY_MS = 400;

export interface StoredDraft {
  version: 1;
  sessionId: string;
  /** The saved revision these edits started from. */
  baseRevision: number;
  draft: Session;
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const isNumber = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value);
const isParameterValue = (value: unknown): value is boolean | number | string =>
  typeof value === "boolean" || typeof value === "string" || isNumber(value);
const isPort = (value: unknown): value is Port =>
  isRecord(value) &&
  typeof value.name === "string" &&
  (value.direction === "input" || value.direction === "output") &&
  (value.channels === 1 || value.channels === 2);
const isNode = (value: unknown): value is Node => {
  if (!isRecord(value)) return false;
  const { id, kind, typeVersion, name, enabled, bypass, parameters, ports } = value;
  return (
    typeof id === "string" &&
    id.length > 0 &&
    typeof kind === "string" &&
    isNodeKind(kind) &&
    typeVersion === 1 &&
    typeof name === "string" &&
    typeof enabled === "boolean" &&
    typeof bypass === "boolean" &&
    isRecord(parameters) &&
    Object.values(parameters).every(isParameterValue) &&
    Array.isArray(ports) &&
    ports.every(isPort)
  );
};
const isEdge = (value: unknown): value is Edge => {
  if (!isRecord(value)) return false;
  const { id, sourceNode, sourcePort, destinationNode, destinationPort, matrix, enabled } = value;
  return (
    typeof id === "string" &&
    id.length > 0 &&
    typeof sourceNode === "string" &&
    sourceNode.length > 0 &&
    typeof sourcePort === "string" &&
    sourcePort.length > 0 &&
    typeof destinationNode === "string" &&
    destinationNode.length > 0 &&
    typeof destinationPort === "string" &&
    destinationPort.length > 0 &&
    Array.isArray(matrix) &&
    matrix.every(isNumber) &&
    typeof enabled === "boolean"
  );
};

const canonicalNode = (node: Node): Node => ({
  id: node.id,
  kind: node.kind,
  typeVersion: 1,
  name: node.name,
  enabled: node.enabled,
  bypass: node.bypass,
  parameters: Object.fromEntries(Object.entries(node.parameters)),
  ports: node.ports.map((port) => ({ name: port.name, direction: port.direction, channels: port.channels })),
});
const canonicalEdge = (edge: Edge): Edge => ({
  id: edge.id,
  sourceNode: edge.sourceNode,
  sourcePort: edge.sourcePort,
  destinationNode: edge.destinationNode,
  destinationPort: edge.destinationPort,
  matrix: [...edge.matrix],
  enabled: edge.enabled,
});

/** Read a stored value back as a route, keeping only the fields a route has. */
export function decodeStoredDraft(value: unknown): StoredDraft | null {
  if (!isRecord(value) || value.version !== 1) return null;
  const { sessionId, baseRevision, draft } = value;
  if (typeof sessionId !== "string" || !sessionId) return null;
  if (typeof baseRevision !== "number" || !Number.isSafeInteger(baseRevision) || baseRevision < 0) return null;
  if (!isRecord(draft) || draft.id !== sessionId || draft.schemaVersion !== 1) return null;
  if (typeof draft.name !== "string" || !Array.isArray(draft.nodes) || !Array.isArray(draft.edges)) return null;
  // Structural fields the renderer dereferences must be typed here. Topology and
  // capabilities stay editable and are left to the backend's final validation.
  if (!draft.nodes.every(isNode) || !draft.edges.every(isEdge)) return null;
  return {
    version: 1,
    sessionId,
    baseRevision,
    draft: {
      id: sessionId,
      name: draft.name,
      schemaVersion: 1,
      revision: baseRevision,
      nodes: draft.nodes.map(canonicalNode),
      edges: draft.edges.map(canonicalEdge),
    },
  };
}

export type StoredDraftAction = "restore" | "already-saved" | "older" | "other-route" | "route-gone";

/** What a stored copy means now, given the route the backend has open. */
export function storedDraftAction(
  stored: StoredDraft,
  session: Session,
  knownIds: readonly string[],
): StoredDraftAction {
  if (stored.sessionId !== session.id) {
    return knownIds.length > 0 && !knownIds.includes(stored.sessionId) ? "route-gone" : "other-route";
  }
  if (stored.baseRevision !== session.revision) return "older";
  return sameSessionDraft(stored.draft, session) ? "already-saved" : "restore";
}

const shellInvoke = () => (typeof window === "undefined" ? undefined : window.__TAURI_INTERNALS__?.invoke);

export function useDraftRecovery({
  ready,
  draft,
  session,
  unsaved,
  knownSessionIds,
  onRestore,
  onOlder,
  onOtherRoute,
  onFailure,
}: {
  /** The backend's real route is open, not the startup placeholder. */
  ready: boolean;
  draft: Session;
  session: Session;
  unsaved: boolean;
  knownSessionIds: readonly string[];
  onRestore: (draft: Session) => void;
  /** The route was saved after these edits; the user decides which one wins. */
  onOlder: (draft: Session) => void;
  onOtherRoute: (sessionId: string) => void;
  onFailure: (message: string) => void;
}) {
  const [stored, setStored] = useState<StoredDraft | null>(null);
  const [loaded, setLoaded] = useState(false);
  /** A copy of this page's edits is on disk, so a clean page must remove it. */
  const wroteCopy = useRef(false);
  const timer = useRef<number | null>(null);
  const latest = useRef({ draft, session, unsaved });
  latest.current = { draft, session, unsaved };

  const reportFailure = useEffectEvent((error: unknown) => {
    const type = error instanceof Error ? error.name.slice(0, 48) : typeof error;
    onFailure(`Keeping unsaved edits failed (${type})`);
  });
  const write = useCallback(async (value: StoredDraft | null) => {
    const invoke = shellInvoke();
    if (!invoke) return;
    await invoke("set_ui_draft", { draft: value });
  }, []);
  const writeLatest = useCallback(async () => {
    const current = latest.current;
    if (!current.unsaved) return;
    // The saved revision advances when another client saves while this page keeps
    // its older edits. The envelope must describe the edit's own base, not the
    // newer saved revision, or a restart misreads a conflict as an ordinary
    // restore and lets the next Save replace the other client's work.
    if (current.draft.id !== current.session.id) return;
    wroteCopy.current = true;
    await write({
      version: 1,
      sessionId: current.draft.id,
      baseRevision: current.draft.revision,
      draft: current.draft,
    });
  }, [write]);
  const cancelTimer = () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
  };

  useEffect(() => {
    const invoke = shellInvoke();
    if (!invoke) return;
    let active = true;
    // Inside an async function, so a bridge that throws is reported like one that rejects.
    void (async () => invoke("get_ui_draft"))()
      .then((value) => {
        if (!active) return;
        setStored(decodeStoredDraft(value));
        setLoaded(true);
      })
      .catch((error: unknown) => {
        if (!active) return;
        reportFailure(error);
        setLoaded(true);
      });
    return () => {
      active = false;
    };
  }, []);

  // Decide once what the stored copy means. A copy for another route waits
  // until that route opens; a copy that cannot be used is removed.
  const toldOtherRoute = useRef(false);
  const answer = useEffectEvent((action: StoredDraftAction, copy: StoredDraft) => {
    if (action === "other-route") {
      if (!toldOtherRoute.current) onOtherRoute(copy.sessionId);
      toldOtherRoute.current = true;
      return;
    }
    setStored(null);
    if (action === "restore") {
      // The copy on disk now belongs to this page: discarding must remove it,
      // even before the next write.
      wroteCopy.current = true;
      onRestore(copy.draft);
    } else if (action === "older") onOlder(copy.draft);
    else void write(null).catch((error: unknown) => reportFailure(error));
  });
  const sessionId = session.id;
  const sessionRevision = session.revision;
  const knownIdsKey = knownSessionIds.join("\n");
  useEffect(() => {
    if (!ready || !stored) return;
    answer(storedDraftAction(stored, latest.current.session, knownIdsKey ? knownIdsKey.split("\n") : []), stored);
  }, [ready, stored, sessionId, sessionRevision, knownIdsKey]);

  // Keep the copy current. A copy waiting for another route stays until this
  // page has edits of its own to keep: the file holds one route's edits.
  const waitingForDecision = stored !== null && stored.sessionId === sessionId;
  useEffect(() => {
    if (!loaded || !ready || waitingForDecision) return;
    if (!unsaved) {
      if (wroteCopy.current) {
        wroteCopy.current = false;
        void write(null).catch((error: unknown) => reportFailure(error));
      }
      return;
    }
    cancelTimer();
    timer.current = window.setTimeout(() => {
      timer.current = null;
      setStored(null);
      void writeLatest().catch((error: unknown) => reportFailure(error));
    }, WRITE_DELAY_MS);
    return cancelTimer;
  }, [loaded, ready, waitingForDecision, unsaved, draft, write, writeLatest]);

  return {
    /** Write the current edits now, for a Quit that is about to exit. */
    flush: useCallback(async () => {
      cancelTimer();
      await writeLatest();
    }, [writeLatest]),
    /** Forget the stored copy: the user chose not to keep it. */
    forget: useCallback(async () => {
      setStored(null);
      wroteCopy.current = false;
      await write(null);
    }, [write]),
  };
}
