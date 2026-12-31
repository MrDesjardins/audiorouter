import { AudioRouterRpcError, createAudioRouterClient } from "@audiorouter/contracts";
import { uiIdempotencyKey } from "./idempotency";
import { reportRpcFailure } from "./clientDiagnostics";
import type {
  AudioRouterClient,
  VerboseDiagnosticsStatus,
  ApplicationInfo,
  DeviceListItem,
  VirtualDeviceInfo,
  VirtualDeviceApplyResult,
  VirtualDeviceOperation,
  VirtualDevicePlanResult,
  VirtualDeviceProvisionResult,
  VirtualDeviceRemoveResult,
  VirtualBusRoute,
  VirtualRouteListResult,
  VirtualRouteReplaceResult,
  DiscoveryDocument,
  DiagnosticsSnapshot,
  EventsSubscribeResult,
  StateEventCategory,
  GraphCommitResult,
  GraphPlanResult,
  PrivacyMuteResult,
  PluginScanEntry,
  PluginScanResult,
  PluginParametersResult,
  RecoveryClearResult,
  RecordingMetadataResult,
  RecordingRenameResult,
  RecordingPreviewResult,
  RecordingRecoverySingleResult,
  RecordingRecoveryList,
  RecordingRevealResult,
  RecordingRecycleResult,
  RecordingRemoveResult,
  RecordingRow,
  RecorderLifecycleResult,
  RecorderCreateResult,
  RouteInspection,
  Session,
  SessionCreateResult,
  SessionDeleteResult,
  SessionStartResult,
  SessionStopResult,
  SessionImportPlanResult,
  SessionImportCommitResult,
  SessionFileExportResult,
  SessionFileImportResult,
  StartupStatus,
  VirtualCableStatus,
  SetupCheckResult,
  StartupPlanResult,
  StartupApplyResult,
  OsTransition,
  OsTransitionResult,
  StatusSnapshot,
  RpcTransport,
  NativeOutputFanoutPrepareResult,
  NativeMultiInputPrepareResult,
  NativeRenderSourcePumpResult,
  NativeMultiInputPumpResult,
  NativeMultiInputBranchBindingResult,
} from "@audiorouter/contracts";
import type { MethodParams, MethodResult } from "@audiorouter/contracts";
import { demoSession, demoSessions } from "./fixtures";
import { errorMessage, type UiMessage } from "./actionMessage";
import { tm } from "./actionText";
import { refusalReasons, refusalSummary } from "./refusalReasons";

export type ApplicationRow = ApplicationInfo;
export type ProcessorResponseParams = NonNullable<MethodParams["processors.response"]>;
export type ProcessorResponse = MethodResult["processors.response"];
export type RecorderStatus = MethodResult["recorders.list"][number];
export type ClientRow = MethodResult["clients.list"][number];
export type ClientAuthorizeResult = MethodResult["clients.authorize"];
export type ClientRevokeResult = MethodResult["clients.revoke"];
export type GraphHistoryPage = MethodResult["graph.history"];
export type GraphUndoPlanResult = MethodResult["graph.undoPlan"];
export type CableManagementRequest =
  | { operation: "install" | "update" | "repair" | "remove" }
  | { operation: "setCount"; count: number }
  | { operation: "setLowLatencyOn" | "setLowLatencyOff" }
  | { operation: "configure"; names: Array<[number, string]> };

/** Device names from the last device list, so errors can name an exact endpoint. */
const deviceNames = new Map<string, { name: string; direction: string }>();

export function rememberDeviceNames(devices: readonly DeviceListItem[]) {
  deviceNames.clear();
  for (const device of devices)
    if ("name" in device && typeof device.name === "string")
      deviceNames.set(device.id, { name: device.name, direction: device.direction });
}

/** The device a failed audio operation reports in `resourceIds`, when it is known. */
function failedDevice(error: unknown) {
  const ids = error instanceof AudioRouterRpcError ? error.data?.resourceIds : undefined;
  const id = Array.isArray(ids) && typeof ids[0] === "string" ? ids[0] : null;
  return id ? (deviceNames.get(id) ?? null) : null;
}

/**
 * VB-Cable exposes each cable as a stereo endpoint and a "… In 16ch"/"… Out
 * 16ch" twin; an application using one makes Windows refuse the other.
 * Return the twin's name from the last device list, when there is one.
 */
function sameCableTwin(device: { name: string; direction: string }) {
  const cable = /\((VB-Audio[^)]*)\)\s*$/.exec(device.name)?.[1];
  if (!cable) return null;
  for (const other of deviceNames.values()) {
    if (
      other.name !== device.name &&
      other.direction === device.direction &&
      other.name.endsWith(`(${cable})`) &&
      /16ch/i.test(other.name) !== /16ch/i.test(device.name)
    )
      return other.name;
  }
  return null;
}

/** The node a refused Play names (`nodeNotReady`), so the canvas can mark it. */
export function notReadyNode(error: unknown): { nodeId: string; message: string } | null {
  if (!(error instanceof AudioRouterRpcError) || error.data?.code !== "nodeNotReady") return null;
  const nodeId = error.data.resourceIds[0];
  return nodeId ? { nodeId, message: error.message } : null;
}

/** A caught error as a status message: error severity, whatever its wording. */
export function uiError(error: unknown, fallback: string): UiMessage {
  return errorMessage(formatUiError(error, fallback));
}

/** Readable text for a caught error. */
export function formatUiError(error: unknown, fallback: string): string {
  // Tauri rejects with strings as well as Error objects.
  if (typeof error === "string" && error.trim()) error = new Error(error);
  if (!(error instanceof Error)) return fallback;
  // A session that cannot play: the backend's reasons, in this window's language.
  const refusal = refusalSummary(refusalReasons(error));
  if (refusal) return refusal;
  if (
    /native (?:worker|render-source worker|output fan-out) (?:is )?already (?:attached|connected)/i.test(error.message)
  ) {
    return tm("backendErrors.alreadyPrepared");
  }
  const invalidSetting = /^nodes\[\d+\]\.parameters\.(\w+): parameter is invalid$/.exec(error.message.trim());
  if (invalidSetting) {
    // Seen when Save is pressed while an audio file is still uploading (mediaId not set yet).
    return invalidSetting[1] === "mediaId"
      ? tm("backendErrors.mediaNotReady")
      : tm("backendErrors.settingInvalid", { name: invalidSetting[1] });
  }
  if (isRevisionConflict(error)) {
    return tm("backendErrors.revisionConflict");
  }
  if (
    /0x88890004/i.test(error.message) ||
    (error instanceof AudioRouterRpcError &&
      (error.data?.code === "deviceInvalidated" ||
        (typeof error.data?.hresult === "number" && error.data.hresult >>> 0 === 0x88890004)))
  ) {
    return tm("backendErrors.deviceInvalidated");
  }
  if (
    /0x8889000a/i.test(error.message) ||
    (error instanceof AudioRouterRpcError &&
      typeof error.data?.hresult === "number" &&
      error.data.hresult >>> 0 === 0x8889000a)
  ) {
    const device = failedDevice(error);
    if (device) {
      const tab = tm(
        device.direction === "capture" ? "backendErrors.windowsRecordingTab" : "backendErrors.windowsPlaybackTab",
      );
      const twin = sameCableTwin(device);
      return twin
        ? tm("backendErrors.deviceInUseNamedWithTwin", { device: device.name, twin, tab })
        : tm("backendErrors.deviceInUseNamed", { device: device.name, tab });
    }
    return tm("backendErrors.deviceInUse");
  }
  if (/native graph rejected: UnsupportedTopology/.test(error.message)) {
    return tm("backendErrors.unsupportedTopology");
  }
  const permission = /permission denied:\s*([A-Za-z]+)/i.exec(error.message);
  if (permission || (error instanceof AudioRouterRpcError && error.data?.code === "permissionDenied")) {
    const scope = permission?.[1] ?? tm("backendErrors.scopeRequired");
    return tm("backendErrors.permissionDenied", { scope });
  }
  if (
    /^(?:pipe closed|not connected|backend is disconnected|broken pipe|connection (?:reset|refused))\b/i.test(
      error.message,
    )
  )
    return lostBackend();
  if (!(error instanceof AudioRouterRpcError) || !error.data) {
    // A plain Error can still carry a bare wire code first ("invalidRoot …").
    // Show the localized sentence for it instead of the code. Wire codes are
    // camelCase and start lowercase, so a normal sentence ("Play stopped") is
    // not mistaken for one.
    const leadingCode = /^([a-z][A-Za-z]+)\b/.exec(error.message.trim())?.[1];
    if (leadingCode) {
      const messages = plainErrors();
      if (Object.hasOwn(messages, leadingCode)) return messages[leadingCode];
    }
    return plainSentence(error.message);
  }
  // Already names the node and what to do there.
  if (error.data.code === "nodeNotReady") return plainSentence(error.message);
  const messages = plainErrors();
  const plain = Object.hasOwn(messages, error.data.code) ? messages[error.data.code] : undefined;
  if (plain) {
    const device = failedDevice(error);
    return device ? tm("backendErrors.namedFailure", { device: device.name, reason: plain }) : plain;
  }
  if (error.data.code === "invalidGraph")
    return tm("backendErrors.invalidGraph", { reason: plainSentence(error.message) });
  if (error.data.code === "invalidRequest") return plainSentence(error.message);
  return tm("backendErrors.unknownFailure", { reason: plainSentence(error.message) });
}

