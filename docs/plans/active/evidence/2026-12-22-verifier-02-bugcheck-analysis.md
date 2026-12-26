# Verifier-02 bugcheck analysis (2026-12-22)

Scope: SEC-08 hardening run `verifier-02` (driver 0.2.9.0 rehearsal bundle
`rc-0.2.9-p12-r10`, AR-DriverTest, VirtualBox 7.2.20 r175154). The guest
bugchecked on 2026-12-21 about 18:03 PST, 44 min after boot, during the
bridge fuzzer under Driver Verifier.

Raw evidence (host, not in Git): `C:\VMs\ar-share\vacation-20261220\verifier-02\`

| File | SHA-256 |
| --- | --- |
| `harvest\122126-20156-01.dmp` (kernel-generated triage dump) | `9803762dd689f300fdfd0f8424bd6bc61f9a711c2ad78a2f2a4d648729d82100` |
| `thunk-ipi-analysis.txt` (cdb: `.bugcheck`, `.trap`, `kv`, disassembly) | `7c74e4852d6800e2c3cb2c6db70e508e85644959be09ed3ac97895f02d764027` |
| `analysis.txt`, `trap-analysis.txt` | listed in `harvest-sha256.txt` |

## What the dump shows

- Bugcheck 0xA `IRQL_NOT_LESS_OR_EQUAL`: address `0x000000b9eb3ff9d0`
  (user mode), IRQL `0xff`, read, IP `nt!KiIpiInterrupt` (its first
  instruction, `sub rsp,8`).
- Faulting thread: process `m03-bridge-fuzz`, one context switch, zero user and
  kernel time. It is a brand-new thread:
  `KiStartUserThread -> PspUserThreadStartup -> PspInitializeThunkContext+0x24f`
  -> `KiIpiInterrupt` -> `KiPageFault` -> bugcheck.
- The interrupted instruction, `PspInitializeThunkContext+0x24f`, is
  `mov al, byte ptr [rcx]` with `rcx = 0x000000b9eb3ff9d0`. This is the kernel
  probing the new thread's user stack, just below its top. The bugcheck address
  equals that `rcx`, and the bugcheck says "read", which matches.
- The page-fault trap frame has `rip = KiIpiInterrupt` and the interrupt flag
  clear (`di`). `KiPageFault` treats a fault with interrupts disabled as being at
  IRQL 0xff, which is why it bugchecks with that IRQL.
- No AudioRouter module is on the stack. The mini dump cannot read the Verifier
  list (`Unable to get verifier list`).

## Interpretation (probable, pending control)

At PASSIVE level, touching a fresh, not-yet-present user stack page is ordinary
demand paging. Real hardware handles a pending IPI and a page fault on the
same `mov` in one of two ways. It raises `#PF` with `rip` at the `mov`, or it
takes the interrupt first and re-runs the `mov` after `iretq`. It cannot report
a fault on `[rcx]` at the first instruction of the interrupt handler,
`sub rsp,8`, which reads no memory. The recorded state looks like a page
fault and an external interrupt injected in the wrong order. VBox.log confirms
this run used the NEM fallback over Hyper-V WHP ("VT-x is not available"),
the configuration already behind the NEM timer-freeze and stall lessons.

So this points at the virtualization layer, not at AudioRouter's driver.
Driver memory corruption would not produce a fault address exactly equal to the
legitimate address the interrupted instruction was probing. The fuzzer's
heartbeat/CLOSE race (`bridge_fuzz.cpp` case 5) creates and joins a new
`std::thread` per iteration. That churn makes many such first-touch stack
faults while IPIs are flying, which explains why the fuzzer is the process
that hits it.

This is an attribution argument, not proof. No driver change is justified by
this evidence, and removing the fuzzer's thread churn would only hide the
trigger.

## Control experiment

`tools/vm/thread-churn/thread_churn.cpp` (built by `build.ps1`, static CRT)
only creates and joins threads, the same way fuzzer case 5 does. It never
opens any device. `tools/vm/thread-churn-control.ps1` restores `04-signed-in`,
records driver/Verifier/dump settings, and enables kernel memory dumps
(`CrashDumpEnabled=2`, `AlwaysKeepMemoryDump=1`). It restarts the guest, runs
4 churn workers, and watches for a guest-initiated reset. It then harvests
dumps, bugcheck events, the churn log and VBox.log.

- Host check of the tool: 912,193 threads created and joined in 20 s, exit 0.
- Same signature in the control: the driver is excluded. Verifier-02 is then
  reclassified as invalid under NEM, and SEC-08 still needs a run on native
  VT-x or bare metal.
- No crash in the control: run the original fuzzer arm with kernel dumps, then
  read the driver's heartbeat and CLOSE paths.

### Exposure and why one clean control is weak

The observed base rate is one crash in about three fuzz-hours, from a single
crash (n=1): verifier-01 ran two clean hours, verifier-02 crashed in its first.
At that rate a clean 4-hour arm is expected about a quarter of the time even
with no difference in cause. The fuzzer's verifier-01
round made 59.2 million IOCTL calls per hour, with 107,183 accepted OPENs.
Each accepted OPEN maps and pins a section in system space, and each CLOSE or
replacement unpins and unmaps it. Unmapping system-space views can send
TLB-flush IPIs to the other processors (Windows may batch or defer them), so
the fuzzer is a likely source of frequent IPIs. Its case-5
thread creation is estimated at hundreds per second (about one iteration in
ten). The churn-only control makes about 2,800 threads per second in the
guest. Its IPI rate is lower: only thread teardown flushes, and only on the
processors running the process. So a clean churn-only run cannot exclude a
mechanism that needs both first-touch faults and frequent IPIs.

### IPI arm

`thread-churn.exe --ipi-workers N` adds workers that map a touched 64 KiB
pagefile-backed view, unmap it (a TLB shootdown on the processors running the
process) and call `FlushProcessWriteBuffers` (an IPI to every processor
running the process). It still opens no device. Host check of build
`FF36C2D9...9A89A1`: 167,261 threads and 529,156 IPI rounds in 10 s with 2+2
workers, exit 0. `thread-churn-control.ps1 -IpiWorkers` passes it through.
churn-control-01 used the earlier churn-only build `E5D555F3...815E64`
(copy kept as `churn-control-01-tool.exe`).

### Fuzzer arm with a kernel dump

`vacation-phase.ps1 -KernelDump` (passed to `d3v.ps1 -KernelDump`) sets
`CrashDumpEnabled=2`, `AlwaysKeepMemoryDump=1` and clears old dumps in the
launch job, before the run's first restart (Driver Verifier on). It keeps the 5-minute restart-hang rule: in verifier-02's
`host.log` the bugcheck reset (about 18:03) came from the guest itself after
the dump was written. The restart-hang resets at 17:18 and 18:10 followed
planned restarts. The 30-minute silence rule is the only one that could
interrupt a slow dump write. It then copies
`MEMORY.DMP`, minidumps and bugcheck events to `results-*\guest-dumps`
before powering off. `d3v.tests.ps1` covers the setup text and its position.
Risk: the guest page file is 1,920 MB. Kernel memory in use during the
control was about 0.6 GB (nonpaged 155 MiB, paged resident 214 MiB), so a
kernel dump should fit, but Verifier adds to it. No dedicated dump file is
configured; if a crash leaves no `MEMORY.DMP`, add one before the next arm.

### Decision rules (set before results)

- **Same impossible pattern in any arm.** The fault address equals the probed
  address, and the trap `rip` is the first instruction of an interrupt
  handler with IF=0. This is a virtualization artifact whether or not the
  driver is loaded. Reclassify verifier-02 as invalid under NEM. SEC-08 then
  needs a Verifier run on native VT-x or bare metal. No driver change.
