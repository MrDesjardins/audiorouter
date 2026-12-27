//! The control plane's side of the pipeline watch (`pipeline_watch`): read
//! the counters of a playing route's plugin bridges, and carry out the step
//! the watch asks for with the existing live replacement.
//!
//! A step is a republish of the route's own saved graph with every plugin
//! bridge restarted one quantum deeper. It is the live edit a plugin save
//! uses (`LiveEdit::ParametersOnly`: sources keep playing, a bridge of
//! another depth is not reused), with no commit, revision or undo entry, so
//! the saved graph is untouched. The old graph keeps playing if the new one
//! cannot be built.

use std::collections::HashSet;
use std::time::Duration;

use audiorouter_engine::{INTERNAL_SAMPLE_RATE_HZ, PROCESSING_QUANTUM_FRAMES};

use crate::pipeline_watch::{Action, Counters, PipelineWatch, Verdict};
use crate::*;

/// How often the counters are read: a service pass is about a millisecond,
/// and the windows are a second.
const SAMPLE_EVERY: Duration = Duration::from_millis(100);

/// One processing quantum at the engine's rate: 2.667 ms.
fn quantum() -> Duration {
    Duration::from_micros(
        PROCESSING_QUANTUM_FRAMES as u64 * 1_000_000 / u64::from(INTERNAL_SAMPLE_RATE_HZ),
    )
}

/// What the plugin cards and the status report of a route say about its
/// pipeline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PipelineReport {
    /// Quanta each plugin bridge of the route holds in flight now.
    pub(crate) depth_quanta: u32,
    /// Of those, the ones added because results arrived late.
    pub(crate) added_quanta: u32,
    pub(crate) verdict: Option<Verdict>,
}

impl PipelineReport {
    /// `ok` while nothing was added, `deepened` once the route holds more
    /// than its packet asked for, else the verdict.
    pub(crate) fn state(&self) -> &'static str {
        match self.verdict {
            Some(verdict) => verdict.label(),
            None if self.added_quanta > 0 => "deepened",
            None => "ok",
        }
    }
}

impl ControlPlane {
    /// The pipeline of a route's plugins as the watch sees it now.
    pub(crate) fn pipeline_report(&self, session_id: &EntityId) -> PipelineReport {
        let watch = self.pipeline_watches.get(session_id);
        PipelineReport {
            depth_quanta: self.route_depth(session_id),
            added_quanta: watch.map_or(0, PipelineWatch::extra),
            verdict: watch.and_then(PipelineWatch::verdict),
        }
    }

    /// The pipeline figures of one plugin node for status telemetry: the
    /// route's depth and what the watch did, and this bridge's own counters
    /// of results that were due and results that were late (warm-up and the
    /// quanta after a reset are not among them). `null` when the node has no
    /// live bridge.
    pub(crate) fn plugin_pipeline_json(&self, session_id: &EntityId, node_id: &EntityId) -> Value {
        let Ok(bridge) = self.plugin_live_bridge(session_id, node_id) else {
            return Value::Null;
        };
        let health = bridge.pipeline_health();
        let report = self.pipeline_report(session_id);
        json!({
            "state": report.state(),
            "depthQuanta": report.depth_quanta,
            "addedQuanta": report.added_quanta,
            "dueResults": health.due_calls,
            "lateResults": health.due_misses,
            "roundTripMs": (f64::from(health.round_trip_micros) / 100.0).round() / 10.0,
        })
    }

    /// One look at every playing route that has plugins. Called by every
    /// service pass; it reads counters a few times a second and acts only
    /// from the top-level pass, never from one nested in a request handler
    /// (those run in the middle of plugin starts and edits).
    pub(crate) fn service_pipeline_watch(&mut self, now: Instant) {
        if self.audio_service_nesting > 0 {
            return;
        }
        if self
            .pipeline_watch_sampled_at
            .is_some_and(|at| now.duration_since(at) < SAMPLE_EVERY)
        {
            return;
        }
        self.pipeline_watch_sampled_at = Some(now);
        let running: Vec<EntityId> = self
            .runtimes
            .iter()
            .filter(|(_, runtime)| runtime.state() == RuntimeState::Running)
            .map(|(id, _)| id.clone())
            .collect();
        // A route that stopped takes what the watch learned with it.
        self.pipeline_watches.retain(|id, _| running.contains(id));
        for id in running {
            self.watch_route(&id, now);
        }
    }

