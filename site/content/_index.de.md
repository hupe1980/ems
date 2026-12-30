+++
title = "ems"
template = "index.html"
description = "Open-Source-Energiemanagement für Haushalte, Gebäude und Industrie in Deutschland. Hält § 14a EnWG ein, plant E-Auto-Laden und Speicher und läuft lokal."

[extra]
status = "<strong>Experimentell</strong> · vor 1.0 · Schnittstellen können sich zwischen Releases ändern"
headline = "Energiemanagement für das <em>deutsche Stromnetz.</em>"
lead = "Ein Open-Source-Energiemanager, der Auto, Batteriespeicher und Warmwasser zur richtigen Stunde lädt und die Grenzen nach § 14a EnWG und § 9 EEG einhält. Für Haushalte, Gebäude und Industrie, lokal betrieben."
cta_primary = "Erste Schritte"
cta_secondary = "Simulatoren ausprobieren"
figure_alt = "Um 17:30 versorgt der Speicher das Haus während einer Netzreduzierung. Der Netzbezug zeigt 0,0 kW."
figure_caption = "Wandanzeige im Haushalt während einer simulierten Netzreduzierung"
figure_label = "Die Anzeige des Haushalts-Gateways ansehen"

proof_label = "Bei jedem Build geprüft"
proof_rules = "Regeln mit Zitat ihrer Primärquelle"
proof_tests = "Tests im Workspace"
proof_crates = "Domänen-Crates ohne I/O, Uhr und unsafe-Code"
proof_horizon = "Stunden Planung im Voraus, in Viertelstunden"

authority_title = "Wer entscheidet, in welcher Reihenfolge"
authority_lead = "Drei Schichten teilen sich die Steuerung, und ihre Rangfolge steht fest. Kein Plan, keine Prognose, kein Cloud-Dienst und kein KI-Modell kann erweitern, was der Wächter erlaubt."
authority_note = "Keine KI im Steuerpfad. Ein Modell darf lesen, erklären und vorschlagen; Fahrpläne und Sollwerte rechnet das Gateway deterministisch, und es arbeitet weiter, wenn das Internet weg ist."
authority_link = "So funktioniert die Edge-Architektur"

simulators_title = "Im Browser ausprobieren"
simulators_lead = "Beide Simulatoren rechnen mit dem Modell des Gateways selbst, kompiliert nach WebAssembly."

systems_title = "Das passende Edge-System"
fleet_label = "Oberflächen der Flotte"

protocols_title = "Spricht die Protokolle des deutschen Markts"
protocols_lead = "Die Geräteprofile lesen nur und stützen sich auf die Dokumente der Hersteller. EEBUS ist gegen simulierte Gegenstellen, evcc und jEEBus getestet, aber nicht zertifiziert."
protocols_link = "Geräte und Treiber"
protocols_test = "Jedes HEMS mit emstest testen"

faq_title = "Fragen und Antworten"
faq_link = "Die deutschen Netzregeln erklärt"

cta_title = "Einen Haushalt auf dem Laptop betreiben"
cta_text = "Ein Befehl startet das Haushalts-Gateway mit simulierten Geräten. Öffne 127.0.0.1:8080 und vergleiche zwei Abfahrtsziele."
cta_command = "cargo run -p hemsd -- demo"
cta_docs = "Zur Dokumentation"

[[extra.authority]]
name = "Wächter"
when = "in jedem Regeltakt"
text = "Hält die harten Grenzen: Reduzierungen nach § 14a EnWG, Einspeisegrenzen nach § 9 EEG, Sicherungen und den Arbeitsbereich jedes Geräts."

[[extra.authority]]
name = "Schiedsrichter"
when = "etwa einmal pro Sekunde"
text = "Verteilt die Leistung, die der Wächter erlaubt, auf Wallbox, Wärmepumpe, Speicher und Warmwasser."

[[extra.authority]]
name = "Planer"
when = "wenn sich Preise, Prognosen oder Ziele ändern"
text = "Setzt Energieziele je Viertelstunde für die nächsten 48 Stunden, nach Preisen, Solarprognose und Zielen des Haushalts wie einer Abfahrtszeit."

[[extra.systems]]
name = "Haushalt"
tag = "HEMS"
text = "E-Auto-Laden, Warmwasser und Speicher nach den Zielen des Haushalts, Preisen und Netzgrenzen planen. Für jede Viertelstunde am Zähler prüfen, was der Plan geliefert hat."
links = [
  { label = "Zur Anleitung für Haushalte", path = "@/docs/household.md", anchor = "" },
  { label = "Einen Wintertag am Zähler lesen", path = "@/docs/simulation.md", anchor = "read-a-winter-day-with-storage" },
]

