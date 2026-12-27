//! Typed reasons a session cannot play (configuration review, WP5).
//!
//! A refusal used to reach the user as one of about a hundred unnamed
//! `UnsupportedTopology` errors. This module says, in terms of the user's own
//! cards, which card is the problem, why, and what to do. It never changes how
//! a session compiles: [`diagnose`] reads the saved session and the facts the
//! compiler is given, and [`explain`] turns a compile refusal into reasons
//! (with a generic fallback when no specific reason applies).
//!
//! Rules this module keeps:
//!
//! * [`diagnose`] is a predicate. It never returns the fallback, so "this
//!   session has a specific reason" can be tested against "the compiler
//!   refused it" in both directions (`configuration_matrix/layer_k.rs`).
//! * Every classification of a node kind is an exhaustive `match`.
//! * Limits come from the engine's own constants, never copied numbers.
//! * Texts here are the English fallback. Clients translate by `code`.
//! * Logs may carry codes and numbers only: the texts hold card names.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Session};
use serde_json::{json, Value};

use crate::alignment::{plan_alignment_typed, AlignmentFacts, AlignmentRefusal};
use crate::{
    GraphCompileError, RealtimePluginProcessor, MAX_AUDIO_TAPS, MAX_CHANNELS,
    MAX_EXTRA_COMPENSATION_MS, MAX_MIXER_INPUTS, MAX_MIXER_INPUT_CHAIN_NODES,
};

/// Every reason a user can be given. The wire name is [`RefusalCode::as_str`];
/// clients keep a translation for each (`ALL` lists them for that test).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RefusalCode {
    /// No connection exists, so there is no route.
    NothingConnected,
    /// A live input has nothing to play into: no output or recorder at all.
    NoOutput,
    /// One unfinished path stops the rest of the session from playing.
    UnfinishedPath,
    /// A note, not a refusal: an unfinished path was left out while the rest plays.
    SkippedPath,
    /// More inputs in the session than the audio engine carries.
    TooManyInputs,
    /// More outputs and recorders in the session than the engine carries.
    TooManyOutputs,
    /// One Mixer has more inputs than a Mixer takes.
    TooManyMixerInputs,
    /// More tools in a row before a Mixer than fit.
    TooManyTools,
    /// A card has more than two channels.
    TooManyChannels,
    /// The same sound reaches a Mixer by routes that cannot be lined up.
    CannotLineUp,
    /// One input reaches a Mixer both through a plugin and without it.
    DryBesidePlugin,
    /// Lining up a Mixer's inputs needs more delay than the engine allows.
    LatencyTooLong,
    /// A plugin card has no plugin chosen.
    PluginNotChosen,
    /// A plugin card's plugin is not loaded.
    PluginNotReady,
    /// Every input that feeds the route is off or bypassed.
    InputOff,
    /// A card has no device or application chosen.
    DeviceNotChosen,
    /// A source kind that cannot be used in a route yet.
    UnusableSource,
    /// Audio would loop from an output back into an input.
    FeedbackLoop,
    /// The session cannot play, and no more specific reason applies.
    UnsupportedRoute,
    /// An application source whose application is not running.
    ApplicationNotRunning,
    /// An application source that matches more than one running copy.
    ApplicationSeveralCopies,
    /// The device chosen for a card is not connected.
    DeviceNotConnected,
    /// A cable route needs exactly one Cable input and one Cable output.
    CableCount,
    /// A card that cannot be used in a cable-to-cable route.
    CableTool,
    /// A Cable card with no cable chosen.
    CableNotChosen,
    /// A cable route whose output is the cable it reads.
    CableFeedsItself,
    /// Tools in a cable route with more than two channels.
    CableStereoOnly,
    /// A multichannel cable route that is not one direct connection.
    CableDirectLink,
}

