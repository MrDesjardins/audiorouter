//! Finding F40 (configuration review, WP4 stage 4b round 2, item M): what a tool
//! still plays, or still holds, around a privacy latch.
//!
//! A microphone says one phrase of six quanta (768 frames) and is silent for the
//! rest of a 160-quantum run. The privacy latch goes on at quantum 2 (mid phrase)
//! and off at quantum 6 (the first silent quantum), so everything a tool plays
//! from quantum 6 on can only come from what it kept of the sound it was given
//! before or during the latch. The test
//! measures, per tool kind and per worker:
//!
//! * `during`: the peak a tool plays while the latch is on (quanta 2 to 5),
//! * `after`: the frames from the release to the last sample of sound, before
//!   the end of the run.
//!
//! Both are what a listener would hear of a microphone that was muted. The
//! workers are the three the product runs: the one-source graph of
//! `RuntimeProcessor` (endpoint, loopback, cable workers: "single"), the Mixer
//! worker (`RealtimeMixerFanout`, shipped compiler: "mixer") and the connected
//! worker (the same, compiled by `connected_mixers`: "connected"). It records
//! behaviour; it changes none. `AUDIOROUTER_PRIVACY_TAILS=1` prints the table.
use std::collections::HashMap;

use audiorouter_domain::{NodeKind, Session};
use audiorouter_engine::{
    compile_session_at_sample_rate_with_plugins_and_audio, RuntimeGeneration, RuntimeProcessor,
};

use crate::differential::{fanout_trace, Event};
use crate::graph::{connect, find_mut, new_session, node, role, tool_kinds, Role};
use crate::harness::{capture_block, distinct_levels, Drive, Signal, FRAMES};
use crate::oracle::columns;

const LATCH_ON: usize = 2;
const LATCH_OFF: usize = 6;
const RUN: usize = crate::harness::PHRASE_QUANTA;

/// What one tool played around the latch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tail {
    /// Largest sample while the latch was on.
    pub during: f32,
    /// Frames from the release to the last sound before the end of the run.
    pub after: usize,
}

/// Where the tool sits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    /// Input → tool → output: the one-source graph.
    Single,
    /// Input → tool → Mixer → output.
    BeforeMixer,
    /// Input → Mixer → tool → output.
    AfterMixer,
}

/// A tool's settings for the measurement: the neutral ones, except where a
/// neutral tool keeps nothing (a delay of zero).
fn configured(kind: NodeKind, session: &mut Session, id: &str) {
    let node = find_mut(session, id);
    if kind == NodeKind::Delay {
        node.parameters.insert("delayMs".into(), 250.0.into());
    }
}

pub fn session_for(kind: NodeKind, layout: Layout) -> Session {
    let mut nodes = vec![
        node("s", NodeKind::PhysicalInput, 2),
        node("t", kind, 2),
        node("o", NodeKind::PhysicalOutput, 2),
    ];
    if layout != Layout::Single {
        nodes.push(node("m", NodeKind::Mixer, 2));
    }
    let mut session = new_session(nodes);
    match layout {
        Layout::Single => {
            connect(&mut session, "s", "t");
            connect(&mut session, "t", "o");
        }
        Layout::BeforeMixer => {
            connect(&mut session, "s", "t");
            connect(&mut session, "t", "m");
            connect(&mut session, "m", "o");
        }
        Layout::AfterMixer => {
            connect(&mut session, "s", "m");
            connect(&mut session, "m", "t");
            connect(&mut session, "t", "o");
        }
    }
    configured(kind, &mut session, "t");
    session
}

fn phrase_drive(session: &Session) -> Drive {
    Drive {
        values: distinct_levels(columns(session).len()),
        signal: Signal::Phrase,
    }
}

/// Reads a run of per-quantum blocks (channel-major) into a [`Tail`].
fn tail_of(quanta: &[Vec<Vec<f32>>]) -> Tail {
    let mut during = 0.0f32;
    for block in &quanta[LATCH_ON..LATCH_OFF] {
        for channel in block {
            for sample in channel {
                during = during.max(sample.abs());
            }
        }
    }
    let mut after = 0;
    for (quantum, block) in quanta.iter().enumerate().skip(LATCH_OFF) {
        for frame in 0..FRAMES {
            if block.iter().any(|channel| channel[frame].abs() > 1e-6) {
                after = (quantum - LATCH_OFF) * FRAMES + frame + 1;
            }
        }
    }
    Tail { during, after }
}

