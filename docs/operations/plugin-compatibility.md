# Plugin compatibility snapshot

For how to install, scan and add your own plugins (including UAD), see
[Bring your own plugins](bring-your-own-plugins.md). This page records what
was tested.

## 0.0.38 discovery repair — reporter confirmation (2026-12-07)

The reporter of [#241 confirmed that everything works correctly on
0.0.38](https://github.com/MrDesjardins/audiorouter/issues/241#issuecomment-7472790924)
after reporting FabFilter effects classified as instruments and Roland Cloud,
Kontakt 8 and Edirol Orchestral instruments classified as effects. Exact plugin
versions and individual test results were not supplied. This is a reporter
confirmation of the repair, separate from the local census below.

Explicit scans now ask the isolated worker for the plugin's role, including
each VST3 class and the VST2 synth flag on the first scan. After updating,
rescan your folders and replace any existing block of the wrong type with
the corrected entry. Rescanning preserves blocks already in your route.

## Local census (2026-11-18, version 0.0.30)

The per-plugin results are in the generated [plugin census](plugin-census.md).
It started each plugin in its real isolated worker (VST2 and VST3, 64-bit and
32-bit), without a window or audio device: 180 of 184 effects passed every
step, and 9 of 12 instruments played a held note. These are the plugins that
did not pass, and why:

| Plugin | What happens | Cause |
| --- | --- | --- |
| AmplitudeImposer (VST2, 32/64) | Silent output | It imposes the level of a second input on the first. Its VST3 build declares that input as a sidechain and is listed as ok; the census found no input pins labelled as a key in the VST2 build, so it cannot offer a sidechain port and the second signal is never fed |
| ReaControlMIDI standalone (VST2, 32/64) | The worker crashes when state is restored | A defect in the plugin: `effSetChunk` crashes in every host variant we tried (it expects REAPER). Do not save or restore it |
| DPF Kars and Nekobi (VST3, 32-bit) | Load, silent with a note held | The 32-bit VST3 builds in DPF-Plugins v1.7 produce no sound; their 64-bit VST3 and both VST2 builds play. Use one of those |
| UADx PolyMAX (VST3) | Loads, silent with a note held | Needs UA Connect sign-in; owner-gated |

ProM and ZamAutoSat (VST3), listed here before 2026-11-18 because their state
was not restored, now pass: DPF plugins with nothing to save return an empty
state, which AudioRouter now restores as such.

A VST2 `.fxp` or `.fxb` preset made for another plugin, or a damaged one, is
refused with a plain message, and the plugin keeps playing with its previous
settings; the worker is not restarted.

At the time of this census, discovery inferred instrument roles from metadata
or category strings, and a VST2 instrument was only known after loading it.
The 0.0.38 repair above supersedes that discovery behavior.

To reproduce these results and the VST test suite on another PC, see
[VST qualification](vst-qualification.md).

Not covered by the census: editors, sound quality, live routes, hardware MIDI
input, the Steinberg validator, and plugins that need a licence. Blue Cat
plugins are never loaded by the census because their demo shows a modal
dialog.

## 2026-10-22 UADx free titles

The eight free UADx effects installed by UA Connect (VST3 only, signed in)
were run through the app's supervised worker path
(`SupervisedWorkerProcess` with `audiorouter-vst3-worker.exe`, release
build) at 48 kHz, mono and stereo, with a 220 Hz sine at 0.25 peak for
200 blocks (`native_vst3_fixture_signal_report`). Every one changed the
signal (not pass-through) and returned finite output.

| Plugin (`uaudio_…`) | Mono | Stereo | Latency (samples) | Controls shown |
| --- | --- | --- | --- | --- |
| 1176 FET Compressor | ✓ | ✓ | 86 | 8 |
| LA-2A Tube Compressor | ✓ | ✓ | 87 | 6 |
| 610-A Preamp and EQ | ✓ | ✓ | 86 | 10 |
| 610-B Tube Preamp and EQ | ✓ | ✓ | 86 | 12 |
| Century Tube Channel Strip | ✓ | ✓ | 86 | 16 |
| Showtime 64 Tube Amp | ✓ | ✓ | 34 | 13 |
| Pure Plate Reverb | ✓ | ✓ | 31 | 10 |
| Vibe Analog Machines Essentials | ✓ | ✓ | 714 | 3 |
| PolyMAX Synth | refused (instrument) | | | |

The backend `plugins.parameters` request also started each one through the
packaged-worker lookup. Each one also saves its state and restores it into
the same and a fresh worker, mono and stereo. Play, Stop and Play of
mic → 1176 → headphones passed on a copy of the owner's route
(privacy-muted), and the owner confirmed by ear in the shell that the 1176
works on that route (2026-10-22). All eight editors opened in a test parent window,
sized it and kept processing, with no WebView2 error in UA's log (2026-10-22,
`native_vst3_editor_opens_in_a_pumping_parent`). Not yet tested: the editors
from the app on a live route, and signed-out behavior. The plugin latency above is now included in
the delay the app shows for the block. Details and the two host defects found on the way (verbatim
`\\?\` paths fail UA's licence check; an empty worker environment) are in
the [UADx evidence](../plans/active/evidence/2026-10-22-uadx-inventory.md#u0-results-in-the-app-worker-2026-10-22).

On 2026-09-26, the installed ReaFIR, ReaEQ, ReaComp and ReaGate VST2 plugins
passed a privacy-muted Patrick Main Session Start/pump in one isolated shared
worker. All four were running with zero faults. Shared-chain fixtures passed
distinct state/parameter routing and crash, hang and nonfinite silence; ReaEQ
and ReaComp passed individual editor controls in a shared worker. Route timing
was approximately 60 ms for voice to CABLE-A, compared with the earlier 97 ms
snapshot. This is telemetry, not audible latency qualification. VST3 hosting
is unchanged. See [shared-chain evidence](../plans/active/evidence/2026-09-26-shared-vst2-chain.md)
for commands, grouping limits and remaining acceptance work.

The supplied x64 TDR Nova and COMPER VST3 modules were requalified on
2026-09-16 with `m06-vst3-worker.ps1 -AllowStateUnsupported -SingleStreamOnly`.
Both passed isolated single-stream processing, bounded worker
failure/restart recovery, repeated-quantum timing, finite output, and bounded
shutdown. This run made no registration, live audio, or machine-configuration
changes. It does not establish opaque-state restoration, auxiliary-bus
compatibility, native editor support, or a universal vendor compatibility
claim.

The installed ReaPlugs VST2 matrix was requalified on 2026-09-16 with
`m06-vst2-reaplugs.ps1 -SkipIncompatibleCandidates`. Seven compatible x64
effects passed contained processing at 44.1, 48, and 96 kHz (21 combinations),
including parameter-offset, editor-containment, and before/after binary
integrity checks. `reacontrolmidi-standalone.dll` and `reajs.dll` were
explicitly rejected as incompatible; their native failures were contained by
the worker. Environment values were restored and asserted to match their exact
pre-test presence/value state; DLLs were not modified or registered. This
qualifies local fixtures only and grants no redistribution rights.

The supplied x64 TDR Nova VST3 bundle was requalified on 2026-09-16 with
the explicit state-unsupported allowance. Single-stream, auxiliary-bus,
asynchronous staging, bounded failure recovery, repeated-quantum finite
processing, and shutdown passed; normal opaque-state restoration remains
outside this fixture's contract. Its x64 VST2 DLL also passed processing at
44.1, 48, and 96 kHz plus both editor-containment checks. The VST2 SHA-256
`4dfc5973416b4b23fa9351128b65e7b42547f6280436cce4cbf8aab1334e4e33` was
unchanged before and after testing.

The supplied x64 COMPER VST3 module passed the valid single-stream worker
gate on 2026-09-16. The auxiliary-bus gate correctly rejected its declared
two-channel auxiliary input when the requested test layout was one channel,
so it is not multi-bus qualified. The supplied BUSTERse VST3 module again
failed at activation with child exit `-1073741819` (`0xC0000005`, access
violation); the isolated worker contained and reaped it. These results are
explicit fixture compatibility boundaries, not a universal vendor claim.

The supplied BUSTERse x64 VST2 DLL passed processing at 44.1, 48, and 96 kHz
and both editor-containment checks on 2026-09-16. Its before/after SHA-256
`580325343014664a61fd1c2d73e5424897a47199be5c5538da75c25a8d0261d3` was
unchanged. This is gated VST2 compatibility evidence for the DLL and does not
override the separate VST3 failure or grant redistribution rights.

The pinned SDK AGain fixture was requalified on 2026-09-15 through the native
VST3 worker. Single-stream, auxiliary/multi-bus, asynchronous graph staging,
bounded failure recovery, validated-state restart, repeated-quantum finite
processing, and shutdown checks passed. This is SDK-fixture evidence and does
not establish compatibility with arbitrary vendor VST3 binaries.

The supplied x64 TDR Nova bundle passed single-stream activation, finite
processing, bounded failure recovery, repeated-quantum, and shutdown checks
on 2026-09-15 only with the explicit state-unsupported allowance. Its normal
state restoration result remains outside the AudioRouter activation contract;
this is partial compatibility evidence, not full qualification.

The supplied x64 COMPER bundle passed single-stream processing, bounded
failure recovery, repeated-quantum finite processing, and shutdown checks on
2026-09-15 only with the explicit state-unsupported allowance. Its normal
activation remains rejected because it exposes no acceptable automatable
parameter/state surface; no full vendor compatibility claim is made.

The supervised worker diagnostic was hardened on 2026-09-15. Reproducing the
known BUSTERse VST3 activation failure now reports the child exit status
`-1073741819` (`0xC0000005`, Windows access violation) in addition to the
truncated-pipe error. The worker still rejects the fixture and terminates it
in isolation; this is diagnostic evidence, not compatibility qualification.

The supplied installed ReaPlugs directory was requalified on 2026-09-15
through the isolated legacy VST2 worker. Six x64 candidates passed at 44.1,
48, and 96 kHz: `reacomp-standalone.dll`, `readelay-standalone.dll`,
`reaeq-standalone.dll`, `reafir_standalone.dll`, `reagate-standalone.dll`,
and `reaxcomp-standalone.dll`. The current fixture directory contains no
additional candidate; previously qualified `reastream-standalone.dll`,
`reacontrolmidi-standalone.dll`, and `reajs.dll` remain separate historical
results. Candidate fingerprints and temporary environment values were restored.
This is gated compatibility evidence only and does not grant redistribution rights
or native editor support.

The current six-fixture set also passed both bounded VST2 editor containment
checks on 2026-09-15: non-returning editor-thread bounds and supervised
timeout-kill cleanup. This qualifies worker containment only; native editor
embedding remains a separate attended/UI gate.

The repository-owned VST2 state/ABI fixtures passed on 2026-09-15 at 44.1,
48, and 96 kHz. Standard chunk-state and legacy `main` export round-trips
passed, non-finite output was rejected, and crash/hang fixtures were contained
by disposable workers. This is host-boundary evidence and does not expand
third-party compatibility or redistribution rights.

The same nine x64 ReaPlugs candidates also passed the bounded editor-thread
and supervised editor-timeout containment checks. This proves worker cleanup
under the tested editor fault boundary, not successful native editor hosting.

The supplied x64 VST3 candidates were rechecked through the current native
worker on 2026-09-14. COMPER reached the parameter-contract gate but exposed
no automatable descriptors and was rejected. TDR Nova reached processing but
returned VST3 result `0x1` from `setState` during supervised restoration and
was rejected for the current opaque-state contract. Both runs restored their
temporary environment and removed generated worker artifacts; neither binary
was modified or registered. These are explicit fixture compatibility results,
not endpoint or `E_INVALIDARG` evidence.

The supplied BUSTERse VST3 negative fixture was rerun on 2026-09-14 under the
worker's explicit Windows no-UI fault mode. The expected worker failure was
contained and reaped without a modal error dialog blocking supervision. This
is crash-containment evidence only; the binary remains incompatible and was
not modified or registered.

The supplied BUSTERse x64 VST2 binary was rechecked through the contained
worker on 2026-09-14. Processing passed at 44.1, 48, and 96 kHz, both editor
containment checks passed, and its before/after SHA-256 remained
`580325343014664a61fd1c2d73e5424897a47199be5c5538da75c25a8d0261d3`. The
binary was not copied, registered, or modified; this is gated compatibility
evidence and does not grant redistribution rights.

The supplied TDR Nova x64 VST2 binary was also rechecked through the contained
worker on 2026-09-14. Processing passed at 44.1, 48, and 96 kHz, both editor
containment checks passed, and its before/after SHA-256 remained
`4dfc5973416b4b23fa9351128b65e7b42547f6280436cce4cbf8aab1334e4e33`. The
binary was not copied, registered, or modified; this is gated compatibility
evidence and does not grant redistribution rights.

The installed ReaPlugs directory was batch-qualified on 2026-09-13. Seven
x64 audio-effect candidates passed the contained worker matrix at 44.1, 48,
and 96 kHz. `reacontrolmidi-standalone.dll` and `reajs.dll` were classified
and rejected because they do not satisfy the bounded audio-effect/state
contract. Before/after fingerprints were checked for the candidates, and the
temporary VST environment values were restored. No plugin registration or
audio configuration changed.

The same installed directory was requalified on 2026-09-14. The seven x64
candidates were again exercised at 44.1, 48, and 96 kHz with five audio
effects accepted and `reacontrolmidi-standalone.dll` plus `reajs.dll` rejected
as incompatible with the bounded audio-effect/state contract. Every candidate
passed before/after fingerprint checks and temporary environment values were
restored. This remains compatibility evidence only; it does not grant
redistribution rights or establish a complete native-editor matrix.

The native VST3 worker acceptance was rerun on 2026-09-13 with the pinned
repository AGain fixture. Single-bus and auxiliary-bus processing,
asynchronous graph staging, bounded failure quarantine, repeated-quantum
timing, validated state restoration, finite output, and bounded shutdown
passed. This is contained repository-fixture evidence; it does not establish
compatibility with arbitrary vendor VST3 binaries or resolve the previously
observed vendor-specific activation/crash behavior.

The supplied x64 `BUSTERse.vst3` binary was rechecked through the isolated
native worker on 2026-09-13. Read-only inspection classified it as a supported
x64 VST3 candidate with SHA-256
`463cce6bc6e2d9066abc81310f171d4cd375f39fe5cf97d41222d336b2a7e581`.
Worker activation returned a truncated protocol response (`failed to fill
whole buffer`); the dedicated expected-failure test contained the result and
reaped the worker successfully. This is a vendor activation incompatibility,
not evidence of endpoint contention or `E_INVALIDARG`; the supplied binary
was not modified or registered.

The supplied x64 TDR Nova VST3 candidate was also rerun through the same
worker on 2026-09-13. It reached processing, but the supervised replacement
worker rejected opaque state restoration with VST3 result `0x1`; the negative
fixture regression now covers both launch-time and deferred restart-time
failures and reaps the worker. It remains unsupported for the current state
contract; the binary was not modified or registered.

The current read-only scan of that directory found nine x64 DLL candidates,
all classified as VST2: `reacomp-standalone.dll`,
`reacontrolmidi-standalone.dll`, `readelay-standalone.dll`,
`reaeq-standalone.dll`, `reafir_standalone.dll`, `reagate-standalone.dll`,
`reajs.dll`, `reastream-standalone.dll`, and `reaxcomp-standalone.dll`.
The six supported effect fixtures were requalified through the worker matrix
at 44.1, 48, and 96 kHz; the two non-audio candidates remain rejected and the
streaming utility remains outside the bounded audio-effect matrix. This scan
and matrix do not register or modify installed binaries.

The local ReaPlugs VST2 matrix was independently rerun on 2026-09-13. All six
ignored x64 audio-effect DLLs passed the contained worker load/process checks at
44.1, 48, and 96 kHz (18 combinations); each binary retained its original
length and SHA-256, and the wrapper restored its temporary environment values.
The same six fixtures also passed the bounded editor-containment checks. This
is local compatibility and failure-containment evidence only. It does not
grant redistribution rights, prove successful native editor-window support,
or change the release-qualified VST3 boundary.

AudioRouter's release-qualified plugin boundary remains VST3 x64. A gated
Windows-only VST2 x64 worker adapter is available for explicitly selected
user-installed audio-effect DLLs; x86, arbitrary binary execution, and a
universal commercial-plugin guarantee remain outside qualification.

## Verified fixture

The repository-local Steinberg VST3 SDK is pinned at
`3cdf9ca5d1f5b1b21e0a86832aa4abe55607bd96`. Its bundled `mda-vst3` fixture was
built and checked with the installed Visual Studio 2026 toolchain:

- 68 factory classes were enumerated.
- The official validator reported 1,598 passed and 0 failed.
- The offline loader processed the `mda Ambience` audio-effect class with a
  finite stereo block, verified bounded parameter automation, and round-tripped
  component state.
- Additional offline loader checks passed for `mda BeatBox`, `mda Combo`, and
  `mda Delay`.
- The canonical Steinberg `AGain` sample was built from the same pinned SDK;
  the official validator reported 94 passed and 0 failed, and AudioRouter's
  offline loader passed its main stereo effect class with finite processing,
  bounded parameter automation, and state round-trip. Its side-chain class
  also passed the explicit `--multi-bus` offline probe: its two-input/one-output
  layout was activated and processed with finite output. This is auxiliary-bus
  loader evidence only; the supervised realtime multi-bus worker path remains
  gated and the default one-input/one-output probe still rejects that class.

These are offline fixture results, not proof that every class or third-party
plugin is compatible with a realtime AudioRouter route. Some fixture classes
may return `E_NOTIMPL` from the optional VST3 processing lifecycle hook; the
loader tolerates only that specific result and still requires successful
processing, finite output, parameter checks, and state round-trip. Other
activation failures remain plugin-specific incompatibilities.

## Second-vendor probe

The official SDK `advanced-techniques-tutorial` was built as a disposable x64
VST3 bundle using Visual Studio 2026. Steinberg's validator reported 47 passed
and 0 failed tests, and identified the vendor as Steinberg Media Technologies,
but AudioRouter's offline loader rejected processor activation with
`0x80004001` (`E_NOTIMPL`). It is therefore recorded as an unsupported fixture,
not as a second-vendor compatibility pass. The sibling data-exchange tutorial
could not be built from the pinned checkout because its Windows source refers
to an unavailable `FDebugPrint` symbol. Both builds were disposable; no system
plugin link, plugin registration, or audio configuration was changed.

The repository-local mda VST3 bundle was also probed through the generic native
AudioRouter worker on 2026-09-09. Its x64 binary is 3,375,616 bytes with
SHA-256 `727b8396f9092755f18a62d7a9bfec588b7cea5c136cca297a8010aad3fa467f`.
Single-stream processing, finite transformed output, state save, supervised
failure/restart, state restoration, and shutdown passed at 48 kHz. This adds
native multi-vendor processing/state evidence; native editor qualification,
additional mda classes, and the complete M06 acceptance gate remain open.
The native single-stream probe now accepts an explicit bounded sample-rate
override, allowing this same test to be repeated at 44.1, 48, and 96 kHz
without changing the production graph or device configuration.

The Steinberg AGain bundle was requalified through that native worker matrix on
2026-09-09 at 44.1, 48, and 96 kHz. Its x64 binary is 4,990,976 bytes with
SHA-256 `7dabe7771290361b418bc2aa4ae6246c8660ca09baa63aea61f41e27026fa8a6`;
processing, finite output, state save, supervised restart/restoration, and
shutdown passed at each rate. Native editor support and the complete M06
acceptance gate remain open.
The auxiliary-bus worker now uses the same explicit-rate boundary; AGain's
two-input/one-output side-chain path passed at 44.1, 48, and 96 kHz with finite
output and successful graph-result staging. This remains worker/fixture
evidence, not production-driver or physical-latency evidence.

The native worker also answers generic parameter discovery from the VST3 edit
controller with bounded titles, normalized defaults, and a maximum of 64
descriptors. `DescribeEditor` returns an explicit no-editor descriptor, while
editor open/close requests return `editorUnavailable` and leave processing
alive. This is the fail-closed behavior required until an authenticated native
shell supplies an owner HWND; it is not native editor compatibility evidence.

## Inspection and execution boundary

## User-supplied local fixtures

On 2026-09-09 the user supplied three local plugin folders under
`third_party/vst/` for Windows-only compatibility testing. They are intentionally
not release artifacts and must not be committed:

- `BUSTERse_1.1_VST_WIN/`: `BUSTERse.dll` (VST2 candidate) and `BUSTERse.vst3`
  (VST3 candidate).
- `COMPER_1.1/`: `COMPER.vst3/Contents/x86_64-win/COMPER.vst3` (VST3 candidate),
  plus an AAX bundle that is outside AudioRouter's supported plugin boundary.
- `TDR Nova (no installer)/TDR Nova (no installer)/`: VST2 Win32/x64 and VST3
  Win32/x64 candidates, plus an AAX bundle.

These filenames and folder names are inventory data only; architecture, format,
activation, processing, state, editor, and rights status must be established by
the existing read-only inspection and contained worker gates. The x86/Win32
variants must remain excluded from x64 execution. The main execution plan is
updated with this inventory so the next agent can qualify the x64 VST2/VST3
candidates without copying or registering them.

The 2026-09-09 qualification results are split by host contract. BUSTERse VST2
passed the contained VST2 processing/editor matrix at 44.1, 48, and 96 kHz;
its VST3 module crashed the standalone loader with Windows exception
`0xC0000005`. COMPER VST3 was later rechecked and rejected because its current
worker response exposed no automatable parameter descriptors. TDR Nova VST2
passed the same contained VST2 matrix, while its VST3 path reached processing
but failed the supervised opaque-state restoration contract with VST3 result
`0x1`. The VST3 failures are compatibility results, not evidence that the
Windows audio device is unavailable. The supplied binaries remained in place
and unchanged, and no plugin registration or machine audio configuration was
performed.

`plugins scan` and `plugins inspect` accept explicitly selected absolute paths,
return bounded identity/compatibility metadata, including best-effort VST3
vendor, version, and class IDs read from `moduleinfo.json`, and do not load or
execute plugin code. A scan recursively walks ordinary nested directories up
to 256 directories, treats a `.vst3` bundle as one candidate, and never
traverses a reparse-point directory. Directory roots and candidate binaries are
checked against canonical/reparse-point boundaries. Invalid candidates remain
visible as inspection errors. Missing or malformed optional module metadata
leaves those fields empty and does not turn a binary into a compatibility claim.

The rebuilt CLI scanned the supplied `third_party/vst` tree and returned 18
candidates, including the verified x64 BUSTERse, COMPER, TDR Nova, and ReaPlugs
paths plus visible x86/macOS invalid entries. This is discovery evidence only;
it does not load, register, copy, or qualify every discovered binary.

The worker path has bounded frames, deadlines, heartbeats, shared-memory layout
checks, failure quarantine, and process cleanup. Full OS-level
filesystem/network sandboxing and a multi-vendor compatibility matrix remain
open release work. The native VST2 adapter has passed the local six-binary
ReaPlugs worker matrix for bounded load, processing, parameters, latency, state
capability, editor capability discovery, and shutdown. This is fixture evidence
only: native editor window open/close, rights review, and release qualification
remain open. The repository-owned fixture additionally qualifies opaque
chunk-state save/restore and the legacy `main` export through the worker. The
host library now also has a
control-plane `EditorLifecycle` policy that separates editor open/close/failure
and deliberate retry from the processing generation. It does not create native
windows or claim editor compatibility; those remain a Windows/UI acceptance
gate.

Editor-open requests now carry a bounded opaque authorization token and the
expected owner process ID with the parent HWND. The worker rejects missing or
oversized authorization data, and the Windows editor thread verifies that the
live HWND still belongs to that process before dispatching `effEditOpen`.
`EditorParentAuthorizationIssuer` now derives the opaque capability from a
control-plane-held key, the HWND, and the owner PID; key storage and issuance
remain a control-plane/native-shell responsibility. It is not wired to the
preview WebView, so editor controls remain gated.

Worker sessions retain the latest validated plugin latency. A plugin may report
a changed bounded sample count at the negotiated sample rate; changing the
sample rate is rejected and cannot overwrite the prior value. This protects
control-plane compensation state, but does not substitute for measured
plugin-added latency or realtime graph evidence.

The VST2 host callback also reports the worker's negotiated sample rate and
block size to the legacy effect, rather than a fixed host default. This keeps
the native `effSetSampleRate`/`effSetBlockSize` setup and subsequent host
queries consistent while retaining the bounded worker boundary.

When a worker rejects a latency update, the process adapter returns the
worker's structured protocol failure so callers can quarantine or retry it
according to the normal failure policy.

Worker failure codes are limited to 128 bytes; empty or oversized codes are
rejected before they can enter the process boundary or diagnostic state.

The worker protocol also carries opaque, integrity-checked state assets. State
payloads are capped at 512 KiB, and the disposable worker supports explicit
restore/save round trips. This validates transport and persistence boundaries;
vendor-specific VST3 state serialization still requires the native plugin host.
Callers with a known schema can use `restore_state_for_version` to reject a
version mismatch before sending state to the worker.
State version `0` is invalid at both the asset and worker-wire boundaries.

Worker parameter descriptors are bounded to 256 entries and 128-byte titles;
IDs must be unique and normalized defaults/ranges must be finite and within
`0..=1`. The disposable worker reports an empty catalog in its ordinary mode
and a two-entry `test-fixtures` catalog for process-level wire regression.
The native VST3 worker reports the plugin controller's bounded catalog (up to
64 entries in that worker) and keeps generic parameter editing available even
when a native editor is unavailable.

The opt-in `test-fixtures` Cargo feature adds deterministic worker modes for
crash, hang, malformed output, a non-empty parameter catalog, and bounded
dynamic-latency updates. The process tests prove bounded reaping,
timeout kill, supervisor containment, and reader-side rejection. These modes are test fixtures only;
they are excluded from ordinary builds and do not represent third-party VST3
execution or full OS filesystem/network sandboxing.

## Reporting a plugin result

Record the plugin format, architecture, vendor, class identity, exact host
operation, result code, and whether the test was inspection-only or offline
processing. Do not add a plugin to a live route based only on file presence or
successful metadata inspection. A failed or unavailable effect must leave a
protected voice path silent or explicitly unavailable, not silently fall back
to dry audio.

Before a worker launch, callers can invoke `PluginIdentity::verify_current` with
the approved configured roots. It rechecks the exact canonical path, binary
fingerprint, format, architecture, and size, and fails closed if the file was
replaced or moved outside the grant. It never selects a substitute path.
`SupervisedWorkerProcess::spawn_verified` composes that check with supervised
worker creation for callers that need one launch operation.
Callers with a known graph rate can use
`SupervisedWorkerProcess::spawn_with_sample_rate` or its verified variant;
rates are bounded to 8–192 kHz and are passed explicitly to the worker.

The repeatable native matrix currently covers all six local ReaPlugs effects
(ReaComp, ReaDelay, ReaEQ, ReaFIR, ReaGate, and ReaXcomp) at 44.1, 48, and
96 kHz (18 processing combinations). The explicitly selected installed
Pitchproof x64 VST2 binary has passed the same three processing rates.
These are compatibility observations only: they do not establish licensing
or redistribution rights, editor compatibility, or release qualification.

A read-only inventory on 2026-09-09 found no additional VST3 bundle in the
standard installed directories. The only non-ReaPlugs candidate remains the
previously inspected Pitchproof x64/x86 VST2 pair (the x86 binary remains
rejected); the independent second-vendor VST3 gate therefore remains awaiting
an externally supplied fixture.

On 2026-09-09, the same contained-worker processing check was run directly
against the user-supplied installed ReaComp, ReaEQ, ReaDelay, and ReaGate x64
VST2 DLLs. All four passed at 44.1, 48, and 96 kHz (12 processing cases).
The check used process-local environment overrides and restored the prior
values afterward; it did not copy or register the DLLs or change machine audio
state. These results remain local compatibility evidence and do not establish
third-party rights, editor support, physical latency, or release qualification.
The remaining local ReaFIR and ReaXComp DLLs were then rechecked through the
same path at all three rates (six more cases), completing the 18-case
six-effect matrix.
The canonical `m06-vst2-reaplugs.ps1` wrapper was subsequently run over the
same ignored directory; its x64 classifier and per-candidate worker loop also
passed all 18 cases, including intra-block parameter-offset coverage.

On 2026-09-09, the installed ReaComp binary was independently requalified with
`m06-vst2-installed.ps1`. SHA-256 was
`4c0862ab3cfd8a0345481b4792c07bf8d5a9761014f217d4e13669bf8143c7a0`; worker
processing passed at 44.1, 48, and 96 kHz, and both bounded editor-containment
tests passed. This is a stronger binary-specific compatibility observation,
but remains local evidence and does not establish redistribution rights or
successful native editor support.

The installed-directory wrapper was also run on 2026-09-09 with
`-SkipIncompatibleCandidates`. Seven x64 binaries passed processing at 44.1,
48, and 96 kHz: ReaComp, ReaDelay, ReaEQ, ReaFIR, ReaGate, ReaStream, and
ReaXComp. ReaControlMIDI and ReaJS were reported and rejected because their
state behavior does not fit the bounded audio-effect acceptance; they were
not treated as successful effects. This result is compatibility evidence only
and does not grant rights or broaden the supported VST2 boundary.

The exact installed binary fingerprints from that qualification are:

| Binary | Size | SHA-256 | Result |
| --- | ---: | --- | --- |
| `reacomp-standalone.dll` | 191,488 | `4c0862ab3cfd8a0345481b4792c07bf8d5a9761014f217d4e13669bf8143c7a0` | passed |
| `readelay-standalone.dll` | 185,344 | `76df762bb1ed2a53e33a00c54eaabc209d5c4d482c55caa89f403832fca265a7` | passed |
| `reaeq-standalone.dll` | 296,960 | `c200e540c26ac793b43611aaceb4aa42cdd2829cdfbf0d60494716d9bdde8a7d` | passed |
| `reafir_standalone.dll` | 306,688 | `2c81826880d47a3fd0fe48ae37385c1945f1f109564588cf5a09491d01b3665e` | passed |
| `reagate-standalone.dll` | 180,736 | `36cde76c3dbd1d79275c5e52a7120c3ccb1e21ae144cfd5f0e70a0f939e29998` | passed |
| `reastream-standalone.dll` | 191,488 | `57c43a7a3f7fb7df14ccd7a4af77f9e475f98fe681486dcd290b23983099c5f6` | passed |
| `reaxcomp-standalone.dll` | 303,104 | `a01e15b9a23eff54b8025d75edf44b26b9311e12de72a7c04cd0ca82752dbb70` | passed |
| `reacontrolmidi-standalone.dll` | 247,808 | `0fb6cf94df57eca771efdcef76c2ca8ca24332fce64b71d2340f0b7faea1ed6e` | rejected |
| `reajs.dll` | 1,043,456 | `600223acd0337c494a0bc2fb2a399f5ba477c6c0886e9c1e2c1f7475810fcf72` | rejected |

These binaries contain no readable embedded file-version metadata, so the
SHA-256 fingerprints and file sizes are the reproducible exact-version
identifiers for this local installation.

The installed ReaComp binary was requalified on 2026-09-13 through the
fingerprinted installed-plugin wrapper. Processing and both editor-containment
checks passed at 44.1, 48, and 96 kHz; SHA-256 remained
`4c0862ab3cfd8a0345481b4792c07bf8d5a9761014f217d4e13669bf8143c7a0`. The
installed ReaGate binary was independently requalified through the same worker
path at all three sample rates and passed both containment checks; its SHA-256
remained `36cde76c3dbd1d79275c5e52a7120c3ccb1e21ae144cfd5f0e70a0f939e29998`.
installed ReaControlMIDI binary was separately rejected during bounded state
restoration with `failed to fill whole buffer` and remains outside the audio
effect contract. The wrapper now verifies the selected binary in its cleanup
path even when a candidate fails early, and restores both temporary VST
environment variables. Neither installed DLL was modified.

Run the reproducible local qualification with:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\acceptance\m06-vst3-sdk.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\acceptance\m06-vst2-reaplugs.ps1
```

An explicitly selected installed x64 VST2 effect can be qualified without
copying or registering it. The current machine also contains Pitchproof under
the system VST3 directory; inspection confirmed that its `pitchproof-x64.dll`
is VST2. Reproduce that bounded worker check with:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\acceptance\m06-vst2-installed.ps1
```

The installed wrapper requires an explicit DLL path; it intentionally has no
machine-specific default. For example, select a ReaPlugs effect with:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\acceptance\m06-vst2-installed.ps1 `
  -PluginPath 'C:\Program Files\VSTPlugins\ReaPlugs\reacomp-standalone.dll'
```

The wrapper prints the binary SHA-256, verifies the selected DLL's size and
SHA-256 are unchanged after worker execution (including early failures), restores any pre-existing
`AUDIOROUTER_VST2_FIXTURE` value, and never changes audio configuration. Its
processing and editor-containment checks both pass for the current fixture:
the editor enters `effEditOpen` but does not return within five seconds, so
the worker is terminated and reaped. This is contained editor-failure
evidence, not successful editor-window support. Qualification remains
fixture-specific and does not establish rights to redistribute the installed
binary.

The generic opt-in processing acceptance also attempts optional state
save/restore for a selected third-party effect. The separate deterministic
chunk-state regression is intentionally restricted to the repository-owned
fixture because it asserts that fixture's exact one-parameter transform; it is
not a generic claim about every VST2 effect's state model.

The sibling `pitchproof.dll` from the same installation is an x86 binary and
was rejected by read-only inspection as `unsupportedArchitecture`; it was not
loaded. This negative control confirms that the x64 VST2 gate does not bridge
or execute x86 plugins.

The x64 Pitchproof binary was requalified on 2026-09-09 with SHA-256
`1974a3033b53ae72da5f419a9f37056d44c1610591bfd11a615ace0c448cf050`.
Processing passed at 44.1, 48, and 96 kHz, and both bounded editor-containment
checks passed. The editor probe intentionally terminates and reaps the worker
when the native editor does not return; this is failure-containment evidence,
not editor-window support or release qualification.

The bounded native-editor probe can be repeated with:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\acceptance\m06-vst2-editor.ps1
```

This verifies timeout containment and worker termination for the local
fixtures; it does not qualify their native editor windows.

The VST2 wrapper runs each ignored DLL independently through the contained
worker test and restores any pre-existing `AUDIOROUTER_VST2_FIXTURE` and
`AUDIOROUTER_VST2_SAMPLE_RATE` values. For a mixed user directory containing
MIDI, utility, or streaming DLLs, pass
`-SkipIncompatibleCandidates`; each rejected x64 candidate is reported and the
remaining audio-effect candidates continue independently. The default mode
still fails on the first x64 candidate regression, so ordinary acceptance does
not hide a broken effect. The fixture directory is local-only and is not part
of source or release artifacts. The wrapper also verifies every x64 candidate's
size and SHA-256 before and after the worker matrix, so a plugin that mutates
its own binary fails the acceptance rather than being recorded as compatible.

Chunk-state coverage can be run with the repository-owned fixture:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\acceptance\m06-vst2-state-fixture.ps1
```

The script compiles ignored x64 VST2 DLLs with `effFlagsProgramChunks`, plus a
`main`-only variant, and runs the verified worker acceptance for both. It
Processing and chunk-state restoration are covered at 44.1, 48, and 96 kHz;
the same run retains non-finite-output rejection and crash/hang containment.
It leaves no registered plugin or system audio changes.

See [SDK setup](sdk-setup.md) and [release notes](release-notes.md) for the
toolchain and current qualification boundaries.
## 2026-09-14 installed VST2 requalification

The explicitly selected installed binary `C:\\Program
Files\\VSTPlugins\\ReaPlugs\\reaeq-standalone.dll` passed the isolated
AudioRouter worker at 44.1, 48, and 96 kHz. The dedicated editor-thread
containment and supervised editor-timeout tests also passed. Its x64 SHA-256
(`c200e540c26ac793b43611aaceb4aa42cdd2829cdfbf0d60494716d9bdde8a7d`) and
file size were unchanged, and the harness restored its environment variables.
This is qualification of one user-installed VST2 effect only; it does not
establish redistribution rights or the full vendor/editor compatibility
matrix.

The supplied x64 TDR Nova VST2 binary also passed the isolated worker at
44.1, 48, and 96 kHz, including editor-thread containment and supervised
editor-timeout handling. Its SHA-256 remained
`4dfc5973416b4b23fa9351128b65e7b42547f6280436cce4cbf8aab1334e4e33`, and
temporary environment values were restored. This is compatibility evidence
for one supplied binary, not redistribution-rights or full vendor-matrix
evidence.

The supplied x64 BUSTERse VST2 binary also passed the isolated worker at
44.1, 48, and 96 kHz, including editor-thread containment and supervised
editor-timeout handling. Its SHA-256 remained
`580325343014664a61fd1c2d73e5424897a47199be5c5538da75c25a8d0261d3`, and
temporary environment values were restored. This is compatibility evidence
for one supplied binary, not redistribution-rights or full vendor-matrix
evidence.

On 2026-09-14, the installed ReaPlugs directory also passed the bounded editor
containment matrix for all 9 x64 DLL candidates. Each candidate passed both
the non-returning editor-thread and supervised editor-timeout tests through a
disposable worker. This validates containment behavior even for candidates
that are rejected by the separate audio-effect/state processing contract; it
does not make those candidates supported effects or establish editor GUI
compatibility.

## 2026-09-14 VST3 state-restore boundary

The native worker now converts a VST3 component's `kResultFalse` state-restore
response into the existing `StateUnsupported` protocol result, after restoring
the component's active and processing lifecycle. This prevents a vendor state
limitation from becoming a generic truncated-pipe crash while preserving the
host's explicit unsupported-feature handling.

The supplied x64 TDR Nova VST3 bundle passed the worker processing and
containment matrix with state restoration recorded as unsupported. The
supplied BUSTERse bundle still terminates before the initial worker handshake;
it is not recorded as compatible. These results are binary-specific evidence,
not a general vendor compatibility claim.

The supplied x64 COMPER VST3 binary also passed the isolated single-stream
worker acceptance. It exposes zero automatable parameters, which is valid for
an effect with fixed controls. Its auxiliary-bus layout was not qualified:
the generic probe requests a mono secondary bus while COMPER declares that bus
stereo. It is therefore recorded as single-stream-only compatibility, not as
multi-bus support.

## 2026-09-22 ReaEQ graph integration

The exact installed ReaEQ VST2 DLL above was added to a bounded AudioRouter
microphone-capture → gain → plugin → recorder/render graph. The isolated worker
reported `running`, zero failures, and the exact scan SHA-256. ReaEQ's worker
described 12 generic parameters, including `1-Gain` (parameter ID 1, default
0.25). A non-default value (0.75) was stored on the graph node and applied by
the worker; the separate local-DLL worker regression confirmed that changing
an exposed `*-Gain` value changes the processed output samples.

The guarded live NFR-02 run with that non-default setting detected 500/500
impulse pairs from the Focusrite loopback into VB-Cable at 136.783 ms p95
(160 ms threshold), with worker health clean and the DLL fingerprint
unchanged. The run is reference-machine evidence for ReaEQ only. It validates
AudioRouter's generic parameter controls; the vendor's own native editor
window is not wired into this UI build. It does not qualify other binaries,
third-party rights, attended listening in a receiving application, the broad
M06 compatibility matrix, W2 timing/soak, or release availability.

The final wrapper assertion rerun passed the same non-default parameter at
500/500 pairs and 139.115 ms p95, including an explicit parameter-acknowledge
check and unchanged device/plugin identities. The unchanged no-plugin route
also passed 500/500 at 115.155 ms p95 after the bounded queue-depth adjustment.

A second installed effect, `reacomp-standalone.dll`, also ran in the same live
graph with `running` worker health, zero failures, unchanged SHA-256
`4c0862ab3cfd8a0345481b4792c07bf8d5a9761014f217d4e13669bf8143c7a0`, and
500/500 pairs at 124.283 ms p95. That adds a second local binary-specific
integration result; it is not an unrestricted compatibility claim for the
remaining VST2/VST3 inventory.

## Selecting an effect in a VST3 module

When a saved plugin selects a class ID, AudioRouter requires that class to
exist in the installed binary. It refuses a missing class rather than loading
another effect from the module. Scan the plugin again and select its current
class; review its settings before playing. A replacement effect may have
different parameters, saved state and input buses.
