# Short commands. On the server:  cd /opt/blance && make status        On your computer:  make check
#
# On the server every target hands its work to blancectl, which also works without make: sudo blancectl help
# Usual days:   make status   make logs   make verify
# Changes:      push to main. The image workflow builds, signs and shows a digest: make deploy DIGEST=sha256:...
#               The server can also do that by itself (runbook, section 9.1).

SHELL := /usr/bin/env bash
.SHELLFLAGS := -euo pipefail -c
.DEFAULT_GOAL := help

# Only root may read the settings and talk to Docker.
SUDO := $(if $(filter 0,$(shell id -u)),,sudo)
CTL := $(strip $(SUDO) blancectl)
ifeq ($(wildcard /usr/local/sbin/blancectl),)
# The words behind it become a remark.
CTL := { echo "blancectl is not installed here yet. The image workflow prints a digest:" >&2; \
  echo "  sudo RELEASE=sha256:... bash /opt/blance/host/bootstrap.sh" >&2; exit 1; } \#
endif

# make logs SERVICE=edge-proxy          core-blue core-green edge-proxy ops-proxy cloudflared bot litestream
SERVICE ?=
# make deploy DIGEST=sha256:...         as the image workflow prints it
DIGEST ?=
# make restore FILE=/opt/blance/backup/<day>/<file>, as `make restore` alone lists them
FILE ?=
# make server ARGS="operator invite sari"
ARGS ?=

.PHONY: help init env-check up down restart logs status ps backup deploy redeploy deploy-infra rollback verify verify-local \
        pins restore drill maintenance-on maintenance-off ops-url server new-backup-key confirm-master-key confirm-backup-key \
        backup-before-deploy pin-tag prepin upgrade rollback-config reload-edge rotate-session-secret billing-logs billing-test \
        fmt lint test check check-deploy edge-test e2e live image

help: ## Show this list
	@awk 'BEGIN {FS = ":.*## "} /^#@ / {printf "\n%s\n", substr($$0, 4)} /^[a-z0-9-]+:.*## / {printf "  %-20s %s\n", $$1, $$2}' $(firstword $(MAKEFILE_LIST))

#@ On the server: every day
status: ## What runs, since when, newest backup, disk
	@$(CTL) status

ps: ## The containers
	@$(CTL) ps

logs: ## Follow the logs: make logs [SERVICE=edge-proxy]
	@$(CTL) logs --follow $(SERVICE)

verify: ## All checks, from outside too; says what to do about each problem
	@$(CTL) verify

verify-local: ## Only the checks that need no internet and no tailnet
	@$(CTL) verify --local

backup: ## Make a backup now
	@$(CTL) backup

ops-url: ## Address of the operator console
	@$(CTL) ops-url

#@ On the server: changes
init: ## Before the first deploy: check folders, settings, disk and images
	@$(CTL) init

env-check: ## Check /opt/blance/.env without changing anything
	@$(CTL) env check

deploy: ## Switch to a release without a failed request: make deploy DIGEST=sha256:...
	@test -n "$(DIGEST)" || { echo "Write the digest that the image workflow printed: make deploy DIGEST=sha256:..." >&2; \
	  echo "After a change in .env without a new release: make redeploy" >&2; exit 2; }
	@$(CTL) deploy $(DIGEST)

redeploy: ## Start the same release again, so that it reads a changed .env
	@$(CTL) deploy --same

deploy-infra: ## The same, and restart nginx and the tunnel too. Cuts long answers: at a quiet hour
	@$(CTL) deploy --same --infra

rollback: ## Go back to the release before
	@$(CTL) rollback

pins: ## Digests of all programs and the releases you can go back to
	@$(CTL) pins

up: ## Start what should run
	@$(CTL) up

down: ## Stop everything. Data stays
	@$(CTL) down

restart: ## Restart one service: make restart SERVICE=cloudflared
	@test -n "$(SERVICE)" || { echo "Which one? make restart SERVICE=edge-proxy, ops-proxy, cloudflared, bot or litestream" >&2; exit 2; }
	@$(CTL) restart $(SERVICE)

maintenance-on: ## Customers see "Back in a moment"
	@$(CTL) maintenance on

maintenance-off: ## Open again
	@$(CTL) maintenance off

restore: ## List the backups, or go back to one: make restore FILE=... It asks before it changes anything
	@$(CTL) restore $(FILE)

drill: ## Restore the newest copy beside the live database and compare
	@$(CTL) drill

new-backup-key: ## Make the pair of keys for backups and show it once
	@$(CTL) env new-backup-key

confirm-master-key: ## Prove that you have the master key on paper
	@$(CTL) env confirm-master-key

confirm-backup-key: ## Prove that you have the private key of the backups
	@$(CTL) env confirm-backup-key

server: ## A command of the server itself: make server ARGS="operator invite sari"
	@test -n "$(ARGS)" || { echo 'Which command? make server ARGS="operator list"   All of them: make server ARGS=help' >&2; exit 2; }
	@$(CTL) server $(ARGS)

# Names from the old kit. They say what took their place.
backup-before-deploy:
	@echo "Every deploy makes its own backup first. By hand: make backup"
pin-tag:
	@echo "Nothing to pin: each release has its digest. The other programs are pinned in /opt/blance/.env (NGINX_PIN ...). Look: make pins"
prepin:
	@echo "Write the new version with its digest into /opt/blance/.env (NGINX_PIN, CLOUDFLARED_PIN, LITESTREAM_PIN), then: make deploy-infra"
upgrade:
	@echo "Our own program: make deploy DIGEST=sha256:...   nginx or cloudflared: change its pin in /opt/blance/.env, then: make deploy-infra"
rollback-config:
	@echo "Files and program belong to one release now, and go back together: make rollback"
reload-edge:
	@echo "A deploy reloads nginx by itself. After a change in .env: make redeploy"
rotate-session-secret:
	@echo 'Sign one customer out: operator console, page of the customer. New keys: make server ARGS="keys rotate" (runbook, rotations)'
billing-logs:
	@echo "Payments are part of the server now: make logs"
billing-test:
	@echo "Payments are part of the server now. On your computer: cargo nextest run -p blance-pay"

#@ On your computer
fmt: ## Format the code
	cargo fmt --all

lint: ## Compiler warnings as errors, names, licences
	cargo clippy --workspace --all-targets --locked -- -D warnings
	cargo deny check
	cargo xtask names
	cargo xtask parity

test: ## All tests of the code
	cargo nextest run --workspace --locked

check-deploy: ## Compose file, nginx, scripts, units, workflows
	deploy/check.sh

edge-test: ## Try both nginx doors and the installers in Docker. About a minute
	deploy/test/edge.sh
	deploy/test/installers.sh

e2e: ## Finished programs against stand-ins of all providers
	cargo xtask e2e

live: ## Whole machines with real Docker: deploys, bad releases, restore, who reaches whom. About an hour
	cargo xtask live

check: ## The quick part of what a pull request is checked for; e2e and live are the rest
	cargo fmt --all --check
	$(MAKE) --no-print-directory lint test check-deploy

image: ## Build the image for this processor
	cargo build --release --locked -p blance-server -p blance-bot -p blance-ctl
	deploy/image/build.sh blance:local "$${CARGO_TARGET_DIR:-target}/release"
