#!/usr/bin/env bash
# Builds everything with coverage counters and overflow checks, and starts the fuzzer.
#
# This does what cargo-fuzz does, but works with a stable compiler.
set -euo pipefail
cd "$(dirname "$0")/../.."

flags=(
    -Cpasses=sancov-module
    -Cllvm-args=-sanitizer-coverage-level=3
    -Cllvm-args=-sanitizer-coverage-inline-8bit-counters
    -Coverflow-checks=on
    -Cdebug-assertions=on
    # Makes claxon ignore checksums, which hide most of its code from random changes.
    --cfg=fuzzing
)
host=$(rustc -vV | sed -n 's/^host: //p')
# With an explicit target, build scripts are compiled without these flags.
RUSTFLAGS="${flags[*]}" exec cargo run --release --locked --quiet -p crab-fuzz \
    --target "$host" --target-dir target/fuzz/build -- "$@"
