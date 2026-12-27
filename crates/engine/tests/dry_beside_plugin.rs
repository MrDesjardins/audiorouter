//! A dry copy of an input beside the same input through a Plugin card (F42).
//!
//! A plugin bridge keeps its audio in a worker pipeline whose depth is fixed for
//! the whole run (`PipelineDepth::Fixed(n)`, n = ceil(source packet frames /
//! 128), so 4 for the 480-frame packets of a normal device) and reports that as
//! `alignment_latency_samples`. The alignment planner therefore delays the dry
//! copy by exactly that figure, and the Mixer (or Input Switch) sums two copies
//! of the same sound that are in step. This suite plays a stand-in plugin that
//! delays by a fixed number of whole quanta, like a bridge at `Fixed(n)`, and
//! applies the null test: the output must be the source delayed by the figure,
//! sample for sample (two copies summed, so `2 * s[n - D]`, or one copy through
//! an Input Switch).
//!
//! Every case is played through a `RealtimeMixerFanout` in device-sized passes:
//! a 480-frame packet is 3 or 4 quanta back to back (4, 4, 4, 3), then nothing
//! until the next packet; one-quantum passes are played too. The depths are 1
//! (a single quantum in flight), 4 (the normal device) and 8 (a 1024-frame
//! packet). The shapes are one Mixer, two connected Mixers, an Input Switch
//! (either side selected) and a side-chain plugin beside its dry copy; each is
//! played steady, with the plugin bypassed in the saved session, across live
//! edits, and across Hold-to-compare (bypass, then release).
//!
//! What this does not cover: the real bridge's worker process (the plugin-host
//! suites `pipeline_depth`, `sidechain_depth` and `pipeline_delay` play that),
//! and the control layer's choice of depth from the source packet
//! (`crates/control/src/plugin_depth.rs` tests). Here the depth is an input.
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
use audiorouter_engine::{
    compile_native_paths_with_plugin_flags, compile_native_paths_with_plugins_and_audio,
    AudioBlock, AudioBlockRing, CompiledPathSet, RealtimeMixerFanout, RealtimePluginProcessor,
    RuntimeGeneration,
};

const FRAMES: usize = 128;
const EXACT: f32 = 1e-5;
/// Pipeline depths, in quanta: one in flight, a 480-frame device, a 1024-frame
/// device.
const DEPTHS: [usize; 3] = [1, 4, 8];
/// Quanta handed over per device pass: a 480-frame packet gives 4, 4, 4, 3
/// (480 = 3.75 quanta); and the paced one-quantum case.
const PASSES: [&[usize]; 2] = [&[4, 4, 4, 3], &[1]];

/// Delays every block by `depth` whole quanta (plus `extra` more while it is
/// active) and reports that as its fixed figure, like a plugin bridge with a
/// constant pipeline depth. The output of call `k` is the input of call
/// `k - delay`, whatever the flag did in between, so a test can say exactly
/// which source quantum each output quantum carries.
#[derive(Debug)]
struct Bridge {
    depth: usize,
    /// The plugin's own latency in quanta, added only while it is active.
    extra: usize,
    active: AtomicBool,
    /// Whether the plugin needs a side-chain key to play (a real worker with
    /// an auxiliary bus does; without a key it outputs silence).
    keyed: bool,
    history: Mutex<Vec<Vec<Vec<f32>>>>,
}

impl Bridge {
    fn new(depth: usize, extra: usize, keyed: bool) -> Arc<Self> {
        Arc::new(Self {
            depth,
            extra,
            active: AtomicBool::new(true),
            keyed,
            history: Mutex::new(Vec::new()),
        })
    }

    fn emit(&self, block: &mut AudioBlock) {
        let delay = self.depth
            + if self.active.load(Ordering::Acquire) {
                self.extra
            } else {
                0
            };
        let mut history = self.history.lock().unwrap();
        let channels = block.channels();
        history.push(
            (0..channels)
                .map(|channel| block.channel(channel).unwrap().to_vec())
                .collect(),
        );
        let wanted = (history.len() - 1).checked_sub(delay);
        for channel in 0..channels {
            let out = block.channel_mut(channel).unwrap();
            match wanted {
                Some(index) => out.copy_from_slice(&history[index][channel]),
                None => out.fill(0.0),
            }
        }
    }
}

