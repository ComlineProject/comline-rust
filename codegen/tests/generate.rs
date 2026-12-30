use comline_codegen::{GenerateRequest, Mode, PackageMeta, TargetLanguage};
use comline_codegen_rust::generate_rust;
use comline_core::schema::ir::frozen::types::{Literal, PrimitiveType, TypeRef};
use comline_core::schema::ir::frozen::unit_items;
use comline_core::schema::ir::frozen::unit::{ConfigValue, FrozenArgument, FrozenUnit};

fn code_req(schemas: &[(String, Vec<FrozenUnit>)]) -> GenerateRequest {
    GenerateRequest {
        mode: Mode::Code,
        schemas: schemas.to_vec(),
        package: PackageMeta {
            name: "test".into(),
            version: "0.1.0".into(),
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
    }
}

fn lib_req(schemas: &[(String, Vec<FrozenUnit>)]) -> GenerateRequest {
    GenerateRequest {
        mode: Mode::Lib,
        schemas: schemas.to_vec(),
        package: PackageMeta {
            name: "chat".into(),
            version: "0.3.0".into(),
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
    }
}

/// `units` with `@envelope = "comline.call@1"` on every protocol that names none:
/// the lockstep `Client` / `Server`, now that a connection is the default.
fn lockstep(mut units: Vec<FrozenUnit>) -> Vec<FrozenUnit> {
    for unit in &mut units {
        if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = unit {
            if !parameters
                .iter()
                .any(|p| matches!(p, FrozenUnit::Property { name, .. } if name == "envelope"))
            {
                parameters.push(FrozenUnit::Property {
                    name: "envelope".into(),
                    value: ConfigValue::Str("comline.call@1".into()),
                });
            }
        }
    }
    units
}

fn user_struct() -> FrozenUnit {
    FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: "User".to_string(),
        fields: vec![
            FrozenUnit::Field(unit_items::Field {
                docstring: None,
                parameters: vec![],
                optional: false,
                name: "id".to_string(),
                ty: TypeRef::Primitive(PrimitiveType::S32),
                default: None,
                span: (0, 0),
            }),
            FrozenUnit::Field(unit_items::Field {
                docstring: None,
                parameters: vec![],
                optional: false,
                name: "username".to_string(),
                ty: TypeRef::Primitive(PrimitiveType::String),
                default: None,
                span: (0, 0),
            }),
            FrozenUnit::Field(unit_items::Field {
                docstring: None,
                parameters: vec![],
                optional: false,
                name: "tags".to_string(),
                ty: TypeRef::Array {
                    element: Box::new(TypeRef::Primitive(PrimitiveType::String)),
                    length: None,
                    max: None,
                },
                default: None,
                span: (0, 0),
            }),
        ],
        span: (0, 0),
    })
}

#[test]
fn code_mode_one_file_per_schema() {
    let schemas = vec![("account".to_string(), vec![user_struct()])];
    let files = generate_rust(&code_req(&schemas)).unwrap();

    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path.to_str().unwrap(), "account.rs");

    let src = &files[0].contents;
    assert!(src.contains("pub struct User"));
    assert!(src.contains("pub id: i32"));
    assert!(src.contains("pub username: String"));
    assert!(src.contains("pub tags: Vec<String>"));
}

#[test]
fn code_mode_generates_enum_and_protocol() {
    let enum_unit = FrozenUnit::Enum(unit_items::Enum {
        docstring: None,
        name: "Status".to_string(),
        variants: vec![
            FrozenUnit::EnumVariant("Active".to_string(), (0, 0)),
            FrozenUnit::EnumVariant("Inactive".to_string(), (0, 0)),
        ],
        span: (0, 0),
    });
    let proto = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: "A user service".to_string(),
        name: "UserService".to_string(),
        parameters: vec![],
        functions: vec![FrozenUnit::Function(unit_items::Function {
            docstring: String::new(),
            name: "get_user".to_string(),
            parameters: vec![],
            arguments: vec![FrozenArgument {
                name: "id".to_string(),
                ty: TypeRef::Primitive(PrimitiveType::S32),
                span: (0, 0),
                parameters: vec![],
            }],
            _return: Some(TypeRef::Named("User".to_string())),
            throws: vec![],
            span: (0, 0),
        })],
        span: (0, 0),
    });

    let schemas = vec![("account".to_string(), lockstep(vec![enum_unit, proto]))];
    let src = generate_rust(&code_req(&schemas))
        .unwrap()
        .remove(0)
        .contents;

    assert!(src.contains("pub enum Status"));
    assert!(src.contains("Active,"));
    // provider trait: `&self`, a `Result`, a per-function error enum
    assert!(src.contains("pub trait UserService {"));
    assert!(src
        .contains("fn get_user(&self, id: i32) -> Result<User, Fault<UserServiceGetUserError>>;"));
    // params struct + the runtime imports + the call table
    assert!(src.contains("use comline_runtime::client::Client;"));
    assert!(src.contains("pub struct UserServiceGetUserParams {"));
    assert!(src.contains("pub id: i32,"));
    assert!(src.contains(r#"pub const USER_SERVICE_CALLS: &[&str] = &["get_user"];"#));
    // dispatcher + client stub
    assert!(src.contains("impl<S: UserService> Dispatch for UserServiceDispatcher<S>"));
    assert!(src.contains("impl<T: Transport, W: WireFormat, O: Observer> UserServiceClient<T, W, O>"));
    assert!(src.contains("impl<T: Transport, W: WireFormat> UserServiceClient<T, W>"));
    assert!(src.contains(
        "pub fn get_user(&mut self, id: i32) -> Result<User, CallError<UserServiceGetUserError>>"
    ));
    // handshake: an IR fingerprint + connect / serve helpers
    assert!(src.contains("pub const IR_HASH: u64 = 0x"));
    assert!(src.contains(
        "pub fn connect_with_format(transport: T, format: W) -> Result<Self, RuntimeError>"
    ));
    assert!(src.contains("Ok(Self(Client::connect(transport, format, IR_HASH)?))"));
    assert!(src.contains("impl<S: UserService> UserServiceDispatcher<S> {"));
    assert!(src.contains(
        "pub fn serve<T: Transport>(self, transport: &mut T) -> Result<(), RuntimeError> {"
    ));
    assert!(src.contains(
        "pub fn serve_with_format<T: Transport, W: WireFormat>(self, transport: &mut T, format: W)"
    ));
    assert!(src.contains("Server::new(self, format).serve(transport, IR_HASH)"));
}

#[test]
fn code_mode_emits_a_type_alias_and_fields_reference_it_by_name() {
    let alias = FrozenUnit::TypeAlias(unit_items::TypeAlias {
        docstring: None,
        parameters: vec![],
        name: "UserId".to_string(),
        target: TypeRef::Primitive(PrimitiveType::U64),
        span: (0, 0),
    });
    let user = FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: "Greeting".to_string(),
        fields: vec![FrozenUnit::Field(unit_items::Field {
            docstring: None,
            parameters: vec![],
            optional: false,
            name: "sender".to_string(),
            ty: TypeRef::Named("UserId".to_string()),
            default: None,
            span: (0, 0),
        })],
        span: (0, 0),
    });

    let schemas = vec![("account".to_string(), vec![alias, user])];
    let src = generate_rust(&code_req(&schemas))
        .unwrap()
        .remove(0)
        .contents;

    assert!(src.contains("pub type UserId = u64;"), "got: {src}");
    assert!(src.contains("pub sender: UserId,"), "got: {src}");
}

#[test]
fn a_schema_without_a_protocol_has_no_ir_hash() {
    let schemas = vec![("plain".to_string(), vec![user_struct()])];
    let src = generate_rust(&code_req(&schemas))
        .unwrap()
        .remove(0)
        .contents;
    assert!(!src.contains("IR_HASH"));
    assert!(!src.contains("comline_runtime"));
}

