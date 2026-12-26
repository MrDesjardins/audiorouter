//! Judges one session: plays it through the multi-path compiler, holds the
//! audio against the oracle, and holds any refusal against the gap table.
use std::collections::{BTreeMap, BTreeSet};

use audiorouter_domain::Session;

use crate::gaps::{entry_for, ENTRIES};
use crate::graph::{is_generator, role, Role};
use crate::harness::{drive_all, play_multi, play_single, Drive};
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
    /// The single-chain compiler refused or mis-played a straight chain.
    SingleChain(String),
    /// Anything else a layer wants to report.
    Other(String),
}

impl Failure {
    /// A short class name; a shrunk session must keep it.
    pub fn class(&self) -> &'static str {
        match self {
            Failure::Unexplained(_) => "unexplained refusal",
            Failure::WrongAudio(_) => "wrong audio",
            Failure::PlaysDespiteEntry(_) => "plays despite entry",
            Failure::SingleChain(_) => "single-chain compiler",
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
    judge_full(session, drive).0
}

/// The judgement of the multi-path compiler, then of the single-chain
/// compiler where the session is a straight chain.
pub fn judge_full(session: &Session, drive: &Drive) -> (Judgement, Single) {
    let judgement = judge_multi(session, drive);
    let single = single_chain(session, drive);
    if matches!(judgement, Judgement::Failed(_)) {
        return (judgement, single);
    }
    // The single-chain compiler has the same two gaps as the multi-path one,
    // for a Mixer, switch or output turned to bypass (F7, F8), whatever else
    // is in the chain. That is the whole of what it may refuse.
    let expected_refusal = single_chain_gap(session);
    let judgement = match &single {
        Single::Wrong(error) => Judgement::Failed(Failure::SingleChain(error.clone())),
        Single::Refused(error) if !expected_refusal => Judgement::Failed(Failure::SingleChain(
            format!("single-chain compiler refused a straight chain: {error}"),
        )),
        Single::Played if expected_refusal => Judgement::Failed(Failure::SingleChain(
            "single-chain compiler plays a chain F7/F8 say it refuses".to_owned(),
        )),
        _ => judgement,
    };
    (judgement, single)
}

fn judge_multi(session: &Session, drive: &Drive) -> Judgement {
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

/// Whether `session` is what the single-chain compiler takes: one device
/// input, then tools, Mixers or switches each fed by the one before, then one
/// output, all enabled connections, every port the same width. Everything
/// else is not its job (it is the multi-path compiler's).
pub fn straight_chain(session: &Session) -> bool {
    let count = session.nodes.len();
    if count < 2 || session.edges.len() != count - 1 || session.edges.iter().any(|e| !e.enabled) {
        return false;
    }
    let widths: BTreeSet<u8> = session
        .nodes
        .iter()
        .flat_map(|node| node.ports.iter().map(|port| port.channels))
        .collect();
    if widths.len() != 1 {
        return false;
    }
    let mut next: BTreeMap<&str, &str> = BTreeMap::new();
    let mut fed: BTreeSet<&str> = BTreeSet::new();
    for edge in &session.edges {
        if next
            .insert(edge.source_node.as_str(), edge.destination_node.as_str())
            .is_some()
            || !fed.insert(edge.destination_node.as_str())
        {
            return false;
        }
    }
    let mut starts = session
        .nodes
        .iter()
        .filter(|node| !fed.contains(node.id.as_str()));
    let (Some(start), None) = (starts.next(), starts.next()) else {
        return false;
    };
    if role(start.kind) != Role::Source || is_generator(start.kind) {
        return false;
    }
    let mut current = start.id.as_str();
    let mut length = 1;
    while let Some(following) = next.get(current) {
        current = following;
        length += 1;
        let kind = crate::graph::find(session, current).kind;
        let last = !next.contains_key(current);
        let allowed = if last {
            role(kind) == Role::Sink
        } else {
            matches!(role(kind), Role::Tool | Role::Mixer | Role::InputSwitch)
        };
        if !allowed {
            return false;
        }
    }
    length == count
}

/// F7 or F8 for the single-chain compiler: a Mixer, switch or output that is
/// bypassed, in a straight chain.
pub fn single_chain_gap(session: &Session) -> bool {
    straight_chain(session)
        && session.nodes.iter().any(|node| {
            node.enabled
                && node.bypass
                && matches!(
                    role(node.kind),
                    Role::Mixer | Role::InputSwitch | Role::Sink
                )
        })
}

/// What the single-chain compiler did with a session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Single {
    /// Not a straight chain: not its job.
    NotAChain,
    Played,
    Refused(String),
    Wrong(String),
}

/// Plays a straight chain through the single-chain compiler and holds it
/// against the oracle.
pub fn single_chain(session: &Session, drive: &Drive) -> Single {
    if !straight_chain(session) {
        return Single::NotAChain;
    }
    match play_single(session, drive) {
        Err(error) => Single::Refused(error),
        Ok(outputs) => {
            let findings = verdict::check(session, drive, &outputs);
            if findings.mismatches.is_empty() {
                Single::Played
            } else {
                Single::Wrong(format!(
                    "single-chain compiler played wrong audio: {}",
                    findings
                        .mismatches
                        .iter()
                        .map(verdict::Mismatch::describe)
                        .collect::<Vec<_>>()
                        .join("; ")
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
    /// Straight chains also played through the single-chain compiler.
    pub single_chain: u64,
    /// Straight chains the single-chain compiler refused (F7/F8 only).
    pub single_refused: u64,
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
        let drive = drive_all(session);
        let (judgement, single) = judge_full(session, &drive);
        match single {
            Single::NotAChain => {}
            Single::Refused(_) => self.single_refused += 1,
            Single::Played | Single::Wrong(_) => self.single_chain += 1,
        }
        match judgement {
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
        self.single_chain += other.single_chain;
        self.single_refused += other.single_refused;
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
