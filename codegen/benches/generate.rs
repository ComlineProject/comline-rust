//! Instruction-count benchmarks of the generator, by Callgrind through
//! Gungraun: generating each fixture of the conformance corpus, from the
//! request the harness makes of it at the oldest Rust the generator handles.
//!
//! Run them with `cargo bench -p comline-codegen-rust --bench generate`. They
//! need Valgrind and `gungraun-runner` at the same version as the `gungraun`
//! dev-dependency.
//!
//! Ids: `generate/corpus/<fixture>`. comline-typescript gives its benchmarks
//! the same ones, so the Observatory can set one generator beside the other on
//! the fixtures both generate. The request is built by a setup function, which
//! isn't measured, and handed back with the files, so dropping them isn't
//! measured either.

use std::hint::black_box;

use comline_codegen::{GenerateRequest, GeneratedFile};
use comline_conformance::harness;
use gungraun::{library_benchmark, library_benchmark_group, main};

#[path = "../tests/common/mod.rs"]
mod common;

use common::GENERATOR;

fn request(fixture: &str) -> GenerateRequest {
    let case = harness::cases(&GENERATOR).into_iter().find(|case| case.fixture == fixture);
    case.unwrap_or_else(|| panic!("no fixture `{fixture}`")).request
}

// Every fixture the generator doesn't refuse, which `tests/conformance.rs`
// checks: the attributes can't be made from the corpus.
#[library_benchmark(setup = request)]
#[bench::primitives("primitives")]
#[bench::optional_and_arrays("optional_and_arrays")]
#[bench::enum_basic("enum_basic")]
#[bench::type_refs("type_refs")]
#[bench::protocol("protocol")]
#[bench::error_shapes("error_shapes")]
#[bench::constant("constant")]
#[bench::shapes("shapes")]
#[bench::cross_schema("cross_schema")]
#[bench::import_alias("import_alias")]
#[bench::import_glob("import_glob")]
#[bench::nested_namespace("nested_namespace")]
#[bench::external_std("external_std")]
#[bench::validators("validators")]
#[bench::validators_on_decode("validators_on_decode")]
#[bench::envelope_jsonrpc("envelope_jsonrpc")]
#[bench::handshake_none("handshake_none")]
#[bench::envelope_call3("envelope_call3")]
#[bench::handshake_2("handshake_2")]
#[bench::lockstep("lockstep")]
#[bench::connections("connections")]
#[bench::connections_async("connections_async")]
#[bench::connections_jsonrpc("connections_jsonrpc")]
#[bench::connections_default("connections_default")]
#[bench::format_json("format_json")]
#[bench::format_msgpack("format_msgpack")]
#[bench::bounds("bounds")]
#[bench::chars("chars")]
#[bench::dependency_protocol("dependency_protocol")]
#[bench::dependency_and_own_protocols("dependency_and_own_protocols")]
#[bench::nested_protocol("nested_protocol")]
#[bench::connections_subset("connections_subset")]
#[bench::dependency_imports("dependency_imports")]
#[bench::linked_dependency("linked_dependency")]
#[bench::connection_sets("connection_sets")]
#[bench::connection_sets_own_wire("connection_sets_own_wire")]
fn corpus(request: GenerateRequest) -> (GenerateRequest, Vec<GeneratedFile>) {
    let files = (GENERATOR.generate)(black_box(&request)).expect("generation");
    (request, black_box(files))
}

library_benchmark_group!(name = generate, benchmarks = corpus);

main!(library_benchmark_groups = generate);