#[test]
fn protocol_errors_map_to_ordinals_and_a_union() {
    // error Rejected { why: str }  (ordinal 0)
    let rejected = FrozenUnit::Error(unit_items::Error {
        docstring: None,
        parameters: vec![],
        ordinal: 0,
        imported_from: None,
        name: "Rejected".to_string(),
        message: "no".to_string(),
        fields: vec![FrozenUnit::Field(unit_items::Field {
            docstring: None,
            parameters: vec![],
            optional: false,
            name: "why".to_string(),
            ty: TypeRef::Primitive(PrimitiveType::String),
            default: None,
            span: (0, 0),
        })],
        span: Some((0, 0)),
        message_span: None,
        uninterpolated: vec![],
    });
    let proto = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: "Chat".to_string(),
        parameters: vec![],
        name: "Chat".to_string(),
        functions: vec![
            // request/response with an empty ack (`-> ()`), and a `!`
            FrozenUnit::Function(unit_items::Function {
                docstring: String::new(),
                name: "send".to_string(),
                parameters: vec![],
                arguments: vec![FrozenArgument {
                    name: "body".to_string(),
                    ty: TypeRef::Primitive(PrimitiveType::String),
                    span: (0, 0),
                    parameters: vec![],
                }],
                _return: Some(TypeRef::Unit),
                throws: vec![0],
                span: (0, 0),
            }),
            FrozenUnit::Function(unit_items::Function {
                docstring: String::new(),
                name: "ping".to_string(),
                parameters: vec![],
                arguments: vec![],
                _return: Some(TypeRef::Unit),
                throws: vec![],
                span: (0, 0),
            }),
            // one-way: no `->` at all
            FrozenUnit::Function(unit_items::Function {
                docstring: String::new(),
                name: "poke".to_string(),
                parameters: vec![],
                arguments: vec![FrozenArgument {
                    name: "note".to_string(),
                    ty: TypeRef::Primitive(PrimitiveType::String),
                    span: (0, 0),
                    parameters: vec![],
                }],
                _return: None,
                throws: vec![], // a `!` on a one-way fn is dropped
                span: (0, 0),
            }),
        ],
        span: (0, 0),
    });

    let schemas = vec![("chat".to_string(), lockstep(vec![rejected, proto]))];
    let src = generate_rust(&code_req(&schemas))
        .unwrap()
        .remove(0)
        .contents;

    // the error struct
    assert!(src.contains("pub struct Rejected {"));
    // per-function enum from the throw ordinal
    assert!(src.contains("pub enum ChatSendError {\n    Rejected(Rejected),\n}"));
    // A non-throwing request/response function names the never type instead
    // of minting an uninhabited enum of its own.
    assert!(src.contains("pub type ChatPingError = ::core::convert::Infallible;"));
    assert!(!src.contains("pub enum ChatPingError"));
    // per-protocol union + From impl
    assert!(src.contains("pub enum ChatError {\n    Rejected(Rejected),\n}"));
    assert!(src.contains("impl From<ChatSendError> for ChatError"));
    // dispatcher records the error at its ordinal on the envelope-agnostic Reply
    assert!(src.contains("reply.err(0u16, &body);"));
    assert!(src.contains("reply.ok(&body);"));
    assert!(src.contains("fn calls(&self) -> &'static [&'static str] {"));
    // client maps that ordinal back
    assert!(src.contains("Outcome::Err { id: 0u16, body } =>"));
    // `-> ()` (Unit) is request/response with an empty ack
    assert!(src.contains("fn ping(&self) -> Result<(), Fault<ChatPingError>>;"));
    // both addresses on the wire; the envelope picks
    assert!(src.contains(r#"self.0.call(Call::new(1, "ping"), &())"#));
    // a `str` arg is borrowed
    assert!(src.contains("fn send(&self, body: &str) -> Result<(), Fault<ChatSendError>>;"));
    assert!(src.contains(
        "pub struct ChatSendParams<'a> {\n    #[serde(borrow)]\n    pub body: &'a str,\n}"
    ));
    assert!(
        src.contains("pub fn send(&mut self, body: &str) -> Result<(), CallError<ChatSendError>>")
    );

    // Every request/response arm can answer with a fault, including the one
    // whose error type is uninhabited.
    assert!(src.contains("Err(Fault::Internal) => reply.fault(),"));
    assert!(src.contains("Err(Fault::App(never)) => match never {},"));
    assert!(src.contains("Err(Fault::App(ChatSendError::Rejected(e))) => {"));
    // and the client turns a peer's fault back into a runtime error
    assert!(src.contains("Outcome::Fault => Err(CallError::Runtime(RuntimeError::Provider)),"));

    // the `message` the schema requires is what `Display` renders
    assert!(src.contains("impl core::fmt::Display for Rejected {"));
    assert!(src.contains("impl core::fmt::Display for ChatSendError {"));
    // the union delegates to the error struct's own rendering
    assert!(src.contains("ChatError::Rejected(e) => e.fmt(f),"));

    // one-way `poke`: no error enum, a plain trait method, a `notify` client
    assert!(!src.contains("ChatPokeError"));
    assert!(src.contains("fn poke(&self, note: &str);"));
    assert!(src.contains("pub fn poke(&mut self, note: &str) -> Result<(), RuntimeError> {"));
    assert!(src.contains(r#"self.0.notify(Call::new(2, "poke"), &ChatPokeParams { note })"#));
}

#[test]
fn timeout_ms_annotation_emits_call_with_timeout() {
    let proto = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: "Api".to_string(),
        parameters: vec![],
        name: "Api".to_string(),
        functions: vec![
            // @timeout_ms = 2500
            FrozenUnit::Function(unit_items::Function {
                docstring: String::new(),
                name: "slow".to_string(),
                parameters: vec![FrozenUnit::Property {
                    name: "timeout_ms".to_string(),
                    value: ConfigValue::Integer(2500),
                }],
                arguments: vec![],
                _return: Some(TypeRef::Primitive(PrimitiveType::U32)),
                throws: vec![],
                span: (0, 0),
            }),
            // no annotation
            FrozenUnit::Function(unit_items::Function {
                docstring: String::new(),
                name: "fast".to_string(),
                parameters: vec![],
                arguments: vec![],
                _return: Some(TypeRef::Primitive(PrimitiveType::U32)),
                throws: vec![],
                span: (0, 0),
            }),
        ],
        span: (0, 0),
    });
    let schemas = vec![("api".to_string(), lockstep(vec![proto]))];
    let src = generate_rust(&code_req(&schemas))
        .unwrap()
        .remove(0)
        .contents;

    assert!(src.contains(
        r#"self.0.call_with_timeout(Call::new(0, "slow"), &(), core::time::Duration::from_millis(2500))?;"#
    ));
    assert!(src.contains(r#"self.0.call(Call::new(1, "fast"), &())?;"#));
}

#[test]
fn envelope_annotation_selects_jsonrpc_for_the_connect_and_serve_helpers() {
    // @envelope = "jsonrpc" protocol Rpc { function now() -> u32; }
    let proto = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: "Rpc".to_string(),
        parameters: vec![FrozenUnit::Property {
            name: "envelope".to_string(),
            value: ConfigValue::Str("jsonrpc".into()),
        }],
        name: "Rpc".to_string(),
        functions: vec![FrozenUnit::Function(unit_items::Function {
            docstring: String::new(),
            name: "now".to_string(),
            parameters: vec![],
            arguments: vec![],
            _return: Some(TypeRef::Primitive(PrimitiveType::U32)),
            throws: vec![],
            span: (0, 0),
        })],
        span: (0, 0),
    });
    let schemas = vec![("rpc".to_string(), vec![proto])];
    let src = generate_rust(&code_req(&schemas))
        .unwrap()
        .remove(0)
        .contents;

    // the runtime reads the envelope's name itself, so the trait isn't imported
    assert!(!src.contains("\n    Envelope,\n"));
    // the client wraps a `Client` pinned to the JSON-RPC envelope
    // (imported, not spelled out in every signature)
    assert!(src.contains("use comline_runtime::envelope::JsonRpcEnvelope;\n"), "{src}");
    assert!(src.contains("pub struct RpcClient<T, W, O = DefaultObserver>(pub Client<T, W, JsonRpcEnvelope, O>);"));
    // connect / serve pass the envelope explicitly
    assert!(src.contains("let envelope = JsonRpcEnvelope;"));
    assert!(src
        .contains("Ok(Self(Client::connect_with_envelope(transport, format, envelope, IR_HASH)?))"));
    assert!(src.contains("Server::with_envelope(self, format, envelope).serve(transport, IR_HASH)"));
    // the datagram default never appears for an all-JSON-RPC schema
    assert!(!src.contains("Call1Envelope"));
    assert!(!src.contains("Client::connect(transport, format, IR_HASH)"));
}

/// A protocol with no `@envelope` of its own, plus a plain (annotated) one for
/// contrast.
fn one_plain_protocol(name: &str) -> Vec<FrozenUnit> {
    vec![FrozenUnit::Protocol(unit_items::Protocol {
        docstring: name.to_string(),
        parameters: vec![],
        name: name.to_string(),
        functions: vec![FrozenUnit::Function(unit_items::Function {
            docstring: String::new(),
            name: "now".to_string(),
            parameters: vec![],
            arguments: vec![],
            _return: Some(TypeRef::Primitive(PrimitiveType::U32)),
            throws: vec![],
            span: (0, 0),
        })],
        span: (0, 0),
    })]
}

#[test]
fn an_unknown_wire_format_is_an_error() {
    let schemas = vec![("rpc".to_string(), one_plain_protocol("Rpc"))];
    let req = GenerateRequest {
        wire_format: "packed".into(),
        ..code_req(&schemas)
    };
    let error = generate_rust(&req).unwrap_err();
    assert_eq!(
        error.to_string(),
        "wire entry `packed` has no rust mapping in the request: map it in comline.toml, as \
         `wire = { \"packed\" = \"<type>\" }`"
    );
}

/// A protocol over `envelope`, a namespaced one nothing in this crate knows.
fn acme_protocol(envelope: &str) -> Vec<FrozenUnit> {
    let mut units = one_plain_protocol("Lines");
    if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = &mut units[0] {
        parameters.push(FrozenUnit::Property {
            name: "envelope".into(),
            value: ConfigValue::Str(envelope.into()),
        });
    }
    units
}

fn acme(ty: &str) -> comline_codegen::protocol::WireMapping {
    comline_codegen::protocol::WireMapping {
        type_path: ty.into(),
        package: Some("acme-encodings".into()),
        version: Some("0.2".into()),
        ..Default::default()
    }
}

/// A third party's envelope, by what its mapping says its profile states.
fn stating(grammar: Option<&str>, calls: &str) -> comline_codegen::protocol::WireMapping {
    comline_codegen::protocol::WireMapping {
        grammar: grammar.map(str::to_string),
        calls: Some(calls.to_string()),
        ..acme("acme_encodings::LinesEnvelope")
    }
}

#[test]
fn a_third_party_envelope_writing_json_encodes_with_json() {
    let schemas = vec![("lines".to_string(), acme_protocol("com.acme.lines@1"))];
    let source = |grammar| {
        let mut req = lib_req(&schemas);
        req.wire
            .insert("com.acme.lines@1".into(), stating(grammar, "by_index"));
        let files = generate_rust(&req).unwrap();
        files
            .iter()
            .find(|f| f.path.to_str() == Some("src/lines.rs"))
            .unwrap()
            .contents
            .clone()
    };
    let json = comline_codegen::wire::official_for("rust")["json@1"]
        .type_path
        .clone();
    let writes_json = source(Some("json"));
    assert!(writes_json.contains(&json), "{writes_json}");
    assert!(!writes_json.contains("pub type Format"), "{writes_json}");
    let opaque = source(None);
    assert!(opaque.contains("pub type Format"), "{opaque}");
}

#[test]
fn a_third_party_envelope_naming_its_calls_takes_method_names() {
    let mut units = one_plain_protocol("Lines");
    if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = &mut units[0] {
        parameters.push(FrozenUnit::Property {
            name: "provider".into(),
            value: ConfigValue::Name("Client".into()),
        });
        parameters.push(FrozenUnit::Property {
            name: "envelope".into(),
            value: ConfigValue::Dict(vec![
                ("name".into(), ConfigValue::Str("com.acme.lines@1".into())),
                ("method_names".into(), ConfigValue::Name("qualified".into())),
            ]),
        });
    }
    let schemas = vec![("lines".to_string(), units)];
    let mut req = lib_req(&schemas);
    req.wire
        .insert("com.acme.lines@1".into(), stating(None, "by_name"));
    let files = generate_rust(&req).unwrap();
    let source = &files
        .iter()
        .find(|f| f.path.to_str() == Some("src/lines.rs"))
        .unwrap()
        .contents;
    assert!(source.contains("lines.Lines/"), "{source}");
}

#[test]
fn an_unmapped_envelope_is_an_error_not_a_fallback() {
    let schemas = vec![("lines".to_string(), acme_protocol("com.acme.lines@1"))];
    let error = generate_rust(&code_req(&schemas)).unwrap_err().to_string();
    assert!(
        error.starts_with("wire entry `com.acme.lines@1` has no rust mapping in the request"),
        "{error}"
    );
}

#[test]
fn a_third_party_envelope_and_format_use_their_mapped_types() {
    let schemas = vec![("lines".to_string(), acme_protocol("com.acme.lines@1"))];
    let mut req = GenerateRequest {
        wire_format: "com.acme.cbor@1".into(),
        ..lib_req(&schemas)
    };
    req.wire.insert(
        "com.acme.lines@1".into(),
        acme("acme_encodings::LinesEnvelope"),
    );
    req.wire
        .insert("com.acme.cbor@1".into(), acme("acme_encodings::Cbor"));
    let files = generate_rust(&req).unwrap();
    let file = |path: &str| {
        &files
            .iter()
            .find(|f| f.path.to_str() == Some(path))
            .unwrap()
            .contents
    };
    let lib = file("src/lines.rs");
    assert!(
        lib.contains("pub type Format = acme_encodings::Cbor;"),
        "{lib}"
    );
    assert!(lib.contains("use acme_encodings::LinesEnvelope;\n"), "{lib}");
    assert!(lib.contains("let envelope = LinesEnvelope;"), "{lib}");
    assert!(lib.contains("Client<T, W, LinesEnvelope, O>"), "{lib}");
    // `lib` output depends on the crate the mapping names, once.
    let manifest = file("Cargo.toml");
    assert_eq!(
        manifest.matches("acme-encodings = \"0.2\"\n").count(),
        1,
        "{manifest}"
    );
}

/// A connection protocol that runs `handshake`, a namespaced one.
fn hello_protocol(handshake: &str) -> Vec<FrozenUnit> {
    let mut units = one_plain_protocol("Link");
    if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = &mut units[0] {
        parameters.push(FrozenUnit::Property {
            name: "handshake".into(),
            value: ConfigValue::Str(handshake.into()),
        });
    }
    units
}

#[test]
fn an_unmapped_handshake_is_an_error_not_a_fallback() {
    let schemas = vec![("link".to_string(), hello_protocol("com.acme.hello@1"))];
    let error = generate_rust(&code_req(&schemas)).unwrap_err().to_string();
    assert!(
        error.starts_with("wire entry `com.acme.hello@1` has no rust mapping in the request"),
        "{error}"
    );
}

/// On an async connection a namespaced handshake runs through the builder's
/// `accept` / `connect`, set up from the caller's options: never quietly as
/// `comline.handshake@1`.
#[test]
fn a_third_party_handshake_on_an_async_connection_runs_through_the_builder() {
    let schemas = vec![("link".to_string(), hello_protocol("com.acme.hello@1"))];
    let mut req = GenerateRequest {
        async_api: true,
        ..lib_req(&schemas)
    };
    req.wire
        .insert("com.acme.hello@1".into(), acme("acme_encodings::Hello"));
    let files = generate_rust(&req).unwrap();
    let file = |end: &str| {
        &files
            .iter()
            .find(|f| f.path.ends_with(end))
            .unwrap()
            .contents
    };
    let (lib, link) = (file("src/lib.rs"), file("src/link.rs"));
    assert!(
        lib.contains(
            "comline_runtime::connection::AsyncConnection::builder(transport, Format::default(), \
             comline_runtime::contract::Call2Envelope)\n"
        ),
        "{lib}"
    );
    for side in ["accept", "connect"] {
        let open = format!("builder.{side}(&mut acme_encodings::Hello, CONNECTION_IR_HASH).await?");
        assert!(lib.contains(&open), "{lib}");
        assert!(lib.contains(&format!("{side}_on(builder(transport).options(options)")), "{lib}");
    }
    assert!(
        !lib.contains("AsyncConnection::accept(") && !lib.contains("AsyncConnection::connect("),
        "{lib}"
    );
    assert!(
        link.contains("`AsyncConnection::accept_with(transport, format, comline_runtime::contract::Call2Envelope, &mut acme_encodings::Hello, CONNECTION_IR_HASH)`"),
        "{link}"
    );
}

#[test]
fn official_mappings_add_no_dependency_of_their_own() {
    let schemas = vec![("rpc".to_string(), one_plain_protocol("Rpc"))];
    let files = generate_rust(&lib_req(&schemas)).unwrap();
    let manifest = &files
        .iter()
        .find(|f| f.path.to_str() == Some("Cargo.toml"))
        .unwrap()
        .contents;
    assert_eq!(manifest.matches("comline-runtime").count(), 1, "{manifest}");
}

/// `@envelope = "comline.call@1"` (`comline.call@1`): the lockstep `Client` / `Server`,
/// which encode with the package's `Format` unless told otherwise.
#[test]
fn datagram1_keeps_the_lockstep_client_and_server() {
    let mut units = one_plain_protocol("Rpc");
    if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = &mut units[0] {
        parameters.push(FrozenUnit::Property {
            name: "envelope".to_string(),
            value: ConfigValue::Str("comline.call@1".into()),
        });
    }
    let schemas = vec![("rpc".to_string(), units)];
    let src = generate_rust(&code_req(&schemas))
        .unwrap()
        .remove(0)
        .contents;

    assert!(!src.contains("JsonRpcEnvelope"));
    assert!(!src.contains(" Envelope,")); // trait not imported
    assert!(
        src.contains("pub type Format = comline_runtime::format::Packed;"),
        "{src}"
    );
    // The default envelope is named all the same: the observer comes after it.
    assert!(src.contains("pub struct RpcClient<T, W, O = DefaultObserver>(pub Client<T, W, Call1Envelope, O>);"));
    assert!(
        src.contains("        self.serve_with_format(transport, Format::default())\n"),
        "{src}"
    );
    assert!(src.contains("Server::new(self, format).serve(transport, IR_HASH)"));
    assert!(
        src.contains("impl<T: Transport> RpcClient<T, Format> {"),
        "{src}"
    );
    assert!(
        src.contains("        Self::connect_with_format(transport, Format::default())\n"),
        "{src}"
    );
    assert!(src.contains("Ok(Self(Client::connect(transport, format, IR_HASH)?))"));

    let msgpack = GenerateRequest {
        wire_format: "msgpack@1".into(),
        ..code_req(&schemas)
    };
    let src = generate_rust(&msgpack).unwrap().remove(0).contents;
    assert!(
        src.contains("pub type Format = comline_runtime::format::MsgPack;"),
        "{src}"
    );
}

/// Params that don't decode: the reply records why (comline-rust#196), which
/// stays on this side. The caller hears a fault, or for a one-way call, which
/// has no response frame, nothing.
#[test]
fn a_dispatcher_keeps_why_it_refused_params() {
    let function = |name: &str, one_way: bool| {
        FrozenUnit::Function(unit_items::Function {
            docstring: String::new(),
            name: name.to_string(),
            parameters: vec![],
            arguments: vec![FrozenArgument {
                name: "topic".to_string(),
                ty: TypeRef::Primitive(PrimitiveType::String),
                span: (0, 0),
                parameters: vec![],
            }],
            _return: (!one_way).then_some(TypeRef::Unit),
            throws: vec![],
            span: (0, 0),
        })
    };
    let source = |functions: Vec<FrozenUnit>, on_connection: bool, async_api: bool| {
        let units = vec![FrozenUnit::Protocol(unit_items::Protocol {
            docstring: "Bus".to_string(),
            parameters: vec![],
            name: "Bus".to_string(),
            functions,
            span: (0, 0),
        })];
        let units = if on_connection { units } else { lockstep(units) };
        let schemas = vec![("bus".to_string(), units)];
        let req = GenerateRequest { async_api, ..code_req(&schemas) };
        generate_rust(&req)
            .unwrap()
            .into_iter()
            .find(|f| f.path.ends_with("bus.rs"))
            .unwrap()
            .contents
    };
    let recorded = |how: &str| {
        format!(
            "                    Err(error) => {{\n                        reply.{how}(error);\n\
             \x20                       return Ok(());\n                    }}\n"
        )
    };

    for on_connection in [false, true] {
        let src = source(vec![function("ask", false), function("emit", true)], on_connection, false);
        assert_eq!(src.matches(&recorded("failed")).count(), 1, "{src}");
        assert_eq!(src.matches(&recorded("dropped")).count(), 1, "{src}");
        assert!(!src.contains("Err(_)"), "{src}");

        // One-way calls only: `reply` is used all the same.
        let src = source(vec![function("emit", true)], on_connection, false);
        assert!(src.contains(&recorded("dropped")), "{src}");
        assert!(!src.contains("_reply"), "{src}");
    }

    // Async, the answer returned says it.
    let src = source(vec![function("ask", false), function("emit", true)], true, true);
    assert!(src.contains("Err(error) => return Ok(Answer::failed(error)),"), "{src}");
    assert!(src.contains("Err(error) => return Ok(Answer::dropped(error)),"), "{src}");
    assert!(!src.contains("Err(_)"), "{src}");
}

#[test]
fn lib_mode_emits_a_crate() {
    let schemas = vec![
        ("account".to_string(), vec![user_struct()]),
        ("billing".to_string(), vec![]),
    ];
    let files = generate_rust(&lib_req(&schemas)).unwrap();

    let by_path = |p: &str| files.iter().find(|f| f.path.to_str().unwrap() == p);

    let cargo = &by_path("Cargo.toml").expect("Cargo.toml").contents;
    assert!(cargo.contains("name = \"chat\""));
    assert!(cargo.contains("version = \"0.3.0\""));
    assert!(cargo.contains("edition = \"2024\""));
    assert!(cargo.contains("autobins = false"));
    assert!(cargo.contains("serde = { version = \"1\", features = [\"derive\"] }"));

    let lib = &by_path("src/lib.rs").expect("src/lib.rs").contents;
    assert!(lib.contains("pub mod account;"));
    assert!(lib.contains("pub mod billing;"));

    assert!(by_path("src/account.rs")
        .expect("src/account.rs")
        .contents
        .contains("pub struct User"));
    assert!(by_path("src/billing.rs").is_some());
}

#[test]
fn lib_mode_nests_a_single_level() {
    let schemas = vec![("account/user".to_string(), vec![user_struct()])];
    let files = generate_rust(&lib_req(&schemas)).unwrap();
    let by_path = |p: &str| files.iter().find(|f| f.path.to_str().unwrap() == p);

    let lib = &by_path("src/lib.rs").expect("src/lib.rs").contents;
    assert!(lib.contains("pub mod account;"));

    let account = &by_path("src/account.rs").expect("src/account.rs").contents;
    assert!(account.contains("pub mod user;"));
    // `account` is purely a grouping namespace here - its own file must
    // not also carry `user`'s generated code.
    assert!(!account.contains("pub struct User"));

    let user = &by_path("src/account/user.rs")
        .expect("src/account/user.rs")
        .contents;
    assert!(user.contains("pub struct User"));
}

#[test]
fn lib_mode_nests_multiple_schemas_under_one_namespace() {
    // The actual case that motivated this: comline-core's embedded std
    // merges as `std/validators`, `std/http`, ... under one dependency.
    let schemas = vec![
        ("std/validators".to_string(), vec![user_struct()]),
        ("std/http".to_string(), vec![]),
    ];
    let files = generate_rust(&lib_req(&schemas)).unwrap();
    let by_path = |p: &str| files.iter().find(|f| f.path.to_str().unwrap() == p);

    assert!(by_path("src/lib.rs")
        .unwrap()
        .contents
        .contains("pub mod std;"));

    let std_mod = &by_path("src/std.rs").expect("src/std.rs").contents;
    assert!(std_mod.contains("pub mod http;"));
    assert!(std_mod.contains("pub mod validators;"));

    assert!(by_path("src/std/validators.rs")
        .expect("src/std/validators.rs")
        .contents
        .contains("pub struct User"));
    assert!(by_path("src/std/http.rs").is_some());
}

#[test]
fn lib_mode_nests_multiple_levels() {
    let schemas = vec![("a/b/c".to_string(), vec![user_struct()])];
    let files = generate_rust(&lib_req(&schemas)).unwrap();
    let by_path = |p: &str| files.iter().find(|f| f.path.to_str().unwrap() == p);

    assert!(by_path("src/lib.rs")
        .unwrap()
        .contents
        .contains("pub mod a;"));
    assert!(by_path("src/a.rs").unwrap().contents.contains("pub mod b;"));
    assert!(by_path("src/a/b.rs")
        .unwrap()
        .contents
        .contains("pub mod c;"));
    assert!(by_path("src/a/b/c.rs")
        .unwrap()
        .contents
        .contains("pub struct User"));
}

#[test]
fn lib_mode_rejects_a_namespace_thats_both_a_schema_and_a_parent() {
    // `account` would need its own file to be *both* its generated code
    // and `pub mod user;` - nowhere for one of them to go.
    let schemas = vec![
        ("account".to_string(), vec![user_struct()]),
        ("account/user".to_string(), vec![]),
    ];
    let err = generate_rust(&lib_req(&schemas)).unwrap_err().to_string();
    assert!(err.contains("account"), "{err}");
}

/// `src/lib.rs` is the crate root this mode writes first; a schema of the
/// same name was emitted straight over it, taking the whole `pub mod` tree
/// with it and leaving a crate whose modules had all vanished. Core refuses
/// the name when a package is compiled, but `GenerateRequest` is public, so a
/// caller building one by hand gets told rather than silently wrecked.
#[test]
fn lib_mode_rejects_a_schema_named_lib() {
    let schemas = vec![("lib".to_string(), vec![user_struct()])];
    let err = generate_rust(&lib_req(&schemas)).unwrap_err().to_string();
    assert!(err.contains("crate root"), "{err}");
}

/// The same clobbering, one level down and previously unguarded: `lib/foo`
/// makes `lib` a *grouping* node, whose own module file is `src/lib.rs` -
/// so the `pub mod foo;` tree is written over the crate root just as a
/// schema named `lib` was.
///
/// Core refuses this too - `reserved_in_namespace` checks *every* segment,
/// so `lib/foo.ids` never reaches a generator from a real project. This is
/// the same defence-in-depth as the `lib` case above: `GenerateRequest` is a
/// public contract, and a caller building one by hand gets told rather than
/// silently wrecked. Checking a namespace's first segment rather than the
/// whole of it is what closes it, for both targets at once.
#[test]
fn lib_mode_rejects_a_schema_nested_under_lib() {
    let schemas = vec![("lib/foo".to_string(), vec![user_struct()])];
    let err = generate_rust(&lib_req(&schemas)).unwrap_err().to_string();
    assert!(err.contains("crate root"), "{err}");
}

/// The target declares its toolchain; the manifest should say so rather
/// than leaving a consumer to discover the toolchain by failing to build.
#[test]
fn lib_mode_records_the_declared_toolchain() {
    let schemas = vec![("chat".to_string(), vec![user_struct()])];
    let req = GenerateRequest {
        target: TargetLanguage {
            language: "rust".into(),
            version: "1.88.0".into(),
        },
        ..lib_req(&schemas)
    };
    let files = generate_rust(&req).unwrap();
    let manifest = &files
        .iter()
        .find(|f| f.path.to_str() == Some("Cargo.toml"))
        .expect("a lib build has a manifest")
        .contents;
    assert!(manifest.contains("rust-version = \"1.88.0\""), "{manifest}");
    // And every schema file names the range it's for, where a reader looks.
    let chat = &files
        .iter()
        .find(|f| f.path.to_str() == Some("src/chat.rs"))
        .expect("the schema's module")
        .contents;
    assert!(
        chat.starts_with(
            "// Generated by Comline\n// For Rust 1.88.0 or later; verified up to 1.99.\n"
        ),
        "{chat}"
    );
}

/// `main` imports and uses `Shared`, declared over in the `shared` schema -
/// core already expands `use shared::Shared;` into this exact leaf
/// `FrozenUnit::Import` before it ever reaches the generator.
fn cross_namespace_schemas() -> Vec<(String, Vec<FrozenUnit>)> {
    let main_schema = vec![
        FrozenUnit::Import(unit_items::Import { path: "shared::Shared".to_string(), alias: None, span: (0, 0) }),
        FrozenUnit::Struct(unit_items::Struct {
            docstring: None,
            parameters: vec![],
            name: "Outer".to_string(),
            fields: vec![FrozenUnit::Field(unit_items::Field {
                docstring: None,
                parameters: vec![],
                optional: false,
                name: "value".to_string(),
                ty: TypeRef::Named("Shared".to_string()),
                default: None,
                span: (0, 0),
            })],
            span: (0, 0),
        }),
    ];
    let shared_schema = vec![FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: "Shared".to_string(),
        fields: vec![FrozenUnit::Field(unit_items::Field {
            docstring: None,
            parameters: vec![],
            optional: false,
            name: "n".to_string(),
            ty: TypeRef::Primitive(PrimitiveType::U32),
            default: None,
            span: (0, 0),
        })],
        span: (0, 0),
    })];
    vec![
        ("main".to_string(), main_schema),
        ("shared".to_string(), shared_schema),
    ]
}

