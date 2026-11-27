# Running the client

The client needs two settings:

| Flag       | Variable          | Meaning                                  |
| ---------- | ----------------- | ---------------------------------------- |
| `--server` | `QUICPORT_SERVER` | `https://tunnel.example.com`             |
| `--token`  | `QUICPORT_TOKEN`  | The tunnel's token (`qp_...`)            |

Everything else - which hostnames go where - comes from the server. Outbound
UDP to the QUIC port (default 8444) must be allowed.

## Target addresses and Docker

`local_target` is resolved from the **client's** point of view. If the
client runs in a container, `127.0.0.1` is the container itself:

- **Service on the host, Linux**: run the client with `--network host`, or
  add `--add-host=host.docker.internal:host-gateway` and use
  `http://host.docker.internal:<port>`.
- **Service on the host, Docker Desktop**: `http://host.docker.internal:<port>`.
- **Service in another container**: put both on one network and use the
  container or Compose service name, e.g. `http://app:3000`:

  ```yaml
  services:
    app:
      image: my-app:latest
    quicport:
      image: ghcr.io/<owner>/quicport
      entrypoint: quicport
      restart: unless-stopped
      environment:
        QUICPORT_SERVER: https://tunnel.example.com
        QUICPORT_TOKEN: qp_...
  ```

## systemd

`/etc/systemd/system/quicport.service`:

```ini
[Unit]
Description=quicport client
After=network-online.target
Wants=network-online.target

[Service]
Environment=QUICPORT_SERVER=https://tunnel.example.com
Environment=QUICPORT_TOKEN=qp_...
ExecStart=/usr/local/bin/quicport
Restart=always
RestartSec=3
DynamicUser=yes

[Install]
WantedBy=multi-user.target
```

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now quicport
journalctl -u quicport -f
```

The server side works the same way with
`ExecStart=/usr/local/bin/quicport-server --config /etc/quicport/quicport.toml`
(without `DynamicUser`, as a user that can read `/etc/quicport`).

## Building

```bash
cargo build --release
# target/release/quicport and target/release/quicport-server
```

Works on Linux, macOS and Windows with a current stable Rust toolchain.

## Limits

- HTTP request bodies are buffered and capped at 10 MB
  (`413 Request body too large`). Responses are streamed.
- HTTP routes don't pass WebSocket upgrades through. Use a TCP route for
  that port.
