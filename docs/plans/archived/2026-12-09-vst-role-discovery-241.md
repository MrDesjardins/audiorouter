# VST effect and instrument discovery (#241)

## Objective and reproduction

[Issue #241](https://github.com/MrDesjardins/audiorouter/issues/241) reports
FabFilter VST3 effects added with MIDI-instrument ports, and Roland Cloud,
Kontakt 8 and Edirol Orchestral instruments added with effect ports. The
isolated worker then refuses the role selected by the inventory. Requirements:
PLUG-01/02/05/07, SEC-07/12, AUTO-18. The report is against the current
release-era workflow (exact installed version was not supplied).

`plugins.scan` currently infers role from VST3 sidecar metadata or strings in
the PE image; raw strings can occur in an effect without declaring any
instrument class. The VST2 synth flag is only available after the plugin
entry point runs. Load-time learning can promote a binary to instrument but
cannot correct a false instrument, and remembered inventory is a separate
snapshot. See the prior [TDR Nova repair](2026-11-24-vst-completion-work.md)
and [VST2 limit](../active/evidence/2026-11-24-vst-plans-audit.md#residual-caveats-checked).

## Execution and validation

1. Pin both directions using Windows worker fixtures: an effect with
   misleading VST3 metadata or bytes, a VST3 synth without a usable hint,
   and a VST2 synth before its first use. Check exact class selection where
   one module declares multiple classes.
2. Use role information from the existing isolated worker boundary, at
   an explicit scan, before publishing inventory. Preserve identity
   verification, bounded scan time, audio servicing, and the separation of
   passive inventory reads and explicit scans. Do not infer a verified role
   from crashes, timeout or unrelated loader errors.
3. Verify through control dispatch, then check how the tool library builds
   nodes from the result and how REST and default MCP present it. Keep the
   recovery guidance accurate for already-added nodes and remembered scans.
4. Build and exercise Windows worker fixtures; run affected Rust, UI and
   contract checks, documentation acceptance and independent reviews.

Windows with both Rust MSVC targets, the VST3 SDK and CMake is available.
The reporter's licensed binaries and saved route have not been supplied;
fixture evidence cannot establish their exact compatibility. A desktop
shell is already running on this machine; independent worker verification
can proceed without starting another shell or touching the owner's route.

Baseline (Windows, Rust 1.96.0): existing AGain fixture and VST3 worker
passed `cargo test --locked -p audiorouter-plugin-host --test vst3_instrument
a_vst3_effect_is_refused_as_an_instrument_with_its_own_reason -- --ignored
--exact --nocapture`. This establishes the real wrong-role refusal, not a
reproduction of the reporter's commercial binaries. Documentation acceptance
passed (372 files, 2210 local links). The no-feature Rust build warned about
`unused_mut` in the VST2 worker multi-bus output; inspect its fixture-only
use while changing that worker.

Rollback: revert the repair on its own branch. Preserve saved node roles,
connections and plugin state; users deliberately replace incorrectly added
nodes after rescanning rather than silently changing a graph's topology.

Implementation decision: use the existing explicit `pluginScan` operation
and Windows worker isolation for role discovery, with no editor or audio
processing. A VST3 factory can report more than one audio class; carry the
role for the class selected rather than using a module-wide boolean to open
every class. Read-only metadata inspection and inventory reads remain passive.
This implements the isolated scan already called for by PLUG-02 and SEC-07;
the old guide described the previous metadata-only behavior.

Implementation checkpoint: the worker's dispatcher fixture run on Windows
classified an AGain effect despite an instrument sidecar, identified the
mixed mda bundle despite an effect-only sidecar, activated both exact mda
roles in real workers, and identified the VST2 synth on its first scan.
The API reference and public REST catalog now describe the scan as an
external operation. Documentation acceptance passed (372 Markdown files,
2210 local links).

Additional Windows fixture results from implementation: mixed mda x86 and
x64 exact class activation, VST2 shell enumeration and state, bounded VST2
hang at approximately 10 s with a subsequent candidate still discovered, and
both VST3 worker host self-tests passed. The control library reported 554
passed/33 ignored and plugin-host reported 128 passed. The focused UI run
reported 178 passed. Separately, the orchestrator passed the shell OpenAPI
test, shell strict Clippy, UI lint, contract drift (159 methods), and a
default `list_plugins` MCP test that checks per-class role data survives both
the all-folders and one-folder paths with a read-only grant.

First independent review found a hybrid VST3 compatibility gap, default
class selection differences, stale pre-upgrade and overlapping entries that
could still be added, and saved routes losing their attestation on a partial
scan. Fix and verify those cases before branch publication. The two other
review findings have targeted Windows regressions: the PE export gate bounds
the name and section walk and observes scan cancellation; an oversized
inventory fails before replacing earlier results, which still fit through
the real framed dispatcher. The workspace run passed its unit and integration
tests but hit CLI doctest E0463 while shared artifacts were changing. The
standalone CLI doctest rerun passed. Repeat on the finished branch.

Follow-up review and verification: the SDK Note Expression Text class
(`Fx|Instrument`, MIDI input and no audio input) scans and activates as an
instrument; the Unicode-only hybrid insert scans and processes as an effect.
Legacy defaults are shared by playback, parameters and bus discovery. New
VST3 nodes require an exact class, including through `sessions.create`;
targeted shell scans no longer restore an unrelated older scan verdict.

Rebased on `origin/main` at `c59b461aa`. Full Windows workspace tests and
doctests passed after rebase; after the final dispatch fix, 558 control tests
passed with 33 opt-in cases ignored, and the misclassification and timeout
fixtures passed again using the real workers (timeout case 10.18 s). Shell
tests passed (202 / 5 ignored), both strict Clippy and format checks passed,
and 1323 UI tests, typecheck, lint, i18n, and contract drift passed. Edge:
33 VST instrument/inspector/recovery/sidechain tests passed; the three slow
scan cases passed on rerun after aligning their assertion with the new retry
copy. Vite's runner deprecation and React Flow's attribution notices use
unchanged repository configuration; replacing the loader and changing global
attribution are outside this repair. Documentation acceptance passed (377
Markdown files, 2231 local links). No packaged shell, commercial plugin or
audio hardware run was claimed.

## 0.0.38 release

The owner approved opening [PR #243](https://github.com/MrDesjardins/audiorouter/pull/243)
and requested a version bump, publication, and a reply to the reporter.
Release scope: app-only Windows x64 per-user MSI preview (DIST-02/07/08,
SEC-11, ENG-04). The 24 checks at `81364386a` had no annotations and the
required gate passed. Merged source `394c432e86bb2f5de08e171538b25f91c23cf910`
was identical to the reviewed head and tagged `v0.0.38`.

Windows release evidence (2026-12-07 UTC): a clean tag clone with pinned
SDK and Rust 1.96.0 ran `create-draft-release.ps1 -Tag v0.0.38 -AppOnly
-PerUserMsi` with explicit notes and output paths. The verifier passed and
all 16 GitHub digests matched the verified manifest. After the owner closed
their app, `cargo test --locked -p audiorouter-transport --test
fresh_install_shell -- --ignored --nocapture` passed against the packaged
shell payload using a fresh profile (backend response at 501 ms). The EXE
was newer than the embedded UI bundle. Vite's bundle-size warnings are
advisory for the current split and do not affect the verified payload.

[0.0.38](https://github.com/MrDesjardins/audiorouter/releases/tag/v0.0.38)
was published as an unsigned experimental prerelease at 03:38:29 UTC.
The signed update feed verified locally, and the public HTTPS downloads
matched the local files: MSI SHA-256
`6694525d3b2c073e956900398b5f5bde1c3f3ac3ad8ed2e5420b37dfb3120914` and
`latest.json` SHA-256
`9dc0301a532e4c4339e7e39508b4e68851fb1ac6ff7ff2cefdab36fe8b0515ba`.
The reporter was asked on #241 to rescan, replace wrong-type blocks and
reopen the editors. The reporter's retest is recorded below.

Rollback: the 0.0.37 installer remains available; if publication must be
recalled, remove the new update feed and unpublish the preview. Full M08
qualification remains separate.

## Reporter confirmation and completion

On 2026-12-07 at 05:29:30 UTC, Zsongli
[confirmed the fix](https://github.com/MrDesjardins/audiorouter/issues/241#issuecomment-7472790924):
"It's all working correctly on v0.0.38." This closes the requested reporter
retest for #241, covering the reported FabFilter effect and Roland Cloud,
Kontakt 8 and Edirol Orchestral instrument classification problem. The issue
is closed as completed. The reply supplies no exact plugin versions or
per-plugin measurements; it is reporter evidence, not a new local census,
sound-quality qualification or full M08 pass.

Documentation reconciliation (2026-12-09, ENG-04): preserve the existing
release evidence, record the confirmation, update compatibility/release notes,
archive this completed plan and remove its active-queue entry. Verify with
`tests/acceptance/docs.ps1`, `git diff --check` and complete diff review.
Windows validation passed: documentation acceptance checked 377 Markdown
files and 2235 local links; whitespace checks and complete task diff review
passed. No runtime checks were rerun for this documentation-only update.
Rollback: revert only this documentation reconciliation, retaining the
pre-existing release-record edits. Next: continue the independent MCP
discovery/setup work in the active index; no further #241 work is queued
unless a new reproduction is reported.
