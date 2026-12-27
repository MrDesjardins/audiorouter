//! Watching a route's plugin pipeline for lateness, and deciding when to hold
//! one more quantum in flight.
//!
//! A route's depth is fixed from its device's packet (see `plugin_depth`), so
//! a plugin that answers later than that depth allows is played as silence
//! for the quanta it misses, for as long as the route plays. The watch looks
//! at the counters of the route's bridges (calls whose result was due, and the
//! ones whose result was not back in time) in windows of about a second:
//!
//! - a window with too many late results is a *late window*; a clean one ends
//!   the run of them;
//! - several late windows in a row ask for one more quantum of depth, once
//!   the previous step has settled (a restarted bridge begins with warm-up
//!   and reset quanta that are not misses, and they are not counted);
//! - when the plugin cannot keep up at any depth (its round trip is longer
//!   than a quantum plus its hand-offs), or the steps run out, the route ends
//!   in a plain verdict instead of restarting its bridges again and again.
//!
//! This module is pure: the control plane feeds it the counters and carries
//! out what it answers (`pipeline_watch_service`).

use std::time::{Duration, Instant};

use crate::plugin_depth::MAX_ROUTE_PIPELINE_DEPTH;

/// How long one window of counters is, at least.
pub(crate) const WINDOW: Duration = Duration::from_secs(1);

/// A window with fewer results due than this says nothing (a route that is
/// idle, muted or just restarted): about a third of a second of audio.
pub(crate) const MIN_DUE_CALLS: u64 = 120;

/// The share of due results that may be late in a clean window, in percent.
/// A quantum in a hundred is one click a second; the fixed-depth tests hold
/// 1%, so twice that is a plugin that does not keep up, not a stalled pass.
pub(crate) const LATE_PERCENT: u64 = 2;

/// Late windows in a row before a step is taken.
pub(crate) const LATE_WINDOWS_PER_STEP: u32 = 3;

/// A step's counters start from zero on new bridges; nothing is judged for
/// this long after one, so its warm-up cannot count against it.
pub(crate) const SETTLE: Duration = Duration::from_secs(2);

/// Steps above the route's own depth, at most: depth 4 reaches 8, depth 8
/// reaches 11, and nothing passes [`MAX_ROUTE_PIPELINE_DEPTH`].
pub(crate) const STEPS_ABOVE_START: u32 = 4;

/// What the watch ended in when it stopped adding depth.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Verdict {
    /// The plugin answers more slowly than the deepest pipeline can hide:
    /// it cannot run in live audio on this machine.
    PluginTooSlow,
    /// Every step was taken and results still arrive late, with a plugin
    /// that is fast on average: the machine or the device is the cause.
    StillLate,
    /// A deeper route could not be built (the longest delay the engine lines
    /// paths up by, or a plugin that would not start again): the route keeps
    /// playing as it was.
    CouldNotDeepen,
}

impl Verdict {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Verdict::PluginTooSlow => "pluginTooSlow",
            Verdict::StillLate => "stillLate",
            Verdict::CouldNotDeepen => "couldNotDeepen",
        }
    }
}

/// The counters of every plugin bridge of one route at one moment.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Counters {
    /// Calls whose result was due, over all bridges.
    pub(crate) due_calls: u64,
    /// Of those, results that were not back in time.
    pub(crate) due_misses: u64,
    /// The slowest bridge's mean round trip to its worker, in microseconds
    /// (0 when none has been measured).
    pub(crate) round_trip_micros: u32,
    /// Bridges that count (a failed one is not this module's business).
    pub(crate) bridges: u32,
}

/// What the plane should do after a sample.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Nothing,
    /// Restart the route's bridges with this many steps above the start.
    Deepen {
        extra: u32,
    },
    /// Stop adding depth; report this.
    Conclude(Verdict),
}

