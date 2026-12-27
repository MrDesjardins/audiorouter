//! The delay line of one feed of a connected Mixer or Input Switch (GRAPH-10,
//! WP4 stage 4b). The plan in `alignment` says how many frames a feed waits;
//! this is the preallocated machinery that waits, and the rules that keep it
//! from ever playing a microphone that has been silenced.
//!
//! Everything here that runs per quantum (`mix`) is allocation-, lock- and
//! log-free: the ring and the scratch block are made when the graph is built.
//!
//! A line holds the last few milliseconds of its source, raw (the mixer's gain
//! and everything after it are applied to what comes out). Three rules keep
//! that from leaking:
//! - it records silence while the feed lets nothing through (`records`);
//! - it empties itself when a mute or the privacy latch changed since it last
//!   looked, by comparing change counts, so a mute that came and went between
//!   two quanta still empties it;
//! - a replacement graph takes its history only when nothing upstream of the
//!   feed was edited and the feed was and is audible (`adopt_history_from`).
use super::*;
use crate::alignment::{FeedPlan, MAX_ALIGNMENT_FRAMES};

/// What every feed delay line is told at the start of a quantum.
#[derive(Clone, Copy)]
pub(crate) struct DelayQuantum<'a> {
    /// The mutes and the privacy latch, read once for the whole quantum.
    pub(crate) mutes: &'a QuantumMutes,
    /// Which quantum this is for the graph: one more than the one before.
    pub(crate) sequence: u64,
}

/// What a feed's delay line holds while it runs.
struct FeedDelayState {
    ring: FixedDelay,
    /// The feed's source, copied so the shared source block is never changed.
    scratch: AudioBlock,
    /// The inputs whose sound can reach this feed.
    watch: Vec<usize>,
    /// The change count of each watched input the last time the line acted on
    /// it, and the same for the privacy latch. They move only when the line
    /// runs, so a quantum that fails before the line is reached leaves the
    /// difference for the next one.
    seen: Vec<u64>,
    seen_privacy: u64,
    /// The quantum the line last ran in; a gap means it missed one (a failed
    /// quantum, or the control thread held it), and it is then empty rather
    /// than a quantum late for good.
    last_sequence: u64,
    /// The line has run (or took over a line that had).
    primed: bool,
}

/// One feed of a convergence that is aligned with another.
pub(crate) struct FeedDelay {
    /// The edge that carries the feed: what a live replacement matches by.
    pub(crate) edge_id: audiorouter_domain::EntityId,
    /// Everything upstream of the feed (see `FeedPlan::upstream`).
    upstream: String,
    /// The feed's effective gain was not zero when it was planned.
    gain_live: bool,
    /// Sound reaches the feed; otherwise the line records silence.
    records: bool,
    state: RealtimeDsp<FeedDelayState>,
}

impl FeedDelay {
    /// A delay line for a feed carrying `channels`, given its plan. The ring
    /// has room for the most compensation there is, so a live edit that grows
    /// the delay has history to read.
    pub(crate) fn new(
        edge_id: audiorouter_domain::EntityId,
        channels: usize,
        plan: &FeedPlan,
    ) -> Result<Self, GraphCompileError> {
        let unsupported = |_| GraphCompileError::UnsupportedTopology;
        let mut ring = FixedDelay::new(channels, MAX_ALIGNMENT_FRAMES).map_err(unsupported)?;
        ring.set_delay_frames(plan.delay_frames)
            .map_err(unsupported)?;
        Ok(Self {
            edge_id,
            upstream: plan.upstream.clone(),
            gain_live: plan.gain_live,
            records: plan.records,
            state: RealtimeDsp::new(FeedDelayState {
                ring,
                scratch: AudioBlock::new(channels, PROCESSING_QUANTUM_FRAMES)
                    .map_err(|_| GraphCompileError::UnsupportedTopology)?,
                watch: Vec::new(),
                seen: Vec::new(),
                seen_privacy: 0,
                last_sequence: 0,
                primed: false,
            }),
        })
    }

