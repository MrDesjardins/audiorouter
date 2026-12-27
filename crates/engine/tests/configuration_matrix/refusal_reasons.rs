//! Layer (k): the typed refusal reasons agree with the compiler (WP5).
//!
//! `refusal_reason::diagnose` is a predicate over the saved session. Here it is
//! held to the compiler both ways, over every generated graph:
//!
//! * the compiler plays the session  =>  no specific refusal reason (a reason
//!   that blames a session that plays would be a false alarm in Setup check);
//! * the compiler refuses the session  =>  a specific reason. The generic
//!   `unsupportedRoute` text may never be all there is, for any generated graph
//!   or gap entry (the list of exceptions that used to sit here is empty and
//!   gone);
//! * the compiler leaves a path out  =>  a `skippedPath` note names it, and no
//!   note exists when no path is left out.
use std::collections::{BTreeMap, BTreeSet};

use audiorouter_domain::{NodeKind, Session};
use audiorouter_engine::refusal_reason::{
    diagnose, explain, RefusalCode, RefusalFacts, RefusalReason, RefusalSeverity, RefusalTarget,
};
use audiorouter_engine::{compile_native_paths_with_plugins_and_audio, RuntimeGeneration};

use crate::graph::{connect, find_mut, new_session, node};
use crate::harness::{bindings, drive_all, fresh};

/// What the compiler and the diagnosis say about one session.
pub struct Verdict {
    pub refused: bool,
    pub reasons: Vec<RefusalReason>,
    pub compile_error: Option<audiorouter_engine::GraphCompileError>,
    /// The cards the compiler left out (`skipped_nodes`), when it played.
    pub skipped: Vec<audiorouter_domain::EntityId>,
    /// `skipped_path_notes` for them, as Play gives them.
    pub play_notes: Vec<RefusalReason>,
}

/// Compiles `session` as the product does and diagnoses it with the facts the
/// compiler was given (the harness's stand-in plugins and decoded files).
pub fn verdict(session: &Session) -> Verdict {
    let session = fresh(session);
    let drive = drive_all(&session);
    let (workers, media) = bindings(&session, &drive);
    let inactive = std::collections::HashSet::new();
    let facts = RefusalFacts {
        plugins: Some(&workers),
        inactive_plugins: Some(&inactive),
        audio_media: Some(&media),
    };
    let reasons = diagnose(&session, RefusalTarget::NativePaths, &facts);
    let result = compile_native_paths_with_plugins_and_audio(
        &session,
        RuntimeGeneration::new(1),
        &workers,
        &media,
    );
    match result {
        Ok(set) => Verdict {
            refused: false,
            reasons,
            compile_error: None,
            skipped: set.skipped_nodes().to_vec(),
            play_notes: audiorouter_engine::refusal_reason::skipped_path_notes(
                &session,
                set.skipped_nodes(),
            ),
        },
        Err(error) => Verdict {
            refused: true,
            reasons,
            compile_error: Some(error),
            skipped: Vec::new(),
            play_notes: Vec::new(),
        },
    }
}

fn refusing(reasons: &[RefusalReason]) -> Vec<&RefusalReason> {
    reasons
        .iter()
        .filter(|reason| reason.severity() == RefusalSeverity::Refusal)
        .collect()
}

#[derive(Default)]
pub struct Tally {
    pub played: usize,
    pub explained: usize,
    /// Sessions that play with a path left out and noted.
    pub noted: usize,
    /// Codes seen, with how many sessions gave each.
    pub codes: BTreeMap<&'static str, usize>,
    pub failures: Vec<String>,
}

