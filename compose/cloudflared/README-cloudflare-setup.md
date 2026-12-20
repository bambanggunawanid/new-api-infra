# Cloudflare setup (console walkthrough)

One-time setup of the public door: `https://api.[your-domain.tld]` → Cloudflare edge →
Cloudflare Tunnel → `edge-proxy` (nginx) → `new-api`. Nothing listens on a public port of
the VM; `cloudflared` dials out to Cloudflare.

Menu names below are the ones in the Cloudflare dashboard at the time of writing. If a
label moved, search the dashboard for the term in **bold**.

## 1. Prerequisites

- The domain is an active zone in your Cloudflare account (nameservers point to Cloudflare).
- Zero Trust is enabled for the account (the free plan is enough for a tunnel).

## 2. Create the tunnel and get the token

1. Open <https://one.dash.cloudflare.com> → **Networks** → **Tunnels** → **Create a tunnel**.
2. Connector type: **Cloudflared**. Name: `newapi-oracle-a1`. **Save tunnel**.
3. The next page shows install commands. Do not run them. Copy only the token: the long
   string starting with `eyJ` that follows `--token`.
4. Put it into the server-side `.env` (never into git, never into chat):
   - during bootstrap: paste it at the `TUNNEL_TOKEN:` prompt, or
   - afterwards: `nano /opt/newapi/.env`, set `TUNNEL_TOKEN=<token>` on one line, no quotes.
5. Leave the Cloudflare page open; the connector appears as **Connected** after
   `make deploy` on the VM.

The tunnel is *remotely managed*: its routing lives in the Cloudflare dashboard, and the
only thing on the VM is the token. The compose service is:

```yaml
cloudflared:
  image: cloudflare/cloudflared:${CLOUDFLARED_TAG}   # multi-arch, arm64 included
  command: ["tunnel", "--no-autoupdate", "run"]
  environment:
    TUNNEL_TOKEN: ${TUNNEL_TOKEN}
  # no ports
```

## 3. Route the public hostname (done once)

In the tunnel → **Public Hostname** tab → **Add a public hostname**:

| Field | Value |
| --- | --- |
| Subdomain | `api` |
| Domain | `your-domain.tld` |
| Path | *(leave empty)* |
| Service type | `HTTP` |
| URL | `edge-proxy:80` |

Save. Cloudflare creates the proxied (orange-cloud) DNS record
`api.your-domain.tld  CNAME  <tunnel-id>.cfargotunnel.com` for you.

### 3b. Route the website (landing page + customer console)

Add a second public hostname on the same tunnel:

| Field | Value |
| --- | --- |
| Subdomain | *(empty, for the apex `your-domain.tld`)* |
| Domain | `your-domain.tld` |
| Path | *(leave empty)* |
| Service type | `HTTP` |
| URL | `edge-proxy:8080` |

Mind the port: `:80` is the API door, `:8080` is the website. For `www`, add a Cloudflare
**Redirect Rule** (`www.your-domain.tld/*` → `https://your-domain.tld/$1`, 301) rather
than a third hostname, so sign-in cookies live on one origin only. The hostname must
equal `WEB_HOSTNAME` in `/opt/newapi/.env`.

Never route any hostname to `new-api:3000`: that would publish the admin dashboard. The
admin dashboard is reachable over Tailscale only. The same goes for `ops-proxy:8082` (the
operator console: it answers 403 to the tunnel anyway) and for `billing:8090` or
`billing:8091` (the payment service: its public paths already reach it through
`edge-proxy:8080`, and its operator port must stay private).

### What happens to everything else

- A remotely-managed tunnel always ends with a built-in **catch-all rule**
  `http_status:404`. It is shown under the public hostname list. Leave it at
  `http_status:404`: any request that reaches the tunnel for a hostname you did not
  route gets a 404 from `cloudflared` and never reaches the VM's containers.
- Other hostnames of your zone have no DNS record pointing at the tunnel, so their
  traffic never enters it.
- On the routed hostname, `edge-proxy` only forwards `/v1/*`. `/` returns a JSON 404,
  everything else is dropped (nginx 444, which Cloudflare shows to the caller as a 502
  or 520 error page).

## 4. Zone settings

Apply these to the zone that holds `api.your-domain.tld`.

