#!/usr/bin/env bash
# Packs the desktop app for macOS: an app in a disk image.
#
#   deploy/dist/desktop/macos.sh <program> <version> <folder for the files>
#
# With APPLE_IDENTITY (and its certificate in a keychain of this machine) the app is signed for other computers, and with
# APPLE_ID, APPLE_PASSWORD and APPLE_TEAM_ID Apple is asked to look at it. Without them it gets the signature that every
# program on a Mac with Apple's own processor needs, which says nothing about the maker, and a file "<name>.unsigned" is
# written beside it: macOS then stops the first start, and the customer has to allow it in System Settings.
set -euo pipefail

(( $# == 3 )) || { sed -n '4p' "${BASH_SOURCE[0]}" | sed 's/^# *//' >&2; exit 2; }
program="$1" version="$2" out="$3"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
identity="${APPLE_IDENTITY:-}"
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
mkdir -p "${out}"
image="${out}/blance-desktop-${version}-macos-universal.dmg"

app="${work}/image/BlanceAI.app"
mkdir -p "${app}/Contents/MacOS" "${app}/Contents/Resources" "${work}/icon.iconset"
cp "${program}" "${app}/Contents/MacOS/blance-desktop"
chmod 0755 "${app}/Contents/MacOS/blance-desktop"
cp "${here}"/../../../crates/desktop/assets/fonts/*.txt "${app}/Contents/Resources/"
for size in 16 32 128 256; do
  sips -z "${size}" "${size}" "${here}/icon.png" --out "${work}/icon.iconset/icon_${size}x${size}.png" > /dev/null
  sips -z $((size * 2)) $((size * 2)) "${here}/icon.png" --out "${work}/icon.iconset/icon_${size}x${size}@2x.png" > /dev/null
done
iconutil --convert icns --output "${app}/Contents/Resources/icon.icns" "${work}/icon.iconset"
cat > "${app}/Contents/Info.plist" <<TEXT
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>com.blanceai.desktop</string>
  <key>CFBundleName</key><string>BlanceAI</string>
  <key>CFBundleDisplayName</key><string>BlanceAI</string>
  <key>CFBundleExecutable</key><string>blance-desktop</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version%%-*}</string>
  <key>CFBundleVersion</key><string>${version%%-*}</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
TEXT
plutil -lint "${app}/Contents/Info.plist"

if [[ -n "${identity}" ]]; then
  codesign --force --options runtime --timestamp --sign "${identity}" "${app}"
else
  codesign --force --sign - "${app}"
fi
codesign --verify --strict "${app}"
ln -s /Applications "${work}/image/Applications"
hdiutil create -volname BlanceAI -srcfolder "${work}/image" -format UDZO -ov "${image}" > /dev/null
if [[ -n "${identity}" && -n "${APPLE_ID:-}" ]]; then
  codesign --force --timestamp --sign "${identity}" "${image}"
  xcrun notarytool submit "${image}" --wait --apple-id "${APPLE_ID}" --password "${APPLE_PASSWORD}" --team-id "${APPLE_TEAM_ID}"
  xcrun stapler staple "${image}"
else
  touch "${image}.unsigned"
  echo "::notice::macOS: the app is not signed for other computers. macOS stops its first start until the customer allows it."
fi
