//! An input that is off, bypassed, removed or connected to nothing in the saved
//! graph is silent on every running route from the save onward, whatever
//! happens to the live graph update (configuration review, WP1).
//!
//! Compiling that silence into the graph is not enough: a save that cannot be
//! applied live leaves the old graph playing, a hold-to-compare restore
//! republishes an older graph, and a compiler step can rebuild a connection the
//! control plane zeroed. So the silence is a separate gate at the point where
//! the input's audio enters the running worker (`RealtimeMixerFanout`'s
//! per-input mute), derived from the saved session by ONE function and applied
//! after every commit, whatever its outcome.
//!
//! The workers that have one input (the endpoint workers, the render-source and
//! duplex workers, the cable route) have no per-input gate. They are silenced as
//! a whole, through their existing privacy mute, while the graph they play
//! carries a source the saved graph no longer plays. The playing graph is
//! tracked per session (`playing_sources`: the sources audible in it, set when a
//! worker attaches and when a publish is confirmed), never inferred from the
//! last save, so any number of refused saves in a row compare with the same
//! graph. The two reasons are kept apart: the user's privacy mute stays
//! `self.privacy_muted`, the other is derived by `worker_mute_for`, and a
//! worker is muted while either holds.

use super::*;
use std::collections::{HashMap, HashSet};

/// Whether `id` can deliver nothing in `session`: it is not there, it is off or
/// bypassed, or no enabled connection leaves it.
pub(crate) fn input_is_silent(session: &Session, id: &EntityId) -> bool {
    match session.nodes.iter().find(|node| node.id == *id) {
        None => true,
        Some(node) => {
            !node.enabled
                || node.bypass
                || !session
                    .edges
                    .iter()
                    .any(|edge| edge.enabled && edge.source_node == node.id)
        }
    }
}

/// The sources a graph plays, by ID with their names: every source of `session`
/// that is not silent in it. This is what a worker is carrying after it has
/// played that graph.
pub(crate) fn audible_sources(session: &Session) -> HashMap<EntityId, String> {
    session
        .nodes
        .iter()
        .filter(|node| audiorouter_engine::is_audio_source(node.kind))
        .filter(|node| !input_is_silent(session, &node.id))
        .map(|node| (node.id.clone(), node.name.clone()))
        .collect()
}

