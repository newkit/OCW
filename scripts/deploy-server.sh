#!/usr/bin/env bash
# The deploy server (role "deploy" in config/machines.toml; spec 11.6,
# deploy/server/README.md): set it up, deploy the game server and its
# worlds, sync the art site, publish releases and worlds, check it.
#
#   scripts/deploy-server.sh check MACHINE        the entry's fields (names only)
#   scripts/deploy-server.sh pubkey MACHINE       the public key to authorize there
#   scripts/deploy-server.sh trust-host MACHINE   record its host key
#   scripts/deploy-server.sh bootstrap MACHINE [--dry-run] [--yes]
#   scripts/deploy-server.sh build MACHINE [--on BUILDER] [--out DIR]
#   scripts/deploy-server.sh deploy MACHINE DIR | rollback MACHINE
#   scripts/deploy-server.sh deploy-world MACHINE PKG... [--use NAME] | rollback-world MACHINE NAME
#   scripts/deploy-server.sh art-sync MACHINE [--files|--site] [--dry-run]
#   scripts/deploy-server.sh art-prune MACHINE [--not-in-plan] [--dry-run]
#   scripts/deploy-server.sh publish-release MACHINE DIR | publish-worlds MACHINE DIR [--set NAME]
#   scripts/deploy-server.sh publish-grid MACHINE DIR [--dry-run] | rollback-grid MACHINE [--to VERSION]
#   scripts/deploy-server.sh status MACHINE | backup MACHINE | set-secret MACHINE NAME
#   scripts/deploy-server.sh render --example OUT  the kit as rendered from the example entry
#
# `scripts/deploy-server.sh -h` has the details. Nothing is built or tested
# on the deploy server; host, users and domains are never printed.
set -euo pipefail
cd "$(dirname "$0")/.."
PYTHONDONTWRITEBYTECODE=1 exec python3 deploy/server/deploy_server.py "$@"
