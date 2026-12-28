import type { NodeKind, Session } from "@audiorouter/contracts";
import { canvasOwners, type CanvasRect } from "./canvasGeometry";
import { isRouteSource } from "./draft";
import { MAX_COORDINATE, type LayoutPositions } from "./layout";

/** Sources (`isRouteSource`, classified once in `draft.ts`) always sit in the first column. */
/** Destinations always sit in the last column (a Recorder too, when nothing follows it). */
const OUTPUT_KINDS = new Set<NodeKind>(["physicalOutput", "virtualCaptureSink", "networkSend", "recorder"]);

export const LAYOUT_COLUMN_GAP = 200; // about one node width of breathing room
export const LAYOUT_ROW_GAP = 90;
const COMPONENT_GAP = 160;
const DEFAULT_SIZE = { width: 218, height: 180 };
/** Vertical room reserved where a long connection crosses a column. */
const PASS_THROUGH_HEIGHT = 48;

export type ArrangeGroup = {
  id: string;
  x: number;
  y: number;
  width: number;
  height: number;
  locked?: boolean;
};
export type ArrangeOptions = {
  /** Visual groups on the canvas. Each group and everything inside it moves as one unit. */
  groups?: readonly ArrangeGroup[];
  /** Current node positions, needed to preserve offsets inside groups. */
  positions?: LayoutPositions;
  /** Saved card sizes, used when `measured` has no entry for a node. */
  sizes?: Record<string, { width: number; height: number }>;
};
export type ArrangeResult = { positions: LayoutPositions; groups: LayoutPositions };

type Slot = { id: string; real: boolean; height: number };
type UnitItem = CanvasRect & { kind?: NodeKind };
type UnitBounds = { minX: number; minY: number; width: number; height: number };
const own = <T>(record: Record<string, T>, id: string): T | undefined =>
  Object.hasOwn(record, id) ? record[id] : undefined;

/**
 * Presentation-only arrangement: inputs on the left, outputs on the right,
 * tools in between by signal order. Long connections reserve space in the
 * columns they cross, crossings are reduced by barycentre ordering, and each
 * node is pulled level with its neighbours so chains read as straight lines.
 * Deterministic for the same graph, whatever the node or edge order.
 */
export function smartLayout(
  session: Session,
  measured: Record<string, { width: number; height: number }> = {},
  options: ArrangeOptions = {},
): LayoutPositions {
  return arrangeRoute(session, measured, options).positions;
}

/**
 * Arrange a route while treating every visual group as one measured unit:
 * the group frame, nested groups and every tool inside keep their exact
 * relative offsets. Only presentation positions are returned; the session and
 * its connections are never changed.
 */