- **A different signature** (for example 0xC4 from Verifier, an AudioRouter
  frame on the stack, a pool or lease fault). Treat it as a driver defect:
  read the kernel dump, fix the owning code, add a regression, build new
  bytes (qualification restarts), and rerun the fuzzer arm.
- **No crash in any arm.** Inconclusive. Say so; do not claim either cause.
- The faulting thread never ran driver code. The driver could only have
  supplied IPI load, so a driver patch is not justified by the existing dump.

Order: churn only (01), churn plus IPI (02, queued to start when 01 ends by
`C:\VMs\ar-share\vacation-20261220\chain-arm2b.ps1` as a child
`powershell -File` process that the duplicate guards can see), then the fuzzer under
Verifier with `-KernelDump`, phase after phase (verifier-03, -04, and so on)
until one crashes or the window closes.

Results: see "Control results" below (appended as runs finish).

## Control results

- `churn-control-01`: runner started 2026-12-22 10:55 PST, churn at 11:00,
  240 min, 4 workers. Setup in the guest: no AudioRouter driver package or
  service, Driver Verifier off. The snapshot's dump setting was
  `CrashDumpEnabled=3` (small dump), which is why the original crash left
  only a triage dump. It is now 2 (kernel). The page file is 1,920 MB. Pending.
- churn-control-01 at 3 h 05 min (14:01 PST): 33,006,323 threads, no reset,
  no bugcheck. It ends about 15:00. Two attempts to force a crash and test the
  dump pipeline did not reach the guest. Both are recorded in
  `churn-control-01\DELIBERATE-CRASH.txt`. The run continues unaltered; the
  14:16 heartbeat shows 35,799,254 threads with no reset or kick, so the clean
  result spans the 14:07 attempt:
  - `VBoxManage debugvm injectnmi` returned `VERR_NOT_SUP_BY_NEM`.
  - `Stop-Process wininit` in the elevated job did not crash it.
- churn-control-01 final (15:01 PST): the churn ran its full 14,403 s and
  exited normally with 43,992,297 threads (about 3,050/s). The runner
  reported `churn-exited` after 241 min with 0 kicks and no guest-initiated
  reset. `guest\bugcheck-events.txt` is empty (no 1001/41/6008 events), and
  there were no dumps. **Result: no reproduction.** That is weak evidence at
  the fuzzer's base rate (one crash per about three fuzz-hours) and does not
  clear the driver. The chain started churn-control-02 (runner PID 52868) at
  15:01.

- churn-control-02 (4 churn + 4 IPI workers, Verifier off, driver absent):
  churn started 15:06:43 PST. At the deliberate trigger (200 min) it had
  5,287,399 threads and 98,640,024 IPI rounds. There were two NEM
  pause/resume kicks (15:33 and 16:20) and no reset or bugcheck before the
  trigger. **Result: no reproduction**, which is weak for the reasons above.
  The Verifier-off confound applies to both churn arms.
- Dump pipeline check (gate before verifier-03): **PASS.**
  - At 18:27:11 PST the host sent right-Ctrl + Scroll Lock twice
    (`DELIBERATE-CRASH.txt`).
  - The guest bugchecked with 0xE2 and reset itself. The runner logged the
    reset at 18:28:08, and the harvest copied `MEMORY.DMP` (1,102,351,499
    bytes) plus a minidump.
  - Guest-clock times in the events (18:13) and the file time read about
    14 min behind the host, because of NEM catch-up lag. cdb's session time
    reads 18:24.
  - cdb opens it as a "Kernel Bitmap Dump". `!running -ti` shows all four
    processors' stacks: CPU 1 in `i8042prt!I8xProcessCrashDump`, the others
    in churn page faults sending TLB IPIs. `!verifier` prints flags and
    statistics (all zero, Verifier off).
  - Output: `churn-control-02\dump-pipeline-check.txt` (SHA-256
    `b0eca0e3938b1c167f364c0d548713df5942ec91d7136fc7aad93ea8eff6f56d`).
    Dump hashes are in that directory's `sha256.txt`.
- verifier-03 launched 18:30:48 PST (PID 13996, deadline 23:30) on bundle r10
  (manifest 79/79), with `-FuzzSeconds 3600 -FuzzCables 16 -KernelDump`.

- verifier-03 round 1 (2026-12-22, about 18:45–19:45 PST, guest time): PASS.
  - Verifier was active, the fuzz ran 3600 s on 16 cables, every cable was leased, and there was no crash or unexpected result.
  - The 19:55 shutdown was the planned inter-round restart: event 1074 from `wmiprvse`, 109 Reboot, clean 13, and no 1001/41/6008.
  - That restart then hung in VirtualBox until the watcher's 5-minute reset at 20:00:44.
  - Round 2 is running with the kernel and dedicated dump still armed.

### Exposure tally (original bytes F451276250D9, Verifier on, 16-cable fuzz)

Nominal fuzz hours. NEM stalls and kicks make these shorter than wall-clock hours.

| Phase | Fuzz time | Result |
| --- | --- | --- |
| verifier-01 | 2 × 60 min | clean |
| verifier-02 | about 45 min of round 1 | bugcheck 0xA (above) |
| verifier-03 | 2 × 60 min | clean |
| verifier-04 | 2 × 60 min | clean (kernel dump armed; harvest in `verifier-04\harvest`) |

| verifier-05 | about 55–60 min of round 1, not finished | interrupted by a Windows Update restart (1074 from `MoUsoCoreWorker`, KB5143579); no crash, no dump |

Total so far: about 7.7 h, 1 crash (all on 4 vCPUs).

**1-vCPU Verifier arms, tallied separately.** Do not add these to the 4-vCPU
exposure or to the wedge-rate test. One vCPU removes the cross-CPU IPI and
page-table races, so these arms have less real concurrency than the original.

| Phase | Fuzz time | Result |
| --- | --- | --- |
| verifier-06 (2026-12-24, `-Cpus 1`, link off, `-KernelDump`) | 2 × 60 min | clean: 0 kicks, 0 watcher recoveries, stall gaps 6.5 s / 5.6 s, 16/16 leased, only planned 1074 restarts, no 41/6008/1001 |
| verifier-07 (2026-12-24, same command) | running | launched 08:03:59 |

verifier-06 means the workload that crashed verifier-02 (fuzzer case 5 thread
churn under Verifier) ran two hours clean on one vCPU. That fits a
multi-vCPU NEM delivery fault, but it does not clear the driver of
multiprocessor races. The fix status is unchanged: no evidenced driver defect,
no driver bytes. Raw copies and hashes: `verifier-06\harvest`,
`verifier-06\harvest-sha256.txt` (`host.log` FE76BB6F0170…, `VBox.log`
2287501F77CF…, `round2-state-final.json` 9A0F5BD6E8EA…, archive
`stage-a-round2-20261224-064854.zip` 6772EF41A9C8…).

verifier-05 (2026-12-23): Windows Update restarted the guest during round 1. This was a planned restart: event 1074 and an ACPI reset, with no 1001 or 41 in the run. The 41/6008 pair logged at 05:03 is d3v's teardown poweroff. From here on, both runners unplug the VM's virtual cable after every restore, so no update can download and reboot the guest. Later arms therefore differ from verifier-01 to -05 in one way: no network and no update servicing. Evidence: `verifier-05\harvest`, `verifier-05\post-boot`.

