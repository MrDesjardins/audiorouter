// Why AudioRouter cannot play a session (configuration review, WP5).
//
// The backend sends each reason as a stable code with the cards' names and
// the numbers (`error.data.reasons` when Play refuses, and the `code` of a
// Setup check finding). This file turns a code into a sentence in the
// language of the window and says which cards to mark. A code this version
// does not know shows the backend's English sentence, never the raw code.
import { AudioRouterRpcError, REFUSAL_CODES } from "@audiorouter/contracts";
import type { Edge, Node, RefusalCode, RefusalReason, Session } from "@audiorouter/contracts";
import { formatList } from "./i18n/format";
import type { MessageKey } from "./i18n/generated/messageKeys";
import { tm } from "./actionText";

/**
 * The sentence and the fix of every code. A record over `RefusalCode`, so a
 * code added to the contract without a text fails the type check, and the
 * catalog check fails when a language lacks the key.
 */
export const REFUSAL_TEXT: Record<RefusalCode, { message: MessageKey; fix: MessageKey }> = {
  nothingConnected: { message: "refusals.nothingConnected.message", fix: "refusals.nothingConnected.fix" },
  noOutput: { message: "refusals.noOutput.message", fix: "refusals.noOutput.fix" },
  unfinishedPath: { message: "refusals.unfinishedPath.message", fix: "refusals.unfinishedPath.fix" },
  skippedPath: { message: "refusals.skippedPath.message", fix: "refusals.skippedPath.fix" },
  tooManyInputs: { message: "refusals.tooManyInputs.message", fix: "refusals.tooManyInputs.fix" },
  tooManyOutputs: { message: "refusals.tooManyOutputs.message", fix: "refusals.tooManyOutputs.fix" },
  tooManyMixerInputs: { message: "refusals.tooManyMixerInputs.message", fix: "refusals.tooManyMixerInputs.fix" },
  tooManyTools: { message: "refusals.tooManyTools.message", fix: "refusals.tooManyTools.fix" },
  tooManyChannels: { message: "refusals.tooManyChannels.message", fix: "refusals.tooManyChannels.fix" },
  cannotLineUp: { message: "refusals.cannotLineUp.message", fix: "refusals.cannotLineUp.fix" },
  dryBesidePlugin: { message: "refusals.dryBesidePlugin.message", fix: "refusals.dryBesidePlugin.fix" },
  latencyTooLong: { message: "refusals.latencyTooLong.message", fix: "refusals.latencyTooLong.fix" },
  pluginNotChosen: { message: "refusals.pluginNotChosen.message", fix: "refusals.pluginNotChosen.fix" },
  pluginNotReady: { message: "refusals.pluginNotReady.message", fix: "refusals.pluginNotReady.fix" },
  inputOff: { message: "refusals.inputOff.message", fix: "refusals.inputOff.fix" },
  deviceNotChosen: { message: "refusals.deviceNotChosen.message", fix: "refusals.deviceNotChosen.fix" },
  unusableSource: { message: "refusals.unusableSource.message", fix: "refusals.unusableSource.fix" },
  feedbackLoop: { message: "refusals.feedbackLoop.message", fix: "refusals.feedbackLoop.fix" },
  unsupportedRoute: { message: "refusals.unsupportedRoute.message", fix: "refusals.unsupportedRoute.fix" },
  applicationNotRunning: {
    message: "refusals.applicationNotRunning.message",
    fix: "refusals.applicationNotRunning.fix",
  },
  applicationSeveralCopies: {
    message: "refusals.applicationSeveralCopies.message",
    fix: "refusals.applicationSeveralCopies.fix",
  },
  deviceNotConnected: { message: "refusals.deviceNotConnected.message", fix: "refusals.deviceNotConnected.fix" },
  cableCount: { message: "refusals.cableCount.message", fix: "refusals.cableCount.fix" },
  cableTool: { message: "refusals.cableTool.message", fix: "refusals.cableTool.fix" },
  cableNotChosen: { message: "refusals.cableNotChosen.message", fix: "refusals.cableNotChosen.fix" },
  cableFeedsItself: { message: "refusals.cableFeedsItself.message", fix: "refusals.cableFeedsItself.fix" },
  cableStereoOnly: { message: "refusals.cableStereoOnly.message", fix: "refusals.cableStereoOnly.fix" },
  cableDirectLink: { message: "refusals.cableDirectLink.message", fix: "refusals.cableDirectLink.fix" },
};

