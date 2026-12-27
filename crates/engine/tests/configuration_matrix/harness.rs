//! Running a session through the engine, device-free.
//!
//! Two compilers are used, as in the product:
//!
//! * the multi-path compiler (`compile_native_paths_with_plugins_and_audio`),
//!   which the multi-input worker, REST and MCP use, and
//! * the single-chain compiler (`compile_session_at_sample_rate_with_plugins_and_audio`),
//!   which the single-endpoint worker uses for one source and one straight chain.
//!
//! Every source column gets its own constant (`drive`), so the final block of
//! an output says which sources reached it, and through which channel.
use audiorouter_domain::{EntityId, Node, NodeKind, Session};
use audiorouter_engine::{
    compile_native_paths_with_plugins_and_audio,
    compile_session_at_sample_rate_with_plugins_and_audio, AudioBlock, CompiledPathSet,
    DecodedAudio, GraphCompileError, RealtimePluginProcessor, RuntimeGeneration,
    PROCESSING_QUANTUM_FRAMES,
};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::graph::{find, is_generator, role, Role};
use crate::oracle::{columns, Column};

pub const FRAMES: usize = PROCESSING_QUANTUM_FRAMES;
pub const RATE: u32 = 48_000;
/// Quanta run before the last one is read: enough for the Limiter lookahead
/// and every ramp of the neutral settings to settle.
pub const SETTLE_QUANTA: usize = 24;

/// How a capture source delivers its level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Signal {
    /// The column's constant, every sample.
    Constant,
    /// A voiced sound (140 Hz and five harmonics) at the column's level, 6 quanta on and 6 off. Tools that
    /// learn a steady sound (denoisers, spectral gates) cannot remove it.
    Burst,
    /// The column's constant times a different factor in every quantum (see
    /// [`counted`]), so a block that is repeated, dropped, reordered or late
    /// shows as a wrong level in the quantum it lands in.
    Counted,
    /// Deterministic noise, different for every source channel and every frame
    /// (at most 25 times the column's level, so 0.1 to 0.4 at the peak): a
    /// delay of one frame, a swapped channel or a block of one source heard
    /// through another changes the samples. Used by the differential test.
    Noise,
    /// The voiced sound of [`Signal::Burst`] for the first six quanta only, then
    /// silence for a long run: what a tool still plays after the sound has stopped
    /// (the privacy-latch tails, finding F40).
    Phrase,
    /// The phrase of [`Signal::Phrase`] with quanta `from` to `to` (exclusive) replaced
    /// by silence: the microphone as it would have been had it said nothing during
    /// a privacy latch, which the sound captured while muted is compared against.
    PhraseWithGap { from: usize, to: usize },
}

