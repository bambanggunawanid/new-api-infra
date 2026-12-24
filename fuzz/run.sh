#!/usr/bin/env bash
# Looks for texts that break a parser: fuzz/run.sh <what> [seconds]; what is one of the names in src/main.rs.
# A text that breaks something is written to fuzz/found/. Make a small test of it in the crate that it breaks.
# CARGO names another cargo, such as a wrapper. SKIP_BUILD=1 takes the program that is there.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
what="$1" seconds="${2:-60}"
host="$(rustc -vV | sed -n 's/^host: //p')"
# What cargo-fuzz passes to the compiler, without the parts that need an unfinished one.
if [[ -z "${SKIP_BUILD:-}" ]]; then
  RUSTFLAGS="--cfg fuzzing -Cpasses=sancov-module -Cllvm-args=-sanitizer-coverage-level=4 \
-Cllvm-args=-sanitizer-coverage-inline-8bit-counters -Cllvm-args=-sanitizer-coverage-pc-table \
-Cllvm-args=-sanitizer-coverage-trace-compares -Ccodegen-units=1" ${CARGO:-cargo} build --release --target "${host}"
fi
mkdir -p "corpus/${what}" found
FUZZ="${what}" "${CARGO_TARGET_DIR:-target}/${host}/release/blance-fuzz" -max_total_time="${seconds}" \
  -max_len="${MAX_LEN:-4096}" -timeout=10 -rss_limit_mb=2048 -artifact_prefix=found/ "corpus/${what}" "seeds/${what}"
