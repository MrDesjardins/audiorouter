// @vitest-environment jsdom
import { describe, it, expect } from "vitest";
import type { NodeKind, Session } from "@audiorouter/contracts";
import { demoSession } from "./fixtures";
import { readGroups, type CanvasGroup } from "./CanvasGroups";
import { readLayout, writeLayout } from "./layout";
import { writePresentationJson } from "./presentationStorage";
import { LAYOUT_COLUMN_GAP, arrangeRoute, smartLayout, type ArrangeGroup } from "./smartLayout";

const graph = (nodes: Array<[string, NodeKind]>, edges: Array<[string, string]>): Session => ({
  ...demoSession,
  nodes: nodes.map(([id, kind]) => ({ ...demoSession.nodes[0], id, kind, name: id })),
  edges: edges.map(([sourceNode, destinationNode], index) => ({
    ...(demoSession.edges[0] ?? { sourcePort: "out", destinationPort: "in", matrix: [1], enabled: true }),
    id: `e${index}`,
    sourceNode,
    destinationNode,
    sourcePort: "out",
    destinationPort: "in",
    matrix: [1],
    enabled: true,
  })),
});

describe("smart graph layout", () => {
  it("centres a chain of cards on their real heights, including a card shorter than the default", () => {
    const s = graph(
      [
        ["mic", "physicalInput"],
        ["gain", "gain"],
        ["out", "physicalOutput"],
      ],
      [
        ["mic", "gain"],
        ["gain", "out"],
      ],
    );
    const sizes = {
      mic: { width: 218, height: 205 },
      gain: { width: 218, height: 171 },
      out: { width: 218, height: 205 },
    };
    const layout = smartLayout(s, sizes);
    const centre = (id: keyof typeof sizes) => layout[id].y + sizes[id].height / 2;
    expect(centre("mic")).toBeCloseTo(centre("gain"), 0);
    expect(centre("gain")).toBeCloseTo(centre("out"), 0);
  });

  it("lays out a reverse-insertion fan-in/fan-out from connections without mutating graph", () => {
    const nodes = ["out2", "out1", "mix", "b", "a"].map((id) => ({ ...demoSession.nodes[0], id }));
    const edges = [
      ["a", "mix"],
      ["b", "mix"],
      ["mix", "out1"],
      ["mix", "out2"],
    ].map(([sourceNode, destinationNode], index) => ({
      ...demoSession.edges[0],
      id: String(index),
      sourceNode,
      destinationNode,
      enabled: false,
    }));
    const s = { ...demoSession, nodes, edges };
    const before = JSON.stringify(s);
    const layout = smartLayout(s, { a: { width: 400, height: 300 } });
    expect(layout.a.x).toBe(layout.b.x);
    expect(layout.mix.x).toBeGreaterThan(layout.a.x + 400);
    expect(layout.out1.x).toBeGreaterThan(layout.mix.x);
    expect(layout.out1.x).toBe(layout.out2.x);
    expect(Math.abs(layout.a.y - layout.b.y)).toBeGreaterThanOrEqual(250);
    expect(layout).toEqual(
      smartLayout(
        { ...s, nodes: [...nodes].reverse(), edges: [...edges].reverse() },
        { a: { width: 400, height: 300 } },
      ),
    );
    expect(JSON.stringify(s)).toBe(before);
  });

  it("separates disconnected components and handles cyclic drafts deterministically", () => {
    const s = { ...demoSession, edges: [] };
    const layout = smartLayout(s);
    expect(new Set(Object.values(layout).map((p) => p.y)).size).toBe(s.nodes.length);
    expect(
      smartLayout({
        ...demoSession,
        edges: [
          { ...demoSession.edges[0], sourceNode: "mic", destinationNode: "voice" },
          { ...demoSession.edges[0], sourceNode: "voice", destinationNode: "mic" },
        ],
      }),
    ).toEqual(
      smartLayout({
        ...demoSession,
        edges: [
          { ...demoSession.edges[0], sourceNode: "mic", destinationNode: "voice" },
          { ...demoSession.edges[0], sourceNode: "voice", destinationNode: "mic" },
        ],
      }),
    );
  });

  it("puts every input on the left and every output on the right, across paths", () => {
    const layout = smartLayout(
      graph(
        [
          ["mic", "physicalInput"],
          ["gate", "gate"],
          ["comp", "compressor"],
          ["cable", "physicalOutput"],
          ["monitor", "physicalOutput"],
          ["game", "testSignal"],
          ["speakers", "physicalOutput"],
        ],
        [
          ["mic", "gate"],
          ["gate", "comp"],
          ["comp", "cable"],
          ["mic", "monitor"],
          ["game", "speakers"],
        ],
      ),
    );
    expect(layout.mic.x).toBe(0);
    expect(layout.game.x).toBe(0);
    expect(layout.monitor.x).toBe(layout.cable.x);
    expect(layout.speakers.x).toBe(layout.cable.x);
    expect(layout.gate.x).toBeLessThan(layout.comp.x);
    expect(layout.comp.x).toBeLessThan(layout.cable.x);
    // About one node of space between columns.
    expect(layout.gate.x - layout.mic.x).toBeGreaterThanOrEqual(218 + LAYOUT_COLUMN_GAP);
  });

  it("keeps a simple chain level and avoids crossing connections", () => {
    const chain = smartLayout(
      graph(
        [
          ["mic", "physicalInput"],
          ["gate", "gate"],
          ["comp", "compressor"],
          ["out", "physicalOutput"],
        ],
        [
          ["mic", "gate"],
          ["gate", "comp"],
          ["comp", "out"],
        ],
      ),
    );
    expect(new Set(Object.values(chain).map((point) => point.y)).size).toBe(1);
    // Two sources, two tools: the order on the right follows the left.
    const crossed = smartLayout(
      graph(
        [
          ["a", "physicalInput"],
          ["b", "physicalInput"],
          ["x", "gain"],
          ["y", "gain"],
        ],
        [
          ["a", "y"],
          ["b", "x"],
        ],
      ),
    );
    expect(Math.sign(crossed.a.y - crossed.b.y)).toBe(Math.sign(crossed.y.y - crossed.x.y));
  });

  it("reserves room where a long connection crosses a column", () => {
    const layout = smartLayout(
      graph(
        [
          ["mic", "physicalInput"],
          ["gate", "gate"],
          ["comp", "compressor"],
          ["cable", "physicalOutput"],
          ["monitor", "physicalOutput"],
        ],
        [
          ["mic", "gate"],
          ["gate", "comp"],
          ["comp", "cable"],
          ["mic", "monitor"],
        ],
      ),
    );
    // The direct mic → monitor line passes the gate and compressor columns
    // without running through either card.
    const lineY = (layout.mic.y + layout.monitor.y) / 2 + 90;
    for (const id of ["gate", "comp"]) {
      const box = layout[id];
      expect(lineY < box.y || lineY > box.y + 180).toBe(true);
    }
  });
});

