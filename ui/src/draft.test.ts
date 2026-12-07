import { describe, expect, it } from "vitest";
import type { ApplicationInfo, PluginScanEntry, Session } from "@audiorouter/contracts";
import {
  addSourceToOccupiedOutput,
  appendApplicationCaptureGroup,
  appendApplicationCaptureNode,
  appendApplicationCapturePathNode,
  applicationCaptureChoices,
  applicationOnlyRouteSource,
  independentPaths,
  generatedOnlyRoute,
  needsNativePaths,
  unboundDeviceNodes,
  isParameterOnlyChange,
  pluginCatalog,
  STANDARD_PLUGIN_FOLDERS,
  mixerInputs,
  mixerRouteSources,
  pruneInactiveUpstream,
  mixerInputVolumeKey,
  mixedApplicationRouteOtherSources,
  rebindApplicationCaptureNode,
  appendDraftConnection,
  appendEndpointLoopbackNode,
  appendLibraryNode,
  appendPluginPlaceholderNode,
  replaceDraftSidechainConnection,
  appendVirtualBusNode,
  copyDraftNode,
  duplicateDraftNode,
  pasteDraftNode,
  GAIN_MAX_DB,
  GAIN_MIN_DB,
  type LibraryNodeKind,
  removeDraftNode,
  resetNodeDraftParameters,
  routeFedMixerToOccupiedOutput,
  setNodeDraftName,
  setNodeDraftParameter,
  setSessionDraftName,
} from "./draft";
import { demoSession } from "./fixtures";
import { unfedRouteNodes } from "./draft";
import { insertDraftPluginProcessor, insertDraftProcessor } from "./draft";

describe("Meter insertion", () => {
  it.each([1, 2] as const)("preserves downstream mixing and source channels (%i)", (channels) => {
    let session = appendLibraryNode({ ...demoSession, nodes: [], edges: [] }, "gain");
    session = appendLibraryNode(session, "compressor");
    const [source, destination] = session.nodes;
    session = {
      ...session,
      nodes: session.nodes.map((node) =>
        node.id === source.id ? { ...node, ports: node.ports.map((port) => ({ ...port, channels })) } : node,
      ),
    };
    session = appendDraftConnection(session, source.id, "out", destination.id, "in");
    const original = { ...session.edges[0], matrix: channels === 1 ? [0.5, 0.75] : [0.5, 0.25, 0.75, 1] };
    const inserted = insertDraftProcessor({ ...session, edges: [original] }, original.id, "meter");
    const meter = inserted.nodes.at(-1)!;
    expect(meter.kind).toBe("meter");
    expect(meter.ports.map((port) => [port.direction, port.channels])).toEqual([
      ["input", channels],
      ["output", channels],
    ]);
    expect(inserted.edges).toHaveLength(2);
    expect(inserted.edges.find((edge) => edge.sourceNode === meter.id)?.matrix).toEqual(original.matrix);
    expect(inserted.edges.find((edge) => edge.destinationNode === meter.id)?.sourceNode).toBe(source.id);
  });
});

describe("output fan-out across library tools", () => {
  const nodeKinds: Record<LibraryNodeKind, true> = {
    physicalInput: true,
    physicalOutput: true,
    testSignal: true,
    audioFile: true,
    soundboard: true,
    mixer: true,
    gain: true,
    volume: true,
    bassTreble: true,
    dehum: true,
    declick: true,
    inputSwitch: true,
    outputSwitch: true,
    duck: true,
    denoise: true,
    speechDenoise: true,
    spectralGate: true,
    funVoiceChanger: true,
    firFilter: true,
    timeShift: true,
    mute: true,
    meter: true,
    parametricEq: true,
    compressor: true,
    gate: true,
    limiter: true,
    delay: true,
    graphicEq: true,
    pitch: true,
    recorder: true,
    networkSend: true,
    networkReceive: true,
  };

  it("allows every output-capable library node to feed multiple outputs and a Mixer", () => {
    for (const kind of Object.keys(nodeKinds) as LibraryNodeKind[]) {
      let session: Session = { ...demoSession, edges: [] };
      session = appendLibraryNode(session, kind);
      const source = session.nodes.at(-1)!;
      const outputPort = source.ports.find((port) => port.direction === "output");
      if (!outputPort) continue;

      session = appendLibraryNode(session, "mixer");
      const mixer = session.nodes.at(-1)!;
      session = appendLibraryNode(session, "physicalOutput");
      const outputOne = session.nodes.at(-1)!;
      session = appendLibraryNode(session, "physicalOutput");
      const outputTwo = session.nodes.at(-1)!;
      session = appendLibraryNode(session, "physicalOutput");
      const mixedOutput = session.nodes.at(-1)!;

      session = appendDraftConnection(session, source.id, outputPort.name, outputOne.id, "in");
      session = appendDraftConnection(session, source.id, outputPort.name, outputTwo.id, "in");
      session = appendDraftConnection(session, source.id, outputPort.name, mixer.id, "in");
      session = appendDraftConnection(session, mixer.id, "out", mixedOutput.id, "in");
      const directOutputEdge = session.edges.find(
        (edge) => edge.sourceNode === source.id && edge.destinationNode === outputOne.id,
      )!;
      session = routeFedMixerToOccupiedOutput(session, directOutputEdge.id, mixer.id, "out")!;

      expect(
        session.edges.filter((edge) => edge.sourceNode === source.id && edge.sourcePort === outputPort.name),
      ).toHaveLength(2);
      expect(
        session.edges.some((edge) => edge.sourceNode === mixer.id && edge.destinationNode === mixedOutput.id),
      ).toBe(true);
      expect(session.edges.some((edge) => edge.sourceNode === mixer.id && edge.destinationNode === outputOne.id)).toBe(
        true,
      );
    }
  });

  it("allows a scanned plugin output to feed multiple destinations", () => {
    let session = appendPluginPlaceholderNode(
      { ...demoSession, edges: [] },
      {
        path: "C:\\Plugins\\effect.dll",
        identity: {
          path: "C:\\Plugins\\effect.dll",
          binaryPath: "C:\\Plugins\\effect.dll",
          format: "vst2",
          architecture: "x64",
          fileBytes: 10,
          sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
          vendor: "Test vendor",
          version: "1.0",
          classIds: ["test-class"],
          compatibility: "supportedVst2X64Gated",
          instrument: false,
          role: "effect",
        },
        error: null,
        errorCode: null,
      },
    );
    const plugin = session.nodes.at(-1)!;
    session = appendLibraryNode(session, "physicalOutput");
    const firstOutput = session.nodes.at(-1)!;
    session = appendLibraryNode(session, "physicalOutput");
    const secondOutput = session.nodes.at(-1)!;

    session = appendDraftConnection(session, plugin.id, "out", firstOutput.id, "in");
    session = appendDraftConnection(session, plugin.id, "out", secondOutput.id, "in");

    expect(session.edges.filter((edge) => edge.sourceNode === plugin.id && edge.sourcePort === "out")).toHaveLength(2);
  });
});

