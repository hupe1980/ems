+++
title = "Grundlagen des deutschen Stromnetzes"
description = "§ 14a EnWG, Steuerbox, Modul 1 bis 3, § 9 und § 51 EEG, dynamische Stromtarife und MiSpeL erklärt für ein Haus mit PV-Anlage, Batteriespeicher oder Wärmepumpe."
weight = 3

[extra]
meta_title = "§ 14a EnWG, Steuerbox und dynamische Tarife erklärt"
group = "Start"
+++

Für ein deutsches Haus mit PV-Anlage, Batteriespeicher, Wärmepumpe oder Wallbox gelten eine Handvoll Regeln: Der Netzbetreiber darf steuerbare Geräte nach § 14a EnWG dimmen und gewährt dafür geringere Netzentgelte (Modul 1 bis 3), eine Steuerbox überträgt diese Grenze über EEBUS, § 9 EEG begrenzt die Einspeisung aus der PV-Anlage, § 51 EEG streicht die Vergütung in Stunden mit negativen Preisen, und dynamische Tarife ändern ihren Preis jede Viertelstunde. Diese Seite erklärt jede Regel in einfachen Worten. Wie ems sie durchsetzt, steht unter [Deutsche Netzregeln](@/docs/grid-rules.de.md).

## Was ein Energiemanager hinter dem Zähler tut {#what-a-behind-the-meter-energy-manager-does}

Ein **Energiemanagementsystem hinter dem Zähler** (EMS; im Haushalt HEMS) koordiniert Geräte auf der Kundenseite des Netzzählers. In einem Haus verschiebt es das Laden des E-Autos in sonnige oder günstige Stunden. In einem Gebäude teilt es einen Netzanschluss zwischen Ladepunkten und Heizung auf. An einem Industriestandort schätzt es den mittleren Netzbezug eines Abrechnungsintervalls, bevor das Intervall endet.

Leistung (**kW**) ist eine Rate; Energie (**kWh**) sammelt sich über die Zeit an. Ein Ladepunkt, der 15 Minuten lang 8 kW bezieht, verbraucht 2 kWh. Eine kurzzeitige Spitze von 8 kW sagt für sich allein nichts darüber, wie viel Energie durch den Zähler geflossen ist.

## Wer ist wer {#who-is-who}

| Rolle | Deutscher Begriff | Zuständigkeit |
|---|---|---|
| Netzbetreiber | Verteilnetzbetreiber (VNB) | Betreibt das Verteilnetz und kann Netzbeschränkungen senden |
| Messstellenbetreiber | Messstellenbetreiber (MSB) | Installiert und betreibt den Zähler und das Smart-Meter-Gateway |
| Lieferant | Lieferant | Verkauft Strom nach dem Vertrag des Standorts |
| Regulierungsbehörde | Bundesnetzagentur (BNetzA) | Erlässt verbindliche Festlegungen, darunter den Rahmen für steuerbare Verbrauchseinrichtungen |
| Haushalt oder Standortbetreiber | Anlagenbetreiber oder Anschlussnutzer, je nach Rolle | Liefert die Angaben zur Installation und autorisiert die lokale Steuerung |

## § 14a EnWG: Der Netzbetreiber darf Geräte herunterregeln {#ss-14a-enwg-the-network-operator-may-turn-devices-down}

§ 14a EnWG erlaubt dem Netzbetreiber, den Netzbezug steuerbarer Verbrauchseinrichtungen im Niederspannungsnetz (private Ladepunkte für E-Autos, Wärmepumpen, Raumkühlung und das Laden von Batteriespeichern) zu begrenzen, wenn das lokale Netz überlastet ist. Der gewöhnliche Haushaltsverbrauch wird nie begrenzt, und die Netzreduzierung geht nie unter eine garantierte Mindestleistung. Im Gegenzug zahlt der Haushalt ein reduziertes Netzentgelt. Die verbindlichen Einzelheiten regelt die Festlegung BK6-22-300 der Bundesnetzagentur.