#[test]
fn code_mode_qualifies_a_cross_namespace_field_type() {
    let schemas = cross_namespace_schemas();
    let files = generate_rust(&code_req(&schemas)).unwrap();
    let main_rs = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "main.rs")
        .unwrap()
        .contents;
    assert!(
        main_rs.contains("pub value: crate::shared::Shared,"),
        "got: {main_rs}"
    );
}

#[test]
fn lib_mode_qualifies_a_cross_namespace_field_type_consistently_with_module_tree() {
    let schemas = cross_namespace_schemas();
    let files = generate_rust(&lib_req(&schemas)).unwrap();
    let by_path = |p: &str| files.iter().find(|f| f.path.to_str().unwrap() == p);

    let main_rs = &by_path("src/main.rs").unwrap().contents;
    assert!(
        main_rs.contains("pub value: crate::shared::Shared,"),
        "got: {main_rs}"
    );
    // The qualified path's namespace segment must be the same one
    // `ModuleTree` declared a `pub mod` for.
    assert!(by_path("src/lib.rs")
        .unwrap()
        .contents
        .contains("pub mod shared;"));
}

#[test]
fn a_same_schema_local_reference_stays_bare() {
    let schemas = vec![("account".to_string(), vec![user_struct()])];
    let src = generate_rust(&code_req(&schemas))
        .unwrap()
        .remove(0)
        .contents;
    assert!(
        !src.contains("crate::"),
        "a local reference must not be qualified: {src}"
    );
}

