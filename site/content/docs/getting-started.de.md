+++
title = "Erste Schritte"
description = "ems installieren, Demos für Haushalt, Gebäude, Energiegemeinschaft und Industrie starten, ein Haus über Modbus und EEBUS simulieren, ein HEMS-Gateway betreiben."
weight = 1

[extra]
meta_title = "Ein Open-Source-HEMS installieren und starten"
group = "Start"
+++

ems läuft aus einem Quellcode-Checkout, mit einem Cargo-Befehl pro Demo. Jede Demo nutzt synthetische Eingaben, lauscht nur auf Loopback und braucht keine Hardware. Wenn du ems ohne Installation ausprobieren willst, öffne die [Industrie-Lastspitzen-Challenge](@/peak-challenge.de.md) im Browser und wähle, wann der Batteriespeicher startet.

## Voraussetzungen {#prerequisites}

- Die Rust-Toolchain, die in `rust-toolchain.toml` festgelegt ist.
- CMake und ein C++-Compiler. Das Haushalts-Gateway `hemsd` baut für seinen Plan den Solver HiGHS.
- libclang (die C-Schnittstelle, nicht nur `libclang-cpp`). Der `highs-sys`-Build nutzt bindgen, das `libclang.so` benötigt; unter Debian/Ubuntu `libclang-dev` installieren (oder ein versioniertes Paket wie `libclang-19-dev`) und `LIBCLANG_PATH` setzen, falls bindgen die Bibliothek nicht automatisch findet.

```sh
git clone https://github.com/hupe1980/ems
cd ems
```

## Schnellstart: eine Demo starten {#quickstart-run-a-demo}

Starte eine Demo und öffne die lokale Adresse, die sie ausgibt.

| Umgebung | Befehl | Adresse | Erste Aufgabe |
|---|---|---|---|
| Haushalt | `cargo run -p hemsd -- demo` | `127.0.0.1:8080` | Öffne **Plan** und vergleiche zwei Abfahrtsziele. |
| Gebäude | `cargo run -p bemsd -- demo` | `127.0.0.1:8081` | Öffne die Übergabe und gehe Schritt für Schritt von der Anfrage bis zum Eintreffen des letzten Messwerts einer Station. |
| Mietshaus | `cargo run -p bemsd -- building` | Terminal | Lies 18:00 bis 20:00: die § 14a-Grenze, geteilt zwischen Wärmepumpe und sechs Wallboxen, und die Station, die mit ihrer Nennleistung zählt. |
| Energiegemeinschaft | `cargo run -p bemsd -- community --viewer member-a` | `127.0.0.1:8083` | Melde dich mit den ausgegebenen Zugangsdaten an und prüfe deinen Anteil an der zweiten Viertelstunde um 02:00 in der Nacht der Zeitumstellung, dem 25. Oktober 2026. |
| Industriestandort | `cargo run -p cemsd -- demo` | `127.0.0.1:8082` | Vergleiche die Entscheidung des Batteriespeichers um 02:55 mit dem Warten bis 02:57, kurz vor der Zeitumstellung im Herbst. |

Wie du einen industriellen Zählerverlauf mit abgeschlossenen Intervallen vergleichst, steht unter [Eine Schicht gegen ihren Zähler prüfen](@/docs/simulation.de.md#check-a-shift-against-its-meter).

## Einen Tag beobachten {#watch-a-day}

`cargo run -p hemsd -- simulate --day winter` gibt den Energie- und Kostenbericht für einen Referenztag im Januar aus. `cargo run -p hemsd -- demo --days 30` fügt dreißig frühere Tage hinzu, sodass der Browser einen Monat an Belegen zeigt. Die Referenztage findest du unter [Winterbericht](@/docs/simulation.de.md#winter-report).

## Ein Haus ohne Hardware {#a-house-without-hardware}

```sh
cargo run -p hemsd --features house -- house --run --at 16:58
```

Der Befehl startet einen virtuellen Wechselrichter, Zähler und Batteriespeicher, die echte Modbus-TCP-Anfragen beantworten, und eine simulierte Steuerbox (die Steuerbox des Netzbetreibers), die sich über EEBUS verbindet. Um 17:00 sendet die Steuerbox eine Netzreduzierung nach § 14a, also eine Grenze für den Netzbezug des Hauses ([Hintergrund](@/docs/background.de.md)). Das Gateway, das das Haus steuert, läuft im selben Prozess. Öffne die ausgegebene Haushalts-URL und melde dich mit dem Code aus dem Terminal an. Der Befehl schreibt die Gateway-Konfiguration nach `house.toml`. [Das Haushalts-Gateway nutzen](@/docs/household.de.md).

## Ein echtes Haus steuern {#manage-a-real-house}

Für eine neue Installation mit einem seriellen Netzzähler beginnst du mit [Einen seriellen Netzzähler in Betrieb nehmen](@/docs/devices.de.md#commission-a-serial-grid-meter).

So konfigurierst du eine Installation von Hand:

1. Kopiere `services/hemsd/hemsd.example.toml` nach `house.toml`.
2. Trage den Standort, die installierten Anlagen, die Treiberadressen und einen beschreibbaren Speicherpfad ein.
3. Gib die Dachausrichtung und die Reserve des Batteriespeichers an, denn der Plan hängt davon ab.
4. Validiere die Datei und starte dann das Gateway.

```sh
cargo run -p hemsd -- run --check --config house.toml
cargo run -p hemsd -- run --config house.toml
```

`run --check` baut den Standort und die Treiber auf und beendet sich, ohne einen Socket zu öffnen.

## Ein laufendes Gateway prüfen {#check-a-running-gateway}

Den Gerätezustand zeigt **Setup**. Im Terminal prüft `hemsd doctor --config house.toml` die Konfiguration, die Antworten der Geräte, die Kopplung mit der Steuerbox und die Uhr des Gateways. Es authentifiziert sich mit den Haushalts-Zugangsdaten aus `HEMS_TOKEN` oder `[api].token`. Für ein Gateway mit privatem HTTPS-Zertifikat ergänzt du `--ca-cert hems.pem`.

Setup und `doctor` zeigen die Zeit seit dem letzten akzeptierten Heartbeat der Steuerbox. Für das Monitoring alarmierst du auf das Prometheus-Gauge `ems_control_box_needs_attention == 1`: Es steht auf 1, solange die konfigurierte Steuerbox nicht gekoppelt ist, schweigt oder im Failsafe ist.

[Treiber](@/docs/devices.de.md) · [Anmeldung und Netzwerk](@/docs/household.de.md#signing-in-and-the-network-it-runs-on) · [Lokale API](@/docs/api.de.md)

## Die Prüfungen ausführen {#run-the-checks}

Installiere `just`, `cargo-deny`, `cargo-nextest` und eine Container-Runtime und führe dann `just ci` aus. Es prüft Formatierung, Clippy, die Reinheit der Domain-Crates, Tests, Workspace-Verträge, Paketierung, Abhängigkeiten und rustdoc. Die Datenbanktests teilen sich einen lokalen PostgreSQL-Container; setze `EMS_TEST_POSTGRES`, um stattdessen einen vorhandenen Testserver zu nutzen.

Für den Browser-Regressionslauf startest du die drei Edge-Demos auf ihren Standardports und führst dann `node xtask/media.mjs release-preview` aus, mit installiertem Node 24 und Chrome. Unter Linux setzt du `CHROME` auf die ausführbare Datei des Browsers.

[Edge-Architektur](@/docs/architecture.de.md) · [Flottendienste](@/docs/services.de.md)