describe("source-less playback branches", () => {
  it("ignores a detached filter chain without deleting it or masking unbound real sources", () => {
    let session: Session = { ...demoSession, edges: [] };
    session = appendLibraryNode(session, "spectralGate");
    session = appendLibraryNode(session, "parametricEq");
    const gate = session.nodes.find((node) => node.kind === "spectralGate")!;
    const eq = session.nodes.find((node) => node.kind === "parametricEq")!;
    session = appendDraftConnection(session, "mic", "out", "headphones", "in");
    session = appendDraftConnection(session, gate.id, "out", eq.id, "in");
    const before = JSON.stringify(session);
    const pruned = pruneInactiveUpstream(session);
    expect(pruned.nodes.some((node) => node.id === gate.id || node.id === eq.id)).toBe(false);
    expect(unfedRouteNodes(session).map((node) => node.id)).toContain(gate.id);
    expect(independentPaths(session)).toHaveLength(1);
    expect(unboundDeviceNodes(session).map((node) => node.id)).toContain("mic");
    expect(JSON.stringify(session)).toBe(before);
  });
});

describe("appendLibraryNode", () => {
  it("adds a bounded Test Signal source with conservative defaults", () => {
    const next = appendLibraryNode(demoSession, "testSignal");
    expect(next.nodes.at(-1)).toMatchObject({
      kind: "testSignal",
      parameters: { frequencyHz: 440, levelDb: -18, durationMs: 1000 },
      ports: [{ name: "out", direction: "output", channels: 2 }],
    });
  });

  it("adds a recorder sink as a stopped graph draft node", () => {
    const next = appendLibraryNode(demoSession, "recorder");
    const recorder = next.nodes.at(-1);
    expect(recorder).toMatchObject({
      kind: "recorder",
      enabled: true,
      bypass: false,
      ports: [
        { name: "in", direction: "input", channels: 2 },
        { name: "out", direction: "output", channels: 2 },
      ],
    });
  });

  it("adds a valid built-in processor without changing revision or edges", () => {
    const next = appendLibraryNode(demoSession, "gain");
    const added = next.nodes.at(-1);
    expect(added).toMatchObject({
      id: "gain-1",
      kind: "gain",
      name: "Gain 1",
      enabled: true,
      bypass: false,
      parameters: { gainDb: 0 },
    });
    expect(added?.ports).toEqual([
      { name: "in", direction: "input", channels: 2 },
      { name: "out", direction: "output", channels: 2 },
    ]);
    expect(next.revision).toBe(demoSession.revision);
    expect(next.edges).toEqual(demoSession.edges);
  });

  it("chooses the next deterministic id when a processor already exists", () => {
    const once = appendLibraryNode(demoSession, "meter");
    const twice = appendLibraryNode(once, "meter");
    expect(twice.nodes.slice(-2).map((node) => node.id)).toEqual(["meter-1", "meter-2"]);
  });

  it("adds a supported scan identity as an enabled plugin node", () => {
    const next = appendPluginPlaceholderNode(demoSession, {
      path: "C:\\Plugins\\effect.dll",
      identity: {
        path: "C:\\Plugins\\effect.dll",
        binaryPath: "C:\\Plugins\\effect.dll",
        format: "vst2",
        architecture: "x64",
        fileBytes: 10,
        sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        vendor: "Test vendor",
        version: "1.0",
        classIds: ["test-class"],
        compatibility: "supportedVst2X64Gated",
        instrument: false,
        role: "effect",
      },
      error: null,
      errorCode: null,
    });
    expect(next.nodes.at(-1)).toMatchObject({
      kind: "plugin",
      enabled: true,
      name: "effect 1",
      parameters: { format: "vst2", fingerprint: expect.any(String), classId: "test-class" },
    });
    expect(next.edges).toEqual(demoSession.edges);
  });

  it("renames without changing identity, revision, or topology", () => {
    const renamed = setNodeDraftName(demoSession, "voice", "  Voice processing  ");
    expect(renamed.nodes.find((node) => node.id === "voice")?.name).toBe("Voice processing");
    expect(renamed.id).toBe(demoSession.id);
    expect(renamed.revision).toBe(demoSession.revision);
    expect(renamed.edges).toEqual(demoSession.edges);
    expect(() => setNodeDraftName(demoSession, "voice", " ")).toThrow("cannot be empty");
    expect(() => setNodeDraftName(demoSession, "voice", "x".repeat(121))).toThrow("120");
  });

  it("removes a node and only its incident edges", () => {
    const connected = appendDraftConnection(demoSession, "mic", "out", "voice", "in");
    const reduced = removeDraftNode(connected, "voice");
    expect(reduced.nodes.map((node) => node.id)).toEqual(["mic", "headphones"]);
    expect(reduced.edges).toEqual([]);
    expect(reduced.revision).toBe(demoSession.revision);
    expect(() => removeDraftNode(reduced, "voice")).toThrow("Unknown draft node");
  });

  it("keeps one-node drafts valid", () => {
    const single = { ...demoSession, nodes: [demoSession.nodes[0]], edges: [] };
    expect(() => removeDraftNode(single, demoSession.nodes[0].id)).toThrow("at least one tool");
  });

  it("duplicates a node without copying edges or changing the revision", () => {
    const connected = appendDraftConnection(demoSession, "mic", "out", "voice", "in");
    const duplicated = duplicateDraftNode(connected, "voice");
    const copy = duplicated.nodes.at(-1);
    expect(copy).toMatchObject({
      id: "voice-copy-1",
      name: "Voice gain copy 1",
      kind: "gain",
      parameters: { gainDb: 0 },
    });
    expect(duplicated.edges).toEqual(connected.edges);
    expect(duplicated.revision).toBe(demoSession.revision);
    const twice = duplicateDraftNode(duplicated, "voice");
    expect(twice.nodes.at(-1)?.id).toBe("voice-copy-2");
    // Copying a copy numbers from the original instead of nesting.
    const ofCopy = duplicateDraftNode(twice, "voice-copy-1");
    expect(ofCopy.nodes.at(-1)?.id).toBe("voice-copy-3");
  });

  it("keeps pasted IDs within the backend's 128-byte limit", () => {
    const long = { ...demoSession.nodes.find((node) => node.id === "voice")!, id: `v${"é".repeat(63)}` };
    const session = { ...demoSession, nodes: [...demoSession.nodes, long] };
    let next = session;
    for (let index = 0; index < 3; index += 1) next = duplicateDraftNode(next, long.id);
    const ids = next.nodes.slice(-3).map((node) => node.id);
    expect(new Set(ids).size).toBe(3);
    for (const id of ids) {
      expect(new TextEncoder().encode(id).length).toBeLessThanOrEqual(128);
      expect(id).toMatch(/-copy-\d$/);
    }
  });

  it("pastes a configured node into another session with a fresh identity and no associations", () => {
    const sourceNode = demoSession.nodes.find((node) => node.id === "voice")!;
    const connectedSource = appendDraftConnection(
      { ...demoSession, id: "source-session" },
      "voice",
      "out",
      "headphones",
      "in",
    );
    const source = {
      ...connectedSource,
      nodes: connectedSource.nodes.map((node) =>
        node.id === sourceNode.id ? { ...node, name: "Voice color", enabled: false, parameters: { gainDb: 7 } } : node,
      ),
    };
    const clipboard = copyDraftNode(source, sourceNode.id);
    const target = { ...demoSession, id: "target-session", nodes: [demoSession.nodes[0]], edges: [] };
    const pasted = pasteDraftNode(target, clipboard);

    expect(pasted.nodes.at(-1)).toMatchObject({
      id: `${sourceNode.id}-copy-1`,
      name: "Voice color copy 1",
      kind: "gain",
      enabled: false,
      parameters: { gainDb: 7 },
    });
    expect(pasted.edges).toEqual([]);
    expect(source.edges).toHaveLength(1);
    expect(pasted.revision).toBe(target.revision);
    const pastedAgain = pasteDraftNode(pasted, clipboard).nodes.at(-1);
    expect(pastedAgain?.id).toBe(`${sourceNode.id}-copy-2`);
    expect(pastedAgain?.name).toBe("Voice color copy 2");
  });

  it("clears a Duck's side-chain node reference when copying", () => {
    const withDuck = appendLibraryNode(demoSession, "duck");
    const duck = withDuck.nodes.at(-1)!;
    const associated = {
      ...withDuck,
      nodes: withDuck.nodes.map((node) =>
        node.id === duck.id ? { ...node, parameters: { ...node.parameters, keyNodeId: "mic" } } : node,
      ),
    };
    const copied = copyDraftNode(associated, duck.id);
    expect(copied.parameters.keyNodeId).toBe("");
    expect(pasteDraftNode(demoSession, copied).nodes.at(-1)?.parameters.keyNodeId).toBe("");
  });

  it("resets supported parameters without changing topology", () => {
    const changed = {
      ...demoSession,
      nodes: demoSession.nodes.map((node) => (node.id === "voice" ? { ...node, parameters: { gainDb: 8 } } : node)),
    };
    const reset = resetNodeDraftParameters(changed, "voice");
    expect(reset.nodes.find((node) => node.id === "voice")?.parameters).toEqual({ gainDb: 0 });
    expect(reset.revision).toBe(demoSession.revision);
    expect(() => resetNodeDraftParameters(demoSession, "mic")).not.toThrow();
  });

  it("resets every built-in processor to its declared draft defaults", () => {
    const withEq = appendLibraryNode(demoSession, "parametricEq");
    const changed = {
      ...withEq,
      nodes: withEq.nodes.map((node) =>
        node.kind === "parametricEq" ? { ...node, parameters: { frequencyHz: 12_000, q: 8, gainDb: 18 } } : node,
      ),
    };
    const reset = resetNodeDraftParameters(changed, "parametricEq-1");
    expect(reset.nodes.at(-1)?.parameters).toEqual(
      expect.objectContaining({ frequencyHz: 1000, q: 1, gainDb: 0, band7Enabled: false, band7Type: "peaking" }),
    );
    expect(reset.edges).toEqual(demoSession.edges);
  });

  it("keeps gain drafts inside the documented range", () => {
    expect(setNodeDraftParameter(demoSession, "voice", "gainDb", GAIN_MAX_DB).nodes[1].parameters.gainDb).toBe(24);
    expect(setNodeDraftParameter(demoSession, "voice", "gainDb", GAIN_MIN_DB).nodes[1].parameters.gainDb).toBe(-60);
    expect(() => setNodeDraftParameter(demoSession, "voice", "gainDb", 24.1)).toThrow("between -60 and 24");
  });

  it("normalizes and bounds session names", () => {
    expect(setSessionDraftName(demoSession, "  Streaming setup  ").name).toBe("Streaming setup");
    expect(() => setSessionDraftName(demoSession, " ")).toThrow("cannot be empty");
    expect(() => setSessionDraftName(demoSession, "x".repeat(121))).toThrow("120");
  });
});

