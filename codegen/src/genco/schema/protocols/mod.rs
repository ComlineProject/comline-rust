//! A schema's `protocol`, rendered into its schema file.
//!
//! Every protocol gets the same declarations, whatever it runs on
//! ([`items`]): its params structs, return wrappers, error types, the trait a
//! provider implements, and its call table. What's added next depends on how
//! the protocol is reached:
//!
//! - A **lockstep** protocol, one not on the package's connection, gets a
//!   dispatcher that a runtime `Server` runs, and a `Client` that calls it.
//! - A protocol **on the connection** gets a dispatcher that the package
//!   module registers, and a `Sender` that calls it through the connection.
//!   An async package gets the async versions of both.
//!
//! [`Protocol`] holds what's decided about a protocol once (its envelope, its
//! handshake, whether it's on the connection or async), so the dispatcher,
//! the client and the file's constants all read the same answers.

//
pub mod dispatcher;
pub mod client;
pub mod functions;
pub mod items;

//
use crate::genco::{context::FileContext, encodings::Encoding, package::Package, schema::render_docs};
use crate::ident::ident;
use functions::Function;

//
use comline_codegen::{connections, facts};
use comline_core::schema::ir::frozen::unit::{FrozenUnit, Guarantee};
use comline_core::schema::ir::frozen::unit_items;
use comline_core::schema::ir::unverified;

//
use eyre::Result;
use genco::prelude::*;



/// What a protocol is, decided once, before any of it is rendered.
pub struct Protocol<'c, 'r> {
    /// The schema's name, which every derived name starts with.
    pub name: &'c str,
    /// The trait's name: the one place the bare name is an identifier.
    pub ident: String,
    pub functions: Vec<Function<'c>>,

    pub envelope: Encoding<'r>,
    /// The format it encodes with when its envelope writes a grammar of its
    /// own (JSON for jsonrpc); `None` for the package's `Format`.
    pub own_format: Option<Encoding<'r>>,
    /// Handlers take the peer, the dispatcher is provided on a
    /// `Connection`, and a sender calls through any `Peer`.
    pub connection: bool,
    /// An async trait, provided on an `AsyncConnection`: only a connection
    /// protocol has an async form.
    pub asynchronous: bool,
    /// `@handshake = "none"`: nothing checks the peer.
    pub no_handshake: bool,
    /// A handshake other than the one the runtime's constructors run, and not `none`: run by its mapped type.
    pub custom_handshake: Option<Encoding<'r>>,

    /// What an `@unverified` protocol gives up, for its dispatcher's and
    /// client's docs.
    pub unverified: rust::Tokens,

    /// On a connection: the number its frames carry.
    pub number: u16,
    /// The envelope calls by number, so its dispatcher matches numbers.
    pub by_id: bool,
    /// When the handshake compares schemas per protocol, what each
    /// function's call is checked by before it's sent: its wire number. By
    /// the functions' order.
    pub checks: Vec<Option<u16>>,
    /// The package's `Services` provides it, so its dispatcher is what a
    /// reader needn't see: it stays `pub`, for providing it by hand.
    pub covered: bool,
    /// How its dispatcher's doc says to open the connection it's provided on.
    pub open: String,
}

