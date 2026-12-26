# Draft: VirtualBox upstream report on NEM event delivery (2026-12-26)

Status: **draft for the owner. Nothing has been posted.** Posting publishes
crash details from this PC. The owner chooses where to post (the VirtualBox
bug tracker or forum) and from which account, and reviews the text first.
Attach only the files listed under "Attachments" after reading them. They
contain guest register state and VBox logs, but no audio and no credentials.

Sources: [verifier-02 bugcheck analysis](2026-12-22-verifier-02-bugcheck-analysis.md),
including its churn-control and matrix restart-hang sections.

---

**Title:** NEM (WHP) on Windows 11: lost NMI during guest reboot, and #PF
frozen at `KiPageFault+0` with IF=0 (Windows 11 guest, 4 vCPUs)

**Environment**
- VirtualBox 7.2.20 r175154 (win.amd64). The host has Hyper-V's hypervisor
  running (VBS with Memory Integrity, WSL 2), so VT-x is not available:
  `HM: HMR3Init: Attempting fall back to NEM: VT-x is not available`.
- Host: Windows 11 Home, build 26300, Intel Core Ultra 9 285K, 32 GB.
- Guest: Windows 11 x64 10.0.26300.9457, UEFI, 4 vCPUs, 8 GB RAM, Guest
  Additions 7.2.20, Hyper-V paravirtualization (`GIM: HyperV`, APIC-assist
  pages enabled).

**Problem 1: guest reboot hangs because one vCPU never receives the reboot NMI**

During `shutdown /r`, Windows' final reboot step (`HalpNmiReboot`) sends an
NMI to every other processor and waits until each one has decremented
`HalpInterruptProcessorsStarted`. `debugvm info cpumguest` after 12 minutes,
two independent occurrences:

| vCPU | Occurrence 1 | Occurrence 2 | IF |
| --- | --- | --- | --- |
| BSP | `HalpNmiReboot+0xd8`, spinning on the counter | the same | 0 |
| two APs | `HalpPowerWriteResetCommand+0x122` (`hlt` loop after `lock dec` of the counter) | the same | 0 |
| one AP | `HalProcessorIdle+0xf` (after `sti; hlt`), still servicing normal interrupts (`KiIsrThunk` on its stack) | the same, on another vCPU | **1** |

One AP never runs the NMI handler, although it keeps taking ordinary
interrupts, so the reboot waits forever. A VM reset recovers the guest. In
our test matrix, 5 of 10 planned guest restarts hung this way.

**Problem 2: vCPU frozen at the first instruction of the #PF handler with IF=0**

Under a thread-creation and cross-processor-IPI stress load, the guest
sometimes stops responding. Pause/resume does not recover it. Three
occurrences have the same shape:
- one vCPU's RIP stays at `nt!KiPageFault+0` (`push rbp` never executes),
  IF=0. Its RSP changes between snapshots while RIP stays fixed, as if the
  exception frame is delivered again and again;
- the other vCPUs spin in `KiIpiWaitForRequestBarrier`,
  `KiIpiStallOnPacketTargetsPrcb` or `MiFastLockLeafPageTable`, waiting for
  that vCPU.

One related occurrence became a guest bugcheck 0xA instead. A #PF was
delivered at the first instruction of the IPI handler `KiIpiInterrupt`, with
IF=0, while the interrupted instruction was a user-stack probe in
`PspInitializeThunkContext`. Windows therefore reports IRQL 0xff.

**Reproduction**
- A static test program creates and exits threads continuously (4 workers)
  and sends cross-processor IPIs (4 workers), for 2 to 4 hours. Source:
  `tools/vm/thread-churn/thread_churn.cpp` in our repository; we can attach
  it.
- With a third-party KMDF audio driver package installed, this froze the
  guest 3 times in about 4.7 h. Without it, there were no freezes in 8.0 h. No
  frozen vCPU was running that driver's code, and the driver took no locks
  and made no allocations during the runs. We report the rate difference
  only as an observation.
- With 1 vCPU, there were no freezes and no reboot hangs: 8 runs of about
  2.6 h each.

**Attachments (owner reviews before posting)**
- `cpumguest-111711.txt`, `stack-111711.txt`, `VBox-111711.log` (reboot hang 1)
- `cpumguest-122735.txt`, `stack-122735.txt`, `VBox-122735.log` (reboot hang 2)
- `churn-control-08`: `wedge-silent-cpumguest-1..3.txt`, `wedge-silent-stack.txt`, `VBox.log`

Their SHA-256 values are in the analysis linked above. We could not attach a
core: host antivirus deleted a `dumpvmcore` file as a false positive.

**Question:** is NMI injection to a vCPU halted in HLT handled under the WHP
backend? Is a pending #PF re-injected when its delivery is interrupted by a
VM exit?