impl RefusalCode {
    /// Every code, in a stable order (the contract and the catalogs list them).
    pub const ALL: [RefusalCode; 28] = [
        RefusalCode::NothingConnected,
        RefusalCode::NoOutput,
        RefusalCode::UnfinishedPath,
        RefusalCode::SkippedPath,
        RefusalCode::TooManyInputs,
        RefusalCode::TooManyOutputs,
        RefusalCode::TooManyMixerInputs,
        RefusalCode::TooManyTools,
        RefusalCode::TooManyChannels,
        RefusalCode::CannotLineUp,
        RefusalCode::DryBesidePlugin,
        RefusalCode::LatencyTooLong,
        RefusalCode::PluginNotChosen,
        RefusalCode::PluginNotReady,
        RefusalCode::InputOff,
        RefusalCode::DeviceNotChosen,
        RefusalCode::UnusableSource,
        RefusalCode::FeedbackLoop,
        RefusalCode::UnsupportedRoute,
        RefusalCode::ApplicationNotRunning,
        RefusalCode::ApplicationSeveralCopies,
        RefusalCode::DeviceNotConnected,
        RefusalCode::CableCount,
        RefusalCode::CableTool,
        RefusalCode::CableNotChosen,
        RefusalCode::CableFeedsItself,
        RefusalCode::CableStereoOnly,
        RefusalCode::CableDirectLink,
    ];

    /// The stable wire name (camelCase).
    pub const fn as_str(self) -> &'static str {
        match self {
            RefusalCode::NothingConnected => "nothingConnected",
            RefusalCode::NoOutput => "noOutput",
            RefusalCode::UnfinishedPath => "unfinishedPath",
            RefusalCode::SkippedPath => "skippedPath",
            RefusalCode::TooManyInputs => "tooManyInputs",
            RefusalCode::TooManyOutputs => "tooManyOutputs",
            RefusalCode::TooManyMixerInputs => "tooManyMixerInputs",
            RefusalCode::TooManyTools => "tooManyTools",
            RefusalCode::TooManyChannels => "tooManyChannels",
            RefusalCode::CannotLineUp => "cannotLineUp",
            RefusalCode::DryBesidePlugin => "dryBesidePlugin",
            RefusalCode::LatencyTooLong => "latencyTooLong",
            RefusalCode::PluginNotChosen => "pluginNotChosen",
            RefusalCode::PluginNotReady => "pluginNotReady",
            RefusalCode::InputOff => "inputOff",
            RefusalCode::DeviceNotChosen => "deviceNotChosen",
            RefusalCode::UnusableSource => "unusableSource",
            RefusalCode::FeedbackLoop => "feedbackLoop",
            RefusalCode::UnsupportedRoute => "unsupportedRoute",
            RefusalCode::ApplicationNotRunning => "applicationNotRunning",
            RefusalCode::ApplicationSeveralCopies => "applicationSeveralCopies",
            RefusalCode::DeviceNotConnected => "deviceNotConnected",
            RefusalCode::CableCount => "cableCount",
            RefusalCode::CableTool => "cableTool",
            RefusalCode::CableNotChosen => "cableNotChosen",
            RefusalCode::CableFeedsItself => "cableFeedsItself",
            RefusalCode::CableStereoOnly => "cableStereoOnly",
            RefusalCode::CableDirectLink => "cableDirectLink",
        }
    }

    /// Whether this code stops Play. Only [`RefusalCode::SkippedPath`] does not.
    pub const fn severity(self) -> RefusalSeverity {
        match self {
            RefusalCode::SkippedPath => RefusalSeverity::Note,
            RefusalCode::NothingConnected
            | RefusalCode::NoOutput
            | RefusalCode::UnfinishedPath
            | RefusalCode::TooManyInputs
            | RefusalCode::TooManyOutputs
            | RefusalCode::TooManyMixerInputs
            | RefusalCode::TooManyTools
            | RefusalCode::TooManyChannels
            | RefusalCode::CannotLineUp
            | RefusalCode::DryBesidePlugin
            | RefusalCode::LatencyTooLong
            | RefusalCode::PluginNotChosen
            | RefusalCode::PluginNotReady
            | RefusalCode::InputOff
            | RefusalCode::DeviceNotChosen
            | RefusalCode::UnusableSource
            | RefusalCode::FeedbackLoop
            | RefusalCode::UnsupportedRoute
            | RefusalCode::ApplicationNotRunning
            | RefusalCode::ApplicationSeveralCopies
            | RefusalCode::DeviceNotConnected
            | RefusalCode::CableCount
            | RefusalCode::CableTool
            | RefusalCode::CableNotChosen
            | RefusalCode::CableFeedsItself
            | RefusalCode::CableStereoOnly
            | RefusalCode::CableDirectLink => RefusalSeverity::Refusal,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefusalSeverity {
    /// Play cannot start.
    Refusal,
    /// Play starts; this is something the user should know.
    Note,
}

/// One reason, with everything a client needs to explain it and mark the cards.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefusalReason {
    pub code: RefusalCode,
    /// The cards at fault, to mark. Never empty except for session-wide codes.
    pub node_ids: Vec<EntityId>,
    /// The names of those cards, in the same order, so a client can write the
    /// sentence in its own language without the session at hand.
    pub node_names: Vec<String>,
    /// The limit that was passed (a count, or milliseconds), when there is one.
    pub limit: Option<u64>,
    /// What the session has, in the same unit as `limit`.
    pub actual: Option<u64>,
    /// The English sentence (names the cards in quotation marks).
    pub message: String,
    /// What to do, in English.
    pub fix: String,
}

impl RefusalReason {
    pub fn severity(&self) -> RefusalSeverity {
        self.code.severity()
    }

    pub fn new(code: RefusalCode, node_ids: Vec<EntityId>, message: String, fix: String) -> Self {
        Self {
            code,
            node_ids,
            node_names: Vec::new(),
            limit: None,
            actual: None,
            message,
            fix,
        }
    }

    /// Fill `node_names` from the session the IDs belong to.
    pub fn with_names(mut self, session: &Session) -> Self {
        self.node_names = self
            .node_ids
            .iter()
            .map(|id| find(session, id).map_or_else(String::new, |node| node.name.clone()))
            .collect();
        self
    }

    pub fn with_numbers(mut self, limit: usize, actual: usize) -> Self {
        self.limit = Some(limit as u64);
        self.actual = Some(actual as u64);
        self
    }

    /// The wire form: `{code, severity, nodeIds, limit?, actual?, message, fix}`.
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "code": self.code.as_str(),
            "severity": match self.severity() {
                RefusalSeverity::Refusal => "refusal",
                RefusalSeverity::Note => "note",
            },
            "nodeIds": self.node_ids.iter().map(EntityId::as_str).collect::<Vec<_>>(),
            "message": self.message,
            "fix": self.fix,
        });
        if !self.node_names.is_empty() {
            value["nodeNames"] = json!(self.node_names);
        }
        if let Some(limit) = self.limit {
            value["limit"] = json!(limit);
        }
        if let Some(actual) = self.actual {
            value["actual"] = json!(actual);
        }
        value
    }

    /// A log-safe description: codes and numbers only (the sentences hold
    /// card names, which are the user's text).
    pub fn log_summary(&self) -> String {
        match (self.limit, self.actual) {
            (Some(limit), Some(actual)) => {
                format!("{} {actual}/{limit}", self.code.as_str())
            }
            _ => self.code.as_str().to_owned(),
        }
    }
}

