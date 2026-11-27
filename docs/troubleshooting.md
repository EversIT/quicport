# Troubleshooting

## Client: `The server is required` / `A connection token is required`

Pass `--server` and `--token`, or set `QUICPORT_SERVER` and
`QUICPORT_TOKEN`.

## Client: connection closed with code `4003`

```
ERR connection error ... error=handshake rejected: Invalid token
```

The token doesn't match any `token_sha256` in `quicport.toml`. Check the
hash with `printf %s 'qp_...' | sha256sum` and restart the server after
editing the config.

## Client hangs while connecting

Outbound UDP to the QUIC port is blocked, or the port isn't published on
the server. Check `quic_port`/`CONTROL_QUIC_PORT` and the firewall.

## Browser: `404` "isn't set up as a quicport route"

No route in the config has that hostname. Hostnames are compared
case-insensitively, without port.

## Browser: `502` "no client is online"

The route exists, but no client of its tunnel is connected. Check the
client's log for `Registered tunnel connection`.

## Browser: `504` "did not respond"

The client is connected but can't reach `local_target`. Is the service
running, and is the address right from the client's point of view (see
[client.md](client.md#target-addresses-and-docker))?

## Browser: TLS error on a new hostname

Caddy only requests a certificate once quicport-server confirms the
hostname. Check that the route is in the config, the server was restarted,
DNS points at the server, and ports 80/443 are reachable for the ACME
challenge. `docker compose logs caddy` shows the ACME attempts.
