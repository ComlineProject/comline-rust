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

// The two generators on trial (generation#162), each behind its feature so
// either can be built and measured alone.
#[cfg(feature = "existing")]
mod bounds;
#[cfg(feature = "existing")]
mod generator;
#[cfg(feature = "existing")]
mod names;
#[cfg(feature = "existing")]
mod validate;
#[cfg(feature = "genco")]
mod genco;

#[cfg(not(any(feature = "existing", feature = "genco")))]
compile_error!("enable a generator: the `existing` feature, `genco`, or both");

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
    (Feature::ValidateOnDecode, Support::supported()),
    (Feature::FramingJsonRpc, Support::supported()),
    (Feature::HandshakeNone, Support::supported()),
    (Feature::FramingDatagram3, Support::supported()),
    (Feature::HandshakeComline2, Support::supported()),
    (Feature::Connections, Support::supported()),
    (Feature::Async, Support::supported()),
    (Feature::FormatPacked, Support::supported()),
    (Feature::FormatJson, Support::supported()),
    (Feature::FormatMsgPack, Support::supported()),
    (Feature::Bounds, Support::supported()),
    (Feature::Chars, Support::supported()),
];

/// The documentation pages this generator points users at, by topic.
pub const DOCS: DocsTable = &[(
    Topic::Connections,
    "https://comlineproject.github.io/docs/languages/rust/connections/#when-theyre-generated",
)];

/// Generate Rust for `req`.
///
/// With both generators built (the default), the existing one generates,
/// unless `COMLINE_RUST_GENCO` is set, which hands over to the genco port
/// (generation#162) so the whole test suite can run against it. With only
/// one built, that one generates.
pub fn generate_rust(req: &comline_codegen::GenerateRequest) -> eyre::Result<Vec<comline_codegen::GeneratedFile>> {
    #[cfg(all(feature = "existing", feature = "genco"))]
    return match std::env::var_os("COMLINE_RUST_GENCO") {
        Some(_) => genco::generate(req),
        None => generator::generate_rust(req),
    };
    #[cfg(all(feature = "existing", not(feature = "genco")))]
    return generator::generate_rust(req);
    #[cfg(all(feature = "genco", not(feature = "existing")))]
    return genco::generate(req);
}

/// Each generator by name, for the measurements of generation#162
/// (`examples/measure.rs`). Not part of the API.
#[doc(hidden)]
#[cfg(all(feature = "existing", feature = "genco"))]
pub mod trial {
    use comline_codegen::{GenerateRequest, GeneratedFile};

    pub fn existing(req: &GenerateRequest) -> eyre::Result<Vec<GeneratedFile>> {
        crate::generator::generate_rust(req)
    }

    pub fn genco(req: &GenerateRequest) -> eyre::Result<Vec<GeneratedFile>> {
        crate::genco::generate(req)
    }
}

/// Contribute the Rust generator to a CLI's [`Registry`](comline_codegen::Registry).
pub fn register(registry: &mut comline_codegen::Registry) {
    registry.register(Generator {
        language: "rust",
        ext: "rs",
        generate: generate_rust,
        support: SUPPORT,
        versions: VERSIONS,
        docs: DOCS,
    });
}
