#!/usr/bin/env bash
# Checks everything around the program: Compose file, both nginx files, scripts, units, workflows.
#
#   deploy/check.sh              all checks
#   deploy/check.sh compose      one of them: secrets compose nginx names shell yaml units workflows
#
# Needs docker with compose, jq, shellcheck and yamllint. actionlint and systemd-analyze are used when they are there;
# with CI=true a missing one is a failure.
set -Eeuo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${root}"
failed=0
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

ok()   { printf 'ok    %s\n' "$*"; }
bad()  { printf 'FAIL  %s\n' "$*" >&2; failed=1; }
have() { command -v "$1" >/dev/null 2>&1; }

# optional TOOL WHAT: true when the tool is there. A developer may lack it, CI may not.
optional() {
  have "$1" && return 0
  if [[ "${CI:-}" == true ]]; then bad "$2: $1 is not installed"; else printf 'skip  %s: %s is not installed\n' "$2" "$1"; fi
  return 1
}

# The value that .env.example gives to a name.
example() { sed -n "s/^$1=//p" .env.example; }

compose_config() {
  local digest='sha256:0000000000000000000000000000000000000000000000000000000000000000'
  CORE_IMAGE=ghcr.io/example/blance CORE_BLUE_DIGEST="${digest}" CORE_GREEN_DIGEST="${digest}" TUNNEL_TOKEN=example \
    NGINX_PIN="$(example NGINX_PIN)" CLOUDFLARED_PIN="$(example CLOUDFLARED_PIN)" LITESTREAM_PIN="$(example LITESTREAM_PIN)" \
    docker compose --env-file /dev/null --file deploy/compose/compose.yml --profile '*' config "$@"
}

check_secrets() {
  git check-ignore -q .env || bad ".env is not covered by .gitignore"
  local tracked
  tracked="$(git ls-files -- '.env' '.env.*' '**/.env' '*.db' '*.db-wal' '*.db-shm' '*.db.*' '*.age' '*.key' '*.pem' 'rclone.conf' \
    | grep -vx '.env.example' || true)"
  if [[ -n "${tracked}" ]]; then bad "these files must not be in git: ${tracked//$'\n'/ }"; else ok "no settings file, key or database is in git"; fi
  # The file with examples must not carry a real secret.
  local name
  while read -r name; do bad ".env.example has a value for ${name}"; done \
    < <(grep -oE '^[A-Z0-9_]*(TOKEN|SECRET|PASSWORD|_KEY|MASTER_KEYS|PRIVATE_KEY)[A-Z0-9_]*=.+' .env.example | cut -d= -f1)
}