impl Tally {
    pub fn add(&mut self, session: &Session) {
        let seen = verdict(session);
        let reasons = refusing(&seen.reasons);
        for reason in &reasons {
            *self.codes.entry(reason.code.as_str()).or_default() += 1;
        }
        let notes: Vec<&RefusalReason> = seen
            .reasons
            .iter()
            .filter(|reason| reason.severity() == RefusalSeverity::Note)
            .collect();
        if !seen.refused {
            self.played += 1;
            if !reasons.is_empty() {
                self.failures.push(format!(
                    "a session that plays is blamed: {:?}\n{}",
                    reasons.iter().map(|r| r.code.as_str()).collect::<Vec<_>>(),
                    crate::graph::describe(session)
                ));
            }
            // A note exists exactly when the compiler left a path out, and
            // names cards of that path; Play gives the same notes.
            let noted_ids: BTreeSet<&str> = notes
                .iter()
                .flat_map(|note| note.node_ids.iter().map(|id| id.as_str()))
                .collect();
            let skipped: BTreeSet<&str> = seen.skipped.iter().map(|id| id.as_str()).collect();
            let play_ids: BTreeSet<&str> = seen
                .play_notes
                .iter()
                .flat_map(|note| note.node_ids.iter().map(|id| id.as_str()))
                .collect();
            // A path whose input is off says nothing: it is left out, silently.
            let live_left_out = session.nodes.iter().any(|node| {
                skipped.contains(node.id.as_str())
                    && audiorouter_engine::is_audio_source(node.kind)
                    && node.enabled
                    && !node.bypass
            });
            if live_left_out == notes.is_empty()
                || !noted_ids.is_subset(&skipped)
                || noted_ids != play_ids
            {
                self.failures.push(format!(
                    "notes {noted_ids:?} do not match the left-out cards {skipped:?} (Play: {play_ids:?})\n{}",
                    crate::graph::describe(session)
                ));
            }
            if !notes.is_empty() {
                self.noted += 1;
            }
            return;
        }
        if !notes.is_empty() {
            self.failures.push(format!(
                "a refused session carries a note\n{}",
                crate::graph::describe(session)
            ));
        }
        if reasons.is_empty() {
            self.failures.push(format!(
                "refused with no specific reason ({:?})\n{}",
                seen.compile_error,
                crate::graph::describe(session)
            ));
            return;
        }
        self.explained += 1;
    }
}

fn run(corpus: impl FnOnce(&mut dyn FnMut(Session))) -> Tally {
    let mut tally = Tally::default();
    corpus(&mut |session| tally.add(&session));
    tally
}

fn check(tally: &Tally) {
    assert!(
        tally.failures.is_empty(),
        "{} disagreements, first: {}",
        tally.failures.len(),
        tally.failures[0]
    );
}

#[test]
fn reasons_agree_with_the_compiler_on_random_graphs() {
    let tally = run(|each| crate::layer_b::for_each_graph(each));
    println!(
        "layer k, random: played {} (noted {}), explained {}, codes {:?}",
        tally.played, tally.noted, tally.explained, tally.codes
    );
    check(&tally);
}

#[test]
fn reasons_agree_with_the_compiler_on_the_covering_arrays() {
    let tally = run(|each| {
        for shard in 0..4 {
            crate::layer_i::for_each_graph(shard, &mut *each);
        }
    });
    println!(
        "layer k, arrays: played {} (noted {}), explained {}, codes {:?}",
        tally.played, tally.noted, tally.explained, tally.codes
    );
    check(&tally);
}

#[test]
fn reasons_agree_with_the_compiler_on_the_limits() {
    let tally = run(|each| {
        for (_, session) in crate::layer_e::sessions() {
            each(session);
        }
        for session in [
            crate::layer_e::mixer_inputs(9),
            crate::layer_e::outputs(9),
            crate::layer_e::separate_routes(9),
            crate::layer_e::chain_before_mixer(17),
        ] {
            each(session);
        }
    });
    println!("layer k, limits: {:?}", tally.codes);
    check(&tally);
    for code in [
        "tooManyInputs",
        "tooManyOutputs",
        "tooManyMixerInputs",
        "tooManyTools",
    ] {
        assert!(tally.codes.contains_key(code), "no session gave {code}");
    }
}

