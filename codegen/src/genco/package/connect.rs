//! `accept`, `serve` and `connect`: the functions a user calls to open the
//! package's connection.
//!
//! `connect` dials the other end, and `accept` takes a connection from it.
//! Both run the handshake and register the protocols this side provides,
//! then hand the connection back. `serve` does what `accept` does and then
//! keeps answering calls until the peer leaves.
//!
//! All of them open it with the runtime's builder, which sets a connection up
//! before its handshake runs. A blocking package gives its user that builder,
//! made with the package's format and envelope: `builder(transport)`, to set
//! an observer on. Each function then comes twice: `connect_on` takes the
//! builder, and `connect(transport, ..)` is `connect_on(builder(transport), ..)`.
//! An async package's take a `ConnectionOptions` instead: the clock the
//! handshake's deadline counts on, its timeout, the frame limit.

//
use super::{entry_const, runtime_error, services::Side, Package, Shape};
use crate::genco::schema::render_docs;

//
use comline_codegen::connections::Provided;

//
use genco::prelude::*;



pub fn render(package: &Package, shape: &Shape) -> rust::Tokens {
    let server = Side::server(package, shape);
    let client = Side::client(package, shape);

    let accept_docs = match shape.asynchronous {
        true => "Accept a connection over `transport`: run the handshake, then provide\n\
                 every protocol in `services` on it. The connection comes back not yet\n\
                 running, so the caller can take a `weak_handle()` to call the client with\n\
                 before it runs.",
        false => "Accept a connection over `transport`: run the handshake, then provide\n\
                  every protocol in `services` on it. The connection comes back not yet\n\
                  served, for a server that calls the client first, or serves one call at\n\
                  a time.",
    };
    // With nothing to provide, there's no `services` to take and none to
    // mention.
    let connect_docs = match client.is_some() {
        true => "Dial over `transport`: run the handshake, then provide every protocol in\n\
                 `services`, which the server calls. Call the server's protocols through\n\
                 their senders.",
        false => "Dial over `transport`: run the handshake. Call the server's protocols\n\
                  through their senders.",
    };

    // An async connection is set up from `options` before its handshake.
    let options_docs = "\n\n`options` sets the connection up before the handshake runs: give it a\n\
                        `timer` for the handshake to have a deadline.";
    let (accept_docs, connect_docs) = match shape.asynchronous {
        true => (format!("{accept_docs}{options_docs}"), format!("{connect_docs}{options_docs}")),
        false => (accept_docs.to_owned(), connect_docs.to_owned()),
    };

    let services = if server.is_some() { ", services" } else { "" };
    let serve = match shape.asynchronous {
        true => quote!(accept(transport$services, options).await?.run().await),
        false => quote!(accept_on(builder$services)?.serve()),
    };

    quote! {
        $(if !shape.asynchronous {
            $(render_docs(Some(
                "The package's connection over `transport`, not open yet. Give it an\n\
                 observer with `.observer(..)`, then open it with [`accept_on`],\n\
                 [`serve_on`] or [`connect_on`]."
            )))
            pub fn builder<T: $(shape.transport())>(transport: T) -> ConnectionBuilder<T> {
                $(runtime_builder(shape))
            }
            $['\n']
        })
        $(render_function(shape, "accept", &accept_docs, &server, true, body(shape, "accept", &server, &package.client)))

        $(render_function(
            shape, "serve", "[`accept`], then serve every call until the peer leaves.", &server, false, serve,
        ))

        $(render_function(shape, "connect", &connect_docs, &client, true, body(shape, "connect", &client, &package.server)))
    }
}


