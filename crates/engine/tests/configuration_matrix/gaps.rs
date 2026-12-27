//! The named list of known gaps: routes a user can build that the engine
//! refuses today (configuration review findings F2 to F11, F18, F19, F21, F23).
//!
//! An entry is a structural predicate (a [`Reason`], decided from the session
//! alone by `refusal.rs`), the refusal it excuses, and one minimal example.
//! The suite fails when
//!
//! 1. a graph is refused and no entry's predicate holds for it,
//! 2. a graph that plays satisfies an entry's predicate, or an entry's own
//!    example starts to play (the gap is fixed: delete the entry), or
//! 3. an entry matches no graph the matrix generated.
//!
//! A predicate never says "the engine refused": it names the shape.
//!
//! An entry can only excuse a refusal. Wrong audio is never on this list.
use audiorouter_domain::{NodeKind, Session};

use crate::graph::{connect, new_session, node, set_flags};
use crate::refusal::Reason;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Standing {
    /// A route that should play (owner decision 2026-12-26: F2 to F10).
    Gap,
    /// A refusal that is by design (NFR-12 limits, nothing to play). It must
    /// still give a clear message, which WP5 checks.
    Intended,
}

pub struct Entry {
    pub id: &'static str,
    pub reason: Reason,
    pub standing: Standing,
    pub summary: &'static str,
    pub example: fn() -> Session,
}

/// `(id, kind)` nodes (all stereo), `(from, to)` connections and
/// `(id, enabled, bypass)` flags.
pub fn build(
    nodes: &[(&str, NodeKind)],
    links: &[(&str, &str)],
    flags: &[(&str, bool, bool)],
) -> Session {
    let mut session = new_session(nodes.iter().map(|(id, kind)| node(id, *kind, 2)).collect());
    for (from, to) in links {
        connect(&mut session, from, to);
    }
    for (id, enabled, bypass) in flags {
        set_flags(&mut session, id, *enabled, *bypass);
    }
    session
}

use NodeKind::{
    Gain, InputSwitch, Meter, Mixer, OutputSwitch, PhysicalInput as Mic, PhysicalOutput as Out,
    Plugin, Recorder, Soundboard,
};

