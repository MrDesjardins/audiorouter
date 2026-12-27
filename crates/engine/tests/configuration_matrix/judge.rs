//! Judges one session: plays it through the multi-path compiler, holds the
//! audio against the oracle, and holds any refusal against the gap table.
//!
//! The rules, in order:
//!
//! * A processing error is never a refusal; only a compile error can be one.
//! * A refusal needs an entry whose reason is found *in the path the engine
//!   names*, and the error kind must be one that reason may produce.
//! * Every path that has no reason is played alone and must play, exactly.
//! * What plays is held to the model with the decisions (`Rules::SPEC`); where
//!   a named quirk applies the engine must match the model with the quirk, and
//!   a graph that matches the decisions instead is a closed gap.
//! * Where the single-chain compiler also accepts the graph, its sound is held
//!   to the decisions too, and, if no quirk applies, to the multi-path sound.
//! * A graph where nothing was judged fails.
use std::collections::{BTreeMap, BTreeSet};

use audiorouter_domain::{NodeKind, Session};

use crate::gaps::{allowed_kinds, entry_for};
use crate::graph::{find, is_generator, port_width, role, Role};
use crate::harness::{
    drive_all, drive_only, play_multi, play_single, single_endpoint_pair, Drive, RunError, Signal,
};
use crate::oracle::{Coef, Model, Rules};
use crate::refusal::{analyse, Analysis, Reason};
use crate::verdict::{self, Counts, PerSource, Runs};

/// How one session turned out.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Judgement {
    /// It played and everything judged is what the model expects.
    Played {
        counts: Counts,
        /// Quirks that applied (W1...), each shown to match the engine.
        quirks: BTreeSet<&'static str>,
    },
    /// It was refused, and these gap or intended entries say why.
    Refused {
        entries: BTreeSet<&'static str>,
        /// What the paths without a reason did when played alone.
        counts: Counts,
    },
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
    /// The single-chain compiler refused, mis-played or disagreed.
    SingleChain(String),
    /// The audio failed while it ran: never a refusal.
    Processing(String),
    /// A quirk applies but the engine matches the decisions: close the entry.
    ClosedQuirk(String),
    /// It played, and not one row could be held to a value.
    NothingJudged(String),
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
            Failure::Processing(_) => "processing error",
            Failure::ClosedQuirk(_) => "closed quirk",
            Failure::NothingJudged(_) => "nothing judged",
            Failure::Other(_) => "other",
        }
    }

    /// The same failure with its text removed, so a shrinker can ask whether a
    /// smaller graph fails *the same way* (class and, where there is one, the
    /// entry or fault named).
    pub fn signature(&self) -> String {
        match self {
            Failure::PlaysDespiteEntry(entries) => format!("{}: {entries:?}", self.class()),
            Failure::WrongAudio(text) | Failure::SingleChain(text) | Failure::ClosedQuirk(text) => {
                // The fault kind and run, not the numbers.
                let kinds = text
                    .split("; ")
                    .filter_map(|part| part.split_once(": ").map(|(_, rest)| rest))
                    .filter_map(|rest| rest.split(',').next())
                    .collect::<BTreeSet<_>>();
                format!("{}: {kinds:?}", self.class())
            }
            // A refusal or a processing error: the kind of error and the path
            // it names, so a shrunk graph cannot drift to a different refusal.
            Failure::Unexplained(text) | Failure::Processing(text) => {
                format!(
                    "{}: {} at {}",
                    self.class(),
                    error_kind(text),
                    error_start(text)
                )
            }
            _ => self.class().to_owned(),
        }
    }
}

/// The error variant a failure text names (`UnsupportedPath`, `ShapeMismatch`,
/// ...), or `unknown`.
fn error_kind(text: &str) -> &'static str {
    [
        "InvalidGraph",
        "UnsupportedTopology",
        "UnsupportedPath",
        "ShapeMismatch",
    ]
    .into_iter()
    .find(|kind| text.contains(kind))
    .unwrap_or("unknown")
}

