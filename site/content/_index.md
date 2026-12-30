+++
title = "ems"
template = "index.html"
description = "Open-source energy management for homes, buildings and industry in Germany. Applies § 14a EnWG limits, plans EV charging and storage, and runs locally."

[extra]
status = "<strong>Experimental</strong> · pre-1.0 · APIs can change between releases"
headline = "Energy management for the <em>German grid.</em>"
lead = "An open-source energy manager that charges the car, battery and hot water at the right hour and keeps to § 14a EnWG and § 9 EEG limits. For homes, buildings and industry, running locally."
cta_primary = "Get started"
cta_secondary = "Try the simulators"
figure_alt = "At 17:30 the battery supplies the home during a grid reduction. Import reads 0.0 kW."
figure_caption = "Household wall display during a simulated grid reduction"
figure_label = "Explore the household gateway display"

proof_label = "Checked on every build"
proof_rules = "rules cited to their primary source"
proof_tests = "tests in the workspace"
proof_crates = "domain crates with no I/O, clock or unsafe code"
proof_horizon = "hours planned ahead, in quarter hours"

authority_title = "Who decides, in which order"
authority_lead = "Three layers share control, and their order is fixed. A plan, a forecast, a cloud service or an AI model can never widen what the guard allows."
authority_note = "No AI on the control path. A model may read, explain and propose; schedules and setpoints are computed deterministically on the gateway, and it keeps working when the internet is gone."
authority_link = "How the edge architecture works"

simulators_title = "Try it in the browser"
simulators_lead = "Both simulators run the gateway’s own model, compiled to WebAssembly."

systems_title = "Choose your edge system"
fleet_label = "Fleet interfaces"

protocols_title = "Speaks the protocols the German market uses"
protocols_lead = "Read-only device profiles rest on the manufacturer’s documents. EEBUS is tested against simulated peers, evcc and jEEBus, and is not certified."
protocols_link = "Devices and drivers"
protocols_test = "Test any HEMS with emstest"

faq_title = "Questions and answers"
faq_link = "German grid rules explained"

cta_title = "Run a household on your laptop"
cta_text = "One command starts the household gateway against simulated devices. Open 127.0.0.1:8080 and compare two departure goals."
cta_command = "cargo run -p hemsd -- demo"
cta_docs = "Read the documentation"

[[extra.authority]]
name = "Guard"
when = "every control tick"
text = "Holds the hard limits: § 14a EnWG reductions, § 9 EEG feed-in caps, fuses and each device’s envelope."

[[extra.authority]]
name = "Arbiter"
when = "about once a second"
text = "Shares the power the guard allows among the wallbox, heat pump, battery and hot water."

[[extra.authority]]
name = "Planner"
when = "as prices, forecasts and goals change"
text = "Sets quarter-hour energy targets for the next 48 hours around prices, solar forecast and household goals such as a departure time."

[[extra.systems]]
name = "Home"
tag = "HEMS"
text = "Schedule EV charging, hot water and battery use around household goals, prices and grid limits. Inspect the meter at each quarter to see what the plan delivered."
links = [
  { label = "Read the household guide", path = "@/docs/household.md", anchor = "" },
  { label = "Read a winter meter day", path = "@/docs/simulation.md", anchor = "read-a-winter-day-with-storage" },
]

[[extra.systems]]
name = "Building"
tag = "BEMS"
text = "Share a § 14a limit between a heat pump and six tenants’ wallboxes over OCPP, compare charging stations with the feeder meter, or explore how shared solar energy is allocated to tenants."
links = [
  { label = "Control a rented building", path = "@/docs/simulation.md", anchor = "control-a-rented-building" },
  { label = "Replay a building handover", path = "@/docs/simulation.md", anchor = "replay-a-building-handover" },
  { label = "Explore tenant allocation", path = "@/docs/simulation.md", anchor = "compare-community-allocations" },
]

[[extra.systems]]
name = "Industrial"
tag = "CEMS"
text = "Commission an OPC UA import meter, reconcile quarter-hour readings, or compare battery start times against a measured demand peak."
links = [
  { label = "Commission an OPC UA meter", path = "@/docs/devices.md", anchor = "commission-an-industrial-opc-ua-meter" },
  { label = "Review a shift against its meter", path = "@/docs/simulation.md", anchor = "check-a-shift-against-its-meter" },
]

[[extra.fleet]]
label = "Operator desk"
path = "@/docs/services.md"
anchor = "fleet-administration-and-monitoring"

[[extra.fleet]]
label = "Meter history"
path = "@/docs/services.md"
anchor = "investigate-meter-history"