/// The tool in the one-source graph of `RuntimeProcessor`.
pub fn single_chain(kind: NodeKind) -> Option<Tail> {
    let session = session_for(kind, Layout::Single);
    let drive = phrase_drive(&session);
    let columns = columns(&session);
    let graph = compile_session_at_sample_rate_with_plugins_and_audio(
        &session,
        RuntimeGeneration::new(1),
        48_000,
        &HashMap::new(),
        &HashMap::new(),
    )
    .ok()?;
    let processor = RuntimeProcessor::default();
    processor.publish(graph);
    let mut quanta = Vec::new();
    for quantum in 0..RUN {
        if quantum == LATCH_ON {
            processor.set_privacy_muted(true);
        }
        if quantum == LATCH_OFF {
            processor.set_privacy_muted(false);
        }
        let mut block = capture_block(&session, &columns, &drive, "s", quantum);
        processor.process(&mut block);
        quanta.push(crate::harness::read(&block));
    }
    Some(tail_of(&quanta))
}

/// The tool in the Mixer worker, compiled by the shipped compiler or the
/// connected one.
pub fn mixer_worker(kind: NodeKind, layout: Layout, connected: bool) -> Option<Tail> {
    let session = session_for(kind, layout);
    let drive = phrase_drive(&session);
    let events = [
        (LATCH_ON, Event::Privacy(true)),
        (LATCH_OFF, Event::Privacy(false)),
    ];
    let trace = fanout_trace(&session, &drive, connected, &events).ok()?;
    let quanta: Vec<_> = trace
        .run
        .quanta
        .iter()
        .take(RUN)
        .map(|outputs| outputs.get("o").cloned().unwrap_or_default())
        .collect();
    (quanta.len() == RUN && quanta.iter().all(|block| !block.is_empty())).then(|| tail_of(&quanta))
}

/// Tool kinds the measurement covers: a plugin needs a worker, and is measured
/// by its own tests.
pub fn measured_kinds() -> Vec<NodeKind> {
    tool_kinds()
        .into_iter()
        .filter(|kind| role(*kind) == Role::Tool && *kind != NodeKind::Plugin)
        .collect()
}

/// What each tool kind plays around the latch today (finding F40), as
/// `(kind, audible during the latch in the one-source graph, frames after the
/// release in the one-source graph, frames after the release in a Mixer worker)`.
/// A Mixer worker clears the output during the latch but lets every tool keep
/// processing the live microphone, so what it plays after the release is sound
/// captured WHILE muted; the one-source graph silences the tool's input, so it
/// plays only the sound captured before the latch (and its tail is audible during
/// the latch when it is shorter than the latch). A tool not listed has no memory.
/// Every kind is checked: a new tool that remembers sound fails here until it is
/// measured and listed (or the leak is fixed and its row becomes zero).
const KNOWN: &[(NodeKind, bool, usize, usize)] = &[
    (NodeKind::Limiter, true, 0, 240),
    (NodeKind::Delay, false, 11_488, 12_000),
    (NodeKind::Pitch, true, 1_248, 1_770),
    (NodeKind::Declick, true, 0, 64),
    (NodeKind::Denoise, false, 512, 1_024),
    (NodeKind::SpeechDenoise, false, 1_277, 1_787),
    (NodeKind::SpectralGate, false, 512, 1_024),
    (NodeKind::FunVoiceChanger, false, 512, 1_024),
];

#[test]
fn what_every_tool_plays_around_the_privacy_latch_is_the_recorded_table() {
    let print = std::env::var("AUDIOROUTER_PRIVACY_TAILS").is_ok();
    for kind in measured_kinds() {
        let single = single_chain(kind).expect("the one-source graph compiles");
        let worlds = [
            ("mixer-after", mixer_worker(kind, Layout::AfterMixer, false)),
            (
                "mixer-before",
                mixer_worker(kind, Layout::BeforeMixer, false),
            ),
            (
                "connected-after",
                mixer_worker(kind, Layout::AfterMixer, true),
            ),
            (
                "connected-before",
                mixer_worker(kind, Layout::BeforeMixer, true),
            ),
        ];
        if print {
            println!("TAILS {kind:?}: single {single:?}, {worlds:?}");
        }
        let (audible, after_single, after_mixer) = KNOWN
            .iter()
            .find(|row| row.0 == kind)
            .map_or((false, 0, 0), |row| (row.1, row.2, row.3));
        assert_eq!(
            single.during > 1e-6,
            audible,
            "{kind:?}: audible during the latch in the one-source graph ({single:?})"
        );
        assert_eq!(single.after, after_single, "{kind:?}: one-source graph");
        for (name, tail) in worlds {
            let tail = tail.unwrap_or_else(|| panic!("{kind:?} {name}: refused"));
            assert_eq!(tail.during, 0.0, "{kind:?} {name}: sound during the latch");
            assert_eq!(
                tail.after, after_mixer,
                "{kind:?} {name}: after the release"
            );
        }
    }
}
