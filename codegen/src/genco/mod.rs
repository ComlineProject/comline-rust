//! Rust Code Generation for Comline Packages with the [genco] library

//
pub mod context;
pub mod encodings;
pub mod checks;
pub mod derived;
pub mod layout;
pub mod package;
pub mod schema;
pub mod validation;
pub mod cargo;
pub mod imports;
pub mod types;
pub mod ident;
pub mod bounds;

#[cfg(test)]
mod compare;

//
use std::collections::{BTreeSet, HashSet};

//
use context::Context;

//
use comline_codegen::{GenerateRequest, GeneratedFile, Mode};

//
use eyre::Result;
use genco::prelude::*;



pub fn generate(req: &GenerateRequest) -> Result<Vec<GeneratedFile>> {
    // First lets make checks in the whole package
    checks::run(req)?;
    
    // With context
    let ctx = Context::new(req)?;

    let package = ctx.package.as_ref().map(|p| package::render(&ctx, p)).transpose()?;

    let schemas = ctx.emitted.iter()
        .map(|(ns, units)| schema::render(&ctx, ns, units))
        .collect::<Result<Vec<Rendered>>>()?;
    
    match req.mode {
        Mode::Code => layout::code(&ctx, schemas, package),
        Mode::Lib  => layout::lib(&ctx, schemas, package),
    }
}

struct Rendered { 
    namespace: String,
    tokens: rust::Tokens,
    needs: Needs
}

#[derive(Default)]
struct Needs {
    runtime: bool,
    async_driver: bool,
    std: bool,
    big_array: bool,

    /// The encodings (`datagram@2`) whose mapped type the code names.
    encodings: BTreeSet<String>
}

impl Needs {
    /// What `self` and `other` use, together: a crate's from its files'.
    fn merge(&mut self, other: &Needs) {
        self.runtime |= other.runtime;
        self.async_driver |= other.async_driver;
        self.std |= other.std;
        self.big_array |= other.big_array;
        self.encodings.extend(other.encodings.iter().cloned());
    }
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
