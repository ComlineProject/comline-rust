# Published reports

This branch is written by CI only; don't push to it by hand. It holds the
latest verification reports of `main`, which the Comline Observatory reads:

- `rust-codegen.claims.json`: the generator's conformance claims against the
  specification's `codegen.json` (`features.json` on `main`, with the commit
  it measured), from `.github/workflows/reports.yml` on every push to `main`.
  Format: langsframew's claims report. Its versions before 2026-12-21 were
  backfilled once from `features.json`'s history on `main`, converted from
  the generator shape langsframew no longer reads.
- `rust-codegen.size.json`: bytes and gzip bytes of the generator as a release
  ships it (`comline-gen-rust.wasm`, without its symbols), from the same
  workflow, as the next three.
- `rust-codegen.coverage.json`: line and function coverage of the generator's
  own tests.
- `rust-codegen.compile.json`: how long a clean native release build of the
  generator takes, its dependencies included.
- `rust-codegen.bench.json`: the instructions the generator, built natively,
  takes to generate each fixture of the conformance corpus.

Each report names the `main` commit it measured. Every publish is one commit
here, so `git log -- rust-codegen.claims.json` is the series. The publishing
step is langsframew's `publish-report` action.
