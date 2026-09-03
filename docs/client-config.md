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
that use it are outdated.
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

## Without Docker (Node.js directly)

If you can't or don't want to use Docker, the tunnel-client also runs as a
standalone Node.js program - see
[Running as a service](/en/tunnel/running-as-a-service) for
systemd/NSSM/launchd.

```bash
TUNNEL_TOKEN=your-token node main.js
```

(`main.js` is the single, dependency-free file at `/app/main.js` in the
`eversit/eversitd` image - you can extract it with `docker cp` instead of
running Docker permanently. See
[Extracting main.js from the Docker image](/en/tunnel/running-as-a-service#extracting-main-js-from-the-docker-image).)

## Behaviour when the connection drops

If the connection to the tunnel server drops (network change, server
restart), the tunnel-client automatically retries every 3 seconds - you
don't have to restart it. With `--restart unless-stopped` (see above)
Docker also restarts the container automatically if the process itself
crashes.

## What the tunnel can't (yet) do

- **No streaming**: requests and responses are fully buffered in memory, up
  to 10&nbsp;MB per direction. Larger bodies fail
  (`413`/`Local response body too large`).
- **No WebSocket pass-through**: the tunnel uses WebSocket as its transport
  but doesn't forward WebSocket _upgrades_ from your local service through
  the tunnel - only plain HTTP requests/responses.
- **One active connection per tunnel**: if a second tunnel-client connects
  with the same token, the previous connection is dropped - and with it all
  of its routes, until the new client is connected.

See also [Troubleshooting](/en/tunnel/troubleshooting) for connection
problems.
