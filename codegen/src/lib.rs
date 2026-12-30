//! Rust code generator.
//!
//! - `code` — one `<namespace>.rs` per schema: serde data types, plain traits,
//!   C-like enums (ported from `comline-core`'s `codelib_gen::rust` in de-rot G1).
//! - `lib` — a buildable crate: `Cargo.toml` + `src/lib.rs` + `src/<namespace>.rs`.
//!
//! FFI / `dylib` (G2c) targets a pre-audit `FrozenUnit` and needs a rewrite, not
//! a port — the modules are kept for reference but not built:
//!   `rust_c_ffi/`, `rust_abi_stable/`, `lib_gen_rust/`, `lib_gen_rust_c_ffi/`.
//! See `design/generation.md`.

// Relative modules
mod ident;
mod message;
mod deps_pin;
mod genco;

// Re-exports
pub use deps_pin::STD_REV;

// External modules
use comline_codegen::docs::{DocsTable, Topic};
use comline_codegen::features::{Feature, Support, SupportTable};
use comline_codegen::versions::Versions;
use comline_codegen::Generator;


/// The oldest toolchain this generator generates for, its floor - what a
/// congregation names as `rust#1.85.0`. Any later version reaches it too.
///
/// 1.85 because generated code can't build below it: the runtime's
/// dependencies use the 2024 edition, which cargo before 1.85 can't parse.
/// CI builds every generated test crate with this toolchain.
/// Public so `xtask`, which generates `comline_std` through the very same
/// entry point every consumer uses, can state it rather than repeat the
/// literal.
pub const LANG_VERSION: &str = "1.85.0";

/// Which Rust versions this generator handles. No output changes above the
/// floor: the 2024 edition, `async fn` in traits and `core::error::Error`
/// are all available at it. CI compiles the generated code with the floor
/// and with stable Rust (1.99), and Rust promises newer compilers build
/// older code.
pub const VERSIONS: Versions = Versions {
    floor: LANG_VERSION,
    changes: &[],
    verified_up_to: "1.99",
    forward_compatible: true,
};

/// What this generator implements, feature by feature. Each claim is proven
/// by `comline-conformance`, not taken on trust: see `comline_codegen::features`.
pub const SUPPORT: SupportTable = &[
    (Feature::Structs, Support::supported()),
    (Feature::Enums, Support::supported()),
    (Feature::OptionalFields, Support::supported()),
    (Feature::Arrays, Support::supported()),
    (Feature::FixedArrays, Support::supported()),
    (
        Feature::LargeFixedArraysNested,
        Support::unsupported(
            "a fixed array over 32 elements renders only as a struct or error field's own, \
             non-optional type (serde's derive stops at 32)",
        )
        .tracked("comline-rust#146"),
    ),
    (
        Feature::Unions,
        Support::unsupported("Rust has no anonymous sum type to render one as")
            .tracked("comline-rust#51"),
    ),
    (Feature::TypeAliases, Support::supported()),
    (Feature::Constants, Support::supported()),
    (Feature::Protocols, Support::supported()),
    (Feature::Errors, Support::supported()),
    (Feature::Throws, Support::supported()),
    (Feature::Validators, Support::supported()),
    (Feature::Imports, Support::supported()),
    (Feature::NestedNamespaces, Support::supported()),
    (Feature::LibMode, Support::supported()),
    (Feature::ExternalStd, Support::supported()),
    (Feature::LinkedDependencies, Support::supported()),
    (Feature::ValidateOnDecode, Support::supported()),
    (Feature::EnvelopeJsonRpc, Support::supported()),
    (Feature::HandshakeNone, Support::supported()),
    (Feature::EnvelopeCall3, Support::supported()),
    (Feature::Handshake2, Support::supported()),
    (Feature::Connections, Support::supported()),
    (Feature::Async, Support::supported()),
    (Feature::FormatPacked, Support::supported()),
    (Feature::FormatJson, Support::supported()),
    (Feature::FormatMsgPack, Support::supported()),
    (Feature::Bounds, Support::supported()),
    (Feature::Chars, Support::supported()),
    (Feature::ConnectionSets, Support::supported()),
];

/// The documentation pages this generator points users at, by topic.
pub const DOCS: DocsTable = &[(
    Topic::Connections,
    "https://comlineproject.github.io/docs/languages/rust/connections/#when-theyre-generated",
)];

/// Generate Rust for `req`.
pub fn generate_rust(req: &comline_codegen::GenerateRequest) -> eyre::Result<Vec<comline_codegen::GeneratedFile>> {
    genco::generate(req)
}

/// What this generator bumps when its output for the same request changes
/// shape, so crates it generated before can't be linked as if they matched
/// (generation#180). A release that leaves the output alone keeps it.
pub const API_REVISION: u32 = 4;

/// The parts of its generation fingerprint beyond the request's options:
/// the `comline-runtime` revision a crate it generates depends on, and the
/// `comline_std` one when it references std there (`external_std`). Two
/// crates pinning different ones would put two copies of each in one build,
/// whose types don't match (comline-rust#168).
///
/// `comline_std` itself is generated without `external_std`, so its own
/// fingerprint doesn't name the revision that holds it.
fn parts(req: &comline_codegen::GenerateRequest) -> std::collections::BTreeMap<String, String> {
    let mut parts = std::collections::BTreeMap::from([(
        "comline-runtime".to_string(),
        deps_pin::RUNTIME_REV.to_string(),
    )]);
    if req.external_std {
        parts.insert("comline_std".to_string(), deps_pin::STD_REV.to_string());
    }
    parts
}

/// The Rust generator, as it registers.
pub const GENERATOR: Generator = Generator {
    language: "rust",
    ext: "rs",
    version: env!("CARGO_PKG_VERSION"),
    generate: generate_rust,
    support: SUPPORT,
    versions: VERSIONS,
    docs: DOCS,
    api_revision: API_REVISION,
    parts,
};

/// Contribute the Rust generator to a CLI's [`Registry`](comline_codegen::Registry).
pub fn register(registry: &mut comline_codegen::Registry) {
    registry.register(GENERATOR);
}
