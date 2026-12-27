import { describe, expect, it } from "vitest";
import type { Session } from "@audiorouter/contracts";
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
