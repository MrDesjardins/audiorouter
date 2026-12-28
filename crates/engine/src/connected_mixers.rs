//! Compile connected convergence nodes into the existing bounded branch cache.
//! This module runs only on the control thread. Runtime processing remains the
//! nonblocking, preallocated output-chain loop in the parent module.
use super::*;
use audiorouter_domain::{EntityId, NodeKind, PortDirection, Session};

/// The matrix a connection carries into a tool.
///
/// The one the editor writes by itself that is not the identity at equal
/// width is the all-0.5 one: removing a mono Mixer between two stereo
/// nodes composes `[.5 .5]` and `[1 1]` into it (`removeSinglePathDraftMixer`).
/// The single-path compiler applied a matrix only on the connection from a
/// source into the first tool; behind a tool, a Mixer or a switch it ignored
/// it, so a saved route with this matrix there has always played stereo, and
/// a route written by hand cannot be told from it. It stays the identity
/// there so such a route sounds as it did (Q6); on the connection from a
/// source it folds to mono as it always did. A narrowing or widening matrix
/// (the editor's mono defaults) and every other matrix is applied. A zero
/// matrix (a disabled node's connection) is applied too, so it stays silent.
fn tool_entry_matrix(
    session: &Session,
    node: &audiorouter_domain::Node,
    edge: &audiorouter_domain::Edge,
) -> Vec<f32> {
    let from_a_source = session
        .nodes
        .iter()
        .find(|upstream| upstream.id == edge.source_node)
        .is_none_or(|upstream| {
            !upstream
                .ports
                .iter()
                .any(|port| port.direction == PortDirection::Input)
        });
    if is_chain_processor(node.kind) && !from_a_source && edge.matrix == [0.5; 4] {
        return vec![1.0, 0.0, 0.0, 1.0];
    }
    edge.matrix.clone()
}

/// Whether anything in `session` can receive sound: an output, a virtual
/// capture sink, a Recorder or a network send. A path without one has no way
/// to play (F6: left out beside a path that plays, refused alone).
pub(super) fn has_receiver(session: &Session) -> bool {
    session.nodes.iter().any(|node| {
        matches!(
            node.kind,
            NodeKind::PhysicalOutput
                | NodeKind::VirtualCaptureSink
                | NodeKind::Recorder
                | NodeKind::NetworkSend
        )
    })
}