/// Which worker a refusal is judged for. A reason is only given where that
/// worker really refuses: the single-endpoint worker refuses shapes the
/// multi-path worker plays (F15, F31), so it never blames the route's shape.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefusalTarget {
    /// The multi-path worker (`nativePaths`, the default for REST, MCP, UI).
    NativePaths,
    /// The single-endpoint worker: only reasons that hold for every worker.
    SingleEndpoint,
    /// A direct cable route, which carries wide audio without the engine.
    Cable,
}

/// What the compiler is told besides the session. `None` means unknown (the
/// Setup check does not start plugins or decode media), and the diagnosis then
/// skips what depends on it.
#[derive(Clone, Copy, Default)]
pub struct RefusalFacts<'a> {
    /// Prepared plugins by node, exactly as the compiler receives them.
    pub plugins: Option<&'a HashMap<EntityId, Arc<dyn RealtimePluginProcessor>>>,
    /// Plugins kept running while off or bypassed (`inactive_plugins`).
    pub inactive_plugins: Option<&'a HashSet<EntityId>>,
    /// Decoded audio by media ID (FIR impulse responses).
    pub audio_media: Option<&'a HashMap<String, Arc<crate::DecodedAudio>>>,
}

const PLUGIN_NOT_CHOSEN_FIX: &str =
    "Open its Properties and choose a plugin, or turn the card off.";

/// A plugin card that has no plugin chosen, for callers that find it before
/// the compiler runs (the control plane prepares plugins first).
pub fn plugin_not_chosen(node: &Node) -> RefusalReason {
    let mut reason = RefusalReason::new(
        RefusalCode::PluginNotChosen,
        vec![node.id.clone()],
        format!("{} has no plugin chosen.", quoted(node)),
        PLUGIN_NOT_CHOSEN_FIX.to_owned(),
    );
    reason.node_names = vec![node.name.clone()];
    reason
}

