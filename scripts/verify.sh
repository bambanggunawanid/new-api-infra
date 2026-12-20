#!/usr/bin/env bash
# Verification matrix for the new-api gateway. Prints one PASS / FAIL / WARN line per
# check and exits non-zero when any check FAILs.
#
#   make verify         all checks (needs TEST_VIRTUAL_KEY, TEST_MODEL, RESERVED_PUBLIC_IP,
#                       PUBLIC_HOSTNAME in .env and a working tunnel)
#   make verify-local   checks 1, 2, 7, 9, 11 (as a warning), 12 and 14-18 only: enough
#                       to prove the containers are wired correctly before the tunnel,
#                       token and tailnet exist
#
# Environment:
#   VERIFY_SCOPE=full|local   which set of checks to run (default: full)
#   VERIFY_BASE_URL=...       override https://$PUBLIC_HOSTNAME for checks 3-5 (staging/tests)
#   VERIFY_WEB_BASE_URL=...   override https://$WEB_HOSTNAME for check 13 (staging/tests)
set -uo pipefail

# shellcheck source=scripts/lib.sh
source "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/lib.sh"

SCOPE="${VERIFY_SCOPE:-full}"
[[ "${SCOPE}" == "full" || "${SCOPE}" == "local" ]] || die "VERIFY_SCOPE must be 'full' or 'local'"

if [[ -t 1 ]]; then
  V_RED=$'\033[31m'; V_GREEN=$'\033[32m'; V_YELLOW=$'\033[33m'; V_OFF=$'\033[0m'
else
  V_RED=""; V_GREEN=""; V_YELLOW=""; V_OFF=""
fi

n_pass=0; n_fail=0; n_warn=0
pass()   { printf '%s[PASS]%s %s %s\n' "${V_GREEN}" "${V_OFF}" "$1" "$2"; n_pass=$((n_pass + 1)); }
fail()   { printf '%s[FAIL]%s %s %s\n' "${V_RED}" "${V_OFF}" "$1" "$2"; n_fail=$((n_fail + 1)); }
advise() { printf '%s[WARN]%s %s %s\n' "${V_YELLOW}" "${V_OFF}" "$1" "$2"; n_warn=$((n_warn + 1)); }

for tool in docker curl jq ss; do
  have "${tool}" || die "'${tool}' is required by verify.sh - run: sudo bash ${DEPLOY_DIR}/scripts/bootstrap.sh"
done
[[ -r "${ENV_FILE}" ]] || die "${ENV_FILE} is missing or unreadable for $(id -un)"

TMP="$(mktemp -d)"
trap 'rm -rf "${TMP}"' EXIT

PUBLIC_HOSTNAME="$(env_get PUBLIC_HOSTNAME)"
BASE_URL="${VERIFY_BASE_URL:-https://${PUBLIC_HOSTNAME}}"
TEST_KEY="$(env_get TEST_VIRTUAL_KEY)"
TEST_MODEL="$(env_get TEST_MODEL)"
WEB_HOSTNAME="$(env_get WEB_HOSTNAME)"

now_ms() { local t="${EPOCHREALTIME/[.,]/}"; printf '%s' "${t:0:${#t}-3}"; }

# Run a command as root when that is possible without a password prompt.
as_root() {
  if (( EUID == 0 )); then "$@"; elif sudo -n true 2>/dev/null; then sudo -n "$@"; else return 126; fi
}

printf 'new-api verification  scope=%s  deploy_dir=%s  %s\n' "${SCOPE}" "${DEPLOY_DIR}" "$(date -Is)"

# ------------------------------------------------------------------ check 1
check_01_local_status() {
  local id="01 new-api local status      " body
  if body="$(curl -fsS -m 10 http://127.0.0.1:3000/api/status 2>"${TMP}/c1.err")" \
     && jq -e '.success == true' >/dev/null 2>&1 <<<"${body}"; then
    pass "${id}" "127.0.0.1:3000/api/status success=true, version $(jq -r '.data.version // "?"' <<<"${body}")"
  else
    fail "${id}" "127.0.0.1:3000/api/status did not return success=true ($(head -c 160 "${TMP}/c1.err" | tr '\n' ' ')) - see: make logs SERVICE=new-api"
  fi
}

# ------------------------------------------------------------------ check 2
# A throwaway container on the compose bridge plays the role of cloudflared.
edge_probe() {
  local image="$1" url="$2"
  docker run --rm --network "${EDGE_NETWORK}" --entrypoint curl "${image}" \
    -s -m 10 -o /dev/null -w '%{http_code}' "${url}" 2>/dev/null
}

# edge_fetch IMAGE URL [CURL ARGS...] -> the response body, then a last line with the
# HTTP status (000 when the connection failed). Same position as edge_probe.
edge_fetch() {
  local image="$1" url="$2"
  shift 2
  docker run --rm --network "${EDGE_NETWORK}" --entrypoint curl "${image}" \
    -s -m 15 -w '\n%{http_code}' "$@" "${url}" 2>/dev/null
}

