# 01 — Product and release scope

Milestone ownership: M00 establishes feasibility; M01–M07 deliver behavior; M08 verifies the complete v1 release.

## Revised current scope — VB-Cable first (2026-09-17)

The current delivery track supports routing through already-installed VB-Cable,
Voicemeeter, physical WASAPI, and other existing virtual endpoints. This
provides the usable external-device boundary for the non-driver feature set.
AudioRouter-owned virtual endpoint provisioning and persistence remain
normative product requirements. They were deferred for lack of production
signing; DEC-18 (2026-10-05) reopened them so AudioRouter can ship its own
signed virtual cable, which is not yet available. Existing-device routing must not be described as an AudioRouter
driver or as completion of the managed virtual-device requirements.

## Product intent

AudioRouter gives Windows users a visible, understandable path from a sound source through optional processing to one or more destinations. It combines routing and useful effects in one product. An external assistant can inspect and edit exactly the same configuration as the person using the canvas. An LLM is optional; audio operation must not depend on one.

The user's words “compensation tools with gates” are interpreted as dynamics processing: compressor, makeup gain, noise gate/expander, and peak limiting. “Compensation” also includes explicit path latency compensation. These are distinct controls. “Blocking frequencies” means high/low-pass or notch filtering. Exact presets should be tuned using the user's equipment during implementation, not guessed as universal microphone settings.

## Requirements

- **PROD-01 — Platform.** v1 shall support Windows 11 x64 only. Windows 10, Linux, macOS, Windows Server, and Windows on ARM are not supported targets. M00 shall pin tested Windows 11 builds; M08 shall test the then-supported release matrix. Shared packages may be portable internally without creating a cross-platform support obligation.
- **PROD-02 — Backend ownership.** Every supported audio/configuration action available in the UI shall be available through the public local API and CLI; MCP shall expose discovery and dispatch for the same actions subject to identical permissions. Presentation-only actions such as window placement need no audio API equivalent.
- **PROD-03 — Primary workflow.** The product shall replace the need to combine a virtual mixer and a separate plugin host for the reference microphone/Discord/headphones/game-recording setup. In the current VB-Cable-first delivery profile, the workflow binds and routes through explicitly selected existing VB-Cable, Voicemeeter, physical WASAPI, and other installed virtual endpoints. First-class AudioRouter-owned virtual endpoint provisioning belongs to the deferred managed-driver profile and is not required to complete the current profile.
- **PROD-04 — Understandability.** Users shall see source, processing order, branching, active destinations, channel mapping, bypass, mute, error, and recording state without opening unrelated mixer applications. Templates and sensible defaults shall produce usable routes before advanced settings are needed.
- **PROD-05 — Background operation.** Closing the editor shall leave explicitly running sessions operating. Saved endpoints shall survive a reboot. Audio processing may resume after user sign-in when enabled; operation before sign-in is outside v1.
- **PROD-06 — Offline operation.** After installation, routing, effects, recording, editing, API discovery, and CLI/MCP operation shall function without an account, subscription, internet access, or cloud inference. An external LLM may have its own requirements, outside AudioRouter. The only network requests AudioRouter makes on its own are the optional daily new-version check (UI-18, user-authorized 2026-10-03): a read of the public GitHub release list that normally runs once a day, retries a failed check for up to 12 hours, can be turned off, and whose failure changes nothing; and, for a per-user MSI install with background downloads on (owner decision 2026-11-30), the download of the newer release's signed manifest and MSI from the same GitHub repository. Neither sends anything about the user or their audio, and both stop when the daily check is turned off.
- **PROD-07 — Honest capabilities.** Unsupported capture modes, unavailable drivers/plugins, untested app compatibility, high device latency, and pending restart shall be visible and machine-readable. A capability cannot be advertised merely because a UI control exists.
- **PROD-08 — Scope and simplicity.** Deliver mono/stereo routing, up to eight virtual buses, and the limits in [14](14-quality.md) before multichannel studio features. Advanced controls stay progressive. Do not copy third-party product assets, names, file formats, or exact visual design.

## Release slices

| Slice | Delivered value | Not a completion claim |
| --- | --- | --- |
| M00 feasibility | Measured Windows capture/render and a credible signed-driver path | No product yet |
| M01–M02 foundation | Headless API, simulated graph, physical audio, app capture, and existing-device virtual routing | AudioRouter-owned virtual microphone workflow deferred |
| M03–M04 functional alpha | Virtual buses, built-in voice chain, recording, CLI routing | UX, plugin compatibility, recovery unfinished |
| M05–M06 usable beta | Visual editor and isolated VST3/pitch support | Release hardening unfinished |
| M07–M08 v1 | MCP parity, recovery, qualified installation, acceptance evidence | Driver signing is excluded; the first app/installer release may be unsigned under DEC-17 |

## v1 feature boundary

Required: physical input/output selection; endpoint loopback; individual process-tree capture; explicit desktop sink routing; fan-out and explicit mixers; mono/stereo channel mapping; eight persistent virtual buses; enable/bypass/mute/remove; per-path gain; EQ including notch; compressor and gate; limiter; delay; pitch shift; VST3 x64 effects; WAV/FLAC recording; independent recorder branches; session/preset import/export; meters; API/CLI/MCP; tray/background operation; safe startup, recovery, and uninstall; keyboard-accessible visual editing.

Deferred: arbitrary multi-application system exclusions, automatic silencing of captured apps, 64-channel devices, ASIO/exclusive-mode tuning, Audio Units, cloud accounts, broadcasting, transcription, time-shift, spectral restoration, convolution, complex recording schedules, scripting runtimes, and collaborative editing. VST2/VST3 effects and instruments, 32-bit plugins and MIDI input are in scope since the 2026-11-13 owner decision (DEC-08, PLUG-01, PLUG-07). See [future plans](../plans/future/README.md). Speech denoise and multiband compression are future; multiband EQ and ordinary compression are required now.

Built-in processing satisfies the user's EQ/dynamics needs even if their particular ReaPlugs build cannot be loaded. Exact compatibility with an existing VST2 plugin must not be implied by VST3 support. [Plugin requirements](07-processing.md) define the compatibility gate.

## Product success

At M08, at least four of five first-time Windows participants shall complete the primary template within ten minutes, including selecting Discord and recording inputs in those applications. Every participant shall correctly identify which sources Discord receives. The same setup shall be reproducible from CLI commands using discovered identifiers. Timing excludes download/install/reboot time, which is measured separately. A failed usability target requires a documented UX revision and retest, not relabeling participants as experts.
