//! An input that is off, bypassed, removed, or no longer reaches an output in
//! the saved graph is silent on every running route from the save onward,
//! whatever happens to the live graph update (configuration review, WP1).
//!
//! Compiling that silence into the graph is not enough: a save that cannot be
//! applied live leaves the old graph playing, a hold-to-compare restore
//! republishes an older graph, and a compiler step can rebuild a connection the
//! control plane zeroed. So the silence is a separate gate where the source's
//! audio enters the running worker, and it is DERIVED, never recorded: for every
//! worker the mutes are a pure function of the saved session, the sources that
//! worker carries, and (for the cable route's single latch) the user's privacy
//! mute. Nothing remembers what played, so nothing can go stale.
//!
//! | Worker | Gate | Carries |
//! | --- | --- | --- |
//! | multi-input | one mute per input (`RealtimeMixerFanout`) | its inputs |
//! | endpoint, secondary, process loopback, render-source, duplex | one mute per source of the published graph (`RuntimeProcessor::set_muted_sources`) | the capture and the generator of that graph |
//! | cable route | the route's own latch | its one Cable input, recorded when it opens |
//!
//! The user's privacy mute stays a separate, user-visible state
//! (`self.privacy_muted`); the cable route shares one latch with it, and the
//! other workers keep them apart.

use super::*;
use audiorouter_domain::NodeKind;
use std::collections::HashSet;

/// What a node does to audio passing through it, for the reachability walk.
/// Exhaustive on purpose: a new `NodeKind` must be classified here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Role {
    /// Produces audio.
    Source,
    /// Where audio is heard or recorded. Off or bypassed, it takes nothing.
    Sink,
    /// Records what passes through it. Off or bypassed it still passes its
    /// input on, so the walk goes on behind it.
    Recorder,
    /// A Mixer. Off or bypassed, every compiler makes it pass nothing.
    Gate,
    /// A tool or a switch. Off or bypassed it still passes audio (a defined dry
    /// bypass), or mutes it, and for a switch that depends on the compiler: the
    /// compiled graph decides, not this walk. Calling a played source silent
    /// would leave a working microphone dead (`reach_tests`).
    Pass,
}

fn role(kind: NodeKind) -> Role {
    match kind {
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::NetworkReceive
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument => Role::Source,
        NodeKind::PhysicalOutput | NodeKind::VirtualCaptureSink | NodeKind::NetworkSend => {
            Role::Sink
        }
        NodeKind::Recorder => Role::Recorder,
        NodeKind::Mixer => Role::Gate,
        NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::Gain
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::GraphicEq
        | NodeKind::Pitch
        | NodeKind::Plugin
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
        | NodeKind::FunVoiceChanger => Role::Pass,
    }
}

/// Whether `id` can deliver nothing in `session`: it is not there, it is off or
/// bypassed, or no enabled connection path leads from it to an output or a
/// recording sink that is on. A path runs through tools (a sidechain
/// connection is a connection like any other), and stops at a Mixer or output
/// that is off or bypassed.
///
/// Not covered, on purpose: an input that still reaches one output but no longer
/// reaches another (a partial disconnect) is audible, and the compiled graph
/// decides what it plays; an Input Switch's unselected side; and an input used
/// only as a Duck's `keyNodeId`, which has no connection and which the
/// compilers do not open at all (`drop_keys_of_pruned_nodes`), so it is silent
/// here as well.
pub(crate) fn input_is_silent(session: &Session, id: &EntityId) -> bool {
    let Some(start) = session.nodes.iter().find(|node| node.id == *id) else {
        return true;
    };
    if !start.enabled || start.bypass {
        return true;
    }
    let mut seen: HashSet<&EntityId> = HashSet::from([&start.id]);
    let mut pending = vec![&start.id];
    while let Some(current) = pending.pop() {
        for edge in session
            .edges
            .iter()
            .filter(|edge| edge.enabled && edge.source_node == *current)
        {
            let Some(next) = session
                .nodes
                .iter()
                .find(|node| node.id == edge.destination_node)
            else {
                continue;
            };
            let active = next.enabled && !next.bypass;
            match role(next.kind) {
                Role::Sink | Role::Recorder if active => return false,
                Role::Sink | Role::Source => {}
                Role::Gate if !active => {}
                Role::Gate | Role::Recorder | Role::Pass => {
                    if seen.insert(&next.id) {
                        pending.push(&next.id);
                    }
                }
            }
        }
    }
    true
}

