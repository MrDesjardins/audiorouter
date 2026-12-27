import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import type { Session } from "@audiorouter/contracts";
import fixture from "./configurationMatrix.fixture.json";
import { playPlan } from "./playPlan";

// The engine's configuration matrix: named sessions with what both compilers
// say. The backend picks the worker (`worker_choice.rs`, tested there against
// this same file); the desktop must send every one of them to the backend and
// refuse none itself, so desktop, REST and MCP cannot give different answers.
const cases = fixture.cases as unknown as { name: string; session: Session }[];

describe("Play sends every configuration-matrix session to the backend", () => {
  it("has the matrix sessions", () => {
    expect(cases.length).toBeGreaterThanOrEqual(57);
  });

  for (const { name, session } of cases) {
    it(`${name}: the saved route is sent as it is, and an unsaved edit as a preview candidate`, () => {
      expect(playPlan(session, session)).toEqual({});
      const edited: Session = { ...session, name: `${session.name} (edited)` };
      expect(playPlan(edited, session).candidate).toBe(edited);
    });
  }

  it("keeps no worker choice in the Play handler", () => {
    const app = readFileSync(new URL("./App.tsx", import.meta.url), "utf8");
    const start = app.indexOf("const startSession = async");
    const body = app.slice(start, app.indexOf("const [timeShiftStatuses", start));
    for (const forbidden of [
      "prepareNativeEndpoint",
      "prepareNativeApplication",
      "prepareNativeMultiInputs",
      "prepareNativeOutputs",
      "rebindNativeEndpoint",
      "needsNativePaths",
    ]) {
      expect(body, forbidden).not.toContain(forbidden);
    }
    expect(body).toContain("prepareNativePaths");
  });
});

describe("Endpoint Loopback (F14)", () => {
  it("is not offered for new cards, because Play cannot yet open it", () => {
    for (const file of ["./NativeDevicePanels.tsx", "./DeviceTroubleshooting.tsx", "./App.tsx"]) {
      const source = readFileSync(new URL(file, import.meta.url), "utf8");
      expect(source, file).not.toContain("neAddLoopback");
      expect(source, file).not.toContain("appendEndpointLoopbackNode");
    }
  });
});
