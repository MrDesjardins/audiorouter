import { getBezierPath, Position } from "@xyflow/react";
import type { FlowBend } from "./preferences";

export type FlowSide = "left" | "right" | "top" | "bottom";
export type FlowPoint = { x: number; y: number };

export type FlowEdgeGeometry = {
  path: string;
  labelX: number;
  labelY: number;
  /** Direction the line travels at the target, in degrees, for the arrowhead. */
  endAngle: number;
};

const POSITION: Record<FlowSide, Position> = {
  left: Position.Left,
  right: Position.Right,
  top: Position.Top,
  bottom: Position.Bottom,
};

const DIRECTION: Record<FlowSide, FlowPoint> = {
  left: { x: -1, y: 0 },
  right: { x: 1, y: 0 },
  top: { x: 0, y: -1 },
  bottom: { x: 0, y: 1 },
};

const round = (value: number) => Number(value.toFixed(2));
const point = (x: number, y: number) => `${round(x)},${round(y)}`;

type PathSegment =
  | { type: "L"; from: FlowPoint; to: FlowPoint }
  | { type: "C"; from: FlowPoint; c1: FlowPoint; c2: FlowPoint; to: FlowPoint }
  | { type: "Q"; from: FlowPoint; control: FlowPoint; to: FlowPoint };

/** Reads the path commands this canvas draws (M, L, C, Q) into sampled segments. */
function pathSegments(path: string): { start: FlowPoint | null; segments: PathSegment[] } {
  const tokens = path.match(/[MLCQ]|-?\d+(?:\.\d+)?(?:e[-+]?\d+)?/gi) ?? [];
  const segments: PathSegment[] = [];
  let current: FlowPoint | null = null;
  let start: FlowPoint | null = null;
  let index = 0;
  const number = () => {
    const value = tokens[index];
    if (value === undefined || /^[MLCQ]$/i.test(value)) return null;
    index += 1;
    return Number(value);
  };
  while (index < tokens.length) {
    const command = tokens[index].toUpperCase();
    if (!/^[MLCQ]$/.test(command)) {
      index += 1;
      continue;
    }
    index += 1;
    const coordinate = () => {
      const x = number();
      const y = number();
      return x === null || y === null ? null : { x, y };
    };
    if (command === "M") {
      const next = coordinate();
      if (!next) break;
      current = next;
      start ??= next;
      continue;
    }
    if (command === "L") {
      const next = coordinate();
      if (!next) break;
      if (current) segments.push({ type: "L", from: current, to: next });
      current = next;
      continue;
    }
    if (command === "C") {
      const c1 = coordinate();
      const c2 = coordinate();
      const next = coordinate();
      if (!c1 || !c2 || !next) break;
      if (current) segments.push({ type: "C", from: current, c1, c2, to: next });
      current = next;
      continue;
    }
    const control = coordinate();
    const next = coordinate();
    if (!control || !next) break;
    if (current) segments.push({ type: "Q", from: current, control, to: next });
    current = next;
  }
  return { start, segments };
}

function pointOnSegment(segment: PathSegment, t: number): FlowPoint {
  const u = 1 - t;
  if (segment.type === "L")
    return {
      x: segment.from.x + (segment.to.x - segment.from.x) * t,
      y: segment.from.y + (segment.to.y - segment.from.y) * t,
    };
  if (segment.type === "Q")
    return {
      x: u * u * segment.from.x + 2 * u * t * segment.control.x + t * t * segment.to.x,
      y: u * u * segment.from.y + 2 * u * t * segment.control.y + t * t * segment.to.y,
    };
  return {
    x:
      u * u * u * segment.from.x +
      3 * u * u * t * segment.c1.x +
      3 * u * t * t * segment.c2.x +
      t * t * t * segment.to.x,
    y:
      u * u * u * segment.from.y +
      3 * u * u * t * segment.c1.y +
      3 * u * t * t * segment.c2.y +
      t * t * t * segment.to.y,
  };
}

function segmentLength(segment: PathSegment): number {
  let length = 0;
  let previous = pointOnSegment(segment, 0);
  for (let step = 1; step <= 12; step += 1) {
    const next = pointOnSegment(segment, step / 12);
    length += Math.hypot(next.x - previous.x, next.y - previous.y);
    previous = next;
  }
  return length;
}

