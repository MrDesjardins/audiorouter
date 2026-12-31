import { describe, expect, it } from "vitest";

/** Words that must stay apart, and numbers that must not change value, in every shipped catalog. */
const files = import.meta.glob("./locales/*.json", { eager: true, import: "default" }) as Record<
  string,
  { messages: Record<string, unknown> }
>;

function flatten(value: unknown, prefix: string, out: Map<string, string>): Map<string, string> {
  if (typeof value === "string") out.set(prefix, value);
  else
    for (const [key, child] of Object.entries(value as Record<string, unknown>))
      flatten(child, prefix ? `${prefix}.${key}` : key, out);
  return out;
}

const catalogs = Object.entries(files).map(
  ([path, file]) => [path.replace(/^.*\/|\.json$/g, ""), flatten(file.messages, "", new Map())] as const,
);

const distinct: [string, string][] = [
  // A muted microphone must not read like a quiet one.
  ["g4Canvas.signalMuted", "g4Canvas.signalSilent"],
  ["g4Canvas.muted", "g5.tvSilent"],
  ["g4Canvas.hdrMuted", "g4Canvas.signalSilent"],
  ["g4Panel.nodeStateMuted", "g4Canvas.signalSilent"],
  ["g3Plug.unload", "g4Panel.remove"],
  ["topbar.save", "workflowUi.record"],
  ["g4Panel.alignCenter", "g4Panel.alignMiddle"],
  ["recordingUi.arm", "g3Cable.install"],
  ["g4Canvas.recStateArmed", "g3Cable.stInstalled"],
];

/** French uses "Enregistrer" for both Save and Record; the two buttons sit in different places. */
const shared = new Set(["fr:topbar.save"]);

/** Messages that tell the reader to press Save. */
const asksToSave = ["historyUi.pastSave", "g1.appToolRemoved", "g4Panel.meterAdded"];

describe.each(catalogs)("%s catalog", (tag, messages) => {
  const text = (key: string) => {
    const value = messages.get(key);
    expect(value, key).toBeTypeOf("string");
    return value!.toLocaleLowerCase(tag);
  };

  it("keeps easily confused labels apart", () => {
    for (const [first, second] of distinct) {
      if (shared.has(`${tag}:${first}`)) continue;
      expect(text(first), `${first} and ${second}`).not.toBe(text(second));
    }
  });

  it("keeps saving apart from recording", () => {
    if (shared.has(`${tag}:topbar.save`)) return;
    const bare = (key: string) => text(key).replace(/…$/, "");
    expect(bare("g4Canvas.saving")).not.toBe(bare("g4Canvas.recStateRecording"));
  });

  it("does not send a reader who wants to save to the Record button", () => {
    if (shared.has(`${tag}:topbar.save`)) return;
    for (const key of asksToSave) expect(text(key), key).not.toContain(text("workflowUi.record"));
  });

  it("writes no English thousands comma where the comma is the decimal mark", () => {
    if (!["fr", "pl", "ru", "tr"].includes(tag)) return;
    const found = [...messages].filter(([, value]) => /(?<![\d.,])[1-9]\d{0,2}(?:,\d{3})+(?!\d)/.test(value));
    expect(found).toEqual([]);
  });
});

it("reads every shipped catalog", () => {
  expect(catalogs.map(([tag]) => tag).sort()).toEqual(["en", "fr", "pl", "ru", "tr", "zh-Hans"]);
});
