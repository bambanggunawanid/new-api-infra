#!/bin/sh
# Plays the command of Tailscale on a test machine. /etc/funnel switches the funnel on.
funnel=false; [ -e /etc/funnel ] && funnel=true
case "$1 $2" in
  "status --json") echo '{"BackendState":"Running","Self":{"DNSName":"box.tail1.ts.net."}}' ;;
  "serve status")
    if [ "$3" = --json ]; then
      echo "{\"Web\":{\"box.tail1.ts.net:8443\":{\"Handlers\":{\"/\":{\"Proxy\":\"http://127.0.0.1:8082\"}}}},\"AllowFunnel\":{\"box.tail1.ts.net:8443\":$funnel}}"
    else
      echo "https://box.tail1.ts.net:8443 (tailnet only)"
    fi ;;
  *) echo "tailscale: unknown $*" >&2; exit 1 ;;
esac