pub const ENTRIES: &[Entry] = &[
    Entry {
        id: "F2",
        reason: Reason::SharedUpstreamMixer,
        standing: Standing::Gap,
        summary: "the same input reaches one Mixer twice (dry and through a tool)",
        example: || {
            build(
                &[("s", Mic), ("g", Gain), ("m", Mixer), ("o", Out)],
                &[("s", "m"), ("s", "g"), ("g", "m"), ("m", "o")],
                &[],
            )
        },
    },
    Entry {
        id: "F3",
        reason: Reason::TapFromOrigin,
        standing: Standing::Gap,
        summary: "the raw input also goes to a second output while a processed copy feeds a Mixer",
        example: || {
            build(
                &[
                    ("s", Mic),
                    ("g", Gain),
                    ("m", Mixer),
                    ("o", Out),
                    ("p", Out),
                ],
                &[("s", "g"), ("g", "m"), ("m", "o"), ("s", "p")],
                &[],
            )
        },
    },
    Entry {
        id: "F4",
        reason: Reason::TapFromChain,
        standing: Standing::Gap,
        summary: "a second output taken from the middle of a chain before a Mixer",
        example: || {
            build(
                &[
                    ("s", Mic),
                    ("g", Gain),
                    ("h", Gain),
                    ("m", Mixer),
                    ("o", Out),
                    ("p", Out),
                ],
                &[("s", "g"), ("g", "h"), ("h", "m"), ("m", "o"), ("g", "p")],
                &[],
            )
        },
    },
    Entry {
        id: "F5",
        reason: Reason::DanglingTool,
        standing: Standing::Gap,
        summary: "a tool whose audio goes nowhere beside a route that plays",
        example: || {
            build(
                &[("s", Mic), ("t", Meter), ("o", Out)],
                &[("s", "o"), ("s", "t")],
                &[],
            )
        },
    },
    Entry {
        id: "F6",
        reason: Reason::NoOutputBesidePlayable,
        standing: Standing::Gap,
        summary: "an unfinished path (input into a Mixer with no output) stops a complete one",
        example: || {
            build(
                &[("s", Mic), ("o", Out), ("u", Mic), ("m", Mixer)],
                &[("s", "o"), ("u", "m")],
                &[],
            )
        },
    },
    Entry {
        id: "F7",
        reason: Reason::InactiveConvergence,
        standing: Standing::Gap,
        summary: "the only Mixer or Input Switch is off or bypassed (GRAPH-05: silence)",
        example: || {
            build(
                &[("s", Mic), ("m", Mixer), ("o", Out)],
                &[("s", "m"), ("m", "o")],
                &[("m", false, false)],
            )
        },
    },
    Entry {
        id: "F8",
        reason: Reason::BypassedOutput,
        standing: Standing::Gap,
        summary: "an output or Recorder is bypassed (an off one is accepted)",
        example: || {
            build(
                &[("s", Mic), ("o", Out)],
                &[("s", "o")],
                &[("o", true, true)],
            )
        },
    },
    Entry {
        id: "F9",
        reason: Reason::NothingLeft,
        standing: Standing::Gap,
        summary: "the only connected input is off, beside an input nothing is connected to",
        example: || {
            build(
                &[("s", Mic), ("o", Out), ("u", Mic)],
                &[("s", "o")],
                &[("s", false, false)],
            )
        },
    },
    Entry {
        id: "F10",
        reason: Reason::SharedUpstreamSwitch,
        standing: Standing::Gap,
        summary: "one input into both sides of an Input Switch (A/B of one source)",
        example: || {
            build(
                &[("s", Mic), ("w", InputSwitch), ("o", Out)],
                &[("s", "w.a"), ("s", "w.b"), ("w", "o")],
                &[],
            )
        },
    },
    Entry {
        id: "F11",
        reason: Reason::OverLimit,
        standing: Standing::Intended,
        summary: "more than 8 outputs, 8 inputs, 8 Mixer inputs or 16 tools in a chain (NFR-12)",
        example: || {
            let outputs = ["o1", "o2", "o3", "o4", "o5", "o6", "o7", "o8", "o9"];
            let mut nodes = vec![("s", Mic)];
            nodes.extend(outputs.iter().map(|id| (*id, Out)));
            let links: Vec<(&str, &str)> = outputs.iter().map(|id| ("s", *id)).collect();
            build(&nodes, &links, &[])
        },
    },
    Entry {
        id: "F18",
        reason: Reason::NoEnabledOutput,
        standing: Standing::Gap,
        summary: "two or more Mixers or switches, and every output off (one Mixer plays silence)",
        example: || {
            build(
                &[("s", Mic), ("m", Mixer), ("n", Mixer), ("o", Out)],
                &[("s", "m"), ("m", "n"), ("n", "o")],
                &[("o", false, false)],
            )
        },
    },
    Entry {
        id: "F19",
        reason: Reason::RecorderInChain,
        standing: Standing::Gap,
        summary: "a Recorder with something after it (record and pass the audio on)",
        example: || {
            build(
                &[("s", Mic), ("r", Recorder), ("o", Out)],
                &[("s", "r"), ("r", "o")],
                &[],
            )
        },
    },
    Entry {
        id: "F21",
        reason: Reason::StartsAtUnfedNode,
        standing: Standing::Gap,
        summary:
            "nothing can sound, and a Mixer nothing feeds leads to an output (should be silence)",
        example: || {
            build(&[("m", Mixer), ("o", Out)], &[("m", "o")], &[])
        },
    },
    Entry {
        id: "F23",
        reason: Reason::GeneratorIntoNarrowPlugin,
        standing: Standing::Gap,
        summary: "a generated sound (Test Signal, file, Soundboard, instrument) straight into a mono plugin card, with no Mixer first",
        example: || {
            // Plugin cards are mono until their worker says otherwise.
            let mut session = new_session(vec![
                node("s", Soundboard, 2),
                node("t", Plugin, 1),
                node("o", Out, 2),
            ]);
            connect(&mut session, "s", "t");
            connect(&mut session, "t", "o");
            session
        },
    },
    Entry {
        id: "F27",
        reason: Reason::DanglingOutputSwitch,
        standing: Standing::Gap,
        summary: "an Output Switch with nothing connected to either side, beside a route that plays",
        example: || {
            let mut session = new_session(vec![
                node("s", Mic, 2),
                node("o", Out, 2),
                node("x", OutputSwitch, 2),
            ]);
            connect(&mut session, "s", "o");
            connect(&mut session, "s", "x");
            session
        },
    },
    Entry {
        id: "F28",
        reason: Reason::OutputSwitchBeforeMixer,
        standing: Standing::Gap,
        summary: "an Output Switch in front of a Mixer's input (input, Output Switch, Mixer, output)",
        example: || {
            let mut session = new_session(vec![
                node("s", Mic, 2),
                node("x", OutputSwitch, 2),
                node("m", Mixer, 2),
                node("o", Out, 2),
            ]);
            connect(&mut session, "s", "x");
            connect(&mut session, "x.a", "m");
            connect(&mut session, "m", "o");
            session
        },
    },
    Entry {
        id: "F34",
        reason: Reason::UnfedNarrowSwitch,
        standing: Standing::Gap,
        summary: "a mono Output Switch that nothing feeds, in a session where nothing can sound: it starts, then every block fails (ShapeMismatch), whatever it feeds (its silent stand-in is stereo)",
        example: || {
            let mut session = new_session(vec![node("x", OutputSwitch, 1), node("o", Out, 2)]);
            connect(&mut session, "x.a", "o");
            session
        },
    },
    Entry {
        id: "F36",
        reason: Reason::MixedWidthChainCutByOffTap,
        standing: Standing::Gap,
        summary: "a Mixer input chain of tools of two widths (mono Gain, then a stereo Gain) with a tool that is off, or a Recorder that is off, hanging from one of them: refused, while the same chain without the off branch plays (the off branch stops `harmonize_chain_widths` joining the run, lib.rs ~8541 and ~8549 count its edge, then `compile_path_entry` ~8173 refuses the entry matrix)",
        example: || {
            let mut session = new_session(vec![
                node("s", Mic, 2),
                node("g", Gain, 1),
                node("r", Recorder, 1),
                node("h", Gain, 2),
                node("m", Mixer, 2),
                node("o", Out, 2),
            ]);
            for (from, to) in [("s", "g"), ("g", "r"), ("g", "h"), ("h", "m"), ("m", "o")] {
                connect(&mut session, from, to);
            }
            set_flags(&mut session, "r", false, false);
            session
        },
    },
    Entry {
        id: "F37",
        reason: Reason::MixedWidthPlugins,
        standing: Standing::Gap,
        summary: "with one Mixer or none, two Plugin cards of different widths in one run of tools (a stereo card then a mono one, even through a Gain, off or bypassed): refused; a tap between them, or two Mixers, and it plays (`harmonize_chain_widths` lib.rs ~8561 sizes the run by its first plugin; the other card's worker no longer fits)",
        example: || {
            let mut session = new_session(vec![
                node("s", Mic, 2),
                node("a", Plugin, 2),
                node("b", Plugin, 1),
                node("o", Out, 2),
            ]);
            for (from, to) in [("s", "a"), ("a", "b"), ("b", "o")] {
                connect(&mut session, from, to);
            }
            session
        },
    },
    Entry {
        id: "F32",
        reason: Reason::NarrowSwitchBeforeMixer,
        standing: Standing::Gap,
        summary: "an Output Switch narrower than the Mixer it feeds, on a route that compiles (a Recorder in front of the switch, or a source shared with another Mixer feed): the route starts, then every block fails (ShapeMismatch)",
        example: || {
            let mut session = new_session(vec![
                node("s", Mic, 2),
                node("r", Recorder, 2),
                node("x", OutputSwitch, 1),
                node("m", Mixer, 2),
                node("o", Out, 2),
            ]);
            connect(&mut session, "s", "m");
            connect(&mut session, "s", "r");
            connect(&mut session, "r", "x");
            connect(&mut session, "x.a", "m");
            connect(&mut session, "m", "o");
            session
        },
    },
    Entry {
        id: "I1",
        reason: Reason::NoOutputAlone,
        standing: Standing::Intended,
        summary: "the only path has an input and nothing to receive it",
        example: || build(&[("s", Mic), ("m", Mixer)], &[("s", "m")], &[]),
    },
    Entry {
        id: "I2",
        reason: Reason::NothingConnected,
        standing: Standing::Intended,
        summary: "no connection exists, so there is no route",
        example: || build(&[("s", Mic), ("o", Out)], &[], &[]),
    },
];

