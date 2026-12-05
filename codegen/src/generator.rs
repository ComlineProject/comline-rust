//! Rust generation.
//!
//! - `code` — one `<namespace>.rs` per schema: serde data types, C-like enums,
//!   and, per `protocol`, the full RPC shape (params structs, error enums, a
//!   provider trait, a `Dispatch` impl, and a `Client`-backed stub) against
//!   `comline-runtime`'s surface-4 contract.
//! - `lib` — a buildable crate: `Cargo.toml` + `src/lib.rs` (the `pub mod`
//!   tree) + `src/<namespace>.rs`. See design/generation.md.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use comline_core::schema::idl::annotations::{
    MethodNames, IMPLICIT_HANDSHAKE, FORMAT_JSON, FRAMING_JSONRPC, HANDSHAKE_NONE,
};
use comline_core::schema::ir::frozen::schema_ir_hash;
use comline_core::schema::ir::frozen::unit_items;
use comline_core::schema::ir::frozen::types::{Literal, PrimitiveType, TypeRef};
use comline_core::schema::ir::frozen::unit::{FrozenArgument, FrozenUnit, Guarantee};
use comline_core::schema::ir::unverified;

use eyre::Result;

use crate::bounds::{self, Helpers};
use crate::ident::{ident, serde_rename};
use crate::names;
use crate::validate::{self, Member};

use comline_codegen::collisions::{self, Derived};
use comline_codegen::connections;
use comline_codegen::encodings::type_of;
use comline_codegen::facts::{FRAMING_DATAGRAM3, HANDSHAKE_COMLINE2};
use comline_codegen::modules::{NamespaceTree, TreeLayout};
use comline_codegen::naming::{pascal, screaming_snake};
use comline_codegen::protocol::{EncodingMapping, Packages};
use comline_codegen::stdlib::{self, is_std_namespace};
use comline_codegen::symbols::{error_names, Origin, SymbolTable};
use comline_codegen::validation::{ValidateOnDecode, Validation, Value};
use comline_codegen::{GenerateRequest, GeneratedFile, Mode, PackageMeta};

/// The request's encodings: the type each encoding maps to in Rust, by
/// canonical name.
type Encodings = BTreeMap<String, EncodingMapping>;

/// A file's bounded positions (core#98): each one's serde attribute, and the
/// helper module they share, rendered at the end of the file.
struct FileBounds<'m, 'a> {
    model: &'m Validation<'a>,
    namespace: &'m str,
    helpers: RefCell<Helpers>,
}

impl FileBounds<'_, '_> {
    /// The serde attribute that checks a value of `ty` (as this file's
    /// schema writes it, bounded aliases included); empty for no bound.
    fn attribute(&self, ty: &TypeRef, optional: bool, indent: &str) -> Result<String> {
        let expanded = self.model.expand_bounds(self.namespace, ty);
        self.helpers
            .borrow_mut()
            .attribute(&expanded, optional, indent)
    }
}

/// Whether `source` uses the runtime's async driver, which its `async` feature
/// gates: a file that does needs the feature turned on. The driver's types sit
/// beside the blocking ones (`connection`, `transport`), so it's their `Async`
/// names (and `Answer`) that tell it apart.
fn uses_async_driver(source: &str) -> bool {
    source.lines().any(|line| {
        (line.contains("comline_runtime::connection::")
            || line.contains("comline_runtime::transport::"))
            && (line.contains("Async") || line.contains("Answer"))
    })
}

/// `comline-runtime` — the crate the generated RPC code links against. Pinned
/// by git rev (no crates.io yet); see design/runtime-repo-structure.md.
const RUNTIME_GIT: &str = "https://github.com/ComlineProject/runtime";
/// The first with `datagram@3` and `comline@2`, core's defaults.
const RUNTIME_REV: &str = "e7362217e95f8d22bbce181746562054974e659a";

/// `comline_std` — std's own pre-generated bindings, referenced instead of
/// inlined when `external_std` is on. Same git-pin shape as
/// `comline-runtime` above, pointing at `comline-rust`'s own `std-extra/`
/// (see `xtask/`, which regenerates it and is what this pin must match).
const STD_GIT: &str = "https://github.com/ComlineProject/comline-rust";
pub const STD_REV: &str = "fa2b4cc65cbd1b91443fd694d0df9c816f55fb51";

pub fn generate_rust(req: &GenerateRequest) -> Result<Vec<GeneratedFile>> {
    // What this generator can't render at all is refused up front, every use
    // named, before a single file is produced.
    comline_codegen::features::refuse_unsupported("rust", req, crate::SUPPORT)?;

    // Every encoding the package uses (its format, each protocol's framing
    // and handshake) has to be mapped to a type: an unmapped one is refused
    // here, before a file is produced, never rendered as something else.
    comline_codegen::encodings::check(req)?;
    // A protocol addressed by wire numbers, or running `comline@2`, has the
    // facts it needs; nothing is ever numbered by position instead.
    comline_codegen::facts::check(req)?;
    let format = type_of(&req.encodings, &req.wire_format);
    let runtime_rev = RUNTIME_REV;
    // Where the package module is: its own file in `code` mode, the crate
    // root in `lib` mode.
    let package_path = match req.mode {
        Mode::Code => format!("crate::{PACKAGE_MODULE}"),
        Mode::Lib => "crate".to_string(),
    };

    // Only *emission* is narrowed by `external_std`; `&req.schemas` stays
    // the list every reference resolves against. `stdlib::split` carries
    // that distinction, and the "declare the dependency only if std was
    // actually there" subtlety with it.
    let std = stdlib::split(&req.schemas, req.external_std);
    let schemas = std.emitted.as_ref();

    // Before emitting anything: a name this generator is about to invent may
    // already mean something in the schema. `protocol Gateway` plus an
    // `error GatewayError` used to emit two types of that name and leave the
    // author with a redefinition error pointing into code they never wrote.
    // Checked for every schema first, so a collision in the last one does not
    // arrive after the earlier files are already written.
    for (namespace, units) in schemas {
        collisions::check(
            namespace,
            units,
            derived_names(units, &req.schemas, req.packages(), req.async_api, &req.encodings),
        )?;
    }
    // JSON-RPC protocols sharing a connection whose bare method names one
    // side couldn't tell apart. Only the protocols the package reaches take
    // part: a dependency's that shares a method name with the package's own
    // isn't on its connection.
    connections::check_in(req)?;

    // What each value's validation runs, resolved against every schema in
    // the request - a validator or alias can come from one this crate
    // doesn't emit (std's, under `external_std`).
    let model = Validation::new(&req.schemas);
    // Which toolchains the file is for: the target's minimum, and the newest
    // this generator's output is verified against.
    let header = format!(
        "// Generated by Comline\n// For Rust {} or later; verified up to {}.\n",
        req.target.version,
        crate::VERSIONS.verified_up_to
    );
    // The package's `Services`, `serve` and the rest, which each protocol's
    // file refers to rather than repeating what it defines.
    let package = package_module(req, schemas, format);
    // A schema at the crate root can't share a name with what the package
    // module declares there.
    if let Some(module) = package.as_ref().filter(|_| matches!(req.mode, Mode::Lib)) {
        for (namespace, _) in schemas {
            let first = comline_codegen::facts::namespace_segments(namespace)
                .next()
                .map(ident)
                .unwrap_or_default();
            if module.reserved.iter().any(|name| *name == first) {
                return Err(eyre::eyre!(
                    "a schema named `{first}` would be a module of the same name as the \
                     package's `{first}` at the crate root - rename the schema"
                ));
            }
        }
    }
    let render = |namespace: &str, units: &[FrozenUnit]| {
        schema_source(
            namespace,
            units,
            &req.schemas,
            format,
            req.external_std,
            &model,
            req.validate_on_decode,
            req.async_api,
            &req.encodings,
            req,
            &package_path,
            package.as_ref(),
        )
        .map(|body| format!("{header}{body}"))
    };

    match req.mode {
        // No manifest to add `comline_std` to on the caller's behalf here
        // (unlike `lib` mode's `Cargo.toml`, below) - a file that ends up
        // referencing it gets a comment naming the dependency line to add
        // by hand.
        Mode::Code => schemas
            .iter()
            .map(|(namespace, units)| {
                let contents = render(namespace, units)?;
                let contents = if contents.contains("comline_std::") {
                    format!(
                        "// This file references `comline_std` - add it to your Cargo.toml:\n\
                         // comline_std = {{ git = \"{STD_GIT}\", rev = \"{STD_REV}\" }}\n{contents}"
                    )
                } else {
                    contents
                };
                let contents = if contents.contains("serde_big_array::") {
                    format!(
                        "// This file uses `serde_big_array` - add it to your Cargo.toml:\n\
                         // {BIG_ARRAY_DEP}\n{contents}"
                    )
                } else {
                    contents
                };
                // The async driver is behind a runtime feature, which nothing
                // in the code itself would tell a reader.
                let contents = if uses_async_driver(&contents) {
                    format!(
                        "// This file uses `comline_runtime`'s async driver - enable its feature in your Cargo.toml:\n\
                         // comline-runtime = {{ git = \"{RUNTIME_GIT}\", rev = \"{runtime_rev}\", features = [\"async\"] }}\n{contents}"
                    )
                } else {
                    contents
                };
                // A protocol already needs the runtime, and says so by using
                // it throughout; validation alone is easy to miss.
                let contents = if (contents.contains("comline_runtime::validation::")
                    || contents.contains("comline_runtime::bounds::"))
                    && !contents.contains("use comline_runtime::")
                {
                    format!(
                        "// This file uses `comline_runtime` - add it to your Cargo.toml:\n\
                         // comline-runtime = {{ git = \"{RUNTIME_GIT}\", rev = \"{runtime_rev}\" }}\n{contents}"
                    )
                } else {
                    contents
                };
                Ok(GeneratedFile { path: PathBuf::from(format!("{namespace}.rs")), contents })
            })
            .chain(package.as_ref().map(|module| {
                // Loose files have no crate root to put it in: it gets a
                // file of its own, which a schema of that name would be.
                if schemas.iter().any(|(namespace, _)| namespace == PACKAGE_MODULE) {
                    return Err(eyre::eyre!(
                        "a schema named `{PACKAGE_MODULE}` would be overwritten by the package's \
                         `{PACKAGE_MODULE}.rs` (its `Services` and `serve`) - rename the schema"
                    ));
                }
                Ok(GeneratedFile {
                    path: PathBuf::from(format!("{PACKAGE_MODULE}.rs")),
                    contents: format!("{header}{}{}", module.docs, module.body),
                })
            }))
            .collect(),

        Mode::Lib => {
            let tree = NamespaceTree::build(schemas, &RustLayout)?;

            // Rendered before the manifest, which has to know what they use.
            let sources: HashMap<&str, String> = schemas
                .iter()
                .map(|(namespace, units)| Ok((namespace.as_str(), render(namespace, units)?)))
                .collect::<Result<_>>()?;

            // A protocol links the runtime, and so does any validation.
            let needs_runtime = sources.values().any(|s| s.contains("comline_runtime::"));
            // The async driver is behind the runtime's `async` feature.
            let needs_async = sources.values().any(|s| uses_async_driver(s));

            let needs_big_array = schemas.iter().any(|(_, units)| uses_big_array(units));

            // The package's `Services` and `serve`, at the crate root.
            let module = &package;
            // Each mapped encoding's package the crate's code names a type
            // of, unless it's a dependency already (`comline-runtime`, which
            // the official encodings come from).
            let referenced = |ty: &str| {
                sources
                    .values()
                    .chain(module.iter().map(|m| &m.body))
                    .any(|s| s.contains(ty))
            };
            let mut mapped: Vec<(&str, Option<&str>)> = Vec::new();
            let writes_json = |framing: &str| comline_codegen::encodings::writes_json(&req.encodings, framing);
            for name in comline_codegen::encodings::used(&req.schemas, &req.wire_format, &writes_json) {
                let mapping = &req.encodings[&name];
                if let Some(package) = &mapping.package {
                    if referenced(&mapping.type_path) && !mapped.iter().any(|(p, _)| p == package) {
                        mapped.push((package, mapping.version.as_deref()));
                    }
                }
            }

            let mut files = vec![GeneratedFile {
                path: PathBuf::from("Cargo.toml"),
                contents: cargo_toml(
                    &req.package,
                    &req.target.version,
                    needs_runtime,
                    needs_async,
                    std.needs_std_dependency,
                    needs_big_array,
                    &mapped,
                    runtime_rev,
                ),
            }];
            // The render closure takes every schema in the request, not just
            // the ones in this tree: a reference resolves against all of
            // them, including an external `std` this crate emits no file for.
            files.extend(tree.emit("src", &RustLayout, &|namespace, _units| {
                sources.get(namespace).cloned().unwrap_or_default()
            }));
            // The crate root says what to use, whatever the package's shape.
            let docs = match module {
                Some(module) => module.docs.clone(),
                None => no_connection_docs(req, schemas),
            };
            let root = files
                .iter_mut()
                .find(|f| f.path == Path::new("src/lib.rs"))
                .ok_or_else(|| eyre::eyre!("no crate root to put the package's docs and `serve` in"))?;
            root.contents = with_crate_docs(&root.contents, &docs);
            if let Some(module) = module {
                root.contents.push('\n');
                root.contents.push_str(&module.body);
            }
            Ok(files)
        }
    }
}

/// What Rust decides differently about the `src/` tree
/// ([`comline_codegen::modules`] holds the rest).
///
/// Three things: the extension, a module file *beside* its directory rather
/// than inside it (2021-edition style — `src/std.rs` + `src/std/http.rs`, no
/// `mod.rs`), with the crate root the one special case (`src/lib.rs`, not
/// `src.rs`), and `pub mod` as the declaration — which, unlike TypeScript's
/// `export * as`, is the same line whether the child is a schema or a
/// grouping, since Rust resolves `foo` to `foo.rs` or `foo/` itself.
///
/// Plus the one reserved root: `lib` is the crate root.
struct RustLayout;

impl TreeLayout for RustLayout {
    fn ext(&self) -> &str {
        "rs"
    }

    /// Beside the directory, except at the crate root.
    fn group_file(&self, prefix: &str, is_root: bool) -> String {
        if is_root {
            format!("{prefix}/lib.rs")
        } else {
            format!("{prefix}.rs")
        }
    }

    fn declare_child(&self, segment: &str, _child_is_leaf: bool) -> String {
        format!("pub mod {};\n", ident(segment))
    }

    fn reserved_roots(&self) -> &[&str] {
        &["lib"]
    }

    /// `src/std.rs` has to be *either* `std`'s own generated code *or* its
    /// `pub mod` declarations, and there is nowhere to put the other.
    fn ambiguity_reason(&self, _path: &str) -> String {
        "there's no single file for that to be".to_string()
    }

    /// A schema named `lib` used to be emitted straight over `src/lib.rs`,
    /// taking the whole `pub mod` tree with it. Core refuses the name when a
    /// package is compiled; this catches a `GenerateRequest` built by hand, since
    /// that is a public contract.
    ///
    /// The check is on a namespace's *first* segment, so `lib/foo` is
    /// refused too — it would make `lib` a grouping node whose own file is
    /// `src/lib.rs`, clobbering the crate root exactly as a schema named
    /// `lib` did. Core's own check covers both from a real project
    /// (`reserved_in_namespace` looks at every segment); this is for a
    /// `GenerateRequest` built by hand.
    fn reserved_root_reason(&self, _name: &str) -> String {
        "`src/lib.rs` is the crate root, so a schema there would overwrite \
         the module tree - rename the schema"
            .to_string()
    }
}

/// `lang_version` is the toolchain the target declared (`rust#1.85.0`), so
/// the crate states the version it was generated for rather than leaving a
/// consumer to discover it by failing to build.
#[allow(clippy::too_many_arguments)]
fn cargo_toml(
    pkg: &PackageMeta,
    lang_version: &str,
    needs_runtime: bool,
    needs_async: bool,
    needs_std_dep: bool,
    needs_big_array: bool,
    mapped: &[(&str, Option<&str>)],
    runtime_rev: &str,
) -> String {
    let mut deps = String::from("serde = { version = \"1\", features = [\"derive\"] }\n");
    if needs_big_array {
        deps.push_str(BIG_ARRAY_DEP);
        deps.push('\n');
    }
    if needs_runtime {
        let features = if needs_async {
            ", features = [\"async\"]"
        } else {
            ""
        };
        deps.push_str(&format!(
            "comline-runtime = {{ git = \"{RUNTIME_GIT}\", rev = \"{runtime_rev}\"{features} }}\n"
        ));
    }
    if needs_std_dep {
        deps.push_str(&format!(
            "comline_std = {{ git = \"{STD_GIT}\", rev = \"{STD_REV}\" }}\n"
        ));
    }
    // An encoding's implementation: a crate the mapping names, with the
    // version it asks for (any, if it asks for none).
    for (package, version) in mapped {
        let already = deps.lines().any(|line| {
            line.split_once(" = ")
                .is_some_and(|(name, _)| name == *package)
        });
        if !already {
            deps.push_str(&format!("{package} = \"{}\"\n", version.unwrap_or("*")));
        }
    }
    format!(
        "# Generated by Comline\n\
         [package]\n\
         name = \"{}\"\n\
         version = \"{}\"\n\
         edition = \"2024\"\n\
         rust-version = \"{lang_version}\"\n\
         # A schema namespace named `main` would otherwise be picked up as a\n\
         # binary target (`src/main.rs`) with no `fn main`. Core refuses that\n\
         # name outright now; this stays as a belt-and-braces guard for a\n\
         # `GenRequest` built by hand.\n\
         autobins = false\n\
         \n\
         [dependencies]\n\
         {deps}",
        pkg.name, pkg.version
    )
}