    fn watch_route(&mut self, session_id: &EntityId, now: Instant) {
        // The cable route compiles once at start and refuses a republish: it
        // has nothing to act with, so it keeps its depth and says nothing.
        #[cfg(windows)]
        if self.cable_route_session() == Some(session_id) {
            return;
        }
        let Ok(saved) = self.get_session(session_id) else {
            return;
        };
        let nodes: Vec<(EntityId, String)> = saved
            .nodes
            .iter()
            .filter(|node| node.enabled && audiorouter_engine::hosts_plugin_worker(node.kind))
            .map(|node| {
                let identity = format!(
                    "{}|{}|{}",
                    node.id.as_str(),
                    node.parameters
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    node.parameters
                        .get("fingerprint")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                (node.id.clone(), identity)
            })
            .collect();
        if nodes.is_empty() {
            self.pipeline_watches.remove(session_id);
            return;
        }
        let mut counters = Counters::default();
        let mut counted = HashSet::new();
        let mut blocked = false;
        for (node_id, _) in &nodes {
            let Ok(bridge) = self.plugin_live_bridge(session_id, node_id) else {
                // A bridge that is not there yet (a start in progress).
                blocked = true;
                continue;
            };
            if matches!(
                bridge.worker_state(),
                audiorouter_plugin_host::WorkerState::Failed
                    | audiorouter_plugin_host::WorkerState::Quarantined
            ) || bridge.silenced_for_unchanged_audio()
            {
                // Lateness is not the problem of a plugin that is down.
                blocked = true;
                continue;
            }
            if !counted.insert(bridge.identity()) {
                continue;
            }
            let health = bridge.pipeline_health();
            counters.due_calls += health.due_calls;
            counters.due_misses += health.due_misses;
            counters.round_trip_micros = counters.round_trip_micros.max(health.round_trip_micros);
            counters.bridges += 1;
        }
        if counters.bridges == 0 {
            return;
        }
        let identities = nodes.into_iter().map(|(_, identity)| identity).collect();
        self.judge_route(session_id, now, counters, identities, blocked);
    }

    /// Feed one reading of a route's counters to its watch, and carry out
    /// what it asks for. `blocked`: a bridge is down or still starting.
    pub(crate) fn judge_route(
        &mut self,
        session_id: &EntityId,
        now: Instant,
        counters: Counters,
        identities: Vec<String>,
        blocked: bool,
    ) {
        let start_depth = self.route_pipeline(session_id).depth();
        // Muted audio, a held comparison, a graph that is not the saved one
        // and a plugin that is down all make late results unremarkable, and a
        // replacement then would apply what was refused or lose the mute.
        let gated = blocked
            || self.privacy_muted
            || self.session_is_unsaved_preview(session_id)
            || self.session_is_recording(session_id)
            || self.comparison.contains_key(session_id)
            || self.live_graph_stale.contains(session_id);
        let watch = self
            .pipeline_watches
            .entry(session_id.clone())
            .or_insert_with(|| PipelineWatch::new(start_depth));
        watch.note_plugins(identities, start_depth);
        watch.set_start_depth(start_depth);
        if gated {
            watch.restart_window();
            return;
        }
        match watch.observe(now, counters, quantum()) {
            Action::Nothing | Action::Conclude(_) => {}
            Action::Deepen { .. } => self.deepen_route(session_id),
        }
    }

    /// Restart the route's plugin bridges at the depth the watch now holds.
    /// A refusal undoes the step and ends the watch with a verdict; the old
    /// graph keeps playing.
    fn deepen_route(&mut self, session_id: &EntityId) {
        let outcome = self.republish_route_deeper(session_id);
        if outcome.is_err() {
            if let Some(watch) = self.pipeline_watches.get_mut(session_id) {
                watch.step_refused(Verdict::CouldNotDeepen);
            }
        }
    }

    fn republish_route_deeper(&mut self, session_id: &EntityId) -> Result<(), ControlError> {
        let generation = self
            .runtimes
            .get(session_id)
            .filter(|runtime| runtime.state() == RuntimeState::Running)
            .map(FakeRuntime::generation)
            .ok_or(ControlError::Internal("watched route is not running"))?;
        // What the plugins' windows hold is saved first, as Stop does: the
        // new bridges start from the latest capture.
        self.capture_playing_plugin_states(session_id);
        let previous = self.get_session(session_id)?.clone();
        let published = self.republish_running_native_graph(
            session_id,
            generation,
            LiveEdit::ParametersOnly,
            Some(&previous),
            None,
        );
        // The gates follow the saved graph, whatever became of the swap.
        self.sync_silent_inputs(session_id);
        match published? {
            Some(_) => Ok(()),
            None => Err(ControlError::Internal("no native route plays this session")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_names_its_state_in_the_words_the_schema_lists() {
        let report = |added, verdict| PipelineReport {
            depth_quanta: 4 + added,
            added_quanta: added,
            verdict,
        };
        assert_eq!(report(0, None).state(), "ok");
        assert_eq!(report(2, None).state(), "deepened");
        for (verdict, label) in [
            (Verdict::PluginTooSlow, "pluginTooSlow"),
            (Verdict::StillLate, "stillLate"),
            (Verdict::CouldNotDeepen, "couldNotDeepen"),
        ] {
            assert_eq!(report(1, Some(verdict)).state(), label);
            // Every state is one the output schema accepts.
            let schema = crate::api_output_schema::diagnostics_output_schema().to_string();
            assert!(schema.contains(label), "{label}");
        }
    }

    #[test]
    fn a_node_with_no_live_bridge_has_no_pipeline_figures() {
        let plane = ControlPlane::default();
        assert_eq!(
            plane.plugin_pipeline_json(&EntityId::new("s"), &EntityId::new("n")),
            Value::Null
        );
    }
}
