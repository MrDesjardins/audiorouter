# 09 — Interface, onboarding, and accessibility

Milestone ownership: M05 visual editor; M07 concurrent/API-driven changes; M08 usability/accessibility evidence. M01 establishes schemas consumed here.

## Layout and interaction model

**UI-16 — Visual groups.** Tools offers a rounded rectangular Group annotation
behind nodes and wires. Properties edits its name, background color, opacity
(default 5%; integer slider from 1–100%), and caption font size (default 18 px,
adjustable from 12–48 px). Drag the caption or background to move it; resize using its border.
Its interior must not block nodes or wires. Groups have no audio ports or
routing effect and do not require Save/Stop. Persist per-session beside local canvas layout; they are not
included in exported audio session files in this initial version.

Groups offer a **Move contents with group** toggle beside Lock position and
size. New groups enable it; existing annotations without that saved property
retain the previous rectangle-only movement. A tool or nested group belongs
to its smallest fully enclosing group, with stable group ID as the tie-breaker
for equal overlapping candidates. Partial overlap does not count. Membership
is frozen for a drag. A carrying group translates all owned descendants once,
preserving their relative positions; inner toggles govern dragging that inner
group itself. Resizing a frame does not scale or move contents. Locked frames
remain fixed, including during ancestor movement: carrying an ancestor with a
locked descendant is blocked until unlocked or carrying is disabled. Tools
inside a locked annotation remain individually editable.

Select multiple tools and/or groups with modifier-click or marquee selection
to show layout controls in Properties. Provide left/center/right and
top/middle/bottom alignment, matching smallest/largest widths and heights, and
horizontal/vertical equal edge spacing. Show conventional icons beside the
visible action labels. Multi-selection also exposes Lock and Move contents
for selected groups only, with mixed checkbox states; applying an option
updates every explicitly selected group, including unlocking locked groups,
without changing geometry. Selected carrying ancestors count as
one movement unit; sizing changes only explicitly selected rectangles. Locked
frames stay fixed and participate as alignment/distribution anchors. Equal
spacing keeps endpoints fixed and distributes between locked anchors; reject
insufficient room without moving anything. Tool sizes preserve usable minimum
dimensions. Positions, tool sizes and group settings persist per session as
local presentation preferences and never change audio topology. Provide local
Undo layout/Redo layout for geometry edits and connector-side choices; restore
only existing items and respect their current locks. Later layout edits or
undo retire the temporary Undo arrange shortcut. Layout history resets when
switching sessions. Invalid saved connector preferences fall back to defaults;
optional presentation storage failures never interrupt editing.

Layout history is bounded to 20 entries per direction. No-op commands,
including repeating an unchanged Arrange, neither add an undo step nor clear
redo. Undo arrange uses the same history path and permits Redo layout; it
does not maintain a second geometry snapshot. History never changes current
group lock/carry settings or resurrects deleted graph objects.

Decode local position, size and connector records into their allowed fields;
foreign saved fields must not override geometry identity. Match backend entity
ID bounds (128 UTF-8 bytes). Reject local presentation JSON above 1,048,576
characters before parsing; a rejected record uses default presentation and
does not change the graph. Oversized writes leave prior persisted data intact.
Unavailable local-storage access, including a denied browser getter, leaves
the in-memory editor usable.

The API page displays the optional localhost HTTP listener URL/port, start/stop,
the "Who can connect" choice and network URL (HTTP-09),
explicit token reveal/copy and a link to its local Swagger documentation.
See [HTTP acceptance](16-local-http-api.md).

The primary window gives the left-to-right canvas the available space and puts a clearly selected, tabbed workbench on the right. Its tabs provide addable input/processing/output tools, selected-node properties, session actions, MCP setup/activity, and diagnostics. Session selection and revision actions live in the Session tab; do not reserve a permanent session rail or duplicate the same actions in a tall header. Tool cards use an icon, title, and short description; unavailable capabilities say why. Keep start/stop in the top bar, alongside the live run state. Show Reconnect in the top bar only when the connection needs it, without moving the run state. Global microphone privacy mute remains available through Properties and a global keybind; omit the ambiguous "Mute mic" header action and the tray mute toggle. While privacy mute silences a source in a running route, the run state says so ("Audio running · Mic muted") and the affected tool cards show "muted". Do not add a separate Route status panel: the fixed top bar already shows run state and a second summary has repeatedly destabilized workspace height. At narrow widths, panels may stack without covering the graph. Detailed controls remain grouped under the selected workbench tab; advanced groups use progressive disclosure instead of one unbounded panel wall.

The MCP tab explains local assistant setup using the installed CLI path, database, named pipe, and an explicitly authorized client ID. It guides least-privilege access and shows a bounded stream of incoming tool-call names, safe argument summaries, and outcomes. Never record audio/media payloads, credentials, or hidden model reasoning. A Diagnostics view exposes recent UI failures and graph node/edge/revision checkpoints; the native backend log records RPC method, outcome, and a privacy-safe state summary in a bounded local file. No diagnostic writer runs in the realtime audio callback.

The canvas renders backend nodes, ports, edges, and statuses. It does not infer connections from proximity. While idle, show blue sending/start handles on output ports of every source and tool; hide orange receiving handles on input ports. Starting at a sending handle hides sending handles and reveals receiving handles. Color communicates the gesture role; accessible labels retain the actual output/input port roles. On drop, normalize either gesture to the canonical output-to-input edge and let the backend decide whether it is valid. Restore idle handles when the gesture ends or is cancelled. A keyboard connection dialog offers the same graph action. Template layout is automatic; layout changes never rewire audio. Application-capture nodes show whether the process is connected, closed, reconnecting, ambiguous, unsupported, or not prepared. Process presence does not imply signal; only fresh audio meters animate the route.

Device choices show channel layout before the endpoint name so similarly named stereo and multichannel endpoints are easy to distinguish. Keep distinct endpoint IDs selectable; never merge or suppress them based only on similar friendly names. A graph revision conflict tells the user the save was rejected, that the local draft remains, and that the latest saved graph must be reviewed before creating a new plan; it must not suggest retrying the same stale plan.

Remember the last selected session as a local workspace preference and restore
it when it remains available; restoring selection never starts audio. Clicking
the session name in the top-left header opens the Session workbench tab, with
the same action available from the keyboard. The header run state uses plain
text and a status dot, without a button-shaped background or border. Avoid a
second persistent sentence repeating that audio is running. Messages and
unfed-route warnings appear in a nonmodal bottom-right popover, outside the
workspace flow, with no empty reserved strip. Keep dismiss/recovery actions
accessible and long messages readable without moving the canvas. Canvas port guidance and connection-state samples live in a
"Canvas legend" disclosure that starts collapsed and expands on user action.
Clicking a canvas node or selecting one in the graph list opens Properties immediately.
Adding a tool may select the new node while keeping Tools open for repeated
additions.

Enabled and Bypass controls state their effective semantics: off inputs/sinks
are silent, off effects use their dry bypass, and Mute silences a connected
route. Changing these flags during playback saves and applies the planned
flag change immediately without an explicit Save or Stop; unrelated unsaved
names, parameters and wiring remain in the local draft. Retain prepared
streams and workers. Off native devices
contribute silence while remaining open until Stop, allowing live re-enable.
Display the changed state only after native activation is acknowledged;
otherwise explain that the playing route still uses its previous settings.
Timing does not show active
processing values for off/bypassed nodes or a stopped session.

Independent native paths publish actual source, prepared tool and mapped
destination meters in `system.diagnostics.nodeTelemetry`, using the same
meter fields as a single route. Shared plugin members expose the processed
group output at their graph boundaries; these meters do not claim separate
internal plugin measurements. A running worker or timing entry alone must
never animate a connection as though it carries sound.