impl<'c, 'r> Protocol<'c, 'r> {
    pub fn of(fcx: &FileContext<'c, 'r>, item: &'c unit_items::Protocol) -> Result<Self> {
        let ctx = fcx.ctx;
        // Every connection it's on: the package's, or its sets'. In sets it
        // runs on their wire, not the package's, and what's generated for it
        // here is the same for each: its calls carry the numbers it has in the
        // package, whichever connection they're on.
        let on: Vec<&Package> = ctx.connections.iter().filter(|c| c.covers(fcx.namespace, &item.name)).collect();
        let in_set = on.iter().find(|c| c.set.is_some());
        let (req, parameters) = in_set
            .and_then(|c| Some((&*c.request, &c.protocol(fcx.namespace, &item.name)?.parameters)))
            .unwrap_or((ctx.req, &item.parameters));

        let connection = connections::on_connection_among(&req.schemas, req.packages(), &req.wire, parameters);
        let opening = ctx.opening(parameters)?;
        let handshake = opening.handshake.map(Encoding::from);
        let mut functions = Function::all_of(fcx, &item.name, parameters, &item.functions)?;

        // On a connection: the number its frames carry, and each call's.
        let addressing = match connection {
            true => Some(facts::addressing_in(req, fcx.namespace, &item.name, parameters, &item.functions)?),
            false => None,
        };
        if let Some(addressing) = &addressing {
            for (f, call) in functions.iter_mut().zip(&addressing.calls) {
                f.call = *call;
            }
        }
        let checks = (0..functions.len())
            .map(|i| addressing.as_ref().and_then(|a| a.checks.as_ref()).map(|checks| checks[i]))
            .collect();

        let covered = connection && !on.is_empty();

        let mut protocol = Self {
            name: &item.name,
            ident: ident(&item.name),
            functions,
            envelope: opening.envelope.into(),
            own_format: opening.grammar.as_ref().map(|_| opening.format.into()),
            connection,
            asynchronous: connection && req.async_api,
            no_handshake: handshake.is_none(),
            custom_handshake: handshake.filter(|h| !h.is_runtime_default_handshake()),
            unverified: render_unverified_docs(parameters),
            number: addressing.as_ref().map_or(0, |a| a.protocol),
            by_id: addressing.as_ref().is_some_and(|a| a.by_id),
            checks,
            covered,
            open: String::new(),
        };
        // A handshake that compares schemas per protocol is built from the
        // package's facts, which only the package's module has.
        protocol.open = match handshake.filter(|_| opening.per_protocol) {
            Some(handshake) => format!(
                "{} `accept` / `serve` / `connect`, which run `{}` with this package's facts",
                match in_set {
                    Some(_) => on.iter().map(|c| format!("`{}`'s", c.path)).collect::<Vec<_>>().join(" or "),
                    None => "the package's".to_string(),
                },
                handshake.name
            ),
            None => protocol.open_docs(fcx, parameters),
        };

        Ok(protocol)
    }

    /// How to open the connection its dispatcher is provided on, as a doc
    /// says it: the side that provides it accepts, or for a protocol the
    /// client provides, dials.
    fn open_docs(&self, fcx: &FileContext, parameters: &[FrozenUnit]) -> String {
        let conn = match self.asynchronous {
            true => fcx.mark_text("AsyncConnection"),
            false => fcx.mark_text("Connection"),
        };
        let envelope = self.envelope.path();

        let open = match (self.explicit_envelope(), self.no_handshake, self.asynchronous, &self.custom_handshake) {
            (_, false, _, Some(handshake)) => format!(
                "`{conn}::accept_with(transport, format, {envelope}, &mut {}, CONNECTION_IR_HASH)`",
                handshake.path()
            ),
            (_, true, false, _) => format!("`{conn}::accept_with` and `NoHandshake` (`@handshake = \"none\"`)"),
            (_, true, true, _) => format!("`{conn}::new_unverified` (`@handshake = \"none\"`)"),
            (false, false, _, None) => format!("`{conn}::accept(transport, format, CONNECTION_IR_HASH)`"),
            (true, false, false, None) => format!(
                "`{conn}::accept_with(transport, format, {envelope}, &mut Handshake1, CONNECTION_IR_HASH)`"
            ),
            (true, false, true, None) => format!("`{conn}::handshake(transport, format, {envelope}, CONNECTION_IR_HASH)`"),
        };
        let open = match connections::Provider::of(parameters) {
            connections::Provider::Client => open.replace("::accept", "::connect"),
            _ => open,
        };

        format!("{open}, or let the package's `serve` / `connect` do it")
    }