verifier-03 final (runner done 21:15:46 PST):
- Both rounds and stall watches passed (longest gaps 7.4 s and 6.7 s). Every cable was leased, with no unexpected result.
- Teardown was clean: back to 2 cables, Verifier off, driver removed, quieting reverted.
- No dump was written. `guest-dumps` holds only an empty `bugcheck-events.txt`, so there was no 1001/41/6008 event.
- What shortened the hours: the restart-hang reset at 20:00:44, NEM kicks 6 (20:06) and 7 (20:48) in round 2, and catch-up give-ups that reached a total lag of about 1,344 s.
- Raw copies and hashes (13 files) are in `verifier-03\harvest` and `harvest-sha256.txt`.
Driver-free controls (Verifier off): churn-control-01 240 min and churn-control-02 200 min, no crash.

### VirtualBox source: a path that produces the exact recorded state (2026-12-22 23:15)

I read the NEM backend at tag **v7.2.20** (commit `f2792cf4`, the version this VM runs) from the official mirror, github.com/VirtualBox/virtualbox. The copy and line excerpts are in `verifier-02\vbox-source-7.2.20\` (`excerpts.txt`, `sha256.txt`; `NEMR3Native-win-x86.cpp` SHA-256 `bd73e1fd...c89e8bf`). The facts read from that source:

1. **VirtualBox's own APIC handles every interrupt here.** The Hyper-V APIC backend is compiled out: `&& 0) /** @todo Fix issues in Hyper-V APIC backend before activating. */` (about line 1893). This matches the log's "APIC emulation mode: VirtualBox". No VM setting changes it.
2. **Interrupts are delivered in software.** `nemHCWinHandleInterruptFF` delivers an APIC interrupt, such as an IPI, with `IEMInjectTrap(pVCpu, bInterrupt, TRPM_HARDWARE_INT, ...)`. That call pushes the interrupt frame into guest memory and points RIP at the handler. Its only checks are `!CPUMIsInInterruptShadow` and `rflags.IF`. It does not check for an exception that Hyper-V still holds pending.
3. **The import before injection leaves the pending event with Hyper-V.** It imports `NEM_WIN_CPUMCTX_EXTRN_MASK_FOR_IEM_XCPT`, which is the IEM masks plus the inhibit bits. `IEM_CPUMCTX_EXTRN_XCPT_MASK` is the must-mask plus CR2, segment registers and tables, and does not include `CPUMCTX_EXTRN_NEM_WIN_EVENT_INJECT`. Even when the import does read `WHvRegisterPendingInterruption`, it only logs it (`/// @todo WHvRegisterPendingInterruption`).
4. **The export clears the pending event only when VirtualBox owns it.** It writes `WHvRegisterPendingInterruption = 0` only `if (fWhat & CPUMCTX_EXTRN_NEM_WIN_EVENT_INJECT)` ("event injection (clear it)"). The memory and I/O exit handlers clear it on purpose ("Whatever we do, we must clear pending event injection upon resume").
5. **The canceled exit does not clear it.** `WHvRunVpExitReasonCanceled` only copies the exit header and returns `VINF_SUCCESS`. The run loop then continues in place, and its next iteration calls `nemHCWinHandleInterruptFF`. VirtualBox cancels a running vCPU so it can deliver an IPI to it.

**Resulting sequence.** A vCPU leaves Hyper-V through a canceled exit while a #PF is pending. That #PF was raised by `mov al,[rcx]` with CR2 = `rcx` and IF=1.
- VirtualBox delivers the IPI in software: it pushes the frame with RIP = the `mov` and RSP from `fe40` down to `fe18`, then sets RIP = `KiIpiInterrupt` and IF=0.
- It then resumes the vCPU without clearing the pending #PF.
- Hyper-V delivers that #PF at `KiIpiInterrupt`'s first instruction, with IF=0, the old CR2, and the saved RSP equal to the IPI frame (`fe18`).

This is consistent with every recorded detail of verifier-02's dump, including the 0xff IRQL and the saved-RSP match. Real hardware cannot produce that state.

**Event-ownership trace (23:20, all in 7.2.20).** Several steps could clear a stale #PF. A cleared #PF would be harmless, because the `mov` re-executes. I checked each one:
- **Export.** It computes `fWhat = ~fExtrn & (ALL | NEM_WIN_MASK)` (line 2465). The clear therefore runs only once VirtualBox owns `EVENT_INJECT`.
- **Canceled exit.** `nemR3WinCopyStateFromX64Header` clears only RIP, RFLAGS, CS, INHIBIT_INT and APIC_TPR from `fExtrn`, so `EVENT_INJECT` stays with Hyper-V. Only the memory and I/O handlers clear it.
- **Import tail.** It collapses `fExtrn` to 0 only if no `CPUMCTX_EXTRN_ALL` bit remains external (lines 3493–3495). The XCPT import covers GPRs, RIP, RFLAGS, segments, CR0/2/3/4, TPR, EFER, DR7 and the tables. FPU/XSAVE state and most MSRs stay external, so it does not collapse. They start external because every successful export, before each run, ends with `fExtrn |= CPUMCTX_EXTRN_ALL | CPUMCTX_EXTRN_NEM_WIN_MASK | CPUMCTX_EXTRN_KEEPER_NEM` (line 2835).
- **Run loop.** It breaks only for `VMCPU_FF_HP_R0_PRE_HM_MASK`, which is the TO_R3, TIMER, PDM_CRITSECT, IEM, IOM, PGM_SYNC, REQUEST and VMX bits. `INTERRUPT_APIC` and `UPDATE_APIC` are not among them. For an IPI with no other FF set, the loop continues to `nemHCWinHandleInterruptFF`. A break, for example when TIMER is also set, takes the return-path import with `EVENT_INJECT`, which is benign.
- **What sends the canceled exit.** `nemR3NativeNotifyFF` calls `WHvCancelRunVirtualProcessor` when an FF is posted to a vCPU.

One part is still inferred: that posting an APIC interrupt FF from another vCPU's IPI reaches `nemR3NativeNotifyFF`. That is VirtualBox's general FF-notify path, which I did not read.

**What is still inference.** The source does not show that Hyper-V reports a #PF as pending (`ExecutionState.InterruptionPending`) at a canceled exit. That happens when the cancel lands while an event is being delivered, and it is Hyper-V-internal behavior I could not verify. The trigger also needs an IPI aimed at a vCPU that is taking a first-touch fault. Fuzzer case 5's fresh threads plus the OPEN/CLOSE unmapping IPIs make that coincidence frequent. With Verifier on, IRQL checking adds flushes.

**Consequence for AudioRouter.** Every link in this chain is either in VirtualBox's NEM code or inside Hyper-V. The Hyper-V link is the #PF still pending at a canceled exit. No link needs driver code. The faulting thread never ran driver code. This is a specific mechanism, not only an impossibility argument. It is still not a reproduction. Under the pre-set rules, verifier-02 can be classified as invalid under NEM only once a driver-free arm shows the same signature. Until then, write it as "probable VirtualBox NEM artifact, mechanism located in source".

**No AudioRouter driver change is justified.** A change would only lower the trigger rate (fewer IPIs or less thread churn) and would hide the hypervisor fault. It would also reset qualification for nothing.

The real fix belongs to VirtualBox: treat a pending `WHvRegisterPendingInterruption` before IEM delivers an interrupt, or clear or re-queue it. That would be an upstream report, which is outward-facing and needs the owner's approval. Under this campaign's limits (no host driver installs or security changes), only these remain:
- SEC-08 on native VT-x or bare metal;
- more VM rehearsal runs, counted with this caveat.

### Verifier-on churn arm (prepared 2026-12-22 23:10, not yet run)

Both churn controls ran with Verifier off and the driver absent. `/standard` includes IRQL checking, which pages out pageable memory as the verified driver raises IRQL. That adds system-wide flushes the controls never had.

