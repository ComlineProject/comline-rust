//
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

//
use crate::bounds::Helpers;
use crate::genco::{
    encodings::{self, Encoding}, package::{self, Package}, Needs, PACKAGE_MODULE
};
use crate::ident::ident;

//
use comline_codegen::{connections, GenerateRequest, Mode, facts, stdlib, validation::Validation};
use comline_core::schema::idl::annotations::HANDSHAKE_NONE;
use comline_core::schema::ir::frozen::unit::FrozenUnit;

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
        // Only *emission* is narrowed by `external_std`; `req.schemas` stays
        // the list every reference resolves against.
        let std = stdlib::split(&req.schemas, req.external_std);

        // Resolved against every schema: a validator or alias can come from
        // one this crate doesn't emit (std's, under `external_std`).
        let validation = Validation::new(&req.schemas);

        let package_path = match req.mode {
            Mode::Code => format!("crate::{PACKAGE_MODULE}"),
            Mode::Lib => "crate".to_string(),
        };

        // The package's `Services`, `serve` and the rest, which each
        // protocol's file refers to rather than repeating.
        let package = package::plan(req, &std.emitted);

        let ctx = Self {
            req,
            emitted: std.emitted,
            needs_std_dependency: std.needs_std_dependency,
            validation,
            package_path,
            package,
        };

        ctx.check_reserved()?;
        
        Ok(ctx)
    }

    /// The encoding `name`, as its mapping and profile say ([`encodings`]).
    pub fn encoding(&self, name: &str) -> Encoding<'r> {
        Encoding::of(&self.req.encodings, name)
    }

    /// The package's wire format (`wire.format`).
    pub fn wire_format(&self) -> Encoding<'r> {
        self.encoding(&self.req.wire_format)
    }

    /// The framing of a protocol with these `parameters`: its own, or the
    /// package's, which core has written into them.
    pub fn framing_of(&self, parameters: &[FrozenUnit]) -> Encoding<'r> {
        self.encoding(&connections::framing_name(parameters))
    }

    /// The handshake of a protocol with these `parameters`; `None` for
    /// `none`, which is no handshake and so maps to nothing.
    pub fn handshake_of(&self, parameters: &[FrozenUnit]) -> Option<Encoding<'r>> {
        let name = connections::handshake_name(parameters);
        (name != HANDSHAKE_NONE).then(|| self.encoding(&name))
    }

    /// The format a protocol on `framing` encodes with ([`encodings::format_for`]).
    pub fn format_for(&self, framing: Encoding<'r>) -> Result<Encoding<'r>> {
        encodings::format_for(&self.req.encodings, self.wire_format(), framing)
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

                    if package.reserved.iter().any(|name| *name == first) {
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
    pub namespace: &'r str,
    pub units: &'r [FrozenUnit],

    /// Names the schema already declares or imports, which an invented
    /// name must not shadow (today's `taken`).
    pub taken: HashSet<String>,

    /// Error ordinals to names, for the protocol's error enums.
    pub errors: HashMap<u16, String>,

    /// The bounds helpers the file's attributes share, rendered at its end.
    pub bounds: RefCell<Helpers>,

    /// What the rendered file turned out to use: crates, features.
    pub needs: RefCell<Needs>,
}

impl FileContext<'_, '_> {
    /// The type `encoding` maps to, noting that the file names it, so a
    /// `lib` crate depends on the crate it comes from. Every encoding type
    /// is reached through here.
    pub fn encoding_type(&self, encoding: &Encoding) -> rust::Tokens {
        self.needs.borrow_mut().encodings.insert(encoding.name.to_string());
        encoding.ty()
    }
}
