// Generated contract surface for the shared AudioRouter JSON-RPC API.
// Keep this file aligned with crates/domain and crates/protocol; UI/CLI/MCP
// adapters must use these shapes rather than private request paths.

export type EntityId = string;

export type NodeKind =
  | "physicalInput"
  | "applicationCapture"
  | "endpointLoopback"
  | "physicalOutput"
  | "virtualRenderSource"
  | "virtualCaptureSink"
  | "testSignal"
  | "mixer"
  | "gain"
  | "mute"
  | "meter"
  | "parametricEq"
  | "compressor"
  | "gate"
  | "limiter"
  | "delay"
  | "graphicEq"
  | "pitch"
  | "recorder"
  | "plugin"
  | "audioFile"
  | "soundboard"
  | "instrument"
  | "volume"
  | "bassTreble"
  | "dehum"
  | "declick"
  | "inputSwitch"
  | "outputSwitch"
  | "denoise"
  | "speechDenoise"
  | "firFilter"
  | "spectralGate"
  | "timeShift"
  | "networkSend"
  | "networkReceive"
  | "duck"
  | "funVoiceChanger";

export type PortDirection = "input" | "output";

export interface Port {
  name: string;
  direction: PortDirection;
  channels: 1 | 2;
}

export interface Node {
  id: EntityId;
  kind: NodeKind;
  typeVersion: 1;
  name: string;
  enabled: boolean;
  bypass: boolean;
  parameters: Record<string, boolean | number | string>;
  ports: Port[];
}

export interface Edge {
  id: EntityId;
  sourceNode: EntityId;
  sourcePort: string;
  destinationNode: EntityId;
  destinationPort: string;
  matrix: number[];
  enabled: boolean;
}

export interface Session {
  id: EntityId;
  name: string;
  schemaVersion: 1;
  revision: number;
  nodes: Node[];
  edges: Edge[];
}

export interface SessionListPage {
  items: Session[];
  nextCursor: EntityId | null;
}

export interface RoutePath {
  nodes: EntityId[];
  edges: EntityId[];
  channelMaps: number[][];
  latencySamples: number;
}

export interface RouteInspection {
  destinationNode: EntityId;
  reachable: boolean;
  complete: boolean;
  paths: RoutePath[];
}

export interface PluginScanEntry {
  path: string;
  identity: {
    path: string;
    binaryPath: string;
    format: "vst3" | "vst2" | "unknown";
    architecture: "x64" | "x86" | "arm64" | "unknown";
    fileBytes: number;
    sha256: string;
    vendor: string | null;
    version: string | null;
    classIds: string[];
    /** Present after an isolated discovery scan; unknown means discovery did not verify a role. */
    role?: "effect" | "instrument" | "mixed" | "vst2Shell" | "unknown";
    /** Exact audio classes of a scanned VST3 module, including both roles for a mixed module. */
    classes?: { id: string; name: string; role: "effect" | "instrument" }[];
    shellEffects?: { id: string; name: string }[];
    compatibility:
      | "supportedVst3X64"
      | "supportedVst2X64Gated"
      | "supportedVst3X86"
      | "supportedVst2X86"
      | "unsupportedFormat";
    /** Legacy binary-wide flag; use role and classes when present. Inspect alone reports only a passive hint. */
    instrument: boolean;
  } | null;
  error: string | null;
  errorCode:
    | "outsideConfiguredRoot"
    | "unsupportedExtension"
    | "missing"
    | "tooLarge"
    | "notPe"
    | "unsupportedArchitecture"
    | "cancelled"
    | "deadlineExceeded"
    | "roleDiscoveryFailed"
    | "roleDiscoveryQuarantined"
    | "io"
    | null;
}

export interface PluginScanResult {
  directory: string;
  entries: PluginScanEntry[];
}

export interface PluginParameterDescriptor {
  parameterId: number;
  title: string;
  defaultValue: number;
  minimum: number;
  maximum: number;
}

export interface PluginParametersResult {
  path: string;
  sha256: string;
  format: "vst3" | "vst2";
  parameters: PluginParameterDescriptor[];
}

export interface GraphPlanResult {
  planId: EntityId;
  baseRevision: number;
  expiresInMs: number;
  diff: unknown[];
  affectedDestinations: string[];
  warnings: string[];
  requiredScopes: string[];
  timing?: { planMicros: number };
}

export interface GraphCommitTiming {
  commitMicros: number;
  prepareMicros?: number | null;
  swapMicros?: number | null;
  pluginStarts?: number | null;
}

export interface GraphCommitResult {
  sessionId: EntityId;
  revision: number;
  idempotentReplay?: boolean;
  activation?:
    | { state: "pending"; runtime: "fake"; timing?: GraphCommitTiming }
    | { state: "running"; generation: number; runtime: "fake" | "native"; timing?: GraphCommitTiming; native?: { state: "applied"; adapter: string; warning?: string } | { state: "restarted"; adapter: string; reason: string } | { state: "restartRequired"; reason: string } | null };
}

export interface OperationCompleted {
  operationId: EntityId;
  operation: string;
  status: "completed";
  durable: boolean;
  revision: number;
  createdAt: number | null;
  result: Record<string, unknown>;
}

export interface OperationUnknown {
  operationId: EntityId;
  status: "unknown";
  durable: false;
}

export interface OperationCancelled {
  operationId: EntityId;
  status: "completed";
  cancelled: false;
  reason: "alreadyCompleted";
}

export type RecordingState = "armed" | "recording" | "paused" | "completed" | "failed";

export interface RecordingMetadata {
  title: string | null;
  artist: string | null;
  comment: string | null;
  dither: boolean;
  conversion: string;
}

export interface RecordingRow extends RecordingMetadata {
  id: EntityId;
  sessionId: EntityId;
  recorderId: EntityId;
  path: string;
  format: "wav" | "flac";
  channels: 1 | 2;
  sampleRate: 44100 | 48000;
  frames: number;
  fileBytes: number;
  startTime: string;
  state: RecordingState;
  missing: boolean;
}

/** Result of a task-shaped edit (nodes.*, connections.*): saved and applied live. */
export interface SimpleEditResult {
  sessionId: EntityId;
  nodeId?: EntityId;
  name?: string;
  revision: number | null;
  activation: unknown;
  [key: string]: unknown;
}

export interface NodeCatalogEntry {
  kind: NodeKind;
  name: string;
  description: string;
  inputs: string[];
  outputs: string[];
  parameters: unknown[];
}

export interface SessionSummary {
  sessionId: EntityId;
  name: string;
  revision: number;
  playing: boolean;
  privacyMuted: boolean;
  nodes: Array<{ id: EntityId; name: string; kind: NodeKind; enabled: boolean; bypass: boolean; settings: Record<string, string> }>;
  connections: Array<{ id: EntityId; from: string; to: string; fromOutput: string; toInput: string; enabled: boolean }>;
}

/** One-click recording on a Recorder node (Record button, StreamDeck, MCP). */
export interface NodeRecordingResult {
  sessionId?: EntityId | null;
  nodeId: EntityId;
  state:
    | "idle"
    | "armed"
    | "recording"
    | "paused"
    | "stopping"
    | "completed"
    | "failed"
    | "mismatch";
  format?: "wavPcm16" | "wavPcm24" | "wavFloat32" | "flac16" | "flac24" | "mp3";
  path?: string | null;
  splitMinutes?: number;
  alreadyRecording?: boolean;
  /** Set when a take stopped early: why, in plain words (the file is kept). */
  reason?: string;
  /** The take a guarded Stop named, and the take that currently owns the node. */
  expectedRecorderId?: EntityId;
  recorderId?: EntityId | null;
  /** Files kept for this take. */
  paths?: string[];
  parts?: Array<{ index: number; startFrame: number; endFrame: number | null }>;
  pauses?: Array<{ startFrame: number; endFrame: number | null }>;
  lastFrame?: number | null;
}

export interface RecorderLifecycleResult {
  sessionId: EntityId;
  state: "idle" | "armed" | "recording" | "paused" | "stopping" | "completed" | "failed";
  parts: Array<{ index: number; startFrame: number; endFrame?: number | null }>;
  pauses: Array<{ startFrame: number; endFrame: number }>;
  lastFrame?: number | null;
}

export type RecorderFileFormat = "wavPcm16" | "wavPcm24" | "wavFloat32" | "flac16" | "flac24" | "mp3";

export interface RecorderCreateResult {
  sessionId: EntityId;
  nodeId?: EntityId | null;
  recorderId: EntityId;
  format: RecorderFileFormat;
  path: string;
  state: "idle";
  armed: false;
}

export interface TemporaryAudioImportResult {
  mediaId: EntityId;
  fileName: "Temporary voice take.wav";
  format: "wav";
  durationMs: number;
  channels: 1 | 2;
  sampleRateHz: number;
  expiresAt: number;
  sourceRemoved: true;
}

export interface RecordingListPage {
  items: RecordingRow[];
  nextCursor: string | null;
}

export interface DeviceInfo {
  id: string;
  name: string;
  direction: "capture" | "render";
  state: "active";
  defaultRoles: Array<"console" | "multimedia" | "communications">;
  format: {
    sampleRateHz: number;
    channels: number;
    bitsPerSample: number;
    formatTag: number;
    /** True only when the endpoint mix format is IEEE float32. */
    isFloat32?: boolean;
    bytesPerFrame: number;
  };
  periods: {
    default100ns: number;
    minimum100ns: number;
  };
}

export interface NativeEndpointPrepareResult {
  sessionId: EntityId;
  state: "configured-stopped";
  captureEndpointId: string;
  renderEndpointId: string;
}

export interface NativeOutputFanoutPrepareResult {
  sessionId: EntityId;
  generation: number;
  state: "configured-stopped";
  renderEndpointIds: string[];
  outputCount: number;
}

export type NativeMultiInputSourceBinding =
  | { kind: "physical"; endpointId: string }
  | { kind: "generated" }
  | {
      kind: "application";
      processId: number;
      executable: string;
      executablePath: string | null;
      creationTime100ns: string;
      mode: "include" | "exclude";
    };

export interface NativeMultiInputPreparedSource {
  kind: "physical" | "application" | "generated";
  endpointId?: string;
  processId?: number;
  executable?: string;
}

export interface NativeMultiInputPrepareResult {
  sessionId: EntityId;
  generation: number;
  state: "configured-stopped";
  sources: NativeMultiInputPreparedSource[];
  sourceNodeIds: EntityId[];
  branchNodeIds: EntityId[];
  /** Paths left out while the rest plays (`skippedPath`); absent when none. */
  notes?: RefusalReason[];
}

