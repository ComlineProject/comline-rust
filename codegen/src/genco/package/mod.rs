//! The package module: the code that puts all of a package's protocols on
//! one connection.
//!
//! In `code` mode it's written to its own file, `connection.rs`. In `lib`
//! mode it goes at the crate root, `lib.rs`. It's only generated when the
//! package declares a connection and this crate emits at least one of the
//! protocols on it.
//!
//! [`plan`] works out what goes in the module before anything is rendered:
//! which protocols each side provides, and which names the module takes, so
//! that schema files can avoid them. [`render`] then writes it:
//!
//! - the docs at the top, telling a user what to implement, serve, dial and
//!   call ([`docs`]);
//! - `CONNECTION_IR_HASH`, and the types the connection runs on: the
//!   package's `Format`, its `Envelope`, its `Handshake` when it negotiates
//!   each protocol separately, the `Connection` itself and its
//!   `ConnectionBuilder`;
//! - `builder`, `accept`, `serve` and `connect`, and their `_on` forms
//!   ([`connect`]);
//! - `Services`, `ClientServices` and `Absent` ([`services`]);
//! - when the handshake negotiates each protocol separately, what it agreed
//!   ([`negotiation`]);
//! - last, what only generated code uses: the slot traits ([`services`]) and
//!   what builds and checks that handshake ([`negotiation`]).
//!
//! [`Shape`] is what all of these ask about the connection: whether it's
//! async, and which envelope and handshake it runs.

//
mod connect;
mod docs;
mod negotiation;
mod services;
mod shape;

//
pub use docs::render_no_connection_docs;
use shape::Shape;

//
use std::collections::HashSet;

//
use crate::genco::{context::Context, imports, schema, Needs};
use crate::ident::ident;

//
use comline_codegen::naming::{pascal, screaming_snake};
use comline_codegen::{connections, facts, GenerateRequest};
use comline_core::schema::ir::frozen::unit::FrozenUnit;

//
use eyre::Result;
use genco::prelude::*;




/// What the package's connection is, decided once from the request: the
/// facts the rest of the generation needs, before anything is rendered.
pub struct Package {
    /// The connection's envelope and handshake, and what each side provides.
    pub connection: connections::PackageConnection,

    /// What this crate emits of each side (an external `std` provides nothing).
    pub server: Vec<connections::Provided>,
    pub client: Vec<connections::Provided>,

    /// The protocols `Services` / `ClientServices` provide: their dispatchers
    /// are the package module's, not their schema file's.
    pub covered: HashSet<(String, String)>,

    /// What the module declares or imports at its top level.
    pub reserved: Vec<String>,
}


/// The package module's text, and what it uses.
pub struct RenderedPackage {
    pub docs: rust::Tokens,
    pub body: rust::Tokens,
    pub needs: Needs,
}


/// `None` when nothing this crate emits is on a connection, or when its
/// protocols don't share one (`comline generation` says why).
pub fn plan(req: &GenerateRequest, emitted: &[(String, Vec<FrozenUnit>)]) -> Result<Option<Package>> {
    let Ok(Some(connection)) = connections::package_connection_among(&req.schemas, req.packages(), &req.wire) else {
        return Ok(None);
    };

    // Only what this crate emits: an external `std` provides nothing here.
    let emitted_of = |side: &[connections::Provided]| -> Vec<connections::Provided> {
        side.iter().filter(|p| emitted.iter().any(|(ns, _)| *ns == p.namespace)).cloned().collect()
    };
    let (server, client) = (emitted_of(&connection.server), emitted_of(&connection.client));
    if server.is_empty() && client.is_empty() {
        return Ok(None);
    }

    let mut slots: Vec<String> = Vec::new();
    for p in server.iter().chain(&client) {
        let slot = slot_of(p);
        if !slots.contains(&slot) {
            slots.push(slot);
        }
    }

    let shape = Shape::of(req, &connection)?;
    let mut reserved: Vec<String> =
        ["Format", "Envelope", "Connection", "ConnectionBuilder", "Observer", "RuntimeError", shape.transport_name()]
            .map(String::from)
            .to_vec();
    if shape.asynchronous {
        reserved.push("ConnectionOptions".into());
    }
    if shape.negotiates {
        reserved.extend(
            [shape.peer_name(), "Handshake", "per_protocol", "Negotiation"].map(String::from),
        );
    }
    reserved.push("Absent".into());
    reserved.extend(slots.iter().cloned());
    if !server.is_empty() {
        reserved.push("Services".into());
    }
    if !client.is_empty() {
        reserved.push("ClientServices".into());
    }

    let covered = server.iter().chain(&client).map(|p| (p.namespace.clone(), p.name.clone())).collect();

    Ok(Some(Package { connection, server, client, covered, reserved }))
}