pub(super) fn compile(
    session: &Session,
    generation: RuntimeGeneration,
    plugins: &HashMap<EntityId, Arc<dyn RealtimePluginProcessor>>,
    audio_media: &HashMap<String, Arc<DecodedAudio>>,
    alignment_rule: crate::alignment::AlignmentRule,
    inactive_plugins: &std::collections::HashSet<EntityId>,
) -> Result<CompiledMixerFanoutGraph, GraphCompileError> {
    let unsupported = || GraphCompileError::UnsupportedTopology;
    let incoming = |id: &EntityId| {
        session
            .edges
            .iter()
            .filter(|edge| edge.enabled && &edge.destination_node == id)
            .collect::<Vec<_>>()
    };
    let sources = session
        .nodes
        .iter()
        .filter(|node| incoming(&node.id).is_empty())
        .collect::<Vec<_>>();
    if sources.is_empty() || sources.len() > MAX_MIXER_INPUTS {
        return Err(unsupported());
    }
    // NFR-12: at most 16 tools in a row in front of a Mixer or Input Switch
    // input (`MAX_MIXER_INPUT_CHAIN_NODES`), as the shipped single-path
    // compiler enforced. A row is the tools with one input each that lead
    // straight into the convergence node.
    for convergence in session
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Mixer | NodeKind::InputSwitch))
    {
        for feed in incoming(&convergence.id) {
            let mut tools = 0;
            let mut current = &feed.source_node;
            while let Some(node) = session.nodes.iter().find(|node| &node.id == current) {
                let has = |direction| node.ports.iter().any(|port| port.direction == direction);
                let feeds = incoming(&node.id);
                let is_tool = has(PortDirection::Input)
                    && has(PortDirection::Output)
                    && !matches!(
                        node.kind,
                        NodeKind::Mixer
                            | NodeKind::InputSwitch
                            | NodeKind::OutputSwitch
                            | NodeKind::Recorder
                    );
                if !is_tool || feeds.len() != 1 {
                    break;
                }
                tools += 1;
                if tools > MAX_MIXER_INPUT_CHAIN_NODES {
                    return Err(unsupported());
                }
                current = &feeds[0].source_node;
            }
        }
    }
    // GRAPH-10: which feeds of a Mixer or Input Switch wait for which, planned
    // from the session before anything is built.
    let alignment = crate::alignment::plan_alignment(session, alignment_rule, &|node| {
        crate::alignment::AlignmentFacts {
            plugin_latency_samples: plugins
                .get(&node.id)
                .map_or(0, |plugin| plugin.alignment_latency_samples()),
            plugin_pipeline_samples: plugins
                .get(&node.id)
                .map_or(0, |plugin| plugin.alignment_pipeline_samples()),
            plugin_inactive: inactive_plugins.contains(&node.id),
            media_loaded: node
                .parameters
                .get("mediaId")
                .and_then(|value| value.as_str())
                .is_some_and(|media_id| audio_media.contains_key(media_id)),
        }
    })?;
    let mut graph = CompiledMixerFanoutGraph {
        generation,
        // This staging stage captures each native source once. Authored
        // convergence happens below; this scratch signal is never delivered.
        mixer: MixerStage::new(
            2,
            sources
                .iter()
                .map(|node| {
                    let channels = node
                        .ports
                        .iter()
                        .find(|port| port.direction == PortDirection::Output)
                        .map_or(0, |port| usize::from(port.channels));
                    vec![0.0; 2 * channels]
                })
                .collect(),
        )
        .map_err(|_| unsupported())?,
        input_chains: sources.iter().map(|_| None).collect(),
        input_switch: None,
        processing_graph: None,
        privacy_mute: PrivacyMute::default(),
        input_node_ids: sources.iter().map(|node| node.id.clone()).collect(),
        input_meters: sources.iter().map(|_| BlockMeter::default()).collect(),
        // Set to the generator's cache chain below.
        input_meter_sources: vec![InputMeterSource::Native; sources.len()],
        output_matrices: Vec::new(),
        output_node_ids: Vec::new(),
        output_sources: Vec::new(),
        output_gates: Vec::new(),
        output_switches: Vec::new(),
        output_chains: Vec::new(),
        input_output_branches: Vec::new(),
        output_meters: Vec::new(),
        mixer_node_id: None,
        mixer_meter: BlockMeter::default(),
        input_mutes: Vec::new(),
        input_stamps: Vec::new(),
        chain_fed_by: Vec::new(),
        line_fed_by: Vec::new(),
        quantum_sequence: AtomicU64::new(0),
    };
    let mut prepared = HashMap::<EntityId, OutputBranchSource>::new();
    let mut inherited_gates = HashMap::<EntityId, Vec<OutputSwitchGate>>::new();
    // Output Switch node -> (state index, fails closed), and its gated side chains.
    let mut output_switch_indices = HashMap::<EntityId, (usize, bool)>::new();
    let mut side_sources = HashMap::<(EntityId, String), OutputBranchSource>::new();
    let mut pending = session.nodes.iter().collect::<Vec<_>>();
    for (index, source) in sources.iter().enumerate() {
        // A root that is not an audio source (an unfed Mixer, switch, Recorder
        // or tool; the preparation leaves one only when nothing in the session
        // can sound) takes an input of its own and carries silence: the
        // preparation zeroed its connections (`silence_inactive_sources`), so
        // the route plays as written instead of being refused (F21, F34). A
        // node with no output port (an output) cannot be a root.
        let channels = source
            .ports
            .iter()
            .find(|port| port.direction == PortDirection::Output)
            .ok_or_else(unsupported)?
            .channels;
        graph.input_output_branches.push(InputOutputBranch {
            input_index: index,
            channels: usize::from(channels),
            block: RealtimeDsp::new(
                AudioBlock::new(usize::from(channels), PROCESSING_QUANTUM_FRAMES)
                    .map_err(|_| unsupported())?,
            ),
            ready: AtomicBool::new(false),
        });
        let mut source_ref = OutputBranchSource::Input(index);
        if renders_own_audio(source.kind) {
            let chain_index = graph.output_chains.len();
            graph.input_meter_sources[index] = InputMeterSource::OutputChain(chain_index);
            graph.output_chains.push(OutputProcessorChain {
                source: source_ref,
                entry_matrix: vec![0.0; usize::from(channels).pow(2)],
                graph: compile_processor_chain(
                    session.id.as_str(),
                    &format!("cache_{chain_index}"),
                    std::slice::from_ref(*source),
                    channels,
                    generation,
                    plugins,
                    audio_media,
                )?,
                channels: usize::from(channels),
                block: RealtimeDsp::new(
                    AudioBlock::new(usize::from(channels), PROCESSING_QUANTUM_FRAMES)
                        .map_err(|_| unsupported())?,
                ),
                ready: AtomicBool::new(false),
                convergence: None,
                gate: None,
                sidechain: None,
            });
            source_ref = OutputBranchSource::Chain(chain_index);
        }
        prepared.insert(source.id.clone(), source_ref);
    }
    pending.retain(|node| !prepared.contains_key(&node.id));
    // A validated DAG always makes progress. The bound is the persisted node
    // budget, not an unbounded runtime retry; cycles cannot reach the callback.
    while !pending.is_empty() {
        let position = pending
            .iter()
            .position(|node| {
                incoming(&node.id)
                    .iter()
                    .all(|edge| prepared.contains_key(&edge.source_node))
            })
            .ok_or_else(unsupported)?;
        let node = pending.remove(position);
        let all_feeds = incoming(&node.id);
        let key_feed = all_feeds
            .iter()
            .find(|edge| edge.destination_port == "sidechain")
            .copied();
        let feeds = all_feeds
            .into_iter()
            .filter(|edge| edge.destination_port != "sidechain")
            .collect::<Vec<_>>();
        // Each Output Switch side is gated where it leaves the switch (its
        // side chain), so a Mixer can sum it with other feeds. A sink also
        // re-applies the gates that every path to it passes through, which
        // silences what tools after the side add (tails, plugin noise).
        let mut feed_gates = Vec::with_capacity(feeds.len());
        for edge in &feeds {
            let mut chain = inherited_gates
                .get(&edge.source_node)
                .cloned()
                .unwrap_or_default();
            if let Some(&(index, muted)) = output_switch_indices.get(&edge.source_node) {
                chain.push(OutputSwitchGate {
                    switch: index,
                    side_b: edge.source_port == "b",
                    muted,
                });
            }
            feed_gates.push(chain);
        }
        let gates = feed_gates
            .first()
            .map(|first| {
                first
                    .iter()
                    .copied()
                    .filter(|gate| feed_gates.iter().all(|other| other.contains(gate)))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let source_of = |edge: &audiorouter_domain::Edge| {
            side_sources
                .get(&(edge.source_node.clone(), edge.source_port.clone()))
                .copied()
                .unwrap_or(prepared[&edge.source_node])
        };
        let sink = matches!(
            node.kind,
            NodeKind::PhysicalOutput
                | NodeKind::VirtualCaptureSink
                | NodeKind::Recorder
                | NodeKind::NetworkSend
        );
        if sink {
            if feeds.len() != 1 {
                return Err(unsupported());
            }
            if node.enabled {
                if graph.output_node_ids.len() >= MAX_FANOUT_BRANCHES {
                    return Err(unsupported());
                }
                graph.output_sources.push(source_of(feeds[0]));
                graph.output_matrices.push(scaled_matrix(
                    &feeds[0].matrix,
                    if node.bypass { 0.0 } else { 1.0 },
                ));
                graph.output_node_ids.push(node.id.clone());
                graph.output_meters.push(BlockMeter::default());
                graph.output_gates.push(gates.clone());
            }
            // A Recorder passes on what it receives, whether or not it records:
            // its input through its own connection, at its own width. Wiring
            // its children to its source instead skipped that connection, so an
            // input silenced there was heard again behind the Recorder (F29).
            let parent = source_of(feeds[0]);
            let passes_on = session
                .edges
                .iter()
                .any(|edge| edge.enabled && edge.source_node == node.id);
            let source = if passes_on {
                let channels = node
                    .ports
                    .iter()
                    .find(|port| port.direction == PortDirection::Input)
                    .ok_or_else(unsupported)?
                    .channels;
                // Its children read the output port: one of another width than
                // the input would compile, then fail every block.
                if node.ports.iter().any(|port| {
                    port.direction == PortDirection::Output && port.channels != channels
                }) {
                    return Err(unsupported());
                }
                let index = graph.output_chains.len();
                graph.output_chains.push(OutputProcessorChain {
                    source: parent,
                    entry_matrix: feeds[0].matrix.clone(),
                    graph: compile_processor_chain(
                        session.id.as_str(),
                        &format!("cache_{index}"),
                        &[],
                        channels,
                        generation,
                        plugins,
                        audio_media,
                    )?,
                    channels: usize::from(channels),
                    block: RealtimeDsp::new(
                        AudioBlock::new(usize::from(channels), PROCESSING_QUANTUM_FRAMES)
                            .map_err(|_| unsupported())?,
                    ),
                    ready: AtomicBool::new(false),
                    convergence: None,
                    gate: None,
                    sidechain: None,
                });
                OutputBranchSource::Chain(index)
            } else {
                // Not a legal parent; the identity only lets the progress check
                // above order the nodes.
                parent
            };
            prepared.insert(node.id.clone(), source);
            inherited_gates.insert(node.id.clone(), gates);
            continue;
        }
        let input = node
            .ports
            .iter()
            .find(|port| port.direction == PortDirection::Input && port.name != "sidechain")
            .ok_or_else(unsupported)?;
        let output_ports = node
            .ports
            .iter()
            .filter(|port| port.direction == PortDirection::Output)
            .collect::<Vec<_>>();
        if node.kind == NodeKind::OutputSwitch {
            if feeds.len() != 1 {
                return Err(unsupported());
            }
            // A switch with nothing after it on either side ends the feed: no
            // side chain, nothing to gate (F27, F38). Its width is still
            // checked as the switch it is.
            if !session
                .edges
                .iter()
                .any(|edge| edge.enabled && edge.source_node == node.id)
            {
                let outputs = output_ports.len();
                if node.ports.len() != 3 || outputs != 2 {
                    return Err(unsupported());
                }
                prepared.insert(node.id.clone(), source_of(feeds[0]));
                inherited_gates.insert(node.id.clone(), gates);
                continue;
            }
            let children = output_switch_children(session, node, input.channels)?;
            let state_index = graph.output_switches.len();
            graph
                .output_switches
                .push(OutputSwitchState::for_node(node));
            // Q1: off or bypassed, the switch still sends the audio to its
            // selected side, dry; the other side is silent as always. What
            // silences a microphone is the source's own flag, not this one.
            let muted = false;
            let parent = source_of(feeds[0]);
            let mut sides = Vec::new();
            for side in ["a", "b"] {
                if !children.iter().any(|edge| edge.source_port == side) {
                    continue;
                }
                let index = graph.output_chains.len();
                graph
                    .output_chains
                    .push(OutputProcessorChain::output_switch_side(
                        session.id.as_str(),
                        &node.id,
                        parent,
                        feeds[0].matrix.clone(),
                        input.channels,
                        generation,
                        plugins,
                        audio_media,
                        OutputSwitchGate {
                            switch: state_index,
                            side_b: side == "b",
                            muted,
                        },
                    )?);
                sides.push((side, index));
            }
            output_switch_indices.insert(node.id.clone(), (state_index, muted));
            for (side, index) in sides {
                side_sources.insert(
                    (node.id.clone(), side.to_owned()),
                    OutputBranchSource::Chain(index),
                );
            }
            // Only the side chains are read; this entry keeps the progress
            // check able to order the switch's children.
            prepared.insert(node.id.clone(), parent);
            inherited_gates.insert(node.id.clone(), gates);
            continue;
        }
        // A tool a version ago saved without an output port (a Meter) is a leaf
        // that reads: it keeps its input's width, and nothing follows it.
        let output_channels = match output_ports.first() {
            Some(port) => port.channels,
            None if is_chain_processor(node.kind) => input.channels,
            None => return Err(unsupported()),
        };
        if input.channels != output_channels {
            return Err(unsupported());
        }
        let index = graph.output_chains.len();
        let convergence = if matches!(node.kind, NodeKind::Mixer | NodeKind::InputSwitch) {
            if feeds.is_empty() || feeds.len() > MAX_MIXER_INPUTS {
                return Err(unsupported());
            }
            let is_switch = node.kind == NodeKind::InputSwitch;
            if is_switch
                && (feeds.len() > 2
                    || !feeds
                        .iter()
                        .all(|edge| matches!(edge.destination_port.as_str(), "a" | "b"))
                    || feeds
                        .iter()
                        .filter(|edge| edge.destination_port == "a")
                        .count()
                        > 1
                    || feeds
                        .iter()
                        .filter(|edge| edge.destination_port == "b")
                        .count()
                        > 1)
            {
                return Err(unsupported());
            }
            Some(CachedConvergence {
                node_id: node.id.clone(),
                sources: feeds.iter().map(|edge| source_of(edge)).collect(),
                delays: feeds
                    .iter()
                    .map(|edge| {
                        let Some(plan) =
                            alignment.feeds.get(&edge.id).filter(|plan| plan.keeps_ring)
                        else {
                            return Ok(None);
                        };
                        let channels = match source_of(edge) {
                            OutputBranchSource::Input(index) => {
                                graph.input_output_branches[index].channels
                            }
                            OutputBranchSource::Chain(chain) => graph.output_chains[chain].channels,
                        };
                        crate::feed_delay::FeedDelay::new(edge.id.clone(), channels, plan).map(Some)
                    })
                    .collect::<Result<Vec<_>, GraphCompileError>>()?,
                mixer: MixerStage::new(
                    usize::from(output_channels),
                    feeds
                        .iter()
                        .map(|edge| {
                            scaled_matrix(&edge.matrix, crate::alignment::feed_gain(node, edge))
                        })
                        .collect(),
                )
                .map_err(|_| unsupported())?,
                switch: is_switch.then(|| {
                    InputSwitchState::new(
                        node.parameters
                            .get("selected")
                            .and_then(|value| value.as_str())
                            == Some("b"),
                        if node.parameters.get("fade").and_then(|value| value.as_str())
                            == Some("slow")
                        {
                            2.0
                        } else {
                            0.5
                        },
                        feeds
                            .iter()
                            .map(|edge| edge.destination_port == "b")
                            .collect(),
                    )
                }),
                meter: BlockMeter::default(),
            })
        } else {
            if feeds.len() != 1 || !is_chain_processor(node.kind) {
                return Err(unsupported());
            }
            None
        };
        let with_output;
        let chain_nodes: &[audiorouter_domain::Node] = if convergence.is_some() {
            &[]
        } else if output_ports.is_empty() {
            // The chain wires its tools port to port, so a leaf saved without an
            // output port gets one of its input's width in the copy it compiles.
            let mut copy = node.clone();
            copy.ports.push(audiorouter_domain::Port {
                name: "out".into(),
                direction: PortDirection::Output,
                channels: input.channels,
            });
            with_output = copy;
            std::slice::from_ref(&with_output)
        } else {
            std::slice::from_ref(node)
        };
        let runtime = compile_processor_chain(
            session.id.as_str(),
            &format!("cache_{index}"),
            chain_nodes,
            input.channels,
            generation,
            plugins,
            audio_media,
        )?;
        graph.output_chains.push(OutputProcessorChain {
            sidechain: node
                .plugin_sidechain_port()
                .filter(|_| node.enabled && !node.bypass)
                .map(|port| {
                    Ok::<_, GraphCompileError>(CachedSidechain {
                        source: key_feed.map(source_of),
                        matrix: key_feed.map_or_else(Vec::new, |edge| edge.matrix.clone()),
                        block: RealtimeDsp::new(
                            AudioBlock::new(usize::from(port.channels), PROCESSING_QUANTUM_FRAMES)
                                .map_err(|_| unsupported())?,
                        ),
                    })
                })
                .transpose()?,
            source: source_of(feeds[0]),
            entry_matrix: tool_entry_matrix(session, node, feeds[0]),
            graph: runtime,
            channels: usize::from(output_channels),
            block: RealtimeDsp::new(
                AudioBlock::new(usize::from(output_channels), PROCESSING_QUANTUM_FRAMES)
                    .map_err(|_| unsupported())?,
            ),
            ready: AtomicBool::new(false),
            convergence,
            gate: None,
        });
        prepared.insert(node.id.clone(), OutputBranchSource::Chain(index));
        inherited_gates.insert(node.id.clone(), gates);
    }
    // Every output off (or fed only by silence) is silence, as it is with one
    // Mixer (GRAPH-05, F18). A route with nothing at all to receive its audio
    // is another thing: no output, Recorder or sink exists to play it.
    if graph.output_node_ids.is_empty() && !has_receiver(session) {
        return Err(unsupported());
    }
    graph.link_node_levels(session.id.as_str());
    Ok(graph)
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiorouter_domain::{Edge, Node, Port};

    #[test]
    fn sidechain_compiles_as_a_separate_cached_branch_with_main_only_bypass() {
        #[derive(Debug)]
        struct Keyed(AtomicU64);
        impl RealtimePluginProcessor for Keyed {
            fn process(&self, block: &mut AudioBlock) {
                block.clear();
            }
            fn process_with_sidechain(&self, main: &mut AudioBlock, key: Option<&AudioBlock>) {
                self.0.fetch_add(1, Ordering::Relaxed);
                let active = key
                    .and_then(|block| block.channel(0))
                    .is_some_and(|samples| samples.iter().any(|sample| sample.abs() > 0.0));
                main.apply_gain(if active { 0.5 } else { 1.0 });
            }
        }
        // The key can be a source already feeding main, a processed source,
        // or an authored Mixer whose output also feeds other destinations.
        for (key_source, key_width) in [
            ("mic", 1),
            ("mic", 2),
            ("game-eq", 1),
            ("game-eq", 2),
            ("game-mix", 1),
            ("game-mix", 2),
        ] {
            for connected in [false, true] {
                for (enabled, bypass) in [(true, false), (true, true), (false, false)] {
                    let mut session = fixture();
                    let plugin = session
                        .nodes
                        .iter_mut()
                        .find(|node| node.id.as_str() == "voice-eq")
                        .unwrap();
                    plugin.kind = NodeKind::Plugin;
                    plugin.enabled = enabled;
                    plugin.bypass = bypass;
                    plugin.parameters = serde_json::from_value(serde_json::json!({ "path": "fixture.dll", "format": "vst2", "fingerprint": "a".repeat(64) })).unwrap();
                    plugin.ports.push(Port {
                        name: "sidechain".into(),
                        direction: PortDirection::Input,
                        channels: key_width,
                    });
                    plugin.ports.rotate_right(1); // Port order does not identify main.
                    if connected {
                        session.edges.push(Edge {
                            id: EntityId::new("key-edge"),
                            source_node: EntityId::new(key_source),
                            source_port: "out".into(),
                            destination_node: EntityId::new("voice-eq"),
                            destination_port: "sidechain".into(),
                            matrix: if key_width == 1 {
                                if key_source == "mic" {
                                    vec![1.0]
                                } else {
                                    vec![0.5, 0.5]
                                }
                            } else if key_source == "mic" {
                                vec![1.0, 1.0]
                            } else {
                                vec![1.0, 0.0, 0.0, 1.0]
                            },
                            enabled: true,
                        });
                    }
                    if key_source == "mic" && key_width == 1 {
                        // No Mixer at all: the same compiler entry must route
                        // a mono source to main and key without a hidden mix.
                        session.nodes.retain(|node| {
                            matches!(node.id.as_str(), "mic" | "voice-eq" | "voice-output")
                        });
                        session.edges.retain(|edge| {
                            edge.source_node.as_str() == "mic"
                                && edge.destination_node.as_str() == "voice-eq"
                        });
                        session.edges.push(Edge {
                            id: EntityId::new("direct-plugin-output"),
                            source_node: EntityId::new("voice-eq"),
                            source_port: "out".into(),
                            destination_node: EntityId::new("voice-output"),
                            destination_port: "in".into(),
                            matrix: vec![1.0, 0.0, 0.0, 1.0],
                            enabled: true,
                        });
                    }
                    let processor = Arc::new(Keyed(AtomicU64::new(0)));
                    let plugins = [(
                        EntityId::new("voice-eq"),
                        processor.clone() as Arc<dyn RealtimePluginProcessor>,
                    )]
                    .into_iter()
                    .collect();
                    let set = compile_native_paths_with_plugins_and_audio(
                        &session,
                        RuntimeGeneration::new(5),
                        &plugins,
                        &HashMap::new(),
                    )
                    .unwrap();
                    let graph = &set.paths[0];
                    let levels = run(graph);
                    let expected = if enabled && !bypass && connected {
                        0.05
                    } else {
                        0.1
                    };
                    assert!(
                        (levels["voice-output"] - expected).abs() < 1e-6,
                        "{key_source}/{enabled}/{bypass}/{connected}: {levels:?}"
                    );
                    if let Some(game) = levels.get("game-output") {
                        assert!((game - 0.5).abs() < 1e-6);
                    }
                    assert_eq!(
                        processor.0.load(Ordering::Relaxed),
                        u64::from(enabled && !bypass)
                    );
                }
            }
        }
    }

    fn fixture() -> Session {
        let node = |id: &str, kind: NodeKind, width: u8| Node {
            id: EntityId::new(id),
            name: id.into(),
            kind,
            type_version: 1,
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: [("in", PortDirection::Input), ("out", PortDirection::Output)]
                .into_iter()
                .filter(|(_, direction)| match kind {
                    NodeKind::PhysicalInput | NodeKind::ApplicationCapture => {
                        *direction == PortDirection::Output
                    }
                    NodeKind::PhysicalOutput => *direction == PortDirection::Input,
                    _ => true,
                })
                .map(|(name, direction)| Port {
                    name: name.into(),
                    direction,
                    channels: width,
                })
                .collect(),
        };
        let mut nodes = vec![
            node("mic", NodeKind::PhysicalInput, 1),
            node("game", NodeKind::PhysicalInput, 2),
            node("discord", NodeKind::ApplicationCapture, 2),
            node("voice-eq", NodeKind::Gain, 2),
            node("voice-compressor", NodeKind::Compressor, 2),
            node("voice-gate", NodeKind::Gate, 2),
            node("voice-meter", NodeKind::Meter, 2),
            node("game-eq", NodeKind::Gain, 2),
            node("game-mix", NodeKind::Mixer, 2),
            node("monitor-mix", NodeKind::Mixer, 2),
            node("voice-output", NodeKind::PhysicalOutput, 2),
            node("game-output", NodeKind::PhysicalOutput, 2),
            node("monitor", NodeKind::PhysicalOutput, 2),
        ];
        // Dynamics stay in the route with deliberate dry bypass; signal math
        // tests do not depend on attack/release settling or detector thresholds.
        for node in &mut nodes {
            if matches!(node.kind, NodeKind::Compressor | NodeKind::Gate) {
                node.bypass = true;
            }
            if node.kind == NodeKind::ApplicationCapture {
                node.parameters = serde_json::from_value(serde_json::json!({
                    "executable": "Discord.exe", "processPolicy": "selectedInstance",
                    "processId": 1, "creationTime100ns": "1"
                }))
                .unwrap();
            }
        }
        let edges = [
            ("mic", "voice-eq"),
            ("voice-eq", "voice-compressor"),
            ("voice-compressor", "voice-gate"),
            ("voice-gate", "voice-output"),
            ("voice-gate", "voice-meter"),
            ("voice-meter", "monitor-mix"),
            ("game", "game-eq"),
            ("game-eq", "game-mix"),
            ("discord", "game-mix"),
            ("game-mix", "game-output"),
            ("game-mix", "monitor-mix"),
            ("monitor-mix", "monitor"),
        ]
        .into_iter()
        .map(|(source, destination)| Edge {
            id: EntityId::new(format!("{source}-{destination}")),
            source_node: EntityId::new(source),
            source_port: "out".into(),
            destination_node: EntityId::new(destination),
            destination_port: "in".into(),
            matrix: if source == "mic" {
                vec![1.0, 1.0]
            } else {
                vec![1.0, 0.0, 0.0, 1.0]
            },
            enabled: true,
        })
        .collect();
        Session {
            id: EntityId::new("connected-test"),
            name: "Connected Mixers".into(),
            schema_version: 1,
            revision: 214,
            nodes,
            edges,
        }
    }

    fn compile_fixture(session: &Session) -> CompiledPathSet {
        compile_native_paths_with_plugins_and_audio(
            session,
            RuntimeGeneration::new(5),
            &Default::default(),
            &Default::default(),
        )
        .unwrap()
    }

    fn input_blocks(graph: &CompiledMixerFanoutGraph) -> Vec<AudioBlock> {
        graph
            .input_node_ids
            .iter()
            .map(|id| {
                let (channels, value) = match id.as_str() {
                    "mic" => (1, 0.1),
                    "game" => (2, 0.2),
                    "discord" => (2, 0.3),
                    _ => unreachable!(),
                };
                let mut block = AudioBlock::new(channels, PROCESSING_QUANTUM_FRAMES).unwrap();
                for channel in 0..channels {
                    block.channel_mut(channel).unwrap().fill(value);
                }
                block
            })
            .collect()
    }

    fn run(graph: &CompiledMixerFanoutGraph) -> HashMap<String, f32> {
        let inputs = input_blocks(graph);
        let mut scratch = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
        let mut outputs = graph
            .output_node_ids
            .iter()
            .map(|_| AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap())
            .collect::<Vec<_>>();
        graph
            .process(
                &inputs,
                &mut scratch,
                &mut outputs.iter_mut().collect::<Vec<_>>(),
            )
            .unwrap();
        graph
            .output_node_ids
            .iter()
            .zip(outputs)
            .map(|(id, block)| (id.as_str().to_owned(), block.channel(0).unwrap()[0]))
            .collect()
    }

    #[test]
    fn output_switch_routes_connected_mixer_convergence_to_one_destination() {
        let mut session = fixture();
        let switch_id = EntityId::new("output-switch");
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 2,
        };
        session.nodes.push(Node {
            id: switch_id.clone(),
            name: "Output Switch".into(),
            kind: NodeKind::OutputSwitch,
            type_version: 1,
            enabled: true,
            bypass: false,
            parameters: serde_json::from_value(serde_json::json!({ "selected": "a" })).unwrap(),
            ports: vec![
                port("in", PortDirection::Input),
                port("a", PortDirection::Output),
                port("b", PortDirection::Output),
            ],
        });
        let mut obs = session
            .nodes
            .iter()
            .find(|node| node.id.as_str() == "monitor")
            .unwrap()
            .clone();
        obs.id = EntityId::new("obs-monitor");
        obs.name = "OBS monitor".into();
        session.nodes.push(obs);
        let monitor_edge = session
            .edges
            .iter_mut()
            .find(|edge| edge.id.as_str() == "monitor-mix-monitor")
            .unwrap();
        monitor_edge.destination_node = switch_id.clone();
        monitor_edge.destination_port = "in".into();
        for side in ["a", "b"] {
            session.edges.push(Edge {
                id: EntityId::new(format!("output-switch-{side}")),
                source_node: switch_id.clone(),
                source_port: side.into(),
                destination_node: EntityId::new(if side == "a" {
                    "monitor"
                } else {
                    "obs-monitor"
                }),
                destination_port: "in".into(),
                matrix: vec![1.0, 0.0, 0.0, 1.0],
                enabled: true,
            });
        }

        let set = compile_fixture(&session);
        assert_eq!(set.path_count(), 1);
        let output = run(&set.paths()[0]);
        assert!((output["monitor"] - 0.6).abs() < 1e-6);
        assert!(output["obs-monitor"].abs() < 1e-6);
    }

    fn output_switch_node(id: &EntityId, selected: &str) -> Node {
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 2,
        };
        Node {
            id: id.clone(),
            name: "Output Switch".into(),
            kind: NodeKind::OutputSwitch,
            type_version: 1,
            enabled: true,
            bypass: false,
            parameters: serde_json::from_value(serde_json::json!({ "selected": selected }))
                .unwrap(),
            ports: vec![
                port("in", PortDirection::Input),
                port("a", PortDirection::Output),
                port("b", PortDirection::Output),
            ],
        }
    }

    fn stereo_edge(id: &str, source: &str, port: &str, destination: &str) -> Edge {
        Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source),
            source_port: port.into(),
            destination_node: EntityId::new(destination),
            destination_port: "in".into(),
            matrix: vec![1.0, 0.0, 0.0, 1.0],
            enabled: true,
        }
    }

    #[test]
    fn output_switch_side_mixes_with_other_feeds_and_gates_tools_after_it() {
        // game-eq -> switch; a -> obs-out, b -> side-meter -> game-mix, which
        // also mixes Discord. The unselected side must be silent at the Mixer
        // and at the Meter, and Discord must keep its level in both positions.
        for selected in ["a", "b"] {
            let mut session = fixture();
            let switch_id = EntityId::new("output-switch");
            session.nodes.push(output_switch_node(&switch_id, selected));
            let feed = session
                .edges
                .iter_mut()
                .find(|edge| edge.id.as_str() == "game-eq-game-mix")
                .unwrap();
            feed.destination_node = switch_id.clone();
            let template = session
                .nodes
                .iter()
                .find(|node| node.id.as_str() == "voice-meter")
                .unwrap()
                .clone();
            session.nodes.push(Node {
                id: EntityId::new("side-meter"),
                ..template
            });
            let mut obs = session
                .nodes
                .iter()
                .find(|node| node.id.as_str() == "game-output")
                .unwrap()
                .clone();
            obs.id = EntityId::new("obs-out");
            session.nodes.push(obs);
            session.edges.extend([
                stereo_edge("switch-a", "output-switch", "a", "obs-out"),
                stereo_edge("switch-b", "output-switch", "b", "side-meter"),
                stereo_edge("side-meter-game-mix", "side-meter", "out", "game-mix"),
            ]);

            let set = compile_fixture(&session);
            assert_eq!(set.path_count(), 1);
            let graph = &set.paths()[0];
            let output = run(graph);
            let game = if selected == "b" { 0.2 } else { 0.0 };
            assert!(
                (output["obs-out"] - (0.2 - game)).abs() < 1e-6,
                "{selected}"
            );
            assert!(
                (output["game-output"] - (0.3 + game)).abs() < 1e-6,
                "{selected}"
            );
            assert!(
                (output["monitor"] - (0.4 + game)).abs() < 1e-6,
                "{selected}"
            );
            assert!((output["voice-output"] - 0.1).abs() < 1e-6, "{selected}");
            let meter = graph
                .meter_snapshot_for_node(&EntityId::new("side-meter"))
                .unwrap();
            assert!((meter.peak_abs - game).abs() < 1e-6, "{selected}");
        }
    }

    #[test]
    fn output_switch_gates_a_meter_on_the_unselected_side_of_a_single_chain() {
        // mic -> switch; a -> voice-output, b -> side-meter -> game-output.
        let mut session = fixture();
        session.nodes.retain(|node| {
            matches!(
                node.id.as_str(),
                "mic" | "voice-meter" | "voice-output" | "game-output"
            )
        });
        session.edges.clear();
        let switch_id = EntityId::new("output-switch");
        session.nodes.push(output_switch_node(&switch_id, "a"));
        let mic = session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "mic")
            .unwrap();
        mic.ports[0].channels = 2;
        session.edges.extend([
            stereo_edge("mic-switch", "mic", "out", "output-switch"),
            stereo_edge("switch-a", "output-switch", "a", "voice-output"),
            stereo_edge("switch-b", "output-switch", "b", "voice-meter"),
            stereo_edge("meter-out", "voice-meter", "out", "game-output"),
        ]);
        let set = compile_fixture(&session);
        let graph = &set.paths()[0];
        let mut input = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
        for channel in 0..2 {
            input.channel_mut(channel).unwrap().fill(0.25);
        }
        let mut scratch = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
        let mut outputs = graph
            .output_node_ids
            .iter()
            .map(|_| AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap())
            .collect::<Vec<_>>();
        graph
            .process(
                std::slice::from_ref(&input),
                &mut scratch,
                &mut outputs.iter_mut().collect::<Vec<_>>(),
            )
            .unwrap();
        let level = |id: &str| {
            let index = graph
                .output_node_ids
                .iter()
                .position(|node| node.as_str() == id)
                .unwrap();
            outputs[index].channel(0).unwrap()[0]
        };
        assert!((level("voice-output") - 0.25).abs() < 1e-6);
        assert!(level("game-output").abs() < 1e-6);
        let meter = graph
            .meter_snapshot_for_node(&EntityId::new("voice-meter"))
            .unwrap();
        assert_eq!(meter.observed_frames, PROCESSING_QUANTUM_FRAMES as u64);
        assert!(meter.peak_abs < 1e-6, "{}", meter.peak_abs);
    }

    #[test]
    fn connected_mixers_preserve_three_source_branch_isolation_and_volumes() {
        for volume in [30.0, 100.0, 30.0] {
            let mut session = fixture();
            session
                .nodes
                .iter_mut()
                .find(|node| node.id.as_str() == "game-mix")
                .unwrap()
                .parameters
                .insert("inputVolume:game-eq".into(), serde_json::json!(volume));
            let set = compile_fixture(&session);
            assert_eq!(set.path_count(), 1);
            assert_eq!(set.input_node_ids().len(), 3);
            let graph = &set.paths[0];
            let output = run(graph);
            assert!((output["voice-output"] - 0.1).abs() < 1e-6);
            let game = 0.3 + 0.2 * volume as f32 / 100.0;
            assert!((output["game-output"] - game).abs() < 1e-6);
            assert!((output["monitor"] - (0.1 + game)).abs() < 1e-6);
            for id in [
                "game-mix",
                "monitor-mix",
                "voice-meter",
                "voice-eq",
                "voice-gate",
            ] {
                assert_eq!(
                    graph
                        .meter_snapshot_for_node(&EntityId::new(id))
                        .unwrap()
                        .observed_frames,
                    PROCESSING_QUANTUM_FRAMES as u64
                );
            }
            assert!(graph.reset_meter_for_node(&EntityId::new("voice-meter")));
        }
    }

    #[test]
    fn connected_mixers_pass_a_bypassed_duck_dry() {
        // Regression: bypassing a Duck between two Mixers was rejected as an
        // unsupported path, so the live toggle failed and Play refused the route.
        for bypass in [false, true] {
            let mut session = fixture();
            let duck = session
                .nodes
                .iter_mut()
                .find(|node| node.id.as_str() == "game-eq")
                .unwrap();
            duck.kind = NodeKind::Duck;
            duck.bypass = bypass;
            duck.parameters = serde_json::from_value(
                serde_json::json!({ "trigger": "siegeRound", "amountDb": 20.0 }),
            )
            .unwrap();
            let set = compile_fixture(&session);
            let output = run(&set.paths[0]);
            // No round signal is published here, so an active Duck is released too.
            assert!(
                (output["game-output"] - 0.5).abs() < 1e-4,
                "bypass {bypass}: {}",
                output["game-output"]
            );
        }
    }

    /// A Recorder whose output is not as wide as its input compiled and then
    /// failed every block (`ShapeMismatch`); it is refused when the route is
    /// compiled instead.
    #[test]
    fn a_recorder_with_different_input_and_output_widths_is_refused_at_compile_time() {
        let mut session = fixture();
        let mut recorder = session
            .nodes
            .iter()
            .find(|node| node.id.as_str() == "voice-eq")
            .unwrap()
            .clone();
        recorder.id = EntityId::new("rec");
        recorder.name = "rec".into();
        recorder.kind = NodeKind::Recorder;
        for port in &mut recorder.ports {
            if port.direction == PortDirection::Output {
                port.channels = 1;
            }
        }
        session.nodes.push(recorder);
        let edge = |from: &str, to: &str, matrix: Vec<f32>| Edge {
            id: EntityId::new(format!("{from}-{to}-wide")),
            source_node: EntityId::new(from),
            source_port: "out".into(),
            destination_node: EntityId::new(to),
            destination_port: "in".into(),
            matrix,
            enabled: true,
        };
        session
            .edges
            .retain(|e| e.id.as_str() != "voice-meter-monitor-mix");
        session
            .edges
            .retain(|e| e.id.as_str() != "voice-gate-voice-meter");
        session
            .edges
            .push(edge("voice-gate", "rec", vec![1.0, 0.0, 0.0, 1.0]));
        session
            .edges
            .push(edge("rec", "monitor-mix", vec![1.0, 1.0]));
        let result = compile_native_paths_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(5),
            &Default::default(),
            &Default::default(),
        );
        assert!(
            matches!(result, Err(GraphCompileError::UnsupportedPath(_))),
            "{:?}",
            result.map(|_| ())
        );
    }

    #[test]
    fn connected_mixers_flags_silence_only_authored_contributions() {
        for disabled in [false, true] {
            let mut session = fixture();
            let mixer = session
                .nodes
                .iter_mut()
                .find(|node| node.id.as_str() == "game-mix")
                .unwrap();
            mixer.enabled = !disabled;
            mixer.bypass = !disabled;
            let set = compile_fixture(&session);
            let output = run(&set.paths[0]);
            assert_eq!(output["game-output"], 0.0);
            assert!((output["voice-output"] - 0.1).abs() < 1e-6);
            assert!((output["monitor"] - 0.1).abs() < 1e-6);
        }
        let mut session = fixture();
        session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "mic")
            .unwrap()
            .enabled = false;
        let set = compile_fixture(&session);
        assert_eq!(set.input_node_ids().len(), 2);
        let output = run(&set.paths[0]);
        assert!((output["monitor"] - 0.5).abs() < 1e-6);
        assert!(!output.contains_key("voice-output"));
    }

    #[test]
    fn connected_mixers_clear_busy_cache_without_replaying_previous_microphone_audio() {
        let set = compile_fixture(&fixture());
        let graph = &set.paths[0];
        assert!(run(graph)["voice-output"] > 0.0);
        let chain = graph
            .output_chains
            .iter()
            .find(|chain| {
                chain
                    .graph
                    .meter_snapshot_for_node(&EntityId::new("voice-gate"))
                    .is_some()
            })
            .unwrap();
        chain
            .block
            .try_with(|_| {
                let output = run(graph);
                assert_eq!(output["voice-output"], 0.0);
                assert!((output["game-output"] - 0.5).abs() < 1e-6);
                assert!((output["monitor"] - 0.5).abs() < 1e-6);
            })
            .unwrap();
    }

    #[test]
    fn connected_mixers_keep_prepared_identity_for_live_parameter_edits() {
        let mut session = fixture();
        let set = compile_fixture(&session);
        let mut runtime =
            RealtimeMixerFanout::from_paths(set, 4, &[1, 2, 2], PROCESSING_QUANTUM_FRAMES).unwrap();
        session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "game-mix")
            .unwrap()
            .parameters
            .insert("inputVolume:game-eq".into(), serde_json::json!(30));
        runtime.replace_paths(compile_fixture(&session)).unwrap();
        runtime.set_privacy_muted(true);
        assert_eq!(
            run(&runtime.paths[0].graph).values().copied().sum::<f32>(),
            0.0
        );
        runtime.set_privacy_muted(false);
        assert!((run(&runtime.paths[0].graph)["monitor"] - 0.46).abs() < 1e-6);
    }

    #[test]
    fn connected_mixers_generator_transport_remains_discoverable() {
        let mut session = fixture();
        let source = session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "discord")
            .unwrap();
        source.kind = NodeKind::TestSignal;
        source.parameters = Default::default();
        let set = compile_fixture(&session);
        let graph = &set.paths[0];
        let signal = graph
            .test_signal_source_for_node(&EntityId::new("discord"))
            .unwrap();
        assert!(!signal.is_playing());
        signal.play();
        assert!(signal.is_playing());
        let output = run(graph);
        assert!((output["monitor"] - output["game-output"] - 0.1).abs() < 1e-6);
    }

    /// A Duck keyed on a generator follows the level published for it. Only
    /// the generator's own stage may publish it, once per quantum; the
    /// pacing input's meter publishing too made that level alternate
    /// between the sound and the silent packets (2026-10-31 review).
    #[test]
    fn a_generator_publishes_its_duck_level_once_per_quantum() {
        let connected = fixture();
        let mut single = fixture();
        let kept = ["game", "discord", "game-mix", "game-output"];
        single.nodes.retain(|node| kept.contains(&node.id.as_str()));
        single.edges.retain(|edge| {
            kept.contains(&edge.source_node.as_str())
                && kept.contains(&edge.destination_node.as_str())
        });
        let mut game = single.edges[0].clone();
        game.id = EntityId::new("game-game-mix");
        game.source_node = EntityId::new("game");
        single.edges.push(game);
        for (label, mut session) in [("connected", connected), ("single", single)] {
            session.id = EntityId::new(format!("duck-level-{label}"));
            let source = session
                .nodes
                .iter_mut()
                .find(|node| node.id.as_str() == "discord")
                .unwrap();
            source.kind = NodeKind::TestSignal;
            source.parameters = Default::default();
            let set = compile_fixture(&session);
            let graph = &set.paths[0];
            graph
                .test_signal_source_for_node(&EntityId::new("discord"))
                .unwrap()
                .play();
            let level = node_level_for(session.id.as_str(), "discord");
            let (_, before) = level.read();
            for _ in 0..4 {
                run(graph);
            }
            let (value, after) = level.read();
            assert_eq!(after - before, 4, "{label}: one publication per quantum");
            assert!(
                value > 0.01,
                "{label}: published the silent input ({value})"
            );
        }
    }

    #[test]
    fn connected_mixers_accept_a_soundboard_source() {
        let mut session = fixture();
        let source = session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "discord")
            .unwrap();
        source.kind = NodeKind::Soundboard;
        source.parameters = serde_json::json!({"slot1MediaId": "media-1"})
            .as_object()
            .unwrap()
            .clone();
        let audio = Arc::new(DecodedAudio {
            channels: 2,
            sample_rate_hz: 48_000,
            samples: vec![0.25; 2 * 4_800].into(),
        });
        let set = compile_native_paths_with_plugins_and_audio(
            &session,
            RuntimeGeneration::new(5),
            &Default::default(),
            &std::collections::HashMap::from([("media-1".to_owned(), audio)]),
        )
        .unwrap();
        let board = set.paths[0]
            .soundboard_for_node(&EntityId::new("discord"))
            .expect("the board is reachable for triggering");
        assert!(board.slot_loaded(0));
        assert!(board.trigger(0));
        let graph = &set.paths[0];
        let inputs = graph
            .input_node_ids()
            .iter()
            .map(|id| {
                AudioBlock::new(
                    if id.as_str() == "mic" { 1 } else { 2 },
                    PROCESSING_QUANTUM_FRAMES,
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        let mut mixed = AudioBlock::new(graph.mixer_channels(), PROCESSING_QUANTUM_FRAMES).unwrap();
        let mut outputs = graph
            .output_node_ids()
            .iter()
            .map(|_| AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap())
            .collect::<Vec<_>>();
        graph
            .process(
                &inputs,
                &mut mixed,
                &mut outputs.iter_mut().collect::<Vec<_>>(),
            )
            .unwrap();
        assert!(
            outputs.iter().any(|block| block
                .channel(0)
                .unwrap()
                .iter()
                .any(|sample| sample.abs() > 0.01)),
            "a triggered Soundboard must reach an authored output"
        );
        assert!(
            graph
                .meter_snapshot_for_node(&EntityId::new("discord"))
                .unwrap()
                .peak_abs
                > 0.01,
            "the Soundboard meter must show rendered audio, not silent pacing packets"
        );
    }

    /// A small stereo session: `(id, kind)` nodes, `(from, to)` connections
    /// (`"switch.b"` names a port) and `(id, enabled, bypass)` flags.
    fn small(
        nodes: &[(&str, NodeKind)],
        links: &[(&str, &str)],
        flags: &[(&str, bool, bool)],
    ) -> Session {
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 2,
        };
        let nodes = nodes
            .iter()
            .map(|(id, kind)| {
                let (inputs, outputs): (&[&str], &[&str]) = match kind {
                    NodeKind::PhysicalInput | NodeKind::ApplicationCapture => (&[], &["out"]),
                    NodeKind::PhysicalOutput | NodeKind::VirtualCaptureSink => (&["in"], &[]),
                    NodeKind::OutputSwitch => (&["in"], &["a", "b"]),
                    NodeKind::InputSwitch => (&["a", "b"], &["out"]),
                    _ => (&["in"], &["out"]),
                };
                let (enabled, bypass) = flags
                    .iter()
                    .find(|(flagged, _, _)| flagged == id)
                    .map_or((true, false), |(_, enabled, bypass)| (*enabled, *bypass));
                Node {
                    id: EntityId::new(*id),
                    name: (*id).into(),
                    kind: *kind,
                    type_version: 1,
                    enabled,
                    bypass,
                    parameters: Default::default(),
                    ports: inputs
                        .iter()
                        .map(|name| port(name, PortDirection::Input))
                        .chain(outputs.iter().map(|name| port(name, PortDirection::Output)))
                        .collect(),
                }
            })
            .collect();
        let edges = links
            .iter()
            .enumerate()
            .map(|(index, (from, to))| {
                let (source, source_port) = from.split_once('.').unwrap_or((from, "out"));
                let (destination, destination_port) = to.split_once('.').unwrap_or((to, "in"));
                Edge {
                    id: EntityId::new(format!("e{index}")),
                    source_node: EntityId::new(source),
                    source_port: source_port.into(),
                    destination_node: EntityId::new(destination),
                    destination_port: destination_port.into(),
                    matrix: vec![1.0, 0.0, 0.0, 1.0],
                    enabled: true,
                }
            })
            .collect();
        Session {
            id: EntityId::new("small"),
            name: "small".into(),
            schema_version: 1,
            revision: 1,
            nodes,
            edges,
        }
    }

    /// Gives every port of a node of `small` its own width.
    fn with_width(session: &mut Session, id: &str, channels: u8) {
        for port in &mut session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == id)
            .unwrap()
            .ports
        {
            port.channels = channels;
        }
    }

    /// Sets the matrix of the connection from `from` to `to`.
    fn with_matrix(session: &mut Session, from: &str, to: &str, matrix: &[f32]) {
        session
            .edges
            .iter_mut()
            .find(|edge| edge.source_node.as_str() == from && edge.destination_node.as_str() == to)
            .unwrap()
            .matrix = matrix.to_vec();
    }

    /// Compiles with the connected compiler for every path (what the product
    /// does after stage 4c) and runs one quantum with 0.5 on every input.
    fn play_small(session: &Session) -> Result<HashMap<String, f32>, GraphCompileError> {
        play_small_with(session, &HashMap::new())
    }

    fn play_small_with(
        session: &Session,
        plugins: &HashMap<EntityId, Arc<dyn RealtimePluginProcessor>>,
    ) -> Result<HashMap<String, f32>, GraphCompileError> {
        let set = compile_native_paths_choosing(
            session,
            RuntimeGeneration::new(5),
            plugins,
            &HashMap::new(),
            crate::alignment::DEFAULT_ALIGNMENT_RULE,
            &std::collections::HashSet::new(),
        )?;
        let mut levels = HashMap::new();
        for graph in set.paths() {
            let inputs = graph
                .input_node_ids
                .iter()
                .map(|id| {
                    let node = session.nodes.iter().find(|node| &node.id == id).unwrap();
                    let channels = node
                        .ports
                        .iter()
                        .find(|port| port.direction == PortDirection::Output)
                        .map_or(2, |port| usize::from(port.channels));
                    let mut block = AudioBlock::new(channels, PROCESSING_QUANTUM_FRAMES).unwrap();
                    for channel in 0..channels {
                        block.channel_mut(channel).unwrap().fill(0.5);
                    }
                    block
                })
                .collect::<Vec<_>>();
            let mut scratch = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
            let mut outputs = graph
                .output_node_ids
                .iter()
                .map(|id| {
                    let node = session.nodes.iter().find(|node| &node.id == id).unwrap();
                    let channels = node
                        .ports
                        .iter()
                        .find(|port| port.direction == PortDirection::Input)
                        .map_or(2, |port| usize::from(port.channels));
                    AudioBlock::new(channels, PROCESSING_QUANTUM_FRAMES).unwrap()
                })
                .collect::<Vec<_>>();
            graph
                .process(
                    &inputs,
                    &mut scratch,
                    &mut outputs.iter_mut().collect::<Vec<_>>(),
                )
                .unwrap();
            for (id, block) in graph.output_node_ids.iter().zip(&outputs) {
                levels.insert(id.as_str().to_owned(), block.channel(0).unwrap()[0]);
            }
        }
        Ok(levels)
    }

    // F18: every output off is silence (GRAPH-05), as it is with one Mixer.
    #[test]
    fn a_route_whose_outputs_are_all_off_plays_silence_not_a_refusal() {
        let session = small(
            &[
                ("mic", NodeKind::PhysicalInput),
                ("m1", NodeKind::Mixer),
                ("m2", NodeKind::Mixer),
                ("out", NodeKind::PhysicalOutput),
            ],
            &[("mic", "m1"), ("m1", "m2"), ("m2", "out")],
            &[("out", false, false)],
        );
        let levels = play_small(&session).expect("an off output is silence, not a refusal");
        assert!(levels.is_empty(), "{levels:?}");
        // The output on again plays the signal.
        let mut on = session;
        on.nodes.iter_mut().for_each(|node| node.enabled = true);
        assert_eq!(play_small(&on).unwrap()["out"], 0.5);
    }

    #[test]
    fn an_off_receiver_does_not_count_toward_the_output_limit() {
        let outputs = [
            "out-1", "out-2", "out-3", "out-4", "out-5", "out-6", "out-7", "out-8",
        ];
        let nodes: Vec<_> = std::iter::once(("mic", NodeKind::PhysicalInput))
            .chain(outputs.map(|id| (id, NodeKind::PhysicalOutput)))
            .chain([("unused-recorder", NodeKind::Recorder)])
            .collect();
        let edges: Vec<_> = outputs
            .map(|id| ("mic", id))
            .into_iter()
            .chain([("mic", "unused-recorder")])
            .collect();
        let mut session = small(&nodes, &edges, &[("unused-recorder", false, false)]);
        let levels = play_small(&session).expect("an off receiver takes no output slot");
        assert_eq!(levels.len(), outputs.len());
        session.nodes.last_mut().unwrap().enabled = true;
        assert!(play_small(&session).is_err());
    }

    // F21: an unfed Mixer, Recorder or tool has nothing to say; with nothing
    // else in the session the route is compiled as written and is silent.
    #[test]
    fn an_unfed_mixer_recorder_or_tool_root_plays_silence_not_a_refusal() {
        for kind in [
            NodeKind::Mixer,
            NodeKind::InputSwitch,
            NodeKind::Recorder,
            NodeKind::Gain,
            NodeKind::Meter,
            NodeKind::OutputSwitch,
        ] {
            let from = if kind == NodeKind::OutputSwitch {
                "root.a"
            } else {
                "root"
            };
            let session = small(
                &[("root", kind), ("out", NodeKind::PhysicalOutput)],
                &[(from, "out")],
                &[],
            );
            let levels = play_small(&session)
                .unwrap_or_else(|error| panic!("an unfed {kind:?} root is refused: {error:?}"));
            assert!(
                levels.values().all(|level| *level == 0.0),
                "{kind:?}: {levels:?}"
            );
        }
    }

    // F38: an Output Switch with nothing after it ends a feed; it must not stop
    // the route that has a live output.
    #[test]
    fn an_output_switch_with_nothing_after_it_does_not_stop_the_route() {
        for (enabled, bypass) in [(true, false), (false, false), (true, true)] {
            let session = small(
                &[
                    ("mic", NodeKind::PhysicalInput),
                    ("rec", NodeKind::Recorder),
                    ("switch", NodeKind::OutputSwitch),
                    ("out", NodeKind::PhysicalOutput),
                ],
                &[("mic", "rec"), ("rec", "switch"), ("mic", "out")],
                &[("switch", enabled, bypass)],
            );
            let levels = play_small(&session).unwrap_or_else(|error| {
                panic!("switch on={enabled} bypass={bypass} refuses the route: {error:?}")
            });
            assert_eq!(levels["out"], 0.5);
        }
    }

    // A Meter saved by an older version has no output port. It is a leaf that
    // reads, so it hangs off a route that plays like any unused tool.
    #[test]
    fn a_meter_saved_without_an_output_port_hangs_off_a_route_that_plays() {
        let mut session = small(
            &[
                ("mic", NodeKind::PhysicalInput),
                ("meter", NodeKind::Meter),
                ("out", NodeKind::PhysicalOutput),
            ],
            &[("mic", "out"), ("mic", "meter")],
            &[],
        );
        session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "meter")
            .unwrap()
            .ports
            .retain(|port| port.direction == PortDirection::Input);
        let levels = play_small(&session)
            .unwrap_or_else(|error| panic!("a legacy Meter refuses the route: {error:?}"));
        assert_eq!(levels["out"], 0.5);
    }

    // Q1: an Input Switch that is off or bypassed passes its selected side dry
    // (one source, not the sum of both, not silence).
    #[test]
    fn an_off_or_bypassed_input_switch_passes_its_selected_side() {
        for (enabled, bypass) in [(true, false), (false, false), (true, true), (false, true)] {
            for selected in ["a", "b"] {
                let mut session = small(
                    &[
                        ("m1", NodeKind::PhysicalInput),
                        ("m2", NodeKind::PhysicalInput),
                        ("sw", NodeKind::InputSwitch),
                        ("out", NodeKind::PhysicalOutput),
                    ],
                    &[("m1", "sw.a"), ("m2", "sw.b"), ("sw", "out")],
                    &[("sw", enabled, bypass)],
                );
                session
                    .nodes
                    .iter_mut()
                    .find(|node| node.id.as_str() == "sw")
                    .unwrap()
                    .parameters
                    .insert("selected".into(), selected.into());
                let levels = play_small(&session).unwrap();
                assert!(
                    (levels["out"] - 0.5).abs() < 1e-3,
                    "on={enabled} bypass={bypass} {selected}: {levels:?}"
                );
            }
        }
    }

    // Q1: an Output Switch that is off or bypassed sends the audio to its
    // selected side only, and nowhere else.
    #[test]
    fn an_off_or_bypassed_output_switch_passes_its_selected_side() {
        for (enabled, bypass) in [(true, false), (false, false), (true, true), (false, true)] {
            for selected in ["a", "b"] {
                let mut session = small(
                    &[
                        ("mic", NodeKind::PhysicalInput),
                        ("sw", NodeKind::OutputSwitch),
                        ("oa", NodeKind::PhysicalOutput),
                        ("ob", NodeKind::PhysicalOutput),
                    ],
                    &[("mic", "sw"), ("sw.a", "oa"), ("sw.b", "ob")],
                    &[("sw", enabled, bypass)],
                );
                session
                    .nodes
                    .iter_mut()
                    .find(|node| node.id.as_str() == "sw")
                    .unwrap()
                    .parameters
                    .insert("selected".into(), selected.into());
                let levels = play_small(&session).unwrap();
                let (heard, silent) = if selected == "a" {
                    ("oa", "ob")
                } else {
                    ("ob", "oa")
                };
                assert_eq!(
                    levels[heard], 0.5,
                    "on={enabled} bypass={bypass} {selected}"
                );
                assert_eq!(
                    levels[silent], 0.0,
                    "on={enabled} bypass={bypass} {selected}"
                );
            }
        }
    }

    #[derive(Debug)]
    struct PassThrough;
    impl RealtimePluginProcessor for PassThrough {
        fn process(&self, _block: &mut AudioBlock) {}
    }

    fn plugin_node(
        session: &mut Session,
        id: &str,
    ) -> HashMap<EntityId, Arc<dyn RealtimePluginProcessor>> {
        let node = session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == id)
            .unwrap();
        node.parameters = serde_json::from_value(serde_json::json!({
            "path": "fixture.dll", "format": "vst2", "fingerprint": "a".repeat(64)
        }))
        .unwrap();
        [(
            EntityId::new(id),
            Arc::new(PassThrough) as Arc<dyn RealtimePluginProcessor>,
        )]
        .into_iter()
        .collect()
    }

    // The +6 dB case: stereo plugin, mono Gain, stereo Mixer, stereo Gain, mono
    // plugin. The width harmonising of the preparation resized the Mixer and
    // kept a mono-to-stereo [1, 1] as a stereo-to-mono sum (0.4 for 0.2). Each
    // node now works at the width of its own ports with the matrix its own
    // connection carries (Q5: mono is 0.5 L + 0.5 R).
    #[test]
    fn a_mono_gain_a_stereo_mixer_and_plugins_of_both_widths_keep_the_level() {
        let mut session = small(
            &[
                ("mic", NodeKind::PhysicalInput),
                ("p1", NodeKind::Plugin),
                ("g1", NodeKind::Gain),
                ("mix", NodeKind::Mixer),
                ("g2", NodeKind::Gain),
                ("p2", NodeKind::Plugin),
                ("out", NodeKind::PhysicalOutput),
            ],
            &[
                ("mic", "p1"),
                ("p1", "g1"),
                ("g1", "mix"),
                ("mix", "g2"),
                ("g2", "p2"),
                ("p2", "out"),
            ],
            &[],
        );
        for id in ["g1", "p2"] {
            with_width(&mut session, id, 1);
        }
        with_matrix(&mut session, "p1", "g1", &[0.5, 0.5]);
        with_matrix(&mut session, "g1", "mix", &[1.0, 1.0]);
        with_matrix(&mut session, "g2", "p2", &[0.5, 0.5]);
        with_matrix(&mut session, "p2", "out", &[1.0, 1.0]);
        let mut plugins = plugin_node(&mut session, "p1");
        plugins.extend(plugin_node(&mut session, "p2"));
        let levels = play_small_with(&session, &plugins).unwrap();
        assert!((levels["out"] - 0.5).abs() < 1e-6, "{levels:?}");
    }

    // Step 5 of 4c (Q6): the all-0.5 matrix that removing a mono Mixer composes
    // into a connection between two stereo nodes keeps the sound the single-path
    // compiler gave it: it folds to mono on the connection from a source into
    // a tool, and plays stereo through behind a tool or a Mixer. Any other
    // matrix into a tool is applied wherever it is.
    #[test]
    fn the_composed_fold_keeps_its_sound_and_other_matrices_apply() {
        use NodeKind::{Gain, Mixer, PhysicalInput as Mic, PhysicalOutput as Out};
        // (nodes, links, the connection that carries the matrix)
        type Shape<'a> = (
            &'a [(&'a str, NodeKind)],
            &'a [(&'a str, &'a str)],
            (&'a str, &'a str),
        );
        let shapes: [Shape; 3] = [
            (
                &[("mic", Mic), ("t1", Gain), ("out", Out)],
                &[("mic", "t1"), ("t1", "out")],
                ("mic", "t1"),
            ),
            (
                &[("mic", Mic), ("t1", Gain), ("t2", Gain), ("out", Out)],
                &[("mic", "t1"), ("t1", "t2"), ("t2", "out")],
                ("t1", "t2"),
            ),
            (
                &[("mic", Mic), ("mix", Mixer), ("t1", Gain), ("out", Out)],
                &[("mic", "mix"), ("mix", "t1"), ("t1", "out")],
                ("mix", "t1"),
            ),
        ];
        for (shape, (nodes, links, (from, to))) in shapes.into_iter().enumerate() {
            let behind = shape > 0;
            for (matrix, folded, other) in [
                ([0.5, 0.5, 0.5, 0.5], [0.6, 0.6], false),
                ([1.0, 0.0, 1.0, 0.0], [0.8, 0.8], true),
                ([0.5, 0.5, 0.0, 0.0], [0.6, 0.0], true),
                ([0.0; 4], [0.0, 0.0], true),
            ] {
                let mut session = small(nodes, links, &[]);
                with_matrix(&mut session, from, to, &matrix);
                let set = compile_native_paths_choosing(
                    &session,
                    RuntimeGeneration::new(5),
                    &HashMap::new(),
                    &HashMap::new(),
                    crate::alignment::DEFAULT_ALIGNMENT_RULE,
                    &std::collections::HashSet::new(),
                )
                .unwrap();
                let mut input = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
                input.channel_mut(0).unwrap().fill(0.8);
                input.channel_mut(1).unwrap().fill(0.4);
                let mut scratch = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
                let mut output = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
                set.paths()[0]
                    .process(&[input], &mut scratch, &mut [&mut output])
                    .unwrap();
                // The composed fold is the identity behind a tool or a Mixer.
                let expected = if behind && !other { [0.8, 0.4] } else { folded };
                for (channel, want) in expected.iter().enumerate() {
                    assert!(
                        (output.channel(channel).unwrap()[0] - want).abs() < 1e-6,
                        "shape {shape} {matrix:?} channel {channel}: {}",
                        output.channel(channel).unwrap()[0]
                    );
                }
            }
        }
    }

    // F4: a second output taken between two plugins. The run of plugins is
    // split at the tap: the tap hears the first plugin only, the end of the
    // run hears both, and each plugin runs once per quantum.
    #[test]
    fn an_output_taken_between_two_plugins_splits_the_run() {
        #[derive(Debug)]
        struct Double(std::sync::atomic::AtomicU32);
        impl RealtimePluginProcessor for Double {
            fn process(&self, block: &mut AudioBlock) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                for channel in 0..block.channels() {
                    for value in block.channel_mut(channel).unwrap() {
                        *value *= 2.0;
                    }
                }
            }
        }
        let mut session = small(
            &[
                ("mic", NodeKind::PhysicalInput),
                ("p1", NodeKind::Plugin),
                ("p2", NodeKind::Plugin),
                ("out", NodeKind::PhysicalOutput),
                ("tap", NodeKind::PhysicalOutput),
            ],
            &[("mic", "p1"), ("p1", "p2"), ("p2", "out"), ("p1", "tap")],
            &[],
        );
        let mut plugins = plugin_node(&mut session, "p1");
        plugins.extend(plugin_node(&mut session, "p2"));
        let second = Arc::new(Double(Default::default()));
        plugins.insert(EntityId::new("p2"), second.clone());
        let levels = play_small_with(&session, &plugins).unwrap();
        assert!((levels["tap"] - 0.5).abs() < 1e-6, "{levels:?}");
        assert!((levels["out"] - 1.0).abs() < 1e-6, "{levels:?}");
        assert_eq!(second.0.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    // F37: two plugin cards of different widths in one run of tools.
    #[test]
    fn plugin_cards_of_two_widths_in_one_run_play() {
        let mut session = small(
            &[
                ("mic", NodeKind::PhysicalInput),
                ("p1", NodeKind::Plugin),
                ("p2", NodeKind::Plugin),
                ("out", NodeKind::PhysicalOutput),
            ],
            &[("mic", "p1"), ("p1", "p2"), ("p2", "out")],
            &[],
        );
        with_width(&mut session, "p2", 1);
        with_matrix(&mut session, "p1", "p2", &[0.5, 0.5]);
        with_matrix(&mut session, "p2", "out", &[1.0, 1.0]);
        let mut plugins = plugin_node(&mut session, "p1");
        plugins.extend(plugin_node(&mut session, "p2"));
        let levels = play_small_with(&session, &plugins).unwrap();
        assert!((levels["out"] - 0.5).abs() < 1e-6, "{levels:?}");
    }

    #[test]
    #[ignore = "explicit private session JSON; compile only, never opens devices"]
    fn saved_connected_session_compiles_without_changing_user_data() {
        let path =
            std::env::var_os("AUDIOROUTER_COMPILE_SESSION_JSON").expect("explicit session copy");
        let session: Session = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let set = compile_fixture(&session);
        assert_eq!(set.input_node_ids().len(), 3);
        assert_eq!(set.output_node_ids().len(), 3);
        assert_eq!(set.path_count(), 1);
        eprintln!(
            "Saved revision {} compiled: 3 exact sources, 3 destinations, 1 component",
            session.revision
        );
    }
}
