# new-api gateway RUNBOOK

Self-hosted [new-api](https://github.com/QuantumNous/new-api) (image
`calciumion/new-api`) on one Oracle Cloud Always-Free Ampere A1 VM, Ubuntu arm64.

All commands run on the VM as the operator user from `/opt/newapi` unless a line says
otherwise. `make help` lists every target.

> [!CAUTION]
> **NEVER run `tailscale funnel` on this VM.** Funnel publishes the new-api dashboard to
> the public internet. The only allowed commands are
> `sudo tailscale serve --bg http://127.0.0.1:3000` (dashboard) and
> `sudo tailscale serve --bg --https=8443 http://127.0.0.1:8082` (operator console), both
> tailnet only.
> If funnel was ever switched on: `sudo tailscale funnel reset`, then rotate the admin
> password and `make rotate-session-secret`. `make verify` fails while funnel is on.

## 0. Map

```
ADMIN PLANE (tailnet only)
  owner device -> Tailscale -> tailscale serve :443 (host)  -> 127.0.0.1:3000 -> new-api dashboard
  owner device -> Tailscale -> tailscale serve :8443 (host) -> 127.0.0.1:8082 -> ops-proxy (nginx)
                   -> operator console (ops/), /api/ -> new-api, /api/billing/ -> billing :8091

PUBLIC API (no inbound port anywhere)
  client -> https://api.blanceai.com -> Cloudflare edge (Layer-1 WAF)
         -> Cloudflare Tunnel (cloudflared dials out)
         -> edge-proxy :80 (nginx, Layer-2 WAF, /v1/ only)
         -> new-api (172.30.0.10:3000) -> SQLite /opt/newapi/data/one-api.db

PUBLIC WEBSITE (same tunnel)
  browser  -> https://blanceai.com -> Cloudflare edge -> Cloudflare Tunnel
           -> edge-proxy :8080 -> static files from web/ (landing page, customer console,
                                  developer docs /docs/, payment return page /pay/return/)
                               -> allowlisted customer endpoints of new-api
                               -> /api/pay/... and the key guard on /api/token/
                                  -> billing (172.30.0.50:8090) -> SQLite billing-data/billing.db
  provider -> https://blanceai.com/api/pay/webhook/<tripay|duitku|oxapay> -> same path

BILLING -> OUT (from the VM's reserved address)
  billing -> Tripay / Duitku / OxaPay APIs (create, status read-back)
  billing -> new-api 172.30.0.10:3000 (customer check, credit with the service token)
```

Four doors, nothing else:

| Door | Reaches | Protected by |
| --- | --- | --- |
| 1. Public API `https://api.blanceai.com/v1/*` | relay API only | new-api virtual tokens with quota; Cloudflare; edge-proxy rate limits |
| 2. Tailnet `https://newapi-admin.<tailnet>.ts.net` | full admin dashboard | Tailscale identity + ACL; new-api admin login |
| 3. Public website `https://blanceai.com` | landing page, customer console, docs, and only the customer self-service endpoints listed in `compose/edge-proxy/default.conf` (`$web_api_allowed`), including the payment endpoints of the billing service | customer login; endpoint allowlist; key guard; stricter sign-in and order rate limits; CSP |
| 4. Tailnet `https://newapi-admin.<tailnet>.ts.net:8443` | operator console: full admin API plus the billing service's operator endpoints | Tailscale identity + ACL (port 8443); `127.0.0.1` publish plus nginx peer guard; new-api admin login with 2FA |

Door 3 serves the customer console. Settings, channels, user administration,
redemption-code administration, the setup endpoint and every operator endpoint of the
billing service are not on its allowlist: they answer 404 there and stay on doors 2 and 4.

| Path on the VM | What |
| --- | --- |
| `/opt/newapi/.env` | all configuration and secrets (root:newapi 0660), never in git |
| `/opt/newapi/data/` | SQLite database (`one-api.db`, `-wal`, `-shm`) |
| `/opt/newapi/billing-data/` | billing service database (`billing.db`, `-wal`, `-shm`), owned by uid 10001 |
| `/opt/newapi/backup/YYYY-MM-DD/` | daily snapshots (`one-api-*.db.gz`, `billing-*.db.gz`, `.sha256`, `config-*.tar.gz`) |
| `/opt/newapi/logs/edge-proxy/access.json.log` | JSON access log of the public door, 14 days |
| `/opt/newapi/logs/ops-proxy/access.json.log` | JSON access log of the operator console, 90 days |
| `/opt/newapi/logs/new-api/` | new-api's own log files, 14 days |
| `/opt/newapi/logs/backup.log` | output of every backup run |
| `/opt/newapi/LAST_GOOD_TAG`, `PIN_HISTORY` | image rollback target and pin history |
| `/opt/newapi/.rollback/` | kit files from before the last deploy sync |
| `/opt/newapi/rclone/rclone.conf` | credentials of the off-site backup remote |

## 1. Day-0 go-live checklist

Total hands-on time is about one hour. Do the steps in order.

### 1.1 Oracle Cloud console (before touching the VM)

1. **Upgrade the tenancy to Pay As You Go** (section 7 explains why). Billing & Cost
   Management → Upgrade and Manage Payment → Pay As You Go. Always-Free resources stay
   free. Create a budget alert of 1 USD so any accidental paid resource is noticed.
2. **Claim a Reserved Public IP** (free) and attach it, so the egress IP never changes
   across stop/start. Compute → Instances → the instance → Networking → Attached VNICs →
   primary VNIC → IPv4 Addresses → menu of the primary private IP → Edit:
   1. choose **No public IP**, Update (this releases the ephemeral address);
   2. Edit again → **Reserved public IP** → **Create new reserved IP address**, Update.

   A public SSH session drops at this moment; reconnect to the new address. Write the
   address down: it becomes `RESERVED_PUBLIC_IP` in `.env`, and it is the address to
   allow-list at upstream providers that offer IP restrictions.
3. Leave the VCN **Security List** and the instance **iptables** alone. This design opens
   zero inbound public ports: cloudflared and tailscaled only dial out, and egress is
   unrestricted by default in both layers. The stock Oracle iptables rule set (INPUT ends
   in `REJECT`, OUTPUT is `ACCEPT`) is compatible as it is; bootstrap adds no rule.

### 1.2 Put the kit on the VM and bootstrap

The self-hosted runner already has a checkout after the first push to `main` (the deploy
job fails at "Preflight" and prints the exact path). Otherwise clone the repository
anywhere, for example `git clone <repo-url> ~/new-api-infra`.

```bash
sudo bash <checkout>/scripts/bootstrap.sh
```

Bootstrap asks for the Cloudflare tunnel token (section 1.4 creates it; you can also
press Enter and fill it in later) and prints a Tailscale login URL. It is safe to re-run
at any time, and it must be re-run after changes to `systemd/` or `host/`.

Then **log out and back in** so your shell has the `docker` and `newapi` groups.

✅ Expected: "Bootstrap finished", `docker compose version` works without sudo,
`ls -l /opt/newapi/.env` shows `-rw-rw---- root newapi`.

### 1.3 Tailscale

1. Approve the login URL printed by bootstrap. The machine appears as `newapi-admin`.
2. Admin console → DNS: enable **MagicDNS** and **HTTPS Certificates** (needed by
   `tailscale serve`). If bootstrap warned about serve, run now:
   `sudo tailscale serve --bg http://127.0.0.1:3000`, then re-run bootstrap so the
   dashboard URL lands in `.env`.
3. Admin console → Machines → `newapi-admin` → **Disable key expiry** (or tag the node,
   see `host/tailscale-acl.hujson`). An expired node key would cut the admin plane.
4. Admin console → Access controls: merge `host/tailscale-acl.hujson` and remove the
   default allow-all rule.
5. From your own device: `tailscale ssh ubuntu@newapi-admin` must give a shell.

6. Bootstrap also publishes the operator console on port 8443. If it warned, run
   `sudo tailscale serve --bg --https=8443 http://127.0.0.1:8082`.

✅ Expected: `tailscale serve status` shows
`https://newapi-admin.<tailnet>.ts.net (tailnet only)` → `http://127.0.0.1:3000` and
`https://newapi-admin.<tailnet>.ts.net:8443 (tailnet only)` → `http://127.0.0.1:8082`.

### 1.4 Cloudflare Tunnel

Follow `compose/cloudflared/README-cloudflare-setup.md`: create the tunnel, store the
token as `TUNNEL_TOKEN` in `/opt/newapi/.env`, route `api.[your-domain.tld]` →
`http://edge-proxy:80`, apply the zone settings. Also set `PUBLIC_HOSTNAME` in `.env`.

✅ Expected: `grep -c '^TUNNEL_TOKEN=eyJ' /opt/newapi/.env` prints `1`.

### 1.5 First deploy and admin account

```bash
cd /opt/newapi
make init            # checks .env, pulls images
make deploy          # starts the stack, waits for healthy
make verify-local    # checks 1, 2, 7, 9, 11, 12, 14-18
```

Open `https://newapi-admin.<tailnet>.ts.net` from a tailnet device and complete the
setup wizard: create the administrator account with a long unique password. Do this
immediately; until then the instance has no owner.

Record the database file name. new-api's default is `one-api.db`; the backup script does
not hard-code it and snapshots every `*.db` it finds in the data directory:

