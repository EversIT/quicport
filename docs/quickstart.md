# Quickstart

## 1. Server

Requirements: a host with a public IP, Docker with Compose, and DNS records
for `tunnel.example.com` and the hostnames you want to route.

```bash
cd deploy
mkdir config
docker compose run --rm quicport init --hostname tunnel.example.com --dir /etc/quicport
```

`init` writes `config/quicport.toml`, `ca.pem`, `ca.key`, `server.pem`,
`server.key`, and prints a client token for the example tunnel - copy it,
it isn't stored anywhere. The container runs as uid 10001; if `init` can't
write, run `sudo chown 10001 config` first.

Edit `config/quicport.toml`: set the example route's `hostname` and
`local_target` to what you want to expose. Then:

```bash
docker compose up -d
docker compose logs -f quicport
```

Firewall: allow 80/tcp and 443/tcp (Caddy) and 8444/udp (QUIC), plus the
`remote_port` of every TCP route (also publish those in
`docker-compose.yml`).

## 2. Client

On the machine running your service:

```bash
quicport --server https://tunnel.example.com --token qp_...
```

You should see

```
INF Registered tunnel connection connection=... tunnelId=example protocol=quic
```

and the route is live. See [client.md](client.md) for Docker and service
setups.

## 3. More tunnels

```bash
docker compose run --rm quicport token
```

Add a `[[tunnel]]` block with the printed `token_sha256` and its routes,
then `docker compose restart quicport`.