fn quoted(node: &Node) -> String {
    format!("\"{}\"", node.name)
}

fn plural(count: usize, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 {
        one
    } else {
        many
    }
}

fn names(nodes: &[&Node]) -> String {
    match nodes {
        [] => String::new(),
        [only] => quoted(only),
        [first, second] => format!("{} and {}", quoted(first), quoted(second)),
        [first, second, rest @ ..] => format!(
            "{}, {} and {} more",
            quoted(first),
            quoted(second),
            rest.len()
        ),
    }
}

fn ids(nodes: &[&Node]) -> Vec<EntityId> {
    nodes.iter().map(|node| node.id.clone()).collect()
}

/// What a card does in a route, for the counts below. Exhaustive: a new kind
/// must decide here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Part {
    /// Produces audio with no input.
    Source,
    /// Plays to a device, a cable or the network.
    Output,
    /// Records and passes the audio on.
    Recorder,
    /// A Mixer or Input Switch.
    Convergence,
    /// Anything else with an input and an output.
    Other,
}

fn part(kind: NodeKind) -> Part {
    match kind {
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::NetworkReceive
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument => Part::Source,
        NodeKind::PhysicalOutput | NodeKind::VirtualCaptureSink | NodeKind::NetworkSend => {
            Part::Output
        }
        NodeKind::Recorder => Part::Recorder,
        NodeKind::Mixer | NodeKind::InputSwitch => Part::Convergence,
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
        | NodeKind::Plugin
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::OutputSwitch
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::TimeShift
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger => Part::Other,
    }
}

fn is_live(node: &Node) -> bool {
    node.enabled && !node.bypass
}

fn feeds<'a>(session: &'a Session, id: &EntityId) -> Vec<&'a Edge> {
    session
        .edges
        .iter()
        .filter(|edge| edge.enabled && edge.destination_node == *id)
        .collect()
}

fn leaves<'a>(session: &'a Session, id: &EntityId) -> Vec<&'a Edge> {
    session
        .edges
        .iter()
        .filter(|edge| edge.enabled && edge.source_node == *id)
        .collect()
}

fn find<'a>(session: &'a Session, id: &EntityId) -> Option<&'a Node> {
    session.nodes.iter().find(|node| node.id == *id)
}

/// Why `session` cannot play on `target`, as specific reasons. Empty means no
/// specific reason applies (which does not mean the session plays: the
/// compiler has the last word, and [`explain`] adds the fallback).
///
/// Reads the saved session, not the compiler's pruned copy, so it can still
/// name an input that pruning removes.
pub fn diagnose(
    session: &Session,
    target: RefusalTarget,
    facts: &RefusalFacts<'_>,
) -> Vec<RefusalReason> {
    let mut found = Vec::new();
    if target == RefusalTarget::Cable {
        return found;
    }
    if !session.edges.iter().any(|edge| edge.enabled) {
        if !session.nodes.is_empty() {
            found.push(RefusalReason::new(
                RefusalCode::NothingConnected,
                Vec::new(),
                "Nothing is connected, so there is nothing to play.".into(),
                "Drag from an input's output dot to an output to make a route, then press Play."
                    .into(),
            ));
        }
        return found;
    }
    if target == RefusalTarget::NativePaths {
        channel_reasons(session, &mut found);
    }
    // The compiler works on independent paths after its preparation steps.
    // The same function gives them here, so the two cannot drift.
    let Ok(components) = crate::prepare_native_path_components(session) else {
        return found;
    };
    output_reasons(session, &components, target, &mut found);
    if target == RefusalTarget::NativePaths {
        limit_reasons(&components, &mut found);
        plugin_reasons(session, &components, facts, &mut found);
        alignment_reasons(&components, facts, &mut found);
    }
    let mut found: Vec<RefusalReason> = found
        .into_iter()
        .map(|reason| reason.with_names(session))
        .collect();
    found.sort_by_key(|reason| {
        (
            reason.code,
            reason
                .node_ids
                .iter()
                .map(|id| id.as_str().to_owned())
                .collect::<Vec<_>>(),
            reason.actual,
        )
    });
    found
}

