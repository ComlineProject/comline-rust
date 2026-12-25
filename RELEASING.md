# Releasing the generator

A release holds the Rust generator as a WASM component, `comline-gen-rust.wasm`,
which `comline` runs.

1. Set `version` in `codegen/Cargo.toml` and run `cargo update -w`. Commit both
   files and merge them.
2. Tag that commit `generator-v<version>` and push the tag.
3. `.github/workflows/release.yml` builds and checks the archives, attests them
   and creates a **draft** release. Review it, then publish it.

The generator states its version, so a tag that doesn't match `codegen/Cargo.toml`
fails.

`Cargo.lock` is committed, so a tag always builds the same dependencies. A change
to a dependency or a `rev` in a `Cargo.toml` needs the lock file updated with it.

## What a release holds

| File | Holds |
| --- | --- |
| `comline-gen-rust.tar.gz` | The generator, without debug symbols. |
| `comline-gen-rust-symbols.tar.gz` | The same build with its debug symbols. |
| `comline-gen-rust-source.tar.xz` | The source it was built from, with every dependency. |
| `<archive>.sha256` | That archive's checksum: `sha256sum -c <archive>.sha256`. |
| `SHA256SUMS` | Every archive's checksum: `sha256sum --ignore-missing -c SHA256SUMS`. |

Each archive also has a `SHA256SUMS` inside, for the files in it. A checksum shows
that a file arrived whole. The attestation shows who built it:
`gh attestation verify <archive> --repo ComlineProject/comline-rust`.

## Debugging a released generator

The `.wasm` in the symbols archive runs in the released one's place, and its line
numbers lead into the source archive. Both have the same build id, which is how to
tell that they belong together.

To build the same file again, without a network, unpack the source archive and run
`sh build-generator.sh` in it. It needs the Rust version in `rust-toolchain.toml`,
with the `wasm32-wasip1` target.
