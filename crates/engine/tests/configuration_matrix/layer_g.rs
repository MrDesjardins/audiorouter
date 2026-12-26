//! Layer (g) tests: GRAPH-10 alignment. See `align.rs` for the method.
//!
//! GRAPH-10 asks the engine to align the paths of a Mixer before they
//! converge. Today it does not (finding F22): `calculate_latency_compensation`
//! and `FixedDelay` exist but no compiler uses them, so a wet path with 240
//! frames of Limiter lookahead arrives 240 frames after the dry path beside
//! it. The test below states the spec (arrive together) and lists F22 as the
//! one named reason a layout may fail. It fails when
//! - a layout is misaligned and F22 does not apply to it, or
//! - F22 names a layout that is aligned (so F22 is delete-able).
use audiorouter_domain::{NodeKind, Session};

use crate::align::{impulse, is_delta, latency_tools, peak_frame, Recording, SMEAR_TOLERANCE};
use crate::gaps::build;
use crate::graph::{find_mut, set_flags};
use NodeKind::{Delay, Limiter, Mixer, PhysicalInput as Mic, PhysicalOutput as Out};

/// The tool with the settings the matrix uses: a 10 ms Delay, every other
/// tool as `graph::neutral_settings` leaves it.
fn tool_session(kind: NodeKind, nodes: &[(&str, NodeKind)], links: &[(&str, &str)]) -> Session {
    let mut session = build(nodes, links, &[]);
    if kind == Delay {
        find_mut(&mut session, "t")
            .parameters
            .insert("delayMs".into(), serde_json::json!(10.0));
    }
    session
}

fn frame_of(session: &Session, source: &str, sink: &str) -> Result<Option<(usize, bool)>, String> {
    let recording: Recording = impulse(session, source, 0)?;
    let channels = &recording[sink];
    Ok(peak_frame(channels).map(|frame| (frame, is_delta(channels))))
}

fn frames(session: &Session, sources: &[&str]) -> Vec<usize> {
    sources
        .iter()
        .map(|source| {
            frame_of(session, source, "o")
                .unwrap()
                .unwrap_or_else(|| panic!("{source} is silent"))
                .0
        })
        .collect()
}

fn close(a: usize, b: usize, tolerance: usize) -> bool {
    a.abs_diff(b) <= tolerance
}

#[derive(Default)]
struct Report {
    /// Tools whose impulse response was too faint to locate.
    unmeasurable: Vec<NodeKind>,
    /// Questions answered by what the engine does today (Q3, Q4).
    observations: Vec<String>,
    checked: usize,
    /// Layouts that are misaligned and that finding F22 names.
    f22: Vec<String>,
    /// Layouts that fail without F22 explaining it, or that F22 names though
    /// they are aligned. Both fail the test.
    unexpected: Vec<String>,
}

impl Report {
    /// `frames` are where each input arrived; `gap` says whether the inputs
    /// carry different latency, so F22 applies.
    fn aligned(&mut self, label: String, arrivals: &[usize], slack: usize, gap: bool) {
        let together = arrivals.iter().all(|f| close(*f, arrivals[0], slack));
        match (together, gap) {
            (true, false) => {}
            (false, true) => self.f22.push(format!("{label}: arrive at {arrivals:?}")),
            (false, false) => self.unexpected.push(format!(
                "{label}: misaligned {arrivals:?}, F22 does not apply"
            )),
            (true, true) => self.unexpected.push(format!(
                "{label}: aligned {arrivals:?} but F22 names it: delete F22"
            )),
        }
        self.checked += 1;
    }
}

