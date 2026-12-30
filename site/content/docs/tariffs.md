+++
title = "Tariffs and prices"
description = "How ems builds the quarter-hourly electricity price: dynamic tariffs, § 14a Modul 3 network charges, levies, VAT and § 51 EEG feed-in, from signed price sheets."
weight = 7

[extra]
meta_title = "Dynamic electricity tariffs and § 14a Modul 3"
group = "Control and metering"
+++

ems prices every quarter hour as a stack: the energy price (fixed, or a dynamic tariff that follows the day-ahead market), the network charge (time-variable under § 14a Modul 3), the national levies and taxes, and VAT on all of them. Feed-in is priced separately and drops to zero in negative-price hours where § 51 EEG applies. The planner optimises against the gross import price and the export revenue of each slot, and the settlement bills the same figures. Two households with the same wholesale price can therefore pay different retail prices, because their contracts and network operators differ. Background: [dynamic tariffs](@/docs/background.md#ss-41a-enwg-prices-that-change-every-quarter-hour) and [Modul 1 to 3](@/docs/background.md#modul-1-2-and-3-what-the-household-gets-in-return).

## Use a signed electricity contract

A supplier can hand the household its contract as a signed price sheet, and the gateway then prices with exactly the supplier's figures.

1. In **Setup → Electricity contract**, choose the supplier's compact JWS file.
2. Compare the displayed signing-key fingerprint with a copy you received independently from the supplier.
3. Review the contract, effective time and gross price, then accept.

The gateway keeps the approved file across restarts. A current contract takes effect from the next quarter hour; a future contract starts at Berlin midnight on its effective date.

The day receipt names the contract applied to the measured intervals. If a dynamic index is missing, Setup labels its price as estimated and the affected interval stays unpriced on the receipt. When the priced year or validity ends, Setup names the expired sheet and the configured tariff takes over.

For suppliers: sign the exact UTF-8 sheet as a compact JWS with protected `alg: "Ed25519"`, `kid` and a public `jwk` containing `kty: "OKP"`, `crv: "Ed25519"` and `x`. Provide the RFC 7638 SHA-256 key fingerprint with the order. [JWS](https://www.rfc-editor.org/rfc/rfc7515) · [Ed25519 algorithm identifier](https://www.rfc-editor.org/rfc/rfc9864)

## Check a seller sheet locally

`hemsd price-sheet` calculates the gross import price of a sheet for one quarter hour, offline, without touching the gateway's active contract. From the workspace root:

```sh
cargo run -p hemsd -- price-sheet crates/ems-tariff/examples/preisblatt-dynamic.json \
  --at 2027-01-05T17:00:00+01:00 --index-ct=-2
```

The example returns `30.02489` ct/kWh. For a fixed contract, omit `--index-ct`. For a dynamic contract, supply the net DE-LU index the sheet specifies for that slot. The JSON result names any national levy filled in from the published table. Add `--signed` to verify a compact JWS and print its key fingerprint.

The signed example uses the synthetic seller that also exercises the gateway's review and planner:

```sh
cargo run -p hemsd -- price-sheet services/hemsd/tests/fixtures/tariff/dynamic.jws \
  --signed --at 2027-01-05T16:45:00+01:00 --index-ct=-2
```

| Quarter hour | Network window | Gross ct/kWh |
|---|---|---|
| 16:45 | Standard, 10 ct/kWh net | **20.50489** |
| 17:00 | High, 18 ct/kWh net | **30.02489** |

The published index stays at −2 ct/kWh, so the whole difference is the network charge plus VAT on it. The signer is labelled "EMS synthetic seller". Setup shows the full unit price and the Berlin UTC offset when you review the first eligible quarter.

## The bill is a stack

Each layer changes for its own reasons and on its own schedule:

| Layer | Changes with | Source |
|---|---|---|
| **Energy** | the market, every 15 minutes, on a dynamic tariff | § 41a EnWG, the EPEX day-ahead auction |
| **Network charge** | the time of day, if Modul 3 is chosen | BK8-22/010-A and the operator's price sheet |
| **Levies and taxes** | the calendar year | StromStG, KWKG, § 19 StromNEV, Offshore-Netzumlage, Konzessionsabgabe |
| **Value added tax** | rarely; applies to all of the above | 19 % |
| **Feed-in** | the support regime, and the sign of the spot price | EEG §§ 19, 51, 53 |

The layers stay separate until the last step. The planner needs one number per direction per slot, the household page shows the stack, and the [Modul advisor](#the-modul-advisor) takes it apart again to answer "would Modul 2 be cheaper for us?".

<pre class="mermaid">
flowchart LR
  subgraph pub["published, fetched by tariffd"]
    E["day-ahead energy<br/>ct/kWh, per quarter hour"]
  end
  subgraph conf["configured from the price sheet"]
    N["network working price<br/>+ Modul 3 level"]
    L["levies and taxes"]
  end
  E --> S["SlotPrice"]
  N --> S
  L --> S
  S --> IMP["import_ct, gross<br/>what the household pays"]
  S --> EXP["export_ct<br/>what it earns — zero when<br/>the spot price was negative"]
  S --> SH["shared_import_ct<br/>a § 42c allocation"]
  IMP --> P["the planner"]
  EXP --> P
  SH --> P
</pre>

### Money is exact, control is not

Prices and costs are `rust_decimal::Decimal` in cents per kilowatt-hour, so every figure on a receipt or settlement can be reproduced to the cent. The optimiser works in `f64`, because a solver gains nothing from exact arithmetic. The conversion happens once, in `SlotPrice::import_f64`, and anything a household is shown or billed is computed in `Decimal`.

## Levies change on 1 January, and a plan runs across it

The transmission system operators publish three national levies each October for the following year. ems takes them, and the Stromsteuer, from [`abgaben`](https://crates.io/crates/abgaben), which carries each figure's legal provision and source:

| ct/kWh, net | 2025 | 2026 | 2027 |
|---|---|---|---|
| KWKG-Umlage | 0,277 | 0,446 | 0,451 |
| Aufschlag für besondere Netznutzung (§ 19 StromNEV), up to 1 GWh a year | 1,558 | 1,559 | 2,027 |
| Offshore-Netzumlage | 0,816 | 0,941 | 1,143 |
| Stromsteuer | 2,05 | 2,05 | 0,1 |

Each quarter hour is priced with the figures of its own year. A plan made on New Year's Eve prices 23:45 and 00:00 on two tables: 00:00 is 1.52 ct/kWh cheaper, gross, because the 2027 Stromsteuer falls to the EU minimum of 0.1 ct/kWh [§ 16 Abs. 2 StromStG]. For a year not yet published, the gateway prices with the last published year and says so on the household page; it never invents a figure. Where a figure is published under reservation, the household page says so while a price uses it.

The Konzessionsabgabe is set by the municipality, capped by its population at 1.32, 1.59, 1.99 or 2.39 ct/kWh (§ 2 KAV); ems uses 1.59 where nothing is configured. The supplier's price sheet is the authority for one customer, and `[tariff.levies]` overrides any of the figures:

```toml
[tariff.levies]
konzessionsabgabe = 1.32
# kwkg, paragraph_19_strom_nev, offshore, stromsteuer and vat_rate work the same way
```

## Market sources and units

`tariffd`, the fleet price service, fetches day-ahead prices and the grid's carbon intensity from four public sources. Configure at least one that publishes prices; each has a default address.

| `[sources.…]` | What it publishes | Access |
|---|---|---|
| `smard` | Day-ahead prices of the Bundesnetzagentur, in weekly files | open |
| `energy_charts` | The grid's carbon intensity, measured and forecast. No prices | open |
| `awattar` | Day-ahead prices of the aWATTar API | open |
| `entsoe` | The day-ahead auction from the ENTSO-E Transparency Platform (document A44) | free security token |

```toml
[sources.smard]
[sources.energy_charts]

[sources.entsoe]
token = "env:ENTSOE_TOKEN"
```

Check the sources before starting the service. Each output line names the source and how many quarter hours it answered for which days, or the publisher's reason for refusing and what to change:

```sh
tariffd check --config tariffd.toml
```

Price sources publish net wholesale prices in €/MWh; a document in another unit or currency is refused. Where a source publishes hours and quarter hours for the same time, the quarter hours win. Hourly prices expand to four equal quarter hours. Timestamps are resolved as instants, so the repeated local hour in October can carry different prices on its two occurrences. A missing slot stays unknown rather than being filled in.

## § 51 EEG: negative prices can earn nothing

In a quarter hour with a negative spot price, § 51 Abs. 1 EEG reduces the **anzulegender Wert** to zero. Both remuneration schemes are computed from it (§ 53 Abs. 1 for the Einspeisevergütung, Anlage 1 zu § 23a Nr. 1 for the Marktprämie), so the rule zeroes the tariff *and* the premium.

The rule turns on the sign of the market price, not on what the household pays, so ems keeps the raw spot price beside the retail one. A household in Direktvermarktung priced at `spot + Prämie` must not book the premium in a negative hour.

Whether the rule reaches a roof depends on its commissioning date, its size and when its intelligent metering system was fitted. A roof commissioned in 2023 keeps its tariff in every negative hour; one commissioned in March 2025 loses it once the calendar year in which its meter was fitted is over. [Which version applies](@/docs/grid-rules.md#ss-51-which-version-governs-a-roof).

## Modul 3: time-variable network charges

Modul 3 is a § 14a option that combines the Modul 1 flat reduction with a network charge that varies by time of day, and it needs an intelligent metering system. The network operator publishes the high (HT), standard (ST) and low (NT) windows and prices for each year. A cheap market interval can fall in an expensive network window, so the planner compares the combined retail price.

Configure the operator's calendar under `[tariff.modul3]` with `modul = "modul3"` and validate it:

```toml
[tariff]
modul = "modul3"

[tariff.modul3]
id = "NB-14A-3-2026"
year = 2026
hochtarif_minutes  = [1020, 1200]   # 17:00–20:00, minutes of the local day
niedertarif_minutes = [1320, 360]   # 22:00–06:00, may wrap past midnight
billed_quarters = ["Q1", "Q4"]
ht_ct_per_kwh = 18.0
st_ct_per_kwh = 10.0
nt_ct_per_kwh = 4.0
source = "https://www.example-netz.de/preisblatt-2026.pdf#modul3"
```

```sh
hemsd run --check --config house.toml
```

Windows follow local wall-clock time. The fleet catalogue in `tariffd` serves curated operator calendars at `/v1/modul3/{netzbetreiber}`. [Network charge modules](@/docs/grid-rules.md#modul-3-time-variable-network-charges).

## The Modul advisor

The Modul advisor prices the household's quarter-hourly history under each § 14a arrangement it is eligible for and reports the break-even as annual consumption in kWh. A single winter day shows which component changes, but not what the household would save over a year.

## § 42c: the neighbours' roof is a cheap block, not a free one

A household in an energy-sharing community pays the community's energy price for the kilowatt-hours the allocation key (*Aufteilungsschlüssel*) assigns to it, and its supplier's price for the rest. `SlotPrice::shared_import_ct` is the same stack with the community's energy price substituted, so the two compare directly. Network charges, levies and VAT still apply, because the electricity crosses the public grid, unless the community's contract sets its own network charge.

With a 10 ct/kWh network charge and the 2026 levies, a community selling at **12 ct/kWh net** delivers a **34.0 ct** kilowatt-hour gross, against **49.5 ct** from a supplier charging 25 ct/kWh net for energy: about 31 % less.

`SlotPrice::sharing_discount_f64` never goes below zero, which keeps the planner's sharing term convex. A community dearer than the supplier is priced at no advantage, because the allocation applies whether the household wants it or not. [The planner](@/docs/optimizer.md#ss-42c-the-neighbours-roof-as-a-cheap-block-of-import).

## Price queries without a solver

Many household questions need only the price stack, not an optimisation:

```rust
let stack = PriceStack::build(&tariff, horizon);

// "When should the car charge?" — the eight cheapest quarter hours.
let cheapest = stack.cheapest(8);

// Quarter hours with a negative spot price, where § 51 EEG may zero feed-in support.
let negative = stack.negative_price_slots();

// Whether grid-charging a battery can pay at all: the spread has to cover
// the round-trip losses and the wear before anything is left.
let spread = stack.spread_ct();
```

## Where the prices come from at runtime

`tariffd` fetches the published curves, reconciles a slot reported by more than one source in a fixed trust order (ENTSO-E, then SMARD, then aWATTar), and caches two days back and forward so a WAN outage does not stop planning. A price curve that ends before the planning horizon is valid: the horizon can extend past the last published auction. Slots beyond it are priced at `fallback_ct_per_kwh` and marked as not known, so the planner has no reason to prefer one of them over another. [Fleet price service](@/docs/services.md#tariffd-the-price-stack).