[[extra.systems]]
name = "Gebäude"
tag = "BEMS"
text = "Eine § 14a-Grenze zwischen Wärmepumpe und sechs Wallboxen der Mietparteien über OCPP teilen, Ladestationen mit dem Abgangszähler vergleichen oder verfolgen, wie gemeinsam genutzter Solarstrom auf Mieter verteilt wird."
links = [
  { label = "Ein Mietshaus steuern", path = "@/docs/simulation.md", anchor = "control-a-rented-building" },
  { label = "Eine Übergabe im Gebäude nachspielen", path = "@/docs/simulation.md", anchor = "replay-a-building-handover" },
  { label = "Die Mieteraufteilung ansehen", path = "@/docs/simulation.md", anchor = "compare-community-allocations" },
]

[[extra.systems]]
name = "Industrie"
tag = "CEMS"
text = "Einen OPC-UA-Bezugszähler in Betrieb nehmen, Viertelstundenwerte abgleichen oder Startzeiten eines Speichers mit einer gemessenen Lastspitze vergleichen."
links = [
  { label = "Einen OPC-UA-Zähler in Betrieb nehmen", path = "@/docs/devices.md", anchor = "commission-an-industrial-opc-ua-meter" },
  { label = "Eine Schicht gegen ihren Zähler prüfen", path = "@/docs/simulation.md", anchor = "check-a-shift-against-its-meter" },
]

[[extra.fleet]]
label = "Betreiberpult"
path = "@/docs/services.md"
anchor = "fleet-administration-and-monitoring"

[[extra.fleet]]
label = "Zählerhistorie"
path = "@/docs/services.md"
anchor = "investigate-meter-history"

[[extra.fleet]]
label = "Haushaltsportal"
path = "@/docs/services.md"
anchor = "household-departure-receipt"

[[extra.protocols]]
name = "EEBUS LPC / LPP"
text = "§-14a-Grenzen von der Steuerbox"

[[extra.protocols]]
name = "SunSpec Modbus"
text = "Wechselrichter, Speicher und Zähler über TCP oder RS-485"

[[extra.protocols]]
name = "S2"
text = "Flexibilität für externe Energiemanager"

[[extra.protocols]]
name = "OCPP"
text = "Grenzen für Ladestationen im Gebäude"

[[extra.protocols]]
name = "M-Bus"
text = "Kabelgebundene Wärmezähler"

[[extra.protocols]]
name = "OPC UA"
text = "Bezugszähler in der Industrie"

[[extra.faq]]
q = "Was ist ems?"
a = "ems ist Open-Source-Software für Energiemanagement in Deutschland. Ein Gateway im Haus plant E-Auto-Laden, Batteriespeicher, Wärmepumpe und Warmwasser nach Preisen, Solarertrag und Netzgrenzen. Dienste für Gebäude und Industrie decken Ladegrenzen und Lastspitzen ab. ems ist experimentell, in Rust geschrieben und frei unter MIT oder Apache-2.0."

[[extra.faq]]
q = "Was ist § 14a EnWG, und was macht ems damit?"
a = "§ 14a EnWG erlaubt dem Netzbetreiber, den Netzbezug steuerbarer Verbrauchseinrichtungen über 4,2 kW zu begrenzen, etwa einer Wallbox, Wärmepumpe oder eines Speichers, und senkt dafür das Netzentgelt. Der übrige Haushaltsverbrauch wird nicht begrenzt. ems verteilt die erlaubte Leistung auf diese Geräte, rechnet gemessenen Solarstrom hinzu und protokolliert jede Reduzierung."

[[extra.faq]]
q = "Welche Wechselrichter und Geräte lassen sich anschließen?"
a = "Das Haushalts-Gateway liest SunSpec-Wechselrichter und -Zähler über Modbus TCP oder RS-485, Hybridwechselrichter KOSTAL PLENTICORE und Sungrow SH über Geräteprofile sowie kabelgebundene M-Bus-Wärmezähler. Es verbindet sich mit EEBUS-Geräten und S2-Energiemanagern. Die Profile lesen nur und stützen sich auf die Dokumente der Hersteller. Der Industriedienst liest OPC-UA-Bezugsregister. Die Gebäude-Demo nutzt simulierte Anlagen. Die EEBUS-Interoperabilität ist gegen simulierte Gegenstellen, evcc und jEEBus getestet, aber nicht zertifiziert."