/// More than two channels (`validate_for_engine`).
fn channel_reasons(session: &Session, found: &mut Vec<RefusalReason>) {
    for node in session.nodes.iter().filter(|node| node.enabled) {
        let widest = node
            .ports
            .iter()
            .map(|port| usize::from(port.channels))
            .max()
            .unwrap_or(0);
        if widest > MAX_CHANNELS {
            found.push(
                RefusalReason::new(
                    RefusalCode::TooManyChannels,
                    vec![node.id.clone()],
                    format!(
                        "{} has {widest} channels, and AudioRouter processes mono and stereo.",
                        quoted(node)
                    ),
                    "Set the device to mono or stereo in Windows Sound settings, or choose another device."
                        .into(),
                )
                .with_numbers(MAX_CHANNELS, widest),
            );
        }
    }
}

/// Live inputs with nothing to play into.
fn output_reasons(
    session: &Session,
    components: &[Session],
    target: RefusalTarget,
    found: &mut Vec<RefusalReason>,
) {
    let has_receiver = |component: &Session| {
        component
            .nodes
            .iter()
            .any(|node| matches!(part(node.kind), Part::Output | Part::Recorder))
    };
    let any_receiver_anywhere = session
        .nodes
        .iter()
        .any(|node| matches!(part(node.kind), Part::Output | Part::Recorder));
    let unfinished: Vec<&Session> = components
        .iter()
        .filter(|component| !has_receiver(component))
        .collect();
    if unfinished.is_empty() {
        return;
    }
    // Where the audio stops: connected cards with nothing after them.
    fn ends(component: &Session) -> Vec<&Node> {
        component
            .nodes
            .iter()
            .filter(|node| {
                leaves(component, &node.id).is_empty() && !feeds(component, &node.id).is_empty()
            })
            .collect()
    }
    let named_ends = |component: &Session| -> Vec<Node> {
        let found: Vec<&Node> = ends(component);
        if found.is_empty() {
            component
                .nodes
                .iter()
                .filter(|node| part(node.kind) == Part::Source)
                .cloned()
                .collect()
        } else {
            found.into_iter().cloned().collect()
        }
    };
    if unfinished.len() == components.len() {
        if !any_receiver_anywhere {
            let ends: Vec<&Node> = unfinished.iter().flat_map(|c| ends(c)).collect();
            let sources: Vec<&Node> = unfinished
                .iter()
                .flat_map(|c| c.nodes.iter())
                .filter(|node| part(node.kind) == Part::Source)
                .collect();
            let named = if ends.is_empty() { &sources } else { &ends };
            found.push(RefusalReason::new(
                RefusalCode::NoOutput,
                ids(named),
                format!(
                    "{} {} nowhere to play: this session has no output or recorder.",
                    names(named),
                    plural(named.len(), "has", "have")
                ),
                "Add an Output (or a Recorder) and connect it after this card, then press Play."
                    .into(),
            ));
            return;
        }
        // An output or recorder card exists, but no path reaches it: every
        // path stops at a card with nothing after it, so nothing plays.
        if target == RefusalTarget::NativePaths {
            let owned: Vec<Node> = unfinished.iter().flat_map(|c| named_ends(c)).collect();
            let ends: Vec<&Node> = owned.iter().collect();
            found.push(RefusalReason::new(
                RefusalCode::UnfinishedPath,
                ids(&ends),
                format!(
                    "{} {} nowhere: nothing after {} plays or records, so nothing in this session plays.",
                    names(&ends),
                    plural(ends.len(), "leads", "lead"),
                    plural(ends.len(), "it", "them"),
                ),
                format!(
                    "Connect {} to an output or recorder. An output card that nothing is connected to does not count.",
                    plural(ends.len(), "it", "them"),
                ),
            ));
        }
        return;
    }
    if target == RefusalTarget::NativePaths {
        found.extend(skipped_notes(
            unfinished
                .into_iter()
                .filter(|component| has_live_source(component))
                .map(named_ends),
        ));
    }
}

/// Whether a path starts at an input that is on: one that is off has nothing to say.
fn has_live_source(component: &Session) -> bool {
    component
        .nodes
        .iter()
        .any(|node| part(node.kind) == Part::Source && is_live(node))
}

