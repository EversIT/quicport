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
ältere Anleitungen mit dieser Variable sind veraltet.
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

## Ohne Docker (Node.js direkt)

Falls du kein Docker nutzen willst oder kannst, läuft der tunnel-client auch
als eigenständiges Node.js-Programm - siehe
[Als Dienst betreiben](/tunnel/running-as-a-service) für systemd/NSSM/launchd.

```bash
TUNNEL_TOKEN=dein-token node main.js
```

(`main.js` ist die einzelne, abhängigkeitsfreie Datei, die im
`eversit/eversitd`-Image unter `/app/main.js` liegt - du kannst sie
z. B. mit `docker cp` aus dem Image extrahieren, statt Docker im Dauerbetrieb
zu nutzen. Siehe
[main.js aus dem Docker-Image extrahieren](/tunnel/running-as-a-service#main-js-aus-dem-docker-image-extrahieren).)

## Verhalten bei Verbindungsabbruch

Bricht die Verbindung zum Tunnel-Server ab (z. B. Netzwerkwechsel, Server
neu gestartet), versucht der tunnel-client automatisch alle 3 Sekunden,
sich erneut zu verbinden - du musst ihn dafür nicht neu starten. Mit
`--restart unless-stopped` (siehe oben) startet Docker den Container
zusätzlich automatisch neu, falls der Prozess selbst abstürzt.

## Was der Tunnel (noch) nicht kann

- **Kein Streaming**: Anfragen und Antworten werden vollständig im Speicher
  gepuffert, bis zu 10&nbsp;MB pro Richtung. Größere Bodies führen zu einem
  Fehler (`413`/`Local response body too large`).
- **Kein WebSocket-Durchgriff**: Der Tunnel selbst nutzt WebSocket als
  Transport, reicht aber keine WebSocket-_Upgrades_ deines lokalen Dienstes
  durch den Tunnel weiter - nur normale HTTP-Anfragen/Antworten.
- **Eine aktive Verbindung pro Tunnel**: Verbindet sich ein zweiter
  tunnel-client mit demselben Token, wird die vorherige Verbindung getrennt
  - und mit ihr alle ihre Routen, bis der neue Client verbunden ist.

Siehe auch [Fehlerbehebung](/tunnel/troubleshooting) bei Verbindungsproblemen.
