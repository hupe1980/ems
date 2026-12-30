+++
title = "Testen mit emstest"
description = "Jeden Energiemanager mit emstest aus pytest testen: ein simulierter SunSpec-Haushalt und eine EEBUS-Steuerbox nach § 14a finden verpasste Grenzen."
weight = 13

[extra]
meta_title = "HEMS mit pytest und virtueller Steuerbox testen"
group = "Integration and operations"
+++

`emstest` ist ein Python-Testkit für Home-Energy-Management-Systeme (HEMS):
für `hemsd` von ems oder jedes andere. Es simuliert den Haushalt, den ein HEMS
verwaltet – einen PV-Wechselrichter, einen Batteriespeicher und den Zähler am
Netzanschluss, alle per SunSpec über Modbus TCP – und die Steuerbox des
Netzbetreibers, die Leistungsgrenzen nach § 14a EnWG über EEBUS LPC
(Limitation of Power Consumption) sendet. Ein Test stellt Sonne und Last ein,
schreibt eine Grenze und prüft, was der Haushalt getan hat.

```console
pip install emstest
```

Das Paket hat keine Laufzeitabhängigkeiten und liefert ein abi3-Wheel pro
Plattform für Python 3.11 und neuer. Seine Fehler sagen, wer schuld ist:
`AssertionError` (und seine Unterklasse `HemsError`) heißt, das HEMS liegt
falsch, `ValueError`, dass der Test falsch ist, und `OSError`, dass es an der
Maschine liegt, zum Beispiel an einem bereits belegten Port.

Die Geräte und die Box bauen auf den Crates von ems auf: den SunSpec-Registerabbildern,
die das virtuelle Haus liefert, der Batterie- und Wechselrichterphysik von
`ems-sim` und dem Energy Guard von `eebus` über SHIP mit gegenseitigem TLS. Sie
sprechen nur öffentliche Protokolle, sodass sich jedes HEMS testen lässt, das
diese implementiert.

## Ein erster Test {#a-first-test}

```python
def test_the_battery_takes_the_surplus(house):   # gestartet, und danach gestoppt
    house.sun_kw = 6
    house.load_kw = 1
    house.wait(30)
    assert house.reading.battery_kw > 4
```

`pytest` führt ihn ohne Konfiguration aus: Die Fixture `house` startet einen
Haushalt auf einem freien Loopback-Port und stoppt ihn nach dem Test. Seine
Modbus-Units sind:

| Unit | Gerät | SunSpec-Modelle |
|---|---|---|
| 1 | Wechselrichter | 1, 103, 123 (Obergrenze), 701 |
| 2 | Zähler am Netzanschluss | 1, 203 |
| 3 | Batteriespeicher | 1, 802, 704 (Sollwert), 701 |

Ohne Sollwert regelt sich der Speicher selbst wie ein Hybridwechselrichter: Er
speichert den Überschuss und deckt das Defizit. Ein Sollwert über Modell 704
übernimmt und verfällt nach 30 Sekunden, wenn er nicht erneuert wird. Eine
Obergrenze über Modell 123 deckelt die PV-Leistung. `house.writes` hält jeden
Schreibzugriff des HEMS fest, mit Modell, Datenpunkt und Antwort.

## Eine Grenze nach § 14a testen {#test-a-ss-14a-limit}

Die Fixture `steuerbox` verbindet eine Steuerbox mit dem HEMS, das `--emstest-hems` nennt, und überspringt den Test, wenn keines genannt ist.

```python
def test_a_limit_is_held(house, steuerbox):   # steuerbox: mit dem HEMS verbunden
    house.load_kw = 9
    ack = steuerbox.limit(4.2)                 # Reduzierung nach § 14a über EEBUS LPC
    assert ack.active and ack.kw == 4.2
    house.assert_import_at_most(4.2, within=15, hold=60)
```

```console
pytest --emstest-port 1502 --emstest-hems 192.0.2.10:4712 --emstest-hems-ski "1A2B 3C4D …"
```

Konfiguriere das HEMS einmal: Es liest Modbus TCP von Port 1502, Units 1 bis 3,
und vertraut dem SKI der Box (dem Subject Key Identifier ihres Zertifikats, den
EEBUS als Geräteidentität nutzt). `emstest ski` gibt ihn aus, ebenso der
pytest-Header eines Laufs, der ein HEMS nennt. Die Identität liegt in
`~/.emstest/steuerbox.pem` oder unter `$EMSTEST_IDENTITY`, sodass der SKI
zwischen Läufen gleich bleibt.

Ein Fehlschlag zeigt seine Belege. Bricht eine Schranke, während sie halten
musste, sind das die Messwerte um den Moment, in dem sie brach:

