# Documentation map

Status: guarded Windows user-mode evidence; task index reconciled 2026-12-04. The
[active plan](plans/active/current.md#where-things-stand) lists current
priorities, the open owner and hardware gates, and the execution plans that
remain active; the earlier chronological history and the completed November
execution plans are archived under [plans/archived](plans/archived/README.md).
Requirements describe intended behavior unless the active plan, an archived
record or evidence explicitly records implementation and verification. Numeric budgets remain acceptance targets until measured.
Portable tests do not imply packaging, signing, attended UI,
physical-latency or hardware gates. The AudioRouter-owned driver track was
reopened by DEC-18 (2026-10-05); current app releases still use existing
third-party endpoints until the separate signed-driver gates pass.

## How to read the specification

For generated input/output signal checks and the Dehum preservation regression,
see [deterministic audio qualification](operations/deterministic-audio-tests.md).

Read 01–04 first, then the feature areas needed for a milestone. `MUST`/`shall` denotes a required release condition at the assigned milestone. `SHOULD` denotes a documented preference that can be varied with evidence. `Future` is excluded from v1. A requirement ID identifies the entire numbered item, including its subordinate conditions. Examples are illustrative unless explicitly identified as acceptance fixtures.

| File | Responsibility | Delivery owner |
| --- | --- | --- |
| [01 Product](spec/01-product.md) | Outcomes, scope, platform, release tiers | M00–M08 |
| [02 Workflows](spec/02-workflows.md) | Golden routes, exclusions, acceptance stories | M03–M08 |
| [03 Architecture](spec/03-architecture.md) | Processes, realtime boundary, stack, ownership | M00–M02 |
| [04 Graph](spec/04-graph.md) | Domain entities, channels, bypass, atomic edits | M01–M02 |
| [05 Windows capture](spec/05-windows-capture.md) | Hardware, apps, loopback, rebinding | M00/M02/M03 |
| [06 Virtual devices](spec/06-virtual-devices.md) | Endpoint model, driver, persistence, pass-through | M00/M03/M08 |
| [07 Processing](spec/07-processing.md) | Built-in DSP, pitch, VST hosting, failure policy | M04/M06 |
| [08 Recording](spec/08-recording.md) | Files, branches, formats, recovery, library | M04 |
| [09 Interface](spec/09-interface.md) | Canvas, onboarding, accessibility, status | M05 |
| [10 API](spec/10-api.md) | Discovery, transactions, events, error contracts | M01/M07 |
| [11 CLI and MCP](spec/11-automation.md) | Headless parity, tools, automation examples | M01/M07 |
| [12 Persistence](spec/12-persistence.md) | Sessions, migrations, startup, crash recovery | M01/M07 |
| [13 Security](spec/13-security.md) | Local trust, consent, plugin and driver boundaries | M01/M03/M06/M07 |
| [14 Quality](spec/14-quality.md) | Measurable budgets, test matrix, release evidence | M00–M08 |
| [15 Delivery](spec/15-delivery.md) | Sequence, traceability, decisions, risks, sources | M00–M08 |
| [16 Local HTTP](spec/16-local-http-api.md) | Optional localhost REST, API tab, Swagger, token and bounds | M05/M07/M08 |
| [17 Virtual cable](spec/17-virtual-cable.md) | AudioRouter-owned Cable A–H (up to 8): driver, bridge, helper, install, integration (DEC-18) | M03 driver track |

## Operational runbooks

[Route size and performance](operations/route-size-performance.md) charts how
audio, editor and save times grow with the number of tools on a route.

The [database recovery guide](operations/database-recovery.md) explains desktop
backups, explicit corruption restoration, preserved originals and access reset.

The [editor invariant catalog](operations/editor-invariants.md) records state
ownership, layout/history rules and the executable regression coverage.
The [production UI checks](operations/production-ui-tests.md) cover optimized
adapters, usable-canvas readiness, uncaught errors and retained evidence.
The [interface language workflow](operations/ui-localization.md) explains the
per-language catalogs, adding a language, the validation and audit commands,
the plain-word glossary and the fluent-review queue.

The [verification runbook](operations/verification.md) documents shared local/CI
profiles, check selection, evidence, guarded audio and merge-gate rollout.

The [plugin census](operations/plugin-census.md) lists the plugins the isolated
workers actually ran, with the recorded quirk of each failure. The
[VST qualification runner](operations/vst-qualification.md) rebuilds the
workers and test plugins and runs every real-worker VST test that needs no
installed plugin, locally or nightly in CI.

The [development quickstart](operations/quickstart.md) gives the safe toolchain,
acceptance, CLI, UI, MCP, and troubleshooting path for the current repository
state.

Documentation can be checked without dependencies or writes with
`powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\acceptance\docs.ps1`.
The check validates local link targets, heading anchors, and balanced fenced
code blocks.

The [headless runbook](operations/headless-runbook.md) documents the implemented CLI/MCP plan, backup, restore, and recovery boundaries. It distinguishes portable control-plane evidence from native audio, driver, signing, and installer requirements.

The [ChatGPT MCP example](operations/chatgpt-mcp-example.md) illustrates setup
in AudioRouter and ChatGPT, then shows a real session-list request, radio voice
route creation and the resulting session in AudioRouter.

The [local Cowork guide](operations/cowork-mcp.md) explains the exported plugin,
read-only enrollment, local-versus-cloud boundary and revocation.
The [local assistant setup guide](operations/local-mcp-clients.md) covers
Codex, Claude Code, Claude Desktop Chat and local ChatGPT desktop, including
how to keep existing settings and verify a first read.

The [SDK and native toolchain setup](operations/sdk-setup.md) explains the
source-distributed VST3 SDK checkout and the installed Windows SDK/WDK build
dependencies.

The [API reference](operations/api-reference.md) lists every discovered public
method, permission, side-effect class, node type, and preset; use `schema
--json` for the exact machine-readable contracts.

The [virtual cable VM guide](operations/virtual-cable-vm-guide.md) is the
first-time, step-by-step setup of the VirtualBox test VM and every test
session. The [virtual cable test procedure](operations/virtual-cable-testing.md) takes
the AudioRouter-owned cable (DEC-18) from a test-signed VM to a
Microsoft-signed package on the main PC and beta testers; the
[signing runbook](operations/virtual-cable-signing.md) covers the paid
Microsoft steps, and the [virtual cable plan](plans/archived/2026-11-24-virtual-cable.md)
lists the work packages. The current driver investigation uses the
[automatic direct audio diagnostic](operations/virtual-cable-direct-audio.md)
for bounded direct cable runs; sustained runs need the user-run
[native VT-x session](operations/virtual-cable-native-vtx-session.md)
(hypervisor off for one boot, with the exact restore steps for WSL and
Memory Integrity) or a bare-metal test PC. The [cable latency diagnostic](operations/virtual-cable-latency.md)
prepares VCAB-25 measurement through a bridge pass-through.
For agent continuation, start with the [detailed driver handoff](plans/archived/2026-11-24-virtual-cable-agent-handoff.md)
and then the [virtual cable plan](plans/archived/2026-11-24-virtual-cable.md), whose
Objective section has the latest candidate, evidence and open gates.

The [release qualification checklist](operations/release-qualification.md)
records the reproducible unsigned artifact flow, recovery expectations, and
the native/signing/installer gates that remain open.

The [distribution runbook](operations/distribution.md) states current installer
and release availability. The
[Windows distribution plan](plans/archived/2026-10-03-windows-distribution.md) now records
the DEC-17 M08 scope and remaining install/publication evidence.

The [development release notes](operations/release-notes.md) summarize the
current tested snapshot, supported boundary, known limitations, and safety
conditions without claiming a releasable installer.

The [audio health log guide](operations/audio-health-log.md) explains the
per-minute `audioHealth` record: queue depths, underruns, clock-drift
corrections and how to tell which device stalled.

The [privacy and permissions guide](operations/privacy-permissions.md) explains
the local trust boundary, grant scopes, recording/capture limits, and safe
diagnostics handling. The [plugin compatibility snapshot](operations/plugin-compatibility.md)
records the verified local VST3 fixture, gated x64 VST2 observations, and the
remaining execution limits. [Bring your own plugins](operations/bring-your-own-plugins.md)
is the user guide for installing, scanning, adding and troubleshooting VST3,
VST2 and UAD plugins; the [UAD support plan](plans/future/uad-plugin-support.md)
lists the proposed work to support every UAD product family.

## Plans versus specifications

- [Active](plans/active/current.md): current priorities, open gates and links to active execution plans. Start here when resuming work.
- [Archived](plans/archived/README.md): completed or superseded execution plans, including what actually happened.
- [Future](plans/future/README.md): deliberately deferred features and conditions for reconsidering them.
- [Milestones](spec/15-delivery.md#milestone-sequence): stable implementation contracts. They do not move when execution plans are archived.

The repository-level [AGENTS.md](../AGENTS.md) governs the entire development lifecycle and records evidence-backed lessons. Do not use session transcripts as a substitute for updating these documents.

## Starting implementation

To continue implementation, read `AGENTS.md`, the relevant milestone, and the [active plan](plans/active/current.md). Report measured Windows evidence separately from portable or simulated evidence. Do not infer driver installation, signing, or machine audio changes from a successful compile or unit test.