```bash
docker exec newapi find /data -maxdepth 1 -name '*.db'      # /data/one-api.db
```

✅ Expected: `make verify-local` ends with `VERIFY OK`; the Cloudflare tunnel page shows
the connector as Connected; the dashboard loads over the tailnet.

### 1.6 Channel, test token, pin, backup, verify

1. Add the first upstream channel and a throwaway test token (section 2). Put the token
   into `.env` as `TEST_VIRTUAL_KEY`, a cheap model of that channel as `TEST_MODEL`, and
   the reserved address as `RESERVED_PUBLIC_IP` (`nano /opt/newapi/.env`).
2. Configure the off-site backup remote: `rclone config --config /opt/newapi/rclone/rclone.conf`
   (create the storage remote, then a `crypt` remote on top of it), and set
   `BACKUP_RCLONE_REMOTE` in `.env` to the crypt remote, for example `offsite-crypt:newapi`.
   Use a path that holds nothing but these backups. A plain directory such as
   `/mnt/backup/newapi` also works as a fallback.
3. Pin, converge, back up, verify:

```bash
make pin-tag     # writes "<version>@sha256:<digest>" for all four images into .env
make deploy      # recreates the containers once under the pinned references
make backup
make verify      # all checks
```

✅ Expected: `make verify` prints `VERIFY OK` with zero FAIL lines.

4. Merge to `main` (or re-run the deploy workflow). From now on a push to `main` deploys.

Before commercial traffic: confirm that your agreement with each upstream provider
permits serving their API to your customers in this way. This kit assumes first-party,
paid accounts used within the provider's terms.

### 1.6b Public website and customer console

1. Cloudflare: route the website hostname to `http://edge-proxy:8080`
   (`compose/cloudflared/README-cloudflare-setup.md` section 3b).
2. `WEB_HOSTNAME` in `.env` is the website hostname (default `blanceai.com`). Re-run
   bootstrap once so `SESSION_COOKIE_TRUSTED_URL` contains `https://<WEB_HOSTNAME>`, then
   `make restart SERVICE=new-api`.
3. Edit `web/config.js` in the repository (brand, API base URL, support address) and push
   to `main`. Work through the launch list in section 11.1 first: the rupiah rate in that
   file is a placeholder.
4. In the admin dashboard decide how customers get accounts and credit (section 11.2).
   Online payments stay off until section 12 is done; until then the Billing page says
   "Contact us to buy credit".

✅ Expected: `https://blanceai.com` shows the landing page, `https://blanceai.com/console/`
shows the sign-in page, `https://blanceai.com/docs/` the developer docs, and `make verify`
passes checks 12 and 13.

### 1.6c Operator console and payments

1. Root: enrol two-factor sign-in (section 13.3).
2. Open the operator console (`make ops-url`, section 13) from an owner device.
3. Payments: section 12 in order (service account, provider sandbox, provider live,
   going-live checklist 12.7). Crypto stays off unless section 12.6 says otherwise.

✅ Expected: `make verify` passes checks 6 and 14 to 18.

### 1.7 Close public SSH (last step) and break-glass

Only after `tailscale ssh` has worked for a day:

1. Set a password for the operator (`sudo passwd ubuntu`) and store it in a password
   manager. sshd still refuses passwords; it is for the serial console only.
2. OCI console → Networking → VCN → Security Lists → delete the ingress rule for TCP 22.
   This layer can be reverted with one click from the console.
3. From a **Tailscale SSH session**: `sudo bash /opt/newapi/scripts/close-public-ssh.sh`.
   It refuses to run from a public session, without Tailscale SSH, or without an operator
   password. It removes the single tcp/22 ACCEPT rule from the live chain and from
   `/etc/iptables/rules.v4` (a dated backup stays next to it). It does not use
   `netfilter-persistent save`, which would write Docker's runtime chains into the file.

Break-glass when the tailnet is unreachable:

1. OCI console → the instance → Console connection → **Launch Cloud Shell connection**
   (serial console). Log in with the operator password.
2. `sudo bash /opt/newapi/scripts/close-public-ssh.sh --reopen`
3. Re-add the TCP 22 ingress rule to the Security List. SSH over the reserved IP works again.

## 2. Upstream channels and virtual tokens

Dashboard labels can differ slightly between new-api versions.

### 2.1 Add an upstream channel

1. Dashboard → **Channels** → **Add channel**.
2. Type: the provider (for example *Anthropic Claude*). Name: provider + account, e.g.
   `anthropic-org-main`.
3. Key: an API key created in **our own** provider organization for this gateway only.
4. Models: select only the models you sell. Group: `default`.
5. Save, then press **Test** on the channel row. It must answer.
6. A model that new-api has no built-in price for fails with "price not configured":
   set its price under Settings → Group & Model Pricing.

### 2.2 Create a virtual token with a quota

1. Dashboard → **Tokens** → **Add token**.
2. Name: customer + purpose. **Quota: a number, never "unlimited"**. 500,000 quota units
   equal 1 USD at the default setting (`quota_per_unit`), so 5 USD is `2500000`.
3. Set an expiry date, restrict the model list, and add an IP allow-list when the
   customer has fixed addresses (it works: new-api sees the real client IP).
4. Copy the key (`sk-...`) once and hand it over through a secure channel.
5. For per-customer accounting create one new-api user per customer (Users → Add) with
   its own balance, and create that customer's tokens while logged in as that user. The
   user balance is the overall spend cap; the token quota is the per-key cap.

The customer's base URL is `https://api.[your-domain.tld]/v1` (OpenAI-compatible) or
`https://api.[your-domain.tld]` for Anthropic-style clients (`/v1/messages`).

### 2.3 The verification token

Create a token named `verify-smoke` with quota `250000` (0.50 USD), restricted to the one
model named in `TEST_MODEL`. `make verify` spends about 200 output tokens per run. Top it
up when check 3 or 4 starts failing with a quota error.

## 3. Image pins, upgrades, rollback

Rule: nothing runs on a floating tag after day 0. `.env` holds
`NEW_API_TAG`, `EDGE_PROXY_TAG`, `CLOUDFLARED_TAG`, `BILLING_TAG` as
`<version>@sha256:<digest>`; Docker resolves by digest. A push to `main` never changes image
versions. `ops-proxy` runs the edge-proxy image and follows `EDGE_PROXY_TAG`; `BILLING_TAG` is
the stock `python` image that runs `services/billing`.

A pin key that is new in the kit (like `BILLING_TAG` on its first deploy) has no running
container to read a digest from: `make prepin SERVICE=billing` pulls the tag and writes its
digest, before the merge that needs it (section 12.2). Until the next `make pin-tag`,
`LAST_GOOD_TAG` has no value for the new key; `make rollback` then keeps the current one.

### 3.1 Pin what is running

```bash
make pin-tag     # record digests of the RUNNING containers in .env
make pins        # show .env pins, LAST_GOOD_TAG, running images
```

`LAST_GOOD_TAG` always holds the pins that were in effect before the most recent pin
change. `PIN_HISTORY` is the append-only log of all changes.

### 3.2 Upgrade one image (quiet hours; streams are cut when new-api restarts)

```bash
make upgrade SERVICE=new-api                 # newest "latest"
make upgrade SERVICE=new-api TAG=v1.0.0      # a specific release
make upgrade SERVICE=cloudflared
make upgrade SERVICE=edge-proxy       # also moves ops-proxy (same image)
make upgrade SERVICE=billing          # python image; the billing code itself comes with a push
```

It saves the current pins to `LAST_GOOD_TAG`, takes a backup, pulls, restarts only that
service, pins the new digest, and runs the full verification. new-api gets 120 seconds to
finish running streams before it stops. Read the new-api release notes first.

### 3.3 Roll back an image upgrade

```bash
make rollback    # pins from LAST_GOOD_TAG -> .env, docker compose up -d, make verify
```

If the newer new-api had already migrated the database and the older version
misbehaves, also restore the snapshot taken just before the upgrade:

```bash
ls /opt/newapi/backup/$(date +%F)/
sudo make restore FILE=/opt/newapi/backup/<day>/one-api-<stamp>.db.gz
```

Restoring only the gateway's database erases every credit added after `<stamp>`, while
billing.db still says "Credit added" for those orders and nothing credits them again.
Right after the restore, list them and add each missing credit by hand:

```bash
docker exec newapi-billing python -m billing credit-audit --since <stamp>   # e.g. 20261220T031500+0700
```

Each line marked `MISSING` is an order whose credit is not in the restored gateway: in the
operator console, Customers → the customer → Add credit, the units shown, with the note
`re-credit <order id> after restore`. Lines marked `CHECK BY HAND` were recorded as credited
by an operator; look at the customer's history. Run it again until it reports 0 missing.
Do not restore billing.db here: it is newer than the gateway snapshot and is the record of
what customers paid (12.9).

Older digests than `LAST_GOOD_TAG` are in `PIN_HISTORY`; copy the wanted values into
`.env` with an editor and run `make deploy`.

### 3.4 A deploy from `main` failed

The workflow already restored the previous kit files (`make rollback-config`) and ran
verify again; the job stays red. Then:

