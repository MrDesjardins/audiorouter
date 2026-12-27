//! The named list of known gaps: routes a user can build that the engine
//! refuses today. Stage 4c of WP4 closed F2 to F10, F18, F19, F21, F23, F27, F28, F32 to F34,
//! F36 and F37; what is left is the limits, a route nothing receives, no route, and F42.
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

use NodeKind::{Mixer, PhysicalInput as Mic, PhysicalOutput as Out, Plugin};

/// What is left of the table after WP4 stage 4c: the other entries (F2 to F10,
/// F18, F19, F21, F23, F27, F28, F32 to F34, F36, F37) were closed when every
/// path moved to the connected compiler, and are deleted, not narrowed. An
/// entry is a refusal the engine still gives: the limits, a route with nothing
/// to receive it, no route at all, and a dry copy beside a plugin.
pub const ENTRIES: &[Entry] = &[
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
        id: "F42",
        reason: Reason::DryBesidePlugin,
        standing: Standing::Gap,
        summary: "one input reaches a Mixer both through a plugin and without it: the plugin's \
                  pipeline depth is not bounded yet, so the dry copy cannot be lined up",
        example: || {
            build(
                &[("s", Mic), ("p", Plugin), ("m", Mixer), ("o", Out)],
                &[("s", "m"), ("s", "p"), ("p", "m"), ("m", "o")],
                &[],
            )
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
        Reason::NothingConnected => &["UnsupportedTopology"],
        Reason::OverLimit => &["UnsupportedPath", "UnsupportedTopology", "InvalidGraph"],
        Reason::DryBesidePlugin | Reason::NoOutputAlone => {
            &["UnsupportedPath", "UnsupportedTopology"]
        }
    }
}

/// The entry a reason belongs to. Every reason has one.
pub fn entry_for(reason: Reason) -> &'static Entry {
    let id = match reason {
        Reason::OverLimit => "F11",
        Reason::DryBesidePlugin => "F42",
        Reason::NoOutputAlone => "I1",
        Reason::NothingConnected => "I2",
    };
    ENTRIES
        .iter()
        .find(|entry| entry.id == id)
        .expect("every reason has an entry")
}
