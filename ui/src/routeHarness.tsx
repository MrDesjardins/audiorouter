// Local E2E app harness: exercises real workspace and graph editing against
// a deterministic in-memory preview backend. It never opens audio devices.
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { createDisconnectedBackend, type UiBackend, type CableManagementRequest } from "./backend";
import { AudioRouterRpcError } from "@audiorouter/contracts";
import type { RefusalReason } from "@audiorouter/contracts";
import { demoSession } from "./fixtures";
import { harnessWorker } from "./routeHarnessWorker";
import type {
  ApplicationInfo,
  DeviceListItem,
  Session,
  DiscoveryDocument,
  DiagnosticsSnapshot,
  ObsStatus,
  PluginScanResult,
  SetupCheckResult,
  StateEvent,
  VirtualCableStatus,
} from "@audiorouter/contracts";
import "./styles.css";

let planned: Session | null = null;
// Test hooks: a Playwright init script may inject a session, the backend
// telemetry recorded from a real run, and start the fixture already playing.
const injected = globalThis as {
  __routeFixtureSession?: Session;
  /** Additional saved routes for disposable session-navigation qualification. */
  __routeFixtureSessions?: Session[];
  __routeFixtureTelemetry?: unknown[];
  __routeFixtureRunning?: boolean;
  /** Mutable external playback facts for source-control reconciliation tests. */
  __routeFixtureSourceStates?: Record<string, "playing" | "paused" | "stopped">;
  __routeFixtureActiveSessionIds?: string[];
  __routeFixturePrivacyMuted?: boolean;
  __routeFixtureRecordings?: unknown[];
  __routeFixtureProcessors?: DiscoveryDocument["processors"];
  __routeFixtureDiscovery?: Partial<DiscoveryDocument>;
  /** Isolated latency UI qualification; never calls the shell or driver. */
  __routeFixtureVirtualCableStatus?: VirtualCableStatus;
  __routeFixtureCableCalls?: CableManagementRequest[];
  __routeFixtureDelayMs?: number;
  /** One-shot workspace event batches, each sent by the next `events.subscribe` poll. */
  __routeFixtureWorkspaceEvents?: Array<
    Array<Pick<StateEvent, "category"> & Partial<Pick<StateEvent, "sessionId" | "operationId">>>
  >;
  /** Delay/reject a save without delaying initial route loading. */
  __routeFixtureCommitDelayMs?: number;
  __routeFixtureCommitError?: string;
  __routeFixtureLifecycleDelayMs?: number;
  /** Bounded snapshot-failure injection for disposable recovery journeys. */
  __routeFixtureSnapshotError?: string;
  __routeFixtureForceResync?: boolean;
  __routeFixtureNoRecordingRoot?: boolean;
  __routeFixtureRecordingLostAudio?: boolean;
  __routeFixtureFreshInstall?: boolean;
  __routeFixtureGameRound?: DiagnosticsSnapshot["gameRound"];
  __routeFixtureMcpClients?: Awaited<ReturnType<UiBackend["listClients"]>>;
  __routeFixtureMcpGrants?: string[];
  /** Remembered plugin scans shown in the Plugins list. */
  __routeFixturePluginInventory?: PluginScanResult[];
  __routeFixturePluginScanDelayMs?: number;
  __routeFixturePluginScanError?: string;
  /** `apps.list` and `devices.list` answers, for the app checks (D1). */
  __routeFixtureApplications?: ApplicationInfo[];
  __routeFixtureDevices?: DeviceListItem[];
  __routeFixtureDeviceAccessReadError?: boolean;
  __routeFixtureDeviceAccessWriteError?: "reject" | "lost";
  /** `obs.status` answer for the Apps card; mutate it to simulate an OBS change. */
  __routeFixtureObsStatus?: ObsStatus;
  __routeFixtureSoundboardStatus?: Awaited<ReturnType<NonNullable<UiBackend["soundboardStatus"]>>>;
  /** `soundLibrary.list` answer; library previews return a tiny silent WAV. */
  __routeFixtureSoundLibrary?: Awaited<ReturnType<NonNullable<UiBackend["soundLibraryList"]>>>;
  /** `system.checkSetup` answer for the Status tab (UI-27). */
  __routeFixtureSetupCheck?: SetupCheckResult;
  /** When set, audio uploads succeed with this decoded length; each finished upload is recorded. */
  __routeFixtureUploadDurationMs?: number;
  __routeFixtureUploadDelayMs?: number;
  __routeFixtureUploadError?: string;
  __routeFixtureSavedVersions?: Awaited<ReturnType<NonNullable<UiBackend["listSavedVersions"]>>>;
  __routeFixtureHeldAction?: {
    method: keyof UiBackend;
    calls: number;
    release?: () => void;
    error: string;
  };
};
/** A JSON-RPC error the next Play answers with, set by a test at any time. */
type StartErrorFixture = ConstructorParameters<typeof AudioRouterRpcError>[0];
let committed = structuredClone(injected.__routeFixtureSession ?? demoSession);
let previewCandidate: Session | null = null;
let running = injected.__routeFixtureRunning === true;
let prepared = running;
const sourceStates = new Map<string, "playing" | "paused" | "stopped">();
const recording = new Set<string>();
// A recording folder is approved unless a test asks for a first-run state.
// Device access is allowed unless a test simulates a fresh install.
let deviceAccess = injected.__routeFixtureFreshInstall !== true;
let recordingRoot: string | null = injected.__routeFixtureNoRecordingRoot ? null : "C:\\Recordings";
let sequence = 0;
const lifecycleCalls: string[] = [];
let planCalls = 0;
const compareCalls: string[][] = [];
const goalCalls: string[] = [];
Object.assign(window, {
  __routeFixtureCompareCalls: () => structuredClone(compareCalls),
  __routeFixtureGoalCalls: () => [...goalCalls],
});
Object.assign(window, { __routeFixturePlanCalls: () => planCalls });
Object.assign(window, { __routeFixtureCalls: () => [...lifecycleCalls] });
const fixtureBackend = createDisconnectedBackend(demoSession);
const initial = await fixtureBackend.snapshot();
const diagnostics = () => ({
  ...initial.diagnostics,
  // Opt-in: play microphone paths without privacy mute (live canvas tests).
  ...(injected.__routeFixturePrivacyMuted === false
    ? { privacyMute: { ...initial.diagnostics.privacyMute, muted: false } }
    : {}),
  audio: {
    state: running ? ("available" as const) : ("unavailable" as const),
    reason: "Browser fixture: simulated audio; no devices are opened.",
  },
  nodeTelemetry:
    running && injected.__routeFixtureTelemetry
      ? (structuredClone(injected.__routeFixtureTelemetry) as typeof initial.diagnostics.nodeTelemetry)
      : running &&
          (!(previewCandidate ?? committed).nodes.some((node) => node.kind === "testSignal") ||
            (previewCandidate ?? committed).nodes.some(
              (node) => node.kind === "testSignal" && sourceStates.get(node.id) === "playing",
            ))
        ? (previewCandidate ?? committed).nodes
            .filter((node) => node.kind === "physicalOutput")
            .map((node) => {
              const rmsDb = -28 + Math.sin(Date.now() / 300) * 10;
              return {
                nodeId: node.id,
                kind: node.kind,
                meter: {
                  peakDb: rmsDb + 3,
                  rmsDb,
                  clippedSamples: 0,
                  channelPeakDb: [rmsDb + 3],
                  channelRmsDb: [rmsDb],
                  channelClippedSamples: [0],
                },
                processor: null,
                plugin: null,
              };
            })
        : [],
  nativeSessionId: prepared ? committed.id : null,
  nativeAdapter: prepared
    ? running
      ? ("running" as const)
      : ("configured-stopped" as const)
    : ("implemented-not-activated" as const),
  nativeAdapterKind: prepared ? ("endpoint" as const) : null,
  // Optional Stats.cc state for round-following Duck previews.
  ...(injected.__routeFixtureGameRound ? { gameRound: structuredClone(injected.__routeFixtureGameRound) } : {}),
});

