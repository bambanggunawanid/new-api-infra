#!/usr/bin/env bash
# Shared helpers. Sourced by the other scripts; not executable on its own.
# shellcheck shell=bash
# shellcheck disable=SC2034  # variables here are used by the scripts that source this file

DEPLOY_DIR="${DEPLOY_DIR:-/opt/newapi}"
ENV_FILE="${ENV_FILE:-${DEPLOY_DIR}/.env}"
COMPOSE_FILE="${COMPOSE_FILE:-${DEPLOY_DIR}/compose/docker-compose.yml}"
export DEPLOY_DIR

# Container names fixed in compose/docker-compose.yml.
CT_NEWAPI="newapi"
CT_EDGE="newapi-edge-proxy"
CT_TUNNEL="newapi-cloudflared"
EDGE_NETWORK="newapi_edge"

# Image pin variables in .env, their repositories and their first-boot tags.
PIN_KEYS=(NEW_API_TAG EDGE_PROXY_TAG CLOUDFLARED_TAG)
declare -A PIN_REPO=(
  [NEW_API_TAG]="calciumion/new-api"
  [EDGE_PROXY_TAG]="nginx"
  [CLOUDFLARED_TAG]="cloudflare/cloudflared"
)
declare -A PIN_CONTAINER=(
  [NEW_API_TAG]="${CT_NEWAPI}"
  [EDGE_PROXY_TAG]="${CT_EDGE}"
  [CLOUDFLARED_TAG]="${CT_TUNNEL}"
)
declare -A PIN_FLOATING=(
  [NEW_API_TAG]="latest"
  [EDGE_PROXY_TAG]="stable-alpine"
  [CLOUDFLARED_TAG]="latest"
)

if [[ -t 2 ]]; then
  C_RED=$'\033[31m'; C_GREEN=$'\033[32m'; C_YELLOW=$'\033[33m'; C_BOLD=$'\033[1m'; C_OFF=$'\033[0m'
else
  C_RED=""; C_GREEN=""; C_YELLOW=""; C_BOLD=""; C_OFF=""
fi

log()  { printf '%s[newapi]%s %s\n' "${C_BOLD}" "${C_OFF}" "$*" >&2; }
ok()   { printf '%s[newapi]%s %s%s%s\n' "${C_BOLD}" "${C_OFF}" "${C_GREEN}" "$*" "${C_OFF}" >&2; }
warn() { printf '%s[newapi] WARNING:%s %s\n' "${C_YELLOW}" "${C_OFF}" "$*" >&2; }
die()  { printf '%s[newapi] ERROR:%s %s\n' "${C_RED}" "${C_OFF}" "$*" >&2; exit 1; }

have() { command -v "$1" >/dev/null 2>&1; }

# env_get KEY [FILE] -> prints the value of the last KEY= line, without surrounding
# quotes. Prints nothing when the key or the file is missing. The .env file is
# parsed, never sourced, so it cannot execute anything.
env_get() {
  local key="$1" file="${2:-${ENV_FILE}}" line="" val=""
  [[ -r "${file}" ]] || return 0
  line="$(grep -E "^${key}=" "${file}" | tail -n 1 || true)"
  val="${line#*=}"
  val="${val%$'\r'}"
  if [[ "${val}" =~ ^\"(.*)\"$ ]] || [[ "${val}" =~ ^\'(.*)\'$ ]]; then
    val="${BASH_REMATCH[1]}"
  fi
  printf '%s' "${val}"
}

# env_set KEY VALUE [FILE] -> replaces every KEY= line, or appends one. The file is
# rewritten in place so its owner and mode survive.
env_set() {
  local key="$1" value="$2" file="${3:-${ENV_FILE}}" tmp
  [[ -w "${file}" ]] || die "cannot write ${file} (are you in the 'newapi' group? log out and back in after bootstrap)"
  tmp="$(mktemp)"
  if grep -qE "^${key}=" "${file}"; then
    ENV_K="${key}" ENV_V="${value}" awk '
      index($0, ENVIRON["ENV_K"] "=") == 1 { print ENVIRON["ENV_K"] "=" ENVIRON["ENV_V"]; next }
      { print }
    ' "${file}" > "${tmp}"
  else
    cat "${file}" > "${tmp}"
    # Make sure the appended line starts on its own line.
    if [[ -s "${tmp}" && -n "$(tail -c 1 "${tmp}")" ]]; then printf '\n' >> "${tmp}"; fi
    printf '%s=%s\n' "${key}" "${value}" >> "${tmp}"
  fi
  cat "${tmp}" > "${file}"
  rm -f "${tmp}"
}

# compose ARGS... -> docker compose bound to the deploy dir, whatever the cwd is.
compose() {
  docker compose --env-file "${ENV_FILE}" -f "${COMPOSE_FILE}" "$@"
}

is_digest_pin() { [[ "$1" == *@sha256:* ]]; }

# Reload nginx only after the new config parses. A failed test leaves the running
# workers on the old config.
reload_edge() {
  docker exec "${CT_EDGE}" nginx -t >/dev/null 2>&1 \
    || { docker exec "${CT_EDGE}" nginx -t || true; die "edge-proxy config test failed; nothing was reloaded"; }
  docker exec "${CT_EDGE}" nginx -s reload >/dev/null
}