describe("appendEndpointLoopbackNode", () => {
  it("adds an exact, stopped endpoint-loopback source without changing topology", () => {
    const next = appendEndpointLoopbackNode(demoSession, "  endpoint-render-1  ");
    expect(next.nodes.at(-1)).toMatchObject({
      id: "endpoint-loopback-1",
      kind: "endpointLoopback",
      enabled: false,
      parameters: { endpointId: "endpoint-render-1" },
      ports: [{ name: "out", direction: "output", channels: 2 }],
    });
    expect(next.revision).toBe(demoSession.revision);
    expect(next.edges).toEqual(demoSession.edges);
  });

  it("rejects an absent exact endpoint identity", () => {
    expect(() => appendEndpointLoopbackNode(demoSession, "  ")).toThrow("exact render endpoint");
  });
});

describe("appendVirtualBusNode", () => {
  it("adds enabled cable source and destination nodes named after their Windows devices", () => {
    const source = appendVirtualBusNode(demoSession, " cable-a ", "renderSource");
    const sink = appendVirtualBusNode(source, "cable-b", "captureSink");
    expect(source.nodes.at(-1)).toMatchObject({
      kind: "virtualRenderSource",
      name: "Cable A Input",
      enabled: true,
      parameters: { busId: "cable-a" },
      ports: [{ name: "out", direction: "output", channels: 2 }],
    });
    expect(sink.nodes.at(-1)).toMatchObject({
      kind: "virtualCaptureSink",
      name: "Cable B Output",
      enabled: true,
      parameters: { busId: "cable-b" },
      ports: [{ name: "in", direction: "input", channels: 2 }],
    });
    expect(sink.edges).toEqual(demoSession.edges);
  });

  it("connects virtual source and sink nodes to the surrounding graph", () => {
    const withSource = appendVirtualBusNode(demoSession, "bus-1", "renderSource");
    const withBoth = appendVirtualBusNode(withSource, "bus-1", "captureSink");
    const routed = appendDraftConnection(
      appendDraftConnection(withBoth, "virtual-render-source-1", "out", "headphones", "in"),
      "mic",
      "out",
      "virtual-capture-sink-1",
      "in",
    );
    expect(routed.edges).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ sourceNode: "virtual-render-source-1", destinationNode: "headphones" }),
        expect.objectContaining({ sourceNode: "mic", destinationNode: "virtual-capture-sink-1" }),
      ]),
    );
  });

  it("rejects an absent bus identity", () => {
    expect(() => appendVirtualBusNode(demoSession, " ", "captureSink")).toThrow("existing virtual bus identity");
  });
});

