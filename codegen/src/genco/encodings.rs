//! The encodings a request uses (its wire format, each protocol's envelope
//! and handshake), read through their mappings and profiles, never by name.
//!
//! - **Which type** an encoding is in Rust is its mapping's `type_path`.
//!   Nothing here or in a renderer names one, so a custom encoding's type is
//!   reached the same way an official one's is.
//! - **Which ones** a protocol or the package's connection uses, and what
//!   they do, `comline_codegen` decides from their profiles' facts
//!   (`comline_codegen::opening`, `wire::names_calls`, `facts::calls_by_id`).
//!   Nothing here asks whether a name is `jsonrpc` or `comline.call@3`.
//!
//! What the runtime's types do without being told is a fact of the runtime,
//! not of any encoding: `Client` and `Server` default to one envelope type,
//! `Connection` to another, and the plain constructors run one handshake
//! type. An encoding is left to those defaults when its mapped type is the
//! one the runtime defaults to ([`Encoding::is_runtime_default_envelope`],
//! [`Encoding::is_runtime_default_handshake`]), whatever its name.

//
use comline_codegen::opening::Entry;
use comline_codegen::protocol::WireMapping;

//
use genco::prelude::*;



/// The request's encodings: each one's mapping, by canonical name.
pub use comline_codegen::wire::WireEntries as Encodings;


/// One encoding the request uses: the type it maps to.
#[derive(Clone, Copy)]
pub struct Encoding<'r> {
    /// Its canonical name (`jsonrpc`, `comline.call@3`, `acme::lines@1`).
    pub name: &'r str,
    pub mapping: &'r WireMapping,
}

impl<'r> From<Entry<'r>> for Encoding<'r> {
    fn from(Entry { name, mapping }: Entry<'r>) -> Self {
        Self { name, mapping }
    }
}

impl<'r> Encoding<'r> {
    /// The encoding `name`. Only for one `checks` has vouched for: every
    /// encoding the package uses has a mapping after it.
    pub fn of(encodings: &'r Encodings, name: &str) -> Self {
        let (name, mapping) = encodings
            .get_key_value(name)
            .unwrap_or_else(|| panic!("encoding `{name}` wasn't checked: run `checks` first"));

        Self { name, mapping }
    }

    /// The type it maps to, by the path its mapping names: for where a type
    /// is spelled out rather than imported (`pub type Format = ..`), and docs.
    pub fn path(&self) -> &'r str {
        &self.mapping.type_path
    }

    /// The type's own name, the last segment of its path: what a doc says.
    pub fn type_name(&self) -> &'r str {
        self.path().rsplit("::").next().unwrap_or_default()
    }

    /// The type it maps to, imported from its module when the path has one.
    pub fn ty(&self) -> rust::Tokens {
        let path = self.mapping.type_path.trim_start_matches("::");
        match path.rsplit_once("::") {
            Some((module, name)) => quote!($(rust::import(module, name))),
            None => quote!($path),
        }
    }

    /// Whether it maps to the envelope type the runtime's types default to:
    /// on a connection, `Connection`'s; otherwise `Client`'s and `Server`'s.
    /// Any other envelope is passed explicitly.
    pub fn is_runtime_default_envelope(&self, connection: bool) -> bool {
        let default = match connection {
            true => RUNTIME_CONNECTION_FRAMING,
            false => RUNTIME_LOCKSTEP_FRAMING,
        };
        self.path().trim_start_matches("::") == default
    }

    /// Whether it maps to the handshake type the runtime's plain
    /// constructors run. Any other handshake is passed to the `*_with` ones.
    pub fn is_runtime_default_handshake(&self) -> bool {
        self.path().trim_start_matches("::") == RUNTIME_HANDSHAKE
    }
}


/// The envelope type `Client` and `Server` default to (`F = Call1Envelope`),
/// at the runtime revision generated code pins (`RUNTIME_REV`).
const RUNTIME_LOCKSTEP_FRAMING: &str = "comline_runtime::contract::Call1Envelope";

/// The envelope type `Connection` and `AsyncConnection` default to
/// (`F = Call2Envelope`).
const RUNTIME_CONNECTION_FRAMING: &str = "comline_runtime::contract::Call2Envelope";

/// The handshake type the runtime's plain constructors (`Client::connect`,
/// `Connection::accept`, ..) run.
const RUNTIME_HANDSHAKE: &str = "comline_runtime::handshake::Handshake1";


#[cfg(test)]
mod tests {
    //
    use super::*;

    //
    use comline_codegen::facts;
    use comline_core::schema::idl::annotations::{ENVELOPE_CALL1, ENVELOPE_JSONRPC, IMPLICIT_ENVELOPE, IMPLICIT_HANDSHAKE};


    /// The official mappings, plus a declared envelope.
    fn encodings() -> Encodings {
        let mut encodings = comline_codegen::wire::official_for("rust");
        encodings.insert("acme::lines@1".into(), WireMapping {
            type_path: "acme_wire::LinesEnvelope".into(),
            package: Some("acme-wire".into()),
            ..Default::default()
        });
        encodings
    }

    #[test]
    fn type_is_imported_from_its_mapping() {
        let encodings = encodings();
        let ty = Encoding::of(&encodings, ENVELOPE_JSONRPC).ty();

        pretty_assertions::assert_eq!(
            quote!(let envelope = $ty;).to_file_string().unwrap(),
            "use comline_runtime::envelope::JsonRpcEnvelope;\n\nlet envelope = JsonRpcEnvelope;\n"
        );
    }

    #[test]
    fn custom_envelope_is_read_from_its_mapping() {
        let encodings = encodings();
        let lines = Encoding::of(&encodings, "acme::lines@1");

        assert!(!lines.is_runtime_default_envelope(false));
        assert!(!lines.is_runtime_default_envelope(true));
        pretty_assertions::assert_eq!(
            quote!($(lines.ty())).to_file_string().unwrap(),
            "use acme_wire::LinesEnvelope;\n\nLinesEnvelope\n"
        );
    }

    #[test]
    fn the_runtimes_defaults_are_told_by_their_types() {
        let encodings = encodings();

        let jsonrpc = Encoding::of(&encodings, ENVELOPE_JSONRPC);
        assert!(!jsonrpc.is_runtime_default_envelope(false));

        // Each kind of runtime type has its own default envelope.
        let (datagram1, datagram2) = (Encoding::of(&encodings, ENVELOPE_CALL1), Encoding::of(&encodings, IMPLICIT_ENVELOPE));
        assert!(datagram1.is_runtime_default_envelope(false) && !datagram1.is_runtime_default_envelope(true));
        assert!(datagram2.is_runtime_default_envelope(true) && !datagram2.is_runtime_default_envelope(false));
        assert!(Encoding::of(&encodings, IMPLICIT_HANDSHAKE).is_runtime_default_handshake());
        assert!(!Encoding::of(&encodings, facts::HANDSHAKE_2).is_runtime_default_handshake());
    }
}
