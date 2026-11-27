# quicport

Self-hosted tunnels: expose HTTP and TCP services running behind NAT or a
firewall through a server you control. The client dials out over QUIC with
mutual TLS, so nothing on the client side needs an open port.

```
browser ──https──▶ Caddy ──▶ quicport-server ◀══QUIC/mTLS══ quicport ──▶ localhost:3000
                   (TLS)      (public VPS)                  (your machine)
```

- **One small binary each** for server and client, written in Rust.
- **HTTP routes** by hostname, TLS certificates issued on demand by Caddy,
  and only for hostnames you configured.
- **TCP routes** on a public port (SSH, databases, game servers, ...).
- **Several clients per tunnel**: start the client on two machines with the
  same token and requests are spread across both.
- **No database**: tunnels, tokens and routes live in one TOML file. Tokens
  are stored as SHA-256 only.
- **Pluggable control plane**: instead of the file, point the server at your
  own HTTP API ([docs/http-control-plane.md](docs/http-control-plane.md)).

## Quickstart (server)

You need a server with a public IP and a DNS name for it, e.g.
`tunnel.example.com`, plus DNS records for every hostname you want to route
(a wildcard `*.example.com` works).

```bash
git clone https://github.com/EversIT/quicport && cd quicport/deploy
mkdir config
docker compose run --rm quicport init --hostname tunnel.example.com --dir /etc/quicport
docker compose up -d
```

`init` creates a private CA, the control-plane certificate and
`config/quicport.toml` with one example tunnel, and prints that tunnel's
token once. Open ports 80/tcp, 443/tcp and 8444/udp.

Without Docker:

```bash
cargo build --release
./target/release/quicport-server init --hostname tunnel.example.com --dir /etc/quicport
./target/release/quicport-server --config /etc/quicport/quicport.toml
```

and run Caddy with [deploy/Caddyfile](deploy/Caddyfile) on the same host.

## Quickstart (client)

```bash
quicport --server https://tunnel.example.com --token qp_...
# or
docker run -d --restart unless-stopped --network host \
  -e QUICPORT_SERVER=https://tunnel.example.com -e QUICPORT_TOKEN=qp_... \
  --entrypoint quicport ghcr.io/eversit/quicport
```

The client fetches its certificate from the server, connects, and serves
whatever routes the server assigns to its tunnel. Routes are changed on the
server only.

## Configuration

See [examples/quicport.toml](examples/quicport.toml). Add a tunnel:

```bash
quicport-server token     # prints a token and its token_sha256
```

```toml
[[tunnel]]
id = "laptop"
token_sha256 = "..."

[[tunnel.route]]
protocol = "http"
hostname = "dev.example.com"
local_target = "http://127.0.0.1:5173"
```

Restart the server to apply changes.

| Variable                | Default | Meaning                                         |
| ----------------------- | ------- | ----------------------------------------------- |
| `QUICPORT_CONFIG`       |         | Config file (same as `--config`)                |
| `PORT`                  | 8080    | HTTP ingress, put Caddy in front of it          |
| `CONTROL_QUIC_PORT`     | 8444    | QUIC control plane (UDP)                        |
| `INTERNAL_PORT`         | 8081    | `ask-tls` endpoint for Caddy, 127.0.0.1 only    |
| `TRUST_PROXY`           | false   | Take the client IP from `X-Forwarded-For`       |
| `RATE_LIMIT_PER_MINUTE` | 300     | Requests per client IP and minute               |

More in [docs/](docs/overview.md).

## Limits

- HTTP request bodies are buffered and capped at 10 MB. Use a TCP route for
  WebSockets, large uploads or other protocols.
- Config changes need a server restart.

## Running a public instance

If you let other people create tunnels on your server, you are the operator
of whatever they publish through it. Expect phishing and malware hosting
attempts, keep contact details for abuse reports, and remove offending
tunnels quickly.

## License

[AGPL-3.0-only](LICENSE). If you run a modified quicport as a network
service, you have to offer your users its source code.
