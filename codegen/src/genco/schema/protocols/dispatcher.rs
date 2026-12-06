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
    let calls = calls_const(protocol.name);
    let result = fcx.mark("Result");
    let runtime_error = fcx.mark("RuntimeError");
    let transport = fcx.mark("Transport");
    let wire_format = fcx.mark("WireFormat");

    // `reply` is only touched by request/response arms; a protocol that is
    // entirely one-way never records anything.
    let reply = if protocol.functions.iter().all(|f| f.one_way) { "_reply" } else { "reply" };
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
            "handshake (`IR_HASH` + `format`'s and the framing's names) against".to_string(),
            "the peer first.".to_string(),
        ],
    };

    let server = match protocol.explicit_framing() {
        true => quote!($(fcx.mark("Server"))::with_framing(self, format, framing)),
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
        pub struct $(&name)<S>(pub S);

        impl<S: $(&protocol.ident)> $(fcx.mark("Dispatch")) for $(&name)<S> {
            fn calls(&self) -> &'static [&'static str] {
                $(&calls)
            }

            fn dispatch<W: $(&wire_format)>(
                &self,
                call: $(fcx.mark("Kind")),
                params: &[u8],
                fmt: &W,
                $reply: &mut $(fcx.mark("Reply")),
            ) -> $(&result)<(), $(&runtime_error)> {
                $arms
            }
        }

        impl<S: $(&protocol.ident)> $(&name)<S> {
            $(super::render_docs(Some(&serve_docs.join("\n"))))
            $(super::render_docs(Some(&format!("Encodes with `{format_name}`."))))
            pub fn serve<T: $(&transport)>(self, transport: &mut T) -> $(&result)<(), $(&runtime_error)> {
                self.serve_with_format(transport, $format::default())
            }

            $(super::render_docs(Some("[`serve`](Self::serve), encoding with `format` instead.")))
            pub fn serve_with_format<T: $(&transport), W: $(&wire_format)>(self, transport: &mut T, format: W)
            -> $(&result)<(), $(&runtime_error)> {
                $(if protocol.explicit_framing() {
                    let framing = $(fcx.encoding_type(&protocol.framing));
                })
                $serve
            }
        }
    })
}


/// The body of a dispatcher's `dispatch`: decode the call's params, run its
/// handler, and record (or, `asynchronous`, return) what it answered.
/// `fmt` is the format's expression, `peer` the handlers' first argument
/// (empty off a connection). `by_id`: calls carry their wire numbers.
pub fn render_dispatch_arms(
    fcx: &FileContext, functions: &[Function], calls: &str, fmt: &str, peer: &str, asynchronous: bool, by_id: bool,
) -> rust::Tokens {
    let ok = fcx.mark("Ok");
    let err = fcx.mark("Err");
    let fault = fcx.mark("Fault");
    let answer = fcx.mark("Answer");
    let runtime_error = fcx.mark("RuntimeError");

    let arms = functions.iter().enumerate().map(|(i, f)| {
        let arm = if by_id { f.call } else { i as u16 };

        // Params that won't decode are this call's failure, not the
        // connection's. A request/response call answers with a fault; a
        // one-way call has no response frame, so it stops here.
        let stop = match (f.one_way, asynchronous) {
            (true, false) => quote!(return $(&ok)(());),
            (true, true) => quote!(return $(&ok)($(&answer)::none());),
            (false, false) => quote! {
                reply.fault();
                return $(&ok)(());
            },
            (false, true) => quote!(return $(&ok)($(&answer)::fault());),
        };
        let undecodable = match (f.one_way, asynchronous) {
            (false, false) => quote! {
                $(&err)(_) => {
                    $(&stop)
                }
            },
            _ => quote!($(&err)(_) => $(&stop)),
        };

        let (decode, args) = match &f.params_ty {
            Some(ty) => {
                // Params that decode but fail their checks stop the same way.
                let check = validation::checks_on_decode(fcx, &f.members)
                    .then(|| validation::render_params_check(stop.clone()));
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
