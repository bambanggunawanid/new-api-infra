#!/usr/bin/env bash
# Installs GitHub's runner, so that a push to main reaches this server by itself.
#
#   sudo bash /opt/blance/host/install-runner.sh <owner>/<repository>
#
# Only for a private repository. With a public one, anybody can send a change that starts programs on a runner, so this
# script refuses. `blancectl agent` needs no runner: sudo systemctl enable --now blance-agent.service
set -Eeuo pipefail

VERSION=2.339.0
SUM_ARM64=e129f0ffb318df105d5bfe077981e1e064fda500be5e9f115574f490d0e21429
SUM_X64=f0838d46be1acab720e7d01fdb60ff7b3b5b6c763c3de9d045aadfcbbb4a1599
RUNNER_USER=ghrunner
LABEL=oracle-a1
HOME_DIR=/opt/ghrunner
KIT=/opt/blance/host

die() { printf 'install-runner: %s\n' "$*" >&2; exit 1; }

repository="${1:-}"
[[ "${repository}" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] || die "write owner/repository behind the command"
(( EUID == 0 )) || die "type sudo in front"
[[ -d /run/systemd/system ]] || die "this machine does not run systemd"

# Asked without signing in: 404 means that strangers cannot see it.
status="$(curl --proto =https -sS -o /dev/null -w '%{http_code}' --max-time 20 "https://api.github.com/repos/${repository}" || true)"
case "${status}" in
  404) ;;
  200) die "${repository} is public. Make it private first, or use blancectl agent instead. Nothing was installed" ;;
  *)   die "GitHub answered ${status:-nothing}, so it is not clear whether ${repository} is private. Try again later. Nothing was installed" ;;
esac

[[ -x "${KIT}/blance-deploy" ]] || die "${KIT}/blance-deploy is missing. Start bootstrap.sh first"
# The groups of a user that would give the runner more than its one command.
strong() { id -nG "$1" | tr ' ' '\n' | grep -xE 'root|docker|sudo|adm|lxd|blance' | paste -sd ' '; }

# A runner of an earlier installation may be as strong as root.
is_here=0
for unit in /etc/systemd/system/actions.runner.*.service; do
  [[ -e "${unit}" ]] || continue
  is_here=1
  name="$(basename "${unit}")"
  user="$(systemctl show --property User --value "${name}")"
  folder="$(systemctl show --property WorkingDirectory --value "${name}")"
  more="$(strong "${user:-root}" || true)"
  if [[ "${user}" != "${RUNNER_USER}" || -n "${more}" ]]; then
    cat >&2 <<TEXT
install-runner: another runner is here, and it can do too much: ${name}, user ${user:-root}${more:+, in ${more}}.
Remove it, then start this script again:
  cd ${folder:-<its folder>} && sudo ./svc.sh stop && sudo ./svc.sh uninstall
  sudo gpasswd -d ${user:-<its user>} docker
  At GitHub: Settings, Actions, Runners, remove it from the list
TEXT
    exit 1
  fi
done

case "$(dpkg --print-architecture)" in
  arm64) arch=arm64 sum="${SUM_ARM64}" ;;
  amd64) arch=x64 sum="${SUM_X64}" ;;
  *) die "there is no runner for this processor" ;;
esac

id "${RUNNER_USER}" > /dev/null 2>&1 \
  || useradd --system --create-home --home-dir "${HOME_DIR}" --shell /usr/sbin/nologin --comment "GitHub runner" "${RUNNER_USER}"
more="$(strong "${RUNNER_USER}" || true)"
[[ -z "${more}" ]] || die "${RUNNER_USER} is in a group that gives it too much. Remove it: sudo gpasswd -d ${RUNNER_USER} ${more%% *}"

# A link: each release brings its own version of the file behind it.
ln -sfn "${KIT}/blance-deploy" /usr/local/sbin/blance-deploy
visudo -cqf "${KIT}/sudoers" || die "the sudo rule is not valid. Nothing was installed"
install -o root -g root -m 0440 "${KIT}/sudoers" /etc/sudoers.d/blance-runner
# Adds the rule that keeps the runner away from this machine's identity at Oracle.
if blance-firewall check 2>/dev/null || iptables -S BLANCE-OUT > /dev/null 2>&1; then blance-firewall apply; fi

if (( is_here )); then
  echo "A runner is already installed here. Its one right is in place."
  exit 0
fi

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
curl --proto =https -fsSL --retry 3 -o "${work}/runner.tar.gz" \
  "https://github.com/actions/runner/releases/download/v${VERSION}/actions-runner-linux-${arch}-${VERSION}.tar.gz"
echo "${sum}  ${work}/runner.tar.gz" | sha256sum --check --status || die "the downloaded file has a wrong checksum. Nothing was unpacked"
tar -xzf "${work}/runner.tar.gz" -C "${HOME_DIR}"
chown -R "${RUNNER_USER}:${RUNNER_USER}" "${HOME_DIR}"
"${HOME_DIR}/bin/installdependencies.sh" > /dev/null

cat <<TEXT
GitHub shows a token for new runners here:
  https://github.com/${repository}/settings/actions/runners/new
Copy only the value behind --token. It works for one hour and only once.
TEXT
read -r -s -p "Token: " token
echo
[[ -n "${token}" ]] || die "no token was typed. Start this script again when you have it"
cd "${HOME_DIR}"
sudo -u "${RUNNER_USER}" ./config.sh --unattended --url "https://github.com/${repository}" --token "${token}" \
  --name "$(hostname -s)" --labels "${LABEL}" --replace
./svc.sh install "${RUNNER_USER}"
./svc.sh start
cat <<TEXT
The runner is installed. Two settings at GitHub switch deploys on:
  Settings, Secrets and variables, Actions, Variables:  DEPLOY_ON_VM = true
  Settings, Actions, General: allow only actions that are pinned by commit
TEXT
