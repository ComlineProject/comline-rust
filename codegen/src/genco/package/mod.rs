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
//!   call;
//! - the types the connection runs on: the package's `Format`, its
//!   `Envelope`, its `Handshake` when it negotiates each protocol separately,
//!   the `Connection` itself (and its `ConnectionBuilder`, blocking), and
//!   `CONNECTION_IR_HASH`;
//! - `Services` and `ClientServices` ([`services`]);
//! - `accept`, `serve` and `connect`, and their `_on` forms ([`connect`]);
//! - when the handshake negotiates each protocol separately, what that needs
//!   ([`negotiation`]).

//
mod connect;
mod negotiation;
mod services;

//
use std::collections::HashSet;

//
use crate::genco::{context::Context, encodings::{self, Encoding}, imports, schema, Needs};
use crate::ident::ident;

//
use comline_codegen::naming::{pascal, screaming_snake};
use comline_codegen::{connections, facts, GenerateRequest};
use comline_core::schema::idl::annotations::HANDSHAKE_NONE;
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;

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


/// `None` when nothing this crate emits is on a connection, or when its
/// protocols don't share one (`comline generation` says why).
pub fn plan(req: &GenerateRequest, emitted: &[(String, Vec<FrozenUnit>)]) -> Option<Package> {
    let connection = connections::package_connection_among(&req.schemas, req.packages(), &req.wire).ok()??;

    // Only what this crate emits: an external `std` provides nothing here.
    let emitted_of = |side: &[connections::Provided]| -> Vec<connections::Provided> {
        side.iter().filter(|p| emitted.iter().any(|(ns, _)| *ns == p.namespace)).cloned().collect()
    };
    let (server, client) = (emitted_of(&connection.server), emitted_of(&connection.client));
    if server.is_empty() && client.is_empty() {
        return None;
    }

    let mut slots: Vec<String> = Vec::new();
    for p in server.iter().chain(&client) {
        let slot = slot_of(p);
        if !slots.contains(&slot) {
            slots.push(slot);
        }
    }

    let shape = Shape::of(req, &connection);
    let mut reserved: Vec<String> = ["Format", "Connection", "RuntimeError", shape.transport_name()]
        .map(String::from)
        .to_vec();
    reserved.extend(match shape.asynchronous {
        true => vec!["ConnectionOptions".to_string()],
        false => vec!["ConnectionBuilder".to_string(), "Observer".to_string()],
    });
    if shape.negotiates {
        reserved.extend(
            [shape.peer_name(), "Handshake", "per_protocol", "Negotiation"].map(String::from),
        );
    }
    if shape.names_envelope {
        reserved.push("Envelope".into());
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

    Some(Package { connection, server, client, covered, reserved })
}


/// The module itself: its docs and its items, kept apart because `layout`
/// puts the docs at the top of the crate (`lib`) or the file (`code`).
pub fn render(ctx: &Context, package: &Package) -> Result<RenderedPackage> {
    let req = ctx.req;
    let shape = Shape::of(req, &package.connection);

    let mut needs = Needs { runtime: true, async_driver: shape.asynchronous, ..Needs::default() };
    needs.encodings.insert(req.wire_format.clone());
    needs.encodings.insert(shape.envelope.name.to_string());
    if let Some(handshake) = &shape.handshake {
        needs.encodings.insert(handshake.name.to_string());
    }
    if let Some(format) = &shape.format {
        needs.encodings.insert(format.name.to_string());
    }

    let mut body = rust::Tokens::new();
    body.append(render_connection_types(ctx, &shape));
    if shape.negotiates {
        body.line();
        body.append(negotiation::render_items(req, package, &shape)?);
    }
    body.line();
    body.append(services::render_absent(package, &shape));
    body.line();
    body.append(services::render_slots(package, &shape));
    for side in services::Side::all(package, &shape) {
        body.line();
        body.append(side.render(package, &shape));
    }
    body.line();
    body.append(connect::render(package, &shape));

    Ok(RenderedPackage { docs: render_docs(ctx, package, &shape), body, needs })
}


/// How the package's connection runs, as the module's text needs it.
struct Shape<'r> {
    asynchronous: bool,
    
    /// The module names the envelope, `Envelope`: any but the one the
    /// runtime's connection defaults to, and on a blocking connection that
    /// one too, as the observer's type comes after it.
    names_envelope: bool,
    
    /// The handshake compares schemas per protocol (`comline.handshake@2`): each end
    /// lists the protocols it provides and calls, and the module builds the
    /// handshake from them and checks calls against what it agreed
    /// ([`negotiation`]).
    negotiates: bool,

    envelope: Encoding<'r>,
    
    /// `None` for `none`.
    handshake: Option<Encoding<'r>>,
    
    /// The format the connection encodes with when its envelope writes a
    /// grammar of its own; `None` for the package's `Format`.
    format: Option<Encoding<'r>>,
}

