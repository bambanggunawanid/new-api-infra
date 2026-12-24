#!/usr/bin/env bash
# Looks for leaks: crates/bench/soak.sh [requests, usually 300000 [minutes]]
# Two servers on one database, requests of all kinds, a third of the customers leaves early. The curve is target/bench/soak.md.
#
# Without minutes the requests come as fast as they are answered. `soak.sh 1000000 60` spreads them over an hour, so that
# everything has its turn that happens only now and then: connections are renewed after ten minutes, some jobs run once an hour.
source "$(dirname "${BASH_SOURCE[0]}")/programs.sh"
BENCH_ABOUT=$(about)
export BENCH_ABOUT
echo "$BENCH_ABOUT"
bench soak "${1:-300000}" "${2:-0}"
rm -rf "$TMPDIR"