## Requirements

Current VB-Cable-first onboarding selects and verifies existing VB-Cable,
Voicemeeter, physical WASAPI, or other installed virtual endpoints through the
shared API, then guides third-party application selection. It must not imply
that AudioRouter creates or installs a virtual device. The managed-bus
provisioning language in UI-01 remains a deferred signed-driver-profile path;
missing managed-driver capability is reported explicitly rather than treated
as a failed current-profile setup.

- **UI-01 — First run.** Explain source → effects → destinations with a small working example. Check backend/device readiness, offer the goal choice of UI-28 (never choosing a device silently), select mic/headphones and existing supported endpoints in the current VB-Cable-first profile, and guide third-party app selections. Managed virtual-bus provisioning remains a deferred signed-driver-profile option. Include a meter/test step for each destination. A Test Signal node provides in-place Play and Stop controls for its connected session route. An Audio File input imports bounded WAV/MP3 media, exposes only Play and Stop on its compact node, and keeps Pause/Resume, file selection, and looping in its inspector. It follows ordinary graph plan/commit plus session lifecycle. Mic monitoring begins muted; recording begins unarmed.
- **UI-02 — Canvas.** Support add/search, drag, connect/disconnect, rename, duplicate, delete, multi-select, zoom/pan, fit, and tidy layout. Provide undo/redo for graph edits using backend revisions. Node deletion is immediately undoable without a confirmation dialog and works with the Delete key while the canvas is focused. A dragged preview is visually provisional until saved. Persist positions separately from audio state. Copying a canvas node copies its kind, name, flags, and configuration into an app-local clipboard; pasting creates a new node with no graph edges or side-chain node reference. The clipboard survives switching sessions in the same app window. Offer Copy on a node's context menu, Paste on the canvas context menu, and Ctrl+C/Ctrl+V when a node is selected; pasted nodes join the current draft and use ordinary plan/commit validation.
- **UI-03 — Connections.** Label ports by role and channels; distinguish audio and sidechain ports. While idle, show blue sending/start handles on every node's output ports and hide orange receiving/input handles. During a sender-start drag, show only receiving handles until drop/cancel. Tools and Mixers use the same affordance as microphones and other sources. Create the same canonical output-to-input graph edge regardless of drag direction; keep keyboard connection available. Every output port may feed multiple independent downstream inputs regardless of source or tool kind; an ordinary destination input accepts one incoming edge. A Mixer input accepts multiple explicit source edges and its output may feed one or more destinations. When a second source is connected to an already-fed ordinary destination input, insert a draft Mixer before that destination and connect both the existing and new sources to it; preserve the existing route and make the topology change undoable. When a Physical Output is already fed directly by a source that also feeds the requested Mixer, route the output through that existing Mixer and remove the now-redundant direct edge so one signal is not heard twice. Mark the selected path without dimming unrelated active routes or making selection look like audio activity. Pause, remove, and insert controls have distinct icons and explanatory tooltips. Show invalid target reasons before drop where known, then display backend rejection if state changed. Insert-a-mixer and remove-and-reconnect are explicit previewable operations.
- **UI-04 — State.** Distinguish running/stopped, enabled/bypassed/muted, missing/faulted, and recording/paused using text/icons as well as color. Application-capture sources additionally show process lifecycle: connected, app closed, reconnecting, ambiguous, unsupported, and not prepared. Animate flow only when relevant activity exists; a static connected line means configured connectivity. Silent-but-valid is different from disconnected. An open but silent process must not imply audio activity. Provide reduced-motion mode.
- **UI-05 — Inspector.** Offer sliders plus precise text entry, unit labels, reset, presets, pre/post meters, and an effect of change summary. Rejected values remain an editable draft with a reason; do not display them as active. Expensive rebuild operations show progress and preserve last committed values on failure. Audio File settings include descriptive source state, a WAV/MP3 picker, and a loop toggle that remains editable while the session is running; loop changes use the live parameter-save path. Decoding is backend-owned and bounded. Temporary voice takes use an already-connected Recorder node on a running route and become expiring backend media after the temporary WAV and library row are removed, kept for good once a saved session plays them. A Play the backend refuses for one node (`nodeNotReady`) marks that node on the canvas with an outline and a "Cannot play" tag over its edge, without resizing it, selects it and opens its Properties; the mark stays until that node changes or Play succeeds; Sound Check is limited to 10 seconds (UI-24). The local shell may request `Record`; it does not gain capture-device or endpoint-administration authority. Voice recording controls may not capture through renderer/browser APIs.
- **UI-06 — Routing explanation.** Selecting an output shows “Receives audio from” with all source paths, processing, muted/bypassed sections, and latency estimates. `Voice Chat` must visibly exclude desktop/call-return in the reference template. Explanations come from `routes.inspect` and remain available headlessly.
- **UI-07 — Live editing.** Parameter changes use bounded/coalesced requests during dragging and one final committed target. Topology edits use backend plan/commit; the UI presents one Save route action and requests a second confirmation only for warnings. Local UI optimism never overrides a backend conflict. When another client edits, merge nonconflicting presentation state and render the new authoritative graph. Show who changed what using client identity, not guessed person names. Automatic parameter saving is optional: Settings → Appearance → Live autosave (default on). When off, parameter edits stay as an unsaved draft until Save, while enabled/bypass changes remain immediate. At most one automatic save runs at a time; edits made during it collapse into the latest draft and must not raise a review warning.
- **UI-08 — Safety and errors.** Feedback/duplicate warnings identify actual paths and remedies. Missing devices remain on the canvas. Offer rebind, retry, inspect, or stop according to backend capability. A stopped saved physical input may be rebound automatically only by CAP-02's unique exact-name rule, through graph plan/commit; audio remains stopped until Play. Dirty drafts, running routes, and unmatched or ambiguous bindings remain unchanged and require manual repair. No hidden fallback to a new microphone. An emergency privacy mute affects physical capture contributions immediately through the backend; clearing it never starts stopped sessions or recorders.
- **UI-09 — Sessions/presets.** Create, duplicate, rename, export/import, start/stop, and designate startup sessions. Imports open stopped with unresolved bindings highlighted. Include templates for UC-01, processed mic, app recording, and mix-minus. Presets expand into inspectable ordinary nodes. Header Play/Stop starts or stops the visible canvas route; it does not start a stopped Test Signal or Audio File source. Test Signal Play/Stop controls only that tone through the authorized source transport and may first start a stopped route. A routed, enabled Test Signal Play remains actionable when endpoint readiness is missing so the backend can report the specific start failure. Audio playback still requires the session's exact native endpoint preparation.
- **UI-10 — Background controls.** Tray controls list session states, recording states, and open/quit actions. Omit the global mute toggle; privacy mute remains available through Properties and a global keybind. Keep the menu short (owner, 2026-11-07): a session/mic status line and a recording line ("Not recording" when idle), then Open, one item that names its action ("Play" when stopped, "Stop audio" when playing; a greyed twin was too subtle), then “Quit and stop audio”, which explicitly stops the backend after recorder finalization. The status refreshes when the menu opens; there is no Refresh item or backend pipe line. Closing the window with its own close button keeps audio running. Keyboard control is Windows-wide only (owner, 2026-11-16): Settings → Keyboard shortcuts defines global keybinds that start or stop the session, toggle privacy mute, push to talk, or trigger a soundboard slot; there are no separate in-app audio shortcuts. Offer optional always-on-top compact meters and global shortcuts, with conflict/rebinding support. Shortcuts dispatch API actions.
  Global keybinding creation shows name, action and shortcut together in an
  expanded draft. Add is directly visible outside name-edit mode. Nothing is
  registered until Save; Cancel discards the draft and a failed save preserves
  it for retry. Saved names retain a visible shortcut/action summary. Keyboard
  focus can enter shortcut recording and Tab leaves it without assigning Tab.
  Expanding a saved binding offers a labelled trash-can Delete keybinding
  button. Manage supports selecting several bindings and deleting them with
  a trash-can action and a stable selection count. Destructive confirmation
  identifies the binding or selected count; Cancel leaves bindings unchanged.
  Failed deletion retains bindings and selection for retry.
