# new-api gateway: operator entry points.
#
# Every target works on $(DEPLOY_DIR) (default /opt/newapi), whatever directory make
# is started from. Run it from the deploy dir (`cd /opt/newapi && make status`) or
# from anywhere with `make -C /opt/newapi status`.
#
# Day-to-day:  make status | make logs | make verify | make backup
# Changes:     push to main (CI runs: sync -> backup -> deploy -> verify)
# Images:      make upgrade | make rollback | make pin-tag
# Payments:    make billing-logs | make billing-test | make ops-url

SHELL := /usr/bin/env bash
.SHELLFLAGS := -euo pipefail -c
.DEFAULT_GOAL := help

DEPLOY_DIR ?= /opt/newapi
export DEPLOY_DIR

ENV_FILE     := $(DEPLOY_DIR)/.env
COMPOSE_FILE := $(DEPLOY_DIR)/compose/docker-compose.yml
SCRIPTS      := $(DEPLOY_DIR)/scripts
# The billing container carries a hash of its code in a label, so `compose up` recreates
# it exactly when services/billing changed (Python reads its code once at start).
COMPOSE      := BILLING_CODE_HASH="$$(source $(SCRIPTS)/lib.sh && billing_code_hash)" \
                docker compose --env-file $(ENV_FILE) -f $(COMPOSE_FILE)
WAIT         := --wait --wait-timeout 240
NGINX_TEST   := docker run --rm --network none -e NGINX_ENTRYPOINT_QUIET_LOGS=1

# make logs SERVICE=new-api | edge-proxy | ops-proxy | billing | cloudflared   (empty = all)
SERVICE ?=
# make upgrade SERVICE=new-api|edge-proxy|cloudflared|billing [TAG=v1.2.3]
TAG ?=
# make restore FILE=/opt/newapi/backup/YYYY-MM-DD/one-api-<stamp>.db.gz
FILE ?=

.PHONY: help init up down restart logs status ps backup backup-before-deploy deploy \
        reload-edge verify verify-local pin-tag pins prepin upgrade rollback rollback-config \
        restore rotate-session-secret lint billing-logs billing-test ops-url

help: ## Show this help
	@awk 'BEGIN {FS = ":.*## "} /^[a-zA-Z_-]+:.*## / {printf "  \033[1m%-22s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

init: ## Check prerequisites and .env, validate the compose file, pull images
	@$(SCRIPTS)/preflight.sh
	@$(COMPOSE) pull --quiet --policy missing
	@echo "[newapi] images present. Next: make deploy"

up: ## Start (or converge) the stack and wait until every container is healthy
	@$(SCRIPTS)/preflight.sh
	@$(COMPOSE) up -d --remove-orphans $(WAIT)

down: ## Stop and remove the containers (data, backups and logs stay on disk)
	@$(COMPOSE) down

restart: ## Restart one service: make restart SERVICE=cloudflared
	@test -n "$(SERVICE)" || { echo "usage: make restart SERVICE=new-api|edge-proxy|ops-proxy|billing|cloudflared" >&2; exit 2; }
	@$(COMPOSE) up -d --force-recreate $(WAIT) $(SERVICE)

logs: ## Follow container logs: make logs [SERVICE=new-api]
	@$(COMPOSE) logs -f --tail=200 $(SERVICE)

ps: ## Container list
	@$(COMPOSE) ps

status: ## Containers, image pins, tailscale serve (dashboard + operator console), newest backup, disk
	@$(COMPOSE) ps || true
	@echo
	@$(SCRIPTS)/pin-tag.sh show || true
	@echo
	@echo "Tailscale serve:"; tailscale serve status 2>/dev/null | sed 's/^/  /' || echo "  (tailscale not available)"
	@echo
	@echo "Newest backups (gateway, billing):"; \
	  find $(DEPLOY_DIR)/backup -type f -name '*.db.gz' ! -name 'billing-*' -printf '  %TY-%Tm-%Td %TH:%TM  %s bytes  %p\n' 2>/dev/null | sort | tail -n 1; \
	  find $(DEPLOY_DIR)/backup -type f -name 'billing-*.db.gz' -printf '  %TY-%Tm-%Td %TH:%TM  %s bytes  %p\n' 2>/dev/null | sort | tail -n 1
	@echo
	@df -h $(DEPLOY_DIR) | sed 's/^/  /'

