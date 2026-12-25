#!/usr/bin/env bash
# Sourced by compare.sh and soak.sh: builds the release programs and gives each side its processor cores.
#
# The gateway under test gets the cores in $GATEWAY_CORES (2,3), customers and the stand-in for the model get $BENCH_CORES (0,1).
# Where that is allowed, compare.sh gives both gateways and the customers the same real-time priority: then programs of others
# on this machine cannot keep them waiting for a processor, and the numbers repeat. It takes the machine from everybody else for
# seconds at a time. BENCH_PRIORITY=nice only asks to be preferred. soak.sh measures no times and asks for nothing.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
target=${CARGO_TARGET_DIR:-$root/target}
out=${BENCH_OUT:-$target/bench}
if [ "$(nproc)" -ge 4 ]; then
  bench_cores=${BENCH_CORES:-0,1} gateway_cores=${GATEWAY_CORES:-2,3}
else
  # Too few to divide them: they share all. Enough to look for leaks, not to compare times.
  all=0-$(($(nproc) - 1))
  bench_cores=${BENCH_CORES:-$all} gateway_cores=${GATEWAY_CORES:-$all}
fi
export BENCH_OUT=$out
# The database must be on the real disk, not in memory.
export TMPDIR=${BENCH_TMP:-$out/tmp}
rm -rf "$TMPDIR"
mkdir -p "$out/bin" "$TMPDIR"

# The release build as customers get it, with one difference: it may talk to a model on this machine (feature `testing`).
# Names of functions stay in, for the profiler; the code is the same.
export CARGO_PROFILE_RELEASE_STRIP=none CARGO_PROFILE_RELEASE_DEBUG=line-tables-only
( cd "$root" && ${CARGO:-cargo} build --release -p blance-server -p blance-bench --bins --features blance-server/testing )

faster=()
priority='the usual priority'
if [ "${BENCH_PRIORITY:-}" = real-time ] && chrt -r 1 true 2>/dev/null; then
  faster=(chrt -r 1) priority='real-time priority' BENCH_REAL_TIME=1
  export BENCH_REAL_TIME
elif [ "${BENCH_PRIORITY:-}" = nice ] && nice -n -5 true 2>/dev/null; then
  faster=(nice -n -5) priority='a raised priority (nice -5)'
fi

# wrap <name> <program>: a program of that name that runs on the cores of the gateway.
wrap() {
  printf '#!/bin/sh\nexec %s taskset -c %s %q "$@"\n' "${faster[*]}" "$gateway_cores" "$2" >"$out/bin/$1"
  chmod +x "$out/bin/$1"
}
wrap blance-server "$target/release/blance-server"
touch "$out/bin/blance-e2e.built"
export BLANCE_BIN_DIR=$out/bin

bench() { "${faster[@]}" taskset -c "$bench_cores" "$target/release/blance-bench" "$@"; }

about() {
  echo "Machine: $(sed -n 's/^model name.*: //p' /proc/cpuinfo | head -1), $(nproc) cores, $(free -g | awk '/^Mem/{print $2}') GB, Linux $(uname -r)"
  echo "Gateway on the cores $gateway_cores, customers and the model's stand-in on $bench_cores, all with $priority. Database on $(df --output=source,fstype "$TMPDIR" | tail -1)."
  echo "Server: $(cd "$root" && git describe --always --dirty). $(date -u +%FT%TZ), load $(cut -d' ' -f1-3 /proc/loadavg)."
}