- **UI-11 — Accessibility.** All essential actions work without dragging or a mouse. Provide a structured list/tree view of routes, descriptive accessible names, logical focus order, focus restoration after dialogs, high-contrast/light/dark modes, 200% zoom, and non-color status cues. Target WCAG 2.2 AA applicable criteria plus Windows Narrator testing; record the exact audit checklist in M05.

  Properties chart labels retain an 11 CSS-pixel minimum after SVG viewBox
  scaling. Reserve room for those labels inside each chart; resizing the
  panel must not crop axis titles or tick labels.

  The session-name navigation button and map-close button have targets at
  least 24 CSS pixels in both dimensions, with visible keyboard focus.
  Closing the map returns focus to its Map toggle without changing the
  header or canvas geometry.

  Workspace chrome suppresses the browser context menu. Text fields,
  editable content, links, diagnostic code and selected text retain their
  useful native editing/copy actions. Canvas tool menus remain available
  by pointer and keyboard; text selection is not disabled globally.

  In the Windows desktop shell, disable WebView2's built-in browser
  accelerators (including Find, Print and Reload). They must not open browser
  chrome or reload the editor. Continue delivering keyboard events to the
  app, including its canvas and editing shortcuts; ordinary text selection,
  copy/paste and editing remain available.

  Generic boolean tool settings, Duck phase switches, Audio File Loop,
  single-group lock/carry and manual-recorder dither
  show fixed-width On/Off text beside the switch. Their accessible names
  remain the setting names; current state is a separate description.
  Pending Save styling, including high contrast, keeps the header geometry.
  Multi-group options retain Mixed/On for all/Off for all. Dither remains
  disabled and Off for Float32 WAV and MP3; changing format does not start
  recording or otherwise alter the recorder lifecycle.
  Picker visibility and plugin pass-through switches also show separate
  On/Off state text. A hidden device's name and format remain fully readable;
  hiding it is a local picker preference and does not disable it in Windows.
  Pass-through keeps the voice-protection explanation and deliberate recovery
  behavior; its state text does not authorize or perform a plugin load.
- **UI-12 — Responsiveness.** Remain usable at 1280×720 and 100–200% Windows scaling; panels may collapse. Long names wrap/truncate with accessible full labels. Virtualize large lists/canvas where needed and throttle meters. No web audio engine or processing in the renderer; browser microphone access is unnecessary.
- **UI-13 — API availability.** If backend disconnects, display a reconnecting/offline state and retain the last snapshot as stale. Disable dependent mutations, do not queue unbounded audio edits, and resync snapshot/revision on reconnect. Closing/reopening a plugin editor does not affect its audio.
- **UI-14 — Recorder UI.** Expose record/arm/pause/split/stop, destination, disk error, duration, and file library actions. Clearly separate deleting a node, removing a library entry, and recycling a recording file. Do not bury recording activity when the session sidebar changes.
- **UI-15 — Signal flow visualization.** On active connected routes, show sound traveling in the edge direction between nodes, including from application-capture and microphone inputs through processing to destinations. Represent recent signal level with a clearly visible, smoothly varying stroke width (bounded by a design-system minimum and maximum), with a restrained moving highlight or pulse; do not use a single 1 px line as the only activity cue. Animate only when fresh backend meter/telemetry reports signal on that route, and keep configured-but-silent, stopped, muted, bypassed, stale, disconnected, and faulted states visually distinct. Base width on bounded peak/RMS meter values using smoothing and hold/decay so ordinary audio is legible without flicker; clamp values and never imply activity from a connection alone. Flow direction follows graph topology. The effect remains legible at supported zoom levels and high contrast, has a reduced-motion/static equivalent, and exposes equivalent text/meter values to assistive technology. It is presentation only: no browser audio processing, inferred routing, or per-frame backend polling; consume the existing bounded meter/event path and respect NFR-08 freshness/rate limits.
- **UI-17 — Stable layout (UX rule).** Nothing may shift, bounce or push other content up and down because live data, measurements, status or hints change. Content that comes and goes while the user watches (suggestions, live status, pills, warnings, readings) occupies a reserved slot of fixed or minimum size: render the slot always and swap its contents, with a waiting/placeholder text and a disabled action when there is nothing yet. Keep the last good value instead of hiding a box when an estimate briefly becomes unavailable. Fix the width of changing numeric labels (tabular digits, minimum width). Global notifications may instead float outside layout without reserving an empty slot; showing or dismissing them must not move the workspace. Layout may change only in response to a deliberate user action such as opening a section, switching a tab, or resizing. Regress it by sampling the position of content below the changing area during live updates and requiring it to stay put.
- **UI-18 — Version and new-version notice.** The window title and the header show the running version (for example "AudioRouter 0.0.8"). Unless the user turns it off in Settings → New versions (default on, per-user preference), the app normally reads the public GitHub releases list of this repository once a day (cached; a cached answer for an older app version is ignored after an upgrade; turning the check off forgets the cached answer). It looks at the newest 20 releases by publication date and accepts a published, non-draft release with a higher `vMAJOR.MINOR.PATCH` tag only when that release carries the matching `AudioRouter_<version>_x64.msi` or `AudioRouter_<version>_x64-setup.exe` installer. The New versions panel offers “Stable and prerelease versions” (default) or “Stable versions only”. When a newer release exists, the header line shows "<version> available"; it opens that release page in the default browser through a shell command that accepts only this repository's `…/releases/tag/vX.Y.Z` address. Settings shows the last successful check, the next attempt and a “Check now” action; a failed check is retried with exponential backoff for up to 12 hours, then waits until the next day, and never blocks the app. The panel reports offline, rate-limited and other failures honestly instead of claiming a successful check. **In-app update (owner decision 2026-11-30, SEC-11).** A copy installed from the per-user MSI, whose build carries the updater public key, downloads a newer release found by this check in the background, unless the user turns off “Download new versions in the background” (Settings → New versions, default on). The page passes only the release tag; the desktop shell reads `https://github.com/MrDesjardins/audiorouter/releases/download/<tag>/latest.json`, accepts only the `windows-x86_64-msi` entry for exactly that version, verifies the MSI's minisign signature with the compiled-in key, and stages it beside the database. The header then shows “Restart to update to <version>” (two clicks, like Quit), and Settings shows progress and failures in a reserved line. Restarting runs Quit's backend finalization (finish recordings, stop sessions); a refusal or unanswered backend installs nothing. It also refuses while another program runs from the install folder (for example an MCP client's `audiorouter-cli.exe`), because Windows would otherwise ask to restart the computer. The shell re-verifies the staged file, starts `msiexec` in passive mode without elevation and exits; the installer reopens the new build. Turning background downloads off stops any download and deletes the staged file; the header returns to the plain “<version> available” notice. NSIS installs and development builds keep the notice and release-page link. Install and restart are not reachable from REST, MCP or remote clients. While the window is running, a due check also runs when it regains focus or visibility or when the connection returns. The request sends no identifier or audio information beyond an ordinary HTTPS request. The notice stays on the header line (UI-17). Unit tests and automated browsers never contact GitHub (an injected list or a no-network fetcher is used). User-authorized 2026-10-03; see PROD-06.

