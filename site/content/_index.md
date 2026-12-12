+++
title = "ems"
template = "index.html"
description = "Open-source energy management for homes, buildings and industry in Germany. Applies § 14a EnWG limits, plans EV charging and storage, and runs locally."

[extra]

[[extra.faq]]
q = "What is ems?"
a = "ems is open-source energy management software for Germany. A gateway in the house plans EV charging, battery, heat pump and hot water around prices, solar and grid limits. Building and industrial services cover charging limits and demand peaks. It is experimental, written in Rust, and free under MIT or Apache-2.0."

[[extra.faq]]
q = "What is § 14a EnWG, and what does ems do about it?"
a = "§ 14a EnWG lets the network operator limit the grid draw of controllable devices above 4.2 kW, such as a wallbox, heat pump or battery, in return for a lower network charge. Other household consumption is not limited. ems shares the permitted power among those devices, adds measured solar, and records each reduction."

[[extra.faq]]
q = "Which inverters and devices can connect?"
a = "The home gateway reads SunSpec inverters and meters over Modbus TCP or RS-485, KOSTAL PLENTICORE and Sungrow SH hybrid inverters through device profiles, and wired M-Bus heat meters. It connects to EEBUS devices and S2 energy managers. The profiles only read, and rest on the manufacturer’s documents. The industrial service reads OPC UA import registers. The building demo uses simulated equipment. EEBUS interoperability is tested with simulated peers, without certification."

[[extra.faq]]
q = "How does the household gateway use a Steuerbox?"
a = "The Steuerbox sends the network operator’s limit over EEBUS. The household gateway enforces it across controllable devices and records the event."

[[extra.faq]]
q = "How do I test a home energy manager with ems?"
a = "Install emstest with pip install emstest. It runs a simulated household (PV inverter, battery and grid meter over SunSpec Modbus TCP) and a § 14a Steuerbox that sends limits over EEBUS LPC. pytest then asserts what any HEMS does with them, ems's own gateway or another."

[[extra.faq]]
q = "Can the household gateway work offline?"
a = "The guard, arbiter and planner run locally. The fleet supplies prices and weather. During a network outage the gateway uses its cached inputs."

[[extra.faq]]
q = "How are household savings calculated?"
a = "Day shows the electricity bill and checks whether the alternative delivered equivalent service. A missed departure or comfort requirement explains an excluded day. Month counts savings only when the difference exceeds the replay error."
+++
