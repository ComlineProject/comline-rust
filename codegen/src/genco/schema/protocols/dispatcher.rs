//! The code that answers a protocol's calls.
//!
//! A dispatcher wraps the user's implementation of the protocol's trait. For
//! each incoming call it finds the function, decodes the params, runs the
//! checks they have, calls the implementation and encodes what it returned
//! or threw.
//!
//! There are three kinds. A lockstep protocol's dispatcher implements the
//! runtime's `Dispatch` and has `serve` functions of its own. A protocol on
//! the connection gets one that the package module registers with
//! `provide_on`, and an async package gets the async version of that.

//
use crate::genco::{context::FileContext, validation};
use super::{functions::Function, items::calls_const, Protocol};

//
use genco::prelude::*;

//
use eyre::Result;



/// A lockstep protocol's dispatcher: `<Proto>Dispatcher`, implementing the
/// runtime's `Dispatch`, which a `Server` serves over a transport.
pub fn render_lockstep_dispatcher(fcx: &FileContext, protocol: &Protocol) -> Result<rust::Tokens> {
    let name = format!("{}Dispatcher", protocol.name);
    let s = fcx.type_param("S");
    let calls = calls_const(protocol.name);
    let result = fcx.mark("Result");
    let runtime_error = fcx.mark("RuntimeError");
    let transport = fcx.mark("Transport");
    let wire_format = fcx.mark("WireFormat");

    let arms = render_dispatch_arms(fcx, &protocol.functions, &calls, "fmt", "", false, false);

    let (format, format_name) = protocol.format(fcx)?;
    let serve_docs = match (protocol.no_handshake, &protocol.custom_handshake) {
        (true, _) => vec![
            "Serve this protocol over `transport`. No handshake runs".to_string(),
            "(`@handshake = \"none\"`): nothing checks the peer's schema or encoding.".to_string(),
        ],
        (false, Some(handshake)) => vec![
            "Serve this protocol over `transport`, running its handshake".to_string(),
            format!("(`{}`) against the peer first.", handshake.type_name()),
        ],
        (false, None) => vec![
            "Serve this protocol over `transport`, running the connection".to_string(),
            "handshake (`IR_HASH` + `format`'s and the envelope's names) against".to_string(),
            "the peer first.".to_string(),
        ],
    };

    let server = match protocol.explicit_envelope() {
        true => quote!($(fcx.mark("Server"))::with_envelope(self, format, envelope)),
        false => quote!($(fcx.mark("Server"))::new(self, format)),
    };
    let handshake = match (protocol.no_handshake, &protocol.custom_handshake) {
        (true, _) => Some(fcx.mark("NoHandshake")),
        (false, Some(handshake)) => Some(fcx.encoding_type(handshake)),
        (false, None) => None,
    };
    let serve = match handshake {
        Some(handshake) => quote!($server.serve_with(transport, &mut $handshake, IR_HASH)),
        None => quote!($server.serve(transport, IR_HASH)),
    };

    Ok(quote! {
        $(&protocol.unverified)
        pub struct $(&name)<$(&s)>(pub $(&s));

        impl<$(&s): $(&protocol.ident)> $(fcx.mark("Dispatch")) for $(&name)<$(&s)> {
            fn calls(&self) -> &'static [&'static str] {
                $(&calls)
            }

            fn dispatch<W: $(&wire_format)>(
                &self,
                call: $(fcx.mark("Kind")),
                params: &[u8],
                fmt: &W,
                reply: &mut $(fcx.mark("Reply")),
            ) -> $(&result)<(), $(&runtime_error)> {
                $arms
            }
        }

        impl<$(&s): $(&protocol.ident)> $(&name)<$(&s)> {
            $(super::render_docs(Some(&serve_docs.join("\n"))))
            $(super::render_docs(Some(&format!("Encodes with `{format_name}`."))))
            pub fn serve<T: $(&transport)>(self, transport: &mut T) -> $(&result)<(), $(&runtime_error)> {
                self.serve_with_format(transport, $format::default())
            }

            $(super::render_docs(Some("[`serve`](Self::serve), encoding with `format` instead.")))
            pub fn serve_with_format<T: $(&transport), W: $(&wire_format)>(self, transport: &mut T, format: W)
            -> $(&result)<(), $(&runtime_error)> {
                $(if protocol.explicit_envelope() {
                    let envelope = $(fcx.encoding_type(&protocol.envelope));
                })
                $serve
            }
        }
    })
}


