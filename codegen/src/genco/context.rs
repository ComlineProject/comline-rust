//
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};

//
use crate::genco::{
    bounds::Helpers, derived::derived_names, encodings::{self, Encoding}, imports, package::{self, Package}, Needs, PACKAGE_MODULE
};
use crate::ident::ident;

//
use comline_codegen::{connections, GenerateRequest, Mode, facts, linking, validation::Validation};
use comline_codegen::symbols::error_names;
use comline_core::schema::idl::annotations::HANDSHAKE_NONE;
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
    /// reference resolves against.
    pub emitted: Cow<'r, [(String, Vec<FrozenUnit>)]>,

    /// What the package's connection hash covers: `emitted`, with the linked
    /// dependencies' schemas too ([`linking::Split::hashed`]).
    pub hashed: Cow<'r, [(String, Vec<FrozenUnit>)]>,

    /// `external_std` was on and std was in the request.
    pub needs_std_dependency: bool,

    /// What each value's validation runs, across every schema.
    pub validation: Validation<'r>,

    /// Where the package module lives: `crate::package` (code) or `crate` (lib).
    pub package_path: String,

    /// The package's `Services` / `serve`, which schema files refer to.
    pub package: Option<Package>,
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

        let package_path = match req.mode {
            Mode::Code => format!("crate::{PACKAGE_MODULE}"),
            Mode::Lib => "crate".to_string(),
        };

        // The package's `Services`, `serve` and the rest, which each
        // protocol's file refers to rather than repeating.
        let package = package::plan(req, &split.emitted);

        let ctx = Self {
            req,
            emitted: split.emitted,
            hashed: split.hashed,
            needs_std_dependency: split.needs_std_dependency,
            validation,
            package_path,
            package,
        };

        ctx.check_reserved()?;
        
        Ok(ctx)
    }

    /// The encoding `name`, as its mapping and profile say ([`encodings`]).
    pub fn encoding(&self, name: &str) -> Encoding<'r> {
        Encoding::of(&self.req.wire, name)
    }

    /// The package's wire format (`wire.format`).
    pub fn wire_format(&self) -> Encoding<'r> {
        self.encoding(&self.req.wire_format)
    }

    /// The envelope of a protocol with these `parameters`: its own, or the
    /// package's, which core has written into them.
    pub fn envelope_of(&self, parameters: &[FrozenUnit]) -> Encoding<'r> {
        self.encoding(&connections::envelope_name(parameters))
    }

    /// The handshake of a protocol with these `parameters`; `None` for
    /// `none`, which is no handshake and so maps to nothing.
    pub fn handshake_of(&self, parameters: &[FrozenUnit]) -> Option<Encoding<'r>> {
        let name = connections::handshake_name(parameters);
        (name != HANDSHAKE_NONE).then(|| self.encoding(&name))
    }

    /// The format a protocol on `envelope` encodes with ([`encodings::format_for`]).
    pub fn format_for(&self, envelope: Encoding<'r>) -> Result<Encoding<'r>> {
        encodings::format_for(&self.req.wire, self.wire_format(), envelope)
    }

    /// A schema at the crate root can't share a name with what the package
    /// module declares there (`lib`), nor be the package module's own file
    /// (`code`).
    fn check_reserved(&self) -> Result<()> {
        let Some(package) = &self.package else { return Ok(()) };
        
        for (namespace, _) in self.emitted.iter() {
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
                .chain(derived_names(ctx.req, units).into_iter().map(|derived| derived.name))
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
    }
}
