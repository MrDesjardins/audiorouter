//! A plugin that is off or bypassed in the saved session (review round 4b,
//! third review, item 3).
//!
//! The control layer keeps such a plugin in the graph with its flags turned on
//! and its bridge passing the audio dry, so that un-bypassing it later inserts
//! no stage. The compiler therefore sees an ordinary plugin, and the alignment
//! plan counted its own latency although none of it arrives: the audio is
//! only one quantum late (the worker's pipeline). A route with the same
//! microphone dry on one feed and through the plugin on another then played an
//! echo of the plugin's own latency (probe P8: copies at 128 and 368).
//!
//! The control layer now records the real flags before the rewrite and hands
//! them to `compile_native_paths_with_plugin_flags` (here its differential twin,
//! which does not refuse a dry copy beside a plugin: F42). These tests stand in for
//! the bridge with a worker that delays the audio exactly as the real one does
//! (a quantum always, the plugin's own latency only while it is active) and
//! look at where an impulse arrives.
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use audiorouter_domain::{EntityId, NodeKind, Session};
use audiorouter_engine::{
    compile_native_paths_with_plugin_flags_for_differential_tests as compile_native_paths_with_plugin_flags,
    AudioBlock, RealtimePluginProcessor, RuntimeGeneration,
};
use NodeKind::{Mixer, PhysicalInput as Mic, PhysicalOutput as Out, Plugin};

use crate::gaps::build;
use crate::graph::set_flags;
use crate::harness::FRAMES;

/// The plugin's own latency in the stand-in.
const OWN: usize = 240;

/// Delays like the runtime bridge: one quantum through the pipeline always,
/// the plugin's own latency on top only while the plugin processes. Reports
/// both figures the way the bridge does (`alignment_latency_samples` is the
/// active figure; `alignment_pipeline_samples` is what remains when off).
#[derive(Debug)]
struct Bridge {
    active: AtomicBool,
    held: Mutex<Vec<std::collections::VecDeque<f32>>>,
}

impl Bridge {
    fn new(active: bool) -> Arc<Self> {
        Arc::new(Self {
            active: AtomicBool::new(active),
            held: Mutex::new(Vec::new()),
        })
    }
}

impl RealtimePluginProcessor for Bridge {
    fn process(&self, block: &mut AudioBlock) {
        let delay = FRAMES
            + if self.active.load(Ordering::Acquire) {
                OWN
            } else {
                0
            };
        let mut held = self.held.lock().unwrap();
        if held.is_empty() {
            *held = (0..block.channels())
                .map(|_| std::iter::repeat_n(0.0, FRAMES).collect())
                .collect();
        }
        for channel in 0..block.channels() {
            let line = &mut held[channel];
            let samples = block.channel_mut(channel).unwrap();
            for sample in samples.iter_mut() {
                line.push_back(*sample);
                // The line holds `delay` frames; it can only grow when the
                // plugin is switched on, and the new frames are silence.
                while line.len() > delay + 1 {
                    line.pop_front();
                }
                while line.len() < delay + 1 {
                    line.push_front(0.0);
                }
                *sample = line.pop_front().unwrap();
            }
        }
    }

    fn latency_samples(&self) -> u32 {
        0
    }

    fn alignment_latency_samples(&self) -> u32 {
        (FRAMES + OWN) as u32
    }

    fn alignment_pipeline_samples(&self) -> u32 {
        FRAMES as u32
    }
}

/// The same microphone dry beside a plugin feeding two Mixers: the shape that
/// makes the planner delay the dry copy by the plugin's latency.
fn route(plugin_enabled: bool, plugin_bypass: bool) -> Session {
    let mut session = build(
        &[
            ("s", Mic),
            ("plug", Plugin),
            ("m", Mixer),
            ("m2", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "m"),
            ("s", "plug"),
            ("plug", "m"),
            ("m", "m2"),
            ("m2", "o"),
        ],
        &[],
    );
    set_flags(&mut session, "plug", plugin_enabled, plugin_bypass);
    session
}

/// What the control layer hands the compiler for `real`: the flags rewritten
/// on, and the plugin named when the saved flags had it off or bypassed
/// (`turn_plugin_on_for_compile`).
fn as_control_compiles(real: &Session) -> (Session, HashSet<EntityId>) {
    let mut session = real.clone();
    let mut inactive = HashSet::new();
    for node in session.nodes.iter_mut().filter(|node| node.kind == Plugin) {
        if !node.enabled || node.bypass {
            inactive.insert(node.id.clone());
        }
        node.enabled = true;
        node.bypass = false;
    }
    (session, inactive)
}

