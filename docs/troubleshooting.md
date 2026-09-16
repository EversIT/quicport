# Troubleshooting

## `A connection token is required`

The client was started without a token. Set the `TUNNEL_TOKEN` environment
variable, or start it with `--token your-token` - token from the
[dashboard](https://eversit.de/dashboard/tunnels) (see
[Quickstart](/en/tunnel/quickstart)).

## Connection is dropped immediately with code `4003`

```
2026-01-01T12:00:00Z ERR connection error connection=... error=handshake rejected: Invalid token
```

The token is invalid, was deleted or has been regenerated (or the account is
suspended). Open the tunnel in the dashboard and create a new token via
**Regenerate token** - the old one becomes invalid regardless of whether
it's currently in use. The client then keeps retrying every 3 seconds on its
own, but you still need to restart it after swapping the token.

## Your domain doesn't point at the tunnel yet

Right after creating an HTTP route it can take a few minutes for the
automatically set `CNAME` record to propagate (depending on your
provider's/machine's DNS cache). Check with:

```bash
dig CNAME test.my-domain.com
```

If it still resolves to nothing after 15-30 minutes, check in the dashboard
that the route was actually created, and otherwise contact
[support](https://eversit.de/dashboard/support).

## Requests to the tunnel address return `502 Tunnel is not connected`

The tunnel server currently has no active client connection with a matching
route for this hostname. Check:

1. Was a route created for this subdomain at all? (Dashboard → Tunnels →
   check the right tunnel)
2. Is the tunnel-client that carries this route actually running?
   (`docker logs -f eversitd`, or `journalctl -u eversit-tunnel.service`
   without Docker)
3. Does the log show a line like `INF Registered tunnel connection
connection=1822c471 protocol=quic`? If not, see the sections above.
4. Is your machine/network currently offline or asleep?

## Requests return `504 Tunnel client timed out`

The tunnel-client couldn't reach the configured target address within 30
seconds, or it didn't respond. Check the route's **target** in the
dashboard and whether the service is reachable from there (see also
[Target address and Docker networks](/en/tunnel/client-config#target-address-and-docker-networks)

- a wrong target usually shows up as `Local service unreachable` (below); a
  timeout points more to a hanging request in the target service itself).

## `Local service unreachable: ...`

The route's **target** set in the dashboard points at an address/port where,
from the tunnel-client's perspective, nothing is listening. Check:

- Is your target service running at all?
- Do the address/port in the dashboard match the actual service?
- If the tunnel-client runs in Docker, this is often a Docker networking
  issue: `localhost` from the container's point of view is not `localhost`
  on your host. See
  [Target address and Docker networks](/en/tunnel/client-config#target-address-and-docker-networks).

## Large uploads fail

An HTTP route currently buffers the request body fully in memory, capped at
10&nbsp;MB (see
[What the tunnel can't (yet) do](/en/tunnel/client-config#what-the-tunnel-can-t-yet-do)).
For larger uploads, or protocols that don't fit HTTP (WebSocket, arbitrary
TCP), set up a **TCP route** instead.

## Still having problems?

Contact [support](https://eversit.de/dashboard/support) with the
tunnel-client's log output.
