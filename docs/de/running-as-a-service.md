# Als Dienst betreiben

Für einen dauerhaften Tunnel (z. B. auf einem Raspberry Pi oder
Home-Server) muss der tunnel-client als Hintergrunddienst laufen, der auch
nach einem Neustart automatisch wieder anläuft.

::: tip Mit Docker ist das bereits erledigt
Der `docker run`-Befehl aus dem [Schnellstart](/tunnel/quickstart) enthält
`--restart unless-stopped` - Docker startet den Container damit automatisch
nach einem Reboot oder Absturz neu. Für die meisten Setups brauchst du
diese Seite dann nicht. Sie ist für Setups ohne Docker gedacht (siehe
[tunnel-client konfigurieren](/tunnel/client-config#ohne-docker-node-js-direkt)).
:::

## Linux (systemd)

Lege `/etc/systemd/system/eversit-tunnel.service` an:

```ini
[Unit]
Description=Eversit tunnel-client
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
Environment=TUNNEL_TOKEN=dein-token
Environment=TUNNEL_SERVER_URL=wss://tunnel.eversit.de
ExecStart=/usr/bin/node /pfad/zu/main.js
Restart=always
RestartSec=3
User=eversit

[Install]
WantedBy=multi-user.target
```

Aktivieren und starten:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now eversit-tunnel.service
```

Logs ansehen:

```bash
journalctl -u eversit-tunnel.service -f
```

::: tip
`Restart=always` reicht in den meisten Fällen aus - der tunnel-client
versucht ohnehin schon selbst, die WebSocket-Verbindung alle 3 Sekunden neu
aufzubauen (siehe [tunnel-client konfigurieren](/tunnel/client-config)).
systemd übernimmt hier nur den Neustart, falls der _Prozess_ selbst
abstürzt.
:::

## Windows (NSSM)

Auf Windows gibt es keinen eingebauten Weg, ein Node-Skript als Dienst
laufen zu lassen - [NSSM](https://nssm.cc/) (Non-Sucking Service Manager)
übernimmt das:

```powershell
nssm install EversitTunnel "C:\Program Files\nodejs\node.exe" "C:\pfad\zu\main.js"
nssm set EversitTunnel AppEnvironmentExtra `
  TUNNEL_TOKEN=dein-token `
  TUNNEL_SERVER_URL=wss://tunnel.eversit.de
nssm start EversitTunnel
```

## macOS (launchd)

Lege `~/Library/LaunchAgents/de.eversit.tunnel.plist` an:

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
    <string>/pfad/zu/main.js</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>TUNNEL_TOKEN</key>
    <string>dein-token</string>
    <key>TUNNEL_SERVER_URL</key>
    <string>wss://tunnel.eversit.de</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
</dict>
</plist>
```

Laden und starten:

```bash
launchctl load ~/Library/LaunchAgents/de.eversit.tunnel.plist
```

## `main.js` aus dem Docker-Image extrahieren

Die Anleitungen oben gehen von einer lokalen `main.js` aus. Da es (noch)
kein separates Download-Paket gibt, holst du sie dir aus dem offiziellen
Image:

```bash
docker create --name tunnel-client-extract eversit/tunnel-client
docker cp tunnel-client-extract:/app/main.js ./main.js
docker rm tunnel-client-extract
```

`main.js` ist eine einzelne, abhängigkeitsfreie Datei - `node main.js` reicht,
kein `npm install` nötig.
