#!/usr/bin/env bash
# Copy the kit (a git checkout) into the deploy directory, or put the previous kit back.
#
#   deploy-sync.sh <source-dir> [deploy-dir]        sync; snapshots the current kit first
#   deploy-sync.sh --restore-previous [deploy-dir]  restore the snapshot taken by the last sync
#
# THIS SCRIPT RUNS `rsync --delete` AGAINST THE DIRECTORY THAT HOLDS THE DATABASE.
# The safety rails, in order:
#   1. The destination must carry the sentinel file .newapi-deploy-root (written by
#      bootstrap). A typo in DEPLOY_DIR can therefore never wipe some other directory.
#   2. The source must look like this kit (Makefile + compose file). Syncing an empty
#      or wrong directory with --delete would erase the kit on the server.
#   3. Everything that exists only on the server is listed in PROTECTED below. rsync
#      never deletes an excluded path on the receiving side (--delete-excluded is not
#      used, and must never be added).
#   If you add a new server-only directory under the deploy dir, add it to PROTECTED
#   in the same commit.
set -Eeuo pipefail
umask 027

# shellcheck source=scripts/lib.sh
source "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/lib.sh"

PROTECTED=(
  "/.git/"
  "/.github/"
  "/.env"
  "/data/"
  "/billing-data/"
  "/backup/"
  "/logs/"
  "/rclone/"
  "/.rollback/"
  "/LAST_GOOD_TAG"
  "/PIN_HISTORY"
  "/.newapi-deploy-root"
)

usage() {
  sed -n '2,6p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2
  exit 2
}

check_dest() {
  local dest="$1"
  [[ "${dest}" == /* ]] || die "deploy dir must be an absolute path, got '${dest}'"
  [[ "${dest}" != "/" && "${dest}" =~ ^/[^/]+/.+ ]] || die "refusing to sync into '${dest}' (too close to the filesystem root)"
  [[ -d "${dest}" ]] || die "${dest} does not exist - run: sudo bash scripts/bootstrap.sh"
  [[ -f "${dest}/.newapi-deploy-root" ]] \
    || die "${dest} has no .newapi-deploy-root sentinel; refusing to rsync --delete into it. Run: sudo bash scripts/bootstrap.sh"
  [[ -w "${dest}" ]] || die "${dest} is not writable for $(id -un) (group 'newapi' is required; log out and back in after bootstrap)"
}

check_kit() {
  local src="$1"
  [[ -f "${src}/Makefile" && -f "${src}/compose/docker-compose.yml" && -f "${src}/scripts/lib.sh" ]] \
    || die "${src} does not look like the new-api kit (Makefile, compose/docker-compose.yml, scripts/lib.sh); refusing to sync"
}

# Kit directories read inside containers by a user that is neither the owner nor in the
# group: nginx workers (uid 101) serve web/ and ops/, the billing service (uid 10001)
# runs services/. These, and only these, are world-readable. None holds a secret.
WORLD_READABLE=(web ops services)

run_rsync() {
  local from="$1" to="$2" args=() path dir
  for path in "${PROTECTED[@]}"; do args+=("--exclude=${path}"); done
  for dir in "${WORLD_READABLE[@]}"; do args+=("--exclude=/${dir}/"); done
  # -c: compare by checksum, so files that did not change are not touched at all.
  # Directories end up 2770 and files lose group-write and all "other" bits, whatever
  # the umask of the caller is. No owner/group/time preservation: several users
  # (operator, CI runner) deploy into the same group-owned tree.
  rsync --recursive --links --perms --checksum --delete --omit-dir-times \
    --no-owner --no-group --chmod=D2770,Fg-w,Fo-rwx \
    "${args[@]}" "${from}/" "${to}/"
  for dir in "${WORLD_READABLE[@]}"; do
    if [[ -d "${from}/${dir}" ]]; then
      mkdir -p "${to}/${dir}"
      rsync --recursive --links --perms --checksum --delete --omit-dir-times \
        --no-owner --no-group --chmod=D2775,F644 \
        "${from}/${dir}/" "${to}/${dir}/"
    fi
  done
}

have rsync || die "rsync is not installed - run: sudo bash scripts/bootstrap.sh"

case "${1:-}" in
  ""|-h|--help)
    usage
    ;;
  --restore-previous)
    dest="$(readlink -f "${2:-${DEPLOY_DIR}}")"
    check_dest "${dest}"
    check_kit "${dest}/.rollback"
    run_rsync "${dest}/.rollback" "${dest}"
    ok "restored the previous kit from ${dest}/.rollback"
    ;;
  *)
    src="$(readlink -f "$1")"
    dest="$(readlink -f "${2:-${DEPLOY_DIR}}")"
    [[ -d "${src}" ]] || die "source directory '$1' does not exist"
    [[ "${src}" != "${dest}" ]] || die "source and deploy dir are the same directory (${src}); nothing to sync"
    check_kit "${src}"
    check_dest "${dest}"
    if [[ -f "${dest}/compose/docker-compose.yml" ]]; then
      mkdir -p "${dest}/.rollback"
      chmod 2770 "${dest}/.rollback" 2>/dev/null || true
      run_rsync "${dest}" "${dest}/.rollback"
      log "snapshot of the current kit saved to ${dest}/.rollback"
    fi
    run_rsync "${src}" "${dest}"
    ok "synced ${src} -> ${dest}"
    ;;
esac