#[allow(clippy::too_many_arguments)]
fn schema_source(
    namespace: &str,
    units: &[FrozenUnit],
    schemas: &[(String, Vec<FrozenUnit>)],
    format: &str,
    external_std: bool,
    model: &Validation,
    on_decode: ValidateOnDecode,
    async_api: bool,
    encodings: &Encodings,
    req: &GenerateRequest,
    package_path: &str,
    package: Option<&PackageModule>,
) -> Result<String> {
    let has_protocol = units
        .iter()
        .any(|u| matches!(u, FrozenUnit::Protocol(_)));
    // Which runtime API this file's protocols use: the lockstep `Client` /
    // `Server`, a `Connection`, or both.
    let on_connection = |u: &FrozenUnit| match u {
        FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) => {
            Some(connections::on_connection_among(schemas, req.packages(), parameters))
        }
        _ => None,
    };
    let has_lockstep = units.iter().any(|u| on_connection(u) == Some(false));
    let has_connection = units.iter().any(|u| on_connection(u) == Some(true));
    // `async`: every protocol on a connection is async, on an
    // `AsyncConnection`, and none uses the blocking connection API.
    let has_async = async_api && has_connection;
    let has_blocking_connection = has_connection && !async_api;
    let errors: HashMap<u16, String> = error_names(units)
        .into_iter()
        .map(|(ordinal, name)| (ordinal, ident(&name)))
        .collect();
    let imports = import_paths(units, schemas, external_std);
    let file_bounds = FileBounds {
        model,
        namespace,
        helpers: RefCell::new(Helpers::default()),
    };

    // Only a `derive`d type needs serde, and a schema can legitimately
    // declare none - `std/validators` declares only validators, so its
    // generated file was an unused import and nothing else, which is a
    // warning a consumer cannot do anything about. A `type` alias needs no
    // derive either; a protocol does, for its generated params structs.
    let needs_serde = units.iter().any(|u| {
        matches!(
            u,
            FrozenUnit::Struct(_)
                | FrozenUnit::Error(_)
                | FrozenUnit::Enum(_)
                | FrozenUnit::Protocol(_)
        )
    });

    // The names this module declares, which the names its code uses from
    // elsewhere can't be imported under (`names`).
    let taken = declared_names(units, schemas, req.packages(), async_api, encodings);
    let use_line = |path: &str, names: &[&str]| use_line(path, names, &taken, false);

    let mut output = String::new();
    if needs_serde {
        output.push_str(&use_line("serde", &["Deserialize", "Serialize"]));
    }
    if has_lockstep {
        output.push_str(&use_line("comline_runtime::client", &["Client"]));
    }
    if has_async {
        output.push_str(&use_line(
            "comline_runtime::connection",
            &["Answer", "AsyncConnection", "AsyncDispatch", "AsyncPeer"],
        ));
        output.push_str(&use_line("comline_runtime::transport", &["AsyncTransport"]));
    }
    if has_blocking_connection {
        output.push_str(&use_line("comline_runtime::connection", &["Connection"]));
    }
    // A blocking dispatcher records its outcome in a `Reply`; an async one
    // returns an `Answer`.
    let blocking = has_lockstep || has_blocking_connection;
    if blocking {
        output.push_str(&self::use_line(
            "comline_runtime::contract",
            &[
                "Call",
                "CallError",
                "Dispatch",
                "Envelope",
                "Fault",
                "Kind",
                "Reply",
                "RuntimeError",
                "WireFormat",
            ],
            &taken,
            true,
        ));
    } else if has_protocol {
        output.push_str(&use_line(
            "comline_runtime::contract",
            &[
                "Call",
                "CallError",
                "Envelope",
                "Fault",
                "Kind",
                "RuntimeError",
                "WireFormat",
            ],
        ));
    }
    if has_blocking_connection {
        output.push_str(&use_line(
            "comline_runtime::contract",
            &["ConnectionFraming", "Peer", "ProtocolNumber"],
        ));
    } else if has_async {
        output.push_str(&use_line(
            "comline_runtime::contract",
            &["ConnectionFraming", "ProtocolNumber"],
        ));
    }
    if has_lockstep {
        output.push_str(&use_line("comline_runtime::serve", &["Server"]));
    }
    if blocking {
        output.push_str(&use_line("comline_runtime::transport", &["Transport"]));
    }
    // Where the imports above end: what the body names by mark (`names`)
    // and no import above covers is imported here, once the body is known.
    let imports_end = output.len();
    output.push('\n');

    if has_protocol {
        output.push_str(&format!(
            "/// Canonical digest of the frozen IR this file was generated from — the\n\
             /// two ends of a connection must agree on it, and the handshake checks.\n\
             pub const IR_HASH: u64 = {:#018x};\n\n",
            schema_ir_hash(units)
        ));
    }
    // JSON-RPC carries JSON whatever the package says, so only a file with
    // another protocol has use for the package's format.
    let needs_format = units
        .iter()
        .any(|u| matches!(u, FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) if !writes_json(parameters, encodings)));
    if package.is_some() {
        // The package's module defines these once, and this file refers to
        // them: what it says for the connection and for the format is the
        // same thing in every file. Kept `pub` here, so what named
        // `chat::CONNECTION_IR_HASH` before still does.
        let mut shared = Vec::new();
        if has_connection {
            shared.push("CONNECTION_IR_HASH");
        }
        if needs_format {
            shared.push("Format");
        }
        match shared.as_slice() {
            [] => {}
            [name] => output.push_str(&format!(
                "#[doc(hidden)]\npub use {package_path}::{name};\n\n"
            )),
            _ => output.push_str(&format!(
                "#[doc(hidden)]\npub use {package_path}::{{{}}};\n\n",
                shared.join(", ")
            )),
        }
    } else {
        if has_connection {
            output.push_str(&format!(
                "/// Digest of every schema in the package — what a connection's handshake\n\
                 /// checks, so both ends agree on each protocol's number.\n\
                 pub const CONNECTION_IR_HASH: u64 = {:#018x};\n\n",
                connections::connection_ir_hash(schemas)
            ));
        }
        if needs_format {
            output.push_str(&format!(
                "/// The package's wire format (`wire.format`): what this file's helpers\n\
                 /// encode with, and what the peer has to speak too.\n\
                 pub type Format = {format};\n\n"
            ));
        }
    }

    for unit in units {
        match unit {
            FrozenUnit::Struct(unit_items::Struct {
                name,
                fields,
                parameters,
                ..
            }) => {
                let members = validate::field_members(model, namespace, name, fields)?;
                let depth = comline_codegen::bounds::max_depth(parameters);
                output.push_str(&data_struct(
                    name,
                    fields,
                    &imports,
                    &members,
                    on_decode,
                    depth,
                    &file_bounds,
                )?);
            }
            FrozenUnit::Enum(unit_items::Enum { name, variants, .. }) => {
                output.push_str(&data_enum(name, variants));
            }
            FrozenUnit::Error(unit_items::Error {
                name,
                message,
                fields,
                ..
            }) => {
                let members = validate::field_members(model, namespace, name, fields)?;
                output.push_str(&error_struct(
                    name,
                    message,
                    fields,
                    &imports,
                    &members,
                    on_decode,
                    &file_bounds,
                )?);
            }
            FrozenUnit::TypeAlias(unit_items::TypeAlias { name, target, .. }) => {
                output.push_str(&type_alias(name, target, &imports));
            }
            FrozenUnit::Constant(unit_items::Constant {
                docstring,
                name,
                ty,
                value,
                ..
            }) => {
                output.push_str(&constant(
                    docstring.as_deref(),
                    name,
                    ty,
                    value.as_ref(),
                    namespace,
                    model,
                ));
            }
            FrozenUnit::Protocol(unit_items::Protocol {
                name,
                functions,
                parameters,
                ..
            }) => {
                output.push_str(&protocol(
                    name,
                    functions,
                    parameters,
                    schemas,
                    &errors,
                    &imports,
                    namespace,
                    model,
                    on_decode,
                    async_api,
                    encodings,
                    &file_bounds,
                    req,
                    package_path,
                    package,
                )?);
            }
            _ => {}
        }
    }
    output.push_str(&file_bounds.helpers.borrow().render());

    // The framings, format and handshake a body names by mark and no import
    // above covers.
    let extra: String = [
        ("::core::future", "Future"),
        ("comline_runtime::contract", "Datagram3Framing"),
        ("comline_runtime::format", "Json"),
        ("comline_runtime::framing", "JsonRpcFraming"),
        ("comline_runtime::handshake", "NoHandshake"),
    ]
    .iter()
    .filter(|(_, name)| names::marks(&output, name))
    .map(|(path, name)| use_line(path, &[name]))
    .collect();
    output.insert_str(imports_end, &extra);

    Ok(names::resolve(&output, &taken))
}

/// `use path::{names};` for the `names` a module doesn't declare itself;
/// empty when it declares them all. A name it declares is reached by its
/// full path instead ([`names::resolve`]). `wrap` puts the whole list on a
/// line of its own inside the braces, as rustfmt does past 100 columns.
fn use_line(path: &str, names: &[&str], taken: &HashSet<String>, wrap: bool) -> String {
    let kept: Vec<&str> = names
        .iter()
        .copied()
        .filter(|name| !taken.contains(*name))
        .collect();
    let mut s = match kept.as_slice() {
        [] => String::new(),
        [name] => format!("use {path}::{name};\n"),
        _ if wrap => format!("use {path}::{{\n    {},\n}};\n", kept.join(", ")),
        _ => format!("use {path}::{{{}}};\n", kept.join(", ")),
    };
    // A trait the module declares a name like is still imported, as `_`: its
    // methods (`fmt.decode(..)`) are only callable with it in scope. Not
    // every module calls one, and a warning there is one a consumer can't fix.
    for name in names
        .iter()
        .filter(|name| taken.contains(**name) && names::is_trait(name))
    {
        s.push_str(&format!(
            "#[allow(unused_imports)]\nuse {path}::{name} as _;\n"
        ));
    }
    s
}

/// Every type and value name a module declares: the schema's own, as Rust
/// identifiers, and the ones the generator derives from them.
fn declared_names(
    units: &[FrozenUnit],
    schemas: &[(String, Vec<FrozenUnit>)],
    packages: Packages<'_>,
    async_api: bool,
    encodings: &Encodings,
) -> HashSet<String> {
    let own = units.iter().filter_map(|unit| match unit {
        FrozenUnit::Struct(unit_items::Struct { name, .. })
        | FrozenUnit::Enum(unit_items::Enum { name, .. })
        | FrozenUnit::TypeAlias(unit_items::TypeAlias { name, .. })
        | FrozenUnit::Error(unit_items::Error {
            name,
            imported_from: None,
            ..
        })
        | FrozenUnit::Protocol(unit_items::Protocol { name, .. }) => Some(ident(name)),
        FrozenUnit::Constant(unit_items::Constant { name, .. }) => Some(name.clone()),
        _ => None,
    });
    own.chain(
        derived_names(units, schemas, packages, async_api, encodings)
            .into_iter()
            .map(|derived| derived.name),
    )
    .collect()
}

// ── data types ─────────────────────────────────────────────────────────────

fn field_lines(
    fields: &[FrozenUnit],
    imports: &HashMap<String, String>,
    file_bounds: &FileBounds,
) -> Result<String> {
    let mut s = String::new();
    for field in fields {
        if let FrozenUnit::Field(unit_items::Field {
            name, ty, optional, ..
        }) = field
        {
            // serde's own derive covers arrays up to 32; past that the field
            // goes through `serde_big_array`. `refuse_unsupported` has already
            // refused the cases this attribute can't reach.
            if !*optional && is_big_array(ty) {
                s.push_str("    #[serde(with = \"serde_big_array::BigArray\")]\n");
            }
            let rust = rust_type(ty, imports);
            let rust = if *optional {
                format!("$Option<{rust}>")
            } else {
                rust
            };
            s.push_str(&file_bounds.attribute(ty, *optional, "    ")?);
            s.push_str(&serde_rename(name, "    "));
            s.push_str(&format!("    pub {}: {rust},\n", ident(name)));
        }
    }
    Ok(s)
}

fn data_struct(
    name: &str,
    fields: &[FrozenUnit],
    imports: &HashMap<String, String>,
    members: &[Member],
    on_decode: ValidateOnDecode,
    depth: Option<u64>,
    file_bounds: &FileBounds,
) -> Result<String> {
    let lines = field_lines(fields, imports, file_bounds)?;
    // A depth limit (`@max_depth`): serde derives on a `remote` definition,
    // and the struct's own impls count the nesting around it. Decoding runs
    // the validators itself then, with no shadow type.
    if let Some(max) = depth {
        let name = ident(name);
        let validate =
            (on_decode != ValidateOnDecode::Off && validate::any_checks(members)).then(|| {
                let verb = if on_decode == ValidateOnDecode::First {
                    "validate_first"
                } else {
                    "validate"
                };
                format!("comline_runtime::validation::Validate::{verb}(&value)")
            });
        return Ok(format!(
            "#[derive(Debug, Clone)]\npub struct {name} {{\n{}}}\n\n{}{}",
            bounds::without_serde_attributes(&lines),
            bounds::depth_impls(&name, max, &lines, validate.as_deref()),
            validate::validate_impl(&name, "", members)?,
        ));
    }
    Ok(format!(
        "#[derive(Debug, Clone, $Serialize, $Deserialize)]\n{}pub struct {} {{\n{lines}}}\n\n{}{}",
        validate::try_from_attribute(&ident(name), on_decode, members),
        ident(name),
        validate::validate_impl(&ident(name), "", members)?,
        validate::decode_shadow(&ident(name), on_decode, members, &lines),
    ))
}

/// `type NAME = TARGET;` - transparent like Rust's own `type` (not a
/// newtype): `rust_type` already maps any type to a real Rust type
/// expression, named or primitive, so this is the same mapping every field
/// already goes through, just at the top level of the file instead of
/// inside a struct.
fn type_alias(name: &str, target: &TypeRef, imports: &HashMap<String, String>) -> String {
    format!(
        "pub type {} = {};\n\n",
        ident(name),
        rust_type(target, imports)
    )
}

/// `const MAX_RETRIES: u8 = 5` -> `pub const MAX_RETRIES: u8 = 5;`.
///
/// Declarations used to vanish here: a schema of nothing but constants
/// generated an empty file in both targets. The type is the declared one
/// the IR carries, next to the literal - never inferred from the literal,
/// which once emitted a `u8` constant as `u64`.
///
/// Rendered from the primitive directly rather than through
/// [`rust_type`]: a `const` is not a struct field, and the two differ. A
/// text constant is `&str` - `String` cannot be built in a `const`, and the
/// explicit `'static` a `const` would accept is what clippy's
/// `redundant_static_lifetimes` fires on, which is the same generated-code
/// noise the conditional serde import above exists to avoid.
fn constant(
    docstring: Option<&str>,
    name: &str,
    ty: &TypeRef,
    value: Option<&Literal>,
    namespace: &str,
    model: &Validation,
) -> String {
    // Validation refuses a constant that isn't a primitive with a value of
    // its type, so neither early return is reachable from a real build.
    // Emitting nothing rather than guessing keeps it that way.
    let Some(primitive) = ty.as_primitive() else {
        return String::new();
    };
    // A constant can name another, or an integer type's bound (core#168):
    // it's emitted with the value that comes to, as a literal is.
    let Some(Ok(value)) = value.map(|literal| model.value(namespace, literal)) else {
        return String::new();
    };
    let (ty, value) = match (primitive, value) {
        (PrimitiveType::String, Value::String(text)) => ("&str".to_string(), format!("{text:?}")),
        // A float constant written as an integer (`= 2`) needs a decimal
        // point to be a float in Rust.
        (p, Value::Integer(i)) if p.is_float() => (primitive_type(p).to_string(), format!("{i}.0")),
        (p, Value::Integer(i)) if p.is_integer() => (primitive_type(p).to_string(), i.to_string()),
        (PrimitiveType::Bool, Value::Bool(b)) => ("bool".to_string(), b.to_string()),
        _ => return String::new(),
    };

    let mut s = String::new();
    for line in docstring.unwrap_or_default().lines() {
        s.push_str(&format!("/// {line}\n"));
    }
    s.push_str(&format!("pub const {name}: {ty} = {value};\n\n"));
    s
}

/// An `error`'s payload struct, plus the `Display` that renders the `message`
/// the schema requires. Without it the sentence the author wrote was dropped
/// on the floor and a raised error printed as its `Debug` shape at best.
///
/// And `core::error::Error`, stable since Rust 1.81, below this generator's
/// floor.
fn error_struct(
    name: &str,
    message: &str,
    fields: &[FrozenUnit],
    imports: &HashMap<String, String>,
    members: &[Member],
    on_decode: ValidateOnDecode,
    file_bounds: &FileBounds,
) -> Result<String> {
    let field_names: Vec<String> = fields
        .iter()
        .filter_map(|f| match f {
            FrozenUnit::Field(unit_items::Field { name, .. }) => Some(name.clone()),
            _ => None,
        })
        .collect();
    let lines = field_lines(fields, imports, file_bounds)?;
    let name = &ident(name);
    Ok(format!(
        "#[derive(Debug, Clone, PartialEq, $Serialize, $Deserialize)]\n{}pub struct {name} {{\n{lines}}}\n\n\
         impl core::fmt::Display for {name} {{\n    \
             fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {{\n        \
                 {}\n    \
             }}\n\
         }}\n\n\
         impl core::error::Error for {name} {{}}\n\n{}{}",
        validate::try_from_attribute(name, on_decode, members),
        crate::message::render(message, &field_names).write_call("f"),
        validate::validate_impl(name, "", members)?,
        validate::decode_shadow(name, on_decode, members, &lines),
    ))
}