[[extra.faq]]
q = "Wie nutzt das Haushalts-Gateway eine Steuerbox?"
a = "Die Steuerbox überträgt die Grenze des Netzbetreibers über EEBUS. Das Haushalts-Gateway setzt sie über alle steuerbaren Geräte durch und bewahrt zwei Jahre einen Nachweis auf: wann die Grenze kam, wie niedrig sie war und was die Geräte in jeder Minute bezogen haben."

[[extra.faq]]
q = "Was passiert, wenn die Steuerbox verstummt?"
a = "Nach zwei Minuten ohne Heartbeat begrenzt das Haushalts-Gateway die steuerbaren Geräte auf einen gespeicherten Failsafe-Wert. Es hält ihn, bis die Steuerbox zurück ist und ihre Grenze sendet, oder bis die Failsafe-Dauer von 2 bis 24 Stunden abgelaufen ist."

[[extra.faq]]
q = "Wie teste ich einen Energiemanager mit ems?"
a = "Installiere emstest mit pip install emstest. Es simuliert einen Haushalt (PV-Wechselrichter, Speicher und Netzzähler über SunSpec Modbus TCP) und eine § 14a-Steuerbox, die Grenzen über EEBUS LPC sendet. Mit pytest prüfst du dann, was ein HEMS damit macht, ob das Gateway von ems oder ein anderes."

[[extra.faq]]
q = "Wie geht evcc mit einer § 14a-Grenze um?"
a = "evcc 0.321.0 bestätigt eine § 14a-Grenze, bringt seinen Ladepunkt innerhalb eines Regelzyklus darunter, übernimmt die Failsafe-Werte und fällt auf sie zurück, wenn die Box verstummt. emstest startet es in einem Container vor einem simulierten Haushalt und einer Steuerbox; die Seite zur Interoperabilität zeigt jeden Schritt."

[[extra.faq]]
q = "Wie viel Solarstrom darf ein neues Dach ab 2027 einspeisen?"
a = "Die Hälfte seiner Modulleistung. Nach § 9 EEG 2027 gilt für ein Dach unter 20 kW die Grenze von 50 %, bis der Netzbetreiber die Steuerbarkeit getestet hat; ab 20 kW bis unter 100 kW bleiben die 50 % dauerhaft. Dächer vom 25. Februar 2025 bis 2026 behalten ihre 60 %. ems wendet die Begrenzung an, die zum Inbetriebnahmedatum des Dachs gehört, und Nulleinspeisung, wo sie erklärt ist."

[[extra.faq]]
q = "Laden alle Haushalte mit demselben dynamischen Tarif gleichzeitig?"
a = "Nein. Jedes Gateway addiert zum Bezugspreis einen kleinen festen Rang je Viertelstunde, abgeleitet aus seiner eigenen Identität: standardmäßig 1 ct/kWh. So wählen Haushalte verschiedene Viertelstunden in einem günstigen Fenster, und die § 14a-Grenze wird nie gelockert."

[[extra.faq]]
q = "Arbeitet das Haushalts-Gateway auch offline?"
a = "Wächter, Schiedsrichter und Planer laufen lokal. Die Flotte liefert Preise und Wetter. Bei einem Netzwerkausfall rechnet das Gateway mit den zuletzt gespeicherten Eingaben."

[[extra.faq]]
q = "Kann ems ein Mehrfamilienhaus unter § 14a steuern?"
a = "Ja, in der Simulation. bemsd teilt eine § 14a-Grenze am Netzanschluss zwischen Wärmepumpe und den Wallboxen der Mietparteien, schickt jeder Wallbox ihre Grenze über OCPP und lässt die Priorität aus dem Mietvertrag entscheiden, wer wartet. Eine Wallbox, die ihre Grenze nicht bestätigt, zählt mit ihrer vollen Leistung, und ein Journal hält jede Grenze fest, die ein Gerät erhalten hat."

[[extra.faq]]
q = "Wie werden die Einsparungen eines Haushalts berechnet?"
a = "Der Tag zeigt die Stromrechnung und prüft, ob die Alternative dieselbe Leistung erbracht hätte. Eine verpasste Abfahrt oder Komfortvorgabe erklärt, warum ein Tag nicht zählt. Der Monat zählt Einsparungen nur, wenn der Unterschied größer ist als der Fehler der Nachrechnung."
+++
