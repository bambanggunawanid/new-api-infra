#!/usr/bin/env bash
# Hot-safe backup of the SQLite databases: the gateway's and the billing service's.
#
#   1. find every *.db directly in $DEPLOY_DIR/data (new-api's default is one-api.db)
#      and $DEPLOY_DIR/billing-data/billing.db (payment orders; absent until billing
#      has started once)
#   2. sqlite3 ".backup" snapshot (consistent while the services keep writing; WAL-aware).
#      All snapshots of one run are taken back to back, the gateway's first and billing.db
#      last, before any checking or compressing: restore them as a pair. The small gap
#      between them errs one way only: billing.db may know a credit the gateway snapshot
#      lacks (order "Credit added", balance without it; `python -m billing credit-audit`
#      finds it), never the reverse, which would make the restored service credit twice.
#   3. PRAGMA integrity_check on each snapshot, gzip, sha256
#   4. bundle .env + pin files (needed to rebuild on a fresh VM)
#   5. keep BACKUP_KEEP_DAYS daily folders locally
#   6. upload the day's folder with rclone when BACKUP_RCLONE_REMOTE is set
#
# Runs as root (the database files belong to root inside the container volume):
#   make backup                              -> systemctl start newapi-backup.service
#   newapi-backup.timer                      -> every day 02:30 Asia/Jakarta
#
# Exit status is non-zero, with the reason on stderr, when the database is missing,
# the snapshot is not intact, or a configured upload fails.
set -Eeuo pipefail
umask 027

# shellcheck source=scripts/lib.sh
source "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/lib.sh"

DATA_DIR="${DEPLOY_DIR}/data"
BILLING_DATA_DIR="${DEPLOY_DIR}/billing-data"
BACKUP_ROOT="${DEPLOY_DIR}/backup"
LOG_FILE="${DEPLOY_DIR}/logs/backup.log"
RCLONE_CONFIG_FILE="${DEPLOY_DIR}/rclone/rclone.conf"

(( EUID == 0 )) || die "backup must run as root. Use: make backup   (or: sudo systemctl start newapi-backup.service)"

# Everything printed from here on also lands in logs/backup.log, which the operators'
# group can read without journal access.
mkdir -p "$(dirname "${LOG_FILE}")"
exec > >(tee -a "${LOG_FILE}") 2> >(tee -a "${LOG_FILE}" >&2)

# shellcheck disable=SC2154
trap 'rc=$?; printf "[newapi] ERROR: backup FAILED (exit %s) at line %s: %s\n" "${rc}" "${LINENO}" "${BASH_COMMAND}" >&2' ERR

log "backup started $(date -Is)"

have sqlite3 || die "sqlite3 is not installed - run: sudo bash ${DEPLOY_DIR}/scripts/bootstrap.sh"
[[ -d "${DATA_DIR}" ]] || die "data directory ${DATA_DIR} does not exist"

exec 9> /run/lock/newapi-backup.lock
flock -n 9 || die "another backup is already running"

backup_tz="$(env_get TZ)"
backup_tz="${backup_tz:-Asia/Jakarta}"
keep_days="$(env_get BACKUP_KEEP_DAYS)"
keep_days="${keep_days:-14}"
remote="$(env_get BACKUP_RCLONE_REMOTE)"
remote_keep_days="$(env_get BACKUP_REMOTE_KEEP_DAYS)"
remote_keep_days="${remote_keep_days:-30}"
heartbeat_url="$(env_get BACKUP_HEARTBEAT_URL)"

[[ "${keep_days}" =~ ^[1-9][0-9]*$ ]] || die "BACKUP_KEEP_DAYS must be a positive integer, found '${keep_days}'"
[[ "${remote_keep_days}" =~ ^[1-9][0-9]*$ ]] || die "BACKUP_REMOTE_KEEP_DAYS must be a positive integer, found '${remote_keep_days}'"

day="$(TZ="${backup_tz}" date +%F)"
stamp="$(TZ="${backup_tz}" date +%Y%m%dT%H%M%S%z)"
dest="${BACKUP_ROOT}/${day}"
mkdir -p "${dest}"

# Leftovers of a run that died half-way.
find "${BACKUP_ROOT}" -maxdepth 2 -type f \( -name '.*.snapshot*' -o -name '*.partial' \) -mmin +60 -delete

