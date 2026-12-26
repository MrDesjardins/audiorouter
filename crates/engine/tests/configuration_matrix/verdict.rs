//! Comparing what the engine delivered with what the oracle expects.
use audiorouter_domain::Session;
use std::collections::BTreeSet;

use crate::graph::{role, Role};
use crate::harness::{Drive, Outputs};
use crate::oracle::{evaluate, Model};

/// Absolute and relative tolerance. The levels differ by at least 0.005, so
/// this separates every combination of sources while allowing float rounding.
const ABSOLUTE: f32 = 2.0e-4;
const RELATIVE: f32 = 2.0e-3;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Fault {
    /// The node should carry audio but the compiled graph has no such output.
    MissingOutput,
    /// The output has the wrong number of channels.
    Channels,
    /// A sample is NaN or infinite.
    NotFinite,
    /// The level is wrong: the sound is silent, leaked, swapped or scaled.
    Level,
}

#[derive(Clone, Debug)]
pub struct Mismatch {
    pub node: String,
    pub channel: usize,
    pub fault: Fault,
    /// `None` when the oracle could only say "something".
    pub want: Option<f32>,
    pub got: f32,
}

impl Mismatch {
    pub fn describe(&self) -> String {
        format!(
            "{} ch{}: {:?}, want {:?}, got {:.5}",
            self.node, self.channel, self.fault, self.want, self.got
        )
    }
}

/// What a check found.
#[derive(Debug, Default)]
pub struct Findings {
    pub mismatches: Vec<Mismatch>,
    /// Questions the graph depends on; these nodes were not judged.
    pub disputed: BTreeSet<&'static str>,
    /// How many outputs were judged against an exact value.
    pub judged: usize,
}

/// Checks every sink and Recorder of `session` against the oracle.
/// `outputs` holds the engine's last quantum per output node.
pub fn check(session: &Session, drive: &Drive, outputs: &Outputs) -> Findings {
    let mut findings = Findings::default();
    let mut model = Model::new(session);
    let observed = session
        .nodes
        .iter()
        .filter(|node| matches!(role(node.kind), Role::Sink | Role::Recorder))
        .map(|node| node.id.as_str().to_owned())
        .collect::<Vec<_>>();
    for id in observed {
        let expected = model.observed(&id);
        if !expected.disputed.is_empty() {
            findings.disputed.extend(expected.disputed.iter().copied());
            continue;
        }
        let Some(block) = outputs.get(&id) else {
            // An output that is off, bypassed or unfed need not exist.
            if expected.has_audio() {
                findings.mismatches.push(Mismatch {
                    node: id,
                    channel: 0,
                    fault: Fault::MissingOutput,
                    want: None,
                    got: 0.0,
                });
            }
            continue;
        };
        if block.len() != expected.rows.len() {
            findings.mismatches.push(Mismatch {
                node: id,
                channel: 0,
                fault: Fault::Channels,
                want: Some(expected.rows.len() as f32),
                got: block.len() as f32,
            });
            continue;
        }
        for (channel, (samples, row)) in block.iter().zip(&expected.rows).enumerate() {
            if let Some(bad) = samples.iter().copied().find(|sample| !sample.is_finite()) {
                findings.mismatches.push(Mismatch {
                    node: id.clone(),
                    channel,
                    fault: Fault::NotFinite,
                    want: None,
                    got: bad,
                });
                continue;
            }
            let Some(want) = evaluate(row, &drive.values) else {
                continue;
            };
            findings.judged += 1;
            let tolerance = ABSOLUTE + RELATIVE * want.abs();
            if let Some(got) = samples
                .iter()
                .copied()
                .find(|sample| (sample - want).abs() > tolerance)
            {
                findings.mismatches.push(Mismatch {
                    node: id.clone(),
                    channel,
                    fault: Fault::Level,
                    want: Some(want),
                    got,
                });
            }
        }
    }
    findings
}