fn data_enum(name: &str, variants: &[FrozenUnit]) -> String {
    let mut s = format!(
        "#[derive(Debug, Clone, Copy, PartialEq, Eq, $Serialize, $Deserialize)]\npub enum {} {{\n",
        ident(name)
    );
    for variant in variants {
        if let FrozenUnit::EnumVariant(variant_name, _) = variant {
            s.push_str(&serde_rename(variant_name, "    "));
            s.push_str(&format!("    {},\n", ident(variant_name)));
        }
    }
    s.push_str("}\n\n");
    s
}

/// Every name this generator will invent for `units`, each described the way a
/// person reading a build failure needs it.
///
/// This is the half of collision checking that cannot live in
/// `comline-codegen`: what gets derived is a fact about *Rust* output, not
/// about the schema. Keep it in step with the emitters below — a name added
/// there and not here is a collision that still reaches the compiler.
fn derived_names(
    units: &[FrozenUnit],
    schemas: &[(String, Vec<FrozenUnit>)],
    packages: Packages<'_>,
    async_api: bool,
    encodings: &Encodings,
) -> Vec<Derived> {
    let mut derived = Vec::new();
    let mut any_protocol = false;
    let mut any_connection = false;
    let mut any_formatted = false;

    for unit in units {
        let FrozenUnit::Protocol(unit_items::Protocol {
            name: proto,
            functions,
            parameters,
            ..
        }) = unit
        else {
            continue;
        };
        any_protocol = true;
        let connection = connections::on_connection_among(schemas, packages, parameters);
        any_connection |= connection;
        any_formatted |= !writes_json(parameters, encodings);

        derived.push(Derived::new(
            format!("{proto}Error"),
            format!("protocol `{proto}`'s error union"),
        ));
        // An async protocol's dispatcher and sender say so in their names.
        let flavour = if connection && async_api { "Async" } else { "" };
        derived.push(Derived::new(
            format!("{proto}{flavour}Dispatcher"),
            format!("protocol `{proto}`'s dispatcher"),
        ));
        if connection {
            derived.push(Derived::new(
                format!("{proto}{flavour}Sender"),
                format!("protocol `{proto}`'s sender"),
            ));
        } else {
            derived.push(Derived::new(
                format!("{proto}Client"),
                format!("protocol `{proto}`'s client"),
            ));
        }
        derived.push(Derived::new(
            format!("{}_CALLS", screaming_snake(proto)),
            format!("protocol `{proto}`'s call table"),
        ));

        for function in functions {
            let FrozenUnit::Function(unit_items::Function {
                name,
                arguments,
                _return,
                ..
            }) = function
            else {
                continue;
            };
            let from = format!("protocol `{proto}`, function `{name}`");
            // A one-way function gets no error type (nowhere to deliver one).
            if _return.is_some() {
                derived.push(Derived::new(
                    format!("{proto}{}Error", pascal(name)),
                    format!("{from}'s error type"),
                ));
            }
            if !arguments.is_empty() {
                derived.push(Derived::new(
                    format!("{proto}{}Params", pascal(name)),
                    format!("{from}'s params struct"),
                ));
            }
        }
    }

    if any_protocol {
        derived.push(Derived::new("IR_HASH", "the schema's IR hash constant"));
    }
    if any_connection {
        derived.push(Derived::new(
            "CONNECTION_IR_HASH",
            "the package's connection hash constant",
        ));
    }
    if any_formatted {
        derived.push(Derived::new("Format", "the package's wire format type"));
    }
    derived
}

/// The package module's file in `code` mode, and so the one root name a
/// schema can't take there. In `lib` mode it's the crate root instead.
const PACKAGE_MODULE: &str = "connection";

/// The package's connection, as a module: what to use (its docs), what it
/// defines (its body), and what that means for the files beside it.
struct PackageModule {
    /// The `//!` lines that open the file (`code`) or the crate (`lib`):
    /// what a user of this package implements, serves, dials and calls.
    docs: String,
    /// The items.
    body: String,
    /// The protocols its `Services` / `ClientServices` provide, as
    /// `(namespace, name)`: their dispatchers are its business, not the
    /// reader's.
    covered: HashSet<(String, String)>,
    /// What it declares or imports at its top level, which a schema at the
    /// crate root (`lib` mode) can't be named like.
    reserved: Vec<String>,
}

