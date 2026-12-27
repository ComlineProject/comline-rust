//
use std::collections::HashMap;

//
use crate::ident::ident;

//
use comline_codegen::{facts, linking};
use comline_codegen::protocol::Provenance;
use comline_codegen::stdlib::is_std_namespace;
use comline_codegen::symbols::Origin;
use comline_codegen::GenerateRequest;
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
    (
        "ConnectionOptions",
        "::comline_runtime::connection::ConnectionOptions",
    ),
    ("Call", "::comline_runtime::contract::Call"),
    ("CallError", "::comline_runtime::contract::CallError"),
    (
        "ConnectionEnvelope",
        "::comline_runtime::contract::ConnectionEnvelope",
    ),
    ("Dispatch", "::comline_runtime::contract::Dispatch"),
    ("Outcome", "::comline_runtime::contract::Outcome"),
    ("Fault", "::comline_runtime::contract::Fault"),
    ("Kind", "::comline_runtime::contract::Kind"),
    ("Peer", "::comline_runtime::contract::Peer"),
    (
        "ProtocolNumber",
        "::comline_runtime::contract::ProtocolNumber",
    ),
    ("Reply", "::comline_runtime::contract::Reply"),
    ("RuntimeError", "::comline_runtime::contract::RuntimeError"),
    (
        "SerializationCause",
        "::comline_runtime::contract::SerializationCause",
    ),
    ("WireFormat", "::comline_runtime::contract::WireFormat"),
    ("Server", "::comline_runtime::serve::Server"),

    ("NoHandshake", "::comline_runtime::handshake::NoHandshake"),
    (
        "DefaultObserver",
        "::comline_runtime::observe::DefaultObserver",
    ),
    ("Observer", "::comline_runtime::observe::Observer"),
    ("Transport", "::comline_runtime::transport::Transport"),

    // No encoding's type is here (an envelope, format or handshake): each is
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
    "ConnectionEnvelope", "Dispatch", "Peer", "WireFormat", "Transport",
];


/// Whether `name` is a trait whose methods the code calls.
pub fn is_trait(name: &str) -> bool {
    TRAITS.contains(&name)
}


/// Whether `name` is in the prelude, so in scope without an import.
pub fn is_prelude(name: &str) -> bool {
    PRELUDE.contains(&name)
}


/// Where each name the schema `namespace` imports from another is written
/// from, by the name the schema binds it to: `crate::shared::Point`, for
/// `std` under `external_std`, `comline_std::..`, and for a linked
/// dependency, `::shared::..`.
///
/// An import that resolves to no schema in the request is left out; `checks`
/// refuses it before anything is rendered ([`unresolved`]).
pub fn schema_imports(req: &GenerateRequest, namespace: &str, units: &[FrozenUnit]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for (bound, import) in schema_import_leaves(units) {
        if let Some(origin) = resolve(req, namespace, import) {
            map.insert(bound, origin_path(req, &origin));
        }
    }

    map
}


/// The imports of the schema `namespace` that resolve to no schema in the
/// request, as written (`geo::Point`).
pub fn unresolved<'u>(req: &GenerateRequest, namespace: &str, units: &'u [FrozenUnit]) -> Vec<&'u str> {
    schema_import_leaves(units)
        .filter(|(_, import)| resolve(req, namespace, import).is_none())
        .map(|(_, import)| import)
        .collect()
}


/// Each import leaf in `units` that binds a name, with that name: the alias
/// when there is one, the declared name otherwise.
fn schema_import_leaves(units: &[FrozenUnit]) -> impl Iterator<Item = (String, &str)> {
    units.iter().filter_map(|unit| {
        let FrozenUnit::Import(unit_items::Import { path, alias, .. }) = unit else {
            return None;
        };
        if path.ends_with("::*") {
            return None; // the glob marker itself binds no name
        }
        // A bare single-segment path binds no name here.
        let (_, declared) = path.rsplit_once("::")?;
        Some((alias.clone().unwrap_or_else(|| declared.to_string()), path.as_str()))
    })
}


