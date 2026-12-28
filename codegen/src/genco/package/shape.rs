//! What the package's connection looks like, as the text generated for it
//! needs to know: blocking or async, which envelope and handshake it runs,
//! and the runtime items that follow from those.

//
use crate::genco::encodings::{self, Encoding};

//
use comline_codegen::{connections, GenerateRequest};
use comline_core::schema::idl::annotations::HANDSHAKE_NONE;

//
use genco::prelude::*;



/// How the package's connection runs, as the module's text needs it.
pub struct Shape<'r> {
    pub asynchronous: bool,

    /// The handshake compares schemas per protocol (`comline.handshake@2`): each end
    /// lists the protocols it provides and calls, and the module builds the
    /// handshake from them and checks calls against what it agreed
    /// ([`negotiation`](super::negotiation)).
    pub negotiates: bool,

    pub envelope: Encoding<'r>,
    
    /// `None` for `none`.
    pub handshake: Option<Encoding<'r>>,
    
    /// The format the connection encodes with when its envelope writes a
    /// grammar of its own; `None` for the package's `Format`.
    pub format: Option<Encoding<'r>>,
}

impl<'r> Shape<'r> {
    pub fn of(req: &'r GenerateRequest, connection: &connections::PackageConnection) -> Self {
        let envelope = Encoding::of(&req.wire, &connection.envelope);
        let unverified = connection.handshake == HANDSHAKE_NONE;
        let wire = Encoding::of(&req.wire, &req.wire_format);
        // An envelope that writes a grammar carries it whatever the package's
        // format is: `checks` has made sure a format writes it.
        let format = envelope
            .grammar()
            .and_then(|_| encodings::format_for(&req.wire, wire, envelope).ok());

        Self {
            asynchronous: req.async_api,
            negotiates: !unverified && Encoding::of(&req.wire, &connection.handshake).compares_per_protocol(),
            envelope,
            handshake: (!unverified).then(|| Encoding::of(&req.wire, &connection.handshake)),
            format,
        }
    }

    /// What the connection encodes with: the package's `Format`, or the
    /// format its envelope's grammar takes, by path.
    pub fn format_path(&self) -> &'r str {
        self.format.as_ref().map_or("Format", |f| f.path())
    }

    /// The runtime's connection type, reached by its path: the module's own
    /// `Connection` is the package's.
    pub fn conn(&self) -> &'static str {
        match self.asynchronous {
            true => "comline_runtime::connection::AsyncConnection",
            false => "comline_runtime::connection::Connection",
        }
    }

    /// What a function on any connection of the package's is generic over,
    /// and that connection's type. It may have any observer, which an async
    /// one takes to whichever thread runs it.
    pub fn any_connection(&self) -> (rust::Tokens, &'static str) {
        let observer = rust::import("comline_runtime::observe", "Observer");
        let bound = if self.asynchronous { " + Send + 'static" } else { "" };
        (quote!(T: $(self.transport()), O: $observer$bound), "Connection<T, O>")
    }

    pub fn transport_name(&self) -> &'static str {
        if self.asynchronous { "AsyncTransport" } else { "Transport" }
    }

    pub fn transport(&self) -> rust::Import {
        rust::import("comline_runtime::transport", self.transport_name())
    }

    pub fn peer_name(&self) -> &'static str {
        if self.asynchronous { "AsyncPeer" } else { "Peer" }
    }

    pub fn peer(&self) -> rust::Import {
        match self.asynchronous {
            true => rust::import("comline_runtime::connection", "AsyncPeer"),
            false => rust::import("comline_runtime::contract", "Peer"),
        }
    }

    /// The bound a provider takes: a blocking connection keeps it.
    pub fn bound(&self) -> &'static str {
        if self.asynchronous { "" } else { " + 'static" }
    }
}
