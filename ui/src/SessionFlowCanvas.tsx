import { say, type UiMessage } from "./actionMessage";
import { optionalLocalStorage, readPresentationJson, writePresentationJson } from "./presentationStorage";
import { FLOW_GROUPS, humanizeNodeKind, nodeFlowGroup } from "./canvasNodeKinds";
import { CanvasConnectorMeasurements } from "./CanvasConnectorMeasurements";
import { CanvasContextMenu } from "./CanvasContextMenu";
import { CardDeleteButton } from "./CardDeleteButton";
import { arrangeRoute } from "./smartLayout";
import {
  Background,
  BaseEdge,
  Controls,
  EdgeLabelRenderer,
  Handle,
  Position,
  ReactFlow,
  useInternalNode,
  type Connection,
  type Edge as FlowEdge,
  MiniMap,
  Panel,
  ViewportPortal,
  type EdgeProps,
  type Node as FlowNode,
  type NodeProps,
  type ReactFlowInstance,
} from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import {
  createContext,
  memo,
  useCallback,
  useContext,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent,
  type ReactNode,
  type RefObject,
  type CSSProperties,
  type FocusEvent as ReactFocusEvent,
} from "react";
import { createPortal } from "react-dom";
import { flowEdgeGeometry } from "./flowGeometry";
import { useLiveDiagnostics, type TelemetryStore } from "./liveTelemetry";
import type { DiagnosticsSnapshot, Node, Session } from "@audiorouter/contracts";
import {
  readLayout,
  writeLayout,
  readNodeSizes,
  writeNodeSizes,
  readEdgeLayout,
  writeEdgeLayout,
  type EdgeSide,
  type EdgeLayoutSides,
  type LayoutPositions,
  type NodeLayoutSizes,
} from "./layout";
import {
  canvasOwners,
  layoutCanvasItems,
  moveCanvasItems,
  resizeGroupsTogether,
  movementLocked,
  type CanvasRect,
  type LayoutAction,
} from "./canvasGeometry";
import {
  arrangedCanvasSnapshot,
  canvasLayoutChanged,
  emptyCanvasHistory,
  geometryChanged,
  recordCanvasHistory,
  restoreCanvasHistory,
  type CanvasSnapshot,
} from "./canvasHistory";
import { nodePortLabelsText } from "./graphView";
import { applyCableAvailability, libraryEntries, toolLabel, type LibraryEntry } from "./library";
import { cableName, useVirtualCableStatus } from "./virtualCableStatus";
import {
  DEFAULT_NETWORK_AUDIO_PORT,
  GAIN_MAX_DB,
  GAIN_MIN_DB,
  mixerInputs,
  mixerInputVolumeKey,
  type LibraryNodeKind,
} from "./draft";
import { networkTelemetryText } from "./NetworkNodeEditor";
import { PROCESSOR_ACTIONS, processorLabel } from "./DraftConnectionList";
import { TestSignalPlaybackControls } from "./TestSignalPlaybackControls";
import type { RecorderStatus } from "./backend";
import { hasLearnedNoise } from "./SpectralGateEditor";
import { CanvasGroupRenderer, type CanvasGroup } from "./CanvasGroups";
import { FlowActiveLayers, FlowArrow, FlowComets, FlowMotionProvider, MAX_COMETS } from "./flowLine";
import { cometsPerConnection, liveFreshWindowMs, liveRefreshIntervalMs } from "./liveRefresh";
import type { FlowAnimationMode, FlowBend } from "./preferences";
import { RecordButton } from "./RecorderControls";
import {
  appendLibraryNode as appendPreviewNode,
  appendPluginPlaceholderNode,
  rendersOwnAudio,
  unfedRouteNodes,
} from "./draft";
import { nodeAttention, PRIVACY_MUTED_KINDS, type NodeAttention } from "./nodeAttention";
import {
  draggedLibraryKind,
  draggedPluginEntry,
  endLibraryDrag,
  PLUGIN_DRAG_KIND,
  readLibraryDropKind,
  setLibraryDragOverCanvas,
  startLibraryDrag,
} from "./libraryDrag";

/** Kinds a library drag can carry (library tools and virtual buses). */
const DRAGGABLE_KINDS = [
  ...libraryEntries
    .map((entry) => entry.kind ?? entry.virtualKind)
    .filter((kind): kind is NonNullable<typeof kind> => Boolean(kind)),
];
const DROP_PREVIEW_ID = "__drop-preview";
/** Where the pointer holds the preview card (its title area). */
const DROP_GRAB_OFFSET = { x: 90, y: 28 };
/** Cards land on the canvas dots; the arrow keys move a selected card by the same step. */
const CANVAS_GRID = 24;
const CANVAS_SNAP: [number, number] = [CANVAS_GRID, CANVAS_GRID];
/**
 * The smallest card text is 11 px at 100 %. Use this zoom when revealing a newly added
 * card; opening a route instead fits the complete overview (UI-36).
 */
const READABLE_ZOOM = 1;

/** Open with the complete route visible; users can zoom in to edit individual cards. */
function openRouteView<N extends FlowNode, E extends FlowEdge>(flow: ReactFlowInstance<N, E>, duration: number) {
  const canvas = document.querySelector<HTMLElement>(".session-flow-canvas");
  // Settings hides the canvas. Moving its viewport while it has no size can
  // produce non-finite intermediate transforms in React Flow's animations.
  if (!canvas || canvas.clientWidth <= 0 || canvas.clientHeight <= 0) return;
  // Leave room above the route for the floating map, especially in short canvases.
  const map = canvas.querySelector<HTMLElement>(".canvas-minimap");
  const top = map ? map.offsetHeight + 24 : 32;
  void flow.fitView({
    padding: { top: `${top}px`, right: "32px", bottom: "32px", left: "56px" },
    minZoom: 0,
    maxZoom: READABLE_ZOOM,
    duration,
  });
}
const FIT_PADDING = 0.2;
const MINIMAP_KEY = "audiorouter.ui.canvas-minimap";
import { nextPeakHold, type PeakHold } from "./dynamics";
import { DuckGlyph } from "./DuckGlyph";
import { Icon, libraryEntryIcon, NODE_KIND_ICONS } from "./icons";
import { canvasGuides, guideLabel, NO_GUIDES, type CanvasGuides } from "./canvasGuides";
import { sliderFill } from "./Slider";
import { SoundboardNodeControls } from "./SoundboardNodeControls";
import type { NodeDeviceUsers } from "./appUsage";

export const LIBRARY_DROP_SOURCE = "__audiorouter_library_drop__";
export { LIBRARY_DROP_MIME } from "./libraryDrag";

export type CanvasLayoutHistoryControls = {
  restore: (direction: "undo" | "redo") => void;
  rememberPanelWidth: (before: number, after: number) => void;
};

type SessionFlowCanvasProps = {
  groups?: CanvasGroup[];
  selectedGroupId?: string;
  selectedGroupIds?: string[];
  onSelectGroup?: (id: string) => void;
  onChangeGroup?: (id: string, patch: Partial<CanvasGroup>) => void;
  onChangeGroups?: (patches: Map<string, Partial<CanvasGroup>>) => void;
  onRemoveGroup?: (id: string) => void;
  session: Session;
  pendingNodeIds?: ReadonlySet<string>;
  nodeSaveState?: "needs-save" | "autosave" | "saving";
  selectedNodeId: string;
  selectedNodeIds?: string[];
  onSelect: (id: string) => void;
  onSelectMany?: (ids: string[]) => void;
  onSelectItems?: (ids: string[]) => void;
  layoutActionsRef?: RefObject<((action: LayoutAction) => void) | null>;
  centerAdditionRef?: RefObject<string | null>;
  /** A route just made from a goal: arrange it once on opening, at a readable zoom. */
  arrangeSessionId?: string | null;
  onArranged?: () => void;
  /** Lets the window's Undo, Redo and shortcuts reach the layout history. */
  layoutHistoryRef?: RefObject<CanvasLayoutHistoryControls | null>;
  /** Reported on every change to the layout history. */
  onLayoutHistory?: (state: { canUndo: boolean; canRedo: boolean }) => void;
  /** One layout history step happened: a new edit, or a restore from any control. */
  onLayoutHistoryStep?: (step: "edit" | "undo" | "redo") => void;
  panelWidth?: number;
  onPanelWidth?: (width: number) => void;
  onLayoutSelection?: (sessionId: string, items: CanvasRect[]) => void;
  onLayoutMessage?: (message: UiMessage) => void;
  onCopyNode?: (nodeId: string) => void;
  onDuplicateNode?: (nodeId: string) => void;
  onRenameNode?: (nodeId: string) => void;
  /** Turn one tool's Enabled or Bypass on or off from its right-click menu. */
  onChangeNodeFlag?: (nodeId: string, flag: "enabled" | "bypass", value: boolean) => void;
  /** A save or Start/Stop is in progress, so Enabled and Bypass cannot change yet. */
  nodeFlagsDisabled?: boolean;
  onPasteNode?: (position: { x: number; y: number }) => string | void;
  canPasteNode?: boolean;
  onConnect: (connection: Connection, dropPosition?: { x: number; y: number }) => string | void;
  onRemoveConnection?: (edgeId: string) => void;
  onToggleConnection?: (edgeId: string, enabled: boolean) => void;
  onInsertProcessor?: (edgeId: string, kind: import("./draft").InsertableProcessorKind) => void;
  onRemoveNode?: (nodeId: string) => void;
  onAddLibraryNode?: (kind: LibraryNodeKind, position: { x: number; y: number }) => string | void;
  /** Add a scanned plugin dragged from the Plugins list where it was dropped. */
  onAddPluginNode?: (entry: import("@audiorouter/contracts").PluginScanEntry) => string | void;
  onAddVirtualBusNode?: (
    direction: "renderSource" | "captureSink",
    position: { x: number; y: number },
  ) => string | void;
  diagnostics?: DiagnosticsSnapshot | null;
  /** Live meter telemetry for `diagnostics`; read only by the views that show it. */
  telemetryStore?: TelemetryStore;
  /** Settings → Appearance → Animated connections; comets move only when this allows. */
  flowAnimation?: FlowAnimationMode;
  /** Settings → Appearance → Connection bends; the drawn line shape, never audio. */
  flowBend?: FlowBend;
  /** Extra buttons in the canvas toolbar, and the panel they open over the canvas. */
  toolbarActions?: ReactNode;
  canvasOverlay?: ReactNode;
  sessionRunning?: boolean;
  sessionActionBusy?: boolean;
  testSignalPlaybackReady?: boolean;
  testSignalEndpointPrepared?: boolean;
  onStartTestSignal?: () => void;
  onStopTestSignal?: () => void;
  onAudioSourceTransport?: (nodeId: string, action: "play" | "pause" | "stop") => void;
  audioSourceStates?: Record<string, "playing" | "paused" | "stopped">;
  onTimeShiftTransport?: (nodeId: string, action: "pause" | "resume" | "back" | "forward" | "live") => void;
  timeShiftStatuses?: Record<
    string,
    { state: "live" | "delayed" | "paused"; delaySeconds: number; bufferedSeconds: number }
  >;
  recorderStatuses?: RecorderStatus[];
  /** Nodes the last Play refused, with the backend's reason (`nodeNotReady`). */
  nodeIssues?: Record<string, string>;
  onSetNodeParameter?: (nodeId: string, name: string, value: boolean | number | string) => void;
  /** One-click Record / Stop on a Recorder node. */
  onToggleRecording?: (nodeId: string, record: boolean) => void;
  recordingBusyNodeId?: string | null;
  onOpenPluginPicker?: (edgeId?: string) => void;
  onOpenApplicationPicker?: () => void;
  onConnectionRejected?: (message: UiMessage) => void;
  canEdit?: boolean;
  /**
   * The apps on each device node's device (D1); null until the first check,
   * absent when apps cannot be checked (no backend). Device nodes always
   * reserve the footer line (UI-17).
   */
  deviceUsers?: Map<string, NodeDeviceUsers> | null;
};

// Every node below renders its own complete set of Handle components (one
// per port per side, via EDGE_SIDES) inside data.label. Without an explicit
// custom node type, React Flow falls back to its built-in "default" node
// type, which *also* renders its own implicit target/source Handle at
// Top/Bottom in addition to whatever data.label contains — producing a
// visible extra handle on the top and bottom edges only (matching a
// user-reported "3 dots on top/bottom, 2 on left/right" screenshot). A
// bare pass-through component registered as the node type renders only
// data.label, with no implicit handles of its own. Defined at module scope
// so its identity is stable across renders; recreating this object on
// every render is a documented React Flow foot-gun that forces internal
// node type remounts.
function FlowNodeRenderer({ data }: NodeProps) {
  // A test that sets this counter proves meter ticks leave the cards alone
  // (e2e/canvas-live-performance.pw.ts); otherwise nothing is counted.
  const counts = globalThis as { __audiorouterCardRenders?: number };
  if (typeof counts.__audiorouterCardRenders === "number") counts.__audiorouterCardRenders += 1;
  return <>{(data as { label?: ReactNode }).label}</>;
}

/**
 * Live meter values for the canvas. Meter ticks reach only the views that
 * read this context (node visuals, connection lights, Duck trigger links),
 * so the canvas, its node cards and React Flow's node store are rebuilt only
 * on real changes, not 20 times a second while audio plays.
 */
type LiveCanvas = { diagnostics: DiagnosticsSnapshot | null; fresh: boolean };
const LiveCanvasContext = createContext<LiveCanvas>({ diagnostics: null, fresh: false });

function LiveCanvasProvider({
  store,
  diagnostics,
  freshMs,
  children,
}: {
  store?: TelemetryStore;
  diagnostics: DiagnosticsSnapshot | null;
  /** How long a reading counts as fresh; follows the refresh period of the route. */
  freshMs: number;
  children: ReactNode;
}) {
  const live = useLiveDiagnostics(store, diagnostics);
  // Telemetry is fresh for `freshMs` after each update; then connections show stale.
  const [fresh, setFresh] = useState(false);
  useEffect(() => {
    if (!live) {
      setFresh(false);
      return;
    }
    setFresh(true);
    const timer = window.setTimeout(() => setFresh(false), freshMs);
    return () => window.clearTimeout(timer);
  }, [live, freshMs]);
  const value = useMemo<LiveCanvas>(() => ({ diagnostics: live, fresh }), [live, fresh]);
  return <LiveCanvasContext.Provider value={value}>{children}</LiveCanvasContext.Provider>;
}
const NODE_TYPES = { flowNode: FlowNodeRenderer, visualGroup: CanvasGroupRenderer };
const ownValue = <T,>(values: Record<string, T>, id: string): T | undefined =>
  Object.hasOwn(values, id) ? values[id] : undefined;

const IDLE_CONNECTION_MODE = "idle" as const;
const EDGE_SIDES: EdgeSide[] = ["left", "right", "top", "bottom"];

/** About the width of a connection's action bar, in canvas units. */
const EDGE_BAR_ROOM = 100;

/** Cards this close leave the bar no gap to sit in, so it would cover their controls. */
export function edgeBarWouldCoverCards(source: { x: number }, target: { x: number }) {
  return Math.abs(target.x - source.x) < EDGE_BAR_ROOM;
}
const edgeSidePosition = (side: EdgeSide) =>
  side === "left" ? Position.Left : side === "right" ? Position.Right : side === "top" ? Position.Top : Position.Bottom;

function edgePoint(node: ReturnType<typeof useInternalNode>, side: EdgeSide, fallbackX: number, fallbackY: number) {
  if (!node) return { x: fallbackX, y: fallbackY };
  const width = node.measured.width ?? 218;
  const height = node.measured.height ?? 150;
  const origin = node.internals.positionAbsolute;
  if (side === "left") return { x: origin.x, y: origin.y + height / 2 };
  if (side === "right") return { x: origin.x + width, y: origin.y + height / 2 };
  if (side === "top") return { x: origin.x + width / 2, y: origin.y };
  return { x: origin.x + width / 2, y: origin.y + height };
}

function edgeHandleId(portName: string, side: EdgeSide) {
  return `${portName}__edge_${side}`;
}

/**
 * Slots a port among ALL of a node's ports (not just same-direction ones) so
 * an input and an output never land on the same offset along a side. Two
 * ports at the same offset would stack their four side handles exactly on
 * top of each other, and the later-rendered (output) handle always wins hit
 * testing, making the other port's handles ungrabbable on that side.
 */
function portOffset(node: Node, port: Node["ports"][number]) {
  const index = node.ports.indexOf(port);
  return `${((index + 1) / (node.ports.length + 1)) * 100}%`;
}

function logicalPortHandle(handle: string | null | undefined) {
  if (!handle) return { port: handle ?? null, side: undefined as EdgeSide | undefined };
  const separator = handle.lastIndexOf("__edge_");
  const side = handle.slice(separator + 7) as EdgeSide;
  return separator > 0 && EDGE_SIDES.includes(side)
    ? { port: handle.slice(0, separator), side }
    : { port: handle, side: undefined };
}

function logConnectionDebug(event: string, details: Record<string, unknown>) {
  console.info(`[AudioRouter connection] ${event}`, { timestamp: new Date().toISOString(), ...details });
}

/** Returns only real graph edges from a canvas deletion event. */
export function deletedConnectionIds(edges: Pick<FlowEdge, "id">[]): string[] {
  return edges.map((edge) => edge.id).filter((id) => id.length > 0);
}

/** Returns only non-empty node identities from a canvas deletion event. */
export function deletedNodeIds(nodes: Pick<FlowNode, "id">[]): string[] {
  return nodes.map((node) => node.id).filter((id) => id.length > 0);
}

function freeCardPosition(origin: { x: number; y: number }, width: number, height: number, cards: CanvasRect[]) {
  const gap = 32;
  const xs = new Set([origin.x]);
  const ys = new Set([origin.y]);
  for (const card of cards) {
    xs.add(card.x - width - gap).add(card.x + card.width + gap);
    ys.add(card.y - height - gap).add(card.y + card.height + gap);
  }
  let best = origin;
  let distance = Infinity;
  for (const x of xs) {
    for (const y of ys) {
      const d = (x - origin.x) ** 2 + (y - origin.y) ** 2;
      if (d >= distance) continue;
      if (
        cards.some(
          (c) => x < c.x + c.width + gap && x + width + gap > c.x && y < c.y + c.height + gap && y + height + gap > c.y,
        )
      )
        continue;
      best = { x, y };
      distance = d;
      if (d === 0) return best;
    }
  }
  return best;
}

function positionFor(index: number) {
  const columns = 4;
  return {
    // Multiples of the 24 px snap grid, clear of the widest and tallest card at 14 px text.
    x: (index % columns) * 336,
    y: Math.floor(index / columns) * 264,
  };
}

// Resolve the bundled, plain interpolation templates once per language. Only
// substitute live readings afterwards. Never cache user IDs or meter values.
function buildLiveLabels() {
  const first = "\ue000";
  const second = "\ue001";
  function one(template: string) {
    return (value: string) => template.replaceAll(first, () => value);
  }
  function two(template: string) {
    return (a: string, b: string) => template.replace(/[\ue000\ue001]/g, (token) => (token === first ? a : b));
  }
  return {
    language: i18n.language,
    actions: (id: string, enabled?: boolean) => ({
      toggle: tx(enabled ? "g4Canvas.pauseConnection" : "g4Canvas.resumeConnection", { id }),
      toggleHint: tx(enabled ? "g4Canvas.pauseHint" : "g4Canvas.resumeHint"),
      remove: tx("g4Canvas.removeConnection", { id }),
      removeHint: tx("g4Canvas.removeHint"),
      insert: tx("g4Canvas.addProcessorTo", { id }),
      insertHint: tx("g4Canvas.addToolHint"),
    }),
    configured: tx("g4Canvas.signalConfigured"),
    edge: two(tx("g4Canvas.edgeLabel", { id: first, state: second })),
    active: one(tx("g4Canvas.signalActive", { level: first })),
    meter: two(tx("g4Canvas.meterAria", { peak: first, rms: second })),
    rms: one(tx("g4Canvas.meterRms", { value: first })),
    peak: one(tx("g4Canvas.meterPeak", { value: first })),
  };
}
let labels: ReturnType<typeof buildLiveLabels> | undefined;
function liveLabels() {
  if (!labels || labels.language !== i18n.language) labels = buildLiveLabels();
  return labels;
}

