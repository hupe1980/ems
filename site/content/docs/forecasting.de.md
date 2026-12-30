+++
title = "Energieprognosen für den Haushalt"
description = "Wie ems Ertrag der PV-Anlage und Haushaltsverbrauch je Viertelstunde prognostiziert, vom Zähler lernt und Prognosen mit Bias, MAE, Abdeckung und CRPS bewertet."
weight = 9

[extra]
group = "Control and metering"
+++

Das ems-Gateway prognostiziert für jede Viertelstunde der nächsten zwei Tage die Solarerzeugung auf dem Dach, den Haushaltsverbrauch, die Verfügbarkeit des E-Autos und die Gebäudetemperatur, damit der Planer heute Abend entscheiden kann, was er mit der Sonne von morgen anfängt. Es verbindet eine Wetterprognose und die Geometrie des Dachs mit der eigenen Zählerhistorie des Haushalts und gibt jede Prognose als Band plausibler Ergebnisse statt als einzelne Zahl an. Ein breites Band bedeutet, dass es riskanter ist, einen Batteriespeicher oder ein E-Auto allein nach dem Median einzuplanen.

| Eingabe | Wie das Gateway sie schätzt |
|---|---|
| PV-Anlage auf dem Dach | Sonnengeometrie, Einstrahlung, Modulausrichtung und -temperatur, Umwandlung und Kappung im Wechselrichter, dann eine Korrektur, die am eigenen Dach gelernt wird |
| Haushaltslast | Die Viertelstunden der letzten acht Wochen, nach Aktualität und nach Tagtyp, mit einer Vorannahme bei wenigen Beobachtungen |
| Verfügbarkeit des E-Autos | Ankunft, Abfahrt und Ladestand aus der Ladehistorie nach Wochentag, ersetzt durch frische Beobachtungen des Geräts |
| Gebäudetemperatur | Ein thermisches Modell, angepasst an aussagekräftige Zeiträume mit Innen- und Außentemperatur und Heizdaten |

Das Wetter kommt von `forecastd`, dem Wetterdienst der Flotte; sein eigenes Dach modelliert das Gateway selbst. [Dienste der Flotte](@/docs/services.de.md).

## Solarerzeugung und Leistung des Dachs {#solar-production-and-roof-performance}

Beschreibe das Dach als seinen Wechselrichter und jede Modulfläche dahinter, eine bis vier Flächen:

```toml
[site]
pv_ac_kw = 8.0
pv_planes = [{ kwp = 6.0, tilt_deg = 15.0, azimuth_deg = 90.0 },
             { kwp = 6.0, tilt_deg = 15.0, azimuth_deg = 270.0 }]
```

Die Neigung ist 0° für flach und 90° für senkrecht; der Azimut läuft im Uhrzeigersinn von Norden (90° Ost, 180° Süd, 270° West). Die Ausrichtung entscheidet, wann das Dach erzeugt: Ein Ost-West-Dach hat zwei Schultern, wo ein Süddach eine Mittagsspitze hat, und die gelernte Korrektur kann die eine Form nicht in die andere verwandeln. Die Flächen teilen sich den Wechselrichter, also kappt die Anlage an ihrer Summe.

