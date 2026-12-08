//! 
//! 

/// `comline-runtime` — the crate the generated RPC code links against. Pinned
/// by git rev (no crates.io yet); see design/runtime-repo-structure.md.
pub const RUNTIME_GIT: &str = "https://github.com/ComlineProject/runtime";

/// The first with `comline.call@3` and `comline.handshake@2`, core's
/// defaults, and with `handshake::per_protocol`, which per-protocol
/// connections build their handshake through (runtime#138, until it lands).
pub const RUNTIME_REV: &str = "7767e9856f3db11a48b9482c7fb1b0a829ef9df8";


/// `comline_std` — std's own pre-generated bindings, referenced instead of
/// inlined when `external_std` is on. Same git-pin shape as
/// `comline-runtime` above, pointing at `comline-rust`'s own `std-extra/`
/// (see `xtask/`, which regenerates it and is what this pin must match).
pub const STD_GIT: &str = "https://github.com/ComlineProject/comline-rust";

//
pub const STD_REV: &str = "d54a2b91cd01481223b556e35c335488d1430a98";