/** Every independent path of a session, prepared from the devices stored on its nodes. */
export interface NativePathsPrepareResult {
  sessionId: EntityId;
  /** The state of the prepared worker, or "not-prepared" when a `candidate` needs the multi-path worker. */
  state: "configured-stopped" | "not-prepared";
  /**
   * The worker the backend chose for the route: "endpoint" (one microphone to one output through a straight
   * chain), "cable" (one Cable input to one Cable output) or "paths" (everything else). The choice is made in the
   * backend, once, for the desktop, REST and MCP.
   */
  worker: "paths" | "endpoint" | "cable";
  /** False only for a `candidate` that cannot be previewed: save the route, then press Play. */
  prepared: boolean;
  generation?: number;
  pathCount?: number;
  /** Source nodes in native input order, path by path. */
  sourceNodeIds?: EntityId[];
  /** Output nodes in native output order, physical outputs first. Empty when all outputs are off or unavailable and bypassed. */
  branchNodeIds?: EntityId[];
  /** Exact render endpoints of the physical outputs, in branch order. */
  renderEndpointIds?: string[];
  /** A cable route only: the cables it joins. */
  adapter?: "cable-route";
  renderBus?: string;
  captureBus?: string;
  /** Paths left out while the rest plays (`skippedPath`); absent when none. */
  notes?: RefusalReason[];
}

export interface NativeBridgePrepareResult {
  busId: EntityId;
  generation: number;
  state: "configured-stopped";
  directions: ["renderSource", "captureSink"];
}

export interface NativeBridgeDetachResult {
  busId: EntityId;
  state: "detached";
}

export interface NativeBridgeHeartbeatResult {
  state: "healthy";
  bindings: number;
}

export type NativeEndpointRebindResult = NativeEndpointPrepareResult;

export interface NativeEndpointDetachResult {
  sessionId: EntityId;
  state: "detached";
}

export interface NativeDuplexDetachResult {
  sessionId: EntityId;
  state: "detached";
}

export interface NativeApplicationPrepareResult {
  sessionId: EntityId;
  state: "configured-stopped";
  processId: number;
  executable: string;
  executablePath: string | null;
  creationTime100ns: string;
  mode: "include" | "exclude";
  renderEndpointId: string;
}

/** Counters of a Network Send or Network Receive node (UDP LAN streaming). */
export interface NetworkNodeTelemetry {
  direction: "send" | "receive";
  sentPackets?: number;
  /** Quanta not sent because the send queue was full. */
  droppedPackets?: number;
  sendErrors?: number;
  receivedPackets?: number;
  /** Missing packets replaced with silence. */
  lostPackets?: number;
  /** Duplicate or reordered packets that arrived too late. */
  latePackets?: number;
  /** Datagrams from another address or not AudioRouter audio. */
  rejectedDatagrams?: number;
  /** Latest address that sent AudioRouter audio but is not the configured sender. */
  rejectedFrom?: string;
  /** Receive: this computer's address toward the sender; the sender must target it. */
  thisAddress?: string;
  /** Send: the address the audio leaves from; the receiver must accept it. */
  localAddress?: string;
  /** Send: Windows socket error of the latest failed send (10054: port closed there). */
  lastErrorCode?: number;
  /** Times the receive buffer ran empty (audible gaps). */
  underruns?: number;
  overflowPackets?: number;
  /** Audio buffered ahead of playout. */
  bufferedMs?: number;
  /** The node has a pairing key: every datagram is tagged / must be tagged with it. */
  paired?: boolean;
  /** Receive: datagrams from the sender whose pairing did not match (never played). */
  authFailures?: number;
  /** Receive: why the latest of those failed. */
  authProblem?: "wrongKey" | "senderNotPaired" | "receiverNotPaired" | "senderOutdated";
  /** Receive: correctly tagged packets received a second time (replays), dropped. */
  replayedPackets?: number;
}

/** Continuity of the backend-owned native audio service (absent from older backends). */
export interface AudioServiceStats {
  /** The backend pumps running native audio itself; UI pumps only report. */
  active: boolean;
  passes: number;
  /** Service passes more than 8 ms apart while audio was running. */
  lateGaps: number;
  maxGapMicros: number;
}

/** The dedicated multi-input audio thread, while it pumps (absent from older backends). */
export interface AudioThreadStats {
  passes: number;
  /** Audio thread pumps more than 8 ms apart. */
  lateGaps: number;
  maxGapMicros: number;
  pumpErrors: number;
  skippedPasses: number;
}

export interface NativeEndpointPumpResult {
  audioService?: AudioServiceStats;
  audioThread?: AudioThreadStats;
  sessionId: EntityId;
  generation: number;
  packets: number;
  capturedFrames: number;
  processedQuanta: number;
  renderedFrames: number;
  droppedRenderFrames: number;
  renderBackpressureEvents: number;
  recorderChunksDrained: number;
}

export interface NativeDuplexPumpResult {
  audioService?: AudioServiceStats;
  audioThread?: AudioThreadStats;
  sessionId: EntityId;
  generation: number;
  input: Omit<NativeEndpointPumpResult, "sessionId" | "generation" | "recorderChunksDrained">;
  output: Omit<NativeEndpointPumpResult, "sessionId" | "generation" | "recorderChunksDrained">;
}

export interface NativeRenderSourcePumpResult {
  audioService?: AudioServiceStats;
  audioThread?: AudioThreadStats;
  sessionId: EntityId;
  generation: number;
  packets: number;
  processedQuanta: number;
  renderedFrames: number;
  droppedRenderFrames: number;
}

export interface NativeMultiInputPumpResult {
  audioService?: AudioServiceStats;
  audioThread?: AudioThreadStats;
  sessionId: EntityId;
  generation: number;
  inputs: number;
  capturedFrames: number;
  submittedQuanta: number;
  outputCount: number;
  deliveredQuanta: number;
  renderedFrames: number;
  renderBackpressureEvents: number;
  /** Output device buffers found empty since start (each an audible gap; absent from older backends). */
  outputUnderruns?: number;
  /** Recorder-branch chunks written to disk by this pump (absent from older backends). */
  recorderChunksDrained?: number;
}

export interface NativeMultiInputBranchBindingResult {
  sessionId: EntityId;
  generation: number;
  branchNodeIds: EntityId[];
  boundBranches: number;
}

export interface InactiveDeviceInfo {
  id: string;
  name: string;
  direction: "capture" | "render";
  state: "disabled" | "unplugged" | "notPresent" | "unknown";
  defaultRoles: Array<"console" | "multimedia" | "communications">;
}

export type DeviceListItem = DeviceInfo | InactiveDeviceInfo;

export interface DeviceListPage {
  items: DeviceListItem[];
  nextCursor: string | null;
}

export interface VirtualDeviceInfo {
  id: string;
  name: string;
  driverInstanceId: string | null;
  direction: "bidirectional";
  channels: 2;
  enabled: boolean;
  availability: {
    status: "unavailable";
    reason: string;
  };
  endpointIds: {
    render: string | null;
    capture: string | null;
  };
  capabilities: {
    render: false;
    capture: false;
    channels: 2;
  };
  privilege: "deviceAdministration";
  restartRequired: false;
  clientImpacts: string[];
  leaseOwner: string | null;
}

export interface VirtualDeviceListPage {
  items: VirtualDeviceInfo[];
  nextCursor: string | null;
}

export interface VirtualBusRoute {
  busId: EntityId;
  producerSessionId: EntityId;
  consumerSessionId: EntityId;
}

export interface VirtualRouteListResult {
  revision: number;
  routes: VirtualBusRoute[];
}

export interface VirtualRouteReplaceResult {
  state: "applied";
  revision: number;
  routes: VirtualBusRoute[];
}

export type VirtualDeviceOperation =
  | { action: "create"; id: EntityId; name: string }
  | { action: "rename"; id: EntityId; name: string }
  | { action: "setEnabled"; id: EntityId; enabled: boolean }
  | { action: "delete"; id: EntityId };

export interface VirtualDevicePlanResult {
  planId: EntityId;
  expiresInMs: number;
  operation: VirtualDeviceOperation;
  availability: { status: "unavailable"; reason: string };
  requiredScopes: string[];
  warnings: string[];
}

export interface VirtualDeviceApplyResult {
  planId: EntityId;
  state: "applied";
  availability: { status: "unavailable"; reason: string };
  operation: VirtualDeviceOperation;
}

export interface VirtualDeviceProvisionResult {
  operationId: EntityId;
  state: "completed";
  busId: EntityId;
  driverInstanceId: string;
  availability: { status: "unavailable"; reason: string };
}

export interface VirtualDeviceRemoveResult {
  operationId: EntityId;
  state: "completed";
  busId: EntityId;
  driverInstanceId: null;
  availability: { status: "unavailable"; reason: string };
}

export interface GraphHistoryPage {
  items: Session[];
  nextCursor: string | null;
}

export type PermissionScope =
  | "read"
  | "graphWrite"
  | "sessionControl"
  | "capture"
  | "record"
  | "pluginScan"
  | "startupWrite"
  | "deviceAdministration"
  | "integrationWrite"
  | "fileExport";

export type SideEffectClass =
  | "readOnly"
  | "planOnly"
  | "mutating"
  | "externalOperation";

export interface MethodDescription {
  name: string;
  description: string;
  permission: PermissionScope;
  sideEffect: SideEffectClass;
  inputSchema: unknown;
  outputSchema: unknown;
}

/** One setting of a node type or processor in discovery. */
export interface ParameterDescriptor {
  name: string;
  type: string;
  unit?: string;
  step?: number;
  minimum?: number;
  maximum?: number;
  enum?: string[];
  /** "node": the value is the ID of another node in the same session. */
  reference?: "node";
  /** A parameter family such as "inputVolume:<upstreamNodeId>" or "slot<N>Mode"; never a literal key. */
  namePattern?: string;
  /** Range of N in a "<N>" family (Soundboard slots 1 to 9). */
  slots?: { minimum: number; maximum: number };
  maxLength?: number;
  maxItems?: number;
  /** Plain-language note: where the value comes from, cross-field rules, the value used when unset. */
  description?: string;
  /** Absent when the backend saves nothing for a newly added node. */
  default?: boolean | number | string;
}

export interface DiscoveryDocument {
  protocolVersion: { major: number; minor: number };
  schemaVersion: number;
  build: string;
  methods: MethodDescription[];
  nodeTypes: Array<{
    type: `${NodeKind}@${number}`;
    availability: { status: "available" | "unavailable"; reason?: string };
    realtimeCostClass: string;
    latencySamples: number;
    parameters: ParameterDescriptor[];
  }>;
  processors: Array<{
    id: string;
    version: number;
    category: string;
    availability: { status: "available" | "unavailable"; reason?: string };
    latencySamples: number;
    parameters: ParameterDescriptor[];
  }>;
  presets: {
    voiceChains: Array<{
      id: string;
      version: number;
      name: string;
      description: string;
    }>;
    eq: Array<{
      id: string;
      version: number;
      name: string;
      description: string;
    }>;
    /** Fun Voice Changer presets with every parameter value each one writes. */
    voiceChanger?: Array<{
      id: string;
      version: number;
      name: string;
      description: string;
      /** Parameters shown in the inspector's basic view, in order. */
      basicParameters: string[];
      parameters: Record<string, boolean | number | string>;
    }>;
  };
  limits: {
    maxNodesPerSession: number;
    maxEdgesPerSession: number;
    maxNodesGlobal: number;
    maxEdgesGlobal: number;
    maxActiveSessions: number;
    maxVirtualBuses: number;
    maxEntityIdBytes: number;
    maxDisplayNameBytes: number;
    maxPortNameBytes: number;
    maxPortsPerNode: number;
    maxChannelMatrixCoefficients: number;
    maxControlValueDepth: number;
    maxControlStringBytes: number;
    maxControlValueCount: number;
    maxMethodNameBytes: number;
    maxRequestIdBytes: number;
  };
  events: {
    stateCategories: string[];
    meterReplay: false;
    retention: { maxEvents: number; maxAgeSeconds: number };
  };
}

