//! The code that calls a protocol on the other end.
//!
//! A lockstep protocol gets `<Protocol>Client`, which connects to a provider
//! and calls it. A protocol on the connection gets `<Protocol>Sender`, which
//! calls through a peer the connection gave, or `<Protocol>AsyncSender` in an
//! async package.
//!
//! Each has one method per function. A method sends the call, waits for the
//! reply unless the function is one-way, and decodes the result or the
//! error. When the handshake negotiates each protocol separately, the method
//! first checks that the peer accepted the call.

//
use crate::genco::context::FileContext;
use super::{dispatcher::render_protocol_number, functions::Function, render_docs, Protocol};

//
use genco::prelude::*;

//
use eyre::Result;



/// How a client or sender reaches the other end: what its methods differ by.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// A lockstep `Client`, which only calls.
    Lockstep,
    /// A `Peer` on a connection, called with the protocol's number.
    Connection,
    /// An `AsyncPeer`, whose calls are awaited.
    Async,
}


/// A lockstep protocol's client: `<Proto>Client`, wrapping the runtime's
/// `Client`, with a method per function. Its own `connect` opens one with the
/// runtime's default observer; `new` takes any.
pub fn render_client(fcx: &FileContext, protocol: &Protocol) -> Result<rust::Tokens> {
    let name = format!("{}Client", protocol.name);
    let result = fcx.mark("Result");
    let runtime_error = fcx.mark("RuntimeError");
    let transport = fcx.mark("Transport");
    let wire_format = fcx.mark("WireFormat");
    let client = fcx.mark("Client");
    let ok = fcx.mark("Ok");

    let (t, w, o) = (fcx.type_param("T"), fcx.type_param("W"), fcx.type_param("O"));

    // The observer's type comes after the envelope's, so the envelope is
    // named even when it's the one the runtime defaults to.
    let client_ty = quote!($(&client)<$(&t), $(&w), $(fcx.encoding_type(&protocol.envelope)), $(&o)>);
    let bind_docs = match protocol.no_handshake {
        true => "Bind to the provider. No handshake runs (`@handshake = \"none\"`).",
        false => "Bind + run the connection handshake against the provider.",
    };

    let handshake = match (protocol.no_handshake, &protocol.custom_handshake) {
        (true, _) => Some(fcx.mark("NoHandshake")),
        (false, Some(handshake)) => Some(fcx.encoding_type(handshake)),
        (false, None) => None,
    };
    let envelope = protocol.explicit_envelope().then(|| quote!(let envelope = $(fcx.encoding_type(&protocol.envelope));));
    let connect = match (handshake, protocol.explicit_envelope()) {
        (Some(handshake), explicit) => {
            let envelope = match explicit {
                true => quote!(envelope),
                false => fcx.encoding_type(&protocol.envelope),
            };
            quote!($(&ok)(Self($(&client)::connect_with(transport, format, $envelope, &mut $handshake, IR_HASH)?)))
        },
        (None, true) => quote!($(&ok)(Self($(&client)::connect_with_envelope(transport, format, envelope, IR_HASH)?))),
        (None, false) => quote!($(&ok)(Self($(&client)::connect(transport, format, IR_HASH)?))),
    };

    let methods = render_methods(fcx, protocol, Reach::Lockstep);
    let (format, format_name) = protocol.format(fcx)?;

    Ok(quote! {
        $(&protocol.unverified)
        pub struct $(&name)<$(&t), $(&w), $(&o) = $(fcx.mark("DefaultObserver"))>(pub $(&client_ty));

        impl<$(&t): $(&transport), $(&w): $(&wire_format), $(&o): $(fcx.mark("Observer"))> $(&name)<$(&t), $(&w), $(&o)> {
            $(render_docs(Some(&format!(
                "Call through `client`, connected by hand: one with an observer, say\n\
                 (`{}::builder(..).observer(..)`).",
                fcx.mark_text("Client")
            ))))
            pub fn new(client: $(&client_ty)) -> Self {
                Self(client)
            }
            $methods
        }

        impl<$(&t): $(&transport), $(&w): $(&wire_format)> $(&name)<$(&t), $(&w)> {
            $(render_docs(Some(bind_docs)))
            $(render_docs(Some("[`connect`](Self::connect), encoding with `format`.")))
            pub fn connect_with_format(transport: $(&t), format: $(&w)) -> $(&result)<Self, $(&runtime_error)> {
                $envelope
                $connect
            }
        }

        impl<$(&t): $(&transport)> $(&name)<$(&t), $(&format)> {
            $(render_docs(Some(bind_docs)))
            $(render_docs(Some(&format!("Encodes with `{format_name}`."))))
            pub fn connect(transport: $(&t)) -> $(&result)<Self, $(&runtime_error)> {
                Self::connect_with_format(transport, $(&format)::default())
            }
        }
    })
}


