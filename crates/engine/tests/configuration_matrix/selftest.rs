//! The judge judges itself: each test feeds it outputs that were falsified on
//! purpose (silence, a leak, a missing output, a wrong level, NaN) and requires
//! a fault. A judge that passes everything is worse than none, so these run
//! first in the plan's checks and compile only a handful of tiny sessions.
use audiorouter_domain::{
    NodeKind::{Mixer, PhysicalInput as Mic, PhysicalOutput as Out, SpeechDenoise, TestSignal},
    Session,
};

use crate::gaps::{build, Standing, ENTRIES};
use crate::harness::Run;
use crate::judge::{excuse_processing, gather_runs, Failure, Play};
use crate::oracle::{Rules, DECISIONS, QUIRKS};
use crate::refusal::analyse;
use crate::verdict::{check, Fault, Runs};

fn runs_of(session: &Session) -> Runs {
    gather_runs(session).expect("the session plays")
}

/// Applies `change` to every quantum's block of output `id` in `run`.
fn falsify(run: &mut Run, id: &str, change: impl Fn(&mut Vec<Vec<f32>>)) {
    for quantum in &mut run.quanta {
        if let Some(block) = quantum.get_mut(id) {
            change(block);
        }
    }
}

fn faults(session: &Session, runs: &Runs) -> Vec<Fault> {
    check(session, Rules::SPEC, runs)
        .mismatches
        .into_iter()
        .map(|mismatch| mismatch.fault)
        .collect()
}

/// A route of known rows: two inputs into a Mixer, then an output.
fn two_inputs() -> Session {
    build(
        &[("a", Mic), ("b", Mic), ("m", Mixer), ("o", Out)],
        &[("a", "m"), ("b", "m"), ("m", "o")],
        &[],
    )
}

#[test]
fn the_genuine_engine_output_passes_and_is_counted() {
    let session = two_inputs();
    let findings = check(&session, Rules::SPEC, &runs_of(&session));
    assert!(findings.mismatches.is_empty(), "{:?}", findings.mismatches);
    // One stereo output, two exactly known channels.
    assert_eq!(findings.counts.exact, 2);
    assert_eq!(findings.counts.judged(), 2);
}

#[test]
fn silence_a_wrong_level_nan_and_a_missing_output_are_faults() {
    let session = two_inputs();
    let genuine = runs_of(&session);

    let mut silent = genuine.clone();
    falsify(&mut silent.all, "o", |block| {
        block.iter_mut().for_each(|channel| channel.fill(0.0));
    });
    assert!(faults(&session, &silent).contains(&Fault::Level));

    let mut scaled = genuine.clone();
    falsify(&mut scaled.all, "o", |block| {
        block
            .iter_mut()
            .flatten()
            .for_each(|sample| *sample *= 1.01);
    });
    assert!(faults(&session, &scaled).contains(&Fault::Level));

    let mut swapped = genuine.clone();
    falsify(&mut swapped.all, "o", |block| block.reverse());
    assert!(faults(&session, &swapped).contains(&Fault::Level));

    let mut broken = genuine.clone();
    falsify(&mut broken.all, "o", |block| block[0][3] = f32::NAN);
    assert!(faults(&session, &broken).contains(&Fault::NotFinite));

    let mut narrow = genuine.clone();
    falsify(&mut narrow.all, "o", |block| block.truncate(1));
    assert!(faults(&session, &narrow).contains(&Fault::Channels));

    let mut missing = genuine;
    for quantum in &mut missing.all.quanta {
        quantum.remove("o");
    }
    assert!(faults(&session, &missing).contains(&Fault::MissingOutput));
}