mapfile -t databases < <(find "${DATA_DIR}" -maxdepth 1 -type f -name '*.db' | sort)
(( ${#databases[@]} > 0 )) || die "no SQLite database (*.db) found in ${DATA_DIR}; is new-api running and has it booted once?"
if [[ -f "${BILLING_DATA_DIR}/billing.db" ]]; then
  databases+=("${BILLING_DATA_DIR}/billing.db")
elif [[ -d "${BILLING_DATA_DIR}" ]]; then
  warn "no ${BILLING_DATA_DIR}/billing.db yet (the billing service has not started once); only the gateway database is backed up"
fi

# sqlite3 runs as root here. Should it have to create billing.db-wal or -shm (the billing
# service stopped), those files would belong to root and the service, which runs as uid
# ${BILLING_UID}, could no longer write its database. Give any such file back.
restore_billing_owner() {
  [[ -d "${BILLING_DATA_DIR}" ]] || return 0
  find "${BILLING_DATA_DIR}" -maxdepth 1 -type f -name 'billing.db*' ! -user "${BILLING_UID}" \
    -exec chown "${BILLING_UID}:newapi" {} + 2>/dev/null || true
}
trap restore_billing_owner EXIT

# Snapshots first, all of them, gateway before billing (see 2. above); nothing slow between.
snapshots=()
for db in "${databases[@]}"; do
  name="$(basename "${db}" .db)"
  snapshot="${dest}/.${name}-${stamp}.snapshot"
  rm -f "${snapshot}" "${snapshot}-wal" "${snapshot}-shm"
  log "snapshot ${db}"
  sqlite3 "${db}" ".timeout 60000" ".backup '${snapshot}'"
  [[ -s "${snapshot}" ]] || die "sqlite3 produced an empty snapshot for ${db}"
  snapshots+=("${snapshot}")
done

artifacts=()
for i in "${!databases[@]}"; do
  db="${databases[i]}"
  snapshot="${snapshots[i]}"
  name="$(basename "${db}" .db)"
  artifact="${dest}/${name}-${stamp}.db.gz"

  integrity="$(sqlite3 "${snapshot}" 'PRAGMA integrity_check;')"
  [[ "${integrity}" == "ok" ]] || die "integrity_check failed for the snapshot of ${db}: ${integrity}"
  rm -f "${snapshot}-wal" "${snapshot}-shm"

  gzip -c "${snapshot}" > "${artifact}.partial"
  mv "${artifact}.partial" "${artifact}"
  rm -f "${snapshot}"
  (cd "${dest}" && sha256sum "$(basename "${artifact}")" > "$(basename "${artifact}").sha256")
  artifacts+=("${artifact}")
  log "wrote ${artifact} ($(du -h "${artifact}" | cut -f1))"
done

# Configuration bundle: what a fresh VM needs besides the database.
config_bundle="${dest}/config-${stamp}.tar.gz"
config_members=()
for member in .env LAST_GOOD_TAG PIN_HISTORY; do
  [[ -e "${DEPLOY_DIR}/${member}" ]] && config_members+=("${member}")
done
if (( ${#config_members[@]} > 0 )); then
  (umask 077 && tar -C "${DEPLOY_DIR}" -czf "${config_bundle}" "${config_members[@]}")
  log "wrote ${config_bundle} (contains secrets; mode 0600)"
fi

chgrp -R newapi "${dest}" 2>/dev/null || true

# Local retention: keep the newest N day-folders.
mapfile -t day_dirs < <(find "${BACKUP_ROOT}" -mindepth 1 -maxdepth 1 -type d -name '20[0-9][0-9]-[0-9][0-9]-[0-9][0-9]' | sort)
if (( ${#day_dirs[@]} > keep_days )); then
  for old in "${day_dirs[@]:0:${#day_dirs[@]}-keep_days}"; do
    log "retention: removing ${old}"
    rm -rf -- "${old}"
  done
fi

if [[ -n "${remote}" ]]; then
  have rclone || die "BACKUP_RCLONE_REMOTE is set but rclone is not installed"
  rclone_args=(--config "${RCLONE_CONFIG_FILE}" --retries 3 --low-level-retries 5 --contimeout 30s --timeout 5m)
  remote="${remote%/}"
  log "uploading ${dest} -> ${remote}/${day}"
  rclone copy "${dest}" "${remote}/${day}" "${rclone_args[@]}" --exclude '.*' \
    || die "rclone upload to ${remote}/${day} FAILED; the local snapshot is intact at ${dest}"
  for artifact in "${artifacts[@]}"; do
    rclone lsf "${remote}/${day}/$(basename "${artifact}")" "${rclone_args[@]}" >/dev/null \
      || die "uploaded file $(basename "${artifact}") is not visible on ${remote}/${day}"
  done
  log "upload verified"
  # Remote retention is best effort: a failure here must not hide a good backup.
  # Only files inside YYYY-MM-DD folders are ever deleted. Even so, give these
  # backups a remote path of their own.
  rclone delete "${remote}" "${rclone_args[@]}" --min-age "${remote_keep_days}d" \
    --include '/20[0-9][0-9]-[0-9][0-9]-[0-9][0-9]/**' \
    || warn "remote retention (delete older than ${remote_keep_days}d) failed on ${remote}"
  rclone rmdirs "${remote}" "${rclone_args[@]}" --leave-root >/dev/null 2>&1 || true
else
  warn "BACKUP_RCLONE_REMOTE is empty: this backup exists ONLY on this VM (${dest})"
fi

if [[ -n "${heartbeat_url}" ]]; then
  curl -fsS -m 15 --retry 2 -o /dev/null "${heartbeat_url}" || warn "backup heartbeat ping failed"
fi

ok "backup OK $(date -Is): ${artifacts[*]}"
