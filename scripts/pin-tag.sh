#!/usr/bin/env bash
# Image pin management. Pins live in .env as NEW_API_TAG / EDGE_PROXY_TAG /
# CLOUDFLARED_TAG / BILLING_TAG with the value "<label>@sha256:<digest>". Docker resolves
# such a reference by digest; the label in front is only there for humans.
#
#   pin-tag.sh pin                      record the digests of the RUNNING containers in .env
#   pin-tag.sh float <service> [tag]    un-pin one service (or "all") to a floating tag
#   pin-tag.sh prepin <service> [tag]   pull a tag and pin its digest WITHOUT a running
#                                       container (first deploy of a new image: RUNBOOK 12.2)
#   pin-tag.sh show                     print current pins, LAST_GOOD_TAG and what is running
#
#   <service> is one of: new-api, edge-proxy, ops-proxy, cloudflared, billing, all
#   (ops-proxy runs the edge-proxy image: both share EDGE_PROXY_TAG)
#
# Files written next to .env:
#   LAST_GOOD_TAG  the pins that were in effect BEFORE the most recent pin change.
#                  `make rollback` (scripts/rollback.sh) restores exactly these.
#   PIN_HISTORY    append-only log of every pin change, so older digests stay findable.
set -Eeuo pipefail
umask 027

# shellcheck source=scripts/lib.sh
source "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/lib.sh"

LAST_GOOD_FILE="${DEPLOY_DIR}/LAST_GOOD_TAG"
HISTORY_FILE="${DEPLOY_DIR}/PIN_HISTORY"

usage() {
  sed -n '2,19p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2
  exit 2
}

service_to_key() {
  case "$1" in
    new-api)               printf 'NEW_API_TAG' ;;
    edge-proxy|ops-proxy)  printf 'EDGE_PROXY_TAG' ;;
    cloudflared)           printf 'CLOUDFLARED_TAG' ;;
    billing)               printf 'BILLING_TAG' ;;
    *) die "unknown service '$1' (expected new-api, edge-proxy, ops-proxy, cloudflared, billing or all)" ;;
  esac
}

history_append() {
  local action="$1" line key
  line="$(date -Is) ${action}"
  for key in "${PIN_KEYS[@]}"; do line+=" ${key}=$(env_get "${key}")"; done
  printf '%s\n' "${line}" >> "${HISTORY_FILE}"
}

all_pins_are_digests() {
  local key
  for key in "${PIN_KEYS[@]}"; do
    is_digest_pin "$(env_get "${key}")" || return 1
  done
}

write_last_good_from_env() {
  local key tmp
  tmp="$(mktemp)"
  {
    printf '# Written by scripts/pin-tag.sh on %s\n' "$(date -Is)"
    printf '# Image pins in effect BEFORE the most recent pin change. Restored by: make rollback\n'
    for key in "${PIN_KEYS[@]}"; do printf '%s=%s\n' "${key}" "$(env_get "${key}")"; done
  } > "${tmp}"
  cat "${tmp}" > "${LAST_GOOD_FILE}"
  rm -f "${tmp}"
}

# Human-readable label for the tag part of a pin: the software's own version string.
version_label() {
  local key="$1" raw=""
  case "${key}" in
    NEW_API_TAG)
      raw="$(curl -fsS -m 5 http://127.0.0.1:3000/api/status 2>/dev/null | jq -r '.data.version // empty' 2>/dev/null || true)"
      ;;
    EDGE_PROXY_TAG)
      raw="$(docker exec "${CT_EDGE}" nginx -v 2>&1 | sed -n 's|.*nginx/\([0-9][0-9.]*\).*|\1|p' || true)"
      [[ -n "${raw}" ]] && raw="${raw}-alpine"
      ;;
    CLOUDFLARED_TAG)
      raw="$(docker exec "${CT_TUNNEL}" cloudflared --version 2>/dev/null | sed -n 's|.*version \([0-9][0-9.]*\).*|\1|p' || true)"
      ;;
    BILLING_TAG)
      raw="$(docker exec "${CT_BILLING}" python -c 'import platform; print(platform.python_version())' 2>/dev/null || true)"
      [[ -n "${raw}" ]] && raw="${raw}-alpine"
      ;;
  esac
  # Keep only characters that are legal in an image tag; a tag cannot start with . or -
  raw="$(printf '%s' "${raw}" | tr -c 'A-Za-z0-9_.-' '-' | sed 's/^[.-]*//' | cut -c1-100)"
  printf '%s' "${raw:-pinned}"
}

running_digest() {
  local key="$1" container image_id digest
  container="${PIN_CONTAINER[${key}]}"
  [[ "$(docker inspect -f '{{.State.Running}}' "${container}" 2>/dev/null || true)" == "true" ]] \
    || die "container ${container} is not running; start the stack (make up) before pinning"
  image_id="$(docker inspect -f '{{.Image}}' "${container}")"
  digest="$(docker image inspect -f '{{range .RepoDigests}}{{println .}}{{end}}' "${image_id}" \
    | grep -E "^(docker\.io/)?(library/)?${PIN_REPO[${key}]}@sha256:[0-9a-f]{64}$" | head -n 1 | sed 's/.*@//' || true)"
  [[ -n "${digest}" ]] \
    || die "no registry digest recorded for the image of ${container} (${image_id}); was it pulled from the registry?"
  printf '%s' "${digest}"
}

