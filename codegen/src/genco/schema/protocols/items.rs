//! The declarations every protocol gets, however it's served.
//!
//! For each function: a params struct holding its arguments, a wrapper when
//! its return has bounds to check, and an error enum (or an `Infallible`
//! alias when it throws nothing). For the protocol: a union of those errors,
//! the trait a provider implements, and the table of its calls by position
//! and name.

//
use crate::genco::{context::FileContext, ident::serde_rename, schema::render_docs, validation};
use super::Protocol;

//
use comline_codegen::naming::screaming_snake;

//
use eyre::Result;
use genco::prelude::*;



/// A params struct per function that takes arguments, each with the checks
/// its arguments carry.
pub fn render_params_structs(fcx: &FileContext, protocol: &Protocol) -> Result<rust::Tokens> {
    let mut tokens = rust::Tokens::new();

    for f in &protocol.functions {
        let Some(ty) = &f.params_ty else { continue };
        let lifetime = if f.params_borrows { "<'a>" } else { "" };

        let mut fields = rust::Tokens::new();
        for arg in &f.args {
            if arg.borrows {
                quote_in!(fields => #[serde(borrow)]);
                fields.push();
            }
            for attribute in [arg.bounds.clone(), serde_rename(&arg.name)] {
                if !attribute.is_empty() {
                    fields.append(attribute);
                    fields.push();
                }
            }
            quote_in!(fields => pub $(&arg.ident): $(&arg.field_ty),);
            fields.push();
        }

        quote_in! { tokens =>
            #[doc(hidden)]
            #[derive(Debug, Clone, $(fcx.mark("Serialize")), $(fcx.mark("Deserialize")))]
            pub struct $ty$lifetime {
                $fields
            }
        }
        tokens.line();

        let validate_impl = validation::render_validate_impl(fcx, ty, lifetime, &f.members)?;
        if !validate_impl.is_empty() {
            tokens.append(validate_impl);
            tokens.line();
        }
    }

    Ok(tokens)
}


/// A transparent wrapper per function whose return has bounds or holds a byte
/// array, for the attribute its value goes through.
pub fn render_return_wrappers(fcx: &FileContext, protocol: &Protocol) -> rust::Tokens {
    let mut tokens = rust::Tokens::new();

    for f in &protocol.functions {
        let Some((wrapper, attribute)) = &f.ret_bounds else { continue };
        quote_in! { tokens =>
            $(render_docs(Some(&format!(
                "What [`{}`]'s `{}` returns, as it's checked and encoded on the wire.", protocol.name, f.method
            ))))
            #[doc(hidden)]
            #[derive(Debug, $(fcx.mark("Serialize")), $(fcx.mark("Deserialize")))]
            #[serde(transparent)]
            pub struct $wrapper(
                $(attribute.clone())
                pub $(&f.ret),
            );
        }
        tokens.line();
    }

    tokens
}


/// One error type per request/response function (a one-way function has no
/// error channel), and the protocol's union of every `!`, which each
/// function's converts into.
pub fn render_error_types(protocol: &Protocol) -> rust::Tokens {
    let mut tokens = rust::Tokens::new();

    for f in protocol.functions.iter().filter(|f| !f.one_way) {
        tokens.append(render_error_type(&f.err_ty, &f.throws));
        tokens.line();
    }

    // The union, additive, for one broad handler.
    let mut union: Vec<(u16, String)> = protocol.functions.iter().flat_map(|f| f.throws.clone()).collect();
    union.sort_by_key(|(ordinal, _)| *ordinal);
    union.dedup_by_key(|(ordinal, _)| *ordinal);
    let union_ty = format!("{}Error", protocol.name);
    tokens.append(render_error_type(&union_ty, &union));
    tokens.line();

    for f in protocol.functions.iter().filter(|f| !f.throws.is_empty()) {
        quote_in! { tokens =>
            impl From<$(&f.err_ty)> for $(&union_ty) {
                fn from(e: $(&f.err_ty)) -> Self {
                    match e {
                        $(for (_, error) in &f.throws => $(&f.err_ty)::$error(x) => $(&union_ty)::$error(x),$['\r'])
                    }
                }
            }
        }
        tokens.line();
    }

    tokens
}


/// An enum of the errors `throws`, or `Infallible` for none.
fn render_error_type(name: &str, throws: &[(u16, String)]) -> rust::Tokens {
    if throws.is_empty() {
        return quote!(pub type $name = ::core::convert::Infallible;);
    }

    quote! {
        #[derive(Debug, Clone, PartialEq)]
        pub enum $name {
            $(for (_, error) in throws => $error($error),$['\r'])
        }

        impl core::fmt::Display for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                match self {
                    $(for (_, error) in throws => $name::$error(e) => e.fmt(f),$['\r'])
                }
            }
        }

        impl core::error::Error for $name {}
    }
}


/// The trait a provider implements. On a connection, every handler is given
/// the peer that called it, to call it back.
pub fn render_trait(fcx: &FileContext, protocol: &Protocol) -> rust::Tokens {
    let peer = match (protocol.connection, protocol.asynchronous) {
        (true, true) => quote!(, peer: &impl $(fcx.mark("AsyncPeer"))),
        (true, false) => quote!(, peer: &mut impl $(fcx.mark("Peer"))),
        _ => quote!(),
    };

    let methods = protocol.functions.iter().map(|f| {
        let ident = &f.ident;
        let args = quote!($(&peer)$(f.sig_args()));
        let fault = quote!($(fcx.mark("Result"))<$(&f.ret), $(fcx.mark("Fault"))<$(&f.err_ty)>>);

        if protocol.asynchronous {
            // Written out rather than `async fn` so the future is `Send`;
            // an implementation can still be an `async fn`.
            let output = if f.one_way { quote!(()) } else { fault };
            quote!(fn $ident(&self$args) -> impl ::core::future::Future<Output = $output> + Send;)
        } else if f.one_way {
            quote!(fn $ident(&self$args);)
        } else {
            // `Fault<E>` rather than a bare `E`: an implementation can fail
            // in ways its schema never described. `E` may be uninhabited
            // while `Fault<E>` is not.
            quote!(fn $ident(&self$args) -> $fault;)
        }
    });

    // Its handlers run inside the connection's future, which any executor
    // may move between threads.
    let bounds = protocol.asynchronous.then(|| quote!(: Send + Sync + 'static));

    quote! {
        pub trait $(&protocol.ident)$bounds {
            $(for method in methods => $method$['\r'])
        }
    }
}


/// The names a call resolves against, in the functions' order.
pub fn render_calls(protocol: &Protocol) -> rust::Tokens {
    quote! {
        #[doc(hidden)]
        pub const $(calls_const(protocol.name)): &[&str] = &[$(for f in &protocol.functions join (, ) => $(quoted(&f.method)))];
    }
}


/// The call table's name: `MAIL_CALLS`.
pub fn calls_const(proto: &str) -> String {
    format!("{}_CALLS", screaming_snake(proto))
}
