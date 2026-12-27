//! WP4 stage 4b, review round 3 (item 1): what a live edit costs the dry copy.
//!
//! A replacement graph starts with empty delay lines, so after any edit the dry
//! copy of a feed that waits for a latency tool is silent for as long as it
//! waits. The processed copy restarts its tool on the same edit, and a fresh tool
//! is silent for its own latency. This measures both for every latency tool and
//! requires the dry gap never to be longer than the tool's own, so the delay
//! line adds no silence the edit did not already cost.
//!
//! `AUDIOROUTER_EDIT_GAP=1` prints the table.
use audiorouter_domain::{NodeKind, Session};
use NodeKind::{FirFilter, Mixer, PhysicalInput as Mic, PhysicalOutput as Out};

use crate::align::latency_tools;
use crate::differential::{fanout_trace, noise_drive, Event};
use crate::gaps::build;
use crate::graph::find_mut;
use crate::harness::{compile_choosing, FRAMES};

const EDIT_AT: usize = 8;

fn with_tool(kind: NodeKind, links: &[(&str, &str)]) -> Session {
    let mut session = build(
        &[("s", Mic), ("t", kind), ("m", Mixer), ("o", Out)],
        links,
        &[],
    );
    if kind == FirFilter {
        find_mut(&mut session, "t")
            .parameters
            .insert("mediaId".into(), serde_json::json!("ir"));
    }
    session
}

/// Frames from the edit until output `o` plays at a tenth of its steady peak.
fn gap_after_a_rename(session: &Session) -> Option<usize> {
    let drive = noise_drive(session);
    let mut edited = session.clone();
    find_mut(&mut edited, "o").name = "renamed".into();
    let trace = fanout_trace(session, &drive, true, &[(EDIT_AT, Event::Replace(edited))]).ok()?;
    let stream = trace.run.stream("o")?.remove(0);
    let after = &stream[EDIT_AT * FRAMES..];
    // Steady level: the largest sample of the last four quanta. A restarted tool
    // can fade in (a Pitch shifter's first window is a rising edge of a few
    // frames), so "playing" is the first sample that reaches a tenth of it.
    let steady = after[after.len() - 4 * FRAMES..]
        .iter()
        .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
    if steady <= 0.0 {
        return None;
    }
    after.iter().position(|sample| sample.abs() >= 0.1 * steady)
}

/// Tools whose own state is carried over a live replacement (`carry_voice_changers_from`):
/// the processed copy plays on without a gap while the dry copy restarts, so the dry
/// copy is silent for its whole delay and the mix dips for that long. Known, recorded in
/// the plan (finding F43); a fix would carry the dry line too, which the privacy rule
/// forbids.
const CARRIES_ITS_OWN_STATE: &[NodeKind] = &[NodeKind::FunVoiceChanger];

#[test]
fn the_dry_copy_is_never_silent_longer_than_the_tool_restarting_beside_it() {
    let print = std::env::var("AUDIOROUTER_EDIT_GAP").is_ok();
    for kind in latency_tools() {
        let both = with_tool(kind, &[("s", "m"), ("s", "t"), ("t", "m"), ("m", "o")]);
        let wet_only = with_tool(kind, &[("s", "t"), ("t", "m"), ("m", "o")]);
        let drive = noise_drive(&both);
        let compiled = compile_choosing(&both, &drive, true, true).expect("compiles");
        let dry_edge = both
            .edges
            .iter()
            .find(|edge| edge.source_node.as_str() == "s" && edge.destination_node.as_str() == "m")
            .expect("the dry edge");
        let dry = compiled.set.planned_delays_for_differential_tests()[&dry_edge.id];
        let wet = gap_after_a_rename(&wet_only).expect("the tool plays");
        let together = gap_after_a_rename(&both).expect("the pair plays");
        if print {
            println!(
                "EDITGAP {kind:?}: dry line {dry} frames, tool alone {wet}, dry and tool together {together}"
            );
        }
        if CARRIES_ITS_OWN_STATE.contains(&kind) {
            assert!(
                wet < dry,
                "{kind:?} no longer carries its own state: remove it from the list"
            );
            continue;
        }
        assert!(
            dry <= wet,
            "{kind:?}: the dry copy waits {dry} frames after an edit, the restarted tool only {wet}"
        );
        assert!(
            together <= dry.max(wet),
            "{kind:?}: the pair is silent for {together} frames after an edit"
        );
    }
}
