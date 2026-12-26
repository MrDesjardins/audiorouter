# SEC-08 qualification without VirtualBox NEM

Status: future work. **Every route below needs an owner decision.** None is
authorized by this file.

## Why

SEC-08 (Driver Verifier plus IOCTL fuzz) stays failed on driver 0.2.9.0.
During the 2026-12-20 to 2026-12-26 campaign:
- one 4-vCPU Verifier run bugchecked (0xA);
- three 4-vCPU churn controls wedged.

Every capture points to VirtualBox NEM event delivery, with no AudioRouter
code on a stuck vCPU
([analysis](../active/evidence/2026-12-22-verifier-02-bugcheck-analysis.md)).
On 1 vCPU, 8 of 8 Verifier runs passed (16 fuzz-hours), but one CPU cannot
reproduce cross-processor faults, so that is reduced coverage. Only a
multi-processor run outside NEM can close the gate. Restart-heavy lifecycle
tests need the same: 5 of 10 planned VM restarts hung on a lost reboot NMI.

## Constraints (recorded facts)

- The development PC is the owner's only PC (2026-10-10).
- Native VT-x on this PC failed on 2026-10-10. With `hypervisorlaunchtype
  off`, Memory integrity off and `EnableVirtualizationBasedSecurity=0`, VBS
  still ran because of Windows Hello Enhanced Sign-in Security, and
  VirtualBox still used NEM. The host was fully restored
  ([runbook](../../operations/virtual-cable-native-vtx-session.md)).
- The test-signed driver never loads on the host
  ([sign-once](../active/driver-sign-once.md)).

## Routes, cheapest first

| Route | What it needs from the owner | What it proves | Risk |
| --- | --- | --- | --- |
| A. Another hypervisor on WHP (VMware Workstation Pro, free for personal use, in its Hyper-V/WHP mode) | Approval to install host software; VMware adds host components | A different VMM on the same WHP. If the 4-vCPU Verifier runs pass there, the NEM attribution is confirmed. Still a VM, so it does not count as hardware evidence | Low. Removable. Does not close the bare-metal part of the gate |
| B. Native VT-x on this PC | Remove Windows Hello Enhanced Sign-in Security (biometric re-enrollment), then the existing off/restore runbook for one session | VirtualBox with VT-x, 4 vCPUs | Host security change for the session; BitLocker recovery key needed |
| C. A second PC or borrowed machine | A purchase or loan (a purchase was out of scope in the campaign) | Bare metal or native VT-x | Cost |
| D. Bare metal on this PC with a production-signed driver | Production signing (M03) and Verifier on the daily PC | The real gate | A Verifier bugcheck on the owner's working PC; only after A or B is clean |
| E. VirtualBox fix upstream | Posting the [report draft](../active/evidence/2026-12-26-virtualbox-nem-report-draft.md) | Removes the cause if fixed | Unknown timeline |

Recommended order: **E (post now) → A → D**, with B only if A cannot run.

## Procedure (routes A, B or C, unattended once set up)

1. Import or rebuild the AR-DriverTest guest from `04-signed-in` (same
   Windows build, test signing, bundle `rc-0.2.9-p12-r10`, manifest 79/79).
2. First a control that must reproduce nothing: `thread-churn-control.ps1`
   loaded arm, 4 vCPUs, `-Verifier`, 240 min. A wedge here means the new rig
   has the same fault. Stop and record.
3. Then the G2 gate: ten consecutive `vacation-phase.ps1 -Blocks verifier
   -Extra "-FuzzSeconds 3600 -FuzzCables 16" -Minutes 300 -KernelDump`
   phases at **4 vCPUs**, 20 fuzz-hours. Pass: active Verifier, 16/16
   leases, zero unexpected results, no bugcheck or dump, clean teardown.
4. Then the 37-phase lifecycle matrix once (`driver-matrix-host.ps1`). Pass:
   every outcome matches matrix-02, and no restart hang.
5. On route A, adapt `d3v.ps1`'s VBoxManage calls (screenshot, pause/resume,
   `debugvm`) to the other hypervisor's CLI first, and qualify the watcher
   with a 30-minute run.

## Prerequisites

Owner decisions above; BitLocker recovery key for route B; disk ≥ 60 GiB.
