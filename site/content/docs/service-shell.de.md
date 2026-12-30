+++
title = "Einen Dienst auf der Shell schreiben"
description = "Baue einen Rust-Daemon auf ems-service, der Shell aller ems-Dienste: Konfiguration per TOML und Umgebung, Health-Probes, Metriken, MCP, Webhooks, Shutdown."
weight = 19

[extra]
group = "Integration and operations"
+++

`ems-service` ist das Rust-Crate, auf dem jeder ems-Daemon aufbaut, und du kannst darauf auch einen eigenen Dienst bauen. Es übernimmt, was sich in jedem Daemon wiederholt – Konfiguration, Logging, Health-Probes, Prometheus-Metriken, Authentifizierung der Aufrufer, einen MCP-Endpunkt und geordnetes Herunterfahren – und weiß nichts über Energie. Es baut auf axum und tokio auf:

```toml
[dependencies]
ems-service = "0.23"
axum = "0.8"
tokio = { version = "1", features = ["rt-multi-thread", "macros"] }
serde = { version = "1", features = ["derive"] }
```

## Ein vollständiger Daemon {#a-complete-daemon}

Das Beispiel `minimal` des Crates ist ein ganzer Dienst. Starte es und frage es ab:

```sh
cargo run -p ems-service --example minimal
curl -s localhost:7979/hello      # {"greeting":"hello","ticks":3}
curl -s localhost:7979/readyz     # bereit, sobald die Hintergrundaufgabe gelaufen ist
curl -s localhost:7979/metrics    # Anzahl und Latenz der Anfragen
```

Es geht die fünf Schritte, die jeder Dienst geht:

1. **Einstellungen.** Deine Einstellungs-Struct hält die `ems_service::Settings` der Shell unter `service` und implementiert dafür `AsMut`. `ems_service::load(path, "MINIMAL")` liest die TOML-Datei, falls eine angegeben ist, und wendet dann Überschreibungen aus der Umgebung für die gemeinsamen Felder an, etwa `MINIMAL_LISTEN` und `MINIMAL_LOG_FILTER`. Ein unbekannter Schlüssel ist ein Fehler.
2. **Logging.** `init_tracing(identity!(), filter, json)` startet strukturierte Logs, die das Binary und seine Version nennen.
3. **Health.** `Health::new()` beginnt leer. Markiere jede Abhängigkeit als `bad`, bis sie einmal funktioniert hat, und nach jedem Erfolg als `good`. `/readyz` listet jede Probe mit ihrem Detail und dem Zeitpunkt, zu dem sie zuletzt gut war.
4. **Hintergrundarbeit.** Starte Schleifen mit `health.vital(name, shutdown, task)`. Gerät eine vitale Aufgabe in Panik oder endet sie ungefragt, schlägt `/livez` fehl und der Orchestrator startet den Prozess neu. Eine Aufgabe, die endet, weil das Herunterfahren angefordert wurde, zählt nicht als Fehler.
5. **Ausliefern.** `Server::new(identity, settings.service, health, router)` fügt `/livez`, `/readyz`, `/version` und `/metrics` hinzu. Ohne `operations`-Listener werden sie in deinen Router gemischt, und `Server::new` bricht mit einer Panic ab, wenn dein Router eine davon schon definiert. So kann ein Dienst seine eigene Probe nicht verdecken. `run_until(shutdown)` bindet, liefert aus und lässt offene Anfragen innerhalb von `shutdown_grace_s` auslaufen.

## Konfiguration {#configuration}

Die Einstellungen der Shell stehen unter `[service]` in der TOML-Datei deines Daemons.

