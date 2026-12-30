# Installs Switchboard and runs its daemon in the background. `make` lists the commands.

PREFIX ?= $(HOME)/.cargo
PORT ?= 4777
SB := $(PREFIX)/bin/sb
DATA := $(or $(SB_HOME),$(HOME)/.switchboard)

# The pid file can outlive a crash, so check that the process really is the daemon.
RUNNING = pid=$$(cat "$(DATA)/daemon.pid" 2>/dev/null) && ps -o command= -p "$$pid" 2>/dev/null | grep -q "sb daemon"

.DEFAULT_GOAL := help
.PHONY: help install start stop restart status test uninstall

help: ## List the commands
	@awk -F ':.*## ' '/^[a-z]+:.*## / { printf "  make %-10s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

install: ## Build sb and add its hooks to Claude Code (shows the change and asks first)
	@command -v cargo >/dev/null || { echo "Rust is needed to build this: https://rustup.rs"; exit 1; }
	cargo install --path . --locked --root "$(PREFIX)"
	@"$(SB)" install

start: ## Run the daemon in the background and print the address to open
	@if $(RUNNING); then echo "Already running (process $$pid)."; "$(SB)" url; exit 0; fi; \
	mkdir -p "$(DATA)" && chmod 700 "$(DATA)" && rm -f "$(DATA)/daemon.pid"; \
	(umask 077; nohup "$(SB)" daemon --port $(PORT) >"$(DATA)/daemon.log" 2>&1 </dev/null &); \
	for i in 1 2 3 4 5 6 7 8 9 10; do sleep 0.3; if $(RUNNING); then echo "Running in the background. Open this address:"; "$(SB)" url; exit 0; fi; done; \
	echo "The daemon did not start:"; cat "$(DATA)/daemon.log"; exit 1

stop: ## Stop the daemon (your agents are not affected)
	@if $(RUNNING); then kill "$$pid"; while kill -0 "$$pid" 2>/dev/null; do sleep 0.1; done; echo "Stopped."; else echo "Not running."; fi

restart: stop start ## Stop and start, for example after an update

status: ## Say whether the daemon is running
	@if $(RUNNING); then echo "Running (process $$pid)."; "$(SB)" url; else echo "Not running."; fi

test: ## Run the linter and all tests
	cargo clippy --all-targets -- -D warnings
	cargo test

uninstall: stop ## Restore your Claude Code settings and remove sb (keeps your recorded data)
	@"$(SB)" uninstall --yes
	cargo uninstall --root "$(PREFIX)" sb