/** Points along a path, dense enough for a smooth comet and an arc-length midpoint. */
export function flowPathPoints(path: string, count = 96): FlowPoint[] {
  const { start, segments } = pathSegments(path);
  if (segments.length === 0) {
    if (!start) return [];
    const numbers = path.match(/-?\d+(?:\.\d+)?(?:e[-+]?\d+)?/gi)?.map(Number) ?? [];
    if (numbers.length >= 4)
      return Array.from({ length: count + 1 }, (_, index) => ({
        x: start.x + ((numbers[2] - start.x) * index) / count,
        y: start.y + ((numbers[3] - start.y) * index) / count,
      }));
    return [start];
  }
  const lengths = segments.map(segmentLength);
  const total = lengths.reduce((sum, value) => sum + value, 0) || 1;
  const points: FlowPoint[] = [pointOnSegment(segments[0], 0)];
  segments.forEach((segment, segmentIndex) => {
    const steps = Math.max(2, Math.round((count * lengths[segmentIndex]) / total));
    for (let step = 1; step <= steps; step += 1) points.push(pointOnSegment(segment, step / steps));
  });
  return points;
}

/** Point halfway along the drawn line, measured by length so it stays on the line. */
export function flowPathMidpoint(path: string): FlowPoint {
  const points = flowPathPoints(path, 64);
  if (points.length === 0) return { x: 0, y: 0 };
  if (points.length === 1) return points[0];
  const lengths = [0];
  for (let index = 1; index < points.length; index += 1)
    lengths.push(
      lengths[index - 1] + Math.hypot(points[index].x - points[index - 1].x, points[index].y - points[index - 1].y),
    );
  const half = lengths[lengths.length - 1] / 2;
  let index = 1;
  while (index < lengths.length - 1 && lengths[index] < half) index += 1;
  const span = lengths[index] - lengths[index - 1] || 1;
  const ratio = Math.min(1, Math.max(0, (half - lengths[index - 1]) / span));
  return {
    x: points[index - 1].x + (points[index].x - points[index - 1].x) * ratio,
    y: points[index - 1].y + (points[index].y - points[index - 1].y) * ratio,
  };
}

/** Direction of travel where the path reaches the target, for the arrowhead. */
export function flowPathEndAngle(path: string): number {
  const { segments } = pathSegments(path);
  const last = segments.at(-1);
  if (!last) return 0;
  let dx: number;
  let dy: number;
  if (last.type === "L") {
    dx = last.to.x - last.from.x;
    dy = last.to.y - last.from.y;
  } else if (last.type === "Q") {
    dx = last.to.x - last.control.x;
    dy = last.to.y - last.control.y;
  } else {
    dx = last.to.x - last.c2.x;
    dy = last.to.y - last.c2.y;
  }
  const length = Math.hypot(dx, dy);
  if (length < 1e-6) return Number.NaN;
  return (Math.atan2(dy, dx) * 180) / Math.PI;
}

function straightPath(source: FlowPoint, target: FlowPoint): string {
  return `M${point(source.x, source.y)} L${point(target.x, target.y)}`;
}

/** A single cubic arc that bows away from the straight chord. */
function arcPath(source: FlowPoint, target: FlowPoint): string {
  const dx = target.x - source.x;
  const dy = target.y - source.y;
  const chord = Math.hypot(dx, dy);
  if (chord < 0.001) return straightPath(source, target);
  const nx = dy / chord;
  const ny = -dx / chord;
  const bow = chord * 0.28;
  const c1 = { x: source.x + dx * 0.25 + nx * bow, y: source.y + dy * 0.25 + ny * bow };
  const c2 = { x: target.x - dx * 0.25 + nx * bow, y: target.y - dy * 0.25 + ny * bow };
  return `M${point(source.x, source.y)} C${point(c1.x, c1.y)} ${point(c2.x, c2.y)} ${point(target.x, target.y)}`;
}

/**
 * Validate an orthogonal polyline against the two handle tangents. Zero-length
 * steps are dropped and collinear same-direction steps are merged, but a
 * collinear reversal is rejected rather than dropped: dropping one turns a
 * same-side or backward detour into a line that cuts straight through a card.
 */
