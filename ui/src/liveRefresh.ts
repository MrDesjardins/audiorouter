// How hard the editor works to show live audio, by route size (#260).
//
// The reporter's video (0.0.38, visible editor, 40+ cards) showed the WebView2
// renderer at 5-28% of the machine and memory cycling by hundreds of MB. Cost
// per tick grows with the number of cards and connections, so a large route
// is redrawn less often and animates fewer connection lights. Audio itself is
// untouched: only the picture is updated less often.

/** Refresh period for routes up to SMALL_ROUTE_NODES: 20 Hz, below the API's 30 Hz ceiling. */
export const LIVE_REFRESH_FAST_MS = 50;
/** Refresh period for larger routes: 10 Hz still reads as a live meter. */
export const LIVE_REFRESH_LARGE_MS = 100;
/** Routes with more nodes than this refresh at LIVE_REFRESH_LARGE_MS. */
export const SMALL_ROUTE_NODES = 24;

export function liveRefreshIntervalMs(nodeCount: number): number {
  return nodeCount > SMALL_ROUTE_NODES ? LIVE_REFRESH_LARGE_MS : LIVE_REFRESH_FAST_MS;
}

/**
 * How long a reading counts as fresh. A connection whose reading is older
 * shows as stale, so the window must outlast a few refreshes or every light
 * would blink between ticks on a slow refresh.
 */
export function liveFreshWindowMs(intervalMs: number): number {
  return Math.max(160, intervalMs * 3);
}

/** Connection lights (comets) animated at once, across the whole route. */
export const COMET_BUDGET = 48;

/**
 * Comets each connection may show, at most `maxPerEdge`. A comet is a small
 * element animated for as long as its connection is active; at 6 per
 * connection a 36-node route spent ~70% of the renderer's CPU on them.
 * Routes of up to 8 connections keep all 6; beyond COMET_BUDGET connections
 * the lights are off and the glow, gradient and meters still show the flow.
 */
export function cometsPerConnection(connectionCount: number, maxPerEdge: number): number {
  if (connectionCount <= 0) return maxPerEdge;
  return Math.min(maxPerEdge, Math.floor(COMET_BUDGET / connectionCount));
}