impl RealtimePluginProcessor for Bridge {
    fn process(&self, block: &mut AudioBlock) {
        if self.keyed {
            block.clear();
        } else {
            self.emit(block);
        }
    }

    fn process_with_sidechain(&self, main: &mut AudioBlock, key: Option<&AudioBlock>) {
        if key.is_none() {
            main.clear();
        } else {
            self.emit(main);
        }
    }

    fn latency_samples(&self) -> u32 {
        ((self.depth + self.extra) * FRAMES) as u32
    }

    fn alignment_latency_samples(&self) -> u32 {
        ((self.depth + self.extra) * FRAMES) as u32
    }

    fn alignment_pipeline_samples(&self) -> u32 {
        (self.depth * FRAMES) as u32
    }
}

fn port(name: &str, direction: PortDirection) -> Port {
    Port {
        name: name.into(),
        direction,
        channels: 2,
    }
}

fn node(id: &str, kind: NodeKind) -> Node {
    let ports = match kind {
        NodeKind::PhysicalInput => vec![port("out", PortDirection::Output)],
        NodeKind::PhysicalOutput => vec![port("in", PortDirection::Input)],
        NodeKind::InputSwitch => vec![
            port("a", PortDirection::Input),
            port("b", PortDirection::Input),
            port("out", PortDirection::Output),
        ],
        _ => vec![
            port("in", PortDirection::Input),
            port("out", PortDirection::Output),
        ],
    };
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

/// `"sw.a"` names a destination port; a bare ID means the node's only input.
fn edge(source: &str, destination: &str) -> Edge {
    let (node, port) = destination.split_once('.').unwrap_or((destination, "in"));
    Edge {
        id: EntityId::new(format!("{source}->{destination}")),
        source_node: EntityId::new(source),
        source_port: "out".into(),
        destination_node: EntityId::new(node),
        destination_port: port.into(),
        matrix: vec![1.0, 0.0, 0.0, 1.0],
        enabled: true,
    }
}

fn session(id: &str, nodes: &[(&str, NodeKind)], edges: &[(&str, &str)]) -> Session {
    Session {
        id: EntityId::new(id),
        name: id.into(),
        schema_version: 1,
        revision: 1,
        nodes: nodes.iter().map(|(id, kind)| node(id, *kind)).collect(),
        edges: edges.iter().map(|(from, to)| edge(from, to)).collect(),
    }
}

/// The routes: `s` dry beside `s` through the plugin `p`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    /// Both copies reach one Mixer.
    OneMixer,
    /// A first Mixer takes both copies and feeds a second one with a mic `t`.
    TwoMixers,
    /// Dry on the Input Switch's side a, plugin on side b; a is selected.
    SwitchDry,
    /// The same switch with the plugin side selected.
    SwitchPlugin,
    /// As `OneMixer`, the plugin has a side-chain keyed by the input `k`.
    Keyed,
}

const SHAPES: [Shape; 5] = [
    Shape::OneMixer,
    Shape::TwoMixers,
    Shape::SwitchDry,
    Shape::SwitchPlugin,
    Shape::Keyed,
];

