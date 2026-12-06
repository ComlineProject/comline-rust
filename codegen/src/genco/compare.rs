//! The genco generator against the existing one ([`generate_rust`]), over the
//! conformance corpus: every fixture through both, file by file.
//!
//! A fixture in [`PORTED`] has to come out of both the same; the rest are
//! reported, so how far the port has come is one test run away. A fixture
//! that comes out the same without being in [`PORTED`] fails too, so the list
//! keeps up with the port. Both outputs are written under
//! `target/genco-compare/<fixture>/{rust,genco}/`, to diff with any tool:
//!
//! ```text
//! cargo test -p comline-codegen-rust --lib genco::compare -- --nocapture
//! diff -r target/genco-compare/<fixture>/rust target/genco-compare/<fixture>/genco
//! ```
//!
//! Rust sources are compared after `rustfmt`, so layout genco decides
//! differently (line breaks, blank lines) isn't a difference. What's written
//! is each generator's own output.

//
use std::fmt;
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

//
use crate::generator::generate_rust;

//
use comline_codegen::{connections, facts, GenerateRequest, GeneratedFile, PackageMeta, TargetLanguage};
use comline_conformance::{corpus, facts_for, Fixture};
use comline_core::schema::idl::annotations::DEFAULT_FORMAT;



/// The fixtures the port covers: each comes out of both generators the
/// same, or both refuse it.
const PORTED: &[&str] = &[
    "primitives",
    "optional_and_arrays",
    "enum_basic",
    "type_refs",
    "constant",
    "shapes",
    "cross_schema",
    "import_alias",
    "import_glob",
    "nested_namespace",
    "external_std",
    "bounds",
    "chars",
    "unions",
    "large_fixed_arrays_nested",
    "lockstep",
    "framing_jsonrpc",
];


/// What one fixture came to.
enum Outcome {
    /// Both generated the same files.
    Same,
    /// These files differ, or only one generator wrote them.
    Differs(Vec<PathBuf>),
    /// The genco generator returned an error the existing one didn't.
    Failed(String),
    /// The genco generator panicked (a `todo!()`, most likely).
    Panicked(String),
    /// Both refuse it, so there's nothing to compare.
    Refused,
    /// The existing generator refuses it and the genco one doesn't.
    NotRefused,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Outcome::Same => write!(f, "same"),
            Outcome::Differs(paths) => {
                let paths: Vec<_> = paths.iter().map(|p| p.display().to_string()).collect();
                write!(f, "differs: {}", paths.join(", "))
            },
            Outcome::Failed(error) => write!(f, "failed: {error}"),
            Outcome::Panicked(message) => write!(f, "panicked: {message}"),
            Outcome::Refused => write!(f, "refused by both"),
            Outcome::NotRefused => write!(f, "refused by the existing generator only"),
        }
    }
}


#[test]
fn genco_generates_what_the_existing_generator_does() {
    let mut report = Vec::new();
    let mut failures = Vec::new();

    for fx in corpus() {
        let outcome = compare(&fx);
        let ported = PORTED.contains(&fx.name);
        match (&outcome, ported) {
            (Outcome::Same | Outcome::Refused, true) => {},
            (Outcome::Same | Outcome::Refused, false) => {
                failures.push(format!("{}: {outcome} now - add it to PORTED", fx.name))
            },
            (_, true) => failures.push(format!("{}: {outcome}", fx.name)),
            (_, false) => {},
        }
        report.push(format!("{} {:<30} {outcome}", if ported { "*" } else { " " }, fx.name));
    }

    let same = report.iter().filter(|line| line.ends_with(" same")).count();
    eprintln!(
        "genco against the existing generator, {same} of {} the same (* = ported):\n{}",
        report.len(),
        report.join("\n")
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}


/// Runs `fx` through both generators, writes both outputs, and compares them.
fn compare(fx: &Fixture) -> Outcome {
    let req = request(fx);
    let expected = generate_rust(&req).ok();
    let actual = match catch_unwind(AssertUnwindSafe(|| super::generate(&req))) {
        Ok(Ok(files)) => files,
        Ok(Err(_)) if expected.is_none() => return Outcome::Refused,
        Ok(Err(error)) => return Outcome::Failed(error.to_string()),
        Err(panic) => return Outcome::Panicked(panic_message(panic)),
    };
    let Some(expected) = expected else { return Outcome::NotRefused };

    write_out(fx.name, "rust", &expected);
    write_out(fx.name, "genco", &actual);

    let mut paths: Vec<&Path> = expected.iter().chain(&actual).map(|f| f.path.as_path()).collect();
    paths.sort();
    paths.dedup();

    let contents = |files: &[GeneratedFile], path: &Path| {
        files.iter().find(|f| f.path == path).map(|f| normalized(path, &f.contents))
    };
    let differing: Vec<PathBuf> = paths
        .into_iter()
        .filter(|path| contents(&expected, path) != contents(&actual, path))
        .map(Path::to_path_buf)
        .collect();

    if differing.is_empty() { Outcome::Same } else { Outcome::Differs(differing) }
}


/// The request the conformance harness builds for `fx`, at this generator's
/// floor: the official encodings, and the package's facts where it needs them.
fn request(fx: &Fixture) -> GenerateRequest {
    let wire_format = fx.wire_format.unwrap_or(DEFAULT_FORMAT).to_string();
    let mut req = GenerateRequest {
        mode: fx.mode,
        schemas: fx.schemas.clone(),
        package: PackageMeta { name: "conformance".into(), version: "0.0.0".into() },
        target: TargetLanguage { language: "rust".into(), version: crate::LANG_VERSION.into() },
        wire_format: wire_format.clone(),
        external_std: fx.external_std,
        validate_on_decode: fx.validate_on_decode,
        async_api: fx.async_api,
        encodings: comline_codegen::encodings::official_for("rust"),
        facts: None,
        dependencies: fx.dependencies.iter().map(|d| d.to_string()).collect(),
        provenance: Default::default(),
    };

    // Only a package that needs them gets facts, its own protocols' alone.
    if facts::needed_in(&req) {
        let own: Vec<_> = fx.schemas
            .iter()
            .filter(|(namespace, _)| !connections::is_dependency(req.packages(), namespace))
            .cloned()
            .collect();
        req.facts = Some(facts_for(&own, &wire_format));
    }

    req
}


/// A Rust source after `rustfmt`, or as it is when it isn't one or doesn't
/// parse (the difference then shows as is).
fn normalized(path: &Path, contents: &str) -> String {
    if path.extension().is_none_or(|ext| ext != "rs") {
        return contents.to_string();
    }

    let child = Command::new("rustfmt")
        .args(["--edition", "2024"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return contents.to_string() };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(contents.as_bytes());
    }

    match child.wait_with_output() {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout).into_owned(),
        _ => contents.to_string(),
    }
}


/// Writes one generator's files under `target/genco-compare/<fixture>/<side>/`.
fn write_out(fixture: &str, side: &str, files: &[GeneratedFile]) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target/genco-compare")
        .join(fixture)
        .join(side);
    let _ = std::fs::remove_dir_all(&dir);

    for file in files {
        let path = dir.join(&file.path);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, &file.contents);
    }
}


fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_else(|| "(no message)".into())
}
