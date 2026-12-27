//! Finding F40 (configuration review, WP4 stage 4b): sound captured while the
//! privacy latch is on must never come out of any tool, in any worker, after the
//! latch is released.
//!
//! Before the fix the Mixer workers cleared only the final output while the
//! latch was on. Every tool kept taking the live microphone, so a Delay, a
//! Limiter's lookahead, a Pitch window or a Time Shift buffer played sound that
//! was captured WHILE muted as soon as the latch was released (up to 12,000
//! frames for a 250 ms Delay). The one-source graph (`RuntimeProcessor`) silences
//! the tool's input and never had the leak.
//!
//! The check is an equality, not a threshold: a run with the live microphone
//! under the latch must come out bit-identical to a run in which the microphone
//! said nothing during the latch window (`Signal::PhraseWithGap`), for every tool
//! kind, every layout (the tool before or after a Mixer), every worker (the
//! one-source graph, the shipped Mixer compiler, the connected-Mixer compiler),
//! and several latch lengths, including one released while a tool still holds
//! earlier sound, and one released while the microphone is still talking. Sound
//! from BEFORE the latch may still come out (a tool's tail, finding F40's
//! "pre-latch tail"); sound captured during it may not.
//!
//! A second table records that pre-latch tail of the one-source graph
//! (unchanged by the fix) and requires every Mixer worker to play the same one.
//! `AUDIOROUTER_PRIVACY_TAILS=1` prints it.
use std::collections::HashMap;

use audiorouter_domain::{NodeKind, Session};
use audiorouter_engine::{
    compile_session_at_sample_rate_with_plugins_and_audio, RuntimeGeneration, RuntimeProcessor,
};

use crate::differential::{fanout_trace, Event};
use crate::graph::{connect, find_mut, new_session, node, role, tool_kinds, Role};
use crate::harness::{capture_block, distinct_levels, Drive, Signal, FRAMES};
use crate::oracle::columns;

const RUN: usize = crate::harness::PHRASE_QUANTA;

/// The quanta the latch is on: from `on` up to, not including, `off`.
#[derive(Clone, Copy, Debug)]
pub struct Latch {
    pub on: usize,
    pub off: usize,
}

/// The latch of the pre-latch tail table: on at quantum 2 (mid phrase), off at
/// quantum 6 (the first silent quantum).
const TABLE_LATCH: Latch = Latch { on: 2, off: 6 };

/// Latches the equality is checked for. The phrase is quanta 0 to 5.
const LATCHES: [Latch; 5] = [
    // Off after the phrase: everything a tool plays from then on is memory.
    Latch { on: 2, off: 6 },
    // Off while the microphone is still talking: live sound resumes.
    Latch { on: 1, off: 3 },
    // One quantum.
    Latch { on: 4, off: 5 },
    // On before any sound and held past the phrase: the whole phrase is muted.
    Latch { on: 0, off: 20 },
    // Off just after a tool's memory (a Pitch or Denoise window) has begun to
    // empty into the latch.
    Latch { on: 3, off: 8 },
];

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
    /// The input feeds a Mixer and, beside it, the tool that has an output of its
    /// own: the tool reads the input directly (a branch from the staged source).
    Branch,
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
    // The stand-in the harness binds to this ID keeps one quantum of sound.
    let tool = if kind == NodeKind::Plugin {
        "latent"
    } else {
        "t"
    };
    let mut nodes = vec![
        node("s", NodeKind::PhysicalInput, 2),
        node(tool, kind, 2),
        node("o", NodeKind::PhysicalOutput, 2),
    ];
    if layout != Layout::Single {
        nodes.push(node("m", NodeKind::Mixer, 2));
    }
    if layout == Layout::Branch {
        nodes.push(node("o2", NodeKind::PhysicalOutput, 2));
    }
    let mut session = new_session(nodes);
    match layout {
        Layout::Single => {
            connect(&mut session, "s", tool);
            connect(&mut session, tool, "o");
        }
        Layout::BeforeMixer => {
            connect(&mut session, "s", tool);
            connect(&mut session, tool, "m");
            connect(&mut session, "m", "o");
        }
        Layout::AfterMixer => {
            connect(&mut session, "s", "m");
            connect(&mut session, "m", tool);
            connect(&mut session, tool, "o");
        }
        Layout::Branch => {
            connect(&mut session, "s", tool);
            connect(&mut session, tool, "o");
            connect(&mut session, "s", "m");
            connect(&mut session, "m", "o2");
        }
    }
    configured(kind, &mut session, tool);
    session
}

