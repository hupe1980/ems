+++
title = "Das Haushalts-Gateway nutzen"
description = "Das ems-Haushalts-Gateway nutzen: Leistung, Ziele für E-Auto und Warmwasser mit Kosten, Dimmung nach § 14a EnWG, Push-Meldungen, Tagesbelege, Inbetriebnahme."
weight = 2

[extra]
meta_title = "Anleitung zum Energiemanager für den Haushalt"
group = "Start"
+++

Das Haushalts-Gateway `hemsd` stellt im Heimnetz eine Webseite mit vier Ansichten bereit: **Now** zeigt, was das Haus gerade tut, **Plan**, was als Nächstes läuft, **Day**, was ein Tag gekostet hat, und **Setup**, ob jedes Gerät funktioniert. Öffne die HTTPS-Adresse des Gateways, gib den Zugangscode vom Übergabeblatt ein und lege die Seite für den schnellen Zugriff auf dem Home-Bildschirm ab. Wann eine Wallbox den PV-Überschuss ein- oder dreiphasig nutzen kann, zeigt dir der [Simulator für PV-Überschussladen](@/solar-charging.de.md).

<figure class="screens">
  <img src="../../../screens/now-reduced.png" width="260" alt="Now: Der Netzbetreiber reduziert den Anschluss, und der Batteriespeicher versorgt das Haus" loading="lazy">
  <img src="../../../screens/plan.png" width="260" alt="Plan: die nächsten zwei Tage, günstige Zeitfenster in Grün" loading="lazy">
  <img src="../../../screens/day.png" width="260" alt="Day: der Beleg" loading="lazy">
</figure>

<picture>
  <source srcset="../../../screens/home-dark.png" media="(prefers-color-scheme: dark)">
  <img src="../../../screens/home-light.png" width="720" style="max-width:100%;height:auto" alt="Now auf einem breiten Bildschirm: Der Netzbetreiber reduziert den Anschluss, und der Batteriespeicher versorgt das Haus" loading="lazy">
</picture>

<video src="../../../media/walkthrough.mp4" controls muted playsinline preload="metadata" width="320" aria-label="Rundgang durch Now, Plan, Day und Setup an einem simulierten Wintertag"></video>