function AudioEdgeActions({
  id,
  source,
  target,
  sourceX,
  sourceY,
  targetX,
  targetY,
  data,
  style: edgeStyle,
  selected,
}: EdgeProps) {
  // Redrawn 20 times a second while audio plays: subscribe to the language
  // only, and translate the fixed strings once per language and connection.
  useLanguage();
  const tr = tx;
  const [menuOpen, setMenuOpen] = useState(false);
  const menuTriggerRef = useRef<HTMLButtonElement>(null);
  const edgeActionsRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const [menuPosition, setMenuPosition] = useState<{
    left: number;
    top: number;
    maxHeight: number;
    maxWidth: number;
  } | null>(null);
  useEffect(() => {
    if (!menuOpen) return;
    const dismiss = (event: Event) => {
      if (
        event.target instanceof globalThis.Node &&
        !edgeActionsRef.current?.contains(event.target) &&
        !menuRef.current?.contains(event.target)
      )
        setMenuOpen(false);
    };
    document.addEventListener("pointerdown", dismiss);
    return () => document.removeEventListener("pointerdown", dismiss);
  }, [menuOpen]);
  const closeOnFocusLeave = (event: ReactFocusEvent<HTMLDivElement>) => {
    const next = event.relatedTarget;
    if (next instanceof globalThis.Node && (edgeActionsRef.current?.contains(next) || menuRef.current?.contains(next)))
      return;
    setMenuOpen(false);
  };
  const [hovered, setHovered] = useState(false);
  const sourceNode = useInternalNode(source);
  const targetNode = useInternalNode(target);
  const rawData = data as
    | {
        edge: Session["edges"][number];
        session: Session;
        running: boolean;
        enabled?: boolean;
        sourceSide?: EdgeSide;
        targetSide?: EdgeSide;
        bend?: FlowBend;
        onSetSide?: (edgeId: string, endpoint: "source" | "target", side: EdgeSide) => void;
        onToggle?: SessionFlowCanvasProps["onToggleConnection"];
        onRemove?: SessionFlowCanvasProps["onRemoveConnection"];
        onInsert?: SessionFlowCanvasProps["onInsertProcessor"];
        onOpenPluginPicker?: SessionFlowCanvasProps["onOpenPluginPicker"];
        canEdit?: boolean;
      }
    | undefined;
  // The live signal comes from the canvas context, so meter ticks redraw only
  // the connection lights, not the canvas.
  const live = useContext(LiveCanvasContext);
  const session = rawData?.session;
  const edge = rawData?.edge;
  const route = useMemo(() => (session && edge ? edgeRoute(session, edge) : undefined), [session, edge]);
  const signal = rawData
    ? edgeSignalForConnection(rawData.edge, rawData.session, live.diagnostics, rawData.running, live.fresh, route)
    : null;
  const edgeData =
    rawData && signal
      ? {
          ...rawData,
          active: signal.active,
          levelDb: signal.levelDb,
          signalState: signal.state,
          signalLabel: signal.label,
        }
      : undefined;
  const style = signal?.active ? edgeStyle : { ...edgeStyle, strokeWidth: 2.5 };
  const sourceSide = edgeData?.sourceSide ?? "right";
  const targetSide = edgeData?.targetSide ?? "left";
  const sourcePoint = edgePoint(sourceNode, sourceSide, sourceX, sourceY);
  const targetPoint = edgePoint(targetNode, targetSide, targetX, targetY);
  const sourcePointX = sourcePoint.x;
  const sourcePointY = sourcePoint.y;
  const targetPointX = targetPoint.x;
  const targetPointY = targetPoint.y;
  const bend = rawData?.bend ?? "classic";
  const sourceWidth = sourceNode?.measured.width;
  const sourceHeight = sourceNode?.measured.height;
  const targetWidth = targetNode?.measured.width;
  const targetHeight = targetNode?.measured.height;
  // Geometry is rebuilt only when a card moves or the preference changes, never
  // on the 20 Hz meter ticks that redraw this edge's lights.
  const { path, labelX, labelY, endAngle } = useMemo(
    () =>
      flowEdgeGeometry({
        sourceX: sourcePointX,
        sourceY: sourcePointY,
        sourcePosition: sourceSide,
        targetX: targetPointX,
        targetY: targetPointY,
        targetPosition: targetSide,
        sourceWidth,
        sourceHeight,
        targetWidth,
        targetHeight,
        bend,
      }),
    [
      sourcePointX,
      sourcePointY,
      sourceSide,
      targetPointX,
      targetPointY,
      targetSide,
      bend,
      sourceWidth,
      sourceHeight,
      targetWidth,
      targetHeight,
    ],
  );
  const stateClass = `flow-edge-${edgeData?.signalState ?? "configured"}${edgeData?.active ? " flow-edge-active" : ""}`;
  const messages = liveLabels();
  const edgeLabel = messages.edge(id, edgeData?.signalLabel ?? messages.configured);
  const enabled = edgeData?.enabled;
  const actions = useMemo(() => messages.actions(id, enabled), [id, enabled, messages]);
  useLayoutEffect(() => {
    if (!menuOpen) {
      setMenuPosition(null);
      return;
    }
    let frame = 0;
    let previousKey = "";
    const update = () => {
      const trigger = menuTriggerRef.current;
      const menu = menuRef.current;
      if (!trigger || !menu) return;
      const canvas =
        trigger.closest<HTMLElement>(".session-flow-canvas") ??
        document.querySelector<HTMLElement>(".session-flow-canvas");
      const canvasBounds = canvas?.getBoundingClientRect();
      const triggerBounds = trigger.getBoundingClientRect();
      const key = [
        window.innerWidth,
        window.innerHeight,
        canvasBounds?.left,
        canvasBounds?.top,
        canvasBounds?.right,
        canvasBounds?.bottom,
        triggerBounds.left,
        triggerBounds.top,
        triggerBounds.width,
        triggerBounds.height,
        menu.scrollWidth,
        menu.offsetWidth,
        menu.scrollHeight,
        menu.offsetHeight,
      ].join("|");
      if (key === previousKey) return;
      previousKey = key;
      const margin = 8;
      const gap = 6;
      const area =
        canvasBounds && canvasBounds.width > 0 && canvasBounds.height > 0
          ? {
              left: Math.max(0, canvasBounds.left),
              top: Math.max(0, canvasBounds.top),
              right: Math.min(window.innerWidth, canvasBounds.right),
              bottom: Math.min(window.innerHeight, canvasBounds.bottom),
            }
          : { left: 0, top: 0, right: window.innerWidth, bottom: window.innerHeight };
      const maxWidth = Math.max(160, area.right - area.left - margin * 2);
      const naturalWidth = Math.min(menu.scrollWidth || menu.offsetWidth || 260, maxWidth);
      const naturalHeight = menu.scrollHeight || menu.offsetHeight || 240;
      const below = area.bottom - triggerBounds.bottom - gap - margin;
      const above = triggerBounds.top - area.top - gap - margin;
      const placeBelow = below >= Math.min(naturalHeight, 160) || below >= above;
      const available = Math.max(96, placeBelow ? below : above);
      const maxHeight = Math.min(naturalHeight, available, Math.max(0, area.bottom - area.top - margin * 2));
      const height = Math.min(naturalHeight, maxHeight);
      const left = Math.max(
        area.left + margin,
        Math.min(triggerBounds.left + triggerBounds.width / 2 - naturalWidth / 2, area.right - margin - naturalWidth),
      );
      const preferred = placeBelow ? triggerBounds.bottom + gap : triggerBounds.top - gap - height;
      const top = Math.max(area.top + margin, Math.min(preferred, area.bottom - margin - height));
      setMenuPosition({ left, top, maxHeight, maxWidth });
    };
    update();
    const track = () => {
      update();
      frame = globalThis.requestAnimationFrame(track);
    };
    frame = globalThis.requestAnimationFrame(track);
    window.addEventListener("resize", update);
    return () => {
      globalThis.cancelAnimationFrame(frame);
      window.removeEventListener("resize", update);
    };
  }, [menuOpen, labelX, labelY, sourceSide, targetSide]);
  useEffect(() => {
    if (!menuOpen || !menuPosition) return;
    const menu = menuRef.current;
    if (!menu || menu.contains(document.activeElement)) return;
    menu.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus({ preventScroll: true });
  }, [menuOpen, menuPosition]);
  // Keep the menu inside the themed app shell so its colours follow the theme,
  // while the fixed position escapes the canvas's clipping bounds.
  const portalTarget = menuOpen ? (menuTriggerRef.current?.closest(".app-shell") ?? document.body) : document.body;
  // Track under every connection; active ones add glow, level colour and
  // travelling comets around the interactive core path.
  return (
    <>
      <g
        className={`flow-line ${stateClass}`}
        onMouseEnter={() => setHovered(true)}
        onMouseLeave={() => setHovered(false)}
      >
        <path d={path} className="flow-track" />
        {edgeData?.active ? (
          <FlowActiveLayers
            id={id}
            path={path}
            source={sourcePoint}
            target={targetPoint}
            targetSide={targetSide}
            endAngle={endAngle}
            levelDb={edgeData.levelDb ?? null}
            core={(coreStyle) => <BaseEdge path={path} style={{ ...style, ...coreStyle }} className={stateClass} />}
          />
        ) : (
          <>
            <BaseEdge path={path} style={style} className={stateClass} />
            <FlowArrow
              at={targetPoint}
              side={targetSide}
              angle={endAngle}
              className={`flow-arrow is-${edgeData?.signalState ?? "configured"}`}
            />
          </>
        )}
      </g>
      <EdgeLabelRenderer>
        {edgeData?.active && <FlowComets path={path} levelDb={edgeData.levelDb ?? null} />}
        <span
          className="sr-only"
          role="img"
          aria-label={edgeLabel}
          style={{ position: "absolute", transform: `translate(-50%, -50%) translate(${labelX}px, ${labelY}px)` }}
        >
          {edgeLabel}
        </span>
        <div
          ref={edgeActionsRef}
          className={`edge-action-bar nodrag nopan${selected || hovered || menuOpen ? " is-emphasized" : ""}${
            edgeBarWouldCoverCards(sourcePoint, targetPoint) ? " is-tight" : ""
          }`}
          onMouseEnter={() => setHovered(true)}
          onMouseLeave={() => setHovered(false)}
          style={{ transform: `translate(-50%, calc(-100% - 9px)) translate(${labelX}px, ${labelY}px)` }}
          onPointerDown={(event) => event.stopPropagation()}
          onBlur={closeOnFocusLeave}
        >
          <button
            type="button"
            className="edge-action-icon"
            disabled={!edgeData?.canEdit}
            aria-label={actions.toggle}
            title={actions.toggleHint}
            onClick={() => edgeData?.onToggle?.(id, !edgeData.enabled)}
          >
            <Icon name={edgeData?.enabled ? "pause" : "play"} />
          </button>
          <button
            type="button"
            className="edge-action-icon edge-action-remove"
            disabled={!edgeData?.canEdit}
            aria-label={actions.remove}
            title={actions.removeHint}
            onClick={() => edgeData?.onRemove?.(id)}
          >
            <Icon name="x" />
          </button>
          <button
            type="button"
            className="edge-action-icon"
            disabled={!edgeData?.canEdit}
            aria-label={actions.insert}
            ref={menuTriggerRef}
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            title={actions.insertHint}
            onClick={() => setMenuOpen((open) => !open)}
          >
            <Icon name="plus" />
          </button>
        </div>
      </EdgeLabelRenderer>
      {menuOpen &&
        createPortal(
          <div
            ref={menuRef}
            className="edge-insert-menu nowheel nodrag nopan"
            role="menu"
            aria-label={tr("g4Canvas.configureConnection", { id })}
            style={
              menuPosition
                ? {
                    left: menuPosition.left,
                    top: menuPosition.top,
                    maxHeight: menuPosition.maxHeight,
                    maxWidth: menuPosition.maxWidth,
                  }
                : { left: 0, top: 0, maxHeight: "none", maxWidth: "none", visibility: "hidden" }
            }
            onBlur={closeOnFocusLeave}
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                event.preventDefault();
                event.stopPropagation();
                setMenuOpen(false);
                menuTriggerRef.current?.focus({ preventScroll: true });
                return;
              }
              const items = [
                ...event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'),
              ];
              const index = items.indexOf(document.activeElement as HTMLButtonElement);
              const next =
                event.key === "Home"
                  ? 0
                  : event.key === "End"
                    ? items.length - 1
                    : event.key === "ArrowDown"
                      ? (index + 1) % items.length
                      : event.key === "ArrowUp"
                        ? (index + items.length - 1) % items.length
                        : null;
              if (next === null) return;
              event.preventDefault();
              event.stopPropagation();
              items[next]?.focus();
            }}
          >
            <div className="edge-side-picker">
              <strong>{tr("g4Canvas.sourceSide")}</strong>
              {EDGE_SIDES.map((side) => (
                <button
                  key={`source-${side}`}
                  type="button"
                  className={sourceSide === side ? "is-selected" : ""}
                  role="menuitem"
                  tabIndex={-1}
                  aria-current={sourceSide === side ? true : undefined}
                  onClick={() => edgeData?.onSetSide?.(id, "source", side)}
                >
                  {sideLabel(side)}
                </button>
              ))}
            </div>
            <div className="edge-side-picker">
              <strong>{tr("g4Canvas.targetSide")}</strong>
              {EDGE_SIDES.map((side) => (
                <button
                  key={`target-${side}`}
                  type="button"
                  className={targetSide === side ? "is-selected" : ""}
                  role="menuitem"
                  tabIndex={-1}
                  aria-current={targetSide === side ? true : undefined}
                  onClick={() => edgeData?.onSetSide?.(id, "target", side)}
                >
                  {sideLabel(side)}
                </button>
              ))}
            </div>
            <div className="edge-processor-picker">
              <strong>{tr("g4Canvas.addProcessor")}</strong>
              {PROCESSOR_ACTIONS.map((processor) => (
                <button
                  key={processor.kind}
                  type="button"
                  role="menuitem"
                  tabIndex={-1}
                  onClick={() => {
                    edgeData?.onInsert?.(id, processor.kind);
                    setMenuOpen(false);
                  }}
                >
                  {processorLabel(processor.kind)}
                </button>
              ))}
              <button
                type="button"
                role="menuitem"
                tabIndex={-1}
                onClick={() => {
                  edgeData?.onOpenPluginPicker?.(id);
                  setMenuOpen(false);
                }}
              >
                {tr("g4Canvas.vstPluginMenu")}
              </button>
            </div>
          </div>,
          portalTarget,
        )}
    </>
  );
}

/** Dashed side-chain link from a Duck's trigger node to the Duck. It carries
 * no audio, only "this level controls that tool"; it animates while ducking. */
function DuckTriggerEdge({ id, source, target, sourceX, sourceY, targetX, targetY, data }: EdgeProps) {
  const sourceNode = useInternalNode(source);
  const targetNode = useInternalNode(target);
  // Leave the trigger through the side facing the Duck, so the link never
  // crosses either card: up into its underside, down into its top, or a dip
  // below both when they share a row.
  const sourceTop = edgePoint(sourceNode, "top", sourceX, sourceY),
    sourceBottom = edgePoint(sourceNode, "bottom", sourceX, sourceY);
  const targetTop = edgePoint(targetNode, "top", targetX, targetY),
    targetBottom = edgePoint(targetNode, "bottom", targetX, targetY);
  // `entry` is the Duck side the link enters, as FlowArrow expects.
  const [from, to, entry, path, labelY] =
    targetBottom.y + 24 < sourceTop.y
      ? [
          sourceTop,
          targetBottom,
          "bottom" as const,
          `M${sourceTop.x},${sourceTop.y} C${sourceTop.x},${(sourceTop.y + targetBottom.y) / 2} ${targetBottom.x},${(sourceTop.y + targetBottom.y) / 2} ${targetBottom.x},${targetBottom.y}`,
          (sourceTop.y + targetBottom.y) / 2 - 6,
        ]
      : targetTop.y > sourceBottom.y + 24
        ? [
            sourceBottom,
            targetTop,
            "top" as const,
            `M${sourceBottom.x},${sourceBottom.y} C${sourceBottom.x},${(sourceBottom.y + targetTop.y) / 2} ${targetTop.x},${(sourceBottom.y + targetTop.y) / 2} ${targetTop.x},${targetTop.y}`,
            (sourceBottom.y + targetTop.y) / 2 - 6,
          ]
        : (() => {
            const dip = Math.max(sourceBottom.y, targetBottom.y) + 56;
            return [
              sourceBottom,
              targetBottom,
              "bottom" as const,
              `M${sourceBottom.x},${sourceBottom.y} C${sourceBottom.x},${dip} ${targetBottom.x},${dip} ${targetBottom.x},${targetBottom.y}`,
              dip - 4,
            ] as const;
          })();
  const tr = useMessages();
  const trigger = data as { duck: Node; running: boolean } | undefined;
  const live = useContext(LiveCanvasContext);
  const ducking = Boolean(
    trigger?.running && (nodeTelemetryFor(trigger.duck, live.diagnostics)?.processor?.gateOpen.some(Boolean) ?? false),
  );
  return (
    <g
      className={`duck-trigger-edge${ducking ? " is-ducking" : ""}`}
      aria-label={tr("g4Canvas.triggerFor", { name: id.replace(/^trigger-/, "") })}
    >
      <path d={path} className="duck-trigger-path" />
      <FlowArrow at={to} side={entry} className="duck-trigger-arrow" />
      <text x={(from.x + to.x) / 2 + 8} y={labelY} textAnchor="start" className="duck-trigger-label">
        {tr(ducking ? "g4Canvas.ducking" : "g4Canvas.trigger")}
      </text>
    </g>
  );
}

const edgeTypes = { audioActions: AudioEdgeActions, duckTrigger: DuckTriggerEdge };

/** Connection line styles; each state class matches the canvas edge styling. */
export const SIGNAL_FLOW_LEGEND = [
  { state: "active" },
  { state: "configured" },
  { state: "silent" },
  { state: "disabled" },
  { state: "unavailable" },
  { state: "faulted" },
] as const satisfies ReadonlyArray<{ state: EdgeSignalState["state"] | "configured" }>;

function SignalFlowLegend() {
  const tr = useMessages();
  return (
    <details className="canvas-legend">
      <summary>{tr("canvasUi.legend")}</summary>
      <p className="muted canvas-handle-legend">
        <span className="canvas-handle-legend-dot canvas-handle-legend-dot-target" aria-hidden="true" />{" "}
        {tr("canvasUi.sendHandle")}
        <span className="canvas-handle-legend-dot canvas-handle-legend-dot-source" aria-hidden="true" />{" "}
        {tr("canvasUi.receiveHandle")}
      </p>
      <ul className="signal-flow-legend" aria-label={tr("canvasUi.connectionLegend")}>
        {SIGNAL_FLOW_LEGEND.map((item) => (
          <li
            key={item.state}
            className={`react-flow__edge flow-edge-${item.state}${item.state === "active" ? " flow-edge-active" : ""}`}
          >
            <svg width="40" height="12" viewBox="0 0 40 12" aria-hidden="true">
              {item.state === "active" ? (
                <>
                  <defs>
                    <linearGradient id="legend-flow" x1="0" x2="1">
                      <stop offset="0%" stopColor="var(--flow-cold)" />
                      <stop offset="55%" stopColor="var(--flow-warm)" />
                      <stop offset="100%" stopColor="var(--flow-hot)" />
                    </linearGradient>
                  </defs>
                  <path
                    className="react-flow__edge-path"
                    d="M2 6H30"
                    style={{ stroke: "url(#legend-flow)", strokeWidth: 4 }}
                  />
                  <ellipse cx="18" cy="6" rx="5" ry="1.4" className="legend-comet" />
                  <path
                    className="flow-arrow is-active"
                    style={{ fill: "var(--flow-hot)" }}
                    d="M-9,-5 L0,0 L-9,5 L-6.5,0 Z"
                    transform="translate(39 6)"
                  />
                </>
              ) : (
                <>
                  <path className="react-flow__edge-path" d="M2 6H30" />
                  <path
                    className={`flow-arrow is-${item.state}`}
                    d="M-9,-5 L0,0 L-9,5 L-6.5,0 Z"
                    transform="translate(39 6)"
                  />
                </>
              )}
            </svg>
            {tr(`canvasUi.${item.state}`)}
          </li>
        ))}
      </ul>
    </details>
  );
}

export function libraryDropPosition(
  clientX: number,
  clientY: number,
  bounds: Pick<DOMRect, "left" | "top">,
): { x: number; y: number } {
  const safeX = Number.isFinite(clientX) ? clientX : bounds.left;
  const safeY = Number.isFinite(clientY) ? clientY : bounds.top;
  return { x: Math.max(0, safeX - bounds.left - 20), y: Math.max(0, safeY - bounds.top - 20) };
}

function isLibraryNodeKind(value: string): value is LibraryNodeKind {
  return libraryEntries.some((entry) => entry.kind === value);
}

function isVirtualBusKind(value: string): value is "virtualRenderSource" | "virtualCaptureSink" {
  return value === "virtualRenderSource" || value === "virtualCaptureSink";
}

function clamp(value: number, minimum: number, maximum: number) {
  return Math.min(maximum, Math.max(minimum, value));
}

function dbPercent(value: number) {
  return clamp(((value + 60) / 60) * 100, 0, 100);
}

function formatDb(value: number) {
  return value <= -59.9 ? "−∞" : `${value.toFixed(1)} dB`;
}

function nodeTelemetryFor(node: Node | undefined, diagnostics: DiagnosticsSnapshot | null | undefined) {
  return node ? (diagnostics?.nodeTelemetry.find((item) => item.nodeId === node.id) ?? null) : null;
}

/**
 * "Heard by Discord, OBS" on a device node (D1). The line is always there on
 * device nodes, one line high and truncated, so a change never resizes the
 * card (UI-17); the tooltip names each app's role.
 */
function DeviceUsersLine({
  users: state,
  unbound,
}: {
  users: NodeDeviceUsers | null | "unavailable";
  unbound: boolean;
}) {
  // null: the first check has not answered yet.
  const tr = useMessages();
  const users = typeof state === "object" ? state : null;
  // The header already says "no device". Keep this slot's height without repeating it.
  const text = unbound
    ? ""
    : state === "unavailable"
      ? tr("g4Canvas.usersNotChecked")
      : (users?.summary ?? tr("g4Canvas.usersChecking"));
  const detail = [
    ...(users?.uses.map((use) => `${use.label} ${use.detail}`) ?? []),
    ...(users?.warning ? [tr("g4Canvas.usersCheck", { warning: users.warning })] : []),
  ].join("\n");
  return (
    <small
      className={`node-used-by${users?.warning ? " is-warning" : ""}${users?.uses.length ? "" : " is-empty"}`}
      title={unbound ? undefined : detail || undefined}
      aria-label={
        unbound
          ? undefined
          : users?.warning
            ? `${text}. ${tr("g4Canvas.usersCheck", { warning: users.warning })}`
            : text
      }
    >
      {!unbound && users?.warning ? "! " : ""}
      {text}
    </small>
  );
}

