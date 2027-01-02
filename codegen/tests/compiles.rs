//! Generate a `lib` crate for a protocol and actually `cargo build` it against
//! `comline-runtime`. Proves the emitted params structs / error enums /
//! provider trait / `Dispatch` impl / `Client` stub all compile — string
//! assertions can't.
//!
//! Needs network (the generated `Cargo.toml` git-deps `comline-runtime`) and a
//! full runtime compile, so it is a touch slow.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use comline_codegen::validation::ValidateOnDecode;
use comline_codegen::{GenerateRequest, Mode, PackageMeta, TargetLanguage};
use comline_codegen_rust::generate_rust;
use comline_core::schema::ir::frozen::types::{Literal, PrimitiveType, TypeRef};
use comline_core::schema::ir::frozen::unit_items;
use comline_core::schema::ir::frozen::unit::{ConfigValue, FrozenArgument, FrozenUnit, Guarantee};
use comline_core::wire::WireKind;

mod common;

use common::cargo_command;

/// The type a schema spells `written` - a primitive name, a named type, or
/// either followed by `[]` / `[N]`.
fn type_of(written: &str) -> TypeRef {
    if let Some(rest) = written.strip_suffix(']') {
        let (element, length) = rest.rsplit_once('[').expect("an array type");
        return TypeRef::Array {
            element: Box::new(type_of(element)),
            length: (!length.is_empty()).then(|| length.parse().expect("an array length")),
            max: None,
        };
    }
    match PrimitiveType::from_name(written) {
        Some(p) => TypeRef::Primitive(p),
        None => TypeRef::Named(written.to_string()),
    }
}

fn field(name: &str, ty: &str) -> FrozenUnit {
    FrozenUnit::Field(unit_items::Field {
        docstring: None,
        parameters: vec![],
        optional: false,
        name: name.into(),
        ty: type_of(ty),
        default: None,
        span: (0, 0),
    })
}

fn arg(name: &str, ty: TypeRef) -> FrozenArgument {
    FrozenArgument {
        name: name.into(),
        ty,
        span: (0, 0),
        parameters: vec![],
    }
}

fn function(
    name: &str,
    args: Vec<FrozenArgument>,
    ret: Option<TypeRef>,
    throws: Vec<u16>,
) -> FrozenUnit {
    FrozenUnit::Function(unit_items::Function {
        docstring: String::new(),
        parameters: vec![],
        name: name.into(),
        arguments: args,
        _return: ret,
        throws,
        span: (0, 0),
    })
}

/// A schema with a struct, an `error`, and a protocol exercising: a throwing
/// call, a non-throwing call returning a list, a zero-arg call, and a
/// `TypeRef::Unit` return. `@envelope = "comline.call@1"` keeps it on the `comline.call@1`
/// stack even though the compile test sets a `jsonrpc` package default — so the
/// `comline.call@1` path (with all this machinery) still gets built.
fn chat_schema() -> Vec<FrozenUnit> {
    vec![
        FrozenUnit::Struct(unit_items::Struct {
            docstring: None,
            parameters: vec![],
            name: "Message".into(),
            fields: vec![field("body", "string"), field("seq", "u64")],
            span: (0, 0),
        }),
        FrozenUnit::Error(unit_items::Error {
            docstring: None,
            parameters: vec![],
            ordinal: 0,
            imported_from: None,
            name: "Rejected".into(),
            message: "rejected: {self.why}".into(),
            fields: vec![field("why", "string")],
            span: Some((0, 0)),
            message_span: None,
            uninterpolated: vec![],
        }),
        FrozenUnit::Protocol(unit_items::Protocol {
            docstring: "Chat".into(),
            parameters: vec![FrozenUnit::Property {
                name: "envelope".into(),
                value: ConfigValue::Str("comline.call@1".into()),
            }],
            name: "Chat".into(),
            functions: vec![
                function(
                    "send",
                    vec![arg("msg", TypeRef::Named("Message".to_string()))],
                    Some(TypeRef::Named("Message".to_string())),
                    vec![0],
                ),
                // a `str` arg + a primitive: exercises the borrowed params
                // struct (`&'de str`) alongside an owned field
                function(
                    "search",
                    vec![
                        arg("query", TypeRef::Primitive(PrimitiveType::String)),
                        arg("limit", TypeRef::Primitive(PrimitiveType::U32)),
                    ],
                    Some(TypeRef::Array {
                        element: Box::new(TypeRef::Named("Message".to_string())),
                        length: None,
                        max: None,
                    }),
                    vec![],
                ),
                function(
                    "history",
                    vec![arg("limit", TypeRef::Primitive(PrimitiveType::U32))],
                    Some(TypeRef::Array {
                        element: Box::new(TypeRef::Named("Message".to_string())),
                        length: None,
                        max: None,
                    }),
                    vec![],
                ),
                function("wipe", vec![], Some(TypeRef::Unit), vec![]),
                function("poke", vec![], None, vec![]),
                // @timeout_ms = 3000 → the client emits `call_with_timeout`
                FrozenUnit::Function(unit_items::Function {
                    docstring: String::new(),
                    parameters: vec![FrozenUnit::Property {
                        name: "timeout_ms".into(),
                        value: ConfigValue::Integer(3000),
                    }],
                    name: "await_ack".into(),
                    arguments: vec![arg("token", TypeRef::Primitive(PrimitiveType::String))],
                    _return: Some(TypeRef::Unit),
                    throws: vec![],
                    span: (0, 0),
                }),
            ],
            span: (0, 0),
        }),
    ]
}

/// A protocol annotated `@envelope = "jsonrpc"` — its generated `connect` /
/// `serve` helpers must compile against `comline_runtime::envelope::JsonRpcEnvelope`
/// and the `Client<T, W, JsonRpcEnvelope>` alias.
fn rpc_schema() -> Vec<FrozenUnit> {
    vec![FrozenUnit::Protocol(unit_items::Protocol {
        docstring: "Rpc".into(),
        parameters: vec![FrozenUnit::Property {
            name: "envelope".into(),
            value: ConfigValue::Str("jsonrpc".into()),
        }],
        name: "Rpc".into(),
        functions: vec![
            function(
                "echo",
                vec![arg("line", TypeRef::Primitive(PrimitiveType::String))],
                Some(TypeRef::Primitive(PrimitiveType::String)),
                vec![],
            ),
            function(
                "tick",
                vec![],
                Some(TypeRef::Primitive(PrimitiveType::U32)),
                vec![],
            ),
        ],
        span: (0, 0),
    })]
}

/// A plain protocol with no `@envelope` — it rides the `jsonrpc` package default
/// the test sets, so the default-driven JSON-RPC output also gets compiled.
fn rpc_default_schema() -> Vec<FrozenUnit> {
    vec![FrozenUnit::Protocol(unit_items::Protocol {
        docstring: "Clock".into(),
        parameters: vec![],
        name: "Clock".into(),
        functions: vec![function(
            "now",
            vec![arg("tz", TypeRef::Primitive(PrimitiveType::String))],
            Some(TypeRef::Primitive(PrimitiveType::U64)),
            vec![],
        )],
        span: (0, 0),
    })]
}

/// `@handshake = "none"`, marked `@waives` with the set core freezes,
/// over `envelope` (or the package default when `None`): the helpers must
/// compile against the runtime's `NoHandshake` and `connect_with`.
fn legacy_schema(name: &str, envelope: Option<&str>) -> Vec<FrozenUnit> {
    let mut parameters = vec![
        FrozenUnit::Property {
            name: "handshake".into(),
            value: ConfigValue::Str("none".into()),
        },
        FrozenUnit::Property {
            name: "waives".into(),
            value: ConfigValue::Str("the gateway predates Comline".into()),
        },
        FrozenUnit::GivenUp(vec![
            Guarantee::SchemaAgreement,
            Guarantee::WireAgreement,
        ]),
    ];
    if let Some(envelope) = envelope {
        parameters.push(FrozenUnit::Property {
            name: "envelope".into(),
            value: ConfigValue::Str(envelope.into()),
        });
    }
    vec![FrozenUnit::Protocol(unit_items::Protocol {
        docstring: name.into(),
        parameters,
        name: name.into(),
        functions: vec![function(
            "charge",
            vec![arg("cents", TypeRef::Primitive(PrimitiveType::U64))],
            Some(TypeRef::Primitive(PrimitiveType::Bool)),
            vec![],
        )],
        span: (0, 0),
    })]
}

#[test]
fn a_generated_protocol_crate_builds() {
    let schemas = vec![
        ("chat".to_string(), chat_schema()),
        ("rpc".to_string(), rpc_schema()),
        ("clock".to_string(), rpc_default_schema()),
        (
            "legacy".to_string(),
            legacy_schema("Legacy", Some("comline.call@1")),
        ),
        ("legacy_rpc".to_string(), legacy_schema("LegacyRpc", None)),
    ];
    // `chat` opts back to `comline.call@1` with `@envelope = "comline.call@1"`; `clock`
    // (unannotated) is on a connection, `comline.call@2` being the default; `rpc`
    // names `jsonrpc` itself.
    build_generated_crate("protocol", &schemas, false);
}

/// `lib` mode links `comline_std` rather than inlining std, which only
/// works if the crate it emits actually resolves against the real pinned
/// `comline_std` - the import rewriting, the dependency line, and the
/// absence of std's own files all have to agree. Emitting the right text is
/// not the same claim as building, so this builds it.
#[test]
fn a_generated_crate_linking_comline_std_builds() {
    let schemas = vec![
        ("chat".to_string(), uses_std_http()),
        // Std's own schema, present the way a real package sees it. With
        // `external_std` on it is filtered out of the output and turned
        // into the dependency instead.
        ("std/http".to_string(), vec![]),
    ];
    build_generated_crate("externalstd", &schemas, true);
}

/// An aliased cross-schema import has to resolve to the name the *other*
/// schema exports, not to this schema's name for it: `use shared::Shared as
/// Aliased` binds `Aliased` here while `shared` still exports only `Shared`.
/// Emitting `crate::shared::Aliased` is well-formed Rust naming nothing, so
/// only a build catches it - and that is how it survived: the unit test
/// asserted the path *prefix*, which was right, while the path it produced
/// was wrong.
///
/// Found by the multi-schema conformance corpus, which until then could not
/// express a reference that crosses schemas at all.
#[test]
fn a_generated_crate_with_an_aliased_import_builds() {
    let schemas = vec![
        (
            "shared".to_string(),
            vec![FrozenUnit::Struct(unit_items::Struct {
                docstring: None,
                parameters: vec![],
                name: "Shared".to_string(),
                fields: vec![field("value", "s32")],
                span: (0, 0),
            })],
        ),
        (
            "consumer".to_string(),
            vec![
                FrozenUnit::Import(unit_items::Import { path: "shared::Shared".to_string(), alias: Some("Aliased".to_string()), span: (0, 0) }),
                FrozenUnit::Struct(unit_items::Struct {
                    docstring: None,
                    parameters: vec![],
                    name: "Holder".to_string(),
                    fields: vec![field("one", "Aliased")],
                    span: (0, 0),
                }),
            ],
        ),
    ];
    build_generated_crate("aliasimport", &schemas, false);
}

/// A struct whose field is typed by `std`'s `Request`, with the leaf import
/// core expands `use std::http::Request;` into before the generator sees it.
fn uses_std_http() -> Vec<FrozenUnit> {
    vec![
        FrozenUnit::Import(unit_items::Import { path: "std::http::Request".to_string(), alias: None, span: (0, 0) }),
        FrozenUnit::Struct(unit_items::Struct {
            docstring: None,
            parameters: vec![],
            name: "Call".to_string(),
            fields: vec![field("request", "Request")],
            span: (0, 0),
        }),
    ]
}

