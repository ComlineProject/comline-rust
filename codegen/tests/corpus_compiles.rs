//! What the generator emits for every conformance fixture compiles: the
//! evidence behind the level `compiles` in `features.json`, where a feature is
//! at it when every fixture that proves it is (`Generator::uncompiled`).
//!
//! A fixture's golden is source files, most without the crate around them
//! (`code` mode), which whoever generates them has. Here those get what their
//! user would write, a manifest and `mod` declarations, so what's built is the
//! golden's own files. All the crates are in one workspace, so the runtime is
//! built once.
//!
//! `compiles.rs` builds hand-written schemas, to check what the generated code
//! does; this covers the corpus, so a feature can't be claimed without it. Like
//! it, this needs the network, and builds with `COMLINE_RUST_TOOLCHAIN`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use comline_codegen::{GenerateRequest, GeneratedFile, Mode};
use comline_conformance::harness::{self, Case};
use comline_core::schema::ir::frozen::unit::FrozenUnit;

mod common;

use common::{cargo_command, runtime_patch, GENERATOR};

fn generate(request: &GenerateRequest) -> Vec<GeneratedFile> {
    (GENERATOR.generate)(request).expect("generation")
}

fn write(root: &Path, files: &[GeneratedFile]) {
    for file in files {
        let path = root.join(&file.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &file.contents).unwrap();
    }
}

/// A crate's name for a case: its fixture's, and its version past the floor.
fn crate_name(case: &Case) -> String {
    match case.version == GENERATOR.versions.floor {
        true => case.fixture.to_string(),
        false => format!("{}-{}", case.fixture, case.version.replace('.', "-")),
    }
}

/// `modules`, which `code` mode generated, under `src/` and declared: at the end
/// of the module each is in, which is `lib.rs` for the outermost ones.
fn declared(modules: Vec<GeneratedFile>) -> Vec<GeneratedFile> {
    let mut contents: BTreeMap<PathBuf, String> = modules
        .into_iter()
        .map(|module| (module.path, module.contents))
        .collect();
    let mut declarations = BTreeSet::new();
    for path in contents.keys() {
        let mut module = path.with_extension("");
        while let Some(parent) = module.parent().map(Path::to_path_buf) {
            let name = module.file_name().unwrap().to_str().unwrap().to_string();
            let within = match parent == Path::new("") {
                true => PathBuf::from("lib.rs"),
                false => parent.with_extension("rs"),
            };
            declarations.insert((within, name));
            if parent == Path::new("") {
                break;
            }
            module = parent;
        }
    }
    for (within, name) in declarations {
        *contents.entry(within).or_default() += &format!("\npub mod {name};\n");
    }
    contents
        .into_iter()
        .map(|(path, contents)| GeneratedFile { path: Path::new("src").join(path), contents })
        .collect()
}

/// The manifest of a crate `code` mode's `files` go in: what `lib` mode writes
/// for a package with a protocol, and what the files say to add to it.
fn manifest(name: &str, async_api: bool, files: &[GeneratedFile]) -> GeneratedFile {
    let cases = harness::cases(&GENERATOR);
    let protocol = cases.into_iter().find(|c| c.fixture == "protocol").expect("the `protocol` fixture");
    let mut request = GenerateRequest { mode: Mode::Lib, async_api, ..protocol.request };
    request.package.name = name.to_string();
    let path = Path::new("Cargo.toml");
    let mut manifest = generate(&request)
        .into_iter()
        .find(|f| f.path == path)
        .expect("`lib` mode writes a manifest");
    // `// This file uses … - add it to your Cargo.toml:`, then the line to add.
    for file in files {
        let mut lines = file.contents.lines();
        while let Some(line) = lines.next() {
            if !(line.starts_with("// This file uses") && line.ends_with("your Cargo.toml:")) {
                continue;
            }
            let dependency = lines.next().and_then(|l| l.strip_prefix("// ")).expect("a line to add");
            let (package, _) = dependency.split_once(" = ").expect("a dependency");
            if !manifest.contents.contains(&format!("\n{package} = ")) {
                manifest.contents += &format!("{dependency}\n");
            }
        }
    }
    manifest
}

/// Writes `case` to `root` as a crate called `name`, with the crate of each
/// dependency it links under `deps/`, as `comline generation` lays them out.
fn write_crate(root: &Path, name: &str, case: &Case) {
    let mut request = case.request.clone();
    request.package.name = name.to_string();
    let mut files = generate(&request);
    if request.mode == Mode::Code {
        files = declared(files);
        files.push(manifest(name, request.async_api, &files));
    }
    write(root, &files);

    for dependency in case.request.linked.keys() {
        // Its schemas at its own root, as its own compile names them.
        let own: Vec<(String, Vec<FrozenUnit>)> = case
            .request
            .schemas
            .iter()
            .filter_map(|(namespace, units)| {
                let own = namespace.strip_prefix(dependency.as_str())?.strip_prefix('/')?;
                Some((own.to_string(), units.clone()))
            })
            .collect();
        let mut request = request.clone();
        request.package.name = dependency.clone();
        request.schemas = own;
        request.dependencies.clear();
        request.linked.clear();
        write(&root.join("deps").join(dependency), &generate(&request));
    }
}

#[test]
fn the_corpus_compiles() {
    let cases = harness::cases(&GENERATOR);
    let dir: PathBuf =
        std::env::temp_dir().join(format!("comline-rust-corpus-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);

    let mut members = Vec::new();
    for case in &cases {
        let name = crate_name(case);
        write_crate(&dir.join(&name), &name, case);
        members.push(format!("{name:?}"));
        members.extend(case.request.linked.keys().map(|d| format!("\"{name}/deps/{d}\"")));
    }
    let manifest = format!(
        "[workspace]\nresolver = \"3\"\nmembers = [{}]\n{}",
        members.join(", "),
        runtime_patch()
    );
    fs::write(dir.join("Cargo.toml"), manifest).unwrap();

    let build = |args: &[&str]| {
        let mut cargo: Command = cargo_command();
        cargo
            .args(["build", "--quiet"])
            .args(args)
            .current_dir(&dir)
            .env("CARGO_TARGET_DIR", dir.join("target"))
            .output()
            .expect("run cargo build")
    };
    // Everything at once, then each crate for its own result.
    build(&["--workspace", "--keep-going"]);
    let mut failed = BTreeSet::new();
    let mut errors = String::new();
    for case in &cases {
        let name = crate_name(case);
        let built = build(&["-p", &name]);
        if !built.status.success() {
            failed.insert(case.fixture);
            errors += &format!("--- {name} ---\n{}\n", String::from_utf8_lossy(&built.stderr));
        }
    }

    let expected: BTreeSet<&str> =
        GENERATOR.uncompiled.unwrap_or_default().iter().map(|(fixture, _)| *fixture).collect();
    assert_eq!(
        failed,
        expected,
        "the fixtures that don't compile aren't the ones `uncompiled` lists; left at {}:\n{errors}",
        dir.display()
    );
    let _ = fs::remove_dir_all(&dir);
}
