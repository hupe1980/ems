+++
title = "Sicherheit von Gateway und Flotte"
description = "ems absichern: Steuerbox nach § 14a per SKI koppeln, Flotten-Zugangsdaten begrenzen, Webhooks signieren, TLS pinnen, Releases prüfen und Gateways löschen."
weight = 17

[extra]
group = "Integration and operations"
+++

Eine ems-Installation hat drei Identitäten zu prüfen: das Gateway, das den Browser des Haushalts bedient, die Steuerbox des Netzbetreibers und jeden externen Energiemanager, der Gerätefahrpläne anfordern darf. Jede hat ihre eigenen Zugangsdaten und ihren eigenen Weg, widerrufen zu werden. Diese Seite zeigt, wie du jede davon prüfst, wie Flottendienste den Zugriff begrenzen, wie Secrets und TLS konfiguriert werden, wie du ein Release prüfst und wie du ein Gateway löschst, bevor es den Besitzer wechselt.

## Vertrauen und Kopplung des Gateways {#gateway-trust-and-pairing}

Melde dich mit den Zugangsdaten des Haushalts bei **Setup** an. Bevor du dem HTTPS-Zertifikat des Gateways vertraust, vergleiche seinen Fingerabdruck mit dem Übergabeprotokoll des Installateurs.

Die Steuerbox erreicht das Gateway über SHIP, den EEBUS-Transport, bei dem jede Seite über den Subject Key Identifier (SKI) ihres Zertifikats identifiziert wird. Bevor du eine wartende Steuerbox freigibst, vergleiche ihren SKI mit dem, den der Messstellenbetreiber angegeben hat. Eine unbekannte Gegenstelle wartet auf Freigabe und tauscht bis dahin keine Steuerdaten aus. Eine wartende Gegenstelle hält eine freigegebene Steuerbox nie auf.

Das Gateway behält seinen SHIP-Schlüssel und die vertrauten Gegenstellen über Neustarts hinweg. Unter Unix beschränkt es sein Ledger auf das Konto, unter dem es läuft; schütze Backups genauso, denn wer den privaten Schlüssel hat, kann sich als das Gateway ausgeben. Halte Modbus-Geräte in einem abgeschotteten Netz: Lese- und Schreibzugriffe über Modbus TCP tragen keine Identität des Aufrufers. [Geräteanleitung](@/docs/devices.de.md).

Externe Energiemanager erhalten einzeln widerrufbare Bearer-Zugangsdaten, und ihre S2-Anweisungen werden dem authentifizierten Subjekt zugeordnet. Nur der Haushalt kann Gegenstellen freigeben, Ziele bearbeiten und Webhook-Abonnenten hinzufügen. Eine angemeldete Wandanzeige hält eine Haushaltssitzung; stelle sie also dort auf, wo nur berechtigte Personen sie benutzen können, und behandle den gedruckten Anmeldecode als Zugangsdaten. [Zugriff und Übergabe im Haushalt](@/docs/household.de.md).

## Zugriff auf die Flotte {#fleet-access}

Flottendienste prüfen bei jedem Aufruf drei Dinge: die Berechtigungen des Aufrufers, seinen Mandanten und den Standort. Zugangsdaten eines Standorts lesen und schreiben dessen eigene Aufzeichnungen. Betreiber-Zugangsdaten sehen Nachweise innerhalb des zugewiesenen Mandanten ein. Der detaillierte Export und die Löschung des Haushalts sind eigene Berechtigungen, die eine Freigabe für Aufzeichnungen nie einschließt.

| Berechtigung | Erlaubt |
|---|---|
| `hems.record.read` | Lesen der § 14a-Compliance-Nachweise eines Standorts |
| `hems.record.write` | Übermitteln der Aufzeichnungen eines Standorts |
| `hems.export.read` | Den Export des Haushalts nach Art. 4 Data Act |
| `hems.fleet.read` | Flottenübersichten, die Standortliste und Hinweise im eigenen Umfang |
| `hems.erasure.write` | Löschen der Aufzeichnungen eines Haushalts (Art. 17 DSGVO) |

Health-Probes und Metriken sind nur für das Netz des Deployments gedacht; beschränke sie an der Netzgrenze oder verlege sie auf den Listener `[service].operations`. HTTP-Metriken tragen die gematchten Routenmuster als Label, sodass sie sich ohne Haushalts-IDs in Labels zusammenfassen lassen. [Flottendienste](@/docs/services.de.md).

## Secrets und Transport {#secrets-and-transport}

Konfiguriere alle bereitgestellten Zugangsdaten als Referenz: `env:NAME` liest eine Umgebungsvariable, `file:/path` liest eine eingebundene Datei. Eine Referenz, die sich nicht auflösen lässt, stoppt den Dienst beim Start. Dieses Beispiel verweist `obsd` auf einen Schlüssel, den sein Deployment einbindet:

```toml
[webhook_secrets]
haus-1 = ["file:/run/secrets/haus-1"]
```

### Signaturschlüssel für Webhooks {#webhook-signing-keys}