#[test]
fn no_gap_entry_is_refused_with_only_the_generic_text() {
    for entry in crate::gaps::ENTRIES {
        let session = (entry.example)();
        let seen = verdict(&session);
        if seen.refused {
            assert!(
                !refusing(&seen.reasons).is_empty(),
                "{} is refused with only the generic text: give it a reason",
                entry.id
            );
        }
    }
}

// --- one session per reason: the code, the cards, the numbers, the text ------

fn one(session: &Session) -> Vec<RefusalReason> {
    let seen = verdict(session);
    assert!(
        seen.refused,
        "the example plays:\n{}",
        crate::graph::describe(session)
    );
    refusing(&seen.reasons).into_iter().cloned().collect()
}

fn only(session: &Session, code: RefusalCode) -> RefusalReason {
    let reasons = one(session);
    let matching: Vec<_> = reasons.iter().filter(|r| r.code == code).cloned().collect();
    assert_eq!(
        matching.len(),
        1,
        "{code:?} among {:?}",
        reasons.iter().map(|r| r.code).collect::<Vec<_>>()
    );
    matching[0].clone()
}

#[test]
fn nothing_connected_names_no_card() {
    let session = new_session(vec![
        node("s", NodeKind::PhysicalInput, 2),
        node("o", NodeKind::PhysicalOutput, 2),
    ]);
    let reason = only(&session, RefusalCode::NothingConnected);
    assert!(reason.node_ids.is_empty());
}

#[test]
fn an_input_with_no_output_says_so_and_names_the_card() {
    let mut session = new_session(vec![
        node("s", NodeKind::PhysicalInput, 2),
        node("m", NodeKind::Mixer, 2),
    ]);
    find_mut(&mut session, "s").name = "Blue mic".into();
    connect(&mut session, "s", "m");
    let reason = only(&session, RefusalCode::NoOutput);
    assert_eq!(reason.node_ids.len(), 1);
    assert!(
        reason.message.contains("nowhere to play"),
        "{}",
        reason.message
    );
}

#[test]
fn an_unfinished_path_beside_a_complete_one_is_a_note_not_a_refusal() {
    let mut session = new_session(vec![
        node("a", NodeKind::PhysicalInput, 2),
        node("o", NodeKind::PhysicalOutput, 2),
        node("b", NodeKind::PhysicalInput, 2),
        node("m", NodeKind::Mixer, 2),
    ]);
    find_mut(&mut session, "m").name = "Side mix".into();
    connect(&mut session, "a", "o");
    connect(&mut session, "b", "m");
    let seen = verdict(&session);
    assert!(!seen.refused, "the rest of the session plays");
    assert!(refusing(&seen.reasons).is_empty(), "{:?}", seen.reasons);
    let [note] = seen.reasons.as_slice() else {
        panic!("one note, got {:?}", seen.reasons);
    };
    assert_eq!(note.code, RefusalCode::SkippedPath);
    assert_eq!(note.severity(), RefusalSeverity::Note);
    assert_eq!(note.node_ids[0].as_str(), "m");
    assert!(note.message.contains("Side mix"), "{}", note.message);
    assert!(note.message.contains("left out"), "{}", note.message);
    assert!(note.fix.contains("output"), "{}", note.fix);
    // Play gives the same note from what the compiler left out.
    assert_eq!(seen.play_notes.len(), 1);
    assert_eq!(seen.play_notes[0].node_ids, note.node_ids);
    assert_eq!(seen.play_notes[0].message, note.message);
    let skipped: Vec<_> = seen.skipped.iter().map(|id| id.as_str()).collect();
    assert_eq!(skipped, ["b", "m"]);
}

