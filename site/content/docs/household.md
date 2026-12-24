+++
title = "Using the household gateway"
description = "Use the ems household gateway: live power, EV and hot-water goals with cost quotes, § 14a reductions, push alerts, daily receipts and commissioning in Setup."
weight = 2

[extra]
meta_title = "Household energy manager guide"
group = "Start"
+++

The household gateway `hemsd` serves a web page on the home network with four views: **Now** shows what the house is doing, **Plan** what will run next, **Day** what a day cost, and **Setup** whether every device works. Open the gateway's HTTPS address, enter the access code from the handover sheet, and add the page to the home screen for quick access. To see when a wallbox can use rooftop surplus on one or three phases, try the [solar charging simulator](@/solar-charging.md).

<figure class="screens">
  <img src="../../screens/now-reduced.png" width="260" alt="Now: the network operator is reducing the connection and the battery carries the house" loading="lazy">
  <img src="../../screens/plan.png" width="260" alt="Plan: the next two days, cheap windows in green" loading="lazy">
  <img src="../../screens/day.png" width="260" alt="Day: the receipt" loading="lazy">
</figure>

<picture>
  <source srcset="../../screens/home-dark.png" media="(prefers-color-scheme: dark)">
  <img src="../../screens/home-light.png" width="720" style="max-width:100%;height:auto" alt="Now on a wide screen: the network operator is reducing the connection, and the battery carries the house" loading="lazy">
</picture>

<video src="../../media/walkthrough.mp4" controls muted playsinline preload="metadata" width="320" aria-label="Walkthrough of Now, Plan, Day and Setup on a simulated winter day"></video>

