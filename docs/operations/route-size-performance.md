# Route size and performance

How AudioRouter behaves as a route gets more tools. Measured on 2026-12-31.

**Released versions, including 0.0.42, allow 64 tools and 128 connections on a
route.** A limit of 256 tools and 512 connections is a proposal that has not
been released. The charts show what that change would and would not give.

## Summary

- **Audio depends on the tools, not only on their number.** With typical tools,
  the worst layout stayed within the 50 % safety target up to 192 tools, used
  73 % of the time available at 256, and ran over it at about 384, where some
  audio blocks finish late and dropouts are possible.
- **Heavy tools run out much sooner, even within today's limit.** 32 noise
  removal and pitch tools stayed within target. With 64, one long chain needed
  199 % of the time available for its slowest blocks, so dropouts are possible;
  other layouts used 82 % or more.
- **The editor is the slowest part.** At the 95th percentile, clicking a card
  took 63–95 ms at 64 tools and 247–410 ms at 256, against a 50 ms target.
- **Saving an edit is not a problem.** It stayed under 50 ms up to 512 tools,
  against a 200 ms target.

## Audio

![Audio processing time by route size](../plans/active/evidence/2026-12-31-graph-scale/audio.svg)

Share of one 2.67 ms audio block needed to process it, shown as best layout to
worst layout. Target: 50 % or less. The figure is the 99.9th percentile: 999 of
every 1,000 blocks were processed at least this fast. Above 100 % the slowest
blocks finish late, so dropouts are possible.

| Tools | Light tools | Typical tools | Heavy tools |
| --- | --- | --- | --- |
| 32 | 3–4 % | 3–10 % | 18–42 % |
| 64 | 5–9 % | 11–17 % | 82–199 % |
| 128 | 9–17 % | 25–31 % | over 100 % |
| 192 | 13–21 % | 40–49 % | over 100 % |
| 256 | 18–27 % | 60–73 % | over 100 % |
| 384 | 32–44 % | 97–102 % | over 100 % |
| 512 | 42–68 % | 118–129 % | over 100 % |

These are the middle values of three runs. Single runs went higher: the worst
at 192 typical tools reached 68 %.

A series stops being measured once it misses the whole block, so "over 100 %"
for heavy tools is where the run stopped, not a measured value. For the same
reason the typical-tool values above 100 % rest on fewer runs.

## Editor

![Editor click to repaint by route size](../plans/active/evidence/2026-12-31-graph-scale/editor.svg)

Time from clicking a card until the screen repaints (95th percentile). Target:
50 ms or less.

| Tools | About 1 connection per tool | About 2 connections per tool |
| --- | --- | --- |
| 32 | 52 ms | 48 ms |
| 64 | 63 ms | 95 ms |
| 128 | 154 ms | 170 ms |
| 192 | 177 ms | 270 ms |
| 256 | 247 ms | 410 ms |
| 384 | 496 ms | 853 ms |
| 512 | 644 ms | not measured |

Memory in the same test (private memory of the browser's renderer and GPU
processes) was 636 MiB at 64 tools and 939 MiB at 256 with one connection per
tool. The app's target is 400 MiB of working set. The two are different
measures, so this does not show whether the app meets it.

## Saving an edit

![Backend save time by route size](../plans/active/evidence/2026-12-31-graph-scale/control.svg)

95th percentile. Target: 200 ms or less.

| Tools | Check the change | Save it | Change one setting |
| --- | --- | --- | --- |
| 32 | 7 ms | 6 ms | 2 ms |
| 64 | 8 ms | 9 ms | 5 ms |
| 128 | 12 ms | 11 ms | 12 ms |
| 256 | 21 ms | 19 ms | 23 ms |
| 384 | 28 ms | 25 ms | 37 ms |
| 512 | 37 ms | 32 ms | 48 ms |

## How it was measured

- **PC:** Intel Core Ultra 9 285K, Windows 11, release builds. This is faster
  than most PCs, so expect worse on a typical one.
- **Audio:** three runs of 4,000 blocks (128 frames at 48 kHz) per case, on one
  thread. Four layouts: one long chain, eight parallel paths, eight inputs into
  Mixers, and about two connections per tool. For each layout the middle value
  of the runs is taken.
- **Tool mixes:**
  - Light: Gain, Volume, Meter.
  - Typical: Gain, Parametric EQ, Compressor, Meter, Gate, Delay, Limiter,
    Bass & Treble.
  - Heavy: Speech Denoise, Denoise, Spectral Gate, Pitch, Fun Voice Changer,
    Graphic EQ.
- **Editor:** one run, a production build of the interface in a desktop browser,
  with Gain and Mixer cards.
- **Saving:** one run of the backend with a real database.
- **Not measured:** playback dropouts (only processing time was timed), the
  packaged app on a large route, a slower PC, or editing while a large route
  plays.

Other limits stay as they are whatever the tool limit: 8 inputs and 8 outputs
per route, 8 inputs per Mixer, 16 tools on a Mixer input, 2 running routes,
8 plugins and 8 recorders.

## Data and rerunning

[Raw data, charts and a single-file report](../plans/active/evidence/2026-12-31-graph-scale/chart.html)
are in `docs/plans/active/evidence/2026-12-31-graph-scale/`.

To redraw from the saved data:

```
node tools/quality/graph-scale.mjs --chart docs/plans/active/evidence/2026-12-31-graph-scale
```

To measure again, close AudioRouter and run `node tools/quality/graph-scale.mjs`.
The sweeps stop at the product limits; the script's header says how to go
beyond them. The tables on this page are updated by hand.