/// One route's watch.
#[derive(Clone, Debug)]
pub(crate) struct PipelineWatch {
    /// Steps above the depth the route's packet asked for.
    extra: u32,
    /// The depth the route's packet asked for when the watch began; the limit
    /// of steps follows from it.
    start_depth: u32,
    verdict: Option<Verdict>,
    window_started: Option<Instant>,
    window_from: Counters,
    late_windows: u32,
    /// Round trips of the late windows of this run, in microseconds.
    late_round_trips: Vec<u32>,
    settle_until: Option<Instant>,
    /// Steps taken in all (a step that was refused is not one).
    steps_taken: u32,
    /// The plugins the route plays, by identity; a change starts over.
    plugins: Vec<String>,
}

impl PipelineWatch {
    pub(crate) fn new(start_depth: u32) -> Self {
        Self {
            extra: 0,
            start_depth: start_depth.clamp(1, MAX_ROUTE_PIPELINE_DEPTH),
            verdict: None,
            window_started: None,
            window_from: Counters::default(),
            late_windows: 0,
            late_round_trips: Vec::new(),
            settle_until: None,
            steps_taken: 0,
            plugins: Vec::new(),
        }
    }

    /// The route's plugins as they are now. A different set (a plugin added,
    /// removed or replaced) is a different route: the steps and any verdict
    /// belonged to the old one.
    pub(crate) fn note_plugins(&mut self, plugins: Vec<String>, start_depth: u32) {
        if !self.plugins.is_empty() && self.plugins != plugins {
            self.reset(start_depth);
        }
        self.plugins = plugins;
    }

    pub(crate) fn extra(&self) -> u32 {
        self.extra
    }

    #[cfg(test)]
    pub(crate) fn steps_taken(&self) -> u32 {
        self.steps_taken
    }

    pub(crate) fn verdict(&self) -> Option<Verdict> {
        self.verdict
    }

    /// The deepest pipeline the watch will ask for.
    pub(crate) fn deepest(&self) -> u32 {
        (self.start_depth + STEPS_ABOVE_START).clamp(8, MAX_ROUTE_PIPELINE_DEPTH)
    }

    /// The depth the route's bridges hold now.
    pub(crate) fn depth(&self) -> u32 {
        (self.start_depth + self.extra).min(MAX_ROUTE_PIPELINE_DEPTH)
    }

    /// The route is judged again from a clean slate (its bridges were
    /// replaced by an edit, a rebind): the depth stays, the window and the
    /// run of late windows start over. A verdict stays.
    pub(crate) fn restart_window(&mut self) {
        self.window_started = None;
        self.late_windows = 0;
        self.late_round_trips.clear();
    }

    /// A plugin changed or the route stopped: everything starts over.
    pub(crate) fn reset(&mut self, start_depth: u32) {
        *self = Self::new(start_depth);
    }

    /// The route's own depth changed (its device was rebound): the steps
    /// above it are kept, the start is the new one.
    pub(crate) fn set_start_depth(&mut self, start_depth: u32) {
        self.start_depth = start_depth.clamp(1, MAX_ROUTE_PIPELINE_DEPTH);
        self.extra = self.extra.min(self.deepest() - self.start_depth);
    }

    /// A step the plane could not carry out (the deeper route was refused,
    /// for example by the 250 ms alignment limit): undone, and the watch ends
    /// with a verdict, since asking again would fail the same way.
    pub(crate) fn step_refused(&mut self, verdict: Verdict) {
        self.extra = self.extra.saturating_sub(1);
        self.steps_taken = self.steps_taken.saturating_sub(1);
        self.conclude(verdict);
    }

    fn conclude(&mut self, verdict: Verdict) {
        self.verdict = Some(verdict);
        self.late_windows = 0;
        self.late_round_trips.clear();
    }

