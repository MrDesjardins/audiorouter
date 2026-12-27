/** @vitest-environment jsdom */
import { afterEach, describe, expect, it } from "vitest";
import { AudioRouterRpcError, REFUSAL_CODES } from "@audiorouter/contracts";
import type { Edge, Node, RefusalCode, RefusalReason } from "@audiorouter/contracts";
import { formatUiError } from "./backend";
import { applyLanguage, i18n } from "./i18n";
import {
  REFUSAL_TEXT,
  describeRefusal,
  isRefusalCode,
  issueApplies,
  nodeIssueKey,
  refusalMarks,
  refusalReasons,
  refusalSummary,
} from "./refusalReasons";
import { findingText } from "./SetupCheck";

const LANGUAGES = ["en", "fr", "zh-Hans"] as const;

const NAMES: Record<string, string> = {
  fx: "Voice fx",
  mix: "Main mix",
  mic: "Desk mic",
  plug: "Amp",
  out: "Speakers",
};

/** One reason per code, as the backend sends it. */
const SAMPLES: Record<RefusalCode, RefusalReason> = {
  nothingConnected: reason("nothingConnected", [], {}),
  noOutput: reason("noOutput", ["fx"], {}),
  unfinishedPath: reason("unfinishedPath", ["fx"], {}),
  skippedPath: reason("skippedPath", ["fx"], { severity: "note" }),
  tooManyInputs: reason("tooManyInputs", [], { limit: 8, actual: 9 }),
  tooManyOutputs: reason("tooManyOutputs", [], { limit: 8, actual: 10 }),
  tooManyMixerInputs: reason("tooManyMixerInputs", ["mix"], { limit: 8, actual: 9 }),
  tooManyTools: reason("tooManyTools", ["mix"], { limit: 16, actual: 17 }),
  tooManyChannels: reason("tooManyChannels", ["mic"], { limit: 2, actual: 6 }),
  cannotLineUp: reason("cannotLineUp", ["mix"], {}),
  dryBesidePlugin: reason("dryBesidePlugin", ["mix", "plug"], {}),
  latencyTooLong: reason("latencyTooLong", ["mix"], { limit: 250, actual: 300 }),
  pluginNotChosen: reason("pluginNotChosen", ["plug"], {}),
  pluginNotReady: reason("pluginNotReady", ["plug"], {}),
  inputOff: reason("inputOff", ["mic"], {}),
  deviceNotChosen: reason("deviceNotChosen", ["mic"], {}),
  unusableSource: reason("unusableSource", ["mic"], {}),
  feedbackLoop: reason("feedbackLoop", ["mic", "out"], {}),
  unsupportedRoute: reason("unsupportedRoute", [], {}),
  applicationNotRunning: reason("applicationNotRunning", ["mic"], {}),
  applicationSeveralCopies: reason("applicationSeveralCopies", ["mic"], {}),
  deviceNotConnected: reason("deviceNotConnected", ["mic"], {}),
  cableCount: reason("cableCount", ["mic", "out"], {}),
  cableTool: reason("cableTool", ["fx"], {}),
  cableNotChosen: reason("cableNotChosen", ["mic"], {}),
  cableFeedsItself: reason("cableFeedsItself", ["mic", "out"], {}),
  cableStereoOnly: reason("cableStereoOnly", ["fx"], {}),
  cableDirectLink: reason("cableDirectLink", ["mic", "out"], {}),
};

function reason(
  code: string,
  nodeIds: string[],
  extra: Partial<Pick<RefusalReason, "limit" | "actual" | "severity">>,
): RefusalReason {
  return {
    code,
    severity: extra.severity ?? "refusal",
    nodeIds,
    nodeNames: nodeIds.map((id) => NAMES[id] ?? id),
    limit: extra.limit,
    actual: extra.actual,
    message: `English sentence for ${code}`,
    fix: `English fix for ${code}`,
  };
}

function refusedError(reasons: RefusalReason[]): AudioRouterRpcError {
  return new AudioRouterRpcError({
    code: -32602,
    message: "backend sentence",
    data: {
      code: "invalidRequest",
      fieldPath: null,
      resourceIds: [],
      retryable: false,
      remediation: "backend fix",
      reasons,
    },
  });
}

