//! 
//! 

/// `comline-runtime` — the crate the generated RPC code links against. Pinned
/// by git rev (no crates.io yet); see design/runtime-repo-structure.md.
pub const RUNTIME_GIT: &str = "https://github.com/ComlineProject/runtime";

/// The first with `ConnectionOptions` (runtime#139), which async `accept` /
/// `connect` take. It also has `comline.call@3` and `comline.handshake@2`,
/// core's defaults, and `handshake::per_protocol`, which per-protocol
/// connections build their handshake through (runtime#138).
///
/// This one has `RuntimeError` saying why: `Transport { cause, op }`
/// (runtime#172), `Handshake { cause }` (#173), `Encode { cause }` and
/// `Decode { cause }` (#178) and `Unavailable { cause }` (#179). Async
/// handles are strong or weak (#174): the last strong `AsyncHandle` owns the
/// connection and ends it when dropped. `bounds` hands byte arrays over in
/// one run (#232).
///
/// And blocking connections, clients and servers take an `Observer`
/// (runtime#182): it's the last type parameter of each, and `Reply` and
/// `Answer` keep why a call was refused for it (`failed`, `dropped`).
pub const RUNTIME_REV: &str = "1f80db480cb2e03e37c57cf7a89ed8580c0722ab";


/// `comline_std` — std's own pre-generated bindings, referenced instead of
/// inlined when `external_std` is on. Same git-pin shape as
/// `comline-runtime` above, pointing at `comline-rust`'s own `std-extra/`
/// (see `xtask/`, which regenerates it and is what this pin must match).
pub const STD_GIT: &str = "https://github.com/ComlineProject/comline-rust";

//
pub const STD_REV: &str = "77819178ddc4850843c24a225f509e77777459ef";