1. Read the failed step's log in GitHub Actions.
2. On the VM: `make status`, `make verify`, `make logs`.
3. Fix forward or `git revert <sha> && git push`. Until then `main` differs from what runs.
4. Manual equivalent of the automatic step: `make rollback-config && make verify`.

`rollback-config` never touches image pins, and `rollback` never touches kit files.

## 4. Rotations

### 4.1 SESSION_SECRET

Effect: every dashboard session ends and admins log in again. API virtual tokens,
passwords and quotas are **not** affected.

```bash
make rotate-session-secret
make verify
```

### 4.2 TUNNEL_TOKEN (under 2 minutes; about 10 seconds of public downtime)

1. Cloudflare Zero Trust → Networks → Tunnels → the tunnel → **Refresh token**, copy the
   new token. The old token stops working for new connections; the running connector
   stays up until it restarts. (No button in your dashboard version: Cloudflare's tunnel
   documentation describes the same rotation through the API, "Rotate a tunnel token".)
2. On the VM:

```bash
nano /opt/newapi/.env                           # replace the value of TUNNEL_TOKEN=
cd /opt/newapi && make restart SERVICE=cloudflared    # the ONLY service to recreate
make verify
```

### 4.3 An upstream provider key (no downtime)

1. Provider console: create a new key in the same organization.
2. Dashboard → Channels → edit the channel → paste the new key → Save → **Test**.
3. Send one real request (`make verify` does) and check the usage log.
4. Provider console: revoke the old key. Old backups still contain it, which is why it
   must be revoked rather than just replaced.

### 4.4 Tailscale devices

- **Owner device lost or replaced:** admin console → Machines → remove the device. Add the
  new device to the tailnet and give it the `tag:newapi-owner` tag (or rely on your user
  identity, see `host/tailscale-acl.hujson`).
- **Re-key the VM node:**

```bash
sudo tailscale logout
sudo bash /opt/newapi/scripts/bootstrap.sh     # logs in again, re-publishes the dashboard, updates .env
cd /opt/newapi && make restart SERVICE=new-api && make verify
```

  Remove the old `newapi-admin` entry in the admin console first, so the new node keeps
  the same name. If the name changed anyway, bootstrap has written the new dashboard URL
  to `SESSION_COOKIE_TRUSTED_URL`; the restart above applies it.
- **Dashboard login loops or "request origin is not allowed":** the URL in the browser
  must be one of the origins in `SESSION_COOKIE_TRUSTED_URL` in `.env` (the dashboard, the
  operator console with `:8443`, the website). Fix the value (or set
  `SESSION_COOKIE_SECURE=false` and empty `SESSION_COOKIE_TRUSTED_URL=`), then
  `make restart SERVICE=new-api`.

### 4.5 Billing service token

Every 90 days and on any suspicion: section 12.3.

### 4.6 Payment provider keys

Rotate when a person who saw them leaves, when a backup may have leaked, or on the
provider's request. `.env` is inside every backup, so an old key is revoked, not only replaced.

| Provider | Where | Then |
| --- | --- | --- |
| Tripay | dashboard → Merchant → the merchant → Pengaturan API → renew API key and private key | `TRIPAY_API_KEY`, `TRIPAY_PRIVATE_KEY` in `.env` |
| Duitku | dashboard → My Project → the project → new API key | `DUITKU_API_KEY` |
| OxaPay | dashboard → merchant API keys → create a new one, delete the old one | `OXAPAY_MERCHANT_KEY` |

Then `make restart SERVICE=billing && make verify`, and create one order to see that the
provider accepts the new key. Payments that arrive during the switch are not lost: the
poller asks the provider again within minutes.

## 5. Troubleshooting

### 5.1 Disk full

`make verify` warns from 80 %. Symptoms of a full disk: new-api log lines with
"database or disk is full", failing backups, containers restarting.

```bash
df -h /
sudo du -xh --max-depth=2 /opt/newapi /var/lib/docker 2>/dev/null | sort -h | tail -n 15
docker system df
```

Free space, most likely culprit first:

```bash
docker image prune -af                              # unused images (old versions)
sudo journalctl --vacuum-size=200M
ls /opt/newapi/backup/                              # lower BACKUP_KEEP_DAYS in .env if needed
sudo find /opt/newapi/logs/new-api -name 'oneapi-*.log' -mtime +3 -delete
```

If the database itself is the big item (`ls -lh /opt/newapi/data`), delete old usage logs
in the dashboard (Settings → Operation → log maintenance), then compact in a quiet window:

```bash
cd /opt/newapi && make backup
docker compose --env-file .env -f compose/docker-compose.yml stop new-api
sudo sqlite3 /opt/newapi/data/one-api.db 'VACUUM;'
make up
```

After any disk-full episode check the database and restore if it is not `ok`:

```bash
sudo sqlite3 /opt/newapi/data/one-api.db 'PRAGMA integrity_check;'
```

Container logs cannot fill the disk: every container is capped at 3 × 10 MB
(`/etc/docker/daemon.json` and the compose file).

### 5.2 Something is down

```bash
cd /opt/newapi
make status                       # container state, pins, serve, newest backup, disk
make verify                       # which check fails
make logs SERVICE=new-api         # or edge-proxy, cloudflared
```

| Symptom (public caller sees) | Cause | Fix |
| --- | --- | --- |
| Cloudflare error 1033 / HTTP 530 | cloudflared is not connected | `make logs SERVICE=cloudflared`; invalid token → section 4.2; else `make restart SERVICE=cloudflared` |
| JSON `{"error":{"code":"bad_gateway"}}` (502) or `gateway_timeout` (504) | new-api is down or restarting | `make logs SERVICE=new-api`, `make up` |
| Cloudflare 502/520 page on a path outside `/v1/` | by design: edge-proxy closes such requests | nothing |
| JSON `rate_limit_exceeded` (429) from the edge | one client IP over 20 req/s or 64 concurrent | raise the limits in `compose/edge-proxy/default.conf` via a PR if legitimate |
| HTTP 524 | no bytes for 100 s on a non-streaming call | client should use `stream: true` |
| HTTP 413 JSON `request_too_large` | body over 25 MB | `client_max_body_size` in the edge config |
| 401 `new_api_error` | bad, expired or exhausted virtual token | dashboard → Tokens |

| Symptom (on the VM) | Cause | Fix |
| --- | --- | --- |
| new-api exits right after start | `SESSION_COOKIE_SECURE` / `SESSION_COOKIE_TRUSTED_URL` mismatch, or an empty `SESSION_SECRET` | `./scripts/preflight.sh` names it; fix `.env`, `make up` |
| new-api restarts in a loop | database problem or disk full | section 5.1; if integrity is not `ok` → `sudo make restore FILE=...` |
| "database is locked" in the new-api log under load | SQLite single-writer limit reached | plan the move to PostgreSQL (`SQL_DSN`), an upstream-supported setup |
| edge-proxy unhealthy | broken nginx config was started | `docker logs newapi-edge-proxy`; `make rollback-config` |
| ops-proxy unhealthy, or the operator console does not load | broken `compose/ops-proxy/default.conf`, or `logs/ops-proxy` missing | `docker logs newapi-ops-proxy`; re-run bootstrap; `make rollback-config` |
| billing unhealthy or restarting | invalid payment setting in `.env`, or `billing-data` not owned by uid 10001 | `make billing-logs`; `./scripts/preflight.sh` names it; section 12.11 |
| `make deploy` waits, then fails on billing | billing waits for new-api to be healthy first | fix new-api, then `make up` |
| `make` says permission denied on docker or `.env` | group membership not active | log out and in; re-run bootstrap |
| after a VM reboot | nothing to do | containers (`unless-stopped`), tailscaled, serve and the backup timer start on their own |

A pending kernel update shows as a WARN in `make verify`. Reboot in a quiet window:
`sudo reboot`, then `make verify`.

## 6. Restore onto a fresh VM (target: under 30 minutes)

Needed: this repository, the newest off-site backup folder (`one-api-*.db.gz`,
`billing-*.db.gz`, their `.sha256`, `config-*.tar.gz`), access to the Cloudflare and
Tailscale consoles.

| # | Step | Min |
| --- | --- | --- |
| 1 | OCI: create the A1 instance (Ubuntu 24.04 arm64), attach the **same Reserved Public IP** (section 1.1) | 6 |
| 2 | `git clone <repo-url> ~/new-api-infra && sudo bash ~/new-api-infra/scripts/bootstrap.sh` (press Enter at the token prompt). Tailscale: remove the dead `newapi-admin` machine in the admin console first, then approve the login | 8 |
| 3 | Log out and in. Fetch the backup: `rclone copy <remote>/<day> ~/restore --config <your rclone.conf>` | 3 |
| 4 | Restore the configuration (keeps the old secrets, token and pins): `sudo tar -C /opt/newapi -xzf ~/restore/config-<stamp>.tar.gz && sudo chown root:newapi /opt/newapi/.env && sudo chmod 0660 /opt/newapi/.env`, then `sudo bash ~/new-api-infra/scripts/bootstrap.sh` once more | 3 |
| 5 | `cd /opt/newapi && make init && make deploy` | 4 |
| 6 | `sudo make restore FILE=$HOME/restore/one-api-<stamp>.db.gz`, then the same with `billing-<stamp>.db.gz` from the same folder | 3 |
| 7 | `make backup && make verify` | 3 |
| 8 | Re-register the GitHub Actions runner on the new VM (label `oracle-a1`), re-run bootstrap so the runner user gets its groups | later |