Das Modell aus dem Crate [renewables](https://crates.io/crates/renewables) verkettet:

- den Sonnenstandsalgorithmus des NREL mit Refraktion, gemittelt über jede Viertelstunde;
- die Aufteilung der Einstrahlung in Direkt- und Diffuslicht nach DIRINT;
- die Transposition nach Perez auf jede Fläche;
- die Zelltemperatur nach Faiman;
- die Verluste und die Wechselrichterkurve nach PVWatts.

Ein Wechselrichter verliert bei geringer Last anteilig mehr Leistung und kappt oberhalb seiner AC-Nennleistung; beides spielt bei einem kleinen Dach in der Morgendämmerung und an klaren Sommertagen eine Rolle. Zusätzlich zum Modell lernt das Gateway eine multiplikative Korrektur je lokaler Stunde, sodass regelmäßige Verschattung am Morgen die Prognose für diesen Teil des Tages senkt.

### Korrektur für die heutigen Wolken {#correcting-for-today-s-clouds}

Die gelernte Korrektur beschreibt den durchschnittlichen Tag; an einem bedeckten Morgen erwartet sie trotzdem einen klaren Nachmittag. Für die nächsten Stunden nutzt das Gateway deshalb auch den Klarhimmelindex des Dachs, das Verhältnis dessen, was das Dach in der letzten Stunde erzeugt hat, zu dem, was das Modell vorhergesagt hat:

- jede Neuplanung gewichtet den Index für die nächste Viertelstunde voll und blendet mit einer Zeitkonstante von zwei Stunden zur gelernten Korrektur über;
- nach einer Nacht oder mehr als einer Stunde ohne Messwert wird allein die gelernte Korrektur verwendet;
- Messwerte, bei denen das Modell weniger als 100 W vorhersagt, etwa in der Morgendämmerung, werden ignoriert;
- der Index ist auf das 1,5-Fache des Modells begrenzt.

### Leistungsverlust des Dachs erkennen {#detecting-a-loss-in-roof-performance}

Eine langsamere Überwachung vergleicht die jüngste Leistung des Dachs mit einer längeren Basislinie. So lässt sich ein anhaltender Verlust erkennen, etwa durch Verschmutzung oder einen ausgefallenen String, den die adaptive Korrektur bereits aufgefangen hat. Ihre Einstrahlung ist modelliert, nicht gemessen; nimm eine Veränderung also als Anlass, die Anlage zu prüfen. Eine messtechnische Leistungsbewertung braucht einen unabhängigen Einstrahlungssensor und Zähler.

## Haushaltsverbrauch {#household-demand}

Das Gateway behält die Viertelstunden der letzten acht Wochen und mittelt zwei Sichten darauf:

- alle Tage der letzten vier Wochen; das sind viele Messwerte, und sie folgen der Jahreszeit;
- Tage gleichen Typs (Werktag, Samstag, Sonntag oder Feiertag) aus allen acht Wochen; so gleicht ein Sonntagmittag keinem Dienstagmittag.

Jede Sicht nimmt die zwei Viertelstunden davor und danach hinzu, denn niemand kocht jeden Tag zur selben Minute Tee.

Manche Veränderung ist schneller: Eine Familie kommt aus dem Urlaub zurück, oder ein Trockner läuft wochenlang. Das Gateway bewertet seine Prognose an jedem abgeschlossenen Tag gegen eine zweite, die nur auf den letzten vier Tagen beruht, und plant mit der, die in den letzten zwei Wochen besser war.

An 61 gemessenen Haushaltsjahren aus Niedersachsen schlug das in 55 Fällen die beste einfache Vergleichsprognose des Haushalts. [Wie gemessen wurde](@/docs/simulation.de.md#score-the-forecast-on-metered-homes).

## Der erste Abend {#the-first-evening}

Ein neues Gateway hat noch keine Historie, also schätzt es den Haushaltsverbrauch aus einem synthetischen Lastprofil mit Morgen- und Abendspitze nach dem örtlichen Feiertagskalender (`bundesland`). Skaliere es, indem du den jährlichen Verbrauch der Haushaltsgeräte ohne Wärmepumpe, E-Auto-Laden und Batteriespeicher angibst:

```toml
[site]
household_kwh_per_year = 3500
```

Ohne diese Zahl skaliert das Gateway das Profil anhand eines plausibilisierten aktuellen Zählerstands und passt es an den Haushalt an, sobald für alle 96 Viertelstunden eines Tagtyps Messwerte vorliegen. Nach vier Beobachtungen einer bestimmten Viertelstunde und eines Tagtyps liefert allein die gemessene Historie die Prognose für diese Zelle. Das Gelernte übersteht Neustarts.

## Prognosequalität lesen {#reading-forecast-quality}

Die Tages- und Monatsansicht vergleichen Prognosen mit beobachteten Ergebnissen überall dort, wo genug Messwerte die Viertelstunde abdecken; eine lückenhafte Abdeckung durch PV- oder Netzanschlusszähler lässt das Intervall unbewertet. Für die Solarerzeugung gibt die Simulation die Zahl der Tageslicht-Zeitscheiben zusammen mit der Bewertung aus, damit vorhersehbare Dunkelheit die scheinbare Genauigkeit nicht aufbläht.

| Kennzahl | Was sie dir sagt |
|---|---|
| Bias | Ob eine Prognose systematisch zu hoch oder zu niedrig liegt |
| Mittlerer absoluter Fehler | Typische Größe des Fehlers, in der gemessenen Einheit |
| Abdeckung | Anteil der Ergebnisse innerhalb des angegebenen Prognosebands |
| CRPS | Continuous Ranked Probability Score: der Fehler der gesamten vorhergesagten Verteilung, in der gemessenen Einheit. Niedriger ist besser |

Die Viertelstunden eines Tages teilen Wetter und Anwesenheit, sie sind also keine unabhängigen Stichproben. Beurteile die Kalibrierung über mehrere unabhängige Tage oder Episoden mit festem Seed. Eine simulierte Bewertung beschreibt nur diese Szenarien; eine Bewertung im Feld braucht zurückgehaltene Messwerte der Anlage.

## Einen Vergleich reproduzieren {#reproduce-a-comparison}

```sh
cargo run -p hemsd -- simulate --day winter
cargo run -p hemsd -- simulate --day winter --perfect-foresight
cargo run -p hemsd -- backtest --day summer --days 20
```

Die ersten beiden Läufe verwenden dasselbe simulierte Wetter und denselben Haushalt; `--perfect-foresight` gibt dem Planer die tatsächlich eingetretenen Eingaben. Die Kostendifferenz ist das, was der Prognosefehler kostet, und die ungesteuerte Vergleichsbasis muss in beiden Läufen identisch sein. `backtest` bewertet das Prognoseband über 20 unabhängige Wetterrealisierungen. [Simulation und Auswertung](@/docs/simulation.de.md#one-day-cannot-answer-some-questions).

Um die Lastprognose an den Werten deines eigenen Zählers neben einfachen Vergleichsprognosen zu bewerten, nutze `hemsd forecast-score`. [Die Prognose an gemessenen Haushalten bewerten](@/docs/simulation.de.md#score-the-forecast-on-metered-homes).
