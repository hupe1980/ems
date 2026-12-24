+++
title = "German grid fundamentals"
description = "§ 14a EnWG, the Steuerbox, Modul 1 to 3, § 9 and § 51 EEG, dynamic tariffs and MiSpeL explained for a German home with solar, a battery or a heat pump."
weight = 3

[extra]
meta_title = "§ 14a EnWG, Steuerbox and dynamic tariffs explained"
group = "Start"
+++

A German home with solar, a battery, a heat pump or a wallbox is governed by a handful of rules: the network operator may dim controllable devices under § 14a EnWG in exchange for lower network charges (Modul 1 to 3), a Steuerbox delivers that limit over EEBUS, § 9 EEG caps solar export, § 51 EEG removes payment in negative-price hours, and dynamic tariffs change price every quarter hour. This page explains each in plain terms. How ems enforces them is on [German grid rules](@/docs/grid-rules.md).

## What a behind-the-meter energy manager does

A **behind-the-meter energy management system** (EMS; for a home, HEMS) coordinates devices on the customer's side of the grid meter. In a house it moves EV charging into sunny or cheap hours. In a building it shares one grid connection between chargers and heating. On an industrial site it estimates the mean import of a billing interval before the interval closes.

Power (**kW**) is a rate; energy (**kWh**) accumulates over time. A charger drawing 8 kW for 15 minutes uses 2 kWh. A momentary peak of 8 kW, on its own, says nothing about how much energy passed through the meter.

## Who is who

| Role | German term | Responsibility |
|---|---|---|
| Network operator | Verteilnetzbetreiber (VNB) | Operates the distribution network and can send grid restrictions |
| Metering point operator | Messstellenbetreiber (MSB) | Installs and operates the meter and the smart meter gateway |
| Supplier | Lieferant | Sells electricity under the site's contract |
| Regulator | Bundesnetzagentur (BNetzA) | Issues binding determinations, including the framework for controllable consumption |
| Household or site operator | Anlagenbetreiber or Anschlussnutzer, depending on the role | Provides installation details and authorizes local control |

## § 14a EnWG — the network operator may turn devices down

§ 14a EnWG lets the network operator limit the grid draw of controllable consumers on the low-voltage network (private EV chargers, heat pumps, space cooling and battery charging) when the local grid is congested. Ordinary household consumption is never limited, and the reduction never goes below a guaranteed minimum power. In return the household pays a reduced network charge. The binding details are set by the Bundesnetzagentur's determination BK6-22-300.