export function lostBackend(): string {
  return tm("backendErrors.lostBackend");
}

/** Translate at display time so switching language never retains an English map. */
export function plainErrors(): Record<string, string> {
  return {
    invalidArgument: tm("backendErrors.plain.invalidArgument"),
    accessDenied: tm("backendErrors.plain.accessDenied"),
    exclusiveModeOnly: tm("backendErrors.plain.exclusiveModeOnly"),
    unsupportedFormat: tm("backendErrors.plain.unsupportedFormat"),
    deviceInUse: tm("backendErrors.plain.deviceInUse"),
    serviceUnavailable: tm("backendErrors.plain.serviceUnavailable"),
    bufferConstraint: tm("backendErrors.plain.bufferConstraint"),
    other: tm("backendErrors.plain.other"),
    planExpired: tm("backendErrors.plain.planExpired"),
    planLimitReached: tm("backendErrors.plain.planLimitReached"),
    storageFailure: tm("backendErrors.plain.storageFailure"),
    corruptDatabase: tm("backendErrors.plain.corruptDatabase"),
    deviceUnavailable: tm("backendErrors.plain.deviceUnavailable"),
    notFound: tm("backendErrors.plain.notFound"),
    idempotencyConflict: tm("backendErrors.plain.idempotencyConflict"),
    noUndoAvailable: tm("backendErrors.plain.noUndoAvailable"),
    rateLimited: tm("backendErrors.plain.rateLimited"),
    internalError: tm("backendErrors.plain.internalError"),
    invalidRoot: tm("backendErrors.plain.invalidRoot"),
    tooManyCandidates: tm("backendErrors.plain.tooManyCandidates"),
    tooManyDirectories: tm("backendErrors.plain.tooManyDirectories"),
    cancelled: tm("backendErrors.plain.cancelled"),
    deadlineExceeded: tm("backendErrors.plain.deadlineExceeded"),
    io: tm("backendErrors.plain.io"),
    outsideConfiguredRoot: tm("backendErrors.plain.outsideConfiguredRoot"),
    unsupportedExtension: tm("backendErrors.plain.unsupportedExtension"),
    missing: tm("backendErrors.plain.missing"),
    tooLarge: tm("backendErrors.plain.tooLarge"),
    notPe: tm("backendErrors.plain.notPe"),
    unsupportedArchitecture: tm("backendErrors.plain.unsupportedArchitecture"),
  };
}

