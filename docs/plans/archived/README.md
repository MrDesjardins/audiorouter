# Archived plans

The UI redesign sub-plan below completed its own implementation scope and is
archived as such; the superseded VB-Cable-first rebaseline is retained as an
execution-history record, not as a completed milestone. Neither entry closes
the attended Windows accessibility/hardware/release gates tracked in the
active plan.

This directory stores dated execution records, not copies of the entire specification. Use filenames such as `2026-09-05-M00-feasibility.md` when a milestone actually finishes; the example date is not a claim that M00 is complete.

Each archived plan shall include original objective and scope, requirement IDs, implementation summary, decisions and superseded assumptions, test environment/commands/results, evidence/artifact links, unresolved known limitations, rollback/migration notes, and handoff. A plan abandoned or superseded before completion must say so explicitly and link to its replacement.

Keep an index below with date, milestone/task, outcome, and path. Do not move stable files from `docs/spec/` or `docs/milestones/`; other documents link to them. Never archive a blocked task as completed or use an archive entry as a substitute for missing Windows evidence.

## Index

- **2026-12-09 — VST role discovery (#241):** fixed in #243, released in
  0.0.38 and confirmed working by the reporter on 2026-12-07. Exact commercial
  plugin versions were not supplied; broader qualification gates remain separate.
  [Record](2026-12-09-vst-role-discovery-241.md).

- **2026-12-05 — Local MCP completion:** session pagination and role/recipe
  guidance repaired, Cowork preflight fixture corrected, real default-role
  edit/revocation coverage strengthened. Workspace/shell/UI suites, native
  generated-command checks, owner-profile read and owner visual confirmation
  passed. Remote and hardware/release gates are separate.
  [Record](2026-12-05-local-mcp-completion.md).

- **2026-12-05 — Future-folder cleanup:** moved delivered/promoted proposals
  out of the deferred queue: [Soundboard](2026-12-05-soundboard-tool.md),
  [sound library](2026-12-05-soundboard-sound-library.md),
  [Fun Voice Changer](2026-12-05-voice-effects.md),
  [0.0.21 review fixes](2026-12-05-review-fixes-0.0.21.md),
  [tool guides](2026-12-05-tool-guide-property-videos.md),
  [UX assessment](2026-12-05-ux-improvement-2026-11-02.md), and
  [OBS/Discord proposal](2026-12-05-obs-discord-integration.md).
  Original design history is preserved; remaining acceptance gates stay in
  the active plan. Discord RPC remains deferred.

- **2026-12-04 — Task-document reconciliation:** replaced the growing active
  chronology with current actions and prerequisite gates. The full prior page,
  including failures and exact-build limits, is [preserved as history](2026-12-04-active-plan-history.md).
  No driver plan, VM or release policy changed.
- **2026-12-04 — Recorder/comparison:** #208 implementation and post-merge
  qualification complete; schema-v5 rollback notes retained.
  [Record](2026-12-04-recorder-comparison-review.md).
- **2026-12-04 — Recovery consistency:** A5-A9 repairs complete; broader
  hardware/endurance gates stay separate. [Record](2026-12-04-recovery-state-consistency.md).
- **2026-12-04 — App-only 0.0.33 candidate:** superseded by subsequent
  releases, not a new release-ready claim. [Record](2026-12-04-app-candidate-integration.md).
- **2026-12-04 — 0.0.34 local preview:** superseded by the published release
  and native retest. [Record](2026-12-04-release-0.0.34-preview.md).
- **2026-12-04 — 0.0.34 release/investigations:** published release history,
  including Defender failures and MSI prototype outcomes; newer exact-build
  evidence owns the current package. [Record](2026-12-04-release-0.0.34.md).
- **2026-12-04 — Website refresh:** #213 implementation merged; human fluent
  review remains open. [Record](2026-12-04-website-i18n-and-screenshots.md).
- **2026-12-04 — UI Round 32:** #211 repairs merged; superseded by Round 33.
  [Record](2026-12-04-ui-quality-round-32.md).
- **2026-12-04 — UI Round 33:** browser repairs merged; F1/F3/F6 later passed
  on their exact candidate. Human visual/first-use/fluent/independent reviews
  remain open. [Record](2026-12-04-ui-quality-round-33.md).
- **2026-12-04 — Frontend/app qualification:** implementation and bounded
  qualification complete; remaining human/release gates stay in the active
  gate list. [Record](2026-12-04-ui-app-qualification.md).

- **2026-12-01 — Protocol 1.2 driver night (0.2.9):** 1.1↔1.2 pairings
  passed on compatibility. The Verifier repro (4 × 600 s fuzz) passed. The
  628-minute tagged pool passed at 0 MiB/h. The 30-minute Verifier rounds
  were lost to a NEM stall. Two harness defects were fixed. No gate was
  waived; host-load verdicts are REVIEW (memory).
  [Execution record](2026-12-01-driver-night.md).

- **2026-11-29 — Bounded driver night:** campaign ended and workloads stopped;
  six-hour tagged memory and fuzz controls passed, host-load restart windows
  repaired. Final short repro was VM-stalled and incomplete; no driver gate
  waived. [Execution record](2026-11-29-driver-night.md).

- **2026-11-16 — Active-plan consolidation:** completed November execution plans
  and the former active plan's chronological history were archived; the active
  plan is now a short priorities page. History:
  [Active-plan history](2026-11-16-active-plan-history.md).

- **2026-11-09 — Code review fixes:** all thirteen findings fixed and locally
  qualified, preserving network-path-only HTTP policy; PR approval pending.
  [Execution record](2026-11-09-code-review-fixes.md).

- **2026-11-07 — UI Round 27:** native browser shortcuts repaired and exercised;
  dropdown/density/loading evidence recorded. Attended M05 gates and scores
  remain open. [Execution record](2026-11-07-ui-round-27.md).

### 2026-11-24 owner-requested consolidation

The owner asked for every active plan to be finished or archived. Agent work is done;
open gates, including failed checks, are in
[human-gated tasks](../active/human-gated-tasks.md). An entry here passes no gate.
The former active page is kept as [history](2026-11-24-active-plan-history.md).

| Plan | Outcome and what stays open | Path |
| --- | --- | --- |
| REST API and MCP quality review (2026-11-21) | All findings fixed; assistant-recording and rename decisions and live checks | [Record](2026-11-24-api-mcp-quality.md) |
| MCP setup and connection UX — active execution plan | Shipped in PR #114; packaged look, owner profile and ChatGPT checks | [Record](2026-11-24-mcp-setup-ux.md) |
| Code-scanning alert remediation — 2026-10-26 | Zero open alerts; no gate remains | [Record](2026-11-24-code-scanning-remediation.md) |
| Delegation brief: app-only release qualification | Superseded delegation brief; release checks | [Record](2026-11-24-delegate-release-qualification.md) |
| Delegation brief: finish VST2/VST3 compatibility | Superseded delegation brief; VST owner checks | [Record](2026-11-24-delegate-vst-compatibility.md) |
| Issue #136 - VST experience investigation and execution plan | Software scenarios covered; reporter evidence is BLOCKED and eye/ear checks | [Record](2026-11-24-issue-136-vst-experience.md) |
| Issue #136 - VST2 chain matrix with Blue Cat PatchWork | Non-Blue-Cat matrix done; the attended Blue Cat rerun | [Record](2026-11-24-issue-136-vst2-chain-matrix.md) |
| Issue 149 supplied-session verification | Portable coverage complete; the reporter-PC run | [Record](2026-11-24-issue-149-session-verification.md) |
| Active plan: OBS and Discord as a premium experience (2026-10-23) | Implementation merged; real OBS and Discord acceptance | [Record](2026-11-24-obs-discord.md) |
| AudioRouter execution plan after the game | Packages reconciled to their owning plans; remaining owner gates | [Record](2026-11-24-post-game-execution.md) |
| Open PR integration (2026-11-22) | PRs #176 to #180 merged; no gate remains | [Record](2026-11-24-pr-merge.md) |
| Release 0.0.32 candidate preparation | Preparation done, not published; tag and publication | [Record](2026-11-24-release-0.0.32.md) |
| Plan: app-only release qualification | Agent qualification done, RQ-05 partial; attended, hardware and Defender gates | [Record](2026-11-24-release-qualification.md) |
| Plan: sign the Windows release and publish it on GitHub | Parked, not executed; the purchase and Microsoft verdict | [Record](2026-11-24-release-signing-and-publication.md) |
| UI code review, 2026-11-22 | Findings merged in PR #176; attended instrument and audio checks | [Record](2026-11-24-ui-code-review.md) |
| UI language support plan | Implementation complete; fluent review, Narrator, scaling and live checks | [Record](2026-11-24-ui-localization.md) |
| UI quality review — 2026-11-03 | Agent rounds done; participant study, Narrator and attended checks | [Record](2026-11-24-ui-quality-review.md) |
| Active plan — AudioRouter virtual cable (DEC-18) | NOT passed: Stage A failures stand; VM, signing and bare-metal work | [Record](2026-11-24-virtual-cable.md) |
| Active plan — virtual cable driver review fixes (2026-11-10, owner request) | NOT passed: Stage A freeze, A/B and live-update failures stand; VM runs | [Record](2026-11-24-virtual-cable-review-fixes.md) |
| Virtual-cable driver handoff | Pointer only; virtual-cable gates | [Record](2026-11-24-virtual-cable-agent-handoff.md) |
| VST compatibility completion — work plan (2026-11-14) | Agent work done; owner, hardware and vendor checks | [Record](2026-11-24-vst-completion-work.md) |
| Full VST2 and VST3 compatibility | Agent work done; owner, hardware and vendor checks | [Record](2026-11-24-vst-full-compatibility.md) |
| VST work: handoff for the next agent (2026-11-14) | Historical handoff; VST owner checks | [Record](2026-11-24-vst-handoff.md) |
| MIDI input and instrument plugins: design (phase P8b) | Design implemented; hardware MIDI and listening checks | [Record](2026-11-24-vst-midi-instruments-design.md) |
| VST owner checks (open, 2026-11-18) | Moved in full; its checks are unrun | [Record](2026-11-24-vst-owner-checks.md) |
| Application quality and regression prevention | Agent slices done; decisions, endurance and live evidence | [Record](2026-11-24-application-quality.md) |

### 2026-11-16 consolidation

Completed November execution plans moved out of `docs/plans/active/` on
2026-11-16. Their residual owner and hardware gates are listed in the
[active plan](../active/current.md#open-owner-gates).

| Date | Milestone / task | Outcome | Path |
| --- | --- | --- | --- |
| 2026-11-15 | Three-day code review and repairs | Merged in PR #158; attended M07/M08, driver-helper and load-controlled UDP gates remain open | [Execution record](2026-11-15-code-review-repairs.md) |
| 2026-11-15 | Device binding recovery | Merged in PR #154; physical reboot/re-enumeration and attended audio/Narrator gates remain open | [Execution record](2026-11-15-device-binding-recovery.md) |
| 2026-11-14 | Live parameter autosave | Merged in PR #150; attended Mute/Fun Voice Changer recording remains open | [Execution record](2026-11-14-live-parameter-autosave.md) |
| 2026-11-13 | Resilience audit and implementation | Read-only audit; RES-1 to RES-9 repaired in PR #147. RES-10/11 and RES-6 timings remain open | [Audit](2026-11-13-resilience-audit.md), [implementation](2026-11-13-resilience-implementation.md) |
| 2026-11-12 | High and medium audit repairs | Merged in PR #142; STO-4 stayed unconfirmed | [Execution record](2026-11-12-audit-repairs.md) |
| 2026-11-12 | CI selection and parallel execution (CI speed) | Merged in PR #143; post-merge cache and nightly-inventory observations remain open | [Execution record](2026-11-12-ci-speed.md) |
| 2026-11-11 | Bug audit by feature | Reference audit; high/medium findings repaired in PR #142, low findings remain unfixed | [Audit record](2026-11-11-bug-audit.md) |
| 2026-11-11 | Plugin worker packaging and copyable errors | Merged in PR #139 and folded into the VST work (PR #152) | [Execution record](2026-11-11-plugin-reliability.md) |
| 2026-11-11 | Update-check hardening | Merged in PR #140; a real auto-updater stays deferred in `future/` | [Execution record](2026-11-11-update-check-hardening.md) |
| 2026-11-11 | Audio latency and clock-drift repair | Merged in PR #137; owner listening, real-session health log and live continuity gates remain open | [Execution record](2026-11-11-audio-latency.md) |
| 2026-11-09 | CI and quality nightly repair | Repairs landed via PR #134; hosted-nightly evidence remains open | [Execution record](2026-11-09-ci-quality-repair.md) |

Earlier records:

| Date | Milestone / task | Outcome | Path |
| --- | --- | --- | --- |
| 2026-11-05 | Release 0.0.27 | Published unsigned app-only experimental prerelease; signing, driver and attended release gates remain open | [Execution record](2026-11-05-release-0.0.27.md) |
| 2026-11-04 | Repository code reviews (2026-11-01 and 2026-10-07) | Review records reconciled with current main; implementation findings completed or superseded. Large-library service timing, commercial-plugin latency, attended accessibility/usability, native audio and release gates remain open in the active plan | [2026-11-01 review](2026-11-01-repository-code-review.md), [2026-10-07 review](2026-10-07-repository-code-review.md) |
| 2026-11-04 | UX-01/02/03/04/05 source slices, setup check and integration | Source implementation integrated; participant, Narrator/scaling, native/export, performance and M05/M08 acceptance remain open in the active plan | [session safety](2026-11-02-ux-session-safety.md), [setup actions](2026-11-02-ux-setup-actions.md), [state clarity](2026-11-02-ux-state-clarity.md), [onboarding/recovery](2026-11-02-ux-onboarding-recovery.md), [accessibility](2026-11-02-ux-accessibility.md), [setup check](2026-11-02-setup-check.md), [integration](2026-11-02-earlier-review-integration.md) |
| 2026-11-01 | Maintenance 0.0.13 to 0.0.26 (former `active/current.md`) | Execution history moved verbatim when the active plan became a short current-state document; not all sections are complete, and their open items are listed in the active plan's "Open owner gates" and the code-review fixes plan | [Execution record](2026-11-01-maintenance-0.0.13-to-0.0.26.md) |
| 2026-11-01 | Soundboard tool and sound library | Delivered and released in 0.0.25/0.0.26 (owner: done); Explorer drop, continuity, fresh install, attended Stream Deck and library listening gates remain open | [Execution record](2026-11-01-soundboard.md) |
| 2026-11-01 | Output Switch | Merged in PR #61 and released since 0.0.21; owner hardware test remains open | [Implementation record](2026-11-01-output-switch.md) |
| 2026-11-01 | Wave Link parity, first round | Level target zone, hidden devices, app groups, Sound Check and Output Switch merged; "listen to any mix" not authorized | [Execution record](2026-11-01-wave-link-parity-first-round.md) |
| 2026-10-31 | Release 0.0.25 preparation | Superseded, not published: the draft release was replaced by 0.0.26, which carries its contents | [Preparation record](2026-10-31-release-0.0.25.md) |
| 2026-10-28 | Release 0.0.24 | Published unsigned app-only prerelease; clean-machine and hardware gates remain open | [Preparation record](2026-10-28-release-0.0.24.md) |
| 2026-10-31 | Release 0.0.26 | Published unsigned app-only prerelease; tagged package, native editor/drop and public download verification passed; hardware/install gates remain open | [Execution record](2026-10-31-release-0.0.26.md) |
| 2026-10-15 | Stream Deck core integration | Core plugin packaged with AudioRouter and confirmed working well by the owner; optional extensions remain separately deferred | [Execution record](2026-10-15-stream-deck-core.md) |
| 2026-10-15 | Siege footstep and drone EQ | Measured EQ/dynamics chain applied to the owner's session; no product implementation remains | [Session record](2026-10-15-siege-footstep-eq.md) |
| 2026-10-15 | Graphic EQ guide audio level | Raised monitor gain to 50% with peak protection; focused Edge playback regression passes | [Execution record](2026-10-15-graphic-eq-guide-audio-level.md) |
| 2026-10-15 | Tool teaching and sidebar spacing | All 35 tutorials/sample examples revised; compact help and measured tab padding; 10 Edge checks pass; desktop packaging pending app close | [Execution record](2026-10-15-tool-teaching-and-sidebar-spacing.md) |
| 2026-10-15 | Synchronized tool guide playback | One timeline per relevant guide; Recorder/Mixer/Meter examples, ten practical Graphic EQ band explanations, guide audit and Edge suite pass | [Execution record](2026-10-15-synchronized-tool-guide-playback.md) |
| 2026-10-15 | All-tool guide visuals and synthetic audio | 35 tool guides aligned to their controls; opt-in synthetic audio and Edge verification pass; no publication or app audio qualification | [Execution record](2026-10-15-all-tool-guide-audio.md) |
| 2026-10-14 | Workbench organization, themes and visual tool guides | Implementation complete; 535 UI tests, 46 three-theme Edge checks, 82 shell tests (4 ignored), guide coverage audit and rebuilt desktop shell pass; public website publication remains separate | [Execution record](2026-10-14-workbench-organization-and-visual-guides.md) |
| 2026-10-14 | M05 header/canvas usability and mute controls | Implementation complete; 527 UI tests, 80 shell tests and 13 Edge checks pass; three-theme screenshots reviewed; rebuilt tray observation remains open | [Execution record](2026-10-14-header-canvas-usability.md) |
| 2026-10-12 | Release 0.0.16 | Published unsigned experimental app-only prerelease; full local suites, fresh-install and public downloads verified; CI maintenance follow-up and attended Cowork/full M08 gates remain active | [Execution record](2026-10-12-release-0.0.16.md) |
| 2026-10-12 | Local Cowork plugin export | Local implementation and CLI/pipe/UI qualification complete; attended Cowork import/tool-use gate remains active | [Execution record](2026-10-12-local-cowork-plugin.md) |
| 2026-10-12 | ChatGPT MCP setup repair | Completed local compatibility/runtime repair; user confirmed plugin setup and supplied a successful read/write screenshot example. Denied-scope/lifecycle qualification remains active. | [Execution record](2026-10-12-chatgpt-mcp-setup-repair.md) |
| 2026-10-11 | Generic MCP UI flow correction | Completed: local MCP, OpenAI tunnel and Cowork boundaries clear; state-aware controls and three-theme UI verified. Remote MCP remains future work. | [Execution record](2026-10-11-generic-mcp-ui-flow.md) |
| 2026-10-11 | WP-10 virtual-cable UI implementation | Host implementation complete; attended app/VM and signed-package gates remain active | [Execution record](2026-10-11-WP-10-virtual-cable-ui.md) |
| 2026-10-11 | Virtual-cable driver handoff (2026-10-10 version) | Superseded, not completed; newer state and next work are in the active plans | [Historical handoff](2026-10-11-virtual-cable-driver-handoff-superseded.md) |
| 2026-10-07 | Maintenance: release 0.0.12, website, CI on Windows, code review P0/P1 | Completed sections moved from the active plan; their attended and Windows-only open items stay in the active plan | [Execution record](2026-10-07-maintenance-0.0.12-to-code-review.md) |
| 2026-10-05 | Release 0.0.13 (backend panic recovery) | Published unsigned prerelease; exact-package first run and public assets verified; panic site and sleep/resume qualification open | [Execution record](2026-10-05-release-0.0.13.md) |
| 2026-10-04 | Release 0.0.12 | Published unsigned prerelease, plugin and installer assets verified; broader M08 gates open | [Execution record](2026-10-04-release-0.0.12.md) |
| 2026-10-03 | 0.0.6 and 0.0.7 fixes and releases | Completed for this scope: both unsigned prereleases published with exact-package first-run and asset verification. Attended confirmations and full M08 remain open in the active plan. | [2026-10-03-releases-0.0.6-0.0.7.md](2026-10-03-releases-0.0.6-0.0.7.md) |
| 2026-10-03 | Windows distribution and manual GitHub release plan | Implementation completed (installer, release scripts, draft workflow, published prereleases). Clean-machine install/upgrade/uninstall, WebView2 and signing gates remain open. | [2026-10-03-windows-distribution.md](2026-10-03-windows-distribution.md) |
| 2026-10-02 | Stats.cc → Siege mixer integration example | Completed: standalone REST example tested 11/11 and confirmed by the user in Siege; superseded for most users by the built-in Duck `siegeRound` trigger (0.0.5). | [2026-10-02-stats-cc-siege-integration.md](2026-10-02-stats-cc-siege-integration.md) |
| 2026-10-02 | 0.0.5 experimental prerelease publication | Release subset completed: exact packaged first-run passes, public assets verified. Full M08/native/attended gates remain open. | [2026-10-02-release-0.0.5-published.md](2026-10-02-release-0.0.5-published.md) |
| 2026-10-02 | 0.0.5 preparation / prior 0.0.4 execution | Superseded, not completed M08: source and draft prepared; exact-exe first-run and publication remain in the concise active plan. | [2026-10-02-release-0.0.5-preparation.md](2026-10-02-release-0.0.5-preparation.md) |
| 2026-10-02 | Release and connected-Mixer repair execution history | Superseded, not completed M08: ongoing native/package gates remain in the concise active plan. | [2026-10-02-release-repair-execution.md](2026-10-02-release-repair-execution.md) |
| 2026-10-02 | Pre-release development and delivery execution history | Superseded, not completed M08: preserves 2026-09-27–10-02 work, tests, builds and decisions. Open release gates moved to the concise active plan; HyperFrames work discontinued by user. | [2026-10-02-pre-release-execution-log.md](2026-10-02-pre-release-execution-log.md) |
| 2026-09-26 | VB-Cable-first completion — execution log | Superseded, not completed: the append-only log that served as the active plan from 2026-09-17 to 2026-09-26, archived verbatim when the active plan was rewritten as a current-state document. Open gates moved to the active plan. | [2026-09-26-vb-cable-first-execution-log.md](2026-09-26-vb-cable-first-execution-log.md) |
| 2026-09-20 | VST plugin hosting completion | Implementation scope complete: shelf-reachable plugin add/remove/manage, canvas VST-vs-native visual identity, mixed physical/application multi-input mixing, isolated-worker health visibility, edge quick-insert, and a dispatch-blocking allow-list bug found and fixed during review. No attended Windows evidence; portable verification only. | [2026-09-20-vst-plugin-hosting.md](2026-09-20-vst-plugin-hosting.md) |
| 2026-09-19 | UI redesign (M05 visual editor) | Implementation scope complete: node cards, telemetry, EQ preview, four-sided connection handles, and three defect fixes (target-side persistence, handle overlap, clobbered safety notices). Attended Narrator/scaling/drag-drop verification is not closed and is tracked in the active plan. | [2026-09-19-ui-redesign.md](2026-09-19-ui-redesign.md) |
| 2026-09-17 | VB-Cable-first rebaseline | Superseded before completion; preserves prior execution history and records the driver/signing deferral. | [2026-09-17-vb-cable-rebaseline.md](2026-09-17-vb-cable-rebaseline.md) |

See the [active plan](../active/current.md) for current status and [future backlog](../future/README.md) for deferred scope.
