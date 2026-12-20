#!/usr/bin/env bash
# One-time (and safely re-runnable) host preparation for the new-api gateway on an
# Oracle Cloud Ampere A1 VM running Ubuntu 22.04 or 24.04 arm64.
#
#   sudo bash scripts/bootstrap.sh
#
# This is the ONLY script in the kit that needs sudo interactively. It:
#   1. sets the timezone, installs base packages and unattended security upgrades
#   2. installs iptables-persistent WITHOUT touching the rules (zero inbound ports needed)
#   3. installs Docker Engine + Compose v2 from Docker's apt repository, sets log rotation
#   4. creates the 'newapi' user/group and the /opt/newapi tree, copies this kit into it
#   5. creates /opt/newapi/.env (generates SESSION_SECRET, asks for the tunnel token)
#   6. installs the backup timer, logrotate rule, sudoers rule, fail2ban sshd jail
#   7. installs Tailscale, joins the tailnet, publishes the dashboard (:443) and the
#      operator console (:8443) with `tailscale serve`
#
# Optional environment overrides:
#   DEPLOY_DIR=/opt/newapi        where the stack lives
#   OPS_USER=ubuntu               human operator (default: the user who ran sudo)
#   RUNNER_USER=...               user of the GitHub Actions runner (default: auto-detected)
#   TS_AUTHKEY=tskey-auth-...     join the tailnet without the browser login
#   TS_ADVERTISE_TAGS=tag:newapi-server   tag this node (the tag must exist in your ACL first)
#   SKIP_TAILSCALE=1              do not install or configure Tailscale
#   NONINTERACTIVE=1              never prompt (values are then edited in .env by hand)
set -Eeuo pipefail
umask 022

SELF_DIR="$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")"
KIT_DIR="$(dirname "${SELF_DIR}")"
DEPLOY_DIR="${DEPLOY_DIR:-/opt/newapi}"
export DEPLOY_DIR
# shellcheck source=scripts/lib.sh
source "${SELF_DIR}/lib.sh"

SERVICE_USER="newapi"
SERVICE_GROUP="newapi"
OPS_USER="${OPS_USER:-${SUDO_USER:-}}"
RUNNER_USER="${RUNNER_USER:-}"
SKIP_TAILSCALE="${SKIP_TAILSCALE:-0}"
NONINTERACTIVE="${NONINTERACTIVE:-0}"
TZ_NAME="Asia/Jakarta"
export DEBIAN_FRONTEND=noninteractive

step() { printf '\n%s==> %s%s\n' "${C_BOLD}" "$*" "${C_OFF}" >&2; }

interactive() { [[ "${NONINTERACTIVE}" != "1" && -t 0 ]]; }

# install_file SRC DEST MODE -> copies only when the content differs; returns 0 when
# the destination was changed, 1 when it was already identical.
install_file() {
  local src="$1" dest="$2" mode="$3"
  if [[ -f "${dest}" ]] && cmp -s "${src}" "${dest}"; then
    chmod "${mode}" "${dest}"
    return 1
  fi
  install -o root -g root -m "${mode}" "${src}" "${dest}"
  return 0
}

