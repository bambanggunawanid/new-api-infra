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

for dir in data billing-data logs/edge-proxy logs/ops-proxy logs/new-api backup web ops services/billing; do
  [[ -d "${DEPLOY_DIR}/${dir}" ]] || bad "${DEPLOY_DIR}/${dir} is missing - re-run: sudo bash ${DEPLOY_DIR}/scripts/bootstrap.sh"
done
if [[ -d "${DEPLOY_DIR}/billing-data" ]] && [[ "$(stat -c '%u' "${DEPLOY_DIR}/billing-data")" != "${BILLING_UID}" ]]; then
  bad "${DEPLOY_DIR}/billing-data is not owned by uid ${BILLING_UID} (the billing container cannot write it) - re-run: sudo bash ${DEPLOY_DIR}/scripts/bootstrap.sh"
fi

# ------------------------------------------------------------------ payments (billing service)
# A key missing from .env means the default from .env.example (the compose file uses the
# same defaults), so a server whose .env predates the billing service still passes.
pay() { local v; v="$(env_get "$1")"; printf '%s' "${v:-$2}"; }
is_uint() { [[ "$1" =~ ^[1-9][0-9]{0,11}$ ]]; }

pay_provider="$(pay PAY_PROVIDER none)"
crypto_enabled="$(pay CRYPTO_ENABLED false)"
tripay_mode="$(pay TRIPAY_MODE sandbox)"
duitku_mode="$(pay DUITKU_MODE sandbox)"
oxapay_mode="$(pay OXAPAY_MODE sandbox)"
payments_on=0

case "${pay_provider}" in
  none) ;;
  tripay)
    payments_on=1
    for key in TRIPAY_MERCHANT_CODE TRIPAY_API_KEY TRIPAY_PRIVATE_KEY; do
      [[ -n "$(env_get "${key}")" ]] || bad "PAY_PROVIDER=tripay but ${key} is empty in ${ENV_FILE}"
    done
    [[ "$(pay TRIPAY_CHANNELS x)" =~ ^[A-Z0-9]+(,[A-Z0-9]+)*$ ]] \
      || bad "TRIPAY_CHANNELS must be Tripay channel codes separated by commas, for example QRIS,BRIVA"
    ;;
  duitku)
    payments_on=1
    for key in DUITKU_MERCHANT_CODE DUITKU_API_KEY; do
      [[ -n "$(env_get "${key}")" ]] || bad "PAY_PROVIDER=duitku but ${key} is empty in ${ENV_FILE}"
    done
    [[ "$(pay DUITKU_SIGNATURE_VERSION 1)" =~ ^[12]$ ]] || bad "DUITKU_SIGNATURE_VERSION must be 1 or 2"
    ;;
  *) bad "PAY_PROVIDER must be none, tripay or duitku, found '${pay_provider}'" ;;
esac
for pair in "TRIPAY_MODE=${tripay_mode}" "DUITKU_MODE=${duitku_mode}" "OXAPAY_MODE=${oxapay_mode}"; do
  [[ "${pair#*=}" == "sandbox" || "${pair#*=}" == "production" ]] || bad "${pair%%=*} must be sandbox or production, found '${pair#*=}'"
done

case "${crypto_enabled}" in
  false) ;;
  true)
    payments_on=1
    [[ "$(pay CRYPTO_PROVIDER oxapay)" == "oxapay" ]] || bad "CRYPTO_PROVIDER must be oxapay"
    [[ -n "$(env_get OXAPAY_MERCHANT_KEY)" ]] || bad "CRYPTO_ENABLED=true but OXAPAY_MERCHANT_KEY is empty in ${ENV_FILE}"
    [[ "${oxapay_mode}" == "production" ]] \
      || crypto_warning="CRYPTO_ENABLED=true with OXAPAY_MODE=${oxapay_mode}: customers get test invoices; set OXAPAY_MODE=production for real payments"
    [[ "$(pay CRYPTO_BLOCK_COUNTRIES ID)" =~ ^([A-Z]{2}(,[A-Z]{2})*)?$ ]] \
      || bad "CRYPTO_BLOCK_COUNTRIES must be two-letter country codes separated by commas, for example ID"
    ;;
  *) bad "CRYPTO_ENABLED must be true or false, found '${crypto_enabled}'" ;;
esac