| Schlüssel unter `[service]` | Standard | Bedeutung |
|---|---|---|
| `listen` | `127.0.0.1:8080` | Die eigene Adresse des Dienstes. Standardmäßig Loopback, damit das Freigeben eines Dienstes eine ausdrückliche Einstellung ist. |
| `operations` | keine | Eine eigene Klartext-HTTP-Adresse für `/livez`, `/readyz`, `/version` und `/metrics`. Ist sie gesetzt, beantwortet der öffentliche Port diese nicht. |
| `log_filter` | `info` | Filtersyntax von `tracing`. |
| `log_json` | `false` | JSON-Logs für einen Collector. |
| `shutdown_grace_s` | `20` | Sekunden zum Auslaufen, bevor Verbindungen getrennt werden. Passe den Wert an die Karenzzeit deines Orchestrators an. |
| `[service.http]` | Wurzelzertifikate der Plattform | Timeouts und Vertrauensanker für ausgehende Aufrufe über `ems_service::http::client`. |

Verweise auf Geheimnisse, statt sie in die Datei zu schreiben: `"env:MY_TOKEN"` liest eine Umgebungsvariable und `"file:/run/secrets/token"` eine eingehängte Datei. Ein Verweis, der sich nicht auflösen lässt, stoppt den Dienst beim Start; er fällt nie auf den wörtlichen Text zurück. Geheimnisse erscheinen in Logs und Debug-Ausgaben als `<redacted>`.

## Health-Probes {#health-probes}

Richte die Liveness-Prüfung des Orchestrators auf `/livez` und seine Readiness-Prüfung auf `/readyz`, und halte die beiden auseinander. Ein Ausfall vorgelagerter Dienste macht einen Dienst nicht bereit, während seine Wiederholungsschleife noch gesund ist; ein Neustart würde dann nur die Erholung unterbrechen. Ist `operations` gesetzt, gib dem Orchestrator und dem Metrik-Scraper diese Adresse und halte sie aus dem öffentlichen Netz heraus.

## Authentifizierung, MCP, Webhooks und Datenbanken {#authentication-mcp-webhooks-and-databases}

- **Aufrufer.** `Credentials` ordnet Bearer-Tokens einer `Authority` zu: einem Subjekt, seinen Fähigkeiten und den Standorten, die es sehen darf. In einem Handler löst `credentials.authority_in(header)` den `Authorization`-Header auf, und `authority.may_read(site)` beantwortet die Frage für einen Standort.
- **Agenten.** `mcp::router` hängt einen Model-Context-Protocol-Server (MCP) unter `/mcp` auf demselben Port ein, hinter denselben Zugangsdaten, damit Sprachmodell-Clients deine Tools aufrufen können. Jedes Tool muss seine Autonomiestufe deklarieren (`read` oder `propose`), und das Einhängen verweigert ein Tool, das das nicht tut. [Agenten und MCP](@/docs/agents.de.md).
- **Webhooks.** `webhook::sign` und `webhook::verify` setzen Signaturen nach Standard Webhooks über die Nachrichten-ID, den Zeitstempel und die exakten Bytes des Bodys um, mit der Uhr des Aufrufers und einem Fenster von 300 Sekunden. Während einer Schlüsselrotation meldet `verify`, welcher Schlüssel gepasst hat.
- **Updates.** `update` prüft Ed25519-signierte Releases für eine benannte Komponente und signierte Konfigurationen für einen benannten Standort.
- **PostgreSQL** (Feature `postgres`). `Db` ist ein begrenzter Verbindungspool mit Statement-Timeout, einem Verweis auf die Zugangsdaten und einer Readiness-Probe, und `db::migrate` wendet deine Migrationen der Reihe nach an. Das Feature `testkit` ergänzt eine Wegwerf-Datenbank in einem Container für deine eigenen Tests.
- **HTTPS** (Feature `tls`). `Server::with_tls` liefert HTTPS direkt aus, für einen Dienst in einem Netz ohne vorgeschalteten Proxy, der TLS terminiert.

Die Shell hat keinen Ereigniskatalog. Um ems-CloudEvents zu senden oder zu empfangen, füge `ems-events` mit dem Feature `envelope` hinzu; [Ereignisse in Rust empfangen](@/docs/api.de.md#receive-events-in-rust) zeigt einen Empfänger.