/// The module itself: its docs and its items, kept apart because `layout`
/// puts the docs at the top of the crate (`lib`) or the file (`code`).
pub fn render(ctx: &Context, package: &Package) -> Result<RenderedPackage> {
    let req = ctx.req;
    let shape = Shape::of(req, &package.connection)?;

    let mut needs = Needs { runtime: true, async_driver: shape.asynchronous, ..Needs::default() };
    needs.encodings.insert(req.wire_format.clone());
    needs.encodings.insert(shape.envelope.name.to_string());
    if let Some(handshake) = &shape.handshake {
        needs.encodings.insert(handshake.name.to_string());
    }
    if let Some(format) = &shape.format {
        needs.encodings.insert(format.name.to_string());
    }

    // What a user calls comes first; what's private or `#[doc(hidden)]` last.
    let mut body = rust::Tokens::new();
    body.append(render_connection_types(ctx, &shape));
    body.line();
    body.append(connect::render(package, &shape));
    for side in services::Side::all(package, &shape) {
        body.line();
        body.append(side.render(package, &shape));
    }
    body.line();
    body.append(services::render_absent(package, &shape));
    if shape.negotiates {
        body.line();
        body.append(negotiation::render_outcome(package, &shape));
    }

    body.line();
    body.append(services::render_slots(package, &shape));
    if shape.negotiates {
        body.line();
        body.append(negotiation::render_internals(req, package, &shape)?);
    }

    Ok(RenderedPackage { docs: docs::render(ctx, package, &shape), body, needs })
}


/// `RuntimeError`, which every signature in the module returns.
fn runtime_error() -> rust::Import {
    rust::import("comline_runtime::contract", "RuntimeError")
}

/// An item every per-protocol handshake shares in the runtime, as
/// `per_protocol::name`: the module is imported rather than its items, so
/// none of them takes a name at the crate root.
fn per_protocol(name: &str) -> rust::Import {
    rust::import("comline_runtime::handshake::per_protocol", name).qualified()
}


/// The observer of a connection that's given none, by its whole path: it's only
/// named in the package's own types, and so takes no name at the crate root.
const DEFAULT_OBSERVER: &str = "comline_runtime::observe::DefaultObserver";


/// `CONNECTION_IR_HASH`, `Format`, and the `Connection<T>` every signature
/// below names, with its `Envelope`, which the observer's type comes after,
/// and the `ConnectionBuilder` it's opened with.
fn render_connection_types(ctx: &Context, shape: &Shape) -> rust::Tokens {
    let req = ctx.req;
    let format = shape.format_path();

    let encodes = match &shape.grammar {
        Some(grammar) => grammar.to_uppercase(),
        None => "[`Format`]".into(),
    };
    let docs = format!(
        "The package's connection over the transport `T`: what [`accept`] and [`connect`]\n\
         return, written `Connection<Tcp>`: {encodes} over [`Envelope`]. `O` is the\n\
         observer watching it: unless another is set, the runtime's\n\
         [`DefaultObserver`]({DEFAULT_OBSERVER}), which does nothing\n\
         in release builds."
    );

    quote! {
        $(schema::render_docs(Some(
            "Digest of every schema in the package — what a connection's handshake\n\
             checks, so both ends agree on each protocol's number."
        )))
        pub const CONNECTION_IR_HASH: u64 = $(format!("{:#018x}", connections::connection_ir_hash(&req.schemas)));

        $(schema::render_docs(Some("The package's wire format (`wire.format`).")))
        pub type Format = $(ctx.wire_format().path());

        $(schema::render_docs(Some(&format!(
            "The envelope the package's connection runs on (`{}`).", shape.envelope.name
        ))))
        pub type Envelope = $(shape.envelope.path());
        $(if let Some(handshake) = shape.handshake.as_ref().filter(|_| shape.negotiates) {
            $['\n']
            $(schema::render_docs(Some(&format!(
                "The handshake the package's connection runs (`{}`), which [`handshake`] builds.", handshake.name
            ))))
            pub type Handshake = $(handshake.path());
        })

        $(schema::render_docs(Some(&docs)))
        pub type Connection<T, O = $DEFAULT_OBSERVER> = $(shape.conn())<T, $format, Envelope, O>;

        $(schema::render_docs(Some(
            "A [`Connection`] before its handshake, to set an observer on: what [`builder`]\n\
             returns, and [`accept_on`], [`serve_on`] and [`connect_on`] open."
        )))
        pub type ConnectionBuilder<T, O = $DEFAULT_OBSERVER> = $(shape.conn())Builder<T, $format, Envelope, O>;
    }
}


/// The trait that stands for a protocol in `Services` / `ClientServices`:
/// `Provide` and its path, in Pascal case.
fn slot_of(p: &connections::Provided) -> String {
    let mut name = String::from("Provide");
    for segment in facts::namespace_segments(&p.namespace) {
        name.push_str(&pascal(segment));
    }
    name.push_str(&p.name);
    name
}


/// The name of a protocol's `ProtocolEntry` constant in the package module:
/// `P_` and the protocol's path, upper case.
fn entry_const(namespace: &str, name: &str) -> String {
    let mut path: Vec<String> = facts::namespace_segments(namespace).map(screaming_snake).collect();
    path.push(screaming_snake(name));
    format!("P_{}", path.join("_"))
}


/// A protocol's trait, by its path from the crate root.
fn protocol_path(p: &connections::Provided) -> String {
    format!("crate::{}::{}", imports::segments(&p.namespace), ident(&p.name))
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