The gateway receives the live instruction and distributes the permitted power between devices, adding measured solar generation on top, because the limit applies to the draw from the grid. [Bundesnetzagentur overview](https://www.bundesnetzagentur.de/DE/Vportal/Energie/SteuerbareVBE/start.html) · [How the guard applies the rule](@/docs/grid-rules.md#ss-14a-enwg-which-devices-and-how-far-down)

## The Steuerbox and EEBUS — how the limit arrives

The Steuerbox is the network operator's control box at the grid connection, installed together with the smart meter. It sends the § 14a limit to the household's energy manager over EEBUS, an open protocol for energy devices. The relevant EEBUS use case is LPC (Limitation of Power Consumption).

Pairing makes the gateway and the Steuerbox recognise each other by their certificates' SKI. The Steuerbox sends regular heartbeats; if they stop, the gateway applies a stored **failsafe** limit until contact returns or the failsafe duration ends. Open **Setup** to check the last heartbeat and **Now** to see the effect of an active reduction. [The EEBUS limitation machine](@/docs/grid-rules.md#the-eebus-limitation-machine) · [Device connections](@/docs/devices.md)

## Modul 1, 2 and 3 — what the household gets in return

A household with a controllable device chooses how its network-charge reduction is paid:

| Module | Network charge arrangement |
|---|---|
| Modul 1 | An annual lump-sum reduction |
| Modul 2 | A reduced energy-based charge for eligible devices that are metered separately |
| Modul 3 | Modul 1 plus time-variable network charges in the network operator's published windows |

Which module pays best depends on how much the devices consume and when they run. The energy price in the supply contract and the network charge can change on different schedules. [Tariffs and prices](@/docs/tariffs.md)

## § 9 and § 51 EEG — the solar peak rules

**§ 9 EEG** sets technical requirements for feeding solar power into the grid. A small roof may feed in only part of its installed capacity until the network operator has tested that it can control the plant: 60 % for roofs of 25.02.2025 to 2026, 50 % for roofs from 2027. From 20 kW, a roof from 2027 keeps the 50 % for good. An operator can also declare zero feed-in. Energy used behind the meter does not cross the connection, so it does not count against the export cap.

**§ 51 EEG** governs payment during negative spot prices. The plant's commissioning date selects the version of the rule that applies, and its size and metering date decide whether that version exempts it. Record the metering installation date and the controllability test separately. [§ 9 EEG](https://www.gesetze-im-internet.de/eeg_2014/__9.html) · [Which cap applies to a roof](@/docs/grid-rules.md#which-cap-applies-to-a-roof)

## § 41a EnWG — prices that change every quarter hour

Suppliers must offer a dynamic tariff to customers with an intelligent metering system (iMSys, a smart meter with a smart meter gateway). The price can change every quarter hour, so a home can shift consumption into cheap quarter hours. The retail price combines the market price with the supplier's margin, network charges, levies and taxes, so a negative wholesale price can still produce a positive retail price. The household gateway plans with its effective contract price. [§ 41a EnWG](https://www.gesetze-im-internet.de/enwg_2005/__41a.html) · [Use a signed electricity contract](@/docs/tariffs.md#use-a-signed-electricity-contract)

## MiSpeL — which kilowatt-hour in the battery was green

A battery can charge from solar and from the grid. The Bundesnetzagentur's MiSpeL determination defines how to account for these mixed flows under the support and levy rules. It offers a measured approach (*Abgrenzungsoption*) and a simplified flat-rate one (*Pauschaloption*), each with its own eligibility, start and consent conditions. A meter reading alone establishes neither eligibility nor the amount due. [Determination and annexes](https://www.bundesnetzagentur.de/DE/Fachthemen/ElektrizitaetundGas/ErneuerbareEnergien/EEG_Aufsicht/MiSpeL/start.html) · [Settlement in the gateway and fleet](@/docs/grid-rules.md#mispel-which-kilowatt-hour-was-green)

## § 42c EnWG — sharing with the neighbours

§ 42c EnWG lets participants share renewable electricity over the public distribution network, subject to the agreements, metering requirements and geographic scope the law sets. The agreed allocation key, generation and demand determine each member's share in each quarter hour. [§ 42c EnWG](https://www.gesetze-im-internet.de/enwg_2005/__42c.html) · [Compare community allocations](@/docs/simulation.md#compare-community-allocations)

## S2 and SunSpec — talking to devices and to other managers

**S2** (EN 50491-12-2) is a protocol in which a device describes the flexibility it can offer, and an energy manager, the CEM, instructs it. An external manager or aggregator can use an authorized S2 session to request a change. **SunSpec** is a standard Modbus register map for inverters, meters and batteries; the gateway reads measurements and writes controls over Modbus TCP on the installation network. [S2 manager sessions](@/docs/flexibility.md) · [Household drivers](@/docs/devices.md)

## The EU Data Act — the household's data

A household's meter history can reveal when people are at home and which devices they use. The gateway serves that history on the local network only to the household credential, and fleet exports require an authorized credential. A manager token that operates devices cannot retrieve the household's export. [Data access and authorization](@/docs/security.md)

## Glossary

| Term | Meaning |
|---|---|
| **Abgrenzungsoption** | MiSpeL's measured, formula-based separation of green and grey storage flows |
| **BK6-22-300** | The BNetzA determination implementing § 14a EnWG; its Anlage 1 is cited as `[A1 …]` |
| **CEM** | Customer Energy Manager — the S2 role that instructs devices |
| **Failsafe** | The limit a device must apply when the EEBUS link to the Steuerbox goes quiet |
| **Fallgruppe** | One of the four kinds of SteuVE: charge point, heat pump, cooling, storage |
| **Festlegung** | A binding determination of the Bundesnetzagentur |
| **iMSys** | Intelligentes Messsystem — a smart meter with a gateway |
| **LPC / LPP** | EEBUS use cases for limiting consumption and production |
| **MGCP** | EEBUS use case for the grid connection point's measurements |
| **Netzwirksamer Leistungsbezug** | Grid import attributable to the eligible controllable devices |
| **Nachweis** | The evidence a network operator may request that a reduction was applied |
| **Pauschaloption** | MiSpeL's flat-rate alternative for roofs up to 30 kWp |
| **Quarter hour** | The 15-minute interval in which German metering, balancing and dynamic prices settle |
| **SHIP / SPINE** | EEBUS transport and data-model layers |
| **SKI** | Subject Key Identifier — how two EEBUS devices recognise each other |
| **SMGW** | Smart meter gateway, the communication unit of an iMSys |
| **SteuVE** | Steuerbare Verbrauchseinrichtung — an eligible controllable consumer; group thresholds can apply |
| **Steuerbox** | The network operator's control box at the connection point |
| **SunSpec** | An open Modbus register map for inverters, meters and batteries |
