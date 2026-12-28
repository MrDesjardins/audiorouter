import { describe, expect, it } from "vitest";
import type { Node, NodeKind, Session } from "@audiorouter/contracts";
import matrix from "./configurationMatrix.fixture.json";
import expected from "./workerChoice.fixture.json";
import { harnessWorker } from "./routeHarnessWorker";

// The harness answers `nativePaths.prepare` with the worker this function
// picks. The backend writes `workerChoice.fixture.json` from its own rule, so
// a change to the rule fails here until the harness copy follows.
const sessions = matrix.cases as unknown as { name: string; session: Session }[];

describe("the route harness picks the backend's worker", () => {
  it("covers every configuration-matrix session", () => {
    expect(expected.cases.map((item) => item.name)).toEqual(sessions.map((item) => item.name));
  });

  for (const [index, { name, session }] of sessions.entries()) {
    it(`${name}: ${expected.cases[index]?.worker}`, () => {
      expect(harnessWorker(session)).toBe(expected.cases[index]?.worker);
    });
  }
});

const node = (id: string, kind: NodeKind, extra: Partial<Node> = {}): Node => ({
  id,
  kind,
  typeVersion: 1,
  name: id,
  enabled: true,
  bypass: false,
  parameters: {},
  ports: [],
  ...extra,
});

const edge = (from: string, to: string, sourcePort = "out", destinationPort = "in") => ({
  id: `${from}->${to}`,
  sourceNode: from,
  sourcePort,
  destinationNode: to,
  destinationPort,
  matrix: [1, 0, 0, 1],
  enabled: true,
});

describe("a bypassed Cable input", () => {
  it("lets the multi-path worker play it beside other sources", () => {
    const session: Session = {
      id: "bypassed-cable",
      name: "bypassed-cable",
      schemaVersion: 1,
      revision: 1,
      nodes: [
        node("cable", "virtualRenderSource", {
          bypass: true,
          parameters: { busId: "cable-a" },
          ports: [{ name: "out", direction: "output", channels: 2 }],
        }),
        node("mic", "physicalInput", { ports: [{ name: "out", direction: "output", channels: 2 }] }),
        node("mix", "mixer", {
          ports: [
            { name: "in", direction: "input", channels: 2 },
            { name: "out", direction: "output", channels: 2 },
          ],
        }),
        node("out", "physicalOutput", { ports: [{ name: "in", direction: "input", channels: 2 }] }),
      ],
      edges: [edge("cable", "mix"), edge("mic", "mix"), edge("mix", "out")],
    };
    expect(harnessWorker(session)).toBe("paths");
  });

  it("keeps a pure cable route on the cable worker", () => {
    const session: Session = {
      id: "bypassed-cable",
      name: "bypassed-cable",
      schemaVersion: 1,
      revision: 1,
      nodes: [
        node("cable", "virtualRenderSource", {
          bypass: true,
          parameters: { busId: "cable-a" },
          ports: [{ name: "out", direction: "output", channels: 2 }],
        }),
        node("sink", "virtualCaptureSink", {
          parameters: { busId: "cable-b" },
          ports: [{ name: "in", direction: "input", channels: 2 }],
        }),
      ],
      edges: [edge("cable", "sink")],
    };
    expect(harnessWorker(session)).toBe("cable");
  });

  it("plays alone before an output on the multi-path worker", () => {
    const session: Session = {
      id: "bypassed-cable",
      name: "bypassed-cable",
      schemaVersion: 1,
      revision: 1,
      nodes: [
        node("cable", "virtualRenderSource", {
          bypass: true,
          parameters: { busId: "cable-a" },
          ports: [{ name: "out", direction: "output", channels: 2 }],
        }),
        node("out", "physicalOutput", { ports: [{ name: "in", direction: "input", channels: 2 }] }),
      ],
      edges: [edge("cable", "out")],
    };
    expect(harnessWorker(session)).toBe("paths");
  });
});