function graphValidationError(session: Session): string | null {
  const sources = session.nodes
    .filter((node) =>
      ["physicalInput", "testSignal", "audioFile", "applicationCapture", "endpointLoopback"].includes(node.kind),
    )
    .map((node) => node.id);
  const outputs = new Set(
    session.nodes.filter((node) => ["physicalOutput", "recorder"].includes(node.kind)).map((node) => node.id),
  );
  const nodes = new Map(session.nodes.map((node) => [node.id, node]));
  const outgoing = new Map<string, string[]>();
  const seenEdges = new Set<string>();
  const destinationCounts = new Map<string, number>();
  for (const edge of session.edges) {
    const source = nodes.get(edge.sourceNode);
    const destination = nodes.get(edge.destinationNode);
    const sourcePort = source?.ports.find((port) => port.name === edge.sourcePort);
    const destinationPort = destination?.ports.find((port) => port.name === edge.destinationPort);
    if (
      !source ||
      !destination ||
      !sourcePort ||
      sourcePort.direction !== "output" ||
      !destinationPort ||
      destinationPort.direction !== "input"
    )
      return "Preview planner: every connection needs an existing output and input port.";
    if (
      edge.matrix.length !== sourcePort.channels * destinationPort.channels ||
      edge.matrix.some((value) => !Number.isFinite(value) || value < -2 || value > 2)
    )
      return "Preview planner: a connection has an invalid channel matrix.";
    const edgeKey = `${edge.sourceNode}\u0000${edge.sourcePort}\u0000${edge.destinationNode}\u0000${edge.destinationPort}`;
    if (seenEdges.has(edgeKey)) return "Preview planner: duplicate connections are not allowed.";
    seenEdges.add(edgeKey);
    const destinationKey = `${edge.destinationNode}\u0000${edge.destinationPort}`;
    const destinationCount = (destinationCounts.get(destinationKey) ?? 0) + 1;
    destinationCounts.set(destinationKey, destinationCount);
    if (destinationCount > 1 && destination.kind !== "mixer")
      return "Preview planner: only mixer inputs can have multiple incoming connections.";
    outgoing.set(edge.sourceNode, [...(outgoing.get(edge.sourceNode) ?? []), edge.destinationNode]);
  }
  for (const source of sources) {
    const visited = new Set<string>([source]);
    const queue = [source];
    while (queue.length > 0) {
      const current = queue.shift()!;
      for (const destination of outgoing.get(current) ?? []) {
        if (outputs.has(destination)) return null;
        if (!visited.has(destination)) {
          visited.add(destination);
          queue.push(destination);
        }
      }
    }
  }
  return "Preview planner: connect an input to an output before planning.";
}

