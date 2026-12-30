//! The docs at the top of the package module: what a user implements, serves,
//! dials and calls. A package with no connection of its own gets docs too, at
//! the crate root, saying what it has instead.

//
use super::{display_path, Package, Shape};
use crate::genco::context::Context;
use crate::ident::ident;

//
use comline_codegen::connections;
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;

//
use genco::prelude::*;



/// What the package's user is pointed at, first: how to serve, dial and
/// call on its connection, and its lockstep protocols.
pub fn render(ctx: &Context, package: &Package, shape: &Shape) -> rust::Tokens {
    let connection = &package.connection;
    let (server, client) = (&package.server, &package.client);

    let share = match package.set {
        Some(set) => format!("The protocols of the connection set `{set}` share one connection"),
        None => "The package's protocols share one connection".to_string(),
    };
    let mut docs: Vec<String> = vec![
        format!(
            "{share}: `{}` envelope, the `{}` handshake. To use it:",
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
    }

    // The builder takes what `options` sets, so the `_on` forms don't.
    let (options, wait) = match shape.asynchronous {
        true => (" The builder has a method for each of the `options` too.", ".await"),
        false => ("", ""),
    };
    let services = match client.is_empty() {
        true => String::new(),
        false => format!(", ClientServices {{ {} }}", fields(client)),
    };
    docs.push(format!(
        "- Watch a connection, for logs or metrics, with an observer set before its handshake: \
         [`connect_on`]`(builder(transport).observer(..){services}){wait}`, and [`serve_on`] and [`accept_on`] the \
         same way.{options}"
    ));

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

    // Those are the package's: the crate root says them beside its sets.
    let lockstep = if package.set.is_none() { lockstep_lines(ctx) } else { Vec::new() };
    if !lockstep.is_empty() {
        docs.push(String::new());
        docs.extend(lockstep);
    }
    docs.push(String::new());
    docs.push(format!(
        "[`Connection<T>`](Connection) names the connection over a transport `T`, written `Connection<Tcp>`; \
         [`Format`] is {} wire format.",
        if package.set.is_some() { "its" } else { "the package's" }
    ));

    render_inner_docs(&docs)
}


/// What the crate root says to use when the package has no one connection:
/// each connection set's module, the lockstep protocols it does have, why its
/// protocols don't share a connection, or that it declares none.
pub fn render_no_connection_docs(ctx: &Context) -> rust::Tokens {
    let req = ctx.req;
    let mut docs: Vec<String> = Vec::new();

    if !ctx.connections.is_empty() {
        docs.push(
            "The package's protocols are in connection sets, each with a connection of its own: serve and dial one with \
             its module's `serve` and `connect`."
                .into(),
        );
        docs.push(String::new());
        for package in &ctx.connections {
            let mut protocols: Vec<String> = Vec::new();
            for p in package.server.iter().chain(&package.client) {
                let path = format!("`{}`", display_path(&p.namespace, &p.name));
                if !protocols.contains(&path) {
                    protocols.push(path);
                }
            }
            docs.push(format!("- [`{}`]: {}.", package.module().unwrap_or_default(), protocols.join(", ")));
        }
    } else if let Err(disagreement) = connections::package_connection_among(&req.schemas, req.packages(), &req.wire) {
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
            if ctx.in_a_set(namespace, name) || connections::on_connection_among(&req.schemas, req.packages(), &req.wire, parameters) {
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
