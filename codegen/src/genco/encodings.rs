//! The encodings a request uses (its wire format, each protocol's framing
//! and handshake), read through their mappings and profiles, never by name.
//!
//! - **Which type** an encoding is in Rust is its mapping's `type_path`.
//!   Nothing here or in a renderer names one, so a custom encoding's type is
//!   reached the same way an official one's is.
//! - **What it does** is a fact of its profile: an official encoding's from
//!   core, a declared one's as its declaration froze them, carried on its
//!   mapping. A renderer asks for the fact ([`Encoding::grammar`],
//!   [`Encoding::compares_per_protocol`]), never whether the name is
//!   `jsonrpc` or `datagram@3`. How calls are addressed is decided in
//!   `comline_codegen` (`encodings::names_calls`, `facts::calls_by_id`),
//!   which `checks` and the dispatch arms read.
//!
//! What the runtime's types do without being told is a fact of the runtime,
//! not of any encoding: `Client` and `Server` default to one framing type,
//! `Connection` to another, and the plain constructors run one handshake
//! type. An encoding is left to those defaults when its mapped type is the
//! one the runtime defaults to ([`Encoding::is_runtime_default_framing`],
//! [`Encoding::is_runtime_default_handshake`]), whatever its name.
//!
//! The one name still compared is core's sentinel `none`, which is no
//! handshake at all.

//
use comline_codegen::{encodings, protocol::EncodingMapping};
use comline_core::encodings::{official, EncodingKind};

//
use genco::prelude::*;



/// The request's encodings: each one's mapping, by canonical name.
pub use comline_codegen::encodings::Encodings;


/// One encoding the request uses: the type it maps to, and what its
/// profile says.
#[derive(Clone, Copy)]
pub struct Encoding<'r> {
    /// Its canonical name (`jsonrpc`, `datagram@3`, `acme::lines@1`).
    pub name: &'r str,
    pub mapping: &'r EncodingMapping,

    /// Every mapping in the request, which a custom encoding's facts are
    /// looked up in.
    encodings: &'r Encodings,
}

