//! What the generator's tests and benchmarks share: the generator as the
//! conformance harness sees it, and the request `comline generation` sends for
//! a fixture.
#![allow(dead_code)]

use std::process::Command;

use comline_codegen::{connections, facts, GenerateRequest, Mode, PackageMeta, TargetLanguage};
use comline_conformance::harness::Generator;
use comline_conformance::Fixture;
use comline_core::schema::ir::frozen::unit::{ConfigValue, FrozenUnit};
use comline_core::schema::ir::frozen::unit_items;

pub const GENERATOR: Generator = Generator {
    language: "rust",
    generate: comline_codegen_rust::generate_rust,
    register: comline_codegen_rust::register,
    support: comline_codegen_rust::SUPPORT,
    versions: comline_codegen_rust::VERSIONS,
    // Held to what cargo says by `tests/corpus_compiles.rs`.
    uncompiled: Some(&[]),
};

/// The request for `fx` in `mode`, with the facts its protocols' wire numbers
/// come from, and the package's dependencies.
pub fn request(fx: &Fixture, mode: Mode, async_api: bool) -> GenerateRequest {
    let wire_format = fx
        .wire_format
        .map_or_else(|| "comline.packed@1".to_string(), str::to_string);
    let dependencies: Vec<String> = fx.dependencies.iter().map(|d| d.to_string()).collect();
    let own: Vec<_> = fx
        .schemas
        .iter()
        .filter(|(namespace, _)| !connections::is_dependency(comline_codegen::protocol::Packages::named(&dependencies), namespace))
        .cloned()
        .collect();
    let mut req = GenerateRequest {
        mode,
        schemas: fx.schemas.clone(),
        package: PackageMeta {
            name: "conformance".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: wire_format.clone(),
        external_std: fx.external_std,
        validate_on_decode: fx.validate_on_decode,
        async_api,
        wire: comline_codegen::wire::official_for("rust"),
        facts: None,
        dependencies,
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: fx.connection_sets.clone(),
    };
    if facts::needed_in(&req) {
        req.facts = Some(comline_conformance::facts_with_sets(&own, &wire_format, &fx.connection_sets));
    }
    req
}

/// `fx`'s protocols moved off a connection onto the lockstep `Client` /
/// `Server` (`@envelope = "comline.call@1"`).
pub fn lockstep(mut fx: Fixture) -> Fixture {
    for (_, units) in &mut fx.schemas {
        for unit in units.iter_mut() {
            if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = unit {
                parameters.push(FrozenUnit::Property {
                    name: "envelope".into(),
                    value: ConfigValue::Str("comline.call@1".into()),
                });
            }
        }
    }
    fx
}

/// The cargo that builds a generated crate. `COMLINE_RUST_TOOLCHAIN=1.85.0`
/// builds it with that toolchain (through rustup) instead of the one running
/// this test: how CI proves the generator's floor.
pub fn cargo_command() -> Command {
    match std::env::var("COMLINE_RUST_TOOLCHAIN")
        .ok()
        .filter(|t| !t.is_empty())
    {
        Some(toolchain) => {
            let mut rustup = Command::new("rustup");
            rustup.args(["run", &toolchain, "cargo"]);
            rustup
        }
        None => Command::new(env!("CARGO")),
    }
}

/// What to add to a generated crate's manifest (a workspace's, for several)
/// to build against a sibling `runtime` checkout instead of the `RUNTIME_REV`
/// the generator pins, for local iteration; empty otherwise. Without this, a
/// runtime change and the generator change that needs it cannot both be proved
/// until the runtime is merged and a rev exists to point at - which is the
/// wrong way round. Set `COMLINE_RUNTIME_PATH=../runtime/runtime/core`.
///
/// An empty value counts as unset, so `COMLINE_RUNTIME_PATH=` in a shell falls
/// back to the pinned rev rather than panicking on an empty path.
pub fn runtime_patch() -> String {
    let Some(runtime) = std::env::var("COMLINE_RUNTIME_PATH").ok().filter(|p| !p.is_empty()) else {
        return String::new();
    };
    let runtime = std::fs::canonicalize(&runtime)
        .unwrap_or_else(|e| panic!("COMLINE_RUNTIME_PATH {runtime}: {e}"));
    format!(
        "\n[patch.\"https://github.com/ComlineProject/runtime\"]\n\
         comline-runtime = {{ path = {runtime:?} }}\n"
    )
}
