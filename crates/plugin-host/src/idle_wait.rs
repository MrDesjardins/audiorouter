//! How a bridge thread waits for work without depending on the system timer.
//!
//! A bridge thread polls for its next input every 100 us. `park_timeout` and
//! `sleep` round that to the Windows timer tick: 1 ms while some process asks
//! for it with `timeBeginPeriod(1)`, but 15.6 ms otherwise, and Windows 11
//! does not honour the request for a process that is hidden and inaudible
//! (AudioRouter in the tray, feeding a virtual cable while a game runs). A
//! bridge whose results are due in 5 ms then loses a third of its quanta.
//!
//! A high-resolution waitable timer (Windows 10 version 1803 and later) fires
//! to within about half a millisecond whatever the process timer resolution
//! is, so the thread waits on one of those, and on an event the callback sets
//! when a hand-over must be answered at once (a one-quantum pipeline, whose
//! result is due in 2.7 ms and cannot afford half a millisecond of polling).
//! Where the timer cannot be created, the
//! wait falls back to `park_timeout` and the audio callback wakes the thread
//! (`unpark`) after every hand-over, as it did before this module.
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 0 not tried yet, 1 a high-resolution timer was created, 2 it could not be.
static HIGH_RESOLUTION_TIMER: AtomicU8 = AtomicU8::new(0);

/// Whether threads that wait for a bridge must be woken by the audio callback
/// because no high-resolution timer exists on this system. False until a
/// thread has tried and failed.
pub(crate) fn callback_wake_needed() -> bool {
    HIGH_RESOLUTION_TIMER.load(Ordering::Relaxed) == 2
}

/// The poll period of an idle bridge thread.
const POLL: Duration = Duration::from_micros(100);

/// An upper bound on one wait, so that a stop request is seen even if the
/// timer never fires.
#[cfg(windows)]
const WAIT_LIMIT_MS: u32 = 20;

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateWaitableTimerExW(
        attributes: *const core::ffi::c_void,
        name: *const u16,
        flags: u32,
        desired_access: u32,
    ) -> isize;
    fn SetWaitableTimer(
        timer: isize,
        due_time: *const i64,
        period_ms: i32,
        routine: *const core::ffi::c_void,
        argument: *const core::ffi::c_void,
        resume: i32,
    ) -> i32;
    fn WaitForMultipleObjects(
        count: u32,
        handles: *const isize,
        wait_all: i32,
        milliseconds: u32,
    ) -> u32;
    fn CreateEventW(
        attributes: *const core::ffi::c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> isize;
    fn SetEvent(event: isize) -> i32;
    fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
}

#[cfg(windows)]
const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
/// `TIMER_ALL_ACCESS`.
#[cfg(windows)]
const TIMER_ALL_ACCESS: u32 = 0x001F_0003;

/// What the audio callback sets to end the wait of a bridge thread early.
/// Setting it is one system call and never blocks.
pub(crate) struct WakeSignal {
    #[cfg(windows)]
    event: isize,
}

impl WakeSignal {
    pub(crate) fn new() -> Arc<Self> {
        #[cfg(windows)]
        {
            // SAFETY: null attributes and name; an auto-reset event that
            // starts unsignalled. A zero handle (failure) makes `set` a
            // no-op, and the thread then still polls on its timer.
            let event = unsafe { CreateEventW(core::ptr::null(), 0, 0, core::ptr::null()) };
            Arc::new(Self { event })
        }
        #[cfg(not(windows))]
        Arc::new(Self {})
    }

    pub(crate) fn set(&self) {
        #[cfg(windows)]
        if self.event != 0 {
            // SAFETY: `event` is a live event handle owned by this value.
            unsafe {
                SetEvent(self.event);
            }
        }
    }
}

#[cfg(windows)]
impl Drop for WakeSignal {
    fn drop(&mut self) {
        if self.event != 0 {
            // SAFETY: closed once; no thread waits on it after the last
            // `Arc` is gone.
            unsafe {
                CloseHandle(self.event as *mut core::ffi::c_void);
            }
        }
    }
}

/// The wait of one thread. Create it on the thread that uses it.
pub(crate) struct IdleWait {
    #[cfg(windows)]
    timer: isize,
    signal: Arc<WakeSignal>,
}

impl IdleWait {
    pub(crate) fn new(signal: Arc<WakeSignal>) -> Self {
        #[cfg(windows)]
        {
            // SAFETY: null attributes and name are allowed (an unnamed timer
            // with default security); the flags and access are the
            // documented constants. A zero handle means failure and is
            // handled by every use.
            let timer = unsafe {
                CreateWaitableTimerExW(
                    core::ptr::null(),
                    core::ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
            };
            // Only the first answer is kept for "unavailable": a later
            // success on another thread says the system has the feature.
            let state = if timer == 0 { 2 } else { 1 };
            if state == 1 || HIGH_RESOLUTION_TIMER.load(Ordering::Relaxed) != 1 {
                HIGH_RESOLUTION_TIMER.store(state, Ordering::Relaxed);
            }
            Self { timer, signal }
        }
        #[cfg(not(windows))]
        Self { signal }
    }

    /// Wait for about [`POLL`]. Returns early when the callback set the
    /// signal (or, with no timer, unparked the thread).
    pub(crate) fn wait(&self) {
        #[cfg(windows)]
        if self.timer != 0 {
            // A negative due time is relative, in 100 ns units.
            let due = -i64::try_from(POLL.as_nanos() / 100).unwrap_or(1_000);
            // SAFETY: `timer` is a live timer handle owned by this value;
            // `due` outlives the call; no completion routine is given.
            let armed = unsafe {
                SetWaitableTimer(self.timer, &due, 0, core::ptr::null(), core::ptr::null(), 0)
            };
            if armed != 0 {
                let handles = [self.timer, self.signal.event];
                // A signal that failed to be created (handle zero) is left
                // out, so only the timer is waited on.
                let count = if self.signal.event != 0 { 2 } else { 1 };
                // SAFETY: both handles are live and owned (the signal by the
                // `Arc` this value holds); the array outlives the call.
                unsafe {
                    WaitForMultipleObjects(count, handles.as_ptr(), 0, WAIT_LIMIT_MS);
                }
                return;
            }
        }
        std::thread::park_timeout(POLL);
    }
}

impl Drop for IdleWait {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.timer != 0 {
            // SAFETY: the handle came from `CreateWaitableTimerExW` and is
            // closed once.
            unsafe {
                CloseHandle(self.timer as *mut core::ffi::c_void);
            }
        }
    }
}