/// Generate into a temp dir and `cargo build` it. Left in place on failure,
/// so the generated source can be read rather than guessed at.
fn build_generated_crate(label: &str, schemas: &[(String, Vec<FrozenUnit>)], external_std: bool) {
    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: schemas.to_vec(),
        package: PackageMeta {
            name: "comline-codegen-rust-compiletest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std,
        validate_on_decode: Default::default(),
        async_api: false,
        wire: comline_codegen::wire::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    check_generated_crate(label, &req, None);
}

/// Generate `req` into a temp dir and `cargo build` it - or, given a test
/// file, add it as `tests/behaviour.rs` (with `serde_json` to decode with)
/// and `cargo test` it, so what the generated code *does* is checked too.
fn check_generated_crate(label: &str, req: &GenerateRequest, behaviour: Option<&str>) {
    let files = generate_rust(req).expect("generation");

    let dir = std::env::temp_dir().join(format!(
        "comline-rust-compiletest-{label}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    for f in &files {
        let path = dir.join(&f.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &f.contents).unwrap();
    }

    let patch = common::runtime_patch();
    if !patch.is_empty() {
        let manifest = dir.join("Cargo.toml");
        let mut contents = fs::read_to_string(&manifest).unwrap();
        contents.push_str(&patch);
        fs::write(&manifest, contents).unwrap();
    }

    if let Some(test) = behaviour {
        fs::create_dir_all(dir.join("tests")).unwrap();
        fs::write(dir.join("tests/behaviour.rs"), test).unwrap();
        let manifest = dir.join("Cargo.toml");
        let mut contents = fs::read_to_string(&manifest).unwrap();
        contents.push_str("\n[dev-dependencies]\nserde_json = \"1\"\n");
        // An async behaviour needs an executor to run the connections on.
        if req.async_api {
            contents.push_str(
                "tokio = { version = \"1\", features = [\"rt-multi-thread\", \"macros\"] }\n",
            );
        }
        fs::write(&manifest, contents).unwrap();
    }

    // Isolated target dir so it doesn't fight this crate's build lock.
    let mut cargo = cargo_command();
    let status = cargo
        .args([
            if behaviour.is_some() { "test" } else { "build" },
            "--quiet",
        ])
        .current_dir(&dir)
        .env("CARGO_TARGET_DIR", dir.join("target"))
        .status()
        .expect("run cargo build");

    let ok = status.success();
    if ok {
        let _ = fs::remove_dir_all(&dir);
    }
    assert!(
        ok,
        "generated crate failed to compile; left at {} for inspection",
        dir.display()
    );
}

/// A dependency's protocol is generated as a type, and not put on the package
/// connection (generation#143): the crate builds with it beside a protocol of
/// the package's own, whose `Services` and Hello then carry that one alone, and
/// without one.
#[test]
fn a_generated_crate_using_a_dependencys_protocol_builds() {
    use comline_conformance::{dependency_and_own_protocols, dependency_protocol};
    for fx in [dependency_protocol(), dependency_and_own_protocols()] {
        let dependencies: Vec<String> = fx.dependencies.iter().map(|d| d.to_string()).collect();
        let own: Vec<_> = fx
            .schemas
            .iter()
            .filter(|(namespace, _)| !comline_codegen::connections::is_dependency(comline_codegen::protocol::Packages::named(&dependencies), namespace))
            .cloned()
            .collect();
        let mut req = GenerateRequest {
            mode: Mode::Lib,
            schemas: fx.schemas.clone(),
            package: PackageMeta {
                name: "comline-codegen-rust-compiletest".into(),
                version: "0.0.0".into(),
            },
            target: TargetLanguage {
                language: "rust".into(),
                version: comline_codegen_rust::LANG_VERSION.into(),
            },
            wire_format: "comline.packed@1".into(),
            external_std: false,
            validate_on_decode: Default::default(),
            async_api: false,
            wire: comline_codegen::wire::official_for("rust"),
            facts: None,
            dependencies,
            provenance: Default::default(),
            linked: Default::default(),
            connection_sets: vec![],
        };
        if comline_codegen::facts::needed_in(&req) {
            req.facts = Some(comline_conformance::facts_for(&own, "comline.packed@1"));
        }
        check_generated_crate(fx.name, &req, None);
    }
}

/// A package linking its dependency (`dependencies = "link"`) builds against
/// that dependency's own generated crate, at `deps/<name>` as `comline
/// generation` puts it: the paths into it, the manifest entry and the
/// `IR_HASH` checks all have to agree with what the dependency's crate
/// really is. And a dependency crate generated from another version of its
/// schemas fails the consumer's build on that check, naming the schema.
#[test]
fn a_generated_crate_linking_its_dependencys_crate_builds() {
    let fx = comline_conformance::linked_dependency();
    let request = |name: &str, schemas: Vec<(String, Vec<FrozenUnit>)>| GenerateRequest {
        mode: Mode::Lib,
        schemas,
        package: PackageMeta { name: name.into(), version: "0.0.0".into() },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: false,
        wire: comline_codegen::wire::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };

    // The dependency as its own package generates it: its schemas at its
    // root, as its own compile names them.
    let own: Vec<(String, Vec<FrozenUnit>)> = fx
        .schemas
        .iter()
        .filter_map(|(namespace, units)| {
            namespace.strip_prefix("localdeps/").map(|own| (own.to_string(), units.clone()))
        })
        .collect();
    let consumer = GenerateRequest {
        dependencies: vec!["localdeps".into()],
        linked: [(
            "localdeps".to_string(),
            comline_codegen::LinkedPackage {
                package: "localdeps".into(),
                source: comline_codegen::PackageSource::Path("deps/localdeps".into()),
                alias: None,
                ir_hashes: Default::default(),
            },
        )]
        .into(),
        ..request("comline-codegen-rust-compiletest", fx.schemas.clone())
    };

    let dir = std::env::temp_dir().join(format!("comline-rust-compiletest-linked-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let write = |root: &Path, req: &GenerateRequest| {
        for f in generate_rust(req).expect("generation") {
            let path = root.join(&f.path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, &f.contents).unwrap();
        }
    };
    let build = || {
        cargo_command()
            .args(["build", "--quiet"])
            .current_dir(&dir)
            .env("CARGO_TARGET_DIR", dir.join("target"))
            .output()
            .expect("run cargo build")
    };

    write(&dir, &consumer);
    write(&dir.join("deps/localdeps"), &request("localdeps", own.clone()));
    let built = build();
    assert!(
        built.status.success(),
        "a crate linking its dependency's failed to compile; left at {}:\n{}",
        dir.display(),
        String::from_utf8_lossy(&built.stderr)
    );

    // `geo`'s `Point` grew a field since the consumer was generated.
    let mut newer = own;
    let (_, geo) = newer.iter_mut().find(|(namespace, _)| namespace == "geo").unwrap();
    let FrozenUnit::Struct(point) = &mut geo[0] else { panic!("`geo` starts with `Point`") };
    point.fields.push(field("z", "s32"));
    write(&dir.join("deps/localdeps"), &request("localdeps", newer));
    let built = build();
    let stderr = String::from_utf8_lossy(&built.stderr);
    assert!(
        !built.status.success() && stderr.contains("`localdeps` was generated from another version of its schema `geo`"),
        "a dependency crate of another version should fail the build on its check; left at {}:\n{stderr}",
        dir.display()
    );

    let _ = fs::remove_dir_all(&dir);
}

/// Constants of every shape the IDL allows, actually compiled. String
/// assertions cannot catch `&'static str` tripping clippy, a `u8` holding a
/// value only a `u64` could, or a signed constant keeping the IDL's `s`
/// spelling instead of Rust's `i`.
#[test]
fn a_generated_crate_with_constants_builds() {
    let constant = |name: &str, ty: PrimitiveType, value: Literal| FrozenUnit::Constant(unit_items::Constant {
        docstring: None,
        name: name.to_string(),
        ty: TypeRef::Primitive(ty),
        value: Some(value),
        span: (0, 0),
    });
    use Literal::{Bool, Integer};
    use PrimitiveType as P;
    let schemas = vec![(
        "limits".to_string(),
        vec![
            constant("MAX_RETRIES", P::U8, Integer(5)),
            constant("WINDOW", P::U16, Integer(1024)),
            constant("CAPACITY", P::U32, Integer(70000)),
            constant("TOTAL", P::U64, Integer(5_000_000_000)),
            constant("HUGE", P::U128, Integer(1)),
            constant("OFFSET", P::S8, Integer(-3)),
            constant("DELTA", P::S16, Integer(-300)),
            constant("DRIFT", P::S32, Integer(-70000)),
            constant("SKEW", P::S64, Integer(-5_000_000_000)),
            constant("DEEP", P::S128, Integer(-1)),
            constant("DEBUG", P::Bool, Bool(true)),
            constant("QUIET", P::Bool, Bool(false)),
            constant(
                "SERVICE_NAME",
                P::String,
                Literal::String("store".to_string()),
            ),
        ],
    )];
    build_generated_crate("constants", &schemas, false);
}

/// Exact float widths and fixed arrays, compiled: `[u8; 4]` through serde's
/// own derive, `[u8; 64]` through `serde_big_array` (whose dependency the
/// generated `Cargo.toml` has to declare), and an integer-written float
/// constant that needs its decimal point.
#[test]
fn a_generated_crate_with_floats_and_fixed_arrays_builds() {
    let schemas = vec![(
        "shapes".to_string(),
        vec![
            FrozenUnit::Struct(unit_items::Struct {
                docstring: None,
                parameters: vec![],
                name: "Sample".to_string(),
                fields: vec![
                    field("ratio", "f32"),
                    field("precise", "f64"),
                    field("rgba", "u8[4]"),
                    field("digest", "u8[64]"),
                    field("rows", "u16[3][]"),
                ],
                span: (0, 0),
            }),
            FrozenUnit::Constant(unit_items::Constant {
                docstring: None,
                name: "SCALE".to_string(),
                ty: TypeRef::Primitive(PrimitiveType::F32),
                value: Some(Literal::Integer(2)),
                span: (0, 0),
            }),
        ],
    )];
    build_generated_crate("fixed_arrays", &schemas, false);
}

/// The IDL the validation tests generate from: std's `StringBounds` (bound
/// through a constant), a local validator over a number, an alias carrying
/// checks, an optional field and an array of the alias, a struct nested in
/// another, and function arguments checked through the alias: of a call with a
/// reply and a one-way one, on the connection and lockstep.
const VALIDATED: &str = r#"
use std::validators::StringBounds

const MIN_HANDLE: u32 = 2

validator Range for u32 {
    min: u32 = 0
    max: u32 = 100

    validate {
        assert(value >= params.min and value <= params.max,
               f"{value.name} must be between {params.min} and {params.max}, got {value}")
    }
}

@validators = [StringBounds(min_chars = MIN_HANDLE, max_chars = 8)]
type Handle = string

struct Profile {
    handle: Handle
    @validators = [Range(max = 120)]
    age: u32
    optional nickname: Handle
    friends: Handle[]
}

struct Post {
    author: Profile
    @validators = [StringBounds(min_chars = 1)]
    body: string
}

protocol Social {
    function rename(to: Handle) -> Handle;
    function poke(who: Handle);
}

@envelope = "comline.call@1"
protocol Desk {
    function rename(to: Handle) -> Handle;
    function poke(who: Handle);
}
"#;

fn validated_schemas() -> Vec<(String, Vec<FrozenUnit>)> {
    use comline_core::package::embedded::STD;
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;
    // std's own `validators.ids`, as every build gets it.
    let (_, std_validators) = STD
        .schemas()
        .find(|(namespace, _)| namespace.join("/") == "std/validators")
        .expect("std ships validators");
    vec![
        (
            "std/validators".to_string(),
            IncrementalInterpreter::from_source(std_validators),
        ),
        (
            "app".to_string(),
            IncrementalInterpreter::from_source(VALIDATED),
        ),
    ]
}

/// The generated `validate()` / `validate_first()`, run: every failure
/// collected with its path and message, nested values and array elements
/// included, an absent optional skipped - and decoding, with
/// `validate_on_decode = "collect"`, refusing a value that fails. A call whose
/// params are refused, undecoded or by their checks, says why to the
/// provider's observer.
#[test]
fn generated_validators_run() {
    let schemas = validated_schemas();
    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: schemas.to_vec(),
        package: PackageMeta {
            name: "comline-codegen-rust-compiletest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: ValidateOnDecode::Collect,
        async_api: false,
        wire: comline_codegen::wire::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    check_generated_crate("validators", &req, Some(VALIDATED_BEHAVIOUR));
}

const VALIDATED_BEHAVIOUR: &str = r##"
use std::thread;

use comline_codegen_rust_compiletest::app::{Desk, DeskClient, DeskDispatcher, DeskRenameError, IR_HASH};
use comline_codegen_rust_compiletest::app::{Post, Profile, Social, SocialRenameError, SocialRenameParams, SocialSender};
use comline_codegen_rust_compiletest::{builder, connect, serve_on, Connection, Format, Services};
use comline_runtime::client::Client;
use comline_runtime::contract::{Call, Call1Envelope, CallError, ConnectionId, Fault, Outcome, OutcomeKind, Peer, RuntimeError, SerializationCause};
use comline_runtime::handshake::Handshake1;
use comline_runtime::observe::{Counter, Direction, Observation, Observer, Recovery};
use comline_runtime::serve::Server;
use comline_runtime::transport::{duplex, InMemory};
use comline_runtime::validation::{Validate, ValidationErrors};

fn profile() -> Profile {
    Profile { handle: "ada".into(), age: 30, nickname: None, friends: vec!["bob".into()] }
}

fn failures(errors: ValidationErrors) -> Vec<(String, String)> {
    errors.0.into_iter().map(|e| (e.field, e.message)).collect()
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected.iter().map(|(f, m)| (f.to_string(), m.to_string())).collect()
}

#[test]
fn a_valid_value_passes() {
    assert!(profile().validate().is_ok());
    assert!(profile().validate_first().is_ok());
}

#[test]
fn every_failure_is_collected_with_its_path() {
    let bad = Profile {
        handle: "a".into(),
        age: 200,
        nickname: Some("far_too_long".into()),
        friends: vec!["ok".into(), "x".into()],
    };
    assert_eq!(
        failures(bad.validate().unwrap_err()),
        pairs(&[
            ("handle", "handle must be at least 2 characters"),
            ("age", "age must be between 0 and 120, got 200"),
            ("nickname", "nickname must be at most 8 characters"),
            ("friends[1]", "friends[1] must be at least 2 characters"),
        ])
    );
    assert_eq!(bad.validate_first().unwrap_err().field, "handle");
}

#[test]
fn length_counts_characters_not_bytes() {
    // Eight characters, sixteen bytes.
    let p = Profile { handle: "éééééééé".into(), ..profile() };
    assert!(p.validate().is_ok());
}

#[test]
fn a_nested_value_is_validated_under_its_path() {
    let post = Post { author: Profile { handle: "a".into(), ..profile() }, body: String::new() };
    let fields: Vec<String> = post.validate().unwrap_err().0.into_iter().map(|e| e.field).collect();
    assert_eq!(fields, ["author.handle", "body"]);
}

#[test]
fn an_argument_is_validated_through_its_alias() {
    let params = SocialRenameParams { to: "x".into() };
    assert_eq!(params.validate_first().unwrap_err().field, "to");
}

#[test]
fn decoding_runs_the_checks() {
    let ok: Result<Profile, _> =
        serde_json::from_str(r#"{"handle":"ada","age":3,"nickname":null,"friends":[]}"#);
    assert!(ok.is_ok());
    let bad = serde_json::from_str::<Profile>(
        r#"{"handle":"a","age":3,"nickname":null,"friends":[]}"#,
    )
    .unwrap_err();
    assert!(bad.to_string().contains("handle must be at least 2 characters"), "{bad}");
}

/// What a provider's observer is told of the requests it serves.
#[derive(Debug, Clone, PartialEq)]
enum Seen {
    Refused(RuntimeError),
    Handled(OutcomeKind),
    Sent(Vec<u8>),
}

#[derive(Default)]
struct Log(Vec<Seen>);

impl Observer for Log {
    const PAYLOAD: bool = true;

    fn observe(&mut self, _: ConnectionId, observation: &Observation<'_>) {
        self.0.push(match *observation {
            // The handshake's own frames aren't the calls'.
            Observation::HandshakeDone { .. } => return self.0.clear(),
            Observation::Recovered { recovery: Recovery::ParamsRefused(error), .. } => Seen::Refused(error),
            Observation::Handled { outcome, .. } => Seen::Handled(outcome),
            Observation::Frame { direction: Direction::Sent, bytes: Some(bytes), .. } => Seen::Sent(bytes.to_vec()),
            _ => return,
        });
    }
}

struct Impl;

impl Desk for Impl {
    fn rename(&self, to: String) -> Result<String, Fault<DeskRenameError>> {
        renamed(to)
    }
    fn poke(&self, _who: String) {}
}

impl Social for Impl {
    fn rename(&self, _peer: &mut impl Peer, to: String) -> Result<String, Fault<SocialRenameError>> {
        renamed(to)
    }
    fn poke(&self, _peer: &mut impl Peer, _who: String) {}
}

fn renamed<E>(to: String) -> Result<String, Fault<E>> {
    if to == "internal" { Err(Fault::Internal) } else { Ok(to) }
}

/// `rename` and the one-way `poke`, however they're reached. `None` sends no
/// params at all, which don't decode.
trait Calls {
    fn rename(&mut self, to: Option<&str>) -> Result<String, RuntimeError>;
    fn poke(&mut self, who: Option<&str>) -> Result<(), RuntimeError>;
}

impl Calls for DeskClient<InMemory, Format> {
    fn rename(&mut self, to: Option<&str>) -> Result<String, RuntimeError> {
        match to {
            Some(to) => self.rename(to.into()).map_err(runtime),
            None => no_params(self.0.call(Call::new(0, "rename"), &())?.0),
        }
    }
    fn poke(&mut self, who: Option<&str>) -> Result<(), RuntimeError> {
        match who {
            Some(who) => self.poke(who.into()),
            None => self.0.notify(Call::new(1, "poke"), &()),
        }
    }
}

impl Calls for Connection<InMemory> {
    fn rename(&mut self, to: Option<&str>) -> Result<String, RuntimeError> {
        match to {
            Some(to) => SocialSender::new(self).rename(to.into()).map_err(runtime),
            None => no_params(self.call(0, Call::new(0, "rename"), &())?.0),
        }
    }
    fn poke(&mut self, who: Option<&str>) -> Result<(), RuntimeError> {
        match who {
            Some(who) => SocialSender::new(self).poke(who.into()),
            None => self.notify(0, Call::new(1, "poke"), &()),
        }
    }
}

fn runtime<E: std::fmt::Debug>(error: CallError<E>) -> RuntimeError {
    match error {
        CallError::Runtime(error) => error,
        CallError::App(error) => panic!("{error:?}"),
    }
}

/// What the generated stub makes of a fault, the only answer to no params.
fn no_params(outcome: Outcome<'_>) -> Result<String, RuntimeError> {
    assert!(matches!(outcome, Outcome::Fault), "{outcome:?}");
    Err(RuntimeError::Provider)
}

/// What an observed lockstep server saw of the `calls` a client made.
fn desk_saw(calls: &dyn Fn(&mut dyn Calls)) -> Vec<Seen> {
    let (dialler, mut acceptor) = duplex();
    let server = thread::spawn(move || {
        let mut log = Log::default();
        let _ = Server::new(DeskDispatcher(Impl), Format::default()).observed(&mut log).serve(&mut acceptor, IR_HASH);
        log.0
    });
    let mut desk = DeskClient::connect(dialler).unwrap();
    calls(&mut desk);
    drop(desk);
    server.join().unwrap()
}

/// [`desk_saw`], of the package's connection.
fn social_saw(calls: &dyn Fn(&mut dyn Calls)) -> Vec<Seen> {
    let (dialler, acceptor) = duplex();
    let server = thread::spawn(move || {
        let mut log = Log::default();
        let _ = serve_on(builder(acceptor).observer(&mut log), Services { social: Impl });
        log.0
    });
    let mut conn = connect(dialler).unwrap();
    calls(&mut conn);
    drop(conn);
    server.join().unwrap()
}

/// Why params were refused stays with the provider, for its observer. The
/// caller hears what it hears of a handler that failed, byte for byte, and of
/// a one-way call nothing (comline-rust#196).
fn told_why_params_were_refused(saw: fn(&dyn Fn(&mut dyn Calls)) -> Vec<Seen>) {
    let failed = saw(&|peer| assert_eq!(peer.rename(Some("internal")), Err(RuntimeError::Provider)));
    let [Seen::Handled(OutcomeKind::Fault), fault @ Seen::Sent(_)] = &failed[..] else { panic!("{failed:?}") };

    // Params that end too early, and ones that decode but fail their checks.
    for (params, cause) in [(None, SerializationCause::Truncated), (Some("x"), SerializationCause::Other)] {
        let why = Seen::Refused(RuntimeError::Decode { cause });

        let refused = saw(&|peer| assert_eq!(peer.rename(params), Err(RuntimeError::Provider)));
        assert_eq!(refused, [why.clone(), Seen::Handled(OutcomeKind::Fault), fault.clone()]);

        let dropped = saw(&|peer| {
            peer.poke(params).unwrap();
            // Heard its own reply, not one to `poke`.
            assert_eq!(peer.rename(Some("ana")).as_deref(), Ok("ana"));
        });
        assert_eq!(dropped[..2], [why, Seen::Handled(OutcomeKind::None)]);
        assert!(matches!(dropped[2..], [Seen::Handled(OutcomeKind::Ok), Seen::Sent(_)]), "{dropped:?}");
    }
}

#[test]
fn a_lockstep_provider_is_told_why_params_were_refused() {
    told_why_params_were_refused(desk_saw);
}

#[test]
fn a_provider_on_a_connection_is_told_why_params_were_refused() {
    told_why_params_were_refused(social_saw);
}

/// A lockstep client over a runtime one with an observer.
#[test]
fn a_lockstep_client_is_observed() {
    let (dialler, mut acceptor) = duplex();
    let server = thread::spawn(move || DeskDispatcher(Impl).serve(&mut acceptor));
    let client = Client::builder(dialler, Format::default(), Call1Envelope)
        .observer(Counter::default())
        .connect(&mut Handshake1, IR_HASH)
        .unwrap();
    let mut desk = DeskClient::new(client);
    desk.poke("ana".into()).unwrap();
    assert_eq!(desk.rename("ana".into()).unwrap(), "ana");
    let seen = *desk.0.observer();
    assert_eq!((seen.calls, seen.replies, seen.calls_failed), (2, 1, 0));
    drop(desk);
    server.join().unwrap().unwrap();
}
"##;

/// Two protocols on one connection: `Chat`, which the accepting side
/// provides, and `Events`, which the dialling side does.
const CONNECTED: &str = r#"
@envelope = "comline.call@2"
protocol Chat {
    function send(text: string) -> u64;
    function count() -> u64;
}

@provider = Client
@envelope = "comline.call@2"
protocol Events {
    function message(text: string) -> bool;
    function ping();
}
"#;

/// The generated connection API, run: a handler calls back the peer that
/// called it through the generated sender, the accepting side calls the
/// dialling side on its own, and per-connection data is kept between calls.
#[test]
fn generated_connection_protocols_call_both_ways() {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;

    let schemas = vec![(
        "link".to_string(),
        IncrementalInterpreter::from_source(CONNECTED),
    )];
    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: schemas.to_vec(),
        package: PackageMeta {
            name: "comline-codegen-rust-compiletest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: false,
        wire: comline_codegen::wire::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    let files = generate_rust(&req).unwrap();
    let link = &files
        .iter()
        .find(|f| f.path.ends_with("link.rs"))
        .unwrap()
        .contents;
    assert!(
        link.contains("pub const PROTOCOL: ProtocolNumber = 1;"),
        "Events is the second protocol"
    );
    assert!(
        !link.contains("ChatClient"),
        "a connection protocol gets a sender, not a client"
    );
    check_generated_crate("connections", &req, Some(CONNECTED_BEHAVIOUR));
}

const CONNECTED_BEHAVIOUR: &str = r##"
use std::cell::RefCell;
use std::rc::Rc;

use comline_codegen_rust_compiletest::link::*;
use comline_runtime::connection::Connection;
use comline_runtime::contract::{Fault, Peer};
use comline_runtime::format::Json;
use comline_runtime::transport::duplex;

struct Sent(u64);

struct ChatImpl;

impl Chat for ChatImpl {
    fn send(&self, peer: &mut impl Peer, text: &str) -> Result<u64, Fault<ChatSendError>> {
        let shown = EventsSender::new(peer).message(text).map_err(|_| Fault::Internal)?;
        assert!(shown);
        let sent = match peer.extensions().get_mut::<Sent>() {
            Some(sent) => {
                sent.0 += 1;
                sent.0
            }
            None => {
                peer.extensions().insert(Sent(1));
                1
            }
        };
        Ok(sent)
    }

    fn count(&self, peer: &mut impl Peer) -> Result<u64, Fault<ChatCountError>> {
        Ok(peer.extensions().get::<Sent>().map_or(0, |s| s.0))
    }
}

struct EventsImpl(Rc<RefCell<Vec<String>>>);

impl Events for EventsImpl {
    fn message(&self, _peer: &mut impl Peer, text: &str) -> Result<bool, Fault<EventsMessageError>> {
        self.0.borrow_mut().push(text.to_string());
        Ok(true)
    }

    fn ping(&self, _peer: &mut impl Peer) {
        self.0.borrow_mut().push("ping".to_string());
    }
}

#[test]
fn a_handler_calls_back_and_the_server_calls_on_its_own() {
    let (dialler, acceptor) = duplex();
    let server = std::thread::spawn(move || {
        let mut conn = Connection::accept(acceptor, Json, CONNECTION_IR_HASH).unwrap();
        ChatDispatcher(ChatImpl).provide_on(&mut conn);
        // Serve two calls, then call the client unprompted.
        assert!(conn.serve_one().unwrap());
        assert!(conn.serve_one().unwrap());
        assert!(conn.serve_one().unwrap());
        assert!(EventsSender::new(&mut conn).message("pushed").unwrap());
        EventsSender::new(&mut conn).ping().unwrap();
    });

    let mut conn = Connection::connect(dialler, Json, CONNECTION_IR_HASH).unwrap();
    let seen = Rc::new(RefCell::new(Vec::new()));
    EventsDispatcher(EventsImpl(seen.clone())).provide_on(&mut conn);

    let mut chat = ChatSender::new(&mut conn);
    assert_eq!(chat.send("hi").unwrap(), 1);
    assert_eq!(chat.send("again").unwrap(), 2);
    assert_eq!(chat.count().unwrap(), 2);
    conn.serve().unwrap();
    server.join().unwrap();
    assert_eq!(*seen.borrow(), ["hi", "again", "pushed", "ping"]);
}
"##;

/// The same two protocols over JSON-RPC: `Chat` names only its envelope, and
/// joins the connection because `Events`, which the client provides, is on
/// one; `Events` qualifies its method names.
const CONNECTED_JSONRPC: &str = r#"
@envelope = "jsonrpc"
protocol Chat {
    function send(text: string) -> u64;
    function count() -> u64;
}

@provider = Client
@envelope = { name = "jsonrpc", method_names = qualified }
protocol Events {
    function message(text: string) -> bool;
    function ping();
}
"#;

/// [`CONNECTED_BEHAVIOUR`], over JSON-RPC.
#[test]
fn generated_jsonrpc_connection_protocols_call_both_ways() {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;

    let schemas = vec![(
        "link".to_string(),
        IncrementalInterpreter::from_source(CONNECTED_JSONRPC),
    )];
    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: schemas.to_vec(),
        package: PackageMeta {
            name: "comline-codegen-rust-compiletest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: false,
        wire: comline_codegen::wire::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    let files = generate_rust(&req).unwrap();
    let link = &files
        .iter()
        .find(|f| f.path.ends_with("link.rs"))
        .unwrap()
        .contents;
    assert!(
        link.contains(r#"pub const CHAT_CALLS: &[&str] = &["send", "count"];"#),
        "{link}"
    );
    assert!(
        link.contains(
            r#"pub const EVENTS_CALLS: &[&str] = &["link.Events/message", "link.Events/ping"];"#
        ),
        "{link}"
    );
    assert!(
        !link.contains("ChatClient"),
        "Chat is on the connection too"
    );
    let behaviour = CONNECTED_BEHAVIOUR
        .replace(
            "use comline_runtime::format::Json;",
            "use comline_runtime::format::Json;\nuse comline_runtime::envelope::JsonRpcEnvelope;\nuse comline_runtime::handshake::Handshake1;",
        )
        .replace(
            "Connection::accept(acceptor, Json, CONNECTION_IR_HASH)",
            "Connection::accept_with(acceptor, Json, JsonRpcEnvelope, &mut Handshake1, CONNECTION_IR_HASH)",
        )
        .replace(
            "Connection::connect(dialler, Json, CONNECTION_IR_HASH)",
            "Connection::connect_with(dialler, Json, JsonRpcEnvelope, &mut Handshake1, CONNECTION_IR_HASH)",
        );
    assert!(behaviour.contains("JsonRpcEnvelope, &mut Handshake1, CONNECTION_IR_HASH)"));
    check_generated_crate("jsonrpc-connections", &req, Some(&behaviour));
}

/// Two JSON-RPC protocols the server provides on one connection, both with
/// a `send`: bare method names can't tell them apart.
#[test]
fn bare_jsonrpc_names_that_would_clash_on_a_connection_are_refused() {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;

    let source = |admin_envelope: &str| {
        format!(
            "@envelope = \"jsonrpc\"\nprotocol Chat {{\n    function send(text: string) -> u64;\n}}\n\n\
             @envelope = {admin_envelope}\nprotocol Admin {{\n    function send(text: string) -> u64;\n}}\n\n\
             @provider = Client\n@envelope = \"jsonrpc\"\nprotocol Events {{\n    function ping();\n}}\n"
        )
    };
    let generate = |admin_envelope: &str| {
        let schemas = vec![(
            "link".to_string(),
            IncrementalInterpreter::from_source(&source(admin_envelope)),
        )];
        let req = GenerateRequest {
            mode: Mode::Code,
            schemas: schemas.to_vec(),
            package: PackageMeta {
                name: "x".into(),
                version: "0.0.0".into(),
            },
            target: TargetLanguage {
                language: "rust".into(),
                version: comline_codegen_rust::LANG_VERSION.into(),
            },
            wire_format: "comline.packed@1".into(),
            external_std: false,
            validate_on_decode: Default::default(),
            async_api: false,
            wire: comline_codegen::wire::official_for("rust"),
            facts: None,
            dependencies: vec![],
            provenance: Default::default(),
            linked: Default::default(),
            connection_sets: vec![],
        };
        generate_rust(&req).map(|_| ())
    };
    let err = generate("\"jsonrpc\"").unwrap_err().to_string();
    assert!(
        err.contains("`link::Chat` and `link::Admin` both have a function `send`"),
        "{err}"
    );
    generate("{ name = \"jsonrpc\", method_names = qualified }").unwrap();
}

/// The same two protocols with `async`: async handlers on an
/// `AsyncConnection`, a handler awaiting a call back to its peer, and the
/// accepting side calling the dialling side from its own task.
#[test]
fn generated_async_connection_protocols_call_both_ways() {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;

    let schemas = vec![(
        "link".to_string(),
        IncrementalInterpreter::from_source(CONNECTED),
    )];
    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: schemas.to_vec(),
        package: PackageMeta {
            name: "comline-codegen-rust-compiletest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: true,
        wire: comline_codegen::wire::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    let files = generate_rust(&req).unwrap();
    let manifest = &files
        .iter()
        .find(|f| f.path.ends_with("Cargo.toml"))
        .unwrap()
        .contents;
    assert!(manifest.contains("features = [\"async\"]"), "{manifest}");
    check_generated_crate("async-connections", &req, Some(ASYNC_CONNECTED_BEHAVIOUR));
}

const ASYNC_CONNECTED_BEHAVIOUR: &str = r##"
use std::sync::{Arc, Mutex};

use comline_codegen_rust_compiletest::link::*;
use comline_runtime::connection::{Answer, AsyncConnection, AsyncDispatch, AsyncPeer};
use comline_runtime::transport::async_duplex;
use comline_runtime::contract::{Fault, Kind, RuntimeError, SerializationCause};
use comline_runtime::format::Json;

struct Sent(u64);

struct ChatImpl;

impl Chat for ChatImpl {
    async fn send(&self, peer: &impl AsyncPeer, text: &str) -> Result<u64, Fault<ChatSendError>> {
        // A call back to the peer that called, awaited inside the handler.
        let shown = EventsAsyncSender::new(peer).message(text).await.map_err(|_| Fault::Internal)?;
        assert!(shown);
        let mut extensions = peer.extensions();
        let sent = match extensions.get_mut::<Sent>() {
            Some(sent) => {
                sent.0 += 1;
                sent.0
            }
            None => {
                extensions.insert(Sent(1));
                1
            }
        };
        Ok(sent)
    }

    async fn count(&self, peer: &impl AsyncPeer) -> Result<u64, Fault<ChatCountError>> {
        Ok(peer.extensions().get::<Sent>().map_or(0, |s| s.0))
    }
}

struct EventsImpl(Arc<Mutex<Vec<String>>>);

impl Events for EventsImpl {
    async fn message(&self, _peer: &impl AsyncPeer, text: &str) -> Result<bool, Fault<EventsMessageError>> {
        self.0.lock().unwrap().push(text.to_string());
        Ok(true)
    }

    async fn ping(&self, _peer: &impl AsyncPeer) {
        self.0.lock().unwrap().push("ping".to_string());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn async_handlers_call_back_and_the_server_calls_on_its_own() {
    let (dialler, acceptor) = async_duplex();
    let (client, server) = tokio::join!(
        AsyncConnection::connect(dialler, Json, CONNECTION_IR_HASH),
        AsyncConnection::accept(acceptor, Json, CONNECTION_IR_HASH),
    );
    let (mut client, mut server) = (client.unwrap(), server.unwrap());
    ChatAsyncDispatcher(ChatImpl).provide_on(&mut server);
    let seen = Arc::new(Mutex::new(Vec::new()));
    EventsAsyncDispatcher(EventsImpl(seen.clone())).provide_on(&mut client);

    let (to_server, to_client) = (client.handle(), server.handle());
    let client = tokio::spawn(client.run());
    let server = tokio::spawn(server.run());

    let chat = ChatAsyncSender::new(&to_server);
    assert_eq!(chat.send("hi").await.unwrap(), 1);
    assert_eq!(chat.send("again").await.unwrap(), 2);
    assert_eq!(chat.count().await.unwrap(), 2);

    // The accepting side calls the dialling side on its own.
    let events = EventsAsyncSender::new(&to_client);
    assert!(events.message("pushed").await.unwrap());
    events.ping().unwrap();
    // Handled in order: once this is answered, the one-way `ping` was too.
    assert!(events.message("last").await.unwrap());
    assert_eq!(*seen.lock().unwrap(), ["hi", "again", "pushed", "ping", "last"]);

    to_client.close();
    server.await.unwrap().unwrap();
    client.await.unwrap().unwrap();
}

/// Params that don't decode: the answer says why (comline-rust#196). The
/// driver doesn't observe it yet (runtime#158), so the dispatcher is asked.
#[tokio::test]
async fn an_async_dispatcher_answers_why_params_were_refused() {
    let (dialler, _acceptor) = async_duplex();
    let conn = AsyncConnection::new_unverified(dialler, Json);
    let peer = conn.weak_handle();
    let events = EventsAsyncDispatcher(EventsImpl(Default::default()));

    let error = RuntimeError::Decode { cause: SerializationCause::Truncated };
    let message = events.dispatch(Kind::Id(0), b"", &peer).await.unwrap();
    assert_eq!(message, Answer::failed(error));
    let ping = events.dispatch(Kind::Id(1), b"", &peer).await.unwrap();
    assert_eq!(ping, Answer::dropped(error));
}
"##;

/// A package of several protocols across schemas, none naming an envelope:
/// `comline.call@2` by default, so one connection carries them all.
const GAME: &str = r#"
protocol Account {
    function login(name: string) -> u32;
}

protocol Player {
    function level(id: u32) -> u16;
}
"#;

const ITEMS: &str = r#"
protocol Inventory {
    function count(id: u32) -> u8;
}

@provider = Client
protocol Events {
    function changed(count: u8);
}
"#;

fn game_request(schemas: &[(String, Vec<FrozenUnit>)], async_api: bool) -> GenerateRequest {
    GenerateRequest {
        mode: Mode::Lib,
        schemas: schemas.to_vec(),
        package: PackageMeta {
            name: "comline-codegen-rust-compiletest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api,
        wire: comline_codegen::wire::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    }
}

fn game_schemas() -> Vec<(String, Vec<FrozenUnit>)> {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;
    vec![
        (
            "game".to_string(),
            IncrementalInterpreter::from_source(GAME),
        ),
        (
            "items".to_string(),
            IncrementalInterpreter::from_source(ITEMS),
        ),
    ]
}

/// The package's `serve` and `connect`, run: every protocol the server
/// provides on one connection through `Services`, the one the client
/// provides through `ClientServices`, encoded with `comline.packed@1`.
#[test]
fn services_serve_every_protocol_on_one_connection() {
    let schemas = game_schemas();
    let req = game_request(&schemas, false);
    let files = generate_rust(&req).unwrap();
    let lib = &files
        .iter()
        .find(|f| f.path.ends_with("src/lib.rs"))
        .unwrap()
        .contents;
    assert!(
        lib.contains("pub struct Services<Account, Player, Inventory> {"),
        "{lib}"
    );
    assert!(lib.contains("pub struct ClientServices<Events> {"), "{lib}");
    assert!(
        lib.contains("pub type Format = comline_runtime::format::Packed;"),
        "{lib}"
    );
    check_generated_crate("services", &req, Some(SERVICES_BEHAVIOUR));
}

const SERVICES_BEHAVIOUR: &str = r##"
use std::cell::RefCell;
use std::rc::Rc;

use comline_codegen_rust_compiletest::game::*;
use comline_codegen_rust_compiletest::items::*;
use comline_codegen_rust_compiletest::{builder, connect, connect_on, serve, serve_on, ClientServices, Format, Services};
use comline_runtime::contract::{Fault, Peer, WireFormat};
use comline_runtime::observe::Counter;
use comline_runtime::transport::duplex;

struct AccountImpl;
impl Account for AccountImpl {
    fn login(&self, _peer: &mut impl Peer, name: &str) -> Result<u32, Fault<AccountLoginError>> {
        Ok(name.len() as u32)
    }
}

struct PlayerImpl;
impl Player for PlayerImpl {
    fn level(&self, _peer: &mut impl Peer, id: u32) -> Result<u16, Fault<PlayerLevelError>> {
        Ok(id as u16 * 10)
    }
}

/// Tells the client the count changed before answering.
struct InventoryImpl;
impl Inventory for InventoryImpl {
    fn count(&self, peer: &mut impl Peer, id: u32) -> Result<u8, Fault<InventoryCountError>> {
        let count = id as u8 + 1;
        EventsSender::new(peer).changed(count).map_err(|_| Fault::Internal)?;
        Ok(count)
    }
}

struct EventsImpl(Rc<RefCell<Vec<u8>>>);
impl Events for EventsImpl {
    fn changed(&self, _peer: &mut impl Peer, count: u8) {
        self.0.borrow_mut().push(count);
    }
}

#[test]
fn one_connection_carries_every_protocol() {
    assert_eq!(Format::default().name(), "comline.packed@1");
    let (dialler, acceptor) = duplex();
    let server = std::thread::spawn(move || {
        serve(acceptor, Services { account: AccountImpl, player: PlayerImpl, inventory: InventoryImpl }).unwrap();
    });

    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut conn = connect(dialler, ClientServices { events: EventsImpl(seen.clone()) }).unwrap();
    assert_eq!(AccountSender::new(&mut conn).login("ana").unwrap(), 3);
    assert_eq!(PlayerSender::new(&mut conn).level(3).unwrap(), 30);
    assert_eq!(InventorySender::new(&mut conn).count(4).unwrap(), 5);
    assert_eq!(*seen.borrow(), [5]);

    drop(conn);
    server.join().unwrap();
}

/// The same, each end opened from the package's `builder` with an observer
/// (comline-rust#196): it sees the calls both ways, and the handlers' own.
#[test]
fn both_ends_of_a_connection_are_observed() {
    let (dialler, acceptor) = duplex();
    let server = std::thread::spawn(move || {
        let mut seen = Counter::default();
        let services = Services { account: AccountImpl, player: PlayerImpl, inventory: InventoryImpl };
        serve_on(builder(acceptor).observer(&mut seen), services).unwrap();
        seen
    });

    let events = Rc::new(RefCell::new(Vec::new()));
    let services = ClientServices { events: EventsImpl(events.clone()) };
    let mut conn = connect_on(builder(dialler).observer(Counter::default()), services).unwrap();
    assert_eq!(AccountSender::new(&mut conn).login("ana").unwrap(), 3);
    assert_eq!(InventorySender::new(&mut conn).count(4).unwrap(), 5);
    assert_eq!(*events.borrow(), [5]);
    let client = *conn.observer();
    drop(conn);
    let server = server.join().unwrap();

    // The client's two calls, and the one-way one `count` makes back.
    assert_eq!((client.calls, client.replies, client.requests), (2, 2, 1));
    assert_eq!((server.requests, server.calls, server.replies), (2, 1, 0));
    // What one end sent, the other received.
    assert_eq!((client.frames_sent, client.bytes_sent), (server.frames_received, server.bytes_received));
    assert_eq!((server.frames_sent, server.bytes_sent), (client.frames_received, client.bytes_received));
}
"##;

/// [`SERVICES_BEHAVIOUR`], async.
#[test]
fn async_services_serve_every_protocol_on_one_connection() {
    let schemas = game_schemas();
    let req = game_request(&schemas, true);
    let files = generate_rust(&req).unwrap();
    let lib = &files
        .iter()
        .find(|f| f.path.ends_with("src/lib.rs"))
        .unwrap()
        .contents;
    assert!(lib.contains("pub async fn serve<"), "{lib}");
    check_generated_crate("async-services", &req, Some(ASYNC_SERVICES_BEHAVIOUR));
}

const ASYNC_SERVICES_BEHAVIOUR: &str = r##"
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use comline_codegen_rust_compiletest::game::*;
use comline_codegen_rust_compiletest::items::*;
use comline_codegen_rust_compiletest::{builder, connect, connect_on, serve, serve_on, ClientServices, Services};
use comline_runtime::connection::AsyncPeer;
use comline_runtime::observe::Counter;
use comline_runtime::transport::async_duplex;
use comline_runtime::contract::Fault;

struct AccountImpl;
impl Account for AccountImpl {
    async fn login(&self, _peer: &impl AsyncPeer, name: &str) -> Result<u32, Fault<AccountLoginError>> {
        Ok(name.len() as u32)
    }
}

struct PlayerImpl;
impl Player for PlayerImpl {
    async fn level(&self, _peer: &impl AsyncPeer, id: u32) -> Result<u16, Fault<PlayerLevelError>> {
        Ok(id as u16 * 10)
    }
}

struct InventoryImpl;
impl Inventory for InventoryImpl {
    async fn count(&self, peer: &impl AsyncPeer, id: u32) -> Result<u8, Fault<InventoryCountError>> {
        let count = id as u8 + 1;
        EventsAsyncSender::new(peer).changed(count).map_err(|_| Fault::Internal)?;
        Ok(count)
    }
}

struct EventsImpl(mpsc::Sender<u8>);
impl Events for EventsImpl {
    async fn changed(&self, _peer: &impl AsyncPeer, count: u8) {
        self.0.send(count).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_connection_carries_every_protocol() {
    let (dialler, acceptor) = async_duplex();
    let server = tokio::spawn(serve(acceptor, Services { account: AccountImpl, player: PlayerImpl, inventory: InventoryImpl }, Default::default()));

    let (seen, changes) = mpsc::channel();
    let client = connect(dialler, ClientServices { events: EventsImpl(seen) }, Default::default()).await.unwrap();
    let to_server = client.handle();
    let client = tokio::spawn(client.run());

    assert_eq!(AccountAsyncSender::new(&to_server).login("ana").await.unwrap(), 3);
    assert_eq!(PlayerAsyncSender::new(&to_server).level(3).await.unwrap(), 30);
    assert_eq!(InventoryAsyncSender::new(&to_server).count(4).await.unwrap(), 5);
    // The one-way `changed` may arrive after `count`'s reply, and its handler
    // runs as a task of its own.
    let changed = tokio::task::spawn_blocking(move || changes.recv_timeout(Duration::from_secs(5)));
    assert_eq!(changed.await.unwrap(), Ok(5));

    to_server.close();
    client.await.unwrap().unwrap();
    server.await.unwrap().unwrap();
}

/// The same, each end opened from the package's `builder` with an observer:
/// the client's is read through its handle, and the server's, which `serve_on`
/// keeps, through the `Arc` it was given a clone of.
#[tokio::test(flavor = "multi_thread")]
async fn both_ends_of_a_connection_are_observed() {
    let (dialler, acceptor) = async_duplex();
    let on_server = Arc::new(Mutex::new(Counter::default()));
    let services = Services { account: AccountImpl, player: PlayerImpl, inventory: InventoryImpl };
    let server = tokio::spawn(serve_on(builder(acceptor).observer(on_server.clone()), services));

    let (seen, changes) = mpsc::channel();
    let services = ClientServices { events: EventsImpl(seen) };
    let client = connect_on(builder(dialler).observer(Counter::default()), services).await.unwrap();
    let to_server = client.handle();
    let client = tokio::spawn(client.run());

    assert_eq!(AccountAsyncSender::new(&to_server).login("ana").await.unwrap(), 3);
    assert_eq!(InventoryAsyncSender::new(&to_server).count(4).await.unwrap(), 5);
    // The one-way `changed` may arrive after `count`'s reply: count it too.
    let changed = tokio::task::spawn_blocking(move || changes.recv_timeout(Duration::from_secs(5)));
    assert_eq!(changed.await.unwrap(), Ok(5));

    let on_client = to_server.with_observer(|seen| *seen);
    to_server.close();
    client.await.unwrap().unwrap();
    server.await.unwrap().unwrap();
    let on_server = *on_server.lock().unwrap();

    // The client's two calls, and the one-way one `count` makes back.
    assert_eq!((on_client.calls, on_client.replies, on_client.requests), (2, 2, 1));
    assert_eq!((on_server.requests, on_server.calls, on_server.replies), (2, 1, 0));
    // What one end sent, the other received.
    assert_eq!((on_client.frames_sent, on_client.bytes_sent), (on_server.frames_received, on_server.bytes_received));
    assert_eq!((on_server.frames_sent, on_server.bytes_sent), (on_client.frames_received, on_client.bytes_received));
}
"##;

/// Names that are Rust keywords in some edition, everywhere a schema can put
/// one: a schema (module), fields, an enum variant, an error and its message,
/// a function and its arguments.
const KEYWORDS: &str = r#"
enum Mode {
    Self
    gen
    Normal
}

struct Kw {
    match: u8
    self: string
    gen: Mode
    async: u8
}

error Fail {
    message = f"failed at {self.crate}"
    crate: u8
}

protocol Loop {
    function loop(move: u8, self: Kw) -> Kw ! Fail;
    function yield();
}
"#;

const KEYWORDS_USE: &str = r#"
use match::Kw

struct Holder {
    dyn: Kw
}
"#;

/// The generated identifiers are escaped, and the wire keeps the schema's
/// names: serde drops `r#`, and `self_` / `Self_` are renamed back.
const KEYWORDS_BEHAVIOUR: &str = r##"
use comline_codegen_rust_compiletest::r#match::*;
use comline_codegen_rust_compiletest::api::Holder;

#[test]
fn the_wire_keeps_the_schema_s_names() {
    let kw = Kw { r#match: 1, self_: "me".into(), r#gen: Mode::Self_, r#async: 2 };
    let json = serde_json::to_string(&kw).unwrap();
    assert_eq!(json, r#"{"match":1,"self":"me","gen":"Self","async":2}"#);
    let back: Kw = serde_json::from_str(&json).unwrap();
    assert_eq!(back.self_, "me");
    assert_eq!(serde_json::to_string(&Mode::r#gen).unwrap(), r#""gen""#);

    let params = LoopLoopParams { r#move: 3, self_: kw.clone() };
    let json = serde_json::to_string(&params).unwrap();
    assert!(json.starts_with(r#"{"move":3,"self":{"#), "{json}");

    let fail = Fail { crate_: 7 };
    assert_eq!(fail.to_string(), "failed at 7");
    assert_eq!(serde_json::to_string(&fail).unwrap(), r#"{"crate":7}"#);

    let holder = Holder { r#dyn: kw };
    assert!(serde_json::to_string(&holder).unwrap().starts_with(r#"{"dyn":{"match":1"#));
    assert_eq!(LOOP_CALLS, &["loop", "yield"]);
}

struct Impl;

impl Loop for Impl {
    fn r#loop(
        &self,
        _peer: &mut impl comline_runtime::contract::Peer,
        r#move: u8,
        self_: Kw,
    ) -> Result<Kw, comline_runtime::contract::Fault<LoopLoopError>> {
        Ok(Kw { r#match: r#move, ..self_ })
    }
    fn r#yield(&self, _peer: &mut impl comline_runtime::contract::Peer) {}
}

#[test]
fn a_keyword_named_function_is_served() {
    let _ = LoopDispatcher(Impl);
    // The package's `Services` field is escaped too.
    let _ = comline_codegen_rust_compiletest::Services { r#loop: Impl };
}
"##;

#[test]
fn keyword_names_build_and_keep_their_wire_names() {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;

    let schemas = vec![
        (
            "match".to_string(),
            IncrementalInterpreter::from_source(KEYWORDS),
        ),
        (
            "api".to_string(),
            IncrementalInterpreter::from_source(KEYWORDS_USE),
        ),
    ];
    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: schemas.to_vec(),
        package: PackageMeta {
            name: "comline-codegen-rust-compiletest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: false,
        wire: comline_codegen::wire::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    check_generated_crate("keywords", &req, Some(KEYWORDS_BEHAVIOUR));
}

/// An envelope and a format no official package declares, mapped onto types
/// of a third-party crate: the generated `lib` crate depends on that crate
/// and builds against it. The stub crate (`acme-encodings`) re-exports
/// runtime types under its own paths, which is all the generator can tell
/// apart: it names the mapped types and never looks inside them.
#[test]
fn a_third_party_envelope_and_format_build() {
    let mut protocol = rpc_schema();
    if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = &mut protocol[0] {
        *parameters = vec![FrozenUnit::Property {
            name: "envelope".into(),
            value: ConfigValue::Str("com.acme.lines@1".into()),
        }];
    }
    let mapping = |ty: &str| comline_codegen::protocol::WireMapping {
        type_path: ty.into(),
        package: Some("acme-encodings".into()),
        version: Some("0.2".into()),
        ..Default::default()
    };
    let mut encodings = comline_codegen::wire::official_for("rust");
    encodings.insert(
        "com.acme.lines@1".into(),
        mapping("acme_encodings::LinesEnvelope"),
    );
    encodings.insert("com.acme.cbor@1".into(), mapping("acme_encodings::Cbor"));
    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: vec![("lines".to_string(), protocol)],
        package: PackageMeta {
            name: "comline-codegen-rust-acmetest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "com.acme.cbor@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: false,
        wire: encodings,
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    build_against_acme_stub(
        "acme",
        &req,
        "pub use comline_runtime::format::Json as Cbor;\npub use comline_runtime::envelope::JsonRpcEnvelope as LinesEnvelope;\n",
        None,
    );
}

/// A declared format and connection envelope that write bytes no official one
/// does: calls made through the package's `serve` and `connect` go through
/// both, which the stub counts and refuses anything else.
#[test]
fn a_declared_format_and_connection_envelope_carry_the_calls() {
    let mapping = |ty: &str, kind: WireKind, facts: &[(&str, &str)]| comline_codegen::protocol::WireMapping {
        type_path: format!("acme_encodings::{ty}"),
        package: Some("acme-encodings".into()),
        version: Some("0.2".into()),
        kind: Some(kind),
        facts: facts.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        ..Default::default()
    };
    let mut encodings = comline_codegen::wire::official_for("rust");
    encodings.insert(
        "com.acme.framed@1".into(),
        mapping("Framed", WireKind::Envelope, &[("directions", "both"), ("protocol", "named")]),
    );
    encodings.insert("com.acme.tagged@1".into(), mapping("Tagged", WireKind::Format, &[]));
    let parameters = [("envelope", "com.acme.framed@1"), ("handshake", "comline.handshake@1")]
        .map(|(name, value)| FrozenUnit::Property { name: name.into(), value: ConfigValue::Str(value.into()) })
        .into();
    let link = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters,
        name: "Link".into(),
        functions: vec![function("now", vec![], Some(TypeRef::Primitive(PrimitiveType::U32)), vec![])],
        span: (0, 0),
    });
    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: vec![("framed".to_string(), vec![link])],
        package: PackageMeta { name: "comline-codegen-rust-framedtest".into(), version: "0.0.0".into() },
        target: TargetLanguage { language: "rust".into(), version: comline_codegen_rust::LANG_VERSION.into() },
        wire_format: "com.acme.tagged@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: false,
        wire: encodings,
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    build_against_acme_stub("framed", &req, FRAMED_STUB, Some(FRAMED_BEHAVIOUR));
}

/// `Framed` is `comline.call@2` after a `0xac` byte, `Tagged` JSON after a
/// `0xad` one.
const FRAMED_STUB: &str = r##"
use std::sync::atomic::{AtomicUsize, Ordering};

use comline_runtime::contract::{
    BufMut, Call, Call2Envelope, ConnectionEnvelope, Frame, Outcome, ProtocolNumber, RuntimeError, WireFormat,
};
use comline_runtime::format::Json;
use serde::{Deserialize, Serialize};

/// Frames written.
pub static FRAMES: AtomicUsize = AtomicUsize::new(0);

/// Values read.
pub static VALUES: AtomicUsize = AtomicUsize::new(0);

/// Starts a frame of this envelope. Counted here, as a reply is read twice.
fn mark(out: &mut dyn BufMut) {
    FRAMES.fetch_add(1, Ordering::SeqCst);
    out.put_slice(&[0xac]);
}

#[derive(Default)]
pub struct Framed;

impl ConnectionEnvelope for Framed {
    fn name(&self) -> &'static str {
        "com.acme.framed@1"
    }

    fn encode_request<W: WireFormat, P: Serialize + ?Sized>(
        &self, protocol: ProtocolNumber, call: Call, request_id: u64, one_way: bool, params: &P, fmt: &W,
        out: &mut dyn BufMut,
    ) -> Result<(), RuntimeError> {
        mark(out);
        Call2Envelope.encode_request(protocol, call, request_id, one_way, params, fmt, out)
    }

    fn encode_request_body(
        &self, protocol: ProtocolNumber, call_id: u16, name: &str, request_id: u64, one_way: bool, params: &[u8],
        out: &mut dyn BufMut,
    ) {
        mark(out);
        Call2Envelope.encode_request_body(protocol, call_id, name, request_id, one_way, params, out)
    }

    fn encode_reply(&self, protocol: ProtocolNumber, request_id: u64, reply: &Outcome<'_>, out: &mut dyn BufMut) {
        mark(out);
        Call2Envelope.encode_reply(protocol, request_id, reply, out)
    }

    fn decode<'f>(&self, frame: &'f [u8]) -> Option<Frame<'f>> {
        let inner = frame.strip_prefix(&[0xac])?;
        Call2Envelope.decode(inner)
    }
}

#[derive(Default, Clone, Copy)]
pub struct Tagged;

impl WireFormat for Tagged {
    fn name(&self) -> &'static str {
        "com.acme.tagged@1"
    }

    fn encode<T: Serialize + ?Sized>(&self, value: &T, out: &mut dyn BufMut) -> Result<(), RuntimeError> {
        out.put_slice(&[0xad]);
        Json.encode(value, out)
    }

    fn decode<'de, T: Deserialize<'de>>(&self, bytes: &'de [u8]) -> Result<T, RuntimeError> {
        let inner = bytes.strip_prefix(&[0xad]).expect("com.acme.tagged@1");
        VALUES.fetch_add(1, Ordering::SeqCst);
        Json.decode(inner)
    }
}
"##;

const FRAMED_BEHAVIOUR: &str = r##"
use std::sync::atomic::Ordering;

use acme_encodings::{FRAMES, VALUES};
use comline_codegen_rust_framedtest::framed::*;
use comline_codegen_rust_framedtest::{connect, serve, Services};
use comline_runtime::contract::{Fault, Peer};
use comline_runtime::transport::duplex;

struct LinkImpl;
impl Link for LinkImpl {
    fn now(&self, _peer: &mut impl Peer) -> Result<u32, Fault<LinkNowError>> {
        Ok(42)
    }
}

#[test]
fn calls_go_through_the_declared_format_and_envelope() {
    let (dialler, acceptor) = duplex();
    let server = std::thread::spawn(move || serve(acceptor, Services::new().with_link(LinkImpl)));
    let mut conn = connect(dialler).unwrap();
    assert_eq!(LinkSender::new(&mut conn).now().unwrap(), 42);
    drop(conn);
    let _ = server.join().unwrap();
    // A request and its reply.
    assert_eq!(FRAMES.load(Ordering::SeqCst), 2);
    assert!(VALUES.load(Ordering::SeqCst) >= 1);
}
"##;

/// Generate `req` (a `lib` crate that depends on `acme-encodings`) and build
/// it against a stub `acme-encodings` whose `src/lib.rs` is `stub`, linking
/// the same runtime the generated crate does. Given a test file, it's added
/// as `tests/behaviour.rs` and the crate is tested instead.
fn build_against_acme_stub(
    label: &str,
    req: &GenerateRequest,
    stub: &str,
    behaviour: Option<&str>,
) {
    let files = generate_rust(req).expect("generation");

    let dir = std::env::temp_dir().join(format!(
        "comline-rust-compiletest-{label}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    for f in &files {
        let path = dir.join(&f.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &f.contents).unwrap();
    }
    let manifest = dir.join("Cargo.toml");
    let generated = fs::read_to_string(&manifest).unwrap();
    assert!(
        generated.contains("acme-encodings = \"0.2\"\n"),
        "{generated}"
    );
    // The stub links the same runtime the generated crate does.
    let runtime = generated
        .lines()
        .find(|l| l.starts_with("comline-runtime = "))
        .expect("a runtime dependency");
    // An async handshake drives the transport's `Stream` and `Sink`.
    let futures = if req.async_api {
        "futures-util = { version = \"0.3\", features = [\"sink\"] }\n"
    } else {
        ""
    };
    let stub_dir = dir.join("acme");
    fs::create_dir_all(stub_dir.join("src")).unwrap();
    fs::write(
        stub_dir.join("Cargo.toml"),
        format!("[package]\nname = \"acme-encodings\"\nversion = \"0.2.0\"\nedition = \"2021\"\n\n[dependencies]\nserde = \"1\"\n{runtime}\n{futures}"),
    )
    .unwrap();
    fs::write(stub_dir.join("src/lib.rs"), stub).unwrap();
    fs::write(
        &manifest,
        format!("{generated}\n[workspace]\n\n[patch.crates-io]\nacme-encodings = {{ path = \"acme\" }}\n"),
    )
    .unwrap();
    if let Some(test) = behaviour {
        fs::create_dir_all(dir.join("tests")).unwrap();
        fs::write(dir.join("tests/behaviour.rs"), test).unwrap();
        // An async behaviour needs an executor to run the connections on.
        if req.async_api {
            let mut contents = fs::read_to_string(&manifest).unwrap();
            contents.push_str("\n[dev-dependencies]\ntokio = { version = \"1\", features = [\"rt-multi-thread\", \"macros\"] }\n");
            fs::write(&manifest, contents).unwrap();
        }
    }

    let status = cargo_command()
        .args([
            if behaviour.is_some() { "test" } else { "build" },
            "--quiet",
        ])
        .current_dir(&dir)
        .env("CARGO_TARGET_DIR", dir.join("target"))
        .status()
        .expect("run cargo");
    let ok = status.success();
    if ok {
        let _ = fs::remove_dir_all(&dir);
    }
    assert!(
        ok,
        "generated crate failed to build or its test failed; left at {} for inspection",
        dir.display()
    );
}

/// A namespaced handshake (`com.acme.hello@1`) mapped onto a type of a
/// third-party crate: a lockstep protocol's `serve` / `connect` and the
/// package's connection `accept` / `connect` run it in place of `comline.handshake@1`,
/// which the stub counts.
#[test]
fn a_third_party_handshake_runs() {
    // `Clock` is lockstep (`comline.call@1`), `Link` on a connection (the default).
    // `Clock` is lockstep (`comline.call@1`), `Link` on a connection (the default).
    let protocol = |name: &str, envelope: Option<&str>| {
        let mut parameters = vec![FrozenUnit::Property {
            name: "handshake".into(),
            value: ConfigValue::Str("com.acme.hello@1".into()),
        }];
        if let Some(envelope) = envelope {
            parameters.push(FrozenUnit::Property {
                name: "envelope".into(),
                value: ConfigValue::Str(envelope.into()),
            });
        }
        FrozenUnit::Protocol(unit_items::Protocol {
            docstring: String::new(),
            parameters,
            name: name.into(),
            functions: vec![function(
                "now",
                vec![],
                Some(TypeRef::Primitive(PrimitiveType::U32)),
                vec![],
            )],
            span: (0, 0),
        })
    };
    let mut encodings = comline_codegen::wire::official_for("rust");
    encodings.insert(
        "com.acme.hello@1".into(),
        comline_codegen::protocol::WireMapping {
            type_path: "acme_encodings::Hello".into(),
            package: Some("acme-encodings".into()),
            version: Some("0.2".into()),
            ..Default::default()
        },
    );
    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: vec![(
            "hello".to_string(),
            vec![protocol("Clock", Some("comline.call@1")), protocol("Link", None)],
        )],
        package: PackageMeta {
            name: "comline-codegen-rust-hellotest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: false,
        wire: encodings,
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    let files = generate_rust(&req).unwrap();
    let file = |end: &str| {
        &files
            .iter()
            .find(|f| f.path.ends_with(end))
            .unwrap()
            .contents
    };
    let (hello, lib) = (file("src/hello.rs"), file("src/lib.rs"));
    assert!(hello.contains("use acme_encodings::Hello;\n"), "{hello}");
    assert!(
        hello.contains(".serve_with(transport, &mut Hello, IR_HASH)"),
        "{hello}"
    );
    assert!(hello.contains("&mut Hello, IR_HASH)?))"), "{hello}");
    assert!(
        lib.contains(
            "comline_runtime::connection::Connection::builder(transport, Format::default(), \
             comline_runtime::contract::Call2Envelope)"
        ),
        "{lib}"
    );
    for open in ["accept", "connect"] {
        let line = format!("builder.{open}(&mut acme_encodings::Hello, CONNECTION_IR_HASH)?");
        assert!(lib.contains(&line), "{lib}");
    }
    build_against_acme_stub("hello", &req, HELLO_STUB, Some(HELLO_BEHAVIOUR));
}

/// The same handshake on an async connection: the package's async `serve` /
/// `connect` run `Hello` through `AsyncConnection::accept_with` /
/// `connect_with`, which the stub counts.
#[test]
fn a_third_party_handshake_runs_on_an_async_connection() {
    let mut encodings = comline_codegen::wire::official_for("rust");
    encodings.insert(
        "com.acme.hello@1".into(),
        comline_codegen::protocol::WireMapping {
            type_path: "acme_encodings::Hello".into(),
            package: Some("acme-encodings".into()),
            version: Some("0.2".into()),
            ..Default::default()
        },
    );
    let link = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters: vec![FrozenUnit::Property {
            name: "handshake".into(),
            value: ConfigValue::Str("com.acme.hello@1".into()),
        }],
        name: "Link".into(),
        functions: vec![function(
            "now",
            vec![],
            Some(TypeRef::Primitive(PrimitiveType::U32)),
            vec![],
        )],
        span: (0, 0),
    });
    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: vec![("hello".to_string(), vec![link])],
        package: PackageMeta {
            name: "comline-codegen-rust-hellotest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: true,
        wire: encodings,
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    let stub = format!("{HELLO_STUB}{HELLO_ASYNC_STUB}");
    build_against_acme_stub("hello-async", &req, &stub, Some(HELLO_ASYNC_BEHAVIOUR));
}

/// `com.acme.hello@1`: each end sends `hello` and wants it back. Counts the
/// times it ran, on either side.
const HELLO_STUB: &str = r##"
use std::sync::atomic::{AtomicUsize, Ordering};

use comline_runtime::contract::{HandshakeCause, RuntimeError};
use comline_runtime::handshake::{Facts, Handshake};
use comline_runtime::transport::Transport;

pub static RAN: AtomicUsize = AtomicUsize::new(0);

pub struct Hello;

impl Hello {
    fn exchange<T: Transport>(transport: &mut T) -> Result<(), RuntimeError> {
        RAN.fetch_add(1, Ordering::SeqCst);
        transport.send(b"hello")?;
        let mut buf = Vec::new();
        transport.recv(&mut buf)?;
        if buf == b"hello" { Ok(()) } else { Err(RuntimeError::Handshake { cause: HandshakeCause::Other }) }
    }
}

impl Handshake for Hello {
    fn name(&self) -> &str {
        "com.acme.hello@1"
    }
    fn initiate<T: Transport>(&mut self, transport: &mut T, _local: &Facts<'_>) -> Result<(), RuntimeError> {
        Self::exchange(transport)
    }
    fn respond<T: Transport>(&mut self, transport: &mut T, _local: &Facts<'_>) -> Result<(), RuntimeError> {
        Self::exchange(transport)
    }
}
"##;

/// `Hello` on an async connection: the same exchange over an
/// `AsyncTransport`, counted the same way.
const HELLO_ASYNC_STUB: &str = r##"
use comline_runtime::contract::TransportOp;
use comline_runtime::transport::AsyncTransport;
use comline_runtime::handshake::AsyncHandshake;
use futures_util::{SinkExt, StreamExt};

impl Hello {
    async fn exchange_async<T: AsyncTransport>(transport: &mut T) -> Result<(), RuntimeError> {
        RAN.fetch_add(1, Ordering::SeqCst);
        transport.send(b"hello".to_vec()).await?;
        let buf = transport.next().await.ok_or(RuntimeError::closed(TransportOp::Recv))??;
        if buf == b"hello" { Ok(()) } else { Err(RuntimeError::Handshake { cause: HandshakeCause::Other }) }
    }
}

impl AsyncHandshake for Hello {
    fn name(&self) -> &str {
        "com.acme.hello@1"
    }
    async fn initiate<T: AsyncTransport>(&mut self, transport: &mut T, _local: &Facts<'_>) -> Result<(), RuntimeError> {
        Self::exchange_async(transport).await
    }
    async fn respond<T: AsyncTransport>(&mut self, transport: &mut T, _local: &Facts<'_>) -> Result<(), RuntimeError> {
        Self::exchange_async(transport).await
    }
}
"##;

const HELLO_ASYNC_BEHAVIOUR: &str = r##"
use std::sync::atomic::Ordering;

use acme_encodings::RAN;
use comline_codegen_rust_hellotest::hello::*;
use comline_codegen_rust_hellotest::{connect, serve, Services};
use comline_runtime::connection::AsyncPeer;
use comline_runtime::transport::async_duplex;
use comline_runtime::contract::Fault;

struct LinkImpl;
impl Link for LinkImpl {
    async fn now(&self, _peer: &impl AsyncPeer) -> Result<u32, Fault<LinkNowError>> {
        Ok(7)
    }
}

/// Each end of the async connection runs `Hello` once, and a peer that
/// didn't would fail it (it wants `hello` back); then a call goes through.
#[tokio::test(flavor = "multi_thread")]
async fn the_async_connection_runs_the_mapped_handshake() {
    let (dialler, acceptor) = async_duplex();
    let server = tokio::spawn(serve(acceptor, Services { link: LinkImpl }, Default::default()));
    let conn = connect(dialler, Default::default()).await.unwrap();
    let handle = conn.handle();
    let client = tokio::spawn(conn.run());
    assert_eq!(LinkAsyncSender::new(&handle).now().await.unwrap(), 7);
    assert_eq!(RAN.load(Ordering::SeqCst), 2);
    handle.close();
    client.await.unwrap().unwrap();
    server.await.unwrap().unwrap();
}
"##;

const HELLO_BEHAVIOUR: &str = r##"
use std::sync::atomic::Ordering;

use acme_encodings::RAN;
use comline_codegen_rust_hellotest::hello::*;
use comline_codegen_rust_hellotest::{connect, serve, Services};
use comline_runtime::contract::{Fault, Peer};
use comline_runtime::transport::duplex;

struct LinkImpl;
impl Link for LinkImpl {
    fn now(&self, _peer: &mut impl Peer) -> Result<u32, Fault<LinkNowError>> {
        Ok(7)
    }
}

struct ClockImpl;
impl Clock for ClockImpl {
    fn now(&self) -> Result<u32, Fault<ClockNowError>> {
        Ok(9)
    }
}

/// Lockstep, then on a connection: each opening runs `Hello` on both ends,
/// and a peer that didn't would fail it (it wants `hello` back).
#[test]
fn both_paths_run_the_mapped_handshake() {
    let (mut acceptor, dialler) = duplex();
    let server = std::thread::spawn(move || {
        let _ = ClockDispatcher(ClockImpl).serve(&mut acceptor);
    });
    let mut clock = ClockClient::connect(dialler).unwrap();
    assert_eq!(clock.now().unwrap(), 9);
    drop(clock);
    server.join().unwrap();
    assert_eq!(RAN.load(Ordering::SeqCst), 2);

    let (dialler, acceptor) = duplex();
    let server = std::thread::spawn(move || serve(acceptor, Services { link: LinkImpl }).unwrap());
    let mut conn = connect(dialler).unwrap();
    assert_eq!(LinkSender::new(&mut conn).now().unwrap(), 7);
    drop(conn);
    server.join().unwrap();
    assert_eq!(RAN.load(Ordering::SeqCst), 4);
}
"##;

/// Schema names a generated module also uses: the prelude's, serde's
/// derives, `comline_runtime`'s imports and the type parameters of the
/// dispatcher, the client and the sender, beside functions named like their
/// own members (comline-rust#96). Every protocol form is built: lockstep, a
/// blocking connection and an async one.
fn colliding_schemas() -> Vec<(String, Vec<FrozenUnit>)> {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;
    let structs = [
        "Option",
        "Vec",
        "Result",
        "Box",
        "Serialize",
        "Deserialize",
        "Client",
        "Answer",
        "AsyncConnection",
        "AsyncDispatch",
        "AsyncPeer",
        "AsyncTransport",
        "Connection",
        "Call",
        "CallError",
        "ConnectionEnvelope",
        "Dispatch",
        "Outcome",
        "Fault",
        "Kind",
        "Peer",
        "ProtocolNumber",
        "Reply",
        "RuntimeError",
        "WireFormat",
        "Server",
        "Transport",
        "Observer",
        "DefaultObserver",
        "SerializationCause",
        "T",
        "W",
        "O",
        "P",
    ];
    let mut source: String = structs
        .iter()
        .map(|name| format!("struct {name} {{\n    a: u8\n}}\n\n"))
        .collect();
    source.push_str(
        "struct Holder {\n    optional o: Option\n    v: Vec[]\n    s: string\n    n: u8[]\n}\n\n\
         const None: u8 = 1\n\n\
         error Oops {\n    message = \"oops\"\n}\n\n\
         protocol Wire {\n    function new(c: Call) -> Result ! Oops;\n    function connect(p: Peer) -> Option;\n    \
         function PROTOCOL(h: Holder) -> Vec[];\n    function ping(s: string);\n    function send(p: P) -> P;\n}\n\n\
         @envelope = \"comline.call@1\"\nprotocol Lock {\n    function new(k: Kind) -> Client ! Oops;\n    \
         function connect_with_format(t: Transport) -> Server;\n    function connect(r: Reply) -> Outcome;\n    \
         function swap(t: T, w: W, o: O) -> O;\n}\n\nprotocol S {\n    function ping();\n}\n",
    );
    vec![(
        "shapes".to_string(),
        IncrementalInterpreter::from_source(&source),
    )]
}

#[test]
fn schema_names_the_generated_code_also_uses_build() {
    build_generated_crate("collisions", &colliding_schemas(), false);
}

#[test]
fn schema_names_the_generated_code_also_uses_build_async() {
    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: colliding_schemas(),
        package: PackageMeta {
            name: "comline-codegen-rust-compiletest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: true,
        wire: comline_codegen::wire::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    check_generated_crate("collisions-async", &req, None);
}

/// Bounds (core#98): maximums and exact lengths on strings and lists, nested,
/// through an alias, optional, on arguments and returns; a single `char`; and
/// a depth limit on a type that contains itself.
const BOUNDED: &str = r#"
type Name = char[max 8]

struct Customer {
    name: Name
    country: char[2]
    optional email: char[max 6]
    tags: char[max 4][max 3]
    scores: u32[max 3]
    grade: char
}

@max_depth = 3
struct Node {
    label: char[max 8]
    children: Node[max 4]
}

protocol Shop {
    function rename(to: Name, tags: char[max 4][max 3]) -> char[max 8];
}
"#;

/// The generated bounds checks, run against every official format: a value
/// at its bounds round-trips, and one over is refused on decode (before it's
/// built) and on encode (before anything is written), with
/// `RuntimeError::BoundExceeded`. `validate_on_decode` stays off: bounds
/// don't depend on it.
#[test]
fn generated_bounds_are_checked_while_decoding_and_encoding() {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;

    let schemas = vec![(
        "shop".to_string(),
        IncrementalInterpreter::from_source(BOUNDED),
    )];
    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: schemas.to_vec(),
        package: PackageMeta {
            name: "comline-codegen-rust-compiletest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: ValidateOnDecode::Off,
        async_api: false,
        wire: comline_codegen::wire::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    check_generated_crate("bounds", &req, Some(BOUNDED_BEHAVIOUR));
}

const BOUNDED_BEHAVIOUR: &str = r##"
use comline_codegen_rust_compiletest::shop::*;
use comline_runtime::bounds::Measure;
use comline_runtime::contract::{RuntimeError, WireFormat};
use comline_runtime::format::{Json, MsgPack, Packed};

fn customer() -> Customer {
    Customer {
        name: "éééééééé".into(),
        country: "NZ".into(),
        email: Some("a@b.cd".into()),
        tags: vec!["abcd".into(), "ü".into(), "".into()],
        scores: vec![1, 2, 3],
        grade: 'é',
    }
}

fn node(depth: u32) -> Node {
    let children = if depth > 1 { vec![node(depth - 1)] } else { vec![] };
    Node { label: "n".into(), children }
}

fn round_trip<F: WireFormat, T: serde::Serialize + serde::de::DeserializeOwned>(f: &F, v: &T) -> Result<T, RuntimeError> {
    let mut body = Vec::new();
    f.encode(v, &mut body)?;
    f.decode(&body)
}

/// `v` encoded without its checks, as a hostile peer would send it.
fn unchecked<F: WireFormat, T: serde::Serialize>(f: &F, v: &T) -> Vec<u8> {
    let mut body = Vec::new();
    f.encode(v, &mut body).unwrap();
    body
}

#[derive(serde::Serialize)]
struct RawCustomer {
    name: String,
    country: String,
    email: Option<String>,
    tags: Vec<String>,
    scores: Vec<u32>,
    grade: char,
}

fn raw() -> RawCustomer {
    let c = customer();
    RawCustomer { name: c.name, country: c.country, email: c.email, tags: c.tags, scores: c.scores, grade: c.grade }
}

fn each_format(test: impl Fn(&dyn Fn(&RawCustomer) -> Result<Customer, RuntimeError>, &dyn Fn(&Customer) -> Result<Vec<u8>, RuntimeError>)) {
    fn enc<F: WireFormat>(f: F) -> impl Fn(&Customer) -> Result<Vec<u8>, RuntimeError> {
        move |c| { let mut b = Vec::new(); f.encode(c, &mut b)?; Ok(b) }
    }
    fn dec<F: WireFormat + Copy>(f: F) -> impl Fn(&RawCustomer) -> Result<Customer, RuntimeError> {
        move |r| { let b = unchecked(&f, r); f.decode(&b) }
    }
    test(&dec(Packed), &enc(Packed));
    test(&dec(MsgPack), &enc(MsgPack));
    test(&dec(Json), &enc(Json));
}

fn chars() -> RuntimeError { RuntimeError::BoundExceeded { measure: Measure::Chars } }
fn items() -> RuntimeError { RuntimeError::BoundExceeded { measure: Measure::Items } }

#[test]
fn values_at_their_bounds_round_trip() {
    for c in [round_trip(&Packed, &customer()), round_trip(&MsgPack, &customer()), round_trip(&Json, &customer())] {
        let c = c.unwrap();
        assert_eq!(c.name, "éééééééé");
        assert_eq!(c.grade, 'é');
        assert_eq!(c.tags.len(), 3);
    }
    let none = Customer { email: None, ..customer() };
    assert!(round_trip(&Json, &none).unwrap().email.is_none());
    assert!(round_trip(&Packed, &none).unwrap().email.is_none());
}

#[test]
fn over_long_values_are_refused_on_decode() {
    each_format(|decode, _| {
        assert_eq!(decode(&RawCustomer { name: "ééééééééé".into(), ..raw() }).unwrap_err(), chars());
        assert_eq!(decode(&RawCustomer { email: Some("a@b.cde".into()), ..raw() }).unwrap_err(), chars());
        assert_eq!(decode(&RawCustomer { tags: vec!["abcde".into()], ..raw() }).unwrap_err(), chars());
        assert_eq!(decode(&RawCustomer { tags: vec![String::new(); 4], ..raw() }).unwrap_err(), items());
        assert_eq!(decode(&RawCustomer { scores: vec![0; 4], ..raw() }).unwrap_err(), items());
        // An exact length: more is over its bound, fewer is malformed.
        assert_eq!(decode(&RawCustomer { country: "NZL".into(), ..raw() }).unwrap_err(), chars());
        assert!(decode(&RawCustomer { country: "N".into(), ..raw() }).is_err());
    });
}

#[test]
fn over_long_values_are_refused_on_encode() {
    each_format(|_, encode| {
        assert_eq!(encode(&Customer { name: "ééééééééé".into(), ..customer() }).unwrap_err(), chars());
        assert_eq!(encode(&Customer { email: Some("a@b.cde".into()), ..customer() }).unwrap_err(), chars());
        assert_eq!(encode(&Customer { tags: vec!["abcde".into()], ..customer() }).unwrap_err(), chars());
        assert_eq!(encode(&Customer { tags: vec![String::new(); 4], ..customer() }).unwrap_err(), items());
        assert_eq!(encode(&Customer { scores: vec![0; 4], ..customer() }).unwrap_err(), items());
        assert!(encode(&Customer { country: "N".into(), ..customer() }).is_err());
    });
}

#[test]
fn a_type_that_contains_itself_nests_at_most_its_depth() {
    assert_eq!(round_trip(&Packed, &node(3)).unwrap().children.len(), 1);
    assert_eq!(round_trip(&Json, &node(3)).unwrap().children.len(), 1);
    let depth = RuntimeError::BoundExceeded { measure: Measure::Depth };
    let mut body = Vec::new();
    assert_eq!(Packed.encode(&node(4), &mut body).unwrap_err(), depth);
    // Four levels, as a peer without the limit sends them.
    let json = br#"{"label":"a","children":[{"label":"b","children":[{"label":"c","children":[{"label":"d","children":[]}]}]}]}"#;
    assert_eq!(Json.decode::<Node>(json).unwrap_err(), depth);
    // The count is back at zero after a refusal.
    assert!(round_trip(&Json, &node(3)).is_ok());
}

#[test]
fn arguments_and_returns_are_checked() {
    let params = ShopRenameParams { to: "abc".into(), tags: vec!["a".into()] };
    assert_eq!(round_trip(&Packed, &params).unwrap().to, "abc");
    let mut body = Vec::new();
    let over = ShopRenameParams { to: "123456789".into(), tags: vec![] };
    assert_eq!(Packed.encode(&over, &mut body).unwrap_err(), chars());
    let hostile = unchecked(&Json, &serde_json::json!({ "to": "a", "tags": ["a", "b", "c", "d"] }));
    assert_eq!(Json.decode::<ShopRenameParams>(&hostile).unwrap_err(), items());

    assert_eq!(round_trip(&Packed, &__ShopRenameReturn("abc".into())).unwrap().0, "abc");
    assert_eq!(Packed.encode(&__ShopRenameReturn("123456789".into()), &mut body).unwrap_err(), chars());
    let hostile = unchecked(&Packed, &"123456789");
    assert_eq!(Packed.decode::<__ShopRenameReturn>(&hostile).unwrap_err(), chars());
}
"##;

/// Byte arrays wherever a schema can put one: on their own, bounded, optional,
/// in lists, through aliases, on errors, arguments and returns.
const BYTE_ARRAYS: &str = r#"
type Blob = u8[]
type Byte = u8
type Short = u8[max 3]

struct Message {
    body: u8[]
    short: u8[max 3]
    optional maybe: u8[]
    optional maybe_short: Short
    chunks: u8[][]
    deep: u8[max 3][][max 2]
    optional maybe_chunks: Blob[]
    alias: Blob
    raw: Byte[]
    pairs: u8[][2]
    rgba: u8[4]
    after: u32
}

error Rejected {
    message = "rejected {part}"
    part: u8[]
}

protocol Files {
    function put(name: string, data: u8[], parts: Blob[]) -> u8[] ! Rejected;
    function all(limit: Byte) -> Short[];
}
"#;

/// Byte arrays go to the format in one run, and what's written and read is
/// what serde writes and reads item by item, in every official format.
#[test]
fn byte_arrays_are_encoded_as_serde_encodes_them() {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;

    let req = GenerateRequest {
        mode: Mode::Lib,
        schemas: vec![("files".to_string(), IncrementalInterpreter::from_source(BYTE_ARRAYS))],
        package: PackageMeta {
            name: "comline-codegen-rust-compiletest".into(),
            version: "0.0.0".into(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: ValidateOnDecode::Off,
        async_api: false,
        wire: comline_codegen::wire::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    };
    check_generated_crate("byte-arrays", &req, Some(BYTE_ARRAYS_BEHAVIOUR));
}

const BYTE_ARRAYS_BEHAVIOUR: &str = r##"
use comline_codegen_rust_compiletest::files::*;
use comline_runtime::bounds::Measure;
use comline_runtime::contract::{RuntimeError, WireFormat};
use comline_runtime::format::{Json, MsgPack, Packed};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// `Message` with no attributes: every list item by item, and no bounds.
#[derive(Serialize, Deserialize, Debug, Clone)]
struct Plain {
    body: Vec<u8>,
    short: Vec<u8>,
    maybe: Option<Vec<u8>>,
    maybe_short: Option<Vec<u8>>,
    chunks: Vec<Vec<u8>>,
    deep: Vec<Vec<Vec<u8>>>,
    maybe_chunks: Option<Vec<Vec<u8>>>,
    alias: Vec<u8>,
    raw: Vec<u8>,
    pairs: [Vec<u8>; 2],
    rgba: [u8; 4],
    after: u32,
}

fn plain() -> Plain {
    Plain {
        body: (0..1000).map(|i| i as u8).collect(),
        short: vec![1, 200, 3],
        maybe: Some(vec![128; 300]),
        maybe_short: Some(vec![]),
        chunks: vec![vec![], vec![127, 128], vec![255; 20]],
        deep: vec![vec![vec![1, 2, 3], vec![]], vec![]],
        maybe_chunks: Some(vec![vec![9; 40]]),
        alias: vec![0, 255],
        raw: vec![7],
        pairs: [vec![1], vec![250, 2]],
        rgba: [1, 2, 3, 255],
        after: 70_000,
    }
}

fn message(p: Plain) -> Message {
    Message {
        body: p.body, short: p.short, maybe: p.maybe, maybe_short: p.maybe_short, chunks: p.chunks, deep: p.deep,
        maybe_chunks: p.maybe_chunks, alias: p.alias, raw: p.raw, pairs: p.pairs, rgba: p.rgba, after: p.after,
    }
}

fn encode<F: WireFormat, T: Serialize>(f: &F, v: &T) -> Result<Vec<u8>, RuntimeError> {
    let mut body = Vec::new();
    f.encode(v, &mut body)?;
    Ok(body)
}

/// `ours` and `theirs` encode alike, and `ours` reads it back to encode alike again.
fn alike<A: Serialize + DeserializeOwned, B: Serialize>(ours: &A, theirs: &B) {
    fn check<F: WireFormat, A: Serialize + DeserializeOwned, B: Serialize>(f: F, ours: &A, theirs: &B) {
        let bytes = encode(&f, theirs).unwrap();
        assert!(encode(&f, ours).unwrap() == bytes, "{}", f.name());
        assert!(encode(&f, &f.decode::<A>(&bytes).unwrap()).unwrap() == bytes, "{}", f.name());
    }
    check(Packed, ours, theirs);
    check(MsgPack, ours, theirs);
    check(Json, ours, theirs);
}

#[test]
fn the_encoding_is_serdes_own() {
    let none = Plain { maybe: None, maybe_short: None, maybe_chunks: None, body: vec![], ..plain() };
    for p in [plain(), none] {
        alike(&message(p.clone()), &p);
    }
}

#[test]
fn an_optional_field_may_be_left_out() {
    let mut json = serde_json::to_value(plain()).unwrap();
    for name in ["maybe", "maybe_short", "maybe_chunks"] {
        json.as_object_mut().unwrap().remove(name);
    }
    let m: Message = Json.decode(json.to_string().as_bytes()).unwrap();
    assert!(m.maybe.is_none() && m.maybe_short.is_none() && m.maybe_chunks.is_none());
}

#[test]
fn bounds_hold_both_ways() {
    let over = [
        Plain { short: vec![0; 4], ..plain() },
        Plain { maybe_short: Some(vec![0; 4]), ..plain() },
        Plain { deep: vec![vec![vec![0; 4]]], ..plain() },
        Plain { deep: vec![vec![]; 3], ..plain() },
    ];
    fn check<F: WireFormat>(f: F, over: &[Plain]) {
        let items = RuntimeError::BoundExceeded { measure: Measure::Items };
        for p in over {
            assert_eq!(encode(&f, &message(p.clone())).unwrap_err(), items);
            assert_eq!(f.decode::<Message>(&encode(&f, p).unwrap()).unwrap_err(), items);
        }
    }
    check(Packed, &over);
    check(MsgPack, &over);
    check(Json, &over);
}

#[test]
fn errors_arguments_and_returns_too() {
    #[derive(Serialize)]
    struct Part { part: Vec<u8> }
    alike(&Rejected { part: vec![1, 200] }, &Part { part: vec![1, 200] });

    #[derive(Serialize)]
    struct Put { name: &'static str, data: Vec<u8>, parts: Vec<Vec<u8>> }
    let theirs = Put { name: "n", data: vec![1, 200], parts: vec![vec![3, 255], vec![]] };
    let ours = FilesPutParams { name: "n", data: theirs.data.clone(), parts: theirs.parts.clone() };
    for (ours, theirs) in [
        (encode(&Packed, &ours), encode(&Packed, &theirs)),
        (encode(&MsgPack, &ours), encode(&MsgPack, &theirs)),
        (encode(&Json, &ours), encode(&Json, &theirs)),
    ] {
        assert_eq!(ours.unwrap(), theirs.unwrap());
    }

    alike(&__FilesPutReturn(vec![1, 200]), &vec![1u8, 200]);
    alike(&__FilesAllReturn(vec![vec![1, 200], vec![]]), &vec![vec![1u8, 200], vec![]]);
}
"##;

// ── comline.call@3 + comline.handshake@2, end to end ─────────────────────────────────────

/// Version 0.1.0 of a package choosing `comline.call@3` and `comline.handshake@2`.
const CHAT_V1: &str = r#"
@envelope = "comline.call@3"
@handshake = { name = "comline.handshake@2", newer_consumer = "degrade" }
protocol Chat {
    function hello(name: string) -> u32;
    function shout(text: string) -> u32;
}
"#;

/// Version 0.2.0: `shout` moved first and `whisper` added in between. Each
/// keeps its wire number, so an old peer still answers the right one. `shout`
/// can now end with an error too.
const CHAT_V2: &str = r#"
error Hoarse {
    message = "no voice left"
}

@envelope = "comline.call@3"
@handshake = { name = "comline.handshake@2", newer_consumer = "degrade" }
protocol Chat {
    function shout(text: string) -> u32 ! Hoarse;
    function whisper(text: string) -> u32;
    function hello(name: string) -> u32;
}
"#;

/// Another build after 0.1.0, which added another function than [`CHAT_V2`]:
/// each got the next free number, so number 2 is `whisper` there and `kick` here.
/// So did the error that `shout` can end with: 0 is `Hoarse` there and `Banned` here.
const CHAT_FORK: &str = r#"
error Banned {
    message = "not allowed to shout"
}

@envelope = "comline.call@3"
@handshake = { name = "comline.handshake@2", newer_consumer = "degrade" }
protocol Chat {
    function hello(name: string) -> u32;
    function shout(text: string) -> u32 ! Banned;
    function kick(name: string) -> u32;
}
"#;

/// The facts core's history would give `chat::Chat` at `version`, with the
/// encodings' real parameter hashes, where `shout` (1) has gained the `errors`
/// since 0.1.0. What a number stands for is its name here, in hex: the handshake
/// takes the first 4 bytes.
fn chat_facts(
    id: &str,
    version: &str,
    shape: &str,
    functions: &[(&str, u16)],
    errors: &[(&str, u32)],
) -> comline_codegen::facts::PackageFacts {
    use comline_codegen::facts::{
        AddedFacts, AdditionFacts, FunctionFacts, PackageFacts, ProtocolFacts, WireEntryFacts,
    };
    let hex = |name: &str| -> String { name.bytes().map(|b| format!("{b:02x}")).collect() };
    let identity = |name: &str| Some(hex(name));
    let wire_entry = |kind: &str, name: &str| {
        let e = comline_core::compat::wire_facts(kind, name, Default::default());
        WireEntryFacts {
            kind: e.kind,
            name: e.name,
            params: e.params,
            param_hash: e.param_hash,
        }
    };
    PackageFacts {
        id: Some(id.into()),
        version: version.into(),
        connection_sets: vec![],
        protocols: vec![ProtocolFacts {
            path: "chat::Chat".into(),
            namespace: "chat".into(),
            name: "Chat".into(),
            line: "0.1.0".into(),
            number: 0,
            identity: identity("Chat"),
            shape_hash: shape.repeat(32),
            functions: functions
                .iter()
                .map(|(name, number)| FunctionFacts {
                    name: (*name).into(),
                    since: "0.1.0".into(),
                    number: *number,
                    identity: identity(name),
                })
                .collect(),
            additions: errors
                .iter()
                .map(|(name, number)| AdditionFacts {
                    path: format!("chat::{name}"),
                    place: format!("e44{number:05x}"),
                    functions: vec![1],
                    added: vec![AddedFacts {
                        name: (*name).into(),
                        number: *number,
                        identity: hex(name),
                    }],
                })
                .collect(),
        }],
        wire_entries: vec![
            wire_entry("format", "comline.packed@1"),
            wire_entry("envelope", "comline.call@3"),
            wire_entry("handshake", "comline.handshake@2"),
        ],
    }
}

fn chat_request(
    name: &str,
    source: &str,
    facts: comline_codegen::facts::PackageFacts,
    async_api: bool,
) -> GenerateRequest {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;
    GenerateRequest {
        mode: Mode::Lib,
        schemas: vec![(
            "chat".to_string(),
            IncrementalInterpreter::from_source(source),
        )],
        package: PackageMeta {
            name: name.into(),
            version: facts.version.clone(),
        },
        target: TargetLanguage {
            language: "rust".into(),
            version: comline_codegen_rust::LANG_VERSION.into(),
        },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api,
        wire: comline_codegen::wire::official_for("rust"),
        facts: Some(facts),
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    }
}

/// Four crates generated from the package's versions: `c2_old` (0.1.0),
/// `c2_new` (0.2.0, functions reordered, and one and an error added), `c2_fork`
/// (another function and another error added instead), and `c2_alien` (the 0.1.0
/// schema under another package id). `c2_new`'s tests run against the other three.
fn check_handshake2_crates(label: &str, async_api: bool, behaviour: &str) {
    const ID: &str = "0123456789abcdef0123456789abcdef";
    const ALIEN: &str = "fedcba9876543210fedcba9876543210";
    let old = chat_request(
        "c2-old",
        CHAT_V1,
        chat_facts(ID, "0.1.0", "aa", &[("hello", 0), ("shout", 1)], &[]),
        async_api,
    );
    let alien = chat_request(
        "c2-alien",
        CHAT_V1,
        chat_facts(ALIEN, "0.1.0", "aa", &[("hello", 0), ("shout", 1)], &[]),
        async_api,
    );
    let new = chat_request(
        "c2-new",
        CHAT_V2,
        chat_facts(
            ID,
            "0.2.0",
            "bb",
            &[("shout", 1), ("whisper", 2), ("hello", 0)],
            &[("Hoarse", 0)],
        ),
        async_api,
    );
    let fork = chat_request(
        "c2-fork",
        CHAT_FORK,
        chat_facts(
            ID,
            "0.2.0-dev.1",
            "cc",
            &[("hello", 0), ("shout", 1), ("kick", 2)],
            &[("Banned", 0)],
        ),
        async_api,
    );

    let dir = std::env::temp_dir().join(format!("comline-rust-c2-{label}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for (sub, req) in [("old", &old), ("alien", &alien), ("fork", &fork), ("new", &new)] {
        for f in generate_rust(req).expect("generation") {
            let path = dir.join(sub).join(&f.path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, &f.contents).unwrap();
        }
    }
    let lib = fs::read_to_string(dir.join("new/src/lib.rs")).unwrap();
    assert!(
        lib.contains("pub const PACKAGE: per_protocol::PackageFacts<'static>"),
        "{lib}"
    );
    assert!(lib.contains("Call3Envelope"), "{lib}");
    let chat = fs::read_to_string(dir.join("new/src/chat.rs")).unwrap();
    // `whisper` is called by its wire number, 2, though it's declared second.
    assert!(
        chat.contains("$Call::new(2, \"whisper\")".trim_start_matches('$'))
            || chat.contains("Call::new(2, \"whisper\")"),
        "{chat}"
    );

    let manifest = dir.join("new/Cargo.toml");
    let mut contents = fs::read_to_string(&manifest).unwrap();
    contents.push_str("\n[dev-dependencies]\n");
    for sub in ["old", "alien", "fork"] {
        contents.push_str(&format!("c2-{sub} = {{ path = \"../{sub}\" }}\n"));
    }
    if async_api {
        contents.push_str(
            "tokio = { version = \"1\", features = [\"rt-multi-thread\", \"macros\"] }\n",
        );
    }
    if let Some(runtime) = std::env::var("COMLINE_RUNTIME_PATH")
        .ok()
        .filter(|p| !p.is_empty())
    {
        let runtime = std::fs::canonicalize(&runtime).unwrap();
        for sub in ["old", "alien", "fork", "new"] {
            let m = dir.join(sub).join("Cargo.toml");
            let mut c = if sub == "new" {
                contents.clone()
            } else {
                fs::read_to_string(&m).unwrap()
            };
            c.push_str(&format!(
                "\n[patch.\"https://github.com/ComlineProject/runtime\"]\ncomline-runtime = {{ path = {runtime:?} }}\n"
            ));
            if sub == "new" {
                contents = c;
            } else {
                fs::write(&m, c).unwrap();
            }
        }
    }
    fs::write(&manifest, contents).unwrap();
    fs::create_dir_all(dir.join("new/tests")).unwrap();
    fs::write(dir.join("new/tests/behaviour.rs"), behaviour).unwrap();

    let status = cargo_command()
        .args(["test", "--quiet"])
        .current_dir(dir.join("new"))
        .env("CARGO_TARGET_DIR", dir.join("target"))
        .status()
        .expect("run cargo test");
    if status.success() {
        let _ = fs::remove_dir_all(&dir);
    }
    assert!(
        status.success(),
        "generated crates failed; left at {} for inspection",
        dir.display()
    );
}

/// A client of version 0.2.0 calls a server of 0.1.0: by number, so the
/// reordered functions still reach the right handler; the function the
/// server lacks fails locally (`newer_consumer = degrade`), saying which, as
/// does one whose number is another function there, and one whose error is
/// another there; and a server of another package is refused, at both ends.
#[test]
fn datagram3_and_handshake2_connect_two_versions() {
    check_handshake2_crates("sync", false, HANDSHAKE2_BEHAVIOUR);
}

const HANDSHAKE2_BEHAVIOUR: &str = r##"
use std::thread;

use comline_runtime::contract::{CallError, Fault, Peer, Reason, RuntimeError, Side, UnavailableCause};
use comline_runtime::transport::duplex;

struct Old;
impl c2_old::chat::Chat for Old {
    fn hello(&self, _peer: &mut impl Peer, name: &str) -> Result<u32, Fault<c2_old::chat::ChatHelloError>> {
        Ok(name.len() as u32)
    }
    fn shout(&self, _peer: &mut impl Peer, text: &str) -> Result<u32, Fault<c2_old::chat::ChatShoutError>> {
        Ok(100 + text.len() as u32)
    }
}

struct Fork;
impl c2_fork::chat::Chat for Fork {
    fn hello(&self, _peer: &mut impl Peer, name: &str) -> Result<u32, Fault<c2_fork::chat::ChatHelloError>> {
        Ok(name.len() as u32)
    }
    fn shout(&self, _peer: &mut impl Peer, text: &str) -> Result<u32, Fault<c2_fork::chat::ChatShoutError>> {
        Ok(100 + text.len() as u32)
    }
    fn kick(&self, _peer: &mut impl Peer, name: &str) -> Result<u32, Fault<c2_fork::chat::ChatKickError>> {
        panic!("nobody kicked {name}")
    }
}

struct Alien;
impl c2_alien::chat::Chat for Alien {
    fn hello(&self, _peer: &mut impl Peer, _name: &str) -> Result<u32, Fault<c2_alien::chat::ChatHelloError>> {
        Ok(0)
    }
    fn shout(&self, _peer: &mut impl Peer, _text: &str) -> Result<u32, Fault<c2_alien::chat::ChatShoutError>> {
        Ok(0)
    }
}

#[test]
fn a_newer_client_calls_an_older_server_by_number() {
    let (a, b) = duplex();
    let server = thread::spawn(move || c2_old::serve(b, c2_old::Services { chat: Old }));
    let mut conn = c2_new::connect(a).unwrap();
    let peer_version = c2_new::negotiated(&mut conn).unwrap().peer_version;
    assert_eq!((peer_version.release.major, peer_version.release.minor), (0, 1));

    assert_eq!(c2_new::chat::ChatSender::new(&mut conn).hello("ana").unwrap(), 3);
    assert_eq!(c2_new::chat::ChatSender::new(&mut conn).shout("hey").unwrap(), 103);

    let err = c2_new::chat::ChatSender::new(&mut conn).whisper("psst").unwrap_err();
    assert!(
        matches!(err, CallError::Runtime(RuntimeError::Unavailable { cause: UnavailableCause::PeerLacks })),
        "{err:?}"
    );
    assert!(c2_new::warnings(&mut conn).is_empty());

    // Still connected after the call that wasn't made.
    assert_eq!(c2_new::chat::ChatSender::new(&mut conn).hello("bo").unwrap(), 2);
    drop(conn);
    let _ = server.join().unwrap();
}

#[test]
fn a_call_is_not_made_where_its_numbers_are_other_things() {
    let (a, b) = duplex();
    let server = thread::spawn(move || c2_fork::serve(b, c2_fork::Services { chat: Fork }));
    let mut conn = c2_new::connect(a).unwrap();

    let err = c2_new::chat::ChatSender::new(&mut conn).whisper("psst").unwrap_err();
    assert!(
        matches!(err, CallError::Runtime(RuntimeError::Unavailable { cause: UnavailableCause::PeerLacks })),
        "{err:?}"
    );
    let err = c2_new::chat::ChatSender::new(&mut conn).shout("hey").unwrap_err();
    assert!(
        matches!(err, CallError::Runtime(RuntimeError::Unavailable { cause: UnavailableCause::PeerLacks })),
        "{err:?}"
    );
    assert_eq!(c2_new::chat::ChatSender::new(&mut conn).hello("ana").unwrap(), 3);
    drop(conn);
    let _ = server.join().unwrap();
}

#[test]
fn another_package_is_refused_at_both_ends() {
    let (a, b) = duplex();
    let server = thread::spawn(move || c2_alien::serve(b, c2_alien::Services { chat: Alien }));
    let refused = RuntimeError::Refused { reason: Reason::PackageMismatch, side: Side::Responder };
    assert_eq!(c2_new::connect(a).err(), Some(refused));
    assert_eq!(server.join().unwrap(), Err(refused));
}
"##;

/// [`HANDSHAKE2_BEHAVIOUR`], async.
#[test]
fn async_datagram3_and_handshake2_connect_two_versions() {
    check_handshake2_crates("async", true, ASYNC_HANDSHAKE2_BEHAVIOUR);
}

const ASYNC_HANDSHAKE2_BEHAVIOUR: &str = r##"
use comline_runtime::connection::AsyncPeer;
use comline_runtime::transport::async_duplex;
use comline_runtime::contract::{CallError, Fault, Reason, RuntimeError, Side, UnavailableCause};

struct Old;
impl c2_old::chat::Chat for Old {
    async fn hello(&self, _peer: &impl AsyncPeer, name: &str) -> Result<u32, Fault<c2_old::chat::ChatHelloError>> {
        Ok(name.len() as u32)
    }
    async fn shout(&self, _peer: &impl AsyncPeer, text: &str) -> Result<u32, Fault<c2_old::chat::ChatShoutError>> {
        Ok(100 + text.len() as u32)
    }
}

struct Fork;
impl c2_fork::chat::Chat for Fork {
    async fn hello(&self, _peer: &impl AsyncPeer, name: &str) -> Result<u32, Fault<c2_fork::chat::ChatHelloError>> {
        Ok(name.len() as u32)
    }
    async fn shout(&self, _peer: &impl AsyncPeer, text: &str) -> Result<u32, Fault<c2_fork::chat::ChatShoutError>> {
        Ok(100 + text.len() as u32)
    }
    async fn kick(&self, _peer: &impl AsyncPeer, name: &str) -> Result<u32, Fault<c2_fork::chat::ChatKickError>> {
        panic!("nobody kicked {name}")
    }
}

struct Alien;
impl c2_alien::chat::Chat for Alien {
    async fn hello(&self, _peer: &impl AsyncPeer, _name: &str) -> Result<u32, Fault<c2_alien::chat::ChatHelloError>> {
        Ok(0)
    }
    async fn shout(&self, _peer: &impl AsyncPeer, _text: &str) -> Result<u32, Fault<c2_alien::chat::ChatShoutError>> {
        Ok(0)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_client_calls_an_older_server_by_number() {
    let (dialler, acceptor) = async_duplex();
    let server = tokio::spawn(c2_old::serve(acceptor, c2_old::Services { chat: Old }, Default::default()));
    let client = c2_new::connect(dialler, Default::default()).await.unwrap();
    let to_server = client.handle();
    let client = tokio::spawn(client.run());

    let chat = c2_new::chat::ChatAsyncSender::new(&to_server);
    assert_eq!(chat.hello("ana").await.unwrap(), 3);
    assert_eq!(chat.shout("hey").await.unwrap(), 103);
    let err = chat.whisper("psst").await.unwrap_err();
    assert!(
        matches!(err, CallError::Runtime(RuntimeError::Unavailable { cause: UnavailableCause::PeerLacks })),
        "{err:?}"
    );
    assert!(c2_new::warnings(&to_server).is_empty());

    to_server.close();
    client.await.unwrap().unwrap();
    let _ = server.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_is_not_made_where_its_numbers_are_other_things() {
    let (dialler, acceptor) = async_duplex();
    let server = tokio::spawn(c2_fork::serve(acceptor, c2_fork::Services { chat: Fork }, Default::default()));
    let client = c2_new::connect(dialler, Default::default()).await.unwrap();
    let to_server = client.handle();
    let client = tokio::spawn(client.run());

    let chat = c2_new::chat::ChatAsyncSender::new(&to_server);
    let err = chat.whisper("psst").await.unwrap_err();
    assert!(
        matches!(err, CallError::Runtime(RuntimeError::Unavailable { cause: UnavailableCause::PeerLacks })),
        "{err:?}"
    );
    let err = chat.shout("hey").await.unwrap_err();
    assert!(
        matches!(err, CallError::Runtime(RuntimeError::Unavailable { cause: UnavailableCause::PeerLacks })),
        "{err:?}"
    );
    assert_eq!(chat.hello("ana").await.unwrap(), 3);

    to_server.close();
    client.await.unwrap().unwrap();
    let _ = server.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn another_package_is_refused_at_both_ends() {
    let (dialler, acceptor) = async_duplex();
    let server = tokio::spawn(c2_alien::serve(acceptor, c2_alien::Services { chat: Alien }, Default::default()));
    let refused = RuntimeError::Refused { reason: Reason::PackageMismatch, side: Side::Responder };
    assert_eq!(c2_new::connect(dialler, Default::default()).await.err(), Some(refused));
    assert_eq!(server.await.unwrap().err(), Some(refused));
}
"##;

/// Wire numbers come from the facts or not at all: a package choosing
/// `comline.call@3` with no facts, or with facts older than its schema, is
/// refused, never numbered by position.
#[test]
fn datagram3_without_its_facts_is_refused() {
    let facts = chat_facts(
        "0123456789abcdef0123456789abcdef",
        "0.1.0",
        "aa",
        &[("hello", 0), ("shout", 1)],
        &[],
    );
    let mut req = chat_request("c2", CHAT_V1, facts.clone(), false);
    req.facts = None;
    let err = generate_rust(&req).unwrap_err().to_string();
    assert!(err.contains("the request carries no facts"), "{err}");
    assert!(err.contains("run `comline package build` first"), "{err}");

    let err = generate_rust(&chat_request("c2", CHAT_V2, facts.clone(), false))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("function `whisper`: the facts have no wire number for it"),
        "{err}"
    );

    let mut no_id = facts;
    no_id.id = None;
    let err = generate_rust(&chat_request("c2", CHAT_V1, no_id, false))
        .unwrap_err()
        .to_string();
    assert!(err.contains("identifies the package by its `id`"), "{err}");
}

// ── entry points, plumbing and short types (comline-rust#129) ───────────────

fn corpus_fixture(name: &str) -> comline_conformance::Fixture {
    comline_conformance::corpus()
        .into_iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no fixture `{name}`"))
}

/// Write `req`'s output into a fresh directory under `shared`.
fn write_generated_crate(shared: &Path, label: &str, req: &GenerateRequest) -> PathBuf {
    let dir = shared.join(label);
    let _ = fs::remove_dir_all(&dir);
    for f in generate_rust(req).unwrap_or_else(|e| panic!("{label}: {e:#}")) {
        let path = dir.join(&f.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &f.contents).unwrap();
    }
    dir
}

/// Build `dir`, and document it, with every warning an error: the imports
/// the generated code adds must all be used, and every link in its docs must
/// resolve. Both share `target`, so the runtime builds once.
fn build_and_document(dir: &Path, target: &Path) {
    let run = |args: &[&str], flags: (&str, &str)| {
        let out = cargo_command()
            .args(args)
            .arg("--quiet")
            .current_dir(dir)
            .env("CARGO_TARGET_DIR", target)
            .env(flags.0, flags.1)
            .output()
            .expect("run cargo");
        assert!(
            out.status.success(),
            "`cargo {}` of {} failed:\n{}{}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["build"], ("RUSTFLAGS", "-D warnings"));
    run(&["doc", "--no-deps"], ("RUSTDOCFLAGS", "-D warnings"));
}

/// What rustdoc shows of a generated crate: the entry points, and none of
/// the wire plumbing - which is still `pub`, so a hand-written caller can
/// reach it. Built at the floor too, where CI runs this file with 1.85.0.
#[test]
fn documented_crates_show_the_entry_points_and_hide_the_plumbing() {
    let shared = std::env::temp_dir().join(format!("comline-rust-docs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&shared);
    let target = shared.join("target");
    let package = |fx: &comline_conformance::Fixture, async_api| {
        let mut req = common::request(fx, Mode::Lib, async_api);
        req.package.name = "documented".into();
        req
    };

    // `comline.handshake@2` on `comline.call@3`, a nested protocol: every entry point.
    let dir = write_generated_crate(&shared, "nested", &package(&corpus_fixture("nested_protocol"), false));
    build_and_document(&dir, &target);
    let doc = target.join("doc/documented");
    let shown = |path: &str| doc.join(path).exists();
    for entry in [
        "index.html",
        "fn.serve.html",
        "fn.accept.html",
        "fn.connect.html",
        "fn.builder.html",
        "fn.serve_on.html",
        "fn.accept_on.html",
        "fn.connect_on.html",
        "struct.Services.html",
        "struct.Absent.html",
        "type.Connection.html",
        "type.ConnectionBuilder.html",
        "type.Envelope.html",
        "type.Format.html",
        "fn.negotiated.html",
        "chat/admin/trait.Admin.html",
        "chat/admin/struct.AdminSender.html",
        "chat/admin/type.AdminGreetError.html",
    ] {
        assert!(shown(entry), "rustdoc shows {entry}");
    }
    for plumbing in [
        "fn.handshake.html",
        "constant.HEADER.html",
        "constant.P_CHAT_ADMIN_ADMIN.html",
        "trait.ProvideChatAdminAdmin.html",
        "fn.check_call.html",
        "chat/admin/struct.AdminDispatcher.html",
        "chat/admin/struct.AdminGreetParams.html",
        "chat/admin/constant.ADMIN_CALLS.html",
    ] {
        assert!(!shown(plumbing), "rustdoc hides {plumbing}");
    }
    // The crate page opens with what to use.
    let index = fs::read_to_string(doc.join("index.html")).unwrap();
    assert!(index.contains("share one connection"), "{index}");
    // (rustdoc escapes the `&`)
    assert!(index.contains("AdminSender::new(&amp;mut conn).greet(..)"), "{index}");
    // Still reachable by hand: `pub`, only out of the docs.
    let source = fs::read_to_string(dir.join("src/chat/admin.rs")).unwrap();
    assert!(source.contains("\npub struct AdminDispatcher<S>"));

    // The other shapes build without a warning, and document without one.
    let shapes = [
        ("async", corpus_fixture("connections_async"), true),
        ("jsonrpc", corpus_fixture("connections_jsonrpc"), false),
        ("call2", corpus_fixture("connections"), false),
        ("none", corpus_fixture("handshake_none"), false),
        ("lockstep", common::lockstep(corpus_fixture("protocol")), false),
        ("lockstep-jsonrpc", corpus_fixture("envelope_jsonrpc"), false),
        ("types", corpus_fixture("primitives"), false),
    ];
    for (label, fx, async_api) in shapes {
        let dir = write_generated_crate(&shared, label, &package(&fx, async_api));
        build_and_document(&dir, &target);
    }
    let _ = fs::remove_dir_all(&shared);
}

/// Protocols named like what the package module declares or imports
/// (`Connection`, `Envelope`, `Transport`, `Peer`, ...) build: a protocol's
/// name is its trait's, and becomes a generic parameter of `Services`,
/// which can't hide the types its signatures use.
#[test]
fn protocols_named_like_the_package_modules_types_build() {
    use comline_core::schema::ir::frozen::unit::FrozenUnit;
    const NAMES: &[&str] = &[
        "Connection",
        "ConnectionBuilder",
        "ConnectionOptions",
        "Observer",
        "DefaultObserver",
        "O",
        "Envelope",
        "Transport",
        "AsyncTransport",
        "Peer",
        "AsyncPeer",
        "RuntimeError",
        "Reason",
        "Negotiated",
        "Negotiation",
        "Handshake2",
        "Unavailable",
        "Absent",
        "Result",
        "Services",
    ];
    let shared = std::env::temp_dir().join(format!("comline-rust-names-{}", std::process::id()));
    let _ = fs::remove_dir_all(&shared);
    let target = shared.join("target");
    // `comline.handshake@2` on `comline.call@3`; the default `comline.call@2` / `comline.handshake@1`;
    // and each of them async.
    for (label, name, async_api) in [
        ("handshake2", "handshake_2", false),
        ("handshake2-async", "handshake_2", true),
        ("call2", "connections", false),
        ("call2-async", "connections_async", true),
        ("call3", "envelope_call3", false),
    ] {
        let mut fx = corpus_fixture(name);
        let units = &mut fx.schemas[0].1;
        // `connections` has two protocols, one the client provides: keep
        // that shape by renaming each protocol in turn.
        let mut next = NAMES.iter();
        for unit in units.iter_mut() {
            if let FrozenUnit::Protocol(unit_items::Protocol { name, .. }) = unit {
                *name = next.next().unwrap().to_string();
            }
        }
        // And one more protocol for each name left, as the first one.
        let first = units
            .iter()
            .find(|u| matches!(u, FrozenUnit::Protocol(_)))
            .cloned()
            .unwrap();
        for extra in next {
            let mut unit = first.clone();
            if let FrozenUnit::Protocol(unit_items::Protocol { name, .. }) = &mut unit {
                *name = extra.to_string();
            }
            units.push(unit);
        }
        let mut req = common::request(&fx, Mode::Lib, async_api);
        req.package.name = "named".into();
        let dir = write_generated_crate(&shared, label, &req);
        build_and_document(&dir, &target);
    }
    let _ = fs::remove_dir_all(&shared);
}

// ── a side that provides a subset (comline-rust#133) ────────────────────────

/// `connections_subset`: two applications in one package, `Chat` and `Admin`
/// the server's, `Events` and `Alerts` the client's, on `comline.handshake@2`.
fn subset_request(async_api: bool) -> GenerateRequest {
    // `lib` mode can't have a schema and a namespace of deeper schemas of the
    // same name, so the second application is a sibling of the first.
    let mut fx = corpus_fixture("connections_subset");
    for (namespace, _) in &mut fx.schemas {
        if namespace == "conformance/admin" {
            *namespace = "admin".into();
        }
    }
    let mut req = common::request(&fx, Mode::Lib, async_api);
    req.package.name = "subsettest".into();
    req
}

/// `Services` and `ClientServices` take a subset: the Hello lists only what a
/// side provides and calls, so a protocol left out is neither served nor
/// reachable, and says so; and the all-provided literal is what it was.
#[test]
fn a_side_provides_a_subset_and_its_hello_lists_that() {
    let req = subset_request(false);
    let files = generate_rust(&req).unwrap();
    let lib = &files
        .iter()
        .find(|f| f.path.ends_with("src/lib.rs"))
        .unwrap()
        .contents;
    assert!(lib.contains("pub struct Services<Chat, Admin> {"), "{lib}");
    assert!(
        lib.contains("pub struct ClientServices<Events, Alerts> {"),
        "{lib}"
    );
    check_generated_crate("subset", &req, Some(SUBSET_BEHAVIOUR));
}

const SUBSET_BEHAVIOUR: &str = r##"
use std::thread;

use comline_runtime::contract::{CallError, Fault, Peer, Reason, RuntimeError, UnavailableCause};
use comline_runtime::observe::Counter;
use comline_runtime::transport::duplex;
use subsettest::admin::{Admin, AdminSender, Alerts, AlertsSender};
use subsettest::conformance::{Chat, ChatSendError, ChatSender, Events, EventsShownError};
use subsettest::{accept, accept_on, builder, connect, connect_on, serve, Absent, ClientServices, Services};

struct ChatImpl;
impl Chat for ChatImpl {
    fn send(&self, _peer: &mut impl Peer, n: u32) -> Result<u32, Fault<ChatSendError>> {
        Ok(n + 1)
    }
    fn leave(&self, _peer: &mut impl Peer) {}
}

struct AdminImpl;
impl Admin for AdminImpl {
    fn kick(&self, _peer: &mut impl Peer, _user: u32) {}
    fn ban(&self, _peer: &mut impl Peer, _user: u32) {}
}

struct EventsImpl;
impl Events for EventsImpl {
    fn shown(&self, _peer: &mut impl Peer, n: u32) -> Result<bool, Fault<EventsShownError>> {
        Ok(n > 0)
    }
}

struct AlertsImpl;
impl Alerts for AlertsImpl {
    fn raised(&self, _peer: &mut impl Peer, _code: u32) {}
}

#[test]
fn a_protocol_left_out_is_not_on_the_connection() {
    let (a, b) = duplex();
    let server = thread::spawn(move || {
        let mut conn = accept(b, Services::new().with_chat(ChatImpl)).unwrap();
        // The client left `Alerts` out of what it provides: the call isn't made.
        let err = AlertsSender::new(&mut conn).raised(1).unwrap_err();
        assert_eq!(err, RuntimeError::Unavailable { cause: UnavailableCause::Refused(Reason::UnknownProtocol) });
        conn.serve()
    });
    let mut conn = connect(a, ClientServices::new().with_events(EventsImpl)).unwrap();
    assert_eq!(ChatSender::new(&mut conn).send(4).unwrap(), 5);
    // And the server left `Admin` out of what it provides.
    let err = AdminSender::new(&mut conn).kick(1).unwrap_err();
    assert_eq!(err, RuntimeError::Unavailable { cause: UnavailableCause::Refused(Reason::UnknownProtocol) });
    drop(conn);
    let _ = server.join().unwrap();
}

/// Opened with an observer, both ends still keep what the handshake agreed and
/// check their calls against it (comline-rust#196). The refused calls are
/// one-way: without the check they'd be sent, and seem to work.
#[test]
fn an_observed_connection_still_checks_its_calls() {
    let refused = RuntimeError::Unavailable { cause: UnavailableCause::Refused(Reason::UnknownProtocol) };
    let (a, b) = duplex();
    let server = thread::spawn(move || {
        let mut seen = Counter::default();
        let mut conn = accept_on(builder(b).observer(&mut seen), Services::new().with_chat(ChatImpl)).unwrap();
        assert_eq!(AlertsSender::new(&mut conn).raised(1), Err(refused));
        let _ = conn.serve();
        drop(conn);
        seen
    });
    let mut conn = connect_on(builder(a).observer(Counter::default()), ClientServices::new()).unwrap();
    assert_eq!(AdminSender::new(&mut conn).kick(1), Err(refused));
    assert_eq!(ChatSender::new(&mut conn).send(4).unwrap(), 5);
    assert_eq!(conn.observer().calls, 1);
    drop(conn);
    let server = server.join().unwrap();
    assert_eq!((server.calls, server.requests), (0, 1));
}

#[test]
fn a_side_that_provides_nothing_lists_only_what_it_calls() {
    let (a, b) = duplex();
    let server = thread::spawn(move || serve(b, Services::new()));
    let mut conn = connect(a, ClientServices { events: EventsImpl, alerts: AlertsImpl }).unwrap();
    let err = ChatSender::new(&mut conn).send(1).unwrap_err();
    assert!(matches!(err, CallError::Runtime(RuntimeError::Unavailable { .. })), "{err:?}");
    drop(conn);
    let _ = server.join().unwrap();
}

#[test]
fn providing_every_protocol_is_the_struct_literal() {
    let (a, b) = duplex();
    let server = thread::spawn(move || serve(b, Services { chat: ChatImpl, admin: AdminImpl }));
    let mut conn = connect(a, ClientServices { events: EventsImpl, alerts: AlertsImpl }).unwrap();
    assert_eq!(ChatSender::new(&mut conn).send(1).unwrap(), 2);
    AdminSender::new(&mut conn).kick(7).unwrap();
    drop(conn);
    let _ = server.join().unwrap();

    // A subset is the same literal with `Absent` in the fields left out.
    let (a, b) = duplex();
    let server = thread::spawn(move || serve(b, Services { chat: ChatImpl, admin: Absent }));
    let mut conn = connect(a, ClientServices { events: Absent, alerts: Absent }).unwrap();
    assert_eq!(ChatSender::new(&mut conn).send(2).unwrap(), 3);
    drop(conn);
    let _ = server.join().unwrap();
}

/// A client written before `Admin` existed lists `Chat` alone, so the server's
/// `Admin` is refused (`unknown_protocol`): the connection still comes up, `Chat`
/// works, the refused protocol isn't registered, and the client's call to it
/// fails locally.
#[test]
fn a_protocol_the_peer_refused_is_skipped_not_an_error() {
    use comline_runtime::connection::Connection;
    use comline_runtime::contract::Call3Envelope;
    use subsettest::{handshake, negotiated, Format, Negotiation, CONNECTION_IR_HASH};
    use subsettest::{P_ADMIN_ADMIN, P_CONFORMANCE_CHAT};

    let (a, b) = duplex();
    let server = thread::spawn(move || {
        let mut conn = accept(b, Services { chat: ChatImpl, admin: AdminImpl }).unwrap();
        let agreed = negotiated(&mut conn).unwrap();
        assert!(agreed.accepts(P_CONFORMANCE_CHAT.number));
        assert!(!agreed.accepts(P_ADMIN_ADMIN.number));
        conn.serve()
    });
    let mut handshake = handshake(&[], &[P_CONFORMANCE_CHAT]).unwrap();
    let mut conn =
        Connection::connect_with(a, Format::default(), Call3Envelope, &mut handshake, CONNECTION_IR_HASH).unwrap();
    let agreed = handshake.negotiated().cloned().unwrap();
    Peer::extensions(&mut conn).insert(Negotiation { negotiated: agreed });
    assert_eq!(ChatSender::new(&mut conn).send(4).unwrap(), 5);
    let err = AdminSender::new(&mut conn).kick(1).unwrap_err();
    assert_eq!(err, RuntimeError::Unavailable { cause: UnavailableCause::NotListed });
    drop(conn);
    let _ = server.join().unwrap();
}
"##;

/// [`SUBSET_BEHAVIOUR`], async.
#[test]
fn an_async_side_provides_a_subset_and_its_hello_lists_that() {
    check_generated_crate(
        "async-subset",
        &subset_request(true),
        Some(ASYNC_SUBSET_BEHAVIOUR),
    );
}

const ASYNC_SUBSET_BEHAVIOUR: &str = r##"
use std::sync::{Arc, Mutex};

use comline_runtime::connection::AsyncPeer;
use comline_runtime::contract::{CallError, Fault, Reason, RuntimeError, UnavailableCause};
use comline_runtime::observe::Counter;
use comline_runtime::transport::async_duplex;
use subsettest::admin::{Admin, AdminAsyncSender, Alerts, AlertsAsyncSender};
use subsettest::conformance::{Chat, ChatAsyncSender, ChatSendError, Events, EventsShownError};
use subsettest::{accept, accept_on, builder, connect, connect_on, serve, Absent, ClientServices, Services};

struct ChatImpl;
impl Chat for ChatImpl {
    async fn send(&self, _peer: &impl AsyncPeer, n: u32) -> Result<u32, Fault<ChatSendError>> {
        Ok(n + 1)
    }
    async fn leave(&self, _peer: &impl AsyncPeer) {}
}

struct AdminImpl;
impl Admin for AdminImpl {
    async fn kick(&self, _peer: &impl AsyncPeer, _user: u32) {}
    async fn ban(&self, _peer: &impl AsyncPeer, _user: u32) {}
}

struct EventsImpl;
impl Events for EventsImpl {
    async fn shown(&self, _peer: &impl AsyncPeer, n: u32) -> Result<bool, Fault<EventsShownError>> {
        Ok(n > 0)
    }
}

struct AlertsImpl;
impl Alerts for AlertsImpl {
    async fn raised(&self, _peer: &impl AsyncPeer, _code: u32) {}
}

#[tokio::test(flavor = "multi_thread")]
async fn a_protocol_left_out_is_not_on_the_connection() {
    let (dialler, acceptor) = async_duplex();
    let server = tokio::spawn(async move {
        let conn = accept(acceptor, Services::new().with_chat(ChatImpl), Default::default()).await.unwrap();
        let to_client = conn.handle();
        // The client left `Alerts` out of what it provides: the call isn't made.
        let err = AlertsAsyncSender::new(&to_client).raised(1).unwrap_err();
        assert_eq!(err, RuntimeError::Unavailable { cause: UnavailableCause::Refused(Reason::UnknownProtocol) });
        conn.run().await
    });
    let client = connect(dialler, ClientServices::new().with_events(EventsImpl), Default::default()).await.unwrap();
    let to_server = client.handle();
    let client = tokio::spawn(client.run());

    assert_eq!(ChatAsyncSender::new(&to_server).send(4).await.unwrap(), 5);
    // And the server left `Admin` out of what it provides.
    let err = AdminAsyncSender::new(&to_server).kick(1).unwrap_err();
    assert_eq!(err, RuntimeError::Unavailable { cause: UnavailableCause::Refused(Reason::UnknownProtocol) });

    to_server.close();
    client.await.unwrap().unwrap();
    let _ = server.await.unwrap();
}

/// Opened with an observer, both ends still keep what the handshake agreed and
/// check their calls against it.
#[tokio::test(flavor = "multi_thread")]
async fn an_observed_connection_still_checks_its_calls() {
    let refused = RuntimeError::Unavailable { cause: UnavailableCause::Refused(Reason::UnknownProtocol) };
    let (dialler, acceptor) = async_duplex();
    let on_server = Arc::new(Mutex::new(Counter::default()));
    let observer = on_server.clone();
    let server = tokio::spawn(async move {
        let services = Services::new().with_chat(ChatImpl);
        let conn = accept_on(builder(acceptor).observer(observer), services).await.unwrap();
        assert_eq!(AlertsAsyncSender::new(&conn.weak_handle()).raised(1), Err(refused));
        conn.run().await
    });
    let client = connect_on(builder(dialler).observer(Counter::default()), ClientServices::new()).await.unwrap();
    let to_server = client.handle();
    let client = tokio::spawn(client.run());

    assert_eq!(AdminAsyncSender::new(&to_server).kick(1), Err(refused));
    assert_eq!(ChatAsyncSender::new(&to_server).send(4).await.unwrap(), 5);
    assert_eq!(to_server.with_observer(|seen| seen.calls), 1);

    to_server.close();
    client.await.unwrap().unwrap();
    let _ = server.await.unwrap();
    let on_server = on_server.lock().unwrap();
    assert_eq!((on_server.calls, on_server.requests), (0, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_side_that_provides_nothing_lists_only_what_it_calls() {
    let (dialler, acceptor) = async_duplex();
    let server = tokio::spawn(serve(acceptor, Services::new(), Default::default()));
    let client = connect(dialler, ClientServices { events: EventsImpl, alerts: AlertsImpl }, Default::default()).await.unwrap();
    let to_server = client.handle();
    let client = tokio::spawn(client.run());
    let err = ChatAsyncSender::new(&to_server).send(1).await.unwrap_err();
    assert!(matches!(err, CallError::Runtime(RuntimeError::Unavailable { .. })), "{err:?}");
    to_server.close();
    client.await.unwrap().unwrap();
    let _ = server.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn providing_every_protocol_is_the_struct_literal() {
    let (dialler, acceptor) = async_duplex();
    let server = tokio::spawn(serve(acceptor, Services { chat: ChatImpl, admin: AdminImpl }, Default::default()));
    let client = connect(dialler, ClientServices { events: EventsImpl, alerts: AlertsImpl }, Default::default()).await.unwrap();
    let to_server = client.handle();
    let client = tokio::spawn(client.run());
    assert_eq!(ChatAsyncSender::new(&to_server).send(1).await.unwrap(), 2);
    AdminAsyncSender::new(&to_server).kick(7).unwrap();
    to_server.close();
    client.await.unwrap().unwrap();
    let _ = server.await.unwrap();

    // A subset is the same literal with `Absent` in the fields left out.
    let (dialler, acceptor) = async_duplex();
    let server = tokio::spawn(serve(acceptor, Services { chat: ChatImpl, admin: Absent }, Default::default()));
    let client = connect(dialler, ClientServices { events: Absent, alerts: Absent }, Default::default()).await.unwrap();
    let to_server = client.handle();
    let client = tokio::spawn(client.run());
    assert_eq!(ChatAsyncSender::new(&to_server).send(2).await.unwrap(), 3);
    to_server.close();
    client.await.unwrap().unwrap();
    let _ = server.await.unwrap();
}

/// [`a_protocol_the_peer_refused_is_skipped_not_an_error`], async.
#[tokio::test(flavor = "multi_thread")]
async fn a_protocol_the_peer_refused_is_skipped_not_an_error() {
    use comline_runtime::connection::AsyncConnection;
    use comline_runtime::contract::Call3Envelope;
    use subsettest::{handshake, negotiated, Format, Negotiation, CONNECTION_IR_HASH};
    use subsettest::{P_ADMIN_ADMIN, P_CONFORMANCE_CHAT};

    let (dialler, acceptor) = async_duplex();
    let server = tokio::spawn(async move {
        let conn = accept(acceptor, Services { chat: ChatImpl, admin: AdminImpl }, Default::default()).await.unwrap();
        let agreed = negotiated(&conn.weak_handle()).unwrap();
        assert!(agreed.accepts(P_CONFORMANCE_CHAT.number));
        assert!(!agreed.accepts(P_ADMIN_ADMIN.number));
        conn.run().await
    });
    let mut handshake = handshake(&[], &[P_CONFORMANCE_CHAT]).unwrap();
    let client =
        AsyncConnection::connect_with(dialler, Format::default(), Call3Envelope, &mut handshake, CONNECTION_IR_HASH)
            .await
            .unwrap();
    let to_server = client.handle();
    let agreed = handshake.negotiated().cloned().unwrap();
    AsyncPeer::extensions(&to_server).insert(Negotiation { negotiated: agreed });
    let client = tokio::spawn(client.run());
    assert_eq!(ChatAsyncSender::new(&to_server).send(4).await.unwrap(), 5);
    let err = AdminAsyncSender::new(&to_server).kick(1).unwrap_err();
    assert_eq!(err, RuntimeError::Unavailable { cause: UnavailableCause::NotListed });
    to_server.close();
    client.await.unwrap().unwrap();
    let _ = server.await.unwrap();
}
"##;

// ── a connection per set (comline-rust#142) ─────────────────────────────────

/// `connection_sets` or `connection_sets_own_wire`: `Chat` in the sets `admin`
/// and `public`, `Admin` and `Alerts` in `admin`, `Events` in `public`.
fn sets_request(fixture: &str, async_api: bool) -> GenerateRequest {
    // Its second application is a sibling here, as in `subset_request`.
    let mut fx = corpus_fixture(fixture);
    for (namespace, _) in &mut fx.schemas {
        if namespace == "conformance/admin" {
            *namespace = "admin".into();
        }
    }
    for member in fx.connection_sets.iter_mut().flat_map(|set| &mut set.members) {
        if member.namespace == "conformance::admin" {
            member.namespace = "admin".into();
        }
    }
    let mut req = common::request(&fx, Mode::Lib, async_api);
    req.package.name = "setstest".into();
    req
}

/// Each set has a module with a `serve` and a `connect` of its own, and a
/// protocol in two is served on both, each on its own format.
#[test]
fn each_connection_set_has_a_connection_of_its_own() {
    let behaviour = SETS_IMPLS.to_string() + SETS_BEHAVIOUR;
    check_generated_crate("sets", &sets_request("connection_sets_own_wire", false), Some(&behaviour));
}

/// Two sets on one wire: a client of one reaching the other's endpoint keeps
/// what the two share.
#[test]
fn a_client_of_one_set_keeps_what_another_shares() {
    let behaviour = SETS_IMPLS.to_string() + SETS_SHARED_BEHAVIOUR;
    check_generated_crate("sets-shared", &sets_request("connection_sets", false), Some(&behaviour));
}

const SETS_IMPLS: &str = r##"
#![allow(unused_imports)]
use std::thread;

use comline_runtime::contract::{Fault, Peer, Reason, RuntimeError, UnavailableCause};
use comline_runtime::transport::duplex;
use setstest::admin::{Admin, AdminSender, Alerts, AlertsSender};
use setstest::conformance::{Chat, ChatSendError, ChatSender, Events, EventsSender, EventsShownError};
use setstest::{admin_connection, public_connection};

struct ChatImpl;
impl Chat for ChatImpl {
    fn send(&self, _peer: &mut impl Peer, n: u32) -> Result<u32, Fault<ChatSendError>> {
        Ok(n + 1)
    }
    fn leave(&self, _peer: &mut impl Peer) {}
}

struct AdminImpl;
impl Admin for AdminImpl {
    fn kick(&self, _peer: &mut impl Peer, _user: u32) {}
    fn ban(&self, _peer: &mut impl Peer, _user: u32) {}
}

struct EventsImpl;
impl Events for EventsImpl {
    fn shown(&self, _peer: &mut impl Peer, n: u32) -> Result<bool, Fault<EventsShownError>> {
        Ok(n > 0)
    }
}

struct AlertsImpl;
impl Alerts for AlertsImpl {
    fn raised(&self, _peer: &mut impl Peer, _code: u32) {}
}
"##;

const SETS_BEHAVIOUR: &str = r##"
/// What a format is, told apart by its type.
fn is<T: 'static, U: 'static>() -> bool {
    std::any::TypeId::of::<T>() == std::any::TypeId::of::<U>()
}

#[test]
fn each_set_is_served_on_its_own_wire() {
    assert!(is::<admin_connection::Format, comline_runtime::format::Json>());
    assert!(is::<public_connection::Format, comline_runtime::format::Packed>());

    let (a, b) = duplex();
    let admin = thread::spawn(move || {
        admin_connection::serve(b, admin_connection::Services { chat: ChatImpl, admin: AdminImpl })
    });
    let mut conn = admin_connection::connect(a, admin_connection::ClientServices { alerts: AlertsImpl }).unwrap();
    assert_eq!(ChatSender::new(&mut conn).send(4).unwrap(), 5);
    AdminSender::new(&mut conn).kick(1).unwrap();
    drop(conn);
    let _ = admin.join().unwrap();

    let (a, b) = duplex();
    let public = thread::spawn(move || {
        let mut conn = public_connection::accept(b, public_connection::Services { chat: ChatImpl }).unwrap();
        assert!(EventsSender::new(&mut conn).shown(1).unwrap());
        conn.serve()
    });
    let mut conn = public_connection::connect(a, public_connection::ClientServices { events: EventsImpl }).unwrap();
    // The server's own call is answered while this one waits for its reply.
    assert_eq!(ChatSender::new(&mut conn).send(4).unwrap(), 5);
    drop(conn);
    let _ = public.join().unwrap();
}

/// A one-way call that nothing would answer, on the connection of a set its
/// protocol isn't in: it's never sent.
#[test]
fn a_call_on_another_sets_connection_isnt_made() {
    let (a, b) = duplex();
    let server = thread::spawn(move || public_connection::serve(b, public_connection::Services { chat: ChatImpl }));
    let mut conn = public_connection::connect(a, public_connection::ClientServices::new()).unwrap();
    let err = AdminSender::new(&mut conn).kick(1).unwrap_err();
    assert_eq!(err, RuntimeError::Unavailable { cause: UnavailableCause::NotListed });
    assert_eq!(ChatSender::new(&mut conn).send(4).unwrap(), 5);
    drop(conn);
    let _ = server.join().unwrap();
}

/// Two wires are two connections: the handshake says so, before any call.
#[test]
fn a_client_on_another_wire_is_refused() {
    let (a, b) = duplex();
    let server = thread::spawn(move || {
        public_connection::accept(b, public_connection::Services { chat: ChatImpl }).map(|_| ())
    });
    let client = admin_connection::connect(a, admin_connection::ClientServices { alerts: AlertsImpl }).map(|_| ());
    assert!(client.is_err());
    assert!(server.join().unwrap().is_err());
}
"##;

const SETS_SHARED_BEHAVIOUR: &str = r##"
#[test]
fn a_client_of_admin_on_the_public_endpoint_has_the_shared_protocol() {
    let (a, b) = duplex();
    let server = thread::spawn(move || public_connection::serve(b, public_connection::Services { chat: ChatImpl }));
    let mut conn = admin_connection::connect(a, admin_connection::ClientServices { alerts: AlertsImpl }).unwrap();
    assert_eq!(ChatSender::new(&mut conn).send(4).unwrap(), 5);
    let err = AdminSender::new(&mut conn).kick(1).unwrap_err();
    assert_eq!(err, RuntimeError::Unavailable { cause: UnavailableCause::Refused(Reason::UnknownProtocol) });
    drop(conn);
    let _ = server.join().unwrap();
}
"##;

/// [`SETS_BEHAVIOUR`], async.
#[test]
fn each_async_connection_set_has_a_connection_of_its_own() {
    check_generated_crate("async-sets", &sets_request("connection_sets_own_wire", true), Some(ASYNC_SETS_BEHAVIOUR));
}

const ASYNC_SETS_BEHAVIOUR: &str = r##"
use comline_runtime::connection::AsyncPeer;
use comline_runtime::contract::{Fault, RuntimeError, UnavailableCause};
use comline_runtime::transport::async_duplex;
use setstest::admin::{Admin, AdminAsyncSender};
use setstest::conformance::{Chat, ChatAsyncSender, ChatSendError};
use setstest::{admin_connection, public_connection};

struct ChatImpl;
impl Chat for ChatImpl {
    async fn send(&self, _peer: &impl AsyncPeer, n: u32) -> Result<u32, Fault<ChatSendError>> {
        Ok(n + 1)
    }
    async fn leave(&self, _peer: &impl AsyncPeer) {}
}

struct AdminImpl;
impl Admin for AdminImpl {
    async fn kick(&self, _peer: &impl AsyncPeer, _user: u32) {}
    async fn ban(&self, _peer: &impl AsyncPeer, _user: u32) {}
}

#[tokio::test(flavor = "multi_thread")]
async fn each_set_is_served_on_its_own_connection() {
    let (a, b) = async_duplex();
    let services = admin_connection::Services { chat: ChatImpl, admin: AdminImpl };
    tokio::spawn(admin_connection::serve(b, services, Default::default()));
    let conn = admin_connection::connect(a, admin_connection::ClientServices::new(), Default::default()).await.unwrap();
    let handle = conn.handle();
    tokio::spawn(conn.run());
    assert_eq!(ChatAsyncSender::new(&handle).send(4).await.unwrap(), 5);
    AdminAsyncSender::new(&handle).kick(1).unwrap();

    let (a, b) = async_duplex();
    tokio::spawn(public_connection::serve(b, public_connection::Services { chat: ChatImpl }, Default::default()));
    let conn = public_connection::connect(a, public_connection::ClientServices::new(), Default::default()).await.unwrap();
    let handle = conn.handle();
    tokio::spawn(conn.run());
    assert_eq!(ChatAsyncSender::new(&handle).send(4).await.unwrap(), 5);
    let err = AdminAsyncSender::new(&handle).kick(1).unwrap_err();
    assert_eq!(err, RuntimeError::Unavailable { cause: UnavailableCause::NotListed });
}
"##;

/// A protocol on no connection stays beside the sets', on the package's own
/// format, and the crate's page names each set's module and that protocol.
/// Nothing warns, in the code or in its docs.
#[test]
fn a_crate_with_connection_sets_documents_them() {
    let shared = std::env::temp_dir().join(format!("comline-rust-sets-docs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&shared);
    let target = shared.join("target");
    for (label, async_api) in [("sync", false), ("async", true)] {
        let mut req = sets_request("connection_sets_own_wire", async_api);
        req.schemas[0].1.push(legacy_schema("Lonely", Some("comline.call@1")).pop().unwrap());
        // What `Chat` runs on is its sets' to say, whatever the package's
        // default is: it's no lockstep protocol.
        for unit in &mut req.schemas[0].1 {
            let FrozenUnit::Protocol(protocol) = unit else { continue };
            if protocol.name == "Chat" {
                protocol.parameters.retain(|p| !matches!(p, FrozenUnit::Property { name, .. } if name == "envelope"));
                protocol.parameters.push(FrozenUnit::Property {
                    name: "envelope".into(),
                    value: ConfigValue::Str("comline.call@1".into()),
                });
            }
        }
        let dir = write_generated_crate(&shared, label, &req);
        build_and_document(&dir, &target);

        let root = fs::read_to_string(dir.join("src/lib.rs")).unwrap();
        for said in [
            "//! - [`admin_connection`]: `conformance::Chat`, `admin::Admin`, `admin::Alerts`.",
            "//! - [`public_connection`]: `conformance::Chat`, `conformance::Events`.",
            "//! - `conformance::Lonely`: implement the trait",
            "pub mod admin_connection;",
        ] {
            assert!(root.contains(said), "{said}\n{root}");
        }
        assert!(!root.contains("`conformance::Chat`: implement"), "{root}");
        assert!(!root.contains("pub fn serve"), "there's no connection of the whole package\n{root}");
        let schema = fs::read_to_string(dir.join("src/conformance.rs")).unwrap();
        assert!(schema.contains("pub type Format = comline_runtime::format::Packed;"), "{schema}");
    }
    let _ = fs::remove_dir_all(&shared);
}

/// Core refuses the name when a package is compiled; a request built by hand
/// is refused here, in both modes.
#[test]
fn a_schema_named_like_a_sets_module_is_refused() {
    for mode in [Mode::Lib, Mode::Code] {
        let mut req = sets_request("connection_sets", false);
        req.mode = mode;
        req.schemas.push(("admin_connection".into(), vec![]));
        let error = generate_rust(&req).unwrap_err().to_string();
        assert!(error.contains("connection set `admin`"), "{error}");
    }
}

/// Core lets each member of a set state its handshake's policies, and a
/// connection runs one handshake: a set whose members differ is refused rather
/// than generated without its module.
#[test]
fn a_set_whose_protocols_disagree_is_refused() {
    let mut req = sets_request("connection_sets", false);
    let admin = req.connection_sets.iter_mut().find(|set| set.name == "admin").unwrap();
    admin.members[0].handshake.params.insert("functions".into(), "strict".into());
    let error = generate_rust(&req).unwrap_err().to_string();
    assert!(error.contains("different parameters"), "{error}");
}
