//! Layer (h): sessions of the size and shape a real user saves (review item
//! B5): 10 to 20 nodes, a voice chain, a game and Discord, a headphone Mixer, a
//! cable to Discord, Recorders, an Output Switch and a Duck keyed by Discord.
//! Each is played as saved, then with each single node turned off and each
//! single tool bypassed, and judged like any graph of the other layers: it
//! must play the sound the model expects, or be refused for a named gap.
//!
//! Not modelled: the UI's one-click builders and presets live in TypeScript
//! (`draft.ts`, the preset tables); what they save is covered by the fixture
//! (`fixture.rs`) that the UI tests replay, not here.
use audiorouter_domain::{NodeKind, Session};
use serde_json::json;

use crate::gaps::build;
use crate::graph::{describe, find_mut, set_flags};
use crate::judge::{judge, Judgement};

use NodeKind::{
    ApplicationCapture as App, Compressor, Duck, Gain, Gate, InputSwitch, Limiter, Mixer,
    OutputSwitch, ParametricEq, PhysicalInput as Mic, PhysicalOutput as Out, Recorder,
    VirtualCaptureSink as Cable,
};

/// A name, the session, and whether it must play (not be refused) as saved.
fn sessions() -> Vec<(&'static str, Session, bool)> {
    let mut found = Vec::new();

    // Voice chain, game and Discord into one headphone Mixer; the same Mixer
    // goes to the headphones, a cable to Discord and a Recorder.
    found.push((
        "streamer",
        build(
            &[
                ("mic", Mic),
                ("gate", Gate),
                ("comp", Compressor),
                ("lim", Limiter),
                ("game", App),
                ("discord", App),
                ("mix", Mixer),
                ("eq", ParametricEq),
                ("phones", Out),
                ("cable", Cable),
                ("rec", Recorder),
            ],
            &[
                ("mic", "gate"),
                ("gate", "comp"),
                ("comp", "lim"),
                ("lim", "mix"),
                ("game", "mix"),
                ("discord", "mix"),
                ("mix", "eq"),
                ("eq", "phones"),
                ("eq", "cable"),
                ("eq", "rec"),
            ],
            &[],
        ),
        true,
    ));

    // The same with a Duck on the game keyed by Discord, and an Output Switch
    // choosing headphones or speakers.
    let mut ducked = build(
        &[
            ("mic", Mic),
            ("gate", Gate),
            ("comp", Compressor),
            ("lim", Limiter),
            ("game", App),
            ("duck", Duck),
            ("discord", App),
            ("mix", Mixer),
            ("pick", OutputSwitch),
            ("phones", Out),
            ("speakers", Out),
            ("cable", Cable),
        ],
        &[
            ("mic", "gate"),
            ("gate", "comp"),
            ("comp", "lim"),
            ("lim", "mix"),
            ("game", "duck"),
            ("duck", "mix"),
            ("discord", "mix"),
            ("mix", "pick"),
            ("pick.a", "phones"),
            ("pick.b", "speakers"),
            ("mix", "cable"),
        ],
        &[],
    );
    find_mut(&mut ducked, "duck")
        .parameters
        .insert("keyNodeId".into(), json!("discord"));
    found.push(("streamer with a Duck and an Output Switch", ducked, true));

    // Two microphones behind an Input Switch, then the voice chain, and two
    // Mixers in a row: voice and Discord first, the game second.
    found.push((
        "two microphones, connected Mixers",
        build(
            &[
                ("micA", Mic),
                ("micB", Mic),
                ("which", InputSwitch),
                ("gate", Gate),
                ("comp", Compressor),
                ("discord", App),
                ("voice", Mixer),
                ("game", App),
                ("all", Mixer),
                ("gain", Gain),
                ("phones", Out),
                ("cable", Cable),
            ],
            &[
                ("micA", "which.a"),
                ("micB", "which.b"),
                ("which", "gate"),
                ("gate", "comp"),
                ("comp", "voice"),
                ("discord", "voice"),
                ("voice", "all"),
                ("game", "all"),
                ("all", "gain"),
                ("gain", "phones"),
                ("gain", "cable"),
            ],
            &[],
        ),
        true,
    ));

    // Everything of the first plus a second Mixer and a Recorder per branch.
    found.push((
        "recorders on both mixes",
        build(
            &[
                ("mic", Mic),
                ("gate", Gate),
                ("comp", Compressor),
                ("game", App),
                ("discord", App),
                ("chat", Mixer),
                ("everything", Mixer),
                ("phones", Out),
                ("cable", Cable),
                ("recChat", Recorder),
                ("recAll", Recorder),
            ],
            &[
                ("mic", "gate"),
                ("gate", "comp"),
                ("comp", "chat"),
                ("discord", "chat"),
                ("chat", "everything"),
                ("game", "everything"),
                ("everything", "phones"),
                ("everything", "cable"),
                ("everything", "recAll"),
            ],
            &[],
        ),
        true,
    ));
    found
}