function MiniMeter({ telemetry }: { telemetry: ReturnType<typeof nodeTelemetryFor> }) {
  useLanguage();
  const messages = liveLabels();
  const peak = telemetry?.meter?.currentPeakDb ?? telemetry?.meter?.peakDb ?? -60;
  const rms = telemetry?.meter?.rmsDb ?? -60;
  const active = peak > -60;
  const peakText = formatDb(peak);
  const rmsText = formatDb(rms);
  // The peak bar holds, then falls, so a spoken peak stays readable.
  const hold = useRef<PeakHold | null>(null);
  hold.current = nextPeakHold(hold.current, peak, performance.now());
  return (
    <div className={`node-meter ${active ? "is-active" : "is-silent"}`} aria-label={messages.meter(peakText, rmsText)}>
      <div className="node-meter-track">
        <span className="node-meter-rms" style={{ transform: `scaleY(${dbPercent(rms) / 100})` }} />
        <span className="node-meter-peak" style={{ transform: `scaleY(${dbPercent(hold.current.db) / 100})` }} />
      </div>
      <div className="node-meter-readout">
        <span>{messages.rms(rmsText)}</span>
        <span>{messages.peak(peakText)}</span>
      </div>
    </div>
  );
}

type EqBand = { index: number; enabled: boolean; frequencyHz: number; gainDb: number; q: number; type: string };

function eqBandsFor(node: Node): EqBand[] {
  if (node.kind === "graphicEq") {
    const frequencies = [31.5, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16_000];
    return frequencies.map((frequencyHz, index) => ({
      index,
      enabled: true,
      frequencyHz,
      gainDb: Number(node.parameters[`band${index}Db`] ?? 0),
      q: 1,
      type: "graphic",
    }));
  }
  return Array.from({ length: 16 }, (_, index) => {
    const prefix = `band${index}`;
    return {
      index,
      enabled:
        node.parameters[`${prefix}Enabled`] === true ||
        (index === 0 && node.parameters[`${prefix}Enabled`] === undefined && node.parameters.frequencyHz !== undefined),
      frequencyHz: Number(node.parameters[`${prefix}FrequencyHz`] ?? 1000),
      gainDb: Number(node.parameters[`${prefix}GainDb`] ?? 0),
      q: Number(node.parameters[`${prefix}Q`] ?? 1),
      type: String(node.parameters[`${prefix}Type`] ?? "peaking"),
    };
  }).filter((band) => band.enabled);
}

function eqX(frequencyHz: number) {
  return 8 + (Math.log10(clamp(frequencyHz, 20, 20_000) / 20) / 3) * 184;
}

function eqY(gainDb: number) {
  return 44 - clamp(gainDb, -12, 12) * 2.45;
}

export function eqBandCoordinates(frequencyHz: number, gainDb: number) {
  return { x: eqX(frequencyHz), y: eqY(gainDb) };
}

export function telemetrySignalActive(telemetry: ReturnType<typeof nodeTelemetryFor>) {
  return Number.isFinite(telemetry?.meter?.peakDb) && (telemetry?.meter?.peakDb ?? -120) > -60;
}

/** A Test Signal can play only when its enabled path reaches an enabled
 * physical output. This is UI guidance; the backend remains authoritative. */
export function testSignalHasPhysicalOutputPath(session: Session, nodeId: string): boolean {
  const nodes = new Map(session.nodes.map((node) => [node.id, node]));
  const source = nodes.get(nodeId);
  if (!source || source.kind !== "testSignal" || !source.enabled || source.bypass) return false;

  const pending = [nodeId];
  const visited = new Set(pending);
  while (pending.length > 0) {
    const currentId = pending.shift()!;
    for (const edge of session.edges) {
      if (!edge.enabled || edge.sourceNode !== currentId) continue;
      const target = nodes.get(edge.destinationNode);
      if (!target || !target.enabled) continue;
      if (target.kind === "physicalOutput") {
        if (!target.bypass) return true;
        continue;
      }
      if (target.ports.some((port) => port.direction === "output") && !visited.has(target.id)) {
        visited.add(target.id);
        pending.push(target.id);
      }
    }
  }
  return false;
}

const SIGNAL_STATE_KEYS = {
  active: "g4Canvas.signalActive",
  silent: "g4Canvas.signalSilent",
  unmetered: "g4Canvas.signalUnmetered",
  stopped: "g4Canvas.signalStopped",
  muted: "g4Canvas.signalMuted",
  disabled: "g4Canvas.signalDisabled",
  stale: "g4Canvas.signalStale",
  unavailable: "g4Canvas.signalUnavailable",
  faulted: "g4Canvas.signalFaulted",
} as const satisfies Record<
  "active" | "silent" | "unmetered" | "stopped" | "muted" | "disabled" | "stale" | "unavailable" | "faulted",
  MessageKey
>;

type EdgeSignalState = {
  active: boolean;
  levelDb: number | null;
  state: "active" | "silent" | "unmetered" | "stopped" | "muted" | "disabled" | "stale" | "unavailable" | "faulted";
  label: string;
};

function edgeMeterDb(
  edge: Session["edges"][number],
  session: Session,
  diagnostics: DiagnosticsSnapshot,
  route: ReturnType<typeof edgeRoute>,
): number | null {
  const directSource = nodeTelemetryFor(route.source, diagnostics)?.meter;
  if (directSource && Number.isFinite(directSource.rmsDb)) return directSource.rmsDb;
  const directTarget = nodeTelemetryFor(route.target, diagnostics)?.meter;
  if (directTarget && Number.isFinite(directTarget.rmsDb)) return directTarget.rmsDb;

  // Source and processor nodes are not all direct meter stages today. For an
  // unambiguous single-output chain, use its next actual backend meter as an
  // end-to-end witness. Stop at fan-out/mixers: attribution across a merge is
  // not truthful without a meter on that boundary.
  let currentId = edge.destinationNode;
  const nodeById = new Map(session.nodes.map((node) => [node.id, node]));
  const visited = new Set<string>([edge.sourceNode, currentId]);
  for (let hop = 0; hop < session.nodes.length; hop += 1) {
    const current = nodeById.get(currentId);
    if (!current || current.kind === "mixer") return null;
    const outgoing = session.edges.filter((candidate) => candidate.enabled && candidate.sourceNode === currentId);
    if (outgoing.length !== 1) return null;
    const next = outgoing[0].destinationNode;
    if (visited.has(next)) return null;
    visited.add(next);
    const meter = nodeTelemetryFor(nodeById.get(next), diagnostics)?.meter;
    if (meter && Number.isFinite(meter.rmsDb)) return meter.rmsDb;
    currentId = next;
  }
  return null;
}

/** Privacy mute silences capture contributions, not graph-generated tones or
 * file playback. A mixed branch may still carry an audible synthetic source. */
function hasOnlyCaptureSources(session: Session, nodeId: string): boolean {
  const pending = [nodeId],
    visited = new Set<string>();
  let foundCapture = false;
  while (pending.length) {
    const id = pending.pop()!;
    if (visited.has(id)) continue;
    visited.add(id);
    const node = session.nodes.find((item) => item.id === id);
    if (!node?.enabled) continue;
    if (rendersOwnAudio(node.kind)) return false;
    if (PRIVACY_MUTED_KINDS.includes(node.kind)) foundCapture = true;
    for (const edge of session.edges) if (edge.enabled && edge.destinationNode === id) pending.push(edge.sourceNode);
  }
  return foundCapture;
}

function applicationCaptureForPath(session: Session, nodeId: string): string | null {
  if (!session.nodes.some((node) => node.kind === "applicationCapture")) return null;
  const byId = new Map(session.nodes.map((node) => [node.id, node]));
  const pending = [nodeId];
  const visited = new Set<string>();
  while (pending.length > 0) {
    const id = pending.pop()!;
    if (visited.has(id)) continue;
    visited.add(id);
    const node = byId.get(id);
    if (node?.kind === "applicationCapture") return id;
    for (const edge of session.edges) if (edge.enabled && edge.destinationNode === id) pending.push(edge.sourceNode);
  }
  return null;
}

// Immutable topology is shared across telemetry ticks. Only cache identities;
// plugin failures, privacy state, capture state and readings remain live.
function edgeRoute(session: Session, edge: Session["edges"][number]) {
  const source = session.nodes.find((node) => node.id === edge.sourceNode);
  const target = session.nodes.find((node) => node.id === edge.destinationNode);
  return {
    source,
    target,
    pathNodes: [source, target].filter((node): node is Node => Boolean(node)),
    capture: applicationCaptureForPath(session, edge.destinationNode),
    captureOnly: hasOnlyCaptureSources(session, edge.sourceNode),
  };
}

export function edgeSignalForConnection(
  edge: Session["edges"][number],
  session: Session,
  diagnostics: DiagnosticsSnapshot | null | undefined,
  running: boolean,
  fresh: boolean,
  route = edgeRoute(session, edge),
): EdgeSignalState {
  const { pathNodes, capture, captureOnly } = route;
  const faulted = pathNodes.some((node) => {
    const worker = nodeTelemetryFor(node, diagnostics)?.plugin;
    return worker?.state === "failed" || worker?.state === "quarantined";
  });
  const result = (state: EdgeSignalState["state"], levelDb: number | null = null): EdgeSignalState => ({
    active: state === "active",
    levelDb,
    state,
    label:
      state === "active" && levelDb !== null ? liveLabels().active(levelDb.toFixed(1)) : tx(SIGNAL_STATE_KEYS[state]),
  });
  if (!edge.enabled || pathNodes.some((node) => !node.enabled)) return result("disabled");
  if (faulted) return result("faulted");
  if ((diagnostics?.privacyMute.muted && captureOnly) || pathNodes.some((node) => node.parameters.muted === true))
    return result("muted");
  if (!running) return result("stopped");
  if (diagnostics && capture !== null) {
    const state = diagnostics.applicationCaptureStates.find((item) => item.nodeId === capture)?.state;
    if (state !== "connected") return result(state === "configured-stopped" ? "stopped" : "unavailable");
  }
  if (!diagnostics || diagnostics.audio.state !== "available") return result("unavailable");
  if (!fresh) return result("stale");
  const levelDb = edgeMeterDb(edge, session, diagnostics, route);
  if (levelDb === null) return result("unmetered");
  return levelDb > -60 ? result("active", levelDb) : result("silent", levelDb);
}

function MiniEq({
  node,
  onSetNodeParameter,
}: {
  node: Node;
  onSetNodeParameter?: SessionFlowCanvasProps["onSetNodeParameter"];
}) {
  const tr = useMessages();
  const bands = eqBandsFor(node);
  const [dragBandIndex, setDragBandIndex] = useState<number | null>(null);
  const updateBand = (band: EqBand, event: PointerEvent<SVGSVGElement>) => {
    if (!onSetNodeParameter) return;
    const bounds = event.currentTarget.getBoundingClientRect();
    const x = clamp(event.clientX - bounds.left - 8, 0, 184);
    const y = clamp(event.clientY - bounds.top, 0, 88);
    const gainDb = clamp((44 - y) / 2.45, -12, 12);
    if (node.kind === "graphicEq") {
      onSetNodeParameter(node.id, `band${band.index}Db`, Number(gainDb.toFixed(1)));
      return;
    }
    const frequencyHz = 20 * 10 ** ((x / 184) * 3);
    onSetNodeParameter(node.id, `band${band.index}FrequencyHz`, Math.round(frequencyHz));
    onSetNodeParameter(node.id, `band${band.index}GainDb`, Number(gainDb.toFixed(1)));
  };
  return (
    <div
      className={`node-eq nodrag nopan ${node.kind === "graphicEq" ? "node-eq-graphic" : "node-eq-parametric"}`}
      aria-label={tr(node.kind === "graphicEq" ? "g4Canvas.eqPreviewGraphic" : "g4Canvas.eqPreviewParametric")}
    >
      <svg
        className="nodrag nopan"
        viewBox="0 0 200 88"
        role="group"
        aria-label={tr("g4Canvas.eqCurve")}
        onPointerMove={(event) => {
          if (dragBandIndex !== null && bands[dragBandIndex]) updateBand(bands[dragBandIndex], event);
        }}
        onPointerUp={(event) => {
          setDragBandIndex(null);
          if (event.currentTarget.hasPointerCapture(event.pointerId))
            event.currentTarget.releasePointerCapture(event.pointerId);
        }}
        onPointerCancel={(event) => {
          setDragBandIndex(null);
          if (event.currentTarget.hasPointerCapture(event.pointerId))
            event.currentTarget.releasePointerCapture(event.pointerId);
        }}
      >
        <path className="eq-grid" d="M8 14H192M8 44H192M8 74H192M8 8V80M69 8V80M130 8V80M192 8V80" />
        <path
          className="eq-curve"
          d={
            bands.length
              ? `M8 44 ${bands.map((band) => `L ${eqX(band.frequencyHz).toFixed(1)} ${eqY(band.gainDb).toFixed(1)}`).join(" ")} L192 44`
              : "M8 44H192"
          }
        />
        {bands.map((band) => (
          <circle
            key={band.index}
            className="eq-band nodrag nopan"
            cx={eqX(band.frequencyHz)}
            cy={eqY(band.gainDb)}
            r="4"
            tabIndex={0}
            role="slider"
            aria-valuemin={-12}
            aria-valuemax={12}
            aria-valuenow={band.gainDb}
            aria-label={tr("g4Canvas.eqBand", { n: band.index + 1, frequency: band.frequencyHz, gain: band.gainDb })}
            onKeyDown={(event) => {
              if (!onSetNodeParameter) return;
              const gainStep = event.key === "ArrowUp" ? 0.5 : event.key === "ArrowDown" ? -0.5 : 0;
              const frequencyStep = event.key === "ArrowRight" ? 1.08 : event.key === "ArrowLeft" ? 1 / 1.08 : 1;
              if (gainStep !== 0 || frequencyStep !== 1) {
                event.preventDefault();
                if (gainStep !== 0)
                  onSetNodeParameter(
                    node.id,
                    `band${band.index}GainDb`,
                    Number(clamp(band.gainDb + gainStep, -12, 12).toFixed(1)),
                  );
                if (frequencyStep !== 1)
                  onSetNodeParameter(
                    node.id,
                    `band${band.index}FrequencyHz`,
                    Math.round(clamp(band.frequencyHz * frequencyStep, 20, 20_000)),
                  );
              }
            }}
            onPointerDown={(event) => {
              if (event.button !== 0) return;
              event.preventDefault();
              event.stopPropagation();
              setDragBandIndex(bands.findIndex((candidate) => candidate.index === band.index));
              event.currentTarget.ownerSVGElement?.setPointerCapture(event.pointerId);
            }}
          />
        ))}
      </svg>
      <div className="node-eq-scale">
        <span>20 Hz</span>
        <span>1 kHz</span>
        <span>20 kHz</span>
      </div>
    </div>
  );
}

function trySetPointerCapture(element: Element, pointerId: number) {
  try {
    (element as Element & { setPointerCapture?: (id: number) => void }).setPointerCapture?.(pointerId);
  } catch {
    /* unsupported in this environment */
  }
}

function tryReleasePointerCapture(element: Element, pointerId: number) {
  try {
    const withCapture = element as Element & {
      hasPointerCapture?: (id: number) => boolean;
      releasePointerCapture?: (id: number) => void;
    };
    if (withCapture.hasPointerCapture?.(pointerId)) withCapture.releasePointerCapture?.(pointerId);
  } catch {
    /* unsupported in this environment */
  }
}

/** Compact horizontal slider used inline on a canvas node for a single numeric
 * parameter (gain, delay time, pitch shift). Read-only when onChange is absent. */
function MiniFader({
  label,
  value,
  min,
  max,
  step,
  formatValue,
  onChange,
  ariaLabel,
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  formatValue: (value: number) => string;
  onChange?: (value: number) => void;
  ariaLabel: string;
}) {
  const fill = sliderFill(value, min, max);
  const at = clamp((value - min) / (max - min), 0, 1);
  const setFromClientX = (clientX: number, bounds: DOMRect) => {
    if (!onChange) return;
    const ratio = clamp((clientX - bounds.left) / bounds.width, 0, 1);
    const raw = min + ratio * (max - min);
    onChange(clamp(Math.round(raw / step) * step, min, max));
  };
  return (
    <div className="node-fader nodrag nopan">
      <div
        className="node-fader-track"
        role="slider"
        tabIndex={onChange ? 0 : -1}
        aria-label={ariaLabel}
        aria-valuemin={min}
        aria-valuemax={max}
        aria-valuenow={value}
        aria-valuetext={formatValue(value)}
        onPointerDown={(event) => {
          if (!onChange || event.button !== 0) return;
          event.preventDefault();
          event.stopPropagation();
          setFromClientX(event.clientX, event.currentTarget.getBoundingClientRect());
          trySetPointerCapture(event.currentTarget, event.pointerId);
        }}
        onPointerMove={(event) => {
          if (!onChange || event.buttons !== 1) return;
          setFromClientX(event.clientX, event.currentTarget.getBoundingClientRect());
        }}
        onPointerUp={(event) => tryReleasePointerCapture(event.currentTarget, event.pointerId)}
        onKeyDown={(event) => {
          if (!onChange) return;
          if (event.key === "ArrowRight" || event.key === "ArrowUp") {
            event.preventDefault();
            onChange(clamp(value + step, min, max));
          } else if (event.key === "ArrowLeft" || event.key === "ArrowDown") {
            event.preventDefault();
            onChange(clamp(value - step, min, max));
          } else if (event.key === "Home") {
            event.preventDefault();
            onChange(min);
          } else if (event.key === "End") {
            event.preventDefault();
            onChange(max);
          }
        }}
      >
        <div
          className="node-fader-fill"
          style={{ left: `${fill.from * 100}%`, width: `${(fill.to - fill.from) * 100}%` }}
        />
        <div className="node-fader-thumb" style={{ left: `${at * 100}%` }} />
      </div>
      <div className="node-fader-readout">
        <span>{label}</span>
        <strong>{formatValue(value)}</strong>
      </div>
    </div>
  );
}

/** Gain-reduction meter for dynamics processors (compressor/limiter), driven
 * by the backend's per-channel gainReductionDb telemetry when available. */
function GainReductionMeter({ telemetry, detail }: { telemetry: ReturnType<typeof nodeTelemetryFor>; detail: string }) {
  const tr = useMessages();
  const values = telemetry?.processor?.gainReductionDb ?? null;
  const grDb = values && values.length > 0 ? Math.max(...values) : null;
  const percent = grDb === null ? 0 : clamp((grDb / 24) * 100, 0, 100);
  return (
    <div
      className="node-gr-meter"
      aria-label={grDb === null ? tr("g4Canvas.grNone") : tr("g4Canvas.grValue", { value: grDb.toFixed(1) })}
    >
      <div className="node-gr-track">
        <span className="node-gr-fill" style={{ height: `${percent}%` }} />
      </div>
      <div className="node-gr-readout">
        <span>{tr("g4Canvas.grShort")}</span>
        <strong>{grDb === null ? "—" : `${grDb.toFixed(1)} dB`}</strong>
      </div>
      <small className="node-gr-detail">{detail}</small>
    </div>
  );
}

/** Open/closed indicator for a gate node, driven by the backend's per-channel
 * gateOpen telemetry when available. */
function DuckVisual({
  node,
  telemetry,
  triggerName,
  onSetNodeParameter,
}: {
  node: Node;
  telemetry: ReturnType<typeof nodeTelemetryFor>;
  triggerName: string | null;
  onSetNodeParameter?: SessionFlowCanvasProps["onSetNodeParameter"];
}) {
  const tr = useMessages();
  const amount = Number(node.parameters.amountDb ?? 6);
  const ducking = telemetry?.processor?.gateOpen.some(Boolean) ?? false;
  const reduction = Math.max(0, ...(telemetry?.processor?.gainReductionDb ?? [0]));
  const roundMode = node.parameters.trigger === "siegeRound";
  const status = ducking
    ? tr("g4Canvas.duckStatusActive", { value: reduction.toFixed(1) })
    : roundMode
      ? tr("g4Canvas.duckRound")
      : !triggerName
        ? tr("g4Canvas.duckChoose")
        : tr("g4Canvas.duckListening", { name: triggerName });
  const title = roundMode
    ? tr("g4Canvas.duckTitleRound")
    : triggerName
      ? tr("g4Canvas.duckTitleTrigger", { name: triggerName })
      : undefined;
  return (
    <div className="node-fader-stack nodrag nopan">
      <span className={`node-duck-status${ducking ? " is-ducking" : ""}`} role="status" title={title}>
        {/* The duck surfaces while it is turning this audio down. */}
        {ducking ? (
          <DuckGlyph className="node-duck-badge" size="1.15rem" />
        ) : (
          <span className="node-duck-dot" aria-hidden="true" />
        )}
        {status}
      </span>
      <div className="node-duck-reduction" aria-hidden="true">
        <span style={{ transform: `scaleX(${amount > 0 ? clamp(reduction / amount, 0, 1) : 0})` }} />
      </div>
      <MiniFader
        label={tr("g4Canvas.amount")}
        value={amount}
        min={0}
        max={40}
        step={1}
        formatValue={(value) => `−${Math.round(value)} dB`}
        onChange={
          onSetNodeParameter ? (value) => onSetNodeParameter(node.id, "amountDb", Math.round(value)) : undefined
        }
        ariaLabel={tr("g4Canvas.duckAmountAria", { name: node.name })}
      />
    </div>
  );
}

/** Names of the nodes feeding an Input Switch's A and B inputs. */
export function inputSwitchSourceNames(session: Session, switchId: string): { a: string | null; b: string | null } {
  const name = (port: "a" | "b") => {
    const edge = session.edges.find(
      (item) => item.enabled && item.destinationNode === switchId && item.destinationPort === port,
    );
    return edge ? (session.nodes.find((node) => node.id === edge.sourceNode)?.name ?? null) : null;
  };
  return { a: name("a"), b: name("b") };
}

export function outputSwitchDestinationNames(
  session: Session,
  switchId: string,
): { a: string | null; b: string | null } {
  const name = (port: "a" | "b") => {
    const edge = session.edges.find((item) => item.enabled && item.sourceNode === switchId && item.sourcePort === port);
    return edge ? (session.nodes.find((node) => node.id === edge.destinationNode)?.name ?? null) : null;
  };
  return { a: name("a"), b: name("b") };
}

