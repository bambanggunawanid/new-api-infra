#!/usr/bin/env bash
# Compares the old gateway with our server under the same load: crates/bench/compare.sh [runs of each, usually 3]
# About 10 minutes on a calm machine. The result is target/bench/compare.md.
#
# The old gateway's program comes out of its image ($OLD_IMAGE) or out of a container that has it ($OLD_CONTAINER); neither is
# started or changed. Its own database is made anew for this.
#
# BENCH_TLS=1 lets both reach the model over TLS and HTTP/2, as they reach the real ones; usually it is plain HTTP.
# BENCH_AWAKE=0 lets the processors sleep between requests, as they do on a quiet server; the goal is meant for processors that
# are awake.
# BENCH_DOORS=direct,new leaves the old gateway out and needs neither its image nor its container (usually direct,old,new).
# BENCH_SECONDS=2 makes the runs shorter (usually 5), and BENCH_PATIENCE=60 waits longer for other programs on this machine to
# be quiet (usually 15).
BENCH_PRIORITY=${BENCH_PRIORITY:-real-time}
source "$(dirname "${BASH_SOURCE[0]}")/programs.sh"

old=$out/old-gateway
if [[ ",${BENCH_DOORS:-old}," != *,old,* ]]; then
  old=/bin/false # nobody starts it
elif [ ! -x "$old" ]; then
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
# A processor with nothing to do falls asleep, and waking it costs up to a millisecond, above all in a virtual machine. So the
# same program looks slower on a quiet machine than on a busy one. Loops that only take what nobody wants keep them awake.
if [ "${BENCH_AWAKE:-1}" = 1 ] && chrt -i 0 true 2>/dev/null; then
  loops=()
  for core in $(seq 0 $(($(nproc) - 1))); do
    chrt -i 0 taskset -c "$core" sh -c 'while :; do :; done' &
    loops+=($!)
  done
  trap 'kill "${loops[@]}" 2>/dev/null || true' EXIT
  BENCH_ABOUT="$BENCH_ABOUT The processors are kept awake, so 'others' includes them."
  # They count as programs of others, so there is nothing to wait for.
  export BENCH_PATIENCE=${BENCH_PATIENCE:-0}
fi
[ "${BENCH_TLS:-}" != 1 ] || BENCH_ABOUT="$BENCH_ABOUT Both reach the model over TLS."
echo "$BENCH_ABOUT"
bench compare "${1:-3}"
rm -rf "$TMPDIR"
