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

    let connections = ctx.connections.iter()
        .map(|p| package::render(&ctx, p))
        .collect::<Result<Vec<_>>>()?;

    let schemas = ctx.emitted.iter()
        .map(|(ns, units)| schema::render(&ctx, ns, units))
        .collect::<Result<Vec<Rendered>>>()?;
    
    match req.mode {
        Mode::Code => layout::code(&ctx, schemas, connections),
        Mode::Lib  => layout::lib(&ctx, schemas, connections),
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

    /// The encodings (`comline.call@2`) whose mapped type the code names.
    encodings: BTreeSet<String>,

    /// The linked dependencies whose types the code names, by the name the
    /// package gives them.
    linked: BTreeSet<String>,
}

impl Needs {
    /// What `self` and `other` use, together: a crate's from its files'.
    fn merge(&mut self, other: &Needs) {
        self.runtime |= other.runtime;
        self.async_driver |= other.async_driver;
        self.std |= other.std;
        self.big_array |= other.big_array;
        self.encodings.extend(other.encodings.iter().cloned());
        self.linked.extend(other.linked.iter().cloned());
    }
}



/// The package module's file in `code` mode, and so the one root name a
/// schema can't take there. In `lib` mode it's the crate root instead. A
/// connection set's module is named `<set>_connection` in both.
const PACKAGE_MODULE: &str = "connection";
