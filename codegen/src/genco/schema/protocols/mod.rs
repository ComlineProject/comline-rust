//! A schema `protocol`: what every protocol declares ([`items`]), and how it's
//! served and called: lockstep, by a dispatcher a `Server` runs and a
//! `Client` ([`dispatcher`], [`client`]), or on a connection.

//
pub mod dispatcher;
pub mod client;
pub mod functions;
pub mod items;

//
use crate::genco::{context::FileContext, encodings::Encoding, schema::render_docs};
use crate::ident::ident;
use functions::Function;

//
use comline_codegen::connections;
use comline_core::schema::idl::annotations::IMPLICIT_HANDSHAKE;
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

    pub framing: Encoding<'r>,
    /// Handlers take the peer, the dispatcher is provided on a
    /// `Connection`, and a sender calls through any `Peer`.
    pub connection: bool,
    /// An async trait, provided on an `AsyncConnection`: only a connection
    /// protocol has an async form.
    pub asynchronous: bool,
    /// `@handshake = "none"`: nothing checks the peer.
    pub no_handshake: bool,
    /// A handshake neither `comline@1` nor `none`, run by its mapped type.
    pub custom_handshake: Option<Encoding<'r>>,

    /// What an `@unverified` protocol gives up, for its dispatcher's and
    /// client's docs.
    pub unverified: rust::Tokens,
}

impl<'c, 'r> Protocol<'c, 'r> {
    pub fn of(fcx: &FileContext<'c, 'r>, item: &'c unit_items::Protocol) -> Result<Self> {
        let ctx = fcx.ctx;
        let req = ctx.req;
        let parameters = &item.parameters;

        let connection = connections::on_connection_among(&req.schemas, req.packages(), &req.encodings, parameters);
        let handshake = ctx.handshake_of(parameters);

        Ok(Self {
            name: &item.name,
            ident: ident(&item.name),
            functions: Function::all_of(fcx, &item.name, parameters, &item.functions)?,
            framing: ctx.framing_of(parameters),
            connection,
            asynchronous: connection && req.async_api,
            no_handshake: handshake.is_none(),
            custom_handshake: handshake.filter(|h| h.name != IMPLICIT_HANDSHAKE),
            unverified: render_unverified_docs(parameters),
        })
    }

    /// Whether the framing is passed explicitly: anything but core's
    /// default, which the runtime's types default to.
    pub fn explicit_framing(&self) -> bool {
        !self.framing.is_default_framing()
    }

    /// What its helpers encode with: a format writing its framing's grammar
    /// (JSON for jsonrpc), else the package's `Format`. With the name docs
    /// say it by.
    pub fn format(&self, fcx: &FileContext<'_, 'r>) -> Result<(rust::Tokens, &'r str)> {
        if self.framing.grammar().is_none() {
            return Ok((quote!(Format), "Format"));
        }
        let format = fcx.ctx.format_for(self.framing.clone())?;
        Ok((fcx.encoding_type(&format), format.type_name()))
    }
}


/// A protocol, as its items and its dispatcher and client.
pub fn render_protocol(fcx: &FileContext, item: &unit_items::Protocol) -> Result<rust::Tokens> {
    let protocol = Protocol::of(fcx, item)?;
    if protocol.connection {
        todo!("protocol `{}` is on a connection, which isn't ported yet", item.name)
    }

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
    tokens.append(dispatcher::render_lockstep_dispatcher(fcx, &protocol)?);
    tokens.line();
    tokens.append(client::render_client(fcx, &protocol)?);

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