describe("destination connection creation", () => {
  it.each([
    ["physical output", () => demoSession, "headphones", "in"],
    ["processor", () => appendLibraryNode(demoSession, "compressor"), "compressor-1", "in"],
    ["recorder", () => appendLibraryNode(demoSession, "recorder"), "recorder-1", "in"],
    [
      "existing virtual capture sink",
      () => appendVirtualBusNode(demoSession, "cable-bus", "captureSink"),
      "virtual-capture-sink-1",
      "in",
    ],
  ])("connects a source into a %s destination", (_label, makeSession, destinationNode, destinationPort) => {
    const next = appendDraftConnection(makeSession(), "mic", "out", destinationNode, destinationPort);
    expect(next.edges).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ sourceNode: "mic", sourcePort: "out", destinationNode, destinationPort }),
      ]),
    );
  });

  it("inserts a visible mixer when a second source is connected to the occupied physical output", () => {
    const baseRoute = appendDraftConnection(demoSession, "mic", "out", "headphones", "in");
    const signal = appendLibraryNode(baseRoute, "testSignal");
    const routed = addSourceToOccupiedOutput(signal, "edge-1", "testSignal-1", "out");
    const mixer = routed.nodes.find((node) => node.kind === "mixer");
    expect(mixer).toBeDefined();
    expect(
      routed.edges.filter((edge) => edge.destinationNode === mixer?.id && edge.destinationPort === "in"),
    ).toHaveLength(2);
    expect(routed.edges).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ sourceNode: "mic", destinationNode: mixer?.id }),
        expect.objectContaining({ sourceNode: "testSignal-1", destinationNode: mixer?.id }),
        expect.objectContaining({ sourceNode: mixer?.id, destinationNode: "headphones" }),
      ]),
    );
  });

  it("replaces an occupied plugin sidechain edge without inserting a Mixer", () => {
    const pluginEntry: PluginScanEntry = {
      path: "C:\\Plugins\\sidechain.vst3",
      identity: {
        path: "C:\\Plugins\\sidechain.vst3",
        binaryPath: "C:\\Plugins\\sidechain.vst3\\Contents\\x86_64-win\\sidechain.vst3",
        format: "vst3",
        architecture: "x64",
        fileBytes: 10,
        sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        vendor: "Test vendor",
        version: "1.0",
        classIds: ["test-class"],
        compatibility: "supportedVst3X64",
        instrument: false,
        role: "effect",
      },
      error: null,
      errorCode: null,
    };
    let session = appendPluginPlaceholderNode({ ...demoSession, edges: [] }, pluginEntry);
    session = {
      ...session,
      nodes: session.nodes.map((node) =>
        node.id === "plugin-1"
          ? { ...node, ports: [...node.ports, { name: "sidechain", direction: "input" as const, channels: 1 }] }
          : node,
      ),
    };
    session = appendLibraryNode(session, "testSignal");
    session = appendDraftConnection(session, "mic", "out", "plugin-1", "sidechain");
    const before = session;
    const replaced = replaceDraftSidechainConnection(session, "edge-1", "testSignal-1", "out", "plugin-1", "sidechain");

    expect(replaced.edges).toHaveLength(1);
    expect(replaced.edges[0]).toMatchObject({
      sourceNode: "testSignal-1",
      destinationNode: "plugin-1",
      destinationPort: "sidechain",
    });
    expect(replaced.nodes.filter((node) => node.kind === "mixer")).toHaveLength(0);
    expect(before.edges[0]).toMatchObject({ sourceNode: "mic", destinationPort: "sidechain" });
  });
});

describe("application capture identity", () => {
  const app = (
    processId: number,
    executable: string,
    executablePath: string,
    creationTime100ns: string,
    audioSessionCount = 0,
  ): ApplicationInfo => ({
    processId,
    executable,
    executablePath,
    creationTime100ns,
    audioActivity: audioSessionCount > 0 ? "active" : "none",
    captureCapability: "notObserved",
    audioSessionCount,
    activeAudioSessionCount: audioSessionCount,
    captureSessionCount: 0,
    renderSessionCount: audioSessionCount,
    audioDisplayNames: [],
    audioEndpoints: [],
  });

  it("lists running applications without a microphone session and folds same-path helpers", () => {
    const discordRoot = app(36808, "Discord.exe", "C:\\Discord\\app-1.0.9259\\Discord.exe", "100");
    const discordHelper = app(26164, "Discord.exe", "C:\\Discord\\app-1.0.9259\\Discord.exe", "101");
    const browser = app(9, "browser.exe", "C:\\Browser\\browser.exe", "50", 1);
    const choices = applicationCaptureChoices([discordHelper, browser, discordRoot]);
    expect(choices.withAudio).toEqual([browser]);
    expect(choices.other).toEqual([discordRoot]);
  });

  it("shows one entry for an application whose helper processes use audio", () => {
    const root = app(36808, "Discord.exe", "C:\\Discord\\app-1.0.9259\\Discord.exe", "100");
    const voice = app(51156, "Discord.exe", "C:\\Discord\\app-1.0.9259\\Discord.exe", "105", 1);
    const media = app(53964, "Discord.exe", "C:\\Discord\\app-1.0.9259\\Discord.exe", "104", 2);
    expect(applicationCaptureChoices([voice, media, root])).toEqual({ withAudio: [root], other: [] });
  });

  it("identifies a route whose only enabled source is one bound application", () => {
    const withApp = appendApplicationCaptureNode(
      {
        ...demoSession,
        nodes: demoSession.nodes.filter((node) => !["physicalInput", "testSignal", "audioFile"].includes(node.kind)),
      },
      app(7, "Discord.exe", "C:\\Discord\\app-1\\Discord.exe", "1"),
    );
    expect(applicationOnlyRouteSource(withApp)?.kind).toBe("applicationCapture");
    expect(applicationOnlyRouteSource(demoSession)).toBeNull();
    const withMic = {
      ...withApp,
      nodes: [
        ...withApp.nodes,
        { ...withApp.nodes.at(-1)!, id: "mic", kind: "physicalInput" as const, parameters: {} },
      ],
    };
    expect(applicationOnlyRouteSource(withMic)).toBeNull();
    const disabledMic = {
      ...withMic,
      nodes: withMic.nodes.map((node) => (node.id === "mic" ? { ...node, enabled: false } : node)),
    };
    expect(applicationOnlyRouteSource(disabledMic)?.kind).toBe("applicationCapture");
    const appId = withApp.nodes.at(-1)!.id;
    expect(mixedApplicationRouteOtherSources(withMic, appId).map((node) => node.id)).toEqual(["mic"]);
    expect(mixedApplicationRouteOtherSources(disabledMic, appId)).toEqual([]);
  });

  it("rebinds a node in place, keeping its id, connections, and custom settings", () => {
    const withNode = appendApplicationCaptureNode(
      demoSession,
      app(1284, "Discord.exe", "C:\\Discord\\app-1.0.9258\\Discord.exe", "100"),
    );
    const nodeId = withNode.nodes.at(-1)!.id;
    const custom = setNodeDraftParameter(withNode, nodeId, "muted", true);
    const next = rebindApplicationCaptureNode(
      custom,
      nodeId,
      app(36808, "Discord.exe", "C:\\Discord\\app-1.0.9259\\Discord.exe", "200"),
    );
    const node = next.nodes.find((candidate) => candidate.id === nodeId)!;
    expect(next.nodes).toHaveLength(custom.nodes.length);
    expect(next.edges).toEqual(custom.edges);
    expect(node.name).toBe("Discord.exe capture 1");
    expect(node.parameters).toEqual({
      muted: true,
      executable: "Discord.exe",
      executablePath: "C:\\Discord\\app-1.0.9259\\Discord.exe",
      processPolicy: "selectedInstance",
      processId: 36808,
      creationTime100ns: "200",
    });
  });

  it("renames only generated names and drops a stale instance identity", () => {
    const withNode = appendApplicationCaptureNode(demoSession, app(1, "game.exe", "C:\\game.exe", "1"));
    const nodeId = withNode.nodes.at(-1)!.id;
    const renamed = rebindApplicationCaptureNode(withNode, nodeId, {
      ...app(2, "chat.exe", "C:\\chat.exe", "2"),
      creationTime100ns: null,
    });
    const node = renamed.nodes.find((candidate) => candidate.id === nodeId)!;
    expect(node.name).toBe("chat.exe capture 1");
    expect(node.parameters).toEqual({
      executable: "chat.exe",
      executablePath: "C:\\chat.exe",
      processPolicy: "allVerifiedInstances",
    });
    const custom = setNodeDraftName(withNode, nodeId, "Voice chat");
    expect(
      rebindApplicationCaptureNode(custom, nodeId, app(3, "chat.exe", "C:\\chat.exe", "3")).nodes.find(
        (candidate) => candidate.id === nodeId,
      )!.name,
    ).toBe("Voice chat");
    expect(() =>
      rebindApplicationCaptureNode(withNode, withNode.nodes[0].id, app(3, "chat.exe", "C:\\chat.exe", "3")),
    ).toThrow(/application capture node/);
  });
});

