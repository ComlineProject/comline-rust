//
use crate::genco::context::FileContext;
use super::{functions::Function, render_docs, Protocol};

//
use genco::prelude::*;

//
use eyre::Result;



/// A lockstep protocol's client: `<Proto>Client`, wrapping the runtime's
/// `Client`, with a method per function.
pub fn render_client(fcx: &FileContext, protocol: &Protocol) -> Result<rust::Tokens> {
    let name = format!("{}Client", protocol.name);
    let result = fcx.mark("Result");
    let runtime_error = fcx.mark("RuntimeError");
    let transport = fcx.mark("Transport");
    let client = fcx.mark("Client");
    let ok = fcx.mark("Ok");

    let client_ty = match protocol.explicit_framing() {
        true => quote!($(&client)<T, W, $(fcx.encoding_type(&protocol.framing))>),
        false => quote!($(&client)<T, W>),
    };
    let bind_docs = match protocol.no_handshake {
        true => "Bind to the provider. No handshake runs (`@handshake = \"none\"`).",
        false => "Bind + run the connection handshake against the provider.",
    };

    let handshake = match (protocol.no_handshake, &protocol.custom_handshake) {
        (true, _) => Some(fcx.mark("NoHandshake")),
        (false, Some(handshake)) => Some(fcx.encoding_type(handshake)),
        (false, None) => None,
    };
    let framing = protocol.explicit_framing().then(|| quote!(let framing = $(fcx.encoding_type(&protocol.framing));));
    let connect = match (handshake, protocol.explicit_framing()) {
        (Some(handshake), explicit) => {
            let framing = match explicit {
                true => quote!(framing),
                false => fcx.encoding_type(&protocol.framing),
            };
            quote!($(&ok)(Self($(&client)::connect_with(transport, format, $framing, &mut $handshake, IR_HASH)?)))
        },
        (None, true) => quote!($(&ok)(Self($(&client)::connect_with_framing(transport, format, framing, IR_HASH)?))),
        (None, false) => quote!($(&ok)(Self($(&client)::connect(transport, format, IR_HASH)?))),
    };

    let methods = protocol.functions.iter().map(|f| render_method(fcx, f));
    let (format, format_name) = protocol.format(fcx)?;

    Ok(quote! {
        $(&protocol.unverified)
        pub struct $(&name)<T, W>(pub $(&client_ty));

        impl<T: $(&transport), W: $(fcx.mark("WireFormat"))> $(&name)<T, W> {
            pub fn new(client: $(&client_ty)) -> Self {
                Self(client)
            }

            $(render_docs(Some(bind_docs)))
            $(render_docs(Some("[`connect`](Self::connect), encoding with `format`.")))
            pub fn connect_with_format(transport: T, format: W) -> $(&result)<Self, $(&runtime_error)> {
                $framing
                $connect
            }
            $(for method in methods => $['\n']$method)
        }

        impl<T: $(&transport)> $(&name)<T, $(&format)> {
            $(render_docs(Some(bind_docs)))
            $(render_docs(Some(&format!("Encodes with `{format_name}`."))))
            pub fn connect(transport: T) -> $(&result)<Self, $(&runtime_error)> {
                Self::connect_with_format(transport, $(&format)::default())
            }
        }
    })
}


/// A client's method for `f`: send the call, and decode what answers it.
fn render_method(fcx: &FileContext, f: &Function) -> rust::Tokens {
    let result = fcx.mark("Result");
    let runtime_error = fcx.mark("RuntimeError");
    let call_error = fcx.mark("CallError");
    let envelope = fcx.mark("Envelope");
    let err = fcx.mark("Err");

    let params = match &f.params_ty {
        Some(ty) => quote!(&$ty { $(for arg in &f.args join (, ) => $(&arg.ident)) }),
        None => quote!(&()),
    };
    // Both addresses: the framing picks (position for datagram, name for a
    // framing that names calls, wire number for one that numbers them).
    let address = quote!($(fcx.mark("Call"))::new($(f.call.to_string()), $(quoted(&f.method))));

    if f.one_way {
        // Fire-and-forget: no reply, so no `CallError<E>`.
        return quote! {
            pub fn $(&f.ident)(&mut self$(f.sig_args())) -> $(&result)<(), $(&runtime_error)> {
                self.0.notify($address, $params)
            }
        };
    }

    let call = match f.timeout_ms {
        Some(ms) => quote!(self.0.call_with_timeout($address, $params, core::time::Duration::from_millis($(ms.to_string())))),
        None => quote!(self.0.call($address, $params)),
    };
    let errors = f.throws.iter().map(|(ordinal, error)| quote! {
        $(&envelope)::Err { id: $(format!("{ordinal}u16")), body } => {
            let e: $error = fmt.decode(body)?;
            $(&err)($(&call_error)::App($(&f.err_ty)::$error(e)))
        }
    });

    quote! {
        pub fn $(&f.ident)(&mut self$(f.sig_args())) -> $(&result)<$(&f.ret), $(&call_error)<$(&f.err_ty)>> {
            let (reply, fmt) = $call?;
            match reply {
                $(&envelope)::Ok(payload) => fmt.decode(payload)$(f.unwrap_return()).map_err($(&call_error)::Runtime),
                $(for error in errors => $error$['\r'])
                $(&envelope)::Err { id, .. } => $(&err)($(&call_error)::Runtime($(&runtime_error)::Remote { id })),
                $(&envelope)::Fault => $(&err)($(&call_error)::Runtime($(&runtime_error)::Provider)),
            }
        }
    }
}
