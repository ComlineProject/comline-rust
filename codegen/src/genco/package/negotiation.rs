//! What the package module adds when its connection's handshake compares
//! schemas per protocol (`schema_comparison = per_protocol` in the
//! handshake's profile, as for `comline.handshake@2`).
//!
//! With such a handshake, each end tells the peer about its package and lists
//! the protocols it provides and calls. The connection then carries only the
//! protocols both ends accept. This module generates:
//!
//! - `Negotiation`, which records on the connection what the handshake agreed,
//!   plus `negotiated()` and `warnings()` to read it back
//!   ([`render_outcome`]).
//!
//! The rest is what only generated code uses ([`render_internals`]):
//!
//! - `handshake()`, which builds the handshake from the constants below and
//!   the protocols this end provides and calls. It names no particular
//!   handshake: the type is the package's `Handshake`, as the handshake's
//!   mapping gives it, and its parameters are passed as the package writes
//!   them.
//! - `PACKAGE`, what this end says about its package: its id and version,
//!   and the connection's wire entries.
//! - One `P_<PROTOCOL>` constant per protocol, describing that protocol.
//! - `check_call()` (`check_call_async()` for async), which every sender runs
//!   before a call to make sure the handshake allows it.

//
use super::{display_path, entry_const, per_protocol, runtime_error, Package, Shape};
use crate::genco::schema::render_docs;

//
use comline_codegen::facts;
use comline_codegen::GenerateRequest;

//
use eyre::Result;
use genco::prelude::*;



/// What the handshake agreed, for a user to read: `Negotiation`,
/// `negotiated()` and `warnings()`.
pub fn render_outcome(package: &Package, shape: &Shape) -> rust::Tokens {
    let name = &package.connection.handshake;
    let peer = shape.peer();
    let reach = match shape.asynchronous {
        true => quote!(&P),
        false => quote!(&mut P),
    };
    let negotiated = per_protocol("Negotiated");

    quote! {
        $(render_docs(Some(&format!(
            "What the `{name}` handshake agreed, which `accept` / `connect` keep in\nthe connection's extensions."
        ))))
        #[derive(Debug, Clone)]
        pub struct Negotiation {
            pub negotiated: $(&negotiated),
        }

        $(render_docs(Some(&format!(
            "What the connection's `{name}` handshake agreed, if `accept` / `connect`\nopened it."
        ))))
        pub fn negotiated<P: $(&peer)>(peer: $(&reach)) -> Option<$(&negotiated)> {
            let extensions = peer.extensions();
            extensions.get::<Negotiation>().map(|n| n.negotiated.clone())
        }

        $(render_docs(Some(
            "The protocols that connected although the handshake found something to\n\
             warn about, by path."
        )))
        pub fn warnings<P: $(&peer)>(peer: $(&reach)) -> Vec<&'static str> {
            let extensions = peer.extensions();
            match extensions.get::<Negotiation>() {
                Some(n) => n.negotiated.warnings.iter().map(|p| protocol_path(*p)).collect(),
                None => Vec::new(),
            }
        }
    }
}


