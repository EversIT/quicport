# Quickstart

## 1. Create a tunnel and start the client

1. Open [**Dashboard → Tunnels**](https://eversit.de/dashboard/tunnels) and
   click **Create new tunnel**.
2. The dashboard immediately shows you:
   - your **connection token** (shown **once** - copy it before you close
     the dialog; it isn't lost, you can generate a new one any time via
     **Regenerate token**),
   - the matching `docker run` command, pre-filled with the token.
3. Run the command:

   ```bash
   docker run -d --restart unless-stopped \
     --name eversitd \
     -e TUNNEL_TOKEN=your-token \
     eversit/eversitd
   ```

4. Check the logs:

   ```bash
   docker logs -f eversitd
   ```

   On a successful connection you'll see a line like `INF Registered
tunnel connection connection=1822c471 protocol=quic`.

The tunnel is running now but has no route yet - it doesn't forward
anything. A tunnel is a single connection/container; how many subdomains it
serves is set in the next step in the dashboard, without restarting the
client.

## 2. Add a route

1. On the tunnel, click **Add route**.
2. Pick one of your domains (only domains registered with Eversit are
   listed), choose a subdomain (e.g. `test`), and enter the **target at the
   tunnel-client** - the address it should forward incoming requests for
   this subdomain to, e.g. `http://localhost:3000`.
3. The dashboard automatically adds a `CNAME` record in your domain's DNS
   zone pointing at our tunnel server - you don't have to set anything
   manually (see
   [Overview](/en/tunnel/overview#how-your-domain-comes-into-it)).

::: warning The target depends on _where_ the tunnel-client runs
If the tunnel-client itself runs in Docker, `localhost` from its point of
view is the **container**, not your host machine. Use e.g.
`http://host.docker.internal:3000` as the target if your service runs
directly on the host. Details and other cases (Linux, Docker Compose,
service in its own container) are under
[Configuring the tunnel-client](/en/tunnel/client-config#target-address-and-docker-networks).
:::

Repeat this step for every additional subdomain the same tunnel should
serve - across different domains and with different targets too.

## 3. Check that it works

Open `https://test.my-domain.com` (wait a few minutes if the DNS record is
still propagating) - the request lands at the address you set as the
target.

Full client details are under
[Configuring the tunnel-client](/en/tunnel/client-config). If something
goes wrong, [Troubleshooting](/en/tunnel/troubleshooting) helps.