/** What a sentence needs from a reason or a Setup check finding. */
export interface RefusalLike {
  code: string;
  nodeIds?: readonly string[];
  nodeNames?: readonly string[];
  limit?: number;
  actual?: number;
  message: string;
  fix: string;
}

export function isRefusalCode(code: string): code is RefusalCode {
  return (REFUSAL_CODES as readonly string[]).includes(code);
}

/** The reasons a refused call carries, empty for any other error. */
export function refusalReasons(error: unknown): RefusalReason[] {
  if (!(error instanceof AudioRouterRpcError)) return [];
  const reasons: unknown = error.data?.reasons;
  if (!Array.isArray(reasons)) return [];
  return reasons.filter(
    (reason): reason is RefusalReason =>
      typeof reason === "object" &&
      reason !== null &&
      typeof (reason as RefusalReason).code === "string" &&
      typeof (reason as RefusalReason).message === "string" &&
      typeof (reason as RefusalReason).fix === "string",
  );
}

/** Whether the reason stops Play. A note tells what was left out. */
export function stopsPlay(reason: RefusalReason): boolean {
  return reason.severity !== "note";
}

/** The names of the cards a reason is about, quoted, in the window's language. */
function quotedNames(reason: RefusalLike, resolveName?: (id: string) => string | undefined): string[] {
  const ids = reason.nodeIds ?? [];
  const names = reason.nodeNames ?? [];
  const count = Math.max(ids.length, names.length);
  const found: string[] = [];
  for (let index = 0; index < count; index += 1) {
    const name = (ids[index] ? resolveName?.(ids[index]) : undefined) ?? names[index];
    if (name) found.push(`\u201c${name}\u201d`);
  }
  return found;
}

/**
 * The sentence and the fix for a reason, in the window's language. `resolveName`
 * gives a card's current name from its ID (a card renamed since Play).
 */
export function describeRefusal(
  reason: RefusalLike,
  resolveName?: (id: string) => string | undefined,
): { message: string; fix: string } {
  if (!isRefusalCode(reason.code)) return { message: reason.message, fix: reason.fix };
  const names = quotedNames(reason, resolveName);
  const limit = reason.limit ?? 0;
  const actual = reason.actual ?? 0;
  const options = {
    // One card, two cards (a loop), or a list.
    name: names[0] ?? "",
    names: formatList(names),
    input: names[0] ?? "",
    output: names[1] ?? "",
    limit,
    actual,
    extra: Math.max(actual - limit, 1),
    // The cards a sentence is about decide its verbs ("leads" or "lead"). A reason that
    // names a Mixer first and then its plugins counts the plugins.
    plugins: formatList(names.slice(1)),
    count: reason.code === "dryBesidePlugin" ? Math.max(names.length - 1, 1) : Math.max(names.length, 1),
  };
  const text = REFUSAL_TEXT[reason.code];
  return { message: tm(text.message, options), fix: tm(text.fix, options) };
}

/** The first problem in one line, with how many more there are. */
export function refusalSummary(
  reasons: readonly RefusalReason[],
  resolveName?: (id: string) => string | undefined,
): string | null {
  const blocking = reasons.filter(stopsPlay);
  const first = blocking[0];
  if (!first) return null;
  const { message, fix } = describeRefusal(first, resolveName);
  const more = blocking.length - 1;
  if (more === 0) return tm("refusals.summary", { message, fix });
  return tm(more === 1 ? "refusals.summaryOneMore" : "refusals.summaryMore", { message, fix, count: more });
}

