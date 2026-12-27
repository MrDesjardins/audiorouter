//! Preallocated callback handoff for one main and one key bus.
use crate::{
    AudioBlock, RuntimeBusQuantum, RuntimeBusQuantumIdentity, RuntimeBusScheduler,
    RuntimeBusSchedulerError, RuntimeGeneration,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most quanta a side-chain scheduler stages in either direction.
pub const MAX_SIDECHAIN_QUEUE_DEPTH: usize = 16;

/// The deepest pipeline a stage can be given: 12 quanta, a 32 ms packet.
pub const MAX_SIDECHAIN_PIPELINE_DEPTH: usize = 12;

/// Calls remembered: the identity submitted on each of the last calls, so that
/// the result for the call `depth` ago can be told from any other.
const HISTORY: usize = MAX_SIDECHAIN_PIPELINE_DEPTH + 1;

/// A pause this long between two calls ends the pipeline: audio from before
/// the pause is never played after it. The same figure as the ordinary plugin
/// pipeline (`PluginPipeline` in the plugin host).
const IDLE_GAP: Duration = Duration::from_millis(200);

struct State {
    silent_key: AudioBlock,
    /// The identity each of the last calls submitted, by call number; `None`
    /// when its input was refused (nothing will come back for it).
    history: [Option<RuntimeBusQuantumIdentity>; HISTORY],
    /// A result that came back before its turn: newer than the one wanted
    /// now, so it waits for the call it belongs to.
    held: Option<RuntimeBusQuantum>,
    /// Calls made so far; the next call is numbered by it.
    calls: u64,
    /// The first call whose result may be played. A reset or a long pause
    /// raises it, which retires everything submitted before.
    floor: u64,
    last_call: Option<Instant>,
    last_sequence: u64,
}

/// The graph owns this stage; a separate worker owner services its scheduler.
/// It never performs IPC or waits for the worker.
///
/// Every call hands the worker a quantum and plays the result of the call
/// `depth` calls earlier, so the plugin's pipeline delay is exactly
/// `depth` quanta, from the first call to the last. A device that hands over
/// a 10 ms packet runs four quanta back to back and then none until the next
/// packet; with `depth` equal to the quanta per pass the whole burst is
/// answered before the next one begins. A depth of one is right only for a
/// source that delivers a quantum at a time. A result that is missing or does
/// not match its call produces silence for that call only; it never shifts
/// the delay of the calls after it.
pub struct SidechainStage {
    scheduler: Arc<RuntimeBusScheduler>,
    generation: RuntimeGeneration,
    depth: usize,
    state: Mutex<State>,
    due_calls: AtomicU64,
    due_misses: AtomicU64,
}

impl SidechainStage {
    /// Retire everything in flight at graph activation without resetting the
    /// worker's monotonic sequence. Results of calls made before this
    /// boundary are never played: the next `depth` calls are silent while the
    /// pipeline fills again.
    pub fn reset(&self) -> bool {
        let Ok(mut state) = self.state.try_lock() else {
            return false;
        };
        state.floor = state.calls;
        state.history = [None; HISTORY];
        if let Some(held) = state.held.take() {
            let _ = self.scheduler.output_free.push(held);
        }
        true
    }

    /// A stage with a one-quantum pipeline.
    pub fn new(
        scheduler: Arc<RuntimeBusScheduler>,
        generation: RuntimeGeneration,
        frames: usize,
    ) -> Result<Self, RuntimeBusSchedulerError> {
        Self::with_depth(scheduler, generation, frames, 1)
    }

    /// A stage whose results come back `depth` quanta after their input
    /// (`1..=MAX_SIDECHAIN_PIPELINE_DEPTH`). Above 1 the scheduler must hold more
    /// quanta than that, so a burst of `depth` inputs fits with one to spare.
    pub fn with_depth(
        scheduler: Arc<RuntimeBusScheduler>,
        generation: RuntimeGeneration,
        frames: usize,
        depth: usize,
    ) -> Result<Self, RuntimeBusSchedulerError> {
        let inputs = scheduler.input_layout().input_channels();
        let outputs = scheduler.output_layout().output_channels();
        if generation.value() == 0
            || frames == 0
            || frames > crate::PROCESSING_QUANTUM_FRAMES
            || !(1..=MAX_SIDECHAIN_PIPELINE_DEPTH).contains(&depth)
            || scheduler.input_free.capacity() > MAX_SIDECHAIN_QUEUE_DEPTH
            || scheduler.output_free.capacity() > MAX_SIDECHAIN_QUEUE_DEPTH
            || (depth > 1
                && (scheduler.input_free.capacity() <= depth
                    || scheduler.output_free.capacity() <= depth))
            || inputs.len() != 2
            || outputs != [inputs[0]]
        {
            return Err(RuntimeBusSchedulerError::BlockShape);
        }
        let silent_key =
            AudioBlock::new(inputs[1], frames).map_err(|_| RuntimeBusSchedulerError::BlockShape)?;
        Ok(Self {
            due_calls: AtomicU64::new(0),
            due_misses: AtomicU64::new(0),
            scheduler,
            generation,
            depth,
            state: Mutex::new(State {
                silent_key,
                history: [None; HISTORY],
                held: None,
                calls: 0,
                floor: 0,
                last_call: None,
                last_sequence: 0,
            }),
        })
    }

    /// Quanta between a quantum entering this stage and its result leaving.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// Caller retains both input blocks. An absent connection is a silent key,
    /// never a copy of main. Only the main block receives worker output.
    pub fn process(
        &self,
        identity: RuntimeBusQuantumIdentity,
        main: &mut AudioBlock,
        key: Option<&AudioBlock>,
    ) {
        let Ok(mut state) = self.state.try_lock() else {
            main.clear();
            return;
        };
        if identity.sequence <= state.last_sequence || main.frames() != state.silent_key.frames() {
            main.clear();
            return;
        }
        let call = state.calls;
        state.calls += 1;
        let now = Instant::now();
        if state
            .last_call
            .is_some_and(|last| now.duration_since(last) > IDLE_GAP)
        {
            state.floor = call;
            state.history = [None; HISTORY];
            if let Some(held) = state.held.take() {
                let _ = self.scheduler.output_free.push(held);
            }
        }
        state.last_call = Some(now);
        let key = key.unwrap_or(&state.silent_key);
        let submitted = self
            .scheduler
            .try_submit_inputs(self.generation, identity, &[main, key])
            .is_ok();
        if submitted {
            state.last_sequence = identity.sequence;
        }
        state.history[(call % HISTORY as u64) as usize] = submitted.then_some(identity);
        // The call whose result is due now, if there was one and it was handed
        // to the worker; nothing else is ever played.
        let earlier = call
            .checked_sub(self.depth as u64)
            .filter(|earlier| *earlier >= state.floor);
        // Start-up and the calls after a reset have nothing due and are not
        // counted; a due call that was not handed over, or whose result is
        // not back, is a miss.
        if earlier.is_some() {
            self.due_calls.fetch_add(1, Ordering::Relaxed);
        }
        let wanted = earlier.and_then(|earlier| state.history[(earlier % HISTORY as u64) as usize]);
        let Some(wanted) = wanted else {
            if earlier.is_some() {
                self.due_misses.fetch_add(1, Ordering::Relaxed);
            }
            main.clear();
            return;
        };
        // Results come back in order: drop the ones older than the wanted
        // call, and keep one that is newer for the call it belongs to.
        for _ in 0..=MAX_SIDECHAIN_QUEUE_DEPTH {
            let Some(result) = state
                .held
                .take()
                .or_else(|| self.scheduler.output_ready.pop())
            else {
                break;
            };
            if result.generation != self.generation || result.identity.sequence < wanted.sequence {
                let _ = self.scheduler.output_free.push(result);
                continue;
            }
            if result.identity.sequence > wanted.sequence {
                state.held = Some(result);
                break;
            }
            let played = result.identity == wanted
                && result
                    .blocks
                    .first()
                    .is_some_and(|block| main.copy_from(block).is_ok());
            let _ = self.scheduler.output_free.push(result);
            if played {
                return;
            }
            break;
        }
        self.due_misses.fetch_add(1, Ordering::Relaxed);
        main.clear();
    }

    /// Calls that had a result due, and of those the ones that played silence
    /// because it was not back (or never handed over). Start-up and the calls
    /// after a reset are not counted.
    pub fn due_counts(&self) -> (u64, u64) {
        (
            self.due_calls.load(Ordering::Relaxed),
            self.due_misses.load(Ordering::Relaxed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RuntimeBusLayout;

    #[test]
    fn graph_sidechain_instruction_never_falls_back_to_legacy_processing() {
        #[derive(Debug)]
        struct Legacy;
        impl crate::RealtimePluginProcessor for Legacy {
            fn process(&self, main: &mut AudioBlock) {
                main.apply_gain(2.0);
            }
        }
        let graph = crate::RuntimeGraph::prepare(
            RuntimeGeneration::new(1),
            vec![crate::ProcessingStage::SidechainPlugin {
                processor: Arc::new(Legacy),
            }],
        );
        let mut main = AudioBlock::new(2, 4).unwrap();
        main.channel_mut(0).unwrap().fill(0.5);
        let mut key = AudioBlock::new(1, 4).unwrap();
        key.channel_mut(0).unwrap().fill(1.0);
        graph.process_with_sidechain(&mut main, Some(&key));
        assert_eq!(main.channel(0).unwrap(), &[0.0; 4]);
        assert_eq!(key.channel(0).unwrap(), &[1.0; 4]);
    }

    fn stage() -> (SidechainStage, Arc<RuntimeBusScheduler>) {
        let layout = RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap();
        let scheduler = Arc::new(RuntimeBusScheduler::new(4, layout.clone(), layout, 4).unwrap());
        (
            SidechainStage::new(scheduler.clone(), RuntimeGeneration::new(1), 4).unwrap(),
            scheduler,
        )
    }
    fn id(sequence: u64) -> RuntimeBusQuantumIdentity {
        RuntimeBusQuantumIdentity::new(sequence, 10_000, 4).unwrap()
    }

    #[test]
    fn main_and_key_are_separate_and_unconnected_key_is_silent() {
        let (stage, scheduler) = stage();
        let mut main = AudioBlock::new(2, 4).unwrap();
        main.channel_mut(0).unwrap().fill(0.2);
        stage.process(id(1), &mut main, None);
        assert_eq!(main.channel(0).unwrap(), &[0.0; 4]);
        let input = scheduler.try_take_input().unwrap();
        assert_eq!(input.blocks()[0].channel(0).unwrap(), &[0.2; 4]);
        assert_eq!(input.blocks()[1].channel(0).unwrap(), &[0.0; 4]);
        scheduler.recycle_input(input);
        let mut key = AudioBlock::new(1, 4).unwrap();
        key.channel_mut(0).unwrap().fill(0.9);
        main.channel_mut(0).unwrap().fill(0.3);
        stage.process(id(2), &mut main, Some(&key));
        let input = scheduler.try_take_input().unwrap();
        assert_eq!(input.blocks()[0].channel(0).unwrap(), &[0.3; 4]);
        assert_eq!(input.blocks()[1].channel(0).unwrap(), &[0.9; 4]);
        assert_eq!(key.channel(0).unwrap(), &[0.9; 4]);
        assert_eq!(main.channel(0).unwrap(), &[0.0; 4]);
        scheduler.recycle_input(input);
    }

    #[test]
    fn stale_results_are_silenced_and_the_pipeline_recovers() {
        let (stage, scheduler) = stage();
        let mut main = AudioBlock::new(2, 4).unwrap();
        let mut result = AudioBlock::new(2, 4).unwrap();
        result.channel_mut(0).unwrap().fill(0.5);
        stage.process(id(1), &mut main, None);
        stage.process(id(2), &mut main, None); // result 1 missed its turn
        scheduler
            .try_submit_outputs(RuntimeGeneration::new(1), id(1), &[&result])
            .unwrap();
        scheduler
            .try_submit_outputs(RuntimeGeneration::new(1), id(2), &[&result])
            .unwrap();
        stage.process(id(3), &mut main, None);
        assert_eq!(main.channel(0).unwrap(), &[0.5; 4]);
        stage.process(id(4), &mut main, None);
        assert_eq!(main.channel(0).unwrap(), &[0.0; 4]);
    }

    /// A worker that starts late fills the input queue; the stage then drops
    /// its pending quantum, and the worker's catch-up results fill the output
    /// queue before the graph can drain them. The next result must replace
    /// the oldest stale one, not be refused (a refusal ended the plugin).
    #[test]
    fn a_late_worker_start_cannot_block_the_next_result() {
        let (stage, scheduler) = stage();
        let generation = RuntimeGeneration::new(1);
        let mut main = AudioBlock::new(2, 4).unwrap();
        for sequence in 1..=4 {
            stage.process(id(sequence), &mut main, None);
        }
        // The worker has not taken anything yet: the fifth input is refused.
        stage.process(id(5), &mut main, None);
        let mut stale = AudioBlock::new(2, 4).unwrap();
        stale.channel_mut(0).unwrap().fill(0.25);
        for _ in 1..=4 {
            let input = scheduler.try_take_input().unwrap();
            let identity = input.identity();
            scheduler.recycle_input(input);
            scheduler
                .try_submit_outputs(generation, identity, &[&stale])
                .unwrap();
        }
        stage.process(id(6), &mut main, None);
        let input = scheduler.try_take_input().unwrap();
        assert_eq!(input.identity(), id(6));
        scheduler.recycle_input(input);
        let mut fresh = AudioBlock::new(2, 4).unwrap();
        fresh.channel_mut(0).unwrap().fill(0.5);
        scheduler
            .try_submit_outputs(generation, id(6), &[&fresh])
            .expect("a full queue of older results must not refuse a newer one");
        stage.process(id(7), &mut main, None);
        assert_eq!(main.channel(0).unwrap(), &[0.5; 4]);
    }

    #[test]
    fn reset_cannot_publish_a_result_from_before_activation() {
        let (stage, scheduler) = stage();
        let mut main = AudioBlock::new(2, 4).unwrap();
        let mut old = AudioBlock::new(2, 4).unwrap();
        old.channel_mut(0).unwrap().fill(0.75);
        stage.process(id(1), &mut main, None);
        scheduler
            .try_submit_outputs(RuntimeGeneration::new(1), id(1), &[&old])
            .unwrap();
        assert!(stage.reset());
        stage.process(id(2), &mut main, None);
        assert_eq!(main.channel(0).unwrap(), &[0.0; 4]);
        stage.process(id(3), &mut main, None);
        assert_eq!(main.channel(0).unwrap(), &[0.0; 4]);
    }

    #[test]
    fn contention_and_wrong_key_width_fail_closed() {
        let (stage, _) = stage();
        let mut main = AudioBlock::new(2, 4).unwrap();
        main.channel_mut(0).unwrap().fill(0.5);
        let held = stage.state.lock().unwrap();
        stage.process(id(1), &mut main, None);
        assert_eq!(main.channel(0).unwrap(), &[0.0; 4]);
        drop(held);
        main.channel_mut(0).unwrap().fill(0.5);
        let key = AudioBlock::new(2, 4).unwrap();
        stage.process(id(2), &mut main, Some(&key));
        assert_eq!(main.channel(0).unwrap(), &[0.0; 4]);
    }
}

/// Whole-pipeline behaviour with a device that hands over audio in packets:
/// a 10 ms packet at 48 kHz is three or four 128-frame quanta back to back,
/// then nothing until the next packet (passes of 4, 4, 4, 3).
#[cfg(test)]
mod burst_tests {
    use super::*;
    use crate::RuntimeBusLayout;

    fn generation() -> RuntimeGeneration {
        RuntimeGeneration::new(1)
    }

    /// A graph calling the stage, and a worker that echoes the main bus.
    struct Rig {
        stage: SidechainStage,
        scheduler: Arc<RuntimeBusScheduler>,
        /// Calls made; the main input of call `n` is filled with `n`.
        calls: u64,
        /// What each call heard: the value of the quantum it played, 0 for silence.
        heard: Vec<f32>,
    }

    impl Rig {
        fn new(depth: usize) -> Self {
            let layout = RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap();
            let scheduler =
                Arc::new(RuntimeBusScheduler::new(depth + 4, layout.clone(), layout, 4).unwrap());
            Self {
                stage: SidechainStage::with_depth(scheduler.clone(), generation(), 4, depth)
                    .unwrap(),
                scheduler,
                calls: 0,
                heard: Vec::new(),
            }
        }

        fn call(&mut self) {
            self.calls += 1;
            let mut main = AudioBlock::new(2, 4).unwrap();
            main.channel_mut(0).unwrap().fill(self.calls as f32);
            let identity = RuntimeBusQuantumIdentity::new(self.calls, 10_000, 4).unwrap();
            self.stage.process(identity, &mut main, None);
            self.heard.push(main.channel(0).unwrap()[0]);
        }

        /// The worker answers everything it was handed, except the calls
        /// `lose` names, which it fails to return.
        fn answer(&self, lose: impl Fn(u64) -> bool) {
            while let Some(input) = self.scheduler.try_take_input() {
                let identity = input.identity();
                let mut result = AudioBlock::new(2, 4).unwrap();
                result.copy_from(&input.blocks()[0]).unwrap();
                self.scheduler.recycle_input(input);
                if !lose(identity.sequence) {
                    self.scheduler
                        .try_submit_outputs(generation(), identity, &[&result])
                        .unwrap();
                }
            }
        }

        /// 480-frame packets: passes of 4, 4, 4, 3 quanta, the worker
        /// answering each pass before the next one comes.
        fn run_packets(&mut self, quanta: u64) {
            let mut done = 0;
            for pass in [4, 4, 4, 3].into_iter().cycle() {
                for _ in 0..pass {
                    self.call();
                    done += 1;
                }
                self.answer(|_| false);
                if done >= quanta {
                    break;
                }
            }
        }

        fn silent_after(&self, calls: usize) -> usize {
            self.heard[calls..]
                .iter()
                .filter(|heard| **heard == 0.0)
                .count()
        }

        /// Every quantum from `from` on that was played is the one made
        /// `depth` calls before it: one constant delay.
        fn assert_constant_delay(&self, depth: u64, from: usize) {
            for (index, heard) in self.heard.iter().enumerate().skip(from) {
                let call = index as u64 + 1;
                assert!(
                    *heard == 0.0 || *heard == (call - depth) as f32,
                    "call {call} played quantum {heard}, wanted {}",
                    call - depth
                );
            }
        }
    }

    /// The reported defect: a one-quantum pipeline on a 10 ms device is silent
    /// for three of every four quanta (73% over a run).
    #[test]
    fn a_one_quantum_pipeline_is_silent_for_most_of_a_ten_millisecond_packet() {
        let mut rig = Rig::new(1);
        rig.run_packets(3_000);
        let silent = rig.silent_after(1);
        assert!(
            silent * 100 / rig.heard.len() >= 70,
            "{silent} of {} silent",
            rig.heard.len()
        );
    }

    /// What the detector reads: warm-up and the calls after a reset have
    /// nothing due and are not counted; a lost result is one miss.
    #[test]
    fn due_calls_and_misses_leave_out_warm_up_and_reset() {
        let mut rig = Rig::new(2);
        rig.call();
        rig.call();
        assert_eq!(rig.stage.due_counts(), (0, 0), "warm-up is not due");
        rig.answer(|_| false);
        for _ in 0..10 {
            rig.call();
            rig.answer(|_| false);
        }
        assert_eq!(rig.stage.due_counts(), (10, 0));
        // The worker loses the result of call 13 (due at call 15).
        rig.call();
        rig.answer(|sequence| sequence == 13);
        rig.call();
        rig.answer(|sequence| sequence == 13);
        rig.call();
        rig.answer(|sequence| sequence == 13);
        assert_eq!(rig.stage.due_counts(), (13, 1));
        // A reset: the next two calls have nothing due.
        assert!(rig.stage.reset());
        rig.call();
        rig.call();
        assert_eq!(rig.stage.due_counts(), (13, 1));
    }

    #[test]
    fn a_pipeline_of_the_packet_depth_is_never_silent_after_warm_up() {
        let mut rig = Rig::new(4);
        rig.run_packets(3_000);
        assert_eq!(rig.heard.len(), 3_000);
        // Warm-up: the first four calls have nothing to play.
        assert!(rig.heard[..4].iter().all(|heard| *heard == 0.0));
        assert_eq!(rig.silent_after(4), 0);
        rig.assert_constant_delay(4, 4);
    }

    /// Smaller and larger packets than the 10 ms one: the depth equal to the
    /// quanta per pass is silent-free, one less is not.
    #[test]
    fn every_depth_up_to_the_largest_is_silent_free_for_its_own_packet() {
        for depth in 1..=MAX_SIDECHAIN_PIPELINE_DEPTH {
            let mut rig = Rig::new(depth);
            for _ in 0..40 {
                for _ in 0..depth {
                    rig.call();
                }
                rig.answer(|_| false);
            }
            assert_eq!(rig.silent_after(depth), 0, "depth {depth}");
            rig.assert_constant_delay(depth as u64, depth);
        }
    }

    /// A pass the worker answers after the next pass has begun costs the
    /// quanta of that one pass, and the delay of everything after is the same.
    #[test]
    fn a_late_pass_costs_only_its_own_silence() {
        let mut rig = Rig::new(4);
        rig.run_packets(40);
        // The worker is slow for the next pass: it answers it only after the
        // following pass has started.
        for _ in 0..4 {
            rig.call();
        }
        for _ in 0..4 {
            rig.call();
        }
        rig.answer(|_| false);
        for _ in 0..4 {
            rig.call();
        }
        rig.answer(|_| false);
        rig.run_packets(200);
        let silent = rig.silent_after(4);
        assert_eq!(silent, 4, "exactly the late pass's own four quanta");
        rig.assert_constant_delay(4, 4);
        // The late results were not played afterwards: nothing is twice.
        let mut played = rig
            .heard
            .iter()
            .filter(|heard| **heard != 0.0)
            .collect::<Vec<_>>();
        let count = played.len();
        played.dedup();
        assert_eq!(played.len(), count);
    }

    #[test]
    fn a_result_the_worker_never_returns_costs_that_quantum_only() {
        let mut rig = Rig::new(4);
        let mut done = 0;
        for pass in [4, 4, 4, 3].into_iter().cycle() {
            for _ in 0..pass {
                rig.call();
                done += 1;
            }
            // Call 50 is lost.
            rig.answer(|call| call == 50);
            if done >= 300 {
                break;
            }
        }
        assert_eq!(rig.silent_after(4), 1);
        assert_eq!(rig.heard[53], 0.0, "call 54 would have played quantum 50");
        rig.assert_constant_delay(4, 4);
    }

    /// A plugin that has failed returns nothing: the route is silent, and
    /// never plays its own input.
    #[test]
    fn a_failed_plugin_stays_silent() {
        let mut rig = Rig::new(4);
        for _ in 0..50 {
            for _ in 0..4 {
                rig.call();
            }
            rig.answer(|_| true);
        }
        assert!(rig.heard.iter().all(|heard| *heard == 0.0));
    }

    /// Nothing from before a reset is played after it, even when its result
    /// arrives afterwards; the pipeline then fills again and the delay is the
    /// same as before.
    #[test]
    fn nothing_old_is_played_after_a_reset() {
        let mut rig = Rig::new(4);
        rig.run_packets(40);
        // Two passes in flight, unanswered, then the graph is replaced.
        for _ in 0..8 {
            rig.call();
        }
        assert!(rig.stage.reset());
        let reset_at = rig.heard.len();
        rig.answer(|_| false);
        rig.run_packets(200);
        // The first four calls after the reset have nothing of their own.
        assert!(rig.heard[reset_at..reset_at + 4]
            .iter()
            .all(|heard| *heard == 0.0));
        for (index, heard) in rig.heard.iter().enumerate().skip(reset_at + 4) {
            let call = index as u64 + 1;
            assert_eq!(*heard, (call - 4) as f32, "call {call}");
            assert!(
                call - 4 > reset_at as u64,
                "a quantum from before the reset"
            );
        }
    }

    /// A pause ends the pipeline the same way: results of the quanta before it
    /// are never played after it.
    #[test]
    fn nothing_old_is_played_after_a_pause() {
        let mut rig = Rig::new(4);
        rig.run_packets(40);
        for _ in 0..4 {
            rig.call();
        }
        std::thread::sleep(IDLE_GAP + Duration::from_millis(60));
        rig.answer(|_| false);
        let resumed = rig.heard.len();
        rig.run_packets(200);
        assert!(rig.heard[resumed..resumed + 4]
            .iter()
            .all(|heard| *heard == 0.0));
        for (index, heard) in rig.heard.iter().enumerate().skip(resumed + 4) {
            let call = index as u64 + 1;
            assert_eq!(*heard, (call - 4) as f32, "call {call}");
        }
    }

    /// A result is played only when it is for this graph's generation and is
    /// exactly the quantum that was handed over: same sequence, same deadline.
    #[test]
    fn a_result_for_another_generation_or_another_quantum_is_not_played() {
        for (generation, deadline_tick) in [(2, 10_000), (1, 20_000)] {
            let mut rig = Rig::new(2);
            for _ in 0..2 {
                rig.call();
            }
            // The worker answers call 1, with the wrong generation or deadline.
            let input = rig.scheduler.try_take_input().unwrap();
            let sequence = input.identity().sequence;
            rig.scheduler.recycle_input(input);
            let mut result = AudioBlock::new(2, 4).unwrap();
            result.channel_mut(0).unwrap().fill(0.75);
            let other = RuntimeBusQuantumIdentity::new(sequence, deadline_tick, 4).unwrap();
            rig.scheduler
                .try_submit_outputs(RuntimeGeneration::new(generation), other, &[&result])
                .unwrap();
            rig.call();
            assert_eq!(
                rig.heard[2], 0.0,
                "generation {generation} deadline {deadline_tick}"
            );
        }
    }

    #[test]
    fn a_stage_needs_a_depth_in_range_and_room_in_its_scheduler() {
        let layout = RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap();
        let scheduler = |capacity| {
            Arc::new(RuntimeBusScheduler::new(capacity, layout.clone(), layout.clone(), 4).unwrap())
        };
        let make = |capacity, depth| {
            SidechainStage::with_depth(scheduler(capacity), generation(), 4, depth)
                .map(|stage| stage.depth())
        };
        assert_eq!(make(5, 4), Ok(4));
        assert_eq!(make(16, MAX_SIDECHAIN_PIPELINE_DEPTH), Ok(12));
        assert!(make(4, 4).is_err(), "no room for a burst plus one");
        assert!(make(8, 0).is_err());
        assert!(make(16, MAX_SIDECHAIN_PIPELINE_DEPTH + 1).is_err());
        assert!(make(17, 4).is_err(), "scheduler beyond the queue limit");
    }
}
