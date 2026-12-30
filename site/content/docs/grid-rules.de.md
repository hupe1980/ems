+++
title = "Deutsche Netzregeln"
description = "Wie ems die Dimmung nach § 14a EnWG und die Einspeisebegrenzung nach § 9 EEG anwendet, negative Preise nach § 51 EEG bepreist und MiSpeL und § 42c abbildet."
weight = 6

[extra]
meta_title = "§ 14a EnWG und § 9 EEG im Energiemanager"
group = "Control and metering"
+++

ems setzt die deutschen Netzregeln für einen Haushalt in seinem Wächter durch, dem Teil des Gateways, der jeden Befehl in jedem Takt prüft: die Mindestleistung nach § 14a EnWG, wenn der Netzbetreiber steuerbare Geräte dimmt, die Einspeisebegrenzung nach § 9 EEG, die Hausabsicherung und die Grenzen jedes Geräts. Außerdem bepreist es die Einspeisung nach § 51 EEG, hält jede Reduzierung als Nachweis fest und rechnet MiSpeL-Speicher und Energy Sharing nach § 42c EnWG ab. Der Wächter arbeitet mit der angemeldeten Ausstattung der Anlage, den Inbetriebnahmedaten, dem Mess- und Steuerungsstatus und der aktuellen Vorgabe des Netzbetreibers. Neu bei diesen Regeln? Beginne mit [dem deutschen Energiemarkt in Kürze](@/docs/background.de.md).

## § 14a EnWG: welche Geräte, und wie weit herunter {#ss-14a-enwg-which-devices-and-how-far-down}

