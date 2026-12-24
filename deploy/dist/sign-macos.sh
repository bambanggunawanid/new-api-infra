#!/usr/bin/env bash
# Signs the programs for macOS and packs them, only with tools of Apple:
#
#   deploy/dist/sign-macos.sh <folder with blance and maybe BlanceAI.app> <version> <folder for the results>
#
# Certificate and account come from APPLE_CERTIFICATE (a .p12 file in base64), APPLE_CERTIFICATE_PASSWORD, APPLE_IDENTITY,
# APPLE_ID, APPLE_PASSWORD and APPLE_TEAM_ID. Without a certificate the command line is packed as it is, with a mark for
# release.sh, and the desktop app is left out, because macOS would block it.
set -Eeuo pipefail

programs="$1" version="$2" out="$3"
archive="${out}/blance-${version}-macos-universal.tar.gz"

if [[ -z "${APPLE_CERTIFICATE:-}" ]]; then
  echo "::notice::macOS: no Apple certificate. install.sh works; a file loaded with the browser is blocked at first, and there is no desktop app."
  touch "${archive}.unsigned"
  tar -czf "${archive}" -C "${programs}" blance
  exit 0
fi

work="$(mktemp -d)"
keychain="${work}/sign.keychain"
trap 'security delete-keychain "${keychain}" 2> /dev/null || true; rm -rf "${work}"' EXIT
password="$(openssl rand -hex 16)"
security create-keychain -p "${password}" "${keychain}"
security unlock-keychain -p "${password}" "${keychain}"
base64 --decode <<< "${APPLE_CERTIFICATE}" > "${work}/sign.p12"
security import "${work}/sign.p12" -k "${keychain}" -P "${APPLE_CERTIFICATE_PASSWORD}" -T /usr/bin/codesign
rm "${work}/sign.p12"
security set-key-partition-list -S apple-tool:,apple: -s -k "${password}" "${keychain}" > /dev/null
security list-keychains -d user -s "${keychain}"

sign() { codesign --force --options runtime --timestamp --sign "${APPLE_IDENTITY}" "$1"; }
# Apple looks at the file and remembers it.
ask_apple() { xcrun notarytool submit "$1" --wait --apple-id "${APPLE_ID}" --password "${APPLE_PASSWORD}" --team-id "${APPLE_TEAM_ID}"; }

sign "${programs}/blance"
ditto -c -k "${programs}/blance" "${work}/blance.zip"
ask_apple "${work}/blance.zip"
tar -czf "${archive}" -C "${programs}" blance

app="$(find "${programs}" -maxdepth 1 -name '*.app')"
[[ -n "${app}" ]] || exit 0
sign "${app}"
mkdir "${work}/disk"
ditto "${app}" "${work}/disk/$(basename "${app}")"
ln -s /Applications "${work}/disk/Applications"
image="${out}/blance-desktop-${version}-macos-universal.dmg"
hdiutil create -volname "$(basename "${app}" .app)" -srcfolder "${work}/disk" -format UDZO "${image}"
codesign --force --timestamp --sign "${APPLE_IDENTITY}" "${image}"
ask_apple "${image}"
# So that the first start works without a network.
xcrun stapler staple "${image}"