Notes:

- The Cloudflare tunnel needs no change: the same `TUNNEL_TOKEN` connects from the new VM
  and the public hostname keeps working.
- Restore `rclone.conf` from your password manager into `/opt/newapi/rclone/rclone.conf`.
- Data written after the last snapshot is lost (worst case about 24 hours of usage
  records and quota changes). Reconcile against the upstream provider's usage page, and
  payments against the payment provider's dashboard (section 12.8).
- The Tripay whitelist and every provider callback keep working: the reserved IP and the
  website hostname are the same.
- Rehearse this once on a throwaway VM; it is the proof that the repository plus the
  backups are the whole system.

## 7. Oracle Always-Free: idle reclamation and Pay As You Go

- Oracle may reclaim Always-Free compute instances it considers idle. Per Oracle's
  Always Free documentation an instance is idle when, over 7 days, CPU utilisation (95th
  percentile), network utilisation and (on A1 shapes) memory utilisation are all below
  20 %. A lightly used gateway on 4 OCPU / 24 GB meets that definition.
- **Prevention: convert the tenancy to Pay As You Go** (section 1.1, step 1). Paid
  accounts are not subject to idle reclamation, and Always-Free resources remain free.
  Keep the 1 USD budget alert as a guard against accidental paid resources.
- If the VM is reclaimed or lost anyway, this is what breaks:
  - public API: Cloudflare error 1033 for every caller;
  - dashboard and Tailscale SSH: unreachable;
  - backups: stop; data since the last off-site upload is lost if the boot volume is gone;
  - CI: deploy jobs queue forever (the runner is on the VM).
- Recovery: start the instance again if it still exists (everything comes back by
  itself), otherwise section 6.
- Never depend on an ephemeral public IP: the reserved IP survives stop/start and can be
  attached to a replacement VM.

## 8. Incident template

```markdown
# Incident YYYY-MM-DD: <one-line summary>

- Detected: <time, timezone> by <alert / customer / verify>
- Resolved: <time>            Duration: <minutes>
- Impact: <who could not do what; requests failed; money or quota affected>
- Severity: <SEV1 outage | SEV2 degraded | SEV3 minor>

## Timeline (Asia/Jakarta)
- HH:MM <event>
- HH:MM <action taken>

## Evidence
- make verify output:
- make status output:
- edge log excerpt (logs/edge-proxy/access.json.log, by cf_ray / newapi_request_id):
- new-api log excerpt:

## Root cause
<what actually broke, and why it was possible>

## Fix
<what was changed: commit, pin, config, rotation>

## Follow-ups
- [ ] <action> (owner, due date)
- [ ] customer communication sent / not needed
- [ ] credits or quota corrections applied / not needed
```

## 9. Verification matrix (`make verify`)

`scripts/verify.sh` prints PASS / FAIL / WARN per check and exits non-zero on any FAIL.
`make verify-local` runs checks 1, 2, 7, 9, 12, 14 to 18 (and 11 as a warning).

| # | Check | PASS means |
| --- | --- | --- |
| 1 | `127.0.0.1:3000/api/status` | new-api answers with `success: true` |
| 2 | edge-proxy from inside the compose network | `/` → 404 from nginx, `/v1/models` without token → 401 from new-api (not 502), `/.env` → connection closed |
| 3 | `GET https://api.[domain]/v1/models` with `TEST_VIRTUAL_KEY` | 200 and a non-empty model list |
| 4 | streamed chat completion with `TEST_MODEL` | at least 2 distinct `data:` events, clean `[DONE]`, no 30 s stall, events spread over at least `SSE_MIN_SPREAD_MS` (not buffered) |
| 5 | same URL without a token | 401 with a JSON error: tunnel, routing and auth are alive |
| 6 | `tailscale serve status` | routes `:443` → `127.0.0.1:3000` and `:8443` → `127.0.0.1:8082` exist, funnel is off, this node resolves in the tailnet |
| 7 | containers | all five (new-api, edge-proxy, billing, ops-proxy, cloudflared) running and healthy, no restart loop in the last 5 minutes |
| 8 | backups | newest gateway `*.db.gz` younger than 25 h and, once `billing.db` exists, a `billing-*.db.gz` younger than 25 h (WARN while none exists yet); backup timer active |
| 9 | exposure | no container port and none of 80/443/3000/8081/8082/8090/8091/20241 bound to a public interface; iptables INPUT accepts no port besides 22; other wildcard listeners are listed as WARN |
| 10 | reserved IP | current egress IP equals `RESERVED_PUBLIC_IP` (also the address Tripay whitelists) |
| 11 | image pins | all four images are digest-pinned |
| 12 | web door from inside the compose network | landing page, console, `/docs/`, `/pay/return/` and `/api/status` answer 200; `/api/option/`, `/api/channel/`, `/api/user/`, `/api/redemption/`, `/api/setup`, `/v1/models` and the billing operator paths (`/api/billing/...`, `/api/pay/admin/...`) answer 404 |
| 13 | `https://<WEB_HOSTNAME>/` | landing page 200, `/api/status` 200, `/api/option/` 404 from the internet |
| 14 | billing service | `/healthz` on `172.30.0.50:8090` answers; `GET /api/pay/config` through the web door is JSON with `enabled` and `rate`; the API door closes `/api/pay/` |
| 15 | forged webhooks | an unsigned callback to each of `/api/pay/webhook/tripay`, `duitku`, `oxapay` is refused with a status below 500 and is never answered as accepted |
| 16 | key guard | `POST /api/token/` with `unlimited_quota` through the web door is refused with 400 `KEY_CAP_REQUIRED` by the billing service (the request never reaches new-api) |
| 17 | operator door | `127.0.0.1:8082` serves the console with its CSP and `no-store`, `/api/status` and `/api/billing/status` (401 without a session) work behind it, and a container on the bridge gets 403 |
| 18 | rupiah rate | `PAY_IDR_PER_USD` in `.env`, `currency.rate` in `web/config.js` and the rate the running billing service reports are the same number (WARN while it is the 16300 placeholder) |

Check 6 proves the configuration. Whether an owner device can actually open the
dashboard is confirmed by opening it (it also depends on the tailnet ACL).

## 10. Design notes

### Why nginx sits behind the tunnel as well

Cloudflare remains the Layer-1 WAF. `edge-proxy` is the second layer, next to the origin:

- **Path allow-list at the origin.** The API door forwards only `/v1/`; the web door
  forwards only the customer endpoints on its allowlist. The admin API, the setup
  endpoint and new-api's own web UI are unreachable from the internet even if a
  Cloudflare rule is misconfigured.
- **Survives origin-targeted scanning.** Probes that do get through the edge (`/.env`,
  `/wp-login.php`, ...) are closed without a response and never reach the Go process.
- **Rate shaping close to the origin**, keyed on the real client IP, independent of the
  Cloudflare plan: 20 req/s, burst 40, 64 concurrent requests per IP.
- **Streaming and body limits in one reviewed file**: buffering off, 900 s timeouts, 25 MB.
- **An audit log we own**: JSON, 14 days, no query strings, no headers, no bodies.

### Real client IPs

cloudflared passes the visitor address in `CF-Connecting-IP`. `edge-proxy` trusts that
header only from the compose bridge (`172.30.0.0/24`), then overwrites `X-Forwarded-For`
and `X-Real-IP` with it. new-api is started with `TRUSTED_PROXIES=172.30.0.0/24`, its
documented option for honoring forwarded headers, so its usage log, rate limits and
token IP allow-lists use the real address. A client cannot spoof it by sending its own
`X-Forwarded-For`.

To correlate one request: take `X-Oneapi-Request-Id` from the client's response headers
(or `CF-Ray`) and search for it:

```bash
grep '<request-id-or-cf-ray>' /opt/newapi/logs/edge-proxy/access.json.log | jq .
```

`newapi_request_id` in that line is the request id shown in the new-api usage log.

### Firewall layers

| Layer | State | Changed by this kit |
| --- | --- | --- |
| OCI Security List (VCN) | default: ingress tcp/22 only, all egress | no (you delete the tcp/22 rule in 1.7) |
| Instance iptables | Oracle default: INPUT ends in REJECT, OUTPUT ACCEPT, tcp/22 allowed | no (1.7 removes the tcp/22 rule) |
| Docker | adds its own FORWARD/NAT chains at runtime | automatic |
| Tailscale | adds its own `ts-input` chain at runtime | automatic |

`iptables-persistent` is installed and `/etc/iptables/rules.v4` is the permanent rule
file. Never run `netfilter-persistent save` on this host: it would persist Docker's and
Tailscale's runtime chains. A baseline of the original rules is kept in
`/var/backups/newapi-iptables-baseline.rules`.

No swap is configured and `vm.max_map_count` is left at its default: with 24 GB RAM and
a Go binary, SQLite and nginx, neither is needed.

### Permissions model

- `/opt/newapi` is `root:newapi`, mode 2770. The operator and the CI runner user are in
  the groups `newapi` and `docker`. Kit files are synced without "other" permissions.