Stack simultaneous warning/action notices in the bottom-right notification
popover without reserving workspace height. Neither the canvas nor sidebar may
cover their action or dismiss buttons. Long sidebar content (including Timing) scrolls within the workspace
without pushing the canvas down. Connection guidance explains the sending
blue output to receiving orange input gesture; an occupied-input notice must
distinguish replacing that input from sending the tool's output elsewhere.

The Advanced EQ property editor presents the backend `parametricEq@1` node as a
logarithmic frequency graph with up to sixteen selectable points. Dragging a
point changes its frequency and applicable gain; precise frequency, gain,
filter type, and Q controls remain keyboard accessible. The response curve
comes from `processors.response`, not an independent renderer DSP model.

The filter selector also offers Band pass and All pass (DSP-02 completion).
For these types, frequency and Q remain editable,
gain and pass slope are inapplicable, and graph dragging changes frequency
only. Explain that Band pass keeps a frequency band and All pass changes
phase without changing level. An All pass point sits on the 0 dB line.
Verify selection, precise entry, drag behavior, and save/reload using the
shared backend types, plus dark, light, and high-contrast visual checks.

The bell-shaped peaking filter is labelled **Peaking/Band** in the editor, distinct
from Band pass; its stored identifier stays `peaking` for compatibility.
An active-point selector offers point number, frequency and filter name
without changing any parameter. Small pointer motion while selecting a
graph point must not count as a drag.

Undo and Redo appear beside Save/Play in the top bar with icons, accessible
names and shortcut hints. Ctrl+Z undoes and Ctrl+Y redoes route edits,
including tool values, and layout changes (moving or resizing tools and groups,
right-panel width), newest first. Each history restores only its own data.
Keep bounded local history across the UI's own Save
and live autosave; restore content against the current backend revision.
Clear history on session changes or external graph replacement; a new edit
clears redo. Ordinary text fields retain native text undo; numeric tool
fields use route undo and immediately display the restored value. Undo of
a stopped saved route makes an editable draft to Save; parameter-only undo
while playing follows the same live-apply path as other parameter changes.

- **UI-19 — Focused settings and local themes.** Replace Setup with Status (six readiness checks and Audio devices on this PC), Virtual Cables (cable status, management and third-party app routing guidance), and UI Options (theme and connection animation preferences). Audio-device consent and version checks each have their own Settings page (UI-29). Remove the header theme selector. Provide up to 24 editable custom palettes, each with a unique bounded name, a dark/light base and fixed color keys; users create, select and delete them (built-in themes cannot be deleted, and deleting asks first). Import adds a palette rather than replacing one. Import/export version-1 AudioRouter theme JSON files, at most 32 KB, with six-digit hex colors only; reject invalid files without altering the active palette. Export appearance alone and persist locally. Preserve dark/light/high-contrast modes and the global form style. Recording’s empty library state belongs inside its library card. Local MCP setup guides assistant choice, connection name, explicit client permissions, app-specific setup and a read-only connection check; retain standard stdio terminology only where an app asks for its transport.
- **UI-20 — Visual tool guides.** Provide a dedicated public static page for every addable built-in tool, source, destination, VST node and visual Group. Each guide explains its purpose, signal behavior, every exposed configuration field (bounds/defaults or honest dynamic-selection limits), actions and concrete examples. Include accessible conceptual signal illustrations with explicit Play/Pause/Replay/seek, keyboard support, static reduced-motion state and offscreen pause. EQ explains all eight shapes including all-pass phase; input channels show stereo/mono/left/right. Never represent illustrative diagrams as measured DSP or live audio. A guide may also include a separately labelled portrait recording of the real Properties panel. When sound is included, it is deterministic synthetic input rendered through the production processor offline, with the matching UI value and telemetry; this is not live device, microphone, hardware, network or arbitrary plugin evidence. Configuration-only recordings make no claim that a property changed audio. Keep conceptual diagrams labelled as conceptual and unchanged. Recordings show only the Properties panel, keep its top live visual/status area in view during playback, and briefly reveal a changing lower control before returning to that top. Link visibly from tool cards and Properties; native opening accepts known tool kinds only. Repository desktop builds may open the generated local page for review; installed builds open the canonical public guide. Site publication remains a separate authorized operation. Scope and framing decision: [2026-10-29 tool-guide capture decision](../plans/active/evidence/2026-10-29-tool-guide-capture-decision.md).
- **UI-21 — Voice level target zone.** The Meter inspector shades a voice target zone (peaks −18 to −6 dBFS) on its scale and shows one level verdict in a fixed-height line: waiting for sound (meter inactive, no peak, or peak below −50 dBFS), too quiet (below −18), in the zone (−18 to −6), loud (above −6 and below −1) and too loud (−1 dBFS or more). Recorded clipping keeps its own existing status line. The verdict follows the loudest channel's displayed held peak, so it does not flicker with each telemetry update, and is labelled as a guide for voice. It changes no audio or saved data.
- **UI-22 — Hidden devices.** Audio devices on this PC offers a "Show in pickers" switch for each active device. Hidden devices are left out of the Input Device and Output Device pickers on this PC only; the node's own saved device is always listed, and the picker shows a disabled line with the number of hidden devices and where to show them again. The preference is local (bounded to 256 endpoint IDs); unreadable or invalid storage hides nothing. Hiding never changes sessions, bindings, Windows or the backend.
- **UI-23 — Application source picker and groups.** In Signal Flow, let the user add one running application or select an existing `.exe` while it is closed. Keep the current exact-instance selector for a running-app choice. A closed-app `.exe` choice stores its executable name and full path with an `allVerifiedInstances` selector, never a PID; capture remains silent until a verified process is available and the route is started. Let the user select multiple running applications and/or executable paths to create separate Application Capture nodes feeding one ordinary Mixer. The nodes and Mixer remain independently editable and use normal graph validation, save and undo. Do not start applications or change their Windows output. Explain that selecting a parent app and one of its helpers may duplicate its process-tree audio until CAP-10 overlap detection reports it.

**UI-24 - Sound Check.** Audio File Properties may record a voice sample from an already-connected Recorder node while its route is running. Limit the sample to 10 seconds, with a user stop action, and import it only through the existing bounded temporary-WAV path; the resulting media expires after 24 hours unless a saved session plays it (saving a session that references it makes it permanent), and is not added to the recording library. Explain that the Audio File source must be planned and committed before playback. Play uses ordinary backend source transport through the committed downstream graph and its effects. Do not open or select a microphone, capture through browser APIs, or silently alter a running or saved route.

**UI-25 - Soundboard.** The Soundboard tool is a source with no input and up to nine sound slots (SND-01 to SND-20 in `docs/plans/archived/2026-11-01-soundboard.md` and its linked plans). Each slot is a button on the canvas card, with a Play button, caption (default: the file name), level, play mode and Add, Change and Delete controls in Properties. A sound is either a built-in library sound, stored as a `lib:<id>` reference and chosen in a searchable, category-filtered picker that previews on this computer only, or a file the user imported (WAV or MP3, up to 120 seconds, about 256 MB decoded per board). Built-in sounds are CC0, public domain or original; they are bundled with the program, never downloaded. Triggers go through `soundboard.trigger` and `soundboard.stop` (session-control scope), so the canvas, the API and the Stream Deck Sound action behave the same; the audio callback only reads a bounded lock-free queue, and triggers of one slot closer than 50 ms are ignored and counted. Card rows have a fixed height and playing state changes colour and a transform only (UI-17). In-app global keyboard shortcuts and a ready-made Stream Deck profile are not part of this requirement.