cmd_pin() {
  local key digest label changed=0
  declare -A new_value=()

  for key in "${PIN_KEYS[@]}"; do
    digest="$(running_digest "${key}")"
    label="$(version_label "${key}")"
    new_value[${key}]="${label}@${digest}"
    [[ "$(env_get "${key}")" == *"@${digest}" ]] || changed=1
  done

  if (( changed == 0 )); then
    [[ -f "${LAST_GOOD_FILE}" ]] || write_last_good_from_env
    ok "pins already match the running containers; nothing to change"
    cmd_show
    return 0
  fi

  # Rotate LAST_GOOD_TAG only when the values being replaced were real digest pins.
  # During `make upgrade` they are floating tags, and LAST_GOOD_TAG must keep the
  # digests that `float` saved before the upgrade started.
  if all_pins_are_digests; then
    write_last_good_from_env
    log "previous pins saved to ${LAST_GOOD_FILE}"
  fi

  for key in "${PIN_KEYS[@]}"; do env_set "${key}" "${new_value[${key}]}"; done
  history_append "pin"

  # First pin ever: there is no previous state, so "last good" is this one.
  [[ -f "${LAST_GOOD_FILE}" ]] || write_last_good_from_env

  ok "pinned the running images in ${ENV_FILE}"
  cmd_show
}

cmd_float() {
  local target="${1:-}" tag="${2:-}" key keys=()
  [[ -n "${target}" ]] || usage
  if [[ "${target}" == "all" ]]; then
    [[ -z "${tag}" ]] || die "a tag cannot be combined with 'all'; un-pin one service at a time"
    keys=("${PIN_KEYS[@]}")
  else
    keys=("$(service_to_key "${target}")")
  fi
  if [[ -n "${tag}" ]]; then
    [[ "${tag}" =~ ^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$ ]] || die "'${tag}' is not a valid image tag"
  fi

  if all_pins_are_digests; then
    write_last_good_from_env
    log "current pins saved to ${LAST_GOOD_FILE} (make rollback returns to them)"
  else
    warn "current pins are not all digests; ${LAST_GOOD_FILE} left as it is"
  fi

  for key in "${keys[@]}"; do
    env_set "${key}" "${tag:-${PIN_FLOATING[${key}]}}"
    log "${key}=$(env_get "${key}")"
  done
  history_append "float"
}

# A new pinned image (BILLING_TAG on its first deploy) has no running container yet, so
# `pin` cannot read its digest, and CI's `make verify` fails on a floating tag. This pulls
# the tag and writes "<tag>@sha256:<digest>" from the registry answer instead.
cmd_prepin() {
  local target="${1:-}" tag="${2:-}" key ref digest
  [[ -n "${target}" && "${target}" != "all" ]] || usage
  key="$(service_to_key "${target}")"
  if [[ -z "${tag}" ]]; then
    tag="$(env_get "${key}")"
    tag="${tag%%@*}"
    [[ -n "${tag}" ]] || tag="${PIN_FLOATING[${key}]}"
  fi
  [[ "${tag}" =~ ^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$ ]] || die "'${tag}' is not a valid image tag"
  ref="${PIN_REPO[${key}]}:${tag}"
  log "pulling ${ref}"
  docker pull --quiet "${ref}" >/dev/null || die "could not pull ${ref}"
  digest="$(docker image inspect -f '{{range .RepoDigests}}{{println .}}{{end}}' "${ref}" \
    | grep -E "^(docker\.io/)?(library/)?${PIN_REPO[${key}]}@sha256:[0-9a-f]{64}$" | head -n 1 | sed 's/.*@//' || true)"
  [[ -n "${digest}" ]] || die "no registry digest recorded for ${ref}"
  if [[ "$(env_get "${key}")" == "${tag}@${digest}" ]]; then
    ok "${key} is already ${tag}@${digest}"
    return 0
  fi
  env_set "${key}" "${tag}@${digest}"
  history_append "prepin"
  ok "${key}=${tag}@${digest} written to ${ENV_FILE} (make pin-tag replaces the label once it runs)"
}

cmd_show() {
  local key container running
  printf '%s\n' "Pins in ${ENV_FILE}:"
  for key in "${PIN_KEYS[@]}"; do printf '  %-16s %s\n' "${key}" "$(env_get "${key}")"; done
  printf '%s\n' "LAST_GOOD_TAG (make rollback target):"
  if [[ -r "${LAST_GOOD_FILE}" ]]; then
    for key in "${PIN_KEYS[@]}"; do printf '  %-16s %s\n' "${key}" "$(env_get "${key}" "${LAST_GOOD_FILE}")"; done
  else
    printf '  (none yet - created by the first make pin-tag)\n'
  fi
  printf '%s\n' "Running containers:"
  for container in "${ALL_CONTAINERS[@]}"; do
    running="$(docker inspect -f '{{.Config.Image}}' "${container}" 2>/dev/null)" || running="not running"
    printf '  %-18s %s\n' "${container}" "${running}"
  done
}

[[ -r "${ENV_FILE}" ]] || die "${ENV_FILE} is missing or unreadable"
have jq || die "jq is not installed - run: sudo bash scripts/bootstrap.sh"

case "${1:-}" in
  pin)    cmd_pin ;;
  float)  shift; cmd_float "$@" ;;
  prepin) shift; cmd_prepin "$@" ;;
  show)   cmd_show ;;
  *)      usage ;;
esac