/// The package's one connection, set up in one call: `Services` (what the
/// accepting side provides), `ClientServices` (what the dialling side does),
/// and `accept` / `serve` / `connect`, blocking or async. `None` when no
/// protocol this crate emits is on a connection, or when its protocols don't
/// share one (`comline generation` says why).
fn package_module(
    req: &GenerateRequest,
    schemas: &[(String, Vec<FrozenUnit>)],
    format: &str,
) -> Option<PackageModule> {
    let package = connections::package_connection_among(&req.schemas, req.packages()).ok()??;
    // Only what this crate emits: an external `std` provides nothing here.
    let emitted = |side: &[connections::Provided]| -> Vec<connections::Provided> {
        side.iter()
            .filter(|p| schemas.iter().any(|(ns, _)| *ns == p.namespace))
            .cloned()
            .collect()
    };
    let (server, client) = (emitted(&package.server), emitted(&package.client));
    if server.is_empty() && client.is_empty() {
        return None;
    }
    let asynchronous = req.async_api;
    let jsonrpc = package.framing == FRAMING_JSONRPC;
    // A connection on a framing other than `datagram@2` names it.
    let typed = jsonrpc || package.framing == FRAMING_DATAGRAM3;
    let unverified = package.handshake == HANDSHAKE_NONE;
    let comline2 = package.handshake == HANDSHAKE_COMLINE2;
    // A framing that writes JSON carries it whatever the package's format is.
    let encodings = &req.encodings;
    let fmt = if comline_codegen::encodings::writes_json(encodings, &package.framing) {
        type_of(encodings, FORMAT_JSON)
    } else {
        "Format"
    };
    let jsonrpc_framing = if typed {
        type_of(encodings, &package.framing)
    } else {
        ""
    };
    let comline_handshake = if typed && !unverified && !comline2 {
        type_of(encodings, &package.handshake)
    } else {
        ""
    };
    // A handshake that's neither `comline@1` nor `none` runs through
    // `accept_with` / `connect_with` whatever the framing is; those two keep
    // the constructors they always had.
    let custom = (package.handshake != IMPLICIT_HANDSHAKE && !unverified && !comline2)
        .then(|| type_of(encodings, &package.handshake));
    let framing_ty = type_of(encodings, &package.framing);
    // What the module imports, by the name its text uses: the connection's
    // own type is `Connection`, so the runtime's is reached by its path.
    let (conn, transport_ty, peer_ty, dispatcher, bound, (awaited, fn_kw)) = if asynchronous {
        (
            "comline_runtime::connection::AsyncConnection",
            "AsyncTransport",
            "AsyncPeer",
            "AsyncDispatcher",
            "",
            (".await", "async fn"),
        )
    } else {
        (
            "comline_runtime::connection::Connection",
            "Transport",
            "Peer",
            "Dispatcher",
            " + 'static",
            ("", "fn"),
        )
    };
    let open = |side: &str| -> String {
        let value = format!("{fmt}::default()");
        if comline2 {
            // `handshake`, set up by the caller: its outcome is kept.
            return format!(
                "{conn}::{side}_with(transport, {value}, {framing_ty}, &mut handshake, CONNECTION_IR_HASH){awaited}?"
            );
        }
        match (typed, unverified, asynchronous) {
            // A custom handshake runs through `_with`, blocking or async.
            (false, false, _) if custom.is_some() => format!(
                "{conn}::{side}_with(transport, {value}, {framing_ty}, &mut {}, CONNECTION_IR_HASH){awaited}?",
                custom.unwrap_or_default()
            ),
            (false, false, _) => format!("{conn}::{side}(transport, {value}, CONNECTION_IR_HASH){awaited}?"),
            (false, true, _) => format!("{conn}::new_unverified(transport, {value})"),
            (true, false, false) => format!(
                "{conn}::{side}_with(transport, {value}, {jsonrpc_framing}, &mut {comline_handshake}, CONNECTION_IR_HASH)?"
            ),
            (true, false, true) if custom.is_some() => format!(
                "{conn}::{side}_with(transport, {value}, {jsonrpc_framing}, &mut {comline_handshake}, CONNECTION_IR_HASH).await?"
            ),
            (true, false, true) => format!("{conn}::handshake(transport, {value}, {jsonrpc_framing}, CONNECTION_IR_HASH).await?"),
            (true, true, _) => format!("{conn}::with_framing_unverified(transport, {value}, {jsonrpc_framing})"),
        }
    };

    // The runtime items the module names, imported once.
    let mut contract = vec!["RuntimeError"];
    let mut reserved: Vec<String> = vec![
        "Format".into(),
        "Connection".into(),
        "RuntimeError".into(),
        transport_ty.into(),
    ];
    let mut imports: Vec<String> = Vec::new();
    if comline2 {
        contract.extend(["Reason"]);
        reserved.extend(
            [
                peer_ty,
                "Reason",
                "Negotiated",
                "Comline2Handshake",
                "c2",
                "Negotiation",
                "Unavailable",
            ]
            .map(String::from),
        );
        if asynchronous {
            imports.push("use comline_runtime::connection::AsyncPeer;".into());
        } else {
            contract.push("Peer");
        }
    }
    contract.sort_unstable();
    imports.push(match contract.as_slice() {
        [one] => format!("use comline_runtime::contract::{one};"),
        _ => format!("use comline_runtime::contract::{{{}}};", contract.join(", ")),
    });
    if comline2 {
        imports.push(
            "use comline_runtime::handshake::comline2::{self as c2, Comline2Handshake, Negotiated};".into(),
        );
    }
    imports.push(format!("use comline_runtime::transport::{transport_ty};"));
    if typed {
        reserved.push("Framing".into());
    }
    let mut l: Vec<String> = imports;
    l.push(String::new());
    l.push("/// The package's wire format (`wire.format`).".into());
    l.push(format!("pub type Format = {format};"));
    l.push(String::new());
    l.push("/// Digest of every schema in the package — what a connection's handshake".into());
    l.push("/// checks, so both ends agree on each protocol's number.".into());
    l.push(format!(
        "pub const CONNECTION_IR_HASH: u64 = {:#018x};",
        connections::connection_ir_hash(&req.schemas)
    ));
    l.push(String::new());
    // The connection's type, written once: every `accept`, `serve`,
    // `connect` and `provide_on` below returns or takes it, and a user
    // names it as `Connection<Tcp>`.
    if typed {
        l.push(format!(
            "/// The framing the package's connection runs on (`{}`).",
            package.framing
        ));
        l.push(format!("pub type Framing = {jsonrpc_framing};"));
        l.push(String::new());
    }
    l.push(
        "/// The package's connection over the transport `T`: what [`accept`] and [`connect`]"
            .into(),
    );
    if typed {
        l.push(format!(
            "/// return, written `Connection<Tcp>`: {} over [`Framing`].",
            if fmt == "Format" {
                "[`Format`]"
            } else {
                "JSON"
            }
        ));
        l.push(format!("pub type Connection<T> = {conn}<T, {fmt}, Framing>;"));
    } else {
        l.push("/// return, written `Connection<Tcp>`: [`Format`] over the default framing.".into());
        l.push(format!("pub type Connection<T> = {conn}<T, {fmt}>;"));
    }
    l.push(String::new());
    if comline2 {
        comline2_items(req, &package, asynchronous, &mut l).ok()?;
    }

    // What may stand for each protocol in `Services` / `ClientServices`: a
    // trait per protocol, which anything implementing the protocol's trait
    // satisfies, and `Absent` does to leave it out.
    let slot_of = |p: &connections::Provided| -> String {
        let mut name = String::from("Provide");
        for segment in comline_codegen::facts::namespace_segments(&p.namespace) {
            name.push_str(&pascal(segment));
        }
        name.push_str(&p.name);
        name
    };
    let slots: Vec<String> = {
        let mut seen: Vec<String> = Vec::new();
        for p in server.iter().chain(&client) {
            let slot = slot_of(p);
            if !seen.contains(&slot) {
                seen.push(slot);
            }
        }
        seen
    };
    reserved.push("Absent".into());
    reserved.extend(slots.iter().cloned());

    // Generic names that nothing else in the module can mean: a protocol
    // is named after its trait, and one named `Transport` or `Connection`
    // would otherwise hide the item the signatures below use.
    let used: HashSet<String> = reserved
        .iter()
        .cloned()
        .chain(
            [
                "T", "P", "Services", "ClientServices", "Option", "Some", "None", "Result", "Ok",
                "Err", "Vec", "String", "Box",
            ]
            .map(String::from),
        )
        .collect();
    let generic = |field: &str| -> String {
        let mut name = pascal(field);
        while used.contains(&name) {
            name.push_str("Impl");
        }
        name
    };

    // The name `Absent` stands for a protocol left out, in the fields a
    // subset doesn't give.
    // Only the types this package has: a link to one it lacks doesn't resolve.
    let sides_of = |servers: bool, clients: bool| -> String {
        let mut named = Vec::new();
        if servers {
            named.push("[`Services`]");
        }
        if clients {
            named.push("[`ClientServices`]");
        }
        named.join(" or ")
    };
    l.push(format!(
        "/// A protocol left out of {}: it isn't provided,",
        sides_of(!server.is_empty(), !client.is_empty())
    ));
    if comline2 {
        l.push("/// and the `comline@2` Hello doesn't list it unless this end calls it.".into());
    } else {
        l.push("/// and the connection has no dispatcher for it.".into());
    }
    l.push("#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]".into());
    l.push("pub struct Absent;".into());
    l.push(String::new());
    // One trait per protocol, with the two ways to fill its slot.
    let mut written: Vec<String> = Vec::new();
    for p in server.iter().chain(&client) {
        let slot = slot_of(p);
        if written.contains(&slot) {
            continue;
        }
        written.push(slot.clone());
        let path = format!("crate::{}::{}", segments(&p.namespace), ident(&p.name));
        l.push(format!(
            "/// What provides `{}` in {}: its trait's implementor, or [`Absent`].",
            display_path(&p.namespace, &p.name),
            sides_of(server.contains(p), client.contains(p))
        ));
        l.push("#[doc(hidden)]".into());
        l.push(format!("pub trait {slot} {{"));
        if comline2 {
            l.push("    /// Its entry in the Hello, when something provides it.".into());
            l.push("    const ENTRY: $Option<c2::ProtocolEntry<'static>>;".into());
        }
        l.push(format!(
            "    fn provide<T: {transport_ty}>(self, conn: &mut Connection<T>) -> $Result<(), RuntimeError>;"
        ));
        l.push("}".into());
        l.push(String::new());
        l.push(format!("impl {slot} for Absent {{"));
        if comline2 {
            l.push("    const ENTRY: $Option<c2::ProtocolEntry<'static>> = $None;".into());
        }
        l.push(format!(
            "    fn provide<T: {transport_ty}>(self, _conn: &mut Connection<T>) -> $Result<(), RuntimeError> {{"
        ));
        l.push("        $Ok(())".into());
        l.push("    }".into());
        l.push("}".into());
        l.push(String::new());
        l.push(format!("impl<P: {path}{bound}> {slot} for P {{"));
        if comline2 {
            l.push(format!(
                "    const ENTRY: $Option<c2::ProtocolEntry<'static>> = $Some({});",
                entry_const(&p.namespace, &p.name)
            ));
        }
        l.push(format!(
            "    fn provide<T: {transport_ty}>(self, conn: &mut Connection<T>) -> $Result<(), RuntimeError> {{"
        ));
        if comline2 {
            // A protocol the peer refused isn't registered: nothing will call
            // it, and `provide` would fail. With no Hello there's nothing to
            // check against.
            let agreed = if asynchronous {
                "negotiated(&conn.handle())"
            } else {
                "negotiated(&mut *conn)"
            };
            l.push(format!(
                "        if {agreed}.is_some_and(|n| !n.accepts({}.number)) {{",
                entry_const(&p.namespace, &p.name)
            ));
            l.push("            return $Ok(());".into());
            l.push("        }".into());
        }
        l.push(format!("        {path}{dispatcher}(self).provide_on(conn)"));
        l.push("    }".into());
        l.push("}".into());
        l.push(String::new());
    }

    // `Services<A, B>`, its generics, their bounds and the struct itself.
    struct Side {
        ty: &'static str,
        generics: String,
        bounds: String,
    }
    let mut declared: Vec<&'static str> = Vec::new();
    let mut side = |ty: &'static str,
                    provided: &[connections::Provided],
                    who: &str|
     -> Option<Side> {
        if provided.is_empty() {
            return None;
        }
        declared.push(ty);
        let names: Vec<String> = provided.iter().map(|p| generic(&p.field)).collect();
        let bounds: Vec<String> = provided
            .iter()
            .zip(&names)
            .map(|(p, g)| format!("{g}: {}", slot_of(p)))
            .collect();
        let generics = names.join(", ");
        let absent = vec!["Absent"; provided.len()].join(", ");
        l.push(format!(
            "/// What {who} provides: one field per protocol. Every field is a"
        ));
        l.push("/// protocol's implementation, or [`Absent`] to leave the protocol out;".into());
        l.push(format!(
            "/// `{ty}::new()` has them all absent, and `with_<field>` provides one."
        ));
        l.push(format!("pub struct {ty}<{generics}> {{"));
        for (p, g) in provided.iter().zip(&names) {
            l.push(format!("    pub {}: {g},", ident(&p.field)));
        }
        l.push("}".into());
        l.push(String::new());
        l.push(format!("impl {ty}<{absent}> {{"));
        l.push("    /// Nothing provided yet.".into());
        l.push("    pub fn new() -> Self {".into());
        l.push(format!("        {ty} {{"));
        for p in provided {
            l.push(format!("            {}: Absent,", ident(&p.field)));
        }
        l.push("        }".into());
        l.push("    }".into());
        l.push("}".into());
        l.push(String::new());
        l.push(format!("impl Default for {ty}<{absent}> {{"));
        l.push("    fn default() -> Self {".into());
        l.push("        Self::new()".into());
        l.push("    }".into());
        l.push("}".into());
        l.push(String::new());
        l.push(format!("impl<{generics}> {ty}<{generics}> {{"));
        for (i, p) in provided.iter().enumerate() {
            let mut into = names.clone();
            into[i] = "P".into();
            l.push(format!(
                "    /// Provide `{}` with `provider`, in place of what was there.",
                display_path(&p.namespace, &p.name)
            ));
            l.push(format!(
                "    pub fn with_{}<P: crate::{}::{}{bound}>(self, provider: P) -> {ty}<{}> {{",
                p.field,
                segments(&p.namespace),
                ident(&p.name),
                into.join(", ")
            ));
            l.push(format!("        {ty} {{"));
            for (j, q) in provided.iter().enumerate() {
                if i == j {
                    l.push(format!("            {}: provider,", ident(&q.field)));
                } else {
                    l.push(format!(
                        "            {}: self.{},",
                        ident(&q.field),
                        ident(&q.field)
                    ));
                }
            }
            l.push("        }".into());
            l.push("    }".into());
        }
        l.push("}".into());
        l.push(String::new());
        l.push(format!("impl<{}> {ty}<{generics}> {{", bounds.join(", ")));
        l.push(
            "    /// Provide every protocol given on `conn`: the peer's calls to them come here."
                .into(),
        );
        if comline2 {
            l.push("    /// The protocols left [`Absent`] aren't provided, and neither is one the".into());
            l.push(
                "    /// `comline@2` handshake didn't accept (the peer refused it): it is skipped."
                    .into(),
            );
        } else {
            l.push("    /// The protocols left [`Absent`] aren't provided.".into());
        }
        l.push(format!(
                "    pub fn provide_on<T: {transport_ty}>(self, conn: &mut Connection<T>) -> $Result<(), RuntimeError> {{"
            ));
        for p in provided {
            l.push(format!(
                "        {}::provide(self.{}, conn)?;",
                slot_of(p),
                ident(&p.field)
            ));
        }
        l.push("        $Ok(())".into());
        l.push("    }".into());
        if comline2 {
            l.push(String::new());
            l.push("    /// The Hello entries of the protocols given.".into());
            l.push("    #[doc(hidden)]".into());
            l.push("    pub fn entries(&self) -> $Vec<c2::ProtocolEntry<'static>> {".into());
            let entries: Vec<String> = provided
                .iter()
                .zip(&names)
                .map(|(p, g)| format!("<{g} as {}>::ENTRY", slot_of(p)))
                .collect();
            l.push(format!(
                "        [{}].into_iter().flatten().collect()",
                entries.join(", ")
            ));
            l.push("    }".into());
        }
        l.push("}".into());
        l.push(String::new());
        Some(Side {
            ty,
            generics,
            bounds: bounds.join(", "),
        })
    };
    let server_side = side("Services", &server, "the accepting side");
    let client_side = side("ClientServices", &client, "the dialling side");
    reserved.extend(declared.into_iter().map(String::from));

    // `<T: Transport, A: crate::x::A, ...>(transport: T, services: Services<A, ...>)`
    let signature = |name: &str, side: &Option<Side>, ret: &str| -> String {
        match side {
            Some(s) => format!(
                "pub {fn_kw} {name}<T: {transport_ty}, {}>(transport: T, services: {}<{}>) -> $Result<{ret}, RuntimeError> {{",
                s.bounds, s.ty, s.generics
            ),
            None => format!(
                "pub {fn_kw} {name}<T: {transport_ty}>(transport: T) -> $Result<{ret}, RuntimeError> {{"
            ),
        }
    };
    // `called`: what the other side provides, which this end lists in its
    // Hello to call.
    let body = |l: &mut Vec<String>,
                side: &Option<Side>,
                open: String,
                called: &[connections::Provided]| {
        if comline2 {
            let provided = if side.is_some() {
                "&services.entries()"
            } else {
                "&[]"
            };
            let called: Vec<String> = called
                .iter()
                .map(|p| entry_const(&p.namespace, &p.name))
                .collect();
            l.push(format!(
                "    let mut handshake = handshake({provided}, &[{}]);",
                called.join(", ")
            ));
            // An async connection's extensions are reached through a handle.
            let binding = if asynchronous && side.is_none() {
                "conn"
            } else {
                "mut conn"
            };
            l.push(format!("    let {binding} = {open};"));
            // What the handshake agreed goes with the connection, where
            // senders check each call against it.
            let negotiated = "handshake.negotiated().cloned().unwrap_or_else(|| unreachable!(\"a handshake that succeeded agreed something\"))";
            if asynchronous {
                l.push(format!(
                    "    AsyncPeer::extensions(&conn.handle()).insert(Negotiation {{ negotiated: {negotiated}, unavailable: $None }});"
                ));
            } else {
                l.push(format!(
                    "    Peer::extensions(&mut conn).insert(Negotiation {{ negotiated: {negotiated}, unavailable: $None }});"
                ));
            }
            if side.is_some() {
                l.push("    services.provide_on(&mut conn)?;".into());
            }
        } else if side.is_some() {
            l.push(format!("    let mut conn = {open};"));
            l.push("    services.provide_on(&mut conn)?;".into());
        } else {
            l.push(format!("    let conn = {open};"));
        }
        l.push("    $Ok(conn)".into());
        l.push("}".into());
        l.push(String::new());
    };

    l.push("/// Accept a connection over `transport`: run the handshake, then provide".into());
    l.push("/// every protocol in `services` on it. The connection comes back not yet".into());
    if asynchronous {
        l.push("/// running, so the caller can take a `handle()` to call the client with".into());
        l.push("/// before it runs.".into());
    } else {
        l.push(
            "/// served, for a server that calls the client first, or serves one call at".into(),
        );
        l.push("/// a time.".into());
    }
    l.push(signature("accept", &server_side, "Connection<T>"));
    body(&mut l, &server_side, open("accept"), &client);

    l.push("/// [`accept`], then serve every call until the peer leaves.".into());
    l.push(signature("serve", &server_side, "()"));
    let pass = if server_side.is_some() {
        "transport, services"
    } else {
        "transport"
    };
    if asynchronous {
        l.push(format!("    accept({pass}).await?.run().await"));
    } else {
        l.push(format!("    accept({pass})?.serve()"));
    }
    l.push("}".into());
    l.push(String::new());

    // With nothing to provide, there's no `services` to take and none to
    // mention.
    if client_side.is_some() {
        l.push(
            "/// Dial over `transport`: run the handshake, then provide every protocol in".into(),
        );
        l.push("/// `services`, which the server calls. Call the server's protocols through".into());
        l.push("/// their senders.".into());
    } else {
        l.push("/// Dial over `transport`: run the handshake. Call the server's protocols".into());
        l.push("/// through their senders.".into());
    }
    l.push(signature("connect", &client_side, "Connection<T>"));
    body(&mut l, &client_side, open("connect"), &server);

    // What the package's user is pointed at, first.
    let mut docs: Vec<String> = vec![
        format!(
            "The package's protocols share one connection: `{}` framing, the `{}` handshake. To use it:",
            package.framing, package.handshake
        ),
        String::new(),
    ];
    let traits = |provided: &[connections::Provided]| -> String {
        provided
            .iter()
            .map(|p| format!("`{}`", display_path(&p.namespace, &p.name)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let fields = |provided: &[connections::Provided]| -> String {
        provided
            .iter()
            .map(|p| format!("{}: ..", ident(&p.field)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if !server.is_empty() {
        docs.push(format!(
            "- Implement the trait of each protocol the server provides: {}.",
            traits(&server)
        ));
    }
    if !client.is_empty() {
        docs.push(format!(
            "- Implement the trait of each protocol the client provides: {}.",
            traits(&client)
        ));
    }
    let serve_args = if server.is_empty() {
        "transport".to_string()
    } else {
        format!("transport, Services {{ {} }}", fields(&server))
    };
    let connect_args = if client.is_empty() {
        "transport".to_string()
    } else {
        format!("transport, ClientServices {{ {} }}", fields(&client))
    };
    if asynchronous {
        docs.push(format!(
            "- Serve with [`serve`]`({serve_args}).await`, which runs until the peer leaves. [`accept`] hands the connection back first, not yet running: take its `handle()` to call the client, then `run().await` it."
        ));
        docs.push(format!(
            "- Dial with [`connect`]`({connect_args}).await`, then `run().await` the connection it returns."
        ));
    } else {
        docs.push(format!(
            "- Serve with [`serve`]`({serve_args})`, which serves every call until the peer leaves. [`accept`] hands the connection back first, for a server that calls the client or serves one call at a time."
        ));
        docs.push(format!("- Dial with [`connect`]`({connect_args})`."));
    }
    // A side provides a subset of its protocols as well as all of them.
    let subset_of = |ty: &str, provided: &[connections::Provided]| {
        provided
            .first()
            .map(|p| format!("`{ty}::new().with_{}(..)`", p.field))
    };
    let subset: Vec<String> = [
        subset_of("Services", &server),
        subset_of("ClientServices", &client),
    ]
    .into_iter()
    .flatten()
    .collect();
    docs.push(format!(
        "- To provide only some of a side's protocols, start from {} and add each with its `with_` method, or write [`Absent`] in the fields left out. {}",
        subset.join(" or "),
        if comline2 {
            "The `comline@2` Hello then lists what is provided and every protocol of the other side this end calls, and a protocol it doesn't list isn't on the connection."
        } else {
            "The connection then has a dispatcher for those only."
        }
    ));
    let call = |p: &connections::Provided| -> Option<String> {
        let function = first_function(&req.schemas, &p.namespace, &p.name)?;
        Some(if asynchronous {
            format!(
                "`{}AsyncSender::new(&conn.handle()).{function}(..).await`",
                p.name
            )
        } else {
            format!("`{}Sender::new(&mut conn).{function}(..)`", p.name)
        })
    };
    if let Some(example) = server.first().and_then(call) {
        docs.push(format!(
            "- Call the server from the dialling side: {example}."
        ));
    }
    if let Some(example) = client.first().and_then(call) {
        docs.push(format!(
            "- Call the client from the accepting side, on the connection [`accept`] returns or the peer a handler is given: {example}."
        ));
    }
    let lockstep = lockstep_lines(req, schemas);
    if !lockstep.is_empty() {
        docs.push(String::new());
        docs.extend(lockstep);
    }
    docs.push(String::new());
    docs.push(
        "[`Connection<T>`](Connection) names the connection over a transport `T`, written `Connection<Tcp>`; [`Format`] is the package's wire format."
            .into(),
    );

    let covered = server
        .iter()
        .chain(&client)
        .map(|p| (p.namespace.clone(), p.name.clone()))
        .collect();
    // The package module declares none of the names it uses (`names`).
    Some(PackageModule {
        docs: doc_lines(&docs),
        body: names::resolve(&l.join("\n"), &HashSet::new()),
        covered,
        reserved,
    })
}

/// `lines` as `//!` comments, one per line, for the top of a file or crate,
/// and a blank line after.
fn doc_lines(lines: &[String]) -> String {
    let mut docs: String = lines
        .iter()
        .map(|line| match line.is_empty() {
            true => "//!\n".to_string(),
            false => format!("//! {line}\n"),
        })
        .collect();
    docs.push('\n');
    docs
}

/// `contents` with `docs` (`//!` lines) at its top: after the comments that
/// open a generated file, before its first item, where an inner doc comment
/// has to be.
fn with_crate_docs(contents: &str, docs: &str) -> String {
    let mut at = 0;
    for line in contents.split_inclusive('\n') {
        let comment = line.starts_with("//") && !line.starts_with("//!");
        if !(comment || line.trim().is_empty()) {
            break;
        }
        at += line.len();
    }
    format!("{}{docs}{}", &contents[..at], &contents[at..])
}

/// The first function of the protocol `name` in the schema `namespace`, as
/// an identifier: what a doc's example calls.
fn first_function(
    schemas: &[(String, Vec<FrozenUnit>)],
    namespace: &str,
    name: &str,
) -> Option<String> {
    schemas
        .iter()
        .filter(|(ns, _)| ns == namespace)
        .flat_map(|(_, units)| units)
        .find_map(|unit| match unit {
            FrozenUnit::Protocol(unit_items::Protocol {
                name: proto,
                functions,
                ..
            }) if proto == name => functions.iter().find_map(|f| match f {
                FrozenUnit::Function(unit_items::Function { name, .. }) => Some(ident(name)),
                _ => None,
            }),
            _ => None,
        })
}

/// What the docs say of the protocols of the package's own that aren't on a
/// connection (the lockstep `Client` / `Server`): an introduction and a line
/// per protocol. Empty when there are none.
fn lockstep_lines(req: &GenerateRequest, schemas: &[(String, Vec<FrozenUnit>)]) -> Vec<String> {
    let mut lines = Vec::new();
    for (namespace, units) in schemas {
        if connections::is_dependency(req.packages(), namespace) {
            continue;
        }
        for unit in units {
            let FrozenUnit::Protocol(unit_items::Protocol {
                name, parameters, ..
            }) = unit
            else {
                continue;
            };
            if connections::on_connection_among(&req.schemas, req.packages(), parameters) {
                continue;
            }
            let path = display_path(namespace, name);
            let module = path.strip_suffix(name.as_str()).unwrap_or_default();
            let call = first_function(&req.schemas, namespace, name)
                .map_or_else(String::new, |function| format!(".{function}(..)"));
            lines.push(format!(
                "- `{path}`: implement the trait, serve it with `{module}{name}Dispatcher(provider).serve(&mut transport)`, and call it through `{module}{name}Client::connect(transport)?{call}`."
            ));
        }
    }
    if !lines.is_empty() {
        lines.insert(
            0,
            "These protocols are served and called one request at a time, with no connection:"
                .into(),
        );
        lines.insert(1, String::new());
    }
    lines
}

/// What the crate root says to use when the package has no connection of its
/// own: the lockstep protocols it does have, why its protocols don't share a
/// connection, or that it declares none.
fn no_connection_docs(req: &GenerateRequest, schemas: &[(String, Vec<FrozenUnit>)]) -> String {
    let mut docs: Vec<String> = Vec::new();
    if let Err(disagreement) =
        connections::package_connection_among(&req.schemas, req.packages())
    {
        docs.push(format!(
            "The package's protocols don't share one connection, so it has no `serve` or `connect` of its own: {}.",
            disagreement.reason
        ));
        docs.push(String::new());
        docs.push(
            "Provide each protocol on a connection of your own with its dispatcher's `provide_on`, and call it through its sender."
                .into(),
        );
    }
    let lockstep = lockstep_lines(req, schemas);
    let any_protocol = schemas
        .iter()
        .any(|(_, units)| units.iter().any(|u| matches!(u, FrozenUnit::Protocol(_))));
    if !lockstep.is_empty() {
        if !docs.is_empty() {
            docs.push(String::new());
        }
        docs.extend(lockstep);
    } else if docs.is_empty() && any_protocol {
        docs.push(
            "The protocols here are a dependency's: they're generated as types, and this package neither serves nor dials them."
                .into(),
        );
    } else if docs.is_empty() {
        docs.push(
            "This package declares no protocols: it holds types, so there is nothing to serve or dial."
                .into(),
        );
    }
    doc_lines(&docs)
}

/// A protocol's path as the generated code shows it, in Rust's own spelling:
/// `chat::admin::Admin`. A request's namespaces are `/`-joined (`chat/admin`),
/// which in front of `::` would mix the two. Text only: nothing numbered or
/// hashed is built from it.
fn display_path(namespace: &str, name: &str) -> String {
    let mut segments: Vec<&str> = comline_codegen::facts::namespace_segments(namespace).collect();
    segments.push(name);
    segments.join("::")
}

/// The name of a protocol's [`ProtocolEntry`](comline_codegen::facts::HelloEntry)
/// constant in the package module: `P_` and the protocol's path, upper case.
fn entry_const(namespace: &str, name: &str) -> String {
    let mut path: Vec<String> = comline_codegen::facts::namespace_segments(namespace)
        .map(screaming_snake)
        .collect();
    path.push(screaming_snake(name));
    format!("P_{}", path.join("_"))
}

/// The package module's `comline@2` items: this end's Hello as the facts it
/// is built from (the header, and one entry per protocol), `handshake()`
/// which builds it from the protocols provided and called, and what senders
/// check each call against.
fn comline2_items(
    req: &GenerateRequest,
    package: &connections::PackageConnection,
    asynchronous: bool,
    l: &mut Vec<String>,
) -> Result<()> {
    let parts = comline_codegen::facts::hello_parts(req, package)?;
    let params = comline_codegen::facts::Comline2Params::of(&package.handshake_value);
    let facts = req.facts.as_ref().expect("hello_parts() had facts");
    let hash = |bytes: &[u8; 16]| -> String {
        let bytes: Vec<String> = bytes.iter().map(|b| format!("{b:#04x}")).collect();
        format!("c2::Hash128([{}])", bytes.join(", "))
    };
    let release = |(major, minor, patch): (u32, u32, u32)| {
        format!("c2::Release::new({major}, {minor}, {patch})")
    };
    l.push(format!(
        "/// What this end's `comline@2` Hello holds whichever protocols it lists: version {} of",
        facts.version
    ));
    l.push(format!(
        "/// package `{}`, as its history records it, and the connection's encodings.",
        facts.id.as_deref().unwrap_or_default()
    ));
    l.push(
        "/// [`handshake`] adds the protocols this end provides and calls, one `P_` entry each."
            .into(),
    );
    l.push("#[doc(hidden)]".into());
    l.push("pub const HEADER: c2::HelloHeader<'static> = c2::HelloHeader {".into());
    l.push(format!(
        "    exchange: c2::Exchange::{},",
        pascal(&parts.exchange)
    ));
    l.push(format!("    package_id: {},", hash(&parts.package)));
    l.push(format!("    version: {},", release(parts.version)));
    l.push(format!("    pre: {:?},", parts.pre));
    l.push("    encodings: &[".into());
    for encoding in &parts.encodings {
        let kind = match encoding.kind {
            0 => "Format",
            1 => "Framing",
            _ => "Handshake",
        };
        l.push(format!(
            "        c2::Encoding {{ kind: c2::EncodingKind::{kind}, param_hash: {} }},",
            hash(&encoding.hash)
        ));
    }
    l.push("    ],".into());
    l.push("};".into());
    l.push(String::new());
    for p in &parts.protocols {
        let functions: Vec<String> = p
            .functions
            .iter()
            .map(|(f, n)| format!("`{f}` {n}"))
            .collect();
        l.push(format!(
            "/// `{}`, line {}, wire number {}: {}",
            display_path(&p.namespace, &p.name),
            p.line,
            p.number,
            functions.join(", ")
        ));
        l.push("#[doc(hidden)]".into());
        l.push(format!(
            "pub const {}: c2::ProtocolEntry<'static> = c2::ProtocolEntry {{",
            entry_const(&p.namespace, &p.name)
        ));
        l.push(format!("    number: {},", p.number));
        l.push(format!("    line: {},", release(p.release)));
        l.push(format!("    shape_hash: {},", hash(&p.shape_hash)));
        let numbers: Vec<String> = p.function_numbers().iter().map(u16::to_string).collect();
        l.push(format!("    functions: &[{}],", numbers.join(", ")));
        l.push("};".into());
        l.push(String::new());
    }
    let variant = |v: &str| pascal(v);
    l.push("/// The `comline@2` handshake, with the parameters the package states:".into());
    l.push(format!(
        "/// `scope = {}`, `newer_consumer = {}`, `same_version_differs = {}`, `exchange = {}`.",
        params.scope, params.newer_consumer, params.same_version_differs, params.exchange
    ));
    l.push("/// Its Hello lists the protocols `provided` and `called` and no others: the".into());
    l.push("/// peer refuses a listed protocol it doesn't have, and a protocol left out is".into());
    l.push("/// neither provided nor called on the connection.".into());
    l.push("#[doc(hidden)]".into());
    l.push("pub fn handshake(provided: &[c2::ProtocolEntry<'_>], called: &[c2::ProtocolEntry<'_>]) -> Comline2Handshake {".into());
    l.push("    let params = c2::Params {".into());
    l.push(format!(
        "        scope: c2::Scope::{},",
        variant(&params.scope)
    ));
    l.push(format!(
        "        newer_consumer: c2::NewerConsumer::{},",
        variant(&params.newer_consumer)
    ));
    l.push(format!(
        "        same_version_differs: c2::SameVersionDiffers::{},",
        variant(&params.same_version_differs)
    ));
    l.push(format!(
        "        exchange: c2::Exchange::{},",
        variant(&params.exchange)
    ));
    l.push("    };".into());
    l.push(
        "    c2::Comline2Handshake::new(params, c2::Hello::build(&HEADER, provided, called))"
            .into(),
    );
    l.push("}".into());
    l.push(String::new());
    l.push("/// The package's protocols on the connection, by wire number.".into());
    let paths: Vec<String> = parts
        .protocols
        .iter()
        .map(|p| {
            format!(
                "({}, \"{}\")",
                p.number,
                display_path(&p.namespace, &p.name)
            )
        })
        .collect();
    l.push(format!(
        "const PROTOCOLS: &[(u16, &str)] = &[{}];",
        paths.join(", ")
    ));
    l.push(String::new());
    l.push("fn protocol_path(number: u16) -> &'static str {".into());
    l.push(
        "    PROTOCOLS.iter().find(|(n, _)| *n == number).map_or(\"?\", |(_, path)| path)".into(),
    );
    l.push("}".into());
    l.push(String::new());
    l.push("/// What the `comline@2` handshake agreed, which `accept` / `connect` keep in".into());
    l.push("/// the connection's extensions.".into());
    l.push("#[derive(Debug, Clone)]".into());
    l.push("pub struct Negotiation {".into());
    l.push("    pub negotiated: Negotiated,".into());
    l.push("    /// The last call that wasn't made because the peer can't take it.".into());
    l.push("    pub unavailable: $Option<Unavailable>,".into());
    l.push("}".into());
    l.push(String::new());
    l.push("/// A call that wasn't sent because the peer can't take it: which, and why.".into());
    l.push("/// The call itself fails with `RuntimeError::Unavailable`, which carries no".into());
    l.push("/// detail; [`unavailable`] gives this.".into());
    l.push("#[derive(Debug, Clone, Copy, PartialEq, Eq)]".into());
    l.push("pub struct Unavailable {".into());
    l.push("    /// `namespace::Protocol`.".into());
    l.push("    pub protocol: &'static str,".into());
    l.push("    pub function: &'static str,".into());
    l.push("    /// Why the peer refused the protocol, or `None` when the peer lacks the".into());
    l.push("    /// function (`newer_consumer = degrade`).".into());
    l.push("    pub refused: $Option<Reason>,".into());
    l.push("}".into());
    l.push(String::new());
    l.push("impl ::core::fmt::Display for Unavailable {".into());
    l.push("    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {".into());
    l.push("        match self.refused {".into());
    l.push("            $Some(reason) => write!(f, \"`{}.{}` wasn't called: the connection refused protocol `{}` ({reason})\", self.protocol, self.function, self.protocol),".into());
    l.push("            $None => write!(f, \"`{}.{}` wasn't called: the peer lacks it\", self.protocol, self.function),".into());
    l.push("        }".into());
    l.push("    }".into());
    l.push("}".into());
    l.push(String::new());
    l.push("impl ::core::error::Error for Unavailable {}".into());
    l.push(String::new());
    let (bound, reach, hold) = if asynchronous {
        (
            "AsyncPeer",
            "&P",
            "let extensions = peer.extensions();",
        )
    } else {
        (
            "Peer",
            "&mut P",
            "let extensions = peer.extensions();",
        )
    };
    let check = if asynchronous {
        "check_call_async"
    } else {
        "check_call"
    };
    l.push(
        "/// What the connection's `comline@2` handshake agreed, if `accept` / `connect`".into(),
    );
    l.push("/// opened it.".into());
    l.push(format!(
        "pub fn negotiated<P: {bound}>(peer: {reach}) -> $Option<Negotiated> {{"
    ));
    l.push(format!("    {hold}"));
    l.push("    extensions.get::<Negotiation>().map(|n| n.negotiated.clone())".into());
    l.push("}".into());
    l.push(String::new());
    l.push("/// The protocols that connected although their wire shape differs from the".into());
    l.push("/// peer's at the same version (`same_version_differs = warn`), by path.".into());
    l.push(format!(
        "pub fn warnings<P: {bound}>(peer: {reach}) -> $Vec<&'static str> {{"
    ));
    l.push(format!("    {hold}"));
    l.push("    match extensions.get::<Negotiation>() {".into());
    l.push(
        "        $Some(n) => n.negotiated.warnings.iter().map(|p| protocol_path(*p)).collect(),"
            .into(),
    );
    l.push("        $None => $Vec::new(),".into());
    l.push("    }".into());
    l.push("}".into());
    l.push(String::new());
    l.push("/// The last call on this connection that failed with `Unavailable`: which".into());
    l.push("/// function, and why.".into());
    l.push(format!(
        "pub fn unavailable<P: {bound}>(peer: {reach}) -> $Option<Unavailable> {{"
    ));
    l.push(format!("    {hold}"));
    l.push("    extensions.get::<Negotiation>().and_then(|n| n.unavailable)".into());
    l.push("}".into());
    l.push(String::new());
    l.push("/// Whether `function` of `protocol` may be called: what each sender runs".into());
    l.push("/// before it writes a request. A connection opened some other way than".into());
    l.push("/// `accept` / `connect` has nothing to check against, and every call goes.".into());
    l.push("#[doc(hidden)]".into());
    l.push(format!(
        "pub fn {check}<P: {bound}>(peer: {reach}, protocol: u16, function: u16, path: &'static str, name: &'static str) -> $Result<(), RuntimeError> {{"
    ));
    l.push(if asynchronous {
        "    let mut extensions = peer.extensions();".to_string()
    } else {
        "    let extensions = peer.extensions();".to_string()
    });
    l.push("    let $Some(n) = extensions.get_mut::<Negotiation>() else {".into());
    l.push("        return $Ok(());".into());
    l.push("    };".into());
    l.push("    let error = match n.negotiated.check_call(protocol, function) {".into());
    l.push("        $Ok(()) => return $Ok(()),".into());
    l.push("        $Err(error) => error,".into());
    l.push("    };".into());
    l.push("    let refused = n.negotiated.protocols.iter().find(|p| p.number == protocol).and_then(|p| match p.state {".into());
    l.push(
        "        comline_runtime::handshake::comline2::ProtocolState::Refused { reason } => $Some(reason),"
            .into(),
    );
    l.push("        _ => $None,".into());
    l.push("    });".into());
    l.push(
        "    // A protocol this end doesn't have isn't refused by the peer: it's unknown.".into(),
    );
    l.push("    let refused = refused.or_else(|| (!n.negotiated.protocols.iter().any(|p| p.number == protocol)).then_some(Reason::UnknownProtocol));".into());
    l.push(
        "    n.unavailable = $Some(Unavailable { protocol: path, function: name, refused });"
            .into(),
    );
    l.push("    $Err(error)".into());
    l.push("}".into());
    l.push(String::new());
    Ok(())
}

/// One generated error type: the per-function `<Proto><Fn>Error`, or the
/// protocol-wide `<Proto>Error` union. `throws` is `(ordinal, error name)` in
/// the order the variants should appear.
///
/// With nothing to put in it this emits a **type alias to the never type**
/// rather than `pub enum Foo {}`. It names the same thing — a function that
/// declares no `!` cannot raise anything, and the wire has no ordinal for a
/// failure the schema never described — but it names it the way every Rust
/// reader already knows, and `Infallible` brings `Display`, `Copy`, `Eq` and
/// `Hash`, where an empty enum brings nothing at all. The name survives, so
/// hand-written code and docs that spell it keep working, and the
/// dispatcher's `match never {}` arm stays valid because `Infallible` is
/// uninhabited too.
///
/// A `Display` impl only makes sense on the real enum: the alias is a foreign
/// type, so implementing a trait for it here would not even compile.
fn error_type(name: &str, throws: &[(u16, String)]) -> String {
    if throws.is_empty() {
        return format!("pub type {name} = ::core::convert::Infallible;\n\n");
    }

    let mut s = format!("#[derive(Debug, Clone, PartialEq)]\npub enum {name} {{\n");
    for (_, err) in throws {
        s.push_str(&format!("    {err}({err}),\n"));
    }
    s.push_str("}\n\n");

    s.push_str(&format!(
        "impl core::fmt::Display for {name} {{\n    \
             fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {{\n        \
                 match self {{\n"
    ));
    for (_, err) in throws {
        s.push_str(&format!("            {name}::{err}(e) => e.fmt(f),\n"));
    }
    s.push_str("        }\n    }\n}\n\n");
    s.push_str(&format!("impl core::error::Error for {name} {{}}\n\n"));
    s
}

// ── protocol ───────────────────────────────────────────────────────────────

struct Arg {
    /// The schema's name: the params struct's field on the wire.
    name: String,
    /// The same as a Rust identifier ([`ident`]).
    ident: String,
    /// The type in the provider trait / client signatures (`&str`, `u32`, `Msg`).
    sig_ty: String,
    /// The type in the params struct — `&'a str` where `sig_ty` is `&str`,
    /// otherwise identical. The params struct decodes borrowed from the wire.
    field_ty: String,
    /// The params struct field's serde attribute checking its bounds, if any.
    bounds: String,
}

impl Arg {
    fn borrows(&self) -> bool {
        self.field_ty.contains("'a")
    }
}

struct FnInfo {
    /// The number a call to it carries: its position, or its wire number
    /// under a framing that calls by number.
    call: u16,
    /// What a call names it on the wire, and the call table holds: the
    /// schema's name, or under JSON-RPC's qualified method names
    /// `ns.Proto/name`.
    method: String,
    /// The same as a Rust identifier ([`ident`]).
    ident: String,
    params_ty: Option<String>,
    /// Whether the params struct needs a `<'a>` (any `&str` arg).
    params_borrows: bool,
    args: Vec<Arg>,
    ret: String,
    /// For a return with bounds: its wrapper type, and the attribute on the
    /// wrapper's field.
    ret_bounds: Option<(String, String)>,
    err_ty: String,
    /// `(ordinal, error struct type)` for each `!` on this function.
    throws: Vec<(u16, String)>,
    /// `_return: None` — fire-and-forget: `Client::notify`, the dispatcher
    /// writes no envelope, the trait method returns `()` with no error. An
    /// explicit `-> ()` (`TypeRef::Unit`) is *not* this — it's a normal
    /// request/response with an empty ack (§4.4).
    one_way: bool,
    /// `@timeout_ms = N` on the function — the client method calls
    /// `Client::call_with_timeout` with `Duration::from_millis(N)`.
    timeout_ms: Option<u64>,
}

impl FnInfo {
    /// The value the dispatcher encodes for a returned `value`: through the
    /// bounds wrapper, if the return has bounds.
    fn returned(&self, value: &str) -> String {
        match &self.ret_bounds {
            Some((wrapper, _)) => format!("{wrapper}({value})"),
            None => value.to_string(),
        }
    }

    /// What follows a client's `fmt.decode(payload)` to unwrap the bounds
    /// wrapper, if the return has one.
    fn unwrap_return(&self) -> String {
        match &self.ret_bounds {
            Some((wrapper, _)) => format!(".map(|r: {wrapper}| r.0)"),
            None => String::new(),
        }
    }
}

/// The `Framing` a protocol's generated `connect` / `serve` helpers wire up.
struct FramingChoice {
    /// The framing type as the code names it: a mark (`names`) for one the
    /// generator imports, e.g. `$JsonRpcFraming`.
    ty: String,
    /// Its path, e.g. `comline_runtime::framing::JsonRpcFraming`: what a doc
    /// says, which imports nothing.
    path: String,
    /// `true` for anything but the datagram default — those helpers pass the
    /// framing explicitly (`Client::connect_with_framing` / `Server::with_framing`)
    /// and the `Client` alias carries it as its third type parameter.
    explicit: bool,
}

/// Map one framing, by canonical name, to its choice: the type it maps to
/// in the request's encodings, which `encodings::check` has vouched for.
/// Every framing but the datagram ones is passed explicitly.
fn framing_for(name: &str, encodings: &Encodings) -> FramingChoice {
    use comline_core::schema::idl::annotations::{FRAMING_DATAGRAM, FRAMING_DATAGRAM2};
    FramingChoice {
        ty: names::mark(type_of(encodings, name)),
        path: type_of(encodings, name).to_string(),
        explicit: name != FRAMING_DATAGRAM && name != FRAMING_DATAGRAM2,
    }
}

/// The runtime's `none` handshake, by path (only a `none` protocol uses it).
const NO_HANDSHAKE: &str = "$NoHandshake";

/// Doc lines naming what an `@unverified` protocol gives up, and why, for
/// its dispatcher and client. Empty for a protocol that gives nothing up.
///
/// The reasons are the ones the protocol was frozen with
/// ([`unverified::frozen_reasons`]); nothing is recomputed from the
/// encodings, which a request doesn't carry.
fn unverified_doc(parameters: &[FrozenUnit]) -> Vec<String> {
    let set = unverified::frozen_set(parameters);
    if set.is_empty() {
        return vec![];
    }
    let mut doc = vec![format!("/// **Unverified:** gives up {}.", unverified::describe(set))];
    // One reason for everything given up reads once; a keyed one, per
    // guarantee that says something different.
    let mut groups: Vec<(Vec<Guarantee>, String)> = vec![];
    for (guarantee, reason) in unverified::frozen_reasons(parameters) {
        let Some(reason) = reason else { continue };
        match groups.iter_mut().find(|(_, r)| *r == reason) {
            Some((guarantees, _)) => guarantees.push(guarantee),
            None => groups.push((vec![guarantee], reason)),
        }
    }
    let several = groups.len() > 1 || groups.iter().any(|(guarantees, _)| guarantees.len() < set.len());
    for (guarantees, reason) in groups {
        doc.push(if several {
            format!("/// Reason given for {}: {reason}", unverified::describe(&guarantees))
        } else {
            format!("/// Reason given: {reason}")
        });
    }
    doc
}

/// `@handshake = "none"` (or the package default, which core has already
/// written here).
fn no_handshake_of(parameters: &[FrozenUnit]) -> bool {
    annotation(parameters, "handshake").as_deref() == Some(HANDSHAKE_NONE)
}

/// The type of a protocol's handshake when it's neither `comline@1` nor
/// `none`: a namespaced one, as mapped. Those two keep their own paths (the
/// runtime's `comline@1` constructors, and `NoHandshake`), so what's
/// generated for them doesn't change.
fn custom_handshake<'a>(parameters: &[FrozenUnit], encodings: &'a Encodings) -> Option<&'a str> {
    let name = connections::handshake_name(parameters);
    (name != IMPLICIT_HANDSHAKE && name != HANDSHAKE_NONE).then(|| type_of(encodings, &name))
}

fn framing_choice(parameters: &[FrozenUnit], encodings: &Encodings) -> FramingChoice {
    framing_for(&connections::framing_name(parameters), encodings)
}

/// Whether a protocol's framing writes JSON, which it carries whatever the
/// package's format is.
fn writes_json(parameters: &[FrozenUnit], encodings: &Encodings) -> bool {
    comline_codegen::encodings::writes_json(encodings, &connections::framing_name(parameters))
}

/// What a protocol's helpers encode with: JSON on a framing that writes it,
/// the package's `Format` otherwise.
fn format_of<'a>(parameters: &[FrozenUnit], encodings: &'a Encodings) -> &'a str {
    if writes_json(parameters, encodings) {
        type_of(encodings, FORMAT_JSON)
    } else {
        "Format"
    }
}

/// What a dispatcher's `provide_on` documents about its `Result`: the same on
/// every connection, blocking or async.
const PROVIDE_ERRORS: [&str; 3] = [
    "    /// Fails with `RuntimeError::Unavailable` when the connection ran a `comline@2`",
    "    /// handshake that didn't accept this protocol: the Hello didn't list it, or the",
    "    /// peer refused it. A connection opened without one accepts it.",
];

#[allow(clippy::too_many_arguments)]
fn protocol(
    proto: &str,
    functions: &[FrozenUnit],
    parameters: &[FrozenUnit],
    schemas: &[(String, Vec<FrozenUnit>)],
    errors: &HashMap<u16, String>,
    imports: &HashMap<String, String>,
    namespace: &str,
    model: &Validation,
    on_decode: ValidateOnDecode,
    async_api: bool,
    encodings: &Encodings,
    file_bounds: &FileBounds,
    req: &GenerateRequest,
    package_path: &str,
    package: Option<&PackageModule>,
) -> Result<String> {
    let framing = framing_choice(parameters, encodings);
    // On a connection: handlers take the peer, the dispatcher is provided
    // on a `Connection`, and a sender calls through any `Peer`.
    let connection = connections::on_connection_among(schemas, req.packages(), parameters);
    // `async`: an async trait, an `AsyncDispatcher` provided on an
    // `AsyncConnection`, and an `AsyncSender` calling through any
    // `AsyncPeer`. Only a connection protocol has an async form.
    let asynchronous = connection && async_api;
    let custom = custom_handshake(parameters, encodings);
    // The package's `Services` provides it on the connection, so the
    // dispatcher is what a reader needn't see: it stays `pub`, for the one
    // who provides a protocol by hand.
    let covered = package.is_some_and(|p| {
        connection && p.covered.contains(&(namespace.to_string(), proto.to_string()))
    });
    // How the dispatcher's doc says to open the connection it's provided on:
    // the side that provides it accepts, or for a client-provided protocol,
    // dials.
    let open = match (framing.explicit, no_handshake_of(parameters), asynchronous) {
        (_, false, false) if custom.is_some() => format!(
            "`$Connection::accept_with(transport, format, {}, &mut {}, CONNECTION_IR_HASH)`",
            framing.path,
            custom.unwrap_or_default()
        ),
        (_, false, true) if custom.is_some() => format!(
            "`$AsyncConnection::accept_with(transport, format, {}, &mut {}, CONNECTION_IR_HASH)`",
            framing.path,
            custom.unwrap_or_default()
        ),
        (_, true, false) => "`$Connection::accept_with` and `NoHandshake` (`@handshake = \"none\"`)".to_string(),
        (_, true, true) => "`$AsyncConnection::new_unverified` (`@handshake = \"none\"`)".to_string(),
        (false, false, false) => "`$Connection::accept(transport, format, CONNECTION_IR_HASH)`".to_string(),
        (false, false, true) => "`$AsyncConnection::accept(transport, format, CONNECTION_IR_HASH)`".to_string(),
        (true, false, false) => format!(
            "`$Connection::accept_with(transport, format, {}, &mut ComlineHandshake, CONNECTION_IR_HASH)`",
            framing.path
        ),
        (true, false, true) => {
            format!("`$AsyncConnection::handshake(transport, format, {}, CONNECTION_IR_HASH)`", framing.path)
        }
    };
    let open = if connections::Provider::of(parameters) == connections::Provider::Client {
        open.replace("::accept", "::connect")
    } else {
        open
    };
    let open = if connection && connections::handshake_name(parameters) == HANDSHAKE_COMLINE2 {
        "the package's `accept` / `serve` / `connect`, which run `comline@2` with this package's facts".to_string()
    } else {
        format!("{open}, or let the package's `serve` / `connect` do it")
    };
    // A framing that names its calls does so bare, or qualified by protocol.
    let method_names = MethodNames::of_protocol(parameters);
    // On a connection: the number its frames carry, and each call's.
    let addressing = if connection {
        Some(comline_codegen::facts::addressing_in(
            req, namespace, proto, parameters, functions,
        )?)
    } else {
        None
    };
    let number = addressing.as_ref().map_or(0, |a| a.protocol);
    let by_id = addressing.as_ref().is_some_and(|a| a.by_id);
    // Under `comline@2`, what a call is checked by before it's sent: the
    // function's wire number, and its name for the message when it can't be.
    let checks: Vec<Option<(u16, String)>> = functions
        .iter()
        .filter(|f| matches!(f, FrozenUnit::Function(_)))
        .enumerate()
        .map(|(i, f)| {
            let FrozenUnit::Function(unit_items::Function { name, .. }) = f else {
                unreachable!()
            };
            addressing
                .as_ref()
                .and_then(|a| a.checks.as_ref())
                .map(|c| (c[i], name.clone()))
        })
        .collect();
    let call_numbers: Vec<u16> = match &addressing {
        Some(a) => a.calls.clone(),
        None => (0..checks.len() as u16).collect(),
    };
    let check_line = |i: usize, peer: &str, asynchronous: bool| -> Option<String> {
        let (function, name) = checks[i].as_ref()?;
        let helper = if asynchronous {
            "check_call_async"
        } else {
            "check_call"
        };
        Some(format!(
            "        {package_path}::{helper}({peer}, Self::PROTOCOL, {function}, \"{}\", \"{name}\")?;",
            display_path(namespace, proto)
        ))
    };
    let mut fns: Vec<FnInfo> = functions
        .iter()
        .filter_map(|f| match f {
            FrozenUnit::Function(unit_items::Function {
                name,
                parameters,
                arguments,
                _return,
                throws,
                ..
            }) => Some(
                fn_info(
                    proto,
                    name,
                    parameters,
                    arguments,
                    _return,
                    throws,
                    errors,
                    imports,
                    file_bounds,
                )
                .map(|info| FnInfo {
                    method: connections::method_name(namespace, proto, name, method_names),
                    ..info
                }),
            ),
            _ => None,
        })
        .collect::<Result<_>>()?;
    for (f, call) in fns.iter_mut().zip(&call_numbers) {
        f.call = *call;
    }
    // What each function's arguments check, in `fns` order. An argument
    // carries checks only through a `type` alias.
    let param_members: Vec<Vec<Member>> = functions
        .iter()
        .filter_map(|f| match f {
            FrozenUnit::Function(unit_items::Function {
                name, arguments, ..
            }) => Some(validate::argument_members(
                model,
                namespace,
                &format!("{proto}.{name}"),
                arguments,
            )),
            _ => None,
        })
        .collect::<Result<_>>()?;

    let mut s = String::new();

    // 1. params struct per function that takes arguments
    for (f, members) in fns.iter().zip(&param_members) {
        if let Some(ty) = &f.params_ty {
            let lt = if f.params_borrows { "<'a>" } else { "" };
            s.push_str(&format!(
                "#[doc(hidden)]\n#[derive(Debug, Clone, $Serialize, $Deserialize)]\npub struct {ty}{lt} {{\n"
            ));
            for arg in &f.args {
                if arg.borrows() {
                    s.push_str("    #[serde(borrow)]\n");
                }
                s.push_str(&arg.bounds);
                s.push_str(&serde_rename(&arg.name, "    "));
                s.push_str(&format!("    pub {}: {},\n", arg.ident, arg.field_ty));
            }
            s.push_str("}\n\n");
            s.push_str(&validate::validate_impl(ty, lt, members)?);
        }
    }

    // 1b. a bounded return goes through a transparent wrapper that checks it
    for f in &fns {
        if let Some((wrapper, attr)) = &f.ret_bounds {
            s.push_str(&format!(
                "/// What [`{proto}`]'s `{}` returns, checked against its bounds on the wire.\n\
                 #[doc(hidden)]\n\
                 #[derive(Debug, $Serialize, $Deserialize)]\n\
                 #[serde(transparent)]\n\
                 pub struct {wrapper}(\n{attr}    pub {},\n);\n\n",
                f.method, f.ret
            ));
        }
    }

    // 2. one schema-only error type per request/response function. One-way
    //    functions have no error channel at all.
    for f in &fns {
        if f.one_way {
            continue;
        }
        s.push_str(&error_type(&f.err_ty, &f.throws));
    }

    // 2b. per-protocol union of every `!`, additive, for one broad handler
    let mut union: Vec<(u16, String)> = fns.iter().flat_map(|f| f.throws.clone()).collect();
    union.sort_by_key(|(ord, _)| *ord);
    union.dedup_by_key(|(ord, _)| *ord);
    let union_ty = format!("{proto}Error");
    s.push_str(&error_type(&union_ty, &union));
    for f in &fns {
        if f.throws.is_empty() {
            continue;
        }
        s.push_str(&format!(
            "impl From<{0}> for {union_ty} {{\n    fn from(e: {0}) -> Self {{\n        match e {{\n",
            f.err_ty
        ));
        for (_, err) in &f.throws {
            s.push_str(&format!(
                "            {}::{err}(x) => {union_ty}::{err}(x),\n",
                f.err_ty
            ));
        }
        s.push_str("        }\n    }\n}\n\n");
    }

    // 3. provider trait + the call table
    // The trait is the one place the bare name is an identifier; every
    // other item prefixes it (`{proto}Dispatcher`), which no keyword is.
    let proto_trait = ident(proto);
    if asynchronous {
        // Its handlers run inside the connection's future, which any
        // executor may move between threads.
        s.push_str(&format!(
            "pub trait {proto_trait}: Send + Sync + 'static {{\n"
        ));
    } else {
        s.push_str(&format!("pub trait {proto_trait} {{\n"));
    }
    // On a connection, every handler is given the peer that called it, to
    // call it back.
    let peer_arg = match (connection, asynchronous) {
        (true, true) => ", peer: &impl $AsyncPeer",
        (true, false) => ", peer: &mut impl $Peer",
        _ => "",
    };
    for f in &fns {
        let args = format!("{peer_arg}{}", sig_args(&f.args));
        if asynchronous {
            // Written out rather than `async fn` so the future is `Send`;
            // an implementation can still be an `async fn`.
            let output = if f.one_way {
                "()".to_string()
            } else {
                format!("$Result<{}, $Fault<{}>>", f.ret, f.err_ty)
            };
            s.push_str(&format!(
                "    fn {}(&self{args}) -> impl $Future<Output = {output}> + Send;\n",
                f.ident
            ));
        } else if f.one_way {
            s.push_str(&format!("    fn {}(&self{args});\n", f.ident));
        } else {
            // `Fault<E>` rather than a bare `E`: an implementation can fail
            // in ways its schema never described, and before this it could
            // only panic. `E` may be uninhabited while `Fault<E>` is not.
            s.push_str(&format!(
                "    fn {}(&self{args}) -> $Result<{}, $Fault<{}>>;\n",
                f.ident, f.ret, f.err_ty
            ));
        }
    }
    s.push_str("}\n\n");

    let calls_const = format!("{}_CALLS", screaming_snake(proto));
    s.push_str(&format!(
        "#[doc(hidden)]\npub const {calls_const}: &[&str] = &[{}];\n\n",
        fns.iter()
            .map(|f| format!("\"{}\"", f.method))
            .collect::<Vec<_>>()
            .join(", ")
    ));

    // `@handshake = "none"` (or the package default, which core has already
    // written here): connect and serve run the runtime's `NoHandshake`.
    let no_handshake = no_handshake_of(parameters);
    let unverified_doc = unverified_doc(parameters);

    // 4. dispatcher — implements the runtime `Dispatch` trait, or for an
    //    async protocol, `AsyncDispatch`
    if asynchronous {
        s.push_str(&async_dispatcher(
            proto,
            &proto_trait,
            &fns,
            &param_members,
            &calls_const,
            number,
            &open,
            &unverified_doc,
            on_decode,
            by_id,
            covered,
        ));
        let checks: Vec<Option<String>> = (0..fns.len())
            .map(|i| check_line(i, "self.0", true))
            .collect();
        s.push_str(&async_sender(proto, &fns, number, &unverified_doc, &checks));
        return Ok(s);
    }
    let mut l: Vec<String> = Vec::new();
    l.extend(unverified_doc.iter().cloned());
    if covered {
        l.push("#[doc(hidden)]".into());
    }
    l.push(format!("pub struct {proto}Dispatcher<S>(pub S);"));
    l.push(String::new());
    // `reply` is only touched by request/response arms; a protocol that is
    // entirely one-way never records anything.
    let reply_param = if fns.iter().all(|f| f.one_way) {
        "_reply"
    } else {
        "reply"
    };
    l.push(format!(
        "impl<S: {proto_trait}> $Dispatch for {proto}Dispatcher<S> {{"
    ));
    l.push("    fn calls(&self) -> &'static [&'static str] {".into());
    l.push(format!("        {calls_const}"));
    l.push("    }".into());
    l.push(String::new());
    if connection {
        // Its handlers take the peer, which only a connection has.
        l.push("    /// Only served on a connection, whose handlers are given the peer:".into());
        l.push("    /// anywhere else the caller hears a fault.".into());
        l.push("    fn dispatch<W: $WireFormat>(".into());
        l.push("        &self,".into());
        l.push("        _call: $Kind,".into());
        l.push("        _params: &[u8],".into());
        l.push("        _fmt: &W,".into());
        l.push("        reply: &mut $Reply,".into());
        l.push("    ) -> $Result<(), $RuntimeError> {".into());
        l.push("        reply.fault();".into());
        l.push("        $Ok(())".into());
        l.push("    }".into());
        l.push(String::new());
        l.push("    fn dispatch_with<P: $Peer>(".into());
        l.push("        &self,".into());
        l.push("        call: $Kind,".into());
        l.push("        params: &[u8],".into());
        l.push(format!("        {reply_param}: &mut $Reply,"));
        l.push("        peer: &mut P,".into());
        l.push("    ) -> $Result<(), $RuntimeError> {".into());
        l.extend(dispatch_arms(
            &fns,
            &param_members,
            &calls_const,
            "peer.format()",
            "peer",
            on_decode,
            false,
            by_id,
        ));
    } else {
        l.push("    fn dispatch<W: $WireFormat>(".into());
        l.push("        &self,".into());
        l.push("        call: $Kind,".into());
        l.push("        params: &[u8],".into());
        l.push("        fmt: &W,".into());
        l.push(format!("        {reply_param}: &mut $Reply,"));
        l.push("    ) -> $Result<(), $RuntimeError> {".into());
        l.extend(dispatch_arms(
            &fns,
            &param_members,
            &calls_const,
            "fmt",
            "",
            on_decode,
            false,
            by_id,
        ));
    }
    l.push("    }".into());
    l.push("}".into());
    l.push(String::new());
    l.push(format!("impl<S: {proto_trait}> {proto}Dispatcher<S> {{"));
    if connection {
        l.push("    /// This protocol's number on a connection.".into());
        l.push("    #[doc(hidden)]".into());
        l.push(format!(
            "    pub const PROTOCOL: $ProtocolNumber = {number};"
        ));
        l.push(String::new());
        l.push("    /// Provide this protocol on `conn`: the peer's calls to it come here.".into());
        l.push(format!("    /// Open `conn` with {open}."));
        l.push("    ///".into());
        l.extend(PROVIDE_ERRORS.map(String::from));
        l.push(
            "    pub fn provide_on<T: $Transport, W: $WireFormat, F: $ConnectionFraming>(".into(),
        );
        l.push("        self,".into());
        l.push("        conn: &mut $Connection<T, W, F>,".into());
        l.push("    ) -> $Result<(), $RuntimeError>".into());
        l.push("    where".into());
        l.push("        S: 'static,".into());
        l.push("    {".into());
        l.push("        conn.provide(Self::PROTOCOL, self)".into());
        l.push("    }".into());
    } else {
        if no_handshake {
            l.push("    /// Serve this protocol over `transport`. No handshake runs".into());
            l.push(
                "    /// (`@handshake = \"none\"`): nothing checks the peer's schema or encoding."
                    .into(),
            );
        } else if let Some(handshake) = custom {
            l.push("    /// Serve this protocol over `transport`, running its handshake".into());
            l.push(format!(
                "    /// (`{}`) against the peer first.",
                handshake.rsplit("::").next().unwrap_or(handshake)
            ));
        } else {
            l.push("    /// Serve this protocol over `transport`, running the connection".into());
            l.push(
                "    /// handshake (`IR_HASH` + `format`'s and the framing's names) against".into(),
            );
            l.push("    /// the peer first.".into());
        }
        let format = format_of(parameters, encodings);
        l.push(format!(
            "    /// Encodes with `{}`.",
            format.rsplit("::").next().unwrap_or(format)
        ));
        l.push("    pub fn serve<T: $Transport>(self, transport: &mut T) -> $Result<(), $RuntimeError> {".into());
        l.push(format!(
            "        self.serve_with_format(transport, {}::default())",
            names::mark(format)
        ));
        l.push("    }".into());
        l.push(String::new());
        l.push("    /// [`serve`](Self::serve), encoding with `format` instead.".into());
        l.push(
            "    pub fn serve_with_format<T: $Transport, W: $WireFormat>(self, transport: &mut T, format: W)".into(),
        );
        l.push("    -> $Result<(), $RuntimeError> {".into());
        let server = if framing.explicit {
            l.push(format!("        let framing = {};", framing.ty));
            "$Server::with_framing(self, format, framing)"
        } else {
            "$Server::new(self, format)"
        };
        if let Some(handshake) = no_handshake.then_some(NO_HANDSHAKE).or(custom) {
            l.push(format!(
                "        {server}.serve_with(transport, &mut {handshake}, IR_HASH)"
            ));
        } else {
            l.push(format!("        {server}.serve(transport, IR_HASH)"));
        }
        l.push("    }".into());
    }
    l.push("}".into());
    l.push(String::new());
    l.push(String::new());
    s.push_str(&l.join("\n"));

    // 5. consumer stub — wraps a `Client`, or on a connection, a `Peer`
    let mut l: Vec<String> = Vec::new();
    l.extend(unverified_doc.iter().cloned());
    // A connection's call takes the protocol number first.
    let protocol_arg = if connection { "Self::PROTOCOL, " } else { "" };
    if connection {
        l.push(format!(
            "/// Calls protocol `{proto}` on the other end of a connection: the peer a"
        ));
        l.push("/// `$Connection` reaches, or the one a handler was given.".into());
        l.push(format!(
            "pub struct {proto}Sender<'p, P: $Peer>(pub &'p mut P);"
        ));
        l.push(String::new());
        l.push(format!("impl<'p, P: $Peer> {proto}Sender<'p, P> {{"));
        l.push("    /// This protocol's number on a connection.".into());
        l.push("    #[doc(hidden)]".into());
        l.push(format!(
            "    pub const PROTOCOL: $ProtocolNumber = {number};"
        ));
        l.push(String::new());
        l.push("    pub fn new(peer: &'p mut P) -> Self {".into());
        l.push("        Self(peer)".into());
        l.push("    }".into());
    } else {
        let client_ty = if framing.explicit {
            format!("$Client<T, W, {}>", framing.ty)
        } else {
            "$Client<T, W>".to_string()
        };
        l.push(format!("pub struct {proto}Client<T, W>(pub {client_ty});"));
        l.push(String::new());
        l.push(format!(
            "impl<T: $Transport, W: $WireFormat> {proto}Client<T, W> {{"
        ));
        l.push(format!("    pub fn new(client: {client_ty}) -> Self {{"));
        l.push("        Self(client)".into());
        l.push("    }".into());
        l.push(String::new());
        if no_handshake {
            l.push(
                "    /// Bind to the provider. No handshake runs (`@handshake = \"none\"`).".into(),
            );
        } else {
            l.push("    /// Bind + run the connection handshake against the provider.".into());
        }
        l.push("    /// [`connect`](Self::connect), encoding with `format`.".into());
        l.push("    pub fn connect_with_format(transport: T, format: W) -> $Result<Self, $RuntimeError> {".into());
        if let Some(handshake) = no_handshake.then_some(NO_HANDSHAKE).or(custom) {
            let framing_expr = if framing.explicit {
                l.push(format!("        let framing = {};", framing.ty));
                "framing"
            } else {
                framing.ty.as_str()
            };
            l.push(format!(
                "        $Ok(Self($Client::connect_with(transport, format, {framing_expr}, &mut {handshake}, IR_HASH)?))"
            ));
        } else if framing.explicit {
            l.push(format!("        let framing = {};", framing.ty));
            l.push(
                "        $Ok(Self($Client::connect_with_framing(transport, format, framing, IR_HASH)?))"
                    .into(),
            );
        } else {
            l.push("        $Ok(Self($Client::connect(transport, format, IR_HASH)?))".into());
        }
        l.push("    }".into());
    }
    for (i, f) in fns.iter().enumerate() {
        let args = sig_args(&f.args);
        let param_expr = match &f.params_ty {
            Some(ty) => {
                let init = f
                    .args
                    .iter()
                    .map(|a| a.ident.clone())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("&{ty} {{ {init} }}")
            }
            None => "&()".to_string(),
        };
        // Both addresses — the framing picks (ordinal for datagram, name for
        // a name-oriented framing like JSON-RPC, wire number for one that
        // calls by number).
        let addr = format!("$Call::new({}, \"{}\")", f.call, f.method);
        let check = check_line(i, "&mut *self.0", false);
        l.push(String::new());
        if f.one_way {
            // Fire-and-forget: no reply, so no `CallError<E>`.
            l.push(format!(
                "    pub fn {}(&mut self{args}) -> $Result<(), $RuntimeError> {{",
                f.ident
            ));
            l.extend(check.clone());
            l.push(format!(
                "        self.0.notify({protocol_arg}{addr}, {param_expr})"
            ));
            l.push("    }".into());
            continue;
        }
        l.push(format!(
            "    pub fn {}(&mut self{args}) -> $Result<{}, $CallError<{}>> {{",
            f.ident, f.ret, f.err_ty
        ));
        l.extend(check);
        let call = match f.timeout_ms {
            Some(ms) => format!(
                "self.0.call_with_timeout({protocol_arg}{addr}, {param_expr}, core::time::Duration::from_millis({ms}))"
            ),
            None => format!("self.0.call({protocol_arg}{addr}, {param_expr})"),
        };
        l.push(format!("        let (reply, fmt) = {call}?;"));
        l.push("        match reply {".into());
        l.push(
            format!("            $Envelope::Ok(payload) => fmt.decode(payload){}.map_err($CallError::Runtime),", f.unwrap_return()),
        );
        for (ord, err) in &f.throws {
            l.push(format!(
                "            $Envelope::Err {{ id: {ord}u16, body }} => {{"
            ));
            l.push(format!("                let e: {err} = fmt.decode(body)?;"));
            l.push(format!(
                "                $Err($CallError::App({}::{err}(e)))",
                f.err_ty
            ));
            l.push("            }".into());
        }
        l.push(
            "            $Envelope::Err { id, .. } => $Err($CallError::Runtime($RuntimeError::Remote { id })),"
                .into(),
        );
        l.push(
            "            $Envelope::Fault => $Err($CallError::Runtime($RuntimeError::Provider)),"
                .into(),
        );
        l.push("        }".into());
        l.push("    }".into());
    }
    l.push("}".into());
    l.push(String::new());
    if !connection {
        // The package's format, without naming it at every call.
        let format = format_of(parameters, encodings);
        l.push(format!(
            "impl<T: $Transport> {proto}Client<T, {}> {{",
            names::mark(format)
        ));
        if no_handshake {
            l.push(
                "    /// Bind to the provider. No handshake runs (`@handshake = \"none\"`).".into(),
            );
        } else {
            l.push("    /// Bind + run the connection handshake against the provider.".into());
        }
        l.push(format!(
            "    /// Encodes with `{}`.",
            format.rsplit("::").next().unwrap_or(format)
        ));
        l.push("    pub fn connect(transport: T) -> $Result<Self, $RuntimeError> {".into());
        l.push(format!(
            "        Self::connect_with_format(transport, {}::default())",
            names::mark(format)
        ));
        l.push("    }".into());
        l.push("}".into());
        l.push(String::new());
    }
    l.push(String::new());
    s.push_str(&l.join("\n"));

    Ok(s)
}

/// An async protocol's dispatcher: `<Proto>AsyncDispatcher`, implementing
/// the runtime's `AsyncDispatch`, provided on an `AsyncConnection`.
#[allow(clippy::too_many_arguments)]
fn async_dispatcher(
    proto: &str,
    proto_trait: &str,
    fns: &[FnInfo],
    param_members: &[Vec<Member>],
    calls_const: &str,
    number: u16,
    open: &str,
    unverified_doc: &[String],
    on_decode: ValidateOnDecode,
    by_id: bool,
    hidden: bool,
) -> String {
    let mut l: Vec<String> = unverified_doc.to_vec();
    if hidden {
        l.push("#[doc(hidden)]".into());
    }
    l.push(format!("pub struct {proto}AsyncDispatcher<S>(pub S);"));
    l.push(String::new());
    l.push(format!(
        "impl<S: {proto_trait}> $AsyncDispatch for {proto}AsyncDispatcher<S> {{"
    ));
    l.push("    fn calls(&self) -> &'static [&'static str] {".into());
    l.push(format!("        {calls_const}"));
    l.push("    }".into());
    l.push(String::new());
    l.push("    async fn dispatch<'a, P: $AsyncPeer>(".into());
    l.push("        &'a self,".into());
    l.push("        call: $Kind,".into());
    l.push("        params: &'a [u8],".into());
    l.push("        peer: &'a P,".into());
    l.push("    ) -> $Result<$Answer, $RuntimeError> {".into());
    l.extend(dispatch_arms(
        fns,
        param_members,
        calls_const,
        "peer.format()",
        "peer",
        on_decode,
        true,
        by_id,
    ));
    l.push("    }".into());
    l.push("}".into());
    l.push(String::new());
    l.push(format!(
        "impl<S: {proto_trait}> {proto}AsyncDispatcher<S> {{"
    ));
    l.push("    /// This protocol's number on a connection.".into());
    l.push("    #[doc(hidden)]".into());
    l.push(format!(
        "    pub const PROTOCOL: $ProtocolNumber = {number};"
    ));
    l.push(String::new());
    l.push("    /// Provide this protocol on `conn`: the peer's calls to it come here.".into());
    l.push(format!("    /// Open `conn` with {open}."));
    l.push("    ///".into());
    l.extend(PROVIDE_ERRORS.map(String::from));
    l.push("    pub fn provide_on<T, W, F>(".into());
    l.push("        self,".into());
    l.push("        conn: &mut $AsyncConnection<T, W, F>,".into());
    l.push("    ) -> $Result<(), $RuntimeError>".into());
    l.push("    where".into());
    l.push("        T: $AsyncTransport,".into());
    l.push("        W: $WireFormat + Send + Sync + 'static,".into());
    l.push("        F: $ConnectionFraming + Send + Sync + 'static,".into());
    l.push("    {".into());
    l.push("        conn.provide(Self::PROTOCOL, self)".into());
    l.push("    }".into());
    l.push("}".into());
    l.push(String::new());
    l.push(String::new());
    l.join("\n")
}

/// An async protocol's sender: `<Proto>AsyncSender`, calling through any
/// `AsyncPeer` - an `AsyncConnection`'s handle, or the peer a handler was
/// given.
fn async_sender(
    proto: &str,
    fns: &[FnInfo],
    number: u16,
    unverified_doc: &[String],
    checks: &[Option<String>],
) -> String {
    let mut l: Vec<String> = unverified_doc.to_vec();
    l.push(format!(
        "/// Calls protocol `{proto}` on the other end of a connection: the peer an"
    ));
    l.push("/// `$AsyncConnection`'s handle reaches, or the one a handler was given.".into());
    l.push(format!(
        "pub struct {proto}AsyncSender<'p, P: $AsyncPeer>(pub &'p P);"
    ));
    l.push(String::new());
    l.push(format!(
        "impl<'p, P: $AsyncPeer> {proto}AsyncSender<'p, P> {{"
    ));
    l.push("    /// This protocol's number on a connection.".into());
    l.push("    #[doc(hidden)]".into());
    l.push(format!(
        "    pub const PROTOCOL: $ProtocolNumber = {number};"
    ));
    l.push(String::new());
    l.push("    pub fn new(peer: &'p P) -> Self {".into());
    l.push("        Self(peer)".into());
    l.push("    }".into());
    for (i, f) in fns.iter().enumerate() {
        let args = sig_args(&f.args);
        let param_expr = match &f.params_ty {
            Some(ty) => {
                let init = f
                    .args
                    .iter()
                    .map(|a| a.ident.clone())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("&{ty} {{ {init} }}")
            }
            None => "&()".to_string(),
        };
        let addr = format!("$Call::new({}, \"{}\")", f.call, f.method);
        l.push(String::new());
        if f.one_way {
            // Sent when called: nothing to await.
            l.push(format!(
                "    pub fn {}(&self{args}) -> $Result<(), $RuntimeError> {{",
                f.ident
            ));
            l.extend(checks[i].clone());
            l.push(format!(
                "        self.0.notify(Self::PROTOCOL, {addr}, {param_expr})"
            ));
            l.push("    }".into());
            continue;
        }
        l.push(format!(
            "    pub async fn {}(&self{args}) -> $Result<{}, $CallError<{}>> {{",
            f.ident, f.ret, f.err_ty
        ));
        l.extend(checks[i].clone());
        let call = match f.timeout_ms {
            Some(ms) => format!(
                "self.0.call_with_timeout(Self::PROTOCOL, {addr}, {param_expr}, core::time::Duration::from_millis({ms}))"
            ),
            None => format!("self.0.call(Self::PROTOCOL, {addr}, {param_expr})"),
        };
        l.push(format!("        let reply = {call}.await?;"));
        l.push("        let fmt = self.0.format();".into());
        l.push("        match reply.envelope() {".into());
        l.push(format!("            $Envelope::Ok(payload) => fmt.decode(payload){}.map_err($CallError::Runtime),", f.unwrap_return()));
        for (ord, err) in &f.throws {
            l.push(format!(
                "            $Envelope::Err {{ id: {ord}u16, body }} => {{"
            ));
            l.push(format!("                let e: {err} = fmt.decode(body)?;"));
            l.push(format!(
                "                $Err($CallError::App({}::{err}(e)))",
                f.err_ty
            ));
            l.push("            }".into());
        }
        l.push("            $Envelope::Err { id, .. } => $Err($CallError::Runtime($RuntimeError::Remote { id })),".into());
        l.push(
            "            $Envelope::Fault => $Err($CallError::Runtime($RuntimeError::Provider)),"
                .into(),
        );
        l.push("        }".into());
        l.push("    }".into());
    }
    l.push("}".into());
    l.push(String::new());
    l.push(String::new());
    l.join("\n")
}

/// The body of a dispatcher's `match` on the call: decode the params with
/// `fmt` (an expression: `fmt`, or `peer.format()` on a connection), run the
/// handler (given `peer` first when `peer` names it), and record the
/// outcome. Ends with the `match`'s closing brace.
///
/// `asynchronous`: the handler is awaited, and the outcome is the arm's
/// `Answer` rather than written into `reply`.
#[allow(clippy::too_many_arguments)]
fn dispatch_arms(
    fns: &[FnInfo],
    param_members: &[Vec<Member>],
    calls_const: &str,
    fmt: &str,
    peer: &str,
    on_decode: ValidateOnDecode,
    asynchronous: bool,
    by_id: bool,
) -> Vec<String> {
    let mut l: Vec<String> = Vec::new();
    if by_id {
        // A call carries its function's wire number, which isn't its
        // position: matched as it is.
        l.push("        let number = match call {".into());
        l.push("            $Kind::Id(number) => number,".into());
        l.push("            $Kind::Named(_) => return $Err($RuntimeError::UnknownCall),".into());
        l.push("        };".into());
        l.push("        match number {".into());
    } else {
        l.push(format!(
            "        match call.resolve({calls_const}).ok_or($RuntimeError::UnknownCall)? {{"
        ));
    }
    for (i, f) in fns.iter().enumerate() {
        let arm = if by_id { f.call } else { i as u16 };
        l.push(format!("            {arm} => {{"));
        // Params that will not decode are this call's failure, not the
        // connection's. A request/response call answers with a fault; a
        // one-way call has no response frame, so there is nowhere to say so
        // and it stops here. Doing this in the dispatcher rather than
        // leaving it to `Server` is what makes the call's arity count: the
        // server cannot see it.
        let on_undecodable: Vec<String> = match (f.one_way, asynchronous) {
            (true, false) => vec!["                    $Err(_) => return $Ok(()),".into()],
            (true, true) => {
                vec!["                    $Err(_) => return $Ok($Answer::none()),".into()]
            }
            (false, false) => vec![
                "                    $Err(_) => {".into(),
                "                        reply.fault();".into(),
                "                        return $Ok(());".into(),
                "                    }".into(),
            ],
            (false, true) => {
                vec!["                    $Err(_) => return $Ok($Answer::fault()),".into()]
            }
        };
        let call_args = match &f.params_ty {
            Some(ty) => {
                l.push(format!(
                    "                let p: {ty} = match {fmt}.decode(params) {{"
                ));
                l.push("                    $Ok(p) => p,".into());
                l.extend(on_undecodable);
                l.push("                };".into());
                // Params that decode but fail their checks stop the same way.
                if on_decode != ValidateOnDecode::Off && validate::any_checks(&param_members[i]) {
                    let stop: &[&str] = match (f.one_way, asynchronous) {
                        (true, false) => &["return $Ok(());"],
                        (true, true) => &["return $Ok($Answer::none());"],
                        (false, false) => &["reply.fault();", "return $Ok(());"],
                        (false, true) => &["return $Ok($Answer::fault());"],
                    };
                    l.extend(validate::params_check(stop));
                }
                f.args
                    .iter()
                    .map(|a| format!("p.{}", a.ident))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
            None => {
                l.push(format!(
                    "                let _: () = match {fmt}.decode(params) {{"
                ));
                l.push("                    $Ok(unit) => unit,".into());
                l.extend(on_undecodable);
                l.push("                };".into());
                String::new()
            }
        };
        let call_args = match (peer.is_empty(), call_args.is_empty()) {
            (true, _) => call_args,
            (false, true) => peer.to_string(),
            (false, false) => format!("{peer}, {call_args}"),
        };
        let call = format!(
            "self.0.{}({call_args}){}",
            f.ident,
            if asynchronous { ".await" } else { "" }
        );
        if asynchronous {
            if f.one_way {
                l.push(format!("                {call};"));
                l.push("                $Ok($Answer::none())".into());
            } else {
                l.push(format!("                match {call} {{"));
                l.push("                    $Ok(value) => {".into());
                l.push("                        let mut body = $Vec::new();".into());
                l.push(format!(
                    "                        {fmt}.encode(&{}, &mut body)?;",
                    f.returned("value")
                ));
                l.push("                        $Ok($Answer::ok(body))".into());
                l.push("                    }".into());
                for (ord, err) in &f.throws {
                    l.push(format!(
                        "                    $Err($Fault::App({}::{err}(e))) => {{",
                        f.err_ty
                    ));
                    l.push("                        let mut body = $Vec::new();".into());
                    l.push(format!(
                        "                        {fmt}.encode(&e, &mut body)?;"
                    ));
                    l.push(format!(
                        "                        $Ok($Answer::err({ord}u16, body))"
                    ));
                    l.push("                    }".into());
                }
                if f.throws.is_empty() {
                    l.push(
                        "                    $Err($Fault::App(never)) => match never {},".into(),
                    );
                }
                l.push(
                    "                    $Err($Fault::Internal) => $Ok($Answer::fault()),".into(),
                );
                l.push("                }".into());
            }
            l.push("            }".into());
            continue;
        }
        if f.one_way {
            // Run the handler; record nothing — the `Server` sees `Outcome::None`
            // and replies with nothing.
            l.push(format!("                {call};"));
        } else {
            l.push(format!("                match {call} {{"));
            l.push("                    $Ok(value) => {".into());
            l.push("                        let mut body = $Vec::new();".into());
            l.push(format!(
                "                        {fmt}.encode(&{}, &mut body)?;",
                f.returned("value")
            ));
            l.push("                        reply.ok(&body);".into());
            l.push("                    }".into());
            for (ord, err) in &f.throws {
                l.push(format!(
                    "                    $Err($Fault::App({}::{err}(e))) => {{",
                    f.err_ty
                ));
                l.push("                        let mut body = $Vec::new();".into());
                l.push(format!(
                    "                        {fmt}.encode(&e, &mut body)?;"
                ));
                l.push(format!(
                    "                        reply.err({ord}u16, &body);"
                ));
                l.push("                    }".into());
            }
            if f.throws.is_empty() {
                // The error type is `Infallible`, so this arm is unreachable -
                // it is what keeps the `match` exhaustive.
                l.push("                    $Err($Fault::App(never)) => match never {},".into());
            }
            l.push("                    $Err($Fault::Internal) => reply.fault(),".into());
            l.push("                }".into());
        }
        l.push("                $Ok(())".into());
        l.push("            }".into());
    }
    l.push("            _ => $Err($RuntimeError::UnknownCall),".into());
    l.push("        }".into());
    l
}

// `errors` and `imports` are two unrelated lookup tables (ordinal → error
// type name; bare name → origin namespace) - bundling them into one
// context struct just to dodge this lint would force every caller of
// `rust_type`/`arg_types` to carry an `errors` table they never use.
#[allow(clippy::too_many_arguments)]
fn fn_info(
    proto: &str,
    name: &str,
    parameters: &[FrozenUnit],
    arguments: &[FrozenArgument],
    ret: &Option<TypeRef>,
    throws: &[u16],
    errors: &HashMap<u16, String>,
    imports: &HashMap<String, String>,
    file_bounds: &FileBounds,
) -> Result<FnInfo> {
    let pascal_fn = pascal(name);
    let timeout_ms = annotation(parameters, "timeout_ms").and_then(|v| v.parse::<u64>().ok());
    let args: Vec<Arg> = arguments
        .iter()
        .map(|a| {
            let (sig_ty, field_ty) = arg_types(&a.ty, imports);
            Ok(Arg {
                name: a.name.clone(),
                ident: ident(&a.name),
                sig_ty,
                field_ty,
                bounds: file_bounds.attribute(&a.ty, false, "    ")?,
            })
        })
        .collect::<Result<_>>()?;
    let params_borrows = args.iter().any(Arg::borrows);
    let params_ty = if args.is_empty() {
        None
    } else {
        Some(format!("{proto}{pascal_fn}Params"))
    };
    let one_way = ret.is_none();
    let ret_bounds = match ret {
        Some(ty) => {
            let attr = file_bounds.attribute(ty, false, "    ")?;
            (!attr.is_empty()).then(|| (format!("__{proto}{pascal_fn}Return"), attr))
        }
        None => None,
    };
    let ret = match ret {
        None | Some(TypeRef::Unit) => "()".to_string(),
        Some(ty) => rust_type(ty, imports),
    };
    // A one-way function carries no `!` (nowhere to deliver it); ignore any.
    let throws: &[u16] = if one_way { &[] } else { throws };
    let throws: Vec<(u16, String)> = throws
        .iter()
        .map(|ord| {
            (
                *ord,
                errors
                    .get(ord)
                    .cloned()
                    .unwrap_or_else(|| format!("UnknownError{ord}")),
            )
        })
        .collect();
    Ok(FnInfo {
        call: 0,
        method: name.to_string(),
        ident: crate::ident::method_ident(name),
        params_ty,
        params_borrows,
        args,
        ret,
        err_ty: format!("{proto}{pascal_fn}Error"),
        throws,
        one_way,
        timeout_ms,
        ret_bounds,
    })
}

/// The text of a scalar `@key = value` annotation (frozen as
/// `FrozenUnit::Property`), by key.
///
/// The frozen value is typed now, so this renders it back to text for the
/// callers that only interpolate it. A caller that cares *which kind* of
/// value it got should match `ConfigValue` instead.
fn annotation<'a>(parameters: &'a [FrozenUnit], key: &str) -> Option<Cow<'a, str>> {
    parameters.iter().find_map(|p| match p {
        FrozenUnit::Property { name, value } if name == key => value.as_text(),
        _ => None,
    })
}

/// `(signature type, params-struct field type)` for a function argument.
/// A `str` / `string` arg is passed by reference and decoded borrowed from
/// the receive buffer; everything else is owned (borrowed arrays / nested
/// borrowed structs are a follow-up).
fn arg_types(ty: &TypeRef, imports: &HashMap<String, String>) -> (String, String) {
    match ty {
        TypeRef::Primitive(PrimitiveType::String) => ("&str".to_string(), "&'a str".to_string()),
        _ => {
            let owned = rust_type(ty, imports);
            (owned.clone(), owned)
        }
    }
}

// ── name / type helpers ────────────────────────────────────────────────────

/// The `, name: ty, name: ty` suffix for a method taking `args` after `&self`
/// / `&mut self` — empty when there are none.
fn sig_args(args: &[Arg]) -> String {
    if args.is_empty() {
        return String::new();
    }
    let list = args
        .iter()
        .map(|a| format!("{}: {}", a.ident, a.sig_ty))
        .collect::<Vec<_>>()
        .join(", ");
    format!(", {list}")
}

/// Bare name as *this* schema binds it → the full path to write for it,
/// already including `crate::` or `comline_std::` as appropriate.
///
/// [`SymbolTable`] does the resolving; this only renders. The split matters
/// because rendering is where the two targets genuinely part ways:
/// TypeScript writes the bare name plus an `import type` header, Rust writes
/// the qualified path inline and has no import block at all.
///
/// The map's value is the **whole path, ending in the name the other schema
/// declares** - not a prefix to append the bound name to. The two differ
/// exactly when there is an alias: `use shared::Shared as Aliased` binds
/// `Aliased` here while `shared` still exports only `Shared`, so the path to
/// write is `crate::shared::Shared`. Appending the bound name instead
/// produced `crate::shared::Aliased`, which names nothing
/// (`error[E0425]: cannot find type \`Aliased\` in module \`crate::shared\``).
/// That is what [`Origin::declared`] exists to keep separate.
fn import_paths(
    units: &[FrozenUnit],
    schemas: &[(String, Vec<FrozenUnit>)],
    external_std: bool,
) -> HashMap<String, String> {
    // Every namespace an import names is nameable here, whether or not this
    // request carries its schema. Unlike TypeScript - which points at a file
    // it wrote, and so must refuse to name a schema it didn't - Rust writes
    // a module path into a crate it controls completely: an origin either
    // lands in this crate's own module tree (everything is inlined by
    // default) or in `comline_std`. There is no third case to narrow to.
    let table = SymbolTable::with_external(units, schemas, |_| true);

    let mut map = HashMap::new();
    for unit in units {
        let FrozenUnit::Import(unit_items::Import { path, alias, .. }) = unit else {
            continue;
        };
        if path.ends_with("::*") {
            continue; // the glob marker itself binds no name
        }
        let Some((_, declared)) = path.rsplit_once("::") else {
            continue; // a bare single-segment path binds no name here
        };
        let bound = alias.clone().unwrap_or_else(|| declared.to_string());
        if let Some(origin) = table.origin(&bound) {
            map.insert(bound, rust_path(origin, external_std));
        }
    }
    map
}

/// Where an [`Origin`] is written from, in Rust's own spelling.
///
/// Every non-local schema (a declared dependency or `std`) is inlined into
/// the same generated crate's module tree as the consumer's own schemas by
/// default, so a resolved reference is normally
/// `crate::<namespace>::<name>` regardless of origin. The one exception is
/// `std` specifically when `external_std` is on, where it points outside the
/// crate at `comline_std::<rest>::<name>` instead - `rest` being the
/// namespace with its leading `std` segment stripped, since `comline_std` is
/// its own crate root rather than something nested under `std`.
fn rust_path(origin: &Origin, external_std: bool) -> String {
    let Origin {
        namespace,
        declared,
    } = origin;
    if external_std && is_std_namespace(namespace) {
        let prefix = match namespace.strip_prefix("std/") {
            Some(rest) => format!("comline_std::{}", segments(rest)),
            None => "comline_std".to_string(),
        };
        return format!("{prefix}::{}", ident(declared));
    }
    format!("crate::{}::{}", segments(namespace), ident(declared))
}

/// A namespace's `/`-separated segments as a `::` module path.
fn segments(namespace: &str) -> String {
    namespace
        .split('/')
        .map(ident)
        .collect::<Vec<_>>()
        .join("::")
}

fn rust_type(ty: &TypeRef, imports: &HashMap<String, String>) -> String {
    match ty {
        TypeRef::Primitive(p) => primitive_type(*p).to_string(),
        // The map already holds the full path, which is what makes an
        // aliased import resolve to the name the other schema really
        // exports rather than to this schema's name for it.
        TypeRef::Named(name) => imports.get(name).cloned().unwrap_or_else(|| ident(name)),
        // An array of `char` is a string, whatever its bound.
        TypeRef::Array { element, .. } if **element == TypeRef::Primitive(PrimitiveType::Char) => {
            "$String".to_string()
        }
        TypeRef::Array {
            element,
            length: None,
            ..
        } => format!("$Vec<{}>", rust_type(element, imports)),
        TypeRef::Array {
            element,
            length: Some(n),
            ..
        } => {
            format!("[{}; {n}]", rust_type(element, imports))
        }
        TypeRef::Unit => "()".to_string(),
        // Refused by `refuse_unsupported` before anything is rendered.
        TypeRef::Union(_) => unreachable!("refuse_unsupported refuses unions"),
    }
}

fn primitive_type(p: PrimitiveType) -> &'static str {
    match p {
        // IDL spells signed integers with an `s` prefix; Rust's own
        // primitives are always `i`-prefixed.
        PrimitiveType::S8 => "i8",
        PrimitiveType::S16 => "i16",
        PrimitiveType::S32 => "i32",
        PrimitiveType::S64 => "i64",
        PrimitiveType::S128 => "i128",
        PrimitiveType::U8 => "u8",
        PrimitiveType::U16 => "u16",
        PrimitiveType::U32 => "u32",
        PrimitiveType::U64 => "u64",
        PrimitiveType::U128 => "u128",
        PrimitiveType::F32 => "f32",
        PrimitiveType::F64 => "f64",
        PrimitiveType::Bool => "bool",
        PrimitiveType::String => "$String",
        // One Unicode scalar value, as Rust's own `char` is.
        PrimitiveType::Char => "char",
    }
}