backup: ## Snapshot both SQLite databases (gateway + billing) now (runs newapi-backup.service as root)
	@echo "[newapi] starting newapi-backup.service"
	@if [ "$$(id -u)" -eq 0 ]; then \
	  systemctl start newapi-backup.service; \
	else \
	  sudo -n /usr/bin/systemctl start newapi-backup.service; \
	fi || { echo "[newapi] ERROR: backup FAILED. Last lines of $(DEPLOY_DIR)/logs/backup.log:" >&2; \
	        tail -n 25 $(DEPLOY_DIR)/logs/backup.log >&2 || true; exit 1; }
	@tail -n 1 $(DEPLOY_DIR)/logs/backup.log

backup-before-deploy: ## Pre-deploy backup; skipped when a snapshot from the last 15 minutes exists
	@if [ -n "$$(find $(DEPLOY_DIR)/data -maxdepth 1 -type f -name '*.db' 2>/dev/null | head -n 1)" ]; then \
	  if [ -n "$$(find $(DEPLOY_DIR)/backup -type f -name '*.db.gz' -mmin -15 2>/dev/null | head -n 1)" ]; then \
	    echo "[newapi] a backup from the last 15 minutes exists; not taking another one"; \
	  else \
	    $(MAKE) --no-print-directory backup; \
	  fi; \
	else \
	  echo "[newapi] no database yet (first boot); skipping the pre-deploy backup"; \
	fi

deploy: backup-before-deploy ## Pull pinned images, validate both nginx configs, converge, reload nginx
	@$(SCRIPTS)/preflight.sh
	@# Only images that are not on disk yet are pulled: a digest-pinned image never needs
	@# the registry again, so a Docker Hub outage or rate limit cannot block a deploy.
	@$(COMPOSE) pull --quiet --policy missing
	@echo "[newapi] validating compose/edge-proxy/default.conf and compose/ops-proxy/default.conf"
	@EDGE_IMAGE="$$($(COMPOSE) config --images | grep -E '^nginx[:@]' | head -n 1)"; \
	  $(NGINX_TEST) --tmpfs /var/log/edge -v $(DEPLOY_DIR)/compose/edge-proxy:/etc/nginx/conf.d:ro "$$EDGE_IMAGE" nginx -t && \
	  $(NGINX_TEST) --tmpfs /var/log/ops -v $(DEPLOY_DIR)/compose/ops-proxy:/etc/nginx/conf.d:ro "$$EDGE_IMAGE" nginx -t
	@$(COMPOSE) up -d --remove-orphans $(WAIT)
	@$(MAKE) --no-print-directory reload-edge
	@$(COMPOSE) ps
	@echo "[newapi] deploy done. Next: make verify"

reload-edge: ## Test both nginx configs and reload them gracefully (running streams finish)
	@source $(SCRIPTS)/lib.sh && reload_edge
	@echo "[newapi] edge-proxy and ops-proxy reloaded"

verify: ## Full verification matrix (docs/RUNBOOK.md section 9); non-zero exit on any FAIL
	@$(SCRIPTS)/verify.sh

verify-local: ## Checks that need no tunnel, token or tailnet (1, 2, 7, 9, 11, 12, 14-18)
	@VERIFY_SCOPE=local $(SCRIPTS)/verify.sh

pin-tag: ## Record the digests of the running images in .env (and rotate LAST_GOOD_TAG)
	@$(SCRIPTS)/pin-tag.sh pin

pins: ## Show current pins, LAST_GOOD_TAG and running images
	@$(SCRIPTS)/pin-tag.sh show

