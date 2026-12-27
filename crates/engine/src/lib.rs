//! Allocation-free audio-block primitives for the M02 realtime boundary.
//!
//! Construction and graph preparation happen off the callback thread. Once an
//! `AudioBlock` exists, the operations below reuse its storage and perform no
//! heap allocation, locking, I/O, or logging.

pub mod sidechain;

use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// The rate every route runs at; route inspection in the domain uses the same
/// value to turn milliseconds into samples.
pub const INTERNAL_SAMPLE_RATE_HZ: u32 = audiorouter_domain::GRAPH_SAMPLE_RATE_HZ;
/// Live band levels of a FIR Filter Hz node: power in dB for each of the 64
/// log-spaced profile bands (see `audiorouter_dsp::spectral`).
pub type SpectrumLevels = [f32; audiorouter_dsp::spectral::NOISE_PROFILE_BANDS];

/// Centre frequency of each spectrum band at the internal sample rate.
pub fn spectrum_band_frequencies_hz() -> SpectrumLevels {
    audiorouter_dsp::spectral::profile_band_frequencies_hz(INTERNAL_SAMPLE_RATE_HZ as f32)
}
pub const MIN_GRAPH_SAMPLE_RATE_HZ: u32 = 8_000;
pub const MAX_GRAPH_SAMPLE_RATE_HZ: u32 = 192_000;
pub const PROCESSING_QUANTUM_FRAMES: usize = 128;
pub const MAX_CHANNELS: usize = 2;
/// Maximum number of preallocated audio blocks owned by one queue or pool.
/// This bounds construction-time memory even when capacity originates at an
/// external control boundary.
pub const MAX_AUDIO_QUEUE_BLOCKS: usize = 2048;
pub const MAX_MIXER_INPUTS: usize = 8;
pub const MAX_FANOUT_BRANCHES: usize = 8;
/// Maximum processors in one chain between a source and a Mixer input.
pub const MAX_MIXER_INPUT_CHAIN_NODES: usize = 16;
pub const MAX_EXTRA_COMPENSATION_MS: u32 = 250;
pub const MAX_DELAY_FRAMES: usize = 48_000;
pub const MAX_DRIFT_CORRECTION_PPM: f64 = 999_999.0;
/// Maximum caller-owned rolling RMS window at the internal 48 kHz rate.
/// This matches the DSP meter's ten-second configurable upper bound.
pub const MAX_RMS_WINDOW_SAMPLES: usize = INTERNAL_SAMPLE_RATE_HZ as usize * 10;

mod alignment;
mod audio_file_source;
mod connected_mixers;
mod feed_delay;
mod latency_compensation;
pub mod refusal_reason;
pub use alignment::{
    alignment_latency_samples, AlignmentFacts, AlignmentRule, DEFAULT_ALIGNMENT_RULE,
};
pub use latency_compensation::{
    calculate_latency_compensation, FixedDelay, FixedDelayError, LatencyCompensationError,
};
mod soundboard;
pub use audio_file_source::{
    decode_audio_bytes, decode_audio_file, AudioFileDecodeError, AudioFileSource, DecodedAudio,
};
pub use soundboard::{
    soundboard_category_media_key, SlotMode, SoundboardSlot, SoundboardSource, MAX_SLOT_SOUNDS,
    SOUNDBOARD_SLOT_COUNT,
};

const PCM16_QUANTUM_SAMPLES: usize = MAX_CHANNELS * PROCESSING_QUANTUM_FRAMES;
pub const MAX_PCM16_PACKET_FRAMES: usize = 4_096;

#[derive(Debug, Eq, PartialEq)]
pub enum MeterError {
    InvalidCapacity,
}

/// Preallocated rolling RMS window. The window stores finite sample energy and
/// treats non-finite input as silence; pushing samples never allocates.
pub struct RmsWindow {
    samples: Vec<f32>,
    next: usize,
    len: usize,
    sum_squares: f64,
    /// How many stored samples have a non-zero square. The running sum is
    /// exactly zero when this is zero (DSP-4).
    nonzero: usize,
}

impl RmsWindow {
    pub fn new(capacity_samples: usize) -> Result<Self, MeterError> {
        if !(1..=MAX_RMS_WINDOW_SAMPLES).contains(&capacity_samples) {
            return Err(MeterError::InvalidCapacity);
        }
        Ok(Self {
            samples: vec![0.0; capacity_samples],
            next: 0,
            len: 0,
            sum_squares: 0.0,
            nonzero: 0,
        })
    }

    pub fn capacity(&self) -> usize {
        self.samples.len()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn push_block(&mut self, block: &AudioBlock) {
        for sample in &block.samples {
            let sample = if sample.is_finite() { *sample } else { 0.0 };
            if self.len == self.samples.len() {
                let old = self.samples[self.next];
                self.sum_squares -= f64::from(old) * f64::from(old);
                if old != 0.0 {
                    self.nonzero -= 1;
                }
            } else {
                self.len += 1;
            }
            self.samples[self.next] = sample;
            self.sum_squares += f64::from(sample) * f64::from(sample);
            if sample != 0.0 {
                self.nonzero += 1;
            }
            // Subtracting the oldest square leaves a rounding residue of either
            // sign. A window holding no energy has exactly zero sum, whatever
            // the residue says (a negative one made `sqrt` return NaN).
            if self.nonzero == 0 {
                self.sum_squares = 0.0;
            }
            self.next = (self.next + 1) % self.samples.len();
        }
    }

    pub fn rms(&self) -> f32 {
        if self.len == 0 {
            0.0
        } else {
            (self.sum_squares.max(0.0) / self.len as f64).sqrt() as f32
        }
    }

    pub fn reset(&mut self) {
        self.samples.fill(0.0);
        self.next = 0;
        self.len = 0;
        self.sum_squares = 0.0;
        self.nonzero = 0;
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum QueueError {
    InvalidCapacity,
    InvalidShape,
}

/// Fixed-capacity nonblocking queue for preallocated audio blocks. The queue
/// allocates its slots during construction; push/pop never wait or allocate.
pub struct AudioBlockQueue {
    blocks: crossbeam_queue::ArrayQueue<AudioBlock>,
    shape: Option<(usize, usize)>,
    overruns: AtomicU64,
    underruns: AtomicU64,
    invalid_blocks: AtomicU64,
}

/// Reusable pool of fixed-shape blocks. All backing allocations happen during
/// construction; a well-formed acquire/release cycle performs no allocation or
/// deallocation and is suitable for a future callback-owned buffer ring.
pub struct AudioBlockPool {
    blocks: crossbeam_queue::ArrayQueue<AudioBlock>,
    shape: (usize, usize),
}

/// A bounded producer/consumer ring whose blocks are recycled from a fixed
/// pool. The normal acquire-submit-receive-recycle cycle does not allocate or
/// deallocate; callers retain ownership when a boundary is full or empty.
pub struct AudioBlockRing {
    free: AudioBlockPool,
    ready: AudioBlockQueue,
    /// Blocks a producer had to skip because every block was in use.
    full_drops: AtomicU64,
}

impl AudioBlockRing {
    pub fn new(capacity: usize, channels: usize, frames: usize) -> Result<Self, QueueError> {
        Ok(Self {
            free: AudioBlockPool::new(capacity, channels, frames)?,
            ready: AudioBlockQueue::new_for_shape(capacity, channels, frames)?,
            full_drops: AtomicU64::new(0),
        })
    }

    /// Count one block a producer skipped because the ring was full (a
    /// heard gap at the consumer). Lock-free; safe on the audio path.
    pub fn record_full_drop(&self) {
        self.full_drops.fetch_add(1, Ordering::Relaxed);
    }

    /// Blocks skipped because the ring was full, since construction.
    pub fn full_drops(&self) -> u64 {
        self.full_drops.load(Ordering::Relaxed)
    }

    pub fn capacity(&self) -> usize {
        self.free.capacity()
    }

    pub fn channels(&self) -> usize {
        self.free.shape.0
    }

    pub fn frames(&self) -> usize {
        self.free.shape.1
    }

    pub fn available(&self) -> usize {
        self.free.available()
    }

    pub fn ready(&self) -> usize {
        self.ready.len()
    }

    pub fn try_acquire(&self) -> Option<AudioBlock> {
        self.free.try_acquire()
    }

    pub fn try_submit(&self, block: AudioBlock) -> Result<(), AudioBlock> {
        self.ready.try_push(block)
    }

    pub fn try_receive(&self) -> Option<AudioBlock> {
        self.ready.try_pop()
    }

    /// Receive only a block owned by the requested runtime generation.
    /// Stale blocks are recycled and never exposed to the caller.
    pub fn try_receive_generation(&self, generation: u64) -> Option<AudioBlock> {
        while let Some(block) = self.ready.try_pop() {
            if block.generation() == generation {
                return Some(block);
            }
            let _ = self.try_recycle(block);
        }
        None
    }

    pub fn try_recycle(&self, block: AudioBlock) -> Result<(), AudioBlock> {
        self.free.try_release(block)
    }

    /// Recycle every queued block, used by the control boundary when a new
    /// runtime generation is published. This never waits and restores the
    /// blocks to this ring's bounded pool instead of dropping their storage.
    pub fn recycle_all(&self) -> usize {
        let mut recycled = 0;
        while let Some(block) = self.ready.pop_for_drain() {
            if self.try_recycle(block).is_ok() {
                recycled += 1;
            }
        }
        recycled
    }

    pub fn overruns(&self) -> u64 {
        self.ready.overruns()
    }

    pub fn underruns(&self) -> u64 {
        self.ready.underruns()
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum VirtualBusBridgeError {
    InvalidGeneration,
}

/// Portable bridge boundary for a managed virtual bus. Render input is
/// bounded and is copied into a separate bounded capture ring. The bridge is
/// silent while inactive, rejects stale generations, and drops rather than
/// buffering without bound when the capture side has no free block.
pub struct VirtualBusBridge {
    render: AudioBlockRing,
    capture: AudioBlockRing,
    active: AtomicBool,
    generation: AtomicU64,
    activation_lock: AtomicBool,
    lease_deadline: AtomicU64,
    dropped: AtomicU64,
}

impl VirtualBusBridge {
    pub fn new(capacity: usize, channels: usize, frames: usize) -> Result<Self, QueueError> {
        Ok(Self {
            render: AudioBlockRing::new(capacity, channels, frames)?,
            capture: AudioBlockRing::new(capacity, channels, frames)?,
            active: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            activation_lock: AtomicBool::new(false),
            lease_deadline: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
        })
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Start a new ownership generation. Changing generations first discards
    /// all queued data so a replacement owner cannot receive stale frames.
    /// Activation is a control-plane operation; its narrow guard prevents two
    /// replacements from interleaving their drain/reactivate sequence. The
    /// realtime bridge methods never acquire this guard.
    pub fn activate(&self, generation: u64) -> Result<(), VirtualBusBridgeError> {
        if generation == 0 {
            return Err(VirtualBusBridgeError::InvalidGeneration);
        }
        self.acquire_activation_lock();
        let previous = self.generation.load(Ordering::Acquire);
        if generation <= previous {
            self.release_activation_lock();
            return Err(VirtualBusBridgeError::InvalidGeneration);
        }
        if self
            .generation
            .compare_exchange(previous, generation, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            self.release_activation_lock();
            return Err(VirtualBusBridgeError::InvalidGeneration);
        }
        self.active.store(false, Ordering::Release);
        self.lease_deadline.store(0, Ordering::Release);
        self.drain();
        self.active.store(true, Ordering::Release);
        self.release_activation_lock();
        Ok(())
    }

    /// Stop processing and clear both bounded rings. Clearing is the safe
    /// silence/recovery behavior for backend or owner loss.
    pub fn deactivate(&self) {
        self.acquire_activation_lock();
        self.active.store(false, Ordering::Release);
        self.lease_deadline.store(0, Ordering::Release);
        self.drain();
        self.release_activation_lock();
    }

    /// Renew the bridge lease using a caller-owned monotonic clock. A zero
    /// deadline disables expiry for this generation; native control code should
    /// normally provide a bounded future deadline. This method is control-side
    /// only and never runs on the audio callback.
    pub fn renew_lease(
        &self,
        generation: u64,
        deadline_tick: u64,
    ) -> Result<(), VirtualBusBridgeError> {
        self.acquire_activation_lock();
        let valid = self.is_active() && self.generation() == generation;
        if valid {
            self.lease_deadline.store(deadline_tick, Ordering::Release);
        }
        self.release_activation_lock();
        valid
            .then_some(())
            .ok_or(VirtualBusBridgeError::InvalidGeneration)
    }

    /// Expire a stale lease and clear both rings. The caller supplies the same
    /// monotonic tick domain used by `renew_lease`; expiry is deterministic in
    /// tests and does not read a clock or sleep on the realtime path.
    pub fn expire_if_stale(&self, generation: u64, now_tick: u64) -> bool {
        self.acquire_activation_lock();
        let stale = self.is_active()
            && self.generation() == generation
            && self.lease_deadline.load(Ordering::Acquire) != 0
            && now_tick >= self.lease_deadline.load(Ordering::Acquire);
        if stale {
            self.active.store(false, Ordering::Release);
            self.lease_deadline.store(0, Ordering::Release);
            self.drain();
        }
        self.release_activation_lock();
        stale
    }

    pub fn submit_render(&self, generation: u64, mut block: AudioBlock) -> Result<(), AudioBlock> {
        if !self.is_active() || self.generation() != generation {
            return Err(block);
        }
        block.generation = generation;
        self.render.try_submit(block)
    }

    /// Copy one processed block into the bounded render handoff without
    /// allocating or waiting. This is the callback-safe bridge entry used by
    /// [`AudioTap`]; the caller-owned block remains available to other taps.
    /// A full or unavailable handoff is dropped and counted rather than
    /// blocking the graph.
    pub fn submit_render_copy(&self, generation: u64, source: &AudioBlock) -> bool {
        if !self.is_active() || self.generation() != generation {
            return false;
        }
        let Some(mut block) = self.render.try_acquire() else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        if block.copy_from(source).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            let _ = self.render.try_recycle(block);
            return false;
        }
        block.generation = generation;
        if self.render.try_submit(block).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        true
    }

    /// Move as many render blocks as possible into the capture ring. The
    /// returned count is the number of captured blocks, not the number
    /// received from the producer; overflow is counted and recycled.
    pub fn process_once(&self) -> usize {
        if !self.is_active() {
            self.drain();
            return 0;
        }
        let mut processed = 0;
        while let Some(input) = self.render.try_receive() {
            let generation = self.generation();
            let Some(mut output) = self.capture.try_acquire() else {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                let _ = self.render.try_recycle(input);
                continue;
            };
            if output.copy_from(&input).is_err() {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                let _ = self.capture.try_recycle(output);
                let _ = self.render.try_recycle(input);
                continue;
            }
            output.sanitize_non_finite();
            if !self.owns_generation(generation) {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                let _ = self.capture.try_recycle(output);
                let _ = self.render.try_recycle(input);
                continue;
            }
            let _ = self.render.try_recycle(input);
            match self.capture.try_submit(output) {
                Ok(()) if self.owns_generation(generation) => processed += 1,
                Ok(()) => {
                    // Activation may have drained just before the submit. A
                    // post-submit check closes that window and removes the
                    // raced stale block before the new owner can consume it.
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                    self.drain_capture();
                }
                Err(output) => {
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                    let _ = self.capture.try_recycle(output);
                }
            }
        }
        processed
    }

    /// Fan out render blocks into caller-owned bounded destination rings.
    /// Each destination receives an independent copy when it has capacity;
    /// one slow destination cannot block the others or grow memory.
    pub fn fanout_once(&self, destinations: &[&AudioBlockRing]) -> usize {
        if !self.is_active() {
            self.drain();
            return 0;
        }
        let mut deliveries = 0;
        while let Some(input) = self.render.try_receive() {
            let generation = self.generation();
            let mut delivered = 0;
            for destination in destinations {
                if !self.owns_generation(generation) {
                    break;
                }
                let Some(mut output) = destination.try_acquire() else {
                    continue;
                };
                if output.copy_from(&input).is_err() {
                    let _ = destination.try_recycle(output);
                    continue;
                }
                output.sanitize_non_finite();
                match destination.try_submit(output) {
                    Ok(()) => {
                        delivered += 1;
                        deliveries += 1;
                    }
                    Err(output) => {
                        let _ = destination.try_recycle(output);
                    }
                }
            }
            if delivered == 0 {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            let _ = self.render.try_recycle(input);
        }
        deliveries
    }

    fn owns_generation(&self, generation: u64) -> bool {
        self.active.load(Ordering::Acquire) && self.generation.load(Ordering::Acquire) == generation
    }

    fn acquire_activation_lock(&self) {
        while self
            .activation_lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            std::hint::spin_loop();
        }
    }

    fn release_activation_lock(&self) {
        self.activation_lock.store(false, Ordering::Release);
    }

    pub fn try_receive_capture(&self) -> Option<AudioBlock> {
        if !self.is_active() {
            self.drain_capture();
            return None;
        }
        self.capture.try_receive_generation(self.generation())
    }

    /// Fill a caller-owned output block from the capture side. On underrun or
    /// inactive state the output is explicitly cleared to silence without an
    /// allocation; the boolean reports whether a queued block was delivered.
    pub fn receive_capture_into(&self, output: &mut AudioBlock) -> Result<bool, BlockError> {
        let Some(input) = self.try_receive_capture() else {
            output.clear();
            return Ok(false);
        };
        let result = output.copy_from(&input);
        let _ = self.capture.try_recycle(input);
        if result.is_err() {
            output.clear();
            return result.map(|()| true);
        }
        Ok(true)
    }

    pub fn try_recycle_capture(&self, block: AudioBlock) -> Result<(), AudioBlock> {
        self.capture.try_recycle(block)
    }

    fn drain(&self) {
        while let Some(block) = self.render.try_receive() {
            let _ = self.render.try_recycle(block);
        }
        self.drain_capture();
    }

    fn drain_capture(&self) {
        while let Some(block) = self.capture.try_receive() {
            let _ = self.capture.try_recycle(block);
        }
    }
}

impl AudioTap for VirtualBusBridge {
    fn on_processed_block(&self, _start_frame: u64, block: &AudioBlock) {
        let generation = self.generation();
        let _ = self.submit_render_copy(generation, block);
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum VirtualBusBridgeSetError {
    InvalidCapacity,
    MissingBus,
    CapacityReached,
    Queue(QueueError),
}

/// Control-plane collection of the bounded bridge instances used by managed
/// virtual buses. Stable bus IDs, rather than mutable registry positions, own
/// each bridge; the audio path receives an `Arc<VirtualBusBridge>` directly and
/// never touches this collection or its allocation-bearing operations.
pub struct VirtualBusBridgeSet {
    bridges: HashMap<audiorouter_domain::EntityId, Arc<VirtualBusBridge>>,
    capacity: usize,
    channels: usize,
    frames: usize,
}

impl VirtualBusBridgeSet {
    pub fn new(
        capacity: usize,
        channels: usize,
        frames: usize,
    ) -> Result<Self, VirtualBusBridgeSetError> {
        if !(1..=MAX_FANOUT_BRANCHES).contains(&capacity) {
            return Err(VirtualBusBridgeSetError::InvalidCapacity);
        }
        AudioBlockRing::new(1, channels, frames).map_err(VirtualBusBridgeSetError::Queue)?;
        Ok(Self {
            bridges: HashMap::with_capacity(capacity),
            capacity,
            channels,
            frames,
        })
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn get(&self, id: &audiorouter_domain::EntityId) -> Option<Arc<VirtualBusBridge>> {
        self.bridges.get(id).map(Arc::clone)
    }

    pub fn ensure(
        &mut self,
        id: audiorouter_domain::EntityId,
    ) -> Result<Arc<VirtualBusBridge>, VirtualBusBridgeSetError> {
        if let Some(bridge) = self.bridges.get(&id) {
            return Ok(Arc::clone(bridge));
        }
        if self.bridges.len() >= self.capacity {
            return Err(VirtualBusBridgeSetError::CapacityReached);
        }
        let bridge = Arc::new(
            VirtualBusBridge::new(self.capacity, self.channels, self.frames)
                .map_err(VirtualBusBridgeSetError::Queue)?,
        );
        self.bridges.insert(id, Arc::clone(&bridge));
        Ok(bridge)
    }

    pub fn remove(
        &mut self,
        id: &audiorouter_domain::EntityId,
    ) -> Result<(), VirtualBusBridgeSetError> {
        let bridge = self
            .bridges
            .remove(id)
            .ok_or(VirtualBusBridgeSetError::MissingBus)?;
        bridge.deactivate();
        Ok(())
    }

    /// Expire every stale bridge using the caller's monotonic tick domain.
    /// This is a bounded control/recovery sweep; it never reads a clock,
    /// waits, allocates, or runs on the realtime audio path.
    pub fn expire_stale_leases(&self, now_tick: u64) -> usize {
        self.expire_stale_lease_ids(now_tick).len()
    }

    /// Expire stale leases and return the stable bus IDs that were silenced.
    /// The caller uses these IDs for bounded control-plane observability;
    /// bridge expiry itself remains independent of the event system.
    pub fn expire_stale_lease_ids(&self, now_tick: u64) -> Vec<audiorouter_domain::EntityId> {
        self.bridges
            .iter()
            .filter_map(|(id, bridge)| {
                let generation = bridge.generation();
                bridge
                    .expire_if_stale(generation, now_tick)
                    .then(|| id.clone())
            })
            .collect()
    }
}

impl AudioBlockPool {
    pub fn new(capacity: usize, channels: usize, frames: usize) -> Result<Self, QueueError> {
        if !(1..=MAX_AUDIO_QUEUE_BLOCKS).contains(&capacity) {
            return Err(QueueError::InvalidCapacity);
        }
        if !(1..=MAX_CHANNELS).contains(&channels)
            || !(1..=PROCESSING_QUANTUM_FRAMES).contains(&frames)
        {
            return Err(QueueError::InvalidShape);
        }
        let blocks = crossbeam_queue::ArrayQueue::new(capacity);
        for _ in 0..capacity {
            blocks
                .push(AudioBlock::new(channels, frames).unwrap())
                .expect("new pool has capacity for every block");
        }
        Ok(Self {
            blocks,
            shape: (channels, frames),
        })
    }

    pub fn capacity(&self) -> usize {
        self.blocks.capacity()
    }

    pub fn available(&self) -> usize {
        self.blocks.len()
    }

    pub fn try_acquire(&self) -> Option<AudioBlock> {
        self.blocks.pop()
    }

    pub fn try_release(&self, block: AudioBlock) -> Result<(), AudioBlock> {
        if (block.channels(), block.frames()) != self.shape {
            return Err(block);
        }
        let mut block = block;
        block.clear();
        block.generation = 0;
        self.blocks.push(block)
    }
}

impl AudioBlockQueue {
    pub fn new(capacity: usize) -> Result<Self, QueueError> {
        if !(1..=MAX_AUDIO_QUEUE_BLOCKS).contains(&capacity) {
            return Err(QueueError::InvalidCapacity);
        }
        Ok(Self {
            blocks: crossbeam_queue::ArrayQueue::new(capacity),
            shape: None,
            overruns: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            invalid_blocks: AtomicU64::new(0),
        })
    }

    pub fn new_for_shape(
        capacity: usize,
        channels: usize,
        frames: usize,
    ) -> Result<Self, QueueError> {
        if !(1..=MAX_AUDIO_QUEUE_BLOCKS).contains(&capacity) {
            return Err(QueueError::InvalidCapacity);
        }
        if !(1..=MAX_CHANNELS).contains(&channels)
            || !(1..=PROCESSING_QUANTUM_FRAMES).contains(&frames)
        {
            return Err(QueueError::InvalidShape);
        }
        Ok(Self {
            blocks: crossbeam_queue::ArrayQueue::new(capacity),
            shape: Some((channels, frames)),
            overruns: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            invalid_blocks: AtomicU64::new(0),
        })
    }

    pub fn capacity(&self) -> usize {
        self.blocks.capacity()
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn overruns(&self) -> u64 {
        self.overruns.load(Ordering::Relaxed)
    }

    pub fn underruns(&self) -> u64 {
        self.underruns.load(Ordering::Relaxed)
    }

    pub fn invalid_blocks(&self) -> u64 {
        self.invalid_blocks.load(Ordering::Relaxed)
    }

    pub fn try_push(&self, block: AudioBlock) -> Result<(), AudioBlock> {
        if let Some((channels, frames)) = self.shape {
            if block.channels() != channels || block.frames() != frames {
                self.invalid_blocks.fetch_add(1, Ordering::Relaxed);
                return Err(block);
            }
        }
        match self.blocks.push(block) {
            Ok(()) => Ok(()),
            Err(block) => {
                self.overruns.fetch_add(1, Ordering::Relaxed);
                Err(block)
            }
        }
    }

    pub fn try_pop(&self) -> Option<AudioBlock> {
        match self.pop_for_drain() {
            Some(block) => Some(block),
            None => {
                self.underruns.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    /// Remove one queued block without changing consumer underrun metrics.
    /// Control-plane drains use this because reaching an empty queue is the
    /// expected termination condition, not an audio consumer failure.
    fn pop_for_drain(&self) -> Option<AudioBlock> {
        self.blocks.pop()
    }

    /// Discard all currently queued blocks, used during stop/reconnect so old
    /// audio is never replayed into a new runtime generation. This operation
    /// is nonblocking and does not count the intentional discard as an xrun.
    pub fn drain(&self) -> usize {
        let mut discarded = 0;
        while self.blocks.pop().is_some() {
            discarded += 1;
        }
        discarded
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockError {
    InvalidChannels,
    InvalidFrameCount,
    ShapeMismatch,
    InvalidSampleRate,
    InvalidDriftCorrection,
}

/// Fixed-capacity interleaved PCM16 staging for the engine quantum. The
/// adapter accepts partial packets and stops accepting input when one complete
/// block is ready; callers must drain that block before pushing more samples.
/// This makes packet accumulation bounded and allocation-free after creation.
#[derive(Debug)]
pub struct Pcm16QuantumAdapter {
    channels: usize,
    pending_frames: usize,
    pending: [i16; PCM16_QUANTUM_SAMPLES],
}

impl Pcm16QuantumAdapter {
    /// Create a staging adapter for one mono or stereo 128-frame quantum.
    pub fn new(channels: usize) -> Result<Self, BlockError> {
        if !(1..=MAX_CHANNELS).contains(&channels) {
            return Err(BlockError::InvalidChannels);
        }
        Ok(Self {
            channels,
            pending_frames: 0,
            pending: [0; PCM16_QUANTUM_SAMPLES],
        })
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn pending_frames(&self) -> usize {
        self.pending_frames
    }

    /// Copy as many complete interleaved frames as fit. The returned count is
    /// the number of source frames consumed; a zero return means the caller
    /// must first call `pop_into`.
    pub fn push_interleaved(&mut self, source: &[i16]) -> Result<usize, BlockError> {
        if source.len() % self.channels != 0 {
            return Err(BlockError::ShapeMismatch);
        }
        let available = PROCESSING_QUANTUM_FRAMES - self.pending_frames;
        let frames = (source.len() / self.channels).min(available);
        let sample_count = frames * self.channels;
        self.pending[self.pending_frames * self.channels..][..sample_count]
            .copy_from_slice(&source[..sample_count]);
        self.pending_frames += frames;
        Ok(frames)
    }

    /// Admit one complete bounded device packet. Packets larger than the
    /// supported period ceiling are rejected before any staging copy; callers
    /// may use `push_interleaved` for already validated chunks.
    pub fn push_packet(&mut self, source: &[i16]) -> Result<usize, BlockError> {
        if source.len() % self.channels != 0 {
            return Err(BlockError::ShapeMismatch);
        }
        let frames = source.len() / self.channels;
        if frames == 0 || frames > MAX_PCM16_PACKET_FRAMES {
            return Err(BlockError::InvalidFrameCount);
        }
        self.push_interleaved(source)
    }

    /// Decode one complete quantum into a preallocated planar engine block.
    /// A block is left queued until this succeeds, so a shape error cannot
    /// silently discard captured samples.
    pub fn pop_into(&mut self, destination: &mut AudioBlock) -> Result<bool, BlockError> {
        if destination.channels() != self.channels
            || destination.frames() != PROCESSING_QUANTUM_FRAMES
        {
            return Err(BlockError::ShapeMismatch);
        }
        if self.pending_frames < PROCESSING_QUANTUM_FRAMES {
            return Ok(false);
        }
        destination.copy_from_interleaved_pcm16(
            &self.pending[..self.channels * PROCESSING_QUANTUM_FRAMES],
        )?;
        self.pending_frames = 0;
        Ok(true)
    }
}

/// A preallocated planar float32 block. Samples are stored channel-major:
/// `channel * frames + frame`.
#[derive(Debug)]
pub struct AudioBlock {
    channels: usize,
    frames: usize,
    samples: Vec<f32>,
    generation: u64,
}

/// Realtime observer for a processed graph quantum.
///
/// Implementations must be allocation-free, nonblocking, non-panicking, and
/// free of I/O/logging. The callback receives a borrowed block and must copy
/// it only into caller-owned preallocated storage. This boundary lets a
/// platform adapter feed recording or metering without making the engine
/// depend on a file encoder.
pub trait AudioTap: Send + Sync {
    fn on_processed_block(&self, start_frame: u64, block: &AudioBlock);
}

/// A stable tap bound when a route starts, whose observer (for example a
/// file recorder) can be attached or removed while audio plays. The audio
/// thread does one wait-free load per block; with nothing attached the block
/// is dropped. Replaced observers are kept alive by the control side until a
/// later swap, so the audio thread never frees one.
#[derive(Default)]
pub struct SwitchableAudioTap {
    target: arc_swap::ArcSwapOption<SwitchableTapTarget>,
    retired: std::sync::Mutex<Vec<Arc<SwitchableTapTarget>>>,
}

pub struct SwitchableTapTarget(Arc<dyn AudioTap>);

impl SwitchableAudioTap {
    /// Attach (or with `None`, detach) the observer. Control thread only.
    pub fn set(&self, tap: Option<Arc<dyn AudioTap>>) {
        let previous = self
            .target
            .swap(tap.map(|tap| Arc::new(SwitchableTapTarget(tap))));
        let mut retired = self
            .retired
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(previous) = previous {
            retired.push(previous);
        }
        // Keep only observers a callback still holds, and drop the rest here on
        // the control thread. `on_processed_block` takes an owned reference for
        // the block, so a strong count of one means no callback can still reach
        // this target: dropping it now cannot run its destructor (and release
        // recorder buffers) on the audio thread. A target still in flight stays
        // quarantined until a later swap confirms it has been released.
        retired.retain(|target| Arc::strong_count(target) > 1);
    }

    pub fn is_attached(&self) -> bool {
        self.target.load().is_some()
    }
}

impl AudioTap for SwitchableAudioTap {
    fn on_processed_block(&self, start_frame: u64, block: &AudioBlock) {
        // Hold an owned reference for the whole callback (not just an arc-swap
        // hazard guard). That makes the target's strong count reflect every
        // in-flight callback, which is how `set` decides that a retired observer
        // is safe to free on the control thread instead of here.
        if let Some(target) = self.target.load_full() {
            target.0.on_processed_block(start_frame, block);
        }
    }
}

/// Allocation-free realtime tap that publishes each processed quantum into a
/// caller-owned bounded output ring. The ring is prepared off the callback;
/// a full destination drops that quantum and increments `dropped`.
pub struct AudioBlockRingTap {
    destination: Arc<AudioBlockRing>,
    dropped: AtomicU64,
}

impl AudioBlockRingTap {
    pub fn new(destination: Arc<AudioBlockRing>) -> Self {
        Self {
            destination,
            dropped: AtomicU64::new(0),
        }
    }

    pub fn destination(&self) -> Arc<AudioBlockRing> {
        Arc::clone(&self.destination)
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl AudioTap for AudioBlockRingTap {
    fn on_processed_block(&self, _start_frame: u64, source: &AudioBlock) {
        let Some(mut destination) = self.destination.try_acquire() else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        };
        if destination.copy_from(source).is_err() {
            let _ = self.destination.try_recycle(destination);
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if let Err(destination) = self.destination.try_submit(destination) {
            let _ = self.destination.try_recycle(destination);
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// A plugin stage prepared before graph publication.
///
/// Implementations must be allocation-free, nonblocking, non-panicking, and
/// free of I/O/logging in `process`. Worker-host implementations should use a
/// bounded preallocated handoff and fail closed when a worker result is late;
/// the realtime callback must never perform plugin IPC itself.
pub trait RealtimePluginProcessor: Send + Sync + std::fmt::Debug {
    fn process(&self, block: &mut AudioBlock);

    /// Explicit auxiliary-input entry point. A legacy single-stream adapter
    /// must fail closed here rather than process dry main or sum the key.
    fn process_with_sidechain(&self, main: &mut AudioBlock, _key: Option<&AudioBlock>) {
        main.clear();
    }

    /// Reset state at a stopped-stream or graph activation boundary. Returning
    /// false reports that the stage could not obtain its nonblocking ownership.
    fn reset(&self) -> bool {
        true
    }

    /// Best-effort worker health for diagnostics. This is a plain read of
    /// already-published state (never blocking, never crossing into plugin
    /// IPC), so a hand-built test double can safely rely on the default.
    fn health(&self) -> PluginWorkerHealth {
        PluginWorkerHealth::default()
    }

    /// Delay this plugin currently adds, in samples: quanta waiting in an
    /// asynchronous worker pipeline plus the plugin's own reported latency.
    /// A plain read of published state, never blocking.
    fn latency_samples(&self) -> u32 {
        0
    }

    /// The delay to line this plugin up by (GRAPH-10), which must not change
    /// while the route plays: a graph is compiled once, with this figure, and
    /// nothing recompiles when a live read moves. By default the live figure;
    /// an asynchronous worker pipeline answers with the plugin's own latency
    /// plus the depth it keeps when the worker answers in time, not the depth
    /// it has at the moment of the call (zero before the first quantum, deeper
    /// after a late answer).
    fn alignment_latency_samples(&self) -> u32 {
        self.latency_samples()
    }

    /// What this plugin's worker pipeline holds when the plugin itself is off
    /// or bypassed: the audio still goes through the same queue, so it arrives
    /// one quantum late on a run's first instance, with no plugin latency
    /// added. Zero for a stage that has no pipeline.
    fn alignment_pipeline_samples(&self) -> u32 {
        0
    }
}

/// Isolated-worker lifecycle state surfaced to diagnostics for a `plugin`
/// node. Mirrors `audiorouter_plugin_host::WorkerState` without creating a
/// dependency from this crate on the plugin-host crate (which itself depends
/// on this one for `RealtimePluginProcessor`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PluginWorkerState {
    /// No worker-host implementation has reported real state (e.g. a test
    /// double), or the node has no bound worker at all.
    #[default]
    Unknown,
    Stopped,
    Running,
    Failed,
    Quarantined,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PluginWorkerHealth {
    pub state: PluginWorkerState,
    pub failure_count: u32,
    /// Stable identity of the worker process/queue behind this stage. Two
    /// reads that report the same nonzero value are the same live worker;
    /// zero means the implementation cannot say (for example a test double).
    pub worker_id: u64,
}

/// Maximum number of independent realtime observers supported by one
/// processing boundary. Recorder nodes use one observer each; the bound
/// keeps fan-out work explicit and matches the global recorder limit.
pub const MAX_AUDIO_TAPS: usize = 8;
pub const MAX_RECORDER_NODE_ID_BYTES: usize = 256;

/// Prebuilt observer set for a realtime graph boundary. Construction and
/// membership changes happen off the callback; notification only iterates the
/// bounded shared taps.
pub struct AudioTapSet {
    taps: Vec<Arc<dyn AudioTap>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioTapSetError {
    Capacity,
}

impl AudioTapSet {
    pub fn new() -> Self {
        Self { taps: Vec::new() }
    }

    pub fn add<T: AudioTap + 'static>(&mut self, tap: T) -> Result<(), AudioTapSetError> {
        if self.taps.len() >= MAX_AUDIO_TAPS {
            return Err(AudioTapSetError::Capacity);
        }
        self.taps.push(Arc::new(tap));
        Ok(())
    }

    pub fn add_shared(&mut self, tap: Arc<dyn AudioTap>) -> Result<(), AudioTapSetError> {
        if self.taps.len() >= MAX_AUDIO_TAPS {
            return Err(AudioTapSetError::Capacity);
        }
        self.taps.push(tap);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.taps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.taps.is_empty()
    }

    /// Append another prebuilt set without rebuilding its membership. The
    /// caller remains responsible for the aggregate tap bound.
    pub fn append(&mut self, other: &AudioTapSet) -> Result<(), AudioTapSetError> {
        if self.taps.len().saturating_add(other.taps.len()) > MAX_AUDIO_TAPS {
            return Err(AudioTapSetError::Capacity);
        }
        self.taps.extend(other.taps.iter().cloned());
        Ok(())
    }

    fn notify(&self, start_frame: u64, block: &AudioBlock) {
        for tap in &self.taps {
            tap.on_processed_block(start_frame, block);
        }
    }
}

impl AudioTap for AudioTapSet {
    fn on_processed_block(&self, start_frame: u64, block: &AudioBlock) {
        self.notify(start_frame, block);
    }
}

impl Default for AudioTapSet {
    fn default() -> Self {
        Self::new()
    }
}

/// Control-plane binding between a validated recorder node and its realtime
/// observer. Bindings are built or replaced before publication; the callback
/// only receives the resulting [`AudioTapSet`].
pub struct RecorderTapBindings {
    bindings: Vec<RecorderTapBinding>,
}

struct RecorderTapBinding {
    node_id: String,
    generation: RuntimeGeneration,
    tap: Arc<dyn AudioTap>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecorderTapBindingError {
    InvalidNodeId,
    DuplicateNode,
    Capacity,
    StaleGeneration,
    UnattachedNode,
}

impl RecorderTapBindings {
    pub fn new() -> Self {
        Self {
            bindings: Vec::new(),
        }
    }

    pub fn add_shared(
        &mut self,
        node_id: &str,
        generation: RuntimeGeneration,
        tap: Arc<dyn AudioTap>,
    ) -> Result<(), RecorderTapBindingError> {
        if node_id.is_empty() || node_id.len() > MAX_RECORDER_NODE_ID_BYTES {
            return Err(RecorderTapBindingError::InvalidNodeId);
        }
        if self.bindings.len() >= MAX_AUDIO_TAPS {
            return Err(RecorderTapBindingError::Capacity);
        }
        if self
            .bindings
            .iter()
            .any(|binding| binding.node_id == node_id)
        {
            return Err(RecorderTapBindingError::DuplicateNode);
        }
        self.bindings.push(RecorderTapBinding {
            node_id: node_id.to_owned(),
            generation,
            tap,
        });
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    /// Prepare the immutable callback set for exactly the validated node IDs.
    /// A missing node or generation mismatch fails closed before publication.
    pub fn tap_set_for_generation(
        &self,
        generation: RuntimeGeneration,
        node_ids: &[&str],
    ) -> Result<AudioTapSet, RecorderTapBindingError> {
        if node_ids.len() > MAX_AUDIO_TAPS {
            return Err(RecorderTapBindingError::Capacity);
        }
        let mut taps = AudioTapSet::new();
        for node_id in node_ids {
            let binding = self
                .bindings
                .iter()
                .find(|binding| binding.node_id == *node_id)
                .ok_or(RecorderTapBindingError::UnattachedNode)?;
            if binding.generation != generation {
                return Err(RecorderTapBindingError::StaleGeneration);
            }
            taps.add_shared(binding.tap.clone())
                .map_err(|_| RecorderTapBindingError::Capacity)?;
        }
        Ok(taps)
    }
}

impl Default for RecorderTapBindings {
    fn default() -> Self {
        Self::new()
    }
}

/// Bounded per-frame gain transition for de-clicked parameter changes.
/// Construction and target changes occur off the callback thread; applying a
/// ramp only updates existing block samples and this small state object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GainRamp {
    current: f32,
    target: f32,
    step: f32,
    remaining_frames: usize,
}

/// Most inputs one prepared path can have, which is how much of a quantum's
/// mute snapshot is kept on the stack.
pub const MAX_PATH_INPUTS: usize = 64;

/// A latch that counts its own changes. The count is the whole state: odd
/// means muted, and every real change adds one. A reader that remembers the
/// count it last acted on therefore sees a mute that came and went between two
/// quanta, which comparing two on/off readings cannot.
#[derive(Debug, Default)]
pub struct MuteStamp(AtomicU64);

impl MuteStamp {
    /// Sets the latch; whether it changed. Only a change moves the count.
    pub fn set(&self, muted: bool) -> bool {
        let mut current = self.0.load(Ordering::Acquire);
        loop {
            if (current & 1 == 1) == muted {
                return false;
            }
            match self.0.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }

    pub fn is_muted(&self) -> bool {
        self.0.load(Ordering::Acquire) & 1 == 1
    }

    /// The change count; its lowest bit is the state.
    pub fn stamp(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }

    /// Takes `other`'s count as it is, so a replacement graph continues the
    /// count of the graph it replaces and a delay line that remembers a count
    /// still compares against the same sequence.
    pub fn adopt(&self, other: &MuteStamp) {
        self.0.store(other.stamp(), Ordering::Release);
    }
}

/// Process-local privacy gate. It silences blocks at a boundary and does not
/// alter Windows privacy permissions or other applications' microphone use.
#[derive(Debug, Default)]
pub struct PrivacyMute {
    latch: MuteStamp,
}

impl PrivacyMute {
    pub fn set_muted(&self, muted: bool) {
        self.latch.set(muted);
    }

    pub fn is_muted(&self) -> bool {
        self.latch.is_muted()
    }

    /// The latch's change count (see [`MuteStamp`]).
    pub fn stamp(&self) -> u64 {
        self.latch.stamp()
    }

    /// Continues `previous`'s count and state (a live graph replacement).
    pub(crate) fn adopt(&self, previous: &PrivacyMute) {
        self.latch.adopt(&previous.latch);
    }

    pub fn apply(&self, block: &mut AudioBlock) {
        if self.is_muted() {
            block.clear();
        }
    }
}

/// What the mutes and the privacy latch were at the start of one quantum,
/// read once so staging, the input chains, the shared chains, the delay lines
/// and the outputs all act on the same moment.
#[derive(Clone, Copy)]
pub(crate) struct QuantumMutes {
    inputs: [u64; MAX_PATH_INPUTS],
    count: usize,
    privacy: u64,
}

impl QuantumMutes {
    pub(crate) fn take(stamps: &[Arc<MuteStamp>], privacy: &PrivacyMute) -> Self {
        let mut inputs = [0; MAX_PATH_INPUTS];
        let count = stamps.len().min(MAX_PATH_INPUTS);
        for (slot, stamp) in inputs.iter_mut().zip(stamps) {
            *slot = stamp.stamp();
        }
        Self {
            inputs,
            count,
            privacy: privacy.stamp(),
        }
    }

    pub(crate) fn input_muted(&self, index: usize) -> bool {
        self.input_stamp(index) & 1 == 1
    }

    pub(crate) fn input_stamp(&self, index: usize) -> u64 {
        if index < self.count {
            self.inputs[index]
        } else {
            0
        }
    }

    pub(crate) fn privacy_muted(&self) -> bool {
        self.privacy & 1 == 1
    }

    pub(crate) fn privacy_stamp(&self) -> u64 {
        self.privacy
    }
}

impl GainRamp {
    pub fn new(initial: f32) -> Self {
        let initial = if initial.is_finite() { initial } else { 0.0 };
        Self {
            current: initial,
            target: initial,
            step: 0.0,
            remaining_frames: 0,
        }
    }

    pub fn current(&self) -> f32 {
        self.current
    }

    /// Set a finite target and transition over at most `ramp_frames` frames.
    /// A zero-length ramp changes the gain immediately.
    pub fn set_target(&mut self, target: f32, ramp_frames: usize) {
        let target = if target.is_finite() { target } else { 0.0 };
        self.target = target;
        if ramp_frames == 0 {
            self.current = target;
            self.step = 0.0;
            self.remaining_frames = 0;
        } else {
            self.step = (target - self.current) / ramp_frames as f32;
            self.remaining_frames = ramp_frames;
        }
    }

    /// Apply the current ramp to every channel of a block without allocating.
    pub fn apply(&mut self, block: &mut AudioBlock) {
        let frames = block.frames;
        if self.remaining_frames == 0 {
            // Steady gain: one multiply per sample over the whole block.
            let gain = self.current;
            for sample in &mut block.samples {
                *sample *= gain;
            }
            return;
        }
        // Advance the ramp once per frame, exactly as before, then apply the
        // per-frame gains channel by channel. `AudioBlock::new` bounds
        // `frames` by the quantum, so the stack array always suffices.
        debug_assert!(frames <= PROCESSING_QUANTUM_FRAMES);
        let mut gains = [0.0_f32; PROCESSING_QUANTUM_FRAMES];
        for gain in gains.iter_mut().take(frames) {
            if self.remaining_frames > 0 {
                self.current += self.step;
                self.remaining_frames -= 1;
                if self.remaining_frames == 0 {
                    self.current = self.target;
                    self.step = 0.0;
                }
            }
            *gain = self.current;
        }
        for samples in block.samples.chunks_exact_mut(frames) {
            for (sample, gain) in samples.iter_mut().zip(&gains) {
                *sample *= *gain;
            }
        }
    }
}

// The planar kernels below handle mono and stereo blocks only; a larger
// channel limit must add its own kernels.
const _: () = assert!(MAX_CHANNELS == 2);

/// One mapped sample from a mono source. The sum starts at +0.0, like the
/// original per-sample accumulator, so a -0.0 product still maps to +0.0.
#[inline(always)]
fn mapped_mono(a: f32, coefficient: f32) -> f32 {
    let mut value = 0.0;
    value += a * coefficient;
    value
}

/// One mapped sample from a stereo source through a two-coefficient row,
/// summed in source-channel order from +0.0.
#[inline(always)]
fn mapped_stereo(a: f32, b: f32, row: &[f32]) -> f32 {
    let mut value = 0.0;
    value += a * row[0];
    value += b * row[1];
    value
}

impl AudioBlock {
    /// Allocate a block during preparation, before entering the realtime path.
    pub fn new(channels: usize, frames: usize) -> Result<Self, BlockError> {
        if !(1..=MAX_CHANNELS).contains(&channels) {
            return Err(BlockError::InvalidChannels);
        }
        if !(1..=PROCESSING_QUANTUM_FRAMES).contains(&frames) {
            return Err(BlockError::InvalidFrameCount);
        }
        Ok(Self {
            channels,
            frames,
            samples: vec![0.0; channels * frames],
            generation: 0,
        })
    }

    /// Runtime ownership tag copied with the block through prepared rings.
    /// Zero means that no scheduler generation has claimed the block.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn channel(&self, channel: usize) -> Option<&[f32]> {
        (channel < self.channels).then(|| {
            let start = channel * self.frames;
            &self.samples[start..start + self.frames]
        })
    }

    pub fn channel_mut(&mut self, channel: usize) -> Option<&mut [f32]> {
        (channel < self.channels).then(|| {
            let start = channel * self.frames;
            &mut self.samples[start..start + self.frames]
        })
    }

    /// Borrow both planar stereo channels without aliasing. This is used by
    /// linked dynamics processors so one detector can drive both channels.
    pub fn channels_mut_pair(&mut self) -> Option<(&mut [f32], &mut [f32])> {
        if self.channels != 2 {
            return None;
        }
        let (left, right) = self.samples.split_at_mut(self.frames);
        Some((left, right))
    }

    /// Clear the existing storage without allocating.
    pub fn clear(&mut self) {
        self.samples.fill(0.0);
    }

    /// Copy a same-shaped block without allocating.
    pub fn copy_from(&mut self, source: &Self) -> Result<(), BlockError> {
        if self.channels != source.channels || self.frames != source.frames {
            return Err(BlockError::ShapeMismatch);
        }
        self.samples.copy_from_slice(&source.samples);
        self.generation = source.generation;
        Ok(())
    }

    /// Copy interleaved `f32` samples into this planar block without
    /// allocating. The source must contain exactly one complete block.
    pub fn copy_from_interleaved(&mut self, source: &[f32]) -> Result<(), BlockError> {
        if source.len() != self.channels * self.frames {
            return Err(BlockError::ShapeMismatch);
        }
        let channels = self.channels;
        for (channel, planar) in self.samples.chunks_exact_mut(self.frames).enumerate() {
            for (sample, interleaved) in planar
                .iter_mut()
                .zip(source.iter().skip(channel).step_by(channels))
            {
                *sample = *interleaved;
            }
        }
        Ok(())
    }

    /// Decode one complete interleaved signed-16-bit PCM block into planar
    /// float32 samples without allocating. PCM16 uses the conventional
    /// symmetric engine scale: -32768 maps to -1.0 and 32767 maps just below
    /// 1.0. The source must contain exactly one complete block.
    pub fn copy_from_interleaved_pcm16(&mut self, source: &[i16]) -> Result<(), BlockError> {
        if source.len() != self.channels * self.frames {
            return Err(BlockError::ShapeMismatch);
        }
        let channels = self.channels;
        for (channel, planar) in self.samples.chunks_exact_mut(self.frames).enumerate() {
            for (sample, interleaved) in planar
                .iter_mut()
                .zip(source.iter().skip(channel).step_by(channels))
            {
                *sample = f32::from(*interleaved) / 32_768.0;
            }
        }
        Ok(())
    }

    /// Copy this planar block into an interleaved `f32` destination without
    /// allocating. The destination must contain exactly one complete block.
    pub fn copy_to_interleaved(&self, destination: &mut [f32]) -> Result<(), BlockError> {
        if destination.len() != self.channels * self.frames {
            return Err(BlockError::ShapeMismatch);
        }
        for (channel, planar) in self.samples.chunks_exact(self.frames).enumerate() {
            for (interleaved, sample) in destination
                .iter_mut()
                .skip(channel)
                .step_by(self.channels)
                .zip(planar)
            {
                *interleaved = *sample;
            }
        }
        Ok(())
    }

    /// Encode one complete planar float32 block as interleaved signed-16-bit
    /// PCM without allocating. Non-finite values become silence and finite
    /// values are clamped to the PCM16 range before rounding.
    pub fn copy_to_interleaved_pcm16(&self, destination: &mut [i16]) -> Result<(), BlockError> {
        if destination.len() != self.channels * self.frames {
            return Err(BlockError::ShapeMismatch);
        }
        for (channel, planar) in self.samples.chunks_exact(self.frames).enumerate() {
            for (sample, &value) in destination
                .iter_mut()
                .skip(channel)
                .step_by(self.channels)
                .zip(planar)
            {
                let scaled = if value.is_finite() {
                    (value.clamp(-1.0, 1.0) * 32_768.0).round()
                } else {
                    0.0
                };
                *sample = (scaled as i32).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            }
        }
        Ok(())
    }

    /// Apply a constant gain without allocating. Non-finite gain is treated as
    /// zero so invalid control input cannot inject NaN/Inf into the graph.
    pub fn apply_gain(&mut self, gain: f32) {
        let gain = if gain.is_finite() { gain } else { 0.0 };
        for sample in &mut self.samples {
            *sample *= gain;
        }
    }

    /// Apply a same-channel destination-major matrix in place without
    /// allocating.
    pub fn apply_channel_matrix(&mut self, matrix: &[f32]) -> Result<(), BlockError> {
        if matrix.len() != self.channels * self.channels {
            return Err(BlockError::ShapeMismatch);
        }
        if self.channels == 1 {
            let coefficient = matrix[0];
            for sample in &mut self.samples {
                *sample = mapped_mono(*sample, coefficient);
            }
            return Ok(());
        }
        // Stereo: the only other shape (`MAX_CHANNELS` is 2, checked above
        // `mapped_mono`). Both inputs are read before either is replaced.
        let (left, right) = self.samples.split_at_mut(self.frames);
        let (left_row, right_row) = matrix.split_at(2);
        for (left, right) in left.iter_mut().zip(right.iter_mut()) {
            let (a, b) = (*left, *right);
            *left = mapped_stereo(a, b, left_row);
            *right = mapped_stereo(a, b, right_row);
        }
        Ok(())
    }

    /// Add a same-shaped source block into this block without allocating.
    pub fn mix_from(&mut self, source: &Self, gain: f32) -> Result<(), BlockError> {
        if self.channels != source.channels || self.frames != source.frames {
            return Err(BlockError::ShapeMismatch);
        }
        let gain = if gain.is_finite() { gain } else { 0.0 };
        for (destination, source) in self.samples.iter_mut().zip(&source.samples) {
            *destination += *source * gain;
        }
        Ok(())
    }

    /// Apply an explicit source-channel-to-destination-channel matrix without
    /// allocating. Matrix order is destination-major: `dst * source_channels
    /// + src`. This keeps mono/stereo conversion visible in the compiled graph.
    pub fn map_from(&mut self, source: &Self, matrix: &[f32]) -> Result<(), BlockError> {
        if self.frames != source.frames
            || matrix.len() != self.channels.saturating_mul(source.channels)
        {
            return Err(BlockError::ShapeMismatch);
        }
        self.for_each_mapped(
            source,
            matrix,
            |coefficient| coefficient,
            |sample, value| {
                *sample = value;
            },
        );
        Ok(())
    }

    /// Accumulate a source block through an explicit destination-major channel
    /// matrix. This is the primitive used by fan-out and explicit mixer inputs;
    /// it preserves the destination's existing samples and allocates nothing.
    pub fn mix_mapped_from(&mut self, source: &Self, matrix: &[f32]) -> Result<(), BlockError> {
        if self.frames != source.frames
            || matrix.len() != self.channels.saturating_mul(source.channels)
        {
            return Err(BlockError::ShapeMismatch);
        }
        self.for_each_mapped(
            source,
            matrix,
            |coefficient| {
                if coefficient.is_finite() {
                    coefficient
                } else {
                    0.0
                }
            },
            |sample, value| *sample += value,
        );
        Ok(())
    }

    /// Shared kernel of `map_from` and `mix_mapped_from`: for every
    /// destination sample, sum the source channels through that destination's
    /// matrix row (after `coefficient`) and hand the sum to `write`. The
    /// caller has checked equal frame counts and the matrix length; channel
    /// slices are borrowed once per destination channel, and the per-sample
    /// sum keeps the original operation order.
    #[inline(always)]
    fn for_each_mapped(
        &mut self,
        source: &Self,
        matrix: &[f32],
        coefficient: impl Fn(f32) -> f32,
        mut write: impl FnMut(&mut f32, f32),
    ) {
        let frames = self.frames;
        let rows = matrix.chunks_exact(source.channels);
        if source.channels == 1 {
            for (destination, row) in self.samples.chunks_exact_mut(frames).zip(rows) {
                let gain = coefficient(row[0]);
                for (sample, &a) in destination.iter_mut().zip(&source.samples) {
                    write(sample, mapped_mono(a, gain));
                }
            }
            return;
        }
        // Stereo source (`MAX_CHANNELS` is 2).
        let (left, right) = source.samples.split_at(frames);
        for (destination, row) in self.samples.chunks_exact_mut(frames).zip(rows) {
            let row = [coefficient(row[0]), coefficient(row[1])];
            for ((sample, &a), &b) in destination.iter_mut().zip(left).zip(right) {
                write(sample, mapped_stereo(a, b, &row));
            }
        }
    }

    /// Linearly resample a same-channel source into this preallocated block.
    /// This is a bounded format-conversion primitive; clock-drift correction
    /// and cross-block phase management belong to the later stream scheduler.
    pub fn resample_linear_from(
        &mut self,
        source: &Self,
        input_rate_hz: u32,
        output_rate_hz: u32,
    ) -> Result<(), BlockError> {
        if input_rate_hz == 0 || output_rate_hz == 0 {
            return Err(BlockError::InvalidSampleRate);
        }
        self.resample_linear_with_ratio(source, input_rate_hz as f64 / output_rate_hz as f64)
    }

    /// Resample with a caller-supplied bounded ratio adjustment. The ratio is
    /// intended for a prepared drift controller; callers retain ownership of
    /// cross-block buffering and must provide a finite positive value.
    pub fn resample_linear_with_ratio(
        &mut self,
        source: &Self,
        ratio: f64,
    ) -> Result<(), BlockError> {
        if self.channels != source.channels {
            return Err(BlockError::ShapeMismatch);
        }
        if !ratio.is_finite() || ratio <= 0.0 {
            return Err(BlockError::InvalidSampleRate);
        }
        if source.frames == 0 {
            return Err(BlockError::InvalidFrameCount);
        }
        for (destination, input) in self
            .samples
            .chunks_exact_mut(self.frames)
            .zip(source.samples.chunks_exact(source.frames))
        {
            for (frame, sample) in destination.iter_mut().enumerate() {
                let position = frame as f64 * ratio;
                let lower = position.floor() as usize;
                let lower = lower.min(source.frames - 1);
                let upper = (lower + 1).min(source.frames - 1);
                let fraction = (position - lower as f64) as f32;
                let lower_sample = if input[lower].is_finite() {
                    input[lower]
                } else {
                    0.0
                };
                let upper_sample = if input[upper].is_finite() {
                    input[upper]
                } else {
                    0.0
                };
                *sample = lower_sample + (upper_sample - lower_sample) * fraction;
            }
        }
        Ok(())
    }

    /// Replace non-finite samples with silence and return the number repaired.
    pub fn sanitize_non_finite(&mut self) -> usize {
        let mut repaired = 0;
        for sample in &mut self.samples {
            if !sample.is_finite() {
                *sample = 0.0;
                repaired += 1;
            }
        }
        repaired
    }

    pub fn all_finite(&self) -> bool {
        self.samples.iter().all(|sample| sample.is_finite())
    }

    /// Clamp finite samples to the interleaved output boundary [-1, 1] and
    /// return the number clipped. Non-finite values are first converted to
    /// silence and are not counted as over-range clipping.
    pub fn clamp_unit(&mut self) -> usize {
        let mut clipped = 0;
        for sample in &mut self.samples {
            if !sample.is_finite() {
                *sample = 0.0;
            } else if *sample > 1.0 {
                *sample = 1.0;
                clipped += 1;
            } else if *sample < -1.0 {
                *sample = -1.0;
                clipped += 1;
            }
        }
        clipped
    }

    /// Return the largest absolute finite sample, or zero for an empty
    /// conceptual block. This is a bounded meter primitive with no allocation.
    pub fn peak_abs(&self) -> f32 {
        self.samples
            .iter()
            .filter(|sample| sample.is_finite())
            .map(|sample| sample.abs())
            .fold(0.0, f32::max)
    }

    pub fn channel_peak_abs(&self, channel: usize) -> Option<f32> {
        self.channel(channel).map(|samples| {
            samples
                .iter()
                .filter(|sample| sample.is_finite())
                .map(|sample| sample.abs())
                .fold(0.0, f32::max)
        })
    }

    /// Return RMS over finite samples. Invalid samples are excluded so a bad
    /// value cannot poison the meter; sanitization remains a separate policy.
    pub fn channel_rms(&self, channel: usize) -> Option<f32> {
        self.channel(channel).map(|samples| {
            let (sum, count) = samples
                .iter()
                .filter(|sample| sample.is_finite())
                .fold((0.0_f64, 0usize), |(sum, count), sample| {
                    (sum + f64::from(*sample) * f64::from(*sample), count + 1)
                });
            if count == 0 {
                0.0
            } else {
                (sum / count as f64).sqrt() as f32
            }
        })
    }

    pub fn rms(&self) -> f32 {
        let (sum, count) = self
            .samples
            .iter()
            .filter(|sample| sample.is_finite())
            .fold((0.0_f64, 0usize), |(sum, count), sample| {
                (sum + f64::from(*sample) * f64::from(*sample), count + 1)
            });
        if count == 0 {
            0.0
        } else {
            (sum / count as f64).sqrt() as f32
        }
    }
}

/// Preallocated streaming linear resampler for mismatched device clocks.
/// Samples are retained across calls so packet/quantum boundaries do not
/// reset interpolation phase. The caller owns the xrun policy when the FIFO
/// cannot accept a complete source block or produce a complete destination
/// block.
pub struct StreamingResampler {
    channels: usize,
    capacity_frames: usize,
    fifo: Vec<f32>,
    read_frames: usize,
    queued_frames: usize,
    phase: f64,
}

impl StreamingResampler {
    pub fn new(channels: usize, capacity_frames: usize) -> Result<Self, BlockError> {
        if !(1..=MAX_CHANNELS).contains(&channels) {
            return Err(BlockError::InvalidChannels);
        }
        if !(1..=MAX_DELAY_FRAMES).contains(&capacity_frames) {
            return Err(BlockError::InvalidFrameCount);
        }
        Ok(Self {
            channels,
            capacity_frames,
            fifo: vec![0.0; channels * capacity_frames],
            read_frames: 0,
            queued_frames: 0,
            phase: 0.0,
        })
    }

    pub fn queued_frames(&self) -> usize {
        self.queued_frames
    }

    pub fn reset(&mut self) {
        self.read_frames = 0;
        self.queued_frames = 0;
        self.phase = 0.0;
    }

    /// Append a source block without allocating. Returns the number of frames
    /// accepted; zero is an explicit bounded-overflow signal and leaves the
    /// FIFO unchanged rather than partially admitting the source block.
    pub fn push(&mut self, source: &AudioBlock) -> Result<usize, BlockError> {
        if source.channels != self.channels {
            return Err(BlockError::ShapeMismatch);
        }
        let available = self.capacity_frames - self.queued_frames;
        if source.frames > available {
            return Ok(0);
        }
        let accepted = source.frames;
        let start = self.read_frames + self.queued_frames;
        for (plane, source_channel) in self
            .fifo
            .chunks_exact_mut(self.capacity_frames)
            .zip(source.samples.chunks_exact(source.frames))
        {
            plane[start..start + accepted].copy_from_slice(source_channel);
        }
        self.queued_frames += accepted;
        Ok(accepted)
    }

    /// Produce one destination block when enough source samples are queued.
    /// The destination is cleared when a complete block is unavailable, and
    /// the returned zero makes the bounded underflow explicit. An incomplete
    /// block never advances FIFO ownership or interpolation phase.
    pub fn process(
        &mut self,
        destination: &mut AudioBlock,
        ratio: f64,
    ) -> Result<usize, BlockError> {
        if destination.channels != self.channels {
            return Err(BlockError::ShapeMismatch);
        }
        if !ratio.is_finite() || ratio <= 0.0 {
            return Err(BlockError::InvalidSampleRate);
        }
        destination.clear();
        let queued = self.read_frames..self.read_frames + self.queued_frames;
        let mut produced = 0;
        // Every channel interpolates at the same positions, so each one runs
        // its own pass and stops at the same frame.
        for (plane, output) in self
            .fifo
            .chunks_exact(self.capacity_frames)
            .zip(destination.samples.chunks_exact_mut(destination.frames))
        {
            let Some(input) = plane.get(queued.clone()) else {
                return Err(BlockError::InvalidFrameCount);
            };
            produced = 0;
            for (frame, sample) in output.iter_mut().enumerate() {
                let position = self.phase + frame as f64 * ratio;
                let lower = position.floor() as usize;
                if lower + 1 >= input.len() {
                    break;
                }
                let fraction = (position - lower as f64) as f32;
                let first = input[lower];
                let second = input[lower + 1];
                let first = if first.is_finite() { first } else { 0.0 };
                let second = if second.is_finite() { second } else { 0.0 };
                *sample = first + (second - first) * fraction;
                produced += 1;
            }
        }
        if produced != destination.frames {
            return Ok(0);
        }
        if produced != 0 {
            self.phase += produced as f64 * ratio;
            let consumed = (self.phase.floor() as usize).min(self.queued_frames.saturating_sub(1));
            if consumed != 0 {
                for channel in 0..self.channels {
                    let base = channel * self.capacity_frames;
                    self.fifo.copy_within(
                        base + self.read_frames + consumed
                            ..base + self.read_frames + self.queued_frames,
                        base + self.read_frames,
                    );
                }
                self.read_frames = 0;
                self.queued_frames -= consumed;
                self.phase -= consumed as f64;
            }
        }
        Ok(produced)
    }
}

/// Fixed-quantum worker adapter for the prepared built-in DSP chain. Planar
/// engine blocks are copied through construction-time interleaved scratch;
/// `process` performs no allocation and rejects shape changes explicitly.
pub struct VoiceChainBlockProcessor {
    chain: audiorouter_dsp::VoiceChain,
    scratch: Vec<f32>,
    channels: usize,
    frames: usize,
}

impl VoiceChainBlockProcessor {
    pub fn new(
        config: audiorouter_dsp::VoiceChainConfig,
        channels: usize,
        frames: usize,
    ) -> Result<Self, audiorouter_dsp::VoiceChainError> {
        let chain = audiorouter_dsp::VoiceChain::new(config, channels)?;
        Ok(Self {
            chain,
            scratch: vec![0.0; channels.saturating_mul(frames)],
            channels,
            frames,
        })
    }

    pub fn process(&mut self, block: &mut AudioBlock) -> Result<(), BlockError> {
        if block.channels() != self.channels || block.frames() != self.frames {
            return Err(BlockError::ShapeMismatch);
        }
        block.copy_to_interleaved(&mut self.scratch)?;
        self.chain.process_interleaved(&mut self.scratch);
        block.copy_from_interleaved(&self.scratch)
    }

    pub fn meter(&self) -> audiorouter_dsp::MeterSnapshot {
        self.chain.meter()
    }

    pub fn reset(&mut self) {
        self.chain.reset();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuntimeGeneration(u64);

impl RuntimeGeneration {
    pub fn new(value: u64) -> Self {
        Self(value)
    }

    pub fn value(self) -> u64 {
        self.0
    }
}

/// Maximum number of mono/stereo buses that a graph-owned worker boundary may
/// stage in one direction. The plugin-host wire contract uses the same
/// bounded shape, but the engine deliberately owns its own type so the
/// realtime graph does not depend on worker implementation details.
pub const MAX_RUNTIME_AUDIO_BUSES: usize = 4;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeBusLayoutError {
    MissingMainBus,
    TooManyBuses,
    InvalidChannels,
    AggregateChannelLimit,
    InvalidGeneration,
}

/// A prepared, immutable bus shape owned by one runtime generation.
/// Construction and replacement happen on the control thread; processing only
/// inspects the already-validated vectors supplied by the caller.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeBusLayout {
    input_channels: Vec<usize>,
    output_channels: Vec<usize>,
}

impl RuntimeBusLayout {
    pub fn new(
        input_channels: Vec<usize>,
        output_channels: Vec<usize>,
    ) -> Result<Self, RuntimeBusLayoutError> {
        if input_channels.is_empty() || output_channels.is_empty() {
            return Err(RuntimeBusLayoutError::MissingMainBus);
        }
        if input_channels.len() > MAX_RUNTIME_AUDIO_BUSES
            || output_channels.len() > MAX_RUNTIME_AUDIO_BUSES
        {
            return Err(RuntimeBusLayoutError::TooManyBuses);
        }
        if input_channels
            .iter()
            .chain(&output_channels)
            .any(|channels| !(*channels == 1 || *channels == MAX_CHANNELS))
        {
            return Err(RuntimeBusLayoutError::InvalidChannels);
        }
        if input_channels.iter().sum::<usize>() > MAX_RUNTIME_AUDIO_BUSES * MAX_CHANNELS
            || output_channels.iter().sum::<usize>() > MAX_RUNTIME_AUDIO_BUSES * MAX_CHANNELS
        {
            return Err(RuntimeBusLayoutError::AggregateChannelLimit);
        }
        Ok(Self {
            input_channels,
            output_channels,
        })
    }

    pub fn input_channels(&self) -> &[usize] {
        &self.input_channels
    }

    pub fn output_channels(&self) -> &[usize] {
        &self.output_channels
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeBusProcessOutcome {
    Processed,
    SilencedMissingInput,
    SilencedWorkerResult,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeBusProcessError {
    InputBusCount,
    OutputBusCount,
    BlockShape,
    WorkerOutputBusCount,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeBusSchedulerError {
    InvalidCapacity,
    InputBusCount,
    OutputBusCount,
    BlockShape,
    InputQueueFull,
    OutputQueueFull,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuntimeBusQuantumIdentity {
    pub sequence: u64,
    pub deadline_tick: u64,
    pub frame_count: usize,
}

impl RuntimeBusQuantumIdentity {
    pub fn new(
        sequence: u64,
        deadline_tick: u64,
        frame_count: usize,
    ) -> Result<Self, RuntimeBusProcessError> {
        if sequence == 0 || deadline_tick == 0 || frame_count == 0 {
            return Err(RuntimeBusProcessError::BlockShape);
        }
        Ok(Self {
            sequence,
            deadline_tick,
            frame_count,
        })
    }

    fn is_valid(self) -> bool {
        self.sequence != 0 && self.deadline_tick != 0 && self.frame_count != 0
    }
}

struct RuntimeBusQuantum {
    generation: RuntimeGeneration,
    identity: RuntimeBusQuantumIdentity,
    blocks: Vec<AudioBlock>,
}

impl RuntimeBusQuantum {
    fn new(channels: &[usize], frames: usize) -> Result<Self, RuntimeBusSchedulerError> {
        let blocks = channels
            .iter()
            .map(|channels| AudioBlock::new(*channels, frames))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| RuntimeBusSchedulerError::BlockShape)?;
        Ok(Self {
            generation: RuntimeGeneration::new(0),
            identity: RuntimeBusQuantumIdentity {
                sequence: 0,
                deadline_tick: 0,
                frame_count: 0,
            },
            blocks,
        })
    }

    fn reset(&mut self, generation: RuntimeGeneration, identity: RuntimeBusQuantumIdentity) {
        self.generation = generation;
        self.identity = identity;
    }
}

/// Fixed-capacity, nonblocking staging between a graph callback and a worker
/// owner. All bus quantum storage and queue slots are allocated at
/// construction. Submission, handoff, and result publication only copy into
/// caller-owned blocks; they never wait, allocate, or partially publish a
/// multi-bus quantum.
pub struct RuntimeBusScheduler {
    input_layout: RuntimeBusLayout,
    output_layout: RuntimeBusLayout,
    frames: usize,
    input_free: crossbeam_queue::ArrayQueue<RuntimeBusQuantum>,
    input_ready: crossbeam_queue::ArrayQueue<RuntimeBusQuantum>,
    output_free: crossbeam_queue::ArrayQueue<RuntimeBusQuantum>,
    output_ready: crossbeam_queue::ArrayQueue<RuntimeBusQuantum>,
}

impl RuntimeBusScheduler {
    pub fn new(
        capacity: usize,
        input_layout: RuntimeBusLayout,
        output_layout: RuntimeBusLayout,
        frames: usize,
    ) -> Result<Self, RuntimeBusSchedulerError> {
        if capacity == 0 || frames == 0 || frames > PROCESSING_QUANTUM_FRAMES {
            return Err(RuntimeBusSchedulerError::InvalidCapacity);
        }
        let input_free = crossbeam_queue::ArrayQueue::new(capacity);
        let input_ready = crossbeam_queue::ArrayQueue::new(capacity);
        let output_free = crossbeam_queue::ArrayQueue::new(capacity);
        let output_ready = crossbeam_queue::ArrayQueue::new(capacity);
        for _ in 0..capacity {
            input_free
                .push(RuntimeBusQuantum::new(
                    input_layout.input_channels(),
                    frames,
                )?)
                .map_err(|_| RuntimeBusSchedulerError::InvalidCapacity)?;
            output_free
                .push(RuntimeBusQuantum::new(
                    output_layout.output_channels(),
                    frames,
                )?)
                .map_err(|_| RuntimeBusSchedulerError::InvalidCapacity)?;
        }
        Ok(Self {
            input_layout,
            output_layout,
            frames,
            input_free,
            input_ready,
            output_free,
            output_ready,
        })
    }

    /// Frames per quantum this scheduler stages.
    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn input_layout(&self) -> &RuntimeBusLayout {
        &self.input_layout
    }

    pub fn output_layout(&self) -> &RuntimeBusLayout {
        &self.output_layout
    }

    pub fn input_ready(&self) -> usize {
        self.input_ready.len()
    }

    pub fn output_ready(&self) -> usize {
        self.output_ready.len()
    }

    /// Copy one complete graph quantum into a free input slot. The caller
    /// retains all source blocks; a full queue returns the ownership-free
    /// error without changing any source or destination.
    pub fn try_submit_inputs(
        &self,
        generation: RuntimeGeneration,
        identity: RuntimeBusQuantumIdentity,
        inputs: &[&AudioBlock],
    ) -> Result<(), RuntimeBusSchedulerError> {
        if inputs.len() != self.input_layout.input_channels().len() {
            return Err(RuntimeBusSchedulerError::InputBusCount);
        }
        if generation.value() == 0 || !identity.is_valid() {
            return Err(RuntimeBusSchedulerError::BlockShape);
        }
        for (block, channels) in inputs.iter().zip(self.input_layout.input_channels()) {
            if block.channels() != *channels || block.frames() != identity.frame_count {
                return Err(RuntimeBusSchedulerError::BlockShape);
            }
        }
        let mut slot = self
            .input_free
            .pop()
            .ok_or(RuntimeBusSchedulerError::InputQueueFull)?;
        for (destination, source) in slot.blocks.iter_mut().zip(inputs) {
            if destination.copy_from(source).is_err() {
                let _ = self.input_free.push(slot);
                return Err(RuntimeBusSchedulerError::BlockShape);
            }
        }
        slot.reset(generation, identity);
        if let Err(slot) = self.input_ready.push(slot) {
            // A concurrent producer can reserve the last free slot while
            // another producer fills the ready queue. Preserve the pool
            // invariant instead of leaking the reserved slot.
            let _ = self.input_free.push(slot);
            return Err(RuntimeBusSchedulerError::InputQueueFull);
        }
        Ok(())
    }

    /// Take one complete input quantum for the worker/control owner. The
    /// worker must return the slot with `recycle_input` after conversion.
    pub fn try_take_input(&self) -> Option<RuntimeBusQuantumHandle> {
        self.input_ready.pop().map(RuntimeBusQuantumHandle)
    }

    pub fn recycle_input(&self, handle: RuntimeBusQuantumHandle) {
        let _ = self.input_free.push(handle.0);
    }

    /// Publish a complete worker output quantum from caller-owned blocks.
    /// This is the worker-side operation; the realtime graph only consumes
    /// the already staged slot below.
    ///
    /// The single worker owner publishes results in sequence order, so every
    /// result still waiting when the pool is empty is older than this one and
    /// can no longer be the graph's next match. Reuse the oldest instead of
    /// refusing the newest: after a late worker start, a refusal here ended
    /// the plugin although the graph would have caught up on its next pass.
    pub fn try_submit_outputs(
        &self,
        generation: RuntimeGeneration,
        identity: RuntimeBusQuantumIdentity,
        outputs: &[&AudioBlock],
    ) -> Result<(), RuntimeBusSchedulerError> {
        if outputs.len() != self.output_layout.output_channels().len() {
            return Err(RuntimeBusSchedulerError::OutputBusCount);
        }
        if generation.value() == 0 || !identity.is_valid() {
            return Err(RuntimeBusSchedulerError::BlockShape);
        }
        for (block, channels) in outputs.iter().zip(self.output_layout.output_channels()) {
            if block.channels() != *channels || block.frames() != identity.frame_count {
                return Err(RuntimeBusSchedulerError::BlockShape);
            }
        }
        let mut slot = self
            .output_free
            .pop()
            .or_else(|| self.output_ready.pop())
            .ok_or(RuntimeBusSchedulerError::OutputQueueFull)?;
        for (destination, source) in slot.blocks.iter_mut().zip(outputs) {
            if destination.copy_from(source).is_err() {
                let _ = self.output_free.push(slot);
                return Err(RuntimeBusSchedulerError::BlockShape);
            }
        }
        slot.reset(generation, identity);
        if let Err(slot) = self.output_ready.push(slot) {
            // See the corresponding input path: a failed publication must
            // return the reserved slot to its pool for future quanta.
            let _ = self.output_free.push(slot);
            return Err(RuntimeBusSchedulerError::OutputQueueFull);
        }
        Ok(())
    }

    /// Consume the next output without waiting. Missing, stale, or mismatched
    /// worker output clears every destination and returns a fail-closed
    /// outcome. Shape errors are reported before any destination changes.
    pub fn try_publish_output(
        &self,
        generation: RuntimeGeneration,
        expected: RuntimeBusQuantumIdentity,
        destinations: &mut [&mut AudioBlock],
    ) -> Result<RuntimeBusProcessOutcome, RuntimeBusSchedulerError> {
        if destinations.len() != self.output_layout.output_channels().len() {
            return Err(RuntimeBusSchedulerError::OutputBusCount);
        }
        if generation.value() == 0 || !expected.is_valid() {
            return Err(RuntimeBusSchedulerError::BlockShape);
        }
        for (destination, channels) in destinations
            .iter()
            .zip(self.output_layout.output_channels())
        {
            if destination.channels() != *channels || destination.frames() != expected.frame_count {
                return Err(RuntimeBusSchedulerError::BlockShape);
            }
        }
        let Some(slot) = self.output_ready.pop() else {
            for destination in destinations.iter_mut() {
                destination.clear();
            }
            return Ok(RuntimeBusProcessOutcome::SilencedWorkerResult);
        };
        let matches = slot.generation == generation && slot.identity == expected;
        if !matches {
            for destination in destinations.iter_mut() {
                destination.clear();
            }
            let _ = self.output_free.push(slot);
            return Ok(RuntimeBusProcessOutcome::SilencedWorkerResult);
        }
        for (destination, source) in destinations.iter_mut().zip(&slot.blocks) {
            if destination.copy_from(source).is_err() {
                let _ = self.output_free.push(slot);
                return Err(RuntimeBusSchedulerError::BlockShape);
            }
        }
        let _ = self.output_free.push(slot);
        Ok(RuntimeBusProcessOutcome::Processed)
    }
}

/// Opaque ownership of one preallocated input slot transferred to the worker
/// side. Its blocks are borrowed only through accessors and must be recycled
/// after the worker has copied/converted the quantum.
pub struct RuntimeBusQuantumHandle(RuntimeBusQuantum);

impl RuntimeBusQuantumHandle {
    pub fn generation(&self) -> RuntimeGeneration {
        self.0.generation
    }

    pub fn identity(&self) -> RuntimeBusQuantumIdentity {
        self.0.identity
    }

    pub fn blocks(&self) -> &[AudioBlock] {
        &self.0.blocks
    }
}

/// A worker result whose audio storage remains owned by the caller. The
/// plugin-host validates per-bus coherence before constructing this envelope;
/// the engine still checks the envelope's shared identity before publication.
pub struct RuntimeBusWorkerResult<'a> {
    identity: RuntimeBusQuantumIdentity,
    outputs: &'a [Option<&'a AudioBlock>],
}

impl<'a> RuntimeBusWorkerResult<'a> {
    pub fn new(identity: RuntimeBusQuantumIdentity, outputs: &'a [Option<&'a AudioBlock>]) -> Self {
        Self { identity, outputs }
    }

    pub fn identity(&self) -> RuntimeBusQuantumIdentity {
        self.identity
    }
}

/// Graph-owned staging boundary for a prepared multi-bus generation.
///
/// This is intentionally a conservative first runtime integration: the main
/// bus is passed through and auxiliary buses are validated and retained as
/// graph-owned inputs, while auxiliary effect execution remains owned by the
/// worker milestone. Missing input is converted to silence on every output,
/// including the protected main path. No allocation, lock, wait, or I/O is
/// performed by `process`.
#[derive(Debug, Eq, PartialEq)]
pub struct RuntimeBusGeneration {
    generation: RuntimeGeneration,
    layout: RuntimeBusLayout,
}

impl RuntimeBusGeneration {
    pub fn prepare(
        generation: RuntimeGeneration,
        layout: RuntimeBusLayout,
    ) -> Result<Self, RuntimeBusLayoutError> {
        if generation.value() == 0 {
            return Err(RuntimeBusLayoutError::InvalidGeneration);
        }
        Ok(Self { generation, layout })
    }

    pub fn generation(&self) -> RuntimeGeneration {
        self.generation
    }

    pub fn layout(&self) -> &RuntimeBusLayout {
        &self.layout
    }

    pub fn process(
        &self,
        inputs: &[Option<&AudioBlock>],
        outputs: &mut [&mut AudioBlock],
    ) -> Result<RuntimeBusProcessOutcome, RuntimeBusProcessError> {
        if inputs.len() != self.layout.input_channels.len() {
            return Err(RuntimeBusProcessError::InputBusCount);
        }
        if outputs.len() != self.layout.output_channels.len() {
            return Err(RuntimeBusProcessError::OutputBusCount);
        }
        for (index, block) in inputs
            .iter()
            .enumerate()
            .filter_map(|(index, block)| block.as_ref().map(|block| (index, *block)))
        {
            if block.channels() != self.layout.input_channels[index] || block.frames() == 0 {
                return Err(RuntimeBusProcessError::BlockShape);
            }
        }
        for (block, channels) in outputs.iter().zip(&self.layout.output_channels) {
            if block.channels() != *channels || block.frames() == 0 {
                return Err(RuntimeBusProcessError::BlockShape);
            }
        }
        // Every declared bus belongs to one exact quantum. Validate this
        // before touching any destination so a malformed auxiliary frame
        // cannot leave a partially updated graph generation.
        let quantum_frames = inputs
            .iter()
            .find_map(|block| block.as_ref().map(|block| block.frames()))
            .or_else(|| outputs.first().map(|block| block.frames()))
            .ok_or(RuntimeBusProcessError::BlockShape)?;
        if inputs
            .iter()
            .flatten()
            .any(|block| block.frames() != quantum_frames)
            || outputs.iter().any(|block| block.frames() != quantum_frames)
        {
            return Err(RuntimeBusProcessError::BlockShape);
        }
        let Some(main_input) = inputs[0] else {
            for output in outputs.iter_mut() {
                output.clear();
            }
            return Ok(RuntimeBusProcessOutcome::SilencedMissingInput);
        };
        outputs[0]
            .copy_from(main_input)
            .map_err(|_| RuntimeBusProcessError::BlockShape)?;
        for output in outputs.iter_mut().skip(1) {
            output.clear();
        }
        Ok(RuntimeBusProcessOutcome::Processed)
    }

    /// Accept one complete worker result for the graph's expected quantum.
    /// A late, missing, or differently identified result fails closed by
    /// clearing every destination. Shape and cardinality errors are returned
    /// before any destination is changed; the operation performs no
    /// allocation, locking, waiting, or I/O.
    pub fn accept_worker_result(
        &self,
        expected: RuntimeBusQuantumIdentity,
        result: &RuntimeBusWorkerResult<'_>,
        destinations: &mut [&mut AudioBlock],
    ) -> Result<RuntimeBusProcessOutcome, RuntimeBusProcessError> {
        if destinations.len() != self.layout.output_channels.len() {
            return Err(RuntimeBusProcessError::OutputBusCount);
        }
        if result.outputs.len() != self.layout.output_channels.len() {
            return Err(RuntimeBusProcessError::WorkerOutputBusCount);
        }
        if !expected.is_valid() || !result.identity.is_valid() {
            return Err(RuntimeBusProcessError::BlockShape);
        }
        for (destination, channels) in destinations.iter().zip(&self.layout.output_channels) {
            if destination.channels() != *channels || destination.frames() != expected.frame_count {
                return Err(RuntimeBusProcessError::BlockShape);
            }
        }
        for (source, channels) in result.outputs.iter().zip(&self.layout.output_channels) {
            if let Some(source) = source {
                if source.channels() != *channels || source.frames() != expected.frame_count {
                    return Err(RuntimeBusProcessError::BlockShape);
                }
            }
        }
        let identity_matches = result.identity == expected;
        let complete = result.outputs.iter().all(Option::is_some);
        if !identity_matches || !complete {
            for destination in destinations.iter_mut() {
                destination.clear();
            }
            return Ok(RuntimeBusProcessOutcome::SilencedWorkerResult);
        }
        for index in 0..destinations.len() {
            let Some(source) = result.outputs[index] else {
                for destination in destinations.iter_mut() {
                    destination.clear();
                }
                return Ok(RuntimeBusProcessOutcome::SilencedWorkerResult);
            };
            destinations[index]
                .copy_from(source)
                .map_err(|_| RuntimeBusProcessError::BlockShape)?;
        }
        Ok(RuntimeBusProcessOutcome::Processed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DriftController {
    nominal_ratio: f64,
    correction_ppm: f64,
    integral_ppm: f64,
    target_frames: f64,
    max_correction_ppm: f64,
}

impl DriftController {
    pub fn new(
        input_rate_hz: u32,
        output_rate_hz: u32,
        target_frames: usize,
        max_correction_ppm: f64,
    ) -> Result<Self, BlockError> {
        if input_rate_hz == 0
            || output_rate_hz == 0
            || target_frames == 0
            || !max_correction_ppm.is_finite()
            || !(0.0..=MAX_DRIFT_CORRECTION_PPM).contains(&max_correction_ppm)
        {
            return Err(
                if input_rate_hz == 0 || output_rate_hz == 0 || target_frames == 0 {
                    BlockError::InvalidSampleRate
                } else {
                    BlockError::InvalidDriftCorrection
                },
            );
        }
        Ok(Self {
            nominal_ratio: input_rate_hz as f64 / output_rate_hz as f64,
            correction_ppm: 0.0,
            integral_ppm: 0.0,
            target_frames: target_frames as f64,
            max_correction_ppm,
        })
    }

    /// Update correction from bounded FIFO occupancy. The integral term holds
    /// a steady clock offset at the target instead of requiring a permanent
    /// FIFO error; both the integral state and resulting correction are
    /// bounded. Callers still need xrun/discontinuity policy around the
    /// stream scheduler.
    pub fn observe_queue(&mut self, queue_frames: usize) {
        let error = (queue_frames as f64 - self.target_frames) / self.target_frames;
        self.integral_ppm = (self.integral_ppm + error * self.max_correction_ppm * 0.1)
            .clamp(-self.max_correction_ppm, self.max_correction_ppm);
        let requested = error * self.max_correction_ppm + self.integral_ppm;
        self.correction_ppm = requested.clamp(-self.max_correction_ppm, self.max_correction_ppm);
    }

    pub fn correction_ppm(&self) -> f64 {
        self.correction_ppm
    }

    /// Clear learned clock correction at a stream/reconnect boundary while
    /// retaining the prepared nominal ratio and configured bounds.
    pub fn reset(&mut self) {
        self.correction_ppm = 0.0;
        self.integral_ppm = 0.0;
    }

    pub fn adjusted_ratio(&self) -> f64 {
        self.nominal_ratio * (1.0 + self.correction_ppm / 1_000_000.0)
    }
}

/// A single-owner state cell for stateful DSP used by an immutable graph
/// snapshot. The realtime path acquires ownership with one non-blocking atomic
/// compare/exchange; contention produces a fail-closed block. Control and
/// telemetry use the same gate, so no thread can access `state` concurrently.
/// The graph owns this cell for its entire lifetime, which keeps the
/// `UnsafeCell` address stable until all graph readers release their snapshot.
pub struct RealtimeDsp<T> {
    state: UnsafeCell<T>,
    busy: AtomicBool,
}

// SAFETY: `state` is accessed only while `busy` is exclusively held. `T` is
// required to be Send because the graph snapshot may move between threads.
unsafe impl<T: Send> Sync for RealtimeDsp<T> {}

impl<T> RealtimeDsp<T> {
    fn new(state: T) -> Self {
        Self {
            state: UnsafeCell::new(state),
            busy: AtomicBool::new(false),
        }
    }

    fn try_with<R>(&self, operation: impl FnOnce(&mut T) -> R) -> Option<R> {
        if self
            .busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return None;
        }
        struct Release<'a>(&'a AtomicBool);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _release = Release(&self.busy);
        // SAFETY: the successful compare_exchange above is the exclusive
        // ownership proof, and `_release` keeps the gate held for the borrow.
        Some(operation(unsafe { &mut *self.state.get() }))
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for RealtimeDsp<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RealtimeDsp")
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum ProcessingStage {
    /// Side-chain ducker following another node's published level. `carry`
    /// keeps the gain across recompilation.
    /// `round`: follow the Siege round signal with this phase mask instead of a key node.
    Duck {
        key: Option<Arc<NodeLevel>>,
        round: Option<u8>,
        carry: Arc<NodeLevel>,
        state: Box<RealtimeDsp<DuckState>>,
    },
    /// Shared DVR buffer with pause/jump transport (no latency when live).
    TimeShift {
        state: Arc<TimeShiftState>,
    },
    /// Fun Voice Changer (mono, fixed 1,024-sample delay). `state` is shared
    /// across recompiles; `target` is this graph's settings, which the
    /// processor glides toward.
    FunVoiceChanger {
        state: Arc<VoiceChangerState>,
        target: Box<audiorouter_dsp::voice_changer::VoiceChangerParams>,
    },
    /// Per-channel impulse-response convolution (disclosed one-block latency).
    Fir {
        left: Box<RealtimeDsp<audiorouter_dsp::spectral::Convolver>>,
        right: Box<RealtimeDsp<audiorouter_dsp::spectral::Convolver>>,
    },
    /// Per-channel learned-profile noise reduction (STFT, disclosed latency).
    Denoise {
        left: Box<RealtimeDsp<audiorouter_dsp::spectral::Denoiser>>,
        right: Box<RealtimeDsp<audiorouter_dsp::spectral::Denoiser>>,
    },
    /// Per-channel adaptive speech-focused noise suppression (STFT).
    SpeechDenoise {
        left: Box<RealtimeDsp<audiorouter_dsp::spectral::SpeechDenoiser>>,
        right: Box<RealtimeDsp<audiorouter_dsp::spectral::SpeechDenoiser>>,
    },
    /// Per-channel learned per-frequency gate ("FIR Filter Hz"). The left
    /// channel publishes live band levels to `tap` for display.
    SpectralGate {
        left: Box<RealtimeDsp<audiorouter_dsp::spectral::SpectralGate>>,
        right: Box<RealtimeDsp<audiorouter_dsp::spectral::SpectralGate>>,
        tap: Arc<audiorouter_dsp::spectral::SpectrumTap>,
    },
    /// Per-channel click repair with a disclosed lookahead delay.
    Declick {
        left: Box<RealtimeDsp<audiorouter_dsp::restoration::Declicker>>,
        right: Box<RealtimeDsp<audiorouter_dsp::restoration::Declicker>>,
    },
    AudioFile {
        source: Arc<AudioFileSource>,
    },
    /// Up to nine on-demand sounds; triggers arrive through the shared handle.
    Soundboard {
        source: Arc<SoundboardSource>,
    },
    TestSignal {
        source: Arc<TestSignalSource>,
    },
    MixTestSignal {
        source: Arc<TestSignalSource>,
        gains: [f32; 2],
        source_meter_gains: [f32; 2],
    },
    Gain {
        linear: f32,
    },
    Mute {
        muted: bool,
    },
    ChannelMatrix {
        coefficients: Vec<f32>,
    },
    Meter {
        index: usize,
    },
    ParametricEq {
        left: Box<RealtimeDsp<audiorouter_dsp::ParametricEq>>,
        right: Option<Box<RealtimeDsp<audiorouter_dsp::ParametricEq>>>,
        /// Advanced EQ only: display spectrum of the incoming audio (read-only).
        spectrum: Option<(
            Box<RealtimeDsp<audiorouter_dsp::spectral::SpectrumAnalyzer>>,
            Arc<audiorouter_dsp::spectral::SpectrumTap>,
        )>,
    },
    Compressor {
        left: Box<RealtimeDsp<audiorouter_dsp::Compressor>>,
        right: Option<Box<RealtimeDsp<audiorouter_dsp::Compressor>>>,
    },
    Gate {
        left: Box<RealtimeDsp<audiorouter_dsp::Gate>>,
        right: Option<Box<RealtimeDsp<audiorouter_dsp::Gate>>>,
    },
    Limiter {
        limiter: Box<RealtimeDsp<audiorouter_dsp::PeakLimiter>>,
    },
    Delay {
        left: Box<RealtimeDsp<audiorouter_dsp::DelayLine>>,
        right: Option<Box<RealtimeDsp<audiorouter_dsp::DelayLine>>>,
    },
    GraphicEq {
        left: Box<RealtimeDsp<audiorouter_dsp::GraphicEq>>,
        right: Option<Box<RealtimeDsp<audiorouter_dsp::GraphicEq>>>,
    },
    Pitch {
        left: Box<RealtimeDsp<audiorouter_dsp::StreamingPitchShifter>>,
        right: Option<Box<RealtimeDsp<audiorouter_dsp::StreamingPitchShifter>>>,
    },
    Plugin {
        processor: std::sync::Arc<dyn RealtimePluginProcessor>,
    },
    SidechainPlugin {
        processor: std::sync::Arc<dyn RealtimePluginProcessor>,
    },
}

/// Existing source handles for a flag-only graph replacement. The caller
/// must keep source configuration and sample rate unchanged. Retaining the
/// Arc preserves playback position, queued triggers and control identity.
#[derive(Clone, Debug)]
pub enum SourceTransport {
    TestSignal(Arc<TestSignalSource>),
    AudioFile(Arc<AudioFileSource>),
    Soundboard(Arc<SoundboardSource>),
}

/// Allocation-free graph source used for deliberate route checks. The emitted
/// frame counter is atomically claimed once per block so the callback never
/// takes a lock or allocates while the source is active.
#[derive(Debug)]
pub struct TestSignalSource {
    frequency_hz: f64,
    amplitude: f32,
    duration_frames: u64,
    sample_rate_hz: f64,
    emitted_frames: AtomicU64,
    playing: AtomicBool,
    meter: BlockMeter,
}

impl TestSignalSource {
    pub fn new(frequency_hz: f64, level_db: f64, duration_ms: f64, sample_rate_hz: u32) -> Self {
        let duration_frames = (duration_ms * f64::from(sample_rate_hz) / 1_000.0)
            .round()
            .max(1.0) as u64;
        Self {
            frequency_hz,
            amplitude: 10.0_f32.powf((level_db as f32) / 20.0),
            duration_frames,
            sample_rate_hz: f64::from(sample_rate_hz),
            emitted_frames: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            meter: BlockMeter::default(),
        }
    }

    pub fn play(&self) {
        self.emitted_frames.store(0, Ordering::Release);
        self.playing.store(true, Ordering::Release);
    }

    pub fn stop(&self) {
        self.playing.store(false, Ordering::Release);
        self.reset();
    }

    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
            && self.emitted_frames.load(Ordering::Acquire) < self.duration_frames
    }

    fn reset(&self) {
        self.emitted_frames.store(0, Ordering::Release);
        self.meter.reset();
    }

    fn process(&self, block: &mut AudioBlock) {
        if !self.playing.load(Ordering::Acquire) {
            block.clear();
            self.meter.observe(block);
            return;
        }
        let start = self
            .emitted_frames
            .fetch_add(block.frames() as u64, Ordering::AcqRel);
        block.clear();
        for frame in 0..block.frames() {
            let frame_number = start.saturating_add(frame as u64);
            if frame_number >= self.duration_frames {
                continue;
            }
            let phase = std::f64::consts::TAU * self.frequency_hz * (frame_number as f64)
                / self.sample_rate_hz;
            let sample = self.amplitude * phase.sin() as f32;
            for channel in 0..block.channels() {
                if let Some(samples) = block.channel_mut(channel) {
                    samples[frame] = sample;
                }
            }
        }
        self.meter.observe(block);
    }

    /// Let the tone's transport advance by `frames` without adding anything
    /// (the mixed-in tone is muted); its meter reports silence.
    fn skip_stereo(&self, frames: usize) {
        if self.playing.load(Ordering::Acquire) {
            self.emitted_frames
                .fetch_add(frames as u64, Ordering::AcqRel);
        }
        self.meter.reset();
    }

    /// Add a prepared stereo signal to an existing capture block. The two
    /// gains already include both explicit edge matrices; no scratch block,
    /// allocation, or control-plane access occurs on the callback path.
    fn mix_into_stereo(
        &self,
        block: &mut AudioBlock,
        gains: [f32; 2],
        source_meter_gains: [f32; 2],
    ) {
        debug_assert_eq!(block.channels(), 2);
        if !self.playing.load(Ordering::Acquire) {
            self.meter.reset();
            return;
        }
        let start = self
            .emitted_frames
            .fetch_add(block.frames() as u64, Ordering::AcqRel);
        let mut peak = [0.0_f32; 2];
        let mut square_sum = [0.0_f32; 2];
        let mut clipped = [0_u64; 2];
        for frame in 0..block.frames() {
            let frame_number = start.saturating_add(frame as u64);
            if frame_number >= self.duration_frames {
                continue;
            }
            let phase = std::f64::consts::TAU * self.frequency_hz * (frame_number as f64)
                / self.sample_rate_hz;
            let sample = self.amplitude * phase.sin() as f32;
            for (channel, gain) in gains.iter().enumerate() {
                if let Some(samples) = block.channel_mut(channel) {
                    samples[frame] += sample * gain;
                }
                let metered = sample * source_meter_gains[channel];
                peak[channel] = peak[channel].max(metered.abs());
                square_sum[channel] += metered * metered;
                clipped[channel] += u64::from(metered.abs() > 1.0);
            }
        }
        self.meter
            .observe_generated_stereo(peak, square_sum, clipped, block.frames());
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum MixerError {
    InvalidChannels,
    InvalidMatrix,
    InputLimit,
    InputCount,
    Block(BlockError),
}

#[derive(Debug, Eq, PartialEq)]
pub enum FanoutError {
    BranchCount,
    Block(BlockError),
}

#[derive(Debug, Eq, PartialEq)]
pub enum MixerFanoutError {
    Mixer(MixerError),
    BranchCount,
    InputIndex,
    InputGeneration,
    StaleGeneration,
    Block(BlockError),
}

/// Prepared bounded mixer convergence. Matrices are owned and validated during
/// construction; `process` only clears and accumulates caller-owned blocks.
/// It performs no allocation, locking, I/O, or device access.
pub struct MixerStage {
    output_channels: usize,
    matrices: Vec<Vec<f32>>,
}

impl MixerStage {
    pub fn new(output_channels: usize, matrices: Vec<Vec<f32>>) -> Result<Self, MixerError> {
        if !(1..=MAX_CHANNELS).contains(&output_channels) || matrices.is_empty() {
            return Err(MixerError::InvalidChannels);
        }
        if matrices.len() > MAX_MIXER_INPUTS {
            return Err(MixerError::InputLimit);
        }
        if matrices.iter().any(|matrix| {
            matrix.is_empty()
                || matrix.len() % output_channels != 0
                || matrix.iter().any(|coefficient| {
                    !coefficient.is_finite() || !(-2.0..=2.0).contains(coefficient)
                })
        }) {
            return Err(MixerError::InvalidMatrix);
        }
        Ok(Self {
            output_channels,
            matrices,
        })
    }

    pub fn input_count(&self) -> usize {
        self.matrices.len()
    }

    pub fn process(
        &self,
        destination: &mut AudioBlock,
        sources: &[AudioBlock],
    ) -> Result<(), MixerError> {
        if destination.channels() != self.output_channels || sources.len() != self.matrices.len() {
            return Err(MixerError::InputCount);
        }
        if sources
            .iter()
            .zip(&self.matrices)
            .any(|(source, matrix)| matrix.len() != destination.channels() * source.channels())
        {
            return Err(MixerError::Block(BlockError::ShapeMismatch));
        }
        destination.clear();
        for (index, source) in sources.iter().enumerate() {
            self.mix_input(destination, index, source)?;
        }
        destination.sanitize_non_finite();
        Ok(())
    }

    /// Add one input's block into an already-cleared destination using that
    /// input's matrix. Used when some inputs pass through a prepared chain.
    fn mix_input(
        &self,
        destination: &mut AudioBlock,
        index: usize,
        source: &AudioBlock,
    ) -> Result<(), MixerError> {
        let matrix = self.matrices.get(index).ok_or(MixerError::InputCount)?;
        if destination.channels() != self.output_channels
            || matrix.len() != destination.channels() * source.channels()
        {
            return Err(MixerError::Block(BlockError::ShapeMismatch));
        }
        destination
            .mix_mapped_from(source, matrix)
            .map_err(MixerError::Block)
    }

    /// Like `mix_input`, with a gain ramped linearly from `start_gain` to
    /// `end_gain` across the block (used for Input Switch crossfades).
    fn mix_input_ramped(
        &self,
        destination: &mut AudioBlock,
        index: usize,
        source: &AudioBlock,
        start_gain: f32,
        end_gain: f32,
    ) -> Result<(), MixerError> {
        if start_gain == 1.0 && end_gain == 1.0 {
            return self.mix_input(destination, index, source);
        }
        let matrix = self.matrices.get(index).ok_or(MixerError::InputCount)?;
        let (outputs, inputs, frames) = (
            destination.channels(),
            source.channels(),
            destination.frames(),
        );
        if outputs != self.output_channels
            || matrix.len() != outputs * inputs
            || source.frames() != frames
        {
            return Err(MixerError::Block(BlockError::ShapeMismatch));
        }
        if start_gain == 0.0 && end_gain == 0.0 {
            return Ok(());
        }
        let slope = (end_gain - start_gain) / frames.max(1) as f32;
        for output in 0..outputs {
            for input in 0..inputs {
                let coefficient = matrix[output * inputs + input];
                if coefficient == 0.0 {
                    continue;
                }
                let (Some(samples), Some(mixed)) =
                    (source.channel(input), destination.channel_mut(output))
                else {
                    return Err(MixerError::Block(BlockError::ShapeMismatch));
                };
                for (frame, (mixed, sample)) in mixed.iter_mut().zip(samples).enumerate() {
                    *mixed += sample * coefficient * (start_gain + slope * frame as f32);
                }
            }
        }
        Ok(())
    }
}

/// A prepared narrow mixer graph: two or more enabled source nodes converge
/// into one mixer node and then feed one destination. The caller supplies the
/// source blocks, mixer scratch block, and destination block at execution time.
pub struct CompiledMixerGraph {
    generation: RuntimeGeneration,
    mixer: MixerStage,
    output_matrix: Vec<f32>,
}

/// A prepared bounded graph where multiple sources converge through explicit
/// mixers, pass through prepared processor chains,
/// and fan out to multiple destinations. The caller owns the preallocated
/// source, scratch, and destination blocks.
pub struct CompiledMixerFanoutGraph {
    generation: RuntimeGeneration,
    mixer: MixerStage,
    /// Optional prepared processor chain per Mixer input (for example a
    /// Volume or EQ between a source and the Mixer), in input order.
    input_chains: Vec<Option<MixerInputChain>>,
    /// Present when the convergence node is an Input Switch (two inputs).
    input_switch: Option<InputSwitchState>,
    output_switches: Vec<OutputSwitchState>,
    processing_graph: Option<RuntimeGraph>,
    privacy_mute: PrivacyMute,
    input_node_ids: Vec<audiorouter_domain::EntityId>,
    output_matrices: Vec<Vec<f32>>,
    output_node_ids: Vec<audiorouter_domain::EntityId>,
    output_sources: Vec<OutputBranchSource>,
    output_gates: Vec<Vec<OutputSwitchGate>>,
    output_chains: Vec<OutputProcessorChain>,
    /// Direct destinations of a final pre-Mixer tool reuse that input's
    /// processed quantum, before Mixer gain or other sources are added.
    input_output_branches: Vec<InputOutputBranch>,
    /// Native input levels; a generator input reads its chain instead
    /// (`input_meter_sources`), so its entry stays unobserved and unlinked.
    input_meters: Vec<BlockMeter>,
    /// Where each input's source level comes from, decided at compile time.
    input_meter_sources: Vec<InputMeterSource>,
    output_meters: Vec<BlockMeter>,
    /// The authored Mixer (or Input Switch) and the level of its mixed
    /// output, observed once per quantum before the shared chain.
    mixer_node_id: Option<audiorouter_domain::EntityId>,
    mixer_meter: BlockMeter,
    /// One mute flag per input, shared with the [`RealtimeMixerFanout`] that
    /// owns this graph (empty for a graph used on its own). Bound when the
    /// graph is adopted, so a recompiled graph never forgets a mute.
    input_mutes: Vec<Arc<AtomicBool>>,
    /// The change counts of the same mutes, which is what a quantum reads (the
    /// flag above only feeds stages that run inside a chain).
    input_stamps: Vec<Arc<MuteStamp>>,
    /// For each shared output chain, the inputs that feed it through any
    /// chain before it (empty when unknown). A chain whose inputs are all
    /// muted is cleared, so a tool's tail ends with its last live source.
    /// Computed when the mutes are bound; read without allocating.
    chain_fed_by: Vec<Vec<usize>>,
    /// As `chain_fed_by`, with side-chain keys: what the delay lines watch.
    line_fed_by: Vec<Vec<usize>>,
    /// How many quanta this graph has prepared its shared chains in, so a feed
    /// delay line can tell that it missed one.
    quantum_sequence: AtomicU64,
}

struct InputOutputBranch {
    input_index: usize,
    channels: usize,
    block: RealtimeDsp<AudioBlock>,
    ready: AtomicBool,
}

/// The meter that reports a Mixer input's own source level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InputMeterSource {
    /// The native input block (device, application or network audio).
    Native,
    /// A generator rendered as stage 0 of this input's `input_chains` entry.
    InputChain,
    /// A generator rendered by this `output_chains` entry (connected Mixers).
    OutputChain(usize),
}

#[derive(Clone, Copy)]
enum OutputBranchSource {
    Mixed,
    Input(usize),
    Chain(usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct OutputSwitchGate {
    switch: usize,
    side_b: bool,
    muted: bool,
}

/// Exclusive output routing. Position 0 sends to A, 1 is silence, and 2
/// sends to B. Moving between sides therefore fades down before fading up.
struct OutputSwitchState {
    node_id: audiorouter_domain::EntityId,
    target: f32,
    step_per_frame: f32,
    position: std::sync::atomic::AtomicU32,
    block_start: std::sync::atomic::AtomicU32,
    block_end: std::sync::atomic::AtomicU32,
}

impl OutputSwitchState {
    fn new(node_id: audiorouter_domain::EntityId, selected_b: bool) -> Self {
        let target = if selected_b { 2.0 } else { 0.0 };
        Self {
            node_id,
            target,
            step_per_frame: 1.0 / (0.01 * INTERNAL_SAMPLE_RATE_HZ as f32),
            position: std::sync::atomic::AtomicU32::new(target.to_bits()),
            block_start: std::sync::atomic::AtomicU32::new(target.to_bits()),
            block_end: std::sync::atomic::AtomicU32::new(target.to_bits()),
        }
    }

    fn advance(&self, frames: usize) {
        let start = f32::from_bits(self.position.load(Ordering::Relaxed));
        let delta = self.step_per_frame * frames as f32;
        let end = if start < self.target {
            (start + delta).min(self.target)
        } else {
            (start - delta).max(self.target)
        };
        self.position.store(end.to_bits(), Ordering::Relaxed);
        self.block_start.store(start.to_bits(), Ordering::Relaxed);
        self.block_end.store(end.to_bits(), Ordering::Relaxed);
    }

    fn gain(position: f32, side_b: bool) -> f32 {
        if side_b {
            (position - 1.0).clamp(0.0, 1.0)
        } else {
            (1.0 - position).clamp(0.0, 1.0)
        }
    }
}

/// Check an Output Switch's ports (one input, outputs "a" and "b" of the
/// input's width) and return its enabled child edges, each from "a" or "b".
/// Both multi-path compilers use it, so a session compiles the same way
/// with or without connected Mixers.
fn output_switch_children<'s>(
    session: &'s audiorouter_domain::Session,
    node: &audiorouter_domain::Node,
    input_channels: u8,
) -> Result<Vec<&'s audiorouter_domain::Edge>, GraphCompileError> {
    use audiorouter_domain::PortDirection;
    let outputs = node
        .ports
        .iter()
        .filter(|port| port.direction == PortDirection::Output)
        .collect::<Vec<_>>();
    let inputs = node
        .ports
        .iter()
        .filter(|port| port.direction == PortDirection::Input)
        .count();
    if node.ports.len() != 3
        || inputs != 1
        || outputs.len() != 2
        || !outputs.iter().any(|port| port.name == "a")
        || !outputs.iter().any(|port| port.name == "b")
        || outputs.iter().any(|port| port.channels != input_channels)
    {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let children = session
        .edges
        .iter()
        .filter(|edge| edge.enabled && edge.source_node == node.id)
        .collect::<Vec<_>>();
    if children.is_empty()
        || children
            .iter()
            .any(|edge| !matches!(edge.source_port.as_str(), "a" | "b"))
    {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    Ok(children)
}

impl OutputSwitchState {
    fn for_node(node: &audiorouter_domain::Node) -> Self {
        Self::new(
            node.id.clone(),
            node.parameters
                .get("selected")
                .and_then(|value| value.as_str())
                == Some("b"),
        )
    }
}

impl OutputProcessorChain {
    /// One Output Switch side: the switch's input, mapped by its incoming
    /// edge and then gated by `gate`.
    #[allow(clippy::too_many_arguments)]
    fn output_switch_side(
        session_id: &str,
        node_id: &audiorouter_domain::EntityId,
        source: OutputBranchSource,
        entry_matrix: Vec<f32>,
        channels: u8,
        generation: RuntimeGeneration,
        plugins: &HashMap<audiorouter_domain::EntityId, Arc<dyn RealtimePluginProcessor>>,
        audio_media: &HashMap<String, Arc<DecodedAudio>>,
        gate: OutputSwitchGate,
    ) -> Result<Self, GraphCompileError> {
        Ok(Self {
            source,
            entry_matrix,
            graph: compile_processor_chain(
                session_id,
                &format!(
                    "output_switch_{}_{}",
                    node_id.as_str(),
                    if gate.side_b { "b" } else { "a" }
                ),
                &[],
                channels,
                generation,
                plugins,
                audio_media,
            )?,
            channels: usize::from(channels),
            block: RealtimeDsp::new(
                AudioBlock::new(usize::from(channels), PROCESSING_QUANTUM_FRAMES)
                    .map_err(|_| GraphCompileError::UnsupportedTopology)?,
            ),
            ready: AtomicBool::new(false),
            convergence: None,
            gate: Some(gate),
            sidechain: None,
        })
    }
}

/// Each authored branch processor is prepared once, in dependency order.
/// Its output is cached for all children; stateful tools never run per sink.
struct OutputProcessorChain {
    sidechain: Option<CachedSidechain>,
    source: OutputBranchSource,
    entry_matrix: Vec<f32>,
    graph: RuntimeGraph,
    channels: usize,
    block: RealtimeDsp<AudioBlock>,
    ready: AtomicBool,
    /// Several authored parents converge here. All are earlier cached stages;
    /// no recursive processing or source duplication occurs in the callback.
    convergence: Option<CachedConvergence>,
    /// One side of an Output Switch: the switch's input with that side's
    /// gain applied, so every tool, Meter and Mixer after the side sees the
    /// gated signal rather than only the final sink.
    gate: Option<OutputSwitchGate>,
}

struct CachedSidechain {
    source: Option<OutputBranchSource>,
    matrix: Vec<f32>,
    block: RealtimeDsp<AudioBlock>,
}

struct CachedConvergence {
    node_id: audiorouter_domain::EntityId,
    sources: Vec<OutputBranchSource>,
    /// The delay line of each feed that is aligned with another, parallel to
    /// `sources` (GRAPH-10, `alignment`). `None` is a feed left as it is.
    delays: Vec<Option<feed_delay::FeedDelay>>,
    mixer: MixerStage,
    switch: Option<InputSwitchState>,
    meter: BlockMeter,
}

/// A prepared bounded fan-out graph. One enabled source feeds up to eight
/// physical outputs or virtual capture sinks; each branch has its own channel
/// matrix and destination block supplied by the caller.
pub struct CompiledFanoutGraph {
    generation: RuntimeGeneration,
    matrices: Vec<Vec<f32>>,
}

impl CompiledFanoutGraph {
    pub fn generation(&self) -> RuntimeGeneration {
        self.generation
    }

    pub fn branch_count(&self) -> usize {
        self.matrices.len()
    }

    pub fn process(
        &self,
        source: &AudioBlock,
        destinations: &mut [&mut AudioBlock],
    ) -> Result<(), FanoutError> {
        if destinations.len() != self.matrices.len() {
            return Err(FanoutError::BranchCount);
        }
        if destinations
            .iter()
            .zip(&self.matrices)
            .any(|(destination, matrix)| {
                destination.frames() != source.frames()
                    || matrix.len() != destination.channels() * source.channels()
            })
        {
            return Err(FanoutError::Block(BlockError::ShapeMismatch));
        }
        for (destination, matrix) in destinations.iter_mut().zip(&self.matrices) {
            destination
                .map_from(source, matrix)
                .map_err(FanoutError::Block)?;
            destination.sanitize_non_finite();
        }
        Ok(())
    }
}

impl CompiledMixerGraph {
    pub fn generation(&self) -> RuntimeGeneration {
        self.generation
    }

    pub fn input_count(&self) -> usize {
        self.mixer.input_count()
    }

    pub fn process(
        &self,
        sources: &[AudioBlock],
        mixer_scratch: &mut AudioBlock,
        destination: &mut AudioBlock,
    ) -> Result<(), MixerError> {
        self.mixer.process(mixer_scratch, sources)?;
        mixer_scratch.sanitize_non_finite();
        destination
            .map_from(mixer_scratch, &self.output_matrix)
            .map_err(MixerError::Block)?;
        destination.sanitize_non_finite();
        Ok(())
    }
}

/// Shared Time Shift buffer for one node. It outlives a single compiled graph
/// so a live parameter change elsewhere in the route does not discard the
/// recorded audio; the registry below only holds weak references.
#[derive(Debug)]
pub struct TimeShiftState {
    transport: audiorouter_dsp::timeshift::TimeShiftTransport,
    shift: RealtimeDsp<audiorouter_dsp::timeshift::TimeShift>,
    channels: usize,
    capacity_seconds: u32,
}

impl TimeShiftState {
    /// Queue a transport command for the next audio block (control thread).
    pub fn post(&self, command: audiorouter_dsp::timeshift::TimeShiftCommand) {
        self.transport.post(command);
    }

    /// Latest published transport status (control thread). Reads only the
    /// atomics the audio callback publishes, so it cannot silence a quantum or
    /// hide a paused/delayed state while the DSP owner is busy.
    pub fn status(&self) -> audiorouter_dsp::timeshift::TimeShiftStatus {
        self.transport
            .status(INTERNAL_SAMPLE_RATE_HZ, self.capacity_seconds)
    }
}

type TimeShiftRegistry =
    std::sync::Mutex<HashMap<(String, String), std::sync::Weak<TimeShiftState>>>;

fn time_shift_registry() -> &'static TimeShiftRegistry {
    static REGISTRY: std::sync::OnceLock<TimeShiftRegistry> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(Default::default)
}

/// The session a (possibly synthetic chain) session id belongs to: chain
/// sessions are named `<session id>::<chain label>`.
fn owning_session_id(session_id: &str) -> &str {
    session_id.split("::").next().unwrap_or(session_id)
}

/// Find or create the Time Shift buffer for a node (compile time only; the
/// registry lock is never taken on the audio thread).
fn time_shift_state_for(
    session_id: &str,
    node_id: &str,
    channels: usize,
    seconds: u32,
) -> Arc<TimeShiftState> {
    let seconds = seconds.clamp(1, audiorouter_dsp::timeshift::MAX_TIME_SHIFT_SECONDS);
    let key = (owning_session_id(session_id).to_owned(), node_id.to_owned());
    let mut registry = time_shift_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    registry.retain(|_, state| state.strong_count() > 0);
    if let Some(existing) = registry.get(&key).and_then(std::sync::Weak::upgrade) {
        if existing.channels == channels && existing.capacity_seconds == seconds {
            return existing;
        }
    }
    let state = Arc::new(TimeShiftState {
        transport: Default::default(),
        shift: RealtimeDsp::new(audiorouter_dsp::timeshift::TimeShift::new(
            channels,
            seconds,
            INTERNAL_SAMPLE_RATE_HZ,
        )),
        channels,
        capacity_seconds: seconds,
    });
    registry.insert(key, Arc::downgrade(&state));
    state
}

/// Latest sample peak a node produced, published lock-free once per block by
/// that node's meter so a Duck elsewhere in the route can follow it. A Duck
/// also keeps its current gain here (`<node>::duck-gain`) so a recompiled
/// graph continues the same glide instead of jumping.
#[derive(Debug, Default)]
pub struct NodeLevel {
    value_bits: std::sync::atomic::AtomicU32,
    sequence: AtomicU64,
}

impl NodeLevel {
    fn publish(&self, value: f32) {
        self.value_bits.store(value.to_bits(), Ordering::Relaxed);
        self.sequence.fetch_add(1, Ordering::Relaxed);
    }

    fn read(&self) -> (f32, u64) {
        (
            f32::from_bits(self.value_bits.load(Ordering::Relaxed)),
            self.sequence.load(Ordering::Relaxed),
        )
    }
}

type NodeLevelRegistry = std::sync::Mutex<HashMap<(String, String), std::sync::Weak<NodeLevel>>>;

fn node_level_registry() -> &'static NodeLevelRegistry {
    static REGISTRY: std::sync::OnceLock<NodeLevelRegistry> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(Default::default)
}

/// Find or create a node's published level (compile time only; the registry
/// lock is never taken on the audio thread).
fn node_level_for(session_id: &str, node_id: &str) -> Arc<NodeLevel> {
    let key = (owning_session_id(session_id).to_owned(), node_id.to_owned());
    let mut registry = node_level_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    registry.retain(|_, level| level.strong_count() > 0);
    if let Some(existing) = registry.get(&key).and_then(std::sync::Weak::upgrade) {
        return existing;
    }
    let level = Arc::new(NodeLevel::default());
    registry.insert(key, Arc::downgrade(&level));
    level
}

/// A trigger that publishes nothing for this long is treated as silent, so a
/// stopped or removed trigger never leaves the audio turned down.
const DUCK_STALE_FRAMES: usize = 4_800;

/// Game round phases a Duck can follow (Rainbow Six Siege via Stats.cc).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum RoundPhase {
    /// No reliable game state: a following Duck releases (full volume).
    Unknown = 0,
    /// Main menu or matchmaking queue.
    Menu = 1,
    /// Match setup, map/operator selection, planning or preparation.
    Prep = 2,
    /// Round or match results, between rounds.
    BetweenRounds = 3,
    /// A round is being played.
    Action = 4,
}

impl RoundPhase {
    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Menu,
            2 => Self::Prep,
            3 => Self::BetweenRounds,
            4 => Self::Action,
            _ => Self::Unknown,
        }
    }

    /// Bit in a Duck's phase mask (`ROUND_DUCK_*`).
    pub fn mask_bit(self) -> u8 {
        1 << (self as u8)
    }
}

pub const ROUND_DUCK_MENU: u8 = 1 << 1;
pub const ROUND_DUCK_PREP: u8 = 1 << 2;
pub const ROUND_DUCK_BETWEEN_ROUNDS: u8 = 1 << 3;
pub const ROUND_DUCK_ACTION: u8 = 1 << 4;

/// A round phase not refreshed for this long releases a following Duck, so a
/// stopped feed never leaves the game turned down. Publishers refresh it at
/// least every 250 ms.
const ROUND_STALE_FRAMES: usize = 48_000;

/// The current game round phase, published lock-free by the control plane's
/// feed client and read once per block by Ducks in round mode.
#[derive(Debug, Default)]
pub struct RoundSignal {
    phase: std::sync::atomic::AtomicU8,
    sequence: AtomicU64,
}

impl RoundSignal {
    /// Publish (or refresh) the phase. Call at least every 250 ms while known.
    pub fn publish(&self, phase: RoundPhase) {
        self.phase.store(phase as u8, Ordering::Relaxed);
        self.sequence.fetch_add(1, Ordering::Relaxed);
    }

    pub fn phase(&self) -> RoundPhase {
        RoundPhase::from_u8(self.phase.load(Ordering::Relaxed))
    }

    fn read(&self) -> (RoundPhase, u64) {
        (self.phase(), self.sequence.load(Ordering::Relaxed))
    }
}

/// The process-wide Siege round signal.
pub fn siege_round_signal() -> &'static RoundSignal {
    static SIGNAL: std::sync::OnceLock<RoundSignal> = std::sync::OnceLock::new();
    SIGNAL.get_or_init(RoundSignal::default)
}

/// Whether any enabled Duck in the session follows the game round.
pub fn session_follows_game_round(session: &audiorouter_domain::Session) -> bool {
    session.nodes.iter().any(|node| {
        node.kind == audiorouter_domain::NodeKind::Duck
            && node.enabled
            && node
                .parameters
                .get("trigger")
                .and_then(|value| value.as_str())
                == Some("siegeRound")
    })
}

/// Lowers its audio by `amount_db` while the trigger node's peak is at or
/// above `threshold_db`, keeps it down for `hold_ms` after the trigger falls,
/// and glides with `attack_ms` (down) and `release_ms` (back up).
#[derive(Debug)]
pub struct DuckState {
    threshold_db: f32,
    amount_db: f32,
    attack_ms: f32,
    hold_ms: f32,
    release_ms: f32,
    gain_db: f32,
    hold_frames: usize,
    ducking: bool,
    last_sequence: u64,
    stale_frames: usize,
    key_db: f32,
    output_level: audiorouter_dsp::LevelFollower,
    last_round_sequence: u64,
    round_stale_frames: usize,
}

impl DuckState {
    fn new(
        threshold_db: f32,
        amount_db: f32,
        attack_ms: f32,
        hold_ms: f32,
        release_ms: f32,
        gain_db: f32,
    ) -> Self {
        Self {
            threshold_db,
            amount_db,
            attack_ms,
            hold_ms,
            release_ms,
            gain_db: gain_db.clamp(-amount_db.max(0.0), 0.0),
            hold_frames: 0,
            ducking: false,
            last_sequence: 0,
            stale_frames: DUCK_STALE_FRAMES + 1,
            key_db: audiorouter_dsp::LevelFollower::FLOOR_DB,
            output_level: audiorouter_dsp::LevelFollower::new(),
            last_round_sequence: 0,
            round_stale_frames: ROUND_STALE_FRAMES + 1,
        }
    }

    fn reset(&mut self) {
        self.gain_db = 0.0;
        self.hold_frames = 0;
        self.ducking = false;
        self.stale_frames = DUCK_STALE_FRAMES + 1;
        self.key_db = audiorouter_dsp::LevelFollower::FLOOR_DB;
        self.output_level.reset();
        self.round_stale_frames = ROUND_STALE_FRAMES + 1;
    }

    /// Round mode: duck while the published phase is in `mask` and fresh.
    /// Unknown or stale state releases. Hold does not apply.
    fn follow_round(&mut self, signal: &RoundSignal, mask: u8, frames: usize) {
        let (phase, sequence) = signal.read();
        if sequence != self.last_round_sequence {
            self.last_round_sequence = sequence;
            self.round_stale_frames = 0;
        } else {
            self.round_stale_frames = self.round_stale_frames.saturating_add(frames);
        }
        self.ducking = self.round_stale_frames <= ROUND_STALE_FRAMES
            && phase != RoundPhase::Unknown
            && mask & phase.mask_bit() != 0;
        self.hold_frames = 0;
    }

    /// Allocation-free: one key read, two exp/powf per block, a linear ramp.
    fn process(
        &mut self,
        key: Option<&NodeLevel>,
        round: Option<(&RoundSignal, u8)>,
        block: &mut AudioBlock,
        sample_rate: f32,
    ) {
        let frames = block.frames();
        let floor = audiorouter_dsp::LevelFollower::FLOOR_DB;
        if let Some((signal, mask)) = round {
            self.follow_round(signal, mask, frames);
        } else {
            self.key_db = match key {
                Some(level) => {
                    let (peak, sequence) = level.read();
                    if sequence != self.last_sequence {
                        self.last_sequence = sequence;
                        self.stale_frames = 0;
                        if peak.is_finite() && peak > 1.0e-6 {
                            20.0 * peak.log10()
                        } else {
                            floor
                        }
                    } else {
                        self.stale_frames = self.stale_frames.saturating_add(frames);
                        if self.stale_frames > DUCK_STALE_FRAMES {
                            floor
                        } else {
                            self.key_db
                        }
                    }
                }
                None => floor,
            };
            if self.key_db >= self.threshold_db {
                self.ducking = true;
                self.hold_frames = (self.hold_ms.max(0.0) * 0.001 * sample_rate) as usize;
            } else if self.hold_frames > 0 {
                self.hold_frames = self.hold_frames.saturating_sub(frames);
            } else {
                self.ducking = false;
            }
        }
        let target = if self.ducking { -self.amount_db } else { 0.0 };
        let time_ms = if target < self.gain_db {
            self.attack_ms
        } else {
            self.release_ms
        };
        let coefficient = (-(frames as f32) / (time_ms.max(0.1) * 0.001 * sample_rate)).exp();
        let start = self.gain_db;
        self.gain_db = coefficient * self.gain_db + (1.0 - coefficient) * target;
        let (from, to) = (
            10.0_f32.powf(start / 20.0),
            10.0_f32.powf(self.gain_db / 20.0),
        );
        let step = (to - from) / frames.max(1) as f32;
        let mut peak = 0.0_f32;
        for channel in 0..block.channels() {
            if let Some(samples) = block.channel_mut(channel) {
                for (index, sample) in samples.iter_mut().enumerate() {
                    let value = *sample * (from + step * (index + 1) as f32);
                    *sample = if value.is_finite() { value } else { 0.0 };
                    peak = peak.max(sample.abs());
                }
            }
        }
        self.output_level.observe(peak, frames, sample_rate);
    }
}

/// Fun Voice Changer processor for one node. A live replacement of the
/// graph (a parameter or preset change while playing) hands it to the new
/// graph, so the pitch core keeps its buffers (a fresh core would drop 21 ms
/// of audio) and glides to the new settings. A graph compiled on its own, or
/// one where the node returns after bypass, disable or Stop, starts fresh,
/// so no stale audio is heard.
#[derive(Debug)]
pub struct VoiceChangerState {
    changer: RealtimeDsp<audiorouter_dsp::voice_changer::VoiceChanger>,
}

impl VoiceChangerState {
    fn new() -> Self {
        Self {
            changer: RealtimeDsp::new(audiorouter_dsp::voice_changer::VoiceChanger::new()),
        }
    }

    /// Latest pitch reading, or `None` while the audio thread holds it.
    pub fn telemetry(&self) -> Option<audiorouter_dsp::voice_changer::VoiceChangerTelemetry> {
        self.changer.try_with(|changer| changer.telemetry())
    }
}

/// Typed Fun Voice Changer settings from a node's saved parameters. A
/// missing or invalid value takes the neutral default from the domain table
/// (validation has already rejected invalid saved values).
pub fn voice_changer_params(
    parameters: &serde_json::Map<String, serde_json::Value>,
) -> audiorouter_dsp::voice_changer::VoiceChangerParams {
    use audiorouter_domain::voice_changer::{voice_parameter, VoiceParameterValue};
    use audiorouter_dsp::voice_changer::{ModulationType, VoiceScale};
    let valid = |name: &str| {
        parameters
            .get(name)
            .filter(|value| audiorouter_domain::voice_changer::valid_voice_parameter(name, value))
    };
    let number = |name: &str| -> f32 {
        valid(name)
            .and_then(serde_json::Value::as_f64)
            .or_else(|| match voice_parameter(name).map(|spec| spec.default) {
                Some(VoiceParameterValue::Number(number)) => Some(number),
                _ => None,
            })
            .unwrap_or(0.0) as f32
    };
    let flag = |name: &str| {
        valid(name)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    };
    let text = |name: &str, fallback: &'static str| {
        valid(name)
            .and_then(serde_json::Value::as_str)
            .unwrap_or(fallback)
            .to_owned()
    };
    let key = audiorouter_domain::voice_changer::VOICE_KEYS
        .iter()
        .position(|key| *key == text("key", "c"))
        .unwrap_or(0) as u8;
    let scale = match text("scale", "chromatic").as_str() {
        "major" => VoiceScale::Major,
        "minor" => VoiceScale::Minor,
        "majorPentatonic" => VoiceScale::MajorPentatonic,
        "minorPentatonic" => VoiceScale::MinorPentatonic,
        "blues" => VoiceScale::Blues,
        "monotone" => VoiceScale::Monotone,
        _ => VoiceScale::Chromatic,
    };
    let mod_type = if text("modType", "chorus") == "flanger" {
        ModulationType::Flanger
    } else {
        ModulationType::Chorus
    };
    audiorouter_dsp::voice_changer::VoiceChangerParams {
        gate_db: number("gateDb"),
        correct_enabled: flag("correctEnabled"),
        key,
        scale,
        retune_ms: number("retuneMs"),
        humanize_percent: number("humanizePercent"),
        shift_enabled: flag("shiftEnabled"),
        pitch_semitones: number("pitchSemitones"),
        pitch_cents: number("pitchCents"),
        formant_semitones: number("formantSemitones"),
        ring_enabled: flag("ringEnabled"),
        ring_hz: number("ringHz"),
        ring_depth_percent: number("ringDepthPercent"),
        crush_enabled: flag("crushEnabled"),
        crush_bits: number("crushBits") as u8,
        crush_downsample: number("crushDownsample") as u8,
        drive_enabled: flag("driveEnabled"),
        drive_percent: number("drivePercent"),
        whisper_percent: number("whisperPercent"),
        tone_enabled: flag("toneEnabled"),
        low_cut_hz: number("lowCutHz"),
        high_cut_hz: number("highCutHz"),
        peak_hz: number("peakHz"),
        peak_db: number("peakDb"),
        mod_enabled: flag("modEnabled"),
        mod_type,
        mod_rate_hz: number("modRateHz"),
        mod_depth_percent: number("modDepthPercent"),
        mod_feedback_percent: number("modFeedbackPercent"),
        space_enabled: flag("spaceEnabled"),
        space_size_percent: number("spaceSizePercent"),
        space_decay_ms: number("spaceDecayMs"),
        space_level_percent: number("spaceLevelPercent"),
        mix_percent: number("mixPercent"),
        output_db: number("outputDb"),
    }
}

/// The live Time Shift buffer of a running node, for transport control.
pub fn time_shift_state(session_id: &str, node_id: &str) -> Option<Arc<TimeShiftState>> {
    time_shift_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(session_id.to_owned(), node_id.to_owned()))
        .and_then(std::sync::Weak::upgrade)
}

/// A prepared processor chain between one source and a Mixer input. The
/// source block is mapped into `block` (the chain's channel count) with the
/// entry connection's matrix, processed in place, then mixed with the Mixer
/// input matrix. `block` is preallocated at compile time and owned through
/// the same fail-closed gate as stateful DSP, so the callback never allocates.
/// Equal-power A/B crossfade for an Input Switch. `position` runs from 0
/// (all A) to 1 (all B) and moves toward `target` by `step_per_frame`; it is
/// only written by the thread that mixes, and is carried into a recompiled
/// graph so a live switch crossfades instead of cutting.
struct InputSwitchState {
    sides: Vec<bool>,
    target: f32,
    step_per_frame: f32,
    position: std::sync::atomic::AtomicU32,
}

impl InputSwitchState {
    fn new(selected_b: bool, fade_seconds: f32, sides: Vec<bool>) -> Self {
        let target = if selected_b { 1.0 } else { 0.0 };
        Self {
            sides,
            target,
            step_per_frame: 1.0 / (fade_seconds.max(0.01) * INTERNAL_SAMPLE_RATE_HZ as f32),
            position: std::sync::atomic::AtomicU32::new(f32::to_bits(target)),
        }
    }

    /// Advance the fade by one block and return its start and end positions.
    fn advance(&self, frames: usize) -> (f32, f32) {
        let start = f32::from_bits(self.position.load(Ordering::Relaxed));
        let delta = self.step_per_frame * frames as f32;
        let end = if start < self.target {
            (start + delta).min(self.target)
        } else {
            (start - delta).max(self.target)
        };
        self.position.store(end.to_bits(), Ordering::Relaxed);
        (start, end)
    }

    fn gain(side_b: bool, position: f32) -> f32 {
        let angle = position.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
        if side_b {
            angle.sin()
        } else {
            angle.cos()
        }
    }
}

struct MixerInputChain {
    entry_matrix: Vec<f32>,
    graph: RuntimeGraph,
    block: RealtimeDsp<AudioBlock>,
}

impl CompiledMixerFanoutGraph {
    fn retain_unchanged_source_transports(
        &mut self,
        sources: &HashMap<audiorouter_domain::EntityId, SourceTransport>,
    ) {
        for graph in self
            .processing_graph
            .iter_mut()
            .chain(
                self.input_chains
                    .iter_mut()
                    .flatten()
                    .map(|chain| &mut chain.graph),
            )
            .chain(self.output_chains.iter_mut().map(|chain| &mut chain.graph))
        {
            graph.retain_unchanged_source_transports(sources);
        }
    }

    /// The live level of input `index`, read at staging while the privacy latch
    /// is about to silence its block. Only an input whose own meter reads the
    /// native block has anything to read; a generator's chain meters its own
    /// sound.
    fn observe_live_input(&self, index: usize, source: &AudioBlock) {
        if self.input_meter_sources.get(index) == Some(&InputMeterSource::Native) {
            if let Some(meter) = self.input_meters.get(index) {
                meter.observe(source);
            }
        }
    }

    /// The mutes and the privacy latch right now, for one quantum to act on.
    fn take_mutes(&self) -> QuantumMutes {
        QuantumMutes::take(&self.input_stamps, &self.privacy_mute)
    }

    /// The inputs that feed each shared output chain. Chains are prepared in
    /// dependency order, so every chain a chain reads comes before it. A chain
    /// that reads the mixed output (or nothing) has no known feeds and is
    /// never cleared.
    fn compute_chain_feeds(&self) -> Vec<Vec<usize>> {
        self.compute_feeds(false)
    }

    /// The inputs whose sound can be in what each chain plays, **side-chain keys
    /// included** (a keyed plugin's output carries the key's sound). Only the
    /// delay lines use it: a muted key must empty them. It is kept apart from
    /// [`Self::compute_chain_feeds`], which decides what a mute silences, because
    /// a muted key does not silence the chain it keys (the plugin still plays its
    /// own input). A Duck's key is not here: it carries a level, not sound.
    fn compute_line_feeds(&self) -> Vec<Vec<usize>> {
        self.compute_feeds(true)
    }

    fn compute_feeds(&self, with_keys: bool) -> Vec<Vec<usize>> {
        let mut feeds: Vec<Vec<usize>> = Vec::with_capacity(self.output_chains.len());
        for chain in &self.output_chains {
            let mut inputs = Vec::new();
            let mut known = true;
            let mut add = |source: OutputBranchSource, feeds: &[Vec<usize>]| match source {
                OutputBranchSource::Input(index) => inputs.push(index),
                OutputBranchSource::Chain(other) => match feeds.get(other) {
                    Some(from) if !from.is_empty() => inputs.extend(from.iter().copied()),
                    _ => known = false,
                },
                OutputBranchSource::Mixed => known = false,
            };
            match &chain.convergence {
                Some(convergence) => {
                    for source in &convergence.sources {
                        add(*source, &feeds);
                    }
                }
                None => add(chain.source, &feeds),
            }
            if with_keys {
                if let Some(key) = chain.sidechain.as_ref().and_then(|key| key.source) {
                    add(key, &feeds);
                }
            }
            inputs.sort_unstable();
            inputs.dedup();
            feeds.push(if known { inputs } else { Vec::new() });
        }
        feeds
    }

    /// Whether every input that feeds output chain `index` is muted.
    fn chain_is_silenced(&self, mutes: &QuantumMutes, index: usize) -> bool {
        self.chain_fed_by.get(index).is_some_and(|inputs| {
            !inputs.is_empty() && inputs.iter().all(|i| mutes.input_muted(*i))
        })
    }

    /// Tells each feed delay line which inputs reach it (control time), so a
    /// mute of one of them empties the line.
    fn bind_feed_delays(&mut self) {
        let input_count = self.input_stamps.len();
        let mut fed_by: Vec<Vec<Vec<usize>>> = Vec::with_capacity(self.output_chains.len());
        for chain in &self.output_chains {
            let mut per_feed = Vec::new();
            if let Some(convergence) = &chain.convergence {
                for source in &convergence.sources {
                    per_feed.push(match source {
                        OutputBranchSource::Input(index) => vec![*index],
                        OutputBranchSource::Chain(other) => {
                            self.line_fed_by.get(*other).cloned().unwrap_or_default()
                        }
                        OutputBranchSource::Mixed => Vec::new(),
                    });
                }
            }
            fed_by.push(per_feed);
        }
        for (chain, per_feed) in self.output_chains.iter_mut().zip(fed_by) {
            if let Some(convergence) = &mut chain.convergence {
                for (delay, inputs) in convergence.delays.iter_mut().zip(per_feed) {
                    if let Some(delay) = delay {
                        delay.set_fed_by(&inputs, input_count);
                    }
                }
            }
        }
    }

    /// Adopt the owner's per-input mute flags (control time). A generator's
    /// stage gets its own flag so its meter, and a Duck keyed on it, also see
    /// silence.
    fn bind_input_mutes(&mut self, mutes: &[Arc<AtomicBool>], stamps: &[Arc<MuteStamp>]) {
        self.input_mutes = mutes.to_vec();
        self.input_stamps = stamps.to_vec();
        self.chain_fed_by = self.compute_chain_feeds();
        self.line_fed_by = self.compute_line_feeds();
        self.bind_feed_delays();
        for (index, flag) in mutes.iter().enumerate() {
            let Some(node_id) = self.input_node_ids.get(index) else {
                continue;
            };
            match self.input_meter_sources.get(index) {
                Some(InputMeterSource::InputChain) => {
                    if let Some(Some(chain)) = self.input_chains.get_mut(index) {
                        chain.graph.bind_source_mute(node_id, flag);
                    }
                }
                Some(InputMeterSource::OutputChain(chain)) => {
                    if let Some(chain) = self.output_chains.get_mut(*chain) {
                        chain.graph.bind_source_mute(node_id, flag);
                    }
                }
                Some(InputMeterSource::Native) | None => {}
            }
        }
    }

    fn capture_input_branches(&self, input_index: usize, source: &AudioBlock) {
        for branch in &self.input_output_branches {
            if branch.input_index == input_index {
                let copied = branch.block.try_with(|block| block.copy_from(source));
                branch
                    .ready
                    .store(matches!(copied, Some(Ok(()))), Ordering::Release);
            }
        }
    }

    fn output_source_channels(&self, index: usize, mixed_channels: usize) -> usize {
        match self.output_sources[index] {
            OutputBranchSource::Mixed => mixed_channels,
            OutputBranchSource::Input(input) => self
                .input_output_branches
                .iter()
                .find(|branch| branch.input_index == input)
                .map_or(0, |branch| branch.channels),
            OutputBranchSource::Chain(chain) => self.output_chains[chain].channels,
        }
    }

    fn with_output_source<R>(
        &self,
        source: OutputBranchSource,
        mixed: &AudioBlock,
        read: impl FnOnce(&AudioBlock) -> R,
    ) -> Option<R> {
        match source {
            OutputBranchSource::Mixed => Some(read(mixed)),
            OutputBranchSource::Input(input) => {
                let branch = self
                    .input_output_branches
                    .iter()
                    .find(|branch| branch.input_index == input)?;
                if !branch.ready.load(Ordering::Acquire) {
                    return None;
                }
                branch.block.try_with(|block| read(block))
            }
            OutputBranchSource::Chain(index) => {
                let chain = &self.output_chains[index];
                if !chain.ready.load(Ordering::Acquire) {
                    return None;
                }
                chain.block.try_with(|block| read(block))
            }
        }
    }

    fn prepare_output_chains(
        &self,
        mutes: &QuantumMutes,
        mixed: &AudioBlock,
    ) -> Result<(), BlockError> {
        for switch in &self.output_switches {
            switch.advance(mixed.frames());
        }
        // Clear readiness for this quantum before any dependency is read.
        for chain in &self.output_chains {
            chain.ready.store(false, Ordering::Release);
        }
        // A feed delay line holds sound from before a mute or a privacy change:
        // it is told the counts of both and which quantum this is.
        let delay_quantum = feed_delay::DelayQuantum {
            mutes,
            sequence: self
                .quantum_sequence
                .fetch_add(1, Ordering::AcqRel)
                .wrapping_add(1),
        };
        for (chain_index, chain) in self.output_chains.iter().enumerate() {
            let processed = chain.block.try_with(|block| {
                if let Some(convergence) = &chain.convergence {
                    block.clear();
                    let fade = convergence
                        .switch
                        .as_ref()
                        .map(|switch| switch.advance(block.frames()));
                    for (index, source) in convergence.sources.iter().enumerate() {
                        let (start, end) = match (&convergence.switch, fade) {
                            (Some(switch), Some((start, end))) => (
                                InputSwitchState::gain(switch.sides[index], start),
                                InputSwitchState::gain(switch.sides[index], end),
                            ),
                            _ => (1.0, 1.0),
                        };
                        if let Some(Some(delay)) = convergence.delays.get(index) {
                            // An aligned feed waits in its own line; a parent
                            // that is not there is a quantum of silence in it.
                            let mut source_block = |source: Option<&AudioBlock>| {
                                delay.mix(
                                    &convergence.mixer,
                                    block,
                                    index,
                                    source,
                                    (start, end),
                                    delay_quantum,
                                )
                            };
                            let result = self
                                .with_output_source(*source, mixed, |source| {
                                    source_block(Some(source))
                                })
                                .unwrap_or_else(|| source_block(None));
                            if result.is_err() {
                                return Some(Err(BlockError::ShapeMismatch));
                            }
                            continue;
                        }
                        // Unavailable parents contribute silence for this quantum.
                        if let Some(result) = self.with_output_source(*source, mixed, |source| {
                            convergence
                                .mixer
                                .mix_input_ramped(block, index, source, start, end)
                        }) {
                            if result.is_err() {
                                return Some(Err(BlockError::ShapeMismatch));
                            }
                        }
                    }
                    block.sanitize_non_finite();
                    convergence.meter.observe(block);
                    return Some(Ok::<_, BlockError>(()));
                }
                let mapped = self.with_output_source(chain.source, mixed, |source| {
                    block.map_from(source, &chain.entry_matrix)
                })?;
                if let Err(error) = mapped {
                    return Some(Err(error));
                }
                if let Some(key) = &chain.sidechain {
                    let processed = key.block.try_with(|key_block| {
                        key_block.clear();
                        if let Some(source) = key.source {
                            let Some(result) = self.with_output_source(source, mixed, |source| {
                                key_block.map_from(source, &key.matrix)
                            }) else {
                                block.clear();
                                return Ok(());
                            };
                            result?;
                        }
                        chain.graph.process_with_sidechain(block, Some(key_block));
                        Ok::<(), BlockError>(())
                    });
                    match processed {
                        Some(Ok(())) => {}
                        Some(Err(error)) => return Some(Err(error)),
                        None => block.clear(),
                    }
                } else {
                    chain.graph.process(block);
                }
                // The tools of a muted input (a Delay's tail, however many
                // tools it passes through) end here too: a chain is silent
                // once every input that feeds it is.
                if self.chain_is_silenced(mutes, chain_index) {
                    block.clear();
                }
                if let Some(gate) = &chain.gate {
                    self.apply_switch_gate(gate, block);
                }
                Some(Ok::<(), BlockError>(()))
            });
            if let Some(Some(result)) = processed {
                result?;
                chain.ready.store(true, Ordering::Release);
            }
        }
        Ok(())
    }

    fn map_output(
        &self,
        mutes: &QuantumMutes,
        index: usize,
        destination: &mut AudioBlock,
        mixed: &AudioBlock,
    ) -> Result<(), BlockError> {
        destination.clear();
        if let Some(result) = self.with_output_source(self.output_sources[index], mixed, |source| {
            destination.map_from(source, &self.output_matrices[index])
        }) {
            result?;
        }
        // The side chains already gate (and fade) their signal. A sink only
        // silences a side that is fully closed for the whole quantum, which
        // also mutes what tools after it add (tails, plugin noise) without
        // fading twice.
        if self.output_gates[index]
            .iter()
            .any(|gate| self.switch_gate_gains(gate) == (0.0, 0.0))
        {
            destination.clear();
        }
        // Branch DSP may generate or retain audio even with a muted input.
        // Enforce privacy after every branch, including pre-Mixer captures.
        if mutes.privacy_muted() {
            destination.clear();
        }
        Ok(())
    }

    /// Scale `block` by one Output Switch side's gain for this quantum,
    /// ramping across the block while the switch moves.
    fn apply_switch_gate(&self, gate: &OutputSwitchGate, block: &mut AudioBlock) {
        match self.switch_gate_gains(gate) {
            // Steady state: nothing to do, or silence.
            (1.0, 1.0) => {}
            (0.0, 0.0) => block.clear(),
            _ => {
                let switch = &self.output_switches[gate.switch];
                let start = f32::from_bits(switch.block_start.load(Ordering::Relaxed));
                let end = f32::from_bits(switch.block_end.load(Ordering::Relaxed));
                let frames = block.frames();
                for channel in 0..block.channels() {
                    if let Some(samples) = block.channel_mut(channel) {
                        for (frame, sample) in samples.iter_mut().enumerate() {
                            let position = if frames <= 1 {
                                end
                            } else {
                                start + (end - start) * frame as f32 / (frames - 1) as f32
                            };
                            *sample *= OutputSwitchState::gain(position, gate.side_b);
                        }
                    }
                }
            }
        }
    }

    /// One switch side's gain at the start and end of this quantum.
    fn switch_gate_gains(&self, gate: &OutputSwitchGate) -> (f32, f32) {
        if gate.muted {
            return (0.0, 0.0);
        }
        let switch = &self.output_switches[gate.switch];
        let start = f32::from_bits(switch.block_start.load(Ordering::Relaxed));
        let end = f32::from_bits(switch.block_end.load(Ordering::Relaxed));
        (
            OutputSwitchState::gain(start, gate.side_b),
            OutputSwitchState::gain(end, gate.side_b),
        )
    }

    /// Mix all inputs into a cleared scratch block, running any per-input
    /// chain first. A chain whose block is momentarily unavailable leaves
    /// that input silent for the quantum instead of waiting.
    fn mix_inputs(
        &self,
        mutes: &QuantumMutes,
        mixer_scratch: &mut AudioBlock,
        sources: &[AudioBlock],
    ) -> Result<(), MixerError> {
        if sources.len() != self.mixer.input_count() || self.input_chains.len() != sources.len() {
            return Err(MixerError::InputCount);
        }
        mixer_scratch.clear();
        for branch in &self.input_output_branches {
            branch.ready.store(false, Ordering::Release);
        }
        let fade = self
            .input_switch
            .as_ref()
            .map(|switch| switch.advance(mixer_scratch.frames()));
        let gains = |index: usize| match (&self.input_switch, fade) {
            (Some(switch), Some((start, end))) => {
                let side_b = switch.sides.get(index).copied().unwrap_or(false);
                (
                    InputSwitchState::gain(side_b, start),
                    InputSwitchState::gain(side_b, end),
                )
            }
            _ => (1.0, 1.0),
        };
        for (index, (source, chain)) in sources.iter().zip(&self.input_chains).enumerate() {
            // A generator's native input is only silent pacing; its chain's
            // generator stage meters the rendered sound.
            // Under the privacy latch the staging step has already read the
            // live level of an input that is not itself muted
            // (`observe_live_input`); this block is silence.
            let observed_at_staging = mutes.privacy_muted() && !mutes.input_muted(index);
            if self.input_meter_sources[index] == InputMeterSource::Native && !observed_at_staging {
                self.input_meters[index].observe(source);
            }
            let (start_gain, end_gain) = gains(index);
            match chain {
                None => {
                    self.capture_input_branches(index, source);
                    self.mixer.mix_input_ramped(
                        mixer_scratch,
                        index,
                        source,
                        start_gain,
                        end_gain,
                    )?;
                }
                Some(chain) => {
                    let mixed = chain.block.try_with(|block| {
                        block
                            .map_from(source, &chain.entry_matrix)
                            .map_err(MixerError::Block)?;
                        chain.graph.process(block);
                        // A muted input ends here: no tail of its own tools
                        // (a Delay) and no generator sound reaches a Mixer, an
                        // output or a Recorder.
                        if mutes.input_muted(index) {
                            block.clear();
                        }
                        self.capture_input_branches(index, block);
                        self.mixer.mix_input_ramped(
                            mixer_scratch,
                            index,
                            block,
                            start_gain,
                            end_gain,
                        )
                    });
                    if let Some(result) = mixed {
                        result?;
                    }
                }
            }
        }
        mixer_scratch.sanitize_non_finite();
        self.mixer_meter.observe(mixer_scratch);
        Ok(())
    }

    pub fn generation(&self) -> RuntimeGeneration {
        self.generation
    }

    pub fn input_count(&self) -> usize {
        self.mixer.input_count()
    }

    /// Channel count of the converged signal (the Mixer output, or the
    /// direct source's first stage), which the shared chain processes.
    pub fn mixer_channels(&self) -> usize {
        self.mixer.output_channels
    }

    /// Return the validated source-node order used by the mixer input
    /// matrices. Native adapters bind exact endpoint identities to this order.
    pub fn input_node_ids(&self) -> &[audiorouter_domain::EntityId] {
        &self.input_node_ids
    }

    pub fn branch_count(&self) -> usize {
        self.output_matrices.len()
    }

    /// Return the validated destination-node order used by branch matrices.
    /// Adapters use this identity to bind physical, virtual, and tool
    /// consumers without guessing from endpoint enumeration order.
    pub fn output_node_ids(&self) -> &[audiorouter_domain::EntityId] {
        &self.output_node_ids
    }

    /// Publish source, output and Mixer levels for Duck triggers; tool chains
    /// link their own stage meters when compiled. A generator's chain already
    /// publishes its generator stage, so its silent input meter is not linked
    /// (two meters on one level would alternate sound and silence).
    fn link_node_levels(&self, session_id: &str) {
        for convergence in self
            .output_chains
            .iter()
            .filter_map(|chain| chain.convergence.as_ref())
        {
            convergence
                .meter
                .publish_to(node_level_for(session_id, convergence.node_id.as_str()));
        }
        for (node_id, meter) in self
            .input_node_ids
            .iter()
            .zip(&self.input_meters)
            .zip(&self.input_meter_sources)
            .filter(|(_, source)| **source == InputMeterSource::Native)
            .map(|(input, _)| input)
            .chain(self.output_node_ids.iter().zip(&self.output_meters))
            .chain(
                self.mixer_node_id
                    .iter()
                    .zip(std::iter::once(&self.mixer_meter)),
            )
        {
            meter.publish_to(node_level_for(session_id, node_id.as_str()));
        }
    }

    /// Reset every compiled copy of an authored Meter, without changing audio.
    pub fn reset_meter_for_node(&self, node_id: &audiorouter_domain::EntityId) -> bool {
        self.processing_graph
            .iter()
            .chain(self.input_chains.iter().flatten().map(|chain| &chain.graph))
            .chain(self.output_chains.iter().map(|chain| &chain.graph))
            .fold(false, |found, graph| {
                graph.reset_meter_for_node(node_id) | found
            })
    }

    /// Actual prepared source, tool and mapped destination levels.
    pub fn meter_snapshot_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<BlockMeterSnapshot> {
        if let Some(index) = self.input_node_ids.iter().position(|id| id == node_id) {
            // A generator's level is its own stage (stage 0 of its chain),
            // read before any tool after it, not the silent pacing input.
            let chain = match self.input_meter_sources[index] {
                InputMeterSource::Native => None,
                InputMeterSource::InputChain => {
                    self.input_chains[index].as_ref().map(|chain| &chain.graph)
                }
                InputMeterSource::OutputChain(chain) => {
                    self.output_chains.get(chain).map(|chain| &chain.graph)
                }
            };
            return chain
                .and_then(|graph| graph.meter_snapshot_for_node(node_id))
                .or_else(|| Some(self.input_meters[index].snapshot()));
        }
        if let Some(index) = self.output_node_ids.iter().position(|id| id == node_id) {
            return Some(self.output_meters[index].snapshot());
        }
        if self.mixer_node_id.as_ref() == Some(node_id) {
            return Some(self.mixer_meter.snapshot());
        }
        if let Some(convergence) = self
            .output_chains
            .iter()
            .filter_map(|chain| chain.convergence.as_ref())
            .find(|convergence| &convergence.node_id == node_id)
        {
            return Some(convergence.meter.snapshot());
        }
        self.processing_graph
            .iter()
            .chain(self.input_chains.iter().flatten().map(|chain| &chain.graph))
            .chain(self.output_chains.iter().map(|chain| &chain.graph))
            .find_map(|graph| graph.meter_snapshot_for_node(node_id))
    }

    /// Read processor telemetry for a node in the shared post-mixer chain
    /// (the bounded linear path between the mixer and its branches). `None`
    /// for a mixer input/output/branch node, an unknown node, or a chain
    /// node that is not a dynamics processor.
    pub fn processor_telemetry_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<ProcessorTelemetry> {
        self.processing_graph
            .iter()
            .chain(self.input_chains.iter().flatten().map(|chain| &chain.graph))
            .chain(self.output_chains.iter().map(|chain| &chain.graph))
            .find_map(|graph| graph.processor_telemetry_for_node(node_id))
    }

    /// Read isolated-worker plugin health for a node in the shared
    /// post-mixer chain or a per-input chain, the same best-effort
    /// diagnostics read as the single-chain graph's `plugin_health_for_node`.
    pub fn plugin_health_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<PluginWorkerHealth> {
        self.processing_graph
            .iter()
            .chain(self.input_chains.iter().flatten().map(|chain| &chain.graph))
            .chain(self.output_chains.iter().map(|chain| &chain.graph))
            .find_map(|graph| graph.plugin_health_for_node(node_id))
    }

    /// Measured timing of a node in the shared chain or an input chain.
    pub fn stage_timing_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<StageTiming> {
        self.processing_graph
            .iter()
            .chain(self.input_chains.iter().flatten().map(|chain| &chain.graph))
            .chain(self.output_chains.iter().map(|chain| &chain.graph))
            .find_map(|graph| graph.stage_timing_for_node(node_id))
    }

    /// Transport handle for a Test Signal feeding a Mixer input.
    pub fn test_signal_source_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<TestSignalSource>> {
        self.input_chains
            .iter()
            .flatten()
            .map(|chain| &chain.graph)
            .chain(self.output_chains.iter().map(|chain| &chain.graph))
            .find_map(|graph| graph.test_signal_source_for_node(node_id))
    }

    /// Transport handle for an Audio File feeding a Mixer input.
    pub fn audio_file_source_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<AudioFileSource>> {
        self.input_chains
            .iter()
            .flatten()
            .map(|chain| &chain.graph)
            .chain(self.output_chains.iter().map(|chain| &chain.graph))
            .find_map(|graph| graph.audio_file_source_for_node(node_id))
    }

    /// Trigger handle for a Soundboard feeding a Mixer input.
    pub fn soundboard_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<SoundboardSource>> {
        self.input_chains
            .iter()
            .flatten()
            .map(|chain| &chain.graph)
            .chain(self.output_chains.iter().map(|chain| &chain.graph))
            .find_map(|graph| graph.soundboard_for_node(node_id))
    }

    /// Fun Voice Changer processor of a node in any chain.
    pub fn voice_changer_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<VoiceChangerState>> {
        self.processing_graph
            .iter()
            .chain(self.input_chains.iter().flatten().map(|chain| &chain.graph))
            .chain(self.output_chains.iter().map(|chain| &chain.graph))
            .find_map(|graph| graph.voice_changer_for_node(node_id))
    }

    /// Take over the Fun Voice Changer processors of the graph this one
    /// replaces while playing, wherever each node now sits.
    fn carry_voice_changers_from(&mut self, previous: &Self) {
        let find =
            |node_id: &audiorouter_domain::EntityId| previous.voice_changer_for_node(node_id);
        if let Some(graph) = &mut self.processing_graph {
            graph.carry_voice_changers(&find);
        }
        for chain in self.input_chains.iter_mut().flatten() {
            chain.graph.carry_voice_changers(&find);
        }
        for chain in &mut self.output_chains {
            chain.graph.carry_voice_changers(&find);
        }
    }

    /// Learned noise profile of a learning Denoise node in any chain.
    pub fn noise_profile_for_node(&self, node_id: &audiorouter_domain::EntityId) -> Option<String> {
        self.processing_graph
            .iter()
            .chain(self.input_chains.iter().flatten().map(|chain| &chain.graph))
            .chain(self.output_chains.iter().map(|chain| &chain.graph))
            .find_map(|graph| graph.noise_profile_for_node(node_id))
    }

    /// Live band levels of a FIR Filter Hz node in any chain.
    pub fn spectrum_levels_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<SpectrumLevels> {
        self.processing_graph
            .iter()
            .chain(self.input_chains.iter().flatten().map(|chain| &chain.graph))
            .chain(self.output_chains.iter().map(|chain| &chain.graph))
            .find_map(|graph| graph.spectrum_levels_for_node(node_id))
    }

    pub fn process(
        &self,
        sources: &[AudioBlock],
        mixer_scratch: &mut AudioBlock,
        destinations: &mut [&mut AudioBlock],
    ) -> Result<(), MixerFanoutError> {
        let mutes = self.take_mutes();
        self.process_at(&mutes, sources, mixer_scratch, destinations)
    }

    /// [`Self::process`] with the mutes of a quantum already read, so the
    /// staging that came before and every stage after see the same moment.
    pub(crate) fn process_at(
        &self,
        mutes: &QuantumMutes,
        sources: &[AudioBlock],
        mixer_scratch: &mut AudioBlock,
        destinations: &mut [&mut AudioBlock],
    ) -> Result<(), MixerFanoutError> {
        if destinations.len() != self.output_matrices.len() {
            return Err(MixerFanoutError::BranchCount);
        }
        if sources.iter().any(|source| {
            source.generation() != 0 && source.generation() != self.generation.value()
        }) {
            return Err(MixerFanoutError::StaleGeneration);
        }
        if destinations
            .iter()
            .zip(&self.output_matrices)
            .enumerate()
            .any(|(index, (destination, matrix))| {
                matrix.len()
                    != destination.channels()
                        * self.output_source_channels(index, mixer_scratch.channels())
                    || destination.frames() != mixer_scratch.frames()
            })
        {
            return Err(MixerFanoutError::Block(BlockError::ShapeMismatch));
        }
        self.mix_inputs(mutes, mixer_scratch, sources)
            .map_err(MixerFanoutError::Mixer)?;
        if let Some(processing_graph) = &self.processing_graph {
            processing_graph.process(mixer_scratch);
        }
        self.prepare_output_chains(mutes, mixer_scratch)
            .map_err(MixerFanoutError::Block)?;
        if mutes.privacy_muted() {
            mixer_scratch.clear();
        }
        for (index, destination) in destinations.iter_mut().enumerate() {
            self.map_output(mutes, index, destination, mixer_scratch)
                .map_err(MixerFanoutError::Block)?;
            destination.sanitize_non_finite();
            self.output_meters[index].observe(destination);
        }
        Ok(())
    }

    /// Process one mixed quantum directly into independent bounded output
    /// rings. Each branch owns its acquire/submit attempt: a full or
    /// unavailable destination is dropped and does not block or suppress the
    /// other branches. All ring storage is supplied by the caller and this
    /// method performs no allocation, waiting, endpoint access, or logging.
    pub fn process_to_rings(
        &self,
        sources: &[AudioBlock],
        mixer_scratch: &mut AudioBlock,
        destinations: &[&AudioBlockRing],
    ) -> Result<usize, MixerFanoutError> {
        let mutes = self.take_mutes();
        self.process_to_rings_at(&mutes, sources, mixer_scratch, destinations)
    }

    /// [`Self::process_to_rings`] with the mutes of a quantum already read.
    pub(crate) fn process_to_rings_at(
        &self,
        mutes: &QuantumMutes,
        sources: &[AudioBlock],
        mixer_scratch: &mut AudioBlock,
        destinations: &[&AudioBlockRing],
    ) -> Result<usize, MixerFanoutError> {
        if destinations.len() != self.output_matrices.len() {
            return Err(MixerFanoutError::BranchCount);
        }
        if sources.iter().any(|source| {
            source.generation() != 0 && source.generation() != self.generation.value()
        }) {
            return Err(MixerFanoutError::StaleGeneration);
        }
        if destinations
            .iter()
            .zip(&self.output_matrices)
            .enumerate()
            .any(|(index, (destination, matrix))| {
                matrix.len()
                    != destination.channels()
                        * self.output_source_channels(index, mixer_scratch.channels())
                    || destination.frames() != mixer_scratch.frames()
            })
        {
            return Err(MixerFanoutError::Block(BlockError::ShapeMismatch));
        }
        self.mix_inputs(mutes, mixer_scratch, sources)
            .map_err(MixerFanoutError::Mixer)?;
        if let Some(processing_graph) = &self.processing_graph {
            processing_graph.process(mixer_scratch);
        }
        self.prepare_output_chains(mutes, mixer_scratch)
            .map_err(MixerFanoutError::Block)?;
        if mutes.privacy_muted() {
            mixer_scratch.clear();
        }
        let mut delivered = 0;
        for (index, destination) in destinations.iter().enumerate() {
            let Some(mut block) = destination.try_acquire() else {
                destination.record_full_drop();
                continue;
            };
            if self
                .map_output(mutes, index, &mut block, mixer_scratch)
                .is_err()
            {
                let _ = destination.try_recycle(block);
                return Err(MixerFanoutError::Block(BlockError::ShapeMismatch));
            }
            block.sanitize_non_finite();
            block.generation = self.generation.value();
            self.output_meters[index].observe(&block);
            if destination.try_submit(block).is_ok() {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Process one mixed quantum into independent output rings and notify
    /// the prebuilt tap set belonging to each branch. A tap observes only
    /// its branch after channel mapping, before the ring ownership transfer.
    pub fn process_to_rings_with_tap_sets(
        &self,
        sources: &[AudioBlock],
        mixer_scratch: &mut AudioBlock,
        destinations: &[&AudioBlockRing],
        tap_sets: &[&AudioTapSet],
        start_frame: u64,
    ) -> Result<usize, MixerFanoutError> {
        let mutes = self.take_mutes();
        self.process_to_rings_with_tap_sets_at(
            &mutes,
            sources,
            mixer_scratch,
            destinations,
            tap_sets,
            start_frame,
        )
    }

    /// [`Self::process_to_rings_with_tap_sets`] with the mutes of a quantum
    /// already read.
    pub(crate) fn process_to_rings_with_tap_sets_at(
        &self,
        mutes: &QuantumMutes,
        sources: &[AudioBlock],
        mixer_scratch: &mut AudioBlock,
        destinations: &[&AudioBlockRing],
        tap_sets: &[&AudioTapSet],
        start_frame: u64,
    ) -> Result<usize, MixerFanoutError> {
        if destinations.len() != self.output_matrices.len() || tap_sets.len() != destinations.len()
        {
            return Err(MixerFanoutError::BranchCount);
        }
        if sources.iter().any(|source| {
            source.generation() != 0 && source.generation() != self.generation.value()
        }) {
            return Err(MixerFanoutError::StaleGeneration);
        }
        if destinations
            .iter()
            .zip(&self.output_matrices)
            .enumerate()
            .any(|(index, (destination, matrix))| {
                matrix.len()
                    != destination.channels()
                        * self.output_source_channels(index, mixer_scratch.channels())
                    || destination.frames() != mixer_scratch.frames()
            })
        {
            return Err(MixerFanoutError::Block(BlockError::ShapeMismatch));
        }
        self.mix_inputs(mutes, mixer_scratch, sources)
            .map_err(MixerFanoutError::Mixer)?;
        if let Some(processing_graph) = &self.processing_graph {
            processing_graph.process(mixer_scratch);
        }
        self.prepare_output_chains(mutes, mixer_scratch)
            .map_err(MixerFanoutError::Block)?;
        if mutes.privacy_muted() {
            mixer_scratch.clear();
        }
        let mut delivered = 0;
        for (index, (destination, tap_set)) in destinations.iter().zip(tap_sets).enumerate() {
            let Some(mut block) = destination.try_acquire() else {
                destination.record_full_drop();
                continue;
            };
            if self
                .map_output(mutes, index, &mut block, mixer_scratch)
                .is_err()
            {
                let _ = destination.try_recycle(block);
                return Err(MixerFanoutError::Block(BlockError::ShapeMismatch));
            }
            block.sanitize_non_finite();
            block.generation = self.generation.value();
            self.output_meters[index].observe(&block);
            tap_set.notify(start_frame, &block);
            if destination.try_submit(block).is_ok() {
                delivered += 1;
            }
        }
        Ok(delivered)
    }
}

/// Realtime adapter for one or more prepared independent paths, each a
/// multi-input/many-output graph. Each input has a fixed-shape bounded ring.
/// A path processes only when every one of its own inputs has a complete
/// generation-matched quantum, so a temporarily missing input cannot mix
/// quanta from different positions in time, and one path's device clock
/// never paces another path. Output rings remain owned by the endpoint
/// adapter and are supplied as a prebuilt slice in native output order,
/// allowing physical, virtual, recorder, or tool consumers to choose their
/// own lifecycle without putting that ownership in the callback.
pub struct RealtimeMixerFanout {
    paths: Vec<RealtimePath>,
    inputs: Vec<AudioBlockRing>,
    pending_inputs: Vec<Option<AudioBlock>>,
    sources: Vec<AudioBlock>,
    /// One flag per input: while set, the input delivers exact silence to
    /// everything downstream (see [`Self::set_input_muted`]). Owned here, not
    /// by a graph, so a recompiled or replaced graph cannot lose it.
    input_mutes: Vec<Arc<AtomicBool>>,
    /// The change counts of those mutes: what every quantum actually reads.
    /// The count is the state (odd is muted), so a mute that came and went
    /// between two quanta is still seen, and the flag above is only a copy for
    /// the stages inside chains.
    input_stamps: Vec<Arc<MuteStamp>>,
    input_node_ids: Vec<audiorouter_domain::EntityId>,
    output_node_ids: Vec<audiorouter_domain::EntityId>,
    branch_count: usize,
}

/// One path's prepared graph, its slice of the shared input list, the
/// native output position of each of its branches, and its scratch block.
struct RealtimePath {
    graph: CompiledMixerFanoutGraph,
    inputs: std::ops::Range<usize>,
    outputs: Vec<usize>,
    mixer_scratch: AudioBlock,
    /// This path's own timeline: the start frame of its next quantum. Paths
    /// run on independent device clocks, so the caller's shared output
    /// timeline (which advances when any path delivers) would show gaps to
    /// this path's taps. Starts from the shared timeline on the first pass
    /// and is kept across in-place graph replacement.
    next_frame: Option<u64>,
}

/// Move one coherent quantum from every input of a path into its staged
/// source blocks, or report that some input is not ready yet. A muted input is
/// drained like any other (timing and ring accounting do not change) and its
/// staged block is cleared here, before any meter, Duck key, tap, plugin key
/// or output can see it.
///
/// The privacy latch silences the same inputs, in the same snapshot (finding
/// F40): every tool, tap, key and Mixer after staging takes silence, so no
/// sound captured while the latch is on can be held by a tool and played after
/// it is released (a Delay, a lookahead, a Time Shift buffer). The one thing
/// that still reads the live microphone is the input's own level meter, which
/// `observe_live` is handed before the block is cleared: a privacy mute must
/// not hide measured signal flow, and a Duck keyed on that level behaves as it
/// did. The final-output clear stays as it was.
fn stage_path_inputs(
    inputs: &[AudioBlockRing],
    pending_inputs: &mut [Option<AudioBlock>],
    sources: &mut [AudioBlock],
    mutes: &QuantumMutes,
    generation: u64,
    observe_live: &dyn Fn(usize, &AudioBlock),
) -> bool {
    for (ring, pending) in inputs.iter().zip(pending_inputs.iter_mut()) {
        if pending.is_none() {
            *pending = ring.try_receive_generation(generation);
        }
    }
    if pending_inputs.iter().any(Option::is_none) {
        return false;
    }
    for ((ring, pending), source) in inputs
        .iter()
        .zip(pending_inputs.iter_mut())
        .zip(sources.iter_mut())
    {
        let Some(incoming) = pending.take() else {
            return false;
        };
        let previous = std::mem::replace(source, incoming);
        let _ = ring.try_recycle(previous);
    }
    for (index, source) in sources.iter_mut().enumerate() {
        let muted = mutes.input_muted(index);
        if mutes.privacy_muted() && !muted {
            observe_live(index, source);
        }
        if muted || mutes.privacy_muted() {
            source.clear();
        }
    }
    true
}

impl RealtimeMixerFanout {
    pub fn new(
        graph: CompiledMixerFanoutGraph,
        input_capacity: usize,
        source_channels: &[usize],
        mixer_channels: usize,
        frames: usize,
    ) -> Result<Self, QueueError> {
        if mixer_channels != graph.mixer_channels() {
            return Err(QueueError::InvalidShape);
        }
        Self::from_paths(
            CompiledPathSet::single(graph),
            input_capacity,
            source_channels,
            frames,
        )
    }

    /// Prepare every path of a compiled path set. `source_channels` lists
    /// each native input's channel count in the set's input order.
    pub fn from_paths(
        set: CompiledPathSet,
        input_capacity: usize,
        source_channels: &[usize],
        frames: usize,
    ) -> Result<Self, QueueError> {
        if source_channels.len() != set.input_node_ids.len() || set.paths.is_empty() {
            return Err(QueueError::InvalidShape);
        }
        let mut inputs = Vec::with_capacity(source_channels.len());
        let mut sources = Vec::with_capacity(source_channels.len());
        let input_mutes = (0..source_channels.len())
            .map(|_| Arc::new(AtomicBool::new(false)))
            .collect::<Vec<_>>();
        let input_stamps = (0..source_channels.len())
            .map(|_| Arc::new(MuteStamp::default()))
            .collect::<Vec<_>>();
        for &channels in source_channels {
            inputs.push(AudioBlockRing::new(input_capacity, channels, frames)?);
            sources.push(AudioBlock::new(channels, frames).map_err(|_| QueueError::InvalidShape)?);
        }
        let pending_inputs = (0..source_channels.len()).map(|_| None).collect();
        let branch_count = set.output_node_ids.len();
        let mut paths = Vec::with_capacity(set.paths.len());
        let mut next_input = 0;
        for (mut graph, outputs) in set.paths.into_iter().zip(set.output_positions) {
            let count = graph.input_count();
            if outputs.is_empty()
                || outputs.len() > MAX_FANOUT_BRANCHES
                || outputs.iter().any(|&position| position >= branch_count)
            {
                return Err(QueueError::InvalidShape);
            }
            let mixer_scratch = AudioBlock::new(graph.mixer_channels(), frames)
                .map_err(|_| QueueError::InvalidShape)?;
            if count > MAX_PATH_INPUTS {
                return Err(QueueError::InvalidShape);
            }
            if let Some(mutes) = input_mutes.get(next_input..next_input + count) {
                graph.bind_input_mutes(mutes, &input_stamps[next_input..next_input + count]);
            }
            paths.push(RealtimePath {
                graph,
                inputs: next_input..next_input + count,
                outputs,
                mixer_scratch,
                next_frame: None,
            });
            next_input += count;
        }
        if next_input != source_channels.len()
            || paths
                .iter()
                .any(|path| path.graph.generation() != paths[0].graph.generation())
        {
            return Err(QueueError::InvalidShape);
        }
        Ok(Self {
            paths,
            inputs,
            pending_inputs,
            sources,
            input_mutes,
            input_stamps,
            input_node_ids: set.input_node_ids,
            output_node_ids: set.output_node_ids,
            branch_count,
        })
    }

    /// Silence one input by position (the order of [`Self::input_node_ids`]).
    /// While set, the input is still drained at its own pace, but its staged
    /// block is cleared before any graph code runs, so its meter, a Duck keyed
    /// on it, a Recorder tap, a plugin key and every output get exact silence.
    /// A generator's rendered sound is cleared at its own stage and again at
    /// the end of its chain. Only atomics are written; safe from the control
    /// thread while audio runs, and kept across `replace_paths`.
    pub fn set_input_muted(&self, index: usize, muted: bool) -> bool {
        match self.input_mutes.get(index) {
            Some(flag) => {
                // The count first, then the copy: whoever sees the flag has
                // already been able to see the count.
                self.input_stamps[index].set(muted);
                flag.store(muted, Ordering::Release);
                true
            }
            None => false,
        }
    }

    /// [`Self::set_input_muted`] by authored node ID. `false` for an ID that
    /// is not one of this worker's inputs.
    pub fn set_input_muted_by_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
        muted: bool,
    ) -> bool {
        match self.input_node_ids.iter().position(|id| id == node_id) {
            Some(index) => self.set_input_muted(index, muted),
            None => false,
        }
    }

    /// Whether the input with this node ID is muted. `None` for an unknown ID.
    pub fn input_muted_by_node(&self, node_id: &audiorouter_domain::EntityId) -> Option<bool> {
        let index = self.input_node_ids.iter().position(|id| id == node_id)?;
        Some(self.input_stamps[index].is_muted())
    }

    /// Replace the prepared graph with a recompiled one of the same shape
    /// (same generation, source and branch identities), for example after a
    /// Volume or Mixer input change on a running route. Called from the
    /// control thread between pumps; the input rings and staged blocks are
    /// kept, and the privacy latch carries over. A different shape needs a
    /// stopped re-preparation instead.
    pub fn replace_graph(
        &mut self,
        graph: CompiledMixerFanoutGraph,
    ) -> Result<(), MixerFanoutError> {
        self.replace_paths(CompiledPathSet::single(graph))
    }

    /// Replace every path's graph with a recompiled set of the same shape:
    /// the same paths, generation, sources, branches and output positions.
    pub fn replace_paths(&mut self, set: CompiledPathSet) -> Result<(), MixerFanoutError> {
        if set.paths.len() != self.paths.len()
            || set.input_node_ids != self.input_node_ids
            || set.output_node_ids != self.output_node_ids
            || set
                .paths
                .iter()
                .zip(&set.output_positions)
                .zip(&self.paths)
                .any(|((graph, outputs), current)| {
                    graph.generation() != current.graph.generation()
                        || graph.input_node_ids() != current.graph.input_node_ids()
                        || graph.output_node_ids() != current.graph.output_node_ids()
                        || graph.mixer_channels() != current.graph.mixer_channels()
                        || *outputs != current.outputs
                })
        {
            return Err(MixerFanoutError::BranchCount);
        }
        for (mut graph, path) in set.paths.into_iter().zip(&mut self.paths) {
            // The new graph adopts this worker's mutes before it can run.
            graph.bind_input_mutes(
                &self.input_mutes[path.inputs.clone()],
                &self.input_stamps[path.inputs.clone()],
            );
            graph.carry_voice_changers_from(&path.graph);
            // The latch itself carries over. The delay lines do not: a replacement
            // graph starts with empty lines, so nothing a line recorded while its
            // feed was silent can come out of it.
            graph.privacy_mute.adopt(&path.graph.privacy_mute);
            if let (Some(next), Some(previous)) = (&graph.input_switch, &path.graph.input_switch) {
                next.position
                    .store(previous.position.load(Ordering::Relaxed), Ordering::Relaxed);
            }
            for next in &graph.output_switches {
                if let Some(previous) = path
                    .graph
                    .output_switches
                    .iter()
                    .find(|previous| previous.node_id == next.node_id)
                {
                    let position = previous.position.load(Ordering::Relaxed);
                    next.position.store(position, Ordering::Relaxed);
                    next.block_start.store(position, Ordering::Relaxed);
                    next.block_end.store(position, Ordering::Relaxed);
                }
            }
            for next in graph
                .output_chains
                .iter()
                .filter_map(|chain| chain.convergence.as_ref())
            {
                if let Some(previous) = path
                    .graph
                    .output_chains
                    .iter()
                    .filter_map(|chain| chain.convergence.as_ref())
                    .find(|previous| previous.node_id == next.node_id)
                {
                    if let (Some(next), Some(previous)) = (&next.switch, &previous.switch) {
                        next.position
                            .store(previous.position.load(Ordering::Relaxed), Ordering::Relaxed);
                    }
                }
            }
            path.graph = graph;
        }
        Ok(())
    }

    /// Apply the process-local privacy latch to every branch of every path
    /// after shared DSP and before physical, virtual, recorder, or tool
    /// delivery. The atomic flag is safe to update from the control plane;
    /// the block clear remains allocation-free on the realtime path.
    pub fn set_privacy_muted(&self, muted: bool) {
        for path in &self.paths {
            path.graph.privacy_mute.set_muted(muted);
        }
    }

    pub fn generation(&self) -> RuntimeGeneration {
        self.paths[0].graph.generation()
    }

    pub fn path_count(&self) -> usize {
        self.paths.len()
    }

    pub fn input_count(&self) -> usize {
        self.inputs.len()
    }

    pub fn branch_count(&self) -> usize {
        self.branch_count
    }

    pub fn input_node_ids(&self) -> &[audiorouter_domain::EntityId] {
        &self.input_node_ids
    }

    pub fn output_node_ids(&self) -> &[audiorouter_domain::EntityId] {
        &self.output_node_ids
    }

    pub fn reset_meter_for_node(&self, node_id: &audiorouter_domain::EntityId) -> bool {
        self.paths.iter().fold(false, |found, path| {
            path.graph.reset_meter_for_node(node_id) | found
        })
    }

    pub fn meter_snapshot_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<BlockMeterSnapshot> {
        self.paths
            .iter()
            .find_map(|path| path.graph.meter_snapshot_for_node(node_id))
    }

    /// Read processor telemetry by authored node identity from any path.
    /// Best-effort diagnostics read; never waits for the realtime callback.
    pub fn processor_telemetry_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<ProcessorTelemetry> {
        self.paths
            .iter()
            .find_map(|path| path.graph.processor_telemetry_for_node(node_id))
    }

    /// Read isolated-worker plugin health by authored node identity from any path.
    pub fn plugin_health_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<PluginWorkerHealth> {
        self.paths
            .iter()
            .find_map(|path| path.graph.plugin_health_for_node(node_id))
    }

    /// Measured timing of a tool node in any path.
    pub fn stage_timing_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<StageTiming> {
        self.paths
            .iter()
            .find_map(|path| path.graph.stage_timing_for_node(node_id))
    }

    /// Fun Voice Changer processor of a node in any path.
    pub fn voice_changer_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<VoiceChangerState>> {
        self.paths
            .iter()
            .find_map(|path| path.graph.voice_changer_for_node(node_id))
    }

    /// Learned noise profile of a learning Denoise node in any path.
    pub fn noise_profile_for_node(&self, node_id: &audiorouter_domain::EntityId) -> Option<String> {
        self.paths
            .iter()
            .find_map(|path| path.graph.noise_profile_for_node(node_id))
    }

    /// Live band levels of a FIR Filter Hz node in any path.
    pub fn spectrum_levels_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<SpectrumLevels> {
        self.paths
            .iter()
            .find_map(|path| path.graph.spectrum_levels_for_node(node_id))
    }

    /// Transport handle for a Test Signal feeding any path.
    pub fn test_signal_source_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<TestSignalSource>> {
        self.paths
            .iter()
            .find_map(|path| path.graph.test_signal_source_for_node(node_id))
    }

    /// Transport handle for an Audio File feeding any path.
    pub fn audio_file_source_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<AudioFileSource>> {
        self.paths
            .iter()
            .find_map(|path| path.graph.audio_file_source_for_node(node_id))
    }

    /// Trigger handle for a Soundboard feeding any path.
    pub fn soundboard_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<SoundboardSource>> {
        self.paths
            .iter()
            .find_map(|path| path.graph.soundboard_for_node(node_id))
    }

    pub fn input_ring(&self, index: usize) -> Option<&AudioBlockRing> {
        self.inputs.get(index)
    }

    /// Copy one decoded source quantum into an input-owned bounded ring. The
    /// caller retains its block; a full ring reports `Ok(false)` and never
    /// waits or allocates. Generation and shape are checked before any ring
    /// mutation so endpoint adapters cannot bypass the graph contract.
    pub fn try_submit_input(
        &self,
        index: usize,
        generation: RuntimeGeneration,
        source: &AudioBlock,
    ) -> Result<bool, MixerFanoutError> {
        if generation != self.generation() {
            return Err(MixerFanoutError::InputGeneration);
        }
        if source.generation() != 0 && source.generation() != generation.value() {
            return Err(MixerFanoutError::StaleGeneration);
        }
        let Some(ring) = self.inputs.get(index) else {
            return Err(MixerFanoutError::InputIndex);
        };
        if source.channels() != ring.channels() || source.frames() != ring.frames() {
            return Err(MixerFanoutError::Block(BlockError::ShapeMismatch));
        }
        let Some(mut destination) = ring.try_acquire() else {
            return Ok(false);
        };
        if destination.copy_from(source).is_err() {
            let _ = ring.try_recycle(destination);
            return Err(MixerFanoutError::Block(BlockError::ShapeMismatch));
        }
        destination.generation = generation.value();
        match ring.try_submit(destination) {
            Ok(()) => Ok(true),
            Err(destination) => {
                let _ = ring.try_recycle(destination);
                Ok(false)
            }
        }
    }

    /// Process each path whose inputs have a coherent quantum into its own
    /// output rings, without waiting. Returns the number of delivered
    /// branch blocks across all paths.
    pub fn process_once(
        &mut self,
        destinations: &[&AudioBlockRing],
    ) -> Result<usize, MixerFanoutError> {
        self.process_paths_to_rings(0, destinations, None)
    }

    /// Process each ready path into its branch rings and notify each
    /// branch's prebuilt tap set. This is the allocation-free seam used by
    /// native physical outputs combined with virtual/recording/tool sinks.
    pub fn process_once_to_rings_with_tap_sets(
        &mut self,
        start_frame: u64,
        destinations: &[&AudioBlockRing],
        tap_sets: &[&AudioTapSet],
    ) -> Result<usize, MixerFanoutError> {
        if tap_sets.len() != destinations.len() {
            return Err(MixerFanoutError::BranchCount);
        }
        self.process_paths_to_rings(start_frame, destinations, Some(tap_sets))
    }

    /// Shared ring delivery for every path. Each path's destinations are
    /// gathered into a fixed array by native output position; no allocation.
    fn process_paths_to_rings(
        &mut self,
        start_frame: u64,
        destinations: &[&AudioBlockRing],
        tap_sets: Option<&[&AudioTapSet]>,
    ) -> Result<usize, MixerFanoutError> {
        if destinations.len() != self.branch_count {
            return Err(MixerFanoutError::BranchCount);
        }
        let generation = self.generation().value();
        let Self {
            paths,
            inputs,
            pending_inputs,
            sources,
            input_stamps,
            ..
        } = self;
        let mut delivered = 0;
        for path in paths.iter_mut() {
            let range = path.inputs.clone();
            // One reading of the mutes and the latch serves this whole quantum.
            let mutes = QuantumMutes::take(&input_stamps[range.clone()], &path.graph.privacy_mute);
            if !stage_path_inputs(
                &inputs[range.clone()],
                &mut pending_inputs[range.clone()],
                &mut sources[range.clone()],
                &mutes,
                generation,
                &|index, block| path.graph.observe_live_input(index, block),
            ) {
                continue;
            }
            let count = path.outputs.len();
            let outputs = &path.outputs;
            // Taps see this path's own contiguous timeline (see next_frame).
            let path_frame = *path.next_frame.get_or_insert(start_frame);
            path.next_frame = Some(path_frame.saturating_add(path.mixer_scratch.frames() as u64));
            let path_destinations: [&AudioBlockRing; MAX_FANOUT_BRANCHES] =
                std::array::from_fn(|index| {
                    destinations[outputs.get(index).copied().unwrap_or(outputs[0])]
                });
            delivered += match tap_sets {
                Some(tap_sets) => {
                    let path_taps: [&AudioTapSet; MAX_FANOUT_BRANCHES] =
                        std::array::from_fn(|index| {
                            tap_sets[outputs.get(index).copied().unwrap_or(outputs[0])]
                        });
                    path.graph.process_to_rings_with_tap_sets_at(
                        &mutes,
                        &sources[range],
                        &mut path.mixer_scratch,
                        &path_destinations[..count],
                        &path_taps[..count],
                        path_frame,
                    )?
                }
                None => path.graph.process_to_rings_at(
                    &mutes,
                    &sources[range],
                    &mut path.mixer_scratch,
                    &path_destinations[..count],
                )?,
            };
        }
        Ok(delivered)
    }

    /// Stage one coherent quantum for a single-path set. The caller-owned
    /// block methods below serve one path only; several paths use rings.
    fn stage_single_path(&mut self) -> Result<Option<QuantumMutes>, MixerFanoutError> {
        if self.paths.len() != 1 {
            return Err(MixerFanoutError::BranchCount);
        }
        let generation = self.generation().value();
        let graph = &self.paths[0].graph;
        let mutes = QuantumMutes::take(&self.input_stamps, &graph.privacy_mute);
        Ok(stage_path_inputs(
            &self.inputs,
            &mut self.pending_inputs,
            &mut self.sources,
            &mutes,
            generation,
            &|index, block| graph.observe_live_input(index, block),
        )
        .then_some(mutes))
    }

    /// Process one coherent quantum into caller-owned branch blocks and
    /// notify one prebuilt tap per branch. This is the direct path for
    /// virtual capture sinks, recorders, and tool adapters that do not need a
    /// physical render ring. Blocks and tap membership must be prepared by
    /// the control boundary; this method performs no allocation, waiting, or
    /// endpoint access.
    pub fn process_once_with_taps(
        &mut self,
        start_frame: u64,
        destinations: &mut [&mut AudioBlock],
        taps: &[&dyn AudioTap],
    ) -> Result<usize, MixerFanoutError> {
        if destinations.len() != self.branch_count || taps.len() != destinations.len() {
            return Err(MixerFanoutError::BranchCount);
        }
        let Some(mutes) = self.stage_single_path()? else {
            return Ok(0);
        };
        let path = &mut self.paths[0];
        path.graph
            .process_at(&mutes, &self.sources, &mut path.mixer_scratch, destinations)?;
        for (tap, destination) in taps.iter().zip(destinations.iter()) {
            tap.on_processed_block(start_frame, destination);
        }
        Ok(destinations.len())
    }

    /// Process one coherent quantum into caller-owned branch blocks and
    /// notify a prebuilt tap set for each branch. Multiple observers may
    /// therefore share one virtual, recording, or tool branch without
    /// receiving audio from unrelated output branches.
    pub fn process_once_with_tap_sets(
        &mut self,
        start_frame: u64,
        destinations: &mut [&mut AudioBlock],
        tap_sets: &[&AudioTapSet],
    ) -> Result<usize, MixerFanoutError> {
        if destinations.len() != self.branch_count || tap_sets.len() != destinations.len() {
            return Err(MixerFanoutError::BranchCount);
        }
        let Some(mutes) = self.stage_single_path()? else {
            return Ok(0);
        };
        let path = &mut self.paths[0];
        path.graph
            .process_at(&mutes, &self.sources, &mut path.mixer_scratch, destinations)?;
        for (tap_set, destination) in tap_sets.iter().zip(destinations.iter()) {
            tap_set.notify(start_frame, destination);
        }
        Ok(destinations.len())
    }

    /// Recycle queued and staged source blocks at a stopped-stream or
    /// generation handoff boundary. The prepared graph remains immutable and
    /// the adapter can be dropped or replaced without replaying retained
    /// input.
    pub fn reset_inputs(&mut self) -> usize {
        let mut recycled = self.inputs.iter().map(AudioBlockRing::recycle_all).sum();
        for (ring, pending) in self.inputs.iter().zip(&mut self.pending_inputs) {
            if let Some(block) = pending.take() {
                if ring.try_recycle(block).is_ok() {
                    recycled += 1;
                }
            }
        }
        recycled
    }
}

#[derive(Debug, Default)]
pub struct CallbackMetrics {
    processed_quanta: AtomicU64,
    repaired_samples: AtomicU64,
    clipped_samples: AtomicU64,
    xruns: AtomicU64,
    processing_time_ns_total: AtomicU64,
    processing_time_ns_max: AtomicU64,
    processing_time_buckets: [AtomicU64; PROCESSING_TIME_BUCKET_COUNT],
    deadline_misses: AtomicU64,
    deadline_lateness_ns_total: AtomicU64,
    deadline_lateness_ns_max: AtomicU64,
    deadline_lateness_buckets: [AtomicU64; DEADLINE_LATENESS_BUCKET_COUNT],
}

/// Fixed logarithmic processing-time histogram size. Bucket zero represents a
/// zero-nanosecond observation; later buckets cover successive powers of two
/// nanoseconds, with the final bucket also containing larger values.
pub const PROCESSING_TIME_BUCKET_COUNT: usize = 32;
/// Percentile arguments use millionths so callers can avoid floating-point
/// parsing at a diagnostics boundary (999_000 represents p99.9).
pub const PERCENTILE_SCALE: u64 = 1_000_000;
/// Fixed logarithmic histogram size for positive deadline lateness. Bucket
/// zero represents sub-nanosecond lateness; the final bucket includes larger
/// values.
pub const DEADLINE_LATENESS_BUCKET_COUNT: usize = 32;

/// Return the inclusive nanosecond upper bound of the bucket containing the
/// requested percentile. The result is conservative because a logarithmic
/// bucket does not retain individual samples. `percentile_million` must be in
/// `1..=PERCENTILE_SCALE`; an empty histogram returns `None`.
pub fn histogram_upper_bound_ns<const N: usize>(
    histogram: &[u64; N],
    percentile_million: u64,
) -> Option<u64> {
    if !(1..=PERCENTILE_SCALE).contains(&percentile_million) {
        return None;
    }
    let total = histogram.iter().copied().fold(0_u64, u64::saturating_add);
    if total == 0 {
        return None;
    }
    let rank = ((u128::from(total) * u128::from(percentile_million)
        + u128::from(PERCENTILE_SCALE - 1))
        / u128::from(PERCENTILE_SCALE))
    .max(1);
    let mut cumulative = 0u64;
    for (bucket, count) in histogram.iter().copied().enumerate() {
        cumulative = cumulative.saturating_add(count);
        if u128::from(cumulative) >= rank {
            return Some(if bucket == 0 {
                0
            } else {
                1u64.checked_shl(bucket as u32).unwrap_or(u64::MAX)
            });
        }
    }
    Some(u64::MAX)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlockMeterSnapshot {
    pub current_peak_db: f32,
    pub channel_current_peak_db: [f32; MAX_CHANNELS],
    pub observed_frames: u64,
    pub peak_abs: f32,
    pub clipped_samples: u64,
    pub peak_db: f32,
    pub rms_db: f32,
    pub channel_peak_abs: [f32; MAX_CHANNELS],
    pub channel_rms: [f32; MAX_CHANNELS],
    pub channel_peak_db: [f32; MAX_CHANNELS],
    pub channel_rms_db: [f32; MAX_CHANNELS],
    pub channel_clipped_samples: [u64; MAX_CHANNELS],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcessorTelemetry {
    pub gain_reduction_db: [f32; MAX_CHANNELS],
    pub gate_open: [bool; MAX_CHANNELS],
    /// Falling-hold sample peak entering and leaving the tool (dBFS).
    pub input_level_db: [f32; MAX_CHANNELS],
    pub output_level_db: [f32; MAX_CHANNELS],
}

/// Lock-free peak/RMS/clipping meter for a prepared node boundary. Peak is a
/// cumulative hold until reset; RMS is the most recently observed block.
/// The maximum uses the monotonic positive-f32 bit representation, so
/// observation never takes a mutex or allocates. dB projections use a -120 dB
/// floor for silence and remain finite for control-plane consumers.
#[derive(Debug)]
pub struct BlockMeter {
    /// Set once at compile time when another node (a Duck) may follow this level.
    published: std::sync::OnceLock<Arc<NodeLevel>>,
    current_peak_bits: std::sync::atomic::AtomicU32,
    channel_current_peak_bits: [std::sync::atomic::AtomicU32; MAX_CHANNELS],
    observed_frames: AtomicU64,
    peak_bits: std::sync::atomic::AtomicU32,
    rms_bits: std::sync::atomic::AtomicU32,
    clipped_samples: AtomicU64,
    channel_peak_bits: [std::sync::atomic::AtomicU32; MAX_CHANNELS],
    channel_rms_bits: [std::sync::atomic::AtomicU32; MAX_CHANNELS],
    channel_clipped_samples: [AtomicU64; MAX_CHANNELS],
}

impl Default for BlockMeter {
    fn default() -> Self {
        Self {
            current_peak_bits: std::sync::atomic::AtomicU32::new(0),
            published: std::sync::OnceLock::new(),
            channel_current_peak_bits: std::array::from_fn(|_| {
                std::sync::atomic::AtomicU32::new(0)
            }),
            observed_frames: AtomicU64::new(0),
            peak_bits: std::sync::atomic::AtomicU32::new(0),
            rms_bits: std::sync::atomic::AtomicU32::new(0),
            clipped_samples: AtomicU64::new(0),
            channel_peak_bits: std::array::from_fn(|_| std::sync::atomic::AtomicU32::new(0)),
            channel_rms_bits: std::array::from_fn(|_| std::sync::atomic::AtomicU32::new(0)),
            channel_clipped_samples: std::array::from_fn(|_| AtomicU64::new(0)),
        }
    }
}

impl BlockMeter {
    /// Also publish each observed block's peak (compile time, once).
    fn publish_to(&self, level: Arc<NodeLevel>) {
        let _ = self.published.set(level);
    }

    /// Record one block's levels. All statistics come from a single pass
    /// over each planar channel; they equal the separate `peak_abs`, `rms`,
    /// `channel_peak_abs`, `channel_rms` and clip-count passes this replaced
    /// bit for bit: non-finite samples contribute a zero magnitude (a no-op
    /// for the max and for the non-negative f64 sums) and are not counted,
    /// and the whole-block sum runs in the same channel-then-frame order.
    pub fn observe(&self, block: &AudioBlock) {
        let mut channel_peaks = [0.0_f32; MAX_CHANNELS];
        let mut channel_rms = [0.0_f32; MAX_CHANNELS];
        let mut channel_clipped = [0_u64; MAX_CHANNELS];
        let mut total_sum = 0.0_f64;
        let mut total_count = 0_usize;
        for (channel, samples) in block.samples.chunks_exact(block.frames).enumerate() {
            // Independent per-sample work first, so it vectorizes. A finite
            // magnitude is non-negative, so its bits order like its value.
            let mut peak_bits = 0_u32;
            let mut count = 0_usize;
            let mut clipped = 0_u64;
            for &sample in samples {
                let finite = sample.is_finite();
                let magnitude = if finite { sample.abs() } else { 0.0 };
                peak_bits = peak_bits.max(magnitude.to_bits());
                count += usize::from(finite);
                clipped += u64::from(magnitude > 1.0);
            }
            // The f64 sums stay sequential to keep their rounding. The first
            // channel's sum is also the start of the whole-block sum.
            let square = |sample: f32| {
                if sample.is_finite() {
                    f64::from(sample) * f64::from(sample)
                } else {
                    0.0
                }
            };
            let mut sum = 0.0_f64;
            if channel == 0 {
                for &sample in samples {
                    sum += square(sample);
                }
                total_sum = sum;
            } else {
                for &sample in samples {
                    let square = square(sample);
                    sum += square;
                    total_sum += square;
                }
            }
            total_count += count;
            channel_peaks[channel] = f32::from_bits(peak_bits);
            channel_rms[channel] = if count == 0 {
                0.0
            } else {
                (sum / count as f64).sqrt() as f32
            };
            channel_clipped[channel] = clipped;
        }
        let peak = channel_peaks.iter().copied().fold(0.0, f32::max);
        let rms = if total_count == 0 {
            0.0
        } else {
            (total_sum / total_count as f64).sqrt() as f32
        };
        self.current_peak_bits
            .store(peak.to_bits(), Ordering::Relaxed);
        if let Some(level) = self.published.get() {
            level.publish(peak);
        }
        self.observed_frames
            .fetch_add(block.frames() as u64, Ordering::Relaxed);
        // Channels the block lacks report a zero current peak.
        for (bits, channel_peak) in self.channel_current_peak_bits.iter().zip(channel_peaks) {
            bits.store(channel_peak.to_bits(), Ordering::Relaxed);
        }
        update_atomic_peak(&self.peak_bits, peak);
        self.rms_bits.store(rms.to_bits(), Ordering::Relaxed);
        let mut clipped = 0;
        for channel in 0..block.channels() {
            update_atomic_peak(&self.channel_peak_bits[channel], channel_peaks[channel]);
            self.channel_rms_bits[channel].store(channel_rms[channel].to_bits(), Ordering::Relaxed);
            self.channel_clipped_samples[channel]
                .fetch_add(channel_clipped[channel], Ordering::Relaxed);
            clipped += channel_clipped[channel];
        }
        self.clipped_samples.fetch_add(clipped, Ordering::Relaxed);
    }

    fn observe_generated_stereo(
        &self,
        peak: [f32; 2],
        square_sum: [f32; 2],
        clipped: [u64; 2],
        frames: usize,
    ) {
        let denominator = frames.max(1) as f32;
        self.observed_frames
            .fetch_add(frames as u64, Ordering::Relaxed);
        self.current_peak_bits
            .store(peak[0].max(peak[1]).to_bits(), Ordering::Relaxed);
        if let Some(level) = self.published.get() {
            level.publish(peak[0].max(peak[1]));
        }
        for (bits, channel_peak) in self.channel_current_peak_bits.iter().zip(peak) {
            bits.store(channel_peak.to_bits(), Ordering::Relaxed);
        }
        update_atomic_peak(&self.peak_bits, peak[0].max(peak[1]));
        self.rms_bits.store(
            ((square_sum[0] + square_sum[1]) / (2.0 * denominator))
                .sqrt()
                .to_bits(),
            Ordering::Relaxed,
        );
        for channel in 0..2 {
            update_atomic_peak(&self.channel_peak_bits[channel], peak[channel]);
            self.channel_rms_bits[channel].store(
                (square_sum[channel] / denominator).sqrt().to_bits(),
                Ordering::Relaxed,
            );
            self.channel_clipped_samples[channel].fetch_add(clipped[channel], Ordering::Relaxed);
        }
        self.clipped_samples
            .fetch_add(clipped[0] + clipped[1], Ordering::Relaxed);
    }

    pub fn peak_abs(&self) -> f32 {
        f32::from_bits(self.peak_bits.load(Ordering::Relaxed))
    }

    pub fn clipped_samples(&self) -> u64 {
        self.clipped_samples.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> BlockMeterSnapshot {
        BlockMeterSnapshot {
            current_peak_db: meter_db(f32::from_bits(
                self.current_peak_bits.load(Ordering::Relaxed),
            )),
            channel_current_peak_db: std::array::from_fn(|channel| {
                meter_db(f32::from_bits(
                    self.channel_current_peak_bits[channel].load(Ordering::Relaxed),
                ))
            }),
            observed_frames: self.observed_frames.load(Ordering::Relaxed),
            peak_abs: self.peak_abs(),
            clipped_samples: self.clipped_samples(),
            peak_db: meter_db(self.peak_abs()),
            rms_db: meter_db(f32::from_bits(self.rms_bits.load(Ordering::Relaxed))),
            channel_peak_abs: std::array::from_fn(|channel| {
                f32::from_bits(self.channel_peak_bits[channel].load(Ordering::Relaxed))
            }),
            channel_rms: std::array::from_fn(|channel| {
                f32::from_bits(self.channel_rms_bits[channel].load(Ordering::Relaxed))
            }),
            channel_peak_db: std::array::from_fn(|channel| {
                meter_db(f32::from_bits(
                    self.channel_peak_bits[channel].load(Ordering::Relaxed),
                ))
            }),
            channel_rms_db: std::array::from_fn(|channel| {
                meter_db(f32::from_bits(
                    self.channel_rms_bits[channel].load(Ordering::Relaxed),
                ))
            }),
            channel_clipped_samples: std::array::from_fn(|channel| {
                self.channel_clipped_samples[channel].load(Ordering::Relaxed)
            }),
        }
    }

    pub fn reset(&self) {
        self.current_peak_bits.store(0, Ordering::Relaxed);
        self.observed_frames.store(0, Ordering::Relaxed);
        for channel in 0..MAX_CHANNELS {
            self.channel_current_peak_bits[channel].store(0, Ordering::Relaxed);
        }
        self.peak_bits.store(0, Ordering::Relaxed);
        self.rms_bits.store(0, Ordering::Relaxed);
        self.clipped_samples.store(0, Ordering::Relaxed);
        for channel in 0..MAX_CHANNELS {
            self.channel_peak_bits[channel].store(0, Ordering::Relaxed);
            self.channel_rms_bits[channel].store(0, Ordering::Relaxed);
            self.channel_clipped_samples[channel].store(0, Ordering::Relaxed);
        }
    }
}

fn update_atomic_peak(target: &std::sync::atomic::AtomicU32, peak: f32) {
    let mut current = target.load(Ordering::Relaxed);
    while peak.to_bits() > current {
        match target.compare_exchange_weak(
            current,
            peak.to_bits(),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(observed) => current = observed,
        }
    }
}

fn meter_db(value: f32) -> f32 {
    let value = if value.is_finite() { value } else { 0.0 };
    20.0 * value.max(1.0e-6).log10()
}

impl CallbackMetrics {
    pub fn processed_quanta(&self) -> u64 {
        self.processed_quanta.load(Ordering::Relaxed)
    }

    pub fn repaired_samples(&self) -> u64 {
        self.repaired_samples.load(Ordering::Relaxed)
    }

    pub fn clipped_samples(&self) -> u64 {
        self.clipped_samples.load(Ordering::Relaxed)
    }

    pub fn xruns(&self) -> u64 {
        self.xruns.load(Ordering::Relaxed)
    }

    /// Total monotonic processing time observed at the runtime boundary.
    /// This is diagnostic data only; it is updated without allocation, locks,
    /// logging, or I/O and is read from a control/diagnostics thread.
    pub fn processing_time_ns_total(&self) -> u64 {
        self.processing_time_ns_total.load(Ordering::Relaxed)
    }

    /// Maximum monotonic processing time observed for one runtime block.
    pub fn processing_time_ns_max(&self) -> u64 {
        self.processing_time_ns_max.load(Ordering::Relaxed)
    }

    /// Return a bounded histogram snapshot for off-thread percentile
    /// calculation. Each observation increments exactly one bucket.
    pub fn processing_time_histogram(&self) -> [u64; PROCESSING_TIME_BUCKET_COUNT] {
        std::array::from_fn(|index| self.processing_time_buckets[index].load(Ordering::Relaxed))
    }

    /// Return a conservative nanosecond upper bound for a processing-time
    /// percentile, or `None` when the request is invalid or has no samples.
    pub fn processing_time_percentile_upper_bound_ns(
        &self,
        percentile_million: u64,
    ) -> Option<u64> {
        histogram_upper_bound_ns(&self.processing_time_histogram(), percentile_million)
    }

    /// Number of completed processing observations that finished after the
    /// caller-provided quantum deadline.
    pub fn deadline_misses(&self) -> u64 {
        self.deadline_misses.load(Ordering::Relaxed)
    }

    /// Total lateness, in nanoseconds, for missed deadlines.
    pub fn deadline_lateness_ns_total(&self) -> u64 {
        self.deadline_lateness_ns_total.load(Ordering::Relaxed)
    }

    /// Maximum lateness, in nanoseconds, for one missed deadline.
    pub fn deadline_lateness_ns_max(&self) -> u64 {
        self.deadline_lateness_ns_max.load(Ordering::Relaxed)
    }

    /// Return a bounded histogram snapshot of positive deadline lateness.
    /// Each missed deadline increments exactly one bucket.
    pub fn deadline_lateness_histogram(&self) -> [u64; DEADLINE_LATENESS_BUCKET_COUNT] {
        std::array::from_fn(|index| self.deadline_lateness_buckets[index].load(Ordering::Relaxed))
    }

    /// Return a conservative nanosecond upper bound for a deadline-lateness
    /// percentile, or `None` when the request is invalid or has no samples.
    pub fn deadline_lateness_percentile_upper_bound_ns(
        &self,
        percentile_million: u64,
    ) -> Option<u64> {
        histogram_upper_bound_ns(&self.deadline_lateness_histogram(), percentile_million)
    }

    pub fn record_clipping(&self, samples: usize) {
        self.clipped_samples
            .fetch_add(samples as u64, Ordering::Relaxed);
    }

    pub fn record_xrun(&self) {
        self.xruns.fetch_add(1, Ordering::Relaxed);
    }

    fn record_processing_time(&self, duration: std::time::Duration) {
        let nanos = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
        let _ = self.processing_time_ns_total.fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |value| Some(value.saturating_add(nanos)),
        );
        let bucket = if nanos == 0 {
            0
        } else {
            ((u64::BITS - nanos.leading_zeros()) as usize).min(PROCESSING_TIME_BUCKET_COUNT - 1)
        };
        let _ = self.processing_time_buckets[bucket].fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |value| Some(value.saturating_add(1)),
        );
        let mut current = self.processing_time_ns_max.load(Ordering::Relaxed);
        while nanos > current {
            match self.processing_time_ns_max.compare_exchange_weak(
                current,
                nanos,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(observed) => current = observed,
            }
        }
    }

    fn record_deadline(&self, deadline: std::time::Instant) {
        let Some(lateness) = std::time::Instant::now().checked_duration_since(deadline) else {
            return;
        };
        self.record_deadline_lateness(lateness);
    }

    fn record_deadline_lateness(&self, lateness: std::time::Duration) {
        if lateness.is_zero() {
            return;
        }
        let nanos = u64::try_from(lateness.as_nanos()).unwrap_or(u64::MAX);
        self.deadline_misses.fetch_add(1, Ordering::Relaxed);
        let bucket = if nanos == 0 {
            0
        } else {
            ((u64::BITS - nanos.leading_zeros()) as usize).min(DEADLINE_LATENESS_BUCKET_COUNT - 1)
        };
        let _ = self.deadline_lateness_buckets[bucket].fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |value| Some(value.saturating_add(1)),
        );
        let _ = self.deadline_lateness_ns_total.fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |value| Some(value.saturating_add(nanos)),
        );
        let mut current = self.deadline_lateness_ns_max.load(Ordering::Relaxed);
        while nanos > current {
            match self.deadline_lateness_ns_max.compare_exchange_weak(
                current,
                nanos,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(observed) => current = observed,
            }
        }
    }

    fn record(&self, repaired: usize) {
        self.processed_quanta.fetch_add(1, Ordering::Relaxed);
        self.repaired_samples
            .fetch_add(repaired as u64, Ordering::Relaxed);
    }
}

#[derive(Debug, PartialEq)]
pub enum GraphCompileError {
    InvalidGraph(Vec<audiorouter_domain::ValidationError>),
    UnsupportedTopology,
    /// One independent path of a session has an unsupported shape.
    UnsupportedPath(String),
    InvalidSampleRate,
    MissingAudioMedia(String),
}

/// Domain validation plus the engine's processing width. Cable nodes may
/// declare up to 8 channels for a direct multichannel cable route, which the
/// cable worker carries without the engine (WP-09 slice 5); the engine itself
/// processes mono and stereo only and refuses wider graphs here.
fn validate_for_engine(session: &audiorouter_domain::Session) -> Result<(), GraphCompileError> {
    audiorouter_domain::validate_session(session).map_err(GraphCompileError::InvalidGraph)?;
    if let Some(node) = session.nodes.iter().find(|node| {
        node.enabled
            && node
                .ports
                .iter()
                .any(|port| usize::from(port.channels) > MAX_CHANNELS)
    }) {
        return Err(GraphCompileError::UnsupportedPath(format!(
            "{} has more than {MAX_CHANNELS} channels; the audio engine processes mono and stereo",
            node.name
        )));
    }
    Ok(())
}

/// The single-endpoint worker already supplies one physical capture block.
/// This exact mixer shape adds one bounded generated signal to that block.
/// Other mixer shapes use the multi-input worker or remain unsupported.
/// Scale a channel matrix by a per-input linear volume (unity is a plain copy).
fn scaled_matrix(matrix: &[f32], gain: f32) -> Vec<f32> {
    matrix
        .iter()
        .map(|coefficient| coefficient * gain)
        .collect()
}

/// Removes input-bearing nodes that no enabled connection feeds, and disabled
/// sources, together with
/// their outgoing connections, repeating until stable. Such a node can only
/// contribute silence, so a turned-off microphone or Test Signal wired into a
/// Mixer must not count as another Mixer input. Disabled nodes that are fed
/// by live audio stay in place, where they compile to their defined mute or
/// dry-bypass stage.
///
/// Safe only when no physical capture is opened for the pruned sources: a
/// disabled physical input otherwise relies on its mute stage for privacy.
pub fn prune_inactive_upstream(
    session: &audiorouter_domain::Session,
) -> std::borrow::Cow<'_, audiorouter_domain::Session> {
    prune_unfed_nodes(session, true)
}

/// The weights `[left, right]` a stereo Input Device's `channelMode` folds
/// into one signal, or `None` to keep its channels as they are. "mono" is
/// the GRAPH-03 `0.5L + 0.5R` downmix; "left"/"right" take one channel, for
/// a single microphone on one input of a stereo audio interface. Surround
/// rendered to two ears (`spatialMode`) is never folded.
pub fn input_channel_mode_weights(node: &audiorouter_domain::Node) -> Option<[f32; 2]> {
    if node.kind != audiorouter_domain::NodeKind::PhysicalInput
        || node
            .parameters
            .get("spatialMode")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|mode| mode != "off")
    {
        return None;
    }
    match node
        .parameters
        .get("channelMode")
        .and_then(serde_json::Value::as_str)
    {
        Some("mono") => Some([0.5, 0.5]),
        Some("left") => Some([1.0, 0.0]),
        Some("right") => Some([0.0, 1.0]),
        _ => None,
    }
}

/// Folds each stereo Input Device's `channelMode` into its outgoing channel
/// matrices, so both channels downstream carry the same mono signal and a
/// voice on one interface input reaches both ears. A destination row `d`
/// becomes `(M[d][L] + M[d][R]) * weights`; an identity matrix becomes
/// `[wL, wR, wL, wR]`. Matrices are row-major `[destination][source]`.
/// Coefficients stay within the GRAPH-03 bound. The realtime path is
/// unchanged: only the compiled session copy differs.
pub fn fold_input_channel_modes(
    session: &audiorouter_domain::Session,
) -> std::borrow::Cow<'_, audiorouter_domain::Session> {
    use audiorouter_domain::PortDirection;
    let folds = session
        .nodes
        .iter()
        .filter_map(|node| {
            let weights = input_channel_mode_weights(node)?;
            let stereo_ports = node
                .ports
                .iter()
                .filter(|port| port.direction == PortDirection::Output && port.channels == 2)
                .map(|port| port.name.clone())
                .collect::<Vec<_>>();
            (!stereo_ports.is_empty()).then(|| (node.id.clone(), stereo_ports, weights))
        })
        .collect::<Vec<_>>();
    if folds.is_empty() {
        return std::borrow::Cow::Borrowed(session);
    }
    let mut owned = session.clone();
    for (node_id, ports, [left, right]) in folds {
        for edge in owned.edges.iter_mut().filter(|edge| {
            edge.source_node == node_id
                && ports.contains(&edge.source_port)
                && edge.matrix.len() % 2 == 0
        }) {
            edge.matrix = edge
                .matrix
                .chunks(2)
                .flat_map(|row| {
                    let total = row[0] + row[1];
                    [
                        (total * left).clamp(-2.0, 2.0),
                        (total * right).clamp(-2.0, 2.0),
                    ]
                })
                .collect();
        }
    }
    std::borrow::Cow::Owned(owned)
}

/// Exclude inputless chains while preserving disabled capture mute stages.
/// Safe for a worker whose physical capture is already open.
pub fn prune_unfed_upstream(
    session: &audiorouter_domain::Session,
) -> std::borrow::Cow<'_, audiorouter_domain::Session> {
    prune_unfed_nodes(session, false)
}

fn prune_unfed_nodes(
    session: &audiorouter_domain::Session,
    drop_disabled_sources: bool,
) -> std::borrow::Cow<'_, audiorouter_domain::Session> {
    let mut removed = std::collections::HashSet::new();
    loop {
        let before = removed.len();
        for node in &session.nodes {
            if removed.contains(&node.id) {
                continue;
            }
            let fed = session.edges.iter().any(|edge| {
                edge.enabled
                    && edge.destination_node == node.id
                    && !removed.contains(&edge.source_node)
            });
            let lost_feed = session.edges.iter().any(|edge| {
                edge.enabled
                    && edge.destination_node == node.id
                    && removed.contains(&edge.source_node)
            });
            // A whole independent path whose source was deliberately
            // disabled is silent, even when its downstream tools stay enabled.
            let needs_input = node
                .ports
                .iter()
                .any(|port| port.direction == audiorouter_domain::PortDirection::Input);
            if !fed && ((drop_disabled_sources && !node.enabled) || lost_feed || needs_input) {
                removed.insert(node.id.clone());
            }
        }
        if removed.len() == before {
            break;
        }
    }
    // Preserve the processor-only compile API, whose caller supplies blocks,
    // and let a route whose inputs are all off or bypassed play silence (F9):
    // when no connection would survive, the session is kept as written.
    let keeps_nothing = removed.len() == session.nodes.len()
        || (drop_disabled_sources
            && !session.edges.iter().any(|edge| {
                edge.enabled
                    && !removed.contains(&edge.source_node)
                    && !removed.contains(&edge.destination_node)
            }));
    if removed.is_empty() || keeps_nothing {
        return std::borrow::Cow::Borrowed(session);
    }
    let mut pruned = session.clone();
    pruned.nodes.retain(|node| !removed.contains(&node.id));
    pruned.edges.retain(|edge| {
        !removed.contains(&edge.source_node) && !removed.contains(&edge.destination_node)
    });
    std::borrow::Cow::Owned(pruned)
}

fn compile_capture_test_signal_mixer(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    sample_rate_hz: u32,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
) -> Option<Result<RuntimeGraph, GraphCompileError>> {
    use audiorouter_domain::NodeKind;

    if session.nodes.len() != 4 || session.edges.len() != 3 {
        return None;
    }
    let capture = session
        .nodes
        .iter()
        .find(|node| node.kind == NodeKind::PhysicalInput)?;
    let signal = session
        .nodes
        .iter()
        .find(|node| node.kind == NodeKind::TestSignal)?;
    let mixer = session
        .nodes
        .iter()
        .find(|node| node.kind == NodeKind::Mixer)?;
    let output = session
        .nodes
        .iter()
        .find(|node| node.kind == NodeKind::PhysicalOutput)?;
    if session
        .nodes
        .iter()
        .any(|node| !node.enabled || node.bypass)
        || session.edges.iter().any(|edge| !edge.enabled)
    {
        return None;
    }
    let capture_edge = session
        .edges
        .iter()
        .find(|edge| edge.source_node == capture.id && edge.destination_node == mixer.id)?;
    let signal_edge = session
        .edges
        .iter()
        .find(|edge| edge.source_node == signal.id && edge.destination_node == mixer.id)?;
    let output_edge = session
        .edges
        .iter()
        .find(|edge| edge.source_node == mixer.id && edge.destination_node == output.id)?;
    if capture_edge.matrix.len() != 4
        || signal_edge.matrix.len() != 4
        || output_edge.matrix.len() != 4
        || capture_edge.destination_port != signal_edge.destination_port
    {
        return None;
    }
    // Destination-major 2x2 matrix composition. The signal has equal values
    // in both channels, so each combined row reduces to one scalar gain.
    let compose = |upstream: &[f32], downstream: &[f32]| -> [f32; 4] {
        let mut result = [0.0; 4];
        for destination in 0..2 {
            for source in 0..2 {
                result[destination * 2 + source] = (0..2)
                    .map(|middle| {
                        downstream[destination * 2 + middle] * upstream[middle * 2 + source]
                    })
                    .sum();
            }
        }
        result
    };
    let capture_matrix = compose(
        &scaled_matrix(
            &capture_edge.matrix,
            audiorouter_domain::mixer_input_volume(mixer, &capture.id),
        ),
        &output_edge.matrix,
    );
    let signal_matrix = compose(
        &scaled_matrix(
            &signal_edge.matrix,
            audiorouter_domain::mixer_input_volume(mixer, &signal.id),
        ),
        &output_edge.matrix,
    );
    let mut linear = session.clone();
    linear.nodes = vec![capture.clone(), output.clone()];
    let mut edge = capture_edge.clone();
    edge.destination_node = output.id.clone();
    edge.destination_port = output_edge.destination_port.clone();
    // The derived validation graph uses an identity edge. The already
    // validated authored matrices are composed into the prepared stage below;
    // their product may legitimately exceed an individual edge's [-2, 2]
    // coefficient bound.
    edge.matrix = vec![1.0, 0.0, 0.0, 1.0];
    linear.edges = vec![edge];
    let mut graph = match compile_session_at_sample_rate_with_plugins_and_audio(
        &linear,
        generation,
        sample_rate_hz,
        plugins,
        audio_media,
    ) {
        Ok(graph) => graph,
        Err(error) => return Some(Err(error)),
    };
    let frequency_hz = signal
        .parameters
        .get("frequencyHz")
        .and_then(|value| value.as_f64())
        .unwrap_or(440.0);
    let level_db = signal
        .parameters
        .get("levelDb")
        .and_then(|value| value.as_f64())
        .unwrap_or(-18.0);
    let duration_ms = signal
        .parameters
        .get("durationMs")
        .and_then(|value| value.as_f64())
        .unwrap_or(1_000.0);
    let Some(ProcessingStage::ChannelMatrix { coefficients }) = graph
        .stages
        .iter_mut()
        .find(|stage| matches!(stage, ProcessingStage::ChannelMatrix { .. }))
    else {
        return Some(Err(GraphCompileError::UnsupportedTopology));
    };
    *coefficients = capture_matrix.to_vec();
    let capture_meter_index = graph.meters.len();
    graph.meters.push(BlockMeter::default());
    let capture_matrix_index = graph
        .stages
        .iter()
        .position(|stage| matches!(stage, ProcessingStage::ChannelMatrix { .. }))
        .expect("derived linear graph contains the edge matrix");
    graph.stages.insert(
        capture_matrix_index,
        ProcessingStage::Meter {
            index: capture_meter_index,
        },
    );
    graph
        .stage_node_ids
        .insert(capture_matrix_index, capture.id.clone());
    let meter_index = graph
        .stages
        .iter()
        .rposition(|stage| matches!(stage, ProcessingStage::Meter { .. }))
        .unwrap_or(graph.stages.len());
    graph.stages.insert(
        meter_index,
        ProcessingStage::MixTestSignal {
            source: Arc::new(TestSignalSource::new(
                frequency_hz,
                level_db,
                duration_ms,
                sample_rate_hz,
            )),
            gains: [
                signal_matrix[0] + signal_matrix[1],
                signal_matrix[2] + signal_matrix[3],
            ],
            source_meter_gains: [
                signal_edge.matrix[0] + signal_edge.matrix[1],
                signal_edge.matrix[2] + signal_edge.matrix[3],
            ],
        },
    );
    graph.stage_node_ids.insert(meter_index, signal.id.clone());
    graph.stage_timings = (0..graph.stages.len())
        .map(|_| StageTimingCounters::default())
        .collect();
    graph.stage_meters = (0..graph.stages.len())
        .map(|_| BlockMeter::default())
        .collect();
    graph.capture_node = Some(capture.id.clone());
    graph.generator_node = Some(signal.id.clone());
    Some(Ok(graph))
}

/// Prepare the currently supported processing subset of a validated domain
/// graph. The currently supported edge form is one same-channel linear path;
/// it uses in-place channel matrices. Fan-out, mixer convergence, device
/// activation remain owned by the Windows scheduler milestone. Compatible
/// processing nodes may be bypassed and preserve the dry path; disabled
/// device-bound nodes contribute silence in this supported linear subset.
pub fn compile_session(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
) -> Result<RuntimeGraph, GraphCompileError> {
    compile_session_at_sample_rate(session, generation, INTERNAL_SAMPLE_RATE_HZ)
}

/// Prepare a graph for the endpoint's negotiated sample rate. The rate is a
/// construction-time property: every stateful built-in stage must be created
/// with the same rate before the graph is published to the callback boundary.
pub fn compile_session_at_sample_rate(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    sample_rate_hz: u32,
) -> Result<RuntimeGraph, GraphCompileError> {
    compile_session_at_sample_rate_with_plugins(
        session,
        generation,
        sample_rate_hz,
        &std::collections::HashMap::new(),
    )
}

/// Prepare a graph with already-bound plugin stages. Binding is deliberately
/// supplied by the control/host layer so graph compilation never spawns a
/// process or performs plugin I/O. Every enabled plugin node must have an
/// exact node-id match in `plugins`; otherwise compilation fails closed.
pub fn compile_session_at_sample_rate_with_plugins(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    sample_rate_hz: u32,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
) -> Result<RuntimeGraph, GraphCompileError> {
    compile_session_at_sample_rate_with_plugins_and_audio(
        session,
        generation,
        sample_rate_hz,
        plugins,
        &HashMap::new(),
    )
}

/// Prepare a graph with bound plugin stages and previously decoded audio
/// assets. Audio files are decoded/resampled before this call and copied only
/// through `Arc`; playback in the graph callback remains allocation-free.
pub fn compile_session_at_sample_rate_with_plugins_and_audio(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    sample_rate_hz: u32,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
) -> Result<RuntimeGraph, GraphCompileError> {
    use audiorouter_domain::NodeKind;
    use std::collections::{HashMap, VecDeque};

    if !(MIN_GRAPH_SAMPLE_RATE_HZ..=MAX_GRAPH_SAMPLE_RATE_HZ).contains(&sample_rate_hz) {
        return Err(GraphCompileError::InvalidSampleRate);
    }
    validate_for_engine(session)?;
    let session = prune_unfed_upstream(session);
    let session = session.as_ref();
    let session = harmonize_chain_widths(session);
    let session = session.as_ref();
    let session = fold_input_channel_modes(session);
    let session = session.as_ref();
    let session = bypassed_sources_as_off(session);
    let session = session.as_ref();
    if let Some(result) =
        compile_capture_test_signal_mixer(session, generation, sample_rate_hz, plugins, audio_media)
    {
        return result;
    }
    let enabled_edges = session
        .edges
        .iter()
        .filter(|edge| edge.enabled)
        .collect::<Vec<_>>();
    if enabled_edges.is_empty() && session.nodes.len() > 1 {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    if !enabled_edges.is_empty() {
        let mut incoming =
            HashMap::<audiorouter_domain::EntityId, &audiorouter_domain::Edge>::new();
        let mut outgoing =
            HashMap::<audiorouter_domain::EntityId, &audiorouter_domain::Edge>::new();
        for edge in &enabled_edges {
            if incoming
                .insert(edge.destination_node.clone(), edge)
                .is_some()
                || outgoing.insert(edge.source_node.clone(), edge).is_some()
            {
                return Err(GraphCompileError::UnsupportedTopology);
            }
            let source = session
                .nodes
                .iter()
                .find(|node| node.id == edge.source_node)
                .unwrap();
            let destination = session
                .nodes
                .iter()
                .find(|node| node.id == edge.destination_node)
                .unwrap();
            if (source.bypass && !is_chain_processor(source.kind))
                || (destination.bypass && !is_chain_processor(destination.kind))
            {
                return Err(GraphCompileError::UnsupportedTopology);
            }
            let source_port = source
                .ports
                .iter()
                .find(|port| port.name == edge.source_port);
            let destination_port = destination
                .ports
                .iter()
                .find(|port| port.name == edge.destination_port);
            let (Some(source_port), Some(destination_port)) = (source_port, destination_port)
            else {
                return Err(GraphCompileError::UnsupportedTopology);
            };
            if source_port.channels != destination_port.channels
                || edge.matrix.len() != usize::from(source_port.channels).pow(2)
            {
                return Err(GraphCompileError::UnsupportedTopology);
            }
        }
        if enabled_edges.len() + 1
            != enabled_edges
                .iter()
                .flat_map(|edge| [edge.source_node.clone(), edge.destination_node.clone()])
                .collect::<std::collections::HashSet<_>>()
                .len()
        {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        let participants = enabled_edges
            .iter()
            .flat_map(|edge| [edge.source_node.clone(), edge.destination_node.clone()])
            .collect::<std::collections::HashSet<_>>();
        if session
            .nodes
            .iter()
            .any(|node| node.enabled && !participants.contains(&node.id))
        {
            return Err(GraphCompileError::UnsupportedTopology);
        }
    }
    let mut indegree = session
        .nodes
        .iter()
        .map(|node| (node.id.clone(), 0usize))
        .collect::<HashMap<_, _>>();
    let mut outgoing = HashMap::<audiorouter_domain::EntityId, Vec<_>>::new();
    for edge in session.edges.iter().filter(|edge| edge.enabled) {
        *indegree.get_mut(&edge.destination_node).unwrap() += 1;
        outgoing
            .entry(edge.source_node.clone())
            .or_default()
            .push(edge.destination_node.clone());
    }
    let mut ready = session
        .nodes
        .iter()
        .filter(|node| indegree[&node.id] == 0)
        .map(|node| node.id.clone())
        .collect::<VecDeque<_>>();
    let mut order = Vec::with_capacity(session.nodes.len());
    while let Some(node_id) = ready.pop_front() {
        order.push(node_id.clone());
        if let Some(children) = outgoing.get(&node_id) {
            for child in children {
                let count = indegree.get_mut(child).unwrap();
                *count -= 1;
                if *count == 0 {
                    ready.push_back(child.clone());
                }
            }
        }
    }

    let mut stages = Vec::new();
    let mut stage_node_ids = Vec::new();
    macro_rules! push_stage {
        ($node:expr, $stage:expr) => {{
            stage_node_ids.push($node.clone());
            stages.push($stage);
        }};
    }
    let mut previous_node = None;
    for node_id in order {
        let node = session
            .nodes
            .iter()
            .find(|node| node.id == node_id)
            .unwrap();
        if let Some(edge) = enabled_edges
            .iter()
            .find(|edge| edge.destination_node == node_id)
        {
            if previous_node.as_ref() != Some(&edge.source_node) {
                return Err(GraphCompileError::UnsupportedTopology);
            }
            // A single live Mixer input still honours its per-input volume.
            let coefficients = if node.kind == NodeKind::Mixer {
                scaled_matrix(
                    &edge.matrix,
                    audiorouter_domain::mixer_input_volume(node, &edge.source_node),
                )
            } else {
                edge.matrix.clone()
            };
            push_stage!(node_id, ProcessingStage::ChannelMatrix { coefficients });
        }
        if !node.enabled {
            if disabled_node_mutes(node.kind) {
                push_stage!(node_id, ProcessingStage::Mute { muted: true });
            }
            // A disabled compatible processor uses its defined dry bypass.
            previous_node = Some(node_id);
            continue;
        }
        // A placeholder must never be treated as a transparent processor:
        // until its isolated worker is bound, activation fails closed.
        if hosts_plugin_worker(node.kind) && !plugins.contains_key(&node.id) {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        if node.bypass {
            // Surrounding edge matrix stages preserve the dry signal.
            previous_node = Some(node_id);
            continue;
        }
        match node.kind {
            NodeKind::AudioFile => {
                let media_id = node
                    .parameters
                    .get("mediaId")
                    .and_then(|value| value.as_str())
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| GraphCompileError::MissingAudioMedia(String::new()))?;
                let audio = audio_media
                    .get(media_id)
                    .cloned()
                    .ok_or_else(|| GraphCompileError::MissingAudioMedia(media_id.to_owned()))?;
                let looping = node
                    .parameters
                    .get("loop")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false);
                let source = AudioFileSource::new(audio, looping)
                    .map_err(|_| GraphCompileError::MissingAudioMedia(media_id.to_owned()))?;
                push_stage!(
                    node_id,
                    ProcessingStage::AudioFile {
                        source: Arc::new(source)
                    }
                );
            }
            NodeKind::Soundboard => {
                push_stage!(
                    node_id,
                    ProcessingStage::Soundboard {
                        source: Arc::new(prepare_soundboard(node, sample_rate_hz, audio_media))
                    }
                );
            }
            NodeKind::TestSignal => {
                let frequency_hz = node
                    .parameters
                    .get("frequencyHz")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(440.0);
                let level_db = node
                    .parameters
                    .get("levelDb")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(-18.0);
                let duration_ms = node
                    .parameters
                    .get("durationMs")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(1_000.0);
                push_stage!(
                    node_id,
                    ProcessingStage::TestSignal {
                        source: Arc::new(TestSignalSource::new(
                            frequency_hz,
                            level_db,
                            duration_ms,
                            sample_rate_hz,
                        )),
                    }
                );
            }
            NodeKind::InputSwitch => {
                // With one live input (the other pruned or absent) the switch
                // passes that input only when its side is selected.
                let selected = node
                    .parameters
                    .get("selected")
                    .and_then(|value| value.as_str())
                    .unwrap_or("a");
                let live_side = enabled_edges
                    .iter()
                    .find(|edge| edge.destination_node == node_id)
                    .map(|edge| edge.destination_port.as_str());
                push_stage!(
                    node_id,
                    ProcessingStage::Gain {
                        linear: if live_side == Some(selected) {
                            1.0
                        } else {
                            0.0
                        },
                    }
                );
            }
            NodeKind::Duck => {
                let number = |name: &str, default: f64, range: std::ops::RangeInclusive<f64>| {
                    node.parameters
                        .get(name)
                        .and_then(|value| value.as_f64())
                        .filter(|value| value.is_finite())
                        .unwrap_or(default)
                        .clamp(*range.start(), *range.end()) as f32
                };
                let owner = owning_session_id(session.id.as_str());
                let flag = |name: &str, default: bool| {
                    node.parameters
                        .get(name)
                        .and_then(|value| value.as_bool())
                        .unwrap_or(default)
                };
                // Siege round mode follows the game phase instead of a node.
                let round = (node
                    .parameters
                    .get("trigger")
                    .and_then(|value| value.as_str())
                    == Some("siegeRound"))
                .then(|| {
                    [
                        ("duckMenu", true, ROUND_DUCK_MENU),
                        ("duckPrep", true, ROUND_DUCK_PREP),
                        ("duckBetweenRounds", true, ROUND_DUCK_BETWEEN_ROUNDS),
                        // Off by default: a round being played stays at full volume.
                        ("duckAction", false, ROUND_DUCK_ACTION),
                    ]
                    .into_iter()
                    .filter(|(name, default, _)| flag(name, *default))
                    .fold(0u8, |mask, (_, _, bit)| mask | bit)
                });
                // No trigger chosen (or itself): the audio passes unchanged.
                let key = node
                    .parameters
                    .get("keyNodeId")
                    .filter(|_| round.is_none())
                    .and_then(|value| value.as_str())
                    .filter(|key| !key.is_empty() && *key != node_id.as_str())
                    .map(|key| node_level_for(owner, key));
                let carry = node_level_for(owner, &format!("{}::duck-gain", node_id.as_str()));
                let amount = number("amountDb", 6.0, 0.0..=40.0);
                let (carried, _) = carry.read();
                push_stage!(
                    node_id,
                    ProcessingStage::Duck {
                        key,
                        round,
                        state: Box::new(RealtimeDsp::new(DuckState::new(
                            number("thresholdDb", -35.0, -80.0..=0.0),
                            amount,
                            number("attackMs", 20.0, 1.0..=500.0),
                            number("holdMs", 300.0, 0.0..=2_000.0),
                            number("releaseMs", 500.0, 20.0..=5_000.0),
                            if carried.is_finite() { carried } else { 0.0 },
                        ))),
                        carry,
                    }
                );
            }
            NodeKind::BassTreble | NodeKind::Dehum => {
                let number = |name: &str, default: f64, range: std::ops::RangeInclusive<f64>| {
                    node.parameters
                        .get(name)
                        .and_then(|value| value.as_f64())
                        .filter(|value| value.is_finite())
                        .unwrap_or(default)
                        .clamp(*range.start(), *range.end()) as f32
                };
                let sample_rate = sample_rate_hz as f32;
                let mut bands: [Option<audiorouter_dsp::BiquadParams>;
                    audiorouter_dsp::PARAMETRIC_EQ_BANDS] =
                    [None; audiorouter_dsp::PARAMETRIC_EQ_BANDS];
                if node.kind == NodeKind::BassTreble {
                    // Adjustable shelves include speech warmth and articulation.
                    bands[0] = Some(audiorouter_dsp::BiquadParams {
                        kind: audiorouter_dsp::FilterKind::LowShelf,
                        frequency_hz: number("bassFrequencyHz", 500.0, 80.0..=1_000.0),
                        q: 0.707,
                        gain_db: number("bassDb", 0.0, -12.0..=12.0),
                        sample_rate,
                    });
                    bands[1] = Some(audiorouter_dsp::BiquadParams {
                        kind: audiorouter_dsp::FilterKind::HighShelf,
                        frequency_hz: number("trebleFrequencyHz", 1_500.0, 800.0..=12_000.0)
                            .min(sample_rate_hz as f32 * 0.45),
                        q: 0.707,
                        gain_db: number("trebleDb", 0.0, -12.0..=12.0),
                        sample_rate,
                    });
                }
                let input_channels = node
                    .ports
                    .iter()
                    .find(|port| port.direction == audiorouter_domain::PortDirection::Input)
                    .map(|port| usize::from(port.channels))
                    .unwrap_or(1);
                let prepare = || {
                    if node.kind == NodeKind::Dehum {
                        audiorouter_dsp::ParametricEq::new_dehum(
                            sample_rate,
                            number("frequencyHz", 60.0, 45.0..=65.0),
                            number("amountPercent", 50.0, 0.0..=100.0),
                            node.parameters
                                .get("harmonics")
                                .and_then(|value| value.as_u64())
                                .unwrap_or(4)
                                .clamp(1, 8) as usize,
                            1,
                        )
                    } else {
                        audiorouter_dsp::ParametricEq::new(bands, 1)
                    }
                };
                let left = prepare().map_err(|_| GraphCompileError::UnsupportedTopology)?;
                let right = if input_channels == 2 {
                    Some(prepare().map_err(|_| GraphCompileError::UnsupportedTopology)?)
                } else {
                    None
                };
                push_stage!(
                    node_id,
                    ProcessingStage::ParametricEq {
                        left: Box::new(RealtimeDsp::new(left)),
                        right: right.map(|filter| Box::new(RealtimeDsp::new(filter))),
                        spectrum: None,
                    }
                );
            }
            NodeKind::Denoise => {
                let percent = |name: &str, default: f64| {
                    node.parameters
                        .get(name)
                        .and_then(|value| value.as_f64())
                        .filter(|value| value.is_finite())
                        .unwrap_or(default) as f32
                };
                let reduction = percent("reductionPercent", 70.0);
                let floor = percent("floorPercent", 10.0);
                let learning = node
                    .parameters
                    .get("learning")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false);
                let profile = node
                    .parameters
                    .get("noiseProfile")
                    .and_then(|value| value.as_str());
                let make = || {
                    Box::new(RealtimeDsp::new(audiorouter_dsp::spectral::Denoiser::new(
                        reduction, floor, profile, learning,
                    )))
                };
                push_stage!(
                    node_id,
                    ProcessingStage::Denoise {
                        left: make(),
                        right: make(),
                    }
                );
            }
            NodeKind::TimeShift => {
                let seconds = node
                    .parameters
                    .get("bufferSeconds")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(60)
                    .clamp(
                        10,
                        u64::from(audiorouter_dsp::timeshift::MAX_TIME_SHIFT_SECONDS),
                    ) as u32;
                let channels = node
                    .ports
                    .iter()
                    .find(|port| port.direction == audiorouter_domain::PortDirection::Input)
                    .map_or(2, |port| usize::from(port.channels));
                push_stage!(
                    node_id,
                    ProcessingStage::TimeShift {
                        state: time_shift_state_for(
                            session.id.as_str(),
                            node_id.as_str(),
                            channels,
                            seconds
                        ),
                    }
                );
            }
            NodeKind::FunVoiceChanger => push_stage!(
                node_id,
                ProcessingStage::FunVoiceChanger {
                    state: Arc::new(VoiceChangerState::new()),
                    target: Box::new(voice_changer_params(&node.parameters)),
                }
            ),
            NodeKind::FirFilter => {
                let media = node
                    .parameters
                    .get("mediaId")
                    .and_then(|value| value.as_str())
                    .and_then(|media_id| audio_media.get(media_id));
                match media {
                    // No impulse response chosen yet: pass audio through.
                    None => push_stage!(node_id, ProcessingStage::Gain { linear: 1.0 }),
                    Some(media) => {
                        let number = |name: &str, default: f64| {
                            node.parameters
                                .get(name)
                                .and_then(|value| value.as_f64())
                                .filter(|value| value.is_finite())
                                .unwrap_or(default) as f32
                        };
                        let gain = 10.0_f32.powf(number("gainDb", 0.0).clamp(-24.0, 12.0) / 20.0);
                        let wet = number("wetPercent", 100.0);
                        let frames = media
                            .frames()
                            .min(audiorouter_dsp::spectral::MAX_IMPULSE_RESPONSE);
                        let channel = |index: usize| {
                            let index = index.min(media.channels.saturating_sub(1));
                            (0..frames)
                                .map(|frame| media.samples[frame * media.channels + index])
                                .collect::<Vec<f32>>()
                        };
                        push_stage!(
                            node_id,
                            ProcessingStage::Fir {
                                left: Box::new(RealtimeDsp::new(
                                    audiorouter_dsp::spectral::Convolver::new(
                                        &channel(0),
                                        gain,
                                        wet
                                    )
                                )),
                                right: Box::new(RealtimeDsp::new(
                                    audiorouter_dsp::spectral::Convolver::new(
                                        &channel(1),
                                        gain,
                                        wet
                                    )
                                )),
                            }
                        );
                    }
                }
            }
            NodeKind::SpectralGate => {
                let number = |name: &str, default: f64| {
                    node.parameters
                        .get(name)
                        .and_then(|value| value.as_f64())
                        .filter(|value| value.is_finite())
                        .unwrap_or(default) as f32
                };
                let (threshold, reduction) =
                    (number("thresholdDb", 3.0), number("reductionDb", 40.0));
                let learning = node
                    .parameters
                    .get("learning")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false);
                let profile = node
                    .parameters
                    .get("noiseProfile")
                    .and_then(|value| value.as_str());
                let tap = Arc::new(audiorouter_dsp::spectral::SpectrumTap::default());
                let make = |tap: Option<Arc<audiorouter_dsp::spectral::SpectrumTap>>| {
                    Box::new(RealtimeDsp::new(
                        audiorouter_dsp::spectral::SpectralGate::new(
                            threshold, reduction, profile, learning, tap,
                        ),
                    ))
                };
                push_stage!(
                    node_id,
                    ProcessingStage::SpectralGate {
                        left: make(Some(tap.clone())),
                        right: make(None),
                        tap,
                    }
                );
            }
            NodeKind::SpeechDenoise => {
                let strength = node
                    .parameters
                    .get("strengthPercent")
                    .and_then(|value| value.as_f64())
                    .filter(|value| value.is_finite())
                    .unwrap_or(70.0) as f32;
                let make = || {
                    Box::new(RealtimeDsp::new(
                        audiorouter_dsp::spectral::SpeechDenoiser::new(
                            strength,
                            sample_rate_hz as f32,
                        ),
                    ))
                };
                push_stage!(
                    node_id,
                    ProcessingStage::SpeechDenoise {
                        left: make(),
                        right: make(),
                    }
                );
            }
            NodeKind::Declick => {
                let threshold = node
                    .parameters
                    .get("thresholdPercent")
                    .and_then(|value| value.as_f64())
                    .filter(|value| value.is_finite())
                    .unwrap_or(50.0) as f32;
                let make = || {
                    Box::new(RealtimeDsp::new(
                        audiorouter_dsp::restoration::Declicker::new(
                            threshold,
                            sample_rate_hz as f32,
                        ),
                    ))
                };
                push_stage!(
                    node_id,
                    ProcessingStage::Declick {
                        left: make(),
                        right: make(),
                    }
                );
            }
            NodeKind::Volume => {
                let percent = node
                    .parameters
                    .get("percent")
                    .and_then(|value| value.as_f64())
                    .filter(|percent| percent.is_finite())
                    .unwrap_or(100.0)
                    .clamp(0.0, 200.0) as f32;
                push_stage!(
                    node_id,
                    ProcessingStage::Gain {
                        linear: percent / 100.0,
                    }
                );
            }
            NodeKind::Gain => {
                let gain_db = node
                    .parameters
                    .get("gainDb")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(0.0) as f32;
                push_stage!(
                    node_id,
                    ProcessingStage::Gain {
                        linear: 10.0_f32.powf(gain_db / 20.0),
                    }
                );
            }
            NodeKind::Mute => {
                let muted = node
                    .parameters
                    .get("muted")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(true);
                push_stage!(node_id, ProcessingStage::Mute { muted });
            }
            NodeKind::ParametricEq => {
                let input_channels = node
                    .ports
                    .iter()
                    .find(|port| port.direction == audiorouter_domain::PortDirection::Input)
                    .map(|port| usize::from(port.channels))
                    .unwrap_or(1);
                let bands = std::array::from_fn(|index| {
                    let enabled_name = format!("band{index}Enabled");
                    let has_indexed_parameters = node
                        .parameters
                        .keys()
                        .any(|name| name.starts_with(&format!("band{index}")));
                    let enabled = node
                        .parameters
                        .get(&enabled_name)
                        .and_then(|value| value.as_bool())
                        .unwrap_or(if index == 0 && !has_indexed_parameters {
                            node.parameters.contains_key("frequencyHz")
                                || node.parameters.contains_key("q")
                                || node.parameters.contains_key("gainDb")
                        } else {
                            false
                        });
                    if !enabled {
                        return None;
                    }
                    let type_name = node
                        .parameters
                        .get(&format!("band{index}Type"))
                        .and_then(|value| value.as_str())
                        .unwrap_or("peaking");
                    let kind = match type_name {
                        "lowShelf" => audiorouter_dsp::FilterKind::LowShelf,
                        "highShelf" => audiorouter_dsp::FilterKind::HighShelf,
                        "lowPass" => audiorouter_dsp::FilterKind::LowPass,
                        "highPass" => audiorouter_dsp::FilterKind::HighPass,
                        "bandPass" => audiorouter_dsp::FilterKind::BandPass,
                        "allPass" => audiorouter_dsp::FilterKind::AllPass,
                        "notch" => audiorouter_dsp::FilterKind::Notch,
                        _ => audiorouter_dsp::FilterKind::Peaking,
                    };
                    let number = |indexed_name: String, legacy_name: &str, default: f64| {
                        node.parameters
                            .get(&indexed_name)
                            .or_else(|| {
                                (index == 0)
                                    .then(|| node.parameters.get(legacy_name))
                                    .flatten()
                            })
                            .and_then(|value| value.as_f64())
                            .unwrap_or(default) as f32
                    };
                    Some(audiorouter_dsp::BiquadParams {
                        kind,
                        frequency_hz: number(
                            format!("band{index}FrequencyHz"),
                            "frequencyHz",
                            1_000.0,
                        ),
                        q: number(format!("band{index}Q"), "q", 1.0),
                        gain_db: number(format!("band{index}GainDb"), "gainDb", 0.0),
                        sample_rate: sample_rate_hz as f32,
                    })
                });
                let left = audiorouter_dsp::ParametricEq::new(bands, 1)
                    .map_err(|_| GraphCompileError::UnsupportedTopology)?;
                let right = if input_channels == 2 {
                    Some(
                        audiorouter_dsp::ParametricEq::new(bands, 1)
                            .map_err(|_| GraphCompileError::UnsupportedTopology)?,
                    )
                } else {
                    None
                };
                push_stage!(
                    node_id,
                    ProcessingStage::ParametricEq {
                        left: Box::new(RealtimeDsp::new(left)),
                        right: right.map(|filter| Box::new(RealtimeDsp::new(filter))),
                        spectrum: Some({
                            let tap = Arc::new(audiorouter_dsp::spectral::SpectrumTap::default());
                            (
                                Box::new(RealtimeDsp::new(
                                    audiorouter_dsp::spectral::SpectrumAnalyzer::new(tap.clone()),
                                )),
                                tap,
                            )
                        }),
                    }
                );
            }
            NodeKind::Compressor => {
                let threshold_db = node
                    .parameters
                    .get("thresholdDb")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(-18.0) as f32;
                let ratio = node
                    .parameters
                    .get("ratio")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(3.0) as f32;
                let attack_ms = node
                    .parameters
                    .get("attackMs")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(10.0) as f32;
                let release_ms = node
                    .parameters
                    .get("releaseMs")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(150.0) as f32;
                let knee_db = node
                    .parameters
                    .get("kneeDb")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(6.0) as f32;
                let makeup_db = node
                    .parameters
                    .get("makeupDb")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(0.0) as f32;
                let input_channels = node
                    .ports
                    .iter()
                    .find(|port| port.direction == audiorouter_domain::PortDirection::Input)
                    .map(|port| usize::from(port.channels))
                    .unwrap_or(1);
                let params = audiorouter_dsp::CompressorParams {
                    threshold_db,
                    ratio,
                    attack_ms,
                    release_ms,
                    knee_db,
                    makeup_db,
                    sample_rate: sample_rate_hz as f32,
                };
                let detector_channels = if input_channels == 2 { 2 } else { 1 };
                let left = audiorouter_dsp::Compressor::new(params, detector_channels)
                    .map_err(|_| GraphCompileError::UnsupportedTopology)?;
                let right = None;
                push_stage!(
                    node_id,
                    ProcessingStage::Compressor {
                        left: Box::new(RealtimeDsp::new(left)),
                        right: right.map(|processor| Box::new(RealtimeDsp::new(processor))),
                    }
                );
            }
            NodeKind::Gate => {
                let threshold_db = node
                    .parameters
                    .get("thresholdDb")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(-45.0) as f32;
                let range_db = node
                    .parameters
                    .get("rangeDb")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(60.0) as f32;
                let hysteresis_db = node
                    .parameters
                    .get("hysteresisDb")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(3.0) as f32;
                let ratio = node
                    .parameters
                    .get("ratio")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(4.0) as f32;
                let attack_ms = node
                    .parameters
                    .get("attackMs")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(5.0) as f32;
                let hold_ms = node
                    .parameters
                    .get("holdMs")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(50.0) as f32;
                let release_ms = node
                    .parameters
                    .get("releaseMs")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(150.0) as f32;
                let input_channels = node
                    .ports
                    .iter()
                    .find(|port| port.direction == audiorouter_domain::PortDirection::Input)
                    .map(|port| usize::from(port.channels))
                    .unwrap_or(1);
                let params = audiorouter_dsp::GateParams {
                    threshold_db,
                    hysteresis_db,
                    ratio,
                    range_db,
                    attack_ms,
                    hold_ms,
                    release_ms,
                    sample_rate: sample_rate_hz as f32,
                };
                let detector_channels = if input_channels == 2 { 2 } else { 1 };
                let left = audiorouter_dsp::Gate::new(params, detector_channels)
                    .map_err(|_| GraphCompileError::UnsupportedTopology)?;
                let right = None;
                push_stage!(
                    node_id,
                    ProcessingStage::Gate {
                        left: Box::new(RealtimeDsp::new(left)),
                        right: right.map(|processor| Box::new(RealtimeDsp::new(processor))),
                    }
                );
            }
            NodeKind::Limiter => {
                let input_channels = node
                    .ports
                    .iter()
                    .find(|port| port.direction == audiorouter_domain::PortDirection::Input)
                    .map(|port| port.channels as usize)
                    .unwrap_or(1);
                let ceiling_db = node
                    .parameters
                    .get("ceilingDb")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(-1.0) as f32;
                let limiter = audiorouter_dsp::PeakLimiter::new_at_sample_rate(
                    audiorouter_dsp::LimiterParams {
                        ceiling_db,
                        lookahead_ms: node
                            .parameters
                            .get("lookaheadMs")
                            .and_then(|value| value.as_f64())
                            .unwrap_or(5.0) as f32,
                        release_ms: node
                            .parameters
                            .get("releaseMs")
                            .and_then(|value| value.as_f64())
                            .unwrap_or(100.0) as f32,
                    },
                    sample_rate_hz as f32,
                    input_channels,
                )
                .map_err(|_| GraphCompileError::UnsupportedTopology)?;
                push_stage!(
                    node_id,
                    ProcessingStage::Limiter {
                        limiter: Box::new(RealtimeDsp::new(limiter)),
                    }
                );
            }
            NodeKind::Delay => {
                let delay_ms = node
                    .parameters
                    .get("delayMs")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(0.0) as f32;
                let input_channels = node
                    .ports
                    .iter()
                    .find(|port| port.direction == audiorouter_domain::PortDirection::Input)
                    .map(|port| usize::from(port.channels))
                    .unwrap_or(1);
                let left = audiorouter_dsp::DelayLine::new(1_000.0, sample_rate_hz as f32, 1)
                    .and_then(|mut delay| {
                        delay.set_delay_ms(delay_ms)?;
                        Ok(delay)
                    })
                    .map_err(|_| GraphCompileError::UnsupportedTopology)?;
                let right = if input_channels == 2 {
                    Some(
                        audiorouter_dsp::DelayLine::new(1_000.0, sample_rate_hz as f32, 1)
                            .and_then(|mut delay| {
                                delay.set_delay_ms(delay_ms)?;
                                Ok(delay)
                            })
                            .map_err(|_| GraphCompileError::UnsupportedTopology)?,
                    )
                } else {
                    None
                };
                push_stage!(
                    node_id,
                    ProcessingStage::Delay {
                        left: Box::new(RealtimeDsp::new(left)),
                        right: right.map(|delay| Box::new(RealtimeDsp::new(delay))),
                    }
                );
            }
            NodeKind::GraphicEq => {
                let gains = std::array::from_fn(|index| {
                    node.parameters
                        .get(&format!("band{index}Db"))
                        .and_then(|value| value.as_f64())
                        .unwrap_or(0.0) as f32
                });
                let input_channels = node
                    .ports
                    .iter()
                    .find(|port| port.direction == audiorouter_domain::PortDirection::Input)
                    .map(|port| usize::from(port.channels))
                    .unwrap_or(1);
                let left = audiorouter_dsp::GraphicEq::new(gains, sample_rate_hz as f32, 1)
                    .map_err(|_| GraphCompileError::UnsupportedTopology)?;
                let right = if input_channels == 2 {
                    Some(
                        audiorouter_dsp::GraphicEq::new(gains, sample_rate_hz as f32, 1)
                            .map_err(|_| GraphCompileError::UnsupportedTopology)?,
                    )
                } else {
                    None
                };
                push_stage!(
                    node_id,
                    ProcessingStage::GraphicEq {
                        left: Box::new(RealtimeDsp::new(left)),
                        right: right.map(|processor| Box::new(RealtimeDsp::new(processor))),
                    }
                );
            }
            NodeKind::Pitch => {
                let semitones = node
                    .parameters
                    .get("semitones")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(0.0) as f32;
                let cents = node
                    .parameters
                    .get("cents")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(0.0) as f32;
                let input_channels = node
                    .ports
                    .iter()
                    .find(|port| port.direction == audiorouter_domain::PortDirection::Input)
                    .map(|port| usize::from(port.channels))
                    .unwrap_or(1);
                let params = audiorouter_dsp::PitchShiftParams {
                    semitones,
                    cents,
                    sample_rate: sample_rate_hz as f32,
                    channels: 1,
                    bypass: false,
                };
                let left = audiorouter_dsp::StreamingPitchShifter::new(params)
                    .map_err(|_| GraphCompileError::UnsupportedTopology)?;
                let right = if input_channels == 2 {
                    Some(
                        audiorouter_dsp::StreamingPitchShifter::new(params)
                            .map_err(|_| GraphCompileError::UnsupportedTopology)?,
                    )
                } else {
                    None
                };
                push_stage!(
                    node_id,
                    ProcessingStage::Pitch {
                        left: Box::new(RealtimeDsp::new(left)),
                        right: right.map(|processor| Box::new(RealtimeDsp::new(processor))),
                    }
                );
            }
            // An Instrument reuses the effect stage: the engine hands it a
            // silent block and the worker's rendered audio replaces it.
            NodeKind::Plugin | NodeKind::Instrument => push_stage!(
                node_id,
                ProcessingStage::Plugin {
                    processor: plugins
                        .get(&node.id)
                        .cloned()
                        .ok_or(GraphCompileError::UnsupportedTopology)?,
                }
            ),
            NodeKind::PhysicalOutput | NodeKind::VirtualCaptureSink | NodeKind::NetworkSend => {
                let index = stages
                    .iter()
                    .filter_map(|stage| match stage {
                        ProcessingStage::Meter { index } => Some(*index),
                        _ => None,
                    })
                    .max()
                    .map_or(0, |index| index + 1);
                push_stage!(node_id, ProcessingStage::Meter { index });
            }
            NodeKind::PhysicalInput
            | NodeKind::ApplicationCapture
            | NodeKind::EndpointLoopback
            | NodeKind::VirtualRenderSource
            | NodeKind::NetworkReceive
            | NodeKind::Mixer
            | NodeKind::Recorder => {}
            NodeKind::OutputSwitch => return Err(GraphCompileError::UnsupportedTopology),
            NodeKind::Meter => {
                let index = stages
                    .iter()
                    .filter_map(|stage| match stage {
                        ProcessingStage::Meter { index } => Some(*index),
                        _ => None,
                    })
                    .max()
                    .map_or(0, |index| index + 1);
                push_stage!(node_id, ProcessingStage::Meter { index });
            }
        }
        previous_node = Some(node_id);
    }
    let mut graph = RuntimeGraph::prepare_at_sample_rate_with_node_ids(
        generation,
        stages,
        sample_rate_hz,
        stage_node_ids,
    );
    graph.link_node_levels(session.id.as_str());
    graph.record_sources(session);
    graph.has_virtual_capture_sink = session
        .nodes
        .iter()
        .any(|node| node.enabled && node.kind == NodeKind::VirtualCaptureSink);
    Ok(graph)
}

/// Compile the supported mixer-convergence topology. This intentionally has a
/// separate return type because the ordinary single-block `RuntimeGraph`
/// cannot represent multiple live upstream buffers without silently dropping
/// a branch.
pub fn compile_mixer_session(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
) -> Result<CompiledMixerGraph, GraphCompileError> {
    use audiorouter_domain::NodeKind;

    validate_for_engine(session)?;
    let session = fold_input_channel_modes(session);
    let session = session.as_ref();
    let mixers = session
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Mixer && node.enabled && !node.bypass)
        .collect::<Vec<_>>();
    if mixers.len() != 1 {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let mixer = mixers[0];
    let incoming = session
        .edges
        .iter()
        .filter(|edge| edge.enabled && edge.destination_node == mixer.id)
        .collect::<Vec<_>>();
    let outgoing = session
        .edges
        .iter()
        .filter(|edge| edge.enabled && edge.source_node == mixer.id)
        .collect::<Vec<_>>();
    if incoming.len() < 2
        || outgoing.len() != 1
        || session.edges.iter().filter(|edge| edge.enabled).count() != incoming.len() + 1
    {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let mixer_input = mixer
        .ports
        .iter()
        .find(|port| port.name == incoming[0].destination_port)
        .filter(|port| port.direction == audiorouter_domain::PortDirection::Input)
        .ok_or(GraphCompileError::UnsupportedTopology)?;
    let mut source_ids = std::collections::HashSet::with_capacity(incoming.len());
    let mut matrices = Vec::with_capacity(incoming.len());
    for edge in incoming {
        let source = session
            .nodes
            .iter()
            .find(|node| node.id == edge.source_node)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        if !source.enabled
            || source.bypass
            || edge.destination_port != mixer_input.name
            || !source_ids.insert(source.id.clone())
        {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        let source_port = source
            .ports
            .iter()
            .find(|port| port.name == edge.source_port)
            .filter(|port| port.direction == audiorouter_domain::PortDirection::Output)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        if edge.matrix.len()
            != usize::from(mixer_input.channels) * usize::from(source_port.channels)
        {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        matrices.push(scaled_matrix(
            &edge.matrix,
            audiorouter_domain::mixer_input_volume(mixer, &source.id),
        ));
    }
    let output_edge = outgoing[0];
    let destination = session
        .nodes
        .iter()
        .find(|node| node.id == output_edge.destination_node)
        .ok_or(GraphCompileError::UnsupportedTopology)?;
    if destination.kind != NodeKind::PhysicalOutput || !destination.enabled || destination.bypass {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let mixer_output = mixer
        .ports
        .iter()
        .find(|port| port.name == output_edge.source_port)
        .filter(|port| port.direction == audiorouter_domain::PortDirection::Output)
        .ok_or(GraphCompileError::UnsupportedTopology)?;
    let destination_port = destination
        .ports
        .iter()
        .find(|port| port.name == output_edge.destination_port)
        .filter(|port| port.direction == audiorouter_domain::PortDirection::Input)
        .ok_or(GraphCompileError::UnsupportedTopology)?;
    if output_edge.matrix.len()
        != usize::from(destination_port.channels) * usize::from(mixer_output.channels)
    {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let mut participants = source_ids;
    participants.insert(mixer.id.clone());
    participants.insert(destination.id.clone());
    if session
        .nodes
        .iter()
        .any(|node| node.enabled && !participants.contains(&node.id))
    {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let mixer = MixerStage::new(usize::from(mixer_input.channels), matrices)
        .map_err(|_| GraphCompileError::UnsupportedTopology)?;
    Ok(CompiledMixerGraph {
        generation,
        mixer,
        output_matrix: output_edge.matrix.clone(),
    })
}

/// Compile an explicit mixer, optional linear processor chain, and bounded
/// fan-out to multiple destinations. This is the portable preparation boundary
/// for the common multi-input/many-output route; endpoint workers remain
/// separate adapters.
pub fn compile_mixer_fanout_session(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
) -> Result<CompiledMixerFanoutGraph, GraphCompileError> {
    compile_mixer_fanout_session_with_plugins(
        session,
        generation,
        &std::collections::HashMap::new(),
    )
}

/// Compile the bounded mixer/fan-out topology with already-bound plugin
/// stages. Plugin workers are prepared by the control/host layer; this
/// function only retains their realtime processors for callback execution.
pub fn compile_mixer_fanout_session_with_plugins(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
) -> Result<CompiledMixerFanoutGraph, GraphCompileError> {
    compile_mixer_fanout_session_with_plugins_and_audio(
        session,
        generation,
        plugins,
        &std::collections::HashMap::new(),
    )
}

/// As [`compile_mixer_fanout_session_with_plugins`], with decoded media for
/// chain processors that need it (a FIR Filter impulse response).
pub fn compile_mixer_fanout_session_with_plugins_and_audio(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
) -> Result<CompiledMixerFanoutGraph, GraphCompileError> {
    use audiorouter_domain::NodeKind;

    validate_for_engine(session)?;
    let session = fold_input_channel_modes(session);
    let session = session.as_ref();
    let session = silence_inactive_sources(session);
    let session = session.as_ref();
    let mixers = session
        .nodes
        .iter()
        .filter(|node| {
            matches!(node.kind, NodeKind::Mixer | NodeKind::InputSwitch)
                && node.enabled
                && !node.bypass
        })
        .collect::<Vec<_>>();
    if mixers.len() != 1 {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    compile_path_graph(
        session,
        PathConvergence::Mixer(mixers[0]),
        generation,
        plugins,
        audio_media,
    )
}

/// Where one independent path's inputs converge before its shared chain.
enum PathConvergence<'a> {
    /// An enabled Mixer or Input Switch with 2..8 inputs.
    Mixer(&'a audiorouter_domain::Node),
    /// A single source with no Mixer: its audio feeds the chain directly.
    Direct(&'a audiorouter_domain::Node),
}

/// The convergence half of a path: the prepared input stage and the point
/// from which the shared chain and output branches are walked.
struct PathEntry<'s> {
    mixer: MixerStage,
    input_chains: Vec<Option<MixerInputChain>>,
    input_switch: Option<InputSwitchState>,
    input_node_ids: Vec<audiorouter_domain::EntityId>,
    branch_edges: Vec<&'s audiorouter_domain::Edge>,
    branch_source_port: String,
    branch_source_channels: u8,
    current_node_id: audiorouter_domain::EntityId,
}

/// Compile one path: sources converge (Mixer or direct), then an optional
/// linear chain, then 1..8 output branches. Every enabled node of `session`
/// must take part, so callers pass one path's nodes and edges.
struct OutputBranchCompiler<'a> {
    session: &'a audiorouter_domain::Session,
    generation: RuntimeGeneration,
    plugins: &'a HashMap<audiorouter_domain::EntityId, Arc<dyn RealtimePluginProcessor>>,
    audio_media: &'a HashMap<String, Arc<DecodedAudio>>,
    participants: &'a mut std::collections::HashSet<audiorouter_domain::EntityId>,
    output_matrices: Vec<Vec<f32>>,
    output_node_ids: Vec<audiorouter_domain::EntityId>,
    output_sources: Vec<OutputBranchSource>,
    output_gates: Vec<Vec<OutputSwitchGate>>,
    output_switches: Vec<OutputSwitchState>,
    output_chains: Vec<OutputProcessorChain>,
}

impl OutputBranchCompiler<'_> {
    /// Walk a bounded, validated output tree at preparation time. Each tool
    /// has one input, is prepared once, and can feed several children.
    fn compile(
        &mut self,
        edge: &audiorouter_domain::Edge,
        source: OutputBranchSource,
        source_id: &audiorouter_domain::EntityId,
        source_port: &str,
        source_channels: u8,
        gates: &[OutputSwitchGate],
    ) -> Result<(), GraphCompileError> {
        use audiorouter_domain::{NodeKind, PortDirection};
        let session = self.session;
        let node = session
            .nodes
            .iter()
            .find(|node| node.id == edge.destination_node)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        let sink = matches!(
            node.kind,
            NodeKind::PhysicalOutput
                | NodeKind::VirtualCaptureSink
                | NodeKind::Recorder
                | NodeKind::NetworkSend
        );
        if sink && !node.enabled {
            return Ok(());
        }
        let input = node
            .ports
            .iter()
            .find(|port| {
                port.name == edge.destination_port && port.direction == PortDirection::Input
            })
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        if edge.source_node != *source_id
            || edge.source_port != source_port
            || edge.matrix.len() != usize::from(source_channels) * usize::from(input.channels)
        {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        if sink {
            if node.bypass
                || self.output_node_ids.len() >= MAX_FANOUT_BRANCHES
                || !self.participants.insert(node.id.clone())
            {
                return Err(GraphCompileError::UnsupportedTopology);
            }
            self.output_matrices.push(edge.matrix.clone());
            self.output_node_ids.push(node.id.clone());
            self.output_sources.push(source);
            self.output_gates.push(gates.to_vec());
            return Ok(());
        }
        if node.kind == NodeKind::OutputSwitch {
            if !self.participants.insert(node.id.clone()) {
                return Err(GraphCompileError::UnsupportedTopology);
            }
            let children = output_switch_children(session, node, input.channels)?;
            let state_index = self.output_switches.len();
            self.output_switches.push(OutputSwitchState::for_node(node));
            // One gated chain per used side, prepared before its children.
            let mut side_chains = [None::<usize>; 2];
            let mut child_gates = gates.to_vec();
            for child in children {
                let side_b = child.source_port == "b";
                // A disabled or bypassed routing node fails closed on both sides.
                let gate = OutputSwitchGate {
                    switch: state_index,
                    side_b,
                    muted: !node.enabled || node.bypass,
                };
                let chain_index = match side_chains[usize::from(side_b)] {
                    Some(index) => index,
                    None => {
                        let index = self.output_chains.len();
                        self.output_chains
                            .push(OutputProcessorChain::output_switch_side(
                                session.id.as_str(),
                                &node.id,
                                source,
                                edge.matrix.clone(),
                                input.channels,
                                self.generation,
                                self.plugins,
                                self.audio_media,
                                gate,
                            )?);
                        side_chains[usize::from(side_b)] = Some(index);
                        index
                    }
                };
                child_gates.push(gate);
                self.compile(
                    child,
                    OutputBranchSource::Chain(chain_index),
                    &node.id,
                    &child.source_port,
                    input.channels,
                    &child_gates,
                )?;
                child_gates.pop();
            }
            return Ok(());
        }
        if !self.participants.insert(node.id.clone()) {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        if !is_chain_processor(node.kind)
            || (hosts_plugin_worker(node.kind) && !self.plugins.contains_key(&node.id))
        {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        let output = node
            .ports
            .iter()
            .find(|port| port.direction == PortDirection::Output)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        if output.channels != input.channels {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        let children = session
            .edges
            .iter()
            .filter(|child| child.enabled && child.source_node == node.id)
            .collect::<Vec<_>>();
        if children.is_empty() {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        let graph = compile_processor_chain(
            session.id.as_str(),
            &format!("output_branch_{}", self.output_chains.len()),
            std::slice::from_ref(node),
            input.channels,
            self.generation,
            self.plugins,
            self.audio_media,
        )?;
        let index = self.output_chains.len();
        self.output_chains.push(OutputProcessorChain {
            source,
            entry_matrix: edge.matrix.clone(),
            graph,
            channels: usize::from(output.channels),
            block: RealtimeDsp::new(
                AudioBlock::new(usize::from(input.channels), PROCESSING_QUANTUM_FRAMES)
                    .map_err(|_| GraphCompileError::UnsupportedTopology)?,
            ),
            ready: AtomicBool::new(false),
            convergence: None,
            gate: None,
            sidechain: None,
        });
        for child in children {
            self.compile(
                child,
                OutputBranchSource::Chain(index),
                &node.id,
                &output.name,
                output.channels,
                gates,
            )?;
        }
        Ok(())
    }
}

fn compile_path_graph(
    session: &audiorouter_domain::Session,
    convergence: PathConvergence<'_>,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
) -> Result<CompiledMixerFanoutGraph, GraphCompileError> {
    use audiorouter_domain::PortDirection;
    use std::collections::HashSet;

    let mut participants = HashSet::new();
    let mut processing_nodes = Vec::new();
    let mixer_id = match &convergence {
        PathConvergence::Mixer(node) => Some(node.id.clone()),
        PathConvergence::Direct(_) => None,
    };
    let PathEntry {
        mixer,
        input_chains,
        input_switch,
        input_node_ids,
        mut branch_edges,
        mut branch_source_port,
        mut branch_source_channels,
        mut current_node_id,
    } = match convergence {
        PathConvergence::Mixer(mixer) => compile_mixer_entry(
            session,
            mixer,
            generation,
            plugins,
            audio_media,
            &mut participants,
        )?,
        PathConvergence::Direct(source) => compile_direct_entry(
            session,
            source,
            generation,
            plugins,
            audio_media,
            &mut participants,
            &mut processing_nodes,
        )?,
    };
    loop {
        if branch_edges.len() != 1 || branch_edges[0].source_node != current_node_id {
            break;
        }
        let edge = branch_edges[0];
        let destination = session
            .nodes
            .iter()
            .find(|node| node.id == edge.destination_node)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        if !is_chain_processor(destination.kind) {
            break;
        }
        if edge.source_port != branch_source_port
            || edge.matrix.len() != usize::from(branch_source_channels).pow(2)
        {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        let input = destination
            .ports
            .iter()
            .find(|port| port.direction == PortDirection::Input)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        let output = destination
            .ports
            .iter()
            .find(|port| port.direction == PortDirection::Output)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        if edge.destination_port != input.name || input.channels != branch_source_channels {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        if hosts_plugin_worker(destination.kind) && !plugins.contains_key(&destination.id) {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        processing_nodes.push(destination.clone());
        participants.insert(destination.id.clone());
        current_node_id = destination.id.clone();
        branch_source_port = output.name.clone();
        branch_source_channels = output.channels;
        branch_edges = session
            .edges
            .iter()
            .filter(|candidate| candidate.enabled && candidate.source_node == current_node_id)
            .collect();
    }
    // One output is the common "Mixer -> speakers" route; up to eight fan out.
    if !(1..=MAX_FANOUT_BRANCHES).contains(&branch_edges.len()) {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let mut branches = OutputBranchCompiler {
        session,
        generation,
        plugins,
        audio_media,
        participants: &mut participants,
        output_matrices: Vec::new(),
        output_node_ids: Vec::new(),
        output_sources: Vec::new(),
        output_gates: Vec::new(),
        output_switches: Vec::new(),
        output_chains: Vec::new(),
    };
    for edge in branch_edges {
        branches.compile(
            edge,
            OutputBranchSource::Mixed,
            &current_node_id,
            &branch_source_port,
            branch_source_channels,
            &[],
        )?;
    }
    let mut input_output_branches = Vec::new();
    if let Some(mixer_id) = mixer_id.as_ref() {
        for (input_index, feed) in session
            .edges
            .iter()
            .filter(|edge| edge.enabled && edge.destination_node == *mixer_id)
            .enumerate()
        {
            let source = session
                .nodes
                .iter()
                .find(|node| node.id == feed.source_node)
                .ok_or(GraphCompileError::UnsupportedTopology)?;
            let channels = source
                .ports
                .iter()
                .find(|port| {
                    port.name == feed.source_port && port.direction == PortDirection::Output
                })
                .ok_or(GraphCompileError::UnsupportedTopology)?
                .channels;
            let outgoing = session
                .edges
                .iter()
                .filter(|edge| {
                    edge.enabled
                        && edge.source_node == feed.source_node
                        && edge.destination_node != *mixer_id
                })
                .collect::<Vec<_>>();
            if !outgoing.is_empty() {
                input_output_branches.push(InputOutputBranch {
                    input_index,
                    channels: usize::from(channels),
                    block: RealtimeDsp::new(
                        AudioBlock::new(usize::from(channels), PROCESSING_QUANTUM_FRAMES)
                            .map_err(|_| GraphCompileError::UnsupportedTopology)?,
                    ),
                    ready: AtomicBool::new(false),
                });
            }
            for edge in outgoing {
                branches.compile(
                    edge,
                    OutputBranchSource::Input(input_index),
                    &feed.source_node,
                    &feed.source_port,
                    channels,
                    &[],
                )?;
            }
        }
    }
    let OutputBranchCompiler {
        output_matrices,
        output_node_ids,
        output_sources,
        output_gates,
        output_switches,
        output_chains,
        ..
    } = branches;
    if output_matrices.len() > MAX_FANOUT_BRANCHES
        || session
            .nodes
            .iter()
            .any(|node| node.enabled && !participants.contains(&node.id))
    {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let processing_graph = if processing_nodes.is_empty() {
        None
    } else {
        Some(compile_processor_chain(
            session.id.as_str(),
            "fanout_processing",
            &processing_nodes,
            branch_source_channels,
            generation,
            plugins,
            audio_media,
        )?)
    };
    let graph = CompiledMixerFanoutGraph {
        generation,
        mixer,
        input_chains,
        input_switch,
        processing_graph,
        privacy_mute: PrivacyMute::default(),
        input_meters: (0..input_node_ids.len())
            .map(|_| BlockMeter::default())
            .collect(),
        // Both entry compilers render a generator as stage 0 of its chain.
        input_meter_sources: input_node_ids
            .iter()
            .map(|id| {
                if session
                    .nodes
                    .iter()
                    .any(|node| &node.id == id && renders_own_audio(node.kind))
                {
                    InputMeterSource::InputChain
                } else {
                    InputMeterSource::Native
                }
            })
            .collect(),
        mixer_node_id: mixer_id,
        mixer_meter: BlockMeter::default(),
        input_mutes: Vec::new(),
        input_stamps: Vec::new(),
        chain_fed_by: Vec::new(),
        line_fed_by: Vec::new(),
        quantum_sequence: AtomicU64::new(0),
        output_meters: (0..output_node_ids.len())
            .map(|_| BlockMeter::default())
            .collect(),
        input_node_ids,
        output_matrices,
        output_node_ids,
        output_sources,
        output_gates,
        output_switches,
        output_chains,
        input_output_branches,
    };
    graph.link_node_levels(session.id.as_str());
    Ok(graph)
}

/// Prepare a Mixer or Input Switch convergence: per-input chains walked
/// upstream to each source, and the input matrices with per-input volume.
fn compile_mixer_entry<'s>(
    session: &'s audiorouter_domain::Session,
    mixer: &'s audiorouter_domain::Node,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
    participants: &mut std::collections::HashSet<audiorouter_domain::EntityId>,
) -> Result<PathEntry<'s>, GraphCompileError> {
    use audiorouter_domain::{NodeKind, PortDirection};

    let is_switch = mixer.kind == NodeKind::InputSwitch;
    let switch_selected_b = mixer
        .parameters
        .get("selected")
        .and_then(|value| value.as_str())
        == Some("b");
    let switch_fade_seconds = if mixer
        .parameters
        .get("fade")
        .and_then(|value| value.as_str())
        == Some("slow")
    {
        2.0
    } else {
        0.5
    };
    let incoming = session
        .edges
        .iter()
        .filter(|edge| edge.enabled && edge.destination_node == mixer.id)
        .collect::<Vec<_>>();
    let outgoing = session
        .edges
        .iter()
        .filter(|edge| edge.enabled && edge.source_node == mixer.id)
        .collect::<Vec<_>>();
    if incoming.is_empty() || incoming.len() > MAX_MIXER_INPUTS || (is_switch && incoming.len() > 2)
    {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let mixer_input = mixer
        .ports
        .iter()
        .find(|port| port.direction == PortDirection::Input)
        .ok_or(GraphCompileError::UnsupportedTopology)?;
    let mixer_output = mixer
        .ports
        .iter()
        .find(|port| port.direction == PortDirection::Output)
        .ok_or(GraphCompileError::UnsupportedTopology)?;
    let mut matrices = Vec::with_capacity(incoming.len());
    let mut input_node_ids = Vec::with_capacity(incoming.len());
    let mut input_chains = Vec::with_capacity(incoming.len());
    let mut switch_sides = Vec::with_capacity(incoming.len());
    let find_node = |id: &audiorouter_domain::EntityId| {
        session
            .nodes
            .iter()
            .find(|node| &node.id == id)
            .ok_or(GraphCompileError::UnsupportedTopology)
    };
    let output_port = |node: &audiorouter_domain::Node, name: &str| {
        node.ports
            .iter()
            .find(|port| port.name == name && port.direction == PortDirection::Output)
            .cloned()
            .ok_or(GraphCompileError::UnsupportedTopology)
    };
    for (input_index, edge) in incoming.into_iter().enumerate() {
        let upstream = find_node(&edge.source_node)?;
        let upstream_port = output_port(upstream, &edge.source_port)?;
        let destination_port = mixer
            .ports
            .iter()
            .find(|port| {
                port.name == edge.destination_port && port.direction == PortDirection::Input
            })
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        let side_ok = if is_switch {
            matches!(edge.destination_port.as_str(), "a" | "b")
                && !switch_sides.contains(&(edge.destination_port == "b"))
        } else {
            edge.destination_port == mixer_input.name
        };
        if !side_ok
            || destination_port.channels != mixer_input.channels
            || edge.matrix.len()
                != usize::from(mixer_input.channels) * usize::from(upstream_port.channels)
        {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        switch_sides.push(edge.destination_port == "b");
        // Walk upstream through a linear processor chain (for example a
        // Volume or EQ) to the node that actually produces this input.
        let mut chain = Vec::new();
        let mut entry_edge = edge;
        let mut current = upstream;
        while is_chain_processor(current.kind) {
            let feeds = session
                .edges
                .iter()
                .filter(|candidate| candidate.enabled && candidate.destination_node == current.id)
                .collect::<Vec<_>>();
            match feeds.as_slice() {
                [] => break,
                [feed] => {
                    if chain.len() >= MAX_MIXER_INPUT_CHAIN_NODES
                        || !participants.insert(current.id.clone())
                    {
                        return Err(GraphCompileError::UnsupportedTopology);
                    }
                    chain.push(current.clone());
                    entry_edge = *feed;
                    current = find_node(&feed.source_node)?;
                }
                _ => return Err(GraphCompileError::UnsupportedTopology),
            }
        }
        let source = current;
        let source_port = output_port(source, &entry_edge.source_port)?;
        // An off or bypassed source keeps its input and carries silence: its
        // connections were zeroed by `silence_inactive_sources`, and its
        // volume is zero here as well, for a generator that renders inside
        // this input's own chain.
        if !participants.insert(source.id.clone()) {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        input_node_ids.push(source.id.clone());
        let input_volume = if !source.enabled || source.bypass {
            0.0
        } else if is_switch {
            1.0
        } else {
            audiorouter_domain::mixer_input_volume(mixer, &upstream.id)
        };
        matrices.push(scaled_matrix(&edge.matrix, input_volume));
        // A generator (Test Signal, Audio File, Soundboard) produces its own
        // audio: it runs as the first stage of this input's chain, and the
        // native input only paces it with silent packets (its entry matrix is
        // therefore all zeros).
        let generator = renders_own_audio(source.kind);
        if chain.is_empty() && !generator {
            input_chains.push(None);
            continue;
        }
        chain.reverse();
        if generator {
            chain.insert(0, source.clone());
        }
        let chain_channels = upstream_port.channels;
        if !generator
            && entry_edge.matrix.len()
                != usize::from(chain_channels) * usize::from(source_port.channels)
        {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        if chain
            .iter()
            .any(|node| hosts_plugin_worker(node.kind) && !plugins.contains_key(&node.id))
        {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        let graph = compile_processor_chain(
            session.id.as_str(),
            &format!("mixer_input_{input_index}"),
            &chain,
            chain_channels,
            generation,
            plugins,
            audio_media,
        )?;
        let block = AudioBlock::new(usize::from(chain_channels), PROCESSING_QUANTUM_FRAMES)
            .map_err(|_| GraphCompileError::UnsupportedTopology)?;
        input_chains.push(Some(MixerInputChain {
            entry_matrix: if generator {
                vec![0.0; usize::from(chain_channels) * usize::from(source_port.channels)]
            } else {
                entry_edge.matrix.clone()
            },
            graph,
            block: RealtimeDsp::new(block),
        }));
    }
    participants.insert(mixer.id.clone());
    let mixer_stage = MixerStage::new(usize::from(mixer_input.channels), matrices)
        .map_err(|_| GraphCompileError::UnsupportedTopology)?;
    Ok(PathEntry {
        mixer: mixer_stage,
        input_chains,
        input_switch: is_switch
            .then(|| InputSwitchState::new(switch_selected_b, switch_fade_seconds, switch_sides)),
        input_node_ids,
        branch_edges: outgoing,
        branch_source_port: mixer_output.name.clone(),
        branch_source_channels: mixer_output.channels,
        current_node_id: mixer.id.clone(),
    })
}

/// Prepare a path with one source and no Mixer. The source becomes the only
/// input of a unity input stage. When its single connection enters a chain
/// processor, that connection's matrix is the input matrix, so a mono
/// microphone can feed a stereo chain exactly as the saved edge maps it.
fn compile_direct_entry<'s>(
    session: &'s audiorouter_domain::Session,
    source: &'s audiorouter_domain::Node,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
    participants: &mut std::collections::HashSet<audiorouter_domain::EntityId>,
    processing_nodes: &mut Vec<audiorouter_domain::Node>,
) -> Result<PathEntry<'s>, GraphCompileError> {
    use audiorouter_domain::PortDirection;

    let source_port = source
        .ports
        .iter()
        .find(|port| port.direction == PortDirection::Output)
        .ok_or(GraphCompileError::UnsupportedTopology)?;
    // An off or bypassed source keeps its input and carries silence (its
    // connections were zeroed by `silence_inactive_sources`).
    if !participants.insert(source.id.clone()) {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let source_channels = usize::from(source_port.channels);
    let generator = renders_own_audio(source.kind);
    let outgoing = session
        .edges
        .iter()
        .filter(|edge| edge.enabled && edge.source_node == source.id)
        .collect::<Vec<_>>();
    let first_processor = match outgoing.as_slice() {
        [edge] if !generator => session
            .nodes
            .iter()
            .find(|node| node.id == edge.destination_node && is_chain_processor(node.kind))
            .map(|node| (*edge, node)),
        _ => None,
    };
    let identity = |width: usize| {
        (0..width * width)
            .map(|index| if index % (width + 1) == 0 { 1.0 } else { 0.0 })
            .collect::<Vec<f32>>()
    };
    let (
        matrix,
        stage_channels,
        branch_edges,
        branch_source_port,
        branch_source_channels,
        current_node_id,
    ) = if let Some((edge, first)) = first_processor {
        let input = first
            .ports
            .iter()
            .find(|port| port.direction == PortDirection::Input)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        let output = first
            .ports
            .iter()
            .find(|port| port.direction == PortDirection::Output)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        // A disabled or bypassed first processor still starts the chain:
        // the processor chain compiles it as its dry bypass (GRAPH-05).
        if edge.source_port != source_port.name
            || edge.destination_port != input.name
            || edge.matrix.len() != usize::from(input.channels) * source_channels
            || (hosts_plugin_worker(first.kind) && !plugins.contains_key(&first.id))
            || !participants.insert(first.id.clone())
        {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        processing_nodes.push(first.clone());
        let next = session
            .edges
            .iter()
            .filter(|candidate| candidate.enabled && candidate.source_node == first.id)
            .collect::<Vec<_>>();
        (
            edge.matrix.clone(),
            input.channels,
            next,
            output.name.clone(),
            output.channels,
            first.id.clone(),
        )
    } else {
        (
            identity(source_channels),
            source_port.channels,
            outgoing,
            source_port.name.clone(),
            source_port.channels,
            source.id.clone(),
        )
    };
    // A generator produces its own audio in a one-stage input chain; the
    // native input only paces it with silent packets.
    let input_chain = if generator {
        let graph = compile_processor_chain(
            session.id.as_str(),
            "direct_input",
            std::slice::from_ref(source),
            source_port.channels,
            generation,
            plugins,
            audio_media,
        )?;
        let block = AudioBlock::new(source_channels, PROCESSING_QUANTUM_FRAMES)
            .map_err(|_| GraphCompileError::UnsupportedTopology)?;
        Some(MixerInputChain {
            entry_matrix: vec![0.0; source_channels * source_channels],
            graph,
            block: RealtimeDsp::new(block),
        })
    } else {
        None
    };
    let mixer = MixerStage::new(usize::from(stage_channels), vec![matrix])
        .map_err(|_| GraphCompileError::UnsupportedTopology)?;
    Ok(PathEntry {
        mixer,
        input_chains: vec![input_chain],
        input_switch: None,
        input_node_ids: vec![source.id.clone()],
        branch_edges,
        branch_source_port,
        branch_source_channels,
        current_node_id,
    })
}

/// Independent paths of one session (GRAPH-15), compiled for the native
/// multi-input worker. Inputs are numbered path by path. Outputs are
/// numbered with every physical output first (in path order) and the
/// virtual/recorder branches after them, which is the order the native
/// output owner opens render clients and tap branches.
pub struct CompiledPathSet {
    paths: Vec<CompiledMixerFanoutGraph>,
    output_positions: Vec<Vec<usize>>,
    input_node_ids: Vec<audiorouter_domain::EntityId>,
    output_node_ids: Vec<audiorouter_domain::EntityId>,
    skipped_nodes: Vec<audiorouter_domain::EntityId>,
}

impl CompiledPathSet {
    /// Keep active source transports during a live rebuild. Source
    /// configuration and sample rate must be identical to the prior graph.
    pub fn retain_unchanged_source_transports(
        &mut self,
        sources: &HashMap<audiorouter_domain::EntityId, SourceTransport>,
    ) {
        for path in &mut self.paths {
            path.retain_unchanged_source_transports(sources);
        }
    }

    /// A set holding one already-compiled Mixer path, outputs in branch order.
    pub fn single(graph: CompiledMixerFanoutGraph) -> Self {
        let outputs = graph.output_node_ids().to_vec();
        Self {
            output_positions: vec![(0..outputs.len()).collect()],
            input_node_ids: graph.input_node_ids().to_vec(),
            output_node_ids: outputs,
            paths: vec![graph],
            skipped_nodes: Vec::new(),
        }
    }

    pub fn generation(&self) -> RuntimeGeneration {
        self.paths[0].generation()
    }

    pub fn path_count(&self) -> usize {
        self.paths.len()
    }

    /// The nodes of the paths that were left out because nothing receives
    /// their sound while another path plays (F6, WP4 stage 4c), in path order.
    /// Empty when every path plays. A message for the person is the control
    /// layer's to write.
    pub fn skipped_nodes(&self) -> &[audiorouter_domain::EntityId] {
        &self.skipped_nodes
    }

    /// The compiled independent paths, in input order (read-only; used by
    /// offline qualification to process blocks without devices).
    pub fn paths(&self) -> &[CompiledMixerFanoutGraph] {
        &self.paths
    }

    /// The delay, in frames, of every feed that has a delay line (GRAPH-10
    /// alignment), path by path. Differential testing only.
    #[doc(hidden)]
    pub fn feed_delays_for_differential_tests(&self) -> Vec<usize> {
        self.paths
            .iter()
            .flat_map(|path| path.output_chains.iter())
            .filter_map(|chain| chain.convergence.as_ref())
            .flat_map(|convergence| convergence.delays.iter().flatten())
            .map(feed_delay::FeedDelay::delay_frames)
            .collect()
    }

    /// The delay, in frames, of every feed that has a delay line, by the ID of
    /// the edge that carries it. A feed with no line waits for nothing.
    /// Differential testing only.
    #[doc(hidden)]
    pub fn planned_delays_for_differential_tests(
        &self,
    ) -> std::collections::HashMap<audiorouter_domain::EntityId, usize> {
        self.paths
            .iter()
            .flat_map(|path| path.output_chains.iter())
            .filter_map(|chain| chain.convergence.as_ref())
            .flat_map(|convergence| convergence.delays.iter().flatten())
            .map(|delay| (delay.edge_id.clone(), delay.delay_frames()))
            .collect()
    }

    /// Source nodes in native input order (path by path).
    pub fn input_node_ids(&self) -> &[audiorouter_domain::EntityId] {
        &self.input_node_ids
    }

    /// Output nodes in native output order (physical outputs first).
    pub fn output_node_ids(&self) -> &[audiorouter_domain::EntityId] {
        &self.output_node_ids
    }

    /// Source nodes of each path, in path order.
    pub fn path_input_node_ids(&self) -> impl Iterator<Item = &[audiorouter_domain::EntityId]> {
        self.paths
            .iter()
            .map(CompiledMixerFanoutGraph::input_node_ids)
    }
}

/// Split a session into its independent paths: the weakly connected
/// components of its enabled connections, in the order their first node
/// appears. Each returned session keeps the original id, so per-node state
/// shared with the session (Time Shift, transports) is still found. Nodes
/// with no enabled connection belong to no path and are left out.
pub fn independent_path_sessions(
    session: &audiorouter_domain::Session,
) -> Vec<audiorouter_domain::Session> {
    let index_of =
        |id: &audiorouter_domain::EntityId| session.nodes.iter().position(|node| &node.id == id);
    let mut parent = (0..session.nodes.len()).collect::<Vec<_>>();
    fn root(parent: &mut [usize], mut node: usize) -> usize {
        while parent[node] != node {
            parent[node] = parent[parent[node]];
            node = parent[node];
        }
        node
    }
    let mut connected = vec![false; session.nodes.len()];
    for edge in session.edges.iter().filter(|edge| edge.enabled) {
        let (Some(source), Some(destination)) = (
            index_of(&edge.source_node),
            index_of(&edge.destination_node),
        ) else {
            continue;
        };
        connected[source] = true;
        connected[destination] = true;
        let (a, b) = (root(&mut parent, source), root(&mut parent, destination));
        if a != b {
            parent[a.max(b)] = a.min(b);
        }
    }
    let component_of = (0..session.nodes.len())
        .map(|index| root(&mut parent, index))
        .collect::<Vec<_>>();
    let mut roots = Vec::new();
    for index in 0..session.nodes.len() {
        if connected[index] && !roots.contains(&component_of[index]) {
            roots.push(component_of[index]);
        }
    }
    roots
        .into_iter()
        .map(|component| {
            let nodes = session
                .nodes
                .iter()
                .enumerate()
                .filter(|(index, _)| connected[*index] && component_of[*index] == component)
                .map(|(_, node)| node.clone())
                .collect::<Vec<_>>();
            let edges = session
                .edges
                .iter()
                .filter(|edge| edge.enabled && nodes.iter().any(|node| node.id == edge.source_node))
                .cloned()
                .collect();
            audiorouter_domain::Session {
                id: session.id.clone(),
                name: session.name.clone(),
                schema_version: session.schema_version,
                revision: session.revision,
                nodes,
                edges,
            }
        })
        .collect()
}

/// Compile every independent path of a session for one native multi-input
/// worker. A path is one connected DAG of sources, prepared tools and explicit
/// Mixers/Input Switches, then 1..8 outputs. Paths never exchange audio:
/// summing needs an explicit Mixer. An unsupported path is rejected with
/// its position and first node named; no path falls back to a shared mix.
/// Built-in processors work at any channel count, so a chain's width is set
/// by what cannot adapt. When a built-in tool in a linear chain declares
/// another width (for example a stereo tool added to a mono microphone chain
/// of mono plugins), it is compiled at the chain's width instead of the path
/// being refused. A chain's width is its plugins' input width (their workers
/// are sized from their ports), otherwise its first tool's input width. Only
/// edges whose matrix no longer fits change: mono is copied to every
/// channel, several channels are averaged into mono, equal widths are
/// identity. Returns the session unchanged when nothing needs adapting.
fn harmonize_chain_widths(
    session: &audiorouter_domain::Session,
) -> std::borrow::Cow<'_, audiorouter_domain::Session> {
    use audiorouter_domain::{EntityId, NodeKind, PortDirection};

    let node = |id: &EntityId| session.nodes.iter().find(|node| &node.id == id);
    let in_chain = |kind: NodeKind| is_chain_processor(kind) || kind == NodeKind::Plugin;
    let outgoing = |id: &EntityId| {
        session
            .edges
            .iter()
            .filter(|edge| edge.enabled && &edge.source_node == id)
            .collect::<Vec<_>>()
    };
    let incoming = |id: &EntityId| {
        session
            .edges
            .iter()
            .filter(|edge| edge.enabled && &edge.destination_node == id)
            .collect::<Vec<_>>()
    };
    let input_width = |node: &audiorouter_domain::Node| {
        node.ports
            .iter()
            .find(|port| port.direction == PortDirection::Input)
            .map(|port| port.channels)
    };
    let mut adapt: Vec<(EntityId, u8)> = Vec::new();
    for start in session.nodes.iter().filter(|node| in_chain(node.kind)) {
        let into = incoming(&start.id);
        let continues_a_run = into.len() == 1
            && node(&into[0].source_node).is_some_and(|upstream| {
                in_chain(upstream.kind) && outgoing(&upstream.id).len() == 1
            });
        if continues_a_run {
            continue;
        }
        let mut run = vec![start];
        loop {
            let out = outgoing(&run[run.len() - 1].id);
            let [edge] = out.as_slice() else { break };
            let Some(next) = node(&edge.destination_node) else {
                break;
            };
            if !in_chain(next.kind)
                || incoming(&next.id).len() != 1
                || run.iter().any(|member| member.id == next.id)
            {
                break;
            }
            run.push(next);
        }
        let Some(width) = run
            .iter()
            .find(|member| member.kind == NodeKind::Plugin)
            .or(run.first())
            .and_then(|member| input_width(member))
        else {
            continue;
        };
        for member in run.iter().filter(|member| member.kind != NodeKind::Plugin) {
            if member.ports.iter().any(|port| port.channels != width) {
                adapt.push((member.id.clone(), width));
            }
        }
        // A Mixer path runs its chain at the Mixer's width, so a Mixer whose
        // only output feeds this run mixes at the run's width (its input
        // edges are re-matrixed below). A stereo Mixer before a mono plugin
        // otherwise made the whole path "not supported".
        let mixer = match into.as_slice() {
            [feed] => node(&feed.source_node).filter(|upstream| {
                matches!(upstream.kind, NodeKind::Mixer | NodeKind::InputSwitch)
                    && outgoing(&upstream.id).len() == 1
                    && upstream.ports.iter().any(|port| port.channels != width)
            }),
            _ => None,
        };
        if let Some(mixer) = mixer {
            adapt.push((mixer.id.clone(), width));
        }
    }
    if adapt.is_empty() {
        return std::borrow::Cow::Borrowed(session);
    }
    let mut owned = session.clone();
    for (id, width) in adapt {
        if let Some(node) = owned.nodes.iter_mut().find(|node| node.id == id) {
            for port in &mut node.ports {
                port.channels = width;
            }
        }
    }
    let port_width = |nodes: &[audiorouter_domain::Node], id: &EntityId, name: &str| {
        nodes
            .iter()
            .find(|node| &node.id == id)
            .and_then(|node| node.ports.iter().find(|port| port.name == name))
            .map(|port| usize::from(port.channels))
    };
    let nodes = owned.nodes.clone();
    for edge in &mut owned.edges {
        let (Some(from), Some(to)) = (
            port_width(&nodes, &edge.source_node, &edge.source_port),
            port_width(&nodes, &edge.destination_node, &edge.destination_port),
        ) else {
            continue;
        };
        if edge.matrix.len() != from * to {
            // A connection that carries nothing (the control plane zeroes the
            // matrices of an input that is off or bypassed) must still carry
            // nothing at the new width: the default below would turn it back on.
            let silent = !edge.matrix.is_empty() && edge.matrix.iter().all(|gain| *gain == 0.0);
            edge.matrix = (0..to * from)
                .map(|index| {
                    let (destination, source) = (index / from, index % from);
                    if silent {
                        0.0
                    } else if from == 1 {
                        1.0
                    } else if to == 1 {
                        1.0 / from as f32
                    } else if destination == source {
                        1.0
                    } else {
                        0.0
                    }
                })
                .collect();
        }
    }
    std::borrow::Cow::Owned(owned)
}

pub fn compile_native_paths_with_plugins_and_audio(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
) -> Result<CompiledPathSet, GraphCompileError> {
    compile_native_paths_with_plugin_flags(
        session,
        generation,
        plugins,
        audio_media,
        &std::collections::HashSet::new(),
    )
}

/// As `compile_native_paths_with_plugins_and_audio`, for a caller that turned
/// plugin nodes on before compiling. A plugin that is off or bypassed in the
/// saved session still runs in the graph (its bridge passes the audio dry), so
/// the caller rewrites its flags to on; the audio still goes through the
/// worker's pipeline (one quantum on a run's first instance), but the plugin's
/// own latency is not added. `inactive_plugins` names those nodes, from the
/// flags as saved, so the alignment plan counts what really arrives. The
/// bridge's own `active` flag is deliberately not read: it is not a session
/// fact, and a live change must not need a recompile to be right.
pub fn compile_native_paths_with_plugin_flags(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
    inactive_plugins: &std::collections::HashSet<audiorouter_domain::EntityId>,
) -> Result<CompiledPathSet, GraphCompileError> {
    compile_native_paths_choosing(
        session,
        generation,
        plugins,
        audio_media,
        PathCompiler::Product,
        DEFAULT_ALIGNMENT_RULE,
        inactive_plugins,
    )
}

/// Compile as the product did before WP4 stage 4c: only a path with two or
/// more Mixers or Input Switches, or a plugin side-chain, goes to the
/// connected compiler; every other path to `compile_path_graph`. Differential
/// testing only (it is the "A" side until the golden recordings replace it).
#[doc(hidden)]
pub fn compile_native_paths_with_legacy_dispatch_for_differential_tests(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
) -> Result<CompiledPathSet, GraphCompileError> {
    compile_native_paths_choosing(
        session,
        generation,
        plugins,
        audio_media,
        PathCompiler::Legacy,
        DEFAULT_ALIGNMENT_RULE,
        &std::collections::HashSet::new(),
    )
}

/// Which compiler `compile_native_paths_choosing` hands each path to. The
/// product always uses `Connected`; `Legacy` exists so the differential test
/// (configuration review, WP4 stage 4a) can still compile a prepared path the
/// way the product did. It is private: only the `_for_differential_tests`
/// functions can pick it, and a test fails if any crate outside the engine
/// names them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PathCompiler {
    /// A path with two or more Mixers or Input Switches, or a plugin
    /// side-chain, goes to `connected_mixers::compile`; every other path to
    /// `compile_path_graph`.
    Legacy,
    /// Every path goes to `connected_mixers::compile`.
    Connected,
    /// As `Connected`, with the rules only the product enforces: a dry copy
    /// beside a plugin is refused until F42 is fixed (see
    /// `alignment::dry_copy_beside_plugin`).
    Product,
}

/// The dispatch rule of `PathCompiler::Legacy`, in one place.
fn shipped_compiler_is_connected(component: &audiorouter_domain::Session) -> bool {
    use audiorouter_domain::NodeKind;

    component
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Mixer | NodeKind::InputSwitch))
        .count()
        > 1
        || component
            .nodes
            .iter()
            .any(|node| node.plugin_sidechain_port().is_some())
}

/// The preparation steps of the multi-path compiler and the split into
/// independent paths, shared by the product and the differential test.
fn prepare_native_path_components(
    session: &audiorouter_domain::Session,
) -> Result<Vec<audiorouter_domain::Session>, GraphCompileError> {
    Ok(split_native_paths(session)?
        .into_iter()
        .map(|component| finish_path(component, false))
        .collect())
}

/// Validation, pruning (before `drop_keys_of_pruned_nodes`, which reads what is
/// left) and the split into independent paths.
fn split_native_paths(
    session: &audiorouter_domain::Session,
) -> Result<Vec<audiorouter_domain::Session>, GraphCompileError> {
    validate_for_engine(session)?;
    let session = prune_inactive_upstream(session);
    let session = session.as_ref();
    let session = drop_keys_of_pruned_nodes(session);
    Ok(independent_path_sessions(session.as_ref()))
}

/// The matrix steps of one path. `harmonize` is for the shipped single-path
/// compiler only: it needs a run of tools at one width, and it must run before
/// the channel-mode fold (which reads the matrices it resizes). The connected
/// compiler works node by node at each node's own width (F24, F36, F37).
fn finish_path(
    component: audiorouter_domain::Session,
    harmonize: bool,
) -> audiorouter_domain::Session {
    let harmonized;
    let session = if harmonize {
        harmonized = harmonize_chain_widths(&component);
        harmonized.as_ref()
    } else {
        &component
    };
    let session = fold_input_channel_modes(session);
    let session = session.as_ref();
    // After the steps above: they rebuild matrices and would undo the silence.
    silence_inactive_sources(session).into_owned()
}

/// Compile the session the way `compile_native_paths_with_plugins_and_audio`
/// does, except that every path goes to the connected-Mixer compiler.
/// Differential testing only; nothing in the product may call it.
#[doc(hidden)]
pub fn compile_native_paths_always_connected_for_differential_tests(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
) -> Result<CompiledPathSet, GraphCompileError> {
    compile_native_paths_choosing(
        session,
        generation,
        plugins,
        audio_media,
        PathCompiler::Connected,
        DEFAULT_ALIGNMENT_RULE,
        &std::collections::HashSet::new(),
    )
}

/// As above, with the alignment rule chosen: the literal reading of GRAPH-10
/// (`AlignmentRule::EveryFeed`) against the one the product uses. Differential
/// testing only.
#[doc(hidden)]
pub fn compile_native_paths_always_connected_with_rule_for_differential_tests(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
    rule: AlignmentRule,
) -> Result<CompiledPathSet, GraphCompileError> {
    compile_native_paths_choosing(
        session,
        generation,
        plugins,
        audio_media,
        PathCompiler::Connected,
        rule,
        &std::collections::HashSet::new(),
    )
}

/// As `compile_native_paths_with_plugin_flags`, without the one rule only the
/// product enforces (a dry copy beside a plugin is refused until F42 is fixed),
/// so the alignment of such a route can still be tested. Differential testing
/// only.
#[doc(hidden)]
pub fn compile_native_paths_with_plugin_flags_for_differential_tests(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
    inactive_plugins: &std::collections::HashSet<audiorouter_domain::EntityId>,
) -> Result<CompiledPathSet, GraphCompileError> {
    compile_native_paths_choosing(
        session,
        generation,
        plugins,
        audio_media,
        PathCompiler::Connected,
        DEFAULT_ALIGNMENT_RULE,
        inactive_plugins,
    )
}

/// The independent paths of the session after the preparation steps, as the
/// compilers receive them (unfed tools pruned, widths harmonised, silent
/// sources silenced). The alignment plan is made on these, so a check of it
/// must read these and not the saved session. `None` when preparation refuses
/// the session. Differential testing only.
#[doc(hidden)]
pub fn prepared_paths_for_differential_tests(
    session: &audiorouter_domain::Session,
) -> Option<Vec<audiorouter_domain::Session>> {
    prepare_native_path_components(session).ok()
}

/// How many independent paths of the session (after the preparation steps)
/// the shipped dispatch gives to `compile_path_graph`, and how many to the
/// connected compiler. `None` when preparation refuses the session.
/// Differential testing only.
#[doc(hidden)]
pub fn shipped_compiler_split_for_differential_tests(
    session: &audiorouter_domain::Session,
) -> Option<(usize, usize)> {
    let components = prepare_native_path_components(session).ok()?;
    let connected = components
        .iter()
        .filter(|component| shipped_compiler_is_connected(component))
        .count();
    Some((components.len() - connected, connected))
}

/// The levels the compiled graphs of `session_id` publish for Duck triggers,
/// by node ID (`link_node_levels`), as a sorted list. Differential testing only.
#[doc(hidden)]
pub fn published_node_levels_for_differential_tests(session_id: &str) -> Vec<(String, f32)> {
    let owner = owning_session_id(session_id).to_owned();
    let registry = node_level_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut levels = registry
        .iter()
        .filter(|((session, _), _)| *session == owner)
        .filter_map(|((_, node), level)| {
            level.upgrade().map(|level| (node.clone(), level.read().0))
        })
        .collect::<Vec<_>>();
    levels.sort_by(|a, b| a.0.cmp(&b.0));
    levels
}

fn compile_native_paths_choosing(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
    compiler: PathCompiler,
    alignment_rule: AlignmentRule,
    inactive_plugins: &std::collections::HashSet<audiorouter_domain::EntityId>,
) -> Result<CompiledPathSet, GraphCompileError> {
    use audiorouter_domain::NodeKind;

    let components = split_native_paths(session)?
        .into_iter()
        .map(|component| {
            let harmonize =
                compiler == PathCompiler::Legacy && !shipped_compiler_is_connected(&component);
            finish_path(component, harmonize)
        })
        .collect::<Vec<_>>();
    if components.is_empty() {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let mut paths = Vec::with_capacity(components.len());
    let mut skipped_nodes = Vec::new();
    let mut first_unfinished = None;
    for (index, component) in components.iter().enumerate() {
        let unsupported = || {
            GraphCompileError::UnsupportedPath(format!(
                "path {} (starting at \"{}\")",
                index + 1,
                component
                    .nodes
                    .first()
                    .map_or("", |node| node.name.as_str())
            ))
        };
        if compiler != PathCompiler::Legacy || shipped_compiler_is_connected(component) {
            if compiler == PathCompiler::Product
                && alignment::dry_copy_beside_plugin(component).is_some()
            {
                return Err(GraphCompileError::UnsupportedPath(format!(
                    "path {} (starting at \"{}\") sends one input beside a plugin and without it to the same Mixer",
                    index + 1,
                    component.nodes.first().map_or("", |node| node.name.as_str())
                )));
            }
            // F6: a path with nothing to receive its sound is left out when
            // another path plays, and reported; alone it is still refused.
            if compiler != PathCompiler::Legacy && !connected_mixers::has_receiver(component) {
                skipped_nodes.extend(component.nodes.iter().map(|node| node.id.clone()));
                first_unfinished.get_or_insert_with(unsupported);
                continue;
            }
            paths.push(
                connected_mixers::compile(
                    component,
                    generation,
                    plugins,
                    audio_media,
                    alignment_rule,
                    inactive_plugins,
                )
                .map_err(|error| match error {
                    GraphCompileError::UnsupportedTopology => unsupported(),
                    other => other,
                })?,
            );
            continue;
        }
        let mixers = component
            .nodes
            .iter()
            .filter(|node| {
                matches!(node.kind, NodeKind::Mixer | NodeKind::InputSwitch)
                    && node.enabled
                    && !node.bypass
            })
            .collect::<Vec<_>>();
        let convergence = match mixers.as_slice() {
            [mixer] => PathConvergence::Mixer(mixer),
            [] => {
                let sources = component
                    .nodes
                    .iter()
                    .filter(|node| {
                        !component
                            .edges
                            .iter()
                            .any(|edge| edge.destination_node == node.id)
                    })
                    .collect::<Vec<_>>();
                match sources.as_slice() {
                    [source] => PathConvergence::Direct(source),
                    _ => return Err(unsupported()),
                }
            }
            _ => return Err(unsupported()),
        };
        let graph = compile_path_graph(component, convergence, generation, plugins, audio_media)
            .map_err(|error| match error {
                GraphCompileError::UnsupportedTopology => unsupported(),
                other => other,
            })?;
        paths.push(graph);
    }
    if paths.is_empty() {
        return Err(first_unfinished.unwrap_or(GraphCompileError::UnsupportedTopology));
    }
    let input_count = paths
        .iter()
        .map(CompiledMixerFanoutGraph::input_count)
        .sum::<usize>();
    let output_count = paths
        .iter()
        .map(CompiledMixerFanoutGraph::branch_count)
        .sum::<usize>();
    if input_count > MAX_AUDIO_TAPS || output_count > MAX_AUDIO_TAPS {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let is_physical = |id: &audiorouter_domain::EntityId| {
        components.iter().any(|component| {
            component
                .nodes
                .iter()
                .any(|node| &node.id == id && node.kind == NodeKind::PhysicalOutput)
        })
    };
    let mut output_node_ids = Vec::with_capacity(output_count);
    for physical in [true, false] {
        for graph in &paths {
            output_node_ids.extend(
                graph
                    .output_node_ids()
                    .iter()
                    .filter(|id| is_physical(id) == physical)
                    .cloned(),
            );
        }
    }
    let output_positions = paths
        .iter()
        .map(|graph| {
            graph
                .output_node_ids()
                .iter()
                .map(|id| {
                    output_node_ids
                        .iter()
                        .position(|candidate| candidate == id)
                        .expect("listed above")
                })
                .collect()
        })
        .collect();
    let input_node_ids = paths
        .iter()
        .flat_map(|graph| graph.input_node_ids().iter().cloned())
        .collect();
    Ok(CompiledPathSet {
        paths,
        output_positions,
        input_node_ids,
        output_node_ids,
        skipped_nodes,
    })
}

/// Compile a linear processor chain as its own runtime graph by wrapping it
/// between a synthetic source and sink of `channels` channels, connected with
/// identity matrices. Every chain port must use that channel count.
fn compile_processor_chain(
    session_id: &str,
    label: &str,
    processing_nodes: &[audiorouter_domain::Node],
    channels: u8,
    generation: RuntimeGeneration,
    plugins: &std::collections::HashMap<
        audiorouter_domain::EntityId,
        std::sync::Arc<dyn RealtimePluginProcessor>,
    >,
    audio_media: &std::collections::HashMap<String, Arc<DecodedAudio>>,
) -> Result<RuntimeGraph, GraphCompileError> {
    use audiorouter_domain::{NodeKind, PortDirection};

    let endpoint = |suffix: &str, kind, direction| audiorouter_domain::Node {
        id: audiorouter_domain::EntityId::new(format!("__{label}_{suffix}")),
        kind,
        type_version: 1,
        name: format!("{label} {suffix}"),
        enabled: true,
        bypass: false,
        parameters: Default::default(),
        ports: vec![audiorouter_domain::Port {
            name: "main".into(),
            direction,
            channels,
        }],
    };
    // A chain that starts with a generator (Test Signal, Audio File) has no
    // input to feed, so it gets no synthetic source.
    let starts_with_generator = processing_nodes.first().is_some_and(|node| {
        !node
            .ports
            .iter()
            .any(|port| port.direction == PortDirection::Input)
    });
    let mut nodes = if starts_with_generator {
        Vec::new()
    } else {
        vec![endpoint(
            "source",
            NodeKind::PhysicalInput,
            PortDirection::Output,
        )]
    };
    nodes.extend(processing_nodes.iter().cloned().map(|mut node| {
        // This synthetic chain carries main only. The connected schedule owns
        // the separate key edge and restores its explicit instruction below.
        node.ports.retain(|port| port.name != "sidechain");
        node
    }));
    nodes.push(endpoint(
        "sink",
        NodeKind::PhysicalOutput,
        PortDirection::Input,
    ));
    let mut edges = Vec::with_capacity(nodes.len().saturating_sub(1));
    for pair in nodes.windows(2) {
        let source_port = pair[0]
            .ports
            .iter()
            .find(|port| port.direction == PortDirection::Output)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        let destination_port = pair[1]
            .ports
            .iter()
            .find(|port| port.direction == PortDirection::Input)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        if source_port.channels != destination_port.channels {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        let width = usize::from(source_port.channels);
        edges.push(audiorouter_domain::Edge {
            id: audiorouter_domain::EntityId::new(format!("__{label}_edge_{}", edges.len())),
            source_node: pair[0].id.clone(),
            source_port: source_port.name.clone(),
            destination_node: pair[1].id.clone(),
            destination_port: destination_port.name.clone(),
            matrix: (0..width * width)
                .map(|index| if index % (width + 1) == 0 { 1.0 } else { 0.0 })
                .collect(),
            enabled: true,
        });
    }
    let mut graph = compile_session_at_sample_rate_with_plugins_and_audio(
        &audiorouter_domain::Session {
            // Named after the real session so shared per-node state (Time
            // Shift) is found; a plain label when that would be too long.
            id: audiorouter_domain::EntityId::new({
                let owned = format!("{session_id}::{label}");
                if owned.len() <= audiorouter_domain::MAX_ENTITY_ID_BYTES {
                    owned
                } else {
                    format!("__{label}_session")
                }
            }),
            name: label.into(),
            schema_version: 1,
            revision: 0,
            nodes,
            edges,
        },
        generation,
        INTERNAL_SAMPLE_RATE_HZ,
        plugins,
        audio_media,
    )?;
    for (stage, id) in graph.stages.iter_mut().zip(&graph.stage_node_ids) {
        if processing_nodes
            .iter()
            .any(|node| &node.id == id && node.plugin_sidechain_port().is_some())
        {
            if let ProcessingStage::Plugin { processor } = stage {
                *stage = ProcessingStage::SidechainPlugin {
                    processor: Arc::clone(processor),
                };
            }
        }
    }
    Ok(graph)
}

/// Builds the Soundboard for a node from its slot parameters. A slot whose
/// sound is not in `audio_media` (or was decoded for another rate) stays
/// empty instead of failing the route; status reports which slots loaded.
fn prepare_soundboard(
    node: &audiorouter_domain::Node,
    sample_rate_hz: u32,
    audio_media: &HashMap<String, Arc<DecodedAudio>>,
) -> SoundboardSource {
    let usable = |id: &str| {
        audio_media
            .get(id)
            .filter(|audio| audio.sample_rate_hz == sample_rate_hz)
            .cloned()
    };
    let slots = std::array::from_fn(|index| {
        let slot = index + 1;
        let text = |field: &str| {
            node.parameters
                .get(&format!("slot{slot}{field}"))
                .and_then(|value| value.as_str())
        };
        let mut sounds = Vec::new();
        match node.parameters.get(&format!("slot{slot}Set")) {
            Some(serde_json::Value::Array(items)) => {
                sounds.extend(
                    items
                        .iter()
                        .filter_map(|item| item.as_str().and_then(usable)),
                );
            }
            // A library category: the control plane stored its sounds under
            // category keys; order them by library id (stable, SND-14).
            Some(serde_json::Value::String(category)) => {
                let prefix = soundboard::soundboard_category_media_prefix(category);
                let mut keys = audio_media
                    .keys()
                    .filter(|key| key.starts_with(&prefix))
                    .collect::<Vec<_>>();
                keys.sort();
                sounds.extend(keys.into_iter().filter_map(|key| usable(key)));
            }
            _ => {}
        }
        // An unknown or empty category, or an empty list, falls back to the
        // slot's own sound.
        if sounds.is_empty() {
            sounds.extend(text("MediaId").and_then(usable));
        }
        if sounds.is_empty() {
            return None;
        }
        Some(SoundboardSlot {
            sounds,
            gain_db: node
                .parameters
                .get(&format!("slot{slot}GainDb"))
                .and_then(|value| value.as_f64())
                .unwrap_or(0.0) as f32,
            mode: text("Mode")
                .and_then(SlotMode::parse)
                .unwrap_or(SlotMode::Once),
        })
    });
    SoundboardSource::new(slots, sample_rate_hz)
}

/// Whether a source renders its own audio in the engine. Such a source runs
/// as stage 0 of its input chain, its native input only paces it with silent
/// packets, and its level is that stage's meter. Exhaustive on purpose (no
/// `_` arm): every compiler and meter that treats generators alike uses it,
/// so a new kind must decide here. The control plane's native source bindings
/// use it too, so they cannot drift from the engine.
pub fn renders_own_audio(kind: audiorouter_domain::NodeKind) -> bool {
    use audiorouter_domain::NodeKind;
    match kind {
        // An Instrument renders its own audio: its worker replaces the silent
        // block the native input paces it with (see `hosts_plugin_worker`).
        NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument => true,
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::PhysicalOutput
        | NodeKind::VirtualRenderSource
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
        | NodeKind::NetworkReceive
        | NodeKind::Mixer
        | NodeKind::Gain
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::GraphicEq
        | NodeKind::Pitch
        | NodeKind::Recorder
        | NodeKind::Plugin
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::TimeShift
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger => false,
    }
}

/// Whether a node's audio comes from an isolated plugin worker that the
/// control plane binds before the graph is compiled (a VST effect or a VST
/// instrument). Such a node without a bound worker must never compile as a
/// transparent stage: activation fails closed. Exhaustive on purpose (no `_`
/// arm), so a new kind has to decide here instead of slipping past a
/// hand-written `== NodeKind::Plugin` check.
pub fn hosts_plugin_worker(kind: audiorouter_domain::NodeKind) -> bool {
    use audiorouter_domain::NodeKind;
    match kind {
        NodeKind::Plugin | NodeKind::Instrument => true,
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::PhysicalOutput
        | NodeKind::VirtualRenderSource
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
        | NodeKind::NetworkReceive
        | NodeKind::TestSignal
        | NodeKind::Mixer
        | NodeKind::Gain
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::GraphicEq
        | NodeKind::Pitch
        | NodeKind::Recorder
        | NodeKind::AudioFile
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::TimeShift
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger
        | NodeKind::Soundboard => false,
    }
}

/// Whether a node of this kind produces audio with no audio input: a native
/// capture, a stream from the network, or a generator. These are the "inputs"
/// a user turns off or bypasses to silence them. Exhaustive on purpose (no `_`
/// arm), so a new kind has to decide here and cannot slip past
/// [`silence_inactive_sources`]. The control plane classifies live edits with
/// it too, so the two cannot drift.
pub fn is_audio_source(kind: audiorouter_domain::NodeKind) -> bool {
    use audiorouter_domain::NodeKind;
    match kind {
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::NetworkReceive
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument => true,
        NodeKind::PhysicalOutput
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
        | NodeKind::Mixer
        | NodeKind::Gain
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::GraphicEq
        | NodeKind::Pitch
        | NodeKind::Recorder
        | NodeKind::Plugin
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::TimeShift
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger => false,
    }
}

/// A source whose block enters from a device or the network, so a graph
/// compiled for it has no stage of its own for it. Exhaustive on purpose: a
/// new kind must be classified here.
pub fn is_capture_source(kind: audiorouter_domain::NodeKind) -> bool {
    use audiorouter_domain::NodeKind;
    match kind {
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::NetworkReceive => true,
        NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument
        | NodeKind::PhysicalOutput
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
        | NodeKind::Mixer
        | NodeKind::Gain
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::GraphicEq
        | NodeKind::Pitch
        | NodeKind::Recorder
        | NodeKind::Plugin
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::TimeShift
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger => false,
    }
}

/// An input that is turned off or bypassed is silent in every route layout
/// (GRAPH-05, GRAPH-06, GRAPH-14), whichever compiler builds the route. It
/// keeps its place in the compiled graph, so a live replacement still matches
/// the playing inputs by identity and turning it back on needs no restart; its
/// connections carry nothing. Every consumer of a source (a Mixer or Input
/// Switch input, a chain's entry, an output, a key input) applies the matrix
/// of the connection it hangs on, so zeroing the matrices silences all of
/// them at once. Run it after any step that rebuilds matrices.
fn silence_inactive_sources(
    session: &audiorouter_domain::Session,
) -> std::borrow::Cow<'_, audiorouter_domain::Session> {
    // Also a root that is no audio source: an unfed Mixer, switch, Recorder or
    // tool. The pruning leaves one only when nothing in the session can sound
    // (it is then compiled as written), and what it hands on is silence (F21).
    let inactive = |id: &audiorouter_domain::EntityId| {
        session.nodes.iter().any(|node| {
            &node.id == id
                && if is_audio_source(node.kind) {
                    !node.enabled || node.bypass
                } else {
                    !session
                        .edges
                        .iter()
                        .any(|edge| edge.enabled && &edge.destination_node == id)
                }
        })
    };
    if !session.edges.iter().any(|edge| inactive(&edge.source_node)) {
        return std::borrow::Cow::Borrowed(session);
    }
    let mut owned = session.clone();
    for edge in owned
        .edges
        .iter_mut()
        .filter(|edge| inactive(&edge.source_node))
    {
        edge.matrix.fill(0.0);
    }
    std::borrow::Cow::Owned(owned)
}

/// A Duck follows the level its key node publishes under the node's ID, and
/// that level is shared by every graph of the session. A key that the pruned
/// graph no longer has publishes nothing, so a Duck reading it would follow the
/// last level an earlier graph left there (up to 100 ms of ducking before the
/// stale-trigger rule releases it). Such a Duck has no key.
fn drop_keys_of_pruned_nodes(
    session: &audiorouter_domain::Session,
) -> std::borrow::Cow<'_, audiorouter_domain::Session> {
    fn key_of(node: &audiorouter_domain::Node) -> Option<&str> {
        if node.kind != audiorouter_domain::NodeKind::Duck {
            return None;
        }
        node.parameters
            .get("keyNodeId")
            .and_then(serde_json::Value::as_str)
            .filter(|key| !key.is_empty())
    }
    let missing = |node: &audiorouter_domain::Node| {
        key_of(node).is_some_and(|key| !session.nodes.iter().any(|other| other.id.as_str() == key))
    };
    if !session.nodes.iter().any(missing) {
        return std::borrow::Cow::Borrowed(session);
    }
    let mut owned = session.clone();
    let keyless: Vec<_> = session
        .nodes
        .iter()
        .filter(|node| missing(node))
        .map(|node| node.id.clone())
        .collect();
    for node in owned
        .nodes
        .iter_mut()
        .filter(|node| keyless.contains(&node.id))
    {
        node.parameters
            .insert("keyNodeId".into(), serde_json::Value::String(String::new()));
    }
    std::borrow::Cow::Owned(owned)
}

/// The single-chain compiler silences a disabled source with a mute stage
/// (`disabled_node_mutes`) but used to refuse a bypassed one, so a live
/// bypass of the microphone of a plain route was never applied and the old
/// graph went on playing it. A bypassed source compiles as a disabled one
/// (GRAPH-06).
fn bypassed_sources_as_off(
    session: &audiorouter_domain::Session,
) -> std::borrow::Cow<'_, audiorouter_domain::Session> {
    let bypassed = |node: &audiorouter_domain::Node| is_audio_source(node.kind) && node.bypass;
    if !session.nodes.iter().any(bypassed) {
        return std::borrow::Cow::Borrowed(session);
    }
    let mut owned = session.clone();
    for node in owned.nodes.iter_mut().filter(|node| bypassed(node)) {
        node.enabled = false;
        node.bypass = false;
    }
    std::borrow::Cow::Owned(owned)
}

/// Disabled endpoints/generators and Mixers silence their route. A disabled
/// Recorder keeps its dry monitoring path without recording; disabled switches
/// use the dry path already selected by the route compiler.
fn disabled_node_mutes(kind: audiorouter_domain::NodeKind) -> bool {
    use audiorouter_domain::NodeKind;
    match kind {
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::PhysicalOutput
        | NodeKind::VirtualRenderSource
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
        | NodeKind::NetworkReceive
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument
        | NodeKind::Mixer => true,
        NodeKind::Gain
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::FunVoiceChanger
        | NodeKind::TimeShift
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::GraphicEq
        | NodeKind::Pitch
        | NodeKind::Plugin
        | NodeKind::Duck
        | NodeKind::Recorder
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch => false,
    }
}

/// Processor kinds that may sit in a linear chain before or after a Mixer.
/// Exhaustive so every new kind must declare its routing behavior here.
fn is_chain_processor(kind: audiorouter_domain::NodeKind) -> bool {
    use audiorouter_domain::NodeKind;
    match kind {
        NodeKind::Gain
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::FunVoiceChanger
        | NodeKind::TimeShift
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::GraphicEq
        | NodeKind::Pitch
        | NodeKind::Plugin
        | NodeKind::Duck => true,
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::PhysicalOutput
        | NodeKind::VirtualRenderSource
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
        | NodeKind::NetworkReceive
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument
        | NodeKind::Mixer
        | NodeKind::Recorder
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch => false,
    }
}

/// Compile the supported fan-out topology: one enabled source and multiple
/// physical-output destinations, with no unrelated enabled edges.
pub fn compile_fanout_session(
    session: &audiorouter_domain::Session,
    generation: RuntimeGeneration,
) -> Result<CompiledFanoutGraph, GraphCompileError> {
    use audiorouter_domain::{NodeKind, PortDirection};

    validate_for_engine(session)?;
    let session = fold_input_channel_modes(session);
    let session = session.as_ref();
    let enabled_edges = session
        .edges
        .iter()
        .filter(|edge| edge.enabled)
        .collect::<Vec<_>>();
    if !(2..=MAX_FANOUT_BRANCHES).contains(&enabled_edges.len()) {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let source_id = enabled_edges[0].source_node.clone();
    if enabled_edges
        .iter()
        .any(|edge| edge.source_node != source_id)
    {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    let source = session
        .nodes
        .iter()
        .find(|node| node.id == source_id)
        .filter(|node| node.enabled && !node.bypass)
        .ok_or(GraphCompileError::UnsupportedTopology)?;
    let mut matrices = Vec::with_capacity(enabled_edges.len());
    let mut destinations = std::collections::HashSet::with_capacity(enabled_edges.len());
    for edge in enabled_edges {
        let source_port = source
            .ports
            .iter()
            .find(|port| port.name == edge.source_port)
            .filter(|port| port.direction == PortDirection::Output)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        let destination = session
            .nodes
            .iter()
            .find(|node| node.id == edge.destination_node)
            .filter(|node| {
                matches!(
                    node.kind,
                    NodeKind::PhysicalOutput | NodeKind::VirtualCaptureSink
                ) && node.enabled
                    && !node.bypass
            })
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        if !destinations.insert(destination.id.clone()) {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        let destination_port = destination
            .ports
            .iter()
            .find(|port| port.name == edge.destination_port)
            .filter(|port| port.direction == PortDirection::Input)
            .ok_or(GraphCompileError::UnsupportedTopology)?;
        if edge.matrix.len()
            != usize::from(destination_port.channels) * usize::from(source_port.channels)
        {
            return Err(GraphCompileError::UnsupportedTopology);
        }
        matrices.push(edge.matrix.clone());
    }
    let mut participants = destinations;
    participants.insert(source_id);
    if session
        .nodes
        .iter()
        .any(|node| node.enabled && !participants.contains(&node.id))
    {
        return Err(GraphCompileError::UnsupportedTopology);
    }
    Ok(CompiledFanoutGraph {
        generation,
        matrices,
    })
}

/// An immutable, prepared processing schedule. The stage vector is created
/// before realtime execution; `process` only mutates the caller's block.
pub struct RuntimeGraph {
    stages: Vec<ProcessingStage>,
    stage_node_ids: Vec<audiorouter_domain::EntityId>,
    generation: RuntimeGeneration,
    sample_rate_hz: u32,
    meters: Vec<BlockMeter>,
    stage_meters: Vec<BlockMeter>,
    has_virtual_capture_sink: bool,
    /// Processing-time counters, one per stage, written by the callback with
    /// relaxed atomics and read only by diagnostics.
    stage_timings: Box<[StageTimingCounters]>,
    /// A generator's own stage and the flag that silences it (see
    /// [`RealtimeMixerFanout::set_input_muted`]). The stage still runs, so its
    /// transport keeps advancing; what it rendered is cleared before its meter
    /// and everything after it see it.
    source_mute: Option<(usize, Arc<AtomicBool>)>,
    /// The capture node a single-chain graph is fed from (the block enters
    /// from the device, so it owns no stage), and its mute flag. A muted
    /// capture clears the entering block ([`RuntimeProcessor::process`]).
    capture_node: Option<audiorouter_domain::EntityId>,
    capture_mute: Option<Arc<AtomicBool>>,
    /// The generator node (Test Signal, Audio File, Soundboard, Instrument)
    /// a single-chain graph renders; its flag is `source_mute`.
    generator_node: Option<audiorouter_domain::EntityId>,
}

/// Per-stage processing-time counters (callback writes, diagnostics reads).
#[derive(Debug, Default)]
struct StageTimingCounters {
    quanta: AtomicU64,
    ns_total: AtomicU64,
    ns_max: AtomicU64,
}

impl StageTimingCounters {
    fn record(&self, elapsed: std::time::Duration) {
        let ns = u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX);
        self.quanta.fetch_add(1, Ordering::Relaxed);
        self.ns_total.fetch_add(ns, Ordering::Relaxed);
        self.ns_max.fetch_max(ns, Ordering::Relaxed);
    }
}

/// Measured timing of one authored node inside a prepared graph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StageTiming {
    /// Quanta this node has processed since the graph was prepared.
    pub processed_quanta: u64,
    /// Total time spent processing those quanta.
    pub processing_ns_total: u64,
    /// Longest single quantum.
    pub processing_ns_max: u64,
    /// Delay a plugin adds right now (its worker pipeline and reported
    /// latency), in samples; `None` for a built-in tool.
    pub plugin_latency_samples: Option<u32>,
}

/// Publication point for prepared immutable graphs. Preparation and stores
/// happen on the control thread; readers obtain an owned immutable snapshot,
/// and the previous graph is reclaimed only after its last reader releases it.
pub struct RuntimePublication {
    current: arc_swap::ArcSwapOption<RuntimeGraph>,
}

impl Default for RuntimePublication {
    fn default() -> Self {
        Self {
            current: arc_swap::ArcSwapOption::empty(),
        }
    }
}

impl RuntimePublication {
    pub fn new(initial: Option<RuntimeGraph>) -> Self {
        Self {
            current: arc_swap::ArcSwapOption::from(initial.map(std::sync::Arc::new)),
        }
    }

    /// Publish a fully prepared graph. Existing readers continue using their
    /// old generation while new readers observe the replacement.
    pub fn publish(&self, mut graph: RuntimeGraph) {
        // A replacement while playing keeps each Fun Voice Changer's audio.
        if let Some(previous) = self.current.load_full() {
            graph.carry_voice_changers(&|node_id| previous.voice_changer_for_node(node_id));
        }
        self.current.store(Some(std::sync::Arc::new(graph)));
    }

    /// Remove the active graph. Existing snapshots remain valid until their
    /// last reader releases them; future readers observe no active runtime.
    pub fn clear(&self) {
        self.current.store(None);
    }

    /// Load the current graph without taking a mutex. `None` means the runtime
    /// has not been activated yet.
    pub fn load(&self) -> Option<std::sync::Arc<RuntimeGraph>> {
        self.current.load_full()
    }

    /// Borrow the current graph through ArcSwap's hazard-style guard. The
    /// realtime processor uses this form so releasing its observation cannot
    /// drop the last retired graph on the callback thread. Callers that need
    /// an owned snapshot for control/diagnostics should use [`Self::load`].
    fn load_guard(&self) -> arc_swap::Guard<Option<std::sync::Arc<RuntimeGraph>>> {
        self.current.load()
    }
}

/// Integrated block-processing boundary used by a future Windows scheduler.
/// It provides safe silence before activation, publishes only prepared graphs,
/// applies the process-local privacy gate, and exposes callback counters.
#[derive(Default)]
pub struct RuntimeProcessor {
    publication: RuntimePublication,
    privacy_mute: PrivacyMute,
    metrics: CallbackMetrics,
    meter: BlockMeter,
    /// Per-source mute flags by authored node ID, owned by the control thread
    /// (the callback only reads the flags a graph already holds). Every
    /// published graph is bound to them, so a mute outlives a graph
    /// replacement and needs no republish of its own.
    source_mutes:
        std::sync::Mutex<std::collections::HashMap<audiorouter_domain::EntityId, Arc<AtomicBool>>>,
}

impl RuntimeProcessor {
    pub fn publish(&self, mut graph: RuntimeGraph) {
        graph.reset_meters();
        {
            let mut flags = self
                .source_mutes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            graph.bind_source_mutes(&mut flags);
        }
        self.publication.publish(graph);
    }

    /// Say which sources of this one-source graph (a capture, or a generator
    /// such as a Test Signal) are silent, by authored node ID. Every other
    /// source is audible. Applies to the published graph at once and to every
    /// graph published later: a muted capture clears the block that enters
    /// the graph, and a muted generator renders exact silence at its own stage
    /// while its transport keeps running. Control thread only.
    pub fn set_muted_sources(&self, muted: &[audiorouter_domain::EntityId]) {
        let mut flags = self
            .source_mutes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (node_id, flag) in flags.iter() {
            flag.store(muted.contains(node_id), Ordering::Release);
        }
        for node_id in muted {
            flags
                .entry(node_id.clone())
                .or_default()
                .store(true, Ordering::Release);
        }
    }

    /// The sources the published graph carries (its capture and its
    /// generator, by authored node ID): what [`Self::set_muted_sources`] can
    /// act on right now. Empty before a graph is published.
    pub fn source_nodes(&self) -> Vec<audiorouter_domain::EntityId> {
        self.publication
            .load()
            .map(|graph| {
                graph
                    .capture_node
                    .iter()
                    .chain(graph.generator_node.iter())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The sources currently muted through [`Self::set_muted_sources`].
    pub fn muted_sources(&self) -> Vec<audiorouter_domain::EntityId> {
        let flags = self
            .source_mutes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut muted: Vec<_> = flags
            .iter()
            .filter(|(_, flag)| flag.load(Ordering::Acquire))
            .map(|(node_id, _)| node_id.clone())
            .collect();
        muted.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        muted
    }

    /// Compile and atomically activate a supported session candidate.
    ///
    /// Preparation happens before publication, so an invalid or unsupported
    /// candidate cannot replace the currently active generation. The caller
    /// owns the generation identity; native device activation remains outside
    /// this portable boundary.
    pub fn activate_session(
        &self,
        session: &audiorouter_domain::Session,
        generation: RuntimeGeneration,
    ) -> Result<(), GraphCompileError> {
        let graph = compile_session(session, generation)?;
        self.publish(graph);
        Ok(())
    }

    /// Compile and atomically activate a session for an explicitly negotiated
    /// endpoint rate. Preparation remains off the callback thread; the
    /// published graph owns state initialized for this exact rate.
    pub fn activate_session_at_sample_rate(
        &self,
        session: &audiorouter_domain::Session,
        generation: RuntimeGeneration,
        sample_rate_hz: u32,
    ) -> Result<(), GraphCompileError> {
        let graph = compile_session_at_sample_rate(session, generation, sample_rate_hz)?;
        self.publish(graph);
        Ok(())
    }

    pub fn deactivate(&self) {
        self.publication.clear();
    }

    pub fn set_privacy_muted(&self, muted: bool) {
        self.privacy_mute.set_muted(muted);
    }

    pub fn metrics(&self) -> &CallbackMetrics {
        &self.metrics
    }

    pub fn meter(&self) -> &BlockMeter {
        &self.meter
    }

    /// Read a prepared graph meter from the currently published snapshot.
    /// `None` means there is no active graph or the requested meter index was
    /// not prepared in that graph.
    pub fn meter_snapshot(&self, index: usize) -> Option<BlockMeterSnapshot> {
        self.publication
            .load()
            .and_then(|graph| graph.meter_snapshot(index))
    }

    /// Read non-blocking processor state from the currently published graph.
    /// The index is the prepared processing-stage index. `None` means the
    /// stage is not a dynamics processor or is busy on the realtime callback.
    pub fn processor_telemetry(&self, index: usize) -> Option<ProcessorTelemetry> {
        self.publication
            .load()
            .and_then(|graph| graph.processor_telemetry(index))
    }

    /// Read processor telemetry by authored node identity from the published
    /// graph. This is a best-effort diagnostics read and never waits for the
    /// realtime callback.
    pub fn processor_telemetry_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<ProcessorTelemetry> {
        self.publication
            .load()
            .and_then(|graph| graph.processor_telemetry_for_node(node_id))
    }

    /// Reset the currently published Meter without replacing the graph.
    pub fn reset_meter_for_node(&self, node_id: &audiorouter_domain::EntityId) -> bool {
        self.publication
            .load()
            .is_some_and(|graph| graph.reset_meter_for_node(node_id))
    }

    /// Read a prepared meter node by authored identity from the published
    /// graph. `None` means the graph has no matching meter or is unavailable.
    pub fn meter_snapshot_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<BlockMeterSnapshot> {
        self.publication
            .load()
            .and_then(|graph| graph.meter_snapshot_for_node(node_id))
    }

    /// Read plugin worker health by authored node identity from the published
    /// graph. This is a best-effort diagnostics read and never waits for the
    /// realtime callback or the isolated worker.
    pub fn plugin_health_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<PluginWorkerHealth> {
        self.publication
            .load()
            .and_then(|graph| graph.plugin_health_for_node(node_id))
    }

    /// Fun Voice Changer processor of a node in the published graph.
    pub fn voice_changer_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<VoiceChangerState>> {
        self.publication
            .load()
            .and_then(|graph| graph.voice_changer_for_node(node_id))
    }

    /// Learned noise profile of a learning Denoise node in the published graph.
    pub fn noise_profile_for_node(&self, node_id: &audiorouter_domain::EntityId) -> Option<String> {
        self.publication
            .load()
            .and_then(|graph| graph.noise_profile_for_node(node_id))
    }

    /// Live band levels of a FIR Filter Hz node in the published graph.
    pub fn spectrum_levels_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<SpectrumLevels> {
        self.publication
            .load()
            .and_then(|graph| graph.spectrum_levels_for_node(node_id))
    }

    /// Return the negotiated rate of the currently published graph. This is
    /// a control/diagnostics read of immutable graph metadata; `None` means
    /// the processor has not been activated.
    pub fn active_sample_rate_hz(&self) -> Option<u32> {
        self.publication.load().map(|graph| graph.sample_rate_hz())
    }

    /// Reset stateful stages in the active graph at a stopped-stream
    /// recovery boundary. An absent graph is already safe; a busy stage is
    /// reported so the caller can keep the route silent.
    pub fn reset_processing_state(&self) -> bool {
        match self.publication.load() {
            Some(graph) => graph.reset_processing_state(),
            None => true,
        }
    }

    /// Process one block and return the active generation. Before a graph is
    /// published, the block is cleared and `None` is returned.
    pub fn process(&self, block: &mut AudioBlock) -> Option<RuntimeGeneration> {
        let started = std::time::Instant::now();
        let graph_guard = self.publication.load_guard();
        let Some(graph) = graph_guard.as_deref() else {
            block.clear();
            self.metrics.record_processing_time(started.elapsed());
            return None;
        };
        self.privacy_mute.apply(block);
        if graph
            .capture_mute
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            block.clear();
        }
        graph.process_instrumented(block, &self.metrics);
        self.meter.observe(block);
        self.metrics.record_processing_time(started.elapsed());
        Some(graph.generation())
    }

    /// Process one block and notify a caller-owned realtime tap after the
    /// active graph has completed. The tap is invoked only for an active
    /// generation; pre-activation silence is not presented as recorded audio.
    /// The tap contract is intentionally limited to a borrowed block so this
    /// method performs no allocation, locking, I/O, or encoder work here.
    pub fn process_with_tap(
        &self,
        block: &mut AudioBlock,
        start_frame: u64,
        tap: &dyn AudioTap,
    ) -> Option<RuntimeGeneration> {
        self.process_with_taps(block, start_frame, std::slice::from_ref(&tap))
    }

    /// Process one block and notify up to [`MAX_AUDIO_TAPS`] independent
    /// realtime observers after the active graph completes. The slice is
    /// borrowed by the caller and must contain no more than the declared
    /// bound. Iteration is allocation-free and each observer owns its own
    /// bounded, nonblocking handoff (for example a recorder queue).
    pub fn process_with_taps(
        &self,
        block: &mut AudioBlock,
        start_frame: u64,
        taps: &[&dyn AudioTap],
    ) -> Option<RuntimeGeneration> {
        let generation = self.process(block);
        if generation.is_some() {
            block.generation = generation.map_or(0, RuntimeGeneration::value);
            for tap in taps.iter().take(MAX_AUDIO_TAPS) {
                tap.on_processed_block(start_frame, block);
            }
        }
        generation
    }

    /// Process one block and notify a prebuilt bounded tap set. The set must
    /// be prepared before entering the callback boundary.
    pub fn process_with_tap_set(
        &self,
        block: &mut AudioBlock,
        start_frame: u64,
        taps: &AudioTapSet,
    ) -> Option<RuntimeGeneration> {
        let generation = self.process(block);
        if generation.is_some() {
            block.generation = generation.map_or(0, RuntimeGeneration::value);
            taps.notify(start_frame, block);
        }
        generation
    }

    /// Consume one queued block into caller-owned output storage. This helper
    /// is for the control/worker path: dropping the popped block may reclaim
    /// its backing allocation, so a realtime callback must use a reusable
    /// block pool/ring instead. An empty queue produces safe silence and leaves
    /// the queue's underrun counter as the authoritative indication of missing
    /// input.
    pub fn process_queued(
        &self,
        queue: &AudioBlockQueue,
        output: &mut AudioBlock,
    ) -> Result<Option<RuntimeGeneration>, BlockError> {
        let Some(input) = queue.try_pop() else {
            output.clear();
            return Ok(None);
        };
        if let Err(error) = output.copy_from(&input) {
            output.clear();
            return Err(error);
        }
        Ok(self.process(output))
    }

    /// Process one block from an input ring into a destination-owned block and
    /// submit it to an output ring. This is the reusable-buffer worker path:
    /// the input is recycled and the output is acquired from its own pool, so
    /// rings never transfer allocation ownership between one another. If the
    /// output pool is empty, the input is recycled and an xrun is recorded.
    pub fn process_ring_once(
        &self,
        input: &AudioBlockRing,
        output: &AudioBlockRing,
    ) -> Result<Option<RuntimeGeneration>, BlockError> {
        self.process_ring_once_with_deadline(input, output, None)
    }

    fn process_ring_once_with_deadline(
        &self,
        input: &AudioBlockRing,
        output: &AudioBlockRing,
        deadline: Option<std::time::Instant>,
    ) -> Result<Option<RuntimeGeneration>, BlockError> {
        self.process_ring_once_with_deadline_and_tap(input, output, deadline, None)
    }

    fn process_ring_once_with_deadline_and_tap(
        &self,
        input: &AudioBlockRing,
        output: &AudioBlockRing,
        deadline: Option<std::time::Instant>,
        tap: Option<(u64, &dyn AudioTap)>,
    ) -> Result<Option<RuntimeGeneration>, BlockError> {
        let Some(block) = input.try_receive() else {
            return Ok(None);
        };
        let Some(mut destination) = output.try_acquire() else {
            input
                .try_recycle(block)
                .map_err(|_| BlockError::ShapeMismatch)?;
            self.metrics.record_xrun();
            return Ok(None);
        };
        if destination.copy_from(&block).is_err() {
            input
                .try_recycle(block)
                .map_err(|_| BlockError::ShapeMismatch)?;
            output
                .try_recycle(destination)
                .map_err(|_| BlockError::ShapeMismatch)?;
            return Err(BlockError::ShapeMismatch);
        }
        input
            .try_recycle(block)
            .map_err(|_| BlockError::ShapeMismatch)?;
        let generation = match tap {
            Some((start_frame, tap)) => self.process_with_tap(&mut destination, start_frame, tap),
            None => self.process(&mut destination),
        };
        if let Some(deadline) = deadline {
            self.metrics.record_deadline(deadline);
        }
        destination.generation = generation.map_or(0, RuntimeGeneration::value);
        if let Err(destination) = output.try_submit(destination) {
            output
                .try_recycle(destination)
                .map_err(|_| BlockError::ShapeMismatch)?;
            self.metrics.record_xrun();
            return Ok(None);
        }
        Ok(generation)
    }
}

/// Portable ownership boundary for a future native audio callback.
///
/// The scheduler owns fixed-shape input/output rings and performs one bounded
/// nonblocking processing step at a time. Native capture/render adapters can
/// bridge their endpoint buffers to these rings later; this type deliberately
/// does not open devices, wait on events, or change endpoint configuration.
pub struct RealtimeScheduler {
    processor: RuntimeProcessor,
    input: AudioBlockRing,
    output: AudioBlockRing,
}

/// A point-in-time, allocation-free scheduler health snapshot. The counters
/// are monotonic for the scheduler lifetime; callers may diff snapshots when
/// publishing diagnostics outside the realtime boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SchedulerTelemetry {
    pub input_overruns: u64,
    pub input_underruns: u64,
    pub output_overruns: u64,
    pub output_underruns: u64,
    pub processed_quanta: u64,
    pub repaired_samples: u64,
    pub xruns: u64,
    pub processing_time_ns_total: u64,
    pub processing_time_ns_max: u64,
    pub processing_time_histogram: [u64; PROCESSING_TIME_BUCKET_COUNT],
    pub deadline_misses: u64,
    pub deadline_lateness_ns_total: u64,
    pub deadline_lateness_ns_max: u64,
    pub deadline_lateness_histogram: [u64; DEADLINE_LATENESS_BUCKET_COUNT],
    pub active_generation: Option<RuntimeGeneration>,
}

impl RealtimeScheduler {
    pub fn new(capacity: usize, channels: usize, frames: usize) -> Result<Self, QueueError> {
        Ok(Self {
            processor: RuntimeProcessor::default(),
            input: AudioBlockRing::new(capacity, channels, frames)?,
            output: AudioBlockRing::new(capacity, channels, frames)?,
        })
    }

    pub fn processor(&self) -> &RuntimeProcessor {
        &self.processor
    }

    /// Return the negotiated rate of the currently published graph without
    /// exposing scheduler internals to a native endpoint adapter.
    pub fn active_sample_rate_hz(&self) -> Option<u32> {
        self.processor.active_sample_rate_hz()
    }

    /// Publish a prepared graph from the control boundary and recycle queued
    /// input/output from the prior generation. Dropping pending input avoids
    /// applying a replacement graph to audio captured for the old graph; the
    /// bounded rings remain available for the next generation.
    pub fn publish(&self, graph: RuntimeGraph) -> usize {
        self.processor.publish(graph);
        self.input.recycle_all() + self.output.recycle_all()
    }

    /// Prepare and publish a graph through the scheduler's own lifecycle
    /// boundary. Invalid candidates are rejected before replacing the active
    /// generation, preserving the previous graph.
    pub fn activate_session(
        &self,
        session: &audiorouter_domain::Session,
        generation: RuntimeGeneration,
    ) -> Result<(), GraphCompileError> {
        self.processor.activate_session(session, generation)?;
        self.input.recycle_all();
        self.output.recycle_all();
        Ok(())
    }

    /// Prepare and publish a graph for the endpoint's negotiated rate. The
    /// rings are recycled only after preparation succeeds, so an invalid rate
    /// or graph leaves the currently active generation untouched.
    pub fn activate_session_at_sample_rate(
        &self,
        session: &audiorouter_domain::Session,
        generation: RuntimeGeneration,
        sample_rate_hz: u32,
    ) -> Result<(), GraphCompileError> {
        self.processor
            .activate_session_at_sample_rate(session, generation, sample_rate_hz)?;
        self.input.recycle_all();
        self.output.recycle_all();
        Ok(())
    }

    /// Remove the active graph and leave subsequent scheduler steps silent.
    pub fn deactivate(&self) {
        self.processor.deactivate();
        self.input.recycle_all();
        self.output.recycle_all();
    }

    /// Recycle queued audio without changing the published graph. This is a
    /// control/recovery operation for an endpoint stop, invalidation, or
    /// owner handoff; callers must keep it off the realtime callback.
    pub fn reset_io(&self) -> usize {
        self.input.recycle_all() + self.output.recycle_all()
    }

    /// Reset active DSP history without changing the published graph. This
    /// is a control/recovery operation and must not run from the callback.
    pub fn reset_processing_state(&self) -> bool {
        self.processor.reset_processing_state()
    }

    pub fn input(&self) -> &AudioBlockRing {
        &self.input
    }

    pub fn output(&self) -> &AudioBlockRing {
        &self.output
    }

    /// Read scheduler and processor health without taking a lock or touching
    /// an endpoint. This method is intended for a control/diagnostics thread;
    /// realtime processing only updates the underlying atomics.
    pub fn telemetry(&self) -> SchedulerTelemetry {
        SchedulerTelemetry {
            input_overruns: self.input.overruns(),
            input_underruns: self.input.underruns(),
            output_overruns: self.output.overruns(),
            output_underruns: self.output.underruns(),
            processed_quanta: self.processor.metrics().processed_quanta(),
            repaired_samples: self.processor.metrics().repaired_samples(),
            xruns: self.processor.metrics().xruns(),
            processing_time_ns_total: self.processor.metrics().processing_time_ns_total(),
            processing_time_ns_max: self.processor.metrics().processing_time_ns_max(),
            processing_time_histogram: self.processor.metrics().processing_time_histogram(),
            deadline_misses: self.processor.metrics().deadline_misses(),
            deadline_lateness_ns_total: self.processor.metrics().deadline_lateness_ns_total(),
            deadline_lateness_ns_max: self.processor.metrics().deadline_lateness_ns_max(),
            deadline_lateness_histogram: self.processor.metrics().deadline_lateness_histogram(),
            active_generation: self
                .processor
                .publication
                .load()
                .map(|graph| graph.generation()),
        }
    }

    /// Acquire an input block from the scheduler's bounded pool.
    pub fn acquire_input(&self) -> Option<AudioBlock> {
        self.input.try_acquire()
    }

    /// Submit a block previously acquired with [`Self::acquire_input`].
    pub fn submit_input(&self, block: AudioBlock) -> Result<(), AudioBlock> {
        self.input.try_submit(block)
    }

    pub fn receive_output(&self) -> Option<AudioBlock> {
        self.output.try_receive()
    }

    /// Receive only output produced by the requested prepared graph
    /// generation. Older output is recycled at the scheduler boundary.
    pub fn receive_output_for_generation(
        &self,
        generation: RuntimeGeneration,
    ) -> Option<AudioBlock> {
        self.output.try_receive_generation(generation.value())
    }

    /// Execute one nonblocking ownership-preserving scheduler step.
    pub fn process_once(&self) -> Result<Option<RuntimeGeneration>, BlockError> {
        self.processor.process_ring_once(&self.input, &self.output)
    }

    /// Execute one nonblocking scheduler step and forward the processed
    /// quantum to a caller-owned realtime tap. The supplied frame is the
    /// scheduler's timeline boundary and must advance monotonically per
    /// submitted input quantum.
    pub fn process_once_with_tap(
        &self,
        start_frame: u64,
        tap: &dyn AudioTap,
    ) -> Result<Option<RuntimeGeneration>, BlockError> {
        self.process_once_with_taps(start_frame, std::slice::from_ref(&tap))
    }

    /// Execute one nonblocking scheduler step and forward the processed
    /// quantum to up to [`MAX_AUDIO_TAPS`] independent recorder/observer
    /// sinks. The sinks are invoked sequentially after processing and must
    /// obey the same allocation-free realtime callback contract.
    pub fn process_once_with_taps(
        &self,
        start_frame: u64,
        taps: &[&dyn AudioTap],
    ) -> Result<Option<RuntimeGeneration>, BlockError> {
        let Some(block) = self.input.try_receive() else {
            return Ok(None);
        };
        let Some(mut destination) = self.output.try_acquire() else {
            self.input
                .try_recycle(block)
                .map_err(|_| BlockError::ShapeMismatch)?;
            self.processor.metrics.record_xrun();
            return Ok(None);
        };
        if destination.copy_from(&block).is_err() {
            self.input
                .try_recycle(block)
                .map_err(|_| BlockError::ShapeMismatch)?;
            self.output
                .try_recycle(destination)
                .map_err(|_| BlockError::ShapeMismatch)?;
            return Err(BlockError::ShapeMismatch);
        }
        self.input
            .try_recycle(block)
            .map_err(|_| BlockError::ShapeMismatch)?;
        let generation = self
            .processor
            .process_with_taps(&mut destination, start_frame, taps);
        destination.generation = generation.map_or(0, RuntimeGeneration::value);
        if let Err(destination) = self.output.try_submit(destination) {
            self.output
                .try_recycle(destination)
                .map_err(|_| BlockError::ShapeMismatch)?;
            self.processor.metrics.record_xrun();
            return Ok(None);
        }
        Ok(generation)
    }

    /// Execute one nonblocking scheduler step using a prebuilt bounded tap
    /// set. Membership changes must occur outside the realtime boundary.
    pub fn process_once_with_tap_set(
        &self,
        start_frame: u64,
        taps: &AudioTapSet,
    ) -> Result<Option<RuntimeGeneration>, BlockError> {
        let Some(block) = self.input.try_receive() else {
            return Ok(None);
        };
        let Some(mut destination) = self.output.try_acquire() else {
            self.input
                .try_recycle(block)
                .map_err(|_| BlockError::ShapeMismatch)?;
            self.processor.metrics.record_xrun();
            return Ok(None);
        };
        if destination.copy_from(&block).is_err() {
            self.input
                .try_recycle(block)
                .map_err(|_| BlockError::ShapeMismatch)?;
            self.output
                .try_recycle(destination)
                .map_err(|_| BlockError::ShapeMismatch)?;
            return Err(BlockError::ShapeMismatch);
        }
        self.input
            .try_recycle(block)
            .map_err(|_| BlockError::ShapeMismatch)?;
        let generation = self
            .processor
            .process_with_tap_set(&mut destination, start_frame, taps);
        destination.generation = generation.map_or(0, RuntimeGeneration::value);
        if let Err(destination) = self.output.try_submit(destination) {
            self.output
                .try_recycle(destination)
                .map_err(|_| BlockError::ShapeMismatch)?;
            self.processor.metrics.record_xrun();
            return Ok(None);
        }
        Ok(generation)
    }

    /// Execute one nonblocking scheduler step, forward the processed quantum
    /// to a caller-owned tap, and record its caller-supplied deadline. The tap
    /// remains subject to the realtime contract: no allocation, blocking,
    /// logging, or I/O.
    pub fn process_once_with_tap_and_deadline(
        &self,
        start_frame: u64,
        tap: &dyn AudioTap,
        deadline: std::time::Instant,
    ) -> Result<Option<RuntimeGeneration>, BlockError> {
        self.processor.process_ring_once_with_deadline_and_tap(
            &self.input,
            &self.output,
            Some(deadline),
            Some((start_frame, tap)),
        )
    }

    /// Execute one nonblocking scheduler step and compare its completed
    /// processing boundary with a caller-owned quantum deadline. The deadline
    /// observation uses atomics only and is intended for a future native
    /// callback; this method does not wait, allocate, log, or touch an endpoint.
    pub fn process_once_with_deadline(
        &self,
        deadline: std::time::Instant,
    ) -> Result<Option<RuntimeGeneration>, BlockError> {
        self.processor
            .process_ring_once_with_deadline(&self.input, &self.output, Some(deadline))
    }
}

impl RuntimeGraph {
    /// Keep active source transports during a live rebuild. Source
    /// configuration and sample rate must be identical to the prior graph.
    pub fn retain_unchanged_source_transports(
        &mut self,
        sources: &HashMap<audiorouter_domain::EntityId, SourceTransport>,
    ) {
        for (node_id, stage) in self.stage_node_ids.iter().zip(&mut self.stages) {
            match (stage, sources.get(node_id)) {
                (
                    ProcessingStage::TestSignal { source }
                    | ProcessingStage::MixTestSignal { source, .. },
                    Some(SourceTransport::TestSignal(previous)),
                ) => *source = Arc::clone(previous),
                (
                    ProcessingStage::AudioFile { source },
                    Some(SourceTransport::AudioFile(previous)),
                ) => *source = Arc::clone(previous),
                (
                    ProcessingStage::Soundboard { source },
                    Some(SourceTransport::Soundboard(previous)),
                ) => *source = Arc::clone(previous),
                _ => {}
            }
        }
    }

    pub fn prepare(generation: RuntimeGeneration, stages: Vec<ProcessingStage>) -> Self {
        Self::prepare_at_sample_rate(generation, stages, INTERNAL_SAMPLE_RATE_HZ)
    }

    /// Prepare a graph whose stateful stages were constructed for the
    /// negotiated endpoint rate. Callers must validate the rate before
    /// construction; endpoint-aware compilation does so through the bounded
    /// graph-rate contract.
    pub fn prepare_at_sample_rate(
        generation: RuntimeGeneration,
        stages: Vec<ProcessingStage>,
        sample_rate_hz: u32,
    ) -> Self {
        Self::prepare_at_sample_rate_with_node_ids(generation, stages, sample_rate_hz, Vec::new())
    }

    /// Prepare a graph with the control-plane node identity for each compiled
    /// stage. The identity map is immutable and created before publication;
    /// it is used only by off-callback diagnostics reads.
    pub fn prepare_at_sample_rate_with_node_ids(
        generation: RuntimeGeneration,
        stages: Vec<ProcessingStage>,
        sample_rate_hz: u32,
        stage_node_ids: Vec<audiorouter_domain::EntityId>,
    ) -> Self {
        debug_assert!(stage_node_ids.is_empty() || stage_node_ids.len() == stages.len());
        let stage_count = stages.len();
        let meter_count = stages
            .iter()
            .filter_map(|stage| match stage {
                ProcessingStage::Meter { index } => Some(*index),
                _ => None,
            })
            .max()
            .map_or(0, |index| index + 1);
        Self {
            stages,
            stage_node_ids,
            generation,
            sample_rate_hz,
            meters: (0..meter_count).map(|_| BlockMeter::default()).collect(),
            stage_meters: (0..stage_count).map(|_| BlockMeter::default()).collect(),
            has_virtual_capture_sink: false,
            stage_timings: (0..stage_count)
                .map(|_| StageTimingCounters::default())
                .collect(),
            source_mute: None,
            capture_node: None,
            capture_mute: None,
            generator_node: None,
        }
    }

    /// Record which nodes feed a single-chain graph, for
    /// [`RuntimeProcessor::set_muted_sources`]. Compile-time only.
    fn record_sources(&mut self, session: &audiorouter_domain::Session) {
        for node in session.nodes.iter().filter(|node| node.enabled) {
            if is_capture_source(node.kind) {
                self.capture_node = Some(node.id.clone());
            } else if is_audio_source(node.kind) {
                self.generator_node = Some(node.id.clone());
            }
        }
    }

    /// Adopt the processor's per-source mute flags (control time): the flag
    /// of this graph's capture and generator, created when missing, so a flag
    /// set later reaches the graph that is already playing.
    fn bind_source_mutes(
        &mut self,
        flags: &mut std::collections::HashMap<audiorouter_domain::EntityId, Arc<AtomicBool>>,
    ) {
        if let Some(node_id) = self.capture_node.clone() {
            let flag = flags.entry(node_id).or_default();
            self.capture_mute = Some(Arc::clone(flag));
        }
        if let Some(node_id) = self.generator_node.clone() {
            let flag = flags.entry(node_id.clone()).or_default();
            let flag = Arc::clone(flag);
            self.bind_source_mute(&node_id, &flag);
        }
    }

    /// Attach the mute flag of the generator `node_id` renders. Control-time
    /// only. Returns whether the graph holds a stage of that node.
    fn bind_source_mute(
        &mut self,
        node_id: &audiorouter_domain::EntityId,
        flag: &Arc<AtomicBool>,
    ) -> bool {
        // The node's last stage: where its audio is complete.
        let Some(index) = self.stage_node_ids.iter().rposition(|id| id == node_id) else {
            return false;
        };
        self.source_mute = Some((index, Arc::clone(flag)));
        true
    }

    pub fn generation(&self) -> RuntimeGeneration {
        self.generation
    }

    /// Publish each authored node's output level (its last stage's meter) for
    /// Duck triggers. Synthetic chain endpoints (`__…`) are skipped.
    fn link_node_levels(&self, session_id: &str) {
        let mut linked = std::collections::HashSet::new();
        for (index, node_id) in self.stage_node_ids.iter().enumerate().rev() {
            if node_id.as_str().starts_with("__") || !linked.insert(node_id.as_str()) {
                continue;
            }
            if let Some(meter) = self.stage_meters.get(index) {
                meter.publish_to(node_level_for(session_id, node_id.as_str()));
            }
        }
    }

    /// Return the lock-free transport handle for an authored audio-file node.
    /// Control code can drive play/pause/stop without rebuilding the graph.
    pub fn audio_file_source_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<AudioFileSource>> {
        self.stage_node_ids
            .iter()
            .enumerate()
            .find_map(|(index, candidate)| {
                (candidate == node_id).then(|| match self.stages.get(index) {
                    Some(ProcessingStage::AudioFile { source }) => Some(Arc::clone(source)),
                    _ => None,
                })?
            })
    }

    /// Return the lock-free trigger handle for an authored Soundboard node.
    pub fn soundboard_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<SoundboardSource>> {
        self.stage_node_ids
            .iter()
            .enumerate()
            .find_map(|(index, candidate)| {
                (candidate == node_id).then(|| match self.stages.get(index) {
                    Some(ProcessingStage::Soundboard { source }) => Some(Arc::clone(source)),
                    _ => None,
                })?
            })
    }

    /// Return the lock-free transport handle for an authored Test Signal.
    pub fn test_signal_source_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<TestSignalSource>> {
        self.stage_node_ids
            .iter()
            .enumerate()
            .find_map(|(index, candidate)| {
                (candidate == node_id).then(|| match self.stages.get(index) {
                    Some(ProcessingStage::TestSignal { source })
                    | Some(ProcessingStage::MixTestSignal { source, .. }) => {
                        Some(Arc::clone(source))
                    }
                    _ => None,
                })?
            })
    }

    /// Return the rate used to prepare every stateful stage in this graph.
    /// This is immutable graph metadata and is safe to read from a retained
    /// realtime snapshot without consulting control-plane state.
    pub fn sample_rate_hz(&self) -> u32 {
        self.sample_rate_hz
    }

    /// Whether this graph owns an explicit virtual capture-sink node.
    pub fn has_virtual_capture_sink(&self) -> bool {
        self.has_virtual_capture_sink
    }

    /// Return the lock-free meter for a prepared Meter node. Meter storage is
    /// allocated during graph preparation and remains valid while the graph
    /// snapshot is retained by its reader.
    pub fn meter(&self, index: usize) -> Option<&BlockMeter> {
        self.meters.get(index)
    }

    pub fn meter_snapshot(&self, index: usize) -> Option<BlockMeterSnapshot> {
        self.meter(index).map(BlockMeter::snapshot)
    }

    /// Read dynamics state without waiting for a callback-owned processor
    /// lock. This is intentionally a best-effort diagnostics read.
    pub fn processor_telemetry(&self, index: usize) -> Option<ProcessorTelemetry> {
        let stage = self.stages.get(index)?;
        let floor = audiorouter_dsp::LevelFollower::FLOOR_DB;
        let mut telemetry = ProcessorTelemetry {
            gain_reduction_db: [0.0; MAX_CHANNELS],
            gate_open: [false; MAX_CHANNELS],
            input_level_db: [floor; MAX_CHANNELS],
            output_level_db: [floor; MAX_CHANNELS],
        };
        match stage {
            ProcessingStage::Compressor { left, right } => {
                // A linked stereo processor reports both channels; split
                // mono processors each report their own channel 0.
                let (reduction, input, output) = left.try_with(|processor| {
                    (
                        processor.gain_reduction_db(),
                        [processor.input_level_db(0), processor.input_level_db(1)],
                        [processor.output_level_db(0), processor.output_level_db(1)],
                    )
                })?;
                telemetry.gain_reduction_db[0] = reduction;
                telemetry.input_level_db = input;
                telemetry.output_level_db = output;
                if let Some(right) = right {
                    let (reduction, input, output) = right.try_with(|processor| {
                        (
                            processor.gain_reduction_db(),
                            processor.input_level_db(0),
                            processor.output_level_db(0),
                        )
                    })?;
                    telemetry.gain_reduction_db[1] = reduction;
                    telemetry.input_level_db[1] = input;
                    telemetry.output_level_db[1] = output;
                }
            }
            ProcessingStage::Gate { left, right } => {
                let (gain_reduction_db, gate_open, input, output) = left.try_with(|processor| {
                    (
                        processor.gain_reduction_db(),
                        processor.is_open(),
                        [processor.input_level_db(0), processor.input_level_db(1)],
                        [processor.output_level_db(0), processor.output_level_db(1)],
                    )
                })?;
                telemetry.gain_reduction_db[0] = gain_reduction_db;
                telemetry.gate_open[0] = gate_open;
                telemetry.input_level_db = input;
                telemetry.output_level_db = output;
                if let Some(right) = right {
                    let (gain_reduction_db, gate_open, input, output) =
                        right.try_with(|processor| {
                            (
                                processor.gain_reduction_db(),
                                processor.is_open(),
                                processor.input_level_db(0),
                                processor.output_level_db(0),
                            )
                        })?;
                    telemetry.gain_reduction_db[1] = gain_reduction_db;
                    telemetry.gate_open[1] = gate_open;
                    telemetry.input_level_db[1] = input;
                    telemetry.output_level_db[1] = output;
                }
            }
            ProcessingStage::Duck { state, .. } => {
                let (reduction, ducking, key, output) = state.try_with(|duck| {
                    (
                        (-duck.gain_db).max(0.0),
                        duck.ducking,
                        duck.key_db,
                        duck.output_level.db(),
                    )
                })?;
                telemetry.gain_reduction_db = [reduction; MAX_CHANNELS];
                telemetry.gate_open = [ducking; MAX_CHANNELS];
                telemetry.input_level_db = [key; MAX_CHANNELS];
                telemetry.output_level_db = [output; MAX_CHANNELS];
            }
            ProcessingStage::Limiter { limiter } => {
                let (reduction, input, output) = limiter.try_with(|processor| {
                    (
                        processor.gain_reduction_db(),
                        [processor.input_level_db(0), processor.input_level_db(1)],
                        [processor.output_level_db(0), processor.output_level_db(1)],
                    )
                })?;
                telemetry.gain_reduction_db = [reduction; MAX_CHANNELS];
                telemetry.input_level_db = input;
                telemetry.output_level_db = output;
            }
            _ => return None,
        }
        Some(telemetry)
    }

    /// Read processor telemetry by its authored node identity. Returns
    /// `None` for hand-built graphs without identity metadata, an unknown
    /// node, a non-dynamics stage, or a busy callback-owned processor.
    pub fn processor_telemetry_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<ProcessorTelemetry> {
        // A node also owns the channel-matrix stage of its incoming edge, so
        // search every stage with this identity, not only the first.
        self.stage_node_ids
            .iter()
            .enumerate()
            .filter(|(_, candidate)| *candidate == node_id)
            .find_map(|(index, _)| self.processor_telemetry(index))
    }

    /// The Fun Voice Changer processor of a node in this graph.
    pub fn voice_changer_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<Arc<VoiceChangerState>> {
        self.stage_node_ids
            .iter()
            .zip(&self.stages)
            .find_map(|(candidate, stage)| match stage {
                ProcessingStage::FunVoiceChanger { state, .. } if candidate == node_id => {
                    Some(Arc::clone(state))
                }
                _ => None,
            })
    }

    /// Take over, by node, the Fun Voice Changer processors `previous`
    /// returns: called with the graph this one replaces while playing.
    fn carry_voice_changers(
        &mut self,
        previous: &impl Fn(&audiorouter_domain::EntityId) -> Option<Arc<VoiceChangerState>>,
    ) {
        for (candidate, stage) in self.stage_node_ids.iter().zip(self.stages.iter_mut()) {
            if let ProcessingStage::FunVoiceChanger { state, .. } = stage {
                if let Some(carried) = previous(candidate) {
                    *state = carried;
                }
            }
        }
    }

    /// The learned noise profile of a Denoise node that is currently
    /// learning (control thread; allocates the returned string). `None` when
    /// the node is not a learning Denoise or its state is momentarily busy.
    pub fn noise_profile_for_node(&self, node_id: &audiorouter_domain::EntityId) -> Option<String> {
        self.stage_node_ids
            .iter()
            .enumerate()
            .find_map(|(stage_index, candidate)| {
                (candidate == node_id).then(|| match self.stages.get(stage_index) {
                    Some(ProcessingStage::Denoise { left, .. }) => left
                        .try_with(|denoiser| {
                            denoiser.is_learning().then(|| denoiser.noise_profile())
                        })
                        .flatten(),
                    Some(ProcessingStage::SpectralGate { tap, .. }) => tap.learned_profile(),
                    _ => None,
                })?
            })
    }

    /// Live band levels (power dB, 64 log-spaced bands) of a playing FIR
    /// Filter Hz node, read lock-free from its spectrum tap (control thread).
    pub fn spectrum_levels_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<SpectrumLevels> {
        self.stage_node_ids
            .iter()
            .enumerate()
            .find_map(|(stage_index, candidate)| {
                (candidate == node_id).then(|| match self.stages.get(stage_index) {
                    Some(ProcessingStage::SpectralGate { tap, .. }) => tap.levels_db(),
                    Some(ProcessingStage::ParametricEq {
                        spectrum: Some((_, tap)),
                        ..
                    }) => tap.levels_db(),
                    _ => None,
                })?
            })
    }

    pub fn reset_meter_for_node(&self, node_id: &audiorouter_domain::EntityId) -> bool {
        let mut found = false;
        for (i, id) in self.stage_node_ids.iter().enumerate() {
            if id == node_id {
                if let Some(ProcessingStage::Meter { index }) = self.stages.get(i) {
                    if let Some(meter) = self.meters.get(*index) {
                        meter.reset();
                        found = true;
                    }
                }
                self.stage_meters[i].reset();
            }
        }
        found
    }

    /// Read a prepared node's output level without taking a processing lock.
    pub fn meter_snapshot_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<BlockMeterSnapshot> {
        self.stage_node_ids
            .iter()
            .enumerate()
            .find_map(|(stage_index, candidate)| {
                (candidate == node_id).then(|| match self.stages.get(stage_index) {
                    Some(ProcessingStage::Meter { index }) => self.meter_snapshot(*index),
                    Some(ProcessingStage::TestSignal { source }) => {
                        // The tone measures itself before the mute clears it;
                        // while muted, report what the stage really delivers.
                        let muted = self.source_mute.as_ref().is_some_and(|(index, flag)| {
                            *index == stage_index && flag.load(Ordering::Acquire)
                        });
                        Some(if muted {
                            self.stage_meters[stage_index].snapshot()
                        } else {
                            source.meter.snapshot()
                        })
                    }
                    // A muted mixed-in tone adds nothing and resets its own
                    // meter, so that meter is always the tone's real level
                    // (the stage meter would show the capture it is added to).
                    Some(ProcessingStage::MixTestSignal { source, .. }) => {
                        Some(source.meter.snapshot())
                    }
                    _ => None,
                })?
            })
            .or_else(|| {
                self.stage_node_ids
                    .iter()
                    .rposition(|id| id == node_id)
                    .map(|index| self.stage_meters[index].snapshot())
            })
    }

    /// Read the isolated worker's best-effort health for an authored `plugin`
    /// node identity. `None` means the node is unknown, not a plugin stage,
    /// or (a disabled/dry-bypassed plugin placeholder) has no bound worker.
    pub fn plugin_health_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<PluginWorkerHealth> {
        self.stage_node_ids
            .iter()
            .enumerate()
            .find_map(|(stage_index, candidate)| {
                (candidate == node_id).then(|| match self.stages.get(stage_index) {
                    Some(
                        ProcessingStage::Plugin { processor }
                        | ProcessingStage::SidechainPlugin { processor },
                    ) => Some(processor.health()),
                    _ => None,
                })?
            })
    }

    /// Clear all prepared node meters at an activation boundary. This is
    /// lock-free and does not change the immutable processing schedule.
    pub fn reset_meters(&self) {
        for meter in &self.meters {
            meter.reset();
        }
        for meter in &self.stage_meters {
            meter.reset();
        }
        for stage in &self.stages {
            match stage {
                ProcessingStage::TestSignal { source }
                | ProcessingStage::MixTestSignal { source, .. } => source.meter.reset(),
                _ => {}
            }
        }
    }

    /// Reset stateful DSP history at a stopped-stream recovery boundary.
    /// This control-side operation also uses non-blocking ownership. If a
    /// callback currently owns a processor, reset fails closed rather than
    /// waiting or racing the state.
    pub fn reset_processing_state(&self) -> bool {
        let mut success = true;
        for stage in &self.stages {
            match stage {
                ProcessingStage::Duck { state, carry, .. } => {
                    if !reset_dsp(state, |duck| duck.reset()) {
                        success = false;
                    }
                    carry.publish(0.0);
                }
                ProcessingStage::ParametricEq {
                    left,
                    right,
                    spectrum,
                } => {
                    if let Some((analyzer, _)) = spectrum {
                        let _ = reset_dsp(analyzer, |analyzer| analyzer.reset());
                    }
                    if !reset_dsp(left, |processor| processor.reset()) {
                        success = false;
                    }
                    if let Some(right) = right {
                        if !reset_dsp(right, |processor| processor.reset()) {
                            success = false;
                        }
                    }
                }
                ProcessingStage::Compressor { left, right } => {
                    if !reset_dsp(left, |processor| processor.reset()) {
                        success = false;
                    }
                    if let Some(right) = right {
                        if !reset_dsp(right, |processor| processor.reset()) {
                            success = false;
                        }
                    }
                }
                ProcessingStage::Gate { left, right } => {
                    if !reset_dsp(left, |processor| processor.reset()) {
                        success = false;
                    }
                    if let Some(right) = right {
                        if !reset_dsp(right, |processor| processor.reset()) {
                            success = false;
                        }
                    }
                }
                ProcessingStage::Limiter { limiter } => {
                    if !reset_dsp(limiter, |processor| processor.reset()) {
                        success = false;
                    }
                }
                ProcessingStage::Delay { left, right } => {
                    if !reset_dsp(left, |processor| processor.reset()) {
                        success = false;
                    }
                    if let Some(right) = right {
                        if !reset_dsp(right, |processor| processor.reset()) {
                            success = false;
                        }
                    }
                }
                ProcessingStage::GraphicEq { left, right } => {
                    if !reset_dsp(left, |processor| processor.reset()) {
                        success = false;
                    }
                    if let Some(right) = right {
                        if !reset_dsp(right, |processor| processor.reset()) {
                            success = false;
                        }
                    }
                }
                ProcessingStage::Pitch { left, right } => {
                    if !reset_dsp(left, |processor| processor.reset()) {
                        success = false;
                    }
                    if let Some(right) = right {
                        if !reset_dsp(right, |processor| processor.reset()) {
                            success = false;
                        }
                    }
                }
                ProcessingStage::Plugin { processor }
                | ProcessingStage::SidechainPlugin { processor } => {
                    if !processor.reset() {
                        success = false;
                    }
                }
                ProcessingStage::Declick { left, right } => {
                    for processor in [left, right] {
                        if !reset_dsp(processor, |declicker| declicker.reset()) {
                            success = false;
                        }
                    }
                }
                ProcessingStage::Denoise { left, right } => {
                    for processor in [left, right] {
                        if !reset_dsp(processor, |denoiser| denoiser.reset()) {
                            success = false;
                        }
                    }
                }
                ProcessingStage::TimeShift { .. } => {}
                ProcessingStage::FunVoiceChanger { state, .. } => {
                    if !reset_dsp(&state.changer, |changer| changer.reset()) {
                        success = false;
                    }
                }
                ProcessingStage::Fir { left, right } => {
                    for processor in [left, right] {
                        if !reset_dsp(processor, |convolver| convolver.reset()) {
                            success = false;
                        }
                    }
                }
                ProcessingStage::SpeechDenoise { left, right } => {
                    for processor in [left, right] {
                        if !reset_dsp(processor, |denoiser| denoiser.reset()) {
                            success = false;
                        }
                    }
                }
                ProcessingStage::SpectralGate { left, right, .. } => {
                    for processor in [left, right] {
                        if !reset_dsp(processor, |gate| gate.reset()) {
                            success = false;
                        }
                    }
                }
                ProcessingStage::AudioFile { source } => source.stop(),
                ProcessingStage::Soundboard { source } => {
                    source.stop_all();
                }
                ProcessingStage::TestSignal { source } => source.stop(),
                ProcessingStage::MixTestSignal { source, .. } => source.stop(),
                ProcessingStage::Gain { .. }
                | ProcessingStage::Mute { .. }
                | ProcessingStage::ChannelMatrix { .. }
                | ProcessingStage::Meter { .. } => {}
            }
        }
        self.reset_meters();
        success
    }

    pub fn process(&self, block: &mut AudioBlock) -> usize {
        self.process_inner(block, None, None)
    }

    /// Execute a prepared plugin chain with its separate, graph-owned key
    /// block. Ordinary plugin instructions do not receive this input.
    pub fn process_with_sidechain(&self, main: &mut AudioBlock, key: Option<&AudioBlock>) -> usize {
        self.process_inner(main, None, key)
    }

    /// Process one quantum and update optional atomic callback counters. The
    /// counters never allocate, lock, log, or perform I/O.
    pub fn process_instrumented(&self, block: &mut AudioBlock, metrics: &CallbackMetrics) -> usize {
        self.process_inner(block, Some(metrics), None)
    }

    fn process_inner(
        &self,
        block: &mut AudioBlock,
        metrics: Option<&CallbackMetrics>,
        key: Option<&AudioBlock>,
    ) -> usize {
        // A stage is timed from its start to the start of the next one, so
        // the stages that end with `continue` are timed too.
        let mut timed: Option<(usize, std::time::Instant)> = None;
        for (stage_index, stage) in self.stages.iter().enumerate() {
            let now = std::time::Instant::now();
            if let Some((index, started)) = timed.replace((stage_index, now)) {
                self.stage_meters[index].observe(block);
                if let Some(counters) = self.stage_timings.get(index) {
                    counters.record(now.saturating_duration_since(started));
                }
            }
            match stage {
                ProcessingStage::Declick { left, right } => {
                    for (channel, processor) in
                        [left, right].into_iter().enumerate().take(block.channels())
                    {
                        let processed = processor.try_with(|declicker| {
                            if let Some(samples) = block.channel_mut(channel) {
                                declicker.process(samples);
                            }
                        });
                        if processed.is_none() {
                            block.clear();
                            break;
                        }
                    }
                }
                ProcessingStage::Denoise { left, right } => {
                    for (channel, processor) in
                        [left, right].into_iter().enumerate().take(block.channels())
                    {
                        let processed = processor.try_with(|denoiser| {
                            if let Some(samples) = block.channel_mut(channel) {
                                denoiser.process(samples);
                            }
                        });
                        if processed.is_none() {
                            block.clear();
                            break;
                        }
                    }
                }
                ProcessingStage::Duck {
                    key,
                    round,
                    carry,
                    state,
                } => {
                    let sample_rate = self.sample_rate_hz as f32;
                    let round = round.map(|mask| (siege_round_signal(), mask));
                    match state.try_with(|duck| {
                        duck.process(key.as_deref(), round, block, sample_rate);
                        duck.gain_db
                    }) {
                        Some(gain_db) => carry.publish(gain_db),
                        None => block.clear(),
                    }
                }
                ProcessingStage::FunVoiceChanger { state, target } => {
                    use audiorouter_dsp::voice_changer::VOICE_CHANGER_BLOCK_FRAMES;
                    if block.frames() != VOICE_CHANGER_BLOCK_FRAMES || block.channels() == 0 {
                        block.clear();
                        continue;
                    }
                    // Mono: the voice is the channel average, written back
                    // to every channel.
                    let mut voice = [0.0_f32; VOICE_CHANGER_BLOCK_FRAMES];
                    let channels = block.channels();
                    for channel in 0..channels {
                        if let Some(samples) = block.channel(channel) {
                            for (sum, sample) in voice.iter_mut().zip(samples) {
                                *sum += *sample / channels as f32;
                            }
                        }
                    }
                    let processed = state
                        .changer
                        .try_with(|changer| changer.process_block(target, &mut voice));
                    if processed.is_none() {
                        block.clear();
                        continue;
                    }
                    for channel in 0..channels {
                        if let Some(samples) = block.channel_mut(channel) {
                            samples.copy_from_slice(&voice);
                        }
                    }
                }
                ProcessingStage::TimeShift { state } => {
                    let processed = state.shift.try_with(|shift| {
                        shift.begin_block(&state.transport, [block.channel(0), block.channel(1)]);
                        for channel in 0..block.channels() {
                            if let Some(samples) = block.channel_mut(channel) {
                                shift.read_channel(channel, samples);
                            }
                        }
                        shift.end_block(&state.transport);
                    });
                    if processed.is_none() {
                        block.clear();
                    }
                }
                ProcessingStage::Fir { left, right } => {
                    for (channel, processor) in
                        [left, right].into_iter().enumerate().take(block.channels())
                    {
                        let processed = processor.try_with(|convolver| {
                            if let Some(samples) = block.channel_mut(channel) {
                                convolver.process(samples);
                            }
                        });
                        if processed.is_none() {
                            block.clear();
                            break;
                        }
                    }
                }
                ProcessingStage::SpeechDenoise { left, right } => {
                    for (channel, processor) in
                        [left, right].into_iter().enumerate().take(block.channels())
                    {
                        let processed = processor.try_with(|denoiser| {
                            if let Some(samples) = block.channel_mut(channel) {
                                denoiser.process(samples);
                            }
                        });
                        if processed.is_none() {
                            block.clear();
                            break;
                        }
                    }
                }
                ProcessingStage::SpectralGate { left, right, .. } => {
                    for (channel, processor) in
                        [left, right].into_iter().enumerate().take(block.channels())
                    {
                        let processed = processor.try_with(|gate| {
                            if let Some(samples) = block.channel_mut(channel) {
                                gate.process(samples);
                            }
                        });
                        if processed.is_none() {
                            block.clear();
                            break;
                        }
                    }
                }
                ProcessingStage::AudioFile { source } => source.process(block),
                ProcessingStage::Soundboard { source } => source.process(block),
                ProcessingStage::TestSignal { source } => source.process(block),
                ProcessingStage::MixTestSignal {
                    source,
                    gains,
                    source_meter_gains,
                } => {
                    // Muted: the tone is not added (the capture it is added
                    // to keeps its exact level) but its transport advances.
                    if self.source_mute.as_ref().is_some_and(|(index, flag)| {
                        *index == stage_index && flag.load(Ordering::Acquire)
                    }) {
                        source.skip_stereo(block.frames());
                    } else {
                        source.mix_into_stereo(block, *gains, *source_meter_gains);
                    }
                }
                ProcessingStage::Gain { linear } => block.apply_gain(*linear),
                ProcessingStage::Mute { muted: true } => block.clear(),
                ProcessingStage::Mute { muted: false } => {}
                ProcessingStage::ChannelMatrix { coefficients } => {
                    if block.apply_channel_matrix(coefficients).is_err() {
                        block.clear();
                    }
                }
                ProcessingStage::Meter { index } => {
                    if let Some(meter) = self.meters.get(*index) {
                        meter.observe(block);
                    }
                }
                ProcessingStage::ParametricEq {
                    left,
                    right,
                    spectrum,
                } => {
                    if let Some((analyzer, _)) = spectrum {
                        // Read-only: a busy analyzer skips this block of display.
                        let _ = analyzer.try_with(|analyzer| {
                            if let Some(first) = block.channel(0) {
                                analyzer.analyze(first, block.channel(1));
                            }
                        });
                    }
                    if block.channels() == 1 {
                        if left
                            .try_with(|processor| {
                                if let Some(samples) = block.channel_mut(0) {
                                    processor.process_interleaved(samples);
                                }
                            })
                            .is_none()
                        {
                            block.clear();
                        }
                    } else if block.channels() == 2 {
                        let left_ok = left
                            .try_with(|processor| {
                                if let Some(samples) = block.channel_mut(0) {
                                    processor.process_interleaved(samples);
                                }
                            })
                            .is_some();
                        if !left_ok {
                            block.clear();
                            continue;
                        }
                        let Some(filter) = right.as_ref() else {
                            block.clear();
                            continue;
                        };
                        if filter
                            .try_with(|processor| {
                                if let Some(samples) = block.channel_mut(1) {
                                    processor.process_interleaved(samples);
                                }
                            })
                            .is_none()
                        {
                            block.clear();
                        }
                    }
                }
                ProcessingStage::Compressor { left, right } => {
                    if block.channels() == 2 && right.is_none() {
                        let linked = left
                            .try_with(|processor| {
                                // The block was checked to be stereo above.
                                match (processor.channels(), block.channels_mut_pair()) {
                                    (2, Some((left_samples, right_samples))) => {
                                        processor
                                            .process_planar_linked(left_samples, right_samples);
                                        true
                                    }
                                    _ => false,
                                }
                            })
                            .unwrap_or(false);
                        if linked {
                            continue;
                        }
                        block.clear();
                        continue;
                    }
                    let left_ok = left
                        .try_with(|processor| {
                            if let Some(samples) = block.channel_mut(0) {
                                processor.process_interleaved(samples);
                            }
                        })
                        .is_some();
                    if !left_ok {
                        block.clear();
                        continue;
                    }
                    if block.channels() == 2 {
                        let Some(processor) = right.as_ref() else {
                            block.clear();
                            continue;
                        };
                        if processor
                            .try_with(|processor| {
                                if let Some(samples) = block.channel_mut(1) {
                                    processor.process_interleaved(samples);
                                }
                            })
                            .is_none()
                        {
                            block.clear();
                        }
                    }
                }
                ProcessingStage::Gate { left, right } => {
                    if block.channels() == 2 && right.is_none() {
                        let linked = left
                            .try_with(|processor| {
                                // The block was checked to be stereo above.
                                match (processor.channels(), block.channels_mut_pair()) {
                                    (2, Some((left_samples, right_samples))) => {
                                        processor
                                            .process_planar_linked(left_samples, right_samples);
                                        true
                                    }
                                    _ => false,
                                }
                            })
                            .unwrap_or(false);
                        if linked {
                            continue;
                        }
                        block.clear();
                        continue;
                    }
                    let left_ok = left
                        .try_with(|processor| {
                            if let Some(samples) = block.channel_mut(0) {
                                processor.process_interleaved(samples);
                            }
                        })
                        .is_some();
                    if !left_ok {
                        block.clear();
                        continue;
                    }
                    if block.channels() == 2 {
                        let Some(processor) = right.as_ref() else {
                            block.clear();
                            continue;
                        };
                        if processor
                            .try_with(|processor| {
                                if let Some(samples) = block.channel_mut(1) {
                                    processor.process_interleaved(samples);
                                }
                            })
                            .is_none()
                        {
                            block.clear();
                        }
                    }
                }
                ProcessingStage::Limiter { limiter } => {
                    if limiter
                        .try_with(|processor| {
                            if let Some((left, right)) = block.channels_mut_pair() {
                                processor.process_planar_linked(left, right);
                            } else if block.channels() == 1 {
                                if let Some(samples) = block.channel_mut(0) {
                                    processor.process_channel(0, samples);
                                }
                            } else {
                                block.clear();
                            }
                        })
                        .is_none()
                    {
                        block.clear();
                    }
                }
                ProcessingStage::Delay { left, right } => {
                    if left
                        .try_with(|processor| {
                            if let Some(samples) = block.channel_mut(0) {
                                processor.process_interleaved(samples);
                            }
                        })
                        .is_none()
                    {
                        block.clear();
                        continue;
                    }
                    if block.channels() == 2 {
                        let Some(delay) = right.as_ref() else {
                            block.clear();
                            continue;
                        };
                        if delay
                            .try_with(|processor| {
                                if let Some(samples) = block.channel_mut(1) {
                                    processor.process_interleaved(samples);
                                }
                            })
                            .is_none()
                        {
                            block.clear();
                        }
                    }
                }
                ProcessingStage::GraphicEq { left, right } => {
                    if left
                        .try_with(|processor| {
                            if let Some(samples) = block.channel_mut(0) {
                                processor.process_interleaved(samples);
                            }
                        })
                        .is_none()
                    {
                        block.clear();
                        continue;
                    }
                    if block.channels() == 2 {
                        let Some(processor) = right.as_ref() else {
                            block.clear();
                            continue;
                        };
                        if processor
                            .try_with(|processor| {
                                if let Some(samples) = block.channel_mut(1) {
                                    processor.process_interleaved(samples);
                                }
                            })
                            .is_none()
                        {
                            block.clear();
                        }
                    }
                }
                ProcessingStage::Pitch { left, right } => {
                    if block.frames() != audiorouter_dsp::StreamingPitchShifter::BLOCK_FRAMES {
                        block.clear();
                        continue;
                    }
                    let process_channel =
                        |processor: &RealtimeDsp<audiorouter_dsp::StreamingPitchShifter>,
                         samples: &mut [f32]| {
                            let mut output =
                                [0.0_f32; audiorouter_dsp::StreamingPitchShifter::BLOCK_FRAMES];
                            processor
                                .try_with(|processor| {
                                    if processor.process_block(samples, &mut output).is_err() {
                                        return false;
                                    }
                                    samples.copy_from_slice(&output);
                                    true
                                })
                                .unwrap_or(false)
                        };
                    let left_ok = block
                        .channel_mut(0)
                        .is_some_and(|samples| process_channel(left, samples));
                    if !left_ok {
                        block.clear();
                        continue;
                    }
                    if block.channels() == 2 {
                        let right_ok = right.as_ref().is_some_and(|processor| {
                            block
                                .channel_mut(1)
                                .is_some_and(|samples| process_channel(processor, samples))
                        });
                        if !right_ok {
                            block.clear();
                        }
                    }
                }
                ProcessingStage::Plugin { processor } => processor.process(block),
                ProcessingStage::SidechainPlugin { processor } => {
                    processor.process_with_sidechain(block, key)
                }
            }
            // After the stage ran and before its meter reads the block.
            if let Some((index, flag)) = &self.source_mute {
                if *index == stage_index
                    && !matches!(stage, ProcessingStage::MixTestSignal { .. })
                    && flag.load(Ordering::Acquire)
                {
                    block.clear();
                }
            }
        }
        if let Some((index, started)) = timed {
            self.stage_meters[index].observe(block);
            if let Some(counters) = self.stage_timings.get(index) {
                counters.record(started.elapsed());
            }
        }
        let repaired = block.sanitize_non_finite();
        if let Some(metrics) = metrics {
            metrics.record(repaired);
        }
        repaired
    }

    /// Measured timing of an authored node (summed over its stages), for
    /// diagnostics. `None` for an unknown node or a graph without identities.
    pub fn stage_timing_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<StageTiming> {
        let mut timing: Option<StageTiming> = None;
        for (index, candidate) in self.stage_node_ids.iter().enumerate() {
            if candidate != node_id {
                continue;
            }
            let Some(counters) = self.stage_timings.get(index) else {
                continue;
            };
            let entry = timing.get_or_insert_with(StageTiming::default);
            entry.processed_quanta = entry
                .processed_quanta
                .max(counters.quanta.load(Ordering::Relaxed));
            entry.processing_ns_total += counters.ns_total.load(Ordering::Relaxed);
            entry.processing_ns_max = entry
                .processing_ns_max
                .max(counters.ns_max.load(Ordering::Relaxed));
            if let Some(
                ProcessingStage::Plugin { processor }
                | ProcessingStage::SidechainPlugin { processor },
            ) = self.stages.get(index)
            {
                entry.plugin_latency_samples = Some(processor.latency_samples());
            }
        }
        timing
    }
}

fn reset_dsp<T>(processor: &RealtimeDsp<T>, reset: impl FnOnce(&mut T)) -> bool {
    processor.try_with(reset).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The domain's latency table names DSP delays by value; pin each one to
    /// the DSP constant it describes (review 2026-11-01, P2-4).
    #[test]
    fn domain_latency_constants_match_the_dsp() {
        assert_eq!(
            audiorouter_domain::PITCH_LATENCY_SAMPLES as usize,
            audiorouter_dsp::StreamingPitchShifter::LATENCY_FRAMES
        );
        assert_eq!(
            audiorouter_domain::VOICE_CHANGER_LATENCY_SAMPLES as usize,
            audiorouter_dsp::voice_changer::VOICE_CHANGER_LATENCY_SAMPLES
        );
        let limiter = audiorouter_dsp::PeakLimiter::new_at_sample_rate(
            audiorouter_dsp::LimiterParams {
                ceiling_db: -1.0,
                lookahead_ms: audiorouter_domain::LIMITER_DEFAULT_LOOKAHEAD_MS as f32,
                release_ms: 100.0,
            },
            INTERNAL_SAMPLE_RATE_HZ as f32,
            1,
        )
        .unwrap();
        let mut node = audiorouter_domain::Node {
            id: audiorouter_domain::EntityId::new("limiter"),
            kind: audiorouter_domain::NodeKind::Limiter,
            type_version: 1,
            name: "Limiter".into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: Vec::new(),
        };
        assert_eq!(
            audiorouter_domain::node_latency_samples(&node) as usize,
            limiter.lookahead_frames()
        );
        node.kind = audiorouter_domain::NodeKind::Delay;
        node.parameters
            .insert("delayMs".into(), serde_json::json!(10.0));
        assert_eq!(audiorouter_domain::node_latency_samples(&node), 480);
    }

    struct CountingTap {
        calls: AtomicU64,
        last_frame: AtomicU64,
    }

    impl AudioTap for CountingTap {
        fn on_processed_block(&self, start_frame: u64, block: &AudioBlock) {
            if block.channel(0).is_some() {
                self.last_frame.store(start_frame, Ordering::Relaxed);
                self.calls.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    #[test]
    fn runtime_processor_notifies_tap_only_after_activation() {
        let processor = RuntimeProcessor::default();
        let tap = CountingTap {
            calls: AtomicU64::new(0),
            last_frame: AtomicU64::new(0),
        };
        let mut block = AudioBlock::new(1, 4).unwrap();
        assert_eq!(processor.process_with_tap(&mut block, 10, &tap), None);
        assert_eq!(tap.calls.load(Ordering::Relaxed), 0);

        processor.publish(RuntimeGraph::prepare(RuntimeGeneration::new(1), vec![]));
        assert_eq!(
            processor.process_with_tap(&mut block, 20, &tap),
            Some(RuntimeGeneration::new(1))
        );
        assert_eq!(tap.calls.load(Ordering::Relaxed), 1);
        assert_eq!(tap.last_frame.load(Ordering::Relaxed), 20);
    }

    #[test]
    fn runtime_processor_fans_out_to_bounded_tap_slice() {
        let processor = RuntimeProcessor::default();
        processor.publish(RuntimeGraph::prepare(RuntimeGeneration::new(1), vec![]));
        let taps = (0..MAX_AUDIO_TAPS)
            .map(|_| CountingTap {
                calls: AtomicU64::new(0),
                last_frame: AtomicU64::new(0),
            })
            .collect::<Vec<_>>();
        let references = taps
            .iter()
            .map(|tap| tap as &dyn AudioTap)
            .collect::<Vec<_>>();
        let mut block = AudioBlock::new(1, 4).unwrap();
        assert_eq!(
            processor.process_with_taps(&mut block, 64, &references),
            Some(RuntimeGeneration::new(1))
        );
        assert!(taps
            .iter()
            .all(|tap| tap.calls.load(Ordering::Relaxed) == 1));
        assert!(taps
            .iter()
            .all(|tap| tap.last_frame.load(Ordering::Relaxed) == 64));

        let extra = CountingTap {
            calls: AtomicU64::new(0),
            last_frame: AtomicU64::new(0),
        };
        let mut over_bound = references;
        over_bound.push(&extra);
        processor.process_with_taps(&mut block, 128, &over_bound);
        assert_eq!(extra.calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn realtime_scheduler_forwards_processed_quantum_to_tap() {
        let scheduler = RealtimeScheduler::new(2, 1, 2).unwrap();
        scheduler.publish(RuntimeGraph::prepare(RuntimeGeneration::new(1), vec![]));
        let mut input = scheduler.acquire_input().unwrap();
        input.channel_mut(0).unwrap().fill(0.5);
        scheduler.submit_input(input).unwrap();
        let tap = CountingTap {
            calls: AtomicU64::new(0),
            last_frame: AtomicU64::new(0),
        };
        assert_eq!(
            scheduler.process_once_with_tap(40, &tap).unwrap(),
            Some(RuntimeGeneration::new(1))
        );
        assert_eq!(tap.calls.load(Ordering::Relaxed), 1);
        assert_eq!(tap.last_frame.load(Ordering::Relaxed), 40);
        let output = scheduler.receive_output().unwrap();
        scheduler.output().try_recycle(output).unwrap();
    }

    #[test]
    fn realtime_scheduler_tags_generation_before_output_taps_run() {
        struct GenerationTap(AtomicU64);

        impl AudioTap for GenerationTap {
            fn on_processed_block(&self, _start_frame: u64, block: &AudioBlock) {
                self.0.store(block.generation(), Ordering::Relaxed);
            }
        }

        let scheduler = RealtimeScheduler::new(2, 1, 2).unwrap();
        scheduler.publish(RuntimeGraph::prepare(RuntimeGeneration::new(7), vec![]));
        let mut input = scheduler.acquire_input().unwrap();
        input.channel_mut(0).unwrap().fill(0.5);
        scheduler.submit_input(input).unwrap();
        let tap = GenerationTap(AtomicU64::new(0));
        assert_eq!(
            scheduler.process_once_with_tap(0, &tap).unwrap(),
            Some(RuntimeGeneration::new(7))
        );
        assert_eq!(tap.0.load(Ordering::Relaxed), 7);
        let output = scheduler.receive_output().unwrap();
        scheduler.output().try_recycle(output).unwrap();
    }

    #[test]
    fn realtime_scheduler_fans_out_processed_quantum_to_all_taps() {
        let scheduler = RealtimeScheduler::new(2, 1, 2).unwrap();
        scheduler.publish(RuntimeGraph::prepare(RuntimeGeneration::new(1), vec![]));
        let mut input = scheduler.acquire_input().unwrap();
        input.channel_mut(0).unwrap().fill(0.25);
        scheduler.submit_input(input).unwrap();
        let taps = (0..MAX_AUDIO_TAPS)
            .map(|_| CountingTap {
                calls: AtomicU64::new(0),
                last_frame: AtomicU64::new(0),
            })
            .collect::<Vec<_>>();
        let references = taps
            .iter()
            .map(|tap| tap as &dyn AudioTap)
            .collect::<Vec<_>>();
        assert_eq!(
            scheduler.process_once_with_taps(96, &references).unwrap(),
            Some(RuntimeGeneration::new(1))
        );
        assert!(taps
            .iter()
            .all(|tap| tap.calls.load(Ordering::Relaxed) == 1));
        assert!(taps
            .iter()
            .all(|tap| tap.last_frame.load(Ordering::Relaxed) == 96));
        let output = scheduler.receive_output().unwrap();
        scheduler.output().try_recycle(output).unwrap();
    }

    #[test]
    fn realtime_scheduler_combines_tap_and_deadline_accounting() {
        let scheduler = RealtimeScheduler::new(1, 1, 2).unwrap();
        let generation = RuntimeGeneration::new(2);
        scheduler.publish(RuntimeGraph::prepare(generation, vec![]));
        scheduler
            .submit_input(scheduler.acquire_input().unwrap())
            .unwrap();
        let tap = CountingTap {
            calls: AtomicU64::new(0),
            last_frame: AtomicU64::new(0),
        };
        let deadline = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_millis(1))
            .unwrap();
        assert_eq!(
            scheduler
                .process_once_with_tap_and_deadline(128, &tap, deadline)
                .unwrap(),
            Some(generation)
        );
        assert_eq!(tap.calls.load(Ordering::Relaxed), 1);
        assert_eq!(tap.last_frame.load(Ordering::Relaxed), 128);
        assert_eq!(scheduler.telemetry().deadline_misses, 1);
        scheduler
            .output()
            .try_recycle(scheduler.receive_output().unwrap())
            .unwrap();
    }

    #[test]
    fn block_reuses_planar_storage_for_gain_and_mix() {
        let mut destination = AudioBlock::new(2, 4).unwrap();
        let mut source = AudioBlock::new(2, 4).unwrap();
        source.channel_mut(0).unwrap().fill(1.0);
        source.channel_mut(1).unwrap().fill(-0.5);
        destination.mix_from(&source, 2.0).unwrap();
        destination.apply_gain(0.5);
        assert_eq!(destination.channel(0).unwrap(), &[1.0; 4]);
        assert_eq!(destination.channel(1).unwrap(), &[-0.5; 4]);
    }

    #[test]
    fn block_bridges_interleaved_f32_without_shape_guessing() {
        let mut block = AudioBlock::new(2, 3).unwrap();
        block
            .copy_from_interleaved(&[1.0, 10.0, 2.0, 20.0, 3.0, 30.0])
            .unwrap();
        assert_eq!(block.channel(0).unwrap(), &[1.0, 2.0, 3.0]);
        assert_eq!(block.channel(1).unwrap(), &[10.0, 20.0, 30.0]);

        let mut interleaved = [0.0; 6];
        block.copy_to_interleaved(&mut interleaved).unwrap();
        assert_eq!(interleaved, [1.0, 10.0, 2.0, 20.0, 3.0, 30.0]);
        assert_eq!(
            block.copy_from_interleaved(&[1.0, 2.0]),
            Err(BlockError::ShapeMismatch)
        );
        assert_eq!(
            block.copy_to_interleaved(&mut [0.0; 2]),
            Err(BlockError::ShapeMismatch)
        );
    }

    #[test]
    fn block_bridges_pcm16_without_allocation_or_shape_guessing() {
        let mut block = AudioBlock::new(2, 2).unwrap();
        block
            .copy_from_interleaved_pcm16(&[i16::MIN, 0, i16::MAX, 16_384])
            .unwrap();
        assert_eq!(block.channel(0).unwrap(), &[-1.0, 32_767.0 / 32_768.0]);
        assert_eq!(block.channel(1).unwrap(), &[0.0, 0.5]);

        block.channel_mut(0).unwrap()[0] = f32::NAN;
        block.channel_mut(0).unwrap()[1] = 2.0;
        block.channel_mut(1).unwrap()[0] = -2.0;
        block.channel_mut(1).unwrap()[1] = 0.5;
        let mut encoded = [0_i16; 4];
        block.copy_to_interleaved_pcm16(&mut encoded).unwrap();
        assert_eq!(encoded, [0, i16::MIN, i16::MAX, 16_384]);

        assert_eq!(
            block.copy_from_interleaved_pcm16(&[0_i16; 2]),
            Err(BlockError::ShapeMismatch)
        );
        assert_eq!(
            block.copy_to_interleaved_pcm16(&mut [0_i16; 2]),
            Err(BlockError::ShapeMismatch)
        );
    }

    #[test]
    fn pcm16_quantum_adapter_accumulates_split_packets_with_backpressure() {
        let mut adapter = Pcm16QuantumAdapter::new(2).unwrap();
        let mut first = vec![0_i16; 100 * 2];
        for (index, sample) in first.iter_mut().enumerate() {
            *sample = index as i16;
        }
        assert_eq!(adapter.push_interleaved(&first).unwrap(), 100);
        assert_eq!(adapter.pending_frames(), 100);

        let second = vec![1_i16; 40 * 2];
        assert_eq!(adapter.push_interleaved(&second).unwrap(), 28);
        assert_eq!(adapter.pending_frames(), PROCESSING_QUANTUM_FRAMES);
        assert_eq!(adapter.push_interleaved(&second).unwrap(), 0);

        let mut block = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
        assert!(adapter.pop_into(&mut block).unwrap());
        assert_eq!(adapter.pending_frames(), 0);
        assert_eq!(block.channel(0).unwrap()[0], 0.0);
        assert_eq!(block.channel(1).unwrap()[0], 1.0 / 32_768.0);
        assert_eq!(block.channel(0).unwrap()[127], 1.0 / 32_768.0);
        assert!(!adapter.pop_into(&mut block).unwrap());

        assert_eq!(
            adapter.push_interleaved(&[0_i16]),
            Err(BlockError::ShapeMismatch)
        );
        assert_eq!(
            adapter.push_packet(&vec![0_i16; (MAX_PCM16_PACKET_FRAMES + 1) * 2]),
            Err(BlockError::InvalidFrameCount)
        );
        assert_eq!(adapter.push_packet(&[]), Err(BlockError::InvalidFrameCount));
        let mut wrong = AudioBlock::new(1, PROCESSING_QUANTUM_FRAMES).unwrap();
        assert_eq!(adapter.pop_into(&mut wrong), Err(BlockError::ShapeMismatch));
    }

    #[test]
    fn pcm16_quantum_adapter_handles_period_boundaries_without_growth() {
        let mut adapter = Pcm16QuantumAdapter::new(1).unwrap();
        let mut block = AudioBlock::new(1, PROCESSING_QUANTUM_FRAMES).unwrap();
        assert_eq!(adapter.push_packet(&vec![1_i16; 127]).unwrap(), 127);
        assert_eq!(adapter.push_packet(&[2_i16]).unwrap(), 1);
        assert!(adapter.pop_into(&mut block).unwrap());
        assert_eq!(block.channel(0).unwrap()[126], 1.0 / 32_768.0);
        assert_eq!(block.channel(0).unwrap()[127], 2.0 / 32_768.0);

        assert_eq!(adapter.push_packet(&vec![3_i16; 128]).unwrap(), 128);
        assert!(adapter.pop_into(&mut block).unwrap());

        let maximum_packet = vec![4_i16; MAX_PCM16_PACKET_FRAMES];
        let mut offset = 0;
        let mut blocks = 0;
        while offset < maximum_packet.len() {
            let consumed = adapter.push_packet(&maximum_packet[offset..]).unwrap();
            assert!(consumed > 0);
            offset += consumed;
            if adapter.pending_frames() == PROCESSING_QUANTUM_FRAMES {
                assert!(adapter.pop_into(&mut block).unwrap());
                blocks += 1;
            }
        }
        assert_eq!(blocks, MAX_PCM16_PACKET_FRAMES / PROCESSING_QUANTUM_FRAMES);
        assert_eq!(adapter.pending_frames(), 0);
    }

    #[test]
    fn scheduler_pressure_is_bounded_nonblocking_and_fail_closed() {
        let scheduler = RealtimeScheduler::new(1, 2, PROCESSING_QUANTUM_FRAMES).unwrap();
        let generation = RuntimeGeneration::new(7);
        scheduler
            .processor()
            .publish(RuntimeGraph::prepare(generation, Vec::new()));

        let first = scheduler.acquire_input().unwrap();
        assert!(scheduler.submit_input(first).is_ok());
        let second = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
        assert!(scheduler.submit_input(second).is_err());
        assert_eq!(scheduler.telemetry().input_overruns, 1);

        assert_eq!(scheduler.process_once().unwrap(), Some(generation));
        let held_output = scheduler.receive_output_for_generation(generation).unwrap();

        let third = scheduler.acquire_input().unwrap();
        assert!(scheduler.submit_input(third).is_ok());
        assert_eq!(scheduler.process_once().unwrap(), None);
        assert_eq!(scheduler.telemetry().xruns, 1);
        scheduler.output().try_recycle(held_output).unwrap();
        assert!(scheduler
            .receive_output_for_generation(generation)
            .is_none());
    }

    #[test]
    fn prepared_mixer_converges_multiple_inputs_without_allocating_at_process_boundary() {
        let mixer = MixerStage::new(2, vec![vec![1.0, 0.0, 0.0, 1.0]; 2]).unwrap();
        let mut first = AudioBlock::new(2, 4).unwrap();
        let mut second = AudioBlock::new(2, 4).unwrap();
        first.channel_mut(0).unwrap().fill(0.25);
        first.channel_mut(1).unwrap().fill(-0.5);
        second.channel_mut(0).unwrap().fill(0.75);
        second.channel_mut(1).unwrap().fill(0.5);
        let mut destination = AudioBlock::new(2, 4).unwrap();
        mixer.process(&mut destination, &[first, second]).unwrap();
        assert_eq!(destination.channel(0).unwrap(), &[1.0; 4]);
        assert_eq!(destination.channel(1).unwrap(), &[0.0; 4]);
    }

    #[test]
    fn prepared_mixer_rejects_wrong_input_shapes_before_mutating_output() {
        let mixer = MixerStage::new(1, vec![vec![1.0], vec![1.0]]).unwrap();
        let mut destination = AudioBlock::new(1, 2).unwrap();
        destination.channel_mut(0).unwrap().fill(7.0);
        let source = AudioBlock::new(2, 2).unwrap();
        assert_eq!(
            mixer.process(&mut destination, &[source, AudioBlock::new(1, 2).unwrap()]),
            Err(MixerError::Block(BlockError::ShapeMismatch))
        );
        assert_eq!(destination.channel(0).unwrap(), &[7.0; 2]);
    }

    #[test]
    fn prepared_mixer_enforces_the_eight_input_bound() {
        let matrices = (0..=MAX_MIXER_INPUTS)
            .map(|_| vec![1.0])
            .collect::<Vec<_>>();
        assert!(matches!(
            MixerStage::new(1, matrices),
            Err(MixerError::InputLimit)
        ));
    }

    #[test]
    fn prepared_mixer_rejects_out_of_range_coefficients() {
        assert!(matches!(
            MixerStage::new(1, vec![vec![2.1]]),
            Err(MixerError::InvalidMatrix)
        ));
        assert!(matches!(
            MixerStage::new(1, vec![vec![f32::NAN]]),
            Err(MixerError::InvalidMatrix)
        ));
    }

    #[test]
    fn compiled_branch_paths_sanitize_non_finite_sink_samples() {
        let mixer = MixerStage::new(1, vec![vec![1.0]]).unwrap();
        let mut source = AudioBlock::new(1, 2).unwrap();
        source
            .channel_mut(0)
            .unwrap()
            .copy_from_slice(&[f32::NAN, f32::INFINITY]);
        let mut destination = AudioBlock::new(1, 2).unwrap();
        mixer
            .process(&mut destination, std::slice::from_ref(&source))
            .unwrap();
        assert_eq!(destination.channel(0).unwrap(), &[0.0, 0.0]);

        let mut fanout_destination = AudioBlock::new(1, 2).unwrap();
        let fanout = CompiledFanoutGraph {
            generation: RuntimeGeneration::new(1),
            matrices: vec![vec![1.0]],
        };
        let mut destinations = [&mut fanout_destination];
        fanout
            .process(&source, &mut destinations)
            .expect("valid fan-out shape");
        assert_eq!(fanout_destination.channel(0).unwrap(), &[0.0, 0.0]);

        let fanout = CompiledFanoutGraph {
            generation: RuntimeGeneration::new(2),
            matrices: vec![vec![1.0], vec![1.0]],
        };
        let mut first = AudioBlock::new(1, 2).unwrap();
        first.channel_mut(0).unwrap().fill(9.0);
        let mut wrong = AudioBlock::new(2, 2).unwrap();
        let mut destinations = [&mut first, &mut wrong];
        assert_eq!(
            fanout.process(&source, &mut destinations),
            Err(FanoutError::Block(BlockError::ShapeMismatch))
        );
        assert_eq!(first.channel(0).unwrap(), &[9.0, 9.0]);
    }

    #[test]
    fn mixer_fanout_runs_a_volume_chain_before_one_input_and_allows_one_output() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 1,
        };
        let node = |id: &str, kind, ports: Vec<Port>, parameters: serde_json::Value| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: serde_json::from_value(parameters).unwrap(),
            ports,
        };
        let edge = |id: &str, source: &str, destination: &str| Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source),
            source_port: "out".into(),
            destination_node: EntityId::new(destination),
            destination_port: "in".into(),
            matrix: vec![1.0],
            enabled: true,
        };
        let session = Session {
            id: EntityId::new("chains"),
            name: "chains".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![
                node(
                    "discord",
                    NodeKind::PhysicalInput,
                    vec![port("out", PortDirection::Output)],
                    serde_json::json!({}),
                ),
                node(
                    "mic",
                    NodeKind::PhysicalInput,
                    vec![port("out", PortDirection::Output)],
                    serde_json::json!({}),
                ),
                node(
                    "discord-volume",
                    NodeKind::Volume,
                    vec![
                        port("in", PortDirection::Input),
                        port("out", PortDirection::Output),
                    ],
                    serde_json::json!({ "percent": 50.0 }),
                ),
                node(
                    "mixer",
                    NodeKind::Mixer,
                    vec![
                        port("in", PortDirection::Input),
                        port("out", PortDirection::Output),
                    ],
                    serde_json::json!({ "inputVolume:mic": 80.0 }),
                ),
                node(
                    "speakers",
                    NodeKind::PhysicalOutput,
                    vec![port("in", PortDirection::Input)],
                    serde_json::json!({}),
                ),
            ],
            edges: vec![
                edge("discord-to-volume", "discord", "discord-volume"),
                edge("volume-to-mixer", "discord-volume", "mixer"),
                edge("mic-to-mixer", "mic", "mixer"),
                edge("mixer-to-speakers", "mixer", "speakers"),
            ],
        };
        let graph = compile_mixer_fanout_session(&session, RuntimeGeneration::new(3)).unwrap();
        // The native adapter binds the real sources, not the Volume in between.
        assert_eq!(
            graph
                .input_node_ids()
                .iter()
                .map(EntityId::as_str)
                .collect::<Vec<_>>(),
            ["discord", "mic"]
        );
        assert_eq!(graph.branch_count(), 1);
        let frames = PROCESSING_QUANTUM_FRAMES;
        let mut discord = AudioBlock::new(1, frames).unwrap();
        let mut mic = AudioBlock::new(1, frames).unwrap();
        discord.channel_mut(0).unwrap().fill(0.4);
        mic.channel_mut(0).unwrap().fill(0.5);
        let mut scratch = AudioBlock::new(1, frames).unwrap();
        let mut speakers = AudioBlock::new(1, frames).unwrap();
        graph
            .process(&[discord, mic], &mut scratch, &mut [&mut speakers])
            .unwrap();
        // Discord 0.4 × 50 % + microphone 0.5 × 80 % = 0.6.
        assert!(speakers
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| (sample - 0.6).abs() < 1e-6));

        let mut fed_twice = session.clone();
        fed_twice
            .edges
            .push(edge("mic-to-volume", "mic", "discord-volume"));
        assert!(compile_mixer_fanout_session(&fed_twice, RuntimeGeneration::new(4)).is_err());
    }

    #[test]
    fn mixer_generates_a_test_signal_input_alongside_a_live_source() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 1,
        };
        let node = |id: &str, kind, ports: Vec<Port>, parameters: serde_json::Value| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: serde_json::from_value(parameters).unwrap(),
            ports,
        };
        let edge = |id: &str, source: &str, destination: &str| Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source),
            source_port: "out".into(),
            destination_node: EntityId::new(destination),
            destination_port: "in".into(),
            matrix: vec![1.0],
            enabled: true,
        };
        let session = Session {
            id: EntityId::new("generated"),
            name: "generated".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![
                node(
                    "mic",
                    NodeKind::PhysicalInput,
                    vec![port("out", PortDirection::Output)],
                    serde_json::json!({}),
                ),
                node(
                    "tone",
                    NodeKind::TestSignal,
                    vec![port("out", PortDirection::Output)],
                    serde_json::json!({ "frequencyHz": 1000.0, "levelDb": -6.0, "durationMs": 600000.0 }),
                ),
                node(
                    "mixer",
                    NodeKind::Mixer,
                    vec![
                        port("in", PortDirection::Input),
                        port("out", PortDirection::Output),
                    ],
                    serde_json::json!({}),
                ),
                node(
                    "speakers",
                    NodeKind::PhysicalOutput,
                    vec![port("in", PortDirection::Input)],
                    serde_json::json!({}),
                ),
            ],
            edges: vec![
                edge("mic-in", "mic", "mixer"),
                edge("tone-in", "tone", "mixer"),
                edge("out", "mixer", "speakers"),
            ],
        };
        let graph = compile_mixer_fanout_session(&session, RuntimeGeneration::new(1)).unwrap();
        assert_eq!(
            graph
                .input_node_ids()
                .iter()
                .map(EntityId::as_str)
                .collect::<Vec<_>>(),
            ["mic", "tone"]
        );
        let tone = graph
            .test_signal_source_for_node(&EntityId::new("tone"))
            .expect("tone transport");
        let frames = PROCESSING_QUANTUM_FRAMES;
        let run = || {
            let mut mic = AudioBlock::new(1, frames).unwrap();
            mic.channel_mut(0).unwrap().fill(0.1);
            // The native input for the tone only supplies silence.
            let silence = AudioBlock::new(1, frames).unwrap();
            let mut scratch = AudioBlock::new(1, frames).unwrap();
            let mut speakers = AudioBlock::new(1, frames).unwrap();
            graph
                .process(&[mic, silence], &mut scratch, &mut [&mut speakers])
                .unwrap();
            speakers.channel(0).unwrap().to_vec()
        };
        // Stopped: only the microphone is heard.
        assert!(run().iter().all(|sample| (sample - 0.1).abs() < 1e-6));
        tone.play();
        let playing = run();
        let peak = playing
            .iter()
            .map(|sample| (sample - 0.1).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            peak > 0.3,
            "the generated tone is mixed with the microphone: {peak}"
        );
    }

    /// The user's setup as one session: a mono microphone through a voice
    /// chain to a virtual cable and a monitor, and a game cable through its
    /// own EQ to the headphones. Each path runs on its own inputs.
    fn voice_and_game_session() -> audiorouter_domain::Session {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let port = |name: &str, direction, channels| Port {
            name: name.into(),
            direction,
            channels,
        };
        let node = |id: &str, kind, ports: Vec<Port>, parameters: serde_json::Value| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: serde_json::from_value(parameters).unwrap(),
            ports,
        };
        let edge = |id: &str, source: &str, destination: &str, matrix: Vec<f32>| Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source),
            source_port: "out".into(),
            destination_node: EntityId::new(destination),
            destination_port: "in".into(),
            matrix,
            enabled: true,
        };
        let stereo = || vec![1.0, 0.0, 0.0, 1.0];
        let processor = |id: &str, gain_db: f64| {
            node(
                id,
                NodeKind::Gain,
                vec![
                    port("in", PortDirection::Input, 2),
                    port("out", PortDirection::Output, 2),
                ],
                serde_json::json!({ "gainDb": gain_db }),
            )
        };
        Session {
            id: EntityId::new("patrick-main"),
            name: "Patrick Main Session".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![
                node(
                    "mic",
                    NodeKind::PhysicalInput,
                    vec![port("out", PortDirection::Output, 1)],
                    serde_json::json!({}),
                ),
                processor("voice", 0.0),
                node(
                    "cable-a",
                    NodeKind::PhysicalOutput,
                    vec![port("in", PortDirection::Input, 2)],
                    serde_json::json!({}),
                ),
                node(
                    "monitor",
                    NodeKind::PhysicalOutput,
                    vec![port("in", PortDirection::Input, 2)],
                    serde_json::json!({}),
                ),
                node(
                    "cable-b",
                    NodeKind::PhysicalInput,
                    vec![port("out", PortDirection::Output, 2)],
                    serde_json::json!({}),
                ),
                processor("game-eq", -6.0206),
                node(
                    "speakers",
                    NodeKind::PhysicalOutput,
                    vec![port("in", PortDirection::Input, 2)],
                    serde_json::json!({}),
                ),
            ],
            edges: vec![
                edge("mic-voice", "mic", "voice", vec![1.0, 1.0]),
                edge("voice-cable-a", "voice", "cable-a", stereo()),
                edge("voice-monitor", "voice", "monitor", stereo()),
                edge("game-in", "cable-b", "game-eq", stereo()),
                edge("game-out", "game-eq", "speakers", stereo()),
            ],
        }
    }

    #[test]
    fn duck_lowers_another_path_while_its_trigger_is_loud_and_recovers_after_release() {
        use audiorouter_domain::{EntityId, NodeKind};
        // The trigger can be a source (input meter) or a tool (stage meter).
        for key in ["mic", "voice"] {
            let mut session = voice_and_game_session();
            session.id = EntityId::new(format!("duck-test-{key}"));
            let duck = session
                .nodes
                .iter_mut()
                .find(|node| node.id.as_str() == "game-eq")
                .unwrap();
            duck.kind = NodeKind::Duck;
            duck.parameters = serde_json::from_value(serde_json::json!({ "keyNodeId": key, "thresholdDb": -30.0, "amountDb": 12.0, "attackMs": 5.0, "holdMs": 50.0, "releaseMs": 50.0 })).unwrap();
            let set = compile_native_paths_with_plugins_and_audio(
                &session,
                RuntimeGeneration::new(1),
                &Default::default(),
                &Default::default(),
            )
            .unwrap();
            let voice_path = set
                .paths
                .iter()
                .position(|path| path.input_node_ids()[0].as_str() == "mic")
                .unwrap();
            let game_path = 1 - voice_path;
            let frames = PROCESSING_QUANTUM_FRAMES;
            let run = |mic_level: f32, blocks: usize| {
                let mut game_peak = 0.0;
                for _ in 0..blocks {
                    let mut mic = AudioBlock::new(1, frames).unwrap();
                    mic.channel_mut(0).unwrap().fill(mic_level);
                    let mut scratch =
                        AudioBlock::new(set.paths[voice_path].mixer_channels(), frames).unwrap();
                    let mut outputs = [
                        AudioBlock::new(2, frames).unwrap(),
                        AudioBlock::new(2, frames).unwrap(),
                    ];
                    set.paths[voice_path]
                        .process(
                            &[mic],
                            &mut scratch,
                            &mut outputs.iter_mut().collect::<Vec<_>>(),
                        )
                        .unwrap();
                    let mut game = AudioBlock::new(2, frames).unwrap();
                    game.channel_mut(0).unwrap().fill(0.5);
                    game.channel_mut(1).unwrap().fill(0.5);
                    let mut scratch =
                        AudioBlock::new(set.paths[game_path].mixer_channels(), frames).unwrap();
                    let mut speakers = AudioBlock::new(2, frames).unwrap();
                    set.paths[game_path]
                        .process(&[game], &mut scratch, &mut [&mut speakers])
                        .unwrap();
                    game_peak = speakers.channel(0).unwrap()[frames - 1];
                }
                game_peak
            };
            // Quiet trigger: the game passes unchanged.
            assert!(
                (run(0.001, 20) - 0.5).abs() < 1e-4,
                "{key}: no ducking below threshold"
            );
            // Talking (-6 dBFS > -30 threshold): the game settles 12 dB down.
            let ducked = run(0.5, 200);
            assert!(
                (20.0 * (ducked / 0.5).log10() + 12.0).abs() < 0.2,
                "{key}: ducked to {ducked}"
            );
            let telemetry = set.paths[game_path]
                .processor_telemetry_for_node(&EntityId::new("game-eq"))
                .unwrap();
            assert!(telemetry.gate_open[0] && (telemetry.gain_reduction_db[0] - 12.0).abs() < 0.2);
            assert!(
                (telemetry.input_level_db[0] + 6.02).abs() < 0.1,
                "trigger level reported"
            );
            // Silence: after hold and release the game returns to full level.
            let recovered = run(0.0, 200);
            assert!(
                (recovered - 0.5).abs() < 0.005,
                "{key}: recovered to {recovered}"
            );
        }
    }

    #[test]
    fn round_duck_follows_ticked_game_phases_and_releases_when_the_feed_stops() {
        use audiorouter_domain::{EntityId, NodeKind};
        // One test owns the process-wide round signal, so both Ducks run here.
        let compile = |flags: serde_json::Value| {
            let mut session = voice_and_game_session();
            session.id = EntityId::new("duck-round-test");
            let duck = session
                .nodes
                .iter_mut()
                .find(|node| node.id.as_str() == "game-eq")
                .unwrap();
            duck.kind = NodeKind::Duck;
            // The key node is ignored in round mode.
            let mut parameters = serde_json::json!({
                "trigger": "siegeRound", "keyNodeId": "mic",
                "amountDb": 20.0, "attackMs": 5.0, "releaseMs": 50.0
            });
            parameters
                .as_object_mut()
                .unwrap()
                .extend(flags.as_object().unwrap().clone());
            duck.parameters = serde_json::from_value(parameters).unwrap();
            assert!(session_follows_game_round(&session));
            let set = compile_native_paths_with_plugins_and_audio(
                &session,
                RuntimeGeneration::new(1),
                &Default::default(),
                &Default::default(),
            )
            .unwrap();
            let game_path = set
                .paths
                .iter()
                .position(|path| path.input_node_ids()[0].as_str() == "cable-b")
                .unwrap();
            (set, game_path)
        };
        let signal = siege_round_signal();
        let frames = PROCESSING_QUANTUM_FRAMES;
        let measure = |(set, game_path): &(CompiledPathSet, usize),
                       phase: Option<RoundPhase>,
                       blocks: usize| {
            let mut level = 0.0;
            for _ in 0..blocks {
                if let Some(phase) = phase {
                    signal.publish(phase);
                }
                let mut game = AudioBlock::new(2, frames).unwrap();
                game.channel_mut(0).unwrap().fill(0.5);
                game.channel_mut(1).unwrap().fill(0.5);
                let mut scratch =
                    AudioBlock::new(set.paths[*game_path].mixer_channels(), frames).unwrap();
                let mut speakers = AudioBlock::new(2, frames).unwrap();
                set.paths[*game_path]
                    .process(&[game], &mut scratch, &mut [&mut speakers])
                    .unwrap();
                level = speakers.channel(0).unwrap()[frames - 1];
            }
            20.0 * (level / 0.5).log10()
        };
        // Between rounds is left unticked; action uses its default (off).
        let outside_rounds = compile(serde_json::json!({ "duckBetweenRounds": false }));
        let run =
            |phase: Option<RoundPhase>, blocks: usize| measure(&outside_rounds, phase, blocks);
        // Durations in seconds of audio.
        let blocks =
            |seconds: f32| (seconds * INTERNAL_SAMPLE_RATE_HZ as f32 / frames as f32) as usize;
        assert!(
            (run(Some(RoundPhase::Prep), blocks(1.0)) + 20.0).abs() < 0.05,
            "prep ducks by the Amount"
        );
        assert!(
            run(Some(RoundPhase::Action), blocks(1.0)).abs() < 0.01,
            "action releases"
        );
        assert!(
            (run(Some(RoundPhase::Menu), blocks(1.0)) + 20.0).abs() < 0.05,
            "menu ducks"
        );
        assert!(
            run(Some(RoundPhase::BetweenRounds), blocks(1.0)).abs() < 0.01,
            "unticked phase releases"
        );
        assert!((run(Some(RoundPhase::Prep), blocks(1.0)) + 20.0).abs() < 0.05);
        // The feed stops: one second without a refresh, then the game comes back.
        assert!(
            (run(None, blocks(0.9)) + 20.0).abs() < 0.05,
            "still ducked within the stale window"
        );
        assert!(run(None, blocks(1.1)).abs() < 0.01, "stale feed releases");
        assert!((run(Some(RoundPhase::Prep), blocks(1.0)) + 20.0).abs() < 0.05);
        assert!(
            run(Some(RoundPhase::Unknown), blocks(1.0)).abs() < 0.01,
            "unknown state releases"
        );

        // "In a round, playing" only: ducks in action, full volume elsewhere.
        let in_round = compile(serde_json::json!({
            "duckMenu": false, "duckPrep": false, "duckBetweenRounds": false, "duckAction": true
        }));
        let run = |phase: Option<RoundPhase>, blocks: usize| measure(&in_round, phase, blocks);
        assert!(
            run(Some(RoundPhase::Prep), blocks(1.0)).abs() < 0.01,
            "unticked prep releases"
        );
        assert!(
            (run(Some(RoundPhase::Action), blocks(1.0)) + 20.0).abs() < 0.05,
            "ticked action ducks by the Amount"
        );
        assert!(
            run(Some(RoundPhase::Menu), blocks(1.0)).abs() < 0.01,
            "unticked menu releases"
        );
        assert!((run(Some(RoundPhase::Action), blocks(1.0)) + 20.0).abs() < 0.05);
        // 1 s stale window, then the release glide.
        assert!(
            run(None, blocks(2.0)).abs() < 0.01,
            "stale feed releases in a round"
        );
        assert!((run(Some(RoundPhase::Action), blocks(1.0)) + 20.0).abs() < 0.05);
        assert!(
            run(Some(RoundPhase::Unknown), blocks(1.0)).abs() < 0.01,
            "unknown state releases"
        );
    }

    #[test]
    fn native_route_reports_dynamics_telemetry_past_the_incoming_edge_matrix() {
        use audiorouter_domain::{EntityId, NodeKind};
        let mut session = voice_and_game_session();
        session
            .nodes
            .retain(|node| !["cable-b", "game-eq", "speakers"].contains(&node.id.as_str()));
        session
            .edges
            .retain(|edge| !["game-in", "game-out"].contains(&edge.id.as_str()));
        let voice = session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "voice")
            .unwrap();
        voice.kind = NodeKind::Compressor;
        voice.parameters = serde_json::from_value(serde_json::json!({ "thresholdDb": -30.0, "ratio": 4.0, "attackMs": 0.1, "releaseMs": 50.0, "kneeDb": 0.0, "makeupDb": 0.0 })).unwrap();
        let set = compile_native_paths_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(1),
            &Default::default(),
            &Default::default(),
        )
        .unwrap();
        let graph = &set.paths[0];
        let mut source = AudioBlock::new(1, PROCESSING_QUANTUM_FRAMES).unwrap();
        source.channel_mut(0).unwrap().fill(0.5);
        let mut scratch =
            AudioBlock::new(graph.mixer_channels(), PROCESSING_QUANTUM_FRAMES).unwrap();
        let mut first = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
        let mut second = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
        graph
            .process(&[source], &mut scratch, &mut [&mut first, &mut second])
            .unwrap();
        // The node's first stage is its incoming edge's channel matrix.
        let telemetry = graph
            .processor_telemetry_for_node(&EntityId::new("voice"))
            .expect("compressor telemetry on a routed chain");
        assert!(telemetry.gain_reduction_db[0] > 10.0);
        assert!((telemetry.input_level_db[0] - 20.0 * 0.5_f32.log10()).abs() < 0.01);
        // The output peak includes the attack transient, so it is only bounded by the input.
        assert!(telemetry.output_level_db[0] <= telemetry.input_level_db[0] + 1.0e-3);
    }

    #[test]
    fn native_output_branch_meter_preserves_samples_and_reports_resettable_levels() {
        use audiorouter_domain::{EntityId, NodeKind};
        for channels in [1, 2] {
            let mut session = voice_and_game_session();
            session
                .nodes
                .retain(|node| !["cable-b", "game-eq", "speakers"].contains(&node.id.as_str()));
            session
                .edges
                .retain(|edge| !["game-in", "game-out"].contains(&edge.id.as_str()));
            for node in &mut session.nodes {
                if ["mic", "voice"].contains(&node.id.as_str()) {
                    for port in &mut node.ports {
                        port.channels = channels;
                    }
                }
            }
            let mut meter = session
                .nodes
                .iter()
                .find(|node| node.id.as_str() == "voice")
                .unwrap()
                .clone();
            meter.id = EntityId::new("meter");
            meter.kind = NodeKind::Meter;
            meter.parameters.clear();
            for port in &mut meter.ports {
                port.channels = 2;
            }
            session.nodes.push(meter);
            let identity = vec![1.0, 0.0, 0.0, 1.0];
            session.edges[0].matrix = if channels == 1 {
                vec![1.0]
            } else {
                identity.clone()
            };
            for edge in &mut session.edges[1..] {
                edge.matrix = if channels == 1 {
                    vec![1.0, 1.0]
                } else {
                    identity.clone()
                };
            }
            let mut monitor = session
                .edges
                .iter()
                .find(|edge| edge.destination_node.as_str() == "monitor")
                .unwrap()
                .clone();
            session
                .edges
                .iter_mut()
                .find(|edge| edge.destination_node.as_str() == "monitor")
                .unwrap()
                .destination_node = EntityId::new("meter");
            monitor.id = EntityId::new("meter-monitor");
            monitor.source_node = EntityId::new("meter");
            monitor.matrix = identity;
            session.edges.push(monitor);
            let set = compile_native_paths_with_plugins_and_audio(
                &session,
                RuntimeGeneration::new(1),
                &Default::default(),
                &Default::default(),
            )
            .expect(
                "native microphone -> common tool -> direct output + Meter -> monitor must prepare",
            );
            let graph = &set.paths[0];
            let frames = PROCESSING_QUANTUM_FRAMES;
            let mut source = AudioBlock::new(channels as usize, frames).unwrap();
            source.channel_mut(0).unwrap().fill(1.25);
            if channels == 2 {
                source.channel_mut(1).unwrap().fill(0.25);
            }
            let mut scratch = AudioBlock::new(graph.mixer_channels(), frames).unwrap();
            let mut direct = AudioBlock::new(2, frames).unwrap();
            let mut metered = AudioBlock::new(2, frames).unwrap();
            graph
                .process(&[source], &mut scratch, &mut [&mut direct, &mut metered])
                .unwrap();
            for channel in 0..2 {
                assert_eq!(direct.channel(channel), metered.channel(channel));
            }
            let id = EntityId::new("meter");
            assert_eq!(
                graph.meter_snapshot_for_node(&id).unwrap().observed_frames,
                frames as u64
            );
            assert!(graph.meter_snapshot_for_node(&id).unwrap().clipped_samples > 0);
            assert!(graph.reset_meter_for_node(&id));
            assert_eq!(
                graph.meter_snapshot_for_node(&id).unwrap().clipped_samples,
                0
            );
        }
    }

    fn pre_mixer_branch_session() -> audiorouter_domain::Session {
        use audiorouter_domain::{Edge, EntityId, NodeKind};
        let mut session = voice_and_game_session();
        session.nodes.retain(|node| node.id.as_str() != "cable-a");
        session
            .edges
            .retain(|edge| edge.id.as_str() != "voice-cable-a");
        let mut mixer = session
            .nodes
            .iter()
            .find(|node| node.id.as_str() == "voice")
            .unwrap()
            .clone();
        mixer.id = EntityId::new("mix");
        mixer.name = "Discord + Siege".into();
        mixer.kind = NodeKind::Mixer;
        mixer.parameters =
            serde_json::from_value(serde_json::json!({ "inputVolume:game-eq": 50.0 })).unwrap();
        session.nodes.push(mixer);
        session
            .edges
            .iter_mut()
            .find(|edge| edge.id.as_str() == "voice-monitor")
            .unwrap()
            .destination_node = EntityId::new("mix");
        for (id, source, destination) in [
            ("game-mix", "game-eq", "mix"),
            ("mix-monitor", "mix", "monitor"),
        ] {
            session.edges.push(Edge {
                id: EntityId::new(id),
                source_node: EntityId::new(source),
                source_port: "out".into(),
                destination_node: EntityId::new(destination),
                destination_port: "in".into(),
                matrix: vec![1.0, 0.0, 0.0, 1.0],
                enabled: true,
            });
        }
        session
    }

    #[test]
    fn pre_mixer_branch_survives_a_disabled_input_and_effect_bypass() {
        let mut session = pre_mixer_branch_session();
        session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "mic")
            .unwrap()
            .enabled = false;
        for bypass in [true, false, true] {
            session
                .nodes
                .iter_mut()
                .find(|node| node.id.as_str() == "game-eq")
                .unwrap()
                .bypass = bypass;
            let set = compile_native_paths_with_plugins_and_audio(
                &session,
                RuntimeGeneration::new(3),
                &Default::default(),
                &Default::default(),
            )
            .unwrap();
            assert_eq!(
                set.input_node_ids(),
                &[audiorouter_domain::EntityId::new("cable-b")]
            );
            let graph = &set.paths[0];
            let frames = PROCESSING_QUANTUM_FRAMES;
            let mut game = AudioBlock::new(2, frames).unwrap();
            game.channel_mut(0).unwrap().fill(0.8);
            game.channel_mut(1).unwrap().fill(0.4);
            let mut scratch = AudioBlock::new(2, frames).unwrap();
            let mut outputs = [
                AudioBlock::new(2, frames).unwrap(),
                AudioBlock::new(2, frames).unwrap(),
            ];
            graph
                .process(
                    &[game],
                    &mut scratch,
                    &mut outputs.iter_mut().collect::<Vec<_>>(),
                )
                .unwrap();
            let expected = if bypass { 0.8 } else { 0.4 };
            assert!((outputs[0].channel(0).unwrap()[0] - expected).abs() < 1e-5);
            assert!((outputs[1].channel(0).unwrap()[0] - expected * 0.5).abs() < 1e-5);
            // The Mixer reports the level of its mixed output.
            let mixer = graph
                .meter_snapshot_for_node(&audiorouter_domain::EntityId::new("mix"))
                .expect("Mixer level");
            assert!(
                (mixer.current_peak_db - 20.0 * (expected * 0.5_f32).log10()).abs() < 0.01,
                "{}",
                mixer.current_peak_db
            );
        }
    }

    #[test]
    fn pre_mixer_branch_keeps_processed_game_separate_from_discord_and_mixer_gain() {
        let generation = RuntimeGeneration::new(3);
        let frames = PROCESSING_QUANTUM_FRAMES;
        for mono in [false, true] {
            let mut session = pre_mixer_branch_session();
            if mono {
                session
                    .nodes
                    .iter_mut()
                    .find(|node| node.id.as_str() == "speakers")
                    .unwrap()
                    .ports[0]
                    .channels = 1;
                session
                    .edges
                    .iter_mut()
                    .find(|edge| edge.id.as_str() == "game-out")
                    .unwrap()
                    .matrix = vec![0.5, 0.5];
            }
            let set = compile_native_paths_with_plugins_and_audio(
                &session,
                generation,
                &Default::default(),
                &Default::default(),
            )
            .unwrap();
            assert_eq!(
                set.output_node_ids()
                    .iter()
                    .map(|id| id.as_str())
                    .collect::<Vec<_>>(),
                ["speakers", "monitor"]
            );
            let mut runtime = RealtimeMixerFanout::from_paths(set, 4, &[1, 2], frames).unwrap();
            let mixed = AudioBlockRing::new(4, 2, frames).unwrap();
            let direct = AudioBlockRing::new(4, if mono { 1 } else { 2 }, frames).unwrap();
            let mut discord = AudioBlock::new(1, frames).unwrap();
            discord.channel_mut(0).unwrap().fill(0.1);
            let mut game = AudioBlock::new(2, frames).unwrap();
            game.channel_mut(0).unwrap().fill(0.8);
            game.channel_mut(1).unwrap().fill(0.4);
            for muted in [false, true] {
                runtime.set_privacy_muted(muted);
                assert!(runtime.try_submit_input(0, generation, &discord).unwrap());
                assert!(runtime.try_submit_input(1, generation, &game).unwrap());
                assert_eq!(runtime.process_once(&[&direct, &mixed]).unwrap(), 2);
                let mixed_block = mixed.try_receive().unwrap();
                let direct_block = direct.try_receive().unwrap();
                let expected_mixed = if muted { [0.0, 0.0] } else { [0.3, 0.2] };
                for (channel, expected) in expected_mixed.iter().enumerate() {
                    assert!(mixed_block
                        .channel(channel)
                        .unwrap()
                        .iter()
                        .all(|value| (value - expected).abs() < 1e-5));
                }
                let direct_left = if muted {
                    0.0
                } else if mono {
                    0.3
                } else {
                    0.4
                };
                assert!(direct_block
                    .channel(0)
                    .unwrap()
                    .iter()
                    .all(|value| (value - direct_left).abs() < 1e-5));
                mixed.try_recycle(mixed_block).unwrap();
                direct.try_recycle(direct_block).unwrap();
                assert!(
                    mixed.try_receive().is_none() && direct.try_receive().is_none(),
                    "one block per branch"
                );
            }
        }
    }

    #[test]
    fn pre_mixer_eq_response_reaches_both_outputs_without_block_discontinuities() {
        let mut session = pre_mixer_branch_session();
        let eq = session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "game-eq")
            .unwrap();
        eq.kind = audiorouter_domain::NodeKind::ParametricEq;
        eq.parameters = serde_json::from_value(serde_json::json!({
            "band0Enabled": true, "band0Type": "peaking", "band0FrequencyHz": 997.0,
            "band0GainDb": 6.0, "band0Q": 1.0,
        }))
        .unwrap();
        let set = compile_native_paths_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(3),
            &Default::default(),
            &Default::default(),
        )
        .unwrap();
        let graph = &set.paths[0];
        let frames = PROCESSING_QUANTUM_FRAMES;
        let mut sources = [
            AudioBlock::new(1, frames).unwrap(),
            AudioBlock::new(2, frames).unwrap(),
        ];
        let mut scratch = AudioBlock::new(2, frames).unwrap();
        let mut mixed = AudioBlock::new(2, frames).unwrap();
        let mut direct = AudioBlock::new(2, frames).unwrap();
        let mut energy = 0.0_f64;
        let mut samples = 0;
        for quantum in 0..200 {
            for frame in 0..frames {
                let tone = 0.05
                    * (std::f32::consts::TAU * 997.0 * (quantum * frames + frame) as f32
                        / INTERNAL_SAMPLE_RATE_HZ as f32)
                        .sin();
                sources[0].channel_mut(0).unwrap()[frame] = 0.1;
                sources[1].channel_mut(0).unwrap()[frame] = tone;
                sources[1].channel_mut(1).unwrap()[frame] = tone;
            }
            graph
                .process(&sources, &mut scratch, &mut [&mut direct, &mut mixed])
                .unwrap();
            for frame in 0..frames {
                let signal = direct.channel(0).unwrap()[frame];
                assert!((mixed.channel(0).unwrap()[frame] - (0.1 + signal * 0.5)).abs() < 1e-6);
                if quantum > 50 {
                    let ideal = 0.05
                        * 10.0_f32.powf(6.0 / 20.0)
                        * (std::f32::consts::TAU * 997.0 * (quantum * frames + frame) as f32
                            / INTERNAL_SAMPLE_RATE_HZ as f32)
                            .sin();
                    assert!(
                        (signal - ideal).abs() < 1e-3,
                        "EQ output must remain sample-continuous across quanta"
                    );
                    energy += f64::from(signal).powi(2);
                    samples += 1;
                }
            }
        }
        let rms = (energy / f64::from(samples)).sqrt();
        assert!((rms - 0.05 * 10.0_f64.powf(6.0 / 20.0) / 2.0_f64.sqrt()).abs() < 1e-4);
    }

    #[test]
    fn pre_mixer_branch_reuses_one_stateful_tool_execution_and_never_replays_a_busy_buffer() {
        #[derive(Debug)]
        struct CountAndDouble(AtomicU64);
        impl RealtimePluginProcessor for CountAndDouble {
            fn process(&self, block: &mut AudioBlock) {
                self.0.fetch_add(1, Ordering::Relaxed);
                for channel in 0..block.channels() {
                    for value in block.channel_mut(channel).unwrap() {
                        *value *= 2.0;
                    }
                }
            }
        }
        let mut session = pre_mixer_branch_session();
        let tool = session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "game-eq")
            .unwrap();
        tool.kind = audiorouter_domain::NodeKind::Plugin;
        tool.parameters = serde_json::from_value(serde_json::json!({ "path": "fixture.dll", "format": "vst2", "classId": "default", "fingerprint": "0".repeat(64) })).unwrap();
        let processor = Arc::new(CountAndDouble(AtomicU64::new(0)));
        let plugins = [(
            tool.id.clone(),
            processor.clone() as Arc<dyn RealtimePluginProcessor>,
        )]
        .into_iter()
        .collect();
        let set = compile_native_paths_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(3),
            &plugins,
            &Default::default(),
        )
        .unwrap();
        let graph = &set.paths[0];
        let frames = PROCESSING_QUANTUM_FRAMES;
        let mut sources = [
            AudioBlock::new(1, frames).unwrap(),
            AudioBlock::new(2, frames).unwrap(),
        ];
        sources[0].channel_mut(0).unwrap().fill(0.1);
        sources[1].channel_mut(0).unwrap().fill(0.2);
        sources[1].channel_mut(1).unwrap().fill(0.2);
        let mut scratch = AudioBlock::new(2, frames).unwrap();
        let mut mixed = AudioBlock::new(2, frames).unwrap();
        let mut direct = AudioBlock::new(2, frames).unwrap();
        graph
            .process(&sources, &mut scratch, &mut [&mut direct, &mut mixed])
            .unwrap();
        assert_eq!(processor.0.load(Ordering::Relaxed), 1);
        assert!((direct.channel(0).unwrap()[0] - 0.4).abs() < 1e-6);
        assert!((mixed.channel(0).unwrap()[0] - 0.3).abs() < 1e-6);
        // The plugin chain scratch already borrowed by another invocation must be
        // silent rather than replaying the preceding quantum.
        graph.output_chains[1]
            .block
            .try_with(|_| {
                graph
                    .process(&sources, &mut scratch, &mut [&mut direct, &mut mixed])
                    .unwrap();
                assert!(direct
                    .channel(0)
                    .unwrap()
                    .iter()
                    .all(|sample| *sample == 0.0));
            })
            .unwrap();
        // The tool does not run for a chain whose scratch is busy.
        assert_eq!(processor.0.load(Ordering::Relaxed), 1);
        graph
            .process(&sources, &mut scratch, &mut [&mut direct, &mut mixed])
            .unwrap();
        assert_eq!(processor.0.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn direct_mono_bass_treble_path_shapes_tones_after_live_replacement() {
        use audiorouter_domain::{EntityId, NodeKind};
        let mut session = voice_and_game_session();
        session
            .edges
            .retain(|edge| edge.id.as_str() != "voice-cable-a");
        let tool = session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "voice")
            .unwrap();
        tool.kind = NodeKind::BassTreble;
        tool.parameters =
            serde_json::from_value(serde_json::json!({"bassDb": 0.0, "trebleDb": 0.0})).unwrap();
        let compile = |session: &audiorouter_domain::Session| {
            compile_native_paths_with_plugins_and_audio(
                session,
                RuntimeGeneration::new(3),
                &Default::default(),
                &Default::default(),
            )
            .unwrap()
        };
        let frames = PROCESSING_QUANTUM_FRAMES;
        let mut runtime =
            RealtimeMixerFanout::from_paths(compile(&session), 4, &[1, 2], frames).unwrap();
        let rings = (0..2)
            .map(|_| AudioBlockRing::new(4, 2, frames).unwrap())
            .collect::<Vec<_>>();
        let measure = |runtime: &mut RealtimeMixerFanout, frequency: f32| {
            let mut sum = 0.0_f64;
            let mut count = 0;
            for quantum in 0..400 {
                let mut mic = AudioBlock::new(1, frames).unwrap();
                for (index, sample) in mic.channel_mut(0).unwrap().iter_mut().enumerate() {
                    *sample = 0.05
                        * (std::f32::consts::TAU * frequency * (quantum * frames + index) as f32
                            / INTERNAL_SAMPLE_RATE_HZ as f32)
                            .sin();
                }
                assert!(runtime
                    .try_submit_input(0, RuntimeGeneration::new(3), &mic)
                    .unwrap());
                assert_eq!(
                    runtime
                        .process_once(&rings.iter().collect::<Vec<_>>())
                        .unwrap(),
                    1
                );
                let output = rings[0].try_receive().unwrap();
                assert_eq!(output.channel(0).unwrap(), output.channel(1).unwrap());
                if quantum > 100 {
                    for sample in output.channel(0).unwrap() {
                        sum += f64::from(*sample).powi(2);
                        count += 1;
                    }
                }
                rings[0].try_recycle(output).unwrap();
                assert!(rings[1].try_receive().is_none());
            }
            (sum / count as f64).sqrt()
        };
        for (parameter, frequency) in [("bassDb", 60.0), ("trebleDb", 10_000.0)] {
            let tool = session
                .nodes
                .iter_mut()
                .find(|node| node.id == EntityId::new("voice"))
                .unwrap();
            tool.parameters
                .insert("bassDb".into(), serde_json::json!(0));
            tool.parameters
                .insert("trebleDb".into(), serde_json::json!(0));
            runtime.replace_paths(compile(&session)).unwrap();
            let neutral = measure(&mut runtime, frequency);
            session
                .nodes
                .iter_mut()
                .find(|node| node.id.as_str() == "voice")
                .unwrap()
                .parameters
                .insert(parameter.into(), serde_json::json!(12));
            runtime.replace_paths(compile(&session)).unwrap();
            let boosted = measure(&mut runtime, frequency);
            session
                .nodes
                .iter_mut()
                .find(|node| node.id.as_str() == "voice")
                .unwrap()
                .parameters
                .insert(parameter.into(), serde_json::json!(-12));
            runtime.replace_paths(compile(&session)).unwrap();
            let cut = measure(&mut runtime, frequency);
            eprintln!(
                "{parameter} at {frequency} Hz: boost {:.2} dB, cut {:.2} dB",
                20.0 * (boosted / neutral).log10(),
                20.0 * (cut / neutral).log10()
            );
            assert!(boosted > neutral * 2.0 && cut < neutral * 0.5);
        }
    }

    #[test]
    fn detached_filter_chain_is_not_a_native_capture_source() {
        let mut session = voice_and_game_session();
        let filter = session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "voice")
            .unwrap();
        filter.kind = audiorouter_domain::NodeKind::SpectralGate;
        filter.parameters.clear();
        // Direct microphone monitoring; the formerly fed tool still connects
        // to another output, but has no input of its own.
        session
            .edges
            .iter_mut()
            .find(|edge| edge.id.as_str() == "mic-voice")
            .unwrap()
            .destination_node = audiorouter_domain::EntityId::new("monitor");
        session
            .edges
            .retain(|edge| edge.id.as_str() != "voice-monitor");
        let before = session.clone();
        let set = compile_native_paths_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(3),
            &Default::default(),
            &Default::default(),
        )
        .unwrap();
        assert_eq!(
            set.input_node_ids()
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>(),
            ["mic", "cable-b"]
        );
        assert_eq!(
            set.output_node_ids()
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>(),
            ["monitor", "speakers"]
        );
        assert_eq!(
            session, before,
            "runtime pruning must preserve saved configuration"
        );
        let mut runtime =
            RealtimeMixerFanout::from_paths(set, 4, &[1, 2], PROCESSING_QUANTUM_FRAMES).unwrap();
        let rings = (0..2)
            .map(|_| AudioBlockRing::new(4, 2, PROCESSING_QUANTUM_FRAMES).unwrap())
            .collect::<Vec<_>>();
        let mut mic = AudioBlock::new(1, PROCESSING_QUANTUM_FRAMES).unwrap();
        mic.channel_mut(0).unwrap().fill(0.25);
        assert!(runtime
            .try_submit_input(0, RuntimeGeneration::new(3), &mic)
            .unwrap());
        assert_eq!(
            runtime
                .process_once(&rings.iter().collect::<Vec<_>>())
                .unwrap(),
            1
        );
        let output = rings[0].try_receive().unwrap();
        assert!(output
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| (*sample - 0.25).abs() < 1e-6));
        assert!(rings[1].try_receive().is_none());
    }

    #[test]
    fn independent_paths_run_voice_and_game_in_one_session_without_crossfeed() {
        use audiorouter_domain::EntityId;
        let session = voice_and_game_session();
        let set = compile_native_paths_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(3),
            &std::collections::HashMap::new(),
            &std::collections::HashMap::new(),
        )
        .unwrap();
        let ids = |ids: &[EntityId]| {
            ids.iter()
                .map(EntityId::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(set.path_count(), 2);
        assert_eq!(ids(set.input_node_ids()), ["mic", "cable-b"]);
        assert_eq!(
            ids(set.output_node_ids()),
            ["cable-a", "monitor", "speakers"]
        );

        let frames = PROCESSING_QUANTUM_FRAMES;
        let mut fanout = RealtimeMixerFanout::from_paths(set, 4, &[1, 2], frames).unwrap();
        let rings = (0..3)
            .map(|_| AudioBlockRing::new(4, 2, frames).unwrap())
            .collect::<Vec<_>>();
        let destinations = rings.iter().collect::<Vec<_>>();
        let generation = RuntimeGeneration::new(3);

        // Only the microphone has audio: the voice path delivers to both of
        // its outputs, and the game path waits without blocking it.
        let mut mic = AudioBlock::new(1, frames).unwrap();
        mic.channel_mut(0).unwrap().fill(0.25);
        assert!(fanout.try_submit_input(0, generation, &mic).unwrap());
        assert_eq!(fanout.process_once(&destinations).unwrap(), 2);
        for ring in &rings[..2] {
            let block = ring.try_receive().expect("voice output");
            for channel in 0..2 {
                assert!(block
                    .channel(channel)
                    .unwrap()
                    .iter()
                    .all(|sample| (sample - 0.25).abs() < 1e-6));
            }
        }
        assert!(
            rings[2].try_receive().is_none(),
            "no voice reaches the game output"
        );

        // Only the game cable has audio: it reaches the speakers at -6 dB and
        // nothing reaches the voice cable or the monitor.
        let mut game = AudioBlock::new(2, frames).unwrap();
        game.channel_mut(0).unwrap().fill(0.8);
        game.channel_mut(1).unwrap().fill(0.8);
        assert!(fanout.try_submit_input(1, generation, &game).unwrap());
        assert_eq!(fanout.process_once(&destinations).unwrap(), 1);
        let speakers = rings[2].try_receive().expect("game output");
        assert!(speakers
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| (sample - 0.4).abs() < 1e-3));
        assert!(rings[0].try_receive().is_none() && rings[1].try_receive().is_none());

        // The session-wide privacy latch silences every path.
        fanout.set_privacy_muted(true);
        assert!(fanout.try_submit_input(0, generation, &mic).unwrap());
        assert_eq!(fanout.process_once(&destinations).unwrap(), 2);
        let muted = rings[0].try_receive().unwrap();
        assert!(muted
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0));
    }

    /// Independent paths run on their own device clocks. A tap on one path
    /// (a Recorder) must see that path's audio as one contiguous timeline,
    /// even when another path processes in passes where this one does not.
    /// The shared output timeline once leaked the other path's passes into
    /// the voice path's frame numbers, so every recorder failed within ms.
    #[test]
    fn a_path_tap_sees_contiguous_frames_while_another_path_runs_on_its_own_clock() {
        #[derive(Default)]
        struct FrameLog(std::sync::Mutex<Vec<(u64, usize)>>);
        impl AudioTap for FrameLog {
            fn on_processed_block(&self, start_frame: u64, block: &AudioBlock) {
                self.0.lock().unwrap().push((start_frame, block.frames()));
            }
        }
        let session = voice_and_game_session();
        let set = compile_native_paths_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(3),
            &std::collections::HashMap::new(),
            &std::collections::HashMap::new(),
        )
        .unwrap();
        let frames = PROCESSING_QUANTUM_FRAMES;
        let mut fanout = RealtimeMixerFanout::from_paths(set, 4, &[1, 2], frames).unwrap();
        let rings = (0..3)
            .map(|_| AudioBlockRing::new(4, 2, frames).unwrap())
            .collect::<Vec<_>>();
        let destinations = rings.iter().collect::<Vec<_>>();
        let voice_log = std::sync::Arc::new(FrameLog::default());
        let mut voice_taps = AudioTapSet::new();
        voice_taps.add_shared(voice_log.clone()).unwrap();
        let none = AudioTapSet::new();
        // Output 0 (cable-a) is on the voice path.
        let tap_sets = [&voice_taps, &none, &none];
        let generation = RuntimeGeneration::new(3);
        let mut mic = AudioBlock::new(1, frames).unwrap();
        mic.channel_mut(0).unwrap().fill(0.25);
        let mut game = AudioBlock::new(2, frames).unwrap();
        game.channel_mut(0).unwrap().fill(0.5);
        // The output timeline advances on every pass that delivers anything,
        // exactly as the Windows output fan-out drives it.
        let mut timeline = 0_u64;
        for pass in 0..40 {
            let voice_ready = pass % 3 != 2; // the game clock runs a little faster
            if voice_ready {
                assert!(fanout.try_submit_input(0, generation, &mic).unwrap());
            }
            assert!(fanout.try_submit_input(1, generation, &game).unwrap());
            let delivered = fanout
                .process_once_to_rings_with_tap_sets(timeline, &destinations, &tap_sets)
                .unwrap();
            if delivered != 0 {
                timeline += frames as u64;
            }
            for ring in &rings {
                while let Some(block) = ring.try_receive() {
                    let _ = ring.try_recycle(block);
                }
            }
        }
        let log = voice_log.0.lock().unwrap();
        assert!(log.len() > 20, "voice path processed: {}", log.len());
        for pair in log.windows(2) {
            assert_eq!(
                pair[1].0,
                pair[0].0 + pair[0].1 as u64,
                "voice tap frames jumped: {:?}",
                &log[..log.len().min(8)]
            );
        }
    }

    #[test]
    fn native_paths_pass_a_bypassed_plugin_dry_anywhere_in_the_chain() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        #[derive(Debug)]
        struct Doubler;
        impl RealtimePluginProcessor for Doubler {
            fn process(&self, block: &mut AudioBlock) {
                for channel in 0..block.channels() {
                    for sample in block.channel_mut(channel).unwrap() {
                        *sample *= 2.0;
                    }
                }
            }
        }
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 2,
        };
        let node = |id: &str, kind, bypass| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass,
            parameters: Default::default(),
            ports: match kind {
                NodeKind::PhysicalInput => vec![port("out", PortDirection::Output)],
                NodeKind::PhysicalOutput => vec![port("in", PortDirection::Input)],
                _ => vec![
                    port("in", PortDirection::Input),
                    port("out", PortDirection::Output),
                ],
            },
        };
        let ids = ["mic", "first", "second", "third", "out"];
        for bypassed in ["first", "second", "third"] {
            let session = Session {
                id: EntityId::new("chain"),
                name: "chain".into(),
                schema_version: 1,
                revision: 0,
                nodes: ids
                    .iter()
                    .map(|id| match *id {
                        "mic" => node(id, NodeKind::PhysicalInput, false),
                        "out" => node(id, NodeKind::PhysicalOutput, false),
                        _ => node(id, NodeKind::Plugin, *id == bypassed),
                    })
                    .collect(),
                edges: ids
                    .windows(2)
                    .map(|pair| Edge {
                        id: EntityId::new(format!("{}-{}", pair[0], pair[1])),
                        source_node: EntityId::new(pair[0]),
                        source_port: "out".into(),
                        destination_node: EntityId::new(pair[1]),
                        destination_port: "in".into(),
                        matrix: vec![1.0, 0.0, 0.0, 1.0],
                        enabled: true,
                    })
                    .collect(),
            };
            let plugins = ["first", "second", "third"]
                .into_iter()
                .map(|id| {
                    (
                        EntityId::new(id),
                        std::sync::Arc::new(Doubler) as std::sync::Arc<dyn RealtimePluginProcessor>,
                    )
                })
                .collect();
            let set = compile_native_paths_with_plugins_and_audio(
                &session,
                RuntimeGeneration::new(1),
                &plugins,
                &std::collections::HashMap::new(),
            )
            .unwrap_or_else(|error| panic!("bypassed {bypassed} rejected: {error:?}"));
            let frames = PROCESSING_QUANTUM_FRAMES;
            let mut fanout = RealtimeMixerFanout::from_paths(set, 4, &[2], frames).unwrap();
            let ring = AudioBlockRing::new(4, 2, frames).unwrap();
            let mut input = AudioBlock::new(2, frames).unwrap();
            input.channel_mut(0).unwrap().fill(0.1);
            input.channel_mut(1).unwrap().fill(0.1);
            let generation = fanout.generation();
            assert!(fanout.try_submit_input(0, generation, &input).unwrap());
            assert_eq!(fanout.process_once(&[&ring]).unwrap(), 1);
            let output = ring.try_receive().unwrap();
            // Two active doublers; the bypassed one passes audio unchanged.
            assert!(
                output
                    .channel(0)
                    .unwrap()
                    .iter()
                    .all(|sample| (sample - 0.4).abs() < 1e-6),
                "bypassed {bypassed}: {:?}",
                &output.channel(0).unwrap()[..4]
            );
        }
    }

    #[test]
    fn independent_paths_report_each_tools_timing_and_plugin_delay() {
        use audiorouter_domain::{EntityId, NodeKind};
        #[derive(Debug)]
        struct Pipelined;
        impl RealtimePluginProcessor for Pipelined {
            fn process(&self, _block: &mut AudioBlock) {}
            fn latency_samples(&self) -> u32 {
                256
            }
        }
        let mut session = voice_and_game_session();
        let voice = session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "voice")
            .unwrap();
        voice.kind = NodeKind::Plugin;
        voice.parameters = [
            ("path".into(), serde_json::json!("C:\\Plugins\\voice.dll")),
            ("format".into(), serde_json::json!("vst2")),
            (
                "fingerprint".into(),
                serde_json::json!(
                    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                ),
            ),
            ("classId".into(), serde_json::json!("default")),
        ]
        .into_iter()
        .collect();
        let plugins = std::iter::once((
            EntityId::new("voice"),
            std::sync::Arc::new(Pipelined) as std::sync::Arc<dyn RealtimePluginProcessor>,
        ))
        .collect();
        let set = compile_native_paths_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(1),
            &plugins,
            &std::collections::HashMap::new(),
        )
        .unwrap();
        let frames = PROCESSING_QUANTUM_FRAMES;
        let mut fanout = RealtimeMixerFanout::from_paths(set, 4, &[1, 2], frames).unwrap();
        let rings = (0..3)
            .map(|_| AudioBlockRing::new(4, 2, frames).unwrap())
            .collect::<Vec<_>>();
        let destinations = rings.iter().collect::<Vec<_>>();
        let mic = AudioBlock::new(1, frames).unwrap();
        for _ in 0..3 {
            assert!(fanout
                .try_submit_input(0, RuntimeGeneration::new(1), &mic)
                .unwrap());
            fanout.process_once(&destinations).unwrap();
            for ring in &rings[..2] {
                let _ = ring.try_receive();
            }
        }
        let voice = fanout
            .stage_timing_for_node(&EntityId::new("voice"))
            .expect("voice timing");
        assert_eq!(voice.processed_quanta, 3);
        assert_eq!(voice.plugin_latency_samples, Some(256));
        let game = fanout
            .stage_timing_for_node(&EntityId::new("game-eq"))
            .expect("game timing");
        assert_eq!(game.processed_quanta, 0, "the game path has not run");
        assert_eq!(game.plugin_latency_samples, None);
        assert!(fanout
            .stage_timing_for_node(&EntityId::new("mic"))
            .is_none());
    }

    #[test]
    fn independent_paths_recompile_in_place_and_reject_shape_changes() {
        let session = voice_and_game_session();
        let compile = |session: &audiorouter_domain::Session| {
            compile_native_paths_with_plugins_and_audio(
                session,
                RuntimeGeneration::new(1),
                &std::collections::HashMap::new(),
                &std::collections::HashMap::new(),
            )
            .unwrap()
        };
        let mut fanout = RealtimeMixerFanout::from_paths(
            compile(&session),
            4,
            &[1, 2],
            PROCESSING_QUANTUM_FRAMES,
        )
        .unwrap();
        let mut louder = session.clone();
        louder.nodes[5]
            .parameters
            .insert("gainDb".into(), serde_json::json!(3.0));
        fanout.replace_paths(compile(&louder)).unwrap();
        let mut rewired = session.clone();
        rewired
            .edges
            .retain(|edge| edge.id.as_str() != "voice-monitor");
        assert_eq!(
            fanout.replace_paths(compile(&rewired)),
            Err(MixerFanoutError::BranchCount)
        );
    }

    #[test]
    fn independent_paths_name_an_unsupported_path_and_ignore_unconnected_nodes() {
        use audiorouter_domain::EntityId;
        let mut session = voice_and_game_session();
        // An unconnected node takes part in no path.
        let mut spare = session.nodes[1].clone();
        spare.id = EntityId::new("spare");
        session.nodes.push(spare);
        let compile = |session: &audiorouter_domain::Session| {
            compile_native_paths_with_plugins_and_audio(
                session,
                RuntimeGeneration::new(1),
                &std::collections::HashMap::new(),
                &std::collections::HashMap::new(),
            )
        };
        assert_eq!(compile(&session).map(|set| set.path_count()).ok(), Some(2));
        // An output branch with an unprepared plugin is rejected by path name.
        let mut branched = session.clone();
        let mut fx = branched.nodes[1].clone();
        fx.id = EntityId::new("fx");
        fx.kind = audiorouter_domain::NodeKind::Plugin;
        fx.parameters = serde_json::from_value(serde_json::json!({ "path": "fixture.dll", "format": "vst2", "classId": "default", "fingerprint": "0".repeat(64) })).unwrap();
        branched.nodes.push(fx);
        let monitor_edge = branched
            .edges
            .iter_mut()
            .find(|edge| edge.id.as_str() == "voice-monitor")
            .unwrap();
        monitor_edge.destination_node = EntityId::new("fx");
        let mut fx_out = monitor_edge.clone();
        fx_out.id = EntityId::new("fx-monitor");
        fx_out.source_node = EntityId::new("fx");
        fx_out.destination_node = EntityId::new("monitor");
        branched.edges.push(fx_out);
        match compile(&branched) {
            Err(GraphCompileError::UnsupportedPath(path)) => {
                assert!(path.contains("path 1") && path.contains("mic"), "{path}")
            }
            other => panic!(
                "expected a named path error, got {:?}",
                other.map(|set| set.path_count())
            ),
        }
    }

    #[test]
    fn output_switch_routes_one_side_and_breaks_before_making_the_other_live() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 1,
        };
        let node = |id: &str, kind, ports: Vec<Port>, parameters: serde_json::Value| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: serde_json::from_value(parameters).unwrap(),
            ports,
        };
        let edge = |id: &str, source: &str, source_port: &str, destination: &str| Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source),
            source_port: source_port.into(),
            destination_node: EntityId::new(destination),
            destination_port: "in".into(),
            matrix: vec![1.0],
            enabled: true,
        };
        let session = |selected: &str| Session {
            id: EntityId::new("output-switch-test"),
            name: "Output Switch test".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![
                node(
                    "mic",
                    NodeKind::PhysicalInput,
                    vec![port("out", PortDirection::Output)],
                    serde_json::json!({}),
                ),
                node(
                    "switch",
                    NodeKind::OutputSwitch,
                    vec![
                        port("in", PortDirection::Input),
                        port("a", PortDirection::Output),
                        port("b", PortDirection::Output),
                    ],
                    serde_json::json!({ "selected": selected }),
                ),
                node(
                    "headphones",
                    NodeKind::PhysicalOutput,
                    vec![port("in", PortDirection::Input)],
                    serde_json::json!({}),
                ),
                node(
                    "obs",
                    NodeKind::PhysicalOutput,
                    vec![port("in", PortDirection::Input)],
                    serde_json::json!({}),
                ),
            ],
            edges: vec![
                edge("mic-switch", "mic", "out", "switch"),
                edge("switch-headphones", "switch", "a", "headphones"),
                edge("switch-obs", "switch", "b", "obs"),
            ],
        };
        let compile = |selected: &str| {
            compile_native_paths_with_plugins_and_audio(
                &session(selected),
                RuntimeGeneration::new(1),
                &Default::default(),
                &Default::default(),
            )
            .unwrap()
        };
        let frames = PROCESSING_QUANTUM_FRAMES;
        let on_a = compile("a");
        let graph_a = &on_a.paths()[0];
        let mut source = AudioBlock::new(1, frames).unwrap();
        source.channel_mut(0).unwrap().fill(0.5);
        let mut scratch = AudioBlock::new(graph_a.mixer_channels(), frames).unwrap();
        let mut headphones = AudioBlock::new(1, frames).unwrap();
        let mut obs = AudioBlock::new(1, frames).unwrap();
        let mut outputs = [&mut headphones, &mut obs];
        graph_a
            .process(&[source], &mut scratch, &mut outputs)
            .unwrap();
        assert!(headphones
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| (*sample - 0.5).abs() < 1e-6));
        assert!(obs
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| sample.abs() < 1e-6));

        let on_b = compile("b");
        let graph_b = &on_b.paths()[0];
        graph_b.output_switches[0]
            .position
            .store(0.0_f32.to_bits(), Ordering::Relaxed);
        let mut saw_b = false;
        for quantum in 0..8 {
            let mut source = AudioBlock::new(1, frames).unwrap();
            source.channel_mut(0).unwrap().fill(0.5);
            headphones.clear();
            obs.clear();
            let mut outputs = [&mut headphones, &mut obs];
            graph_b
                .process(&[source], &mut scratch, &mut outputs)
                .unwrap();
            let a = headphones.channel(0).unwrap();
            let b = obs.channel(0).unwrap();
            for (a, b) in a.iter().zip(b) {
                assert!(*a == 0.0 || *b == 0.0, "outputs overlapped: {a}, {b}");
            }
            if quantum == 0 {
                // The fade is linear and applied once (10 ms = 480 frames),
                // not squared by a second gate at the sink.
                let end = frames as f32 / 480.0;
                assert!(
                    (a[frames - 1] - 0.5 * (1.0 - end)).abs() < 1e-4,
                    "{}",
                    a[frames - 1]
                );
            }
            saw_b |= b.iter().any(|sample| *sample > 0.1);
            if saw_b {
                assert!(a.iter().all(|sample| sample.abs() < 1e-6));
            }
        }
        assert!(saw_b, "the selected B output did not become active");

        let mut disconnected = session("b");
        disconnected
            .edges
            .retain(|edge| edge.id.as_str() != "switch-obs");
        let no_fallback = compile_native_paths_with_plugins_and_audio(
            &disconnected,
            RuntimeGeneration::new(1),
            &Default::default(),
            &Default::default(),
        )
        .unwrap();
        let graph = &no_fallback.paths()[0];
        let mut source = AudioBlock::new(1, frames).unwrap();
        source.channel_mut(0).unwrap().fill(0.5);
        let mut scratch = AudioBlock::new(graph.mixer_channels(), frames).unwrap();
        let mut fallback = AudioBlock::new(1, frames).unwrap();
        graph
            .process(&[source], &mut scratch, &mut [&mut fallback])
            .unwrap();
        assert!(fallback
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| sample.abs() < 1e-6));
    }

    #[test]
    fn input_switch_passes_one_side_and_crossfades_after_a_live_switch() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 1,
        };
        let node = |id: &str, kind, ports: Vec<Port>, parameters: serde_json::Value| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: serde_json::from_value(parameters).unwrap(),
            ports,
        };
        let edge = |id: &str, source: &str, destination: &str, port: &str| Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source),
            source_port: "out".into(),
            destination_node: EntityId::new(destination),
            destination_port: port.into(),
            matrix: vec![1.0],
            enabled: true,
        };
        let session = |selected: &str| Session {
            id: EntityId::new("switch"),
            name: "switch".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![
                node(
                    "game",
                    NodeKind::PhysicalInput,
                    vec![port("out", PortDirection::Output)],
                    serde_json::json!({}),
                ),
                node(
                    "music",
                    NodeKind::PhysicalInput,
                    vec![port("out", PortDirection::Output)],
                    serde_json::json!({}),
                ),
                node(
                    "switch",
                    NodeKind::InputSwitch,
                    vec![
                        port("a", PortDirection::Input),
                        port("b", PortDirection::Input),
                        port("out", PortDirection::Output),
                    ],
                    serde_json::json!({ "selected": selected, "fade": "normal" }),
                ),
                node(
                    "speakers",
                    NodeKind::PhysicalOutput,
                    vec![port("in", PortDirection::Input)],
                    serde_json::json!({}),
                ),
            ],
            edges: vec![
                edge("game-a", "game", "switch", "a"),
                edge("music-b", "music", "switch", "b"),
                Edge {
                    destination_port: "in".into(),
                    ..edge("out", "switch", "speakers", "in")
                },
            ],
        };
        let frames = PROCESSING_QUANTUM_FRAMES;
        let run = |graph: &CompiledMixerFanoutGraph| {
            let mut game = AudioBlock::new(1, frames).unwrap();
            let mut music = AudioBlock::new(1, frames).unwrap();
            game.channel_mut(0).unwrap().fill(0.5);
            music.channel_mut(0).unwrap().fill(-0.25);
            let mut scratch = AudioBlock::new(1, frames).unwrap();
            let mut speakers = AudioBlock::new(1, frames).unwrap();
            graph
                .process(&[game, music], &mut scratch, &mut [&mut speakers])
                .unwrap();
            speakers.channel(0).unwrap()[frames - 1]
        };
        let on_a = compile_mixer_fanout_session(&session("a"), RuntimeGeneration::new(1)).unwrap();
        assert!((run(&on_a) - 0.5).abs() < 1e-6);

        // A live switch to B starts from A's position and fades over 0.5 s.
        let on_b = compile_mixer_fanout_session(&session("b"), RuntimeGeneration::new(1)).unwrap();
        on_b.input_switch
            .as_ref()
            .unwrap()
            .position
            .store(0.0_f32.to_bits(), Ordering::Relaxed);
        let first = run(&on_b);
        assert!(first > 0.45, "switch starts near A: {first}");
        let quanta_for_fade =
            (0.5 * INTERNAL_SAMPLE_RATE_HZ as f32 / frames as f32).ceil() as usize;
        let mut midpoint = None;
        for quantum in 1..quanta_for_fade {
            let value = run(&on_b);
            if quantum == quanta_for_fade / 2 {
                midpoint = Some(value);
            }
        }
        // Equal-power midpoint: both sides near cos(π/4).
        let expected_mid =
            0.5 * std::f32::consts::FRAC_1_SQRT_2 - 0.25 * std::f32::consts::FRAC_1_SQRT_2;
        assert!(
            (midpoint.unwrap() - expected_mid).abs() < 0.03,
            "midpoint {midpoint:?}"
        );
        assert!(
            (run(&on_b) + 0.25).abs() < 1e-6,
            "fully on B after the fade"
        );
    }

    #[test]
    fn pruning_drops_only_disabled_sources_nothing_feeds() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 2,
        };
        let node = |id: &str, kind, enabled, ports| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled,
            bypass: false,
            parameters: Default::default(),
            ports,
        };
        let edge = |id: &str, source: &str, destination: &str| Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source),
            source_port: "out".into(),
            destination_node: EntityId::new(destination),
            destination_port: "in".into(),
            matrix: vec![1.0, 0.0, 0.0, 1.0],
            enabled: true,
        };
        let session = Session {
            id: EntityId::new("desktop"),
            name: "desktop".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![
                node(
                    "mic",
                    NodeKind::PhysicalInput,
                    false,
                    vec![port("out", PortDirection::Output)],
                ),
                node(
                    "tone",
                    NodeKind::TestSignal,
                    false,
                    vec![port("out", PortDirection::Output)],
                ),
                node(
                    "app",
                    NodeKind::ApplicationCapture,
                    true,
                    vec![port("out", PortDirection::Output)],
                ),
                node(
                    "mixer",
                    NodeKind::Mixer,
                    true,
                    vec![
                        port("in", PortDirection::Input),
                        port("out", PortDirection::Output),
                    ],
                ),
                node(
                    "muted-gain",
                    NodeKind::Gain,
                    false,
                    vec![
                        port("in", PortDirection::Input),
                        port("out", PortDirection::Output),
                    ],
                ),
                node(
                    "speakers",
                    NodeKind::PhysicalOutput,
                    true,
                    vec![port("in", PortDirection::Input)],
                ),
            ],
            edges: vec![
                edge("mic-edge", "mic", "mixer"),
                edge("tone-edge", "tone", "mixer"),
                edge("app-edge", "app", "mixer"),
                edge("mix-edge", "mixer", "muted-gain"),
                edge("out-edge", "muted-gain", "speakers"),
            ],
        };
        let pruned = prune_inactive_upstream(&session);
        assert!(
            prune_unfed_upstream(&session)
                .nodes
                .iter()
                .any(|node| node.id.as_str() == "mic"),
            "an already opened disabled microphone needs its mute stage"
        );
        let ids = pruned
            .nodes
            .iter()
            .map(|node| node.id.as_str())
            .collect::<Vec<_>>();
        // The disabled gain is fed by live audio, so it stays as a dry bypass.
        assert_eq!(ids, ["app", "mixer", "muted-gain", "speakers"]);
        assert_eq!(pruned.edges.len(), 3);
        assert!(pruned
            .edges
            .iter()
            .all(|edge| edge.source_node.as_str() != "mic" && edge.source_node.as_str() != "tone"));

        let mut all_enabled = session.clone();
        all_enabled
            .nodes
            .iter_mut()
            .for_each(|node| node.enabled = true);
        assert!(matches!(
            prune_inactive_upstream(&all_enabled),
            std::borrow::Cow::Borrowed(_)
        ));
        let mut all_disabled = session.clone();
        all_disabled
            .nodes
            .iter_mut()
            .for_each(|node| node.enabled = false);
        assert_eq!(
            prune_inactive_upstream(&all_disabled).nodes.len(),
            session.nodes.len()
        );
    }

    #[test]
    fn compiler_and_runtime_execute_a_two_source_mixer_graph() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 1,
        };
        let node = |id: &str, kind, ports| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports,
        };
        let session = Session {
            id: EntityId::new("mixer-session"),
            name: "mixer".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![
                node(
                    "left",
                    NodeKind::Gain,
                    vec![port("out", PortDirection::Output)],
                ),
                node(
                    "right",
                    NodeKind::Gain,
                    vec![port("out", PortDirection::Output)],
                ),
                node(
                    "mixer",
                    NodeKind::Mixer,
                    vec![
                        port("in", PortDirection::Input),
                        port("out", PortDirection::Output),
                    ],
                ),
                node(
                    "output",
                    NodeKind::PhysicalOutput,
                    vec![port("in", PortDirection::Input)],
                ),
            ],
            edges: vec![
                Edge {
                    id: EntityId::new("left-edge"),
                    source_node: EntityId::new("left"),
                    source_port: "out".into(),
                    destination_node: EntityId::new("mixer"),
                    destination_port: "in".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
                Edge {
                    id: EntityId::new("right-edge"),
                    source_node: EntityId::new("right"),
                    source_port: "out".into(),
                    destination_node: EntityId::new("mixer"),
                    destination_port: "in".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
                Edge {
                    id: EntityId::new("output-edge"),
                    source_node: EntityId::new("mixer"),
                    source_port: "out".into(),
                    destination_node: EntityId::new("output"),
                    destination_port: "in".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
            ],
        };
        let graph = compile_mixer_session(&session, RuntimeGeneration::new(12)).unwrap();
        assert_eq!(graph.generation(), RuntimeGeneration::new(12));
        let mut left = AudioBlock::new(1, 4).unwrap();
        let mut right = AudioBlock::new(1, 4).unwrap();
        left.channel_mut(0).unwrap().fill(0.25);
        right.channel_mut(0).unwrap().fill(0.5);
        let mut scratch = AudioBlock::new(1, 4).unwrap();
        let mut output = AudioBlock::new(1, 4).unwrap();
        graph
            .process(&[left, right], &mut scratch, &mut output)
            .unwrap();
        assert_eq!(output.channel(0).unwrap(), &[0.75; 4]);

        // Per-input Mixer volume (GRAPH-04): left at 50 %, right unset (100 %).
        let mut volumes = session.clone();
        volumes
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "mixer")
            .unwrap()
            .parameters
            .insert("inputVolume:left".into(), serde_json::json!(50.0));
        let graph = compile_mixer_session(&volumes, RuntimeGeneration::new(14)).unwrap();
        let mut left = AudioBlock::new(1, 4).unwrap();
        let mut right = AudioBlock::new(1, 4).unwrap();
        left.channel_mut(0).unwrap().fill(0.25);
        right.channel_mut(0).unwrap().fill(0.5);
        graph
            .process(&[left, right], &mut scratch, &mut output)
            .unwrap();
        assert_eq!(output.channel(0).unwrap(), &[0.625; 4]);

        let mut unrelated = session.clone();
        unrelated.nodes.push(node(
            "unrelated-source",
            NodeKind::Gain,
            vec![port("out", PortDirection::Output)],
        ));
        unrelated.nodes.push(node(
            "unrelated-output",
            NodeKind::PhysicalOutput,
            vec![port("in", PortDirection::Input)],
        ));
        unrelated.edges.push(Edge {
            id: EntityId::new("unrelated-edge"),
            source_node: EntityId::new("unrelated-source"),
            source_port: "out".into(),
            destination_node: EntityId::new("unrelated-output"),
            destination_port: "in".into(),
            matrix: vec![1.0],
            enabled: true,
        });
        assert!(matches!(
            compile_mixer_session(&unrelated, RuntimeGeneration::new(13)),
            Err(GraphCompileError::UnsupportedTopology)
        ));

        let mut isolated = session.clone();
        isolated.nodes.push(node(
            "isolated",
            NodeKind::Gain,
            vec![port("out", PortDirection::Output)],
        ));
        assert!(matches!(
            compile_mixer_session(&isolated, RuntimeGeneration::new(14)),
            Err(GraphCompileError::UnsupportedTopology)
        ));
    }

    #[test]
    fn invalid_shapes_and_bounds_are_rejected_before_allocation() {
        assert!(matches!(
            AudioBlock::new(0, 128),
            Err(BlockError::InvalidChannels)
        ));
        assert!(matches!(
            AudioBlock::new(3, 128),
            Err(BlockError::InvalidChannels)
        ));
        assert!(matches!(
            AudioBlock::new(2, 0),
            Err(BlockError::InvalidFrameCount)
        ));
        assert!(matches!(
            AudioBlock::new(2, 129),
            Err(BlockError::InvalidFrameCount)
        ));
        let mut block = AudioBlock::new(1, 4).unwrap();
        let other = AudioBlock::new(2, 4).unwrap();
        assert_eq!(block.copy_from(&other), Err(BlockError::ShapeMismatch));
        assert_eq!(block.mix_from(&other, 1.0), Err(BlockError::ShapeMismatch));
    }

    #[test]
    fn bounded_audio_queue_is_nonblocking_and_explicit_when_full() {
        assert!(matches!(
            AudioBlockQueue::new(0),
            Err(QueueError::InvalidCapacity)
        ));
        let queue = AudioBlockQueue::new(1).unwrap();
        let first = AudioBlock::new(1, 2).unwrap();
        let second = AudioBlock::new(1, 2).unwrap();
        assert!(queue.is_empty());
        queue.try_push(first).unwrap();
        assert_eq!(queue.len(), 1);
        let returned = queue.try_push(second).unwrap_err();
        assert_eq!(returned.frames(), 2);
        assert_eq!(queue.overruns(), 1);
        assert!(queue.try_pop().is_some());
        assert!(queue.try_pop().is_none());
        assert_eq!(queue.underruns(), 1);
        queue.try_push(AudioBlock::new(1, 2).unwrap()).unwrap();
        assert_eq!(queue.drain(), 1);
        assert!(queue.is_empty());
        assert_eq!(queue.underruns(), 1);

        assert!(matches!(
            AudioBlockQueue::new_for_shape(1, 0, 128),
            Err(QueueError::InvalidShape)
        ));
        let shaped = AudioBlockQueue::new_for_shape(1, 1, 2).unwrap();
        assert!(shaped.try_push(AudioBlock::new(2, 2).unwrap()).is_err());
        assert_eq!(shaped.invalid_blocks(), 1);
    }

    #[test]
    fn audio_queue_constructors_reject_unbounded_capacity_before_allocation() {
        assert!(matches!(
            AudioBlockQueue::new(MAX_AUDIO_QUEUE_BLOCKS + 1),
            Err(QueueError::InvalidCapacity)
        ));
        assert!(matches!(
            AudioBlockQueue::new(usize::MAX),
            Err(QueueError::InvalidCapacity)
        ));
        assert!(matches!(
            AudioBlockQueue::new_for_shape(usize::MAX, 1, 128),
            Err(QueueError::InvalidCapacity)
        ));
        assert!(matches!(
            AudioBlockPool::new(usize::MAX, 1, 128),
            Err(QueueError::InvalidCapacity)
        ));
    }

    #[test]
    fn block_pool_preallocates_and_recycles_only_its_shape() {
        let pool = AudioBlockPool::new(2, 1, 2).unwrap();
        assert_eq!(pool.capacity(), 2);
        assert_eq!(pool.available(), 2);
        let block = pool.try_acquire().unwrap();
        let mut block = block;
        block.channel_mut(0).unwrap().fill(1.0);
        pool.try_release(block).unwrap();
        let block = pool.try_acquire().unwrap();
        assert_eq!(block.channel(0).unwrap(), &[0.0, 0.0]);
        pool.try_release(block).unwrap();
        assert_eq!(pool.available(), 2);
        assert!(pool.try_release(AudioBlock::new(2, 2).unwrap()).is_err());
        assert!(pool.try_acquire().is_some());
        assert!(pool.try_acquire().is_some());
        assert!(pool.try_acquire().is_none());
    }

    #[test]
    fn block_ring_transfers_and_recycles_without_losing_ownership() {
        let ring = AudioBlockRing::new(1, 1, 2).unwrap();
        let mut block = ring.try_acquire().unwrap();
        assert_eq!(ring.available(), 0);
        block.channel_mut(0).unwrap()[0] = 0.5;
        ring.try_submit(block).unwrap();
        assert_eq!(ring.ready(), 1);
        assert!(ring.try_acquire().is_none());

        let block = ring.try_receive().unwrap();
        assert_eq!(block.channel(0).unwrap()[0], 0.5);
        ring.try_recycle(block).unwrap();
        assert_eq!(ring.available(), 1);
        assert_eq!(ring.ready(), 0);
        assert!(ring.try_receive().is_none());
        assert_eq!(ring.underruns(), 1);
    }

    #[test]
    fn virtual_bus_bridge_set_keeps_slots_bounded_and_deactivates_removed_bridges() {
        let mut set = VirtualBusBridgeSet::new(2, 1, 2).unwrap();
        assert_eq!(set.capacity(), 2);
        let first_id = audiorouter_domain::EntityId::new("bus-z");
        let second_id = audiorouter_domain::EntityId::new("bus-a");
        assert!(set.get(&first_id).is_none());
        let first = set.ensure(first_id.clone()).unwrap();
        first.activate(1).unwrap();
        assert!(set.get(&first_id).unwrap().is_active());
        set.ensure(second_id.clone()).unwrap();
        assert!(matches!(
            set.ensure(audiorouter_domain::EntityId::new("bus-overflow")),
            Err(VirtualBusBridgeSetError::CapacityReached)
        ));
        set.remove(&first_id).unwrap();
        assert!(!first.is_active());
        assert!(set.get(&first_id).is_none());
        assert!(set.get(&second_id).is_some());
    }

    #[test]
    fn virtual_bus_bridge_is_silent_bounded_and_generation_safe() {
        let bridge = VirtualBusBridge::new(1, 1, 2).unwrap();
        let mut inactive = AudioBlock::new(1, 2).unwrap();
        inactive.channel_mut(0).unwrap().fill(1.0);
        assert!(bridge.submit_render(1, inactive).is_err());
        assert_eq!(bridge.process_once(), 0);
        let mut silent = AudioBlock::new(1, 2).unwrap();
        silent.channel_mut(0).unwrap().fill(1.0);
        assert!(!bridge.receive_capture_into(&mut silent).unwrap());
        assert_eq!(silent.channel(0).unwrap(), &[0.0, 0.0]);

        bridge.activate(1).unwrap();
        let mut input = AudioBlock::new(1, 2).unwrap();
        input.channel_mut(0).unwrap().copy_from_slice(&[0.25, 0.5]);
        bridge.submit_render(1, input).unwrap();
        assert_eq!(bridge.process_once(), 1);
        let mut output = AudioBlock::new(1, 2).unwrap();
        assert!(bridge.receive_capture_into(&mut output).unwrap());
        assert_eq!(output.generation(), 1);
        assert_eq!(output.channel(0).unwrap(), &[0.25, 0.5]);

        bridge
            .submit_render(1, AudioBlock::new(1, 2).unwrap())
            .unwrap();
        assert_eq!(bridge.process_once(), 1);
        let mut wrong_shape = AudioBlock::new(2, 2).unwrap();
        assert_eq!(
            bridge.receive_capture_into(&mut wrong_shape),
            Err(BlockError::ShapeMismatch)
        );
        assert!(bridge.try_receive_capture().is_none());
        assert_eq!(
            bridge.activate(1),
            Err(VirtualBusBridgeError::InvalidGeneration)
        );
        assert!(bridge.is_active());

        let stale = AudioBlock::new(1, 2).unwrap();
        assert!(bridge.submit_render(0, stale).is_err());
        bridge.deactivate();
        assert!(!bridge.is_active());
        assert!(!bridge.receive_capture_into(&mut output).unwrap());
        assert_eq!(output.channel(0).unwrap(), &[0.0, 0.0]);
        assert_eq!(bridge.generation(), 1);
        assert_eq!(bridge.dropped(), 0);
        assert_eq!(
            bridge.activate(1),
            Err(VirtualBusBridgeError::InvalidGeneration)
        );
    }

    #[test]
    fn processed_audio_tap_hands_off_to_virtual_bus_without_copying_owner() {
        let bridge = VirtualBusBridge::new(2, 1, 4).unwrap();
        bridge.activate(1).unwrap();
        let processor = RuntimeProcessor::default();
        processor.publish(RuntimeGraph::prepare(
            RuntimeGeneration::new(1),
            vec![ProcessingStage::Gain { linear: 2.0 }],
        ));
        let mut source = AudioBlock::new(1, 4).unwrap();
        source.channel_mut(0).unwrap().fill(0.25);
        assert_eq!(
            processor.process_with_tap(&mut source, 0, &bridge),
            Some(RuntimeGeneration::new(1))
        );
        assert_eq!(source.channel(0).unwrap(), &[0.5; 4]);
        assert_eq!(bridge.process_once(), 1);
        let mut captured = AudioBlock::new(1, 4).unwrap();
        assert!(bridge.receive_capture_into(&mut captured).unwrap());
        assert_eq!(captured.generation(), 1);
        assert_eq!(captured.channel(0).unwrap(), &[0.5; 4]);
    }

    #[test]
    fn virtual_bus_audio_tap_drops_when_inactive_or_full() {
        let bridge = VirtualBusBridge::new(1, 1, 2).unwrap();
        let source = AudioBlock::new(1, 2).unwrap();
        bridge.on_processed_block(0, &source);
        assert_eq!(bridge.dropped(), 0);
        bridge.activate(1).unwrap();
        bridge.on_processed_block(0, &source);
        bridge.on_processed_block(2, &source);
        assert_eq!(bridge.dropped(), 1);
    }

    #[test]
    fn virtual_bus_bridge_expires_stale_lease_and_clears_buffered_audio() {
        let bridge = VirtualBusBridge::new(2, 1, 2).unwrap();
        bridge.activate(1).unwrap();
        assert_eq!(bridge.renew_lease(1, 100), Ok(()));
        let mut input = AudioBlock::new(1, 2).unwrap();
        input.channel_mut(0).unwrap().fill(0.75);
        bridge.submit_render(1, input).unwrap();
        assert!(!bridge.expire_if_stale(1, 99));
        assert!(bridge.is_active());
        assert!(bridge.expire_if_stale(1, 100));
        assert!(!bridge.is_active());
        assert!(bridge.try_receive_capture().is_none());
        assert_eq!(
            bridge.renew_lease(1, 200),
            Err(VirtualBusBridgeError::InvalidGeneration)
        );
    }

    #[test]
    fn virtual_bus_bridge_set_expires_all_stale_leases_without_touching_active_ones() {
        let mut set = VirtualBusBridgeSet::new(2, 1, 2).unwrap();
        let stale_id = audiorouter_domain::EntityId::new("stale");
        let active_id = audiorouter_domain::EntityId::new("active");
        let stale = set.ensure(stale_id.clone()).unwrap();
        let active = set.ensure(active_id).unwrap();
        stale.activate(1).unwrap();
        stale.renew_lease(1, 10).unwrap();
        active.activate(1).unwrap();
        active.renew_lease(1, 20).unwrap();

        assert_eq!(set.expire_stale_lease_ids(10), vec![stale_id]);
        assert!(!stale.is_active());
        assert!(active.is_active());
        assert_eq!(set.expire_stale_leases(19), 0);
        assert!(active.is_active());
        assert_eq!(set.expire_stale_leases(20), 1);
        assert!(!active.is_active());
    }

    #[test]
    fn virtual_bus_bridge_drops_when_capture_has_no_free_block() {
        let bridge = VirtualBusBridge::new(1, 1, 2).unwrap();
        bridge.activate(1).unwrap();
        bridge
            .submit_render(1, AudioBlock::new(1, 2).unwrap())
            .unwrap();
        assert_eq!(bridge.process_once(), 1);
        bridge
            .submit_render(1, AudioBlock::new(1, 2).unwrap())
            .unwrap();
        assert_eq!(bridge.process_once(), 0);
        assert_eq!(bridge.dropped(), 1);
    }

    #[test]
    fn virtual_bus_bridge_fans_out_independent_copies() {
        let bridge = VirtualBusBridge::new(1, 1, 2).unwrap();
        let first = AudioBlockRing::new(1, 1, 2).unwrap();
        let second = AudioBlockRing::new(1, 1, 2).unwrap();
        bridge.activate(1).unwrap();
        let mut input = AudioBlock::new(1, 2).unwrap();
        input
            .channel_mut(0)
            .unwrap()
            .copy_from_slice(&[f32::NAN, f32::INFINITY]);
        bridge.submit_render(1, input).unwrap();
        assert_eq!(bridge.fanout_once(&[&first, &second]), 2);

        let first_block = first.try_receive().unwrap();
        let second_block = second.try_receive().unwrap();
        assert_eq!(first_block.channel(0).unwrap(), &[0.0, 0.0]);
        assert_eq!(second_block.channel(0).unwrap(), &[0.0, 0.0]);
        first.try_recycle(first_block).unwrap();
        second.try_recycle(second_block).unwrap();
    }

    #[test]
    fn virtual_bus_bridge_allows_only_one_concurrent_activation_generation() {
        use std::sync::{Arc, Barrier};
        let bridge = Arc::new(VirtualBusBridge::new(1, 1, 2).unwrap());
        let barrier = Arc::new(Barrier::new(4));
        let handles = (0..4)
            .map(|_| {
                let bridge = Arc::clone(&bridge);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    bridge.activate(1).is_ok()
                })
            })
            .collect::<Vec<_>>();
        let successes = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .filter(|success| *success)
            .count();
        assert_eq!(successes, 1);
        assert_eq!(bridge.generation(), 1);
        assert!(bridge.is_active());
    }

    #[test]
    fn virtual_bus_bridge_serializes_concurrent_replacement_drains() {
        use std::sync::{Arc, Barrier};
        let bridge = Arc::new(VirtualBusBridge::new(1, 1, 2).unwrap());
        bridge.activate(1).unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let handles = [2_u64, 3]
            .into_iter()
            .map(|generation| {
                let bridge = Arc::clone(&bridge);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    (generation, bridge.activate(generation).is_ok())
                })
            })
            .collect::<Vec<_>>();
        let results = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>();
        let successful_generation = results
            .iter()
            .filter_map(|(generation, success)| success.then_some(*generation))
            .max()
            .unwrap();
        assert_eq!(bridge.generation(), successful_generation);
        assert!(bridge.is_active());
    }

    #[test]
    fn block_ring_generation_filter_recycles_stale_blocks() {
        let ring = AudioBlockRing::new(1, 1, 2).unwrap();
        ring.try_submit(AudioBlock::new(1, 2).unwrap()).unwrap();
        assert!(ring.try_receive_generation(7).is_none());
        assert_eq!(ring.available(), 1);
        assert_eq!(ring.ready(), 0);
    }

    #[test]
    fn block_ring_returns_full_submission_to_caller() {
        let ring = AudioBlockRing::new(1, 1, 2).unwrap();
        let first = ring.try_acquire().unwrap();
        ring.try_submit(first).unwrap();
        let second = AudioBlock::new(1, 2).unwrap();
        assert!(ring.try_submit(second).is_err());
        assert_eq!(ring.overruns(), 1);
    }

    #[test]
    fn processor_moves_recycled_block_between_rings() {
        let input = AudioBlockRing::new(1, 1, 2).unwrap();
        let output = AudioBlockRing::new(1, 1, 2).unwrap();
        let mut block = input.try_acquire().unwrap();
        block.channel_mut(0).unwrap().fill(0.25);
        input.try_submit(block).unwrap();

        let processor = RuntimeProcessor::default();
        processor.publish(RuntimeGraph::prepare(
            RuntimeGeneration::new(9),
            vec![ProcessingStage::Gain { linear: 2.0 }],
        ));
        assert_eq!(
            processor.process_ring_once(&input, &output).unwrap(),
            Some(RuntimeGeneration::new(9))
        );
        let block = output.try_receive().unwrap();
        assert_eq!(block.channel(0).unwrap(), &[0.5, 0.5]);
        output.try_recycle(block).unwrap();
        assert_eq!(processor.metrics().xruns(), 0);
    }

    #[test]
    fn realtime_scheduler_owns_bounded_rings_and_processes_without_activation() {
        let scheduler = RealtimeScheduler::new(1, 1, 2).unwrap();
        scheduler.processor().publish(RuntimeGraph::prepare(
            RuntimeGeneration::new(21),
            vec![ProcessingStage::Gain { linear: 2.0 }],
        ));
        let mut input = scheduler.acquire_input().unwrap();
        input.channel_mut(0).unwrap().copy_from_slice(&[0.25, -0.5]);
        scheduler.submit_input(input).unwrap();
        assert_eq!(
            scheduler.process_once().unwrap(),
            Some(RuntimeGeneration::new(21))
        );
        let output = scheduler.receive_output().unwrap();
        assert_eq!(output.channel(0).unwrap(), &[0.5, -1.0]);
        assert_eq!(output.generation(), 21);
        scheduler.output().try_recycle(output).unwrap();
        let telemetry = scheduler.telemetry();
        assert_eq!(telemetry.input_overruns, 0);
        assert_eq!(telemetry.input_underruns, 0);
        assert_eq!(telemetry.output_overruns, 0);
        assert_eq!(telemetry.output_underruns, 0);
        assert_eq!(telemetry.processed_quanta, 1);
        assert_eq!(telemetry.repaired_samples, 0);
        assert_eq!(telemetry.xruns, 0);
        assert!(telemetry.processing_time_ns_total >= telemetry.processing_time_ns_max);
        assert_eq!(telemetry.processing_time_histogram.iter().sum::<u64>(), 1);
        assert_eq!(
            telemetry.active_generation,
            Some(RuntimeGeneration::new(21))
        );
        assert_eq!(scheduler.input().ready(), 0);
        assert_eq!(scheduler.output().ready(), 0);
        scheduler.deactivate();
        let mut silent = scheduler.acquire_input().unwrap();
        silent.channel_mut(0).unwrap().copy_from_slice(&[1.0, 1.0]);
        scheduler.submit_input(silent).unwrap();
        assert_eq!(scheduler.process_once().unwrap(), None);
        let muted = scheduler.receive_output().unwrap();
        assert_eq!(muted.channel(0).unwrap(), &[0.0, 0.0]);
        scheduler.output().try_recycle(muted).unwrap();
        assert_eq!(scheduler.telemetry().active_generation, None);
    }

    #[test]
    fn realtime_scheduler_records_deadline_lateness_without_affecting_processing() {
        let scheduler = RealtimeScheduler::new(1, 1, 2).unwrap();
        let generation = RuntimeGeneration::new(22);
        scheduler.processor().publish(RuntimeGraph::prepare(
            generation,
            vec![ProcessingStage::Gain { linear: 2.0 }],
        ));
        scheduler
            .submit_input(scheduler.acquire_input().unwrap())
            .unwrap();
        let deadline = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_millis(1))
            .unwrap();
        assert_eq!(
            scheduler.process_once_with_deadline(deadline).unwrap(),
            Some(generation)
        );
        let output = scheduler.receive_output_for_generation(generation).unwrap();
        assert_eq!(output.channel(0).unwrap(), &[0.0, 0.0]);
        scheduler.output().try_recycle(output).unwrap();
        let telemetry = scheduler.telemetry();
        assert_eq!(telemetry.processed_quanta, 1);
        assert_eq!(telemetry.deadline_misses, 1);
        assert!(telemetry.deadline_lateness_ns_total >= telemetry.deadline_lateness_ns_max);
        assert!(telemetry.deadline_lateness_ns_max > 0);
        assert_eq!(
            telemetry.deadline_lateness_histogram.iter().sum::<u64>(),
            telemetry.deadline_misses
        );
    }

    #[test]
    fn deadline_telemetry_does_not_count_an_exactly_on_time_completion() {
        let metrics = CallbackMetrics::default();
        metrics.record_deadline_lateness(std::time::Duration::ZERO);
        assert_eq!(metrics.deadline_misses(), 0);
        assert_eq!(metrics.deadline_lateness_ns_total(), 0);
        assert_eq!(metrics.deadline_lateness_ns_max(), 0);
        assert_eq!(metrics.deadline_lateness_histogram().iter().sum::<u64>(), 0);
    }

    #[test]
    fn histogram_percentile_returns_conservative_bucket_bounds() {
        let mut histogram = [0_u64; PROCESSING_TIME_BUCKET_COUNT];
        histogram[1] = 1;
        histogram[3] = 9;
        assert_eq!(histogram_upper_bound_ns(&histogram, 500_000), Some(8));
        assert_eq!(histogram_upper_bound_ns(&histogram, 999_000), Some(8));
        assert_eq!(histogram_upper_bound_ns(&histogram, 0), None);
        assert_eq!(
            histogram_upper_bound_ns(&histogram, PERCENTILE_SCALE + 1),
            None
        );
        assert_eq!(
            histogram_upper_bound_ns(&[0; PROCESSING_TIME_BUCKET_COUNT], 999_000),
            None
        );
    }

    #[test]
    fn histogram_percentile_saturates_counter_overflow() {
        let mut histogram = [0_u64; PROCESSING_TIME_BUCKET_COUNT];
        histogram[0] = u64::MAX;
        histogram[1] = 1;
        assert_eq!(
            histogram_upper_bound_ns(&histogram, PERCENTILE_SCALE),
            Some(0)
        );
    }

    #[test]
    fn histogram_percentile_can_be_below_a_rare_absolute_maximum() {
        let mut histogram = [0_u64; PROCESSING_TIME_BUCKET_COUNT];
        histogram[13] = 999;
        histogram[31] = 1;

        assert_eq!(
            histogram_upper_bound_ns(&histogram, 999_000),
            Some(1u64 << 13)
        );
        assert!(histogram_upper_bound_ns(&histogram, 999_000).unwrap() < (1u64 << 31));
    }

    #[test]
    fn realtime_scheduler_filters_outputs_from_replaced_generations() {
        let scheduler = RealtimeScheduler::new(1, 1, 2).unwrap();
        scheduler.processor().publish(RuntimeGraph::prepare(
            RuntimeGeneration::new(30),
            vec![ProcessingStage::Gain { linear: 1.0 }],
        ));
        scheduler
            .submit_input(scheduler.acquire_input().unwrap())
            .unwrap();
        scheduler.process_once().unwrap();
        assert!(scheduler
            .receive_output_for_generation(RuntimeGeneration::new(31))
            .is_none());
        assert_eq!(scheduler.output().available(), 1);
    }

    #[test]
    fn scheduler_publish_recycles_queued_generation_before_replacement() {
        let scheduler = RealtimeScheduler::new(2, 1, 2).unwrap();
        let first_generation = RuntimeGeneration::new(40);
        assert_eq!(
            scheduler.publish(RuntimeGraph::prepare(first_generation, Vec::new())),
            0
        );
        let first = scheduler.acquire_input().unwrap();
        scheduler.submit_input(first).unwrap();
        assert_eq!(scheduler.process_once().unwrap(), Some(first_generation));
        assert_eq!(scheduler.output().ready(), 1);
        assert_eq!(scheduler.output().available(), 1);

        let second_generation = RuntimeGeneration::new(41);
        assert_eq!(
            scheduler.publish(RuntimeGraph::prepare(second_generation, Vec::new())),
            1
        );
        assert_eq!(scheduler.output().ready(), 0);
        assert_eq!(scheduler.output().available(), 2);
        assert_eq!(scheduler.telemetry().output_underruns, 0);

        let second = scheduler.acquire_input().unwrap();
        scheduler.submit_input(second).unwrap();
        assert_eq!(scheduler.process_once().unwrap(), Some(second_generation));
        let output = scheduler
            .receive_output_for_generation(second_generation)
            .unwrap();
        assert_eq!(output.generation(), second_generation.value());
        scheduler.output().try_recycle(output).unwrap();
    }

    #[test]
    fn scheduler_lifecycle_discards_queued_input_across_generation_boundaries() {
        let scheduler = RealtimeScheduler::new(2, 1, 2).unwrap();
        let first_generation = RuntimeGeneration::new(50);
        scheduler
            .processor()
            .publish(RuntimeGraph::prepare(first_generation, Vec::new()));

        let queued = scheduler.acquire_input().unwrap();
        scheduler.submit_input(queued).unwrap();
        assert_eq!(scheduler.input().ready(), 1);
        assert_eq!(scheduler.input().available(), 1);

        let second_generation = RuntimeGeneration::new(51);
        assert_eq!(
            scheduler.publish(RuntimeGraph::prepare(second_generation, Vec::new())),
            1
        );
        assert_eq!(scheduler.input().ready(), 0);
        assert_eq!(scheduler.input().available(), scheduler.input().capacity());

        let queued_again = scheduler.acquire_input().unwrap();
        scheduler.submit_input(queued_again).unwrap();
        scheduler.deactivate();
        assert_eq!(scheduler.input().ready(), 0);
        assert_eq!(scheduler.output().ready(), 0);
        assert_eq!(scheduler.input().available(), scheduler.input().capacity());
        assert_eq!(
            scheduler.output().available(),
            scheduler.output().capacity()
        );
    }

    #[test]
    fn scheduler_reset_io_discards_queued_audio_without_deactivating_graph() {
        let scheduler = RealtimeScheduler::new(2, 1, 2).unwrap();
        let generation = RuntimeGeneration::new(52);
        scheduler
            .processor()
            .publish(RuntimeGraph::prepare(generation, Vec::new()));
        let input = scheduler.acquire_input().unwrap();
        scheduler.submit_input(input).unwrap();
        scheduler.process_once().unwrap();
        assert_eq!(scheduler.input().ready(), 0);
        assert_eq!(scheduler.output().ready(), 1);

        assert_eq!(scheduler.reset_io(), 1);
        assert_eq!(scheduler.output().ready(), 0);
        assert_eq!(
            scheduler.output().available(),
            scheduler.output().capacity()
        );
        assert_eq!(scheduler.telemetry().active_generation, Some(generation));
    }

    #[test]
    fn runtime_graph_reset_processing_state_discards_dsp_history() {
        let mut delay = audiorouter_dsp::DelayLine::new(1_000.0, 48_000.0, 1).unwrap();
        delay.set_delay_ms(10.0).unwrap();
        let graph = RuntimeGraph::prepare(
            RuntimeGeneration::new(53),
            vec![ProcessingStage::Delay {
                left: Box::new(RealtimeDsp::new(delay)),
                right: None,
            }],
        );
        let mut impulse = AudioBlock::new(1, 128).unwrap();
        impulse.channel_mut(0).unwrap()[0] = 1.0;
        graph.process(&mut impulse);
        assert!(graph.reset_processing_state());

        let mut after_reset = AudioBlock::new(1, 128).unwrap();
        graph.process(&mut after_reset);
        assert_eq!(after_reset.channel(0).unwrap(), &[0.0; 128]);
    }

    #[test]
    fn processor_recycles_input_when_output_pool_is_empty() {
        let input = AudioBlockRing::new(1, 1, 2).unwrap();
        let output = AudioBlockRing::new(1, 1, 2).unwrap();
        let held_output = output.try_acquire().unwrap();
        let block = input.try_acquire().unwrap();
        input.try_submit(block).unwrap();

        let processor = RuntimeProcessor::default();
        assert_eq!(processor.process_ring_once(&input, &output).unwrap(), None);
        assert_eq!(input.available(), 1);
        assert_eq!(output.ready(), 0);
        assert_eq!(processor.metrics().xruns(), 1);
        output.try_recycle(held_output).unwrap();
    }

    #[test]
    fn non_finite_samples_are_silenced_and_counted() {
        let mut block = AudioBlock::new(1, 4).unwrap();
        block
            .channel_mut(0)
            .unwrap()
            .copy_from_slice(&[1.0, f32::NAN, f32::INFINITY, -1.0]);
        assert!(!block.all_finite());
        assert_eq!(block.sanitize_non_finite(), 2);
        assert!(block.all_finite());
        assert_eq!(block.channel(0).unwrap(), &[1.0, 0.0, 0.0, -1.0]);
    }

    #[test]
    fn output_clamp_counts_overrange_samples_and_measures_peak() {
        let mut block = AudioBlock::new(1, 4).unwrap();
        block
            .channel_mut(0)
            .unwrap()
            .copy_from_slice(&[-2.0, 0.5, 1.5, f32::NAN]);
        assert_eq!(block.peak_abs(), 2.0);
        assert_eq!(block.clamp_unit(), 2);
        assert_eq!(block.channel(0).unwrap(), &[-1.0, 0.5, 1.0, 0.0]);
        assert_eq!(block.peak_abs(), 1.0);
    }

    #[test]
    fn meter_primitives_expose_channel_peak_and_rms() {
        let mut block = AudioBlock::new(2, 4).unwrap();
        block.channel_mut(0).unwrap().fill(0.5);
        block
            .channel_mut(1)
            .unwrap()
            .copy_from_slice(&[-1.0, 1.0, 0.0, 0.0]);
        assert_eq!(block.channel_peak_abs(0), Some(0.5));
        assert_eq!(block.channel_rms(0), Some(0.5));
        assert!((block.channel_rms(1).unwrap() - 0.70710677).abs() < 0.000001);
        assert!(block.rms() > 0.0);
        assert_eq!(block.channel_peak_abs(2), None);
    }

    #[test]
    fn rolling_rms_window_is_bounded_and_resettable() {
        assert!(matches!(
            RmsWindow::new(0),
            Err(MeterError::InvalidCapacity)
        ));
        assert!(matches!(
            RmsWindow::new(MAX_RMS_WINDOW_SAMPLES + 1),
            Err(MeterError::InvalidCapacity)
        ));
        let mut window = RmsWindow::new(2).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().copy_from_slice(&[1.0, 0.0]);
        window.push_block(&block);
        assert_eq!(window.len(), 2);
        assert!((window.rms() - 0.70710677).abs() < 0.000001);
        block.channel_mut(0).unwrap().fill(-1.0);
        window.push_block(&block);
        assert_eq!(window.len(), 2);
        assert_eq!(window.rms(), 1.0);
        window.reset();
        assert_eq!(window.len(), 0);
        assert_eq!(window.rms(), 0.0);
    }

    /// DSP-4: after signal and then a full window of exact zeros the running sum
    /// holds a rounding residue; a negative one made `rms()` NaN.
    #[test]
    fn rolling_rms_window_stays_finite_and_zero_after_signal_then_silence() {
        const WINDOW: usize = 14_400;
        for seed in 0..50_u64 {
            let mut state = seed.wrapping_mul(6_364_136_223_846_793_005) ^ 0x9E37_79B9_7F4A_7C15;
            let mut window = RmsWindow::new(WINDOW).unwrap();
            let mut block = AudioBlock::new(1, 128).unwrap();
            let mut frame = 0_usize;
            for _ in 0..(48_000 / 128) {
                for sample in block.channel_mut(0).unwrap() {
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    let noise = ((state >> 40) as f32 / (1_u64 << 24) as f32 - 0.5) * 0.2;
                    *sample = (frame as f32 * 0.0731 + seed as f32).sin() * 0.4 + noise;
                    frame += 1;
                }
                window.push_block(&block);
            }
            block.channel_mut(0).unwrap().fill(0.0);
            for _ in 0..(WINDOW / 128 + 1) {
                window.push_block(&block);
            }
            let rms = window.rms();
            assert!(rms.is_finite(), "seed {seed}: rms {rms}");
            assert_eq!(rms, 0.0, "seed {seed}");
        }
    }

    #[test]
    fn block_meter_separates_current_peak_from_hold_and_counts_channel_time() {
        let meter = BlockMeter::default();
        let mut loud = AudioBlock::new(2, 128).unwrap();
        loud.channel_mut(0).unwrap().fill(1.5);
        loud.channel_mut(1).unwrap().fill(0.5);
        meter.observe(&loud);
        let mut quiet = AudioBlock::new(2, 128).unwrap();
        quiet.channel_mut(0).unwrap().fill(0.1);
        meter.observe(&quiet);
        let s = meter.snapshot();
        assert!((s.current_peak_db + 20.0).abs() < 0.001);
        assert!(s.peak_db > 3.5);
        assert_eq!(s.channel_clipped_samples, [128, 0]);
        assert_eq!(s.observed_frames, 256);
        assert_eq!(
            128.0 / 48_000.0,
            s.channel_clipped_samples[0] as f64 / 48_000.0
        );
        meter.reset();
        assert_eq!(meter.snapshot().observed_frames, 0);
        assert_eq!(meter.snapshot().current_peak_db, -120.0);
    }

    #[test]
    fn block_meter_tracks_peak_and_clipping_until_reset() {
        assert_eq!(meter_db(f32::NAN), -120.0);
        assert_eq!(meter_db(f32::INFINITY), -120.0);
        let meter = BlockMeter::default();
        let mut block = AudioBlock::new(1, 3).unwrap();
        block
            .channel_mut(0)
            .unwrap()
            .copy_from_slice(&[0.5, -1.5, 0.25]);
        meter.observe(&block);
        assert_eq!(meter.peak_abs(), 1.5);
        assert_eq!(meter.clipped_samples(), 1);
        let snapshot = meter.snapshot();
        assert!((snapshot.peak_db - 3.521825).abs() < 0.00001);
        assert!(snapshot.rms_db.is_finite());
        meter.reset();
        assert_eq!(meter.peak_abs(), 0.0);
        assert_eq!(meter.clipped_samples(), 0);
        let reset = meter.snapshot();
        assert_eq!(reset.peak_db, -120.0);
        assert_eq!(reset.rms_db, -120.0);
        assert_eq!(reset.channel_peak_db, [-120.0, -120.0]);
        assert_eq!(reset.channel_rms_db, [-120.0, -120.0]);
    }

    #[test]
    fn block_meter_exposes_per_channel_peak_rms_and_clipping() {
        let meter = BlockMeter::default();
        let mut block = AudioBlock::new(2, 2).unwrap();
        block.channel_mut(0).unwrap().copy_from_slice(&[0.5, -0.5]);
        block.channel_mut(1).unwrap().copy_from_slice(&[2.0, -0.25]);
        meter.observe(&block);

        let snapshot = meter.snapshot();
        assert_eq!(snapshot.channel_peak_abs, [0.5, 2.0]);
        assert!((snapshot.channel_rms[0] - 0.5).abs() < f32::EPSILON);
        assert!((snapshot.channel_rms[1] - 1.4252192).abs() < 0.000001);
        assert!((snapshot.peak_db - 6.0206).abs() < 0.001);
        assert!(snapshot.rms_db.is_finite());
        assert!((snapshot.channel_peak_db[0] - (-6.0206)).abs() < 0.001);
        assert!((snapshot.channel_peak_db[1] - 6.0206).abs() < 0.001);
        assert!((snapshot.channel_rms_db[0] - (-6.0206)).abs() < 0.001);
        assert!((snapshot.channel_rms_db[1] - 3.0776).abs() < 0.001);
        assert_eq!(snapshot.channel_clipped_samples, [0, 1]);
        assert_eq!(snapshot.clipped_samples, 1);
    }

    #[test]
    fn non_finite_gain_is_safe_silence() {
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);
        block.apply_gain(f32::NAN);
        assert_eq!(block.channel(0).unwrap(), &[0.0, 0.0]);
    }

    #[test]
    fn explicit_channel_maps_cover_mono_stereo_conversion() {
        let mut mono = AudioBlock::new(1, 2).unwrap();
        mono.channel_mut(0).unwrap().copy_from_slice(&[0.25, -0.5]);
        let mut stereo = AudioBlock::new(2, 2).unwrap();
        stereo.map_from(&mono, &[1.0, 1.0]).unwrap();
        assert_eq!(stereo.channel(0).unwrap(), &[0.25, -0.5]);
        assert_eq!(stereo.channel(1).unwrap(), &[0.25, -0.5]);

        let mut downmix = AudioBlock::new(1, 2).unwrap();
        downmix.map_from(&stereo, &[0.5, 0.5]).unwrap();
        assert_eq!(downmix.channel(0).unwrap(), &[0.25, -0.5]);
    }

    #[test]
    fn mapped_mix_accumulates_without_overwriting_existing_audio() {
        let mut source = AudioBlock::new(1, 2).unwrap();
        source.channel_mut(0).unwrap().fill(0.5);
        let mut destination = AudioBlock::new(2, 2).unwrap();
        destination.channel_mut(0).unwrap().fill(0.25);
        destination.channel_mut(1).unwrap().fill(-0.25);
        destination.mix_mapped_from(&source, &[1.0, 1.0]).unwrap();
        assert_eq!(destination.channel(0).unwrap(), &[0.75; 2]);
        assert_eq!(destination.channel(1).unwrap(), &[0.25; 2]);
    }

    #[test]
    fn channel_map_rejects_wrong_matrix_shape() {
        let source = AudioBlock::new(2, 4).unwrap();
        let mut destination = AudioBlock::new(1, 4).unwrap();
        assert_eq!(
            destination.map_from(&source, &[1.0]),
            Err(BlockError::ShapeMismatch)
        );
    }

    #[test]
    fn linear_resampler_converts_rates_into_preallocated_output() {
        let mut source = AudioBlock::new(1, 4).unwrap();
        source
            .channel_mut(0)
            .unwrap()
            .copy_from_slice(&[0.0, 1.0, 2.0, 3.0]);
        let mut output = AudioBlock::new(1, 2).unwrap();
        output
            .resample_linear_from(&source, 48_000, 24_000)
            .unwrap();
        assert_eq!(output.channel(0).unwrap(), &[0.0, 2.0]);
        output.resample_linear_with_ratio(&source, 1.5).unwrap();
        assert_eq!(output.channel(0).unwrap(), &[0.0, 1.5]);
        assert!(matches!(
            output.resample_linear_from(&source, 0, 48_000),
            Err(BlockError::InvalidSampleRate)
        ));
        assert!(matches!(
            output.resample_linear_with_ratio(&source, 0.0),
            Err(BlockError::InvalidSampleRate)
        ));
    }

    #[test]
    fn linear_resampler_repairs_non_finite_source_samples() {
        let mut source = AudioBlock::new(1, 2).unwrap();
        source
            .channel_mut(0)
            .unwrap()
            .copy_from_slice(&[f32::NAN, f32::INFINITY]);
        let mut output = AudioBlock::new(1, 2).unwrap();

        output
            .resample_linear_from(&source, 48_000, 48_000)
            .unwrap();

        assert_eq!(output.channel(0).unwrap(), &[0.0, 0.0]);
        assert!(output.all_finite());
    }

    #[test]
    fn streaming_resampler_preserves_phase_across_source_blocks() {
        let mut resampler = StreamingResampler::new(1, 16).unwrap();
        let mut first = AudioBlock::new(1, 4).unwrap();
        first
            .channel_mut(0)
            .unwrap()
            .copy_from_slice(&[0.0, 1.0, 2.0, 3.0]);
        let mut second = AudioBlock::new(1, 4).unwrap();
        second
            .channel_mut(0)
            .unwrap()
            .copy_from_slice(&[4.0, 5.0, 6.0, 7.0]);
        let mut output = AudioBlock::new(1, 2).unwrap();
        assert_eq!(resampler.push(&first).unwrap(), 4);
        assert_eq!(resampler.process(&mut output, 0.5).unwrap(), 2);
        assert_eq!(output.channel(0).unwrap(), &[0.0, 0.5]);
        assert_eq!(resampler.push(&second).unwrap(), 4);
        assert_eq!(resampler.process(&mut output, 0.5).unwrap(), 2);
        assert_eq!(output.channel(0).unwrap(), &[1.0, 1.5]);
        assert_eq!(resampler.queued_frames(), 6);
    }

    #[test]
    fn streaming_resampler_reports_bounded_underflow_and_shape_errors() {
        let mut resampler = StreamingResampler::new(1, 4).unwrap();
        let source = AudioBlock::new(1, 2).unwrap();
        let mut output = AudioBlock::new(1, 2).unwrap();
        output.channel_mut(0).unwrap().fill(1.0);
        assert_eq!(resampler.push(&source).unwrap(), 2);
        assert_eq!(resampler.process(&mut output, 1.0).unwrap(), 0);
        assert_eq!(output.channel(0).unwrap(), &[0.0, 0.0]);
        assert_eq!(resampler.queued_frames(), 2);
        let oversized = AudioBlock::new(1, 3).unwrap();
        assert_eq!(resampler.push(&oversized).unwrap(), 0);
        assert_eq!(resampler.queued_frames(), 2);
        assert!(matches!(
            resampler.process(&mut output, f64::NAN),
            Err(BlockError::InvalidSampleRate)
        ));
        let stereo = AudioBlock::new(2, 2).unwrap();
        assert_eq!(resampler.push(&stereo), Err(BlockError::ShapeMismatch));
    }

    #[test]
    fn drift_controller_clamps_fifo_correction() {
        let mut controller = DriftController::new(48_000, 48_000, 128, 100.0).unwrap();
        controller.observe_queue(256);
        assert_eq!(controller.correction_ppm(), 100.0);
        assert!(controller.adjusted_ratio() > 1.0);
        controller.observe_queue(0);
        assert_eq!(controller.correction_ppm(), -100.0);
        assert!(matches!(
            DriftController::new(0, 48_000, 128, 100.0),
            Err(BlockError::InvalidSampleRate)
        ));
        assert!(matches!(
            DriftController::new(48_000, 48_000, 128, 1_000_000.0),
            Err(BlockError::InvalidDriftCorrection)
        ));
        assert!(matches!(
            DriftController::new(48_000, 48_000, 128, f64::NAN),
            Err(BlockError::InvalidDriftCorrection)
        ));
    }

    #[test]
    fn drift_controller_keeps_both_clock_mismatches_bounded_for_eight_hours() {
        const BLOCKS_IN_EIGHT_HOURS: usize = 4_050_000;
        for clock_error_ppm in [-100.0_f64, 100.0] {
            let mut controller = DriftController::new(48_000, 48_000, 128, 100.0).unwrap();
            let mut queue_frames = 128.0;
            let mut minimum = queue_frames;
            let mut maximum = queue_frames;
            for _ in 0..BLOCKS_IN_EIGHT_HOURS {
                let input_frames = 128.0 * (1.0 + clock_error_ppm / 1_000_000.0);
                let output_frames = 128.0 * controller.adjusted_ratio();
                queue_frames = (queue_frames + input_frames - output_frames).clamp(0.0, 512.0);
                controller.observe_queue(queue_frames.round() as usize);
                minimum = minimum.min(queue_frames);
                maximum = maximum.max(queue_frames);
                assert!(controller.correction_ppm().abs() <= 100.0);
            }
            assert!(
                minimum > 100.0,
                "FIFO underflowed for {clock_error_ppm} ppm"
            );
            assert!(maximum < 160.0, "FIFO drifted for {clock_error_ppm} ppm");
            assert!((controller.correction_ppm() - clock_error_ppm).abs() < 5.0);
        }
    }

    #[test]
    fn drift_controller_reset_discards_previous_stream_correction() {
        let mut controller = DriftController::new(48_000, 44_100, 128, 100.0).unwrap();
        controller.observe_queue(256);
        assert_ne!(controller.correction_ppm(), 0.0);
        controller.reset();
        assert_eq!(controller.correction_ppm(), 0.0);
        assert!((controller.adjusted_ratio() - (48_000.0 / 44_100.0)).abs() < f64::EPSILON);
    }

    #[test]
    fn drift_controller_target_can_be_centered_in_a_bounded_fifo() {
        let mut controller = DriftController::new(48_000, 44_100, 512, 100.0).unwrap();
        controller.observe_queue(512);
        assert_eq!(controller.correction_ppm(), 0.0);
        controller.observe_queue(1024);
        assert!(controller.correction_ppm() > 0.0);
        controller.observe_queue(0);
        assert!(controller.correction_ppm() < 0.0);
    }

    #[test]
    fn prepared_runtime_graph_processes_stages_in_order() {
        let graph = RuntimeGraph::prepare(
            RuntimeGeneration::new(7),
            vec![
                ProcessingStage::Gain { linear: 2.0 },
                ProcessingStage::Mute { muted: false },
                ProcessingStage::Gain { linear: 0.5 },
            ],
        );
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(0.75);
        assert_eq!(graph.process(&mut block), 0);
        assert_eq!(graph.generation().value(), 7);
        assert_eq!(block.channel(0).unwrap(), &[0.75, 0.75]);

        let mute = RuntimeGraph::prepare(
            RuntimeGeneration::new(8),
            vec![ProcessingStage::Mute { muted: true }],
        );
        assert_eq!(mute.process(&mut block), 0);
        assert_eq!(block.channel(0).unwrap(), &[0.0, 0.0]);
    }

    #[test]
    fn prepared_parametric_eq_processes_planar_channels_and_preserves_state() {
        let params = audiorouter_dsp::BiquadParams {
            kind: audiorouter_dsp::FilterKind::Peaking,
            frequency_hz: 1_000.0,
            q: 1.0,
            gain_db: 6.0,
            sample_rate: 48_000.0,
        };
        let stage = ProcessingStage::ParametricEq {
            left: Box::new(RealtimeDsp::new(
                audiorouter_dsp::ParametricEq::new(
                    std::array::from_fn(|index| (index == 0).then_some(params)),
                    1,
                )
                .unwrap(),
            )),
            right: None,
            spectrum: None,
        };
        let graph = RuntimeGraph::prepare(RuntimeGeneration::new(10), vec![stage]);
        let mut block = AudioBlock::new(1, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.25);
        let before = block.channel(0).unwrap().to_vec();
        graph.process(&mut block);
        assert!(block.all_finite());
        assert_ne!(block.channel(0).unwrap(), before.as_slice());
    }

    #[test]
    fn prepared_compressor_stage_reduces_sustained_level_and_stays_finite() {
        let processor = audiorouter_dsp::Compressor::new(
            audiorouter_dsp::CompressorParams {
                threshold_db: -18.0,
                ratio: 3.0,
                attack_ms: 10.0,
                release_ms: 150.0,
                knee_db: 0.0,
                makeup_db: 0.0,
                sample_rate: 48_000.0,
            },
            1,
        )
        .unwrap();
        let graph = RuntimeGraph::prepare(
            RuntimeGeneration::new(11),
            vec![ProcessingStage::Compressor {
                left: Box::new(RealtimeDsp::new(processor)),
                right: None,
            }],
        );
        let mut block = AudioBlock::new(1, 128).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);
        for _ in 0..64 {
            block.channel_mut(0).unwrap().fill(1.0);
            graph.process(&mut block);
        }
        assert!(block.all_finite());
        assert!(block
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| sample.abs() < 1.0));
        let telemetry = graph.processor_telemetry(0).unwrap();
        assert!(telemetry.gain_reduction_db[0] > 0.0);
        assert!(!telemetry.gate_open[0]);
        assert_eq!(graph.processor_telemetry(1), None);
    }

    #[test]
    fn prepared_gate_stage_exposes_state_and_reduction_without_waiting() {
        let gate = audiorouter_dsp::Gate::new(
            audiorouter_dsp::GateParams {
                threshold_db: -45.0,
                hysteresis_db: 3.0,
                ratio: 4.0,
                range_db: 60.0,
                attack_ms: 5.0,
                hold_ms: 0.0,
                release_ms: 150.0,
                sample_rate: 48_000.0,
            },
            1,
        )
        .unwrap();
        let graph = RuntimeGraph::prepare(
            RuntimeGeneration::new(12),
            vec![ProcessingStage::Gate {
                left: Box::new(RealtimeDsp::new(gate)),
                right: None,
            }],
        );
        let mut block = AudioBlock::new(1, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.001);
        graph.process(&mut block);
        let quiet = graph.processor_telemetry(0).unwrap();
        assert!(!quiet.gate_open[0]);
        assert!(quiet.gain_reduction_db[0] > 0.0);
        assert!(
            (quiet.input_level_db[0] + 60.0).abs() < 0.01,
            "input level is the block's -60 dBFS peak"
        );
        assert!(
            quiet.output_level_db[0] < quiet.input_level_db[0],
            "a closed gate lowers the output level"
        );

        block.channel_mut(0).unwrap().fill(1.0);
        graph.process(&mut block);
        let loud = graph.processor_telemetry(0).unwrap();
        assert!(loud.gate_open[0]);
        assert!(loud.input_level_db[0].abs() < 0.01);
    }

    #[test]
    fn prepared_graph_can_read_processor_telemetry_by_node_identity() {
        use audiorouter_domain::EntityId;
        let gate = audiorouter_dsp::Gate::new(
            audiorouter_dsp::GateParams {
                threshold_db: -45.0,
                hysteresis_db: 3.0,
                ratio: 4.0,
                range_db: 60.0,
                attack_ms: 5.0,
                hold_ms: 50.0,
                release_ms: 150.0,
                sample_rate: 48_000.0,
            },
            1,
        )
        .unwrap();
        let node_id = EntityId::new("voice-gate");
        let graph = RuntimeGraph::prepare_at_sample_rate_with_node_ids(
            RuntimeGeneration::new(15),
            vec![ProcessingStage::Gate {
                left: Box::new(RealtimeDsp::new(gate)),
                right: None,
            }],
            48_000,
            vec![node_id.clone()],
        );
        let mut block = AudioBlock::new(1, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.001);
        graph.process(&mut block);
        let telemetry = graph.processor_telemetry_for_node(&node_id).unwrap();
        assert!(!telemetry.gate_open[0]);
        assert!(telemetry.gain_reduction_db[0] > 0.0);
        assert_eq!(
            graph.processor_telemetry_for_node(&EntityId::new("missing")),
            None
        );
    }

    #[test]
    fn prepared_graph_can_read_meter_by_node_identity() {
        use audiorouter_domain::EntityId;
        let node_id = EntityId::new("output-meter");
        let graph = RuntimeGraph::prepare_at_sample_rate_with_node_ids(
            RuntimeGeneration::new(16),
            vec![ProcessingStage::Meter { index: 0 }],
            48_000,
            vec![node_id.clone()],
        );
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().copy_from_slice(&[0.5, -0.25]);
        graph.process(&mut block);
        let snapshot = graph.meter_snapshot_for_node(&node_id).unwrap();
        assert_eq!(snapshot.channel_peak_abs[0], 0.5);
        assert!(snapshot.channel_rms_db[0].is_finite());
        assert_eq!(
            graph.meter_snapshot_for_node(&EntityId::new("missing")),
            None
        );
    }

    #[test]
    fn test_signal_source_emits_bounded_tone_then_silence_and_resets() {
        let source = Arc::new(TestSignalSource::new(440.0, -18.0, 5.0, 48_000));
        let graph = RuntimeGraph::prepare(
            RuntimeGeneration::new(17),
            vec![ProcessingStage::TestSignal {
                source: Arc::clone(&source),
            }],
        );
        let mut block = AudioBlock::new(2, 128).unwrap();
        graph.process(&mut block);
        assert!(block
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0));
        source.play();
        graph.process(&mut block);
        assert!(block.all_finite());
        assert!(block
            .channel(0)
            .unwrap()
            .iter()
            .any(|sample| sample.abs() > 0.05));
        for _ in 0..3 {
            graph.process(&mut block);
        }
        assert!(block
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0));
        assert!(graph.reset_processing_state());
        graph.process(&mut block);
        assert!(block
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0));
        source.play();
        graph.process(&mut block);
        assert!(block
            .channel(0)
            .unwrap()
            .iter()
            .any(|sample| sample.abs() > 0.05));
    }

    #[test]
    fn realtime_dsp_ownership_is_nonblocking_under_contention() {
        let cell = RealtimeDsp::new(0_u32);
        let nested_attempt = cell
            .try_with(|state| {
                *state = 1;
                cell.try_with(|_| ()).is_none()
            })
            .expect("outer realtime ownership should succeed");
        assert!(nested_attempt);
        assert_eq!(cell.try_with(|state| *state), Some(1));
    }

    #[test]
    fn stereo_stateful_stage_silences_when_right_state_is_missing() {
        let processor = audiorouter_dsp::Compressor::new(
            audiorouter_dsp::CompressorParams {
                threshold_db: -18.0,
                ratio: 3.0,
                attack_ms: 10.0,
                release_ms: 150.0,
                knee_db: 0.0,
                makeup_db: 0.0,
                sample_rate: 48_000.0,
            },
            1,
        )
        .unwrap();
        let graph = RuntimeGraph::prepare(
            RuntimeGeneration::new(14),
            vec![ProcessingStage::Compressor {
                left: Box::new(RealtimeDsp::new(processor)),
                right: None,
            }],
        );
        let mut block = AudioBlock::new(2, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.5);
        block.channel_mut(1).unwrap().fill(-0.5);
        graph.process(&mut block);
        assert_eq!(block.channel(0).unwrap(), &[0.0; 128]);
        assert_eq!(block.channel(1).unwrap(), &[0.0; 128]);
    }

    #[test]
    fn prepared_graphic_eq_processes_planar_audio_and_stays_finite() {
        let stage = ProcessingStage::GraphicEq {
            left: Box::new(RealtimeDsp::new(
                audiorouter_dsp::GraphicEq::new(
                    [6.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                    48_000.0,
                    1,
                )
                .unwrap(),
            )),
            right: None,
        };
        let graph = RuntimeGraph::prepare(RuntimeGeneration::new(12), vec![stage]);
        let mut block = AudioBlock::new(1, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.25);
        let before = block.channel(0).unwrap().to_vec();
        graph.process(&mut block);
        assert!(block.all_finite());
        assert_ne!(block.channel(0).unwrap(), before.as_slice());
    }

    #[test]
    fn voice_chain_block_processor_bridges_planar_and_interleaved_storage() {
        let config = audiorouter_dsp::VoiceChainConfig {
            sample_rate: 48_000.0,
            version: 1,
            eq: None,
            gate: None,
            compressor: None,
            delay_max_ms: None,
            delay_ms: 0.0,
            limiter: audiorouter_dsp::LimiterParams {
                ceiling_db: -1.0,
                lookahead_ms: 0.0,
                release_ms: 100.0,
            },
        };
        let mut processor = VoiceChainBlockProcessor::new(config, 2, 4).unwrap();
        let mut block = AudioBlock::new(2, 4).unwrap();
        block.channel_mut(0).unwrap().fill(2.0);
        block.channel_mut(1).unwrap().fill(-2.0);
        processor.process(&mut block).unwrap();
        let ceiling = 10.0_f32.powf(-1.0 / 20.0);
        assert_eq!(block.channel(0).unwrap(), &[ceiling; 4]);
        assert_eq!(block.channel(1).unwrap(), &[-ceiling; 4]);
        assert!(processor
            .process(&mut AudioBlock::new(1, 4).unwrap())
            .is_err());
        processor.reset();
    }

    #[test]
    fn compiler_prepares_supported_processing_nodes() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Session};

        let session = Session {
            id: EntityId::new("session"),
            name: "processing-only".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: EntityId::new("mute"),
                kind: NodeKind::Mute,
                type_version: 1,
                name: "Mute".into(),
                enabled: true,
                bypass: false,
                parameters: Default::default(),
                ports: vec![],
            }],
            edges: vec![],
        };
        let graph = compile_session(&session, RuntimeGeneration::new(3)).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);
        graph.process(&mut block);
        assert_eq!(graph.generation().value(), 3);
        assert_eq!(block.channel(0).unwrap(), &[0.0; 2]);
    }

    #[test]
    fn restoration_and_tone_tools_compile_and_shape_known_signals() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Port, PortDirection, Session};

        let single = |kind, parameters: serde_json::Value| Session {
            id: EntityId::new("session"),
            name: "tool".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: EntityId::new("tool"),
                kind,
                type_version: 1,
                name: "tool".into(),
                enabled: true,
                bypass: false,
                parameters: serde_json::from_value(parameters).unwrap(),
                ports: vec![
                    Port {
                        name: "in".into(),
                        direction: PortDirection::Input,
                        channels: 1,
                    },
                    Port {
                        name: "out".into(),
                        direction: PortDirection::Output,
                        channels: 1,
                    },
                ],
            }],
            edges: vec![],
        };
        // Steady-state RMS of a sine after the tool, measured past warm-up.
        let rms_after = |session: &Session, frequency: f32| {
            let graph = compile_session(session, RuntimeGeneration::new(1)).unwrap();
            let mut sum = 0.0_f64;
            let mut count = 0;
            for quantum in 0..400 {
                let mut block = AudioBlock::new(1, 128).unwrap();
                for (offset, sample) in block.channel_mut(0).unwrap().iter_mut().enumerate() {
                    let frame = (quantum * 128 + offset) as f32;
                    *sample = 0.25 * (std::f32::consts::TAU * frequency * frame / 48_000.0).sin();
                }
                graph.process(&mut block);
                if quantum >= 200 {
                    for sample in block.channel(0).unwrap() {
                        sum += f64::from(*sample).powi(2);
                        count += 1;
                    }
                }
            }
            (sum / f64::from(count)).sqrt() as f32
        };
        let dry = 0.25 / 2.0_f32.sqrt();
        let hum = rms_after(
            &single(
                NodeKind::Dehum,
                serde_json::json!({ "frequencyHz": 60.0, "amountPercent": 100.0, "harmonics": 4 }),
            ),
            60.0,
        );
        assert!(hum < dry * 0.1, "60 Hz hum RMS {hum}");
        let speech = rms_after(
            &single(
                NodeKind::Dehum,
                serde_json::json!({ "frequencyHz": 60.0, "amountPercent": 100.0, "harmonics": 4 }),
            ),
            1_000.0,
        );
        assert!(
            (speech / dry - 1.0).abs() < 0.05,
            "1 kHz passes Dehum: {speech}"
        );
        let bass = rms_after(
            &single(
                NodeKind::BassTreble,
                serde_json::json!({ "bassDb": 12.0, "trebleDb": 0.0 }),
            ),
            60.0,
        );
        assert!(bass > dry * 3.0, "bass boost RMS {bass}");
        let voice_bass = rms_after(
            &single(NodeKind::BassTreble, serde_json::json!({ "bassDb": 12.0 })),
            200.0,
        );
        assert!(
            voice_bass > dry * 3.0,
            "bass must include voice warmth: {voice_bass}"
        );
        let treble = rms_after(
            &single(
                NodeKind::BassTreble,
                serde_json::json!({ "bassDb": 0.0, "trebleDb": -12.0 }),
            ),
            10_000.0,
        );
        assert!(treble < dry * 0.4, "treble cut RMS {treble}");
        let voice_treble = rms_after(
            &single(
                NodeKind::BassTreble,
                serde_json::json!({ "trebleDb": -12.0 }),
            ),
            4_000.0,
        );
        assert!(
            voice_treble < dry * 0.4,
            "treble must include voice presence: {voice_treble}"
        );
        let declick = rms_after(
            &single(
                NodeKind::Declick,
                serde_json::json!({ "thresholdPercent": 50.0 }),
            ),
            440.0,
        );
        assert!(
            (declick / dry - 1.0).abs() < 0.02,
            "Declick passes clean audio: {declick}"
        );
        assert_eq!(
            audiorouter_domain::node_registry()
                .iter()
                .find(|spec| spec.kind == NodeKind::Declick)
                .unwrap()
                .latency_samples as usize,
            audiorouter_dsp::restoration::DECLICK_LOOKAHEAD
        );
    }

    #[test]
    fn learning_denoise_exposes_its_noise_profile_by_node_identity() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Session};
        let denoise = |learning: bool| Session {
            id: EntityId::new("session"),
            name: "denoise".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: EntityId::new("denoise"),
                kind: NodeKind::Denoise,
                type_version: 1,
                name: "Denoise".into(),
                enabled: true,
                bypass: false,
                parameters: serde_json::from_value(serde_json::json!({ "learning": learning }))
                    .unwrap(),
                ports: vec![],
            }],
            edges: vec![],
        };
        let graph = compile_session(&denoise(true), RuntimeGeneration::new(1)).unwrap();
        let mut state = 1_u32;
        for _ in 0..100 {
            let mut block = AudioBlock::new(1, 128).unwrap();
            for sample in block.channel_mut(0).unwrap() {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *sample = 0.05 * ((state >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0);
            }
            graph.process(&mut block);
        }
        let profile = graph
            .noise_profile_for_node(&EntityId::new("denoise"))
            .unwrap();
        assert!(audiorouter_dsp::spectral::is_noise_profile(&profile));
        let applied = compile_session(&denoise(false), RuntimeGeneration::new(2)).unwrap();
        assert!(applied
            .noise_profile_for_node(&EntityId::new("denoise"))
            .is_none());
    }

    #[test]
    fn time_shift_buffer_survives_recompilation_and_obeys_transport() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Port, PortDirection, Session};
        let session = |seconds: u64| Session {
            id: EntityId::new("time-shift-session"),
            name: "time shift".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: EntityId::new("dvr"),
                kind: NodeKind::TimeShift,
                type_version: 1,
                name: "Time Shift".into(),
                enabled: true,
                bypass: false,
                parameters: serde_json::from_value(serde_json::json!({ "bufferSeconds": seconds }))
                    .unwrap(),
                ports: vec![Port {
                    name: "in".into(),
                    direction: PortDirection::Input,
                    channels: 1,
                }],
            }],
            edges: vec![],
        };
        let first = compile_session(&session(10), RuntimeGeneration::new(1)).unwrap();
        let state = time_shift_state("time-shift-session", "dvr")
            .expect("registered while a graph holds it");
        let mut block = AudioBlock::new(1, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.5);
        first.process(&mut block);
        assert_eq!(block.channel(0).unwrap()[127], 0.5, "live by default");
        // A live parameter change elsewhere recompiles; the buffer is reused.
        let second = compile_session(&session(10), RuntimeGeneration::new(2)).unwrap();
        assert!(Arc::ptr_eq(
            &state,
            &time_shift_state("time-shift-session", "dvr").unwrap()
        ));
        state.post(audiorouter_dsp::timeshift::TimeShiftCommand::Pause);
        let mut block = AudioBlock::new(1, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.5);
        second.process(&mut block);
        // The pause block fades the audio that was playing out to zero rather
        // than clicking (DSP-6); every later block is silent.
        let fade = block.channel(0).unwrap();
        assert!(fade[0] > 0.4 && fade[127] == 0.0, "pause fades out");
        assert!(fade.windows(2).all(|pair| pair[1] <= pair[0]));
        let mut block = AudioBlock::new(1, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.5);
        second.process(&mut block);
        assert!(
            block
                .channel(0)
                .unwrap()
                .iter()
                .all(|sample| *sample == 0.0),
            "paused"
        );
        assert!(state.status().paused);
        assert_eq!(state.status().capacity_seconds, 10.0);
        drop((first, second));
        drop(state);
        assert!(
            time_shift_state("time-shift-session", "dvr").is_none(),
            "freed with its graphs"
        );
    }

    #[test]
    fn time_shift_status_reads_published_state_while_dsp_is_busy() {
        let state = time_shift_state_for("status-session", "status-node", 1, 10);
        let input = vec![0.0_f32; 128];
        state
            .shift
            .try_with(|shift| {
                shift.begin_block(&state.transport, [Some(input.as_slice()), None]);
                shift.end_block(&state.transport);
            })
            .expect("first block records audio");
        state.post(audiorouter_dsp::timeshift::TimeShiftCommand::Pause);
        state
            .shift
            .try_with(|shift| {
                shift.begin_block(&state.transport, [Some(input.as_slice()), None]);
                shift.end_block(&state.transport);
            })
            .expect("pause applies and publishes");
        let status = state
            .shift
            .try_with(|_| state.status())
            .expect("the status read does not need the DSP gate");
        assert!(status.paused);
        assert!(status.buffered_seconds > 0.0);
        assert_eq!(status.capacity_seconds, 10.0);
    }

    #[test]
    fn compiler_applies_volume_percent_as_linear_gain() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Session};

        let volume = |percent: Option<f64>| {
            let mut parameters = std::collections::BTreeMap::new();
            if let Some(percent) = percent {
                parameters.insert("percent".to_owned(), serde_json::json!(percent));
            }
            Session {
                id: EntityId::new("session"),
                name: "volume".into(),
                schema_version: 1,
                revision: 1,
                nodes: vec![Node {
                    id: EntityId::new("volume"),
                    kind: NodeKind::Volume,
                    type_version: 1,
                    name: "Volume".into(),
                    enabled: true,
                    bypass: false,
                    parameters: parameters.into_iter().collect(),
                    ports: vec![],
                }],
                edges: vec![],
            }
        };
        for (percent, expected) in [
            (Some(50.0), 0.25_f32),
            (Some(110.0), 0.55),
            (Some(0.0), 0.0),
            (None, 0.5),
        ] {
            let graph = compile_session(&volume(percent), RuntimeGeneration::new(4)).unwrap();
            let mut block = AudioBlock::new(1, 2).unwrap();
            block.channel_mut(0).unwrap().fill(0.5);
            graph.process(&mut block);
            let actual = block.channel(0).unwrap()[0];
            assert!((actual - expected).abs() < 1e-6, "{percent:?}: {actual}");
        }
    }

    #[test]
    fn compiler_prepares_test_signal_and_destination_meter() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let session = Session {
            id: EntityId::new("session"),
            name: "test-signal-route".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![
                Node {
                    id: EntityId::new("signal"),
                    kind: NodeKind::TestSignal,
                    type_version: 1,
                    name: "Test Signal".into(),
                    enabled: true,
                    bypass: false,
                    parameters: [
                        ("frequencyHz".into(), serde_json::json!(440.0)),
                        ("levelDb".into(), serde_json::json!(-18.0)),
                        ("durationMs".into(), serde_json::json!(1000.0)),
                    ]
                    .into_iter()
                    .collect(),
                    ports: vec![Port {
                        name: "out".into(),
                        direction: PortDirection::Output,
                        channels: 2,
                    }],
                },
                Node {
                    id: EntityId::new("output"),
                    kind: NodeKind::PhysicalOutput,
                    type_version: 1,
                    name: "Output".into(),
                    enabled: true,
                    bypass: false,
                    parameters: Default::default(),
                    ports: vec![Port {
                        name: "in".into(),
                        direction: PortDirection::Input,
                        channels: 2,
                    }],
                },
            ],
            edges: vec![Edge {
                id: EntityId::new("signal-to-output"),
                source_node: EntityId::new("signal"),
                source_port: "out".into(),
                destination_node: EntityId::new("output"),
                destination_port: "in".into(),
                matrix: vec![1.0, 0.0, 0.0, 1.0],
                enabled: true,
            }],
        };
        let graph = compile_session(&session, RuntimeGeneration::new(18)).unwrap();
        let mut block = AudioBlock::new(2, 128).unwrap();
        graph
            .test_signal_source_for_node(&EntityId::new("signal"))
            .unwrap()
            .play();
        graph.process(&mut block);
        let meter = graph
            .meter_snapshot_for_node(&EntityId::new("output"))
            .unwrap();
        assert!(meter.peak_db.is_finite());
        assert!(meter.peak_db < 0.0);
        assert!(meter.channel_peak_abs.iter().any(|peak| *peak > 0.05));
        assert!(
            graph
                .meter_snapshot_for_node(&EntityId::new("signal"))
                .unwrap()
                .rms_db
                > -40.0
        );
    }

    #[test]
    fn compiler_mixes_test_signal_with_one_physical_capture() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let node = |id: &str, kind: NodeKind, ports: Vec<Port>| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: if id == "signal" {
                [
                    ("frequencyHz".into(), serde_json::json!(1_000.0)),
                    ("levelDb".into(), serde_json::json!(-20.0)),
                    ("durationMs".into(), serde_json::json!(100.0)),
                ]
                .into_iter()
                .collect()
            } else {
                Default::default()
            },
            ports,
        };
        let input = |name: &str| Port {
            name: name.into(),
            direction: PortDirection::Input,
            channels: 2,
        };
        let output = |name: &str| Port {
            name: name.into(),
            direction: PortDirection::Output,
            channels: 2,
        };
        let edge = |id: &str,
                    source: &str,
                    source_port: &str,
                    destination: &str,
                    destination_port: &str,
                    matrix: Vec<f32>| Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source),
            source_port: source_port.into(),
            destination_node: EntityId::new(destination),
            destination_port: destination_port.into(),
            matrix,
            enabled: true,
        };
        let session = Session {
            id: EntityId::new("session"),
            name: "capture-plus-signal".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![
                node("capture", NodeKind::PhysicalInput, vec![output("out")]),
                node("signal", NodeKind::TestSignal, vec![output("out")]),
                node("mixer", NodeKind::Mixer, vec![input("in"), output("out")]),
                node("speaker", NodeKind::PhysicalOutput, vec![input("in")]),
            ],
            edges: vec![
                edge(
                    "capture-mix",
                    "capture",
                    "out",
                    "mixer",
                    "in",
                    vec![1.0, 0.0, 0.0, 1.0],
                ),
                edge(
                    "signal-mix",
                    "signal",
                    "out",
                    "mixer",
                    "in",
                    vec![1.0, 0.0, 0.0, 1.0],
                ),
                edge(
                    "mix-speaker",
                    "mixer",
                    "out",
                    "speaker",
                    "in",
                    vec![0.5, 0.0, 0.0, 1.0],
                ),
            ],
        };
        let graph = compile_session(&session, RuntimeGeneration::new(19)).unwrap();
        let mut block = AudioBlock::new(2, 128).unwrap();
        graph
            .test_signal_source_for_node(&EntityId::new("signal"))
            .unwrap()
            .play();
        block.channel_mut(0).unwrap().fill(0.2);
        block.channel_mut(1).unwrap().fill(0.1);
        graph.process(&mut block);
        let tone = 0.1 * (std::f32::consts::TAU * 1_000.0 / 48_000.0).sin();
        assert!((block.channel(0).unwrap()[1] - (0.2 + tone) * 0.5).abs() < 0.0001);
        assert!((block.channel(1).unwrap()[1] - (0.1 + tone)).abs() < 0.0001);
        assert_eq!(graph.generation().value(), 19);
        assert!(
            graph
                .meter_snapshot_for_node(&EntityId::new("capture"))
                .unwrap()
                .rms_db
                > -20.0
        );
        assert!(
            graph
                .meter_snapshot_for_node(&EntityId::new("signal"))
                .unwrap()
                .rms_db
                > -35.0
        );
        assert!(
            graph
                .meter_snapshot_for_node(&EntityId::new("speaker"))
                .unwrap()
                .rms_db
                > -20.0
        );

        let mut extra_source = session.clone();
        extra_source
            .nodes
            .push(node("signal-2", NodeKind::TestSignal, vec![output("out")]));
        extra_source.edges.push(edge(
            "third-input",
            "signal-2",
            "out",
            "mixer",
            "in",
            vec![1.0, 0.0, 0.0, 1.0],
        ));
        assert!(matches!(
            compile_session(&extra_source, RuntimeGeneration::new(20)),
            Err(GraphCompileError::UnsupportedTopology)
        ));
    }

    #[test]
    fn compiler_accepts_recorder_node_as_a_runtime_sink_boundary() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Session};

        let session = Session {
            id: EntityId::new("session"),
            name: "recorder-boundary".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: EntityId::new("recorder"),
                kind: NodeKind::Recorder,
                type_version: 1,
                name: "Recorder".into(),
                enabled: true,
                bypass: false,
                parameters: Default::default(),
                ports: vec![],
            }],
            edges: vec![],
        };

        let graph = compile_session(&session, RuntimeGeneration::new(31)).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(0.75);
        graph.process(&mut block);
        assert_eq!(graph.generation().value(), 31);
        assert_eq!(block.channel(0).unwrap(), &[0.75; 2]);
    }

    #[test]
    fn compiler_marks_only_explicit_virtual_capture_sink_graphs() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Session};
        let session = Session {
            id: EntityId::new("session"),
            name: "virtual-capture-boundary".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: EntityId::new("sink"),
                kind: NodeKind::VirtualCaptureSink,
                type_version: 1,
                name: "Virtual capture sink".into(),
                enabled: true,
                bypass: false,
                parameters: serde_json::Map::from_iter([(
                    "busId".into(),
                    serde_json::json!("bus-main"),
                )]),
                ports: vec![],
            }],
            edges: vec![],
        };
        let graph = compile_session(&session, RuntimeGeneration::new(32)).unwrap();
        assert!(graph.has_virtual_capture_sink());
    }

    #[test]
    fn compiler_prepares_graphic_eq_node_from_declared_band_parameters() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Session};
        let mut parameters = serde_json::Map::new();
        parameters.insert("band0Db".into(), serde_json::json!(6.0));
        let session = Session {
            id: EntityId::new("graphic-eq-session"),
            name: "graphic-eq".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: EntityId::new("graphic-eq"),
                kind: NodeKind::GraphicEq,
                type_version: 1,
                name: "Graphic EQ".into(),
                enabled: true,
                bypass: false,
                parameters,
                ports: vec![],
            }],
            edges: vec![],
        };
        let graph = compile_session(&session, RuntimeGeneration::new(4)).unwrap();
        let mut block = AudioBlock::new(1, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.25);
        let before = block.channel(0).unwrap().to_vec();
        graph.process(&mut block);
        assert!(block.all_finite());
        assert_ne!(block.channel(0).unwrap(), before.as_slice());
    }

    #[test]
    fn compiler_initializes_stateful_builtins_for_requested_sample_rate() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Session};
        let mut parameters = serde_json::Map::new();
        parameters.insert("frequencyHz".into(), serde_json::json!(10_000.0));
        parameters.insert("q".into(), serde_json::json!(1.0));
        parameters.insert("gainDb".into(), serde_json::json!(12.0));
        let session = Session {
            id: EntityId::new("sample-rate-session"),
            name: "sample-rate-processing".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: EntityId::new("parametric-eq"),
                kind: NodeKind::ParametricEq,
                type_version: 1,
                name: "Parametric EQ".into(),
                enabled: true,
                bypass: false,
                parameters,
                ports: vec![],
            }],
            edges: vec![],
        };
        let graph_44 =
            compile_session_at_sample_rate(&session, RuntimeGeneration::new(44), 44_100).unwrap();
        let graph_48 = compile_session_at_sample_rate(
            &session,
            RuntimeGeneration::new(48),
            INTERNAL_SAMPLE_RATE_HZ,
        )
        .unwrap();
        assert_eq!(graph_44.sample_rate_hz(), 44_100);
        assert_eq!(graph_48.sample_rate_hz(), INTERNAL_SAMPLE_RATE_HZ);
        let mut block_44 = AudioBlock::new(1, 128).unwrap();
        let mut block_48 = AudioBlock::new(1, 128).unwrap();
        block_44.channel_mut(0).unwrap()[0] = 1.0;
        block_48.channel_mut(0).unwrap()[0] = 1.0;
        graph_44.process(&mut block_44);
        graph_48.process(&mut block_48);
        assert!(block_44.all_finite() && block_48.all_finite());
        assert_ne!(block_44.channel(0).unwrap(), block_48.channel(0).unwrap());
    }

    #[test]
    fn compiler_prepares_all_eight_parametric_eq_bands_and_filter_types() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Session};
        let mut parameters = serde_json::Map::new();
        let types = [
            "peaking",
            "lowShelf",
            "highShelf",
            "lowPass",
            "highPass",
            "notch",
            "bandPass",
            "allPass",
        ];
        for (index, kind) in types.into_iter().enumerate() {
            parameters.insert(format!("band{index}Enabled"), serde_json::json!(true));
            parameters.insert(format!("band{index}Type"), serde_json::json!(kind));
            parameters.insert(
                format!("band{index}FrequencyHz"),
                serde_json::json!(100.0 + index as f64 * 500.0),
            );
            parameters.insert(format!("band{index}Q"), serde_json::json!(1.0));
            parameters.insert(
                format!("band{index}GainDb"),
                serde_json::json!(if index == 0 { 6.0 } else { 0.0 }),
            );
        }
        let session = Session {
            id: EntityId::new("eight-band-session"),
            name: "eight-band-parametric-eq".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: EntityId::new("parametric-eq"),
                kind: NodeKind::ParametricEq,
                type_version: 1,
                name: "Parametric EQ".into(),
                enabled: true,
                bypass: false,
                parameters,
                ports: vec![],
            }],
            edges: vec![],
        };
        let graph =
            compile_session_at_sample_rate(&session, RuntimeGeneration::new(80), 48_000).unwrap();
        let mut block = AudioBlock::new(1, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.25);
        graph.process(&mut block);
        assert!(block.all_finite());
        assert_ne!(block.channel(0).unwrap(), &[0.25; 128]);
    }

    #[test]
    fn compiler_uses_one_stereo_detector_for_dynamics_nodes() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Port, PortDirection, Session};
        for kind in [NodeKind::Compressor, NodeKind::Gate] {
            let session = Session {
                id: EntityId::new(format!("stereo-{kind:?}")),
                name: "stereo dynamics".into(),
                schema_version: 1,
                revision: 1,
                nodes: vec![Node {
                    id: EntityId::new("dynamics"),
                    kind,
                    type_version: 1,
                    name: "Stereo dynamics".into(),
                    enabled: true,
                    bypass: false,
                    parameters: Default::default(),
                    ports: vec![Port {
                        name: "in".into(),
                        direction: PortDirection::Input,
                        channels: 2,
                    }],
                }],
                edges: vec![],
            };
            let graph = compile_session(&session, RuntimeGeneration::new(90)).unwrap();
            let mut block = AudioBlock::new(2, 128).unwrap();
            block.channel_mut(0).unwrap().fill(1.0);
            block.channel_mut(1).unwrap().fill(0.25);
            graph.process(&mut block);
            let left = block.channel(0).unwrap()[127];
            let right = block.channel(1).unwrap()[127];
            assert!(left.is_finite() && right.is_finite());
            assert!((left / right - 4.0).abs() < 1.0e-4);
        }
    }

    #[test]
    fn compiler_rejects_sample_rates_outside_the_bounded_graph_contract() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Session};
        let session = Session {
            id: EntityId::new("sample-rate-boundary"),
            name: "sample-rate-boundary".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: EntityId::new("gain"),
                kind: NodeKind::Gain,
                type_version: 1,
                name: "Gain".into(),
                enabled: true,
                bypass: false,
                parameters: Default::default(),
                ports: vec![],
            }],
            edges: vec![],
        };
        for sample_rate_hz in [MIN_GRAPH_SAMPLE_RATE_HZ - 1, MAX_GRAPH_SAMPLE_RATE_HZ + 1] {
            assert!(matches!(
                compile_session_at_sample_rate(
                    &session,
                    RuntimeGeneration::new(49),
                    sample_rate_hz
                ),
                Err(GraphCompileError::InvalidSampleRate)
            ));
        }
    }

    #[test]
    fn a_stereo_built_in_tool_in_a_mono_plugin_chain_runs_at_the_chain_width() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        #[derive(Debug)]
        struct Doubler;
        impl RealtimePluginProcessor for Doubler {
            fn process(&self, block: &mut AudioBlock) {
                block.apply_gain(2.0);
            }
        }
        let node = |id: &str, kind: NodeKind, ports: &[(&str, PortDirection, u8)]| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: if kind == NodeKind::Plugin {
                [
                    ("path".into(), serde_json::json!("C:\\Plugins\\reaeq.dll")),
                    ("format".into(), serde_json::json!("vst2")),
                    (
                        "fingerprint".into(),
                        serde_json::json!(
                            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                        ),
                    ),
                    ("classId".into(), serde_json::json!("default")),
                ]
                .into_iter()
                .collect()
            } else {
                Default::default()
            },
            ports: ports
                .iter()
                .map(|(name, direction, channels)| Port {
                    name: (*name).into(),
                    direction: *direction,
                    channels: *channels,
                })
                .collect(),
        };
        let edge = |id: &str, from: &str, to: &str, matrix: Vec<f32>| Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(from),
            source_port: "out".into(),
            destination_node: EntityId::new(to),
            destination_port: "in".into(),
            matrix,
            enabled: true,
        };
        use PortDirection::{Input, Output};
        // Patrick's voice path: mono microphone, a stereo FIR Filter Hz added
        // from the library, mono ReaPlugs, stereo outputs.
        let session = Session {
            id: EntityId::new("voice"),
            name: "Voice".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![
                node("mic", NodeKind::PhysicalInput, &[("out", Output, 1)]),
                node(
                    "gate-hz",
                    NodeKind::SpectralGate,
                    &[("in", Input, 2), ("out", Output, 2)],
                ),
                node(
                    "reaeq",
                    NodeKind::Plugin,
                    &[("in", Input, 1), ("out", Output, 1)],
                ),
                node("cable", NodeKind::PhysicalOutput, &[("in", Input, 2)]),
                node("monitor", NodeKind::PhysicalOutput, &[("in", Input, 2)]),
            ],
            edges: vec![
                edge("e1", "mic", "gate-hz", vec![1.0, 1.0]),
                edge("e2", "gate-hz", "reaeq", vec![0.5, 0.5]),
                edge("e3", "reaeq", "cable", vec![1.0, 1.0]),
                edge("e4", "reaeq", "monitor", vec![1.0, 1.0]),
            ],
        };
        let plugins: std::collections::HashMap<EntityId, Arc<dyn RealtimePluginProcessor>> = [(
            EntityId::new("reaeq"),
            Arc::new(Doubler) as Arc<dyn RealtimePluginProcessor>,
        )]
        .into_iter()
        .collect();
        let compiled = compile_native_paths_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(1),
            &plugins,
            &Default::default(),
        )
        .expect("the path compiles at the plugins' mono width");
        assert_eq!(compiled.input_node_ids(), [EntityId::new("mic")]);
        assert_eq!(compiled.output_node_ids().len(), 2);
        // Nothing to adapt: the session is used as is.
        let mono = Session {
            nodes: session
                .nodes
                .iter()
                .cloned()
                .map(|mut node| {
                    if node.kind == NodeKind::SpectralGate {
                        node.ports.iter_mut().for_each(|port| port.channels = 1);
                    }
                    node
                })
                .collect(),
            edges: vec![
                edge("e1", "mic", "gate-hz", vec![1.0]),
                edge("e2", "gate-hz", "reaeq", vec![1.0]),
                edge("e3", "reaeq", "cable", vec![1.0, 1.0]),
                edge("e4", "reaeq", "monitor", vec![1.0, 1.0]),
            ],
            ..session.clone()
        };
        assert!(matches!(
            harmonize_chain_widths(&mono),
            std::borrow::Cow::Borrowed(_)
        ));
        let adapted = harmonize_chain_widths(&session);
        let gate = adapted
            .nodes
            .iter()
            .find(|node| node.id.as_str() == "gate-hz")
            .unwrap();
        assert!(gate.ports.iter().all(|port| port.channels == 1));
        assert_eq!(adapted.edges[0].matrix, vec![1.0]);
        assert_eq!(adapted.edges[1].matrix, vec![1.0]);
        assert_eq!(
            adapted.edges[2].matrix,
            vec![1.0, 1.0],
            "outputs keep their mono-to-stereo copy"
        );
        assert!(audiorouter_domain::validate_session(&adapted).is_ok());

        // The owner's "PD200X Radio Voice" route (2026-11-12): stereo mic into
        // a one-input stereo Mixer, then a mono plugin, a stereo EQ and three
        // stereo outputs. It failed with "path 1 ... is not supported".
        let radio = Session {
            id: EntityId::new("radio"),
            name: "Radio".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![
                node("mic", NodeKind::PhysicalInput, &[("out", Output, 2)]),
                node(
                    "mixer",
                    NodeKind::Mixer,
                    &[("in", Input, 2), ("out", Output, 2)],
                ),
                node(
                    "reaeq",
                    NodeKind::Plugin,
                    &[("in", Input, 1), ("out", Output, 1)],
                ),
                node(
                    "eq",
                    NodeKind::ParametricEq,
                    &[("in", Input, 2), ("out", Output, 2)],
                ),
                node("cable", NodeKind::PhysicalOutput, &[("in", Input, 2)]),
                node("monitor", NodeKind::PhysicalOutput, &[("in", Input, 2)]),
                node(
                    "recorder",
                    NodeKind::Recorder,
                    &[("in", Input, 2), ("out", Output, 2)],
                ),
            ],
            edges: vec![
                edge("r1", "mic", "mixer", vec![1.0, 0.0, 0.0, 1.0]),
                edge("r2", "mixer", "reaeq", vec![0.5, 0.5]),
                edge("r3", "reaeq", "eq", vec![1.0, 1.0]),
                edge("r4", "eq", "cable", vec![1.0, 0.0, 0.0, 1.0]),
                edge("r5", "eq", "monitor", vec![1.0, 0.0, 0.0, 1.0]),
                edge("r6", "eq", "recorder", vec![1.0, 0.0, 0.0, 1.0]),
            ],
        };
        assert!(audiorouter_domain::validate_session(&radio).is_ok());
        let compiled = compile_native_paths_with_plugins_and_audio(
            &radio,
            RuntimeGeneration::new(2),
            &plugins,
            &Default::default(),
        )
        .expect("a mono plugin after a stereo Mixer compiles");
        assert_eq!(compiled.input_node_ids(), [EntityId::new("mic")]);
        assert_eq!(compiled.output_node_ids().len(), 3);
    }

    #[test]
    fn input_channel_mode_sends_one_interface_input_to_both_ears() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let node = |id: &str, kind, direction, mode: Option<&str>| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: mode
                .map(|mode| {
                    [("channelMode".to_string(), serde_json::json!(mode))]
                        .into_iter()
                        .collect()
                })
                .unwrap_or_default(),
            ports: vec![Port {
                name: "main".into(),
                direction,
                channels: 2,
            }],
        };
        let session = |mode: Option<&str>| Session {
            id: EntityId::new("interface"),
            name: "Stereo interface".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![
                node("mic", NodeKind::PhysicalInput, PortDirection::Output, mode),
                node(
                    "cable",
                    NodeKind::PhysicalOutput,
                    PortDirection::Input,
                    None,
                ),
            ],
            edges: vec![Edge {
                id: EntityId::new("e1"),
                source_node: EntityId::new("mic"),
                source_port: "main".into(),
                destination_node: EntityId::new("cable"),
                destination_port: "main".into(),
                matrix: vec![1.0, 0.0, 0.0, 1.0],
                enabled: true,
            }],
        };
        // A voice on input 1 only (left), as a stereo interface delivers it.
        let play = |mode: Option<&str>| {
            let graph = compile_session(&session(mode), RuntimeGeneration::new(1)).unwrap();
            let mut block = AudioBlock::new(2, 4).unwrap();
            block.channel_mut(0).unwrap().fill(0.8);
            block.channel_mut(1).unwrap().fill(0.2);
            graph.process(&mut block);
            (block.channel(0).unwrap()[3], block.channel(1).unwrap()[3])
        };
        assert_eq!(play(None), (0.8, 0.2), "absent keeps stereo");
        assert_eq!(play(Some("stereo")), (0.8, 0.2));
        assert_eq!(play(Some("mono")), (0.5, 0.5));
        assert_eq!(play(Some("left")), (0.8, 0.8));
        assert_eq!(play(Some("right")), (0.2, 0.2));

        // Only the compiled copy changes; stereo needs no copy.
        assert!(matches!(
            fold_input_channel_modes(&session(Some("stereo"))),
            std::borrow::Cow::Borrowed(_)
        ));
        let left = session(Some("left"));
        let folded = fold_input_channel_modes(&left);
        assert_eq!(folded.edges[0].matrix, vec![1.0, 0.0, 1.0, 0.0]);
        assert!(audiorouter_domain::validate_session(&folded).is_ok());
        // Surround rendered to two ears is never folded.
        let mut spatial = session(Some("mono"));
        spatial.nodes[0]
            .parameters
            .insert("spatialMode".into(), serde_json::json!("headphones"));
        assert!(matches!(
            fold_input_channel_modes(&spatial),
            std::borrow::Cow::Borrowed(_)
        ));
        // The multi-path worker compiles the same route.
        assert!(compile_native_paths_with_plugins_and_audio(
            &session(Some("left")),
            RuntimeGeneration::new(1),
            &Default::default(),
            &Default::default()
        )
        .is_ok());
    }

    #[test]
    fn compiler_rejects_an_enabled_unbound_plugin_placeholder() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        #[derive(Debug)]
        struct Doubler;
        impl RealtimePluginProcessor for Doubler {
            fn process(&self, block: &mut AudioBlock) {
                block.apply_gain(2.0);
            }
        }
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 1,
        };
        let plugin = Node {
            id: EntityId::new("plugin"),
            kind: NodeKind::Plugin,
            type_version: 1,
            name: "Missing effect".into(),
            enabled: true,
            bypass: false,
            parameters: [
                ("path".into(), serde_json::json!("C:\\Plugins\\effect.dll")),
                ("format".into(), serde_json::json!("vst2")),
                (
                    "fingerprint".into(),
                    serde_json::json!(
                        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                    ),
                ),
                ("classId".into(), serde_json::json!("effect-class")),
            ]
            .into_iter()
            .collect(),
            ports: vec![
                port("in", PortDirection::Input),
                port("out", PortDirection::Output),
            ],
        };
        let source = Node {
            id: EntityId::new("source"),
            kind: NodeKind::PhysicalInput,
            type_version: 1,
            name: "Source".into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![port("main", PortDirection::Output)],
        };
        let sink = Node {
            id: EntityId::new("sink"),
            kind: NodeKind::PhysicalOutput,
            type_version: 1,
            name: "Sink".into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![port("main", PortDirection::Input)],
        };
        let edge = |id: &str,
                    source_node: &str,
                    source_port: &str,
                    destination_node: &str,
                    destination_port: &str| Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source_node),
            source_port: source_port.into(),
            destination_node: EntityId::new(destination_node),
            destination_port: destination_port.into(),
            matrix: vec![1.0],
            enabled: true,
        };
        let session = Session {
            id: EntityId::new("plugin-placeholder"),
            name: "plugin-placeholder".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![source, plugin, sink],
            edges: vec![
                edge("source-plugin", "source", "main", "plugin", "in"),
                edge("plugin-sink", "plugin", "out", "sink", "main"),
            ],
        };
        assert!(matches!(
            compile_session(&session, RuntimeGeneration::new(50)),
            Err(GraphCompileError::UnsupportedTopology)
        ));

        let plugins = std::collections::HashMap::from([(
            EntityId::new("plugin"),
            std::sync::Arc::new(Doubler) as std::sync::Arc<dyn RealtimePluginProcessor>,
        )]);
        let graph = compile_session_at_sample_rate_with_plugins(
            &session,
            RuntimeGeneration::new(51),
            INTERNAL_SAMPLE_RATE_HZ,
            &plugins,
        )
        .unwrap();
        let mut block = AudioBlock::new(1, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.25);
        graph.process(&mut block);
        assert_eq!(block.channel(0).unwrap(), &[0.5; 128]);
    }

    #[test]
    fn plugin_health_for_node_reads_the_bound_worker_and_is_none_elsewhere() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        #[derive(Debug)]
        struct QuarantinedDoubler;
        impl RealtimePluginProcessor for QuarantinedDoubler {
            fn process(&self, block: &mut AudioBlock) {
                block.apply_gain(2.0);
            }
            fn health(&self) -> PluginWorkerHealth {
                PluginWorkerHealth {
                    state: PluginWorkerState::Quarantined,
                    failure_count: 3,
                    worker_id: 0,
                }
            }
        }
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 1,
        };
        let plugin = Node {
            id: EntityId::new("plugin"),
            kind: NodeKind::Plugin,
            type_version: 1,
            name: "Flaky effect".into(),
            enabled: true,
            bypass: false,
            parameters: [
                ("path".into(), serde_json::json!("C:\\Plugins\\effect.dll")),
                ("format".into(), serde_json::json!("vst2")),
                (
                    "fingerprint".into(),
                    serde_json::json!(
                        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                    ),
                ),
                ("classId".into(), serde_json::json!("effect-class")),
            ]
            .into_iter()
            .collect(),
            ports: vec![
                port("in", PortDirection::Input),
                port("out", PortDirection::Output),
            ],
        };
        let source = Node {
            id: EntityId::new("source"),
            kind: NodeKind::PhysicalInput,
            type_version: 1,
            name: "Source".into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![port("main", PortDirection::Output)],
        };
        let sink = Node {
            id: EntityId::new("sink"),
            kind: NodeKind::PhysicalOutput,
            type_version: 1,
            name: "Sink".into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![port("main", PortDirection::Input)],
        };
        let edge = |id: &str,
                    source_node: &str,
                    source_port: &str,
                    destination_node: &str,
                    destination_port: &str| Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source_node),
            source_port: source_port.into(),
            destination_node: EntityId::new(destination_node),
            destination_port: destination_port.into(),
            matrix: vec![1.0],
            enabled: true,
        };
        let session = Session {
            id: EntityId::new("plugin-health"),
            name: "plugin-health".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![source, plugin, sink],
            edges: vec![
                edge("source-plugin", "source", "main", "plugin", "in"),
                edge("plugin-sink", "plugin", "out", "sink", "main"),
            ],
        };
        let plugins = std::collections::HashMap::from([(
            EntityId::new("plugin"),
            std::sync::Arc::new(QuarantinedDoubler) as std::sync::Arc<dyn RealtimePluginProcessor>,
        )]);
        let graph = compile_session_at_sample_rate_with_plugins(
            &session,
            RuntimeGeneration::new(53),
            INTERNAL_SAMPLE_RATE_HZ,
            &plugins,
        )
        .unwrap();
        let health = graph
            .plugin_health_for_node(&EntityId::new("plugin"))
            .unwrap();
        assert_eq!(health.state, PluginWorkerState::Quarantined);
        assert_eq!(health.failure_count, 3);
        assert!(graph
            .plugin_health_for_node(&EntityId::new("source"))
            .is_none());
        assert!(graph
            .plugin_health_for_node(&EntityId::new("missing"))
            .is_none());
    }

    #[test]
    fn mixer_fanout_runs_bound_plugin_before_every_branch() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        #[derive(Debug)]
        struct Doubler;
        impl RealtimePluginProcessor for Doubler {
            fn process(&self, block: &mut AudioBlock) {
                block.apply_gain(2.0);
            }
        }
        let port = |name: &str, direction, channels| Port {
            name: name.into(),
            direction,
            channels,
        };
        let endpoint = |id: &str, kind, direction| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![port("main", direction, 1)],
        };
        let mixer = Node {
            id: EntityId::new("mixer"),
            kind: NodeKind::Mixer,
            type_version: 1,
            name: "mixer".into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![
                port("main", PortDirection::Input, 1),
                port("out", PortDirection::Output, 1),
            ],
        };
        let plugin = Node {
            id: EntityId::new("plugin"),
            kind: NodeKind::Plugin,
            type_version: 1,
            name: "doubler".into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![
                port("in", PortDirection::Input, 1),
                port("out", PortDirection::Output, 1),
            ],
        };
        let edge = |id: &str,
                    source_node: &str,
                    source_port: &str,
                    destination_node: &str,
                    destination_port: &str| Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source_node),
            source_port: source_port.into(),
            destination_node: EntityId::new(destination_node),
            destination_port: destination_port.into(),
            matrix: vec![1.0],
            enabled: true,
        };
        let session = Session {
            id: EntityId::new("plugin-fanout"),
            name: "plugin fanout".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![
                endpoint("left", NodeKind::PhysicalInput, PortDirection::Output),
                endpoint("right", NodeKind::PhysicalInput, PortDirection::Output),
                mixer,
                plugin,
                endpoint("first", NodeKind::PhysicalOutput, PortDirection::Input),
                endpoint("second", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            edges: vec![
                edge("left-mixer", "left", "main", "mixer", "main"),
                edge("right-mixer", "right", "main", "mixer", "main"),
                edge("mixer-plugin", "mixer", "out", "plugin", "in"),
                edge("plugin-first", "plugin", "out", "first", "main"),
                edge("plugin-second", "plugin", "out", "second", "main"),
            ],
        };
        let plugins = std::collections::HashMap::from([(
            EntityId::new("plugin"),
            std::sync::Arc::new(Doubler) as std::sync::Arc<dyn RealtimePluginProcessor>,
        )]);
        let graph = compile_mixer_fanout_session_with_plugins(
            &session,
            RuntimeGeneration::new(91),
            &plugins,
        )
        .unwrap();
        let mut runtime = RealtimeMixerFanout::new(graph, 1, &[1, 1], 1, 2).unwrap();
        let mut left = AudioBlock::new(1, 2).unwrap();
        left.channel_mut(0).unwrap().fill(0.25);
        let mut right = AudioBlock::new(1, 2).unwrap();
        right.channel_mut(0).unwrap().fill(0.5);
        runtime
            .try_submit_input(0, RuntimeGeneration::new(91), &left)
            .unwrap();
        runtime
            .try_submit_input(1, RuntimeGeneration::new(91), &right)
            .unwrap();
        let first = AudioBlockRing::new(1, 1, 2).unwrap();
        let second = AudioBlockRing::new(1, 1, 2).unwrap();
        assert_eq!(runtime.process_once(&[&first, &second]).unwrap(), 2);
        let first_block = first.try_receive().unwrap();
        let second_block = second.try_receive().unwrap();
        assert_eq!(first_block.channel(0).unwrap(), &[1.5, 1.5]);
        assert_eq!(second_block.channel(0).unwrap(), &[1.5, 1.5]);
        // Both blocks are still held, so the next quantum finds every output
        // ring full: it is dropped and counted per ring.
        assert_eq!((first.full_drops(), second.full_drops()), (0, 0));
        runtime
            .try_submit_input(0, RuntimeGeneration::new(91), &left)
            .unwrap();
        runtime
            .try_submit_input(1, RuntimeGeneration::new(91), &right)
            .unwrap();
        assert_eq!(runtime.process_once(&[&first, &second]).unwrap(), 0);
        assert_eq!((first.full_drops(), second.full_drops()), (1, 1));

        let mut built_in_session = session.clone();
        let built_in = built_in_session
            .nodes
            .iter_mut()
            .find(|node| node.id == EntityId::new("plugin"))
            .unwrap();
        built_in.kind = NodeKind::Gain;
        built_in
            .parameters
            .insert("gainDb".into(), serde_json::json!(6.0205999));
        let built_in_graph =
            compile_mixer_fanout_session(&built_in_session, RuntimeGeneration::new(92)).unwrap();
        let mut built_in_runtime =
            RealtimeMixerFanout::new(built_in_graph, 1, &[1, 1], 1, 2).unwrap();
        built_in_runtime
            .try_submit_input(0, RuntimeGeneration::new(92), &left)
            .unwrap();
        built_in_runtime
            .try_submit_input(1, RuntimeGeneration::new(92), &right)
            .unwrap();
        let built_in_first = AudioBlockRing::new(1, 1, 2).unwrap();
        let built_in_second = AudioBlockRing::new(1, 1, 2).unwrap();
        assert_eq!(
            built_in_runtime
                .process_once(&[&built_in_first, &built_in_second])
                .unwrap(),
            2
        );
        assert!((built_in_first.try_receive().unwrap().channel(0).unwrap()[0] - 1.5).abs() < 0.001);
        assert!(
            (built_in_second.try_receive().unwrap().channel(0).unwrap()[0] - 1.5).abs() < 0.001
        );
    }

    #[test]
    fn mixer_fanout_plugin_health_reaches_the_realtime_wrapper() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        #[derive(Debug)]
        struct QuarantinedDoubler;
        impl RealtimePluginProcessor for QuarantinedDoubler {
            fn process(&self, block: &mut AudioBlock) {
                block.apply_gain(2.0);
            }
            fn health(&self) -> PluginWorkerHealth {
                PluginWorkerHealth {
                    state: PluginWorkerState::Quarantined,
                    failure_count: 5,
                    worker_id: 0,
                }
            }
        }
        let port = |name: &str, direction, channels| Port {
            name: name.into(),
            direction,
            channels,
        };
        let endpoint = |id: &str, kind, direction| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![port("main", direction, 1)],
        };
        let mixer = Node {
            id: EntityId::new("mixer"),
            kind: NodeKind::Mixer,
            type_version: 1,
            name: "mixer".into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![
                port("main", PortDirection::Input, 1),
                port("out", PortDirection::Output, 1),
            ],
        };
        let plugin = Node {
            id: EntityId::new("plugin"),
            kind: NodeKind::Plugin,
            type_version: 1,
            name: "flaky".into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![
                port("in", PortDirection::Input, 1),
                port("out", PortDirection::Output, 1),
            ],
        };
        let edge = |id: &str,
                    source_node: &str,
                    source_port: &str,
                    destination_node: &str,
                    destination_port: &str| Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source_node),
            source_port: source_port.into(),
            destination_node: EntityId::new(destination_node),
            destination_port: destination_port.into(),
            matrix: vec![1.0],
            enabled: true,
        };
        let session = Session {
            id: EntityId::new("plugin-fanout-health"),
            name: "plugin fanout health".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![
                endpoint("left", NodeKind::PhysicalInput, PortDirection::Output),
                endpoint("right", NodeKind::PhysicalInput, PortDirection::Output),
                mixer,
                plugin,
                endpoint("first", NodeKind::PhysicalOutput, PortDirection::Input),
                endpoint("second", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            edges: vec![
                edge("left-mixer", "left", "main", "mixer", "main"),
                edge("right-mixer", "right", "main", "mixer", "main"),
                edge("mixer-plugin", "mixer", "out", "plugin", "in"),
                edge("plugin-first", "plugin", "out", "first", "main"),
                edge("plugin-second", "plugin", "out", "second", "main"),
            ],
        };
        let plugins = std::collections::HashMap::from([(
            EntityId::new("plugin"),
            std::sync::Arc::new(QuarantinedDoubler) as std::sync::Arc<dyn RealtimePluginProcessor>,
        )]);
        let graph = compile_mixer_fanout_session_with_plugins(
            &session,
            RuntimeGeneration::new(93),
            &plugins,
        )
        .unwrap();
        let runtime = RealtimeMixerFanout::new(graph, 1, &[1, 1], 1, 2).unwrap();
        let health = runtime
            .plugin_health_for_node(&EntityId::new("plugin"))
            .unwrap();
        assert_eq!(health.state, PluginWorkerState::Quarantined);
        assert_eq!(health.failure_count, 5);
        assert!(runtime
            .plugin_health_for_node(&EntityId::new("mixer"))
            .is_none());
        assert!(runtime
            .processor_telemetry_for_node(&EntityId::new("plugin"))
            .is_none());
    }

    #[test]
    fn prepared_pitch_stage_requires_the_declared_graph_quantum() {
        let stage = ProcessingStage::Pitch {
            left: Box::new(RealtimeDsp::new(
                audiorouter_dsp::StreamingPitchShifter::new(audiorouter_dsp::PitchShiftParams {
                    semitones: 7.0,
                    cents: 0.0,
                    sample_rate: 48_000.0,
                    channels: 1,
                    bypass: false,
                })
                .unwrap(),
            )),
            right: None,
        };
        let graph = RuntimeGraph::prepare(RuntimeGeneration::new(13), vec![stage]);
        let mut block = AudioBlock::new(1, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.25);
        graph.process(&mut block);
        assert!(block.all_finite());

        let mut wrong_shape = AudioBlock::new(1, 64).unwrap();
        wrong_shape.channel_mut(0).unwrap().fill(0.25);
        graph.process(&mut wrong_shape);
        assert_eq!(wrong_shape.channel(0).unwrap(), &[0.0; 64]);
    }

    #[test]
    fn compiler_rejects_multiple_disconnected_nodes() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Session};

        let session = Session {
            id: EntityId::new("session"),
            name: "disconnected".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![
                Node {
                    id: EntityId::new("first"),
                    kind: NodeKind::Gain,
                    type_version: 1,
                    name: "First".into(),
                    enabled: true,
                    bypass: false,
                    parameters: Default::default(),
                    ports: vec![],
                },
                Node {
                    id: EntityId::new("second"),
                    kind: NodeKind::Mute,
                    type_version: 1,
                    name: "Second".into(),
                    enabled: true,
                    bypass: false,
                    parameters: Default::default(),
                    ports: vec![],
                },
            ],
            edges: vec![],
        };

        assert!(matches!(
            compile_session(&session, RuntimeGeneration::new(3)),
            Err(GraphCompileError::UnsupportedTopology)
        ));
    }

    #[test]
    fn compiler_prepares_a_valid_linear_edge_and_channel_matrix() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};

        let session = Session {
            id: EntityId::new("session"),
            name: "linear-route".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![
                Node {
                    id: EntityId::new("source"),
                    kind: NodeKind::PhysicalInput,
                    type_version: 1,
                    name: "Source".into(),
                    enabled: true,
                    bypass: false,
                    parameters: Default::default(),
                    ports: vec![Port {
                        name: "main".into(),
                        direction: PortDirection::Output,
                        channels: 1,
                    }],
                },
                Node {
                    id: EntityId::new("sink"),
                    kind: NodeKind::PhysicalOutput,
                    type_version: 1,
                    name: "Sink".into(),
                    enabled: true,
                    bypass: false,
                    parameters: Default::default(),
                    ports: vec![Port {
                        name: "main".into(),
                        direction: PortDirection::Input,
                        channels: 1,
                    }],
                },
            ],
            edges: vec![Edge {
                id: EntityId::new("route"),
                source_node: EntityId::new("source"),
                source_port: "main".into(),
                destination_node: EntityId::new("sink"),
                destination_port: "main".into(),
                matrix: vec![0.5],
                enabled: true,
            }],
        };
        let graph = compile_session(&session, RuntimeGeneration::new(4)).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);
        graph.process(&mut block);
        assert_eq!(block.channel(0).unwrap(), &[0.5, 0.5]);
    }

    #[test]
    fn compiler_preserves_output_when_recorder_is_on_the_validated_route() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let output_port = |direction| Port {
            name: "main".into(),
            direction,
            channels: 1,
        };
        let node = |id: &str, kind, ports| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports,
        };
        let edge = |id: &str,
                    source: &str,
                    source_port: &str,
                    destination: &str,
                    destination_port: &str| {
            Edge {
                id: EntityId::new(id),
                source_node: EntityId::new(source),
                source_port: source_port.into(),
                destination_node: EntityId::new(destination),
                destination_port: destination_port.into(),
                matrix: vec![1.0],
                enabled: true,
            }
        };
        let session = Session {
            id: EntityId::new("session"),
            name: "recorder-route".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![
                node(
                    "source",
                    NodeKind::PhysicalInput,
                    vec![output_port(PortDirection::Output)],
                ),
                node(
                    "recorder",
                    NodeKind::Recorder,
                    vec![
                        Port {
                            name: "in".into(),
                            direction: PortDirection::Input,
                            channels: 1,
                        },
                        Port {
                            name: "out".into(),
                            direction: PortDirection::Output,
                            channels: 1,
                        },
                    ],
                ),
                node(
                    "sink",
                    NodeKind::PhysicalOutput,
                    vec![output_port(PortDirection::Input)],
                ),
            ],
            edges: vec![
                edge("source-recorder", "source", "main", "recorder", "in"),
                edge("recorder-sink", "recorder", "out", "sink", "main"),
            ],
        };
        let graph = compile_session(&session, RuntimeGeneration::new(32)).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().copy_from_slice(&[0.25, -0.5]);
        graph.process(&mut block);
        assert_eq!(block.channel(0).unwrap(), &[0.25, -0.5]);
    }

    #[test]
    fn compiler_rejects_an_isolated_enabled_node_alongside_a_linear_route() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 1,
        };
        let node = |id: &str, kind, ports| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports,
        };
        let session = Session {
            id: EntityId::new("linear-with-isolated"),
            name: "linear-with-isolated".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![
                node(
                    "source",
                    NodeKind::PhysicalInput,
                    vec![port("main", PortDirection::Output)],
                ),
                node(
                    "sink",
                    NodeKind::PhysicalOutput,
                    vec![port("main", PortDirection::Input)],
                ),
                node("isolated", NodeKind::Mute, vec![]),
            ],
            edges: vec![Edge {
                id: EntityId::new("route"),
                source_node: EntityId::new("source"),
                source_port: "main".into(),
                destination_node: EntityId::new("sink"),
                destination_port: "main".into(),
                matrix: vec![1.0],
                enabled: true,
            }],
        };

        assert!(matches!(
            compile_session(&session, RuntimeGeneration::new(5)),
            Err(GraphCompileError::UnsupportedTopology)
        ));
    }

    #[test]
    fn compiler_preserves_dry_path_through_bypassed_processing_node() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let source = Node {
            id: EntityId::new("source"),
            kind: NodeKind::PhysicalInput,
            type_version: 1,
            name: "source".into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![Port {
                name: "main".into(),
                direction: PortDirection::Output,
                channels: 1,
            }],
        };
        let gain = Node {
            id: EntityId::new("gain"),
            kind: NodeKind::Gain,
            type_version: 1,
            name: "gain".into(),
            enabled: true,
            bypass: true,
            parameters: Default::default(),
            ports: vec![
                Port {
                    name: "in".into(),
                    direction: PortDirection::Input,
                    channels: 1,
                },
                Port {
                    name: "out".into(),
                    direction: PortDirection::Output,
                    channels: 1,
                },
            ],
        };
        let sink = Node {
            id: EntityId::new("sink"),
            kind: NodeKind::PhysicalOutput,
            type_version: 1,
            name: "sink".into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![Port {
                name: "main".into(),
                direction: PortDirection::Input,
                channels: 1,
            }],
        };
        let session = Session {
            id: EntityId::new("session"),
            name: "bypass-route".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![source, gain, sink],
            edges: vec![
                Edge {
                    id: EntityId::new("source-gain"),
                    source_node: EntityId::new("source"),
                    source_port: "main".into(),
                    destination_node: EntityId::new("gain"),
                    destination_port: "in".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
                Edge {
                    id: EntityId::new("gain-sink"),
                    source_node: EntityId::new("gain"),
                    source_port: "out".into(),
                    destination_node: EntityId::new("sink"),
                    destination_port: "main".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
            ],
        };
        let graph = compile_session(&session, RuntimeGeneration::new(9)).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().copy_from_slice(&[0.25, -0.5]);
        graph.process(&mut block);
        assert_eq!(block.channel(0).unwrap(), &[0.25, -0.5]);

        let mut configured = session.clone();
        configured.nodes[1].bypass = false;
        configured.nodes[1]
            .parameters
            .insert("gainDb".into(), serde_json::json!(-6.0));
        let graph = compile_session(&configured, RuntimeGeneration::new(12)).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);
        graph.process(&mut block);
        assert!((block.channel(0).unwrap()[0] - 0.5011872).abs() < 0.00001);

        let mut disabled_source = session.clone();
        disabled_source.nodes[0].enabled = false;
        let graph = compile_session(&disabled_source, RuntimeGeneration::new(10)).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);
        graph.process(&mut block);
        assert_eq!(block.channel(0).unwrap(), &[0.0, 0.0]);

        let mut disabled_sink = session;
        disabled_sink.nodes[2].enabled = false;
        let graph = compile_session(&disabled_sink, RuntimeGeneration::new(11)).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);
        graph.process(&mut block);
        assert_eq!(block.channel(0).unwrap(), &[0.0, 0.0]);
    }

    #[test]
    fn compiler_rejects_fan_out_until_branch_buffers_exist() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let output = |id: &str| Node {
            id: EntityId::new(id),
            kind: NodeKind::PhysicalOutput,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![Port {
                name: "main".into(),
                direction: PortDirection::Input,
                channels: 1,
            }],
        };
        let session = Session {
            id: EntityId::new("session"),
            name: "fan-out".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![
                Node {
                    id: EntityId::new("source"),
                    kind: NodeKind::PhysicalInput,
                    type_version: 1,
                    name: "Source".into(),
                    enabled: true,
                    bypass: false,
                    parameters: Default::default(),
                    ports: vec![Port {
                        name: "main".into(),
                        direction: PortDirection::Output,
                        channels: 1,
                    }],
                },
                output("left"),
                output("right"),
            ],
            edges: vec![
                Edge {
                    id: EntityId::new("source-left"),
                    source_node: EntityId::new("source"),
                    source_port: "main".into(),
                    destination_node: EntityId::new("left"),
                    destination_port: "main".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
                Edge {
                    id: EntityId::new("source-right"),
                    source_node: EntityId::new("source"),
                    source_port: "main".into(),
                    destination_node: EntityId::new("right"),
                    destination_port: "main".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
            ],
        };
        assert!(matches!(
            compile_session(&session, RuntimeGeneration::new(5)),
            Err(GraphCompileError::UnsupportedTopology)
        ));
        let graph = compile_fanout_session(&session, RuntimeGeneration::new(6)).unwrap();
        assert_eq!(graph.branch_count(), 2);
        let mut source = AudioBlock::new(1, 2).unwrap();
        source.channel_mut(0).unwrap().fill(0.75);
        let mut left = AudioBlock::new(1, 2).unwrap();
        let mut right = AudioBlock::new(1, 2).unwrap();
        let mut destinations: [&mut AudioBlock; 2] = [&mut left, &mut right];
        graph.process(&source, &mut destinations).unwrap();
        assert_eq!(left.channel(0).unwrap(), &[0.75, 0.75]);
        assert_eq!(right.channel(0).unwrap(), &[0.75, 0.75]);

        let mut unrelated = session.clone();
        unrelated.nodes.push(output("unused"));
        assert!(matches!(
            compile_fanout_session(&unrelated, RuntimeGeneration::new(7)),
            Err(GraphCompileError::UnsupportedTopology)
        ));

        let mut virtual_fanout = session.clone();
        let virtual_sink = virtual_fanout
            .nodes
            .iter_mut()
            .find(|node| node.id == EntityId::new("right"))
            .unwrap();
        virtual_sink.kind = NodeKind::VirtualCaptureSink;
        virtual_sink
            .parameters
            .insert("busId".into(), serde_json::json!("bus-1"));
        let virtual_graph =
            compile_fanout_session(&virtual_fanout, RuntimeGeneration::new(8)).unwrap();
        assert_eq!(virtual_graph.branch_count(), 2);
    }

    #[test]
    fn compiler_and_runtime_execute_mixer_to_many_outputs() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let node = |id: &str, kind, direction: PortDirection| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![Port {
                name: "main".into(),
                direction,
                channels: 1,
            }],
        };
        let session = Session {
            id: EntityId::new("mixer-fanout-session"),
            name: "mixer fan-out".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![
                node("left", NodeKind::PhysicalInput, PortDirection::Output),
                node("right", NodeKind::PhysicalInput, PortDirection::Output),
                Node {
                    id: EntityId::new("mixer"),
                    kind: NodeKind::Mixer,
                    type_version: 1,
                    name: "mixer".into(),
                    enabled: true,
                    bypass: false,
                    parameters: Default::default(),
                    ports: vec![
                        Port {
                            name: "main".into(),
                            direction: PortDirection::Input,
                            channels: 1,
                        },
                        Port {
                            name: "out".into(),
                            direction: PortDirection::Output,
                            channels: 1,
                        },
                    ],
                },
                node("first", NodeKind::PhysicalOutput, PortDirection::Input),
                node("second", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            edges: vec![
                Edge {
                    id: EntityId::new("left-mixer"),
                    source_node: EntityId::new("left"),
                    source_port: "main".into(),
                    destination_node: EntityId::new("mixer"),
                    destination_port: "main".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
                Edge {
                    id: EntityId::new("right-mixer"),
                    source_node: EntityId::new("right"),
                    source_port: "main".into(),
                    destination_node: EntityId::new("mixer"),
                    destination_port: "main".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
                Edge {
                    id: EntityId::new("mixer-first"),
                    source_node: EntityId::new("mixer"),
                    source_port: "out".into(),
                    destination_node: EntityId::new("first"),
                    destination_port: "main".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
                Edge {
                    id: EntityId::new("mixer-second"),
                    source_node: EntityId::new("mixer"),
                    source_port: "out".into(),
                    destination_node: EntityId::new("second"),
                    destination_port: "main".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
            ],
        };
        let graph = compile_mixer_fanout_session(&session, RuntimeGeneration::new(12)).unwrap();
        assert_eq!(graph.input_count(), 2);
        assert_eq!(graph.branch_count(), 2);
        let mut left = AudioBlock::new(1, 2).unwrap();
        left.channel_mut(0).unwrap().fill(0.25);
        let mut right = AudioBlock::new(1, 2).unwrap();
        right.channel_mut(0).unwrap().fill(0.5);
        let mut scratch = AudioBlock::new(1, 2).unwrap();
        let mut first = AudioBlock::new(1, 2).unwrap();
        let mut second = AudioBlock::new(1, 2).unwrap();
        let mut destinations: [&mut AudioBlock; 2] = [&mut first, &mut second];
        graph
            .process(&[left, right], &mut scratch, &mut destinations)
            .unwrap();
        assert_eq!(first.channel(0).unwrap(), &[0.75, 0.75]);
        assert_eq!(second.channel(0).unwrap(), &[0.75, 0.75]);

        let first_ring = AudioBlockRing::new(1, 1, 2).unwrap();
        let second_ring = AudioBlockRing::new(1, 1, 2).unwrap();
        let mut ring_left = AudioBlock::new(1, 2).unwrap();
        ring_left.channel_mut(0).unwrap().fill(0.25);
        let mut ring_right = AudioBlock::new(1, 2).unwrap();
        ring_right.channel_mut(0).unwrap().fill(0.5);
        assert_eq!(
            graph
                .process_to_rings(
                    &[ring_left, ring_right],
                    &mut scratch,
                    &[&first_ring, &second_ring],
                )
                .unwrap(),
            2
        );
        assert_eq!(
            first_ring.try_receive().unwrap().channel(0).unwrap(),
            &[0.75, 0.75]
        );
        assert_eq!(
            second_ring.try_receive().unwrap().channel(0).unwrap(),
            &[0.75, 0.75]
        );

        let blocked_first = AudioBlockRing::new(1, 1, 2).unwrap();
        let available_second = AudioBlockRing::new(1, 1, 2).unwrap();
        let mut retained = AudioBlock::new(1, 2).unwrap();
        retained.channel_mut(0).unwrap().fill(-1.0);
        blocked_first.try_submit(retained).unwrap();
        let mut next_left = AudioBlock::new(1, 2).unwrap();
        next_left.channel_mut(0).unwrap().fill(0.25);
        let mut next_right = AudioBlock::new(1, 2).unwrap();
        next_right.channel_mut(0).unwrap().fill(0.5);
        assert_eq!(
            graph
                .process_to_rings(
                    &[next_left, next_right],
                    &mut scratch,
                    &[&blocked_first, &available_second],
                )
                .unwrap(),
            1
        );
        assert_eq!(
            blocked_first.try_receive().unwrap().channel(0).unwrap(),
            &[-1.0, -1.0]
        );
        assert_eq!(
            available_second.try_receive().unwrap().channel(0).unwrap(),
            &[0.75, 0.75]
        );

        let runtime_graph =
            compile_mixer_fanout_session(&session, RuntimeGeneration::new(12)).unwrap();
        let mut runtime = RealtimeMixerFanout::new(runtime_graph, 1, &[1, 1], 1, 2).unwrap();
        let runtime_first = AudioBlockRing::new(1, 1, 2).unwrap();
        let runtime_second = AudioBlockRing::new(1, 1, 2).unwrap();
        let mut runtime_left = AudioBlock::new(1, 2).unwrap();
        runtime_left.channel_mut(0).unwrap().fill(0.25);
        assert!(runtime
            .try_submit_input(0, RuntimeGeneration::new(12), &runtime_left)
            .unwrap());
        let mut runtime_right = AudioBlock::new(1, 2).unwrap();
        runtime_right.channel_mut(0).unwrap().fill(0.5);
        assert!(runtime
            .try_submit_input(1, RuntimeGeneration::new(12), &runtime_right)
            .unwrap());
        assert!(!runtime
            .try_submit_input(0, RuntimeGeneration::new(12), &runtime_left)
            .unwrap());
        assert_eq!(
            runtime.try_submit_input(2, RuntimeGeneration::new(12), &runtime_left),
            Err(MixerFanoutError::InputIndex)
        );
        assert_eq!(
            runtime.try_submit_input(0, RuntimeGeneration::new(13), &runtime_left),
            Err(MixerFanoutError::InputGeneration)
        );
        let mut stale_runtime_left = AudioBlock::new(1, 2).unwrap();
        stale_runtime_left.channel_mut(0).unwrap().fill(0.25);
        stale_runtime_left.generation = 11;
        assert_eq!(
            runtime.try_submit_input(0, RuntimeGeneration::new(12), &stale_runtime_left),
            Err(MixerFanoutError::StaleGeneration)
        );
        assert_eq!(
            runtime
                .process_once(&[&runtime_first, &runtime_second])
                .unwrap(),
            2
        );
        let first_output = runtime_first.try_receive().unwrap();
        assert_eq!(first_output.channel(0).unwrap(), &[0.75, 0.75]);
        runtime_first.try_recycle(first_output).unwrap();
        let second_output = runtime_second.try_receive().unwrap();
        assert_eq!(second_output.channel(0).unwrap(), &[0.75, 0.75]);
        runtime_second.try_recycle(second_output).unwrap();

        runtime.set_privacy_muted(true);
        assert!(runtime
            .try_submit_input(0, RuntimeGeneration::new(12), &runtime_left)
            .unwrap());
        assert!(runtime
            .try_submit_input(1, RuntimeGeneration::new(12), &runtime_right)
            .unwrap());
        assert_eq!(
            runtime
                .process_once(&[&runtime_first, &runtime_second])
                .unwrap(),
            2
        );
        let muted_first = runtime_first.try_receive().unwrap();
        assert_eq!(muted_first.channel(0).unwrap(), &[0.0, 0.0]);
        runtime_first.try_recycle(muted_first).unwrap();
        let muted_second = runtime_second.try_receive().unwrap();
        assert_eq!(muted_second.channel(0).unwrap(), &[0.0, 0.0]);
        runtime_second.try_recycle(muted_second).unwrap();

        // The control-plane latch is published atomically. Repeatedly cross
        // the boundary to prove that every newly muted quantum is silent on
        // every fan-out branch, rather than only the first transition above.
        for _ in 0..32 {
            runtime.set_privacy_muted(false);
            assert!(runtime
                .try_submit_input(0, RuntimeGeneration::new(12), &runtime_left)
                .unwrap());
            assert!(runtime
                .try_submit_input(1, RuntimeGeneration::new(12), &runtime_right)
                .unwrap());
            assert_eq!(
                runtime
                    .process_once(&[&runtime_first, &runtime_second])
                    .unwrap(),
                2
            );
            let active_first = runtime_first.try_receive().unwrap();
            assert_eq!(active_first.channel(0).unwrap(), &[0.75, 0.75]);
            runtime_first.try_recycle(active_first).unwrap();
            let active_second = runtime_second.try_receive().unwrap();
            assert_eq!(active_second.channel(0).unwrap(), &[0.75, 0.75]);
            runtime_second.try_recycle(active_second).unwrap();

            runtime.set_privacy_muted(true);
            assert!(runtime
                .try_submit_input(0, RuntimeGeneration::new(12), &runtime_left)
                .unwrap());
            assert!(runtime
                .try_submit_input(1, RuntimeGeneration::new(12), &runtime_right)
                .unwrap());
            assert_eq!(
                runtime
                    .process_once(&[&runtime_first, &runtime_second])
                    .unwrap(),
                2
            );
            let next_muted_first = runtime_first.try_receive().unwrap();
            assert_eq!(next_muted_first.channel(0).unwrap(), &[0.0, 0.0]);
            runtime_first.try_recycle(next_muted_first).unwrap();
            let next_muted_second = runtime_second.try_receive().unwrap();
            assert_eq!(next_muted_second.channel(0).unwrap(), &[0.0, 0.0]);
            runtime_second.try_recycle(next_muted_second).unwrap();
        }

        struct CountingTap(std::sync::atomic::AtomicUsize);
        impl AudioTap for CountingTap {
            fn on_processed_block(&self, _start_frame: u64, block: &AudioBlock) {
                assert_eq!(block.channel(0).unwrap(), &[0.75, 0.75]);
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let tap_graph = compile_mixer_fanout_session(&session, RuntimeGeneration::new(12)).unwrap();
        let mut tap_runtime = RealtimeMixerFanout::new(tap_graph, 1, &[1, 1], 1, 2).unwrap();
        assert!(tap_runtime
            .try_submit_input(0, RuntimeGeneration::new(12), &runtime_left)
            .unwrap());
        assert!(tap_runtime
            .try_submit_input(1, RuntimeGeneration::new(12), &runtime_right)
            .unwrap());
        let mut tap_first = AudioBlock::new(1, 2).unwrap();
        let mut tap_second = AudioBlock::new(1, 2).unwrap();
        let first_tap = CountingTap(std::sync::atomic::AtomicUsize::new(0));
        let second_tap = CountingTap(std::sync::atomic::AtomicUsize::new(0));
        let mut tap_destinations: [&mut AudioBlock; 2] = [&mut tap_first, &mut tap_second];
        let taps: [&dyn AudioTap; 2] = [&first_tap, &second_tap];
        assert_eq!(
            tap_runtime
                .process_once_with_taps(128, &mut tap_destinations, &taps)
                .unwrap(),
            2
        );
        assert_eq!(first_tap.0.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(second_tap.0.load(std::sync::atomic::Ordering::Relaxed), 1);

        let missing_graph =
            compile_mixer_fanout_session(&session, RuntimeGeneration::new(12)).unwrap();
        let mut missing_runtime =
            RealtimeMixerFanout::new(missing_graph, 1, &[1, 1], 1, 2).unwrap();
        let missing_first = AudioBlockRing::new(1, 1, 2).unwrap();
        let missing_second = AudioBlockRing::new(1, 1, 2).unwrap();
        let mut retained_first = AudioBlock::new(1, 2).unwrap();
        retained_first.channel_mut(0).unwrap().fill(6.0);
        retained_first.generation = 12;
        missing_runtime
            .input_ring(0)
            .unwrap()
            .try_submit(retained_first)
            .unwrap();
        assert_eq!(
            missing_runtime
                .process_once(&[&missing_first, &missing_second])
                .unwrap(),
            0
        );
        assert!(missing_first.try_receive().is_none());
        let mut retained_second = AudioBlock::new(1, 2).unwrap();
        retained_second.channel_mut(0).unwrap().fill(0.5);
        retained_second.generation = 12;
        missing_runtime
            .input_ring(1)
            .unwrap()
            .try_submit(retained_second)
            .unwrap();
        assert_eq!(
            missing_runtime
                .process_once(&[&missing_first, &missing_second])
                .unwrap(),
            2
        );
        assert_eq!(
            missing_first.try_receive().unwrap().channel(0).unwrap(),
            &[6.5, 6.5]
        );

        let mut stale_left = AudioBlock::new(1, 2).unwrap();
        stale_left.channel_mut(0).unwrap().fill(0.25);
        stale_left.generation = 11;
        let mut protected_first = AudioBlock::new(1, 2).unwrap();
        protected_first.channel_mut(0).unwrap().fill(4.0);
        let mut protected_second = AudioBlock::new(1, 2).unwrap();
        protected_second.channel_mut(0).unwrap().fill(5.0);
        let mut protected_destinations: [&mut AudioBlock; 2] =
            [&mut protected_first, &mut protected_second];
        let fresh_right = AudioBlock::new(1, 2).unwrap();
        assert_eq!(
            graph.process(
                &[stale_left, fresh_right],
                &mut scratch,
                &mut protected_destinations,
            ),
            Err(MixerFanoutError::StaleGeneration)
        );
        assert_eq!(protected_first.channel(0).unwrap(), &[4.0, 4.0]);
        assert_eq!(protected_second.channel(0).unwrap(), &[5.0, 5.0]);

        first.channel_mut(0).unwrap().fill(9.0);
        let mut wrong = AudioBlock::new(2, 2).unwrap();
        let mut invalid_destinations: [&mut AudioBlock; 2] = [&mut first, &mut wrong];
        let invalid_left = AudioBlock::new(1, 2).unwrap();
        let invalid_right = AudioBlock::new(1, 2).unwrap();
        assert_eq!(
            graph.process(
                &[invalid_left, invalid_right],
                &mut scratch,
                &mut invalid_destinations,
            ),
            Err(MixerFanoutError::Block(BlockError::ShapeMismatch))
        );
        assert_eq!(first.channel(0).unwrap(), &[9.0, 9.0]);

        let mut virtual_session = session.clone();
        let virtual_sink = virtual_session
            .nodes
            .iter_mut()
            .find(|node| node.id == EntityId::new("second"))
            .unwrap();
        virtual_sink.kind = NodeKind::VirtualCaptureSink;
        virtual_sink
            .parameters
            .insert("busId".into(), serde_json::json!("bus-1"));
        let virtual_graph =
            compile_mixer_fanout_session(&virtual_session, RuntimeGeneration::new(13)).unwrap();
        assert_eq!(virtual_graph.branch_count(), 2);

        let mut recorder_session = session.clone();
        let recorder = recorder_session
            .nodes
            .iter_mut()
            .find(|node| node.id == EntityId::new("second"))
            .unwrap();
        recorder.kind = NodeKind::Recorder;
        let recorder_graph =
            compile_mixer_fanout_session(&recorder_session, RuntimeGeneration::new(14)).unwrap();
        assert_eq!(
            recorder_graph.output_node_ids(),
            &[EntityId::new("first"), EntityId::new("second")]
        );
    }

    #[test]
    fn publication_replaces_generation_without_invalidating_old_reader() {
        let first = RuntimeGraph::prepare(RuntimeGeneration::new(1), vec![]);
        let second = RuntimeGraph::prepare(RuntimeGeneration::new(2), vec![]);
        let publication = RuntimePublication::new(Some(first));
        let old_reader = publication.load().unwrap();
        publication.publish(second);
        assert_eq!(old_reader.generation().value(), 1);
        assert_eq!(publication.load().unwrap().generation().value(), 2);
    }

    #[test]
    fn concurrent_graph_publication_never_processes_a_torn_generation() {
        use std::sync::{Arc, Barrier};
        let processor = Arc::new(RuntimeProcessor::default());
        processor.publish(RuntimeGraph::prepare(
            RuntimeGeneration::new(1),
            vec![ProcessingStage::Gain { linear: 1.0 }],
        ));
        let barrier = Arc::new(Barrier::new(2));
        let reader_processor = Arc::clone(&processor);
        let reader_barrier = Arc::clone(&barrier);
        let reader = std::thread::spawn(move || {
            reader_barrier.wait();
            for _ in 0..10_000 {
                let mut block = AudioBlock::new(1, 1).unwrap();
                block.channel_mut(0).unwrap()[0] = 1.0;
                let generation = reader_processor.process(&mut block).unwrap();
                let sample = block.channel(0).unwrap()[0];
                assert!(
                    (generation.value() == 1 && sample == 1.0)
                        || (generation.value() == 2 && sample == 2.0)
                );
            }
        });
        let writer_processor = Arc::clone(&processor);
        let writer = std::thread::spawn(move || {
            barrier.wait();
            for _ in 0..100 {
                writer_processor.publish(RuntimeGraph::prepare(
                    RuntimeGeneration::new(2),
                    vec![ProcessingStage::Gain { linear: 2.0 }],
                ));
                writer_processor.publish(RuntimeGraph::prepare(
                    RuntimeGeneration::new(1),
                    vec![ProcessingStage::Gain { linear: 1.0 }],
                ));
            }
        });
        reader.join().unwrap();
        writer.join().unwrap();
    }

    #[test]
    fn prepared_meter_stages_publish_each_boundary_without_allocating() {
        let graph = RuntimeGraph::prepare(
            RuntimeGeneration::new(3),
            vec![
                ProcessingStage::Meter { index: 0 },
                ProcessingStage::Gain { linear: 2.0 },
                ProcessingStage::Meter { index: 1 },
            ],
        );
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().copy_from_slice(&[0.5, -1.5]);
        graph.process(&mut block);

        assert_eq!(graph.meter(0).unwrap().peak_abs(), 1.5);
        assert_eq!(graph.meter(0).unwrap().clipped_samples(), 1);
        assert_eq!(graph.meter(1).unwrap().peak_abs(), 3.0);
        assert_eq!(graph.meter(1).unwrap().clipped_samples(), 1);
        let snapshot = graph.meter_snapshot(1).unwrap();
        assert_eq!(snapshot.peak_abs, 3.0);
        assert_eq!(snapshot.clipped_samples, 1);
        assert_eq!(snapshot.channel_peak_abs, [3.0, 0.0]);
        assert!((snapshot.channel_rms[0] - 2.236068).abs() < 0.000001);
        assert_eq!(snapshot.channel_clipped_samples, [1, 0]);
        graph.reset_meters();
        assert_eq!(graph.meter_snapshot(0).unwrap().peak_abs, 0.0);
        assert_eq!(graph.meter_snapshot(1).unwrap().clipped_samples, 0);
        assert!(graph.meter(2).is_none());
    }

    #[test]
    fn instrumented_processing_records_only_atomic_counters() {
        let graph = RuntimeGraph::prepare(RuntimeGeneration::new(1), vec![]);
        let metrics = CallbackMetrics::default();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block
            .channel_mut(0)
            .unwrap()
            .copy_from_slice(&[f32::NAN, 1.0]);
        assert_eq!(graph.process_instrumented(&mut block, &metrics), 1);
        assert_eq!(metrics.processed_quanta(), 1);
        assert_eq!(metrics.repaired_samples(), 1);
        metrics.record_clipping(2);
        metrics.record_xrun();
        assert_eq!(metrics.clipped_samples(), 2);
        assert_eq!(metrics.xruns(), 1);
    }

    #[test]
    fn gain_ramp_reaches_target_without_a_block_discontinuity() {
        let mut ramp = GainRamp::new(0.0);
        ramp.set_target(1.0, 4);
        let mut block = AudioBlock::new(1, 4).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);
        ramp.apply(&mut block);
        assert_eq!(block.channel(0).unwrap(), &[0.25, 0.5, 0.75, 1.0]);
        assert_eq!(ramp.current(), 1.0);

        ramp.set_target(0.0, 0);
        assert_eq!(ramp.current(), 0.0);
    }

    #[test]
    fn privacy_mute_silences_only_the_process_local_block() {
        let mute = PrivacyMute::default();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);
        mute.set_muted(true);
        mute.apply(&mut block);
        assert_eq!(block.channel(0).unwrap(), &[0.0; 2]);
        assert!(mute.is_muted());
        mute.set_muted(false);
        block.channel_mut(0).unwrap().fill(1.0);
        mute.apply(&mut block);
        assert_eq!(block.channel(0).unwrap(), &[1.0; 2]);
    }

    #[test]
    fn processor_silences_before_activation_and_applies_published_generation() {
        let processor = RuntimeProcessor::default();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);
        assert_eq!(processor.process(&mut block), None);
        assert_eq!(block.channel(0).unwrap(), &[0.0; 2]);

        processor.publish(RuntimeGraph::prepare(
            RuntimeGeneration::new(9),
            vec![
                ProcessingStage::Meter { index: 0 },
                ProcessingStage::Gain { linear: 2.0 },
            ],
        ));
        block.channel_mut(0).unwrap().fill(1.0);
        assert_eq!(
            processor.process(&mut block).map(RuntimeGeneration::value),
            Some(9)
        );
        assert_eq!(block.channel(0).unwrap(), &[2.0; 2]);
        assert_eq!(processor.meter().peak_abs(), 2.0);
        assert_eq!(processor.meter().clipped_samples(), 2);
        assert_eq!(
            processor.meter_snapshot(0),
            Some(BlockMeterSnapshot {
                current_peak_db: 0.0,
                channel_current_peak_db: [0.0, -120.0],
                observed_frames: 2,
                peak_abs: 1.0,
                clipped_samples: 0,
                peak_db: 0.0,
                rms_db: 0.0,
                channel_peak_abs: [1.0, 0.0],
                channel_rms: [1.0, 0.0],
                channel_peak_db: [0.0, -120.0],
                channel_rms_db: [0.0, -120.0],
                channel_clipped_samples: [0, 0],
            })
        );
        assert_eq!(processor.meter_snapshot(1), None);
        processor.set_privacy_muted(true);
        processor.process(&mut block);
        assert_eq!(block.channel(0).unwrap(), &[0.0; 2]);
        assert_eq!(processor.metrics().processed_quanta(), 2);
        processor.deactivate();
        assert_eq!(processor.meter_snapshot(0), None);
        block.channel_mut(0).unwrap().fill(1.0);
        assert_eq!(processor.process(&mut block), None);
        assert_eq!(block.channel(0).unwrap(), &[0.0; 2]);

        let queue = AudioBlockQueue::new_for_shape(1, 1, 2).unwrap();
        let mut queued = AudioBlock::new(1, 2).unwrap();
        queued.channel_mut(0).unwrap().fill(0.5);
        processor.set_privacy_muted(false);
        queue.try_push(queued).unwrap();
        processor.publish(RuntimeGraph::prepare(RuntimeGeneration::new(10), vec![]));
        assert_eq!(
            processor
                .process_queued(&queue, &mut block)
                .unwrap()
                .map(RuntimeGeneration::value),
            Some(10)
        );
        assert_eq!(block.channel(0).unwrap(), &[0.5; 2]);
        assert_eq!(processor.process_queued(&queue, &mut block).unwrap(), None);
        assert_eq!(block.channel(0).unwrap(), &[0.0; 2]);
    }

    #[test]
    fn runtime_bus_generation_binds_shape_and_fails_closed_on_missing_main() {
        let layout = RuntimeBusLayout::new(vec![2, 1], vec![2, 1]).unwrap();
        let generation = RuntimeBusGeneration::prepare(RuntimeGeneration::new(7), layout).unwrap();
        let input_main = AudioBlock::new(2, 4).unwrap();
        let input_sidechain = AudioBlock::new(1, 4).unwrap();
        let mut output_main = AudioBlock::new(2, 4).unwrap();
        let mut output_sidechain = AudioBlock::new(1, 4).unwrap();
        output_main.apply_gain(1.0);
        output_sidechain.apply_gain(1.0);
        let mut outputs = [&mut output_main, &mut output_sidechain];

        assert_eq!(
            generation
                .process(&[Some(&input_main), Some(&input_sidechain)], &mut outputs,)
                .unwrap(),
            RuntimeBusProcessOutcome::Processed
        );
        assert!(output_main
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0));
        assert!(output_sidechain
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0));

        output_main.apply_gain(1.0);
        output_sidechain.apply_gain(1.0);
        let mut outputs = [&mut output_main, &mut output_sidechain];
        assert_eq!(
            generation.process(&[None, Some(&input_sidechain)], &mut outputs),
            Ok(RuntimeBusProcessOutcome::SilencedMissingInput)
        );
        assert!(output_main
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0));
        assert!(output_sidechain
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0));
    }

    #[test]
    fn runtime_bus_generation_rejects_mixed_quantum_sizes_before_mutation() {
        let layout = RuntimeBusLayout::new(vec![2, 1], vec![2, 1]).unwrap();
        let generation = RuntimeBusGeneration::prepare(RuntimeGeneration::new(9), layout).unwrap();
        let main_input = AudioBlock::new(2, 4).unwrap();
        let short_sidechain = AudioBlock::new(1, 2).unwrap();
        let mut output_main = AudioBlock::new(2, 4).unwrap();
        let mut output_sidechain = AudioBlock::new(1, 4).unwrap();
        output_main.channel_mut(0).unwrap().fill(0.7);
        output_sidechain.channel_mut(0).unwrap().fill(0.8);
        let mut outputs = [&mut output_main, &mut output_sidechain];

        assert_eq!(
            generation.process(&[Some(&main_input), Some(&short_sidechain)], &mut outputs,),
            Err(RuntimeBusProcessError::BlockShape)
        );
        assert!(output_main
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.7));
        assert!(output_sidechain
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.8));
    }

    #[test]
    fn runtime_bus_layout_rejects_unbounded_shapes_and_zero_generation() {
        assert_eq!(
            RuntimeBusLayout::new(vec![2, 2, 2, 2, 1], vec![2]),
            Err(RuntimeBusLayoutError::TooManyBuses)
        );
        assert_eq!(
            RuntimeBusLayout::new(vec![3], vec![2]),
            Err(RuntimeBusLayoutError::InvalidChannels)
        );
        let layout = RuntimeBusLayout::new(vec![2], vec![2]).unwrap();
        assert_eq!(
            RuntimeBusGeneration::prepare(RuntimeGeneration::new(0), layout),
            Err(RuntimeBusLayoutError::InvalidGeneration)
        );
    }

    #[test]
    fn runtime_bus_generation_accepts_only_matching_worker_results() {
        let layout = RuntimeBusLayout::new(vec![2], vec![2, 1]).unwrap();
        let generation = RuntimeBusGeneration::prepare(RuntimeGeneration::new(8), layout).unwrap();
        let identity = RuntimeBusQuantumIdentity::new(4, 100, 4).unwrap();
        let main = AudioBlock::new(2, 4).unwrap();
        let side = AudioBlock::new(1, 4).unwrap();
        let result_outputs = [Some(&main), Some(&side)];
        let result = RuntimeBusWorkerResult::new(identity, &result_outputs);
        let mut destination_main = AudioBlock::new(2, 4).unwrap();
        let mut destination_side = AudioBlock::new(1, 4).unwrap();
        destination_main.apply_gain(1.0);
        destination_side.apply_gain(1.0);
        let mut destinations = [&mut destination_main, &mut destination_side];

        assert_eq!(
            generation
                .accept_worker_result(identity, &result, &mut destinations)
                .unwrap(),
            RuntimeBusProcessOutcome::Processed
        );

        let wrong_shape = AudioBlock::new(2, 4).unwrap();
        let malformed_outputs = [Some(&main), Some(&wrong_shape)];
        let malformed = RuntimeBusWorkerResult::new(identity, &malformed_outputs);
        destination_main.channel_mut(0).unwrap().fill(0.7);
        destination_main.channel_mut(1).unwrap().fill(0.7);
        destination_side.channel_mut(0).unwrap().fill(0.8);
        let mut destinations = [&mut destination_main, &mut destination_side];
        assert_eq!(
            generation.accept_worker_result(identity, &malformed, &mut destinations),
            Err(RuntimeBusProcessError::BlockShape)
        );
        assert!(destination_main
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.7));
        assert!(destination_side
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.8));

        destination_main.apply_gain(1.0);
        destination_side.apply_gain(1.0);
        let mut destinations = [&mut destination_main, &mut destination_side];
        let late = RuntimeBusQuantumIdentity::new(3, 99, 4).unwrap();
        assert_eq!(
            generation
                .accept_worker_result(late, &result, &mut destinations)
                .unwrap(),
            RuntimeBusProcessOutcome::SilencedWorkerResult
        );
        assert!(destination_main
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0));
        assert!(destination_side
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0));

        let missing_outputs = [Some(&main), None];
        let missing_result = RuntimeBusWorkerResult::new(identity, &missing_outputs);
        let mut destinations = [&mut destination_main, &mut destination_side];
        assert_eq!(
            generation
                .accept_worker_result(identity, &missing_result, &mut destinations)
                .unwrap(),
            RuntimeBusProcessOutcome::SilencedWorkerResult
        );
    }

    #[test]
    fn runtime_bus_scheduler_keeps_complete_quanta_bounded_and_fail_closed() {
        let input_layout = RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap();
        let output_layout = RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap();
        let scheduler = RuntimeBusScheduler::new(1, input_layout, output_layout, 4).unwrap();
        let generation = RuntimeGeneration::new(3);
        let identity = RuntimeBusQuantumIdentity::new(11, 99, 4).unwrap();
        let main = AudioBlock::new(2, 4).unwrap();
        let sidechain = AudioBlock::new(1, 4).unwrap();
        let inputs = [&main, &sidechain];

        scheduler
            .try_submit_inputs(generation, identity, &inputs)
            .unwrap();
        assert_eq!(scheduler.input_ready(), 1);
        assert_eq!(
            scheduler.try_submit_inputs(generation, identity, &inputs),
            Err(RuntimeBusSchedulerError::InputQueueFull)
        );

        let input = scheduler.try_take_input().unwrap();
        assert_eq!(input.generation(), generation);
        assert_eq!(input.identity(), identity);
        assert_eq!(input.blocks().len(), 2);
        scheduler.recycle_input(input);

        let output = AudioBlock::new(2, 4).unwrap();
        let outputs = [&output];
        scheduler
            .try_submit_outputs(generation, identity, &outputs)
            .unwrap();
        let mut destination = AudioBlock::new(2, 4).unwrap();
        destination.channel_mut(0).unwrap().fill(1.0);
        destination.channel_mut(1).unwrap().fill(1.0);
        let mut destinations = [&mut destination];
        assert_eq!(
            scheduler
                .try_publish_output(generation, identity, &mut destinations)
                .unwrap(),
            RuntimeBusProcessOutcome::Processed
        );

        destination.channel_mut(0).unwrap().fill(1.0);
        destination.channel_mut(1).unwrap().fill(1.0);
        let mut destinations = [&mut destination];
        assert_eq!(
            scheduler
                .try_publish_output(generation, identity, &mut destinations)
                .unwrap(),
            RuntimeBusProcessOutcome::SilencedWorkerResult
        );
        assert!(destination
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0));
    }

    #[test]
    fn processor_timing_includes_silence_before_activation() {
        let processor = RuntimeProcessor::default();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);

        assert_eq!(processor.process(&mut block), None);
        assert_eq!(block.channel(0).unwrap(), &[0.0; 2]);
        assert_eq!(processor.metrics().processed_quanta(), 0);
        assert!(
            processor.metrics().processing_time_ns_total()
                >= processor.metrics().processing_time_ns_max()
        );
        assert_eq!(
            processor
                .metrics()
                .processing_time_histogram()
                .iter()
                .sum::<u64>(),
            1
        );
    }

    #[test]
    fn session_activation_keeps_previous_generation_when_preparation_fails() {
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        let processor = RuntimeProcessor::default();
        processor
            .activate_session(&session, RuntimeGeneration::new(20))
            .unwrap();

        let mut invalid = session.clone();
        invalid.edges[0].matrix.clear();
        assert!(matches!(
            processor.activate_session(&invalid, RuntimeGeneration::new(21)),
            Err(GraphCompileError::InvalidGraph(_))
        ));

        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(0.25);
        assert_eq!(
            processor.process(&mut block).map(RuntimeGeneration::value),
            Some(20)
        );
        assert_eq!(block.channel(0).unwrap(), &[0.25; 2]);
    }

    #[test]
    fn scheduler_rate_activation_preserves_previous_generation_on_invalid_rate() {
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        let scheduler = RealtimeScheduler::new(2, 1, 2).unwrap();
        assert_eq!(scheduler.active_sample_rate_hz(), None);
        scheduler
            .activate_session_at_sample_rate(&session, RuntimeGeneration::new(30), 44_100)
            .unwrap();
        assert_eq!(scheduler.active_sample_rate_hz(), Some(44_100));
        assert!(matches!(
            scheduler.activate_session_at_sample_rate(
                &session,
                RuntimeGeneration::new(31),
                MAX_GRAPH_SAMPLE_RATE_HZ + 1
            ),
            Err(GraphCompileError::InvalidSampleRate)
        ));

        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(0.25);
        assert_eq!(
            scheduler
                .processor()
                .process(&mut block)
                .map(RuntimeGeneration::value),
            Some(30)
        );
        assert_eq!(block.channel(0).unwrap(), &[0.25; 2]);
        assert_eq!(scheduler.active_sample_rate_hz(), Some(44_100));
        scheduler.deactivate();
        assert_eq!(scheduler.active_sample_rate_hz(), None);
    }

    #[test]
    fn latency_compensation_aligns_branches_without_exceeding_budget() {
        assert_eq!(
            calculate_latency_compensation(&[240, 480, 4_800], 48_000).unwrap(),
            vec![4_560, 4_320, 0]
        );
        assert_eq!(
            calculate_latency_compensation(&[0, 12_001], 48_000),
            Err(LatencyCompensationError::OverBudget {
                required_samples: 12_001,
                maximum_samples: 12_000,
            })
        );
        assert_eq!(
            calculate_latency_compensation(&[], 48_000),
            Err(LatencyCompensationError::Empty)
        );
        assert_eq!(
            calculate_latency_compensation(&[1, 2], 7_999),
            Err(LatencyCompensationError::InvalidSampleRate)
        );
    }

    #[test]
    fn fixed_delay_applies_compensation_without_allocating_and_resets() {
        let mut delay = FixedDelay::new(1, 2).unwrap();
        delay.set_delay_frames(2).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().copy_from_slice(&[1.0, 2.0]);
        delay.process(&mut block).unwrap();
        assert_eq!(block.channel(0).unwrap(), &[0.0, 0.0]);
        let mut next = AudioBlock::new(1, 2).unwrap();
        next.channel_mut(0).unwrap().copy_from_slice(&[3.0, 4.0]);
        delay.process(&mut next).unwrap();
        assert_eq!(next.channel(0).unwrap(), &[1.0, 2.0]);
        delay.reset();
        next.channel_mut(0).unwrap().copy_from_slice(&[5.0, 6.0]);
        delay.process(&mut next).unwrap();
        assert_eq!(next.channel(0).unwrap(), &[0.0, 0.0]);
        assert_eq!(
            delay.set_delay_frames(3),
            Err(FixedDelayError::InvalidDelay)
        );
        assert!(matches!(
            FixedDelay::new(1, MAX_DELAY_FRAMES + 1),
            Err(FixedDelayError::InvalidCapacity)
        ));
    }

    #[test]
    fn changing_fixed_delay_discards_old_ring_history() {
        let mut delay = FixedDelay::new(1, 4).unwrap();
        delay.set_delay_frames(2).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(1.0);
        delay.process(&mut block).unwrap();
        delay.set_delay_frames(1).unwrap();
        block.channel_mut(0).unwrap().fill(2.0);
        delay.process(&mut block).unwrap();
        assert_eq!(block.channel(0).unwrap(), &[0.0, 2.0]);
    }

    #[test]
    fn prebuilt_tap_set_notifies_bounded_observers_without_rebuilding_membership() {
        let processor = RuntimeProcessor::default();
        processor.publish(RuntimeGraph::prepare(RuntimeGeneration::new(7), vec![]));
        let tap = Arc::new(CountingTap {
            calls: AtomicU64::new(0),
            last_frame: AtomicU64::new(0),
        });
        let mut set = AudioTapSet::new();
        set.add_shared(tap.clone()).unwrap();
        assert_eq!(set.len(), 1);
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0).unwrap().fill(0.25);
        assert_eq!(
            processor
                .process_with_tap_set(&mut block, 512, &set)
                .map(RuntimeGeneration::value),
            Some(7)
        );
        assert_eq!(tap.calls.load(Ordering::Relaxed), 1);
        assert_eq!(tap.last_frame.load(Ordering::Relaxed), 512);
        for _ in 1..MAX_AUDIO_TAPS {
            set.add(CountingTap {
                calls: AtomicU64::new(0),
                last_frame: AtomicU64::new(0),
            })
            .unwrap();
        }
        assert_eq!(set.len(), MAX_AUDIO_TAPS);
        assert_eq!(
            set.add(CountingTap {
                calls: AtomicU64::new(0),
                last_frame: AtomicU64::new(0),
            }),
            Err(AudioTapSetError::Capacity)
        );
    }

    #[test]
    fn ring_taps_fan_out_to_independent_bounded_output_workers() {
        let first_ring = Arc::new(AudioBlockRing::new(1, 1, 2).unwrap());
        let second_ring = Arc::new(AudioBlockRing::new(1, 1, 2).unwrap());
        let first_tap = AudioBlockRingTap::new(Arc::clone(&first_ring));
        let second_tap = AudioBlockRingTap::new(Arc::clone(&second_ring));
        let mut taps = AudioTapSet::new();
        taps.add(first_tap).unwrap();
        taps.add(second_tap).unwrap();

        let mut source = AudioBlock::new(1, 2).unwrap();
        source.channel_mut(0).unwrap().copy_from_slice(&[0.25, 0.5]);
        taps.on_processed_block(128, &source);

        assert_eq!(
            first_ring.try_receive().unwrap().channel(0).unwrap(),
            &[0.25, 0.5]
        );
        assert_eq!(
            second_ring.try_receive().unwrap().channel(0).unwrap(),
            &[0.25, 0.5]
        );
    }

    #[test]
    fn scheduler_processes_one_quantum_into_multiple_output_rings() {
        let scheduler = RealtimeScheduler::new(2, 1, 2).unwrap();
        scheduler.publish(RuntimeGraph::prepare(RuntimeGeneration::new(8), vec![]));
        let first_ring = Arc::new(AudioBlockRing::new(1, 1, 2).unwrap());
        let second_ring = Arc::new(AudioBlockRing::new(1, 1, 2).unwrap());
        let first_tap = AudioBlockRingTap::new(Arc::clone(&first_ring));
        let second_tap = AudioBlockRingTap::new(Arc::clone(&second_ring));
        let mut taps = AudioTapSet::new();
        taps.add(first_tap).unwrap();
        taps.add(second_tap).unwrap();

        let mut input = scheduler.acquire_input().unwrap();
        input
            .channel_mut(0)
            .unwrap()
            .copy_from_slice(&[0.125, 0.25]);
        scheduler.submit_input(input).unwrap();
        assert_eq!(
            scheduler
                .process_once_with_tap_set(64, &taps)
                .unwrap()
                .map(RuntimeGeneration::value),
            Some(8)
        );
        assert_eq!(
            first_ring.try_receive().unwrap().channel(0).unwrap(),
            &[0.125, 0.25]
        );
        assert_eq!(
            second_ring.try_receive().unwrap().channel(0).unwrap(),
            &[0.125, 0.25]
        );
    }

    #[test]
    fn recorder_tap_bindings_reject_duplicates_and_stale_or_missing_nodes() {
        let tap = Arc::new(CountingTap {
            calls: AtomicU64::new(0),
            last_frame: AtomicU64::new(0),
        });
        let mut bindings = RecorderTapBindings::new();
        let generation = RuntimeGeneration::new(41);
        bindings
            .add_shared("voice-recorder", generation, tap.clone())
            .unwrap();
        assert_eq!(bindings.len(), 1);
        assert!(!bindings.is_empty());
        assert_eq!(
            bindings.add_shared("voice-recorder", generation, tap.clone()),
            Err(RecorderTapBindingError::DuplicateNode)
        );
        assert!(matches!(
            bindings.tap_set_for_generation(RuntimeGeneration::new(42), &["voice-recorder"]),
            Err(RecorderTapBindingError::StaleGeneration)
        ));
        assert!(matches!(
            bindings.tap_set_for_generation(generation, &["missing"]),
            Err(RecorderTapBindingError::UnattachedNode)
        ));
        assert_eq!(
            bindings
                .tap_set_for_generation(generation, &["voice-recorder"])
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn audio_file_source_compiles_into_graph_and_processes_samples() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Port, PortDirection, Session};
        let node_id = EntityId::new("audio-file");
        let session = Session {
            id: EntityId::new("audio-file-session"),
            name: "Audio file source".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: node_id.clone(),
                kind: NodeKind::AudioFile,
                type_version: 1,
                name: "Audio file".into(),
                enabled: true,
                bypass: false,
                parameters: serde_json::json!({"mediaId":"media-1","loop":false})
                    .as_object()
                    .unwrap()
                    .clone(),
                ports: vec![Port {
                    name: "out".into(),
                    direction: PortDirection::Output,
                    channels: 2,
                }],
            }],
            edges: vec![],
        };
        assert!(matches!(
            compile_session_at_sample_rate(&session, RuntimeGeneration::new(10), 48_000),
            Err(GraphCompileError::MissingAudioMedia(_))
        ));
        let audio = Arc::new(DecodedAudio {
            channels: 2,
            sample_rate_hz: 48_000,
            samples: vec![0.5, -0.5, 0.25, -0.25].into(),
        });
        let graph = compile_session_at_sample_rate_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(11),
            48_000,
            &HashMap::new(),
            &HashMap::from([("media-1".to_owned(), audio)]),
        )
        .unwrap();
        let source = graph.audio_file_source_for_node(&node_id).unwrap();
        source.play();
        let mut block = AudioBlock::new(2, 2).unwrap();
        graph.process(&mut block);
        assert_eq!(block.channel(0).unwrap(), &[0.5, 0.25]);
        assert_eq!(block.channel(1).unwrap(), &[-0.5, -0.25]);
    }

    #[test]
    fn soundboard_routes_to_an_output_like_the_other_generated_sources() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
        let node = |id: &str,
                    kind: NodeKind,
                    direction: PortDirection,
                    parameters: serde_json::Value| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: parameters.as_object().unwrap().clone(),
            ports: vec![Port {
                name: "port".into(),
                direction,
                channels: 2,
            }],
        };
        let audio = Arc::new(DecodedAudio {
            channels: 2,
            sample_rate_hz: 48_000,
            samples: vec![0.25; 2 * 4_800].into(),
        });
        let media = HashMap::from([("media-1".to_owned(), audio)]);
        for (kind, parameters) in [
            (
                NodeKind::AudioFile,
                serde_json::json!({"mediaId":"media-1"}),
            ),
            (
                NodeKind::Soundboard,
                serde_json::json!({"slot1MediaId":"media-1"}),
            ),
        ] {
            let session = Session {
                id: EntityId::new("route"),
                name: "route".into(),
                schema_version: 1,
                revision: 1,
                nodes: vec![
                    node("source", kind, PortDirection::Output, parameters),
                    node(
                        "output",
                        NodeKind::PhysicalOutput,
                        PortDirection::Input,
                        serde_json::json!({}),
                    ),
                ],
                edges: vec![Edge {
                    id: EntityId::new("edge"),
                    source_node: EntityId::new("source"),
                    source_port: "port".into(),
                    destination_node: EntityId::new("output"),
                    destination_port: "port".into(),
                    matrix: vec![1.0, 0.0, 0.0, 1.0],
                    enabled: true,
                }],
            };
            let result = compile_session_at_sample_rate_with_plugins_and_audio(
                &session,
                RuntimeGeneration::new(13),
                48_000,
                &HashMap::new(),
                &media,
            );
            assert!(result.is_ok(), "{kind:?} to an output: {:?}", result.err());
        }
    }

    #[test]
    fn soundboard_compiles_into_graph_and_plays_a_triggered_slot() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Port, PortDirection, Session};
        let node_id = EntityId::new("soundboard");
        let session = Session {
            id: EntityId::new("soundboard-session"),
            name: "Soundboard".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: node_id.clone(),
                kind: NodeKind::Soundboard,
                type_version: 1,
                name: "Soundboard".into(),
                enabled: true,
                bypass: false,
                parameters: serde_json::json!({
                    "slot1MediaId": "media-1",
                    "slot1Mode": "once",
                    "slot2MediaId": "missing",
                    // A sound at another sample rate is skipped, leaving the slot empty.
                    "slot3MediaId": "media-44k",
                })
                .as_object()
                .unwrap()
                .clone(),
                ports: vec![Port {
                    name: "out".into(),
                    direction: PortDirection::Output,
                    channels: 2,
                }],
            }],
            edges: vec![],
        };
        let sound = |rate: u32| {
            Arc::new(DecodedAudio {
                channels: 2,
                sample_rate_hz: rate,
                samples: vec![0.25; 2 * 4_800].into(),
            })
        };
        let graph = compile_session_at_sample_rate_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(12),
            48_000,
            &HashMap::new(),
            &HashMap::from([
                ("media-1".to_owned(), sound(48_000)),
                ("media-44k".to_owned(), sound(44_100)),
            ]),
        )
        .unwrap();
        let source = graph.soundboard_for_node(&node_id).unwrap();
        assert!(source.slot_loaded(0));
        assert!(
            !source.slot_loaded(1),
            "an unknown sound leaves the slot empty"
        );
        assert!(
            !source.slot_loaded(2),
            "a wrong-rate sound leaves the slot empty"
        );

        let mut silent = AudioBlock::new(2, 128).unwrap();
        graph.process(&mut silent);
        assert!(silent.channel(0).unwrap().iter().all(|value| *value == 0.0));

        assert!(source.trigger(0));
        let mut block = AudioBlock::new(2, 128).unwrap();
        graph.process(&mut block);
        let peak = block
            .channel(0)
            .unwrap()
            .iter()
            .fold(0.0_f32, |peak, value| peak.max(value.abs()));
        assert!(
            peak > 0.1,
            "the triggered sound reaches the graph output: {peak}"
        );
        assert_eq!(source.playing_mask() & 1, 1);
    }

    /// A slot whose set names a library category plays the sounds the
    /// control plane stored under that category's keys, ordered by library
    /// id whatever the map order, and never the same sound twice in a row
    /// (SND-14, SND-17). An unknown category falls back to the slot's own
    /// sound.
    #[test]
    fn soundboard_category_set_plays_the_category_sounds_in_id_order() {
        use audiorouter_domain::{EntityId, Node, NodeKind, Port, PortDirection, Session};
        let node_id = EntityId::new("soundboard");
        let session = Session {
            id: EntityId::new("soundboard-session"),
            name: "Soundboard".into(),
            schema_version: 1,
            revision: 1,
            nodes: vec![Node {
                id: node_id.clone(),
                kind: NodeKind::Soundboard,
                type_version: 1,
                name: "Soundboard".into(),
                enabled: true,
                bypass: false,
                parameters: serde_json::json!({
                    "slot1Set": "bodily-humor",
                    "slot2Set": "no-such-category",
                    "slot2MediaId": "media-own",
                    "slot3Set": "no-such-category",
                })
                .as_object()
                .unwrap()
                .clone(),
                ports: vec![Port {
                    name: "out".into(),
                    direction: PortDirection::Output,
                    channels: 2,
                }],
            }],
            edges: vec![],
        };
        // Each sound is a short constant level, over before the next press,
        // so the first output sample names it.
        let sound = |level: f32| {
            Arc::new(DecodedAudio {
                channels: 2,
                sample_rate_hz: 48_000,
                samples: vec![level; 2 * 1_000].into(),
            })
        };
        let levels = [
            ("lib:fart-03", 0.3),
            ("lib:burp-01", 0.1),
            ("lib:fart-01", 0.2),
        ];
        // Builds the media map in the given insertion order; every map also
        // has its own hash seed, so the key order differs between maps.
        let media_in = |order: &[usize]| {
            let mut media = HashMap::from([("media-own".to_owned(), sound(0.05))]);
            for &index in order {
                let (id, level) = levels[index];
                media.insert(
                    soundboard_category_media_key("bodily-humor", id),
                    sound(level),
                );
            }
            // Another category's sounds stay out of this set.
            media.insert(
                soundboard_category_media_key("bodily-humorous", "lib:other"),
                sound(0.9),
            );
            media
        };
        let picks = |media: &HashMap<String, Arc<DecodedAudio>>| {
            let graph = compile_session_at_sample_rate_with_plugins_and_audio(
                &session,
                RuntimeGeneration::new(13),
                48_000,
                &HashMap::new(),
                media,
            )
            .unwrap();
            let source = graph.soundboard_for_node(&node_id).unwrap();
            assert_eq!(source.slot_sound_count(0), 3, "the category expands");
            assert_eq!(source.slot_sound_count(1), 1, "unknown category: own sound");
            assert!(!source.slot_loaded(2), "unknown category, no sound: empty");
            let mut picks = Vec::new();
            for _ in 0..30 {
                assert!(source.trigger(0));
                let mut block = AudioBlock::new(2, 128).unwrap();
                graph.process(&mut block);
                picks.push(block.channel(0).unwrap()[0].to_bits());
                // Let the sound end and the trigger gap (50 ms) pass.
                for _ in 0..20 {
                    graph.process(&mut AudioBlock::new(2, 128).unwrap());
                }
            }
            picks
        };
        let first = picks(&media_in(&[0, 1, 2]));
        assert!(
            first.windows(2).all(|pair| pair[0] != pair[1]),
            "repeated a sound: {first:?}"
        );
        let heard = first
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        let expected = [0.1_f32, 0.2, 0.3]
            .map(f32::to_bits)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(heard, expected, "exactly the category's sounds play");
        for order in [[2, 1, 0], [1, 2, 0], [2, 0, 1]] {
            assert_eq!(
                picks(&media_in(&order)),
                first,
                "the set order follows library ids, not the media map"
            );
        }
    }

    /// A callback that still holds a replaced tap must let the control thread
    /// free it afterwards, never the audio thread (ARCH-04). Two rapid swaps
    /// while one callback runs, then the callback ends: the retired recorder
    /// tap must be dropped on the thread that swaps again, not on the audio one.
    #[test]
    fn a_retired_switchable_tap_is_never_freed_on_the_audio_thread() {
        use std::sync::mpsc;
        use std::sync::{Arc, Mutex};

        struct Blocking {
            entered: mpsc::SyncSender<()>,
            release: Mutex<mpsc::Receiver<()>>,
            dropped_on: Arc<Mutex<Option<std::thread::ThreadId>>>,
        }
        impl AudioTap for Blocking {
            fn on_processed_block(&self, _start: u64, _block: &AudioBlock) {
                let _ = self.entered.send(());
                let _ = self.release.lock().unwrap().recv();
            }
        }
        impl Drop for Blocking {
            fn drop(&mut self) {
                *self.dropped_on.lock().unwrap() = Some(std::thread::current().id());
            }
        }
        struct Noop;
        impl AudioTap for Noop {
            fn on_processed_block(&self, _start: u64, _block: &AudioBlock) {}
        }

        let dropped_on = Arc::new(Mutex::new(None));
        let (entered, entered_rx) = mpsc::sync_channel(1);
        let (release, release_rx) = mpsc::sync_channel(1);
        let blocking = Blocking {
            entered,
            release: Mutex::new(release_rx),
            dropped_on: dropped_on.clone(),
        };
        let tap = Arc::new(SwitchableAudioTap::default());
        tap.set(Some(Arc::new(blocking)));

        // A callback loads the current tap and blocks inside it.
        let audio = {
            let tap = tap.clone();
            std::thread::spawn(move || {
                let block = AudioBlock::new(1, 128).unwrap();
                tap.on_processed_block(0, &block);
                std::thread::current().id()
            })
        };
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        // Two replacements while the callback is in flight.
        tap.set(None);
        tap.set(Some(Arc::new(Noop)));
        release.send(()).unwrap();
        let audio_thread = audio.join().unwrap();
        // The callback has ended; nothing was freed on the audio thread.
        assert!(
            dropped_on.lock().unwrap().is_none(),
            "the retired tap was freed before the control thread reclaimed it"
        );
        drop(tap);
        assert_eq!(
            *dropped_on.lock().unwrap(),
            Some(std::thread::current().id()),
            "the retired tap must be freed on the control thread, never the audio thread"
        );
        assert_ne!(*dropped_on.lock().unwrap(), Some(audio_thread));
    }
}
