+++
title = "German grid rules"
description = "How ems applies § 14a EnWG dimming and the § 9 EEG feed-in caps (50 % from 2027), prices § 51 EEG negative hours, and handles MiSpeL and § 42c sharing."
weight = 6

[extra]
meta_title = "§ 14a EnWG and § 9 EEG in an energy manager"
group = "Control and metering"
+++

ems enforces the German grid rules for a household in its guard, the part of the gateway that checks every command on every tick: the § 14a EnWG minimum power when the network operator dims controllable devices, the § 9 EEG feed-in cap, the house fuse and each device's limits. It also prices feed-in under § 51 EEG, records each reduction as evidence, and accounts for MiSpeL storage and § 42c energy sharing. The guard works from the site's declared equipment, commissioning dates, metering and control status, and the operator's current instruction. New to these rules? Start with [the German energy market in brief](@/docs/background.md).

## § 14a EnWG — which devices, and how far down

§ 14a EnWG lets the network operator reduce controllable consumers when the local grid is congested; in return the household pays a lower network charge (Modul 1, 2 or 3). A private EV charger, a heat pump including its auxiliary heaters, space cooling, or a battery charging from the grid counts as a controllable consumer (*steuerbare Verbrauchseinrichtung*) when its connected power is more than 4.2 kW [BK6-22-300 A1 2.4.1]. Smaller heat pumps or cooling units of the same category behind one connection are summed: two 3 kW heat pumps count as one 6 kW device [BK6-22-300 A1 2.4.2]. The Bundesnetzagentur sums [per operator](https://www.bundesnetzagentur.de/DE/Vportal/Energie/SteuerbareVBE/artikel.html): name a landlord's or a contractor's unit with `operated_by`, and it stands on its own. Devices commissioned before 2024 may fall under transitional rules [BK6-22-300 A1 10]; declare them with `legacy_status` under `[site.declared.waermepumpe]`. [Bundesnetzagentur guidance and determination](https://www.bundesnetzagentur.de/DE/Vportal/Energie/SteuerbareVBE/start.html).

Under control through an energy manager, the operator may reduce the whole site to one minimum power, which the household may share between its devices as it likes. The minimum depends on the number of controllable devices and the installed heat-pump and cooling capacity [BK6-22-300 A1 4.5]:

```text
P_min = base + (n − 1) × GZF(n) × 4.2 kW

base = max(0.4 × ΣP_Wärmepumpe ; 0.4 × ΣP_Raumkühlung)  if a heat-pump or
                                                          cooling group above
                                                          11 kW is included
     = 4.2 kW                                             otherwise
```

GZF is the simultaneity factor (*Gleichzeitigkeitsfaktor*) [BK6-22-300 A1 4.5.2]:

| Devices | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 or more |
|---|---|---|---|---|---|---|---|---|
| GZF | 0.80 | 0.75 | 0.70 | 0.65 | 0.60 | 0.55 | 0.50 | 0.45 |

## The netzwirksamer Leistungsbezug — why a roof lifts the ceiling

The reduction limits the grid draw attributable to controllable devices (*netzwirksamer Leistungsbezug*) [BK6-22-300 A1 2.3], not what they consume in total. Solar power used on site therefore adds to the ceiling. A roof producing 4 kW while ordinary loads draw 1.2 kW leaves 2.8 kW of solar for the controlled devices; with a 4.2 kW grid-draw ceiling they can share 7 kW while those readings hold.

The guard counts a battery discharge only when it is measured, sustained and consistent with the command for this tick. An unavailable controllable device may still be drawing power, so the guard reserves its possible draw and marks the assumption. An unmeasured load never creates export headroom. Fuses, phase limits and feed-in caps apply throughout. [Guard and shared limits](@/docs/architecture.md#two-kinds-of-limit-and-the-difference-matters).

The guard checks every limit against the meters, never against what the plan believes the house is doing.

## The EEBUS limitation machine

The network operator's limit reaches the house through a Steuerbox, the control box installed with the smart meter, which talks to the gateway over EEBUS. The gateway follows the EEBUS limitation of power consumption (LPC) state machine, and the guard applies the limit of the current state:

| State | Meaning |
|---|---|
| `init` | Just restarted; limited by the failsafe value |
| `unlimited/controlled` | In contact, no limit active |
| `limited` | A limit from the Energy Guard is in force |
| `failsafe` | The heartbeat stopped; the failsafe value applies |
| `unlimited/autonomous` | Out of contact long enough that the failsafe was released |

A device that restarts during a grid emergency comes back restrained, not at full power. When the Steuerbox's heartbeat stops, the failsafe value applies; only after the minimum failsafe duration does continued loss of contact lead to autonomous operation. Setup shows the heartbeat age, and the evidence record distinguishes receiving a limit from observing the device's response. [Device diagnostics](@/docs/devices.md).

The gateway always holds a failsafe value: `failsafe_kw` from the EEBUS driver settings, or else the site's own § 14a minimum [BK6-22-300 A1 4.5.2], held for `failsafe_hours` (default 2). A duration outside two to 24 hours [LPC-022], or a power that is negative or not a number, stops the start instead of being clamped.

## § 9 EEG — two caps with different references

Two export limits apply at the connection point, and they measure against different things:

| Limit | Reference | 9.8 kWp roof, 8 kW inverter |
|---|---|---|
| Statutory cap, for example 60 % (§ 9 Abs. 2 EEG) | Installed module capacity | 5.88 kW |
| EEBUS feed-in factor, for example 50 % | Nominal AC power of the inverters | 4 kW |

The guard applies whichever is lower, alongside any other site restriction.

### Which cap applies to a roof

The commissioning date picks the law, and the plant keeps it (§ 100 EEG). For a roof below 100 kW whose electricity is not marketed directly:

| Commissioned | Feed-in cap | Ends with the control test |
|---|---|---|
| Before 2023 | 70 % of the module capacity, where the plant met its obligation that way | Yes |
| 2023 to 24.02.2025 | None | – |
| 25.02.2025 to 2026 | 60 % | Yes |
| From 2027, below 20 kW | **50 %** | Yes |
| From 2027, below 20 kW, with 20 kW or more on the building | **60 %** | Yes |
| From 2027, 20 kW and above | **50 %** | **No**, and direct marketing does not lift it either |

The control test is the network operator's first successful test that it can control the plant. Fitting the meter is not enough, so set `imsys_control_device = true` under `[site.para9]` only after the test. Arrays of different years are capped each by its own rule, and arrays commissioned within twelve months count as one plant for the 20 kW limit.

Plants of other operators on the same plot or building count for the bands as well, if they went into operation within the same twelve calendar months (§ 9 Abs. 3 S. 1). They do not count for the permanent 50 %, which looks at one operator's plants (S. 5). The gateway cannot see them, so enter their total as `others_kwp` under `[site.para9]`, or `0` if there are none. Until then it counts this site's plants alone, and says so on the household page and at start-up. A roof in the 20 kW band also needs equipment with which the network operator can reduce it remotely (§ 9 Abs. 2 S. 1 Nr. 2 lit. a).

Three declarations under `[site.para9]` change the answer: `legacy_70_percent` for a pre-2023 plant limited to 70 %, `steckersolargeraet` for a plug-in solar device within both size limits, and `zero_feed_in`.

The caps from 2023 on come from [`eeg`](https://docs.rs/eeg). Sources: [§ 9 EEG 2023](https://www.gesetze-im-internet.de/eeg_2014/__9.html), [EEG 2027, BGBl. 2026 I Nr. 426](https://www.recht.bund.de/bgbl/1/2026/426/VO.html).

### Zero feed-in

An operator can declare to the network operator that a plant feeds nothing into the grid (*Nulleinspeiseanlage*, § 3 Nr. 36b EEG 2027). The plant is then outside the percentage caps (§ 9 Abs. 2c), older plants included (§ 100 Abs. 10). Set `zero_feed_in = true` once the declaration is made: the guard then holds the export at zero, the battery and flexible devices take what they can, and the inverter is curtailed for the rest. The gateway never assumes zero feed-in.

### § 51: which version governs a roof

A cap limits how much power a site may export. § 51 EEG decides whether a quarter hour with a negative spot price is paid at all. § 100 EEG keeps a plant on the version in force at its commissioning date:

| Commissioned | At negative spot prices |
|---|---|
| Before 2016 | Paid |
| 2016 to 2022 | Paid below 500 kW |
| 2023 to 24.02.2025 | Paid below 400 kW |
| 25.02.2025 to 2026 | Paid below 2 kW. Below 100 kW, paid until the end of the calendar year in which the intelligent metering system is fitted, and unpaid in every negative quarter hour after that |
| 2027 to 2029 | Below 100 kW and sold to the network operator, paid until the end of the calendar year in which the intelligent metering system is fitted; otherwise unpaid. The payments of the EEG 2027 need the European Commission's approval first (§ 104) |
| From 2030 | Unpriced: the rule also uses an intraday reference price that is not defined yet |

The gateway reads `commissioned` in `[site.declared.pv]` and `imsys_since` in `[site.para9]`. The controllability test that lifts the § 9 cap is a separate fact and has no effect here. Where a date is missing, `hemsd run --check` and `hemsd doctor` name it, and a negative quarter hour stays unpriced until it is set. A larger plant of an older year loses its support only in long runs of negative hours; the gateway reports that case as unsettled.

The rule comes from [`eeg`](https://docs.rs/eeg). [Tariff treatment](@/docs/tariffs.md#ss-51-eeg-negative-prices-can-earn-nothing) · [§ 51 EEG](https://www.gesetze-im-internet.de/eeg_2014/__51.html) · [§ 100 EEG](https://www.gesetze-im-internet.de/eeg_2014/__100.html).

## The evidence record

Every reduction leaves a record of its time, the requested limit, the controlling source and the measured response. A device can already be below its permitted ceiling when the instruction arrives, so the record also keeps whether a command was needed, how the device answered and which measurements were available. If the gateway's clock is corrected meanwhile, the record keeps one measurement a minute and the real duration, and states when the clock was set and by how much. Authorised callers read event and interval records through histd. [Fleet storage and exports](@/docs/services.md).

## Modul 3 — time-variable network charges

Modul 3 adds a time-dependent network charge to the Modul 1 flat reduction: the local network operator publishes standard, low and high windows on its price sheet. Configure the operator's calendar for the site under `[tariff.modul3]`. A low network-charge window can coincide with an expensive energy price, so the planner compares the combined retail price of each quarter hour. [Tariffs](@/docs/tariffs.md#modul-3-time-variable-network-charges) · [Bundesnetzagentur overview](https://www.bundesnetzagentur.de/DE/Vportal/Energie/SteuerbareVBE/start.html).

## MiSpeL — which kilowatt-hour was green

A battery or bidirectional charger can hold energy from the roof and from the grid. MiSpeL (*Marktintegration von Speichern und Ladepunkten*, a Bundesnetzagentur determination) decides how much of what leaves the store keeps its levy privilege and its market premium. It offers three ways to account for mixed storage:

| Option | For | What ems computes |
|---|---|---|
| Ausschließlichkeit | A store never charged from the grid | Nothing: all of it is green |
| Abgrenzungsoption (Anlage 1) | Any other store | Measured flows, quarter hour by quarter hour, summed per calendar month |
| Pauschaloption (Anlage 2) | Solar up to 30 kWp behind one meter | A simplified calculation, summed per calendar year |

The rules apply from 21.10.2026 [MiSpeL Tenor 8]. Until 30.09.2027 they need the consent of the network and metering operators, and the Pauschaloption applies only from the month after the European Commission's state-aid approval [MiSpeL Tenor 9]. The site declares its option and the dates and consents that apply. [Bundesnetzagentur determination and annexes](https://www.bundesnetzagentur.de/DE/Fachthemen/ElektrizitaetundGas/ErneuerbareEnergien/EEG_Aufsicht/MiSpeL/start.html).

Settlement uses calendar periods and exact decimal quantities. A missing market or support price leaves the measured energy available, and the settlement route names the affected slot; a price of zero is a valid input. Corrected registers keep their earlier versions, so an export can be reproduced as of any instant. [Site history and settlement](@/docs/services.md#site-history-and-settlement).

## § 42c EnWG — sharing electricity with the neighbours

§ 42c EnWG lets participants share electricity from a jointly used plant over the public distribution network. They agree an allocation key, and each quarter hour's generation and consumption bound how much a member can receive. In the building demo, a static key leaves energy unallocated when a member's demand is below its entitlement; a cascading key assigns that residual to a member with unmet demand. [Community allocation demo](@/docs/simulation.md#compare-community-allocations) · [§ 42c EnWG](https://www.gesetze-im-internet.de/enwg_2005/__42c.html).
