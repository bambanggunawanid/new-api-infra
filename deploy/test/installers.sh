#!/usr/bin/env bash
# Tries install.sh and install.ps1 with a made-up release: right file, changed file, no file, a new version over an old
# one, removing. A server with a certificate of its own runs in the container, because the scripts accept only https.
#
#   deploy/test/installers.sh          install.sh on Alpine, install.ps1 with PowerShell on Linux
#
# PowerShell's part covers everything but the list of programs in Windows itself; clients.yml tries that on Windows.
set -Eeuo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
nginx="nginx:$(sed -n 's/^NGINX_PIN=//p' "${root}/.env.example")"
work="$(mktemp -d)"
name="blance-installer-test"
trap 'docker rm -f "${name}" > /dev/null 2>&1; docker network rm "${name}" > /dev/null 2>&1; rm -rf "${work}"' EXIT

# ---- two releases with a program that is a small script
for version in 1.0.0 1.1.0; do
  folder="${work}/www/${version}"
  mkdir -p "${folder}" "${work}/program"
  printf '#!/bin/sh\necho "blance %s"\n' "${version}" > "${work}/program/blance"
  chmod 755 "${work}/program/blance"
  cp "${work}/program/blance" "${work}/program/blance.exe"
  for target in linux-x86_64 linux-aarch64 macos-universal; do tar -czf "${folder}/blance-${version}-${target}.tar.gz" -C "${work}/program" blance; done
  for target in windows-x86_64 windows-aarch64; do
    python3 -c 'import sys, zipfile; zipfile.ZipFile(sys.argv[1], "w").write(sys.argv[2], "blance.exe")' "${folder}/blance-${version}-${target}.zip" "${work}/program/blance.exe"
  done
  "${root}/deploy/dist/release.sh" "${version}" "https://downloads.test/${version}" https://site.test "${folder}" > /dev/null
  # What the website does with the two scripts.
  sums="$(cat "${folder}/SHA256SUMS")"
  for script in install.sh install.ps1; do
    text="$(cat "${root}/deploy/dist/${script}")"
    text="${text//@VERSION@/${version}}"; text="${text//@BASE@/https://downloads.test/${version}}"; text="${text//@SITE@/https://site.test}"; text="${text//@SUMS@/${sums}}"
    printf '%s\n' "${text}" > "${work}/${version}-${script}"
  done
done
sed 's/^[0-9a-f]\{8\}/00000000/' "${work}/1.1.0-install.sh" > "${work}/changed-install.sh"
sed 's/^[0-9a-f]\{8\}/00000000/' "${work}/1.1.0-install.ps1" > "${work}/changed-install.ps1"
sed 's#downloads.test/1.1.0#downloads.test/9.9.9#' "${work}/1.1.0-install.sh" > "${work}/gone-install.sh"

openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=downloads.test -addext subjectAltName=DNS:downloads.test \
  -keyout "${work}/key.pem" -out "${work}/cert.pem" 2> /dev/null
cat > "${work}/nginx.conf" <<'TEXT'
events {}
http { server { listen 443 ssl; ssl_certificate /w/cert.pem; ssl_certificate_key /w/key.pem; root /w/www; } }
TEXT
chmod -R a+rX "${work}"
docker network create --subnet "${NET:-172.31}.9.0/24" "${name}" > /dev/null
docker run --detach --name "${name}" --network "${name}" --network-alias downloads.test --volume "${work}:/w:ro" "${nginx}" nginx -c /w/nginx.conf -g 'daemon off;' > /dev/null
run() { docker run --rm --interactive --network "${name}" --volume "${work}:/w:ro" --env CURL_CA_BUNDLE=/w/cert.pem "$@"; }

cat > "${work}/try.sh" <<'TEXT'
set -eu
export HOME=/tmp/home; mkdir -p "$HOME"
fails() { if "$@" > /tmp/out 2>&1; then echo "FAIL: should have stopped: $*"; exit 1; fi; cat /tmp/out | sed 's/^/  /'; }
is() { [ "$("$HOME/.local/bin/blance")" = "$1" ] || { echo "FAIL: not $1"; exit 1; }; }
fails sh /w/changed-install.sh; [ ! -e "$HOME/.local/bin/blance" ] || { echo "FAIL: installed a changed file"; exit 1; }
sh < /w/1.0.0-install.sh; is "blance 1.0.0"
sh < /w/1.1.0-install.sh > /dev/null; is "blance 1.1.0"
fails sh /w/changed-install.sh; is "blance 1.1.0"
fails sh /w/gone-install.sh; is "blance 1.1.0"
fails sh /w/source-install.sh
[ "$(ls -A "$HOME/.local/bin" | tr '\n' ' ')" = ".blance-from-script blance " ] || { echo "FAIL: left files behind"; exit 1; }
sh -s -- --uninstall < /w/1.1.0-install.sh; [ -z "$(ls -A "$HOME/.local/bin")" ] || { echo "FAIL: not removed"; exit 1; }
echo "ok    install.sh"
TEXT
cp "${root}/deploy/dist/install.sh" "${work}/source-install.sh"
chmod a+r "${work}"/*
run --entrypoint sh "${nginx}" /w/try.sh

cat > "${work}/try.ps1" <<'TEXT'
$ErrorActionPreference = 'Stop'
$env:BLANCE_BIN = '/tmp/bin'
function Fails($file) { try { Get-Content -Raw $file | Invoke-Expression } catch { Write-Host "  $_"; return }; throw "FAIL: $file should have stopped" }
function Is($text) { chmod +x /tmp/bin/blance.exe; if ((& /tmp/bin/blance.exe) -ne $text) { throw "FAIL: not $text" } }
Fails /w/changed-install.ps1
if (Test-Path /tmp/bin/blance.exe) { throw 'FAIL: installed a changed file' }
Get-Content -Raw /w/1.0.0-install.ps1 | Invoke-Expression; Is 'blance 1.0.0'
Get-Content -Raw /w/1.1.0-install.ps1 | Invoke-Expression; Is 'blance 1.1.0'
Fails /w/changed-install.ps1; Is 'blance 1.1.0'
$env:BLANCE_UNINSTALL = 1; Get-Content -Raw /w/1.1.0-install.ps1 | Invoke-Expression
if (Get-ChildItem -Force /tmp/bin) { throw 'FAIL: not removed' }
Write-Host 'ok    install.ps1'
TEXT
chmod a+r "${work}"/*
if [[ "${SKIP_POWERSHELL:-}" == 1 ]]; then exit 0; fi
run --env SSL_CERT_FILE=/w/cert.pem mcr.microsoft.com/powershell@sha256:810c4f1e0c9d23022c3ec18c50a6205ee4b60766f1739d329b2948df1fd7d5b0 pwsh -NoProfile -File /w/try.ps1
