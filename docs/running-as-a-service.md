# Running as a service

For a permanent tunnel (e.g. on a Raspberry Pi or home server) the
tunnel-client needs to run as a background service that comes back up
automatically after a reboot.

::: tip With Docker this is already handled
The `docker run` command from the [Quickstart](/en/tunnel/quickstart)
includes `--restart unless-stopped` - Docker restarts the container
automatically after a reboot or crash. For most setups you don't need this
page. It's for setups without Docker (see
[Configuring the tunnel-client](/en/tunnel/client-config#without-docker-node-js-directly)).
:::

## Linux (systemd)

Create `/etc/systemd/system/eversit-tunnel.service`:

```ini
[Unit]
Description=Eversit tunnel-client
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
Environment=TUNNEL_TOKEN=your-token
ExecStart=/usr/bin/node /path/to/main.js
Restart=always
RestartSec=3
User=eversit

[Install]
WantedBy=multi-user.target
```

Enable and start:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now eversit-tunnel.service
```

View logs:

```bash
journalctl -u eversit-tunnel.service -f
```

::: tip
`Restart=always` is enough in most cases - the tunnel-client already retries
the WebSocket connection every 3 seconds on its own (see
[Configuring the tunnel-client](/en/tunnel/client-config)). systemd here
only handles restarting if the _process_ itself crashes.
:::

## Windows (NSSM)

Windows has no built-in way to run a Node script as a service -
[NSSM](https://nssm.cc/) (Non-Sucking Service Manager) does it:

```powershell
nssm install EversitTunnel "C:\Program Files\nodejs\node.exe" "C:\path\to\main.js"
nssm set EversitTunnel AppEnvironmentExtra TUNNEL_TOKEN=your-token
nssm start EversitTunnel
```

## macOS (launchd)

Create `~/Library/LaunchAgents/de.eversit.tunnel.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>de.eversit.tunnel</string>
  <key>ProgramArguments</key>
  <array>
    <string>/usr/local/bin/node</string>
    <string>/path/to/main.js</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>TUNNEL_TOKEN</key>
    <string>your-token</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
</dict>
</plist>
```

Load and start:

```bash
launchctl load ~/Library/LaunchAgents/de.eversit.tunnel.plist
```

## Extracting main.js from the Docker image

The instructions above assume a local `main.js`. Since there is no separate
download package (yet), get it from the official image:

```bash
docker create --name tunnel-client-extract eversit/eversitd
docker cp tunnel-client-extract:/app/main.js ./main.js
docker rm tunnel-client-extract
```

`main.js` is a single, dependency-free file - `node main.js` is enough, no
`npm install` needed.
