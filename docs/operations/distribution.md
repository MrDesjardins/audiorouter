The latest published release is [0.0.26](https://github.com/MrDesjardins/audiorouter/releases/tag/v0.0.26),
an unsigned experimental app-only prerelease. Download
`AudioRouter_0.0.26_x64-setup.exe` from its assets. The candidate was built
from the tagged source, its release payload and public downloads were hash
verified, and the bundled sound library, UI shell and companion artifacts were
inspected. See the [0.0.26 execution record](../plans/active/evidence/2026-10-31-release-0.0.26.md),
the [release notes](release-notes.md) and the evidence files under
`docs/plans/active/evidence/`. Signing, clean-machine install/upgrade/uninstall,
missing-WebView2, installed playback and attended Stream Deck checks remain
open; this is not yet a fully M08-qualified consumer release.

The next managed-cable installer flow is under WP-11. Its release preparer now
requires a Microsoft-signed driver payload, verifies its catalog, bundles the
elevated helper and four driver/license files, and records the payload hashes.
This does not change already-published installers. Until that payload exists
and the VM install/upgrade/uninstall smoke passes, do not claim the current
release installs AudioRouter cables.

## What a release contains (from 0.0.14)

One download installs everything. `AudioRouter_<version>_x64-setup.exe` is a
per-user NSIS installer containing:

| Part | Where it lives after install |
| --- | --- |
| Desktop app: window, tray, embedded UI and the audio/control backend (one process, `audiorouter-shell.exe`) | install folder |
| `audiorouter-cli.exe` (CLI and MCP server) | install folder (resource) |
| `audiorouter-plugin-worker.exe` (isolated VST2 host) | install folder (resource) |
| `audiorouter-vst3-worker.exe` (isolated VST3 host) | install folder (resource) |
| Stream Deck plugin (`com.mrdesjardins.audiorouter.streamDeckPlugin`) | install folder (resource); **API → Install Stream Deck plugin** hands it to the Stream Deck app |
| Optional verified OpenAI tunnel runtime and notices (from 0.0.16) | install folder; started only through explicit MCP setup |

The release page carries only:

| Asset | Who needs it |
| --- | --- |
| `AudioRouter_<version>_x64-setup.exe` | everyone |
| `com.mrdesjardins.audiorouter.streamDeckPlugin` | a Stream Deck on another PC that controls AudioRouter over the network (the same file is inside the installer) |
| `SHA256SUMS.txt`, `release-manifest.json` | verifying downloads and provenance |
| `sbom.cargo.json`, `sbom.shell.cargo.json`, `sbom.npm.json`, `sbom.npm.package-lock.json`, `sbom.streamdeck.json`, `sbom.streamdeck.package-lock.json`, `THIRD-PARTY-NOTICES.txt` | license and supply-chain review; Cargo notices combine root and shell dependencies |
| `tunnel-client-runtime-LICENSE.txt`, `tunnel-client-runtime-NOTICE.txt`, `tunnel-client-runtime-licenses.txt`, `tunnel-client-runtime.spdx.json` (from 0.0.16) | bundled optional runtime licensing and supply-chain review |

Up to 0.0.13 the page also listed `audiorouter-shell.exe`,
`audiorouter-cli.exe`, `audiorouter-plugin-worker.exe`, `audiorouter-ui.zip`,
`run-vb-cable-desktop.ps1` and `audiorouter-examples.zip`. They were copies
of what the installer already holds (the UI is embedded in the shell), a
developer launch script, and sources available in the repository, and they
made testers unsure which file to take. `tools/release/create-draft-release.ps1`
now opens every release's notes with a "Which file do I download?" section.
No portable (no-install) package is published; the installer is per-user
and needs no administrator rights.

The paragraphs below are kept as history.

[0.0.3](https://github.com/MrDesjardins/audiorouter/releases/tag/v0.0.3) is published
as an unsigned test prerelease for Joe's device-discovery
failure, clearer logging, instance recovery and usability fixes. Use its
[release notes](release-notes.md)
for changes and open qualification gates. Download `AudioRouter_0.0.3_x64-setup.exe`
directly or extract the full ZIP. The exact packaged shell passed fresh-install
consent regression; downloaded installer/ZIP hashes match the tested artifacts.
See [release evidence](../plans/active/evidence/2026-10-02-joe-prerelease-0.0.3.md).

Update 2026-10-01: [0.0.2 unsigned Windows preview](https://github.com/MrDesjardins/audiorouter/releases/tag/v0.0.2)
is published as a ZIP of the maintainer's working USB package, including setup,
executables, provenance, checksums, SBOMs and notices. Extract and run
`AudioRouter_0.0.2_x64-setup.exe`. The maintainer reports successful use on two
PCs. The exact shell passes fresh-install consent regression; clean-machine,
upgrade/uninstall and missing-WebView2 gates remain open. Windows may warn
because it is unsigned. SignPath Foundation declined the project on
2026-10-21 for lack of popularity (it may reapply later). As of
2026-11-25 the owner is waiting for OSSign, which needs six months of project
history (apply from 2027-03-05), and is not buying a certificate meanwhile; see
[task B1](../plans/active/human-gated-tasks.md#b1-signing-certificate-identity-and-key-storage).
In a follow-up shared 2026-12-09, OSSign confirmed no cost for app or driver
signing and the March 5 target based on repository creation. Acceptance remains
pending; check its expected new website application process when applying.

The following 2026-09-28 status is historical.

Status as of 2026-09-28: the repository builds an unsigned per-user NSIS
installer and includes a manually dispatched GitHub workflow that creates a
draft release. No release has been published or qualified on a clean machine;
the installer remains an M08 candidate. Use the [development quickstart](quickstart.md)
for source-based setup and [M08 evidence](../plans/active/evidence/M08-release.md)
for qualification status.

The requested direction is a per-user Windows 11 x64 setup package that
installs the desktop app and its CLI/plugin worker companions, initializes
local app state, and guides the user through supported endpoint discovery.
AudioRouter currently routes through existing VB-Cable, Voicemeeter, physical
WASAPI, or compatible installed endpoints. The installer will not provision
an AudioRouter-owned virtual device under the current scope, install or remove
third-party drivers, or silently change Windows default audio devices. A
machine without a supported endpoint must receive clear setup guidance; the
product cannot promise a virtual microphone on a clean machine until the
AudioRouter cable planned under DEC-18 ships as a separate signed package.

The intended official release remains maintainer-driven. A maintainer will
explicitly run a release script or manually dispatch a GitHub Actions
workflow. It will build and verify assets and create a GitHub **draft** release
for human review. Publishing the release remains a separate manual action.
No push-triggered publication is planned. The app shows an optional
new-version notice from the public GitHub release list (UI-18). Since the
owner decision of 2026-11-30, a per-user MSI install also downloads the newer
MSI in the background (unless the user turns that off) and installs it only
when the user chooses Restart to update. NSIS installs keep the release-page
link.

**In-app update feed.** When `plugins.updater.pubkey` in
`src-tauri/tauri.conf.json` is set, `prepare-artifacts.ps1 -PerUserMsi` signs
the final, relinked MSI with `tauri signer sign` (`TAURI_SIGNING_PRIVATE_KEY`
and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, repository secrets in the manual
release workflow) and writes `latest.json` with `tools/release/update-feed.mjs`.
The feed lists only `windows-x86_64-msi` and this release's MSI asset URL.
`verify-artifacts.ps1` checks the signature against the configured key before
the draft is created. On the owner's PC the key needs no setup per release:
when those variables are not set, `prepare-artifacts.ps1` reads
`audiorouter-updater.key` and `updater-key-password.txt` from
`%USERPROFILE%\.audiorouter-signing` (or `AUDIOROUTER_UPDATER_KEY_DIR`). It
refuses that store if its `audiorouter-updater.key.pub` is not the trusted
key. The key was created on 2026-12-01, and the same key and password are
stored as the repository secrets. The manual release workflow builds the
per-user MSI by default. Upload `latest.json` with the MSI; the app reads
`releases/download/<tag>/latest.json`, so withdrawing a bad release means
deleting its `latest.json` asset. With no key configured, the MSI is built
without a feed and stays notice-only. Keep the private key and its password
outside the repository, with an offline backup: losing either stops every
installed copy from accepting updates until users reinstall by hand. The
remaining work is in [the Tauri auto-update plan](../plans/future/auto-update-tauri.md). Each release
candidate should include a setup package, release notes, checksums, a
provenance manifest, SBOMs, and third-party notices. Drafts and source ZIPs
are not equivalent to an installed application.

The implementation and runbook are in [Windows distribution planning](../plans/archived/2026-10-03-windows-distribution.md)
and `tools/release/`. The checked-in workflow requires a reviewed existing
`vMAJOR.MINOR.PATCH` tag matching all app version files, validates its ancestry
against the default branch, runs acceptance checks, and creates a verified
GitHub **draft**. Maintainers inspect and publish it manually.

The user selected an unsigned first app release. Release notes and the
manifest must state that the app and installer are unsigned; Windows trust
prompts are expected. App signing is separate from driver signing. The
AudioRouter-owned driver is planned under DEC-18 as a separate signed
package; current releases do not include it.
The published 0.0.23 and 0.0.24 CLI fail to start on a Windows VM without the Visual C++ runtime; see the [installer investigation](../plans/active/evidence/2026-10-28-installer-runtime.md). 0.0.25 is built with a static runtime to fix this; its fix is verified by artifact import checks and a test-ready VM, not a clean machine. Standard-user install, upgrade/rollback, uninstall/data retention,
clean-machine and missing-WebView2 qualification remain open M08 gates, so do
not present the current bundle as a supported consumer release.

The localhost API embeds Swagger UI 5.33.0 assets from its official npm
distribution. License, NOTICE and bundled dependency notices are retained in
`src-tauri/http-assets/` and available offline from the documentation page's
license link (`/licenses/swagger-ui.txt`). Include this vendored dependency in
the release rights/SBOM review; the UI npm dependency tree alone does not cover it.