§ 14a EnWG erlaubt dem Netzbetreiber, steuerbare Verbraucher zu reduzieren, wenn das örtliche Netz überlastet ist; im Gegenzug zahlt der Haushalt ein geringeres Netzentgelt (Modul 1, 2 oder 3). Eine private Wallbox, eine Wärmepumpe einschließlich ihrer Zusatzheizungen, eine Raumkühlung oder ein Batteriespeicher, der aus dem Netz lädt, gilt als steuerbare Verbrauchseinrichtung (SteuVE), wenn ihre Anschlussleistung mehr als 4,2 kW beträgt [BK6-22-300 A1 2.4.1]. Kleinere Wärmepumpen oder Kühlgeräte derselben Kategorie hinter einem Anschluss werden addiert: Zwei Wärmepumpen mit je 3 kW zählen als ein Gerät mit 6 kW [BK6-22-300 A1 2.4.2]. Die Bundesnetzagentur addiert [je Betreiber](https://www.bundesnetzagentur.de/DE/Vportal/Energie/SteuerbareVBE/artikel.html): Gib bei einem Gerät des Vermieters oder eines Contractors `operated_by` an, dann zählt es für sich. Für Geräte, die vor 2024 in Betrieb genommen wurden, können Übergangsregeln gelten [BK6-22-300 A1 10]; melde sie mit `legacy_status` unter `[site.declared.waermepumpe]` an. [Hinweise und Festlegung der Bundesnetzagentur](https://www.bundesnetzagentur.de/DE/Vportal/Energie/SteuerbareVBE/start.html).

Bei Steuerung über einen Energiemanager darf der Netzbetreiber die gesamte Anlage auf eine Mindestleistung reduzieren, die der Haushalt nach Belieben auf seine Geräte verteilen darf. Die Mindestleistung hängt von der Zahl der steuerbaren Geräte und der installierten Wärmepumpen- und Kühlleistung ab [BK6-22-300 A1 4.5]:

```text
P_min = base + (n − 1) × GZF(n) × 4,2 kW

base = max(0,4 × ΣP_Wärmepumpe ; 0,4 × ΣP_Raumkühlung)  wenn eine Wärmepumpen-
                                                          oder Kühlgruppe über
                                                          11 kW dabei ist
     = 4,2 kW                                             sonst
```

GZF ist der Gleichzeitigkeitsfaktor [BK6-22-300 A1 4.5.2]:

| Geräte | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 oder mehr |
|---|---|---|---|---|---|---|---|---|
| GZF | 0,80 | 0,75 | 0,70 | 0,65 | 0,60 | 0,55 | 0,50 | 0,45 |

## Der netzwirksame Leistungsbezug: warum ein Dach die Obergrenze anhebt {#the-netzwirksamer-leistungsbezug-why-a-roof-lifts-the-ceiling}

Die Reduzierung begrenzt den Netzbezug, der den steuerbaren Geräten zuzurechnen ist (netzwirksamer Leistungsbezug) [BK6-22-300 A1 2.3], nicht ihren gesamten Verbrauch. Vor Ort genutzter Solarstrom kommt deshalb zur Obergrenze hinzu. Ein Dach, das 4 kW erzeugt, während die übrigen Verbraucher 1,2 kW beziehen, lässt 2,8 kW Solarstrom für die gesteuerten Geräte übrig; bei einer Netzbezugsgrenze von 4,2 kW können sie sich 7 kW teilen, solange diese Messwerte gelten.

Der Wächter rechnet eine Speicherentladung nur an, wenn sie gemessen, anhaltend und mit dem Befehl für diesen Takt vereinbar ist. Ein nicht erreichbares steuerbares Gerät kann trotzdem Leistung beziehen, also reserviert der Wächter dessen möglichen Bezug und kennzeichnet die Annahme. Eine nicht gemessene Last schafft nie Spielraum für Einspeisung. Sicherungen, Phasengrenzen und Einspeisebegrenzungen gelten durchgehend. [Wächter und gemeinsame Grenzen](@/docs/architecture.de.md#two-kinds-of-limit-and-the-difference-matters).

Der Wächter prüft jede Grenze an den Zählern, nie an dem, was der Plan über das Haus annimmt.

## Die EEBUS-Begrenzungsmaschine {#the-eebus-limitation-machine}

Die Grenze des Netzbetreibers erreicht das Haus über eine Steuerbox, die mit dem Smart-Meter-Gateway eingebaut wird und mit dem Gateway über EEBUS spricht. Das Gateway folgt dem EEBUS-Zustandsautomaten für die Begrenzung der Leistungsaufnahme (LPC), und der Wächter wendet die Grenze des aktuellen Zustands an:

| Zustand | Bedeutung |
|---|---|
| `init` | Gerade neu gestartet; durch den Failsafe-Wert begrenzt |
| `unlimited/controlled` | In Verbindung, keine Grenze aktiv |
| `limited` | Eine Grenze des Energy Guard ist in Kraft |
| `failsafe` | Der Heartbeat ist ausgeblieben; der Failsafe-Wert gilt |
| `unlimited/autonomous` | So lange ohne Verbindung, dass der Failsafe aufgehoben wurde |

Ein Gerät, das während eines Netznotfalls neu startet, kommt begrenzt zurück, nicht mit voller Leistung. Bleibt der Heartbeat der Steuerbox aus, gilt der Failsafe-Wert; erst nach der Mindestdauer des Failsafe führt ein anhaltender Verbindungsverlust in den autonomen Betrieb. Die Einrichtung zeigt das Alter des Heartbeats, und der Nachweis unterscheidet zwischen dem Empfang einer Grenze und der beobachteten Reaktion des Geräts. [Gerätediagnose](@/docs/devices.de.md).

Das Gateway hält immer einen Failsafe-Wert: `failsafe_kw` aus den Einstellungen des EEBUS-Treibers, sonst das eigene § 14a-Minimum des Standorts [BK6-22-300 A1 4.5.2], gehalten für `failsafe_hours` (Standard 2). Eine Dauer außerhalb von zwei bis 24 Stunden [LPC-022] oder eine negative oder ungültige Leistung beendet den Start, statt still begrenzt zu werden.

## § 9 EEG: zwei Begrenzungen mit unterschiedlichem Bezug {#ss-9-eeg-two-caps-with-different-references}

Am Netzanschlusspunkt gelten zwei Einspeisegrenzen, und sie messen sich an unterschiedlichen Größen:

| Grenze | Bezugsgröße | 9,8-kWp-Dach, 8-kW-Wechselrichter |
|---|---|---|
| Gesetzliche Begrenzung, zum Beispiel 60 % (§ 9 Abs. 2 EEG) | Installierte Modulleistung | 5,88 kW |
| EEBUS-Einspeisefaktor, zum Beispiel 50 % | AC-Nennleistung der Wechselrichter | 4 kW |

Der Wächter wendet die niedrigere an, neben allen anderen Beschränkungen der Anlage.

### Welche Begrenzung für ein Dach gilt {#which-cap-applies-to-a-roof}

Das Inbetriebnahmedatum bestimmt das Recht, und die Anlage behält es (§ 100 EEG). Für ein Dach unter 100 kW, dessen Strom nicht direkt vermarktet wird:

| Inbetriebnahme | Einspeisebegrenzung | Endet mit dem Steuerbarkeitstest |
|---|---|---|
| Vor 2023 | 70 % der Modulleistung, wenn die Anlage ihre Pflicht so erfüllt hat | Ja |
| 2023 bis 24.02.2025 | Keine | – |
| 25.02.2025 bis 2026 | 60 % | Ja |
| Ab 2027, unter 20 kW | **50 %** | Ja |
| Ab 2027, unter 20 kW, mit 20 kW oder mehr auf dem Gebäude | **60 %** | Ja |
| Ab 2027, ab 20 kW | **50 %** | **Nein**, und auch die Direktvermarktung hebt sie nicht auf |

Der Steuerbarkeitstest ist der erste erfolgreiche Test des Netzbetreibers, dass er die Anlage steuern kann. Der Einbau des Zählers genügt nicht: Setze `imsys_control_device = true` unter `[site.para9]` erst nach dem Test. Teilanlagen aus verschiedenen Jahren werden jede nach ihrer eigenen Regel begrenzt; Teilanlagen, die innerhalb von zwölf Monaten in Betrieb gehen, zählen für die 20-kW-Grenze als eine.

Für die Leistungsstufen zählen auch Anlagen anderer Betreiber auf demselben Grundstück oder Gebäude, wenn sie innerhalb derselben zwölf Kalendermonate in Betrieb gegangen sind (§ 9 Abs. 3 S. 1). Für die dauerhaften 50 % zählen sie nicht, denn dort geht es um die Anlagen eines Betreibers (S. 5). Das Gateway kann sie nicht sehen. Trage ihre Summe deshalb als `others_kwp` unter `[site.para9]` ein, oder `0`, wenn es keine gibt. Bis dahin rechnet es nur mit den eigenen Anlagen und sagt das auf der Haushaltsseite und beim Start. Eine Anlage in der 20-kW-Stufe braucht außerdem eine Einrichtung, mit der der Netzbetreiber sie ferngesteuert reduzieren kann (§ 9 Abs. 2 S. 1 Nr. 2 lit. a).

Drei Angaben unter `[site.para9]` ändern die Antwort: `legacy_70_percent` für eine auf 70 % begrenzte Anlage von vor 2023, `steckersolargeraet` für ein Steckersolargerät innerhalb beider Größengrenzen und `zero_feed_in`.

Die Begrenzungen ab 2023 kommen aus [`eeg`](https://docs.rs/eeg). Quellen: [§ 9 EEG 2023](https://www.gesetze-im-internet.de/eeg_2014/__9.html), [EEG 2027, BGBl. 2026 I Nr. 426](https://www.recht.bund.de/bgbl/1/2026/426/VO.html).

### Nulleinspeisung {#zero-feed-in}

Ein Betreiber kann dem Netzbetreiber erklären, dass seine Anlage nichts einspeist (*Nulleinspeiseanlage*, § 3 Nr. 36b EEG 2027). Die prozentualen Begrenzungen gelten dann nicht (§ 9 Abs. 2c), auch nicht für ältere Anlagen (§ 100 Abs. 10). Setze `zero_feed_in = true`, sobald die Erklärung abgegeben ist: Der Wächter hält die Einspeisung bei null, Speicher und flexible Geräte nehmen auf, was sie können, und der Wechselrichter wird für den Rest abgeregelt. Das Gateway nimmt eine Nulleinspeisung nie von sich aus an.

### § 51: welche Fassung für ein Dach gilt {#ss-51-which-version-governs-a-roof}

Eine Begrenzung legt fest, wie viel Leistung eine Anlage einspeisen darf. § 51 EEG entscheidet, ob eine Viertelstunde mit negativem Spotpreis überhaupt vergütet wird. § 100 EEG hält eine Anlage auf der Fassung, die zu ihrem Inbetriebnahmedatum galt:

| Inbetriebnahme | Bei negativen Spotpreisen |
|---|---|
| Vor 2016 | Vergütet |
| 2016 bis 2022 | Unter 500 kW vergütet |
| 2023 bis 24.02.2025 | Unter 400 kW vergütet |
| 25.02.2025 bis 2026 | Unter 2 kW vergütet. Unter 100 kW vergütet bis zum Ende des Kalenderjahres, in dem das intelligente Messsystem eingebaut wird, danach in keiner negativen Viertelstunde mehr |
| 2027 bis 2029 | Unter 100 kW und in der Abnahme des Netzbetreibers vergütet bis zum Ende des Kalenderjahres, in dem das intelligente Messsystem eingebaut wird; sonst nicht vergütet. Die Zahlungen des EEG 2027 brauchen vorher die Genehmigung der Europäischen Kommission (§ 104) |
| Ab 2030 | Nicht bepreist: Die Regel verwendet auch einen Intraday-Referenzpreis, der noch nicht festgelegt ist |

Das Gateway liest `commissioned` in `[site.declared.pv]` und `imsys_since` in `[site.para9]`. Der Steuerbarkeitstest, der die Begrenzung nach § 9 aufhebt, ist eine eigene Tatsache und wirkt hier nicht. Fehlt ein Datum, nennen `hemsd run --check` und `hemsd doctor` es, und eine negative Viertelstunde bleibt unbepreist, bis es gesetzt ist. Eine größere Anlage eines älteren Jahrgangs verliert ihre Förderung nur bei längeren Folgen negativer Stunden; diesen Fall meldet das Gateway als nicht abgerechnet.

Die Regel kommt aus [`eeg`](https://docs.rs/eeg). [Behandlung im Tarif](@/docs/tariffs.de.md#ss-51-eeg-negative-prices-can-earn-nothing) · [§ 51 EEG](https://www.gesetze-im-internet.de/eeg_2014/__51.html) · [§ 100 EEG](https://www.gesetze-im-internet.de/eeg_2014/__100.html).

## Der Nachweis {#the-evidence-record}

Jede Reduzierung hinterlässt einen Nachweis mit Zeitpunkt, angeforderter Grenze, steuernder Quelle und gemessener Reaktion. Ein Gerät kann schon unter seiner zulässigen Obergrenze liegen, wenn die Vorgabe eintrifft, deshalb hält der Nachweis auch fest, ob ein Befehl nötig war, wie das Gerät geantwortet hat und welche Messwerte vorlagen. Wird die Uhr des Gateways währenddessen gestellt, behält der Nachweis einen Messwert pro Minute und die tatsächliche Dauer und nennt, wann und um wie viel die Uhr gestellt wurde. Berechtigte Aufrufer lesen Ereignis- und Intervalldaten über histd. [Speicherung und Exporte in der Flotte](@/docs/services.de.md).

## Modul 3: zeitvariable Netzentgelte {#modul-3-time-variable-network-charges}

Modul 3 ergänzt die pauschale Reduzierung aus Modul 1 um ein zeitabhängiges Netzentgelt: Der örtliche Netzbetreiber veröffentlicht auf seinem Preisblatt Standard-, Niedrig- und Hochlastfenster. Konfiguriere den Kalender des Netzbetreibers für die Anlage unter `[tariff.modul3]`. Ein günstiges Netzentgeltfenster kann mit einem teuren Energiepreis zusammenfallen, deshalb vergleicht der Planer den kombinierten Endkundenpreis jeder Viertelstunde. [Tarife](@/docs/tariffs.de.md#modul-3-time-variable-network-charges) · [Überblick der Bundesnetzagentur](https://www.bundesnetzagentur.de/DE/Vportal/Energie/SteuerbareVBE/start.html).

## MiSpeL: welche Kilowattstunde grün war {#mispel-which-kilowatt-hour-was-green}

Ein Batteriespeicher oder ein bidirektionales Ladegerät kann Energie vom Dach und aus dem Netz aufnehmen. MiSpeL (Marktintegration von Speichern und Ladepunkten, eine Festlegung der Bundesnetzagentur) entscheidet, wie viel von dem, was den Speicher verlässt, sein Umlagenprivileg und seine Marktprämie behält. Sie bietet drei Wege, gemischt genutzte Speicher abzurechnen:

| Option | Für | Was ems berechnet |
|---|---|---|
| Ausschließlichkeit | Einen Speicher, der nie aus dem Netz geladen wird | Nichts: alles ist grün |
| Abgrenzungsoption (Anlage 1) | Jeden anderen Speicher | Gemessene Flüsse, Viertelstunde für Viertelstunde, je Kalendermonat summiert |
| Pauschaloption (Anlage 2) | Solar bis 30 kWp hinter einem Zähler | Eine vereinfachte Rechnung, je Kalenderjahr summiert |

Die Regeln gelten ab dem 21.10.2026 [MiSpeL Tenor 8]. Bis zum 30.09.2027 brauchen sie die Zustimmung von Netz- und Messstellenbetreiber, und die Pauschaloption gilt erst ab dem Monat nach der beihilferechtlichen Genehmigung durch die Europäische Kommission [MiSpeL Tenor 9]. Die Anlage meldet ihre Option sowie die zutreffenden Daten und Zustimmungen an. [Festlegung und Anlagen der Bundesnetzagentur](https://www.bundesnetzagentur.de/DE/Fachthemen/ElektrizitaetundGas/ErneuerbareEnergien/EEG_Aufsicht/MiSpeL/start.html).

Die Abrechnung verwendet Kalenderzeiträume und exakte Dezimalmengen. Fehlt ein Markt- oder Förderpreis, bleibt die gemessene Energie verfügbar, und die Abrechnungsroute nennt die betroffene Zeitscheibe; ein Preis von null ist eine gültige Eingabe. Korrigierte Register behalten ihre früheren Fassungen, sodass sich ein Export für jeden beliebigen Zeitpunkt reproduzieren lässt. [Verlauf und Abrechnung der Anlage](@/docs/services.de.md#site-history-and-settlement).

## § 42c EnWG: Strom mit den Nachbarn teilen {#ss-42c-enwg-sharing-electricity-with-the-neighbours}

§ 42c EnWG erlaubt Teilnehmern, Strom aus einer gemeinsam genutzten Anlage über das öffentliche Verteilnetz zu teilen. Sie vereinbaren einen Aufteilungsschlüssel, und Erzeugung und Verbrauch jeder Viertelstunde begrenzen, wie viel ein Mitglied erhalten kann. In der Gebäude-Demo lässt ein statischer Schlüssel Energie unverteilt, wenn der Bedarf eines Mitglieds unter seinem Anteil liegt; ein kaskadierender Schlüssel weist diesen Rest einem Mitglied mit ungedecktem Bedarf zu. [Demo zur Aufteilung in der Gemeinschaft](@/docs/simulation.de.md#compare-community-allocations) · [§ 42c EnWG](https://www.gesetze-im-internet.de/enwg_2005/__42c.html).
