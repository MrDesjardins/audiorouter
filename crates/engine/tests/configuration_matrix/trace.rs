//! Helpers the matrix tests share: the noise drive, a session played through
//! the product's worker (`RealtimeMixerFanout`) with events between quanta, the
//! named corpus of graphs, and the allocation and cost checks of the connected
//! compiler.
//!
//! This file was `differential.rs` until WP4 stage 4c, which compared every
//! graph with what the single-path compiler played. That compiler is gone; its
//! sound for 982 graphs is on file in `golden_sound.tsv` (`golden.rs`).
use audiorouter_domain::{NodeKind, Session};
use audiorouter_engine::{AudioBlock, AudioBlockRing, RealtimeMixerFanout, SourceTransport};
use std::collections::{BTreeMap, HashMap};

use crate::graph::find;
use crate::harness::{
    capture_block, compile_choosing, read, start_generators, Drive, Outputs, Run, RunError, Signal,
    FRAMES,
};
use crate::oracle::columns;
/// The drive of the trace runs.
pub fn noise_drive(session: &Session) -> Drive {
    Drive {
        values: crate::harness::distinct_levels(columns(session).len()),
        signal: Signal::Noise,
    }
}

fn ids(list: &[audiorouter_domain::EntityId]) -> Vec<String> {
    list.iter().map(|id| id.as_str().to_owned()).collect()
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

/// The layer h sessions the connected compiler builds.
fn buildable() -> Vec<(String, Session)> {
    crate::layer_h::variants()
        .into_iter()
        .filter(|(_, session)| rig(session, true).is_some())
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

/// Measures the cost of one quantum of the connected compiler on the layer h
/// sessions it builds (the single-path compiler it replaced is gone; its last
/// measurement is in the plan). Not a pass/fail check: run it in release with
/// `AUDIOROUTER_DIFF_TIMING=1 cargo test --release -p audiorouter-engine --test configuration_matrix layer_h_cost -- --nocapture`.
#[test]
fn layer_h_cost_per_quantum() {
    if std::env::var_os("AUDIOROUTER_DIFF_TIMING").is_none() {
        return;
    }
    use std::time::Instant;
    const ROUNDS: usize = 9;
    const QUANTA: usize = 2000;
    let sessions = buildable();
    println!(
        "TIMING {} layer h sessions the connected compiler builds",
        sessions.len()
    );
    // nanoseconds per quantum, per round, for A and for B, over all sessions and
    // for the as-saved ones separately.
    let mut totals = Vec::new();
    let mut saved: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for _ in 0..ROUNDS {
        let mut round_total = 0.0f64;
        {
            for (name, session) in &sessions {
                let mut rig = rig(session, true).expect("built before");
                rig.pump(100);
                let start = Instant::now();
                rig.pump(QUANTA);
                let per_quantum = start.elapsed().as_nanos() as f64 / QUANTA as f64;
                round_total += per_quantum;
                if name.ends_with(" / as saved") {
                    saved.entry(name.clone()).or_default().push(per_quantum);
                }
            }
        }
        totals.push(round_total / sessions.len() as f64);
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
    println!("TIMING   {}", describe(&mut totals));
    for (name, mut values) in saved {
        println!("TIMING {name}: {}", describe(&mut values));
    }
}

/// What one feed delay line costs per quantum (a copy of the source block and
/// a stereo 128-frame pass through a ring of the full 250 ms): the price every
/// aligned feed pays, whatever its delay. Not pass/fail; same switch as
/// `layer_h_cost_per_quantum`.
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