    /// The frames this feed waits.
    pub(crate) fn delay_frames(&self) -> usize {
        self.state
            .try_with(|state| state.ring.delay_frames())
            .unwrap_or(0)
    }

    /// Tells the line which inputs reach it, so a mute of one of them empties
    /// it (control time). An empty list means the compiler could not tell, and
    /// every one of the graph's `input_count` inputs counts.
    pub(crate) fn set_fed_by(&mut self, inputs: &[usize], input_count: usize) {
        let watch: Vec<usize> = if inputs.is_empty() {
            (0..input_count.min(MAX_PATH_INPUTS)).collect()
        } else {
            inputs
                .iter()
                .copied()
                .filter(|input| *input < MAX_PATH_INPUTS)
                .collect()
        };
        let _ = self.state.try_with(|state| {
            state.seen = vec![0; watch.len()];
            state.watch = watch;
            state.primed = false;
        });
    }

    /// Carries `previous`'s history over, when that cannot play something the
    /// new graph would not: nothing upstream of the feed was edited (so what
    /// the line holds is what the new graph would have put in it), the feed was
    /// and is audible (a silenced feed starts empty, however it was silenced),
    /// and the same inputs reach it. Otherwise the new line starts empty. The
    /// delay stays the new plan's, so a changed delay re-reads the same history
    /// from another distance.
    pub(crate) fn adopt_history_from(&mut self, previous: &FeedDelay) {
        if self.upstream != previous.upstream
            || !self.gain_live
            || !previous.gain_live
            || self.records != previous.records
        {
            return;
        }
        let _ = previous.state.try_with(|old| {
            let _ = self.state.try_with(|new| {
                if old.watch != new.watch || !old.primed {
                    return;
                }
                if new.ring.adopt_history_from(&mut old.ring) {
                    new.seen.clone_from(&old.seen);
                    new.seen_privacy = old.seen_privacy;
                    new.last_sequence = old.last_sequence;
                    new.primed = true;
                }
            });
        });
    }

    /// Mixes `source` into `block` at `index` after the feed's delay. The line
    /// is emptied first when an input that feeds it, or the privacy latch,
    /// changed since it last ran, or when it missed a quantum: sound recorded
    /// before the change never comes out after it, and a missed quantum costs
    /// one delay of silence instead of a delay that is a quantum too long.
    /// A source that is not there this quantum is a quantum of silence.
    pub(crate) fn mix(
        &self,
        mixer: &MixerStage,
        block: &mut AudioBlock,
        index: usize,
        source: Option<&AudioBlock>,
        (start, end): (f32, f32),
        quantum: DelayQuantum,
    ) -> Result<(), MixerError> {
        let Some(result) = self.state.try_with(|state| {
            let mut changed = quantum.mutes.privacy_stamp() != state.seen_privacy;
            state.seen_privacy = quantum.mutes.privacy_stamp();
            for (input, seen) in state.watch.iter().zip(state.seen.iter_mut()) {
                let now = quantum.mutes.input_stamp(*input);
                changed |= now != *seen;
                *seen = now;
            }
            let missed = state.last_sequence.wrapping_add(1) != quantum.sequence;
            state.last_sequence = quantum.sequence;
            // A line that has never run holds nothing, so there is nothing to
            // empty; it only learns the counts.
            if state.primed && (changed || missed) {
                state.ring.reset();
            }
            state.primed = true;
            // A feed that lets nothing through is still carried raw by its
            // source block, and the mixer only silences it at the matrix. The
            // line must not keep that sound, or it would play when the gain
            // returns.
            match source.filter(|_| self.records) {
                Some(source) => state.scratch.copy_from(source).map_err(MixerError::Block)?,
                None => state.scratch.clear(),
            }
            state
                .ring
                .process(&mut state.scratch)
                .map_err(|_| MixerError::Block(BlockError::ShapeMismatch))?;
            mixer.mix_input_ramped(block, index, &state.scratch, start, end)
        }) else {
            // The control thread holds the line: this feed is silent this
            // quantum rather than late.
            return Ok(());
        };
        result
    }
}
