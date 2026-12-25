#!/usr/bin/env bash
# Packs the desktop app for Linux: a package for Debian and Ubuntu, an AppImage for all others, and an archive.
#
#   deploy/dist/desktop/linux.sh <program> <version> <x86_64|aarch64> <website> <folder for the files>
#
# Needs dpkg-deb, and mksquashfs for the AppImage. An AppImage is a small start program with a compressed folder behind it.
# That start program comes from another project, so it is taken only with the checksum in appimage-runtime.sums; without
# a line there for this processor the AppImage is left out, and the script says so.
set -Eeuo pipefail

(( $# == 5 )) || { sed -n '4p' "${BASH_SOURCE[0]}" | sed 's/^# *//' >&2; exit 2; }
program="$(realpath "$1")" version="$2" processor="$3" site="${4%/}"
mkdir -p "$5"
out="$(realpath "$5")" here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
id=com.blanceai.desktop
die() { echo "linux.sh: $*" >&2; exit 1; }
[[ "${version}" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || die "'${version}' is not a version such as 1.2.3"
[[ "${site}" == https://* ]] || die "the website must start with https://"
case "${processor}" in
  x86_64) package=amd64 ;;
  aarch64) package=arm64 ;;
  *) die "'${processor}' is neither x86_64 nor aarch64" ;;
esac
name="blance-desktop-${version}-linux-${processor}"
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
umask 022

# One folder as it lies on the disk; both kinds of package begin with it. Files carry the app id, so that the system
# connects them with the window.
tree="${work}/tree"
install -D -m 0755 "${program}" "${tree}/usr/bin/blance-desktop"
install -D -m 0644 "${here}/../linux/${id}.desktop" "${tree}/usr/share/applications/${id}.desktop"
install -D -m 0644 "${here}/icon.png" "${tree}/usr/share/icons/hicolor/512x512/apps/${id}.png"
fonts="${here}/../../../crates/desktop/assets/fonts"
for licence in "${fonts}"/*.txt; do
  install -D -m 0644 "${licence}" "${tree}/usr/share/doc/blance-desktop/$(basename "${licence}")"
done

tar --owner=0 --group=0 -czf "${out}/${name}.tar.gz" -C "${tree}/usr/bin" blance-desktop

deb="${work}/deb"
cp -R "${tree}" "${deb}"
mkdir -p "${deb}/DEBIAN"
cat > "${deb}/DEBIAN/control" <<TEXT
Package: blance-desktop
Version: ${version/-/\~}
Architecture: ${package}
Maintainer: BlanceAI <support@${site#https://}>
Installed-Size: $(du -sk "${tree}" | cut -f 1)
Depends: libc6 (>= 2.35), libfontconfig1, libfreetype6, libxkbcommon0, libxkbcommon-x11-0, libxcb1
Recommends: libvulkan1, gnome-keyring | kwalletmanager
Section: net
Priority: optional
Homepage: ${site}
Description: Desktop app for BlanceAI
 Chat with AI models and watch your credit in rupiah.
TEXT
dpkg-deb --root-owner-group -Zxz --build "${deb}" "${out}/${name}.deb" > /dev/null

runtime="$(sed -n "s|^\([0-9a-f]\{64\}\)  ${processor}  \(https://.*\)$|\1 \2|p" "${here}/appimage-runtime.sums")"
if [[ -z "${runtime}" ]]; then
  echo "::notice::No AppImage for ${processor}: appimage-runtime.sums has no line for it."
else
  read -r sum address <<< "${runtime}"
  curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "${work}/runtime" "${address}"
  echo "${sum}  ${work}/runtime" | sha256sum --check --strict --quiet || die "the start program of the AppImage has another checksum"
  app="${work}/app"
  cp -R "${tree}" "${app}"
  ln -s usr/bin/blance-desktop "${app}/AppRun"
  cp "${app}/usr/share/applications/${id}.desktop" "${app}/usr/share/icons/hicolor/512x512/apps/${id}.png" "${app}/"
  ln -s "${id}.png" "${app}/.DirIcon"
  mksquashfs "${app}" "${work}/files" -root-owned -noappend -comp zstd -quiet -no-progress
  cat "${work}/runtime" "${work}/files" > "${out}/${name}.AppImage"
  chmod 0755 "${out}/${name}.AppImage"
fi
ls -l "${out}"
