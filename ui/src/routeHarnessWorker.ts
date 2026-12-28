import type { Node, NodeKind, Session } from "@audiorouter/contracts";

/**
 * Which worker the backend plays a session on, for the browser route harness
 * (`routeHarness.tsx`). It is a copy of `crates/control/src/worker_choice.rs`
 * (`choose_native_worker`, with the cable check of `dispatch_native_paths_prepare`
 * in front), and `routeHarnessWorker.test.ts` runs it over every
 * configuration-matrix session against `workerChoice.fixture.json`, which the
 * backend's own test writes. The product UI has no such rule: it sends the
 * route and acts on the answer.
 */
export type HarnessWorker = "endpoint" | "paths" | "cable";

type Part = "capture" | "render" | "otherSource" | "otherSink" | "branching" | "chain";

// A Record over NodeKind: a kind added to the contract fails the type check here.
const PART: Record<NodeKind, Part> = {
  physicalInput: "capture",
  physicalOutput: "render",
  applicationCapture: "otherSource",
  endpointLoopback: "otherSource",
  virtualRenderSource: "otherSource",
  networkReceive: "otherSource",
  testSignal: "otherSource",
  audioFile: "otherSource",
  soundboard: "otherSource",
  instrument: "otherSource",
  virtualCaptureSink: "otherSink",
  networkSend: "otherSink",
  recorder: "branching",
  outputSwitch: "branching",
  mixer: "chain",
  inputSwitch: "chain",
  gain: "chain",
  mute: "chain",
  meter: "chain",
  parametricEq: "chain",
  compressor: "chain",
  gate: "chain",
  limiter: "chain",
  delay: "chain",
  graphicEq: "chain",
  pitch: "chain",
  plugin: "chain",
  volume: "chain",
  bassTreble: "chain",
  dehum: "chain",
  declick: "chain",
  denoise: "chain",
  speechDenoise: "chain",
  firFilter: "chain",
  spectralGate: "chain",
  timeShift: "chain",
  duck: "chain",
  funVoiceChanger: "chain",
};

/** Drop unfed chains. The endpoint compiler keeps disabled sources with their gates. */
function pruneInactiveUpstream(session: Session, dropDisabledSources = true): Session {
  const removed = new Set<string>();
  for (;;) {
    const before = removed.size;
    for (const node of session.nodes) {
      if (removed.has(node.id)) continue;
      const feeds = session.edges.filter((edge) => edge.enabled && edge.destinationNode === node.id);
      const fed = feeds.some((edge) => !removed.has(edge.sourceNode));
      const lostFeed = feeds.some((edge) => removed.has(edge.sourceNode));
      const needsInput = node.ports.some((port) => port.direction === "input");
      if (!fed && ((dropDisabledSources && !node.enabled) || lostFeed || needsInput)) removed.add(node.id);
    }
    if (removed.size === before) break;
  }
  if (removed.size === 0 || removed.size === session.nodes.length) return session;
  if (
    dropDisabledSources &&
    !session.edges.some((edge) => edge.enabled && !removed.has(edge.sourceNode) && !removed.has(edge.destinationNode))
  )
    return session;
  return {
    ...session,
    nodes: session.nodes.filter((node) => !removed.has(node.id)),
    edges: session.edges.filter((edge) => !removed.has(edge.sourceNode) && !removed.has(edge.destinationNode)),
  };
}

function independentPaths(session: Session): number {
  const groups: Set<string>[] = [];
  for (const edge of session.edges.filter((item) => item.enabled)) {
    const a = groups.findIndex((group) => group.has(edge.sourceNode));
    const b = groups.findIndex((group) => group.has(edge.destinationNode));
    if (a < 0 && b < 0) groups.push(new Set([edge.sourceNode, edge.destinationNode]));
    else if (a >= 0 && b < 0) groups[a]!.add(edge.destinationNode);
    else if (a < 0 && b >= 0) groups[b]!.add(edge.sourceNode);
    else if (a !== b) {
      for (const id of groups[b]!) groups[a]!.add(id);
      groups[b]!.clear();
    }
  }
  return groups.filter((group) => group.size > 0).length;
}

function portChannels(session: Session, nodeId: string, port: string): number | undefined {
  return session.nodes.find((node) => node.id === nodeId)?.ports.find((item) => item.name === port)?.channels;
}

function endpointWorkerApplies(session: Session): boolean {
  const enabledEdges = session.edges.filter((edge) => edge.enabled);
  const connected = (node: Node) =>
    enabledEdges.some((edge) => edge.sourceNode === node.id || edge.destinationNode === node.id);
  const hasConnection = (node: Node) =>
    session.edges.some((edge) => edge.sourceNode === node.id || edge.destinationNode === node.id);
  const fed = (node: Node) => enabledEdges.some((edge) => edge.destinationNode === node.id);
  if (
    session.nodes.some(
      (node) =>
        node.enabled &&
        connected(node) &&
        node.kind === "physicalInput" &&
        (node.parameters.spatialMode === "headphones" || node.parameters.spatialMode === "speakers"),
    )
  )
    return false;
  for (const node of session.nodes.filter((item) => item.enabled)) {
    const part = PART[node.kind];
    if ((part === "otherSource" || part === "otherSink") && connected(node)) return false;
    if (part === "branching" && fed(node)) return false;
  }
  if (
    session.nodes.some(
      (node) =>
        (node.kind === "mixer" || node.kind === "inputSwitch") && (!node.enabled || node.bypass) && connected(node),
    )
  )
    return false;
  const isDevice = (node: Node) => PART[node.kind] === "capture" || PART[node.kind] === "render";
  if (session.nodes.some((node) => isDevice(node) && (!node.enabled || node.bypass) && connected(node))) return false;
  const count = (wanted: Part) =>
    session.nodes.filter((node) => PART[node.kind] === wanted && hasConnection(node)).length;
  if (count("capture") > 1 || count("render") > 1) return false;
  if (
    enabledEdges.some((edge) => {
      const from = portChannels(session, edge.sourceNode, edge.sourcePort);
      return from === undefined || from !== portChannels(session, edge.destinationNode, edge.destinationPort);
    })
  )
    return false;
  if (independentPaths(pruneInactiveUpstream(session)) > 1) return false;
  if (pruneInactiveUpstream(session, false).nodes.some((node) => !connected(node))) return false;
  const reached = (wanted: Part) => session.nodes.some((node) => PART[node.kind] === wanted && connected(node));
  return reached("capture") && reached("render");
}

/** The cable-route rule of `crates/control/src/cable_routes.rs` (`cable_route_check`). */
function isCableRoute(session: Session): boolean {
  const allSources = session.nodes.filter((node) => node.enabled && node.kind === "virtualRenderSource");
  if (allSources.length === 0) return false;
  const activeSources = allSources.filter((node) => !node.bypass);
  if (activeSources.length === 0) {
    const anotherSource = session.nodes.some(
      (node) =>
        node.enabled &&
        node.kind !== "virtualRenderSource" &&
        (PART[node.kind] === "capture" || PART[node.kind] === "otherSource"),
    );
    const cableSink = session.nodes.some((node) => node.enabled && !node.bypass && node.kind === "virtualCaptureSink");
    if (anotherSource || !cableSink) return false;
  }
  return true;
}

/** The worker the backend plays `session` on. */
export function harnessWorker(session: Session): HarnessWorker {
  const pruned = pruneInactiveUpstream(session);
  if (isCableRoute(pruned)) return "cable";
  return endpointWorkerApplies(session) ? "endpoint" : "paths";
}
