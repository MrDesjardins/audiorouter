//! Configuration matrix (configuration review, WP2). See
//! `docs/plans/active/2026-12-26-configuration-review.md`.
//!
//! Every graph a user can build must either play the sound an independent
//! model expects, or be on the named list of known gaps. Parts:
//!
//! - `graph`: builds sessions the way the UI does (`ui/src/draft.ts`).
//! - `oracle`: what each output should carry, computed from the session and
//!   the spec alone. It never calls the engine.
//! - `harness`: compiles with both compilers, plays, reads the outputs.
//! - `verdict`: compares the two.
//! - `refusal`, `gaps`, `judge`: why a refusal is allowed, and the rules about
//!   the list that allows it.
//! - `generate`: the exhaustive wiring and flag enumeration.
//! - `layer_*`: the test layers (a) to (f) of the plan.
//!
//! The modules sit in `configuration_matrix/` and are loaded with `#[path]`:
//! a plain `mod x;` here would resolve to `tests/x.rs`, which Cargo would
//! build as a test of its own.

#[path = "configuration_matrix/gaps.rs"]
mod gaps;
#[path = "configuration_matrix/generate.rs"]
mod generate;
#[path = "configuration_matrix/graph.rs"]
mod graph;
#[path = "configuration_matrix/harness.rs"]
mod harness;
#[path = "configuration_matrix/judge.rs"]
mod judge;
#[path = "configuration_matrix/oracle.rs"]
mod oracle;
#[path = "configuration_matrix/refusal.rs"]
mod refusal;
#[path = "configuration_matrix/verdict.rs"]
mod verdict;

#[path = "../../../tests/support/fuzz.rs"]
mod fuzz;

// The allocation check of the differential test (`differential.rs`) needs the
// counting allocator; it costs two thread-local reads per request.
#[global_allocator]
static ALLOCATOR: fuzz::TrackingAllocator = fuzz::TrackingAllocator;

#[test]
fn every_gap_example_is_refused_for_its_own_reason() {
    for entry in gaps::ENTRIES {
        let session = (entry.example)();
        assert!(
            graph::ui_buildable(&session),
            "{}: the example is not a graph the UI can build",
            entry.id
        );
        let drive = harness::drive_all(&session);
        let reasons = refusal::reasons(&session);
        assert!(
            reasons
                .iter()
                .any(|reason| gaps::entry_for(*reason).id == entry.id),
            "{}: its own example does not match its predicate: {reasons:?}",
            entry.id
        );
        // Minimal: nothing but this entry applies to its example.
        let ids = judge::matching_entries(&session);
        assert_eq!(
            ids,
            std::collections::BTreeSet::from([entry.id]),
            "{}: its example also matches other entries",
            entry.id
        );
        let outcome = harness::play_multi(&session, &drive);
        assert!(
            outcome.is_err(),
            "{} now plays: delete the entry ({})",
            entry.id,
            entry.summary
        );
    }
}

#[path = "configuration_matrix/layer_a.rs"]
mod layer_a;

#[path = "configuration_matrix/layer_b.rs"]
mod layer_b;

#[path = "configuration_matrix/layer_c.rs"]
mod layer_c;

#[path = "configuration_matrix/layer_f.rs"]
mod layer_f;

#[path = "configuration_matrix/layer_e.rs"]
mod layer_e;

#[path = "configuration_matrix/align.rs"]
mod align;
#[path = "configuration_matrix/layer_g.rs"]
mod layer_g;

#[path = "configuration_matrix/fixture.rs"]
mod fixture;

#[path = "configuration_matrix/selftest.rs"]
mod selftest;

#[path = "configuration_matrix/effects.rs"]
mod effects;

#[path = "configuration_matrix/time.rs"]
mod time;

#[path = "configuration_matrix/layer_d.rs"]
mod layer_d;

#[path = "configuration_matrix/layer_h.rs"]
mod layer_h;

#[path = "configuration_matrix/layer_i.rs"]
mod layer_i;

#[path = "configuration_matrix/counts.rs"]
mod counts;

#[path = "configuration_matrix/causes.rs"]
mod causes;

#[path = "configuration_matrix/differential.rs"]
mod differential;

#[path = "configuration_matrix/alignment_invariant.rs"]
mod alignment_invariant;
#[path = "configuration_matrix/alignment_runtime.rs"]
mod alignment_runtime;
#[path = "configuration_matrix/alignment_scenarios.rs"]
mod alignment_scenarios;
#[path = "configuration_matrix/edit_gap.rs"]
mod edit_gap;
#[path = "configuration_matrix/plugin_flags.rs"]
mod plugin_flags;
#[path = "configuration_matrix/privacy_tails.rs"]
mod privacy_tails;
#[path = "configuration_matrix/refusal_reasons.rs"]
mod refusal_reasons;
#[path = "configuration_matrix/silencing_edits.rs"]
mod silencing_edits;
