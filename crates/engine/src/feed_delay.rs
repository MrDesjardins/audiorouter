//! The delay line of one feed of a connected Mixer or Input Switch (GRAPH-10,
//! WP4 stage 4b). The plan in `alignment` says how many frames a feed waits;
//! this is the preallocated machinery that waits, and the rules that keep it
//! from ever playing a microphone that has been silenced.
//!
//! Everything here that runs per quantum (`mix`) is allocation-, lock- and
//! log-free: the ring and the scratch block are made when the graph is built.
use super::*;
use crate::alignment::{FeedPlan, MAX_ALIGNMENT_FRAMES};

/// What every feed delay line is told at the start of a quantum.
#[derive(Clone, Copy)]
pub(crate) struct DelayQuantum {
    /// The inputs muted now, a bit per input index.
    pub(crate) muted_inputs: u32,
    /// The privacy latch changed since the last quantum.
    pub(crate) flush: bool,
}

/// What a feed's delay line holds while it runs.
pub(crate) struct FeedDelayState {
    ring: FixedDelay,
    /// The feed's source, copied so the shared source block is never changed.
    scratch: AudioBlock,
    /// Which of the feeding inputs (a bit per input index) were muted at the
    /// last quantum.
    muted_before: u32,
}

/// One feed of a convergence that is aligned with another.
pub(crate) struct FeedDelay {
    /// The edge that carries the feed: what a live replacement matches by.
    pub(crate) edge_id: audiorouter_domain::EntityId,
    /// The sources that are audible on the feed (see `FeedPlan`).
    audible_sources: Vec<String>,
    /// The inputs whose sound reaches this feed, a bit per input index.
    /// Filled when the graph adopts its owner's mutes.
    fed_mask: u32,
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
            audible_sources: plan.audible_sources.clone(),
            fed_mask: 0,
            state: RealtimeDsp::new(FeedDelayState {
                ring,
                scratch: AudioBlock::new(channels, PROCESSING_QUANTUM_FRAMES)
                    .map_err(|_| GraphCompileError::UnsupportedTopology)?,
                muted_before: 0,
            }),
        })
    }

    /// The frames this feed waits.
    pub(crate) fn delay_frames(&self) -> usize {
        self.state
            .try_with(|state| state.ring.delay_frames())
            .unwrap_or(0)
    }

    /// The inputs that feed this edge, so a mute of one can empty the line.
    pub(crate) fn set_fed_by(&mut self, inputs: &[usize]) {
        self.fed_mask = inputs
            .iter()
            .filter(|input| **input < 32)
            .fold(0, |mask, input| mask | (1 << input));
    }

    /// Carries `previous`'s history over, when that cannot play something the
    /// new graph would not: every source that was audible still is (a bypassed
    /// or turned-off source empties the line), and the line has the same shape.
    /// The delay stays the new plan's, so a changed delay re-reads the same
    /// history from another distance. Otherwise the new line starts empty.
    pub(crate) fn adopt_history_from(&mut self, previous: &FeedDelay) {
        if !previous
            .audible_sources
            .iter()
            .all(|source| self.audible_sources.contains(source))
        {
            return;
        }
        let _ = previous.state.try_with(|old| {
            let _ = self.state.try_with(|new| {
                if new.ring.adopt_history_from(&mut old.ring) {
                    new.muted_before = old.muted_before;
                }
            });
        });
    }

    /// Mixes `source` into `block` at `index` after the feed's delay. `quantum`
    /// says which inputs are muted now and whether the privacy latch changed:
    /// either empties the line first, so sound recorded before the change never
    /// comes out after it.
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
            let newly_muted = quantum.muted_inputs & self.fed_mask & !state.muted_before;
            state.muted_before = quantum.muted_inputs & self.fed_mask;
            if quantum.flush || newly_muted != 0 {
                state.ring.reset();
            }
            // A feed whose sources are all silenced (turned off, bypassed, or
            // cut by an all-zero connection) is still carried raw by its source
            // block, and the mixer only mutes it at the matrix. The line must
            // not keep that sound, or it would play after the source returns.
            match source.filter(|_| !self.audible_sources.is_empty()) {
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
