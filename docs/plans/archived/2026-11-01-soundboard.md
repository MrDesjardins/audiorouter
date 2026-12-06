# Soundboard tool and sound library — execution record (2026-10-29 to 2026-10-31)

**Archived 2026-11-01 (owner: "sound board is done").** The tool, its API,
MCP, Stream Deck Sound key, the 105-sound bundled library, the picker, file
drops and the guide pages shipped in the published
[v0.0.26 prerelease](https://github.com/MrDesjardins/audiorouter/releases/tag/v0.0.26)
([release record](2026-10-31-release-0.0.26.md)). The plan below is kept
verbatim; its evidence files stay in `../active/evidence/`.

Known limitations still open (not waived; tracked in the
[active plan](../active/current.md#open-owner-gates)): native Explorer drop
into the installed exe, the live audio continuity run with a Soundboard,
a fresh-install run of the installer, an attended Stream Deck test of the
Sound key modes, and a listening review of every library sound. A set
picker is not built: set-only slots play, but sets are assigned through
saved graphs or the API. Rollback: revert the Soundboard commits; no
migration. Review follow-ups for the Soundboard (P2-8, per-session memory
budget) are in the [code-review plan](../active/code-review-fixes.md).

---

# Active plan: Soundboard tool and sound library (2026-10-29)

Owner request, 2026-10-29: build a Soundboard tool (nine sounds, canvas buttons,
Stream Deck trigger through the API) with a library of about a hundred free short
sounds, a searchable picker, and the user's own sounds. "I want you to start."

- Specification and behavior: [Soundboard tool](2026-12-05-soundboard-tool.md)
  and [Soundboard sound library](2026-12-05-soundboard-sound-library.md). Those
  documents stay the detailed source; this plan tracks execution.
- Authorized: the tool, its API, UI, Stream Deck action, the bundled sound
  library and picker, and website guide pages for the tool.
- Not authorized: in-app global keyboard shortcuts (step 2 of the key-binding
  section), a ready-made Stream Deck profile, a downloadable sound pack, streaming
  of long files, attribution-licensed sounds. Each needs a separate decision.
- No pull request is opened without the owner's approval (AGENTS.md).

## Owner decisions (2026-10-29)

1. Built-in sounds are CC0, public domain or original sounds made for AudioRouter
   only. No attribution licenses in version one.
2. The library is bundled in the installer. No download and no network access.
3. User sounds: 120 seconds per slot and a total decoded budget for the board,
   shown at upload. No streaming of longer files in version one.

## Requirement IDs

SND-01 to SND-14 (proposed in the Soundboard tool plan; added to `docs/spec/`
in task 1). Touches UI-17, UI-20, UI-11, API/CLI/MCP parity and the audio
callback rules.

## Prerequisites and constraints

- Compile-heavy work (Rust builds, test suites, Playwright) waits while the
  owner's virtual cable VM session is running, because host load causes false
  audio-loss failures in the VM. Documentation, scripts and sourcing can proceed.
- A Freesound API key (free; see "Getting Freesound access" in the library plan) is needed only if Freesound is used for sourcing;
  Kenney, OpenGameArt, Wikimedia and generated sounds need nothing from the owner.
- Windows evidence is required for audio continuity, installer contents and the
  fresh-install run. Stream Deck hardware is required for the attended key test.

## Ordered tasks

1. Spec: add SND requirements, the tool catalog entry, API methods, the tool guide
   requirement and a decision record. Update the future plans to point here.
2. Sourcing and format spike (no Rust build): build the target list, collect and
   record candidates, write the generator for original sounds, compare WAV, MP3
   and FLAC for size and clean starts, choose normalization numbers by listening.
3. Domain: `NodeKind::Soundboard`, slot parameters, validation, `API_METHODS`.
4. Engine: prepared stage, voices, lock-free command queue, mixing and limiter;
   add to the tool-combination suite.
5. Control plane, API, CLI, MCP, HTTP; regenerate the website API catalog.
6. Library: manifest, checks in CI, installer resource folder, notices file,
   `soundLibrary.list` and preview read.
7. UI: card buttons, Properties editor, picker; three-theme screenshots and
   layout-shift sampling.
8. Stream Deck action and its tests.
9. Website: tool guide page and the Stream Deck page.
10. Qualification: audio continuity, fresh-install run, installer check, attended
    Stream Deck test, owner listening review.

## Validation matrix

See the validation tables in the two linked plans. Record each result here with
command, environment, result and evidence path as it is run.

## Risks

See the linked plans. Additional execution risks: a long implementation spanning
engine, UI, API and plugin must be kept in reviewable commits (one task each), and
the library licensing record must be complete before any sound is committed.

## Rollback

Each task is a separate commit on `feature/soundboard`. Reverting the branch
removes the tool, the API methods, the library and the pages. A saved session
containing a Soundboard needs the placeholder decision from the Soundboard plan
before release.

## Progress

- 2026-10-29: owner decisions recorded; plan promoted from `future/`. No code yet.
- 2026-10-29: library target changed to up to about 100 (about 80 is fine) with many
  variations of favorites (fart 10 to 12, claps, ta-da); Bodily humor category and
  content rules added; Freesound access steps written.

- 2026-10-29 sourcing, first pass (no key, host-light):
  - Wikimedia Commons API (CC0/public-domain, 6 s or less): mostly spoken-word
    recordings; usable hits are a few doorbells and two roosters. Secondary source.
  - OpenGameArt (CC0 sound-effect filter): almost nothing for fart, clap, applause
    or air horn; some fanfare and laugh packs to inspect. Secondary source.
  - kenney.nl returns 403 to scripted downloads; the packs need a manual download
    by the owner (not circumvented). Freesound needs the owner's API key.
  - `tools/soundboard/generate-original.mjs`: 33 original sounds (9 fart variations,
    3 ta-da, 3 air horns, rimshot, sad horn, buzzer, doorbell, coin, etc.), seeded and
    byte-identical across runs, all at most 3.3 s. Unreviewed by ear. Level check:
    peak is matched at -3 dBFS but average level varies from about -4 to -19 dB, so
    the library needs RMS or loudness matching as well as a peak ceiling.
- 2026-10-29 gap review added to the Soundboard plan: v1 additions per-slot level,
  play modes (loop, toggle, hold), random-variant slots, progress on the button,
  drag and drop, recently used, trigger cooldown (SND-15 to SND-20; owner to confirm).

- 2026-10-29 sourcing closed for now (owner: add more later). The library is
  committed: `resources/sound-library/` holds 105 sounds as mono 44.1 kHz FLAC with
  `library.json` (source, author, URL, license, SHA-256 each) and `NOTICES.md` (7.8 MB;
  hashes verified). Format spike result for 105 sounds: WAV 14.4 MB, FLAC 7.7 MB,
  MP3 2.7 MB with a 25 ms encoder start delay. Decision: FLAC, which needs the
  decoder's `flac` feature (to enable and verify in task 4). The picks, license
  evidence and tools are in `tools/soundboard/` (see its README); the raw sources are
  backed up at `C:\audiorouter-assets\sound-sourcing`.
- 2026-10-29 build start: Rust builds wait for the owner's VM session to finish
  (VM `AR-DriverTest` was still running); code is written first.

- 2026-10-28 code written, NOT yet compiled or tested (the owner's VM pool run was
  still in progress, so no cargo, tsc, vitest or Playwright ran on the host):
  - Domain: `NodeKind::Soundboard` (37 kinds), slot parameters `slotNMediaId`,
    `FileName`, `Caption`, `GainDb` (-24 to +6), `Mode` (once, loop, toggle, hold),
    `Set` (a category id or up to 8 sound refs), bounded validation and a unit test;
    API methods `soundboard.trigger`, `soundboard.stop`, `soundboard.status`,
    `soundLibrary.list`, `soundLibrary.read`.
  - Engine: `crates/engine/src/soundboard.rs` (16 voices, bounded command queue,
    5 ms stop fade, 50 ms trigger gap, random sets that never repeat, soft limiter) with
    unit tests; symphonia `flac` feature added (Cargo.lock will change on first build).
  - Control: `soundboard.rs` (API), `sound_library.rs` (manifest, SHA-256 check,
    base64 read, decoded-budget loading of `lib:` and user sounds).
  - UI: canvas card, Properties editor, picker, live status store, API client,
    Stream Deck Sound action and inspector, website guide, API catalog, Stream Deck page,
    spec UI-25.
  - Known gaps: a library category in `slotNSet` is accepted but not yet expanded (lists
    work); drag and drop (SND-19) is not built; the installer does not yet copy
    `resources/sound-library` next to the program; `tool_combinations.rs` and an
    engine route test for Soundboard are not written; no jsdom tests for the new UI.

- 2026-10-29 first compile and static checks (host, `-j2`, VM idle; the pool run had
  passed). The scripted patches had duplicated lines in `simple.rs`, `audio_media.rs`,
  `native_dispatch.rs`, `native_paths.rs`, `status.rs` and `App.tsx`; every one was a
  compile error and is fixed (commits 660b83dd and the UI fix after it). Also fixed: the
  registry and API array lengths (37, 136), a `json!` repeat, an unused import, a missing
  `soundboard` key in `draft.test.ts`.
  Results: `cargo fmt` both workspaces clean; `cargo clippy --workspace --all-targets
  --all-features -D warnings` clean; same for `src-tauri`; domain 78, engine lib 172,
  control 299 and `tool_combinations` 4 tests pass; `ui` typecheck:all, lint and prettier
  clean, vitest 743/743; `tools/streamdeck` typecheck clean, 27 tests pass;
  `site/check-guides.mjs` passes. Not run: Playwright, any live audio, the installer.
  `tool_combinations.rs` `TOOLS` lists processors only, so a source needs no entry.
  The installer resource list now includes `sound-library` in both release configs; the
  built installer has not been inspected.

- 2026-10-29 owner attended test of the built exe and Stream Deck plugin found five
  defects, each fixed with a regression test that fails without the fix:
  1. A Mixer route containing a Soundboard was refused (`connected_mixers.rs` kept its
     own source list): `source_combinations.rs` now compiles and runs every source kind
     alone, in a fan-out, in every Mixer pair and in every connected-Mixer triple, and
     classifies `NodeKind` with an exhaustive `match`.
  2. Microphone + Soundboard in a Mixer went to the single-endpoint chain, which mixes
     only a Test Signal with one input (`UnsupportedTopology`): `needsNativePaths` now
     sends an Audio File or Soundboard that shares a route to the multi-path worker
     (`draft.test.ts`).
  3. A missing device gave a message but no mark: the nodes Play needs now get a red
     dashed outline and a "Choose a device" tag.
  4. The Stream Deck Sound key's `mode` was rejected as an unknown parameter by the
     allowlist in `authorization.rs`; a test now walks every method's schema against the
     allowlist (it also found `devices.list includeInactive` and `nativeBridges.prepare
     leaseMs`), and a dispatcher test sends every documented Soundboard parameter.
  5. Stream Deck: per-key behavior (slot setting, once, loop until pressed again, hold),
     a key name, and slot names in the inspector; `sound-settings.ts` holds the logic
     and `test/sound.test.ts` tests it. A slot's Loop now stops on the next press.
  Process finding: the owner reported that these were handed over untested. AGENTS.md
  now has a "Done means exercised" rule.
  Pre-PR checks (host, 2026-10-29): `cargo fmt` both workspaces clean; Clippy
  `-D warnings` clean for the workspace and `src-tauri`; `cargo test --workspace` and
  `src-tauri` pass; UI format, lint, typecheck:all and 749 vitest tests pass; Stream
  Deck typecheck and 33 tests pass; `site/check-guides.mjs` passes. Attended by the
  owner: Play on Mixer routes, the Sound key (slot setting, mode choices after the fix
  not yet re-confirmed by the owner). Not run: Playwright, the continuity harness, a
  fresh-install run of the installer, the three-theme screenshots, listening review of
  every library sound.

## Next action

### 2026-10-30: Soundboard / Mixer 4 investigation

Owner reports both Play controls produce no Cable-A audio. Requirements GRAPH-12,
GRAPH-15 and UI-25/SND trigger parity. Working tree was initially clean. Read the
live database through read-only SQLite and retained a private session copy in
ignored `target/soundboard-owner-session.json`; revision 156 wires Soundboard 1
and the processed mic into Mixer 4, then Cable-A. No saved route was changed.
Windows live RPC accepted slot 1 and 3 triggers; slot 3 reported playing/progress,
Mixer 4 and Cable-A reported identical peaks (-24.41 dBFS on the first sample),
while Soundboard 1 incorrectly reported -120 dBFS. This establishes app-side
delivery, not receipt or audibility in Discord/Siege or the cable capture device.

Cause of the confirmed meter defect: generated inputs use silent pacing packets,
and the input meter observed those rather than the rendered Soundboard block.
Fix both connected output-cache and ordinary input-chain paths to observe the
rendered board. Regression extends the connected-Mixer test to trigger and
assert nonzero output and source meter. A separate opt-in private-session test
loads the three actual bundled FLACs and renders 100 quanta to Cable-A; it passed
on Windows with the saved revision before the meter fix, proving the wiring
already delivers the sound. Existing combination tests previously asserted only
finite outputs, so did not establish audible generator output.

Validation: focused engine trigger/render/meter test passes on Windows. Next:
run source/tool combinations, saved-route regression and format/Clippy; inspect
diff. Remaining investigation: Windows cable capture/receiving app audibility.
No replacement executable is handed over yet. Rollback: revert only these meter
and regression changes; no migration, device change or driver work.

Local validation completed on Windows: focused trigger/render/meter test (1),
source combinations (4), tool combinations (4, including allocation check),
opt-in saved-route test (1) all pass. `cargo clippy -p audiorouter-engine
--all-targets -- -D warnings`, `cargo fmt --all -- --check`, and `git diff --check`
pass. Live RPC slot 3 showed playing/progress and matching Mixer 4/Cable-A
levels while the Soundboard meter stayed silent, confirming the meter defect
in the running 0.0.25 executable. User asked which receiving app is being used;
await that clarification before attributing downstream silence. An unrelated
concurrent edit appeared in `ui/src/styles.css`; preserved unchanged by this task.

Owner clarification: microphone audio works; Soundboard -> Mixer 4 has no flow
animation while Mixer 4 -> Cable-A animates. Confirmed UI data path:
`edgeMeterDb` in `ui/src/SessionFlowCanvas.tsx` prefers the source node's RMS;
`edgeSignalForConnection` marks values at or below -60 dB silent. The erroneous
-120 dB Soundboard source meter therefore suppresses exactly the reported edge
animation. The backend meter correction supplies this same UI data path; no UI
animation change is needed. Visual confirmation in a rebuilt shell remains open.

Owner requests rebuild and complete regression coverage. Extend source combinations
to press Soundboard Play and require nonzero output and source meter in single,
fan-out, every source pair and every connected-Mixer triple. Add UI edge-state
coverage for idle board/live Mixer, active board/live Mixer and return to idle.
Run focused regression with meter fix removed to qualify failure, restore fix,
then workspace/shell checks, UI checks and fresh embedded-UI release build.
Stage a separate local folder with matching sidecars/library; preserve the running
app and unrelated stylesheet edits. Rollback is the existing local-test executable.

Rebuild/regression results (2026-10-30, Windows, Rust 1.96.0, Node 22.22.3):

- Qualified the regression by temporarily removing rendered-meter observations:
  source-combination tests failed in single, pair and connected-Mixer layouts
  with `Soundboard meter measured silence`. Restored the fix and all pass.
  Added exact observed-frame counts, which caught double counting in the first
  correction; pacing packets are now excluded from this meter. No allocations,
  locks or Arc clones were added to the processing path.
- `cargo test --workspace --locked` passed (explicit hardware/private fixtures
  remain ignored). After the final frame-count correction, engine lib tests
  passed 176/1 ignored, source combinations 4/4, tool combinations 4/4 and
  the explicit saved revision 156 FLAC playback/meter test 1/1 passed.
- Shell tests passed 85/4 ignored. Workspace and shell Clippy with all targets,
  all features and `-D warnings` passed. Both rustfmt check commands and
  `git diff --check` passed.
- UI full suite passed 758 tests/83 files, including both actual Play controls
  through their controller (already running and start-before-trigger), and the
  source-specific edge animation state. Typecheck:all, lint and format:check pass.
- Edge `soundboard-flow.pw.ts`: 3/3 pass, dark/light/high-contrast, idle -> active
  -> idle source meter with an independently active Mixer/output, unchanged card
  bounds. Inspected all screenshots in
  `target/soundboard-flow-evidence/`. This uses simulated telemetry, while the
  engine regressions render actual PCM. Initial harness attempts hit a shared
  port, a type annotation error and a decoration-matching selector; corrected
  them, used private port 4197, and reran successfully. No shared server stopped.
- `npm.cmd run build` refreshed `ui/dist`. The optimized custom-protocol shell
  linked successfully, but Cargo's final copy to `src-tauri/target/release/`
  was blocked by the owner's running executable. Copied the freshly linked
  `release/deps/audiorouter_shell.exe` to the isolated staging folder and verified
  identical SHA-256. Its 23:36:36 timestamp is newer than the final engine source
  (23:33:56) and embedded UI (23:33:26). CLI/plugin worker were rebuilt in release;
  unchanged native VST3/tunnel runtimes and the current sound library are staged.
- Build: `target/local-test-soundboard-meter-20261030/audiorouter-shell.exe`,
  version 0.0.24 (current checkout version, not a new release). Checksums are in
  that folder's `checksums.json`. Shell SHA-256:
  `EEA1CE9403BB689318FB4A36095EFEDCD11D9F04AE2D9E035F3F691407CBCECE`.
- Ran that exact staged shell at Medium/non-admin integrity against a private
  real backend, disposable database and WebView2 profile. Soundboard canvas and
  Play button loaded through the embedded assets/native bridge, zero observed
  page errors. Evidence: `target/soundboard-shell-smoke-1793428692889/result.json`
  and `rebuilt-shell.png`; token report `target/soundboard-smoke-token.json`.
  Initial probe looked for DevToolsActivePort one directory too high; corrected
  it to WebView2's EBWebView directory and reran. Owned test processes cleaned up.
  No devices opened, user session changed, or running owner app stopped.
- Tooling notices: Vite warns about a 621 kB application chunk; splitting it is
  outside this meter correction. Edge development harness emitted React Flow's
  attribution notice, and inherited NO_COLOR/FORCE_COLOR produced a runner
  notice; no attribution or colour configuration was changed. Node SQLite used
  only for read-only diagnosis/disposable smoke setup reports experimental API.

The staged build was handed to the owner for the saved-route check. No installer,
release or full browser suite is claimed. Remaining broader Soundboard feature
qualifications follow below.

Owner acceptance (2026-10-30): "Working, please commit in the appropriate branch
and open a PR." The owner confirmed the rebuilt fix and explicitly authorized
opening its PR. Branch `fix/soundboard-source-meter` starts at current main
(`b33fa54b`), including the already merged 0.0.25 release. Revalidate on that base,
commit only the engine/meter tests, UI regressions and this plan; exclude the
concurrent `ui/src/styles.css` edit. Next action: hosted Windows CI and human
review after opening the approved PR. No release or installer is authorized by
this acceptance.

Pre-PR revalidation on the updated 0.0.25 base passed: full workspace and shell
tests, both all-target/all-feature Clippy runs with warnings denied, both Rust
format/check runs, UI format/lint/typecheck and all 758 tests. Documentation
acceptance passed (213 Markdown files, 1,141 links), and the complete staged diff
was inspected. Reproducible logs are in `target/soundboard-pr-*.log`; the earlier
three-theme Edge, private-session audio and rebuilt-shell evidence remains above.

### 2026-10-30: consolidate remaining Soundboard work into PR 94

Owner explicitly requests all Soundboard work reported by the "Prepare Changes
for Branch and PR" thread in PR 94. Read that thread's messages and activity:
it audited this same shared working tree and made no changes. Eight of its nine
reported paths are already committed in `51a2344d`; the sole excluded path is
`ui/src/styles.css`, whose pending diff changes only Soundboard Properties row
spacing/padding and range height/margin. This request authorizes including that
previously excluded stylesheet change in the same branch/PR.

Retain the existing styling diff and extend the three-theme Edge regression to
open Properties, operate the level slider with Home/ArrowRight, and check that
all slot fields/buttons stay within the row. Dark, light and high-contrast pass
(3/3); inspected `soundboard-properties-*.png` beside the flow screenshots in
`target/soundboard-flow-evidence/`. UI format, lint and typecheck pass. Rollback:
revert this Properties styling/test follow-up without reverting the metering fix.
Production UI build and format:check also pass; documentation acceptance passes
213 Markdown files/1,141 links. The recorded 621 kB Vite bundle notice remains.
Commit this follow-up on `fix/soundboard-source-meter` and push to PR 94; its
combined nine-path diff accounts for every path in the other thread's audit.
Next action: hosted Windows CI and human review of the updated PR.

### 2026-10-31: review of `51a2344d` — generator meters, pre-tool level, private IDs

A code review of `51a2344d` found three defects. Requirements GRAPH-12, GRAPH-15,
UI-25 and the owner rule "every source works in every layout" (2026-10-29).

1. **(High) The meter fix covered Soundboard only.** `renders_soundboard_node`
   matched `ProcessingStage::Soundboard`, while all three compilers treat Test
   Signal, Audio File and Soundboard alike as generators. Reproduced by widening
   the `source_combinations` meter assertions to every generator kind (starting
   each through its real transport handle: Test Signal / Audio File `play`,
   Soundboard `trigger`): Test Signal failed `meter measured silence` in single,
   pair and connected-Mixer layouts; with Test Signal excluded, Audio File failed
   the same way. A Duck keyed on a generator saw two publishers on one level:
   the new in-crate test `a_generator_publishes_its_duck_level_once_per_quantum`
   counted 8 publications for 4 quanta without the fix (connected layout).
2. **(Medium) The meter read after the whole input chain.** New layout test
   `every_generator_meters_its_own_sound_before_the_next_tool` (generator → Mute
   in single, Mixer and connected-Mixer routes) failed for Soundboard → Mute →
   Mixer with source meter 0 before the fix.
3. **(Low)** `soundboard_saved_route.rs` hard-coded the owner's node IDs. It now
   documents the session source (`AUDIOROUTER_COMPILE_SESSION_JSON`, private copy
   in ignored `target/soundboard-owner-session.json`) and reads the IDs from
   `AUDIOROUTER_SOUNDBOARD_NODE_ID` / `AUDIOROUTER_SOUNDBOARD_OUTPUT_NODE_ID`,
   defaulting to `soundboard-1` / `voice-to-cable-a`.

Fix (engine only): one exhaustive classifier `renders_own_audio(NodeKind)` (no `_`
arm) replaces the three hand-kept `matches!` lists (Mixer entry, direct entry,
connected Mixers). `CompiledMixerFanoutGraph` records per input, at compile time,
an `InputMeterSource` (`Native`, `InputChain`, `OutputChain(i)`). For a generator,
`meter_snapshot_for_node` reads the chain's own `RuntimeGraph` meter (Test Signal's
`source.meter`, otherwise the generator stage's `stage_meters` entry, observed
before the next stage), and the silent input meter is neither observed nor linked
to the Duck level (the chain already publishes its generator stage). The
per-quantum `renders_soundboard_node` scans and the three post-chain `observe`
calls are removed; the callback now does one enum compare per input. No allocation
or lock was added. `MixTestSignal` belongs to the capture+signal linear graph and
is unaffected.

Validation (2026-10-31, Windows, Rust 1.96.0; owner allowed the builds while the
app ran): `cargo test -p audiorouter-engine` all pass (lib 177 + 1 ignored,
source combinations 5/5, tool combinations 4/4, deterministic audio 33, others);
the opt-in owner replay passed with the private session copy; workspace and
`src-tauri` Clippy `--all-targets --all-features -D warnings` clean; both rustfmt
checks clean. `cargo test -p audiorouter-control -p audiorouter-transport` passes
(control 301 + 11 ignored, transport 33), covering the dispatcher that serves node
telemetry. Follow-up for the owner, outside this change: the control plane's
source binding (`native_dispatch.rs` ~702, which has a `_ => continue` arm) and
the `native_paths.rs` ~397 check still name the three generator kinds by hand.
Not run: `cargo test --workspace`, the UI suites (no UI change), the
continuity harness, a rebuilt shell or a live check of the canvas animation for
Audio File / Test Signal. Rollback: revert this commit; the 51a2344d Soundboard
behaviour returns. Next action: owner review of the branch; no PR without approval.

### 2026-10-31: control-plane source bindings follow the engine classifier

Owner asked for the follow-up above (branch `fix/control-source-kinds`). The
multi-input binding in `native_dispatch.rs` ended in `_ => continue`, so a new
source kind would have been skipped silently and failed later as "no device or
application is chosen" — the Soundboard's first defect class. The engine's
exhaustive `renders_own_audio` is now public; the binding uses it in a guard arm,
and its `_` arm is replaced by an explicit list of every non-source kind, so a
new `NodeKind` stops the build there. `native_paths.rs` checks a `Generated`
binding with the same function instead of its own copy of the three kinds. No
behaviour change for existing kinds. Validation (Windows, Rust 1.96.0, `-j 4`
while the owner's app ran): `cargo test -p audiorouter-control -p
audiorouter-engine` all pass (control 301 + 11 ignored, engine lib 177 + 1
ignored, source combinations 5, tool combinations 4); workspace Clippy
`--all-targets --all-features -D warnings` and `cargo fmt --all -- --check`
clean. No new test: both prepare paths enumerate live endpoints first, and the
guarantee is by construction (one classifier, compile-time exhaustiveness). Not
run: a live multi-input Play with each generator. Still hand-kept, outside this
change: `is_chain_processor` in `crates/engine/src/lib.rs` (`matches!` list) and
two generator lists in `crates/engine/examples/tool_guide_property_render.rs`.
Rollback: revert the commit.

Remaining, in order: library category expansion for `slotNSet`; drag and drop (SND-19);
remaining editor/picker interactions beyond the now-covered Play controls;
inspect a built installer for `sound-library` (and `verify-artifacts.ps1` expectations);
three-theme screenshots with layout-shift sampling; live continuity, fresh-install and
attended Stream Deck qualification (task 10), which need the owner. The Stage A
`hardening` session still needs the owner to run it in the VM.

### 2026-10-31: Soundboard follow-ups (branch `feature/soundboard-followups`)

Owner request: finish the remaining Soundboard work in this order: category
sets, drag and drop, picker/editor coverage, three-theme screenshots with
layout-shift sampling, guide clips (including the 16 pending slot 2–9 Caption
and Level rows). Live continuity, fresh-install, attended Stream Deck and the
built-installer inspection stay owner-run. No PR without approval.
Requirements: SND-12, SND-13, SND-14, SND-17, SND-19, UI-17, UI-20, UI-25.

Decisions:

- **Category sets (SND-17, SND-14).** A string `slotNSet` names a library
  category. The control plane, which owns the library, expands it while it
  decodes the board's media: every manifest sound of that category, sorted by
  its stable `lib:` id (never manifest order), at most 64 sounds. Each decoded
  sound is also stored in the shared media map under a key built by one engine
  helper (`soundboard_category_media_key`), so every compiler path that already
  receives that map (single chain, Mixer fan-out, connected Mixers, native
  paths) sees the same expansion; `prepare_soundboard` is the only reader. The
  sounds count once against the 256 MB board budget. An unknown or empty
  category, or a library that is not installed, falls back to the slot's
  `MediaId` (empty slot when there is none), like a missing sound today: the
  route still starts and `soundboard.status` reports `loaded: false`.
- **A set wins over MediaId, so assigning a sound clears the set.** Choosing,
  changing or dropping a sound on a slot removes `slotNSet` (it was already a
  latent defect for list sets).
- **Set-only slots are real slots.** The canvas, Properties, `firstFreeSlot`
  and the Stream Deck slot list count a slot with a set and no MediaId; its
  label is the caption, else the file name, else "Random: <category>".
- **Drag and drop (SND-19).** A file dropped on a slot replaces that slot's
  sound (caption kept, as Change does); dropped elsewhere on the card or the
  Properties editor it fills the first free slot. Only drags whose
  `dataTransfer.types` include `Files` are intercepted, so dragging a tool
  from the library over a card still reaches the canvas. Before any upload:
  one file only, a free or target slot, no import already running, and the
  picker's checks (`audioUploadProblem`: WAV/MP3, 64 MiB); after decoding, the
  same 120 s limit (SND-13). The drop highlight is an outline only (UI-17).
  The shell already calls `disable_drag_drop_handler()`, so WebView2 delivers
  HTML5 file drops. **Reordering slots is not built: SND-19 does not ask for
  it** (owner may request it separately).
- **Picker (SND-12).** Search also matches the category title; the list is
  sorted by category, then title. Preview stays in the page's own audio
  context and never calls a route method.
- **Known gap, not built:** no UI chooses a set; category and list sets are
  reachable through the graph API (and saved sessions) only.
- **Guides.** The Parametric EQ "repeated family" branch was not on origin at
  start (re-check before guide work). Record one silent "Other buttons"
  configuration clip and map rows in `build-tool-guide-property-manifest.mjs`:
  slot 2–9 Caption rows to it; slot 2–9 Level rows to it and to the audible
  `soundboard-demo.mp4` (button 1 level, production engine). Refresh the
  overview tour because drag and drop adds a visible hint. Pass condition: no
  pending `soundboard.*` row; other tools' pending rows are outside this task.

Ordered tasks and checks:

1. Engine + control category expansion; engine test (sorted ids, random never
   repeats) and a dispatcher test (`nativePaths.prepare`, `session.start`,
   `soundboard.status` reports the category slot loaded; trigger plays) that
   fails without the fix. fmt, Clippy, engine/control tests, source/tool
   combination suites.
2. UI set-only slots, assign clears the set (jsdom regression), Stream Deck
   slot choices.
3. Drag and drop: shared import helper, controller, card and editor targets;
   jsdom (validation, target slot, busy, non-file drags ignored) and Edge
   Playwright (synthetic `DataTransfer` drop through the harness upload).
4. Picker and editor coverage: search, category filter and sort, preview
   without routing, Change/Delete, mode change (jsdom + Edge).
5. Three-theme Edge screenshots of card and Properties, layout shift sampled
   over several status polls (idle, playing with progress, idle).
6. Guide clips, manifest generator, generated pages, Firefox playback check.

Rollback: each task is its own commit; reverting restores the previous
behaviour (category sets silent again, no drop targets). No migration.
Not run here by design: live continuity, fresh install, attended Stream Deck,
installer inspection, a real Explorer drag into the built exe.

### Continuation checkpoint (2026-10-31)

Category expansion is committed as `5ba7b1ba`. The previous run stopped during
UI verification; preserve its uncommitted UI/Stream Deck changes. Recovered
the earlier approval to run builds. Current typecheck, lint and focused jsdom
checks pass (24 tests). Re-run the full UI suite and five Edge editor tests,
inspect three-theme screenshots, then commit the editor/drop changes.
The prior run qualified the layout regression: removing the fixed status-line
height made the dark-theme layout test fail; the stylesheet was restored.

Owner update: do not build the combined installer, open a PR or release. The
parent will integrate this branch with `docs/guide-parametric-eq-bands` at
`048d1444` and the control classifier fix `647646a7`, inspect installer library
contents and produce the manual-test build. Reuse the pushed guide-family
mechanism (supersedes the earlier guide fallback decision above). Finish guide
captures and Firefox verification here, push logical commits, and notify the
parent with exact commits/checks/gaps. No device/session changes are needed.

UI verification on Windows (Node 22.22.3): full Vitest 773/773 (84 files),
focused Soundboard 24/24, typecheck:all, lint and format pass. Stream Deck
35/35 tests and build/typecheck pass. Rollup removes two misplaced PURE
annotations in zod and reports its circular core/util import; those dependency
diagnostics remain, with no plugin dependency changes in this task.
Edge reports five editor tests passing: three themes with 24 stable bounds
samples each, file drops, picker preview/search/filter, removal and mode edit.
The runner has not exited after reporting the scenarios; investigate teardown
before calling the command passed. Inspected card and Properties screenshots
in `target/soundboard-editor-evidence/` in all three themes. Native Explorer
drop, hardware, continuity and packaged-shell checks remain unrun here.

### Follow-ups exercised and guide coverage closed (2026-10-31)

Commits: `5ba7b1ba` category expansion; `9023458e` file drops, set-only slots,
picker/editor interactions and layout correction; `faf259d5` merges the
owner-approved combined EQ guide base `048d1444`. Requirements exercised:
SND-12/13/14/17/19, UI-17/20/25. SND-19 specifies file drops, not reordering;
no reorder UI was added. No PR, release, final installer or manual-test exe.

Windows validation (Rust 1.96.0, Node 22.22.3):

- `cargo test -p audiorouter-engine -p audiorouter-control --locked` passes,
  including category expansion, the real dispatcher, deterministic audio,
  source combinations (5) and processor combinations (4). Explicit private
  session/hardware fixtures remain ignored; no device was opened for them.
- Workspace and shell Clippy, all targets/features, warnings denied: pass.
  Shell initially failed because this fresh worktree had no `ui/dist`;
  `npm.cmd --prefix ui run build` supplied it and shell Clippy then passed.
  Both Rust format checks pass. Vite reports its 625 kB application chunk;
  bundle splitting is outside this Soundboard change.
- UI full suite 773 tests/84 files; typecheck:all, format:check and lint pass.
  Stream Deck 35 tests/7 files and build/typecheck pass (dependency Rollup
  diagnostics described above). No attended deck test or plugin installation.
- Edge editor test command exits successfully, 5/5. The earlier run hung in
  managed webServer teardown after all scenarios; reusing a separately owned
  Vite server gives a clean exit. Final run took 17.5 s. Three themes each
  retain 24 bounds samples covering idle, playback/progress, overlapping sounds,
  drop highlight and return to idle, with no moved bounds. JSON and inspected
  screenshots are in [soundboard-followups](../active/evidence/soundboard-followups/).
  NO_COLOR/FORCE_COLOR and React Flow attribution notices were emitted by the
  harness; no attribution or terminal-colour settings were changed.

Guide work reuses the EQ family mechanism. One silent portrait Properties clip
shows button 2 Caption, Level and When pressed changing together and returns to
the top; all buttons 2-9 reference it plus the matching button-1 clip. Mode
rows now have this evidence instead of exemptions. The existing level example
uses production-engine PCM. The silent overview was refreshed for the drop hint.
Capture metadata records 120 frames at 15 fps, no page errors, action at
3.206 s and 0.060 s to update all three controls. Inspected the changed-control
frame: caption, -12 dB level and loop selection are visible together.

Reproduction: copy the existing renderer/artifacts from the owner's guide
worktree into this worktree's ignored `target/`; run
`GUIDE_KIND=soundboard node tools/site/render-tool-guide-families.mjs`, then
`GUIDE_PROPERTIES=1 GUIDE_KIND=soundboard GUIDE_PROPERTY=otherButtons node
tools/site/record-tool-guide-overviews.mjs` against the local harness on 4186.
Run the recorder again with only `GUIDE_KIND=soundboard` for the overview;
build with `GUIDE_KIND=soundboard node tools/site/build-tool-guide-review.mjs`,
then regenerate guides/social. The manifest builder reclassifies unrelated
exempted rows with overview recordings as recorded; retained the merged base's
non-Soundboard rows so this scoped change does not alter their evidence claims.
Unchanged demo/caption media re-encoded by the builder was restored; only the
new family clip and refreshed overview are included.

Passing: family/guard tests (16), property coverage (251 rows: 206 recorded,
45 exempted, zero pending), media budgets (150 clips), authoritative catalog,
guide links/allowlists, social generation check and docs validation (218 files /
1164 links before this final note). Firefox real pointer-click playback passes
all five Soundboard clips, with nonzero measured output for the audible demo;
see [results](../active/evidence/soundboard-followups/firefox.json). Restricted Firefox
discarded the browsing context; outside that sandbox it passed once the static
server on 4187 was started. `GUIDE_FIREFOX_PORT=9348` isolates its BiDi port
from concurrent guide work. No firewall or installed browser setting changed.

Remaining owner gates: native Explorer drop into the combined exe, live audio
continuity, fresh install, attended Stream Deck, installer library inspection
and manual-test build. A set picker remains outside this slice: set-only slots
are visible/playable but sets are assigned through saved graphs/API. Next:
parent integrates this branch and the control classifier branch, checks the
installer and makes its combined manual-test build. Rollback: revert the
Soundboard follow-up commits, preserving the independent EQ merge; no migration.