```text
HemsError: grid import ≤ 4.20 kW was reached at 10:09:08 but broken during the 180 s it had to hold — first at 10:11:40  grid  +6.00 kW …

  readings:
    … 132 earlier readings
    10:11:38  grid  +1.00 kW  pv  0.00 kW  battery  -5.00 kW   0%  load  6.00 kW
    10:11:39  grid  +3.05 kW  pv  0.00 kW  battery  -2.95 kW   0%  load  6.00 kW
  ▶ 10:11:40  grid  +6.00 kW  pv  0.00 kW  battery  +0.00 kW   0%  load  6.00 kW
    … 41 later readings
  writes from the HEMS:
    (the HEMS wrote nothing)
```

### Schreibzeitpunkte {#write-timing}

LPC erlaubt einem Energy Guard, der Rolle, die die Steuerbox spielt, jeden
Datenpunkt höchstens einmal alle fünf Minuten zu schreiben (Implementation
Guide §2.10), und jede Ablehnung verlängert die Wartezeit bis zum nächsten Versuch um eine Minute (§2.5); `eebus`
setzt beides durch. Liegt der nächste erlaubte Schreibzugriff später als der
`timeout` eines Aufrufs von `limit()` oder `failsafe()`, wirft der Aufruf einen
`ValueError`, der sagt, wann der Schreibzugriff hinausgeht und warum; die Box
behält den Wert und schreibt ihn dann. `steuerbox.next_write_in()` gibt die
Sekunden an, bis die zuletzt angeforderte Grenze hinausgeht.

Die Failsafe-Werte folgen auf eine bestätigte Grenze (Implementation Guide
§2.11): Ohne eine solche schreibt die Box zuerst die Grenze, die sie hält.
`failsafe()` kehrt zurück, sobald beide Werte auf dem HEMS gelten, sofort, wenn
das HEMS sie bereits hält.

## Eine Einspeisegrenze testen {#test-a-feed-in-cap}

Ein Dach unter einer Begrenzung nach § 9 EEG darf nur einen Teil seiner installierten Leistung einspeisen, und eine Wolkenkante oder ein Wasserkocher, der ausgeht, ist der Moment, in dem ein HEMS sie überschreitet. Kennt der Haushalt die Grenze, prüft er jeden Simulationsschritt dagegen, nicht nur die aufgezeichneten Sekunden:

```python
def test_the_cap_holds(make_house):
    house = make_house(sun_kw=8, load_kw=0.5)
    house.wait(60)                       # das HEMS übernehmen lassen
    house.feed_in_cap_kw = 5.88          # 60 % von 9,8 kWp, ab jetzt
    for sun, load in ((3, 0.5), (8, 0.5), (8, 2.5), (8, 0.3)):
        house.sun_kw, house.load_kw = sun, load
        house.wait(15)
```

Ein Test mit Grenze schlägt bei jedem Schritt darüber fehl: ein `with House(...)`-Block beim Verlassen, der Haushalt einer Fixture beim Abbau und `house.assert_feed_in_cap_held()` sofort. `house.breaches` listet jede Folge von Schritten über der Grenze mit ihrer höchsten Einspeisung. Mit `feed_in_cap_kw=` an `House` gilt sie ab dem ersten Schritt.

`house.silence("meter")` trennt die Leitung zum Netzzähler, zu `"inverter"` oder `"battery"`: Lesen und Schreiben schlagen dort fehl, während der übrige Haushalt weiterläuft. So prüft ein Test, dass eine Grenze auch ohne das Gerät gehalten wird. `house.answer("meter")` stellt sie wieder her.

```text
HemsError: grid export went past the 4.00 kW feed-in cap in 23 step(s), 1 run(s); worst 6.50 kW

  runs:
    10:00:32–10:00:52 (20 s)  worst 6.50 kW at 10:00:37
  readings: …
```

## Eine verlorene Grenze ist ein Fehler {#a-lost-limit-is-a-failure}

Ein HEMS, das eine Grenze bestätigt und dann jedes Gerät darüber laufen lässt, hat die Abregelung verloren, und ein Test, der nur die Bestätigung prüft, besteht trotzdem. `box.watch(house)` hält jede vom HEMS bestätigte Grenze am Haushalt fest; `house.limit_import(4.2)` hält eine von Hand fest. Ist die Reaktionszeit einer Grenze verstrichen (`response=`, standardmäßig 15 s, `et.RESPONSE_S`), ist jeder Messwert darüber ein `LostLimit`, ausgelöst dort, wo auch eine Überschreitung der Einspeisegrenze auffällt: beim Verlassen, beim Abbau oder sofort mit `house.assert_limits_taken()`. Eine Einspeisegrenze zählt ebenfalls. Eine Grenze, die vor Ablauf ihrer Reaktionszeit aufgehoben wird, wird nicht bewertet.

```python
def test_the_limit_is_taken(make_house, steuerbox):
    house = make_house(load_kw=6)
    steuerbox.watch(house).limit(4.2)    # bestätigt ist nicht befolgt
    house.wait(60)
```