describe("appendApplicationCaptureNode", () => {
  it("creates an enabled capture source bound to the observed process identity", () => {
    const next = appendApplicationCaptureNode(demoSession, {
      processId: 42,
      executable: "game.exe",
      executablePath: "C:\\Games\\game.exe",
      creationTime100ns: "123456789",
      audioActivity: "active",
      captureCapability: "observed",
      audioSessionCount: 1,
      activeAudioSessionCount: 1,
      captureSessionCount: 0,
      renderSessionCount: 1,
      audioDisplayNames: ["Game"],
      audioEndpoints: [],
    });
    expect(next.nodes.at(-1)).toMatchObject({
      id: "application-capture-1",
      kind: "applicationCapture",
      enabled: true,
      parameters: {
        executable: "game.exe",
        executablePath: "C:\\Games\\game.exe",
        processPolicy: "selectedInstance",
        processId: 42,
        creationTime100ns: "123456789",
      },
      ports: [{ name: "out", direction: "output", channels: 2 }],
    });
  });

  it("adds a closed application's executable selector without storing a PID", () => {
    const next = appendApplicationCapturePathNode(demoSession, "C:\\Games\\game.exe");
    expect(next.nodes.at(-1)).toMatchObject({
      kind: "applicationCapture",
      name: "game.exe capture 1",
      parameters: {
        executable: "game.exe",
        executablePath: "C:\\Games\\game.exe",
        processPolicy: "allVerifiedInstances",
      },
    });
    expect(next.nodes.at(-1)?.parameters).not.toHaveProperty("processId");
    expect(next.edges).toEqual(demoSession.edges);
  });

  it.each(["", "game.exe", "C:\\Games\\game.txt", "C:\\Games\\bad?.exe", "C:\\Games\\bad.exe\n"])(
    "rejects an invalid executable path: %s",
    (path) => {
      expect(() => appendApplicationCapturePathNode(demoSession, path)).toThrow(/full Windows path|\.exe/);
    },
  );

  it("expands a group into app sources connected to one Mixer and de-duplicates paths", () => {
    const running: ApplicationInfo = {
      processId: 42,
      executable: "chat.exe",
      executablePath: "C:\\Apps\\chat.exe",
      creationTime100ns: "123",
      audioActivity: "active",
      captureCapability: "observed",
      audioSessionCount: 1,
      activeAudioSessionCount: 1,
      captureSessionCount: 0,
      renderSessionCount: 1,
      audioDisplayNames: ["Chat"],
      audioEndpoints: [],
    };
    const result = appendApplicationCaptureGroup(demoSession, [running], ["c:\\apps\\CHAT.exe", "D:\\Games\\game.exe"]);
    const sources = result.session.nodes.filter((node) => node.kind === "applicationCapture");
    const mixer = result.session.nodes.find((node) => node.id === result.mixerId)!;
    expect(sources).toHaveLength(2);
    expect(sources[0].parameters.processPolicy).toBe("allVerifiedInstances");
    expect(sources[0].parameters).not.toHaveProperty("processId");
    expect(sources[1].parameters).toEqual({
      executable: "game.exe",
      executablePath: "D:\\Games\\game.exe",
      processPolicy: "allVerifiedInstances",
    });
    expect(
      result.session.edges.filter((edge) => edge.destinationNode === mixer.id && edge.destinationPort === "in"),
    ).toHaveLength(2);
    expect(result.session.edges).toHaveLength(demoSession.edges.length + 2);
    for (const edge of demoSession.edges) expect(result.session.edges).toContainEqual(edge);
  });

  it("rejects a group with fewer than two unique app selectors atomically", () => {
    expect(() => appendApplicationCaptureGroup(demoSession, [], ["C:\\Apps\\chat.exe"])).toThrow(/at least two/);
    expect(() => appendApplicationCaptureGroup(demoSession, [], ["C:\\Apps\\chat.exe", "c:\\apps\\CHAT.exe"])).toThrow(
      /at least two/,
    );
  });
});

describe("per-source volume", () => {
  const mixerSession = (): Session => {
    let next = appendLibraryNode(demoSession, "mixer");
    next = appendLibraryNode(next, "volume");
    const mixerId = next.nodes.find((node) => node.kind === "mixer")!.id;
    const volumeId = next.nodes.find((node) => node.kind === "volume")!.id;
    next = appendDraftConnection(next, "mic", "out", volumeId, "in");
    next = appendDraftConnection(next, volumeId, "out", mixerId, "in");
    return next;
  };

  it("adds a Volume tool at 100 % and validates its range", () => {
    const session = mixerSession();
    const volume = session.nodes.find((node) => node.kind === "volume")!;
    expect(volume.parameters).toEqual({ percent: 100 });
    expect(
      setNodeDraftParameter(session, volume.id, "percent", 110).nodes.find((node) => node.id === volume.id)!.parameters
        .percent,
    ).toBe(110);
    expect(() => setNodeDraftParameter(session, volume.id, "percent", 201)).toThrow(/0 and 200/);
  });

  it("lists Mixer inputs with a default of 100 % and stores per-input volume by upstream node", () => {
    const session = mixerSession();
    const mixer = session.nodes.find((node) => node.kind === "mixer")!;
    const [input] = mixerInputs(session, mixer.id);
    expect(input.upstream.kind).toBe("volume");
    expect(input.percent).toBe(100);
    const key = mixerInputVolumeKey(input.upstream.id);
    expect(key).toBe(`inputVolume:${input.upstream.id}`);
    const updated = setNodeDraftParameter(session, mixer.id, key, 50);
    expect(mixerInputs(updated, mixer.id)[0].percent).toBe(50);
    expect(() => setNodeDraftParameter(session, mixer.id, key, 101)).toThrow(/0 and 100/);
    expect(mixerInputs(session, "missing")).toEqual([]);
  });
});

