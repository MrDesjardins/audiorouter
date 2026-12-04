# Published MSI 0.0.36 guest qualification

Started 2026-12-03 local time (2026-12-04 UTC). Requirements: DIST-01/02/03/08,
RQ-04, UI-18 and SEC-11. Status: requested standard-user upgrade, route retention,
visible launch and current-version checks passed after owner sign-in. Package
hash and Defender scan/event checks passed, with the exclusions-query limit below.
No 0.0.37 release/update was attempted.

## Environment and isolation

No VM was initially running. Linked clone `AR-MSI-036-Qualification-20261203`
was created from `AR-MSI-035-Qualification` snapshot
`before-update-ab-20261201` (`860dd191-f228-43c1-aad6-493a3070c5e0`). It reached
the previously observed Windows servicing screen, "Customizing features for
you, 100%", and was saved with its disk/memory state rather than discarded.

Preserved the powered-off earlier `AR-PerUser-MSI` state with snapshot
`before-036-independent-20261203` (`17c6df1d-ab4f-4394-8193-e0ce2dda5c22`).
Created linked clone `AR-MSI-036-Earlier-20261203` with the original hardware
UUID/MACs retained and memory set to 6144 MiB. Only that clone is running;
it reached the Windows sign-in screen. The host installation, audio route,
driver VM, default devices and security settings were not changed.

The earlier provisioning records identified existing credential files under
`C:/code/ar-release-vm/`. Both guest accounts authenticated through guest
control. No password was reset, printed or committed. `arqualfresh` explicitly
reported `isAdministrator:false`; `arvmadmin` also received a filtered token
through guest control, so exclusion queries returned "must be an administrator"
rather than an exclusion list. Zero exclusions is therefore not verified.

## Package and Defender results