/// What a dispatcher's `provide_on` documents about its `Result`: the same on
/// every connection, blocking or async.
const PROVIDE_ERRORS: &str = "Fails with `RuntimeError::Unavailable` when the connection's handshake\n\
    negotiated its protocols and didn't accept this one: this end didn't list it,\n\
    or the peer refused it, as the error's `cause` says. A connection that didn't\n\
    negotiate accepts it.";


/// A blocking protocol's dispatcher on a connection: `<Proto>Dispatcher`,
/// implementing the runtime's `Dispatch`, provided on a `Connection`. Its
/// handlers are given the peer that called them.
pub fn render_dispatcher(fcx: &FileContext, protocol: &Protocol) -> rust::Tokens {
    let name = format!("{}Dispatcher", protocol.name);
    let s = fcx.type_param("S");
    let calls = calls_const(protocol.name);
    let result = fcx.mark("Result");
    let runtime_error = fcx.mark("RuntimeError");
    let wire_format = fcx.mark("WireFormat");
    let kind = fcx.mark("Kind");
    let reply_ty = fcx.mark("Reply");

    let arms = render_dispatch_arms(fcx, &protocol.functions, &calls, "peer.format()", "peer", false, protocol.by_id);

    quote! {
        $(&protocol.unverified)
        $(if protocol.covered { #[doc(hidden)] })
        pub struct $(&name)<$(&s)>(pub $(&s));

        impl<$(&s): $(&protocol.ident)> $(fcx.mark("Dispatch")) for $(&name)<$(&s)> {
            fn calls(&self) -> &'static [&'static str] {
                $(&calls)
            }

            $(super::render_docs(Some("Only served on a connection, whose handlers are given the peer:\nanywhere else the caller hears a fault.")))
            fn dispatch<W: $(&wire_format)>(
                &self,
                _call: $(&kind),
                _params: &[u8],
                _fmt: &W,
                reply: &mut $(&reply_ty),
            ) -> $(&result)<(), $(&runtime_error)> {
                reply.fault();
                $(fcx.mark("Ok"))(())
            }

            fn dispatch_with<P: $(fcx.mark("Peer"))>(
                &self,
                call: $(&kind),
                params: &[u8],
                reply: &mut $(&reply_ty),
                peer: &mut P,
            ) -> $(&result)<(), $(&runtime_error)> {
                $arms
            }
        }

        impl<$(&s): $(&protocol.ident)> $(&name)<$(&s)> {
            $(render_protocol_number(fcx, protocol))

            $(render_provide_docs(protocol))
            pub fn provide_on<T, W, F, O>(
                self,
                conn: &mut $(fcx.mark("Connection"))<T, W, F, O>,
            ) -> $(&result)<(), $(&runtime_error)>
            where
                $(&s): 'static,
                T: $(fcx.mark("Transport")),
                W: $(&wire_format),
                F: $(fcx.mark("ConnectionEnvelope")),
                O: $(fcx.mark("Observer")),
            {
                conn.provide(Self::PROTOCOL, self)
            }
        }
    }
}


/// An async protocol's dispatcher: `<Proto>AsyncDispatcher`, implementing
/// the runtime's `AsyncDispatch`, provided on an `AsyncConnection`.
pub fn render_async_dispatcher(fcx: &FileContext, protocol: &Protocol) -> rust::Tokens {
    let name = format!("{}AsyncDispatcher", protocol.name);
    let s = fcx.type_param("S");
    let calls = calls_const(protocol.name);
    let result = fcx.mark("Result");
    let runtime_error = fcx.mark("RuntimeError");
    let arms = render_dispatch_arms(fcx, &protocol.functions, &calls, "peer.format()", "peer", true, protocol.by_id);

    quote! {
        $(&protocol.unverified)
        $(if protocol.covered { #[doc(hidden)] })
        pub struct $(&name)<$(&s)>(pub $(&s));

        impl<$(&s): $(&protocol.ident)> $(fcx.mark("AsyncDispatch")) for $(&name)<$(&s)> {
            fn calls(&self) -> &'static [&'static str] {
                $(&calls)
            }

            async fn dispatch<'a, P: $(fcx.mark("AsyncPeer"))>(
                &'a self,
                call: $(fcx.mark("Kind")),
                params: &'a [u8],
                peer: &'a P,
            ) -> $(&result)<$(fcx.mark("Answer")), $(&runtime_error)> {
                $arms
            }
        }

        impl<$(&s): $(&protocol.ident)> $(&name)<$(&s)> {
            $(render_protocol_number(fcx, protocol))

            $(render_provide_docs(protocol))
            pub fn provide_on<T, W, F, O>(
                self,
                conn: &mut $(fcx.mark("AsyncConnection"))<T, W, F, O>,
            ) -> $(&result)<(), $(&runtime_error)>
            where
                T: $(fcx.mark("AsyncTransport")),
                W: $(fcx.mark("WireFormat")) + Send + Sync + 'static,
                F: $(fcx.mark("ConnectionEnvelope")) + Send + Sync + 'static,
                O: $(fcx.mark("Observer")) + Send + 'static,
            {
                conn.provide(Self::PROTOCOL, self)
            }
        }
    }
}


/// `PROTOCOL`, the number a dispatcher's or sender's frames carry.
pub fn render_protocol_number(fcx: &FileContext, protocol: &Protocol) -> rust::Tokens {
    quote! {
        $(super::render_docs(Some("This protocol's number on a connection.")))
        #[doc(hidden)]
        pub const PROTOCOL: $(fcx.mark("ProtocolNumber")) = $(protocol.number.to_string());
    }
}


fn render_provide_docs(protocol: &Protocol) -> rust::Tokens {
    super::render_docs(Some(&format!(
        "Provide this protocol on `conn`: the peer's calls to it come here.\nOpen `conn` with {}.\n\n{PROVIDE_ERRORS}",
        protocol.open
    )))
}


/// The body of a dispatcher's `dispatch`: decode the call's params, run its
/// handler, and record (or, `asynchronous`, return) what it answered, or why
/// its params were refused.
/// `fmt` is the format's expression, `peer` the handlers' first argument
/// (empty off a connection). `by_id`: calls carry their wire numbers.
pub fn render_dispatch_arms(
    fcx: &FileContext, functions: &[Function], calls: &str, fmt: &str, peer: &str, asynchronous: bool, by_id: bool,
) -> rust::Tokens {
    let ok = fcx.mark("Ok");
    let err = fcx.mark("Err");
    let fault = fcx.mark("Fault");
    // Only an async dispatcher answers: marking it says the file is async.
    let answer = if asynchronous { fcx.mark("Answer") } else { rust::Tokens::new() };
    let runtime_error = fcx.mark("RuntimeError");

    let arms = functions.iter().enumerate().map(|(i, f)| {
        let arm = if by_id { f.call } else { i as u16 };

        // Params that won't decode are this call's failure, not the
        // connection's. A request/response call answers with a fault; a
        // one-way call has no response frame, so it stops here. Why stays on
        // this side, where an observer is told.
        let refused = if f.one_way { "dropped" } else { "failed" };
        let refuse = |error: rust::Tokens| match asynchronous {
            true => quote!(return $(&ok)($(&answer)::$refused($error))),
            false => quote! {
                reply.$refused($error);
                return $(&ok)(())
            },
        };
        let undecodable = match asynchronous {
            true => quote!($(&err)(error) => $(refuse(quote!(error))),),
            false => quote! {
                $(&err)(error) => {
                    $(refuse(quote!(error)));
                }
            },
        };

        let (decode, args) = match &f.params_ty {
            Some(ty) => {
                // Params that decode but fail their checks stop the same way,
                // for the error a nested struct gives when its own fail.
                let check = validation::checks_on_decode(fcx, &f.members).then(|| {
                    let other = quote!($(fcx.mark("SerializationCause"))::Other);
                    validation::render_params_check(refuse(quote!($(&runtime_error)::Decode { cause: $other })))
                });
                let decode = quote! {
                    let p: $ty = match $fmt.decode(params) {
                        $(&ok)(p) => p,
                        $(&undecodable)
                    };
                    $check
                };
                (decode, f.args.iter().map(|a| format!("p.{}", a.ident)).collect::<Vec<_>>())
            },
            None => {
                let decode = quote! {
                    let _: () = match $fmt.decode(params) {
                        $(&ok)(unit) => unit,
                        $(&undecodable)
                    };
                };
                (decode, vec![])
            },
        };
        let args = (!peer.is_empty()).then_some(peer.to_string()).into_iter().chain(args).collect::<Vec<_>>().join(", ");
        let call = quote!(self.0.$(&f.ident)($args)$(if asynchronous { .await }));

        let encode = |value: rust::Tokens| quote! {
            let mut body = $(fcx.mark("Vec"))::new();
            $fmt.encode(&$value, &mut body)?;
        };
        let errors = f.throws.iter().map(|(ordinal, error)| {
            let answered = match asynchronous {
                true => quote!($(&ok)($(&answer)::err($(format!("{ordinal}u16")), body))),
                false => quote!(reply.err($(format!("{ordinal}u16")), &body);),
            };
            quote! {
                $(&err)($(&fault)::App($(&f.err_ty)::$error(e))) => {
                    $(encode(quote!(e)))
                    $answered
                }
            }
        });
        // The error type is `Infallible`, so this arm is unreachable: it is
        // what keeps the `match` exhaustive.
        let never = f.throws.is_empty().then(|| quote!($(&err)($(&fault)::App(never)) => match never {},));

        let handled = match (f.one_way, asynchronous) {
            // Run the handler; record nothing, so nothing is replied.
            (true, false) => quote!($call;),
            (true, true) => quote! {
                $call;
                $(&ok)($(&answer)::none())
            },
            (false, false) => quote! {
                match $call {
                    $(&ok)(value) => {
                        $(encode(f.returned("value")))
                        reply.ok(&body);
                    }
                    $(for error in errors => $error$['\r'])
                    $never
                    $(&err)($(&fault)::Internal) => reply.fault(),
                }
            },
            (false, true) => quote! {
                match $call {
                    $(&ok)(value) => {
                        $(encode(f.returned("value")))
                        $(&ok)($(&answer)::ok(body))
                    }
                    $(for error in errors => $error$['\r'])
                    $never
                    $(&err)($(&fault)::Internal) => $(&ok)($(&answer)::fault()),
                }
            },
        };

        quote! {
            $(arm.to_string()) => {
                $decode
                $handled
                $(if !asynchronous { $(&ok)(()) })
            }
        }
    });

    let target = match by_id {
        // A call carries its function's wire number, which isn't its
        // position: matched as it is.
        true => quote! {
            let number = match call {
                $(fcx.mark("Kind"))::Id(number) => number,
                $(fcx.mark("Kind"))::Named(_) => return $(&err)($(&runtime_error)::UnknownCall),
            };
            match number
        },
        false => quote!(match call.resolve($calls).ok_or($(&runtime_error)::UnknownCall)?),
    };

    quote! {
        $target {
            $(for arm in arms => $arm$['\r'])
            _ => $(&err)($(&runtime_error)::UnknownCall),
        }
    }
}