/// The note for each unfinished path that is left out while the rest plays.
fn skipped_notes(paths: impl Iterator<Item = Vec<Node>>) -> Vec<RefusalReason> {
    paths
        .map(|owned| {
            let ends: Vec<&Node> = owned.iter().collect();
            RefusalReason::new(
                RefusalCode::SkippedPath,
                ids(&ends),
                format!(
                    "{} {} nowhere, so {} left out. The rest of the session plays.",
                    names(&ends),
                    plural(ends.len(), "leads", "lead"),
                    plural(ends.len(), "it was", "they were"),
                ),
                format!(
                    "Connect {} to an output or recorder, or delete {}.",
                    plural(ends.len(), "it", "them"),
                    plural(ends.len(), "it", "them"),
                ),
            )
        })
        .collect()
}

/// The notes for the paths the compiler left out (`skipped` is
/// `CompiledPathSet::skipped_nodes`), with the same words Setup check gives
/// before Play. Empty when nothing was left out.
pub fn skipped_path_notes(session: &Session, skipped: &[EntityId]) -> Vec<RefusalReason> {
    if skipped.is_empty() {
        return Vec::new();
    }
    let Ok(components) = crate::prepare_native_path_components(session) else {
        return Vec::new();
    };
    let ends = |component: &Session| -> Vec<Node> {
        component
            .nodes
            .iter()
            .filter(|node| {
                leaves(component, &node.id).is_empty() && !feeds(component, &node.id).is_empty()
            })
            .cloned()
            .collect()
    };
    let notes = skipped_notes(
        components
            .iter()
            .filter(|component| {
                has_live_source(component)
                    && component
                        .nodes
                        .iter()
                        .any(|node| skipped.contains(&node.id))
            })
            .map(|component| {
                let found = ends(component);
                if found.is_empty() {
                    component.nodes.clone()
                } else {
                    found
                }
            }),
    );
    notes
        .into_iter()
        .map(|reason| reason.with_names(session))
        .collect()
}

/// The limits of the audio engine, with the engine's own constants.
fn limit_reasons(components: &[Session], found: &mut Vec<RefusalReason>) {
    let mut sources: Vec<&Node> = Vec::new();
    let mut receivers: Vec<&Node> = Vec::new();
    let mut mixer_over = false;
    for component in components {
        for node in &component.nodes {
            match part(node.kind) {
                Part::Source => {
                    if feeds(component, &node.id).is_empty() {
                        sources.push(node);
                    }
                }
                Part::Output | Part::Recorder => {
                    if node.enabled {
                        receivers.push(node);
                    }
                }
                Part::Convergence => {
                    let count = feeds(component, &node.id)
                        .into_iter()
                        .filter(|edge| edge.destination_port != "sidechain")
                        .count();
                    if count > MAX_MIXER_INPUTS {
                        mixer_over = true;
                        found.push(
                            RefusalReason::new(
                                RefusalCode::TooManyMixerInputs,
                                vec![node.id.clone()],
                                format!(
                                    "{} has {count} inputs, and a Mixer takes up to {MAX_MIXER_INPUTS}.",
                                    quoted(node)
                                ),
                                format!(
                                    "Disconnect {} of them, or first combine some in a second Mixer and connect that Mixer to this one.",
                                    count - MAX_MIXER_INPUTS
                                ),
                            )
                            .with_numbers(MAX_MIXER_INPUTS, count),
                        );
                    }
                    for edge in feeds(component, &node.id) {
                        let tools = tools_before(component, edge);
                        if tools > MAX_MIXER_INPUT_CHAIN_NODES {
                            found.push(
                                RefusalReason::new(
                                    RefusalCode::TooManyTools,
                                    vec![node.id.clone()],
                                    format!(
                                        "One input of {} passes through {tools} tools in a row, and up to {MAX_MIXER_INPUT_CHAIN_NODES} fit before a Mixer.",
                                        quoted(node)
                                    ),
                                    "Remove the tools you do not need, or put a Mixer in the middle of the chain."
                                        .into(),
                                )
                                .with_numbers(MAX_MIXER_INPUT_CHAIN_NODES, tools),
                            );
                        }
                    }
                }
                Part::Other => {}
            }
        }
    }
    if sources.len() > MAX_AUDIO_TAPS && !mixer_over {
        found.push(
            RefusalReason::new(
                RefusalCode::TooManyInputs,
                ids(&sources),
                format!(
                    "This session plays {} inputs at once, and AudioRouter carries up to {MAX_AUDIO_TAPS}.",
                    sources.len()
                ),
                format!(
                    "Turn off or delete {} of the inputs you are not using.",
                    sources.len() - MAX_AUDIO_TAPS
                ),
            )
            .with_numbers(MAX_AUDIO_TAPS, sources.len()),
        );
    }
    if receivers.len() > MAX_AUDIO_TAPS {
        found.push(
            RefusalReason::new(
                RefusalCode::TooManyOutputs,
                ids(&receivers),
                format!(
                    "This session has {} outputs and recorders, and AudioRouter carries up to {MAX_AUDIO_TAPS}.",
                    receivers.len()
                ),
                format!(
                    "Turn off or delete {} of the outputs or recorders you are not using.",
                    receivers.len() - MAX_AUDIO_TAPS
                ),
            )
            .with_numbers(MAX_AUDIO_TAPS, receivers.len()),
        );
    }
}

