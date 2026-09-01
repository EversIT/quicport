# Fehlerbehebung

## `TUNNEL_TOKEN is required`

Der Client wurde ohne `TUNNEL_TOKEN` gestartet. Setze die Umgebungsvariable
mit dem Token aus dem [Dashboard](https://eversit.de/dashboard/tunnels)
(siehe [Schnellstart](/tunnel/quickstart)).

## Verbindung wird sofort mit Code `4003` getrennt

```
[tunnel-client] disconnected (4003 Invalid token), reconnecting in 3s...
```

Der Token ist ungültig, wurde gelöscht oder zwischenzeitlich erneuert. Öffne
den Tunnel im Dashboard und erzeuge über **Token erneuern** einen neuen
Token - der alte wird dabei ungültig, unabhängig davon, ob er gerade benutzt
wird.

## Verbindung wird mit Code `4009` getrennt

```
[tunnel-client] disconnected (4009 Replaced by a new connection), reconnecting in 3s...
```

Ein zweiter tunnel-client hat sich mit demselben Token verbunden und deine
Verbindung ersetzt (siehe
[Eine aktive Verbindung pro Tunnel](/tunnel/client-config#was-der-tunnel-noch-nicht-kann)).
Prüfe, ob der Client irgendwo doppelt läuft (z. B. einmal manuell im
Terminal, einmal als systemd-Dienst oder Docker-Container).

## Deine Domain zeigt noch nicht auf den Tunnel

Direkt nach dem Anlegen einer Route kann es ein paar Minuten dauern, bis der
automatisch gesetzte `CNAME`-Eintrag propagiert ist (abhängig vom DNS-Cache
deines Providers/Rechners). Prüfen mit:

```bash
dig CNAME test.meine-domain.de
```

Zeigt das noch nach 15-30 Minuten auf nichts, prüfe im Dashboard, ob die
Route wirklich angelegt wurde, und wende dich sonst an den
[Support](https://eversit.de/dashboard/support).

## Aufrufe der Tunnel-Adresse liefern `502 Tunnel is not connected`

Der Tunnel-Server hat für diesen Hostnamen aktuell keine aktive
Client-Verbindung mit einer passenden Route. Prüfe:

1. Wurde für diese Subdomain überhaupt eine Route angelegt? (Dashboard →
   Tunnel → am richtigen Tunnel nachsehen)
2. Läuft der tunnel-client, der diese Route trägt, bei dir überhaupt?
   (`docker logs -f eversit-tunnel` bzw. `journalctl -u eversit-tunnel.service`
   ohne Docker)
3. Zeigt das Log `[tunnel-client] connected`? Falls nicht, siehe die
   Abschnitte oben.
4. Ist dein Rechner/Netzwerk gerade offline oder im Standby?

## Aufrufe liefern `504 Tunnel client timed out`

Der tunnel-client konnte die konfigurierte Zieladresse nicht innerhalb von
30 Sekunden erreichen oder sie hat nicht geantwortet. Prüfe im Dashboard das
**Ziel** der Route und ob der Dienst von dort aus erreichbar ist (siehe auch
[Zieladresse und Docker-Netzwerke](/tunnel/client-config#zieladresse-und-docker-netzwerke)

- ein falsches Ziel äußert sich meist eher als `ECONNREFUSED`, s.u.; ein
  Timeout deutet eher auf eine hängende Anfrage im Zieldienst selbst hin).

## `Local service unreachable: connect ECONNREFUSED`

Das im Dashboard eingetragene **Ziel** der Route zeigt auf eine
Adresse/einen Port, auf dem aus Sicht des tunnel-client gerade nichts
lauscht. Prüfe:

- Läuft dein Zieldienst überhaupt?
- Stimmt Adresse/Port im Dashboard mit dem tatsächlichen Dienst überein?
- Läuft der tunnel-client per Docker, ist das oft ein
  Docker-Netzwerk-Problem: `localhost` aus Sicht des Containers ist nicht
  `localhost` auf deinem Host. Siehe
  [Zieladresse und Docker-Netzwerke](/tunnel/client-config#zieladresse-und-docker-netzwerke).

## Große Uploads/Downloads schlagen fehl

Der Tunnel puffert Anfragen und Antworten aktuell vollständig im Speicher,
begrenzt auf 10&nbsp;MB je Richtung (siehe
[Was der Tunnel (noch) nicht kann](/tunnel/client-config#was-der-tunnel-noch-nicht-kann)).
Größere Dateien lassen sich damit aktuell nicht zuverlässig durch den Tunnel
übertragen.

## Weiterhin Probleme?

Wende dich mit den Log-Ausgaben des tunnel-client an den
[Support](https://eversit.de/dashboard/support).
