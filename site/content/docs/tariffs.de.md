+++
title = "Tarife und Preise"
description = "Wie ems den Strompreis je Viertelstunde bildet: dynamischer Stromtarif, Netzentgelt nach § 14a Modul 3, Umlagen, Mehrwertsteuer und Einspeisung nach § 51 EEG."
weight = 7

[extra]
meta_title = "Dynamische Stromtarife und § 14a Modul 3"
group = "Control and metering"
+++

ems bepreist jede Viertelstunde als Stapel: den Energiepreis (fest oder ein dynamischer Tarif, der dem Day-Ahead-Markt folgt), das Netzentgelt (zeitvariabel nach § 14a Modul 3), die bundesweiten Umlagen und Steuern und auf alles zusammen die Mehrwertsteuer. Die Einspeisung wird getrennt bepreist und fällt in Stunden mit negativen Preisen auf null, wo § 51 EEG greift. Der Planer optimiert gegen den Bruttobezugspreis und den Einspeiseerlös jeder Zeitscheibe, und die Abrechnung stellt dieselben Zahlen in Rechnung. Zwei Haushalte mit demselben Großhandelspreis können deshalb unterschiedliche Endkundenpreise zahlen, weil sich ihre Verträge und Netzbetreiber unterscheiden. Hintergrund: [dynamische Tarife](@/docs/background.de.md#ss-41a-enwg-prices-that-change-every-quarter-hour) und [Modul 1 bis 3](@/docs/background.de.md#modul-1-2-and-3-what-the-household-gets-in-return).

## Einen signierten Stromvertrag verwenden {#use-a-signed-electricity-contract}

Ein Lieferant kann dem Haushalt seinen Vertrag als signiertes Preisblatt übergeben; das Gateway rechnet dann genau mit den Zahlen des Lieferanten.

1. Wähle unter **Einrichtung → Stromvertrag** die kompakte JWS-Datei des Lieferanten.
2. Vergleiche den angezeigten Fingerabdruck des Signaturschlüssels mit einer Kopie, die du unabhängig davon vom Lieferanten erhalten hast.
3. Prüfe Vertrag, Gültigkeitsbeginn und Bruttopreis und nimm dann an.

Das Gateway behält die freigegebene Datei über Neustarts hinweg. Ein aktueller Vertrag gilt ab der nächsten Viertelstunde; ein künftiger Vertrag beginnt um Mitternacht Berliner Zeit an seinem Gültigkeitstag.

Der Tagesbeleg nennt den Vertrag, der auf die gemessenen Intervalle angewandt wurde. Fehlt ein dynamischer Index, kennzeichnet die Einrichtung den Preis als geschätzt, und das betroffene Intervall bleibt auf dem Beleg unbepreist. Endet das bepreiste Jahr oder die Gültigkeit, nennt die Einrichtung das abgelaufene Preisblatt, und der konfigurierte Tarif übernimmt.

Für Lieferanten: Signiere das unveränderte UTF-8-Preisblatt als kompaktes JWS mit geschütztem `alg: "Ed25519"`, `kid` und einem öffentlichen `jwk` mit `kty: "OKP"`, `crv: "Ed25519"` und `x`. Liefere den SHA-256-Schlüsselfingerabdruck nach RFC 7638 mit der Bestellung aus. [JWS](https://www.rfc-editor.org/rfc/rfc7515) · [Algorithmuskennung Ed25519](https://www.rfc-editor.org/rfc/rfc9864)

## Ein Preisblatt lokal prüfen {#check-a-seller-sheet-locally}

`hemsd price-sheet` berechnet den Bruttobezugspreis eines Preisblatts für eine Viertelstunde, offline und ohne den aktiven Vertrag des Gateways anzufassen. Im Wurzelverzeichnis des Workspace:

```sh
cargo run -p hemsd -- price-sheet crates/ems-tariff/examples/preisblatt-dynamic.json \
  --at 2027-01-05T17:00:00+01:00 --index-ct=-2
```

Das Beispiel liefert `30.02489` ct/kWh. Lass `--index-ct` bei einem Festpreisvertrag weg. Gib bei einem dynamischen Vertrag den Netto-Index DE-LU an, den das Preisblatt für diese Zeitscheibe vorsieht. Das JSON-Ergebnis nennt jede bundesweite Umlage, die aus der veröffentlichten Tabelle ergänzt wurde. Mit `--signed` prüfst du ein kompaktes JWS und gibst seinen Schlüsselfingerabdruck aus.

Das signierte Beispiel verwendet den synthetischen Verkäufer, mit dem auch die Prüfung im Gateway und der Planer getestet werden:

```sh
cargo run -p hemsd -- price-sheet services/hemsd/tests/fixtures/tariff/dynamic.jws \
  --signed --at 2027-01-05T16:45:00+01:00 --index-ct=-2
```

| Viertelstunde | Netzentgeltfenster | Brutto ct/kWh |
|---|---|---|
| 16:45 | Standard, 10 ct/kWh netto | **20,50489** |
| 17:00 | Hoch, 18 ct/kWh netto | **30,02489** |

Der veröffentlichte Index bleibt bei −2 ct/kWh, der gesamte Unterschied ist also das Netzentgelt plus die Mehrwertsteuer darauf. Der Unterzeichner heißt „EMS synthetic seller“. Die Einrichtung zeigt den vollständigen Arbeitspreis und den UTC-Versatz Berlins, wenn du die erste berechtigte Viertelstunde prüfst.

## Die Rechnung ist ein Stapel {#the-bill-is-a-stack}

Jede Schicht ändert sich aus eigenen Gründen und nach eigenem Takt:

| Schicht | Ändert sich mit | Quelle |
|---|---|---|
| **Energie** | dem Markt, alle 15 Minuten, bei einem dynamischen Tarif | § 41a EnWG, die Day-Ahead-Auktion der EPEX |
| **Netzentgelt** | der Tageszeit, wenn Modul 3 gewählt ist | BK8-22/010-A und das Preisblatt des Netzbetreibers |
| **Umlagen und Steuern** | dem Kalenderjahr | StromStG, KWKG, § 19 StromNEV, Offshore-Netzumlage, Konzessionsabgabe |
| **Mehrwertsteuer** | selten; gilt für alles oben | 19 % |
| **Einspeisung** | dem Förderregime und dem Vorzeichen des Spotpreises | EEG §§ 19, 51, 53 |

Die Schichten bleiben bis zum letzten Schritt getrennt. Der Planer braucht eine Zahl je Richtung und Zeitscheibe, die Haushaltsseite zeigt den Stapel, und der [Modul-Berater](#the-modul-advisor) nimmt ihn wieder auseinander, um die Frage „Wäre Modul 2 für uns günstiger?“ zu beantworten.

<pre class="mermaid">
flowchart LR
  subgraph pub["veröffentlicht, von tariffd abgerufen"]
    E["Day-Ahead-Energie<br/>ct/kWh, je Viertelstunde"]
  end
  subgraph conf["aus dem Preisblatt konfiguriert"]
    N["Netz-Arbeitspreis<br/>+ Modul-3-Stufe"]
    L["Umlagen und Steuern"]
  end
  E --> S["SlotPrice"]
  N --> S
  L --> S
  S --> IMP["import_ct, brutto<br/>was der Haushalt zahlt"]
  S --> EXP["export_ct<br/>was er erlöst – null, wenn<br/>der Spotpreis negativ war"]
  S --> SH["shared_import_ct<br/>eine Zuteilung nach § 42c"]
  IMP --> P["der Planer"]
  EXP --> P
  SH --> P
</pre>

### Geld ist exakt, Steuerung nicht {#money-is-exact-control-is-not}

Preise und Kosten sind `rust_decimal::Decimal` in Cent je Kilowattstunde, sodass sich jede Zahl auf einem Beleg oder in einer Abrechnung auf den Cent reproduzieren lässt. Der Optimierer arbeitet mit `f64`, weil ein Solver von exakter Arithmetik nichts hat. Die Umrechnung geschieht einmal, in `SlotPrice::import_f64`, und alles, was einem Haushalt angezeigt oder in Rechnung gestellt wird, wird in `Decimal` berechnet.

## Umlagen ändern sich am 1. Januar, und ein Plan läuft darüber hinweg {#levies-change-on-1-january-and-a-plan-runs-across-it}

Die Übertragungsnetzbetreiber veröffentlichen jeden Oktober drei bundesweite Umlagen für das Folgejahr. ems übernimmt sie und die Stromsteuer aus [`abgaben`](https://crates.io/crates/abgaben), das zu jeder Zahl ihre Rechtsgrundlage und Quelle mitführt:

| ct/kWh, netto | 2025 | 2026 | 2027 |
|---|---|---|---|
| KWKG-Umlage | 0,277 | 0,446 | 0,451 |
| Aufschlag für besondere Netznutzung (§ 19 StromNEV), bis 1 GWh im Jahr | 1,558 | 1,559 | 2,027 |
| Offshore-Netzumlage | 0,816 | 0,941 | 1,143 |
| Stromsteuer | 2,05 | 2,05 | 0,1 |

Jede Viertelstunde wird mit den Zahlen ihres eigenen Jahres bepreist. Ein an Silvester erstellter Plan bepreist 23:45 und 00:00 nach zwei Tabellen: 00:00 ist brutto 1,52 ct/kWh günstiger, weil die Stromsteuer 2027 auf das EU-Minimum von 0,1 ct/kWh sinkt [§ 16 Abs. 2 StromStG]. Für ein noch nicht veröffentlichtes Jahr rechnet das Gateway mit dem zuletzt veröffentlichten Jahr und sagt das auf der Haushaltsseite; es erfindet nie eine Zahl. Ist eine Zahl unter Vorbehalt veröffentlicht, sagt die Haushaltsseite das, solange ein Preis sie verwendet.

Die Konzessionsabgabe legt die Gemeinde fest, gedeckelt nach ihrer Einwohnerzahl auf 1,32, 1,59, 1,99 oder 2,39 ct/kWh (§ 2 KAV); ems verwendet 1,59, wenn nichts konfiguriert ist. Für einen Kunden maßgeblich ist das Preisblatt des Lieferanten, und `[tariff.levies]` überschreibt jede der Zahlen:

```toml
[tariff.levies]
konzessionsabgabe = 1.32
# kwkg, paragraph_19_strom_nev, offshore, stromsteuer und vat_rate funktionieren genauso
```

## Marktquellen und Einheiten {#market-sources-and-units}

`tariffd`, der Preisdienst der Flotte, ruft Day-Ahead-Preise und die CO₂-Intensität des Netzes aus vier öffentlichen Quellen ab. Konfiguriere mindestens eine, die Preise veröffentlicht; jede hat eine Standardadresse.

| `[sources.…]` | Was sie veröffentlicht | Zugang |
|---|---|---|
| `smard` | Day-Ahead-Preise der Bundesnetzagentur, in Wochendateien | offen |
| `energy_charts` | Die CO₂-Intensität des Netzes, gemessen und prognostiziert. Keine Preise | offen |
| `awattar` | Day-Ahead-Preise der aWATTar-API | offen |
| `entsoe` | Die Day-Ahead-Auktion von der ENTSO-E Transparency Platform (Dokument A44) | kostenloses Security-Token |

```toml
[sources.smard]
[sources.energy_charts]

[sources.entsoe]
token = "env:ENTSOE_TOKEN"
```

Prüfe die Quellen, bevor du den Dienst startest. Jede Ausgabezeile nennt die Quelle und für wie viele Viertelstunden welcher Tage sie geantwortet hat, oder den Ablehnungsgrund des Herausgebers und was zu ändern ist:

```sh
tariffd check --config tariffd.toml
```

Preisquellen veröffentlichen Netto-Großhandelspreise in €/MWh; ein Dokument in einer anderen Einheit oder Währung wird abgelehnt. Veröffentlicht eine Quelle Stunden und Viertelstunden für denselben Zeitraum, gelten die Viertelstunden. Stundenpreise werden auf vier gleiche Viertelstunden aufgeteilt. Zeitstempel werden als Zeitpunkte aufgelöst, sodass die doppelte lokale Stunde im Oktober bei ihren beiden Vorkommen unterschiedliche Preise tragen kann. Eine fehlende Zeitscheibe bleibt unbekannt, statt aufgefüllt zu werden.

## § 51 EEG: negative Preise können nichts einbringen {#ss-51-eeg-negative-prices-can-earn-nothing}

In einer Viertelstunde mit negativem Spotpreis verringert § 51 Abs. 1 EEG den **anzulegenden Wert** auf null. Beide Vergütungsformen werden aus ihm berechnet (§ 53 Abs. 1 für die Einspeisevergütung, Anlage 1 zu § 23a Nr. 1 für die Marktprämie), die Regel setzt also die Vergütung *und* die Prämie auf null.

Die Regel hängt am Vorzeichen des Marktpreises, nicht an dem, was der Haushalt zahlt, deshalb führt ems den rohen Spotpreis neben dem Endkundenpreis. Ein Haushalt in der Direktvermarktung mit einem Preis von `spot + Prämie` darf die Prämie in einer negativen Stunde nicht verbuchen.

Ob die Regel ein Dach erfasst, hängt von seinem Inbetriebnahmedatum, seiner Größe und dem Einbauzeitpunkt seines intelligenten Messsystems ab. Ein 2023 in Betrieb genommenes Dach behält seine Vergütung in jeder negativen Stunde; eines aus dem März 2025 verliert sie, sobald das Kalenderjahr vorbei ist, in dem sein Zähler eingebaut wurde. [Welche Fassung gilt](@/docs/grid-rules.de.md#ss-51-which-version-governs-a-roof).

## Modul 3: zeitvariable Netzentgelte {#modul-3-time-variable-network-charges}

Modul 3 ist eine Option nach § 14a, die die pauschale Reduzierung aus Modul 1 mit einem tageszeitabhängigen Netzentgelt kombiniert, und sie setzt ein intelligentes Messsystem voraus. Der Netzbetreiber veröffentlicht für jedes Jahr die Hochtarif- (HT), Standardtarif- (ST) und Niedertariffenster (NT) und ihre Preise. Ein günstiges Marktintervall kann in ein teures Netzentgeltfenster fallen, deshalb vergleicht der Planer den kombinierten Endkundenpreis.

Konfiguriere den Kalender des Netzbetreibers unter `[tariff.modul3]` mit `modul = "modul3"` und prüfe ihn:

```toml
[tariff]
modul = "modul3"

[tariff.modul3]
id = "NB-14A-3-2026"
year = 2026
hochtarif_minutes  = [1020, 1200]   # 17:00–20:00, Minuten des lokalen Tages
niedertarif_minutes = [1320, 360]   # 22:00–06:00, darf über Mitternacht reichen
billed_quarters = ["Q1", "Q4"]
ht_ct_per_kwh = 18.0
st_ct_per_kwh = 10.0
nt_ct_per_kwh = 4.0
source = "https://www.example-netz.de/preisblatt-2026.pdf#modul3"
```

```sh
hemsd run --check --config house.toml
```

Die Fenster folgen der lokalen Uhrzeit. Der Flottenkatalog in `tariffd` liefert gepflegte Kalender der Netzbetreiber unter `/v1/modul3/{netzbetreiber}`. [Netzentgeltmodule](@/docs/grid-rules.de.md#modul-3-time-variable-network-charges).

## Der Modul-Berater {#the-modul-advisor}

Der Modul-Berater bepreist den viertelstündlichen Verlauf des Haushalts unter jeder Regelung nach § 14a, für die er in Frage kommt, und gibt die Gewinnschwelle als Jahresverbrauch in kWh an. Ein einzelner Wintertag zeigt, welcher Bestandteil sich ändert, aber nicht, was der Haushalt über ein Jahr sparen würde.

## § 42c: das Dach der Nachbarn ist ein günstiger Block, kein kostenloser {#ss-42c-the-neighbours-roof-is-a-cheap-block-not-a-free-one}

Ein Haushalt in einer Gemeinschaft mit Energy Sharing zahlt für die Kilowattstunden, die ihm der Aufteilungsschlüssel zuweist, den Energiepreis der Gemeinschaft und für den Rest den Preis seines Lieferanten. `SlotPrice::shared_import_ct` ist derselbe Stapel mit dem Energiepreis der Gemeinschaft an dessen Stelle, sodass sich beide direkt vergleichen lassen. Netzentgelte, Umlagen und Mehrwertsteuer fallen weiterhin an, weil der Strom durch das öffentliche Netz fließt, es sei denn, der Vertrag der Gemeinschaft legt ein eigenes Netzentgelt fest.

Bei einem Netzentgelt von 10 ct/kWh und den Umlagen von 2026 kostet eine Kilowattstunde aus einer Gemeinschaft, die für **12 ct/kWh netto** verkauft, brutto **34,0 ct**, gegenüber **49,5 ct** bei einem Lieferanten, der netto 25 ct/kWh für die Energie verlangt: etwa 31 % weniger.

`SlotPrice::sharing_discount_f64` wird nie negativ, was den Sharing-Term des Planers konvex hält. Eine Gemeinschaft, die teurer ist als der Lieferant, wird ohne Vorteil bepreist, weil die Zuteilung gilt, ob der Haushalt sie will oder nicht. [Der Planer](@/docs/optimizer.de.md#ss-42c-the-neighbours-roof-as-a-cheap-block-of-import).

## Preisabfragen ohne Solver {#price-queries-without-a-solver}

Viele Fragen eines Haushalts brauchen nur den Preisstapel, keine Optimierung:

```rust
let stack = PriceStack::build(&tariff, horizon);

// „Wann soll das Auto laden?“ – die acht günstigsten Viertelstunden.
let cheapest = stack.cheapest(8);

// Viertelstunden mit negativem Spotpreis, in denen § 51 EEG die Einspeiseförderung auf null setzen kann.
let negative = stack.negative_price_slots();

// Ob sich das Laden eines Speichers aus dem Netz überhaupt lohnen kann: Die Spanne muss
// die Verluste von Laden und Entladen und den Verschleiß decken, bevor etwas übrig bleibt.
let spread = stack.spread_ct();
```

## Woher die Preise zur Laufzeit kommen {#where-the-prices-come-from-at-runtime}

`tariffd` ruft die veröffentlichten Kurven ab, gleicht eine Zeitscheibe, die mehrere Quellen melden, in einer festen Vertrauensreihenfolge ab (ENTSO-E, dann SMARD, dann aWATTar) und hält zwei Tage zurück und voraus im Cache, damit ein WAN-Ausfall die Planung nicht stoppt. Eine Preiskurve, die vor dem Planungshorizont endet, ist gültig: Der Horizont kann über die letzte veröffentlichte Auktion hinausreichen. Zeitscheiben dahinter werden mit `fallback_ct_per_kwh` bepreist und als unbekannt gekennzeichnet, sodass der Planer keinen Grund hat, eine davon einer anderen vorzuziehen. [Preisdienst der Flotte](@/docs/services.de.md#tariffd-the-price-stack).
