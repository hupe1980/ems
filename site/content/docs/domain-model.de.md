+++
title = "Energieeinheiten und Standortmodell"
description = "Das Standortmodell von ems-core: Vorzeichen, UTC-Viertelstunden an Tagen der Zeitumstellung, Stromkreise, Leistungshüllen, Sollwerte und RC-Wärmemodelle."
weight = 5

[extra]
group = "Control and metering"
+++

`ems-core` ist das Vokabular, das jedes andere ems-Crate spricht. Es legt fest, woraus ein Standort besteht, was eine Viertelstunde ist und was ein Messwert, eine Hülle und ein Befehl sind. Es enthält Fakten und keine Regeln: Ob eine Wärmepumpe eine steuerbare Verbrauchseinrichtung nach § 14a EnWG ist, entscheidet [`ems-grid`](@/docs/grid-rules.de.md), was eine Kilowattstunde kostet, [`ems-tariff`](@/docs/tariffs.de.md), und was in beiden Fällen zu tun ist, [`ems-optimizer`](@/docs/optimizer.de.md) und `ems-realtime`.

Das regulatorische Vokabular, das im ganzen Workspace geteilt wird, etwa `Fallgruppe` (die vier Arten steuerbarer Verbrauchseinrichtungen), der Kalender der Bundesländer und die Marktkennungen, stammt aus dem Crate [`metering`](https://github.com/hupe1980/metering). So können ems und die Messebene nicht uneins darüber sein, was eine Viertelstunde oder eine Fallgruppe ist.

## Eine Vorzeichenkonvention {#one-sign-convention}

Jeder Leistungs- und Energiewert folgt dem **Verbraucherzählpfeilsystem**: Positiv ist Leistung, die *in* das gemessene Objekt hineinfließt.

| Objekt | Positiv | Negativ |
|---|---|---|
| Netzanschluss | Bezug (Netzbezug) | Einspeisung |
| PV-Generator | Standby-Verbrauch in der Nacht | Erzeugung |
| Batteriespeicher | Laden | Entladen |
| Wallbox | Laden des Autos | Entladen des Autos (V2H / V2G) |
| Wärmepumpe, Warmwasserspeicher, Haushaltslast | Verbrauch | — |

Am Anschluss entspricht der Messwert der Summe der Anlagen dahinter:

```text
Leistung am Netzanschluss = Summe der Anlagenleistungen hinter dem Anschluss
```

`Site::balance_residual` liefert die Differenz zwischen dem Messwert am Anschluss und dieser Summe. Ein dauerhafter Rest deutet auf eine ungemessene Last oder ein vertauschtes Vorzeichen hin.

Dasselbe Vorzeichen nutzen das Crate [`flexibility`](https://docs.rs/flexibility), UFTP 3.1 und S2: Verbrauch ist positiv. Mit dem Feature `flexibility` konvertiert `ems-core` von und nach `flexibility::Power`. Die Konvertierung nach ems ist exakt. Die Konvertierung aus ems heraus lehnt Bruchteile eines Watts ab, sofern du nicht mit `Power::whole_watts` eine Rundung angibst, und sie lehnt eine offene Grenze ab.

## Das Viertelstundenraster und die zwei Tage im Jahr, die nicht 96 Zeitscheiben haben {#the-quarter-hour-grid-and-the-two-days-a-year-that-are-not-96-slots}

Messung, Bilanzierung und dynamische Preise werden in Deutschland in 15-Minuten-Intervallen abgerechnet. Ein `Slot` bezeichnet eine Viertelstunde über ihren Beginn in UTC. Rechne nur nach Europe/Berlin um, um Belege nach lokalem Datum zu gruppieren oder einen Tarif nach Uhrzeit anzuwenden. Ein lokaler Tag hat 96 Zeitscheiben, außer am Tag der Zeitumstellung im Frühjahr mit 92 und im Herbst mit 100. In der Herbstnacht sind zwei Beobachtungen mit der Uhrzeit 02:15 verschiedene Zeitpunkte und können unterschiedliche Preise haben.

## Anlagen, und was eine Anlage nicht ist {#assets-and-what-an-asset-is-not}

Ein `Asset` ist etwas hinter dem Netzanschlusspunkt mit einer Identität, einer Nennleistung und einer Reihe von Fähigkeiten. Jeder Typ hat ein Detail, das man leicht falsch macht:

| Anlage | Worauf zu achten ist |
|---|---|
| `Battery` | Lade- und Entladeleistung unterscheiden sich. Die **Notstromreserve** ist ein Versprechen an den Haushalt. Der Wirkungsgrad eines Lade-Entlade-Zyklus gehört in die Füllrate, nicht in die Leistung. |
| `Evse` | Ein Ladepunkt ist entweder aus oder liefert **mindestens 6 A je Leiter** (IEC 61851). Ein Plan, der 500 W hineintröpfeln lässt, liefert nichts. |
| `HeatPump` | Die Steuerschnittstelle für Verbraucher, die kW von Verdichter und Heizstab, die Kühlleistung und das Komfortband. |
| `DhwTank` | Ein Wärmespeicher: 300 Liter zwischen 45 und 60 °C halten etwa 5 kWh, die Stunden vor der Nutzung eingekauft werden können. Volumen, Heizelement, Leistungszahl (1,0 für einen Heizstab, etwa 3,0 für eine Warmwasser-Wärmepumpe), Bereitschaftsverlust und die drei Temperaturen sind Fakten der Installation. `t_set_c` begrenzt nichts, was der Plan tut: Es ist der Wert, auf dem der eigene Thermostat des Haushalts ohne Manager stünde, und legt damit die Basis fest, an der die Ersparnis gemessen wird. |
| `PvArray` | Sein Status nach § 9 EEG ist eine **Erklärung** über die Installation, keine Ableitung aus dem Typenschild. |
| `FlexibleLoad` | `LoadKind::Shiftable` **trägt** das `Programme`, das die Last ausführen wird, Viertelstunde für Viertelstunde. |

Eine verschiebbare Last muss die Form ihres Programms angeben, zum Beispiel zwei Kilowatt zum Aufheizen, zweihundert Watt zum Spülen und zwei Kilowatt zum Trocknen.

### Verdrahtung und Betriebsart sind verschiedene Fragen {#wiring-and-mode-are-different-questions}

`PhaseConnection` ist, woran ein Gerät **angeschlossen** ist. `PhaseMode` ist, was es **gerade nutzt**. Wer beides verwechselt, gibt einer 11-kW-Wallbox, die symmetrisch über drei Leiter bezieht, die Schieflastgrenze von 4,6 kVA (VDE-AR-N 4100), die nur für einphasige Geräte gilt, und kostet sie zwei Drittel ihrer Ladeleistung.

## Der elektrische Baum {#the-electrical-tree}

Ein Haus ist keine einzelne Sammelschiene. Eine Wallbox in der Garage hängt hinter einer Unterverteilung mit eigenem Kabel und eigener Sicherung, und alles hinter dieser Unterverteilung ist durch sie begrenzt, meist deutlich unter dem Hauptanschluss.

<pre class="mermaid">
flowchart TD
  R["Netzanschluss<br/>63 A · beide Richtungen"] --> SB1["Unterverteilung: Garage<br/>32 A"]
  R --> SB2["Unterverteilung: Hauswirtschaftsraum<br/>25 A"]
  R --> H["Haushaltslast<br/>nicht steuerbar"]
  SB1 --> EV["Wallbox 11 kW"]
  SB2 --> HP["Wärmepumpe 8 kW"]
  SB2 --> DHW["Warmwasserspeicher 2 kW"]
  R --> BAT["Batteriespeicher 5 kW"]
  R --> PV["Dach 9,8 kWp"]
</pre>

`Circuits` bilden einen Baum, dessen Wurzel der Netzanschluss ist. Der Wächter verengt das Intervall jeder Anlage um jede Grenze auf ihrem Weg zur Wurzel. Die Grenzen nach § 14a und § 9 EEG nutzen denselben Mechanismus: Sie sind Grenzen an der Wurzel.

## Hüllen: Jede Ebene verengt, keine erweitert {#envelopes-every-layer-narrows-nobody-widens}

Jede Ebene übergibt der nächsten ein **Intervall** zulässiger Leistung statt einer einzelnen Zahl, und jede Ebene kann es nur verengen.

<pre class="mermaid">
flowchart LR
  A["Physikalisch möglich<br/>−5 … 11 kW"] --> B["Wächter: Sicherungen, Nennleistungen,<br/>Reserve, § 14a, § 9 EEG"]
  B --> C["Plan: was er in dieser<br/>Viertelstunde will"]
  C --> D["Schiedsrichter: ein Punkt<br/>im verbleibenden Bereich"]
  D --> E["Gerät: was es<br/>tatsächlich annimmt"]
</pre>

Eine `Envelope` hat einen `floor` und eine `ceiling`, die beide negativ sein dürfen. Ein **leeres** Intervall ist ein gültiges Ergebnis und kein Fehler: Es bedeutet, dass zwei Regeln nicht gleichzeitig erfüllbar sind. `Envelope::resolve` behält dann die Obergrenze, weil das Überschreiten einer Netzgrenze schlimmer ist als das Unterschreiten einer Untergrenze.

[Der Wächter](@/docs/architecture.de.md#the-guard)

## Ein Befehl kann nicht ohne Grund existieren {#a-command-cannot-exist-without-a-reason}

Jeder Sollwert trägt einen Grund, und jeder Grund nennt die Autorität dahinter, sodass ein Haushalt jeden Befehl bis zu seiner Quelle zurückverfolgen kann. Widersprechen sich Anfragen, gewinnt die höhere Autorität:

| Autorität | Beispiel |
|---|---|
| `Guard` | Eine Netzreduzierung oder eine Gerätegrenze. Nichts setzt sie außer Kraft. |
| `User` | Eine Pause oder Ladeanfrage des Haushalts |
| `Cem` | Eine Anweisung eines namentlich bekannten externen Energiemanagers |
| `Plan` | Das Speicherziel der aktuellen Zeitscheibe |
| `Realtime` | Die Energie der Zeitscheibe bei wechselnder Sonneneinstrahlung nachführen |
| `Fallback` | Lokaler Eigenverbrauch ohne aktuellen Plan |

Eine Erzeugungsobergrenze erlaubt einem Wechselrichter, jede Leistung bis zum angegebenen Maximum zu erzeugen. Ein Zielwert fordert eine Anlage auf, einem bestimmten Wert zu folgen. Jeder Treiber erklärt, welche Formen er liefern kann.

### Nicht endliche Werte enden an der Grenze {#non-finite-values-stop-at-the-boundary}

Die Konstruktoren der Einheiten sind unfehlbar und günstig und prüfen Endlichkeit nur mit `debug_assert!`. Die Prüfung, auf die es ankommt, sitzt dort, wo eine Zahl zu einer Aktion wird: `Setpoint::new` lehnt einen nicht endlichen Befehl ab, sodass ein NaN aus einem defekten Treiber oder einer entarteten Lösung nie ein Gerät erreicht.

## Das Gebäude ist ein Speicher, und es wird exakt diskretisiert {#the-building-is-a-store-and-it-is-discretised-exactly}

`ems-core::thermal` modelliert das Haus als RC-Netzwerk mit zwei Massen: einen Luftknoten mit einer Zeitkonstante von etwa dreizehn Minuten und einen Bauteilknoten, dessen Zeitkonstante in Tagen gemessen wird. Die Bausubstanz speichert meist ein Mehrfaches dessen, was der Batteriespeicher des Haushalts speichert, und das kostenlos.

Das Modell wird mit einem **exakten Halteglied nullter Ordnung** fortgeschrieben, mit Koeffizienten aus einer Matrixexponentialfunktion. Der Schritt ist bei jeder Schrittweite stabil und bleibt linear in der Wärmezufuhr, sodass der Planer ihn direkt verwenden kann. [Wärmemodell des Planers](@/docs/optimizer.de.md#the-building-is-discretised-exactly)

Dasselbe `Rc2Discrete` dient dem Planer, der regelbasierten Vergleichsbasis und dem Simulator. Mit einem einzigen Modell können Plan und simuliertes Haus nicht aus numerischen Gründen über die Physik uneins sein.

### Die Wärme, für die niemand bezahlt hat {#the-heat-nobody-paid-for}

Das Modell hat zwei weitere Parameter, die beide zusammen mit der Bausubstanz aus den eigenen Aufzeichnungen des Haushalts bestimmt werden: eine effektive **solare Apertur** (Sonne durch die Verglasung) und einen konstanten **inneren Wärmegewinn** (Menschen, Kochen und jede elektrische Last, die am Ende zu Wärme wird).

An einem klaren Märzmittag können Sonne und innere Gewinne den Wärmeverlust eines durchschnittlichen Hauses übersteigen, und im Januar decken sie etwa die Hälfte davon. Der Plan zählt sie deshalb mit, bevor er heizt.

## Alles nimmt die Zeit als Parameter {#everything-takes-time-as-a-parameter}

Keine Funktion in `ems-core` liest eine Uhr, öffnet einen Socket, startet einen Task oder enthält `unsafe`. `just purity` lässt den Build fehlschlagen, wenn `ems-core` oder eines der neun anderen Domain-Crates das tut. Deshalb wird ein ganzer Wintertag, einschließlich einer Zeitumstellung, zu einem Unit-Test, der in Millisekunden läuft.

```rust
use ems_core::prelude::*;

let limit = Setpoint::new(
    AssetId::new("wallbox-garage")?,
    Command::ConsumptionCeiling(Power::from_kw(4.2)),
    Reason::guard(GuardRule::Lpc),
    time::macros::datetime!(2026-01-15 17:04:00 UTC),
)?;

assert_eq!(limit.authority(), Authority::Guard);
```
