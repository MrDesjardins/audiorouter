//! Comparing what the engine delivered with what the oracle expects.
//!
//! Three kinds of check, so that no row of an output goes unexamined:
//!
//! * **all sources at once** (`Runs::all`): every column carries its own
//!   constant (a Test Signal its sine). A row with no unpredictable tool in
//!   it is held to its exact value: every sample, or for a row with a Test
//!   Signal the mean and the RMS of the tone over the last quantum.
//! * **one source at a time, constant** (`Runs::per_source`): where a row has
//!   an unpredictable tool in it, each source is driven alone. Every column
//!   the model says is zero must give silence, and every column it knows must
//!   give exactly its value.
//! * **one source at a time, burst**: a column the model cannot predict must
//!   still have energy (a tool that outputs silence is caught).
//!
//! What cannot be checked is counted, never skipped quietly (`Counts`).
use audiorouter_domain::Session;

use crate::graph::{role, Role};
use crate::harness::{Drive, Run};
use crate::oracle::{columns, evaluate, Coef, Column, Model, Rules, Sig};

/// Absolute and relative tolerance: float rounding only. Levels are spread
/// 0.0007 apart at least, and the smallest factor in the matrix is 0.25 x 0.25.
const ABSOLUTE: f32 = 3.0e-5;
const RELATIVE: f32 = 5.0e-4;
/// A silent row must be this quiet.
const SILENCE: f32 = 1.0e-6;
/// A column the model cannot predict must carry at least this RMS in the
/// burst run (the burst's own RMS is about 0.002), times the known gains on
/// its way (see [`floor`]).
const ENERGY: f32 = 1.0e-4;

/// The least RMS a row with unpredictable contributions must carry: `ENERGY`
/// scaled by the weakest known gain before or after the unpredictable tool
/// (never raised above `ENERGY`). A fixed floor raised false alarms where
/// Mixer volumes and Gains already attenuate a source (seed 20261229).
fn floor<'a>(coefficients: impl IntoIterator<Item = &'a Coef>) -> f32 {
    ENERGY
        * coefficients
            .into_iter()
            .filter_map(|c| c.unknown_gain())
            .fold(1.0, f32::min)
}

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
    /// A source that should not reach the row did.
    Leak,
    /// A source that should reach the row did not.
    Silent,
}

#[derive(Clone, Debug)]
pub struct Mismatch {
    pub node: String,
    pub channel: usize,
    pub fault: Fault,
    /// `None` when the oracle could only say "something".
    pub want: Option<f32>,
    pub got: f32,
    /// Which run found it.
    pub run: String,
}

impl Mismatch {
    pub fn describe(&self) -> String {
        format!(
            "{} ch{}: {:?}, want {:?}, got {:.5} ({})",
            self.node, self.channel, self.fault, self.want, self.got, self.run
        )
    }
}

/// What was checked, so a test can assert the numbers and a layer that checks
/// nothing fails.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Counts {
    /// Rows held to an exact value in the all-sources run.
    pub exact: usize,
    /// Rows no all-sources check can hold (an unpredictable tool).
    pub unpredictable: usize,
    /// Per-source checks: a zero column that stayed silent, a known column
    /// that matched, an unknown column that had energy.
    pub per_source: usize,
    /// Rows no per-source check could hold either (a Test Signal beside the
    /// unpredictable tool).
    pub unjudged: usize,
    /// Outputs the engine did not build because they carry nothing.
    pub silent_dropped: usize,
}

impl Counts {
    pub fn judged(self) -> usize {
        self.exact + self.per_source
    }

    pub fn add(&mut self, other: Counts) {
        self.exact += other.exact;
        self.unpredictable += other.unpredictable;
        self.per_source += other.per_source;
        self.unjudged += other.unjudged;
        self.silent_dropped += other.silent_dropped;
    }
}

/// The runs a session needs: all sources at once, then, if any row cannot be
/// predicted, each capture source alone with a constant and with a burst.
#[derive(Clone)]
pub struct Runs {
    pub all: Run,
    pub all_drive: Drive,
    pub per_source: Vec<PerSource>,
    /// Only when a row holds both a Test Signal and an unpredictable tool:
    /// the same session with every capture source silent, so that the sound
    /// of the tone alone can be taken from a one-source run.
    pub baseline: Option<Run>,
}

#[derive(Clone)]
pub struct PerSource {
    pub source: String,
    pub constant: Run,
    pub constant_drive: Drive,
    pub burst: Run,
}

/// What a check found.
#[derive(Debug, Default)]
pub struct Findings {
    pub mismatches: Vec<Mismatch>,
    pub counts: Counts,
}

pub fn observed_ids(session: &Session) -> Vec<String> {
    session
        .nodes
        .iter()
        .filter(|node| matches!(role(node.kind), Role::Sink | Role::Recorder))
        .map(|node| node.id.as_str().to_owned())
        .collect()
}

/// Whether any observed row of `session` holds a tool the model cannot predict.
pub fn has_unpredictable_rows(session: &Session) -> bool {
    let mut model = Model::new(session, Rules::SPEC);
    observed_ids(session).iter().any(|id| {
        model
            .observed(id)
            .rows
            .iter()
            .flatten()
            .any(|c| matches!(c, Coef::Unknown(_)))
    })
}