// Browser fixture for the Logs tab's verbose-logging switch (one hour).
let verboseUntil: number | null = null;
const verboseStatus = () => {
  const remaining = verboseUntil === null ? 0 : Math.max(0, Math.ceil((verboseUntil - Date.now()) / 1000));
  return {
    enabled: remaining > 0,
    expiresAtUnixMs: remaining > 0 ? verboseUntil : null,
    remainingSeconds: remaining,
    maxSeconds: 3600,
  };
};

const uploads: { fileName: string; sizeBytes: number; chunks: number }[] = [];
const libraryCalls: string[] = [];
Object.assign(window, {
  __routeFixtureUploads: () => structuredClone(uploads),
  __routeFixtureLibraryCalls: () => [...libraryCalls],
});
/** A 44-byte header plus four silent stereo frames: enough for the browser to decode a preview. */
function silentWavBase64(): string {
  const bytes = new Uint8Array(44 + 16);
  const view = new DataView(bytes.buffer);
  const text = (offset: number, value: string) =>
    [...value].forEach((character, index) => view.setUint8(offset + index, character.charCodeAt(0)));
  text(0, "RIFF");
  view.setUint32(4, 36 + 16, true);
  text(8, "WAVE");
  text(12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 2, true);
  view.setUint32(24, 48_000, true);
  view.setUint32(28, 48_000 * 4, true);
  view.setUint16(32, 4, true);
  view.setUint16(34, 16, true);
  text(36, "data");
  view.setUint32(40, 16, true);
  return btoa(String.fromCharCode(...bytes));
}

