#!/bin/sh
# Installs the command line program `blance` into your own folder. No password is needed.
#
#   curl --proto '=https' --tlsv1.2 -fsSL @SITE@/install.sh | sh
#   curl --proto '=https' --tlsv1.2 -fsSL @SITE@/install.sh | sh -s -- --uninstall
#
# BLANCE_BIN=/another/folder chooses another place than ~/.local/bin.
# The version and the checksums below were written into this file by the website, from a file that we sign.
set -eu

version='@VERSION@'
base='@BASE@'
# checksum, two spaces, file name
sums='@SUMS@'

say() { printf '%s\n' "$*"; }
stop() { printf 'Not installed: %s\n' "$*" >&2; exit 1; }

checksum() {
  if command -v sha256sum > /dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d ' ' -f 1
}

uninstall() {
  if [ ! -e "$bin/blance" ]; then say "There is no blance in $bin."; return; fi
  rm -f "$bin/blance" "$bin/.blance-from-script"
  say "Removed $bin/blance."
  say "Your settings and conversations are still there. blance's documentation names their folders."
}

install() {
  case "$(uname -s)" in
    Linux) system=linux ;;
    Darwin) system=macos ;;
    *) stop "this script is for Linux and macOS. On Windows, use install.ps1" ;;
  esac
  case "$(uname -m)" in
    x86_64 | amd64) processor=x86_64 ;;
    arm64 | aarch64) processor=aarch64 ;;
    *) stop "there is no program for the processor $(uname -m)" ;;
  esac
  # One file for both kinds of Mac.
  [ "$system" = macos ] && processor=universal
  file="blance-$version-$system-$processor.tar.gz"
  wanted="$(printf '%s\n' "$sums" | awk -v file="$file" '$2 == file { print $1 }')"
  [ -n "$wanted" ] || stop "version $version has no file $file"
  command -v curl > /dev/null 2>&1 || stop "curl is missing. Install it with your system's package manager"

  temp="$(mktemp -d)"
  trap 'rm -rf "$temp"' EXIT
  trap 'exit 1' INT TERM
  say "Loading $file"
  curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$temp/$file" "$base/$file" \
    || stop "the file could not be loaded from $base. Try again in a few minutes"
  [ "$(checksum "$temp/$file")" = "$wanted" ] || stop "the file is damaged or was changed on the way: its checksum is wrong"

  tar -xzf "$temp/$file" -C "$temp" blance
  chmod 755 "$temp/blance"
  "$temp/blance" --version > /dev/null 2>&1 || stop "the program does not start on this system"
  mkdir -p "$bin"
  # In two steps, so that a running blance is never half replaced.
  cp "$temp/blance" "$bin/.blance.new"
  mv -f "$bin/.blance.new" "$bin/blance"
  # `blance update` replaces the program only where this file lies. Copies of a package manager are left to it.
  say "$version" > "$bin/.blance-from-script"

  say "Installed blance $version in $bin."
  case ":$PATH:" in
    *":$bin:"*) say "Start with: blance login" ;;
    *)
      say "Your shell does not look into $bin yet. Add this line to ~/.profile or ~/.zshrc, then open a new window:"
      say "  export PATH=\"$bin:\$PATH\""
      say "Then start with: blance login"
      ;;
  esac
  say "To remove it: rm \"$bin/blance\" \"$bin/.blance-from-script\""
}

# In a function, so that a connection that breaks in the middle runs nothing.
main() {
  [ -n "${HOME:-}" ] || stop "the variable HOME is not set"
  bin="${BLANCE_BIN:-$HOME/.local/bin}"
  case "$version" in *@* | '') stop "get this script from the website, not from the source code" ;; esac
  case "${1:-}" in
    '') install ;;
    --uninstall) uninstall ;;
    *) stop "unknown word $1. Only --uninstall is known" ;;
  esac
}

main "$@"