`thread-churn-control.ps1 -Verifier [-Bundle rc-0.2.9-p12-r10]` closes this gap:
- Before the existing dump-setting restart, it installs the bundle's own driver package with `audiorouter-driver-helper.exe` and runs `verifier.exe /standard /driver audioroutervirtual.sys`. That is the fuzzer arm's scope.
- After the restart, it enables 16 cables. It records the helper status, the loaded image hash, `verifier /querysettings` and, as evidence only, `verifier /query`.
- It refuses to start the churn unless the driver is Running, 16 cables are reported, and `verifier /querysettings` names `audioroutervirtual.sys`. That is the same test as run-stage-a's "Driver Verifier active", proven in three phases; the `/query` format was not checked.
- After a restart it uses d3v's restart-hang rule: an identical `Get-PendingRestart`, then a reset 5 min after Windows shut down with no VM reset, at most twice. Every Verifier restart under NEM so far needed it.
- The device is never opened.

`d3v.tests.ps1` passes all 62 checks. Transcript: `C:\VMs\ar-share\vacation-20261220\d3v-tests-20261222-2320.txt`. The new checks cover:
- Verifier scope, the package and the cable count;
- PowerShell validity, and Verifier set before the restart that activates it;
- the restart-hang port: identical detection, reset cap, and the bugcheck reset count taken after launch;
- the acceptance and refusal cases of the live check.

This harness change touches no driver bytes.

Run it if verifier-04 and verifier-05 are clean:
`thread-churn-control.ps1 -Name churn-control-03 -Minutes 240 -Workers 4 -IpiWorkers 4 -Verifier`

Web search, extended (23:08 PST): VirtualBox forum threads report 0xA in Windows guests on the NEM fallback, and some users said fewer vCPUs or Hyper-V off helped. Threads include forums.virtualbox.org t=106181, 105701, 106278. These are anecdotes with no mechanism and no dump analysis. They are context, not corroboration.

## churn-control-03 guest wedge (2026-12-23)

Arm: `thread-churn-control.ps1 -Name churn-control-03 -Minutes 240 -Workers 4 -IpiWorkers 4 -Verifier`. Conditions:
- r10's driver installed and Running (DriverStore image F451276250D9);
- Verifier `/standard` on audioroutervirtual.sys, and 16 cables;
- the bridge device never opened, and the network off.

The churn started 05:17. The last `alive` line was at 05:49 (elapsed 1,916 s). From about 05:58 the guest was silent, and 10 pause/resume kicks (06:01–06:29) did not recover it. The runner stopped at 06:29 with outcome `silent`. There was no guest-initiated reset, so Windows never bugchecked.

Capture: `info cpumguest` and `stack` at 06:29:19 (`churn-control-03\cpumguest.txt`, `stack.txt`, hashes in `sha256.txt`).
- `dumpvmcore` wrote `silent.vmcore`: VBox.log line 3431 reads "DBGFCoreWrite: Successfully wrote guest core dump".
- Host Defender then removed it as Trojan:Linux/Getshell.D!MTB at 06:29:36 and 06:29:41 (events 1116/1117). This is a false positive on raw guest memory in an ELF core.
- Restoring it or adding an exclusion would be a host security change, so it is left to the owner.