/// Every session of the layer as saved, with each node off alone and each tool
/// bypassed alone, named `session / variant`.
pub fn variants() -> Vec<(String, Session)> {
    let mut found = Vec::new();
    for (name, session, _) in sessions() {
        found.push((format!("{name} / as saved"), session.clone()));
        for node in &session.nodes {
            let id = node.id.as_str().to_owned();
            let mut off = session.clone();
            set_flags(&mut off, &id, false, false);
            found.push((format!("{name} / {id} off"), off));
            if crate::graph::role(node.kind) == crate::graph::Role::Tool {
                let mut bypassed = session.clone();
                set_flags(&mut bypassed, &id, true, true);
                found.push((format!("{name} / {id} bypassed"), bypassed));
            }
        }
    }
    found
}

/// Node counts a user's session has, asserted so the layer stays realistic.
pub const NODE_COUNTS: [usize; 4] = [11, 12, 12, 11];

#[test]
fn realistic_sessions_play_what_the_model_expects_as_saved_and_with_each_node_off_or_bypassed() {
    let mut judged = 0;
    let mut refused = Vec::new();
    for (name, session, must_play) in sessions() {
        assert!(
            crate::graph::ui_buildable(&session),
            "{name} is not buildable"
        );
        let mut variants = vec![("as saved".to_owned(), session.clone())];
        for node in &session.nodes {
            let id = node.id.as_str().to_owned();
            let mut off = session.clone();
            set_flags(&mut off, &id, false, false);
            variants.push((format!("{id} off"), off));
            if crate::graph::role(node.kind) == crate::graph::Role::Tool {
                let mut bypassed = session.clone();
                set_flags(&mut bypassed, &id, true, true);
                variants.push((format!("{id} bypassed"), bypassed));
            }
        }
        for (variant, session) in &variants {
            judged += 1;
            match judge(session) {
                Judgement::Played { .. } => {}
                Judgement::Refused { entries, .. } => {
                    assert!(
                        !(variant == "as saved" && must_play),
                        "{name}: as saved it is refused ({entries:?}): {}",
                        describe(session)
                    );
                    refused.push(format!("{name} / {variant}: {entries:?}"));
                }
                Judgement::Failed(failure) => panic!(
                    "{name} / {variant}: {failure:?}\n   {}\n{}",
                    describe(session),
                    serde_json::to_string(session).unwrap()
                ),
            }
        }
    }
    println!(
        "layer h: {judged} sessions judged, {} refused with a known gap: {refused:?}",
        refused.len()
    );
    assert_eq!((judged, refused.len()), SESSIONS);
    let counts: Vec<usize> = sessions().iter().map(|(_, s, _)| s.nodes.len()).collect();
    assert_eq!(counts, NODE_COUNTS);
    assert!(counts.iter().all(|count| (10..=20).contains(count)));
}

/// Sessions judged and sessions refused. Two were refused for a known gap before
/// WP4 stage 4c moved every path to the connected compiler; every one plays now.
pub const SESSIONS: (usize, usize) = (63, 0);

#[test]
fn the_duck_keyed_by_discord_has_a_key_that_exists() {
    let (_, session, _) = sessions().remove(1);
    let duck = session
        .nodes
        .iter()
        .find(|node| node.kind == Duck)
        .expect("a Duck");
    let key = duck.parameters["keyNodeId"].as_str().unwrap();
    assert!(session.nodes.iter().any(|node| node.id.as_str() == key));
}