impl<'r> Shape<'r> {
    fn of(req: &'r GenerateRequest, connection: &connections::PackageConnection) -> Self {
        let envelope = Encoding::of(&req.wire, &connection.envelope);
        let unverified = connection.handshake == HANDSHAKE_NONE;
        let wire = Encoding::of(&req.wire, &req.wire_format);
        // An envelope that writes a grammar carries it whatever the package's
        // format is: `checks` has made sure a format writes it.
        let format = envelope
            .grammar()
            .and_then(|_| encodings::format_for(&req.wire, wire, envelope).ok());

        Self {
            asynchronous: req.async_api,
            names_envelope: !req.async_api || !envelope.is_runtime_default_envelope(true),
            negotiates: !unverified && Encoding::of(&req.wire, &connection.handshake).compares_per_protocol(),
            envelope,
            handshake: (!unverified).then(|| Encoding::of(&req.wire, &connection.handshake)),
            format,
        }
    }

    /// What the connection encodes with: the package's `Format`, or the
    /// format its envelope's grammar takes, by path.
    fn format_path(&self) -> &'r str {
        self.format.as_ref().map_or("Format", |f| f.path())
    }

    /// The runtime's connection type, reached by its path: the module's own
    /// `Connection` is the package's.
    fn conn(&self) -> &'static str {
        match self.asynchronous {
            true => "comline_runtime::connection::AsyncConnection",
            false => "comline_runtime::connection::Connection",
        }
    }

    /// What a function on any connection of the package's is generic over,
    /// and that connection's type. A blocking one may have any observer; an
    /// async one takes none before runtime#158.
    fn any_connection(&self) -> (rust::Tokens, &'static str) {
        let transport = self.transport();
        match self.asynchronous {
            true => (quote!(T: $transport), "Connection<T>"),
            false => {
                let observer = rust::import("comline_runtime::observe", "Observer");
                (quote!(T: $transport, O: $observer), "Connection<T, O>")
            },
        }
    }

    fn transport_name(&self) -> &'static str {
        if self.asynchronous { "AsyncTransport" } else { "Transport" }
    }

    fn transport(&self) -> rust::Import {
        rust::import("comline_runtime::transport", self.transport_name())
    }

    fn peer_name(&self) -> &'static str {
        if self.asynchronous { "AsyncPeer" } else { "Peer" }
    }

    fn peer(&self) -> rust::Import {
        match self.asynchronous {
            true => rust::import("comline_runtime::connection", "AsyncPeer"),
            false => rust::import("comline_runtime::contract", "Peer"),
        }
    }

    /// The bound a provider takes: a blocking connection keeps it.
    fn bound(&self) -> &'static str {
        if self.asynchronous { "" } else { " + 'static" }
    }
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