#[test]
fn a_session_with_nothing_left_out_has_no_note() {
    let mut session = new_session(vec![
        node("a", NodeKind::PhysicalInput, 2),
        node("o", NodeKind::PhysicalOutput, 2),
    ]);
    connect(&mut session, "a", "o");
    let seen = verdict(&session);
    assert!(!seen.refused && seen.reasons.is_empty() && seen.skipped.is_empty());
    assert!(audiorouter_engine::refusal_reason::skipped_path_notes(&session, &[]).is_empty());
}

#[test]
fn when_every_path_is_unfinished_the_end_card_is_named_even_with_an_output_card_beside() {
    // Mic to Gain, and an Output card that nothing is connected to. The Output
    // is a receiver, but no path reaches it.
    let mut session = new_session(vec![
        node("s", NodeKind::PhysicalInput, 2),
        node("g", NodeKind::Gain, 2),
        node("o", NodeKind::PhysicalOutput, 2),
    ]);
    find_mut(&mut session, "g").name = "Gain".into();
    connect(&mut session, "s", "g");
    let reason = only(&session, RefusalCode::UnfinishedPath);
    assert_eq!(reason.node_ids.len(), 1);
    assert_eq!(reason.node_ids[0].as_str(), "g");
    assert!(reason.message.contains("\"Gain\""), "{}", reason.message);
    assert!(reason.fix.contains("output"), "{}", reason.fix);
    // Two such paths: plural verbs.
    let mut two = new_session(vec![
        node("s", NodeKind::PhysicalInput, 2),
        node("g", NodeKind::Gain, 2),
        node("t", NodeKind::PhysicalInput, 2),
        node("h", NodeKind::Gain, 2),
        node("o", NodeKind::PhysicalOutput, 2),
    ]);
    connect(&mut two, "s", "g");
    connect(&mut two, "t", "h");
    let reason = only(&two, RefusalCode::UnfinishedPath);
    assert_eq!(reason.node_ids.len(), 2);
    assert!(
        reason.message.contains(" lead nowhere"),
        "{}",
        reason.message
    );
    assert!(reason.fix.contains("them"), "{}", reason.fix);
}

#[test]
fn several_cards_that_lead_nowhere_get_plural_verbs() {
    let mut session = new_session(vec![
        node("s", NodeKind::PhysicalInput, 2),
        node("g", NodeKind::Gain, 2),
        node("h", NodeKind::Gain, 2),
    ]);
    connect(&mut session, "s", "g");
    connect(&mut session, "s", "h");
    let reason = only(&session, RefusalCode::NoOutput);
    assert_eq!(reason.node_ids.len(), 2);
    assert!(
        reason.message.contains(" have nowhere to play"),
        "{}",
        reason.message
    );
}

#[test]
fn each_limit_names_the_card_the_limit_and_the_count() {
    let probe = |session: Session, code: RefusalCode, limit: u64, actual: u64| {
        let reason = only(&session, code);
        assert_eq!(
            (reason.limit, reason.actual),
            (Some(limit), Some(actual)),
            "{code:?}"
        );
    };
    probe(
        crate::layer_e::mixer_inputs(9),
        RefusalCode::TooManyMixerInputs,
        8,
        9,
    );
    probe(
        crate::layer_e::outputs(9),
        RefusalCode::TooManyOutputs,
        8,
        9,
    );
    probe(
        crate::layer_e::separate_routes(9),
        RefusalCode::TooManyInputs,
        8,
        9,
    );
    probe(
        crate::layer_e::chain_before_mixer(17),
        RefusalCode::TooManyTools,
        16,
        17,
    );
    probe(
        crate::layer_e::chain_before_mixer(18),
        RefusalCode::TooManyTools,
        16,
        18,
    );
}

#[test]
fn a_session_with_a_wide_card_names_it() {
    let mut session = crate::layer_e::separate_routes(1);
    for port in &mut find_mut(&mut session, "s0").ports {
        port.channels = 8;
    }
    let reason = only(&session, RefusalCode::TooManyChannels);
    assert_eq!((reason.limit, reason.actual), (Some(2), Some(8)));
}