The screenshots and the film show the real page rendering a simulated January day through the real guard, arbiter and planner. Run it yourself with `hemsd demo` ([Try it without a box](#try-it-without-a-box)).

## Four views, one idea each

| View | Question | What it shows |
|---|---|---|
| **Now** | What is the house doing? | Grid import or export, device readings with the reason for each command, and any active grid limit. |
| **Plan** | What will run tonight? | A two-day strip, the first device runs, the export-or-store decision and goal quotes. After a failed update, the page dates the plan it kept. |
| **Day** | What did it cost? | A receipt and the monthly history: energy, grid limits, tariffs and whether the day qualifies for a bill comparison. |
| **Setup** | Is everything working? | Device health, Steuerbox pairing, discovery, notifications and the handover sheet. The operator details show the certificate fingerprints. |

## Every watt says why

Select a device on **Now** to see its reading and the reason for its current command: a grid limit, a household override, an external energy manager, the active plan or the local fallback. A requested ceiling and the measured power can differ for a while as the device responds.

## A goal, answered before you leave

*Car at 80 % by 07:00* and *hot water at 50 °C by 18:00* are goals, not boost buttons. The page answers each one immediately from the planner's model of the device:

| Verdict | Meaning |
|---|---|
| **feasible** | The energy fits comfortably into the hours left. |
| **tight** | It fits only if nothing else needs the connection. A § 14a reduction or a phase switch would make it miss. |
| **impossible** | Not by then. The page states the level or temperature that is reachable, rather than quietly planning for less. |

While you adjust a saved target with the same deadline, the slider shows an approximate cost if the current plan prices that device. When you release the slider, the gateway re-solves the plan it is following with the changed goal and subtracts: *feasible — 42 ct more than now*. The difference includes energy, battery wear and what the goal borrows from the stores, so the price is the plan's own, to the cent.

### Confirming a goal

Nothing changes until you press **Set**. Plan keeps the saved target visible while you edit. The confirmation names the proposed target and deadline; if the quote changes as you confirm, review the difference and confirm again. **Discard draft** returns to the saved goal. After an interrupted save, the page reads the stored goal back before it offers another write. On a gateway without a usable plan you can still set a goal explicitly, with its cost marked unavailable.

Saving a goal triggers a new plan. Once that plan is ready, the household's schedule takes priority over conflicting instructions from a connected energy manager. Grid and equipment limits still apply.

### Price cap and immediate charging

For the car, enter an optional price cap in whole ct/kWh. Only quarter hours with a confirmed gross import price at or below the cap count toward the departure goal, and charging from local surplus pauses in higher-priced or unpriced quarter hours. Clear the field and confirm to remove the cap.

To charge sooner, open **Preview charging now** on a saved car goal. The gateway compares the earliest possible charge with the planned departure; confirm the displayed difference to start. Charging returns to the plan when the goal or deadline is reached, the car is unplugged, vehicle data goes stale, or the confirmed tariff no longer permits it. **End immediate charging** returns to the plan at once.

### Times and waiting devices

Goal times are wall-clock times: on the night the clocks go forward, 07:00 is still 07:00. Goals survive a restart. A device that waits says until when, and at what price: *Waiting until 21:00 — 31 ct then.*

## When the network operator reduces the connection

Under § 14a EnWG the network operator may temporarily limit how much power controllable devices (wallbox, heat pump, battery charging) draw from the grid, and sends that limit through the Steuerbox. [Background](@/docs/background.md#ss-14a-enwg-the-network-operator-may-turn-devices-down).

During a reduction, **Now** shows the grid limit and how the gateway shares it: one bar per device, by need, for example *car 6.2 kW · heat pump 4.3 kW*. The limit applies to the draw from the grid, so power from the roof and the battery comes on top. A device that only measures receives no share.

If the Steuerbox stops sending heartbeats and the stored failsafe limit takes effect, the page shows *failsafe*. **Setup** shows when the last heartbeat was accepted.

## The box speaks first

In **Setup**, enable notifications for the events you want and grant permission in a browser that supports Web Push. On iPhone, add the gateway to the Home Screen first.

| Occasion | Sent | A tap opens |
|---|---|---|
| The network operator reduces the connection | when it begins and when it ends | Now |
| A goal is at risk | when its verdict turns *tight* or *impossible* | Plan |
| A device stops following | after ten minutes, once | Now |
| Failsafe | when the control box falls silent | Setup, whose trust lines say what the control box last did |

Each occasion has its own switch, plus optional quiet hours from 22:00 to 07:00; a message held back by quiet hours is sent only if it is still true when they end. A notification carries the sentence the page would show and no measured value. It is encrypted for the one browser that subscribed, signed by the gateway and sent only to the browser vendors' push services. Nothing is queued: a gateway without internet sends nothing, because a reduction that ended an hour ago is not news. Delivery depends on a working push subscription and a reachable push service.

### Events for other systems

Home Assistant, Node-RED or an installer's system receives the same events with their numbers. In **Setup**, add the receiver's URL, choose *reductions and failsafe* or *everything*, and copy the secret, which is shown once. Each event is a signed CloudEvent. [Events out](@/docs/api.md#events-out) has the payloads and a Home Assistant automation.

## A display for the wall

`#glance` is the **Now** view for a tablet in a stand: the figure readable from across a room, the sentence, the cheap hours and the car. It has no controls, keeps the screen awake, turns dark at night and shows the operator's colour around the edge while a reduction is in force. A tap leads back to the full page.

<figure class="screens wide">
  <img src="../../screens/glance-reduced.png" width="560" alt="The wall display during a reduction by the network operator" loading="lazy">
  <img src="../../screens/glance-night.png" width="560" alt="The wall display at night" loading="lazy">
</figure>

## The month

The gateway keeps its last 90 closed days. Under the receipt, the month shows one bar per day: red and downward where a day lost money, a gap where the gateway was off, and a total that is the sum of the receipts to the cent. Touch a day for its receipt, or download the days as CSV.

- A closed receipt keeps the figures it had when the day ended.
- A fully measured day with known rates shows import charges less export revenue, plus its share of the annual fixed charges.
- A partial bill states how many quarter hours had both a reading and a price.
- Day and Plan show how far forecast learning has come, up to 14 scored days. A scored receipt shows how often solar production and household load fell within the forecast range.

### Equal-service bill comparison

The month reports how many recorded meter days have an equal-service comparison: grid costs of the measured day against a replay with the same household demand and the same sunshine. Select a day to see its difference, including zero, or the first observation that prevented comparison.

A day qualifies on a fixed-load site, optionally with a controllable PV inverter that reports its available power. A stationary battery qualifies when both modelled AC flows match the measured storage flow and the plan at each reading. A charge point qualifies when it continuously reports a disconnected car and zero power. Both arms use the same inverter model.

Only differences larger than the measured replay error count toward the comparison total; grey bars fall within that error and red bars show losses. A separate battery margin shows grid charging and the import it displaced after storage losses, for cycles that return to their initial measured charge. It is never added to the comparison total.

<figure class="screens">
  <img src="../../screens/month.png" width="260" alt="January electricity cost for three fully priced days, with equivalent service verified on zero days" loading="lazy">
  <img src="../../screens/goals.png" width="260" alt="Plan: goals for the car and the hot water" loading="lazy">
  <img src="../../screens/record.png" width="260" alt="The completion code for an installer's order system, bound to an order number" loading="lazy">
</figure>

## Inspect a quarter hour

On a gateway with `[series]` configured, open **Day → Grid connection**. Choose a Berlin date and quarter hour to inspect a short spike, a measured zero or an interval with no readings. On the night of the autumn clock change, the UTC offset tells the two occurrences of the same local time apart.

The mean and range describe the readings received. A single observation can establish a peak but not how long it lasted. The JSON download covers up to 1,095 days (three years) of quarter-hour summaries; the latest quarter hour may still be in progress. `complete` means every requested point was retrieved; a partial file lists the failed points and keeps the successful reads. [Local power history](@/docs/api.md#local-power-history).

## Check a running gateway

**Setup** lists devices that need attention, including the connection meter. On the gateway's terminal, `hemsd doctor --config house.toml` reads the same device checks and tests pairing, the gateway clock and the connection. Supply the household credential through `HEMS_TOKEN` or `[api].token`, and add `--ca-cert hems.pem` for the gateway's self-signed HTTPS certificate.

**Meter history** appears in Setup when an older quarter hour awaits recalculation after a late observation; check again after the automatic maintenance. A busy history reader shows its own retry message. If inspection fails, check the gateway log. Recent quarter hours can come from live observations while older ones come from the store; this is expected.

## Commission a new gateway

1. Run `hemsd run --config house.toml` and open the printed HTTPS address.
2. Enter the gateway code, the three-phase fuse rating, the address of the connection meter (or of the inverter it belongs to) and the fixed tariff from the supply contract. The gateway finds the Modbus port and unit itself.
3. Optionally add a support contact for device faults.
4. Optionally select **Observe solar PV** or **Observe battery** and enter the commissioning dates and nameplate values. One hybrid inverter can be meter, PV and battery at once: leave the second address empty. These options run in [shadow mode](#observe-a-household) and require an independent site controller. A battery must report its state of charge. A verified inverter with active-power limiting can take part in the bill comparison when it also supplies the required telemetry.
5. Compare what Setup shows each device measuring with the device's own display, and answer what a device cannot tell, such as where its meter sits.

Setup confirms the installation once the meter and every selected device supply a measurement.

### Discover devices

Setup lists SHIP nodes (EEBUS devices) announcing themselves on the network, and SunSpec or [profiled](@/docs/devices.md#read-a-hybrid-inverter-through-a-profile) Modbus devices at addresses the installer enters. Each is marked as configured, found, or configured and not answering. Enter the Modbus unit and port when one gateway fronts several devices; leave them empty otherwise.

For a supported inverter with immediate controls, open **Review PV inverter**. Check the address, unit and proposed driver block against the inverter's label; Setup validates the block against the site's AC rating. Close the review to return to discovery, or choose **Apply and restart gateway** to activate it. Setup shows the result after reconnection. A changed or unreachable inverter, a startup failure or a missing first PV measurement restores the previous configuration. Use a persistent store so that the access code and gateway identity survive the restart. A read-only deployment can still review the exact change.

## The handover sheet

The handover sheet is one A4 page printed from **Setup**. It carries:

- the SKI (the EEBUS identity the Steuerbox pairs with) and the certificate fingerprint, as text and as QR codes;
- every controllable device with its § 14a group, its power and the minimum power it is owed during a reduction;
- a QR code that signs a phone in.

The sheet is a key and says so. **Issue a new access code** in Setup makes a lost sheet worthless.

### Completion code for the installer's order

Whoever ordered the installation receives a **completion code** on a separate view, so it never appears beside the household's sign-in code. The gateway signs, with the key the network operator paired with, which control box is paired and which devices are set up, bound to the order number. An order system can open the view with the number filled in, `https://<box>/#record=<order number>`, so nobody types it at the wall. The record downloads as a file, with a QR code as a shortcut. Anyone holding the gateway's SKI can [verify it](@/docs/api.md#a-commissioning-record-a-field-service-tool-can-verify).

## Observe a household

Shadow mode runs the gateway alongside an existing controller without controlling anything. Use it for a meter-only installation, or before taking over from another system.

First confirm which independent controller enforces the site's grid limits, and record its name at the top of the gateway configuration, before any TOML table:

```toml
mode = "shadow"
external_limit_controller = "Site PLC A"
```

Configure the connection meter. Shadow mode accepts SunSpec, register-map and EEBUS EV telemetry, and requires the SHIP listener and S2 control to be disabled. Run `hemsd run --check --config <file>` before startup. The page then shows **Observing**, Plan previews the decisions the gateway would take, and each receipt counts its observed quarter hours.

To hand over control, authorize the handover in **Setup**. The installer then has one hour to coordinate the release of the independent controller, commission the gateway's grid-limit inputs, remove `external_limit_controller` and restart in managed mode with the same site and store. You can revoke the authorization in Setup while the gateway observes. Setup names any missing meter readings or actuator control evidence. Handover is available for a metered fixed-load site, optionally with a confirmed SunSpec model 123 (immediate controls) inverter.

## Matter appliance power

The gateway can read the power of one Matter appliance, such as a washing machine, through a local Matter Server. The reading is diagnostic and carries no control authority.

Build with `cargo build -p hemsd --features matter`. Pair the appliance in your local Matter Server, select an endpoint that exposes Electrical Power Measurement, and add this section to the household configuration:

```toml
[matter]
name = "Washing machine"
fabric = "beef" # compressed fabric ID in hex
node = "a"      # node ID in hex (10 in decimal)
endpoint = 2    # endpoint ID in decimal
port = 5580
```

Take the node and endpoint from the controller's inventory. In the Matter Server dashboard, open the server details and copy **Compressed FabricId**, then convert that decimal number to hex: `python3 -c 'print(format(48879, "x"))'` prints `beef`. Keep the commissioner and its fabric storage on the gateway host. The gateway connects to the server's WebSocket API on IPv4 loopback and requires a server whose supported range includes API schema 11.

Check the configuration offline with `hemsd run --check --config PATH`, then read the appliance once:

```sh
hemsd matter-read --config PATH
```

Success prints one JSON observation. A numeric `watts` is a measurement; `null` with state `unknown` means the appliance responded without a value. A failed read exits non-zero and writes a diagnostic to stderr; check the commissioner address, compressed fabric ID, node and endpoint it names. Each attempt has an eight-second deadline. To exercise loss and recovery without an appliance, run `just matter-recovery` from the workspace root.

Start the gateway with `hemsd run --config PATH` and open **Setup → Matter appliance**. The gateway requests active power every 15 seconds.

| Shown | Meaning |
|---|---|
| a value | The device reported it. Zero means it reported zero; negative watts mean generation. |
| unknown | The device returned null. |
| stale | The device is unavailable, or the browser lost contact with the gateway. The last successful reading stays visible. |

The timestamp is when the gateway received the reading.

## Signing in, and the network it runs on

- **HTTPS on the household network by default.** The gateway issues its own certificate on first start and keeps it, so the fingerprint on the Setup view and the handover sheet stays the same after a restart. Plain HTTP on a network address is refused unless `[api] insecure_lan = true` is set, for a gateway behind a proxy that terminates TLS.
- **One sign-in.** The access code is exchanged once for a cookie no script on the page can read (`HttpOnly`, `SameSite=Strict`). A link with the code in its fragment signs in by scanning, and the code is then wiped from the address bar.
- **Nothing loaded from elsewhere.** The page loads no fonts, scripts or images from the internet, so it works with the internet connection down, which is when a household most wants to know what its gateway is doing.
- **An energy manager's credential does not open it.** An external manager may drive devices; it may not read the household's history.

## Try it without a box

```console
$ cargo run -p hemsd -- demo                  # http://127.0.0.1:8080
$ cargo run -p hemsd -- demo --day summer     # or deadline, shared, offline, autumn, capped
$ cargo run -p hemsd -- demo --days 30        # with a month of days before it
```

`demo` simulates one reference day minute by minute and serves the page on it, with a slider through the day. It listens on this machine only and asks for no credential, because it carries no household data and drives no device. `--days` adds up to 90 earlier days.
