//
use genco::prelude::*;



const PATHS: &[(&str, &str)] = &[
    ("Option", "::core::option::Option"),
    ("Some", "::core::option::Option::Some"),
    ("None", "::core::option::Option::None"),
    ("Result", "::core::result::Result"),
    ("Ok", "::core::result::Result::Ok"),
    ("Err", "::core::result::Result::Err"),
    ("Vec", "::std::vec::Vec"),
    ("String", "::std::string::String"),
    ("Box", "::std::boxed::Box"),
    ("Serialize", "::serde::Serialize"),
    ("Deserialize", "::serde::Deserialize"),
    ("Client", "::comline_runtime::client::Client"),
    ("Answer", "::comline_runtime::connection::Answer"),
    (
        "AsyncConnection",
        "::comline_runtime::connection::AsyncConnection",
    ),
    (
        "AsyncDispatch",
        "::comline_runtime::connection::AsyncDispatch",
    ),
    (
        "AsyncPeer",
        "::comline_runtime::connection::AsyncPeer",
    ),
    (
        "AsyncTransport",
        "::comline_runtime::transport::AsyncTransport",
    ),
    ("Connection", "::comline_runtime::connection::Connection"),
    ("Call", "::comline_runtime::contract::Call"),
    ("CallError", "::comline_runtime::contract::CallError"),
    (
        "ConnectionFraming",
        "::comline_runtime::contract::ConnectionFraming",
    ),
    ("Dispatch", "::comline_runtime::contract::Dispatch"),
    ("Envelope", "::comline_runtime::contract::Envelope"),
    ("Fault", "::comline_runtime::contract::Fault"),
    ("Kind", "::comline_runtime::contract::Kind"),
    ("Peer", "::comline_runtime::contract::Peer"),
    (
        "ProtocolNumber",
        "::comline_runtime::contract::ProtocolNumber",
    ),
    ("Reply", "::comline_runtime::contract::Reply"),
    ("RuntimeError", "::comline_runtime::contract::RuntimeError"),
    ("WireFormat", "::comline_runtime::contract::WireFormat"),
    ("Server", "::comline_runtime::serve::Server"),

    ("NoHandshake", "::comline_runtime::handshake::NoHandshake"),
    ("Transport", "::comline_runtime::transport::Transport"),

    // No encoding's type is here (a framing, format or handshake): each is
    // the type its mapping names, reached through `FileContext::encoding_type`.
];


pub fn mark(name: &str) -> rust::Import {
    let (name, path) = PATHS.iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("`{name}` isn't in names::PATHS"));

    rust::import(path[2..].rsplit_once("::").unwrap().0, *name)
}
