# How quicport works

quicport makes services on your machine (PC, home server, Raspberry Pi, a
container) reachable from the internet through a server you run, without
opening ports on the machine itself.

## Tunnels and routes

A **tunnel** is one token. Every client started with that token belongs to
the tunnel; with several clients, requests are spread across them.

A tunnel has any number of **routes**:

- **HTTP route**: `https://app.example.com` -> the client's
  `http://127.0.0.1:3000`. Caddy in front of quicport-server terminates TLS
  and gets the certificate on demand.
- **TCP route**: `tunnel.example.com:2222` -> the client's `127.0.0.1:22`.
  Raw bytes, so anything TCP works (SSH, WebSockets, databases).

Routes are configured on the server only (`quicport.toml`). The client
learns them when it connects.

```
                   app.example.com ─┐
                   api.example.com ─┼─▶ Caddy ─▶ quicport-server ◀═QUIC═ quicport ─┬─▶ 127.0.0.1:3000
                                    │                                               └─▶ 127.0.0.1:8080
         tunnel.example.com:2222 ───┴──────────▶ quicport-server ◀═QUIC═ quicport ───▶ 127.0.0.1:22
```

## Connecting

1. The client posts its token to `https://<server>/bootstrap` and receives
   a client certificate signed by the server's CA, the CA certificate and
   the QUIC port.
2. It opens a QUIC connection (UDP, default port 8444) with mutual TLS and
   sends the token again in the handshake.
3. The server looks up the tunnel's routes and starts accepting traffic for
   them. Each request travels as its own QUIC stream.
4. If the connection drops, the client reconnects every 3 seconds.

## DNS

Point the server's own name and every HTTP route hostname at the server
(A/AAAA, or a CNAME to the server's name). A wildcard record like
`*.example.com` saves you from adding one per route.

See [quickstart.md](quickstart.md) to set it up.
