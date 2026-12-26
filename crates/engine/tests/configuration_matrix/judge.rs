//! Judges one session: plays it through the multi-path compiler, holds the
//! audio against the oracle, and holds any refusal against the gap table.
use std::collections::{BTreeMap, BTreeSet};

use audiorouter_domain::Session;

use crate::gaps::{entry_for, ENTRIES};
use crate::harness::{drive_all, play_multi, Drive};
use crate::refusal::{analyse, Reason};
use crate::verdict;

/// How one session turned out.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Judgement {
    /// It played and every judged channel is what the model expects.
    Played { judged: usize },
    /// It was refused, and these gap or intended entries say why.
    Refused { entries: BTreeSet<&'static str> },
    /// It broke a rule of the matrix.
    Failed(Failure),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Failure {
    /// Refused, with no entry that explains it.
    Unexplained(String),
    /// Played, but not what the model expects.
    WrongAudio(String),
    /// Played, though an entry says it is refused (a gap closed, or too broad).
    PlaysDespiteEntry(Vec<&'static str>),
    /// Played, though a refusal was never expected, but the engine's ID list
    /// disagrees with the session (see `verdict`).
    Other(String),
}

impl Failure {
    /// A short class name; a shrunk session must keep it.
    pub fn class(&self) -> &'static str {
        match self {
            Failure::Unexplained(_) => "unexplained refusal",
            Failure::WrongAudio(_) => "wrong audio",
            Failure::PlaysDespiteEntry(_) => "plays despite entry",
            Failure::Other(_) => "other",
        }
    }
}

/// Entries whose predicate holds for `session`, with the gaps first.
pub fn matching_entries(session: &Session) -> BTreeSet<&'static str> {
    let analysis = analyse(session);
    analysis
        .global
        .iter()
        .chain(analysis.components.iter().flatten())
        .map(|reason: &Reason| entry_for(*reason).id)
        .collect()
}

pub fn judge(session: &Session) -> Judgement {
    judge_with(session, &drive_all(session))
}

pub fn judge_with(session: &Session, drive: &Drive) -> Judgement {
    let entries = matching_entries(session);
    match play_multi(session, drive) {
        Err(error) => {
            if entries.is_empty() {
                Judgement::Failed(Failure::Unexplained(error))
            } else {
                Judgement::Refused { entries }
            }
        }
        Ok(outputs) => {
            if !entries.is_empty() {
                return Judgement::Failed(Failure::PlaysDespiteEntry(
                    entries.into_iter().collect(),
                ));
            }
            let findings = verdict::check(session, drive, &outputs);
            if findings.mismatches.is_empty() {
                Judgement::Played {
                    judged: findings.judged,
                }
            } else {
                Judgement::Failed(Failure::WrongAudio(
                    findings
                        .mismatches
                        .iter()
                        .map(verdict::Mismatch::describe)
                        .collect::<Vec<_>>()
                        .join("; "),
                ))
            }
        }
    }
}

/// Counts of what a batch of sessions turned out to be.
#[derive(Debug, Default)]
pub struct Tally {
    pub graphs: u64,
    pub played: u64,
    /// Played graphs with at least one channel judged (not all opaque).
    pub judged_channels: u64,
    pub refused: BTreeMap<&'static str, u64>,
    /// The smallest failing session of each class, with its judgement.
    pub failures: BTreeMap<&'static str, (Session, Failure)>,
    pub failure_count: u64,
}

impl Tally {
    pub fn record(&mut self, session: &Session) {
        self.graphs += 1;
        match judge(session) {
            Judgement::Played { judged } => {
                self.played += 1;
                self.judged_channels += judged as u64;
            }
            Judgement::Refused { entries } => {
                for id in entries {
                    *self.refused.entry(id).or_default() += 1;
                }
            }
            Judgement::Failed(failure) => {
                self.failure_count += 1;
                let size = |s: &Session| s.nodes.len() + s.edges.len();
                let class = failure.class();
                let smaller = self
                    .failures
                    .get(class)
                    .is_none_or(|(kept, _)| size(session) < size(kept));
                if smaller {
                    self.failures.insert(class, (session.clone(), failure));
                }
            }
        }
    }

    pub fn merge(&mut self, other: Tally) {
        self.graphs += other.graphs;
        self.played += other.played;
        self.judged_channels += other.judged_channels;
        self.failure_count += other.failure_count;
        for (id, count) in other.refused {
            *self.refused.entry(id).or_default() += count;
        }
        for (class, (session, failure)) in other.failures {
            let size = |s: &Session| s.nodes.len() + s.edges.len();
            let smaller = self
                .failures
                .get(class)
                .is_none_or(|(kept, _)| size(&session) < size(kept));
            if smaller {
                self.failures.insert(class, (session, failure));
            }
        }
    }

    /// Fails the test, printing the smallest failing session as JSON.
    pub fn assert_clean(&self, what: &str) {
        if self.failure_count == 0 {
            return;
        }
        let mut message = format!(
            "{what}: {} of {} graphs failed\n",
            self.failure_count, self.graphs
        );
        for (class, (session, failure)) in &self.failures {
            message.push_str(&format!(
                "-- {class}: {failure:?}\n   {}\n{}\n",
                crate::graph::describe(session),
                serde_json::to_string(session).unwrap()
            ));
        }
        panic!("{message}");
    }
}

/// Entries that no graph of a batch matched, for the "an entry matches
/// nothing" rule.
pub fn unmatched(refused: &BTreeMap<&'static str, u64>) -> Vec<&'static str> {
    ENTRIES
        .iter()
        .map(|entry| entry.id)
        .filter(|id| !refused.contains_key(id))
        .collect()
}
