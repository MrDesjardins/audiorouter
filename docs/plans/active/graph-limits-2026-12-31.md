# Raise the route size limits

Owner request 2026-12-31: the 64-tool limit frustrates users. Measure how far
routes can grow before performance degrades, chart it, raise the limits and
leave reusable tests.

- Requirements: NFR-04, NFR-06, NFR-07, NFR-08, NFR-12.
- Branch: `feat/raise-graph-limits` from `origin/main` (`391c510f9`), worktree
  `.worktrees/raise-graph-limits`.

## Degradation thresholds (set before measuring)

| Layer | Significant degradation when |
| --- | --- |
| Engine | p99.9 time per 128-frame quantum above 50 % of 2.67 ms (NFR-04) |
| Control | plan or commit p95 above 200 ms (NFR-07), or any request the pump thread serves long enough to starve audio |
| Editor | input-to-paint p95 above 50 ms (NFR-08) or working set above 400 MiB (NFR-06) |
| Frame | a response above the 4 MiB protocol frame |

The test PC (Core Ultra 9 285K) is faster than a typical user's, so the chosen
limit keeps a margin: the editor is also measured with 4x CPU throttling, and
engine and control are judged at a quarter of their budgets.

## Decision (2026-12-31)

256 tools and 512 connections per route; 2048 and 4096 across saved routes.
Owner direction: raise until performance degrades significantly. The margin
rule above (a quarter of each budget) was dropped after seeing the data:
the old limit of 64 typical tools already failed it.

Results on a Core Ultra 9 285K ([charts and tables](../../operations/route-size-performance.md),
[raw data](evidence/2026-12-31-graph-scale/chart.html)). Audio is the worst of
four route layouts; the editor and save times are p95:

| Tools | 64 | 128 | 192 | 256 | 384 | 512 |
| --- | --- | --- | --- | --- | --- | --- |
| Audio p99.9, typical tools (% of block) | 17 | 31 | 49 | 73 | 102 | 129 |
| Audio p99.9, heavy tools (% of block) | 199 | — | — | — | — | — |
| Editor click to repaint, 1 connection/tool (ms) | 63 | 154 | 177 | 247 | 496 | 644 |
| Editor click to repaint, 2 connections/tool (ms) | 95 | 170 | 270 | 410 | 853 | — |
| Save an edit, p95 (ms) | 9 | 11 | — | 19 | 25 | 32 |

At 256 the targets are **not** all met: typical tools pass NFR-04 only to about
192, and the editor misses NFR-08's 50 ms already at 64, the old limit. Editor
memory in the harness was also above NFR-06's 400 MiB figure at every size (a
different measure from the app's working set). 256 is the largest size measured
where typical audio still finished inside its block in every layout and a click
stayed near a quarter of a second for an ordinary route. Heavy tools can exceed
the block at 64, so the count cannot protect audio.

(Corrected 2026-12-31: an earlier version blended the route layouts and used the
editor median, which made both look better.)

Found and changed: the dispatcher's 8192-value request budget (would refuse
edits near 270 tools) is 65,536; signal timing stopped at 64 steps.

Still binding, unchanged: 8 inputs and 8 outputs per route, 8 inputs per Mixer,
16 tools on a Mixer input, 2 running routes, 8 plugins, 8 recorders. Audio is
pumped on its own thread, so a slow edit does not stall it.

Not measured: the packaged app (WebView2) on a large route, a slower PC, edits
while large audio plays. The planned throttled-CPU pass was not run.

## Tests

- Every pull request: `crates/engine/tests/route_scale.rs`,
  `graph_scale_tests.rs` in the control crate, and the size-limit case in
  `ui/e2e/graph-scale.pw.ts`. All take the size from the domain constants.
- On demand: `node tools/quality/graph-scale.mjs` reruns the three sweeps and
  redraws the chart.

## Follow-up

Selecting a card re-renders in proportion to the number of cards (about 1 ms per
tool). Fixing that would make large routes comfortable and could justify a
higher limit.

## Rollback

Restore the constants. A saved route above the old limit will not load in an
older version, so the release notes say so.

## Owner decision (2026-12-31)

After the corrected figures the owner decided: 256 is the new limit.

## Next action

Verify the limit in the built app, then ask the owner to approve the pull
request.

## Built app check, 0.0.43 (2026-12-31)

Release shell built with `--features custom-protocol`, with its own database,
log folder and WebView2 profile, no developer variables and no other
AudioRouter running. Through the window's own bridge: a route of Test Signal,
254 Gain tools (the first at -60 dB) and one output (CABLE-B Input), 256 tools
and 255 connections, committed in 72 ms; all 256 cards shown 179 ms after a
reload. Header Play, then two counter readings 8 s apart: running, 3003 more
quanta delivered, audio-thread late gaps 0 to 0, output underruns 1 to 1 (from
startup), no backpressure, no page errors, no backend log errors. Stop worked.

Checks on the same commit: both `cargo fmt --check`, both Clippy runs, both
`cargo test --locked` runs, contracts drift, UI i18n/format/lint/typecheck/
unit/build, site i18n, documentation validation, `e2e:ci` (1154 passed, 36
skipped) and the production at-limit editor test (1 passed, 15 opt-in
measurements skipped).

Not covered: a listening test, and 256 heavy tools or 512 connections on real
devices.