/// The sources of `session` that are silent in it, by ID.
pub(crate) fn silent_sources(session: &Session) -> Vec<EntityId> {
    session
        .nodes
        .iter()
        .filter(|node| role(node.kind) == Role::Source)
        .filter(|node| input_is_silent(session, &node.id))
        .map(|node| node.id.clone())
        .collect()
}

/// The worker slots that carry one source at a time and are muted per source or
/// as a whole (the multi-input worker has its own per-input gates).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Slot {
    Endpoint,
    EndpointSecondary,
    RenderSource,
    Duplex,
    Cable,
}

/// What a slot's gates should be.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Wanted {
    /// Exactly these sources muted, by node ID, and every other source open.
    Sources(Vec<EntityId>),
    /// The whole worker, for a worker that has one latch (the cable route).
    Whole(bool),
}

/// The pure rule: what slot `slot` should be muted by, given the saved session
/// of the session it plays (`None` when that session is gone), the sources the
/// worker carries, and the user's privacy mute.
///
/// A processor-backed slot mutes every source it carries that the saved graph
/// silences, plus every silent source of the saved graph (a source added or
/// edited since the worker's graph was built is born muted). The cable route
/// has one latch, and shares it with the user's privacy mute.
pub(crate) fn wanted_mutes(
    slot: Slot,
    saved: Option<&Session>,
    carried: &[EntityId],
    user_mute: bool,
) -> Wanted {
    let silent = |id: &EntityId| saved.is_none_or(|saved| input_is_silent(saved, id));
    match slot {
        Slot::Cable => Wanted::Whole(user_mute || carried.iter().any(silent)),
        Slot::Endpoint | Slot::EndpointSecondary | Slot::RenderSource | Slot::Duplex => {
            let mut muted: Vec<EntityId> = saved.map(silent_sources).unwrap_or_default();
            for id in carried {
                if silent(id) && !muted.contains(id) {
                    muted.push(id.clone());
                }
            }
            muted.sort_by(|a, b| a.as_str().cmp(b.as_str()));
            Wanted::Sources(muted)
        }
    }
}

/// "A", "A and B", "A, B and C".
pub(crate) fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [only] => format!("\"{only}\""),
        [first @ .., last] => format!(
            "{} and \"{last}\"",
            first
                .iter()
                .map(|name| format!("\"{name}\""))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// "is" for one name, "are" for several.
fn is_or_are(count: usize) -> &'static str {
    if count == 1 {
        "is"
    } else {
        "are"
    }
}

/// What the commit tells the user when the old graph keeps playing. The
/// silence of an input needs no alarm; what the user can act on is that the
/// other changes wait, and how to apply them. `held` names the inputs of the
/// saved graph that Play refuses (bypassed, or the only input and off).
pub(crate) fn kept_graph_message(silenced: &[String], held: &[String]) -> Option<String> {
    let now_silent = if silenced.is_empty() {
        String::new()
    } else {
        format!(
            " {} {} silent now.",
            join_names(silenced),
            is_or_are(silenced.len())
        )
    };
    if !held.is_empty() {
        // Stop and Play would refuse these, so they cannot apply the rest.
        let them = if held.len() == 1 { "it" } else { "them" };
        Some(format!(
            "Some changes wait.{now_silent} Play will not start with {} off or bypassed. Turn {them} back on or remove {them} to apply the rest.",
            join_names(held)
        ))
    } else if silenced.is_empty() {
        None
    } else {
        Some(format!("Some changes wait for Stop and Play.{now_silent}"))
    }
}

/// Add the kept-graph message to a reason the commit already has (a plugin that
/// would not load) and never replace it.
pub(crate) fn add_to_warning(existing: Option<String>, kept: Option<String>) -> Option<String> {
    match (existing, kept) {
        (Some(existing), Some(kept)) => Some(format!("{existing} {kept}")),
        (existing, kept) => existing.or(kept),
    }
}