function GateVisual({
  telemetry,
  thresholdDb,
}: {
  telemetry: ReturnType<typeof nodeTelemetryFor>;
  thresholdDb: number;
}) {
  const tr = useMessages();
  const states = telemetry?.processor?.gateOpen ?? null;
  const open = states && states.length > 0 ? states.some(Boolean) : null;
  return (
    <div
      className={`node-gate ${open === true ? "is-open" : open === false ? "is-closed" : "is-unknown"}`}
      aria-label={
        open === null ? tr("g4Canvas.gateNA") : open ? tr("g4Canvas.gateOpenAria") : tr("g4Canvas.gateClosedAria")
      }
    >
      <span className="node-gate-dot" />
      <strong>{open === null ? tr("g4Canvas.gate") : open ? tr("g4Canvas.open") : tr("g4Canvas.closed")}</strong>
      <small>{tr("g4Canvas.gateThreshold", { value: thresholdDb })}</small>
    </div>
  );
}

/** One-tap mute toggle so the most common live action on a Mute node does not
 * require opening the inspector. */
function MuteToggle({
  node,
  onSetNodeParameter,
}: {
  node: Node;
  onSetNodeParameter?: SessionFlowCanvasProps["onSetNodeParameter"];
}) {
  const tr = useMessages();
  const muted = Boolean(node.parameters.muted);
  return (
    <button
      type="button"
      className={`node-mute-toggle nodrag nopan ${muted ? "is-muted" : "is-live"}`}
      disabled={!onSetNodeParameter}
      aria-pressed={muted}
      aria-label={tr(muted ? "g4Canvas.muteAriaMuted" : "g4Canvas.muteAriaLive", { name: node.name })}
      onClick={(event) => {
        event.stopPropagation();
        onSetNodeParameter?.(node.id, "muted", !muted);
      }}
    >
      <span className="node-mute-dot" />
      {tr(muted ? "g4Canvas.muted" : "g4Canvas.live")}
    </button>
  );
}

/** Merge glyph for a Mixer node plus a live count of connected inputs, since a
 * static "sums connected inputs" label never actually reflected the graph. */
function MixerVisual({
  mixer,
  inputs,
  telemetry,
  onSetNodeParameter,
}: {
  mixer: Node;
  inputs: ReturnType<typeof mixerInputs>;
  telemetry: ReturnType<typeof nodeTelemetryFor>;
  onSetNodeParameter?: SessionFlowCanvasProps["onSetNodeParameter"];
}) {
  const tr = useMessages();
  const inputCount = inputs.length;
  return (
    <div className="node-mixer-wrap">
      <div
        className="node-mixer"
        aria-label={inputCount === 0 ? tr("g4Canvas.mixerNone") : tr("g4Canvas.mixerSums", { count: inputCount })}
      >
        <span className="node-mixer-icon" aria-hidden="true">
          <Icon name={NODE_KIND_ICONS.mixer} />
        </span>
        <span>{inputCount === 0 ? tr("g4Canvas.noInputs") : tr("g4Canvas.summing", { count: inputCount })}</span>
      </div>
      {inputs.length > 0 && (
        <div className="node-mixer-inputs nodrag nopan">
          {inputs.map((input) => (
            <MiniFader
              key={input.edgeId}
              label={input.upstream.name}
              value={input.percent}
              min={0}
              max={100}
              step={1}
              formatValue={(value) =>
                input.enabled ? `${Math.round(value)} %` : tr("g4Canvas.mixerInputOff", { value: Math.round(value) })
              }
              onChange={
                onSetNodeParameter
                  ? (value) => onSetNodeParameter(mixer.id, mixerInputVolumeKey(input.upstream.id), Math.round(value))
                  : undefined
              }
              ariaLabel={tr("g4Canvas.mixerInputAria", { mixer: mixer.name, input: input.upstream.name })}
            />
          ))}
        </div>
      )}
      {telemetry?.meter && <MiniMeter telemetry={telemetry} />}
    </div>
  );
}

/** Test Signal shows its configured tone alongside the ordinary output meter
 * so the source's shape is visible without opening the inspector. */
function TestSignalVisual({
  node,
  telemetry,
  routed,
  sessionRunning,
  playing,
  actionBusy,
  playbackReady,
  endpointPrepared,
  onStart,
  onStop,
}: {
  node: Node;
  telemetry: ReturnType<typeof nodeTelemetryFor>;
  routed: boolean;
  sessionRunning: boolean;
  playing: boolean;
  actionBusy: boolean;
  playbackReady: boolean;
  endpointPrepared: boolean;
  onStart?: () => void;
  onStop?: () => void;
}) {
  const frequencyHz = Number(node.parameters.frequencyHz ?? 440);
  const levelDb = Number(node.parameters.levelDb ?? -18);
  return (
    <div className="node-test-signal">
      <div className="node-test-signal-config">
        <span>{frequencyHz} Hz</span>
        <span>{levelDb.toFixed(1)} dB</span>
      </div>
      <MiniMeter telemetry={telemetry} />
      <TestSignalPlaybackControls
        durationMs={Number(node.parameters.durationMs ?? 1000)}
        routed={routed}
        sessionRunning={sessionRunning}
        playing={playing}
        actionBusy={actionBusy}
        playbackReady={playbackReady}
        endpointPrepared={endpointPrepared}
        nodeEnabled={node.enabled && !node.bypass}
        onStart={onStart}
        onStop={onStop}
      />
    </div>
  );
}

const RECORDER_STATE_KEYS = {
  idle: "g4Canvas.recStateIdle",
  armed: "g4Canvas.recStateArmed",
  recording: "g4Canvas.recStateRecording",
  paused: "g4Canvas.recStatePaused",
  stopping: "g4Canvas.recStateStopping",
  completed: "g4Canvas.recStateCompleted",
  failed: "g4Canvas.recStateFailed",
} as const satisfies Record<RecorderStatus["state"], MessageKey>;

/** A Recorder node's most important fact is whether it is actually recording
 * right now, which a generic pass-through meter never showed. */
function RecorderVisual({
  node,
  status,
  telemetry,
  sessionRunning,
  onToggleRecording,
  busy,
}: {
  node: Node;
  status: RecorderStatus | null | undefined;
  telemetry: ReturnType<typeof nodeTelemetryFor>;
  sessionRunning: boolean;
  onToggleRecording?: (nodeId: string, record: boolean) => void;
  busy: boolean;
}) {
  const tr = useMessages();
  const state = status?.state ?? null;
  return (
    <div className="node-recorder">
      {onToggleRecording && (
        <RecordButton
          node={node}
          status={status}
          running={sessionRunning}
          connected
          busy={busy}
          onToggle={onToggleRecording}
          compact
        />
      )}
      <div
        className={`node-recorder-state ${state ? `is-${state}` : "is-unknown"}`}
        aria-label={state ? tr("g4Canvas.recAria", { state: tr(RECORDER_STATE_KEYS[state]) }) : tr("g4Canvas.recNone")}
      >
        <span className="node-recorder-dot" />
        <strong>{state ? tr(RECORDER_STATE_KEYS[state]) : tr("g4Canvas.noSession")}</strong>
      </div>
      <MiniMeter telemetry={telemetry} />
    </div>
  );
}

/** Basename of a filesystem path, tolerant of both `/` and `\` separators. */
function basename(path: string) {
  const normalized = path.replace(/\\/g, "/");
  const parts = normalized.split("/");
  return parts[parts.length - 1] || path;
}

const ATTENTION_HEADER_KEYS = {
  "no device": "g4Canvas.hdrNoDevice",
  "no input": "g4Canvas.hdrNoInput",
  muted: "g4Canvas.hdrMuted",
} as const satisfies Record<NodeAttention, MessageKey>;

/** A captured application's identity is the whole point of this node; a
 * generic Ready chip gave no way to tell captures apart at a glance. */
/**
 * Header chip for a node. An application source is only "live" once the
 * backend reports it connected; otherwise the chip asks for attention instead
 * of a generic "ready" that contradicts the capture state below it.
 */
export function nodeHeaderState(
  node: Node,
  applicationCaptureState: DiagnosticsSnapshot["applicationCaptureStates"][number] | null,
  context: { unfed: boolean; privacyMuted: boolean } = { unfed: false, privacyMuted: false },
): { label: string; tone: "ready" | "bypassed" | "disabled" | "attention" } {
  if (node.bypass) return { label: tx("g4Canvas.hdrBypass"), tone: "bypassed" };
  if (!node.enabled) return { label: tx("g4Canvas.hdrOff"), tone: "disabled" };
  const found = nodeAttention(node, context);
  const attention = found ? tx(ATTENTION_HEADER_KEYS[found]) : null;
  if (node.kind !== "applicationCapture") {
    return attention ? { label: attention, tone: "attention" } : { label: tx("g4Canvas.hdrReady"), tone: "ready" };
  }
  switch (applicationCaptureState?.state) {
    case "connected":
      return attention ? { label: attention, tone: "attention" } : { label: tx("g4Canvas.hdrLive"), tone: "ready" };
    case "reconnecting":
      return { label: tx("g4Canvas.hdrReconnecting"), tone: "bypassed" };
    case "configured-stopped":
      return { label: tx("g4Canvas.hdrStopped"), tone: "disabled" };
    case "app-closed":
      return { label: tx("g4Canvas.hdrAppClosed"), tone: "attention" };
    case "ambiguous":
      return { label: tx("g4Canvas.hdrPickInstance"), tone: "attention" };
    case "output-unavailable":
      return { label: tx("g4Canvas.hdrNoOutput"), tone: "attention" };
    case "unsupported":
      return { label: tx("g4Canvas.hdrPickApp"), tone: "attention" };
    case "failed":
      return { label: tx("g4Canvas.hdrRetrying"), tone: "attention" };
    // Before Play nothing is prepared yet; that is normal, not a fault to fix in Properties
    // (first-time-user walk-through). A failed Play reports its own plain reason.
    default:
      return attention ? { label: attention, tone: "attention" } : { label: tx("g4Canvas.hdrWaiting"), tone: "ready" };
  }
}

const APP_STATE_KEYS = {
  connected: "g4Canvas.appStateConnected",
  "configured-stopped": "g4Canvas.appStateConfiguredStopped",
  "app-closed": "g4Canvas.appStateAppClosed",
  reconnecting: "g4Canvas.appStateReconnecting",
  ambiguous: "g4Canvas.appStateAmbiguous",
  "output-unavailable": "g4Canvas.appStateOutputUnavailable",
  unsupported: "g4Canvas.appStateUnsupported",
  failed: "g4Canvas.appStateFailed",
  "not-prepared": "g4Canvas.appStateNotPrepared",
} as const satisfies Record<string, MessageKey>;

function ApplicationCaptureVisual({
  node,
  telemetry,
  state,
}: {
  node: Node;
  telemetry: ReturnType<typeof nodeTelemetryFor>;
  state: DiagnosticsSnapshot["applicationCaptureStates"][number] | null;
}) {
  const tr = useMessages();
  const executable = String(node.parameters.executable ?? tr("g4Canvas.unknownApp"));
  const policy = tr(
    node.parameters.processPolicy === "selectedInstance" ? "g4Canvas.policySelected" : "g4Canvas.policyAny",
  );
  const status = state?.state ?? "not-prepared";
  const label = tr(APP_STATE_KEYS[status as keyof typeof APP_STATE_KEYS] ?? "g4Canvas.appStateNotPrepared");
  return (
    <div className="node-app-capture-wrap">
      <div className="node-app-capture" title={executable}>
        <strong>{executable}</strong>
        <small>{policy}</small>
      </div>
      <span
        className={`node-app-capture-state is-${status}`}
        role="status"
        aria-label={`${label}. ${state?.detail ?? tr("g4Canvas.appPrepare")}`}
        title={state?.detail}
      >
        {label}
      </span>
      {status === "connected" && telemetry?.meter && <MiniMeter telemetry={telemetry} />}
    </div>
  );
}

/** Shows which exact render endpoint this loopback source is bound to. */
function EndpointLoopbackVisual({ node, telemetry }: { node: Node; telemetry: ReturnType<typeof nodeTelemetryFor> }) {
  const tr = useMessages();
  const endpointId = String(node.parameters.endpointId ?? "");
  const shortId =
    endpointId.length > 22
      ? `${endpointId.slice(0, 10)}…${endpointId.slice(-8)}`
      : endpointId || tr("g4Canvas.noEndpoint");
  return (
    <div className="node-endpoint-loopback-wrap">
      <div className="node-endpoint-loopback" title={endpointId}>
        <span className="node-endpoint-loopback-icon" aria-hidden="true">
          <Icon name={NODE_KIND_ICONS.endpointLoopback} />
        </span>
        <span>{shortId}</span>
      </div>
      {telemetry?.meter && <MiniMeter telemetry={telemetry} />}
    </div>
  );
}

/** A cable source/destination shows which AudioRouter cable it uses. */
function VirtualBusVisual({ node, telemetry }: { node: Node; telemetry: ReturnType<typeof nodeTelemetryFor> }) {
  const busId = String(node.parameters.busId ?? "Unbound");
  const cableStatus = useVirtualCableStatus();
  return (
    <div className="node-virtual-bus-wrap">
      <div className="node-virtual-bus" title={busId}>
        <span className="node-virtual-bus-icon" aria-hidden="true">
          <Icon name={NODE_KIND_ICONS[node.kind]} />
        </span>
        <span>{cableName(cableStatus, busId)}</span>
      </div>
      {telemetry?.meter && <MiniMeter telemetry={telemetry} />}
    </div>
  );
}

/** A plugin node's format and binary identity matter more than a generic
 * Ready chip once a session has more than one third-party plugin. */
function PluginVisual({ node, telemetry }: { node: Node; telemetry: ReturnType<typeof nodeTelemetryFor> }) {
  const tr = useMessages();
  const format = node.parameters.format;
  const formatLabel = format === "vst3" ? "VST3" : format === "vst2" ? "VST2" : tr("g4Canvas.pluginGeneric");
  const fileName = basename(String(node.parameters.path ?? ""));
  const health = telemetry?.plugin ?? null;
  const healthAlert = health?.state === "failed" || health?.state === "quarantined";
  return (
    <div className="node-plugin">
      <div className="node-plugin-header">
        <span className="node-plugin-format">{formatLabel}</span>
        <span className={`node-state ${node.bypass ? "is-bypassed" : node.enabled ? "is-ready" : "is-disabled"}`}>
          {node.bypass
            ? tr("g4Canvas.pluginBypass")
            : node.enabled
              ? tr("g4Canvas.pluginActive")
              : tr("g4Canvas.pluginStopped")}
        </span>
      </div>
      <div className="node-plugin-file" title={fileName}>
        {fileName}
      </div>
      {healthAlert && (
        <div className="node-plugin-health-alert" role="alert">
          {health.state === "quarantined"
            ? tr("g4Canvas.quarantined", { count: health.failureCount })
            : tr("g4Canvas.workerFailed")}
        </div>
      )}
      {telemetry?.meter && <MiniMeter telemetry={telemetry} />}
    </div>
  );
}

export function AudioFileNodeControls({
  node,
  state = "stopped",
  onTransport,
}: {
  node: Node;
  state?: "playing" | "paused" | "stopped";
  onTransport?: (nodeId: string, action: "play" | "pause" | "stop") => void;
}) {
  const tr = useMessages();
  return (
    <div className="audio-file-node">
      <span className="audio-file-node-name" title={String(node.parameters.fileName ?? "")}>
        {String(node.parameters.fileName ?? tr("g4Canvas.chooseAudio"))}
      </span>
      <div className="audio-file-node-controls">
        <button
          type="button"
          disabled={!node.enabled || !node.parameters.mediaId || state === "playing"}
          aria-label={tr("g4Canvas.playNode", { name: node.name })}
          onClick={(event) => {
            event.stopPropagation();
            onTransport?.(node.id, "play");
          }}
        >
          {tr("g4Canvas.play")}
        </button>
        <button
          type="button"
          disabled={!node.enabled || !node.parameters.mediaId || state === "stopped"}
          aria-label={tr("g4Canvas.stopNode", { name: node.name })}
          onClick={(event) => {
            event.stopPropagation();
            onTransport?.(node.id, "stop");
          }}
        >
          {tr("g4Canvas.stop")}
        </button>
      </div>
      <span className="audio-file-node-state" role="status">
        {tr(
          state === "playing"
            ? "g4Canvas.audioStatePlaying"
            : state === "paused"
              ? "g4Canvas.audioStatePaused"
              : "g4Canvas.audioStateStopped",
        )}
      </span>
    </div>
  );
}

/** A node's visual, fed with that node's live telemetry from the canvas. */
function LiveNodeVisual(props: Omit<Parameters<typeof NodeVisual>[0], "telemetry">) {
  const live = useContext(LiveCanvasContext);
  return <MemoNodeVisual {...props} telemetry={nodeTelemetryFor(props.node, live.diagnostics)} />;
}
// Each tick delivers new telemetry objects; redraw only when this node's values change.
const MemoNodeVisual = memo(NodeVisual, (before, after) => {
  for (const key of new Set([...Object.keys(before), ...Object.keys(after)]) as Set<keyof typeof before>) {
    if (
      key === "telemetry"
        ? JSON.stringify(before.telemetry) !== JSON.stringify(after.telemetry)
        : !Object.is(before[key], after[key])
    )
      return false;
  }
  return true;
});

