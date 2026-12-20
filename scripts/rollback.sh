#!/usr/bin/env bash
# Two independent ways back. They never mix: a config rollback leaves the image pins
# alone, so it can never downgrade new-api underneath a database that a newer version
# has already migrated.
#
#   rollback.sh            IMAGES: write the pins from LAST_GOOD_TAG into .env, then
#                          `docker compose up -d`. Use after a bad `make upgrade`.
#   rollback.sh --config   KIT FILES: restore compose file, nginx config and scripts from
#                          .rollback/ (the snapshot taken by the last deploy sync), then
#                          `docker compose up -d` with the CURRENT pins. Use after a bad
#                          push to main; CI runs this automatically when a deploy fails.
#
# LAST_GOOD_TAG is written by scripts/pin-tag.sh and holds the pins that were in effect
# before the most recent pin change (see docs/RUNBOOK.md section 3).
set -Eeuo pipefail
umask 027

SELF_DIR="$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")"
# shellcheck source=scripts/lib.sh
source "${SELF_DIR}/lib.sh"

LAST_GOOD_FILE="${DEPLOY_DIR}/LAST_GOOD_TAG"
HISTORY_FILE="${DEPLOY_DIR}/PIN_HISTORY"

apply() {
  log "applying: docker compose pull (missing images only) + up -d"
  compose pull --quiet --policy missing
  compose up -d --remove-orphans --wait --wait-timeout 240
  reload_edge
}

rollback_images() {
  local key want changed=0 line
  [[ -r "${LAST_GOOD_FILE}" ]] \
    || die "${LAST_GOOD_FILE} does not exist yet (it is created by the first make pin-tag); nothing to roll back to"
  for key in "${PIN_KEYS[@]}"; do
    want="$(env_get "${key}" "${LAST_GOOD_FILE}")"
    if [[ -z "${want}" ]]; then
      # A pin key added to the kit after LAST_GOOD_TAG was written (BILLING_TAG on its
      # first deploy): there is no older value, so the current one is the only known good.
      [[ -n "$(env_get "${key}")" ]] || die "neither ${LAST_GOOD_FILE} nor ${ENV_FILE} has a value for ${key}; fix it by hand from ${HISTORY_FILE}"
      warn "${LAST_GOOD_FILE} has no value for ${key} (added later); keeping ${key}=$(env_get "${key}")"
      continue
    fi
    if [[ "$(env_get "${key}")" != "${want}" ]]; then
      log "${key}: $(env_get "${key}") -> ${want}"
      env_set "${key}" "${want}"
      changed=1
    fi
  done
  if (( changed == 1 )); then
    line="$(date -Is) rollback"
    for key in "${PIN_KEYS[@]}"; do line+=" ${key}=$(env_get "${key}")"; done
    printf '%s\n' "${line}" >> "${HISTORY_FILE}"
  else
    log "image pins already equal LAST_GOOD_TAG; converging the stack anyway"
  fi
  apply
  ok "image rollback applied. Next: make verify"
  warn "if the newer new-api version had already migrated the database and the old one misbehaves, also restore the pre-upgrade snapshot: sudo make restore FILE=..."
}

rollback_config() {
  [[ -d "${DEPLOY_DIR}/.rollback" ]] \
    || die "no kit snapshot at ${DEPLOY_DIR}/.rollback (it is created by the first deploy sync)"
  "${SELF_DIR}/deploy-sync.sh" --restore-previous "${DEPLOY_DIR}"
  apply
  ok "previous kit files are live again (image pins untouched). Next: make verify"
  warn "main still contains the bad commit: git revert it and push, or the next deploy brings it back"
}

[[ -r "${ENV_FILE}" ]] || die "${ENV_FILE} is missing or unreadable"

case "${1:-}" in
  "")       rollback_images ;;
  --config) rollback_config ;;
  *)        sed -n '2,12p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2; exit 2 ;;
esac