/// `Format`, `CONNECTION_IR_HASH`, and the `Connection<T>` every signature
/// below names, with its `Envelope` ([`Shape::names_envelope`]) and, blocking,
/// the `ConnectionBuilder` it's opened with.
fn render_connection_types(ctx: &Context, shape: &Shape) -> rust::Tokens {
    let req = ctx.req;
    let format = shape.format_path();

    let encodes = match &shape.format {
        Some(f) => f.grammar().unwrap_or_default().to_uppercase(),
        None => "[`Format`]".into(),
    };
    let envelope = if shape.names_envelope { "[`Envelope`]" } else { "the default envelope" };
    let docs = format!(
        "The package's connection over the transport `T`: what [`accept`] and [`connect`]\n\
         return, written `Connection<Tcp>`: {encodes} over {envelope}."
    );
    let connection = match (shape.asynchronous, shape.names_envelope) {
        (false, _) => quote! {
            $(schema::render_docs(Some(&format!("{docs} `O` is the\nobserver watching it, none by default."))))
            pub type Connection<T, O = ()> = $(shape.conn())<T, $format, Envelope, O>;

            $(schema::render_docs(Some(
                "A [`Connection`] before its handshake, to set an observer on: what [`builder`]\n\
                 returns, and [`accept_on`], [`serve_on`] and [`connect_on`] open."
            )))
            pub type ConnectionBuilder<T, O = ()> = comline_runtime::connection::ConnectionBuilder<T, $format, Envelope, O>;
        },
        (true, true) => quote! {
            $(schema::render_docs(Some(&docs)))
            pub type Connection<T> = $(shape.conn())<T, $format, Envelope>;
        },
        (true, false) => quote! {
            $(schema::render_docs(Some(&docs)))
            pub type Connection<T> = $(shape.conn())<T, $format>;
        },
    };

    quote! {
        $(schema::render_docs(Some("The package's wire format (`wire.format`).")))
        pub type Format = $(ctx.wire_format().path());

        $(schema::render_docs(Some(
            "Digest of every schema in the package — what a connection's handshake\n\
             checks, so both ends agree on each protocol's number."
        )))
        pub const CONNECTION_IR_HASH: u64 = $(format!("{:#018x}", connections::connection_ir_hash(&req.schemas)));
        $(if shape.names_envelope {
            $['\n']
            $(schema::render_docs(Some(&format!(
                "The envelope the package's connection runs on (`{}`).", shape.envelope.name
            ))))
            pub type Envelope = $(shape.envelope.path());
        })
        $(if let Some(handshake) = shape.handshake.as_ref().filter(|_| shape.negotiates) {
            $['\n']
            $(schema::render_docs(Some(&format!(
                "The handshake the package's connection runs (`{}`), which [`handshake`] builds.", handshake.name
            ))))
            pub type Handshake = $(handshake.path());
        })

        $connection
    }
}