    /// Feed the counters at `now`; `quantum` is the length of one processing
    /// quantum at the route's sample rate.
    pub(crate) fn observe(
        &mut self,
        now: Instant,
        counters: Counters,
        quantum: Duration,
    ) -> Action {
        if self.verdict.is_some() {
            return Action::Nothing;
        }
        if self.settle_until.is_some_and(|until| now < until) {
            return Action::Nothing;
        }
        self.settle_until = None;
        let Some(started) = self.window_started else {
            self.window_started = Some(now);
            self.window_from = counters;
            return Action::Nothing;
        };
        // Replaced bridges count from zero again.
        if counters.due_calls < self.window_from.due_calls
            || counters.due_misses < self.window_from.due_misses
        {
            self.restart_window();
            self.window_started = Some(now);
            self.window_from = counters;
            return Action::Nothing;
        }
        if now.duration_since(started) < WINDOW {
            return Action::Nothing;
        }
        let due = counters.due_calls - self.window_from.due_calls;
        let missed = counters.due_misses - self.window_from.due_misses;
        self.window_started = Some(now);
        self.window_from = counters;
        if due < MIN_DUE_CALLS {
            // An idle window: neither late nor clean, keep the run as it is.
            return Action::Nothing;
        }
        if missed * 100 <= due * LATE_PERCENT {
            self.late_windows = 0;
            self.late_round_trips.clear();
            return Action::Nothing;
        }
        self.late_windows += 1;
        self.late_round_trips.push(counters.round_trip_micros);
        if self.late_windows < LATE_WINDOWS_PER_STEP {
            return Action::Nothing;
        }
        self.decide(now, quantum)
    }

