#!/usr/bin/env bash
# Fail fast, with a readable reason, before compose touches anything.
# Used by `make init`, `make up` and `make deploy`.
set -Eeuo pipefail

# shellcheck source=scripts/lib.sh
source "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/lib.sh"

problems=0
bad() { printf '%s  x %s%s\n' "${C_RED}" "$*" "${C_OFF}" >&2; problems=$((problems + 1)); }

have docker || die "docker is not installed - run: sudo bash scripts/bootstrap.sh"
docker compose version >/dev/null 2>&1 || die "the docker compose v2 plugin is missing - run: sudo bash scripts/bootstrap.sh"
docker info >/dev/null 2>&1 \
  || die "cannot talk to the Docker daemon as $(id -un). Is the daemon running, and are you in the 'docker' group (log out and back in after bootstrap)?"

[[ -f "${DEPLOY_DIR}/.newapi-deploy-root" ]] \
  || die "${DEPLOY_DIR} is not a bootstrapped deploy directory - run: sudo bash scripts/bootstrap.sh"
[[ -r "${ENV_FILE}" ]] \
  || die "${ENV_FILE} is missing or unreadable for $(id -un) (group 'newapi' is required; log out and back in after bootstrap)"
[[ -f "${COMPOSE_FILE}" ]] || die "${COMPOSE_FILE} is missing - sync the kit first (push to main, or re-run bootstrap)"

env_mode="$(stat -c '%a' "${ENV_FILE}")"
if (( 8#${env_mode} & 8#007 )); then
  bad "${ENV_FILE} is readable by other users (mode ${env_mode}); fix with: sudo chmod 0660 ${ENV_FILE}"
fi

for key in SESSION_SECRET TUNNEL_TOKEN PUBLIC_HOSTNAME; do
  [[ -n "$(env_get "${key}")" ]] || bad "${key} is empty in ${ENV_FILE}"
done

if [[ "$(env_get SESSION_SECRET)" == "random_string" ]]; then
  bad "SESSION_SECRET is the upstream placeholder 'random_string'; new-api refuses to start with it"
fi

secure="$(env_get SESSION_COOKIE_SECURE)"
trusted="$(env_get SESSION_COOKIE_TRUSTED_URL)"
case "${secure,,}" in
  true)
    [[ "${trusted}" == https://* ]] \
      || bad "SESSION_COOKIE_SECURE=true needs SESSION_COOKIE_TRUSTED_URL=https://<dashboard-host> (new-api will not start otherwise)"
    ;;
  ""|false)
    [[ -z "${trusted}" ]] \
      || bad "SESSION_COOKIE_TRUSTED_URL is set but SESSION_COOKIE_SECURE is not true (new-api will not start); set SESSION_COOKIE_SECURE=true"
    ;;
  *)
    bad "SESSION_COOKIE_SECURE must be true or false, found '${secure}'"
    ;;
esac

for dir in data logs/edge-proxy logs/new-api backup; do
  [[ -d "${DEPLOY_DIR}/${dir}" ]] || bad "${DEPLOY_DIR}/${dir} is missing - re-run: sudo bash ${DEPLOY_DIR}/scripts/bootstrap.sh"
done

if (( problems == 0 )); then
  compose config -q || bad "docker compose config rejected ${COMPOSE_FILE}"
fi

(( problems == 0 )) || die "preflight found ${problems} problem(s); nothing was changed"

if [[ "$(env_get PUBLIC_HOSTNAME)" == "api.example-tld-change-me" ]]; then
  warn "PUBLIC_HOSTNAME is still the placeholder; set your real hostname in ${ENV_FILE} before 'make verify'"
fi
ok "preflight OK (${DEPLOY_DIR})"