/// `main` imports and uses `Request`, declared over in `std/http` - the
/// real namespace shape `package::stdlib::used_by` prefixes std's own
/// schemas with when merging them into a consumer's schema list.
fn std_reference_schemas() -> Vec<(String, Vec<FrozenUnit>)> {
    let main_schema = vec![
        FrozenUnit::Import(unit_items::Import { path: "std::http::Request".to_string(), alias: None, span: (0, 0) }),
        FrozenUnit::Struct(unit_items::Struct {
            docstring: None,
            parameters: vec![],
            name: "Outer".to_string(),
            fields: vec![FrozenUnit::Field(unit_items::Field {
                docstring: None,
                parameters: vec![],
                optional: false,
                name: "request".to_string(),
                ty: TypeRef::Named("Request".to_string()),
                default: None,
                span: (0, 0),
            })],
            span: (0, 0),
        }),
    ];
    let std_http_schema = vec![FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: "Request".to_string(),
        fields: vec![FrozenUnit::Field(unit_items::Field {
            docstring: None,
            parameters: vec![],
            optional: false,
            name: "uri".to_string(),
            ty: TypeRef::Primitive(PrimitiveType::String),
            default: None,
            span: (0, 0),
        })],
        span: (0, 0),
    })];
    vec![
        ("main".to_string(), main_schema),
        ("std/http".to_string(), std_http_schema),
    ]
}

fn external_std_code_req(schemas: &[(String, Vec<FrozenUnit>)]) -> GenerateRequest {
    GenerateRequest {
        external_std: true,
        ..code_req(schemas)
    }
}

fn external_std_lib_req(schemas: &[(String, Vec<FrozenUnit>)]) -> GenerateRequest {
    GenerateRequest {
        external_std: true,
        ..lib_req(schemas)
    }
}

#[test]
fn external_std_off_is_unchanged_from_today() {
    let schemas = std_reference_schemas();
    let files = generate_rust(&code_req(&schemas)).unwrap();
    assert!(files
        .iter()
        .any(|f| f.path.to_str().unwrap() == "std/http.rs"));
    let main_rs = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "main.rs")
        .unwrap()
        .contents;
    assert!(
        main_rs.contains("pub request: crate::std::http::Request,"),
        "got: {main_rs}"
    );
    assert!(!main_rs.contains("comline_std"));
}

#[test]
fn external_std_filters_stds_own_file_and_qualifies_the_reference_in_code_mode() {
    let schemas = std_reference_schemas();
    let files = generate_rust(&external_std_code_req(&schemas)).unwrap();
    assert!(
        !files
            .iter()
            .any(|f| f.path.to_str().unwrap() == "std/http.rs"),
        "std's own file should not be emitted when external_std is on"
    );
    let main_rs = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "main.rs")
        .unwrap()
        .contents;
    assert!(
        main_rs.contains("pub request: comline_std::http::Request,"),
        "got: {main_rs}"
    );
    assert!(
        main_rs.contains("// comline_std = { git ="),
        "code mode has no manifest to add the dependency to - it should say so: {main_rs}"
    );
}

#[test]
fn external_std_adds_the_comline_std_dependency_in_lib_mode() {
    let schemas = std_reference_schemas();
    let files = generate_rust(&external_std_lib_req(&schemas)).unwrap();
    let by_path = |p: &str| files.iter().find(|f| f.path.to_str().unwrap() == p);

    assert!(
        by_path("src/std/http.rs").is_none(),
        "std's own file should not be emitted when external_std is on"
    );
    let cargo_toml = &by_path("Cargo.toml").unwrap().contents;
    assert!(
        cargo_toml.contains("comline_std = { git ="),
        "got: {cargo_toml}"
    );
    let main_rs = &by_path("src/main.rs").unwrap().contents;
    assert!(
        main_rs.contains("pub request: comline_std::http::Request,"),
        "got: {main_rs}"
    );
}

