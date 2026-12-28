# Refusal reasons (configuration review, WP5)

Branch `fix/cfgrev-wp5`, based on `6bc07ed5e`. When AudioRouter cannot play a
session, the user reads which card is the problem, why, and what to do.

## What was done

- **Engine** (`crates/engine/src/refusal_reason.rs`, new): `RefusalCode`
  (18 codes, exhaustive `match`es, no `_` arm), `RefusalReason` (`code`,
  `nodeIds`, `nodeNames`, `limit`, `actual`, English `message` and `fix`),
  `diagnose` (a pure predicate over a session and a target) and `explain`
  (adds the generic `unsupportedRoute` only where no specific reason applies).
  It reuses `prepare_native_path_components` and the limit constants, so the
  diagnosis cannot drift from the compiler. `alignment.rs` gained
  `plan_alignment_typed`; `plan_alignment` still gives the identical old text.
  `GraphCompileError` is unchanged.
- **Agreement test** (`crates/engine/tests/configuration_matrix/refusal_reasons.rs`,
  layer k): over the layer b random graphs and the layer i covering arrays,
  refused <=> at least one reason, except the sessions in `FALLBACK_ONLY`
  (below). A staleness test fails when an entry listed there starts having a
  reason, or when a gaps entry is not listed and has none.
- **Control**: `ControlError::Refused { reasons, message }`. It keeps the wire
  code `invalidRequest` (JSON-RPC `-32602`) and adds `error.data.reasons`,
  `resourceIds`, `fieldPath` and `remediation`. All prepare paths use it:
  `nativePaths.prepare` (compile refusal, no device chosen, bypassed or off
  input, a source kind that cannot join), the single-endpoint compile
  (`audio_media.rs`), the live republish (`status.rs`), the cable compile
  (`cable_routes.rs`), `native_dispatch.rs`, the plugin stage preparation
  (`plugins.rs`, a plugin card with no plugin) and the feedback loop check
  (`graph.rs`). The control-only reasons are in `crates/control/src/refusals.rs`.
- **Setup check**: `system.checkSetup` calls `refusals::route_reasons`, the
  same diagnosis Play starts from, so the findings appear before Play. A
  finding gained `nodeIds`, `nodeNames`, `limit`, `actual`. Test
  `setup_check_names_what_play_names`.
- **Logs**: `rpc_failure_log_summary` keeps `refusals: [{code, limit, actual}]`
  (at most 8, stable codes only). The shell log's `reason` is the first
  code. No sentence, no card name, no ID.
- **Contracts/API/MCP (AUTO-18)**: `REFUSAL_CODES`, `RefusalReason`,
  `ApplicationErrorData.reasons` and the `SetupFinding` fields in
  `contracts/src/index.ts`; the prepare and play method descriptions and the
  `system.checkSetup` output schema (`api_schema.rs`, `api_output_schema.rs`);
  MCP recipe 8 says what to do per code; the `play` and `check_setup` tool
  descriptions; the "Refusal reasons" section of
  `docs/operations/api-reference.md`. No new method, so the method tables, the
  site catalogs (`node site/generate-catalogs.mjs --api-only` changed nothing)
  and `check:drift` are unchanged and pass. A Rust test keeps the contract list
  equal to the engine's.
- **UI**: `ui/src/refusalReasons.ts`. `REFUSAL_TEXT` is a `Record<RefusalCode,
  …>`, so a code added to the contract without text fails the type check. The
  `refusals.*` keys exist in en, fr and zh-Hans. `formatUiError` writes a
  refused Play from `data.reasons` first. A code this version does not know
  shows the backend's English sentence, never the code. The card mark is the
  existing `node-issue-tag` (absolute, outside the card, no layout shift); the
  mark now stays until the card's settings, switches or connections change
  (`nodeIssueKey`). Setup check writes the reasons by code.

## The reasons (exact English text)

`{names}` is the quoted card names; `K` is `actual - limit`.

