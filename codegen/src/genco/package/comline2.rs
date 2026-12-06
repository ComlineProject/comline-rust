//! What the package module adds when its connection uses the `comline@2`
//! handshake.
//!
//! In that handshake, each end sends a Hello message describing itself and
//! the protocols it wants to use. This module generates:
//!
//! - `HEADER`, the part of the Hello that is always the same: the package's
//!   id and version, and the connection's encodings.
//! - One `P_<PROTOCOL>` constant per protocol, describing that protocol in
//!   the Hello.
//! - `handshake()`, which builds the Hello from `HEADER` and the protocols
//!   this end provides and calls.
//! - `Negotiation` and `Unavailable`, which record on the connection what the
//!   handshake agreed and the last call it blocked, plus `negotiated()`,
//!   `warnings()` and `unavailable()` to read them back.
//! - `check_call()` (`check_call_async()` for async), which every sender runs
//!   before a call to make sure the handshake allows it.

//
use super::{c2, display_path, entry_const, runtime_error, Package, Shape};
use crate::genco::schema::render_docs;

//
use comline_codegen::facts;
use comline_codegen::naming::pascal;
use comline_codegen::GenerateRequest;

//
use eyre::Result;
use genco::prelude::*;



pub fn render_items(req: &GenerateRequest, package: &Package, shape: &Shape) -> Result<rust::Tokens> {
    let parts = facts::hello_parts(req, &package.connection)?;
    let params = facts::Comline2Params::of(&package.connection.handshake_value);
    let facts = req.facts.as_ref().expect("hello_parts() had facts");

    let hash = |bytes: &[u8; 16]| -> rust::Tokens {
        let bytes = bytes.iter().map(|b| format!("{b:#04x}"));
        quote!($(c2("Hash128"))([$(for b in bytes join (, ) => $b)]))
    };
    let release = |(major, minor, patch): (u32, u32, u32)| -> rust::Tokens {
        quote!($(c2("Release"))::new($(major.to_string()), $(minor.to_string()), $(patch.to_string())))
    };

    let encodings = parts.encodings.iter().map(|encoding| {
        let kind = match encoding.kind {
            0 => "Format",
            1 => "Framing",
            _ => "Handshake",
        };
        quote!($(c2("Encoding")) { kind: $(c2("EncodingKind"))::$kind, param_hash: $(hash(&encoding.hash)) },)
    });

    let entries = parts.protocols.iter().map(|p| {
        let functions = p.functions.iter().map(|(f, n)| format!("`{f}` {n}")).collect::<Vec<_>>().join(", ");
        let numbers = p.function_numbers().iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
        quote! {
            $(render_docs(Some(&format!(
                "`{}`, line {}, wire number {}: {functions}", display_path(&p.namespace, &p.name), p.line, p.number
            ))))
            #[doc(hidden)]
            pub const $(entry_const(&p.namespace, &p.name)): $(c2("ProtocolEntry"))<'static> = $(c2("ProtocolEntry")) {
                number: $(p.number.to_string()),
                line: $(release(p.release)),
                shape_hash: $(hash(&p.shape_hash)),
                functions: &[$numbers],
            };
        }
    });

    let paths = parts
        .protocols
        .iter()
        .map(|p| format!("({}, {:?})", p.number, display_path(&p.namespace, &p.name)))
        .collect::<Vec<_>>()
        .join(", ");

    let (peer, reach) = match shape.asynchronous {
        true => (shape.peer(), quote!(&P)),
        false => (shape.peer(), quote!(&mut P)),
    };
    let check = if shape.asynchronous { "check_call_async" } else { "check_call" };
    let extensions = match shape.asynchronous {
        true => quote!(let mut extensions = peer.extensions();),
        false => quote!(let extensions = peer.extensions();),
    };
    let reason = rust::import("comline_runtime::contract", "Reason");

    Ok(quote! {
        $(render_docs(Some(&format!(
            "What this end's `comline@2` Hello holds whichever protocols it lists: version {} of\n\
             package `{}`, as its history records it, and the connection's encodings.\n\
             [`handshake`] adds the protocols this end provides and calls, one `P_` entry each.",
            facts.version, facts.id.as_deref().unwrap_or_default()
        ))))
        #[doc(hidden)]
        pub const HEADER: $(c2("HelloHeader"))<'static> = $(c2("HelloHeader")) {
            exchange: $(c2("Exchange"))::$(pascal(&parts.exchange)),
            package_id: $(hash(&parts.package)),
            version: $(release(parts.version)),
            pre: $(quoted(&parts.pre)),
            encodings: &[
                $(for encoding in encodings => $encoding$['\r'])
            ],
        };

        $(for entry in entries => $entry$['\n'])
        $(render_docs(Some(&format!(
            "The `comline@2` handshake, with the parameters the package states:\n\
             `scope = {}`, `newer_consumer = {}`, `same_version_differs = {}`, `exchange = {}`.\n\
             Its Hello lists the protocols `provided` and `called` and no others: the\n\
             peer refuses a listed protocol it doesn't have, and a protocol left out is\n\
             neither provided nor called on the connection.",
            params.scope, params.newer_consumer, params.same_version_differs, params.exchange
        ))))
        #[doc(hidden)]
        pub fn handshake(provided: &[$(c2("ProtocolEntry"))<'_>], called: &[$(c2("ProtocolEntry"))<'_>]) -> $(rust::import("comline_runtime::handshake::comline2", "Comline2Handshake")) {
            let params = $(c2("Params")) {
                scope: $(c2("Scope"))::$(pascal(&params.scope)),
                newer_consumer: $(c2("NewerConsumer"))::$(pascal(&params.newer_consumer)),
                same_version_differs: $(c2("SameVersionDiffers"))::$(pascal(&params.same_version_differs)),
                exchange: $(c2("Exchange"))::$(pascal(&params.exchange)),
            };
            $(c2("Comline2Handshake"))::new(params, $(c2("Hello"))::build(&HEADER, provided, called))
        }

        $(render_docs(Some("The package's protocols on the connection, by wire number.")))
        const PROTOCOLS: &[(u16, &str)] = &[$paths];

        fn protocol_path(number: u16) -> &'static str {
            PROTOCOLS.iter().find(|(n, _)| *n == number).map_or("?", |(_, path)| path)
        }

        $(render_docs(Some("What the `comline@2` handshake agreed, which `accept` / `connect` keep in\nthe connection's extensions.")))
        #[derive(Debug, Clone)]
        pub struct Negotiation {
            pub negotiated: $(rust::import("comline_runtime::handshake::comline2", "Negotiated")),
            $(render_docs(Some("The last call that wasn't made because the peer can't take it.")))
            pub unavailable: Option<Unavailable>,
        }

        $(render_docs(Some(
            "A call that wasn't sent because the peer can't take it: which, and why.\n\
             The call itself fails with `RuntimeError::Unavailable`, which carries no\n\
             detail; [`unavailable`] gives this."
        )))
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Unavailable {
            $(render_docs(Some("`namespace::Protocol`.")))
            pub protocol: &'static str,
            pub function: &'static str,
            $(render_docs(Some(
                "Why the peer refused the protocol, or `None` when the peer lacks the\nfunction (`newer_consumer = degrade`)."
            )))
            pub refused: Option<$(&reason)>,
        }

        impl ::core::fmt::Display for Unavailable {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                match self.refused {
                    Some(reason) => write!(f, "`{}.{}` wasn't called: the connection refused protocol `{}` ({reason})", self.protocol, self.function, self.protocol),
                    None => write!(f, "`{}.{}` wasn't called: the peer lacks it", self.protocol, self.function),
                }
            }
        }

        impl ::core::error::Error for Unavailable {}

        $(render_docs(Some("What the connection's `comline@2` handshake agreed, if `accept` / `connect`\nopened it.")))
        pub fn negotiated<P: $(&peer)>(peer: $(&reach)) -> Option<$(rust::import("comline_runtime::handshake::comline2", "Negotiated"))> {
            let extensions = peer.extensions();
            extensions.get::<Negotiation>().map(|n| n.negotiated.clone())
        }

        $(render_docs(Some(
            "The protocols that connected although their wire shape differs from the\n\
             peer's at the same version (`same_version_differs = warn`), by path."
        )))
        pub fn warnings<P: $(&peer)>(peer: $(&reach)) -> Vec<&'static str> {
            let extensions = peer.extensions();
            match extensions.get::<Negotiation>() {
                Some(n) => n.negotiated.warnings.iter().map(|p| protocol_path(*p)).collect(),
                None => Vec::new(),
            }
        }

        $(render_docs(Some("The last call on this connection that failed with `Unavailable`: which\nfunction, and why.")))
        pub fn unavailable<P: $(&peer)>(peer: $(&reach)) -> Option<Unavailable> {
            let extensions = peer.extensions();
            extensions.get::<Negotiation>().and_then(|n| n.unavailable)
        }

        $(render_docs(Some(
            "Whether `function` of `protocol` may be called: what each sender runs\n\
             before it writes a request. A connection opened some other way than\n\
             `accept` / `connect` has nothing to check against, and every call goes."
        )))
        #[doc(hidden)]
        pub fn $check<P: $(&peer)>(peer: $(&reach), protocol: u16, function: u16, path: &'static str, name: &'static str) -> Result<(), $(runtime_error())> {
            $extensions
            let Some(n) = extensions.get_mut::<Negotiation>() else {
                return Ok(());
            };
            let error = match n.negotiated.check_call(protocol, function) {
                Ok(()) => return Ok(()),
                Err(error) => error,
            };
            let refused = n.negotiated.protocols.iter().find(|p| p.number == protocol).and_then(|p| match p.state {
                comline_runtime::handshake::comline2::ProtocolState::Refused { reason } => Some(reason),
                _ => None,
            });
            $(format!("// A protocol this end doesn't have isn't refused by the peer: it's unknown."))
            let refused = refused.or_else(|| (!n.negotiated.protocols.iter().any(|p| p.number == protocol)).then_some($(&reason)::UnknownProtocol));
            n.unavailable = Some(Unavailable { protocol: path, function: name, refused });
            Err(error)
        }
    })
}
