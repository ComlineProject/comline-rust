//
use std::collections::HashSet;

//
use crate::genco::{context::Context, Needs};
use crate::ident::ident;

//
use comline_codegen::{connections, facts, GenerateRequest};
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;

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
    let req = ctx.req;
    let mut docs: Vec<String> = Vec::new();

    if let Err(disagreement) = connections::package_connection_among(&req.schemas, req.packages(), &req.encodings) {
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

    let lockstep = lockstep_lines(ctx);
    let any_protocol = ctx.emitted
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
        docs.push("This package declares no protocols: it holds types, so there is nothing to serve or dial.".into());
    }

    render_inner_docs(&docs)
}


/// What the docs say of the protocols of the package's own that aren't on a
/// connection (the lockstep `Client` / `Server`): an introduction and a line
/// per protocol. Empty when there are none.
fn lockstep_lines(ctx: &Context) -> Vec<String> {
    let req = ctx.req;
    let mut lines = Vec::new();

    for (namespace, units) in ctx.emitted.iter() {
        if connections::is_dependency(req.packages(), namespace) {
            continue;
        }
        for unit in units {
            let FrozenUnit::Protocol(unit_items::Protocol { name, parameters, functions, .. }) = unit else { continue };
            if connections::on_connection_among(&req.schemas, req.packages(), &req.encodings, parameters) {
                continue;
            }

            let path = display_path(namespace, name);
            let module = path.strip_suffix(name.as_str()).unwrap_or_default();
            let call = functions
                .iter()
                .find_map(|f| match f {
                    FrozenUnit::Function(unit_items::Function { name, .. }) => Some(format!(".{}(..)", ident(name))),
                    _ => None,
                })
                .unwrap_or_default();
            lines.push(format!(
                "- `{path}`: implement the trait, serve it with `{module}{name}Dispatcher(provider).serve(&mut transport)`, \
                 and call it through `{module}{name}Client::connect(transport)?{call}`."
            ));
        }
    }

    if !lines.is_empty() {
        lines.insert(0, "These protocols are served and called one request at a time, with no connection:".into());
        lines.insert(1, String::new());
    }

    lines
}


/// A protocol's path as the generated code shows it, in Rust's own spelling:
/// `chat::admin::Admin`. A request's namespaces are `/`-joined (`chat/admin`),
/// which in front of `::` would mix the two. Text only: nothing numbered or
/// hashed is built from it.
pub fn display_path(namespace: &str, name: &str) -> String {
    let mut segments: Vec<&str> = facts::namespace_segments(namespace).collect();
    segments.push(name);
    segments.join("::")
}


/// `lines` as inner doc comments (`//!`), for the top of the crate or file.
fn render_inner_docs(lines: &[String]) -> rust::Tokens {
    let mut tokens = rust::Tokens::new();
    for line in lines {
        match line.is_empty() {
            true => tokens.append("//!"),
            false => tokens.append(format!("//! {line}")),
        }
        tokens.push();
    }
    tokens
}


pub struct RenderedPackage {
    pub docs: rust::Tokens,
    pub body: rust::Tokens,
    pub needs: Needs,
}