- `.env` is `root:newapi 0660`. It is not `0600 root` because Docker Compose, `make
  pin-tag` and the CI runner must read (and pin-tag must write) it without sudo. No
  other user can read it. Members of the `docker` group are root-equivalent on any
  Docker host, so this is not a weaker boundary than `0600` would be.
- The only sudo rule added: group `newapi` may run
  `systemctl start newapi-backup.service` (the backup must read root-owned database
  files).
- `billing-data/` is owned by uid 10001 (the billing container's user) with group
  `newapi`, mode 2750. `web/`, `ops/` and `services/` are synced world-readable because
  unprivileged users inside containers read them; none of them holds a secret.
- Secrets live only in `.env` and `rclone/rclone.conf` on the VM. GitHub holds none.

### What CI does on a push to `main`

`sync kit (including web/, ops/, services/) → preflight → backup → pull missing images →
nginx -t (both configs) → compose up --wait → nginx reload (both) → verify`, on the VM, under
concurrency group `production`. A config-only change reloads nginx gracefully and does not
restart new-api. A change under `services/billing` recreates the billing container (its code
hash is a container label); webhooks that arrive in that second get a 502 and are retried
by the provider, and the poller catches anything missed. Pull requests run `lint.yml` on
GitHub-hosted runners (YAML, compose, ports, shell, web and ops scripts, billing compile and
unit tests, both nginx configs) and never touch the VM.

## 11. Public website and customer console

### 11.1 What it is and how to change it

Everything in `web/` is plain HTML, CSS and JavaScript with no build step. A push to
`main` syncs it to `/opt/newapi/web/`, and nginx serves the new files at once (no
restart, no reload).

| To change | Edit |
| --- | --- |
| Brand name, logo, accent colour, light/dark default | `web/config.js` → `brand`, `theme` |
| API base URL shown in code samples | `web/config.js` → `links.apiBaseUrl` |
| Support e-mail, sales / "buy credit" link, status page, legal links | `web/config.js` → `links` |
| Displayed currency and its rate | `web/config.js` → `currency`, and the same rate in `.env` (`PAY_IDR_PER_USD`); see the launch list below |
| Credit packs, minimum and maximum amounts, payment methods | `.env` (`PAY_*`, section 12.1), not `web/config.js` |
| Developer documentation | `web/docs/` (section 14) |
| Default spend cap and the four quick choices when a customer creates a key | `web/config.js` → `console` |
| Hide sign-up links, playground, "forgot password" | `web/config.js` → `features` |
| Online payments on the website ("Add credit") | `web/config.js` → `features.payments`: `"auto"` (default) follows the billing service's `GET /api/pay/config`; `false` always shows "Contact us to buy credit". `currency.rate` must equal `PAY_IDR_PER_USD`, or the site pauses payments |
| Billing note and top-up pack buttons | `web/config.js` → `billing` |
| Hero title, subtitle, FAQ | `web/config.js` → `landing`, or the text in `web/index.html` |
| Any other landing copy or section | `web/index.html` |
| Colours, spacing, type sizes | tokens at the top of `web/assets/css/base.css` |
| Terms and Privacy | `web/terms.html`, `web/privacy.html` (drafts: have them reviewed) |

Pages: `/` landing, `/console/` customer console (overview, API keys, usage, billing,
models and pricing, playground, quickstart, settings), `/docs/` developer documentation,
`/pay/return/` (where payment providers send the customer back), `/terms.html`,
`/privacy.html`.

The typefaces (Schibsted Grotesk and IBM Plex Mono, both under the SIL Open Font License)
are served from `web/assets/fonts/`; the site loads nothing from other hosts. nginx lets
browsers keep font files for a year, so give a replaced font a new file name.

**Launch list for the website.** Do these before the first customer signs up:

1. **Set your rupiah rate.** `currency.rate` in `web/config.js` is how many rupiah the
   site shows for one US dollar of gateway credit, and `PAY_IDR_PER_USD` in `.env` is what
   the billing service charges for it. They must be the same number: preflight blocks a
   deploy with payments on when they differ, check 18 compares them with the running
   service, and the site refuses to start a payment on a mismatch. Both ship as `16300`, a
   placeholder (the market rate was about 18426 on 2026-12-20). The gateway keeps every
   balance, cap and cost in US dollars; the rate changes what is displayed and what new
   credit costs. Changing it later changes every balance, cap and past cost on the site at
   once, without changing what a customer can actually spend. Decide who may change it,
   and tell customers before you do.
2. **Say how credit is bought.** With payments on (section 12) the Billing page offers
   "Add credit" with packs, a free amount and the methods you configured; terms section 3
   states the packs, minimum, methods and the refund policy. With payments off the site
   says "Contact us to buy credit": put your contact channel in `links.salesUrl` (empty = an
   e-mail to `links.supportEmail`).
3. **Sign-up asks for an e-mail address and the sign-in page links "Forgot password".**
   Both need outgoing mail and e-mail verification switched on in the gateway (section
   11.2). Without them the gateway discards the address typed at sign-up and cannot send
   a reset link. Until SMTP is configured, set `features.passwordReset: false`, otherwise
   the link leads to a form that cannot send.
4. **Check the address in the link preview.** `web/index.html` names
   `https://blanceai.com` in its `og:url` and `og:image` tags. Change both if the site
   lives on another hostname.
5. **Have `web/terms.html` and `web/privacy.html` reviewed.** They are drafts.

**Spend caps.** Every key has a cap, enforced on the server: the website's key creation
and editing pass through the billing service's key guard, which refuses a key without a
cap (section 12.10). A customer types the cap in rupiah; the console sends it as the key's
quota. A key created in the admin dashboard with "unlimited quota" bypasses the guard; the
console lists it as "No cap set" and offers "Set cap".

### 11.2 Gateway settings that the console depends on

Set these in the admin dashboard (door 2). Labels can differ slightly between versions.

| Goal | Setting |
| --- | --- |
| Let customers sign up themselves | Settings → System: password registration on. Off = you create accounts under Users, and the console shows "Sign-up is closed" |
| Stop bots on a public sign-up form | Settings → System: enable Cloudflare Turnstile (site key + secret). The console shows the widget automatically |
| Verify the e-mail address given at sign-up, make "Forgot password" work | Settings → System: SMTP, then switch on e-mail verification, and set the server address to `https://<WEB_HOSTNAME>` so reset links open the console. Without e-mail verification the gateway does not store the address a customer types at sign-up, and a forgotten password can only be reset by you under Users |
| Credit a new account receives | Settings → Operation: quota for new users (0 = must top up first) |
| Sell credit with top-up codes | Confirm the payment compliance terms (Settings → payment), then Redemption codes → create codes; customers redeem them under Billing |
| Prices shown on the landing page and in the console | Settings → Group & Model Pricing (a model without a price cannot be called) |
| Bound how far parallel requests can take a balance or a key's cap below zero | Settings → Rate limits: model request rate limit per user (decide the number before launch). The gateway checks the balance and the key's cap only when it admits a request, reserves the input only, and charges the whole request when it ends: every request admitted while anything is left runs to the end. Without a per-user limit, one customer with 20 units left spent 180 in the sandbox with 15 parallel streams; the edge allows 64 requests in flight per address |

Quota arithmetic: 500,000 units = 1 USD. A 10 USD top-up code is `5000000`.

### 11.3 What the public door exposes

- The allowlist is the `map ... $web_api_allowed` block in
  `compose/edge-proxy/default.conf`: one line per `METHOD path`. Adding a line publishes
  an endpoint to the internet; review such a change like code.
- An administrator can sign in at the public console (it is the same user database),
  but every admin endpoint answers 404 there. Still: give the admin account a long
  unique password and a username that is not `root` or `admin`.
- new-api itself limits sign-in, sign-up and top-up attempts to 20 per 20 minutes per
  IP address; nginx adds 20 per minute per IP on the sign-in routes. A customer who hits
  the limit sees "Too many requests" and can retry later.
- The console keeps the short-lived access token in memory only. The refresh cookie is
  HttpOnly, Secure and limited to `/api/user/auth`. Nothing secret is stored in
  `localStorage`.
- Online payment runs through the billing service (section 12), not through the
  gateway's own payment settings: the gateway's EPay, Stripe and similar callbacks stay
  off the allowlist and unconfigured. The public payment paths are `/api/pay/config`,
  `/api/pay/channels`, the customer's own `/api/pay/orders...` and the three provider
  webhooks. Top-up codes stay as the manual way to add credit.

### 11.4 Troubleshooting

| Symptom | Cause | Fix |
| --- | --- | --- |
| Console shows the sign-in page again after every reload | `https://<WEB_HOSTNAME>` missing from `SESSION_COOKIE_TRUSTED_URL` | re-run bootstrap, `make restart SERVICE=new-api` |
| Landing page 403 | website files not world-readable (copied by hand) | let CI or `scripts/deploy-sync.sh` copy them |
| Landing price table says "The price list could not be loaded" or "No models are listed yet" | the gateway requires sign-in for pricing, is down, or no model has a price. The page never carries a copied price list: it reads `GET /api/pricing` each time it opens | admin dashboard → pricing settings; `make status` |
| Every top-up code is refused ("This code is not valid or was already used") | payment compliance not confirmed in the admin dashboard, so the gateway refuses all codes | section 11.2 |
| A console action answers "Something went wrong. Try again." every time | the endpoint is not on the allowlist (the browser's network tab shows a 404 for it) | add it to `$web_api_allowed` deliberately, or do it in the admin dashboard |
| "Forgot password" says a link was sent but nothing arrives | SMTP or e-mail verification is off in the gateway, so no address is stored | launch list item 3 in section 11.1 |
| Amounts look 16,300 times too large or too small | `currency.rate` in `web/config.js` is wrong or was removed | launch list item 1 in section 11.1 |
| "Add credit" is missing, the page says "Contact us to buy credit" | payments are off or the billing service does not answer | section 12.11 |
| `/pay/return/` shows the console's sign-in page | the session was lost on the way back from the provider (rare) | the customer signs in; the order is shown and its state is correct either way |

## 12. Payments: the billing service

### 12.1 How it works

Customers buy credit on the website's Billing page ("Add credit"). The billing service
(`services/billing`, container `newapi-billing`) does the money work; the gateway only
receives the final credit.

```
customer  -> Billing page: pack or amount, method -> POST /api/pay/orders
billing   -> order TU-YYYYMMDD-XXXXXX saved FIRST, then the provider is asked for a payment page
customer  -> pays on the provider's page -> back to https://<WEB_HOSTNAME>/pay/return/
provider  -> POST https://<WEB_HOSTNAME>/api/pay/webhook/<tripay|duitku|oxapay>
billing   -> checks the signature, then asks the provider for the payment's real status
          -> only when status = paid, order id and amount all match: "paid"
          -> one credit worker adds the credit with the service account's token
             (POST /api/user/manage add_quota) -> "credited"
poller    -> every 60 s: open orders older than 2 minutes are asked at the provider;
             expired and cancelled orders keep being asked for 24 hours (a late payment
             is still credited)
```

Rules that matter to an operator:

- **Nothing is credited from the customer's browser or from a callback alone.** The
  provider's own status answer decides.
- **Each order is credited at most once.** When a credit call ends without a clear answer
  (timeout, gateway error), the service looks for the credit in the gateway's log. Found:
  "credited". Not found: "Needs review" (`needs_review`), and a person decides
  (section 12.8). It never retries such a credit by itself.
- **Credit is fixed when the order is created**: `units = ceil(rupiah x 500000 / rate)`,
  stored with the order. Changing the rate later does not change open orders.
- **The customer pays exactly the amount chosen.** Provider fees are the owner's cost.
- Order states in the operator console: Waiting for payment (`created`, `pending`), Paid,
  Adding credit (`crediting`), Credit added (`credited`), Expired, Cancelled, Failed,
  Needs review (`needs_review`; the customer sees "Being checked"), Reversed. Every change is written to the order's event
  trail with time, actor and note.

Where things live:

| What | Where |
| --- | --- |
| Orders, their event trail, provider references, the e-mail and phone a customer gave for payments | `/opt/newapi/billing-data/billing.db` (+ `-wal`, `-shm`), owned by uid 10001, in every backup |
| Settings and provider keys | `/opt/newapi/.env` (`PAY_*`, `TRIPAY_*`, `DUITKU_*`, `CRYPTO_*`, `OXAPAY_*`, `BILLING_*`), documented in `.env.example` |
| Log | `make billing-logs` (JSON lines; tokens, keys, signatures, e-mail addresses and phone numbers are never logged in full) |
| Public endpoints | `/api/pay/config`, `/api/pay/channels`, `/api/pay/orders...`, `/api/pay/webhook/<provider>` and the key guard on `/api/token/`, all through the web door (`compose/edge-proxy/default.conf`) |
| Operator endpoints | `/api/billing/...` on port 8091, reachable only through the operator console (section 13) |

The billing database holds personal data (e-mail addresses, phone numbers). The privacy
page names Tripay, Duitku and OxaPay as processors. Backups contain it; keep the off-site
remote encrypted (`crypt`, section 1.6).

Limits, all in `.env` (restart billing after a change):

| Setting | Default | Meaning |
| --- | --- | --- |
| `PAY_PACKS_IDR` | 50000,100000,250000,500000 | pack buttons |
| `PAY_MIN_IDR` / `PAY_MAX_IDR` | 20000 / 5000000 | free amount per order |
| `PAY_DAILY_MAX_IDR` | 10000000 | most one customer may pay per day |
| `PAY_MAX_OPEN_ORDERS` | 3 | unpaid orders per customer at once |
| `PAY_ORDER_TTL_MIN` | 60 | minutes an order can be paid |
| `CRYPTO_MIN_IDR` | 50000 | smallest crypto order |

nginx adds a limit of 10 new or cancelled orders per minute per address (burst 10).

### 12.2 First deploy of the billing service and the operator console

This change adds two containers, a fourth pinned image and two server-only directories.
CI runs `make verify` in full scope and rolls back on any failure, so prepare the VM
**before** merging:

```bash
# 1. Server-only directories (bootstrap creates them too, but CI does not run bootstrap)
sudo install -d -o 10001 -g newapi -m 2750 /opt/newapi/billing-data
sudo install -d -o root -g newapi -m 0750 /opt/newapi/logs/ops-proxy

# 2. Pin the billing image by digest (verify check 11 fails on a floating tag)
docker pull python:3.12-alpine
docker image inspect -f '{{index .RepoDigests 0}}' python:3.12-alpine    # python@sha256:<digest>
echo 'BILLING_TAG=3.12-alpine@sha256:<digest>' >> /opt/newapi/.env       # paste the digest

# 3. The operator console's tailnet port (check 6 looks for it)
sudo tailscale serve --bg --https=8443 http://127.0.0.1:8082
```

4. Tailscale admin console → Access controls: add `tag:newapi-server:8443` to the owner
   rule (`host/tailscale-acl.hujson`).
5. Merge. CI deploys and verifies. Payments stay off (`PAY_PROVIDER=none`), so the site
   keeps saying "Contact us to buy credit".
6. Then, on the VM:

```bash
sudo bash /opt/newapi/scripts/bootstrap.sh   # adds the new .env keys, logrotate rule, trusted origin :8443
make restart SERVICE=new-api                 # applies the new SESSION_COOKIE_TRUSTED_URL
make pin-tag                                 # records all four pins and LAST_GOOD_TAG
make backup && make verify
```

✅ Expected: `make verify` passes checks 14 to 18; `make ops-url` prints the operator
console address.

On later servers, `make prepin SERVICE=billing` does step 2 in one command.

### 12.3 The billing service account and its token

The service adds credit through the gateway with its own administrator account (role 10)
and an access token limited to `user:write` and `log:read`. Never use root's token: a
leaked root token is the whole gateway.

**Create (once, about 10 minutes):** operator console → Settings and health → Billing
service account. It walks you through four steps:

1. Create the account. The console generates a random password and shows it once.
2. Open a private browser window, go to the operator console and sign in as that account.
3. There: Settings and health → Create service token. Copy the two lines it shows.
4. Paste them into `/opt/newapi/.env` (`BILLING_GATEWAY_TOKEN=`, `BILLING_SERVICE_USERNAME=`),
   then `make restart SERVICE=billing`. Sign out of the private window. Delete the password
   from wherever you pasted it: nobody needs it again, and it must never be stored on the
   server (with it, the account could also disable and delete customers).

Check: Settings and health → Health → the credit account is named and the check is green
(`GET /api/billing/status` asks the gateway who the token belongs to).

**Rotate every 90 days** (put it in a calendar), and at once on any suspicion:

1. Built-in dashboard (door 2) as root → Users → the service account → set a new random
   password.
2. Steps 2 to 4 above with that password. Then, still signed in as the service account,
   delete the old token in the same list (it shows the last characters and the last use).
3. `make verify`. Throw the password away again.

The token is in every backup taken while it was valid, which is why an old token is
deleted, not only replaced.

**Revoke at once (token leaked, server compromised):** built-in dashboard as root → Users →
the service account → Disable. Every token of the account stops working immediately.
Payments keep being accepted: paid orders wait as "Paid" and are credited once a new token
works (re-enable the account, set a new password, create a new token as above).

### 12.4 Tripay: sandbox first, then live

Tripay lets the customer pick the channel on our page (QRIS, virtual accounts, e-wallets).

1. Register at tripay.co.id (personal or company account). While Tripay reviews the
   account, its **sandbox** merchant can already be used.
2. Tripay dashboard → Sandbox → Merchant:
   - Callback URL: `https://<WEB_HOSTNAME>/api/pay/webhook/tripay` (the apex name exactly as
     in `.env`, never `www.`);
   - Whitelist IP: the VM's `RESERVED_PUBLIC_IP` (the service calls Tripay over IPv4 only);
   - copy the merchant code, API key and private key;
   - Channel Pembayaran: switch on the channels you sell, matching `TRIPAY_CHANNELS`. Never
     card or pay-later channels: they can be charged back after the credit was spent.
3. `/opt/newapi/.env`: `PAY_PROVIDER=tripay`, `TRIPAY_MODE=sandbox`, `TRIPAY_MERCHANT_CODE`,
   `TRIPAY_API_KEY`, `TRIPAY_PRIVATE_KEY`. Then `make restart SERVICE=billing && make verify`.
4. Test with a throwaway customer account: Add credit → Rp 50.000 → QRIS → you land on
   Tripay's page. In the Tripay sandbox dashboard open the transaction → Ubah Status
   Pembayaran → PAID, tick Kirimkan Callback. Within a minute the order shows "Credit
   added" and the customer's statement shows the credit. Also let one order expire and
   cancel one.
5. Production merchant (Merchant → add): website URL `https://<WEB_HOSTNAME>`, the same
   callback URL, the same whitelist IP, a description of what is sold. Tripay checks that
   the site shows prices in rupiah, terms and contact details, and refuses crypto products:
   keep `CRYPTO_ENABLED=false` while Tripay reviews. **Changing the callback URL later takes
   the merchant offline until Tripay reviews it again.**
6. After approval: production keys, `TRIPAY_MODE=production`, restart billing, then one
   real payment of the smallest amount (section 12.7).

> [!WARNING]
> **A provider in sandbox mode on the live site adds real credit for test money.** Anyone
> who can create an order while you test could have it marked paid (Duitku even has a
> public demo page for this). Keep the sandbox window short, test with your own throwaway
> account, then switch to production or back to `PAY_PROVIDER=none`. Afterwards review
> every order of the window in the operator console (Payments) and reverse any you did
> not make. `make deploy` and `make up` print a warning while a provider is in sandbox mode.

### 12.5 Duitku POP: sandbox first, then live

With Duitku POP the customer picks the channel on Duitku's page; our page shows none.

1. Register at dashboard.duitku.com. My Project → Add Project, in sandbox. Copy the
   merchant code and the API key.
2. Nothing to register for callbacks: the service sends
   `https://<WEB_HOSTNAME>/api/pay/webhook/duitku` and the return page
   `https://<WEB_HOSTNAME>/pay/return/` with every invoice.
3. `/opt/newapi/.env`: `PAY_PROVIDER=duitku`, `DUITKU_MODE=sandbox`, `DUITKU_MERCHANT_CODE`,
   `DUITKU_API_KEY`, `DUITKU_SIGNATURE_VERSION=1`. Then `make restart SERVICE=billing && make verify`.
4. Test: create an order, choose a virtual account on Duitku's page, then mark it paid with
   Duitku's sandbox demo payment page (linked from Duitku's documentation). The warning in
   12.4 applies here more than anywhere.
5. Duitku shows every channel that is active on the project. Ask Duitku support to
   activate only QRIS, virtual accounts and e-wallets: no credit card, no pay-later.
6. Production: Duitku verifies the account first (KTP, NPWP and bank account in the same
   name, the live website). Then create a production project, swap
   `DUITKU_MERCHANT_CODE` and `DUITKU_API_KEY`, set `DUITKU_MODE=production`, restart
   billing, one real payment of the smallest amount.
7. `DUITKU_SIGNATURE_VERSION=2` is Duitku's newer signature. Switch to it only after a
   sandbox payment has passed with it.

Mixing a sandbox key with production mode (or the reverse) makes every order fail with a
signature error at Duitku.

### 12.6 Crypto (OxaPay): off by default

> [!IMPORTANT]
> Bank Indonesia has said since 2018 that virtual currency may not be used as a means of
> payment in Indonesia, and OJK repeated in November 2026 that crypto-assets are not a
> means of payment. Indonesian payment providers may not process crypto, and Tripay lists
> crypto among prohibited products. This is not legal advice: switch crypto on only after
> your own lawyer has looked at how you sell, to whom, and what you record.

What the build does when it is on: visitors whose Cloudflare country is in
`CRYPTO_BLOCK_COUNTRIES` (default `ID`) are not offered crypto; everyone else reads a notice
and ticks a declaration before being sent to OxaPay. Invoices are priced in rupiah, USDT and
USDC only, from `CRYPTO_MIN_IDR`. A payment within 1 % below the invoice is credited in full;
a larger shortfall or an overpayment goes to "Needs review" for you to decide (12.8).

Setup:

1. OxaPay account. Merchant API key for this website only. Accepted coins: USDT and USDC.
   Two-factor sign-in on. Never put a payout key, wallet key or seed phrase on the server.
2. Optional: ask OxaPay support for its callback addresses and narrow the Cloudflare skip
   rule to them (the signature and the status read-back are the real checks).
3. `/opt/newapi/.env`: `CRYPTO_ENABLED=true`, `OXAPAY_MODE=sandbox`, `OXAPAY_MERCHANT_KEY`.
   Restart billing. Create a sandbox invoice, pay it, let one expire, underpay one if the
   sandbox allows it; check each order's state and event trail.
4. `OXAPAY_MODE=production`, restart billing, one real payment of the minimum.

Money received sits in your OxaPay balance until you withdraw it by hand to a wallet you
control; treat it as money in transit. There are no crypto refunds by default; a refund, if
you ever grant one, is a manual action in the OxaPay dashboard.

Switching off: `CRYPTO_ENABLED=false`, restart billing. Open crypto orders are still checked
and credited if paid.

### 12.7 Going-live checklist for payments

1. Rate decided (decision on margin, reviewed monthly): `PAY_IDR_PER_USD` in `.env` and
   `currency.rate` in `web/config.js` are the same number. 16300 is a placeholder; the
   market rate was about 18426 on 2026-12-20. Change both, push, `make restart SERVICE=billing`;
   check 18 passes.
2. Packs and limits reviewed (12.1).
3. Billing service account and token in place (12.3); Settings and health is green.
4. Provider approved, production mode and production keys in `.env`; Tripay's whitelist
   holds `RESERVED_PUBLIC_IP` and check 10 passes.
5. Callback URL registered exactly as in 12.4 (Tripay); Cloudflare skip rule for
   `/api/pay/webhook/` in place (`compose/cloudflared/README-cloudflare-setup.md` 4b).
6. `BILLING_TEST_BASE_URLS` empty; no provider in sandbox mode (`make up` prints no warning).
7. Terms (section 3: packs, minimum, methods, no cash refunds, mistakes settled as credit)
   and privacy page (processors) reviewed by a person.
8. Root has two-factor sign-in (13.3).
9. One real payment of the smallest amount per method family (QRIS, a virtual account, an
   e-wallet; crypto if on): the order shows "Credit added", the customer's statement shows
   the credit, the provider's dashboard shows the payment.
10. `make backup && make verify`: no FAIL.
11. Calendar: token rotation in 90 days; rate review monthly; reconciliation weekly (12.8).

### 12.8 Reconciling, and orders that need review

Weekly, and after any incident: compare the provider dashboard's paid transactions of the
period with the operator console's Payments page (filter "Credit added"). Every paid
transaction must have an order with "Credit added", and the reverse.

Daily: Payments → filter "Needs review", and "Paid" older than a few minutes. Overview
shows the count.

On the VM the same lists are available without a browser:

```bash
docker exec newapi-billing python -m billing list-orders --status needs_review,paid
docker exec newapi-billing python -m billing credit-check TU-20261220-XXXXXX   # order, trail, matching gateway log rows
```

| Why an order needs review (its trail says) | What to do |
| --- | --- |
| The credit call got no clear answer and no matching row was found in the gateway's log, read three times over about a minute | Look at the customer's balance and the trail (`credit-check` lists any matching gateway rows). Credit is there: Decide → Record as credited, with a note. Credit is not there: Decide → Add the credit |
| Paid amount differs from the order (crypto shortfall over 1 %, overpayment, any amount mismatch) | Credit the order as it is (Decide → Add the credit), or close it (Decide → Cancel the order) and settle the difference as credit with a top-up code, with a note either way |
| The customer account no longer exists | Decide → Cancel the order, with a note; return the money by hand outside the system |

Decide → Cancel the order makes the order "Closed": final. The service stops asking the
provider about it, and a payment the provider reports for it later adds no credit; it raises
an alert on the order instead, for you to settle. This differs from a customer's own cancel,
which stays payable (a late payment is credited). A closed order can still be decided again
(Add the credit, or Record as credited) when you change your mind.
| The provider reports a refund or chargeback after the credit | Reverse the credit (12.9) |

"Paid" that does not move to "Credit added": the gateway refused the service's token
(revoked, account disabled). Fix the token (12.3); the worker retries on its own with
growing pauses.

"Waiting for payment" although the customer paid: Payments → the order → Ask the provider again. If the
provider says paid, the order is credited. If callbacks never arrive, check Cloudflare →
Security → Events for blocked `/api/pay/webhook/` requests.

Every operator action needs a note and is written to the order's trail.

### 12.9 Reversals, refunds and restores

- Policy (terms, section 3): no cash refunds as a rule; mistakes are settled as credit.
- **Reverse credit:** Payments → the order ("Credit added") → Take back credit. The console reads the
  customer's current balance and subtracts at most that, never more (the gateway would
  allow a negative balance). The order becomes "Reversed", also when only part of its credit
  was taken back; the rest can be taken back later on the same order, up to the order's
  credit in total. A take-back clears a refund alert on the order. Any other alert is
  cleared with Clear alert and a note, once it is handled.
