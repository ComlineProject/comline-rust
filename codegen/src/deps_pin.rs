//! 
//! 

/// `comline-runtime` — the crate the generated RPC code links against. Pinned
/// by git rev (no crates.io yet); see design/runtime-repo-structure.md.
pub const RUNTIME_GIT: &str = "https://github.com/ComlineProject/runtime";

/// The first with `datagram@3` and `comline@2`, core's defaults.
pub const RUNTIME_REV: &str = "e7362217e95f8d22bbce181746562054974e659a";


/// `comline_std` — std's own pre-generated bindings, referenced instead of
/// inlined when `external_std` is on. Same git-pin shape as
/// `comline-runtime` above, pointing at `comline-rust`'s own `std-extra/`
/// (see `xtask/`, which regenerates it and is what this pin must match).
pub const STD_GIT: &str = "https://github.com/ComlineProject/comline-rust";

//
pub const STD_REV: &str = "fa2b4cc65cbd1b91443fd694d0df9c816f55fb51";