#[test]
fn external_std_without_any_std_reference_adds_no_dependency() {
    let schemas = vec![("account".to_string(), vec![user_struct()])];
    let files = generate_rust(&external_std_lib_req(&schemas)).unwrap();
    let cargo_toml = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "Cargo.toml")
        .unwrap()
        .contents;
    assert!(!cargo_toml.contains("comline_std"), "got: {cargo_toml}");
}

/// Whether std's code is inlined or linked is this end's business: the peer
/// may do the other, and `comline.handshake@1` refuses it if the hashes
/// differ. Both where the package's module states the hash and where, its
/// protocols not sharing a connection, the schema's own file does.
#[test]
fn external_std_leaves_the_connection_hash_as_it_was() {
    let protocol = |name: &str, provider: &str, envelope: &str| {
        let property = |name: &str, value| FrozenUnit::Property { name: name.into(), value };
        FrozenUnit::Protocol(unit_items::Protocol {
            docstring: String::new(),
            parameters: vec![
                property("provider", ConfigValue::Name(provider.into())),
                property("envelope", ConfigValue::Str(envelope.into())),
            ],
            name: name.to_string(),
            functions: vec![],
            span: (0, 0),
        })
    };
    for (events_envelope, stated_in) in [("comline.call@2", "src/lib.rs"), ("jsonrpc", "src/main.rs")] {
        let mut schemas = std_reference_schemas();
        schemas[0].1.push(protocol("Chat", "Server", "comline.call@2"));
        schemas[0].1.push(protocol("Events", "Client", events_envelope));
        let hash = |req: GenerateRequest| {
            let files = generate_rust(&req).unwrap();
            let file = &files.iter().find(|f| f.path.to_str().unwrap() == stated_in).unwrap().contents;
            file.lines()
                .find(|line| line.contains("pub const CONNECTION_IR_HASH"))
                .map(str::to_string)
                .unwrap_or_else(|| panic!("no connection hash in {stated_in}: {file}"))
        };
        assert_eq!(
            hash(lib_req(&schemas)),
            hash(external_std_lib_req(&schemas)),
            "inlined and external std, `Events` on `{events_envelope}`"
        );
    }
}

/// A package whose `main` names `shared`'s `Point` (its schema `geo`), and
/// that dependency's schema, linked under `name` when one is given.
fn linked_req(base: GenerateRequest, name: Option<&str>) -> GenerateRequest {
    let point = FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: "Point".to_string(),
        fields: vec![],
        span: (0, 0),
    });
    let holder = vec![
        FrozenUnit::Import(unit_items::Import { path: "shared::geo::Point".to_string(), alias: None, span: (0, 0) }),
        FrozenUnit::Struct(unit_items::Struct {
            docstring: None,
            parameters: vec![],
            name: "Holder".to_string(),
            fields: vec![FrozenUnit::Field(unit_items::Field {
                docstring: None,
                parameters: vec![],
                optional: false,
                name: "at".to_string(),
                ty: TypeRef::Named("Point".to_string()),
                default: None,
                span: (0, 0),
            })],
            span: (0, 0),
        }),
    ];
    let linked = name.map(|name| {
        let package = comline_codegen::LinkedPackage {
            package: "shared-types".into(),
            source: comline_codegen::PackageSource::Path("deps/shared-types".into()),
            alias: None,
            ir_hashes: Default::default(),
        };
        (name.to_string(), package)
    });
    GenerateRequest {
        schemas: vec![
            ("main".to_string(), holder),
            ("shared/geo".to_string(), vec![FrozenUnit::Namespace("shared::geo".into()), point]),
        ],
        dependencies: vec!["shared".into()],
        linked: linked.into_iter().collect(),
        ..base
    }
}