[[extra.fleet]]
label = "Household portal"
path = "@/docs/services.md"
anchor = "household-departure-receipt"

[[extra.protocols]]
name = "EEBUS LPC / LPP"
text = "§ 14a limits from the Steuerbox"

[[extra.protocols]]
name = "SunSpec Modbus"
text = "Inverters, batteries and meters over TCP or RS-485"

[[extra.protocols]]
name = "S2"
text = "Flexibility for external energy managers"

[[extra.protocols]]
name = "OCPP"
text = "Charging-station limits in buildings"

[[extra.protocols]]
name = "M-Bus"
text = "Wired heat meters"

[[extra.protocols]]
name = "OPC UA"
text = "Industrial import meters"

[[extra.faq]]
q = "What is ems?"
a = "ems is open-source energy management software for Germany. A gateway in the house plans EV charging, battery, heat pump and hot water around prices, solar and grid limits. Building and industrial services cover charging limits and demand peaks. It is experimental, written in Rust, and free under MIT or Apache-2.0."

[[extra.faq]]
q = "What is § 14a EnWG, and what does ems do about it?"
a = "§ 14a EnWG lets the network operator limit the grid draw of controllable devices above 4.2 kW, such as a wallbox, heat pump or battery, in return for a lower network charge. Other household consumption is not limited. ems shares the permitted power among those devices, adds measured solar, and records each reduction."

[[extra.faq]]
q = "Which inverters and devices can connect?"
a = "The home gateway reads SunSpec inverters and meters over Modbus TCP or RS-485, KOSTAL PLENTICORE and Sungrow SH hybrid inverters through device profiles, and wired M-Bus heat meters. It connects to EEBUS devices and S2 energy managers. The profiles only read, and rest on the manufacturer’s documents. The industrial service reads OPC UA import registers. The building demo uses simulated equipment. EEBUS interoperability is tested against simulated peers, evcc and jEEBus; it is not certified."

[[extra.faq]]
q = "How does the household gateway use a Steuerbox?"
a = "The Steuerbox sends the network operator’s limit over EEBUS. The household gateway enforces it across the controllable devices and keeps a record for two years: when the limit came, how low it was, and what the devices drew each minute."

[[extra.faq]]
q = "What happens when the Steuerbox goes silent?"
a = "After two minutes without a heartbeat the household gateway limits the controllable devices to a stored failsafe value. It holds that until the Steuerbox is back and sends its limit, or until the failsafe duration of 2 to 24 hours has passed."

[[extra.faq]]
q = "How do I test a home energy manager with ems?"
a = "Install emstest with pip install emstest. It runs a simulated household (PV inverter, battery and grid meter over SunSpec Modbus TCP) and a § 14a Steuerbox that sends limits over EEBUS LPC. pytest then asserts what any HEMS does with them, ems's own gateway or another."

[[extra.faq]]
q = "How does evcc handle a § 14a limit?"
a = "evcc 0.321.0 acknowledges a § 14a limit, brings its loadpoint under it within one control cycle, accepts the failsafe values and falls back to them when the box goes silent. emstest runs it in a container against a simulated household and Steuerbox; the interoperability page shows each step."

[[extra.faq]]
q = "How much solar power may a new roof feed in from 2027?"
a = "Half of its module capacity. Under § 9 EEG 2027 a roof below 20 kW is capped at 50 % until the network operator has tested that it can control it; from 20 kW to below 100 kW the 50 % stays. Roofs of 25 February 2025 to 2026 keep their 60 %. ems applies the cap of the roof’s commissioning date, and zero feed-in where it is declared."

[[extra.faq]]
q = "Do all homes on one dynamic tariff charge at the same time?"
a = "No. Each gateway adds a small fixed rank per quarter hour, derived from its own identity, to the import price: 1 ct/kWh by default. Homes then pick different quarter hours within a cheap window, and the § 14a limit is never relaxed."

[[extra.faq]]
q = "Can the household gateway work offline?"
a = "The guard, arbiter and planner run locally. The fleet supplies prices and weather. During a network outage the gateway uses its cached inputs."

[[extra.faq]]
q = "Can ems manage a multi-family building under § 14a?"
a = "Yes, in simulation. bemsd shares one § 14a limit at the connection between a heat pump and the tenants’ wallboxes, sends each wallbox its limit over OCPP, and lets the tenancy agreement’s priority decide who waits. A wallbox that does not confirm its limit is counted at its full power, and a journal records every limit each device received."

[[extra.faq]]
q = "How are household savings calculated?"
a = "Day shows the electricity bill and checks whether the alternative delivered equivalent service. A missed departure or comfort requirement explains an excluded day. Month counts savings only when the difference exceeds the replay error."
+++