function NodeVisual({
  node,
  telemetry,
  applicationCaptureState,
  onSetNodeParameter,
  onToggleRecording,
  recordingBusyNodeId,
  recorderStatus,
  mixerInputList,
  duckTriggerName,
  switchSourceNames,
  switchDestinationNames,
  routed,
  sessionRunning,
  sessionActionBusy,
  testSignalPlaybackReady,
  testSignalEndpointPrepared,
  onAudioSourceTransport,
  audioSourceStates,
  onTimeShiftTransport,
  timeShiftStatuses,
}: {
  node: Node;
  telemetry: ReturnType<typeof nodeTelemetryFor>;
  applicationCaptureState: DiagnosticsSnapshot["applicationCaptureStates"][number] | null;
  onSetNodeParameter?: SessionFlowCanvasProps["onSetNodeParameter"];
  recorderStatus?: RecorderStatus | null;
  mixerInputCount?: number;
  mixerInputList?: ReturnType<typeof mixerInputs>;
  duckTriggerName?: string | null;
  onToggleRecording?: (nodeId: string, record: boolean) => void;
  recordingBusyNodeId?: string | null;
  switchSourceNames?: { a: string | null; b: string | null };
  switchDestinationNames?: { a: string | null; b: string | null };
  routed: boolean;
  sessionRunning: boolean;
  sessionActionBusy: boolean;
  testSignalPlaybackReady: boolean;
  testSignalEndpointPrepared: boolean;
  onStartTestSignal?: () => void;
  onStopTestSignal?: () => void;
  onAudioSourceTransport?: SessionFlowCanvasProps["onAudioSourceTransport"];
  audioSourceStates?: SessionFlowCanvasProps["audioSourceStates"];
  onTimeShiftTransport?: SessionFlowCanvasProps["onTimeShiftTransport"];
  timeShiftStatuses?: SessionFlowCanvasProps["timeShiftStatuses"];
}) {
  const tr = useMessages();
  if (node.kind === "parametricEq" || node.kind === "graphicEq")
    return <MiniEq node={node} onSetNodeParameter={onSetNodeParameter} />;
  if (node.kind === "networkSend" || node.kind === "networkReceive") {
    const sending = node.kind === "networkSend";
    const address = sending ? node.parameters.host : node.parameters.sender;
    const target =
      typeof address === "string"
        ? tr(sending ? "g4Canvas.netTo" : "g4Canvas.netFrom", {
            address,
            port: String(node.parameters.port ?? DEFAULT_NETWORK_AUDIO_PORT),
          })
        : tr("g4Canvas.netSetIp");
    const status = networkTelemetryText(telemetry?.network, tr);
    return (
      <div className="node-fader-stack">
        <span className="node-denoise-status" title={target}>
          {target}
        </span>
        {status && (
          <span className="node-network-status" role="status">
            {status}
          </span>
        )}
      </div>
    );
  }
  if (node.kind === "gain")
    return (
      <MiniFader
        label={tr("g4Canvas.labelGain")}
        value={Number(node.parameters.gainDb ?? 0)}
        min={GAIN_MIN_DB}
        max={GAIN_MAX_DB}
        step={1}
        formatValue={(value) => `${value.toFixed(1)} dB`}
        onChange={
          onSetNodeParameter ? (value) => onSetNodeParameter(node.id, "gainDb", Number(value.toFixed(1))) : undefined
        }
        ariaLabel={tr("g4Canvas.gainAria", { name: node.name })}
      />
    );
  if (node.kind === "pitch")
    return (
      <MiniFader
        label={tr("g4Canvas.labelPitch")}
        value={Number(node.parameters.semitones ?? 0)}
        min={-24}
        max={24}
        step={0.5}
        formatValue={(value) => `${value > 0 ? "+" : ""}${value.toFixed(1)} st`}
        onChange={
          onSetNodeParameter ? (value) => onSetNodeParameter(node.id, "semitones", Number(value.toFixed(1))) : undefined
        }
        ariaLabel={tr("g4Canvas.pitchAria", { name: node.name })}
      />
    );
  if (node.kind === "volume")
    return (
      <MiniFader
        label={tr("g4Canvas.labelVolume")}
        value={Number(node.parameters.percent ?? 100)}
        min={0}
        max={200}
        step={1}
        formatValue={(value) => `${Math.round(value)} %`}
        onChange={onSetNodeParameter ? (value) => onSetNodeParameter(node.id, "percent", Math.round(value)) : undefined}
        ariaLabel={tr("g4Canvas.volumeAria", { name: node.name })}
      />
    );
  if (node.kind === "denoise") {
    const status =
      node.parameters.learning === true
        ? tr("g4Canvas.noiseLearning")
        : typeof node.parameters.noiseProfile === "string"
          ? tr("g4Canvas.noiseLearned")
          : tr("g4Canvas.noiseNone");
    return (
      <div className="node-fader-stack nodrag nopan">
        <span className={`node-denoise-status${node.parameters.learning === true ? " is-learning" : ""}`} role="status">
          {status}
        </span>
        <MiniFader
          label={tr("g4Canvas.labelReduction")}
          value={Number(node.parameters.reductionPercent ?? 70)}
          min={0}
          max={100}
          step={1}
          formatValue={(value) => `${Math.round(value)} %`}
          onChange={
            onSetNodeParameter
              ? (value) => onSetNodeParameter(node.id, "reductionPercent", Math.round(value))
              : undefined
          }
          ariaLabel={tr("g4Canvas.reductionAria", { name: node.name })}
        />
      </div>
    );
  }
  if (node.kind === "spectralGate") {
    const status =
      node.parameters.learning === true
        ? tr("g4Canvas.noiseLearning")
        : hasLearnedNoise(node.parameters.noiseProfile)
          ? tr("g4Canvas.noiseBlocking")
          : tr("g4Canvas.noiseLearnHint");
    return (
      <div className="node-fader-stack nodrag nopan">
        <span className={`node-denoise-status${node.parameters.learning === true ? " is-learning" : ""}`} role="status">
          {status}
        </span>
        <MiniFader
          label={tr("g4Canvas.labelThreshold")}
          value={Number(node.parameters.thresholdDb ?? 3)}
          min={-20}
          max={20}
          step={0.5}
          formatValue={(value) => `${value > 0 ? "+" : ""}${value.toFixed(1)} dB`}
          onChange={
            onSetNodeParameter
              ? (value) => onSetNodeParameter(node.id, "thresholdDb", Math.round(value * 2) / 2)
              : undefined
          }
          ariaLabel={tr("g4Canvas.thresholdAboveNoiseAria", { name: node.name })}
        />
      </div>
    );
  }
  if (node.kind === "timeShift") {
    const status = timeShiftStatuses?.[node.id];
    const paused = status?.state === "paused";
    const label = !sessionRunning
      ? tr("g4Canvas.tsLive")
      : !status
        ? tr("g4Canvas.live")
        : status.state === "live"
          ? tr("g4Canvas.live")
          : status.state === "paused"
            ? tr("g4Canvas.tsPaused", { seconds: status.delaySeconds.toFixed(0) })
            : tr("g4Canvas.tsBehind", { seconds: status.delaySeconds.toFixed(0) });
    const act = (action: "pause" | "resume" | "back" | "forward" | "live") => onTimeShiftTransport?.(node.id, action);
    const disabled = !sessionRunning || !onTimeShiftTransport;
    return (
      <div className="node-time-shift nodrag nopan">
        <span className={`node-denoise-status${status && status.state !== "live" ? " is-learning" : ""}`} role="status">
          {label}
        </span>
        <div
          className="node-time-shift-buttons"
          role="group"
          aria-label={tr("g4Canvas.tsTransport", { name: node.name })}
        >
          <button
            type="button"
            disabled={disabled}
            aria-label={tr("g4Canvas.jumpBack")}
            title={tr("g4Canvas.jumpBackTitle")}
            onClick={() => act("back")}
          >
            «10
          </button>
          <button
            type="button"
            disabled={disabled}
            aria-label={tr(paused ? "g4Canvas.resume" : "g4Canvas.pause")}
            title={tr(paused ? "g4Canvas.resume" : "g4Canvas.pause")}
            onClick={() => act(paused ? "resume" : "pause")}
          >
            <Icon name={paused ? "play" : "pause"} />
          </button>
          <button
            type="button"
            disabled={disabled || status?.state === "live" || !status}
            aria-label={tr("g4Canvas.jumpForward")}
            title={tr("g4Canvas.jumpForwardTitle")}
            onClick={() => act("forward")}
          >
            10»
          </button>
          <button
            type="button"
            disabled={disabled || status?.state === "live" || !status}
            aria-label={tr("g4Canvas.jumpLive")}
            title={tr("g4Canvas.jumpLive")}
            onClick={() => act("live")}
          >
            {tr("g4Canvas.live")}
          </button>
        </div>
      </div>
    );
  }
  if (node.kind === "firFilter")
    return (
      <div className="node-fader-stack nodrag nopan">
        <span className="node-denoise-status" title={String(node.parameters.fileName ?? "")}>
          {typeof node.parameters.fileName === "string" ? node.parameters.fileName : tr("g4Canvas.chooseIr")}
        </span>
        <MiniFader
          label={tr("g4Canvas.labelMix")}
          value={Number(node.parameters.wetPercent ?? 100)}
          min={0}
          max={100}
          step={1}
          formatValue={(value) => tr("g4Canvas.wetValue", { value: Math.round(value) })}
          onChange={
            onSetNodeParameter ? (value) => onSetNodeParameter(node.id, "wetPercent", Math.round(value)) : undefined
          }
          ariaLabel={tr("g4Canvas.wetMixAria", { name: node.name })}
        />
      </div>
    );
  if (node.kind === "speechDenoise")
    return (
      <MiniFader
        label={tr("g4Canvas.labelStrength")}
        value={Number(node.parameters.strengthPercent ?? 70)}
        min={0}
        max={100}
        step={1}
        formatValue={(value) => `${Math.round(value)} %`}
        onChange={
          onSetNodeParameter ? (value) => onSetNodeParameter(node.id, "strengthPercent", Math.round(value)) : undefined
        }
        ariaLabel={tr("g4Canvas.strengthAria", { name: node.name })}
      />
    );
  if (node.kind === "inputSwitch") {
    const selected = node.parameters.selected === "b" ? "b" : "a";
    return (
      <div
        className="node-input-switch nodrag nopan"
        role="group"
        aria-label={tr("g4Canvas.inputSelection", { name: node.name })}
      >
        {(["a", "b"] as const).map((side) => (
          <button
            key={side}
            type="button"
            className={selected === side ? "is-selected" : ""}
            aria-pressed={selected === side}
            disabled={!onSetNodeParameter}
            title={tr("g4Canvas.passInput", { side: side.toUpperCase() })}
            onClick={(event) => {
              if (!onSetNodeParameter || selected === side) return;
              onSetNodeParameter(node.id, "fade", event.shiftKey ? "slow" : "normal");
              onSetNodeParameter(node.id, "selected", side);
            }}
          >
            <b>{side.toUpperCase()}</b>
            <small title={switchSourceNames?.[side] ?? undefined}>
              {switchSourceNames?.[side] ?? tr("g4Canvas.notConnected")}
            </small>
          </button>
        ))}
      </div>
    );
  }
  if (node.kind === "outputSwitch") {
    const selected = node.parameters.selected === "b" ? "b" : "a";
    return (
      <div
        className="node-input-switch nodrag nopan"
        role="group"
        aria-label={tr("g4Canvas.outputSelection", { name: node.name })}
      >
        {(["a", "b"] as const).map((side) => (
          <button
            key={side}
            type="button"
            className={selected === side ? "is-selected" : ""}
            aria-pressed={selected === side}
            disabled={!onSetNodeParameter}
            title={tr("g4Canvas.sendOutput", { side: side.toUpperCase() })}
            onClick={() => {
              if (onSetNodeParameter && selected !== side) onSetNodeParameter(node.id, "selected", side);
            }}
          >
            <b>{side.toUpperCase()}</b>
            <small title={switchDestinationNames?.[side] ?? undefined}>
              {switchDestinationNames?.[side] ?? tr("g4Canvas.notConnected")}
            </small>
          </button>
        ))}
      </div>
    );
  }
  if (node.kind === "bassTreble")
    return (
      <div className="node-fader-stack nodrag nopan">
        {(["bassDb", "trebleDb"] as const).map((name) => (
          <MiniFader
            key={name}
            label={tr(name === "bassDb" ? "g4Canvas.labelBass" : "g4Canvas.labelTreble")}
            value={Number(node.parameters[name] ?? 0)}
            min={-12}
            max={12}
            step={0.5}
            formatValue={(value) => `${value > 0 ? "+" : ""}${value.toFixed(1)} dB`}
            onChange={
              onSetNodeParameter ? (value) => onSetNodeParameter(node.id, name, Number(value.toFixed(1))) : undefined
            }
            ariaLabel={tr(name === "bassDb" ? "g4Canvas.bassAria" : "g4Canvas.trebleAria", { name: node.name })}
          />
        ))}
      </div>
    );
  if (node.kind === "dehum")
    return (
      <MiniFader
        label={tr("g4Canvas.labelHum", { value: Math.round(Number(node.parameters.frequencyHz ?? 60)) })}
        value={Number(node.parameters.amountPercent ?? 50)}
        min={0}
        max={100}
        step={1}
        formatValue={(value) => `${Math.round(value)} %`}
        onChange={
          onSetNodeParameter ? (value) => onSetNodeParameter(node.id, "amountPercent", Math.round(value)) : undefined
        }
        ariaLabel={tr("g4Canvas.dehumAria", { name: node.name })}
      />
    );
  if (node.kind === "declick")
    return (
      <MiniFader
        label={tr("g4Canvas.labelThreshold")}
        value={Number(node.parameters.thresholdPercent ?? 50)}
        min={0}
        max={100}
        step={1}
        formatValue={(value) => `${Math.round(value)} %`}
        onChange={
          onSetNodeParameter ? (value) => onSetNodeParameter(node.id, "thresholdPercent", Math.round(value)) : undefined
        }
        ariaLabel={tr("g4Canvas.declickAria", { name: node.name })}
      />
    );
  if (node.kind === "delay")
    return (
      <MiniFader
        label={tr("g4Canvas.labelSync")}
        value={Number(node.parameters.delayMs ?? 0)}
        min={0}
        max={1000}
        step={10}
        formatValue={(value) => `${Math.round(value)} ms`}
        onChange={onSetNodeParameter ? (value) => onSetNodeParameter(node.id, "delayMs", Math.round(value)) : undefined}
        ariaLabel={tr("g4Canvas.delayAria", { name: node.name })}
      />
    );
  if (node.kind === "mute") return <MuteToggle node={node} onSetNodeParameter={onSetNodeParameter} />;
  if (node.kind === "compressor")
    return (
      <GainReductionMeter
        telemetry={telemetry}
        detail={tr("g4Canvas.compDetail", {
          threshold: node.parameters.thresholdDb,
          ratio: node.parameters.ratio,
        })}
      />
    );
  if (node.kind === "limiter")
    return (
      <GainReductionMeter
        telemetry={telemetry}
        detail={tr("g4Canvas.limiterDetail", { ceiling: node.parameters.ceilingDb })}
      />
    );
  if (node.kind === "gate")
    return <GateVisual telemetry={telemetry} thresholdDb={Number(node.parameters.thresholdDb ?? 0)} />;
  if (node.kind === "duck")
    return (
      <DuckVisual
        node={node}
        telemetry={telemetry}
        triggerName={duckTriggerName ?? null}
        onSetNodeParameter={onSetNodeParameter}
      />
    );
  if (node.kind === "mixer")
    return (
      <MixerVisual
        mixer={node}
        inputs={mixerInputList ?? []}
        telemetry={telemetry}
        onSetNodeParameter={onSetNodeParameter}
      />
    );
  if (node.kind === "testSignal")
    return (
      <TestSignalVisual
        node={node}
        telemetry={telemetry}
        routed={routed}
        sessionRunning={sessionRunning}
        playing={audioSourceStates?.[node.id] === "playing"}
        actionBusy={sessionActionBusy}
        playbackReady={testSignalPlaybackReady}
        endpointPrepared={testSignalEndpointPrepared}
        onStart={onAudioSourceTransport ? () => onAudioSourceTransport(node.id, "play") : undefined}
        onStop={onAudioSourceTransport ? () => onAudioSourceTransport(node.id, "stop") : undefined}
      />
    );
  if (node.kind === "soundboard") return <SoundboardNodeControls node={node} />;
  if (node.kind === "audioFile")
    return (
      <AudioFileNodeControls node={node} state={audioSourceStates?.[node.id]} onTransport={onAudioSourceTransport} />
    );
  if (node.kind === "recorder")
    return (
      <RecorderVisual
        node={node}
        status={recorderStatus}
        telemetry={telemetry}
        sessionRunning={sessionRunning}
        onToggleRecording={onToggleRecording}
        busy={recordingBusyNodeId === node.id}
      />
    );
  if (node.kind === "applicationCapture")
    return <ApplicationCaptureVisual node={node} telemetry={telemetry} state={applicationCaptureState} />;
  if (node.kind === "endpointLoopback") return <EndpointLoopbackVisual node={node} telemetry={telemetry} />;
  if (node.kind === "virtualRenderSource" || node.kind === "virtualCaptureSink")
    return <VirtualBusVisual node={node} telemetry={telemetry} />;
  if (node.kind === "plugin") return <PluginVisual node={node} telemetry={telemetry} />;
  if (telemetry?.meter || ["physicalInput", "physicalOutput", "meter"].includes(node.kind))
    return <MiniMeter telemetry={telemetry} />;
  return (
    <div
      className="node-activity"
      aria-label={tr(node.enabled && !node.bypass ? "g4Canvas.procReady" : "g4Canvas.procInactive")}
    >
      <span className="activity-dot" />
      {node.bypass ? tr("g4Canvas.bypassed") : node.enabled ? tr("g4Canvas.ready") : tr("g4Canvas.disabled")}
    </div>
  );
}

