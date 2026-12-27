//! Keep the 1 ms timer request effective while AudioRouter is hidden.
//!
//! Since Windows 11 the system may ignore `timeBeginPeriod` for a process that
//! owns no visible window or audible stream (AudioRouter in the tray, feeding
//! a virtual cable while a game plays), and the process then sees the 15.6 ms
//! default tick. A process can opt out of that with
//! `SetProcessInformation(ProcessPowerThrottling)`: put
//! `PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION` in the control mask and
//! leave it out of the state mask (documented by Microsoft in "Windows 11
//! timer resolution"). Earlier Windows versions know no such flag and refuse
//! the call with `ERROR_INVALID_PARAMETER`; they never throttled the timer.
//!
//! The call is made once per process. A refusal is not an error for audio:
//! the plugin bridge no longer depends on the timer (it waits on a
//! high-resolution timer of its own), and the caller logs the outcome once.

/// What the opt-out did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimerThrottleOutcome {
    /// The process now ignores timer-resolution throttling.
    Applied,
    /// The system refused (an older Windows, or a policy), with its error code.
    Refused(u32),
    /// Not a Windows build.
    NotWindows,
}

impl TimerThrottleOutcome {
    /// A short stable label for logs.
    pub fn label(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Refused(_) => "refused",
            Self::NotWindows => "notWindows",
        }
    }
}

/// Opt this process out of timer-resolution throttling. Safe to call from
/// several threads and more than once: the system is asked once and every
/// call returns that answer.
pub fn opt_out_of_timer_throttling() -> TimerThrottleOutcome {
    static OUTCOME: std::sync::OnceLock<TimerThrottleOutcome> = std::sync::OnceLock::new();
    *OUTCOME.get_or_init(apply)
}

#[cfg(windows)]
fn apply() -> TimerThrottleOutcome {
    use windows::Win32::System::Threading::{
        GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation,
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        PROCESS_POWER_THROTTLING_STATE,
    };
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        // Zero with the bit in the control mask: throttling is switched off.
        StateMask: 0,
    };
    // SAFETY: `state` is a fully initialised structure of the size passed, it
    // outlives the call, and the pseudo-handle of the current process needs no
    // closing.
    let result = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            std::ptr::from_ref(&state).cast(),
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    match result {
        Ok(()) => TimerThrottleOutcome::Applied,
        Err(error) => {
            // The Win32 code sits in the low half of the HRESULT.
            TimerThrottleOutcome::Refused((error.code().0 as u32) & 0xFFFF)
        }
    }
}

#[cfg(not(windows))]
fn apply() -> TimerThrottleOutcome {
    TimerThrottleOutcome::NotWindows
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// What the system reports back for this process.
    fn read_back() -> (u32, u32) {
        use windows::Win32::System::Threading::{
            GetCurrentProcess, GetProcessInformation, ProcessPowerThrottling,
            PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_STATE,
        };
        let mut state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: 0,
            StateMask: 0,
        };
        // SAFETY: `state` is a writable structure of the size passed.
        unsafe {
            GetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                std::ptr::from_mut(&mut state).cast(),
                std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        }
        .expect("the throttling state of this process can be read");
        (state.ControlMask, state.StateMask)
    }

    #[test]
    fn the_opt_out_is_asked_once_and_the_system_reports_it() {
        use windows::Win32::System::Threading::PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION as IGNORE;
        let first = opt_out_of_timer_throttling();
        eprintln!("timer throttling opt-out: {first:?}");
        assert_eq!(first, opt_out_of_timer_throttling());
        match first {
            TimerThrottleOutcome::Applied => {
                let (control, state) = read_back();
                assert_eq!(control & IGNORE, IGNORE, "the flag is under our control");
                assert_eq!(state & IGNORE, 0, "and throttling is off");
            }
            // Older Windows knows no such flag; it never throttled the timer.
            TimerThrottleOutcome::Refused(code) => assert_eq!(code, 87, "ERROR_INVALID_PARAMETER"),
            TimerThrottleOutcome::NotWindows => unreachable!(),
        }
    }
}