function cleanOrthogonalRoute(points: FlowPoint[], sourceSide: FlowSide, targetSide: FlowSide): FlowPoint[] | null {
  const epsilon = 0.01;
  const deduped: FlowPoint[] = [];
  for (const candidate of points) {
    const last = deduped.at(-1);
    if (!last || Math.hypot(candidate.x - last.x, candidate.y - last.y) > epsilon) deduped.push(candidate);
  }
  if (deduped.length < 2) return null;
  const merged: FlowPoint[] = [deduped[0]];
  for (let index = 1; index < deduped.length; index += 1) {
    const next = deduped[index];
    const last = merged[merged.length - 1];
    const dx = next.x - last.x;
    const dy = next.y - last.y;
    if (Math.abs(dx) <= epsilon && Math.abs(dy) <= epsilon) continue;
    if (Math.abs(dx) > epsilon && Math.abs(dy) > epsilon) return null;
    if (merged.length >= 2) {
      const previous = merged[merged.length - 2];
      const previousDx = last.x - previous.x;
      const previousDy = last.y - previous.y;
      const cross = previousDx * dy - previousDy * dx;
      const dot = previousDx * dx + previousDy * dy;
      if (Math.abs(cross) <= epsilon) {
        if (dot < 0) return null;
        merged[merged.length - 1] = next;
        continue;
      }
    }
    merged.push(next);
  }
  if (merged.length < 2) return null;
  const s = DIRECTION[sourceSide];
  const t = DIRECTION[targetSide];
  const first = { x: merged[1].x - merged[0].x, y: merged[1].y - merged[0].y };
  const last = {
    x: merged[merged.length - 1].x - merged[merged.length - 2].x,
    y: merged[merged.length - 1].y - merged[merged.length - 2].y,
  };
  if (Math.abs(first.x * s.y - first.y * s.x) > epsilon || first.x * s.x + first.y * s.y <= epsilon) return null;
  if (Math.abs(last.x * t.y - last.y * t.x) > epsilon || last.x * t.x + last.y * t.y >= -epsilon) return null;
  const containsPoint = (from: FlowPoint, to: FlowPoint, point: FlowPoint) => {
    const minX = Math.min(from.x, to.x);
    const maxX = Math.max(from.x, to.x);
    const minY = Math.min(from.y, to.y);
    const maxY = Math.max(from.y, to.y);
    if (point.x < minX - epsilon || point.x > maxX + epsilon) return false;
    if (point.y < minY - epsilon || point.y > maxY + epsilon) return false;
    const dx = to.x - from.x;
    const dy = to.y - from.y;
    const lengthSquared = dx * dx + dy * dy;
    if (lengthSquared <= epsilon) return Math.hypot(point.x - from.x, point.y - from.y) <= epsilon;
    const ratio = ((point.x - from.x) * dx + (point.y - from.y) * dy) / lengthSquared;
    if (ratio < -epsilon || ratio > 1 + epsilon) return false;
    const projected = { x: from.x + dx * ratio, y: from.y + dy * ratio };
    return Math.hypot(point.x - projected.x, point.y - projected.y) <= epsilon;
  };
  const source = merged[0];
  const target = merged[merged.length - 1];
  for (let index = 0; index < merged.length - 1; index += 1) {
    if (index < merged.length - 2 && containsPoint(merged[index], merged[index + 1], target)) return null;
    if (index > 0 && containsPoint(merged[index], merged[index + 1], source)) return null;
  }
  return merged;
}

const uniqueNumbers = (values: number[]) =>
  values.filter((value, index) => values.findIndex((other) => Math.abs(other - value) <= 0.01) === index);

