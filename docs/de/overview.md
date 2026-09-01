# Tunnel: Überblick

Der Eversit-Tunnel macht Dienste, die bei dir lokal laufen (auf deinem PC,
Raspberry Pi, NAS oder in deinem Heimnetz), unter Subdomains **deiner
eigenen, bei uns verwalteten Domain** erreichbar - z. B.
`test.meine-domain.de` - ganz ohne Port-Forwarding im Router, ohne feste IP
und ohne offene Firewall-Regeln.

Das Prinzip ist dasselbe wie bei Cloudflare Tunnel: nicht die Außenwelt baut
eine Verbindung zu dir auf, sondern **du** baust eine ausgehende Verbindung
zu unserem Tunnel-Server auf. Eingehende Anfragen an deine Tunnel-Adressen
werden über diese Verbindung zu dir durchgereicht.

## Tunnel und Route sind zweierlei

Ein **Tunnel** ist die Verbindung selbst - ein laufender tunnel-client, ein
Token. Eine **Route** ist eine Subdomain, die diesem Tunnel zugewiesen ist
und an eine bestimmte Adresse in deinem Netzwerk weiterleitet. Ein einzelner
Tunnel kann beliebig viele Routen tragen:

```
Tunnel "Zuhause" (ein tunnel-client, ein Token)
├─ Route: app.meine-domain.de   → http://localhost:3000
├─ Route: api.meine-domain.de   → http://localhost:4000
└─ Route: admin.andere-domain.de → http://192.168.1.50:8080
```

Du musst dafür nicht mehrere Container/Prozesse starten - **ein**
tunnel-client bedient alle seine Routen gleichzeitig. Welche Subdomain
wohin weiterleitet, ist reine Server-Konfiguration (im Dashboard
eingestellt) - der Client selbst weiß nichts davon, bis eine Anfrage
hereinkommt und ihm sagt, wohin sie soll.

```
Internet → app.meine-domain.de ─┐
           api.meine-domain.de ─┼→ Tunnel-Server ⇠⇢ tunnel-client ─┬→ localhost:3000
                                 │  (kennt Route → Ziel-Adresse,     ├→ localhost:4000
                                 │   verbindet passenden Tunnel)     └→ 192.168.1.50:8080
                     (DNS: CNAME auf uns,
                      pro Route automatisch gesetzt)
```

## Die zwei Komponenten

- **Tunnel-Server** - betreiben wir. Nimmt Anfragen für alle bei uns
  eingerichteten Routen entgegen, findet die passende, gerade verbundene
  tunnel-client-Verbindung und leitet die Anfrage inklusive Zieladresse an
  sie weiter.
- **tunnel-client** - läuft bei dir, z. B. als Docker-Container. Baut die
  Verbindung zum Tunnel-Server auf und leitet jede ankommende Anfrage an die
  vom Server mitgeschickte Zieladresse weiter - er braucht dafür keine
  eigene Konfiguration der Routen.

## Wie die Domain ins Spiel kommt

Eine Route gehört immer zu einer **Subdomain einer deiner eigenen
Domains**, nicht zu einer festen Eversit-Adresse. Wenn du im
[Dashboard](https://eversit.de/dashboard/tunnels) einem Tunnel eine Route
für z. B. Subdomain `test` auf Domain `meine-domain.de` hinzufügst,
passiert automatisch:

1. Wir legen in der DNS-Zone von `meine-domain.de` einen `CNAME`-Eintrag
   `test` an, der auf unseren Tunnel-Server zeigt.
2. Die Route wird dem Tunnel zugeordnet, zusammen mit der Zieladresse, die
   du angegeben hast (z. B. `http://localhost:3000`).
3. Ist der tunnel-client verbunden, ist dein lokaler Dienst sofort unter
   `https://test.meine-domain.de` erreichbar.

Du musst dafür **nichts manuell in der DNS-Verwaltung einstellen** - das
übernimmt das Dashboard für dich. Voraussetzung ist nur, dass die Domain bei
Eversit registriert ist (eigene Domain-Registrierung oder Transfer zu uns).

## Was du brauchst

1. Einen Tunnel im [Dashboard](https://eversit.de/dashboard/tunnels)
   angelegt und mindestens eine Route zugewiesen (siehe
   [Schnellstart](/tunnel/quickstart)) - dafür brauchst du eine Domain bei
   Eversit.
2. Docker (empfohlen) oder Node.js 20+ auf dem Rechner, auf dem der
   tunnel-client laufen soll.
3. Für jede Route einen lokal erreichbaren Dienst, den du veröffentlichen
   willst (z. B. ein Webserver auf Port 3000).

## Grenzen der aktuellen Version

- Anfragen werden vollständig gepuffert (kein Streaming) - für normale
  Webseiten/APIs unproblematisch, für sehr große Uploads/Downloads (aktuell
  über 10&nbsp;MB) oder für WebSocket-Verbindungen _durch_ den Tunnel
  hindurch (noch) nicht geeignet.
- Ein Tunnel läuft immer nur mit einer aktiven `tunnel-client`-Verbindung
  gleichzeitig - verbindet sich ein zweiter Client mit demselben Token,
  ersetzt er die alte Verbindung (und damit alle ihre Routen).
- Der DNS-Eintrag wird beim Anlegen einer Route automatisch gesetzt, kann
  aber je nach DNS-Cache bis zu ein paar Minuten brauchen, bis er überall
  gilt.

Weiter geht's mit dem [Schnellstart](/tunnel/quickstart).
