# new-api gateway RUNBOOK

Self-hosted [new-api](https://github.com/QuantumNous/new-api) (image
`calciumion/new-api`) on one Oracle Cloud Always-Free Ampere A1 VM, Ubuntu arm64.

All commands run on the VM as the operator user from `/opt/newapi` unless a line says
otherwise. `make help` lists every target.

> [!CAUTION]
> **NEVER run `tailscale funnel` on this VM.** Funnel publishes the new-api dashboard to
> the public internet. The only allowed command is
> `sudo tailscale serve --bg http://127.0.0.1:3000` (tailnet only).
> If funnel was ever switched on: `sudo tailscale funnel reset`, then rotate the admin
> password and `make rotate-session-secret`. `make verify` fails while funnel is on.

## 0. Map

```
ADMIN PLANE (tailnet only)
  owner device -> Tailscale -> tailscale serve (host, HTTPS) -> 127.0.0.1:3000 -> new-api dashboard

PUBLIC API (no inbound port anywhere)
  client -> https://api.blanceai.com -> Cloudflare edge (Layer-1 WAF)
         -> Cloudflare Tunnel (cloudflared dials out)
         -> edge-proxy :80 (nginx, Layer-2 WAF, /v1/ only)
         -> new-api (172.30.0.10:3000) -> SQLite /opt/newapi/data/one-api.db

PUBLIC WEBSITE (same tunnel)
  browser -> https://blanceai.com -> Cloudflare edge -> Cloudflare Tunnel
          -> edge-proxy :8080 -> static files from web/ (landing page, customer console)
                              -> allowlisted customer endpoints of new-api
```

Three doors, nothing else:

| Door | Reaches | Protected by |
| --- | --- | --- |
| 1. Public API `https://api.blanceai.com/v1/*` | relay API only | new-api virtual tokens with quota; Cloudflare; edge-proxy rate limits |
| 2. Tailnet `https://newapi-admin.<tailnet>.ts.net` | full admin dashboard | Tailscale identity + ACL; new-api admin login |
| 3. Public website `https://blanceai.com` | landing page, customer console, and only the customer self-service endpoints listed in `compose/edge-proxy/default.conf` (`$web_api_allowed`) | customer login; endpoint allowlist; stricter sign-in rate limit; CSP |

Door 3 was added for the customer console. Settings, channels, user administration,
redemption-code administration and the setup endpoint are not on its allowlist: they
answer 404 there and stay on door 2.

| Path on the VM | What |
| --- | --- |
| `/opt/newapi/.env` | all configuration and secrets (root:newapi 0660), never in git |
| `/opt/newapi/data/` | SQLite database (`one-api.db`, `-wal`, `-shm`) |
| `/opt/newapi/backup/YYYY-MM-DD/` | daily snapshots (`*.db.gz`, `.sha256`, `config-*.tar.gz`) |
| `/opt/newapi/logs/edge-proxy/access.json.log` | JSON access log of the public door, 14 days |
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

✅ Expected: `tailscale serve status` shows
`https://newapi-admin.<tailnet>.ts.net (tailnet only)` → `http://127.0.0.1:3000`.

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
make verify-local    # checks 1, 2, 7, 9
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
make pin-tag     # writes "<version>@sha256:<digest>" for all three images into .env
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

✅ Expected: `https://blanceai.com` shows the landing page, `https://blanceai.com/console/`
shows the sign-in page, and `make verify` passes checks 12 and 13.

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
`NEW_API_TAG`, `EDGE_PROXY_TAG`, `CLOUDFLARED_TAG` as `<version>@sha256:<digest>`; Docker
resolves by digest. A push to `main` never changes image versions.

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
make upgrade SERVICE=edge-proxy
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
  must equal `SESSION_COOKIE_TRUSTED_URL` in `.env`. Fix the value (or set
  `SESSION_COOKIE_SECURE=false` and empty `SESSION_COOKIE_TRUSTED_URL=`), then
  `make restart SERVICE=new-api`.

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
| `make` says permission denied on docker or `.env` | group membership not active | log out and in; re-run bootstrap |
| after a VM reboot | nothing to do | containers (`unless-stopped`), tailscaled, serve and the backup timer start on their own |

A pending kernel update shows as a WARN in `make verify`. Reboot in a quiet window:
`sudo reboot`, then `make verify`.

## 6. Restore onto a fresh VM (target: under 30 minutes)

Needed: this repository, the newest off-site backup folder (`one-api-*.db.gz`, its
`.sha256`, `config-*.tar.gz`), access to the Cloudflare and Tailscale consoles.

| # | Step | Min |
| --- | --- | --- |
| 1 | OCI: create the A1 instance (Ubuntu 24.04 arm64), attach the **same Reserved Public IP** (section 1.1) | 6 |
| 2 | `git clone <repo-url> ~/new-api-infra && sudo bash ~/new-api-infra/scripts/bootstrap.sh` (press Enter at the token prompt). Tailscale: remove the dead `newapi-admin` machine in the admin console first, then approve the login | 8 |
| 3 | Log out and in. Fetch the backup: `rclone copy <remote>/<day> ~/restore --config <your rclone.conf>` | 3 |
| 4 | Restore the configuration (keeps the old secrets, token and pins): `sudo tar -C /opt/newapi -xzf ~/restore/config-<stamp>.tar.gz && sudo chown root:newapi /opt/newapi/.env && sudo chmod 0660 /opt/newapi/.env`, then `sudo bash ~/new-api-infra/scripts/bootstrap.sh` once more | 3 |
| 5 | `cd /opt/newapi && make init && make deploy` | 4 |
| 6 | `sudo make restore FILE=$HOME/restore/one-api-<stamp>.db.gz` | 2 |
| 7 | `make backup && make verify` | 3 |
| 8 | Re-register the GitHub Actions runner on the new VM (label `oracle-a1`), re-run bootstrap so the runner user gets its groups | later |