export interface StatusSnapshot {
  build: string;
  audio: "available" | "unavailable";
  deviceDiscovery: "available";
  reason: string;
  storage: "memory" | "sqlite";
  sessionCount: number;
  quarantinedSessions?: QuarantinedSession[];
  activeSessionCount: number;
  activeSessionIds: EntityId[];
  privacyMute: {
    muted: boolean;
    persistence: "durable" | "memory";
    audioEffect: string;
  };
  recovery: {
    safeMode: boolean;
    recentCrashes: number;
    persistence: "durable" | "memory";
  };
  eventCursor: { backendEpoch: number; latestSequence: number };
}

/**
 * Why AudioRouter cannot play a session (configuration review, WP5). The
 * same codes appear in `error.data.reasons` when Play, Start or any prepare
 * method refuses, and as `system.checkSetup` finding codes before Play.
 * `crates/control/src/refusals_tests.rs` fails if this list and the engine's
 * `RefusalCode::ALL` differ.
 */
export const REFUSAL_CODES = [
  "nothingConnected",
  "noOutput",
  "unfinishedPath",
  "skippedPath",
  "tooManyInputs",
  "tooManyOutputs",
  "tooManyMixerInputs",
  "tooManyTools",
  "tooManyChannels",
  "cannotLineUp",
  "latencyTooLong",
  "pluginNotChosen",
  "pluginNotReady",
  "inputOff",
  "deviceNotChosen",
  "unusableSource",
  "feedbackLoop",
  "unsupportedRoute",
  "applicationNotRunning",
  "applicationSeveralCopies",
  "deviceNotConnected",
  "cableCount",
  "cableTool",
  "cableNotChosen",
  "cableFeedsItself",
  "cableStereoOnly",
  "cableDirectLink",
] as const;

export type RefusalCode = (typeof REFUSAL_CODES)[number];

/** A refusal blocks Play; a note only tells what was left out. */
export type RefusalSeverity = "refusal" | "note";

/** One reason a session cannot play, with the cards, numbers and fix. */
export interface RefusalReason {
  /** Stable; a client that does not know it shows `message` and `fix`. */
  code: RefusalCode | (string & {});
  severity: RefusalSeverity;
  /** The cards at fault (node IDs), never empty for a card problem. */
  nodeIds: EntityId[];
  /** Their names, in the same order, so a client can write the sentence itself. */
  nodeNames?: string[];
  /** The most the engine allows, for a limit. */
  limit?: number;
  /** What the session has, for a limit. */
  actual?: number;
  /** English sentence naming the cards. */
  message: string;
  /** English sentence saying what to do. */
  fix: string;
}

/** One `system.checkSetup` finding (UI-27). */
export interface SetupFinding {
  code:
    | "outputFormat"
    | "inputFormat"
    | "surroundDevice"
    | "deviceMissing"
    | "feedbackLoop"
    | "crossSessionLoop"
    | "cableRate"
    | RefusalCode;
  /** problem: Play is refused or audio loops; warning: likely wrong; tip: optional. */
  severity: "problem" | "warning" | "tip";
  sessionId: string;
  sessionName: string;
  nodeId?: string;
  nodeName?: string;
  deviceId?: string;
  deviceName?: string;
  /** One active capture endpoint with an exact friendly-name match; proposal only. */
  suggestedEndpointId?: string;
  suggestedEndpointName?: string;
  /** The other session of a loop across sessions. */
  otherSessionId?: string;
  /** Every card a refusal code names (the first is also `nodeId`). */
  nodeIds?: EntityId[];
  nodeNames?: string[];
  /** The limit and the count of a limit refusal. */
  limit?: number;
  actual?: number;
  message: string;
  fix: string;
}

export interface SetupCheckResult {
  findings: SetupFinding[];
  /** Findings beyond the returned 100. */
  truncated: number;
  sessionsChecked: number;
  devicesChecked: number;
  /** What the check cannot see, in plain words. */
  notChecked: string[];
}

export interface DiagnosticsSnapshot {
  build: string;
  backend: "control-plane";
  quarantinedSessions?: QuarantinedSession[];
  storage: "memory" | "sqlite";
  audio: { state: "available" | "unavailable"; reason: string };
  nativeAdapter: "implemented-not-activated" | "configured-stopped" | "running";
  nativeAdapterKind: "endpoint" | "process-loopback" | "duplex" | "render-source" | "multi-input" | "cable-route" | null;
  /** Cable-to-cable route counters (spec 17 §7.3); absent from older backends. */
  cableRoute?: {
    sessionId: EntityId;
    generation: number;
    renderBus: string;
    captureBus: string;
    /** Bridge block in frames: the driver's preferred period (128–960). */
    blockFrames: number;
    /** Channels of the source and destination cables (1-8). */
    renderChannels: number;
    captureChannels: number;
    state: "running" | "reconnecting" | "stopped" | "failed";
    failure: string | null;
    renderBlocks: number;
    renderSequenceGaps: number;
    captureBlocks: number;
    forwarded: number;
    silence: number;
    dropped: number;
    trimmed: number;
    engineSilentQuanta: number;
  } | null;
  nativeSessionId: EntityId | null;
  schedulerTelemetry: {
    activeGeneration: number | null;
    activeSampleRateHz: number | null;
    inputOverruns: number;
    inputUnderruns: number;
    outputOverruns: number;
    outputUnderruns: number;
    processedQuanta: number;
    repairedSamples: number;
    xruns: number;
    processingTimeNsTotal: number;
    processingTimeNsMax: number;
    deadlineMisses: number;
    deadlineLatenessNsTotal: number;
    deadlineLatenessNsMax: number;
  } | null;
  nodeTelemetry: Array<{
    nodeId: EntityId;
    kind: string;
    meter: {
      currentPeakDb?: number;
      channelCurrentPeakDb?: number[];
      observedFrames?: number;
      sampleRateHz?: number;
      peakDb: number;
      rmsDb: number;
      clippedSamples: number;
      channelPeakDb: number[];
      channelRmsDb: number[];
      channelClippedSamples: number[];
    } | null;
    processor: {
      gainReductionDb: number[];
      gateOpen: boolean[];
      /** Sample peak entering / leaving a Compressor, Gate or Limiter (dBFS). Rises at once, falls 40 dB/s. */
      inputLevelDb?: number[];
      outputLevelDb?: number[];
    } | null;
    plugin: {
      state: "unknown" | "stopped" | "running" | "failed" | "quarantined";
      failureCount: number;
      /**
       * Identity of the worker behind this plugin, shared by a VST2 chain.
       * Unchanged across a live save that reuses the loaded plugin; a new
       * value means the worker was restarted.
       */
      workerId?: number;
      /** Missing completed quanta, including startup warm-up; shared per chain. */
      outputMisses?: number;
      /** Input quanta discarded because the in-flight queue had no storage. */
      inputDrops?: number;
      /**
       * The plugin has returned clearly audible input unchanged since it started.
       * Normal for an effect at neutral settings; also what an unlicensed plugin
       * that silently bypasses itself does.
       */
      unchangedAudio?: boolean;
      /**
       * The plugin's output is silenced: a recording device feeds it and it
       * passed that audio through unchanged, as an unlicensed plugin does.
       * Stays set until `plugins.resume` succeeds or `passThroughAllowed` is on.
       */
      silencedUnchanged?: boolean;
      /** Why the plugin's worker stopped (one bounded line), once it has failed. */
      failureReason?: string | null;
      /**
       * How late this plugin's audio arrives and what the route did about it.
       * `depthQuanta` is the delay the route holds for plugins, in 128-frame
       * (2.67 ms) quanta; `addedQuanta` is the part added because results
       * arrived late. `state`: `ok`, `deepened` (the route added delay),
       * `pluginTooSlow` (no delay can hide this plugin: bypass or remove it),
       * `stillLate` (every step was taken and results still arrive late) or
       * `couldNotDeepen` (the route could not take more delay).
       */
      pipeline?: {
        state: "ok" | "deepened" | "pluginTooSlow" | "stillLate" | "couldNotDeepen";
        depthQuanta: number;
        addedQuanta: number;
        dueResults: number;
        lateResults: number;
        roundTripMs: number;
      } | null;
    } | null;
    /** Present while a Denoise or FIR Filter Hz node is learning: its current noise profile. */
    noiseProfile?: string;
    /** Present on a playing FIR Filter Hz node: live level per band (power dB) and band centre frequencies. */
    spectrum?: { levelsDb: number[]; bandFrequenciesHz: number[] };
    /** Present on a playing Fun Voice Changer: its live pitch reading (null fields when unvoiced). */
    voiceChanger?: { voiced: boolean; f0Hz: number | null; note: number | null; cents: number | null };
    /** Present on a running Network Send or Network Receive node. */
    network?: NetworkNodeTelemetry;
    /**
     * Where the signal spends time at this node while a multi-input route
     * runs. `delayMs` is how long a source's audio waits before pickup, the
     * delay a tool adds (fixed, a Delay setting, or a plugin's worker
     * pipeline), or the audio queued ahead of an output device. Tools also
     * report their average and longest processing time per 128-frame block.
     */
    timing?: { delayMs: number; processingUsAvg?: number; processingUsMax?: number };
  }>;
  applicationCaptureStates: Array<{
    sessionId: EntityId;
    nodeId: EntityId;
    state: "configured-stopped" | "connected" | "app-closed" | "reconnecting" | "ambiguous" | "output-unavailable" | "unsupported" | "failed";
    detail: string;
  }>;
  privacyMute: { muted: boolean; persistence: "durable" | "memory" };
  recovery: { safeMode: boolean; recentCrashes: number; persistence: "durable" | "memory" };
  eventLog: { latestSequence: number; retained: number };
  /** Stats.cc feed for Ducks following the Siege round; older backends omit it. */
  gameRound?: {
    source: "statsCc";
    state: "off" | "connecting" | "waitingForUpdate" | "connected" | "unavailable";
    phase: "unknown" | "menu" | "prep" | "betweenRounds" | "action";
    /** Whether Stats.cc's feed file exists; null when it cannot be checked. */
    feedConfigured: boolean | null;
  };
  redacted: true;
}

/** `virtualCable.status` (spec 17 §7.1): the AudioRouter cable driver, read-only. */
export interface VirtualCableStatus {
  state: "notInstalled" | "installed" | "needsRepair" | "needsRestart" | "incompatible";
  driverVersion: string | null;
  protocol: string | null;
  /** Driver preferred bridge period in frames, when the bridge QUERY is available. */
  defaultPeriodFrames: number | null;
  cableCount: number;
  /** Most cables the installed driver accepts (its bridge QUERY); 8 when it does not answer. Setup offers 1 to this. */
  maxCables: number;
  cables: {
    busId: string;
    /** User-facing cable name set in Setup; defaults to Cable A, Cable B and so on. */
    name: string;
    renderEndpointId: string | null;
    captureEndpointId: string | null;
    present: boolean;
  }[];
}

