+++
title = "Simulation und Zähler-Replay"
description = "ems ohne Hardware testen: Haushalt mit PV und Steuerbox simulieren, eine § 14a-Grenze im Mietshaus aufteilen, OCPP und OpenADR nachspielen."
weight = 12

[extra]
meta_title = "Energiemanager ohne Hardware simulieren"
group = "Integration and operations"
+++

Du kannst jeden Teil von ems ohne Hardware testen. Referenztage lassen den echten Wächter, Schiedsrichter und Planer gegen ein simuliertes Haus laufen. Das virtuelle Haus legt Wechselrichter, Zähler, einen Batteriespeicher und eine Steuerbox auf Loopback-Sockets, sodass das Haushalts-Gateway mit ihnen über Modbus TCP und EEBUS genau so spricht wie im Keller. Protokoll-Replays tun dasselbe für OCPP-Ladestationen, OpenADR, OPC UA, BACnet und KNX. Alle Gegenstellen laufen mit synthetischen Daten auf deinem Rechner; führe jeden Befehl im Wurzelverzeichnis des Workspace aus.

## Eine Simulation wählen {#choose-a-simulation}

| Frage | Befehl | Abschnitt |
|---|---|---|
| Was kostet ein Tag, und hält der Wächter die Grenzen ein? | `cargo run -p hemsd -- simulate --day winter` | [Winterbericht](#winter-report) |
| Wie verhält sich ems an anderen Tagen? | `just demo-all` | [Sieben Referenztage](#run-the-seven-reference-days) |
| Funktioniert das Gateway mit echten Protokollen? | `cargo run -p hemsd --features house -- house --run` | [Virtuelles Haus](#run-the-virtual-house) |
| Wird ein Warmwasser-, Heiz- oder Ladeziel am Zähler erreicht? | `hemsd thermal-trial`, `winter-day`, `ev-departure` | [Haushaltsversuche](#check-a-winter-hot-water-target) |
| Wie schneidet der Planer in einem veröffentlichten Benchmark ab? | `hemsd benchmark` | [Benchmark](#replay-a-benchmark-scenario) |
| Wie gut ist die Lastprognose bei echten Haushalten? | `hemsd forecast-score` | [Gemessene Haushalte](#score-the-forecast-on-metered-homes) |
| Sind die Ladestationen eines Gebäudes einer Reduzierung gefolgt? | `cargo run -p bemsd -- demo` | [Übergabe im Gebäude](#replay-a-building-handover) |
| Wie teilt ein Mietshaus eine § 14a-Grenze? | `cargo run -p bemsd -- building` | [Mietshaus](#control-a-rented-building) |
| Wie unterscheiden sich die Verteilschlüssel einer Energiegemeinschaft? | `cargo run -p bemsd -- community` | [Energiegemeinschaft](#compare-community-allocations) |
| Stimmt ein industrielles Zählregister mit dem Abrechnungszähler überein? | `cargo run -p cemsd -- reconcile` | [Schichtabgleich](#check-a-shift-against-its-meter) |

Automatisierte Tests decken dieselben Grenzflächen ab:

| Befehl | Was über die Verbindung geht |
|---|---|
| `cargo test -p hemsd --features house --test virtual_house` | Das Gateway liest SunSpec-Register über Modbus TCP und empfängt Netzgrenzen über EEBUS. |
| `just matter-recovery` | Das Gateway liest die Leistung von Haushaltsgeräten über eine zu Schema 11 kompatible WebSocket-API eines Matter Servers, auch über einen Verbindungsabbruch hinweg. Der Test endet an der Commissioner-API. |
| `just opcua-meter-trial` | Ein unabhängiger OPC-UA-Server liefert über eine verschlüsselte Sitzung ein Bezugsregister mit Zeitstempeln der Quelle. |
| `just emstest-ems` | Das Gateway liest den SunSpec-Haushalt von emstest und übernimmt Grenzen von dessen Steuerbox über EEBUS LPC, gesteuert aus pytest. Wie du einen anderen Energiemanager auf dieselbe Weise testest, steht unter [Testen mit emstest](@/docs/emstest.de.md). |

## Referenztage im Haushalt {#household-reference-days}

Ein Referenztag simuliert einen Tag durch den gesamten Steuerungsstapel: Der Planer schlägt vor, der Schiedsrichter entscheidet, und der Wächter setzt die Grenzen nach § 14a und § 9 EEG durch. Die Ergebnisse sind reproduzierbare Modellvergleiche, keine Feldmessungen.

### Winterbericht {#winter-report}

`cargo run -p hemsd -- simulate --day winter` gibt den Bericht zu Energie, Kosten und Netzkonformität für den 15. Januar 2026 aus, einen Tag mit einer Netzreduzierung nach § 14a von 17:00 bis 18:30. Die Nettoersparnis berücksichtigt Speicherverschleiß und Komfortkosten. Ein Auszug:

```text
  2026-01-15 — with a § 14a reduction

  produced                                  8.6 kWh
  household consumption                    11.0 kWh
  charged into the car                     21.7 kWh
  heat pump                                21.6 kWh
  battery throughput                       14.4 kWh
  imported                                 50.5 kWh
  self-sufficiency                             14 %

  electricity bill                          19.70 €
  battery life spent                         0.57 €
  comfort given up                           0.25 €
  cost of the day                           20.52 €
  without optimisation                      22.77 €
  saved                                      2.25 €
  …of it on the bill                         0.91 €

  § 14a limit in force                       90 min
  …against a minimum of                     10.5 kW
  …covered by the store                     1.3 kWh
  § 14a limit respected                         yes
  § 9 EEG ceiling respected                     yes

  production forecast, CRPS          205 W (83 % of 30 lit)
  load forecast, CRPS                23 W (81 % covered)
```

`without optimisation` ist dasselbe Haus am selben Tag, ohne dass jemand plant. Sein Speicher nimmt nur Sonnenüberschuss auf, seine Wallbox lädt, sobald sie kann, und seine Wärmepumpe folgt einem Thermostat. Wer schon eine Wallbox mit Überschussladen hat, gewinnt weniger.

Beiden Haushalten wird berechnet, was sie bis Mitternacht aus Speicher, Warmwasser und Wänden entnehmen, und gutgeschrieben, was sie darin lassen, zum günstigsten Preis des Tages. Sonst sähe ein Haus günstig aus, das über Nacht auskühlt. Ein Tag ist ein Wetter: Über zwanzig Januarwetter gibt `hemsd backtest --day winter --days 20` eine Ersparnis von 1,33 € am Tag aus, zwischen 0,13 € und 2,40 €.

Mit `--json` erhältst du einen maschinenlesbaren Bericht, mit `--cold-start` probst du den ersten Tag nach der Installation: Der Bericht zeigt dann, woher die erste Lastschätzung stammt und wie viel des Tages auf ihr beruht.

### Der Referenzhaushalt {#the-reference-household}

Jeder Referenztag nutzt dasselbe Haus, sofern der Tag nichts anderes vorgibt: ein typisches deutsches Einfamilienhaus im Jahr 2026.

| | |
|---|---|
| Dach | 9,8 kWp Module an einem 8-kW-Wechselrichter |
| Batteriespeicher | 10 kWh, 5 kW in beide Richtungen, 10 % als Reserve für einen Stromausfall, Verschleiß mit 8 ct/kWh Durchsatz bepreist |
| Ladepunkt | 11 kW, kann auf einen Leiter zurückschalten; das eigene Ladelimit des Haushalts bei 75 % |
| Wärmepumpe | 5 kW elektrisch, modulierend, Komfortband 20–23 °C |
| Warmwasser | 300 Liter an einer Warmwasser-Wärmepumpe mit 0,5 kW |
| Geschirrspüler | ein Programm von neunzig Minuten: heizen, spülen, zum Trocknen heizen |
| Anschluss | 35-A-Hauptsicherung |
| § 9 EEG | ein intelligentes Messsystem seit 2024, **und die 60-%-Begrenzung gilt weiter** |

Die Referenzanlage hat das Messsystem, aber einen gesonderten Status für den Steuerbarkeitstest, deshalb bleibt die Begrenzung bestehen. Mit `--imsys` läuft der Tag so, als wäre ein intelligentes Messsystem mit Steuerungseinrichtung in Betrieb; damit entfällt die 60-%-Begrenzung. Mit `--commissioned 2027-06-01` gilt für das Dach das EEG 2027. [§ 9 EEG erklärt](@/docs/background.de.md#ss-9-and-ss-51-eeg-the-solar-peak-rules).

### Die sieben Referenztage ausführen {#run-the-seven-reference-days}

`just demo-all` führt jedes Szenario und eine Reihe von Vergleichen aus. Um eines genauer anzusehen, führe `cargo run -p hemsd -- simulate --day NAME` aus.

| Szenario | Worauf du achtest |
|---|---|
| `winter` | Die Reduzierung um 17:00, das Ladeziel des Autos über Nacht und die Kosten des Tages |
| `summer` | PV-Überschuss vom Dach und drei Stunden negative Preise |
| `deadline` | Ein Auto, das durch eine Netzreduzierung nach § 14a hindurch laden muss |
| `shared` | Ein Haushalt ohne Speicher, der sich eine Grenze teilt, die zwischen Planungsgrenzen eintrifft |
| `offline` | Lokaler Rückfall bei abgeschaltetem Planer |
| `autumn` | Eine Wallbox, bei der der Überschuss nur eine Phase tragen kann |
| `capped` | Abregelung auf einem 20-kWp-Dach unter einer bindenden Einspeisebegrenzung nach § 9 EEG |

| Flag | Isoliert |
|---|---|
| `--perfect-foresight` | Prognosefehler: Der Planer sieht das tatsächlich eingetretene Wetter. Eine Obergrenze, die kein echtes Gateway erreicht. |
| `--wear-eur-per-kwh 0` | Die Bepreisung des Speicherverschleißes |
| `--no-phase-switching` | Laden bei fester dreiphasiger Verdrahtung |
| `--imsys` | Die vorläufige Einspeisebegrenzung nach § 9 EEG, aufgehoben |
| `--commissioned DATUM` | Die eigene Fassung von § 9 und § 51 EEG für das Dach |
| `--zero-feed-in` | Erklärte Nulleinspeisung: Das Dach speist nichts ein |
| `--uniform-weights` | Die Verteilgewichte bei einer geteilten Reduzierung |
| `--sharing` | Die Mitgliedschaft in einer Energiegemeinschaft nach § 42c EnWG |

Ein Vergleich der Ersparnis braucht in beiden Läufen denselben Standort, dieselben Serviceerwartungen und dieselben Netzgrenzen.

### Manche Fragen beantwortet ein einzelner Tag nicht {#one-day-cannot-answer-some-questions}

```sh
just backtest summer 20
just risk deadline 20
```

`backtest` variiert das mit Seed erzeugte Wetter und bewertet die Prognosebänder über zwanzig Tage. `risk` vergleicht Planungsstrategien über wiederholte Deadline-Szenarien. Sieh dir neben den mittleren Kosten das schlechteste Ergebnis und den nicht erbrachten Service an: Ein gewöhnlicher Tag ohne verpasste Frist sagt wenig über einen knappen Abend.

In der Haushaltsdemo vergleichen **Day** und **Month** Stromrechnungen nur dann, wenn beide minütlichen Verläufe denselben Service erbringen: beide Räume innerhalb von 0,1 K um das Komfortband, und die Energie bei Abfahrt, das täglich nicht erbrachte Warmwasser und die am Ende gespeicherte Energie bis auf 1 Wh gleich. Bei unterschiedlichen Regimen der Netzsteuerung unterbleibt der Vergleich. Die CLI weist zusätzlich ihren ökonomischen Benchmark einschließlich Verschleiß und Komforteinbußen aus.

Ein Zeitbudget des Solvers nach Wanduhr kann auf einem ausgelasteten Rechner die gewählte Lösung ändern. Eine Aussage zur Ersparnis im Feld braucht gemessene Kosten und vergleichbaren Service an der Anlage. [Prognosequalität](@/docs/forecasting.de.md) · [Wie Belege Messdaten verwenden](@/docs/household.de.md#the-month).

## Das virtuelle Haus starten {#run-the-virtual-house}

Das virtuelle Haus ist ein Haushalt auf der Leitung: ein Wechselrichter, ein Netzanschlusszähler und ein Batteriespeicher über Modbus TCP sowie eine Steuerbox über EEBUS. Es schreibt `house.toml` für das Gateway und durchlebt dann einen Referenztag in Echtzeit.

```sh
cargo run -p hemsd --features house -- house --run --at 16:58
```

`--run` startet das steuernde Gateway im selben Prozess; ohne den Flag führst du `hemsd run --config house.toml` in einem zweiten Terminal aus. `--at 16:58` startet zwei Minuten vor der winterlichen Netzreduzierung nach § 14a, die die virtuelle Steuerbox dann über EEBUS sendet. Der Eintrag `grid` in `/readyz` zeigt, ob die gekoppelte Steuerbox verbunden ist, und Setup zeigt den letzten LPC-Heartbeat. Lass die nur für den Eigentümer lesbare `.steuerbox.pem` neben der erzeugten Konfiguration liegen, damit die Kopplung Neustarts übersteht.

| Flag | Fügt hinzu |
|---|---|
| `--with-tank` | Warmwasserspeicher auf Modbus-Unit 4 |
| `--with-room` | Wärmepumpe für die Raumheizung auf Modbus-Unit 5 |
| `--with-ev` | Dreiphasige Modbus-Wallbox und das Auto des Szenarios |
| `--manage-storage` | Lässt das Gateway den Batteriespeicher mit begrenzten Watt-Befehlen steuern |
| `--keep-history` | Behält die Viertelstunden und Tagesberichte abgeschlossener Tage des Gateways in `house.toml.redb` |
| `--day NAME` | Durchlebt einen anderen Referenztag |

Die simulierten Geräte verhalten sich wie echte: Die Wallbox lehnt eine Anforderung unter ihrem Mindeststrom ab, der Batteriespeicher verliert leistungsabhängig Energie, ein Wechselrichter braucht Zeit, um seine Obergrenze zu erreichen, und die Steuerbox kann während einer Reduzierung aufhören, Heartbeats zu senden. Unterscheide anhand der Zählerstände und der Ergebnisse der Befehle, was angefordert wurde und was geschehen ist. [Wie eine Leistungsgrenze zum Gerätebefehl wird](@/docs/devices.de.md#how-a-power-limit-becomes-a-device-command).

### Raumheizung und Warmwasser messen {#measure-space-and-water-heating}

Beide Geräte laufen auf Loopback. Das Gateway liest die Temperatur (0,1 °C) aus Holding-Register 0 und die elektrische Leistung (W) aus Register 1. Ihr Verbrauch erscheint auch am Netzanschlusszähler.

| Flag | Modbus-Unit | Steuerung über Holding-Register 2 |
|---|---|---|
| `--with-tank` | 4 · Warmwasserspeicher | 0 schaltet das Relais aus, 1 gibt die Heizung frei. Zapfungen und Bereitschaftsverluste kühlen den Speicher ab. |
| `--with-room` | 5 · Raumheizung | 1 begrenzt den Verdichter auf null, 2 nutzt den normalen Thermostat, 3 hebt sein Ziel an die Obergrenze des Komfortbands. |

### Die Speichersteuerung ausprobieren {#exercise-battery-control}

Führe `cargo run -p hemsd --features house -- house --run --manage-storage` aus, damit das Gateway den simulierten Batteriespeicher steuert. Öffne in **Now** das Steuerungsdetail des Speichers, um angeforderte Watt, die vom Gerät bestätigte Einstellung und die gemessene AC-Leistung zu vergleichen. Wenn die Rückmeldung ausbleibt, behält das Detail den Zeitpunkt der letzten Bestätigung. Ohne den Flag bleibt der Speicher im Eigenverbrauchsmodus.

`just house-storage-trial` lässt den Gateway-Treiber und eine unabhängige Steuerung über Modbus TCP gegen den Speicher laufen. Unit 3 meldet die AC-Leistung im SunSpec-Modell 701, den Ladezustand in 802 und die aktive Einstellung in 704. Negative Geräte-Watt laden den Speicher. Das Gateway erneuert ein Ziel bei jeder neuen Steuerungsentscheidung; der Speicher gibt es nach 30 simulierten Sekunden ohne Erneuerung frei oder bei ausdrücklicher Deaktivierung.

Um den Speicher aus deiner eigenen Steuerung anzusprechen, ermittle Modell 704 auf Unit 3 und sende einen Schreibzugriff über vier Register ab `WSetEna`: Freigabe und Watt-Modus auf 1, dann das vorzeichenbehaftete 32-Bit-`WSet`, höherwertiges Wort zuerst. Lies die Einstellung und `WSetRvrtRem` zurück. Eine 0 in `WSetEna` gibt den Speicher sofort frei. [SunSpec-Modell 704](https://github.com/sunspec/models/blob/master/json/model_704.json)

### Den Zähler des virtuellen Haushalts abgleichen {#reconcile-the-virtual-household-meter}

`just house-meter-trial` liest Bezug und Einspeisung über Modbus TCP für drei Berliner Kalendertage und lässt die Anlage dabei Sekunde für Sekunde fortschreiten: einen Wintertag mit 96 Viertelstunden, die Zeitumstellung im Frühjahr mit 92 und die im Herbst mit 100. Der abschließende Messwert um Mitternacht gehört zur letzten Viertelstunde des vorangehenden Tages.

- Jede Viertelstunde muss je Richtung auf 1 Wh genau mit der integrierten Geräteleistung übereinstimmen.
- Die Tagessummen müssen in jeder Richtung mit einem separat schrittweise gerechneten Minutenmodell übereinstimmen, innerhalb des größeren Werts von 50 Wh und 1 %.
- Eine Testrechnung (Bezug 25 ct/kWh vor 18:00 Berliner Zeit und 40 ct/kWh danach, Einspeisung 8 ct/kWh) muss auf einen Cent genau mit der eigenen Berechnung der Anlage übereinstimmen.

### Das Gateway mit einem Referenzplan vergleichen {#compare-the-gateway-with-a-reference-plan}

Starte das Haus in einem leeren Arbeitsverzeichnis und führe dort in einem zweiten Terminal den Planer aus, sobald das Gateway seine Konfiguration geschrieben hat:

```sh
hemsd house --run --day winter --with-room --with-tank --with-ev --manage-storage --keep-history
```

```sh
hemsd simulate --day winter --cold-start --site-from house.toml --json > reference.json
```

Die Referenz nutzt dieselben installierten Nennwerte mit eigener Uhr, eigenem Wetter und eigenen Preisen. Vergleiche `battery_soc_end`, `tank_closing_kwh` und den Service zu jeder Frist, bevor du Kosten vergleichst.

## Haushaltsversuche am Zähler {#household-trials-at-the-meter}

Diese Versuche fragen, ob ein Serviceziel erreicht wurde, gemessen an einem unabhängigen Register, und geben einen Beleg aus.

### Ein winterliches Warmwasserziel prüfen {#check-a-winter-hot-water-target}

```sh
cargo run --locked -p hemsd --features house -- thermal-trial --target-wh 2300 --html > winter.html
```

Zwei simulierte Speicher starten im selben Zustand, und eine S2-Steuerung fordert vom einen volle und vom anderen halbe Leistung an ([S2 erklärt](@/docs/background.de.md#s2-and-sunspec-talking-to-devices-and-to-other-managers)). Unabhängige Messwerte der Geräte zeigen zur Frist 2.380 Wh und 2.005 Wh nutzbare Wärme; nur der erste erreicht das Ziel von 2.300 Wh. Der SunSpec-Zähler misst den Netzbezug des ganzen Hauses. Ohne `--html` erhältst du JSON.

| Flag | Wirkung |
|---|---|
| `--missing-close` | Hält die letzte Sensorbeobachtung zurück, sodass der Beleg unvollständig ist |
| `--disconnect` | Trennt die Steuerung nach ihrem ersten fünfminütigen Lease, sodass die Anweisung abläuft |
| `--departure-wh 3600` | Setzt auf demselben Zähler mit einer OCPP-Abfahrt um 07:00 UTC fort |

### Einen Wintertag mit Speicher lesen {#read-a-winter-day-with-storage}

```sh
cargo run --locked -p hemsd --features house -- winter-day
```

Dies spielt den Berliner Wintertag von Mitternacht bis Mitternacht im Zeitraffer nach. Beide Läufe teilen PV-Erzeugung vom Dach, Haushaltsverbrauch und einen selbst geregelten Batteriespeicher; nur die morgendliche Anforderung an die Heizung unterscheidet sich. Der gesteuerte Lauf bezieht mit voller Heizanforderung 6.475 Wh, die Vergleichsbasis mit halber Anforderung 6.350 Wh. Beide Speicher enden nach Bereitschaftsverlusten bei 9,78 %. Die günstigere Vergleichsbasis verfehlt das Warmwasserziel um 06:15 UTC um 295 Wh.

Mit `--html` speicherst du den Bericht und kannst jede Viertelstunde offline ansehen, mit `--json` erhältst du die 97 kumulierten Zählerstände sowie Anfangs- und Endladezustand jedes Speichers. `--target-wh` und `--departure-wh` ändern die Serviceziele. In der mit dem Feature `house` gebauten Haushaltsdemo steht derselbe Bericht unter **Day → Winter trial**.

<a href="../../../screens/winter-meter-day.png"><img src="../../../screens/winter-meter-day.png" width="600" style="max-width:100%;height:auto" loading="lazy" alt="Winterbeleg, der Zählersummen, Speicherladung und die Warmwasser-Unterdeckung der Vergleichsbasis vergleicht"></a>

### Eine E-Auto-Abfahrt prüfen {#check-an-ev-departure}

OCPP ist das Protokoll zwischen einer Ladestation und ihrem Managementsystem. Dieser Versuch lässt eine Haushalts-Wallbox und ihre Steuerung über lokale OCPP-1.6J-WebSockets laufen. Das Auto wird um 06:15 UTC angesteckt, die Station verliert um 06:30 die Stromversorgung und verbindet sich um 06:45 wieder, und das Auto fährt um 07:00 ab. Die 45 simulierten Minuten laufen in Sekunden ab.

```sh
cargo run -p hemsd --features house -- ev-departure
```

| Lauf | Was das Register am Ladeausgang belegt |
|---|---|
| Standard, Ziel 3.600 Wh | 1.200 Wh bis zur Wiederverbindung und 3.600 Wh bis zur Abfahrt. Das Ziel ist erreicht. |
| `--goal-wh 6000` | 4.750 Wh geliefert. Die 11-kW-Wallbox kann in der letzten Viertelstunde höchstens 2.750 Wh hinzufügen, die Unterdeckung beträgt also 1.250 Wh. |
| `--missing-close` | 1.200 Wh bis zur Wiederverbindung. Die Summe bei Abfahrt bleibt unbekannt. |

Die Zeile **Connection meter** umfasst die gesamten 45 Minuten: Mit dem Standardziel bezieht das Haus 4.281 Wh, davon 230 Wh während das Laden pausiert, und der Ladeausgang weist 3.600 Wh aus. Mit `--missing-close` ist die Netzsumme dieselbe, aber die letzte verifizierte Lieferung am Ladeausgang beträgt 1.200 Wh. PV-Erzeugung und Haushaltslasten laufen auf derselben Uhr wie der Ladeausgang, der Speicher ist deaktiviert.

Der Wächter liest vor jeder Ladeentscheidung die Leistung am Netzanschluss über Modbus TCP. Die Wallbox wendet ein Transaktionsprofil von 15 Minuten an, und ihr kumuliertes Wh-Register übersteht die Unterbrechung. Das Ziel wird am Ladeausgang gemessen; Ladezustand des Fahrzeugs und Ladeverluste liegen außerhalb dieses Versuchs.

### Eine Fahrzeugabfahrt verifizieren {#verify-a-vehicle-departure}

```sh
hemsd house --day winter --at 03:00 --with-ev --run
```

Dies nimmt eine dreiphasige Wallbox über Modbus TCP auf Loopback in Betrieb. Das Winterauto startet bei 18 kWh und braucht 38 kWh um 07:00 Berliner Simulationszeit. Öffne die Haushaltsansicht, um das Laden zu pausieren oder zu beschleunigen. Mit `--with-room --with-tank --manage-storage` teilen sich Heizung und Speicher den Netzanschlusszähler.

`just house-session-trial` vergleicht einen Start um 01:30 und um 02:00 mit 6 A je Phase bis zur Abfahrt um 07:00. Der Ladeausgang misst AC-Energie; das Auto meldet bei Abfahrt seine gespeicherte Energie.

| Ladebeginn | Lieferung am Ladeausgang | Auto um 07:00 | Ziel 38 kWh |
|---|---:|---:|---|
| 01:30 | 22,770 kWh | 38,946 kWh | Erreicht |
| 02:00 | 20,700 kWh | 37,044 kWh | 0,956 kWh zu wenig |

## Ein Benchmark-Szenario nachspielen {#replay-a-benchmark-scenario}

[SMART-HEMS-Benchmark](https://github.com/SMART-HEMS-Benchmark/smart-hems-benchmark) veröffentlicht Häuser als Szenario-JSON plus CSV-Dateien für Last, PV und Preise in Viertelstundenauflösung. `hemsd benchmark` lässt den Planer des Gateways über dieses Jahr laufen:

```sh
hemsd benchmark --scenario dataset/california-standard-residential.json \
  --load …/load/california/csv/10kwh_2024.csv \
  --pv …/pv/california/csv/10kw_2024.csv \
  --prices …/price/california/uk_format/california_hems_uk_format_2024.csv \
  --perfect-foresight
```

Jede Zeile nutzt dasselbe Haus, denselben Speicher und dieselben Viertelstunden:

| Zeile | Was über den Speicher entscheidet |
|---|---|
| Grid only | Nichts: keine PV, kein Speicher. Die E1-Basislinie des Benchmarks. |
| PV, no battery | Nichts: nur das Dach. |
| Self-consumption | Er lädt aus dem Überschuss und versorgt das Haus, so wie ein Heimspeicher ab Werk. |
| ems | Der Planer des Gateways, der stündlich neu plant, auf Basis dessen, was ein echtes Gateway wüsste: den veröffentlichten Tarif und die bereits gemessenen Viertelstunden. |
| ems, perfect foresight (bound) | Derselbe Planer, dem die tatsächliche Last und PV gezeigt werden, also das, was die AI-TOU-Strategie des Benchmarks sieht. Kein echtes Gateway kann das erreichen. |

Ergebnisse für das kalifornische Haus des Benchmarks von 2024, 10 kWp mit 20 kWh Speicher:

| Zeile | Kosten | Bezug | Einspeisung | SSR | Ersparnis |
|---|---:|---:|---:|---:|---:|
| Grid only | 1.455,97 | 3.654 kWh | 0 kWh | 0 % | −2.044,92 |
| PV, no battery | 22,11 | 1.910 kWh | 15.012 kWh | 48 % | −611,06 |
| Self-consumption | −588,95 | 0 kWh | 12.884 kWh | 100 % | 0,00 |
| ems | −1.497,96 | 1.258 kWh | 13.722 kWh | 66 % | 909,01 |
| ems, bound | −1.558,44 | 1.129 kWh | 13.562 kWh | 69 % | 969,49 |

- **Kosten** sind vorzeichenbehaftet und in der eigenen Einheit der Preisdatei angegeben; negative Kosten bedeuten also ein Jahr, das Geld eingebracht hat.
- **Ersparnis** wird gegen den Eigenverbrauch gemessen, die Zeile mit demselben Speicher.
- **SSR** (Autarkiegrad) ist 1 − Bezug/Last; Energie, die der Speicher über das Netz bewegt, zählt also dagegen.

Der kausale Planer erzielt 94 % dessen, was perfekte Voraussicht erzielt. Ein Teil davon tauscht Autarkie gegen Geld: Der Tarif zahlt 26 für eine abendliche Einspeisung und berechnet 12 für einen nächtlichen Bezug, also kauft ems nachts und verkauft zur Spitze. Zwei Mechanismen halten den Planer nahe an der Schranke: Jede Neuplanung korrigiert die PV-Prognose mit dem [Clear-Sky-Index der letzten Stunde](@/docs/forecasting.de.md#solar-production-and-roof-performance), und der Schiedsrichter [hält einen Speicher auf dem Netzwert des Plans](@/docs/architecture.de.md#the-arbiter), sodass eine falsche Prognose nicht zur Spitze bezahlt wird.

Ein Jahr dauert etwa sechs Minuten je ems-Zeile. `--replan 15m` folgt dem Plan enger und dauert viermal so lang; `--from` und `--days` verkürzen den Zeitraum. `--dispatch ems.csv` schreibt für jede Viertelstunde Speicher, PV, Bezug, Einspeisung und Ladezustand der ems-Zeile mit den eigenen Zeitstempeln der Eingabe, sodass jeder Auswerter die Zahlen nachrechnen kann; mit `--perfect-foresight` kommt die Zeile mit Voraussicht daneben nach `ems.bound.csv`. `--feed-in-limit 6` hält jede Zeile auf 6 kW am Netzanschluss. Mit `--json` erhältst du einen maschinenlesbaren Bericht.

### Bewertung der Haushaltsprognose {#household-forecast-score}

Unter den Kosten bewertet der Bericht die Lastprognose des Haushalts für sich: die Prognose des Planers neben drei Vergleichsprognosen aus [`probcast`](https://docs.rs/probcast) (dieselbe Viertelstunde vor zwei Tagen oder vor einer Woche und die letzten 28 Tage). Jede sagt um 14:00 den nächsten Tag voraus, und es zählen nur Tage, die alle vier vorhersagen konnten. Der Weighted Interval Score (WIS) bewertet das ganze 10–90-%-Band, der mittlere absolute Fehler (MAE) seinen Median, und „in band“ nennt, wie oft der Haushalt darin blieb; das sollten 80 % sein.

Der Bericht nennt eine Vergleichsprognose, die ems schlägt. Er braucht mehr als eine Woche Daten und weist darauf hin, wenn sich eine Lastreihe jede Woche wiederholt wie in der kalifornischen Datei: Der Wert der Vorwoche ist dann exakt, und der Vergleich sagt nichts über einen echten Haushalt.

### Die Prognose an gemessenen Haushalten bewerten {#score-the-forecast-on-metered-homes}

`hemsd forecast-score` bewertet dieselben Prognosen an gemessenen Haushalten, mit einer CSV je Haushalt:

```sh
hemsd forecast-score haus-a.csv haus-b.csv
```

```csv
time,load_w
2026-01-01T00:00:00+01:00,214
2026-01-01T00:15:00+01:00,198
```

`time` ist RFC 3339 und `load_w` die mittlere Leistung der Viertelstunde; wo nichts gemessen wurde, bleibt das Feld leer. Jede Zeile des Berichts vergleicht ems mit der besten Vergleichsprognose dieses Haushalts und nennt, womit ein Gateway dort planen würde: mit dem eigenen Profil oder allein mit den letzten vier Tagen. Eine Schlusszeile stellt die Frage ohne Rückschau: Die Prognose wird anhand der ersten Hälfte der Tage einmal für alle Haushalte gewählt und an der zweiten Hälfte bewertet.

Die Tabelle zeigt die Haushaltszähler aus [WPuQ](https://doi.org/10.5281/zenodo.5642902), Einfamilienhäuser in Niedersachsen (CC BY 4.0). Es fehlen die vier Häuser, deren Zähler hinter einer PV-Anlage sitzt, und Häuser, die weniger als 40 % des Jahres gemessen wurden. Das Modell wurde an 2019 gewählt; 2020 ist die Probe.

| Jahr | Haushalte | ems schlägt die beste Vergleichsprognose | WIS gegenüber der besten Vergleichsprognose | WIS gegenüber der 28-Tage-Klimatologie, zweites Halbjahr |
|---|---|---|---|---|
| 2019 | 32 | 28 | 0,976 | 0,981 |
| 2020 | 29 | 27 | 0,983 | 0,983 |

Die beste Vergleichsprognose wird je Haushalt im Rückblick gewählt; das könnte kein Gateway. Wo ems gegen sie verliert, sind es höchstens etwa 2 %.

### Wie das Replay die Dateien liest {#how-the-replay-reads-the-files}

Die Dateien des Benchmarks enthalten kW in Spalten namens `…_watth_value`, und ihre Zeitstempel tragen keine Zeitzone. Die zweite Zeile des Berichts nennt, wie beides gelesen wurde:

- **Einheit.** Die PV-Spitze wird mit der AC-Grenze des Wechselrichters verglichen (DC-Kapazität geteilt durch `dc_ac_size_ratio`). Eine Spitze bis zum 1,1-Fachen der Grenze gilt als kW. Eine Spitze zwischen einem Fünftel des 250-Fachen und dem 1,1 × 250-Fachen der Grenze gilt als Wh je Viertelstunde, denn ein kW über eine Viertelstunde sind 250 Wh. Alles andere wird mit Nennung beider Lesarten abgelehnt. `--series-unit kw|wh` gibt die Einheit stattdessen vor.
- **UTC-Versatz.** Der mittlere PV-Tag wird gegen den Clear-Sky-Tag an den Koordinaten der Datei angepasst und auf die nächste halbe Stunde gerundet. Die kalifornischen Dateien passen bei −08:14 und werden als −08:00 gelesen, Pacific Standard Time. Ein `--utc-offset`, der mehr als 90 Minuten von der Anpassung abweicht, wird abgelehnt, sofern nicht zusätzlich `--trust-offset` angegeben ist.

Eine Lücke, ein Duplikat, ein negativer oder nicht endlicher Wert, ein Feld in Anführungszeichen, eine Datei über 64 MiB oder ein Zeitraum über 400 Tage wird mit seiner Zeile abgelehnt. Das Replay füllt nie einen Wert auf.

### Was der Benchmark nicht abdeckt {#what-the-benchmark-does-not-cover}

- **Den Wächter.** Ein Benchmark-Haus hat keine Grenze nach § 14a, keine Sicherung und keine Gerätehüllkurve. Seine Topologie-Flags (`grid2ess`, `pv2grid`, `ess2grid`) begrenzen den Plan und die ausgeführte Viertelstunde, und der Bericht zählt jede Viertelstunde, in der die Ausführung den Plan beschnitten hat.
- **`final_soc`.** ems bewertet stattdessen die am Ende seines Horizonts verbleibende Energie; der Bericht nennt den Endladezustand.
- **Getrennte Lade- und Entladewirkungsgrade.** Der Simulator wendet ihr geometrisches Mittel in beide Richtungen an, sodass der Gesamtwirkungsgrad exakt ist.

## Eine Übergabe im Gebäude nachspielen {#replay-a-building-handover}

Das Gebäude-Gateway `bemsd` stellt ein nur lesbares Replay eines synthetischen Bürogebäudes mit zwei OCPP-1.6J-Ladestationen bereit. Führe `cargo run -p bemsd -- demo` aus und öffne [das simulierte Westgebäude](http://127.0.0.1:8081/). Die Übergabeseite, auf Deutsch, zeigt Netzreserve, PV, gemeinsame Lasten und die letzte Reduzierung der Ladeleistung.

Jede Station bezieht zunächst 14 kW und erhält eine Grenze von 12 kW, 24 kW für die Gruppe. Öffne **Nachweis je Ladestation** und wähle einen Fall; beim Neuladen bleibt der gewählte Fall erhalten.

| Fall | Was er zeigt |
|---|---|
| `?case=stale-charger` | Beide Stationen haben das Profil angenommen, aber für West-02 gibt es keinen zeitlich passenden Messwert, deshalb ist die Summe der Gruppe unbekannt. |
| `?case=idle-station` | West-02 meldet 0 kW. Beide Messwerte zählen, und die Summe der Gruppe lässt sich berechnen. |
| `?case=above-request` | Jede Station bezieht nach dem Herunterregeln 1 kW über ihrer Grenze: 26 kW um 09:12:15 gegenüber der Anforderung von 24 kW. Der Schnappschuss mit 24 kW um 09:15 gehört zu einer späteren Beobachtung. |
| [`?case=delayed-arrival&moment=deadline`](http://127.0.0.1:8081/?case=delayed-arrival&moment=deadline) | Um 09:12:15 fehlt der Messwert einer Station noch. Geh weiter bis zur Übergabe, um zu sehen, wann er eintraf und was er bestätigt; geh zurück zur ursprünglichen Unsicherheit. |
| *Bestätigung fehlt* | Dieselbe Anforderung, bei der die letzte Zählerprobe fehlt. |

### Wenn sich eine Ladestation wieder verbindet {#when-a-charger-reconnects}

Wähle unter **Beispielfall wechseln** den Fall **West-02 nach Verbindungsabbruch**. Zur Frist meldet West-01 12 kW, und West-02 ist getrennt. Folge **Weiter**: West-02 verbindet sich wieder und sendet einen Messwert von vor dem Abbruch erneut, deshalb bleibt die Summe der Gruppe unbekannt, bis die Proben von 09:13:30 MEZ eintreffen. Die Stationen melden dann 12 und 14 kW, 2 kW über der ursprünglichen Anforderung. **Zurück** stellt die Nachweise wieder her, die zum gewählten Zeitpunkt vorlagen.

### Die Heizreserve prüfen {#check-the-heating-reserve}

Öffne bei laufender Gebäudedemo die [Heizreserve](http://127.0.0.1:8081/comfort). BACnet/IP und KNX sind die Netze der Gebäudeautomation, die die Sensoren nutzen. Analog Input 1 meldet 21,5 °C über BACnet/IP.

- Solange der Datenpunkt gesund ist, können sich die beiden Stationen 24 kW teilen.
- Ein Sensorfehler bei derselben Temperatur hält 6 kW für die Heizung zurück.
- Verstummt der Datenpunkt, bleibt der letzte gute Messwert mit seinem Alter sichtbar.

Vergleiche in jedem Fall die angeforderte Obergrenze mit den unabhängig empfangenen Messwerten der Stationen. Das Budget von 24 kW und die Reserve von 6 kW sind Eingaben dieses Testaufbaus.

Öffne im Fall des Sensorfehlers **KNX-Zähler am Ladeabgang vergleichen**. Ein separater virtueller Abgangszähler sendet vorzeichenbehaftete Watt auf Gruppe `2/1/3` (DPT 14.056) über UDP auf Loopback. Alle drei Varianten nutzen dieselbe Stationssumme von 18 kW. Ein Abgangsmesswert von 22 kW zeigt eine Überschreitung um 4 kW. Ein Telegramm, das drei Sekunden vor der Frist der Stationen empfangen wurde, ist zu alt für einen Vergleich: Die Probe erlaubt 100 W Differenz und höchstens zwei Sekunden Empfangsalter.

## Ein Mietshaus steuern {#control-a-rented-building}

Ein Mietshaus hat einen Anschluss und viele Geräte: hier eine Wärmepumpe mit 9 kW, sechs Wallboxen der Mietparteien mit je 11 kW über OCPP 1.6J und ein Dach mit 30 kWp. Führe aus:

```sh
cargo run -p bemsd -- building          # das Journal, zum Lesen
cargo run -p bemsd -- building --json   # der Tag als ein JSON-Dokument
```

Der Netzbetreiber reduziert den Anschluss von 18:00 bis 20:00 auf das EMS-Minimum für die sieben steuerbaren Geräte des Hauses, 18,06 kW [BK6-22-300 A1 4.5.2]. Derselbe Wächter, der jeden Haushalt schützt, teilt es jede Minute auf:

- Eine Wallbox läuft mit ihren 6 A oder gar nicht. Reicht das Budget nicht für jede laufende Wallbox, entscheidet die Priorität aus dem Mietvertrag, wer wartet; die Wärmepumpe erhält, was die Mindestwerte übrig lassen.
- Jede Wallbox-Grenze geht als `ChargePointMaxProfile` in Watt an eine Station, die mit ihrem eigenen, für diesen Lauf erzeugten Passwort zugelassen ist.
- Eine Station, die ihr Profil nicht bestätigt, wird nicht mehr gesteuert: Der Wächter rechnet ihren gemessenen Bezug, ohne Messwert ihre Nennleistung, bevor er den Rest verteilt. Ein Messwert, der keine Zahl ist, ist kein Messwert.

```text
§ 14a instruction 18:00–20:00: 18.1 kW at the connection, the EMS minimum for its devices; the devices drew at most 18.1 kW
00:00  wallbox-6      11.0 kW  profile not confirmed: counted at its nameplate
18:00  waermepumpe     1.5 kW  § 14a EnWG limit
18:00  wallbox-2       5.6 kW  § 14a EnWG limit
18:38  wallbox-1       4.5 kW  § 14a EnWG limit
```

Das Journal hält jede Grenze fest, die ein Gerät erhalten hat, mit Zeit, Wert, Grund und ob das Gerät sie bestätigt hat. Es nennt Geräte bei ihrer Kennung, nie Mietparteien. Der Tag läuft auf einer logischen Uhr, das Journal ist deshalb bei jedem Lauf gleich.

## Verteilungen in der Energiegemeinschaft vergleichen {#compare-community-allocations}

Eine Energiegemeinschaft teilt die Erzeugung ihrer Mitglieder jede Viertelstunde nach einem vereinbarten Verteilschlüssel auf ([§ 42c EnWG erklärt](@/docs/background.de.md#ss-42c-enwg-sharing-with-the-neighbours)). Führe aus:

```sh
cargo run -p bemsd -- community --viewer coordinator
```

Öffne [das Verteilungs-Replay](http://127.0.0.1:8083/) und melde dich mit den im Terminal ausgegebenen Zugangsdaten an.

1. Vergleiche die beiden Schlüssel bei 10 kWh Angebot. Der statische Schlüssel lässt 3 kWh unverteilt; der kaskadierende Schlüssel weist diese 3 kWh dem Mitglied mit ungedecktem Bedarf zu.
2. Wechsle zum zweiten 02:00-Intervall der Zeitumstellung im Herbst und prüfe seinen UTC-Versatz.
3. Fehlt der Messwert eines Mitglieds, sieht der Koordinator eine unvollständige Abdeckung, und die endgültige Verteilung wird zurückgehalten.
4. Wähle **Welche Messung entscheidet?** und decke mit der Tastatur Zähler A oder B auf. Die Seite zeigt, was dieser einzelne Messwert belegt, und hält die endgültigen Anteile zurück, bis beide Zähler gemessen sind. Zurück und Neuladen stellen den gewählten Nachweis wieder her.

Starte mit `--viewer member-a` und den neuen Zugangsdaten neu, um den eigenen Anteil eines Mitglieds zu sehen. Die anderen Betrachter sind `member-b` und `former-member`.

## Eine Industrieschicht nachspielen {#replay-an-industrial-shift}

Das Industrie-Gateway `cemsd` stellt ein Replay eines Werks bereit, dessen mittlerer Viertelstundenbezug seinen Leistungspreis bestimmt. Für eine fünfminütige Version im Browser probiere die [Lastspitzen-Challenge](@/peak-challenge.de.md); sie nutzt denselben Zählerverlauf. Die lokale Demo fügt veraltete Zählerstände, eine unsichere Speicherkapazität und die doppelte Stunde der Zeitumstellung hinzu.

Führe `cargo run -p cemsd -- demo` aus und öffne [das Replay der Industrieschicht](http://127.0.0.1:8082/).

| Einsatz des Speichers | Mittelwert der Viertelstunde |
|---|---:|
| 02:55 UTC+2 | 1.100 kW |
| 02:57 UTC+2 | 1.116 kW |
| Keiner (ursprünglicher Abschluss um 02:00 UTC+1) | 1.140 kW |

Der 120-kW-Speicher hält den Mittelwert nur dann bei 1.100 kW, wenn er früh eingesetzt wird. Deck den unveränderten Zählerverlauf auf, um den ursprünglichen Abschluss zu sehen. Die Speichervariante nutzt einen synthetischen festen Jahresleistungspreis. Dieselben Zahlen stehen unter `/v1/demo/industrial?moment=delayed`.

## Eine Schicht gegen ihren Zähler prüfen {#check-a-shift-against-its-meter}

```sh
cargo run -p cemsd -- reconcile crates/ems-sim/fixtures/shift-trace.json
cargo run -p cemsd -- reconcile --format html crates/ems-sim/fixtures/shift-trace.json > review.html
```

Der Befehl vergleicht ein kumuliertes Bezugsregister mit der abgeschlossenen Viertelstundenenergie des Abrechnungszählers für eine Marktlokation. Liefere ganze Wh, ausdrückliche UTC-Versätze und eine Toleranz in Wh; jeder abgeschlossene Messwert verwendet den Beginn seines Intervalls. Exportiere vor dem Lauf die neuesten korrigierten Werte. Das Beispiel überquert die doppelte Stunde der Zeitumstellung im Herbst, und seine beiden Differenzen sind 0 Wh und +1 Wh (Register minus abgeschlossener Zähler).

Öffne `review.html` offline. **Go to first exception** springt zur betroffenen Viertelstunde, und **Next exception** überspringt übereinstimmende Intervalle. Jede Viertelstunde zeigt beide Messwerte, die vorzeichenbehaftete Differenz und ihren Berliner Versatz.

| Ergebnis | Ausgabe |
|---|---|
| Alle Viertelstunden innerhalb der Toleranz | Abdeckung und größte Differenz im Terminal; der JSON-Bericht auf stdout |
| Fehlende Grenze, fallendes Register, fehlendes abgeschlossenes Intervall oder zu große Differenz | Exit-Code ungleich null, mit dem Intervallbericht |
| Widersprüchliche Duplikate oder fehlerhafte Eingabe | Diagnose auf stderr |

Eingabedateien sind auf 4 MiB begrenzt und das Fenster auf 31 Tage. Wie du das Register von einem laufenden OPC-UA-Server erfasst, steht unter [Einen industriellen OPC-UA-Zähler in Betrieb nehmen](@/docs/devices.de.md#commission-an-industrial-opc-ua-meter).

## Eine Anforderung eines Aggregators nachspielen {#replay-an-aggregator-request}

OpenADR ist das Demand-Response-Protokoll zwischen dem Server eines Aggregators (VTN) und dem Client eines Standorts (VEN). Diese optionale Simulation nutzt OpenADR 3 (1.1.0):

```sh
cargo run --locked -p cemsd --features openadr -- openadr
cargo run --locked -p cemsd --features openadr -- openadr --cancel-before-dispatch --json
```

Der erste Befehl startet einen temporären Aggregator und einen Standort-Client auf Loopback. Der Aggregator fordert einen **Mittelwert von 1.100 kW über eine Viertelstunde** an und nutzt dazu die private Nutzlast `EMS_QUARTER_MEAN_LIMIT` in `KW`; eine momentane Obergrenze für den Bezug wäre eine andere Bedingung. Ein früher Start des Speichers ergibt eine Projektion von 1.100 kW, Warten eine von 1.116 kW. Das aufgezeichnete Intervall enthält 285 kWh, im Mittel 1.140 kW, und nur diese aufgezeichnete Energie geht in den Nutzungsbericht ein. Der zweite Befehl zieht das Ereignis vor dem Einsatz zurück. Mit `--json` erhältst du bei beiden Läufen einen maschinenlesbaren Beleg.