- **A cash refund you decide to make:** reverse the credit first, then transfer the money by
  hand (Tripay and Duitku have no refund function for these methods); write the transfer
  reference in the note.
- **Restore:** `billing-*.db.gz` and `one-api-*.db.gz` of the same backup run belong together
  (`sudo make restore FILE=...` for each). The backup takes the gateway snapshot first and
  billing.db right after it, so billing.db may hold a credit or two that the gateway snapshot
  lacks, never the reverse. After any restore of the gateway's database, with or without
  billing.db, run `docker exec newapi-billing python -m billing credit-audit --since <stamp>`
  and add every credit it reports `MISSING` by hand (3.3). After restoring an older billing.db,
  payments made since then are missing from it: run the weekly reconciliation (12.8) for that
  period and credit what is missing by hand with a note.

### 12.10 The key guard (every key has a spend cap)

On the website, `POST /api/token/` (create a key) and `PUT /api/token/` (edit a key) go
through the billing service first. It refuses a key without a cap (`unlimited_quota`, or a
missing, zero on create, or negative `remain_quota`) with "Every key needs a spend cap.",
a group other than the default one, a field given twice, and another spelling of a field
(`Unlimited_Quota`: the gateway reads names without regard to case). What it passes on is the
checked fields, written out again, never the customer's own bytes.
Listing, deleting, revealing a key and switching it on or off (`PUT /api/token/?status_only=true`)
go to the gateway directly. nginx chooses by method and the exact query string
(`$token_upstream` in `compose/edge-proxy/default.conf`); check 16 proves it on every verify.

