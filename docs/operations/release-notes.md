# AudioRouter release notes

## 0.0.43 — unsigned experimental preview

- **Bigger routes.** A route can now have 256 tools and 512 connections (it was
  64 and 128), and your saved routes 2048 tools between them (it was 128). Audio
  still has to keep up: 64 heavy tools such as noise removal and pitch can be
  too much even for a fast PC. Clicking in the editor gets slower as a route
  grows, from under a tenth of a second at 64 tools to a quarter of a second or
  more at 256.
- A route with more than 64 tools will not open in an older AudioRouter. Keep a
  database backup if you may need to go back.
- **Installing or rolling back:** This Windows x64 per-user MSI requires
  WebView2 Evergreen and includes no AudioRouter virtual cable driver. Quit
  AudioRouter before installing manually. Back up your database and recordings
  and keep the 0.0.42 installer in case you need to revert.

## 0.0.42 — unsigned experimental preview

- **File pickers are translated.** The "Choose File" button and "No file
  chosen" now follow the language you picked in AudioRouter, not the language
  of the window.
- **Network audio guides corrected.** A pairing key does encrypt the audio
  between your two computers; without one the audio travels unencrypted. The
  guides said pairing did not encrypt.
- **Installing or rolling back:** This Windows x64 per-user MSI requires
  WebView2 Evergreen and includes no AudioRouter virtual cable driver. Quit
  AudioRouter before installing manually. Back up your database and recordings
  and keep the 0.0.41 installer in case you need to revert.

## 0.0.41 — unsigned experimental preview