/** Unwrap Rust debug errors without changing the underlying diagnostic record. */
export function plainSentence(text: string): string {
  let sentence = text.trim();
  for (let wrapped = /^[A-Z]\w*\((.*)\)$/s.exec(sentence); wrapped; wrapped = /^[A-Z]\w*\((.*)\)$/s.exec(sentence)) {
    sentence = wrapped[1].trim();
    if (sentence.startsWith('"') && sentence.endsWith('"')) sentence = sentence.slice(1, -1).replace(/\\"/g, '"');
  }
  if (!sentence) return tm("backendErrors.emptyFailure");
  sentence = sentence.charAt(0).toUpperCase() + sentence.slice(1);
  return /[.!?…。！？]$/.test(sentence) ? sentence : `${sentence}.`;
}

/** Identifies a graph conflict without guessing from localized text. */
export function isRevisionConflict(error: unknown): boolean {
  return error instanceof AudioRouterRpcError && error.data?.code === "revisionConflict";
}

/** A commit that needs its session stopped first, identified by its code. */
export function isSessionNotStopped(error: unknown): boolean {
  return error instanceof AudioRouterRpcError && error.data?.code === "sessionNotStopped";
}

export type UiBackendSnapshot = {
  status: StatusSnapshot;
  diagnostics: DiagnosticsSnapshot;
  session: Session;
  discovery: DiscoveryDocument | null;
};

/** The UI consumes snapshots, keeping protocol and native transport details out of React. */
export interface UiBackend {
  readonly connected: boolean;
  snapshot(sessionId?: string): Promise<UiBackendSnapshot>;
  refreshDiagnostics(): Promise<DiagnosticsSnapshot>;
  subscribe(
    afterSequence?: number,
    sessionId?: string,
    backendEpoch?: number,
    categories?: StateEventCategory[],
  ): Promise<EventsSubscribeResult>;
  inspectRoute(destinationNode: string, sessionId?: string): Promise<RouteInspection | null>;
  planGraph(candidate: Session): Promise<GraphPlanResult>;
  commitGraph(
    planId: string,
    baseRevision: number,
    idempotencyKey: string,
    acknowledgments?: string[],
    requireStoppedSessionId?: string,
  ): Promise<GraphCommitResult>;
  listGraphHistory(sessionId: string, cursor?: string, limit?: number): Promise<GraphHistoryPage>;
  undoGraphPlan(sessionId: string, baseRevision: number): Promise<GraphUndoPlanResult>;
  beginAudioUpload(fileName: string, sizeBytes: number): Promise<MethodResult["audioMedia.beginUpload"]>;
  uploadAudioChunk(
    uploadId: string,
    chunkIndex: number,
    dataBase64: string,
  ): Promise<MethodResult["audioMedia.uploadChunk"]>;
  finishAudioUpload(uploadId: string): Promise<MethodResult["audioMedia.finishUpload"]>;
  importTemporaryRecording(recordingId: string): Promise<MethodResult["audioMedia.importTemporaryRecording"]>;
  transportAudioSource(
    sessionId: string,
    nodeId: string,
    action: "play" | "pause" | "stop" | "status",
  ): Promise<MethodResult["audioSources.transport"]>;
  /** Soundboard: press or release a slot, stop one or all, and read which slots play. */
  soundboardTrigger?(
    sessionId: string,
    nodeId: string,
    slot: number,
    action?: "press" | "release",
  ): Promise<MethodResult["soundboard.trigger"]>;
  soundboardStop?(sessionId: string, nodeId: string, slot?: number): Promise<MethodResult["soundboard.stop"]>;
  soundboardStatus?(sessionId: string, nodeId: string): Promise<MethodResult["soundboard.status"]>;
  /** Instrument: MIDI keyboards connected now, and the notes the on-screen keyboard sends. */
  midiDevices?(): Promise<MethodResult["midi.devices"]>;
  midiSendEvents?(
    sessionId: string,
    nodeId: string,
    events: MethodParams["midi.sendEvents"]["events"],
  ): Promise<MethodResult["midi.sendEvents"]>;
  /** Retry a plugin silenced for passing a recording device's audio through unchanged. */
  resumePlugin?(sessionId: string, nodeId: string): Promise<MethodResult["plugins.resume"]>;
  /** Give a plugin node its declared auxiliary (VST3) or key-labelled (VST2) input as a named sidechain port. */
  addPluginSidechainPort?(sessionId: string, nodeId: string): Promise<MethodResult["plugins.addSidechainPort"]>;
  /** Remove a plugin node's sidechain port; refused while a connection uses it. */
  removePluginSidechainPort?(sessionId: string, nodeId: string): Promise<MethodResult["plugins.removeSidechainPort"]>;
  /** Bounded VST2 programs of a plugin in a playing route. */
  listPluginPrograms?(sessionId: string, nodeId: string): Promise<MethodResult["plugins.programs"]>;
  /** Select one VST2 program by its bounded index. */
  selectPluginProgram?(
    sessionId: string,
    nodeId: string,
    program: number,
  ): Promise<MethodResult["plugins.selectProgram"]>;
  /** Apply a VST2 .fxp or .fxb preset from the plugin's own directory. */
  applyPluginPreset?(
    sessionId: string,
    nodeId: string,
    presetPath: string,
  ): Promise<MethodResult["plugins.applyPreset"]>;
  soundLibraryList?(): Promise<MethodResult["soundLibrary.list"]>;
  soundLibraryRead?(id: string): Promise<MethodResult["soundLibrary.read"]>;
  transportTimeShift?(
    sessionId: string,
    nodeId: string,
    action: MethodParams["timeShift.transport"]["action"],
  ): Promise<MethodResult["timeShift.transport"]>;
  listRecordings(sessionId?: string): Promise<RecordingRow[]>;
  listRecorders(): Promise<RecorderStatus[]>;
  listSessions(): Promise<Session[]>;
  getActiveSession?(): Promise<MethodResult["sessions.active.get"]>;
  setActiveSession?(sessionId: string): Promise<MethodResult["sessions.active.set"]>;
  /** `nodes.set`, the same method the API tab's request builder generates (REST `POST /api/v1/nodes/set`). */
  setNode?(params: MethodParams["nodes.set"]): Promise<MethodResult["nodes.set"]>;
  listApplications(): Promise<ApplicationRow[]>;
  /** OBS Studio (DEC-22): facts from OBS, or its saved setup while it is closed. */
  obsStatus?(): Promise<MethodResult["obs.status"]>;
  /** Ask the backend to read OBS again; the next obsStatus shows the result. */
  obsRefresh?(): Promise<MethodResult["obs.refresh"]>;
  /** Without a password, the backend reads it from OBS settings on this PC. */
  obsConnect?(password?: string): Promise<MethodResult["obs.connect"]>;
  obsDisconnect?(): Promise<MethodResult["obs.disconnect"]>;
  obsPreview?(changes: MethodParams["obs.preview"]["changes"]): Promise<MethodResult["obs.preview"]>;
  obsApply?(previewId: string): Promise<MethodResult["obs.apply"]>;
  obsRestore?(): Promise<MethodResult["obs.restore"]>;
  listDevices(includeInactive?: boolean): Promise<DeviceListItem[]>;
  prepareNativeEndpoint?(
    sessionId: string,
    captureEndpointId: string,
    renderEndpointId: string,
  ): Promise<import("@audiorouter/contracts").NativeEndpointPrepareResult>;
  prepareNativeOutputs?(
    sessionId: string,
    generation: number | undefined,
    renderEndpointIds: string[],
  ): Promise<NativeOutputFanoutPrepareResult>;
  prepareNativeMultiInputs?(
    sessionId: string,
    generation: number | undefined,
    sources: import("@audiorouter/contracts").NativeMultiInputSourceBinding[],
  ): Promise<NativeMultiInputPrepareResult>;
  /**
   * Prepare the session for Play from the devices stored on its nodes. The backend picks the worker (one rule,
   * shared with REST and MCP). With a `candidate` (an unsaved edit) it prepares only a route the single-endpoint
   * worker plays and answers `prepared: false` for any other shape.
   */
  prepareNativePaths?(
    sessionId: string,
    candidate?: Session,
  ): Promise<import("@audiorouter/contracts").NativePathsPrepareResult>;
  rebindNativeEndpoint?(
    sessionId: string,
    captureEndpointId: string,
    renderEndpointId: string,
  ): Promise<import("@audiorouter/contracts").NativeEndpointRebindResult>;
  detachNativeEndpoint?(sessionId: string): Promise<import("@audiorouter/contracts").NativeEndpointDetachResult>;
  detachNativeDuplex?(sessionId: string): Promise<import("@audiorouter/contracts").NativeDuplexDetachResult>;
  prepareNativeApplication?(
    params: Omit<import("@audiorouter/contracts").MethodParams["nativeApplications.prepare"], "creationTime100ns"> & {
      creationTime100ns: string | null;
    },
  ): Promise<import("@audiorouter/contracts").NativeApplicationPrepareResult>;
  pumpNativeEndpoint?(
    sessionId: string,
    generation: number,
    maxPackets?: number,
  ): Promise<import("@audiorouter/contracts").NativeEndpointPumpResult>;
  pumpNativeDuplex?(
    sessionId: string,
    generation: number,
    maxInputQuanta?: number,
    maxOutputPackets?: number,
  ): Promise<import("@audiorouter/contracts").NativeDuplexPumpResult>;
  pumpNativeRenderSource?(
    sessionId: string,
    generation: number,
    maxQuanta?: number,
  ): Promise<NativeRenderSourcePumpResult>;
  pumpNativeMultiInputs?(
    sessionId: string,
    generation: number,
    maxPackets?: number,
  ): Promise<NativeMultiInputPumpResult>;
  bindNativeMultiInputBranches?(
    sessionId: string,
    generation: number,
    branchNodeIds: string[],
  ): Promise<NativeMultiInputBranchBindingResult>;
  listProcessors(): Promise<DiscoveryDocument["processors"]>;
  processorResponse(params: ProcessorResponseParams): Promise<ProcessorResponse>;
  listPresets(): Promise<DiscoveryDocument["presets"]>;
  scanPlugins(directory: string, shellPath?: string): Promise<PluginScanResult>;
  listPlugins(directory: string): Promise<PluginScanResult>;
  /** Every remembered scan (persisted by the backend); optional for older backends. */
  pluginInventory?(): Promise<MethodResult["plugins.inventory"]>;
  /** Capture a playing plugin node state and store it; returns its stateId. */
  savePluginState?(sessionId: string, nodeId: string): Promise<MethodResult["plugins.saveState"]>;
  retryPlugins(directory: string, idempotencyKey: string): Promise<PluginScanResult>;
  inspectPlugin(path: string): Promise<PluginScanEntry>;
  describePluginParameters(path: string, classId?: string): Promise<PluginParametersResult>;
  preparePluginUpdate(
    nodeId: string,
    sessionId?: string,
    resetState?: boolean,
  ): Promise<import("@audiorouter/contracts").MethodResult["plugins.prepareUpdate"]>;
  listVirtualDevices(): Promise<VirtualDeviceInfo[]>;
  planVirtualDevice(operation: VirtualDeviceOperation): Promise<VirtualDevicePlanResult>;
  applyVirtualDevice(planId: string, idempotencyKey: string): Promise<VirtualDeviceApplyResult>;
  provisionVirtualDevice(
    busId: string,
    instanceId: string,
    idempotencyKey: string,
  ): Promise<VirtualDeviceProvisionResult>;
  removeVirtualDevice(busId: string, idempotencyKey: string): Promise<VirtualDeviceRemoveResult>;
  listVirtualRoutes(): Promise<VirtualRouteListResult>;
  replaceVirtualRoutes(
    baseRevision: number,
    routes: VirtualBusRoute[],
    idempotencyKey: string,
  ): Promise<VirtualRouteReplaceResult>;
  previewRecording(recordingId: string): Promise<RecordingPreviewResult>;
  getRecordingRecovery(recordingId: string): Promise<RecordingRecoverySingleResult>;
  listRecordingRecovery(): Promise<RecordingRecoveryList>;
  revealRecording(recordingId: string): Promise<RecordingRevealResult>;
  setRecordingMetadata(
    recordingId: string,
    metadata: { title?: string | null; artist?: string | null; comment?: string | null; idempotencyKey?: string },
  ): Promise<RecordingMetadataResult>;
  renameRecording(recordingId: string, newPath: string, idempotencyKey?: string): Promise<RecordingRenameResult>;
  setPrivacyMute(muted: boolean, idempotencyKey?: string): Promise<PrivacyMuteResult>;
  clearRecoverySafeMode(idempotencyKey?: string): Promise<RecoveryClearResult>;
  osTransition?(transition: OsTransition, idempotencyKey?: string): Promise<OsTransitionResult>;
  removeRecordingEntry(recordingId: string, idempotencyKey?: string): Promise<RecordingRemoveResult>;
  recycleRecording(recordingId: string, confirm: boolean, idempotencyKey?: string): Promise<RecordingRecycleResult>;
  createRecorder(params: MethodParams["recorders.create"]): Promise<RecorderCreateResult>;
  /** One-click Record / Stop on a Recorder node, using its own settings. */
  startNodeRecording(
    sessionId: string,
    nodeId: string,
    idempotencyKey: string,
  ): Promise<MethodResult["recorders.startRecording"]>;
  stopNodeRecording(
    sessionId: string,
    nodeId: string,
    idempotencyKey: string,
    /** Only stop when this exact temporary take still owns the node. */
    expectedRecorderId?: string,
  ): Promise<MethodResult["recorders.stopRecording"]>;
  /** The approved recording folder (null until chosen) and a suggestion. */
  getRecordingRoot?(): Promise<MethodResult["recordings.getRoot"]>;
  /** Whether the user allowed this app to open audio devices on Play. */
  getDeviceAccess?(): Promise<MethodResult["devices.getAccess"]>;
  /** Give or withdraw that one-time consent (desktop window only). */
  setDeviceAccess?(allowed: boolean, idempotencyKey: string): Promise<MethodResult["devices.setAccess"]>;
  /** Approve a local recording folder, creating it when asked. */
  setRecordingRoot?(root: string, create: boolean, idempotencyKey: string): Promise<MethodResult["recordings.setRoot"]>;
  // The backend requires a key for every lifecycle call; the adapter must never
  // rely on an optional parameter to omit it.
  armRecorder(sessionId: string, idempotencyKey: string, nodeId?: string): Promise<RecorderLifecycleResult>;
  startRecorder(
    sessionId: string,
    frame: number,
    idempotencyKey: string,
    nodeId?: string,
  ): Promise<RecorderLifecycleResult>;
  pauseRecorder(
    sessionId: string,
    frame: number,
    idempotencyKey: string,
    nodeId?: string,
  ): Promise<RecorderLifecycleResult>;
  resumeRecorder(
    sessionId: string,
    frame: number,
    idempotencyKey: string,
    nodeId?: string,
  ): Promise<RecorderLifecycleResult>;
  splitRecorder(
    sessionId: string,
    frame: number,
    idempotencyKey: string,
    nodeId?: string,
  ): Promise<RecorderLifecycleResult>;
  stopRecorder(
    sessionId: string,
    frame: number,
    idempotencyKey: string,
    nodeId?: string,
  ): Promise<RecorderLifecycleResult>;
  createSession(session: Session, idempotencyKey?: string): Promise<SessionCreateResult>;
  listSessionGoals?(): Promise<MethodResult["sessions.goals"]>;
  createSessionFromGoal?(
    params: MethodParams["sessions.createFromGoal"],
  ): Promise<MethodResult["sessions.createFromGoal"]>;
  listSavedVersions?(sessionId: string): Promise<MethodResult["graph.versions"]>;
  restoreVersionPlan?(
    sessionId: string,
    baseRevision: number,
    revision: number,
  ): Promise<MethodResult["graph.restorePlan"]>;
  compareNodes?(params: MethodParams["nodes.compare"]): Promise<MethodResult["nodes.compare"]>;
  listToolPresets?(kind: string): Promise<MethodResult["toolPresets.list"]>;
  saveToolPreset?(params: MethodParams["toolPresets.save"]): Promise<MethodResult["toolPresets.save"]>;
  deleteToolPreset?(params: MethodParams["toolPresets.delete"]): Promise<MethodResult["toolPresets.delete"]>;
  duplicateSession(
    sourceSessionId: string,
    sessionId: string,
    name?: string,
    idempotencyKey?: string,
  ): Promise<SessionCreateResult>;
  deleteSession(sessionId: string, idempotencyKey?: string): Promise<SessionDeleteResult>;
  startSession(sessionId: string, idempotencyKey?: string, candidate?: Session): Promise<SessionStartResult>;
  resetMeter?(sessionId: string, nodeId: string): Promise<{ sessionId: string; nodeId: string; reset: boolean }>;
  stopSession(sessionId: string, idempotencyKey?: string): Promise<SessionStopResult>;
  exportSession(sessionId: string): Promise<Session>;
  exportRawSession?(sessionId: string): Promise<import("@audiorouter/contracts").RawSessionExport>;
  exportSessionFile(sessionId: string, path: string, replace?: boolean): Promise<SessionFileExportResult>;
  importSessionFile(path: string): Promise<SessionFileImportResult>;
  planSessionImport(session: Session): Promise<SessionImportPlanResult>;
  commitSessionImport(planId: string, idempotencyKey: string): Promise<SessionImportCommitResult>;
  getStartup(): Promise<StartupStatus>;
  /** AudioRouter cable driver status (spec 17 §7.1); read-only. */
  getVirtualCableStatus?(): Promise<VirtualCableStatus>;
  /** Saved sessions judged against the active devices (UI-27); read-only. */
  checkSetup?(): Promise<SetupCheckResult>;
  /** Native shell only; requests a UAC prompt for the fixed driver helper. */
  manageVirtualCable?(request: CableManagementRequest): Promise<unknown>;
  /** Native shell only; false when this installation has no cable driver package. */
  virtualCableManagementAvailable?(): Promise<boolean>;
  /** Native shell only; presentation text such as the tray follows the choice. */
  setUiLanguage?(language: string | null): Promise<void>;
  planStartup(enabled: boolean): Promise<StartupPlanResult>;
  applyStartup(planId: string, idempotencyKey: string): Promise<StartupApplyResult>;
  registerStartup?(enabled: boolean): Promise<string>;
  startupRegistrationStatus?(): Promise<"registered" | "unregistered">;
  listClients(params?: MethodParams["clients.list"]): Promise<ClientRow[]>;
  authorizeClient(
    clientId: string,
    role: "observer" | "editor" | "operator",
    idempotencyKey: string,
    /** Also let this client control recordings (A1); omitted means no. */
    allowRecording?: boolean,
    /** Guard against a newer grant. Null expects no row, including revoked rows. */
    expectedEnrollmentVersion?: string | null,
  ): Promise<ClientAuthorizeResult>;
  revokeClient(clientId: string, idempotencyKey: string): Promise<ClientRevokeResult>;
  /** Opt-in verbose logging (P2-3); absent when there is no backend. */
  getVerboseDiagnostics?(): Promise<VerboseDiagnosticsStatus>;
  setVerboseDiagnostics?(enabled: boolean): Promise<VerboseDiagnosticsStatus>;
}

export type UiSnapshotState = {
  snapshot: UiBackendSnapshot | null;
  stale: boolean;
  error: string | null;
};

/** Keeps the last known state visible across a failed refresh or reconnect. */
export class SnapshotCache {
  private state: UiSnapshotState = { snapshot: null, stale: true, error: null };
  private refreshGeneration = 0;

  current(): UiSnapshotState {
    return this.state;
  }

  async refresh(backend: UiBackend, sessionId?: string, options: { startup?: boolean } = {}): Promise<UiSnapshotState> {
    const generation = ++this.refreshGeneration;
    let lastError: unknown;
    // A full integrity check can delay the startup pipe. Keep the initial
    // loading state while retrying; ordinary refreshes retain their short bound.
    const deadline = Date.now() + 30_000;
    for (let attempt = 0; ; attempt += 1) {
      if (generation !== this.refreshGeneration) return this.state;
      try {
        const snapshot = await backend.snapshot(sessionId);
        if (generation !== this.refreshGeneration) return this.state;
        this.state = { snapshot, stale: false, error: null };
        return this.state;
      } catch (error) {
        if (generation !== this.refreshGeneration) return this.state;
        lastError = error;
        // Only a backend that has not answered yet (pipe race, integrity
        // check) earns the long startup wait; an error it answered with is
        // shown after the ordinary attempts.
        const waiting = options.startup && !(error instanceof AudioRouterRpcError);
        if (waiting ? Date.now() >= deadline : attempt >= 2) break;
        const delay = waiting
          ? Math.min(2000, 100 * 2 ** Math.min(attempt, 5), Math.max(0, deadline - Date.now()))
          : 100 * (attempt + 1);
        await new Promise<void>((resolve) => setTimeout(resolve, delay));
      }
    }
    if (generation !== this.refreshGeneration) return this.state;
    this.state = {
      ...this.state,
      stale: true,
      error: formatUiError(lastError, "Backend refresh failed"),
    };
    return this.state;
  }
}

const disconnectedStatus: StatusSnapshot = {
  build: "preview",
  audio: "unavailable",
  deviceDiscovery: "available",
  reason: "The control backend is disconnected.",
  storage: "memory",
  sessionCount: 1,
  activeSessionCount: 0,
  activeSessionIds: [],
  privacyMute: {
    muted: true,
    persistence: "memory",
    audioEffect: "process-local-when-realtime-backend-is-available",
  },
  recovery: { safeMode: false, recentCrashes: 0, persistence: "memory" },
  eventCursor: { backendEpoch: 0, latestSequence: 0 },
};

const disconnectedDiagnostics: DiagnosticsSnapshot = {
  build: "preview",
  backend: "control-plane",
  storage: "memory",
  audio: { state: "unavailable", reason: "The control backend is disconnected." },
  nativeAdapter: "implemented-not-activated",
  nativeAdapterKind: null,
  nativeSessionId: null,
  schedulerTelemetry: null,
  nodeTelemetry: [],
  applicationCaptureStates: [],
  privacyMute: { muted: true, persistence: "memory" },
  recovery: { safeMode: false, recentCrashes: 0, persistence: "memory" },
  eventLog: { latestSequence: 0, retained: 0 },
  redacted: true,
};

/** Safe startup backend: it only returns local fixture data and has no mutation methods. */
export function createDisconnectedBackend(session: Session = demoSession): UiBackend {
  return {
    connected: false,
    async snapshot() {
      return { status: disconnectedStatus, diagnostics: disconnectedDiagnostics, session, discovery: null };
    },
    async refreshDiagnostics() {
      return disconnectedDiagnostics;
    },
    async subscribe() {
      return { backendEpoch: 0, events: [], nextSequence: 0 };
    },
    async inspectRoute() {
      return null;
    },
    async planGraph() {
      throw new Error("The backend is disconnected; graph changes are unavailable.");
    },
    async commitGraph() {
      throw new Error("The backend is disconnected; graph changes are unavailable.");
    },
    async listGraphHistory() {
      return { items: [], nextCursor: null };
    },
    async undoGraphPlan() {
      throw new Error("The backend is disconnected; undo is unavailable.");
    },
    async beginAudioUpload() {
      throw new Error("The backend is disconnected; audio import is unavailable.");
    },
    async uploadAudioChunk() {
      throw new Error("The backend is disconnected; audio import is unavailable.");
    },
    async finishAudioUpload() {
      throw new Error("The backend is disconnected; audio import is unavailable.");
    },
    async importTemporaryRecording() {
      throw new Error("The backend is disconnected; temporary audio import is unavailable.");
    },
    async transportAudioSource() {
      throw new Error("The backend is disconnected; audio playback is unavailable.");
    },
    async listRecordings() {
      return [];
    },
    async listRecorders() {
      return [];
    },
    async listSessions() {
      return demoSessions;
    },
    async listApplications() {
      return [];
    },
    async listDevices() {
      return [];
    },
    async listProcessors() {
      throw new Error("The backend is disconnected; processor catalog is unavailable.");
    },
    async processorResponse() {
      throw new Error("The backend is disconnected; processor response is unavailable.");
    },
    async listPresets() {
      throw new Error("The backend is disconnected; preset catalog is unavailable.");
    },
    async scanPlugins() {
      throw new Error("The backend is disconnected; plugin scanning is unavailable.");
    },
    async listPlugins() {
      throw new Error("The backend is disconnected; plugin inventory is unavailable.");
    },
    async retryPlugins() {
      throw new Error("The backend is disconnected; plugin scan retry is unavailable.");
    },
    async inspectPlugin() {
      throw new Error("The backend is disconnected; plugin inspection is unavailable.");
    },
    async describePluginParameters() {
      throw new Error("The backend is disconnected; plugin parameter discovery is unavailable.");
    },
    async preparePluginUpdate() {
      throw new Error("Plugin recovery requires the connected native backend.");
    },
    async listVirtualDevices() {
      return [];
    },
    async planVirtualDevice(operation) {
      return {
        planId: "unavailable",
        expiresInMs: 1,
        operation,
        availability: { status: "unavailable", reason: "demo backend has no managed virtual driver" },
        requiredScopes: ["deviceAdministration"],
        warnings: ["demo backend cannot provision virtual endpoints"],
      };
    },
    async applyVirtualDevice() {
      throw new Error("demo backend has no managed virtual driver");
    },
    async provisionVirtualDevice() {
      throw new Error("demo backend has no managed virtual driver");
    },
    async removeVirtualDevice() {
      throw new Error("demo backend has no managed virtual driver");
    },
    async listVirtualRoutes() {
      return { revision: 0, routes: [] };
    },
    async replaceVirtualRoutes() {
      throw new Error("demo backend has no managed virtual route control");
    },
    async previewRecording() {
      throw new Error("The backend is disconnected; recording preview is unavailable.");
    },
    async getRecordingRecovery() {
      throw new Error("The backend is disconnected; recording recovery is unavailable.");
    },
    async listRecordingRecovery() {
      return { items: [], nextCursor: null };
    },
    async revealRecording() {
      throw new Error("The backend is disconnected; recording reveal is unavailable.");
    },
    async setRecordingMetadata() {
      throw new Error("The backend is disconnected; recording metadata editing is unavailable.");
    },
    async renameRecording() {
      throw new Error("The backend is disconnected; recording rename is unavailable.");
    },
    async setPrivacyMute() {
      throw new Error("The backend is disconnected; privacy mute is unavailable.");
    },
    async clearRecoverySafeMode() {
      throw new Error("The backend is disconnected; recovery safe-mode clearing is unavailable.");
    },
    async osTransition() {
      throw new Error("The backend is disconnected; OS transition handling is unavailable.");
    },
    async removeRecordingEntry() {
      throw new Error("The backend is disconnected; recording removal is unavailable.");
    },
    async recycleRecording() {
      throw new Error("The backend is disconnected; recording recycle is unavailable.");
    },
    async createRecorder() {
      throw new Error("The backend is disconnected; recorder creation is unavailable.");
    },
    async startNodeRecording() {
      throw new Error("The backend is disconnected; recording is unavailable.");
    },
    async stopNodeRecording() {
      throw new Error("The backend is disconnected; recording is unavailable.");
    },
    async armRecorder() {
      throw new Error("The backend is disconnected; recorder control is unavailable.");
    },
    async startRecorder() {
      throw new Error("The backend is disconnected; recorder control is unavailable.");
    },
    async pauseRecorder() {
      throw new Error("The backend is disconnected; recorder control is unavailable.");
    },
    async resumeRecorder() {
      throw new Error("The backend is disconnected; recorder control is unavailable.");
    },
    async splitRecorder() {
      throw new Error("The backend is disconnected; recorder control is unavailable.");
    },
    async stopRecorder() {
      throw new Error("The backend is disconnected; recorder control is unavailable.");
    },
    async createSession() {
      throw new Error("The backend is disconnected; session creation is unavailable.");
    },
    async duplicateSession() {
      throw new Error("The backend is disconnected; session duplication is unavailable.");
    },
    async deleteSession() {
      throw new Error("The backend is disconnected; session deletion is unavailable.");
    },
    async startSession() {
      throw new Error("The backend is disconnected; session start is unavailable.");
    },
    async stopSession() {
      throw new Error("The backend is disconnected; session stop is unavailable.");
    },
    async exportSession() {
      throw new Error("The backend is disconnected; session export is unavailable.");
    },
    async exportSessionFile() {
      throw new Error("The backend is disconnected; saving a session file is unavailable.");
    },
    async importSessionFile() {
      throw new Error("The backend is disconnected; opening a session file is unavailable.");
    },
    async planSessionImport() {
      throw new Error("The backend is disconnected; session import is unavailable.");
    },
    async commitSessionImport() {
      throw new Error("The backend is disconnected; session import is unavailable.");
    },
    async getStartup() {
      return { enabled: false, registration: "unavailable", reason: "The control backend is disconnected." };
    },
    async getVirtualCableStatus() {
      throw new Error("The backend is disconnected; cable status is unavailable.");
    },
    async checkSetup() {
      throw new Error("The backend is disconnected; the setup check is unavailable.");
    },
    async planStartup() {
      throw new Error("The backend is disconnected; startup planning is unavailable.");
    },
    async applyStartup() {
      throw new Error("The backend is disconnected; startup apply is unavailable.");
    },
    async listClients() {
      return [];
    },
    async authorizeClient() {
      throw new Error("The backend is disconnected; client authorization is unavailable.");
    },
    async revokeClient() {
      throw new Error("The backend is disconnected; client revocation is unavailable.");
    },
  };
}

const MAX_UI_PAGES = 10_000;

type PagedRequest = (cursor: string | null) => Promise<unknown>;

/** Collects bounded API pages while rejecting a broken/non-advancing cursor. */
async function collectPagedRows<T>(request: PagedRequest): Promise<T[]> {
  const rows: T[] = [];
  let cursor: string | null = null;
  const seenCursors = new Set<string>();

  for (let pageNumber = 0; pageNumber < MAX_UI_PAGES; pageNumber += 1) {
    const result = await request(cursor);
    if (Array.isArray(result)) return rows.concat(result as T[]);
    if (!result || typeof result !== "object") {
      throw new Error("The backend returned an invalid paged inventory response.");
    }
    const page = result as { items?: unknown; nextCursor?: unknown };
    if (!Array.isArray(page.items)) {
      throw new Error("The backend returned an invalid paged inventory response.");
    }
    rows.push(...(page.items as T[]));
    const nextCursor = page.nextCursor;
    if (nextCursor === null || nextCursor === undefined) return rows;
    if (typeof nextCursor !== "string" || nextCursor.length === 0 || seenCursors.has(nextCursor)) {
      throw new Error("The backend returned a non-advancing inventory cursor.");
    }
    seenCursors.add(nextCursor);
    cursor = nextCursor;
  }
  throw new Error("The backend returned too many inventory pages.");
}

/** Adapter for a future framed/local transport implementation. */
export function createLiveBackend(
  client: AudioRouterClient,
  sessionId: string,
  registerStartup?: (enabled: boolean) => Promise<string>,
  startupRegistrationStatus?: () => Promise<"registered" | "unregistered">,
  manageVirtualCable?: (request: CableManagementRequest) => Promise<unknown>,
  virtualCableManagementAvailable?: () => Promise<boolean>,
  setUiLanguage?: (language: string | null) => Promise<void>,
): UiBackend {
  return {
    connected: true,
    async snapshot(selectedSessionId = sessionId) {
      const [status, diagnostics, discovery, session] = await Promise.all([
        client.request("status.get", undefined),
        client.request("system.diagnostics", undefined),
        client.request("system.describe", undefined),
        client.request("sessions.get", { sessionId: selectedSessionId }),
      ]);
      return { status, diagnostics, discovery, session };
    },
    async refreshDiagnostics() {
      return client.request("system.diagnostics", undefined);
    },
    async subscribe(afterSequence = 0, sessionId, backendEpoch, categories) {
      return client.request("events.subscribe", {
        afterSequence,
        limit: 500,
        ...(backendEpoch === undefined ? {} : { backendEpoch }),
        ...(sessionId === undefined ? {} : { sessionId }),
        ...(categories === undefined ? {} : { categories }),
      });
    },
    async inspectRoute(destinationNode, selectedSessionId = sessionId) {
      return client.request("routes.inspect", { sessionId: selectedSessionId, destinationNode });
    },
    async planGraph(candidate) {
      return client.request("graph.plan", {
        sessionId: candidate.id,
        baseRevision: candidate.revision,
        candidate,
      });
    },
    async commitGraph(planId, baseRevision, idempotencyKey, acknowledgments, requireStoppedSessionId) {
      return client.request("graph.commit", {
        planId,
        baseRevision,
        idempotencyKey,
        ...(acknowledgments === undefined ? {} : { acknowledgments }),
        ...(requireStoppedSessionId === undefined ? {} : { requireStoppedSessionId }),
      });
    },
    async listGraphHistory(historySessionId, cursor, limit) {
      return client.request("graph.history", {
        sessionId: historySessionId,
        ...(cursor === undefined ? {} : { cursor }),
        ...(limit === undefined ? {} : { limit }),
      });
    },
    async undoGraphPlan(undoSessionId, baseRevision) {
      return client.request("graph.undoPlan", { sessionId: undoSessionId, baseRevision });
    },
    async beginAudioUpload(fileName, sizeBytes) {
      return client.request("audioMedia.beginUpload", { fileName, sizeBytes });
    },
    async uploadAudioChunk(uploadId, chunkIndex, dataBase64) {
      return client.request("audioMedia.uploadChunk", { uploadId, chunkIndex, dataBase64 });
    },
    async finishAudioUpload(uploadId) {
      return client.request("audioMedia.finishUpload", { uploadId });
    },
    async importTemporaryRecording(recordingId) {
      return client.request("audioMedia.importTemporaryRecording", { recordingId });
    },
    async soundboardTrigger(currentSessionId, nodeId, slot, action = "press") {
      return client.request("soundboard.trigger", { sessionId: currentSessionId, nodeId, slot, action });
    },
    async soundboardStop(currentSessionId, nodeId, slot) {
      return client.request("soundboard.stop", {
        sessionId: currentSessionId,
        nodeId,
        ...(slot === undefined ? {} : { slot }),
      });
    },
    async soundboardStatus(currentSessionId, nodeId) {
      return client.request("soundboard.status", { sessionId: currentSessionId, nodeId });
    },
    async midiDevices() {
      return client.request("midi.devices", undefined);
    },
    async midiSendEvents(currentSessionId, nodeId, events) {
      return client.request("midi.sendEvents", { sessionId: currentSessionId, nodeId, events });
    },
    async resumePlugin(currentSessionId, nodeId) {
      return client.request("plugins.resume", { sessionId: currentSessionId, nodeId });
    },
    async addPluginSidechainPort(currentSessionId, nodeId) {
      return client.request("plugins.addSidechainPort", { sessionId: currentSessionId, nodeId });
    },
    async removePluginSidechainPort(currentSessionId, nodeId) {
      return client.request("plugins.removeSidechainPort", { sessionId: currentSessionId, nodeId });
    },
    async listPluginPrograms(currentSessionId, nodeId) {
      return client.request("plugins.programs", { sessionId: currentSessionId, nodeId });
    },
    async selectPluginProgram(currentSessionId, nodeId, program) {
      return client.request("plugins.selectProgram", { sessionId: currentSessionId, nodeId, program });
    },
    async applyPluginPreset(currentSessionId, nodeId, presetPath) {
      return client.request("plugins.applyPreset", { sessionId: currentSessionId, nodeId, presetPath });
    },
    async soundLibraryList() {
      return client.request("soundLibrary.list", undefined);
    },
    async soundLibraryRead(id) {
      return client.request("soundLibrary.read", { id });
    },
    async transportTimeShift(currentSessionId, nodeId, action) {
      return client.request("timeShift.transport", { sessionId: currentSessionId, nodeId, action });
    },
    async transportAudioSource(currentSessionId, nodeId, action) {
      return client.request("audioSources.transport", { sessionId: currentSessionId, nodeId, action });
    },
    async listRecordings(recordingSessionId = sessionId) {
      return collectPagedRows((cursor) =>
        client.request(
          "recordings.list",
          cursor === null
            ? { sessionId: recordingSessionId, limit: 500 }
            : { sessionId: recordingSessionId, limit: 500, cursor },
        ),
      );
    },
    async listRecorders() {
      return client.request("recorders.list", undefined);
    },
    async listSessions() {
      return collectPagedRows((cursor) =>
        client.request("sessions.list", cursor === null ? { limit: 500 } : { limit: 500, cursor }),
      );
    },
    async getActiveSession() {
      return client.request("sessions.active.get", undefined);
    },
    async setNode(params) {
      return client.request("nodes.set", params);
    },
    async setActiveSession(sessionId) {
      return client.request("sessions.active.set", { sessionId, idempotencyKey: uiIdempotencyKey("session-select") });
    },
    async listApplications() {
      return client.request("applications.list", undefined);
    },
    async obsStatus() {
      return client.request("obs.status", undefined);
    },
    async obsRefresh() {
      return client.request("obs.refresh", undefined);
    },
    async obsConnect(password) {
      return client.request("obs.connect", {
        ...(password ? { password } : {}),
        idempotencyKey: uiIdempotencyKey("obs-connect"),
      });
    },
    async obsDisconnect() {
      return client.request("obs.disconnect", { idempotencyKey: uiIdempotencyKey("obs-disconnect") });
    },
    async obsPreview(changes) {
      return client.request("obs.preview", { changes });
    },
    async obsApply(previewId) {
      return client.request("obs.apply", { previewId, idempotencyKey: uiIdempotencyKey("obs-apply") });
    },
    async obsRestore() {
      return client.request("obs.restore", { idempotencyKey: uiIdempotencyKey("obs-restore") });
    },
    async listDevices(includeInactive = false) {
      const devices: DeviceListItem[] = await collectPagedRows((cursor) =>
        client.request("devices.list", {
          limit: 500,
          ...(cursor === null ? {} : { cursor }),
          ...(includeInactive ? { includeInactive: true } : {}),
        }),
      );
      rememberDeviceNames(devices);
      return devices;
    },
    async prepareNativeEndpoint(currentSessionId, captureEndpointId, renderEndpointId) {
      return client.request("nativeEndpoints.prepare", {
        sessionId: currentSessionId,
        captureEndpointId,
        renderEndpointId,
      });
    },
    async prepareNativeOutputs(currentSessionId, generation, renderEndpointIds) {
      return client.request("nativeOutputs.prepare", {
        sessionId: currentSessionId,
        generation,
        renderEndpointIds,
      });
    },
    async prepareNativeMultiInputs(currentSessionId, generation, sources) {
      return client.request("nativeMultiInputs.prepare", {
        sessionId: currentSessionId,
        generation,
        sources,
      });
    },
    async prepareNativePaths(currentSessionId, candidate) {
      return client.request("nativePaths.prepare", {
        sessionId: currentSessionId,
        ...(candidate ? { candidate } : {}),
      });
    },
    async rebindNativeEndpoint(currentSessionId, captureEndpointId, renderEndpointId) {
      return client.request("nativeEndpoints.rebind", {
        sessionId: currentSessionId,
        captureEndpointId,
        renderEndpointId,
      });
    },
    async detachNativeEndpoint(currentSessionId) {
      return client.request("nativeEndpoints.detach", { sessionId: currentSessionId });
    },
    async detachNativeDuplex(currentSessionId) {
      return client.request("nativeDuplex.detach", { sessionId: currentSessionId });
    },
    async prepareNativeApplication(params) {
      return client.request(
        "nativeApplications.prepare",
        params as import("@audiorouter/contracts").MethodParams["nativeApplications.prepare"],
      );
    },
    async pumpNativeEndpoint(currentSessionId, generation, maxPackets = 64) {
      return client.request("nativeEndpoints.pump", { sessionId: currentSessionId, generation, maxPackets });
    },
    async pumpNativeDuplex(currentSessionId, generation, maxInputQuanta = 64, maxOutputPackets = 64) {
      return client.request("nativeDuplex.pump", {
        sessionId: currentSessionId,
        generation,
        maxInputQuanta,
        maxOutputPackets,
      });
    },
    async pumpNativeRenderSource(currentSessionId, generation, maxQuanta = 64) {
      return client.request("nativeRenderSources.pump", { sessionId: currentSessionId, generation, maxQuanta });
    },
    async pumpNativeMultiInputs(currentSessionId, generation, maxPackets = 64) {
      return client.request("nativeMultiInputs.pump", { sessionId: currentSessionId, generation, maxPackets });
    },
    async bindNativeMultiInputBranches(currentSessionId, generation, branchNodeIds) {
      return client.request("nativeMultiInputs.bindBranches", {
        sessionId: currentSessionId,
        generation,
        branchNodeIds,
      });
    },
    async listProcessors() {
      return client.request("processors.list", undefined);
    },
    async processorResponse(params) {
      return client.request("processors.response", params);
    },
    async listPresets() {
      return client.request("presets.list", undefined);
    },
    async scanPlugins(directory, shellPath) {
      return client.request("plugins.scan", { directory, ...(shellPath ? { shellPath } : {}) });
    },
    async savePluginState(currentSessionId, nodeId) {
      return client.request("plugins.saveState", { sessionId: currentSessionId, nodeId });
    },
    async pluginInventory() {
      return client.request("plugins.inventory", {});
    },
    async listPlugins(directory) {
      return client.request("plugins.list", { directory });
    },
    async retryPlugins(directory, idempotencyKey) {
      return client.request("plugins.retry", { directory, idempotencyKey });
    },
    async inspectPlugin(path) {
      return client.request("plugins.inspect", { path });
    },
    async describePluginParameters(path, classId) {
      return client.request("plugins.parameters", { path, ...(classId && classId !== "default" ? { classId } : {}) });
    },
    async preparePluginUpdate(nodeId, sessionId, resetState = false) {
      return client.request("plugins.prepareUpdate", { nodeId, sessionId, resetState });
    },
    async listVirtualDevices() {
      return collectPagedRows((cursor) =>
        client.request("virtualDevices.list", cursor === null ? { limit: 500 } : { limit: 500, cursor }),
      );
    },
    async planVirtualDevice(operation) {
      return client.request("virtualDevices.plan", { operation });
    },
    async applyVirtualDevice(planId, idempotencyKey) {
      return client.request("virtualDevices.apply", { planId, idempotencyKey });
    },
    async provisionVirtualDevice(busId, instanceId, idempotencyKey) {
      return client.request("virtualDevices.provision", { busId, instanceId, idempotencyKey });
    },
    async removeVirtualDevice(busId, idempotencyKey) {
      return client.request("virtualDevices.remove", { busId, idempotencyKey });
    },
    async listVirtualRoutes() {
      return client.request("virtualRoutes.list", undefined);
    },
    async replaceVirtualRoutes(baseRevision, routes, idempotencyKey) {
      return client.request("virtualRoutes.replace", { baseRevision, routes, idempotencyKey });
    },
    async previewRecording(recordingId) {
      return client.request("recordings.preview", { recordingId });
    },
    async getRecordingRecovery(recordingId) {
      return client.request("recordings.recovery", { recordingId }) as Promise<RecordingRecoverySingleResult>;
    },
    async listRecordingRecovery() {
      return client.request("recordings.recovery", { limit: 500 }) as Promise<RecordingRecoveryList>;
    },
    async revealRecording(recordingId) {
      return client.request("recordings.reveal", { recordingId });
    },
    async setRecordingMetadata(recordingId, metadata) {
      for (const value of [metadata.title, metadata.artist, metadata.comment]) {
        if (value !== undefined && value !== null && [...value].length > 256) {
          throw new Error("recording metadata fields are limited to 256 characters");
        }
      }
      return client.request("recordings.setMetadata", { recordingId, ...metadata });
    },
    async renameRecording(recordingId, newPath, idempotencyKey) {
      return client.request("recordings.rename", {
        recordingId,
        newPath,
        ...(idempotencyKey === undefined ? {} : { idempotencyKey }),
      });
    },
    async setPrivacyMute(muted, idempotencyKey) {
      return client.request("safety.setPrivacyMute", {
        muted,
        ...(idempotencyKey === undefined ? {} : { idempotencyKey }),
      });
    },
    async clearRecoverySafeMode(idempotencyKey) {
      return client.request("recovery.clearSafeMode", idempotencyKey === undefined ? undefined : { idempotencyKey });
    },
    async osTransition(transition, idempotencyKey) {
      return client.request("system.osTransition", {
        transition,
        idempotencyKey: idempotencyKey ?? `ui-os-transition-${Date.now().toString(36)}`,
      });
    },
    async removeRecordingEntry(recordingId, idempotencyKey) {
      return client.request("recordings.removeEntry", {
        recordingId,
        ...(idempotencyKey === undefined ? {} : { idempotencyKey }),
      });
    },
    async recycleRecording(recordingId, confirm, idempotencyKey) {
      return client.request("recordings.recycle", {
        recordingId,
        confirm,
        ...(idempotencyKey === undefined ? {} : { idempotencyKey }),
      });
    },
    async createRecorder(params) {
      return client.request("recorders.create", params);
    },
    async startNodeRecording(recorderSessionId, nodeId, idempotencyKey) {
      return client.request("recorders.startRecording", { sessionId: recorderSessionId, nodeId, idempotencyKey });
    },
    async stopNodeRecording(recorderSessionId, nodeId, idempotencyKey, expectedRecorderId) {
      const params: MethodParams["recorders.stopRecording"] = {
        sessionId: recorderSessionId,
        nodeId,
        idempotencyKey,
        ...(expectedRecorderId === undefined ? {} : { expectedRecorderId }),
      };
      return client.request("recorders.stopRecording", params);
    },
    async getDeviceAccess() {
      return client.request("devices.getAccess", {});
    },
    async setDeviceAccess(allowed, idempotencyKey) {
      return client.request("devices.setAccess", { allowed, idempotencyKey });
    },
    async getRecordingRoot() {
      return client.request("recordings.getRoot", {});
    },
    async setRecordingRoot(root, create, idempotencyKey) {
      return client.request("recordings.setRoot", { root, create, idempotencyKey });
    },
    async armRecorder(recorderSessionId, idempotencyKey, nodeId) {
      return client.request("recorders.arm", {
        sessionId: recorderSessionId,
        ...(nodeId === undefined ? {} : { nodeId }),
        idempotencyKey,
      });
    },
    async startRecorder(recorderSessionId, frame, idempotencyKey, nodeId) {
      return client.request("recorders.start", {
        sessionId: recorderSessionId,
        frame,
        ...(nodeId === undefined ? {} : { nodeId }),
        idempotencyKey,
      });
    },
    async pauseRecorder(recorderSessionId, frame, idempotencyKey, nodeId) {
      return client.request("recorders.pause", {
        sessionId: recorderSessionId,
        frame,
        ...(nodeId === undefined ? {} : { nodeId }),
        idempotencyKey,
      });
    },
    async resumeRecorder(recorderSessionId, frame, idempotencyKey, nodeId) {
      return client.request("recorders.resume", {
        sessionId: recorderSessionId,
        frame,
        ...(nodeId === undefined ? {} : { nodeId }),
        idempotencyKey,
      });
    },
    async splitRecorder(recorderSessionId, frame, idempotencyKey, nodeId) {
      return client.request("recorders.split", {
        sessionId: recorderSessionId,
        frame,
        ...(nodeId === undefined ? {} : { nodeId }),
        idempotencyKey,
      });
    },
    async stopRecorder(recorderSessionId, frame, idempotencyKey, nodeId) {
      return client.request("recorders.stop", {
        sessionId: recorderSessionId,
        frame,
        ...(nodeId === undefined ? {} : { nodeId }),
        idempotencyKey,
      });
    },
    async listSessionGoals() {
      return client.request("sessions.goals", undefined);
    },
    async createSessionFromGoal(params) {
      return client.request("sessions.createFromGoal", params);
    },
    async listSavedVersions(sessionId) {
      return client.request("graph.versions", { sessionId });
    },
    async restoreVersionPlan(sessionId, baseRevision, revision) {
      return client.request("graph.restorePlan", { sessionId, baseRevision, revision });
    },
    async compareNodes(params) {
      return client.request("nodes.compare", params);
    },
    async listToolPresets(kind) {
      return client.request("toolPresets.list", { kind });
    },
    async saveToolPreset(params) {
      return client.request("toolPresets.save", params);
    },
    async deleteToolPreset(params) {
      return client.request("toolPresets.delete", params);
    },
    async createSession(session, idempotencyKey) {
      return client.request("sessions.create", {
        session,
        ...(idempotencyKey === undefined ? {} : { idempotencyKey }),
      });
    },
    async duplicateSession(sourceSessionId, sessionId, name, idempotencyKey) {
      return client.request("sessions.duplicate", {
        sourceSessionId,
        sessionId,
        ...(name === undefined ? {} : { name }),
        ...(idempotencyKey === undefined ? {} : { idempotencyKey }),
      });
    },
    async deleteSession(sessionId, idempotencyKey) {
      return client.request("sessions.delete", {
        sessionId,
        ...(idempotencyKey === undefined ? {} : { idempotencyKey }),
      });
    },
    async startSession(startSessionId, idempotencyKey, candidate) {
      return client.request("session.start", {
        sessionId: startSessionId,
        ...(idempotencyKey === undefined ? {} : { idempotencyKey }),
        ...(candidate === undefined ? {} : { candidate }),
      });
    },
    async resetMeter(sessionId, nodeId) {
      return client.request("meters.reset", { sessionId, nodeId });
    },
    async stopSession(stopSessionId, idempotencyKey) {
      return client.request("session.stop", {
        sessionId: stopSessionId,
        ...(idempotencyKey === undefined ? {} : { idempotencyKey }),
      });
    },
    async exportSession(exportSessionId) {
      const result = await client.request("sessions.export", { sessionId: exportSessionId });
      if ("document" in result) throw new Error("Expected a validated session document.");
      return result;
    },
    async exportRawSession(exportSessionId) {
      const result = await client.request("sessions.export", { sessionId: exportSessionId, raw: true });
      if (!("document" in result)) throw new Error("Expected the original stored session text.");
      return result;
    },
    async exportSessionFile(exportSessionId, path, replace) {
      return client.request("sessions.exportFile", {
        sessionId: exportSessionId,
        path,
        ...(replace ? { replace: true } : {}),
      });
    },
    async importSessionFile(path) {
      return client.request("sessions.importFile", { path });
    },
    async planSessionImport(session) {
      return client.request("sessions.importPlan", { session });
    },
    async commitSessionImport(planId, idempotencyKey) {
      return client.request("sessions.importCommit", { planId, idempotencyKey });
    },
    async getStartup() {
      return client.request("startup.get", undefined);
    },
    async getVirtualCableStatus() {
      return client.request("virtualCable.status", undefined);
    },
    async checkSetup() {
      return client.request("system.checkSetup", undefined);
    },
    async planStartup(enabled) {
      return client.request("startup.plan", { enabled });
    },
    async applyStartup(planId, idempotencyKey) {
      return client.request("startup.apply", { planId, idempotencyKey });
    },
    async listClients(params) {
      return client.request("clients.list", params);
    },
    async authorizeClient(clientId, role, idempotencyKey, allowRecording, expectedEnrollmentVersion) {
      const params = {
        clientId,
        role,
        idempotencyKey,
        ...(allowRecording ? { allowRecording: true } : {}),
        ...(expectedEnrollmentVersion !== undefined ? { expectedEnrollmentVersion } : {}),
      };
      return client.request("clients.authorize", params);
    },
    async revokeClient(clientId, idempotencyKey) {
      return client.request("clients.revoke", { clientId, idempotencyKey });
    },
    async getVerboseDiagnostics() {
      return client.request("diagnostics.getVerbose", undefined);
    },
    async setVerboseDiagnostics(enabled) {
      return client.request("diagnostics.setVerbose", { enabled });
    },
    ...(registerStartup === undefined ? {} : { registerStartup }),
    ...(startupRegistrationStatus === undefined ? {} : { startupRegistrationStatus }),
    ...(manageVirtualCable === undefined ? {} : { manageVirtualCable }),
    ...(virtualCableManagementAvailable === undefined ? {} : { virtualCableManagementAvailable }),
    ...(setUiLanguage === undefined ? {} : { setUiLanguage }),
  };
}

/** Build the live UI backend directly from the host-provided framed transport. */
export function createLiveBackendFromTransport(
  transport: RpcTransport,
  sessionId: string,
  registerStartup?: (enabled: boolean) => Promise<string>,
  startupRegistrationStatus?: () => Promise<"registered" | "unregistered">,
  manageVirtualCable?: (request: CableManagementRequest) => Promise<unknown>,
  virtualCableManagementAvailable?: () => Promise<boolean>,
  setUiLanguage?: (language: string | null) => Promise<void>,
): UiBackend {
  // Each request carries a correlation ID; failures are summarized (method,
  // category, ID) in the client diagnostics so they can be matched in the logs.
  return createLiveBackend(
    createAudioRouterClient(transport, { onRequestFailed: reportRpcFailure }),
    sessionId,
    registerStartup,
    startupRegistrationStatus,
    manageVirtualCable,
    virtualCableManagementAvailable,
    setUiLanguage,
  );
}