| Where | Setting | Value | Why |
| --- | --- | --- | --- |
| DNS → Records | `api` record | **Proxied** (orange cloud) | Created by step 3; keep it proxied. |
| SSL/TLS → Overview | Encryption mode | **Full (strict)** | Good default for the zone. The tunnel hop is encrypted independently of this setting. |
| SSL/TLS → Edge Certificates | Always Use HTTPS | **On** | Plain-HTTP API calls would leak bearer tokens. |
| Speed → Optimization | **Rocket Loader** | **Off** | Only rewrites HTML; pointless on an API zone. |
| Scrape Shield | **Email Address Obfuscation** | **Off** | Same reason; it must never touch API responses. |
| Caching → Cache Rules | New rule "Bypass cache for API" | *If* `URI Path` `starts with` `/v1/` *or* `starts with` `/api/` *or* `starts with` `/pg/` *then* **Bypass cache** | API and console responses must never be cached. |
| Speed → Optimization → Protocol | **HTTP/2 to Origin** | **On** (default) | Keep the default. It governs direct origin connections; the tunnel uses its own transport. |
| Security → Bots | **Bot Fight Mode** | **Off** | API clients are not browsers. Bot Fight Mode challenges them and cannot be bypassed per path. |
| Security → Settings | Security Level | not "I'm Under Attack" | The interstitial breaks every API client. |

Notes:

- **SSE streaming works without extra settings.** Cloudflare streams
  `text/event-stream` responses, and `edge-proxy` has buffering off.
- **Cloudflare's 100-second rule:** if the origin sends no bytes for 100 seconds,
  Cloudflare answers `524`. Streaming requests are fine because bytes keep flowing.
  Tell clients to use `stream: true` for long generations.
- Request bodies: `edge-proxy` accepts up to 25 MB; Cloudflare's own limit is higher on
  every plan.
- Optional: a Cloudflare **WAF rate limiting rule** on `/v1/` as a first layer. The
  per-IP limits in `edge-proxy` (20 req/s, burst 40, 64 concurrent) apply either way.

- The website's static files are sent with `Cache-Control: no-cache`, so a deploy is
  visible at once and nothing has to be purged.

### 4b. Payment provider callbacks (once payments are switched on)

Tripay, Duitku and OxaPay call `https://your-domain.tld/api/pay/webhook/<provider>` from
their own servers. A browser challenge would make those calls fail silently, and the
provider gives up after a few retries (Tripay after 3 tries 2 minutes apart). Add, on the
website's zone:

| Where | Setting | Value |
| --- | --- | --- |
| Security → WAF → Custom rules | New rule "Payment callbacks" | *If* `URI Path` `starts with` `/api/pay/webhook/` *and* `Request Method` `equals` `POST` *then* **Skip**: all remaining custom rules, rate limiting rules, managed rules, Super Bot Fight Mode and Browser Integrity Check |
| Security → Bots | Bot Fight Mode | **Off** (it cannot be skipped per path) |

This only lets the request reach `edge-proxy`; nothing is trusted because of it. The
billing service checks every callback's signature and then asks the provider for the
payment's real status before it adds credit. Check the Cloudflare **Security → Events**
log after the first sandbox payment: a callback that was challenged shows there.

Never register a `www.` URL at a provider: `www` is a redirect, and a provider's
server-to-server POST does not follow it.

## 5. Never put Cloudflare Access in front of `/v1/*`

Do not create an Access application for `api.your-domain.tld`. Machines call this
hostname with bearer tokens; an Access login page would break every client. Authentication
on the public door is new-api's own virtual tokens. The dashboard is protected by not
being on the public door at all (tailnet only), not by Cloudflare.

## 6. Check

After `make deploy` on the VM:

```bash
# tunnel is connected
docker logs newapi-cloudflared 2>&1 | grep -m1 "Registered tunnel connection"

# public door answers, auth is enforced (expects HTTP 401 with a JSON error)
curl -s -o /dev/null -w '%{http_code}\n' https://api.your-domain.tld/v1/models

# anything else on the hostname is refused
curl -s -o /dev/null -w '%{http_code}\n' https://api.your-domain.tld/api/status   # 502/520, not 200
```

## 7. Rotating the tunnel token (under 2 minutes)

See `docs/RUNBOOK.md` section 4.2. In short: issue a new token in Cloudflare, replace
`TUNNEL_TOKEN` in `/opt/newapi/.env`, then recreate exactly one service:

```bash
cd /opt/newapi && make restart SERVICE=cloudflared
```
