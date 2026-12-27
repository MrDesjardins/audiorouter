//! What each shard of layers a and i, and the straight chains, turned out to
//! be: graphs, played, refused by entry (per entry), quirks applied (per
//! quirk), and what the single-chain compiler did. One committed table, so a
//! change that moves a number (WP4 closing a gap, a predicate changing) is
//! seen and made on purpose.
//!
//! Update it with
//! `AUDIOROUTER_MATRIX_PRINT_COUNTS=1 cargo test -p audiorouter-engine --test configuration_matrix -- --nocapture`
//! and copy the `COUNTS` lines over `TABLE`. Layer a depends on the fuzz scale,
//! so it is only held to the table at scale 1.
//!
//! Why the numbers moved in WP4 stage 4c (every path to the connected
//! compiler). Layer a shard 0 went from 7487 played to 16039:
//! * F2 (537), F3 (194), F4 (11), F10, F19, F27, F28: the connected compiler
//!   plays a source that reaches a Mixer twice, a tap in the middle of a chain,
//!   a Recorder or Output Switch in a Mixer's chain, an off Output Switch;
//! * F5 (4791), F6 (2263): a tool that goes nowhere stays (a Meter reads), and
//!   a path nothing receives is left out beside one that plays;
//! * F7 (3099), F8 (2292), F18 (2449): an off or bypassed Mixer, a bypassed
//!   output, and a route whose outputs are all off play silence;
//! * F9 (664): inputs that are all off or bypassed play silence;
//! * F21 (124): an unfed Mixer or switch is a silent source.
//!
//! What is refused now is `I1` (nothing receives the route, 1123) and `I2`
//! (no connection at all, 79, unchanged). Layer i and the straight chains move
//! the same way. The quirks went with the entries: W1 (off switches silent), W2
//! (a bypassed Recorder keeps recording) and W6 (a Recorder into a Mixer is
//! dropped) were behaviours of the single-path compiler. The single-chain
//! compiler's columns (`single_*`) did not move.
use crate::judge::Tally;

/// `(shard name, Tally::summary())`.
pub const TABLE: &[(&str, &str)] = &[
    (
        "layer a shard 0",
        "graphs=17241 played=16039 refused=[I1:1123,I2:79] quirks=[] single_played=93 single_refused=3637 single_gaps=[F25:243]",
    ),
    (
        "layer a shard 1",
        "graphs=17242 played=16107 refused=[I1:1099,I2:36] quirks=[] single_played=87 single_refused=3663 single_gaps=[F25:226]",
    ),
    (
        "layer a shard 2",
        "graphs=17242 played=16131 refused=[I1:1045,I2:66] quirks=[] single_played=98 single_refused=3645 single_gaps=[F25:234]",
    ),
    (
        "layer a shard 3",
        "graphs=17242 played=16074 refused=[I1:1134,I2:34] quirks=[] single_played=76 single_refused=3665 single_gaps=[F25:233]",
    ),
    (
        "layer i shard 0",
        "graphs=12553 played=12261 refused=[I1:292] quirks=[] single_played=96 single_refused=5301 single_gaps=[]",
    ),
    (
        "layer i shard 1",
        "graphs=12554 played=12218 refused=[I1:336] quirks=[] single_played=86 single_refused=5316 single_gaps=[]",
    ),
    (
        "layer i shard 2",
        "graphs=12553 played=12223 refused=[I1:330] quirks=[] single_played=95 single_refused=5317 single_gaps=[]",
    ),
    (
        "layer i shard 3",
        "graphs=12553 played=12207 refused=[I1:346] quirks=[] single_played=95 single_refused=5310 single_gaps=[]",
    ),
    (
        "straight chains shard 0",
        "graphs=4248 played=4248 refused=[] quirks=[] single_played=1644 single_refused=2604 single_gaps=[]",
    ),
    (
        "straight chains shard 1",
        "graphs=4239 played=4239 refused=[] quirks=[] single_played=1092 single_refused=3147 single_gaps=[]",
    ),
    (
        "straight chains shard 2",
        "graphs=4239 played=4239 refused=[] quirks=[] single_played=1092 single_refused=3147 single_gaps=[]",
    ),
    (
        "straight chains shard 3",
        "graphs=4239 played=4239 refused=[] quirks=[] single_played=1092 single_refused=3147 single_gaps=[]",
    ),
];

pub fn check(name: &str, tally: &Tally) {
    let got = tally.summary();
    if std::env::var_os("AUDIOROUTER_MATRIX_PRINT_COUNTS").is_some() {
        println!("COUNTS {name}\t{got}");
        return;
    }
    let want = TABLE
        .iter()
        .find(|(shard, _)| *shard == name)
        .unwrap_or_else(|| panic!("{name} is not in counts.rs::TABLE; got {got}"))
        .1;
    assert_eq!(
        got, want,
        "{name}: what the shard turned out to be changed. If a gap closed or a predicate changed on purpose, update counts.rs::TABLE and the plan"
    );
}
