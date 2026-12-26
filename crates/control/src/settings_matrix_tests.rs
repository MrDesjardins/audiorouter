//! Configuration review, WP2 layer (d): every setting of every tool, at its
//! smallest, largest and default value, still compiles and gives finite,
//! bounded sound.
//!
//! It lives in the control crate because the list of settings
//! (`node_parameter_schema`) is private to it; the matrix in
//! `crates/engine/tests/configuration_matrix.rs` cannot see it. The route is
//! an input, the tool and an output, played through the multi-path compiler
//! with a sine at 0.25 and then with silence.
//!
//! For each tool: every parameter alone at each of {minimum, maximum,
//! default} (a number), {true, false} (a switch), each choice (a list), then
//! all parameters at their minimums together and all at their maximums.
//! Free text (a plugin class, a file) is not varied. Whatever the tool does,
//! the output must be finite and no louder than `LIMIT`.
use audiorouter_domain::{
    validate_session, Edge, EntityId, Node, NodeKind, Port, PortDirection, Session,
};
use audiorouter_engine::{
    compile_native_paths_with_plugins_and_audio, AudioBlock, RuntimeGeneration,
    PROCESSING_QUANTUM_FRAMES,
};
use serde_json::{json, Value};
use std::collections::HashMap;

use crate::ControlPlane;

/// A generous bound: Gain +24 dB of 0.25 is 4, stacked EQ bands a few times
/// that. Anything past this is a blow-up, not a loud setting.
const LIMIT: f32 = 64.0;
const QUANTA: usize = 80;

/// What a kind is in a route. Exhaustive on purpose: a new kind must say
/// whether its settings are exercised here.
enum Placement {
    /// An effect between an input and an output.
    Tool,
    /// Not an effect with sound-shaping settings; the settings of sources and
    /// outputs are connection or device data (layer c plays every kind).
    Other,
}

fn placement(kind: NodeKind) -> Placement {
    match kind {
        NodeKind::Gain
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::GraphicEq
        | NodeKind::Pitch
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::TimeShift
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger => Placement::Tool,
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::PhysicalOutput
        | NodeKind::Plugin
        | NodeKind::VirtualRenderSource
        | NodeKind::VirtualCaptureSink
        | NodeKind::TestSignal
        | NodeKind::Mixer
        | NodeKind::Recorder
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::NetworkSend
        | NodeKind::NetworkReceive
        | NodeKind::Instrument => Placement::Other,
    }
}

fn port(name: &str, direction: PortDirection) -> Port {
    Port {
        name: name.into(),
        direction,
        channels: 2,
    }
}

fn node(id: &str, kind: NodeKind, ports: Vec<Port>) -> Node {
    Node {
        id: EntityId::new(id),
        kind,
        type_version: 1,
        name: id.into(),
        enabled: true,
        bypass: false,
        parameters: Default::default(),
        ports,
    }
}

/// `input -> tool -> output` with the tool's parameters set.
fn route(kind: NodeKind, parameters: &[(String, Value)]) -> Session {
    let mut tool = node(
        "t",
        kind,
        vec![
            port("in", PortDirection::Input),
            port("out", PortDirection::Output),
        ],
    );
    for (name, value) in parameters {
        tool.parameters.insert(name.clone(), value.clone());
    }
    let edge = |id: &str, from: &str, to: &str, to_port: &str| Edge {
        id: EntityId::new(id),
        source_node: EntityId::new(from),
        source_port: "out".into(),
        destination_node: EntityId::new(to),
        destination_port: to_port.into(),
        matrix: vec![1.0, 0.0, 0.0, 1.0],
        enabled: true,
    };
    Session {
        id: EntityId::new("settings-matrix"),
        name: "settings matrix".into(),
        schema_version: 1,
        revision: 1,
        nodes: vec![
            node(
                "s",
                NodeKind::PhysicalInput,
                vec![port("out", PortDirection::Output)],
            ),
            tool,
            node(
                "o",
                NodeKind::PhysicalOutput,
                vec![port("in", PortDirection::Input)],
            ),
        ],
        edges: vec![edge("e1", "s", "t", "in"), edge("e2", "t", "o", "in")],
    }
}

