//! Golden recordings of today's sound (WP4 stage 4c, step 6).
//!
//! Before the single-path compiler (`compile_path_graph`, `compile_mixer_entry`,
//! `compile_direct_entry`) and the differential that compared against it are
//! deleted, this file keeps what that compiler played for a representative set
//! of graphs, so the evidence of "what it sounded like until now" survives it.
//!
//! One line per graph in `golden_sound.tsv`: its name, then what the shipped
//! (legacy) dispatch played (`A`) and what the product dispatch plays (`B`).
//! Each side is `hash|levels`: a hash of every output sample of the run, taken
//! at 1e-5, and the RMS of every output channel (4 digits, for a human). `A` is
//! `refuses` or `fails` when the legacy dispatch could not play the graph.
//!
//! `the_product_still_plays_what_was_recorded` holds the product (B) to the
//! file. Where A and B differ, the line says so by its two hashes, and the
//! differential's cause list explained the difference when the file was made.
//! `A` is kept from the first recording; regenerate only `B` with
//! `AUDIOROUTER_GOLDEN=1` after a change that is meant to alter the sound, and
//! say why in the commit.
use audiorouter_domain::Session;
use std::collections::BTreeMap;

use crate::differential::{named_sessions, noise_drive};
use crate::harness::{compile_choosing, play_multi, play_set, Run};

const PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/configuration_matrix/golden_sound.tsv"
);

/// Every this many named graphs is recorded.
const STRIDE: usize = 4;

fn digest(run: &Run) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut levels = Vec::new();
    let ids: std::collections::BTreeSet<&String> = run
        .quanta
        .iter()
        .flat_map(|quantum| quantum.keys())
        .collect();
    for id in ids {
        let Some(stream) = run.stream(id) else {
            continue;
        };
        for (channel, samples) in stream.iter().enumerate() {
            let mut energy = 0.0_f64;
            for sample in samples {
                let quantized = (f64::from(*sample) * 1.0e5).round() as i64;
                for byte in quantized.to_le_bytes() {
                    hash ^= u64::from(byte);
                    hash = hash.wrapping_mul(0x0100_0000_01b3);
                }
                energy += f64::from(*sample).powi(2);
            }
            let rms = (energy / samples.len().max(1) as f64).sqrt();
            levels.push(format!("{id}.{channel}={rms:.4}"));
        }
    }
    format!("{hash:016x}|{}", levels.join(","))
}

fn recorded() -> Vec<(String, Session)> {
    named_sessions()
        .into_iter()
        .enumerate()
        .filter(|(index, _)| index % STRIDE == 0)
        .map(|(_, named)| named)
        .collect()
}

fn legacy(session: &Session) -> String {
    let drive = noise_drive(session);
    let Ok(a) = compile_choosing(session, &drive, false, false) else {
        return "refuses".into();
    };
    match play_set(&a.set, &a.session, &drive) {
        Ok(run) => digest(&run),
        Err(_) => "fails".into(),
    }
}

fn product(session: &Session) -> String {
    match play_multi(session, &noise_drive(session)) {
        Ok(run) => digest(&run),
        Err(error) => format!("refuses: {}", error.to_string().replace(['\t', '\n'], " ")),
    }
}

fn read() -> BTreeMap<String, (String, String)> {
    std::fs::read_to_string(PATH)
        .unwrap_or_default()
        .replace("\r\n", "\n")
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            Some((
                parts.next()?.to_owned(),
                (
                    parts.next()?.strip_prefix("A=")?.to_owned(),
                    parts.next()?.strip_prefix("B=")?.to_owned(),
                ),
            ))
        })
        .collect()
}

/// Writes the file: `A` from the legacy dispatch where the file has none yet
/// (and while the legacy dispatch exists), `B` always from the product.
#[test]
fn write_the_golden_recordings() {
    if std::env::var_os("AUDIOROUTER_GOLDEN").is_none() {
        return;
    }
    let before = read();
    let mut text = String::new();
    for (name, session) in recorded() {
        let name = name.replace(['\t', '\n'], " ");
        let a = before
            .get(&name)
            .map_or_else(|| legacy(&session), |(a, _)| a.clone());
        text.push_str(&format!("{name}\tA={a}\tB={}\n", product(&session)));
    }
    std::fs::write(PATH, text).unwrap();
}

#[test]
fn the_product_still_plays_what_was_recorded() {
    let file = read();
    assert!(!file.is_empty(), "golden_sound.tsv is missing or empty");
    let mut changed = Vec::new();
    for (name, session) in recorded() {
        let name = name.replace(['\t', '\n'], " ");
        let Some((_, b)) = file.get(&name) else {
            changed.push(format!("{name}: not recorded"));
            continue;
        };
        let now = product(&session);
        if &now != b {
            changed.push(format!("{name}: recorded {b}, now {now}"));
        }
    }
    assert!(
        changed.is_empty(),
        "{} graph(s) play differently from golden_sound.tsv (AUDIOROUTER_GOLDEN=1 rewrites B):\n{}",
        changed.len(),
        changed
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(file.len(), recorded().len(), "a recorded graph is gone");
}

/// The recording is a record of today's sound: most graphs sound the same in
/// both dispatches, and where they differ the legacy side is on file.
#[test]
fn the_recording_has_both_sides_and_most_graphs_agree() {
    let file = read();
    let both = file
        .values()
        .filter(|(a, b)| a != "refuses" && a != "fails" && !b.starts_with("refuses"))
        .count();
    let same = file.values().filter(|(a, b)| a == b).count();
    assert!(
        both * 2 > file.len(),
        "{both} of {} have both sides",
        file.len()
    );
    assert!(same * 2 > file.len(), "{same} of {} agree", file.len());
}
