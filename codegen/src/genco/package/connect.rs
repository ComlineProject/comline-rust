//! `accept`, `serve` and `connect`: the functions a user calls to open the
//! package's connection.
//!
//! `connect` dials the other end, and `accept` takes a connection from it.
//! Both run the handshake and register the protocols this side provides,
//! then hand the connection back. `serve` does what `accept` does and then
//! keeps answering calls until the peer leaves.
//!
//! Each function picks the runtime constructor that fits the connection: a
//! default envelope and handshake use the plain constructors, anything else
//! goes through the `*_with` ones. An async package's go through the
//! runtime's builder instead, and take a `ConnectionOptions` for it: the
//! clock the handshake's deadline counts on, its timeout, the frame limit.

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
                 running, so the caller can take a `handle()` to call the client with\n\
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

    let pass = if server.is_some() { "transport, services" } else { "transport" };
    let serve = match shape.asynchronous {
        true => quote!(accept($pass, options).await?.run().await),
        false => quote!(accept($pass)?.serve()),
    };

    quote! {
        $(render_docs(Some(&accept_docs)))
        $(signature(shape, "accept", &server, quote!(Connection<T>))) {
            $(body(shape, &server, &open(shape, "accept"), &package.client))
        }

        $(render_docs(Some("[`accept`], then serve every call until the peer leaves.")))
        $(signature(shape, "serve", &server, quote!(()))) {
            $serve
        }

        $(render_docs(Some(&connect_docs)))
        $(signature(shape, "connect", &client, quote!(Connection<T>))) {
            $(body(shape, &client, &open(shape, "connect"), &package.server))
        }
    }
}


/// `pub fn name<T: Transport, A: ProvideA>(transport: T, services: Services<A>) -> Result<ret, RuntimeError>`,
/// without `services` for a side that provides nothing, and with
/// `options: ConnectionOptions` last when it's async.
fn signature(shape: &Shape, name: &str, side: &Option<Side>, ret: rust::Tokens) -> rust::Tokens {
    let transport = shape.transport();
    let result = quote!(Result<$ret, $(runtime_error())>);
    let asynchronous = shape.asynchronous.then(|| quote!(async));
    let options = shape
        .asynchronous
        .then(|| quote!(, options: $(rust::import("comline_runtime::connection", "ConnectionOptions"))));

    match side {
        Some(side) => quote! {
            pub $asynchronous fn $name<T: $transport, $(side.bounds())>(transport: T, services: $(side.ty)<$(side.generics())>$options) -> $result
        },
        None => quote!(pub $asynchronous fn $name<T: $transport>(transport: T$options) -> $result),
    }
}


/// Open the connection, provide what `side` gives on it, and hand it back.
/// `called`: what the other side provides, which this end lists to call
/// when its handshake compares schemas per protocol.
fn body(shape: &Shape, side: &Option<Side>, open: &str, called: &[Provided]) -> rust::Tokens {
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
        Negotiation { negotiated: $agreed(&handshake).cloned().unwrap_or_else(|| unreachable!("a handshake that succeeded agreed something")), unavailable: None }
    };
    let keep = match shape.asynchronous {
        true => quote!($(shape.peer())::extensions(&conn.handle()).insert($negotiation);),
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


/// The expression opening the connection on `side` (`accept` or
/// `connect`), as the envelope and handshake have it.
fn open(shape: &Shape, side: &str) -> String {
    let conn = shape.conn();
    let value = format!("{}::default()", shape.format_path());
    let envelope = shape.envelope.path();

    // `handshake`, built by the caller from what it lists: its outcome is
    // kept.
    let handshake = match shape.negotiates {
        true => Some("handshake"),
        false => shape.handshake.as_ref().map(|h| h.path()),
    };

    // Async: the builder, set up from `options` before the handshake runs,
    // whatever the envelope and handshake are.
    if shape.asynchronous {
        let builder = format!("{conn}::builder(transport, {value}, {envelope}).options(options)");
        return match handshake {
            Some(handshake) => format!("{builder}.{side}(&mut {handshake}, CONNECTION_IR_HASH).await?"),
            None => format!("{builder}.unverified()"),
        };
    }

    if shape.negotiates {
        return format!("{conn}::{side}_with(transport, {value}, {envelope}, &mut handshake, CONNECTION_IR_HASH)?");
    }

    // A handshake other than the one the runtime's constructors run (and not `none`) runs through
    // `accept_with` / `connect_with` whatever the envelope is.
    let custom = shape.handshake.as_ref().filter(|h| !h.is_runtime_default_handshake()).map(|h| h.path());

    match (shape.typed, shape.unverified) {
        (false, false) => match custom {
            Some(custom) => format!("{conn}::{side}_with(transport, {value}, {envelope}, &mut {custom}, CONNECTION_IR_HASH)?"),
            None => format!("{conn}::{side}(transport, {value}, CONNECTION_IR_HASH)?"),
        },
        (false, true) => format!("{conn}::new_unverified(transport, {value})"),
        (true, false) => format!(
            "{conn}::{side}_with(transport, {value}, {envelope}, &mut {}, CONNECTION_IR_HASH)?",
            handshake.unwrap_or_default()
        ),
        (true, true) => format!("{conn}::with_envelope_unverified(transport, {value}, {envelope})"),
    }
}
