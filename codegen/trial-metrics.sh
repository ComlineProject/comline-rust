#!/usr/bin/env bash
# The measurements of generation#162 that aren't timing: lines of code, the
# string-building sites, dependencies, the WASI module's size and build time,
# for each generator built alone. Prints a Markdown table.
#
#   codegen/trial-metrics.sh            # from the workspace root
#
# Builds go to their own target directories under $TRIAL_TARGET (default
# target/trial), so they start clean and don't disturb the usual one.
set -euo pipefail

cd "$(dirname "$0")/.."
root=${TRIAL_TARGET:-target/trial}
src=codegen/src

# Each generator's own files: what only it builds. `ident`, `message` and
# `deps_pin` are shared and counted for neither.
existing=("$src/generator.rs" "$src/bounds.rs" "$src/names.rs" "$src/validate.rs")
mapfile -t genco < <(find "$src/genco" -name '*.rs' ! -name compare.rs | sort)

# Lines of code: no blank lines, no comment-only lines, nothing from the
# first `#[cfg(test)]` on (each file's tests sit at its end).
loc() {
    for f in "$@"; do
        awk '/^#\[cfg\(test\)\]/{exit} !/^[[:space:]]*($|\/\/)/{n++} END{print n+0}' "$f"
    done | awk '{s+=$1} END{print s}'
}

# Places that build text by hand.
sites() {
    cat "$@" | grep -oE 'format!|push_str|\+= *(&|")|writeln!|write!' | wc -l
}

deps() {
    cargo tree -q -e normal -p comline-codegen-rust --no-default-features --features "$1" --prefix none \
        | sed 's/ (\*)//' | sort -u | wc -l
}

# Seconds for a clean release build of the generator's binary, then for a
# rebuild after touching the crate (its own code alone).
build_times() {
    local target="$root/$1"
    rm -rf "$target"
    local start=$SECONDS
    cargo build -q --release -p comline-codegen-rust --bin comline-gen-rust \
        --no-default-features --features "$1" --target-dir "$target"
    local clean=$((SECONDS - start))
    touch "$src/lib.rs"
    start=$SECONDS
    cargo build -q --release -p comline-codegen-rust --bin comline-gen-rust \
        --no-default-features --features "$1" --target-dir "$target"
    echo "$clean s | $((SECONDS - start)) s"
}

wasm_size() {
    local target="$root/$1-wasm"
    cargo build -q --release -p comline-codegen-rust --bin comline-gen-rust \
        --no-default-features --features "$1" --target wasm32-wasip1 --target-dir "$target"
    local bytes
    bytes=$(stat -c %s "$target/wasm32-wasip1/release/comline-gen-rust.wasm")
    awk -v b="$bytes" 'BEGIN{printf "%.1f KiB", b/1024}'
}

echo "| Generator | Files | Lines of code | String-building sites | Crates in the dependency tree | Clean build \| rebuild | .wasm size |"
echo "|---|---:|---:|---:|---:|---:|---:|"
echo "| existing | ${#existing[@]} | $(loc "${existing[@]}") | $(sites "${existing[@]}") | $(deps existing) | $(build_times existing) | $(wasm_size existing) |"
echo "| genco | ${#genco[@]} | $(loc "${genco[@]}") | $(sites "${genco[@]}") | $(deps genco) | $(build_times genco) | $(wasm_size genco) |"
