# new-api-infra

Infrastructure and website for **BlanceAI**: a self-hosted
[new-api](https://github.com/QuantumNous/new-api) gateway on one Oracle Cloud Always-Free
Ampere A1 VM (Ubuntu arm64) with no inbound public port, plus the public landing page
and the customer console.

```
api      client  -> Cloudflare -> Tunnel -> edge-proxy :80   (nginx, /v1/ only)        -> new-api -> SQLite
website  browser -> Cloudflare -> Tunnel -> edge-proxy :8080 (web/ + customer endpoints) -> new-api
admin    owner device -> Tailscale -> tailscale serve -> 127.0.0.1:3000 (admin dashboard)
```

| Start here | |
| --- | --- |
| `docs/RUNBOOK.md` | day-0 go-live, operations, rotations, restore, incident template |
| `compose/cloudflared/README-cloudflare-setup.md` | Cloudflare console walkthrough |
| `.env.example` | every server-side variable, commented |
| `web/config.js` | brand, links, rupiah rate and spend-cap defaults of the website and console |
| `make help` | all operator commands |

## Layout

```
├── Makefile                      init up down logs status backup deploy verify pin-tag upgrade rollback ...
├── .env.example                  template for /opt/newapi/.env (the real file is never committed)
├── compose/
│   ├── docker-compose.yml        new-api (127.0.0.1:3000), edge-proxy, cloudflared; no public ports
│   ├── edge-proxy/default.conf   nginx: API door (/v1/ only), web door (site + allowlist), rate limits, JSON log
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
│   ├── console/                  customer console: keys, usage, billing, models, playground
│   └── assets/                   design tokens, styles, shared scripts, self-hosted fonts
├── systemd/                      newapi-backup.service + .timer (02:30 Asia/Jakarta)
├── host/                         logrotate rule, Tailscale ACL snippet
├── .github/workflows/
│   ├── deploy.yml                push to main -> runs ON the VM (self-hosted runner, label oracle-a1)
│   └── lint.yml                  pull requests -> yamllint, compose config, shellcheck, nginx -t
└── docs/RUNBOOK.md
```

## Quick start

```bash
sudo bash scripts/bootstrap.sh          # on the VM, once
cd /opt/newapi
make init && make deploy && make verify-local
# dashboard over the tailnet: create admin, channel, test token; fill .env
make pin-tag && make deploy && make backup && make verify
```

The full sequence, with the expected result of every phase, is in `docs/RUNBOOK.md`
section 1.

## Rules this repository enforces

- No container port is published beyond `127.0.0.1` (checked in CI and by `make verify`).
- The public website can call only the customer endpoints allowlisted in
  `compose/edge-proxy/default.conf`; the admin API stays on the tailnet (`make verify`
  checks 12 and 13).
- No Traefik, no `tailscale funnel`, no floating image tag after day 0.
- Secrets exist only in `/opt/newapi/.env` on the server; CI fails if `.env` is tracked.
- Pull-request code never runs on the production VM.