/// Where a type the schema `from` names by its full path
/// (`shared::geo::Point`, no `use`) is written from, as an import of that
/// path would be. `None` for a bare name, or a path to no schema.
pub fn qualified(req: &GenerateRequest, from: &str, name: &str) -> Option<String> {
    resolve(req, from, name).map(|origin| origin_path(req, &origin))
}


/// Which schema declares the type the schema `from` writes as `name`, and as
/// what: another's, by the name an import binds or by its full path. `None`
/// for a name of the schema's own.
pub fn origin(req: &GenerateRequest, from: &str, name: &str) -> Option<Origin> {
    if name.contains("::") {
        return resolve(req, from, name);
    }
    let (_, units) = req.schemas.iter().find(|(namespace, _)| same_namespace(namespace, from))?;
    let (_, import) = schema_import_leaves(units).find(|(bound, _)| bound == name)?;
    resolve(req, from, import)
}


/// Which schema the import `path` (`geo::Point`) in the schema `from` names.
///
/// A dependency's schemas are in the request under the dependency's name
/// (`shared/geo`), while the imports between them are written relative to
/// it (`geo::Point`, or `package::geo::Point`): an import in a dependency's
/// schema is that dependency's first, and only then the request's as written
/// (another package's, `std`'s).
fn resolve(req: &GenerateRequest, from: &str, path: &str) -> Option<Origin> {
    let (namespace, declared) = path.rsplit_once("::")?;
    let namespace = namespace.replace("::", "/");
    // `package` is the schema's own package, whichever that is.
    let namespace = match namespace.strip_prefix("package/") {
        Some(within) => within.to_string(),
        None => namespace,
    };

    let within = package_of(req, from).map(|package| format!("{package}/{namespace}"));
    let namespace = within
        .into_iter()
        .chain([namespace])
        .find(|candidate| req.schemas.iter().any(|(n, _)| same_namespace(n, candidate)))?;

    Some(Origin { namespace, declared: declared.to_string() })
}


/// The package the schema `namespace` is in, when it isn't the one being
/// generated: a dependency's name, or `std`. Read from the request's
/// provenance, or from a request that predates it, the namespace's first
/// segment when it's a dependency's name (as `connections::is_dependency`
/// tells).
fn package_of(req: &GenerateRequest, namespace: &str) -> Option<String> {
    match req.provenance.get(&facts::canonical_namespace(namespace)) {
        Some(Provenance::Own) => None,
        Some(Provenance::Dependency(name)) => Some(name.clone()),
        Some(Provenance::Std) => Some("std".to_string()),
        None => {
            let mut segments = facts::namespace_segments(namespace);
            let first = segments.next()?;
            segments.next()?;
            (is_std_namespace(first) || req.dependencies.iter().any(|d| d == first)).then(|| first.to_string())
        },
    }
}


/// Whether two namespaces are the same, in either spelling (`a/b`, `a::b`).
fn same_namespace(a: &str, b: &str) -> bool {
    facts::namespace_segments(a).eq(facts::namespace_segments(b))
}


/// Where an [`Origin`] is written from: `crate::<namespace>::<name>`, except
/// `std` under `external_std`, which is `comline_std::<rest>::<name>` (its
/// leading `std` segment stripped, `comline_std` being its own crate root),
/// and a linked dependency's, which is `::<dependency>::<rest>::<name>`
/// (the same, in the dependency's own crate, called by its alias when it has
/// one; the leading `::` so no module of the package's own can stand in for
/// it).
fn origin_path(req: &GenerateRequest, origin: &Origin) -> String {
    let Origin { namespace, declared } = origin;
    if let Some(linked) = linking::linked_namespace(req, namespace) {
        return format!("{}::{}", linked_module(linked.code_name(), &linked.namespace), ident(declared));
    }
    if req.external_std && is_std_namespace(namespace) {
        let prefix = match namespace.strip_prefix("std/") {
            Some(rest) => format!("comline_std::{}", segments(rest)),
            None => "comline_std".to_string(),
        };
        return format!("{prefix}::{}", ident(declared));
    }

    format!("crate::{}::{}", segments(namespace), ident(declared))
}