Host and standard-user guest downloaded the published MSI over HTTPS:
[0.0.36 package](https://github.com/MrDesjardins/audiorouter/releases/download/v0.0.36/AudioRouter_0.0.36_x64.msi).
Both hashes match the published record exactly:
`ae8dbd72a8ce5d0b6c59524e35f0a7b45a8989c9e4746258ac047b59727da0b2`.
The guest used Windows curl after PowerShell's download stalled; only the
owned stalled harness processes were stopped. This is not a browser/MOTW test.

The exact public 0.0.35 MSI was also downloaded for a stopped baseline upgrade:
`91aa8e349584780dd9b51d3fb8060f976565b8b5f40803f55638a0109aa573e4`.
The standard token on Windows 11 build 26300 ran Defender's signature update
and custom file scans. Both updates and both scans returned exit 0; the scan
text explicitly reports no threats. Latest observed engine `1.1.26110.6`,
definitions `1.463.593.0`; AM service, antivirus and real-time protection true.
Commands follow [Microsoft's MpCmdRun reference](https://learn.microsoft.com/en-us/defender-endpoint/command-line-arguments-microsoft-defender-antivirus):
`-SignatureUpdate` and `-Scan -ScanType 3 -File <exact MSI>`.
No protection setting, exclusion, threat allowance or default was changed.

## Failed harness install and next action

There is no logged-on interactive user or Explorer session. The first 0.0.35
baseline install via guest control reached MSI's registry-writing stage and
rolled back with exit 1603, error 1401/system error 87 creating the user's
`Software/Microsoft` key under its SID. The user's registry hive is not loaded
as in a normal signed-in session. A repeat using VBox's `--profile` failed
the same way; the installed VBox help says this option is not implemented.
Retained both logs. This does not qualify an installed product and does not
establish an AudioRouter installer defect. No 0.0.36 install followed; it was
run through the scan-only path after the baseline failure.

Raw artifacts and scripts are local under
`target/msi-036-qualification-20261203/`: host MSI, observed guest screens,
first VM boot log, standard-user preflight, both failed MSI logs and copied
guest Defender/scan reports. `guest-evidence/` contains the exact downloaded
MSIs and logs. No private audio was captured.

Next: owner signs into the running earlier clone as `arqualfresh`, using the
existing standard-user credential file. Computer Use prohibits automating
authentication dialogs. Then repeat baseline installation in the real user
session, save/export a stopped test route, upgrade to the exact 0.0.36 MSI,
verify canonical route retention, installed companions, visible version and
the real GitHub "current" result. Finish Defender event review and record
which token can inspect exclusions. Until then DIST/RQ/UI gates remain open.

Rollback: stop only owned guest test processes and retain/save the clone.
The original guests and host data remain preserved. No new PR is authorized.

## Owner-authorized temporary clone credential

The owner explicitly authorized a short temporary test-account password,
requiring isolation from agents working on the driver VMs. Verified the
target by VM UUID `865e0f81-0a2c-44ca-8f30-dc3ddd4668c4` and exact clone name
before mutation; every credential operation targeted that UUID. Only that
clone's `arqualfresh` account changed its own password through `ChangePassword`
with its valid original credential. No admin reset, shared credential-file
overwrite, group membership, security policy or other VM change was made.
The replacement is eight characters and retained only in the ignored local
qualification directory. Verified authentication with the replacement and
confirmed the account still has a non-administrator token. Removed the two
temporary credential input files from inside the guest. Original credential
files retain their November 21 timestamps. Restore the original credential
in this clone after qualification; manual console sign-in remains next.

## Successful signed-in qualification

The owner signed into the prepared earlier clone as `arqualfresh`. Repeating
the same exact 0.0.35 baseline install in the real signed-in profile returned
exit 0 without elevation; this resolves the earlier logged-out harness failure.
The installed shell opened visibly as 0.0.35. Using its real route picker,
selected "Clean up my mic": five nodes (physical input, Speech Denoise,
Gate, Compressor, physical output), four edges, revision 0. It stayed stopped,
unbound, unarmed and unrecorded. No microphone privacy consent or Play was used.
The baseline correctly offered 0.0.36 as newer. Retained its
[visible route](2026-12-03-msi-036/baseline-035-route.png).

Exported `goal-clean-mic-1` through the installed 0.0.35 CLI, then used the
normal two-step Quit control. The process exited and `system.quit` logged
success. Ran the exact public 0.0.36 MSI with `/qn /norestart` as the same
non-administrator account: exit 0. The [installed-file report](2026-12-03-msi-036/installed-036.json)
records hashes for the shell, CLI and x86/x64 plugin-worker companions. The
installed shell reports 0.0.36 and its SHA-256 is
`a7f49f7eff4a0a40ee45bf632b6411a6386d8c8ecadce07ade0f55d5ea4e6f46`.

The installed 0.0.36 CLI export and the earlier normalized canonical export
have identical SHA-256:
`e00c1677829630625b0bddfa2ef3e6cbaa0d3ce4d6acd1ace2adae8faf9059f1`.
The visible app reopened the same stopped five-node route with its name,
revision and parameters intact. Settings -> New versions reported **"You have
the newest version. AudioRouter 0.0.36 is up to date."** The real Check now
action refreshed the successful check time to 8:03 PM; stable and prerelease
versions remained selected, with the existing background-download preference
on. [Retained current-version screen](2026-12-03-msi-036/installed-036-current.png).
No test feed, signature override, update install or 0.0.37 artifact was used.

The [Defender report](2026-12-03-msi-036/defender-036.json) records enabled
antivirus/real-time protection, engine `1.1.26110.6`, definitions
`1.463.593.0`, and update/scan exit 0. The custom-scan output explicitly says
the exact 0.0.36 MSI has no threats. The [final event/log audit](2026-12-03-msi-036/event-audit.json)
could read Defender's operational log: no 1116/1117 detection/remediation
events since this run began. Both app logs have no error/transport-error
outcomes, and both versions' normal Quit calls succeeded. Checked the 0.0.36
process had exited before cleanup. Exclusions still could not be read under
the filtered tokens, so this is not a verified zero-exclusions claim.

Restored and authenticated with the original clone account password, deleted
the guest credential inputs and host short-password file, and saved only VM
UUID `865e0f81-0a2c-44ca-8f30-dc3ddd4668c4`. Original shared credential-file
timestamps remain November 21. The driver VM and other guests were not
started, stopped or changed. Final raw reports, successful MSI logs, canonical
exports and app logs are in `target/msi-036-qualification-20261203/` under
`final-guest-evidence/` and `final-app-logs/`. Documentation acceptance and
diff whitespace checks pass. No runtime code changed, so no app build or
unit-test rerun was needed for this qualification record.

Limits: not a browser/MOTW or SmartScreen test, zero-exclusion audit, fresh-OS
install, audio/hardware or plugin-load qualification, or proof of all M08
gates. Uninstall/repair and a newer release installation were not rerun here.
The original December 1 snapshot's servicing issue remains recorded separately.
Next: the actual 0.0.36 -> 0.0.37 updater run when 0.0.37 is available, under
separate release authority. Preserve the exact installed guest for that test.
