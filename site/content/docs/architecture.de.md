+++
title = "Edge-Architektur"
description = "Wie das ems-Gateway Steuerung in Wächter, Schiedsrichter und Planer teilt, § 14a EnWG und Sicherungsgrenzen jede Sekunde einhält und offline sicher bleibt."
weight = 4

[extra]
group = "Control and metering"
+++

Das ems-Gateway steuert einen Standort mit drei Komponenten auf drei Zeitskalen. Der **Wächter** berechnet den Leistungsbereich, den jedes Gerät unter Netzvorgaben, Sicherungen und Gerätedaten nutzen darf. Der **Schiedsrichter** wählt in jedem Regeltakt einen Befehl innerhalb dieses Bereichs. Der **Planer** verteilt die Energie je Viertelstunde nach Preis, Prognose und den Zielen des Haushalts. Die Autorität folgt dieser Reihenfolge: Nichts, was der Planer, eine Prognose oder ein externer Dienst sagt, kann erweitern, was der Wächter erlaubt, und Wächter und Schiedsrichter arbeiten weiter, wenn das Netzwerk weg ist.

## Die drei Edge-Anwendungen {#the-three-edge-applications}

| Daemon | Rolle |
|---|---|
| `hemsd` | Betreibt ein Haushalts-Gateway. |
| `bemsd` | Steuert ein Mietshaus unter einer § 14a-Grenze über OCPP und spielt die Übergabe eines Gebäudebetreibers und die Zuteilungen einer Energiegemeinschaft nach. |
| `cemsd` | Erfasst ein in Betrieb genommenes OPC-UA-Bezugsregister, gleicht es mit unabhängigen Abschlüssen ab und spielt industrielle Lastspitzen-Entscheidungen nach. |

Die Demos für Gebäude und Industrie nutzen synthetische Messwerte. [Die Demos starten](@/docs/getting-started.de.md)

## Drei Ebenen {#three-planes}

Ein Haushalt muss innerhalb eines Regelzyklus auf eine Netzvorgabe reagieren, auch während er die günstigste Zeit zum Laden eines Autos berechnet. Die Arbeit ist deshalb nach Zeitskala aufgeteilt:

| Komponente | Eingabe | Ausgabe |
|---|---|---|
| Wächter | Netzvorgaben, Verdrahtung des Standorts, Gerätedaten und aktuelle Messwerte | Der zulässige Leistungsbereich je Anlage, mit einem Grund für jede Einschränkung |
| Schiedsrichter | Zulässige Bereiche, Anfragen des Haushalts, Anweisungen eines Managers und geplante Energie | Ein Gerätebefehl je Regeltakt, standardmäßig einmal pro Sekunde |
| Planer | Effektive Preise, Prognosen, verfügbare Speicher und Ziele des Haushalts | Energieziele je Viertelstunde, Flexibilitätsbereiche und marginale Werte |

Auf diesem Pfad sitzt kein KI-Modell. Fahrpläne und Sollwerte werden deterministisch berechnet.

### Der Wächter {#the-guard}

Der Wächter macht aus jeder geltenden Grenze ein Intervall zulässiger Leistung je Gerät: eine Netzreduzierung nach § 14a EnWG durch den Netzbetreiber, die Einspeisebegrenzung nach § 9 EEG, die Sicherungen des Netzanschlusses und der Unterverteilungen, die Reserve des Batteriespeichers und die Nennleistung jedes Geräts. [Deutsche Netzregeln](@/docs/grid-rules.de.md)

#### Zwei Arten von Grenzen, und der Unterschied zählt {#two-kinds-of-limit-and-the-difference-matters}

Eine Speicherreserve oder die Nennleistung eines Wechselrichters begrenzt ein einzelnes Gerät. Eine Anschlusssicherung oder eine Netzreduzierung des Netzbetreibers beschränkt mehrere Geräte gemeinsam. Bekämen zwei Ladepunkte jeweils die ganzen 6 kW, die am Anschluss noch frei sind, könnten sie zusammen 12 kW beziehen. Der Wächter teilt den gemeinsamen Spielraum deshalb auf die Geräte auf, bevor der Schiedsrichter einzelne Befehle ausgibt.

Der Wächter bestimmt den Spielraum aus frischen Messwerten. Wo diese die sichere Einspeisung überschätzen würden, lässt er angenommene Lasten, Lasten, die er gerade stoppt, und Bedarf, den ein Gerät von sich aus zurücknehmen kann, außen vor. Die befohlene und die bestätigte Leistung eines Geräts sind getrennte Beobachtungen. [Netzbeschränkungen und Messnachweise](@/docs/grid-rules.de.md)