/// When a Time Shift is told to jump back: a few quanta after the latch is off,
/// so the buffer (which holds the whole run, 10 seconds long) plays back what it
/// recorded under the latch, if it recorded any.
fn rewind_at(latch: Latch) -> usize {
    latch.off + 3
}

/// The phrase, with the quanta of `gap` (if any) said by nobody.
fn phrase_drive(session: &Session, gap: Option<Latch>) -> Drive {
    Drive {
        values: distinct_levels(columns(session).len()),
        signal: match gap {
            None => Signal::Phrase,
            Some(latch) => Signal::PhraseWithGap {
                from: latch.on,
                to: latch.off,
            },
        },
    }
}

type Quanta = Vec<Vec<Vec<f32>>>;

/// Reads a run of per-quantum blocks (channel-major) into a [`Tail`].
fn tail_of(quanta: &[Vec<Vec<f32>>], latch: Latch) -> Tail {
    let mut during = 0.0f32;
    for block in &quanta[latch.on..latch.off] {
        for channel in block {
            for sample in channel {
                during = during.max(sample.abs());
            }
        }
    }
    let mut after = 0;
    for (quantum, block) in quanta.iter().enumerate().skip(latch.off) {
        for frame in 0..FRAMES {
            if block.iter().any(|channel| channel[frame].abs() > 1e-6) {
                after = (quantum - latch.off) * FRAMES + frame + 1;
            }
        }
    }
    Tail { during, after }
}

/// Every quantum the one-source graph of `RuntimeProcessor` delivered.
fn single_stream(kind: NodeKind, latch: Latch, gap: Option<Latch>, rewind: bool) -> Option<Quanta> {
    // An ID of its own: Time Shift buffers are shared by session ID.
    let session = crate::harness::fresh(&session_for(kind, Layout::Single));
    let drive = phrase_drive(&session, gap);
    let columns = columns(&session);
    // A Plugin runs in its stand-in worker (it keeps one quantum of sound), as
    // in the Mixer workers: review finding 4 was a plugin's held sound playing
    // after the latch, in `RuntimeProcessor::process` itself.
    let (workers, media) = if kind == NodeKind::Plugin {
        crate::harness::bindings(&session, &drive)
    } else {
        (HashMap::new(), HashMap::new())
    };
    let graph = compile_session_at_sample_rate_with_plugins_and_audio(
        &session,
        RuntimeGeneration::new(1),
        48_000,
        &workers,
        &media,
    )
    .ok()?;
    let processor = RuntimeProcessor::default();
    processor.publish(graph);
    let mut quanta = Vec::new();
    for quantum in 0..RUN {
        if quantum == latch.on {
            processor.set_privacy_muted(true);
        }
        if quantum == latch.off {
            processor.set_privacy_muted(false);
        }
        if rewind && kind == NodeKind::TimeShift && quantum == rewind_at(latch) {
            if let Some(state) = audiorouter_engine::time_shift_state(session.id.as_str(), "t") {
                state.post(audiorouter_dsp::timeshift::TimeShiftCommand::Back);
            }
        }
        let mut block = capture_block(&session, &columns, &drive, "s", quantum);
        processor.process(&mut block);
        quanta.push(crate::harness::read(&block));
    }
    Some(quanta)
}

/// Every quantum a Mixer worker delivered at `o`, compiled by the shipped
/// compiler or the connected one.
fn mixer_stream(
    kind: NodeKind,
    layout: Layout,
    connected: bool,
    latch: Latch,
    gap: Option<Latch>,
    rewind: bool,
) -> Option<Quanta> {
    let session = session_for(kind, layout);
    let drive = phrase_drive(&session, gap);
    let mut events = vec![
        (latch.on, Event::Privacy(true)),
        (latch.off, Event::Privacy(false)),
    ];
    if rewind && kind == NodeKind::TimeShift {
        events.push((
            rewind_at(latch),
            Event::TimeShift(
                "t".into(),
                audiorouter_dsp::timeshift::TimeShiftCommand::Back,
            ),
        ));
    }
    let trace = fanout_trace(&session, &drive, connected, &events).ok()?;
    let quanta: Vec<_> = trace
        .run
        .quanta
        .iter()
        .take(RUN)
        .map(|outputs| outputs.get("o").cloned().unwrap_or_default())
        .collect();
    (quanta.len() == RUN && quanta.iter().all(|block| !block.is_empty())).then_some(quanta)
}