/// The dependency line a crate needs once a field is a fixed array longer
/// than serde's derive covers.
const BIG_ARRAY_DEP: &str = "serde-big-array = \"0.5\"";

/// A fixed array past serde's built-in 32.
fn is_big_array(ty: &TypeRef) -> bool {
    matches!(ty, TypeRef::Array { length: Some(n), .. } if *n > 32)
}

/// Whether any struct or error field here needs `serde_big_array`.
fn uses_big_array(units: &[FrozenUnit]) -> bool {
    units.iter().any(|unit| match unit {
        FrozenUnit::Struct(unit_items::Struct { fields, .. }) | FrozenUnit::Error(unit_items::Error { fields, .. }) => fields.iter().any(
            |f| matches!(f, FrozenUnit::Field(unit_items::Field { ty, optional: false, .. }) if is_big_array(ty)),
        ),
        _ => false,
    })
}

// `import_paths` is private, so unlike the rest of this generator's
// behavior (covered by `tests/generate.rs`, alongside the shared
// `generation/conformance` corpus) it can only be tested from inside this
// file.
#[cfg(test)]
mod tests {
    use super::*;

    fn import(path: &str, alias: Option<&str>) -> FrozenUnit {
        FrozenUnit::Import(unit_items::Import { path: path.to_string(), alias: alias.map(str::to_string), span: (0, 0) })
    }