describe("Mixer route sources", () => {
  const app = (processId: number): ApplicationInfo => ({
    processId,
    executable: "Discord.exe",
    executablePath: "C:\\Discord\\app-1\\Discord.exe",
    creationTime100ns: "1",
    audioActivity: "active",
    captureCapability: "notObserved",
    audioSessionCount: 1,
    activeAudioSessionCount: 1,
    captureSessionCount: 0,
    renderSessionCount: 1,
    audioDisplayNames: [],
    audioEndpoints: [],
  });
  const route = (): Session => {
    let next = appendLibraryNode(
      { ...demoSession, nodes: demoSession.nodes.filter((node) => node.kind !== "gain"), edges: [] },
      "mixer",
    );
    next = appendLibraryNode(next, "testSignal");
    next = appendApplicationCaptureNode(next, app(7));
    next = appendLibraryNode(next, "volume");
    const id = (kind: string) => next.nodes.find((node) => node.kind === kind)!.id;
    next = appendDraftConnection(next, id("applicationCapture"), "out", id("volume"), "in");
    next = appendDraftConnection(next, id("volume"), "out", id("mixer"), "in");
    next = appendDraftConnection(next, "mic", "out", id("mixer"), "in");
    next = appendDraftConnection(next, id("testSignal"), "out", id("mixer"), "in");
    return next;
  };

  it("walks processor chains to the real sources in Mixer connection order", () => {
    expect(mixerRouteSources(route())?.map((node) => node.kind)).toEqual([
      "applicationCapture",
      "physicalInput",
      "testSignal",
    ]);
  });

  it("prunes disabled sources that nothing feeds, like the engine", () => {
    const session = route();
    const withoutTone = {
      ...session,
      nodes: session.nodes.map((node) => (node.kind === "testSignal" ? { ...node, enabled: false } : node)),
    };
    expect(mixerRouteSources(withoutTone)?.map((node) => node.kind)).toEqual(["applicationCapture", "physicalInput"]);
    expect(pruneInactiveUpstream(withoutTone).edges.some((edge) => edge.sourceNode.startsWith("testSignal"))).toBe(
      false,
    );
    expect(pruneInactiveUpstream(session).nodes.some((node) => node.id === "headphones")).toBe(false);
  });

  it("returns null without exactly one enabled Mixer", () => {
    expect(mixerRouteSources(demoSession)).toBeNull();
  });

  // Issue #123: microphone → Mixer, Firefox → Duck → Mixer. The walk stopped
  // at Duck, so Play saw no application source and refused the route.
  it("walks through a Duck to the application it ducks", () => {
    let next = appendLibraryNode(
      { ...demoSession, nodes: demoSession.nodes.filter((node) => node.kind !== "gain"), edges: [] },
      "mixer",
    );
    next = appendApplicationCaptureNode(next, app(9));
    next = appendLibraryNode(next, "duck");
    const id = (kind: string) => next.nodes.find((node) => node.kind === kind)!.id;
    next = appendDraftConnection(next, "mic", "out", id("mixer"), "in");
    next = appendDraftConnection(next, id("applicationCapture"), "out", id("duck"), "in");
    next = appendDraftConnection(next, id("duck"), "out", id("mixer"), "in");
    expect(mixerRouteSources(next)?.map((node) => node.kind)).toEqual(["physicalInput", "applicationCapture"]);
  });
});

describe("isParameterOnlyChange", () => {
  it("ignores parameter key order, so a playing route is not saved again and again", () => {
    const draft = appendLibraryNode(demoSession, "spectralGate");
    const gate = draft.nodes.at(-1)!;
    expect(Object.keys(gate.parameters)).toEqual(["thresholdDb", "reductionDb", "learning"]);
    // The backend returns the same settings with sorted keys.
    const sorted = Object.fromEntries(Object.entries(gate.parameters).sort(([a], [b]) => a.localeCompare(b)));
    const saved = {
      ...draft,
      nodes: draft.nodes.map((node) => (node.id === gate.id ? { ...node, parameters: sorted } : node)),
    };
    expect(isParameterOnlyChange(saved, draft)).toBe(false);
    expect(isParameterOnlyChange(saved, setNodeDraftParameter(draft, gate.id, "thresholdDb", 6))).toBe(true);
  });

  it("accepts slider-style edits and rejects topology, flag, and name changes", () => {
    const withVolume = appendLibraryNode(demoSession, "volume");
    const volumeId = withVolume.nodes.at(-1)!.id;
    const saved = appendDraftConnection(withVolume, "mic", "out", volumeId, "in");
    expect(isParameterOnlyChange(saved, saved)).toBe(false);
    expect(isParameterOnlyChange(saved, setNodeDraftParameter(saved, volumeId, "percent", 50))).toBe(true);
    expect(isParameterOnlyChange(saved, appendLibraryNode(saved, "gain"))).toBe(false);
    expect(isParameterOnlyChange(saved, setNodeDraftName(saved, volumeId, "Discord level"))).toBe(false);
    expect(
      isParameterOnlyChange(saved, {
        ...saved,
        nodes: saved.nodes.map((node) => (node.id === volumeId ? { ...node, enabled: false } : node)),
      }),
    ).toBe(false);
    expect(saved.edges.length).toBeGreaterThan(0);
    expect(
      isParameterOnlyChange(saved, {
        ...setNodeDraftParameter(saved, volumeId, "percent", 50),
        edges: saved.edges.slice(1),
      }),
    ).toBe(false);
  });
});

describe("Input Switch routes", () => {
  it("treats an Input Switch as the convergence node for Play", () => {
    let next = appendLibraryNode(
      { ...demoSession, nodes: demoSession.nodes.filter((node) => node.kind !== "gain"), edges: [] },
      "inputSwitch",
    );
    next = appendApplicationCaptureNode(next, {
      processId: 9,
      executable: "Spotify.exe",
      executablePath: "C:\\Spotify\\Spotify.exe",
      creationTime100ns: "3",
      audioActivity: "active",
      captureCapability: "notObserved",
      audioSessionCount: 1,
      activeAudioSessionCount: 1,
      captureSessionCount: 0,
      renderSessionCount: 1,
      audioDisplayNames: [],
      audioEndpoints: [],
    });
    const switchId = next.nodes.find((node) => node.kind === "inputSwitch")!.id;
    const appId = next.nodes.find((node) => node.kind === "applicationCapture")!.id;
    next = appendDraftConnection(next, appId, "out", switchId, "a");
    next = appendDraftConnection(next, "mic", "out", switchId, "b");
    expect(next.nodes.find((node) => node.id === switchId)!.parameters).toEqual({ selected: "a", fade: "normal" });
    expect(mixerRouteSources(next)?.map((node) => node.kind)).toEqual(["applicationCapture", "physicalInput"]);
    expect(() => appendDraftConnection(next, "mic", "out", switchId, "a")).toThrow(/already has a connection/);
  });
});

describe("Output Switch routes", () => {
  it("adds one input and two named exclusive outputs", () => {
    const session = appendLibraryNode(
      { ...demoSession, nodes: demoSession.nodes.filter((node) => node.kind !== "gain"), edges: [] },
      "outputSwitch",
    );
    const outputSwitch = session.nodes.find((node) => node.kind === "outputSwitch")!;
    expect(outputSwitch.parameters).toEqual({ selected: "a" });
    expect(outputSwitch.ports).toEqual([
      { name: "in", direction: "input", channels: 2 },
      { name: "a", direction: "output", channels: 2 },
      { name: "b", direction: "output", channels: 2 },
    ]);
  });
});