impl<'r> Encoding<'r> {
    /// The encoding `name`. Only for one `checks` has vouched for: every
    /// encoding the package uses has a mapping after it.
    pub fn of(encodings: &'r Encodings, name: &str) -> Self {
        let (name, mapping) = encodings
            .get_key_value(name)
            .unwrap_or_else(|| panic!("encoding `{name}` wasn't checked: run `checks` first"));

        Self { name, mapping, encodings }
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

    /// Whether it's a format, a framing or a handshake: as its declaration
    /// says, else as the official profiles know it. `None` for an override
    /// of something nothing declares.
    pub fn kind(&self) -> Option<EncodingKind> {
        self.mapping.kind.or_else(|| {
            [EncodingKind::Format, EncodingKind::Framing, EncodingKind::Handshake]
                .into_iter()
                .find(|kind| official::profile(*kind, self.name).is_some())
        })
    }

    /// The grammar it writes in, if any: a framing's payload (`json` for
    /// jsonrpc, none for the datagrams, which carry bytes), a format's
    /// output.
    pub fn grammar(&self) -> Option<String> {
        match self.kind() {
            Some(kind) => encodings::grammar(self.encodings, kind, self.name),
            None => self.mapping.grammar.clone(),
        }
    }

    /// A handshake that compares schemas per protocol
    /// (`schema_comparison = per_protocol`, as `comline@2` does): the package
    /// builds it from the protocols each end provides and calls, and senders
    /// check each call against what it agreed.
    pub fn compares_per_protocol(&self) -> bool {
        encodings::compares_per_protocol(self.encodings, self.name)
    }

    /// Whether it maps to the framing type the runtime's types default to:
    /// on a connection, `Connection`'s; otherwise `Client`'s and `Server`'s.
    /// Any other framing is passed explicitly.
    pub fn is_runtime_default_framing(&self, connection: bool) -> bool {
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


/// The framing type `Client` and `Server` default to (`F = DatagramFraming`),
/// at the runtime revision generated code pins (`RUNTIME_REV`).
const RUNTIME_LOCKSTEP_FRAMING: &str = "comline_runtime::contract::DatagramFraming";

/// The framing type `Connection` and `AsyncConnection` default to
/// (`F = Datagram2Framing`).
const RUNTIME_CONNECTION_FRAMING: &str = "comline_runtime::contract::Datagram2Framing";

/// The handshake type the runtime's plain constructors (`Client::connect`,
/// `Connection::accept`, ..) run.
const RUNTIME_HANDSHAKE: &str = "comline_runtime::handshake::ComlineHandshake";


/// The format a protocol on `framing` encodes its values with. A framing
/// that carries bytes takes the package's `wire` format. One that writes a
/// grammar (jsonrpc writes JSON) takes a format writing that grammar: the
/// wire format if it does, else the one `encodings::used` put in the
/// request for it ([`encodings::format_writing`]).
pub fn format_for<'r>(
    encodings: &'r Encodings, wire: Encoding<'r>, framing: Encoding<'r>,
) -> eyre::Result<Encoding<'r>> {
    let Some(grammar) = framing.grammar() else { return Ok(wire) };
    if wire.grammar().as_deref() == Some(grammar.as_str()) {
        return Ok(wire);
    }

    encodings::format_writing(encodings, &grammar)
        .filter(|name| encodings.contains_key(name))
        .map(|name| Encoding::of(encodings, &name))
        .ok_or_else(|| eyre::eyre!(
            "the framing `{}` writes its payloads as {grammar}, and no format the request maps \
             writes {grammar} - map one in comline.toml",
            framing.name
        ))
}



#[cfg(test)]
mod tests {
    //
    use super::*;

    //
    use comline_codegen::facts;
    use comline_core::schema::idl::annotations::{FORMAT_JSON, FORMAT_PACKED, FRAMING_DATAGRAM, FRAMING_JSONRPC, IMPLICIT_FRAMING, IMPLICIT_HANDSHAKE};


    /// The official mappings, plus a declared framing and format writing
    /// JSON, and a declared format writing a grammar no official one does.
    fn encodings() -> Encodings {
        let facts = |facts: &[(&str, &str)]| facts.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let mut encodings = encodings::official_for("rust");
        encodings.insert("acme::lines@1".into(), EncodingMapping {
            type_path: "acme_wire::LinesFraming".into(),
            package: Some("acme-wire".into()),
            grammar: Some("json".into()),
            kind: Some(EncodingKind::Framing),
            facts: facts(&[("calls", "by_name"), ("directions", "both"), ("payload", "json"), ("protocol", "unnamed")]),
            ..Default::default()
        });
        encodings.insert("acme::json@1".into(), EncodingMapping {
            type_path: "acme_wire::AcmeJson".into(),
            package: Some("acme-wire".into()),
            grammar: Some("json".into()),
            kind: Some(EncodingKind::Format),
            facts: facts(&[("output", "json")]),
            ..Default::default()
        });
        encodings.insert("acme::toml@1".into(), EncodingMapping {
            type_path: "acme_wire::AcmeToml".into(),
            grammar: Some("toml".into()),
            kind: Some(EncodingKind::Format),
            ..Default::default()
        });
        encodings.insert("acme::tomlish@1".into(), EncodingMapping {
            type_path: "acme_wire::TomlishFraming".into(),
            grammar: Some("toml".into()),
            kind: Some(EncodingKind::Framing),
            ..Default::default()
        });
        encodings
    }

    #[test]
    fn type_is_imported_from_its_mapping() {
        let encodings = encodings();
        let ty = Encoding::of(&encodings, FRAMING_JSONRPC).ty();

        pretty_assertions::assert_eq!(
            quote!(let framing = $ty;).to_file_string().unwrap(),
            "use comline_runtime::framing::JsonRpcFraming;\n\nlet framing = JsonRpcFraming;\n"
        );
    }

