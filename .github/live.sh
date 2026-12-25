#!/usr/bin/env bash
# Runs tests with a whole machine from what `cargo xtask live --pack` has built elsewhere.
#   .github/live.sh <file> [options for cargo nextest run]
set -Eeuo pipefail

file="${1:?name the file from: cargo xtask live --pack}"
shift
folder="$(mktemp -d)"
trap 'rm -rf "${folder}"' EXIT
tar -C "${folder}" -xf "${file}"
export BLANCE_LIVE_PROGRAMS="${folder}/live-programs"
cargo nextest run --archive-file "${folder}/tests.tar.zst" --workspace-remap "$PWD" --profile live "$@"