/** Right-angle route with rounded corners, leaving and entering along the handle sides. */
function elbowPath(
  source: FlowPoint,
  target: FlowPoint,
  sourceSide: FlowSide,
  targetSide: FlowSide,
  sourceWidth: number,
  sourceHeight: number,
  targetWidth: number,
  targetHeight: number,
): string {
  const stub = Math.min(26, Math.hypot(target.x - source.x, target.y - source.y) / 3);
  const detour = 26;
  const s = DIRECTION[sourceSide];
  const t = DIRECTION[targetSide];
  const a = { x: source.x + s.x * stub, y: source.y + s.y * stub };
  const b = { x: target.x + t.x * stub, y: target.y + t.y * stub };
  const horizontalSource = sourceSide === "left" || sourceSide === "right";
  const horizontalTarget = targetSide === "left" || targetSide === "right";
  const clearanceY = Math.max(sourceHeight, targetHeight) / 2 + detour;
  const clearanceX = Math.max(sourceWidth, targetWidth) / 2 + detour;
  const midX = (a.x + b.x) / 2;
  const midY = (a.y + b.y) / 2;
  const routes: FlowPoint[][] = [];
  const add = (middle: FlowPoint[]) => routes.push([source, a, ...middle, b, target]);
  if (horizontalSource && horizontalTarget) {
    add([
      { x: midX, y: a.y },
      { x: midX, y: b.y },
    ]);
  } else if (!horizontalSource && !horizontalTarget) {
    add([
      { x: a.x, y: midY },
      { x: b.x, y: midY },
    ]);
  } else if (horizontalSource) {
    add([{ x: b.x, y: a.y }]);
    add([{ x: a.x, y: b.y }]);
  } else {
    add([{ x: a.x, y: b.y }]);
    add([{ x: b.x, y: a.y }]);
  }
  const laneYs = uniqueNumbers([
    ...(Math.abs(a.y - b.y) > 2 * clearanceY ? [midY] : []),
    Math.min(a.y, b.y) - clearanceY,
    Math.max(a.y, b.y) + clearanceY,
    a.y - detour,
    a.y + detour,
    b.y - detour,
    b.y + detour,
    Math.min(a.y, b.y) - detour,
    Math.max(a.y, b.y) + detour,
  ]);
  const laneXs = uniqueNumbers([
    ...(Math.abs(a.x - b.x) > 2 * clearanceX ? [midX] : []),
    Math.min(a.x, b.x) - clearanceX,
    Math.max(a.x, b.x) + clearanceX,
    a.x - detour,
    a.x + detour,
    b.x - detour,
    b.x + detour,
    Math.min(a.x, b.x) - detour,
    Math.max(a.x, b.x) + detour,
  ]);
  if (horizontalSource && horizontalTarget) {
    for (const laneY of laneYs)
      add([
        { x: a.x, y: laneY },
        { x: b.x, y: laneY },
      ]);
    const extX = a.x + s.x * detour;
    for (const laneY of laneYs)
      add([
        { x: extX, y: a.y },
        { x: extX, y: laneY },
        { x: b.x, y: laneY },
      ]);
  } else if (!horizontalSource && !horizontalTarget) {
    for (const laneX of laneXs)
      add([
        { x: laneX, y: a.y },
        { x: laneX, y: b.y },
      ]);
    const extY = a.y + s.y * detour;
    for (const laneX of laneXs)
      add([
        { x: a.x, y: extY },
        { x: laneX, y: extY },
        { x: laneX, y: b.y },
      ]);
  } else if (horizontalSource) {
    for (const laneY of laneYs)
      add([
        { x: a.x, y: laneY },
        { x: b.x, y: laneY },
      ]);
    const extX = a.x + s.x * detour;
    add([
      { x: extX, y: a.y },
      { x: extX, y: b.y },
    ]);
  } else {
    for (const laneX of laneXs)
      add([
        { x: laneX, y: a.y },
        { x: laneX, y: b.y },
      ]);
    const extY = a.y + s.y * detour;
    add([
      { x: a.x, y: extY },
      { x: b.x, y: extY },
    ]);
  }
  // A loop detour still respects both tangents when the two stubs coincide.
  if (horizontalSource) {
    const laneY = Math.abs(a.y - b.y) > 0.01 ? midY : a.y - detour;
    const offsets = horizontalTarget ? [t.x * detour] : [s.x * detour, -s.x * detour];
    for (const offset of offsets)
      add([
        { x: a.x, y: laneY },
        { x: b.x + offset, y: laneY },
        { x: b.x + offset, y: b.y },
      ]);
  } else {
    const laneX = Math.abs(a.x - b.x) > 0.01 ? midX : a.x - detour;
    const offsets = horizontalTarget ? [s.y * detour, -s.y * detour] : [t.y * detour];
    for (const offset of offsets)
      add([
        { x: laneX, y: a.y },
        { x: laneX, y: b.y + offset },
        { x: b.x, y: b.y + offset },
      ]);
  }
  // A narrow gap between staggered cards can be the only clear lane.
  if (horizontalSource && horizontalTarget)
    add([
      { x: a.x, y: midY },
      { x: b.x, y: midY },
    ]);
  if (!horizontalSource && !horizontalTarget)
    add([
      { x: midX, y: a.y },
      { x: midX, y: b.y },
    ]);
  const card = (handle: FlowPoint, direction: FlowPoint, width: number, height: number) => {
    const left = handle.x - ((direction.x + 1) * width) / 2;
    const top = handle.y - ((direction.y + 1) * height) / 2;
    return { left, top, right: left + width, bottom: top + height };
  };
  const cards = [card(source, s, sourceWidth, sourceHeight), card(target, t, targetWidth, targetHeight)];
  // Prefer a clear path. Overlapping cards can make clearance impossible;
  // in that case retain the handle directions rather than drawing a chord.
  let fallback: string | undefined;
  for (const route of routes) {
    const cleaned = cleanOrthogonalRoute(route, sourceSide, targetSide);
    if (!cleaned) continue;
    const radius = 14;
    const commands: string[] = [`M${point(cleaned[0].x, cleaned[0].y)}`];
    for (let index = 1; index < cleaned.length - 1; index += 1) {
      const previous = cleaned[index - 1];
      const corner = cleaned[index];
      const next = cleaned[index + 1];
      const inLength = Math.hypot(corner.x - previous.x, corner.y - previous.y);
      const outLength = Math.hypot(next.x - corner.x, next.y - corner.y);
      if (inLength < 0.01 || outLength < 0.01) continue;
      const limit = Math.min(radius, inLength / 2, outLength / 2);
      const entry = {
        x: corner.x + ((previous.x - corner.x) / inLength) * limit,
        y: corner.y + ((previous.y - corner.y) / inLength) * limit,
      };
      const exit = {
        x: corner.x + ((next.x - corner.x) / outLength) * limit,
        y: corner.y + ((next.y - corner.y) / outLength) * limit,
      };
      commands.push(`L${point(entry.x, entry.y)}`);
      commands.push(`Q${point(corner.x, corner.y)} ${point(exit.x, exit.y)}`);
    }
    commands.push(`L${point(cleaned[cleaned.length - 1].x, cleaned[cleaned.length - 1].y)}`);
    const path = commands.join(" ");
    fallback ??= path;
    const crossesCard = cleaned.some((p, i) => {
      if (!i) return false;
      const q = cleaned[i - 1];
      return cards.some(
        (c) =>
          Math.max(p.x, q.x) > c.left &&
          Math.min(p.x, q.x) < c.right &&
          Math.max(p.y, q.y) > c.top &&
          Math.min(p.y, q.y) < c.bottom,
      );
    });
    if (!crossesCard) return path;
  }
  return fallback ?? straightPath(source, target);
}