const previewBackend: UiBackend = {
  ...fixtureBackend,
  connected: true,
  ...(injected.__routeFixtureSavedVersions
    ? {
        async listSavedVersions() {
          return structuredClone(injected.__routeFixtureSavedVersions!);
        },
        async restoreVersionPlan() {
          throw new Error("This fixture only exercises rejected version restores.");
        },
      }
    : {}),
  ...(injected.__routeFixtureObsStatus
    ? {
        async obsStatus() {
          return structuredClone(injected.__routeFixtureObsStatus!);
        },
        async obsRefresh() {
          return { queued: true as const };
        },
        async obsConnect() {
          return { connection: "connecting" as const };
        },
        async obsDisconnect() {
          return { connection: "off" as const };
        },
        async obsPreview(changes) {
          const inputs = injected.__routeFixtureObsStatus!.inputs;
          return {
            previewId: "fixture-preview",
            expiresInSeconds: 300,
            changes: changes.map((change) => {
              const source = inputs.find((input) => input.name === change.inputName);
              return "deviceId" in change
                ? {
                    inputName: change.inputName,
                    field: "device" as const,
                    before: source?.deviceId ?? "",
                    after: change.deviceId,
                  }
                : {
                    inputName: change.inputName,
                    field: "muted" as const,
                    before: source?.muted ?? false,
                    after: change.muted,
                  };
            }),
          };
        },
        async obsApply() {
          return { state: "applying" as const, changes: 1 };
        },
        async obsRestore() {
          return { state: "restoring" as const };
        },
      }
    : {}),
  ...(injected.__routeFixtureVirtualCableStatus
    ? {
        async getVirtualCableStatus() {
          if (!injected.__routeFixtureVirtualCableStatus) throw new Error("Missing fixture cable status");
          return structuredClone(injected.__routeFixtureVirtualCableStatus);
        },
        async virtualCableManagementAvailable() {
          return true;
        },
        async manageVirtualCable(request: CableManagementRequest) {
          if (!injected.__routeFixtureVirtualCableStatus) throw new Error("Missing fixture cable status");
          if (request.operation !== "setLowLatencyOn" && request.operation !== "setLowLatencyOff")
            throw new Error("Only latency operations are supported by this fixture");
          (injected.__routeFixtureCableCalls ??= []).push(structuredClone(request));
          injected.__routeFixtureVirtualCableStatus.defaultPeriodFrames =
            request.operation === "setLowLatencyOn" ? 128 : 480;
          return { ok: true };
        },
      }
    : {}),
  ...(injected.__routeFixtureSoundLibrary
    ? {
        async soundLibraryList() {
          libraryCalls.push("soundLibrary.list");
          return structuredClone(injected.__routeFixtureSoundLibrary!);
        },
        async soundLibraryRead(id: string) {
          libraryCalls.push(`soundLibrary.read:${id}`);
          return { id, format: "flac", dataBase64: silentWavBase64() };
        },
      }
    : {}),
  ...(injected.__routeFixturePluginInventory
    ? {
        async pluginInventory() {
          return { inventories: structuredClone(injected.__routeFixturePluginInventory ?? []) };
        },
      }
    : {}),
  async scanPlugins(directory) {
    if (!injected.__routeFixturePluginScanDelayMs && !injected.__routeFixturePluginScanError)
      return fixtureBackend.scanPlugins(directory);
    lifecycleCalls.push("plugin-scan");
    if (injected.__routeFixturePluginScanDelayMs)
      await new Promise((resolve) => setTimeout(resolve, injected.__routeFixturePluginScanDelayMs));
    if (injected.__routeFixturePluginScanError) throw new Error(injected.__routeFixturePluginScanError);
    return { directory, entries: [] };
  },
  async retryPlugins(directory) {
    if (!injected.__routeFixturePluginScanDelayMs && !injected.__routeFixturePluginScanError)
      return fixtureBackend.retryPlugins(directory, "fixture-retry");
    lifecycleCalls.push("plugin-retry");
    if (injected.__routeFixturePluginScanDelayMs)
      await new Promise((resolve) => setTimeout(resolve, injected.__routeFixturePluginScanDelayMs));
    if (injected.__routeFixturePluginScanError) throw new Error(injected.__routeFixturePluginScanError);
    return { directory, entries: [] };
  },
  async compareNodes({ sessionId, nodes }) {
    compareCalls.push(nodes);
    return { sessionId, comparing: nodes, expiresInMs: nodes.length > 0 ? 30_000 : 0 };
  },
  async listSessionGoals() {
    return {
      goals: [
        {
          id: "clean-mic",
          title: "Clean up my mic",
          summary: "Mic, noise removal, gate and compressor, ready for an output you choose.",
          adds: ["Microphone", "Speech Denoise", "Gate", "Compressor"],
          main: true,
          applicationPrompt: null,
          stillToChoose: ["your microphone"],
        },
        {
          id: "game-discord",
          title: "Game and voice for Discord",
          summary: "A game's sound and your mic, mixed for Discord.",
          adds: ["Microphone", "Application source", "Mixer"],
          main: true,
          applicationPrompt: "Which app is your game?",
          stillToChoose: ["your microphone"],
        },
        {
          id: "empty",
          title: "Start empty",
          summary: "A blank route.",
          adds: [],
          main: true,
          applicationPrompt: null,
          stillToChoose: [],
        },
      ],
    };
  },
  async createSessionFromGoal({ goal }) {
    goalCalls.push(goal);
    const session = { ...structuredClone(demoSession), id: `goal-${goal}-1`, name: "Clean up my mic", revision: 1 };
    injected.__routeFixtureSessions = [...(injected.__routeFixtureSessions ?? [committed]), session];
    return { session, state: "stopped" as const, stillToChoose: ["your microphone"] };
  },
  async listClients(params) {
    if (!injected.__routeFixtureMcpClients) return fixtureBackend.listClients(params);
    const rows = injected.__routeFixtureMcpClients.map((client) => ({
      ...client,
      enrollmentVersion: client.enrollmentVersion ?? crypto.randomUUID(),
    }));
    injected.__routeFixtureMcpClients = rows;
    if (params?.includeEnrollmentVersion) return rows;
    return rows.map(({ clientId, role, revoked, allowRecording }) => ({ clientId, role, revoked, allowRecording }));
  },
  async authorizeClient(clientId, role, idempotencyKey, allowRecording, expectedVersion) {
    if (!injected.__routeFixtureMcpClients)
      return fixtureBackend.authorizeClient(clientId, role, idempotencyKey, allowRecording, expectedVersion);
    const current = injected.__routeFixtureMcpClients.find((client) => client.clientId === clientId);
    if (expectedVersion !== undefined && expectedVersion !== (current ? current.enrollmentVersion : null)) {
      throw new Error("Fixture client enrollment changed");
    }
    const result = { clientId, role, revoked: false as const, allowRecording: allowRecording === true };
    injected.__routeFixtureMcpGrants?.push(`${clientId}:${role}${allowRecording ? ":record" : ""}`);
    injected.__routeFixtureMcpClients = [
      ...injected.__routeFixtureMcpClients.filter((client) => client.clientId !== clientId),
      { ...result, enrollmentVersion: crypto.randomUUID() },
    ];
    return result;
  },
  async getVerboseDiagnostics() {
    return verboseStatus();
  },
  async setVerboseDiagnostics(enabled: boolean) {
    verboseUntil = enabled ? Date.now() + 3_600_000 : null;
    return verboseStatus();
  },
  async listProcessors() {
    return injected.__routeFixtureProcessors ?? fixtureBackend.listProcessors();
  },
  // Opt-in: recordings for the Recording tab library (browser tests).
  async listRecordings(sessionId?: string) {
    return (
      (injected.__routeFixtureRecordings as Awaited<ReturnType<typeof fixtureBackend.listRecordings>> | undefined) ??
      fixtureBackend.listRecordings(sessionId)
    );
  },
  async snapshot(sessionId) {
    const selected = injected.__routeFixtureSessions?.find((session) => session.id === sessionId);
    if (selected) committed = structuredClone(selected);
    if (injected.__routeFixtureDelayMs)
      await new Promise((resolve) => setTimeout(resolve, injected.__routeFixtureDelayMs));
    // A backend that answered with an error, not one that has not answered yet.
    if (injected.__routeFixtureSnapshotError)
      throw new AudioRouterRpcError({ code: -32000, message: injected.__routeFixtureSnapshotError });
    return structuredClone({
      ...initial,
      session: committed,
      // Opt-in discovery data (presets, node types) for tool editors.
      ...(injected.__routeFixtureDiscovery
        ? {
            discovery: {
              ...(initial.discovery ?? {}),
              ...injected.__routeFixtureDiscovery,
              presets: { ...initial.discovery?.presets, ...injected.__routeFixtureDiscovery.presets },
            } as DiscoveryDocument,
          }
        : {}),
      diagnostics: diagnostics(),
      status: {
        ...initial.status,
        activeSessionIds: running ? (injected.__routeFixtureActiveSessionIds ?? [committed.id]) : [],
        reason: "Browser fixture: simulated audio; no devices are opened.",
      },
    });
  },
  async listSessions() {
    if (injected.__routeFixtureDelayMs)
      await new Promise((resolve) => setTimeout(resolve, injected.__routeFixtureDelayMs));
    return structuredClone(injected.__routeFixtureSessions ?? [committed]);
  },
  async processorResponse({ bands, frequenciesHz }) {
    // Browser-only shape fixture for visual interaction; the desktop backend
    // uses the actual DSP coefficients for this response.
    return {
      frequenciesHz,
      magnitudeDb: frequenciesHz.map((frequency) =>
        bands.reduce((sum, band) => {
          if (band.enabled === false) return sum;
          const octaves = Math.log2(frequency / band.frequencyHz);
          const bell = Math.exp(-0.5 * (octaves * band.q) ** 2);
          if (band.type === "notch") return sum - 18 * bell;
          if (band.type === "lowPass") return sum - Math.max(0, octaves) * 12;
          if (band.type === "highPass") return sum + Math.min(0, octaves) * 12;
          if (band.type === "lowShelf") return sum + band.gainDb / (1 + Math.exp(octaves * 4));
          if (band.type === "highShelf") return sum + band.gainDb / (1 + Math.exp(-octaves * 4));
          return sum + band.gainDb * bell;
        }, 0),
      ),
    };
  },
  async refreshDiagnostics() {
    return structuredClone(diagnostics());
  },
  async subscribe(afterSequence = 0) {
    // One-shot: makes the next event poll reload the snapshot, as a backend event would.
    const forced = injected.__routeFixtureForceResync === true;
    injected.__routeFixtureForceResync = false;
    const queued = injected.__routeFixtureWorkspaceEvents?.shift() ?? [];
    const events: StateEvent[] = queued.map((event, index) => ({
      sequence: sequence + index + 1,
      backendEpoch: 1,
      resourceRevision: 0,
      operationId: event.operationId ?? null,
      category: event.category,
      sessionId: event.sessionId ?? null,
    }));
    sequence += events.length;
    return { backendEpoch: 1, events, nextSequence: sequence, resyncRequired: forced || afterSequence < sequence };
  },
  // A fresh install: opening devices is refused until the user consents.
  async getDeviceAccess() {
    if (injected.__routeFixtureDeviceAccessReadError) throw new Error("Fixture device access read failed");
    return { allowed: deviceAccess };
  },
  async setDeviceAccess(allowed) {
    lifecycleCalls.push(`device-access:${allowed}`);
    if (injected.__routeFixtureDeviceAccessWriteError === "reject") throw new Error("Fixture access change rejected");
    deviceAccess = allowed;
    if (injected.__routeFixtureDeviceAccessWriteError === "lost") throw new Error("Fixture access response lost");
    return { allowed };
  },
  async prepareNativeEndpoint(sessionId, captureEndpointId, renderEndpointId) {
    if (!deviceAccess)
      throw new AudioRouterRpcError({
        code: -32001,
        message: "permission denied: DeviceAdministration",
        data: {
          code: "permissionDenied",
          fieldPath: null,
          resourceIds: [],
          retryable: false,
          remediation: "request the required permission scope for the target operation",
          permissionScope: "deviceAdministration",
        },
      });
    if (sessionId !== committed.id || captureEndpointId !== "capture-preview" || renderEndpointId !== "render-preview")
      throw new Error("Fixture endpoint mismatch");
    prepared = true;
    sequence += 1;
    return { sessionId, captureEndpointId, renderEndpointId, state: "configured-stopped" };
  },
  // The backend picks the worker and refuses every device node with no device.
  async prepareNativePaths(sessionId, candidate) {
    if (!deviceAccess)
      throw new AudioRouterRpcError({
        code: -32001,
        message: "permission denied: DeviceAdministration",
        data: {
          code: "permissionDenied",
          fieldPath: null,
          resourceIds: [],
          retryable: false,
          remediation: "request the required permission scope for the target operation",
          permissionScope: "deviceAdministration",
        },
      });
    const target = candidate ?? committed;
    // The backend's order (`dispatch_native_paths_prepare`): the worker comes
    // from the route's shape (`routeHarnessWorker.ts`, checked against the
    // backend's own choices); an unsaved edit that is not on the endpoint
    // worker is answered "not prepared", and the caller says to save it.
    const worker = harnessWorker(target);
    if (candidate && worker !== "endpoint") {
      return { sessionId, state: "not-prepared", worker: worker === "cable" ? "cable" : "paths", prepared: false };
    }
    if (worker === "cable") {
      prepared = true;
      sequence += 1;
      return { sessionId, state: "configured-stopped", worker: "cable", prepared: true };
    }
    // The backend's rule (crates/control/src/refusals.rs `route_reasons`): a
    // card that is on and connected needs a device. A card connected to
    // nothing, like the default Microphone card, does not stop Play.
    const unbound = target.nodes.filter(
      (node) =>
        node.enabled &&
        !node.bypass &&
        (node.kind === "physicalInput" || node.kind === "physicalOutput") &&
        target.edges.some(
          (edge) => edge.enabled && (edge.sourceNode === node.id || edge.destinationNode === node.id),
        ) &&
        !(typeof node.parameters.endpointId === "string" && node.parameters.endpointId !== ""),
    );
    if (unbound.length > 0) {
      const first = unbound[0]!;
      const reasons = unbound.map((node): RefusalReason => ({
        code: "deviceNotChosen",
        severity: "refusal",
        nodeIds: [node.id],
        nodeNames: [node.name],
        message: `No device or application is chosen for "${node.name}".`,
        fix: "Open its Properties and choose one, or turn the card off.",
      }));
      throw new AudioRouterRpcError({
        code: -32602,
        message: `${reasons[0]!.message} ${reasons[0]!.fix}`,
        data: {
          code: "invalidRequest",
          fieldPath: `nodes/${first.id}`,
          resourceIds: unbound.map((node) => node.id),
          retryable: false,
          remediation: reasons[0]!.fix,
          reasons,
        },
      });
    }
    prepared = true;
    sequence += 1;
    return { sessionId, state: "configured-stopped", worker, prepared: true };
  },
  async startSession(sessionId, _idempotencyKey, candidate) {
    lifecycleCalls.push("start");
    if (injected.__routeFixtureLifecycleDelayMs)
      await new Promise((resolve) => setTimeout(resolve, injected.__routeFixtureLifecycleDelayMs));
    const startError = (window as { __routeFixtureStartError?: StartErrorFixture }).__routeFixtureStartError;
    if (startError) throw new AudioRouterRpcError(startError);
    if (!prepared || sessionId !== committed.id) throw new Error("Fixture audio is not prepared");
    if (candidate) {
      const validationError = graphValidationError(candidate);
      if (validationError) throw new Error(validationError);
      previewCandidate = structuredClone(candidate);
    } else previewCandidate = null;
    running = true;
    sequence += 1;
    // Simulates the native lifecycle response for UI regressions only.
    return { sessionId, state: "running", generation: 1, runtime: "native" };
  },
  async stopSession(sessionId) {
    lifecycleCalls.push("stop");
    if (injected.__routeFixtureLifecycleDelayMs)
      await new Promise((resolve) => setTimeout(resolve, injected.__routeFixtureLifecycleDelayMs));
    running = false;
    previewCandidate = null;
    sourceStates.clear();
    recording.clear();
    sequence += 1;
    return { sessionId, state: "stopped", runtime: "native", recorders: [] };
  },
  // Simulated one-click recorder for UI regressions (mirrors the backend:
  // stop is a no-op when idle; Stop playback saves the take).
  async startNodeRecording(sessionId, nodeId) {
    lifecycleCalls.push(`record:${nodeId}`);
    if (sessionId !== committed.id) throw new Error("Fixture session mismatch");
    if (recordingRoot === null)
      throw new Error(
        'No recording folder is set yet. Choose one under "Recording folder" in the Recorder\'s Properties (or in the Recording tab), then press Record again.',
      );
    recording.add(nodeId);
    sequence += 1;
    return {
      sessionId,
      nodeId,
      state: "recording",
      format: "wavPcm24",
      path: `${recordingRoot}\\${nodeId}-take.wav`,
      splitMinutes: 0,
    };
  },
  async getRecordingRoot() {
    return { root: recordingRoot, suggestedRoot: "C:\\Users\\you\\Music\\AudioRouter Recordings" };
  },
  async setRecordingRoot(root) {
    lifecycleCalls.push(`recording-root:${root}`);
    if (!/^[A-Za-z]:\\/.test(root))
      throw new Error("Choose a full folder path, for example C:\\Users\\you\\Music\\AudioRouter Recordings.");
    const created = recordingRoot !== root;
    recordingRoot = root;
    return { root, created };
  },
  async stopNodeRecording(sessionId, nodeId) {
    lifecycleCalls.push(`stop-record:${nodeId}`);
    const was = recording.delete(nodeId);
    sequence += 1;
    if (was && injected.__routeFixtureRecordingLostAudio) {
      return {
        sessionId,
        nodeId,
        state: "failed",
        reason:
          "Recording stopped saving after 0:07 because audio was lost (the recorder fell behind or received a block twice). The file keeps everything up to that point.",
        paths: [`${recordingRoot}\\${nodeId}-take.wav`],
      };
    }
    return { sessionId, nodeId, state: was ? "completed" : "idle" };
  },
  async listRecorders() {
    return [...recording].map((nodeId) => ({
      sessionId: committed.id,
      nodeId,
      state: "recording" as const,
      lastFrame: 0,
    }));
  },
  async transportAudioSource(sessionId, nodeId, action) {
    if (!running || sessionId !== committed.id) throw new Error("Fixture route is stopped");
    const node = (previewCandidate ?? committed).nodes.find((candidate) => candidate.id === nodeId);
    if (!node || !["audioFile", "testSignal"].includes(node.kind)) throw new Error("Fixture source is unavailable");
    if (action === "play") sourceStates.set(nodeId, "playing");
    if (action === "pause") sourceStates.set(nodeId, "paused");
    if (action === "stop") sourceStates.set(nodeId, "stopped");
    if (action !== "status") {
      if (injected.__routeFixtureSourceStates) injected.__routeFixtureSourceStates[nodeId] = sourceStates.get(nodeId)!;
      sequence += 1;
    }
    return {
      sessionId,
      nodeId,
      state: injected.__routeFixtureSourceStates?.[nodeId] ?? sourceStates.get(nodeId) ?? "stopped",
      loop: false,
    };
  },
  // Offline MIDI: one fake keyboard, and notes are only recorded for the e2e to read back.
  async midiDevices() {
    return { devices: ["Fixture Keystation"], instruments: [] };
  },
  async midiSendEvents(sessionId: string, nodeId: string, events: Array<{ type: string; note?: number }>) {
    if (!running || sessionId !== committed.id) throw new Error("Fixture route is stopped");
    const sent = ((window as unknown as { __routeFixtureMidi?: unknown[] }).__routeFixtureMidi ??= []);
    sent.push(...events);
    const calls = ((window as unknown as { __routeFixtureMidiCalls?: unknown[] }).__routeFixtureMidiCalls ??= []);
    calls.push({ sessionId, nodeId, events });
    return { sessionId, nodeId, accepted: events.length, scheduled: 0, heldNotes: 1 };
  },
  // The offline harness has no worker to recover, so Retry always stays silenced.
  async resumePlugin(sessionId: string, nodeId: string) {
    return { sessionId, nodeId, resumed: false };
  },
  async addPluginSidechainPort(sessionId: string, nodeId: string) {
    return { sessionId, nodeId, port: "sidechain", channels: 2 };
  },
  async removePluginSidechainPort(sessionId: string, nodeId: string) {
    return { sessionId, nodeId, removed: true };
  },
  async listPluginPrograms(sessionId: string, nodeId: string) {
    return {
      sessionId,
      nodeId,
      programs: [
        { id: 0, name: "Init" },
        { id: 1, name: "Bright" },
      ],
      units: [
        {
          id: 0,
          parent_id: -1,
          name: "Root unit",
          program_list_id: 1,
          program_count: 2,
          programs: [
            { id: 0, name: "Attack" },
            { id: 1, name: "Smooth" },
          ],
        },
        { id: 1, parent_id: 0, name: "Compressor", program_list_id: null, program_count: 0, programs: [] },
      ],
    };
  },
  async selectPluginProgram(sessionId: string, nodeId: string, program: number) {
    return { sessionId, nodeId, program };
  },
  async applyPluginPreset(sessionId: string, nodeId: string, presetPath: string) {
    return { sessionId, nodeId, presetPath };
  },
  ...(injected.__routeFixtureSoundboardStatus
    ? {
        async soundboardStatus(sessionId: string, nodeId: string) {
          const status = injected.__routeFixtureSoundboardStatus;
          if (!status) throw new Error("Offline Soundboard telemetry is unavailable");
          return {
            sessionId,
            nodeId,
            slots: structuredClone(status.slots),
            ignoredTriggers: status.ignoredTriggers,
            droppedCommands: status.droppedCommands,
          };
        },
      }
    : {}),
  async checkSetup() {
    return structuredClone(
      injected.__routeFixtureSetupCheck ?? {
        findings: [],
        truncated: 0,
        sessionsChecked: 1,
        devicesChecked: 2,
        notChecked: ["Browser fixture: no Windows devices are read."],
      },
    );
  },
  async listApplications() {
    if (injected.__routeFixtureApplications) return structuredClone(injected.__routeFixtureApplications);
    return [
      {
        processId: 4242,
        executable: "Music.exe",
        executablePath: "C:\\Apps\\Music.exe",
        audioDisplayNames: ["Music"],
        audioEndpoints: [],
        audioActivity: "active",
        captureCapability: "observed",
        audioSessionCount: 1,
        activeAudioSessionCount: 1,
        captureSessionCount: 1,
        renderSessionCount: 1,
        creationTime100ns: "123456789",
      },
    ];
  },
  async listDevices() {
    if (injected.__routeFixtureDevices) return structuredClone(injected.__routeFixtureDevices);
    const format = { sampleRateHz: 48_000, channels: 2, bitsPerSample: 32, formatTag: 3, bytesPerFrame: 8 };
    const periods = { default100ns: 100_000, minimum100ns: 30_000 };
    return [
      {
        id: "capture-preview",
        name: "Preview Microphone",
        direction: "capture",
        state: "active",
        defaultRoles: [],
        format,
        periods,
      },
      {
        id: "render-preview",
        name: "Preview Output",
        direction: "render",
        state: "active",
        defaultRoles: [],
        format,
        periods,
      },
      // A playback device configured as 7.1, offered as a surround loopback source.
      {
        id: "surround-preview",
        name: "Preview Game (7.1)",
        direction: "render",
        state: "active",
        defaultRoles: [],
        format: { ...format, channels: 8, bytesPerFrame: 32 },
        periods,
      },
    ];
  },
  async beginAudioUpload(fileName, sizeBytes) {
    if (!fileName.match(/\.(wav|mp3)$/i) || sizeBytes > 64 * 1024 * 1024) throw new Error("Preview upload rejected.");
    uploads.push({ fileName, sizeBytes, chunks: 0 });
    return { uploadId: `e2e-audio-upload-${uploads.length}`, chunkBytes: 64 * 1024 };
  },
  async uploadAudioChunk(uploadId, chunkIndex, _dataBase64) {
    const upload = uploads[Number(uploadId.slice("e2e-audio-upload-".length)) - 1];
    if (upload) upload.chunks += 1;
    return { receivedBytes: 4, nextChunkIndex: chunkIndex + 1 };
  },
  async finishAudioUpload(uploadId) {
    if (injected.__routeFixtureUploadDelayMs)
      await new Promise((resolve) => setTimeout(resolve, injected.__routeFixtureUploadDelayMs));
    if (injected.__routeFixtureUploadError) throw new Error(injected.__routeFixtureUploadError);
    const upload = uploads[Number(uploadId.slice("e2e-audio-upload-".length)) - 1];
    // A test that sets the decoded length gets its own file back (Soundboard drops).
    if (upload && injected.__routeFixtureUploadDurationMs !== undefined)
      return {
        mediaId: `e2e-audio-media-${uploads.indexOf(upload) + 1}`,
        fileName: upload.fileName,
        format: upload.fileName.toLowerCase().endsWith(".mp3") ? "mp3" : "wav",
        durationMs: injected.__routeFixtureUploadDurationMs,
        channels: 2,
        sampleRateHz: 48_000,
      };
    return {
      mediaId: "e2e-audio-media",
      fileName: "calibration.wav",
      format: "wav",
      durationMs: 1000,
      channels: 1,
      sampleRateHz: 48_000,
    };
  },
  async planGraph(candidate) {
    planCalls += 1;
    if ((globalThis as { __routeFixturePlanConflict?: boolean }).__routeFixturePlanConflict)
      throw new Error("revisionConflict: Another save changed this route, so your save was not applied");
    if (candidate.id !== committed.id || candidate.revision !== committed.revision)
      throw new Error(
        `Preview planner: stale session revision (${candidate.id}@${candidate.revision}; saved ${committed.id}@${committed.revision}).`,
      );
    const validationError = graphValidationError(candidate);
    if (validationError) throw new Error(validationError);
    planned = structuredClone(candidate);
    return {
      planId: "e2e-graph-plan",
      baseRevision: candidate.revision,
      expiresInMs: 60_000,
      diff: [],
      affectedDestinations: [],
      warnings: [],
      requiredScopes: [],
    };
  },
  async resetMeter(sessionId, nodeId) {
    const telemetry = injected.__routeFixtureTelemetry as
      Array<{ nodeId: string; meter: Record<string, unknown> }> | undefined;
    const meter = telemetry?.find((item) => item.nodeId === nodeId)?.meter;
    if (!meter || sessionId !== committed.id) throw new Error("Meter is not prepared");
    Object.assign(meter, {
      peakDb: -120,
      channelPeakDb: [-120, -120],
      clippedSamples: 0,
      channelClippedSamples: [0, 0],
      observedFrames: 0,
    });
    lifecycleCalls.push("meter-reset");
    return { sessionId, nodeId, reset: true };
  },
  async commitGraph(_planId, baseRevision) {
    lifecycleCalls.push("commit");
    if (injected.__routeFixtureCommitDelayMs)
      await new Promise((resolve) => setTimeout(resolve, injected.__routeFixtureCommitDelayMs));
    if (injected.__routeFixtureCommitError) throw new Error(injected.__routeFixtureCommitError);
    const flagMode = new URLSearchParams(window.location.search).get("flags");
    if (running && flagMode === "reject") throw new Error("Fixture commit rejected");
    if (running && flagMode === "slow") await new Promise((resolve) => setTimeout(resolve, 250));
    if (!planned || planned.revision !== baseRevision || committed.revision !== baseRevision)
      throw new Error("Preview planner: no matching graph plan.");
    committed = { ...structuredClone(planned), revision: baseRevision + 1 };
    planned = null;
    sequence += 1;
    return {
      sessionId: committed.id,
      revision: committed.revision,
      activation: running
        ? {
            state: "running",
            runtime: "native",
            generation: 1,
            native:
              flagMode === "restart"
                ? { state: "restartRequired", reason: "Fixture endpoint was not prepared" }
                : { state: "applied", adapter: "endpoint" },
          }
        : { state: "pending", runtime: "fake" },
    };
  },
};

// Let a browser test hold one request after startup and release it on demand.
// Bind the wrappers once so hooks see stable method identities.
for (const method of [
  "createSession",
  "duplicateSession",
  "deleteSession",
  "createRecorder",
  "startRecorder",
  "stopRecorder",
  "listDevices",
  "checkSetup",
  "inspectPlugin",
  "authorizeClient",
  "revokeClient",
  "restoreVersionPlan",
] as const) {
  const original = previewBackend[method];
  if (!original) continue;
  Object.assign(previewBackend, {
    [method]: (...args: unknown[]) => {
      const held = injected.__routeFixtureHeldAction;
      if (held?.method !== method) return Reflect.apply(original, previewBackend, args);
      held.calls += 1;
      return new Promise<void>((resolve) => {
        held.release = resolve;
      }).then(() => {
        throw new Error(held.error);
      });
    },
  });
}

createRoot(document.getElementById("root")!).render(<App backend={previewBackend} />);
