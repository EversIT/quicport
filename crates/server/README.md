# tunnel-server

The public-facing half of the self-hosted tunnel feature (see
`apps/tunnel-client`, `packages/tunnel-protocol`, and the `tunnels` module in
`apps/backend`). This is infrastructure **we** operate - customers only ever
run `tunnel-client`.

Build/run: `nx build tunnel-server` produces a single dependency-free
`dist/apps/tunnel-server/main.js` (esbuild `bundle: true`) - `node main.js`
is enough, no `npm install` needed. See `node-bundle.Dockerfile` at the repo
root for the container build.

## Env vars

| Variable                  | Default                 | Purpose                                                                                                                                                                                                                                                                                                                                                                             |
| ------------------------- | ----------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `PORT`                    | `8080`                  | Public HTTP/WS listener (proxy traffic + `/register`).                                                                                                                                                                                                                                                                                                                              |
| `INTERNAL_PORT`           | `8081`                  | Loopback-only listener for Caddy's on-demand-TLS `ask` callback. **Never** expose this port publicly.                                                                                                                                                                                                                                                                               |
| `BACKEND_URL`             | `http://localhost:3000` | Base URL of the Eversit backend (internal network address, not the public API URL).                                                                                                                                                                                                                                                                                                 |
| `PUBLIC_HOSTNAME`         | unset                   | This process's own public hostname (e.g. `tunnel.eversit.de` - same value as the backend's `TUNNEL_SERVER_HOSTNAME`). Requests to this hostname's `/bootstrap` path are served by this process itself (see "Bootstrap" below); unset disables the endpoint.                                                                                                                         |
| `TUNNEL_INTERNAL_SECRET`  | unset                   | Shared secret sent with every backend call (`/tunnels/validate`, `/tunnels/routes/hostname-exists`), checked by `TunnelInternalGuard` on the backend. **Set this in production** - without it those endpoints are unauthenticated on the backend side (a warning is logged once). Generate with e.g. `openssl rand -hex 32`, set identically on both the backend and tunnel-server. |
| `TRUST_PROXY`             | `false`                 | Set to `true` only when running behind a reverse proxy (e.g. the bundled Caddyfile) that **overwrites** rather than appends `X-Forwarded-For` - used to resolve the real client IP for rate limiting. Never enable this without such a proxy in front, or clients can spoof their way around the limit.                                                                             |
| `RATE_LIMIT_PER_MINUTE`   | `300`                   | Per-IP request limit on the public proxy path. A basic backstop, not a substitute for a real WAF/CDN.                                                                                                                                                                                                                                                                               |
| `CONTROL_TLS_PORT`        | `8443`                  | Public, mTLS-only listener carrying the `/register` WebSocket - see "mTLS" below. Separate from `PORT`.                                                                                                                                                                                                                                                                             |
| `TUNNEL_CONTROL_TLS_CERT` | _(required)_            | This process's own certificate (PEM, base64-encoded) for `CONTROL_TLS_PORT`, signed by the CA from `scripts/tunnel-ca-setup.js`.                                                                                                                                                                                                                                                    |
| `TUNNEL_CONTROL_TLS_KEY`  | _(required)_            | Matching private key (PEM, base64-encoded).                                                                                                                                                                                                                                                                                                                                         |
| `TUNNEL_CA_CERT`          | _(required)_            | The CA's own certificate (PEM, base64-encoded) - used to verify every tunnel-client's presented client certificate.                                                                                                                                                                                                                                                                 |

Also see `TUNNEL_TCP_PORT_RANGE` on the backend (defaults to `20000-20999`) - this
process must expose whatever ports fall in that range, see "TCP routes" below.

## mTLS

`CONTROL_TLS_PORT` is a dedicated, separate listener (not behind Caddy)
carrying only the `/register` WebSocket. It's a plain Node `https.Server`
with `requestCert: true, rejectUnauthorized: true` and `ca` set to
`TUNNEL_CA_CERT` - Node itself refuses any connection whose client
certificate doesn't chain to that CA, before the WebSocket upgrade (or even
the bearer-token check) ever runs. Deliberately its own listener, not folded
into the shared Caddy site block that serves arbitrary customer HTTP(S)
domains, so enforcement can't be silently lost to a reverse-proxy config
mistake.

Run `node scripts/tunnel-ca-setup.js` once per deployment (see its own doc
comment) to generate the CA and this process's own control-plane
certificate. Every tunnel's client certificate is issued by the backend
(`TunnelCertService`) at tunnel creation/regeneration time, signed by the
same CA, and shown to the user once alongside the connection token.

Client-certificate revocation isn't independently tracked (no CRL/OCSP) -
deleting a tunnel already invalidates its bearer token (checked on every
`/tunnels/validate` call), which is the actual authorization gate. The
certificate proves "this connection was issued by us"; the token proves
"this specific tunnel is still active."

## Bootstrap

