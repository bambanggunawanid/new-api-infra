#!/usr/bin/env bash
# Restore a database snapshot made by scripts/backup.sh.
#
#   sudo make restore FILE=/opt/newapi/backup/2026-01-31/one-api-20260131T023000+0700.db.gz
#
# What it does: checks the sha256 (when the .sha256 file sits next to the archive) and
# the SQLite integrity of the snapshot, stops new-api, moves the current database files
# into data/pre-restore-<timestamp>/ (nothing is deleted), puts the snapshot in place and
# starts new-api again. edge-proxy and cloudflared keep running; clients get a JSON 502
# for the few seconds new-api is down.
set -Eeuo pipefail
umask 027

# shellcheck source=scripts/lib.sh
source "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/lib.sh"

DATA_DIR="${DEPLOY_DIR}/data"
archive="${1:-}"

[[ -n "${archive}" ]] || die "usage: sudo make restore FILE=<path to *.db.gz>"
(( EUID == 0 )) || die "restore must run as root: sudo make restore FILE=${archive}"
[[ -f "${archive}" ]] || die "backup file ${archive} does not exist"
[[ "${archive}" == *.db.gz ]] || die "${archive} is not a *.db.gz snapshot written by backup.sh"
have sqlite3 || die "sqlite3 is not installed - run: sudo bash ${DEPLOY_DIR}/scripts/bootstrap.sh"
[[ -d "${DATA_DIR}" ]] || die "data directory ${DATA_DIR} does not exist - run bootstrap first"

archive="$(readlink -f "${archive}")"
base="$(basename "${archive}" .db.gz)"
# "<dbname>-<YYYYMMDDTHHMMSS+ZZZZ>" -> "<dbname>"
db_name="$(printf '%s' "${base}" | sed -E 's/-[0-9]{8}T[0-9]{6}[+-][0-9]{4}$//')"
[[ -n "${db_name}" && "${db_name}" != "${base}" ]] \
  || die "cannot derive the database name from '${base}' (expected <name>-<timestamp>.db.gz)"
target="${DATA_DIR}/${db_name}.db"

if [[ -f "${archive}.sha256" ]]; then
  (cd "$(dirname "${archive}")" && sha256sum -c "$(basename "${archive}").sha256" >/dev/null) \
    || die "sha256 mismatch for ${archive}; the file is corrupt, pick another backup"
  log "sha256 OK"
else
  warn "no ${archive}.sha256 next to the archive; skipping the checksum"
fi

staging="$(mktemp "${DATA_DIR}/.restore-XXXXXX")"
trap 'rm -f "${staging}" "${staging}-wal" "${staging}-shm"' EXIT
gzip -dc "${archive}" > "${staging}"
integrity="$(sqlite3 "${staging}" 'PRAGMA integrity_check;')"
[[ "${integrity}" == "ok" ]] || die "integrity_check failed for ${archive}: ${integrity}"
rm -f "${staging}-wal" "${staging}-shm"
log "snapshot integrity OK"

log "stopping new-api"
compose stop new-api

aside="${DATA_DIR}/pre-restore-$(date +%Y%m%dT%H%M%S)"
mkdir -p "${aside}"
for suffix in "" "-wal" "-shm"; do
  if [[ -e "${target}${suffix}" ]]; then mv "${target}${suffix}" "${aside}/"; fi
done
log "previous database files moved to ${aside}"

mv "${staging}" "${target}"
chmod 0644 "${target}"
trap - EXIT

log "starting new-api"
compose up -d --wait --wait-timeout 240 new-api

ok "restored ${archive} -> ${target}"
log "check the dashboard, run 'make verify', then delete ${aside} once you are satisfied"