export function SessionFlowCanvas({
  telemetryStore,
  flowAnimation = "on",
  flowBend = "classic",
  toolbarActions,
  canvasOverlay,
  onToggleRecording,
  recordingBusyNodeId = null,
  groups = [],
  selectedGroupId = "",
  selectedGroupIds = selectedGroupId ? [selectedGroupId] : [],
  onSelectGroup,
  onChangeGroup,
  onChangeGroups,
  onRemoveGroup,
  session,
  pendingNodeIds,
  nodeSaveState = "needs-save",
  selectedNodeId,
  selectedNodeIds = [selectedNodeId],
  onSelect,
  onSelectMany,
  onSelectItems,
  layoutActionsRef,
  centerAdditionRef,
  arrangeSessionId = null,
  onArranged,
  layoutHistoryRef,
  onLayoutHistory,
  onLayoutHistoryStep,
  panelWidth,
  onPanelWidth,
  onLayoutSelection,
  onLayoutMessage,
  onCopyNode,
  onDuplicateNode,
  onRenameNode,
  onChangeNodeFlag,
  nodeFlagsDisabled = false,
  onPasteNode,
  canPasteNode = false,
  onConnect,
  onRemoveConnection,
  onToggleConnection,
  onInsertProcessor,
  onRemoveNode,
  onAddLibraryNode,
  onAddPluginNode,
  onAddVirtualBusNode,
  diagnostics,
  nodeIssues,
  sessionRunning,
  sessionActionBusy = false,
  testSignalPlaybackReady = false,
  testSignalEndpointPrepared = false,
  onStartTestSignal,
  onStopTestSignal,
  onAudioSourceTransport,
  audioSourceStates,
  onTimeShiftTransport,
  timeShiftStatuses,
  recorderStatuses = [],
  onSetNodeParameter,
  onOpenPluginPicker,
  onOpenApplicationPicker,
  onConnectionRejected,
  canEdit = true,
  deviceUsers,
}: SessionFlowCanvasProps) {
  const tr = useMessages();
  const graphRunning = sessionRunning ?? diagnostics?.schedulerTelemetry?.activeGeneration != null;
  const layoutKey = `audiorouter.ui.layout.${session.id}`;
  const [positions, setPositions] = useState<LayoutPositions>(() => readLayout(optionalLocalStorage(), layoutKey));
  const sizesKey = `${layoutKey}.sizes`;
  const [nodeSizes, setNodeSizes] = useState<NodeLayoutSizes>(() => readNodeSizes(optionalLocalStorage(), sizesKey));
  const naturalSizesRef = useRef<Record<string, { width: number; height: number }>>(Object.create(null));
  const [dropPreview, setDropPreview] = useState<{ kind: string; position: { x: number; y: number } } | null>(null);
  useEffect(() => {
    // A drag begun in Tools ends on its source, outside this canvas. Native
    // Escape cancellation therefore never reaches the canvas's onDragEnd.
    const finish = () => {
      setDropPreview(null);
      setLibraryDragOverCanvas(false);
    };
    document.addEventListener("dragend", finish);
    return () => document.removeEventListener("dragend", finish);
  }, []);
  const [contextMenu, setContextMenu] = useState<
    | { kind: "node"; nodeId: string; x: number; y: number; flowPosition: { x: number; y: number } }
    | { kind: "pane"; x: number; y: number; flowPosition: { x: number; y: number } }
    | null
  >(null);
  const contextMenuOriginRef = useRef<HTMLElement | null>(null);
  const closeContextMenu = useCallback(() => {
    const origin = contextMenuOriginRef.current;
    setContextMenu(null);
    contextMenuOriginRef.current = null;
    window.requestAnimationFrame(() => origin?.focus({ preventScroll: true }));
  }, []);
  // Controlled React Flow nodes must retain measured dimensions across meter
  // updates. Omitting them on every 20 Hz render resets handle bounds and can
  // leave every node hidden until a new ResizeObserver notification arrives.
  const [measured, setMeasured] = useState<Record<string, { width: number; height: number }>>({});
  const edgeLayoutKey = `${layoutKey}.edges`;
  const [edgeSides, setEdgeSides] = useState<EdgeLayoutSides>(() =>
    readEdgeLayout(optionalLocalStorage(), edgeLayoutKey),
  );
  const edgeSidesRef = useRef(edgeSides);
  const replaceEdgeSides = useCallback(
    (next: EdgeLayoutSides, persist = true) => {
      edgeSidesRef.current = next;
      setEdgeSides(next);
      if (persist) writeEdgeLayout(optionalLocalStorage(), edgeLayoutKey, next);
    },
    [edgeLayoutKey],
  );
  const [connectionHandleMode, setConnectionHandleMode] = useState<"idle" | "from-input" | "from-output">(
    IDLE_CONNECTION_MODE,
  );
  const positionsRef = useRef(positions);
  const nextLayoutIndexRef = useRef(session.nodes.length);
  const sourceHandleRef = useRef<{ nodeId: string; handleId: string; side: EdgeSide } | null>(null);
  const targetHandleRef = useRef<{ nodeId: string; handleId: string; side: EdgeSide } | null>(null);
  const pendingConnectionRef = useRef<{
    connection: Connection;
    sourceSide?: EdgeSide;
    targetSide?: EdgeSide;
    rawTargetHandle?: string | null;
  } | null>(null);
  const flowInstanceRef = useRef<ReactFlowInstance | null>(null);
  const [guides, setGuides] = useState<CanvasGuides>(NO_GUIDES);
  const minimapToggleRef = useRef<HTMLButtonElement>(null);
  const [minimapOpen, setMinimapOpen] = useState(
    () => readPresentationJson(optionalLocalStorage(), MINIMAP_KEY) !== false,
  );
  const toggleMinimap = (open: boolean) => {
    setMinimapOpen(open);
    writePresentationJson(optionalLocalStorage(), MINIMAP_KEY, open);
    if (!open) minimapToggleRef.current?.focus();
  };
  const initialFitDoneRef = useRef(false);
  const openedRouteRef = useRef<string | null>(null);
  const [highlight, setHighlight] = useState<string | null>(null);
  const skipNextFitRef = useRef(false);
  const knownNodeCountRef = useRef(session.nodes.length);
  const knownRouteRef = useRef(session.id);
  const dragSnapshotRef = useRef<{
    sessionId: string;
    items: CanvasRect[];
    targets: Map<string, { x: number; y: number }>;
  } | null>(null);
  const resizingGroupRef = useRef<string | null>(null);
  const resizeStartRef = useRef<CanvasRect[] | null>(null);
  // Escape cancels a drag in progress and leaves the route as it was.
  const dragCancelledRef = useRef(false);
  const connectionCancelledRef = useRef(false);
  const [connectionCancelled, setConnectionCancelled] = useState(false);
  const geometryItems = useMemo<CanvasRect[]>(
    () => [
      ...groups.map((group) => ({
        id: group.id,
        x: group.x,
        y: group.y,
        width: group.width,
        height: group.height,
        group: true,
        locked: group.locked,
        carry: group.moveContents === true,
        minWidth: 180,
        minHeight: 100,
      })),
      ...session.nodes.map((node, index) => {
        const position = ownValue(positions, node.id) ?? positionFor(index);
        const size = ownValue(nodeSizes, node.id);
        const natural = ownValue(naturalSizesRef.current, node.id);
        return {
          id: node.id,
          ...position,
          width: measured[node.id]?.width ?? size?.width ?? 218,
          height: measured[node.id]?.height ?? size?.height ?? 180,
          minWidth: size?.minWidth ?? natural?.width ?? 218,
          minHeight: size?.minHeight ?? natural?.height ?? 180,
        };
      }),
    ],
    [groups, session.nodes, positions, nodeSizes, measured],
  );
  const geometryOwners = useMemo(() => canvasOwners(geometryItems), [geometryItems]);
  const [layoutHistory, setLayoutHistory] = useState(() => emptyCanvasHistory(session.id));
  const beforeGestureRef = useRef<CanvasSnapshot | null>(null);
  const captureLayout = (): CanvasSnapshot => ({
    sessionId: session.id,
    items: geometryItems.map((item) => ({ ...item })),
    sizes: { ...nodeSizes },
    sides: { ...edgeSidesRef.current },
    edgeIds: session.edges.map((edge) => edge.id),
    panelWidth,
  });
  const rememberLayout = (before: CanvasSnapshot, after = captureLayout()) => {
    if (!canvasLayoutChanged(before, after)) return false;
    setLayoutHistory((history) => recordCanvasHistory(history, before, after));
    setArrangeUndo(null);
    onLayoutHistoryStep?.("edit");
    return true;
  };
  // Layout history is rebuilt per session, so the window's buttons must follow its real state.
  const reportLayoutHistory = useEffectEvent((canUndo: boolean, canRedo: boolean) =>
    onLayoutHistory?.({ canUndo, canRedo }),
  );
  const layoutCanUndo = layoutHistory.past.length > 0;
  const layoutCanRedo = layoutHistory.future.length > 0;
  useEffect(() => reportLayoutHistory(layoutCanUndo, layoutCanRedo), [layoutCanUndo, layoutCanRedo]);
  const rememberGesture = () => {
    const before = beforeGestureRef.current;
    beforeGestureRef.current = null;
    if (before && geometryChanged(before.items, geometryItems)) rememberLayout(before);
  };
  useEffect(() => {
    const ids = new Set([...selectedNodeIds, ...selectedGroupIds]);
    onLayoutSelection?.(
      session.id,
      geometryItems.filter((item) => ids.has(item.id)),
    );
  }, [geometryItems, selectedNodeIds, selectedGroupIds, onLayoutSelection, session.id]);
  const commitGeometry = (items: CanvasRect[], persist = false) => {
    const before = beforeGestureRef.current;
    if (before && geometryChanged(before.items, items)) {
      beforeGestureRef.current = null;
      rememberLayout(before, { ...captureLayout(), items });
    }
    const previous = new Map(geometryItems.map((item) => [item.id, item]));
    const nextPositions: LayoutPositions = Object.assign(Object.create(null), positionsRef.current);
    const nextSizes: NodeLayoutSizes = Object.assign(Object.create(null), nodeSizes);
    const groupPatches = new Map<string, Partial<CanvasGroup>>();
    for (const item of items) {
      const old = previous.get(item.id);
      if (!old || (old.x === item.x && old.y === item.y && old.width === item.width && old.height === item.height))
        continue;
      if (item.group) {
        if (!old.locked) groupPatches.set(item.id, { x: item.x, y: item.y, width: item.width, height: item.height });
      } else {
        nextPositions[item.id] = { x: item.x, y: item.y };
        if (old.width !== item.width || old.height !== item.height)
          nextSizes[item.id] = {
            width: item.width,
            height: item.height,
            minWidth: item.minWidth ?? 218,
            minHeight: item.minHeight ?? 180,
          };
      }
    }
    positionsRef.current = nextPositions;
    setPositions(nextPositions);
    setNodeSizes(nextSizes);
    if (onChangeGroups) onChangeGroups(groupPatches);
    else for (const [id, patch] of groupPatches) onChangeGroup?.(id, patch);
    if (persist) {
      writeLayout(optionalLocalStorage(), layoutKey, nextPositions);
      writeNodeSizes(optionalLocalStorage(), sizesKey, nextSizes);
    }
  };
  if (layoutActionsRef)
    layoutActionsRef.current = (action) => {
      const result = layoutCanvasItems(geometryItems, [...selectedNodeIds, ...selectedGroupIds], action);
      if (geometryChanged(geometryItems, result.items)) {
        const before = captureLayout();
        rememberLayout(before, { ...before, items: result.items });
      }
      commitGeometry(result.items, true);
      onLayoutMessage?.(result.message);
    };
  const restoreLayout = (direction: "undo" | "redo") => {
    const result = restoreCanvasHistory(layoutHistory, captureLayout(), direction);
    if (result.status === "locked") {
      onLayoutMessage?.(say("g4Canvas.unlockGroups"));
      return;
    }
    if (result.status !== "restored") return;
    setArrangeUndo(null);
    setLayoutHistory(result.history);
    commitGeometry(result.snapshot.items, true);
    const { sizes, sides, panelWidth: restoredWidth } = result.snapshot;
    setNodeSizes(sizes);
    writeNodeSizes(optionalLocalStorage(), sizesKey, sizes);
    replaceEdgeSides(sides);
    if (restoredWidth !== undefined && restoredWidth !== panelWidth) onPanelWidth?.(restoredWidth);
    onLayoutHistoryStep?.(direction);
    onLayoutMessage?.(say(direction === "undo" ? "workflowUi.canvasUndo" : "workflowUi.canvasRedo"));
  };
  // Escape cancels the drag in progress (Drag/drop criterion, 2026-11-07): a
  // card returns to where the drag began, and a connection is not made.
  const cancelDrag = useEffectEvent((event: KeyboardEvent) => {
    if (event.key !== "Escape") return;
    const drag = dragSnapshotRef.current;
    if (drag && !dragCancelledRef.current) {
      dragCancelledRef.current = true;
      setGuides(NO_GUIDES);
      commitGeometry(drag.items);
    } else if (connectionHandleMode !== "idle" && !connectionCancelledRef.current) {
      connectionCancelledRef.current = true;
      setConnectionCancelled(true);
    } else return;
    event.preventDefault();
    event.stopPropagation();
  });
  useEffect(() => {
    const listener = (event: KeyboardEvent) => cancelDrag(event);
    window.addEventListener("keydown", listener, true);
    return () => window.removeEventListener("keydown", listener, true);
  }, []);
  if (layoutHistoryRef)
    layoutHistoryRef.current = {
      restore: restoreLayout,
      rememberPanelWidth: (before, after) => {
        const current = captureLayout();
        rememberLayout({ ...current, panelWidth: before }, { ...current, panelWidth: after });
      },
    };
  // Read when the layout resets for another session; a node count change alone does not reset it.
  const sessionNodeCount = useEffectEvent(() => session.nodes.length);
  useEffect(() => {
    initialFitDoneRef.current = false;
    setHighlight(null);
    nextLayoutIndexRef.current = sessionNodeCount();
    const next = readLayout(optionalLocalStorage(), layoutKey);
    positionsRef.current = next;
    setPositions(next);
    setMeasured({});
    naturalSizesRef.current = Object.create(null);
    setNodeSizes(readNodeSizes(optionalLocalStorage(), sizesKey));
    setContextMenu(null);
    contextMenuOriginRef.current = null;
    dragSnapshotRef.current = null;
    beforeGestureRef.current = null;
    setLayoutHistory(emptyCanvasHistory(session.id));
    replaceEdgeSides(readEdgeLayout(optionalLocalStorage(), edgeLayoutKey), false);
  }, [layoutKey, edgeLayoutKey, sizesKey, replaceEdgeSides, session.id]);
  const nextNodePosition = () => {
    nextLayoutIndexRef.current = Math.max(nextLayoutIndexRef.current, session.nodes.length);
    const position = positionFor(nextLayoutIndexRef.current);
    nextLayoutIndexRef.current += 1;
    return position;
  };
  const canvasPoint = (clientX: number, clientY: number) => {
    const bounds = document.querySelector<HTMLElement>(".session-flow-canvas")?.getBoundingClientRect();
    return bounds ? { x: clientX - bounds.left, y: clientY - bounds.top } : { x: clientX, y: clientY };
  };
  const pasteNode = useCallback(
    (position?: { x: number; y: number }, contextPoint?: { x: number; y: number }) => {
      if (!canEdit || !canPasteNode || !onPasteNode) return;
      let pastePosition: { x: number; y: number };
      if (!position) {
        nextLayoutIndexRef.current = Math.max(nextLayoutIndexRef.current, session.nodes.length);
        pastePosition = positionFor(nextLayoutIndexRef.current);
        nextLayoutIndexRef.current += 1;
      } else {
        pastePosition = { x: position.x - 110, y: position.y - 45 };
      }
      if (position) {
        const canvas = document.querySelector<HTMLElement>(".session-flow-canvas");
        const flow = flowInstanceRef.current;
        const bounds = canvas?.getBoundingClientRect();
        if (contextPoint && flow && bounds) {
          const zoom = flow.getZoom();
          // Keep the new node inside the canvas, using the size cards really render at: a fixed
          // estimate left a pasted card past the edge whenever card contents grew.
          const cards = [...(canvas?.querySelectorAll<HTMLElement>(".react-flow__node") ?? [])];
          const cardWidth = Math.max(250, ...cards.map((card) => card.offsetWidth));
          const cardHeight = Math.max(174, ...cards.map((card) => card.offsetHeight));
          const screenX = Math.max(
            bounds.left + 8,
            Math.min(bounds.left + contextPoint.x - 110 * zoom, bounds.right - cardWidth * zoom - 8),
          );
          const screenY = Math.max(
            bounds.top + 8,
            Math.min(bounds.top + contextPoint.y - 45 * zoom, bounds.bottom - cardHeight * zoom - 8),
          );
          pastePosition = flow.screenToFlowPosition({ x: screenX, y: screenY });
        }
      }
      const pastedId = onPasteNode(pastePosition);
      if (!pastedId) return;
      const next = { ...positionsRef.current, [pastedId]: pastePosition };
      positionsRef.current = next;
      setPositions(next);
      writeLayout(optionalLocalStorage(), layoutKey, next);
      skipNextFitRef.current = position !== undefined;
      closeContextMenu();
    },
    [canEdit, canPasteNode, closeContextMenu, layoutKey, onPasteNode, session.nodes.length],
  );
  useEffect(() => {
    const onClipboardShortcut = (event: KeyboardEvent) => {
      if (event.defaultPrevented || !(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey) return;
      const target = event.target instanceof HTMLElement ? event.target : null;
      if (
        target?.isContentEditable ||
        target?.closest("input, textarea, select, [role='dialog'], [contenteditable='true']")
      )
        return;
      const key = event.key.toLowerCase();
      if (key === "c" && window.getSelection()?.toString()) return;
      if (
        key === "c" &&
        onCopyNode &&
        selectedGroupIds.length === 0 &&
        selectedNodeIds.length === 1 &&
        session.nodes.some((node) => node.id === selectedNodeIds[0])
      ) {
        event.preventDefault();
        onCopyNode?.(selectedNodeIds[0]);
      } else if (key === "v" && canPasteNode && canEdit) {
        event.preventDefault();
        pasteNode();
      }
    };
    const onEscape = (event: KeyboardEvent) => {
      if (event.key === "Escape" && contextMenuOriginRef.current) closeContextMenu();
    };
    window.addEventListener("keydown", onClipboardShortcut);
    window.addEventListener("keydown", onEscape);
    return () => {
      window.removeEventListener("keydown", onClipboardShortcut);
      window.removeEventListener("keydown", onEscape);
    };
  }, [
    canEdit,
    canPasteNode,
    closeContextMenu,
    onCopyNode,
    onPasteNode,
    pasteNode,
    selectedNodeId,
    selectedNodeIds,
    selectedGroupIds,
    session.nodes,
  ]);
  const setEdgeSide = (edgeId: string, endpoint: "source" | "target", side: EdgeSide, remember = true) => {
    const currentMap = edgeSidesRef.current;
    const current = ownValue(currentMap, edgeId) ?? { source: "right" as EdgeSide, target: "left" as EdgeSide };
    if (current[endpoint] === side) return;
    const next = { ...currentMap, [edgeId]: { ...current, [endpoint]: side } };
    if (remember) rememberLayout(captureLayout(), { ...captureLayout(), sides: next });
    replaceEdgeSides(next);
  };
  const newestNodeId = session.nodes.at(-1)?.id;
  const newSize = newestNodeId ? measured[newestNodeId] : undefined;
  useLayoutEffect(() => {
    if (!centerAdditionRef?.current) return;
    const id = centerAdditionRef.current;
    if (id !== newestNodeId) {
      centerAdditionRef.current = null;
      return;
    }
    const flow = flowInstanceRef.current;
    const view = document.querySelector(".session-flow-canvas .react-flow")?.getBoundingClientRect();
    // A first card on an empty canvas also owns its position and zoom.
    openedRouteRef.current = session.id;
    if (knownNodeCountRef.current !== session.nodes.length) skipNextFitRef.current = true;
    if (!flow || !view || !newSize?.width || !newSize.height) return;
    const center = flow.screenToFlowPosition(
      { x: view.left + view.width / 2, y: view.top + view.height / 2 },
      { snapToGrid: false },
    );
    const origin = { x: center.x - newSize.width / 2, y: center.y - newSize.height / 2 };
    const position = freeCardPosition(
      origin,
      newSize.width,
      newSize.height,
      geometryItems.filter((item) => !item.group && item.id !== id),
    );
    const zoom = flow.getZoom();
    if (
      (Math.abs(position.x - origin.x) + newSize.width / 2) * zoom > view.width / 2 ||
      (Math.abs(position.y - origin.y) + newSize.height / 2) * zoom > view.height / 2
    ) {
      void flow.setCenter(position.x + newSize.width / 2, position.y + newSize.height / 2, { zoom });
    }
    const next = { ...positionsRef.current, [id]: position };
    positionsRef.current = next;
    setPositions(next);
    writeLayout(optionalLocalStorage(), layoutKey, next);
    centerAdditionRef.current = null;
    setHighlight(id);
  }, [centerAdditionRef, newestNodeId, newSize, layoutKey, session.id, session.nodes.length, geometryItems]);
  useEffect(() => {
    if (highlight && !session.nodes.some((node) => node.id === highlight)) setHighlight(null);
  }, [highlight, session.nodes]);
  useEffect(() => {
    // Opening another route is not a new card; the view is set when it is measured.
    const sameRoute = knownRouteRef.current === session.id;
    knownRouteRef.current = session.id;
    const grew = sameRoute && session.nodes.length > knownNodeCountRef.current;
    knownNodeCountRef.current = session.nodes.length;
    if (skipNextFitRef.current || centerAdditionRef?.current || !session.nodes.length) {
      skipNextFitRef.current = false;
      return;
    }
    const newest = grew ? newestNodeId : undefined;
    const frame = globalThis.requestAnimationFrame(() => {
      const flow = flowInstanceRef.current;
      if (!flow) return;
      const duration = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ? 0 : 180;
      // A route too large for readable text stays readable, so show the card just added.
      const canvas = document.querySelector<HTMLElement>(".session-flow-canvas");
      const bounds = flow.getNodesBounds(flow.getNodes());
      const fits =
        !canvas ||
        (bounds.width * (1 + FIT_PADDING) <= canvas.clientWidth &&
          bounds.height * (1 + FIT_PADDING) <= canvas.clientHeight);
      if (newest && !fits) {
        void flow.fitView({
          nodes: [{ id: newest }],
          padding: `${FIT_PADDING * 100}%`,
          minZoom: READABLE_ZOOM,
          maxZoom: READABLE_ZOOM,
          duration,
        });
      } else {
        openRouteView(flow, duration);
      }
    });
    return () => globalThis.cancelAnimationFrame(frame);
  }, [session.id, session.nodes.length, newestNodeId, centerAdditionRef]);
  useEffect(() => {
    const canvas = document.querySelector<HTMLElement>(".session-flow-canvas");
    if (!canvas || session.nodes.length === 0 || typeof ResizeObserver === "undefined") return;
    let width = canvas.clientWidth;
    let height = canvas.clientHeight;
    const observer = new ResizeObserver(([entry]) => {
      const nextWidth = entry.contentRect.width;
      const nextHeight = entry.contentRect.height;
      const changedEnough = Math.abs(nextWidth - width) >= 80 || Math.abs(nextHeight - height) >= 80;
      width = nextWidth;
      height = nextHeight;
      if (!changedEnough) return;
      globalThis.requestAnimationFrame(() => {
        const flow = flowInstanceRef.current;
        if (flow) openRouteView(flow, window.matchMedia("(prefers-reduced-motion: reduce)").matches ? 0 : 180);
      });
    });
    observer.observe(canvas);
    return () => observer.disconnect();
  }, [session.nodes.length]);
  // One Arrange action: inputs left, outputs right, tools between, and
  // default connection sides. The previous arrangement can be restored for
  // a short time with Undo arrange.
  const [arrangeUndo, setArrangeUndo] = useState<{
    layoutKey: string;
  } | null>(null);
  useEffect(() => {
    setArrangeUndo(null);
  }, [layoutKey]);
  useEffect(() => {
    if (!arrangeUndo) return;
    const timer = window.setTimeout(() => setArrangeUndo(null), 15_000);
    return () => window.clearTimeout(timer);
  }, [arrangeUndo]);
  const applyArrangement = (
    next: LayoutPositions,
    sides: Record<string, { source: EdgeSide; target: EdgeSide }>,
    nextGroups: LayoutPositions = {},
  ) => {
    positionsRef.current = next;
    setPositions(next);
    writeLayout(optionalLocalStorage(), layoutKey, next);
    const groupPatches = new Map<string, Partial<CanvasGroup>>();
    for (const group of groups) {
      const position = ownValue(nextGroups, group.id);
      if (position && (group.x !== position.x || group.y !== position.y))
        groupPatches.set(group.id, { x: position.x, y: position.y });
    }
    if (groupPatches.size) {
      if (onChangeGroups) onChangeGroups(groupPatches);
      else for (const [groupName, patch] of groupPatches) onChangeGroup?.(groupName, patch);
    }
    replaceEdgeSides(sides);
    setFitRequest((count) => count + 1);
  };
  const arrangeCurrent = () => {
    const nodePositions: LayoutPositions = {};
    const nodeSizes: Record<string, { width: number; height: number }> = {};
    for (const item of geometryItems) {
      if (item.group) continue;
      nodePositions[item.id] = { x: item.x, y: item.y };
      nodeSizes[item.id] = { width: item.width, height: item.height };
    }
    return arrangeRoute(session, nodeSizes, { groups, positions: nodePositions });
  };
  // Fit after React Flow has the new positions (two frames after render).
  const [fitRequest, setFitRequest] = useState(0);
  const fitReadable = useRef(false);
  const cableStatus = useVirtualCableStatus();
  useEffect(() => {
    if (!fitRequest) return;
    let second = 0;
    const first = requestAnimationFrame(() => {
      second = requestAnimationFrame(() => {
        const flow = flowInstanceRef.current;
        const duration = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ? 0 : 220;
        if (flow && fitReadable.current) openRouteView(flow, duration);
        else void flow?.fitView({ padding: "12%", duration });
      });
    });
    return () => {
      cancelAnimationFrame(first);
      cancelAnimationFrame(second);
    };
  }, [fitRequest]);
  const arrangeNewRoute = useEffectEvent(() => {
    fitReadable.current = true;
    const { positions: next, groups: nextGroups } = arrangeCurrent();
    applyArrangement(next, {}, nextGroups);
    onArranged?.();
  });
  const allMeasured = session.nodes.every((node) => measured[node.id]);
  const arrangeNow = arrangeSessionId === session.id && session.nodes.length > 0 && allMeasured;
  useEffect(() => {
    if (arrangeNow) arrangeNewRoute();
  }, [arrangeNow]);
  // Real card sizes are only known now, so this is when a route's first view is right.
  const sessionId = session.id;
  const measuredRoute = session.nodes.length > 0 && allMeasured;
  useEffect(() => {
    if (!measuredRoute || openedRouteRef.current === sessionId) return;
    openedRouteRef.current = sessionId;
    const frame = requestAnimationFrame(() => {
      const flow = flowInstanceRef.current;
      if (flow) openRouteView(flow, 0);
    });
    return () => cancelAnimationFrame(frame);
  }, [measuredRoute, sessionId]);
  const tidyLayout = () => {
    fitReadable.current = false;
    const before = captureLayout();
    const { positions: next, groups: nextGroups } = arrangeCurrent();
    if (rememberLayout(before, arrangedCanvasSnapshot(before, next, {}, nextGroups))) setArrangeUndo({ layoutKey });
    applyArrangement(next, {}, nextGroups);
  };
  const undoArrange = () => {
    if (!arrangeUndo || arrangeUndo.layoutKey !== layoutKey) return;
    restoreLayout("undo");
  };
  const addLibraryNode = (kind: LibraryNodeKind, position: { x: number; y: number }) => {
    const nodeId = onAddLibraryNode?.(kind, position);
    if (nodeId) {
      const next = { ...positionsRef.current, [nodeId]: position };
      positionsRef.current = next;
      setPositions(next);
      writeLayout(optionalLocalStorage(), layoutKey, next);
    }
  };
  const addVirtualBusNode = (direction: "renderSource" | "captureSink", position: { x: number; y: number }) => {
    const nodeId = onAddVirtualBusNode?.(direction, position);
    if (nodeId) {
      const next = { ...positionsRef.current, [nodeId]: position };
      positionsRef.current = next;
      setPositions(next);
      writeLayout(optionalLocalStorage(), layoutKey, next);
    }
  };
  const routeLibraryDrop = (kind: string, position: { x: number; y: number }) => {
    const nodeId = onConnect(
      { source: LIBRARY_DROP_SOURCE, sourceHandle: kind, target: "__drop__", targetHandle: null },
      position,
    );
    if (nodeId) {
      const next = { ...positionsRef.current, [nodeId]: position };
      positionsRef.current = next;
      setPositions(next);
      writeLayout(optionalLocalStorage(), layoutKey, next);
    }
  };
  const libraryButton = (entry: LibraryEntry) => {
    const kind = entry.kind ?? entry.virtualKind!;
    const unavailable = Boolean(entry.unavailableReason);
    return (
      <button
        type="button"
        key={`drag-${entry.id}`}
        className="canvas-library-item"
        aria-label={toolLabel(entry)}
        draggable={canEdit && !unavailable}
        disabled={!canEdit || unavailable}
        title={entry.unavailableReason ?? entry.note}
        onClick={() => {
          if (unavailable) return;
          const position = nextNodePosition();
          if (entry.kind) addLibraryNode(entry.kind, position);
          else if (onAddVirtualBusNode)
            addVirtualBusNode(entry.virtualKind === "virtualRenderSource" ? "renderSource" : "captureSink", position);
          else routeLibraryDrop(entry.virtualKind!, position);
        }}
        onDragStart={(event) => {
          if (!canEdit || unavailable) return;
          startLibraryDrag(event, kind, entry.label);
        }}
        onDragEnd={() => {
          endLibraryDrag();
          setDropPreview(null);
        }}
      >
        <span className="canvas-library-item-icon" aria-hidden="true">
          <Icon name={libraryEntryIcon(entry)} size={14} />
        </span>
        <span>{toolLabel(entry)}</span>
      </button>
    );
  };
  const captureConnectionHandle = (event: {
    target: EventTarget | null;
    clientX?: number;
    clientY?: number;
    button?: number;
  }) => {
    const target = event.target as HTMLElement | null;
    let handle = target?.closest<HTMLElement>("[data-debug-handle-id]");
    if (!handle && typeof document !== "undefined" && event.clientX !== undefined && event.clientY !== undefined) {
      handle =
        document
          .elementsFromPoint(event.clientX, event.clientY)
          .find(
            (element): element is HTMLElement =>
              element instanceof HTMLElement && Boolean(element.dataset.debugHandleId),
          ) ?? null;
    }
    if (!handle) return;
    const handleId = handle.dataset.debugHandleId;
    const side = handle.dataset.debugSide as EdgeSide | undefined;
    const direction = handle.dataset.debugDirection as "source" | "target" | undefined;
    const nodeId = handle.dataset.nodeid;
    const node = session.nodes.find((candidate) => candidate.id === nodeId);
    if (!handleId || !side || !direction || !nodeId || !node) return;
    const captured = { nodeId, handleId, side };
    if (direction === "source") sourceHandleRef.current = captured;
    else targetHandleRef.current = captured;
    logConnectionDebug("handle-capture", {
      nodeId,
      nodeName: node.name,
      direction,
      side,
      handleId,
      clientX: event.clientX,
      clientY: event.clientY,
      button: event.button,
    });
  };
  // Flow coordinates under the pointer (respects pan and zoom), offset so
  // the pointer holds the card by its title.
  const dropFlowPosition = (clientX: number, clientY: number, bounds: DOMRect) => {
    const flow = flowInstanceRef.current?.screenToFlowPosition?.({ x: clientX, y: clientY });
    if (!flow || !Number.isFinite(flow.x) || !Number.isFinite(flow.y))
      return libraryDropPosition(clientX, clientY, bounds);
    return { x: Math.round(flow.x - DROP_GRAB_OFFSET.x), y: Math.round(flow.y - DROP_GRAB_OFFSET.y) };
  };
  // A live preview of the dragged tool, drawn by the same node renderer.
  const draggedPlugin = dropPreview?.kind === PLUGIN_DRAG_KIND ? draggedPluginEntry() : null;
  const previewNode =
    dropPreview && isLibraryNodeKind(dropPreview.kind)
      ? { ...appendPreviewNode({ ...session, nodes: [], edges: [] }, dropPreview.kind).nodes[0], id: DROP_PREVIEW_ID }
      : draggedPlugin
        ? {
            ...appendPluginPlaceholderNode({ ...session, nodes: [], edges: [] }, draggedPlugin).nodes[0],
            id: DROP_PREVIEW_ID,
          }
        : null;
  const unfedNodeIds = useMemo(() => new Set(unfedRouteNodes(session).map((node) => node.id)), [session]);
  const nodes: FlowNode[] = (previewNode ? [...session.nodes, previewNode] : session.nodes).map((node, index) => {
    const layoutSize = ownValue(nodeSizes, node.id);
    const applicationCaptureState =
      diagnostics?.applicationCaptureStates.find((item) => item.nodeId === node.id) ?? null;
    const headerState = nodeHeaderState(node, applicationCaptureState, {
      unfed: unfedNodeIds.has(node.id),
      privacyMuted: diagnostics?.privacyMute.muted ?? false,
    });
    const recorderStatus =
      node.kind === "recorder"
        ? (recorderStatuses.find((status) => status.sessionId === session.id && status.nodeId === node.id) ?? null)
        : null;
    const mixerInputCount =
      node.kind === "mixer" ? session.edges.filter((edge) => edge.destinationNode === node.id).length : 0;
    return {
      id: node.id,
      type: "flowNode",
      ...(highlight === node.id ? { zIndex: 1001 } : {}),
      position:
        node.id === DROP_PREVIEW_ID && dropPreview
          ? dropPreview.position
          : (ownValue(positions, node.id) ?? positionFor(index)),
      measured: measured[node.id],
      selected: selectedNodeIds.includes(node.id),
      data: {
        label: (
          <div
            className={`flow-node-content node-kind-${node.kind}`}
            data-save-state={pendingNodeIds?.has(node.id) ? nodeSaveState : undefined}
            aria-label={tr("h2.nodeCardAria", { name: node.name, kind: humanizeNodeKind(node) })}
            onMouseDownCapture={captureConnectionHandle}
            onPointerDownCapture={captureConnectionHandle}
          >
            {/* Over the card's top edge, so marking it never resizes it (UI-17). */}
            {nodeIssues?.[node.id] && (
              <span className="node-issue-tag" role="alert" title={nodeIssues[node.id]}>
                {nodeIssues[node.id].length <= 24 ? `! ${nodeIssues[node.id]}` : `! ${tr("g4Canvas.cannotPlay")}`}
              </span>
            )}
            {node.ports
              .filter((port) => port.direction === "input")
              .map((port) => {
                const offset = portOffset(node, port);
                return EDGE_SIDES.map((side) => {
                  const handleId = edgeHandleId(port.name, side);
                  return (
                    <Handle
                      key={`input-${port.name}-${side}`}
                      type="target"
                      id={handleId}
                      position={edgeSidePosition(side)}
                      style={side === "left" || side === "right" ? { top: offset } : { left: offset }}
                      role="img"
                      aria-label={
                        side === "left"
                          ? tr("g4Canvas.portInputAria", { name: node.name, port: port.name })
                          : tr("g4Canvas.portInputSideAria", {
                              name: node.name,
                              port: port.name,
                              side: sideLabel(side),
                            })
                      }
                      data-debug-side={side}
                      data-debug-direction="target"
                      data-debug-handle-id={handleId}
                      onMouseDown={(event) => {
                        targetHandleRef.current = { nodeId: node.id, handleId, side };
                        logConnectionDebug("handle-mousedown", {
                          nodeId: node.id,
                          nodeName: node.name,
                          direction: "target",
                          port: port.name,
                          side,
                          handleId,
                          clientX: event.clientX,
                          clientY: event.clientY,
                          button: event.button,
                        });
                      }}
                      onPointerDown={(event) =>
                        logConnectionDebug("handle-pointer-down", {
                          nodeId: node.id,
                          nodeName: node.name,
                          direction: "target",
                          port: port.name,
                          side,
                          handleId,
                          clientX: event.clientX,
                          clientY: event.clientY,
                          button: event.button,
                        })
                      }
                    />
                  );
                });
              })}
            {node.ports.some((port) => port.name === "sidechain" && port.direction === "input") ? (
              <span className="flow-node-sidechain-label">{tr("g4Canvas.sidechainInput")}</span>
            ) : null}
            {pendingNodeIds?.has(node.id) && (
              <span
                className="node-save-indicator"
                title={nodeSaveState === "needs-save" ? tr("g4Canvas.saveNeedsHint") : tr("g4Canvas.saveWaitingHint")}
              >
                {nodeSaveState === "needs-save"
                  ? tr("g4Canvas.unsaved")
                  : nodeSaveState === "autosave"
                    ? tr("g4Canvas.autosaving")
                    : tr("g4Canvas.saving")}
              </span>
            )}
            <div className="flow-node-kicker">
              {/* Port detail stays one hover away: it is not something to act on. */}
              <span className="node-kind" title={nodePortLabelsText(node).join(" · ")}>
                <Icon name={NODE_KIND_ICONS[node.kind]} size={14} className="node-kind-icon" />
                {humanizeNodeKind(node)}
              </span>
              <span className={`node-state is-${headerState.tone}`} title={applicationCaptureState?.detail}>
                {headerState.label}
              </span>
            </div>
            <div className="flow-node-title">
              <strong title={node.name}>{node.name}</strong>
              {canEdit && (
                <CardDeleteButton
                  name={node.name}
                  onDelete={() => {
                    if (onRemoveNode) onRemoveNode(node.id);
                    else
                      globalThis.dispatchEvent(
                        new CustomEvent("audiorouter:remove-node", { detail: { nodeId: node.id } }),
                      );
                  }}
                />
              )}
            </div>
            <LiveNodeVisual
              node={node}
              applicationCaptureState={applicationCaptureState}
              onSetNodeParameter={onSetNodeParameter}
              onToggleRecording={canEdit ? onToggleRecording : undefined}
              recordingBusyNodeId={recordingBusyNodeId}
              recorderStatus={recorderStatus}
              mixerInputCount={mixerInputCount}
              mixerInputList={node.kind === "mixer" ? mixerInputs(session, node.id) : undefined}
              switchSourceNames={node.kind === "inputSwitch" ? inputSwitchSourceNames(session, node.id) : undefined}
              switchDestinationNames={
                node.kind === "outputSwitch" ? outputSwitchDestinationNames(session, node.id) : undefined
              }
              duckTriggerName={
                node.kind === "duck"
                  ? (session.nodes.find((candidate) => candidate.id === node.parameters.keyNodeId)?.name ?? null)
                  : undefined
              }
              routed={node.kind === "testSignal" && testSignalHasPhysicalOutputPath(session, node.id)}
              sessionRunning={Boolean(sessionRunning)}
              sessionActionBusy={sessionActionBusy}
              testSignalPlaybackReady={testSignalPlaybackReady}
              testSignalEndpointPrepared={testSignalEndpointPrepared}
              onStartTestSignal={canEdit ? onStartTestSignal : undefined}
              onStopTestSignal={canEdit ? onStopTestSignal : undefined}
              onAudioSourceTransport={onAudioSourceTransport}
              audioSourceStates={audioSourceStates}
              onTimeShiftTransport={onTimeShiftTransport}
              timeShiftStatuses={timeShiftStatuses}
            />
            {(node.kind === "physicalInput" || node.kind === "physicalOutput") && (
              <DeviceUsersLine
                unbound={typeof node.parameters.endpointId !== "string"}
                users={deviceUsers === undefined ? "unavailable" : deviceUsers && (deviceUsers.get(node.id) ?? null)}
              />
            )}
            {node.ports
              .filter((port) => port.direction === "output")
              .map((port) => {
                const offset = portOffset(node, port);
                return EDGE_SIDES.map((side) => {
                  const handleId = edgeHandleId(port.name, side);
                  return (
                    <Handle
                      key={`output-${port.name}-${side}`}
                      type="source"
                      id={handleId}
                      position={edgeSidePosition(side)}
                      style={side === "left" || side === "right" ? { top: offset } : { left: offset }}
                      role="img"
                      aria-label={
                        side === "right"
                          ? tr("g4Canvas.portOutputAria", { name: node.name, port: port.name })
                          : tr("g4Canvas.portOutputSideAria", {
                              name: node.name,
                              port: port.name,
                              side: sideLabel(side),
                            })
                      }
                      data-debug-side={side}
                      data-debug-direction="source"
                      data-debug-handle-id={handleId}
                      onMouseDown={(event) => {
                        sourceHandleRef.current = { nodeId: node.id, handleId, side };
                        logConnectionDebug("handle-mousedown", {
                          nodeId: node.id,
                          nodeName: node.name,
                          direction: "source",
                          port: port.name,
                          side,
                          handleId,
                          clientX: event.clientX,
                          clientY: event.clientY,
                          button: event.button,
                        });
                      }}
                      onPointerDown={(event) =>
                        logConnectionDebug("handle-pointer-down", {
                          nodeId: node.id,
                          nodeName: node.name,
                          direction: "source",
                          port: port.name,
                          side,
                          handleId,
                          clientX: event.clientX,
                          clientY: event.clientY,
                          button: event.button,
                        })
                      }
                    />
                  );
                });
              })}
          </div>
        ),
      },
      className: `${highlight === node.id ? "new-tool " : ""}${layoutSize ? "has-layout-size " : ""}${nodeIssues?.[node.id] ? "has-node-issue " : ""}${node.id === DROP_PREVIEW_ID ? "flow-drop-preview " : ""}flow-node-${nodeFlowGroup(node.kind)}${node.kind === "plugin" ? " flow-node-vst" : ""}${node.kind === "testSignal" ? " flow-node-test-signal" : node.kind === "audioFile" ? " flow-node-audio-file" : node.kind === "soundboard" ? " flow-node-soundboard" : ""}`,
      // The drop preview is only a picture: no dragging, selecting or connecting.
      draggable: node.id !== DROP_PREVIEW_ID,
      selectable: node.id !== DROP_PREVIEW_ID,
      deletable: canEdit && node.id !== DROP_PREVIEW_ID,
      ...(node.id === DROP_PREVIEW_ID ? { connectable: false, zIndex: 1000, ariaHidden: true } : {}),
      style: {
        border: selectedNodeIds.includes(node.id)
          ? "2px solid var(--accent, #65d1b5)"
          : "1px solid var(--line, #40536b)",
        borderRadius: 10,
        background: "var(--panel, #162132)",
        color: "var(--text, #edf4ff)",
        minWidth: 190,
        opacity: 1,
        width: layoutSize?.width,
        // A saved height is a floor: content that grew after the size was
        // chosen (a plugin's status row, a device line) extends the card
        // instead of spilling out of it.
        minHeight: layoutSize?.height,
        "--canvas-node-width": layoutSize ? `${layoutSize.width}px` : undefined,
        "--canvas-node-min-width": layoutSize ? `${layoutSize.minWidth}px` : undefined,
      } as CSSProperties,
    };
  });

  // Connection signals and Duck trigger states are read live inside the edge
  // components (LiveCanvasContext); edge data changes only with the route.
  const edges: FlowEdge[] = session.edges.map((edge) => ({
    id: edge.id,
    source: edge.sourceNode,
    target: edge.destinationNode,
    type: "audioActions",
    data: {
      edge,
      session,
      running: graphRunning,
      enabled: edge.enabled,
      sourceSide: ownValue(edgeSides, edge.id)?.source,
      targetSide: ownValue(edgeSides, edge.id)?.target,
      bend: flowBend,
      onSetSide: setEdgeSide,
      onToggle: onToggleConnection,
      onRemove: onRemoveConnection,
      onInsert: onInsertProcessor,
      onOpenPluginPicker,
      canEdit,
    },
    deletable: canEdit && onRemoveConnection !== undefined,
    selectable: true,
  }));

  // Side-chain links: drawn, but not selectable, deletable or connectable.
  for (const duck of session.nodes) {
    const key = duck.kind === "duck" ? duck.parameters.keyNodeId : undefined;
    if (typeof key !== "string" || !key || key === duck.id || !session.nodes.some((node) => node.id === key)) continue;
    edges.push({
      id: `trigger-${duck.id}`,
      source: key,
      target: duck.id,
      type: "duckTrigger",
      data: { duck, running: graphRunning },
      selectable: false,
      deletable: false,
      focusable: false,
      reconnectable: false,
      className: "duck-trigger",
    });
  }

  return (
    <LiveCanvasProvider
      store={telemetryStore}
      diagnostics={diagnostics ?? null}
      freshMs={liveFreshWindowMs(liveRefreshIntervalMs(session.nodes.length))}
    >
      <FlowMotionProvider
        mode={flowAnimation}
        cometsPerConnection={cometsPerConnection(session.edges.length, MAX_COMETS)}
      >
        <div className="canvas-layout-actions" role="group" aria-label={tr("canvasUi.layoutActions")}>
          <span className="muted" role="status" aria-live="polite">
            {tr("canvasUi.selected", { count: selectedNodeIds.length + selectedGroupIds.length })}
          </span>
          <button
            type="button"
            className="secondary"
            disabled={!layoutHistory.past.length}
            onClick={() => restoreLayout("undo")}
          >
            {tr("canvasUi.undoLayout")}
          </button>
          <button
            type="button"
            className="secondary"
            disabled={!layoutHistory.future.length}
            onClick={() => restoreLayout("redo")}
          >
            {tr("canvasUi.redoLayout")}
          </button>
          <button type="button" className="secondary" title={tr("canvasUi.arrangeHint")} onClick={tidyLayout}>
            {tr("canvasUi.arrange")}
          </button>
          {arrangeUndo?.layoutKey === layoutKey && (
            <button type="button" className="secondary" onClick={undoArrange}>
              {tr("canvasUi.undoArrange")}
            </button>
          )}
          {toolbarActions}
          <button
            type="button"
            className="secondary"
            aria-pressed={minimapOpen}
            ref={minimapToggleRef}
            title={tr("canvasUi.mapHint")}
            onClick={() => toggleMinimap(!minimapOpen)}
          >
            {tr("canvasUi.map")}
          </button>
        </div>
        {canvasOverlay}
        <SignalFlowLegend />
        <div
          className={`session-flow-canvas${connectionCancelled ? " connection-cancelled" : ""}`}
          onPointerDownCapture={(event) => {
            if (highlight && (event.target as Element).closest(".new-tool")) setHighlight(null);
          }}
          onKeyDownCapture={(event) => {
            if (highlight && (event.target as Element).closest(".new-tool")) setHighlight(null);
          }}
          id="routing-canvas"
          aria-label={tr("canvasUi.graphLabel")}
          tabIndex={-1}
          onKeyDown={(event) => {
            if (event.defaultPrevented || event.repeat || event.altKey) return;
            const target = event.target instanceof HTMLElement ? event.target : null;
            if (
              target?.isContentEditable ||
              target?.closest("input, textarea, select, [role='dialog'], [contenteditable='true']")
            )
              return;
            const key = event.key.toLowerCase();
            if (key === "f2" && !event.ctrlKey && !event.metaKey && !event.shiftKey) {
              event.preventDefault();
              if (canEdit && selectedGroupIds.length === 0 && selectedNodeIds.length === 1)
                onRenameNode?.(selectedNodeIds[0]);
              return;
            }
            if (!(event.ctrlKey || event.metaKey)) return;
            if (key === "a" && !event.shiftKey) {
              event.preventDefault();
              if (onSelectItems)
                onSelectItems([...session.nodes.map((node) => node.id), ...groups.map((group) => group.id)]);
              else onSelectMany?.(session.nodes.map((node) => node.id));
            } else if (key === "d" && !event.shiftKey) {
              event.preventDefault();
              if (canEdit && selectedGroupIds.length === 0 && selectedNodeIds.length === 1)
                onDuplicateNode?.(selectedNodeIds[0]);
            } else if (key === "0" && !event.shiftKey) {
              event.preventDefault();
              void flowInstanceRef.current?.fitView({ padding: "12%", duration: 0 });
            } else if (key === "+" || (key === "=" && !event.shiftKey)) {
              event.preventDefault();
              void flowInstanceRef.current?.zoomIn({ duration: 0 });
            } else if (key === "-" && !event.shiftKey) {
              event.preventDefault();
              void flowInstanceRef.current?.zoomOut({ duration: 0 });
            }
          }}
          data-connection-mode={connectionHandleMode}
          onDragOver={(event) => {
            if (!canEdit) return;
            event.preventDefault();
            event.dataTransfer.dropEffect = "copy";
            const kind = draggedLibraryKind(event.dataTransfer, DRAGGABLE_KINDS);
            if (!kind) return;
            setLibraryDragOverCanvas(true);
            const position = dropFlowPosition(
              event.clientX,
              event.clientY,
              event.currentTarget.getBoundingClientRect(),
            );
            setDropPreview((current) =>
              current &&
              current.kind === kind &&
              Math.abs(current.position.x - position.x) < 1 &&
              Math.abs(current.position.y - position.y) < 1
                ? current
                : { kind, position },
            );
          }}
          onDragLeave={(event) => {
            if (event.relatedTarget instanceof globalThis.Node && event.currentTarget.contains(event.relatedTarget))
              return;
            setDropPreview(null);
            setLibraryDragOverCanvas(false);
          }}
          onDrop={(event) => {
            const kind = readLibraryDropKind(event.dataTransfer);
            const plugin = kind === PLUGIN_DRAG_KIND ? draggedPluginEntry() : null;
            event.preventDefault();
            const position = dropFlowPosition(
              event.clientX,
              event.clientY,
              event.currentTarget.getBoundingClientRect(),
            );
            setDropPreview(null);
            endLibraryDrag();
            skipNextFitRef.current = true;
            requestAnimationFrame(() =>
              requestAnimationFrame(() => {
                skipNextFitRef.current = false;
              }),
            );
            if (plugin) {
              const nodeId = onAddPluginNode?.(plugin);
              if (nodeId) {
                const next = { ...positionsRef.current, [nodeId]: position };
                positionsRef.current = next;
                setPositions(next);
                writeLayout(optionalLocalStorage(), layoutKey, next);
              }
            } else if (isLibraryNodeKind(kind)) {
              if (onAddLibraryNode) addLibraryNode(kind, position);
              else routeLibraryDrop(kind, position);
            } else if (isVirtualBusKind(kind)) {
              if (onAddVirtualBusNode)
                addVirtualBusNode(kind === "virtualRenderSource" ? "renderSource" : "captureSink", position);
              else routeLibraryDrop(kind, position);
            }
          }}
        >
          <div className="canvas-library" aria-label={tr("g4Canvas.libraryAria")}>
            <strong>{tr("g4Canvas.dragOrSelect")}</strong>
            {FLOW_GROUPS.map((group) => {
              const entries = applyCableAvailability(libraryEntries, cableStatus)
                .filter(
                  (entry) => entry.flow === group && (entry.kind !== undefined || entry.virtualKind !== undefined),
                )
                .sort((left, right) => left.label.localeCompare(right.label));
              if (entries.length === 0) return null;
              return (
                <div key={group} className={`canvas-library-group canvas-library-group-${group}`}>
                  <span className="canvas-library-group-label">{tr(FLOW_GROUP_KEYS[group])}</span>
                  {entries.map((entry) => libraryButton(entry))}
                  {group === "input" && (
                    <button
                      type="button"
                      className="canvas-library-item"
                      disabled={!canEdit}
                      onClick={() => onOpenApplicationPicker?.()}
                    >
                      <span className="canvas-library-item-icon" aria-hidden="true">
                        <Icon name={NODE_KIND_ICONS.applicationCapture} size={14} />
                      </span>
                      <span>{tr("g4Canvas.applicationItem")}</span>
                    </button>
                  )}
                  {group === "tool" && (
                    <button
                      type="button"
                      className="canvas-library-item"
                      disabled={!canEdit}
                      onClick={() => onOpenPluginPicker?.()}
                    >
                      <span className="canvas-library-item-icon" aria-hidden="true">
                        <Icon name={NODE_KIND_ICONS.plugin} size={14} />
                      </span>
                      <span>{tr("g4Canvas.pluginItem")}</span>
                    </button>
                  )}
                </div>
              );
            })}
          </div>
          <ReactFlow
            nodes={[
              ...groups.map((group) => ({
                id: group.id,
                type: "visualGroup",
                position: { x: group.x, y: group.y },
                width: group.width,
                height: group.height,
                measured: measured[group.id],
                style: { width: group.width, height: group.height },
                selected: selectedGroupIds.includes(group.id),
                data: {
                  group,
                  movementBlocked: movementLocked(group.id, geometryItems, geometryOwners),
                  onResizeStart: () => {
                    resizingGroupRef.current = group.id;
                    resizeStartRef.current = geometryItems.map((item) => ({ ...item }));
                    beforeGestureRef.current = captureLayout();
                  },
                  onResizeEnd: () => {
                    resizingGroupRef.current = null;
                    resizeStartRef.current = null;
                    rememberGesture();
                  },
                },
                zIndex: -1,
                className: `visual-group-node${group.locked ? " is-locked" : ""}`,
                connectable: false,
                draggable: !movementLocked(group.id, geometryItems, geometryOwners),
                deletable: !group.locked,
              })),
              ...nodes,
            ]}
            edges={edges}
            onNodesChange={(changes) => {
              setMeasured((current) => {
                let next = current;
                for (const change of changes) {
                  if (change.type !== "dimensions" || !change.dimensions) continue;
                  const { width, height } = change.dimensions;
                  if (
                    !groups.some((group) => group.id === change.id) &&
                    !Object.hasOwn(nodeSizes, change.id) &&
                    width > 0 &&
                    height > 0
                  )
                    naturalSizesRef.current[change.id] ??= { width, height };
                  if (current[change.id]?.width === width && current[change.id]?.height === height) continue;
                  if (next === current) next = { ...current };
                  next[change.id] = { width, height };
                }
                return next;
              });
              const moved = new Map<string, { x: number; y: number }>();
              const resized = new Map<string, { width: number; height: number }>();
              for (const change of changes) {
                if (change.type === "position" && change.position) {
                  // A cancelled drag keeps following the pointer inside React Flow; ignore it.
                  if (!dragCancelledRef.current) moved.set(change.id, change.position);
                }
                if (change.type === "dimensions" && change.dimensions && change.resizing)
                  resized.set(change.id, change.dimensions);
              }
              if (moved.size || resized.size) {
                const drag = dragSnapshotRef.current;
                if (resizingGroupRef.current || resized.size) {
                  const items = geometryItems.map((item) =>
                    item.locked ? item : { ...item, ...moved.get(item.id), ...resized.get(item.id) },
                  );
                  const activeGroup = resizingGroupRef.current;
                  commitGeometry(
                    activeGroup && resizeStartRef.current && selectedGroupIds.includes(activeGroup)
                      ? resizeGroupsTogether(items, resizeStartRef.current, activeGroup, selectedGroupIds)
                      : items,
                  );
                } else if (drag?.sessionId === session.id) {
                  for (const [id, point] of moved) drag.targets.set(id, point);
                  commitGeometry(moveCanvasItems(drag.items, drag.targets));
                } else {
                  const next = moveCanvasItems(geometryItems, moved);
                  if (geometryChanged(geometryItems, next)) beforeGestureRef.current = captureLayout();
                  commitGeometry(next, true);
                }
              }
              const selection = changes.getByType("select");
              if (selection.length) {
                const selected = new Set([...selectedNodeIds, ...selectedGroupIds]);
                for (const change of selection)
                  if (change.type === "select") {
                    if (change.selected) selected.add(change.id);
                    else selected.delete(change.id);
                  }
                if (onSelectItems) onSelectItems([...selected]);
                else onSelectMany?.([...selected].filter((id) => session.nodes.some((node) => node.id === id)));
              }
            }}
            nodeTypes={NODE_TYPES}
            elevateNodesOnSelect={false}
            onInit={(instance) => {
              flowInstanceRef.current = instance;
              if (session.nodes.length > 0 && !initialFitDoneRef.current) {
                initialFitDoneRef.current = true;
                globalThis.requestAnimationFrame(() => openRouteView(instance, 0));
              }
            }}
            nodesConnectable={canEdit}
            deleteKeyCode={["Backspace", "Delete"]}
            nodesDraggable
            snapToGrid
            snapGrid={CANVAS_SNAP}
            selectionOnDrag
            multiSelectionKeyCode={["Control", "Meta", "Shift"]}
            onNodeClick={(event, node) => {
              if (event.ctrlKey || event.metaKey || event.shiftKey) return;
              if (node.type === "visualGroup") onSelectGroup?.(node.id);
              else {
                onSelectGroup?.("");
                onSelect(node.id);
              }
            }}
            onNodeContextMenu={(event, node) => {
              event.preventDefault();
              if (node.type === "visualGroup") return;
              contextMenuOriginRef.current =
                event.target instanceof Element ? event.target.closest<HTMLElement>(".react-flow__node") : null;
              onSelectGroup?.("");
              onSelect(node.id);
              const point = canvasPoint(event.clientX, event.clientY);
              setContextMenu({
                kind: "node",
                nodeId: node.id,
                ...point,
                flowPosition:
                  flowInstanceRef.current?.screenToFlowPosition({ x: event.clientX, y: event.clientY }) ??
                  node.position,
              });
            }}
            onPaneContextMenu={(event) => {
              event.preventDefault();
              contextMenuOriginRef.current =
                event.target instanceof Element ? event.target.closest<HTMLElement>(".session-flow-canvas") : null;
              const point = canvasPoint(event.clientX, event.clientY);
              setContextMenu({
                kind: "pane",
                ...point,
                flowPosition:
                  flowInstanceRef.current?.screenToFlowPosition({ x: event.clientX, y: event.clientY }) ??
                  nextNodePosition(),
              });
            }}
            onMouseDownCapture={captureConnectionHandle}
            onPointerDownCapture={captureConnectionHandle}
            onConnectStart={(event, params) => {
              connectionCancelledRef.current = false;
              setConnectionCancelled(false);
              sourceHandleRef.current = null;
              targetHandleRef.current = null;
              pendingConnectionRef.current = null;
              setConnectionHandleMode(params.handleType === "target" ? "from-input" : "from-output");
              captureConnectionHandle(event);
              logConnectionDebug("react-flow-connect-start", {
                handleType: params.handleType,
                nodeId: params.nodeId,
                handleId: params.handleId,
                capturedSource: sourceHandleRef.current,
                capturedTarget: targetHandleRef.current,
              });
            }}
            onConnectEnd={(event, connectionState) => {
              const clientX = "clientX" in event ? event.clientX : undefined;
              const clientY = "clientY" in event ? event.clientY : undefined;
              captureConnectionHandle(event);
              const cancelled = connectionCancelledRef.current;
              const pending = cancelled ? null : pendingConnectionRef.current;
              if (
                pending &&
                connectionState.fromNode &&
                connectionState.toNode &&
                connectionState.fromHandle &&
                connectionState.toHandle
              ) {
                const targetNode = session.nodes.find((node) => node.id === pending.connection.target);
                let rawTargetHandle =
                  pending.rawTargetHandle ??
                  (targetHandleRef.current?.nodeId === pending.connection.target
                    ? targetHandleRef.current.handleId
                    : null);
                if (
                  !rawTargetHandle &&
                  targetNode &&
                  clientX !== undefined &&
                  clientY !== undefined &&
                  typeof document !== "undefined"
                ) {
                  const nodeElement = Array.from(document.querySelectorAll<HTMLElement>(".react-flow__node")).find(
                    (element) => element.dataset.id === targetNode.id,
                  );
                  const bounds = nodeElement?.getBoundingClientRect();
                  if (bounds) {
                    const distances: Record<EdgeSide, number> = {
                      left: Math.abs(clientX - bounds.left),
                      right: Math.abs(clientX - bounds.right),
                      top: Math.abs(clientY - bounds.top),
                      bottom: Math.abs(clientY - bounds.bottom),
                    };
                    const side = EDGE_SIDES.reduce(
                      (closest, candidate) => (distances[candidate] < distances[closest] ? candidate : closest),
                      "left" as EdgeSide,
                    );
                    const port = targetNode.ports.find((candidate) => candidate.direction === "input")?.name;
                    if (port) {
                      rawTargetHandle = edgeHandleId(port, side);
                      targetHandleRef.current = { nodeId: targetNode.id, handleId: rawTargetHandle, side };
                    }
                  }
                }
                const target = logicalPortHandle(rawTargetHandle);
                const finalConnection = { ...pending.connection, targetHandle: target.port };
                const edgeId = onConnect(finalConnection);
                logConnectionDebug("draft-connect-result", {
                  edgeId,
                  normalizedSourceHandle: finalConnection.sourceHandle,
                  normalizedTargetHandle: finalConnection.targetHandle,
                  sourceSide: pending.sourceSide,
                  targetSide: target.side,
                });
                if (edgeId) {
                  if (pending.sourceSide) setEdgeSide(edgeId, "source", pending.sourceSide, false);
                  if (target.side) setEdgeSide(edgeId, "target", target.side, false);
                }
              } else if (
                !cancelled &&
                !pending &&
                connectionState.fromHandle &&
                connectionState.toHandle &&
                connectionState.fromHandle.type === connectionState.toHandle.type
              ) {
                onConnectionRejected?.(
                  say(
                    connectionState.fromHandle.type === "target"
                      ? "g4Canvas.rejectFromTarget"
                      : "g4Canvas.rejectFromSource",
                  ),
                );
              }
              pendingConnectionRef.current = null;
              sourceHandleRef.current = null;
              targetHandleRef.current = null;
              setConnectionHandleMode(IDLE_CONNECTION_MODE);
              connectionCancelledRef.current = false;
              setConnectionCancelled(false);
              logConnectionDebug("react-flow-connect-end", {
                inProgress: "inProgress" in connectionState ? connectionState.inProgress : false,
                fromNode: connectionState.fromNode?.id,
                fromHandle: connectionState.fromHandle?.id,
                toNode: connectionState.toNode?.id,
                toHandle: connectionState.toHandle?.id,
                toPosition: connectionState.toPosition,
              });
            }}
            onConnect={
              canEdit
                ? (connection) => {
                    const rawSourceHandle =
                      connection.sourceHandle ??
                      (sourceHandleRef.current?.nodeId === connection.source ? sourceHandleRef.current.handleId : null);
                    const rawTargetHandle =
                      connection.targetHandle ??
                      (targetHandleRef.current?.nodeId === connection.target ? targetHandleRef.current.handleId : null);
                    logConnectionDebug("react-flow-connect", {
                      source: connection.source,
                      sourceHandle: connection.sourceHandle,
                      recoveredSourceHandle: rawSourceHandle,
                      target: connection.target,
                      targetHandle: connection.targetHandle,
                      recoveredTargetHandle: rawTargetHandle,
                    });
                    const source = logicalPortHandle(rawSourceHandle);
                    const target = logicalPortHandle(rawTargetHandle);
                    pendingConnectionRef.current = {
                      connection: { ...connection, sourceHandle: source.port, targetHandle: target.port },
                      sourceSide: source.side,
                      targetSide: target.side,
                      rawTargetHandle,
                    };
                  }
                : undefined
            }
            edgeTypes={edgeTypes}
            minZoom={0.2}
            onEdgesDelete={
              canEdit && onRemoveConnection
                ? (deleted) => {
                    for (const edgeId of deletedConnectionIds(deleted)) onRemoveConnection(edgeId);
                  }
                : undefined
            }
            onNodesDelete={
              canEdit
                ? (deleted) => {
                    for (const nodeId of deletedNodeIds(deleted)) {
                      if (groups.some((g) => g.id === nodeId)) {
                        if (!groups.find((group) => group.id === nodeId)?.locked) onRemoveGroup?.(nodeId);
                        continue;
                      }
                      if (onRemoveNode) onRemoveNode(nodeId);
                      else globalThis.dispatchEvent(new CustomEvent("audiorouter:remove-node", { detail: { nodeId } }));
                    }
                  }
                : undefined
            }
            onNodeDragStart={() => {
              dragCancelledRef.current = false;
              beforeGestureRef.current = captureLayout();
              dragSnapshotRef.current = {
                sessionId: session.id,
                items: geometryItems.map((item) => ({ ...item })),
                targets: new Map(),
              };
            }}
            onNodeDrag={(_event, node, dragged) => {
              const single = dragged.length === 1 && node.type !== "visualGroup";
              const size = geometryItems.find((item) => item.id === node.id);
              const next =
                single && size
                  ? canvasGuides(
                      {
                        id: node.id,
                        name: "",
                        x: node.position.x,
                        y: node.position.y,
                        width: size.width,
                        height: size.height,
                      },
                      session.nodes.flatMap((other) => {
                        const rect = geometryItems.find((item) => item.id === other.id);
                        return rect ? [{ ...rect, name: other.name }] : [];
                      }),
                    )
                  : NO_GUIDES;
              // A drag fires for every pointer move; only a changed result re-renders the canvas.
              setGuides((current) => (JSON.stringify(current) === JSON.stringify(next) ? current : next));
            }}
            onNodeDragStop={() => {
              setGuides(NO_GUIDES);
              if (dragCancelledRef.current) {
                dragCancelledRef.current = false;
                beforeGestureRef.current = null;
              } else rememberGesture();
              dragSnapshotRef.current = null;
              writeLayout(optionalLocalStorage(), layoutKey, positionsRef.current);
            }}
            proOptions={{ hideAttribution: true }}
          >
            <CanvasConnectorMeasurements
              key={`${session.id}:${session.revision}`}
              sessionId={session.id}
              revision={session.revision}
              geometryKey={JSON.stringify(
                session.nodes.map((node) => ({
                  id: node.id,
                  source: node.ports
                    .filter((port) => port.direction === "output")
                    .flatMap((port) => EDGE_SIDES.map((side) => edgeHandleId(port.name, side))),
                  target: node.ports
                    .filter((port) => port.direction === "input")
                    .flatMap((port) => EDGE_SIDES.map((side) => edgeHandleId(port.name, side))),
                })),
              )}
            />
            <Background gap={24} size={1} color="#2e4057" />
            <Controls showInteractive={false} />
            {minimapOpen && (
              <>
                <MiniMap
                  position="top-right"
                  ariaLabel={tr("g4Canvas.mapAria")}
                  pannable
                  zoomable
                  className="canvas-minimap"
                  nodeBorderRadius={6}
                  nodeColor={(item) => {
                    if (item.type === "visualGroup") return "transparent";
                    if (item.dragging) return "var(--signal)";
                    const kind = session.nodes.find((candidate) => candidate.id === item.id)?.kind;
                    if (!kind) return "var(--text-soft)";
                    const family = nodeFlowGroup(kind);
                    return family === "input"
                      ? "var(--cyan)"
                      : family === "output"
                        ? "var(--good)"
                        : "var(--text-soft)";
                  }}
                  onClick={(_event, position) => {
                    const flow = flowInstanceRef.current;
                    flow?.setCenter(position.x, position.y, { zoom: flow.getZoom() });
                  }}
                />
                <Panel position="top-right" className="canvas-minimap-close-panel">
                  <button
                    type="button"
                    className="canvas-minimap-close"
                    aria-label={tr("g4Canvas.closeMap")}
                    title={tr("g4Canvas.closeMap")}
                    onClick={() => toggleMinimap(false)}
                  >
                    <Icon name="x" size={14} />
                  </button>
                </Panel>
              </>
            )}
            <ViewportPortal>
              {guides.lines.map((line) => (
                <div
                  key={`${line.axis}${line.at}`}
                  className={`canvas-guide is-${line.axis}`}
                  style={
                    line.axis === "x"
                      ? { left: line.at, top: line.from, height: line.to - line.from }
                      : { top: line.at, left: line.from, width: line.to - line.from }
                  }
                />
              ))}
            </ViewportPortal>
            {guides.names.length > 0 && (
              <Panel position="top-center" className="canvas-guide-label">
                <span role="status">{guideLabel(guides.names)}</span>
              </Panel>
            )}
          </ReactFlow>
          {contextMenu && (
            <CanvasContextMenu
              x={contextMenu.x}
              y={contextMenu.y}
              label={tr(contextMenu.kind === "node" ? "g4Canvas.toolActions" : "g4Canvas.canvasActions")}
              onClose={closeContextMenu}
            >
              {contextMenu.kind === "node"
                ? (() => {
                    const id = contextMenu.nodeId;
                    const menuNode = session.nodes.find((node) => node.id === id);
                    const close = () => closeContextMenu();
                    const remove = () => {
                      if (onRemoveNode) onRemoveNode(id);
                      else
                        globalThis.dispatchEvent(
                          new CustomEvent("audiorouter:remove-node", { detail: { nodeId: id } }),
                        );
                    };
                    return (
                      <>
                        <button
                          type="button"
                          role="menuitem"
                          autoFocus
                          onClick={() => {
                            onCopyNode?.(id);
                            close();
                          }}
                        >
                          {tr("g4Canvas.copyTool")}
                          <span className="canvas-context-shortcut" aria-hidden="true">
                            Ctrl C
                          </span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          disabled={!canEdit}
                          onClick={() => {
                            onDuplicateNode?.(id);
                            close();
                          }}
                        >
                          {tr("g4Canvas.menuDuplicate")}
                          <span className="canvas-context-shortcut" aria-hidden="true">
                            Ctrl D
                          </span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          disabled={!canEdit}
                          onClick={() => {
                            onRenameNode?.(id);
                            close();
                          }}
                        >
                          {tr("g4Canvas.menuRename")}
                          <span className="canvas-context-shortcut" aria-hidden="true">
                            F2
                          </span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          disabled={!canEdit}
                          onClick={() => {
                            remove();
                            close();
                          }}
                        >
                          {tr("g4Canvas.menuDelete")}
                          <span className="canvas-context-shortcut" aria-hidden="true">
                            Del
                          </span>
                        </button>
                        {menuNode && onChangeNodeFlag && (
                          <>
                            <div className="canvas-context-separator" role="separator" />
                            {(["bypass", "enabled"] as const).map((flag) => (
                              <button
                                key={flag}
                                type="button"
                                role="menuitemcheckbox"
                                aria-checked={menuNode[flag]}
                                disabled={!canEdit || nodeFlagsDisabled}
                                onClick={() => {
                                  onChangeNodeFlag(id, flag, !menuNode[flag]);
                                  close();
                                }}
                              >
                                {tr(`toolProperties.${flag}`)}
                                <span className="canvas-context-check" aria-hidden="true">
                                  {menuNode[flag] ? "✓" : ""}
                                </span>
                              </button>
                            ))}
                          </>
                        )}
                      </>
                    );
                  })()
                : (() => {
                    const close = () => closeContextMenu();
                    return (
                      <>
                        <button
                          type="button"
                          role="menuitem"
                          autoFocus
                          disabled={!canEdit || !canPasteNode}
                          onClick={() => pasteNode(contextMenu.flowPosition, contextMenu)}
                        >
                          {tr("g4Canvas.pasteTool")}
                          <span className="canvas-context-shortcut" aria-hidden="true">
                            Ctrl V
                          </span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          onClick={() => {
                            if (onSelectItems)
                              onSelectItems([...session.nodes.map((node) => node.id), ...groups.map((g) => g.id)]);
                            else onSelectMany?.(session.nodes.map((node) => node.id));
                            close();
                          }}
                        >
                          {tr("g4Canvas.menuSelectAll")}
                          <span className="canvas-context-shortcut" aria-hidden="true">
                            Ctrl A
                          </span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          onClick={() => {
                            void flowInstanceRef.current?.fitView({ padding: "12%", duration: 0 });
                            close();
                          }}
                        >
                          {tr("g4Canvas.menuFit")}
                          <span className="canvas-context-shortcut" aria-hidden="true">
                            Ctrl 0
                          </span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          disabled={session.nodes.length === 0}
                          onClick={() => {
                            tidyLayout();
                            close();
                          }}
                        >
                          {tr("g4Canvas.menuArrange")}
                        </button>
                      </>
                    );
                  })()}
            </CanvasContextMenu>
          )}
        </div>
      </FlowMotionProvider>
    </LiveCanvasProvider>
  );
}
import { useLanguage, useMessages } from "./i18n/useMessages";
import { i18n, tx } from "./i18n";
import type { MessageKey } from "./i18n/generated/messageKeys";

const FLOW_GROUP_KEYS = {
  input: "g4Canvas.flowInputs",
  tool: "g4Canvas.flowTools",
  output: "g4Canvas.flowOutputs",
} as const satisfies Record<(typeof FLOW_GROUPS)[number], MessageKey>;

const SIDE_KEYS = {
  left: "g4Canvas.sideLeft",
  right: "g4Canvas.sideRight",
  top: "g4Canvas.sideTop",
  bottom: "g4Canvas.sideBottom",
} as const satisfies Record<EdgeSide, MessageKey>;

function sideLabel(side: EdgeSide): string {
  return tx(SIDE_KEYS[side]);
}