/** The IDs of the cards to mark, in order, once each. */
export function refusalNodeIds(reasons: readonly RefusalReason[]): string[] {
  const ids: string[] = [];
  for (const reason of reasons) for (const id of reason.nodeIds) if (!ids.includes(id)) ids.push(id);
  return ids;
}

/**
 * What a card looked like when Play refused it: its settings, its switches
 * and its connections. A mark stays until this changes, so connecting an
 * unfinished card or switching an input on clears it, and nothing else does.
 */
export function nodeIssueKey(node: Node, edges: readonly Edge[]): string {
  const wires = edges
    .filter((edge) => edge.sourceNode === node.id || edge.destinationNode === node.id)
    .map((edge) => [
      edge.id,
      edge.sourceNode,
      edge.sourcePort,
      edge.destinationNode,
      edge.destinationPort,
      edge.enabled,
    ]);
  return JSON.stringify([node.parameters, node.enabled, node.bypass, wires]);
}

/**
 * Reasons that depend on the whole route, not on the card they mark: deleting
 * an input elsewhere fixes "too many inputs" and cutting the return wire fixes
 * a loop without touching the marked card. Their marks stay until anything in
 * the route changes. Every other reason is about the card itself and stays
 * until the card is changed.
 */
const ROUTE_WIDE_CODES: ReadonlySet<string> = new Set<RefusalCode>([
  "tooManyInputs",
  "tooManyOutputs",
  "tooManyMixerInputs",
  "tooManyTools",
  "cannotLineUp",
  "latencyTooLong",
  "feedbackLoop",
  "unsupportedRoute",
  "cableCount",
  "cableFeedsItself",
  "cableStereoOnly",
  "cableDirectLink",
]);

/** A mark on a card: its sentence and what the card or route looked like. */
export interface NodeIssue {
  message: string;
  /** The card's key, or the whole route's when `scope` is `route`. */
  parameters: string;
  scope?: "route";
}

/** Everything in a route that decides whether it plays: all cards and wires. */
export function routeIssueKey(session: Pick<Session, "nodes" | "edges">): string {
  return JSON.stringify([
    session.nodes.map((node) => [node.id, node.kind, node.parameters, node.enabled, node.bypass]),
    session.edges.map((edge) => [
      edge.id,
      edge.sourceNode,
      edge.sourcePort,
      edge.destinationNode,
      edge.destinationPort,
      edge.enabled,
    ]),
  ]);
}

/** Whether a mark still describes `node` in `session`: nothing it depends on changed. */
export function issueApplies(issue: NodeIssue, node: Node, session: Pick<Session, "nodes" | "edges">): boolean {
  return issue.parameters === (issue.scope === "route" ? routeIssueKey(session) : nodeIssueKey(node, session.edges));
}

/**
 * The cards to mark after a refused Play, each with the sentence of the first
 * reason that names it, and the card to open. `null` when the error carries
 * no reason that names a card of this session.
 */
export function refusalMarks(
  error: unknown,
  session: Pick<Session, "nodes" | "edges">,
): { issues: Record<string, NodeIssue>; first: string } | null {
  const resolveName = (id: string) => session.nodes.find((node) => node.id === id)?.name;
  const issues: Record<string, NodeIssue> = {};
  let first: string | null = null;
  for (const reason of refusalReasons(error).filter(stopsPlay)) {
    for (const id of reason.nodeIds) {
      const node = session.nodes.find((candidate) => candidate.id === id);
      if (!node || Object.hasOwn(issues, id)) continue;
      const wide = ROUTE_WIDE_CODES.has(reason.code);
      issues[id] = {
        message: describeRefusal(reason, resolveName).message,
        parameters: wide ? routeIssueKey(session) : nodeIssueKey(node, session.edges),
        ...(wide ? { scope: "route" as const } : {}),
      };
      first ??= id;
    }
  }
  return first ? { issues, first } : null;
}
