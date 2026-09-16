# tunnel-client konfigurieren

Der tunnel-client selbst hat kaum etwas zu konfigurieren - **wo** er
hinleitet (welche Subdomain zu welcher Zieladresse) ist reine
Server-Konfiguration, die du im Dashboard pro Route einstellst (siehe
[Schnellstart](/tunnel/quickstart)). Der Client braucht genau **eine**
Angabe, um sich zu verbinden:

| Variable       | Pflicht | Bedeutung                                                                  |
| -------------- | ------- | -------------------------------------------------------------------------- |
| `TUNNEL_TOKEN` | ja      | Verbindungstoken aus dem Dashboard. Identifiziert deine Tunnel-Verbindung. |

::: tip
Die Adresse des Tunnel-Servers ist ins Image eingebaut - der Client holt sie
sich (zusammen mit einem frischen mTLS-Client-Zertifikat) beim Start selbst
über den Token. Es gibt bewusst keine `TUNNEL_SERVER_URL`-Variable mehr;
ältere Anleitungen mit dieser Variable sind veraltet. Die Verbindung zum
Tunnel-Server läuft über QUIC, nicht über WebSocket - falls du eine
Firewall/einen Proxy dazwischen hast, muss dieser ausgehendes UDP erlauben.
:::

Alternativ als Argument: `docker run ... eversit/eversitd --token dein-token`.

## Mit Docker

```bash
docker run -d --restart unless-stopped \
  --name eversitd \
  -e TUNNEL_TOKEN=dein-token \
  eversit/eversitd
```

Ein Container reicht für beliebig viele Routen - neue Subdomains fügst du im
Dashboard hinzu, ohne den Container neu zu starten oder neu zu konfigurieren.

## Zieladresse und Docker-Netzwerke

Das **Ziel** einer Route (das Feld beim Anlegen im Dashboard, z. B.
`http://localhost:3000`) ist die Adresse, an die _der tunnel-client_
Anfragen weiterleitet - aus **seiner** Netzwerksicht, nicht aus der deines
Browsers. Läuft der Client selbst in Docker, ist `localhost` darin der
Container, nicht dein Host. Je nachdem, wo dein Zieldienst läuft, trägst du
im Dashboard ein:

- **Dienst läuft direkt auf dem Host** (macOS/Windows, Docker Desktop):
  `http://host.docker.internal:<port>` funktioniert out of the box.
- **Dienst läuft direkt auf dem Host** (Linux): `host.docker.internal` ist
  nicht automatisch verfügbar - entweder beim `docker run` zusätzlich
  `--add-host=host.docker.internal:host-gateway` angeben und
  `http://host.docker.internal:<port>` als Ziel eintragen, oder den
  Container mit `--network host` starten und `http://localhost:<port>` als
  Ziel verwenden.
- **Dienst läuft selbst in einem Container**: beide Container ins selbe
  Docker-Netzwerk hängen (`docker network create tunnel-net`, beide mit
  `--network tunnel-net` starten) und den Containernamen als Ziel eintragen,
  z. B. `http://meine-app:3000`.
- **Docker Compose**: Dienste im selben `docker-compose.yml` sehen sich
  standardmäßig über ihren Service-Namen, z. B.:

  ```yaml
  services:
    app:
      image: meine-app:latest
      ports:
        - '3000:3000'
    tunnel-client:
      image: eversit/eversitd
      restart: unless-stopped
      environment:
        TUNNEL_TOKEN: dein-token
  ```

  Im Dashboard trägst du dann `http://app:3000` als Ziel für die Route ein.

- **Client läuft nicht in Docker** (siehe unten): dann ist `localhost` ganz
  normal dein Host-Rechner, `http://localhost:3000` funktioniert direkt.

## Ohne Docker (Binary direkt)

Falls du kein Docker nutzen willst oder kannst: `tunnel-client` ist ein
einzelnes, abhängigkeitsfreies Programm ohne Laufzeitumgebung (kein
Node.js, kein `npm install`) - siehe
[Als Dienst betreiben](/tunnel/running-as-a-service) für
systemd/NSSM/launchd/NixOS. Es gibt dafür aber **kein eigenes
Downloadpaket/Release** mit fertigen Binaries (keine `.exe`, kein
macOS-Paket) - nur die Docker-Images.

```bash
TUNNEL_TOKEN=dein-token ./eversitd
# oder: ./eversitd --token dein-token
```

(`eversitd` ist hier nur der Dateiname, den die Anleitungen unten für das
extrahierte Binary verwenden - frei wählbar.)

Für **Linux** lässt sich das im `eversit/eversitd`-Docker-Image enthaltene
Binary extrahieren (liegt dort unter `/usr/local/bin/app`, gebaut für amd64
und arm64) statt Docker im Dauerbetrieb zu nutzen - der Quellcode ist nicht
öffentlich, ein eigener Build ist also keine Option. Siehe
[Binary aus dem Docker-Image extrahieren](/tunnel/running-as-a-service#binary-aus-dem-docker-image-extrahieren).
Das Binary ist dynamisch gegen glibc gelinkt und braucht dafür eine
halbwegs aktuelle Distribution (aktuell glibc ≥ 2.39, entsprechend Ubuntu
24.04 oder neuer) - auf älteren Distributionen (z. B. Ubuntu 22.04, Debian 12) bricht der Start mit einer Fehlermeldung wie `GLIBC_2.39' not found`
ab; dort bleibt nur Docker.
Auf **NixOS** startet dieses extrahierte Binary ohne Weiteres gar nicht,
selbst mit passender glibc-Version - siehe den eigenen Abschnitt in
[Als Dienst betreiben](/tunnel/running-as-a-service#nixos).

Für **macOS und Windows gibt es aktuell keinen fertigen Build** - und da der
Quellcode nicht öffentlich ist, kannst du auch nicht selbst bauen. Dort
bleibt aktuell nur Docker (Docker Desktop).

## Verhalten bei Verbindungsabbruch

Bricht die Verbindung zum Tunnel-Server ab (z. B. Netzwerkwechsel, Server
neu gestartet), versucht der tunnel-client automatisch alle 3 Sekunden,
sich erneut zu verbinden - du musst ihn dafür nicht neu starten. Mit
`--restart unless-stopped` (siehe oben) startet Docker den Container
zusätzlich automatisch neu, falls der Prozess selbst abstürzt.

## Was der Tunnel (noch) nicht kann

- **HTTP-Routen puffern den Request-Body**: bis zu 10&nbsp;MB, größere
  Bodies führen zu einem Fehler (`Request body too large`). Die Antwort wird
  gestreamt, ist also nicht auf diese Grenze beschränkt.
- **Kein WebSocket-Durchgriff über HTTP-Routen**: eine HTTP-Route reicht
  keine WebSocket-_Upgrades_ deines lokalen Dienstes durch. Brauchst du das,
  richte stattdessen eine **TCP-Route** für den betroffenen Port ein (siehe
  [Überblick](/tunnel/overview#http-und-tcp-routen)) - die reicht beliebige
  TCP-Bytes 1:1 durch, WebSocket eingeschlossen.

Siehe auch [Fehlerbehebung](/tunnel/troubleshooting) bei Verbindungsproblemen.
