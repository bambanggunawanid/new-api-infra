#!/usr/bin/env bash
# Compares the old gateway with our server under the same load: crates/bench/compare.sh [runs of each, usually 3]
# About 10 minutes on a calm machine. The result is target/bench/compare.md.
#
# The old gateway's program comes out of its image ($OLD_IMAGE) or out of a container that has it ($OLD_CONTAINER); neither is
# started or changed. Its own database is made anew for this.
#
# BENCH_TLS=1 lets both reach the model over TLS and HTTP/2, as they reach the real ones; usually it is plain HTTP.
# BENCH_DOORS=new measures only one side (direct,old,new), BENCH_SECONDS=2 makes the runs shorter (usually 5), and
# BENCH_PATIENCE=60 waits longer for other programs on this machine to be quiet (usually 15).
BENCH_PRIORITY=${BENCH_PRIORITY:-real-time}
source "$(dirname "${BASH_SOURCE[0]}")/programs.sh"

old=$out/old-gateway
if [ ! -x "$old" ]; then
  if [ -n "${OLD_IMAGE:-}" ]; then
    box=$(docker create "$OLD_IMAGE")
    docker cp -q "$box:/new-api" "$old"
    docker rm "$box" >/dev/null
  else
    docker cp -q "${OLD_CONTAINER:-newapi}:/new-api" "$old"
  fi
fi
wrap old-gateway "$old"
export OLD_GATEWAY=$out/bin/old-gateway

BENCH_ABOUT=$(about)
export BENCH_ABOUT
[ "${BENCH_TLS:-}" != 1 ] || BENCH_ABOUT="$BENCH_ABOUT Both reach the model over TLS."
echo "$BENCH_ABOUT"
bench compare "${1:-3}"
rm -rf "$TMPDIR"