/// The tool in the one-source graph, measured around the table's latch.
pub fn single_chain(kind: NodeKind) -> Option<Tail> {
    single_stream(kind, TABLE_LATCH, None, false).map(|quanta| tail_of(&quanta, TABLE_LATCH))
}

/// The tool in the Mixer worker, measured around the table's latch.
pub fn mixer_worker(kind: NodeKind, layout: Layout, connected: bool) -> Option<Tail> {
    mixer_stream(kind, layout, connected, TABLE_LATCH, None, false)
        .map(|quanta| tail_of(&quanta, TABLE_LATCH))
}

/// Tool kinds the tail table measures: a plugin is covered by the equality test.
pub fn measured_kinds() -> Vec<NodeKind> {
    tool_kinds()
        .into_iter()
        .filter(|kind| role(*kind) == Role::Tool && *kind != NodeKind::Plugin)
        .collect()
}

/// Every kind that can keep sound: the one-source kinds, and a Plugin (the
/// stand-in worker keeps one quantum), measured in every worker.
fn kinds_with_memory() -> Vec<NodeKind> {
    let mut kinds = measured_kinds();
    kinds.push(NodeKind::Plugin);
    kinds
}

/// Each worker and layout a tool is measured in.
fn mixer_worlds() -> [(&'static str, Layout, bool); 6] {
    [
        ("mixer-branch", Layout::Branch, false),
        ("connected-branch", Layout::Branch, true),
        ("mixer-after", Layout::AfterMixer, false),
        ("mixer-before", Layout::BeforeMixer, false),
        ("connected-after", Layout::AfterMixer, true),
        ("connected-before", Layout::BeforeMixer, true),
    ]
}

/// The first difference between two runs, or `None` when they are bit-identical.
fn first_difference(live: &Quanta, silent: &Quanta) -> Option<String> {
    for (quantum, (a, b)) in live.iter().zip(silent).enumerate() {
        for (channel, (x, y)) in a.iter().zip(b).enumerate() {
            for (frame, (p, q)) in x.iter().zip(y).enumerate() {
                if p.to_bits() != q.to_bits() {
                    return Some(format!(
                        "quantum {quantum} frame {frame} channel {channel}: {p} with the live microphone, {q} with a silent one"
                    ));
                }
            }
        }
    }
    None
}

/// The privacy tails the one-source graph has around [`TABLE_LATCH`], as
/// `(kind, audible during the latch, frames after the release)`. Sound from
/// before the latch comes out after the release (a Delay's memory) and never
/// during it: `RuntimeProcessor::process` silences the way out as well as the
/// way in (review finding 4: a plugin's one-quantum hold, and a Limiter's or
/// Pitch's tail, played during the latch before that). A tool not listed has no
/// memory. Every kind is checked: a new tool that remembers sound fails here
/// until it is measured and listed.
const KNOWN: &[(NodeKind, bool, usize)] = &[
    (NodeKind::Limiter, false, 0),
    (NodeKind::Delay, false, 11_488),
    (NodeKind::Pitch, false, 1_248),
    (NodeKind::Declick, false, 0),
    (NodeKind::Denoise, false, 512),
    (NodeKind::SpeechDenoise, false, 1_277),
    (NodeKind::SpectralGate, false, 512),
    (NodeKind::FunVoiceChanger, false, 512),
];

#[test]
fn sound_captured_under_the_latch_never_comes_out_of_any_tool_in_any_worker() {
    let mut checked = 0;
    let mut leaks: Vec<String> = Vec::new();
    for kind in kinds_with_memory() {
        for latch in LATCHES {
            let silent_window = Some(latch);
            if let (Some(live), Some(silent)) = (
                single_stream(kind, latch, None, true),
                single_stream(kind, latch, silent_window, true),
            ) {
                if let Some(difference) = first_difference(&live, &silent) {
                    leaks.push(format!(
                        "{kind:?} one-source graph, latch {latch:?}: {difference}"
                    ));
                }
                checked += 1;
            }
            for (name, layout, connected) in mixer_worlds() {
                let live = mixer_stream(kind, layout, connected, latch, None, true)
                    .unwrap_or_else(|| panic!("{kind:?} {name}: refused"));
                let silent = mixer_stream(kind, layout, connected, latch, silent_window, true)
                    .unwrap_or_else(|| panic!("{kind:?} {name}: refused"));
                if let Some(difference) = first_difference(&live, &silent) {
                    leaks.push(format!("{kind:?} {name}, latch {latch:?}: {difference}"));
                }
                checked += 1;
            }
        }
    }
    assert!(
        leaks.is_empty(),
        "sound captured under the latch came out ({} of {checked} runs):\n{}",
        leaks.len(),
        leaks.join("\n")
    );
    // Every measured kind in every world and latch was compared.
    assert!(
        checked >= kinds_with_memory().len() * LATCHES.len() * 6,
        "{checked}"
    );
}

#[test]
fn what_every_tool_plays_from_before_the_latch_is_the_recorded_table() {
    let print = std::env::var("AUDIOROUTER_PRIVACY_TAILS").is_ok();
    for kind in measured_kinds() {
        let single = single_chain(kind).expect("the one-source graph compiles");
        if print {
            println!("TAILS {kind:?} one-source: {single:?}");
        }
        let (audible, after_single) = KNOWN
            .iter()
            .find(|row| row.0 == kind)
            .map_or((false, 0), |row| (row.1, row.2));
        assert_eq!(
            single.during > 1e-6,
            audible,
            "{kind:?}: audible during the latch in the one-source graph ({single:?})"
        );
        assert_eq!(single.after, after_single, "{kind:?}: one-source graph");
        for (name, layout, connected) in mixer_worlds() {
            let tail = mixer_worker(kind, layout, connected)
                .unwrap_or_else(|| panic!("{kind:?} {name}: refused"));
            if print {
                println!("TAILS {kind:?} {name}: {tail:?} (one-source {single:?})");
            }
            // A Mixer worker clears its output during the latch, so nothing is
            // audible then; after the release it plays the same tail from
            // BEFORE the latch as the one-source graph, and nothing else.
            assert_eq!(tail.during, 0.0, "{kind:?} {name}: sound during the latch");
            assert_eq!(
                tail.after, after_single,
                "{kind:?} {name}: after the release"
            );
        }
    }
}

/// Review finding 4: a plugin keeps a quantum of sound (its worker answers one
/// quantum late), so the quantum heard just before the latch came out as the
/// first quantum under it. The latch must silence the way out as well, in the
/// one-source graph and in every Mixer worker; sound from before the latch may
/// only come out after the release, and only what the plugin still holds then.
#[test]
fn a_plugin_holding_sound_plays_none_of_it_under_the_latch() {
    let single = single_chain(NodeKind::Plugin).expect("the one-source graph compiles");
    assert_eq!(
        single.during, 0.0,
        "one-source graph: a held quantum played under the latch"
    );
    for (name, layout, connected) in mixer_worlds() {
        let tail = mixer_worker(NodeKind::Plugin, layout, connected)
            .unwrap_or_else(|| panic!("Plugin {name}: refused"));
        assert_eq!(
            tail.during, 0.0,
            "{name}: a held quantum played under the latch"
        );
        assert_eq!(tail.after, single.after, "{name}: after the release");
    }
}

/// The latch silences what the tools take, not what the microphone's own meter
/// reads: a privacy mute must not hide measured signal flow (UI-27), and the
/// Mixer after the input reads silence. The microphone says nothing until the
/// latch is on, so a meter that merely kept an old reading would show silence.
#[test]
fn the_input_meter_keeps_reading_the_microphone_while_the_tools_after_it_hear_silence() {
    for connected in [false, true] {
        let session = session_for(NodeKind::Limiter, Layout::BeforeMixer);
        let drive = Drive {
            values: distinct_levels(columns(&session).len()),
            // Sound in quanta 4 and 5 only.
            signal: Signal::PhraseWithGap { from: 0, to: 4 },
        };
        let trace = fanout_trace(
            &session,
            &drive,
            connected,
            &[
                (3, Event::Privacy(true)),
                (6, Event::Probe("s".into())),
                (6, Event::Probe("m".into())),
            ],
        )
        .expect("plays");
        let level = |node: &str| {
            trace
                .probes
                .iter()
                .find(|(at, id, _)| *at == 6 && id == node)
                .map(|probe| probe.2)
                .unwrap_or_else(|| panic!("no probe of {node}"))
        };
        assert!(
            level("s") > -60.0,
            "connected {connected}: the input meter reads {} dB under the latch",
            level("s")
        );
        assert!(
            level("m") < -100.0,
            "connected {connected}: the Mixer reads {} dB under the latch",
            level("m")
        );
    }
}