    /// The schema list is empty on purpose: it does not restrict what Rust
    /// can name, because every origin is either inlined into this crate or
    /// in `comline_std`. What each case below is really about is the *path*
    /// rendered for a resolved name.
    fn paths(units: &[FrozenUnit], external_std: bool) -> HashMap<String, String> {
        import_paths(units, &[], external_std)
    }

    #[test]
    fn a_plain_import_resolves_to_a_crate_qualified_prefix() {
        let units = vec![import("shared::http::Request", None)];
        let map = paths(&units, false);
        assert_eq!(
            map.get("Request"),
            Some(&"crate::shared::http::Request".to_string())
        );
    }

    #[test]
    fn an_aliased_import_resolves_to_the_name_the_other_schema_exports() {
        // `UUID` is this schema's name for it; `external::uuid` exports
        // `Uuid`. The path has to use the exported name - writing
        // `crate::external::uuid::UUID` names nothing.
        let units = vec![import("external::uuid::Uuid", Some("UUID"))];
        let map = paths(&units, false);
        assert_eq!(
            map.get("UUID"),
            Some(&"crate::external::uuid::Uuid".to_string())
        );
        assert_eq!(map.get("Uuid"), None, "the alias is what this schema binds");
    }

    #[test]
    fn item_list_imports_are_already_one_leaf_entry_each() {
        // Core expands `use ns::{A, B};` into two separate `Import`
        // units before this ever reaches the generator.
        let units = vec![import("shared::A", None), import("shared::B", None)];
        let map = paths(&units, false);
        assert_eq!(map.get("A"), Some(&"crate::shared::A".to_string()));
        assert_eq!(map.get("B"), Some(&"crate::shared::B".to_string()));
    }

