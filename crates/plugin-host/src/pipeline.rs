//! The audio-callback side of a plugin bridge: a pipeline of constant depth.
//!
//! The callback hands one quantum to the plugin's worker per call and plays
//! the result of the quantum it handed over exactly `depth` calls before. The
//! worker thread takes inputs in order and completes them in order, and each
//! quantum carries its call number. That gives these rules, and only these:
//!
//! - Call `c` plays the result numbered `c - depth`, or silence when it has
//!   not come back. Nothing else is ever played: a result that is older than
//!   the one due (it came back late) is recycled when the callback meets it,
//!   so one late answer costs one quantum of silence and later quanta are
//!   on time again. The delay of audible audio is `depth` quanta, always.
//! - The call number advances on every call, whether the input could be handed
//!   over or not, so a dropped input never shifts the delay.
//! - [`PluginPipeline::invalidate`] (a stream reset) makes everything handed
//!   over before it stale. The first `depth` calls after it are silent.
//! - Nothing here allocates, locks, waits or logs: queues are preallocated
//!   lock-free rings and the state is a few atomics. Only the callback thread
//!   calls [`PluginPipeline::exchange`]; the worker thread calls
//!   [`PluginPipeline::take_input`] and [`PluginPipeline::complete`].
//!
//! The depth is the number of quanta a route's device delivers in one pass
//! (a 10 ms packet is four 128-frame quanta back to back, and the worker
//! cannot answer the first before the fourth is handed over). It is
//! [`PipelineDepth::Fixed`] when the caller knows it, and otherwise
//! [`PipelineDepth::Learn`]: it starts at one, and every miss in the first
//! [`LEARN_CALLS`] calls adds one (what the old bridge did for good, here
//! bounded). After that it moves by one only on evidence of a *standing*
//! condition, judged over windows of 64 calls: results that keep coming
//! back after their turn on many calls in two windows in a row (a worker
//! that is always a little late, or a device that now delivers bigger
//! passes) add one; and spare depth, results already back behind the one
//! due on every call of eight windows with no miss (a stall at the start
//! made it overshoot), is stepped down. A stall of the worker (a plugin
//! window opening) hands back a few results once and moves nothing. The
//! step down skips the quanta it jumps over, once.
//!
//! Calls more than 200 ms apart (a pause nobody reset) make what is in
//! flight stale, like a reset: it is old audio.
use audiorouter_engine::AudioBlock;
use crossbeam_queue::ArrayQueue;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

/// Calls in which every miss adds one quantum of depth (about 0.17 s).
pub const LEARN_CALLS: u64 = 64;
/// Window, in calls, over which a worker that is always late is noticed.
const LEARN_WINDOW: u32 = 64;
/// Calls in a window that popped a late result, to count a window as late.
const LEARN_WINDOW_LATE_CALLS: u32 = 8;
/// Consecutive late windows that add a quantum of depth.
const LEARN_LATE_WINDOWS: u32 = 2;
/// Consecutive windows of spare depth before it is stepped down.
const LEARN_STEP_DOWN_WINDOWS: u32 = 8;
/// A gap between calls longer than this makes what is in flight stale.
const IDLE_GAP_NANOS: u64 = 200_000_000;

/// How many quanta the pipeline holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PipelineDepth {
    /// The caller knows it (quanta per device pass). Never changes.
    Fixed(u32),
    /// Starts at one quantum and settles during the first calls; see the
    /// module description.
    Learn,
}

/// The running mean of the time a worker takes for a quantum, in microseconds,
/// after one more (`took`): a sixteenth of each new value, and the first value
/// as it is (`mean` is zero until then).
pub(crate) fn mean_round_trip(mean: u32, took: std::time::Duration) -> u32 {
    let micros = u32::try_from(took.as_micros()).unwrap_or(u32::MAX);
    if mean == 0 {
        return micros.max(1);
    }
    let mean = i64::from(mean);
    u32::try_from(mean + (i64::from(micros) - mean) / 16)
        .unwrap_or(u32::MAX)
        .max(1)
}

/// What a bridge's pipeline has done since it started, for the detector that
/// decides whether a route needs a deeper pipeline. Start-up and the quanta
/// after a reset have nothing due and are not counted: only a call that had a
/// result due and played silence for want of it is a miss.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PipelineHealth {
    /// Quanta the pipeline holds now.
    pub depth: u32,
    /// Calls that had a result due.
    pub due_calls: u64,
    /// Of those, the calls that played silence because it was not back.
    pub due_misses: u64,
    /// Mean time the worker took for a quantum, from taking it to handing it
    /// back, in microseconds (zero before the first one).
    pub round_trip_micros: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PipelineError {
    InvalidSlots,
    InvalidDepth,
    InvalidShape,
}

/// One quantum travelling through the pipeline.
pub(crate) struct PluginQuantum {
    pub(crate) block: AudioBlock,
    call: u64,
}

pub(crate) struct PluginPipeline {
    free: ArrayQueue<PluginQuantum>,
    input: ArrayQueue<PluginQuantum>,
    output: ArrayQueue<PluginQuantum>,
    /// A result that came back before its turn (only possible when the depth
    /// is above what the worker needs). Callback thread only.
    held: ArrayQueue<PluginQuantum>,
    next_call: AtomicU64,
    /// Calls numbered below this are stale: handed over before a reset.
    floor: AtomicU64,
    depth: AtomicU32,
    /// Largest depth Learn may reach; zero for a fixed depth.
    learn_max: u32,
    window_calls: AtomicU32,
    window_misses: AtomicU32,
    window_late_calls: AtomicU32,
    window_min_ahead: AtomicU32,
    late_windows: AtomicU32,
    clean_windows: AtomicU32,
    base: Instant,
    last_call_nanos: AtomicU64,
    output_misses: AtomicU32,
    input_drops: AtomicU32,
    late_results: AtomicU32,
    due_calls: AtomicU64,
    due_misses: AtomicU64,
    round_trip_micros: AtomicU32,
}

