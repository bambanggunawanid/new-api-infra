#!/usr/bin/env bash
# The four official SDKs and seven coding tools against our finished server, with a stand-in for the makers of the models.
#
#   crates/e2e/clients/run.sh                the releases that the documentation names
#   crates/e2e/clients/run.sh --newest       the newest releases: this is the weekly question
#   crates/e2e/clients/run.sh [--newest] -E 'test(codex)'     only some of it
#   crates/e2e/clients/run.sh --serve        only starts the server and says its address and a key, to try another tool by hand
#
# Needs Python 3 with venv, Node.js 22, curl, git, 3 GB of disk, and once the internet, to install them. See README.md.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
newest=no
if [ "${1:-}" = "--newest" ]; then newest=yes; shift; fi
if [ "${1:-}" = "--serve" ]; then
    cd "$root"
    note=$(mktemp -u)
    export BLANCE_SERVE_UNTIL=$note
    "${CARGO:-cargo}" xtask e2e --run-ignored all -E 'test(the_server_stays_until_the_file_is_gone)' --no-capture &
    work=$!
    until [ -s "$note" ]; do kill -0 "$work"; sleep 1; done
    cat "$note"
    echo "It runs for at most four minutes. Then, or when you press Enter, every request is printed."
    read -r _ || wait "$work"
    rm -f "$note"
    wait "$work"
    exit
fi

folder=${BLANCE_CLIENTS_DIR:-${CARGO_TARGET_DIR:-$root/target}/clients}
mkdir -p "$folder/node"
folder=$(cd "$folder" && pwd)

cp "$here/package.json" "$folder/node/package.json"
[ -x "$folder/py/bin/python" ] || python3 -m venv "$folder/py"
if [ "$newest" = yes ]; then
    mapfile -t names < <(node -p "Object.keys(require('$here/package.json').dependencies).map((n) => n + '@latest').join('\n')")
    (cd "$folder/node" && npm install --no-audit --no-fund --loglevel=error "${names[@]}")
    "$folder/py/bin/python" -m pip install --quiet --disable-pip-version-check --upgrade anthropic llm openai requests uv
else
    (cd "$folder/node" && npm install --no-audit --no-fund --loglevel=error)
    "$folder/py/bin/python" -m pip install --quiet --disable-pip-version-check -r "$here/requirements.txt"
fi

# Aider wants an older Python than the others.
aider=(-r "$here/requirements-aider.txt")
if [ "$newest" = yes ]; then aider=(--upgrade aider-chat); fi
[ -x "$folder/aider/bin/python" ] || "$folder/py/bin/uv" venv --quiet --python 3.12 "$folder/aider"
"$folder/py/bin/uv" pip install --quiet --python "$folder/aider/bin/python" "${aider[@]}"

echo "Against these releases:"
node -e "for (const n of Object.keys(require('$here/package.json').dependencies)) console.log('  ' + n, \
    JSON.parse(require('fs').readFileSync('$folder/node/node_modules/' + n + '/package.json')).version, '(Node.js)')"
"$folder/aider/bin/aider" --version | sed 's/^/  /;s/$/ (Python)/'
"$folder/py/bin/python" - <<'PY'
from importlib.metadata import version
for name in ("anthropic", "llm", "openai", "requests"):
    print(f"  {name} {version(name)} (Python)")
PY

cd "$root"
export BLANCE_CLIENTS_DIR=$folder
if [ $# -eq 0 ]; then set -- -E 'binary(clients)'; fi
exec "${CARGO:-cargo}" xtask e2e --run-ignored all "$@"