export function arrangeRoute(
  session: Session,
  measured: Record<string, { width: number; height: number }> = {},
  options: ArrangeOptions = {},
): ArrangeResult {
  const groups = options.groups ?? [];
  const positions = options.positions ?? {};
  const size = (id: string) => {
    const source = own(measured, id) ?? own(options.sizes ?? {}, id);
    return {
      width: Math.max(DEFAULT_SIZE.width, source?.width ?? DEFAULT_SIZE.width),
      // The real height: centring a short card as if it were the default one
      // left its connections a few pixels off level with taller neighbours.
      height: source?.height || DEFAULT_SIZE.height,
    };
  };
  const items: UnitItem[] = [
    ...groups.map((group) => ({
      id: group.id,
      x: group.x,
      y: group.y,
      width: group.width,
      height: group.height,
      group: true,
      locked: group.locked,
    })),
    ...session.nodes.map((node) => {
      const position = own(positions, node.id) ?? { x: 0, y: 0 };
      const nodeSize = size(node.id);
      return {
        id: node.id,
        x: position.x,
        y: position.y,
        width: nodeSize.width,
        height: nodeSize.height,
        kind: node.kind,
      };
    }),
  ];
  const owners = canvasOwners(items);
  const rootOf = (id: string) => {
    let current = id;
    const seen = new Set<string>();
    while (owners.has(current) && !seen.has(current)) {
      seen.add(current);
      current = owners.get(current)!;
    }
    return current;
  };
  const members = new Map<string, UnitItem[]>();
  for (const item of items) {
    const root = rootOf(item.id);
    let list = members.get(root);
    if (!list) {
      list = [];
      members.set(root, list);
    }
    list.push(item);
  }
  const unitIds = [...members.keys()].sort();
  const itemIds = new Set(items.map((item) => item.id));
  const unitOfNode = new Map<string, string>();
  for (const node of session.nodes) if (itemIds.has(node.id)) unitOfNode.set(node.id, rootOf(node.id));
  const bounds = new Map<string, UnitBounds>();
  for (const unitId of unitIds) {
    const unitItems = members.get(unitId)!;
    const minX = Math.min(...unitItems.map((item) => item.x));
    const minY = Math.min(...unitItems.map((item) => item.y));
    const maxX = Math.max(...unitItems.map((item) => item.x + item.width));
    const maxY = Math.max(...unitItems.map((item) => item.y + item.height));
    bounds.set(unitId, { minX, minY, width: maxX - minX, height: maxY - minY });
  }

  const parents = new Map(unitIds.map((id) => [id, new Set<string>()]));
  const children = new Map(unitIds.map((id) => [id, new Set<string>()]));
  // Include paused connections: pausing audio must not rearrange the canvas.
  for (const edge of session.edges) {
    const from = unitOfNode.get(edge.sourceNode);
    const to = unitOfNode.get(edge.destinationNode);
    if (!from || !to || from === to) continue;
    children.get(from)!.add(to);
    parents.get(to)!.add(from);
  }
  const hasKind = (unitId: string, matches: (kind: NodeKind) => boolean) =>
    members.get(unitId)!.some((item) => !item.group && item.kind !== undefined && matches(item.kind));
  const isInput = (unitId: string) =>
    parents.get(unitId)!.size === 0 && (hasKind(unitId, isRouteSource) || children.get(unitId)!.size > 0);
  const isOutput = (unitId: string) =>
    !isInput(unitId) &&
    children.get(unitId)!.size === 0 &&
    (hasKind(unitId, (kind) => OUTPUT_KINDS.has(kind)) || parents.get(unitId)!.size > 0);

  // Longest-path rank of every unit; draft cycles are broken deterministically.
  const rank = new Map(unitIds.map((id) => [id, 0]));
  const remaining = new Set(unitIds);
  while (remaining.size) {
    const ready = [...remaining].filter((id) => [...parents.get(id)!].every((parent) => !remaining.has(parent))).sort();
    if (!ready.length) ready.push([...remaining].sort()[0]);
    for (const id of ready) {
      remaining.delete(id);
      for (const next of children.get(id)!)
        if (remaining.has(next)) rank.set(next, Math.max(rank.get(next)!, rank.get(id)! + 1));
    }
  }
  // Columns shared by every path: inputs 0, tools 1…, outputs last.
  for (const id of unitIds) {
    if (isInput(id)) rank.set(id, 0);
    else rank.set(id, Math.max(1, rank.get(id)!));
  }
  const lastToolColumn = Math.max(
    0,
    ...unitIds.filter((id) => !isInput(id) && !isOutput(id)).map((id) => rank.get(id)!),
  );
  const outputColumn = lastToolColumn + 1;
  for (const id of unitIds) if (isOutput(id)) rank.set(id, outputColumn);
  const columnCount = Math.max(outputColumn, ...unitIds.map((id) => rank.get(id)!)) + 1;

  // Column x positions from the widest unit of each column, across all paths.
  const columnWidth = Array.from({ length: columnCount }, (_, column) =>
    Math.max(DEFAULT_SIZE.width, ...unitIds.filter((id) => rank.get(id) === column).map((id) => bounds.get(id)!.width)),
  );
  const columnX: number[] = [];
  columnWidth.reduce((x, width, column) => {
    columnX[column] = x;
    return x + width + LAYOUT_COLUMN_GAP;
  }, 0);

  // Connected components, each laid out in its own band.
  const targets = new Map<string, { x: number; y: number }>();
  const visited = new Set<string>();
  let bandTop = 0;
  for (const seed of unitIds) {
    if (visited.has(seed)) continue;
    const component: string[] = [];
    const pending = [seed];
    while (pending.length) {
      const id = pending.pop()!;
      if (visited.has(id)) continue;
      visited.add(id);
      component.push(id);
      pending.push(...parents.get(id)!, ...children.get(id)!);
    }
    component.sort();

    // Layers with pass-through slots for connections that skip columns.
    const layers: Slot[][] = Array.from({ length: columnCount }, () => []);
    const up = new Map<string, string[]>(); // slot -> neighbours to the left
    const down = new Map<string, string[]>(); // slot -> neighbours to the right
    const link = (from: string, to: string) => {
      (down.get(from) ?? down.set(from, []).get(from)!).push(to);
      (up.get(to) ?? up.set(to, []).get(to)!).push(from);
    };
    for (const id of component) layers[rank.get(id)!].push({ id, real: true, height: bounds.get(id)!.height });
    for (const from of component) {
      for (const to of [...children.get(from)!].sort()) {
        const start = rank.get(from)!,
          end = rank.get(to)!;
        if (end <= start) {
          link(from, to);
          continue;
        }
        let previous = from;
        for (let column = start + 1; column < end; column += 1) {
          const slot = `${from}->${to}@${column}`;
          layers[column].push({ id: slot, real: false, height: PASS_THROUGH_HEIGHT });
          link(previous, slot);
          previous = slot;
        }
        link(previous, to);
      }
    }
    for (const layer of layers) layer.sort((a, b) => a.id.localeCompare(b.id));

    // Order each column by the mean position of its neighbours (crossing reduction).
    const index = new Map<string, number>();
    const reindex = () => layers.forEach((layer) => layer.forEach((slot, position) => index.set(slot.id, position)));
    reindex();
    for (let pass = 0; pass < 12; pass += 1) {
      const forward = pass % 2 === 0;
      for (const layer of forward ? layers : [...layers].reverse()) {
        const score = (slot: Slot) => {
          const neighbours = (forward ? up : down).get(slot.id) ?? [];
          return neighbours.length
            ? neighbours.reduce((sum, id) => sum + index.get(id)!, 0) / neighbours.length
            : index.get(slot.id)!;
        };
        layer.sort((a, b) => score(a) - score(b) || a.id.localeCompare(b.id));
        layer.forEach((slot, position) => index.set(slot.id, position));
      }
    }

    // Heights: stack, then pull each slot level with its neighbours.
    const top = new Map<string, number>();
    for (const layer of layers) {
      let y = 0;
      for (const slot of layer) {
        top.set(slot.id, y);
        y += slot.height + LAYOUT_ROW_GAP;
      }
    }
    const centre = (id: string, layer: Slot[]) => top.get(id)! + layer.find((slot) => slot.id === id)!.height / 2;
    const slotsById = new Map(layers.flatMap((layer) => layer.map((slot) => [slot.id, { slot, layer }] as const)));
    for (let pass = 0; pass < 10; pass += 1) {
      const forward = pass % 2 === 0;
      for (const layer of forward ? layers : [...layers].reverse()) {
        if (!layer.length) continue;
        const desired = layer.map((slot) => {
          const neighbours = [...(up.get(slot.id) ?? []), ...(down.get(slot.id) ?? [])];
          if (!neighbours.length) return top.get(slot.id)!;
          const mean =
            neighbours.reduce((sum, id) => sum + centre(id, slotsById.get(id)!.layer), 0) / neighbours.length;
          return mean - slot.height / 2;
        });
        // Keep order and spacing: place top-down at or below the desired
        // height, then shift the column so it sits around its desired mean.
        let floor = -Infinity;
        const placed = layer.map((slot, position) => {
          const y = Math.max(desired[position], floor);
          floor = y + slot.height + LAYOUT_ROW_GAP;
          return y;
        });
        const shift = (desired.reduce((a, b) => a + b, 0) - placed.reduce((a, b) => a + b, 0)) / layer.length;
        layer.forEach((slot, position) => top.set(slot.id, placed[position] + shift));
      }
    }
    // Normalise the band to start at bandTop and record every unit's target.
    const all = layers.flat();
    const minTop = Math.min(...all.map((slot) => top.get(slot.id)!));
    const maxBottom = Math.max(...all.map((slot) => top.get(slot.id)! + slot.height));
    for (const slot of all) {
      if (!slot.real) continue;
      const unitBounds = bounds.get(slot.id)!;
      const locked = members.get(slot.id)!.some((item) => item.locked);
      targets.set(
        slot.id,
        locked
          ? { x: unitBounds.minX, y: unitBounds.minY }
          : { x: columnX[rank.get(slot.id)!], y: Math.round(bandTop + top.get(slot.id)! - minTop) },
      );
    }
    bandTop += maxBottom - minTop + COMPONENT_GAP;
  }
  // Locked frames and their contents stay where the user put them. Move any
  // arranged unit that would land on one (or on another moved unit) clear.
  const overlap = (a: UnitBounds, b: UnitBounds) =>
    a.minX < b.minX + b.width && a.minX + a.width > b.minX && a.minY < b.minY + b.height && a.minY + a.height > b.minY;
  const isLocked = (unitId: string) => members.get(unitId)!.some((item) => item.locked);
  const rectAt = (unitId: string, point: { x: number; y: number }): UnitBounds => ({
    minX: point.x,
    minY: point.y,
    width: bounds.get(unitId)!.width,
    height: bounds.get(unitId)!.height,
  });
  const placed: UnitBounds[] = unitIds.filter(isLocked).map((unitId) => rectAt(unitId, targets.get(unitId)!));
  const movableIds = unitIds
    .filter((unitId) => !isLocked(unitId))
    .sort(
      (a, b) => targets.get(a)!.x - targets.get(b)!.x || targets.get(a)!.y - targets.get(b)!.y || a.localeCompare(b),
    );
  for (const unitId of movableIds) {
    const unitBounds = bounds.get(unitId)!;
    let point = targets.get(unitId)!;
    for (let attempt = 0; attempt < 64; attempt += 1) {
      const blocker = placed.find((other) => overlap(rectAt(unitId, point), other));
      if (!blocker) break;
      const candidates = [
        { x: blocker.minX + blocker.width + LAYOUT_COLUMN_GAP, y: point.y },
        { x: point.x, y: blocker.minY + blocker.height + LAYOUT_ROW_GAP },
        { x: blocker.minX - LAYOUT_COLUMN_GAP - unitBounds.width, y: point.y },
        { x: point.x, y: blocker.minY - LAYOUT_ROW_GAP - unitBounds.height },
      ];
      let best = candidates[0];
      let bestDistance = Infinity;
      let bestClear = false;
      for (const candidate of candidates) {
        const distance = Math.abs(candidate.x - point.x) + Math.abs(candidate.y - point.y);
        const clear = !placed.some((other) => overlap(rectAt(unitId, candidate), other));
        if ((clear && (!bestClear || distance < bestDistance)) || (!clear && !bestClear && distance < bestDistance)) {
          best = candidate;
          bestDistance = distance;
          bestClear = clear;
        }
      }
      point = best;
    }
    if (placed.some((other) => overlap(rectAt(unitId, point), other))) {
      point = {
        x: point.x,
        y: Math.max(...placed.map((other) => other.minY + other.height)) + LAYOUT_ROW_GAP,
      };
    }
    targets.set(unitId, point);
    placed.push(rectAt(unitId, point));
  }
  const restoreOriginal = (): ArrangeResult => {
    const originalPositions: LayoutPositions = {};
    for (const node of session.nodes) {
      const position = own(positions, node.id) ?? { x: 0, y: 0 };
      originalPositions[node.id] = { x: position.x, y: position.y };
    }
    const originalGroups: LayoutPositions = {};
    for (const group of groups) originalGroups[group.id] = { x: group.x, y: group.y };
    return { positions: originalPositions, groups: originalGroups };
  };
  const unitPoint = (item: UnitItem, unitId: string) => {
    const unitBounds = bounds.get(unitId)!;
    const target = targets.get(unitId)!;
    return {
      x: item.x + target.x - unitBounds.minX,
      y: item.y + target.y - unitBounds.minY,
    };
  };
  const pointsWithinBounds = (unitIdsToCheck: string[]) =>
    unitIdsToCheck.every((unitId) =>
      members.get(unitId)!.every((item) => {
        const point = unitPoint(item, unitId);
        return (
          Math.abs(point.x) <= MAX_COORDINATE &&
          Number.isFinite(point.x) &&
          Math.abs(point.y) <= MAX_COORDINATE &&
          Number.isFinite(point.y)
        );
      }),
    );
  if (!pointsWithinBounds(unitIds)) {
    const lockedIds = new Set(unitIds.filter(isLocked));
    const movableIdsForBounds = unitIds.filter((unitId) => !lockedIds.has(unitId));
    if (!pointsWithinBounds([...lockedIds]) || movableIdsForBounds.length === 0) return restoreOriginal();
    const movablePoints = movableIdsForBounds.flatMap((unitId) =>
      members.get(unitId)!.map((item) => unitPoint(item, unitId)),
    );
    const minX = Math.min(...movablePoints.map((point) => point.x));
    const maxX = Math.max(...movablePoints.map((point) => point.x));
    const minY = Math.min(...movablePoints.map((point) => point.y));
    const maxY = Math.max(...movablePoints.map((point) => point.y));
    const lowDx = -MAX_COORDINATE - minX;
    const highDx = MAX_COORDINATE - maxX;
    const lowDy = -MAX_COORDINATE - minY;
    const highDy = MAX_COORDINATE - maxY;
    if (lowDx > highDx || lowDy > highDy) return restoreOriginal();
    const axisCandidates = (min: number, max: number, low: number, high: number) => {
      if (low > high) return [];
      const zeroAllowed = low <= 0 && 0 <= high;
      if (min >= -MAX_COORDINATE && max <= MAX_COORDINATE && zeroAllowed) return [0];
      const centered = Math.min(high, Math.max(low, Math.round(-(min + max) / 2)));
      return [...new Set([centered, ...(zeroAllowed ? [0] : []), low, high])];
    };
    const dxCandidates = axisCandidates(minX, maxX, lowDx, highDx);
    const dyCandidates = axisCandidates(minY, maxY, lowDy, highDy);
    if (!dxCandidates.length || !dyCandidates.length) return restoreOriginal();
    let chosen: { dx: number; dy: number } | null = null;
    if (lockedIds.size === 0) {
      chosen = { dx: dxCandidates[0], dy: dyCandidates[0] };
    } else {
      const lockedRects = [...lockedIds].map((unitId) => rectAt(unitId, targets.get(unitId)!));
      search: for (const dx of dxCandidates) {
        for (const dy of dyCandidates) {
          const clear = movableIdsForBounds.every((unitId) => {
            const target = targets.get(unitId)!;
            const rect = rectAt(unitId, { x: target.x + dx, y: target.y + dy });
            return !lockedRects.some((other) => overlap(rect, other));
          });
          if (clear) {
            chosen = { dx, dy };
            break search;
          }
        }
      }
    }
    if (!chosen) return restoreOriginal();
    for (const unitId of movableIdsForBounds) {
      const target = targets.get(unitId)!;
      target.x += chosen.dx;
      target.y += chosen.dy;
    }
    if (!pointsWithinBounds(unitIds)) return restoreOriginal();
  }
  const positionsResult: LayoutPositions = {};
  const groupsResult: LayoutPositions = {};
  for (const unitId of unitIds) {
    const unitItems = members.get(unitId)!;
    const unitBounds = bounds.get(unitId)!;
    const target = targets.get(unitId)!;
    const shiftX = target.x - unitBounds.minX;
    const shiftY = target.y - unitBounds.minY;
    for (const item of unitItems) {
      const next = { x: item.x + shiftX, y: item.y + shiftY };
      if (item.group) groupsResult[item.id] = next;
      else positionsResult[item.id] = next;
    }
  }
  return { positions: positionsResult, groups: groupsResult };
}
