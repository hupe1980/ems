+++
title = "Referenz der Edge-API"
description = "Die lokale HTTP-API des ems-Haushalts-Gateways: OpenAPI-3.1-Routen, Bearer-Token und Cookie, RFC-9457-Fehler, signierte CloudEvents-Webhooks, Inbetriebnahme."
weight = 18

[extra]
meta_title = "HTTP-API und Webhooks des Energie-Gateways"
group = "Integration and operations"
+++

Das Haushalts-Gateway von ems, `hemsd`, stellt eine lokale HTTP-API bereit, für seine eigene Haushaltsseite und für Integrationen Dritter wie Home Assistant. Ein OpenAPI-3.1-Dokument beschreibt jede Route und jeden Antworttyp; diese Seite erklärt die Zugangsdaten, Fehler, Webhooks und Nachweise, die das Dokument allein nicht erklärt.

Hol das Dokument von einem laufenden Gateway oder gib es aus dem Binary aus. Vergleiche bei HTTPS zuerst den SHA-256-Fingerabdruck des Zertifikats mit dem, den das Gateway beim Start ausgegeben hat, und speichere das Zertifikat dann als `hems.pem`.

```console
$ curl --cacert hems.pem https://hems.local:8080/openapi.json     # laufendes Gateway
$ hemsd openapi > openapi.json                                    # oder aus dem Binary
```

Das Dokument ist außerdem als
[`services/hemsd/openapi.json`](https://github.com/hupe1980/ems/blob/main/services/hemsd/openapi.json)
eingecheckt, und der Build schlägt fehl, wenn sich eine Route oder ein Antworttyp ändert, ohne dass es mitgeändert wird.

## Einen Ersatz prüfen {#verify-a-replacement}

Ein Ersatz für das Haushalts-Gateway oder den Tarifdienst muss die vier Prüfungen unten bestehen. Jedes Release führt sie auf Linux amd64 und arm64 aus. Im CloudEvent, in seiner Signatur und in seiner Zustellung ist die Ereignis-ID des Senders derselbe Wert.

| Port | Dienst | Beobachtung beim Bestehen |
|---|---|---|
| REST mit OpenAPI | `hemsd` | Der Vertrag listet die Ereignistypen des Gateways. Der Haushaltsstatus verlangt ein Bearer-Token und liefert die Identität des Standorts. |
| CloudEvents 1.0 | `hemsd` | Ein abonnierter Empfänger erhält ein strukturiertes Testereignis von diesem Standort, mit einer Ereignis-ID und einem versionierten Payload-Schema. |
| Standard Webhooks | `hemsd` | Der Empfänger prüft die exakt zugestellten Bytes mit dem einmalig ausgegebenen Schlüssel des Abonnements. Ein Widerruf stoppt weitere Testzustellungen. |
| MCP über HTTP | `tariffd` | Ein authentifizierter Client mit MCP (Model Context Protocol) in Version 2026-07-28 findet den Server, listet die Tools, prüft, dass jedes die Stufe `read` deklariert, und ruft `get_coverage` für vier Viertelstunden auf. Ein leerer Cache ist eine gültige Antwort. |

Jedes veröffentlichte JSON Schema beschreibt die `data` des Ereignisses, und seine `$id` ist die URI, die das Ereignis in `dataschema` trägt. Die Schemas enthalten ihre transitiven Definitionen für die Offline-Nutzung. [Schema des Test-Pings](https://hupe1980.github.io/ems/contracts/events/v1/de.ems.test.ping.json) · [Alle Ereignisverträge des Gateways](https://github.com/hupe1980/ems/tree/main/schemas/events)

**Beide Images proben.** Führe `just interfaces` mit Docker Buildx, einer laufenden Docker Engine und Python 3.11 oder neuer aus. Das Kit startet ein Schatten-Gateway, einen Tarifdienst und einen privaten Callback-Empfänger in einem isolierten Bridge-Netz und hält die vier Ergebnisse sowie die Digests von OCI-Manifest und Konfiguration jedes Images in `target/interfaces/evidence.json` fest.

**Eine andere Implementierung qualifizieren.** Setze aus einem Checkout oder dem entpackten Vertragsbündel des Releases `HEMS_TOKEN` und `MCP_TOKEN` in der Umgebung. Nimm einen autorisierten Testhaushalt mit einem freien Abonnementplatz und gib der Probe eine Adresse in deinem privaten Netz, die das Gateway erreichen kann. Die Probe legt ein vorübergehendes Ping-Abonnement an und widerruft es danach. HTTPS-Endpunkte werden gegen den Vertrauensspeicher des Systems geprüft. Exit-Status null heißt, dass alle vier Prüfungen bestanden sind.

```sh
python3 tools/conformance/probe.py \
  --gateway https://gateway.example --tariff https://tariff.example \
  --callback http://192.168.10.25:8085 --bind 192.168.10.25
```

**Ein Release prüfen.** Lade `ems-interface-contracts.tar.gz` und `interfaces-<arch>.json` herunter. Das Feld `images.<role>.manifest` der Rolle nennt den gemessenen Image-Digest: `ghcr.io/hupe1980/ems-hemsd@sha256:…` oder `ghcr.io/hupe1980/ems-tariffd@sha256:…`. Jeder Versions-Tag deckt beide gemessenen Architekturen ab. Die Images laufen als UID 65532. Hänge die Dienstkonfiguration unter `/etc/ems/<role>.toml` ein und gib dem Gateway ein beschreibbares Volume unter `/var/lib/hemsd`.

## Zugangsdaten {#credentials}

Jede `/v1/`-Route außer der Anmeldung braucht eines von drei Zugangsdaten.

| Zugangsdaten | Sind | Öffnen |
|---|---|---|
| **household** | das eigene Token der Box, beim ersten Start und auf dem Übergabeblatt ausgegeben – als `Authorization: Bearer …` oder als das Session-Cookie, das ein Browser von `POST /v1/session` erhält | alles |
| **household token** | dasselbe Token, aber nur als Bearer: das Cookie wird abgewiesen | das Ersetzen des Tokens und den QR-Code zur Anmeldung |
| **manager** | ein Token, ausgestellt von `PUT /v1/managers/{name}` | Status, Übersteuerungen und S2 – nie die Daten des Haushalts |

Sende das Haushalts-Token als Bearer-Zugangsdaten.

```console
$ curl --cacert hems.pem -H "Authorization: Bearer $HEMS_TOKEN" https://hems.local:8080/v1/status
```

Ein Browser-Client kann das Token gegen ein Session-Cookie tauschen.

```console
$ curl --cacert hems.pem -c jar -H 'Content-Type: application/json' \
    -d "{\"token\":\"$HEMS_TOKEN\"}" https://hems.local:8080/v1/session
$ curl --cacert hems.pem -b jar https://hems.local:8080/v1/home
```

Eine Anfrage, die das Cookie nutzt und etwas ändert, muss `Content-Type: application/json` tragen, was ein seitenübergreifendes Formular nicht senden kann.

## Ablehnungen {#refusals}

Jede Ablehnung unter `/v1/` ist ein Problemdokument nach [RFC 9457](https://www.rfc-editor.org/rfc/rfc9457)
mit dem Medientyp `application/problem+json`. Verzweige anhand von `type`,
das stabil ist, und zeige `detail` an, den Satz, den auch die Haushaltsseite zeigt:

```json
{
  "type": "https://hupe1980.github.io/ems/docs/api/#not-found",
  "title": "There is no such thing on this box",
  "status": 404,
  "detail": "this box does not trust that control box, so there is nothing to forget"
}
```

| `type` | Status | Bedeutet |
|---|---|---|
| <span id="bad-request"></span>`#bad-request` | 400 | Die Box kann die Anfrage nicht lesen – fehlerhaftes JSON, ein Wert, der keine SKI ist |
| <span id="unauthorized"></span>`#unauthorized` | 401 | Keine Zugangsdaten, oder keine, die diese Box ausgestellt hat |
| <span id="forbidden"></span>`#forbidden` | 403 | Diese Zugangsdaten dürfen das nicht – ein Manager auf einer Haushaltsroute, ein Schreibzugriff per Cookie ohne JSON-Body |
| <span id="not-found"></span>`#not-found` | 404 | Keine solche Route, kein solches Gerät, Ziel, Abonnement oder vertraute Steuerbox; ein `DELETE`, bei dem es nichts zu löschen gibt |
| <span id="method-not-allowed"></span>`#method-not-allowed` | 405 | Die Route bietet diese Methode nicht an |
| <span id="conflict"></span>`#conflict` | 409 | Die Box ist nicht in einem Zustand, das zu tun – ein in der Datei gesetztes Token, zu viele Abonnements |
| <span id="too-large"></span>`#too-large` | 413 | Die Antwort wäre zu groß – ein Abschlusscode, der über das hinausgeht, was ein Telefon scannen kann |
| <span id="unsupported-media-type"></span>`#unsupported-media-type` | 415 | Der Body ist kein JSON |
| <span id="unprocessable"></span>`#unprocessable` | 422 | Lesbar, aber nichts, was diese Box tun kann: das falsche Ziel für ein Gerät oder ein Feld, das sie nicht kennt |
| <span id="too-many"></span>`#too-many` | 429 | Zu viele auf einmal |
| <span id="server-error"></span>`#server-error` | 500 | Das Gateway konnte eine gültige Anfrage nicht ausführen |
| <span id="bad-gateway"></span>`#bad-gateway` | 502 | Ein Gerät oder Dienst, den die Box gefragt hat, hat nicht geantwortet |
| <span id="unavailable"></span>`#unavailable` | 503 | Die Box kann das noch nicht beantworten – kein Plan, keine Preise |

Ein `DELETE` antwortet `204`, wenn es etwas entfernt hat, und `404`, wenn es
nichts zu entfernen gab. Routen außerhalb von `/v1/` – die Probes, `/openapi.json` und das
S2-WebSocket-Upgrade – antworten nicht mit Problemdokumenten.

## Routen {#routes}

Diese Tabelle wird aus der Routentabelle des Gateways erzeugt; `cargo xtask check-api` schlägt fehl, wenn sie vom Code abweicht.

<!-- api:begin -->
| Methode | Pfad | Zugangsdaten | Was sie tut |
|---|---|---|---|
| `GET` | `/v1/tariff` | household | Aktueller und nächster signierter Liefervertrag |
| `POST` | `/v1/tariff/preview` | household | Die Datei des Lieferanten prüfen und Unterzeichner, Zeitraum und Preis sichten |
| `PUT` | `/v1/tariff` | household | Genau die gesichteten Bedingungen des Lieferanten annehmen |
| `GET` | `/livez` | none | Ob der Prozess lebt |
| `GET` | `/readyz` | none | Ob die Box steuerbereit ist |
| `GET` | `/version` | none | Name und Version des Daemons |
| `GET` | `/openapi.json` | none | Dieser Vertrag: das OpenAPI-3.1-Dokument, mit dem die Box gebaut wurde |
| `GET` | `/metrics` | none | Prometheus-Metriken |
| `POST` | `/v1/session` | none | Einen Browser anmelden: das Token des Haushalts gegen ein Cookie tauschen |
| `DELETE` | `/v1/session` | none | Einen Browser abmelden |
| `POST` | `/v1/token` | household token | Das Token des Haushalts ersetzen; das alte und jede Anmeldung funktionieren nicht mehr |
| `GET` | `/v1/home` | household | Das Dokument der Haushaltsseite: jetzt, der Plan, Ziele, der letzte Beleg |
| `GET` | `/v1/status` | household or manager | Was die Box tut und was sie nicht sehen kann |
| `POST` | `/v1/goals/{asset}/quote` | household | Ein Ziel bepreisen oder sofortiges Laden gegen die gespeicherte Abfahrt vorab ansehen |
| `PUT` | `/v1/goals/{asset}` | household | Eine Ladung oder Temperatur bis zu einer Uhrzeit anfordern; beantwortet mit einem Urteil |
| `DELETE` | `/v1/goals/{asset}` | household | Ein Ziel zurückziehen |
| `PUT` | `/v1/goals/{asset}/boost` | household | Sofortiges Laden bis zum gespeicherten Auto-Ziel bestätigen |
| `DELETE` | `/v1/goals/{asset}/boost` | household | Das Auto zu seinem Plan zurückführen |
| `GET` | `/v1/overrides` | household or manager | Die geltenden Übersteuerungen |
| `DELETE` | `/v1/overrides` | household or manager | Jede Übersteuerung zurückziehen |
| `PUT` | `/v1/overrides/{asset}` | household or manager | Boost, Pause oder Abwesenheit; der Wächter schränkt es trotzdem ein |
| `DELETE` | `/v1/overrides/{asset}` | household or manager | Eine Übersteuerung zurückziehen |
| `GET` | `/v1/series/{point}` | household | Die eigenen Messungen der Box von `grid` oder einem Gerät |
| `GET` | `/v1/days` | household | Die abgeschlossenen Tage, die die Box aufbewahrt, höchstens neunzig, und ihre Summe |
| `GET` | `/v1/days.csv` | household | Dieselben Tage als CSV |
| `GET` | `/v1/pairing` | household | Die Steuerboxen, denen diese Box vertraut, und die, die anfragen |
| `POST` | `/v1/pairing` | household | Einer Steuerbox anhand ihrer SKI vertrauen |
| `DELETE` | `/v1/pairing/{ski}` | household | Einer Steuerbox nicht mehr vertrauen |
| `POST` | `/v1/pairing/{ski}/refuse` | household | Eine anfragende Steuerbox abweisen |
| `GET` | `/v1/trust` | household | Diagnose für Installateure zu Identität, Geräten und Viertelstundenverlauf |
| `GET` | `/v1/handover` | household | Was das Übergabeblatt druckt: Identitäten und die § 14a-Geräte |
| `GET` | `/v1/commissioning` | household | Der von der Box signierte Inbetriebnahmenachweis: ihre Identität, ihre Steuerbox, ihre § 14a-Geräte |
| `GET` | `/v1/qr/{what}` | household | Ein QR-Code: `ski`, `fingerprint`, `commissioning` oder `signin` (nur Token, nie das Cookie) |
| `GET` | `/v1/commissioning/serial-buses` | household | Lokal bereitgestellte Namen serieller Busse während der Ersteinrichtung auflisten |
| `POST` | `/v1/commissioning/first-meter` | household | Einen Anschlusszähler und optionale beobachtete Anlagen auf einem leeren Standort vorab ansehen |
| `GET` | `/v1/commissioning/transfer` | household | Die Prüfung der Controller-Übergabe lesen |
| `PUT` | `/v1/commissioning/transfer` | household | Eine Übergabe an den Installateur autorisieren oder widerrufen |
| `GET` | `/v1/commissioning/change` | household | Das letzte Ergebnis einer Installation lesen |
| `POST` | `/v1/commissioning/change` | household | Die gesichtete Treibererweiterung aktivieren |
| `POST` | `/v1/discover` | household | Nach SHIP-Knoten suchen, und nach SunSpec-Geräten an benannten privaten Adressen |
| `GET` | `/v1/managers` | household | Die mit dieser Box verbundenen Energiemanager |
| `PUT` | `/v1/managers/{name}` | household | Einen Manager verbinden; liefert sein Token einmal |
| `DELETE` | `/v1/managers/{name}` | household | Die Zugangsdaten eines Managers zurückziehen |
| `GET` | `/v1/push` | household | Der Push-Schlüssel der Box und die abonnierten Browser |
| `POST` | `/v1/push` | household | Einen Browser abonnieren oder ändern, worüber er benachrichtigt wird |
| `DELETE` | `/v1/push` | household | Einen Browser abmelden |
| `POST` | `/v1/push/test` | household | Eine Testbenachrichtigung senden |
| `GET` | `/v1/subscriptions` | household | Die Systeme, denen diese Box ihre Ereignisse mitteilt |
| `POST` | `/v1/subscriptions` | household | Einem weiteren System Bescheid geben: CloudEvents, signiert nach Standard Webhooks |
| `POST` | `/v1/subscriptions/{id}/revoke` | household | Einem System nicht mehr Bescheid geben und vergessen, was ihm noch zustand |
| `POST` | `/v1/subscriptions/{id}/test` | household | Ihm jetzt ein `de.ems.test.ping` senden |
| `GET` | `/v1/deliveries` | household | Die Zustellungen der letzten sieben Tage, neueste zuerst |
| `GET` | `/s2/{asset}` | household or manager | S2 über WebSocket: ein Manager steuert ein Gerät, eingeschränkt durch den Wächter |
<!-- api:end -->

## Werte für den Haushalt {#household-readings}

### Das Home-Dokument {#the-home-document}

`GET /v1/home` ist das Dokument, das die Haushaltsseite darstellt. Jedes gespeicherte Ziel für Auto oder Speicher kommt als Paar: die gespeicherten Einstellungen, dann die Machbarkeitsbewertung. Die Bewertung ist null, solange die dafür nötige Telemetrie des Geräts fehlt. `shadow: true` kennzeichnet ein Gateway, das beobachtet, aber nicht steuert.

Ist `[matter]` konfiguriert, enthält das Dokument `matter` mit Knoten, Endpunkt, vorzeichenbehafteten Watt, Empfangszeit und Status. Die Setup-Karte kennzeichnet einen fehlgeschlagenen Lesevorgang als veraltet, wenn es eine frühere Beobachtung gibt.

### Belege und abgeschlossene Tage {#receipts-and-closed-days}

Der Beleg auf der Startseite und der Verlauf abgeschlossener Tage (`/v1/days`, `/v1/days.csv`) verwenden ganze Wh und Cent.

- `metered_bill` meldet Intervalle im bepreisten, erwarteten und beobachteten Modus. Seine `energy_ct` und `fixed_ct` sind null, wenn sich eine Rechnung nicht berechnen lässt.
- `money` enthält die Wirtschaftlichkeit der Simulation.
- An gemessenen Tagen enthält das nullbare `comparison` die Felder `with_plan_ct`, `without_plan_ct` und `error_ct`, den aufsummierten absoluten Intervallfehler. Die Monatssumme zählt jeden zugeordneten Tag in `eligible_days`; nur Differenzen, die größer als der Fehler sind, zählen zu `conclusive_days` und zur Geldsumme.
- Ist kein Vergleich möglich, kann `comparison_gap` das erste betroffene Beobachtungsintervall in Unix-Sekunden und den Grund angeben. Der simulierte Haushalt kann außerdem Ausschlüsse wegen Fahrzeug, Wärme, Warmwasser, Speicher, Programm oder Netzgrenze melden. Die CSV trägt denselben Zeitpunkt und Grund in `comparison_gap_at_unix_s` und `comparison_gap_reason`.
- Das nullbare `arbitrage` hält Laden aus dem Netz und Entladen in den Haushalt für abgeschlossene Zyklen fest.
- `forecast` meldet den gemessenen Prozentsatz der Erzeugungs- und Lastwerte, die in ihre Prognosebereiche fielen.

### Erster Zähler und Geräteerkennung {#first-meter-and-device-discovery}

Auf einem leeren Gateway prüft `POST /v1/commissioning/first-meter` den Drehstromzähler, den Festpreistarif und den Support-Kontakt. Gib den `host` des Zählers an, und `port` (502 oder 1502) oder `unit` nur, wo sie von den üblichen Werten abweichen. Optionale Einträge `roof` und `storage` verlangen für den Schattenbetrieb einen `external_limit_controller`; ohne `host` sind sie das eigene Gerät des Zählers. Die Antwort enthält das exakte initiale TOML, eine Bestätigungs-ID für den Installations-Endpunkt, `readings` mit dem, was jedes Gerät in diesem Moment misst (`power_w` ist null, wo es nichts gemeldet hat), und `questions` mit dem, was der Haushalt selbst prüfen muss. Ein Gerät, das nicht erkannt wird oder die Anlage nicht veröffentlicht, antwortet mit 422 und dem Grund.

Gib für `POST /v1/discover` die `hosts` an, und `unit` oder `port` (502 oder 1502), wo sie von den üblichen Werten abweichen. Jedes gefundene Gerät trägt seine `address`, `unit` und `identity`; `reads` listet die Anlagen, als die es gelesen werden kann, und `profile` mit `evidence` (`manual` oder `recorded`) nennt das Geräteprofil, das es kennt. Ein noch nicht konfigurierter SunSpec-Wechselrichter mit einem der Modelle 101–103 und 123 kann `review` enthalten: das vorgeschlagene Treiber-TOML, Adresse, Unit und eine nullbare Ablehnung der Konfiguration. Wo Übernehmen verfügbar ist, sende nur den ausgegebenen `proposal` als `{"id":"…"}` an `POST /v1/commissioning/change`. Eine geänderte Datei oder eine unbekannte ID liefert 409. Lies nach dem Wiederverbinden den letzten Beleg mit `GET /v1/commissioning/change`; ein erneuter Versuch mit derselben ID liefert ihr festgehaltenes Ergebnis.

### Übergabe an den Installateur {#installer-handover}

Solange das Gateway beobachtet, kann der Haushalt `GET /v1/commissioning/transfer` lesen und seine aktuelle `id` mit einem booleschen `approve` per `PUT` an dieselbe Route senden. Eine Autorisierung gilt eine Stunde und kann widerrufen werden, bis der Installateur den konfigurierten Controller umstellt und neu startet.

### Diagnose des verdrahteten Wärmezählers {#wired-heat-meter-diagnostics}

Ist ein Wärmezähler konfiguriert, enthält das authentifizierte `GET /v1/trust` den Eintrag `heat_meter` mit dem konfigurierten Hersteller, der achtstelligen ID und der Primäradresse. `delivered_heat_wh` ist ein exakter Dezimal-String, solange `state` den Wert `live` hat. Bei `waiting`, `unavailable`, `wrong_meter` und `invalid_reply` ist es null. `last_read_at` ist die Empfangszeit am Gateway in Unix-Sekunden und bleibt bis zum ersten angenommenen Messwert null.

## Lokaler Leistungsverlauf {#local-power-history}

Frag mit Haushalts-Zugangsdaten eine vollständige Viertelstunde am Netzanschluss ab:

```http
GET /v1/series/grid?from=2026-11-23T10:00:00Z&to=2026-11-23T10:15:00Z&resolution=quarter_hours
```

`at` bezeichnet den Beginn der Viertelstunde. `watts` ist das arithmetische Mittel der Beobachtungen. `min_watts`, `max_watts` und `samples` beschreiben ihren Bereich und ihre Anzahl. Positive Watt bedeuten Netzbezug am Netzanschluss. Eine Viertelstunde ohne Beobachtungen hat keine Zeile. Eine gemessene Null hat eine Zeile.

Bei ausdrücklichen Zusammenfassungen müssen angegebene Grenzen auf eine Viertelstunde fallen. Mit nur `?resolution=quarter_hours` umfasst die Antwort die vier zuletzt abgeschlossenen Viertelstunden. Lass `resolution` weg, um die verfügbare Stufe automatisch zu wählen. Zeitfenster schließen ihren Beginn ein und ihr Ende aus und dürfen bis zu 1.096 Tage umfassen. Eine Box mit abgeschaltetem lokalem Verlauf liefert 404. Während eines anderen Verlaufsabrufs liefert sie 503. Versuche es erneut, wenn die erste Anfrage fertig ist.

## Ausgehende Ereignisse {#events-out}

Das Gateway schickt die Ereignisse, die es dem Haushalt zeigt – eine Reduzierung nach § 14a, ein Failsafe, ein gefährdetes Ziel, ein Gerät, das nicht folgt, ein abgeschlossener Tag –, an Systeme, die der Haushalt abonniert. Jedes Ereignis ist ein
[CloudEvent 1.0](https://cloudevents.io), der Standard-Umschlag der CNCF für Ereignisdaten, gesendet als strukturiertes JSON per `POST` mit
`Content-Type: application/cloudevents+json`. Es ist nach
[Standard Webhooks](https://www.standardwebhooks.com) signiert, mit den Headern `webhook-id` (die
`id` des Ereignisses, bei jedem erneuten Versuch dieselbe), `webhook-timestamp` und
`webhook-signature`, mit dem `whsec_`-Geheimnis als Schlüssel, das das Gateway beim Anlegen
des Abonnements einmal anzeigt. Jede Standard-Webhooks-Bibliothek prüft es unverändert.

```console
$ curl --cacert hems.pem -H "Authorization: Bearer $HEMS_TOKEN" -H 'Content-Type: application/json' \
    -d '{"name":"Home Assistant","url":"http://homeassistant.local:8123/api/webhook/replace-with-your-random-webhook-id","filters":[{"prefix":{"type":"de.ems.grid."}}]}' \
    https://hems.local:8080/v1/subscriptions
```

| Typ | Wann | `data` |
|---|---|---|
| `de.ems.grid.lpc.limit.received` | der Netzbetreiber reduziert den Anschluss | `limit_w`, `minimum_w` |
| `de.ems.grid.lpc.limit.released` | die Reduzierung endet | `lasted_s` |
| `de.ems.grid.lpc.failsafe.entered` | die Steuerbox verstummt | `failsafe_w` |
| `de.ems.grid.lpc.failsafe.left` | der Failsafe endet | `reduced` |
| `de.ems.grid.lpp.limit.received` | die Einspeiseobergrenze ändert sich | `limit_w` |
| `de.ems.device.lost` | ein Gerät meldet sich nicht mehr | `last_seen` |
| `de.ems.site.goal.at-risk` | ein Ziel wird *knapp* oder *unmöglich* | `verdict`, `goal`, `reachable` |
| `de.ems.device.deviation.detected` | ein Gerät ignoriert die Box zehn Minuten lang | `commanded_w`, `measured_w` |
| `de.ems.site.day.closed` | ein Tag wird abgeschlossen | der Beleg: ganze Cent, Wh, die § 14a-Zeilen |
| `de.ems.test.ping` | `POST /v1/subscriptions/{id}/test` | `test` |

`filters` ist die Filterliste der [CloudEvents Subscriptions API](https://github.com/cloudevents/spec/blob/main/subscriptions/spec.md#324-filters), und jeder Eintrag muss passen. Lass sie weg, um alles zu erhalten.

```json
[
  { "prefix": { "type": "de.ems.device." } },
  { "any": [{ "exact": { "subject": "wallbox" } }, { "exact": { "subject": "battery" } }] }
]
```

Die Dialekte sind `exact`, `prefix`, `suffix`, `all`, `any`, `not` und `sql` ([CloudEvents SQL](https://github.com/cloudevents/spec/blob/main/cesql/spec.md), zum Beispiel `type LIKE 'de.ems.grid.%' AND subject <> 'battery'`). Ein ungültiger Filter wird mit `422` und einem JSON Pointer auf den Fehler beantwortet, ebenso ein `type`, den die Box nie sendet: ``filter at `/0/exact/type`: the box sends no event of type `de.ems.device.lots` ``. Eine Liste fasst bis zu 64 Ausdrücke, bis zu acht Ebenen tief verschachtelt.

Neben dem CloudEvents-Kern trägt jedes Ereignis die Attribute unten. Ein Empfänger muss ein Ereignis mit einem Klassifizierungswert ablehnen, den er nicht kennt.

| Attribut | Wert |
|---|---|
| `dataschema` | Das versionierte Schema des Typs, zum Beispiel `https://hupe1980.github.io/ems/contracts/events/v1/de.ems.device.lost.json` |
| `partitionkey` | Der Standort, um den es im Ereignis geht, `[site] id`. Ereignisse mit demselben Schlüssel sind geordnet. |
| `dataclassification` | `confidential` für alles über einen Haushalt, seine Geräte oder seinen Zähler; `internal` für `de.ems.test.ping` |
| `dataregulation`, `datacategory` | `GDPR` und `standard` bei jedem `confidential`-Ereignis |
| `time` | UTC, endet auf `Z` |

Hol `dataschema`, um `data` zu validieren. [Ereignisschemas](https://github.com/hupe1980/ems/tree/main/schemas/events). Das OpenAPI-Dokument beschreibt den ganzen Umschlag jedes Typs in seinem Abschnitt `webhooks`, dazu die zwei Typen, die die Box nur an die Flotte sendet: `de.ems.site.day.reported` und `de.ems.site.departure.rehearsed`. Der Historian sendet `de.ems.site.erased`, dessen `data` das Profil `erasure@1` des Stacks ist und dessen `dataschema` `urn:open-utility-stack:erasure:1` lautet.

### Ereignisse in Rust empfangen {#receive-events-in-rust}

Füge `ems-events` mit dem Feature `envelope` hinzu, und `ems-service`, um die Signatur zu prüfen. Prüfe die exakten Bytes und parse sie dann gegen den Typ, den der Endpunkt annimmt. `Event::parse` lehnt ein ungültiges CloudEvent ab, einen unbekannten oder falschen Typ, ein fehlendes Attribut, eine unbekannte Klassifizierung, ein anderes Schema und falsche Daten. `Refusal::code` ist ein stabiles Label für eine Metrik:

```rust
use ems_events::{DEVICE_LOST, envelope::Event};

ems_service::webhook::verify(&keys, &headers, &body, now)?;
let event = Event::<serde_json::Value>::parse(&body, DEVICE_LOST)?;
```

Ohne Features hat `ems-events` keine Abhängigkeiten und ist `no_std`. Es benennt trotzdem jeden Typ:

```rust
let kind: ems_events::EventType = event_type.parse()?;    // lehnt einen Typ ab, den EMS nicht sendet
assert!(kind.as_str().starts_with("de.ems.grid."));        // eine Familie ist ein Präfix
```

Bei einer Episode, die auch eine Browser-Benachrichtigung auslöst, stimmt `notification.data.event_id` mit der `id` des CloudEvents überein, auch nach Ruhezeiten.

### Zustellung und Wiederholungen {#delivery-and-retries}

Ein Empfänger antwortet mit `2xx` und dedupliziert Wiederholungen anhand von `source` und `id`. Wiederholungen folgen nach 30 Sekunden, 2 Minuten, 10 Minuten, 30 Minuten, einer Stunde und danach alle drei Stunden, für bis zu 24 Stunden. Jedes Abonnement hält bis zu 200 ausstehende Ereignisse und verwirft das älteste, wenn es voll ist. `GET /v1/deliveries` zeigt bis zu 500 Versuche je Abonnement aus den letzten sieben Tagen.

Das Gateway stellt an eine Adresse im Netz des Haushalts per `http` oder `https` zu, an eine Internetadresse nur per `https` und nur mit `"public": true`, und nie an Loopback, link-lokale Adressen oder sich selbst. Es folgt keiner Weiterleitung. Ein Gateway hält höchstens acht Abonnements.

### Home Assistant {#home-assistant}

Verwende dieselbe zufällige Webhook-ID in der Abonnement-URL und in der Automation. Lass `local_only` aktiviert. [Webhook-Trigger in Home Assistant](https://www.home-assistant.io/docs/automation/trigger/#webhook-trigger).

{% raw %}
```yaml
automation:
  - alias: "hems: the network operator reduces the connection"
    triggers:
      - trigger: webhook
        webhook_id: replace-with-your-random-webhook-id        # lang und zufällig: hier ist sie das Geheimnis
        allowed_methods: [POST]
        local_only: true
    conditions:
      - condition: template
        value_template: "{{ trigger.json.type == 'de.ems.grid.lpc.limit.received' }}"
    actions:
      - action: persistent_notification.create
        data:
          title: "§ 14a"
          message: >-
            Reduced to {{ (trigger.json.data.limit_w / 1000) | round(1) }} kW.
            {% if trigger.json.data.minimum_w is number %}
            {{ (trigger.json.data.minimum_w / 1000) | round(1) }} kW stay guaranteed.
            {% endif %}
```
{% endraw %}

## Ein Inbetriebnahmenachweis, den ein Außendienst-Tool prüfen kann {#a-commissioning-record-a-field-service-tool-can-verify}

`GET /v1/commissioning` liefert eine signierte Aussage über zwei Dinge, die jeder, der eine Installation beauftragt hat, zurück braucht: ob die Steuerbox des Netzbetreibers gekoppelt ist und welche § 14a-Geräte installiert wurden. Das Telefon eines Installateurs scannt sie aus der Übergabeansicht, oder ein Tool ruft sie ab:

```console
$ curl -sS --cacert hems.pem -H "Authorization: Bearer $TOKEN" \
    "https://hems.local:8080/v1/commissioning?reference=WO-2026-000417"
eyJhbGciOiJFUzI1NiIsInR5cCI6ImhlbXMtY29tbWlzc2lvbmluZytqd3MiLC…
```

Sie ist eine JSON Web Signature (JWS) in kompakter Serialisierung (RFC 7515), mit ES256 signiert mit dem Schlüssel
hinter der SKI der Box. `reference` ist die eigene Kennung des Aufrufers für den
Auftrag – 1 bis 64 druckbare ASCII-Zeichen ohne Leerzeichen – und kommt Byte für Byte
zurück; die Box liest sie nie.

| Geschützter Header | |
|---|---|
| `alg` | `ES256` |
| `typ` | `hems-commissioning+jws` |
| `x5t#S256` | SHA-256 des SHIP-Zertifikats der Box, base64url |
| `x5c` | dieses Zertifikat, DER in base64 – bei `/v1/commissioning`, nicht im QR-Code |

| Payload | |
|---|---|
| `v` | `1` |
| `reference` | wie angegeben; fehlt, wenn keine angegeben wurde |
| `issued_at` | wann die Box signiert hat, RFC 3339 UTC |
| `box` | `ski` (40 hexadezimale Kleinbuchstaben-Zeichen) und `ship_id` |
| `control_box` | `state` – `none`, `unpaired`, `silent`, `failsafe` oder `heard` – und ihre `ski`, wo genau eine vertraut ist |
| `identity` | `kept`, wenn ein Neustart diese SKI wiederherstellt, sonst `ephemeral` |
| `module` | das § 14a-Modul, wie konfiguriert |
| `minimum_w` | die Leistung, unter die eine Reduzierung nicht gehen darf, in Watt |
| `devices` | jedes steuerbare Gerät: `fallgruppe`, `letter`, `power_w`, `minimum_direct_w`, `commissioned`, wo angegeben, und – nicht im QR-Code – die eigenen Namen der Box für seine `assets` |

Abrufen ist der Hauptweg und hat keine Größengrenze: Der Nachweis wächst mit
jedem Gerät um weniger als 200 Oktette. `GET /v1/qr/commissioning?reference=…` ist
die Abkürzung – derselbe Nachweis als QR-Code, ohne `x5c` und `assets`, damit
ein Telefon ihn lesen kann: etwa 1,3 kB für vier Geräte und höchstens 1.732
Oktette (QR-Version 30), was ein Haus mit sechs oder sieben Geräten unterschreitet.
Eine größere Installation antwortet mit `413` und wird stattdessen abgerufen.

So prüfst du einen Nachweis:

1. Prüfe die ES256-Signatur über `header.payload` mit dem öffentlichen Schlüssel
   des Zertifikats in `x5c` – oder, bei einem gescannten Code, des Zertifikats,
   dessen SHA-256 `x5t#S256` ist.
2. Vergleiche die SKI dieses Zertifikats mit `box.ski` und mit der SKI im
   Auftrag. Ein von einer anderen Box signierter Nachweis ist eine gültige Signatur und das falsche
   Haus.
3. Prüfe `typ` und ob `issued_at` für den Zweck aktuell genug ist.
4. Vergleiche erst dann `reference` mit dem Auftrag. Fehlt die Referenz oder nennt sie einen
   anderen Auftrag, ist die Box trotzdem echt: Fordere einen neuen Nachweis an, statt eine
   ungültige Signatur zu melden.
5. Lies ihn als das, was er ist: Die Signatur belegt, dass diese Box das zu jenem
   Zeitpunkt gesagt hat. Sie belegt nicht, dass die Arbeit gut gemacht wurde.

## Gebäude-Demo {#building-demo}

Die Gebäude- und die Industrie-Demo sind schreibgeschützte Fixtures, um `bemsd` und `cemsd` zu evaluieren; das Haushalts-Gateway hängt ihre Routen nicht ein.

`bemsd demo` liefert `GET /v1/demo/building?case=unconfirmed` und die
zugehörige Seite unter `/?case=unconfirmed`. Unterstützte Fälle sind
`confirmed` (Standard), `delayed-arrival`, `station-rejoin`, `idle-station`, `above-request`, `unconfirmed`, `stale-charger`, `stale`, `over-limit`, `unknown-pv` und `no-solar`.
Wähle auf beiden Routen `moment=requested`, `observed`, `deadline` oder `handover`. Standard ist `handover`. Der Snapshot des Anschlusses erscheint erst bei der Übergabe. Bis die Station bestätigt, ist `profile_accepted` null. `final_received_at` jeder Station unterscheidet Empfang von Beobachtung. Bei `case=delayed-arrival` bestätigt ein verspäteter Messwert bei der Übergabe die Ablesung zur Frist.

Für `case=station-rejoin` sind die zusätzlichen Momente `rejoined`, `buffered` und `restored`. Eine Station kann verbunden sein, während ihre aktuelle Leistung unbekannt ist. `buffered_received_at` hält das Eintreffen des zwischengespeicherten Messwerts fest. Ein qualifizierender Messwert hat sowohl `final_measured_at` als auch `final_received_at`.

Für den Ladevorfall ist `charging_source` gleich `ocpp-1.6j-station-telemetry`. Jedes Element von `stations` gibt die Stations-ID, die Bestätigung des Profils, die anfänglichen kW und die abschließenden kW an. Ist der Wert einer Station null, ist auch die Summe der ganzen Ladegruppe null. Die Werte gelten je Station, nicht je Anschluss.

Das Feld `delivery` vergleicht `final_sample_kw` mit `requested_kw`. Seine Werte sind `pending` vor der Frist, `within-limit`, `above-limit` und `unconfirmed`.
Fehlt der abschließende Messwert, sind `final_sample_at` und `final_sample_kw` null. `final_sample_due_at` bewahrt die erwartete Zeit.
Eine fehlende aktuelle Messung oder ein unbestätigter abschließender Messwert ist JSON null.

## Demo zur Aufteilung in der Gemeinschaft {#community-allocation-demo}

`bemsd community` liefert `GET /v1/demo/community` auf dem Loopback-Port 8083. Verwende die temporäre Basic-Anmeldung, die beim Start ausgegeben wird. Wähle `case=static` oder `case=cascading`, um Aufteilungsschlüssel zu vergleichen. Wähle `interval=1` oder `2` für das frühere oder spätere Auftreten von 02:00 Uhr. Mitglieder erhalten nur ihre eigenen Zeilen. Der Koordinator erhält zusätzlich Deckung und Restenergie in kWh.

## Industrie-Demo {#industrial-demo}

`cemsd demo` liefert `GET /v1/demo/industrial?moment=early`. Verwende
`early`, `delayed` oder `closed` für dieselbe Schicht. Beim Abschluss sind die Felder für Projektion
und Eingriff null, und `closed_mean_kw` enthält das simulierte
Zählerergebnis. Füge `reveal=true` zu einer frühen oder verzögerten Entscheidung hinzu, um ihre Projektion mit dem ursprünglichen synthetischen Abschluss zu vergleichen. Die HTML-Ansicht nimmt dieselbe Abfrage unter `/`.

Verwende `moment=unavoidable`, um ein Intervall zu untersuchen, dessen Minimum bereits
die vorherige Spitze überschreitet. Optionale Werte für `evidence` sind `complete`, `stale-meter`,
`battery-unknown`, `tariff-review`, `limited-battery` und `missing-close`. Jeder unterdrückt
nur die Schätzungen, die von der fehlenden Eingabe abhängen, oder wendet die
60-kW-Grenze der Fixture an. Ein erneutes Laden derselben URL reproduziert dieselben Nachweise.