afterEach(async () => {
  await applyLanguage("en");
});

describe("refusal reasons in the window", () => {
  it("has a sample for every code the contract lists", () => {
    expect(Object.keys(SAMPLES).sort()).toEqual([...REFUSAL_CODES].sort());
    expect(Object.keys(REFUSAL_TEXT).sort()).toEqual([...REFUSAL_CODES].sort());
  });

  it("has a sentence and a fix for every code in every language, with no leftover placeholders", () => {
    for (const language of LANGUAGES) {
      for (const code of REFUSAL_CODES) {
        for (const part of ["message", "fix"] as const) {
          const key = REFUSAL_TEXT[code][part];
          // A sentence that depends on how many cards it names has one form per count.
          const forms = [key, `${key}_one`, `${key}_other`].filter(
            (candidate) => typeof i18n.getResource(language, "translation", candidate) === "string",
          );
          expect(forms.length, `${language}/${key}`).toBeGreaterThan(0);
        }
      }
    }
  });

  it("writes every code in each language with the card names and numbers, never the code", async () => {
    for (const language of LANGUAGES) {
      await applyLanguage(language);
      for (const code of REFUSAL_CODES) {
        const sample = SAMPLES[code];
        const { message, fix } = describeRefusal(sample);
        const all = `${message} ${fix}`;
        expect(message, `${language}/${code}`).not.toBe("");
        expect(fix, `${language}/${code}`).not.toBe("");
        expect(all, `${language}/${code}`).not.toMatch(/\{\{|\}\}/);
        expect(all, `${language}/${code}`).not.toContain(code);
        expect(all, `${language}/${code}`).not.toContain("English sentence");
        // These two describe the whole route; the cards are marked, not quoted.
        const quoted = code !== "cableCount" && code !== "cableDirectLink";
        for (const name of quoted ? (sample.nodeNames ?? []) : [])
          expect(message, `${language}/${code}`).toContain(name);
        if (sample.actual !== undefined) expect(message, `${language}/${code}`).toContain(String(sample.actual));
        // "mono and stereo" says what the limit of 2 channels means.
        if (sample.limit !== undefined && code !== "tooManyChannels")
          expect(message, `${language}/${code}`).toContain(String(sample.limit));
      }
    }
  });

  it("uses plural verbs when a sentence names several cards", async () => {
    const several = (code: string, ids: string[]) => ({
      ...reason(code, ids, {}),
      nodeNames: ids.map((id) => NAMES[id] ?? id),
    });
    await applyLanguage("en");
    const one = describeRefusal(several("skippedPath", ["fx"]));
    expect(one.message).toContain("leads nowhere, so it was left out");
    expect(one.fix).toContain("delete it");
    const many = describeRefusal(several("skippedPath", ["fx", "mix"]));
    expect(many.message).toContain("lead nowhere, so they were left out");
    expect(many.fix).toContain("delete them");
    expect(describeRefusal(several("noOutput", ["fx", "mix"])).message).toContain("have nowhere to play");
    expect(describeRefusal(several("unfinishedPath", ["fx", "mix"])).message).toContain("lead nowhere");
    await applyLanguage("fr");
    expect(describeRefusal(several("noOutput", ["fx"])).message).toContain("n’a nulle part");
    expect(describeRefusal(several("noOutput", ["fx", "mix"])).message).toContain("n’ont nulle part");
    expect(describeRefusal(several("skippedPath", ["fx", "mix"])).fix).toContain("supprimez-les");
  });

  it("names the Mixer and the plugin for a dry copy beside a plugin", async () => {
    await applyLanguage("en");
    const { message, fix } = describeRefusal(SAMPLES.dryBesidePlugin);
    expect(message).toContain("\u201cMain mix\u201d");
    expect(message).toContain("through \u201cAmp\u201d and without it");
    expect(fix).toContain("only one of those routes");
    const two = {
      ...SAMPLES.dryBesidePlugin,
      nodeIds: ["mix", "plug", "fx"],
      nodeNames: ["Main mix", "Amp", "Voice fx"],
    };
    expect(describeRefusal(two).message).toContain("and without them");
  });

  it("does not leave French or Chinese on the English sentence", async () => {
    await applyLanguage("en");
    const english = REFUSAL_CODES.map((code) => describeRefusal(SAMPLES[code]).message);
    for (const language of ["fr", "zh-Hans"] as const) {
      await applyLanguage(language);
      REFUSAL_CODES.forEach((code, index) => {
        expect(describeRefusal(SAMPLES[code]).message, `${language}/${code}`).not.toBe(english[index]);
      });
    }
  });

  it("says how many to remove for a limit", () => {
    expect(describeRefusal(SAMPLES.tooManyMixerInputs).fix).toContain("at least 1 ");
    expect(describeRefusal(SAMPLES.tooManyMixerInputs).message).toBe(
      "\u201cMain mix\u201d has 9 inputs, and a Mixer takes up to 8.",
    );
    expect(describeRefusal(SAMPLES.latencyTooLong).message).toContain("300 ms");
  });

  it("shows the backend's English sentence for a code this version does not know", () => {
    const unknown = reason("somethingNew", ["fx"], {});
    expect(isRefusalCode("somethingNew")).toBe(false);
    expect(describeRefusal(unknown)).toEqual({
      message: "English sentence for somethingNew",
      fix: "English fix for somethingNew",
    });
    const text = formatUiError(refusedError([unknown]), "Start failed");
    expect(text).toContain("English sentence for somethingNew");
  });

  it("writes a refused Play as the first problem, its fix and how many more", async () => {
    const one = formatUiError(refusedError([SAMPLES.noOutput]), "Start failed");
    expect(one).toBe(
      "\u201cVoice fx\u201d has nowhere to play: this session has no output or recorder. Add an Output or a Recorder and connect it after the card, then press Play.",
    );
    const two = formatUiError(refusedError([SAMPLES.noOutput, SAMPLES.inputOff]), "Start failed");
    expect(two).toContain("(1 more problem also stops it from playing.)");
    const three = formatUiError(
      refusedError([SAMPLES.noOutput, SAMPLES.inputOff, SAMPLES.pluginNotChosen]),
      "Start failed",
    );
    expect(three).toContain("(2 more problems also stop it from playing.)");
    await applyLanguage("fr");
    expect(formatUiError(refusedError([SAMPLES.noOutput]), "Start failed")).toContain("n’a nulle part où jouer");
  });

  it("does not report a note as a refusal", () => {
    expect(refusalSummary([SAMPLES.skippedPath])).toBeNull();
    expect(formatUiError(refusedError([SAMPLES.skippedPath]), "Start failed")).not.toContain("left out");
  });

  it("reads reasons only from a refused call", () => {
    expect(refusalReasons(new Error("plain"))).toEqual([]);
    expect(refusalReasons(refusedError([SAMPLES.noOutput]))).toHaveLength(1);
    const malformed = new AudioRouterRpcError({
      code: -32602,
      message: "x",
      data: {
        code: "invalidRequest",
        fieldPath: null,
        resourceIds: [],
        retryable: false,
        remediation: "",
        reasons: [{ code: 1 }, null, "text"] as unknown as RefusalReason[],
      },
    });
    expect(refusalReasons(malformed)).toEqual([]);
  });

  it("keeps Setup check's own sentence for device checks and writes the reasons Play gives", async () => {
    const finding = {
      ...SAMPLES.noOutput,
      severity: "problem" as const,
      sessionId: "s",
      sessionName: "S",
    };
    expect(findingText({ ...finding, code: "noOutput" }).message).toContain("\u201cVoice fx\u201d");
    const device = { ...finding, code: "cableRate" as const, message: "Cable at 44.1 kHz", fix: "Set 48 kHz" };
    expect(findingText(device)).toEqual({ message: "Cable at 44.1 kHz", fix: "Set 48 kHz" });
    const loop = { ...finding, code: "feedbackLoop" as const, message: "Loop through CABLE", fix: "Use another" };
    expect(findingText(loop).message).toBe("Loop through CABLE");
    await applyLanguage("zh-Hans");
    expect(findingText({ ...finding, code: "noOutput" }).message).toContain("无处可播放");
  });
});

