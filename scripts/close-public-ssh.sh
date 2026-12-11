#!/usr/bin/env bash
# Close public SSH (tcp/22) in the instance firewall. Run this LAST, and only from a
# Tailscale SSH session, after day-0 go-live is verified.
#
#   sudo bash /opt/newapi/scripts/close-public-ssh.sh           close :22
#   sudo bash /opt/newapi/scripts/close-public-ssh.sh --reopen  put the ACCEPT rule back
#
# What changes: the single "tcp dport 22 ACCEPT" rule is removed from the live INPUT
# chain and from /etc/iptables/rules.v4 (a dated copy of the file is kept). Tailscale
# SSH keeps working: tailscaled accepts tailnet traffic in its own ts-input chain.
# `netfilter-persistent save` is deliberately NOT used: it would also write Docker's
# and Tailscale's runtime chains into the rules file.
#
# Break-glass if the tailnet is ever unreachable: OCI console > Instance > Console
# connection > Launch Cloud Shell connection (serial console), log in with the
# operator password, then run this script with --reopen. See docs/RUNBOOK.md 1.7.
set -Eeuo pipefail

# shellcheck source=scripts/lib.sh
source "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/lib.sh"

RULES_FILE="/etc/iptables/rules.v4"
RULE=(-p tcp -m state --state NEW -m tcp --dport 22 -j ACCEPT)
RULE_TEXT="-A INPUT -p tcp -m state --state NEW -m tcp --dport 22 -j ACCEPT"
OPS_USER="${OPS_USER:-${SUDO_USER:-}}"

(( EUID == 0 )) || die "run with sudo: sudo bash $0"
have iptables || die "iptables not found"

reopen() {
  if iptables -C INPUT "${RULE[@]}" 2>/dev/null; then
    log "live rule already present"
  else
    local reject_line
    reject_line="$(iptables -L INPUT --line-numbers -n | awk '$2 == "REJECT" {print $1; exit}')"
    if [[ -n "${reject_line}" ]]; then
      iptables -I INPUT "${reject_line}" "${RULE[@]}"
    else
      iptables -A INPUT "${RULE[@]}"
    fi
    log "live rule inserted"
  fi
  if [[ -f "${RULES_FILE}" ]] && ! grep -qF -- "${RULE_TEXT}" "${RULES_FILE}"; then
    cp -a "${RULES_FILE}" "${RULES_FILE}.bak-$(date +%Y%m%dT%H%M%S)"
    if grep -qE -- '^-A INPUT -j REJECT' "${RULES_FILE}"; then
      sed -i "0,/^-A INPUT -j REJECT/s//${RULE_TEXT}\n&/" "${RULES_FILE}"
    else
      sed -i "0,/^COMMIT/s//${RULE_TEXT}\n&/" "${RULES_FILE}"
    fi
    log "rule restored in ${RULES_FILE}"
  fi
  ok "public tcp/22 is open again in the instance firewall (the OCI security list must allow it too)"
}

close() {
  # 1. This session must already be coming in over the tailnet.
  local client_ip="${SSH_CONNECTION%% *}"
  if [[ -n "${SSH_CONNECTION:-}" && ! "${client_ip}" =~ ^100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\. && "${client_ip}" != fd7a:115c:a1e0:* ]]; then
    die "this shell came in from ${client_ip}, which is not a tailnet address. Reconnect with 'tailscale ssh ${OPS_USER:-ubuntu}@<tailscale-hostname>' and run the script from there"
  fi
  [[ -n "${SSH_CONNECTION:-}" ]] || warn "not an SSH session (console?); the tailnet-session check is skipped"

  # 2. Tailscale must be up with SSH enabled.
  have tailscale || die "tailscale is not installed; closing :22 would lock you out"
  [[ "$(tailscale status --json | jq -r '.BackendState')" == "Running" ]] || die "tailscale is not connected; closing :22 would lock you out"
  tailscale debug prefs 2>/dev/null | jq -e '.RunSSH == true' >/dev/null \
    || die "Tailscale SSH is not enabled on this node (run: sudo tailscale set --ssh); closing :22 would lock you out"

  # 3. The serial console is only a rescue path if somebody can log in on it.
  if [[ -n "${OPS_USER}" ]] && [[ "$(passwd -S "${OPS_USER}" | awk '{print $2}')" != "P" ]]; then
    die "user ${OPS_USER} has no password, so the OCI serial console could not be used for rescue. Set one (sudo passwd ${OPS_USER}), store it in your password manager, then re-run. sshd keeps refusing passwords; it is for the console only"
  fi

  if iptables -C INPUT "${RULE[@]}" 2>/dev/null; then
    iptables -D INPUT "${RULE[@]}"
    log "live rule removed"
  else
    log "live rule already absent (or written differently: check 'sudo iptables -S INPUT')"
  fi
  if [[ -f "${RULES_FILE}" ]] && grep -qF -- "${RULE_TEXT}" "${RULES_FILE}"; then
    cp -a "${RULES_FILE}" "${RULES_FILE}.bak-$(date +%Y%m%dT%H%M%S)"
    sed -i "\|^${RULE_TEXT}\$|d" "${RULES_FILE}"
    log "rule removed from ${RULES_FILE} (backup kept next to it)"
  fi
  if iptables -S INPUT | grep -qE -- '--dport 22 .*-j ACCEPT'; then
    warn "another rule still accepts tcp/22; inspect: sudo iptables -S INPUT"
  else
    ok "public tcp/22 is closed in the instance firewall. Keep THIS session open and test a second 'tailscale ssh' login now"
  fi
  log "also delete the tcp/22 ingress rule from the OCI security list (Networking > VCN > Security Lists)"
}

case "${1:-}" in
  "")       close ;;
  --reopen) reopen ;;
  *)        sed -n '2,6p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2; exit 2 ;;
esac
