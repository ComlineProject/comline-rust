//! Time and memory of the two generators on trial (generation#162), on the
//! same inputs, as a Markdown table.
//!
//! ```text
//! cargo run --release -p comline-codegen-rust --example measure
//! ```
//!
//! The inputs are the conformance corpus (every fixture, one request each),
//! `std` (compiled as `xtask` compiles it), and a large synthetic package:
//! every single-schema fixture cloned under new namespaces, as one `lib`
//! crate. Each input is generated a few times to warm up, then timed over
//! `RUNS` runs (median and fastest). Memory is counted by the allocator:
//! how many allocations, how many bytes they asked for in all, and the most
//! bytes in use at once during one run.

//
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

//
use comline_codegen::{connections, facts, GenerateRequest, GeneratedFile, Mode, PackageMeta, TargetLanguage};
use comline_codegen_rust::trial;
use comline_conformance::{corpus, facts_for, Fixture};
use comline_core::package::build::PackageSources;
use comline_core::package::stdlib;
use comline_core::schema::idl::annotations::DEFAULT_FORMAT;
use comline_core::schema::ir::frozen::unit::FrozenUnit;



/// Timed runs per input, after `WARMUP` untimed ones.
const RUNS: usize = 30;
const WARMUP: usize = 3;

/// How many copies of each single-schema fixture the synthetic package holds.
const COPIES: usize = 50;


/// The system allocator, counting as it goes.
struct Counting;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static ALLOCATED: AtomicUsize = AtomicUsize::new(0);
static IN_USE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grew(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        IN_USE.fetch_sub(layout.size(), Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if !new.is_null() {
            IN_USE.fetch_sub(layout.size(), Relaxed);
            grew(new_size);
        }
        new
    }
}

/// An allocation (or a reallocation's new block) of `size` bytes.
fn grew(size: usize) {
    ALLOCATIONS.fetch_add(1, Relaxed);
    ALLOCATED.fetch_add(size, Relaxed);
    let now = IN_USE.fetch_add(size, Relaxed) + size;
    PEAK.fetch_max(now, Relaxed);
}

#[global_allocator]
static GLOBAL: Counting = Counting;


type Generate = fn(&GenerateRequest) -> eyre::Result<Vec<GeneratedFile>>;

/// What one generator measured on one input.
struct Measured {
    median: Duration,
    fastest: Duration,
    allocations: usize,
    allocated: usize,
    /// Above what was in use before the run.
    peak: usize,
    /// Bytes of output, as a check that both did the same work.
    output: usize,
}


/// Generate every request in `input` once, and the bytes written.
fn run(generate: Generate, input: &[GenerateRequest]) -> usize {
    input
        .iter()
        .map(|req| generate(req).map(|files| files.iter().map(|f| f.contents.len()).sum()).unwrap_or(0))
        .sum()
}

fn measure(generate: Generate, input: &[GenerateRequest]) -> Measured {
    for _ in 0..WARMUP {
        run(generate, input);
    }

    let mut times: Vec<Duration> = (0..RUNS)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(run(generate, input));
            start.elapsed()
        })
        .collect();
    times.sort();

    // Memory over one run of its own, so the timing loop's doesn't count.
    let before = (ALLOCATIONS.load(Relaxed), ALLOCATED.load(Relaxed), IN_USE.load(Relaxed));
    PEAK.store(before.2, Relaxed);
    let output = run(generate, input);

    Measured {
        median: times[RUNS / 2],
        fastest: times[0],
        allocations: ALLOCATIONS.load(Relaxed) - before.0,
        allocated: ALLOCATED.load(Relaxed) - before.1,
        peak: PEAK.load(Relaxed) - before.2,
        output,
    }
}


/// A fixture as the request the CLI would send for it, with the facts a
/// package that needs them gets (as `genco::compare` builds it).
fn request(fx: &Fixture) -> GenerateRequest {
    let wire_format = fx.wire_format.unwrap_or(DEFAULT_FORMAT).to_string();
    let mut req = GenerateRequest {
        mode: fx.mode,
        schemas: fx.schemas.clone(),
        package: PackageMeta { name: "conformance".into(), version: "0.0.0".into() },
        target: TargetLanguage { language: "rust".into(), version: comline_codegen_rust::LANG_VERSION.into() },
        wire_format: wire_format.clone(),
        external_std: fx.external_std,
        validate_on_decode: fx.validate_on_decode,
        async_api: fx.async_api,
        encodings: comline_codegen::encodings::official_for("rust"),
        facts: None,
        dependencies: fx.dependencies.iter().map(|d| d.to_string()).collect(),
        provenance: Default::default(),
    };

    if facts::needed_in(&req) {
        let own: Vec<_> = fx.schemas
            .iter()
            .filter(|(namespace, _)| !connections::is_dependency(req.packages(), namespace))
            .cloned()
            .collect();
        req.facts = Some(facts_for(&own, &wire_format));
    }

    req
}