Das Gateway empfängt die aktuelle Vorgabe und verteilt die zulässige Leistung auf die Geräte; gemessene PV-Erzeugung kommt obendrauf, weil die Grenze für den Netzbezug gilt. [Überblick der Bundesnetzagentur](https://www.bundesnetzagentur.de/DE/Vportal/Energie/SteuerbareVBE/start.html) · [Wie der Wächter die Regel anwendet](@/docs/grid-rules.de.md#ss-14a-enwg-which-devices-and-how-far-down)

## Steuerbox und EEBUS: wie die Grenze ankommt {#the-steuerbox-and-eebus-how-the-limit-arrives}

Die Steuerbox ist das Steuergerät des Netzbetreibers am Netzanschluss und wird zusammen mit dem intelligenten Zähler installiert. Sie sendet die Grenze nach § 14a über EEBUS an den Energiemanager des Haushalts, ein offenes Protokoll für Energiegeräte. Der zugehörige EEBUS-Anwendungsfall ist LPC (Limitation of Power Consumption).

Durch die Kopplung erkennen sich Gateway und Steuerbox gegenseitig am SKI ihrer Zertifikate. Die Steuerbox sendet regelmäßig Heartbeats; bleiben sie aus, wendet das Gateway eine gespeicherte **Failsafe**-Grenze an, bis der Kontakt zurückkehrt oder die Failsafe-Dauer endet. Öffne **Setup**, um den letzten Heartbeat zu prüfen, und **Now**, um die Wirkung einer aktiven Netzreduzierung zu sehen. [Die EEBUS-Begrenzungsmaschine](@/docs/grid-rules.de.md#the-eebus-limitation-machine) · [Geräteverbindungen](@/docs/devices.de.md)

## Modul 1, 2 und 3: was der Haushalt dafür bekommt {#modul-1-2-and-3-what-the-household-gets-in-return}

Ein Haushalt mit einer steuerbaren Verbrauchseinrichtung wählt, wie seine Netzentgeltreduzierung ausgezahlt wird:

| Modul | Netzentgeltregelung |
|---|---|
| Modul 1 | Eine jährliche pauschale Reduzierung |
| Modul 2 | Ein reduzierter Arbeitspreis für berechtigte Geräte, die separat gemessen werden |
| Modul 3 | Modul 1 plus zeitvariable Netzentgelte in den vom Netzbetreiber veröffentlichten Zeitfenstern |

Welches Modul sich am meisten lohnt, hängt davon ab, wie viel die Geräte verbrauchen und wann sie laufen. Der Energiepreis im Liefervertrag und das Netzentgelt können sich zu unterschiedlichen Zeitpunkten ändern. [Tarife und Preise](@/docs/tariffs.de.md)

## § 9 und § 51 EEG: die Regeln für die PV-Spitze {#ss-9-and-ss-51-eeg-the-solar-peak-rules}

**§ 9 EEG** legt technische Anforderungen an die Einspeisung von Solarstrom ins Netz fest. Ein kleines Dach darf nur einen Teil seiner installierten Leistung einspeisen, bis der Netzbetreiber getestet hat, dass er die Anlage steuern kann: 60 % bei Dächern vom 25.02.2025 bis 2026, 50 % bei Dächern ab 2027. Ab 20 kW behält ein Dach ab 2027 die 50 % dauerhaft. Ein Betreiber kann auch Nulleinspeisung erklären. Energie, die hinter dem Zähler verbraucht wird, passiert den Anschluss nicht und zählt deshalb nicht gegen die Einspeisebegrenzung.

**§ 51 EEG** regelt die Vergütung bei negativen Spotpreisen. Das Inbetriebnahmedatum der Anlage bestimmt, welche Fassung der Regel gilt, und ihre Größe und das Datum des Messeinbaus entscheiden, ob diese Fassung sie ausnimmt. Erfasse das Datum des Messeinbaus und den Steuerbarkeitstest getrennt. [§ 9 EEG](https://www.gesetze-im-internet.de/eeg_2014/__9.html) · [Welche Begrenzung für ein Dach gilt](@/docs/grid-rules.de.md#which-cap-applies-to-a-roof)

## § 41a EnWG: Preise, die sich jede Viertelstunde ändern {#ss-41a-enwg-prices-that-change-every-quarter-hour}

Lieferanten müssen Kunden mit einem intelligenten Messsystem (iMSys, ein intelligenter Zähler mit Smart-Meter-Gateway) einen dynamischen Tarif anbieten. Der Preis kann sich jede Viertelstunde ändern, sodass ein Haushalt Verbrauch in günstige Viertelstunden verschieben kann. Der Endkundenpreis setzt sich aus dem Marktpreis, der Marge des Lieferanten, Netzentgelten, Umlagen und Steuern zusammen, daher kann ein negativer Großhandelspreis trotzdem einen positiven Endkundenpreis ergeben. Das Haushalts-Gateway plant mit seinem effektiven Vertragspreis. [§ 41a EnWG](https://www.gesetze-im-internet.de/enwg_2005/__41a.html) · [Einen signierten Stromvertrag verwenden](@/docs/tariffs.de.md#use-a-signed-electricity-contract)

## MiSpeL: welche Kilowattstunde im Speicher grün war {#mispel-which-kilowatt-hour-in-the-battery-was-green}

Ein Batteriespeicher kann aus der PV-Anlage und aus dem Netz laden. Die MiSpeL-Festlegung der Bundesnetzagentur legt fest, wie diese gemischten Flüsse nach den Förder- und Umlageregeln abzurechnen sind. Sie bietet einen gemessenen Ansatz (*Abgrenzungsoption*) und einen vereinfachten pauschalen (*Pauschaloption*), jeweils mit eigenen Voraussetzungen für Berechtigung, Beginn und Zustimmung. Ein Zählerstand allein belegt weder die Berechtigung noch den fälligen Betrag. [Festlegung und Anlagen](https://www.bundesnetzagentur.de/DE/Fachthemen/ElektrizitaetundGas/ErneuerbareEnergien/EEG_Aufsicht/MiSpeL/start.html) · [Abrechnung in Gateway und Flotte](@/docs/grid-rules.de.md#mispel-which-kilowatt-hour-was-green)

## § 42c EnWG: Teilen mit den Nachbarn {#ss-42c-enwg-sharing-with-the-neighbours}

§ 42c EnWG erlaubt Teilnehmern, erneuerbaren Strom über das öffentliche Verteilnetz zu teilen, im Rahmen der Vereinbarungen, Messanforderungen und des räumlichen Geltungsbereichs, die das Gesetz vorgibt. Der vereinbarte Aufteilungsschlüssel, Erzeugung und Bedarf bestimmen den Anteil jedes Mitglieds in jeder Viertelstunde. [§ 42c EnWG](https://www.gesetze-im-internet.de/enwg_2005/__42c.html) · [Zuteilungen in der Energiegemeinschaft vergleichen](@/docs/simulation.de.md#compare-community-allocations)

## S2 und SunSpec: mit Geräten und anderen Managern sprechen {#s2-and-sunspec-talking-to-devices-and-to-other-managers}

**S2** (EN 50491-12-2) ist ein Protokoll, in dem ein Gerät die Flexibilität beschreibt, die es anbieten kann, und ein Energiemanager, der CEM, es anweist. Ein externer Manager oder Aggregator kann über eine autorisierte S2-Sitzung eine Änderung anfordern. **SunSpec** ist eine standardisierte Modbus-Registerbelegung für Wechselrichter, Zähler und Batteriespeicher; das Gateway liest Messwerte und schreibt Steuerbefehle über Modbus TCP im Installationsnetz. [S2-Managersitzungen](@/docs/flexibility.de.md) · [Haushaltstreiber](@/docs/devices.de.md)

## Der EU Data Act: die Daten des Haushalts {#the-eu-data-act-the-household-s-data}

Die Zählerhistorie eines Haushalts kann verraten, wann Menschen zu Hause sind und welche Geräte sie nutzen. Das Gateway gibt diese Historie im lokalen Netz nur mit den Haushalts-Zugangsdaten heraus, und Flottenexporte erfordern autorisierte Zugangsdaten. Ein Manager-Token, das Geräte steuert, kann den Export des Haushalts nicht abrufen. [Datenzugriff und Autorisierung](@/docs/security.de.md)

## Glossar {#glossary}

| Begriff | Bedeutung |
|---|---|
| **Abgrenzungsoption** | Die gemessene, formelbasierte Trennung grüner und grauer Speicherflüsse nach MiSpeL |
| **BK6-22-300** | Die Festlegung der BNetzA zur Umsetzung von § 14a EnWG; ihre Anlage 1 wird als `[A1 …]` zitiert |
| **CEM** | Customer Energy Manager: die S2-Rolle, die Geräte anweist |
| **Failsafe** | Die Grenze, die ein Gerät anwenden muss, wenn die EEBUS-Verbindung zur Steuerbox verstummt |
| **Fallgruppe** | Eine der vier Arten von SteuVE: Ladepunkt, Wärmepumpe, Kühlung, Speicher |
| **Festlegung** | Eine verbindliche Entscheidung der Bundesnetzagentur |
| **iMSys** | Intelligentes Messsystem: ein intelligenter Zähler mit Gateway |
| **LPC / LPP** | EEBUS-Anwendungsfälle zur Begrenzung von Verbrauch und Erzeugung |
| **MGCP** | EEBUS-Anwendungsfall für die Messwerte am Netzanschlusspunkt |
| **Netzwirksamer Leistungsbezug** | Netzbezug, der den berechtigten steuerbaren Verbrauchseinrichtungen zuzurechnen ist |
| **Nachweis** | Der Beweis, den ein Netzbetreiber dafür verlangen kann, dass eine Netzreduzierung umgesetzt wurde |
| **Pauschaloption** | Die pauschale Alternative nach MiSpeL für Dachanlagen bis 30 kWp |
| **Viertelstunde** | Das 15-Minuten-Intervall, in dem in Deutschland Messung, Bilanzierung und dynamische Preise abgerechnet werden |
| **SHIP / SPINE** | Transport- und Datenmodellschicht von EEBUS |
| **SKI** | Subject Key Identifier: woran sich zwei EEBUS-Geräte gegenseitig erkennen |
| **SMGW** | Smart-Meter-Gateway, die Kommunikationseinheit eines iMSys |
| **SteuVE** | Steuerbare Verbrauchseinrichtung: ein berechtigter steuerbarer Verbraucher; Gruppenschwellen können gelten |
| **Steuerbox** | Das Steuergerät des Netzbetreibers am Netzanschlusspunkt |
| **SunSpec** | Eine offene Modbus-Registerbelegung für Wechselrichter, Zähler und Batteriespeicher |
