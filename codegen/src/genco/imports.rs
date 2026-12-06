//
use std::collections::HashMap;

//
use crate::ident::ident;

//
use comline_codegen::stdlib::is_std_namespace;
use comline_codegen::symbols::{Origin, SymbolTable};
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;

//
use genco::prelude::*;



const PATHS: &[(&str, &str)] = &[
    ("Option", "::core::option::Option"),
    ("Some", "::core::option::Option::Some"),
    ("None", "::core::option::Option::None"),
    ("Result", "::core::result::Result"),
    ("Ok", "::core::result::Result::Ok"),
    ("Err", "::core::result::Result::Err"),
    ("Vec", "::std::vec::Vec"),
    ("String", "::std::string::String"),
    ("Box", "::std::boxed::Box"),
    ("Serialize", "::serde::Serialize"),
    ("Deserialize", "::serde::Deserialize"),
    ("Client", "::comline_runtime::client::Client"),
    ("Answer", "::comline_runtime::connection::Answer"),
    (
        "AsyncConnection",
        "::comline_runtime::connection::AsyncConnection",
    ),
    (
        "AsyncDispatch",
        "::comline_runtime::connection::AsyncDispatch",
    ),
    (
        "AsyncPeer",
        "::comline_runtime::connection::AsyncPeer",
    ),
    (
        "AsyncTransport",
        "::comline_runtime::transport::AsyncTransport",
    ),
    ("Connection", "::comline_runtime::connection::Connection"),
    ("Call", "::comline_runtime::contract::Call"),
    ("CallError", "::comline_runtime::contract::CallError"),
    (
        "ConnectionFraming",
        "::comline_runtime::contract::ConnectionFraming",
    ),
    ("Dispatch", "::comline_runtime::contract::Dispatch"),
    ("Envelope", "::comline_runtime::contract::Envelope"),
    ("Fault", "::comline_runtime::contract::Fault"),
    ("Kind", "::comline_runtime::contract::Kind"),
    ("Peer", "::comline_runtime::contract::Peer"),
    (
        "ProtocolNumber",
        "::comline_runtime::contract::ProtocolNumber",
    ),
    ("Reply", "::comline_runtime::contract::Reply"),
    ("RuntimeError", "::comline_runtime::contract::RuntimeError"),
    ("WireFormat", "::comline_runtime::contract::WireFormat"),
    ("Server", "::comline_runtime::serve::Server"),

    ("NoHandshake", "::comline_runtime::handshake::NoHandshake"),
    ("Transport", "::comline_runtime::transport::Transport"),

    // No encoding's type is here (a framing, format or handshake): each is
    // the type its mapping names, reached through `FileContext::encoding_type`.
];


/// What every Rust module has in scope already: written bare, never imported.
const PRELUDE: &[&str] = &["Option", "Some", "None", "Result", "Ok", "Err", "Vec", "String", "Box"];


pub fn mark(name: &str) -> rust::Import {
    let (name, path) = PATHS.iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("`{name}` isn't in names::PATHS"));

    rust::import(path[2..].rsplit_once("::").unwrap().0, *name)
}


/// `name`'s full path (`::std::string::String`), for where the module
/// declares a name like it.
pub fn path(name: &str) -> &'static str {
    PATHS.iter()
        .find(|(n, _)| *n == name)
        .map(|(_, path)| *path)
        .unwrap_or_else(|| panic!("`{name}` isn't in imports::PATHS"))
}


/// The traits among [`PATHS`]: their methods (`fmt.decode(..)`) are only
/// callable with the trait in scope, so one written by its full path is
/// still imported, as `_`.
const TRAITS: &[&str] = &[
    "Serialize", "Deserialize", "AsyncDispatch", "AsyncPeer", "AsyncTransport",
    "ConnectionFraming", "Dispatch", "Peer", "WireFormat", "Transport",
];


/// Whether `name` is a trait whose methods the code calls.
pub fn is_trait(name: &str) -> bool {
    TRAITS.contains(&name)
}


/// Whether `name` is in the prelude, so in scope without an import.
pub fn is_prelude(name: &str) -> bool {
    PRELUDE.contains(&name)
}


/// Where each name a schema imports from another is written from, by the
/// name the schema binds it to: `crate::shared::Point`, or for `std` under
/// `external_std`, `comline_std::..`.
///
/// Every namespace an import names is nameable here, whether or not this
/// request carries its schema: Rust writes a module path into a crate it
/// controls completely, so an origin either lands in this crate's own module
/// tree (everything is inlined by default) or in `comline_std`.
pub fn schema_imports(
    units: &[FrozenUnit],
    schemas: &[(String, Vec<FrozenUnit>)],
    external_std: bool,
) -> HashMap<String, String> {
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
            map.insert(bound, origin_path(origin, external_std));
        }
    }

    map
}


/// Where an [`Origin`] is written from: `crate::<namespace>::<name>`, except
/// `std` under `external_std`, which is `comline_std::<rest>::<name>` (its
/// leading `std` segment stripped, `comline_std` being its own crate root).
fn origin_path(origin: &Origin, external_std: bool) -> String {
    let Origin { namespace, declared } = origin;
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
pub fn segments(namespace: &str) -> String {
    namespace.split('/').map(ident).collect::<Vec<_>>().join("::")
}
