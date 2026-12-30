# comline-rust

Rust support for [Comline](https://github.com/ComlineProject). Point Comline at
your schemas and this generator turns them into idiomatic Rust: plain data
types, traits for your protocols, and everything needed to serve or call them.

## What's in here

| Crate | What it does |
|---|---|
| [`codegen/`](codegen) (`comline-codegen-rust`) | Turns Comline schemas into Rust source code |
| [`std-extra/`](std-extra) (`comline_std`) | Ready-made Rust bindings for Comline's standard library schemas |

## Generating Rust code

The generator is built into the Comline CLI under the `rust` target, so in most
cases you don't need to install anything extra. It can produce output in two
shapes:

- **`code`** writes one `<namespace>.rs` file per schema, containing serde data
  types, traits for your protocols and C-like enums. Drop these files into an
  existing crate.

- **`lib`** writes a complete crate you can build on its own: a `Cargo.toml`,
  a `src/lib.rs` tying the modules together, and one `src/<namespace>.rs` per
  schema.

The generated code needs **Rust 1.85.0 or newer**.

If you'd rather run the generator as a separate process, the `comline-gen-rust`
binary speaks Comline's generator protocol over stdin and stdout. It also
builds for `wasm32-wasip1`.

## Supported features

Every row below is backed by a test. The conformance suite from
[`ComlineProject/generation`](https://github.com/ComlineProject/generation)
runs against this generator and compares its output with the expected files in
`codegen/tests/golden/`. A supported feature generates exactly that output,
which also has to compile, on Rust 1.85.0 and on the toolchain this repository
pins; an unsupported one is rejected with an error that points at every place
it's used, so you never end up with silently wrong code. For the fixtures behind
each row, see [`FEATURES.md`](FEATURES.md) (or [`features.json`](features.json)).

<!-- features:start -->
<!-- Generated from `SUPPORT` in `codegen/src/lib.rs` - don't edit by hand. -->

| Feature | rust ≥ 1.85.0 |
|---|---|
| structs <br><sub>`structs`</sub> | ✅ supported |
| enums <br><sub>`enums`</sub> | ✅ supported |
| optional fields <br><sub>`optional-fields`</sub> | ✅ supported |
| arrays <br><sub>`arrays`</sub> | ✅ supported |
| fixed-length arrays <br><sub>`fixed-arrays`</sub> | ✅ supported |
| fixed arrays over 32 elements, nested <br><sub>`large-fixed-arrays-nested`</sub> | ❌ unsupported: a fixed array over 32 elements renders only as a struct or error field's own, non-optional type (serde's derive stops at 32) (comline-rust#146) |
| unions <br><sub>`unions`</sub> | ❌ unsupported: Rust has no anonymous sum type to render one as (comline-rust#51) |
| type aliases <br><sub>`type-aliases`</sub> | ✅ supported |
| constants <br><sub>`constants`</sub> | ✅ supported |
| protocols <br><sub>`protocols`</sub> | ✅ supported |
| errors <br><sub>`errors`</sub> | ✅ supported |
| functions that throw <br><sub>`throws`</sub> | ✅ supported |
| validators <br><sub>`validators`</sub> | ✅ supported |
| imports between schemas <br><sub>`imports`</sub> | ✅ supported |
| nested namespaces <br><sub>`nested-namespaces`</sub> | ✅ supported |
| `lib` mode <br><sub>`lib-mode`</sub> | ✅ supported |
| `external_std` <br><sub>`external-std`</sub> | ✅ supported |
| linked dependencies <br><sub>`linked-dependencies`</sub> | ✅ supported |
| `validate_on_decode` <br><sub>`validate-on-decode`</sub> | ✅ supported |
| JSON-RPC envelope <br><sub>`envelope-jsonrpc`</sub> | ✅ supported |
| no handshake <br><sub>`handshake-none`</sub> | ✅ supported |
| `comline.call@3` envelope <br><sub>`envelope-call3`</sub> | ✅ supported |
| `comline.handshake@2` handshake <br><sub>`handshake-2`</sub> | ✅ supported |
| connections <br><sub>`connections`</sub> | ✅ supported |
| `async` <br><sub>`async`</sub> | ✅ supported |
| the `comline.packed@1` format <br><sub>`format-packed`</sub> | ✅ supported |
| the `json@1` format <br><sub>`format-json`</sub> | ✅ supported |
| the `msgpack@1` format <br><sub>`format-msgpack`</sub> | ✅ supported |
| bounds <br><sub>`bounds`</sub> | ✅ supported |
| single characters <br><sub>`chars`</sub> | ✅ supported |
| connection sets <br><sub>`connection-sets`</sub> | ✅ supported |

<!-- features:end -->

## Building from source

```sh
cargo test
```

`std-extra/` is generated, not written by hand. To regenerate it from
Comline's `std` schemas, run `cargo run -p xtask`; add `-- --check` to see
whether it's out of date without changing anything.

## Learn more

The [Comline docs](https://github.com/ComlineProject/docs) explain how the
pieces fit together, including what code generation, library generation and
the runtime each do, and why each language lives in its own repository.

## License

The generator is licensed under the **GNU General Public License v3.0 only**
(see [LICENSE](LICENSE) or <https://www.gnu.org/licenses/gpl-3.0.html>), as
part of Comline's toolchain. Contributions are accepted under the same terms.

The license covers the generator itself, **not the code it produces**. The
Rust code you generate belongs to you, and it links only `comline-runtime`,
which is licensed under the MPL-2.0. For the full reasoning, see the
licensing notes in the [Comline docs](https://github.com/ComlineProject/docs).
