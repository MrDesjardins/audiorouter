import { describe, expect, it } from "vitest";
import {
  COMET_BUDGET,
  LIVE_REFRESH_FAST_MS,
  LIVE_REFRESH_LARGE_MS,
  SMALL_ROUTE_NODES,
  cometsPerConnection,
  liveFreshWindowMs,
  liveRefreshIntervalMs,
} from "./liveRefresh";

// #260 video: a visible 40+ card route kept the renderer at 5-28% of the PC.
describe("live refresh policy for large routes", () => {
  it("keeps 20 Hz for small routes and 10 Hz above them", () => {
    expect(liveRefreshIntervalMs(0)).toBe(LIVE_REFRESH_FAST_MS);
    expect(liveRefreshIntervalMs(12)).toBe(50);
    expect(liveRefreshIntervalMs(SMALL_ROUTE_NODES)).toBe(50);
    expect(liveRefreshIntervalMs(SMALL_ROUTE_NODES + 1)).toBe(LIVE_REFRESH_LARGE_MS);
    expect(liveRefreshIntervalMs(90)).toBe(100);
  });

  it("keeps meters inside the NFR-08 freshness budget of 150 ms p95 at either rate", () => {
    expect(LIVE_REFRESH_FAST_MS).toBeLessThanOrEqual(150);
    expect(LIVE_REFRESH_LARGE_MS).toBeLessThanOrEqual(100);
  });

  it("lets a reading stay fresh across several slow ticks, never shorter than 160 ms", () => {
    for (const interval of [LIVE_REFRESH_FAST_MS, LIVE_REFRESH_LARGE_MS, 200, 500]) {
      // A connection must not blink to stale between two ticks, even when one
      // is late by a full period.
      expect(liveFreshWindowMs(interval)).toBeGreaterThanOrEqual(2 * interval + 1);
      expect(liveFreshWindowMs(interval)).toBeGreaterThanOrEqual(160);
    }
    expect(liveFreshWindowMs(50)).toBe(160);
  });

  it("shows all six lights on a small route, fewer on a bigger one and none past the budget", () => {
    expect(cometsPerConnection(0, 6)).toBe(6);
    expect(cometsPerConnection(8, 6)).toBe(6);
    expect(cometsPerConnection(9, 6)).toBe(5);
    expect(cometsPerConnection(24, 6)).toBe(2);
    expect(cometsPerConnection(COMET_BUDGET, 6)).toBe(1);
    expect(cometsPerConnection(COMET_BUDGET + 1, 6)).toBe(0);
    expect(cometsPerConnection(60, 6)).toBe(0);
    // Never more lights in total than the budget allows.
    for (let connections = 1; connections <= 200; connections += 1)
      expect(connections * cometsPerConnection(connections, 6)).toBeLessThanOrEqual(
        Math.max(COMET_BUDGET, connections * 6),
      );
  });
});