    #[test]
    fn a_glob_expanded_leaf_resolves_like_any_other_import() {
        // Core already expands `use ns::*;` into one leaf `Import` per
        // symbol the target schema declares, alongside the glob marker.
        let units = vec![
            import("shared::http::*", None),
            import("shared::http::Request", None),
        ];
        let map = paths(&units, false);
        assert_eq!(
            map.get("Request"),
            Some(&"crate::shared::http::Request".to_string())
        );
    }

    #[test]
    fn the_glob_marker_itself_binds_no_name() {
        let units = vec![import("shared::http::*", None)];
        let map = paths(&units, false);
        assert!(map.is_empty());
    }

    #[test]
    fn std_stays_crate_qualified_when_external_std_is_off() {
        let units = vec![import("std::http::Request", None)];
        let map = paths(&units, false);
        assert_eq!(
            map.get("Request"),
            Some(&"crate::std::http::Request".to_string())
        );
    }

    #[test]
    fn std_points_outside_the_crate_when_external_std_is_on() {
        let units = vec![import("std::http::Request", None)];
        let map = paths(&units, true);
        assert_eq!(
            map.get("Request"),
            Some(&"comline_std::http::Request".to_string())
        );
    }

    #[test]
    fn a_dependency_stays_crate_qualified_even_when_external_std_is_on() {
        // external_std only redirects `std` specifically - everything else
        // keeps inlining, same as today.
        let units = vec![import("shared::Thing", None)];
        let map = paths(&units, true);
        assert_eq!(map.get("Thing"), Some(&"crate::shared::Thing".to_string()));
    }

    #[test]
    fn a_name_directly_under_std_itself_has_no_trailing_separator() {
        // `use std::Foo;` (one segment deep, not `std::http::Foo`) -
        // `comline_std`'s own crate root, not `comline_std::`.
        let units = vec![import("std::Foo", None)];
        let map = paths(&units, true);
        assert_eq!(map.get("Foo"), Some(&"comline_std::Foo".to_string()));
    }
}