# split_fetch OUTPUT -> sets FETCH_BODY and FETCH_CODE from edge_fetch output.
split_fetch() {
  FETCH_CODE="${1##*$'\n'}"
  FETCH_BODY="${1%$'\n'*}"
  [[ "${FETCH_CODE}" =~ ^[0-9]{3}$ ]] || { FETCH_CODE="000"; FETCH_BODY=""; }
}

edge_image() { docker inspect -f '{{.Image}}' "${CT_EDGE}" 2>/dev/null; }

check_02_edge_internal() {
  local id="02 edge-proxy internal path  " image root_code v1_code deny_code deny_rc
  image="$(docker inspect -f '{{.Image}}' "${CT_EDGE}" 2>/dev/null)"
  if [[ -z "${image}" ]]; then
    fail "${id}" "container ${CT_EDGE} does not exist"
    return
  fi
  root_code="$(edge_probe "${image}" "http://edge-proxy/")"
  v1_code="$(edge_probe "${image}" "http://edge-proxy/v1/models")"
  deny_code="$(edge_probe "${image}" "http://edge-proxy/.env")"; deny_rc=$?
  if [[ "${root_code}" == "404" && "${v1_code}" == "401" && "${deny_code}" == "000" && "${deny_rc}" -ne 0 ]]; then
    pass "${id}" "/ -> 404 (edge), /v1/models without token -> 401 (new-api), /.env -> connection closed (444)"
  else
    fail "${id}" "expected / 404, /v1/models 401, /.env closed; got / ${root_code:-none}, /v1/models ${v1_code:-none}, /.env ${deny_code:-none} (502 = new-api unreachable from edge-proxy)"
  fi
}

# ------------------------------------------------------------------ check 3
check_03_public_models() {
  local id="03 public /v1/models (token) " code
  if [[ -z "${TEST_KEY}" ]]; then
    fail "${id}" "TEST_VIRTUAL_KEY is empty in ${ENV_FILE} (create a throwaway token in the dashboard)"
    return
  fi
  code="$(curl -sS -m 30 -o "${TMP}/models.json" -w '%{http_code}' \
    -H "Authorization: Bearer ${TEST_KEY}" "${BASE_URL}/v1/models" 2>"${TMP}/c3.err")"
  if [[ "${code}" == "200" ]] && jq -e '(.data | type) == "array" and (.data | length) > 0' >/dev/null 2>&1 < "${TMP}/models.json"; then
    pass "${id}" "${BASE_URL}/v1/models -> 200 with $(jq '.data | length' < "${TMP}/models.json") models"
  else
    fail "${id}" "${BASE_URL}/v1/models -> HTTP ${code:-none} $(head -c 200 "${TMP}/models.json" 2>/dev/null | tr '\n' ' ') $(head -c 160 "${TMP}/c3.err" | tr '\n' ' ')"
  fi
}

# ------------------------------------------------------------------ check 4
check_04_public_sse() {
  local id="04 public SSE streaming      " payload code min_spread line ts
  local events=0 distinct=0 done_seen=0 first_ts="" last_ts="" prev_ts="" max_gap=0 last_payload="" spread=0
  if [[ -z "${TEST_KEY}" || -z "${TEST_MODEL}" ]]; then
    fail "${id}" "TEST_VIRTUAL_KEY and TEST_MODEL must both be set in ${ENV_FILE}"
    return
  fi
  min_spread="$(env_get SSE_MIN_SPREAD_MS)"
  [[ "${min_spread}" =~ ^[0-9]+$ ]] || min_spread=100

  payload="$(jq -cn --arg model "${TEST_MODEL}" '{
    model: $model, stream: true, max_tokens: 200,
    messages: [{role: "user", content: "Count from 1 to 40. Output one number per line and nothing else."}]
  }')"

  # Timestamp every line as it arrives; a buffered response shows up as one burst.
  curl -sS -N -m 90 -D "${TMP}/sse.headers" \
    -H "Authorization: Bearer ${TEST_KEY}" -H 'Content-Type: application/json' \
    -H 'Accept: text/event-stream' -d "${payload}" \
    "${BASE_URL}/v1/chat/completions" 2>"${TMP}/sse.err" \
    | while IFS= read -r line || [[ -n "${line}" ]]; do
        printf '%s\t%s\n' "$(now_ms)" "${line%$'\r'}"
      done > "${TMP}/sse.tsv"

  code="$(awk 'toupper($1) ~ /^HTTP\// {c=$2} END {print c}' "${TMP}/sse.headers" 2>/dev/null)"
  if [[ "${code}" != "200" ]]; then
    fail "${id}" "HTTP ${code:-none} from ${BASE_URL}/v1/chat/completions (model ${TEST_MODEL}): $(cut -f2- "${TMP}/sse.tsv" | head -c 240 | tr '\n' ' ') $(head -c 160 "${TMP}/sse.err" | tr '\n' ' ')"
    return
  fi

  : > "${TMP}/sse.payloads"
  while IFS=$'\t' read -r ts line; do
    [[ -n "${prev_ts}" ]] && (( ts - prev_ts > max_gap )) && max_gap=$((ts - prev_ts))
    prev_ts="${ts}"
    [[ "${line}" == data:* ]] || continue
    last_payload="${line#data:}"
    last_payload="${last_payload# }"
    if [[ "${last_payload}" == "[DONE]" ]]; then
      done_seen=1
      continue
    fi
    events=$((events + 1))
    [[ -n "${first_ts}" ]] || first_ts="${ts}"
    last_ts="${ts}"
    printf '%s\n' "${last_payload}" >> "${TMP}/sse.payloads"
  done < "${TMP}/sse.tsv"
  distinct="$(sort -u "${TMP}/sse.payloads" | wc -l)"
  [[ -n "${first_ts}" ]] && spread=$((last_ts - first_ts))

  if (( events < 2 || distinct < 2 )); then
    fail "${id}" "expected >= 2 distinct data events, got ${events} (${distinct} distinct)"
  elif (( done_seen == 0 )) || [[ "${last_payload}" != "[DONE]" ]]; then
    fail "${id}" "stream did not end with 'data: [DONE]' (${events} events received; cut off?)"
  elif (( max_gap > 30000 )); then
    fail "${id}" "stream stalled: ${max_gap} ms between two lines"
  elif (( spread < min_spread )); then
    fail "${id}" "${events} events arrived within ${spread} ms (< ${min_spread} ms): the response is being buffered somewhere between new-api and the client"
  else
    pass "${id}" "${events} data events over ${spread} ms, clean [DONE], longest gap ${max_gap} ms (model ${TEST_MODEL})"
  fi
}

