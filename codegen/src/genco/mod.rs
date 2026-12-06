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

// Against the existing generator, so only when that one is built too.
#[cfg(all(test, feature = "existing"))]
mod compare;

//
use std::collections::BTreeSet;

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

pub(crate) struct Rendered {
    namespace: String,
    tokens: rust::Tokens,
    needs: Needs
}

#[derive(Default)]
pub(crate) struct Needs {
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
