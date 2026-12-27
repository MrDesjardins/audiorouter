use crate::{AudioBlock, MAX_CHANNELS, MAX_DELAY_FRAMES, MAX_EXTRA_COMPENSATION_MS};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LatencyCompensationError {
    Empty,
    InvalidSampleRate,
    OverBudget {
        required_samples: u64,
        maximum_samples: u64,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FixedDelayError {
    InvalidChannels,
    InvalidCapacity,
    InvalidDelay,
    ShapeMismatch,
}

/// Prepared sample delay for one compensated branch. Processing reuses the
/// ring and `AudioBlock` storage, so it performs no heap allocation.
pub struct FixedDelay {
    channels: usize,
    capacity_frames: usize,
    delay_frames: usize,
    buffer: Vec<f32>,
    write_frame: usize,
    /// How many of the frames behind the write position were written since
    /// the last reset (at most the capacity). A read from before that is
    /// silence whatever the buffer still holds, which is what lets a reset
    /// cost nothing: nothing is zeroed, the old frames just stop counting.
    valid_frames: usize,
}

impl FixedDelay {
    pub fn new(channels: usize, maximum_delay_frames: usize) -> Result<Self, FixedDelayError> {
        if !(1..=MAX_CHANNELS).contains(&channels) {
            return Err(FixedDelayError::InvalidChannels);
        }
        if maximum_delay_frames == 0 || maximum_delay_frames > MAX_DELAY_FRAMES {
            return Err(FixedDelayError::InvalidCapacity);
        }
        let capacity_frames = maximum_delay_frames + 1;
        Ok(Self {
            channels,
            capacity_frames,
            delay_frames: 0,
            buffer: vec![0.0; capacity_frames * channels],
            write_frame: 0,
            valid_frames: 0,
        })
    }

    pub fn delay_frames(&self) -> usize {
        self.delay_frames
    }

    pub fn set_delay_frames(&mut self, delay_frames: usize) -> Result<(), FixedDelayError> {
        if delay_frames >= self.capacity_frames {
            return Err(FixedDelayError::InvalidDelay);
        }
        if self.delay_frames != delay_frames {
            // A changed delay index must not reinterpret samples written for
            // the previous schedule as valid audio in the new generation.
            self.reset();
        }
        self.delay_frames = delay_frames;
        Ok(())
    }

    /// Forgets everything written: the next `delay` frames come out silent.
    /// Constant time, so it is safe to call on the audio thread.
    pub fn reset(&mut self) {
        self.valid_frames = 0;
    }

    /// Takes over what `other` has written (a live graph replacement carrying
    /// a feed's history to its successor). `other` is left holding this ring's
    /// old contents. Only rings of the same shape can swap; the delay stays
    /// this ring's own, so a changed delay reads the same history from another
    /// distance. Returns whether it swapped.
    pub fn adopt_history_from(&mut self, other: &mut FixedDelay) -> bool {
        if self.channels != other.channels || self.capacity_frames != other.capacity_frames {
            return false;
        }
        std::mem::swap(&mut self.buffer, &mut other.buffer);
        std::mem::swap(&mut self.write_frame, &mut other.write_frame);
        std::mem::swap(&mut self.valid_frames, &mut other.valid_frames);
        true
    }

    pub fn process(&mut self, block: &mut AudioBlock) -> Result<(), FixedDelayError> {
        if block.channels() != self.channels {
            return Err(FixedDelayError::ShapeMismatch);
        }
        let (channels, capacity, delay) = (self.channels, self.capacity_frames, self.delay_frames);
        let frames = block.frames();
        let start = self.write_frame;
        // The first frames of this block whose delayed sample was written
        // before the last reset (or never) come out silent.
        let silent = delay.saturating_sub(self.valid_frames).min(frames);
        // Channels are independent, so each planar channel runs through the
        // ring on its own; the ring keeps its interleaved layout.
        for (channel, samples) in block.samples.chunks_exact_mut(frames).enumerate() {
            let mut write = start;
            let mut read = (start + capacity - delay) % capacity;
            for (frame, sample) in samples.iter_mut().enumerate() {
                let input = if sample.is_finite() { *sample } else { 0.0 };
                let delayed = self.buffer[read * channels + channel];
                self.buffer[write * channels + channel] = input;
                *sample = if delay == 0 {
                    input
                } else if frame < silent {
                    0.0
                } else {
                    delayed
                };
                write = if write + 1 == capacity { 0 } else { write + 1 };
                read = if read + 1 == capacity { 0 } else { read + 1 };
            }
        }
        self.write_frame = (start + frames) % capacity;
        self.valid_frames = (self.valid_frames + frames).min(capacity);
        Ok(())
    }
}

/// Returns per-branch delay samples needed to align paths at their mixer.
/// This is a preparation-time calculation; the realtime callback receives the
/// resulting fixed delays from a separately prepared graph.
pub fn calculate_latency_compensation(
    path_latencies_samples: &[u64],
    sample_rate_hz: u32,
) -> Result<Vec<u64>, LatencyCompensationError> {
    if path_latencies_samples.is_empty() {
        return Err(LatencyCompensationError::Empty);
    }
    if !(8_000..=192_000).contains(&sample_rate_hz) {
        return Err(LatencyCompensationError::InvalidSampleRate);
    }
    let maximum = *path_latencies_samples.iter().max().unwrap();
    let minimum = *path_latencies_samples.iter().min().unwrap();
    let required = maximum - minimum;
    let maximum_allowed =
        (u64::from(sample_rate_hz) * u64::from(MAX_EXTRA_COMPENSATION_MS)).div_ceil(1_000);
    if required > maximum_allowed {
        return Err(LatencyCompensationError::OverBudget {
            required_samples: required,
            maximum_samples: maximum_allowed,
        });
    }
    Ok(path_latencies_samples
        .iter()
        .map(|latency| maximum - latency)
        .collect())
}
