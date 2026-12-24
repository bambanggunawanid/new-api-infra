#!/usr/bin/env bash
# Compares the lines that tests reach with the least each crate must have.
#   .github/coverage.sh <file from: cargo llvm-cov ... --json --summary-only> <crates whose tests have run>
set -Eeuo pipefail

report="${1:?name the file of cargo llvm-cov}"
# Where a mistake costs money: 90 %. Other libraries: 80 %. Programs are covered by the end-to-end tests.
declare -A least
for crate in money wire store pay relay; do least["${crate}"]=90; done
for crate in common vault shapes tiles markdown ui accounts views web site ops api client; do least["${crate}"]=80; done

shift
(( $# > 0 )) || { echo "name the crates" >&2; exit 2; }
# The tests of one crate also run through others. Those have a turn of their own.
for crate in "${!least[@]}"; do [[ " $* " == *" ${crate} "* ]] || unset "least[${crate}]"; done

failed=0
while read -r crate covered count; do
  [[ -n "${least[${crate}]:-}" ]] || continue
  percent=$(( covered * 1000 / count ))
  if (( percent >= least["${crate}"] * 10 )); then mark=ok; else mark=LOW failed=1; fi
  printf '%-4s %-10s %3d.%d %%  (at least %d %%, %d of %d lines)\n' \
    "${mark}" "${crate}" $(( percent / 10 )) $(( percent % 10 )) "${least[${crate}]}" "${covered}" "${count}"
  unset "least[${crate}]"
done < <(jq -r '[.data[0].files[] | select(.filename | test("/crates/[^/]+/src/")) | {crate: (.filename | capture("/crates/(?<c>[^/]+)/src/").c), lines: .summary.lines}]
  | group_by(.crate)[] | "\(.[0].crate) \(map(.lines.covered) | add) \(map(.lines.count) | add)"' "${report}" | awk '$3 > 0')
for crate in "${!least[@]}"; do echo "none ${crate}: no lines were counted"; failed=1; done
if (( failed )); then echo "Write tests for the crates marked LOW." >&2; fi
exit "${failed}"