/// The sources of the playing graph (`playing`) that the saved graph silences:
/// gone, off, bypassed or disconnected, by name in a stable order. Only that
/// direction: a save that turns a source on waits for the restart it needs.
pub(crate) fn silenced_since(
    playing: &HashMap<EntityId, String>,
    saved: Option<&Session>,
) -> Vec<(EntityId, String)> {
    let mut silenced: Vec<(EntityId, String)> = playing
        .iter()
        .filter(|(id, _)| saved.is_none_or(|saved| input_is_silent(saved, id)))
        .map(|(id, name)| (id.clone(), name.clone()))
        .collect();
    silenced.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.as_str().cmp(b.0.as_str())));
    silenced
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
/// `whole_route` is true when the worker has no per-input gate, so silencing an
/// input silences everything that worker plays.
pub(crate) fn kept_graph_message(
    silenced: &[String],
    held: &[String],
    whole_route: bool,
) -> Option<String> {
    let now_silent = if silenced.is_empty() {
        String::new()
    } else if whole_route {
        format!(
            " The whole route is silent now, because {} {} off or bypassed.",
            join_names(silenced),
            is_or_are(silenced.len())
        )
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

impl ControlPlane {
    /// The commit warning for a refused save that left the old graph playing.
    /// `None` when nothing plays that the user could act on. The names come from
    /// the graph the worker is playing, so several refused saves in a row say
    /// the same true thing.
    #[cfg(windows)]
    pub(crate) fn kept_graph_warning(&self, session_id: &EntityId) -> Option<String> {
        if !self.native_worker_attached_to(session_id) {
            return None;
        }
        let multi_input = self.native_multi_input_worker_session.as_ref() == Some(session_id);
        let silenced = self.silenced_in_playing_graph(session_id);
        let inputs = self
            .native_multi_input_worker
            .as_ref()
            .filter(|_| multi_input)
            .map(|worker| worker.input_node_ids());
        let names: Vec<String> = silenced
            .into_iter()
            // The multi-input worker gates each of its own inputs; a source it
            // does not carry has nothing to silence.
            .filter(|(id, _)| inputs.as_ref().is_none_or(|inputs| inputs.contains(id)))
            .map(|(_, name)| name)
            .collect();
        kept_graph_message(&names, &self.inactive_inputs_held(session_id), !multi_input)
    }

    #[cfg(not(windows))]
    pub(crate) fn kept_graph_warning(&self, _session_id: &EntityId) -> Option<String> {
        None
    }

    /// Whether a worker with one input is muted for this session: the user's
    /// privacy mute, or the graph it plays carries a source the saved graph
    /// silences. Derived, not latched, so it needs no clearing and cannot go
    /// stale: it follows the saved graph and the playing graph.
    pub(crate) fn worker_mute_for(&self, session_id: &EntityId) -> bool {
        self.privacy_muted || !self.silenced_in_playing_graph(session_id).is_empty()
    }

    /// The sources of the graph this session's worker plays that the saved
    /// graph silences (`silenced_since`).
    pub(crate) fn silenced_in_playing_graph(
        &self,
        session_id: &EntityId,
    ) -> Vec<(EntityId, String)> {
        self.playing_sources
            .get(session_id)
            .map(|playing| silenced_since(playing, self.store.session(session_id)))
            .unwrap_or_default()
    }

    /// The worker of this session plays the saved graph now: it was just
    /// attached, or a live publish or a restart was confirmed. Record which
    /// sources that graph carries. A refused save, a failed publish and a
    /// hold-to-compare restore never call this, so the record stays the graph
    /// that really plays.
    pub(crate) fn note_playing_graph(&mut self, session_id: &EntityId) {
        match self.store.session(session_id).map(audible_sources) {
            Some(sources) => {
                self.playing_sources.insert(session_id.clone(), sources);
            }
            None => {
                self.playing_sources.remove(session_id);
            }
        }
        self.refresh_single_input_gates();
    }

    /// Put every one-input worker into the state `worker_mute_for` gives.
    pub(crate) fn refresh_single_input_gates(&self) {
        let muted = |session: &Option<EntityId>| {
            session
                .as_ref()
                .is_some_and(|session| self.worker_mute_for(session))
                || self.privacy_muted
        };
        if let Some(worker) = self.native_endpoint_worker.as_ref() {
            worker.set_privacy_muted(muted(&self.native_endpoint_session));
        }
        if let Some(worker) = self.native_endpoint_worker_secondary.as_ref() {
            worker.set_privacy_muted(muted(&self.native_endpoint_session_secondary));
        }
        #[cfg(windows)]
        {
            if let Some(worker) = self.native_render_source_worker.as_ref() {
                worker.set_privacy_muted(muted(&self.native_render_source_worker_session));
            }
            if let Some(worker) = self.native_duplex_worker.as_ref() {
                worker.set_privacy_muted(muted(&self.native_duplex_worker_session));
            }
            let cable = self.cable_route_session().cloned();
            self.set_cable_route_privacy_muted(muted(&cable));
        }
    }

    /// The inputs of the multi-input worker of `session_id` that the saved
    /// graph silences. `None` when that session has no such worker.
    #[cfg(windows)]
    fn silent_worker_inputs(&self, session_id: &EntityId) -> Option<HashSet<EntityId>> {
        if self.native_multi_input_worker_session.as_ref() != Some(session_id) {
            return None;
        }
        let worker = self.native_multi_input_worker.as_ref()?;
        let saved = self.store.session(session_id)?;
        Some(
            worker
                .input_node_ids()
                .into_iter()
                .filter(|id| input_is_silent(saved, id))
                .collect(),
        )
    }

    /// Mute the multi-input worker's inputs the saved graph silences, and
    /// leave every other input as it is. Cheap and always safe: call it before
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
        // The workers with one input follow the saved graph as well.
        self.refresh_single_input_gates();
    }

    /// Make the worker's mutes exactly the silent set of the saved graph:
    /// mute what the save silences, open what it turns on. Call it after the
    /// publication outcome is known, so the open input never sounds before the
    /// graph that plays it, and again whenever a worker attaches.
    pub(crate) fn sync_silent_inputs(&mut self, session_id: &EntityId) {
        #[cfg(windows)]
        if let (Some(silent), Some(worker)) = (
            self.silent_worker_inputs(session_id),
            self.native_multi_input_worker.as_ref(),
        ) {
            worker.sync_input_mutes(&silent);
        }
        #[cfg(not(windows))]
        let _ = session_id;
        self.refresh_single_input_gates();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiorouter_domain::{Edge, Node, NodeKind, Port, PortDirection};

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    fn input(id: &str, enabled: bool, bypass: bool) -> Node {
        Node {
            id: EntityId::new(id),
            kind: NodeKind::PhysicalInput,
            type_version: 1,
            name: id.into(),
            enabled,
            bypass,
            parameters: Default::default(),
            ports: vec![Port {
                name: "out".into(),
                direction: PortDirection::Output,
                channels: 2,
            }],
        }
    }

    fn wired(nodes: Vec<Node>, edges: &[(&str, bool)]) -> Session {
        Session {
            id: EntityId::new("s"),
            name: "s".into(),
            schema_version: 1,
            revision: 0,
            nodes,
            edges: edges
                .iter()
                .map(|(from, enabled)| Edge {
                    id: EntityId::new(format!("{from}->x")),
                    source_node: EntityId::new(*from),
                    source_port: "out".into(),
                    destination_node: EntityId::new("x"),
                    destination_port: "in".into(),
                    matrix: vec![1.0, 0.0, 0.0, 1.0],
                    enabled: *enabled,
                })
                .collect(),
        }
    }

    #[test]
    fn an_input_is_silent_when_missing_off_bypassed_or_disconnected() {
        let session = wired(
            vec![
                input("on", true, false),
                input("off", false, false),
                input("bypassed", true, true),
                input("loose", true, false),
                input("cut", true, false),
            ],
            &[
                ("on", true),
                ("off", true),
                ("bypassed", true),
                ("cut", false),
            ],
        );
        let silent = |id: &str| input_is_silent(&session, &EntityId::new(id));
        assert!(!silent("on"));
        assert!(silent("off"));
        assert!(silent("bypassed"));
        assert!(silent("loose"), "no connection leaves it");
        assert!(silent("cut"), "its only connection is disabled");
        assert!(silent("gone"), "not in the session at all");
    }

    #[test]
    fn a_save_names_only_what_the_playing_graph_carries_and_the_save_silences() {
        let playing = wired(
            vec![
                input("a", true, false),
                input("b", true, false),
                input("c", false, false),
            ],
            &[("a", true), ("b", true), ("c", true)],
        );
        // What plays: "a" and "b" ("c" is off).
        let carried = audible_sources(&playing);
        assert_eq!(carried.len(), 2);
        // "a" is bypassed, "b" is removed, "c" was already off, "d" is new.
        let saved = wired(
            vec![
                input("a", true, true),
                input("c", false, false),
                input("d", true, true),
            ],
            &[("a", true), ("c", true), ("d", true)],
        );
        let silenced = silenced_since(&carried, Some(&saved));
        assert_eq!(
            silenced
                .iter()
                .map(|(_, name)| name.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "b"],
            "a source that never played ('d') and one that was off ('c') are not named"
        );
        // Turning something on silences nothing.
        assert!(silenced_since(&carried, Some(&playing)).is_empty());
        // The save is the same however many refused saves came before: the
        // answer depends on the playing graph and the saved one only.
        assert_eq!(silenced_since(&carried, Some(&saved)), silenced);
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
            kept_graph_message(&names(&["mic"]), &[], false).unwrap(),
            "Some changes wait for Stop and Play. \"mic\" is silent now."
        );
        assert_eq!(
            kept_graph_message(&names(&["mic", "game"]), &[], false).unwrap(),
            "Some changes wait for Stop and Play. \"mic\" and \"game\" are silent now."
        );
        // Play refuses the held input, so Stop and Play is not promised.
        let held = kept_graph_message(&names(&["mic"]), &names(&["mic"]), false).unwrap();
        assert!(!held.contains("Stop and Play"), "{held}");
        assert_eq!(
            held,
            "Some changes wait. \"mic\" is silent now. Play will not start with \"mic\" off or bypassed. Turn it back on or remove it to apply the rest."
        );
        let several = kept_graph_message(&[], &names(&["mic", "game"]), false).unwrap();
        assert_eq!(
            several,
            "Some changes wait. Play will not start with \"mic\" and \"game\" off or bypassed. Turn them back on or remove them to apply the rest."
        );
        // Nothing silenced and nothing held: nothing to say.
        assert_eq!(kept_graph_message(&[], &[], false), None);
        assert_eq!(kept_graph_message(&[], &[], true), None);
        // A worker without per-input gates is silenced as a whole, and says so.
        assert_eq!(
            kept_graph_message(&names(&["mic"]), &[], true).unwrap(),
            "Some changes wait for Stop and Play. The whole route is silent now, because \"mic\" is off or bypassed."
        );
        assert_eq!(
            kept_graph_message(&names(&["mic", "tone"]), &[], true).unwrap(),
            "Some changes wait for Stop and Play. The whole route is silent now, because \"mic\" and \"tone\" are off or bypassed."
        );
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