## Defaults that reduce work

Tool-card guide access is a compact question-mark target inside the card's
visual boundary, with an accessible tool-specific name. Help opens the guide
without adding the node; the add action and help are separate sibling controls.
Properties reserves the measured height of every wrapped workbench tab row
plus spacing, so its Selected node heading never covers the bottom tabs.

Each guide teaches a concrete setup sequence, expected result and first fault
check. Relevant sound examples show named input/output waveforms and reference
listening through one shared transport. Multiple-input examples use distinct
sources; Duck's key is control-only. Recorder replays only the completed example
interval. Example meters derive from the played samples before monitor gain.
Synthetic simplifications are stated per tool; device selection, arbitrary
plugins and visual groups do not imply an audible browser demonstration.

Desktop startup detects an existing same-user, same-Windows-session AudioRouter
instance before opening the database or contacting its backend. Show “There is
already an instance running. Please close it.” Offer Cancel and an explicit
force-close-and-continue action that explains audio stops and unsaved work or
unfinished recordings may be lost. Cancel leaves the old app untouched. Never
infer another process from an already-prepared audio worker error or terminate
unverified applications. Windows denial gives manual-close guidance.

Logs provides Open logs folder and Copy folder path. The fixed app-owned folder
opens in Explorer; support instructions identify current/previous shell, backend
and discovery JSONL files and ask for reproduction steps/time. Missing clipboard
or Explorer access provides a useful fallback; browser previews explain that
local log access requires the installed desktop app (UI-13, SEC-10).
Logs also offers Copy support bundle: the shell writes one new ZIP to the logs
folder (manifest with app/build/Windows version, the last 2,000 lines of the
backend, shell and MCP activity logs, and the client diagnostics, each line
path-filtered) and selects it in Explorer; nothing is uploaded. A Verbose
logging switch calls `diagnostics.setVerbose` and shows the time left in a
fixed-width status that never moves the panel (UI-17); it expires after one
hour. Failed requests add a client diagnostics row with the method, error
category and request ID (P2-3).

Desktop startup detects an existing same-user, same-Windows-session AudioRouter
instance before opening the database or contacting its backend. Show “There is
already an instance running. Please close it.” Offer Cancel and an explicit
force-close-and-continue action that explains audio stops and unsaved work or
unfinished recordings may be lost. Cancel leaves the old app untouched. Never
infer another process from an already-prepared audio worker error or terminate
unverified applications. Windows denial gives manual-close guidance.

Logs provides Open logs folder and Copy folder path. The fixed app-owned folder
opens in Explorer; support instructions identify current/previous shell, backend
and discovery JSONL files and ask for reproduction steps/time. Missing clipboard
or Explorer access provides a useful fallback; browser previews explain that
local log access requires the installed desktop app (UI-13, SEC-10).
Logs also offers Copy support bundle: the shell writes one new ZIP to the logs
folder (manifest with app/build/Windows version, the last 2,000 lines of the
backend, shell and MCP activity logs, and the client diagnostics, each line
path-filtered) and selects it in Explorer; nothing is uploaded. A Verbose
logging switch calls `diagnostics.setVerbose` and shows the time left in a
fixed-width status that never moves the panel (UI-17); it expires after one
hour. Failed requests add a client diagnostics row with the method, error
category and request ID (P2-3).

The primary graph remains a canvas; it has no List view switch. The canvas
toolbar provides Route list, the Keyboard graph controls with node selection and the same
connection/topology actions for keyboard and screen-reader users (UI-03/11).
Network Properties shows a static two-computer audio direction diagram,
configured IP and matching UDP port; configuration alone never implies signal.

Give nodes descriptive names such as `USB mic`, `Voice EQ`, and `To Discord`. Position sources on the left and sinks on the right. Offer mono-mic to stereo mapping automatically as an explicit edge matrix. Use preconfigured conservative voice presets and show their purpose. Do not make the user select a sample rate or buffer period during routine onboarding; show negotiated values under diagnostics.

Device selection should show both a familiar label and a disambiguator such as USB interface/role. The user can audition input levels before starting a route, but any microphone test is an explicit capture action with visible state. Setup persists incomplete drafts without activating them.

## Follow-up interaction slice

The next M05 usability slice adds a bounded, graph-native **Test Signal**
source and visible meters. The source must be an ordinary inspectable graph
node, remain stopped/unarmed until the user deliberately starts the session,
and expose frequency, level, and duration controls through the same validated
parameter path as other nodes. It must not use Web Audio or browser microphone
access. Destination meters must show signal presence, peak/RMS values, and
clipping/stream state so a user can confirm a route before involving a
microphone, VoiceMeeter, Discord, or another application.

VoiceMeeter and other installed virtual endpoints are compatible exploration
boundaries in the current VB-Cable-first profile. The UI should say that the
third-party application may remain open; the user only needs to stop or close
it when it owns the exact endpoint AudioRouter is explicitly preparing. The UI
must distinguish “no signal,” “not prepared,” “stopped,” and “endpoint owned by
another client.”

The editor remains transport-independent: the same versioned backend contract
must be usable by the desktop shell, CLI, and MCP. Browser access is not a
current capability because the implemented transport is an authenticated
same-user Windows named pipe; a loopback HTTP/WebSocket adapter requires a
separate origin, enrollment, authorization, rate-limit, and lifecycle gate.

The Test Signal acceptance must include: add source, set a conservative tone,
connect it to an enabled physical output, plan/commit, prepare the exact
endpoint, click Play on the Test Signal node, observe meters, click Stop, and
confirm that no endpoint default or persistent audio configuration changed.
The node controls start and stop the entire session, so the UI states this
clearly when other sources are present. An unrouted or disabled Test Signal
cannot be played from its node card. The controls do not prepare endpoints or
grant `deviceAdministration` implicitly.

The signal-flow visualization acceptance must additionally cover a live
microphone source and an application-capture source. For each, verify that
fresh signal produces a directional, level-responsive edge stroke through
connected nodes; silence decays to the configured static edge; stopped,
muted, stale, and faulted states do not suggest healthy flow; and changes to
stroke width follow meter updates without changing graph state. Verify
reduced-motion, keyboard/list access to equivalent levels and states, and
readability at 100–200% scaling and high contrast. A static/fake meter fixture
can verify rendering behavior, but live source visibility needs attended
Windows evidence.

## Session refresh and audio readiness

Session refreshes must preserve an unchanged graph's draft, selection, layout,
and action messages. Incoming newer revisions replace a clean draft; they leave
a dirty draft intact with explicit conflict guidance. Older snapshots and local
creation responses must not override a newer committed revision. Graph plans
and route inspection target the selected session, and commit success updates the
saved revision without requiring reconnect. Play may temporarily preview the
validated current draft without saving a new revision when the selected session
has a prepared native endpoint. Stop ends the preview and leaves the saved
session unchanged. Unsupported source combinations fail with an explanation;
a simulated runtime must never be presented as successful audio playback.