#[test]
fn a_compile_refusal_with_no_specific_reason_gets_the_generic_text() {
    let error = audiorouter_engine::GraphCompileError::UnsupportedPath(
        "path 2 (starting at \"Mic\")".into(),
    );
    let reasons = explain(
        &new_session(Vec::new()),
        RefusalTarget::NativePaths,
        &RefusalFacts::default(),
        &error,
    );
    assert_eq!(reasons.len(), 1);
    assert_eq!(reasons[0].code, RefusalCode::UnsupportedRoute);
    assert!(reasons[0]
        .message
        .starts_with("Path 2 (starting at \"Mic\")"));
}

// --- reasons that need facts the harness does not give ------------------------

/// A plugin that reports a latency and passes the audio through.
#[derive(Debug)]
struct Latency(u32);

impl audiorouter_engine::RealtimePluginProcessor for Latency {
    fn process(&self, _block: &mut audiorouter_engine::AudioBlock) {}
    fn latency_samples(&self) -> u32 {
        self.0
    }
}

/// `mic` reaches the first Mixer dry and through a plugin, then a second Mixer
/// joins another input: two Mixers send the path to the connected compiler.
fn plugin_beside_dry() -> Session {
    crate::gaps::build(
        &[
            ("s", NodeKind::PhysicalInput),
            ("p", NodeKind::Plugin),
            ("m1", NodeKind::Mixer),
            ("t", NodeKind::PhysicalInput),
            ("m2", NodeKind::Mixer),
            ("o", NodeKind::PhysicalOutput),
        ],
        &[
            ("s", "p"),
            ("p", "m1"),
            ("s", "m1"),
            ("m1", "m2"),
            ("t", "m2"),
            ("m2", "o"),
        ],
        &[],
    )
}

fn verdict_with_latency(session: &Session, frames: u32) -> Verdict {
    verdict_with_latency_in(session, frames, true)
}

/// `product` compiles as the product does; without it, with no F42 rule.
fn verdict_with_latency_in(session: &Session, frames: u32, product: bool) -> Verdict {
    let session = fresh(session);
    let workers: crate::harness::Workers = [(
        audiorouter_domain::EntityId::new("p"),
        std::sync::Arc::new(Latency(frames))
            as std::sync::Arc<dyn audiorouter_engine::RealtimePluginProcessor>,
    )]
    .into_iter()
    .collect();
    let media = crate::harness::Media::new();
    let inactive = std::collections::HashSet::new();
    let facts = RefusalFacts {
        plugins: Some(&workers),
        inactive_plugins: Some(&inactive),
        audio_media: Some(&media),
    };
    let reasons = diagnose(&session, RefusalTarget::NativePaths, &facts);
    let refused = if product {
        compile_native_paths_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(1),
            &workers,
            &media,
        )
        .is_err()
    } else {
        audiorouter_engine::compile_native_paths_always_connected_for_differential_tests(
            &session,
            RuntimeGeneration::new(1),
            &workers,
            &media,
        )
        .is_err()
    };
    Verdict {
        refused,
        reasons,
        compile_error: None,
        skipped: Vec::new(),
        play_notes: Vec::new(),
    }
}

#[test]
fn a_plugin_beside_its_dry_copy_names_the_plugin_and_the_mixer() {
    let mut session = plugin_beside_dry();
    find_mut(&mut session, "p").name = "Reverb".into();
    find_mut(&mut session, "m1").name = "Blend".into();
    let reason = only(&session, RefusalCode::DryBesidePlugin);
    let ids: Vec<_> = reason.node_ids.iter().map(|id| id.as_str()).collect();
    assert_eq!(ids, ["m1", "p"]);
    assert!(reason.message.contains("\"Blend\""), "{}", reason.message);
    assert!(reason.message.contains("\"Reverb\""), "{}", reason.message);
    assert!(reason.fix.contains("only one"), "{}", reason.fix);
    // Whatever the plugin's delay: the rule is about the structure.
    assert!(verdict_with_latency(&session, 0).refused);
    assert!(verdict_with_latency(&session, 14_400).refused);
}

