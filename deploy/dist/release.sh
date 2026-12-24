#!/usr/bin/env bash
# Describes one release of the programs for customers.
#
#   deploy/dist/release.sh <version> <address of its folder> <website> <folder with the finished files>
#
# Reads the files  blance-<version>-<system>-<processor>.<kind>  and  blance-desktop-<version>-...  and writes beside them:
#   SHA256SUMS      checksums, one line for each file
#   stable.json     what the website reads: version, address, every file with checksum, size and whether it is signed
#   blance.rb       formula for our Homebrew tap
#   blance.json     manifest for our Scoop bucket
# A file "<name>.unsigned" beside a program says that its maker's certificate was missing. It is read and removed.
set -Eeuo pipefail

(( $# == 4 )) || { sed -n '4p' "${BASH_SOURCE[0]}" | sed 's/^# *//' >&2; exit 2; }
version="$1" base="${2%/}" site="${3%/}"
cd "$4"
die() { echo "release: $*" >&2; exit 1; }
[[ "${version}" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || die "'${version}' is not a version such as 1.2.3"
[[ "${base}" == https://* && "${site}" == https://* ]] || die "both addresses must start with https://"

shopt -s nullglob
files=(blance-*)
(( ${#files[@]} )) || die "there are no files here"
rm -f SHA256SUMS stable.json blance.rb blance.json

list='[]'
for file in "${files[@]}"; do
  [[ "${file}" != *.unsigned ]] || continue
  [[ "${file}" =~ ^blance(-desktop)?-${version//./\\.}-(linux|macos|windows)-(x86_64|aarch64|universal)(-setup)?\.(tar\.gz|zip|deb|rpm|AppImage|dmg|exe)$ ]] \
    || die "'${file}' does not follow the names at the top of this script"
  program=cli; [[ -z "${BASH_REMATCH[1]}" ]] || program=desktop
  signed=true; [[ ! -e "${file}.unsigned" ]] || signed=false
  list="$(jq --compact-output --arg name "${file}" --arg program "${program}" --arg system "${BASH_REMATCH[2]}" --arg processor "${BASH_REMATCH[3]}" \
    --arg kind "${BASH_REMATCH[5]}" --arg sha256 "$(sha256sum "${file}" | cut -d ' ' -f 1)" --argjson size "$(stat -c %s "${file}")" --argjson signed "${signed}" \
    '. + [{name: $name, program: $program, system: $system, processor: $processor, kind: $kind, sha256: $sha256, size: $size, signed: $signed}]' <<< "${list}")"
done
rm -f ./*.unsigned
jq -r '.[] | "\(.sha256)  \(.name)"' <<< "${list}" > SHA256SUMS
jq --arg version "${version}" --arg base "${base}" --arg at "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  '{version: $version, at: $at, base: $base, files: .}' <<< "${list}" > stable.json

# sum SYSTEM PROCESSOR KIND: checksum of the command line program, or nothing
sum() { jq -r --arg s "$1" --arg p "$2" --arg k "$3" '.[] | select(.program == "cli" and .system == $s and .processor == $p and .kind == $k) | .sha256' <<< "${list}"; }
file() { echo "blance-${version}-$1-$2.$3"; }

mac="$(sum macos universal tar.gz)" linux_arm="$(sum linux aarch64 tar.gz)" linux_intel="$(sum linux x86_64 tar.gz)"
if [[ -n "${mac}" && -n "${linux_arm}" && -n "${linux_intel}" ]]; then
  cat > blance.rb <<TEXT
class Blance < Formula
  desc "Command-line client for BlanceAI: ask models, manage keys, see the balance"
  homepage "${site}"
  version "${version}"

  on_macos do
    url "${base}/$(file macos universal tar.gz)"
    sha256 "${mac}"
  end

  on_linux do
    on_arm do
      url "${base}/$(file linux aarch64 tar.gz)"
      sha256 "${linux_arm}"
    end
    on_intel do
      url "${base}/$(file linux x86_64 tar.gz)"
      sha256 "${linux_intel}"
    end
  end

  def install
    bin.install "blance"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/blance --version")
  end
end
TEXT
fi

win_intel="$(sum windows x86_64 zip)" win_arm="$(sum windows aarch64 zip)"
if [[ -n "${win_intel}" && -n "${win_arm}" ]]; then
  jq --null-input --arg version "${version}" --arg site "${site}" --arg intel "${base}/$(file windows x86_64 zip)" --arg intel_sum "${win_intel}" \
    --arg arm "${base}/$(file windows aarch64 zip)" --arg arm_sum "${win_arm}" \
    '{version: $version, description: "Command-line client for BlanceAI: ask models, manage keys, see the balance", homepage: $site,
      license: "Proprietary", architecture: {"64bit": {url: $intel, hash: $intel_sum}, arm64: {url: $arm, hash: $arm_sum}}, bin: "blance.exe"}' > blance.json
fi
cat SHA256SUMS
