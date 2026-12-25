#!/usr/bin/env bash
# Builds the image from finished programs.
#
#   deploy/image/build.sh <name:tag> <folder with blance-server, blance-bot, blancectl> [options for docker build]
#
# CI and a developer use the same script. Afterwards it looks into the image: right processor, no test build, no
# settings file, all files of the kit.
set -Eeuo pipefail

name="${1:-}" programs="${2:-}"
[[ -n "${name}" && -d "${programs}" ]] || { sed -n '4p' "${BASH_SOURCE[0]}" | sed 's/^# *//' >&2; exit 2; }
shift 2
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
die() { echo "build: $*" >&2; exit 1; }

case "${TARGET_ARCH:-$(uname -m)}" in
  aarch64|arm64) platform=linux/arm64 machine=AArch64 ;;
  x86_64|amd64)  platform=linux/amd64 machine=X86-64 ;;
  *) die "no image for this processor" ;;
esac

for program in blance-server blance-bot blancectl; do
  [[ -x "${programs}/${program}" ]] || die "${programs}/${program} is missing. Build it: cargo build --release -p blance-server -p blance-bot -p blance-ctl"
  grep -q "Machine:.*${machine}" <<< "$(readelf -h "${programs}/${program}")" || die "${program} is not built for ${platform}"
  # The base brings glibc 2.41 and the machine 2.39. A program that wants more would not start there.
  newest="$(readelf --version-info "${programs}/${program}" | grep -oE 'GLIBC_[0-9.]+' | sort -uV | tail -n 1)"
  [[ "$(printf '%s\nGLIBC_2.39\n' "${newest:-GLIBC_2.0}" | sort -V | tail -n 1)" == GLIBC_2.39 ]] || die "${program} needs ${newest}, newer than Ubuntu 24.04 has"
  # Test builds can change the clock and the addresses of providers. The words are those of `cargo xtask sealed`.
  if grep -qaF -e TEST_CLOCK_FILE -e TEST_LOOPBACK_PROVIDERS -e ready-file "${programs}/${program}"; then
    die "${program} was built with the feature \"testing\""
  fi
  cp "${programs}/${program}" "${work}/"
done

runbook="${root}/docs/RUNBOOK.md"
if ! grep -q "blancectl deploy" "${runbook}"; then die "${runbook} is the one of the old kit. Its commands do not exist any more"; fi
mkdir -p "${work}/kit/docs"
cp -R "${root}"/deploy/{compose,systemd,host} "${root}/Makefile" "${root}/.env.example" "${work}/kit/"
cp "${runbook}" "${work}/kit/docs/"
rm -rf "${work}"/kit/compose/*/live
chmod -R u=rwX,go=rX "${work}/kit"

docker build --platform "${platform}" --file "${root}/deploy/image/Dockerfile" --tag "${name}" --provenance=false "$@" "${work}"

# Look inside, without starting anything.
id="$(docker create --platform "${platform}" --network none "${name}")"
docker export "${id}" | tar -tf - > "${work}/list"
docker rm "${id}" > /dev/null
for file in blance-server blance-bot blancectl kit/compose/compose.yml kit/compose/edge/nginx.conf kit/compose/ops/nginx.conf \
  kit/compose/litestream.yml kit/systemd/blance-backup.timer kit/host/bootstrap.sh kit/Makefile kit/.env.example kit/docs/RUNBOOK.md; do
  grep -qx "${file}" "${work}/list" || die "the image lacks /${file}"
done
if grep -E '(^|/)(\.env|core\.env|bot\.env|.*\.db)$|(^|/)bin/(sh|bash)$' "${work}/list"; then die "the image holds something it must not"; fi
echo "image: ${name}, ${platform}, $(( $(docker image inspect --format '{{.Size}}' "${name}") / 1048576 )) MB"