Notes:

- The Cloudflare tunnel needs no change: the same `TUNNEL_TOKEN` connects from the new VM
  and the public hostname keeps working.
- Restore `rclone.conf` from your password manager into `/opt/newapi/rclone/rclone.conf`.
- Data written after the last snapshot is lost (worst case about 24 hours of usage
  records and quota changes). Reconcile against the upstream provider's usage page.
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
`make verify-local` runs checks 1, 2, 7, 9, 12 (and 11 as a warning).

| # | Check | PASS means |
| --- | --- | --- |
| 1 | `127.0.0.1:3000/api/status` | new-api answers with `success: true` |
| 2 | edge-proxy from inside the compose network | `/` → 404 from nginx, `/v1/models` without token → 401 from new-api (not 502), `/.env` → connection closed |
| 3 | `GET https://api.[domain]/v1/models` with `TEST_VIRTUAL_KEY` | 200 and a non-empty model list |
| 4 | streamed chat completion with `TEST_MODEL` | at least 2 distinct `data:` events, clean `[DONE]`, no 30 s stall, events spread over at least `SSE_MIN_SPREAD_MS` (not buffered) |
| 5 | same URL without a token | 401 with a JSON error: tunnel, routing and auth are alive |
| 6 | `tailscale serve status` | route to `127.0.0.1:3000` exists, funnel is off, this node resolves in the tailnet |
| 7 | containers | all three running and healthy, no restart loop in the last 5 minutes |
| 8 | backups | newest `*.db.gz` younger than 25 h, backup timer active |
| 9 | exposure | no container port and none of 80/443/3000/8081/20241 bound to a public interface; iptables INPUT accepts no port besides 22; other wildcard listeners are listed as WARN |
| 10 | reserved IP | current egress IP equals `RESERVED_PUBLIC_IP` |
| 11 | image pins | all three images are digest-pinned |

| 12 | web door from inside the compose network | landing page, console and `/api/status` answer 200; `/api/option/`, `/api/channel/`, `/api/user/`, `/api/redemption/`, `/api/setup` and `/v1/models` answer 404 |
| 13 | `https://<WEB_HOSTNAME>/` | landing page 200, `/api/status` 200, `/api/option/` 404 from the internet |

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
- Secrets live only in `.env` and `rclone/rclone.conf` on the VM. GitHub holds none.

### What CI does on a push to `main`

`sync kit (including web/) → preflight → backup → pull missing images → nginx -t →
compose up --wait → nginx reload → verify`, on the VM, under concurrency group `production`. A config-only
change reloads nginx gracefully and does not restart new-api. Pull requests run
`lint.yml` on GitHub-hosted runners and never touch the VM.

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
| Displayed currency and its rate | `web/config.js` → `currency` (see the launch list below) |
| Default spend cap and the four quick choices when a customer creates a key | `web/config.js` → `console` |
| Hide sign-up links, playground, "forgot password" | `web/config.js` → `features` |
| Billing note and top-up pack buttons | `web/config.js` → `billing` |
| Hero title, subtitle, FAQ | `web/config.js` → `landing`, or the text in `web/index.html` |
| Any other landing copy or section | `web/index.html` |
| Colours, spacing, type sizes | tokens at the top of `web/assets/css/base.css` |
| Terms and Privacy | `web/terms.html`, `web/privacy.html` (drafts: have them reviewed) |

Pages: `/` landing, `/console/` customer console (overview, API keys, usage, billing,
models and pricing, playground, quickstart, settings), `/terms.html`, `/privacy.html`.

The typefaces (Schibsted Grotesk and IBM Plex Mono, both under the SIL Open Font License)
are served from `web/assets/fonts/`; the site loads nothing from other hosts. nginx lets
browsers keep font files for a year, so give a replaced font a new file name.

**Launch list for the website.** Do these before the first customer signs up:

1. **Set your rupiah rate.** `currency.rate` in `web/config.js` is how many rupiah the
   site shows for one US dollar of gateway credit. It ships as `16300`, a placeholder.
   The gateway keeps every balance, cap and cost in US dollars; the rate only changes
   what is displayed. Changing it later therefore changes every balance, cap and past
   cost on the site at once, without changing what a customer can actually spend.
   Decide who may change it, and tell customers before you do.
2. **Say how credit is bought.** The site says "Contact us to buy credit" and states no
   minimum, expiry, refund or delivery terms. Put your contact channel in
   `links.salesUrl` (empty = an e-mail to `links.supportEmail`) and, once decided, your
   terms in `billing.note` and in `web/terms.html` section 3.
3. **Sign-up asks for an e-mail address and the sign-in page links "Forgot password".**
   Both need outgoing mail and e-mail verification switched on in the gateway (section
   11.2). Without them the gateway discards the address typed at sign-up and cannot send
   a reset link. Until SMTP is configured, set `features.passwordReset: false`, otherwise
   the link leads to a form that cannot send.
4. **Check the address in the link preview.** `web/index.html` names
   `https://blanceai.com` in its `og:url` and `og:image` tags. Change both if the site
   lives on another hostname.
5. **Have `web/terms.html` and `web/privacy.html` reviewed.** They are drafts.

**Spend caps.** The console does not offer a key without a cap: a customer types the cap
in rupiah when creating a key, and the console sends it to the gateway as that key's
quota. A key created in the admin dashboard with "unlimited quota" has no cap; the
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
- Online payment (Stripe and similar) is not wired up: its callback endpoints are not
  on the allowlist. Credit is added with top-up codes or by an administrator.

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