/// What the package's user is pointed at, first: how to serve, dial and
/// call on its connection, and its lockstep protocols.
fn render_docs(ctx: &Context, package: &Package, shape: &Shape) -> rust::Tokens {
    let connection = &package.connection;
    let (server, client) = (&package.server, &package.client);

    let mut docs: Vec<String> = vec![
        format!(
            "The package's protocols share one connection: `{}` envelope, the `{}` handshake. To use it:",
            connection.envelope, connection.handshake
        ),
        String::new(),
    ];
    let traits = |provided: &[connections::Provided]| -> String {
        provided.iter().map(|p| format!("`{}`", display_path(&p.namespace, &p.name))).collect::<Vec<_>>().join(", ")
    };
    let fields = |provided: &[connections::Provided]| -> String {
        provided.iter().map(|p| format!("{}: ..", ident(&p.field))).collect::<Vec<_>>().join(", ")
    };
    if !server.is_empty() {
        docs.push(format!("- Implement the trait of each protocol the server provides: {}.", traits(server)));
    }
    if !client.is_empty() {
        docs.push(format!("- Implement the trait of each protocol the client provides: {}.", traits(client)));
    }

    // An async package's functions take the connection's options last.
    let options = if shape.asynchronous { ", options" } else { "" };
    let serve_args = match server.is_empty() {
        true => format!("transport{options}"),
        false => format!("transport, Services {{ {} }}{options}", fields(server)),
    };
    let connect_args = match client.is_empty() {
        true => format!("transport{options}"),
        false => format!("transport, ClientServices {{ {} }}{options}", fields(client)),
    };
    if shape.asynchronous {
        docs.push(format!(
            "- Serve with [`serve`]`({serve_args}).await`, which runs until the peer leaves. [`accept`] hands the \
             connection back first, not yet running: take its `weak_handle()` to call the client, then `run().await` it."
        ));
        docs.push(format!("- Dial with [`connect`]`({connect_args}).await`, then `run().await` the connection it returns."));
        docs.push(
            "- `options` sets the connection up before its handshake: `ConnectionOptions::new().timer(..)` gives the \
             handshake a deadline, `Default::default()` waits as long as the peer takes."
                .to_string(),
        );
    } else {
        docs.push(format!(
            "- Serve with [`serve`]`({serve_args})`, which serves every call until the peer leaves. [`accept`] hands \
             the connection back first, for a server that calls the client or serves one call at a time."
        ));
        docs.push(format!("- Dial with [`connect`]`({connect_args})`."));
        docs.push(format!(
            "- Watch a connection, for logs or metrics, with an observer set before its handshake: \
             [`connect_on`]`({})`, and [`serve_on`] and [`accept_on`] the same way.",
            connect_args.replacen("transport", "builder(transport).observer(..)", 1)
        ));
    }

    // A side provides a subset of its protocols as well as all of them.
    let subset_of = |ty: &str, provided: &[connections::Provided]| {
        provided.first().map(|p| format!("`{ty}::new().with_{}(..)`", p.field))
    };
    let subset: Vec<String> = [subset_of("Services", server), subset_of("ClientServices", client)]
        .into_iter()
        .flatten()
        .collect();
    docs.push(format!(
        "- To provide only some of a side's protocols, start from {} and add each with its `with_` method, or write \
         [`Absent`] in the fields left out. {}",
        subset.join(" or "),
        match shape.negotiates {
            true => format!(
                "The `{}` handshake then lists what is provided and every protocol of the other side this end \
                 calls, and a protocol it doesn't list isn't on the connection.",
                connection.handshake
            ),
            false => "The connection then has a dispatcher for those only.".to_string(),
        }
    ));

    // Async, the dialling side calls through a handle it keeps, which owns the
    // connection: dropping the last one ends it. The accepting side calls
    // through a weak handle, so calling the client doesn't keep it up.
    let call = |p: &connections::Provided, handle: &str| -> Option<String> {
        let function = first_function(&ctx.req.schemas, &p.namespace, &p.name)?;
        Some(match shape.asynchronous {
            true => format!("`{}AsyncSender::new(&{handle}).{function}(..).await`", p.name),
            false => format!("`{}Sender::new(&mut conn).{function}(..)`", p.name),
        })
    };
    if let Some(example) = server.first().and_then(|p| call(p, "handle")) {
        docs.push(match shape.asynchronous {
            true => format!(
                "- Call the server from the dialling side through a handle kept for as long as the connection \
                 should stay up, `let handle = conn.handle();`: {example}. Dropping the last handle ends the \
                 connection."
            ),
            false => format!("- Call the server from the dialling side: {example}."),
        });
    }
    if let Some(example) = client.first().and_then(|p| call(p, "conn.weak_handle()")) {
        docs.push(format!(
            "- Call the client from the accepting side, on the connection [`accept`] returns or the peer a handler \
             is given: {example}."
        ));
    }

    let lockstep = lockstep_lines(ctx);
    if !lockstep.is_empty() {
        docs.push(String::new());
        docs.extend(lockstep);
    }
    docs.push(String::new());
    docs.push(
        "[`Connection<T>`](Connection) names the connection over a transport `T`, written `Connection<Tcp>`; \
         [`Format`] is the package's wire format."
            .into(),
    );

    render_inner_docs(&docs)
}


/// The first function of the protocol `name` in the schema `namespace`, as
/// an identifier: what a doc's example calls.
fn first_function(schemas: &[(String, Vec<FrozenUnit>)], namespace: &str, name: &str) -> Option<String> {
    schemas
        .iter()
        .filter(|(ns, _)| ns == namespace)
        .flat_map(|(_, units)| units)
        .find_map(|unit| match unit {
            FrozenUnit::Protocol(unit_items::Protocol { name: protocol, functions, .. }) if protocol == name => {
                functions.iter().find_map(|f| match f {
                    FrozenUnit::Function(unit_items::Function { name, .. }) => Some(ident(name)),
                    _ => None,
                })
            },
            _ => None,
        })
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


/// What the crate root says to use when the package has no connection of
/// its own: the lockstep protocols it does have, why its protocols don't
/// share a connection, or that it declares none.
pub fn render_no_connection_docs(ctx: &Context) -> rust::Tokens {
    let req = ctx.req;
    let mut docs: Vec<String> = Vec::new();

    if let Err(disagreement) = connections::package_connection_among(&req.schemas, req.packages(), &req.wire) {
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
            if connections::on_connection_among(&req.schemas, req.packages(), &req.wire, parameters) {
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
