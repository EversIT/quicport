# Tunnel: overview

The Eversit tunnel makes services running locally on your machine (your PC,
a Raspberry Pi, a NAS or somewhere in your home network) reachable under
subdomains of **your own domain, managed with us** - e.g.
`test.my-domain.com` - with no port forwarding on your router, no static IP
and no open firewall rules.

The principle is the same as Cloudflare Tunnel: the outside world doesn't
connect to you, **you** open an outbound connection to our tunnel server.
Incoming requests to your tunnel addresses are passed back to you over that
connection.

## A tunnel and a route are two different things

A **tunnel** is the connection itself - one running tunnel-client, one
token. A **route** is a subdomain assigned to that tunnel that forwards to a
specific address in your network. A single tunnel can carry any number of
routes:

```
Tunnel "Home" (one tunnel-client, one token)
├─ Route: app.my-domain.com    → http://localhost:3000
├─ Route: api.my-domain.com    → http://localhost:4000
└─ Route: admin.other-domain.com → http://192.168.1.50:8080
```

You don't need to start multiple containers/processes for this - **one**
tunnel-client serves all of its routes at once. Which subdomain forwards
where is pure server-side configuration (set in the dashboard) - the client
itself knows nothing about it until a request comes in and tells it where to
go.

```
Internet → app.my-domain.com ─┐
           api.my-domain.com ─┼→ tunnel server ⇠⇢ tunnel-client ─┬→ localhost:3000
                               │  (knows route → target address,   ├→ localhost:4000
                               │   connects the matching tunnel)    └→ 192.168.1.50:8080
                     (DNS: CNAME to us,
                      set automatically per route)
```

## The two components

- **Tunnel server** - we run it. Receives requests for every route
  configured with us, finds the matching, currently connected
  tunnel-client connection and forwards the request, including its target
  address, to it.
- **tunnel-client** - runs on your side, e.g. as a Docker container. Opens
  the connection to the tunnel server and forwards every incoming request
  to the target address the server passes along - it needs no route
  configuration of its own.

## How your domain comes into it

A route always belongs to a **subdomain of one of your own domains**, not to
a fixed Eversit address. When you add a route in the
[dashboard](https://eversit.de/dashboard/tunnels) for, say, subdomain
`test` on domain `my-domain.com`, this happens automatically:

1. We add a `CNAME` record `test` in the DNS zone of `my-domain.com`
   pointing at our tunnel server.
2. The route is attached to the tunnel, along with the target address you
   gave (e.g. `http://localhost:3000`).
3. Once the tunnel-client is connected, your local service is immediately
   reachable at `https://test.my-domain.com`.

You **don't have to set anything manually in DNS** - the dashboard does it
for you. The only requirement is that the domain is registered with Eversit
(register it here or transfer it to us).

## HTTP and TCP routes

Most routes are **HTTP routes**: they hang off a subdomain (automatic
`CNAME`, see above) and forward to an `http://`/`https://` target. For
protocols that don't fit HTTP - e.g. WebSocket connections that need to run
_through_ the tunnel, or any other TCP service (SSH, databases, game
servers) - there are **TCP routes**: instead of a subdomain you get a
dedicated public port on the tunnel server, and tunnel-client forwards the
raw bytes 1:1 to `host:port` on your network. Which route type applies is
set when you create the route in the dashboard.

## What you need

1. A tunnel created in the [dashboard](https://eversit.de/dashboard/tunnels)
   with at least one route (see [Quickstart](/en/tunnel/quickstart)) - which
   requires a domain with Eversit (only needed for HTTP routes).
2. Docker (recommended), or the `eversitd` binary directly (see
   [Configuring tunnel-client](/en/tunnel/client-config)) - no Node.js, no
   `npm install`, `eversitd` is a single, dependency-free program.
3. A locally reachable service to expose for each route (e.g. a web server
   on port 3000).

## Limits of the current version

- On HTTP routes, the **request** body is fully buffered, capped at
  10&nbsp;MB - fine for normal websites/APIs, but not (yet) suitable for
  very large uploads. The **response**, however, is streamed. For large
  downloads or protocols that don't fit this shape (WebSocket, arbitrary
  TCP), use a **TCP route** instead (see above) - it passes bytes through
  unbuffered in both directions.
- A tunnel can have several `tunnel-client` instances (replicas) connected
  at once, e.g. for redundancy - it doesn't have to be just one active
  connection.
- The DNS record is set automatically when an HTTP route is created, but
  depending on DNS caching it can take a few minutes to apply everywhere.

Next up: the [Quickstart](/en/tunnel/quickstart).
