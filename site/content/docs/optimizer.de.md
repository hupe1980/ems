+++
title = "Energieplaner für den Haushalt"
description = "Wie der ems-Planer E-Auto, Batteriespeicher, Wärmepumpe und Haushaltsgeräte über 48 Stunden Viertelstundenpreise plant, in den Grenzen von § 14a EnWG."
weight = 8

[extra]
group = "Control and metering"
+++

Der ems-Planer entscheidet für jede Viertelstunde der nächsten zwei Tage, wann der Haushalt Netzstrom, Solarstrom und gespeicherte Energie nutzen soll, damit das E-Auto zur Abfahrt geladen, das Haus warm und das Warmwasser bereit ist, zu den geringsten Gesamtkosten. Er löst ein gemischt-ganzzahliges lineares Programm über 192 Viertelstunden, plant alle fünf Minuten neu und schickt die Ziele der aktuellen Zeitscheibe an den Schiedsrichter, der sie mit den Eingriffen des Haushalts abgleicht, bevor der Wächter jeden Befehl prüft. Der Planer weitet nie eine Grenze aus, die der Wächter durchsetzt. Ein Haushalt kann sehen, wie eine geänderte Abfahrtszeit des E-Autos oder eine andere Frist für Warmwasser seinen Plan verändert. [Haushaltsplan](@/docs/household.de.md).

## Die Formulierung {#the-formulation}

Jede Zeitscheibe bilanziert Netzbezug, Einspeisung, Dacherzeugung, abgeregelte Erzeugung, Speicherflüsse und Gerätebedarf. Speichergleichungen tragen die Energie mit Lade- und Entladeverlusten und Reservebedingungen weiter. Die Zielfunktion sind die Gesamtkosten in Euro: eingekaufte Energie, abzüglich der Einspeiseerlöse, zuzüglich Speicherverschleiß, abgeregelter Erzeugung und nicht erbrachter Leistung, abzüglich des Restwerts der am Ende des Horizonts noch gespeicherten Energie.

| Anlage oder Bedingung | Was das Modell berücksichtigt |
|---|---|
| Batteriespeicher | Leistungs- und Energiekennwerte, Reserve, asymmetrische Verluste, Verschleiß und den Wert der am Horizont verbleibenden Energie |
| E-Auto | Anschlussfenster, Mindeststrom der Wallbox, installierte Phasenzahl, bis zur Abfahrt gewünschte Energie und die Kosten einer Unterdeckung |
| Heizung | Thermische Speicherung in Gebäude und Speicher, Komfortgrenzen, Warmwasserentnahme und Mindestlaufzeit des Verdichters |
| Verschiebbares Haushaltsgerät | Mögliche Startzeiten und die gemessene oder angemeldete Lastfolge des Programms |
| Netzanschluss | Gemeinsame Bezugs- und Einspeisegrenzen in den Zeitscheiben, in denen sie gelten |

Eine günstige Viertelstunde allein macht das Laden eines Speichers noch nicht lohnend: Die spätere Entladung muss sowohl die Umwandlungsverluste als auch den Verschleiß des Akkus wieder einspielen. Ebenso lohnt es sich nur dann, Wärme über eine Tarifgrenze hinweg zu verschieben, wenn Raumkomfort und Warmwasser trotzdem geliefert werden.

### Die § 14a-Bedingung gilt für den netzwirksamen Leistungsbezug, je Zeitscheibe {#the-ss-14a-constraint-is-on-the-netzwirksamer-leistungsbezug-per-slot}