/** `virtualCable.beginMaintenance` (desktop window only, decision 6): the cable route is paused and the driver released. */
export interface VirtualCableMaintenanceBegin {
  pausedSessionId: EntityId | null;
  /** The window ends by itself, resuming the route, after this long. */
  expiresInMs: number;
}

/** `virtualCable.endMaintenance`: the paused route resumed, or stopped after a removal. */
export interface VirtualCableMaintenanceEnd {
  wasActive: boolean;
  resumedSessionId: EntityId | null;
  stoppedSessionId: EntityId | null;
}

export interface StartupStatus {
  enabled: boolean;
  registration: "unavailable";
  reason: string;
}

export interface StartupPlanResult {
  planId: EntityId;
  enabled: boolean;
  registration: "unavailable";
  reason: string;
  requiredScopes: string[];
  warnings: string[];
}

export interface StartupApplyResult {
  planId: EntityId;
  state: "unavailable";
  registration: "unavailable";
  reason: string;
}

export type OsTransition = "lock" | "signOut" | "sleep" | "resume";

export interface OsTransitionResult {
  transition: OsTransition;
  action: "keepRunning" | "stopAndRelease" | "revalidateBeforeRestart" | "remainStopped";
  endpointInventory: "refreshed" | "notStarted";
  nativeSessionIds: EntityId[];
  sessionIds: EntityId[];
}

export interface RecoveryClearResult {
  safeMode: false;
  recentCrashes: 0;
  persistence: "durable" | "memory";
}

export interface HandshakeResult {
  compatible: true;
  requested: { major: number; minor: number };
  negotiated: { major: 1; minor: 0 };
  schemaVersion: number;
}

/** A starting route a person can pick by what they want to do (UI-01, UI-09). */
export interface SessionGoal {
  id: string;
  title: string;
  summary: string;
  adds: string[];
  main: boolean;
  /** The question to ask when the route has an application source; null when it has none. */
  applicationPrompt: string | null;
  stillToChoose: string[];
}

/** One saved version of a session (UI-07: the client's identity, never a guessed person). */
export interface SavedVersion {
  revision: number;
  name: string;
  toolCount: number;
  connectionCount: number;
  savedAtMs: number | null;
  savedBy: string | null;
}

/** Named settings a person saved for one kind of tool. */
export interface ToolPreset {
  id: string;
  kind: string;
  name: string;
  parameters: Record<string, boolean | number | string>;
}

export interface SessionFromGoalResult {
  session: Session;
  state: "stopped";
  /** What the person still has to pick, in plain words. */
  stillToChoose: string[];
}

export interface SessionCreateResult {
  session: Session;
  state: "stopped";
}

/** A saved session written to a portable `.audiorouter` file. */
export interface SessionFileExportResult {
  sessionId: EntityId;
  path: string;
  revision: number;
  bytes: number;
}

export interface QuarantinedSession {
  sessionId: EntityId;
  reason: string;
}

export interface RawSessionExport {
  sessionId: EntityId;
  document: string;
}

/** A `.audiorouter` file imported as a new stopped session. */
export interface SessionFileImportResult extends SessionCreateResult {
  /** The file's session ID was already used here, so it got a new one. */
  renamed: boolean;
  mediaRestored: number;
  pluginStatesRestored: number;
  /** Imported audio or plugin states the session refers to but the file lacked. */
  missingAssets: number;
}

export interface SessionDeleteResult {
  sessionId: EntityId;
  deleted: true;
}

export interface SessionImportPlanResult {
  planId: EntityId;
  expiresInMs: number;
  session: Session;
}

export interface SessionImportCommitResult {
  session: Session;
  state: "stopped";
  imported: true;
}

export interface SessionStartResult {
  sessionId: EntityId;
  state: "running";
  generation: number;
  runtime: "fake" | "native";
  preview?: boolean;
  savedRevision?: number;
}

export interface SessionStopResult {
  sessionId: EntityId;
  state: "stopped";
  runtime: "fake" | "native";
  reason?: string;
  recorders: RecorderShutdownOutcome[];
}

export interface RecorderShutdownOutcome {
  sessionId: EntityId;
  nodeId?: EntityId;
  state: "idle" | "armed" | "completed" | "failed";
  fileFinalized: boolean;
  recoverable: boolean;
  reason?: string;
}

export interface SystemQuitResult {
  state: "stopped";
  sessions: SessionStopResult[];
  recorders: RecorderShutdownOutcome[];
}

export interface GraphUndoPlanResult {
  planId: EntityId;
  baseRevision: number;
  expiresInMs: number;
}

export interface PrivacyMuteResult {
  muted: boolean;
  persistence: "durable" | "memory";
  audioEffect: string;
}

export interface ClientAuthorizeResult {
  clientId: EntityId;
  role: "observer" | "editor" | "operator";
  revoked: false;
  /** Absent on a replay of an authorization recorded before 2026-11-27. */
  allowRecording?: boolean;
}

export interface ClientRevokeResult {
  clientId: EntityId;
  revoked: true;
  changed: boolean;
}

export interface RecordingMetadataResult {
  recordingId: EntityId;
  updated: true;
}

export interface RecordingRenameResult {
  recordingId: EntityId;
  renamed: true;
  path: string;
  fileAction: "renamed";
}

export interface RecordingRemoveResult {
  recordingId: EntityId;
  removed: true;
  fileAction: "none";
}

export type RecordingRevealResult =
  | { recordingId: EntityId; path: string; revealed: true }
  | { recordingId: EntityId; path: string; revealed: false; reason: "missing" };

export interface RecordingCheckpoint {
  version: 1;
  state: "Idle" | "Armed" | "Recording" | "Paused" | "Stopping" | "Completed" | "Failed";
  parts: Array<Record<string, unknown>>;
  pauses: Array<Record<string, unknown>>;
  pause_start: number | null;
  last_frame: number | null;
  stop_frame: number | null;
}

export interface RecordingRecoveryItem {
  recoveryRef?: string;
  recordingId: EntityId;
  status: "missing" | "available" | "invalid";
  checkpoint?: RecordingCheckpoint;
}

export interface RecordingRecoveryList {
  items: RecordingRecoveryItem[];
  nextCursor: EntityId | null;
}

export type RecordingRecoverySingleResult =
  | { recordingId: EntityId; status: "missing" }
  | { recordingId: EntityId; status: "available"; checkpoint: RecordingCheckpoint };

export type RecordingRecoveryResult = RecordingRecoverySingleResult | RecordingRecoveryList;

export type RecordingPreview =
  | {
      status: "present";
      format: "wav";
      channels: number;
      sampleRate: number;
      frames: number;
      dataBytes: number;
      fileBytes: number;
    }
  | {
      status: "present";
      format: "flac";
      channels: number;
      sampleRate: number;
      bitsPerSample: number;
      frames: number;
      fileBytes: number;
    }
  | {
      status: "present";
      format: "mp3";
      fileBytes: number;
    }
  | { status: "missing" | "invalid" };

export interface RecordingPreviewResult {
  recordingId: EntityId;
  preview: RecordingPreview;
}

export type RecordingRecycleResult =
  | { recordingId: EntityId; path: string; fileAction: "none"; reason: "missing" | "recycleUnavailable" }
  | { recordingId: EntityId; path: string; fileAction: "recycle"; preview: true }
  | { recordingId: EntityId; path: string; fileAction: "recycled"; missing: true };

export type StateEventCategory =
  | "session.created"
  | "session.deleted"
  | "session.selectionChanged"
  | "graph.committed"
  | "runtime.crashed"
  | "runtime.started"
  | "runtime.activated"
  | "runtime.stopped"
  | "devices.changed"
  | "devices.bindingInvalidated"
  | "recovery.safeModeCleared"
  | "privacy.muteEnabled"
  | "privacy.muteDisabled"
  | "virtualDevice.changed"
  | "virtualBridge.failed"
  | "virtualBridge.expired"
  | "recorder.changed"
  | "recording.metadataChanged"
  | "recording.renamed"
  | "recording.entryRemoved"
  | "recording.recycled"
  | "application.captureStateChanged"
  | "runtime.recovered"
  | "runtime.recoveryFailed"
  | "runtime.previewStopped"
  | "comparison.restoreFailed";

export interface StateEvent {
  sequence: number;
  backendEpoch: number;
  resourceRevision: number;
  operationId: string | null;
  category: StateEventCategory;
  sessionId: EntityId | null;
}

export interface EventsSubscribeResult {
  backendEpoch: number;
  events: StateEvent[];
  nextSequence: number;
  resyncRequired?: boolean;
  reason?: "backendEpochChanged";
  snapshot?: { sessions: SessionListPage };
}

export interface EventsSubscribeParams {
  afterSequence?: number;
  backendEpoch?: number;
  categories?: StateEventCategory[];
  limit?: number;
  sessionId?: EntityId;
}

export interface ApplicationInfo {
  processId: number;
  executable: string;
  executablePath: string | null;
  creationTime100ns: string | null;
  audioActivity: "active" | "inactive" | "none";
  captureCapability: "observed" | "notObserved";
  audioSessionCount: number;
  activeAudioSessionCount: number;
  captureSessionCount: number;
  renderSessionCount: number;
  audioDisplayNames: string[];
  /**
   * Endpoints this process has an audio session on. A loopback recorder of an
   * output also holds a render session there, so "render" means "plays to, or
   * records the output of".
   */
  audioEndpoints: ApplicationAudioEndpoint[];
}

export interface ApplicationAudioEndpoint {
  deviceId: string;
  direction: "capture" | "render";
  active: boolean;
}

/** How AudioRouter is connected to OBS Studio (DEC-22). */
export type ObsConnection =
  | "off"
  | "connecting"
  | "connected"
  /** OBS is closed, or its WebSocket server is off. */
  | "serverOff"
  | "needsPassword"
  | "wrongPassword"
  | "failed";

export type ObsSpecialInput = "desktop1" | "desktop2" | "mic1" | "mic2" | "mic3" | "mic4";

/** One OBS audio source, as OBS reports it. */
export interface ObsAudioInput {
  name: string;
  uuid: string | null;
  /** inputCapture: a recording device. outputCapture: what a playback device plays. */
  kind: "inputCapture" | "outputCapture" | "applicationCapture";
  /** OBS's global devices from Settings › Audio (Desktop Audio, Mic/Aux). */
  special: ObsSpecialInput | null;
  /** Windows endpoint ID, or "default"; null for an application capture. */
  deviceId: string | null;
  /** Executable an application capture follows. */
  application: string | null;
  muted: boolean | null;
  /** Showing in OBS Program; null for saved files or unavailable facts. */
  active: boolean | null;
  /** Enabled OBS audio tracks (1–6), or null when unknown. */
  audioTracks: number[] | null;
  /** Monitor Only suppresses output to tracks; null when unknown. */
  monitorOnly: boolean | null;
}