While billing is down, customers cannot create or edit keys (the site says the service is
restarting); existing keys and all API traffic keep working.

Keys made in the built-in dashboard (door 2) do not pass the guard. Do not create keys
without a cap there either.

### 12.11 Troubleshooting

| Symptom | Cause | Fix |
| --- | --- | --- |
| Billing page shows "Contact us to buy credit" | payments off (`PAY_PROVIDER=none`, crypto off), or `/api/pay/config` failing | `make billing-logs`; check 14 |
| "Add credit" refused with a message about prices changing | `PAY_IDR_PER_USD` differs from `web/config.js` or the running service has an old value | check 18 names which; fix, push, `make restart SERVICE=billing` |
| `newapi-billing` restarts or is unhealthy | a setting in `.env` is invalid; the service refuses to start | `make billing-logs` (first line names the setting); `./scripts/preflight.sh` |
| Order stays "Waiting for payment" after the customer paid | callback blocked (Cloudflare challenge, wrong callback URL), provider retries used up | Payments → Ask the provider again; Cloudflare Security events; README 4b skip rule |
| Every Tripay order fails at once | Tripay refuses the VM's address (whitelist) or the keys are for the other mode | `make billing-logs`; whitelist `RESERVED_PUBLIC_IP`; check 10 |
| Every Duitku order fails with a signature error | sandbox key in production mode (or the reverse), or the wrong `DUITKU_SIGNATURE_VERSION` | match keys and mode; version 1 |
| Orders stay "Paid" | the service account's token is refused | 12.3 |
| Customer: "Every key needs a spend cap." | the key guard, as designed | the customer sets a cap |
| Customer cannot create keys, the site says the service is restarting | billing is down | `make status`, `make billing-logs` |
| Check 15 says a forged callback was ACCEPTED | dangerous: a test switch is on or the service is misconfigured | set `PAY_PROVIDER=none` and `CRYPTO_ENABLED=false`, `make restart SERVICE=billing`, then investigate |
| "Too many requests" while adding credit | more than 10 order requests a minute from one address (edge), or more than 10 payments started by one customer in 10 minutes (billing) | wait a few minutes |