/// Tools in a row on one Mixer input, counted the way the compiler walks them:
/// upward through single-fed chain processors.
fn tools_before(component: &Session, edge: &Edge) -> usize {
    let mut count = 0;
    let mut current = find(component, &edge.source_node);
    while let Some(node) = current.filter(|node| crate::is_chain_processor(node.kind)) {
        let feeds = feeds(component, &node.id);
        let [feed] = feeds.as_slice() else {
            break;
        };
        count += 1;
        if count > component.nodes.len() {
            break;
        }
        current = find(component, &feed.source_node);
    }
    count
}

fn hosts_plugin(kind: NodeKind) -> bool {
    crate::hosts_plugin_worker(kind)
}

fn plugin_reasons(
    session: &Session,
    components: &[Session],
    facts: &RefusalFacts<'_>,
    found: &mut Vec<RefusalReason>,
) {
    for node in components
        .iter()
        .flat_map(|component| component.nodes.iter())
        .filter(|node| hosts_plugin(node.kind) && node.enabled)
    {
        // The saved node, which still has the parameters the user set.
        let saved = find(session, &node.id).unwrap_or(node);
        let chosen = saved
            .parameters
            .get("fingerprint")
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty());
        let ready = facts.plugins.map(|plugins| plugins.contains_key(&node.id));
        let (code, message, fix) = match (ready, chosen) {
            (Some(true), _) => continue,
            (Some(false), true) => (
                RefusalCode::PluginNotReady,
                format!("The plugin for {} is not loaded.", quoted(node)),
                "Open its Properties and check that the plugin is still installed, then press Play again."
                    .to_owned(),
            ),
            (None, true) => continue,
            (Some(false) | None, false) => (
                RefusalCode::PluginNotChosen,
                format!("{} has no plugin chosen.", quoted(node)),
                PLUGIN_NOT_CHOSEN_FIX.to_owned(),
            ),
        };
        found.push(RefusalReason::new(
            code,
            vec![node.id.clone()],
            message,
            fix,
        ));
    }
}