/// The sample `frame` (counted from the start of the run) of a [`Signal::Noise`]
/// source channel: SplitMix64 of the frame and a key made of the node name and
/// channel, in -1 to 1.
pub fn noise(node: &str, channel: usize, frame: usize) -> f32 {
    let mut key = 0xcbf2_9ce4_8422_2325u64 ^ channel as u64;
    for byte in node.bytes() {
        key = (key ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut z = key.wrapping_add((frame as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    ((z >> 40) as f32 / (1u64 << 23) as f32) - 1.0
}

/// The factor of quantum `quantum` in a [`Signal::Counted`] run: 24 distinct
/// values (7 is coprime with 24), 1.0 to 2.15 in steps of 0.05.
pub fn counted(quantum: usize) -> f32 {
    1.0 + 0.05 * ((quantum * 7) % 24) as f32
}

/// What each source channel carries: one number per column of the session.
#[derive(Clone, Debug)]
pub struct Drive {
    pub values: Vec<f32>,
    pub signal: Signal,
}

impl Drive {
    /// Quanta a run lasts: the Limiter lookahead and every ramp settle within
    /// the first 24; a burst run shows several on/off periods.
    pub fn quanta(&self) -> usize {
        match self.signal {
            Signal::Constant | Signal::Counted | Signal::Noise => SETTLE_QUANTA,
            Signal::Burst => BURST_QUANTA,
            Signal::Phrase | Signal::PhraseWithGap { .. } => PHRASE_QUANTA,
        }
    }
}

pub const BURST_QUANTA: usize = 48;

/// Quanta of a [`Signal::Phrase`] run: long enough for a 250 ms Delay to play out.
pub const PHRASE_QUANTA: usize = 160;

/// Levels with no accidental arithmetic between them: a golden-ratio spread
/// between 0.004 and 0.016, so any two differ by far more than the tolerance
/// and no gain, Mixer volume or matrix factor of the matrix (1, 0.5, 0.25,
/// 0.75, 0.5012, 0.7079, 1.2589 ...) turns one column into another.
pub fn distinct_levels(count: usize) -> Vec<f32> {
    (0..count)
        .map(|index| {
            let spread = ((index + 1) as f64 * 0.618_033_988_749_894_9).fract();
            (0.004 + 0.012 * spread) as f32
        })
        .collect()
}

/// Drives every column with its own level.
pub fn drive_all(session: &Session) -> Drive {
    Drive {
        values: distinct_levels(columns(session).len()),
        signal: Signal::Constant,
    }
}

/// Drives only the columns of one source; the others stay silent.
pub fn drive_only(session: &Session, source: &str, signal: Signal) -> Drive {
    let all = distinct_levels(columns(session).len());
    Drive {
        values: columns(session)
            .iter()
            .zip(all)
            .map(|(column, level)| {
                if column.node.as_str() == source {
                    level
                } else {
                    0.0
                }
            })
            .collect(),
        signal,
    }
}

/// Stands in for a plugin worker: halves its input, which a test can tell
/// from both a pass-through and silence.
#[derive(Debug)]
struct HalvingPlugin;

impl RealtimePluginProcessor for HalvingPlugin {
    fn process(&self, block: &mut AudioBlock) {
        for channel in 0..block.channels() {
            for sample in block.channel_mut(channel).unwrap() {
                *sample *= 0.5;
            }
        }
    }
}

/// A plugin that also takes a side-chain: main halved plus a quarter of the
/// key (`process_with_sidechain`). Without a key it outputs silence, as a
/// real worker that needs one does.
#[derive(Debug)]
struct KeyedPlugin;

impl RealtimePluginProcessor for KeyedPlugin {
    fn process(&self, block: &mut AudioBlock) {
        block.clear();
    }

    fn process_with_sidechain(&self, main: &mut AudioBlock, key: Option<&AudioBlock>) {
        let Some(key) = key else {
            main.clear();
            return;
        };
        for channel in 0..main.channels() {
            let key_channel = channel.min(key.channels() - 1);
            let keys = key.channel(key_channel).unwrap().to_vec();
            for (sample, key) in main.channel_mut(channel).unwrap().iter_mut().zip(keys) {
                *sample = 0.5 * *sample + 0.25 * key;
            }
        }
    }
}

/// A plugin that reports 128 frames of latency and really delays by them:
/// each block comes out one quantum late, the first as silence.
#[derive(Debug, Default)]
struct LatentPlugin(std::sync::Mutex<Vec<Vec<f32>>>);

impl RealtimePluginProcessor for LatentPlugin {
    fn process(&self, block: &mut AudioBlock) {
        let mut held = self.0.lock().unwrap();
        if held.is_empty() {
            *held = vec![vec![0.0; FRAMES]; block.channels()];
        }
        for channel in 0..block.channels() {
            let samples = block.channel_mut(channel).unwrap();
            let current = samples.to_vec();
            samples.copy_from_slice(&held[channel]);
            held[channel] = current;
        }
    }

    fn latency_samples(&self) -> u32 {
        FRAMES as u32
    }
}

/// A plugin like the runtime bridge: each block comes out one quantum late,
/// the live read of its delay is zero until the first block has gone in (and
/// grows with every late answer on a real bridge), while the figure to line a
/// route up by is always the quantum its pipeline holds.
#[derive(Debug, Default)]
struct PipelinedPlugin {
    held: std::sync::Mutex<Vec<Vec<f32>>>,
    started: std::sync::atomic::AtomicBool,
}

impl RealtimePluginProcessor for PipelinedPlugin {
    fn process(&self, block: &mut AudioBlock) {
        self.started
            .store(true, std::sync::atomic::Ordering::Release);
        let mut held = self.held.lock().unwrap();
        if held.is_empty() {
            *held = vec![vec![0.0; FRAMES]; block.channels()];
        }
        for channel in 0..block.channels() {
            let samples = block.channel_mut(channel).unwrap();
            let current = samples.to_vec();
            samples.copy_from_slice(&held[channel]);
            held[channel] = current;
        }
    }

    fn latency_samples(&self) -> u32 {
        if self.started.load(std::sync::atomic::Ordering::Acquire) {
            FRAMES as u32
        } else {
            0
        }
    }

    fn alignment_latency_samples(&self) -> u32 {
        FRAMES as u32
    }
}

/// Stands in for an instrument worker holding a note: ignores its silent
/// input and plays a constant per channel.
#[derive(Debug)]
struct HeldNote(Vec<f32>);

impl RealtimePluginProcessor for HeldNote {
    fn process(&self, block: &mut AudioBlock) {
        for channel in 0..block.channels() {
            let level = self.0.get(channel).copied().unwrap_or(0.0);
            block.channel_mut(channel).unwrap().fill(level);
        }
    }
}

pub type Workers = HashMap<EntityId, Arc<dyn RealtimePluginProcessor>>;
pub type Media = HashMap<String, Arc<DecodedAudio>>;

/// Frames of the stand-in audio file and Soundboard sound.
pub const FILE_FRAMES: usize = 640;
/// Frames of the stand-in Soundboard sound: longer than the longest run.
pub const SOUND_FRAMES: usize = 6_400;

fn column_level(columns: &[Column], drive: &Drive, node: &str, channel: usize) -> f32 {
    columns
        .iter()
        .position(|column| column.node.as_str() == node && column.channel == channel)
        .map_or(0.0, |index| drive.values[index])
}

/// The stand-in workers and decoded files a session needs, so every source
/// kind and the Plugin tool can compile with no device and no installed plugin.
pub fn bindings(session: &Session, drive: &Drive) -> (Workers, Media) {
    let columns = columns(session);
    let mut workers = Workers::new();
    let mut media = Media::new();
    for node in &session.nodes {
        let width = node
            .ports
            .first()
            .map_or(2, |port| usize::from(port.channels));
        match node.kind {
            NodeKind::Plugin => {
                let worker: Arc<dyn RealtimePluginProcessor> = match node.id.as_str() {
                    "keyed" => Arc::new(KeyedPlugin),
                    "latent" => Arc::new(LatentPlugin::default()),
                    "pipelined" => Arc::new(PipelinedPlugin::default()),
                    _ => Arc::new(HalvingPlugin),
                };
                workers.insert(node.id.clone(), worker);
            }
            NodeKind::Instrument => {
                let levels = (0..width)
                    .map(|channel| column_level(&columns, drive, node.id.as_str(), channel))
                    .collect();
                workers.insert(node.id.clone(), Arc::new(HeldNote(levels)));
            }
            NodeKind::AudioFile | NodeKind::Soundboard => {
                // A file loops, so it is made shorter than the run (5 quanta): one
                // that does not loop falls silent before the last quantum. A
                // Soundboard sound plays once, so it must outlast the run.
                let frames = if node.kind == NodeKind::AudioFile {
                    FILE_FRAMES
                } else {
                    SOUND_FRAMES
                };
                let mut samples = Vec::with_capacity(width * frames);
                for _ in 0..frames {
                    for channel in 0..width {
                        samples.push(column_level(&columns, drive, node.id.as_str(), channel));
                    }
                }
                media.insert(
                    format!("media-{}", node.id.as_str()),
                    Arc::new(DecodedAudio {
                        channels: width,
                        sample_rate_hz: RATE,
                        samples: samples.into(),
                    }),
                );
            }
            // An impulse response that is a single 1.0: the filter then passes
            // the sound, and only its own delay shows.
            NodeKind::FirFilter => {
                if let Some(id) = node.parameters.get("mediaId").and_then(|v| v.as_str()) {
                    let mut samples = vec![0.0; 256];
                    samples[0] = 1.0;
                    media.insert(
                        id.to_owned(),
                        Arc::new(DecodedAudio {
                            channels: 1,
                            sample_rate_hz: RATE,
                            samples: samples.into(),
                        }),
                    );
                }
            }
            _ => {}
        }
    }
    (workers, media)
}

/// What an output carried in one quantum: one slice of samples per channel.
pub type Block = Vec<Vec<f32>>;

/// The block of every output (sinks and Recorders) in one quantum, by node ID.
pub type Outputs = BTreeMap<String, Block>;

/// What every quantum of a run delivered, oldest first.
#[derive(Clone, Debug, Default)]
pub struct Run {
    pub quanta: Vec<Outputs>,
}

impl Run {
    /// The last quantum: where every ramp has settled.
    pub fn last(&self) -> &Outputs {
        self.quanta.last().expect("a run has quanta")
    }

    /// One output's samples, one slice per channel, across the whole run.
    pub fn stream(&self, id: &str) -> Option<Block> {
        let first = self.quanta.first()?.get(id)?;
        let mut stream = vec![Vec::new(); first.len()];
        for quantum in &self.quanta {
            for (channel, samples) in quantum.get(id)?.iter().enumerate() {
                stream[channel].extend_from_slice(samples);
            }
        }
        Some(stream)
    }
}

/// Why a session did not play: the compiler said no, or the audio failed
/// while it ran. Only the first can be a documented refusal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunError {
    Compile {
        /// The `GraphCompileError` variant.
        kind: &'static str,
        /// The first node of the path the engine names ("path 2 (starting at
        /// "x")"), when it names one.
        start: Option<String>,
        text: String,
    },
    Process(String),
}

impl RunError {
    pub fn is_compile(&self) -> bool {
        matches!(self, RunError::Compile { .. })
    }
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::Compile { text, .. } => f.write_str(text),
            RunError::Process(text) => write!(f, "process: {text}"),
        }
    }
}

fn compile_error(error: GraphCompileError) -> RunError {
    let text = format!("{error:?}");
    let (kind, start) = match &error {
        GraphCompileError::InvalidGraph(_) => ("InvalidGraph", None),
        GraphCompileError::UnsupportedTopology => ("UnsupportedTopology", None),
        GraphCompileError::UnsupportedPath(message) => (
            "UnsupportedPath",
            message
                .split_once("starting at \"")
                .and_then(|(_, rest)| rest.split_once('"'))
                .map(|(name, _)| name.to_owned()),
        ),
        GraphCompileError::InvalidSampleRate => ("InvalidSampleRate", None),
        GraphCompileError::MissingAudioMedia(_) => ("MissingAudioMedia", None),
    };
    RunError::Compile { kind, start, text }
}

static RUN_SERIAL: AtomicUsize = AtomicUsize::new(0);

/// A copy of `session` with an ID no earlier compile used. Duck levels and
/// Time Shift buffers are shared by session ID, so a second compile of the
/// same ID would hear the first one's state.
pub fn fresh(session: &Session) -> Session {
    let mut copy = session.clone();
    copy.id = EntityId::new(format!(
        "cmrun-{}",
        RUN_SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    copy
}

pub fn compile_multi(session: &Session, drive: &Drive) -> Result<CompiledPathSet, RunError> {
    let session = fresh(session);
    let (workers, media) = bindings(&session, drive);
    compile_native_paths_with_plugins_and_audio(
        &session,
        RuntimeGeneration::new(1),
        &workers,
        &media,
    )
    .map_err(compile_error)
}

thread_local! {
    static ALIGNMENT_RULE: std::cell::Cell<audiorouter_engine::AlignmentRule> =
        const { std::cell::Cell::new(audiorouter_engine::DEFAULT_ALIGNMENT_RULE) };
}

/// Runs `run` with the connected-Mixer compiler (`compile_choosing` with
/// `connected`) set to `rule`: the product's shared-source reading of GRAPH-10
/// or the literal one. The setting is the thread's own and ends with `run`.
pub fn with_alignment_rule<R>(
    rule: audiorouter_engine::AlignmentRule,
    run: impl FnOnce() -> R,
) -> R {
    let before = ALIGNMENT_RULE.with(|cell| cell.replace(rule));
    let result = run();
    ALIGNMENT_RULE.with(|cell| cell.set(before));
    result
}

/// A session compiled by one of the two dispatches, with the copy it was
/// compiled from (its ID is the one the shared Duck and Time Shift registries
/// know it by).
pub struct Compiled {
    pub session: Session,
    pub set: CompiledPathSet,
}

/// Compiles `session` as the product does (`connected` false) or with every
/// path given to the connected-Mixer compiler (`connected` true), under an ID
/// of its own and with stand-in workers of its own. With `keep_id` the session
/// keeps the ID it has: a live edit of a running route does.
pub fn compile_choosing(
    session: &Session,
    drive: &Drive,
    connected: bool,
    keep_id: bool,
) -> Result<Compiled, RunError> {
    let session = if keep_id {
        session.clone()
    } else {
        fresh(session)
    };
    let (workers, media) = bindings(&session, drive);
    let generation = RuntimeGeneration::new(1);
    let set = if connected {
        audiorouter_engine::compile_native_paths_always_connected_with_rule_for_differential_tests(
            &session,
            generation,
            &workers,
            &media,
            ALIGNMENT_RULE.with(std::cell::Cell::get),
        )
    } else {
        // The dispatch the product had before WP4 stage 4c (the "A" side of
        // the differential); the product itself is the connected compiler now.
        audiorouter_engine::compile_native_paths_with_legacy_dispatch_for_differential_tests(
            &session, generation, &workers, &media,
        )
    }
    .map_err(compile_error)?;
    Ok(Compiled { session, set })
}

/// Presses Play on every generator, through the handles the control plane uses.
pub fn start_generators(set: &CompiledPathSet, session: &Session) {
    for path in set.paths() {
        for node in &session.nodes {
            match node.kind {
                NodeKind::TestSignal => {
                    if let Some(source) = path.test_signal_source_for_node(&node.id) {
                        source.play();
                    }
                }
                NodeKind::AudioFile => {
                    if let Some(source) = path.audio_file_source_for_node(&node.id) {
                        source.play();
                    }
                }
                NodeKind::Soundboard => {
                    if let Some(board) = path.soundboard_for_node(&node.id) {
                        board.trigger(0);
                    }
                }
                // Sounds as soon as its worker holds a note.
                NodeKind::Instrument => {}
                _ => assert!(
                    !is_generator(node.kind),
                    "{:?} needs a start rule",
                    node.kind
                ),
            }
        }
    }
}

/// Compiles `session` with the multi-path compiler and plays it.
pub fn play_multi(session: &Session, drive: &Drive) -> Result<Run, RunError> {
    let session = fresh(session);
    let set = compile_multi(&session, drive)?;
    play_set(&set, &session, drive)
}

pub fn play_set(set: &CompiledPathSet, session: &Session, drive: &Drive) -> Result<Run, RunError> {
    start_generators(set, session);
    let columns = columns(session);
    let mut run = Run::default();
    for quantum in 0..drive.quanta() {
        let mut last = Outputs::new();
        for path in set.paths() {
            let inputs = path
                .input_node_ids()
                .iter()
                .map(|id| capture_block(session, &columns, drive, id.as_str(), quantum))
                .collect::<Vec<_>>();
            let mut scratch = AudioBlock::new(path.mixer_channels(), FRAMES).unwrap();
            let mut outputs = path
                .output_node_ids()
                .iter()
                .map(|id| {
                    let width = usize::from(
                        find(session, id.as_str())
                            .ports
                            .iter()
                            .find(|port| port.name == "in")
                            .expect("an output has an input port")
                            .channels,
                    );
                    AudioBlock::new(width, FRAMES).unwrap()
                })
                .collect::<Vec<_>>();
            path.process(
                &inputs,
                &mut scratch,
                &mut outputs.iter_mut().collect::<Vec<_>>(),
            )
            .map_err(|error| RunError::Process(format!("{error:?}")))?;
            for (id, block) in path.output_node_ids().iter().zip(&outputs) {
                last.insert(id.as_str().to_owned(), read(block));
            }
        }
        run.quanta.push(last);
    }
    Ok(run)
}

/// The block a device delivers for a source in one quantum: its columns'
/// constants, or the burst tone at their level. A generator gets silence; it
/// renders its own sound.
pub fn capture_block(
    session: &Session,
    columns: &[Column],
    drive: &Drive,
    id: &str,
    quantum: usize,
) -> AudioBlock {
    let node = find(session, id);
    // The width of the node's first output port: what the compiler expects of
    // the block of an input, a generator, or an unfed root that carries silence
    // (an Output Switch's ports are `a` and `b`).
    let width = node
        .ports
        .iter()
        .find(|port| port.direction == audiorouter_domain::PortDirection::Output)
        .map_or(2, |port| usize::from(port.channels));
    let mut block = AudioBlock::new(width, FRAMES).unwrap();
    if !is_generator(node.kind) {
        for channel in 0..width {
            let level = column_level(columns, drive, id, channel);
            let samples = block.channel_mut(channel).unwrap();
            match drive.signal {
                Signal::Constant => samples.fill(level),
                Signal::Counted => samples.fill(level * counted(quantum)),
                Signal::Noise => {
                    for (frame, sample) in samples.iter_mut().enumerate() {
                        *sample = level * 25.0 * noise(id, channel, quantum * FRAMES + frame);
                    }
                }
                Signal::Burst | Signal::Phrase | Signal::PhraseWithGap { .. } => {
                    let on = match drive.signal {
                        Signal::Burst => (quantum / 6) % 2 == 0,
                        Signal::PhraseWithGap { from, to } => {
                            quantum < 6 && !(from..to).contains(&quantum)
                        }
                        _ => quantum < 6,
                    };
                    for (frame, sample) in samples.iter_mut().enumerate() {
                        let n = (quantum * FRAMES + frame) as f64;
                        *sample = if on {
                            let phase = std::f64::consts::TAU * 140.0 * n / f64::from(RATE);
                            let voiced: f64 = (1..=6)
                                .map(|h| (phase * f64::from(h)).sin() / f64::from(h))
                                .sum();
                            // Louder than the constants: this run only asks for energy.
                            level * (10.0 * voiced) as f32
                        } else {
                            0.0
                        };
                    }
                }
            }
        }
    }
    block
}

pub fn read(block: &AudioBlock) -> Block {
    (0..block.channels())
        .map(|channel| block.channel(channel).unwrap().to_vec())
        .collect()
}

/// The one capture source of a session that has exactly one device input and
/// exactly one output, and that output: what the single-endpoint worker is
/// handed. `None` for every other shape.
pub fn single_endpoint_pair(session: &Session) -> Option<(&Node, &Node)> {
    let mut sources = session
        .nodes
        .iter()
        .filter(|node| role(node.kind) == Role::Source && !is_generator(node.kind));
    let mut sinks = session
        .nodes
        .iter()
        .filter(|node| role(node.kind) == Role::Sink);
    let (source, sink) = (sources.next()?, sinks.next()?);
    let others = session
        .nodes
        .iter()
        .any(|node| role(node.kind) == Role::Source && is_generator(node.kind));
    (sources.next().is_none() && sinks.next().is_none() && !others).then_some((source, sink))
}

/// Plays a session through the single-chain compiler: the one capture source
/// fed with its constants, the block it processes the source's width, as the
/// endpoint worker hands it. Returns what that block holds after the chain,
/// keyed by the output's ID.
pub fn play_single(session: &Session, drive: &Drive) -> Result<Run, RunError> {
    let session = fresh(session);
    let (workers, media) = bindings(&session, drive);
    let graph = compile_session_at_sample_rate_with_plugins_and_audio(
        &session,
        RuntimeGeneration::new(1),
        RATE,
        &workers,
        &media,
    )
    .map_err(compile_error)?;
    let columns = columns(&session);
    let (source, sink) = single_endpoint_pair(&session).ok_or_else(|| RunError::Compile {
        kind: "NotSingle",
        start: None,
        text: "the single-chain run needs one device input and one output".to_owned(),
    })?;
    let mut run = Run::default();
    for quantum in 0..drive.quanta() {
        let mut block = capture_block(&session, &columns, drive, source.id.as_str(), quantum);
        graph.process(&mut block);
        let mut outputs = Outputs::new();
        outputs.insert(sink.id.as_str().to_owned(), read(&block));
        run.quanta.push(outputs);
    }
    Ok(run)
}

/// What the stand-in workers and files of `session` tell the alignment plan:
/// each plugin's reported latency and whether each FIR Filter's impulse
/// response is loaded. The same facts the compile in `compile_choosing` uses,
/// so a check can count a tool's latency as the planner did.
pub fn alignment_facts(
    session: &Session,
    drive: &Drive,
) -> HashMap<EntityId, audiorouter_engine::AlignmentFacts> {
    let (workers, media) = bindings(session, drive);
    session
        .nodes
        .iter()
        .map(|node| {
            let facts = audiorouter_engine::AlignmentFacts {
                plugin_latency_samples: workers
                    .get(&node.id)
                    .map_or(0, |worker| worker.alignment_latency_samples()),
                media_loaded: node
                    .parameters
                    .get("mediaId")
                    .and_then(|value| value.as_str())
                    .is_some_and(|id| media.contains_key(id)),
                ..Default::default()
            };
            (node.id.clone(), facts)
        })
        .collect()
}
