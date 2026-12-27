//! Layer (k): the typed refusal reasons agree with the compiler (WP5).
//!
//! `refusal_reason::diagnose` is a predicate over the saved session. Here it is
//! held to the compiler both ways, over every generated graph:
//!
//! * the compiler plays the session  =>  no specific refusal reason (a reason
//!   that blames a session that plays would be a false alarm in Setup check);
//! * the compiler refuses the session  =>  a specific reason, or the session
//!   is on [`FALLBACK_ONLY`], the gap entries whose refusal only the generic
//!   `unsupportedRoute` text explains today. An entry that gains a specific
//!   reason, or stops being refused (WP4c), fails the test until it leaves the
//!   list, so the list can only shrink.
use std::collections::{BTreeMap, BTreeSet};

use audiorouter_domain::{NodeKind, Session};
use audiorouter_engine::refusal_reason::{
    diagnose, explain, RefusalCode, RefusalFacts, RefusalReason, RefusalSeverity, RefusalTarget,
};
use audiorouter_engine::{compile_native_paths_with_plugins_and_audio, RuntimeGeneration};

use crate::graph::{connect, find_mut, new_session, node};
use crate::harness::{bindings, drive_all, fresh};
use crate::judge::matching_entries;

/// Gap entries (`gaps.rs`) that the compiler refuses and no specific reason
/// explains yet. WP4c deletes most of them (they become playing routes); each
/// one that stays refused needs a reason of its own. (F6 is here because the
/// model matches it in sessions whose refusal is another listed entry; the
/// real unfinished path has its own reason. F32 and F34 fail while processing,
/// so the compiler accepts them.)
pub const FALLBACK_ONLY: &[&str] = &[
    "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F18", "F19", "F21", "F23", "F27",
    "F28", "F36", "F37",
];

/// What the compiler and the diagnosis say about one session.
pub struct Verdict {
    pub refused: bool,
    pub reasons: Vec<RefusalReason>,
    pub compile_error: Option<audiorouter_engine::GraphCompileError>,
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
        Ok(_) => Verdict {
            refused: false,
            reasons,
            compile_error: None,
        },
        Err(error) => Verdict {
            refused: true,
            reasons,
            compile_error: Some(error),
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
    pub fallback_only: usize,
    /// Codes seen, with how many sessions gave each.
    pub codes: BTreeMap<&'static str, usize>,
    /// Gap entries of sessions only the fallback explains.
    pub fallback_entries: BTreeSet<&'static str>,
    pub failures: Vec<String>,
}

impl Tally {
    pub fn add(&mut self, session: &Session) {
        let seen = verdict(session);
        let reasons = refusing(&seen.reasons);
        for reason in &reasons {
            *self.codes.entry(reason.code.as_str()).or_default() += 1;
        }
        if !seen.refused {
            self.played += 1;
            if !reasons.is_empty() {
                self.failures.push(format!(
                    "a session that plays is blamed: {:?}\n{}",
                    reasons.iter().map(|r| r.code.as_str()).collect::<Vec<_>>(),
                    crate::graph::describe(session)
                ));
            }
            return;
        }
        if !reasons.is_empty() {
            self.explained += 1;
            return;
        }
        self.fallback_only += 1;
        let entries = matching_entries(session);
        if entries.is_empty() {
            self.failures.push(format!(
                "refused with no specific reason and no gap entry ({:?})\n{}",
                seen.compile_error,
                crate::graph::describe(session)
            ));
        }
        for entry in entries {
            self.fallback_entries.insert(entry);
        }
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
    for entry in &tally.fallback_entries {
        assert!(
            FALLBACK_ONLY.contains(entry),
            "{entry} is refused with no specific reason but is not on FALLBACK_ONLY"
        );
    }
}

#[test]
fn reasons_agree_with_the_compiler_on_random_graphs() {
    let tally = run(|each| crate::layer_b::for_each_graph(each));
    println!(
        "layer k, random: played {}, explained {}, fallback only {}, codes {:?}, entries {:?}",
        tally.played, tally.explained, tally.fallback_only, tally.codes, tally.fallback_entries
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
        "layer k, arrays: played {}, explained {}, fallback only {}, codes {:?}, entries {:?}",
        tally.played, tally.explained, tally.fallback_only, tally.codes, tally.fallback_entries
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
fn the_fallback_list_has_no_stale_entries() {
    // Each listed entry's own example must still be refused with only the
    // generic text. F6 is the exception: its example is the explained
    // unfinished path (see the note on the list).
    for entry in crate::gaps::ENTRIES {
        let listed = FALLBACK_ONLY.contains(&entry.id);
        let session = (entry.example)();
        let seen = verdict(&session);
        let explained = !refusing(&seen.reasons).is_empty();
        if entry.id == "F6" {
            assert!(
                explained,
                "F6's example should be an explained unfinished path"
            );
            continue;
        }
        if listed {
            assert!(
                seen.refused && !explained,
                "{} is explained or plays now: remove it from FALLBACK_ONLY",
                entry.id
            );
        } else if seen.refused {
            assert!(
                explained,
                "{} is refused with only the generic text: add it to FALLBACK_ONLY or give it a reason",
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
fn an_unfinished_path_beside_a_complete_one_is_named() {
    let mut session = new_session(vec![
        node("a", NodeKind::PhysicalInput, 2),
        node("o", NodeKind::PhysicalOutput, 2),
        node("b", NodeKind::PhysicalInput, 2),
        node("m", NodeKind::Mixer, 2),
    ]);
    find_mut(&mut session, "m").name = "Side mix".into();
    connect(&mut session, "a", "o");
    connect(&mut session, "b", "m");
    let reason = only(&session, RefusalCode::UnfinishedPath);
    assert_eq!(reason.node_ids[0].as_str(), "m");
    assert!(reason.message.contains("Side mix"), "{}", reason.message);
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
    let refused = compile_native_paths_with_plugins_and_audio(
        &session,
        RuntimeGeneration::new(1),
        &workers,
        &media,
    )
    .is_err();
    Verdict {
        refused,
        reasons,
        compile_error: None,
    }
}

#[test]
fn a_plugin_that_needs_more_than_250_ms_names_the_mixer_and_the_milliseconds() {
    let session = plugin_beside_dry();
    let ok = verdict_with_latency(&session, 480);
    assert!(!ok.refused && refusing(&ok.reasons).is_empty());
    // 14,400 frames at 48 kHz are 300 ms.
    let over = verdict_with_latency(&session, 14_400);
    assert!(over.refused);
    let reasons = refusing(&over.reasons);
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