Die Screenshots und der Film zeigen die echte Seite, die einen simulierten Januartag durch den echten Wächter, Schiedsrichter und Planer darstellt. Starte ihn selbst mit `hemsd demo` ([Ohne Box ausprobieren](#try-it-without-a-box)).

## Vier Ansichten, je eine Idee {#four-views-one-idea-each}

| Ansicht | Frage | Was sie zeigt |
|---|---|---|
| **Now** | Was tut das Haus gerade? | Netzbezug oder Einspeisung, Gerätemesswerte mit dem Grund für jeden Befehl und jede aktive Netzgrenze. |
| **Plan** | Was läuft heute Nacht? | Ein Streifen über zwei Tage, die ersten Geräteläufe, die Entscheidung zwischen Einspeisen und Speichern und Kostenangaben zu den Zielen. Nach einer fehlgeschlagenen Aktualisierung datiert die Seite den Plan, den sie behalten hat. |
| **Day** | Was hat es gekostet? | Ein Beleg und die Monatshistorie: Energie, Netzgrenzen, Tarife und ob der Tag für einen Rechnungsvergleich infrage kommt. |
| **Setup** | Funktioniert alles? | Gerätezustand, Kopplung mit der Steuerbox, Geräteerkennung, Benachrichtigungen und das Übergabeblatt. Die Betreiberdetails zeigen die Fingerabdrücke der Zertifikate. |

## Jedes Watt sagt, warum {#every-watt-says-why}

Wähle auf **Now** ein Gerät, um seinen Messwert und den Grund für seinen aktuellen Befehl zu sehen: eine Netzgrenze, eine Vorgabe des Haushalts, ein externer Energiemanager, der aktive Plan oder die lokale Rückfallebene. Eine angeforderte Obergrenze und die gemessene Leistung können eine Weile auseinanderliegen, während das Gerät reagiert.

## Ein Ziel, beantwortet, bevor du losfährst {#a-goal-answered-before-you-leave}

*Auto um 07:00 auf 80 %* und *Warmwasser um 18:00 auf 50 °C* sind Ziele, keine Boost-Tasten. Die Seite beantwortet jedes sofort aus dem Gerätemodell des Planers:

| Urteil | Bedeutung |
|---|---|
| **feasible** | Die Energie passt bequem in die verbleibenden Stunden. |
| **tight** | Es passt nur, wenn nichts anderes den Anschluss braucht. Eine Netzreduzierung nach § 14a oder eine Phasenumschaltung würde es verfehlen lassen. |
| **impossible** | Nicht bis dahin. Die Seite nennt den Ladestand oder die Temperatur, die erreichbar ist, statt stillschweigend weniger einzuplanen. |

Während du ein gespeichertes Ziel mit derselben Frist anpasst, zeigt der Schieberegler ungefähre Kosten, wenn der aktuelle Plan dieses Gerät bepreist. Wenn du den Schieberegler loslässt, löst das Gateway den Plan, dem es folgt, mit dem geänderten Ziel neu und bildet die Differenz: *feasible — 42 ct mehr als jetzt*. Die Differenz umfasst Energie, Speicherverschleiß und das, was das Ziel aus den Speichern borgt; der Preis ist also der des Plans selbst, auf den Cent genau.

### Ein Ziel bestätigen {#confirming-a-goal}

Nichts ändert sich, bevor du **Set** drückst. Plan zeigt das gespeicherte Ziel weiter an, während du bearbeitest. Die Bestätigung nennt das vorgeschlagene Ziel und die Frist; ändert sich die Kostenangabe während der Bestätigung, prüfe die Differenz und bestätige erneut. **Discard draft** kehrt zum gespeicherten Ziel zurück. Nach einem unterbrochenen Speichern liest die Seite das gespeicherte Ziel zurück, bevor sie einen weiteren Schreibvorgang anbietet. Auf einem Gateway ohne nutzbaren Plan kannst du ein Ziel trotzdem ausdrücklich setzen; seine Kosten sind dann als nicht verfügbar markiert.

Das Speichern eines Ziels löst einen neuen Plan aus. Sobald dieser Plan fertig ist, hat der Fahrplan des Haushalts Vorrang vor widersprechenden Anweisungen eines verbundenen Energiemanagers. Netz- und Gerätegrenzen gelten weiterhin.

### Preisgrenze und sofortiges Laden {#price-cap-and-immediate-charging}

Für das Auto kannst du optional eine Preisgrenze in ganzen ct/kWh eingeben. Nur Viertelstunden mit einem bestätigten Bruttobezugspreis auf oder unter der Grenze zählen für das Abfahrtsziel, und das Laden aus lokalem Überschuss pausiert in teureren oder unbepreisten Viertelstunden. Leere das Feld und bestätige, um die Grenze zu entfernen.

Um früher zu laden, öffne **Preview charging now** bei einem gespeicherten Ziel für das Auto. Das Gateway vergleicht das frühestmögliche Laden mit der geplanten Abfahrt; bestätige die angezeigte Differenz, um zu starten. Das Laden kehrt zum Plan zurück, wenn Ziel oder Frist erreicht sind, das Auto abgesteckt wird, die Fahrzeugdaten veralten oder der bestätigte Tarif es nicht mehr zulässt. **End immediate charging** kehrt sofort zum Plan zurück.

### Uhrzeiten und wartende Geräte {#times-and-waiting-devices}

Zielzeiten sind Uhrzeiten an der Wand: In der Nacht, in der die Uhren vorgestellt werden, ist 07:00 immer noch 07:00. Ziele überstehen einen Neustart. Ein Gerät, das wartet, sagt, bis wann und zu welchem Preis: *Waiting until 21:00 — 31 ct then.*

## Wenn der Netzbetreiber den Anschluss reduziert {#when-the-network-operator-reduces-the-connection}

Nach § 14a EnWG darf der Netzbetreiber vorübergehend begrenzen, wie viel Leistung steuerbare Geräte (Wallbox, Wärmepumpe, Laden des Batteriespeichers) aus dem Netz beziehen, und sendet diese Grenze über die Steuerbox. [Hintergrund](@/docs/background.de.md#ss-14a-enwg-the-network-operator-may-turn-devices-down).

Während einer Netzreduzierung zeigt **Now** die Netzgrenze und wie das Gateway sie aufteilt: ein Balken je Gerät, nach Bedarf, zum Beispiel *Auto 6,2 kW · Wärmepumpe 4,3 kW*. Die Grenze gilt für den Netzbezug, Leistung vom Dach und aus dem Speicher kommt also obendrauf. Ein Gerät, das nur misst, erhält keinen Anteil.

Sendet die Steuerbox keine Heartbeats mehr und greift die gespeicherte Failsafe-Grenze, zeigt die Seite *failsafe*. **Setup** zeigt, wann der letzte Heartbeat akzeptiert wurde.

## Die Box meldet sich zuerst {#the-box-speaks-first}

Aktiviere in **Setup** Benachrichtigungen für die Ereignisse, die du willst, und erteile die Berechtigung in einem Browser, der Web Push unterstützt. Auf dem iPhone fügst du das Gateway vorher zum Home-Bildschirm hinzu.

| Anlass | Gesendet | Ein Tippen öffnet |
|---|---|---|
| Der Netzbetreiber reduziert den Anschluss | wenn sie beginnt und wenn sie endet | Now |
| Ein Ziel ist gefährdet | wenn sein Urteil zu *tight* oder *impossible* wechselt | Plan |
| Ein Gerät folgt nicht mehr | nach zehn Minuten, einmal | Now |
| Failsafe | wenn die Steuerbox verstummt | Setup, dessen Vertrauenszeilen sagen, was die Steuerbox zuletzt getan hat |

Jeder Anlass hat einen eigenen Schalter, dazu optionale Ruhezeiten von 22:00 bis 07:00; eine Meldung, die wegen der Ruhezeiten zurückgehalten wurde, wird nur gesendet, wenn sie an deren Ende noch zutrifft. Eine Benachrichtigung enthält den Satz, den die Seite zeigen würde, und keinen Messwert. Sie ist für den einen Browser verschlüsselt, der sich angemeldet hat, vom Gateway signiert und wird nur an die Push-Dienste der Browserhersteller gesendet. Nichts wird zwischengespeichert: Ein Gateway ohne Internet sendet nichts, denn eine Netzreduzierung, die vor einer Stunde endete, ist keine Neuigkeit. Die Zustellung hängt von einem funktionierenden Push-Abonnement und einem erreichbaren Push-Dienst ab.

### Ereignisse für andere Systeme {#events-for-other-systems}

Home Assistant, Node-RED oder das System eines Installateurs empfängt dieselben Ereignisse mit ihren Zahlen. Füge in **Setup** die URL des Empfängers hinzu, wähle *reductions and failsafe* oder *everything* und kopiere das Geheimnis, das nur einmal angezeigt wird. Jedes Ereignis ist ein signiertes CloudEvent. [Ausgehende Ereignisse](@/docs/api.de.md#events-out) enthält die Payloads und eine Home-Assistant-Automatisierung.

## Eine Anzeige für die Wand {#a-display-for-the-wall}

`#glance` ist die Ansicht **Now** für ein Tablet in einem Ständer: die Zahl quer durch den Raum lesbar, der Satz, die günstigen Stunden und das Auto. Sie hat keine Bedienelemente, hält den Bildschirm wach, wird nachts dunkel und zeigt während einer Netzreduzierung die Farbe des Netzbetreibers am Rand. Ein Tippen führt zurück zur vollständigen Seite.

<figure class="screens wide">
  <img src="../../../screens/glance-reduced.png" width="560" alt="Die Wandanzeige während einer Netzreduzierung durch den Netzbetreiber" loading="lazy">
  <img src="../../../screens/glance-night.png" width="560" alt="Die Wandanzeige in der Nacht" loading="lazy">
</figure>

## Der Monat {#the-month}

Das Gateway behält seine letzten 90 abgeschlossenen Tage. Unter dem Beleg zeigt der Monat einen Balken je Tag: rot und nach unten, wo ein Tag Geld verloren hat, eine Lücke, wo das Gateway aus war, und eine Summe, die auf den Cent die Summe der Belege ist. Tippe auf einen Tag für seinen Beleg oder lade die Tage als CSV herunter.

- Ein abgeschlossener Beleg behält die Zahlen, die er am Ende des Tages hatte.
- Ein vollständig gemessener Tag mit bekannten Preisen zeigt die Bezugskosten abzüglich der Einspeiseerlöse plus seinen Anteil an den jährlichen Fixkosten.
- Eine Teilrechnung nennt, wie viele Viertelstunden sowohl einen Messwert als auch einen Preis hatten.
- Day und Plan zeigen, wie weit das Prognoselernen ist, bis zu 14 bewertete Tage. Ein bewerteter Beleg zeigt, wie oft PV-Erzeugung und Haushaltslast innerhalb des Prognosebereichs lagen.

### Rechnungsvergleich bei gleicher Leistung {#equal-service-bill-comparison}

Der Monat meldet, für wie viele erfasste Zählertage ein Vergleich bei gleicher Leistung vorliegt: die Netzkosten des gemessenen Tages gegen eine Nachrechnung mit demselben Haushaltsbedarf und derselben Sonneneinstrahlung. Wähle einen Tag, um seine Differenz zu sehen, einschließlich null, oder die erste Beobachtung, die den Vergleich verhindert hat.

Ein Tag kommt infrage an einem Standort mit fester Last, optional mit einem steuerbaren PV-Wechselrichter, der seine verfügbare Leistung meldet. Ein stationärer Batteriespeicher kommt infrage, wenn beide modellierten AC-Flüsse bei jedem Messwert dem gemessenen Speicherfluss und dem Plan entsprechen. Ein Ladepunkt kommt infrage, wenn er durchgehend ein abgestecktes Auto und null Leistung meldet. Beide Zweige nutzen dasselbe Wechselrichtermodell.

Nur Differenzen, die größer sind als der gemessene Fehler der Nachrechnung, zählen zur Vergleichssumme; graue Balken liegen innerhalb dieses Fehlers, rote Balken zeigen Verluste. Eine separate Speichermarge zeigt das Laden aus dem Netz und den dadurch nach Speicherverlusten verdrängten Netzbezug, für Zyklen, die zu ihrem gemessenen Anfangsladezustand zurückkehren. Sie wird nie zur Vergleichssumme addiert.

<figure class="screens">
  <img src="../../../screens/month.png" width="260" alt="Stromkosten im Januar für drei vollständig bepreiste Tage, gleiche Leistung an null Tagen bestätigt" loading="lazy">
  <img src="../../../screens/goals.png" width="260" alt="Plan: Ziele für das Auto und das Warmwasser" loading="lazy">
  <img src="../../../screens/record.png" width="260" alt="Der Abschlusscode für das Auftragssystem eines Installateurs, an eine Auftragsnummer gebunden" loading="lazy">
</figure>

## Eine Viertelstunde untersuchen {#inspect-a-quarter-hour}

Öffne auf einem Gateway mit konfiguriertem `[series]` **Day → Grid connection**. Wähle ein Datum und eine Viertelstunde in Berliner Zeit, um eine kurze Spitze, eine gemessene Null oder ein Intervall ohne Messwerte zu untersuchen. In der Nacht der Zeitumstellung im Herbst unterscheidet der UTC-Offset die beiden Vorkommen derselben lokalen Uhrzeit.

Mittelwert und Spanne beschreiben die empfangenen Messwerte. Eine einzelne Beobachtung kann eine Spitze belegen, aber nicht, wie lange sie dauerte. Der JSON-Download umfasst bis zu 1.095 Tage (drei Jahre) an Viertelstunden-Zusammenfassungen; die neueste Viertelstunde kann noch laufen. `complete` bedeutet, dass jeder angeforderte Punkt abgerufen wurde; eine unvollständige Datei listet die fehlgeschlagenen Punkte auf und behält die erfolgreichen Abrufe. [Lokale Leistungshistorie](@/docs/api.de.md#local-power-history).

## Ein laufendes Gateway prüfen {#check-a-running-gateway}

**Setup** listet Geräte, die Aufmerksamkeit brauchen, einschließlich des Anschlusszählers. Im Terminal des Gateways liest `hemsd doctor --config house.toml` dieselben Geräteprüfungen und testet die Kopplung, die Uhr des Gateways und die Verbindung. Gib die Haushalts-Zugangsdaten über `HEMS_TOKEN` oder `[api].token` an und ergänze `--ca-cert hems.pem` für das selbstsignierte HTTPS-Zertifikat des Gateways.

**Meter history** erscheint in Setup, wenn eine ältere Viertelstunde nach einer verspäteten Beobachtung auf ihre Neuberechnung wartet; prüfe nach der automatischen Wartung erneut. Ist der Historienleser ausgelastet, zeigt er eine eigene Meldung zum erneuten Versuch. Schlägt die Untersuchung fehl, prüfe das Log des Gateways. Neuere Viertelstunden können aus Live-Beobachtungen stammen, ältere aus dem Speicher; das ist so vorgesehen.

## Ein neues Gateway in Betrieb nehmen {#commission-a-new-gateway}

1. Führe `hemsd run --config house.toml` aus und öffne die ausgegebene HTTPS-Adresse.
2. Gib den Gateway-Code, den Nennstrom der dreiphasigen Sicherung, die Adresse des Anschlusszählers (oder des Wechselrichters, zu dem er gehört) und den festen Tarif aus dem Liefervertrag ein. Das Gateway findet Modbus-Port und -Unit selbst.
3. Füge optional einen Support-Kontakt für Gerätefehler hinzu.
4. Wähle optional **Observe solar PV** oder **Observe battery** und gib die Inbetriebnahmedaten und Typenschildwerte ein. Ein Hybridwechselrichter kann gleichzeitig Zähler, PV-Anlage und Batteriespeicher sein: Lass die zweite Adresse leer. Diese Optionen laufen im [Schattenmodus](#observe-a-household) und erfordern eine unabhängige Standortsteuerung. Ein Batteriespeicher muss seinen Ladezustand melden. Ein verifizierter Wechselrichter mit Wirkleistungsbegrenzung kann am Rechnungsvergleich teilnehmen, wenn er auch die erforderliche Telemetrie liefert.
5. Vergleiche, was Setup für jedes Gerät als Messwert zeigt, mit der Anzeige des Geräts selbst, und beantworte, was ein Gerät nicht selbst sagen kann, etwa wo sein Zähler sitzt.

Setup bestätigt die Installation, sobald der Zähler und jedes ausgewählte Gerät einen Messwert liefern.

### Geräte erkennen {#discover-devices}

Setup listet SHIP-Knoten (EEBUS-Geräte), die sich im Netzwerk ankündigen, sowie SunSpec- oder [profilierte](@/docs/devices.de.md#read-a-hybrid-inverter-through-a-profile) Modbus-Geräte an Adressen, die der Installateur eingibt. Jedes ist als konfiguriert, gefunden oder konfiguriert und nicht antwortend markiert. Gib Modbus-Unit und -Port an, wenn ein Gateway mehrere Geräte vertritt; andernfalls lass sie leer.

Für einen unterstützten Wechselrichter mit Sofortsteuerung öffne **Review PV inverter**. Prüfe Adresse, Unit und den vorgeschlagenen Treiberblock gegen das Typenschild des Wechselrichters; Setup validiert den Block gegen die AC-Nennleistung des Standorts. Schließe die Prüfung, um zur Geräteerkennung zurückzukehren, oder wähle **Apply and restart gateway**, um ihn zu aktivieren. Setup zeigt das Ergebnis nach der Wiederverbindung. Ein geänderter oder nicht erreichbarer Wechselrichter, ein Startfehler oder ein fehlender erster PV-Messwert stellt die vorherige Konfiguration wieder her. Nutze einen persistenten Speicher, damit Zugangscode und Gateway-Identität den Neustart überstehen. Eine schreibgeschützte Installation kann die genaue Änderung trotzdem prüfen.

## Das Übergabeblatt {#the-handover-sheet}

Das Übergabeblatt ist eine A4-Seite, die aus **Setup** gedruckt wird. Es enthält:

- den SKI (die EEBUS-Identität, mit der sich die Steuerbox koppelt) und den Fingerabdruck des Zertifikats, als Text und als QR-Code;
- jedes steuerbare Gerät mit seiner Gruppe nach § 14a, seiner Leistung und der Mindestleistung, die ihm während einer Netzreduzierung zusteht;
- einen QR-Code, der ein Telefon anmeldet.

Das Blatt ist ein Schlüssel und sagt das auch. **Issue a new access code** in Setup macht ein verlorenes Blatt wertlos.

### Abschlusscode für den Auftrag des Installateurs {#completion-code-for-the-installer-s-order}

Wer die Installation beauftragt hat, erhält einen **Abschlusscode** in einer separaten Ansicht, sodass er nie neben dem Anmeldecode des Haushalts erscheint. Das Gateway signiert mit dem Schlüssel, mit dem der Netzbetreiber gekoppelt hat, welche Steuerbox gekoppelt ist und welche Geräte eingerichtet sind, gebunden an die Auftragsnummer. Ein Auftragssystem kann die Ansicht mit eingetragener Nummer öffnen, `https://<box>/#record=<order number>`, sodass niemand sie an der Wand eintippt. Der Datensatz wird als Datei heruntergeladen, mit einem QR-Code als Abkürzung. Jeder, der den SKI des Gateways kennt, kann [ihn verifizieren](@/docs/api.de.md#a-commissioning-record-a-field-service-tool-can-verify).

## Einen Haushalt beobachten {#observe-a-household}

Im Schattenmodus läuft das Gateway neben einer bestehenden Steuerung, ohne etwas zu steuern. Nutze ihn für eine Installation nur mit Zähler oder bevor du die Steuerung von einem anderen System übernimmst.

Kläre zuerst, welche unabhängige Steuerung die Netzgrenzen des Standorts durchsetzt, und trage ihren Namen ganz oben in die Gateway-Konfiguration ein, vor jeder TOML-Tabelle:

```toml
mode = "shadow"
external_limit_controller = "Site PLC A"
```

Konfiguriere den Anschlusszähler. Der Schattenmodus akzeptiert SunSpec-, Registermap- und EEBUS-Telemetrie von E-Autos und erfordert, dass SHIP-Listener und S2-Steuerung deaktiviert sind. Führe vor dem Start `hemsd run --check --config <file>` aus. Die Seite zeigt dann **Observing**, Plan zeigt eine Vorschau der Entscheidungen, die das Gateway treffen würde, und jeder Beleg zählt seine beobachteten Viertelstunden.

Um die Steuerung zu übergeben, autorisiere die Übergabe in **Setup**. Der Installateur hat dann eine Stunde Zeit, die Freigabe der unabhängigen Steuerung abzustimmen, die Netzgrenzen-Eingänge des Gateways in Betrieb zu nehmen, `external_limit_controller` zu entfernen und im verwalteten Modus mit demselben Standort und Speicher neu zu starten. Solange das Gateway beobachtet, kannst du die Autorisierung in Setup widerrufen. Setup nennt fehlende Zählerwerte oder fehlende Nachweise über die Ansteuerung von Aktoren. Die Übergabe ist für einen gemessenen Standort mit fester Last verfügbar, optional mit einem bestätigten Wechselrichter mit SunSpec-Modell 123 (Sofortsteuerung).

## Leistung eines Matter-Geräts {#matter-appliance-power}

Das Gateway kann die Leistung eines Matter-Geräts, etwa einer Waschmaschine, über einen lokalen Matter Server lesen. Der Messwert dient der Diagnose und hat keine Steuerungsbefugnis.

Baue mit `cargo build -p hemsd --features matter`. Kopple das Gerät in deinem lokalen Matter Server, wähle einen Endpunkt, der Electrical Power Measurement bereitstellt, und füge diesen Abschnitt zur Haushaltskonfiguration hinzu:

```toml
[matter]
name = "Washing machine"
fabric = "beef" # komprimierte Fabric-ID in Hex
node = "a"      # Node-ID in Hex (dezimal 10)
endpoint = 2    # Endpunkt-ID dezimal
port = 5580
```

Node und Endpunkt entnimmst du dem Inventar des Controllers. Öffne im Dashboard des Matter Servers die Serverdetails und kopiere **Compressed FabricId**, dann wandle diese Dezimalzahl in Hex um: `python3 -c 'print(format(48879, "x"))'` gibt `beef` aus. Halte den Commissioner und seinen Fabric-Speicher auf dem Host des Gateways. Das Gateway verbindet sich über IPv4-Loopback mit der WebSocket-API des Servers und erfordert einen Server, dessen unterstützter Bereich das API-Schema 11 enthält.

Prüfe die Konfiguration offline mit `hemsd run --check --config PATH` und lies das Gerät dann einmal aus:

```sh
hemsd matter-read --config PATH
```

Bei Erfolg wird eine JSON-Beobachtung ausgegeben. Ein numerischer Wert für `watts` ist ein Messwert; `null` mit dem Zustand `unknown` bedeutet, dass das Gerät ohne Wert geantwortet hat. Ein fehlgeschlagener Lesevorgang endet mit einem Exit-Code ungleich null und schreibt eine Diagnose nach stderr; prüfe die Adresse des Commissioners, die Compressed Fabric ID, Node und Endpunkt, die sie nennt. Jeder Versuch hat eine Frist von acht Sekunden. Um Verlust und Wiederherstellung ohne Gerät durchzuspielen, führe `just matter-recovery` im Wurzelverzeichnis des Workspace aus.

Starte das Gateway mit `hemsd run --config PATH` und öffne **Setup → Matter appliance**. Das Gateway fragt alle 15 Sekunden die Wirkleistung ab.

| Angezeigt | Bedeutung |
|---|---|
| ein Wert | Das Gerät hat ihn gemeldet. Null bedeutet, es hat null gemeldet; negative Watt bedeuten Erzeugung. |
| unknown | Das Gerät hat null zurückgegeben. |
| stale | Das Gerät ist nicht verfügbar, oder der Browser hat den Kontakt zum Gateway verloren. Der letzte erfolgreiche Messwert bleibt sichtbar. |

Der Zeitstempel gibt an, wann das Gateway den Messwert empfangen hat.

## Anmeldung und das Netzwerk, in dem es läuft {#signing-in-and-the-network-it-runs-on}

- **Standardmäßig HTTPS im Heimnetz.** Das Gateway stellt beim ersten Start sein eigenes Zertifikat aus und behält es, sodass der Fingerabdruck in der Ansicht Setup und auf dem Übergabeblatt nach einem Neustart gleich bleibt. Einfaches HTTP auf einer Netzwerkadresse wird abgelehnt, es sei denn, `[api] insecure_lan = true` ist gesetzt, für ein Gateway hinter einem Proxy, der TLS terminiert.
- **Eine Anmeldung.** Der Zugangscode wird einmal gegen ein Cookie getauscht, das kein Skript auf der Seite lesen kann (`HttpOnly`, `SameSite=Strict`). Ein Link mit dem Code im Fragment meldet per Scan an, danach wird der Code aus der Adressleiste gelöscht.
- **Nichts wird von anderswo geladen.** Die Seite lädt keine Schriften, Skripte oder Bilder aus dem Internet, sie funktioniert also auch, wenn die Internetverbindung ausgefallen ist, und gerade dann will ein Haushalt am meisten wissen, was sein Gateway tut.
- **Die Zugangsdaten eines Energiemanagers öffnen sie nicht.** Ein externer Manager darf Geräte steuern; die Historie des Haushalts darf er nicht lesen.

## Ohne Box ausprobieren {#try-it-without-a-box}

```console
$ cargo run -p hemsd -- demo                  # http://127.0.0.1:8080
$ cargo run -p hemsd -- demo --day summer     # oder deadline, shared, offline, autumn, capped
$ cargo run -p hemsd -- demo --days 30        # mit einem Monat an Tagen davor
```

`demo` simuliert einen Referenztag Minute für Minute und stellt die Seite dazu bereit, mit einem Schieberegler durch den Tag. Es lauscht nur auf diesem Rechner und verlangt keine Zugangsdaten, weil es keine Haushaltsdaten enthält und kein Gerät steuert. `--days` fügt bis zu 90 frühere Tage hinzu.