# ------------------------------------------------------------------ check 5
check_05_public_unauthenticated() {
  local id="05 public /v1 without token  " code
  code="$(curl -sS -m 30 -o "${TMP}/noauth.json" -w '%{http_code}' "${BASE_URL}/v1/models" 2>"${TMP}/c5.err")"
  if [[ "${code}" == "401" ]] && jq -e '.error.message | length > 0' >/dev/null 2>&1 < "${TMP}/noauth.json"; then
    pass "${id}" "401 with JSON error (type $(jq -r '.error.type' < "${TMP}/noauth.json")): tunnel, edge-proxy and auth are wired"
  else
    fail "${id}" "expected 401 JSON, got HTTP ${code:-none} $(head -c 200 "${TMP}/noauth.json" 2>/dev/null | tr '\n' ' ') $(head -c 160 "${TMP}/c5.err" | tr '\n' ' ')"
  fi
}

# ------------------------------------------------------------------ check 6
check_06_tailscale() {
  local id="06 tailscale serve (admin)   " status serve backend dns ip problems=()
  if ! have tailscale; then
    fail "${id}" "tailscale is not installed - run bootstrap"
    return
  fi
  status="$(tailscale status --json 2>/dev/null)" || status=""
  backend="$(jq -r '.BackendState // "unknown"' <<<"${status}" 2>/dev/null)"
  dns="$(jq -r '.Self.DNSName // ""' <<<"${status}" 2>/dev/null)"; dns="${dns%.}"
  ip="$(jq -r '.Self.TailscaleIPs[0] // ""' <<<"${status}" 2>/dev/null)"
  [[ "${backend}" == "Running" ]] || problems+=("tailscaled state is '${backend:-unknown}' (run: sudo tailscale up)")

  serve="$(tailscale serve status --json 2>/dev/null)" || serve=""
  if ! jq -e '[.Web // {} | .[] | .Handlers // {} | .[] | .Proxy // ""] | any(test("127\\.0\\.0\\.1:3000"))' >/dev/null 2>&1 <<<"${serve}"; then
    problems+=("no serve route to http://127.0.0.1:3000 (run: sudo tailscale serve --bg http://127.0.0.1:3000)")
  fi
  # The operator console: https://<node>:8443 -> 127.0.0.1:8082 (ops-proxy).
  if ! jq -e --arg tp ":${OPS_TAILNET_PORT}" --arg lp "127.0.0.1:${OPS_HOST_PORT}" '
       [.Web // {} | to_entries[] | select(.key | endswith($tp)) | .value.Handlers // {} | .[] | .Proxy // ""]
       | any(contains($lp))' >/dev/null 2>&1 <<<"${serve}"; then
    problems+=("no serve route :${OPS_TAILNET_PORT} -> http://127.0.0.1:${OPS_HOST_PORT} for the operator console (run: sudo tailscale serve --bg --https=${OPS_TAILNET_PORT} http://127.0.0.1:${OPS_HOST_PORT})")
  fi
  if jq -e '[.AllowFunnel // {} | .[]] | any(. == true)' >/dev/null 2>&1 <<<"${serve}"; then
    problems+=("FUNNEL IS ON: the dashboard is exposed to the internet (run now: sudo tailscale funnel reset)")
  fi
  if [[ -n "${ip}" ]]; then
    tailscale whois --json "${ip}" >/dev/null 2>&1 || problems+=("tailnet lookup of this host (${ip}) failed")
  fi

  if (( ${#problems[@]} == 0 )); then
    pass "${id}" "https://${dns} -> 127.0.0.1:3000, https://${dns}:${OPS_TAILNET_PORT} -> 127.0.0.1:${OPS_HOST_PORT}, funnel off, node ${ip} known to the tailnet"
  else
    fail "${id}" "$(IFS=';'; printf '%s' "${problems[*]}")"
  fi
}

# ------------------------------------------------------------------ check 7
check_07_containers() {
  local id="07 containers healthy        " name info status health restarts restarting started age problems=() summary=()
  for name in "${ALL_CONTAINERS[@]}"; do
    info="$(docker inspect -f '{{.State.Status}}|{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}|{{.RestartCount}}|{{.State.Restarting}}|{{.State.StartedAt}}' "${name}" 2>/dev/null)"
    if [[ -z "${info}" ]]; then
      problems+=("${name}: container missing")
      continue
    fi
    IFS='|' read -r status health restarts restarting started <<<"${info}"
    age=$(( $(date +%s) - $(date -d "${started}" +%s 2>/dev/null || echo 0) ))
    if [[ "${status}" != "running" || "${restarting}" == "true" ]]; then
      problems+=("${name}: state ${status}")
    elif [[ "${health}" != "healthy" ]]; then
      problems+=("${name}: health ${health}")
    elif (( restarts > 0 && age < 300 )); then
      problems+=("${name}: restarted ${restarts}x, last start ${age}s ago (crash loop?)")
    else
      summary+=("${name} up ${age}s")
    fi
  done
  if (( ${#problems[@]} == 0 )); then
    pass "${id}" "$(IFS=','; printf '%s' "${summary[*]}")"
  else
    fail "${id}" "$(IFS=';'; printf '%s' "${problems[*]}") - see: make logs"
  fi
}

# ------------------------------------------------------------------ check 8
check_08_backup_age() {
  local id="08 backup freshness          " newest newest_ts age_h problems=() billing_newest billing_age=""
  newest="$(find "${DEPLOY_DIR}/backup" -type f -name '*.db.gz' ! -name 'billing-*' -printf '%T@ %p\n' 2>/dev/null | sort -n | tail -n 1)"
  if [[ -z "${newest}" ]]; then
    fail "${id}" "no *.db.gz under ${DEPLOY_DIR}/backup - run: make backup"
    return
  fi
  newest_ts="${newest%% *}"; newest_ts="${newest_ts%.*}"
  age_h=$(( ( $(date +%s) - newest_ts ) / 3600 ))
  (( age_h < 25 )) || problems+=("newest backup is ${age_h}h old (limit 25h): ${newest#* }")
  # The billing database holds paid orders; it must be in every daily backup once it exists.
  # None at all only means billing.db appeared after the last backup run (its first deploy:
  # the pre-deploy backup ran before the container existed), so that is a warning.
  if [[ -f "${DEPLOY_DIR}/billing-data/billing.db" ]]; then
    billing_newest="$(find "${DEPLOY_DIR}/backup" -type f -name 'billing-*.db.gz' -printf '%T@ %p\n' 2>/dev/null | sort -n | tail -n 1)"
    if [[ -z "${billing_newest}" ]]; then
      billing_age=", no billing backup yet"
      advise "${id}" "billing-data/billing.db is not in any backup yet - run: make backup"
    else
      billing_age=$(( ( $(date +%s) - ${billing_newest%%.*} ) / 3600 ))
      (( billing_age < 25 )) || problems+=("newest billing backup is ${billing_age}h old (limit 25h): ${billing_newest#* }")
      billing_age=", billing ${billing_age}h old"
    fi
  fi
  if have systemctl; then
    systemctl is-active --quiet newapi-backup.timer 2>/dev/null || problems+=("newapi-backup.timer is not active (re-run bootstrap)")
  fi
  if (( ${#problems[@]} == 0 )); then
    pass "${id}" "newest ${newest#* } (${age_h}h old${billing_age}), timer active"
  else
    fail "${id}" "$(IFS=';'; printf '%s' "${problems[*]}")"
  fi
  [[ -n "$(env_get BACKUP_RCLONE_REMOTE)" ]] \
    || advise "${id}" "BACKUP_RCLONE_REMOTE is empty: backups exist only on this VM"
}

# ------------------------------------------------------------------ check 9
check_09_exposure() {
  local id="09 no public listeners       " expected=" tcp/22 udp/41641 " extra entry proto laddr addr port key
  local forbidden=() surprises=() published rules rule_ports note=""
  extra="$(env_get EXPECTED_WILDCARD_LISTENERS)"
  for entry in ${extra//,/ }; do expected+="${entry} "; done

  while read -r proto _ _ _ laddr _; do
    [[ -n "${laddr:-}" ]] || continue
    addr="${laddr%:*}"; port="${laddr##*:}"
    case "${addr}" in
      "0.0.0.0"|"*"|"[::]"|"0.0.0.0%"*|"[::]%"*) ;;
      *) continue ;;
    esac
    key="${proto}/${port}"
    if [[ "${proto}" == "tcp" && " 80 443 3000 8081 8082 8090 8091 20241 " == *" ${port} "* ]]; then
      forbidden+=("${key} on ${addr}")
      continue
    fi
    [[ "${expected}" == *" ${key} "* ]] || surprises+=("${key}")
  done < <(ss -H -tuln 2>/dev/null)

  published="$(docker ps --format '{{.Names}} {{.Ports}}' 2>/dev/null | grep -E '(0\.0\.0\.0|\[::\]|:::)[^ ]*->' || true)"
  [[ -z "${published}" ]] || forbidden+=("container port published on all interfaces: ${published//$'\n'/, }")

  # Inbound ACCEPT rules in the instance firewall: only SSH (22) may ever be there.
  if rules="$(as_root iptables -S INPUT 2>/dev/null)"; then
    rule_ports="$(grep -E -- '-j ACCEPT' <<<"${rules}" | grep -oE -- '--dports? [0-9:,]+' | awk '{print $2}' | tr ',' '\n' | grep -vx '22' | sort -u | tr '\n' ' ' || true)"
    [[ -z "${rule_ports// /}" ]] || forbidden+=("iptables INPUT accepts extra inbound port(s): ${rule_ports}")
    if grep -qE -- '--dport 22 .*-j ACCEPT' <<<"${rules}"; then note=", public :22 still open in iptables"; else note=", :22 closed in iptables"; fi
  else
    note=", iptables INPUT scan skipped (needs root)"
  fi

  if (( ${#forbidden[@]} > 0 )); then
    fail "${id}" "$(IFS=';'; printf '%s' "${forbidden[*]}")"
  else
    pass "${id}" "no service or container is bound to a public interface${note}"
  fi
  if (( ${#surprises[@]} > 0 )); then
    advise "${id}" "unexpected wildcard listener(s): $(printf '%s\n' "${surprises[@]}" | sort -u | tr '\n' ' ')- inspect with 'sudo ss -tulpen'; list wanted ones in EXPECTED_WILDCARD_LISTENERS"
  fi
}

# ------------------------------------------------------------------ check 10
check_10_reserved_ip() {
  local id="10 reserved public IP        " want got="" url
  want="$(env_get RESERVED_PUBLIC_IP)"
  if [[ -z "${want}" ]]; then
    fail "${id}" "RESERVED_PUBLIC_IP is empty in ${ENV_FILE} (reserve the IP in the OCI console, then record it)"
    return
  fi
  for url in https://ifconfig.me/ip https://api.ipify.org https://checkip.amazonaws.com; do
    got="$(curl -4 -fsS -m 10 "${url}" 2>/dev/null | tr -d '[:space:]')"
    [[ "${got}" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ ]] && break
    got=""
  done
  if [[ -z "${got}" ]]; then
    fail "${id}" "could not determine the current egress IP (ifconfig.me, ipify, checkip all failed)"
  elif [[ "${got}" == "${want}" ]]; then
    pass "${id}" "egress IP ${got} equals RESERVED_PUBLIC_IP"
  else
    fail "${id}" "egress IP is ${got} but RESERVED_PUBLIC_IP=${want}: the reserved IP is not attached (or the record is stale)"
  fi
}

# ------------------------------------------------------------------ check 11
check_11_pins() {
  local id="11 images digest-pinned      " key floating=()
  for key in "${PIN_KEYS[@]}"; do
    is_digest_pin "$(env_get "${key}")" || floating+=("${key}=$(env_get "${key}")")
  done
  if (( ${#floating[@]} == 0 )); then
    pass "${id}" "$(IFS=','; printf '%s' "${PIN_KEYS[*]}" | sed 's/,/, /g') are sha256 pins"
  elif [[ "${SCOPE}" == "local" ]]; then
    advise "${id}" "floating tag(s): ${floating[*]} - run: make pin-tag (or, before a first deploy: make prepin SERVICE=billing)"
  else
    fail "${id}" "floating tag(s): ${floating[*]} - run: make pin-tag (or, before a first deploy: make prepin SERVICE=billing)"
  fi
}

# ------------------------------------------------------------------ check 12
# The web door (edge-proxy :8080): the site is served, customer endpoints answer, and
# admin endpoints are NOT reachable through it.
check_12_web_door_internal() {
  local id="12 web door (internal)       " image path code want problems=()
  image="$(docker inspect -f '{{.Image}}' "${CT_EDGE}" 2>/dev/null)"
  if [[ -z "${image}" ]]; then
    fail "${id}" "container ${CT_EDGE} does not exist"
    return
  fi
  for want in "200 /" "200 /console/" "200 /config.js" "200 /api/status" "200 /docs/" "200 /pay/return/" \
              "404 /api/option/" "404 /api/channel/" "404 /api/user/" "404 /api/redemption/" "404 /api/setup" "404 /v1/models" \
              "404 /api/billing/status" "404 /api/billing/orders" "404 /api/pay/admin/orders"; do
    path="${want#* }"
    code="$(edge_probe "${image}" "http://edge-proxy:8080${path}")"
    [[ "${code}" == "${want%% *}" ]] || problems+=("${path} -> ${code:-none} (expected ${want%% *})")
  done
  if (( ${#problems[@]} == 0 )); then
    pass "${id}" "site, docs, payment return page and customer endpoints answer; settings, channels, user admin, redemption admin, setup and billing operator endpoints are closed (404)"
  else
    fail "${id}" "$(IFS=';'; printf '%s' "${problems[*]}")"
  fi
}

# ------------------------------------------------------------------ check 13
check_13_public_website() {
  local id="13 public website            " base home_code status_code admin_code
  if [[ -z "${WEB_HOSTNAME}" && -z "${VERIFY_WEB_BASE_URL:-}" ]]; then
    advise "${id}" "WEB_HOSTNAME is empty in ${ENV_FILE}: the landing page and console are not checked from outside"
    return
  fi
  base="${VERIFY_WEB_BASE_URL:-https://${WEB_HOSTNAME}}"
  home_code="$(curl -sS -m 30 -o "${TMP}/home.html" -w '%{http_code}' "${base}/" 2>"${TMP}/c13.err")"
  status_code="$(curl -sS -m 30 -o /dev/null -w '%{http_code}' "${base}/api/status" 2>/dev/null)"
  admin_code="$(curl -sS -m 30 -o /dev/null -w '%{http_code}' "${base}/api/option/" 2>/dev/null)"
  if [[ "${home_code}" == "200" && "${status_code}" == "200" && "${admin_code}" == "404" ]] && grep -q '/console/' "${TMP}/home.html"; then
    pass "${id}" "${base}/ -> 200, /api/status -> 200, /api/option/ -> 404 (admin API not exposed)"
  else
    fail "${id}" "${base}: / -> ${home_code:-none}, /api/status -> ${status_code:-none}, /api/option/ -> ${admin_code:-none} (expected 200, 200, 404) $(head -c 160 "${TMP}/c13.err" | tr '\n' ' ')"
  fi
}

# ------------------------------------------------------------------ check 14
# Billing service: healthy on the bridge, its public price list answers through the web
# door, and nothing of it is reachable through the API door.
check_14_billing() {
  local id="14 billing service           " image problems=() config_code api_door
  image="$(edge_image)"
  if [[ -z "${image}" ]]; then
    fail "${id}" "container ${CT_EDGE} does not exist"
    return
  fi
  [[ "$(edge_probe "${image}" "http://${BILLING_ADDR}:8090/healthz")" == "200" ]] \
    || problems+=("http://${BILLING_ADDR}:8090/healthz did not answer 200 (see: make billing-logs)")
  split_fetch "$(edge_fetch "${image}" "http://edge-proxy:8080/api/pay/config" -H 'CF-IPCountry: SG')"
  config_code="${FETCH_CODE}"
  if [[ "${config_code}" != "200" ]] \
     || ! jq -e '.success == true and (.data.enabled | type) == "boolean" and (.data.rate | type) == "number"' >/dev/null 2>&1 <<<"${FETCH_BODY}"; then
    problems+=("GET /api/pay/config on the web door -> ${config_code}, expected 200 JSON with success, enabled and rate: $(head -c 160 <<<"${FETCH_BODY}" | tr '\n' ' ')")
  fi
  api_door="$(edge_probe "${image}" "http://edge-proxy/api/pay/config")"
  [[ "${api_door}" == "000" ]] || problems+=("the API door answered /api/pay/config with ${api_door}; it must close the connection")
  if (( ${#problems[@]} == 0 )); then
    pass "${id}" "healthy on ${BILLING_ADDR}:8090, /api/pay/config answers on the web door (payments $(jq -r 'if .data.enabled then "on" else "off" end' <<<"${FETCH_BODY}")), closed on the API door"
  else
    fail "${id}" "$(IFS=';'; printf '%s' "${problems[*]}")"
  fi
}

# ------------------------------------------------------------------ check 15
# A forged webhook (no valid signature) is refused, and never with a 5xx (a 5xx invites
# the sender to retry). Nothing is credited: the body names no real order.
check_15_forged_webhooks() {
  local id="15 forged webhooks refused   " image provider problems=() codes=() body
  image="$(edge_image)"
  [[ -n "${image}" ]] || { fail "${id}" "container ${CT_EDGE} does not exist"; return; }
  for provider in tripay duitku oxapay; do
    case "${provider}" in
      tripay) body='{"reference":"VERIFY-FORGED","merchant_ref":"TU-00000000-VERIFY","status":"PAID","total_amount":50000}'
              split_fetch "$(edge_fetch "${image}" "http://edge-proxy:8080/api/pay/webhook/tripay" -X POST \
                -H 'Content-Type: application/json' -H 'X-Callback-Event: payment_status' \
                -H 'X-Callback-Signature: 0000000000000000000000000000000000000000000000000000000000000000' --data-raw "${body}")" ;;
      duitku) split_fetch "$(edge_fetch "${image}" "http://edge-proxy:8080/api/pay/webhook/duitku" -X POST \
                -H 'Content-Type: application/x-www-form-urlencoded' \
                --data-raw 'merchantCode=VERIFY&amount=50000&merchantOrderId=TU-00000000-VERIFY&resultCode=00&reference=VERIFY&signature=00')" ;;
      oxapay) split_fetch "$(edge_fetch "${image}" "http://edge-proxy:8080/api/pay/webhook/oxapay" -X POST \
                -H 'Content-Type: application/json' -H 'HMAC: 00' \
                --data-raw '{"track_id":"VERIFY-FORGED","status":"Paid","order_id":"TU-00000000-VERIFY","amount":50000}')" ;;
    esac
    codes+=("${provider} ${FETCH_CODE}")
    if [[ ! "${FETCH_CODE}" =~ ^[24][0-9][0-9]$ ]]; then
      problems+=("${provider}: HTTP ${FETCH_CODE} (expected a refusal below 500)")
    elif [[ "${FETCH_CODE}" == "404" && "${FETCH_BODY}" == '{"success":false,"message":"Not found."}' ]]; then
      # nginx's own 404 has no "code"; billing's (provider not configured) has one.
      problems+=("${provider}: the web door does not route the webhook (404 from nginx)")
    elif grep -qE '"success"[[:space:]]*:[[:space:]]*true' <<<"${FETCH_BODY}" || [[ "${FETCH_BODY}" == "ok" || "${FETCH_BODY}" == "OK" ]]; then
      problems+=("${provider}: a forged callback was ACCEPTED: $(head -c 120 <<<"${FETCH_BODY}")")
    fi
  done
  if (( ${#problems[@]} == 0 )); then
    pass "${id}" "unsigned callbacks refused without 5xx ($(IFS=','; printf '%s' "${codes[*]}"))"
  else
    fail "${id}" "$(IFS=';'; printf '%s' "${problems[*]}")"
  fi
}

# ------------------------------------------------------------------ check 16
# The key guard sits in front of key creation on the web door: a key without a spend cap
# is refused by the billing service (400 KEY_CAP_REQUIRED) before any session check, so
# no account is needed to prove the route.
check_16_key_guard() {
  local id="16 key guard (spend caps)    " image i problems=() wants bodies
  image="$(edge_image)"
  [[ -n "${image}" ]] || { fail "${id}" "container ${CT_EDGE} does not exist"; return; }
  # The gateway reads field names without regard to case and lets the last of two equal names
  # win, so other spellings and duplicates must be refused too, not only the plain field.
  wants=(KEY_CAP_REQUIRED BAD_REQUEST BAD_REQUEST BAD_REQUEST)
  bodies=('{"name":"verify-guard","unlimited_quota":true,"remain_quota":0,"expired_time":-1}'
          '{"name":"verify-guard","remain_quota":1000,"Unlimited_Quota":true,"expired_time":-1}'
          '{"name":"verify-guard","remain_quota":1000,"unlimited_quota":false,"unlimited_quota":true}'
          '{"name":"verify-guard","remain_quota":1000,"Group":"vip"}')
  for i in "${!bodies[@]}"; do
    split_fetch "$(edge_fetch "${image}" "http://edge-proxy:8080/api/token/" -X POST -H 'Content-Type: application/json' \
      --data-raw "${bodies[i]}")"
    if ! { [[ "${FETCH_CODE}" == "400" ]] \
           && jq -e --arg c "${wants[i]}" '.success == false and .code == $c' >/dev/null 2>&1 <<<"${FETCH_BODY}"; }; then
      problems+=("${bodies[i]} -> ${FETCH_CODE} $(head -c 120 <<<"${FETCH_BODY}" | tr '\n' ' ') (expected 400 ${wants[i]})")
    fi
  done
  if (( ${#problems[@]} == 0 )); then
    pass "${id}" "POST /api/token/ without a cap, with another spelling of a field or a field twice -> 400 (billing key guard)"
  else
    fail "${id}" "$(IFS=';'; printf '%s' "${problems[*]}") (is the request reaching new-api directly?)"
  fi
}

# ------------------------------------------------------------------ check 17
# The operator door: answers on 127.0.0.1:8082 from the host (as tailscale serve does)
# with its own headers, reaches the gateway and billing behind it, and refuses every
# other peer, e.g. a container on the bridge in cloudflared's position.
check_17_operator_door() {
  local id="17 operator door (ops-proxy) " image problems=() headers code bridge
  headers="$(curl -s -m 10 -D - -o /dev/null "http://127.0.0.1:${OPS_HOST_PORT}/" 2>/dev/null | tr -d '\r')"
  code="$(awk 'toupper($1) ~ /^HTTP\// {c=$2} END {print c}' <<<"${headers}")"
  if [[ "${code}" != "200" ]]; then
    problems+=("http://127.0.0.1:${OPS_HOST_PORT}/ -> ${code:-no answer} (403 = the host's address is not the bridge gateway; see RUNBOOK 13.5)")
  else
    grep -qi "^content-security-policy: default-src 'self'" <<<"${headers}" || problems+=("no Content-Security-Policy on the operator console")
    grep -qi '^cache-control: no-store' <<<"${headers}" || problems+=("the console page may be cached (Cache-Control is not no-store)")
  fi
  split_fetch "$(curl -s -m 10 -w '\n%{http_code}' "http://127.0.0.1:${OPS_HOST_PORT}/api/status" 2>/dev/null)"
  { [[ "${FETCH_CODE}" == "200" ]] && jq -e '.success == true' >/dev/null 2>&1 <<<"${FETCH_BODY}"; } \
    || problems+=("/api/status through the operator door -> ${FETCH_CODE}")
  code="$(curl -s -m 10 -o /dev/null -w '%{http_code}' "http://127.0.0.1:${OPS_HOST_PORT}/api/billing/status" 2>/dev/null)"
  [[ "${code}" == "401" ]] || problems+=("/api/billing/status without a session -> ${code} (expected 401 from billing)")
  image="$(edge_image)"
  if [[ -n "${image}" ]]; then
    bridge="$(edge_probe "${image}" "http://${OPS_ADDR}:8082/api/status")"
    [[ "${bridge}" == "403" ]] || problems+=("a container on the bridge got ${bridge} from ${OPS_ADDR}:8082 (expected 403: the peer guard is not working)")
  else
    problems+=("container ${CT_EDGE} does not exist (needed for the bridge-side probe)")
  fi
  if (( ${#problems[@]} == 0 )); then
    pass "${id}" "127.0.0.1:${OPS_HOST_PORT} serves the console, /api/ and /api/billing/; a bridge peer gets 403"
  else
    fail "${id}" "$(IFS=';'; printf '%s' "${problems[*]}")"
  fi
}

# ------------------------------------------------------------------ check 18
# One rupiah rate: PAY_IDR_PER_USD in .env, currency.rate in web/config.js, and the rate
# the running billing service actually uses (a changed .env needs make restart SERVICE=billing).
check_18_rate() {
  local id="18 rupiah rate in step       " env_rate site_rate live_rate image problems=()
  env_rate="$(env_get PAY_IDR_PER_USD)"; env_rate="${env_rate:-16300}"
  site_rate="$(web_config_rate "${DEPLOY_DIR}/web/config.js")"
  [[ -n "${site_rate}" ]] || problems+=("could not read currency.rate from ${DEPLOY_DIR}/web/config.js")
  [[ -z "${site_rate}" || "${site_rate}" == "${env_rate}" ]] \
    || problems+=("PAY_IDR_PER_USD=${env_rate} in .env but currency.rate=${site_rate} in web/config.js")
  image="$(edge_image)"
  if [[ -n "${image}" ]]; then
    split_fetch "$(edge_fetch "${image}" "http://edge-proxy:8080/api/pay/config")"
    live_rate="$(jq -r '.data.rate // empty' 2>/dev/null <<<"${FETCH_BODY}")"
    [[ "${live_rate}" == "${env_rate}" ]] \
      || problems+=("the running billing service uses rate ${live_rate:-unknown}, .env says ${env_rate} (run: make restart SERVICE=billing)")
  fi
  if (( ${#problems[@]} == 0 )); then
    pass "${id}" "Rp ${env_rate} per USD in .env, web/config.js and the running billing service"
    [[ "${env_rate}" != "16300" ]] || advise "${id}" "16300 is the shipped placeholder; set your own rate (RUNBOOK 12.7)"
  else
    fail "${id}" "$(IFS=';'; printf '%s' "${problems[*]}")"
  fi
}

# ------------------------------------------------------------------ advisories
advisories() {
  local id="-- host advisory             " used unit
  used="$(df --output=pcent "${DEPLOY_DIR}" 2>/dev/null | tail -n 1 | tr -dc '0-9')"
  if [[ -n "${used}" ]] && (( used >= 80 )); then
    advise "${id}" "disk holding ${DEPLOY_DIR} is ${used}% full (RUNBOOK section 5)"
  fi
  [[ ! -f /var/run/reboot-required ]] || advise "${id}" "a security update needs a reboot (plan a quiet window: sudo reboot)"
  for unit in newapi-backup.service newapi-backup.timer; do
    if [[ -f "/etc/systemd/system/${unit}" && -f "${DEPLOY_DIR}/systemd/${unit}" ]] \
       && ! cmp -s "/etc/systemd/system/${unit}" "${DEPLOY_DIR}/systemd/${unit}"; then
      advise "${id}" "installed ${unit} differs from the kit - re-run: sudo bash ${DEPLOY_DIR}/scripts/bootstrap.sh"
    fi
  done
}

check_01_local_status
check_02_edge_internal
if [[ "${SCOPE}" == "full" ]]; then
  check_03_public_models
  check_04_public_sse
  check_05_public_unauthenticated
  check_06_tailscale
fi
check_07_containers
if [[ "${SCOPE}" == "full" ]]; then
  check_08_backup_age
fi
check_09_exposure
if [[ "${SCOPE}" == "full" ]]; then
  check_10_reserved_ip
fi
check_11_pins
check_12_web_door_internal
if [[ "${SCOPE}" == "full" ]]; then
  check_13_public_website
fi
check_14_billing
check_15_forged_webhooks
check_16_key_guard
check_17_operator_door
check_18_rate
advisories

printf '\n%d passed, %d failed, %d warnings (scope: %s)\n' "${n_pass}" "${n_fail}" "${n_warn}" "${SCOPE}"
if (( n_fail > 0 )); then
  printf '%sVERIFY FAILED%s\n' "${V_RED}" "${V_OFF}"
  exit 1
fi
printf '%sVERIFY OK%s\n' "${V_GREEN}" "${V_OFF}"