| Code | Message | Fix |
| --- | --- | --- |
| `nothingConnected` | Nothing is connected, so there is nothing to play. | Drag from an input's output dot to an output to make a route, then press Play. |
| `noOutput` | {names} has nowhere to play: this session has no output or recorder. | Add an Output (or a Recorder) and connect it after this card, then press Play. |
| `unfinishedPath` | {names} leads nowhere: nothing after it plays or records, and this unfinished path stops the rest of the session from playing. | Connect it to an output or recorder, or disconnect or delete it. The rest then plays. |
| `skippedPath` (note) | not emitted yet (WP4c); window text: {names} leads nowhere, so it was left out. The rest of the session plays. | Connect it to an output or recorder, or delete it. |
| `tooManyInputs` | This session plays N inputs at once, and AudioRouter carries up to 8. | Turn off or delete K of the inputs you are not using. |
| `tooManyOutputs` | This session has N outputs and recorders, and AudioRouter carries up to 8. | Turn off or delete K of the outputs or recorders you are not using. |
| `tooManyMixerInputs` | "X" has N inputs, and a Mixer takes up to 8. | Disconnect K of them, or first combine some in a second Mixer and connect that Mixer to this one. |
| `tooManyTools` | One input of "X" passes through N tools in a row, and up to 16 fit before a Mixer. | Remove the tools you do not need, or put a Mixer in the middle of the chain. |
| `tooManyChannels` | "X" has N channels, and AudioRouter processes mono and stereo. | Set the device to mono or stereo in Windows Sound settings, or choose another device. |
| `cannotLineUp` | The same sound reaches "M" by routes that take different times, and AudioRouter cannot line them up. | Feed the Mixer from only one of those routes, for example the dry copy or the plugin copy, not both. |
| `latencyTooLong` | Lining up the inputs of "M" would need N ms of delay, and the most is 250 ms. | Remove or turn off the tool with the long delay (a plugin, Pitch or a FIR filter) on one of its inputs. |
| `pluginNotChosen` | "P" has no plugin chosen. | Open its Properties and choose a plugin, or turn the card off. |
| `pluginNotReady` | The plugin for "P" is not loaded. | Open its Properties and check that the plugin is still installed, then press Play again. |
| `inputOff` | "X" is off or bypassed, so Play cannot open it. | Turn it on, or delete the card, then press Play. |
| `deviceNotChosen` | No device or application is chosen for "X". | Open its Properties and choose one, or turn the card off. |
| `unusableSource` | "X" cannot be used as an input in a route with other cards yet. | Use an Input device or an Application input instead, or delete the card. |
| `feedbackLoop` | "A" feeds "B", whose output returns to that input, so the audio would loop. | Choose a different output cable, or remove the return connection. Use separate cables for the source audio and the mixed or recording feed. |
| `unsupportedRoute` | Path N (starting at "X") / This route is wired in a way AudioRouter cannot play yet. | Disconnect or turn off the cards you do not need until Play works, then add them back one at a time. Setup check lists the problems it can name. |

## Where only the generic reason applies today

`FALLBACK_ONLY` in `refusal_reasons.rs` lists the gaps entries whose sessions
are refused with no specific reason: F2, F3, F4, F5, F6, F7, F8, F9, F10, F18,
F19, F21, F23, F27, F28, F36, F37 (F32 and F34 fail while processing, not at
compile; F6 shares a session with a limit entry). Over the random corpora:
layer b 440 played, 171 explained, 589 fallback only; layer i 12,254 played,
1,052 explained, 36,907 fallback only. Most of the fallback-only sessions are
shapes WP4c is making play.

## What WP4c must fill in

- Emit `skippedPath` (a note) when an unfinished path is skipped while others
  play. The code, severity, window text, translations and Setup check tip
  already exist; only the engine/control emission is missing.
- When a path starts to play, remove its entry from `FALLBACK_ONLY` (the
  staleness test says which). A new limit gets a reason in `limit_reasons` and
  a `refusals.*` text; a new code goes in `RefusalCode::ALL`, `REFUSAL_CODES`,
  `REFUSAL_TEXT`, the three catalogs and the api-reference table.
- `alignment_reasons` runs only for components that use the connected
  compiler (`shipped_compiler_is_connected`). Drop that condition when every
  path uses it. `cannotLineUp` is practically unreachable today.
- A bypassed input refuses Play with `inputOff` (control level). If the worker
  plays bypassed inputs as silence, drop that refusal and its test.

## Not done, and limits

- **Device not connected** ("the device chosen for X is not connected; choose it
  again in its Properties") and **plugin load failures** (`nodeNotReady`) keep
  their existing plain errors and card mark; they are not `reasons`.
- **No device permission** is the existing `permissionDenied` plus the consent
  dialog (`isDeviceAccessDenied`); unchanged.
- Commit warnings (`graph.commit` flows) flatten errors to text; they do not
  carry `reasons`.
- `nodeNames` in a reason is the name at the time of the refusal; the window
  prefers the draft's current name when it has the ID (`describeRefusal`'s
  `resolveName`), and only `refusalMarks` passes it.
- Not run: the app, live or ignored tests, the Windows installer, Firefox.
  `ui/e2e` ran only `refusal-reasons.pw.ts` and `node-not-ready.pw.ts`.

## Checks

| Command | Result |
| --- | --- |
| `cargo test -p audiorouter-engine` | all pass (configuration_matrix 174, 14 refusal tests) |
| `cargo test -p audiorouter-control` | 621 lib tests pass (14 in `refusals_tests`) |
| `cargo test -p audiorouter-cli` | 76 + 6 + 3 pass (`an_assistant_reads_why_a_session_cannot_play`) |
| `cargo test -p audiorouter-transport` | pass (`refusal_logs_keep_codes_and_numbers_but_no_text_or_card_names`) |
| `cargo test --manifest-path src-tauri/Cargo.toml --bin audiorouter-shell shell_start_failure` | pass |
| `cargo fmt --all -- --check`, `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings`; same for `src-tauri` | clean |
| `npm --prefix contracts run typecheck`, `check:drift` | pass |
| `node tools/docs/validate.mjs` | pass |
| `npm --prefix ui run format:check`, `lint`, `i18n:check`, `tsc --noEmit` | clean |
| `npm --prefix ui test` (vitest) | 1342 tests pass (13 new in `refusalReasons.test.ts`) |
| `npx playwright test e2e/refusal-reasons.pw.ts e2e/node-not-ready.pw.ts` | 2 pass |

Screenshots (dark, light, high contrast), under
`%TEMP%\audiorouter-playwright-results\refusal-reasons.pw.ts-*\`:
`refusal-reason-dark.png`, `refusal-reason-light.png`,
`refusal-reason-high-contrast.png`.