#[test]
fn a_linked_dependency_is_referenced_from_its_own_crate_in_lib_mode() {
    let req = linked_req(lib_req(&[]), Some("shared"));
    let files = generate_rust(&req).unwrap();
    let by_path = |p: &str| files.iter().find(|f| f.path.to_str().unwrap() == p);

    assert!(by_path("src/shared/geo.rs").is_none(), "a linked dependency's schema isn't emitted");
    let cargo_toml = &by_path("Cargo.toml").unwrap().contents;
    assert!(
        cargo_toml.contains(r#"shared = { package = "shared-types", path = "deps/shared-types" }"#),
        "got: {cargo_toml}"
    );
    let main_rs = &by_path("src/main.rs").unwrap().contents;
    assert!(main_rs.contains("pub at: ::shared::geo::Point,"), "got: {main_rs}");
    // Checked against the hash `shared`'s own crate has for `geo`: its
    // namespace there is `geo`.
    let own = comline_core::schema::ir::frozen::schema_ir_hash(&[
        FrozenUnit::Namespace("geo".into()),
        FrozenUnit::Struct(unit_items::Struct {
            docstring: None,
            parameters: vec![],
            name: "Point".to_string(),
            fields: vec![],
            span: (0, 0),
        }),
    ]);
    assert!(
        main_rs.contains(&format!("::shared::geo::IR_HASH == {own:#018x},")),
        "got: {main_rs}"
    );
}

/// The hash the request states is the one its crate has, whatever the schema
/// hashes to here: this package can call a dependency of `shared` by another
/// name than `shared` does (generation#225).
#[test]
fn a_linked_dependencys_schema_is_checked_by_the_hash_the_request_states() {
    let mut req = linked_req(lib_req(&[]), Some("shared"));
    req.linked.get_mut("shared").unwrap().ir_hashes = [("geo".to_string(), 0x1234_5678_9abc_def0)].into();
    let files = generate_rust(&req).unwrap();
    let main_rs = &files.iter().find(|f| f.path.to_str().unwrap() == "src/main.rs").unwrap().contents;
    assert!(main_rs.contains("::shared::geo::IR_HASH == 0x123456789abcdef0,"), "got: {main_rs}");
}

#[test]
fn a_linked_dependency_is_noted_in_code_mode() {
    let files = generate_rust(&linked_req(code_req(&[]), Some("shared"))).unwrap();
    assert!(!files.iter().any(|f| f.path.to_str().unwrap() == "shared/geo.rs"));
    let main_rs = &files.iter().find(|f| f.path.to_str().unwrap() == "main.rs").unwrap().contents;
    assert!(
        main_rs.contains(r#"// shared = { package = "shared-types", path = "deps/shared-types" }"#),
        "code mode has no manifest to add the dependency to - it should say so: {main_rs}"
    );
    assert!(main_rs.contains("pub at: ::shared::geo::Point,"), "got: {main_rs}");
}

/// A second copy of a dependency, for an older version of the package
/// (cli#192), is called by its alias: in the code, its checks and the note.
#[test]
fn a_linked_dependency_with_an_alias_is_called_by_it() {
    let mut req = linked_req(code_req(&[]), Some("shared"));
    req.linked.get_mut("shared").unwrap().alias = Some("shared_4b18f385".into());
    let files = generate_rust(&req).unwrap();
    let main_rs = &files.iter().find(|f| f.path.to_str().unwrap() == "main.rs").unwrap().contents;
    assert!(main_rs.contains("pub at: ::shared_4b18f385::geo::Point,"), "got: {main_rs}");
    assert!(main_rs.contains("::shared_4b18f385::geo::IR_HASH =="), "got: {main_rs}");
    assert!(
        main_rs.contains(r#"// shared_4b18f385 = { package = "shared-types", path = "deps/shared-types" }"#),
        "got: {main_rs}"
    );
    assert!(!main_rs.contains("::shared::"), "got: {main_rs}");
}

#[test]
fn an_inlined_dependency_is_unchanged_by_linking_another() {
    let mut req = linked_req(lib_req(&[]), Some("shared"));
    req.linked = [("other".to_string(), req.linked.remove("shared").unwrap())].into();
    let files = generate_rust(&req).unwrap();
    let by_path = |p: &str| files.iter().find(|f| f.path.to_str().unwrap() == p);
    assert!(by_path("src/shared/geo.rs").is_some());
    assert!(!by_path("Cargo.toml").unwrap().contents.contains("shared-types"));
    let main_rs = &by_path("src/main.rs").unwrap().contents;
    assert!(main_rs.contains("pub at: crate::shared::geo::Point,"), "got: {main_rs}");
}

#[test]
fn linking_leaves_the_connection_hash_as_it_was() {
    let protocol = |units: &mut Vec<FrozenUnit>| {
        units.push(FrozenUnit::Protocol(unit_items::Protocol {
            docstring: String::new(),
            parameters: vec![],
            name: "Places".to_string(),
            functions: vec![],
            span: (0, 0),
        }))
    };
    let hash = |req: GenerateRequest| {
        let files = generate_rust(&req).unwrap();
        let main_rs = &files.iter().find(|f| f.path.to_str().unwrap() == "src/main.rs").unwrap().contents;
        let package = &files.iter().find(|f| f.path.to_str().unwrap() == "src/lib.rs").unwrap().contents;
        let line = [main_rs, package]
            .into_iter()
            .flat_map(|text| text.lines())
            .find(|line| line.contains("pub const CONNECTION_IR_HASH"))
            .map(str::to_string)
            .unwrap_or_else(|| panic!("no connection hash in: {main_rs}\n{package}"));
        line
    };
    let mut inlined = linked_req(lib_req(&[]), None);
    protocol(&mut inlined.schemas[0].1);
    let mut linked = linked_req(lib_req(&[]), Some("shared"));
    protocol(&mut linked.schemas[0].1);
    assert_eq!(hash(inlined), hash(linked));
}

#[test]
fn a_linked_dependency_named_like_a_crate_in_use_is_refused() {
    let mut req = linked_req(lib_req(&[]), Some("shared"));
    req.linked = [("serde".to_string(), req.linked.remove("shared").unwrap())].into();
    req.dependencies = vec!["serde".into()];
    req.schemas[1].0 = "serde/geo".into();
    req.schemas[0].1[0] = FrozenUnit::Import(unit_items::Import {
        path: "serde::geo::Point".to_string(),
        alias: None,
        span: (0, 0),
    });
    let err = generate_rust(&req).unwrap_err().to_string();
    assert!(err.contains("`serde`"), "{err}");
}

/// A schema of nothing but constants generated an empty file - the
/// declarations were dropped on the floor, in both targets.
#[test]
fn constants_are_emitted_with_the_type_they_declared() {
    let schemas = vec![(
        "limits".to_string(),
        vec![
            FrozenUnit::Constant(unit_items::Constant {
                docstring: Some("How many times a client retries.".to_string()),
                name: "MAX_RETRIES".to_string(),
                ty: TypeRef::Primitive(PrimitiveType::U8),
                value: Some(Literal::Integer(5)),
                span: (0, 0),
            }),
            FrozenUnit::Constant(unit_items::Constant {
                docstring: None,
                name: "SERVICE_NAME".to_string(),
                ty: TypeRef::Primitive(PrimitiveType::String),
                value: Some(Literal::String("store".to_string())),
                span: (0, 0),
            }),
            FrozenUnit::Constant(unit_items::Constant {
                docstring: None,
                name: "DEBUG".to_string(),
                ty: TypeRef::Primitive(PrimitiveType::Bool),
                value: Some(Literal::Bool(true)),
                span: (0, 0),
            }),
            FrozenUnit::Constant(unit_items::Constant {
                docstring: None,
                name: "OFFSET".to_string(),
                ty: TypeRef::Primitive(PrimitiveType::S16),
                value: Some(Literal::Integer(-3)),
                span: (0, 0),
            }),
        ],
    )];
    let files = generate_rust(&code_req(&schemas)).unwrap();
    let out = &files[0].contents;

    assert!(
        out.contains("/// How many times a client retries.\npub const MAX_RETRIES: u8 = 5;"),
        "got: {out}"
    );
    // `u8`, not `u64` - the width survives because core stopped inferring
    // the primitive from the literal.
    assert!(!out.contains("MAX_RETRIES: u64"), "got: {out}");
    // `String` cannot be constructed in a `const`; `&str` rather than
    // `&'static str` because clippy fires on the explicit lifetime.
    assert!(
        out.contains("pub const SERVICE_NAME: &str = \"store\";"),
        "got: {out}"
    );
    assert!(out.contains("pub const DEBUG: bool = true;"), "got: {out}");
    // The IDL spells signed integers `s16`; Rust's own primitive is `i16`.
    assert!(out.contains("pub const OFFSET: i16 = -3;"), "got: {out}");
}

/// A constant can name another constant or an integer type's bound
/// (core#168); it's emitted with the value that comes to, not dropped.
#[test]
fn a_constant_naming_another_is_emitted_with_its_value() {
    let constant = |name: &str, ty: PrimitiveType, value: Literal| FrozenUnit::Constant(unit_items::Constant {
        docstring: None,
        name: name.to_string(),
        ty: TypeRef::Primitive(ty),
        value: Some(value),
        span: (0, 0),
    });
    let reference = |r: &str| Literal::Reference(r.to_string());
    let schemas = vec![
        (
            "base".to_string(),
            vec![constant("BASE", PrimitiveType::U32, Literal::Integer(9))],
        ),
        (
            "limits".to_string(),
            vec![
                FrozenUnit::Import(unit_items::Import { path: "base::BASE".to_string(), alias: None, span: (0, 0) }),
                constant("A", PrimitiveType::U32, reference("BASE")),
                constant("B", PrimitiveType::U8, reference("A")),
                constant("RATIO", PrimitiveType::F64, reference("A")),
                constant("TOP", PrimitiveType::U64, reference("u64::MAX")),
                constant(
                    "NAME",
                    PrimitiveType::String,
                    Literal::String("n".to_string()),
                ),
                constant("LABEL", PrimitiveType::String, reference("NAME")),
            ],
        ),
    ];
    let files = generate_rust(&code_req(&schemas)).unwrap();
    let out = &files
        .iter()
        .find(|f| f.path.to_str().unwrap().contains("limits"))
        .unwrap()
        .contents;
    for line in [
        "pub const A: u32 = 9;",
        "pub const B: u8 = 9;",
        "pub const RATIO: f64 = 9.0;",
        "pub const TOP: u64 = 18446744073709551615;",
        "pub const LABEL: &str = \"n\";",
    ] {
        assert!(out.contains(line), "missing `{line}` in: {out}");
    }
}

/// Nothing in this file derives anything, so the serde import was pure
/// noise - and a warning in generated code is one a consumer cannot fix.
/// `std/validators` is the real case: it declares only validators, so its
/// generated file *was* the unused import.
#[test]
fn a_file_with_nothing_to_derive_imports_no_serde() {
    let schemas = vec![(
        "limits".to_string(),
        vec![FrozenUnit::Constant(unit_items::Constant {
            docstring: None,
            name: "MAX".to_string(),
            ty: TypeRef::Primitive(PrimitiveType::U8),
            value: Some(Literal::Integer(1)),
            span: (0, 0),
        })],
    )];
    let out = generate_rust(&code_req(&schemas)).unwrap()[0]
        .contents
        .clone();
    assert!(!out.contains("use serde"), "got: {out}");
    assert!(out.contains("pub const MAX: u8 = 1;"), "got: {out}");
}

/// ...and a file that *does* declare a derived type still imports it.
#[test]
fn a_file_with_a_struct_still_imports_serde() {
    let schemas = vec![("api".to_string(), vec![user_struct()])];
    let out = generate_rust(&code_req(&schemas)).unwrap()[0]
        .contents
        .clone();
    assert!(
        out.contains("use serde::{Deserialize, Serialize};"),
        "got: {out}"
    );
}

/// `! A, B`. The IR has always modelled `throws` as a list, so the generator
/// needed nothing for this — but nothing proved it either, because the
/// grammar could only ever produce one.
#[test]
fn a_function_with_several_throws_gets_a_variant_for_each() {
    let error = |ordinal: u16, name: &str| FrozenUnit::Error(unit_items::Error {
        docstring: None,
        parameters: vec![],
        ordinal,
        imported_from: None,
        name: name.to_string(),
        message: format!("{name} happened"),
        fields: vec![],
        span: None,
        message_span: None,
        uninterpolated: vec![],
    });
    let proto = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters: vec![],
        name: "Vault".to_string(),
        functions: vec![FrozenUnit::Function(unit_items::Function {
            docstring: String::new(),
            name: "open".to_string(),
            parameters: vec![],
            arguments: vec![],
            _return: Some(TypeRef::Unit),
            // The `!` clause's own order, which need not be ordinal order.
            throws: vec![1, 0],
            span: (0, 0),
        })],
        span: (0, 0),
    });
    let schemas = vec![(
        "vault".to_string(),
        vec![error(0, "NotFound"), error(1, "Denied"), proto],
    )];
    let src = generate_rust(&code_req(&schemas))
        .unwrap()
        .remove(0)
        .contents;

    // Variants follow the clause, so the author sees what they wrote.
    assert!(
        src.contains("pub enum VaultOpenError {\n    Denied(Denied),\n    NotFound(NotFound),\n}"),
        "{src}"
    );
    // The union is ordinal-sorted and deduplicated, as it always was.
    assert!(
        src.contains("pub enum VaultError {\n    NotFound(NotFound),\n    Denied(Denied),\n}"),
        "{src}"
    );
    // Both raise paths reach the wire at their own ordinal.
    assert!(src.contains("reply.err(1u16, &body);"), "{src}");
    assert!(src.contains("reply.err(0u16, &body);"), "{src}");
    // And both come back typed on the client.
    assert!(src.contains("Outcome::Err { id: 0u16, body } =>"), "{src}");
    assert!(src.contains("Outcome::Err { id: 1u16, body } =>"), "{src}");
    // One Display arm per variant.
    assert!(
        src.contains("VaultOpenError::Denied(e) => e.fmt(f),"),
        "{src}"
    );
    assert!(
        src.contains("VaultOpenError::NotFound(e) => e.fmt(f),"),
        "{src}"
    );
}

/// `protocol Gateway` + `error GatewayError` used to emit two types of that
/// name, and the author met the failure as a redefinition error inside
/// generated code they never wrote.
#[test]
fn a_derived_name_that_collides_with_a_declaration_is_refused() {
    let error = FrozenUnit::Error(unit_items::Error {
        docstring: None,
        parameters: vec![],
        ordinal: 0,
        imported_from: None,
        name: "GatewayError".to_string(),
        message: "no".into(),
        fields: vec![],
        span: None,
        message_span: None,
        uninterpolated: vec![],
    });
    let proto = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters: vec![],
        name: "Gateway".to_string(),
        functions: vec![],
        span: (0, 0),
    });
    let schemas = vec![("gateway".to_string(), vec![error, proto])];
    let err = generate_rust(&code_req(&schemas)).expect_err("the name is taken");
    let message = err.to_string();
    assert!(
        message.contains("declares error `GatewayError`"),
        "{message}"
    );
    assert!(
        message.contains("protocol `Gateway`'s error union"),
        "{message}"
    );
}

/// The per-function error type has the same hazard, one name deeper.
#[test]
fn a_derived_per_function_name_collides_too() {
    let declared = FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: "ChatSendError".to_string(),
        fields: vec![],
        span: (0, 0),
    });
    let proto = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters: vec![],
        name: "Chat".to_string(),
        functions: vec![FrozenUnit::Function(unit_items::Function {
            docstring: String::new(),
            name: "send".to_string(),
            parameters: vec![],
            arguments: vec![],
            _return: Some(TypeRef::Unit),
            throws: vec![],
            span: (0, 0),
        })],
        span: (0, 0),
    });
    let schemas = vec![("chat".to_string(), vec![declared, proto])];
    let err = generate_rust(&code_req(&schemas)).expect_err("the name is taken");
    assert!(
        err.to_string().contains("declares struct `ChatSendError`"),
        "{err}"
    );
}

/// Two protocols can reach for one name without any declaration being
/// involved: the per-function type is `<Proto><Fn>Error`, so `Chat::send` and
/// a `ChatSend` protocol both want `ChatSendError`.
#[test]
fn two_protocols_deriving_the_same_name_are_refused() {
    let chat = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters: vec![],
        name: "Chat".to_string(),
        functions: vec![FrozenUnit::Function(unit_items::Function {
            docstring: String::new(),
            name: "send".to_string(),
            parameters: vec![],
            arguments: vec![],
            _return: Some(TypeRef::Unit),
            throws: vec![],
            span: (0, 0),
        })],
        span: (0, 0),
    });
    let chat_send = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters: vec![],
        name: "ChatSend".to_string(),
        functions: vec![],
        span: (0, 0),
    });
    let schemas = vec![("chat".to_string(), vec![chat, chat_send])];
    let err = generate_rust(&code_req(&schemas)).expect_err("both want ChatSendError");
    assert!(err.to_string().contains("twice"), "{err}");
}

/// A one-way function derives a params struct but no error type, so a
/// declaration may legitimately take the error name it would have used.
#[test]
fn a_one_way_function_reserves_no_error_name() {
    let declared = FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: "ChatPokeError".to_string(),
        fields: vec![],
        span: (0, 0),
    });
    let proto = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters: vec![],
        name: "Chat".to_string(),
        functions: vec![FrozenUnit::Function(unit_items::Function {
            docstring: String::new(),
            name: "poke".to_string(),
            parameters: vec![],
            arguments: vec![],
            _return: None, // one-way
            throws: vec![],
            span: (0, 0),
        })],
        span: (0, 0),
    });
    let schemas = vec![("chat".to_string(), vec![declared, proto])];
    assert!(generate_rust(&code_req(&schemas)).is_ok());
}

