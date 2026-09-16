# Configuring the tunnel-client

The tunnel-client itself has almost nothing to configure - **where** it
forwards to (which subdomain to which target address) is pure server-side
configuration, set per route in the dashboard (see
[Quickstart](/en/tunnel/quickstart)). The client needs exactly **one** thing
to connect:

| Variable       | Required | Meaning                                                                 |
| -------------- | -------- | ----------------------------------------------------------------------- |
| `TUNNEL_TOKEN` | yes      | Connection token from the dashboard. Identifies your tunnel connection. |

::: tip
The tunnel server address is baked into the image - the client fetches it
(together with a fresh mTLS client certificate) at startup, using the token.
There is deliberately no `TUNNEL_SERVER_URL` variable any more; older guides
that use it are outdated. The connection to the tunnel server runs over
QUIC, not WebSocket - if you have a firewall/proxy in the path, it needs to
allow outbound UDP.
:::

As an argument instead: `docker run ... eversit/eversitd --token your-token`.

## With Docker

```bash
docker run -d --restart unless-stopped \
  --name eversitd \
  -e TUNNEL_TOKEN=your-token \
  eversit/eversitd
```

One container is enough for any number of routes - you add new subdomains in
the dashboard without restarting or reconfiguring the container.

## Target address and Docker networks

The **target** of a route (the field when creating it in the dashboard,
e.g. `http://localhost:3000`) is the address _the tunnel-client_ forwards
requests to - from **its** network perspective, not your browser's. If the
client runs in Docker, `localhost` inside it is the container, not your
host. Depending on where your target service runs, enter in the dashboard:

- **Service runs directly on the host** (macOS/Windows, Docker Desktop):
  `http://host.docker.internal:<port>` works out of the box.
- **Service runs directly on the host** (Linux): `host.docker.internal`
  isn't available automatically - either add
  `--add-host=host.docker.internal:host-gateway` to `docker run` and use
  `http://host.docker.internal:<port>` as the target, or start the
  container with `--network host` and use `http://localhost:<port>`.
- **Service runs in its own container**: put both containers on the same
  Docker network (`docker network create tunnel-net`, start both with
  `--network tunnel-net`) and use the container name as the target, e.g.
  `http://my-app:3000`.
- **Docker Compose**: services in the same `docker-compose.yml` see each
  other by service name by default, e.g.:

  ```yaml
  services:
    app:
      image: my-app:latest
      ports:
        - '3000:3000'
    tunnel-client:
      image: eversit/eversitd
      restart: unless-stopped
      environment:
        TUNNEL_TOKEN: your-token
  ```

  In the dashboard you then set `http://app:3000` as the route's target.

- **Client not running in Docker** (see below): then `localhost` is your
  normal host machine and `http://localhost:3000` works directly.

## Without Docker (binary directly)

If you can't or don't want to use Docker: `tunnel-client` is a single,
dependency-free program with no runtime (no Node.js, no `npm install`) -
see [Running as a service](/en/tunnel/running-as-a-service) for
systemd/NSSM/launchd/NixOS. There's **no separate download package/release**
with prebuilt binaries though (no `.exe`, no macOS package) - only the
Docker images.

```bash
TUNNEL_TOKEN=your-token ./eversitd
# or: ./eversitd --token your-token
```

(`eversitd` here is just the filename the guides below use for the
extracted binary - pick whatever name you like.)

For **Linux**, you can extract the binary contained in the
`eversit/eversitd` Docker image instead of running Docker permanently (it
lives at `/usr/local/bin/app` in the image, built for amd64 and arm64) -
the source isn't public, so building it yourself isn't an option. See
[Extracting the binary from the Docker image](/en/tunnel/running-as-a-service#extracting-the-binary-from-the-docker-image).
The binary is dynamically linked against glibc and needs a reasonably
recent distribution for that (currently glibc ≥ 2.39, i.e. Ubuntu 24.04 or
newer) - on older distributions (e.g. Ubuntu 22.04, Debian 12) it fails to
start with an error like `GLIBC_2.39' not found`; there you're limited to
Docker.
On **NixOS** this extracted binary doesn't start at all, even with a
matching glibc version - see the dedicated section in
[Running as a service](/en/tunnel/running-as-a-service#nixos).

There's **no prebuilt build for macOS or Windows** - and since the source
isn't public, you can't build it yourself either. Docker (Docker Desktop)
is currently the only option there.

## Behaviour when the connection drops

If the connection to the tunnel server drops (network change, server
restart), the tunnel-client automatically retries every 3 seconds - you
don't have to restart it. With `--restart unless-stopped` (see above)
Docker also restarts the container automatically if the process itself
crashes.

## What the tunnel can't (yet) do

- **HTTP routes buffer the request body**: up to 10&nbsp;MB, larger bodies
  fail (`Request body too large`). The response is streamed, so it isn't
  bound by that limit.
- **No WebSocket pass-through on HTTP routes**: an HTTP route doesn't
  forward WebSocket _upgrades_ from your local service. If you need that,
  set up a **TCP route** for that port instead (see
  [Overview](/en/tunnel/overview#http-and-tcp-routes)) - it passes any TCP
  bytes through 1:1, WebSocket included.

See also [Troubleshooting](/en/tunnel/troubleshooting) for connection
problems.
