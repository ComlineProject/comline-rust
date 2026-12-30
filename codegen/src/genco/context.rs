//
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};

//
use crate::genco::{
    bounds::Helpers, derived::derived_names, encodings::Encoding, imports, package::{self, Package}, Needs, PACKAGE_MODULE
};
use crate::ident::ident;

//
use comline_codegen::{GenerateRequest, Mode, facts, linking, opening::Opening, sets, validation::Validation};
use comline_codegen::symbols::error_names;
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;

//
use genco::prelude::*;

//
use eyre::Result;


pub struct Context<'r> {
    /// The request itself, for whatever isn't worth copying out
    /// (`packages()`, `facts`, `target`, `package`).
    pub req: &'r GenerateRequest,

    /// Only the schemas this crate emits; `req.schemas` stays what every
    /// reference resolves against, and what the connection hash covers: the
    /// peer may emit others.
    pub emitted: Cow<'r, [(String, Vec<FrozenUnit>)]>,

    /// `external_std` was on and std was in the request.
    pub needs_std_dependency: bool,

    /// What each value's validation runs, across every schema.
    pub validation: Validation<'r>,

    /// The package's `Services` / `serve`, which schema files refer to: one, or
    /// one per connection set. Empty for a package with no connection.
    pub connections: Vec<Package<'r>>,
}

impl<'r> Context<'r> {
    /// Everything the request decides once, before any file is rendered.
    /// Runs after `checks::run`: what's refused is refused there, and only
    /// what needs the built context to tell is refused here.
    pub fn new(req: &'r GenerateRequest) -> Result<Self> {
        // Only *emission* is narrowed by `external_std` and linking;
        // `req.schemas` stays the list every reference resolves against.
        let split = linking::split(req);

        // Resolved against every schema: a validator or alias can come from
        // one this crate doesn't emit (std's, under `external_std`).
        let validation = Validation::new(&req.schemas);

        // The package's `Services`, `serve` and the rest, which each
        // protocol's file refers to rather than repeating.
        let connections = package::plan(req, &split.emitted)?;

        let ctx = Self {
            req,
            emitted: split.emitted,
            needs_std_dependency: split.needs_std_dependency,
            validation,
            connections,
        };

        ctx.check_reserved()?;
        
        Ok(ctx)
    }

    /// The package's wire format (`wire.format`).
    pub fn wire_format(&self) -> Encoding<'r> {
        Encoding::of(&self.req.wire, &self.req.wire_format)
    }

    /// The package's one connection, for a package that has one and no
    /// connection sets.
    pub fn package(&self) -> Option<&Package<'r>> {
        self.connections.iter().find(|c| c.set.is_none())
    }

    /// Whether the protocol `namespace::name` is in a connection set.
    pub fn in_a_set(&self, namespace: &str, name: &str) -> bool {
        self.req.connection_sets.iter().any(|set| sets::member(set, namespace, name).is_some())
    }

    /// What a protocol with these `parameters` opens with: its envelope, the
    /// format that carries, and its handshake. The kernel's choice.
    pub fn opening(&self, parameters: &[FrozenUnit]) -> Result<Opening<'r>> {
        Opening::of_protocol(self.req, parameters)
    }

    /// A schema at the crate root can't share a name with what the package
    /// module declares there (`lib`), nor be the package module's own file
    /// (`code`).
    fn check_reserved(&self) -> Result<()> {
        for (namespace, _) in self.emitted.iter() {
            // A set's module is a file beside the schemas' in both modes. Core
            // refuses the name too; this catches a request built by hand.
            let first = facts::namespace_segments(namespace).next().unwrap_or_default();
            if let Some(set) = self.connections.iter().find(|c| c.set.is_some() && c.module() == Some(first)) {
                eyre::bail!(
                    "a schema named `{first}` would take the module of the connection set `{}` - rename either",
                    set.set.unwrap_or_default()
                );
            }

            let Some(package) = self.package() else { continue };
            match self.req.mode {
                Mode::Lib => {
                    let first = facts::namespace_segments(namespace)
                        .next().map(ident).unwrap_or_default();

                    if package.reserved.contains(&first) {
                        eyre::bail!(
                            "a schema named `{first}` would be a module of the same name as the \
                             package's `{first}` at the crate root - rename the schema"
                        );
                    }
                }
                Mode::Code if namespace == PACKAGE_MODULE => eyre::bail!(
                    "a schema named `{PACKAGE_MODULE}` would be overwritten by the package's \
                     `{PACKAGE_MODULE}.rs` (its `Services` and `serve`) - rename the schema"
                ),
                Mode::Code => {}
            }
        }

        Ok(())
    }
}


pub struct FileContext<'c, 'r> {
    pub ctx: &'c Context<'r>,
    pub namespace: &'c str,
    pub units: &'c [FrozenUnit],

    /// Names the schema declares and the generator derives from them (a
    /// protocol's `Dispatcher`, `Client`, ..), which a name the file reaches
    /// for ([`FileContext::mark`]) is written in full beside.
    pub taken: HashSet<String>,

    /// Where each name the schema imports from another is written from, by
    /// the name it binds ([`imports::schema_imports`]).
    pub imports: HashMap<String, String>,