/// One worker slot of a running control plane: the session it plays and the
/// processors (or the cable latch) that carry its sources.
struct SlotView<'a> {
    slot: Slot,
    session: &'a EntityId,
    processors: Vec<&'a audiorouter_engine::RuntimeProcessor>,
    cable_source: Option<&'a EntityId>,
}

impl ControlPlane {
    /// Every one-source worker that is attached, with what it carries.
    fn single_worker_slots(&self) -> Vec<SlotView<'_>> {
        let mut slots = Vec::new();
        if let (Some(worker), Some(session)) = (
            self.native_endpoint_worker.as_ref(),
            self.native_endpoint_session.as_ref(),
        ) {
            slots.push(SlotView {
                slot: Slot::Endpoint,
                session,
                processors: vec![worker.bridge().scheduler().processor()],
                cable_source: None,
            });
        }
        if let (Some(worker), Some(session)) = (
            self.native_endpoint_worker_secondary.as_ref(),
            self.native_endpoint_session_secondary.as_ref(),
        ) {
            slots.push(SlotView {
                slot: Slot::EndpointSecondary,
                session,
                processors: vec![worker.bridge().scheduler().processor()],
                cable_source: None,
            });
        }
        #[cfg(test)]
        for (slot, session, processor) in &self.test_single_workers {
            slots.push(SlotView {
                slot: *slot,
                session,
                processors: vec![processor.as_ref()],
                cable_source: None,
            });
        }
        #[cfg(windows)]
        {
            if let (Some(worker), Some(session)) = (
                self.native_render_source_worker.as_ref(),
                self.native_render_source_worker_session.as_ref(),
            ) {
                slots.push(SlotView {
                    slot: Slot::RenderSource,
                    session,
                    processors: vec![worker.bridge().scheduler().processor()],
                    cable_source: None,
                });
            }
            if let (Some(worker), Some(session)) = (
                self.native_duplex_worker.as_ref(),
                self.native_duplex_worker_session.as_ref(),
            ) {
                slots.push(SlotView {
                    slot: Slot::Duplex,
                    session,
                    processors: vec![
                        worker.input().bridge().scheduler().processor(),
                        worker.output().endpoint().bridge().scheduler().processor(),
                    ],
                    cable_source: None,
                });
            }
            if let Some((session, source)) = self.cable_route_source() {
                slots.push(SlotView {
                    slot: Slot::Cable,
                    session,
                    processors: Vec::new(),
                    cable_source: Some(source),
                });
            }
        }
        slots
    }

    /// Every source `session_id`'s workers carry: the multi-input worker's
    /// inputs and each one-source worker's published graph.
    pub(crate) fn carried_sources(&self, session_id: &EntityId) -> Vec<EntityId> {
        let mut carried: Vec<EntityId> = Vec::new();
        #[cfg(windows)]
        if self.native_multi_input_worker_session.as_ref() == Some(session_id) {
            if let Some(worker) = self.native_multi_input_worker.as_ref() {
                carried.extend(worker.input_node_ids());
            }
        }
        for slot in self
            .single_worker_slots()
            .into_iter()
            .filter(|slot| slot.session == session_id)
        {
            carried.extend(slot.cable_source.cloned());
            for processor in &slot.processors {
                carried.extend(processor.source_nodes());
            }
        }
        carried
    }

    /// The commit warning for a refused save that left the old graph playing.
    /// `None` when nothing plays that the user could act on. `before` is the
    /// session as it was before the save, to name a source the save deleted.
    pub(crate) fn kept_graph_warning(
        &self,
        session_id: &EntityId,
        before: Option<&Session>,
    ) -> Option<String> {
        if !self.native_worker_attached_to(session_id) {
            return None;
        }
        let saved = self.store.session(session_id);
        let name_of = |id: &EntityId| {
            [saved, before]
                .into_iter()
                .flatten()
                .find_map(|session| session.nodes.iter().find(|node| node.id == *id))
                .map_or_else(|| id.as_str().to_owned(), |node| node.name.clone())
        };
        let mut seen = HashSet::new();
        let mut names: Vec<String> = self
            .carried_sources(session_id)
            .into_iter()
            .filter(|id| seen.insert(id.clone()))
            .filter(|id| saved.is_none_or(|saved| input_is_silent(saved, id)))
            .map(|id| name_of(&id))
            .collect();
        names.sort();
        kept_graph_message(&names, &self.inactive_inputs_held(session_id))
    }

    /// Put every one-source worker into the state the saved graph gives it.
    /// `additive` only adds mutes (call it before a publish, so a source the
    /// save turns on is not opened ahead of the graph that plays it); without
    /// it the gates are exactly the wanted set (after the outcome is known, at
    /// attach and at Start).
    pub(crate) fn apply_single_worker_mutes(&self, additive: bool) {
        self.apply_single_worker_mutes_with(additive, None);
    }

    /// [`Self::apply_single_worker_mutes`], judging one session by `basis`
    /// (a draft being previewed) instead of its saved graph.
    pub(crate) fn apply_single_worker_mutes_with(
        &self,
        additive: bool,
        basis: Option<(&EntityId, &Session)>,
    ) {
        for view in self.single_worker_slots() {
            let saved = basis
                .filter(|(id, _)| *id == view.session)
                .map(|(_, session)| session)
                .or_else(|| self.store.session(view.session));
            if let Some(source) = view.cable_source {
                if let Wanted::Whole(muted) = wanted_mutes(
                    view.slot,
                    saved,
                    std::slice::from_ref(source),
                    self.privacy_muted,
                ) {
                    if muted || !additive {
                        self.set_cable_route_privacy_muted(muted);
                    }
                }
                continue;
            }
            for processor in view.processors {
                // The user's mute only; what the save silences is per source.
                processor.set_privacy_muted(self.privacy_muted);
                let Wanted::Sources(mut muted) =
                    wanted_mutes(view.slot, saved, &processor.source_nodes(), false)
                else {
                    continue;
                };
                if additive {
                    for id in processor.muted_sources() {
                        if !muted.contains(&id) {
                            muted.push(id);
                        }
                    }
                }
                processor.set_muted_sources(&muted);
            }
        }
    }

    /// The inputs of the multi-input worker of `session_id` that the saved
    /// graph silences. `None` when that session has no such worker.
    #[cfg(windows)]
    fn silent_worker_inputs(&self, session_id: &EntityId) -> Option<HashSet<EntityId>> {
        self.silent_worker_inputs_for(session_id, self.store.session(session_id)?)
    }

    /// [`Self::silent_worker_inputs`] judged by `saved`.
    #[cfg(windows)]
    pub(crate) fn silent_worker_inputs_for(
        &self,
        session_id: &EntityId,
        saved: &Session,
    ) -> Option<HashSet<EntityId>> {
        if self.native_multi_input_worker_session.as_ref() != Some(session_id) {
            return None;
        }
        let worker = self.native_multi_input_worker.as_ref()?;
        Some(
            worker
                .input_node_ids()
                .into_iter()
                .filter(|id| input_is_silent(saved, id))
                .collect(),
        )
    }

    /// Mute what the saved graph silences on every worker of `session_id`, and
    /// leave every other gate as it is. Cheap and always safe: call it before
    /// publishing a graph, so there is no gap between the save and the silence.
    pub(crate) fn mute_silent_inputs(&mut self, session_id: &EntityId) {
        #[cfg(windows)]
        if let (Some(silent), Some(worker)) = (
            self.silent_worker_inputs(session_id),
            self.native_multi_input_worker.as_ref(),
        ) {
            for id in &silent {
                if worker.input_muted(id) == Some(false) {
                    worker.set_input_muted(id, true);
                }
            }
        }
        #[cfg(not(windows))]
        let _ = session_id;
        self.apply_single_worker_mutes(true);
    }

    /// Make every worker's gates exactly what the saved graph says: mute what
    /// it silences, open what it turns on. Call it after the publication
    /// outcome is known (so an open source never sounds before the graph that
    /// plays it), after a commit made while the route is stopped, whenever a
    /// worker attaches and when the session starts.
    pub(crate) fn sync_silent_inputs(&mut self, session_id: &EntityId) {
        self.sync_silent_inputs_for(session_id, None);
    }

    /// [`Self::sync_silent_inputs`], judging `session_id` by `basis` (a draft
    /// being previewed) instead of its saved graph.
    pub(crate) fn sync_silent_inputs_for(
        &mut self,
        session_id: &EntityId,
        basis: Option<&Session>,
    ) {
        #[cfg(windows)]
        if let (Some(silent), Some(worker)) = (
            match basis {
                Some(basis) => self.silent_worker_inputs_for(session_id, basis),
                None => self.silent_worker_inputs(session_id),
            },
            self.native_multi_input_worker.as_ref(),
        ) {
            worker.sync_input_mutes(&silent);
        }
        self.apply_single_worker_mutes_with(false, basis.map(|basis| (session_id, basis)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiorouter_domain::{Edge, Node, Port, PortDirection};

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    fn node(id: &str, kind: NodeKind, enabled: bool, bypass: bool) -> Node {
        let ports = match role(kind) {
            Role::Source => vec![Port {
                name: "out".into(),
                direction: PortDirection::Output,
                channels: 2,
            }],
            Role::Sink | Role::Recorder => vec![Port {
                name: "in".into(),
                direction: PortDirection::Input,
                channels: 2,
            }],
            Role::Gate | Role::Pass => vec![
                Port {
                    name: "in".into(),
                    direction: PortDirection::Input,
                    channels: 2,
                },
                Port {
                    name: "out".into(),
                    direction: PortDirection::Output,
                    channels: 2,
                },
            ],
        };
        Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled,
            bypass,
            parameters: Default::default(),
            ports,
        }
    }

    fn input(id: &str, enabled: bool, bypass: bool) -> Node {
        node(id, NodeKind::PhysicalInput, enabled, bypass)
    }

    fn output(id: &str) -> Node {
        node(id, NodeKind::PhysicalOutput, true, false)
    }

    fn connect(session: &mut Session, edges: &[(&str, &str, bool)]) {
        session
            .edges
            .extend(edges.iter().map(|(from, to, enabled)| Edge {
                id: EntityId::new(format!("{from}->{to}")),
                source_node: EntityId::new(*from),
                source_port: "out".into(),
                destination_node: EntityId::new(*to),
                destination_port: "in".into(),
                matrix: vec![1.0, 0.0, 0.0, 1.0],
                enabled: *enabled,
            }));
    }

    fn session(nodes: Vec<Node>, edges: &[(&str, &str, bool)]) -> Session {
        let mut session = Session {
            id: EntityId::new("s"),
            name: "s".into(),
            schema_version: 1,
            revision: 0,
            nodes,
            edges: Vec::new(),
        };
        connect(&mut session, edges);
        session
    }

    fn id(name: &str) -> EntityId {
        EntityId::new(name)
    }

    #[test]
    fn an_input_is_silent_when_missing_off_bypassed_or_disconnected() {
        let session = session(
            vec![
                input("on", true, false),
                input("off", false, false),
                input("bypassed", true, true),
                input("loose", true, false),
                input("cut", true, false),
                output("out"),
            ],
            &[
                ("on", "out", true),
                ("off", "out", true),
                ("bypassed", "out", true),
                ("cut", "out", false),
            ],
        );
        let silent = |name: &str| input_is_silent(&session, &id(name));
        assert!(!silent("on"));
        assert!(silent("off"));
        assert!(silent("bypassed"));
        assert!(silent("loose"), "no connection leaves it");
        assert!(silent("cut"), "its only connection is disabled");
        assert!(silent("gone"), "not in the session at all");
    }

    /// Silence follows the connections downstream, not only the first one.
    #[test]
    fn an_input_is_silent_when_nothing_downstream_reaches_an_output() {
        let chain = |gain_to_mixer: bool, mixer_on: bool, out_on: bool| {
            let mixer = node("m1", NodeKind::Mixer, mixer_on, false);
            let mut out = output("out");
            out.enabled = out_on;
            session(
                vec![
                    input("mic", true, false),
                    node("gain", NodeKind::Gain, true, false),
                    mixer,
                    out,
                ],
                &[
                    ("mic", "gain", true),
                    ("gain", "m1", gain_to_mixer),
                    ("m1", "out", true),
                ],
            )
        };
        assert!(!input_is_silent(&chain(true, true, true), &id("mic")));
        assert!(
            input_is_silent(&chain(false, true, true), &id("mic")),
            "the connection from the Gain to the Mixer is off"
        );
        assert!(
            input_is_silent(&chain(true, false, true), &id("mic")),
            "the Mixer is off"
        );
        assert!(
            input_is_silent(&chain(true, true, false), &id("mic")),
            "the output is off"
        );
        // A removed connection is the same as a disabled one.
        let mut removed = chain(true, true, true);
        removed.edges.retain(|edge| edge.id.as_str() != "gain->m1");
        assert!(input_is_silent(&removed, &id("mic")));
        // A removed Gain takes its connections with it.
        let mut gone = chain(true, true, true);
        gone.nodes.retain(|node| node.id.as_str() != "gain");
        gone.edges.retain(|edge| {
            edge.source_node.as_str() != "gain" && edge.destination_node.as_str() != "gain"
        });
        assert!(input_is_silent(&gone, &id("mic")));
        // A bypassed output takes nothing either.
        let mut bypassed = chain(true, true, true);
        bypassed
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "out")
            .unwrap()
            .bypass = true;
        assert!(input_is_silent(&bypassed, &id("mic")));
        // An off Recorder records nothing: live only through what it feeds.
        let recorder = |edges: &[(&str, &str, bool)]| {
            session(
                vec![
                    input("mic", true, false),
                    node("rec", NodeKind::Recorder, false, false),
                    output("out"),
                ],
                edges,
            )
        };
        assert!(input_is_silent(
            &recorder(&[("mic", "rec", true)]),
            &id("mic")
        ));
        assert!(!input_is_silent(
            &recorder(&[("mic", "rec", true), ("rec", "out", true)]),
            &id("mic")
        ));
    }

    #[test]
    fn a_path_through_a_sidechain_connection_or_a_recorder_keeps_an_input_live() {
        // `mic` reaches the output only through the compressor's key input.
        let mut sidechain = session(
            vec![
                input("voice", true, false),
                input("mic", true, false),
                node("comp", NodeKind::Compressor, true, false),
                output("out"),
            ],
            &[("voice", "comp", true), ("comp", "out", true)],
        );
        connect(&mut sidechain, &[("mic", "comp", true)]);
        sidechain.edges.last_mut().unwrap().destination_port = "key".into();
        assert!(!input_is_silent(&sidechain, &id("mic")));
        let recording = session(
            vec![
                input("mic", true, false),
                node("rec", NodeKind::Recorder, true, false),
            ],
            &[("mic", "rec", true)],
        );
        assert!(
            !input_is_silent(&recording, &id("mic")),
            "a recording sink hears it"
        );
    }

    /// Only a Duck's key names the input: no connection, so it is silent here,
    /// and the compilers do not open it either (see the engine test
    /// `an_input_used_only_as_a_duck_key_is_not_opened`).
    #[test]
    fn an_input_named_only_by_a_duck_key_is_silent() {
        let mut duck = node("duck", NodeKind::Duck, true, false);
        duck.parameters =
            serde_json::from_value(serde_json::json!({ "keyNodeId": "key" })).unwrap();
        let session = session(
            vec![
                input("game", true, false),
                input("key", true, false),
                duck,
                output("out"),
            ],
            &[("game", "duck", true), ("duck", "out", true)],
        );
        assert!(input_is_silent(&session, &id("key")));
        assert!(!input_is_silent(&session, &id("game")));
    }

    /// The wanted mutes of every worker slot, with a different session on each.
    #[test]
    fn wanted_mutes_cover_every_worker_slot_with_different_sessions() {
        let bypassed = session(
            vec![input("mic", true, true), output("out")],
            &[("mic", "out", true)],
        );
        let on = session(
            vec![input("mic", true, false), output("out")],
            &[("mic", "out", true)],
        );
        let two = session(
            vec![
                input("mic", false, false),
                input("music", true, false),
                output("out"),
            ],
            &[("mic", "out", true), ("music", "out", true)],
        );
        let mic = [id("mic")];
        let none: [EntityId; 0] = [];
        // The same carried source, different saved sessions per slot.
        assert_eq!(
            wanted_mutes(Slot::Endpoint, Some(&bypassed), &mic, false),
            Wanted::Sources(vec![id("mic")])
        );
        assert_eq!(
            wanted_mutes(Slot::EndpointSecondary, Some(&on), &mic, false),
            Wanted::Sources(vec![])
        );
        assert_eq!(
            wanted_mutes(Slot::RenderSource, Some(&two), &mic, false),
            Wanted::Sources(vec![id("mic")]),
            "off in this slot's session; the music stays open"
        );
        assert_eq!(
            wanted_mutes(Slot::Duplex, Some(&bypassed), &none, false),
            Wanted::Sources(vec![id("mic")]),
            "a silent source of the saved graph is born muted"
        );
        // A deleted session or a source the saved graph no longer has: muted.
        assert_eq!(
            wanted_mutes(Slot::Endpoint, None, &mic, false),
            Wanted::Sources(vec![id("mic")])
        );
        assert_eq!(
            wanted_mutes(Slot::Endpoint, Some(&two), &[id("gone")], false),
            Wanted::Sources(vec![id("gone"), id("mic")])
        );
        // The user's privacy mute is not part of a source's wanted state...
        assert_eq!(
            wanted_mutes(Slot::Endpoint, Some(&on), &mic, true),
            Wanted::Sources(vec![])
        );
        // ...but the cable route has one latch, shared with it.
        assert_eq!(
            wanted_mutes(Slot::Cable, Some(&bypassed), &mic, false),
            Wanted::Whole(true)
        );
        assert_eq!(
            wanted_mutes(Slot::Cable, Some(&on), &mic, false),
            Wanted::Whole(false)
        );
        assert_eq!(
            wanted_mutes(Slot::Cable, Some(&on), &mic, true),
            Wanted::Whole(true)
        );
        assert_eq!(
            wanted_mutes(Slot::Cable, None, &mic, false),
            Wanted::Whole(true)
        );
    }

    #[test]
    fn names_are_joined_in_plain_words() {
        assert_eq!(join_names(&[]), "");
        assert_eq!(join_names(&names(&["mic"])), "\"mic\"");
        assert_eq!(join_names(&names(&["mic", "game"])), "\"mic\" and \"game\"");
        assert_eq!(
            join_names(&names(&["a", "b", "c"])),
            "\"a\", \"b\" and \"c\""
        );
    }

    #[test]
    fn the_kept_graph_message_is_true_and_short() {
        // A silenced input alone is no alarm, but the wait is explained.
        assert_eq!(
            kept_graph_message(&names(&["mic"]), &[]).unwrap(),
            "Some changes wait for Stop and Play. \"mic\" is silent now."
        );
        assert_eq!(
            kept_graph_message(&names(&["mic", "game"]), &[]).unwrap(),
            "Some changes wait for Stop and Play. \"mic\" and \"game\" are silent now."
        );
        // Play refuses the held input, so Stop and Play is not promised.
        let held = kept_graph_message(&names(&["mic"]), &names(&["mic"])).unwrap();
        assert!(!held.contains("Stop and Play"), "{held}");
        assert_eq!(
            held,
            "Some changes wait. \"mic\" is silent now. Play will not start with \"mic\" off or bypassed. Turn it back on or remove it to apply the rest."
        );
        let several = kept_graph_message(&[], &names(&["mic", "game"])).unwrap();
        assert_eq!(
            several,
            "Some changes wait. Play will not start with \"mic\" and \"game\" off or bypassed. Turn them back on or remove them to apply the rest."
        );
        // Nothing silenced and nothing held: nothing to say.
        assert_eq!(kept_graph_message(&[], &[]), None);
    }

    #[test]
    fn a_kept_graph_message_adds_to_a_plugin_warning() {
        let plugin = Some("A plugin could not be loaded.".to_owned());
        let kept = Some("Some changes wait for Stop and Play.".to_owned());
        assert_eq!(
            add_to_warning(plugin.clone(), kept.clone()).unwrap(),
            "A plugin could not be loaded. Some changes wait for Stop and Play."
        );
        assert_eq!(add_to_warning(plugin.clone(), None), plugin);
        assert_eq!(add_to_warning(None, kept.clone()), kept);
        assert_eq!(add_to_warning(None, None), None);
    }
}

#[cfg(test)]
#[path = "input_reach_tests.rs"]
mod reach_tests;