/// The compile errors a reason may produce. A refusal whose error is none of
/// these for any reason found in the path it names is not explained by them.
pub fn allowed_kinds(reason: Reason) -> &'static [&'static str] {
    match reason {
        Reason::NothingConnected | Reason::NothingLeft => &["UnsupportedTopology"],
        Reason::OverLimit => &["UnsupportedPath", "UnsupportedTopology", "InvalidGraph"],
        Reason::StartsAtUnfedNode
        | Reason::MixedWidthChainCutByOffTap
        | Reason::MixedWidthPlugins => &["UnsupportedPath", "UnsupportedTopology"],
        Reason::InactiveConvergence
        | Reason::SharedUpstreamMixer
        | Reason::SharedUpstreamSwitch
        | Reason::TapFromOrigin
        | Reason::TapFromChain
        | Reason::DanglingTool
        | Reason::BypassedOutput
        | Reason::NoOutputBesidePlayable
        | Reason::NoOutputAlone
        | Reason::NoOutput
        | Reason::NoEnabledOutput
        | Reason::RecorderInChain
        | Reason::DanglingOutputSwitch
        | Reason::OutputSwitchBeforeMixer
        | Reason::GeneratorIntoNarrowPlugin => &["UnsupportedPath", "UnsupportedTopology"],
        // Compiles; fails while the audio runs.
        Reason::NarrowSwitchBeforeMixer | Reason::UnfedNarrowSwitch => &["Process"],
    }
}

