# tunnel-client

Expose a local service to the internet without port-forwarding - under your
own domain, via a self-hosted tunnel server you (or your provider) operate.
This is the process you run on your own machine or network; the tunnel
server side (`apps/tunnel-server`) is infrastructure the platform operates,
not something you run yourself.

## Quick reference

- Maintained by: Eversit
- Where to get a token: the dashboard, when you create or regenerate a tunnel
- Source: `apps/tunnel-client` in this repo (`packages/tunnel-protocol` for
  the shared wire protocol, `apps/tunnel-server` for the server side)

## How to use this image

Create a tunnel in the dashboard first - it gives you a one-time connection
token and the exact command below pre-filled with it. Then, on the machine
where the service you want to expose is reachable:

```console
$ docker run -d --restart unless-stopped \
    --name eversitd \
    -e TUNNEL_TOKEN=<token> \
    eversit/eversitd
```

That's it - just the token, and it's the _only_ input this image accepts.
On startup, this process bootstraps itself with it (see "Bootstrap" below):
fetches a freshly-issued mTLS client certificate plus the server address, so
there's no cert/key to generate, copy, or mount by hand, and no other
credential to manage or leak. The token can also be passed as a trailing
argument instead of an env var: `docker run ... eversit/eversitd
--token <token>`.

No config file to write or mount either way. Which hostnames/ports this
connection serves and where each forwards to is entirely managed through the
dashboard (**routes can only be changed there**, not via a local config
file - see "Route types" below), so the same container just keeps working as
you add or remove routes.

Once the log shows `[tunnel-client] connected`, the tunnel is live -
manage its routes from the dashboard's Routes tab, and watch traffic in
real time on its Live logs tab.

## Supported architectures

Multi-platform images are published for `linux/amd64` and `linux/arm64` -
Docker pulls the right one for your host automatically. The image has no
runtime dependencies beyond the bundled binary (`node-bundle.Dockerfile` at
the repo root, `node:22-alpine` base) - no shell scripts or config parsing
happen at startup beyond reading the environment variables below.

## Environment variables

| Variable       | Default                    | Purpose                                                                                                                                                                                                                                                                                       |
| -------------- | -------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `TUNNEL_TOKEN` | _(required, or `--token`)_ | Connection token from the dashboard - shown once, at tunnel creation/regeneration. Identifies this connection, not any single route. This is the **only** credential this image accepts - there is deliberately no env var or flag for a server URL, cert, key, or CA; see "Bootstrap" below. |

## Bootstrap

The token is the only input this process takes from the outside. On
startup, it calls tunnel-server's internal bootstrap endpoint with it, which
mints a fresh mTLS client certificate for this tunnel and hands back
everything else needed to connect (server address, client certificate/key,
CA) - see `apps/tunnel-server`'s own "Bootstrap" README section for the
server side. That endpoint's address is baked into the image, not
configurable and never logged (including on failure) - there's no
legitimate reason for a customer-run container to point it anywhere else,
and keeping it out of env vars/CLI flags/logs means nothing about it leaks
into `docker inspect`, `docker logs`, or shell history. Every previous
release's manual cert/key/CA/server-URL env vars have been removed - a
container is now fully identified by its token alone.

## Outbound-only

This process never binds or listens on any port. It only ever makes
outbound connections: the bootstrap call above, out to the tunnel server's
control-plane WebSocket, and out to each route's own local target on your
network. Nothing needs to be port-forwarded or opened on whatever
machine/network it runs on.

## mTLS

The client certificate/key this process bootstraps with (see above)
authenticate it to the tunnel server cryptographically, not just via the
bearer token - freshly issued on every bootstrap call (signed by the
operator's private tunnel CA), never persisted server-side beyond that
call. The CA certificate handed back alongside them is used to verify the
tunnel server's own certificate in return, anchored at that same private CA
rather than the system trust store (it isn't a public CA). Connecting
without a valid client certificate is rejected at the TLS layer before any
application data is exchanged.

## High availability

The same `TUNNEL_TOKEN` can back several simultaneous instances of this
container (e.g. run the command above a few times with a different `--name`
each time, on one host or several) - each bootstraps its own client
certificate independently, all valid for the same tunnel. The tunnel server
round-robins traffic across whichever are currently connected and
automatically stops sending to one that disconnects - no coordination
needed between instances.

## Encryption

Every message on the wire is _additionally_ wrapped in an AES-256-GCM
envelope, keyed by a value derived (HKDF-SHA256) from `TUNNEL_TOKEN` itself

- no separate key to manage beyond the mTLS credentials above. This is
  application-layer defense in depth on top of the mTLS transport - it
  protects the actual tunnel content even if that transport were ever
  misconfigured or inspected at some intermediate hop.

## Route types

Manage routes from the dashboard's Routes tab - not from a file mounted
into this container. There's no local config to keep in sync with what the
dashboard shows, by design.

- **HTTP(S)** - reachable at a subdomain of one of your own domains
  (`https://sub.example.com`), forwarded to an `http://` or `https://`
  local target. TLS for the public hostname is terminated by the tunnel
  server (Let's Encrypt, on demand) - this process only ever speaks plain
  HTTP to your local target, regardless of which scheme it's configured
  with; the public side is always HTTPS. An HTTP route can also have
  path-based rules under it (e.g. `/api` forwarded to a different local
  target) - these are matched entirely server-side, so this process needs
  no configuration or awareness of them at all.
- **TCP** - reachable at `<tunnel-server-host>:<port>` (a dedicated port
  assigned when the route is created), forwarded to a `host:port` local
  target as a raw byte stream - no HTTP semantics involved. Useful for a
  database, SSH, or anything else that isn't HTTP.