export interface ObsStatus {
  installed: boolean;
  connection: ObsConnection;
  /** live: read from OBS now. savedFile: OBS's last saved scene collection. */
  source: "live" | "savedFile" | null;
  sceneCollection: string | null;
  inputs: ObsAudioInput[];
  passwordSource: "obsSettings" | "pasted" | null;
  lastChange: {
    state: "none" | "applying" | "applied" | "restoring" | "restored" | "failed";
    changed: number;
    restorable: boolean;
    error: "changedInObs" | "refusedByObs" | "connectionLost" | null;
  };
}

export type ObsChangeRequest =
  | { inputName: string; deviceId: string }
  | { inputName: string; muted: boolean };

export interface ObsPlannedChange {
  inputName: string;
  field: "device" | "muted";
  before: string | boolean;
  after: string | boolean;
}

export interface ObsPreview {
  previewId: string;
  changes: ObsPlannedChange[];
  expiresInSeconds: number;
}

export interface JsonRpcRequest<Params = unknown> {
  jsonrpc: "2.0";
  id?: string | number | null;
  method: string;
  params?: Params;
  /**
   * Optional correlation ID (P2-3): 1-32 characters from `[A-Za-z0-9-]`.
   * It names one user action or adapter request in every log; backends that
   * predate it ignore the member, and an invalid value is dropped.
   */
  requestId?: string;
}

/** Longest accepted correlation ID. */
export const MAX_CORRELATION_ID_LENGTH = 32;

/** Whether `value` is a well-formed correlation ID. */
export function isValidCorrelationId(value: unknown): value is string {
  return typeof value === "string" && value.length >= 1 && value.length <= MAX_CORRELATION_ID_LENGTH && /^[A-Za-z0-9-]+$/.test(value);
}

const CROCKFORD = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/** A fresh 8-character Crockford base-32 correlation ID (40 random bits). */
export function newCorrelationId(random: (bytes: Uint8Array<ArrayBuffer>) => Uint8Array = (bytes) => {
  globalThis.crypto.getRandomValues(bytes);
  return bytes;
}): string {
  const bytes = random(new Uint8Array(8));
  let id = "";
  for (let index = 0; index < 8; index += 1) id += CROCKFORD[bytes[index] & 31];
  return id;
}

/** `diagnostics.getVerbose` / `diagnostics.setVerbose` result. */
export interface VerboseDiagnosticsStatus {
  enabled: boolean;
  expiresAtUnixMs: number | null;
  remainingSeconds: number;
  maxSeconds: number;
}

export interface JsonRpcSuccess<Result = unknown> {
  jsonrpc: "2.0";
  id: string | number | null;
  result: Result;
}

export interface JsonRpcError {
  jsonrpc: "2.0";
  id: string | number | null;
  error: {
    code: number;
    message: string;
    data?: ApplicationErrorData;
  };
}

export interface ApplicationErrorData {
  code: string;
  fieldPath: string | null;
  resourceIds: EntityId[];
  retryable: boolean;
  remediation: string;
  /** The permission scope a `permissionDenied` refusal required, when known. */
  permissionScope?: PermissionScope;
  /** Unsigned Windows HRESULT when the failure originated in the audio API. */
  hresult?: number;
  retryAfterMs?: number;
  /**
   * Set when a session cannot play: every problem found, the cards to mark
   * (also in `resourceIds`) and the fix (also in `remediation`).
   */
  reasons?: RefusalReason[];
}

export type JsonRpcResponse<Result = unknown> =
  | JsonRpcSuccess<Result>
  | JsonRpcError;

export type ImplementedMethod =
  | "system.describe"
  | "system.handshake"
  | "status.get"
  | "system.diagnostics"
  | "system.checkSetup"
  | "diagnostics.getVerbose"
  | "diagnostics.setVerbose"
  | "system.quit"
  | "system.osTransition"
  | "clients.list"
  | "clients.authorize"
  | "clients.revoke"
  | "operations.get"
  | "operations.cancel"
  | "recordings.list"
  | "audioMedia.beginUpload"
  | "audioMedia.uploadChunk"
  | "audioMedia.finishUpload"
  | "audioMedia.importTemporaryRecording"
  | "audioMedia.delete"
  | "audioSources.transport"
  | "midi.devices"
  | "midi.sendEvents"
  | "soundboard.trigger"
  | "soundboard.stop"
  | "soundboard.status"
  | "soundLibrary.list"
  | "soundLibrary.read"
  | "timeShift.transport"
  | "recorders.list"
  | "recorders.create"
  | "recorders.arm"
  | "recorders.start"
  | "recorders.pause"
  | "recorders.resume"
  | "recorders.split"
  | "recorders.stop"
  | "sessions.play"
  | "sessions.togglePlay"
  | "sessions.summary"
  | "safety.togglePrivacyMute"
  | "nodes.catalog"
  | "nodes.set"
  | "nodes.toggle"
  | "nodes.add"
  | "nodes.remove"
  | "connections.add"
  | "connections.remove"
  | "meters.levels"
  | "recorders.startRecording"
  | "recorders.stopRecording"
  | "devices.getAccess"
  | "devices.setAccess"
  | "recordings.getRoot"
  | "recordings.setRoot"
  | "recordings.get"
  | "recordings.recovery"
  | "recordings.reveal"
  | "recordings.preview"
  | "recordings.setMetadata"
  | "recordings.rename"
  | "recordings.removeEntry"
  | "recordings.recycle"
  | "recovery.clearSafeMode"
  | "safety.setPrivacyMute"
  | "startup.get"
  | "virtualCable.status"
  | "virtualCable.beginMaintenance"
  | "virtualCable.endMaintenance"
  | "startup.plan"
  | "startup.apply"
  | "devices.list"
  | "nativeEndpoints.prepare"
  | "nativeOutputs.prepare"
  | "nativeMultiInputs.prepare"
  | "nativePaths.prepare"
  | "nativeBridges.prepare"
  | "nativeBridges.detach"
  | "nativeBridges.heartbeat"
  | "nativeEndpoints.rebind"
  | "nativeEndpoints.detach"
  | "nativeDuplex.detach"
  | "nativeApplications.prepare"
  | "nativeEndpoints.pump"
  | "nativeDuplex.pump"
  | "nativeRenderSources.pump"
  | "nativeMultiInputs.pump"
  | "nativeMultiInputs.bindBranches"
  | "plugins.scan"
  | "plugins.list"
  | "plugins.inventory"
  | "plugins.saveState"
  | "plugins.openEditor"
  | "plugins.closeEditor"
  | "plugins.resume"
  | "plugins.buses"
  | "plugins.addSidechainPort"
  | "plugins.removeSidechainPort"
  | "plugins.programs"
  | "plugins.selectProgram"
  | "plugins.applyPreset"
  | "plugins.retry"
  | "plugins.inspect"
  | "plugins.parameters"
  | "plugins.prepareUpdate"
  | "virtualDevices.list"
  | "virtualDevices.plan"
  | "virtualDevices.apply"
  | "virtualDevices.provision"
  | "virtualDevices.remove"
  | "virtualRoutes.list"
  | "virtualRoutes.replace"
  | "apps.list"
  | "applications.list"
  | "obs.status"
  | "obs.refresh"
  | "obs.connect"
  | "obs.disconnect"
  | "obs.preview"
  | "obs.apply"
  | "obs.restore"
  | "nodes.types"
  | "routes.inspect"
  | "graph.history"
  | "graph.undoPlan"
  | "events.subscribe"
  | "nodes.describe"
  | "presets.list"
  | "processors.list"
  | "processors.response"
  | "meters.reset"
  | "sessions.get"
  | "sessions.export"
  | "sessions.exportFile"
  | "sessions.approveExport"
  | "sessions.importFile"
  | "sessions.importPlan"
  | "sessions.importCommit"
  | "sessions.list"
  | "sessions.create"
  | "sessions.duplicate"
  | "sessions.goals"
  | "graph.versions"
  | "graph.restorePlan"
  | "nodes.compare"
  | "toolPresets.list"
  | "toolPresets.save"
  | "toolPresets.delete"
  | "sessions.createFromGoal"
  | "sessions.delete"
  | "sessions.rename"
  | "sessions.active.get"
  | "sessions.active.set"
  | "graph.plan"
  | "graph.commit"
  | "session.start"
  | "sessions.start"
  | "session.stop"
  | "sessions.stop";

/**
 * How long a client waits for each method (RES-6). "long" methods change
 * state or do slow work (plugins, bundles, setup checks): a client that
 * gives up first reports a failure for a change the backend then makes.
 * "quick" methods are reads, and the high-rate pump and transport polls.
 * The type makes every new method choose a class; the drift check requires
 * "long" for every method the backend does not classify as read-only,
 * apart from the `.pump` and `.transport` polls.
 */