/// The node the engine names as the start of the path it refused
/// (`starting at "x"`), or `no named start`.
fn error_start(text: &str) -> String {
    // The text is a `Debug` rendering, so the quotes may arrive escaped.
    text.split_once("starting at ")
        .map(|(_, rest)| rest.trim_start_matches(['\\', '"']))
        .and_then(|rest| rest.split(['\\', '"']).next())
        .filter(|name| !name.is_empty())
        .map_or_else(|| "no named start".to_owned(), str::to_owned)
}

#[cfg(test)]
mod signature_tests {
    use super::Failure;

    #[test]
    fn a_refusal_signature_names_the_error_kind_and_the_start() {
        let a = Failure::Unexplained(
            "UnsupportedPath(\"path 2 (starting at \\\"x\\\") reads...\")".into(),
        );
        let b = Failure::Unexplained(
            "UnsupportedPath(\"path 1 (starting at \\\"y\\\") reads...\")".into(),
        );
        let c = Failure::Unexplained("UnsupportedTopology".into());
        assert_ne!(a.signature(), b.signature());
        assert_ne!(a.signature(), c.signature());
        assert!(a.signature().contains("UnsupportedPath"));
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
    judge_full(session).0
}

/// What the single-chain compiler did with a session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Single {
    /// Not one device input and one output: not its job.
    NotApplicable,
    /// It accepted, and its sound was checked.
    Played {
        compared: bool,
    },
    /// It played something the decisions do not describe, and a named entry
    /// says exactly what (F25).
    Gap(&'static str),
    /// It refused, and the entries (F7/F8, or "not a straight chain") allow it.
    Refused,
    Wrong(String),
}

/// The judgement of the multi-path compiler, then of the single-chain
/// compiler where the session has one device input and one output.
pub fn judge_full(session: &Session) -> (Judgement, Single) {
    let (judgement, multi) = judge_multi(session);
    if matches!(judgement, Judgement::Failed(_)) {
        return (judgement, Single::NotApplicable);
    }
    let single = judge_single(session, multi.as_ref(), &judgement);
    if let Single::Wrong(error) = &single {
        return (
            Judgement::Failed(Failure::SingleChain(error.clone())),
            single,
        );
    }
    (judgement, single)
}

/// The paths of `session` and the reasons each has.
fn path_reasons(analysis: &Analysis) -> Vec<(&Vec<String>, BTreeSet<Reason>)> {
    analysis
        .groups
        .iter()
        .zip(&analysis.components)
        .map(|(group, reasons)| {
            let mut all = analysis.global.clone();
            all.extend(reasons.iter().copied());
            (group, all)
        })
        .collect()
}

/// One path of `session` as a session of its own.
fn path_session(session: &Session, group: &[String]) -> Session {
    let mut copy = session.clone();
    copy.nodes
        .retain(|node| group.iter().any(|id| id == node.id.as_str()));
    copy.edges.retain(|edge| {
        group.iter().any(|id| id == edge.source_node.as_str())
            && group.iter().any(|id| id == edge.destination_node.as_str())
    });
    copy
}

pub(crate) enum Play {
    Played {
        counts: Counts,
        quirks: BTreeSet<&'static str>,
        runs: Runs,
    },
    Refused(RunError),
    Failed(Failure),
}

/// The all-sources run, and where a row cannot be predicted one constant and
/// one burst run per capture source.
pub fn gather_runs(session: &Session) -> Result<Runs, RunError> {
    let drive = drive_all(session);
    let all = play_multi(session, &drive)?;
    let mut per_source = Vec::new();
    if verdict::has_unpredictable_rows(session) {
        for node in session
            .nodes
            .iter()
            .filter(|n| role(n.kind) == Role::Source && n.kind != NodeKind::TestSignal)
        {
            let id = node.id.as_str();
            let constant_drive = drive_only(session, id, Signal::Constant);
            let burst_drive = drive_only(session, id, Signal::Burst);
            let constant = play_multi(session, &constant_drive).map_err(|e| alone(id, e))?;
            let burst = play_multi(session, &burst_drive).map_err(|e| alone(id, e))?;
            per_source.push(PerSource {
                source: id.to_owned(),
                constant,
                constant_drive,
                burst,
            });
        }
    }
    // A tone beside an unpredictable tool: the tone alone, for the leak check.
    let baseline =
        if !per_source.is_empty() && session.nodes.iter().any(|n| n.kind == NodeKind::TestSignal) {
            let silent = Drive {
                values: vec![0.0; drive.values.len()],
                signal: Signal::Constant,
            };
            Some(play_multi(session, &silent).map_err(|e| alone("silence", e))?)
        } else {
            None
        };
    Ok(Runs {
        all,
        all_drive: drive,
        per_source,
        baseline,
    })
}

fn alone(id: &str, error: RunError) -> RunError {
    match error {
        RunError::Process(text) => RunError::Process(format!("{id} alone: {text}")),
        other => other,
    }
}

/// Plays `session` fully and holds the result to the model.
pub(crate) fn play_and_check(session: &Session) -> Play {
    let runs = match gather_runs(session) {
        Ok(runs) => runs,
        Err(error) if error.is_compile() => return Play::Refused(error),
        Err(error) => return Play::Failed(Failure::Processing(error.to_string())),
    };
    let applicable = applicable_quirks(session);
    let rules = applicable
        .iter()
        .fold(Rules::SPEC, |all, (_, rules)| all.union(*rules));
    let findings = verdict::check(session, rules, &runs);
    if !findings.mismatches.is_empty() {
        let text = describe(&findings.mismatches);
        if !applicable.is_empty()
            && verdict::check(session, Rules::SPEC, &runs)
                .mismatches
                .is_empty()
        {
            return Play::Failed(Failure::ClosedQuirk(format!(
                "{} apply here but the engine matches the decisions: {text}",
                applicable
                    .iter()
                    .map(|(id, _)| *id)
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        return Play::Failed(Failure::WrongAudio(text));
    }
    if findings.counts.judged() == 0 && !session.edges.is_empty() {
        // A played route with nothing held to a value proves nothing, unless
        // every output is silent and not built, or the only audio is a tone
        // through a tool whose gain the decisions leave open (counted as
        // `unjudged` or `unpredictable`: such a row can only be shown to play;
        // see the plan).
        if findings.counts.silent_dropped == 0
            && findings.counts.unjudged == 0
            && findings.counts.unpredictable == 0
        {
            return Play::Failed(Failure::NothingJudged(format!("{:?}", findings.counts)));
        }
    }
    Play::Played {
        counts: findings.counts,
        quirks: applicable.iter().map(|(id, _)| *id).collect(),
        runs,
    }
}

fn describe(mismatches: &[verdict::Mismatch]) -> String {
    mismatches
        .iter()
        .map(verdict::Mismatch::describe)
        .collect::<Vec<_>>()
        .join("; ")
}

/// The expected rows of every observed output under `rules`.
fn model_rows(session: &Session, rules: Rules) -> Vec<(String, Vec<Vec<Coef>>)> {
    let mut model = Model::new(session, rules);
    verdict::observed_ids(session)
        .into_iter()
        .map(|id| {
            let rows = model.observed(&id).rows;
            (id, rows)
        })
        .collect()
}

/// The quirks that change what `session` should carry.
fn applicable_quirks(session: &Session) -> Vec<(&'static str, Rules)> {
    let spec = model_rows(session, Rules::SPEC);
    Rules::each()
        .into_iter()
        .filter(|(_, rules)| model_rows(session, *rules) != spec)
        .collect()
}

fn judge_multi(session: &Session) -> (Judgement, Option<Runs>) {
    let analysis = analyse(session);
    let entries = matching_entries(session);
    match play_and_check(session) {
        // F32, F34: a known failure while processing, on the path that has
        // it and nowhere else.
        Play::Failed(Failure::Processing(text)) => {
            match excuse_processing(session, &analysis, &text, &play_and_check) {
                Ok(counts) => (Judgement::Refused { entries, counts }, None),
                Err(failure) => (Judgement::Failed(failure), None),
            }
        }
        Play::Failed(failure) => (Judgement::Failed(failure), None),
        Play::Played {
            counts,
            quirks,
            runs,
        } => {
            if !entries.is_empty() {
                return (
                    Judgement::Failed(Failure::PlaysDespiteEntry(entries.into_iter().collect())),
                    None,
                );
            }
            (Judgement::Played { counts, quirks }, Some(runs))
        }
        Play::Refused(error) => (judge_refusal(session, &analysis, entries, &error), None),
    }
}

/// Whether a failure while processing is the documented one (F32, F34): the
/// error must be a `ShapeMismatch`, it must come from a path that carries the
/// reason (played alone it fails the same way), and every other path must
/// play, alone, exactly. Returns what those other paths were judged as.
pub(crate) fn excuse_processing(
    session: &Session,
    analysis: &Analysis,
    text: &str,
    play: &dyn Fn(&Session) -> Play,
) -> Result<Counts, Failure> {
    let failure = |why: &str| Failure::Processing(format!("{text} ({why})"));
    if !text.contains("ShapeMismatch") {
        return Err(failure("only a ShapeMismatch is documented"));
    }
    let unfed_switch = |group: &[String]| {
        group.iter().any(|id| {
            let node = find(session, id);
            role(node.kind) == Role::OutputSwitch
                && !session
                    .edges
                    .iter()
                    .any(|e| e.enabled && e.destination_node.as_str() == id)
        })
    };
    let mut counts = Counts::default();
    let mut found = false;
    for (group, reasons) in analysis.groups.iter().zip(&analysis.components) {
        let carries = reasons.contains(&Reason::RecorderIntoNarrowSwitch)
            || (analysis.global.contains(&Reason::UnfedNarrowSwitch) && unfed_switch(group));
        match (carries, play(&path_session(session, group))) {
            (true, Play::Failed(Failure::Processing(again))) if again.contains("ShapeMismatch") => {
                found = true;
            }
            (true, _) => return Err(failure("the path with the reason does not fail alone")),
            (false, Play::Played { counts: c, .. }) => counts.add(c),
            (false, Play::Failed(other)) => return Err(other),
            (false, Play::Refused(error)) => {
                return Err(failure(&format!("another path is refused alone: {error}")))
            }
        }
    }
    if found {
        Ok(counts)
    } else {
        Err(failure("no path carries a reason for it"))
    }
}

fn judge_refusal(
    session: &Session,
    analysis: &Analysis,
    entries: BTreeSet<&'static str>,
    error: &RunError,
) -> Judgement {
    if entries.is_empty() {
        return Judgement::Failed(Failure::Unexplained(error.to_string()));
    }
    let paths = path_reasons(analysis);
    let RunError::Compile { kind, start, .. } = error else {
        unreachable!("only a compile error reaches here");
    };
    // The path the engine names must be one that has a reason, and the reason
    // must be able to produce this kind of error.
    let named: Vec<&BTreeSet<Reason>> = match start {
        Some(name) => paths
            .iter()
            .filter(|(group, _)| {
                group
                    .iter()
                    .any(|id| find_name(session, id) == name.as_str())
            })
            .map(|(_, reasons)| reasons)
            .collect(),
        None => paths.iter().map(|(_, reasons)| reasons).collect(),
    };
    let mut candidate: BTreeSet<Reason> = analysis.global.clone();
    for reasons in &named {
        candidate.extend(reasons.iter().copied());
    }
    if start.is_some() && named.is_empty() && !analysis.as_written {
        return Judgement::Failed(Failure::Unexplained(format!(
            "the engine names a path starting at {start:?} that the model has no path for: {error}"
        )));
    }
    if candidate.is_empty() {
        return Judgement::Failed(Failure::Unexplained(format!(
            "the engine names a path that has no reason: {error}"
        )));
    }
    if !candidate
        .iter()
        .any(|reason| allowed_kinds(*reason).contains(kind))
    {
        return Judgement::Failed(Failure::Unexplained(format!(
            "{kind} is not an error any of {candidate:?} produces: {error}"
        )));
    }
    // Every path with no reason must still play, alone, exactly.
    let mut counts = Counts::default();
    if !analysis.as_written {
        for (group, reasons) in &paths {
            if !reasons.is_empty() || group.is_empty() {
                continue;
            }
            let alone = path_session(session, group);
            match play_and_check(&alone) {
                Play::Played { counts: c, .. } => counts.add(c),
                Play::Refused(error) => {
                    return Judgement::Failed(Failure::Unexplained(format!(
                        "a path with no reason is refused when played alone: {error}"
                    )))
                }
                Play::Failed(failure) => return Judgement::Failed(failure),
            }
        }
    }
    Judgement::Refused { entries, counts }
}

/// Whether enabled connections lead from `from` to `to`.
fn connected(session: &Session, from: &str, to: &str) -> bool {
    let mut seen = BTreeSet::from([from.to_owned()]);
    let mut stack = vec![from.to_owned()];
    while let Some(current) = stack.pop() {
        if current == to {
            return true;
        }
        for edge in session
            .edges
            .iter()
            .filter(|e| e.enabled && e.source_node.as_str() == current)
        {
            if seen.insert(edge.destination_node.as_str().to_owned()) {
                stack.push(edge.destination_node.as_str().to_owned());
            }
        }
    }
    false
}

fn find_name<'a>(session: &'a Session, id: &str) -> &'a str {
    find(session, id).name.as_str()
}

/// Whether `session` is what the single-chain compiler takes: one device
/// input, then tools, Mixers or switches each fed by the one before, then one
/// output, all enabled connections, every port the same width. Everything
/// else is the multi-path compiler's job.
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
        let kind = find(session, current).kind;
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

/// Plays the one-device-input, one-output graph through the single-chain
/// compiler and holds it to the decisions, and to the multi-path sound.
fn judge_single(session: &Session, multi: Option<&Runs>, multi_judgement: &Judgement) -> Single {
    let Some((source, sink)) = single_endpoint_pair(session) else {
        return Single::NotApplicable;
    };
    let drive = drive_all(session);
    let run = match play_single(session, &drive) {
        Ok(run) => run,
        Err(error) if error.is_compile() => {
            // Refusal is its job for any graph that is not a straight chain,
            // and for the F7/F8 bypass cases of a straight chain.
            return if !straight_chain(session) || single_chain_gap(session) {
                Single::Refused
            } else {
                Single::Wrong(format!(
                    "single-chain compiler refused a straight chain: {error}"
                ))
            };
        }
        Err(error) => return Single::Wrong(error.to_string()),
    };
    if straight_chain(session) && single_chain_gap(session) {
        return Single::Wrong(
            "single-chain compiler plays a chain F7/F8 say it refuses".to_owned(),
        );
    }
    // F25: no enabled connection reaches the output from the input, yet the
    // single-chain compiler accepts it and the output plays whatever the
    // block holds after the stages it built (the input as it is, or what a
    // stage it found left of it). Only that the sound is finite is asserted.
    if !connected(session, source.id.as_str(), sink.id.as_str()) {
        let finite = run
            .last()
            .get(sink.id.as_str())
            .is_some_and(|block| block.iter().flatten().all(|sample| sample.is_finite()));
        return if finite {
            Single::Gap("F25")
        } else {
            Single::Wrong("an unconnected output plays a sound that is not finite".to_owned())
        };
    }
    // The block is the source's width; compare only where the output is too.
    if port_width(source, "out") != port_width(sink, "in") {
        return Single::Played { compared: false };
    }
    let runs = Runs {
        all: run.clone(),
        all_drive: drive,
        per_source: Vec::new(),
        baseline: None,
    };
    let ids = [sink.id.as_str().to_owned()];
    let spec = model_rows(session, Rules::SPEC);
    let any_side = Rules::single()
        .into_iter()
        .filter(|(_, rules)| model_rows(session, *rules) != spec)
        .fold(Rules::SPEC, |all, (_, rules)| all.union(rules));
    let findings = verdict::check_ids(session, any_side, &runs, &ids);
    if any_side != Rules::SPEC
        && verdict::check_ids(session, Rules::SPEC, &runs, &ids)
            .mismatches
            .is_empty()
    {
        return Single::Wrong(
            "W4 applies but the single-chain compiler matches the decisions".to_owned(),
        );
    }
    if !findings.mismatches.is_empty() {
        return Single::Wrong(format!(
            "single-chain compiler played wrong audio: {}",
            describe(&findings.mismatches)
        ));
    }
    // Where both accept, their blocks must agree, unless a quirk says the
    // multi-path compiler differs from the decisions here.
    let mut compared = false;
    if let (Some(multi), Judgement::Played { quirks, .. }) = (multi, multi_judgement) {
        if quirks.is_empty() && any_side == Rules::SPEC {
            if let (Some(theirs), Some(ours)) = (
                multi.all.last().get(sink.id.as_str()),
                run.last().get(sink.id.as_str()),
            ) {
                compared = true;
                if theirs.len() != ours.len() || !same_samples(theirs, ours) {
                    return Single::Wrong(
                        "the two compilers play different sound for this graph".to_owned(),
                    );
                }
            }
        }
    }
    Single::Played { compared }
}

fn same_samples(a: &[Vec<f32>], b: &[Vec<f32>]) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| x.len() == y.len() && x.iter().zip(y).all(|(p, q)| (p - q).abs() <= 1.0e-6))
}

/// Counts of what a batch of sessions turned out to be.
#[derive(Debug, Default)]
pub struct Tally {
    pub graphs: u64,
    pub played: u64,
    /// Graphs the single-chain compiler also played.
    pub single_played: u64,
    /// Played graphs whose two compilers' blocks were compared.
    pub compared: u64,
    /// Graphs the single-chain compiler refused (allowed by design or F7/F8).
    pub single_refused: u64,
    pub counts: Counts,
    pub refused: BTreeMap<&'static str, u64>,
    /// Graphs the single-chain compiler plays in a way a named entry describes.
    pub single_gaps: BTreeMap<&'static str, u64>,
    /// Played graphs by quirk that applied (known wrong audio).
    pub quirks: BTreeMap<&'static str, u64>,
    /// The smallest failing session of each class, with its judgement.
    pub failures: BTreeMap<&'static str, (Session, Failure)>,
    pub failure_count: u64,
}

impl Tally {
    pub fn record(&mut self, session: &Session) {
        self.graphs += 1;
        let (judgement, single) = judge_full(session);
        match single {
            Single::NotApplicable | Single::Wrong(_) => {}
            Single::Refused => self.single_refused += 1,
            Single::Played { compared } => {
                self.single_played += 1;
                self.compared += u64::from(compared);
            }
            Single::Gap(id) => *self.single_gaps.entry(id).or_default() += 1,
        }
        match judgement {
            Judgement::Played { counts, quirks } => {
                self.played += 1;
                self.counts.add(counts);
                for id in quirks {
                    *self.quirks.entry(id).or_default() += 1;
                }
            }
            Judgement::Refused { entries, counts } => {
                self.counts.add(counts);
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

    /// One line that says what a batch turned out to be: graphs, how many
    /// played, which entries excused the refusals (per entry), which quirks
    /// applied (per quirk), and what the single-chain compiler did. Layers
    /// compare it with a committed table (`counts.rs`), so a change in any
    /// of these numbers is a decision, not an accident.
    pub fn summary(&self) -> String {
        let list = |map: &BTreeMap<&'static str, u64>| {
            map.iter()
                .map(|(id, n)| format!("{id}:{n}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        format!(
            "graphs={} played={} refused=[{}] quirks=[{}] single_played={} single_refused={} single_gaps=[{}]",
            self.graphs,
            self.played,
            list(&self.refused),
            list(&self.quirks),
            self.single_played,
            self.single_refused,
            list(&self.single_gaps),
        )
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