Reduziert der Netzbetreiber die Anlage nach § 14a EnWG, gilt die Grenze für den Netzbezug der steuerbaren Geräte, nicht für ihren gesamten Verbrauch; vor Ort genutzter Solarstrom erhöht also, womit sie laufen dürfen. Die angemeldete Ausstattung und die Inbetriebnahmedaten der Anlage bestimmen, welche Geräte sich die Reduzierung teilen. Der Planer wendet die Obergrenze in jeder betroffenen Zeitscheibe an und rechnet die anrechenbare Erzeugung vor Ort ein; der Wächter berechnet die zulässige Leistung in jedem Takt aus Live-Messwerten neu. [Netzregeln](@/docs/grid-rules.de.md#the-netzwirksamer-leistungsbezug-why-a-roof-lifts-the-ceiling).

### Nachbarn mit demselben Tarif starten nicht gleichzeitig {#neighbours-on-one-tariff-do-not-start-at-once}

Haushalte mit demselben dynamischen Tarif sehen dieselbe günstigste Viertelstunde, und starten sie gemeinsam, überlasten sie den Transformator ([arXiv:2610.05916](https://arxiv.org/abs/2610.05916)). Jede Box addiert deshalb einen festen Rang zum Bezugspreis: eine Zahl zwischen 0 und 1 je Viertelstunde, abgeleitet aus ihrer SHIP-Identität, gewichtet mit `stagger_eur_per_kwh` in `[control.preferences]` (Standard 1 ct/kWh, höchstens 10 ct; `0` schaltet ihn ab). Fast gleiche Preise ordnet so jedes Haus anders, und dasselbe Haus behält seine Reihenfolge bei jeder Neuplanung.

- Ein Haushalt zahlt höchstens das Gewicht je bezogener kWh; der Kostenbericht lässt es weg.
- Die § 14a-Obergrenze bleibt eine Nebenbedingung, kein Rang kauft sich über sie hinweg.

### Das Gebäude wird exakt diskretisiert, nicht mit explizitem Euler {#the-building-is-discretised-exactly}

Das thermische Modell führt Raum- und Gebäudetemperaturen bei konstanten Eingängen über jede Zeitscheibe fort. Die Luft in einem gewöhnlichen Haus reagiert mit einer Zeitkonstante von etwa dreizehn Minuten, kürzer als die 15-Minuten-Zeitscheibe. Der Planer verwendet deshalb eine exakte Diskretisierung, die bei dieser Schrittweite genau bleibt. Die am Ende des Horizonts verbleibende Wärme hat einen Endwert, damit die letzte Zeitscheibe nicht dafür belohnt wird, das Gebäude kalt zurückzulassen. [Modell der Wärmespeicherung](@/docs/domain-model.de.md#the-heat-nobody-paid-for).

## § 42c: das Dach der Nachbarn als günstiger Bezugsblock {#ss-42c-the-neighbours-roof-as-a-cheap-block-of-import}

In einer Gemeinschaft mit Energy Sharing nach § 42c EnWG behandelt der Planer die Gemeinschaftsenergie als begrenzten Bezugsblock mit eigenem Preis in jeder Viertelstunde. Der Endkundenpreis enthält weiterhin Netzentgelte, Umlagen und Mehrwertsteuer. Der geplante Haushalt und seine ungesteuerte Vergleichsbasis erhalten dieselbe Zuteilung, sodass die angezeigte Ersparnis allein auf den Planer zurückgeht. [Tarifeingaben](@/docs/tariffs.de.md#ss-42c-the-neighbours-roof-is-a-cheap-block-not-a-free-one).

## Solver {#solvers}

`ems-optimizer` unterstützt zwei Backends: das reine Rust-Backend microlp und HiGHS. Der Standard-Build von `hemsd` aktiviert HiGHS, das zum Bauen CMake, einen C++-Compiler und libclang braucht. Die Planung wird unter `[control]` eingestellt:

| Schlüssel | Standard | Bedeutung |
|---|---|---|
| `horizon_slots` | `192` | Planungshorizont in Viertelstunden; 192 deckt zwei Tage ab |
| `replan_every_s` | `300` | Sekunden zwischen zwei Planungsläufen |
| `solve_budget_s` | `10.0` | Zeitlimit des Solvers in Sekunden; `0` schaltet es ab |
| `risk` | `median` | Wie der Plan mit einer unsicheren Prognose umgeht, siehe unten |

Ein Zeitbudget nach Uhrzeit kann das beste gefundene Ergebnis davon abhängig machen, wie ausgelastet die Maschine war. Setze `solve_budget_s = 0`, wenn dieselben Eingaben immer denselben Plan ergeben müssen.

### Eine Prognose oder drei {#one-forecast-or-three}

Standardmäßig plant der Planer für die mittlere Prognose und korrigiert sich alle paar Minuten. Er kann auch drei Wetterverläufe zugleich abwägen, einen trüben, einen mittleren und einen hellen:

| `risk` | Was es bewirkt |
|---|---|
| `median` | Plant für die mittlere Prognose |
| `expected` | Plant für den Durchschnitt aus drei Wetterverläufen |
| `hedged` | Wie `expected`, mit mehr Gewicht auf dem teuren Verlauf |
| `adaptive` | Drei Wetterverläufe nur, solange das Auto mehr als ein Drittel der verbleibenden Zeit braucht |
| `pessimistic` | Plant mit wenig Sonne und hohem Verbrauch |

Bleib bei `median` für die niedrigsten Kosten an gewöhnlichen Tagen. Wähle `adaptive`, wenn dir ein volles Auto am Morgen mehr wert ist als ein paar Cent am Tag. `hemsd risk` vergleicht die Einstellungen über zwanzig simulierte Wetter.

## Was der Plan enthält {#what-the-plan-carries}

Jede modellierte Anlage erhält ein Ziel und einen Rahmen, der beschreibt, wie weit der Schiedsrichter sie verschieben darf. Sind die ganzzahligen Entscheidungen festgelegt, schätzt eine kontinuierliche Lösung den Grenzwert der Energie in jedem Speicher. Eine zusätzliche Kilowattstunde kann für ein E-Auto kurz vor der Abfahrt mehr wert sein als für einen Batteriespeicher, der noch eine ganze günstige Nacht vor sich hat, und der Wächter nutzt diese Werte, um eine Reduzierung nach § 14a auf die Geräte zu verteilen.

Um ein Ergebnis zu prüfen, lass einen Referenztag laufen und vergleiche erbrachte Leistung, Kosten und bindende Grenzen. Der Simulator gibt seine Annahmen zusammen mit dem Ergebnis aus. [Simulation und Auswertung](@/docs/simulation.de.md#winter-report).

```sh
cargo run -p hemsd -- simulate --day winter
```