export type MethodDeadline = "quick" | "long";
export const METHOD_DEADLINES: Readonly<Record<ImplementedMethod, MethodDeadline>> = {
  "midi.devices": "long",
  "midi.sendEvents": "long",
  "plugins.buses": "long",
  "plugins.removeSidechainPort": "long",
  "plugins.addSidechainPort": "long",
  "plugins.programs": "long",
  "plugins.selectProgram": "long",
  "plugins.applyPreset": "long",
  "applications.list": "quick",
  "apps.list": "quick",
  "audioMedia.beginUpload": "long",
  "audioMedia.delete": "long",
  "audioMedia.finishUpload": "long",
  "audioMedia.importTemporaryRecording": "long",
  "audioMedia.uploadChunk": "long",
  "audioSources.transport": "quick",
  "clients.authorize": "long",
  "clients.list": "quick",
  "clients.revoke": "long",
  "connections.add": "long",
  "connections.remove": "long",
  "devices.getAccess": "quick",
  "devices.list": "quick",
  "devices.setAccess": "long",
  "diagnostics.getVerbose": "quick",
  "diagnostics.setVerbose": "long",
  "events.subscribe": "quick",
  "graph.commit": "long",
  "graph.history": "quick",
  "graph.plan": "long",
  "graph.restorePlan": "long",
  "graph.undoPlan": "long",
  "graph.versions": "quick",
  "meters.levels": "quick",
  "meters.reset": "long",
  "nativeApplications.prepare": "long",
  "nativeBridges.detach": "long",
  "nativeBridges.heartbeat": "long",
  "nativeBridges.prepare": "long",
  "nativeDuplex.detach": "long",
  "nativeDuplex.pump": "quick",
  "nativeEndpoints.detach": "long",
  "nativeEndpoints.prepare": "long",
  "nativeEndpoints.pump": "quick",
  "nativeEndpoints.rebind": "long",
  "nativeMultiInputs.bindBranches": "long",
  "nativeMultiInputs.prepare": "long",
  "nativeMultiInputs.pump": "quick",
  "nativeOutputs.prepare": "long",
  "nativePaths.prepare": "long",
  "nativeRenderSources.pump": "quick",
  "nodes.add": "long",
  "nodes.catalog": "quick",
  "nodes.compare": "long",
  "nodes.describe": "quick",
  "nodes.remove": "long",
  "nodes.set": "long",
  "nodes.toggle": "long",
  "nodes.types": "quick",
  "obs.apply": "long",
  "obs.connect": "long",
  "obs.disconnect": "long",
  "obs.preview": "long",
  "obs.refresh": "long",
  "obs.restore": "long",
  "obs.status": "quick",
  "operations.cancel": "long",
  "operations.get": "quick",
  "plugins.closeEditor": "long",
  "plugins.inspect": "long",
  "plugins.inventory": "long",
  "plugins.list": "long",
  "plugins.openEditor": "long",
  "plugins.parameters": "long",
  "plugins.prepareUpdate": "long",
  "plugins.resume": "long",
  "plugins.retry": "long",
  "plugins.saveState": "long",
  "plugins.scan": "long",
  "presets.list": "quick",
  "processors.list": "quick",
  "processors.response": "quick",
  "recorders.arm": "long",
  "recorders.create": "long",
  "recorders.list": "quick",
  "recorders.pause": "long",
  "recorders.resume": "long",
  "recorders.split": "long",
  "recorders.start": "long",
  "recorders.startRecording": "long",
  "recorders.stop": "long",
  "recorders.stopRecording": "long",
  "recordings.get": "quick",
  "recordings.getRoot": "quick",
  "recordings.list": "quick",
  "recordings.preview": "quick",
  "recordings.recovery": "long",
  "recordings.recycle": "long",
  "recordings.removeEntry": "long",
  "recordings.rename": "long",
  "recordings.reveal": "long",
  "recordings.setMetadata": "long",
  "recordings.setRoot": "long",
  "recovery.clearSafeMode": "long",
  "routes.inspect": "quick",
  "safety.setPrivacyMute": "long",
  "safety.togglePrivacyMute": "long",
  "session.start": "long",
  "session.stop": "long",
  "sessions.active.get": "quick",
  "sessions.active.set": "long",
  "sessions.approveExport": "long",
  "sessions.create": "long",
  "sessions.createFromGoal": "long",
  "sessions.delete": "long",
  "sessions.duplicate": "long",
  "sessions.export": "long",
  "sessions.exportFile": "long",
  "sessions.get": "quick",
  "sessions.goals": "quick",
  "sessions.importCommit": "long",
  "sessions.importFile": "long",
  "sessions.importPlan": "long",
  "sessions.list": "quick",
  "sessions.play": "long",
  "sessions.rename": "long",
  "sessions.start": "long",
  "sessions.stop": "long",
  "sessions.summary": "quick",
  "sessions.togglePlay": "long",
  "soundboard.status": "quick",
  "soundboard.stop": "long",
  "soundboard.trigger": "long",
  "soundLibrary.list": "quick",
  "soundLibrary.read": "quick",
  "startup.apply": "long",
  "startup.get": "quick",
  "startup.plan": "long",
  "status.get": "quick",
  "system.checkSetup": "long",
  "system.describe": "quick",
  "system.diagnostics": "quick",
  "system.handshake": "quick",
  "system.osTransition": "long",
  "system.quit": "long",
  "timeShift.transport": "quick",
  "toolPresets.delete": "long",
  "toolPresets.list": "quick",
  "toolPresets.save": "long",
  "virtualCable.beginMaintenance": "long",
  "virtualCable.endMaintenance": "long",
  "virtualCable.status": "quick",
  "virtualDevices.apply": "long",
  "virtualDevices.list": "quick",
  "virtualDevices.plan": "long",
  "virtualDevices.provision": "long",
  "virtualDevices.remove": "long",
  "virtualRoutes.list": "quick",
  "virtualRoutes.replace": "long",
};

export type MethodParams = {
  "meters.reset": { sessionId?: EntityId; nodeId: EntityId };
  "system.describe": undefined;
  "system.handshake": { protocolVersion: { major: number; minor: number } };
  "status.get": undefined;
  "system.diagnostics": undefined;
  "system.checkSetup": { sessionId?: string | null } | undefined;
  "diagnostics.getVerbose": undefined;
  "diagnostics.setVerbose": { enabled: boolean };
  "system.quit": { idempotencyKey: string };
  "system.osTransition": { transition: OsTransition; idempotencyKey: string };
  "clients.list": { includeEnrollmentVersion?: boolean } | undefined;
  "clients.authorize": {
    clientId: string;
    role: "observer" | "editor" | "operator";
    allowRecording?: boolean;
    expectedEnrollmentVersion?: string | null;
    idempotencyKey: string;
  };
  "clients.revoke": { clientId: string; idempotencyKey: string };
  "operations.get": { operationId: string };
  "operations.cancel": { operationId: string; idempotencyKey?: string };
  "recordings.list":
    | { sessionId?: EntityId | null; cursor?: string | null; limit?: number }
    | undefined;
  "audioMedia.beginUpload": { fileName: string; sizeBytes: number };
  "audioMedia.uploadChunk": { uploadId: EntityId; chunkIndex: number; dataBase64: string };
  "audioMedia.finishUpload": { uploadId: EntityId };
  "audioMedia.importTemporaryRecording": { recordingId: EntityId };
  "audioMedia.delete": { mediaId: EntityId };
  "timeShift.transport": { sessionId?: EntityId; nodeId: EntityId; action: "pause" | "resume" | "back" | "forward" | "live" | "status" };
  "audioSources.transport": { sessionId?: EntityId; nodeId: EntityId; action: "play" | "pause" | "stop" | "status" };
  "midi.devices": undefined;
  "midi.sendEvents": {
    /** Optional: the active session. `nodeId` may also be the node's exact name. */
    sessionId?: EntityId;
    nodeId: EntityId;
    /** One to 64 events. Notes start at the next audio block, or `afterMs` later. */
    events: Array<{
      type: "noteOn" | "noteOff" | "controlChange" | "pitchBend" | "aftertouch" | "allNotesOff";
      /** MIDI channel 1-16 (1 when omitted). */
      channel?: number;
      /** 0-127; 60 is middle C. */
      note?: number;
      /** 1-127 (100 when omitted). */
      velocity?: number;
      /** noteOn only: release the note after this many milliseconds (up to 30000). */
      durationMs?: number;
      /** Start the event this many milliseconds after the call (up to 30000). */
      afterMs?: number;
      /** controlChange: 0-127 (1 modulation, 64 sustain pedal). */
      controller?: number;
      /** controlChange or aftertouch value, 0-127. */
      value?: number;
      /** pitchBend: -1 (down) to 1 (up). */
      bend?: number;
    }>;
  };
  "soundboard.trigger": {
    /** Optional: the active session. `nodeId` may also be the node's exact name. */
    sessionId?: EntityId;
    nodeId: EntityId;
    slot: number;
    action?: "press" | "release";
    /** Replaces the slot's own mode for this press. */
    mode?: "once" | "loop" | "toggle" | "hold";
  };
  "soundboard.stop": { sessionId?: EntityId; nodeId: EntityId; slot?: number };
  "soundboard.status": { sessionId?: EntityId; nodeId: EntityId };
  "soundLibrary.list": undefined;
  "soundLibrary.read": { id: string };
  "recorders.list": undefined;
  "recorders.create": {
    sessionId: EntityId;
    nodeId?: EntityId | null;
    recorderId: EntityId;
    format: RecorderFileFormat;
    sequence: number;
    channels: 1 | 2;
    sampleRate: 44100 | 48000;
    dither?: boolean;
    queueCapacity: number;
    maximumChunksPerPass: number;
    idempotencyKey: string;
  };
  "recorders.arm": { sessionId: EntityId; nodeId?: EntityId; idempotencyKey: string };
  "recorders.start": { sessionId: EntityId; nodeId?: EntityId; frame: number; idempotencyKey: string };
  "recorders.pause": { sessionId: EntityId; nodeId?: EntityId; frame: number; idempotencyKey: string };
  "recorders.resume": { sessionId: EntityId; nodeId?: EntityId; frame: number; idempotencyKey: string };
  "recorders.split": { sessionId: EntityId; nodeId?: EntityId; frame: number; idempotencyKey: string };
  "recorders.stop": { sessionId: EntityId; nodeId?: EntityId; frame: number; idempotencyKey: string };
  "recorders.startRecording": { sessionId?: EntityId; nodeId: EntityId; idempotencyKey: string };
  // Task-shaped methods: sessionId defaults to the active session; node, from
  // and to accept an ID or an exact (case-insensitive) name.
  "sessions.play": { sessionId?: EntityId; idempotencyKey: string };
  "sessions.togglePlay": { sessionId?: EntityId; idempotencyKey: string };
  "sessions.summary": { sessionId?: EntityId };
  "safety.togglePrivacyMute": { idempotencyKey: string };
  "nodes.catalog": Record<string, never>;
  "nodes.set": { sessionId?: EntityId; baseRevision?: number; node: string; parameters?: Record<string, boolean | number | string>; enabled?: boolean; bypass?: boolean; name?: string; idempotencyKey: string };
  "nodes.toggle": { sessionId?: EntityId; node: string; target: string; idempotencyKey: string };
  "nodes.add": { sessionId?: EntityId; kind: NodeKind; name?: string; parameters?: Record<string, boolean | number | string>; between?: { from: string; to: string }; after?: string; idempotencyKey: string };
  "nodes.remove": { sessionId?: EntityId; node: string; bridge?: boolean; idempotencyKey: string };
  "connections.add": { sessionId?: EntityId; from: string; to: string; fromOutput?: string; toInput?: string; idempotencyKey: string };
  "connections.remove": { sessionId?: EntityId; from: string; to: string; fromOutput?: string; toInput?: string; idempotencyKey: string };
  "meters.levels": { sessionId?: EntityId };
  "recorders.stopRecording": { sessionId?: EntityId; nodeId: EntityId; expectedRecorderId?: EntityId; idempotencyKey: string };
  "devices.getAccess": Record<string, never> | undefined;
  "devices.setAccess": { allowed: boolean; idempotencyKey: string };
  "recordings.getRoot": Record<string, never> | undefined;
  "recordings.setRoot": { root: string; create?: boolean; idempotencyKey: string };
  "recordings.get": { recordingId: EntityId };
  "recordings.recovery": { recordingId?: EntityId; recoveryRef?: string; cursor?: EntityId; limit?: number } | undefined;
  "recordings.reveal": { recordingId: EntityId };
  "recordings.preview": { recordingId: EntityId };
  "recordings.setMetadata": {
    recordingId: EntityId;
    title?: string | null;
    artist?: string | null;
    comment?: string | null;
    idempotencyKey?: string;
  };
  "recordings.rename": { recordingId: EntityId; newPath: string; idempotencyKey?: string };
  "recordings.removeEntry": { recordingId: EntityId; idempotencyKey?: string };
  "recordings.recycle": { recordingId: EntityId; confirm?: boolean; idempotencyKey?: string };
  "recovery.clearSafeMode": { idempotencyKey?: string } | undefined;
  "safety.setPrivacyMute": { muted: boolean; idempotencyKey?: string };
  "startup.get": undefined;
  "virtualCable.status": undefined;
  "virtualCable.beginMaintenance": undefined;
  "virtualCable.endMaintenance": { resume: boolean };
  "startup.plan": { enabled: boolean };
  "startup.apply": { planId: EntityId; idempotencyKey: string };
  "devices.list": { cursor?: string; limit?: number; includeInactive?: boolean } | undefined;
  "nativeEndpoints.prepare": { sessionId: EntityId; captureEndpointId: string; renderEndpointId: string };
  "nativeOutputs.prepare": { sessionId: EntityId; generation?: number; renderEndpointIds: string[] };
  "nativeMultiInputs.prepare": { sessionId: EntityId; generation?: number; sources: NativeMultiInputSourceBinding[] };
  "nativePaths.prepare": { sessionId: EntityId; generation?: number; candidate?: Session };
  "nativeBridges.prepare": { busId: EntityId; generation: number; devicePath: string; renderMappingPath: string; captureMappingPath: string; leaseMs?: number };
  "nativeBridges.detach": { busId: EntityId };
  "nativeBridges.heartbeat": undefined;
  "nativeEndpoints.rebind": { sessionId: EntityId; captureEndpointId: string; renderEndpointId: string };
  "nativeEndpoints.detach": { sessionId: EntityId };
  "nativeDuplex.detach": { sessionId: EntityId };
  "nativeApplications.prepare": { sessionId: EntityId; processId: number; executable: string; executablePath?: string | null; creationTime100ns: string; mode: "include" | "exclude"; renderEndpointId: string };
  "nativeEndpoints.pump": { sessionId: EntityId; generation: number; maxPackets?: number };
  "nativeDuplex.pump": { sessionId: EntityId; generation: number; maxInputQuanta?: number; maxOutputPackets?: number };
  "nativeRenderSources.pump": { sessionId: EntityId; generation: number; maxQuanta?: number };
  "nativeMultiInputs.pump": { sessionId: EntityId; generation: number; maxPackets?: number };
  "nativeMultiInputs.bindBranches": { sessionId: EntityId; generation: number; branchNodeIds: EntityId[] };
  "plugins.scan": { directory: string; shellPath?: string };
  "plugins.list": { directory: string };
  "plugins.inventory": Record<string, never>;
  "plugins.saveState": { sessionId: EntityId; nodeId: EntityId };
  "plugins.openEditor": { sessionId: EntityId; nodeId: EntityId; parentWindow: number; ownerProcessId: number };
  "plugins.closeEditor": { sessionId: EntityId; nodeId: EntityId };
  "plugins.resume": { sessionId?: EntityId; nodeId: EntityId };
  "plugins.buses": { path: string; classId?: string };
  "plugins.addSidechainPort": { sessionId?: EntityId; nodeId: EntityId };
  "plugins.removeSidechainPort": { sessionId?: EntityId; nodeId: EntityId };
  "plugins.programs": { sessionId?: EntityId; nodeId: EntityId };
  "plugins.selectProgram": { sessionId?: EntityId; nodeId: EntityId; program: number };
  "plugins.applyPreset": { sessionId?: EntityId; nodeId: EntityId; presetPath: string };
  "plugins.retry": { directory: string; idempotencyKey: string };
  "plugins.inspect": { path: string };
  "plugins.parameters": { path: string; classId?: string; instrument?: boolean };
  "plugins.prepareUpdate": { sessionId?: EntityId; nodeId: EntityId; resetState?: boolean };
  "virtualDevices.list": { cursor?: string; limit?: number } | undefined;
  "virtualDevices.plan": { operation: VirtualDeviceOperation };
  "virtualDevices.apply": { planId: EntityId; idempotencyKey: string };
  "virtualDevices.provision": { busId: EntityId; instanceId: string; idempotencyKey: string };
  "virtualDevices.remove": { busId: EntityId; idempotencyKey: string };
  "virtualRoutes.list": undefined;
  "virtualRoutes.replace": {
    baseRevision: number;
    routes: VirtualBusRoute[];
    idempotencyKey: string;
  };
  "apps.list": undefined;
  "applications.list": undefined;
  "obs.status": undefined;
  "obs.refresh": undefined;
  /** The password is read from OBS settings when omitted; it is never stored. */
  "obs.connect": { password?: string; idempotencyKey: string };
  "obs.disconnect": { idempotencyKey: string };
  "obs.preview": { changes: ObsChangeRequest[] };
  "obs.apply": { previewId: string; idempotencyKey: string };
  "obs.restore": { idempotencyKey: string };
  "nodes.types": undefined;
  /** Omitted sessionId means the open session; destinationNode is an ID or exact name. */
  "routes.inspect": { sessionId?: EntityId; destinationNode: string };
  "graph.history": { sessionId: EntityId; cursor?: string; limit?: number };
  "graph.undoPlan": { sessionId: EntityId; baseRevision: number };
  "events.subscribe":
    | EventsSubscribeParams
    | undefined;
  "nodes.describe": undefined;
  "presets.list": undefined;
  "processors.list": undefined;
  "processors.response": {
    sampleRateHz: number;
    bands: Array<{
      enabled?: boolean;
      type: "peaking" | "lowShelf" | "highShelf" | "lowPass" | "highPass" | "bandPass" | "allPass" | "notch";
      frequencyHz: number;
      q: number;
      gainDb: number;
    }>;
    frequenciesHz: number[];
  };
  /** Omitted sessionId means the open session. */
  "sessions.get": { sessionId?: EntityId };
  "sessions.export": { sessionId?: EntityId; raw?: boolean };
  "sessions.exportFile": { sessionId: EntityId; path: string; replace?: boolean };
  "sessions.approveExport": { path: string; replace?: boolean };
  "sessions.importFile": { path: string };
  "sessions.importPlan": { session: Session };
  "sessions.importCommit": { planId: EntityId; idempotencyKey: string };
  "sessions.list": { cursor?: string; limit?: number } | undefined;
  "sessions.create": { session: Session; idempotencyKey?: string };
  "sessions.goals": undefined;
  "graph.versions": { sessionId: EntityId };
  "graph.restorePlan": { sessionId: EntityId; baseRevision: number; revision: number };
  "nodes.compare": { sessionId?: EntityId; nodes: string[]; idempotencyKey: string };
  "toolPresets.list": { kind?: string } | undefined;
  "toolPresets.save": {
    kind: string;
    name: string;
    parameters: Record<string, unknown>;
    idempotencyKey: string;
  };
  "toolPresets.delete": { id: string; idempotencyKey: string };
  "sessions.createFromGoal": {
    goal: string;
    name?: string;
    application?: { executable: string; executablePath?: string } | null;
    idempotencyKey: string;
  };
  "sessions.duplicate": {
    sourceSessionId: EntityId;
    sessionId: EntityId;
    name?: string;
    idempotencyKey?: string;
  };
  "sessions.delete": { sessionId: EntityId; idempotencyKey?: string };
  "sessions.rename": { sessionId?: EntityId; name: string; idempotencyKey: string };
  "sessions.active.get": undefined;
  "sessions.active.set": { sessionId: EntityId; idempotencyKey: string };
  "graph.plan": { sessionId: EntityId; baseRevision: number; candidate: Session };
  "graph.commit": {
    planId: EntityId;
    baseRevision: number;
    idempotencyKey: string;
    acknowledgments?: string[] | null;
    requireStoppedSessionId?: EntityId;
  };
  /** Omitted sessionId means the open session. */
  "session.start": { sessionId?: EntityId; idempotencyKey?: string; candidate?: Session };
  "sessions.start": { sessionId?: EntityId; idempotencyKey?: string; candidate?: Session };
  "session.stop": { sessionId?: EntityId; idempotencyKey?: string };
  "sessions.stop": { sessionId?: EntityId; idempotencyKey?: string };
};

