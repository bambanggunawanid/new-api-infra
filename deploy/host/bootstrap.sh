#!/usr/bin/env bash
# Prepares a fresh Ubuntu 24.04 machine for the service. Safe to repeat: it changes only what is missing or different.
#
#   sudo bash deploy/host/bootstrap.sh             from a copy of the repository
#   sudo bash /opt/blance/host/bootstrap.sh        later, on a machine that is already set up
#   ... --dry-run                                  only says what it would do
#
# It installs Docker, automatic security updates, users, folders, the settings file with new secrets, our firewall
# rules, the systemd units and Tailscale. It opens no port, and it asks before it touches the firewall.
#
# Values that can be given in front, for example  sudo RELEASE=sha256:... bash deploy/host/bootstrap.sh
#   RELEASE=sha256:...       take blancectl out of this release (needs CORE_IMAGE in the settings file)
#   GITHUB_REPO=owner/name   also install GitHub's runner; refused while the repository is public
#   TS_HOSTNAME=blance       name of this machine in the tailnet
#   TS_AUTHKEY=tskey-...     join the tailnet without a browser
#   SKIP_TAILSCALE=1         leave Tailscale alone
#   NONINTERACTIVE=1         never ask. The firewall is then changed only with FIREWALL=yes
set -Eeuo pipefail
umask 022

DIR=/opt/blance
ENV_FILE="${DIR}/.env"
# Exists as long as nobody has typed the fingerprint of the master key from the paper.
PAPER_OPEN="${DIR}/secrets/master-key-not-on-paper"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
KIT="$(dirname "${HERE}")"
# In the repository two files lie one folder higher; in the kit of a release they are beside the others.
TOP="${KIT}"
[[ -f "${TOP}/.env.example" ]] || TOP="$(dirname "${KIT}")"
DRY_RUN=0
export DEBIAN_FRONTEND=noninteractive

