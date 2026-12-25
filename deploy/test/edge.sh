#!/usr/bin/env bash
# Starts the real Compose file with a stand-in for the server and proves what the two nginx doors promise: routes, doors,
# forged headers, sizes, limits, texts of errors, maintenance, a switch of the slot, logs, and who can reach whom.
#
# It uses its own project name, the networks 172.31.x.0/24 and port 18082, so it can run beside a real stack.
# Takes about a minute. KEEP=1 leaves everything running to look around.
set -Eeuo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
work="$(mktemp -d)"
project="${PROJECT:-blance-edge-test}"
net="${NET:-172.31}"
port="${OPS_PORT:-18082}"
failed=0

ok()  { printf 'ok    %s\n' "$*"; }
bad() { printf 'FAIL  %s\n' "$*" >&2; failed=1; }

example() { sed -n "s/^$1=//p" "${root}/.env.example"; }
zero="sha256:$(printf '0%.0s' {1..64})"
export CORE_IMAGE=example/blance CORE_BLUE_DIGEST="${zero}" CORE_GREEN_DIGEST="${zero}" TUNNEL_TOKEN=example
NGINX_PIN="$(example NGINX_PIN)" CLOUDFLARED_PIN="$(example CLOUDFLARED_PIN)" LITESTREAM_PIN="$(example LITESTREAM_PIN)"
export NGINX_PIN CLOUDFLARED_PIN LITESTREAM_PIN BLANCE_DIR="${work}" STANDIN="${work}/standin"

compose() {
  docker compose --env-file /dev/null --project-name "${project}" --file "${work}/compose/compose.yml" --file "${work}/standin.yml" \
    --profile '*' "$@"
}
stop() { [[ "${KEEP:-}" == 1 ]] && { echo "left running in ${work}"; return; }; compose down --timeout 2 --volumes > /dev/null 2>&1 || true; rm -rf "${work}"; }
trap stop EXIT

