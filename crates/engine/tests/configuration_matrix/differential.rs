//! Differential test (configuration review, WP4 stage 4a).
//!
//! WP4 wants every path of a session to go through the connected-Mixer
//! compiler (`connected_mixers::compile`), because `compile_path_graph` refuses
//! many sensible routes. This file measures what that would change, without
//! changing anything: every graph of the matrix that plays today through
//! `compile_path_graph` ("A", as shipped) is compiled again with every path
//! forced to the connected compiler ("B"), driven with the same input, and
//! compared.
//!
//! Compared, for each graph that A plays:
//!
//! * whether B compiles, and whether it then processes;
//! * the input and output node IDs of the set and of every path, as a set and
//!   in order (the control plane binds devices by that order);
//! * `mixer_channels()` of every path;
//! * every sample of every output in every quantum, from the first, bit for bit;
//! * the meter of every node (`meter_snapshot_for_node`), the levels published
//!   for Duck triggers (`link_node_levels`) and the dynamics telemetry;
//! * through `RealtimeMixerFanout`, which the product uses: an input muted, the
//!   privacy mute, and a live edit (`replace_paths`) of a source, a tool and a
//!   Mixer, with the audio before and after it.
//!
//! Every difference is classified by the named list in [`KNOWN`]. A difference
//! that no entry explains fails the test, and so does an entry that no longer
//! matches, a changed count and an example that no longer differs.
use audiorouter_domain::{NodeKind, Session};
use audiorouter_engine::{
    shipped_compiler_split_for_differential_tests, AudioBlock, AudioBlockRing, CompiledPathSet,
    RealtimeMixerFanout, SourceTransport,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::graph::{describe, find, role, Role};
use crate::harness::{
    capture_block, compile_choosing, play_set, read, start_generators, Block, Compiled, Drive,
    Outputs, Run, RunError, Signal, FRAMES,
};
use crate::oracle::columns;

/// What kind of thing differed.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Hash)]
pub enum Kind {
    /// A plays, B does not compile.
    BRefuses,
    /// A plays, B compiles and then fails while processing.
    BFailsWhileProcessing,
    PathCount,
    /// The set of input (or output) node IDs, of the set or of a path.
    InputIds,
    OutputIds,
    /// The same IDs in another order.
    InputOrder,
    OutputOrder,
    /// `mixer_channels()` of a path.
    MixerChannels,
    /// A sample of an output.
    Samples,
    /// A node's meter reads another value, or exists in one only.
    Meter,
    /// The level a node publishes for a Duck.
    PublishedLevel,
    /// Dynamics telemetry of a tool.
    Telemetry,
    /// Audio while an input is muted (`RealtimeMixerFanout`).
    MuteSamples,
    /// Audio under the privacy mute.
    PrivacySamples,
    /// `replace_paths` accepts in one and refuses in the other.
    ReplaceOutcome,
    /// Audio around a live edit that both accept.
    LiveSamples,
    /// B plays more sound than A in a mute or privacy scenario: never excused
    /// (a muted microphone or a privacy latch that lets sound through).
    LouderAfterMute,
}

/// One difference: its kind and the words that say how.
#[derive(Clone, Debug)]
pub struct Difference {
    pub kind: Kind,
    pub detail: String,
}

fn difference(kind: Kind, detail: impl Into<String>) -> Difference {
    Difference {
        kind,
        detail: detail.into(),
    }
}

/// What the whole comparison of one graph found.
#[derive(Clone, Debug)]
pub enum Outcome {
    /// Not compared: no path goes through `compile_path_graph`, or A refuses
    /// or fails (counted separately).
    Skipped(Skip),
    /// Compared, nothing differed.
    Same,
    Differs(Vec<Difference>),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Skip {
    /// No path of the session goes through `compile_path_graph`.
    OnlyConnected,
    /// A refuses the session.
    ARefuses,
    /// A compiles and then fails while processing (F32, F34).
    AFailsWhileProcessing,
}

/// The drive of the differential runs.
pub fn noise_drive(session: &Session) -> Drive {
    Drive {
        values: crate::harness::distinct_levels(columns(session).len()),
        signal: Signal::Noise,
    }
}

fn ids(list: &[audiorouter_domain::EntityId]) -> Vec<String> {
    list.iter().map(|id| id.as_str().to_owned()).collect()
}

fn compare_ids(
    what: &str,
    a: &[String],
    b: &[String],
    set: Kind,
    order: Kind,
    found: &mut Vec<Difference>,
) {
    let (sa, sb): (BTreeSet<_>, BTreeSet<_>) = (a.iter().collect(), b.iter().collect());
    if sa != sb {
        found.push(difference(set, format!("{what}: A {a:?}, B {b:?}")));
    } else if a != b {
        found.push(difference(order, format!("{what}: A {a:?}, B {b:?}")));
    }
}

/// The IDs, widths and mixer width of two compiled sets.
fn compare_shape(a: &CompiledPathSet, b: &CompiledPathSet, found: &mut Vec<Difference>) {
    if a.path_count() != b.path_count() {
        found.push(difference(
            Kind::PathCount,
            format!("A {} paths, B {}", a.path_count(), b.path_count()),
        ));
        return;
    }
    compare_ids(
        "set inputs",
        &ids(a.input_node_ids()),
        &ids(b.input_node_ids()),
        Kind::InputIds,
        Kind::InputOrder,
        found,
    );
    compare_ids(
        "set outputs",
        &ids(a.output_node_ids()),
        &ids(b.output_node_ids()),
        Kind::OutputIds,
        Kind::OutputOrder,
        found,
    );
    for (index, (pa, pb)) in a.paths().iter().zip(b.paths()).enumerate() {
        compare_ids(
            &format!("path {index} inputs"),
            &ids(pa.input_node_ids()),
            &ids(pb.input_node_ids()),
            Kind::InputIds,
            Kind::InputOrder,
            found,
        );
        compare_ids(
            &format!("path {index} outputs"),
            &ids(pa.output_node_ids()),
            &ids(pb.output_node_ids()),
            Kind::OutputIds,
            Kind::OutputOrder,
            found,
        );
        if pa.mixer_channels() != pb.mixer_channels() {
            found.push(difference(
                Kind::MixerChannels,
                format!(
                    "path {index}: A {}, B {}",
                    pa.mixer_channels(),
                    pb.mixer_channels()
                ),
            ));
        }
    }
}

/// How two blocks differ: `None` when every sample is bit-identical.
fn block_difference(a: &Block, b: &Block) -> Option<String> {
    if a.len() != b.len() {
        return Some(format!("{} channels against {}", a.len(), b.len()));
    }
    for (channel, (ca, cb)) in a.iter().zip(b).enumerate() {
        if ca.len() != cb.len() {
            return Some(format!(
                "channel {channel}: {} frames against {}",
                ca.len(),
                cb.len()
            ));
        }
        let mut worst = (0usize, 0.0f32);
        for (frame, (x, y)) in ca.iter().zip(cb).enumerate() {
            if x.to_bits() != y.to_bits() {
                let gap = (x - y).abs();
                if gap > worst.1 || worst.1 == 0.0 {
                    worst = (frame, gap);
                }
            }
        }
        if worst.1 > 0.0 || ca.iter().zip(cb).any(|(x, y)| x.to_bits() != y.to_bits()) {
            return Some(format!(
                "channel {channel}: largest gap {:e} at frame {}",
                worst.1, worst.0
            ));
        }
    }
    None
}

/// The first quantum and output where two runs differ, and how.
fn compare_runs(what: &str, kind: Kind, a: &Run, b: &Run, found: &mut Vec<Difference>) {
    if a.quanta.len() != b.quanta.len() {
        found.push(difference(
            kind,
            format!(
                "{what}: {} quanta against {}",
                a.quanta.len(),
                b.quanta.len()
            ),
        ));
        return;
    }
    for (quantum, (qa, qb)) in a.quanta.iter().zip(&b.quanta).enumerate() {
        let keys_a: Vec<_> = qa.keys().collect();
        let keys_b: Vec<_> = qb.keys().collect();
        if keys_a != keys_b {
            found.push(difference(
                kind,
                format!("{what}: quantum {quantum} outputs A {keys_a:?}, B {keys_b:?}"),
            ));
            return;
        }
        for (id, block) in qa {
            if let Some(how) = block_difference(block, &qb[id]) {
                found.push(difference(
                    kind,
                    format!("{what}: quantum {quantum}, output {id}: {how}"),
                ));
                return;
            }
        }
    }
}

/// Meters, published levels and telemetry after both sets have played the
/// same input.
fn compare_observers(a: &Compiled, b: &Compiled, found: &mut Vec<Difference>) {
    let snapshot = |compiled: &Compiled, id: &audiorouter_domain::EntityId| {
        compiled
            .set
            .paths()
            .iter()
            .find_map(|path| path.meter_snapshot_for_node(id))
    };
    let telemetry = |compiled: &Compiled, id: &audiorouter_domain::EntityId| {
        compiled
            .set
            .paths()
            .iter()
            .find_map(|path| path.processor_telemetry_for_node(id))
    };
    let mut meters = Vec::new();
    let mut telemetries = Vec::new();
    for node in &a.session.nodes {
        let (ma, mb) = (snapshot(a, &node.id), snapshot(b, &node.id));
        if ma != mb {
            meters.push(format!(
                "{}: A {}, B {}",
                node.id.as_str(),
                ma.map_or("none".to_owned(), |m| format!(
                    "peak {} rms {}",
                    m.peak_abs, m.channel_rms[0]
                )),
                mb.map_or("none".to_owned(), |m| format!(
                    "peak {} rms {}",
                    m.peak_abs, m.channel_rms[0]
                )),
            ));
        }
        let (ta, tb) = (telemetry(a, &node.id), telemetry(b, &node.id));
        if ta != tb {
            telemetries.push(format!("{}: A {ta:?}, B {tb:?}", node.id.as_str()));
        }
    }
    if !meters.is_empty() {
        found.push(difference(Kind::Meter, meters.join("; ")));
    }
    if !telemetries.is_empty() {
        found.push(difference(Kind::Telemetry, telemetries.join("; ")));
    }
    let levels_a =
        audiorouter_engine::published_node_levels_for_differential_tests(a.session.id.as_str());
    let levels_b =
        audiorouter_engine::published_node_levels_for_differential_tests(b.session.id.as_str());
    if levels_a != levels_b {
        let names = |levels: &[(String, f32)]| {
            levels
                .iter()
                .map(|(node, level)| format!("{node}={level}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        found.push(difference(
            Kind::PublishedLevel,
            format!("A [{}], B [{}]", names(&levels_a), names(&levels_b)),
        ));
    }
}

/// Compares the two dispatches on one session, played statically.
pub fn compare_static(session: &Session) -> Outcome {
    match shipped_compiler_split_for_differential_tests(session) {
        None | Some((0, 0)) => return Outcome::Skipped(Skip::ARefuses),
        Some((0, _)) => return Outcome::Skipped(Skip::OnlyConnected),
        Some(_) => {}
    }
    let drive = noise_drive(session);
    let Ok(a) = compile_choosing(session, &drive, false, false) else {
        return Outcome::Skipped(Skip::ARefuses);
    };
    let Ok(run_a) = play_set(&a.set, &a.session, &drive) else {
        return Outcome::Skipped(Skip::AFailsWhileProcessing);
    };
    let mut found = Vec::new();
    let b = match compile_choosing(session, &drive, true, false) {
        Ok(b) => b,
        Err(error) => {
            return Outcome::Differs(vec![difference(Kind::BRefuses, error.to_string())]);
        }
    };
    compare_shape(&a.set, &b.set, &mut found);
    match play_set(&b.set, &b.session, &drive) {
        Ok(run_b) => {
            compare_runs("static run", Kind::Samples, &run_a, &run_b, &mut found);
            compare_observers(&a, &b, &mut found);
        }
        Err(error) => found.push(difference(Kind::BFailsWhileProcessing, error.to_string())),
    }
    if found.is_empty() {
        Outcome::Same
    } else {
        Outcome::Differs(found)
    }
}

/// Per corpus: the sessions the shipped dispatch plays, how many of them have
/// feed delay lines (feeds that share a source, or a class of sources, with
/// another feed: GRAPH-10), and how many of those really wait. Only layer b has
/// any that wait: eight routes where the same source reaches one Mixer, or two
/// converging Mixers, at different latencies; every other corpus plays on time,
/// so the shipped timing of those is unchanged (stage 4b, plan).
///
/// Review round 1 changed three lines, each for one stated reason, and added
/// no session that waits: an Input Switch is no longer a special case, so its
/// two sides keep a line only when they carry a source in common (layer i lost
/// 76, 75, 81 and 66 lines, named sessions lost the 40 that were all switches,
/// layer b lost 11 lines and 5 waits); and a feed that lets nothing through (an
/// input volume of 0, an off or bypassed Mixer) is not tied to a live feed, so
/// it no longer makes the live one wait (layer b lost 3 more waits, for 8 in
/// all). Layer a is untouched: it has neither.
///
/// WP4 stage 4c, step 1: the connected compiler no longer refuses a route whose
/// outputs are all off (F18), an unfed root (F21) or an off Output Switch with
/// nothing after it (F38). Those routes (with two or more Mixers or switches;
/// with fewer, the shipped compiler already played them) now play silence, so
/// the played counts grew by exactly the sessions the matrix counted as F18
/// (the straight chains: 729 and 3 x 1,296 more) plus the unfed roots. None of
/// them played before, so a route that played did not change its timing. Two
/// more layer b sessions wait (10, was 8): the 43 that play now (483, was 440)
/// include them (which two was not traced).
// Step 4 (all paths connected): the legacy dispatch, the "A" of this table, now
// plays 8 to 270 more sessions per corpus (layer a shard 0: 9640, was 9383;
// layer b: 491, was 483). The preparation both compilers share keeps a route
// whose inputs are all off or bypassed whole (F9) and silences unfed roots
// (F21), so A plays those too; which sessions they are was not traced one by
// one. The product compiles with B, so nothing a user hears changes by it.
const CENSUS_EXPECTED: &[(&str, usize, usize, usize)] = &[
    ("layer a shard 0", 9640, 6047, 0),
    ("layer a shard 1", 9650, 5987, 0),
    ("layer a shard 2", 9662, 6028, 0),
    ("layer a shard 3", 9629, 6057, 0),
    // 11, was 10 (step 3, Q1): an off or bypassed switch now passes its selected
    // side, so a feed through it takes part in the alignment like the same
    // switch turned on; it waited for nothing while the switch was silent.
    ("layer b", 491, 201, 11),
    ("layer i shard 0", 3742, 1715, 0),
    ("layer i shard 1", 3740, 1717, 0),
    ("layer i shard 2", 3757, 1690, 0),
    ("layer i shard 3", 3706, 1736, 0),
    ("named sessions", 3796, 0, 0),
    ("straight chains shard 0", 2805, 0, 0),
    ("straight chains shard 1", 3966, 0, 0),
    ("straight chains shard 2", 3966, 0, 0),
    ("straight chains shard 3", 3966, 0, 0),
];

/// What the product's own dispatch gives the sessions it plays: how many have
/// delay lines (feeds aligned with another), and how many of those wait at
/// all. A route that plays today and gets a delay changes its timing (stage 4b).
#[derive(Default)]
pub struct Census {
    pub played: usize,
    pub with_lines: usize,
    pub delayed: Vec<String>,
}

thread_local! {
    pub static CENSUS: std::cell::RefCell<Census> = std::cell::RefCell::new(Census::default());
}

fn census(session: &Session) {
    let drive = noise_drive(session);
    let Ok(shipped) = compile_choosing(session, &drive, false, false) else {
        return;
    };
    let delays = shipped.set.feed_delays_for_differential_tests();
    CENSUS.with(|census| {
        let mut census = census.borrow_mut();
        census.played += 1;
        if !delays.is_empty() {
            census.with_lines += 1;
        }
        if delays.iter().any(|frames| *frames > 0) {
            census
                .delayed
                .push(format!("{} {:?}", describe(session), delays));
        }
    });
}

// ---------------------------------------------------------------------------
// The product's worker: mutes, privacy mute, live edits.
// ---------------------------------------------------------------------------

/// One thing done to a running worker between two quanta.
#[derive(Clone, Debug)]
pub enum Event {
    MuteInput(String, bool),
    Privacy(bool),
    /// The named input delivers nothing before this quantum's pass, so the
    /// path waits and this quantum has no output.
    Withhold(String),
    /// Recompile this session (same ID) and `replace_paths` it in.
    Replace(Session),
    /// A transport command to the named Time Shift node's buffer.
    TimeShift(String, audiorouter_dsp::timeshift::TimeShiftCommand),
    /// Read the named node's meter now (the level of the quantum before) into
    /// `Trace::probes`, with the quantum it was read at.
    Probe(String),
}

/// What the worker delivered, and what each replacement did.
#[derive(Debug, Default)]
pub struct Trace {
    pub run: Run,
    /// `(quantum, node, current peak in dB)` of each [`Event::Probe`].
    pub probes: Vec<(usize, String, f32)>,
    /// `Ok` or the error of each `Replace`, in order.
    pub replaced: Vec<Result<(), String>>,
}

/// Plays `session` in a `RealtimeMixerFanout`, through the input and output
/// rings the native workers use, applying `events` before the quantum they are
/// listed for.
pub fn fanout_trace(
    session: &Session,
    drive: &Drive,
    connected: bool,
    events: &[(usize, Event)],
) -> Result<Trace, RunError> {
    let compiled = compile_choosing(session, drive, connected, false)?;
    let session = compiled.session;
    start_generators(&compiled.set, &session);
    let input_ids = ids(compiled.set.input_node_ids());
    let output_ids = ids(compiled.set.output_node_ids());
    let width = |id: &str, port: &str| {
        find(&session, id)
            .ports
            .iter()
            .find(|candidate| candidate.name == port)
            .map_or(2, |candidate| usize::from(candidate.channels))
    };
    let source_channels: Vec<usize> = input_ids.iter().map(|id| width(id, "out")).collect();
    let mut fanout = RealtimeMixerFanout::from_paths(compiled.set, 4, &source_channels, FRAMES)
        .map_err(|error| RunError::Process(format!("worker: {error:?}")))?;
    let rings: Vec<AudioBlockRing> = output_ids
        .iter()
        .map(|id| AudioBlockRing::new(4, width(id, "in"), FRAMES).expect("a ring"))
        .collect();
    let destinations: Vec<&AudioBlockRing> = rings.iter().collect();
    let columns = columns(&session);
    let mut trace = Trace::default();
    for quantum in 0..drive.quanta() {
        let mut withheld: Vec<&str> = Vec::new();
        for (_, event) in events.iter().filter(|(at, _)| *at == quantum) {
            match event {
                Event::MuteInput(id, muted) => {
                    fanout.set_input_muted_by_node(&audiorouter_domain::EntityId::new(id), *muted);
                }
                Event::Privacy(muted) => fanout.set_privacy_muted(*muted),
                Event::Withhold(id) => withheld.push(id),
                Event::Probe(id) => {
                    let level = fanout
                        .meter_snapshot_for_node(&audiorouter_domain::EntityId::new(id))
                        .map_or(f32::NAN, |snapshot| snapshot.current_peak_db);
                    trace.probes.push((quantum, id.clone(), level));
                }
                Event::TimeShift(id, command) => {
                    if let Some(state) =
                        audiorouter_engine::time_shift_state(session.id.as_str(), id)
                    {
                        state.post(*command);
                    }
                }
                Event::Replace(edited) => {
                    let next = compile_choosing(edited, drive, connected, true);
                    let outcome = match next {
                        Err(error) => Err(format!("compile: {error}")),
                        Ok(mut next) => {
                            let mut handles = HashMap::new();
                            for node in &session.nodes {
                                if let Some(source) = fanout.test_signal_source_for_node(&node.id) {
                                    handles.insert(
                                        node.id.clone(),
                                        SourceTransport::TestSignal(source),
                                    );
                                }
                                if let Some(source) = fanout.audio_file_source_for_node(&node.id) {
                                    handles.insert(
                                        node.id.clone(),
                                        SourceTransport::AudioFile(source),
                                    );
                                }
                                if let Some(source) = fanout.soundboard_for_node(&node.id) {
                                    handles.insert(
                                        node.id.clone(),
                                        SourceTransport::Soundboard(source),
                                    );
                                }
                            }
                            next.set.retain_unchanged_source_transports(&handles);
                            fanout
                                .replace_paths(next.set)
                                .map_err(|error| format!("replace: {error:?}"))
                        }
                    };
                    trace.replaced.push(outcome);
                }
            }
        }
        for (index, id) in input_ids.iter().enumerate() {
            if withheld.contains(&id.as_str()) {
                continue;
            }
            let block = capture_block(&session, &columns, drive, id, quantum);
            fanout
                .try_submit_input(index, fanout.generation(), &block)
                .map_err(|error| RunError::Process(format!("submit: {error:?}")))?;
        }
        fanout
            .process_once(&destinations)
            .map_err(|error| RunError::Process(format!("process: {error:?}")))?;
        let mut outputs = Outputs::new();
        for (id, ring) in output_ids.iter().zip(&rings) {
            let mut block: Option<AudioBlock> = None;
            while let Some(next) = ring.try_receive() {
                if let Some(old) = block.replace(next) {
                    let _ = ring.try_recycle(old);
                }
            }
            if let Some(block) = block {
                outputs.insert(id.clone(), read(&block));
                let _ = ring.try_recycle(block);
            }
        }
        trace.run.quanta.push(outputs);
    }
    Ok(trace)
}

/// The scenarios run on a session: each input muted for a while, the privacy
/// mute, and a live edit of a source, a tool and a Mixer.
/// A scenario: the kind of difference it can show, its name and its events.
type Scenario = (Kind, String, Vec<(usize, Event)>);

fn scenarios(session: &Session) -> Vec<Scenario> {
    let mut found = Vec::new();
    for node in session
        .nodes
        .iter()
        .filter(|n| role(n.kind) == Role::Source)
    {
        let id = node.id.as_str().to_owned();
        found.push((
            Kind::MuteSamples,
            format!("{id} muted"),
            vec![
                (6, Event::MuteInput(id.clone(), true)),
                (14, Event::MuteInput(id, false)),
            ],
        ));
    }
    found.push((
        Kind::PrivacySamples,
        "privacy mute".into(),
        vec![(8, Event::Privacy(true)), (16, Event::Privacy(false))],
    ));
    let edit = |role_wanted: &[Role], change: &dyn Fn(&mut audiorouter_domain::Node)| {
        let mut edited = session.clone();
        let node = edited
            .nodes
            .iter_mut()
            .find(|node| role_wanted.contains(&role(node.kind)))?;
        change(node);
        let name = node.id.as_str().to_owned();
        Some((name, edited))
    };
    if let Some((name, edited)) = edit(&[Role::Source], &|n| n.enabled = false) {
        found.push((
            Kind::LiveSamples,
            format!("{name} turned off"),
            vec![(10, Event::Replace(edited))],
        ));
    }
    if let Some((name, edited)) = edit(&[Role::Tool], &|n| n.bypass = true) {
        found.push((
            Kind::LiveSamples,
            format!("{name} bypassed"),
            vec![(10, Event::Replace(edited))],
        ));
    }
    if let Some((name, edited)) = edit(&[Role::Mixer, Role::InputSwitch], &|n| n.enabled = false) {
        found.push((
            Kind::LiveSamples,
            format!("{name} turned off"),
            vec![(10, Event::Replace(edited))],
        ));
    }
    found
}

/// Where, inside the quanta `window` (from the mute to its release), A's output
/// is silent and B's is not: a muted microphone or a latched privacy mute must
/// be silent at once, whatever the dispatch. (Sound that merely moves in time
/// between the two dispatches shows as a louder or quieter quantum in the other
/// comparisons; only silence against sound is a leak.)
fn sound_where_a_is_silent(a: &Run, b: &Run, window: std::ops::Range<usize>) -> Option<String> {
    let energy = |block: &Block| -> f64 {
        block
            .iter()
            .flat_map(|channel| channel.iter())
            .map(|sample| f64::from(*sample).powi(2))
            .sum()
    };
    for (quantum, (qa, qb)) in a.quanta.iter().zip(&b.quanta).enumerate() {
        if !window.contains(&quantum) {
            continue;
        }
        for (id, block_a) in qa {
            let Some(block_b) = qb.get(id) else {
                continue;
            };
            let (ea, eb) = (energy(block_a), energy(block_b));
            if ea <= 1e-18 && eb > 1e-12 {
                return Some(format!(
                    "quantum {quantum}, output {id}: A is silent, B plays energy {eb:e}"
                ));
            }
        }
    }
    None
}

/// Compares the two dispatches in the product's worker under every scenario.
pub fn compare_worker(session: &Session) -> Outcome {
    match shipped_compiler_split_for_differential_tests(session) {
        None | Some((0, 0)) => return Outcome::Skipped(Skip::ARefuses),
        Some((0, _)) => return Outcome::Skipped(Skip::OnlyConnected),
        Some(_) => {}
    }
    let drive = noise_drive(session);
    let mut found = Vec::new();
    let mut compared = false;
    for (kind, name, events) in scenarios(session) {
        let Ok(a) = fanout_trace(session, &drive, false, &events) else {
            continue;
        };
        let b = match fanout_trace(session, &drive, true, &events) {
            Ok(b) => b,
            Err(error) => {
                found.push(difference(
                    Kind::BFailsWhileProcessing,
                    format!("{name}: {error}"),
                ));
                continue;
            }
        };
        compared = true;
        if a.replaced.iter().map(Result::is_ok).collect::<Vec<_>>()
            != b.replaced.iter().map(Result::is_ok).collect::<Vec<_>>()
        {
            found.push(difference(
                Kind::ReplaceOutcome,
                format!("{name}: A {:?}, B {:?}", a.replaced, b.replaced),
            ));
            continue;
        }
        let samples = if kind == Kind::LiveSamples {
            Kind::LiveSamples
        } else {
            kind
        };
        let before = found.len();
        compare_runs(&name, samples, &a.run, &b.run, &mut found);
        // While a mute or the privacy latch holds, B must be silent wherever A is:
        // sound there is a leak, whatever cause is named for the difference.
        if matches!(kind, Kind::MuteSamples | Kind::PrivacySamples) && found.len() > before {
            let window =
                events.first().map_or(0, |(at, _)| *at)..events.last().map_or(0, |(at, _)| *at);
            // A is silent for its own reason where it fails an inactive Output
            // Switch closed (Q1: B passes the selected side). The leak is
            // judged against A with those switches on; a mute or the latch
            // that reaches B's output is still found.
            let reference = if crate::causes::an_inactive_output_switch_is_used(session) {
                fanout_trace(
                    &crate::causes::output_switches_turned_on(session),
                    &drive,
                    false,
                    &events,
                )
                .ok()
            } else {
                None
            };
            let reference = reference.as_ref().map_or(&a.run, |trace| &trace.run);
            if let Some(how) = sound_where_a_is_silent(reference, &b.run, window) {
                found.push(difference(Kind::LouderAfterMute, format!("{name}: {how}")));
            }
        }
    }
    if !compared {
        return Outcome::Skipped(Skip::ARefuses);
    }
    if found.is_empty() {
        Outcome::Same
    } else {
        Outcome::Differs(found)
    }
}

/// A short structural fingerprint of a session, for grouping a survey.
pub fn shape(session: &Session) -> String {
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for node in &session.nodes {
        let name = format!("{:?}", node.kind);
        *kinds.entry(name).or_default() += 1;
    }
    kinds
        .into_iter()
        .map(|(kind, count)| {
            if count > 1 {
                format!("{kind}x{count}")
            } else {
                kind
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// What a survey of a corpus found: a count per difference kind and, for each
/// kind, the smallest few graphs of different shapes that show it.
#[derive(Default)]
pub struct Survey {
    pub graphs: usize,
    pub skipped: BTreeMap<Skip, usize>,
    pub same: usize,
    pub kinds: BTreeMap<Kind, usize>,
    pub smallest: BTreeMap<Kind, Vec<(Session, String)>>,
    /// Graphs each entry of the named list explained.
    pub causes: BTreeMap<&'static str, usize>,
    /// Differences nothing explained, with the graph.
    pub unexplained: Vec<(String, Session, Difference)>,
    pub unchecked: usize,
}

const EXAMPLES_PER_KIND: usize = 6;

impl Survey {
    pub fn record(
        &mut self,
        session: &Session,
        outcome: Outcome,
        rerun: &dyn Fn(&Session) -> Outcome,
    ) {
        self.graphs += 1;
        let verdict = crate::causes::classify(session, &outcome, rerun);
        for cause in &verdict.causes {
            *self.causes.entry(cause).or_default() += 1;
        }
        self.unchecked += verdict.unchecked;
        for difference in verdict.unexplained {
            self.unexplained
                .push((shape(session), session.clone(), difference));
        }
        match outcome {
            Outcome::Skipped(skip) => *self.skipped.entry(skip).or_default() += 1,
            Outcome::Same => self.same += 1,
            Outcome::Differs(found) => {
                let mut seen = BTreeSet::new();
                for item in found {
                    if !seen.insert(item.kind) {
                        continue;
                    }
                    *self.kinds.entry(item.kind).or_default() += 1;
                    if std::env::var("AUDIOROUTER_DIFF_KIND")
                        .is_ok_and(|k| k == format!("{:?}", item.kind))
                    {
                        println!(
                            "KIND {:?} <{}> {}",
                            item.kind,
                            session.name,
                            item.detail.chars().take(200).collect::<String>()
                        );
                    }
                    let examples = self.smallest.entry(item.kind).or_default();
                    let fingerprint = shape(session);
                    if examples
                        .iter()
                        .any(|(other, _)| shape(other) == fingerprint)
                    {
                        continue;
                    }
                    examples.push((session.clone(), item.detail));
                    examples.sort_by_key(|(session, _)| session.nodes.len() + session.edges.len());
                    examples.truncate(EXAMPLES_PER_KIND);
                }
            }
        }
    }

    pub fn print(&self, name: &str) {
        println!(
            "DIFF {name}: {} graphs, {} same, skipped {:?}, differing kinds {:?}",
            self.graphs, self.same, self.skipped, self.kinds
        );
        println!("DIFF {name} causes {:?}", self.causes);
        for (fingerprint, session, difference) in self.unexplained.iter().take(12) {
            println!(
                "DIFF   UNEXPLAINED {:?} {fingerprint} <{}>\n         {}\n         {}",
                difference.kind,
                session.name,
                describe(session),
                difference.detail.chars().take(300).collect::<String>()
            );
        }
        println!(
            "DIFF {name} unexplained {} unchecked residue {}",
            self.unexplained.len(),
            self.unchecked
        );
        for (kind, examples) in &self.smallest {
            for (session, detail) in examples {
                println!(
                    "DIFF   {kind:?} {} <{}>\n         {}\n         {detail}",
                    shape(session),
                    session.name,
                    describe(session)
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Corpora.
// ---------------------------------------------------------------------------

/// A session with its nodes and edges in the opposite order: the same route,
/// saved as another UI session could have saved it.
pub fn reversed(session: &Session) -> Session {
    let mut copy = session.clone();
    copy.nodes.reverse();
    copy.edges.reverse();
    copy
}

/// Every tool at its audible setting, in the four places a tool can sit (the
/// first processor of a lone source, in front of a Mixer, behind it, on an
/// output branch of it), on, off and bypassed, with identity and with a
/// non-identity connection matrix between the stereo ports.
/// A layout of the audible-tool sessions: a name, its nodes and its connections.
type Layout<'a> = (&'a str, &'a [(&'a str, NodeKind)], &'a [(&'a str, &'a str)]);

pub fn audible_tool_sessions() -> Vec<(String, Session)> {
    use crate::gaps::build;
    use crate::graph::find_mut;
    use NodeKind::{Mixer, PhysicalInput as Mic, PhysicalOutput as Out};

    let layouts: [Layout; 5] = [
        (
            "alone",
            &[("m", Mic), ("o", Out)],
            &[("m", "x"), ("x", "o")],
        ),
        (
            "before a Mixer",
            &[("m", Mic), ("p", Mic), ("mx", Mixer), ("o", Out)],
            &[("m", "x"), ("x", "mx"), ("p", "mx"), ("mx", "o")],
        ),
        (
            "behind a Mixer",
            &[("m", Mic), ("p", Mic), ("mx", Mixer), ("o", Out)],
            &[("m", "mx"), ("p", "mx"), ("mx", "x"), ("x", "o")],
        ),
        (
            "on an output branch",
            &[
                ("m", Mic),
                ("p", Mic),
                ("mx", Mixer),
                ("o", Out),
                ("o2", Out),
            ],
            &[
                ("m", "mx"),
                ("p", "mx"),
                ("mx", "o"),
                ("mx", "x"),
                ("x", "o2"),
            ],
        ),
        (
            "behind another tool",
            &[("m", Mic), ("g", NodeKind::Gain), ("o", Out)],
            &[("m", "g"), ("g", "x"), ("x", "o")],
        ),
    ];
    let mut found = Vec::new();
    for (kind, settings) in crate::effects::audible_settings() {
        for (layout, nodes, links) in layouts {
            for (state, enabled, bypass) in [
                ("on", true, false),
                ("off", false, false),
                ("bypassed", true, true),
            ] {
                for skew in [false, true] {
                    let mut all = nodes.to_vec();
                    all.push(("x", kind));
                    let mut session = build(&all, links, &[("x", enabled, bypass)]);
                    if let serde_json::Value::Object(map) = &settings {
                        let node = find_mut(&mut session, "x");
                        for (name, value) in map {
                            node.parameters.insert(name.clone(), value.clone());
                        }
                    }
                    if skew {
                        for edge in &mut session.edges {
                            if edge.matrix.len() == 4 {
                                edge.matrix = vec![0.9, 0.3, 0.2, 0.7];
                            }
                        }
                    }
                    found.push((
                        format!(
                            "{kind:?} {layout} {state}{}",
                            if skew { " skewed" } else { "" }
                        ),
                        session,
                    ));
                }
            }
        }
    }
    found
}

/// Every small named session of the layers that list them, and the same
/// again with nodes and edges in the opposite order.
pub fn named_sessions() -> Vec<(String, Session)> {
    let mut found: Vec<(String, Session)> = Vec::new();
    found.extend(crate::layer_c::all_cases());
    found.extend(crate::layer_d::sessions());
    found.extend(crate::layer_e::sessions());
    found.extend(crate::layer_f::sessions());
    found.extend(crate::layer_h::variants());
    found.extend(audible_tool_sessions());
    let again = found
        .iter()
        .map(|(name, session)| (format!("{name} (reversed)"), reversed(session)))
        .collect::<Vec<_>>();
    found.extend(again);
    for (name, session) in &mut found {
        session.name = name.clone();
    }
    found
}

/// Whether graph number `number` of a large corpus is also run through the
/// worker scenarios (mutes, privacy mute, live edits), which cost ten times
/// as much as a static run.
const WORKER_EVERY: usize = 24;

/// The named corpus is small; its stride is shorter.
const NAMED_WORKER_EVERY: usize = 8;

fn run_corpus(name: &str, worker_every: usize, each: impl FnOnce(&mut dyn FnMut(Session))) {
    let mut statics = Survey::default();
    let mut workers = Survey::default();
    CENSUS.with(|census| *census.borrow_mut() = Census::default());
    let mut number = 0usize;
    each(&mut |session| {
        number += 1;
        census(&session);
        let outcome = compare_static(&session);
        let played = !matches!(outcome, Outcome::Skipped(_));
        statics.record(&session, outcome, &compare_static);
        if played && number % worker_every == 0 {
            let outcome = compare_worker(&session);
            workers.record(&session, outcome, &compare_worker);
        }
    });
    if std::env::var_os("AUDIOROUTER_DIFF_PRINT").is_some() {
        statics.print(&format!("{name} (static)"));
        workers.print(&format!("{name} (worker)"));
        println!(
            "EXPECT (\"{name}\", \"{}\", \"{}\"),",
            summary(&statics),
            summary(&workers)
        );
    }
    CENSUS.with(|census| {
        let census = census.borrow();
        if std::env::var_os("AUDIOROUTER_DIFF_PRINT").is_some() {
            println!(
                "CENSUS (\"{name}\", {}, {}, {}), {:?}",
                census.played,
                census.with_lines,
                census.delayed.len(),
                census.delayed
            );
        }
        let expected = CENSUS_EXPECTED
            .iter()
            .find(|(corpus, ..)| *corpus == name)
            .unwrap_or_else(|| panic!("no expected census for {name}"));
        assert_eq!(
            (census.played, census.with_lines, census.delayed.len()),
            (expected.1, expected.2, expected.3),
            "{name}: sessions that play today, that have feed delay lines, and that wait"
        );
    });
    check(name, &statics, &workers);
}

/// The leak check itself: sound in B where A is silent inside the mute window
/// is reported; the same sound outside the window, or where A also plays, is not.
#[test]
fn sound_where_a_is_silent_reports_only_a_leak_inside_the_window() {
    let quiet = || vec![vec![0.0f32; 4]; 2];
    let loud = || vec![vec![0.5f32; 4]; 2];
    let run = |blocks: Vec<Vec<Vec<f32>>>| Run {
        quanta: blocks
            .into_iter()
            .map(|block| Outputs::from([("o".to_owned(), block)]))
            .collect(),
    };
    let a = run(vec![loud(), quiet(), quiet(), loud()]);
    let leak = run(vec![loud(), loud(), quiet(), loud()]);
    let clean = run(vec![loud(), quiet(), quiet(), loud()]);
    assert!(sound_where_a_is_silent(&a, &leak, 1..3).is_some());
    assert!(sound_where_a_is_silent(&a, &clean, 1..3).is_none());
    assert!(
        sound_where_a_is_silent(&a, &leak, 2..3).is_none(),
        "sound outside the window is another check's business"
    );
    let a_plays = run(vec![loud(), loud(), loud(), loud()]);
    assert!(sound_where_a_is_silent(&a_plays, &leak, 0..4).is_none());
}

/// Prints how one named session differs, quantum by quantum. Exploration aid:
/// `AUDIOROUTER_DIFF_EXPLORE=<name substring>`.
#[test]
fn explore() {
    let Some(wanted) = std::env::var("AUDIOROUTER_DIFF_EXPLORE").ok() else {
        return;
    };
    for (name, session) in named_sessions() {
        if !name.contains(&wanted) {
            continue;
        }
        println!("EXPLORE {name}\n  {}", describe(&session));
        for node in &session.nodes {
            println!("  {} {:?}", node.id.as_str(), node.parameters);
        }
        let drive = noise_drive(&session);
        let (Ok(a), Ok(b)) = (
            compile_choosing(&session, &drive, false, false),
            compile_choosing(&session, &drive, true, false),
        ) else {
            println!("  one side refuses");
            continue;
        };
        let (Ok(ra), Ok(rb)) = (
            play_set(&a.set, &a.session, &drive),
            play_set(&b.set, &b.session, &drive),
        ) else {
            println!("  one side fails");
            continue;
        };
        for (quantum, (qa, qb)) in ra.quanta.iter().zip(&rb.quanta).enumerate() {
            for (id, block) in qa {
                let other = &qb[id];
                let mut worst = 0.0f32;
                let mut first = None;
                for (channel, samples) in block.iter().enumerate() {
                    for (frame, sample) in samples.iter().enumerate() {
                        let gap = (sample - other[channel][frame]).abs();
                        if gap > 0.0 && first.is_none() {
                            first = Some((channel, frame));
                        }
                        worst = worst.max(gap);
                    }
                }
                println!(
                    "  q{quantum} {id}: worst {worst:e} first {first:?}; A[0..3] {:?} B[0..3] {:?}",
                    &block[0][..3],
                    &other[0][..3]
                );
            }
        }
    }
}

/// Prints the peak of every output per quantum for both dispatches under the
/// worker scenarios of one named session. Exploration aid:
/// `AUDIOROUTER_DIFF_EXPLORE_WORKER=<exact name> cargo test ... explore_worker -- --nocapture`.
#[test]
fn explore_worker() {
    let Some(wanted) = std::env::var("AUDIOROUTER_DIFF_EXPLORE_WORKER").ok() else {
        return;
    };
    for (name, session) in named_sessions() {
        if name != wanted {
            continue;
        }
        println!("EXPLORE {name}\n  {}", describe(&session));
        let drive = noise_drive(&session);
        for (_, label, events) in scenarios(&session) {
            let a = fanout_trace(&session, &drive, false, &events);
            let b = fanout_trace(&session, &drive, true, &events);
            let (Ok(a), Ok(b)) = (a, b) else {
                println!("  {label}: one side fails");
                continue;
            };
            println!("  scenario {label}");
            for (quantum, (qa, qb)) in a.run.quanta.iter().zip(&b.run.quanta).enumerate() {
                for (id, block) in qa {
                    let peak = |block: &Block| {
                        block
                            .iter()
                            .flatten()
                            .fold(0.0f32, |peak, sample| peak.max(sample.abs()))
                    };
                    println!(
                        "    q{quantum} {id}: A peak {:e} B peak {:e}",
                        peak(block),
                        peak(&qb[id])
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The corpus tests: every difference explained, every count pinned.
// ---------------------------------------------------------------------------

/// The counts of one survey, in the words the table below uses.
fn summary(survey: &Survey) -> String {
    let skipped = |skip: Skip| survey.skipped.get(&skip).copied().unwrap_or(0);
    let causes = survey
        .causes
        .iter()
        .map(|(id, count)| format!("{id}={count}"))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "graphs={} same={} onlyConnected={} aRefuses={} aFails={} unchecked={} causes[{causes}]",
        survey.graphs,
        survey.same,
        skipped(Skip::OnlyConnected),
        skipped(Skip::ARefuses),
        skipped(Skip::AFailsWhileProcessing),
        survey.unchecked,
    )
}

/// Every corpus with its static and its worker summary. A changed number means
/// the matrix, a compiler or a named entry changed: review the difference,
/// then print the new line with `AUDIOROUTER_DIFF_PRINT=1`.
const EXPECTED: &[(&str, &str, &str)] = &[
    ("layer a shard 0", "graphs=17241 same=720 onlyConnected=9175 aRefuses=7300 aFails=0 unchecked=0 causes[dangling-node-meter=4,input-order=1,output-order=41]", "graphs=31 same=13 onlyConnected=0 aRefuses=14 aFails=0 unchecked=0 causes[only-switch-off=4]"),
    ("layer a shard 1", "graphs=17242 same=739 onlyConnected=9197 aRefuses=7275 aFails=0 unchecked=0 causes[dangling-node-meter=6,input-order=2,output-order=23]", "graphs=32 same=20 onlyConnected=0 aRefuses=8 aFails=0 unchecked=0 causes[only-switch-off=4]"),
    ("layer a shard 2", "graphs=17242 same=736 onlyConnected=9178 aRefuses=7290 aFails=0 unchecked=0 causes[dangling-node-meter=4,input-order=3,output-order=33]", "graphs=35 same=17 onlyConnected=0 aRefuses=13 aFails=0 unchecked=0 causes[only-switch-off=3,unfinished-path-skipped=2]"),
    ("layer a shard 3", "graphs=17242 same=701 onlyConnected=9193 aRefuses=7313 aFails=0 unchecked=0 causes[dangling-node-meter=3,input-order=1,output-order=31]", "graphs=29 same=10 onlyConnected=0 aRefuses=16 aFails=0 unchecked=0 causes[only-switch-off=3]"),
    ("layer b", "graphs=1200 same=146 onlyConnected=281 aRefuses=695 aFails=0 unchecked=0 causes[input-order=5,mixer-channels=60,output-order=21,recorder-in-chain=5]", "graphs=6 same=6 onlyConnected=0 aRefuses=0 aFails=0 unchecked=0 causes[]"),
    ("layer i shard 0", "graphs=12553 same=831 onlyConnected=2697 aRefuses=8765 aFails=0 unchecked=83 causes[dangling-node-meter=53,inactive-output-switch=69,input-order=2,output-order=152,output-switch-after-off-source=7,output-switch-feeds-convergence=8,recorder-in-chain=181]", "graphs=45 same=19 onlyConnected=0 aRefuses=6 aFails=0 unchecked=2 causes[inactive-output-switch=2,only-switch-off=19,recorder-in-chain=2]"),
    ("layer i shard 1", "graphs=12554 same=841 onlyConnected=2686 aRefuses=8757 aFails=0 unchecked=92 causes[dangling-node-meter=59,inactive-output-switch=68,input-order=2,output-order=160,output-switch-after-off-source=8,output-switch-feeds-convergence=9,recorder-in-chain=195]", "graphs=59 same=28 onlyConnected=0 aRefuses=13 aFails=0 unchecked=2 causes[inactive-output-switch=3,only-switch-off=18,recorder-in-chain=2]"),
    ("layer i shard 2", "graphs=12553 same=840 onlyConnected=2702 aRefuses=8731 aFails=0 unchecked=79 causes[dangling-node-meter=51,inactive-output-switch=56,input-order=14,output-order=173,output-switch-after-off-source=12,output-switch-feeds-convergence=13,recorder-in-chain=191]", "graphs=47 same=18 onlyConnected=0 aRefuses=5 aFails=0 unchecked=2 causes[inactive-output-switch=4,only-switch-off=19,recorder-in-chain=3,unfinished-path-skipped=3]"),
    ("layer i shard 3", "graphs=12553 same=808 onlyConnected=2698 aRefuses=8786 aFails=0 unchecked=88 causes[dangling-node-meter=54,inactive-output-switch=56,input-order=5,output-order=162,output-switch-after-off-source=6,output-switch-feeds-convergence=10,recorder-in-chain=189]", "graphs=46 same=17 onlyConnected=0 aRefuses=7 aFails=0 unchecked=3 causes[inactive-output-switch=6,only-switch-off=16,recorder-in-chain=3,unfinished-path-skipped=3]"),
    ("named sessions", "graphs=3928 same=2915 onlyConnected=572 aRefuses=132 aFails=0 unchecked=0 causes[dangling-node-meter=182,duck-key-order=13,inactive-output-switch=18,mixer-channels=20,run-width=8,tool-connection-matrix=260]", "graphs=404 same=128 onlyConnected=0 aRefuses=3 aFails=0 unchecked=0 causes[duck-key-order=2,inactive-output-switch=1,muted-tail=66,only-switch-off=230,tool-connection-matrix=70]"),
    ("straight chains shard 0", "graphs=4248 same=618 onlyConnected=2187 aRefuses=1443 aFails=0 unchecked=0 causes[]", "graphs=28 same=4 onlyConnected=0 aRefuses=18 aFails=0 unchecked=0 causes[only-switch-off=6]"),
    ("straight chains shard 1", "graphs=4239 same=78 onlyConnected=3888 aRefuses=273 aFails=0 unchecked=0 causes[]", "graphs=3 same=0 onlyConnected=0 aRefuses=1 aFails=0 unchecked=0 causes[only-switch-off=2]"),
    ("straight chains shard 2", "graphs=4239 same=78 onlyConnected=3888 aRefuses=273 aFails=0 unchecked=0 causes[]", "graphs=3 same=0 onlyConnected=0 aRefuses=1 aFails=0 unchecked=0 causes[only-switch-off=2]"),
    ("straight chains shard 3", "graphs=4239 same=78 onlyConnected=3888 aRefuses=273 aFails=0 unchecked=0 causes[]", "graphs=3 same=0 onlyConnected=0 aRefuses=1 aFails=0 unchecked=0 causes[only-switch-off=2]"),
];

fn check(corpus: &str, statics: &Survey, workers: &Survey) {
    for (what, survey) in [("static", statics), ("worker", workers)] {
        assert!(
            survey.unexplained.is_empty(),
            "{corpus} ({what}): {} differences no entry of the named list explains, for example:\n{}",
            survey.unexplained.len(),
            survey
                .unexplained
                .iter()
                .take(5)
                .map(|(fingerprint, session, difference)| format!(
                    "  {:?} {fingerprint} <{}>\n    {}\n    {}",
                    difference.kind,
                    session.name,
                    describe(session),
                    difference.detail.chars().take(300).collect::<String>()
                ))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    let (_, expected_static, expected_worker) = EXPECTED
        .iter()
        .find(|(name, _, _)| *name == corpus)
        .unwrap_or_else(|| panic!("no expected counts for {corpus}"));
    assert_eq!(&summary(statics), expected_static, "{corpus} (static)");
    assert_eq!(&summary(workers), expected_worker, "{corpus} (worker)");
}

#[test]
fn named_sessions_differ_only_as_listed() {
    run_corpus("named sessions", NAMED_WORKER_EVERY, |each| {
        for (_, session) in named_sessions() {
            each(session);
        }
    });
}

#[test]
fn layer_b_fixed_seeds_differ_only_as_listed() {
    run_corpus("layer b", WORKER_EVERY, |each| {
        crate::layer_b::for_each_graph(each);
    });
}

macro_rules! shard_tests {
    ($($test:ident: $name:literal, $shard:literal, $walk:path;)*) => {$(
        #[test]
        fn $test() {
            run_corpus(concat!($name, " shard ", $shard), WORKER_EVERY, |each| {
                $walk($shard, each);
            });
        }
    )*};
}

shard_tests! {
    layer_a_shard_0_differs_only_as_listed: "layer a", 0, crate::layer_a::for_each_graph;
    layer_a_shard_1_differs_only_as_listed: "layer a", 1, crate::layer_a::for_each_graph;
    layer_a_shard_2_differs_only_as_listed: "layer a", 2, crate::layer_a::for_each_graph;
    layer_a_shard_3_differs_only_as_listed: "layer a", 3, crate::layer_a::for_each_graph;
    straight_chains_shard_0_differ_only_as_listed: "straight chains", 0, crate::layer_a::for_each_straight_chain;
    straight_chains_shard_1_differ_only_as_listed: "straight chains", 1, crate::layer_a::for_each_straight_chain;
    straight_chains_shard_2_differ_only_as_listed: "straight chains", 2, crate::layer_a::for_each_straight_chain;
    straight_chains_shard_3_differ_only_as_listed: "straight chains", 3, crate::layer_a::for_each_straight_chain;
    layer_i_shard_0_differs_only_as_listed: "layer i", 0, crate::layer_i::for_each_graph;
    layer_i_shard_1_differs_only_as_listed: "layer i", 1, crate::layer_i::for_each_graph;
    layer_i_shard_2_differs_only_as_listed: "layer i", 2, crate::layer_i::for_each_graph;
    layer_i_shard_3_differs_only_as_listed: "layer i", 3, crate::layer_i::for_each_graph;
}

/// An entry of the named list that explains no graph of any corpus is not true
/// any more and must go.
#[test]
fn every_entry_of_the_named_list_explains_a_graph() {
    let counted: String = EXPECTED
        .iter()
        .flat_map(|(_, statics, workers)| [*statics, *workers])
        .collect::<Vec<_>>()
        .join(" ");
    for cause in crate::causes::CAUSES {
        assert!(!cause.why.is_empty(), "entry {} says why", cause.id);
        if std::env::var_os("AUDIOROUTER_DIFF_PRINT").is_some() {
            println!("CAUSE {} right: {:?}: {}", cause.id, cause.right, cause.why);
        }
        assert!(
            counted.contains(&format!("{}=", cause.id)),
            "entry {} explains no graph of any corpus",
            cause.id
        );
    }
    let ids: BTreeSet<_> = crate::causes::CAUSES.iter().map(|cause| cause.id).collect();
    assert_eq!(
        ids.len(),
        crate::causes::CAUSES.len(),
        "entry ids are unique"
    );
}

/// The forced-connected entry points are for this test only: no production
/// source file may mention them.
#[test]
fn the_differential_entry_points_are_unreachable_from_production_code() {
    fn scan(dir: &std::path::Path, found: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan(&path, found);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                if text.contains("_for_differential_tests") {
                    found.push(path.display().to_string());
                }
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    for crate_dir in std::fs::read_dir(root.join("crates")).unwrap().flatten() {
        if crate_dir.file_name() != "engine" {
            scan(&crate_dir.path().join("src"), &mut found);
        }
    }
    scan(&root.join("src-tauri/src"), &mut found);
    assert!(
        found.is_empty(),
        "differential-test entry points used outside the engine: {found:?}"
    );
}

// ---------------------------------------------------------------------------
// Cost: allocation and time per quantum of the two compilers, layer h.
// ---------------------------------------------------------------------------

/// A compiled session in a `RealtimeMixerFanout` with its rings and a looped
/// second of noise, so a loop can pump quanta without building anything.
pub struct Rig {
    fanout: RealtimeMixerFanout,
    rings: Vec<AudioBlockRing>,
    blocks: Vec<Vec<AudioBlock>>,
}

pub fn rig(session: &Session, connected: bool) -> Option<Rig> {
    let drive = noise_drive(session);
    let compiled = compile_choosing(session, &drive, connected, false).ok()?;
    let session = compiled.session;
    start_generators(&compiled.set, &session);
    let input_ids = ids(compiled.set.input_node_ids());
    let output_ids = ids(compiled.set.output_node_ids());
    let width = |id: &str, port: &str| {
        find(&session, id)
            .ports
            .iter()
            .find(|candidate| candidate.name == port)
            .map_or(2, |candidate| usize::from(candidate.channels))
    };
    let source_channels: Vec<usize> = input_ids.iter().map(|id| width(id, "out")).collect();
    let fanout = RealtimeMixerFanout::from_paths(compiled.set, 4, &source_channels, FRAMES).ok()?;
    let rings = output_ids
        .iter()
        .map(|id| AudioBlockRing::new(4, width(id, "in"), FRAMES).expect("a ring"))
        .collect();
    let columns = columns(&session);
    let blocks = (0..drive.quanta())
        .map(|quantum| {
            input_ids
                .iter()
                .map(|id| capture_block(&session, &columns, &drive, id, quantum))
                .collect()
        })
        .collect();
    Some(Rig {
        fanout,
        rings,
        blocks,
    })
}

impl Rig {
    /// Pumps `quanta` quanta: submit every input, process once, hand every
    /// finished block back to its ring. Allocation-free by construction.
    pub fn pump(&mut self, quanta: usize) {
        // A stack array, not a Vec: the pump itself must not allocate.
        assert!(!self.rings.is_empty() && self.rings.len() <= 8);
        let mut slots = [&self.rings[0]; 8];
        for (slot, ring) in slots.iter_mut().zip(&self.rings) {
            *slot = ring;
        }
        let destinations = &slots[..self.rings.len()];
        for quantum in 0..quanta {
            let generation = self.fanout.generation();
            for (index, block) in self.blocks[quantum % self.blocks.len()].iter().enumerate() {
                let _ = self.fanout.try_submit_input(index, generation, block);
            }
            let _ = self.fanout.process_once(destinations);
            for ring in &self.rings {
                while let Some(block) = ring.try_receive() {
                    let _ = ring.try_recycle(block);
                }
            }
        }
    }
}

/// Layer h sessions both compilers build (a path with at most one Mixer or
/// switch and no plugin side-chain, so `compile_path_graph` takes it).
fn buildable_by_both() -> Vec<(String, Session)> {
    crate::layer_h::variants()
        .into_iter()
        .filter(|(_, session)| {
            matches!(shipped_compiler_split_for_differential_tests(session), Some((legacy, 0)) if legacy > 0)
                && rig(session, false).is_some()
                && rig(session, true).is_some()
        })
        .collect()
}

/// Realtime rule: processing a quantum never allocates, for the sessions of
/// layer h compiled by the connected compiler, from the first quantum.
#[test]
fn processing_a_connected_layer_h_graph_never_allocates() {
    assert!(
        crate::fuzz::measure_allocation(|| drop(std::hint::black_box(vec![0u8; 64]))).1 >= 64,
        "the counting allocator is not installed"
    );
    let mut checked = 0;
    let mut failures = Vec::new();
    for (name, session) in crate::layer_h::variants() {
        let Some(mut rig) = rig(&session, true) else {
            continue;
        };
        let ((), largest) = crate::fuzz::measure_allocation(|| rig.pump(48));
        checked += 1;
        if largest != 0 {
            failures.push(format!("{name}: an allocation of {largest} bytes"));
        }
    }
    assert!(checked >= 40, "only {checked} sessions were checked");
    assert!(
        failures.is_empty(),
        "processing allocated:\n{}",
        failures.join("\n")
    );
}

/// Measures the cost of one quantum of both compilers on the layer h sessions
/// both build. Not a pass/fail check: run it in release with
/// `AUDIOROUTER_DIFF_TIMING=1 cargo test --release -p audiorouter-engine --test configuration_matrix layer_h_cost -- --nocapture`.
#[test]
fn layer_h_cost_per_quantum_of_both_compilers() {
    if std::env::var_os("AUDIOROUTER_DIFF_TIMING").is_none() {
        return;
    }
    use std::time::Instant;
    const ROUNDS: usize = 9;
    const QUANTA: usize = 2000;
    let sessions = buildable_by_both();
    println!(
        "TIMING {} layer h sessions both compilers build",
        sessions.len()
    );
    // nanoseconds per quantum, per round, for A and for B, over all sessions and
    // for the as-saved ones separately.
    let mut totals = [Vec::new(), Vec::new()];
    let mut saved: BTreeMap<String, [Vec<f64>; 2]> = BTreeMap::new();
    for round in 0..ROUNDS {
        let order = if round % 2 == 0 { [0, 1] } else { [1, 0] };
        let mut round_total = [0.0f64; 2];
        for &side in &order {
            for (name, session) in &sessions {
                let mut rig = rig(session, side == 1).expect("built before");
                rig.pump(100);
                let start = Instant::now();
                rig.pump(QUANTA);
                let per_quantum = start.elapsed().as_nanos() as f64 / QUANTA as f64;
                round_total[side] += per_quantum;
                if name.ends_with(" / as saved") {
                    saved.entry(name.clone()).or_default()[side].push(per_quantum);
                }
            }
        }
        for side in 0..2 {
            totals[side].push(round_total[side] / sessions.len() as f64);
        }
    }
    let describe = |values: &mut Vec<f64>| {
        values.sort_by(f64::total_cmp);
        format!(
            "median {:.0} ns (min {:.0}, max {:.0})",
            values[values.len() / 2],
            values[0],
            values[values.len() - 1]
        )
    };
    println!("TIMING all sessions, mean per quantum over {ROUNDS} alternating rounds:");
    println!("TIMING   A (shipped)   {}", describe(&mut totals[0]));
    println!("TIMING   B (connected) {}", describe(&mut totals[1]));
    for (name, mut sides) in saved {
        println!("TIMING {name}:");
        println!("TIMING   A {}", describe(&mut sides[0]));
        println!("TIMING   B {}", describe(&mut sides[1]));
    }
}

/// What one feed delay line costs per quantum (a copy of the source block and
/// a stereo 128-frame pass through a ring of the full 250 ms): the price every
/// aligned feed pays, whatever its delay. Not pass/fail; same switch as
/// `layer_h_cost_per_quantum_of_both_compilers`.
#[test]
fn feed_delay_line_cost_per_quantum() {
    if std::env::var_os("AUDIOROUTER_DIFF_TIMING").is_none() {
        return;
    }
    use audiorouter_engine::FixedDelay;
    let mut ring = FixedDelay::new(2, 12_000).unwrap();
    ring.set_delay_frames(240).unwrap();
    let source = AudioBlock::new(2, FRAMES).unwrap();
    let mut scratch = AudioBlock::new(2, FRAMES).unwrap();
    const QUANTA: usize = 200_000;
    let mut rounds = Vec::new();
    for _ in 0..9 {
        let start = std::time::Instant::now();
        for _ in 0..QUANTA {
            scratch.copy_from(&source).unwrap();
            ring.process(&mut scratch).unwrap();
            std::hint::black_box(&scratch);
        }
        rounds.push(start.elapsed().as_nanos() as f64 / QUANTA as f64);
    }
    rounds.sort_by(f64::total_cmp);
    println!(
        "TIMING one feed delay line: median {:.0} ns per quantum (min {:.0}, max {:.0})",
        rounds[4], rounds[0], rounds[8]
    );
}
