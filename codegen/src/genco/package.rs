//
use std::collections::HashSet;

//
use crate::genco::{context::Context, Needs};

//
use comline_codegen::{connections, GenerateRequest};
use comline_core::schema::ir::frozen::unit::FrozenUnit;

//
use genco::prelude::*;




/// What the package's connection is, decided once from the request: the
/// facts the rest of the generation needs, before anything is rendered.
pub struct Package {
    /// The connection's framing and handshake, and which kind each is.
    pub connection: connections::PackageConnection,

    /// What this crate emits of each side (an external `std` provides nothing).
    pub server: Vec<connections::Provided>,
    pub client: Vec<connections::Provided>,
    
    /// The `Provide*` trait for each protocol, deduped, in order.
    pub slots: Vec<String>,
    
    /// The protocols `Services` / `ClientServices` provide: their dispatchers
    /// are the package module's, not their schema file's.
    pub covered: HashSet<(String, String)>,
    
    /// What the module declares or imports at its top level.
    pub reserved: Vec<String>,
}


/// `None` when nothing this crate emits is on a connection.
pub fn plan(
    req: &GenerateRequest, emitted: &[(String, Vec<FrozenUnit>)]
) -> Option<Package> {
    None
}


/// The module itself: its docs and its items, kept apart because `layout`
/// puts the docs at the top of the crate (`lib`) or the file (`code`).
pub fn render(ctx: &Context, package: &Package) -> RenderedPackage {
    todo!()
}


/// What the crate root says to use when the package has no connection of
/// its own: the lockstep protocols it does have, why its protocols don't
/// share a connection, or that it declares none.
pub fn render_no_connection_docs(ctx: &Context) -> rust::Tokens {
    quote!()
}


pub struct RenderedPackage {
    pub docs: rust::Tokens,
    pub body: rust::Tokens,
    pub needs: Needs,
}