/// The entry a reason belongs to. Every reason has one, and `NoOutput` is
/// resolved before it gets here (see `refusal::analyse`).
pub fn entry_for(reason: Reason) -> &'static Entry {
    let id = match reason {
        Reason::SharedUpstreamMixer => "F2",
        Reason::TapFromOrigin => "F3",
        Reason::TapFromChain => "F4",
        Reason::DanglingTool => "F5",
        Reason::NoOutputBesidePlayable => "F6",
        Reason::InactiveConvergence => "F7",
        Reason::BypassedOutput => "F8",
        Reason::NothingLeft => "F9",
        Reason::SharedUpstreamSwitch => "F10",
        Reason::OverLimit => "F11",
        Reason::NoEnabledOutput => "F18",
        Reason::RecorderInChain => "F19",
        Reason::StartsAtUnfedNode => "F21",
        Reason::GeneratorIntoNarrowPlugin => "F23",
        Reason::DanglingOutputSwitch => "F27",
        Reason::OutputSwitchBeforeMixer => "F28",
        Reason::MixedWidthChainCutByOffTap => "F36",
        Reason::MixedWidthPlugins => "F37",
        Reason::NarrowSwitchBeforeMixer => "F32",
        Reason::UnfedNarrowSwitch => "F34",
        Reason::NoOutputAlone => "I1",
        Reason::NothingConnected => "I2",
        Reason::NoOutput => unreachable!("resolved into F6 or I1 by refusal::analyse"),
    };
    ENTRIES
        .iter()
        .find(|entry| entry.id == id)
        .expect("every reason has an entry")
}
