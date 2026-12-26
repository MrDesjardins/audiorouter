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
    DecodedAudio, RealtimePluginProcessor, RuntimeGeneration, PROCESSING_QUANTUM_FRAMES,
};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::graph::{find, is_generator, role, Role};
use crate::oracle::{columns, Column};

pub const FRAMES: usize = PROCESSING_QUANTUM_FRAMES;
pub const RATE: u32 = 48_000;
/// Quanta run before the last one is read: enough for the Limiter lookahead
/// and every ramp of the neutral settings to settle.
pub const SETTLE_QUANTA: usize = 24;

/// What each source channel carries: one number per column of the session.
#[derive(Clone, Debug)]
pub struct Drive {
    pub values: Vec<f32>,
}

/// Levels that sum without ambiguity: each column is a distinct binary
/// multiple of a base, so the output value names exactly which columns
/// reached it. The largest sum of five columns stays well below the
/// thresholds of the neutral compressor and limiter settings.
pub fn distinct_levels(count: usize) -> Vec<f32> {
    (0..count)
        .map(|index| {
            if count <= 5 {
                0.005 * f32::from(1u16 << index)
            } else {
                0.01 + 0.0011 * index as f32
            }
        })
        .collect()
}

/// Drives every column with its own level.
pub fn drive_all(session: &Session) -> Drive {
    Drive {
        values: distinct_levels(columns(session).len()),
    }
}

/// Drives only the columns of one source; the others stay silent.
pub fn drive_only(session: &Session, source: &str) -> Drive {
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

type Workers = HashMap<EntityId, Arc<dyn RealtimePluginProcessor>>;
type Media = HashMap<String, Arc<DecodedAudio>>;

fn column_level(columns: &[Column], drive: &Drive, node: &str, channel: usize) -> f32 {
    columns
        .iter()
        .position(|column| column.node.as_str() == node && column.channel == channel)
        .map_or(0.0, |index| drive.values[index])
}

/// The stand-in workers and decoded files a session needs, so every source
/// kind and the Plugin tool can compile with no device and no installed plugin.
fn bindings(session: &Session, drive: &Drive) -> (Workers, Media) {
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
                workers.insert(node.id.clone(), Arc::new(HalvingPlugin));
            }
            NodeKind::Instrument => {
                let levels = (0..width)
                    .map(|channel| column_level(&columns, drive, node.id.as_str(), channel))
                    .collect();
                workers.insert(node.id.clone(), Arc::new(HeldNote(levels)));
            }
            NodeKind::AudioFile | NodeKind::Soundboard => {
                let mut samples = Vec::with_capacity(width * 4_800);
                for _ in 0..4_800 {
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
            _ => {}
        }
    }
    (workers, media)
}

/// What an output carried in the last quantum: one slice of samples per channel.
pub type Block = Vec<Vec<f32>>;

/// The last quantum of every output (sinks and Recorders), by node ID.
pub type Outputs = BTreeMap<String, Block>;

pub fn compile_multi(session: &Session, drive: &Drive) -> Result<CompiledPathSet, String> {
    let (workers, media) = bindings(session, drive);
    compile_native_paths_with_plugins_and_audio(
        session,
        RuntimeGeneration::new(1),
        &workers,
        &media,
    )
    .map_err(|error| format!("{error:?}"))
}

/// Presses Play on every generator, through the handles the control plane uses.
fn start_generators(set: &CompiledPathSet, session: &Session) {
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
pub fn play_multi(session: &Session, drive: &Drive) -> Result<Outputs, String> {
    let set = compile_multi(session, drive)?;
    play_set(&set, session, drive)
}

pub fn play_set(
    set: &CompiledPathSet,
    session: &Session,
    drive: &Drive,
) -> Result<Outputs, String> {
    start_generators(set, session);
    let columns = columns(session);
    let mut last = Outputs::new();
    for _ in 0..SETTLE_QUANTA {
        for path in set.paths() {
            let inputs = path
                .input_node_ids()
                .iter()
                .map(|id| capture_block(session, &columns, drive, id.as_str()))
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
            .map_err(|error| format!("process: {error:?}"))?;
            for (id, block) in path.output_node_ids().iter().zip(&outputs) {
                last.insert(id.as_str().to_owned(), read(block));
            }
        }
    }
    Ok(last)
}

/// The block a device delivers for a source: its columns' constants. A
/// generator gets silence; it renders its own sound.
fn capture_block(session: &Session, columns: &[Column], drive: &Drive, id: &str) -> AudioBlock {
    let node = find(session, id);
    let width = node
        .ports
        .iter()
        .find(|port| port.name == "out")
        .map_or(2, |port| usize::from(port.channels));
    let mut block = AudioBlock::new(width, FRAMES).unwrap();
    if !is_generator(node.kind) {
        for channel in 0..width {
            block
                .channel_mut(channel)
                .unwrap()
                .fill(column_level(columns, drive, id, channel));
        }
    }
    block
}

fn read(block: &AudioBlock) -> Block {
    (0..block.channels())
        .map(|channel| block.channel(channel).unwrap().to_vec())
        .collect()
}

/// Plays `session` through the single-chain compiler: one capture source, fed
/// with its constants, through one straight chain. The block it processes is
/// the source's width, as the endpoint worker hands it. Returns what the
/// chain delivers to its end, keyed by that node's ID.
pub fn play_single(session: &Session, drive: &Drive) -> Result<Outputs, String> {
    let (workers, media) = bindings(session, drive);
    let graph = compile_session_at_sample_rate_with_plugins_and_audio(
        session,
        RuntimeGeneration::new(1),
        RATE,
        &workers,
        &media,
    )
    .map_err(|error| format!("{error:?}"))?;
    let columns = columns(session);
    let source = session
        .nodes
        .iter()
        .find(|node| role(node.kind) == Role::Source && !is_generator(node.kind))
        .ok_or("single-chain run needs a capture source")?;
    let end = chain_end(session).ok_or("single-chain run needs a chain end")?;
    let mut last = None;
    for _ in 0..SETTLE_QUANTA {
        let mut block = capture_block(session, &columns, drive, source.id.as_str());
        graph.process(&mut block);
        last = Some(read(&block));
    }
    let mut outputs = Outputs::new();
    outputs.insert(end.id.as_str().to_owned(), last.unwrap());
    Ok(outputs)
}

/// The node no enabled connection leaves, which a straight chain delivers to.
fn chain_end(session: &Session) -> Option<&Node> {
    session.nodes.iter().find(|node| {
        matches!(role(node.kind), Role::Sink)
            && !session
                .edges
                .iter()
                .any(|edge| edge.enabled && edge.source_node == node.id)
    })
}