impl PluginPipeline {
    pub(crate) fn new(
        slots: usize,
        channels: usize,
        frames: usize,
        depth: PipelineDepth,
    ) -> Result<Self, PipelineError> {
        if slots == 0 {
            return Err(PipelineError::InvalidSlots);
        }
        let (start, learn_max) = match depth {
            PipelineDepth::Fixed(quanta) if (1..=slots as u64).contains(&u64::from(quanta)) => {
                (quanta, 0)
            }
            PipelineDepth::Fixed(_) => return Err(PipelineError::InvalidDepth),
            // A learned depth leaves one slot free, so that a miss still has
            // a quantum to hand the next input over in.
            PipelineDepth::Learn => (
                1,
                u32::try_from(slots.saturating_sub(1).max(1)).unwrap_or(1),
            ),
        };
        let pipeline = Self {
            free: ArrayQueue::new(slots),
            input: ArrayQueue::new(slots),
            output: ArrayQueue::new(slots),
            held: ArrayQueue::new(1),
            next_call: AtomicU64::new(0),
            floor: AtomicU64::new(0),
            depth: AtomicU32::new(start),
            learn_max,
            window_calls: AtomicU32::new(0),
            window_misses: AtomicU32::new(0),
            window_late_calls: AtomicU32::new(0),
            window_min_ahead: AtomicU32::new(u32::MAX),
            late_windows: AtomicU32::new(0),
            clean_windows: AtomicU32::new(0),
            base: Instant::now(),
            last_call_nanos: AtomicU64::new(0),
            output_misses: AtomicU32::new(0),
            input_drops: AtomicU32::new(0),
            late_results: AtomicU32::new(0),
            due_calls: AtomicU64::new(0),
            due_misses: AtomicU64::new(0),
            round_trip_micros: AtomicU32::new(0),
        };
        for _ in 0..slots {
            let block =
                AudioBlock::new(channels, frames).map_err(|_| PipelineError::InvalidShape)?;
            pipeline
                .free
                .push(PluginQuantum { block, call: 0 })
                .map_err(|_| PipelineError::InvalidSlots)?;
        }
        Ok(pipeline)
    }

    /// Quanta between a quantum going in and its result coming out.
    /// The depth when it was fixed at the start and never moves; `None` while
    /// it is being learned.
    pub(crate) fn fixed_depth(&self) -> Option<u32> {
        (self.learn_max == 0).then(|| self.depth())
    }

    pub(crate) fn depth(&self) -> u32 {
        self.depth.load(Ordering::Relaxed)
    }

    /// (calls that played silence for want of a result, inputs that could
    /// not be handed over, results that came back too late to play).
    pub(crate) fn counts(&self) -> (u32, u32, u32) {
        (
            self.output_misses.load(Ordering::Relaxed),
            self.input_drops.load(Ordering::Relaxed),
            self.late_results.load(Ordering::Relaxed),
        )
    }

    /// The detector's view of this pipeline (see [`PipelineHealth`]).
    pub(crate) fn health(&self) -> PipelineHealth {
        PipelineHealth {
            depth: self.depth(),
            due_calls: self.due_calls.load(Ordering::Relaxed),
            due_misses: self.due_misses.load(Ordering::Relaxed),
            round_trip_micros: self.round_trip_micros.load(Ordering::Relaxed),
        }
    }

    /// Worker thread: how long the worker took for one quantum. Kept as a
    /// running mean (a sixteenth of each new value).
    pub(crate) fn note_round_trip(&self, took: std::time::Duration) {
        let mean = self.round_trip_micros.load(Ordering::Relaxed);
        self.round_trip_micros
            .store(mean_round_trip(mean, took), Ordering::Relaxed);
    }

    pub(crate) fn queued_input(&self) -> usize {
        self.input.len()
    }

    pub(crate) fn queued_output(&self) -> usize {
        self.output.len() + self.held.len()
    }

    /// Stream reset: nothing handed over so far is ever played, and the next
    /// `depth` calls are silent. Safe from any thread.
    pub(crate) fn invalidate(&self) {
        self.floor
            .fetch_max(self.next_call.load(Ordering::Acquire), Ordering::AcqRel);
    }

    fn recycle(&self, quantum: PluginQuantum) {
        let _ = self.free.push(quantum);
    }

