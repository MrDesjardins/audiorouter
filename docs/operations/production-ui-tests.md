# Production UI regression checks

Requirements: UI-02/11/17, NFR-08/14/15, ENG-02/05. These are browser acceptance
checks on Windows Edge. They do not establish packaged WebView2, native audio,
installer lifecycle, Narrator or endurance acceptance.

## Run

Install locked UI and contract dependencies and the pinned Rust toolchain as
described in the [quickstart](quickstart.md). From the repository root:

```powershell
# Shared local/CI full suite against bundled fixtures; guard qualifies first.
npm.cmd --prefix ui run e2e:ci

# Development server suite, then the focused optimized acceptance suite.
npm.cmd --prefix ui run e2e

# Focus on the optimized application code and fixture adapters.
npm.cmd --prefix ui run e2e:production-canvas -- --workers=1

# Qualify the uncaught-error guard in isolated Edge pages.
npm.cmd --prefix ui run e2e:guard
```

CI uses one worker. The full bundled profile inherits every `.pw.ts` scenario,
assertion timeout, diagnostic retry and `failOnFlakyTests` from the development
profile. It builds `index.html`, `harness.html`, `route-harness.html` and
`backend-harness.html` into `target/browser-acceptance-ui` before launching Edge.
The CI profile delivers those exact compiled files through Playwright context
routing, with no HTTP fixture server. The original dev-entry failure and a later
compiled canvas-chunk failure both reported `net::ERR_NO_BUFFER_SPACE` before
React mounted; bundling alone was insufficient. Direct fixture delivery removes
that unnecessary hosted TCP dependency. Real HTTP API requests and the Rust RPC
adapter keep their existing transports. Paths are confined to the build output;
missing HTML/assets return 404 and fail an automatic guard even if UI assertions
pass. No page reload, timeout increase or error allow-list is used.

The asset guard is qualified before the full suite in two isolated Edge runs:
a healthy compiled canvas with networking disabled must pass, and an intentional
missing asset must fail at the guard's own assertion. Both logs/reports are
retained. `e2e:development` and `e2e:production-canvas` keep HTTP fixture serving;
the separate packaged gate exercises Tauri's real embedded-asset path.

All profiles use the existing disposable Rust backend or deterministic route
adapter. The focused optimized build emits only
`route-harness.html` and `backend-harness.html` plus production chunks into
`target/canvas-production-ui`. Its dedicated output is emptied each time so
stale HTML/assets cannot make a missing build input appear to work. Ordinary
desktop production continues to emit `index.html` without test adapters.

The bounded optimized suite includes groups, alignment/size/distribution,
history, clipboard, connection creation, session save/reload/restart/import,
synthetic recording and live inspector/layout behavior in all three themes.
`verificationWiring.test.ts` checks the scripts, adapter inputs, selected file
existence and mandatory workflows so a renamed test cannot silently disappear.

## Readiness

`[data-testid="canvas-readiness"]` is a hidden diagnostic probe after the App
has applied a session snapshot. Tests wait for `data-ready="true"` together
with the expected `data-session-id` and `data-revision`. The probe requires
positive finite card dimensions, all expected handle IDs with valid bounds,
and loaded fonts. It uses the existing bounded measurement repair, with no
telemetry timer or unbounded retries. Exhaustion reports `data-state="exhausted"`
and `data-ready="false"`; a loading screen has no ready canvas.

The probe is recreated when session/revision changes. An empty session can be
ready with no connectors. Tests cover cold missing-bound repair, delayed first
snapshot, reload, commit and session changes, plus permanent missing bounds.
This measures usable browser geometry, not Windows launch time or audio health.

## Uncaught errors and evidence