/// Plays `session` and checks the output.
fn play_and_check(session: &Session, label: &str) {
    let set = compile_native_paths_with_plugins_and_audio(
        session,
        RuntimeGeneration::new(1),
        &HashMap::new(),
        &HashMap::new(),
    )
    .unwrap_or_else(|error| panic!("{label}: does not compile: {error:?}"));
    for (silent, name) in [(false, "a sine"), (true, "silence")] {
        for path in set.paths() {
            for quantum in 0..QUANTA {
                let mut input = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
                if !silent {
                    for channel in 0..2 {
                        let samples = input.channel_mut(channel).unwrap();
                        for (frame, sample) in samples.iter_mut().enumerate() {
                            let at = quantum * PROCESSING_QUANTUM_FRAMES + frame;
                            *sample = 0.25 * (at as f32 * 0.0575).sin();
                        }
                    }
                }
                let mut scratch =
                    AudioBlock::new(path.mixer_channels(), PROCESSING_QUANTUM_FRAMES).unwrap();
                let mut outputs = path
                    .output_node_ids()
                    .iter()
                    .map(|_| AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap())
                    .collect::<Vec<_>>();
                path.process(
                    &[input],
                    &mut scratch,
                    &mut outputs.iter_mut().collect::<Vec<_>>(),
                )
                .unwrap_or_else(|error| panic!("{label}: process fails: {error:?}"));
                for block in &outputs {
                    for channel in 0..block.channels() {
                        for sample in block.channel(channel).unwrap() {
                            assert!(
                                sample.is_finite() && sample.abs() <= LIMIT,
                                "{label} ({name}): output sample {sample} at quantum {quantum}"
                            );
                        }
                    }
                }
            }
        }
    }
}

/// The names of a schema entry, with placeholders made concrete.
fn concrete_name(parameter: &Value) -> Option<String> {
    if let Some(pattern) = parameter["namePattern"].as_str() {
        // A family keyed by another node or a slot: not a setting of this tool alone.
        let _ = pattern;
        return None;
    }
    parameter["name"].as_str().map(str::to_owned)
}

/// The values to try for one entry: `(label, value)`.
fn values(parameter: &Value) -> Vec<(&'static str, Value)> {
    let number = |x: f64| {
        if parameter["step"] == json!(1.0) && x >= 0.0 && x.fract() == 0.0 {
            json!(x as u64)
        } else {
            json!(x)
        }
    };
    match parameter["type"].as_str() {
        Some("number") => {
            let mut list = Vec::new();
            if let Some(minimum) = parameter["minimum"].as_f64() {
                list.push(("minimum", number(minimum)));
            }
            if let Some(maximum) = parameter["maximum"].as_f64() {
                list.push(("maximum", number(maximum)));
            }
            if let Some(default) = parameter.get("default") {
                list.push(("default", default.clone()));
            }
            list
        }
        Some("boolean") => vec![("true", json!(true)), ("false", json!(false))],
        Some("string") => parameter["enum"]
            .as_array()
            .map(|choices| choices.iter().map(|c| ("choice", c.clone())).collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The settings every tool needs before it is a valid node, apart from the
/// one under test.
fn required(kind: NodeKind) -> Vec<(String, Value)> {
    match kind {
        // The Duck listens to another node; the route has none, so give it
        // its own input as the key (validated as a reference, not played).
        NodeKind::Duck => vec![("keyNodeId".into(), json!("s"))],
        _ => Vec::new(),
    }
}

#[test]
fn every_setting_of_every_tool_compiles_and_plays_finite_bounded_sound() {
    let mut tools = 0;
    let mut runs = 0;
    let mut skipped = Vec::new();
    for kind in NodeKind::ALL {
        if matches!(placement(kind), Placement::Other) {
            continue;
        }
        tools += 1;
        let schema = ControlPlane::node_parameter_schema(kind);
        let entries: Vec<(String, Vec<(&'static str, Value)>)> = schema
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|parameter| Some((concrete_name(parameter)?, values(parameter))))
            .filter(|(_, v)| !v.is_empty())
            .collect();
        let base = required(kind);
        // Each parameter alone at each value.
        for (name, options) in &entries {
            for (label, value) in options {
                let mut parameters = base.clone();
                parameters.push((name.clone(), value.clone()));
                let session = route(kind, &parameters);
                let label = format!("{kind:?}.{name} at {label} ({value})");
                if let Err(errors) = validate_session(&session) {
                    skipped.push(format!("{label}: {errors:?}"));
                    continue;
                }
                play_and_check(&session, &label);
                runs += 1;
            }
        }
        // All at their lowest, then all at their highest.
        for (which, pick) in [("minimum", 0usize), ("maximum", 1)] {
            let mut parameters = base.clone();
            for (name, options) in &entries {
                let value = match options.iter().find(|(l, _)| *l == which) {
                    Some((_, value)) => value.clone(),
                    None => {
                        let index = pick.min(options.len() - 1);
                        options[index].1.clone()
                    }
                };
                parameters.push((name.clone(), value));
            }
            let session = route(kind, &parameters);
            let label = format!("{kind:?} with every setting at its {which}");
            if let Err(errors) = validate_session(&session) {
                skipped.push(format!("{label}: {errors:?}"));
                continue;
            }
            play_and_check(&session, &label);
            runs += 1;
        }
    }
    println!(
        "settings matrix: {tools} tools, {runs} runs, {} skipped because the value is not a valid node: {skipped:#?}",
        skipped.len()
    );
    assert!(skipped.is_empty(), "{skipped:#?}");
    assert_eq!(tools, TOOLS);
    assert_eq!(runs, RUNS);
}

const TOOLS: usize = 21;
const RUNS: usize = 650;