impl Shape {
    fn session(self) -> Session {
        let id = format!("dry-beside-plugin-{self:?}");
        match self {
            Shape::OneMixer => session(
                &id,
                &[
                    ("s", NodeKind::PhysicalInput),
                    ("p", NodeKind::Plugin),
                    ("m", NodeKind::Mixer),
                    ("o", NodeKind::PhysicalOutput),
                ],
                &[("s", "p"), ("p", "m"), ("s", "m"), ("m", "o")],
            ),
            Shape::TwoMixers => session(
                &id,
                &[
                    ("s", NodeKind::PhysicalInput),
                    ("t", NodeKind::PhysicalInput),
                    ("p", NodeKind::Plugin),
                    ("m1", NodeKind::Mixer),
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
            ),
            Shape::SwitchDry | Shape::SwitchPlugin => {
                let mut session = session(
                    &id,
                    &[
                        ("s", NodeKind::PhysicalInput),
                        ("p", NodeKind::Plugin),
                        ("sw", NodeKind::InputSwitch),
                        ("o", NodeKind::PhysicalOutput),
                    ],
                    &[("s", "p"), ("s", "sw.a"), ("p", "sw.b"), ("sw", "o")],
                );
                let selected = if self == Shape::SwitchDry { "a" } else { "b" };
                session
                    .nodes
                    .iter_mut()
                    .find(|node| node.id.as_str() == "sw")
                    .unwrap()
                    .parameters
                    .insert("selected".into(), serde_json::json!(selected));
                session
            }
            Shape::Keyed => {
                let mut session = session(
                    &id,
                    &[
                        ("s", NodeKind::PhysicalInput),
                        ("k", NodeKind::PhysicalInput),
                        ("p", NodeKind::Plugin),
                        ("m", NodeKind::Mixer),
                        ("o", NodeKind::PhysicalOutput),
                    ],
                    &[
                        ("s", "p"),
                        ("k", "p.sidechain"),
                        ("p", "m"),
                        ("s", "m"),
                        ("m", "o"),
                    ],
                );
                session
                    .nodes
                    .iter_mut()
                    .find(|node| node.id.as_str() == "p")
                    .unwrap()
                    .ports
                    .push(port("sidechain", PortDirection::Input));
                session
            }
        }
    }

    fn keyed(self) -> bool {
        self == Shape::Keyed
    }

    /// The output at frame `n` when the plugin copy is `delay` frames behind
    /// the source and the dry copy's line has been empty since frame `since`.
    fn expected(self, n: usize, delay: usize, since: usize) -> f32 {
        let wet = noise("s", n as i64 - delay as i64);
        let dry = if n >= since + delay { wet } else { 0.0 };
        match self {
            Shape::OneMixer | Shape::Keyed => wet + dry,
            // The second Mixer takes an unrelated mic, which the shared-source
            // rule leaves undelayed.
            Shape::TwoMixers => wet + dry + noise("t", n as i64),
            Shape::SwitchDry => dry,
            Shape::SwitchPlugin => wet,
        }
    }
}

/// Deterministic noise per source and frame, in `[-0.25, 0.25)`, zero before
/// the start; a copy a single frame out of step cannot match it.
fn noise(source: &str, frame: i64) -> f32 {
    if frame < 0 {
        return 0.0;
    }
    let mut x = frame as u64 ^ source.bytes().fold(0u64, |a, b| a * 131 + u64::from(b)) << 40;
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    ((x >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.5
}

/// The block source `id` delivers for quantum `quantum`. Both channels carry
/// the same noise: the Mixers' identity matrices keep them apart anyway, and
/// the check reads the left channel.
fn source_block(id: &str, quantum: usize) -> AudioBlock {
    let mut block = AudioBlock::new(2, FRAMES).unwrap();
    for channel in 0..2 {
        for (frame, sample) in block.channel_mut(channel).unwrap().iter_mut().enumerate() {
            *sample = noise(id, (quantum * FRAMES + frame) as i64);
        }
    }
    block
}

/// A route as the control layer hands it to the compiler: the plugin's flags
/// already on, named in `inactive` when it is really off or bypassed.
#[derive(Clone)]
struct Publish {
    session: Session,
    inactive: bool,
}

fn compile(publish: &Publish, bridge: &Arc<Bridge>) -> CompiledPathSet {
    let workers: HashMap<EntityId, Arc<dyn RealtimePluginProcessor>> = [(
        EntityId::new("p"),
        Arc::clone(bridge) as Arc<dyn RealtimePluginProcessor>,
    )]
    .into_iter()
    .collect();
    let inactive: HashSet<EntityId> = if publish.inactive {
        [EntityId::new("p")].into_iter().collect()
    } else {
        HashSet::new()
    };
    compile_native_paths_with_plugin_flags(
        &publish.session,
        RuntimeGeneration::new(1),
        &workers,
        &Default::default(),
        &inactive,
    )
    .unwrap_or_else(|error| panic!("{} is refused: {error:?}", publish.session.id.as_str()))
}

/// What a played run left, and when each live edit took effect.
struct Played {
    left: Vec<f32>,
    /// The quantum before which each `edits` entry was applied.
    applied: Vec<usize>,
}

/// Plays `quanta` quanta in device passes of `pass` quanta (cycled). Each edit
/// is applied at the first pass boundary at or after its quantum: the bridge's
/// processing flag first, then the recompiled graph, with no audio between
/// them, as one control-thread service pass does.
fn play(
    first: &Publish,
    bridge: &Arc<Bridge>,
    pass: &[usize],
    quanta: usize,
    edits: &[(usize, Publish)],
) -> Played {
    bridge.active.store(!first.inactive, Ordering::Release);
    let set = compile(first, bridge);
    let input_ids: Vec<String> = set
        .input_node_ids()
        .iter()
        .map(|id| id.as_str().to_string())
        .collect();
    let channels = vec![2; input_ids.len()];
    let mut fanout = RealtimeMixerFanout::from_paths(set, 8, &channels, FRAMES).expect("a fanout");
    let ring = AudioBlockRing::new(8, 2, FRAMES).expect("a ring");
    let mut played = Played {
        left: Vec::new(),
        applied: Vec::new(),
    };
    let mut quantum = 0;
    let mut passes = pass.iter().cycle();
    while quantum < quanta {
        while let Some((at, publish)) = edits.get(played.applied.len()) {
            if *at > quantum {
                break;
            }
            bridge.active.store(!publish.inactive, Ordering::Release);
            fanout
                .replace_paths(compile(publish, bridge))
                .expect("a live edit of the same shape");
            played.applied.push(quantum);
        }
        let count = *passes.next().unwrap();
        for step in 0..count {
            for (index, id) in input_ids.iter().enumerate() {
                fanout
                    .try_submit_input(
                        index,
                        fanout.generation(),
                        &source_block(id, quantum + step),
                    )
                    .expect("input room");
            }
        }
        for _ in 0..count {
            fanout.process_once(&[&ring]).expect("a quantum");
        }
        while let Some(block) = ring.try_receive() {
            played.left.extend_from_slice(block.channel(0).unwrap());
            let _ = ring.try_recycle(block);
        }
        quantum += count;
    }
    played
}

/// Every frame of `played` must equal `expected(n)` to within float rounding,
/// from frame `from` on, and the route must not be silent (a null test against
/// silence proves nothing).
fn assert_null(label: &str, played: &Played, from: usize, expected: impl Fn(usize) -> f32) {
    let mut heard = 0.0f32;
    for (n, &got) in played.left.iter().enumerate().skip(from) {
        let want = expected(n);
        heard = heard.max(want.abs());
        assert!(
            (got - want).abs() <= EXACT,
            "{label}: frame {n} (quantum {}, offset {}) is {got}, expected {want}",
            n / FRAMES,
            n % FRAMES
        );
    }
    assert!(heard > 0.05, "{label}: the route played nothing to compare");
}

fn passes_label(pass: &[usize]) -> String {
    format!("passes of {pass:?}")
}

fn steady(shape: Shape, depth: usize, pass: &[usize], inactive: bool, extra: usize) {
    let bridge = Bridge::new(depth, extra, shape.keyed());
    let delay = (depth + if inactive { 0 } else { extra }) * FRAMES;
    let publish = Publish {
        session: shape.session(),
        inactive,
    };
    let played = play(&publish, &bridge, pass, depth + 40, &[]);
    assert_null(
        &format!(
            "{shape:?}, depth {depth}, {}, inactive {inactive}",
            passes_label(pass)
        ),
        &played,
        0,
        |n| shape.expected(n, delay, 0),
    );
}

/// The one-Mixer shape, as the product compiles it.
#[test]
fn one_mixer_a_dry_copy_beside_a_plugin_stays_in_step() {
    for depth in [1, 2, 4, 8] {
        let bridge = Bridge::new(depth, 0, false);
        let set = compile_native_paths_with_plugins_and_audio(
            &Shape::OneMixer.session(),
            RuntimeGeneration::new(1),
            &[(
                EntityId::new("p"),
                Arc::clone(&bridge) as Arc<dyn RealtimePluginProcessor>,
            )]
            .into_iter()
            .collect(),
            &Default::default(),
        )
        .expect("the one-Mixer route is accepted");
        assert_eq!(set.paths().len(), 1);
        steady(Shape::OneMixer, depth, PASSES[0], false, 0);
    }
}

/// The null: the dry copy against a unity plugin, in every shape, at the three
/// depths, in 480-frame passes and in one-quantum passes.
#[test]
fn the_dry_copy_and_a_unity_plugin_null_at_every_depth_in_every_shape() {
    for shape in SHAPES {
        for depth in DEPTHS {
            for pass in PASSES {
                steady(shape, depth, pass, false, 0);
            }
        }
    }
}

/// A plugin that adds its own latency (one more quantum) while it is active:
/// the dry copy waits for the sum.
#[test]
fn a_plugin_with_its_own_latency_is_lined_up_by_the_sum() {
    for shape in SHAPES {
        for depth in DEPTHS {
            for pass in PASSES {
                steady(shape, depth, pass, false, 1);
            }
        }
    }
}

/// A plugin that is bypassed in the saved session still runs in the graph and
/// passes the audio dry through the same pipeline: the dry copy waits for the
/// pipeline only, not for the plugin's own latency.
#[test]
fn a_bypassed_plugin_beside_its_dry_copy_stays_in_step() {
    for shape in SHAPES {
        for depth in DEPTHS {
            for pass in PASSES {
                steady(shape, depth, pass, true, 1);
            }
        }
    }
}

/// A live edit that recompiles the route (a plugin setting, a republish with
/// nothing changed) restarts the dry copy's line: the plugin copy plays on from
/// its own pipeline, the dry copy is silent for one delay, and then the two
/// are in step again. Nothing is ever out of step.
#[test]
fn a_live_edit_restarts_the_dry_copy_and_the_two_copies_come_back_in_step() {
    for shape in SHAPES {
        for depth in DEPTHS {
            for pass in PASSES {
                let bridge = Bridge::new(depth, 0, shape.keyed());
                let delay = depth * FRAMES;
                let first = Publish {
                    session: shape.session(),
                    inactive: false,
                };
                let mut edited = first.clone();
                edited
                    .session
                    .nodes
                    .iter_mut()
                    .find(|node| node.id.as_str() == "p")
                    .unwrap()
                    .parameters
                    .insert("passThroughAllowed".into(), serde_json::json!(true));
                let edits = [(12, edited), (30, first.clone())];
                let played = play(&first, &bridge, pass, depth + 50, &edits);
                assert_eq!(played.applied.len(), 2);
                let label = format!("{shape:?}, depth {depth}, {}", passes_label(pass));
                let starts = [0, played.applied[0] * FRAMES, played.applied[1] * FRAMES];
                assert_null(&label, &played, 0, |n| {
                    let since = *starts.iter().filter(|&&start| start <= n).last().unwrap();
                    shape.expected(n, delay, since)
                });
            }
        }
    }
}

/// Hold-to-compare: the plugin is bypassed for the comparison and released
/// afterwards. While held the plugin's own latency is gone (the figure drops to
/// the pipeline depth) and the dry copy follows; on release both go back, and
/// the copies are in step again after one delay.
#[test]
fn hold_to_compare_keeps_the_two_copies_in_step_both_ways() {
    for shape in SHAPES {
        for depth in DEPTHS {
            for pass in PASSES {
                let bridge = Bridge::new(depth, 1, shape.keyed());
                let live = Publish {
                    session: shape.session(),
                    inactive: false,
                };
                let held = Publish {
                    session: shape.session(),
                    inactive: true,
                };
                let edits = [(14, held), (34, live.clone())];
                let played = play(&live, &bridge, pass, depth + 60, &edits);
                assert_eq!(played.applied.len(), 2);
                let label = format!("{shape:?}, depth {depth}, {}", passes_label(pass));
                let (hold, release) = (played.applied[0] * FRAMES, played.applied[1] * FRAMES);
                assert_null(&label, &played, 0, |n| {
                    if n < hold {
                        shape.expected(n, (depth + 1) * FRAMES, 0)
                    } else if n < release {
                        shape.expected(n, depth * FRAMES, hold)
                    } else {
                        shape.expected(n, (depth + 1) * FRAMES, release)
                    }
                });
            }
        }
    }
}
