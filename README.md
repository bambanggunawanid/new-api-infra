# new-api-infra

Deployment kit for self-hosting [new-api](https://github.com/QuantumNous/new-api) on one
Oracle Cloud Always-Free Ampere A1 VM (Ubuntu arm64), with no inbound public port.

```
public   client -> Cloudflare edge -> Cloudflare Tunnel -> edge-proxy (nginx, /v1/ only) -> new-api -> SQLite
admin    owner device -> Tailscale -> tailscale serve -> 127.0.0.1:3000 (dashboard)
```

| Start here | |
| --- | --- |
| `docs/RUNBOOK.md` | day-0 go-live, operations, rotations, restore, incident template |
| `compose/cloudflared/README-cloudflare-setup.md` | Cloudflare console walkthrough |
| `.env.example` | every server-side variable, commented |
| `make help` | all operator commands |

## Layout

```
├── Makefile                      init up down logs status backup deploy verify pin-tag upgrade rollback ...
├── .env.example                  template for /opt/newapi/.env (the real file is never committed)
├── compose/
│   ├── docker-compose.yml        new-api (127.0.0.1:3000), edge-proxy, cloudflared; no public ports
│   ├── edge-proxy/default.conf   nginx: /v1/ allow-list, rate limits, SSE-safe proxying, JSON log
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
- No Traefik, no `tailscale funnel`, no floating image tag after day 0.
- Secrets exist only in `/opt/newapi/.env` on the server; CI fails if `.env` is tracked.
- Pull-request code never runs on the production VM.
