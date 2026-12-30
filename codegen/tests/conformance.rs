//! The conformance corpus (`comline-conformance`, in ComlineProject/generation)
//! run over this generator: its output for every fixture, at each of its
//! version boundaries, against the goldens under `tests/golden/`; the
//! generator protocol round trip; and the proof of every claim in `SUPPORT`,
//! with the report `FEATURES.md` and `features.json` at the repository root.
//! Regenerate the goldens and the report with:
//!
//! ```text
//! CONFORMANCE_BLESS=1 cargo test -p comline-codegen-rust --test conformance
//! ```
//!
//! A blessed golden is a snapshot of what the generator does now: a diff in
//! one is a change to what it emits, to be read as one.

use std::path::Path;

use comline_conformance::harness;

mod common;

use common::GENERATOR;

#[test]
fn the_protocol_generates_what_the_generator_does() {
    harness::the_protocol_generates_what_the_generator_does(&GENERATOR);
}

#[test]
fn corpus_matches_golden() {
    harness::corpus_matches_golden(
        &GENERATOR,
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden"),
    );
}

#[test]
fn support_is_proven() {
    harness::support_is_proven(
        &GENERATOR,
        &Path::new(env!("CARGO_MANIFEST_DIR")).join(".."),
    );
}

/// `benches/generate.rs` times every fixture the generator generates, and
/// names no other.
#[test]
fn every_fixture_is_benched() {
    let benches = include_str!("../benches/generate.rs");
    let benched: Vec<&str> = benches
        .lines()
        .filter_map(|line| line.strip_prefix("#[bench::")?.split_once('('))
        .map(|(name, _)| name)
        .collect();
    let mut generated: Vec<&str> =
        harness::cases(&GENERATOR).iter().map(|case| case.fixture).collect();
    generated.dedup();
    assert_eq!(benched, generated);
}

/// Which wire entries to use, and what one does, come from `comline_codegen`:
/// a declared entry is used the way an official one is.
#[test]
fn no_official_wire_entry_is_named() {
    comline_conformance::wire_names::assert_unnamed(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/genco"));
}
