+++
title = "Geräte und Treiber"
description = "Wechselrichter, Batteriespeicher, Zähler und Steuerbox per SunSpec, Modbus TCP und RTU, M-Bus, EEBUS und OPC UA an ems anbinden und fehlende Messwerte prüfen."
weight = 11

[extra]
meta_title = "SunSpec-, Modbus- und EEBUS-Geräte anbinden"
group = "Control and metering"
+++

Das Haushalts-Gateway `hemsd` spricht mit jedem Gerät über einen Treiber, den du als `[[drivers]]`-Eintrag in `house.toml` deklarierst. Wähle den Treiber, der zu dem passt, was das eingebaute Gerät unterstützt, und lass **Setup** die Identität des Geräts auslesen, bevor du die Konfiguration übernimmst. Ein TCP-Port, der antwortet, beweist nicht, dass dahinter der erwartete Wechselrichter oder Netzanschlusszähler steckt.

## Einen Treiber wählen {#choose-a-driver}

| Gerät | Treiber | Was du prüfst | Anleitung |
|---|---|---|---|
| Hybrid-Wechselrichter mit bekannter Registerbelegung (KOSTAL, Sungrow) | `kind = "profile"` | Modell, Sensorposition, wo das Profil danach fragt, jeden Wert gegen die Anzeige des Geräts | [Profil](#read-a-hybrid-inverter-through-a-profile) |
| SunSpec-Wechselrichter, -Zähler oder -Batteriespeicher im Netzwerk | `kind = "sunspec"` | Unit, Modellliste, Rolle, Nennleistung, Vorzeichen und Richtung der gemessenen Leistung | [SunSpec](#connect-a-sunspec-device-over-modbus-tcp) |
| Zähler mit SunSpec-Modell 203 an RS-485 | `kind = "serial-sunspec"` plus `[serial_buses.NAME]` | Bus, Unit-Adresse, Modell 203, Seriennummer des Zählers | [Serieller Zähler](#commission-a-serial-grid-meter) |
| Anderes Modbus-TCP-Gerät (Wärmepumpe, Wallbox) | `kind = "registers"` | Registerbereich und Adresse, Breite, Wortreihenfolge, Skalierung und Feld aus dem Registerhandbuch des Herstellers | [Herstellerbelegung](#map-a-vendor-s-modbus-registers) |
| Kabelgebundener M-Bus-Wärmezähler | Tabelle `[heat_meter]` | Pegelwandler, Primäradresse, Herstellerkürzel, achtstellige Zähler-ID | [Wärmezähler](#read-a-wired-heat-meter) |
| Steuerbox (§ 14a) | `kind = "eebus-lpc"` | Identität der Gegenstelle, angenommene Reduzierung, Zeit seit dem letzten Heartbeat | [EEBUS](#connect-eebus-devices) |
| EEBUS-Ladepunkt, Warmwasserkreis oder Wärmepumpe | `eebus-ev`, `eebus-dhw`, `eebus-heat-pump` | Unterstützter Use Case, ob er liest oder steuert, die gepinnte SKI der Gegenstelle | [EEBUS](#connect-eebus-devices) |
| Matter-Gerät | Lokaler Matter Server | In Betrieb genommener Endpunkt und Fabric. ems liest nur die Wirkleistung. | [Leistung von Matter-Geräten](@/docs/household.de.md#matter-appliance-power) |
| Industrieller OPC-UA-Bezugszähler (`cemsd`) | `cemsd capture-meter` | Identität des Registers, gepinntes Serverzertifikat, unabhängige Viertelstundenabschlüsse | [OPC UA](#commission-an-industrial-opc-ua-meter) |

`services/hemsd/hemsd.example.toml` enthält ein kommentiertes Beispiel für jeden Treiber. Wenn du einen OCPP-Ladepunkt proben willst, statt einen anzuschließen, starte die [Simulation einer E-Auto-Abfahrt](@/docs/simulation.de.md#check-an-ev-departure).

### Modbus-Units und SunSpec-Modelle in Kürze {#modbus-units-and-sunspec-models-in-brief}

Modbus ist ein Registerprotokoll: Das Gateway fragt nummerierte 16-Bit-Register ab, und das Gerät antwortet mit deren Inhalt. Modbus TCP läuft über das Hausnetz, Modbus RTU über eine serielle RS-485-Leitung. Die *Unit* ist die Adresse des Geräts hinter einer Verbindung, sodass sich mehrere Geräte ein Gateway oder ein Kabel teilen können. SunSpec standardisiert diese Register als nummerierte *Modelle*, zum Beispiel 103 für einen dreiphasigen Wechselrichter oder 203 für einen dreiphasigen Zähler in Sternschaltung, sodass ein einziger Treiber Geräte vieler Hersteller liest. Die Protokolle und Rollen im deutschen Markt beschreibt der [Hintergrund](@/docs/background.de.md#s2-and-sunspec-talking-to-devices-and-to-other-managers).

## Einen Hybrid-Wechselrichter über ein Profil lesen {#read-a-hybrid-inverter-through-a-profile}

Viele Hybrid-Wechselrichter messen Dach, Batteriespeicher und Netzanschluss, veröffentlichen das meiste davon aber in eigenen Registern statt in SunSpec. Ein Geräteprofil sagt, welches Register was bedeutet. Die Konfiguration nennt deshalb das Gerät und keine Register.

| Profil | Geräte | Liest | Nachweis |
|---|---|---|---|
| `kostal-plenticore` | Wechselrichter, die sich als KOSTAL PLENTICORE ausweisen | Netzanschluss, PV, Batteriespeicher | Handbuch |
| `sungrow-sh` | Sungrow-Hybrid-Wechselrichter SH und MG für Wohngebäude | Netzanschluss, PV, Batteriespeicher | Handbuch |

**Handbuch** heißt: Die Register stammen aus dem Dokument des Herstellers und sind nicht gegen ein aufgezeichnetes Gerät geprüft. **Aufgezeichnet** heißt: Das Profil reproduziert außerdem die Werte eines echten Geräts. In beiden Fällen vergleichst du die ersten Messwerte mit der Anzeige des Wechselrichters.

1. Liste die Profile auf und lies das Gerät einmal aus:

   ```sh
   hemsd device list
   hemsd device read 192.168.1.50
   ```

   `device read` findet den Modbus-Port (502 oder 1502) und die Unit, gibt Modell und Seriennummer aus und beschreibt in Worten, was jedes Asset misst: `2500 W bought`, `800 W discharging · 55 % charged`. Der Befehl liest nur und akzeptiert nur private Adressen. Stoppe zuerst das Gateway, falls der Wechselrichter nur einen Modbus-Client gleichzeitig bedient.
2. Schreibe einen Eintrag pro Asset. Setup erkennt diese Geräte auch an ihrer Adresse.

   ```toml
   [[drivers]]
   kind = "profile"
   profile = "kostal-plenticore"
   asset = "netzanschluss-zaehler"
   address = "192.168.1.50"
   confirmed = true
   ```

   Die Rolle folgt aus dem Asset. Port und Unit kommen aus dem Profil, sofern `address` oder `unit` nichts anderes angeben. Einträge mit derselben Adresse teilen sich eine Verbindung.
3. Beantworte die Frage des Profils mit `confirmed`. Manche Fakten stehen in keinem Register: Ein KOSTAL-Zählerregister enthält nur dann die Leistung am Netz, wenn der Sensor am Netzanschluss sitzt (Position 2). `hemsd run --check` gibt die Frage aus, wenn die Antwort fehlt.

Ein Profil liest nur. Nutze es für PV und Batteriespeicher im [Beobachtungsmodus](@/docs/household.de.md#observe-a-household) und für den Netzanschlusszähler in jedem Modus. Der Treiber prüft das Modell nach jedem Verbindungsaufbau und meldet nichts, bis es passt. Ein fehlender Batteriespeicher oder Zähler wird im Log benannt und nie als 0 W gelesen.

Wenn du helfen willst, den Nachweis eines Profils auf **Aufgezeichnet** zu bringen, führe `hemsd device read ADDRESS --record FILE` aus. Die Datei enthält die Register hinter dem Messwert, ohne Seriennummer und Adresse. [Schick sie ein](https://github.com/hupe1980/ems/tree/main/crates/ems-drv/profiles/recordings).

## Ein SunSpec-Gerät über Modbus TCP anbinden {#connect-a-sunspec-device-over-modbus-tcp}

```toml
[[drivers]]
kind = "sunspec"
asset = "pv"
address = "192.0.2.10:502"
unit = 1
rating_kw = 8.0

[[drivers]]
kind = "sunspec"
asset = "netzanschluss-zaehler"
address = "192.0.2.11:502"
unit = 1
listens_only = true
```

Das Gateway durchläuft die SunSpec-Modellkette auf der konfigurierten Unit und weist die Rolle nach dem zu, was es findet:

| Rolle | Gelesene SunSpec-Modelle |
|---|---|
| Wechselrichter | 101–103 (und die Float-Varianten 111–113), 701 |
| Zähler | 201–204 (und 211–214) |
| Batteriespeicher | 802 für den Ladezustand; 124, wenn der Speicher nur das ältere Speichermodell veröffentlicht, gelesen aus `ChaState` |
| Erzeugungsobergrenze | 123 (`WMaxLimPct`), das `rating_kw` braucht, weil SunSpec die Obergrenze als Prozentsatz der Nennleistung angibt |

Jeder Eintrag liest nur, was zu seinem Asset gehört. Ein Punkt, den das Gerät als nicht implementiert markiert oder dessen Skalierungsfaktor fehlt oder außerhalb des Bereichs liegt, gilt als nicht vorhanden, nie als Zahl. Prüfe das erkannte Modell in Setup, bevor du die Konfiguration übernimmst.

- **Hybrid-Wechselrichter.** Ein Gerät, das Modell 124 neben 103 veröffentlicht, bleibt ein Wechselrichter. Über SunSpec meldet es eine einzige Leistung für das Dach abzüglich dessen, was der Batteriespeicher aufnimmt. Deshalb weigert sich das Gateway, Dach und Batteriespeicher zugleich daraus zu lesen. Nutze für beides ein [Geräteprofil](#read-a-hybrid-inverter-through-a-profile) oder lass eines weg.
- **Nur lesende Units.** Setze `listens_only = true` für einen Zähler und für einen Wechselrichter, dessen Abregelung der Haushalt nicht zugestimmt hat.
- **Erzeugungsobergrenzen.** Nach einem erneuten Verbindungsaufbau erkennt der Treiber die Unit neu, bevor er eine Obergrenze annimmt. Eine Modbus-Schreibbestätigung bestätigt nur, dass die Anfrage angekommen ist. Deshalb liest der Treiber die aktive Grenze und den Freigabezustand zurück. Gibt der Wechselrichter nicht an, wie seine Grenze skaliert ist (`WMaxLimPct_SF`), sendet das Gateway keine Obergrenze, und das Befehlsergebnis in Setup nennt den Grund. Vergleiche das Ergebnis mit der gemessenen Erzeugung und dem verfügbaren Sonnenlicht: Ein Dach, das an einem bewölkten Tag unter der Obergrenze erzeugt, ist kein Beleg dafür, dass die Abregelung funktioniert.

Das [virtuelle Haus](@/docs/simulation.de.md#exercise-battery-control) hat einen Batteriespeicher, der die AC-Leistung über Modell 701 und den Ladezustand über Modell 802 meldet. Standardmäßig läuft er im Eigenverbrauchsmodus. Starte es mit `--manage-storage`, damit das Gateway vorzeichenbehaftete Watt über Modell 704 anfordern kann (`manage_storage = true` im Treibereintrag). Nutze für diesen Speicher einen Regeltakt von 1–3 Sekunden. Er kehrt zum Eigenverbrauch zurück, wenn seine 30-sekündige Regelperiode ohne Erneuerung abläuft.

## Die Modbus-Register eines Herstellers abbilden {#map-a-vendor-s-modbus-registers}

Für ein Gerät, das weder SunSpec noch ein bekanntes Profil spricht, deklarierst du seine Register aus der Registertabelle des Herstellers für die installierte Firmware:

```toml
[[drivers]]
kind = "registers"
asset = "waermepumpe"
address = "192.0.2.30:502"
unit = 1
points = [
  { space = "input", register = 507, word = "s16", scale = 0.1, field = "temperature_c" },
  { register = 2240, word = "u32", field = "power" },
]
writes = [
  { command = "thermal_mode", register = 1501, heat = 1, cool = 2 },
]
```

| Schlüssel | Werte |
|---|---|
| `word` | `u16` (Standard), `s16`, `u32`, `s32`, `f32` |
| `order` | `big` (Standard) oder `little` für Geräte, die das niederwertige Wort zuerst senden |
| `scale` | Faktor vom Rohwert zur Einheit des Felds (Standard 1) |
| `writes[].command` | `thermal_mode` (`heat`, `cool`), `on_off` (`on`, `off`), `operation_mode` (`modes`), `charging_amps` |

Eine Belegung ist nur lesend, bis sie `writes` aufführt. Jeder Schreibeintrag nennt ein Holding-Register und genau die Rohwerte, die es annehmen darf. So kann eine Wärmepumpe mit dokumentiertem Heiz-/Kühlregister den Modus wechseln, ohne beliebige Schreibzugriffe zu erlauben. `operation_mode` führt einen Rohwert pro Zustand auf; so werden SG-Ready-Zustände abgebildet. Ein Register, das die Herstellermarkierung für „nicht verfügbar“ enthält, gilt als nicht vorhanden. Ein falsch geschriebener Schlüssel wird abgelehnt.

Für eine fest dreiphasige Wallbox schreibt `charging_amps` eine Grenze in ganzen Ampere pro Leiter. Das Gateway rundet ab und prüft die zurückgemeldete Registeradresse und -anzahl. Ein geplanter Ladevorgang braucht außerdem aktuelle Angaben zu gestecktem Kabel, Ladestand und nutzbarer Kapazität sowie ein Abfahrtsziel des Haushalts. Das virtuelle Haus erzeugt mit `--with-ev` eine funktionierende Wallbox-Belegung und ein Abfahrtsziel: [eine Fahrzeugabfahrt prüfen](@/docs/simulation.de.md#verify-a-vehicle-departure).

## Einen seriellen Netzzähler in Betrieb nehmen {#commission-a-serial-grid-meter}

Diesen Weg nutzt du für einen dreiphasigen Zähler in Sternschaltung, der SunSpec-Modell 203 über Modbus RTU bereitstellt. Das [WattNode WND-WR-MB Reference Manual](https://ctlsys.com/wp-content/uploads/2023/07/WND-WR-MB-WattNode-Ref-Manual.pdf) beschreibt einen solchen Zähler.

Gib vorher jedem Zähler auf der RS-485-Leitung eine eindeutige Unit-Adresse (1–247) und stelle auf allen Geräten dieselbe Baudrate (9600, 19200, 38400, 57600 oder 115200), Parität und Stoppbits ein. Nutze einen Adapter mit automatischer Senderichtungsumschaltung oder einen UART, dessen Systemtreiber die RS-485-Richtung steuert.

1. Lege eine neue `house.toml` an, die nur die Bus-Deklaration enthält. Ersetze den Beispielpfad durch den Gerätepfad deines Adapters. Unter Linux übersteht ein Pfad unter `/dev/serial/by-id/` eine Neunummerierung.

   ```toml
   [serial_buses.cabinet]
   path = "/dev/serial/by-id/usb-grid-meter-adapter"
   baud = 19200
   parity = "even"
   stop_bits = 1
   ```

2. Starte `hemsd run --config house.toml`, melde dich mit dem ausgegebenen Code an und wähle in Setup den RS-485-Bus. Gib die Unit des Netzzählers ein. Vergleiche Hersteller, Modell und Seriennummer, die gemeldet werden, mit dem Typenschild des Zählers, bevor du bestätigst.
3. Öffne nach dem Neustart **Setup → Serial meters**. Prüfe die vorzeichenbehaftete Wirkleistung gegen die Zähleranzeige und prüfe die Zählwerke für Netzbezug und Einspeisung.

Für eine separat gemessene Grundlast fügst du einen zweiten `[[drivers]]`-Eintrag mit `kind = "serial-sunspec"`, `asset = "haushalt"`, demselben `bus` und eigener `unit` hinzu. Das Gateway fragt beide Zähler über einen Port ab und stellt die Messwerte in `GET /v1/trust` bereit.

### Wenn ein serieller Zähler nicht mehr antwortet {#when-a-serial-meter-stops-answering}

Das Gateway markiert den Zähler als veraltet, lässt die Zeit seines letzten Messwerts sichtbar und löscht seine Werte, bis ein neuer Messwert eintrifft. Es protokolliert `serial meter did not answer` einmal mit dem Grund und erneut nur, wenn sich der Grund ändert:

| Grund im Log | Prüfen |
|---|---|
| `no answer` | Unit-Adresse und A/B-Verdrahtung |
| `not the answer: CRC mismatch` oder `not the answer: noise on the line` | Baudrate, Parität, Stoppbits und Abschlusswiderstand |
| `not the answer: reply from unit N where unit M was asked` | Ein anderer Zähler auf der Leitung antwortet mit denselben Einstellungen |

Um Inbetriebnahme, Zählertausch und einen verlorenen Messwert über ein Pseudo-Terminal zu proben, führe `just serial-meter-trial` unter macOS oder Linux mit installiertem Chrome oder Chromium aus.

## Einen kabelgebundenen Wärmezähler lesen {#read-a-wired-heat-meter}

M-Bus (Meter-Bus) ist der Zweidrahtbus, über den Wärme- und Wasserzähler ausgelesen werden. Ein Pegelwandler setzt ihn auf eine serielle Schnittstelle um. Schließe einen kabelgebundenen M-Bus-Wärmezähler über einen eigenen Wandler an und übertrage dann seine Primäradresse (0–250), das dreibuchstabige Herstellerkürzel und die achtstellige ID in die Konfiguration. Führende Nullen bleiben innerhalb der Anführungszeichen erhalten.

```toml
[heat_meter]
path = "/dev/serial/by-id/usb-mbus-converter"
address = 17
manufacturer = "KAM"
meter_id = "06855817"
baud = 2400
poll_s = 60
```

| Schlüssel | Standard | Erlaubt |
|---|---|---|
| `baud` | 2400 | 2400 oder 9600 (8 Datenbits, gerade Parität, ein Stoppbit) |
| `poll_s` | 60 | 2–3600 Sekunden zwischen abgeschlossenen Lesevorgängen. Wähle ein Intervall, das der Zählerhersteller erlaubt. |

Du kannst diese Tabelle vor dem ersten Setup anlegen; die Inbetriebnahme des elektrischen Netzanschlusszählers behält sie bei. Prüfe sie mit `hemsd run --config house.toml --check`, starte das Gateway neu und öffne **Setup → Heat meter**. Vergleiche die kumulierten thermischen Wh mit der Zähleranzeige und rechne dabei von kWh oder MWh auf dem Zählwerk um.

**Was gelesen wird.** Klartext-Telegramme mit langem Header von einem Wärmezähler im Vor- oder Rücklauf; dabei folgt das Gateway bis zu vier Telegrammen, wenn der Zähler meldet, dass weitere Datensätze folgen. Ein Messwert braucht einen fehlerfreien Gerätestatus und genau eine unveränderte aktuelle Summe aus der Wh-Familie für den ganzen Zähler; Register für Historie, Tarife und Untereinheiten werden davon unterschieden. Kombinierte Wärme-/Kältezähler, Joule-Register und Funkempfänger brauchen andere Profile. Eine Anfrage ohne gültige Antwort wird bis zu dreimal gesendet, bevor die Abfrage als fehlgeschlagen zählt. Thermische Energie bleibt außerhalb der elektrischen Bilanz.

**Was Setup zeigt.** Die Empfangszeit des letzten angenommenen Messwerts oder einen dieser Fehler. Jeder Fehler löscht den aktuellen Wert und behält die Zeit des letzten erfolgreichen Lesevorgangs.

| Setup zeigt | Ursache |
|---|---|
| **Unexpected meter** | Die Antwort kam von einer anderen Primäradresse oder aufgedruckten Zähler-ID |
| **Unusable reading** | Ein defekter Frame, zwei Zähler auf derselben Adresse oder ein Zähler, der nach vier Telegrammen noch weiterblättert |
| **Reading unavailable** | Der Wandler schweigt |

Prüfe die Verdrahtung und die bei der Inbetriebnahme hinterlegte Identität und warte dann auf die nächste Abfrage. Dasselbe Ergebnis erscheint in `hemsd doctor` und unter `heat_meter` in der authentifizierten Antwort von `GET /v1/trust`. Um Zählertausch, Ausfall und Wiederherstellung zu proben, führe `just heat-meter-trial` unter macOS oder Linux mit Chrome oder Chromium aus. Die M-Bus-Dekodierung stammt aus [mbus-kit](https://github.com/hupe1980/mbus-kit).

## EEBUS-Geräte anbinden {#connect-eebus-devices}

EEBUS ist das Protokoll, das deutsche Steuerboxen nach § 14a und viele Geräte nutzen. Seine SHIP-Schicht ist der authentifizierte TLS-Transport; Gegenstellen erkennen einander an der SKI ihres Zertifikats. Jede Fähigkeit ist ein *Use Case*. [Was § 14a und die Steuerbox sind](@/docs/background.de.md#the-steuerbox-and-eebus-how-the-limit-arrives).

| Treiber | Gegenstelle | Use Cases | Was das Gateway tut |
|---|---|---|---|
| `eebus-lpc` | Steuerbox | LPC, LPP, MGCP | Nimmt die SHIP-Verbindung der gekoppelten Box an, meldet ihr die Leistung des Anschlusses, zeichnet Reduzierung, Bestätigung und Heartbeat auf und gibt die Grenze an den Wächter weiter |
| `eebus-ev` | Ladepunkt | EVCC, EVSOC | Liest Verbindung, Ladezustand und Kapazität. Ladebefehle brauchen einen eigenen Aktortreiber. |
| `eebus-dhw` | Warmwasserkreis | MDT, CDSF | Liest die Speichertemperatur und kann eine einmalige Aufladung anfordern |
| `eebus-heat-pump` | Wärmepumpe | LPC, OHPCF, MRT, MOT | Gibt die Grenze nach § 14a an das Gerät weiter und hält seine Bestätigung fest; startet und stoppt den Verdichter; liest Raum- und Außentemperatur |

Bei Geräten wählt sich das Gateway in den SHIP-Endpunkt des Geräts ein (per Konvention Port 4712) und akzeptiert nur die in `ski` konfigurierte SKI. Öffne **Setup**, um den letzten Heartbeat der Steuerbox zu prüfen. Wie Grenzen, Heartbeats und der Failsafe zusammenwirken, beschreibt [der EEBUS-Zustandsautomat für die Leistungsbegrenzung](@/docs/grid-rules.de.md#the-eebus-limitation-machine).

Das TLS des Gateways bietet zuerst die ECDHE-ECDSA-Suiten mit AES-GCM und ChaCha20-Poly1305 an und zuletzt `TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA256`, die eine Suite, die SHIP vorschreibt. Auch eine Box oder ein Gerät, das nur diese Suite anbietet, bekommt eine Verbindung; [Interoperabilität](@/docs/interop.de.md#jeebus-results) hält eine solche Gegenstelle fest.

## Einen industriellen OPC-UA-Zähler in Betrieb nehmen {#commission-an-industrial-opc-ua-meter}

OPC UA ist das Client-Server-Protokoll der Industrieautomatisierung. Das Industrie-Gateway `cemsd` (gebaut mit `--features opcua`) liest ein kumuliertes Bezugsregister vom OPC-UA-Server einer Anlage über eine verschlüsselte Sitzung.

1. **Erfassen.** Führe `cemsd capture-meter` mit einem geprüften Registervertrag und dem gepinnten Zertifikat des Servers aus. Jede Beobachtung behält ihren Quellzeitstempel, ihren Status und ihre ursprüngliche numerische Genauigkeit. Bezugsrichtung und Rücksetzperiode stammen aus der Datenpunktliste des Standorts.
2. **Prüfen.** Führe `cemsd commission-meter --format html` mit den unabhängigen Viertelstundenabschlüssen des Standorts aus. **Go to first exception** bringt dich zur betroffenen Berliner Viertelstunde. Unter **First excluded reading** findest du die Erfassungszeile und den Grund. Liefert der Zähler eine Quellzeit, führt der Link zur passenden Viertelstunde; eine gemeinsame Grenze verlinkt auf beide Viertelstunden.
3. **Kontrollieren.** Prüfe den UTC-Offset während der doppelten Herbststunde. Eine fehlende Grenze lässt die Differenz unbekannt. Ist das Register ein 32-Bit-Float, fällt seine Auflösung ab 16.777.216 Wh unter 1 Wh.

Befehlszeilen und eine Beispielerfassung: [Commission an OPC UA import meter](https://github.com/hupe1980/ems/tree/main/services/cemsd#commission-an-opc-ua-import-meter). `just opcua-meter-trial` führt Erfassung und Prüfung gegen einen simulierten Server aus.

<a href="../../../screens/industrial-meter-review.png"><img src="../../../screens/industrial-meter-review.png" width="650" style="max-width:100%;height:auto" loading="lazy" alt="Inbetriebnahmebericht, der einen ausgeschlossenen Registermesswert anhand von Erfassungszeile, OPC-UA-Status und Quellzeit ausweist, mit Links zu den beiden angrenzenden Viertelstunden"></a>

## Eine Konfiguration vor dem Start prüfen {#check-a-configuration-before-you-start}

```sh
hemsd run --check --config house.toml
hemsd doctor --config house.toml
```

`run --check` baut den Standort und die Treiber auf und beendet sich, ohne einen Socket zu öffnen. So findet es widersprüchliche Deklarationen. `doctor` prüft das laufende Gateway: Geräteantworten, Kopplung und Uhr. Es braucht die Zugangsdaten des Gateways und erreichbare Geräte.

Wähle in Setup die vorgesehene Rolle, prüfe die erkannte Identität und die Messwerte und kontrolliere die vorgeschlagene Konfiguration, bevor du sie übernimmst. Telemetrie und Befehlsergebnisse stehen in der [lokalen API](@/docs/api.de.md). Für einen Testaufbau mit virtuellem Wechselrichter, Zähler, Batteriespeicher und virtueller Steuerbox folge [Ein Haus ohne Hardware](@/docs/getting-started.de.md#a-house-without-hardware).

## Wie aus einer Leistungsgrenze ein Gerätebefehl wird {#how-a-power-limit-becomes-a-device-command}

Der Schiedsrichter entscheidet in Watt, Geräte nehmen aber andere Einheiten an: Ein Wechselrichter akzeptiert eine Erzeugungsobergrenze, eine Ladestation einen Strom pro Leiter und ein Gerät mit fester Drehzahl einen von wenigen Betriebszuständen. Das Gerätemodell übersetzt den erlaubten Bereich in einen Befehl, dem das Gerät physikalisch folgen kann, bevor der Treiber ihn kodiert.

Ein Beispiel: Eine dreiphasige Ladestation mit einem Minimum von 6 A pro Phase braucht bei 230 V etwa 4,1 kW. Bleiben unter einer gemeinsamen Grenze nur 3 kW übrig, würde das Minimum auf drei Phasen sie überschreiten. Das Laden pausiert deshalb, sofern die Ladestation nicht auf weniger Phasen umschalten kann. SG-Ready-Kontakte brauchen eine explizite Zuordnung, weil ihre Zustände Betriebsempfehlungen und -einschränkungen sind, keine lineare Wattskala.

## Der Treibervertrag {#the-driver-contract}

Ein Treiber deklariert, was er misst und was er steuern kann. Ein Gerät darf getrennte Mess- und Steuerpfade haben, wenn sich ihre Zuständigkeiten nicht überschneiden; die Registry lehnt widersprüchliche Zuständigkeit ab. `ems-drv` parst Nachrichten und erzeugt Ereignisse, und das Gateway plant Lesevorgänge, verwaltet Sockets und wendet die Grenzen des Standorts an.

- **Aktualität.** Abgefragte Geräte müssen rechtzeitig antworten, während ein Abonnement, das nur Änderungen veröffentlicht, einen Wert zu Recht lange wiederholen darf. Die Registry beurteilt die Aktualität nach der Semantik des jeweiligen Treibers und seinem Verbindungszustand. Setup unterscheidet ein stilles oder getrenntes Gerät von einem, das auf einen Befehl geantwortet, die Überprüfung aber nicht bestanden hat.
- **Gestellte Uhr.** Wird die Uhr des Gateways vor- oder zurückgestellt, ändert das weder den Failsafe nach § 14a noch ein Limit, eine Abfrage, eine Übersteuerung oder die Vorgabe eines Energiemanagers. Treiber zählen mit einer Uhr, die nur vorwärts läuft, und nutzen die Kalenderzeit nur für Zeitstempel. Das Gateway protokolliert die Korrektur.
- **Wiederverwendung.** Ein anderes Programm kann SunSpec-Geräte mit `ems-drv` und einer eigenen Socket-Schleife lesen. Mit `ems_drv::testing::FakeSunSpec` kann es nachweisen, dass sein Adapter nur liest.
