# LAN gate (tinyauth)

Password-protects Thekdar, and any other local app you add, on the LAN only. It is separate from the
Authentik/Cloudflare setup in media-server: this listens on `LAN_IP:4750`, which the tunnel never forwards to.

## One-time setup

1. DNS: add `*.lan.kshitizwagle.com.np  A  192.168.1.100` at your DNS host.
2. Keyring: create the login keyring once, interactively, with your login password
   (for example `secret-tool store --label=probe app probe key probe`, then `secret-tool clear app probe key probe`).
3. `./set-password.sh` creates the user and stores the hash in the keyring.
4. Firewall: `sudo ufw allow from 192.168.1.0/24 to any port 4750 proto tcp`.
5. `./up.sh`, then open `http://thekdar.lan.kshitizwagle.com.np:4750`.

## Adding an app

Add a block to `Caddyfile` that does `import gate` and proxies to the app, then `docker compose restart caddy`.
Because the DNS record is a wildcard, no new DNS entry is needed.

## Notes

- The connection is plain HTTP, so the password crosses the LAN unencrypted. Add TLS (a DNS-01 certificate for the
  lan domain) before using this on a network you do not control.
- `./up.sh` reads the hash from the keyring and passes it to Docker as an environment variable, so it is also visible
  in `docker inspect`. It is a bcrypt hash, not the password.
