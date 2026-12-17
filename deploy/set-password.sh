#!/usr/bin/env bash
# Create or replace the gate user and keep its hash in the login keyring (never in a file).
set -euo pipefail
command -v secret-tool >/dev/null || { echo "secret-tool not found (install libsecret)" >&2; exit 1; }
echo "tinyauth will ask for a username and password. If it asks about Docker formatting, either answer works."
docker run -it --rm ghcr.io/tinyauthapp/tinyauth:v5 user create --interactive
echo
read -rsp "Paste the 'username:hash' line it printed (input is hidden): " entry; echo
entry="${entry//\$\$/\$}"   # undo Docker-style $$ escaping
case "$entry" in
  *:\$2[aby]\$*) ;;
  *) echo "That does not look like username:bcrypt-hash." >&2; exit 1 ;;
esac
printf '%s' "$entry" | secret-tool store --label="Thekdar gate (tinyauth users)" app thekdar-gate key users
echo "Stored in the keyring. Run ./up.sh to start or restart the gate."