#[test]
fn a_plugin_that_needs_more_than_250_ms_names_the_mixer_and_the_milliseconds() {
    // The dry copy beside a plugin is refused on its own (F42), so this needs
    // the compile that has no such rule, and ignores that one reason.
    let session = plugin_beside_dry();
    let only_alignment = |frames: u32| {
        let seen = verdict_with_latency_in(&session, frames, false);
        let reasons: Vec<RefusalReason> = seen
            .reasons
            .into_iter()
            .filter(|reason| reason.code != RefusalCode::DryBesidePlugin)
            .collect();
        (seen.refused, reasons)
    };
    let (refused, reasons) = only_alignment(480);
    assert!(!refused && refusing(&reasons).is_empty());
    // 14,400 frames at 48 kHz are 300 ms.
    let (refused, reasons) = only_alignment(14_400);
    assert!(refused);
    let reasons = refusing(&reasons);
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert_eq!(reasons[0].code, RefusalCode::LatencyTooLong);
    assert_eq!(reasons[0].node_ids[0].as_str(), "m1");
    assert_eq!(
        (reasons[0].limit, reasons[0].actual),
        (Some(250), Some(300))
    );
    assert!(
        reasons[0].message.contains("300 ms"),
        "{}",
        reasons[0].message
    );
}

#[test]
fn a_plugin_card_with_nothing_loaded_is_named_not_the_whole_route() {
    let session = crate::gaps::build(
        &[
            ("s", NodeKind::PhysicalInput),
            ("p", NodeKind::Plugin),
            ("o", NodeKind::PhysicalOutput),
        ],
        &[("s", "p"), ("p", "o")],
        &[],
    );
    let session = fresh(&session);
    let workers = crate::harness::Workers::new();
    let media = crate::harness::Media::new();
    let facts = RefusalFacts {
        plugins: Some(&workers),
        inactive_plugins: None,
        audio_media: Some(&media),
    };
    // A chosen plugin that is not loaded.
    let mut chosen = session.clone();
    find_mut(&mut chosen, "p").parameters.insert(
        "fingerprint".into(),
        serde_json::json!("a".repeat(audiorouter_domain::MAX_PLUGIN_FINGERPRINT_BYTES)),
    );
    let reasons = diagnose(&chosen, RefusalTarget::NativePaths, &facts);
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert_eq!(reasons[0].code, RefusalCode::PluginNotReady);
    // No plugin chosen at all, judged without loading anything (Setup check).
    let mut bare = session.clone();
    find_mut(&mut bare, "p").parameters.remove("fingerprint");
    let reasons = diagnose(&bare, RefusalTarget::NativePaths, &RefusalFacts::default());
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert_eq!(reasons[0].code, RefusalCode::PluginNotChosen);
    assert!(compile_native_paths_with_plugins_and_audio(
        &bare,
        RuntimeGeneration::new(1),
        &workers,
        &media,
    )
    .is_err());
    // Nothing is said about a plugin that is off.
    let mut off = bare;
    find_mut(&mut off, "p").enabled = false;
    assert!(diagnose(&off, RefusalTarget::NativePaths, &RefusalFacts::default()).is_empty());
}

#[test]
fn every_code_has_a_distinct_wire_name_and_one_severity() {
    let names: BTreeSet<_> = RefusalCode::ALL.iter().map(|code| code.as_str()).collect();
    assert_eq!(names.len(), RefusalCode::ALL.len());
    let notes: Vec<_> = RefusalCode::ALL
        .iter()
        .filter(|code| code.severity() == RefusalSeverity::Note)
        .collect();
    assert_eq!(notes, [&RefusalCode::SkippedPath]);
}