/// A blocking protocol's sender on a connection: `<Proto>Sender`, calling
/// through any `Peer`.
pub fn render_sender(fcx: &FileContext, protocol: &Protocol) -> rust::Tokens {
    let name = format!("{}Sender", protocol.name);
    let peer = fcx.mark("Peer");
    let p = fcx.type_param("P");

    quote! {
        $(&protocol.unverified)
        $(render_docs(Some(&format!(
            "Calls protocol `{}` on the other end of a connection: the peer a\n`{}` reaches, or the one a handler was given.",
            protocol.name, fcx.mark_text("Connection")
        ))))
        pub struct $(&name)<'p, $(&p): $(&peer)>(pub &'p mut $(&p));

        impl<'p, $(&p): $(&peer)> $(&name)<'p, $(&p)> {
            $(render_protocol_number(fcx, protocol))

            pub fn new(peer: &'p mut $(&p)) -> Self {
                Self(peer)
            }
            $(render_methods(fcx, protocol, Reach::Connection))
        }
    }
}


/// An async protocol's sender: `<Proto>AsyncSender`, calling through any
/// `AsyncPeer`: an `AsyncConnection`'s handle, or the peer a handler was
/// given.
pub fn render_async_sender(fcx: &FileContext, protocol: &Protocol) -> rust::Tokens {
    let name = format!("{}AsyncSender", protocol.name);
    let peer = fcx.mark("AsyncPeer");
    let p = fcx.type_param("P");

    quote! {
        $(&protocol.unverified)
        $(render_docs(Some(&format!(
            "Calls protocol `{}` on the other end of a connection: the peer an\n`{}`'s handle reaches, or the one a handler was given.",
            protocol.name, fcx.mark_text("AsyncConnection")
        ))))
        pub struct $(&name)<'p, $(&p): $(&peer)>(pub &'p $(&p));

        impl<'p, $(&p): $(&peer)> $(&name)<'p, $(&p)> {
            $(render_protocol_number(fcx, protocol))

            pub fn new(peer: &'p $(&p)) -> Self {
                Self(peer)
            }
            $(render_methods(fcx, protocol, Reach::Async))
        }
    }
}


/// A method per function, each after a blank line.
fn render_methods(fcx: &FileContext, protocol: &Protocol, reach: Reach) -> rust::Tokens {
    let mut tokens = rust::Tokens::new();
    for (i, f) in protocol.functions.iter().enumerate() {
        let peer = match reach {
            Reach::Async => "self.0",
            _ => "&mut *self.0",
        };
        tokens.line();
        tokens.append(render_method(fcx, f, reach, protocol.check(fcx, i, peer)));
    }
    tokens
}


/// A method for `f`: send the call, and decode what answers it. `check` runs
/// first, when the handshake compares schemas per protocol.
fn render_method(fcx: &FileContext, f: &Function, reach: Reach, check: Option<rust::Tokens>) -> rust::Tokens {
    let result = fcx.mark("Result");
    let runtime_error = fcx.mark("RuntimeError");
    let call_error = fcx.mark("CallError");
    let outcome = fcx.mark("Outcome");
    let err = fcx.mark("Err");

    let params = match &f.params_ty {
        Some(ty) => quote!(&$ty { $(for arg in &f.args join (, ) => $(&arg.ident)) }),
        None => quote!(&()),
    };
    // Both addresses: the envelope picks (position for datagram, name for a
    // envelope that names calls, wire number for one that numbers them). A
    // connection's call takes the protocol's number first.
    let call = quote!($(fcx.mark("Call"))::new($(f.call.to_string()), $(quoted(&f.method))));
    let address = match reach {
        Reach::Lockstep => call,
        _ => quote!(Self::PROTOCOL, $call),
    };
    let this = match reach {
        Reach::Async => quote!(&self),
        _ => quote!(&mut self),
    };

    if f.one_way {
        // Fire-and-forget: no reply, so no `CallError<E>`, and nothing to
        // await.
        return quote! {
            pub fn $(&f.ident)($this$(f.sig_args())) -> $(&result)<(), $(&runtime_error)> {
                $check
                self.0.notify($address, $params)
            }
        };
    }

    let call = match f.timeout_ms {
        Some(ms) => quote!(self.0.call_with_timeout($address, $params, core::time::Duration::from_millis($(ms.to_string())))),
        None => quote!(self.0.call($address, $params)),
    };
    let (send, outcome_of) = match reach {
        Reach::Async => (
            quote! {
                let reply = $call.await?;
                let fmt = self.0.format();
            },
            quote!(reply.outcome()),
        ),
        _ => (quote!(let (reply, fmt) = $call?;), quote!(reply)),
    };
    let errors = f.throws.iter().map(|(ordinal, error)| quote! {
        $(&outcome)::Err { id: $(format!("{ordinal}u16")), body } => {
            let e: $error = fmt.decode(body)?;
            $(&err)($(&call_error)::App($(&f.err_ty)::$error(e)))
        }
    });

    quote! {
        pub $(if reach == Reach::Async { async }) fn $(&f.ident)($this$(f.sig_args())) -> $(&result)<$(&f.ret), $(&call_error)<$(&f.err_ty)>> {
            $check
            $send
            match $outcome_of {
                $(&outcome)::Ok(payload) => fmt.decode(payload)$(f.unwrap_return()).map_err($(&call_error)::Runtime),
                $(for error in errors => $error$['\r'])
                $(&outcome)::Err { id, .. } => $(&err)($(&call_error)::Runtime($(&runtime_error)::Remote { id })),
                $(&outcome)::Fault => $(&err)($(&call_error)::Runtime($(&runtime_error)::Provider)),
            }
        }
    }
}