step() { printf '\n== %s\n' "$*"; }
say()  { printf '   %s\n' "$*"; }
warn() { printf '   NOTE: %s\n' "$*"; }
die()  { printf '\nbootstrap stopped: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" > /dev/null 2>&1; }
asks() { [[ "${NONINTERACTIVE:-0}" != 1 && -t 0 ]]; }
# True when this is only a rehearsal; prints what would happen.
only_say() { (( DRY_RUN )) || return 1; say "would: $*"; }

trap 'printf "\nbootstrap stopped in line %s. Nothing is half done: repair the cause and start it again.\n" "${LINENO}" >&2' ERR

# put MODE SOURCE TARGET: copies when something differs. Returns 1 when nothing changed.
put() {
  if [[ -f "$3" ]] && cmp -s "$2" "$3"; then chmod "$1" "$3"; return 1; fi
  install -D -o root -g root -m "$1" "$2" "$3"
  say "wrote $3"
}

# The list of packages. apt itself calls it a success when a source could not be reached.
refresh_packages() { apt-get update -qq -o APT::Update::Error-Mode=any; }

# units ARGUMENTS: systemctl, or a remark where no systemd runs (a container)
units() {
  if [[ -d /run/systemd/system ]]; then systemctl --quiet "$@"; else warn "no systemd here, left out: systemctl $*"; fi
}

setting() { sed -n "s/^$1=//p" "${ENV_FILE}" | tail -n 1; }
# The value comes on standard input, so it never shows in the list of processes.
set_setting() {
  local name="$1" new
  new="$(mktemp "${DIR}/.env.XXXXXX")"
  chmod 0400 "${new}"
  # shellcheck disable=SC2016
  awk -v name="${name}" 'NR == FNR { value = $0; next } index($0, name "=") == 1 { print name "=" value; done = 1; next } { print }
    END { if (!done) print name "=" value }' - "${ENV_FILE}" > "${new}"
  mv -f "${new}" "${ENV_FILE}"
}

# ask NAME hidden|shown "text": fills an empty setting, when somebody sits in front of the screen
ask() {
  local name="$1" value
  [[ -z "$(setting "${name}")" ]] || return 0
  if ! asks; then warn "${name} is empty. Set it: sudoedit ${ENV_FILE}"; return 0; fi
  printf '\n   %s\n' "$3"
  if [[ "$2" == hidden ]]; then read -r -s -p "   ${name}: " value; echo; else read -r -p "   ${name}: " value; fi
  value="${value//[[:space:]]/}"
  if [[ -n "${value}" ]]; then printf '%s\n' "${value}" | set_setting "${name}"; else warn "${name} stays empty for now"; fi
}

look_around() {
  step "This machine"
  (( EUID == 0 )) || die "type sudo in front"
  [[ -r /etc/os-release ]] || die "/etc/os-release is missing. This script is for Ubuntu 24.04"
  # shellcheck disable=SC1091
  source /etc/os-release
  [[ "${ID:-} ${VERSION_ID:-}" == "ubuntu 24.04" ]] || die "this is ${PRETTY_NAME:-unknown}. This script is for Ubuntu 24.04"
  CODENAME="${VERSION_CODENAME}"
  ARCH="$(dpkg --print-architecture)"
  [[ "${ARCH}" == arm64 ]] || warn "the processor is ${ARCH}. Our releases are built for arm64"
  local file
  for file in "${KIT}/host/blance-firewall" "${KIT}/systemd/blance-backup.timer" "${TOP}/.env.example" "${TOP}/Makefile"; do
    [[ -f "${file}" ]] || die "${file} is missing. Start this script from a complete copy of the repository or from ${DIR}/host"
  done
  say "${PRETTY_NAME}, ${ARCH}, files from ${KIT}"
  if [[ -d /opt/newapi ]]; then OLD_KIT=1; old_kit_note; fi
}

old_kit_note() {
  cat <<'TEXT'

   This machine still has the old kit in /opt/newapi. Nothing there is touched. Before the first deploy of the new
   service, take these steps yourself, in this order:
     1. Copy the tunnel token:      sudo grep '^TUNNEL_TOKEN=' /opt/newapi/.env     into /opt/blance/.env
     2. Copy the payment settings that you had filled in. PUBLIC_HOSTNAME is now API_URL, WEB_HOSTNAME is SITE_URL.
     3. Make a last backup:         make -C /opt/newapi backup
     4. Stop the old containers:    make -C /opt/newapi down
     5. Stop its timer and rights:  sudo systemctl disable --now newapi-backup.timer
                                    sudo rm -f /etc/sudoers.d/newapi-backup /etc/logrotate.d/newapi /etc/tmpfiles.d/newapi.conf
     6. Take away its address:      sudo tailscale serve --https=443 off
     7. Take the runner out of the docker group, or remove it: sudo gpasswd -d <runner user> docker
   In the tunnel of Cloudflare nothing changes: http://edge-proxy:80 for the API, http://edge-proxy:8080 for the website.
     8. After the first deploy, bring the customers over: their keys, passwords and credit go on. Runbook, old gateway.
   Keep /opt/newapi until the new service has run for a month, but not its databases and backups: they hold every key of
   your customers in clear text. The runbook, old gateway, says how to destroy them after step 8.
TEXT
}

system_packages() {
  step "Time zone, packages, security updates"
  only_say "set the time zone Asia/Jakarta, install a few packages of Ubuntu, switch on security updates and fail2ban" && return
  local wanted=(ca-certificates curl gnupg jq make openssl rclone unattended-upgrades fail2ban iptables iproute2 sudo tzdata)
  local missing=() package
  for package in "${wanted[@]}"; do dpkg -s "${package}" > /dev/null 2>&1 || missing+=("${package}"); done
  if (( ${#missing[@]} )); then
    refresh_packages
    apt-get install -y -qq --no-install-recommends "${missing[@]}" > /dev/null
    say "installed ${missing[*]}"
  fi
  if [[ "$(readlink -f /etc/localtime)" != /usr/share/zoneinfo/Asia/Jakarta ]]; then
    ln -sf /usr/share/zoneinfo/Asia/Jakarta /etc/localtime
    echo Asia/Jakarta > /etc/timezone
  fi

  local new; new="$(mktemp)"
  cat > "${new}" <<'TEXT'
// Written by blance/bootstrap.sh. Installs the security updates of Ubuntu every day.
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Unattended-Upgrade "1";
APT::Periodic::AutocleanInterval "7";
// A person decides about a restart: it cuts running answers. `make status` says when one is due.
Unattended-Upgrade::Automatic-Reboot "false";
TEXT
  put 0644 "${new}" /etc/apt/apt.conf.d/52blance-security-updates || true
  cat > "${new}" <<'TEXT'
# Written by blance/bootstrap.sh. Counts only while port 22 is open to the internet.
[sshd]
enabled  = true
backend  = systemd
maxretry = 5
findtime = 10m
bantime  = 1h
TEXT
  if put 0644 "${new}" /etc/fail2ban/jail.d/blance-sshd.local; then
    units enable fail2ban
    units restart fail2ban || warn "fail2ban did not start. Look: systemctl status fail2ban"
  fi
  cat > "${new}" <<'TEXT'
# Written by blance/bootstrap.sh. The tunnel to Cloudflare asks for larger buffers than the kernel gives by itself.
net.core.rmem_max = 7500000
net.core.wmem_max = 7500000
TEXT
  if put 0644 "${new}" /etc/sysctl.d/60-blance.conf; then sysctl -q --load /etc/sysctl.d/60-blance.conf || warn "the kernel did not take the buffer sizes"; fi
  rm -f "${new}"
  units enable --now unattended-upgrades
}

# A file that is whole and holds the key with the fingerprint that Docker's documentation names.
is_dockers_key() {
  [[ "$(tail -n 1 "$1" 2>/dev/null)" == "-----END PGP PUBLIC KEY BLOCK-----" ]] || return 1
  [[ "$(gpg --homedir "$(mktemp -d)" --show-keys --with-colons "$1" 2>/dev/null)" == *:9DC858229FC7DD38854AE2D88D81803C0EBFCD88:* ]]
}

docker_engine() {
  step "Docker"
  only_say "add Docker's own package source and install Docker with Compose" && return
  local list="deb [arch=${ARCH} signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/ubuntu ${CODENAME} stable"
  local new; new="$(mktemp)"
  if ! is_dockers_key /etc/apt/keyrings/docker.asc; then
    curl --proto =https -fsSL https://download.docker.com/linux/ubuntu/gpg -o "${new}"
    is_dockers_key "${new}" || die "the key of Docker's package source is not the known one, or it did not arrive whole"
    install -D -o root -g root -m 0644 "${new}" /etc/apt/keyrings/docker.asc
  fi
  echo "${list}" > /etc/apt/sources.list.d/docker.list
  if ! dpkg -s docker-ce docker-ce-cli containerd.io docker-compose-plugin > /dev/null 2>&1; then
    refresh_packages
    apt-get install -y -qq docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin > /dev/null
  fi
  # live-restore: an update of Docker does not stop our containers. userland-proxy: our firewall rule for the operator
  # door counts on it, because the connection to the container then comes from root.
  if ! { [[ ! -s /etc/docker/daemon.json ]] && echo '{}' || cat /etc/docker/daemon.json; } \
    | jq '. + {"live-restore": true, "userland-proxy": true, "log-driver": "local", "log-opts": {"max-size": "20m", "max-file": "5"}}' > "${new}"; then
    die "/etc/docker/daemon.json is not valid JSON. Repair it, then start this script again"
  fi
  if put 0644 "${new}" /etc/docker/daemon.json; then units restart docker; fi
  rm -f "${new}"
  units enable --now docker
  say "$(docker --version)"
  say "Docker counts as root, so nobody is put into the group docker. make uses sudo."
}

# account NAME NUMBER WHAT
account() {
  local taken
  taken="$(getent passwd "$2" | cut -d: -f1 || true)"
  [[ -z "${taken}" || "${taken}" == "$1" ]] || die "the user number $2 belongs to ${taken}, but the containers need it for $1"
  getent group "$1" > /dev/null || groupadd --gid "$2" "$1"
  id "$1" > /dev/null 2>&1 \
    || useradd --uid "$2" --gid "$2" --no-create-home --home-dir "${DIR}" --shell /usr/sbin/nologin --comment "$3" "$1"
  [[ "$(id -u "$1")" == "$2" ]] || die "the user $1 exists with another number than $2"
}

accounts_and_folders() {
  step "Users and folders"
  only_say "make the users blance (10001) and blance-bot (10002) and the folders below ${DIR}" && return
  account blance 10001 "BlanceAI server"
  account blance-bot 10002 "BlanceAI Telegram bot"
  install -d -o root -g root -m 0755 "${DIR}" "${DIR}"/{compose,releases,host,systemd,docs}
  install -d -o root -g root -m 0700 "${DIR}"/{backup,secrets,rclone}
  install -d -o 10001 -g 10001 -m 0750 "${DIR}"/{data,journal,litestream}
  install -d -o root -g root -m 0755 "${DIR}/logs"
  # 101 is nginx inside its container.
  install -d -o 101 -g 101 -m 0750 "${DIR}"/logs/{edge,ops}
  [[ -f "${DIR}/rclone/rclone.conf" ]] || install -o root -g root -m 0600 /dev/null "${DIR}/rclone/rclone.conf"
  if [[ "${KIT}" != "${DIR}" ]]; then
    local file
    for file in "${KIT}"/host/* "${KIT}"/systemd/*; do
      put "$([[ -x "${file}" ]] && echo 0755 || echo 0644)" "${file}" "${DIR}/${file#"${KIT}"/}" || true
    done
    put 0644 "${TOP}/Makefile" "${DIR}/Makefile" || true
    put 0644 "${TOP}/.env.example" "${DIR}/.env.example" || true
    [[ ! -f "${TOP}/docs/RUNBOOK.md" ]] || put 0644 "${TOP}/docs/RUNBOOK.md" "${DIR}/docs/RUNBOOK.md" || true
  fi
  # A link: each release brings its own version of the file behind it.
  ln -sfn "${DIR}/host/blance-firewall" /usr/local/sbin/blance-firewall
}

settings_file() {
  step "Settings ${ENV_FILE}"
  only_say "make ${ENV_FILE} from .env.example with new secrets, readable for root only" && return
  if [[ ! -f "${ENV_FILE}" ]]; then
    install -o root -g root -m 0400 "${TOP}/.env.example" "${ENV_FILE}"
    say "made ${ENV_FILE}"
  fi
  # Names that came with a newer version. Values that are there stay as they are.
  local line added=()
  while read -r line; do
    grep -q "^${line%%=*}=" "${ENV_FILE}" && continue
    printf '%s\n' "${line#*=}" | set_setting "${line%%=*}"
    added+=("${line%%=*}")
  done < <(grep -E '^[A-Z][A-Z0-9_]*=' "${TOP}/.env.example")
  (( ${#added[@]} == 0 )) || say "added ${added[*]}"
  chown root:root "${ENV_FILE}"
  chmod 0400 "${ENV_FILE}"

  if [[ -z "$(setting BOT_SERVICE_TOKEN)" ]]; then openssl rand -hex 32 | set_setting BOT_SERVICE_TOKEN; fi
  if [[ -z "$(setting CORE_MASTER_KEYS)" ]]; then
    # First the mark, then the key: a key in use that nobody has written down must never go unnoticed.
    install -o root -g root -m 0600 /dev/null "${PAPER_OPEN}"
    printf '1:%s\n' "$(openssl rand -base64 32)" | set_setting CORE_MASTER_KEYS
  fi
  if [[ -e "${PAPER_OPEN}" ]]; then master_key; fi

  if [[ "$(setting SITE_URL)" == https://example.com ]] && asks; then
    local domain
    printf '\n   Which domain has the website? For example: example.com\n'
    read -r -p "   Domain: " domain
    domain="$(tr -d '[:space:]' <<< "${domain#https://}" | sed 's#/.*##')"
    if [[ "${domain}" =~ ^[a-z0-9.-]+\.[a-z]+$ ]]; then
      echo "https://${domain}" | set_setting SITE_URL
      echo "https://api.${domain#www.}" | set_setting API_URL
    fi
  fi
  [[ "$(setting SITE_URL)" != https://example.com ]] || warn "SITE_URL and API_URL are still the example. Set them: sudoedit ${ENV_FILE}"
  ask TUNNEL_TOKEN hidden "Token of the Cloudflare tunnel: Zero Trust, Networks, Tunnels, your tunnel. Copy the text that starts with eyJ."
  ask CORE_IMAGE shown "Address of our image without a version: ghcr.io/<owner>/blance"
  ask RELEASE_PUBLIC_KEY shown "Public key of our releases: the last line of the file release.pub that you made for GitHub."
  ask BACKUP_AGE_RECIPIENT shown "Public key for backups. It starts with age1. Make a pair on your own computer with age-keygen, or later with: make new-backup-key"
}

# Shown only on a screen, and at every start until the fingerprint was typed from the paper. Without the key nobody can open
# the database again.
master_key() {
  local key fingerprint
  key="$(setting CORE_MASTER_KEYS)"
  # Several after a rotation: the first one is in use.
  key="${key%%,*}"
  fingerprint="$(base64 -d <<< "${key#*:}" | sha256sum | cut -c1-8)"
  if ! asks; then
    warn "a master key was made, fingerprint ${fingerprint}, and it is on no paper yet. Start this script again in a terminal: it shows the key"
    return
  fi
  cat <<TEXT

   ------------------------------------------------------------------------------
   Master key:    ${key}
   Fingerprint:   ${fingerprint}

   Write both on paper now and keep the paper in a safe place, away from this machine.
   Without this key every API key stops working and nothing in the database can be opened, not even from a backup.
   It is in no backup, and it is not shown again after you have typed the fingerprint.
   ------------------------------------------------------------------------------
TEXT
  local typed
  while :; do
    read -r -p "   Type the fingerprint from the paper: " typed
    [[ "${typed}" == "${fingerprint}" ]] && break
    echo "   That does not match. Look at the paper again."
  done
  rm -f "${PAPER_OPEN}"
  say "right. After the first deploy, confirm it to the server too: make confirm-master-key"
}

firewall() {
  step "Firewall"
  only_say "ask, then add these rules in chains of their own. They open nothing:" \
    && { RUNNER_USER=ghrunner bash "${KIT}/host/blance-firewall" show | sed 's/^/     /'; return; }
  if ! dpkg -s iptables-persistent > /dev/null 2>&1; then
    # "false": the package must not write down the rules of Docker and Tailscale. Oracle's own file stays as it is.
    printf 'iptables-persistent iptables-persistent/autosave_v%s boolean false\n' 4 6 | debconf-set-selections
    apt-get install -y -qq iptables-persistent > /dev/null
  fi
  units enable netfilter-persistent
  if blance-firewall check 2>/dev/null; then
    say "our rules are in place"
  else
    say "These rules are missing. They open no port and leave SSH as it is:"
    blance-firewall show | sed 's/^/     /'
    local answer="${FIREWALL:-no}"
    if asks; then read -r -p "   Add them now? Type yes: " answer; fi
    if [[ "${answer}" != yes ]]; then
      warn "the firewall was not changed. Add the rules later: sudo blance-firewall apply"
      return
    fi
    blance-firewall apply
    say "added"
  fi
  local new; new="$(mktemp)"
  cat > "${new}" <<'TEXT'
#!/bin/sh
# Written by blance/bootstrap.sh. iptables-persistent calls this at every start, after Oracle's rules are loaded.
case "$1" in start) exec /usr/local/sbin/blance-firewall start ;; esac
TEXT
  put 0755 "${new}" /usr/share/netfilter-persistent/plugins.d/50-blance || true
  rm -f "${new}"
  if ! grep -qE '^-A INPUT -j (REJECT|DROP)' <<< "$(iptables -S INPUT)"; then
    warn "the chain INPUT does not refuse everything else, as Oracle's image does. Look: sudo iptables -S INPUT"
  fi
}

host_tool() {
  step "blancectl"
  local image digest="${RELEASE:-}" id
  if [[ -x /usr/local/sbin/blancectl ]]; then say "is installed. Each deploy brings its own version"; return; fi
  only_say "take blancectl out of the release given with RELEASE=sha256:..." && return
  image="$(setting CORE_IMAGE)"
  if [[ -z "${digest}" || -z "${image}" ]]; then
    warn "blancectl is not installed yet. The list at the end says how"
    return
  fi
  [[ "${digest}" =~ ^sha256:[0-9a-f]{64}$ ]] || die "RELEASE must be sha256: and 64 characters"
  docker pull --quiet "${image}@${digest}" > /dev/null \
    || die "the image could not be loaded. If it is private, sign in once: sudo docker login ${image%%/*}   (a token that may only read packages)"
  id="$(docker create --network none "${image}@${digest}" none)"
  docker cp --quiet "${id}:/blancectl" /usr/local/sbin/.blancectl.new
  docker rm "${id}" > /dev/null
  chown root:root /usr/local/sbin/.blancectl.new
  chmod 0755 /usr/local/sbin/.blancectl.new
  /usr/local/sbin/.blancectl.new --version || die "blancectl from this image does not run here. Is the image built for ${ARCH}?"
  mv -f /usr/local/sbin/.blancectl.new /usr/local/sbin/blancectl
}

system_units() {
  step "Timers"
  only_say "install the units for backup (02:30), watch (every minute), drill (Sunday) and deploy" && return
  local file changed=0
  for file in "${KIT}"/systemd/*; do
    if put 0644 "${file}" "/etc/systemd/system/$(basename "${file}")"; then changed=1; fi
  done
  (( changed == 0 )) || units daemon-reload
  units enable --now blance-backup.timer blance-watch.timer blance-drill.timer
  say "they wait until the first deploy is done. blance-agent.service stays off"
}

tailnet() {
  step "Tailscale"
  if [[ "${SKIP_TAILSCALE:-0}" == 1 ]]; then warn "left out. The operator console is then only on 127.0.0.1:8082"; return; fi
  only_say "install Tailscale from its own package source, join your tailnet, and serve 127.0.0.1:8082 on port 8443" && return
  if ! have tailscale; then
    curl --proto =https -fsSL "https://pkgs.tailscale.com/stable/ubuntu/${CODENAME}.noarmor.gpg" -o /usr/share/keyrings/tailscale-archive-keyring.gpg
    echo "deb [signed-by=/usr/share/keyrings/tailscale-archive-keyring.gpg] https://pkgs.tailscale.com/stable/ubuntu ${CODENAME} main" \
      > /etc/apt/sources.list.d/tailscale.list
    refresh_packages
    apt-get install -y -qq tailscale > /dev/null
  fi
  units enable --now tailscaled
  local options=(--hostname="${TS_HOSTNAME:-blance}" --accept-dns=false --ssh)
  if [[ "$(tailscale status --json 2>/dev/null | jq -r '.BackendState // ""')" != Running ]]; then
    if [[ -n "${TS_AUTHKEY:-}" ]]; then
      tailscale up "${options[@]}" --auth-key="${TS_AUTHKEY}"
    elif asks; then
      say "Open the address below in a browser and sign in to your tailnet:"
      tailscale up "${options[@]}"
    else
      warn "not signed in. Type: sudo tailscale up ${options[*]}   and start this script again"
      return
    fi
  else
    tailscale set "${options[@]}"
  fi
  # Funnel would put the operator door on the internet.
  if tailscale serve status --json 2>/dev/null | jq -e '[.AllowFunnel // {} | .[]] | any' > /dev/null; then
    tailscale funnel reset
    warn "Tailscale's funnel was on and has been switched off. Never switch it on here"
  fi
  if ! tailscale serve status --json 2>/dev/null | jq -e '[.Web // {} | to_entries[] | select(.key | endswith(":8443")) | .value.Handlers[]?.Proxy] | any(. == "http://127.0.0.1:8082")' > /dev/null; then
    timeout 60 tailscale serve --bg --https=8443 http://127.0.0.1:8082 < /dev/null \
      || warn "Tailscale did not serve the operator door. Switch on MagicDNS and HTTPS certificates at login.tailscale.com, page DNS, then start this script again"
  fi
  local name
  name="$(tailscale status --json | jq -r '.Self.DNSName // "" | rtrimstr(".")')"
  if [[ "${name}" == *.ts.net && "$(setting OPS_URL)" != "https://${name}:8443" ]]; then
    echo "https://${name}:8443" | set_setting OPS_URL
  fi
  say "operator console, only for your tailnet: $(setting OPS_URL)"
}

runner() {
  [[ -n "${GITHUB_REPO:-}" ]] || return 0
  step "GitHub's runner"
  only_say "install it for ${GITHUB_REPO}, if that repository is private" && return
  bash "${KIT}/host/install-runner.sh" "${GITHUB_REPO}"
}

next_steps() {
  (( DRY_RUN )) && { printf '\nThis was a rehearsal. Nothing was changed.\n'; return; }
  step "Done"
  local number=0 todo=("Fill in what is empty:       sudoedit ${ENV_FILE}")
  if [[ ! -x /usr/local/sbin/blancectl ]]; then
    todo+=("Install blancectl:           sudo RELEASE=sha256:... bash ${DIR}/host/bootstrap.sh      (the image workflow prints the digest)")
  fi
  todo+=("Check the settings:          cd ${DIR} && make env-check"
    "First deploy:                make init deploy DIGEST=sha256:..."
    "Your first sign-in:          make server ARGS=\"operator invite <your name>\""
    "Confirm the paper copies:    make confirm-master-key confirm-backup-key"
    "See that everything works:   make verify"
    "At login.tailscale.com, Access controls: the rules of ${DIR}/host/tailscale-acl.hujson, with your own sign-in name."
    "In the Oracle console: instance metadata \"Version 2 only\", and a password for the serial console."
    "Last of all, from a Tailscale session: sudo bash ${DIR}/host/close-public-ssh.sh")
  say "What is left (the runbook has the whole list: ${DIR}/docs/RUNBOOK.md):"
  local line
  for line in "${todo[@]}"; do number=$((number + 1)); say "  ${number}. ${line}"; done
  if [[ -n "${OLD_KIT:-}" ]]; then say "The old kit is still in /opt/newapi. Its steps are at the top of this output."; fi
  if [[ -f /var/run/reboot-required ]]; then warn "Ubuntu wants a restart of the machine"; fi
}

main() {
  case "${1:-}" in
    '') ;;
    --dry-run) DRY_RUN=1 ;;
    *) sed -n '2,17p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 2 ;;
  esac
  look_around
  system_packages
  docker_engine
  accounts_and_folders
  settings_file
  firewall
  host_tool
  system_units
  tailnet
  runner
  next_steps
}

main "$@"