Every active `.pw.ts` scenario uses the guarded browser fixture or real-backend
fixture. An uncaught page error fails a scenario even if its UI assertions
pass. No error-message allow-list or blanket console suppression was added.
The browser guard qualification runs a clean page (must exit zero) and a page
with an intentional unhandled error (must fail at the guard's exact assertion).
A missing module or failed browser launch cannot count as successful detection.

Outputs are under `%TEMP%` locally and `RUNNER_TEMP` in CI:

- `audiorouter-playwright-results`: full-suite failure traces/screenshots
  (bundled in shared verification, development for `e2e:development`).
- `audiorouter-production-playwright-results`: optimized failure artifacts.
- `audiorouter-browser-guard-*`: uncaught-error positive/negative qualification.
- `audiorouter-bundled-asset-guard-*`: offline canvas and missing-asset qualification.

CI retains guard evidence even on successful runs and both browser artifact
directories after failure. Screenshots use test output paths. Keep the tested
SHA/run URL, environment and original failure when diagnosing; a rerun is not
first-pass evidence. README screenshot generators and optional external HTTP
fixtures remain explicitly opt-in; a skip is not a product pass.

## Separate packaged gate

Packaged startup timings are report-only, measured from process spawn.
`coldUiReadyMs` stops at fresh-profile canvas readiness; it is not an OS-cold
measurement. `warmCanvasReadyMs` stops immediately when the restarted canvas
is ready, before opening-view and saved-state checks. `restartVerifiedMs`
includes those later checks, native RPC responses, browser-key checks and the
uncaught-error check. The old `warmUiReadyMs` included that later work and is
removed; do not pool its historical values with `warmCanvasReadyMs`.
Hosted runner results do not qualify NFR-14's reference-PC 3 s/8 s budgets.

For device-free accessibility diagnostics on the real shell, append
`--accessibility true` to the smoke command. It checks the real output picker,
explicit route Save, native language preference persistence, translated reloads
and three-theme screenshots. In automated mode the two native picker popup
keyboard probes whose input CDP cannot deliver (Escape and Tab) are reported as
"not qualified via CDP", not as failures; the focused-picker, unchanged-backend
and explicit-Save checks still run. A physical keyboard check is still required,
and CDP popup input does not replace physical-key qualification. For an attended
run, also append `--manual-keyboard true`, using a new output directory; manual
mode stays strict and reports those probes as failed when they fail. The runner
publishes `manual-keyboard-ready.json` for Escape, Tab and Enter/Save in turn.
After the person completes each action, the operator writes the matching phase
to `manual-keyboard-continue.json`. Each phase times out after three minutes and
the existing owned-process cleanup still applies. No endpoint is opened or audio
started. Narrator, OS scaling, native tray and physical-device gates remain separate.

Tauri's development and build hooks run `tools/run-ui.ps1` from the `ui/`
frontend directory. The build hook must actually finish `npm run build` before
the shell embeds `ui/dist`; an executable timestamp alone does not prove fresh
frontend assets. `node --test tools/test-ui-hooks.mjs` exercises both configured
commands through Windows `cmd.exe`, including failure exit codes and paths with
spaces. These regressions run in the shared `release-tests` check.

The [quality roadmap](../plans/archived/2026-11-24-application-quality.md) requires an exact
release-shell smoke with an isolated database and WebView2 profile, native
bridge, usable canvas, stopped first launch and save/reload evidence. Build the
embedded UI and release shell, then run from the repository root:

```powershell
npm.cmd ci --prefix ui
npm.cmd --prefix ui run build
cargo build --manifest-path src-tauri/Cargo.toml --release --locked --features custom-protocol
$out = Join-Path $env:TEMP ('audiorouter-packaged-smoke-' + [guid]::NewGuid().ToString('N'))
node tools/quality/packaged-shell-smoke.mjs --shell src-tauri/target/release/audiorouter-shell.exe --output $out
```

Append `--renderer-health true` to the Node command to run the nightly #260
check. After the startup measurements it watches the restarted editor for
30 s stopped, 60 s with simulated playback, 60 s minimized during that load,
60 s closed with an unsaved rename while stopped and 10 s restored after
saving. The disposable page decorates native status and diagnostics responses
with changing meter readings, without opening devices or reloading the page.
The helper signals the same per-user Open
event as a second launch. Clean close must release the renderer, keep the
shell alive and allow a fresh editor to retrieve the saved name. Inspect
`metrics.renderer` in `result.json` for per-PID working set, private bytes
and CPU seconds sampled about once per second. A renderer over 400 MiB
resident or at least 30% of machine CPU in one interval fails. These are
short regression checks, not the eight-hour NFR-06 retention measurement.

The bundled Edge suite separately drives changing simulated meters. Its
12-node fixture must allocate less than 75 MiB over five seconds while
visible and less than 8 MiB over two seconds hidden. The latter also checks
that levels stop updating and resume on restore. The desktop keeps a visible
editor live even when another window has focus, including on a second monitor.

The runner checks the production default control pipe and refuses to start if
it is occupied. Close AudioRouter yourself before running it; the runner never
closes or replaces an existing instance. It enables a loopback DevTools port
only in the child process, uses a disposable WebView2 profile/database, and
cleans up only the child it started. Evidence and bounded logs remain in `$out`.
Run native WebView2 acceptance from a normal interactive Windows process.
The agent tool's restricted process sandbox prevented navigation on the local
reference machine; rerunning outside that sandbox with a standard-user token
worked. This does not require UAC elevation or changing Windows security settings.
The runner removes inherited diagnostic markers and debugger waits. It verifies
the native bridge through normal `system.describe` calls; the older create-only
`AUDIOROUTER_SHELL_PROBE_FILE` probe disrupts repeated UI snapshot refreshes.
See the [controlled investigation](../plans/active/evidence/2026-10-25-packaged-webview-smoke.md).

Each launch also requires a `shell.browserAccelerators` record from that exact
shell PID. The Windows window setup disables browser shortcuts through native
WebView2 Settings3 and reads the setting back. A missing, failed or enabled
record fails the smoke. The runner records this on initial load and restart;
real Windows key input separately verifies that Find/Print/Reload do not open
browser UI or reload the editor and that app shortcuts and text editing work.

For a repeatable production chunk ownership report without replacing `ui/dist`:

```powershell
node ui/scripts/report-bundle.mjs
```

The default output is `target/ui-bundle-report/report.json`. An optional output
directory must remain under `target/`. The report records final chunk byte
counts, imports and per-module transformed `renderedLength` values; module
lengths are not additive minified byte counts. It retains old output files
without recursive cleanup and reports only the current build's bundle graph.
Chunk sizes do not establish startup latency; use exact-binary native samples
and retain the machine, workload and fresh-profile/restart distinction.

Qualify the smoke's own failure/cancellation guards against the same binary:

```powershell
$out = Join-Path $env:TEMP ('audiorouter-packaged-qualification-' + [guid]::NewGuid().ToString('N'))
node tools/quality/qualify-packaged-shell-smoke.mjs --shell src-tauri/target/release/audiorouter-shell.exe --output $out
```

The qualifier runs 11 sequential cases: a healthy baseline, missing binary,
occupied control pipe, exited shell, invalid native response, blocked canvas
readiness, an uncaught error during document initialization, refused graceful
quit, and cancellation before attachment/after readiness/after restart. It
requires each seeded fault to reach its owning failed check and retain evidence;
an injection that never takes effect fails qualification. Page/bridge/readiness
and refused-quit cases must retain a screenshot, HTML and trace.

The fresh-profile smoke waits for the first-launch goal picker and chooses
"Not now" before opening Session. This leaves device access ungranted and
exercises the normal dismissal path before save/restart checks. Run its focused
Edge regression with `node --test tools/quality/packaged-shell-onboarding.test.mjs`.

Cancellation uses a real Windows CTRL_BREAK event delivered to the runner's
own hidden console. The app has a separate process group, so its cleanup must
come from the runner's handler. The report must say `cancelled` and exit 130.
The qualifier snapshots the owned shell/WebView descendants and verifies that
the same PID/creation-time pairs have disappeared. The runner also handles
SIGINT/SIGTERM and qualification-parent disconnection. Uncatchable OS termination
cannot execute Node handlers; a process-tree supervisor remains responsible for
that form of termination.

Qualification control and fault options are confined to this tool's private
named-pipe protocol. Ordinary smoke runs enable no fault injection. Nightly
quality runs the qualifier before the ordinary smoke and uploads bounded case
reports/logs/screenshots/traces, excluding disposable browser profiles/databases.
This is packaged UI/backend evidence, not installer lifecycle, physical audio,
Narrator/accessibility or endurance acceptance. Keep those gates explicit in
the active plan.

The startup job explicitly checks Microsoft's WebView2 runtime registration
before either launch test. Edge Stable alone does not supply this dependency
([Microsoft distribution guidance](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution)).
If missing, the disposable GitHub runner installs the signed Microsoft Evergreen
bootstrapper; the helper refuses automatic installation outside GitHub Actions.
`metrics-startup/webview2-runtime.json` records detection before/after setup,
interactive session information and the downloaded bootstrapper hash. Packaged
artifacts include the bounded `shell.jsonl`, `backend.jsonl` and `shell.panic`
files as well as the smoke reports; raw profiles and databases remain excluded.

GitHub's administrator job token is unsuitable for this environment-based smoke:
WebView2 ignores `WEBVIEW2_*` overrides in elevated hosts, including the isolated
profile and debugger flags ([Microsoft privilege guidance](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/security)).
The nightly job uses `standard-user-process.ps1` to launch verification with a
restricted Medium token, verifies the actual suspended child token before it
runs, and retains `launch-token.json`. It preserves identity/session, environment,
streams, exit status and owned-tree timeout cleanup without changing machine
settings. Four Windows launcher probes run before the release build and upload
their evidence. The smoke itself refuses an elevated or Low token before starting
the shell; direct local runs must use a normal standard-user session.

The smoke finalizes `initial-trace.zip` before the first native quit, while
its WebView connection is alive. The baseline qualification requires that
archive; existing ZIP artifacts retain it even if restart subsequently fails.
Finalizing after process exit races CDP disconnection and can fail an otherwise
successful save/quit. Exit and restart assertions remain required.

For a refused first quit, failure evidence uses the already finalized
`initial-trace.zip` with its failure screenshot and DOM. Failures before trace
finalization retain `trace.zip`; the qualifier requires the phase-specific
nonempty archive and the same owned-tree cleanup evidence.
