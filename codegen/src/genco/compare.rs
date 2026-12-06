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
//! differently (line breaks, blank lines) isn't a difference, and with their
//! imports one name a `use` each ([`expand_uses`]): genco merges the imports
//! of a module into one statement. What's written is each generator's own
//! output.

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
    "protocol",
    "error_shapes",
    "constant",
    "shapes",
    "cross_schema",
    "import_alias",
    "import_glob",
    "nested_namespace",
    "external_std",
    "validators",
    "validators_on_decode",
    "unions",
    "large_fixed_arrays_nested",
    "framing_jsonrpc",
    "handshake_none",
    "framing_datagram3",
    "handshake_comline2",
    "lockstep",
    "connections",
    "connections_async",
    "connections_jsonrpc",
    "connections_default",
    "format_json",
    "format_msgpack",
    "bounds",
    "chars",
    "dependency_protocol",
    "dependency_and_own_protocols",
    "nested_protocol",
];


/// Why genco writes a fixture's file differently from the existing generator.
const UNUSED_IMPORTS: &str = "the existing generator imports `CallError`, `Envelope` and `Fault` for every protocol file, \
     and `admin`'s functions are all one-way, which use none of them: genco imports what a file uses";
const PER_PROTOCOL: &str = "the connection's handshake compares schemas per protocol, and genco writes against the \
     runtime's `PerProtocolHandshake` with the handshake's mapped type, where the existing generator writes \
     `comline@2`'s own API";


/// Where genco is meant to differ from the existing generator: the fixture,
/// a file that differs, and why. A fixture differing in any file it doesn't
/// list fails, and so does one of its listed files coming out the same.
const DIFFERS_ON_PURPOSE: &[(&str, &str, &str)] = &[
    ("connections_subset", "conformance/admin.rs", UNUSED_IMPORTS),
    ("connections_subset", "connection.rs", PER_PROTOCOL),
    ("handshake_comline2", "connection.rs", PER_PROTOCOL),
    ("connections_default", "connection.rs", PER_PROTOCOL),
    ("dependency_and_own_protocols", "connection.rs", PER_PROTOCOL),
    ("nested_protocol", "connection.rs", PER_PROTOCOL),
];


/// Doc lines genco words differently on purpose, everywhere they appear: the
/// existing generator's line, and genco's. The existing output is reworded
/// before comparing, so the rest of a file is still held to match
/// (comline-rust#157: generated text names no particular handshake).
const REWORDED: &[(&str, &str)] = &[
    (
        "/// Fails with `RuntimeError::Unavailable` when the connection ran a `comline@2`",
        "/// Fails with `RuntimeError::Unavailable` when the connection's handshake",
    ),
    (
        "/// handshake that didn't accept this protocol: the Hello didn't list it, or the",
        "/// negotiated its protocols and didn't accept this one: this end didn't list it,",
    ),
    (
        "/// peer refused it. A connection opened without one accepts it.",
        "/// or the peer refused it. A connection that didn't negotiate accepts it.",
    ),
];

/// The existing generator's `contents` with [`REWORDED`] applied.
fn reworded(contents: &str) -> String {
    REWORDED.iter().fold(contents.to_string(), |text, (old, new)| text.replace(old, new))
}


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
    // Without rustfmt every layout difference counts, and nothing would be
    // the same: a toolchain installed without it (CI's beta and the tools
    // image) can't make the comparison.
    let rustfmt = Command::new("rustfmt").arg("--version").output();
    if !rustfmt.is_ok_and(|output| output.status.success()) {
        eprintln!("skipped: no rustfmt to compare the generators' output with");
        return;
    }

    let mut report = Vec::new();
    let mut failures = Vec::new();

    for fx in corpus() {
        let outcome = compare(&fx);
        let ported = PORTED.contains(&fx.name);
        let mut on_purpose: Vec<&Path> = DIFFERS_ON_PURPOSE
            .iter()
            .filter(|(name, ..)| *name == fx.name)
            .map(|(_, file, _)| Path::new(file))
            .collect();
        on_purpose.sort();
        if !on_purpose.is_empty() {
            match &outcome {
                Outcome::Differs(paths) if paths.iter().map(PathBuf::as_path).eq(on_purpose.iter().copied()) => {},
                _ => failures.push(format!(
                    "{}: {outcome}, but exactly {} are to differ (`DIFFERS_ON_PURPOSE` says why)",
                    fx.name,
                    on_purpose.iter().map(|p| format!("`{}`", p.display())).collect::<Vec<_>>().join(", ")
                )),
            }
            report.push(format!("~ {:<30} {outcome} (on purpose)", fx.name));
            continue;
        }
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
        "genco against the existing generator, {same} of {} the same (* = ported, ~ = differs on purpose):\n{}",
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
    let expected_contents = |path: &Path| contents(&expected, path).map(|text| reworded(&text));
    let differing: Vec<PathBuf> = paths
        .into_iter()
        .filter(|path| expected_contents(path) != contents(&actual, path))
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
        Ok(output) if output.status.success() => expand_uses(&String::from_utf8_lossy(&output.stdout)),
        _ => contents.to_string(),
    }
}


/// `source` with its top-level imports one name a statement, sorted, where
/// the first of them was: `use a::{B, C};` is `use a::B;` and `use a::C;`,
/// and `use a::b::{self as c};` is `use a::b as c;`.
fn expand_uses(source: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut uses: Vec<String> = Vec::new();
    let mut at = None;
    let mut statement: Option<String> = None;

    for line in source.lines() {
        if let Some(text) = statement.as_mut() {
            text.push_str(line.trim());
        } else if line.starts_with("use ") {
            statement = Some(line.to_string());
            at.get_or_insert(lines.len());
        } else {
            lines.push(line.to_string());
            continue;
        }

        let Some(text) = statement.take_if(|text| text.ends_with(';')) else { continue };
        let path = text.trim_start_matches("use ").trim_end_matches(';');
        match path.split_once("::{") {
            Some((prefix, names)) => {
                for name in names.trim_end_matches('}').split(',').map(str::trim).filter(|n| !n.is_empty()) {
                    uses.push(match name.strip_prefix("self as ") {
                        Some(alias) => format!("use {prefix} as {alias};"),
                        None => format!("use {prefix}::{name};"),
                    });
                }
            },
            None => uses.push(format!("use {path};")),
        }
    }

    uses.sort();
    uses.dedup();
    if let Some(at) = at {
        lines.splice(at..at, uses);
    }
    lines.join("\n") + "\n"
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
