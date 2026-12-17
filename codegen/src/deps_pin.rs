//! 
//! 

/// `comline-runtime` — the crate the generated RPC code links against. Pinned
/// by git rev (no crates.io yet); see design/runtime-repo-structure.md.
pub const RUNTIME_GIT: &str = "https://github.com/ComlineProject/runtime";

/// The first with `ConnectionOptions` (runtime#139), which async `accept` /
/// `connect` take. It also has `comline.call@3` and `comline.handshake@2`,
/// core's defaults, and `handshake::per_protocol`, which per-protocol
/// connections build their handshake through (runtime#138).
pub const RUNTIME_REV: &str = "3d0c1b3c038272c4cec9919a51f704ff9557f087";


/// `comline_std` — std's own pre-generated bindings, referenced instead of
/// inlined when `external_std` is on. Same git-pin shape as
/// `comline-runtime` above, pointing at `comline-rust`'s own `std-extra/`
/// (see `xtask/`, which regenerates it and is what this pin must match).
pub const STD_GIT: &str = "https://github.com/ComlineProject/comline-rust";

//
pub const STD_REV: &str = "71b0cc73f14faeffae48e23e2bfef1ff77b3eeb5";