live() {  # live <slot address>: what blancectl does at a switch
  echo "upstream core { server ${net}.2.$1:8080; keepalive 64; }" > "${work}/new" && mv "${work}/new" "${work}/compose/edge/live/upstream.conf"
  echo "upstream core_ops { server ${net}.3.$1:9090; }" > "${work}/new" && mv "${work}/new" "${work}/compose/ops/live/upstream.conf"
  chmod a+r "${work}"/compose/*/live/upstream.conf
}

mkdir -p "${work}"/{data,journal,litestream,secrets,standin,logs/edge,logs/ops}
cp -R "${root}/deploy/compose" "${work}/compose"
mkdir -p "${work}"/compose/{edge,ops}/live
touch "${work}/secrets/core.env" "${work}/secrets/bot.env"
cp "${root}/deploy/test/standin.yml" "${work}/"
cp "${root}/deploy/test/standin.conf" "${work}/standin/"
# Cut afterwards: a pipe into head ends the loop with an error now and then, and with it this script.
for i in $(seq 200); do printf 'data: piece %04d of a slow answer ........\n\n' "${i}"; done > "${work}/standin/slow.txt"
truncate -s 8192 "${work}/standin/slow.txt"
grep -rl '172\.30\.' "${work}/compose" | xargs sed -i "s/172\.30\./${net}./g; s/127\.0\.0\.1:8082:8082/127.0.0.1:${port}:8082/"
live 11
chmod -R a+rX "${work}"
chmod 0777 "${work}"/logs/*

compose up --detach --wait --wait-timeout 90 --quiet-pull > "${work}/up" 2>&1 || { cat "${work}/up" >&2; compose logs >&2; exit 1; }

api=http://edge-proxy:80 web=http://edge-proxy:8080
# from SERVICE curl-arguments: status line, headers and body as that container sees them
from() { local service="$1"; shift; compose exec -T "${service}" curl -sS -i --max-time 20 "$@" 2>&1 || true; }
tunnel() { from cloudflared -H 'CF-Connecting-IP: 203.0.113.7' -H 'CF-IPCountry: ID' "$@"; }
# want NAME PATTERN... : every pattern must be in $got, one with a leading "!" must not
want() {
  local name="$1" pattern; shift
  for pattern in "$@"; do
    if [[ "${pattern}" == '!'* ]]; then
      if grep -qiE -- "${pattern:1}" <<< "${got}"; then bad "${name}: found '${pattern:1}' in: ${got}"; return; fi
    elif ! grep -qiE -- "${pattern}" <<< "${got}"; then bad "${name}: no '${pattern}' in: ${got}"; return; fi
  done
  ok "${name}"
}

# ---- the model API (PAR-308, PAR-316)
got="$(tunnel "${api}/v1/messages?beta=true" -d '{}')"
want "/v1/ reaches the server with door, address and country" ' 200 ' '"door":"api"' '"ip":"203.0.113.7"' '"country":"ID"' 'path":"/v1/messages\?beta=true"' '"forged":""'
got="$(for p in /api/hello /chat/completions /responses /embeddings /models /models/x; do tunnel "${api}${p}"; done)"
if [[ "$(grep -c '"door":"api"' <<< "${got}")" == 6 ]]; then ok "the six paths beside /v1/ reach the server"; else bad "paths beside /v1/: ${got}"; fi
got="$(for p in / /app /login /metrics /readyz /api/v1/me /.env; do tunnel "${api}${p}"; done)"
if [[ "$(grep -c '"endpoint_not_offered"' <<< "${got}")" == 7 ]] && ! grep -q '"from"' <<< "${got}"; then ok "nothing else exists on the API door"; else bad "API door: ${got}"; fi
want "its 404 is readable by both SDK families" '^request-id: edge_[0-9a-f]{32}' '^x-request-id: edge_' '^access-control-allow-origin: \*' '"request_id":"edge_[0-9a-f]{32}"' 'application/json' 'nosniff'
got="$(tunnel -X OPTIONS "${api}/anything")"
want "OPTIONS on an unknown path" ' 204 ' 'allow-methods: GET, POST, OPTIONS' 'allow-headers: authorization, \*' 'max-age: 86400'
# PAR-317
got="$(tunnel "${api}/v1/broken")"
want "a broken connection becomes 503, never 502" ' 503 ' '"busy"' 'retry-after: 5' 'expose-headers: request-id' '! 502 '
# PAR-314
compose exec -T cloudflared sh -c 'head -c 33554432 /dev/zero > /tmp/32 && head -c 34603008 /dev/zero > /tmp/33' 2>/dev/null \
  || bad "could not make the large files"
got="$(tunnel "${api}/v1/upload" --data-binary @/tmp/32 -H 'Expect:')"
want "32 MB pass" ' 200 ' '"length":"33554432"'
got="$(tunnel "${api}/v1/upload" --data-binary @/tmp/33 -H 'Expect:')"
want "33 MB are refused" ' 413 ' '"request_too_large"' '"param":null' 'request-id: edge_'
got="$(tunnel "${api}/v1/upload" -H 'Transfer-Encoding: chunked' --data-binary @/tmp/33 -H 'Expect:')"
want "33 MB without a stated length are refused too" ' 413 ' '"request_too_large"'
got="$(tunnel "${api}/v1/refuse" --data-binary @/tmp/32 -H 'Expect:')"
want "a refusal before the end of an upload arrives" ' 401 ' '"refused":true'

# ---- the website (PAR-309)
got="$(tunnel "${web}/app/keys?q=1")"
want "pages reach the server through the web door" ' 200 ' '"door":"web"' '"forged":""'
# PAR-322
got="$(tunnel "${web}/v1/messages" -H 'Host: www.example.com')"
want "/v1/ on the web door names the right address" ' 404 ' 'https://api\.example\.com/v1' 'allow-origin: \*'
# PAR-312
got="$(for p in /.env /.git/config /wp-login.php /index.php /a/b.aspx; do tunnel "${web}${p}"; done)"
if [[ "$(grep -c ' 404 ' <<< "${got}")" == 5 ]] && ! grep -q '"from"' <<< "${got}"; then ok "scanner paths stop at nginx"; else bad "scanner paths: ${got}"; fi
got="$(tunnel "${web}/.well-known/blance.json")"
want "/.well-known/ reaches the server" '"from":"public"'
got="$(tunnel "${web}/api/pay/webhook/tripay" --data-binary @/tmp/32 -H 'Expect:')"
want "a callback larger than 64 KB is refused" ' 413 ' '"request_too_large"'
got="$(tunnel "${web}/login" --data-binary @/tmp/32 -H 'Expect:')"
want "a form larger than 2 MB is refused" ' 413 '
got="$(tunnel "${web}/oauth/token" --data-binary @/tmp/32 -H 'Expect:')"
want "the sign-in of programs takes 64 KB, not more" ' 413 ' '^\{"error":"invalid_request"'

# ---- who is believed (PAR-316)
got="$(from cloudflared "${api}/v1/x" -H 'CF-Connecting-IP: 2001:db8:1:2::9' -H 'X-Real-IP: 1.1.1.1' -H 'X-Forwarded-For: 1.1.1.1' -H 'X-Forwarded-Host: evil' \
  -H 'Forwarded: for=1.1.1.1' -H 'True-Client-IP: 1.1.1.1' -H 'Tailscale-User-Login: root@example.com' -H 'X-Blance-Door: web' -H 'X-Blance-Telegram-User: 1')"
want "forged headers do not arrive" ' 200 ' '"ip":"2001:db8:1:2::9"' '"door":"api"' '"forged":""'
got="$(from core-blue "http://${net}.2.20:80/v1/x" -H 'CF-Connecting-IP: 203.0.113.7'; from core-blue "http://${net}.2.20:8080/" -H 'CF-Connecting-IP: 203.0.113.7')"
if [[ "$(grep -c ' 403 ' <<< "${got}")" == 2 ]] && ! grep -q '"from"' <<< "${got}"; then ok "another container is refused at both doors"; else bad "another container at the edge: ${got}"; fi
got="$(from edge-proxy http://127.0.0.1:80/v1/x -H 'CF-Connecting-IP: 203.0.113.7')"
want "from inside its own container, for blancectl verify, without a borrowed address" ' 200 ' '"ip":"127.0.0.1"'

# ---- the operator door (PAR-310, PAR-311)
got="$(curl -sS -i "http://127.0.0.1:${port}/customers" -H 'Host: m.example.ts.net:8443' -H 'Tailscale-User-Login: me@example.com' -H 'X-Forwarded-For: 100.64.0.9' -H 'X-Real-IP: 9.9.9.9')"
want "the host reaches the operator listener" ' 200 ' '"from":"operator"' '"host":"m.example.ts.net:8443"' '"who":"me@example.com"' '"xff":"100.64.0.9"' '"realip":""'
got="$(for p in /metrics /healthz /readyz; do curl -sS -i "http://127.0.0.1:${port}${p}"; done)"
if [[ "$(grep -c ' 404 ' <<< "${got}")" == 3 ]]; then ok "/metrics, /healthz and /readyz are 404 there"; else bad "operator door: ${got}"; fi
# PAR-314
got="$(for size in 10485760 10485761; do head -c "${size}" /dev/zero | curl -sS -o /dev/null -w "${size}=%{http_code} " -H 'Expect:' --data-binary @- "http://127.0.0.1:${port}/x"; done)"
want "operators send 10 MB and not a byte more" '^10485760=200 10485761=413 $'
got="$(from core-blue "http://${net}.3.60:8082/")"
want "a container is refused at the operator door" ' 403 ' '!"from"'

# ---- who can reach whom
# reach FROM TARGET open|closed
reach() {
  local state=closed
  if compose exec -T "$1" curl -s -o /dev/null --connect-timeout 1 --max-time 2 "http://$2/" 2>/dev/null; then state=open; fi
  if [[ "${state}" == "$3" ]]; then ok "$1 to $2: ${state}"; else bad "$1 to $2 is ${state}, expected $3"; fi
}
reach cloudflared "${net}.1.20:80" open
for address in 2.11:8080 3.11:9090 7.11:9091 3.60:8082 4.60:8082; do reach cloudflared "${net}.${address}" closed; done
reach edge-proxy "${net}.2.11:8080" open
for address in 3.11:9090 7.11:9091 3.60:8082; do
  reach edge-proxy "${net}.${address}" closed
done
reach ops-proxy "${net}.3.11:9090" open
for address in 2.11:8080 7.11:9091 1.20:80; do reach ops-proxy "${net}.${address}" closed; done
reach bot "${net}.7.11:9091" open
for address in 1.20:80 2.11:8080 3.11:9090 3.60:8082; do reach bot "${net}.${address}" closed; done
for address in 1.20:80 2.11:8080 3.11:9090 7.11:9091; do reach litestream "${net}.${address}" closed; done
# 1.1.1.1 answers on port 80; where the test machine itself has no way out, only "closed" can be shown.
for service in edge-proxy ops-proxy; do reach "${service}" 1.1.1.1:80 closed; done

# ---- limits, each counted for one network (PAR-313)
# flood COUNT ADDRESS URL curl-arguments: sends COUNT requests, AT_ONCE at the same time, and prints how often each status came
# and how many seconds it took, rounded up
flood() {
  local count="$1" address="$2" url="$3"; shift 3
  # shellcheck disable=SC2016
  compose exec -T cloudflared sh -c '
    count="$1"; address="$2"; url="$3"; at_once="$4"; shift 4
    for i in $(seq "$count"); do printf "url = %s\noutput = /dev/null\n" "$url"; done > /tmp/list
    began="$(date +%s%3N)"
    curl -s --parallel --parallel-immediate --parallel-max "$at_once" --config /tmp/list -w "%{http_code}\n" -H "CF-Connecting-IP: $address" "$@" || true
    echo "seconds $(( ($(date +%s%3N) - began) / 1000 + 1 ))"
  ' sh "${count}" "${address}" "${url}" "${AT_ONCE:-300}" "$@" | sort | uniq -c \
    | awk '$2 == "seconds" { took = $3; next } { printf "%s=%s ", $2, $1 } END { printf "seconds=%s ", took }'
}
# over COUNT STATUS ADDRESS URL curl-arguments: one whole answer with this status among COUNT requests at once
over() {
  local count="$1" status="$2" address="$3" url="$4"; shift 4
  # shellcheck disable=SC2016
  compose exec -T cloudflared sh -c '
    count="$1"; status="$2"; address="$3"; url="$4"; shift 4
    rm -rf /tmp/over; mkdir /tmp/over
    for i in $(seq "$count"); do printf "url = %s\noutput = /tmp/over/%s\n" "$url" "$i"; done > /tmp/list
    curl -s -i --parallel --parallel-immediate --parallel-max 300 --config /tmp/list -H "CF-Connecting-IP: $address" "$@" || true
    for answer in /tmp/over/*; do
      if sed -n 1p "$answer" | grep -q " $status "; then cat "$answer"; break; fi
    done
  ' sh "${count}" "${status}" "${address}" "${url}" "$@"
}
# between NAME STATUS LOW HIGH [RATE]: how often a status came in $got. RATE: so many more are let in with every second that
# the requests took, because a machine with much to do needs longer to send them.
between() {
  local n high took; n="$(tr ' ' '\n' <<< "${got}" | sed -n "s/^$2=//p")"; n="${n:-0}"
  took="$(tr ' ' '\n' <<< "${got}" | sed -n 's/^seconds=//p')"; high=$(( $4 + ${5:-0} * took ))
  if (( n >= $3 && n <= high )); then ok "$1 (${got% })"; else bad "$1: wanted $3 to ${high} times $2, got ${got}"; fi
}
got="$(flood 150 198.51.100.1 "${api}/v1/x")";                        between "API: 20 a second with room for 40" 200 41 41 20
got="$(over 90 429 198.51.100.11 "${api}/v1/x")"
want "its 429 is readable by both SDK families" ' 429 ' '"rate_limit_error"' '"code":"rate_limited"' 'retry-after: 1' 'allow-origin: \*' 'request-id: edge_'
got="$(flood 60 198.51.100.2 "${web}/login" -d x=1)";                 between "sign-in: 30 at once, then one a second" 200 31 32 1
got="$(flood 60 198.51.100.3 "${web}/login")";                        between "looking at the sign-in page is not limited like that" 200 60 60
got="$(flood 60 2001:db8:7:7::1 "${web}/login" -d x=1)";              between "an IPv6 customer" 200 31 32 1
got="$(flood 60 2001:db8:7:7:ffff::2 "${web}/login" -d x=1)";         between "the same customer with another address of the same /64" 200 0 9 1
got="$(flood 60 2001:db8:7:8::1 "${web}/login" -d x=1)";              between "a neighbour in another /64" 200 31 32 1
got="$(flood 100 198.51.100.4 "${web}/oauth/token" -d x=1)";          between "/oauth/token: 5 a second with room for 40, then 400" 200 41 41 5
got="$(over 90 400 198.51.100.14 "${web}/oauth/token" -d x=1)"
want "it says slow_down" ' 400 ' '^\{"error":"slow_down"\}'
got="$(flood 90 198.51.100.5 "${web}/api/pay/webhook/duitku" -d x=1)"; between "payment callbacks: 10 a second with room for 50" 200 51 51 10
got="$(AT_ONCE=40 flood 150 198.51.100.9 "${web}/app/x")";            between "pages: 20 a second with room for 80" 200 81 81 20
got="$(flood 80 198.51.100.10 "${web}/app/slow" --max-time 6)";       between "64 answers at once for one network, 16 are refused" 429 16 16
got="$(flood 40 198.51.100.6 "${web}/app/live" --max-time 3)";        between "live updates: 32 at once" 200 32 32
got="$(over 64 429 198.51.100.7 "${web}/oauth/device/code" -d x=1)"
want "/oauth answers a limit in JSON" ' 429 ' '"error":"slow_down"' 'application/json'
got="$(over 60 429 198.51.100.8 "${web}/login" -d x=1)"
want "pages answer a limit with a page" ' 429 ' 'text/html' 'Too many requests' "default-src 'none'"

got="$(flood 60 2001:db8:3::7 "${web}/login" -d x=1)";                between "an IPv6 customer with a zero in the fourth place" 200 31 32 1
got="$(flood 60 2001:db8:3:0:7:1:1:1 "${web}/login" -d x=1)";         between "the same customer, whose address is written another way" 200 0 9 1
got="$(flood 60 2001:db8::7:1:1:1 "${web}/login" -d x=1)";          between "one with two zeros" 200 31 32 1
got="$(flood 60 2001:db8:0:0:7::1 "${web}/login" -d x=1)";            between "the same" 200 0 9 1

# ---- one visitor holds as many unfinished uploads as the limits allow
# shellcheck disable=SC2016
compose exec -T cloudflared sh -c '
  for i in $(seq 62); do
    (head -c 2000000 /dev/zero; sleep 12) | curl -s -o /dev/null -X POST -T - -H "CF-Connecting-IP: 198.51.100.21" "$1" &
  done; wait' sh "${web}/reset?t=SECRET" > /dev/null 2>&1 &
uploads=$!
sleep 5
used="$(compose exec -T edge-proxy df -P /tmp | awk 'NR == 2 { print $5 + 0 }')"
if (( used < 10 )); then ok "62 unfinished uploads leave the scratch space free (${used} % used)"; else bad "unfinished uploads fill the scratch space: ${used} %"; fi
got="$(for path in /app/x /reset /api/pay/webhook/tripay; do tunnel "${web}${path}" -H 'CF-Connecting-IP: 198.51.100.22' -d "x=$(head -c 40000 /dev/zero | tr '\0' a)"; done)"
if [[ "$(grep -c ' 200 ' <<< "${got}")" == 3 ]]; then ok "somebody else sends 40 KB meanwhile"; else bad "somebody else during these uploads: ${got:0:600}"; fi
# Whatever fills it, nginx must not write down who asked for what.
compose exec -T edge-proxy sh -c 'cat /dev/zero > /tmp/full 2>/dev/null || true'
tunnel "${web}/reset?t=SECRET" -d "x=$(head -c 40000 /dev/zero | tr '\0' a)" > /dev/null
compose exec -T edge-proxy rm -f /tmp/full
kill "${uploads}" 2>/dev/null || true

# ---- a switch while an answer is running
reload() { compose exec -T edge-proxy nginx -c /etc/nginx/blance/nginx.conf -s reload; compose exec -T ops-proxy nginx -c /etc/nginx/blance/nginx.conf -s reload; }
compose exec -T cloudflared curl -sS -H 'CF-Connecting-IP: 203.0.113.8' -w '\n%{http_code} %{size_download}\n' "${api}/v1/slow" > "${work}/slow.out" &
slow=$!
sleep 1
got="$(tunnel "${api}/v1/x")"; want "before the switch the blue slot answers" '"slot":"blue"'
live 12; reload; sleep 1
got="$(tunnel "${api}/v1/x"; curl -sS "http://127.0.0.1:${port}/")"; want "after it the green one, at both doors" '"slot":"green"' '"from":"operator"' '!"slot":"blue"'
wait "${slow}" || true
if [[ "$(tail -n 1 "${work}/slow.out")" == "200 8192" ]]; then ok "the running answer arrived completely"; else bad "the running answer was cut: $(tail -n 1 "${work}/slow.out")"; fi

# ---- maintenance by hand, and no server at all
touch "${work}/compose/edge/live/maintenance"
got="$(tunnel "${api}/v1/x")"; want "maintenance on the API door" ' 503 ' '"service_paused"' 'retry-after: 60' 'allow-origin: \*'
got="$(tunnel "${web}/app")"; want "maintenance on the web door" ' 503 ' 'Back in a moment' 'retry-after: 30' 'no-store'
got="$(tunnel "${web}/edge-page.css")"; want "the page has its style" ' 200 ' 'text/css'
got="$(curl -sS -i "http://127.0.0.1:${port}/")"; want "operators still get in" ' 200 '
rm "${work}/compose/edge/live/maintenance"
compose stop --timeout 1 core-blue core-green > /dev/null 2>&1
got="$(tunnel "${api}/v1/x")"; want "no server: API door" ' 503 ' '"overloaded_error"' '"busy"'
got="$(tunnel "${web}/app")"; want "no server: web door" ' 503 ' 'Back in a moment'
got="$(tunnel "${web}/api/pay/webhook/tripay" -d '{}')"; want "no server: a payment provider is told to come again" ' 503 ' '"code":"busy"'
got="$(tunnel "${web}/oauth/token" -d x=1)"; want "no server: sign-in of programs" ' 503 ' '"temporarily_unavailable"'
got="$(curl -sS -i "http://127.0.0.1:${port}/")"; want "no server: operator door" ' 503 ' 'does not answer'

# ---- logs (PAR-321)
log="$(ls "${work}"/logs/edge/access-20[0-9][0-9]-[0-9][0-9]-[0-9][0-9].log 2>/dev/null || true)"
if [[ -s "${log}" ]] && jq -es 'length > 100 and all(.[]; .st != null)' "${log}" > /dev/null; then ok "the access log has its date in the name and valid lines"; else bad "no access log in $(ls "${work}/logs/edge")"; fi
got="$(cat "${log:-/dev/null}")"; want "it holds no query" '"path":"/v1/messages"' '!beta=true' '!q=1'
if ls "${work}"/logs/ops/access-20*.log > /dev/null 2>&1; then ok "the operator door writes its own"; else bad "no access log of the operator door"; fi
got="lines: $(compose logs --no-log-prefix edge-proxy ops-proxy 2>&1 | grep -v 'signal\|exit\|worker\|start\|gracefully\|reconfigur' | head -5 || true)"
want "nginx itself prints nothing that a request brought" '!GET|POST|\?'

exit "${failed}"