#[test]
fn an_unpredictable_row_must_still_have_energy_and_no_leak() {
    // `b` is bypassed: its column is zero. The SpeechDenoise makes the rest unknown.
    let session = build(
        &[
            ("a", Mic),
            ("b", Mic),
            ("m", Mixer),
            ("c", SpeechDenoise),
            ("o", Out),
        ],
        &[("a", "m"), ("b", "m"), ("m", "c"), ("c", "o")],
        &[("b", true, true)],
    );
    let genuine = runs_of(&session);
    let findings = check(&session, Rules::SPEC, &genuine);
    assert!(findings.mismatches.is_empty(), "{:?}", findings.mismatches);
    assert_eq!(findings.counts.exact, 0, "every row is unknown");
    assert_eq!(findings.counts.unpredictable, 2);
    // Each stereo channel is held once for the one live source.
    assert_eq!(findings.counts.per_source, 4, "{:?}", findings.counts);
    assert_eq!(genuine.per_source.len(), 2);

    // The live source disappears: the tool outputs silence.
    let mut silent = genuine.clone();
    let live = silent
        .per_source
        .iter_mut()
        .find(|per| per.source == "a")
        .unwrap();
    falsify(&mut live.burst, "o", |block| {
        block.iter_mut().for_each(|channel| channel.fill(0.0));
    });
    assert!(faults(&session, &silent).contains(&Fault::Silent));

    // The bypassed source leaks into the output.
    let mut leaking = genuine;
    let dead = leaking
        .per_source
        .iter_mut()
        .find(|per| per.source == "b")
        .unwrap();
    falsify(&mut dead.constant, "o", |block| {
        block.iter_mut().for_each(|channel| channel.fill(0.004));
    });
    assert!(faults(&session, &leaking).contains(&Fault::Leak));
}

/// A mic, an off mic and a bypassed mic, through an unpredictable tool.
fn with_inactive_sources() -> Session {
    build(
        &[
            ("a", Mic),
            ("b", Mic),
            ("c", Mic),
            ("m", Mixer),
            ("d", SpeechDenoise),
            ("o", Out),
        ],
        &[("a", "m"), ("b", "m"), ("c", "m"), ("m", "d"), ("d", "o")],
        &[("b", false, false), ("c", true, true)],
    )
}

#[test]
fn an_off_source_is_driven_alone_and_its_leak_is_seen() {
    let session = with_inactive_sources();
    let genuine = runs_of(&session);
    assert!(check(&session, Rules::SPEC, &genuine).mismatches.is_empty());
    for source in ["b", "c"] {
        assert!(
            genuine.per_source.iter().any(|per| per.source == source),
            "{source} is driven alone"
        );
        let mut leaking = genuine.clone();
        let per = leaking
            .per_source
            .iter_mut()
            .find(|per| per.source == source)
            .unwrap();
        falsify(&mut per.constant, "o", |block| {
            block.iter_mut().for_each(|channel| channel.fill(0.004));
        });
        assert!(
            faults(&session, &leaking).contains(&Fault::Leak),
            "{source} leaking is a fault"
        );
    }
}

#[test]
fn a_nan_in_a_burst_or_constant_run_is_a_fault() {
    let session = with_inactive_sources();
    let genuine = runs_of(&session);
    let mut burst = genuine.clone();
    let per = &mut burst.per_source[0];
    falsify(&mut per.burst, "o", |block| block[0][5] = f32::NAN);
    assert!(faults(&session, &burst).contains(&Fault::NotFinite));
    let mut constant = genuine;
    let per = &mut constant.per_source[0];
    falsify(&mut per.constant, "o", |block| block[1][7] = f32::INFINITY);
    assert!(faults(&session, &constant).contains(&Fault::NotFinite));
}

#[test]
fn a_tone_through_an_unpredictable_tool_must_be_heard_and_must_not_leak() {
    let session = build(
        &[
            ("t", TestSignal),
            ("a", Mic),
            ("b", Mic),
            ("m", Mixer),
            ("d", SpeechDenoise),
            ("o", Out),
        ],
        &[("t", "m"), ("a", "m"), ("b", "m"), ("m", "d"), ("d", "o")],
        &[("b", true, true)],
    );
    let genuine = runs_of(&session);
    let findings = check(&session, Rules::SPEC, &genuine);
    assert!(findings.mismatches.is_empty(), "{:?}", findings.mismatches);
    assert!(genuine.baseline.is_some(), "the tone alone is played");
    assert!(findings.counts.unjudged > 0);

    let mut silent = genuine.clone();
    falsify(&mut silent.all, "o", |block| {
        block.iter_mut().for_each(|channel| channel.fill(0.0));
    });
    assert!(faults(&session, &silent).contains(&Fault::Silent));

    let mut leaking = genuine;
    let per = leaking
        .per_source
        .iter_mut()
        .find(|per| per.source == "b")
        .unwrap();
    falsify(&mut per.constant, "o", |block| {
        block
            .iter_mut()
            .flatten()
            .for_each(|sample| *sample += 0.004);
    });
    assert!(faults(&session, &leaking).contains(&Fault::Leak));
}