/// Every fixture both generators accept.
fn corpus_requests() -> Vec<GenerateRequest> {
    corpus()
        .iter()
        .map(request)
        .filter(|req| trial::existing(req).is_ok() && trial::genco(req).is_ok())
        .collect()
}

/// `std`, as `xtask` generates it into `std-extra/`.
fn std_request() -> eyre::Result<GenerateRequest> {
    let mut sources = PackageSources::new().config(stdlib::manifest());
    for (namespace, source) in stdlib::schemas() {
        sources = sources.schema(namespace, source);
    }
    let context = sources.compile()?;

    let schemas = context
        .schema_contexts
        .iter()
        .filter_map(|sc| {
            let sc = sc.borrow();
            let units = sc.frozen_schema.borrow().clone()?;
            let rest = match sc.namespace.split_first() {
                Some((first, rest)) if first == "std" => rest,
                _ => &sc.namespace[..],
            };
            Some((rest.join("/"), units))
        })
        .collect();

    Ok(GenerateRequest {
        mode: Mode::Lib,
        schemas,
        package: PackageMeta { name: "comline_std".into(), version: "0.1.0".into() },
        target: TargetLanguage { language: "rust".into(), version: comline_codegen_rust::LANG_VERSION.into() },
        wire_format: "packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: false,
        encodings: comline_codegen::encodings::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
    })
}

/// One `lib` crate of `COPIES` copies of every single-schema fixture that
/// needs nothing from the package (no connection, no facts, no
/// dependencies), each copy under a namespace of its own.
fn synthetic_request() -> GenerateRequest {
    let mut schemas = Vec::new();
    for fx in corpus() {
        let req = request(&fx);
        let standalone = fx.schemas.len() == 1
            && fx.dependencies.is_empty()
            && !fx.async_api
            && !fx.external_std
            && req.facts.is_none()
            && connections::package_connection_among(&req.schemas, req.packages(), &req.encodings).ok().flatten().is_none()
            && trial::existing(&req).is_ok()
            && trial::genco(&req).is_ok();
        if !standalone {
            continue;
        }

        let (namespace, units) = &fx.schemas[0];
        for copy in 0..COPIES {
            let renamed = format!("{}_{copy}", namespace.replace('/', "_"));
            let units = units
                .iter()
                .map(|unit| match unit {
                    FrozenUnit::Name(_) => FrozenUnit::Name(renamed.clone()),
                    other => other.clone(),
                })
                .collect();
            schemas.push((format!("{}_{}", fx.name, renamed), units));
        }
    }

    GenerateRequest {
        mode: Mode::Lib,
        schemas,
        package: PackageMeta { name: "synthetic".into(), version: "0.0.0".into() },
        target: TargetLanguage { language: "rust".into(), version: comline_codegen_rust::LANG_VERSION.into() },
        wire_format: DEFAULT_FORMAT.into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: false,
        encodings: comline_codegen::encodings::official_for("rust"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
    }
}


fn kib(bytes: usize) -> String {
    format!("{:.1} KiB", bytes as f64 / 1024.0)
}

fn ms(d: Duration) -> String {
    format!("{:.3} ms", d.as_secs_f64() * 1000.0)
}


fn main() -> eyre::Result<()> {
    let synthetic = synthetic_request();
    for (name, req) in [("synthetic", &synthetic)] {
        trial::existing(req).map_err(|e| eyre::eyre!("existing refuses {name}: {e}"))?;
        trial::genco(req).map_err(|e| eyre::eyre!("genco refuses {name}: {e}"))?;
    }
    let std = std_request()?;
    let corpus = corpus_requests();

    let inputs: [(String, Vec<GenerateRequest>); 3] = [
        (format!("conformance corpus ({} requests)", corpus.len()), corpus),
        (format!("std ({} schemas)", std.schemas.len()), vec![std]),
        (format!("synthetic ({} schemas)", synthetic.schemas.len()), vec![synthetic]),
    ];
    let generators: [(&str, Generate); 2] = [("existing", trial::existing), ("genco", trial::genco)];

    println!("| Input | Generator | Median | Fastest | Allocations | Allocated | Peak in use | Output |");
    println!("|---|---|---:|---:|---:|---:|---:|---:|");
    for (input, requests) in &inputs {
        for (generator, generate) in generators {
            let m = measure(generate, requests);
            println!(
                "| {input} | {generator} | {} | {} | {} | {} | {} | {} |",
                ms(m.median), ms(m.fastest), m.allocations, kib(m.allocated), kib(m.peak), kib(m.output)
            );
        }
    }

    Ok(())
}