## 13. Operator console

### 13.1 What it is and where

A small console for the daily business: money in, customers, payments, providers, prices,
top-up codes, usage, health. It is the files in `ops/`, served by its own nginx container
`ops-proxy`, on the tailnet only:

```
owner device -> Tailscale -> tailscale serve --https=8443 (host) -> 127.0.0.1:8082
  -> ops-proxy -> /            the console (ops/)
               -> /assets/, /shared/, /config.js   shared files of the website (read-only)
               -> /api/billing/ billing service, operator endpoints (172.30.0.50:8091)
               -> /api/         the gateway's full API (172.30.0.10:3000)
```

Address: `https://<TAILSCALE_HOSTNAME>.<tailnet>.ts.net:8443/` (`make ops-url` prints it).
The built-in dashboard stays at `https://<TAILSCALE_HOSTNAME>.<tailnet>.ts.net/` as the
fallback for everything the console does not do.

### 13.2 Who can open it

- Tailscale ACL: owner devices (`tag:newapi-owner`) may reach port 8443 of the server
  (`host/tailscale-acl.hujson`).
- Sign-in: root (role 100) or an administrator (role 10); a customer account is refused.
  The sign-in asks for the second factor when the account has one, and shows the
  Turnstile check when Turnstile is on in the gateway.
- `SESSION_COOKIE_TRUSTED_URL` must contain `https://<node>.<tailnet>.ts.net:8443`;
  bootstrap writes it. Without it every sign-in ends after 15 minutes ("request origin is
  not allowed").
- The console and the built-in dashboard are on the same host name, so the browser shares
  their session cookie: signing in on one can sign the other out. Use one at a time.

### 13.3 Two-factor sign-in for root (before launch)

Built-in dashboard → personal settings → two-factor authentication → enable, scan the code
with an authenticator app, store the recovery codes in your password manager. With it:

- a stolen root password cannot finish a sign-in, not even through the public website
  (its second step is not on the public allowlist);
- the console can show a stored provider key when you need it (without 2FA provider keys
  are write-only: "Replace key").

### 13.4 What it can and cannot do

| Can | Cannot (use the built-in dashboard, or by design not at all) |
| --- | --- |
| Overview of money in, credit added, payments needing review, new customers, requests and spend, disabled providers | list, pause or delete a customer's keys (no such admin endpoint: disable the account instead) |
| Payments: filter, event trail, ask the provider again, decide, take back credit | delete customers (disable only) |
| Customers: find, balance in rupiah, usage, payments, add or subtract credit with a note, disable or enable (asks for your password) | change the display currency (stays USD), `QuotaPerUnit`, password sign-in or sign-up switches |
| Providers: add (created switched off), test, edit, switch on or off, fetch models, delete one with typed confirmation | "update all balances", "delete all disabled channels", bulk deletes of any kind |
| Models and prices: rupiah per 1M tokens, one model at a time | SMTP, Turnstile keys, groups, and every other setting: "Everything else" on Settings and health links to the dashboard |
| Top-up codes: create (shown once, CSV), disable, delete one | |
| Settings and health: billing and gateway status, a few switches, the billing service account (12.3) | |

Money and destructive actions always ask for confirmation and name the target.

The note you type when you add or subtract credit by hand is shown in the review step and
the result, but the gateway does not store it (its log keeps only the amount and who made
the change). Keep your own record of why. Notes on payment decisions and reversals are
kept: they are in the order's event trail in the billing service.

### 13.5 How the door is protected, and the checks

- `ops-proxy` publishes `127.0.0.1:8082` only; nothing outside the VM can connect to it,
  and `tailscale serve` is the only thing on the VM that forwards to it.
- Peer guard (`compose/ops-proxy/default.conf`): a request is served only when the TCP peer
  is the bridge gateway `172.30.0.1` (what a host connection through the published port
  looks like) or loopback. Every other peer gets 403, so cloudflared or any other
  container cannot use the full admin API even if a tunnel route pointed here by mistake.
- The gateway records the device's tailnet address for sign-ins and audit rows (nginx
  passes the address `tailscale serve` sets; the gateway trusts the bridge).
- `make verify` check 17: the console answers on `127.0.0.1:8082` with its own security
  headers, `/api/` and `/api/billing/` work behind it, and a container on the bridge gets
  403. Check 6: the `:8443` mapping exists and funnel is off.
- If check 17 reports 403 from the host: Docker on this host delivers published-port
  traffic from another address. `tail -n 3 /opt/newapi/logs/ops-proxy/access.json.log | jq .peer_ip`
  shows it; put that address into the `map $realip_remote_addr` block, push, deploy.

### 13.6 Logs and limits

- Access log: `/opt/newapi/logs/ops-proxy/access.json.log` (JSON, path only, 90 days),
  with the device's tailnet address in `client_ip`.
- nginx allows 30 requests per second per device (burst 200).
- The gateway limits sign-ins, session refreshes and every password confirmation to 20 per
  20 minutes per address in production. Disabling ten customers in a row costs ten
  confirmations: space bulk work out.

## 14. Developer documentation

Pages: `https://<WEB_HOSTNAME>/docs/` (introduction, quickstart, authentication and keys,
models and pricing, chat completions, messages, responses, embeddings, streaming, errors,
limits, SDKs, billing and credit, changelog, support), plus `/llms.txt` (copy of
`web/docs/llms.txt`, written by `node web/docs/make-search-index.js`) for tools.
Plain files in `web/docs/<page>/index.html`; a push to `main` publishes them like the rest of
`web/`. The price table on "Models and pricing" reads `GET /api/pricing` live, in rupiah.

When you change a page:

1. Edit the HTML. No inline scripts or styles (CI rejects them); a code sample that shows
   an HTML attribute is built by `web/assets/js/docs.js`.
2. Rebuild the search index and commit it with the page:
   `node web/docs/make-search-index.js` (Node 18 or later, no packages).
3. Date every model or price change on the changelog page.

Check 12 fetches `/docs/` on every verify.
