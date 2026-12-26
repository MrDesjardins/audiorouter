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
//! a whole, through their existing privacy mute, while a refused save has left
//! them playing an input the saved graph no longer plays. The two reasons are
//! kept apart: the user's privacy mute stays `self.privacy_muted`, the other is
//! `silenced_kept_graphs`, and a worker is muted while either holds.

use super::*;
use std::collections::HashSet;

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

/// Names of the sources the graph playing now carries (`previous`) that the
/// saved graph silences: gone, off, bypassed or disconnected. Only that
/// direction: a save that turns a source on waits for the restart it needs.
/// Without a previous graph every silent source of the save counts.
pub(crate) fn silenced_by_save(previous: Option<&Session>, saved: &Session) -> Vec<String> {
    let sources = |session: &Session| {
        session
            .nodes
            .iter()
            .filter(|node| audiorouter_engine::is_audio_source(node.kind))
            .cloned()
            .collect::<Vec<_>>()
    };
    match previous {
        // A removed source is only in `previous`, so walk that one.
        Some(previous) => sources(previous)
            .into_iter()
            .filter(|node| !input_is_silent(previous, &node.id) && input_is_silent(saved, &node.id))
            .map(|node| node.name)
            .collect(),
        None => sources(saved)
            .into_iter()
            .filter(|node| input_is_silent(saved, &node.id))
            .map(|node| node.name)
            .collect(),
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

impl ControlPlane {
    /// The commit warning for a refused save that left the old graph playing.
    /// `None` when nothing plays that the user could act on.
    #[cfg(windows)]
    pub(crate) fn kept_graph_warning(
        &self,
        session_id: &EntityId,
        silenced: &[String],
    ) -> Option<String> {
        if !self.native_worker_attached_to(session_id) {
            return None;
        }
        kept_graph_message(silenced, &self.inactive_inputs_held(session_id))
    }

    #[cfg(not(windows))]
    pub(crate) fn kept_graph_warning(
        &self,
        _session_id: &EntityId,
        _silenced: &[String],
    ) -> Option<String> {
        None
    }

    /// Whether a worker with one input is muted for this session: the user's
    /// privacy mute, or a refused save that left it playing a silenced input.
    pub(crate) fn worker_mute_for(&self, session_id: &EntityId) -> bool {
        self.privacy_muted || self.silenced_kept_graphs.contains(session_id)
    }

    /// A save that could not be applied live left the old graph playing. If
    /// that save silences an input the old graph carries, the one-input
    /// workers of the session go quiet until the route restarts. Returns the
    /// names of the inputs. The latch stays while later saves are refused too.
    pub(crate) fn note_kept_graph(
        &mut self,
        session_id: &EntityId,
        previous: Option<&Session>,
        saved: &Session,
    ) -> Vec<String> {
        let names = silenced_by_save(previous, saved);
        if !names.is_empty() {
            self.silenced_kept_graphs.insert(session_id.clone());
        }
        self.refresh_single_input_gates();
        names
    }

    /// The saved graph is playing (applied or restarted), or nothing plays:
    /// the old graph is gone, so is the reason to hold its workers quiet.
    pub(crate) fn clear_kept_graph(&mut self, session_id: &EntityId) {
        if self.silenced_kept_graphs.remove(session_id) {
            self.refresh_single_input_gates();
        }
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
    #[cfg(windows)]
    pub(crate) fn mute_silent_inputs(&mut self, session_id: &EntityId) {
        let Some(silent) = self.silent_worker_inputs(session_id) else {
            return;
        };
        if let Some(worker) = self.native_multi_input_worker.as_ref() {
            for id in &silent {
                if worker.input_muted(id) == Some(false) {
                    worker.set_input_muted(id, true);
                }
            }
        }
    }

    /// Make the worker's mutes exactly the silent set of the saved graph:
    /// mute what the save silences, open what it turns on. Call it after the
    /// publication outcome is known, so the open input never sounds before the
    /// graph that plays it, and again whenever a worker attaches.
    #[cfg(windows)]
    pub(crate) fn sync_silent_inputs(&mut self, session_id: &EntityId) {
        let Some(silent) = self.silent_worker_inputs(session_id) else {
            return;
        };
        if let Some(worker) = self.native_multi_input_worker.as_ref() {
            worker.sync_input_mutes(&silent);
        }
    }

    #[cfg(not(windows))]
    pub(crate) fn mute_silent_inputs(&mut self, _session_id: &EntityId) {}

    #[cfg(not(windows))]
    pub(crate) fn sync_silent_inputs(&mut self, _session_id: &EntityId) {}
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
    fn a_save_names_only_what_it_silences() {
        let before = wired(
            vec![
                input("a", true, false),
                input("b", true, false),
                input("c", false, false),
            ],
            &[("a", true), ("b", true), ("c", true)],
        );
        // "a" is bypassed, "b" is removed, "c" was already off.
        let after = wired(
            vec![input("a", true, true), input("c", false, false)],
            &[("a", true), ("c", true)],
        );
        assert_eq!(silenced_by_save(Some(&before), &after), names(&["a", "b"]));
        // Nothing playing to compare with: every silent source counts.
        assert_eq!(silenced_by_save(None, &after), names(&["a", "c"]));
        // Turning something on silences nothing.
        assert!(silenced_by_save(Some(&after), &before).is_empty());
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