describe("group-aware arrangement", () => {
  const measured = {
    mic: { width: 218, height: 205 },
    gain: { width: 218, height: 171 },
    out: { width: 218, height: 205 },
  };
  const route = graph(
    [
      ["mic", "physicalInput"],
      ["gain", "gain"],
      ["out", "physicalOutput"],
    ],
    [
      ["mic", "gain"],
      ["gain", "out"],
    ],
  );
  const offsets = (before: Record<string, { x: number; y: number }>, after: Record<string, { x: number; y: number }>) =>
    Object.fromEntries(
      Object.keys(after).map((id) => [id, { x: after[id].x - before[id].x, y: after[id].y - before[id].y }]),
    );

  it("moves a group, its tools and frame as one measured unit with exact offsets", () => {
    const group: ArrangeGroup = { id: "group-voice", x: -20, y: -15, width: 520, height: 360 };
    const before = {
      mic: { x: 20, y: 30 },
      gain: { x: 260, y: 140 },
      out: { x: 900, y: 500 },
    };
    const sessionBefore = JSON.stringify(route);
    const groupsBefore = JSON.stringify(group);
    const { positions, groups } = arrangeRoute(route, measured, {
      groups: [group],
      positions: before,
    });
    const shifts = offsets({ ...before, "group-voice": { x: group.x, y: group.y } }, { ...positions, ...groups });
    expect(shifts.mic).toEqual(shifts.gain);
    expect(shifts.mic).toEqual(shifts["group-voice"]);
    expect(shifts.out.x).not.toBe(0);
    // Exact relative offsets between the two tools and to the group frame.
    expect(positions.gain.x - positions.mic.x).toBe(before.gain.x - before.mic.x);
    expect(positions.gain.y - positions.mic.y).toBe(before.gain.y - before.mic.y);
    expect(positions.mic.x - groups["group-voice"].x).toBe(before.mic.x - group.x);
    expect(positions.mic.y - groups["group-voice"].y).toBe(before.mic.y - group.y);
    // The grouped source sits left of the output that follows it.
    expect(groups["group-voice"].x + group.width).toBeLessThan(positions.out.x);
    expect(JSON.stringify(route)).toBe(sessionBefore);
    expect(JSON.stringify(group)).toBe(groupsBefore);
  });

  it("keeps nested groups and their members together and deterministic", () => {
    const outer: ArrangeGroup = { id: "group-outer", x: 100, y: 100, width: 800, height: 500 };
    const inner: ArrangeGroup = { id: "group-inner", x: 140, y: 160, width: 320, height: 240 };
    const before = { mic: { x: 200, y: 200 }, gain: { x: 520, y: 300 }, out: { x: 1200, y: 40 } };
    const input = { groups: [outer, inner], positions: before };
    const first = arrangeRoute(route, measured, input);
    const second = arrangeRoute(
      { ...route, nodes: [...route.nodes].reverse(), edges: [...route.edges].reverse() },
      measured,
      { groups: [inner, outer], positions: before },
    );
    expect(second).toEqual(first);
    const beforeAll = {
      ...before,
      "group-outer": { x: outer.x, y: outer.y },
      "group-inner": { x: inner.x, y: inner.y },
    };
    const shifts = offsets(beforeAll, { ...first.positions, ...first.groups });
    for (const id of ["mic", "gain", "group-inner", "group-outer"]) expect(shifts[id]).toEqual(shifts.mic);
    expect(first.positions.mic.x - first.positions.gain.x).toBe(before.mic.x - before.gain.x);
    expect(first.groups["group-inner"].y - first.groups["group-outer"].y).toBe(inner.y - outer.y);
  });

  it("leaves a locked group and its contents in place while arranging the rest", () => {
    const group: ArrangeGroup = { id: "group-voice", x: -20, y: -15, width: 520, height: 360, locked: true };
    const before = { mic: { x: 20, y: 30 }, gain: { x: 260, y: 140 }, out: { x: 900, y: 500 } };
    const { positions, groups } = arrangeRoute(route, measured, { groups: [group], positions: before });
    expect(groups["group-voice"]).toEqual({ x: group.x, y: group.y });
    expect(positions.mic).toEqual(before.mic);
    expect(positions.gain).toEqual(before.gain);
    expect(positions.out.x).not.toBe(before.out.x);
    // A locked nested group also stops the outer group carrying it.
    const outer: ArrangeGroup = { id: "group-outer", x: 100, y: 100, width: 800, height: 500 };
    const inner: ArrangeGroup = { id: "group-inner", x: 140, y: 160, width: 320, height: 240, locked: true };
    const nestedBefore = { mic: { x: 200, y: 200 }, gain: { x: 520, y: 300 }, out: { x: 1200, y: 40 } };
    const nested = arrangeRoute(route, measured, { groups: [outer, inner], positions: nestedBefore });
    expect(nested.groups).toMatchObject({ "group-outer": { x: 100, y: 100 }, "group-inner": { x: 140, y: 160 } });
    expect(nested.positions.mic).toEqual(nestedBefore.mic);
    expect(nested.positions.gain).toEqual(nestedBefore.gain);
    expect(nested.positions.out.x).not.toBe(nestedBefore.out.x);
  });

  it("recenters a tall multi-group arrangement into the persisted coordinate range", () => {
    const nodes = Array.from({ length: 11 }, (_, index) => ({
      ...demoSession.nodes[0],
      id: `gain-${index}`,
      kind: "gain" as const,
      name: `Gain ${index}`,
      ports: [
        { name: "in", direction: "input" as const, channels: 1 as const },
        { name: "out", direction: "output" as const, channels: 1 as const },
      ],
    }));
    const session: Session = { ...demoSession, nodes, edges: [] };
    const groups: CanvasGroup[] = Array.from({ length: 11 }, (_, index) => ({
      id: `group-${index}`,
      name: `Group ${index}`,
      color: "#5599dd",
      opacity: 5,
      fontSize: 18,
      x: index * 400,
      y: 0,
      width: 300,
      height: 10_000,
      moveContents: true,
    }));
    const before = Object.fromEntries(nodes.map((node, index) => [node.id, { x: groups[index].x + 10, y: 10 }]));
    const { positions, groups: nextGroups } = arrangeRoute(session, {}, { groups, positions: before });
    for (const point of [...Object.values(positions), ...Object.values(nextGroups)]) {
      expect(Math.abs(point.x)).toBeLessThanOrEqual(100_000);
      expect(Math.abs(point.y)).toBeLessThanOrEqual(100_000);
    }
    groups.forEach((group, index) => {
      const nextGroup = nextGroups[group.id];
      const nextNode = positions[nodes[index].id];
      expect(nextNode.x - nextGroup.x).toBe(before[nodes[index].id].x - group.x);
      expect(nextNode.y - nextGroup.y).toBe(before[nodes[index].id].y - group.y);
    });
    const again = arrangeRoute(
      session,
      {},
      {
        groups: groups.map((group) => ({
          ...group,
          ...nextGroups[group.id],
        })),
        positions,
      },
    );
    expect(again.positions).toEqual(positions);
    expect(again.groups).toEqual(nextGroups);

    localStorage.clear();
    const layoutKey = `audiorouter.ui.layout.${session.id}`;
    const groupsKey = `audiorouter.ui.groups.${session.id}`;
    writeLayout(localStorage, layoutKey, positions);
    writePresentationJson(
      localStorage,
      groupsKey,
      groups.map((group) => ({ ...group, ...nextGroups[group.id] })),
    );
    expect(readLayout(localStorage, layoutKey)).toEqual(positions);
    const savedGroups = readGroups(groupsKey);
    expect(savedGroups).toHaveLength(groups.length);
    for (const group of groups)
      expect(savedGroups.find((saved) => saved.id === group.id)).toMatchObject(nextGroups[group.id]);
  });

  it("recenters movable groups around a locked unit without moving its lock or offsets", () => {
    const nodes = Array.from({ length: 11 }, (_, index) => ({
      ...demoSession.nodes[0],
      id: `gain-${index}`,
      kind: "gain" as const,
      name: `Gain ${index}`,
      ports: [
        { name: "in", direction: "input" as const, channels: 1 as const },
        { name: "out", direction: "output" as const, channels: 1 as const },
      ],
    }));
    const session: Session = { ...demoSession, nodes, edges: [] };
    const groups: CanvasGroup[] = Array.from({ length: 11 }, (_, index) => ({
      id: `group-${index}`,
      name: `Group ${index}`,
      color: "#5599dd",
      opacity: 5,
      fontSize: 18,
      x: index * 400,
      y: 0,
      width: 300,
      height: 10_000,
      moveContents: true,
      ...(index === 0 ? { locked: true } : {}),
    }));
    const before = Object.fromEntries(nodes.map((node, index) => [node.id, { x: groups[index].x + 10, y: 10 }]));
    const { positions, groups: nextGroups } = arrangeRoute(session, {}, { groups, positions: before });
    expect(nextGroups["group-0"]).toEqual({ x: groups[0].x, y: groups[0].y });
    expect(positions["gain-0"]).toEqual(before["gain-0"]);
    for (const point of [...Object.values(positions), ...Object.values(nextGroups)]) {
      expect(Math.abs(point.x)).toBeLessThanOrEqual(100_000);
      expect(Math.abs(point.y)).toBeLessThanOrEqual(100_000);
    }
    groups.slice(1).forEach((group, index) => {
      const nextGroup = nextGroups[group.id];
      const nextNode = positions[nodes[index + 1].id];
      expect(nextNode.x - nextGroup.x).toBe(before[nodes[index + 1].id].x - group.x);
      expect(nextNode.y - nextGroup.y).toBe(before[nodes[index + 1].id].y - group.y);
      expect(nextGroup.y).not.toBe(group.y);
    });
  });

  it("leaves the whole arrangement unchanged when it cannot fit inside the coordinate range", () => {
    const nodes = Array.from({ length: 21 }, (_, index) => ({
      ...demoSession.nodes[0],
      id: `gain-${index}`,
      kind: "gain" as const,
      name: `Gain ${index}`,
      ports: [
        { name: "in", direction: "input" as const, channels: 1 as const },
        { name: "out", direction: "output" as const, channels: 1 as const },
      ],
    }));
    const session: Session = { ...demoSession, nodes, edges: [] };
    const groups: CanvasGroup[] = Array.from({ length: 21 }, (_, index) => ({
      id: `group-${index}`,
      name: `Group ${index}`,
      color: "#5599dd",
      opacity: 5,
      fontSize: 18,
      x: index * 400,
      y: 0,
      width: 300,
      height: 10_000,
      moveContents: true,
    }));
    const before = Object.fromEntries(nodes.map((node, index) => [node.id, { x: groups[index].x + 10, y: 10 }]));
    const { positions, groups: nextGroups } = arrangeRoute(session, {}, { groups, positions: before });
    expect(positions).toEqual(before);
    expect(nextGroups).toEqual(Object.fromEntries(groups.map((group) => [group.id, { x: group.x, y: group.y }])));
  });

  it("does not place arranged tools on top of a locked frame", () => {
    const locked: ArrangeGroup = { id: "group-locked", x: 0, y: 0, width: 500, height: 400, locked: true };
    const before = { mic: { x: 700, y: 500 }, gain: { x: 700, y: 150 }, out: { x: 1400, y: 500 } };
    const { positions, groups } = arrangeRoute(route, measured, { groups: [locked], positions: before });
    expect(groups["group-locked"]).toEqual({ x: 0, y: 0 });
    for (const id of ["mic", "gain", "out"] as const) {
      const rect = {
        minX: positions[id].x,
        minY: positions[id].y,
        width: measured[id].width,
        height: measured[id].height,
      };
      const overlaps = rect.minX < 500 && rect.minX + rect.width > 0 && rect.minY < 400 && rect.minY + rect.height > 0;
      expect(overlaps, id).toBe(false);
    }
  });
});