### Der Schiedsrichter {#the-arbiter}

Innerhalb der Grenzen des Wächters löst der Schiedsrichter konkurrierende Anfragen in fester Reihenfolge auf: zuerst Vorgaben des Haushalts, dann die Anweisung eines externen Managers, dann der aktuelle Plan, dann die lokale Rückfallebene. Das Gerät muss die Anfrage auch umsetzen können: Ein Ladepunkt für E-Autos kann nicht unter seinem Mindeststrom laden, deshalb kann eine weitere Kürzung eine Pause erfordern.

Der Schiedsrichter verfolgt die in jeder Viertelstunden-Zeitscheibe gelieferte Energie. Zieht ein Gerät kurzzeitig weniger als angefordert, spiegelt das verbleibende Ziel wider, was tatsächlich geliefert wurde.

Der Plan nennt außerdem den Netzaustausch, den er in jeder Zeitscheibe erwartet, und der Batteriespeicher wird darauf festgelegt:

- Nimmt eine Wolke den Überschuss weg, in den eine Ladung geplant war, lädt der Speicher nur so weit, dass der Netzbezug beim Wert des Plans bleibt, statt den Rest zum Preis dieser Zeitscheibe zu kaufen.
- Eine Entladung, die das Haus decken sollte, speist nicht ins Netz ein, wenn das Haus weniger bezieht.
- Eine Ladung, die der Plan in einer günstigen Nacht aus dem Netz vorgesehen hat, bezieht diese Energie weiterhin.

Diese Regel verringert immer nur, was die Planverfolgung anfordert. Der Wächter begrenzt das Ergebnis, und der nächste Plan entscheidet, was die fehlende Energie wert ist. Ein veralteter Plan läuft ab; in der Rückfallebene führt das Gateway die lokale Eigenverbrauchsregelung fort und setzt die Netzgrenzen weiter durch. [Gerätebefehle](@/docs/devices.de.md)

### Der Planer {#the-planner}

Der Planer löst ein gemischt-ganzzahliges lineares Programm über einen Standardhorizont von 192 Viertelstunden (48 Stunden). Das Gateway handelt auf der aktuellen Zeitscheibe und plant standardmäßig alle fünf Minuten neu sowie immer dann, wenn sich Messwerte oder Ziele des Haushalts ändern. Ein Batteriespeicher braucht einen frischen Ladezustand, um teilzunehmen, und ein Auto muss angeschlossen sein und genug bekannten Zustand für sein Ziel haben. Ein Gerät, das nicht im Plan ist, erhält von ihm kein Ziel. [Eingaben und Kosten des Planers](@/docs/optimizer.de.md)

## Messwerte und Netzwerkverbindungen {#measurements-and-network-connections}

Alle Leistungswerte folgen dem Verbraucherzählpfeilsystem: Positiv bedeutet, dass Leistung in das gemessene Objekt hineinfließt. Positive Netzleistung ist Netzbezug. Ein Wechselrichter, der 3 kW erzeugt, meldet −3 kW, eine 4-kW-Last, die von diesem Dach versorgt wird, ergibt also +1 kW am Anschluss. [Eine Vorzeichenkonvention](@/docs/domain-model.de.md#one-sign-convention)

Das Gateway besitzt Sockets, Zeit und Persistenz. Die Domain-Crates nehmen Messwerte, Ereignisse und Zeit als Eingaben und machen kein I/O, sodass eine Simulation denselben Wächter und Schiedsrichter gegen eine aufgezeichnete Folge laufen lässt. Protokolltreiber machen aus Bytes typisierte Messwerte und aus Befehlen ausgehende Frames; das Gateway plant das Abfragen und kümmert sich um Wiederverbindungen. Ein verlorenes Gerät wird nach 1 s erneut versucht, danach jedes Mal nach doppelt so langer Zeit, bis zu einer Minute. Die Wartezeit fällt erst auf 1 s zurück, wenn das Gerät geantwortet hat, sodass ein Gerät, das eine Verbindung annimmt und sofort schließt, nicht jede Sekunde neu versucht wird.

Für netzgestützte Planung fragt das Gateway Preise bei `tariffd` und Wetter bei `forecastd` an. Es modelliert sein eigenes Dach und hält gelernte Korrekturen lokal. Fällt das Netzwerk aus, kann die Qualität eines Plans sinken, während die lokale Regelschleife ihre Grenzen weiter durchsetzt. Externe Energiemanager verbinden sich über eine separat autorisierte S2-Sitzung. [Prognosen](@/docs/forecasting.de.md) · [Flottendienste](@/docs/services.de.md) · [S2-Flexibilität](@/docs/flexibility.de.md)