/// The frames at which an impulse on the microphone's left channel is heard at
/// the output, and the largest planned feed delay.
fn arrivals(
    session: &Session,
    inactive: &HashSet<EntityId>,
    bridge_active: bool,
) -> (Vec<usize>, usize) {
    let mut workers: HashMap<EntityId, Arc<dyn RealtimePluginProcessor>> = HashMap::new();
    workers.insert(EntityId::new("plug"), Bridge::new(bridge_active));
    let set = compile_native_paths_with_plugin_flags(
        session,
        RuntimeGeneration::new(1),
        &workers,
        &HashMap::new(),
        inactive,
    )
    .expect("the route compiles");
    let planned = set
        .planned_delays_for_differential_tests()
        .values()
        .copied()
        .max()
        .unwrap_or(0);
    let mut heard = Vec::new();
    for quantum in 0..8 {
        for path in set.paths() {
            let inputs: Vec<AudioBlock> = path
                .input_node_ids()
                .iter()
                .map(|_| {
                    let mut block = AudioBlock::new(2, FRAMES).unwrap();
                    if quantum == 0 {
                        block.channel_mut(0).unwrap()[0] = 1.0;
                    }
                    block
                })
                .collect();
            let mut scratch = AudioBlock::new(path.mixer_channels(), FRAMES).unwrap();
            let mut outputs = [AudioBlock::new(2, FRAMES).unwrap()];
            path.process(
                &inputs,
                &mut scratch,
                &mut outputs.iter_mut().collect::<Vec<_>>(),
            )
            .unwrap();
            heard.extend(
                outputs[0]
                    .channel(0)
                    .unwrap()
                    .iter()
                    .enumerate()
                    .filter(|(_, value)| value.abs() > 1e-6)
                    .map(|(frame, _)| quantum * FRAMES + frame),
            );
        }
    }
    (heard, planned)
}

#[test]
fn a_bypassed_plugin_with_its_own_latency_plays_no_echo() {
    // Saved: bypassed. Control compiles it on; the bridge passes dry.
    for (enabled, bypass) in [(true, true), (false, false), (false, true)] {
        let real = route(enabled, bypass);
        let (compiled, inactive) = as_control_compiles(&real);
        assert!(inactive.contains(&EntityId::new("plug")));
        let (heard, planned) = arrivals(&compiled, &inactive, false);
        assert_eq!(
            heard.len(),
            1,
            "enabled {enabled}, bypass {bypass}: one copy of the impulse, not an echo; heard at {heard:?}"
        );
        // The plugin copy takes the pipeline's quantum, so the dry copy waits
        // exactly that, and no more.
        assert_eq!(planned, FRAMES, "enabled {enabled}, bypass {bypass}");
        assert_eq!(heard[0], FRAMES, "one quantum through the pipeline");
    }
}

#[test]
fn an_active_plugin_is_still_lined_up_by_its_own_latency() {
    let real = route(true, false);
    let (compiled, inactive) = as_control_compiles(&real);
    assert!(inactive.is_empty());
    let (heard, planned) = arrivals(&compiled, &inactive, true);
    assert_eq!(heard.len(), 1, "one copy, heard at {heard:?}");
    assert_eq!(heard[0], FRAMES + OWN);
    assert_eq!(planned, FRAMES + OWN);
}

#[test]
fn bypassing_and_un_bypassing_a_plugin_live_recompiles_with_the_real_flags() {
    // A live bypass is a recompile of the saved session: the planner sees the
    // flags as saved each time, whatever the bridge's own switch says.
    for (bypassed, bridge_active) in [(false, true), (true, false), (false, true)] {
        let real = route(true, bypassed);
        let (compiled, inactive) = as_control_compiles(&real);
        let (heard, _) = arrivals(&compiled, &inactive, bridge_active);
        assert_eq!(
            heard,
            vec![if bypassed { FRAMES } else { FRAMES + OWN }],
            "bypass {bypassed}"
        );
    }
}

#[test]
fn the_planner_does_not_read_the_bridge_switch() {
    // Saved on, bridge momentarily inactive (a live change in flight): the
    // plan still counts the plugin as on, as the saved session says.
    let real = route(true, false);
    let (compiled, inactive) = as_control_compiles(&real);
    let (_, planned) = arrivals(&compiled, &inactive, false);
    assert_eq!(planned, FRAMES + OWN);
}