/// Unions have no Rust rendering yet: the generator says so, instead of
/// emitting a placeholder that fails to compile somewhere inside generated
/// code.
#[test]
fn a_union_is_refused_with_a_clear_error() {
    let schemas = vec![(
        "api".to_string(),
        vec![FrozenUnit::Struct(unit_items::Struct {
            docstring: None,
            parameters: vec![],
            name: "S".to_string(),
            fields: vec![FrozenUnit::Field(unit_items::Field {
                docstring: None,
                parameters: vec![],
                optional: false,
                name: "either".to_string(),
                ty: TypeRef::Union(vec![
                    TypeRef::Primitive(PrimitiveType::String),
                    TypeRef::Primitive(PrimitiveType::U32),
                ]),
                default: None,
                span: (0, 0),
            })],
            span: (0, 0),
        })],
    )];
    let err = generate_rust(&code_req(&schemas)).unwrap_err().to_string();
    assert_eq!(
        err,
        "the rust generator doesn't support unions (unions): Rust has no anonymous sum type to render one as \
         - comline-rust#51 tracks it\n  \
         - schema 'api', struct 'S', field 'either'"
    );
}

/// `serde_big_array` reaches a field's own type only - a big fixed array
/// nested in a list, or optional, is refused up front.
#[test]
fn a_big_fixed_array_out_of_reach_of_the_attribute_is_refused() {
    let big = TypeRef::Array {
        element: Box::new(TypeRef::Primitive(PrimitiveType::U8)),
        length: Some(64),
        max: None,
    };
    for (optional, ty) in [
        (true, big.clone()),
        (
            false,
            TypeRef::Array {
                element: Box::new(big.clone()),
                length: None,
                max: None,
            },
        ),
    ] {
        let schemas = vec![(
            "api".to_string(),
            vec![FrozenUnit::Struct(unit_items::Struct {
                docstring: None,
                parameters: vec![],
                name: "S".to_string(),
                fields: vec![FrozenUnit::Field(unit_items::Field {
                    docstring: None,
                    parameters: vec![],
                    optional,
                    name: "d".to_string(),
                    ty,
                    default: None,
                    span: (0, 0),
                })],
                span: (0, 0),
            })],
        )];
        let err = generate_rust(&code_req(&schemas)).unwrap_err().to_string();
        assert!(
            err.contains("doesn't support fixed arrays over 32 elements, nested"),
            "{err}"
        );
        assert!(err.contains("schema 'api', struct 'S', field 'd'"), "{err}");
    }
}

/// A field that is a big fixed array gets the attribute, and code mode
/// says which dependency that needs.
#[test]
fn a_big_fixed_array_field_uses_serde_big_array() {
    let schemas = vec![(
        "api".to_string(),
        vec![FrozenUnit::Struct(unit_items::Struct {
            docstring: None,
            parameters: vec![],
            name: "S".to_string(),
            fields: vec![FrozenUnit::Field(unit_items::Field {
                docstring: None,
                parameters: vec![],
                optional: false,
                name: "digest".to_string(),
                ty: TypeRef::Array {
                    element: Box::new(TypeRef::Primitive(PrimitiveType::U8)),
                    length: Some(64),
                    max: None,
                },
                default: None,
                span: (0, 0),
            })],
            span: (0, 0),
        })],
    )];
    let src = generate_rust(&code_req(&schemas))
        .unwrap()
        .remove(0)
        .contents;
    assert!(src.starts_with("// This file uses `serde_big_array` - add it to your Cargo.toml:\n// serde-big-array = \"0.5\"\n"), "{src}");
    assert!(
        src.contains(
            "    #[serde(with = \"serde_big_array::BigArray\")]\n    pub digest: [u8; 64],\n"
        ),
        "{src}"
    );
}

// ── validators ─────────────────────────────────────────────────────────────

fn validated(source: &str) -> Vec<(String, Vec<FrozenUnit>)> {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;
    vec![(
        "app".to_string(),
        IncrementalInterpreter::from_source(source),
    )]
}

const NON_EMPTY: &str = "validator NonEmpty for string {\n    validate {\n        \
                         assert(value.length > 0, f\"{value.name} is empty\")\n    }\n}\n\
                         struct Note {\n    @validators = [NonEmpty()]\n    text: string\n}\n";

fn app_file(files: &[comline_codegen::GeneratedFile]) -> &str {
    &files
        .iter()
        .find(|f| f.path.ends_with("app.rs"))
        .expect("app.rs")
        .contents
}

#[test]
fn a_checked_struct_implements_validate_and_checks_on_decode_by_default() {
    let schemas = validated(NON_EMPTY);
    let files = generate_rust(&code_req(&schemas)).unwrap();
    let app = app_file(&files);
    assert!(
        app.contains("impl comline_runtime::validation::Validate for Note {"),
        "{app}"
    );
    assert!(
        app.contains("if !((value.chars().count() as i128) > 0) {"),
        "{app}"
    );
    assert!(
        app.contains("message: format!(\"{} is empty\", path),"),
        "{app}"
    );
    // `collect` is the default: decoding runs every check.
    assert!(
        app.contains("#[serde(try_from = \"__NoteUnchecked\")]\npub struct Note {"),
        "{app}"
    );
    assert!(
        app.contains("comline_runtime::validation::Validate::validate(&value)"),
        "{app}"
    );
}

#[test]
fn off_leaves_decoding_alone() {
    let schemas = validated(NON_EMPTY);
    let req = GenerateRequest {
        validate_on_decode: comline_codegen::validation::ValidateOnDecode::Off,
        ..code_req(&schemas)
    };
    let app = app_file(&generate_rust(&req).unwrap()).to_string();
    assert!(
        app.contains("impl comline_runtime::validation::Validate for Note {"),
        "{app}"
    );
    assert!(
        !app.contains("try_from"),
        "off leaves decoding alone:\n{app}"
    );
}

/// A bounded string is still text to a validator: its length is counted in
/// characters, and a literal compared with it stays a plain number (core#98).
#[test]
fn a_validator_on_a_bounded_string_counts_characters() {
    let schemas = validated(&NON_EMPTY.replace("text: string", "text: char[max 32]"));
    let app = app_file(&generate_rust(&code_req(&schemas)).unwrap()).to_string();
    assert!(
        app.contains("if !((value.chars().count() as i128) > 0) {"),
        "{app}"
    );
    assert!(!app.contains("value.len()"), "{app}");
}

#[test]
fn validate_on_decode_first_decodes_through_validate_first() {
    let schemas = validated(NON_EMPTY);
    let req = GenerateRequest {
        validate_on_decode: comline_codegen::validation::ValidateOnDecode::First,
        ..code_req(&schemas)
    };
    let app = generate_rust(&req).unwrap().remove(0).contents;
    assert!(
        app.contains("#[serde(try_from = \"__NoteUnchecked\")]\npub struct Note {"),
        "{app}"
    );
    assert!(
        app.contains("type Error = comline_runtime::validation::ValidationError;"),
        "{app}"
    );
    assert!(
        app.contains("comline_runtime::validation::Validate::validate_first(&value)?;"),
        "{app}"
    );
}

#[test]
fn code_mode_names_the_runtime_dependency_validation_needs() {
    let schemas = validated(NON_EMPTY);
    let app = generate_rust(&code_req(&schemas))
        .unwrap()
        .remove(0)
        .contents;
    assert!(
        app.starts_with("// This file uses `comline_runtime` - add it to your Cargo.toml:\n"),
        "{app}"
    );
}

/// A protocol's code shows that it needs the runtime, but only the note says
/// which revision.
#[test]
fn code_mode_names_the_runtime_revision_a_protocol_needs() {
    let schemas = vec![("rpc".to_string(), one_plain_protocol("Rpc"))];
    let src = generate_rust(&code_req(&schemas)).unwrap().remove(0).contents;
    assert!(
        src.starts_with(
            "// This file uses `comline_runtime` - add it to your Cargo.toml:\n\
             // comline-runtime = { git = \"https://github.com/ComlineProject/runtime\", rev = \""
        ),
        "{src}"
    );

    // With `async`, the one line has the feature too.
    let asynchronous = GenerateRequest { async_api: true, ..code_req(&schemas) };
    let src = generate_rust(&asynchronous).unwrap().remove(0).contents;
    assert_eq!(src.matches("// comline-runtime = ").count(), 1, "{src}");
}

#[test]
fn lib_mode_depends_on_the_runtime_for_validation_alone() {
    let schemas = validated(NON_EMPTY);
    let files = generate_rust(&lib_req(&schemas)).unwrap();
    let manifest = &files
        .iter()
        .find(|f| f.path.ends_with("Cargo.toml"))
        .unwrap()
        .contents;
    assert!(
        manifest.contains("comline-runtime = { git = "),
        "{manifest}"
    );
}

#[test]
fn a_struct_without_checks_gets_no_validate_impl() {
    let schemas = validated("struct Plain {\n    n: u32\n}\n");
    let files = generate_rust(&lib_req(&schemas)).unwrap();
    assert!(!app_file(&files).contains("Validate"));
    let manifest = &files
        .iter()
        .find(|f| f.path.ends_with("Cargo.toml"))
        .unwrap()
        .contents;
    assert!(!manifest.contains("comline-runtime"), "{manifest}");
}

#[test]
fn a_validator_missing_from_the_request_is_an_error_naming_the_field() {
    let schemas = validated("struct Note {\n    @validators = [Gone()]\n    text: string\n}\n");
    let error = generate_rust(&code_req(&schemas)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "schema 'app', 'Note.text': validator 'Gone' isn't declared in any schema being generated"
    );
}