/// The module of a linked dependency's schema: `::<dependency>::<namespace>`,
/// `namespace` being the schema's in the dependency's own package.
pub fn linked_module(dependency: &str, namespace: &str) -> String {
    std::iter::once(ident(dependency))
        .chain(facts::namespace_segments(namespace).map(ident))
        .fold(String::new(), |path, segment| format!("{path}::{segment}"))
}


/// The linked dependency whose crate `path` (as [`origin_path`] wrote it)
/// is in, by the name the package gives it.
pub fn linked_dependency_of<'r>(req: &'r GenerateRequest, path: &str) -> Option<&'r str> {
    let first = path.strip_prefix("::")?.split("::").next()?;
    req.linked
        .iter()
        .find(|(name, package)| ident(package.code_name(name)) == first)
        .map(|(name, _)| name.as_str())
}


/// A namespace's `/`-separated segments as a `::` module path.
pub fn segments(namespace: &str) -> String {
    namespace.split('/').map(ident).collect::<Vec<_>>().join("::")
}



#[cfg(test)]
mod tests {
    //
    use super::*;

    //
    use crate::genco::context::test_request;


    fn import(path: &str) -> FrozenUnit {
        FrozenUnit::Import(unit_items::Import { path: path.into(), alias: None, span: (0, 0) })
    }

    /// `shared`'s `geo` and `shapes`, `shapes` importing `geo` as a schema of
    /// `shared` writes it, and the package's own `api` importing `shapes`.
    fn with_dependency() -> GenerateRequest {
        let mut req = test_request(vec![
            ("shared/geo".into(), vec![]),
            ("shared/shapes".into(), vec![import("geo::Point")]),
            ("api".into(), vec![import("shared::shapes::Line")]),
        ]);
        req.dependencies = vec!["shared".into()];
        req
    }


    #[test]
    fn an_import_between_a_dependencys_schemas_is_written_under_the_dependency() {
        // generation#176: written `crate::geo::Point`, a module the crate doesn't have.
        let req = with_dependency();
        let imports = schema_imports(&req, "shared/shapes", &req.schemas[1].1);
        assert_eq!(imports["Point"], "crate::shared::geo::Point");
    }

    #[test]
    fn the_package_reads_a_dependency_by_its_name() {
        let req = with_dependency();
        let imports = schema_imports(&req, "api", &req.schemas[2].1);
        assert_eq!(imports["Line"], "crate::shared::shapes::Line");
    }

    #[test]
    fn provenance_names_the_dependency_a_schema_is_in() {
        // Without `dependencies`, only the provenance says `shared/shapes` is `shared`'s.
        let mut req = with_dependency();
        req.dependencies.clear();
        req.provenance.insert("shared::shapes".into(), Provenance::Dependency("shared".into()));
        let imports = schema_imports(&req, "shared/shapes", &req.schemas[1].1);
        assert_eq!(imports["Point"], "crate::shared::geo::Point");
    }

    #[test]
    fn a_dependency_reaches_std_as_written() {
        let mut req = with_dependency();
        req.schemas.push(("std/http".into(), vec![]));
        let units = vec![import("std::http::Request")];
        let imports = schema_imports(&req, "shared/shapes", &units);
        assert_eq!(imports["Request"], "crate::std::http::Request");
    }

    #[test]
    fn a_full_path_in_a_dependencys_schema_is_the_dependencys() {
        let req = with_dependency();
        assert_eq!(qualified(&req, "shared/shapes", "geo::Point").unwrap(), "crate::shared::geo::Point");
        assert_eq!(qualified(&req, "shared/shapes", "package::geo::Point").unwrap(), "crate::shared::geo::Point");
        assert_eq!(qualified(&req, "api", "shared::geo::Point").unwrap(), "crate::shared::geo::Point");
        assert_eq!(qualified(&req, "api", "Point"), None, "a bare name is the schema's own");
    }

    #[test]
    fn an_import_of_no_schema_in_the_request_is_unresolved() {
        let req = with_dependency();
        let units = vec![import("elsewhere::Thing"), import("geo::Point")];
        assert_eq!(unresolved(&req, "api", &units), ["elsewhere::Thing", "geo::Point"]);
        assert!(schema_imports(&req, "api", &units).is_empty());
    }
}