/// The function `name`, with this `body`. It takes what `side` provides, and
/// returns the connection if it `hands_back` one.
///
/// A blocking package gets two: the `_on` one has the `body`, and is given the
/// connection's `builder`; the other makes a plain one and calls it.
fn render_function(
    shape: &Shape, name: &str, docs: &str, side: &Option<Side>, hands_back: bool, body: rust::Tokens,
) -> rust::Tokens {
    let transport = shape.transport();
    let (bounds, services, pass) = match side {
        Some(side) => (
            format!(", {}", side.bounds()),
            format!(", services: {}<{}>", side.ty, side.generics()),
            ", services",
        ),
        None => (String::new(), String::new(), ""),
    };
    let result = |conn: &str| {
        let handed = if hands_back { conn } else { "()" };
        quote!(Result<$handed, $(runtime_error())>)
    };

    if shape.asynchronous {
        let options = rust::import("comline_runtime::connection", "ConnectionOptions");
        return quote! {
            $(render_docs(Some(docs)))
            pub async fn $name<T: $transport$bounds>(transport: T$services, options: $options) -> $(result("Connection<T>")) {
                $body
            }
        };
    }

    let (any, conn) = shape.any_connection();
    let mut on_docs = format!("[`{name}`], over a connection set up with [`builder`].");
    if !hands_back {
        on_docs.push_str(
            "\n\nThe observer goes when the connection ends: lend it, with\n\
             `.observer(&mut observer)`, to read it afterwards.",
        );
    }
    quote! {
        $(render_docs(Some(docs)))
        pub fn $name<T: $transport$(&bounds)>(transport: T$(&services)) -> $(result("Connection<T>")) {
            $(name)_on(builder(transport)$pass)
        }

        $(render_docs(Some(&on_docs)))
        pub fn $(name)_on<$any$bounds>(builder: ConnectionBuilder<T, O>$services) -> $(result(conn)) {
            $body
        }
    }
}


/// Open the connection by `opening` it (`accept` or `connect`), provide what
/// `side` gives on it, and hand it back. `called`: what the other side
/// provides, which this end lists to call when its handshake compares schemas
/// per protocol.
fn body(shape: &Shape, opening: &str, side: &Option<Side>, called: &[Provided]) -> rust::Tokens {
    let open = open(shape, opening);
    let provide = side.is_some().then(|| quote!(services.provide_on(&mut conn)?;));

    if !shape.negotiates {
        return match side {
            Some(_) => quote! {
                let mut conn = $open;
                $provide
                Ok(conn)
            },
            None => quote! {
                let conn = $open;
                Ok(conn)
            },
        };
    }

    let provided = if side.is_some() { "&services.entries()" } else { "&[]" };
    let called = called.iter().map(|p| entry_const(&p.namespace, &p.name)).collect::<Vec<_>>().join(", ");
    // An async connection's extensions are reached through a handle.
    let binding = if shape.asynchronous && side.is_none() { "conn" } else { "mut conn" };
    // What the handshake agreed goes with the connection, where senders
    // check each call against it.
    // The runtime's own trait reads it, whichever handshake this is.
    let agreed = match shape.asynchronous {
        true => "comline_runtime::handshake::AsyncHandshake::agreed",
        false => "comline_runtime::handshake::Handshake::agreed",
    };
    let negotiation = quote! {
        Negotiation { negotiated: $agreed(&handshake).cloned().unwrap_or_else(|| unreachable!("a handshake that succeeded agreed something")) }
    };
    let keep = match shape.asynchronous {
        true => quote!($(shape.peer())::extensions(&conn.weak_handle()).insert($negotiation);),
        false => quote!($(shape.peer())::extensions(&mut conn).insert($negotiation);),
    };

    quote! {
        let mut handshake = handshake($provided, &[$called])?;
        let $binding = $open;
        $keep
        $provide
        Ok(conn)
    }
}


/// The runtime's builder of the package's connection, over `transport`.
fn runtime_builder(shape: &Shape) -> String {
    format!(
        "{}::builder(transport, {}::default(), {})",
        shape.conn(), shape.format_path(), shape.envelope.path()
    )
}


/// The expression `opening` the connection (`accept` or `connect`) with the
/// package's handshake, from a builder: the caller's, or async, one set up
/// from the caller's `options`.
fn open(shape: &Shape, opening: &str) -> String {
    let (builder, wait) = match shape.asynchronous {
        true => (format!("{}.options(options)", runtime_builder(shape)), ".await"),
        false => ("builder".to_string(), ""),
    };

    // `handshake`, built by the caller from what it lists: its outcome is
    // kept.
    let handshake = match shape.negotiates {
        true => Some("handshake"),
        false => shape.handshake.as_ref().map(|h| h.path()),
    };

    match handshake {
        Some(handshake) => format!("{builder}.{opening}(&mut {handshake}, CONNECTION_IR_HASH){wait}?"),
        None => format!("{builder}.unverified()"),
    }
}
