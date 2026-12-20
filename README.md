# new-api-infra

Infrastructure and website for **BlanceAI**: a self-hosted
[new-api](https://github.com/QuantumNous/new-api) gateway on one Oracle Cloud Always-Free
Ampere A1 VM (Ubuntu arm64) with no inbound public port, plus the public landing page,
the customer console, the developer docs, online top-ups (billing service) and the
operator console.

```
api       client   -> Cloudflare -> Tunnel -> edge-proxy :80   (nginx, /v1/ only)          -> new-api -> SQLite
website   browser  -> Cloudflare -> Tunnel -> edge-proxy :8080 (web/ + customer endpoints) -> new-api
payments  browser, provider -> (same) -> edge-proxy :8080 /api/pay/, key guard on /api/token/ -> billing -> SQLite
admin     owner device -> Tailscale :443  -> tailscale serve -> 127.0.0.1:3000 (built-in dashboard)
operator  owner device -> Tailscale :8443 -> tailscale serve -> 127.0.0.1:8082 ops-proxy (operator console)
```

| Start here | |
| --- | --- |
| `docs/RUNBOOK.md` | day-0 go-live, operations, rotations, restore, incident template |
| `docs/RUNBOOK.md` section 12 | payments: Tripay or Duitku, crypto, the service account, going live, reconciling |
| `docs/RUNBOOK.md` section 13 | the operator console (tailnet port 8443) |
| `compose/cloudflared/README-cloudflare-setup.md` | Cloudflare console walkthrough |
| `.env.example` | every server-side variable, commented (payments included) |
| `web/config.js` | brand, links, rupiah rate and spend-cap defaults of the website and console |
| `make help` | all operator commands |

## Layout

```
├── Makefile                      init up down logs status backup deploy verify pin-tag upgrade rollback
│                                 billing-logs billing-test ops-url ...
├── .env.example                  template for /opt/newapi/.env (the real file is never committed)
├── compose/
│   ├── docker-compose.yml        new-api (127.0.0.1:3000), edge-proxy, billing, ops-proxy (127.0.0.1:8082),
│   │                             cloudflared; nothing published beyond loopback
│   ├── edge-proxy/default.conf   nginx: API door (/v1/ only), web door (site + allowlist + payments + key
│   │                             guard routing), rate limits, JSON log
│   ├── ops-proxy/default.conf    nginx: operator door (console, full admin API, billing operator API),
│   │                             peer guard, CSP, JSON log
│   └── cloudflared/README-cloudflare-setup.md
├── scripts/
│   ├── bootstrap.sh              idempotent host setup (the only script that needs sudo interactively)
│   ├── deploy-sync.sh            guarded rsync of this kit into /opt/newapi (+ snapshot for rollback)
│   ├── preflight.sh              fail-fast checks before compose runs
│   ├── backup.sh / restore.sh    hot SQLite snapshot, retention, rclone upload / restore
│   ├── pin-tag.sh / rollback.sh  digest pins, LAST_GOOD_TAG, image and config rollback
│   ├── verify.sh                 PASS/FAIL verification matrix
│   ├── close-public-ssh.sh       closes tcp/22 once Tailscale SSH is proven (and --reopen)
│   └── lib.sh                    shared helpers
├── web/                          public website, plain files, no build step
│   ├── config.js                 the one file to edit to rebrand or re-point the site
│   ├── index.html                landing page (terms.html, privacy.html, 404.html)
│   ├── console/                  customer console: keys, usage, billing (Add credit), models, playground
│   ├── docs/                     developer documentation, one directory per page
│   ├── pay/return/               where payment providers send the customer back
│   └── assets/                   design tokens, styles, shared scripts, self-hosted fonts
├── ops/                          operator console (served on the tailnet only, never under web/)
├── services/billing/             billing service: orders, provider webhooks, credit, key guard
│                                 (Python standard library, runs on the stock python image)
├── systemd/                      newapi-backup.service + .timer (02:30 Asia/Jakarta; gateway and billing DBs)
├── host/                         logrotate rule, Tailscale ACL snippet (ports 443, 8443, 22)
├── .github/workflows/
│   ├── deploy.yml                push to main -> runs ON the VM (self-hosted runner, label oracle-a1)
│   └── lint.yml                  pull requests -> yamllint, compose config, shellcheck, web/ops scripts,
│                                 billing compile + unit tests, nginx -t (both configs)
└── docs/RUNBOOK.md
```

## Quick start

```bash
sudo bash scripts/bootstrap.sh          # on the VM, once
cd /opt/newapi
make init && make deploy && make verify-local
# dashboard over the tailnet: create admin, channel, test token; fill .env
make pin-tag && make deploy && make backup && make verify
make ops-url                            # operator console (tailnet only)
```

Payments stay off until `docs/RUNBOOK.md` section 12 is done; a server that predates the
billing service needs the steps in section 12.2 before the merge that adds it.

The full sequence, with the expected result of every phase, is in `docs/RUNBOOK.md`
section 1.

## Rules this repository enforces

- No container port is published beyond `127.0.0.1` (checked in CI and by `make verify`).
- The public website can call only the customer endpoints allowlisted in
  `compose/edge-proxy/default.conf`; the admin API and the billing operator API stay on the
  tailnet (`make verify` checks 12, 13 and 17).
- Every customer key has a spend cap, enforced on the server by the key guard (check 16).
- No credit without a valid provider signature and a fresh status read at the provider;
  forged callbacks are refused (check 15).
- One rupiah rate, in `.env` and `web/config.js`, compared on every deploy and verify (check 18).
- No Traefik, no `tailscale funnel`, no floating image tag after day 0.
- Secrets exist only in `/opt/newapi/.env` on the server; CI fails if `.env` is tracked.
- Pull-request code never runs on the production VM.
