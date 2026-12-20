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
CT_BILLING="newapi-billing"
CT_OPS="newapi-ops-proxy"
EDGE_NETWORK="newapi_edge"
# Every container of the stack, in start order (verify check 07).
ALL_CONTAINERS=("${CT_NEWAPI}" "${CT_EDGE}" "${CT_BILLING}" "${CT_OPS}" "${CT_TUNNEL}")
# Both nginx containers; a config change reloads both.
NGINX_CONTAINERS=("${CT_EDGE}" "${CT_OPS}")

# Fixed addresses on the compose bridge (compose/docker-compose.yml).
BILLING_ADDR="172.30.0.50"
OPS_ADDR="172.30.0.60"
OPS_HOST_PORT="8082"
# The tailnet port of the operator console (tailscale serve --https=8443).
OPS_TAILNET_PORT="8443"

# uid:gid the billing container runs as ("user:" in the compose file). It owns
# ${DEPLOY_DIR}/billing-data; the group is the operators' group so they can read it.
BILLING_UID="10001"

# Image pin variables in .env, their repositories and their first-boot tags.
# ops-proxy runs the same image as edge-proxy and shares EDGE_PROXY_TAG.
PIN_KEYS=(NEW_API_TAG EDGE_PROXY_TAG CLOUDFLARED_TAG BILLING_TAG)
declare -A PIN_REPO=(
  [NEW_API_TAG]="calciumion/new-api"
  [EDGE_PROXY_TAG]="nginx"
  [CLOUDFLARED_TAG]="cloudflare/cloudflared"
  [BILLING_TAG]="python"
)
declare -A PIN_CONTAINER=(
  [NEW_API_TAG]="${CT_NEWAPI}"
  [EDGE_PROXY_TAG]="${CT_EDGE}"
  [CLOUDFLARED_TAG]="${CT_TUNNEL}"
  [BILLING_TAG]="${CT_BILLING}"
)
declare -A PIN_FLOATING=(
  [NEW_API_TAG]="latest"
  [EDGE_PROXY_TAG]="stable-alpine"
  [CLOUDFLARED_TAG]="latest"
  [BILLING_TAG]="3.12-alpine"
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

# billing_code_hash -> short hash of every file under services/billing (relative paths
# and contents). The compose file puts it into a label of the billing container, so
# `compose up` recreates the container exactly when its code changed: Python reads the
# code once at start, and a deploy sync alone would leave the old code running.
billing_code_hash() {
  local dir="${DEPLOY_DIR}/services/billing"
  [[ -d "${dir}" ]] || return 0
  (cd "${dir}" && find . -type f ! -path '*/__pycache__/*' -print0 | LC_ALL=C sort -z | xargs -0 -r sha256sum) \
    | sha256sum | cut -c1-16
}

# compose ARGS... -> docker compose bound to the deploy dir, whatever the cwd is.
compose() {
  BILLING_CODE_HASH="$(billing_code_hash)" \
    docker compose --env-file "${ENV_FILE}" -f "${COMPOSE_FILE}" "$@"
}

# web_config_rate [FILE] -> the number after "rate:" inside the "currency:" entry of
# web/config.js (rupiah per US dollar shown on the website). Comments are ignored; prints
# nothing when the entry cannot be found. Must equal PAY_IDR_PER_USD in .env.
web_config_rate() {
  local file="${1:-${DEPLOY_DIR}/web/config.js}"
  [[ -r "${file}" ]] || return 0
  sed -e 's|//.*$||' "${file}" | awk '
    !found && /(^|[^A-Za-z0-9_])currency[[:space:]]*:/ { inside = 1 }
    inside {
      buf = buf " " $0
      if (match(buf, /rate[[:space:]]*:[[:space:]]*[0-9]+/)) {
        v = substr(buf, RSTART, RLENGTH); sub(/^rate[[:space:]]*:[[:space:]]*/, "", v)
        print v; found = 1; inside = 0
      } else if (buf ~ /}/) { inside = 0 }
    }'
}

is_digest_pin() { [[ "$1" == *@sha256:* ]]; }

# Reload both nginx containers (edge-proxy, ops-proxy), each only after its new config
# parses. A failed test leaves that container's running workers on the old config.
reload_edge() {
  local ct
  for ct in "${NGINX_CONTAINERS[@]}"; do
    docker exec "${ct}" nginx -t >/dev/null 2>&1 \
      || { docker exec "${ct}" nginx -t || true; die "${ct} config test failed; nothing was reloaded"; }
    docker exec "${ct}" nginx -s reload >/dev/null
  done
}