    /// When the handshake compares schemas per protocol: the check the
    /// `i`th function's call runs before it's sent, through `peer`. With
    /// connection sets, one per set: `peer` may be on any of their connections,
    /// also one the protocol isn't in, and each checks its own only.
    pub fn check(&self, fcx: &FileContext, i: usize, peer: &str) -> Option<rust::Tokens> {
        let function = self.checks[i]?;
        let helper = match self.asynchronous {
            true => "check_call_async",
            false => "check_call",
        };
        let checks = fcx.ctx.connections.iter().map(|c| quote! {
            $(format!("{}::{helper}", c.path))($peer, Self::PROTOCOL, $(function.to_string()))?;
        });
        Some(quote!($(for check in checks join ($['\r']) => $check)))
    }

    /// Whether the envelope is passed explicitly: anything but the envelope
    /// the runtime's types default to on this kind of protocol.
    pub fn explicit_envelope(&self) -> bool {
        !self.envelope.is_runtime_default_envelope(self.connection)
    }

    /// What its helpers encode with: a format writing its envelope's grammar
    /// (JSON for jsonrpc), else the package's `Format`. With the name docs
    /// say it by.
    pub fn format(&self, fcx: &FileContext<'_, 'r>) -> (rust::Tokens, &'r str) {
        match &self.own_format {
            Some(format) => (fcx.encoding_type(format), format.type_name()),
            None => (quote!(Format), "Format"),
        }
    }
}


/// A protocol, as its items and its dispatcher and client.
pub fn render_protocol(fcx: &FileContext, item: &unit_items::Protocol) -> Result<rust::Tokens> {
    let protocol = Protocol::of(fcx, item)?;

    let mut tokens = rust::Tokens::new();
    for part in [
        items::render_params_structs(fcx, &protocol)?,
        items::render_return_wrappers(fcx, &protocol),
        items::render_error_types(&protocol),
    ] {
        tokens.append(part);
    }
    tokens.append(items::render_trait(fcx, &protocol));
    tokens.line();
    tokens.append(items::render_calls(&protocol));
    tokens.line();
    match (protocol.connection, protocol.asynchronous) {
        (false, _) => {
            tokens.append(dispatcher::render_lockstep_dispatcher(fcx, &protocol)?);
            tokens.line();
            tokens.append(client::render_client(fcx, &protocol)?);
        },
        (true, false) => {
            tokens.append(dispatcher::render_dispatcher(fcx, &protocol));
            tokens.line();
            tokens.append(client::render_sender(fcx, &protocol));
        },
        (true, true) => {
            tokens.append(dispatcher::render_async_dispatcher(fcx, &protocol));
            tokens.line();
            tokens.append(client::render_async_sender(fcx, &protocol));
        },
    }

    Ok(tokens)
}


/// Doc lines naming what an `@unverified` protocol gives up, and why. Empty
/// for a protocol that gives nothing up.
///
/// The reasons are the ones the protocol was frozen with
/// ([`unverified::frozen_reasons`]); nothing is recomputed from the
/// encodings.
fn render_unverified_docs(parameters: &[FrozenUnit]) -> rust::Tokens {
    let set = unverified::frozen_set(parameters);
    if set.is_empty() {
        return quote!();
    }

    let mut docs = vec![format!("**Unverified:** gives up {}.", unverified::describe(set))];
    // One reason for everything given up reads once; a keyed one, per
    // guarantee that says something different.
    let mut groups: Vec<(Vec<Guarantee>, String)> = vec![];
    for (guarantee, reason) in unverified::frozen_reasons(parameters) {
        let Some(reason) = reason else { continue };
        match groups.iter_mut().find(|(_, r)| *r == reason) {
            Some((guarantees, _)) => guarantees.push(guarantee),
            None => groups.push((vec![guarantee], reason)),
        }
    }
    let several = groups.len() > 1 || groups.iter().any(|(guarantees, _)| guarantees.len() < set.len());
    for (guarantees, reason) in groups {
        docs.push(match several {
            true => format!("Reason given for {}: {reason}", unverified::describe(&guarantees)),
            false => format!("Reason given: {reason}"),
        });
    }

    render_docs(Some(&docs.join("\n")))
}