- **AudioRouter now speaks Russian, Turkish and Polish,** in addition to
  English, French and Simplified Chinese. The website and tool guides are
  translated too. These three translations have not been reviewed by a fluent
  speaker yet; please [open an issue](https://github.com/MrDesjardins/audiorouter/issues)
  if something reads wrong.
- **Search and capitals work correctly in Turkish,** where dotted and dotless I
  are different letters.
- **A tool added from the Tools panel appears in the middle of what you are
  looking at,** without moving the view or covering another tool.
- **Stream Deck plugin security update.** Its WebSocket library has fixes for
  four denial-of-service problems. Install the plugin again from the **API** tab
  after upgrading AudioRouter.
- **Installing or rolling back:** This Windows x64 per-user MSI requires
  WebView2 Evergreen and includes no AudioRouter virtual cable driver. Quit
  AudioRouter before installing manually. Back up your database and recordings
  and keep the 0.0.40 installer in case you need to revert.

## 0.0.40 — unsigned experimental preview

- **Version 0.0.39 was never published.** Its changes are included here, below the large-route item.

- **A large route no longer keeps the editor busy.** On a route with more than
  24 tools the meters and connection lights refresh 10 times a second instead
  of 20, each connection shows fewer travelling lights, and routes with more
  than 48 connections show none (colour, glow and meters still show the level).
  In our tests a 90-tool route used about a fifth as much of the window's CPU.
  This follows a video of the long-running WebView2 crash in
  [#260](https://github.com/MrDesjardins/audiorouter/issues/260), recorded with
  the editor open on a large route; we still haven't reproduced the crash itself.

- **Less work in the background.** Minimizing the editor or closing it with
  unsaved edits pauses meter and status polling. Reopening refreshes the
  route and keeps your edits. The visible editor also reuses connection
  details and labels. This reduces memory pressure; we haven't reproduced
  the long-running WebView2 crash reported in [#260](https://github.com/MrDesjardins/audiorouter/issues/260).
- **Clearer playback feedback.** When a saved route cannot start, AudioRouter
  points to the problem on the canvas. Disabled or bypassed inputs stay silent.
- **Stream Deck + and macro controls.** Turn a dial to adjust a setting, or
  use a macro button to control playback. Install the updated Stream Deck
  plugin from the API tab after upgrading AudioRouter.
- **Canvas improvements.** Arrange keeps groups together, you can choose
  how connections bend, and the insertion menu scrolls near the canvas edge.

- **A simple route comes back by itself after an unplugged device or Windows
  sleep.** Until now only routes with a Mixer, a second output or a Recorder
  restarted when the same device returned; a plain microphone-to-speakers
  route stayed stopped. Both kinds now use the same recovery: the exact same
  devices only (never another microphone), not while recording, not after you
  pressed Stop or changed the route, and with the privacy mute still on before
  the first sound. A preview of an unsaved edit does not come back as the older
  saved route: it stops, and a notice says so.
- **The × on a tool card asks before it deletes.** One click
  turns the card's title row into a red "Click again to delete" bar with a
  short countdown; click the bar to delete. A double-click, waiting three
  seconds, Escape or moving away leaves the tool in place.
- **Bypass and Enabled are in a tool's right-click menu,** below Delete. A
  check mark shows the current state, and a change made while audio plays
  applies at once, as it does in Properties.

- **Installing or rolling back:** This Windows x64 per-user MSI requires
  WebView2 Evergreen and includes no AudioRouter virtual cable driver. Quit
  AudioRouter before installing manually. Back up your database and recordings
  and keep the 0.0.38 installer in case you need to revert.

## 0.0.38 — unsigned experimental preview

- **VST effects and instruments are now listed under the right type.** A
  scan asks the plugin in an isolated worker how it should be used. VST3
  bundles can list effects and instruments separately, and VST2 synths
  can appear under Instruments on the first scan. Rescan your plugin
  folders after updating. If a route already has a block of the wrong type,
  replace it with the corrected entry and reconnect it.
  The [reporter confirmed the fix on 0.0.38](https://github.com/MrDesjardins/audiorouter/issues/241#issuecomment-7472790924)
  on December 7, 2026; exact plugin versions were not supplied.
- **Guided local AI assistant setup.** The app walks you through connecting
  a supported local assistant and checks that it can read the running
  AudioRouter backend. See the [local MCP guide](local-mcp-clients.md).
- The Windows x64 per-user MSI requires Microsoft Edge WebView2 Evergreen.
  Quit AudioRouter before installing manually. Keep a database backup and
  the previous installer if you need to roll back.

## 0.0.37 — 2026-12-05 (unsigned experimental preview)

- **The first version delivered by the in-app updater.** If you installed
  0.0.36 from the `.msi` package, AudioRouter downloads 0.0.37 in the
  background and shows "Restart to update". Otherwise, install the `.msi`
  by hand once.
- **An unplugged microphone no longer looks like it is still playing.**
  When a device in a route disappears, the route stops, and the alert
  names the missing device and explains how to get it back (in English,
  French and Simplified Chinese).
- **No more blurry or misplaced window after a display scaling change.**
  The window adjusts when Windows changes DPI, without a manual resize.
- **Recording is safer.** Stopping a take stops only that take, never a
  newer one that replaced it. Sound Check imports only the take it
  recorded. 24-bit WAV files with an odd length are written correctly,
  including after recovery.
- **Route editing fixes.** Switching sessions finishes cleaning up the old
  one first. Soundboard uploads and Audio File choices stay in the route
  you made them in, and an Audio File change undoes in one step. The
  offer to restore older edits belongs to its own route. Routes with
  duplicate connection IDs are repaired when they open.
- **Input Switch** plays its live side in every layout, including
  connected Mixers.
- **Steadier panels.** Network status and sender slots no longer change
  height, and the sound picker keeps keyboard focus inside it.
- **Quitting from the tray** saves the current state first.
- **Session bundles** that AudioRouter exports now always pass its own
  import limits.
- **Security updates** for dependencies flagged by GitHub.
- **A playing cable-to-cable route no longer makes a cable driver update
  ask for a restart.** Before Setup updates, repairs or removes the cable
  driver, or changes the number of cables or low latency, it pauses your
  cable-to-cable route. The route then plays again on its own when the
  change is done; after a removal it stops. While paused, the route shows
  as reconnecting, and Play waits until the change finishes. Windows may
  still ask for a restart if an app is playing into or recording from a
  cable at that moment. That includes other AudioRouter routes that use a
  cable as an input or output device.

## 0.0.36 — 2026-12-01 (unsigned experimental preview)

- **Updates download in the background.** If you installed AudioRouter
  from the `.msi` package, it downloads a new version in the background
  and checks its signature. The header then shows "Restart to update".
  Press it when you're ready: AudioRouter stops audio, finishes
  recordings, installs the new version without asking for administrator
  rights, and reopens. Your routes and settings stay. Turn this off in
  Settings → New versions under "Download new versions in the
  background"; AudioRouter then only tells you when a new version is out.
- Downloads run while the AudioRouter window is open, not while it sits
  in the tray with the window closed.
- If an AudioRouter command-line tool (for example one an AI app runs) is
  still using the install folder, the update waits and names the program
  to close. Audio keeps playing.
- The update is refused if its signature doesn't match AudioRouter's key
  or names a different version.
- **This is the first version that can update itself.** Install 0.0.36 by
  hand once. 0.0.34 and earlier don't offer an `.msi` in their update
  check. 0.0.35 tells you about 0.0.36 but opens the release page.
  0.0.37 and later then arrive through "Restart to update".

## 0.0.35 — 2026-12-01 (unsigned experimental preview)

- **A per-user `.msi` package.** `AudioRouter_0.0.35_x64.msi` installs
  AudioRouter and its companion tools for your Windows account, without
  administrator rights. It needs the Microsoft Edge WebView2 Evergreen
  Runtime. Without it, setup stops and links to Microsoft's download page.
- **Moving from the `.exe` installer.** Quit AudioRouter and make a
  validated database backup first. Then uninstall the old app with data
  retention enabled and open the MSI. Your saved sessions stay.
- AudioRouter 0.0.34 and earlier only recognize `.exe` installers in their
  update check, so download the MSI from the release page once. 0.0.35
  recognizes both.

## 0.0.34 — 2026-11-29 (unsigned experimental preview)

- **Three new color themes.** Choose Neon Cyber Punk, Hacker, or Golden Olive
  in Settings → Appearance. AudioRouter remembers your selection when you reopen it.
- **Lighter canvas in Light mode.** The canvas keeps its pale gradient when
  Windows uses a dark color scheme.
- **Version checks work in the Windows app.** The desktop window can reach
  AudioRouter's public release list again.
- **Donate button.** A Donate button in the top bar opens GitHub Sponsors in
  your browser.
- **Interface and localization polish (Rounds 32 and 33).** French status pills
  in Properties fit without clipping, Properties On/Off state words sit beside
  their switches like Settings, narrow canvas Delete buttons keep at least a
  24 px target, Play errors keep Copy error and navigation buttons separate,
  notifications stay clear of Properties on smaller windows, Plug-in/hex/shortcut
  validation links to each field and preserves typed values, and delayed actions
  block repeats while retaining previous state.
- **Website in French and Simplified Chinese.** `audiorouter.org` includes real
  app screenshots across themes and languages, a FAQ, and full French (`/fr/`)
  and Simplified Chinese (`/zh-hans/`) pages and tool guides.
- Recorder ownership and recovery are scoped to the saved session. The app
  surfaces recording failures and preserves legacy recording IDs during migration.
- Comparison sessions restore correctly after failed saves. Retried requests
  keep the existing comparison state consistent.
- The database moves to schema v5. Keep the pre-upgrade backup if you need to
  return to a build that supports schema v4 only.

## 0.0.33 — 2026-11-28 (unsigned experimental preview)

- **Assistants can record, if you allow it.** In Settings > Connected clients,
  tick "Also allow recordings" when you authorize a client. That client (for
  example an assistant over MCP) can then start, stop, rename and tag
  recordings; it still cannot choose the recording folder. It is off by
  default, the client list shows "may record", and authorizing again without
  the tick or revoking the client turns it off at once.
- **Rename a session from a script or an assistant.** New API method
  `sessions.rename` and MCP tool `rename_session` (Editor). It saves a
  revision, so Undo brings the old name back.
- **Assistants can see the virtual buses.** The read-only lists
  `list_virtual_devices` and `list_virtual_routes` are now default MCP tools.
  Creating, removing or rerouting buses still needs device administration,
  which assistants are not given.
- **Safer device recovery.** Editing a route, starting a recording or a plugin
  failing while a device is being recovered now stops the route with a reason
  instead of restarting it. Play on a route whose device is still missing says
  so instead of playing silence. Several sleeps in a row keep every stopped
  route on the resume list, routes with a failed plugin are no longer offered
  for restart, and recovery never re-arms a recorder.
- **Retried requests after a restart.** Repeating an old Play or recording
  request with the same key after AudioRouter restarts no longer answers
  "running" for audio that stopped; it is refused and starts nothing.
- **Mic to Discord goal.** A new starting point: Microphone → Speech Denoise →
  Gate → Compressor → Voice to Discord.
- **Clearer layout and errors.** Spacing fixes across panels, recovery errors
  in plain words (English, French and Simplified Chinese), stronger field
  borders, focus ring and pressed-toggle contrast, and dialogs that keep focus
  and show their errors in front.
- **Up to 16 virtual cables** can be addressed, limited to what the installed
  driver reports (the current driver offers 8).
- **Fixes from testing:** opening a WAV file whose header claims an impossible
  channel count is refused instead of crashing the decoder; a busy control pipe waits for its request's timeout
  instead of failing after 2 s; an Instrument counts as a sound source in the
  OBS and app checks.
- **Website:** the site and guides say "Input device" and "Output device", as
  the app does.

## 0.0.32 — 2026-11-22 (unsigned experimental preview)

- **More reliable backend startup.** A client connecting at exactly the wrong
  moment can no longer leave the backend's reserved control pipe occupied and
  prevent the backend from starting.
- **Failed keybinding deletion keeps the selection.** If saving a bulk delete
  fails immediately after the bindings disappear, the bindings and selection
  remain available for another attempt.
- **Sound Check keeps Stop available until recording is stopped.** Failed
  status reads or stop requests leave a retry path, and navigating away still
  enforces the ten-second stop.
- **Instrument playback and held notes.** An instrument can play directly
  into an output without an input device. Held notes release on their original
  instrument when you switch tools or sessions, including keyboard holds.
- **Playback controls follow external changes.** File, tone and Soundboard
  status refreshes after another controller starts or stops playback; delayed
  replies no longer overwrite a newer command.
- **Plugin controls follow the selected plugin.** Programs, preset paths and
  sidechain results reset when switching plugins, and old replies are ignored.
- **Security dependency update.** Updated `url` to 2.5.9 for
  RUSTSEC-2026-0592 and the shell's `cookie` dependency to 0.18.3 for
  RUSTSEC-2026-0594, plus Rust and UI dependency updates.

- **Assistants and scripts can no longer make AudioRouter open a network
  share.** A UNC path or network drive in any file or folder setting is
  refused for every client except the AudioRouter window, so a misled
  assistant cannot make Windows offer your sign-in to another computer.
- **Readable API errors.** Error messages are plain text instead of internal
  code names, and each error keeps its stable `data.code`.
- **Assistant tools need fewer technical details.** Session tools use the
  open session, keys are generated, nodes are named by name, and a retried
  "create session" no longer fails.
- **Changes for API and MCP integrations** (check scripts that read status
  codes or MCP results):
  - HTTP errors now use their own status: 404 for an unknown session or
    plan, 409 for conflicts, a busy device, a node not set up or nothing to
    undo, 503 when Windows audio or the database is unavailable, and 429 with
    `Retry-After`. These used to be 400. Every error body now has
    `error.data.code`, including the adapter's own refusals.
  - A reused idempotency key returns the code `idempotencyConflict` (was
    `invalidRequest`); a missing session returns `notFound`.
  - MCP tool results are `{"result": ...}` or `{"error": ...}` without the
    `jsonrpc` and `id` fields. `inspect_routes` takes `node` (was
    `destinationNode`), and `start_recording`/`stop_recording` take `node`
    (was `nodeId`).
  - `GET /api/v1/sessions` accepts `cursor` and `limit`.
  - `clients.authorize` and `clients.revoke` are window-only over HTTP
    (403). A client can no longer revoke its own access.
  - New assistant tool `get_obs_status` reads the OBS connection.
  - Reading saved recordings, live recorders and the remembered plugin scan
    (`recordings.list`, `recordings.get`, `recorders.list`, `plugins.list`,
    `plugins.inventory`) now needs only `read`, so any assistant can use
    `list_recordings`, `get_recording`, `list_live_recorders` and
    `list_plugins`.
  - `start_recording`, `stop_recording`, `set_recording_metadata`,
    `rename_recording`, `list_plugin_buses`, `list_plugin_programs` and
    `prepare_plugin_update` are no longer default assistant tools: they
    needed permissions no assistant could hold, so every call was refused.
    They remain with `--advanced-tools`.
  - `sessions.start` (and `control_session action=start`) on a route that uses
    audio devices which are not prepared now fails with `nodeNotReady` and says
    to use Play. It used to report `running` while nothing played.
  - HTTP calls get their own rate budget and idempotency scope, so a busy
    controller no longer uses up the window's budget.
  - A retried `undo_last_change` with a used key explains what happened.

## 0.0.31 — 2026-11-19 (unsigned experimental preview)

- **French and Simplified Chinese.** Settings → Appearance now has a language
  selector. The desktop screens, tool editors, device and plugin panels, dialogs
  and the tray menu follow the choice at once. Anything not yet translated shows
  in English. Node cards now announce the tool name instead of its internal id.
- **Global keyboard shortcuts are the only audio shortcuts.** Start or stop,
  privacy mute, push-to-talk and soundboard slots are set under Settings →
  Keyboard shortcuts and work while AudioRouter is minimized. The old in-app
  Ctrl+Shift+S and Ctrl+Shift+M bindings and their Local shortcuts panel are
  removed. Held keys release when the key is let go, shortcuts survive a
  reload, a shortcut keeps its key if a press is dropped, and editing stays
  within the app's limits.
- **Easier global shortcut setup.** Creating a shortcut uses one complete form,
  and deleting one shortcut or several at once is clearly labelled.
- **A sidechain plugin keeps running when its first results arrive late.**
- **The local HTTP API refuses a network plugin path.** A network `shellPath`
  is rejected the same way a network scan directory already was.
- **Tested more.** A reproducible VST qualification runner and nightly
  workflow now exercise plugin editors and presets, and the installer
  lifecycle (install, upgrade, rollback, uninstall, missing WebView2) was
  exercised in a disposable guest, partly. Evidence is in the plan, not a claim of
  full M08 qualification.
- **Sidechain failures stay stopped during recovery.** A route with a failed
  sidechain plugin is no longer restarted automatically after sleep, device
  loss or a backend failure.
- **MIDI recovery is more reliable.** Stop all notes releases canceled timed
  sequences promptly. MIDI status reports a reconnected keyboard as disconnected
  until the route opens a new connection; identical device names are not guessed.

- **Recovery keeps failed plugin routes stopped.** A route with an unavailable
  plugin is no longer restarted automatically after sleep or a device change.
- **Late replies respect the current action.** An event poll cannot replace a
  reconnect snapshot, and a stable update check cannot inherit a prerelease
  result from an earlier request.
- **Recovery notices follow the latest event.** A later successful restart is
  no longer shown as a failure because an older failure appeared in the same
  event batch.
- **Stopped-session checks reject malformed guards.** Invalid graph-commit
  preconditions can no longer be silently treated as absent.
- **VST2 plugins get the calling thread's processing status.** Opening an
  editor while audio is processing no longer makes its thread appear realtime.

Plugin support work on the `feature/vst-plugin-experience` branch. Nothing here
is released, signed or tested on a clean install yet.

- **Instruments and MIDI.** A new Instrument tool plays VST2 and VST3 synths and
  samplers from the on-screen keyboard, a MIDI keyboard or an assistant
  (`play_notes`). Plugins that declare themselves instruments, including DPF
  ones with a bare `Instrument` category, are kept out of the effect tool.
- **32-bit plugins.** 32-bit VST2 and VST3 plugins run in their own 32-bit
  isolated worker.
- **Plugin census.** A generated page lists how every tested plugin behaved:
  180 of 184 effects passed every step and 9 of 12 instruments played a note
  ([plugin census](plugin-census.md), [compatibility](plugin-compatibility.md)).
  Known problems: ReaControlMIDI crashes when its state is restored (it needs
  REAPER), the DPF Kars and Nekobi 32-bit VST3 builds stay silent (their
  64-bit and VST2 builds play), and PolyMAX needs the UA Connect sign-in.
- **VST2 programs and presets.** The plugin's Properties can list VST2
  programs, choose one, and import a `.fxp` or `.fxb` file kept beside the
  plugin. A preset made for another plugin, or a damaged file, is refused and
  the plugin keeps playing with its previous settings. VST2 shell DLLs list
  their effects by name.
- **VST3 programs and units.** VST3 programs and unit trees are listed
  read-only.
- **Sidechain input.** A VST3 plugin with an auxiliary input, or a VST2 plugin
  whose extra input pins are explicitly labelled as a key, can be given a
  named `sidechain` port, and have it removed, from its Properties, over the
  API or from an assistant. It creates no Mixer and no connection of its own.
- **Safer VST3 hosting.** The worker asks a plugin whether it accepts 32-bit
  audio before starting it and refuses plainly if not; the saved state of
  plugins that reject it is recovered from their parameters. DPF plugins with
  nothing to save now restore cleanly, and a resizable VST3 editor follows its
  window.

Known limits: shell VST2 plugins and `.fxp` files are covered by fixtures but
not by a real third-party shell DLL; editor focus and monitor scaling changes
have not been checked by eye; the sidechain input has not been heard on a real
route; hardware MIDI input, a live listening check and the hosted 32-bit build
are still to do. Roll back by installing the
previous version; saved routes without Instrument or sidechain nodes load in
older builds.
- **Recover a microphone whose Windows ID changed.** Stopped saved routes can
  recover a missing input from its remembered name when exactly one active
  capture device matches. Audio stays stopped until Play. Missing name metadata
  or ambiguous matches still require manual selection.
- **Go straight to the input that needs fixing.** Open affected tool brings
  the input selector into view, focuses it and briefly highlights it.

- **See a custom theme before using it.** Settings → Appearance now shows a
  live workspace preview while you edit a theme: a small canvas with flowing,
  silent and paused connections, plus tool text, a field, a slider and a
  primary action. Choosing any colour repaints the preview immediately.
- **Contrast warnings take you to the color.** Click either color name in a
  warning such as "Secondary text on app background" and that picker opens,
  scrolls into view, takes focus and briefly lights up.
- **The color picker shows the contrast line.** The saturation square now
  dims the shades that miss the guidance and draws the boundary as a white
  line with a dark edge. It names the worst pair and suggests a lighter or
  darker shade when that is enough.

## 0.0.29 — 2026-11-12 (unsigned experimental preview)

- **Plugin windows open without crashing.** Some VST2 plugins (Pitchproof)
  stopped their worker as soon as Open plugin window was pressed. Plugins are
  now loaded on their window's thread.
- **A failed plugin says why.** The plugin's health box shows a "Why:" line,
  and the backend log names failed plugins, with file paths removed.
- **A mono plugin after a stereo Mixer plays.** Routes such as a stereo mic →
  Mixer → mono plugin were refused with "path 1 … is not supported".
- **Plugin Properties start with adjusting the plugin:** the plugin window
  button and its sliders come first, and recovery after a plugin update moved
  into its own closed section.
- **VST2 and VST3 reliability:** saving, scanning large libraries, longer
  deadlines for slow plugins, higher limits, copyable error messages and
  recovery after a plugin update.
- **Compare by ear** says how many tools the second button leaves out and names
  them in route order. **Apps** shows the Discord and OBS logos.
- **Start at sign-in** is one checkbox that takes effect at once.
- **Audit repairs:** Soundboard and FIR media references are kept, invalid
  sessions are quarantined without losing data, recordings finish after audio
  stops, the stereo Limiter's linked detection is corrected, and inserting or
  removing a tool keeps ports, Mixer volumes and disabled links.
- **The new-version check now shows what it is doing.** Settings → New versions
  shows the last successful check, the next attempt and a Check now button. A
  missing connection is no longer silent: the check retries with increasing
  waits for up to 12 hours, then waits for the next day and says so. You can
  check stable and prerelease versions or stable versions only. Turning the
  check off now forgets the cached result. The app still only opens the release
  page; it never downloads or installs an update.
- **Less delay, and no more build-up over a long session.** Every audio
  device runs on its own clock, and AudioRouter did not correct for it. Over
  minutes to hours an output's queue grew to 50–60 ms and stayed there, an
  input from a faster device could fall up to about 100 ms behind, and a
  short stall was followed by a second skip of about 40 ms. Outputs now hold
  about 20 ms and inputs stay current. The correction plays an occasional
  2.7 ms block one sample shorter or longer, which is not audible; audio that
  needs no correction passes through unchanged.
- **A stall no longer leaves lasting delay.** After a device or application
  stops delivering for a moment, the audio that piled up behind it is
  discarded once, and the extra safety margin an output adds after an
  underrun is given back after five quiet minutes instead of staying until
  Stop/Play. A long stall no longer adds margin at all, since no margin
  covers it.
- **The log names the device that stalled.** The per-minute `audioHealth`
  record adds, per input, the longest wait for a packet and the frames
  removed to follow its clock, and per output its target depth, the frames
  added or removed, and blocks discarded as backlog. See
  `docs/operations/audio-health-log.md`.

Windows 11 x64, unsigned app-only experimental prerelease. No driver and no
session or database format change. Close the app before upgrading and keep the
0.0.28 installer for rollback. Not yet qualified for this release: the full
hardware matrix, long-run continuity, accessibility and
install/upgrade/rollback on a clean machine.

## 0.0.27 and 0.0.28 (unsigned experimental previews)

- **Start from a goal.** A new install asks what you want to do and builds a
  stopped route you can change: clean up a mic, game and voice for Discord,
  record a podcast, record one app, or talk to a guest without echo. Nothing
  plays until you press Play, and a short tour shows the three steps. Scripts
  and assistants can use the same goals (`sessions.goals`, `list_goals`).
- **Mic test.** Status listens for 5 seconds and says whether your voice is in
  the zone, too quiet, too loud, or missing. It reads levels only.
- **Compare by ear.** Hold a button in Properties to hear the route without a
  tool or its chain. Anyone hearing the route, on Discord or a stream, hears it too, and the panel says so. Let go and it
  comes back; nothing is saved.
- **My presets.** Save a tool's settings under a name and reuse them.
- **Find anything.** Ctrl+K finds actions, tools, settings, cards and sessions.
- **Change history.** Session lists what changed since the last save and every
  saved version, with Go back here. Going back keeps the later versions.
- **A tidier window.** Five daily tabs and a gear for Settings; the Advanced tab
  is gone. Tools are grouped and Properties sections show their values when
  closed. Text is larger, and a big route opens readable at its start, with a
  map. Cards snap to a grid and show alignment guides.

- **Setup check.** Status lists device setups Play would refuse (a non-stereo
  output, a Surround input on a stereo device, a missing device), feedback
  loops inside one session or between two, and cables not at 48 kHz, each with
  a fix. Also available as `system.checkSetup` and the MCP tool `check_setup`.

## 0.0.26 — 2026-10-31 (unsigned experimental preview)

- Soundboard source meters and connection animation follow playback; random sets
  expand library categories, and audio files can be dropped onto the board.
- Stream Deck Sound keys respect custom title/name/caption priority.
- Native generator routing uses the engine's source classification consistently.
  Both installer profiles guard the bundled sound library.
- Portrait tool-guide recordings cover remaining EQ bands and Soundboard
  controls, with clearer copy, panel order and Firefox playback checks.

Windows 11 x64, unsigned app-only experimental prerelease. No driver or intended
session/database migration. Close the app before upgrading; retain configuration
backups and the previous installer/test package for rollback. Packaged playback,
hardware continuity, final Stream Deck hardware checks, real Explorer drop,
installer execution and clean-machine qualification remain open. See the
[full notes](../plans/active/evidence/2026-10-31-release-0.0.26-notes.md).

## 0.0.25 — 2026-10-30 (unsigned experimental preview)

- **Soundboard tool.** A new source with up to nine sounds, played on demand from a button on its canvas card, from its Properties window, through the local API (`soundboard.trigger`, `soundboard.stop`, `soundboard.status`) or from the new **Sound** key in the Stream Deck plugin. Each sound has a caption, a level and a mode: play once, loop until pressed again, toggle, or play while held; a Stream Deck key can set its own behavior. A bundled library of 105 CC0, public-domain and original sounds is installed with the app (`NOTICES.md` lists the source and license of each); library titles may be renamed in a later release. A Soundboard or an Audio file that shares a Mixer with a microphone now plays on the multi-path engine.
- **Devices that stop Play are marked.** A node whose device is not chosen gets a red dashed outline and a tag on the canvas.
- **The CLI starts on a clean Windows install.** The 0.0.23 and 0.0.24 CLI needed the Visual C++ runtime (`VCRUNTIME140.dll`) and exited with 0xC0000135 where it was missing. The shell, CLI and plugin workers are now built with a static runtime, and the release script refuses a package that imports it.
- **Apps tab refresh.** A slow first application read no longer drops the next one.
- **Panel resize and website.** The right panel's resize handle covers the full canvas edge. The homepage setup and Voice Gate demos are short recordings.
- **Maintenance.** Development-only dependency updates for the UI (zod advisory GHSA-mrhx-c7xc-m3w5) and the Stream Deck build tools (fast-uri advisories); production dependencies are unchanged.

Windows 11 x64. This is an unsigned, experimental, app-only prerelease; Windows may show a trust warning. It does not include or install an AudioRouter virtual driver. Close AudioRouter before upgrading. No database or session format migration is intended; keep the 0.0.24 installer and configuration backups for rollback.

Soundboard limits: drag and drop of sounds is not built, a library category in a random set is accepted but not expanded (explicit lists work), and the API and Stream Deck do not choose the worker themselves. The owner confirmed every Stream Deck Sound key mode on a real key (2026-10-30). Clean-machine install/upgrade, missing-WebView2, accessibility, hardware and driver-signing qualification remain open.

## 0.0.24 — 2026-10-27 (unsigned experimental preview)

- **Voice after sleep.** A saved multi-input route can recover after Windows sleep when its original devices return, without Stop and Play. The owner confirmed voice worked after a long sleep using the 0.0.23 development build from main commit `26de4a4f`. Other native route types and sessions with an active recording are not automatically recovered by this change. If a route remains stopped, check its devices and use Play.
- **More private diagnostics.** New shell logs use a process-specific session reference instead of the session ID. Support bundles remove session IDs from older shell log entries. Older local log files can still contain those IDs until rotation or removal.
- **Maintenance.** Dependency and code-scanning tooling updates, including continued TypeScript 7 typechecking alongside the TypeScript 6 API needed by current lint and build tools.

Windows 11 x64. This is an unsigned, experimental, app-only prerelease; Windows may show a trust warning. It does not include or install an AudioRouter virtual driver. Close AudioRouter before upgrading. No database or session format migration is intended; keep the 0.0.23 installer and configuration backups for rollback.

The long-sleep result is one owner-reported hardware test, not the 100-cycle endurance gate. Missing-device, active-recording, other native route types, clean-machine install/upgrade, missing-WebView2, accessibility, hardware and driver-signing qualification remain open.


## 0.0.23 — 2026-10-24 (unsigned experimental preview)

- **Device cards say which apps use them.** Each Physical Input and Output
  card has one line under its meter: "Heard by Discord" when an app
  records the cable this output plays into, "Sound from Discord" when an
  app plays into the cable this input records, "Shared with …" or "Also
  recorded by …" for the same device, or "No app using it". Hover for
  the full sentence; Properties lists each app. A raw microphone in
  Discord, or the 16-channel side of a cable, shows as a warning there.
- **Set up for Discord.** From the Apps tab or the first-run guide: pick
  your microphone and a cable, and AudioRouter adds one undoable voice
  route (gate, compressor, limiter into the cable), then names the cable
  Output to choose as Discord's microphone, with a Copy button. The
  Discord card then checks it live.
- **Discord playing into a cable is Ready.** Discord's speaker on a cable
  (for example CABLE Input for a clip recorder) is no longer flagged as
  "heard twice". The check warns only when something records that cable
  and your route also sends Discord into it.
- **An audio file that cannot play names its node.** Play now says which
  Audio file node has no file or lost it, marks that card "Cannot play",
  selects it and opens its Properties. Saving a session also keeps the
  recorded take an Audio file node plays, so it no longer expires after
  24 hours.
- **Sized cards fit their content.** A card you sized with Selection
  layout grows when its content does (a plugin's status row, the new
  device line) instead of spilling out; your chosen height stays the
  minimum.
- **Arrange lines up cards of different heights** on their centres, so a
  chain's connections run straight.
- **More room for the canvas.** The "Running session" / "Stopped session"
  line above the canvas is gone; the header already shows whether audio
  runs.
- **Apps checks never hold up other requests.** The backend now lists
  running apps on its own thread.

Windows 11 x64; app and installer unsigned. Experimental prerelease, not a
fully M08-qualified consumer release. No database migration, driver
installation or Windows default-device changes; sessions saved by 0.0.23
still open in 0.0.22. Close AudioRouter before upgrading and keep 0.0.22
plus configuration backups for rollback. Clean-machine install/upgrade,
missing-WebView2, accessibility, hardware and driver-signing gates remain
open.

## 0.0.22 — 2026-10-24 (unsigned experimental preview)

- **New Apps tab: Discord and OBS.** The Apps tab in the right sidebar
  checks that Discord and OBS Studio use the devices your route expects,
  and a chip next to "Audio running" shows the same state. See
  [Discord and OBS](https://audiorouter.org/apps.html).
- **Discord.** AudioRouter reads which devices Discord uses from Windows
  (no Discord login or plugin) and names the device to choose when
  Discord records your raw microphone, plays into the cable that carries
  your voice, uses the 16-channel side of a cable, or would be heard twice.
  Outside a voice channel it confirms the microphone from Discord's last
  call, and otherwise says it waits for you to join one. It never warns
  about a device Discord is not using right now.
- **OBS Studio.** After you turn on OBS's WebSocket server and choose
  **Connect**, the OBS card shows what each audio source hears through
  your route and flags a raw microphone, your voice on the stream twice,
  or a 16-channel cable side. **Fix in OBS** shows each change before it
  is made and applies it only after you confirm; **Restore previous OBS
  settings** undoes it. The WebSocket password is kept in memory only.
- **Output Switch into a shared Mixer.** A switch side can now feed a Mixer
  that also mixes other sources; the unselected side is silent and the other
  sources keep their level (0.0.21 refused this route).
- **Tools after the unselected switch side see silence.** A Meter, Duck or
  plugin after the side that is not selected no longer shows or reacts to
  its audio.
- **Delete session right after start-up** now moves to a remaining session
  instead of staying on the deleted one.
- **Route status shows real numbers again** for routes with several inputs
  (they read 0 since the dedicated audio thread), and its late-gap warning
  measures the thread that plays the audio.
- **Plugin windows with many controls** no longer stop the plugin when you
  turn knobs while AudioRouter also sends slider values.
- **App group picker** starts empty after you create a group.
- Copying a copied tool names it from the original (`voice-copy-2`).
- **Faster first screen.** The Apps checks wait until the session has
  loaded, so they never delay it.

Windows 11 x64; app and installer unsigned. Experimental prerelease, not a
fully M08-qualified consumer release. No database migration, driver
installation or Windows default-device changes; sessions saved by 0.0.22
still open in 0.0.21. Close AudioRouter before upgrading and keep 0.0.21
plus configuration backups for rollback. Clean-machine install/upgrade,
missing-WebView2, accessibility, hardware and driver-signing gates remain
open.

## 0.0.21 — 2026-10-23 (unsigned experimental preview)

- **Plugin windows.** VST3 plugins, including Universal Audio UADx, now
  open their own editor window from **Open plugin editor**, next to the
  sliders. Knobs turned in the window and AudioRouter's sliders both work;
  the latest change wins, also at the next Play. While a plugin window is
  open its worker may start up to 16 helper processes (UADx windows use
  WebView2); they stay inside the plugin's sandbox and end with it.
- **UADx plugins work.** UADx effects now process audio (they returned it
  unchanged before). See [bring your own plugins](bring-your-own-plugins.md).
- **Plugin delay counted.** The delay shown for a plugin includes the delay
  the plugin reports for itself.
- **Licence hint.** A plugin that returns your audio unchanged for about two
  seconds shows a note suggesting to check its licence or activation.
- **Instruments left out.** A scan marks instrument plugins (such as
  PolyMAX) as unsupported instead of listing them as effects.
- **Drag plugins onto the canvas** like built-in tools.
- **New tool: Output Switch.** One input, two outputs, only one live at a
  time; switch in the app or on Stream Deck.
- **Sound Check** and **mixers for occupied inputs**: connecting a second
  source to an input adds a Mixer.
- **Application sources for closed apps and app groups**, a **voice target
  zone** on the Meter, and **hidden devices** in device pickers.
- **Canvas:** copy and paste configured tools across sessions, move grouped
  tools together, align selections, edit group options in bulk, and undo
  Arrange.
- **Steadier audio under load:** the multi-input worker runs on its own
  audio thread, so a slow request no longer pauses the route.

Known issues: an Output Switch side cannot yet feed a Mixer shared with
other sources (Play reports the route as unsupported), and a Meter after the
unselected side still shows its audio. See
[review follow-ups](../plans/archived/2026-12-05-review-fixes-0.0.21.md).

Windows 11 x64; app and installer unsigned. Experimental prerelease, not a
fully M08-qualified consumer release. No database migration, driver
installation or Windows default-device changes. Sessions that use an Output
Switch cannot be opened by 0.0.20.
Close AudioRouter before upgrading and keep 0.0.20 plus configuration
backups for rollback. Clean-machine install/upgrade, missing-WebView2,
accessibility, hardware and driver-signing gates remain open.

## 0.0.20 — 2026-10-19 (unsigned experimental preview)

- **Inputs catch up after a freeze.** When the PC stalled for a moment, an
  input (a game cable, a microphone, an application) could keep the audio
  it fell behind by, up to about 100 ms, until Stop/Play. AudioRouter now
  skips that stale audio once and stays current; the skip is heard as the
  same short glitch the freeze already caused. The backend log counts it per
  input (`trimmedPackets`). Outputs can still keep up to 40 ms of extra
  safety margin after repeated freezes until Stop/Play.
- **About the 0.0.19 "lasting static" known issue:** the occurrence measured
  on 2026-10-19 was in the output device's own Windows stream (other
  applications crackled too, with AudioRouter stopped). Changing the
  device's format in Sound settings → Properties → Advanced, and back,
  cleared it. See [quickstart](quickstart.md#check-audio-quality-crackling).

Windows 11 x64; app and installer unsigned. Experimental prerelease, not a
fully M08-qualified consumer release. No database migration, driver
installation or Windows default-device changes; sessions and settings are
unchanged from 0.0.19, so rolling back to 0.0.19 needs no backup restore.
Close AudioRouter before upgrading. Clean-machine install/upgrade,
missing-WebView2, accessibility, hardware and driver-signing gates remain
open.

## 0.0.19 — 2026-10-18 (unsigned experimental preview)

- **New tool: Fun Voice Changer.** One tool with 14 presets you can tweak:
  Pitch Correct (subtle and hard, "auto-tune" style), Deep, Chipmunk,
  Monster, Child, Robot, Alien, Radio, Megaphone, Telephone, Whisper, Cave
  and Custom. Pick a preset, adjust its main sliders, or open every setting
  grouped by effect (pitch correction with key and scale, pitch and formant,
  ring modulator, bit crusher, drive, whisper, tone, chorus/flanger, space,
  mix and output). An "edited" marker and Reset to preset show when you have
  changed a preset, and a live strip shows the note it hears. Changing a
  preset while you talk does not drop out. It adds a fixed 21 ms delay and
  outputs mono. Existing tools are unchanged. Its visual guide is on the
  website.
- **Duck: "In a round, playing".** A Duck following the Siege round can now
  also lower its audio while a round is being played (off by default), for
  example to quiet music or a stream while you play.
- **Audio health in the log.** While a route plays, the backend log records
  once a minute how evenly audio was serviced (pass gaps, slow requests,
  per-input pickup delay and gaps, per-output queue, underruns and dropped
  blocks), to diagnose crackling reports. No audio or names are logged.

Known issue: after the PC is heavily loaded for a while (for example a large
build), some users heard lasting static on incoming voices that Stop/Play did
not clear; quitting and restarting AudioRouter clears it. Under
investigation; it could not be reproduced in testing yet.

Windows 11 x64; app and installer unsigned. Experimental prerelease, not a
fully M08-qualified consumer release. No database migration, driver
installation or Windows default-device changes. Sessions that use the Fun
Voice Changer or the new Duck option cannot be opened by 0.0.18. Close
AudioRouter before upgrading and keep 0.0.18 plus compatible
configuration/recording backups for rollback. Clean-machine
install/upgrade, missing-WebView2, accessibility, hardware and
driver-signing gates remain open.

## 0.0.18 — 2026-10-17 (unsigned experimental preview)

- **Several custom themes.** UI Options keeps up to 24 named themes. Create a
  new one, import a theme file (it is added, not replaced), switch between
  them and delete the ones you no longer use; the built-in Dark, Light and
  High contrast themes stay. Your existing custom theme is kept.
- **Steadier workbench.** The sidebar tabs no longer change height when a
  page is long enough to scroll. The selected tool's status shows the canvas
  colours (green ready or active, amber bypass, red failed or disconnected).
- **Help links open the website.** The "?" on each tool opens its guide on
  audiorouter.org. The guides now loop their example under Play/Stop, apply
  setting changes while the sound plays, and draw time-based pictures from
  the audio you hear.
- **Virtual Cables explains why it is unavailable.** This app-only installer
  has no AudioRouter cable driver, so the panel says so and keeps its
  controls disabled; use a third-party virtual cable meanwhile. Cable errors
  appear in the notification area.
- **Cable routes survive a short system freeze** (preparation for the
  AudioRouter cable): the route reconnects after 1, 2 and 4 seconds while
  the session keeps playing, then stops with a plain message.
- **Less background work.** The cable status is re-read only when Windows
  reports an endpoint change (at least every 30 s) instead of every few
  seconds, and the backend logger no longer decodes routine responses it
  does not record.

Windows 11 x64; app and installer unsigned. Experimental prerelease, not a
fully M08-qualified consumer release. No database migration, driver
installation or Windows default-device changes. Close AudioRouter before
upgrading and keep 0.0.17 plus compatible configuration/recording backups
for rollback. Clean-machine install/upgrade, missing-WebView2,
accessibility, hardware and driver-signing gates remain open.

## 0.0.17 — 2026-10-16 (unsigned experimental preview)

- **Fixed: memory growth while a session plays.** The app grew about
  9 MiB per hour while playing (about 220 MiB a day for an always-on tray
  app) because it never freed Windows audio endpoint IDs. An 8-hour
  overnight run of the owner's 19-tool session now stays flat (0.11 MiB/h).
- **Lighter canvas while audio plays.** Animated connections and live meters
  now use about a third of the graphics time they did; with 8 live
  connections the canvas used more than a full core of GPU time. Animated
  connections default to "while AudioRouter is the active window"; a choice
  you already made is kept.
- **Fixed: the active session flipping at startup.** With no remembered
  session, the window and backend could overwrite each other's choice
  dozens of times in a second, and autoplay could start the wrong session.
  The window now opens the backend's saved session.
- **Longer log history.** The window's routine polls no longer fill
  `backend.jsonl`; read-only requests are logged only when they fail
  (verbose logging keeps everything). 0.0.16 kept about 33 minutes of
  history while playing; this build keeps months.
- **Workbench:** clearer running/stopped status, click the session name to
  open Session, rename tools in place, a "Save required" marker on unsaved
  tool changes, a UI options page with custom themes, a collapsed canvas
  legend, and links from each tool to its interactive guide on the website.
  Mute mic left the header and the tray (still in Properties and the
  shortcut).
- **Cables (preparation only):** cables are recognized by their driver even
  after a rename in Windows Sound settings, and cable routes run at the
  cables' sample rate. This app-only installer still contains no
  AudioRouter driver, so cable installation is unavailable.

Windows 11 x64; app and installer unsigned. Experimental prerelease, not a
fully M08-qualified consumer release. No database migration, driver
installation or Windows default-device changes. Close AudioRouter before
upgrading and keep 0.0.16 plus compatible configuration/recording backups
for rollback. Clean-machine install/upgrade, missing-WebView2,
accessibility, hardware and driver-signing gates remain open.

## 0.0.16 — 2026-10-12 (unsigned experimental preview)

- **ChatGPT connection:** clearer MCP setup, managed optional OpenAI Secure
  MCP Tunnel, protected saved credentials and matching installed CLI. Fixed
  initialization compatibility, oversized idempotency keys and orphaned
  tunnel processes. Actual session listing and route creation are documented
  with owner-supplied screenshots. Start with read-only access; grant Editor
  explicitly for session/graph edits.
- **Local Claude Cowork:** export a configured plugin ZIP from the MCP tab,
  then upload it in local Cowork → Customize → Plugins. The export checks the
  real local MCP connection and uses a separate Observer client. Existing
  grants are preserved. Plugin/CLI checks pass; actual Cowork import/tool use
  remains unverified. Cloud Cowork tasks need future remote MCP support.
- **Cables UI preparation:** cable status, node cable selection, route shortcut,
  management controls and format/latency guidance are present. This app-only
  installer contains no AudioRouter driver or elevated driver helper, so
  installation/update/repair of AudioRouter cables is unavailable in this
  release. Existing third-party endpoints remain supported. Driver timing,
  multichannel and signing qualification remain on their separate track.
- The release explicitly uses app-only packaging while preserving signed
  driver requirements for cable-enabled packages. Stream Deck and the optional
  verified tunnel runtime are included in the installer.

Windows 11 x64; app and installer unsigned. Experimental prerelease, not a
fully M08-qualified consumer release. No database migration, driver installation
or Windows default-device changes. Close AudioRouter before upgrading and keep
0.0.15 plus compatible configuration/recording backups for rollback. Cowork
deployment/policy, remote lifecycle/security, clean-machine install/upgrade,
missing-WebView2, accessibility and hardware gates remain open.

## 0.0.15 — 2026-10-10 (unsigned experimental preview)

- **Fixed: switching sessions while one was playing.** Choosing another
  session now stops the one that is playing and releases its audio
  devices; press **Play** to start the new session. Before, Play then
  failed with "native worker is already attached", and going back to the
  first session did not recover until AudioRouter restarted. Creating,
  duplicating, importing or deleting a session switches the same way.
- **Reconnect shows what it did.** The message bar now says it is
  reconnecting, then confirms that sessions, devices and audio status are
  up to date, or says why reconnecting failed.
- Reliability work since 0.0.14:
  - audio keeps running while long requests run, such as preparing
    plug-ins and exporting or importing a session file;
  - the local control connection serves several clients at once and
    survives a bad connection;
  - the database uses write-ahead logging, so copy it only with AudioRouter
    closed;
  - a failing panel shows a recovery panel instead of a blank window;
  - the MCP server offers a smaller default tool set and stays up after bad
    input;
  - Network Send/Receive can be paired with an optional key;
  - request IDs, verbose logging and a support bundle for troubleshooting.

Windows 11 x64; app and installer unsigned. No driver installation; the
AudioRouter virtual cable is still in development and is not part of this
installer. Close AudioRouter before upgrading; retain 0.0.14 and compatible
configuration/recording backups for rollback. Full M08
install/hardware/accessibility/signing gates remain open.

## 0.0.14 — 2026-10-05 (unsigned experimental preview)

- **One download.** The installer now also contains the Stream Deck plugin.
  On the **API** tab, start the API and choose **Install Stream Deck plugin**;
  Stream Deck asks you to confirm.
- The release page lists only the installer, the Stream Deck plugin (for a
  Stream Deck on another PC), checksums, the provenance manifest, SBOMs and
  notices. The separate `audiorouter-shell.exe`, `audiorouter-cli.exe`,
  `audiorouter-plugin-worker.exe`, `audiorouter-ui.zip`,
  `run-vb-cable-desktop.ps1` and `audiorouter-examples.zip` assets are gone:
  the first four were already inside the installer, and the script and
  examples remain in the repository. Release notes open with a
  "Which file do I download?" section.
- **License:** 0.0.14 is the first release under GPL-3.0-only (commercial
  licensing available on request). Releases up to 0.0.13 remain under MIT.

Windows 11 x64; app and installer unsigned. No data migration or driver
installation; the AudioRouter virtual cable is still in development and is
not part of this installer. Close AudioRouter before upgrading; retain 0.0.13
and compatible configuration/recording backups for rollback. Installing the
plugin from the API tab hands the bundled file to the Stream Deck app; this
was not exercised with a Stream Deck attached for this release. Full M08
install/hardware/accessibility/signing gates remain open.

## 0.0.13 — 2026-10-05 (unsigned experimental preview)

- **Fixed: the window could not load after the PC woke from sleep.** If
  AudioRouter's background service failed while audio was running (seen
  after a long sleep with a route playing), the tray stayed open but the
  window only showed "Unable to load your saved session: Backend refresh
  failed" until AudioRouter was quit and reopened. The service now restarts
  by itself and the window loads again; press Play to resume audio. Repeated
  failures still enter safe mode with routes stopped.
- When this happens, `shell.jsonl` in the logs folder records where the
  failure occurred (source location only, no audio or session content), so
  the underlying cause can be fixed.

Windows 11 x64; app and installer unsigned. No data migration or driver
installation. Close AudioRouter before upgrading; retain 0.0.12 and compatible
configuration/recording backups for rollback. The original failure's cause
is not yet identified, and a sleep/resume with a route playing has not been
re-qualified. Full M08 install/hardware/accessibility/signing gates remain
open.

## 0.0.12 — 2026-10-04 (unsigned experimental preview)

- **Stream Deck plugin:** Toggle, Level meter, Privacy mute, Play/Stop,
  Session, Value step and Record keys, with custom titles, images and key
  looks. Install the `.streamDeckPlugin` release asset in Stream Deck 7.1
  or newer, then enter AudioRouter's local API address and token in an
  action's settings. Keys follow the selected session or a pinned session.
- Switching sessions from a Session key moves playback to the new session.
  A Record key starts/stops a Recorder while its session is playing.
- Advanced → When AudioRouter starts → **Start the local API automatically**
  keeps keys connected after restart. The API remembers its last port and
  network address; network access resumes only if the PC still has that address.
- Setup → **Animated connections**: On, When AudioRouter is in focus, or Off.
  Opening the same build again shows its running window. The Recording tab
  now includes the recording library, and network tools show the PC's real address.

Windows 11 x64; app and installer unsigned. No data migration or driver
installation. Close AudioRouter before upgrading; retain 0.0.11 and compatible
configuration/recording backups for rollback. Stream Deck device latency,
CPU and the new Record key still need attended qualification. Full M08
install/hardware/accessibility/signing gates remain open.

## 0.0.11 — 2026-10-04 (unsigned experimental preview)

- **Start at sign-in works.** In the app, Advanced → When AudioRouter starts
  showed "Native registration: unavailable" and never registered with
  Windows (this was broken in every earlier version). Set Desired policy to
  Enabled, then Plan and Apply: AudioRouter then starts in the tray at
  sign-in and, with "Play the selected session automatically", plays it.
- **API on your local network** (API tab → Who can connect): besides "This PC
  only" (the default), choose one of this PC's private network addresses so a
  device on your home network, such as a Raspberry Pi control panel, can call
  the same API with the same token. Only private and link-local addresses and
  peers are accepted; the choice is not remembered across launches. Windows
  Firewall may ask to allow AudioRouter the first time.

Unsigned experimental prerelease; Windows may warn. No data migration or
device-format change. Not yet tried: a request from a second device and an
actual sign-in start. Keep 0.0.10 and a configuration backup for rollback.
Full M08 install/hardware/accessibility/signing qualification remains open.

## 0.0.10 — 2026-10-04 (unsigned experimental preview)

- Much less memory while audio plays. Meter updates no longer redraw the
  route canvas, and the window's JavaScript memory is capped at 256 MB. On a
  measured session the window settled at 340–450 MB instead of climbing to
  about 770 MB.
- Closing the window to the tray now frees it entirely: only the small
  AudioRouter process stays (about 30 MB) and audio keeps playing. Open it
  again from the tray. If the route has unsaved changes, the window is only
  hidden, so nothing is lost.
- Tray menu: **Play** and **Stop audio** play or stop the selected session
  without opening the window.
- Advanced → **When AudioRouter starts**: start AudioRouter when you sign in to
  Windows, now in the tray without opening a window, and **Play the selected
  session automatically** when it starts. AudioRouter now remembers the
  selected session across restarts.
- Network Send/Receive troubleshooting: a new `network.jsonl` log records each
  computer's addresses, packets sent and received, socket errors and a
  plain-language hint (for example "nothing arrived: check the address and
  that Windows Firewall allows AudioRouter"). For a problem between two
  computers, send the logs folder from both (Logs tab → Open folder).

Unsigned experimental prerelease; Windows may warn. No data migration or
device-format change. If you used Start at sign-in before, apply it again
once (Advanced → When AudioRouter starts) to start in the tray. Tray Play,
autoplay and sign-in start were tested on a scratch database and by unit
tests; autoplay needs device access to have been allowed once in the window.
Keep 0.0.9 and a configuration backup for rollback. Full M08
install/hardware/accessibility/signing qualification remains open.

## 0.0.9 — 2026-10-04 (unsigned experimental preview)

- Input Device **Channels**: send a stereo input as mono to both ears. Use
  "left channel only (input 1)" or "right channel only (input 2)" for a
  single microphone on a stereo audio interface, which was otherwise heard in
  one ear; "mix both channels" averages them. It applies while playing and is
  saved with the node; the default stays stereo.
- Much lower memory use while audio plays: the window no longer re-renders
  the whole app 20 times a second for meter updates. On a measured session
  the WebView process settled at 440–470 MB instead of swinging between 600
  and 960 MB, and creates about a third less garbage.

Unsigned experimental prerelease; Windows may warn. No data migration or
device-format change; sessions without the new setting behave as before.
Keep 0.0.8 and a configuration backup for rollback. Mono input passes
sample-level tests but has not been tried on a stereo interface by ear.
Real-match Duck, native Quit, combined continuity and full M08
install/hardware/accessibility/signing qualification remain open.

## 0.0.8 — 2026-10-03 (unsigned experimental preview)

- The window title and header show the version. Once a day the app checks
  GitHub's public release list and, when a newer version exists, shows
  "<version> available" next to it; click it to open the release page. Turn it
  off in Setup → New versions. Nothing about you or your audio is sent.
- Devices at 44.1, 88.2, 96 or 192 kHz work in multi-path sessions (inputs,
  outputs, endpoint loopback and Surround to headphones): Windows resamples
  them to AudioRouter's 48 kHz. Previously such a device was refused, for
  example a 96 kHz 7.1 SteelSeries Sonar channel or a DAC set to 44.1 kHz.
- The "device in use" message also names a VB-Cable's "In 16ch" twin when an
  application playing to it is what blocks the cable.
- Surround to **speakers**: a 5.1/7.1 input can be rendered for two speakers in
  front of you, with crosstalk cancellation so each ear mostly hears its own
  channel (sit centred). New **Room** slider for both surround modes adds a
  small room; higher sounds further away. Change either, then Stop and Play.
- API tab: **Build a request** generates the exact REST request (JSON, curl or
  PowerShell) for a tool setting, including Mixer input volumes by source name
  and a Duck's trigger, and can send it once to try it.
- Test and tooling: the intermittent autosave test was a test defect (it
  clicked a node's inline slider) and is fixed.

Unsigned experimental prerelease; Windows may warn. No data migration or
device-format change; keep 0.0.7 and a configuration backup for rollback.
The new-version check reads api.github.com once a day (Setup → New versions
turns it off). Speaker mode, Room and 44.1/96 kHz conversion pass objective
and live-device tests but have not been judged by ear yet. Real-match Duck,
native Quit, combined continuity and full M08 install/hardware/accessibility/
signing qualification remain open.

## 0.0.7 — 2026-10-03 (unsigned experimental preview)

- "Device in use" now names the exact device another application holds
  (for example "CABLE Input … is in use by another application") and says
  how to stop apps from locking it (Windows Sound → Properties → Advanced →
  untick exclusive control). Previously the message named only the node type.
- The full browser test suite passes again. Seven tests that failed since
  0.0.5 targeted the wrong element (several circles per EQ point, the Session
  tab's Undo beside the toolbar Undo, the Bypass badge beside its checkbox)
  or described the pre-0f32e9a7 live-flag behaviour; the live-flag test now
  also proves an unsaved added tool is not saved with a live Bypass.
- Browser tests no longer overwrite committed evidence screenshots.
- The draft-release script no longer stops under Windows PowerShell 5.1 when
  the release does not exist yet.

Unsigned experimental prerelease; Windows may warn. No data migration or
device-format change. One autosave timing test failed once and passed 20/20
on rerun; under investigation. Real-match Duck, native Quit, combined continuity,
spatial listening and full M08 install/hardware/accessibility/signing
qualification remain open.

## 0.0.6 — 2026-10-03 (unsigned experimental preview)

- Fix "No audio started. Choose the device for …" after choosing the device:
  a device node without a saved device showed a device remembered from
  elsewhere, so choosing it did nothing. The picker now starts empty and
  says the node has no device yet. (Workaround on older versions: pick another
  device, then the correct one, Save, Play.)
- Fix dragging tools onto the canvas in the desktop app: the drop preview
  shows and dropping adds the tool.
- Compressor, Gate and Duck threshold suggestions no longer make the panel
  jump: the suggestion keeps a fixed place and its last measurement.
- The compressor suggestion stays close to your voice peaks instead of
  dropping toward room noise at gentle ratios, and suggests turning the
  microphone up when your voice is quiet.
- The Gate suggestion keeps its closing point clear of room noise (it accounts
  for Hysteresis) and says where the gate closes.

Unsigned experimental prerelease; Windows may warn. No data migration or
device-format change; keep 0.0.5 and a configuration backup for rollback.
Seven browser-harness tests (Undo/EQ history, enable/bypass label, two live
draft checks) fail identically on 0.0.5 and are test defects under review,
not new regressions (fixed in 0.0.7). Real-match Duck, native Quit, combined continuity,
spatial listening and full M08 install/hardware/accessibility/signing
qualification remain open.

## 0.0.5 — 2026-10-02 (unsigned experimental preview)

- Duck can follow Siege rounds directly through Stats.cc; choose menu,
  preparation and between-round phases to quiet. Action or unavailable state
  restores full volume. Existing feed setup is required; no Node service or
  REST token is needed for this built-in mode.
- Fix bypassing a Duck between connected Mixers. The regression suite exercises
  1,800 tool/graph/flag combinations and live path replacement.
- Advanced EQ displays the incoming sound spectrum behind its response curve.
- Duck amount uses a slider; the canvas shows a duck while ducking, respecting
  reduced-motion preferences.
- The desktop top bar has a confirmed Quit action using backend finalization.

Unsigned prerelease: real-match Duck behavior, native Quit/process exit, final
combined continuity/spatial listening and wider M08 install/hardware/accessibility
qualification remain open. Unknown feed state releases ducking; vendor protocol
changes can break detection. Stats.cc setup remains explicit and its optional
1.8.1 feed binds all interfaces without authentication; keep inbound access blocked.
Close the old integration and AudioRouter before upgrading. Keep v0.0.4 and a
compatible configuration/recording backup for rollback; credentials stay local.

## 0.0.4 — 2026-10-02 (unsigned preview)

- Tool inspectors switch correctly between EQ, dynamics and Meter controls.
- Connected Mixers support the separate microphone, game/Discord and combined
  headphone branches without processing the same source twice.
- File recording runs on a dedicated bounded worker so encoder/disk stalls do
  not block routine audio service. Recording overflow preserves a playable
  prefix and reports failure instead of silently completing a truncated take.
- Surround to headphones is an experimental Physical Input option for 5.1/7.1
  48 kHz float endpoints, including playback loopback, using measured KEMAR HRTFs.
  End-to-end continuity and attended spatial listening qualification are pending.
- Refused live multi-input graph changes can restart the route when device and
  session permissions allow. During recording, or without those permissions,
  the existing route continues and the API reports `restartRequired`.
- README includes the two-minute overview video. The examples archive contains
  public integration sources only; configure credentials locally.

Publication scope: user explicitly requested this experimental prerelease before
the final combined quiet-audio checks. Source suites, artifact hashes and the
exact packaged fresh-install check pass. The recorder repair passed a bounded
clean-reference run before the final combined spatial changes; final combined
native continuity, live topology restart and attended spatial listening remain
pending. This is not completed M08 qualification.
- Fixes sustained breakup when a Mixer combines physical game audio and
  application capture: application capture now uses the graph's 48 kHz rate.
- Routine application liveness checks avoid a full Windows process inventory
  on the audio service thread. Restart matching retains verified identity rules.
- Two 30-second physical-plus-application Mixer checks and a plain physical
  route check pass with clean reference tones and zero routed glitches. This
  is bounded workstation evidence; hardware soak and wider compatibility
  qualification remain open.
- API credentials persist encrypted for the current Windows user. Stop/start
  reuses the token; Generate new token explicitly replaces it. The API tab
  shows the saved token with Copy and Hide even while the listener is stopped.
  The listener remains stopped when AudioRouter opens.
- Node Properties and the Session tab show subtle selectable IDs with Copy,
  making targets easier to find for external applications.
- The independent Stats.cc Siege example uses the REST API to set Siege's
  Mixer input to 30% during menu/selection/preparation/results and 100% during
  playable action. Discord stays 100%; failure/shutdown restores 100/100.
  Node.js 22 or newer and separately installed Stats.cc are required. See the
  [example instructions](../../examples/integrations/stats-cc-siege/README.md).

Upgrade: close the integration with `quit`, then close AudioRouter normally
before running setup. Sessions and recordings are retained; no driver or global
Windows audio setting changes. The first API use establishes a persisted token;
integrations using an older temporary token may need its replacement. API tokens
are local Windows-user credentials and are not transferable with exported sessions.
Keep v0.0.3 plus a compatible configuration/recording backup for rollback; that
older app generates temporary tokens again, requiring integration reconfiguration.

The app/installer are unsigned. Clean-machine, WebView2 absent, standard-user
upgrade/uninstall, accessibility, hardware endurance and full M08 qualification
remain open. Stats.cc's optional state feed is unauthenticated and binds all
interfaces in version 1.8.1: run the explicit setup command and keep its port
blocked for inbound network access. Its application code is not patched.

## 0.0.3 — 2026-10-02 (Joe's test release, unsigned)

This prerelease targets an empty device list reported with Windows error
`0xE000020B` (missing device instance). One disappeared endpoint previously
aborted discovery of the entire list. Discovery now skips only disappeared
endpoints and preserves permission/service/format errors. The old log does not
identify the exact endpoint; validation on Joe's PC remains the purpose of this build.

- Clearer diagnostic files include failing operation, category, hexadecimal
  Windows error, build/version and device counts. **Logs → Open logs folder**
  and **Copy folder path** make support files easy to find.
- A second desktop launch explains that another instance is running before
  opening storage or connecting to its backend. Cancel leaves it untouched;
  **Force close old instance and continue** explicitly warns about interrupted
  audio, unsaved changes and unfinished recordings.
- Network Properties shows audio in/out direction and paired address/port.
- Canvas List view is removed; keyboard graph controls remain under Advanced.
  Arrange and precise tool placement pass the production-browser regressions.
- README installation instructions are prominent and video links have placeholders.
- REST examples document active-session tool selection, enabled/bypass flags,
  and dynamic Volume/Mixer/Duck settings. No VST implementation changed.

Windows 11 x64, per-user installer, existing audio devices; no audio driver is
installed or Windows default device changed. Close AudioRouter normally before
upgrading and back up configuration/recordings. Data remains in
`%LOCALAPPDATA%\AudioRouter`; recordings remain in the chosen folder. The
previous [v0.0.2 prerelease](https://github.com/MrDesjardins/audiorouter/releases/tag/v0.0.2)
remains available. Uninstall/data-retention and clean-machine upgrade behavior
are not fully qualified, so do not delete user data during rollback.

The app and installer are **unsigned**; Windows may show publisher/trust prompts.
This is a test prerelease, not completed M08 qualification. Native force-close
UX, Explorer launching, clean-machine/WebView2/upgrade/uninstall, accessibility,
hardware soak and aggregate audit retention remain open. Earlier virtual-cable
dropouts and clock-drift limitations still apply. A failing test is not presumed
to be a harmless locator issue without evidence.

If input discovery still fails, use Logs to send shell/backend/discovery JSONL
files (and previous files if present), reproduction steps and approximate time.

## 0.0.2 — 2026-10-01 (test release, unsigned)

Fixes Play on a fresh install. In 0.0.1, pressing Play on a newly installed
computer showed **Permission denied … device administration**, and only a
developer environment variable worked around it.

- **The first Play asks once:** "Allow AudioRouter to use your audio
  devices?". Choose **Allow and play**; it is remembered on that computer.
  **Setup → Audio device access** withdraws it.
- **Who can give it:** only the AudioRouter window. The localhost API refuses
  to grant it (403). CLI and MCP clients never receive it. After you allow
  it, StreamDeck/REST `sessions.play` works too.
- **The first launch of a fresh install** now gets the same permissions as
  every later launch; for example, it can choose a recording folder.
- **The developer variable:** `AUDIOROUTER_ALLOW_DEVICE_ADMIN=1` is no
  longer needed. If you set it on your second computer for 0.0.1, you may
  remove it:
  `[Environment]::SetEnvironmentVariable("AUDIOROUTER_ALLOW_DEVICE_ADMIN", $null, "User")`.

Verified by launching the built app as a fresh install (new database, no
developer variables): Play is refused before the question and authorized
after **Allow**. The same check fails on 0.0.1. The 0.0.1 known issues below
still apply.

## 0.0.1 — 2026-10-01 (first test release, unsigned)

A test build for installing on a second computer. It is **not signed**:
Windows SmartScreen will warn ("Windows protected your PC"); choose *More
info → Run anyway* only for an installer you built or received from the
maintainer. The installer is per-user (no administrator rights) and does not
install audio drivers. Use existing devices or VB-Cable/Voicemeeter.

Highlights since the development snapshots:
- **Network Send / Network Receive:**
  - stream audio between computers on a local network;
  - a sending PC needs no local output;
  - address/port/buffer edits apply while playing;
  - the receiver names the address audio really comes from and offers a
    one-click fix
  ([qualification](../plans/active/evidence/2026-10-01-network-qualification.md)).
- **One-click recording:**
  - Record/Stop on the Recorder node;
  - optional start with Play;
  - optional new file every N minutes;
  - a recording folder chosen in the app.

  A take that loses audio still leaves a playable file and says why.
- **Live tool visuals and editors** (Compressor, Gate, Duck, EQs, Meter, …),
  an animated signal flow, the **Duck** tool and **Input Switch**.
- **Canvas:**
  - **Arrange** lays the graph out, inputs to outputs;
  - drag tools from the panel with a live preview;
  - visual groups can be locked.
- **Automation:**
  - task-shaped REST endpoints for StreamDeck and scripts (`nodes.toggle`,
    `sessions.togglePlay`, …);
  - MCP tools for configuring AudioRouter through an AI assistant.

Fixed in this release:
- One-click recordings on multi-path sessions produced unplayable files.
- A session whose only outputs are Network Send or Recorder nodes played
  nothing.
- Live network edits reported "applied" but kept the old address.
- Stopping a recorder could fail with `FrameWentBackwards`.

Known issues:
- **Output dropouts:** occasional ~10–25 ms dropouts on virtual-cable outputs
  (about one per 30 s on the development PC). The previous build shows the
  same, so this is not new. It is under investigation.
- **Two-computer use is untested:** network streaming is qualified on one PC
  (loopback, LAN address, two backends), not yet between two PCs or over
  Wi-Fi.
- **Firewall:** the receiving PC's Windows Firewall must allow AudioRouter on
  **Private** networks (see the quickstart).
- **Browser tests:** a few known test failures (Undo/Bypass locator
  ambiguity, EQ point undo, live-controls message) are open in the UI test
  suite. They are test-locator issues, not product failures, and remain to be
  fixed.
- **Release gates:** clean-machine, upgrade/uninstall and missing-WebView2
  qualification (M08) have not been run yet.

Data lives in `%LOCALAPPDATA%\AudioRouter` (sessions, settings, logs);
recordings go to the folder you choose. Uninstall behaviour is not qualified
yet, so back up that folder if you need it.

## Canvas startup recovery — 2026-09-30

The canvas now performs bounded recovery when initial connector geometry is
missing or invalid, allowing saved lines and drag connections to initialize
without a refresh. Optimized cold-start regressions check existing lines and
real dragging in all themes. Saved sessions/layouts need no migration. The
reported native timing still needs first-launch confirmation on the rebuilt
shell; see [evidence](../plans/active/evidence/2026-09-30-canvas-cold-start.md).

## Tool naming and connected-pair qualification — 2026-09-30

"FIR Filter Hz" is now displayed as **Spectral Gate** to distinguish learned
frequency gating from **FIR Filter** impulse-response convolution. New nodes
use the clearer default name; existing saved node names are preserved. API
identifiers and parameters are unchanged. Deterministic qualification now
checks ordered pairs of built-in tools and independent combined-response,
delay and nonlinear processing-order expectations.

## Dehum correction — 2026-09-30

Dehum now uses finite-depth notches with constant harmonic bandwidth, preserving
wanted audio between hum harmonics at high Amount. Existing saved settings stay
valid; no migration is needed. The original 1003 Hz preservation regression and
additional stereo/frequency sweeps pass. The optimized desktop executable was
rebuilt for manual testing on 2026-09-30. See the
[qualification evidence](../plans/active/evidence/2026-09-30-dehum-preservation.md).

This document describes the current development snapshot (2026-09-17). It is not a signed
release and must not be presented as an installable Windows audio product.

## Current scope boundary — 2026-09-17

This development track relies on an existing VB-Cable pair, Voicemeeter, and
physical WASAPI endpoints for user-mode routing and tool integration. The
AudioRouter-owned kernel driver is deliberately deferred because production
signing and trusted installation requirements are not currently available.
Driver, PortCls, signed-package, and clean-machine gates remain open and are
not implied by the VB-Cable evidence below.

## Scope and platform

- Target: Windows 11 x64.
- Portable control, storage, DSP, recording, CLI, UI, MCP, and plugin-worker
  foundations are implemented and covered by automated tests. The UI has 257
  passing tests and includes a visual graph editor, backend-bound built-in
  processor/preset editing, explicit endpoint binding, and route provenance.
- The repository-local Steinberg VST3 SDK is pinned and verified at
  `3cdf9ca5d1f5b1b21e0a86832aa4abe55607bd96`.
- Native builds use Visual Studio Community 2026/MSVC 14.51.36231 and Windows
  SDK 10.0.28000.0; the installed WDK is 10.1.28000.2526.

## Current requalification refresh — 2026-09-17

The current tree requalification supersedes stale counts in older snapshot
paragraphs: M05 passes typecheck, 19 UI test files/257 tests, and a disposable
production build; M07 passes 36 CLI, 3 MCP, 177 control tests with 3 guarded
live tests ignored, 70 plugin-host, and 13 worker-process tests; and the full
locked workspace passes its package suites and doc-tests. The explicit
VB-Cable/Focusrite-to-VB-Cable/DELL multi-route also passed with 47,040
captured and 47,232 rendered frames. These are development evidence only. M08 artifact
preparation is currently blocked by the required clean Git worktree, and no
driver, signing, accessibility, physical-latency, sandbox, or publication
claim is implied.
The disposable unsigned NSIS smoke was rerun in the elevated build context,
produced a 4,888,262-byte x64 bundle, verified manifest integrity, and
removed the bundle afterward. This strengthens packaging evidence only; the
clean-tree artifact flow still refuses the current dirty checkout.

The guarded application-capture lifecycle also passed for the observed
Voicemeeter and Zoom process identities in both include and exclude modes,
including same-process worker restart and unchanged media-device state. The
refreshed Windows shell suite passed all 29 tests for notification mapping,
bounded delivery, safe-mode recovery, startup ownership, and tray authority.
These results do not promote real OS power-transition delivery, native reopen,
or universal process-loopback compatibility.
The latest exact-endpoint native run also toggled privacy mute during active
processing and verified the control state transitions, while the current Zoom
process passed exclude-mode capture with worker restart. No defaults, volume,
mute, privacy, or persistent audio configuration was changed by these checks.

## Verified in this qualification snapshot (2026-09-16)

The guarded integrated acceptance chain passed at commit `1e9c60ce`, including
the x64/ARM64 source gates, 234 UI tests, unsigned artifact/NSIS smoke,
traceability, and documentation validation. The generated installer was
4,760,908 bytes and was removed after the disposable smoke test.

- The locked Rust workspace passes its current package tests and doc-tests,
  formatting, and strict Clippy; the guarded native tests remain explicitly
  opt-in.
- M07 headless acceptance passes 36 CLI tests, 3 MCP interoperability tests,
  173 control tests (2 guarded live tests intentionally ignored), 70
  plugin-host tests, 13 worker-process tests, and 26 shell tests. The shell
  supervisor persists crash markers and keeps a stopped control plane
  available in safe mode.
- M08 disposable artifact preparation creates and verifies unsigned x64 CLI,
  native-shell, and plugin-worker artifacts, SBOM metadata, notices, checksums,
  and a manifest, validates bounded PE headers for x64 executables, then removes
  the temporary output.
- A transient Tauri 2.11.4 NSIS bundler smoke also succeeds with `--no-sign`;
  the generated installer is removed and is not a production or installability
  qualification result.
- VST3 SDK acceptance passes 51 SDK self-tests, 1,598 official validator tests
  with 0 failures, and the offline native mda fixture loader.
- A Windows-only, gated native x64 VST2 adapter is verified with repository-owned
  `VSTPluginMain` and legacy `main` fixtures, including chunk-state restoration,
  invalid-output rejection, crash containment, and hang reaping. This does not
  grant redistribution rights or make the VST2 extension release-qualified.
- Windows endpoint and application discovery failures preserve stable audio
  categories, unsigned HRESULTs, retryability, and remediation guidance;
  `AUDCLNT_E_DEVICE_IN_USE` remains distinct from `E_INVALIDARG`.
- The native WASAPI probes qualify shared capture across 13 endpoints,
  process-loopback include/exclude and controlled attribution, silent render
  lifecycle, and endpoint timing baselines. The guarded production Rust adapter
  smoke also passes bounded capture plus zero-valued `submit_bytes` render
  submission while preserving the media-device snapshot.
- The guarded control-owned native VB-Cable route qualifies exact capture and
  render endpoint binding, processor-bearing graph activation, bounded pump
  delivery, and clean start/stop. The latest 500 ms run observed 23,520
  captured frames, 23,424 rendered frames, and 183 processed quanta. It did
  not change defaults, volume, mute, privacy, drivers, or persistent audio
  settings.
- Shell-owned backend recovery persists crash markers and keeps a stopped
  control plane available after the safe-mode threshold, allowing an
  authorized operator to inspect and clear the latch without reopening native
  endpoints.
- The attended Tauri shell transport acceptance reaches the WebView's native
  RPC command and authenticated backend through a disposable pipe/database;
  manual visual accessibility and scaling review remains separate.

## Known limitations

- Rust capture retries the exact observed event-callback `E_INVALIDARG` with a
  fresh native-compatible polling client; busy-device and permission failures
  remain distinct and fail closed. The guarded live adapter smoke qualifies
  bounded adapter capture/render lifecycle, but is not evidence of complete
  AudioRouter graph routing.
- Production callback scheduling, physical acoustic latency, clock drift, and
  hardware/endurance qualification are incomplete. The current VB-Cable pump
  is a guarded transitional control-plane delivery path, not callback timing
  evidence.
- The managed virtual-audio driver is not included, installed, signed, or
  registered. Virtual-device lifecycle remains an honest unavailable
  capability.
- There is no production installer, signed package, upgrade/rollback proof,
  clean-machine qualification, or Secure Boot/Memory Integrity driver result.
- Plugin discovery and worker protocol protections are implemented, but full
  filesystem/network OS sandboxing, arbitrary plugin execution, and a broad
  third-party compatibility matrix remain open. The VST2 editor, rights, and
  release-qualification gates also remain open.
- Sign-in startup registration is verified at the native helper boundary, but
  an attended rollback run, manual accessibility, scaling, and first-time-user
  qualification remain open.

The native startup helper's HKCU Run boundary was requalified on 2026-09-14
with an opt-in enable/disable round trip. The test temporarily created only
the current user's `AudioRouter` value, verified ownership, removed it, and
confirmed the value was absent afterward. The native helper is qualified; an
attended shell/accessibility and clean-machine startup review is still
required before release claims.

The same guarded test was reattempted on 2026-09-17 in the current host and
was denied by the host's HKCU registry policy (`WIN32_ERROR(5)`) before any
write. A read-only query confirmed that the `AudioRouter` value was absent;
this is an environment validation blocker, not evidence of a successful current
round trip.

## Safety and recovery

The acceptance commands are configuration-safe: they do not change default
devices, volume, mute, privacy settings, drivers, or endpoint state. See the
[development quickstart](quickstart.md), [headless runbook](headless-runbook.md),
and [release qualification checklist](release-qualification.md) for commands,
backup/restore expectations, and recovery boundaries.

Do not install a third-party virtual cable and describe it as an AudioRouter
driver. Do not treat an unsigned manifest as publication-ready. Production
signing, driver installation, and any audio-stream experiment require separate
authorization and the appropriate isolated test environment.