Canvas rendering must retain measured node dimensions and in-progress positions
across meter refreshes. Capture privacy mute must not hide measured signal flow
from Test Signal or Audio File sources; capture-only paths remain marked muted.
- **UI-28 — Goal choice (DEC-UI-21, owner request 2026-11-05).** On first run, and from Settings → Help and Ctrl+K at any time, "What do you want to do?" offers Mic to Discord, Clean up my mic, Game and voice for Discord, Record a podcast and Start empty, plus Record one app and Talk to a guest without echo (the templates UI-09 names). The backend defines them (`sessions.goals`, `sessions.createFromGoal`), so REST and MCP get the same routes. A goal makes an ordinary stopped session of inspectable tools: nothing plays until Play, no device is bound, no microphone reaches a monitor output, no recorder is armed, and every goal compiles for the engine. The result names what is still to choose. A goal that wants an app asks once, and "Choose later" makes the route without it. A new route opens arranged. The choice is shown once: it never appears to someone who already has a saved route, and "Not now" ends it.
- **UI-29 — Tabs and Settings (DEC-UI-21a).** Five daily tabs: Tools, Properties, Status, Session, Recording. Apps and Timing are views of Status. A gear opens Settings, which fills the workspace and holds Virtual Cables, Plug-ins, Device access, Appearance, When AudioRouter starts, Keyboard shortcuts, New versions, Help, AI assistants (MCP), API, Logs and support, Connected clients, Session as JSON, Tool catalog and App identity. There is no Advanced tab.
- **UI-30 — Mic test.** The Status tab tests a microphone that is already playing: 5 seconds, judged on the loudest moment against the UI-21 voice zone. All states share one reserved card (UI-17): "Listening for 5 seconds…", "Good: we hear you, in the voice zone" with "This checks the level at this input only. It cannot tell what other apps hear.", too quiet, too loud, and "No sound from this mic" with a link to Windows sound settings. It only reads meters. It does not record, change the route, start audio or choose another input, and it refuses to run on a stopped route or under privacy mute, which it does not report as a dead microphone.
- **UI-31 — Compare by ear (DEC-UI-21b).** Properties offers "Hold: without this tool" and "Hold: without the chain" on a playing route, with the warning "This is live. While you hold, anyone hearing this route, on Discord or a stream, hears it too." `nodes.compare` bypasses the tools in the running engine and in memory only; it never edits or saves the session. Releasing, losing focus, hiding the window and leaving the panel all restore them, and the backend ends a hold by itself after 30 seconds. The chain stops at any split or join, so another branch's sound never changes. A hold is not offered to assistants (`MCP_EXCLUDED_METHODS`). A preview only the user hears is not built, so a hold on a protected voice path is audible to listeners by design, and only with this warning shown.
- **UI-32 — My presets.** Properties saves a tool's settings under a name for that kind of tool, on this PC, through `toolPresets.list/save/delete` and the default MCP tools. Choosing one is an ordinary undoable edit. Each preset is validated against the tool's own limits (at most 200 presets, 64-character names).
- **UI-33 — Find anything.** Ctrl+K searches actions, tools, settings, cards on this route and sessions by keyboard. Nothing in it deletes anything.
- **UI-34 — Change history.** Session lists changes since the last save, in plain words, with undo back to any of them, and saved versions from `graph.versions` with time and who saved. "Who" is an enrolled client's own ID or "this PC", and "not recorded" otherwise; a person is never guessed. "Go back here" (`graph.restorePlan` then commit) makes a new saved version, so later versions remain, and it refuses while there are unsaved changes.
- **UI-35 — First-minute tour.** After the first goal, three skippable steps point at where tools are added, how to connect them and Play. It never starts audio and can be replayed from Settings → Help.
- **UI-37 — Interface languages (L10N-01–08, owner request 2026-11-19).**
  AudioRouter-owned interface text comes from one catalog per language,
  `ui/src/i18n/locales/<BCP 47 tag>.json`; adding a language means copying
  English, translating it and running the catalog check, with no component or
  language-list edits. English is the reference and fallback. The app bundles
  the catalogs and picks an explicit saved choice, then the ordered Windows
  languages, then English, matching exact tags before script or language
  parents. Settings → Appearance offers Language, with System default first
  and each language named in its own language. Switching is immediate: it
  keeps audio, drafts, selection and canvas positions, refreshes open text,
  search and the native tray, and updates document language and direction.
  User-entered names, IDs, API and wire names, file paths, endpoint
  identities, plugin/vendor names and canonical values are never translated.
  Severity, expiry, permissions and recovery decisions use structured state,
  never English wording. Known backend errors map through the UI; unknown
  errors keep their technical detail. Numbers, dates, durations, chart ticks
  and list joins follow the selected locale while request values stay
  canonical. Longer text must wrap at 200% zoom in every theme without live
  slots moving (UI-17); right-to-left support is declared only after a
  reviewed right-to-left catalog and narrated acceptance. Shipped catalogs
  are complete and validated: metadata, duplicate keys, placeholders, plural
  categories and supported markup. A fluent reviewer approves terminology and
  safety text before a language is offered.

- **UI-36 — Canvas readability and aids.** Body text is 14 px. On loading a route, fit the complete route into the available canvas, including routes that require shrinking below 100% zoom (owner decision, 2026-11-07). Cap the initial zoom at 100%; users can zoom in to read and edit individual cards. The fit button and Arrange also show everything. Cards snap to a 24 px grid, with alignment guides, a minimap and arrow-key movement. Properties groups settings in sections that show their values while closed and are remembered per kind of tool on this PC.

Native preparation guidance distinguishes control connection readiness from
audio readiness and explains the exact endpoint and authorization steps.

- **UI-25 — Output Switch.** Provide an addable Output Switch routing node with
  one input and two output ports, A and B. Name both ports in the canvas and
  connection controls. Properties shows the selected output and lets the user
  switch between A and B while audio is running; generic `nodes.toggle` and
  Stream Deck discover the selected-side choice. Only the selected output
  carries audio. The old output fades to silence before the new output fades
  in, so both never receive a transition copy. If the selected port is
  unconnected, the node is silent; it never falls back to the other port. Show
  the selected side as routing state, not effect activity.
