#!/usr/bin/env bash
# Closes SSH (port 22) towards the internet. Do this last, from a Tailscale session, when everything else works.
#
#   sudo bash /opt/blance/host/close-public-ssh.sh             close port 22
#   sudo bash /opt/blance/host/close-public-ssh.sh --reopen    open it again
#
# It takes the one rule that accepts port 22 out of the running firewall and out of /etc/iptables/rules.v4, and keeps
# a copy of that file. Tailscale SSH goes on working: tailscaled accepts the tailnet in a chain of its own.
# "netfilter-persistent save" is left out on purpose, because it would write the rules of Docker and Tailscale into
# the file too.
#
# If the tailnet is ever out of reach: Oracle console, Instance, Console connection, Launch Cloud Shell connection.
# Sign in with the password of your user, then start this script with --reopen.
set -Eeuo pipefail

FILE=/etc/iptables/rules.v4
RULE=(-p tcp -m state --state NEW -m tcp --dport 22 -j ACCEPT)
LINE="-A INPUT ${RULE[*]}"
USER_HERE="${OPS_USER:-${SUDO_USER:-}}"

die() { printf 'Nothing was changed: %s\n' "$*" >&2; exit 1; }
say() { printf '%s\n' "$*"; }

(( EUID == 0 )) || die "type sudo in front"
command -v iptables > /dev/null || die "iptables is not installed"

# edit_file SED-COMMAND: changes the stored rules and keeps the version from before
edit_file() {
  cp -a "${FILE}" "${FILE}.before-$(date +%Y%m%dT%H%M%S)"
  sed -i "$1" "${FILE}"
}

reopen() {
  if ! iptables -w -C INPUT "${RULE[@]}" 2>/dev/null; then
    local at
    at="$(iptables -w -L INPUT --line-numbers -n | awk '$2 == "REJECT" || $2 == "DROP" { line = $1 } END { print line }')"
    if [[ -n "${at}" ]]; then iptables -w -I INPUT "${at}" "${RULE[@]}"; else iptables -w -A INPUT "${RULE[@]}"; fi
  fi
  if [[ -f "${FILE}" ]] && ! grep -qF -- "${LINE}" "${FILE}"; then
    if grep -qE '^-A INPUT -j REJECT' "${FILE}"; then
      edit_file "0,/^-A INPUT -j REJECT/s//${LINE}\n&/"
    else
      edit_file "0,/^COMMIT/s//${LINE}\n&/"
    fi
  fi
  say "Port 22 is open again on this machine. Oracle's security list must allow it too."
}

# Address this session came from. sudo hides SSH_CONNECTION, so the programs that started this one are asked too.
session_from() {
  local pid=$$ found="${SSH_CONNECTION:-}"
  while [[ -z "${found}" && "${pid}" -gt 1 ]]; do
    found="$(tr '\0' '\n' < "/proc/${pid}/environ" 2>/dev/null | sed -n 's/^SSH_CONNECTION=//p')"
    pid="$(awk '/^PPid:/ {print $2}' "/proc/${pid}/status")"
  done
  echo "${found%% *}"
}

close() {
  local from; from="$(session_from)"
  if [[ -n "${from}" && ! "${from}" =~ ^100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\. && "${from}" != fd7a:115c:a1e0:* ]]; then
    die "this session came from ${from}, not from your tailnet. Connect with: tailscale ssh ${USER_HERE:-ubuntu}@<machine>"
  fi
  [[ -n "${from}" ]] || say "This is no SSH session. That is right for the serial console."
  command -v tailscale > /dev/null || die "Tailscale is not installed, so you would lock yourself out"
  [[ "$(tailscale status --json | jq -r '.BackendState')" == Running ]] || die "Tailscale is not connected, so you would lock yourself out"
  tailscale debug prefs 2>/dev/null | jq -e '.RunSSH == true' > /dev/null \
    || die "Tailscale SSH is off, so you would lock yourself out. Switch it on: sudo tailscale set --ssh"
  # The serial console helps only somebody who can sign in there.
  if [[ -n "${USER_HERE}" && "$(passwd -S "${USER_HERE}" | awk '{print $2}')" != P ]]; then
    die "the user ${USER_HERE} has no password, so the serial console would not help in an emergency. Type: sudo passwd ${USER_HERE}"
  fi

  while iptables -w -C INPUT "${RULE[@]}" 2>/dev/null; do iptables -w -D INPUT "${RULE[@]}"; done
  if [[ -f "${FILE}" ]] && grep -qF -- "${LINE}" "${FILE}"; then edit_file "\|^${LINE}\$|d"; fi
  if iptables -w -S INPUT | grep -E -- '--dport 22 .*-j ACCEPT'; then
    say "The rule above still accepts port 22. It was written by somebody else, so it stays. Look: sudo iptables -S INPUT"
    exit 1
  fi
  say "Port 22 is closed. Keep this session open and try a second one now: tailscale ssh ${USER_HERE:-ubuntu}@<machine>"
  say "Then delete the rule for port 22 in Oracle's security list too: Networking, VCN, Security Lists."
}

case "${1:-}" in
  '') close ;;
  --reopen) reopen ;;
  *) sed -n '4,5p' "${BASH_SOURCE[0]}" | sed 's/^# *//' >&2; exit 2 ;;
esac
