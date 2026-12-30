+++
title = "Flottendienste"
description = "Die ems-Flottendienste für Strompreise, Wetter, Zählerhistorie, Abrechnung, Gateway-Registrierung, Betreiber-Monitoring und Haushaltsportal, mit Einrichtung."
weight = 15

[extra]
group = "Integration and operations"
+++

Die ems-Flottendienste liefern Marktdaten, führen Aufzeichnungen und geben Betreibern und Haushalten einen Überblick über viele Gateways. Keiner davon ist für die Steuerung nötig: Ein Haushalts-Gateway (`hemsd`) setzt seine Grenzen nach § 14a und § 9 EEG ohne Verbindung zur Flotte durch. Installiere nur die Dienste für die Daten, die du liefern, aufbewahren oder zusammenfassen musst. Jeder bringt in seinem Verzeichnis unter [`services/`](https://github.com/hupe1980/ems/tree/main/services) eine Beispielkonfiguration mit.

| Dienst | Wofür | Umfang |
|---|---|---|
| `tariffd` | Day-Ahead-Preise, CO₂-Intensität und veröffentlichte Zeitfenster der Netzentgelte nach Modul 3 | Öffentliche Marktdaten |
| `forecastd` | Wetter in Viertelstunden und eine Erzeugungsschätzung für einen konfigurierten Standort | Wetter für einen konfigurierten Standort |
| `histd` | Zählerregister, Nachweise zur Netzsteuerung, Abrechnung und Löschung | Ein berechtigter Haushaltsstandort |
| `fleetd` | Registrierung, angebotene und laufende Konfiguration, signierte Releases und der Betreiberarbeitsplatz | Der Mandant der Betreiber-Zugangsdaten |
| `portald` | Energiehistorie und Ladebelege des Haushalts | Der angemeldete Haushalt |
| `obsd` | Signierte Tagesberichte, Prognosequalität und Betriebsvorfälle | Berechtigter meldender Standort oder Betreiber |
| `agentd` | Beratende Auswertungen über freigegebene Dienste | Vorschläge zur Prüfung |

## `tariffd` – der Preis-Stack {#tariffd-the-price-stack}

`tariffd` liefert die Marktpreise, gegen die ein Gateway plant. Nutze `GET /v1/prices` für ein Zeitfenster und `GET /v1/prices/coverage`, um zu sehen, wie viel davon bepreist ist. Die CO₂-Intensität liegt unter `/v1/carbon`, die betreiberspezifischen Modul-3-Zeitfenster unter `/v1/modul3` und `/v1/modul3/{netzbetreiber}`. Das Gateway kombiniert diese Daten mit seinem eigenen Endkundenvertrag. Ein fehlender Großhandelspreis und ein Preis von null führen zu unterschiedlichen Abrechnungsergebnissen, deshalb meldet der Dienst nie das eine als das andere.

Führe `tariffd check --config tariffd.toml` aus, um jede konfigurierte Quelle einmal abzufragen und zu sehen, was sie antwortet. [Quellen und Tokens](@/docs/tariffs.de.md#market-sources-and-units).

## `forecastd` – Wetter- und Erzeugungsprognosen {#forecastd-weather-and-production-forecasts}

`forecastd` liefert Wetter in Viertelstunden unter `/v1/weather/{location}` und eine Erzeugungsschätzung unter `/v1/production/{location}`. Das Haushalts-Gateway fragt nur das Wetter ab und modelliert seine eigene PV-Anlage aus der Ausrichtung des Standorts, der installierten Wechselrichterleistung und lokalen Messungen. [Prognosen im Haushalt](@/docs/forecasting.de.md).

## Standorthistorie und Abrechnung {#site-history-and-settlement}

`histd` ist der Historian: Er speichert für jeden Standort getrennt die Netzereignisse nach § 14a und die Zählerregister in Viertelstunden. Zugangsdaten eines Standorts dürfen nur diesen Standort beschreiben.

| Route | Antwortet mit |
|---|---|
| `GET /v1/sites/{site}/quarter-hours` | Den empfangenen Registern |
| `GET /v1/sites/{site}/nachweis` | Dem Steuerungsnachweis: wann eine Reduzierung ankam und was das Gateway beobachtet hat |
| `GET /v1/sites/{site}/mispel` | Der Abrechnung über einen Abrechnungszeitraum nach der angemeldeten Methode des Standorts |
| `POST /v1/sites/{site}/erasure` | Löscht die Aufzeichnungen des Haushalts |

Die Abrechnung braucht die angemeldete Methode des Standorts, vollständige Mengen und die geltenden Preise. Gemessene Energie bleibt erhalten, wenn Preisdaten fehlen. Eine MiSpeL-Abrechnung mit fehlenden Viertelstunden wird mit HTTP 422 abgelehnt. [Netzregeln](@/docs/grid-rules.de.md).

### Späte Korrekturen und reproduzierbare Abrechnungen {#late-corrections-and-reproducible-settlements}

Ein Register trägt drei Zeiten: den Beginn seines Messintervalls, die Revisionszeit des Gateways (`recorded_at` im POST-Body) und den Zeitpunkt, zu dem der Historian es angenommen hat. Wenn sich ein Gateway wieder verbindet und eine späte Korrektur sendet, ändert sich die aktuelle Abrechnung. Um später dieselben Registerversionen abzurufen, speichere den `as_of`-Wert der Abrechnung und gib ihn wieder mit. Der Dienst liefert bei jeder Anfrage seinen tatsächlich verwendeten Stichtag zurück, auch bei der ersten. Ein fehlender oder in der Zukunft liegender Stichtag verwendet die Uhr der Datenbank.

Wiederhole eine verlorene Bestätigung mit der ursprünglichen Revisionszeit. HTTP 409 bedeutet, dass diese Revision bereits mit anderen Werten existiert, und der gesamte Stapel wird abgelehnt. [Historian-README](https://github.com/hupe1980/ems/tree/main/services/histd).

### Registerspeicher {#register-storage}

Konfiguriere `[register_meters.<site>]` vor der ersten Übermittlung mit der Marktlokation (`malo`) und dem verantwortlichen Marktteilnehmer (`operator`). Für diesen Standort hält `histd` die Register in der PostgreSQL-Hot-Tier von MeterStore für Aufnahme, Abrechnung und historische Exporte. Der Historian stempelt jede angenommene Revision: Eine Korrektur wird ab dem Zeitpunkt ihres Eingangs sichtbar, und frühere Exporte behalten ihre ursprünglichen Werte. Prüfe das lokal mit `just histd-registers`.

### Einen Haushalt löschen {#erase-a-household}

Ein Betreiber löscht die Aufzeichnungen eines Haushalts mit `POST /v1/sites/{site}/erasure`, wofür er die Berechtigung `hems.erasure.write` braucht. Der Historian löscht die Viertelstunden und Register des Haushalts, behält die Steuerungsereignisse nach § 14a bis zum Ablauf ihrer Aufbewahrungsfrist und antwortet mit einer `erasure@1`-Mitteilung, die das festhält. Konfigurierte Abonnenten erhalten die Mitteilung als signiertes CloudEvent. Löschungen werden außerdem in ein Journal außerhalb der Datenbank geschrieben und bei jedem Start erneut angewendet, sodass das Wiederherstellen eines Backups einen gelöschten Haushalt nicht zurückbringt. [Einen Haushalt löschen](https://github.com/hupe1980/ems/tree/main/services/histd#erase-a-household).

## Flottenverwaltung und Monitoring {#fleet-administration-and-monitoring}

`fleetd` registriert Gateways und hält zwei Konfigurationen auseinander: die, die er einem Gateway anbietet, und die, die das Gateway als laufend meldet. Betreiber arbeiten in seinem Arbeitsplatz unter `/desk`.

Melde dich mit dem Konto deiner Organisation an (wie die Anmeldung bereitgestellt wird, steht unter [Haushaltsportal](#household-portal)). Filtere auf Standorte, die Aufmerksamkeit brauchen, oder suche nach dem Standortnamen; der Link zum Arbeitsplatz behält Suche, Status und Seite, sodass eine Kollegin mit Zugriff dieselbe Ansicht sieht. Klappe einen Standort auf und wähle **Feeder reading age**, **Report age** oder **Delivery delay**. Jeder Punkt ist eine Rückmeldung zu ihrer Sendezeit in UTC, Quadrate markieren veraltete Messwerte. Ein wachsendes Alter des Feeder-Messwerts bei gleichbleibender Zustellverzögerung deutet auf einen Zähler, der nicht mehr aktualisiert, während das Gateway weiter meldet. Der Arbeitsplatz behält die letzten 32 Rückmeldungen je Standort.

`fleetd` verteilt signierte Release-Manifeste; das Release selbst installierst du über den Installer oder das Betriebssystem. [Vertrauen und Updates](@/docs/security.de.md#release-verification).

<a href="../../../screens/operator-desk.png"><img src="../../../screens/operator-desk.png" width="800" style="max-width:100%;height:auto" loading="lazy" alt="Betreiberarbeitsplatz mit einem Feeder-Messwert, der über aufeinanderfolgende Gateway-Rückmeldungen hinweg veraltet"></a>

### Zählerhistorie untersuchen {#investigate-meter-history}

Öffne **Metered energy**, wähle das Datum, an dem der Zeitraum endet, und wähle 1, 7, 30 oder 90 Tage. Jeder Balken ist eine Viertelstunde Netzaustausch: Netzbezug über null, Einspeisung darunter. Ziehe über eine Woche, um hineinzuzoomen, oder nutze **Peak import** und **Zoom to day**. Der Cursor zeigt beide Richtungen in kWh.

<a href="../../../screens/meter-history.png"><img src="../../../screens/meter-history.png" width="800" style="max-width:100%;height:auto" loading="lazy" alt="Dreißig Tage Netzaustausch mit Lücken in der letzten Woche und dem genauen Messwert beim höchsten Netzbezug"></a>

Wähle **First gap**, um einen fehlenden Messwert zu finden, und **Open meter day**, um die gewählte Viertelstunde in den Fokus zu holen. Mit den Pfeiltasten gehst du durch benachbarte Messwerte, oder du öffnest die Tabelle für genaue kWh-Werte und Berliner Zeiten mit ihrem UTC-Versatz. **Return to range** stellt den vorherigen Zoom und die vorherige Viertelstunde wieder her.

<a href="../../../screens/metered-energy.png"><img src="../../../screens/metered-energy.png" width="800" style="max-width:100%;height:auto" loading="lazy" alt="Zählertag im Betreiberarbeitsplatz mit Balken für Netzbezug und Einspeisung und einer Lücke in den Messwerten am Morgen"></a>

### Tagesberichte und Flottenübersichten {#day-reports-and-fleet-summaries}

`obsd` nimmt den Tagesbericht eines Haushalts nur mit gültiger Signatur an. Der Bericht benennt seinen Haushalt über die `[site] id` des Gateways, die der Standort sein muss, zu dem der Signaturschlüssel gehört. Flottenübersichten führen Ergebniszahlen neben Durchschnittswerten, weil eine einzige verpasste Reduzierung untersucht werden muss, auch wenn der Flottendurchschnitt gut aussieht. Abdeckung und fehlende Mengen entscheiden, welche Standorte in eine Kosten- oder Prognosekennzahl eingehen. [Agenten und MCP](@/docs/agents.de.md).

### Eine Update-Probe für Gateways prüfen {#review-a-gateway-update-rehearsal}

Führe `just canary-trial` aus, um ein Update an einer Wegwerf-Flotte aus 100 simulierten Gateways zu proben. Der Betreiberarbeitsplatz zeigt den gewählten Canary, seinen verifizierten Kandidaten und den Build, der nach dem Neustart Bereitschaft gemeldet hat. Eine Bereitschaftsmeldung verfällt nach 120 Sekunden. Solange der Canary ein gesundes Gateway ist, das noch den vorherigen Build ausführt, bleibt der nächste simulierte Standort zurückgestellt.

<a href="../../../screens/update-rehearsal.png"><img src="../../../screens/update-rehearsal.png" width="800" style="max-width:100%;height:auto" loading="lazy" alt="Betreiberarbeitsplatz mit Kandidaten-Digest, laufendem Build und Bereitschaft eines simulierten Gateways"></a>

## Haushaltsportal {#household-portal}

`portald` zeigt einem Haushalt unter `/portal` seine eigene Energiehistorie und seine Ladebelege. Haushalte melden sich mit ihrem eigenen Konto an. Im Produktivbetrieb liegen `/portal` und `/desk` hinter einem OAuth2 Proxy, der die Anmeldung über OpenID Connect (OIDC) übernimmt und jede verifizierte Identität auf Zugangsdaten eines Haushalts oder Betreibers abbildet, sodass der Browser nie ein API-Token hält. [Browser-Anmeldung konfigurieren](https://github.com/hupe1980/ems/tree/main/deploy/oidc).

Wähle **Grid import**, **Grid export** oder **Generation** und einen Zeitraum von 7 oder 30 Tagen, der mit dem neuesten Bericht endet. Wähle ein Datum für seinen Messwert, oder springe zum Tag mit dem höchsten gemeldeten Wert oder zur neuesten Lücke. Die Skala bleibt fest, wenn du innerhalb eines Zeitraums die Größe wechselst. **No report** markiert einen fehlenden Tag. Öffne **Daily readings** für die zugrunde liegenden kWh-Werte.

### Abfahrtsbeleg des Haushalts {#household-departure-receipt}

Der Beleg vergleicht, was ein Haushalt angefordert hat, mit dem, was das Auto bekommen hat. Im Referenzhaushalt sind 6,00 kWh angefordert; schließt der Ausgang bei 4,75 kWh geliefert, zeigt das Portal **1.25 kWh short**. Klappe **Outlet meter readings** auf für die Register bei Beginn, Wiederverbindung und Abfahrt, oder lade den Beleg als JSON herunter. Fehlt der Messwert bei der Abfahrt, zeigt der Beleg, was bei der Wiederverbindung bestätigt wurde. [Eine Abfahrt proben](https://github.com/hupe1980/ems/tree/main/services/portald).

<a href="../../../screens/household-portal.png"><img src="../../../screens/household-portal.png" width="560" style="max-width:100%;height:auto" loading="lazy" alt="Haushaltsportal mit einer Woche Energiehistorie und einem Ladebeleg, dem 1,25 kWh fehlen"></a>

## Die Flotte lokal ausführen {#run-the-fleet-locally}

```sh
just fleet-demo
```

Die Demo startet einen Wegwerf-Container mit PostgreSQL und den `obsd`-Collector auf Loopback, erzeugt einen Signaturschlüssel für den Haushalt und übermittelt einen signierten Tag aus dem Gateway-Simulator. Sie prüft, dass der Haushalt in der Flottenansicht erscheint, und entfernt die Datenbank beim Beenden.

Für eine dauerhafte Installation startest du jeden Daemon aus seiner Beispielkonfiguration und konfigurierst seinen Speicher und seine Zugangsdaten. Secret-Referenzen wie `env:EMS_OBSD_SECRET_REFERENCE_HOUSEHOLD` benennen eine Umgebungsvariable, die der Prozess beim Start liest. [Secrets und Transport](@/docs/security.de.md#secrets-and-transport).

## Health-Probes und Metriken {#health-probes-and-metrics}

Jeder Flotten-Daemon liefert `/livez`, um einen hängenden Prozess zu erkennen, `/readyz`, um seine Abhängigkeiten zu prüfen, und `/metrics` für die Prometheus-Reihen `ems_`. Setze `[service].operations`, um sie auf einem eigenen Listener anzubieten (die Beispiele nutzen den API-Port plus eins); der öffentliche Port beantwortet sie dann nicht. Ein lebender Prozess kann trotzdem Anfragen ablehnen, solange seine Datenbank nicht erreichbar ist, was `/readyz` meldet. [Einen Dienst auf der Shell schreiben](@/docs/service-shell.de.md#health-probes).