#[test]
fn handshake_none_runs_no_handshake_and_documents_what_is_given_up() {
    use comline_core::schema::ir::frozen::unit::Guarantee;
    // @handshake = "none" @unverified = "..." protocol Gate { function ping() -> u32; }
    let proto = |envelope: Option<&str>| {
        let mut parameters = vec![
            FrozenUnit::Property {
                name: "handshake".into(),
                value: ConfigValue::Str("none".into()),
            },
            FrozenUnit::Property {
                name: "unverified".into(),
                value: ConfigValue::Str("the 2009 gateway".into()),
            },
            FrozenUnit::Unverified(vec![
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
        FrozenUnit::Protocol(unit_items::Protocol {
            docstring: "Gate".to_string(),
            parameters,
            name: "Gate".to_string(),
            functions: vec![FrozenUnit::Function(unit_items::Function {
                docstring: String::new(),
                name: "ping".to_string(),
                parameters: vec![],
                arguments: vec![],
                _return: Some(TypeRef::Primitive(PrimitiveType::U32)),
                throws: vec![],
                span: (0, 0),
            })],
            span: (0, 0),
        })
    };
    let generate = |envelope| {
        let schemas = vec![("gate".to_string(), lockstep(vec![proto(envelope)]))];
        generate_rust(&code_req(&schemas))
            .unwrap()
            .remove(0)
            .contents
    };

    let src = generate(None);
    assert!(src.contains(
        "Server::new(self, format).serve_with(transport, &mut NoHandshake, IR_HASH)"
    ));
    assert!(src.contains(
        "Ok(Self(Client::connect_with(transport, format, Call1Envelope, &mut NoHandshake, IR_HASH)?))"
    ), "{src}");
    assert!(
        src.lines().any(|l| l.starts_with("use comline_runtime::contract::") && l.contains("Call1Envelope")),
        "{src}"
    );
    assert!(src.contains("use comline_runtime::handshake::NoHandshake;\n"), "{src}");
    let doc = "/// **Unverified:** gives up schema agreement and wire agreement.\n\
               /// Reason given: the 2009 gateway\n";
    assert!(src.contains(&format!("{doc}pub struct GateDispatcher<S>(pub S);")));
    assert!(src.contains(&format!("{doc}pub struct GateClient<T, W, O = DefaultObserver>")));

    let rpc = generate(Some("jsonrpc"));
    assert!(rpc.contains(
        "Server::with_envelope(self, format, envelope).serve_with(transport, &mut NoHandshake, IR_HASH)"
    ));
    assert!(rpc.contains(
        "Ok(Self(Client::connect_with(transport, format, envelope, &mut NoHandshake, IR_HASH)?))"
    ));
}

/// The `Gate` protocol of a lockstep schema, with these `@unverified`
/// parameters; the lockstep dispatcher and client carry the doc.
fn unverified_gate(marker: ConfigValue, set: Vec<comline_core::schema::ir::frozen::unit::Guarantee>) -> String {
    let schemas = vec![(
        "gate".to_string(),
        lockstep(vec![FrozenUnit::Protocol(unit_items::Protocol {
            docstring: String::new(),
            parameters: vec![
                FrozenUnit::Property { name: "unverified".into(), value: marker },
                FrozenUnit::Unverified(set),
            ],
            name: "Gate".to_string(),
            functions: vec![FrozenUnit::Function(unit_items::Function {
                docstring: String::new(),
                name: "ping".to_string(),
                parameters: vec![],
                arguments: vec![],
                _return: None,
                throws: vec![],
                span: (0, 0),
            })],
            span: (0, 0),
        })]),
    )];
    generate_rust(&code_req(&schemas)).unwrap().remove(0).contents
}

/// core#253: the cause was recomputed from the official encodings, so a
/// protocol given up only for its size read as `(handshake ...)`.
#[test]
fn unverified_docs_render_the_frozen_reasons_not_a_handshake() {
    use comline_core::schema::ir::frozen::unit::Guarantee;
    let reason = "the uploader streams whatever it's given";

    let src = unverified_gate(ConfigValue::Str(reason.into()), vec![Guarantee::BoundedSize]);
    let doc = format!("/// **Unverified:** gives up bounded size.\n/// Reason given: {reason}\n");
    assert!(src.contains(&format!("{doc}pub struct GateClient<T, W, O = DefaultObserver>")), "{src}");
    assert!(!src.contains("(handshake"), "{src}");

    let src = unverified_gate(ConfigValue::Str("lines has no vectors".into()), vec![Guarantee::WireConformance]);
    assert!(src.contains("/// **Unverified:** gives up wire conformance.\n/// Reason given: lines has no vectors\n"), "{src}");
    assert!(!src.contains("(handshake"), "{src}");

    // Nothing recorded beside a bounded size: what the build shows for it.
    let keyed = ConfigValue::Dict(vec![]);
    let src = unverified_gate(keyed, vec![Guarantee::BoundedSize]);
    assert!(src.contains("/// Reason given: a string, list or nesting it reaches has no maximum\n"), "{src}");
}

/// A keyed `@unverified` says each guarantee's own reason.
#[test]
fn a_keyed_unverified_renders_each_guarantees_reason() {
    use comline_core::schema::ir::frozen::unit::Guarantee;
    let keyed = ConfigValue::Dict(vec![
        ("schema_agreement".into(), ConfigValue::Str("the gateway predates Comline".into())),
        ("bounded_size".into(), ConfigValue::Str("the uploader streams".into())),
    ]);
    let src = unverified_gate(keyed, vec![Guarantee::SchemaAgreement, Guarantee::BoundedSize]);
    let doc = "/// **Unverified:** gives up schema agreement and bounded size.\n\
               /// Reason given for schema agreement: the gateway predates Comline\n\
               /// Reason given for bounded size: the uploader streams\n";
    assert!(src.contains(&format!("{doc}pub struct GateClient<T, W, O = DefaultObserver>")), "{src}");
}

#[test]
fn a_protocol_is_on_a_connection_by_default() {
    let schemas = vec![("rpc".to_string(), one_plain_protocol("Rpc"))];
    let src = generate_rust(&code_req(&schemas))
        .unwrap()
        .remove(0)
        .contents;
    assert!(src.contains("pub struct RpcSender<'p, P: Peer>(pub &'p mut P);"));
    assert!(src.contains("pub const PROTOCOL: ProtocolNumber = 0;"));
    assert!(!src.contains("RpcClient"));
    // The package's module defines the connection's digest and format; the
    // protocol's file refers to them.
    assert!(
        src.contains("pub use crate::connection::{CONNECTION_IR_HASH, Format};"),
        "{src}"
    );
    assert!(!src.contains("pub const CONNECTION_IR_HASH: u64"), "{src}");
    let files = generate_rust(&code_req(&schemas)).unwrap();
    let package = &files
        .iter()
        .find(|f| f.path.ends_with("connection.rs"))
        .unwrap()
        .contents;
    assert!(package.contains("pub const CONNECTION_IR_HASH: u64 = 0x"), "{package}");
    assert!(package.contains("pub type Format = "), "{package}");
}

/// `async`: a connection protocol's handlers, dispatcher and sender are
/// async, and its imports are the async driver's; a lockstep protocol in the
/// same file keeps its blocking form, and so does everything without
/// `async`.
#[test]
fn async_makes_a_connection_protocol_async() {
    let schemas = vec![("rpc".to_string(), one_plain_protocol("Rpc"))];
    let on_connection = GenerateRequest {
        async_api: true,
        ..code_req(&schemas)
    };
    let src = generate_rust(&on_connection).unwrap().remove(0).contents;
    assert!(
        src.starts_with("// This file uses `comline_runtime`'s async driver - enable its feature"),
        "{src}"
    );
    assert!(
        src.contains("pub trait Rpc: Send + Sync + 'static {"),
        "{src}"
    );
    assert!(
        src.contains("-> impl ::core::future::Future<Output = "),
        "{src}"
    );
    assert!(src.contains("peer: &impl AsyncPeer"), "{src}");
    assert!(
        src.contains("impl<S: Rpc> AsyncDispatch for RpcAsyncDispatcher<S> {"),
        "{src}"
    );
    assert!(
        src.contains("pub struct RpcAsyncSender<'p, P: AsyncPeer>(pub &'p P);"),
        "{src}"
    );
    assert!(src.contains("use comline_runtime::connection::{Answer, AsyncConnection, AsyncDispatch, AsyncPeer};"));
    assert!(src.contains("use comline_runtime::transport::AsyncTransport;"));
    // Nothing of the blocking connection API, so no unused imports.
    for blocking in [
        "RpcDispatcher<",
        "RpcSender<",
        "Reply",
        "connection::Connection",
        "Peer, ProtocolNumber",
        "transport::Transport",
    ] {
        assert!(
            !src.contains(blocking),
            "`{blocking}` in async output:\n{src}"
        );
    }

    // A protocol that isn't on a connection has no async form.
    let mut units = one_plain_protocol("Rpc");
    if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = &mut units[0] {
        parameters.push(FrozenUnit::Property {
            name: "envelope".into(),
            value: ConfigValue::Str("comline.call@1".into()),
        });
    }
    let schemas = vec![("rpc".to_string(), units)];
    let lockstep = GenerateRequest {
        async_api: true,
        ..code_req(&schemas)
    };
    let src = generate_rust(&lockstep).unwrap().remove(0).contents;
    assert!(src.contains("pub struct RpcClient<T, W, O = DefaultObserver>"));
    assert!(!src.contains("Async"), "{src}");
}

#[test]
fn an_async_protocols_names_are_checked_for_collisions() {
    let mut units = one_plain_protocol("Rpc");
    units.push(FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: "RpcAsyncSender".into(),
        fields: vec![],
        span: (0, 0),
    }));
    let schemas = vec![("rpc".to_string(), units)];
    let req = GenerateRequest {
        async_api: true,
        ..code_req(&schemas)
    };
    let error = generate_rust(&req).unwrap_err().to_string();
    assert!(error.contains("RpcAsyncSender"), "{error}");
    // Without `async`, that name is free.
    assert!(generate_rust(&GenerateRequest {
        async_api: false,
        ..req
    })
    .is_ok());
}

#[test]
fn jsonrpc_on_a_connection_gets_the_connection_api() {
    let mut units = one_plain_protocol("Rpc");
    let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = units
        .iter_mut()
        .find(|u| matches!(u, FrozenUnit::Protocol(_)))
        .unwrap()
    else {
        unreachable!()
    };
    parameters.push(FrozenUnit::Property {
        name: "provider".into(),
        value: ConfigValue::Name("Client".into()),
    });
    parameters.push(FrozenUnit::Property {
        name: "envelope".into(),
        value: ConfigValue::Dict(vec![
            ("name".into(), ConfigValue::Str("jsonrpc".into())),
            ("method_names".into(), ConfigValue::Name("qualified".into())),
        ]),
    });
    let schemas = vec![("rpc".to_string(), units)];
    let out = generate_rust(&code_req(&schemas)).unwrap();
    let rpc = &out
        .iter()
        .find(|f| f.path.ends_with("rpc.rs"))
        .unwrap()
        .contents;
    assert!(rpc.contains("pub fn provide_on<"), "{rpc}");
    assert!(
        !rpc.contains("RpcClient"),
        "a connection protocol gets a sender, not a client"
    );
    assert!(rpc.contains(
        // The client provides it, so it's the dialling side that opens.
        "`Connection::connect_with(transport, format, comline_runtime::envelope::JsonRpcEnvelope, &mut Handshake1, CONNECTION_IR_HASH)`, \
         or let the package's `serve` / `connect` do it"
    ), "{rpc}");
    assert!(rpc.contains("\"rpc.Rpc/"), "qualified method names: {rpc}");
}
