# Als Dienst betreiben

Für einen dauerhaften Tunnel (z. B. auf einem Raspberry Pi oder
Home-Server) muss der tunnel-client als Hintergrunddienst laufen, der auch
nach einem Neustart automatisch wieder anläuft.

::: tip Mit Docker ist das bereits erledigt
Der `docker run`-Befehl aus dem [Schnellstart](/tunnel/quickstart) enthält
`--restart unless-stopped` - Docker startet den Container damit automatisch
nach einem Reboot oder Absturz neu. Für die meisten Setups brauchst du
diese Seite dann nicht. Sie ist für Setups ohne Docker gedacht (siehe
[tunnel-client konfigurieren](/tunnel/client-config#ohne-docker-binary-direkt)).
:::

::: warning Kein fertiges Downloadpaket
Es gibt (noch) kein eigenes Release mit fertigen Binaries - nur die
Docker-Images. Der Quellcode ist nicht öffentlich, ein eigener Build ist
also keine Option. Die `eversitd`-Pfade in den Linux/NixOS-Abschnitten
unten setzen voraus, dass du das Binary
[aus dem Docker-Image extrahiert](#binary-aus-dem-docker-image-extrahieren)
hast (nur Linux, amd64/arm64, benötigt eine halbwegs aktuelle glibc).
Details siehe
[tunnel-client konfigurieren](/tunnel/client-config#ohne-docker-binary-direkt).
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
ExecStart=/usr/local/bin/eversitd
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
versucht ohnehin schon selbst, die Verbindung zum Tunnel-Server alle 3
Sekunden neu aufzubauen (siehe
[tunnel-client konfigurieren](/tunnel/client-config)). systemd übernimmt
hier nur den Neustart, falls der _Prozess_ selbst abstürzt.
:::

## NixOS

Die Linux-Anleitung oben (systemd-Unit + `/usr/local/bin/eversitd`)
funktioniert auf NixOS **nicht direkt**: Das aus dem Docker-Image
extrahierte Binary ist dynamisch gegen glibc gelinkt und erwartet den
Loader am klassischen FHS-Pfad
(`/lib64/ld-linux-x86-64.so.2`), den es auf NixOS nicht gibt - der Start
scheitert typischerweise mit `No such file or directory`, obwohl die Datei
existiert. Zwei Optionen:

1. **Docker/Podman (am einfachsten, keine Sonderbehandlung nötig)**: In der
   `configuration.nix` `virtualisation.docker.enable = true;` (oder
   `virtualisation.podman.enable = true;`) setzen, System neu bauen, dann
   ganz normal den `docker run`-Befehl aus dem
   [Schnellstart](/tunnel/quickstart) verwenden - läuft innerhalb des
   Containers mit eigener Ubuntu-24.04-Umgebung, die glibc-Version des Hosts
   spielt keine Rolle.
2. **`nix-ld`**: `programs.nix-ld.enable = true;` in der `configuration.nix`
   setzen und neu bauen - `nix-ld` stellt einen Loader am von
   glibc-Binaries erwarteten Pfad bereit. Danach läuft das
   [aus dem Docker-Image extrahierte](#binary-aus-dem-docker-image-extrahieren)
   Binary direkt.

## Windows

Für Windows gibt es aktuell **keine Möglichkeit**, den tunnel-client nativ
als Dienst laufen zu lassen: Es gibt weder eine fertige `.exe` zum
Download, noch ist der Quellcode öffentlich, um selbst zu bauen. Nutze
stattdessen **Docker Desktop** mit dem `docker run`-Befehl aus dem
[Schnellstart](/tunnel/quickstart) (inkl. `--restart unless-stopped`, s.
[oben](#als-dienst-betreiben)) - Docker Desktop läuft selbst als
Windows-Dienst und startet den Container damit nach einem Neustart
automatisch mit.

## macOS

Für macOS gibt es aktuell **keine Möglichkeit**, den tunnel-client nativ
als Dienst laufen zu lassen: Es gibt weder ein fertiges Binary zum
Download, noch ist der Quellcode öffentlich, um selbst zu bauen. Nutze
stattdessen **Docker Desktop** mit dem `docker run`-Befehl aus dem
[Schnellstart](/tunnel/quickstart) (inkl. `--restart unless-stopped`, s.
[oben](#als-dienst-betreiben)).

## Binary aus dem Docker-Image extrahieren

Die Linux-Anleitungen oben gehen von einem lokalen `/usr/local/bin/eversitd`
aus. Da es (noch) kein separates Download-Paket gibt, holst du dir das
Binary aus dem offiziellen Image:

```bash
docker create --name tunnel-client-extract eversit/eversitd
docker cp tunnel-client-extract:/usr/local/bin/app ./eversitd
docker rm tunnel-client-extract
chmod +x ./eversitd
```

`eversitd` ist ein einzelnes, abhängigkeitsfreies Programm - `./eversitd`
reicht, keine Laufzeitumgebung (Node.js, Python, ...) nötig. Das Image
enthält Linux-Builds für amd64 und arm64; welcher davon extrahiert wird,
hängt von der Architektur des Containers ab (auf einer anderen Architektur
gestartet, meldet Docker `exec format error`).