fn alignment_reasons(
    components: &[Session],
    facts: &RefusalFacts<'_>,
    found: &mut Vec<RefusalReason>,
) {
    // A structural rule of the product dispatch (F42): it needs no plugin facts.
    for component in components {
        let Some(dry) = crate::alignment::dry_copy_beside_plugin(component) else {
            continue;
        };
        let Some(mixer) = find(component, &dry.convergence) else {
            continue;
        };
        let plugins: Vec<&Node> = dry
            .plugins
            .iter()
            .filter_map(|id| find(component, id))
            .collect();
        let mut ids = vec![dry.convergence.clone()];
        ids.extend(plugins.iter().map(|node| node.id.clone()));
        found.push(RefusalReason::new(
            RefusalCode::DryBesidePlugin,
            ids,
            format!(
                "The same sound reaches {} both through {} and without {}, and a plugin's delay is not fixed yet, so AudioRouter cannot keep the two copies in step.",
                quoted(mixer),
                names(&plugins),
                plural(plugins.len(), "it", "them"),
            ),
            "Feed the Mixer from only one of those routes, the dry copy or the plugin copy, or put the plugin on every route into it."
                .into(),
        ));
    }
    let (Some(plugins), Some(media)) = (facts.plugins, facts.audio_media) else {
        // Plugin latencies and loaded impulse responses are unknown.
        return;
    };
    let none = HashSet::new();
    let inactive = facts.inactive_plugins.unwrap_or(&none);
    for component in components {
        let refusal = plan_alignment_typed(
            component,
            crate::alignment::DEFAULT_ALIGNMENT_RULE,
            &|node| AlignmentFacts {
                plugin_latency_samples: plugins
                    .get(&node.id)
                    .map_or(0, |plugin| plugin.alignment_latency_samples()),
                plugin_pipeline_samples: plugins
                    .get(&node.id)
                    .map_or(0, |plugin| plugin.alignment_pipeline_samples()),
                plugin_inactive: inactive.contains(&node.id),
                media_loaded: node
                    .parameters
                    .get("mediaId")
                    .and_then(Value::as_str)
                    .is_some_and(|media_id| media.contains_key(media_id)),
            },
        );
        let Err(refusal) = refusal else {
            continue;
        };
        match refusal {
            AlignmentRefusal::TooLong { at, milliseconds } => {
                let Some(mixer) = find(component, &at) else {
                    continue;
                };
                found.push(
                    RefusalReason::new(
                        RefusalCode::LatencyTooLong,
                        vec![at.clone()],
                        format!(
                            "Lining up the inputs of {} would need {milliseconds} ms of delay, and the most is {MAX_EXTRA_COMPENSATION_MS} ms.",
                            quoted(mixer)
                        ),
                        "Remove or turn off the tool with the long delay (a plugin, Pitch or a FIR filter) on one of its inputs."
                            .into(),
                    )
                    .with_numbers(MAX_EXTRA_COMPENSATION_MS as usize, milliseconds as usize),
                );
            }
            AlignmentRefusal::CannotLineUp { at } => {
                let Some(mixer) = find(component, &at) else {
                    continue;
                };
                found.push(RefusalReason::new(
                    RefusalCode::CannotLineUp,
                    vec![at.clone()],
                    format!(
                        "The same sound reaches {} by routes that take different times, and AudioRouter cannot line them up.",
                        quoted(mixer)
                    ),
                    "Feed the Mixer from only one of those routes, for example the dry copy or the plugin copy, not both."
                        .into(),
                ));
            }
            AlignmentRefusal::Other(_) => {}
        }
    }
}

/// The reasons to give for a compile refusal: the specific ones, or, when none
/// applies, one generic reason that says plainly that the route is not
/// supported, naming the path the compiler gave.
pub fn explain(
    session: &Session,
    target: RefusalTarget,
    facts: &RefusalFacts<'_>,
    error: &GraphCompileError,
) -> Vec<RefusalReason> {
    let mut reasons = diagnose(session, target, facts);
    if reasons
        .iter()
        .any(|reason| reason.severity() == RefusalSeverity::Refusal)
    {
        return reasons;
    }
    reasons.push(fallback(error));
    reasons
}

/// The generic reason, for a refusal no specific reason explains yet.
pub fn fallback(error: &GraphCompileError) -> RefusalReason {
    let place = match error {
        GraphCompileError::UnsupportedPath(path) if path.starts_with("path ") => {
            // "path 2 (starting at "Mic")": the compiler's own words.
            format!("{}{}", path[..1].to_uppercase(), &path[1..])
        }
        GraphCompileError::UnsupportedPath(_)
        | GraphCompileError::InvalidGraph(_)
        | GraphCompileError::UnsupportedTopology
        | GraphCompileError::InvalidSampleRate
        | GraphCompileError::MissingAudioMedia(_) => "This route".to_owned(),
    };
    RefusalReason::new(
        RefusalCode::UnsupportedRoute,
        Vec::new(),
        format!("{place} is wired in a way AudioRouter cannot play yet."),
        "Disconnect or turn off the cards you do not need until Play works, then add them back one at a time. Setup check lists the problems it can name."
            .into(),
    )
}

/// The reasons that stop Play (notes left out).
pub fn refusals(reasons: &[RefusalReason]) -> impl Iterator<Item = &RefusalReason> {
    reasons
        .iter()
        .filter(|reason| reason.severity() == RefusalSeverity::Refusal)
}

/// The node an input-style reason would use for an exact lookup.
pub fn node_name<'a>(session: &'a Session, id: &EntityId) -> Option<&'a str> {
    find(session, id).map(|node| node.name.as_str())
}
