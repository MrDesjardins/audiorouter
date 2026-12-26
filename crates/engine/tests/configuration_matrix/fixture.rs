//! The fixture for WP3: representative graphs and what each compiler does with
//! them today, as JSON the UI tests (`ui/src`) can read.
//!
//! Regenerate on request:
//!
//! ```text
//! AUDIOROUTER_MATRIX_FIXTURE=1 cargo test -p audiorouter-engine \
//!     --test configuration_matrix write_the_ui_fixture
//! ```
//!
//! `the_ui_fixture_is_current` fails when the committed file differs from what
//! the engine does now (after normalising line endings), so a change in the
//! engine, a gap closed in WP4, or a new kind shows up as a diff to review.
//!
//! One case per line. `multiPath` is the multi-path compiler (REST, MCP and the
//! multi-input worker); `singleChain` the single-endpoint worker's compiler,
//! which only takes a straight chain. `gaps` are the known-gap entries
//! (`gaps.rs`) that explain a refusal; none means it plays.
use audiorouter_domain::Session;
use serde_json::{json, Value};

use crate::gaps::ENTRIES;
use crate::harness::drive_all;
use crate::judge::{judge_full, single_chain, Judgement, Single};

const PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../ui/src/configurationMatrix.fixture.json"
);

/// Every `STRIDE_A`th sampled graph of layer (a) and every `STRIDE_C`th of
/// layer (c); every gap example; a few chains for the single-chain compiler.
const STRIDE_A: usize = 1_500;
const STRIDE_C: usize = 20;

fn case(name: String, mut session: Session, index: usize) -> Value {
    session.id = audiorouter_domain::EntityId::new(format!("matrix-{index}"));
    let drive = drive_all(&session);
    let (judgement, _) = judge_full(&session, &drive);
    let gaps = match &judgement {
        Judgement::Played { .. } => Vec::new(),
        Judgement::Refused { entries } => entries.iter().copied().collect(),
        Judgement::Failed(failure) => panic!("{name}: {failure:?}"),
    };
    let single = match single_chain(&session, &drive) {
        Single::NotAChain => "notAChain",
        Single::Played => "plays",
        Single::Refused(_) => "refused",
        Single::Wrong(error) => panic!("{name}: {error}"),
    };
    json!({
        "name": name,
        "multiPath": { "result": if gaps.is_empty() { "plays" } else { "refused" }, "gaps": gaps },
        "singleChain": single,
        "session": session,
    })
}

pub fn render() -> String {
    let mut sessions: Vec<(String, Session)> = Vec::new();
    for entry in ENTRIES {
        sessions.push((
            format!("gap {}: {}", entry.id, entry.summary),
            (entry.example)(),
        ));
    }
    let mut position = 0;
    for unit in crate::layer_a::units(1) {
        let rows = crate::generate::covering_rows(unit.shape.nodes(), 3);
        for number in 0..unit.graphs {
            position += 1;
            if position % STRIDE_A == 0 {
                sessions.push((
                    format!("exhaustive #{position}"),
                    crate::layer_a::graph_at(&unit, &rows, number),
                ));
            }
        }
    }
    for (index, (name, session)) in crate::layer_c::all_cases().into_iter().enumerate() {
        if index % STRIDE_C == 0 {
            sessions.push((format!("kind: {name}"), session));
        }
    }
    let cases: Vec<String> = sessions
        .into_iter()
        .enumerate()
        .map(|(index, (name, session))| serde_json::to_string(&case(name, session, index)).unwrap())
        .collect();
    format!(
        "{{\"source\":\"crates/engine/tests/configuration_matrix/fixture.rs\",\"cases\":[\n{}\n]}}\n",
        cases.join(",\n")
    )
}

#[test]
fn write_the_ui_fixture() {
    if std::env::var_os("AUDIOROUTER_MATRIX_FIXTURE").is_none() {
        return;
    }
    std::fs::write(PATH, render()).unwrap();
}

#[test]
fn the_ui_fixture_is_current() {
    let current = render();
    assert!(
        current.len() < 300_000,
        "the fixture grew past 300 KB: {}",
        current.len()
    );
    let committed = std::fs::read_to_string(PATH)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        committed == current,
        "ui/src/configurationMatrix.fixture.json is out of date; regenerate it with AUDIOROUTER_MATRIX_FIXTURE=1 (see fixture.rs)"
    );
}