describe("marking the cards a refusal names", () => {
  const node = (id: string, extra: Partial<Node> = {}): Node =>
    ({
      id,
      kind: "gain",
      name: NAMES[id] ?? id,
      enabled: true,
      bypass: false,
      parameters: {},
      ports: [],
      ...extra,
    }) as Node;
  const edge = (id: string, from: string, to: string): Edge => ({
    id,
    sourceNode: from,
    sourcePort: "out",
    destinationNode: to,
    destinationPort: "in",
    matrix: [1, 0, 0, 1],
    enabled: true,
  });

  it("marks each named card with its own sentence and opens the first", () => {
    const session = { nodes: [node("fx"), node("mix"), node("mic")], edges: [edge("e1", "mic", "fx")] };
    const marks = refusalMarks(refusedError([SAMPLES.unfinishedPath, SAMPLES.tooManyMixerInputs]), session);
    expect(marks?.first).toBe("fx");
    expect(Object.keys(marks?.issues ?? {})).toEqual(["fx", "mix"]);
    expect(marks?.issues.mix.message).toContain("has 9 inputs");
    expect(marks?.issues.fx.parameters).toBe(nodeIssueKey(session.nodes[0], session.edges));
  });

  it("ignores cards that are no longer in the session, and notes", () => {
    const session = { nodes: [node("mic")], edges: [] };
    expect(refusalMarks(refusedError([SAMPLES.unfinishedPath]), session)).toBeNull();
    expect(refusalMarks(refusedError([SAMPLES.skippedPath]), { nodes: [node("fx")], edges: [] })).toBeNull();
    expect(refusalMarks(new Error("other"), session)).toBeNull();
  });

  it("changes the key when a card is connected, switched or edited, and not for other cards", () => {
    const fx = node("fx");
    const base = nodeIssueKey(fx, [edge("e1", "mic", "fx")]);
    expect(nodeIssueKey(fx, [edge("e1", "mic", "fx"), edge("e2", "fx", "out")])).not.toBe(base);
    expect(nodeIssueKey(fx, [{ ...edge("e1", "mic", "fx"), enabled: false }])).not.toBe(base);
    expect(nodeIssueKey({ ...fx, bypass: true }, [edge("e1", "mic", "fx")])).not.toBe(base);
    expect(nodeIssueKey({ ...fx, enabled: false }, [edge("e1", "mic", "fx")])).not.toBe(base);
    expect(nodeIssueKey({ ...fx, parameters: { gainDb: 3 } }, [edge("e1", "mic", "fx")])).not.toBe(base);
    expect(nodeIssueKey(fx, [edge("e1", "mic", "fx"), edge("e9", "a", "b")])).toBe(base);
  });
  it("clears a mark about the whole route when the problem is fixed on another card", () => {
    const mix = node("mix");
    const route = { nodes: [mix, node("mic"), node("fx")], edges: [edge("e1", "mic", "mix")] };
    const marks = refusalMarks(refusedError([SAMPLES.tooManyMixerInputs, SAMPLES.feedbackLoop]), route);
    const issue = marks?.issues.mix;
    expect(issue?.scope).toBe("route");
    expect(issue && issueApplies(issue, mix, route)).toBe(true);
    // Another input is deleted: the Mixer card itself did not change.
    const fixed = { nodes: [mix, node("fx")], edges: [] };
    expect(nodeIssueKey(mix, fixed.edges)).not.toBe(nodeIssueKey(mix, route.edges));
    const loop = refusalMarks(refusedError([SAMPLES.feedbackLoop]), route)?.issues.mic;
    const cut = { nodes: route.nodes, edges: [] };
    expect(loop && issueApplies(loop, route.nodes[1], route)).toBe(true);
    expect(loop && issueApplies(loop, route.nodes[1], cut)).toBe(false);
    // A card-only reason stays until that card changes.
    const own = refusalMarks(refusedError([SAMPLES.deviceNotChosen]), route)?.issues.mic;
    expect(own?.scope).toBeUndefined();
    expect(
      own &&
        issueApplies(own, route.nodes[1], { nodes: route.nodes, edges: [...route.edges, edge("e9", "fx", "mix")] }),
    ).toBe(true);
  });
});