Gateways signieren ihre Tagesberichte an die Flotte mit Standard Webhooks, einer HMAC-Signatur über Nachrichten-ID, Zeitstempel und Body. Erzeuge einen Signaturschlüssel pro Haushalt. In einer vertrauenswürdigen Shell erzeugt dies den Wert für das Gateway:

```sh
export EMS_OBSD_SECRET="whsec_$(openssl rand -base64 32)"
```

Hinterlege denselben Wert in der Secret-Liste dieses Standorts beim Collector. Beide Seiten verlangen `whsec_`, gefolgt von Standard-Base64, das 24–64 Zufallsbytes kodiert. Der Collector akzeptiert einen Signaturzeitstempel, der höchstens fünf Minuten von seiner eigenen Uhr abweicht.

Um einen Schlüssel zu wechseln, füge die neue Secret-Referenz zur Liste des Standorts beim Collector hinzu, starte den Collector neu und stelle dann das Gateway auf den neuen Schlüssel um. Entferne den alten Schlüssel, sobald wartende Zustellungen wieder laufen.

Eine Signatur bindet einen Tagesbericht an den sendenden Standort, die Nutzdaten und ihre Zustellzeit. Sie belegt, woher der Bericht kam, nicht, dass der Zähler richtig gemessen hat.

### TLS {#tls}

Nutze für öffentliche Datenanbieter die TLS-Wurzelzertifikate der Plattform. Eine private Flotte kann das ausgehende Vertrauen eines Dienstes mit einem gepinnten Bundle auf ihre eigene Zertifizierungsstelle beschränken; es ersetzt für diesen Client den Root-Store der Plattform:

```toml
[service.http.tls_roots]
from = "pinned"
bundle = "/etc/hems/fleet-ca.pem"
```

PostgreSQL-Verbindungen der Flotte nutzen standardmäßig TLS. Verschlüsselung im Ruhezustand, Schutz der Backups und Zugriff auf Wiederherstellungen liegen in der Verantwortung des Deployments. Lege das Löschjournal des Historians auf ein anderes Volume als die Datenbank und bewahre es mindestens so lange auf wie das älteste Backup: Beim Start löscht der Historian einen wiederhergestellten Haushalt erneut.

## Release-Prüfung {#release-verification}

Jedes Release paketiert `hemsd`, `bemsd` und `cemsd` getrennt für x86-64- und ARM64-Linux, mit einer CycloneDX-Softwarestückliste je Daemon, einer Datei `SHA256SUMS` und Attestierungen zur Build-Herkunft. Die Attestierungen sind von GitHub Actions signierte SLSA-Provenance: Sie halten fest, welcher Workflow, welcher Commit und welches Repository jedes Archiv gebaut hat. Prüfe im Verzeichnis mit einem heruntergeladenen Gateway-Archiv dessen Herkunft:

```sh
gh attestation verify hemsd-*.tar.gz --repo hupe1980/ems
```

Die Binaries werden mit `cargo auditable` gebaut, sodass `cargo audit bin hemsd` auf einem entpackten Binary dessen eingebettete Abhängigkeitsliste gegen die RustSec-Advisories prüft.

Installiere Gateway-Software und -Konfiguration über den Installer oder das Betriebssystem. Flottendienste können signierte Manifeste verteilen, aber das Gateway hat keinen automatischen Installer dafür.

## Außerbetriebnahme {#decommissioning}

Lösche den Haushalt, bevor ein Gateway den Besitzer wechselt. Stoppe das Gateway und liste dann auf, was es hält:

```sh
hemsd erase --config house.toml
```

Ohne `--yes` entfernt der Befehl nichts. Füge `--yes` hinzu, um zu löschen. Er entfernt die Aufzeichnungen, Zugangsdaten, vertrauten Gegenstellen, Ziele und Abonnements, jede Messreihe in beiden Auflösungen, das Installationsjournal und die vorherige Konfiguration, und gibt einen Beleg aus, der zählt, was er entfernt hat, und niemanden nennt. Bewahre den Beleg bei den Übergabeunterlagen auf.

- **Noch nicht an die Flotte weitergeleitete Nachweise stoppen die Löschung**, weil sie nirgendwo sonst existieren. Starte das Gateway und lass es weiterleiten. `--discard-owed-evidence` vernichtet sie stattdessen, und der Beleg sagt, wie viel.
- **Ein laufendes Gateway wird abgelehnt**, weil das Löschen unter ihm die § 14a-Sitzung des Netzbetreibers abbrechen würde.
- **Eine unterbrochene Löschung wird fortgesetzt**, wenn du den Befehl erneut ausführst.
- **Die Konfigurationsdatei bleibt.** Sie beschreibt weiterhin den Haushalt; ersetze sie also vor dem nächsten Start.

Der Befehl löscht die Daten und gibt den Platz an das Dateisystem zurück. Blöcke, die der Flash-Speicher ausgemustert hat, erreicht er nicht; nutze für einen Datenträger, der deine Kontrolle verlässt, deshalb zusätzlich das Secure Erase des Geräts.

Bereits an die Flotte weitergeleitete Aufzeichnungen unterliegen weiterhin deren eigener Aufbewahrungsrichtlinie. [Sicherheitsmaßnahmen und Restrisiken](https://github.com/hupe1980/ems/blob/main/THREAT_MODEL.md).