```text
LostLimit: the § 14a limit of 4.2 kW (import) set at 10:00:05 was not taken within 15 s: 6.00 kW at 10:00:21
```

## Die Steuerbox-API {#the-steuerbox-api}

```python
box = et.Steuerbox(trust="<HEMS SKI>")
# feed_in=True: die Box spricht neben LPC auch LPP (§ 9 EEG)
box.connect("192.0.2.10:4712")       # oder box.listen(port=4712); box.wait_ready()
box.limit(4.2, duration=7200)        # Acknowledgement(active=True, kw=4.2, …)
box.clear()                          # deaktiviert die Grenze
box.watch(house)                     # bestätigte Grenzen am Haushalt bewerten
box.failsafe(4.2, duration=7200)     # Failsafe-Werte (2–24 h)
box.silence()                        # Heartbeats hören auf, die Verbindung bricht ab
box.silence(close=False)             # die Verbindung bleibt offen, und stumm
box.events                           # was die Box gesehen hat, mit Zeiten
```

Die Box vertraut nur dem SKI, den sie bekommt. `accept_first=True` vertraut
stattdessen der ersten Gegenstelle; eine solche Box darf jede Adresse anwählen,
aber nur auf Loopback lauschen.

## Die Uhr {#the-clock}

`clock="wall"` läuft in Echtzeit oder mit `speed` schneller. `clock="manual"`
bewegt sich nur, wenn der Test `wait()` aufruft, sodass ein simulierter Tag
Sekunden dauert. Das passt zu einem HEMS, das in Python geschrieben ist und vom
Test getaktet wird.

## pytest-Optionen {#pytest-options}

| Option | ini-Schlüssel | Standard |
|---|---|---|
| `--emstest-port` | `emstest_port` | ein freier Port pro Haushalt |
| `--emstest-host` | `emstest_host` | `127.0.0.1` |
| `--emstest-clock` | `emstest_clock` | `wall` |
| `--emstest-hems` | `emstest_hems` | keiner: die Fixture `steuerbox` überspringt |
| `--emstest-hems-ski` | `emstest_hems_ski` | die erste Gegenstelle; wer lauscht, braucht dann Loopback |
| `--emstest-identity` | `emstest_identity` | `~/.emstest/steuerbox.pem` |

Die simulierten Geräte nehmen Schreibzugriffe von jedem an, der sie erreicht;
deshalb muss eine Bindung an etwas anderes als Loopback ausdrücklich erfolgen:
Übergib `exposed=True` in Python oder `--exposed` an `emstest house`. Setzt du
`--emstest-host` auf eine Adresse außerhalb von Loopback, gilt das implizit.

## Einen Haushalt von der Kommandozeile starten {#run-a-household-from-the-command-line}

```console
emstest house --sun 6 --load 1 --steuerbox 192.0.2.10:4712 --limit 4.2
```

Das gibt Adresse, Units und den SKI der Box aus, dann eine Live-Zeile:

```text
12:00:05  grid ▲  1.20 kW  pv  6.00 kW  battery ▼  3.20 kW  54%  load  1.00 kW  last write battery model 704 ✓  § 14a 4.20 kW ✓ acknowledged
```

Im Terminal ändern `s`/`S` die Sonne, `l`/`L` die Last, und `q` beendet. Strg-C
gibt aus, was bezogen, eingespeist und geschrieben wurde. `emstest house --help`
listet die Nennwerte des Haushalts und die Optionen der Box.

## ems selbst testen {#test-ems-itself}

`just emstest-ems` führt das Kit gegen `hemsd` aus. Die Suite prüft, dass hemsd
jedes Gerät mit `hemsd device read` erkennt, die Einspeisebegrenzung nach § 9
EEG für ein 2025 in Betrieb genommenes Dach über eine Obergrenze nach Modell 123 in jedem Schritt hält, auch über Wolkenkanten und Lastwechsel hinweg, und die
Grenze und die Failsafe-Werte der Box bestätigt. Die Tests liegen in
`tools/emstest/tests/test_against_ems.py`, das auch zeigt, wie du eine Box für
den Haushalt konfigurierst. `just emstest` baut das Kit und führt seine eigene
Suite aus.

## Andere HEMS testen {#test-other-hems}

`emstest interop evcc` und `emstest interop jeebus` führen denselben Haushalt
und dieselbe Box gegen evcc oder jEEBus aus, jeweils in einem Container, der am
Ende des Laufs entfernt wird. Installiere dafür `emstest[peers]`.
[Interoperabilität](@/docs/interop.de.md) zeigt die Ergebnisse und wie du sie
reproduzierst.

## Was emstest nicht entscheidet {#what-emstest-does-not-decide}

Die Prüfungen messen; sie zertifizieren nicht. Was eine Installation nach § 14a
EnWG halten muss und wie schnell, hängt davon ab, wie ihre Geräte angeschlossen
sind; deshalb nennt jeder Test seine eigene Schranke.