#[test]
fn paths_into_a_mixer_arrive_together_whatever_tool_is_on_one() {
    let mut report = Report::default();
    for kind in latency_tools() {
        // The tool alone: where its own response peaks.
        let alone = tool_session(
            kind,
            &[("s", Mic), ("t", kind), ("o", Out)],
            &[("s", "t"), ("t", "o")],
        );
        let Some((own, delta)) = frame_of(&alone, "s", "o").unwrap() else {
            report.unmeasurable.push(kind);
            continue;
        };
        let slack = if delta { 0 } else { SMEAR_TOLERANCE };

        // Dry beside wet in one Mixer.
        let beside = tool_session(
            kind,
            &[
                ("s", Mic),
                ("p", Mic),
                ("t", kind),
                ("m", Mixer),
                ("o", Out),
            ],
            &[("s", "t"), ("t", "m"), ("p", "m"), ("m", "o")],
        );
        let arrivals = frames(&beside, &["s", "p"]);
        if kind == Delay {
            // Q3: is a deliberate Delay compensated at a Mixer?
            report.observations.push(format!(
                "Q3 Delay 10 ms beside a dry input: wet arrives at {}, dry at {} (alone {own})",
                arrivals[0], arrivals[1]
            ));
        } else {
            report.aligned(
                format!("{kind:?} beside a dry input (alone {own})"),
                &arrivals,
                slack,
                own > slack,
            );
        }

        // Connected Mixers: the third input joins one Mixer later.
        let connected = tool_session(
            kind,
            &[
                ("s", Mic),
                ("p", Mic),
                ("q", Mic),
                ("t", kind),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
            ],
            &[
                ("s", "t"),
                ("t", "m"),
                ("p", "m"),
                ("m", "n"),
                ("q", "n"),
                ("n", "o"),
            ],
        );
        let arrivals = frames(&connected, &["s", "p", "q"]);
        if kind == Delay {
            report.observations.push(format!(
                "Q3 Delay 10 ms in connected Mixers: s, p, q arrive at {arrivals:?}"
            ));
        } else {
            report.aligned(
                format!("{kind:?} in connected Mixers (alone {own})"),
                &arrivals,
                slack,
                own > slack,
            );
        }

        // After a Mixer, every input gets the tool's delay alike: aligned, and
        // exactly the tool's own delay.
        let after = tool_session(
            kind,
            &[
                ("p", Mic),
                ("q", Mic),
                ("m", Mixer),
                ("t", kind),
                ("o", Out),
            ],
            &[("p", "m"), ("q", "m"), ("m", "t"), ("t", "o")],
        );
        let arrivals = frames(&after, &["p", "q", "p"]);
        report.aligned(format!("{kind:?} after a Mixer"), &arrivals, slack, false);
        assert!(
            close(arrivals[0], own, slack),
            "{kind:?} after a Mixer arrives at {} but alone at {own}",
            arrivals[0]
        );

        // Another latency tool on the other branch: both should wait for the later.
        if kind != Limiter {
            let two = tool_session(
                kind,
                &[
                    ("s", Mic),
                    ("p", Mic),
                    ("t", kind),
                    ("u", Limiter),
                    ("m", Mixer),
                    ("o", Out),
                ],
                &[("s", "t"), ("t", "m"), ("p", "u"), ("u", "m"), ("m", "o")],
            );
            let arrivals = frames(&two, &["s", "p"]);
            let limiter_alone = frame_of(
                &tool_session(
                    Limiter,
                    &[("s", Mic), ("t", Limiter), ("o", Out)],
                    &[("s", "t"), ("t", "o")],
                ),
                "s",
                "o",
            )
            .unwrap()
            .expect("the Limiter is silent")
            .0;
            if kind == Delay {
                report.observations.push(format!(
                    "Q3 Delay 10 ms beside a Limiter: arrive at {arrivals:?} (Limiter alone {limiter_alone})"
                ));
            } else {
                report.aligned(
                    format!("{kind:?} beside a Limiter ({own} and {limiter_alone} alone)"),
                    &arrivals,
                    SMEAR_TOLERANCE,
                    !close(own, limiter_alone, SMEAR_TOLERANCE),
                );
            }
        }

        // Off and bypassed tool beside a dry input (Q4: does it keep its delay?).
        // Whatever it does, the inputs of the Mixer must still arrive together
        // *or* F22 applies if the tool kept its delay on one side.
        for (state, enabled, bypass) in [("off", false, false), ("bypassed", true, true)] {
            let mut inactive = beside.clone();
            set_flags(&mut inactive, "t", enabled, bypass);
            let arrivals = frames(&inactive, &["s", "p"]);
            report.observations.push(format!(
                "Q4 {kind:?} {state} beside a dry input: arrive at {arrivals:?} (alone, on: {own})"
            ));
            report.checked += 1;
            if arrivals[0] != arrivals[1] {
                report.unexpected.push(format!(
                    "{kind:?} {state} beside a dry input: arrive at {arrivals:?}"
                ));
            }
        }
    }
    println!(
        "layer g: {} alignment checks; tools with no measurable impulse response: {:?}",
        report.checked, report.unmeasurable
    );
    for line in &report.observations {
        println!("layer g observation: {line}");
    }
    for line in &report.f22 {
        println!("layer g F22: {line}");
    }
    assert!(report.unexpected.is_empty(), "{:#?}", report.unexpected);
    assert_eq!(report.f22.len(), EXPECTED_F22);
    assert_eq!(report.checked, EXPECTED_CHECKS);
    assert_eq!(report.unmeasurable, EXPECTED_UNMEASURABLE);
}

pub const EXPECTED_CHECKS: usize = 56;
pub const EXPECTED_F22: usize = 22;
pub const EXPECTED_UNMEASURABLE: [NodeKind; 0] = [];

/// F2 and F3 are refused today (the same input dry and processed in one
/// Mixer). When WP4 lets them play, both copies of the sound must arrive
/// together (GRAPH-10), so the impulse comes out as one peak with nothing
/// ahead of it.
#[test]
fn same_input_dry_and_processed_must_arrive_together_once_it_plays() {
    let mut refused = 0;
    let mut played = 0;
    for kind in latency_tools() {
        if kind == Delay {
            continue; // Q3
        }
        let session = tool_session(
            kind,
            &[("s", Mic), ("t", kind), ("m", Mixer), ("o", Out)],
            &[("s", "m"), ("s", "t"), ("t", "m"), ("m", "o")],
        );
        match impulse(&session, "s", 0) {
            Err(_) => refused += 1,
            Ok(recording) => {
                played += 1;
                let channels = &recording["o"];
                let Some(frame) = peak_frame(channels) else {
                    continue;
                };
                let early = channels
                    .iter()
                    .flat_map(|samples| samples.iter().take(frame.saturating_sub(SMEAR_TOLERANCE)))
                    .any(|sample| sample.abs() > 1.0e-3);
                assert!(
                    !early,
                    "{kind:?}: a copy of the sound arrives before the peak at {frame}"
                );
            }
        }
    }
    println!(
        "layer g: same input dry and processed in a Mixer: {refused} refused today (F2), {played} played"
    );
    assert_eq!(refused + played, latency_tools().len() - 1);
}