describe("pluginCatalog", () => {
  const entry = (
    path: string,
    sha256: string,
    format: "vst3" | "vst2",
    compatibility: "supportedVst3X64" | "supportedVst2X64Gated" | "unsupportedFormat",
    instrument = false,
  ): PluginScanEntry => ({
    path,
    identity: {
      path,
      binaryPath: path,
      format,
      architecture: "x64" as const,
      fileBytes: 1,
      sha256,
      vendor: "Cockos",
      version: "1",
      classIds: [],
      compatibility,
      instrument,
      role: instrument ? "instrument" : "effect",
    },
    error: null,
    errorCode: null,
  });
  it("lists supported plugins once each, sorted by name, with format and folder", () => {
    const catalog = pluginCatalog([
      {
        directory: "C:\\A",
        entries: [
          entry("C:\\A\\ReaEQ.dll", "aa", "vst2", "supportedVst2X64Gated"),
          entry("C:\\A\\old32.dll", "bb", "vst2", "unsupportedFormat"),
        ],
      },
      {
        directory: "C:\\B",
        entries: [
          entry("C:\\A\\ReaEQ.dll", "aa", "vst2", "supportedVst2X64Gated"),
          entry("C:\\B\\Compressor.vst3", "cc", "vst3", "supportedVst3X64"),
        ],
      },
    ]);
    expect(catalog.map((item) => [item.name, item.format, item.folder])).toEqual([
      ["Compressor", "VST3", "C:\\B"],
      ["ReaEQ", "VST2", "C:\\B"],
    ]);
    expect(STANDARD_PLUGIN_FOLDERS).toContain("C:\\Program Files\\Common Files\\VST3");
  });
  it("keeps each scanned VST3 effect class selectable in the library", () => {
    const module = entry("C:\\B\\shell.vst3", "cc", "vst3", "supportedVst3X64");
    const identity = module.identity;
    if (!identity) throw new Error("test fixture must have a plugin identity");
    identity.classIds = ["A".repeat(32), "B".repeat(32)];
    const catalog = pluginCatalog([{ directory: "C:\\B", entries: [module] }]);
    expect(catalog).toHaveLength(2);
    expect(catalog.map((item) => item.entry.identity?.classIds[0])).toEqual(identity.classIds);
  });
  it("marks scanned instruments so the picker can list them apart from effects", () => {
    const catalog = pluginCatalog([
      {
        directory: "C:\\B",
        entries: [
          entry("C:\\B\\Synth.vst3", "dd", "vst3", "supportedVst3X64", true),
          entry("C:\\B\\Comp.vst3", "ee", "vst3", "supportedVst3X64"),
        ],
      },
    ]);
    expect(catalog.map((item) => [item.name, item.instrument])).toEqual([
      ["Comp", false],
      ["Synth", true],
    ]);
  });
  it("builds different node types for the exact VST3 classes found in a fresh overlapping scan", () => {
    const path = "C:\\VST3\\mda\\mda.vst3";
    const stale = entry(path, "cc", "vst3", "supportedVst3X64", true);
    const fresh = structuredClone(stale);
    if (!stale.identity) throw new Error("test fixture must have a plugin identity");
    delete stale.identity.role;
    expect(pluginCatalog([{ directory: "C:\\VST3", entries: [stale] }])).toEqual([]);
    if (!fresh.identity) throw new Error("test fixture must have a plugin identity");
    const effectId = "E".repeat(32);
    const synthId = "A".repeat(32);
    fresh.identity.role = "mixed";
    fresh.identity.instrument = false;
    fresh.identity.classIds = [effectId, synthId];
    fresh.identity.classes = [
      { id: effectId, name: "mda Delay", role: "effect" },
      { id: synthId, name: "mda JX10", role: "instrument" },
    ];
    const inventories = [
      { directory: "C:\\VST3", entries: [stale] },
      { directory: "C:\\VST3\\mda", entries: [fresh] },
    ];
    const catalog = pluginCatalog(inventories);
    expect(catalog.map((item) => item.name)).toEqual(["mda Delay", "mda JX10"]);
    const nodes = catalog.reduce((draft, item) => appendPluginPlaceholderNode(draft, item.entry), {
      ...demoSession,
      nodes: [],
      edges: [],
    } as Session).nodes;
    expect(nodes.map((node) => [node.parameters.classId, node.kind, node.ports.map((port) => port.direction)])).toEqual(
      [
        [effectId, "plugin", ["input", "output"]],
        [synthId, "instrument", ["output"]],
      ],
    );
    fresh.identity.role = "unknown";
    expect(pluginCatalog(inventories)).toEqual([]);
  });
  it("adds a scanned instrument as an Instrument node with an output only", () => {
    const synth = entry("C:\\B\\Synth.vst3", "dd", "vst3", "supportedVst3X64", true);
    const next = appendPluginPlaceholderNode({ ...demoSession, nodes: [], edges: [] }, synth);
    const node = next.nodes[0];
    expect(node.kind).toBe("instrument");
    expect(node.id).toBe("instrument-1");
    expect(node.parameters.midiInput).toBe("keyboard");
    expect(node.ports).toEqual([{ name: "out", direction: "output", channels: 2 }]);
    expect(() => insertDraftPluginProcessor(demoSession, "any-edge", synth)).toThrow(/instrument/i);
  });
});