**Symbolization.** There was no guest memory, so the RIPs were mapped with churn-control-02's kernel dump. That dump has the same `ntkrnlmp.exe` build: 10.0.26100.9457, the same PDB GUID C29EBFB0…, and the same snapshot.
- CPU3's RIP fits `nt!KiPageFault` exactly at nt base `fffff801'81380000`.
- That base is only 512 KiB aligned. Scans that assumed 2 MiB alignment found no coherent fit.
- At that base every other RIP lands on a real instruction boundary in a matching function, checked by disassembly. That rules out a coincidental fit.

| vCPU | RIP (both captures unless noted) | Function, instruction | Flags |
| --- | --- | --- | --- |
| 0 | `nt!KiIpiWaitForRequestBarrier+0x2c` | the `mov eax,[rdi+2D80h]` after `pause` in the IPI-barrier spin. `rcx = rdi =` this CPU's PRCB. `r10 = nt!HalpApicRequestInterrupt` | IF=1 |
| 1 | `nt!MiFastLockLeafPageTable+0xb7d` | after `pause` in the page-table lock spin | IF=1 |
| 2 | `KiIpiWaitForRequestBarrier+0x2c` (cpumguest); `HalpApicX2WriteRegister+0x13` (stack) | the same barrier spin, then the `ret` after an x2APIC register `wrmsr`. That register is likely the ICR, which would make it an IPI send (`r9 = 0xE1`, the IPI vector) | IF=1 |
| 3 | `nt!KiPageFault+0` (`push rbp`) | the first instruction of the #PF handler, with an identical RSP in both captures | **IF=0**, SS=0 |

`!idt` on churn-control-02 shows that vector 0xE1 is `nt!KiIpiInterrupt`. All four CPUs share CR3 `196043000` (the churn process). CR2 on every CPU is a user address.

**Reading (inference from register state).**
- Two processors are waiting for an IPI request barrier, so a TLB flush or a generic IPI did not complete. The third is waiting for a page-table lock.
- The fourth has just had a #PF from user mode delivered (SS=0, IF=0, RSP on its kernel stack) and has not executed the handler's first instruction across 30 minutes and 10 pause/resume cycles. With IF=0 it cannot take the IPI, so the barrier never releases. That accounts for the whole-guest wedge.
- On real hardware a processor at `push rbp` executes it. A vCPU frozen at an exception handler's entry points at the virtualization layer.
- This is the same family as verifier-02: there, an exception was delivered at an interrupt handler's entry with IF=0; here, an interrupt cannot be delivered at an exception handler's entry.
- No CPU was in AudioRouter code, and the device was never opened.
- At churn launch (05:17), Verifier counted 0 Raise IRQLs and 0 Acquire Spin Locks for the driver. Every stream callback takes its position spin lock, so no stream had run by then. There were 313 Trims.
- The hung period itself has no counter sample. churn-control-04 samples them every 20 min.
- Post-boot harvest (no restore): `C:\ar\churn.log` ends at 05:58:14 guest time (1,005,998 threads, 12.96M IPI rounds). The hung boot has no 1001. Its 41/6008 come from the host poweroff. Files and hashes are in `churn-control-03\post-boot`.

**Classification.** A hang with no Windows dump is covered by neither pre-set rule. This is not a reproduction of verifier-02's bugcheck. It is independent evidence of a NEM exception or interrupt delivery fault under the churn+IPI workload, with no AudioRouter frame on any processor. It does not by itself clear the driver.

## churn-control-05 guest wedge (2026-12-23)

Configuration: the same as churn-control-03 (r10 driver loaded, Verifier `/standard`, 16 cables, the device never opened, link off, 4 vCPUs, 4 churn + 4 IPI workers). Two differences: `-SilenceMinutes 20`, and an elevated `verifier /query` job every 20 min.

Timeline (host clock):
- Launched 09:03.
- Last `alive` line at 12:28:30: guest elapsed 12,052 s, 5,583,933 threads, 73,069,874 IPI rounds. That is about 7.3× churn-control-03's thread count at its wedge.
- One recovered NEM kick at 09:55. The guest went silent at about 12:38, after the 12:33 `vq200` sample.
- Kicks 2–8 (12:41–12:59) all failed.
- At 12:59:44, `Invoke-WedgeDump` took 3 cpumguest snapshots and a stack, then sent right-Ctrl + Scroll Lock twice (`DELIBERATE-CRASH.txt`).
- No guest reset in 15 min: the keyboard interrupt did not land, so there is no Windows dump.
- Outcome `silent` at 13:14:44, after 247 min, and the VM powered off. Post-boot harvest below.

The driver's Verifier counters stayed unchanged from launch through `vq200` (12:33, minutes before the wedge): 0 Raise IRQLs, 0 Acquire Spin Locks, 0 Synchronize Executions, 233 Trims, 7,252 pool allocations attempted, 146 current. No stream touched the driver in that time.

**Symbolization.** The nt base is `fffff801'962f0000`, found from CPU2's RIP as `KiPageFault+0`. It is only 64 KiB aligned (corrected 2026-12-24: `0x962f0000` is not a multiple of 512 KiB; churn-control-03's `0x81380000` happens to be), and every other RIP then lands on an instruction in churn-control-02's same-build `MEMORY.DMP` (`ln`/`u`):

| vCPU | RIP offset | Function | Flags | Across the 3 snapshots |
| --- | --- | --- | --- | --- |
| 0 | nt+0x28dbd8 | `MiFastLockLeafPageTable+0xb78` (page-table lock spin) | IF=1 | same RIP/RSP |
| 1 | nt+0x22f4bc | `KiIpiWaitForRequestBarrier+0x2c` (IPI barrier spin) | IF=1 | same |
| 2 | nt+0x6bd540 | `KiPageFault+0` (`push rbp` not executed) | **IF=0** | same RIP, RSP moved `…ee020` → `…f0a50` |
| 3 | nt+0x3bc390/39c | `KiIpiStallOnPacketTargetsPrcb+0x20..0x2c` (`pause` loop waiting on `[rdi+2D80h]`) | IF=1 | moving inside the loop |

**Reading.** This is the same deadlock shape as churn-control-03, with the roles on different vCPUs.
- One vCPU sits at the first instruction of the page-fault handler with interrupts disabled and never executes it, across 7 pause/resume cycles.
- Two vCPUs wait for IPI completion that the stuck vCPU cannot give, and the fourth waits on a page-table lock.
- CPU2's RSP changing between snapshots while RIP stays at `KiPageFault+0` suggests the #PF frame is being re-delivered rather than executed. That is an inference from register state only; there is no memory.
- No vCPU is in AudioRouter code, and the device was never opened.

**Classification under the pre-registered -05 rules:** a wedge. Run the driver-free `churn-control-06` (`-VerifyInbox null.sys`, AudioRouter driver not installed) first, before verifier-06. This is the second churn+IPI wedge with a NEM exception-delivery signature, and still not a reproduction of verifier-02's bugcheck. It does not clear the driver on its own, but the driver was idle at the time on Verifier's own counters.

Raw evidence (`C:\VMs\ar-share\vacation-20261220\churn-control-05\`, SHA-256 from `sha256.txt`):

| File | SHA-256 |
| --- | --- |
| `host.log` | `3B6B51160FEC5FB653CA890BC6464FE39F186A95B73195EE4BA5ED9D663B3602` |
| `VBox.log` | `5DEE2BBC77722FC9E03664BCFB587B4CE5FBD789C0C28C38F78C0C0F45204929` |
| `DELIBERATE-CRASH.txt` | `ED683FEF159FF8ACADB3B3F24B086C2629FFF6BAFFB38F33120524A57268FAFA` |
| `wedge-silent-cpumguest-1.txt` | `722AE16B6E8AAC0545FD565A86A0B9031CAD52996C7B3F56FD800698393A9796` |
| `wedge-silent-cpumguest-2.txt` | `202DD0957CD6E4BA67F398D099855966295C686CD0222826B41DBFBE1CEA530C` |
| `wedge-silent-cpumguest-3.txt` | `1A24D58E06762C800FE078E86495E5CF1B10CB36593AC99BE03F76A3B1462527` |
| `wedge-silent-stack.txt` | `EAC08A777D7FF384EFD966AFC90C20DB6484A78026D64560D540358152158DE5` |

**Post-boot harvest (14:03–14:05, no restore, link off).**
- `C:\ar\churn.log` ends at 12:37:20 guest time: 12,566 s, 5,840,061 threads, 76.2M IPI rounds.
- In the last minute, each 10 s logging interval took 7 s, then 13 and 15 s of guest time. The guest slowed gradually; it did not stop at once.
- There is no `MEMORY.DMP`, no minidump and no 1001. The 41/6008 come from the host poweroff.

Files are in `churn-control-05\post-boot`:

| File | SHA-256 |
| --- | --- |
| `boot.log` | `21BB962021D06EC1DBCBA40CFE3D225AF23848F7DF601C46D120900FE8A80F9C` |
| `System.evtx` | `361949633FDD07C85869598B0BD8B5522248DE3155443873D9D158BD1523F169` |
| `VBox-postboot.log` | `3B9EA4E11FC2FD93CE01C2A9A671C6081A9232237D9B323B41EFEDA5B6AA603A` |

`attempt1-false-ready\` holds an aborted first boot. My readiness check matched "not ready" in a guestcontrol error and powered the VM off before Windows loaded.

**Idle-driver audit (source).** The driver has one periodic source: the per-stream high-resolution timer `ExSetTimer(…, 1 ms)` in `CMiniportWaveRTStream::SetState` (`Source/Main/minwavertstream.cpp:1467`). It is armed only in RUN, or in PAUSE with queued render blocks, while holding `m_PositionSpinLock`. The driver has no other `KeSetTimer`, DPC, work item or system thread. Verifier counted 0 spin-lock acquisitions for the driver through -03 and -05, so no stream changed state. The loaded, unopened driver was therefore inert in both wedges.

## churn-control-06: driver-free arm (2026-12-23, finished clean)

Configuration: no AudioRouter package; Verifier `/standard` on the inbox `null.sys`; otherwise as -05 (4 vCPUs, 4 churn + 4 IPI workers, link off, kernel dump 2, `-SilenceMinutes 20`, 240 min).
- Launched 14:08:59, runner PID 52004.
- The launch job passed every guard: no AudioRouter service, null.sys Running and verified (load 1 / unload 0), 4 logical processors, churn PID 4948.
- Trims were 0, against -05's 233. -05's count stayed flat during its churn, so neither arm had trim load while churning.

The rules were written before launch:
- **Same wedge or bugcheck pattern:** the driver is excluded, and verifier-02 is reclassified as invalid under NEM.
- **Clean 240 min:** inconclusive, because luck explains it about 15% of the time at 0.48 wedges per hour. Repeat it as churn-control-07, then reopen the driver question only if both arms are clean.
- **Harness failure:** no result.

**Result (18:14 PST): clean 240 min, inconclusive under the rule above.**
- The churn ran its full 14,407 s and exited normally: 6,405,666 threads and 95,273,899 IPI rounds. That is more than -05's 5,840,061 threads and 76.2M IPI rounds at its wedge.
- Two NEM #1003 kicks (14:59, 15:48), both recovered at once. Runner outcome `churn-exited` after 241 min.
- No dump files. `bugcheck-events.txt` is empty ("bugcheck events in the last day: 0").
- Driver-free clean exposure so far: about 4.0 h, against 2 wedges in about 4.2 h with the AudioRouter package installed (idle, unopened). At 0.48/h a clean 4 h has about a 15% chance of being luck, so this alone does not show that the installed package changes the rate. Per the rule: run churn-control-07 identically.

| File (`churn-control-06\`) | SHA-256 |
| --- | --- |
| `host.log` | `D01B5239D28CDCA81E1CE3CBFF6A5F6FA6C9DC6105618BB2D641416864804515` |
| `VBox.log` | `8191C28AF93C0427E9A9860209F7BE16BDB1F67C9ECE51C61446CE0103EECE75` |
| `guest\churn.log` | `65203157EED9B78FAF701023990C40FEA63FC304D6951F69417B95C825C79684` |
| `guest\restart-events.txt` | `BBEA3FC3D6F54D426E78AA1E6EC7A76F8ED4A85E6DD1D973442D7372BC0E5E68` |
| `guest\bugcheck-events.txt` (empty) | `E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855` |

## churn-control-07: second driver-free arm (2026-12-23, finished clean)

The configuration was identical to -06 (launched 18:14:45, runner PID 53512).
- The churn ran its full 14,400 s and exited normally: 6,492,764 threads and 93,109,108 IPI rounds. Runner outcome `churn-exited` after 241 min.
- There was one planned dump-setting restart, which needed the restart-hang reset at 18:23 (VBox.log shows 1 reset), and one recovered NEM kick at 19:01.
- No wedge line, no dump, and `bugcheck-events.txt` is empty. null.sys Verifier counters stayed flat through `vq220` (2 allocations attempted, 0 current, 0 Trims).

**Throughput was the same in every arm.** The loaded arms did not churn harder.

| Arm | Driver | Threads/s | IPI rounds/s |
| --- | --- | --- | --- |
| -03 | loaded, Verifier on it | about 410 (1,005,998 in about 2,455 s) | about 5,280 |
| -05 | loaded, Verifier on it | 465 | 6,064 |
| -06 | absent, Verifier on null.sys | 445 | 6,613 |
| -07 | absent, Verifier on null.sys | 451 | 6,466 |

**Rate comparison, corrected (23:15).** The earlier "about 2% luck" treated 0.48 wedges per hour as a known rate, but that rate rests on only 2 events. The right test compares two Poisson rates given the total number of events.
- Under equal rates, both events land in the loaded arms with probability (loaded exposure ÷ total)².
- Comparable arms only (Verifier on, IPI workers, link off): 4.2 h loaded against 8.0 h driver-free gives (4.2/12.2)² ≈ **0.12**.
- Counting -02 (3.3 h, IPI workers, but Verifier off and the link on) gives about 0.07.
- So the result fits a package effect, but chance explains it about one time in eight. It does not establish that the installed package changes the wedge rate, and it justifies no driver bytes.
- Per the pre-registered rule, the driver-side question is reopened. That is the source audit below and one replicate of the loaded arm, churn-control-08.

| File (`churn-control-07\`) | SHA-256 |
| --- | --- |
| `host.log` | `1AE1E58E719333138843D2F030CF6D8CAA2E63E6527AEF4CC233DF96A682244F` |
| `VBox.log` | `A04094C7319E606C5A1928AA8E15EA2756913892EC3DEB531B45365F7EDF708E` |
| `restart-hang-stack-1823.txt` | `2FE00066EFA668271D9A5A467F0CF49B0DBA20BACA2B633222701CD10F90D3F9` |
| `guest\churn.log` | `2F8306D3274F33D4B7A23235CEB5A9E9EDF56315F1A6B9DA71AE79FF4E01B6A8` |
| `guest\restart-events.txt` | `FE255DFDC5CE9572DC17F69221B2BF979BF45566304810D79823F8D05EEA1809` |
| `guest\bugcheck-events.txt` (empty) | `E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855` |

## Driver-side question reopened: idle-driver audit, second pass (2026-12-23 23:20)

The first audit covered only periodic sources. This pass tests its assumptions against `drivers/audiorouter-virtual/Source` at the campaign's source.

**The spin-lock counter does not prove idleness. Trims do.**
- Every driver lock uses `KeAcquireSpinLock`, which on x64 is `KeAcquireSpinLockRaiseToDpc`. That covers the stream position lock, the bridge lease locks (`adapter.cpp`) and the formats-and-modes lock (`minwavert.cpp:712`, taken by pin format queries).
- Endpoint enumeration of 16 cables must have queried pin formats, yet `verifier /query` showed 0 Acquire Spin Locks and 0 Raise IRQLs at launch. So those counters evidently do not count this API, and "0 acquisitions, so no stream ran" was the wrong argument.
- The sound one: under `/standard`, IRQL checking trims the system working set every time the verified driver takes a spin lock or raises to DISPATCH. Trims were 313 (-03) and 233 (-05) at launch, from setup, and -05's 233 stayed unchanged through `vq200`, minutes before its wedge. Pool allocations attempted also stayed at 7,252. So during -05's churn the driver took no lock and allocated nothing.
- -03 has no counter sample during its churn, only at launch.

**Paths that could run without a stream.**
- KS property and topology handlers that take no lock and allocate nothing could still run without moving any counter. They run at PASSIVE level in the caller's thread and map no memory, so they send no IPIs.
- The bridge device's create and cleanup paths need a handle. Nothing opened the device after `set-cables`, which ran before launch.
- No PnP, power or registry callback is registered (no `PoRegister*`, `IoRegisterPlugPlayNotification`, `ExRegisterCallback` or `KeRegister*`).

**APIs that can send IPIs or TLB shootdowns.**
- `KeIpiGenericCall`, `KeGenericCallDpc`, affinity changes, contiguous allocations, `ZwMapViewOfSection` and user-mode `MmMapLockedPages*`: none in the source.
- The ones present:
  - `MmMapViewInSystemSpace` / `MmUnmapViewInSystemSpace` (`adapter.cpp:931–954`, bridge lease open and close);
  - `IoAllocateMdl` + `MmProbeAndLockPages` / `MmUnlockPages` (`adapter.cpp:193–524`, bridge);
  - `MmAllocatePagesForMdl*` (`minwavertstream.cpp:464–785`, stream buffers);
  - `KeFlushQueuedDpcs` (`minwavertstream.cpp`, stream state changes and teardown).
- Each one is reached only through an open bridge handle or a stream. Both need an opened device, and the counters rule them out during -05's churn.

**Conclusion of the second pass.** No driver code path can run during the churn and send IPIs or touch page tables. The non-code differences between the loaded and driver-free arms remain:
- 313/233 setup-time trims against 0;
- the Verifier special-pool footprint of the driver's 146 live allocations;
- 16 cables' endpoints present in the audio services;
- the runner version: -06 and -07 ran a newer runner (`-Cpus` fail-closed, `-VerifyInbox` guards) than -03 and -05. churn-control-08 removes this last one.

Those differences could change timing, but none is a driver defect that a code change would fix. There is no concrete lead for driver bytes.

## churn-control-08: loaded replicate wedged (2026-12-24)

Configuration: -05's exact arm on the current runner (`-Verifier`, 4 vCPUs, 4 churn + 4 IPI workers, link off, `-SilenceMinutes 20`, 240 min). That removes the runner-version confound with -06/-07. Launched 23:05:30, runner PID 22664.
- The launch job passed every guard: `cpus=4`, link off, DriverStore image F451276250D9…4A91C979, Verifier lists the driver (load 2 / unload 1), 4 logical processors, churn PID 5072.
- Counters at launch and at `vq20` (23:30) were identical: 0 Raise IRQLs, 0 Acquire Spin Locks, 304 Trims, 7,252 pool allocations attempted, 146 current. There is no sample after 23:30.

Timeline (host clock):
- Last `alive` line 23:40:25: guest elapsed 1,834 s, 744,629 threads, 8.96M IPI rounds. Churn exposure is therefore about 0.5 h.
- Kicks 1–7 (23:44–00:03) all failed. `Invoke-WedgeDump` took 3 cpumguest snapshots and a stack at 00:03, then sent the dump keys; no guest reset in 15 min, so no Windows dump.
- Outcome `silent` at 00:18:25, VM off.
- No post-boot harvest was done: the next arm restored `04-signed-in`, which discarded the guest's `C:\ar\churn.log`. The exposure above comes from the host alive line only.

**Symbolization.** The nt base is `fffff806'9de70000`, fitted from CPU2's RIP as `KiPageFault+0`; checked with `ln` on churn-control-02's same-build `MEMORY.DMP`. Every RIP has the **same nt offset as in -05**, with the roles on the same vCPUs:

| vCPU | RIP offset | Function | Flags | Across the 3 snapshots |
| --- | --- | --- | --- | --- |
| 0 | nt+0x28dbd8 / 0x28dbe0 | `MiFastLockLeafPageTable+0xb78/0xb80` (page-table lock spin) | IF=1 | RSP fixed |
| 1 | nt+0x3bc39c | `KiIpiStallOnPacketTargetsPrcb+0x2c` (IPI completion spin) | IF=1 | same |
| 2 | nt+0x6bd540 | `KiPageFault+0` (`push rbp` not executed) | **IF=0** | RIP fixed; RSP `…5dedd00` → `…5df21c0` → `…5df2cb0` |
| 3 | nt+0x22f4bc | `KiIpiWaitForRequestBarrier+0x2c` (IPI barrier spin); the stack capture showed `KiEndThreadCycleAccumulation+0x56` | IF=1 | same |

- CPU2's RSP again changes while its RIP stays at the handler's first instruction, as in -05. Its RSP lies in the PRCB region (`ffffdb00'65d…`), not on a thread stack. Inference from register state only.
- No vCPU is in AudioRouter code; the device was never opened.

**Rate, under the -08 rules written before the result (23:05 entry).**
- Loaded arms (-03, -05, -08): about 0.7 + 3.5 + 0.5 ≈ 4.7 h, 3 wedges. Driver-free arms (-06, -07): 8.0 h, 0 wedges. Throughput was the same in all arms.
- Conditional Poisson test, equal rates: (4.7/12.7)³ ≈ **0.05**; about 0.03 if -02 (3.3 h, no wedge) is counted with the driver-free exposure.
- **Classification:** a package-dependent wedge rate. There is still no driver-code mechanism: during -05's churn the Trims and pool counters stayed flat, so the driver took no lock and allocated nothing, and the source audit found no path that can run without an open handle or stream. It is not a driver defect, and it justifies no driver bytes.
- The remaining package differences are non-code: setup-time trims, Verifier special-pool pages for the driver's 146 live allocations, and 16 cables' endpoints in the audio services. Any of them could change memory layout or timing for a NEM delivery fault. Testing them one by one does not fit in the campaign window.
- **Fix status:** no driver change. The wedge mechanism (an exception frozen at `KiPageFault+0` with IF=0, which real hardware does not do) remains in VirtualBox NEM exception and interrupt delivery. Owner decisions stay open: a VirtualBox upstream report, and SEC-08 on native VT-x or bare metal.

Next, per the rule: churn-control-09, a 1-vCPU loaded arm (`-Verifier -Cpus 1`, 120 min). A clean result shows the 1-vCPU mitigation is usable for Verifier testing. It says nothing about the driver, because the IPI-barrier deadlock cannot form on one CPU.

| File (`churn-control-08\`) | SHA-256 |
| --- | --- |
| `host.log` | `5787E4009FD14DCB74AC27005C3C0E054851C8AC5FA46BAC398C3FAFF6D463FC` |
| `VBox.log` | `0DA9F5C3CEFE39B0514B3E3F42E480CABED06C1B9C23F8CA97EC4CAEA1851BA7` |
| `DELIBERATE-CRASH.txt` | `56C72B83D40751B7659584D15B634150469136F9E275485AD18082DC1A199790` |
| `wedge-silent-cpumguest-1.txt` | `2C66EA2AF29839500AAD8F055D6598208DFE0FD0C8A4ED62CF7CF527A7D54249` |
| `wedge-silent-cpumguest-2.txt` | `62503B628238CCF32A55FC7369AF280AF4A15829DBDC1070FE0F32F45E5C84A1` |
| `wedge-silent-cpumguest-3.txt` | `CE0526771158E9FC76D0DD6528BBD8A521B64C533354EF3348778A3AE964BDAD` |
| `wedge-silent-stack.txt` | `EB8C8E36BEF6F32DA8F1D6EE0F271C95A5452113F1D67E8BADC4BA3C18B6F362` |

## matrix-01 restart hang: a lost reboot NMI (2026-12-24)

matrix-01 asked for its planned restart after `up-wasapi` at 11:03:39. That
phase is an update vetoed by `audiodg`, exit 5, as on December 2. The guest
was not back in 12 min. The runner kept one `cpumguest` and one `stack`
capture at 11:17:11, then reset the VM.

**Symbolization.** The nt base is `fffff800'eb600000`, found by scanning
every 64 KiB-aligned base against churn-control-02's same-build `MEMORY.DMP`
(`ln`, then `u`/`ub` at each RIP). It is the only base where all RIPs land on
instruction boundaries of related functions:

| vCPU | RIP offset | Function and instruction | Flags |
| --- | --- | --- | --- |
| 0 | nt+0x55ae7c | `HalpNmiReboot+0xd8`: spins while `HalpInterruptProcessorsStarted` (`rdx`) is greater than 1 (`esi`) | IF=0 |
| 1 | nt+0x546336 | `HalpPowerWriteResetCommand+0x122`: `jmp` back to `hlt`, after `lock dec [rdi]` with `rdi = HalpInterruptProcessorsStarted` | IF=0 |
| 2 | nt+0x546336 | the same as vCPU 1 | IF=0 |
| 3 | nt+0x6a950f | `HalProcessorIdle+0xf`, the `ret` after `sti; hlt`; the stack capture shows `KiIsrThunk+0x688` | **IF=1** |

- Windows was in its final reboot step. CPU0 sends an NMI to every other
  processor, and each one that takes it decrements
  `HalpInterruptProcessorsStarted` and halts. CPU0 resets the machine once the
  count reaches 1.
- CPUs 1 and 2 took the NMI and halted. CPU3 is still in the ordinary idle
  loop with interrupts enabled and is still taking normal interrupts, so it
  never ran the NMI handler. That handler never returns to idle. The count
  stays at 2, and CPU0 waits forever.
- This is a lost NMI in VirtualBox NEM interrupt delivery. The driver was still loaded,
  because the vetoed update left 5 devices and the service running. But every
  processor is in HAL reboot or idle code, and no captured frame is in
  AudioRouter code. It belongs with the other NEM delivery faults above, not
  with the driver. There is only one capture, so a late-arriving NMI cannot be
  excluded. It would have had to arrive more than 12 minutes late.
- The December 1–3 restart hangs kept no register capture, so they cannot be
  compared.
- **Not explained:** after the 11:17 reset the guest booted and answered, but
  `after-up` never wrote a guest-log line. The post-reset guest files
  (`C:\ar\matrix-after-up-console.txt`) were lost when `matrix-01r` restored
  `04-signed-in` at 11:41. My read at about 11:45 reached the restored guest.

**Second capture (matrix-01r, 12:27:35).** The `up-wasapi` restart hung again.
The nt base is `fffff802'9fc00000`, and the offsets are identical: vCPU0 at
`HalpNmiReboot+0xd8`, IF=0. vCPUs 1 and 3 are at
`HalpPowerWriteResetCommand+0x122`, IF=0, with `rdx = nt+0xe0a774`
(`HalpInterruptProcessorsStarted`). vCPU2 is at `HalProcessorIdle+0xf`,
**IF=1**. The processor that misses the NMI changes; the mechanism does not.
The reset recovered, and `after-up` passed.

**Restart tally, all matrix runs since December 1** (planned restarts, then hangs):

| Restart after | Restarts | Hung |
| --- | --- | --- |
| `rm-wasapi` (`audiodg` veto, driver still loaded) | 2 | 1 (Dec 1) |
| `up-wasapi` (`audiodg` veto, driver still loaded) | 3 | 3 (Dec 2, matrix-01, matrix-01r) |
| `up-route` | 3 | 1 (Dec 3) |
| `up-handle` | 2 | 0 |

- Five of ten restarts hung. Four of the five came after a phase where
  `audiodg` vetoed the change and the driver stayed loaded with an endpoint
  just released.
- The samples are too small to show the package causes the hangs, and no
  driver-free restart baseline exists. There is no driver-code mechanism
  either: the NMI is lost between the HAL and the hypervisor.
- This is a rig limitation for restart-heavy tests under NEM. Native VT-x or
  bare metal would settle it.

| File (`matrix-01r\matrix\`) | SHA-256 (also in `matrix-01r\harvest-sha256.txt`) |
| --- | --- |
| `cpumguest-122735.txt` | `0b66dcc6d93f11634fc52025b8ab4af53585fc645a3d23e40f393b5706497da7` |
| `stack-122735.txt` | `8e7334568fbe5ec431a1380e1d1e82ac5c990b851fcb9975592eae2593a4b56a` |
| `VBox-122735.log` | `0dd43141abdd4dd5e99b86820d876a27a234484255336bc458983aa7db2d2978` |

| File (`matrix-01\matrix\`) | SHA-256 (also in `matrix-01\harvest-sha256.txt`) |
| --- | --- |
| `cpumguest-111711.txt` | `b26337affac9c053782c476097f309d939441ff21f68d07832a7f6ca7b959edc` |
| `stack-111711.txt` | `09a33d20dd237b4f4972138d3393e580ccd6a4a2fa42f87f5f2bc2728accf59f` |
| `VBox-111711.log` | `cef554141fdf68972032d18a17ae67c4b2221df35b6a8434d88d36faf0125d48` |

## Additional dump and log facts (2026-12-22 14:00)

- The page-fault trap frame's saved RSP (`ffffee0d49fefe18`) equals
  `KiIpiInterrupt`'s Child-SP. This is `PspInitializeThunkContext`'s frame
  (`fe40`) minus the 0x28-byte hardware interrupt frame. So the `#PF` was
  delivered after the CPU had pushed the IPI frame, before the handler's first
  instruction ran.
- VBox.log: `NEM: Created partition ... APIC emulation mode: VirtualBox`.
  Under NEM, VirtualBox's own APIC emulation injects every external
  interrupt, IPIs included, into the WHP partition. A wrong injection order
  is therefore in VirtualBox's code, not in Windows' hypervisor APIC.
- A web search found no report of this exact signature. Weakly related: Arch
  Linux FS#72482, a guest panic under VirtualBox 6.1.26 with WHP and 4 vCPUs
  that went away with 1 vCPU. Not corroboration of the mechanism.

## Richer capture for the next arms

`d3v.ps1 -KernelDump` and `thread-churn-control.ps1` now also set:
- `DedicatedDumpFile=C:\ar-dedicated-dump.sys` and `DumpFileSize=4096` (MB),
  created at the next boot, so the dump does not depend on the 1,920 MB page
  file. The guest has 43 GiB free.
- `i8042prt\Parameters\CrashOnCtrlScroll=1` (the VM keyboard is PS/2). The
  host can force bugcheck 0xE2 with
  `keyboardputscancode e0 1d 46 c6 46 c6 e0 9d`. This needs the setting's
  reboot and a responsive keyboard interrupt, so it cannot capture a full NEM
  freeze.

Gate before verifier-03: force one 0xE2 near the end of churn-control-02.
Confirm the harvest copies `MEMORY.DMP` and that it opens in cdb as a kernel
dump with other processors' stacks.

## Separate candidate defect from source reading: unreachable (corrected 17:10)

**Correction, 2026-12-22 17:10 PST.** The sequence below cannot happen with
any handle, synchronous or overlapped. `BridgeControlDeviceControl`
(`adapter.cpp` about line 1217) holds `BridgeControlGuard`, an exclusive
driver-wide push lock, for the whole of `HandleBridgeControlRequest`. That
includes the OPEN replacement's `RetireBridgeResources` wait and the re-lock
that publishes (about line 1122). `ReleaseLeasesOwnedByFileObject`, reached
from `IRP_MJ_CLEANUP`/`IRP_MJ_CLOSE`, takes the same lock (line 539). So
cleanup can never run while an OPEN is between steps 1 and 3. The recheck at
about line 1123 is defensive only. The same lock serializes every
HEARTBEAT/CLOSE pair, so an overlapped-handle version of fuzzer case 5 would
add no driver concurrency either. Both to-do items are dropped. There is no
driver change with evidence behind it. The original reading is kept below so
the reasoning can be checked.

Found while reading the CLOSE/cleanup paths (driver 0.2.9.0, `adapter.cpp`,
unchanged since 7ad1078e). It cannot explain verifier-02: that thread never
ran driver code. Recorded so it is not lost.

1. OPEN replaces an expired or inactive lease that still has a mapped view.
   Under the lock it detaches the old view, sets `RundownStarted=TRUE` and
   `Retiring=TRUE`, and reserves the lease for its file object. It then drops
   the lock and runs `RetireBridgeResources`: rundown wait, zero, unlock,
   unmap.
2. Meanwhile the same file object's last handle closes. Its
   `IRP_MJ_CLEANUP` reaches `ReleaseLeasesOwnedByFileObject` and matches the
   reserved lease, whose `MappedView` and `SectionObject` are already NULL.
   It sets `RundownStarted=FALSE` and `Retiring=FALSE` while step 1 is still
   draining. Nothing then re-initializes the rundown.
3. The stale OPEN sees `Retiring==FALSE` and correctly refuses to publish.
4. The next OPEN of that lease reads `priorRundownStarted==FALSE` and skips
   `ExReInitializeRundownProtection`. It publishes a view whose rundown is
   already run down. Every callback's `ExAcquireRundownProtection` fails, so
   the cable carries no audio for that whole lease. If a callback held a
   reference during step 1's wait, the next retirement waits again on an
   already-run-down reference. Whether that returns or hangs depends on the
   kernel's rundown implementation. Unverified.

Likely fix (not made): cleanup of a reserved replacement should only clear
the owner. The OPEN thread, on seeing the owner gone, then clears `Retiring`
and leaves `RundownStarted=TRUE`, so the next OPEN re-initializes. A
reproduction needs a probe that closes the handle during an OPEN replacement
while a stream holds rundown references. It would then check that a later
lease still carries audio.

Any change here is new driver bytes and resets qualification. It is separate
from the verifier-02 decision rules.

Reachability (checked 2026-12-22): the fuzzer (`bridge_fuzz.cpp` lines 126
and 279) opens the bridge with `FILE_ATTRIBUTE_NORMAL` and no
`FILE_FLAG_OVERLAPPED`, which makes a synchronous file object. The Rust
client (`crates/windows-audio/src/lib.rs`, about line 1840) opens it the same
way. Windows
serializes I/O on such a file object, and a close waits for the file lock
before cleanup. So neither the fuzzer nor a normal client can reach step 2.
This paragraph originally said an overlapped handle could reach step 2. It
cannot: see the 17:10 correction at the top of this section (the driver's own
control lock). Case 5's heartbeat/CLOSE pair is serialized twice, by the I/O
manager for this handle and by `BridgeControlGuard` for any handle.