    /// Error ordinals to names, for the protocol's error enums.
    pub errors: HashMap<u16, String>,

    /// The bounds helpers the file's attributes share, rendered at its end.
    pub bounds: RefCell<Helpers>,

    /// What the rendered file turned out to use: crates, features.
    pub needs: RefCell<Needs>,

    /// The traits written by their full path because the schema took their
    /// name, each imported as `_` so their methods stay callable.
    pub unnamed_traits: RefCell<BTreeSet<&'static str>>,
}

impl<'c, 'r> FileContext<'c, 'r> {
    /// The file of the schema `namespace`, made of `units`, before any of
    /// it is rendered.
    pub fn new(ctx: &'c Context<'r>, namespace: &'c str, units: &'c [FrozenUnit]) -> Self {
        Self {
            ctx,
            namespace,
            units,
            taken: declared_names(units)
                .into_iter()
                .chain(derived_names(ctx.req, namespace, units).into_iter().map(|derived| derived.name))
                .collect(),
            imports: imports::schema_imports(ctx.req, namespace, units),
            errors: error_names(units)
                .into_iter()
                .map(|(ordinal, name)| (ordinal, ident(&name)))
                .collect(),
            bounds: RefCell::new(Helpers::default()),
            needs: RefCell::new(Needs::default()),
            unnamed_traits: RefCell::default(),
        }
    }

    /// A name from outside the schema (`String`, `Serialize`, ..) as the file
    /// writes it: bare when it's in the prelude, imported otherwise, and by
    /// its full path where the schema declares a name like it.
    pub fn mark(&self, name: &str) -> rust::Tokens {
        // The runtime's async driver sits beside the blocking connection and
        // transport, behind its `async` feature: a file naming it needs that.
        let path = imports::path(name);
        if path.starts_with("::comline_runtime::") {
            self.needs.borrow_mut().runtime = true;
        }
        if (path.starts_with("::comline_runtime::connection::") || path.starts_with("::comline_runtime::transport::"))
            && (name.contains("Async") || name == "Answer")
        {
            self.needs.borrow_mut().async_driver = true;
        }

        if self.taken.contains(name) {
            if imports::is_trait(name) {
                self.unnamed_traits.borrow_mut().insert(path);
            }
            quote!($(imports::path(name)))
        } else if imports::is_prelude(name) {
            quote!($name)
        } else {
            quote!($(imports::mark(name)))
        }
    }

    /// A name from outside the schema as a doc says it: as [`mark`](Self::mark)
    /// writes it, without importing anything.
    pub fn mark_text(&self, name: &str) -> String {
        match self.taken.contains(name) {
            true => imports::path(name).to_string(),
            false => name.to_string(),
        }
    }

    /// The name of a type parameter: `name`, or where the schema declares a
    /// type or a protocol like it, one that's free (`T_`). A parameter hides
    /// what has its name from the item it's on, which names the protocol's
    /// trait or the schema's types.
    pub fn type_param(&self, name: &str) -> String {
        let mut param = name.to_string();
        while self.taken.contains(&param) {
            param.push('_');
        }
        param
    }

    /// The type `encoding` maps to, noting that the file names it, so a
    /// `lib` crate depends on the crate it comes from. Every encoding type
    /// is reached through here.
    pub fn encoding_type(&self, encoding: &Encoding) -> rust::Tokens {
        self.needs.borrow_mut().encodings.insert(encoding.name.to_string());
        encoding.ty()
    }

    /// The type `encoding` maps to by its path, for where it's spelled out
    /// rather than imported (`pub type Format = ..`), noting it as
    /// [`encoding_type`](Self::encoding_type) does.
    pub fn encoding_path(&self, encoding: &Encoding<'r>) -> &'r str {
        self.needs.borrow_mut().encodings.insert(encoding.name.to_string());
        encoding.path()
    }
}


/// Every type and value name a schema declares, as the file writes them.
fn declared_names(units: &[FrozenUnit]) -> HashSet<String> {
    units
        .iter()
        .filter_map(|unit| match unit {
            FrozenUnit::Struct(unit_items::Struct { name, .. })
            | FrozenUnit::Enum(unit_items::Enum { name, .. })
            | FrozenUnit::TypeAlias(unit_items::TypeAlias { name, .. })
            | FrozenUnit::Error(unit_items::Error { name, imported_from: None, .. })
            | FrozenUnit::Protocol(unit_items::Protocol { name, .. }) => Some(ident(name)),
            FrozenUnit::Constant(unit_items::Constant { name, .. }) => Some(name.clone()),
            _ => None,
        })
        .collect()
}


/// A `code` mode request for `schemas`, as the official encodings map them.
#[cfg(test)]
pub fn test_request(schemas: Vec<(String, Vec<FrozenUnit>)>) -> GenerateRequest {
    GenerateRequest {
        mode: Mode::Code,
        schemas,
        package: comline_codegen::PackageMeta { name: "test".into(), version: "0.0.0".into() },
        target: comline_codegen::TargetLanguage { language: "rust".into(), version: crate::LANG_VERSION.into() },
        wire_format: comline_core::schema::idl::annotations::DEFAULT_FORMAT.into(),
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