describe("independent paths", () => {
  const node = (
    id: string,
    kind: Session["nodes"][number]["kind"],
    extra: Partial<Session["nodes"][number]> = {},
  ): Session["nodes"][number] => ({
    id,
    kind,
    typeVersion: 1,
    name: id,
    enabled: true,
    bypass: false,
    parameters: {},
    ports: [
      ...(["physicalInput", "testSignal", "audioFile", "soundboard"].includes(kind)
        ? []
        : [{ name: "in", direction: "input" as const, channels: 2 as const }]),
      { name: "out", direction: "output", channels: 2 as const },
    ],
    ...extra,
  });
  const edge = (id: string, sourceNode: string, destinationNode: string): Session["edges"][number] => ({
    id,
    sourceNode,
    sourcePort: "out",
    destinationNode,
    destinationPort: "in",
    matrix: [1, 0, 0, 1],
    enabled: true,
  });
  const twoPaths: Session = {
    ...demoSession,
    nodes: [
      node("mic", "physicalInput"),
      node("voice", "gain"),
      node("cable-a", "physicalOutput"),
      node("cable-b", "physicalInput"),
      node("eq", "parametricEq"),
      node("scarlett", "physicalOutput"),
      node("spare", "gain"),
    ],
    edges: [
      edge("e1", "mic", "voice"),
      edge("e2", "voice", "cable-a"),
      edge("e3", "cable-b", "eq"),
      edge("e4", "eq", "scarlett"),
    ],
  };

  it("groups connected nodes into paths and leaves unconnected nodes out", () => {
    expect(independentPaths(twoPaths).map((path) => path.map((item) => item.id))).toEqual([
      ["mic", "voice", "cable-a"],
      ["cable-b", "eq", "scarlett"],
    ]);
    expect(needsNativePaths(twoPaths)).toBe(true);
  });

  it("uses the multi-path worker for one path with two outputs but not for a plain chain", () => {
    const single: Session = { ...twoPaths, nodes: twoPaths.nodes.slice(0, 3), edges: twoPaths.edges.slice(0, 2) };
    expect(needsNativePaths(single)).toBe(false);
    const monitored: Session = {
      ...single,
      nodes: [...single.nodes, node("monitor", "physicalOutput")],
      edges: [...single.edges, edge("e5", "voice", "monitor")],
    };
    expect(needsNativePaths(monitored)).toBe(true);
  });

  it("plays an Audio File or Soundboard that shares a Mixer on the multi-path worker", () => {
    const route = (source: Session["nodes"][number]["kind"], other: Session["nodes"][number]["kind"]): Session => ({
      ...twoPaths,
      nodes: [node("a", source), node("b", other), node("mix", "mixer"), node("out", "physicalOutput")],
      edges: [edge("e1", "a", "mix"), edge("e2", "b", "mix"), edge("e3", "mix", "out")],
    });
    for (const source of ["audioFile", "soundboard"] as const) {
      for (const other of ["physicalInput", "testSignal", "audioFile", "soundboard"] as const) {
        expect(needsNativePaths(route(source, other)), source + " + " + other).toBe(true);
      }
    }
    // The single-endpoint chain still handles a microphone with a Test Signal.
    expect(needsNativePaths(route("physicalInput", "testSignal"))).toBe(false);
  });

  it("uses the multi-path worker when a connection changes the channel width", () => {
    const withPorts = (id: string, kind: Session["nodes"][number]["kind"], input?: 1 | 2, output?: 1 | 2) => ({
      ...node(id, kind),
      ports: [
        ...(input ? [{ name: "in", direction: "input" as const, channels: input }] : []),
        ...(output ? [{ name: "out", direction: "output" as const, channels: output }] : []),
      ],
    });
    const route = (mic: 1 | 2, plugin: 1 | 2, out: 1 | 2): Session => ({
      ...demoSession,
      nodes: [
        withPorts("mic", "physicalInput", undefined, mic),
        withPorts("fx", "plugin", plugin, plugin),
        withPorts("headphones", "physicalOutput", out),
      ],
      edges: [edge("e1", "mic", "fx"), edge("e2", "fx", "headphones")],
    });
    // The owner's UADx route: mono microphone, mono plugin, stereo headphones.
    expect(needsNativePaths(route(1, 1, 2))).toBe(true);
    // Default stereo devices around a mono plugin block.
    expect(needsNativePaths(route(2, 1, 2))).toBe(true);
    expect(needsNativePaths(route(2, 2, 2))).toBe(false);
    expect(needsNativePaths(route(1, 1, 1))).toBe(false);
  });

  it("reuses a fed Mixer when routing its source branch to an already occupied output", () => {
    const session: Session = {
      ...demoSession,
      nodes: [
        node("siege", "physicalInput"),
        node("eq", "parametricEq"),
        node("mixer", "mixer"),
        node("output", "physicalOutput"),
      ],
      edges: [edge("siege-eq", "siege", "eq"), edge("eq-output", "eq", "output"), edge("eq-mixer", "eq", "mixer")],
    };
    const rerouted = routeFedMixerToOccupiedOutput(session, "eq-output", "mixer", "out");
    expect(rerouted?.edges.map(({ sourceNode, destinationNode }) => [sourceNode, destinationNode])).toEqual([
      ["siege", "eq"],
      ["eq", "mixer"],
      ["mixer", "output"],
    ]);
    expect(rerouted?.nodes).toHaveLength(session.nodes.length);
  });

  it("does not reuse a Mixer fed by a different output port of the occupied source", () => {
    const session: Session = {
      ...demoSession,
      nodes: [
        node("siege", "physicalInput"),
        node("eq", "parametricEq"),
        node("mixer", "mixer"),
        node("output", "physicalOutput"),
      ].map((item) =>
        item.id === "eq"
          ? { ...item, ports: [...item.ports, { name: "out-2", direction: "output" as const, channels: 2 as const }] }
          : item,
      ),
      edges: [
        edge("siege-eq", "siege", "eq"),
        edge("eq-output", "eq", "output"),
        { ...edge("eq-mixer", "eq", "mixer"), sourcePort: "out-2" },
      ],
    };
    expect(routeFedMixerToOccupiedOutput(session, "eq-output", "mixer", "out")).toBeNull();
  });

  it("recognizes generated-only routes that need no input device", () => {
    const tone: Session = {
      ...twoPaths,
      nodes: [node("tone", "testSignal"), node("voice", "gain"), node("cable-a", "physicalOutput")],
      edges: [edge("e1", "tone", "voice"), edge("e2", "voice", "cable-a")],
    };
    expect(generatedOnlyRoute(tone)).toBe(true);
    const file: Session = { ...tone, nodes: [node("tone", "audioFile"), ...tone.nodes.slice(1)] };
    expect(generatedOnlyRoute(file)).toBe(true);
    const withMic: Session = {
      ...tone,
      nodes: [...tone.nodes, node("mic", "physicalInput"), node("mix", "mixer")],
      edges: [
        edge("e1", "tone", "mix"),
        edge("e3", "mic", "mix"),
        edge("e4", "mix", "voice"),
        edge("e2", "voice", "cable-a"),
      ],
    };
    expect(generatedOnlyRoute(withMic)).toBe(false);
    const noOutput: Session = { ...tone, nodes: tone.nodes.slice(0, 2), edges: tone.edges.slice(0, 1) };
    expect(generatedOnlyRoute(noOutput)).toBe(false);
  });

  it("uses the multi-path worker for a route with a connected Recorder branch", () => {
    const single: Session = { ...twoPaths, nodes: twoPaths.nodes.slice(0, 3), edges: twoPaths.edges.slice(0, 2) };
    const recorded: Session = {
      ...single,
      nodes: [...single.nodes, node("take", "recorder")],
      edges: [...single.edges, edge("e6", "voice", "take")],
    };
    expect(needsNativePaths(recorded)).toBe(true);
    const unconnected: Session = { ...single, nodes: [...single.nodes, node("take", "recorder")] };
    expect(needsNativePaths(unconnected)).toBe(false);
  });

  it("uses the multi-path worker for a route through an Output Switch", () => {
    const single: Session = { ...twoPaths, nodes: twoPaths.nodes.slice(0, 3), edges: twoPaths.edges.slice(0, 2) };
    expect(needsNativePaths(single)).toBe(false);
    const switched: Session = {
      ...single,
      nodes: [...single.nodes, node("switch", "outputSwitch")],
      edges: [...single.edges, edge("e7", "voice", "switch")],
    };
    expect(needsNativePaths(switched)).toBe(true);
  });

  it("lists device nodes that still need a saved endpoint", () => {
    const bound: Session = {
      ...twoPaths,
      nodes: twoPaths.nodes.map((item) =>
        item.id === "scarlett"
          ? item
          : {
              ...item,
              parameters: item.kind.startsWith("physical") ? { endpointId: `${item.id}-endpoint` } : item.parameters,
            },
      ),
    };
    expect(unboundDeviceNodes(bound).map((item) => item.id)).toEqual(["scarlett"]);
  });
});