    #[test]
    fn custom_framing_is_read_from_its_mapping() {
        let encodings = encodings();
        let lines = Encoding::of(&encodings, "acme::lines@1");

        assert_eq!(lines.grammar().as_deref(), Some("json"));
        assert_eq!(lines.kind(), Some(EncodingKind::Framing));
        assert!(!lines.is_runtime_default_framing(false));
        assert!(!lines.is_runtime_default_framing(true));
        assert!(!lines.compares_per_protocol());
        pretty_assertions::assert_eq!(
            quote!($(lines.ty())).to_file_string().unwrap(),
            "use acme_wire::LinesFraming;\n\nLinesFraming\n"
        );
    }

    #[test]
    fn official_encodings_are_read_from_their_profiles() {
        let encodings = encodings();

        let jsonrpc = Encoding::of(&encodings, FRAMING_JSONRPC);
        assert_eq!(jsonrpc.grammar().as_deref(), Some("json"));
        assert!(!jsonrpc.is_runtime_default_framing(false));

        let datagram3 = Encoding::of(&encodings, facts::FRAMING_DATAGRAM3);
        assert_eq!(datagram3.grammar(), None);

        // Each kind of runtime type has its own default framing.
        let (datagram1, datagram2) = (Encoding::of(&encodings, FRAMING_DATAGRAM), Encoding::of(&encodings, IMPLICIT_FRAMING));
        assert!(datagram1.is_runtime_default_framing(false) && !datagram1.is_runtime_default_framing(true));
        assert!(datagram2.is_runtime_default_framing(true) && !datagram2.is_runtime_default_framing(false));
        assert!(Encoding::of(&encodings, IMPLICIT_HANDSHAKE).is_runtime_default_handshake());
        assert!(!Encoding::of(&encodings, facts::HANDSHAKE_COMLINE2).is_runtime_default_handshake());

        let json = Encoding::of(&encodings, FORMAT_JSON);
        assert_eq!(json.kind(), Some(EncodingKind::Format));
        assert_eq!(json.grammar().as_deref(), Some("json"));

        // Per protocol is `comline@2`'s fact, not `comline@1`'s.
        assert!(Encoding::of(&encodings, facts::HANDSHAKE_COMLINE2).compares_per_protocol());
        assert!(!Encoding::of(&encodings, IMPLICIT_HANDSHAKE).compares_per_protocol());
        assert_eq!(Encoding::of(&encodings, FORMAT_PACKED).grammar(), None);
    }

    #[test]
    fn format_follows_the_framings_grammar() {
        let encodings = encodings();
        let of = |name: &str| Encoding::of(&encodings, name);
        let format = |wire: &str, framing: &str| {
            format_for(&encodings, of(wire), of(framing)).unwrap().name.to_string()
        };

        // Bytes: the package's wire format, whatever it is.
        assert_eq!(format(FORMAT_PACKED, IMPLICIT_FRAMING), FORMAT_PACKED);
        // JSON payloads on a packed package: the format that writes JSON.
        assert_eq!(format(FORMAT_PACKED, FRAMING_JSONRPC), FORMAT_JSON);
        // ...unless the wire format writes JSON already, custom or not.
        assert_eq!(format(FORMAT_JSON, FRAMING_JSONRPC), FORMAT_JSON);
        assert_eq!(format("acme::json@1", "acme::lines@1"), "acme::json@1");
        // A declared framing writing JSON is never taken for the format.
        assert_eq!(format(FORMAT_PACKED, "acme::lines@1"), FORMAT_JSON);
        // A grammar only a declared format writes: that format.
        assert_eq!(format(FORMAT_PACKED, "acme::tomlish@1"), "acme::toml@1");
    }
}