/// What only generated code uses: `handshake()`, the constants it's built
/// from, and `check_call()`.
pub fn render_internals(req: &GenerateRequest, package: &Package, shape: &Shape) -> Result<rust::Tokens> {
    let connection = &package.connection;
    let parts = facts::package_facts(req, connection)?;
    let facts = req.facts.as_ref().expect("package_facts() had facts");
    let name = &connection.handshake;

    let hash = |bytes: &[u8; 16]| -> rust::Tokens {
        let bytes = bytes.iter().map(|b| format!("{b:#04x}"));
        quote!($(per_protocol("Hash128"))([$(for b in bytes join (, ) => $b)]))
    };
    let identity = |bytes: &[u8; 4]| -> rust::Tokens {
        let bytes = bytes.iter().map(|b| format!("{b:#04x}"));
        quote!($(per_protocol("Identity"))([$(for b in bytes join (, ) => $b)]))
    };
    let release = |(major, minor, patch): (u32, u32, u32)| -> rust::Tokens {
        quote!($(per_protocol("Release"))::new($(major.to_string()), $(minor.to_string()), $(patch.to_string())))
    };

    let wire_entries = parts.wire_entries.iter().map(|entry| {
        let kind = match entry.kind {
            0 => "Format",
            1 => "Envelope",
            _ => "Handshake",
        };
        quote! {
            $(per_protocol("WireEntry")) { kind: $(per_protocol("WireKind"))::$kind, param_hash: $(hash(&entry.hash)) },
        }
    });

    let entries = parts.protocols.iter().map(|p| {
        let mut listing = p.functions.iter().map(|f| format!("`{}` {}", f.name, f.number)).collect::<Vec<_>>().join(", ");
        if !p.additions.is_empty() {
            let added = p.additions.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
            listing.push_str(&format!(".\nAdded to their calls since they were released: {added}"));
        }
        let listed = p.listed().into_iter().map(|f| {
            quote!($(per_protocol("FunctionEntry")) { number: $(f.number.to_string()), identity: $(identity(&f.identity)) })
        });
        let additions = p.additions.iter().map(|a| {
            let functions = a.functions.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
            let added = a.added.iter().map(|n| {
                quote!($(per_protocol("AddedEntry")) { number: $(n.number.to_string()), identity: $(identity(&n.identity)) })
            });
            quote! {
                $(per_protocol("AdditionEntry")) {
                    place: $(identity(&a.place)),
                    functions: &[$functions],
                    added: &[
                        $(for n in added => $n,$['\r'])
                    ],
                },
            }
        });
        let additions = match p.additions.is_empty() {
            true => quote!(&[]),
            false => quote! {
                &[
                    $(for a in additions => $a$['\r'])
                ]
            },
        };
        quote! {
            $(render_docs(Some(&format!(
                "`{}`, line {}, wire number {}: {listing}", display_path(&p.namespace, &p.name), p.line, p.number
            ))))
            #[doc(hidden)]
            pub const $(entry_const(&p.namespace, &p.name)): $(per_protocol("ProtocolEntry"))<'static> = $(per_protocol("ProtocolEntry")) {
                number: $(p.number.to_string()),
                identity: $(identity(&p.identity)),
                line: $(release(p.release)),
                shape_hash: $(hash(&p.shape_hash)),
                functions: &[
                    $(for f in listed => $f,$['\r'])
                ],
                additions: $additions,
            };
        }
    });

    let params = facts::handshake_params(connection)
        .into_iter()
        .map(|(key, value)| format!("({key:?}, {value:?})"))
        .collect::<Vec<_>>()
        .join(", ");

    let paths = parts
        .protocols
        .iter()
        .map(|p| format!("({}, {:?})", p.number, display_path(&p.namespace, &p.name)))
        .collect::<Vec<_>>()
        .join(", ");

    let peer = shape.peer();
    let reach = match shape.asynchronous {
        true => quote!(&P),
        false => quote!(&mut P),
    };
    let check = if shape.asynchronous { "check_call_async" } else { "check_call" };

    Ok(quote! {
        $(render_docs(Some(&format!(
            "The `{name}` handshake, listing the protocols `provided` and `called` and no others:\n\
             the peer refuses a listed protocol it doesn't have, and a protocol left out is\n\
             neither provided nor called on the connection."
        ))))
        #[doc(hidden)]
        pub fn handshake(provided: &[$(per_protocol("ProtocolEntry"))<'_>], called: &[$(per_protocol("ProtocolEntry"))<'_>]) -> Result<Handshake, $(runtime_error())> {
            <Handshake as $(per_protocol("PerProtocolHandshake"))>::for_protocols(HANDSHAKE_PARAMS, &PACKAGE, provided, called)
        }

        $(render_docs(Some(&format!(
            "What this end tells the peer about the package, whichever protocols it lists: version {}\n\
             of package `{}`, as its build history records it, and the connection's wire entries.\n\
             [`handshake`] adds the protocols this end provides and calls, one `P_` entry each.",
            facts.version, facts.id.as_deref().unwrap_or_default()
        ))))
        #[doc(hidden)]
        pub const PACKAGE: $(per_protocol("PackageFacts"))<'static> = $(per_protocol("PackageFacts")) {
            package_id: $(hash(&parts.package)),
            version: $(release(parts.version)),
            pre: $(quoted(&parts.pre)),
            wire: &[
                $(for entry in wire_entries => $entry$['\r'])
            ],
        };

        $(for entry in entries => $entry$['\n'])
        $(render_docs(Some(&format!("The `{name}` handshake's parameters, as the package writes them."))))
        const HANDSHAKE_PARAMS: &[(&str, &str)] = &[$params];

        $(render_docs(Some("The package's protocols on the connection, by wire number.")))
        const PROTOCOLS: &[(u16, &str)] = &[$paths];

        fn protocol_path(number: u16) -> &'static str {
            PROTOCOLS.iter().find(|(n, _)| *n == number).map_or("?", |(_, path)| path)
        }

        $(render_docs(Some(
            "Whether `function` of `protocol` may be called: what each sender runs\n\
             before it writes a request. A connection opened some other way than\n\
             `accept` / `connect` has nothing to check against, and every call goes."
        )))
        #[doc(hidden)]
        pub fn $check<P: $(&peer)>(peer: $(&reach), protocol: u16, function: u16) -> Result<(), $(runtime_error())> {
            let extensions = peer.extensions();
            let Some(n) = extensions.get::<Negotiation>() else {
                return Ok(());
            };
            n.negotiated.check_call(protocol, function)
        }
    })
}