/**
 * The drawn line for an audio connection. The default "classic" calls React
 * Flow's own cubic unchanged, so existing routes look exactly as before.
 */
export function flowEdgeGeometry({
  sourceX,
  sourceY,
  sourcePosition,
  targetX,
  targetY,
  targetPosition,
  sourceWidth = 218,
  sourceHeight = 180,
  targetWidth = 218,
  targetHeight = 180,
  bend = "classic",
}: {
  sourceX: number;
  sourceY: number;
  sourcePosition: FlowSide;
  targetX: number;
  targetY: number;
  targetPosition: FlowSide;
  sourceWidth?: number;
  sourceHeight?: number;
  targetWidth?: number;
  targetHeight?: number;
  bend?: FlowBend;
}): FlowEdgeGeometry {
  if (bend === "classic") {
    const [path, labelX, labelY] = getBezierPath({
      sourceX,
      sourceY,
      sourcePosition: POSITION[sourcePosition],
      targetX,
      targetY,
      targetPosition: POSITION[targetPosition],
    });
    return { path, labelX, labelY, endAngle: flowPathEndAngle(path) };
  }
  const source = { x: sourceX, y: sourceY };
  const target = { x: targetX, y: targetY };
  const path =
    bend === "straight"
      ? straightPath(source, target)
      : bend === "arc"
        ? arcPath(source, target)
        : elbowPath(
            source,
            target,
            sourcePosition,
            targetPosition,
            sourceWidth,
            sourceHeight,
            targetWidth,
            targetHeight,
          );
  const midpoint = flowPathMidpoint(path);
  return { path, labelX: midpoint.x, labelY: midpoint.y, endAngle: flowPathEndAngle(path) };
}