`POST https://<PUBLIC_HOSTNAME>/bootstrap` (plain HTTPS, behind Caddy - not
the mTLS control-plane listener, which a client can't reach without a
certificate yet) lets a `tunnel-client` obtain everything it needs to
connect from nothing but its token: `{ "token": "..." }` in, `{ serverUrl,
clientCert, clientKey, caCert }` out (cert/key/CA as base64, same encoding
`TUNNEL_CLIENT_CERT`/`TUNNEL_CLIENT_KEY`/`TUNNEL_CA_CERT` already use). This
process just proxies the call to the backend's `TunnelsController#bootstrap`
(mints a _fresh_ client cert every call, same as `regenerate-token`, see
`TunnelCertService` - the original cert/key were never persisted
server-side, so there's nothing else to hand back). `PUBLIC_HOSTNAME` also
has to be allow-listed in `checkHostnameExists` for Caddy's on-demand TLS to
issue it a certificate at all, since it isn't a real customer route.

## Encryption

Every message between tunnel-server and a tunnel-client is _additionally_
wrapped in an AES-256-GCM envelope, keyed by a value derived (HKDF-SHA256)
from that tunnel's own connection token - both ends already have it (the
client via `TUNNEL_TOKEN`, this process from the `Authorization: Bearer`
header at connect time, used anyway to validate against the stored hash).
This is application-layer defense in depth on top of the mTLS transport
above - tunnel content stays opaque even if that transport were ever
misconfigured or inspected at some intermediate hop.

## High availability (HA)

Several `tunnel-client` replicas can connect at once with the _same_ token
and client certificate (e.g. run the same `docker run` command a few times
with different `--name`s, or scale a Kubernetes deployment). This process
round-robins requests and TCP connections across whichever replicas are
currently connected for a given route (see `RoundRobinRegistry`); a replica
that disconnects is removed immediately, so the next request/connection
simply goes to one of the others - automatic failover for new work. An
in-flight request isn't retried on a different replica if the one handling
it dies mid-request; that's a deliberate scope cut, not a bug.

## Path-based ingress rules

An HTTP route can have several path-prefix rules under it (managed via
`POST /tunnels/:id/routes/:routeId/ingress-rules`), each forwarding to a
different local target - e.g. `/api` on `app.example.com` to one local
port, everything else to another. Matching (longest-prefix, then lowest
`priority`) happens entirely in this process before a request is even sent
across the tunnel - `tunnel-client` never sees or needs to know about
ingress rules, it just forwards to whatever `localTarget` arrives with each
request, same as always. A route with no rules configured behaves exactly
as before this feature existed.

## Metrics

Every ~30s, this process pushes a `{connectedReplicas, requestsTotal,
errorsTotal}` snapshot per tunnel to `POST /tunnels/internal/metrics` on the
backend (for every tunnel it currently has at least one live connection
for) - the dashboard reads the result straight off the tunnel row. Counters
are cumulative for this tunnel-server process's lifetime; if you also scale
tunnel-server itself (not just tunnel-client replicas), each instance
reports its own slice rather than a merged total. The moment a tunnel's
_last_ connection drops, one final push with `connectedReplicas: 0` fires
immediately rather than waiting for the interval - the periodic loop only
iterates tunnels it still has a live connection for, so without this a
disconnected tunnel's last-known count would otherwise be stuck forever.

## Live logs

Separately, and more often (~3s - the dashboard's Live logs tab should feel
live), each request/TCP-connection event is queued and pushed to `POST
/tunnels/internal/logs` on the backend, which keeps a small in-memory ring
buffer per tunnel (not persisted - purely a live-tail aid) that the
dashboard polls. Same trust boundary and cadence philosophy as metrics
above, just faster and per-event rather than aggregated counters.

## TCP routes

Alongside HTTP(S) routes (hostname-routed, TLS terminated by Caddy - see
below), a tunnel can also carry raw TCP routes (for a database, SSH, or
anything else that isn't HTTP). These have no hostname to route by, so each
gets its own dedicated public port instead (allocated by the backend from
`TUNNEL_TCP_PORT_RANGE` when the route is created - see
`TunnelsService#allocateTcpPort`). This process binds one listener per port,
shared across every HA replica currently registered for it (see
`ensureTcpListener` - binding a second listener per replica on the same
port would just fail with `EADDRINUSE`).

**TCP routes bypass Caddy entirely** - unlike the HTTP path, which rides
through Caddy's `:443`, a TCP route's port must be opened directly on this
host's firewall/security group/load balancer for it to be reachable from
the internet.

## TLS (HTTPS) and IPv6

tunnel-server itself speaks plain HTTP/WS only. Routes live on arbitrary
customer domains (one per route, not a single wildcard we control), so
there's no single static certificate to terminate - TLS has to be acquired
**on demand**, per hostname, the first time it's actually requested.

The included [`Caddyfile`](./Caddyfile) does exactly that: Caddy runs in
front as a TLS-terminating reverse proxy, using Caddy's on-demand TLS with
an `ask` callback pointed at tunnel-server's internal `/internal/ask-tls`
endpoint - Caddy only issues a certificate for hostnames that endpoint
confirms are real routes, which is what stops anyone from burning our Let's
Encrypt rate limit (or worse) by pointing a throwaway domain at this
server's IP. Run it as a sidecar on the same host/pod as tunnel-server (it
calls the internal port over `127.0.0.1`) and set `TRUST_PROXY=true` +
`PORT` to whatever `reverse_proxy` target you configure.

The public listener binds to `::` (the IPv6 wildcard), which on
Linux/most cloud hosts also accepts IPv4 connections (dual-stack) unless
`net.ipv6.bindv6only` is set - verify that's the case in your deployment
environment, or run two listeners if not. For customers to actually reach a
route over IPv6, the DNS name this server is known by (whatever
`TUNNEL_SERVER_HOSTNAME` the backend is configured with - see its own env
vars) needs an `AAAA` record alongside its `A` record; that's managed
wherever that hostname's own DNS zone lives, not by this app.
