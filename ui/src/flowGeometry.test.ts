import { describe, expect, it } from "vitest";
import { getBezierPath, Position } from "@xyflow/react";
import { flowEdgeGeometry, flowPathEndAngle, flowPathMidpoint, flowPathPoints, type FlowSide } from "./flowGeometry";
import { bezierLength, cometKeyframes } from "./flowLine";
import type { FlowBend } from "./preferences";

const BENDS: FlowBend[] = ["classic", "arc", "elbow", "straight"];
const forward = {
  sourceX: 0,
  sourceY: 100,
  sourcePosition: "right" as FlowSide,
  targetX: 400,
  targetY: 220,
  targetPosition: "left" as FlowSide,
};

function nearestDistance(path: string, point: { x: number; y: number }) {
  return Math.min(
    ...flowPathPoints(path, 256).map((candidate) => Math.hypot(candidate.x - point.x, candidate.y - point.y)),
  );
}

describe("connection bend geometry", () => {
  it("keeps the classic path identical to React Flow's bezier", () => {
    const [expectedPath, labelX, labelY] = getBezierPath({
      sourceX: forward.sourceX,
      sourceY: forward.sourceY,
      sourcePosition: Position.Right,
      targetX: forward.targetX,
      targetY: forward.targetY,
      targetPosition: Position.Left,
    });
    const classic = flowEdgeGeometry({ ...forward, bend: "classic" });
    expect(classic.path).toBe(expectedPath);
    expect(classic.labelX).toBe(labelX);
    expect(classic.labelY).toBe(labelY);
    expect(flowEdgeGeometry(forward).path).toBe(expectedPath);
  });

  it("gives every bend a visibly different line on an ordinary forward link", () => {
    const paths = BENDS.map((bend) => flowEdgeGeometry({ ...forward, bend }).path);
    expect(new Set(paths).size).toBe(BENDS.length);
    const straightSamples = flowPathPoints(paths[3], 256);
    const farthestFromStraight = (path: string) =>
      Math.max(
        ...flowPathPoints(path, 128).map((candidate) =>
          Math.min(...straightSamples.map((point) => Math.hypot(point.x - candidate.x, point.y - candidate.y))),
        ),
      );
    expect(farthestFromStraight(paths[0])).toBeGreaterThan(8);
    expect(farthestFromStraight(paths[1])).toBeGreaterThan(20);
    expect(farthestFromStraight(paths[2])).toBeGreaterThan(20);
  });

  it("still shows the arc difference between level forward tools", () => {
    const level = { ...forward, targetY: forward.sourceY };
    const classic = flowEdgeGeometry({ ...level, bend: "classic" }).path;
    const arc = flowEdgeGeometry({ ...level, bend: "arc" }).path;
    expect(arc).not.toBe(classic);
    const classicMid = flowPathMidpoint(classic);
    const arcMid = flowPathMidpoint(arc);
    expect(Math.abs(arcMid.y - classicMid.y)).toBeGreaterThan(20);
  });

  it("keeps the label, arrow and hit path on the drawn line", () => {
    for (const bend of BENDS) {
      const geometry = flowEdgeGeometry({ ...forward, bend });
      const midpoint = flowPathMidpoint(geometry.path);
      expect(geometry.labelX).toBeCloseTo(midpoint.x, 5);
      expect(geometry.labelY).toBeCloseTo(midpoint.y, 5);
      expect(nearestDistance(geometry.path, { x: geometry.labelX, y: geometry.labelY })).toBeLessThan(1);
      expect(Number.isFinite(geometry.endAngle)).toBe(true);
    }
    const straight = flowEdgeGeometry({ ...forward, bend: "straight" });
    const expected = (Math.atan2(forward.targetY - forward.sourceY, forward.targetX - forward.sourceX) * 180) / Math.PI;
    expect(straight.endAngle).toBeCloseTo(expected, 5);
    const elbow = flowEdgeGeometry({ ...forward, bend: "elbow" });
    expect(flowPathEndAngle(elbow.path)).toBeCloseTo(0, 0);
  });

  it("respects both actual elbow tangents for every side pair, including reversals", () => {
    const sides: FlowSide[] = ["left", "right", "top", "bottom"];
    const direction: Record<FlowSide, { x: number; y: number }> = {
      left: { x: -1, y: 0 },
      right: { x: 1, y: 0 },
      top: { x: 0, y: -1 },
      bottom: { x: 0, y: 1 },
    };
    const assertActualTangents = (
      path: string,
      source: { x: number; y: number },
      target: { x: number; y: number },
      sourceSide: FlowSide,
      targetSide: FlowSide,
    ) => {
      const points = flowPathPoints(path, 1024);
      const nearStart = points.find((candidate) => Math.hypot(candidate.x - source.x, candidate.y - source.y) >= 4)!;
      const nearEnd = [...points]
        .reverse()
        .find((candidate) => Math.hypot(candidate.x - target.x, candidate.y - target.y) >= 4)!;
      const startVector = { x: nearStart.x - source.x, y: nearStart.y - source.y };
      const startLength = Math.hypot(startVector.x, startVector.y);
      const s = direction[sourceSide];
      expect((startVector.x * s.x + startVector.y * s.y) / startLength).toBeCloseTo(1, 3);
      expect(Math.abs(startVector.x * s.y - startVector.y * s.x) / startLength).toBeLessThan(0.01);
      const endVector = { x: target.x - nearEnd.x, y: target.y - nearEnd.y };
      const endLength = Math.hypot(endVector.x, endVector.y);
      const inward = { x: -direction[targetSide].x, y: -direction[targetSide].y };
      expect((endVector.x * inward.x + endVector.y * inward.y) / endLength).toBeCloseTo(1, 3);
      expect(Math.abs(endVector.x * inward.y - endVector.y * inward.x) / endLength).toBeLessThan(0.01);
      const expectedAngle = (Math.atan2(inward.y, inward.x) * 180) / Math.PI;
      const angleDifference = ((((flowPathEndAngle(path) - expectedAngle) % 360) + 540) % 360) - 180;
      expect(Math.abs(angleDifference)).toBeLessThan(0.5);
    };
    for (const sourceSide of sides) {
      for (const targetSide of sides) {
        for (const [source, target] of [
          [
            { x: 40, y: 60 },
            { x: 300, y: 210 },
          ],
          [
            { x: 320, y: 220 },
            { x: 20, y: 40 },
          ],
          [
            { x: 100, y: 120 },
            { x: 360, y: 120 },
          ],
        ] as const) {
          const geometry = flowEdgeGeometry({
            sourceX: source.x,
            sourceY: source.y,
            sourcePosition: sourceSide,
            targetX: target.x,
            targetY: target.y,
            targetPosition: targetSide,
            bend: "elbow",
          });
          expect(geometry.path).toMatch(/^M/);
          expect(geometry.path).not.toMatch(/NaN|Infinity/);
          assertActualTangents(geometry.path, source, target, sourceSide, targetSide);
        }
      }
    }
  });

  it("draws same-side and backward elbows around the target instead of cutting through it", () => {
    const level = { x: 100, y: 140 };
    const rightRight = flowEdgeGeometry({
      sourceX: level.x,
      sourceY: level.y,
      sourcePosition: "right",
      targetX: 500,
      targetY: level.y,
      targetPosition: "right",
      bend: "elbow",
    });
    expect(flowPathEndAngle(rightRight.path)).toBeCloseTo(180, 1);
    expect(bezierLength(rightRight.path)).toBeGreaterThan(480);
    const rightRightPoints = flowPathPoints(rightRight.path, 256);
    expect(Math.max(...rightRightPoints.map((point) => point.x))).toBeGreaterThanOrEqual(500 + 20);

    const backward = flowEdgeGeometry({
      sourceX: 500,
      sourceY: level.y,
      sourcePosition: "right",
      targetX: 100,
      targetY: level.y,
      targetPosition: "left",
      bend: "elbow",
    });
    expect(flowPathEndAngle(backward.path)).toBeCloseTo(0, 1);
    const backwardPoints = flowPathPoints(backward.path, 256);
    expect(Math.min(...backwardPoints.map((point) => point.x))).toBeLessThanOrEqual(100 - 20);
    expect(bezierLength(backward.path)).toBeGreaterThan(480);
  });

  it("clears the measured cards when both ends point away from each other", () => {
    const { path } = flowEdgeGeometry({
      sourceX: 600,
      sourceY: 90,
      sourcePosition: "right",
      targetX: 0,
      targetY: 90,
      targetPosition: "left",
      sourceHeight: 300,
      bend: "elbow",
    });
    for (const { x, y } of flowPathPoints(path, 512)) {
      if (x > 382 && x < 600) expect(Math.abs(y - 90)).toBeGreaterThanOrEqual(150);
      if (x > 0 && x < 218) expect(Math.abs(y - 90)).toBeGreaterThanOrEqual(90);
    }
    const close = flowEdgeGeometry({
      sourceX: 0,
      sourceY: 0,
      sourcePosition: "right",
      targetX: 26,
      targetY: 0,
      targetPosition: "right",
      bend: "elbow",
    });
    expect(flowPathEndAngle(close.path)).toBeCloseTo(180);
  });

  it("keeps staggered backward elbows out of both cards", () => {
    const { path } = flowEdgeGeometry({
      sourceX: 600,
      sourceY: 0,
      sourcePosition: "right",
      targetX: 430,
      targetY: 210,
      targetPosition: "left",
      bend: "elbow",
    });
    const samples = flowPathPoints(path, 512);
    expect(samples.some(({ x, y }) => x > 382 && x < 600 && Math.abs(y) < 90)).toBe(false);
    expect(samples.some(({ x, y }) => x > 430 && x < 648 && Math.abs(y - 210) < 90)).toBe(false);
  });

  it("keeps the elbow action anchor outside a staggered source", () => {
    const { labelX, labelY } = flowEdgeGeometry({
      sourceX: 0,
      sourceY: 90,
      sourcePosition: "left",
      targetX: 240,
      targetY: 234,
      targetPosition: "left",
      bend: "elbow",
    });
    expect(labelX > 0 && labelX < 218 && labelY > 0 && labelY < 180).toBe(false);
  });

  it("draws finite paths for every side combination", () => {
    const sides: FlowSide[] = ["left", "right", "top", "bottom"];
    for (const sourcePosition of sides)
      for (const targetPosition of sides)
        for (const bend of BENDS) {
          const geometry = flowEdgeGeometry({
            sourceX: 40,
            sourceY: 60,
            sourcePosition,
            targetX: 300,
            targetY: 210,
            targetPosition,
            bend,
          });
          expect(geometry.path).toMatch(/^M/);
          expect(geometry.path).not.toMatch(/NaN|Infinity/);
          expect(Number.isFinite(geometry.labelX)).toBe(true);
          expect(Number.isFinite(geometry.labelY)).toBe(true);
          expect(Number.isFinite(geometry.endAngle)).toBe(true);
          expect(flowPathPoints(geometry.path, 24).length).toBeGreaterThan(1);
        }
  });

  it("measures and animates comets along multi-segment bends", () => {
    const straight = flowEdgeGeometry({ ...forward, bend: "straight" }).path;
    const elbow = flowEdgeGeometry({ ...forward, bend: "elbow" }).path;
    const arc = flowEdgeGeometry({ ...forward, bend: "arc" }).path;
    expect(bezierLength(straight)).toBeCloseTo(Math.hypot(400, 120), 0);
    expect(bezierLength(elbow)).toBeGreaterThan(bezierLength(straight) * 0.9);
    expect(bezierLength(arc)).toBeGreaterThan(bezierLength(straight));
    for (const path of [elbow, arc]) {
      const frames = cometKeyframes(path, 12);
      expect(frames).toHaveLength(13);
      expect(String(frames[0].transform)).toMatch(/translate\(0\.0px, 100\.0px\)/);
      expect(String(frames.at(-1)!.transform)).toMatch(/translate\(400\.0px, 220\.0px\)/);
      const points = flowPathPoints(path, 32);
      for (let index = 1; index < points.length; index += 1) {
        expect(Number.isFinite(points[index].x)).toBe(true);
        expect(Number.isFinite(points[index].y)).toBe(true);
      }
    }
  });
});