check_compose() {
  if ! compose_config --format json > "${work}/config.json" 2> "${work}/err"; then
    bad "docker compose config: $(cat "${work}/err")"
    return
  fi
  local found
  found="$(jq -r '.services | to_entries[] | .key as $s | (.value.ports // [])[] | "\($s) \(.host_ip // "0.0.0.0"):\(.published)"' "${work}/config.json")"
  if [[ "${found}" == "ops-proxy 127.0.0.1:8082" ]]; then
    ok "the only published port is 127.0.0.1:8082 of ops-proxy"
  else
    bad "published ports must be exactly 'ops-proxy 127.0.0.1:8082', found: ${found:-none}"
  fi
  found="$(jq -r '.services | to_entries[] | select(.value.image | test("^[^@]+@sha256:[0-9a-f]{64}$") | not) | "\(.key)=\(.value.image)"' "${work}/config.json")"
  if [[ -z "${found}" ]]; then ok "every image is pinned by digest"; else bad "not pinned by digest: ${found}"; fi
  found="$(jq -r '.services | to_entries[] | select(.value.image | test("traefik"; "i")) | .key' "${work}/config.json")"
  [[ -z "${found}" ]] || bad "Traefik is not allowed here: ${found}"
  found="$(jq -r '.services | to_entries[]
    | select((.value.read_only != true) or (.value.cap_drop != ["ALL"]) or .value.privileged or (.value.network_mode // "" | test("host"))
        or ((.value.security_opt // []) | index("no-new-privileges:true") | not) or (.value.mem_limit == null) or (.value.pids_limit == null)) | .key' "${work}/config.json")"
  if [[ -z "${found}" ]]; then ok "every container is read-only, without rights and with limits"; else bad "missing protection: ${found}"; fi
  found="$(jq -r '.services | to_entries[] | .key as $s | (.value.volumes // [])[] | select(.source | test("docker\\.sock|/\\.env$|^/$|^/etc")) | "\($s):\(.source)"' "${work}/config.json")"
  if [[ -z "${found}" ]]; then ok "no container sees .env, the Docker socket or the system"; else bad "forbidden mount: ${found}"; fi
  # Which service may see a secret as a variable, and which one.
  found="$(jq -r '.services | to_entries[] | .key as $s | (.value.environment // {}) | keys[]
    | select(test("TOKEN|SECRET|PASSWORD|KEY")) | "\($s) \(.)"' "${work}/config.json" | sort | tr '\n' ';')"
  if [[ "${found}" == "cloudflared TUNNEL_TOKEN;litestream LITESTREAM_ACCESS_KEY_ID;litestream LITESTREAM_SECRET_ACCESS_KEY;" ]]; then
    ok "secrets in variables: only those of cloudflared and litestream"
  else
    bad "unexpected secrets in variables: ${found}"
  fi
}

# Runs `nginx -t` with the pinned image on a copy that has the files which blancectl writes on the server.
check_nginx() {
  local door image
  image="nginx:$(example NGINX_PIN)"
  for door in edge ops; do
    mkdir -p "${work}/${door}/live"
    cp -R "deploy/compose/${door}/." "${work}/${door}/"
  done
  echo 'upstream core { server 172.30.2.11:8080; keepalive 64; }' > "${work}/edge/live/upstream.conf"
  echo 'upstream core_ops { server 172.30.3.11:9090; }' > "${work}/ops/live/upstream.conf"
  chmod -R a+rX "${work}"
  for door in edge ops; do
    if docker run --rm --network none --read-only --user 101:101 --cap-drop ALL --tmpfs /tmp:uid=101 \
      --volume "${work}/${door}:/etc/nginx/blance:ro" --entrypoint nginx "${image}" -t -c /etc/nginx/blance/nginx.conf > "${work}/out" 2>&1 \
      && ! grep -q '\[warn\]' "${work}/out"; then
      ok "nginx accepts the ${door} door"
    else
      bad "nginx refuses the ${door} door: $(cat "${work}/out")"
    fi
  done
  if grep -rnE '^\s*error_log' deploy/compose/{edge,ops} | grep -vE '/dev/stderr emerg;$'; then
    bad "error_log must be 'emerg': lower levels print addresses with their query, and a reset link carries its secret there"
  fi
}

# Every name that the Compose file asks for is either in .env.example or set by blancectl.
check_names() {
  local name missing=()
  while read -r name; do
    case "${name}" in CORE_BLUE_DIGEST|CORE_GREEN_DIGEST|BOT_DIGEST|BLANCE_DIR) continue ;; esac
    grep -q "^${name}=" .env.example || missing+=("${name}")
  done < <(grep -ohE '\$\{[A-Z0-9_]+' deploy/compose/*.yml | sed 's/^..//' | sort -u)
  if (( ${#missing[@]} == 0 )); then ok "every name in the Compose file is in .env.example"; else bad ".env.example lacks: ${missing[*]}"; fi
  name="$(grep -oE '^[A-Z0-9_]+=' .env.example | sort | uniq -d | tr '\n' ' ')"
  [[ -z "${name}" ]] || bad ".env.example has names twice: ${name}"
}

check_shell() {
  local files=()
  mapfile -t files < <(git ls-files --cached --others --exclude-standard 'deploy/**.sh' '.github/**.sh' 'deploy/host/blance-*')
  if shellcheck --external-sources --exclude SC2317,SC2329 "${files[@]}"; then ok "shellcheck: ${#files[@]} scripts"; else bad "shellcheck found something"; fi
  if have dash; then dash -n deploy/dist/install.sh || bad "deploy/dist/install.sh is not plain sh"; fi
  if grep -rnE 'tailscale funnel' deploy .github Makefile --include='*' | grep -vE 'funnel (reset|status)|[Nn]ever|check\.sh'; then
    bad "tailscale funnel must never be used"
  fi
  if have visudo; then
    if visudo -cqf deploy/host/sudoers; then ok "sudoers rule is valid"; else bad "sudoers rule is not valid"; fi
  fi
}

check_yaml() {
  if yamllint --strict deploy .github; then ok "yamllint"; else bad "yamllint found something"; fi
}

check_units() {
  optional systemd-analyze "systemd units" || return 0
  local folder="${work}/units" unit out
  mkdir -p "${folder}"
  # The programs do not exist here; everything else is checked.
  for unit in deploy/systemd/*; do sed -E 's#^Exec([A-Za-z]*)=/usr/local/sbin/blancectl#Exec\1=/bin/true#' "${unit}" > "${folder}/$(basename "${unit}")"; done
  mv "${folder}/blance-deploy@.service" "${folder}/blance-deploy@example.service"
  out="$(systemd-analyze verify --man=no "${folder}"/* 2>&1 | grep -F "${folder}" || true)"
  if [[ -z "${out}" ]]; then ok "systemd accepts the units"; else bad "systemd: ${out}"; fi
}

check_workflows() {
  local loose
  loose="$(grep -rnE '^\s*(-\s+)?uses:\s' .github/workflows | grep -vE 'uses:\s+(\./|[^@]+@[0-9a-f]{40} # )' || true)"
  if [[ -z "${loose}" ]]; then ok "every action is pinned by commit"; else bad "not pinned by commit: ${loose}"; fi
  if grep -lE 'self-hosted' .github/workflows/*.yml | grep -vx '.github/workflows/deploy.yml'; then bad "only deploy.yml may use the runner on the server"; fi
  if grep -qE '^\s+pull_request' .github/workflows/deploy.yml; then bad "deploy.yml must never run for a pull request"; fi
  # Certificates and keys belong to jobs that have an environment of their own and start no build program of anybody.
  loose="$(awk '/^  [a-z-]+:$/ { job = $1 } /secrets\./ && !/GITHUB_TOKEN/ { print job }' .github/workflows/clients.yml | sort -u | tr -d ':\n ')"
  if [[ "${loose}" == publishsign-macossign-windows ]]; then ok "only the signing jobs see certificates"; else bad "secrets in jobs of clients.yml: ${loose}"; fi
  if awk '/^  [a-z-]+:$/ { job = $1 } job ~ /^(sign|publish)/ && /cargo (build|install|run)|go install/' .github/workflows/clients.yml | grep .; then
    bad "a job with certificates must not compile anything"
  fi
  # A crate that no job tests would never be missed.
  local crate missing=()
  for crate in crates/*/; do
    crate="$(basename "${crate}")"
    # The desktop app is a workspace of its own; the end-to-end tests have jobs of their own.
    [[ "${crate}" == desktop || "${crate}" == e2e ]] && continue
    grep -qE "crates: .*\\b${crate}\\b|-p blance-${crate}\\b" .github/workflows/ci.yml || missing+=("${crate}")
  done
  if (( ${#missing[@]} == 0 )); then ok "every crate has a job that tests it"; else bad "ci.yml tests nowhere: ${missing[*]}"; fi
  # A change in a crate that the desktop app is built from must start the app's tests, also when only another crate needs it.
  # The lock file names what is built. Of the two that only its tests use, what they need themselves has tests of its own.
  local -A seen=()
  local -a parts=(desktop)
  local n=0 next
  missing=()
  while (( n < ${#parts[@]} )); do
    crate="${parts[n++]}"
    [[ -n "${seen[${crate}]:-}" ]] && continue
    seen[${crate}]=1
    grep -qE "^ *- crates/${crate}/(src/)?\*\*" .github/workflows/desktop.yml || missing+=("${crate}")
    [[ "${crate}" == e2e || "${crate}" == testkit ]] && continue
    while read -r next; do parts+=("${next}"); done < <(
      awk -v name="name = \"blance-${crate}\"" '$0 == "[[package]]" {on = 0} $0 == name {on = 1} on' crates/desktop/Cargo.lock |
        sed -n 's/^ "blance-\([a-z0-9-]*\).*/\1/p')
  done
  if (( ${#missing[@]} == 0 )); then ok "every crate of the desktop app starts its tests"; else bad "desktop.yml does not look at: ${missing[*]}"; fi
  # What a workflow calls must be there and may be started.
  loose="$(grep -rhoE '(^|[ /"])((\.github|deploy|crates)/[a-z0-9_/-]+\.sh)' .github/workflows | sed 's#^[ "]##' | sort -u | while read -r crate; do [[ -x "${crate}" ]] || echo "${crate}"; done)"
  if [[ -z "${loose}" ]]; then ok "every script of the workflows is there"; else bad "a workflow calls what is not there: ${loose}"; fi
  optional actionlint "workflows" || return 0
  if actionlint -config-file .github/actionlint.yaml; then ok "actionlint"; else bad "actionlint found something"; fi
}

all=(secrets compose nginx names shell yaml units workflows)
for part in "${@:-${all[@]}}"; do
  declare -F "check_${part}" >/dev/null || { echo "unknown check '${part}'. Choose from: ${all[*]}" >&2; exit 2; }
  "check_${part}"
done
if (( failed )); then echo "Something above needs a repair." >&2; fi
exit "${failed}"
