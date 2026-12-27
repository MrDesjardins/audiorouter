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
use crate::judge::Tally;

/// `(shard name, Tally::summary())`.
pub const TABLE: &[(&str, &str)] = &[
    (
        "layer a shard 0",
        "graphs=17241 played=7487 refused=[F18:2449,F2:537,F21:124,F3:194,F4:11,F5:4791,F6:2263,F7:3099,F8:2292,F9:664,I2:79] quirks=[] single_played=93 single_refused=3637 single_gaps=[F25:243]",
    ),
    (
        "layer a shard 1",
        "graphs=17242 played=7438 refused=[F18:2457,F2:524,F21:142,F3:192,F4:11,F5:4788,F6:2314,F7:3186,F8:2380,F9:652,I2:36] quirks=[] single_played=87 single_refused=3663 single_gaps=[F25:226]",
    ),
    (
        "layer a shard 2",
        "graphs=17242 played=7498 refused=[F18:2458,F2:603,F21:99,F3:196,F4:15,F5:4758,F6:2188,F7:3061,F8:2391,F9:691,I2:66] quirks=[] single_played=98 single_refused=3645 single_gaps=[F25:234]",
    ),
    (
        "layer a shard 3",
        "graphs=17242 played=7389 refused=[F18:2492,F2:530,F21:106,F3:192,F4:11,F5:4729,F6:2309,F7:3172,F8:2404,F9:696,I2:34] quirks=[] single_played=76 single_refused=3665 single_gaps=[F25:233]",
    ),
    (
        "layer i shard 0",
        "graphs=12553 played=3060 refused=[F10:675,F18:761,F19:2132,F2:475,F27:2482,F28:465,F3:463,F35:13,F4:4,F5:2606,F6:2210,F7:2293,F8:2030,F9:253] quirks=[W1:134,W6:16] single_played=96 single_refused=5301 single_gaps=[]",
    ),
    (
        "layer i shard 1",
        "graphs=12554 played=3084 refused=[F10:704,F18:685,F19:2095,F2:428,F27:2446,F28:459,F3:420,F35:38,F4:3,F5:2536,F6:2189,F7:2428,F8:2070,F9:295] quirks=[W1:172,W6:16] single_played=86 single_refused=5316 single_gaps=[]",
    ),
    (
        "layer i shard 2",
        "graphs=12553 played=3087 refused=[F10:650,F18:728,F19:2180,F2:450,F27:2488,F28:480,F3:445,F35:9,F4:3,F5:2482,F6:2221,F7:2274,F8:2012,F9:287] quirks=[W1:132,W6:8] single_played=95 single_refused=5317 single_gaps=[]",
    ),
    (
        "layer i shard 3",
        "graphs=12553 played=3023 refused=[F10:652,F18:764,F19:2125,F2:460,F27:2497,F28:468,F3:443,F35:18,F4:2,F5:2537,F6:2275,F7:2377,F8:2051,F9:232] quirks=[W1:151,W6:14] single_played=95 single_refused=5310 single_gaps=[]",
    ),
    (
        "straight chains shard 0",
        "graphs=4248 played=2076 refused=[F18:729,F7:1134,F8:687] quirks=[W1:36] single_played=1644 single_refused=2604 single_gaps=[]",
    ),
    (
        "straight chains shard 1",
        "graphs=4239 played=2670 refused=[F18:1296,F7:234,F8:117] quirks=[W1:26] single_played=1092 single_refused=3147 single_gaps=[]",
    ),
    (
        "straight chains shard 2",
        "graphs=4239 played=2670 refused=[F18:1296,F7:234,F8:117] quirks=[W1:114] single_played=1092 single_refused=3147 single_gaps=[]",
    ),
    (
        "straight chains shard 3",
        "graphs=4239 played=2670 refused=[F18:1296,F7:234,F8:117] quirks=[] single_played=1092 single_refused=3147 single_gaps=[]",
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