- **UI-26 — Apps (DEC-22).** The **Apps** view of the Status tab compares what
  Discord uses (CAP-15) with the session.
  - **Microphone:** the expected device is the recording side of a virtual
    cable the microphone path reaches. Follow the selected switch ports;
    disabled/bypassed sources, sinks and Mixers cannot confirm that path.
    Disabled compatible effects retain their dry path. A working speaker
    alone cannot mark the microphone setup Ready.
  - **Speaker problems:**
    - The 16-channel twin of a cable the session plays to.
    - The cable that carries the voice, so the call would hear itself.
    - A device that AudioRouter already sends captured Discord to, so it
      is heard twice. When that device is a virtual cable the user does not
      hear it, so it is a problem only when Windows shows an app recording
      the cable's other end (named, with the Output node that also sends
      Discord there); otherwise the speaker is Ready.
  - **Rules:**
    - Each problem names the device and the exact Discord menu step, with
      a Copy device name action.
    - A setting Windows does not report is never shown as wrong.
    - Only active sessions are judged.
    - The card keeps two rows in every state.
  - **Recommended settings:** Discord noise suppression, automatic gain
    control and echo cancellation are listed as conditional advice, not read:
    None when using Denoise, AGC Off when using Compressor, and echo
    cancellation Off only with headphones. A failed inventory refresh marks
    the retained check Waiting, including its top-bar chip.
  - **Top-bar strip:** shows a fixed-width Discord chip with icon and word
    when the session captures Discord or sends the microphone to a virtual
    cable. Whether it shows depends only on the session (UI-17).
  - **Refresh:** on window focus, every 10 s while the tab is open or the
    canvas has a device node, and never while hidden. Each refresh reads
    again shortly after, once the backend has rebuilt its inventory. The
    last good result is kept through a failure.
  - **Writes:** AudioRouter never changes Discord or Windows settings.
  - **Set up for Discord (D2):** offered by the microphone row when the
    session sends no voice to a cable, and by the first-run guide.
    - Step 1 offers active non-cable microphones (session's own, else the
      Windows default for calls) and whole VB-Cables, never a 16ch twin; a
      cable the session already uses is named as busy and not preselected.
      An optional Gate, Compressor and Limiter chain is on by default.
    - **Add route** adds microphone → chain → cable Input to the draft as
      one undo step, reusing free nodes already bound to those devices. It
      refuses a cable another source already plays into and a second voice
      route to the same cable. The review and any refusal share four
      reserved lines (UI-17).
    - Step 2 names the cable Output to choose in Discord, with Copy device
      name; the Discord card checks it live. No PC cable: the flow links to
      Virtual Cables instead.
  - **Device nodes:** each Physical Input and Output card keeps one footer
    line naming the apps with an active session on its device or its
    cable's other end, by relation: "Heard by" (records the other end of
    the cable this node plays into), "Sound from" (plays into the cable
    this input records), "Shared with" (also plays to, or loopback-records,
    this output's device) and "Also recorded by" (also records this input's
    device). Sharing never claims the app hears the node. The line never
    sizes the card and its text aligns with the port lines. Properties
    lists each app with its role in three reserved rows. A known app on the
    cable's 16-channel twin, or on the raw microphone while the session
    feeds a voice cable, is a warning: amber, marked "!", with its short
    form on the card and the full sentence in Properties. Neither the card
    nor the panel changes size when the apps change (UI-17).
  - **OBS Studio card (SEC-15):** shows "What OBS hears": each audio
    source, its device and what reaches it (Voice, Voice without effects,
    Discord, other session sources), with the problem in words.
    - **Problems:** the raw microphone instead of the voice cable; the
      16-channel twin of the voice cable; an output capture (Desktop
      Audio) that also carries voice on an overlapping OBS audio track.
      Duplicate voice requires live facts: both sources active in Program,
      explicitly unmuted, not Monitor Only, and sharing an enabled track.
      Unknown activity, mute, monitoring or track facts and saved-file
      inventories never establish duplication. This identifies duplication
      on an OBS track, not which track the stream uses.
      A default recording device resolves to Windows' communications role;
      a default playback device resolves to its console role, as OBS does.
    - **States:** not installed; closed (the last saved scene collection,
      read only, with no fix); running but not connected (three steps to
      turn on OBS's WebSocket server, then **Connect to OBS**; a password
      field appears only when OBS refuses or asks for one); connected.
    - **Fix in OBS** (connected only): a dialog lists one ticked checkbox
      per fix. Proposals and selections remain fixed while the dialog is
      open; polling cannot reassign a checkbox to a different source.
      AudioRouter previews exactly the ticked changes, verifies their
      starting values against the opened dialog, then applies that preview.
      A changed starting value requires cancel/check again; a disconnected
      OBS, collection change or observed replacement/removal of a proposed
      source cancels any pending preview. An error keeps the dialog open with the
      reason. **Restore previous OBS settings** is enabled only while the
      last change can be restored. **Disconnect** forgets the password and
      the restore list; after Connect, AudioRouter reconnects by itself
      when OBS restarts.
      Apply and Restore recheck the scene collection and source UUID;
      renamed or replaced sources are left unchanged. A source without a
      reported UUID is read-only and has no automated fix.
    - **Refresh:** status every 2 s while the tab is open, 15 s elsewhere,
      400 ms while connecting or changing, with one status read in flight.
      OBS itself is inspected every 10 s on the Apps tab and 15 s elsewhere
      while visible and idle, on window focus and when the tab opens.
      Background inspections pause during a connection/change. Timers and
      late responses cannot affect an unmounted view or another backend.
      A failed status read keeps the last facts, marks Waiting and disables
      changes until a successful read. Restore rejections and partial-change
      counts remain visible in a fixed four-line note slot; longer notes
      scroll (UI-17). A previous success cannot hide a new rejection.
    - **Top-bar strip:** an OBS chip when the session has a voice cable.
