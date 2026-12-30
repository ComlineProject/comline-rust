//! 
//! 

/// `comline-runtime` — the crate the generated RPC code links against. Pinned
/// by git rev (no crates.io yet); see design/runtime-repo-structure.md.
pub const RUNTIME_GIT: &str = "https://github.com/ComlineProject/runtime";

/// The first with `ConnectionOptions` (runtime#139), which async `accept` /
/// `connect` take. It also has `comline.call@3` and `comline.handshake@2`,
/// core's defaults, and `handshake::per_protocol`, which per-protocol
/// connections build their handshake through (runtime#138), saying what each
/// wire number stands for (#260).
///
/// This one has `RuntimeError` saying why: `Transport { cause, op }`
/// (runtime#172), `Handshake { cause }` (#173), `Encode { cause }` and
/// `Decode { cause }` (#178) and `Unavailable { cause }` (#179). Async
/// handles are strong or weak (#174): the last strong `AsyncHandle` owns the
/// connection and ends it when dropped. `bounds` hands byte arrays over in
/// one run (#232).
///
/// And connections, clients and servers take an `Observer`, blocking
/// (runtime#182) and async (#236): it's the last type parameter of each, and
/// `Reply` and `Answer` keep why a call was refused for it (`failed`,
/// `dropped`). What an async handler sends before it returns goes out before
/// its reply (#238), as on a blocking connection. The observer is told this
/// side's package when the handshake starts (#241). One that isn't named is
/// `DefaultObserver` (#254), which generated types name as their default: in
/// debug builds it records when `COMLINE_TRACE` asks for it, and in release
/// builds it does nothing.
pub const RUNTIME_REV: &str = "ec58d7371d8fa10656a44e220bca771f36af7143";


/// `comline_std` — std's own pre-generated bindings, referenced instead of
/// inlined when `external_std` is on. Same git-pin shape as
/// `comline-runtime` above, pointing at `comline-rust`'s own `std-extra/`
/// (see `xtask/`, which regenerates it and is what this pin must match).
pub const STD_GIT: &str = "https://github.com/ComlineProject/comline-rust";

//
pub const STD_REV: &str = "898d1a75828ac537aad2446dd416f8b3b33bcdeb";