# A provider in sandbox mode settles with test money, but every paid order still adds
# real credit, and some sandbox pages let anyone mark a test payment as paid.
sandbox_live=()
[[ "${pay_provider}" == "tripay" && "${tripay_mode}" == "sandbox" ]] && sandbox_live+=("Tripay")
[[ "${pay_provider}" == "duitku" && "${duitku_mode}" == "sandbox" ]] && sandbox_live+=("Duitku")
if (( ${#sandbox_live[@]} > 0 )); then
  sandbox_warning="${sandbox_live[*]} runs in SANDBOX mode: test payments add REAL credit. Keep the test window short and check every order (RUNBOOK 12.4)"
fi

if (( payments_on == 1 )); then
  for key in BILLING_GATEWAY_TOKEN BILLING_SERVICE_USERNAME WEB_HOSTNAME; do
    [[ -n "$(env_get "${key}")" ]] || bad "payments are switched on but ${key} is empty in ${ENV_FILE} (RUNBOOK section 12)"
  done
fi

for pair in "PAY_IDR_PER_USD=$(pay PAY_IDR_PER_USD 16300)" "PAY_MIN_IDR=$(pay PAY_MIN_IDR 20000)" \
            "PAY_MAX_IDR=$(pay PAY_MAX_IDR 5000000)" "PAY_DAILY_MAX_IDR=$(pay PAY_DAILY_MAX_IDR 10000000)" \
            "PAY_MAX_OPEN_ORDERS=$(pay PAY_MAX_OPEN_ORDERS 3)" "PAY_ORDER_TTL_MIN=$(pay PAY_ORDER_TTL_MIN 60)" \
            "CRYPTO_MIN_IDR=$(pay CRYPTO_MIN_IDR 50000)"; do
  is_uint "${pair#*=}" || bad "${pair%%=*} must be a whole number without dots or commas, found '${pair#*=}'"
done
pay_min="$(pay PAY_MIN_IDR 20000)"; pay_max="$(pay PAY_MAX_IDR 5000000)"; pay_daily="$(pay PAY_DAILY_MAX_IDR 10000000)"
if is_uint "${pay_min}" && is_uint "${pay_max}" && is_uint "${pay_daily}"; then
  (( pay_min <= pay_max && pay_max <= pay_daily )) || bad "need PAY_MIN_IDR <= PAY_MAX_IDR <= PAY_DAILY_MAX_IDR (found ${pay_min}, ${pay_max}, ${pay_daily})"
  packs="$(pay PAY_PACKS_IDR 50000,100000,250000,500000)"
  if [[ "${packs}" =~ ^[1-9][0-9]*(,[1-9][0-9]*)*$ ]]; then
    for pack in ${packs//,/ }; do
      (( pack >= pay_min && pack <= pay_max )) || bad "pack ${pack} in PAY_PACKS_IDR is outside PAY_MIN_IDR..PAY_MAX_IDR"
    done
  else
    bad "PAY_PACKS_IDR must be whole rupiah amounts separated by commas, found '${packs}'"
  fi
fi

# One rate in two places: the billing service charges with .env, the website shows
# amounts with web/config.js. With payments on, a difference blocks the deploy (the
# website would refuse every payment anyway).
env_rate="$(pay PAY_IDR_PER_USD 16300)"
site_rate="$(web_config_rate "${DEPLOY_DIR}/web/config.js")"
if [[ -n "${site_rate}" && "${site_rate}" != "${env_rate}" ]]; then
  if (( payments_on == 1 )); then
    bad "PAY_IDR_PER_USD=${env_rate} in ${ENV_FILE} differs from currency.rate=${site_rate} in web/config.js; set both to the same number"
  else
    rate_warning="PAY_IDR_PER_USD=${env_rate} differs from currency.rate=${site_rate} in web/config.js (payments are off; fix before switching them on)"
  fi
fi

test_urls="$(env_get BILLING_TEST_BASE_URLS)"
if [[ -n "${test_urls}" ]]; then
  if [[ "${tripay_mode}" == "production" || "${duitku_mode}" == "production" || "${oxapay_mode}" == "production" ]]; then
    bad "BILLING_TEST_BASE_URLS is set next to a production provider mode; empty it on a real server"
  else
    test_url_warning="BILLING_TEST_BASE_URLS is set: payments go to mock providers (sandbox stack only)"
  fi
fi

# Sandbox-only switches of the billing service. The service itself refuses to start with
# PAY_SANDBOX_SKIP_READBACK next to a production mode; catching it here keeps a bad .env
# from replacing a working container.
case "$(pay PAY_SANDBOX_SKIP_READBACK false)" in
  false) ;;
  true)
    if [[ "${tripay_mode}" == "production" || "${duitku_mode}" == "production" || "${oxapay_mode}" == "production" ]]; then
      bad "PAY_SANDBOX_SKIP_READBACK=true is set next to a production provider mode; set it to false"
    else
      test_url_warning="${test_url_warning:+${test_url_warning}; }PAY_SANDBOX_SKIP_READBACK=true: callbacks are trusted without a read-back (sandbox only)"
    fi
    ;;
  *) bad "PAY_SANDBOX_SKIP_READBACK must be true or false" ;;
esac
case "$(pay CRYPTO_ALLOW_UNKNOWN_COUNTRY false)" in
  false) ;;
  true) [[ "${crypto_enabled}" != "true" || "${oxapay_mode}" != "production" ]] \
          || bad "CRYPTO_ALLOW_UNKNOWN_COUNTRY=true offers crypto to visitors of unknown country; it is for a sandbox without Cloudflare only" ;;
  *) bad "CRYPTO_ALLOW_UNKNOWN_COUNTRY must be true or false" ;;
esac
[[ "$(pay BILLING_POLL_SECONDS 60)" =~ ^[1-9][0-9]{0,3}$ ]] || bad "BILLING_POLL_SECONDS must be a whole number of seconds"
[[ "$(pay BILLING_LOG_LEVEL info)" =~ ^(debug|info|warning|error)$ ]] || bad "BILLING_LOG_LEVEL must be debug, info, warning or error"

if (( problems == 0 )); then
  compose config -q || bad "docker compose config rejected ${COMPOSE_FILE}"
fi

(( problems == 0 )) || die "preflight found ${problems} problem(s); nothing was changed"

if [[ -d "${DEPLOY_DIR}/web" && -z "$(env_get WEB_HOSTNAME)" ]]; then
  warn "WEB_HOSTNAME is empty in ${ENV_FILE}: the landing page and customer console have no public hostname"
fi
[[ -z "${rate_warning:-}" ]] || warn "${rate_warning}"
[[ -z "${test_url_warning:-}" ]] || warn "${test_url_warning}"
[[ -z "${crypto_warning:-}" ]] || warn "${crypto_warning}"
[[ -z "${sandbox_warning:-}" ]] || warn "${sandbox_warning}"
if [[ -n "${site_rate}" && "${env_rate}" == "16300" ]]; then
  warn "PAY_IDR_PER_USD is still the 16300 placeholder; set your own rate (RUNBOOK 12.7)"
fi
ok "preflight OK (${DEPLOY_DIR})"