- **UI-27 — Setup check (owner request 2026-11-02).** The backend
  (`system.checkSetup`) compares every saved session with the active Windows
  devices and reports findings; the Status tab lists them and an assistant
  reads them through the default MCP tool `check_setup`.
  - **Judge use, not devices.** A device is judged only by how a session
    uses it: a 7.1 cable is correct for a Physical Input with Surround to
    headphones, works as a Physical Output (a stereo route plays on its front
    left/right and the other channels stay silent), and is wrong for an
    ordinary stereo Input device. A device no session binds is never reported.
  - **Same rules as Play.** A finding that says Play will be refused uses the
    predicate that native preparation applies, so the check and the refusal
    cannot drift.
  - **Findings:** each names the session, node and device, has a severity
    (`problem`: Play is refused or audio loops; `warning`: likely wrong;
    `tip`: optional) and a plain fix.
    - An output device that is not IEEE float32 with 2 to 32 channels at
      8–192 kHz (problem; mono is refused, a wider device plays the route on
      its first two channels).
    - A Surround input whose device is not a supported 5.1/7.1 float device
      (problem).
    - A feedback loop inside a session (problem, the Play refusal) or across
      sessions where at least one of them is running (warning: "playing A
      while B plays").
    - A saved device ID that is not an active device (problem, Play is
      refused: unplugged, disabled, or a new ID after a driver update). A
      stopped saved Physical Input may be updated before Play only when Windows'
      inactive inventory or the per-user cache associates the exact old ID with
      a friendly name and exactly one active capture endpoint matches it. A
      legacy ID forgotten by Windows before it was cached, duplicate names and
      no matches remain manual.
    - A virtual cable a session uses that is not at 48 kHz (tip).
  - **Limits:** settings inside other apps are not visible; the result says
    so. Discord's own devices stay on the Apps view (UI-26). The check is a
    read: it never changes a session, Windows or another app.
  - **Status tab:** a Setup check list under Readiness with Check again. It
    runs after the initial connected snapshot and after device, saved-session
    or running-session changes, including with Status closed; Check again
    requests a fresh read. A reserved red dot on Status indicates problem
    findings and has an accessible description. Unsaved
   drafts are not checked, and Play retains its separate authoritative
   validation. Open affected tool selects the reported node, opens Properties,
   scrolls the implicated endpoint selector into view, focuses it and gives it
   a temporary visible highlight. If automatic recovery did not run, the active
   inputs remain available for manual selection; focus/navigation does not
   change the binding, opens the native menu or starts audio. It keeps the last result
   through a failed read, and reserves its first lines (UI-17).

While a connected backend's initial snapshot is pending, show loading status
and withhold the editable graph. Failure offers reconnect rather than editable
demonstration data. Numeric properties honor the backend's advertised step and
reject values between valid steps. Every enum field has an accessible caption.

## Session refresh and audio readiness

Session refreshes must preserve an unchanged graph's draft, selection, layout,
and action messages. Incoming newer revisions replace a clean draft; they leave
a dirty draft intact with explicit conflict guidance. Older snapshots and local
creation responses must not override a newer committed revision. Graph plans
and route inspection target the selected session, and commit success updates the
saved revision without requiring reconnect. Play may temporarily preview the
validated current draft without saving a new revision when the selected session
has a prepared native endpoint. Stop ends the preview and leaves the saved
session unchanged. Unsupported source combinations fail with an explanation;
a simulated runtime must never be presented as successful audio playback.

Canvas rendering must retain measured node dimensions and in-progress positions
across meter refreshes. Capture privacy mute must not hide measured signal flow
from Test Signal or Audio File sources; capture-only paths remain marked muted.
Native preparation guidance distinguishes control connection readiness from
audio readiness and explains the exact endpoint and authorization steps.

## Verification

Device access reserves its controls and message slots while loading. A failed
read stays visible with Check again. After an uncertain permission-change
response, retain and label the last known setting, disable further changes
and require a successful fresh read before retrying. Do not claim permission
was unchanged when a response may have been lost. Ignore late reads and write
acknowledgements from a previous backend, and prevent duplicate pending writes.

Shared Enabled and Bypass controls show visible On/Off text beside their
native checkbox states, with stable space and unchanged accessible names.
The descriptions follow the displayed settings; they are not proof of signal
or processing activity. Guides include an explicitly silent shared-control
walkthrough, identified as a Gain example, and coverage tracks these flags
separately from processor parameters for every backend tool.

The update-check preference has a visible On/Off text slot. The New versions
panel reserves the status, check-action and release-action space so an
asynchronous result does not move the controls; without a known release, the
release action is disabled. It shows the last successful check and a check-now
action, reports a retry or a skipped day honestly, and offers the release
channel as a full-width select beneath its caption. No result must be described
as a successful check. Setup and scan action rows use the shared wrapping
layout with distinct button targets.

Startup autoplay and API auto-start switches show their confirmed On/Off
state in a fixed-width text slot. While the initial read is pending they say
Loading; a missing or failed settings bridge says Unavailable. Saving keeps
the last confirmed value until acknowledged, uses the returned value for
success feedback and retains that value on failure. Reserved message space
prevents asynchronous success or error text from moving adjacent settings.

Keyboard navigation starts with focus-only links to the canvas and the tools
and settings workbench. They move focus without changing layout. Ctrl+S (or
Command+S) uses the header Save action and its readiness, busy and warning
acknowledgement checks; it does not save from text fields or modal dialogs.
Reserve this binding alongside clipboard shortcuts: the app assigns no other
command to Ctrl+S, Ctrl+C or Ctrl+V, and a global keybind that uses one of them
is the user's explicit choice.

While the canvas has focus, Ctrl+A selects its tools and groups. Ctrl+D
duplicates a single selected tool without connections; mixed or multiple
selections are left unchanged. Ctrl+plus/equal and Ctrl+minus zoom the view;
Ctrl+0 fits the route, using the same viewport behavior as the canvas controls.
These commands leave text editing intact, and zoom never changes saved card
positions. View changes are immediate and respect reduced motion.
F2 renames a single selected tool through the themed name dialog; Cancel and
Escape preserve its name. F1 or ? opens the reference for the app's canvas and
editing shortcuts and points to Settings → Keyboard shortcuts for Windows-wide
keybinds. The reference scrolls by keyboard in a short window, traps focus until
closed and restores focus to its origin.
Neither help nor rename opens over another modal dialog or while editing text.

Switching node selection must remove the preceding tool's editor and timing
controls, including while telemetry refreshes. EQ uses its frequency-response
editor, Meter uses its signal-level inspector, and Compressor/Gate use their
respective dynamics views. Identity footers must not share sibling React keys
with live editors; parameter-editor hooks run unconditionally across tool kinds.

Node Properties ends with a muted, selectable full Node ID and an accessible
copy button titled "Copy node ID for API integrations". The Session tab shows
the selected Session ID with the same controls. Copy announces a brief success
or manual-copy fallback. Identity display/copy remains available while offline;
selection changes clear feedback and long IDs wrap within the sidebar.

Meter is an insertable pass-through with matching input/output channels and no
sample or latency change. Legacy input-only nodes remain readable; Properties
offers an explicit output upgrade in the draft. Its detailed inspector shows
large per-channel dBFS RMS bars, current sample peak, held sample peak, headroom,
clipped sample count/duration and observed clipping share. Statistics come from
the backend; meters.reset requires SessionControl and affects only the selected
prepared Meter, not audio, graph revisions or other meters. Values never wrap
as their digit count changes. Explain sample peak versus true peak/LUFS and
per-channel clipped sample time versus continuous-event duration.

Arrange uses saved/draft connections rather than insertion order: sources
on the left, downstream tools/outputs on the right, separate disconnected
component lanes, measured card spacing and branch-order crossing reduction.
Disabled edges remain part of layout so audio toggles do not scatter cards.
Arrange treats a group and its enclosed cards as a single measured unit.
Preserve member offsets and nested frame geometry, and respect locked frames.
Arrange fits the graph in view and never changes graph/audio. Undo arrange
restores the preceding positions for 15 seconds.

UI Options offers a remembered bend style for all connections: classic,
arc, elbow or straight. Keep the live flow, hit target
and action bar on the chosen curve. The + menu scrolls independently of the
canvas, including near the bottom of the view. Wheel and keyboard users must
be able to reach the last tool without zooming the route.

Workbench help uses one collapsed question-mark disclosure style across tabs,
with context-specific guidance. Tools labels it "How to build a route".
The Properties node name becomes its own editor on click or keyboard activation;
show a pencil/underline on hover or focus, use the global field style while
editing, commit a nonempty trimmed name on Enter/blur, and cancel with Escape.
Do not duplicate the name in a separate permanent textbox.

The inspector omits the "No unsaved changes" line. The header Save action is
enabled and visually emphasized for unsaved drafts. Mark affected canvas nodes
(including changed wiring endpoints) with "Save required" for explicit saves.
Retain the existing 400 ms debounced parameter-only autosave during playback;
identify pending autosave/saving distinctly, clear indicators only on an
authoritative save, and retain Save required after a rejected save. Do not
expose parameter values or secrets in these indicators.

The Properties header shows the node state beside its name: Off, Bypass,
Ready (enabled while stopped), Active, Disconnected, or failed plugin state.
Draft changes remain identified separately; Active is not proof of input signal.
Inactive processors do not present stale analysis as live or offer noise
learning. Tool descriptions avoid partial approximate latency claims; Properties
directs users to Timing for playback delay and processing measurements.

The editor presents one Save action in the main header; graph planning and
commit remain backend steps behind that action. Session management contains
switch, create, duplicate, rename, delete, undo, and revert controls without
exposing revision or plan terminology as the primary workflow. The header
shows whether audio is stopped, starting, or running, and Play failures leave
an actionable message visible even while Properties is open. Properties must
not resize the canvas or sidebar. The Physical Output property chooses the
exact render device. When all required exact device selections are present,
Play may prepare them through the authorized backend before starting; it must
not choose a substitute capture device. Devices explains any extra adapter
binding and provides manual recovery controls.

Session refreshes must preserve an unchanged graph's draft, selection, layout,
and action messages. Incoming newer revisions replace a clean draft; they leave
a dirty draft intact with explicit conflict guidance. Older snapshots and local
creation responses must not override a newer committed revision. Graph plans
and route inspection target the selected session, and commit success updates the
saved revision without requiring reconnect. Play may temporarily preview the
validated current draft without saving a new revision when the selected session
has a prepared native endpoint. Stop ends the preview and leaves the saved
session unchanged. Unsupported source combinations fail with an explanation;
a simulated runtime must never be presented as successful audio playback.

Canvas rendering must retain measured node dimensions and in-progress positions
across meter refreshes. Capture privacy mute must not hide measured signal flow
from Test Signal or Audio File sources; capture-only paths remain marked muted.
Native preparation guidance distinguishes control connection readiness from
audio readiness and explains the exact endpoint and authorization steps.

Test keyboard-only completion of UC-01, Narrator discovery of ports/connections, high contrast, reduced motion, 200% scaling, error recovery, and external CLI edits while an inspector is open. Record route-comprehension observations in addition to task duration. UI automation may use fake devices; actual sound, driver lifecycle, and third-party app setup need Windows integration evidence.