export type MethodResult = {
  "meters.reset": { sessionId: EntityId; nodeId: EntityId; reset: boolean };
  "system.describe": DiscoveryDocument;
  "system.handshake": {
    compatible: true;
    requested: { major: number; minor: number };
    negotiated: { major: 1; minor: 0 };
    schemaVersion: number;
  };
  "status.get": StatusSnapshot;
  "system.diagnostics": DiagnosticsSnapshot;
  "system.checkSetup": SetupCheckResult;
  "diagnostics.getVerbose": VerboseDiagnosticsStatus;
  "diagnostics.setVerbose": VerboseDiagnosticsStatus;
  "system.quit": SystemQuitResult;
  "system.osTransition": OsTransitionResult;
  "clients.list": Array<{
    clientId: string;
    role: string;
    revoked: boolean;
    allowRecording: boolean;
    /** Present only with includeEnrollmentVersion: true. */
    enrollmentVersion?: string | null;
  }>;
  "clients.authorize": ClientAuthorizeResult;
  "clients.revoke": ClientRevokeResult;
  "operations.get": OperationCompleted | OperationUnknown;
  "operations.cancel": OperationCancelled;
  "recordings.list": RecordingRow[] | RecordingListPage;
  "audioMedia.beginUpload": { uploadId: EntityId; chunkBytes: number };
  "audioMedia.uploadChunk": { receivedBytes: number; nextChunkIndex: number };
  "audioMedia.finishUpload": { mediaId: EntityId; fileName: string; format: "wav" | "mp3"; durationMs: number; channels: 1 | 2; sampleRateHz: number };
  "audioMedia.importTemporaryRecording": TemporaryAudioImportResult;
  "audioMedia.delete": { deleted: boolean };
  "timeShift.transport": { sessionId: EntityId; nodeId: EntityId; state: "live" | "delayed" | "paused"; delaySeconds: number; bufferedSeconds: number; capacitySeconds: number };
  "audioSources.transport": { sessionId: EntityId; nodeId: EntityId; state: "playing" | "paused" | "stopped"; loop: boolean };
  "midi.devices": {
    /** Names of the MIDI keyboards connected now. */
    devices: string[];
    /** Instruments of playing routes and the device each listens to. */
    instruments: Array<{ sessionId: EntityId; nodeId: EntityId; midiInput: string; connected: boolean }>;
  };
  "midi.sendEvents": { sessionId: EntityId; nodeId: EntityId; accepted: number; scheduled: number; heldNotes: number };
  "soundboard.trigger": { sessionId: EntityId; nodeId: EntityId; slot: number; accepted: boolean };
  "soundboard.stop": { sessionId: EntityId; nodeId: EntityId; stopped: boolean };
  "soundboard.status": {
    sessionId: EntityId;
    nodeId: EntityId;
    slots: Array<{ slot: number; loaded: boolean; playing: boolean; progress: number }>;
    ignoredTriggers: number;
    droppedCommands: number;
  };
  "soundLibrary.list": {
    installed: boolean;
    categories: Array<{ id: string; title: string }>;
    sounds: Array<{
      id: string;
      title: string;
      category: string;
      tags: string[];
      durationMs: number;
      license: string | null;
      author: string | null;
    }>;
  };
  "soundLibrary.read": { id: string; format: "flac"; dataBase64: string };
  "recorders.list": Array<{
    sessionId: EntityId;
    nodeId?: EntityId | null;
    state: "idle" | "armed" | "recording" | "paused" | "stopping" | "completed" | "failed";
    lastFrame: number | null;
    /** Set when a still-owned take stopped saving: why, in plain words. */
    reason?: string;
  }>;
  "recorders.create": RecorderCreateResult;
  "recorders.arm": RecorderLifecycleResult;
  "recorders.start": RecorderLifecycleResult;
  "recorders.pause": RecorderLifecycleResult;
  "recorders.resume": RecorderLifecycleResult;
  "recorders.split": RecorderLifecycleResult;
  "recorders.stop": RecorderLifecycleResult;
  "recorders.startRecording": NodeRecordingResult;
  "sessions.play": { sessionId: EntityId; state: string; alreadyPlaying?: boolean; autoRecording?: unknown[]; notes?: RefusalReason[]; [key: string]: unknown };
  "sessions.togglePlay": { sessionId: EntityId; state: string; [key: string]: unknown };
  "sessions.summary": SessionSummary;
  "safety.togglePrivacyMute": { muted: boolean; [key: string]: unknown };
  "nodes.catalog": NodeCatalogEntry[];
  "nodes.set": SimpleEditResult;
  "nodes.toggle": SimpleEditResult & { target: string; value: boolean | number | string };
  "nodes.add": SimpleEditResult & { kind: string };
  "nodes.remove": SimpleEditResult & { bridged: boolean };
  "connections.add": SimpleEditResult & { connectionId: EntityId };
  "connections.remove": SimpleEditResult & { removed: number };
  "meters.levels": { sessionId: EntityId; playing: boolean; levels: Array<{ nodeId: EntityId; name: string; peakDb: number | null; rmsDb: number | null; clipped: boolean; reductionDb: number | null; active: boolean | null }> };
  "recorders.stopRecording": NodeRecordingResult;
  "devices.getAccess": { allowed: boolean };
  "devices.setAccess": { allowed: boolean };
  "recordings.getRoot": { root: string | null; suggestedRoot: string | null };
  "recordings.setRoot": { root: string; created: boolean };
  "recordings.get": RecordingRow;
  "recordings.recovery": RecordingRecoveryResult;
  "recordings.reveal": RecordingRevealResult;
  "recordings.preview": RecordingPreviewResult;
  "recordings.setMetadata": RecordingMetadataResult;
  "recordings.rename": RecordingRenameResult;
  "recordings.removeEntry": RecordingRemoveResult;
  "recordings.recycle": RecordingRecycleResult;
  "recovery.clearSafeMode": RecoveryClearResult;
  "safety.setPrivacyMute": PrivacyMuteResult;
  "startup.get": StartupStatus;
  "virtualCable.status": VirtualCableStatus;
  "virtualCable.beginMaintenance": VirtualCableMaintenanceBegin;
  "virtualCable.endMaintenance": VirtualCableMaintenanceEnd;
  "startup.plan": StartupPlanResult;
  "startup.apply": StartupApplyResult;
  "devices.list": DeviceInfo[] | DeviceListPage;
  "nativeEndpoints.prepare": NativeEndpointPrepareResult;
  "nativeOutputs.prepare": NativeOutputFanoutPrepareResult;
  "nativeMultiInputs.prepare": NativeMultiInputPrepareResult;
  "nativePaths.prepare": NativePathsPrepareResult;
  "nativeBridges.prepare": NativeBridgePrepareResult;
  "nativeBridges.detach": NativeBridgeDetachResult;
  "nativeBridges.heartbeat": NativeBridgeHeartbeatResult;
  "nativeEndpoints.rebind": NativeEndpointRebindResult;
  "nativeEndpoints.detach": NativeEndpointDetachResult;
  "nativeDuplex.detach": NativeDuplexDetachResult;
  "nativeApplications.prepare": NativeApplicationPrepareResult;
  "nativeEndpoints.pump": NativeEndpointPumpResult;
  "nativeDuplex.pump": NativeDuplexPumpResult;
  "nativeRenderSources.pump": NativeRenderSourcePumpResult;
  "nativeMultiInputs.pump": NativeMultiInputPumpResult;
  "nativeMultiInputs.bindBranches": NativeMultiInputBranchBindingResult;
  "plugins.scan": PluginScanResult;
  "plugins.list": PluginScanResult;
  "plugins.inventory": { inventories: PluginScanResult[] };
  "plugins.saveState": { sessionId: EntityId; nodeId: EntityId; stateId: string; sizeBytes: number };
  "plugins.openEditor": { sessionId: EntityId; nodeId: EntityId; state: "open" | "closed" };
  "plugins.closeEditor": { sessionId: EntityId; nodeId: EntityId; state: "open" | "closed" };
  "plugins.resume": { sessionId: EntityId; nodeId: EntityId; resumed: boolean };
  "plugins.buses": { path: string; sha256: string; format: "vst2" | "vst3" | "unknown"; buses: { inputs: { nativeIndex: number; name: string; channels: number; role: "main" | "auxiliary" }[]; outputs: { nativeIndex: number; name: string; channels: number; role: "main" | "auxiliary" }[] } };
  "plugins.removeSidechainPort": { sessionId: EntityId; nodeId: EntityId; removed: boolean; revision?: unknown; activation?: unknown };
  "plugins.addSidechainPort": { sessionId: EntityId; nodeId: EntityId; port: string; channels: number; revision?: unknown; activation?: unknown };
  "plugins.programs": {
    sessionId: EntityId;
    nodeId: EntityId;
    programs: { id: number; name: string }[];
    units: { id: number; parent_id: number; name: string; program_list_id: number | null; program_count: number; programs: { id: number; name: string }[] }[];
  };
  "plugins.selectProgram": { sessionId: EntityId; nodeId: EntityId; program: number };
  "plugins.applyPreset": { sessionId: EntityId; nodeId: EntityId; presetPath: string };
  "plugins.retry": PluginScanResult;
  "plugins.inspect": PluginScanEntry;
  "plugins.parameters": PluginParametersResult;
  "plugins.prepareUpdate": { sessionId: EntityId; nodeId: EntityId; parameters: Node["parameters"]; previousFingerprint: string; statePreserved: boolean };
  "virtualDevices.list": VirtualDeviceInfo[] | VirtualDeviceListPage;
  "virtualDevices.plan": VirtualDevicePlanResult;
  "virtualDevices.apply": VirtualDeviceApplyResult;
  "virtualDevices.provision": VirtualDeviceProvisionResult;
  "virtualDevices.remove": VirtualDeviceRemoveResult;
  "virtualRoutes.list": VirtualRouteListResult;
  "virtualRoutes.replace": VirtualRouteReplaceResult;
  "apps.list": ApplicationInfo[];
  "applications.list": ApplicationInfo[];
  "obs.status": ObsStatus;
  "obs.refresh": { queued: true };
  "obs.connect": { connection: "connecting" };
  "obs.disconnect": { connection: "off" };
  "obs.preview": ObsPreview;
  "obs.apply": { state: "applying"; changes: number };
  "obs.restore": { state: "restoring" };
  "nodes.types": DiscoveryDocument["nodeTypes"];
  "routes.inspect": RouteInspection;
  "graph.history": GraphHistoryPage;
  "graph.undoPlan": GraphUndoPlanResult;
  "events.subscribe": EventsSubscribeResult;
  "nodes.describe": DiscoveryDocument["nodeTypes"];
  "presets.list": DiscoveryDocument["presets"];
  "processors.list": DiscoveryDocument["processors"];
  "processors.response": { frequenciesHz: number[]; magnitudeDb: number[] };
  "sessions.get": Session;
  "sessions.export": Session | RawSessionExport;
  "sessions.exportFile": SessionFileExportResult;
  "sessions.approveExport": { approved: true; expiresInMs: 300000 };
  "sessions.importFile": SessionFileImportResult;
  "sessions.importPlan": { planId: EntityId; expiresInMs: number; session: Session };
  "sessions.importCommit": { session: Session; state: "stopped"; imported: true };
  "sessions.list": SessionListPage;
  "sessions.create": SessionCreateResult;
  "sessions.goals": { goals: SessionGoal[] };
  "graph.versions": { items: SavedVersion[] };
  "graph.restorePlan": { planId: EntityId; baseRevision: number; expiresInMs: number };
  "nodes.compare": { comparing: string[]; expiresInMs: number };
  "toolPresets.list": { items: ToolPreset[] };
  "toolPresets.save": { preset: ToolPreset };
  "toolPresets.delete": { deleted: boolean };
  "sessions.createFromGoal": SessionFromGoalResult;
  "sessions.duplicate": SessionCreateResult;
  "sessions.delete": SessionDeleteResult;
  "sessions.rename": SimpleEditResult & { name: string; previousName: string };
  "sessions.active.get": { sessionId: EntityId | null };
  "sessions.active.set": { sessionId: EntityId };
  "graph.plan": GraphPlanResult;
  "graph.commit": GraphCommitResult;
  "session.start": SessionStartResult;
  "sessions.start": SessionStartResult;
  "session.stop": SessionStopResult;
  "sessions.stop": SessionStopResult;
};