#[test]
fn a_duplicated_or_late_block_is_seen_by_the_stream_not_the_last_quantum() {
    // The last quantum of a steady tone looks right even if one block before
    // it was repeated; only a per-quantum identifying signal sees it. This
    // pins that the run keeps every quantum, so the timing layer can.
    let session = two_inputs();
    let runs = runs_of(&session);
    let stream = runs.all.stream("o").expect("the output has a stream");
    assert_eq!(stream.len(), 2);
    assert_eq!(
        stream[0].len(),
        runs.all.quanta.len() * crate::harness::FRAMES
    );
}

/// The decision and quirk tables are asserted, not just printed, so a plan that
/// quotes them cannot drift from the code.
#[test]
fn the_decision_quirk_and_gap_tables_are_the_documented_size() {
    let decisions: Vec<_> = DECISIONS.iter().map(|(id, _)| *id).collect();
    assert_eq!(decisions, ["Q1", "Q2", "Q3", "Q4", "Q5"]);
    let quirks: Vec<_> = QUIRKS.iter().map(|(id, _)| *id).collect();
    assert_eq!(quirks, ["W1", "W2", "W6", "W4"]);
    let ids: Vec<_> = ENTRIES.iter().map(|entry| entry.id).collect();
    assert_eq!(
        ids,
        [
            "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F18", "F19", "F21",
            "F23", "F27", "F28", "F34", "F36", "F37", "F32", "I1", "I2"
        ]
    );
    let intended = ENTRIES
        .iter()
        .filter(|entry| entry.standing == Standing::Intended)
        .count();
    assert_eq!(intended, 3, "F11, I1 and I2 are the intended refusals");
}

#[test]
fn every_entry_is_reached_through_its_own_reason() {
    for entry in ENTRIES {
        assert_eq!(
            crate::gaps::entry_for(entry.reason).id,
            entry.id,
            "{}: entry_for must map the entry's reason back to it",
            entry.id
        );
    }
}

/// F32 excuses a failure while processing on the path that has the reason, and
/// nowhere else: an unrelated path that fails must be reported, and so must a
/// failure that is not a `ShapeMismatch`.
#[test]
fn the_f32_excuse_covers_its_own_path_only() {
    let mut session = (ENTRIES.iter().find(|e| e.id == "F32").unwrap().example)();
    // An unrelated path beside it.
    session.nodes.extend([
        crate::graph::node("u", Mic, 2),
        crate::graph::node("v", Out, 2),
    ]);
    crate::graph::connect(&mut session, "u", "v");
    let analysis = analyse(&session);
    assert_eq!(analysis.groups.len(), 2, "two paths");
    let text = "process: Mixer(Block(ShapeMismatch))";
    let fake = |unrelated: fn() -> Play| {
        move |path: &Session| {
            if path.nodes.iter().any(|node| node.id.as_str() == "r") {
                Play::Failed(Failure::Processing(
                    "process: Mixer(Block(ShapeMismatch))".to_owned(),
                ))
            } else {
                unrelated()
            }
        }
    };
    let played = || Play::Played {
        counts: Default::default(),
        quirks: Default::default(),
        runs: runs_of(&build(&[("a", Mic), ("b", Out)], &[("a", "b")], &[])),
    };
    // The other path plays: excused.
    assert!(excuse_processing(&session, &analysis, text, &fake(played)).is_ok());
    // The other path fails too (even with a ShapeMismatch): reported.
    let failing = || {
        Play::Failed(Failure::Processing(
            "process: Mixer(Block(ShapeMismatch))".to_owned(),
        ))
    };
    assert!(excuse_processing(&session, &analysis, text, &fake(failing)).is_err());
    // A different error is never excused.
    assert!(
        excuse_processing(&session, &analysis, "process: Mixer(Other)", &fake(played)).is_err()
    );
    // The path with the reason must itself fail: a failure elsewhere is not it.
    let none = |_: &Session| played();
    assert!(excuse_processing(&session, &analysis, text, &none).is_err());
}
