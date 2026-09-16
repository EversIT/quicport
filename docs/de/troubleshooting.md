# Fehlerbehebung

## `A connection token is required`

Der Client wurde ohne Token gestartet. Setze die Umgebungsvariable
`TUNNEL_TOKEN` oder starte mit `--token dein-token` - Token aus dem
[Dashboard](https://eversit.de/dashboard/tunnels) (siehe
[Schnellstart](/tunnel/quickstart)).

## Verbindung wird sofort mit Code `4003` getrennt

```
2026-01-01T12:00:00Z ERR connection error connection=... error=handshake rejected: Invalid token
```

Der Token ist ungültig, wurde gelöscht oder zwischenzeitlich erneuert (oder
der Account ist gesperrt). Öffne den Tunnel im Dashboard und erzeuge über
**Token erneuern** einen neuen Token - der alte wird dabei ungültig,
unabhängig davon, ob er gerade benutzt wird. Der Client versucht danach alle
3 Sekunden automatisch erneut, sich zu verbinden - du musst ihn nach dem
Token-Wechsel neu starten.

## Deine Domain zeigt noch nicht auf den Tunnel

Direkt nach dem Anlegen einer HTTP-Route kann es ein paar Minuten dauern,
bis der automatisch gesetzte `CNAME`-Eintrag propagiert ist (abhängig vom
DNS-Cache deines Providers/Rechners). Prüfen mit:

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
   (`docker logs -f eversitd` bzw. `journalctl -u eversit-tunnel.service`
   ohne Docker)
3. Zeigt das Log eine Zeile wie `INF Registered tunnel connection
connection=1822c471 protocol=quic`? Falls nicht, siehe die Abschnitte oben.
4. Ist dein Rechner/Netzwerk gerade offline oder im Standby?

## Aufrufe liefern `504 Tunnel client timed out`

Der tunnel-client konnte die konfigurierte Zieladresse nicht innerhalb von
30 Sekunden erreichen oder sie hat nicht geantwortet. Prüfe im Dashboard das
**Ziel** der Route und ob der Dienst von dort aus erreichbar ist (siehe auch
[Zieladresse und Docker-Netzwerke](/tunnel/client-config#zieladresse-und-docker-netzwerke)

- ein falsches Ziel äußert sich meist eher als `Local service unreachable`,
  s. u.; ein Timeout deutet eher auf eine hängende Anfrage im Zieldienst
  selbst hin).

## `Local service unreachable: ...`

Das im Dashboard eingetragene **Ziel** der Route zeigt auf eine
Adresse/einen Port, auf dem aus Sicht des tunnel-client gerade nichts
lauscht. Prüfe:

- Läuft dein Zieldienst überhaupt?
- Stimmt Adresse/Port im Dashboard mit dem tatsächlichen Dienst überein?
- Läuft der tunnel-client per Docker, ist das oft ein
  Docker-Netzwerk-Problem: `localhost` aus Sicht des Containers ist nicht
  `localhost` auf deinem Host. Siehe
  [Zieladresse und Docker-Netzwerke](/tunnel/client-config#zieladresse-und-docker-netzwerke).

## Große Uploads schlagen fehl

Eine HTTP-Route puffert die Anfrage (Request-Body) aktuell vollständig im
Speicher, begrenzt auf 10&nbsp;MB (siehe
[Was der Tunnel (noch) nicht kann](/tunnel/client-config#was-der-tunnel-noch-nicht-kann)).
Für größere Uploads oder Protokolle, die nicht ins HTTP-Schema passen
(WebSocket, beliebiges TCP), richte stattdessen eine **TCP-Route** ein.

## Weiterhin Probleme?

Wende dich mit den Log-Ausgaben des tunnel-client an den
[Support](https://eversit.de/dashboard/support).