export interface RpcTransport {
  send(request: JsonRpcRequest): Promise<JsonRpcResponse>;
}

export class AudioRouterRpcError extends Error {
  readonly code: number;
  readonly data?: ApplicationErrorData;
  /** Correlation ID of the failed request, to find it in the logs. */
  readonly requestId?: string;

  constructor(error: JsonRpcError["error"], requestId?: string) {
    super(error.message);
    this.name = "AudioRouterRpcError";
    this.code = error.code;
    this.data = error.data;
    if (isValidCorrelationId(requestId)) this.requestId = requestId;
  }
}

/** A failed request, reported without its parameters or error text. */
export interface RpcFailure {
  method: string;
  requestId: string;
  /** JSON-RPC error code; absent when the transport itself failed. */
  code?: number;
  /** Application error category (`error.data.code`), when present. */
  kind?: string;
}

export interface AudioRouterClientOptions {
  /** Correlation ID source; one ID per request. */
  newRequestId?: () => string;
  /** Called once per failed request (error response or transport failure). */
  onRequestFailed?: (failure: RpcFailure) => void;
}

export interface AudioRouterClient {
  request<M extends ImplementedMethod>(
    method: M,
    params: MethodParams[M],
  ): Promise<MethodResult[M]>;
}

/**
 * Create the shared typed client over any framed/local transport adapter.
 * Every request carries a fresh `requestId` correlation ID (P2-3).
 */
export function createAudioRouterClient(transport: RpcTransport, options: AudioRouterClientOptions = {}): AudioRouterClient {
  let nextId = 1;
  const newRequestId = options.newRequestId ?? (() => newCorrelationId());
  const reportFailure = (failure: RpcFailure) => {
    try {
      options.onRequestFailed?.(failure);
    } catch {
      // Diagnostics must never change a request's outcome.
    }
  };
  return {
    async request(method, params) {
      const candidate = newRequestId();
      const requestId = isValidCorrelationId(candidate) ? candidate : newCorrelationId();
      let response: JsonRpcResponse;
      try {
        response = await transport.send({
          jsonrpc: "2.0",
          id: nextId++,
          method,
          ...(params === undefined ? {} : { params }),
          requestId,
        });
      } catch (error) {
        reportFailure({ method, requestId });
        throw error;
      }
      if ("error" in response) {
        const kind = typeof response.error.data?.code === "string" ? response.error.data.code : undefined;
        reportFailure({ method, requestId, code: response.error.code, ...(kind === undefined ? {} : { kind }) });
        throw new AudioRouterRpcError(response.error, requestId);
      }
      return response.result as MethodResult[typeof method];
    },
  };
}