fn mismatch(
    id: &str,
    channel: usize,
    fault: Fault,
    want: Option<f32>,
    got: f32,
    run: &str,
) -> Mismatch {
    Mismatch {
        node: id.to_owned(),
        channel,
        fault,
        want,
        got,
        run: run.to_owned(),
    }
}

fn tolerance(want: f32) -> f32 {
    ABSOLUTE + RELATIVE * want.abs()
}

fn mean(samples: &[f32]) -> f32 {
    samples.iter().sum::<f32>() / samples.len() as f32
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

fn tone_in(row: &[Coef], columns: &[Column]) -> bool {
    row.iter()
        .zip(columns)
        .any(|(coef, column)| column.tone.is_some() && !coef.is_zero())
}

/// Checks every sink and Recorder of `session` against the model with `rules`.
pub fn check(session: &Session, rules: Rules, runs: &Runs) -> Findings {
    check_ids(session, rules, runs, &observed_ids(session))
}

/// The same for the listed outputs only.
pub fn check_ids(session: &Session, rules: Rules, runs: &Runs, ids: &[String]) -> Findings {
    let mut findings = Findings::default();
    let columns = columns(session);
    let mut model = Model::new(session, rules);
    for id in ids {
        let expected = model.observed(id);
        check_finite(id, runs, &mut findings);
        check_all(id, &expected, &columns, runs, &mut findings);
        for per in &runs.per_source {
            check_source(
                id,
                &expected,
                &columns,
                per,
                runs.baseline.as_ref(),
                &mut findings,
            );
        }
    }
    findings
}

/// Every sample of every run of one output is a number, bursts included: a
/// NaN in a run that is only held to "has energy" must not pass.
fn check_finite(id: &str, runs: &Runs, findings: &mut Findings) {
    let mut streams = vec![("all", runs.all.stream(id))];
    for per in &runs.per_source {
        streams.push(("constant", per.constant.stream(id)));
        streams.push(("burst", per.burst.stream(id)));
    }
    if let Some(baseline) = &runs.baseline {
        streams.push(("silent", baseline.stream(id)));
    }
    for (name, stream) in streams {
        let Some(stream) = stream else { continue };
        for (channel, samples) in stream.iter().enumerate() {
            if let Some(bad) = samples.iter().copied().find(|sample| !sample.is_finite()) {
                findings.mismatches.push(mismatch(
                    id,
                    channel,
                    Fault::NotFinite,
                    None,
                    bad,
                    &format!("{name}, every quantum"),
                ));
                return;
            }
        }
    }
}

fn check_all(id: &str, expected: &Sig, columns: &[Column], runs: &Runs, findings: &mut Findings) {
    let Some(block) = runs.all.last().get(id) else {
        // An output that is off, bypassed or unfed need not exist.
        if expected.has_audio() {
            findings
                .mismatches
                .push(mismatch(id, 0, Fault::MissingOutput, None, 0.0, "all"));
        } else {
            findings.counts.silent_dropped += 1;
        }
        return;
    };
    if block.len() != expected.rows.len() {
        findings.mismatches.push(mismatch(
            id,
            0,
            Fault::Channels,
            Some(expected.rows.len() as f32),
            block.len() as f32,
            "all",
        ));
        return;
    }
    for (channel, (samples, row)) in block.iter().zip(&expected.rows).enumerate() {
        if let Some(bad) = samples.iter().copied().find(|sample| !sample.is_finite()) {
            findings
                .mismatches
                .push(mismatch(id, channel, Fault::NotFinite, None, bad, "all"));
            continue;
        }
        let Some(want) = evaluate(row, columns, &runs.all_drive.values) else {
            findings.counts.unpredictable += 1;
            // A tone through a tool whose gain is open must still be heard.
            if tone_in(row, columns) && rms(samples) < floor(row) {
                findings.mismatches.push(mismatch(
                    id,
                    channel,
                    Fault::Silent,
                    None,
                    rms(samples),
                    "all, tone",
                ));
            }
            continue;
        };
        findings.counts.exact += 1;
        if tone_in(row, columns) {
            let dc = mean(samples);
            let ac = (rms(samples).powi(2) - dc * dc).max(0.0).sqrt();
            let want_ac = want.ac.abs() / std::f32::consts::SQRT_2;
            if (dc - want.dc).abs() > tolerance(want.dc) {
                findings.mismatches.push(mismatch(
                    id,
                    channel,
                    Fault::Level,
                    Some(want.dc),
                    dc,
                    "all, mean",
                ));
            } else if (ac - want_ac).abs() > ABSOLUTE + 2.0e-3 * want_ac {
                findings.mismatches.push(mismatch(
                    id,
                    channel,
                    Fault::Level,
                    Some(want_ac),
                    ac,
                    "all, tone RMS",
                ));
            }
        } else if let Some(got) = samples
            .iter()
            .copied()
            .find(|sample| (sample - want.dc).abs() > tolerance(want.dc))
        {
            findings.mismatches.push(mismatch(
                id,
                channel,
                Fault::Level,
                Some(want.dc),
                got,
                "all",
            ));
        }
    }
}

/// One capture source driven alone: every row with an unpredictable tool.
fn check_source(
    id: &str,
    expected: &Sig,
    columns: &[Column],
    per: &PerSource,
    runs_baseline: Option<&Run>,
    findings: &mut Findings,
) {
    let mine: Vec<usize> = columns
        .iter()
        .enumerate()
        .filter(|(_, column)| column.node.as_str() == per.source)
        .map(|(index, _)| index)
        .collect();
    let constant = per.constant.stream(id);
    let burst = per.burst.stream(id);
    for (channel, row) in expected.rows.iter().enumerate() {
        if !row.iter().any(|c| matches!(c, Coef::Unknown(_))) {
            continue;
        }
        // A Test Signal cannot be silenced by driving only one source, so the
        // sound of this source is what changed from the run with every source
        // silent. A column the model says is zero must change nothing: the
        // output stream is the same as the tone alone. (A column that is
        // known or unknown cannot be held to a value: the row stays counted
        // as `unjudged`, and the all-sources run checked that it is heard.)
        if tone_in(row, columns) {
            findings.counts.unjudged += 1;
            let zero_here = mine.iter().all(|index| row[*index].is_zero());
            if zero_here {
                let tone_alone = runs_baseline.and_then(|run| run.stream(id));
                if let (Some(alone), Some(with)) = (tone_alone.as_ref(), constant.as_ref()) {
                    if let (Some(alone), Some(with)) = (alone.get(channel), with.get(channel)) {
                        if let Some(index) = alone
                            .iter()
                            .zip(with)
                            .position(|(a, b)| (a - b).abs() > SILENCE)
                        {
                            findings.mismatches.push(mismatch(
                                id,
                                channel,
                                Fault::Leak,
                                Some(alone[index]),
                                with[index],
                                &format!("{} alone beside a tone", per.source),
                            ));
                        }
                    }
                }
            }
            continue;
        }
        let theirs: Vec<Coef> = mine.iter().map(|index| row[*index]).collect();
        let unknown_from_here = theirs.iter().any(|c| matches!(c, Coef::Unknown(_)));
        if unknown_from_here {
            // Energy: a tool that outputs silence, or loses the source, fails.
            let heard = burst
                .as_ref()
                .and_then(|stream| stream.get(channel))
                .map_or(0.0, |samples| rms(samples));
            findings.counts.per_source += 1;
            if heard < floor(&theirs) {
                findings.mismatches.push(mismatch(
                    id,
                    channel,
                    Fault::Silent,
                    None,
                    heard,
                    &format!("{} alone, burst", per.source),
                ));
            }
        } else {
            // Exact: zero columns silent, known columns at their level.
            let mut want = 0.0;
            for index in &mine {
                if let Coef::Val(factor) = row[*index] {
                    want += factor * per.constant_drive.values[*index];
                }
            }
            let last = constant
                .as_ref()
                .and_then(|stream| stream.get(channel))
                .map(|samples| &samples[samples.len() - crate::harness::FRAMES..]);
            findings.counts.per_source += 1;
            let Some(last) = last else {
                if want != 0.0 {
                    findings.mismatches.push(mismatch(
                        id,
                        channel,
                        Fault::MissingOutput,
                        Some(want),
                        0.0,
                        &format!("{} alone", per.source),
                    ));
                }
                continue;
            };
            let allowed = if want == 0.0 {
                SILENCE
            } else {
                tolerance(want)
            };
            if let Some(got) = last
                .iter()
                .copied()
                .find(|sample| !sample.is_finite() || (sample - want).abs() > allowed)
            {
                let fault = if want == 0.0 {
                    Fault::Leak
                } else {
                    Fault::Level
                };
                findings.mismatches.push(mismatch(
                    id,
                    channel,
                    fault,
                    Some(want),
                    got,
                    &format!("{} alone", per.source),
                ));
            }
        }
    }
}

#[cfg(test)]
mod floor_tests {
    use super::*;

    /// Seed 20261229: a source heard at 0.00009 through a Gain and two Mixers
    /// and a Pitch is not silent; the floor follows the known gains.
    #[test]
    fn the_energy_floor_follows_the_known_gain_before_an_unpredictable_tool() {
        assert_eq!(floor(&[Coef::Unknown(1.0)]), ENERGY);
        assert_eq!(floor(&[Coef::Zero, Coef::Val(0.5)]), ENERGY);
        let weak = floor(&[Coef::Unknown(0.25 * 0.25 * 0.5), Coef::Unknown(0.9)]);
        assert!((weak - ENERGY * 0.03125).abs() < 1.0e-9, "{weak}");
        // Never above the fixed floor, whatever the gain.
        assert_eq!(floor(&[Coef::Unknown(4.0)]), ENERGY);
        // A silent unpredictable row still fails: the floor stays above zero.
        assert!(0.0 < floor(&[Coef::Unknown(0.01)]));
    }
}