    /// The run of late windows is long enough: step, or conclude.
    fn decide(&mut self, now: Instant, quantum: Duration) -> Action {
        let quantum_micros = quantum.as_micros().max(1) as u64;
        let shortest = self.late_round_trips.iter().copied().min().unwrap_or(0) as u64;
        // The worker handles one quantum at a time, so a plugin that takes
        // longer than a quantum falls further behind with every one, whatever
        // the depth. The round trip is its time plus the two hand-offs (about
        // 0.3 to 0.6 ms), so a quarter of a quantum more than a quantum is
        // past what any depth can hide: more steps would only add restarts
        // (each a short gap) before the same verdict.
        let too_slow = shortest * 4 >= quantum_micros * 5;
        if too_slow {
            self.conclude(Verdict::PluginTooSlow);
            return Action::Conclude(Verdict::PluginTooSlow);
        }
        if self.depth() >= self.deepest() {
            // Out of steps. A round trip of a quantum or more in every late
            // window is the plugin; anything shorter is not.
            let verdict = if shortest >= quantum_micros {
                Verdict::PluginTooSlow
            } else {
                Verdict::StillLate
            };
            self.conclude(verdict);
            return Action::Conclude(verdict);
        }
        self.extra += 1;
        self.steps_taken += 1;
        self.late_windows = 0;
        self.late_round_trips.clear();
        self.window_started = None;
        self.settle_until = Some(now + SETTLE);
        Action::Deepen { extra: self.extra }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUANTUM: Duration = Duration::from_micros(2_667);

    /// A source of counters that behaves like one route: `due` per second,
    /// of which `late_percent` are misses, at a given round trip.
    struct Clock {
        now: Instant,
        counters: Counters,
    }

    impl Clock {
        fn new() -> Self {
            Self {
                now: Instant::now(),
                counters: Counters {
                    bridges: 1,
                    ..Counters::default()
                },
            }
        }

        /// One second of audio, `late_per_mille` late results per 1000.
        fn second(
            &mut self,
            watch: &mut PipelineWatch,
            late_per_mille: u64,
            round_trip_micros: u32,
        ) -> Action {
            let due = 375;
            self.counters.due_calls += due;
            self.counters.due_misses += due * late_per_mille / 1000;
            self.counters.round_trip_micros = round_trip_micros;
            self.now += WINDOW;
            watch.observe(self.now, self.counters, QUANTUM)
        }

        /// The new bridges of a step count from zero.
        fn replaced(&mut self) {
            self.counters.due_calls = 0;
            self.counters.due_misses = 0;
        }
    }

    /// The first call only opens the window; each later one is a window.
    fn prime(clock: &mut Clock, watch: &mut PipelineWatch) {
        watch.observe(clock.now, clock.counters, QUANTUM);
    }

    #[test]
    fn a_clean_route_is_never_touched() {
        let mut clock = Clock::new();
        let mut watch = PipelineWatch::new(4);
        prime(&mut clock, &mut watch);
        for _ in 0..60 {
            assert_eq!(clock.second(&mut watch, 5, 1_500), Action::Nothing);
        }
        assert_eq!(watch.extra(), 0);
        assert_eq!(watch.verdict(), None);
    }

    #[test]
    fn three_late_windows_in_a_row_add_one_quantum_and_a_clean_one_resets_the_run() {
        let mut clock = Clock::new();
        let mut watch = PipelineWatch::new(4);
        prime(&mut clock, &mut watch);
        assert_eq!(clock.second(&mut watch, 200, 1_500), Action::Nothing);
        assert_eq!(clock.second(&mut watch, 200, 1_500), Action::Nothing);
        // A clean window: the run starts again.
        assert_eq!(clock.second(&mut watch, 0, 1_500), Action::Nothing);
        assert_eq!(clock.second(&mut watch, 200, 1_500), Action::Nothing);
        assert_eq!(clock.second(&mut watch, 200, 1_500), Action::Nothing);
        assert_eq!(
            clock.second(&mut watch, 200, 1_500),
            Action::Deepen { extra: 1 }
        );
        assert_eq!(watch.depth(), 5);
        assert_eq!(watch.steps_taken(), 1);
    }

    #[test]
    fn nothing_is_judged_while_a_step_settles() {
        let mut clock = Clock::new();
        let mut watch = PipelineWatch::new(4);
        prime(&mut clock, &mut watch);
        for _ in 0..2 {
            clock.second(&mut watch, 200, 1_500);
        }
        assert_eq!(
            clock.second(&mut watch, 200, 1_500),
            Action::Deepen { extra: 1 }
        );
        clock.replaced();
        // The new bridges' warm-up: late for two seconds, never judged.
        assert_eq!(clock.second(&mut watch, 900, 1_500), Action::Nothing);
        assert_eq!(clock.second(&mut watch, 900, 1_500), Action::Nothing);
        // Settled: the window opens, and a clean second after it is clean.
        assert_eq!(clock.second(&mut watch, 0, 1_500), Action::Nothing);
        assert_eq!(clock.second(&mut watch, 0, 1_500), Action::Nothing);
        assert_eq!(watch.extra(), 1);
    }

    #[test]
    fn an_idle_route_is_not_late() {
        let mut clock = Clock::new();
        let mut watch = PipelineWatch::new(4);
        prime(&mut clock, &mut watch);
        for _ in 0..20 {
            // Muted, paused or between files: nothing is due.
            clock.now += WINDOW;
            assert_eq!(
                watch.observe(clock.now, clock.counters, QUANTUM),
                Action::Nothing
            );
        }
        assert_eq!(watch.extra(), 0);
    }

    #[test]
    fn replaced_bridges_start_a_new_window() {
        let mut clock = Clock::new();
        let mut watch = PipelineWatch::new(4);
        prime(&mut clock, &mut watch);
        clock.second(&mut watch, 200, 1_500);
        clock.second(&mut watch, 200, 1_500);
        // An ordinary edit replaced the bridges: counters fall to zero.
        clock.replaced();
        assert_eq!(clock.second(&mut watch, 200, 1_500), Action::Nothing);
        // The run of two late windows was dropped with the old bridges.
        assert_eq!(clock.second(&mut watch, 200, 1_500), Action::Nothing);
        assert_eq!(clock.second(&mut watch, 200, 1_500), Action::Nothing);
        assert_eq!(
            clock.second(&mut watch, 200, 1_500),
            Action::Deepen { extra: 1 }
        );
    }

    #[test]
    fn a_plugin_slower_than_a_quantum_ends_at_once_in_a_verdict() {
        let mut clock = Clock::new();
        let mut watch = PipelineWatch::new(4);
        prime(&mut clock, &mut watch);
        // A plugin that takes 4 ms of a 2.67 ms quantum falls behind at any
        // depth: no step is worth a restart.
        clock.second(&mut watch, 900, 4_000);
        clock.second(&mut watch, 900, 4_000);
        assert_eq!(
            clock.second(&mut watch, 900, 4_000),
            Action::Conclude(Verdict::PluginTooSlow)
        );
        assert_eq!(watch.extra(), 0, "no depth was added for a hopeless plugin");
        // The verdict stays: no more steps, no restart loop.
        for _ in 0..30 {
            assert_eq!(clock.second(&mut watch, 900, 4_000), Action::Nothing);
        }
        assert_eq!(watch.verdict(), Some(Verdict::PluginTooSlow));
    }

    #[test]
    fn the_steps_run_out_in_a_verdict_that_blames_the_plugin_only_when_it_is_slow() {
        for (round_trip, expected) in [(2_800, Verdict::PluginTooSlow), (1_000, Verdict::StillLate)]
        {
            let mut clock = Clock::new();
            let mut watch = PipelineWatch::new(4);
            prime(&mut clock, &mut watch);
            let mut steps = 0;
            let mut concluded = None;
            for _ in 0..200 {
                match clock.second(&mut watch, 200, round_trip) {
                    Action::Deepen { .. } => {
                        steps += 1;
                        clock.replaced();
                    }
                    Action::Conclude(verdict) => {
                        concluded = Some(verdict);
                        break;
                    }
                    Action::Nothing => {}
                }
            }
            assert_eq!(concluded, Some(expected), "round trip {round_trip}");
            // Depth 4 goes up to 8 in four steps, and no further.
            assert_eq!(steps, 4);
            assert_eq!(watch.depth(), 8);
        }
    }

    #[test]
    fn a_refused_step_is_undone_and_ends_the_watch() {
        let mut clock = Clock::new();
        let mut watch = PipelineWatch::new(4);
        prime(&mut clock, &mut watch);
        clock.second(&mut watch, 200, 1_500);
        clock.second(&mut watch, 200, 1_500);
        assert_eq!(
            clock.second(&mut watch, 200, 1_500),
            Action::Deepen { extra: 1 }
        );
        watch.step_refused(Verdict::StillLate);
        assert_eq!(watch.extra(), 0);
        assert_eq!(watch.steps_taken(), 0);
        assert_eq!(watch.verdict(), Some(Verdict::StillLate));
    }

    #[test]
    fn a_deep_route_goes_no_deeper_than_twelve() {
        let mut watch = PipelineWatch::new(12);
        assert_eq!(watch.deepest(), 12);
        let mut clock = Clock::new();
        prime(&mut clock, &mut watch);
        clock.second(&mut watch, 200, 2_000);
        clock.second(&mut watch, 200, 2_000);
        assert_eq!(
            clock.second(&mut watch, 200, 2_000),
            Action::Conclude(Verdict::StillLate)
        );
        assert_eq!(watch.depth(), 12);
    }

    #[test]
    fn another_set_of_plugins_starts_the_watch_over() {
        let mut watch = PipelineWatch::new(4);
        watch.note_plugins(vec!["a".into()], 4);
        watch.extra = 2;
        watch.conclude(Verdict::StillLate);
        watch.note_plugins(vec!["a".into()], 4);
        assert_eq!(
            (watch.extra(), watch.verdict()),
            (2, Some(Verdict::StillLate))
        );
        watch.note_plugins(vec!["a".into(), "b".into()], 4);
        assert_eq!((watch.extra(), watch.verdict()), (0, None));
    }

    #[test]
    fn a_reset_forgets_everything_and_a_rebind_keeps_the_steps() {
        let mut watch = PipelineWatch::new(4);
        watch.extra = 2;
        watch.set_start_depth(6);
        assert_eq!(watch.depth(), 8);
        watch.set_start_depth(2);
        assert_eq!(watch.depth(), 4);
        watch.reset(4);
        assert_eq!((watch.extra(), watch.verdict()), (0, None));
    }
}