    fn drop_input(&self) {
        let _ = self
            .input_drops
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                Some(n.saturating_add(1))
            });
    }

    fn hand_over(&self, quantum: PluginQuantum) -> bool {
        match self.input.push(quantum) {
            Ok(()) => true,
            Err(quantum) => {
                self.recycle(quantum);
                self.drop_input();
                false
            }
        }
    }

    /// One callback: plays what is due into `block` (silence when it is not
    /// back) and hands the input that was in `block` to the worker. Returns
    /// whether an input was handed over, so the caller can wake the worker.
    pub(crate) fn exchange(&self, block: &mut AudioBlock) -> bool {
        let nanos = u64::try_from(self.base.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.exchange_at(block, nanos)
    }

    /// [`PluginPipeline::exchange`] at an explicit time (nanoseconds since
    /// the pipeline was made), for tests.
    fn exchange_at(&self, block: &mut AudioBlock, now_nanos: u64) -> bool {
        let call = self.next_call.fetch_add(1, Ordering::AcqRel);
        // The route stopped feeding the stage (a pause, a stopped stream the
        // engine did not reset): whatever is in flight is old audio.
        let last = self
            .last_call_nanos
            .swap(now_nanos.saturating_add(1), Ordering::AcqRel);
        if last != 0 && now_nanos.saturating_add(1).saturating_sub(last) > IDLE_GAP_NANOS {
            self.floor.fetch_max(call, Ordering::AcqRel);
        }
        let floor = self.floor.load(Ordering::Acquire);
        let depth = u64::from(self.depth.load(Ordering::Relaxed));
        // `None` while the first `depth` calls after a start or a reset have
        // no result to wait for.
        let due = call.checked_sub(depth).filter(|due| *due >= floor);
        let mut result = None;
        let mut late = 0_u32;
        while let Some(quantum) = self.held.pop().or_else(|| self.output.pop()) {
            if quantum.call < floor {
                self.recycle(quantum);
            } else if due.is_some_and(|due| quantum.call < due) {
                // Came back after its turn: never played, so that the quanta
                // behind it are on time.
                late = late.saturating_add(1);
                let _ = self
                    .late_results
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                        Some(n.saturating_add(1))
                    });
                self.recycle(quantum);
            } else if due == Some(quantum.call) {
                result = Some(quantum);
                break;
            } else {
                // Not due yet: keep it for its own call.
                if let Err(quantum) = self.held.push(quantum) {
                    self.recycle(quantum);
                }
                break;
            }
        }
        let missed = result.is_none();
        let handed_over = match result {
            Some(mut quantum) => {
                if quantum.block.channels() != block.channels()
                    || quantum.block.frames() != block.frames()
                {
                    self.recycle(quantum);
                    block.clear();
                    self.drop_input();
                    false
                } else {
                    // The result's storage carries the new input back.
                    std::mem::swap(&mut quantum.block, block);
                    quantum.call = call;
                    self.hand_over(quantum)
                }
            }
            None => {
                let handed_over = match self.free.pop() {
                    Some(mut quantum) => {
                        if quantum.block.copy_from(block).is_ok() {
                            quantum.call = call;
                            self.hand_over(quantum)
                        } else {
                            self.recycle(quantum);
                            self.drop_input();
                            false
                        }
                    }
                    None => {
                        self.drop_input();
                        false
                    }
                };
                block.clear();
                handed_over
            }
        };
        if due.is_some() {
            self.due_calls.fetch_add(1, Ordering::Relaxed);
            if missed {
                self.due_misses.fetch_add(1, Ordering::Relaxed);
            }
        }
        if missed {
            let _ = self
                .output_misses
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                    Some(n.saturating_add(1))
                });
        }
        if self.learn_max != 0 && due.is_some() {
            // Results already back behind the one just played.
            let ahead = (!missed)
                .then(|| u32::try_from(self.held.len() + self.output.len()).unwrap_or(u32::MAX));
            self.learn(call, missed, late, ahead);
        }
        handed_over
    }

    fn learn(&self, call: u64, missed: bool, late: u32, ahead: Option<u32>) {
        let depth = self.depth.load(Ordering::Relaxed);
        if call < LEARN_CALLS {
            // Finding the pass size: nothing has ever come back yet, so a miss
            // is the pipeline being too shallow. A worker stalled at the very
            // start overshoots; the step down below repairs that.
            if missed && depth < self.learn_max {
                self.depth.store(depth + 1, Ordering::Relaxed);
            }
            return;
        }
        let bump = |counter: &AtomicU32, by: u32| {
            counter.store(counter.load(Ordering::Relaxed) + by, Ordering::Relaxed);
        };
        bump(&self.window_calls, 1);
        bump(&self.window_misses, u32::from(missed));
        bump(&self.window_late_calls, u32::from(late > 0));
        if let Some(ahead) = ahead {
            let least = self.window_min_ahead.load(Ordering::Relaxed);
            self.window_min_ahead
                .store(least.min(ahead), Ordering::Relaxed);
        }
        if self.window_calls.load(Ordering::Relaxed) < LEARN_WINDOW {
            return;
        }
        // End of a window.
        let misses = self.window_misses.load(Ordering::Relaxed);
        let late_calls = self.window_late_calls.load(Ordering::Relaxed);
        let least_ahead = self.window_min_ahead.load(Ordering::Relaxed);
        for counter in [
            &self.window_calls,
            &self.window_misses,
            &self.window_late_calls,
        ] {
            counter.store(0, Ordering::Relaxed);
        }
        self.window_min_ahead.store(u32::MAX, Ordering::Relaxed);
        // A worker that stays behind the depth hands results back too late on
        // many calls, window after window. One that was away (a plugin
        // window opening, a state save) hands back a few at once, then is
        // prompt: that is a stall, not a depth.
        let late_windows = if late_calls >= LEARN_WINDOW_LATE_CALLS {
            self.late_windows.load(Ordering::Relaxed) + 1
        } else {
            0
        };
        self.late_windows.store(late_windows, Ordering::Relaxed);
        if late_windows >= LEARN_LATE_WINDOWS {
            self.late_windows.store(0, Ordering::Relaxed);
            self.clean_windows.store(0, Ordering::Relaxed);
            if depth < self.learn_max {
                self.depth.store(depth + 1, Ordering::Relaxed);
            }
            return;
        }
        // A depth the worker never needed (the start overshot): when, on
        // every call of several windows, the result after the one due was
        // also back already, the surplus is dropped in one step. A burst
        // route never qualifies: the last call of a pass has nothing behind
        // the one due but what it has just handed over.
        let spare = if misses == 0 && late_calls == 0 && least_ahead != u32::MAX {
            least_ahead
        } else {
            0
        };
        if spare == 0 || depth <= 1 {
            self.clean_windows.store(0, Ordering::Relaxed);
            return;
        }
        let clean = self.clean_windows.load(Ordering::Relaxed) + 1;
        if clean < LEARN_STEP_DOWN_WINDOWS {
            self.clean_windows.store(clean, Ordering::Relaxed);
        } else {
            self.clean_windows.store(0, Ordering::Relaxed);
            self.depth
                .store(depth - spare.min(depth - 1), Ordering::Relaxed);
        }
    }

    /// Worker thread: the oldest input waiting, if any.
    pub(crate) fn take_input(&self) -> Option<PluginQuantum> {
        self.input.pop()
    }

    /// Worker thread: hand a processed (or failed, cleared) quantum back.
    pub(crate) fn complete(&self, quantum: PluginQuantum) {
        if let Err(quantum) = self.output.push(quantum) {
            self.recycle(quantum);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    const FRAMES: usize = 4;
    /// Ticks in one 128-frame quantum of device time.
    const QUANTUM_TICKS: u64 = 100;
    /// A 128-frame quantum at 48 kHz is 2.667 ms.
    const NANOS_PER_TICK: u64 = 26_667;

    /// The pipeline driven by hand with a simulated worker: no threads and no
    /// clocks, so every schedule is exact. Input `c` carries the value
    /// `c + 1`; an output says which input it is.
    struct Sim {
        pipeline: PluginPipeline,
        /// Inputs the worker has taken, with the tick they complete at. The
        /// worker is one thread: it completes them in order.
        working: VecDeque<(u64, PluginQuantum)>,
        last_ready: u64,
        calls: u64,
        heard: Vec<Option<u64>>,
    }

    impl Sim {
        fn new(slots: usize, depth: PipelineDepth) -> Self {
            Self {
                pipeline: PluginPipeline::new(slots, 1, FRAMES, depth).unwrap(),
                working: VecDeque::new(),
                last_ready: 0,
                calls: 0,
                heard: Vec::new(),
            }
        }

        /// The worker finishes everything due by `tick`, in order.
        fn worker_until(&mut self, tick: u64) {
            while self
                .working
                .front()
                .is_some_and(|(ready, _)| *ready <= tick)
            {
                let (_, quantum) = self.working.pop_front().unwrap();
                self.pipeline.complete(quantum);
            }
        }

        /// One callback at `tick`; the worker takes the input at once and
        /// needs `lag` ticks (after finishing what came before it).
        fn call(&mut self, tick: u64, lag: u64) {
            let mut block = AudioBlock::new(1, FRAMES).unwrap();
            block.channel_mut(0).unwrap().fill((self.calls + 1) as f32);
            self.pipeline.exchange_at(&mut block, tick * NANOS_PER_TICK);
            let heard = block.channel(0).unwrap()[0] as u64;
            assert!(
                block
                    .channel(0)
                    .unwrap()
                    .iter()
                    .all(|s| *s == block.channel(0).unwrap()[0]),
                "an output is one quantum"
            );
            self.heard.push((heard != 0).then_some(heard));
            self.calls += 1;
            while let Some(quantum) = self.pipeline.take_input() {
                let ready = self.last_ready.max(tick + lag);
                self.last_ready = ready;
                self.working.push_back((ready, quantum));
            }
        }

        /// A device pass at `tick`: the worker catches up to it, then each
        /// call runs back to back with its own lag.
        fn pass(&mut self, tick: u64, lags: impl IntoIterator<Item = u64>) {
            self.worker_until(tick);
            for lag in lags {
                self.call(tick, lag);
            }
        }

        /// `calls` single-quantum passes, `lag(call)` ticks each.
        fn paced(&mut self, calls: u64, mut lag: impl FnMut(u64) -> u64) {
            for _ in 0..calls {
                let call = self.calls;
                self.pass(call * QUANTUM_TICKS, [lag(call)]);
            }
        }

        /// Delay, in quanta, of the output of call `c`, if audible.
        fn delay(&self, c: usize) -> Option<i64> {
            self.heard[c].map(|n| c as i64 + 1 - n as i64)
        }

        fn silent_calls(&self, from: usize, to: usize) -> usize {
            self.heard[from..to].iter().filter(|h| h.is_none()).count()
        }

        /// Every audible output is exactly `depth` quanta late and they play
        /// in order, once each.
        fn assert_constant(&self, depth: i64) {
            let mut previous = 0;
            for c in 0..self.heard.len() {
                if let Some(delay) = self.delay(c) {
                    assert_eq!(delay, depth, "call {c} played a quantum {delay} late");
                    let n = self.heard[c].unwrap();
                    assert!(n > previous, "call {c} replayed or reordered input {n}");
                    previous = n;
                }
            }
        }
    }

    #[test]
    fn start_up_and_resets_are_not_misses_but_a_late_answer_is() {
        let mut sim = Sim::new(8, PipelineDepth::Fixed(2));
        sim.paced(2, |_| 10);
        let health = sim.pipeline.health();
        assert_eq!((health.due_calls, health.due_misses), (0, 0));
        // The old counter still includes the warm-up quanta.
        assert_eq!(sim.pipeline.counts().0, 2);
        sim.paced(20, |_| 10);
        let health = sim.pipeline.health();
        assert_eq!((health.due_calls, health.due_misses), (20, 0));
        assert_eq!(health.depth, 2);
        // A reset: the next two calls have nothing due, whatever happens.
        sim.pipeline.invalidate();
        sim.paced(2, |_| 10);
        let after_reset = sim.pipeline.health();
        assert_eq!(
            (after_reset.due_calls, after_reset.due_misses),
            (20, 0),
            "the quanta after a reset are not counted"
        );
        // A worker that takes three quanta for one is a miss.
        sim.paced(6, |_| 300);
        let health = sim.pipeline.health();
        assert!(health.due_misses >= 1, "{health:?}");
        assert_eq!(health.due_calls, 26);
    }

    #[test]
    fn a_prompt_worker_gives_a_constant_depth_of_one_over_thousands_of_quanta() {
        let mut sim = Sim::new(8, PipelineDepth::Fixed(1));
        sim.paced(6_000, |_| 10);
        assert!(sim.heard[0].is_none());
        assert!((1..6_000).all(|c| sim.delay(c) == Some(1)));
        assert_eq!(sim.pipeline.counts().1, 0, "nothing was dropped");
    }

    #[test]
    fn device_passes_of_four_quanta_need_and_get_a_depth_of_four() {
        // 480-frame packets: passes of 4, 4, 4, 3 quanta, back to back.
        let mut sim = Sim::new(8, PipelineDepth::Fixed(4));
        let mut tick = 0;
        for pass in 0..1_500_u64 {
            let calls = ((pass + 1) * 480) / 128 - (pass * 480) / 128;
            sim.pass(tick, std::iter::repeat_n(5, calls as usize));
            tick += 375;
        }
        sim.assert_constant(4);
        assert!((4..sim.heard.len()).all(|c| sim.heard[c].is_some()));
        // The same passes at depth one lose the quanta behind the first of
        // each pass: this is why the depth has to be the pass size.
        let mut shallow = Sim::new(8, PipelineDepth::Fixed(1));
        let mut tick = 0;
        for pass in 0..200_u64 {
            let calls = ((pass + 1) * 480) / 128 - (pass * 480) / 128;
            shallow.pass(tick, std::iter::repeat_n(5, calls as usize));
            tick += 375;
        }
        assert!(shallow.silent_calls(8, shallow.heard.len()) > 400);
    }

    #[test]
    fn one_late_answer_costs_one_quantum_and_the_next_are_on_time() {
        let mut sim = Sim::new(8, PipelineDepth::Fixed(1));
        sim.paced(4_000, |call| if call == 2_000 { 150 } else { 10 });
        sim.assert_constant(1);
        assert_eq!(sim.silent_calls(1, 4_000), 1, "exactly one quantum is lost");
        assert!(sim.heard[2_001].is_none());
        assert_eq!(sim.delay(2_002), Some(1));
        assert_eq!(sim.pipeline.counts().2, 1, "the late result was dropped");
        assert_eq!(sim.pipeline.depth(), 1);
    }

    #[test]
    fn a_stalled_worker_costs_its_stall_and_the_depth_comes_back() {
        // The worker is away for 12 quanta (more than the slots), twice.
        let mut sim = Sim::new(8, PipelineDepth::Fixed(2));
        sim.paced(6_000, |call| match call {
            1_000 | 3_000 => 1_200,
            _ => 10,
        });
        sim.assert_constant(2);
        let lost = sim.silent_calls(2, 6_000);
        assert!(
            (20..=40).contains(&lost),
            "two stalls of 12 quanta lost {lost} quanta"
        );
        // After each stall the pipeline is back on time within a few quanta.
        assert!((1_030..3_000).all(|c| sim.delay(c) == Some(2)));
        assert!((3_030..6_000).all(|c| sim.delay(c) == Some(2)));
        assert!(sim.pipeline.counts().1 > 0, "inputs were dropped meanwhile");
        // A dropped input does not shift the delay: the call number moved on.
        assert_eq!(sim.pipeline.depth(), 2);
    }

    #[test]
    fn random_lateness_never_plays_a_result_off_its_turn() {
        let mut state = 0x2545_f491_u64;
        let mut sim = Sim::new(8, PipelineDepth::Fixed(2));
        sim.paced(30_000, |_| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            match (state >> 33) % 100 {
                0..=89 => 20,
                90..=97 => 150 + (state >> 40) % 150,
                _ => 600 + (state >> 40) % 800,
            }
        });
        sim.assert_constant(2);
        let audible = sim.heard.iter().flatten().count();
        assert!(audible > 20_000, "most quanta still play ({audible})");
        assert!(
            sim.silent_calls(2, 30_000) > 100,
            "the schedule really was late"
        );
    }

    #[test]
    fn a_reset_makes_everything_handed_over_before_it_stale() {
        let mut sim = Sim::new(8, PipelineDepth::Fixed(3));
        sim.paced(1_000, |_| 10);
        assert_eq!(sim.delay(999), Some(3));
        sim.pipeline.invalidate();
        sim.paced(1_000, |_| 10);
        // Inputs 997 to 999 are in the worker; none of them is ever played.
        assert!((1_000..1_003).all(|c| sim.heard[c].is_none()));
        assert_eq!(
            sim.heard[1_003],
            Some(1_001),
            "the first input after the reset"
        );
        sim.assert_constant(3);
        assert!(sim.heard[1_000..].iter().flatten().all(|n| *n > 1_000));
        assert_eq!(
            sim.pipeline.counts().2,
            0,
            "audio from before a reset is stale, not late"
        );
    }

    #[test]
    fn a_reset_discards_a_result_that_comes_back_after_it() {
        let mut sim = Sim::new(8, PipelineDepth::Fixed(1));
        // Call 500's result is slow; the reset lands while it is in flight.
        sim.paced(500, |_| 10);
        sim.call(500 * QUANTUM_TICKS, 250);
        sim.pipeline.invalidate();
        for call in 501..700 {
            sim.pass(call * QUANTUM_TICKS, [10]);
        }
        assert!(sim.heard[501..].iter().flatten().all(|n| *n > 501));
        assert!(sim.heard[501].is_none());
    }

    #[test]
    fn a_learned_depth_settles_at_the_pass_size_and_then_stays() {
        // Paced, prompt: stays at one for good.
        let mut paced = Sim::new(8, PipelineDepth::Learn);
        paced.paced(5_000, |_| 10);
        assert_eq!(paced.pipeline.depth(), 1);
        assert_eq!(paced.silent_calls(1, 5_000), 0);

        // Passes of four: settles at four inside the first pass and pass.
        let mut burst = Sim::new(8, PipelineDepth::Learn);
        let mut tick = 0;
        for pass in 0..1_500_u64 {
            let calls = ((pass + 1) * 480) / 128 - (pass * 480) / 128;
            burst.pass(tick, std::iter::repeat_n(5, calls as usize));
            tick += 375;
        }
        assert_eq!(burst.pipeline.depth(), 4);
        // After the first pass every quantum plays, on time.
        assert!((8..burst.heard.len()).all(|c| burst.delay(c) == Some(4)));
    }

    #[test]
    fn a_late_pass_after_the_start_does_not_deepen_a_learned_pipeline() {
        let mut sim = Sim::new(8, PipelineDepth::Learn);
        sim.paced(6_000, |call| match call {
            1_000 | 2_000 | 3_000 => 900,
            _ => 10,
        });
        assert_eq!(sim.pipeline.depth(), 1);
        assert!((3_020..6_000).all(|c| sim.delay(c) == Some(1)));
    }

    #[test]
    fn a_worker_that_is_always_a_little_late_gets_one_quantum_more_and_then_plays() {
        // Round trip 1.5 quanta, throughput fine: depth one would be silent
        // every other quantum, so the learned depth goes to two and holds.
        let mut sim = Sim::new(8, PipelineDepth::Learn);
        sim.paced(6_000, |_| 150);
        assert_eq!(sim.pipeline.depth(), 2);
        assert!((20..6_000).all(|c| sim.delay(c) == Some(2)));
    }

    #[test]
    fn a_worker_that_becomes_late_after_the_start_is_noticed_once() {
        let mut sim = Sim::new(8, PipelineDepth::Learn);
        sim.paced(4_000, |call| if call < 2_000 { 10 } else { 160 });
        assert_eq!(sim.pipeline.depth(), 2);
        assert!((2_200..4_000).all(|c| sim.delay(c) == Some(2)));
    }

    #[test]
    fn a_fixed_depth_never_moves_and_is_checked_against_the_slots() {
        let mut sim = Sim::new(4, PipelineDepth::Fixed(3));
        sim.paced(3_000, |call| if call % 7 == 0 { 400 } else { 10 });
        assert_eq!(sim.pipeline.depth(), 3);
        assert!(PluginPipeline::new(4, 1, FRAMES, PipelineDepth::Fixed(0)).is_err());
        assert!(PluginPipeline::new(4, 1, FRAMES, PipelineDepth::Fixed(5)).is_err());
        assert!(PluginPipeline::new(0, 1, FRAMES, PipelineDepth::Learn).is_err());
        assert!(PluginPipeline::new(1, 1, FRAMES, PipelineDepth::Learn).is_ok());
    }

    #[test]
    fn a_shape_change_plays_silence_and_loses_nothing_else() {
        let pipeline = PluginPipeline::new(4, 1, FRAMES, PipelineDepth::Fixed(1)).unwrap();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);
        pipeline.exchange(&mut block);
        let quantum = pipeline.take_input().unwrap();
        pipeline.complete(quantum);
        let mut other = AudioBlock::new(1, FRAMES + 1).unwrap();
        other.channel_mut(0).unwrap().fill(0.5);
        pipeline.exchange(&mut other);
        assert!(other.channel(0).unwrap().iter().all(|s| *s == 0.0));
    }

    /// Passes of `calls` quanta back to back every `period` ticks, starting at
    /// `tick`, until `count` calls have been made. Returns the next tick.
    fn passes(sim: &mut Sim, mut tick: u64, count: u64, calls: usize, period: u64) -> u64 {
        let end = sim.calls + count;
        while sim.calls < end {
            sim.pass(tick, std::iter::repeat_n(5, calls));
            tick += period;
        }
        tick
    }

    #[test]
    fn a_long_worker_stall_does_not_deepen_a_learned_pipeline() {
        // A plugin window opens: the worker is away for 400 quanta (a second
        // of audio), the callback keeps calling, inputs are dropped, and
        // when the worker is back it hands a few results back at once.
        let mut sim = Sim::new(8, PipelineDepth::Learn);
        sim.paced(6_000, |call| if call == 2_000 { 40_000 } else { 10 });
        assert_eq!(sim.pipeline.depth(), 1);
        assert!((2_450..6_000).all(|c| sim.delay(c) == Some(1)));
        assert!(
            sim.pipeline.counts().1 > 300,
            "inputs were dropped meanwhile"
        );
    }

    #[test]
    fn a_stall_in_the_first_calls_is_not_frozen_in() {
        // The worker is away for nine quanta right at the start: the depth
        // overshoots while learning, then steps back down to what a prompt
        // worker needs.
        let mut sim = Sim::new(8, PipelineDepth::Learn);
        sim.paced(4_000, |call| if call == 10 { 900 } else { 10 });
        assert_eq!(sim.pipeline.depth(), 1);
        assert!((1_200..4_000).all(|c| sim.delay(c) == Some(1)));
        // The overshoot was real: for a while it played at a greater delay.
        assert!(
            (20..300).any(|c| sim.delay(c).is_some_and(|d| d > 1)),
            "the stall made the depth overshoot"
        );
    }

    #[test]
    fn a_device_that_starts_delivering_bigger_passes_is_followed() {
        // Paced quanta for a while, then 480-frame packets (4,4,4,3 back to
        // back): depth one loses most of every pass, so the depth follows
        // up to four and holds.
        let mut sim = Sim::new(8, PipelineDepth::Learn);
        sim.paced(1_000, |_| 10);
        assert_eq!(sim.pipeline.depth(), 1);
        let mut tick = 1_000 * QUANTUM_TICKS;
        let mut pass = 0_u64;
        while sim.calls < 8_000 {
            let calls = ((pass + 1) * 480) / 128 - (pass * 480) / 128;
            sim.pass(tick, std::iter::repeat_n(5, calls as usize));
            tick += 375;
            pass += 1;
        }
        assert_eq!(sim.pipeline.depth(), 4);
        assert!((7_000..8_000).all(|c| sim.delay(c) == Some(4)));
    }

    #[test]
    fn burst_passes_are_never_stepped_down() {
        let mut sim = Sim::new(8, PipelineDepth::Learn);
        passes(&mut sim, 0, 20_000, 4, 400);
        assert_eq!(sim.pipeline.depth(), 4);
        assert!((10_000..20_000).all(|c| sim.delay(c) == Some(4)));
    }

    #[test]
    fn a_pause_nobody_reset_makes_what_was_in_flight_stale() {
        let mut sim = Sim::new(8, PipelineDepth::Fixed(3));
        sim.paced(500, |_| 10);
        assert_eq!(sim.delay(499), Some(3));
        // No calls for 5 seconds, then the route resumes: the worker finished
        // inputs 497 to 499 long ago.
        let resume = 500 * QUANTUM_TICKS + 187 * QUANTUM_TICKS * 5 / 2;
        for call in 0..500_u64 {
            sim.pass(resume + call * QUANTUM_TICKS, [10]);
        }
        assert!(sim.heard[500..503].iter().all(|n| n.is_none()));
        assert!(sim.heard[500..].iter().flatten().all(|n| *n > 500));
        sim.assert_constant(3);
        assert!(sim.heard[503..].iter().all(|n| n.is_some()));
    }

    // ---- Simulation: how deep a fixed pipeline must be --------------------
    //
    // One tick is 1/100 of a 128-frame quantum (26.667 us). The source says
    // when quanta reach the callback; the worker says how long each takes.
    // A call is silent when its due result is not back, whatever the cause.

    /// A small deterministic generator, so a table is the same on every run.
    struct Lcg(u64);

    impl Lcg {
        fn between(&mut self, low: u64, high: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            low + (self.0 >> 33) % (high - low + 1)
        }
    }

    fn ms(milliseconds: f64) -> u64 {
        (milliseconds * 1000.0 / 26.667).round() as u64
    }

    /// How quanta reach the callback.
    #[derive(Clone, Copy)]
    enum Source {
        /// A generator or other source the audio service thread paces by the
        /// clock: it wakes every 1 to 2 ms and delivers what is due, so a
        /// pass holds zero, one or two quanta.
        Service,
        /// A device handing over `quanta` back to back every `quanta`
        /// quantum-times, each packet up to `jitter_ms` late.
        Device { quanta: u64, jitter_ms: f64 },
        /// As `Device`, but the device sometimes (every 7th time) wakes late
        /// and delivers two packets at once.
        LateDevice { quanta: u64 },
    }

    /// What the worker spends on a call (a plugin plus the pipe, in ticks).
    #[derive(Clone, Copy)]
    enum Plugin {
        /// `cost_ms` for every quantum.
        Steady(f64),
        /// A block-based plugin: `heavy_ms` once in `every` quanta, little
        /// otherwise. It keeps up on average (`heavy / every` is under a
        /// quantum) but not within one quantum.
        Blocks { heavy_ms: f64, every: u64 },
    }

    /// What the worker adds to every quantum whatever the plugin: the pipe
    /// both ways and the wait for its own poll (100 us on a 0.5 ms timer).
    const OVERHEAD_MS: (f64, f64) = (0.25, 0.75);

    /// Percent of the quanta after warm-up that play silence.
    fn silent_percent(depth: u32, source: Source, plugin: Plugin) -> f64 {
        let mut random = Lcg(0x5eed);
        let mut sim = Sim::new(16, PipelineDepth::Fixed(depth));
        let goal = 6_000_u64;
        let mut delivered = 0_u64;
        let mut now = 0_u64;
        let mut packet = 0_u64;
        let cost = |random: &mut Lcg, call: u64| {
            let overhead = random.between(ms(OVERHEAD_MS.0), ms(OVERHEAD_MS.1));
            overhead
                + match plugin {
                    Plugin::Steady(cost_ms) => ms(cost_ms),
                    Plugin::Blocks { heavy_ms, every } => {
                        if call % every == every - 1 {
                            ms(heavy_ms)
                        } else {
                            ms(0.05)
                        }
                    }
                }
        };
        while delivered < goal {
            match source {
                Source::Service => {
                    now += random.between(ms(1.0), ms(2.0));
                    let due = now / QUANTUM_TICKS;
                    let calls = due.saturating_sub(delivered);
                    let lags: Vec<u64> = (0..calls)
                        .map(|k| cost(&mut random, delivered + k))
                        .collect();
                    sim.pass(now, lags);
                    delivered += calls;
                }
                Source::Device { quanta, jitter_ms } => {
                    let at = packet * quanta * QUANTUM_TICKS + random.between(0, ms(jitter_ms));
                    let lags: Vec<u64> = (0..quanta)
                        .map(|k| cost(&mut random, delivered + k))
                        .collect();
                    sim.pass(at, lags);
                    delivered += quanta;
                    packet += 1;
                }
                Source::LateDevice { quanta } => {
                    let packets = if packet % 7 == 6 { 2 } else { 1 };
                    let at = (packet + packets - 1) * quanta * QUANTUM_TICKS;
                    let lags: Vec<u64> = (0..quanta * packets)
                        .map(|k| cost(&mut random, delivered + k))
                        .collect();
                    sim.pass(at, lags);
                    delivered += quanta * packets;
                    packet += packets;
                }
            }
        }
        let from = (depth as usize + 16).min(sim.heard.len());
        let silent = sim.silent_calls(from, sim.heard.len());
        100.0 * silent as f64 / (sim.heard.len() - from) as f64
    }

    /// The smallest depth (up to 12) whose silence is at most `limit` percent.
    fn depth_needed(source: Source, plugin: Plugin, limit: f64) -> Option<u32> {
        (1..=12).find(|depth| silent_percent(*depth, source, plugin) <= limit)
    }

    #[test]
    fn generated_sources_need_a_depth_of_three_for_a_plugin_that_takes_half_a_quantum() {
        // Table for the evidence note: silent quanta (%) by depth.
        let plugins = [
            ("steady 0.5 ms", Plugin::Steady(0.5)),
            ("steady 1.0 ms", Plugin::Steady(1.0)),
            ("steady 1.5 ms", Plugin::Steady(1.5)),
            ("steady 2.0 ms", Plugin::Steady(2.0)),
            (
                "blocks 4 ms / 4",
                Plugin::Blocks {
                    heavy_ms: 4.0,
                    every: 4,
                },
            ),
            (
                "blocks 6 ms / 8",
                Plugin::Blocks {
                    heavy_ms: 6.0,
                    every: 8,
                },
            ),
        ];
        for (name, plugin) in plugins {
            let row: Vec<String> = (1..=5)
                .map(|depth| format!("{:5.1}", silent_percent(depth, Source::Service, plugin)))
                .collect();
            eprintln!("generated, {name:<16} depth 1..5: {}", row.join(" "));
        }
        // The reported defect: depth 1 loses 6 to 13 percent to a plugin that
        // takes 1.5 to 2 ms, and a block-based one loses far more.
        assert!(silent_percent(1, Source::Service, Plugin::Steady(1.5)) >= 5.0);
        assert!(silent_percent(1, Source::Service, Plugin::Steady(2.0)) >= 6.0);
        let blocks = Plugin::Blocks {
            heavy_ms: 4.0,
            every: 4,
        };
        assert!(silent_percent(1, Source::Service, blocks) >= 25.0);
        // Depth 2 holds a steady plugin but not a block-based one, which is
        // why generated sources get three.
        let long_blocks = Plugin::Blocks {
            heavy_ms: 6.0,
            every: 8,
        };
        assert!(silent_percent(2, Source::Service, long_blocks) >= 5.0);
        // Depth 3 holds all of them.
        for (name, plugin) in plugins {
            let silent = silent_percent(3, Source::Service, plugin);
            assert!(silent <= 1.0, "{name} at depth 3: {silent:.1}% silent");
        }
    }

    #[test]
    fn a_device_needs_the_depth_of_its_real_packet_and_the_detector_covers_the_rest() {
        // Matching packets: depth = quanta per packet holds a light plugin.
        for quanta in [1_u64, 2, 4, 8] {
            let source = Source::Device {
                quanta,
                jitter_ms: 0.3,
            };
            let silent = silent_percent(quanta as u32, source, Plugin::Steady(0.5));
            eprintln!("device {quanta}-quantum packets, depth {quanta}: {silent:.1}% silent");
            assert!(silent <= 1.0, "{quanta}: {silent:.1}%");
        }
        // A device whose real packet is twice what it reported (Bluetooth,
        // VB-Cable, 44.1 or 96 kHz rounding): the depth from the reported
        // period is too small and plays silence for good...
        let real = Source::Device {
            quanta: 8,
            jitter_ms: 0.3,
        };
        let from_reported_period = silent_percent(4, real, Plugin::Steady(0.5));
        eprintln!("packets of 8 quanta, depth 4: {from_reported_period:.1}% silent");
        assert!(from_reported_period >= 25.0);
        // ...and one step at a time deeper (what the detector does) reaches
        // a depth that holds.
        assert_eq!(depth_needed(real, Plugin::Steady(0.5), 1.0), Some(8));
    }

    #[test]
    fn a_one_quantum_pipeline_loses_the_quantum_after_a_late_wake_of_its_device() {
        // Depth 1, a device that sometimes wakes late and delivers two
        // quanta at once: the second of the two is due at once and plays
        // silence. Depth 2 holds.
        let source = Source::LateDevice { quanta: 1 };
        let at_one = silent_percent(1, source, Plugin::Steady(0.5));
        let at_two = silent_percent(2, source, Plugin::Steady(0.5));
        eprintln!("late device, one-quantum packets: depth 1 {at_one:.1}%, depth 2 {at_two:.1}%");
        assert!(at_one >= 5.0, "{at_one:.1}%");
        assert!(at_two <= 1.0, "{at_two:.1}%");
    }
}
