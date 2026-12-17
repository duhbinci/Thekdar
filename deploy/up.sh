#!/usr/bin/env bash
# Start the gate. Reads the user hash from the login keyring, which is unlocked by your login password.
set -euo pipefail
cd "$(dirname "$0")"
TINYAUTH_AUTH_USERS="$(secret-tool lookup app thekdar-gate key users || true)"
if [[ -z "$TINYAUTH_AUTH_USERS" ]]; then
  echo "No gate user in the keyring (or it is locked). Run ./set-password.sh first, or unlock the keyring." >&2
  exit 1
fi
export TINYAUTH_AUTH_USERS
docker compose up -d "$@"
docker compose ps