prepin: ## Pin a NEW image before its first deploy: make prepin SERVICE=billing [TAG=3.12-alpine]
	@test -n "$(SERVICE)" || { echo "usage: make prepin SERVICE=billing [TAG=<tag>]" >&2; exit 2; }
	@$(SCRIPTS)/pin-tag.sh prepin $(SERVICE) $(TAG)

upgrade: ## Upgrade one image: make upgrade SERVICE=new-api [TAG=v1.2.3]
	@test -n "$(SERVICE)" || { echo "usage: make upgrade SERVICE=new-api|edge-proxy|cloudflared|billing [TAG=<tag>]" >&2; exit 2; }
	@$(SCRIPTS)/pin-tag.sh float $(SERVICE) $(TAG)
	@$(COMPOSE) pull --quiet $(SERVICE)
	@$(MAKE) --no-print-directory deploy
	@$(SCRIPTS)/pin-tag.sh pin
	@$(MAKE) --no-print-directory verify || { echo "[newapi] verify FAILED after the upgrade. To go back: make rollback" >&2; exit 1; }

rollback: ## Return to the image pins in LAST_GOOD_TAG (kit files untouched), then verify
	@$(SCRIPTS)/rollback.sh
	@$(MAKE) --no-print-directory verify

rollback-config: ## Restore the kit files from before the last deploy sync (image pins untouched)
	@$(SCRIPTS)/rollback.sh --config

restore: ## Restore a snapshot (gateway or billing): sudo make restore FILE=<path to *.db.gz>
	@test -n "$(FILE)" || { echo "usage: sudo make restore FILE=$(DEPLOY_DIR)/backup/YYYY-MM-DD/<name>-<stamp>.db.gz" >&2; exit 2; }
	@$(SCRIPTS)/restore.sh "$(FILE)"

rotate-session-secret: ## New SESSION_SECRET + restart new-api (signs every dashboard user out)
	@$(MAKE) --no-print-directory backup
	@source $(SCRIPTS)/lib.sh && env_set SESSION_SECRET "$$(openssl rand -hex 32)"
	@echo "[newapi] SESSION_SECRET replaced in $(ENV_FILE); recreating new-api"
	@$(COMPOSE) up -d --force-recreate $(WAIT) new-api
	@echo "[newapi] done. API tokens are unaffected; dashboard users must log in again. Next: make verify"

lint: ## Syntax checks that need no server state (bash -n, compose config)
	@for f in $(SCRIPTS)/*.sh; do bash -n "$$f"; done
	@SESSION_SECRET=lint TUNNEL_TOKEN=lint docker compose --env-file $(DEPLOY_DIR)/.env.example -f $(COMPOSE_FILE) config -q
	@echo "[newapi] lint OK"

billing-logs: ## Follow the billing service's log (JSON lines; tokens and keys are never logged)
	@$(COMPOSE) logs -f --tail=200 billing

billing-test: ## Billing unit tests in a throwaway container of the pinned python image (no network)
	@BILLING_IMAGE="$$($(COMPOSE) config --images | grep -E '^python[:@]' | head -n 1)"; \
	  docker run --rm --network none --read-only --tmpfs /tmp --user 10001:10001 \
	    -e PYTHONDONTWRITEBYTECODE=1 -e PYTHONPATH=/app -w /app \
	    -v $(DEPLOY_DIR)/services/billing:/app:ro "$$BILLING_IMAGE" \
	    python -m unittest discover -s tests -p 'test*.py' -v

ops-url: ## Print the operator console URL (tailnet only)
	@dns="$$(tailscale status --json 2>/dev/null | jq -r '.Self.DNSName // empty' 2>/dev/null | sed 's/\.$$//' || true)"; \
	  if [ -z "$$dns" ]; then echo "[newapi] tailscale is not running here; see docs/RUNBOOK.md section 13" >&2; exit 1; fi; \
	  echo "https://$$dns:8443/"; \
	  tailscale serve status 2>/dev/null | grep -q ':8443' \
	    || echo "[newapi] WARNING: no tailscale serve mapping on :8443 yet - re-run: sudo bash $(SCRIPTS)/bootstrap.sh" >&2