preflight() {
  step "Preflight"
  (( EUID == 0 )) || die "run with sudo: sudo bash scripts/bootstrap.sh"
  [[ -r /etc/os-release ]] || die "/etc/os-release is missing; this script supports Ubuntu 22.04 / 24.04"
  # shellcheck disable=SC1091
  source /etc/os-release
  [[ "${ID:-}" == "ubuntu" ]] || die "unsupported distribution '${ID:-unknown}' (Ubuntu 22.04 / 24.04 only)"
  case "${VERSION_ID:-}" in
    22.04|24.04) ;;
    *) die "unsupported Ubuntu release '${VERSION_ID:-unknown}' (22.04 or 24.04 only)" ;;
  esac
  OS_CODENAME="${VERSION_CODENAME}"
  ARCH="$(dpkg --print-architecture)"
  [[ "${ARCH}" == "arm64" ]] || warn "architecture is ${ARCH}, not arm64; continuing (all images are multi-arch)"
  [[ -f "${KIT_DIR}/compose/docker-compose.yml" ]] || die "${KIT_DIR} is not the kit checkout (compose/docker-compose.yml not found)"
  [[ "${DEPLOY_DIR}" == /* && "${DEPLOY_DIR}" =~ ^/[^/]+/.+ ]] || die "DEPLOY_DIR must be an absolute path at least two levels deep, got '${DEPLOY_DIR}'"

  if [[ -z "${OPS_USER}" || "${OPS_USER}" == "root" ]]; then
    OPS_USER=""
    warn "no operator user detected (run via sudo from your login user, or set OPS_USER=...); only root will be able to run make"
  else
    id "${OPS_USER}" >/dev/null 2>&1 || die "operator user '${OPS_USER}' does not exist"
  fi

  if [[ -z "${RUNNER_USER}" ]]; then
    local unit
    unit="$(systemctl list-units --type=service --all --no-legend --plain 'actions.runner.*' 2>/dev/null | awk 'NR==1 {print $1}')"
    if [[ -n "${unit}" ]]; then
      RUNNER_USER="$(systemctl show -p User --value "${unit}" 2>/dev/null || true)"
      RUNNER_UNIT="${unit}"
    fi
  fi
  if [[ -n "${RUNNER_USER}" ]]; then
    id "${RUNNER_USER}" >/dev/null 2>&1 || die "runner user '${RUNNER_USER}' does not exist"
    log "GitHub Actions runner user: ${RUNNER_USER}"
  else
    warn "no GitHub Actions runner service found (actions.runner.*); set RUNNER_USER=... and re-run once the runner is installed"
  fi
  log "Ubuntu ${VERSION_ID} (${OS_CODENAME}) ${ARCH}; operator: ${OPS_USER:-root}; deploy dir: ${DEPLOY_DIR}"
}

base_system() {
  step "Timezone and base packages"
  if [[ "$(timedatectl show -p Timezone --value 2>/dev/null)" != "${TZ_NAME}" ]]; then
    timedatectl set-timezone "${TZ_NAME}"
  fi
  apt-get update -qq
  apt-get install -y -qq --no-install-recommends \
    ca-certificates curl gnupg jq make openssl rsync sqlite3 rclone logrotate \
    unattended-upgrades apt-listchanges fail2ban iproute2 sudo tzdata >/dev/null
  ok "timezone ${TZ_NAME}; base packages present"
}

firewall_baseline() {
  step "Instance firewall (iptables): record, do not change"
  # Oracle's Ubuntu images ship /etc/iptables/rules.v4 with an INPUT chain that ends in
  # REJECT and allows only established traffic, loopback, ICMP and tcp/22; OUTPUT is
  # ACCEPT. This design needs ZERO new inbound rules: cloudflared and tailscaled dial
  # out. So nothing is added here. iptables-persistent is installed with autosave OFF
  # when a rules file already exists, so installing the package cannot overwrite it.
  local autosave="true"
  [[ -f /etc/iptables/rules.v4 ]] && autosave="false"
  if ! dpkg -s iptables-persistent >/dev/null 2>&1; then
    printf 'iptables-persistent iptables-persistent/autosave_v4 boolean %s\niptables-persistent iptables-persistent/autosave_v6 boolean %s\n' \
      "${autosave}" "${autosave}" | debconf-set-selections
    apt-get install -y -qq iptables-persistent >/dev/null
  fi
  systemctl enable netfilter-persistent >/dev/null 2>&1 || true

  if [[ ! -f /var/backups/newapi-iptables-baseline.rules ]]; then
    iptables-save > /var/backups/newapi-iptables-baseline.rules
    chmod 0600 /var/backups/newapi-iptables-baseline.rules
    log "baseline rules saved to /var/backups/newapi-iptables-baseline.rules"
  fi
  if iptables -S INPUT | grep -qE -- '-j REJECT'; then
    ok "INPUT ends in REJECT (Oracle default): compatible with the zero-inbound design, left untouched"
  else
    warn "INPUT has no REJECT rule: this is not the stock Oracle rule set. Nothing here needs inbound ports; review 'sudo iptables -S INPUT' yourself"
  fi
}

install_docker() {
  step "Docker Engine + Compose v2 (official Docker apt repository)"
  install -m 0755 -d /etc/apt/keyrings
  if [[ ! -s /etc/apt/keyrings/docker.asc ]]; then
    curl -fsSL https://download.docker.com/linux/ubuntu/gpg -o /etc/apt/keyrings/docker.asc
    chmod a+r /etc/apt/keyrings/docker.asc
  fi
  local list="deb [arch=${ARCH} signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/ubuntu ${OS_CODENAME} stable"
  if [[ "$(cat /etc/apt/sources.list.d/docker.list 2>/dev/null)" != "${list}" ]]; then
    printf '%s\n' "${list}" > /etc/apt/sources.list.d/docker.list
    apt-get update -qq
  fi
  if ! dpkg -s docker-ce docker-compose-plugin >/dev/null 2>&1; then
    apt-get install -y -qq docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin >/dev/null
  fi

  # Daemon defaults: bounded json-file logs for every container on this host, and
  # live-restore so a dockerd restart does not stop the gateway.
  local current="{}" wanted tmp
  [[ -s /etc/docker/daemon.json ]] && current="$(cat /etc/docker/daemon.json)"
  wanted="$(jq -S '. + {"log-driver":"json-file","log-opts":{"max-size":"10m","max-file":"3"},"live-restore":true}' <<<"${current}")" \
    || die "/etc/docker/daemon.json is not valid JSON; fix it by hand and re-run"
  if [[ "$(jq -S . <<<"${current}" 2>/dev/null)" != "${wanted}" || ! -s /etc/docker/daemon.json ]]; then
    install -m 0755 -d /etc/docker
    tmp="$(mktemp)"
    printf '%s\n' "${wanted}" > "${tmp}"
    install -o root -g root -m 0644 "${tmp}" /etc/docker/daemon.json
    rm -f "${tmp}"
    systemctl restart docker
    log "wrote /etc/docker/daemon.json and restarted docker"
  fi
  systemctl enable --now docker >/dev/null 2>&1
  docker compose version >/dev/null 2>&1 || die "docker compose plugin is not working after install"
  ok "$(docker --version); $(docker compose version | head -n 1)"
}

accounts() {
  step "Service account and group membership"
  getent group "${SERVICE_GROUP}" >/dev/null || groupadd --system "${SERVICE_GROUP}"
  if ! id "${SERVICE_USER}" >/dev/null 2>&1; then
    useradd --system --gid "${SERVICE_GROUP}" --home-dir "${DEPLOY_DIR}" --no-create-home \
      --shell /usr/sbin/nologin --comment "new-api gateway" "${SERVICE_USER}"
  fi
  local user group changed_runner=0
  for user in "${OPS_USER}" "${RUNNER_USER}"; do
    [[ -n "${user}" ]] || continue
    for group in "${SERVICE_GROUP}" docker; do
      if ! id -nG "${user}" | tr ' ' '\n' | grep -qx "${group}"; then
        usermod -aG "${group}" "${user}"
        log "added ${user} to group ${group}"
        [[ "${user}" == "${RUNNER_USER}" ]] && changed_runner=1
      fi
    done
  done
  if (( changed_runner == 1 )) && [[ -n "${RUNNER_UNIT:-}" ]]; then
    # A running service keeps its old group list until it is restarted.
    systemctl restart "${RUNNER_UNIT}"
    log "restarted ${RUNNER_UNIT} so the runner picks up its new groups"
  fi
  ok "accounts ready (group membership of ${OPS_USER:-root} applies after the next login)"
}

deploy_tree() {
  step "Deploy tree ${DEPLOY_DIR}"
  # Kit root: group-writable + setgid so the operator and the CI runner can both deploy.
  install -d -o root -g "${SERVICE_GROUP}" -m 2770 "${DEPLOY_DIR}"
  # Written by root inside the new-api container; operators may read, not write.
  install -d -o root -g "${SERVICE_GROUP}" -m 2750 "${DEPLOY_DIR}/data"
  install -d -o root -g "${SERVICE_GROUP}" -m 2750 "${DEPLOY_DIR}/backup"
  install -d -o root -g "${SERVICE_GROUP}" -m 2750 "${DEPLOY_DIR}/logs"
  # Not group-writable and not setgid: logrotate refuses "insecure" parent directories.
  install -d -o root -g "${SERVICE_GROUP}" -m 0750 "${DEPLOY_DIR}/logs/edge-proxy"
  install -d -o root -g "${SERVICE_GROUP}" -m 0750 "${DEPLOY_DIR}/logs/new-api"
  install -d -o root -g "${SERVICE_GROUP}" -m 0750 "${DEPLOY_DIR}/logs/ops-proxy"
  # billing.db of the payment service. The container runs as uid ${BILLING_UID} (not root),
  # so that uid owns the directory; operators read it through the group, like data/.
  # SQLite keeps -wal and -shm files beside the database, hence a directory of its own.
  install -d -o "${BILLING_UID}" -g "${SERVICE_GROUP}" -m 2750 "${DEPLOY_DIR}/billing-data"
  find "${DEPLOY_DIR}/billing-data" -maxdepth 1 -type f -name 'billing.db*' ! -user "${BILLING_UID}" \
    -exec chown "${BILLING_UID}:${SERVICE_GROUP}" {} +
  install -d -o root -g "${SERVICE_GROUP}" -m 2770 "${DEPLOY_DIR}/rclone"
  if [[ ! -f "${DEPLOY_DIR}/rclone/rclone.conf" ]]; then
    install -o root -g "${SERVICE_GROUP}" -m 0660 /dev/null "${DEPLOY_DIR}/rclone/rclone.conf"
  fi
  if [[ ! -f "${DEPLOY_DIR}/.newapi-deploy-root" ]]; then
    printf 'Sentinel for scripts/deploy-sync.sh: rsync --delete is only allowed into a directory that carries this file.\n' \
      > "${DEPLOY_DIR}/.newapi-deploy-root"
    chown root:"${SERVICE_GROUP}" "${DEPLOY_DIR}/.newapi-deploy-root"
    chmod 0640 "${DEPLOY_DIR}/.newapi-deploy-root"
  fi

  if [[ "$(readlink -f "${KIT_DIR}")" != "$(readlink -f "${DEPLOY_DIR}")" ]]; then
    "${SELF_DIR}/deploy-sync.sh" "${KIT_DIR}" "${DEPLOY_DIR}"
    chgrp -R "${SERVICE_GROUP}" "${DEPLOY_DIR}/compose" "${DEPLOY_DIR}/scripts" "${DEPLOY_DIR}/systemd" \
      "${DEPLOY_DIR}/host" "${DEPLOY_DIR}/docs" "${DEPLOY_DIR}/web" "${DEPLOY_DIR}/ops" "${DEPLOY_DIR}/services" \
      "${DEPLOY_DIR}/Makefile" "${DEPLOY_DIR}/.env.example" 2>/dev/null || true
    [[ -d "${DEPLOY_DIR}/.rollback" ]] && chgrp -R "${SERVICE_GROUP}" "${DEPLOY_DIR}/.rollback"
  else
    log "bootstrap is running from ${DEPLOY_DIR} itself; kit files left as they are"
  fi
  ok "tree ready"
}

env_file() {
  step "Server-side configuration ${DEPLOY_DIR}/.env"
  local env="${DEPLOY_DIR}/.env" example="${KIT_DIR}/.env.example" key value token
  if [[ ! -f "${env}" ]]; then
    install -o root -g "${SERVICE_GROUP}" -m 0660 "${example}" "${env}"
    log "created ${env} from .env.example"
  fi
  # Variables added to .env.example after this server was first set up (the payment
  # settings, BILLING_TAG, ...). Existing values are never overwritten.
  while IFS= read -r key; do
    if ! grep -qE "^${key}=" "${env}"; then
      value="$(env_get "${key}" "${example}")"
      env_set "${key}" "${value}" "${env}"
      log "added new variable ${key} to ${env}"
    fi
  done < <(grep -oE '^[A-Z][A-Z0-9_]*=' "${example}" | tr -d '=')

  if [[ -z "$(env_get SESSION_SECRET "${env}")" ]]; then
    env_set SESSION_SECRET "$(openssl rand -hex 32)" "${env}"
    log "generated SESSION_SECRET"
  fi

  if [[ -z "$(env_get TUNNEL_TOKEN "${env}")" ]]; then
    if interactive; then
      cat >&2 <<'EOF'

  Cloudflare Tunnel token needed (full walkthrough: compose/cloudflared/README-cloudflare-setup.md)
    1. https://one.dash.cloudflare.com  ->  Networks  ->  Tunnels  ->  Create a tunnel
    2. Connector type: Cloudflared. Name it (e.g. newapi-oracle-a1). Save.
    3. On the "Install and run a connector" page copy ONLY the token: the long string
       that starts with "eyJ" after "--token" in the shown command.
  Paste it below (input is hidden), or press Enter to skip and edit .env later.
EOF
      read -r -s -p "  TUNNEL_TOKEN: " token || token=""
      printf '\n' >&2
      token="${token//[[:space:]]/}"
      if [[ -n "${token}" ]]; then
        env_set TUNNEL_TOKEN "${token}" "${env}"
        log "stored TUNNEL_TOKEN"
      else
        warn "TUNNEL_TOKEN left empty; set it in ${env} before 'make deploy'"
      fi
    else
      warn "TUNNEL_TOKEN is empty; set it in ${env} before 'make deploy'"
    fi
  fi

  if interactive; then
    log "public hostnames: API = $(env_get PUBLIC_HOSTNAME "${env}"), website = $(env_get WEB_HOSTNAME "${env}") (edit ${env} to change)"
  fi
  if [[ "$(env_get PAY_PROVIDER "${env}")" == "none" && "$(env_get CRYPTO_ENABLED "${env}")" != "true" ]]; then
    log "payments are off (PAY_PROVIDER=none, CRYPTO_ENABLED=false); docs/RUNBOOK.md section 12 switches them on"
  fi

  chown root:"${SERVICE_GROUP}" "${env}"
  chmod 0660 "${env}"
  ok ".env ready (root:${SERVICE_GROUP} 0660, never synced or committed)"
}

host_tuning() {
  step "Kernel settings, automatic security updates, fail2ban"
  local tmp
  tmp="$(mktemp)"
  # No swap and no vm.max_map_count change are needed: 24 GB RAM, and nothing in this
  # stack (Go binary + SQLite + nginx) maps memory the way Elasticsearch-style
  # services do. The only tuning is the UDP buffer size cloudflared's QUIC transport
  # asks for.
  cat > "${tmp}" <<'EOF'
# new-api gateway (managed by scripts/bootstrap.sh)
# cloudflared (QUIC) wants larger UDP buffers than the kernel default.
net.core.rmem_max = 7500000
net.core.wmem_max = 7500000
EOF
  if install_file "${tmp}" /etc/sysctl.d/60-newapi.conf 0644; then sysctl --system >/dev/null; fi

  cat > "${tmp}" <<'EOF'
// new-api gateway (managed by scripts/bootstrap.sh)
// Daily package list refresh and unattended install of the Ubuntu security pocket
// (the stock /etc/apt/apt.conf.d/50unattended-upgrades limits it to -security).
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Unattended-Upgrade "1";
APT::Periodic::AutocleanInterval "7";
// Reboots stay a human decision: a reboot cuts every running stream.
// `make verify` warns when one is pending.
Unattended-Upgrade::Automatic-Reboot "false";
EOF
  install_file "${tmp}" /etc/apt/apt.conf.d/52newapi-unattended-upgrades 0644 || true
  systemctl enable --now unattended-upgrades >/dev/null 2>&1 || true

  # Only matters while tcp/22 is reachable from the internet; harmless afterwards.
  cat > "${tmp}" <<'EOF'
# new-api gateway (managed by scripts/bootstrap.sh)
[sshd]
enabled  = true
backend  = systemd
maxretry = 5
findtime = 10m
bantime  = 1h
EOF
  if install_file "${tmp}" /etc/fail2ban/jail.d/newapi-sshd.local 0644; then
    systemctl enable fail2ban >/dev/null 2>&1 || true
    systemctl restart fail2ban || warn "fail2ban did not restart cleanly; check: systemctl status fail2ban"
  fi
  rm -f "${tmp}"
  ok "sysctl, unattended-upgrades (security pocket) and fail2ban sshd jail configured"
}

host_units() {
  step "Backup timer, logrotate, sudoers"
  local tmp unit changed=0
  tmp="$(mktemp)"
  for unit in newapi-backup.service newapi-backup.timer; do
    sed "s|/opt/newapi|${DEPLOY_DIR}|g" "${KIT_DIR}/systemd/${unit}" > "${tmp}"
    if install_file "${tmp}" "/etc/systemd/system/${unit}" 0644; then changed=1; fi
  done
  (( changed == 0 )) || systemctl daemon-reload
  systemctl enable --now newapi-backup.timer >/dev/null

  sed "s|/opt/newapi|${DEPLOY_DIR}|g" "${KIT_DIR}/host/logrotate-newapi" > "${tmp}"
  install_file "${tmp}" /etc/logrotate.d/newapi 0644 || true

  # new-api writes one log file per start (and per million lines) and never deletes
  # them; systemd-tmpfiles removes files older than 14 days.
  printf '# new-api gateway (managed by scripts/bootstrap.sh)\ne %s/logs/new-api - - - 14d\n' "${DEPLOY_DIR}" > "${tmp}"
  install_file "${tmp}" /etc/tmpfiles.d/newapi.conf 0644 || true

  # Members of the newapi group may start the backup unit, and nothing else, as root.
  # This is what `make backup` and the pre-deploy backup in CI use.
  cat > "${tmp}" <<EOF
# new-api gateway (managed by scripts/bootstrap.sh)
%${SERVICE_GROUP} ALL=(root) NOPASSWD: /usr/bin/systemctl start newapi-backup.service
EOF
  visudo -cf "${tmp}" >/dev/null || die "generated sudoers rule did not validate; nothing installed"
  install_file "${tmp}" /etc/sudoers.d/newapi-backup 0440 || true
  rm -f "${tmp}"
  ok "newapi-backup.timer: $(systemctl show -p NextElapseUSecRealtime --value newapi-backup.timer 2>/dev/null || echo enabled)"
}

# serve_has_proxy TAILNET_PORT LOCAL_PORT -> 0 when tailscale serve already proxies
# https://<node>:TAILNET_PORT to http://127.0.0.1:LOCAL_PORT.
serve_has_proxy() {
  local tport="$1" lport="$2"
  tailscale serve status --json 2>/dev/null | jq -e --arg tp ":${tport}" --arg lp "127.0.0.1:${lport}" '
    [.Web // {} | to_entries[] | select(.key | endswith($tp)) | .value.Handlers // {} | .[] | .Proxy // ""]
    | any(contains($lp))' >/dev/null 2>&1
}

install_tailscale() {
  step "Tailscale (admin plane)"
  if [[ "${SKIP_TAILSCALE}" == "1" ]]; then
    warn "SKIP_TAILSCALE=1: skipping; the dashboard stays reachable only on 127.0.0.1:3000"
    return 0
  fi
  local hostname state dns list
  hostname="$(env_get TAILSCALE_HOSTNAME "${DEPLOY_DIR}/.env")"
  hostname="${hostname:-newapi-admin}"

  if ! have tailscale; then
    curl -fsSL "https://pkgs.tailscale.com/stable/ubuntu/${OS_CODENAME}.noarmor.gpg" \
      -o /usr/share/keyrings/tailscale-archive-keyring.gpg
    list="$(curl -fsSL "https://pkgs.tailscale.com/stable/ubuntu/${OS_CODENAME}.tailscale-keyring.list")"
    printf '%s\n' "${list}" > /etc/apt/sources.list.d/tailscale.list
    apt-get update -qq
    apt-get install -y -qq tailscale >/dev/null
  fi
  systemctl enable --now tailscaled >/dev/null 2>&1

  state="$(tailscale status --json 2>/dev/null | jq -r '.BackendState // "NoState"' || echo NoState)"
  if [[ "${state}" != "Running" ]]; then
    local up_args=(--hostname="${hostname}" --accept-dns=false --ssh)
    [[ -n "${TS_ADVERTISE_TAGS:-}" ]] && up_args+=(--advertise-tags="${TS_ADVERTISE_TAGS}")
    if [[ -n "${TS_AUTHKEY:-}" ]]; then
      tailscale up "${up_args[@]}" --auth-key="${TS_AUTHKEY}"
    elif interactive; then
      log "open the URL below in a browser where you are logged in to your tailnet:"
      tailscale up "${up_args[@]}"
    else
      warn "tailscale is installed but not logged in. Run: sudo tailscale up ${up_args[*]}   then re-run bootstrap"
      return 0
    fi
  else
    tailscale set --hostname="${hostname}" --accept-dns=false --ssh
  fi
  [[ -n "${OPS_USER}" ]] && tailscale set --operator="${OPS_USER}"

  # Tailnet-only HTTPS in front of the dashboard (:443) and the operator console (:8443).
  # NEVER `tailscale funnel`. A mapping that is already in place is left alone.
  if serve_has_proxy 443 3000; then
    log "tailscale serve :443 -> http://127.0.0.1:3000 already in place"
  elif ! timeout 60 tailscale serve --bg http://127.0.0.1:3000 </dev/null; then
    warn "tailscale serve could not be enabled. Turn on MagicDNS and HTTPS certificates in the Tailscale admin console (DNS page), then run: sudo tailscale serve --bg http://127.0.0.1:3000"
  fi
  if serve_has_proxy "${OPS_TAILNET_PORT}" "${OPS_HOST_PORT}"; then
    log "tailscale serve :${OPS_TAILNET_PORT} -> http://127.0.0.1:${OPS_HOST_PORT} already in place"
  elif ! timeout 60 tailscale serve --bg --https="${OPS_TAILNET_PORT}" "http://127.0.0.1:${OPS_HOST_PORT}" </dev/null; then
    warn "the operator console mapping could not be enabled; run: sudo tailscale serve --bg --https=${OPS_TAILNET_PORT} http://127.0.0.1:${OPS_HOST_PORT}"
  fi
  if tailscale serve status --json 2>/dev/null | jq -e '[.AllowFunnel // {} | .[]] | any(. == true)' >/dev/null 2>&1; then
    tailscale funnel reset || true
    die "tailscale FUNNEL was enabled on this node and has been reset. Never enable funnel here; re-run bootstrap"
  fi

  dns="$(tailscale status --json | jq -r '.Self.DNSName // ""')"
  dns="${dns%.}"
  if [[ "${dns}" == *.ts.net ]]; then
    # Secure cookies + strict origin checks, valid only for the tailnet dashboard URL.
    # The operator console (:8443) and the customer console on the public website sign
    # in against the same new-api, so their origins are trusted as well.
    local origins="https://${dns},https://${dns}:${OPS_TAILNET_PORT}" web_host
    web_host="$(env_get WEB_HOSTNAME "${DEPLOY_DIR}/.env")"
    [[ -z "${web_host}" ]] || origins+=",https://${web_host}"
    if [[ "$(env_get SESSION_COOKIE_TRUSTED_URL "${DEPLOY_DIR}/.env")" != "${origins}" ]]; then
      env_set SESSION_COOKIE_TRUSTED_URL "${origins}" "${DEPLOY_DIR}/.env"
      warn "SESSION_COOKIE_TRUSTED_URL changed; apply it with: make restart SERVICE=new-api"
    fi
    env_set SESSION_COOKIE_SECURE "true" "${DEPLOY_DIR}/.env"
    ok "dashboard URL (tailnet only): https://${dns}"
    ok "operator console (tailnet only): https://${dns}:${OPS_TAILNET_PORT}/"
    [[ -z "${web_host}" ]] || ok "customer console (public): https://${web_host}/console/"
  else
    warn "could not read this node's MagicDNS name; SESSION_COOKIE_SECURE left as it is"
  fi
}

summary() {
  step "Bootstrap finished"
  local env="${DEPLOY_DIR}/.env" missing=()
  [[ -n "$(env_get TUNNEL_TOKEN "${env}")" ]] || missing+=("TUNNEL_TOKEN")
  cat >&2 <<EOF

  Deploy dir : ${DEPLOY_DIR}
  Config     : ${env}  $( (( ${#missing[@]} )) && printf '(still to fill in: %s)' "${missing[*]}" )
  Next steps (docs/RUNBOOK.md section 1 has the full day-0 checklist):
    1. Log out and back in, so your shell has the 'docker' and 'newapi' groups.
    2. cd ${DEPLOY_DIR}
    3. make init && make deploy && make verify-local
    4. Open the dashboard over the tailnet, create the admin account, add a channel
       and a throwaway test token; fill TEST_VIRTUAL_KEY, TEST_MODEL, RESERVED_PUBLIC_IP.
    5. make pin-tag && make backup && make verify
    6. Operator console: make ops-url (tailnet only). Payments: RUNBOOK section 12.
EOF
}

main() {
  preflight
  base_system
  firewall_baseline
  install_docker
  accounts
  deploy_tree
  env_file
  host_tuning
  host_units
  install_tailscale
  summary
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi
