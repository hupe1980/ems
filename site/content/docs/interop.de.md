+++
title = "Interoperabilität"
description = "Wie evcc und jEEBus eine § 14a-Grenze über EEBUS LPC, ihren Ablauf, die Failsafe-Werte und eine stumme Steuerbox behandeln, getestet mit emstest."
weight = 14

[extra]
meta_title = "evcc und jEEBus: Testergebnisse zu § 14a über EEBUS"
group = "Integration and operations"
+++

**evcc 0.321.0 besteht alle sechs LPC-Schritte nach § 14a. jEEBus 1.1.0
übernimmt die Grenze und lässt sie ablaufen, fällt aber auf den falschen
Failsafe-Wert zurück, wenn die Steuerbox verstummt.**

Diese Seite hält fest, wie Energiemanager anderer Anbieter reagieren, wenn die
Steuerbox eines Netzbetreibers einen Haushalt nach § 14a EnWG über EEBUS LPC
begrenzt. [emstest](@/docs/emstest.de.md) stellt jeden Manager, die
Gegenstelle, vor einen simulierten Haushalt und eine simulierte Steuerbox,
führt sechs Schritte aus und liest, was die Gegenstelle über sich selbst meldet.
Die Ergebnisse beschreiben Verhalten; sie sind keine Aussage über die
Konformität mit § 14a EnWG.

## Die sechs LPC-Schritte {#the-six-lpc-steps}

| Schritt | Die Box | Bestanden, wenn die Gegenstelle |
|---|---|---|
| Verbindung | wartet auf die Gegenstelle und vertraut ihrem SKI | innerhalb von 30 s eine SHIP-Sitzung öffnet |
| Grenze | schreibt 4,2 kW für 90 s | die Grenze meldet und ihren Ladepunkt innerhalb eines Regelzyklus darunter bringt |
| Bestätigung | derselbe Schreibzugriff | 4,2 kW bestätigt |
| Ablauf | wartet die 90 s ab | die Grenze von selbst aufhebt |
| Failsafe-Werte | schreibt 4,2 kW für 2 h | beide Werte annimmt |
| Stille | stoppt ihren Heartbeat, hält die Verbindung offen | innerhalb des Heartbeat-Timeouts von LPC auf den Failsafe-Wert 4,2 kW zurückfällt |

Ohne Sitzung gibt es nichts zu begrenzen, deshalb beendet eine gescheiterte
Verbindung den Lauf mit dieser einen Zeile und dem Grund, den der Handshake
nennt.

## Die Ergebnisse reproduzieren {#reproduce-the-results}

Um eine Gegenstelle auszuführen, brauchst du eine Container-Laufzeit wie
Docker oder Podman. emstest startet jede Gegenstelle über testcontainers,
veröffentlicht ihre Ports nur auf Loopback und entfernt den Container am Ende
des Laufs; ein Aufräum-Container entfernt ihn auch dann, wenn der Lauf
abgebrochen wird.

```bash
just emstest-peer evcc          # führt die Schritte aus und schreibt die evcc-Tabelle unten neu
just emstest-peer jeebus check  # schlägt fehl, wenn die Seite etwas anderes festhält
```

Die CI führt die Prüfung für jede Gegenstelle aus und schlägt fehl, wenn diese
Seite von dem abweicht, was die gepinnte Gegenstelle tut. Installiere in Python
`emstest[peers]` und setze `EMSTEST_PEERS=evcc,jeebus`, dann liefern die
pytest-Fixtures `evcc` und `jeebus` jede Gegenstelle mit ihrer eigenen Box als
`evcc.box` oder `jeebus.box`.

## Ergebnisse für evcc {#evcc-results}

evcc wendet eine Grenze nach § 14a auf einen Stromkreis an, deshalb gibt die
Testkonfiguration seinem Ladepunkt einen; ohne ihn meldet evcc sich als
begrenzt, während der Ladepunkt weiter den vollen Strom zieht. evcc 0.321.0
lehnt die Failsafe-Dauer zeitweise mit SPINE-Fehler 1 ab ("write not approved
in time by application"), in etwa zwei von fünf Läufen. Der Schritt schreibt
den Wert dann erneut, und das Log des Laufs hält fest, wie viele
Schreibzugriffe es brauchte.

Die Tabelle schreibt `emstest` selbst, deshalb steht sie auf Englisch.

<!-- emstest:interop:evcc -->
**evcc 0.321.0**, run 2026-12-15

| Step | Outcome | What the peer did |
|---|---|---|
| connection | ✅ passed | opens a SHIP session with the box over mutual TLS |
| limit | ✅ passed | reports itself limited to 4.2 kW; its loadpoint goes from 11.0 kW to 4.1 kW within one control cycle |
| acknowledgement | ✅ passed | acknowledged 4.2 kW for 90 s |
| expiry | ✅ passed | lifts the limit when its duration ends |
| failsafe values | ✅ passed | accepts 4.2 kW for at least 2 h |
| silence | ✅ passed | falls back to the failsafe 4.2 kW within 2 min of silence |
<!-- /emstest:interop:evcc -->

## Ergebnisse für jEEBus {#jeebus-results}

jEEBus, der Java-EEBUS-Stack des Fraunhofer ISE, tritt mit seiner Demo des
Controllable System an, der LPC- und LPP-Seite eines Geräts. Es veröffentlicht
kein Image, deshalb baut emstest v1.1.0 aus dem gepinnten Commit. Die Demo
steuert keine Last. Die Zeile zur Grenze zeigt deshalb den Zustand, den sie
meldet, und keine sinkende Last.

Die Demo braucht eine Box, die neben LPC auch LPP spricht. Beide Use Cases
teilen sich dort ein LoadControl-Feature, und jeder prüft jeden Schreibzugriff
gegen den Heartbeat seiner eigenen Gegenstelle. Einer Box, die nur LPC spricht,
lehnt die Demo jede Grenze mit SPINE-Fehler 7 ab („no Heartbeat was received in
time“), egal wie oft sie schreibt. emstest betreibt diese Gegenstelle deshalb
mit `Steuerbox(feed_in=True)`.

Verstummt die Box, fällt die Bezugsseite der Demo auf den Failsafe-Wert ihrer
Einspeiseseite zurück. Die Box schreibt 4,2 kW für den Bezug und 0 kW für die
Einspeisung, und beide Seiten melden danach 0 kW; mit 7 kW für die Einspeisung
melden beide 7 kW. Ein Haushalt verlöre die Leistung, die ihm § 14a sichert,
oder bezöge mehr, als der Netzbetreiber festgelegt hat.

jEEBus bietet eine einzige TLS-Cipher-Suite an,
`TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA256`, die SHIP vorschreibt. Die Box und
das [Gateway von ems](@/docs/devices.de.md#connect-eebus-devices) bieten sie
zuletzt an, nach den Suiten mit AES-GCM und ChaCha20-Poly1305.

<!-- emstest:interop:jEEBus -->
**jEEBus 1.1.0**, run 2026-12-29

| Step | Outcome | What the peer did |
|---|---|---|
| connection | ✅ passed | opens a SHIP session with the box over mutual TLS |
| limit | ✅ passed | reports itself limited to 4.2 kW |
| acknowledgement | ✅ passed | acknowledged 4.2 kW for 90 s |
| expiry | ✅ passed | lifts the limit when its duration ends |
| failsafe values | ✅ passed | accepts 4.2 kW for at least 2 h |
| silence | ❌ failed | falls back to 0.0 kW, not to the failsafe 4.2 kW |
<!-- /emstest:interop:jEEBus -->

## Planungs-Benchmark {#planning-benchmark}

Zusammenspiel mit einer Steuerbox sagt nichts darüber, wie gut ein Energiemanager plant. Dafür spielt ems die veröffentlichten Häuser des [SMART-HEMS-Benchmark](https://github.com/SMART-HEMS-Benchmark/smart-hems-benchmark) mit `hemsd benchmark` nach, neben Zeilen für reinen Netzbezug, Eigenverbrauch und perfekte Voraussicht auf denselben Viertelstunden: [Ergebnisse und wie man sie reproduziert](@/docs/simulation.de.md#replay-a-benchmark-scenario).

## FlexMeasures an denselben Tagen {#flexmeasures}

[FlexMeasures](https://flexmeasures.io) 1.2.2 plant Speicher mit einem eigenen Optimierer. Beide bekamen dasselbe Haus (10 kWp, 20-kWh-Speicher), dieselben Preise, dieselbe Last und PV, einen Horizont von 24 Stunden und jede Stunde einen neuen Plan; abgerechnet hat beide derselbe Auswerter. Kosten je Tag in der Einheit der Preisdatei, negative Kosten sind Einnahmen, aufgezeichnet am 29.12.2026:

| Tag | ems, Voraussicht | FlexMeasures, Voraussicht | ems als Box | ems, Voraussicht, Grenze 5 kW | FlexMeasures, Voraussicht, Grenze 5 kW | ems als Box, Grenze 5 kW |
|---|---:|---:|---:|---:|---:|---:|
| 2024-06-01 | −5,449 | −5,449 | −5,240 | −5,371 | −5,371 | −5,184 |
| 2024-06-02 | −5,273 | −5,273 | −5,320 | −5,194 | −5,194 | −5,239 |
| 2024-06-03 | −5,049 | −5,049 | −5,007 | −4,979 | −4,979 | −4,951 |

**Mit demselben Wissen finden beide dasselbe Optimum**, auf ein Zehntel Cent am Tag genau, mit offenem Anschluss und mit auf 5 kW begrenzter Einspeisung. Beide halten diese Grenze sowie Leistung und Ladefenster des Speichers in jeder Viertelstunde ein.

„ems als Box“ plant mit eigenen Prognosen. Am ersten Tag, ohne jede Vorgeschichte des Hauses, kostet das 4 %, am dritten weniger als 1 %. In den zweiten Tag geht es mit Energie, die es am ersten behalten hat; vergleiche deshalb alle drei Tage zusammen.

`tools/flexmeasures/compare.py` lässt beide laufen und gibt die Zahlen aus.

## Eine Gegenstelle hinzufügen {#add-a-peer}

Eine Gegenstelle ist eine Klasse in `emstest.peers`, die sagt, wie der Manager
für einen Haushalt und eine Box konfiguriert wird, wie er aus seinem gepinnten
Image gestartet wird und wie sein Zustand gelesen wird; die sechs Schritte sind
gemeinsam.
