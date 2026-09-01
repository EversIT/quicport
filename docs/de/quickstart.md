# Schnellstart

## 1. Tunnel anlegen und Client starten

1. Öffne [**Dashboard → Tunnel**](https://eversit.de/dashboard/tunnels) und
   klicke auf **Neuen Tunnel erstellen**.
2. Das Dashboard zeigt dir sofort:
   - deinen **Verbindungstoken** (nur **einmal** sichtbar - kopiere ihn dir,
     bevor du den Dialog schließt; verloren geht er nicht, du kannst im
     Dashboard jederzeit über **Token erneuern** einen neuen erzeugen),
   - den passenden `docker run`-Befehl, fertig mit dem Token befüllt.
3. Führe den Befehl aus:

   ```bash
   docker run -d --restart unless-stopped \
     --name eversit-tunnel \
     -e TUNNEL_TOKEN=dein-token \
     -e TUNNEL_SERVER_URL=wss://tunnel.eversit.de \
     eversit/tunnel-client
   ```

4. Logs prüfen:

   ```bash
   docker logs -f eversit-tunnel
   ```

   Bei erfolgreicher Verbindung siehst du `[tunnel-client] connected`.

Der Tunnel läuft jetzt, hat aber noch keine Route - er leitet noch nichts
weiter. Ein Tunnel ist eine einzelne Verbindung/ein einzelner Container; wie
viele Subdomains er bedient, bestimmst du im nächsten Schritt im Dashboard,
ohne den Client neu zu starten.

## 2. Route hinzufügen

1. Klicke am Tunnel auf **Route hinzufügen**.
2. Wähle eine deiner Domains aus (nur Domains, die bei Eversit registriert
   sind, stehen zur Auswahl), vergib eine Subdomain (z. B. `test`) und gib
   das **Ziel beim tunnel-client** an - die Adresse, an die er ankommende
   Anfragen für diese Subdomain weiterleiten soll, z. B.
   `http://localhost:3000`.
3. Das Dashboard legt automatisch einen `CNAME`-Eintrag in der DNS-Zone
   deiner Domain an, der auf unseren Tunnel-Server zeigt - du musst dafür
   nichts manuell einstellen (siehe
   [Überblick](/tunnel/overview#wie-die-domain-ins-spiel-kommt)).

::: warning Zieladresse hängt davon ab, _wo_ der tunnel-client läuft
Läuft der tunnel-client selbst per Docker, ist `localhost` aus seiner Sicht
der **Container**, nicht dein Host-Rechner. Trage als Ziel z. B.
`http://host.docker.internal:3000` ein, wenn dein Dienst direkt auf dem
Host läuft. Details und weitere Fälle (Linux, Docker Compose, Dienst im
eigenen Container) unter
[tunnel-client konfigurieren](/tunnel/client-config#zieladresse-und-docker-netzwerke).
:::

Wiederhole diesen Schritt für jede weitere Subdomain, die derselbe Tunnel
bedienen soll - auch auf unterschiedlichen Domains und mit unterschiedlichen
Zielen möglich.

## 3. Prüfen, ob es funktioniert

Ruf `https://test.meine-domain.de` auf (ggf. ein paar Minuten warten, bis
der DNS-Eintrag propagiert ist) - die Anfrage landet bei der Adresse, die du
als Ziel eingetragen hast.

Alle Details zum Client stehen unter
[tunnel-client konfigurieren](/tunnel/client-config). Bei Problemen hilft
[Fehlerbehebung](/tunnel/troubleshooting) weiter.
