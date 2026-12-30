# Changelog

All notable changes to ems. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/) — before 1.0, a minor version may
break anything, and says so here.

## [Unreleased]

## [0.24.0] — 2026-12-30

### Added

- `ControlEvent::clock_set`: a § 14a record lists each time the gateway's clock was set while it ran, and by how much.
- hemsd logs once when the gateway's clock was set, with the number of seconds.
- `cargo xtask check-clock` fails where a driver would be handed a moment made from the calendar clock alone.

### Changed

- **`ems-drv`: every `Driver` method takes `Now`**, calendar time for stamps and a steady time for deadlines, and `poll_deadline` returns `Steady`. `Now::simulated` makes one for a simulation. Both types live in `ems_core::clock`.
- **`ems-grid`: `EvidenceRecorder::observe` takes `Now`.**

### Fixed

- A gateway clock that is set forward no longer ends the § 14a failsafe or a limit early.
- A clock set during a reduction no longer stops the per-minute samples of the § 14a record or changes its recorded duration.
- A clock set either way no longer drops devices that answer, hides one that stopped, ends or stretches an override or an energy manager's request, raises a notification early, or drops a queued webhook event.

## [0.23.1] — 2026-12-30

### Changed

- Shorter field descriptions in the API contract and the day report's schema. No field changed.

### Fixed

- A gateway clock that is set back no longer delays the § 14a failsafe, the reported end of a limit or the heartbeat to a heat pump.

## [0.23.0] — 2026-12-30

### Added

- `operated_by` under `[site.declared.*]` and on `AssetMeta`: a heat pump or cooling unit that a landlord or contractor operates.
- § 14a over EEBUS reaches the heat pump: hemsd sends it the limit and the failsafe value as an LPC Energy Guard. The household page shows the limit and whether the heat pump confirmed it, and gives no tax advice.
- `others_kwp` under `[site.para9]`: plants of others on the same building or plot, which § 9 Abs. 3 EEG counts together. Setup asks for it, and the household page says when a cap rests on your own plants alone.
- The household load forecast weighs the last four weeks against days of the same type, and falls back to the last four days wherever those did better over two weeks. On 61 metered home-years it beats the best simple baseline of each home in 55.
- `hemsd forecast-score`: the load forecast against simple baselines on your own meter files.
- `[control] risk = "adaptive"`: plans against three weathers only while the car is short of time.
- `hemsd benchmark --feed-in-limit`, and `hemsd backtest` prints the mean, worst and best saving.
- `tools/flexmeasures/compare.py`: ems and FlexMeasures 1.2.2 on the same days. The interoperability guide shows three of them.
- emstest: `Steuerbox(feed_in=True)` for peers that need LPP beside LPC, `House.silence` and `House.answer` for a meter that stops answering. jEEBus 1.1.0 now gets a session; its row records that it falls back to the wrong failsafe value.

### Changed

- `ems-realtime`: `Tick` carries each heat pump's last direction (`thermal`), and `tick_with_refresh` takes the set of devices to tell again.
- **A day's saving settles every store on both sides**: battery, tank and the warmth in the walls, at the day's cheapest import price. Savings of earlier versions do not compare with these. `stored_eur` is negative where a household ends with more than it started with.
- § 14a groups heat pumps, and cooling units, per operator, as the Bundesnetzagentur reads Anlage 1 Ziff. 2.4.2. Two operators' 8 kW heat pumps keep 7.56 kW under one energy manager instead of 6.4 kW; two of 3 kW each are no controllable device. A site that names no operator is unchanged.
- `eebus` 0.22, `flexibility` 0.12, `chronix` 0.15, `openadr` 0.16, `modbus-kit` 0.4, `sunspec-kit` 0.5, `s2-kit` 0.9, `ocpp-kit` 0.14, `matter-kit` 0.6, `renewables` 0.5, `metering` 0.42, `eeg` 0.7, `abgaben` 0.5.
- hemsd copies a chronix 0.13 series store into the 0.15 format at its first start and loses no reading. An interrupted copy starts over.
- The weather forecast splits sunlight with DIRINT, and the roof and the windows share one sky.
- histd refuses a MiSpeL export with missing quarter hours (422) instead of settling an incomplete year.
- `hemsd risk` and `hemsd backtest` run their days in parallel.
- An override for an unknown device is 404, and a tariffd window out of range is 400.

### Fixed

- The planner no longer pays for heat in the walls in a season that needs no heating.
- The planner skips deciding between charging and discharging where wear already rules out doing both.
- A battery below its reserve gets a plan, and that plan brings it back.
- A grid limit that ends inside the horizon ends in the plan too, and the timed limits of a control box are recorded with their end.
- A § 14a limit reaches the charge point while the grid meter is silent.
- S2: an envelope without its mandatory range is refused, and sessions close when their manager's access is withdrawn or replaced.
- The EV driver reports a departure when a new device list no longer names the car.
- hemsd closes the days it missed while it was off, and counts energy by measured time rather than by ticks.
- One refused record no longer blocks the outbox, and one unreachable webhook no longer delays the others.
- histd: a control event sent twice is stored once, and an erasure notice that one subscriber cannot take does not hold up the rest.
- A simulated heat pump keeps cooling until told otherwise; it fell back to heating whenever no new command went out.
- A heat pump that turns between heating and cooling at the same power is told at once, and it keeps its direction through a pause.
- A device is told its setpoint again when its connection comes back.
- A device waiting for approval no longer keeps the control box out, nor holds up its timeouts or a shutdown. A control box that lost power frees its connection within a minute.
- A heat pump that hemsd connects to is no longer listed, or signed into the commissioning record, as a control box.
- Pairing errors show on the household page.

### Security

- A certificate that states the control box's SKI over another key is refused (`eebus` 0.22). Update before connecting a control box.
- A withdrawn or rotated access token stops working at once, open S2 sessions included.
- hemsd and the services drop TLS clients that connect and stay silent for 20 seconds.

## [0.22.0] — 2026-12-24

### Added

- EEG 2027 (BGBl. 2026 I Nr. 426): a roof commissioned from 2027 is capped at 50 % of its module capacity until the control test, and from 20 kW to below 100 kW for good (§ 9 Abs. 2, 2b). Arrays of different years are each capped by their own rule.
- `zero_feed_in` under `[site.para9]`: a declared Nulleinspeiseanlage (§ 9 Abs. 2c EEG 2027) exports nothing. Off by default.
- `hemsd simulate --commissioned DATE` and `--zero-feed-in`.
- `hemsd benchmark` scores the household forecast beside three baselines from `probcast` on the same days: weighted interval score, median error and band coverage. The JSON report has it under `forecast`.
- `just screenshots`: the household page at 1440×900 in light and dark, the same on every run.

### Changed

- § 51 EEG prices the negative quarter hours of a roof commissioned in 2027 to 2029. From 2030 the rule also needs an intraday reference price that is not defined yet, so those hours stay unpriced.
- The household page names the roof's own feed-in cap and its paragraph instead of a fixed 60 %.
- `ems-grid`: `StatutoryLimit` has a variant per rule with `fraction()` and `citation()`, `site_statutory_limit` answers for a whole site, and `Para51Gap::NoLaw` is `NotSettled`.
- The stack's current design. `rem` follows the reader's browser font size.
- `just site-build` fails on a stale `llms.txt` instead of rewriting it.

### Fixed

- The build requirements of `hemsd` and `ems-optimizer` name libclang, which HiGHS's bindings need.
- The database tests no longer leave a PostgreSQL container running: each test process holds a connection to a Ryuk reaper, which removes the server ten seconds after the last test, a killed run included. The server listens on loopback only.

## [0.21.0] — 2026-12-22

### Added

- `bemsd building`: a Mietshaus day: a 9 kW heat pump, six tenants' 11 kW wallboxes over OCPP 1.6J and 30 kWp behind one 63 A connection. From 18:00 to 20:00 a § 14a instruction holds the connection at the EMS minimum (18.06 kW) and the guard shares it each minute by tenancy priority. Each station is admitted by its own per-run password; one that does not confirm its profile is counted at its nameplate. The journal lists every limit by device id with time, value, reason and confirmation; `--json` prints the day.
- emstest fails a test whose limit no device took: `LostLimit`, `house.assert_limits_taken()`, `house.limit_import(kw, response=…, lasts=…)` and `box.watch(house)`, which records every limit the HEMS acknowledges. A `with` block and a fixture's household check it on exit, feed-in caps included. The response time defaults to 15 s (`et.RESPONSE_S`).
- `cargo xtask check-guard-inputs`: the guard and its allocator name no plan, forecast, desire, proposal or advice. A test plans from a corrupted observation while the meters say otherwise, and every command still holds the feed-in cap and the § 14a limit.
- The stack's look: every daemon serves `/stack.css`, `/ems.css` and `/icons.svg`, and its pages, the edge pages and the portal are built on the stack's tokens. `cargo xtask check-design` fails on a changed or unstamped copy, a remote load, a raw colour, a Tailwind palette colour, a raw duration or font size, or an inline accessible name. `just gallery` runs axe over every daemon page and the portal in light, dark and more contrast and writes a gallery, which CI keeps.
- `CLA.md`, `CONTRIBUTING.md` and a pull request template: contributions are licensed under the Platform Contributor License Agreement.

### Changed

- `eebus` 0.19: the Steuerbox and hemsd's EEBUS box build their guard from `FailsafeValues`, and every limit names its direction. hemsd always holds a failsafe, configured or the site's own § 14a minimum, and refuses to start on a `failsafe_kw` that is negative or not a number, or `failsafe_hours` outside 2 to 24.
- `abgaben` 0.3, `agentplane` 0.66, `cloudevents-kit` 0.3, `eeg` 0.6, `entsoe` 0.2, `flexibility` 0.10, `matter-kit` 0.5, `mbus-kit` 0.5, `metering` 0.40, `meterstore` 0.26, `ocpp-kit` 0.13. An M-Bus read the device leaves undetermined is a register error.
- `abgaben` 0.3: from 1 January 2027 a household's Stromsteuer is 0.1 ct/kWh [§ 16 Abs. 2 StromStG], passed and not yet promulgated, so a plan across New Year prices 00:00 1.52 ct/kWh cheaper, gross. The household page says the figure is reserved while a price uses it, unless `[tariff.levies] stromsteuer` sets one. `levy_reserved` in the home document names its `levy` (`stromsteuer` or `paragraph_19_strom_nev`).
- The portal's header and totals follow dark mode and more contrast.

### Fixed

- The first `just test` on a machine without the PostgreSQL image no longer loses the database tests to a race: a test process removed the shared container another had just created.

## [0.20.0] — 2026-12-15

### Added

- Homes on one dynamic tariff no longer all start in the same cheapest quarter hour: the planner adds a fixed per-home rank, keyed by the box's SHIP identity and weighted by `[control.preferences] stagger_eur_per_kwh` (default 1 ct/kWh, at most 10 ct), to the import price. Forty homes on one cheap window keep the street's peak below half of lockstep; the § 14a limit stays a constraint.
- emstest judges a feed-in cap on every physics step: `House(feed_in_cap_kw=…)` or `house.feed_in_cap_kw = …`, `house.breaches`, `house.assert_feed_in_cap_held()`. A `with` block and a fixture's household fail on any step past it. The suite against hemsd holds the § 9 cap through cloud edges and load changes.
- `emstest interop jeebus` and the `jeebus` fixture: jEEBus's Controllable System, built from v1.1.0 pinned by commit, as a second peer. Its row records that it gets no SHIP session: jEEBus offers only the CBC suite SHIP marks as mandatory, which the box's TLS does not implement. The device guide states the same limit for the gateway.

### Changed

- `agentplane` 0.65, `meterstore` 0.23, `flexibility` 0.9.
- `Preferences::objective` takes the stagger key; hemsd refuses to start on a negative, non-finite or too large preference.
- Peers run through testcontainers (`emstest[peers]`): ports on loopback only, the container removed when the run ends and by the reaper when a run is killed. Interop runs start with a `connection` step, and a peer without a session gets one row saying why. `just emstest-evcc` is now `just emstest-peer evcc`, and CI checks every peer.
- `just test` and CI run the suite with cargo-nextest, each test in its own process, and the doctests with `cargo test --doc`; install `cargo-nextest`. Dev and test builds keep line tables only, so backtraces keep their line numbers and the target directory stays small.

### Fixed

- `Steuerbox.failsafe()` right after `connect()` no longer raises "call limit() or clear() first" while the box's own opening limit write is still on its way; the values follow that write.
- `emstest interop --write` and `--check` exit 0 when the page records what the peer did, failures included, so CI checks a peer that fails a step.

## [0.19.0] — 2026-12-13

### Added

- `emstest interop evcc` and `just emstest-evcc`: evcc, pinned by digest, runs in a container in front of the simulated household and Steuerbox through five steps (limit, acknowledgement, expiry, failsafe values, a silent box). The [interoperability page](https://hupe1980.github.io/ems/docs/interop/) shows the result, and CI fails when evcc stops matching it. The `evcc` pytest fixture runs with `EMSTEST_PEERS=evcc`.
- The documentation site in German at `/de/`, with `hreflang` links between the two editions and a language switch. `llms.txt` is generated from the pages and lists both.
- The landing page shows the figures the build checks, the order of authority (guard, arbiter, planner) and the protocols ems speaks.

### Changed

- Code comments no longer cite internal decision labels, and `cargo xtask check-notes` fails on one.
- `eebus` 0.18 and `flexibility` 0.8. `Steuerbox.failsafe()` no longer needs a `limit()` first: without an acknowledged limit the box writes the one it holds, then the values. A changed value held by LPC's five minutes raises `ValueError` saying when it goes out, rather than timing out.
- `eeg` 0.5: the § 9 cap of a plant commissioned in 2023 to 2026 comes from `eeg::Plant::feed_in_cap`. A plant from 2027 keeps the 60 % of the law in force and gets no § 51 answer until the EEG 2027 is promulgated; `eeg` 0.5 would answer from the bill.
- `agentplane` 0.63: a strict replay compares the answer itself, so agentd's golden run is the journal alone, re-recorded with the answers in it.
- A SunSpec device without `manage_storage` names the setting when a command for it is refused.

### Fixed

- The simulated battery no longer reports kilowatts of charging into a full pack on a millisecond step, which let a HEMS see headroom that was not there.

## [0.18.0] — 2026-12-13

### Breaking changes

- `emstest`: `Steuerbox.failsafe()` returns once both values are in force on the HEMS, and raises `ValueError` before the HEMS has acknowledged a limit (LPC implementation guide §2.11). A value the HEMS already holds is not written again.
- `emstest`: a limit held past its timeout raises `ValueError` saying when it goes out and why (rate limit, refusal backoff or subscription grace). The box keeps it and writes it then. `next_write_in()` gives the seconds until the limit last required goes out; `MIN_WRITE_INTERVAL_S` is gone.

### Changed

- `eebus` 0.17: its Energy Guard owns the failsafe values and says when a held limit goes out, and emstest uses both instead of copying the guard's timing. An mDNS instance name with a dot is no longer cut at the dot.
- `flexibility` 0.7, on the same `eebus`.
- `emstest` denies `unsafe` code.

## [0.17.0] — 2026-12-12

### Breaking changes

- `ems-tariff`: the levies come from `abgaben` 0.2. `levies::Published` and `levies::PUBLISHED` are gone; `Levies::household`, `latest_published` and `published` cover 2023 to 2027. The 2027 Aufschlag für besondere Netznutzung (2,027 ct/kWh) is no longer marked as reserved: the operators' final grid tariffs include the federal grant it depended on.
- `ems-grid`: § 51 EEG on `eeg` 0.4. An exemption that cannot be decided is `Unknown`, never `Paid`. eeg 0.1 counted § 51a one calendar year too many.

### Added

- `emstest` on PyPI, a Python test kit for any home energy manager. It provides a SunSpec household (inverter, connection meter and battery) over Modbus TCP and a § 14a Steuerbox over EEBUS LPC. It comes with pytest fixtures, assertions that show their evidence, and `emstest house` for the desk. One abi3 wheel per platform, published by trusted publishing. `just emstest-ems` drives `hemsd` with it. [Testing with emstest](https://hupe1980.github.io/ems/docs/emstest/)
- `ems-drv` (feature `testing`): the SunSpec unit images the virtual house serves (`Unit`, `Refusal`, `signed`), and `point_offset`, which finds a point without panicking.

### Changed

- `chronix` 0.13. hemsd reads Arrow through `chronix::arrow` and no longer depends on `arrow` itself.

## [0.16.0] — 2026-12-11

### Breaking changes

- `[site] id` names the household. It is the site in every event, API answer, day report and `histd` submission, and replaces `[histd] site`. A gateway with `[histd]` or `[obsd]` configured does not start without it. `ems_core::SiteId` is a validated name (`SiteId::named`) and no longer a UUID.
- Webhook subscriptions take `filters`, the filter list of the CloudEvents Subscriptions API, in place of `types` and `subjects`.
- The box's API refuses a request body with a field it does not know. Only the browser's own push subscription may carry more.
- `dataschema` is the address of the schema of `data`, without a fragment, and `schemas/events/<type>.json` is that schema. OpenAPI describes the envelope.
- `ems-events`: the envelope runs on `cloudevents-kit`. `EnvelopeError::Refused` carries its `Refusal`; `NotJson`, `WrongSpecVersion`, `MissingAttribute` and `UnknownValue` are gone, as are `matches` and the `Event` fields the type decides. `Event::cloudevent` gives the event for filters and other bindings.
- `ems-grid`: `negative_prices` replaces `para51_applies_from`; `ems-tariff`: `FeedIn::para51` is a `Para51` (`Paid`, `ZeroedFrom`, `Unknown`).
- `ems-tariff`: the Tibber parser and `PriceBasis` are removed. `Source::requests` builds each publisher's requests.
- `POST /v1/commissioning/first-meter` takes `host` with an optional `port` and `unit` in place of `address`, and its review returns `readings` and `questions` in place of `device`. In `POST /v1/discover` the unit is found where it is left out; a device's `identity` lists what it `reads`.
- `[[drivers]] kind = "registers"`: `order = "little"` replaces the word formats `u32_swapped` and `s32_swapped`, and an unknown key is refused.
- `tariffd`: a source is `[sources.<name>]` with an optional `url` and `token`; `headers` is gone.

### Added

- Device profiles for KOSTAL PLENTICORE and Sungrow SH: one hybrid inverter is read as the grid connection, the roof and the battery without naming a register. Both rest on the manufacturer's document; neither has been recorded on a real device yet. They only read. [Devices guide](https://hupe1980.github.io/ems/docs/devices/#read-a-hybrid-inverter-through-a-profile)
- `hemsd device list` and `hemsd device read <IP>` name the known devices and print what one measures. `--record` writes the registers for a test, without the serial number or the address.
- First-run Setup needs an address and nothing else to recognise a device, accepts one hybrid inverter for meter, roof and battery, and shows live readings before anything is installed.
- Register maps read `f32` values and energy counters in both directions.
- `hemsd erase`: lists what a stopped box holds and, with `--yes`, erases the records, both measurement tiers, the installation journal and the previous configuration, and prints a receipt. It refuses while the gateway runs or the fleet is owed evidence. [Decommissioning](https://hupe1980.github.io/ems/docs/security/#decommissioning)
- `tariffd check` asks every configured source once and prints what it covers, or the publisher's reason and what to change.
- `hemsd run --check` and `hemsd doctor` name the date that is missing to price feed-in at negative spot prices.
- The household page says when a price uses the 2027 Aufschlag für besondere Netznutzung, which the grid operators published under reservation.
- SunSpec float models 111–113 and 211–214.

### Fixed

- A gateway reported its closed days under an identity it made up at each start, and `obsd` refused every one of them.
- A SunSpec point marked as not implemented, or with a missing or out-of-range scale factor, was read as a number. It is absent now, and no ceiling is sent to an inverter that does not state its scale.
- A hybrid SunSpec inverter configured for its roof reported the battery's state of charge as the roof's, and configured for its battery reported the inverter's power. Both at once are refused over SunSpec, where the two share one power.
- A vendor register driver that missed one answer never asked again until the connection dropped.
- A register holding the manufacturer's marker for "not available" was read as a number.
- Drivers of one device opened a connection each, which inverters that serve one client refuse. They share one.
- In dark mode the household page wrote white on light green buttons, and a disabled button looked like an enabled one.
- A misspelt field in a request was dropped and its default used: `minuts` gave an override the default length. `cargo xtask check-api` fails on a request body that would do so.
- A clock that steps forward no longer makes a healthy Modbus device stale.
- `tariffd` fetched no prices with the documented configuration. The ENTSO-E query names its document, zone and period; only the day-ahead auction is read; positions the publisher leaves out repeat the one before (curve type A03); prices are exact decimals.
- `ems-events`: an event with personal data and no `dataregulation` was accepted. The attribute is read as a list that has to name GDPR.
- Carbon intensity reaches into the planning horizon: the forecast continues the measurement.
- § 51 EEG follows the version of the plant's commissioning date (§ 100 EEG). Roofs commissioned before 25.02.2025 lost their tariff at negative prices once they had an intelligent metering system.

### Changed

- `ems-drv` and the simulated house take every SunSpec register map from `sunspec-kit`; the `sunspec` dependency is gone.
- `tariffd` answers from its cache while a publisher takes its time.
- metering 0.36, meterstore 0.22, modbus-kit 0.3, standardwebhooks 1.4, chronix 0.12.

## [0.15.0] — 2026-12-06

### Breaking changes

- `[site]` describes the roof as an inverter and its planes: `pv_ac_kw` and `pv_planes = [{ kwp, tilt_deg, azimuth_deg }]`, one to four planes. `pv_kwp`, `pv_tilt_deg` and `pv_azimuth_deg` are gone; no planes means no roof.
- `ems-forecast`: `PvPlant` (one inverter, one to four `Plane`s, validated at construction) replaces `ArrayModel`. `PvPlant::ac_power(sun, ghi, ambient_c)` takes the global horizontal irradiance. `SunPosition` is renewables'. `plane_of_array`, `cos_incidence`, `erbs_diffuse_fraction`, `inverter_efficiency` and `SOLAR_CONSTANT_W_PER_M2` are removed.
- `ems-drv`: `frame::Request::read` and `Request::write` return `Result` and refuse a read of more than 125 registers, a write of more than 123, or a range past address 65535 (`FrameError::Invalid`), where they used to clamp. `frame::decode` takes the request it answers and reports a stale or foreign reply as `Decoded::Discarded`. A write echo naming other registers is `Malformed`.
- The CloudEvents envelope moved from `ems_service::envelope` to `ems_events::envelope` (feature `envelope`). `Event::parse` takes any `Catalogued` type, and `EnvelopeError` names the expected type by its wire name. `SITE_ERASED` moved to `histd::erasure`; `ROLE_EVENTS` is gone.

### Added

- `ems-service` is published again, with `examples/minimal.rs` and the guide [Writing a service on the shell](https://hupe1980.github.io/ems/docs/service-shell/).
- `ems-events` feature `envelope`: receivers build and read EMS events with the senders' code.
- hemsd logs why a serial meter went stale, once per change: no answer, or why the bytes that came were refused (CRC, noise, another unit). [Devices guide](https://hupe1980.github.io/ems/docs/devices/#commission-a-serial-grid-meter)
- `cargo xtask check-manifests` fails on a PEM private key or a stack URN in a published crate.

### Changed

- The PV forecast runs on renewables 0.4: NREL SPA with refraction as the quarter-hour mean (the sunrise and sunset slots carry their sunlit share), Erbs, Perez, a physical incidence-angle modifier, Faiman cell temperature, PVWatts DC losses and inverter. The planes of a plant share the inverter, so an east–west roof clips on their sum. Reference-day production moves by −1.9 % to +1.4 %.
- Modbus framing runs on modbus-kit 0.2 (sans-I/O, `no_std`): `ems-drv`'s TCP framing and RTU bridge, and hemsd's simulated devices and serial peers. tokio-modbus is no longer a dependency.
- agentplane 0.62, flexibility 0.6. cemsd's VTN runs on openadr 0.14, which refuses a programme in OpenADR 3.0 form (`payloadDescriptors`) when read, naming the 1.1.0 keys.

## [0.14.0] — 2026-12-04

### Breaking changes

- OpenADR 3 **1.1.0** (`openadr` 0.13, `flexibility` 0.5), a hard cut: cemsd's VTN serves `/openadr3/1.1.0`, and business logic creates the VEN with `VenRequest::for_client`. TLS runs on aws-lc-rs.
- Metrics carry the platform prefix `ems_` (OPS-1): `ems_http_requests_total`, `ems_http_server_request_duration_seconds`, `ems_db_pool_*` and `ems_control_box_needs_attention`. `publish_gauge` adds the prefix itself. Update dashboards and alerts.

### Added

- `[service].operations`: `/livez`, `/readyz`, `/version` and `/metrics` on their own plain-HTTP listener, and no longer on the public port (OPS-1). The fleet examples set it to the API port plus one.
- `just restore-drill`, also a CI job: dump histd, erase a household, restore the dump, and check that the next start erases it again from the journal.
- `agentd` carries a golden run: a recorded review journal and its answers, replayed strictly on every test run. `AGENTD_BLESS_GOLDEN=1` re-records it.
- `histd` erases a household's record: `POST /v1/sites/{site}/erasure`, operators only (`hems.erasure.write`). Quarter hours and registers recorded so far are deleted; the § 14a control events stay until they expire. The answer and the signed CloudEvent `de.ems.site.erased` to each `[[erasure.subscribers]]` carry the stack's `erasure@1` notice. Erasures are journaled outside the database (`[erasure].journal`) and re-applied on every start, so a restored backup is erased again.

## [0.13.0] — 2026-12-01

### Breaking changes

- `ems_flex::envelope_steps` reads a PEBC envelope through `flexibility::s2::limits` (flexibility 0.4). An element that is not whole watts, or whose lower limit is above its upper, is `InstructError::Unrepresentable`. The session refuses it with `INVALID_CONTENT` (`check_envelopes`); before, it answered `ACCEPTED` and the control loop dropped the envelope.

### Added

- `ems-core` feature `flexibility` (also on `ems-drv`): exact conversions between `Power` and `flexibility::Power`, which shares the sign. `Power::whole_watts(Rounding)` rounds only as named; `UnitError::NotWholeWatts` refuses the rest.

### Changed

- `Measurement::power` documents its sign.
- hemsd's simulated Steuerbox holds its § 14a reduction as a `flexibility::Limit` and writes it through `flexibility::eebus::write`.

## [0.12.0] — 2026-11-30

### Breaking changes

- `ems_flex::Session` runs on s2-kit's `RmSession`, which owns the handshake, acknowledgements, validation and the execution-time schedule. `open`, `on_text` and `on_message` take `now`; `poll_transmit` returns encoded `Outgoing` frames; `poll_timeout`, `on_timeout` and `transport_closed` are new; `SessionState` and `CloseReason` are s2-kit's; `SessionEvent::Refused` carries the diagnostic and `SessionEvent::Noted` reports protocol trouble.
- `ems_flex::envelope_interval` and `envelope_command` take `now`. `envelope_now` is gone; `envelope_steps` returns every step with its interval.
- `ems_drv::mbus::HeatMeter` drives mbus-kit's `Readout`: `readout()`, then `delivered_wh` over every telegram or `explain(outcome)`. `requests` is gone.
- `SlotPlan::grid`: the net exchange the plan expects at the connection point (import positive, serde default `None`). `ems-optimizer` sets it.

### Added

- `hemsd benchmark` replays a [SMART-HEMS-Benchmark](https://github.com/SMART-HEMS-Benchmark/smart-hems-benchmark) scenario through the gateway's planner and compares grid only, PV only, self-consumption, ems and, with `--perfect-foresight`, the bound. It infers and reports the series unit and UTC offset, refuses inconsistent series, and `--dispatch` writes ems's quarter hours.
- `ems_forecast::Nowcast` blends the last hour's clear-sky index into the next hours of the PV forecast. The gateway, the reference days and `hemsd benchmark` plan with it.
- The S2 Resource Manager offers S2 JSON `v1.0.0` beside `0.0.2-beta`, answers an undecodable frame with a `ReceptionStatus`, and refuses an unoffered control type (`S2-RMD-001`) while keeping the session open.
- The heat meter repeats an unanswered request up to three times and follows up to four telegrams.
- `ems-drv` reads SunSpec model 124's `ChaState` as a battery's state of charge where model 802 is absent; a device with 124 and no inverter model is a battery.
- `ems-drv` re-exports the `ems-core` and `time` types its API uses.
- `ems_drv::testing::FakeSunSpec` (feature `testing`), a SunSpec device double that records every function code.

### Changed

- The arbiter holds a battery's tracked plan energy to the plan's grid figure: a charge planned into a surplus does not buy the shortfall at that slot's price, and a discharge planned for the house does not export. The rule only narrows what tracking asks for; the guard bounds the result.
- hemsd starts a scheduled S2 instruction when it is due rather than at the next report tick.
- `ems-core`, `ems-grid` and `ems-drv` declare MSRV 1.89, checked by the `drivers` CI job.
- s2-kit 0.8 and mbus-kit 0.4.

### Fixed

- A PEBC envelope with several elements was held at its first element. hemsd follows it step by step within the instruction's lease and stops bounding the asset after the last step.
- An appliance's S2 status could go out as `EXECUTING` without `progress` (`S2-PPBC-005`).
- A wall clock that stepped back stalled every Modbus driver for the length of the step and kept a silent device's link Up. The drivers rebase their deadlines on a step, and hemsd wakes each Modbus driver at least once a second.
- hemsd retried a TCP device that accepts a connection and closes it at once every second, for ever. The backoff resets only after the device has sent something.

## [0.11.0] — 2026-11-29

### Breaking changes

- `ems-service` is no longer published. It is the daemon shell, and only the EMS daemons use it. Versions up to 0.10.0 stay on crates.io.
- `ems-events` is now the catalogue only. It has no dependencies with default features, is `no_std` and declares MSRV 1.85. The CloudEvents envelope and Standard Webhooks signing moved to `ems_service::{envelope, webhook}`. There is no re-export.
- Catalogue types are `ems_events::EventType` values that only the catalogue can construct. Each one carries its `dataschema` URI, data classification and GDPR category. `is_known` is gone; use `str::parse::<EventType>()`.
- The catalogue lists the 12 types EMS sends. The 18 types that had no sender are removed. `cargo xtask check-events` now fails on a catalogued type with no sender outside integration tests.
- Every event now carries `partitionkey` (the site), `dataclassification`, and for personal data `dataregulation: GDPR` and `datacategory`. These are taken from the catalogue. `dataschema` is required, and `time` is UTC. Receivers refuse a missing or unrecognised value, a different schema and a missing partition key. `obsd` also refuses a partition key that is not the signing site's.
- `schemas/events/` publishes a closed schema for all 12 types, including the fleet reports `de.ems.site.day.reported` and `de.ems.site.departure.rehearsed`. `platform.toml` lists them all.

### Added

- Every MCP tool declares its autonomy level in `_meta["x-mcp"].level` (the stack's AUT-1), with a `readOnlyHint` that agrees. All 20 tools across `agentd`, `fleetd`, `forecastd`, `histd`, `obsd` and `tariffd` are `read`, and there is no `act` level. A daemon refuses to mount its MCP surface when a tool declares no level or a contradicting hint. The conformance probe checks the level of every listed tool.

### Security

- `curve25519-dalek` 5.1.0 (RUSTSEC-2026-0620, the AVX-512 scalar multiplication backend).

### Changed

- `AGENTS.md` and `SECURITY.md` at the repository root: how to build and test, the stack rules an agent follows, what it must never touch, and how to report a vulnerability.
- `opcua-kit` and `meterstore` are required by caret rather than exact version.
- `eebus` 0.16. A § 14a or § 9 limit reaches the guard as the exact decimal the Energy Guard wrote: 4200.5 W stays 4200.5 W, with no `f64` rounding on the way in. Logged limit values print exactly. Partial SPINE notifications are merged onto the driver's own snapshot as before. Disconnect handling is unchanged, because the Controllable System's failsafe runs off the stopped heartbeat.
- `s2-kit` 0.7. The S2 session, descriptions and instructions are unchanged. ems already reads a `3_PHASE_SYMMETRIC` value as the total over three phases, which is how s2-kit now defines it (S2 erratum E32). ems uses neither `Explanation::electric_power` nor `Steps`, whose meaning changed.
- `metering` 0.29, `meterstore` 0.21 and `ocpp-kit` 0.9. metering and meterstore moved from `time` to `jiff`. ems still speaks `time`, and `ems_core::calendar` is the single place where instants and dates convert between the two. The conversion is exact to the nanosecond.
- The § 14a minimum power the guard grants is now whole watts rounded **up**, because it is a guaranteed minimum `[BK6-22-300 A1 4.5]`: 0.4 × 20.001 kW is 8 000.4 W and grants 8 001 W, never 8 000.
- Energy-sharing credits use `metering`'s exact intermediates for each quarter hour and its window, with the quantity rounding (each nominal share cut to six decimals, then capped at consumption).
- OCPP instants reach the departure evidence exactly. They were truncated to whole seconds before.
- The optional industrial OpenADR simulation uses `openadr` 0.11, required by caret. Report values are exact decimals: a fractional kWh reading such as 285.001 reads back exactly, with no arbitrary-precision JSON needed. The simulation uses `openadr::model::Decimal` and no longer depends on `rust_decimal` directly. Its receipts are unchanged.

## [0.10.0] — 2026-11-28

### Breaking changes

- Gateway and collector webhook keys must use `whsec_` followed by standard Base64 encoding 24–64 random bytes. Replace literal keys on both ends and remove `webhook_tolerance_s`. The Standard Webhooks SDK enforces a five-minute window.
- The fleet update schema requires a fresh development database and site enrolment.

### Added

- Household Setup commissions SunSpec model 203 meters over RS-485 and reads cumulative thermal Wh from a wired M-Bus heat meter. Setup and doctor flag silent, unexpected and unusable replies.
- Industrial sites can commission a pinned OPC UA import register and compare exact Wh against independent quarter-hour closes in JSON or offline HTML.
- The operator desk shows up to 90 days of import and export, gateway freshness and staged update results. Households can inspect missing days, peak readings and EV departure receipts.
- `hemsd winter-day` follows storage, heating and EV charging across a metered winter day. `house --keep-history` retains the gateway ledger and `simulate --site-from` reuses the installed inventory.
- Releases include gateway and tariff OCI images, architecture-specific conformance receipts, and ten downloadable CloudEvents schemas. `just interfaces` exercises REST, CloudEvents, signed webhooks and MCP.

### Changed

- Local power history uses Chronix 0.11 and reopens 0.10 directories in place. On Chronix 0.9, export historical readings before configuring a fresh series directory. Keep the separate redb ledger.
- The wired heat-meter driver uses mbus-kit 0.2.0. Gateway events identify their versioned payload schema in `dataschema`.

### Fixed

- Commissioning keeps the language switch and meter identity within a 320-pixel viewport.
- Gateway sign-in restores the requested view. Losing access to a departure receipt preserves visible energy history.
- EV planning accounts for midnight departures and complete charging quarters. The gateway checks write acknowledgements, and the simulated outlet accounts for partial-interval charging.
- A full heat-pump request permits full output. The tank distinguishes unmet hot-water demand from standing losses.
- `hemsd simulate --json --store` keeps diagnostics on stderr. Enabling the example levy or Modul 3 tables preserves the feed-in rate and standing charge.

## [0.9.0] — 2026-11-24

### Added

- Households can sign in through OIDC to compare 7 or 30 calendar days of import, export and generation. The portal distinguishes missing reports from measured zeroes and shows the latest simulated EV departure receipt.
- Operators can search and filter the fleet desk, check gateway and feeder freshness independently and load one site's check-in history.
- The building simulator compares two OCPP charging stations with a KNX feeder meter and reserves heating capacity using BACnet/IP zone readings. Its replays cover station reconnects, sensor faults and incomplete tenant readings.
- `hemsd ev-departure` rehearses an OCPP charging interruption and reconciles outlet delivery with SunSpec whole-house import. `hemsd house --run --manage-storage` exercises battery setpoints, measured AC power and timed release.
- `cemsd reconcile --format html` produces an offline interval review with links to meter exceptions and explicit offsets for the repeated Berlin hour.

### Changed

- Household cold starts use a project-owned synthetic demand profile in place of the bundled BDEW H25 table.
- Day and Month show savings only for comparable service and expose comparison coverage. Daily bills require a unique priced reading for every quarter. Setup shows the signed unit price and UTC offset for the active contract.
- SunSpec meters of types 201–204 report import and export. The driver checks write acknowledgements and rediscovers inverter controls after reconnecting. Gateway readiness follows the Steuerbox connection.

## [0.8.0] — 2026-11-23

### Added

- Household Setup commissions a SunSpec connection meter, observed PV and storage, and a fixed or signed tariff. `hemsd doctor` reports device, pairing and history status.
- Household Plan previews goal costs, checks the quote on confirmation and recovers an interrupted save. Shadow mode compares measured bills and modelled savings at equal service. Replay includes heat missing at its deadline.
- Household power history shows quarter-hour ranges and sample counts. Exports flag missing device histories. Webhooks report grid limits, device loss and failsafe recovery.
- The optional Matter appliance reader observes power through a local Matter Server. `histd` uses per-site MeterStore market bindings for register ingestion, settlement and export.
- `bemsd` replays a charging reduction across two simulated OCPP stations and compares community electricity allocations across the repeated autumn hour.
- `cemsd` compares battery dispatch times, reconciles meter traces and optionally rehearses OpenADR requests and cancellations over loopback.
- The site offers solar EV charging and industrial peak simulations. Both use build-time results from the native Rust models. The shared industrial replay is available through the `ems-sim` crate’s `peak` feature.
- Linux release archives and dependency inventories are available for all three edge daemons.

### Changed — breaking

- Household history uses Chronix 0.10 integer sample counts. For a gateway with an existing 0.9 tier, export the history and start with a fresh Chronix directory. Keep the separate redb store.

- Local diagnostic power history starts a new trace in 0.8. Cached readings from earlier control ticks cannot supply fresh-observation counts. Export any older diagnostic history before updating.
- Historian register submissions carry a stable source revision per quarter. Identical retries return 204, conflicting retries return 409 atomically, and settlement returns the effective RFC 3339 cutoff for a repeatable register read.

- MiSpeL registers retain measured energy when wholesale or EEG support prices are missing. Settlement reports the exported quarter that needs a price.
- S2 battery discharge factors now run from maximum discharge at 0 to idle at 1. EV mode factors use the charging point’s advertised minimum and maximum power. A manager receives a terminal abort if its instruction conflicts with a saved household goal or the device cannot follow it.
- The home API and day history now use the same receipt with whole cents and watt-hours. Measured charges and modelled savings have separate totals.
- In the home API, a saved goal persists in the response when device telemetry is missing. Its feasibility assessment can be null.
- Environment variables take the `EMS_` prefix: `EMS_<SERVICE>_*` for every
  service (`EMS_HEMSD_*` included) and `EMS_TEST_POSTGRES` for the test suite.
  `HEMS_TOKEN`, `HEMS_STORE` and `HEMS_API_TOKEN` belong to hemsd and keep theirs.
- Releases are titled `ems <version>`.

## [0.7.0] — 2026-11-22

The project is **ems**: the workspace of grid rules, guard, planner, simulator
and protocols that **hems**, the household product, is built on — and that a
building product can be.

### Changed — breaking

- The crates are `ems-*`: `ems-core`, `ems-device`, `ems-drv`, `ems-events`,
  `ems-flex`, `ems-forecast`, `ems-grid`, `ems-optimizer`, `ems-realtime`,
  `ems-service`, `ems-sim` and `ems-tariff` replace their `hems-*` names, with
  no other change. The `hems-*` crates stay at 0.6.0.
- Event types are `de.ems.*` and an event's source is `ems://sites/<site>`.
- The repository is `hupe1980/ems` and the documentation
  `hupe1980.github.io/ems`. `hemsd` keeps its name.

### Security

- `url` 2.5.9 (RUSTSEC-2026-0592: a stack overflow in `Url::origin()` on
  nested `blob:` URLs).

## [0.6.0] — 2026-11-21

The box talks to other systems, lets a household price a goal before setting
it, and its battery loses what was measured.

### Added

- **Events out.** The box tells the systems a household names — Home
  Assistant, Node-RED, an installer — what it tells the household: a § 14a
  reduction begins or ends, failsafe, a goal at risk, a device not following,
  the closed day. CloudEvents 1.0, signed per Standard Webhooks with a `whsec_`
  secret shown once; retried with the same id for 24 hours; to private
  addresses, or public ones over HTTPS when the household says so.
  `GET/POST /v1/subscriptions`, `POST /v1/subscriptions/{id}/revoke|test`,
  `GET /v1/deliveries`, *Other systems* on Setup, a `webhooks` section in the
  contract, a Home Assistant automation in the docs. New catalogue types
  `de.hems.site.day.closed`, `de.hems.site.goal.at-risk`,
  `de.hems.device.deviation.detected`, `de.hems.test.ping`.
- `hemsd house --run`: the virtual house and the box that manages it in one
  command. The house answers for its day's prices and sky as `tariffd` and
  `forecastd` would, so the box plans.
- `GET /openapi.json`: the box serves its own contract.
- **What a goal costs, before it is set.** `POST /v1/goals/{asset}/quote`
  solves the plan in force again with the proposed goal and answers the
  verdict and `extra_eur`; the goal card shows it on release, and only *Set*
  commits.
- **The plan in sentences.** Under the Plan strip: each device's next run
  (*the car charges 21:00–01:00*) and the export-or-store decision with both
  prices (*a kilowatt-hour in the battery is worth 43 ct to you now; exported
  it earns 8 ct*), from `/v1/home`'s new `worth`.
- During a § 14a reduction, Now shows each device's share of the budget, and
  `/v1/home`'s `reduction.budget_kw` says what was shared.

### Changed — breaking

- Every refusal under `/v1/` is an RFC 9457 problem document
  (`application/problem+json`), with a `type` per status on the API page.
- `DELETE /v1/pairing/{ski}` answers `204`, or `404` for a control box that is
  not trusted; `DELETE /v1/overrides` answers `404` when none is in force.
- `/s2/{asset}` takes `GET` only.
- `hems-sim`'s `BatterySim` has a part-load converter (`no_load_loss`,
  `proportional_loss`, `cell_efficiency`) in place of `efficiency_charge` and
  `efficiency_discharge`.

### Changed

- A notification opens Plan for a goal at risk and Setup for failsafe.
- **The battery loses what was measured.** `hems-sim`'s converter follows
  HTW Berlin's published part-load curve (30 W no-load, 2 % proportional, cells
  √0.95, 8 W standby), and the planner — on the reference days and on the box —
  prices storage at a 400-W night discharge rather than the rated 95 %. Every
  reference day moved: the January day saves €1,10, €0,83 of it on the bill.

### Fixed

- A device whose driver refuses every command — a SunSpec battery — was
  still planned as a store.
- `hemsd house` ignored `SIGTERM`.

## [0.5.0] — 2026-11-21

Three sibling crates move, and one of them closes a defect on the § 14a link.

### Changed — breaking

- `hems-drv` re-exports `eebus` 0.13: `LimitWrite::watts` is a method, a
  limit and the failsafe value are the exact `ScaledNumber` the Steuerbox
  sent, and `require` returns a `Result`.

### Changed

- `eebus` 0.13.1: limits are written and read to three decimals rather than
  whole watts; a limit the virtual house's Steuerbox could not write is
  logged rather than recorded as sent.
- `metering` 0.26: MiSpeL's effect date, consent deadline and state-aid month
  come from `metering::eeg::mispel::geltung`, and a Pauschal year's limits
  from the figures `metering` applies.
- `chronix` 0.9: one time library (`jiff`); `chrono-tz` and RUSTSEC-2026-0555
  are gone from the tree.

### Fixed

- The box's SHIP session could lose an incoming SPINE datagram — possibly the
  Steuerbox's limit write — when its failsafe deadline fired while a reply
  waited on a peer that had stopped reading. `eebus` 0.13.1 makes `recv`
  cancel-safe, and hems requires it.

## [0.4.0] — 2026-11-20

The box speaks first: it notifies, hangs on a wall, hands over on paper, and
runs against a house on the real protocols without hardware.

### Added

- **A virtual house** — `hemsd house` (feature `house`): a SunSpec inverter,
  meter and battery over Modbus TCP from `tokio-modbus`'s server and a
  Steuerbox over EEBUS, on a reference day's weather and load, managed by an
  ordinary `hemsd run`. It writes the configuration to run against it.
- **The API as a contract** — `services/hemsd/openapi.json` (OpenAPI 3.1,
  generated from the handlers' types), `hemsd openapi`, and
  `cargo xtask check-api`, which fails when the API and the contract differ.
- **Notifications from the box** — Web Push to a home-screen page (Declarative
  Web Push on iOS 18.4+, a small service worker elsewhere) for four occasions:
  a § 14a reduction begins or ends, a goal turns *tight* or *impossible*, a
  device stops following for ten minutes, failsafe. One switch each, quiet
  hours, the sentence only, encrypted (RFC 8291) and signed (RFC 8292) by the
  box. `GET/POST/DELETE /v1/push`, `POST /v1/push/test`.
- **A hot-water goal** — *50 °C by 18:00*, answered like the car's, with the
  temperature that is reachable when the goal is not.
- **The month** — the box keeps its last ninety closed days in whole cents;
  `GET /v1/days`, `GET /v1/days.csv`, a month under the receipt whose total is
  the sum of its days. `hemsd demo --days N`.
- **A wall display** — `#glance`: the Now view for a tablet, screen kept awake,
  a dark face at night.
- **The handover sheet** — `GET /v1/handover` and `GET /v1/qr/{ski,fingerprint,signin}`:
  one A4 page with the SHIP pairing QR, every § 14a device with its group and
  minimum, and a QR code that signs a phone in. `POST /v1/token` issues a new
  access code and invalidates the old one.
- **A commissioning record** — `GET /v1/commissioning?reference=…`: what is
  paired and set up, as a JWS signed with the box's SHIP key and bound to an
  order's reference, for a field-service tool to scan
  (`GET /v1/qr/commissioning`) or fetch and verify.
- **Devices found on the network** — `POST /v1/discover`: SHIP nodes over mDNS
  and a SunSpec probe of named private addresses.
- **`GET /v1/trust`** — whether the box kept its identity over a restart, and
  whether its control box is paired, heard from, silent or in failsafe.
- The expected electricity bill of the plan, on the Plan view (`ahead` in
  `/v1/home`); a waiting device says until when and at what price.

### Changed — breaking

- Goals are set per device: `PUT/DELETE /v1/goals/{asset}` replaces
  `/v1/goals/car`. Goals survive a restart.
- `/v1/home` takes the household's credential only; `plan_cost_eur` is gone.
- `/v1/status` no longer carries `plan_baseline_eur`.
- `hems-tariff`: `Levies::household(year)` and `Levies::latest_published(year)`
  replace `household_2026()` and `Default`; `Tariff` carries `levies_by_year`;
  the § 19 levy's wire name is `paragraph_19_strom_nev`.
- `hemsd`: optional `[tariff.levies]` overrides a published figure from the
  supplier's price sheet.
- `/v1/home`'s `receipt` says whether the day was `priced`.

### Fixed

- A daemon serving plain HTTP stopped after its shutdown grace period —
  twenty seconds after starting.
- The SunSpec driver wrote the production ceiling three registers too low in
  model 123, onto the register that disconnects an inverter.
- A SunSpec model longer than 125 registers (the DER models) was requested in
  one read, cut short and never decoded; it is now read in pieces.
- The production ceiling ignored the device's `WMaxLimPct_SF` scale factor.
- A SunSpec battery was announced as controllable though standard SunSpec has
  no storage setpoint: every command was refused and logged each second. It is
  now shown as *not connected*, and a refusal is logged once.
- Once a Steuerbox's connection closed, nothing told the § 14a driver that
  time was passing: the box never reached failsafe and a limit never expired.
- **The levies were the 2024 figures under a 2026 name** — KWKG 0,28, § 19
  StromNEV 0,64, Offshore 0,65 ct/kWh, with no way to override them. They are
  now a dated table of the published figures for 2025 to 2027, each quarter
  hour is priced on its own year's, and a box in a year nobody has published
  yet says which year it is pricing on. Every euro a box reported for 2026 was
  1,38 ct/kWh net too low on imported energy; the reference days moved with it
  (the January day: bill €20,64, saved €1,12).
- The default Konzessionsabgabe was 1,66 ct/kWh, which is no band of § 2 KAV;
  it is 1,59.
- The plan priced the house without hems with a thermostat that switched once
  per quarter hour, which made the unmanaged day look several times dearer
  than the day report measured it. Both plan costs now also charge what the
  horizon borrowed from the battery and the tank.
- The receipt's lines did not add up to the cost of the day: what the day left
  in or took from the stores is now a line of its own.
- A running box printed €0.00 on a receipt it had no prices for; it now prints
  energy and the § 14a lines only.
- `hemsd demo` on a network address simulated a whole day before refusing.
- A lower-case fingerprint was dropped from the SHIP pairing QR.
- Signing out from the page did not end the session.

### Security

- An energy manager's credential could read `/v1/home`.
- Approving, refusing and forgetting a control box are logged with who did it.

### Known limitations

- A device whose driver refuses every command — a SunSpec battery — is shown
  as *not connected* but still planned as a store, so the plan prices energy
  that will not be there.
- On a running box the month and the receipt show energy and the § 14a lines,
  not euros: pricing a day against the same house without hems runs only in
  a replay.
- Notifications are tested against RFC 8291's own vector and a local endpoint,
  not yet against a browser vendor's push service.

## [0.3.0] — 2026-11-18

The first published release: the box can be looked at, paired, and tried without
hardware.

### Added

- **The household page**, served by `hemsd` itself in German and English: what
  the house draws and why in one sentence, the cheap hours ahead, the car, every
  device with its reason, the plan for two days, a receipt for the day against
  the same house without hems, and pairing a Steuerbox. Plain HTML, CSS and
  JavaScript compiled into the binary; it loads nothing from the internet.
- **`GET /v1/home`** — the page's one document, built by the same function for a
  running box and a replay.
- **Car goals** — `PUT /v1/goals/car` (`target_soc`, `by_minute`), answered
  *met / feasible / tight / impossible* at once from the planner's own session
  model; the planner plans to the goal.
- **Sign-in for browsers** — `POST /v1/session` exchanges the household's token
  for an `HttpOnly`, `SameSite=Strict` cookie; a manager's token cannot sign in.
- **HTTPS on the box** — on by default whenever `hemsd` listens off loopback, with
  a self-signed certificate it issues once and keeps; `[api] tls`,
  `[api] insecure_lan`. S2 managers connect over `wss://`.
- **`hemsd demo`** — a reference day simulated through the real guard, arbiter
  and planner, served minute by minute through the household page.
- **`xtask/media.mjs`** — screenshots and a captioned walkthrough film of the real
  page, through the Chrome on the machine.
- **A cold box no worse than none** — BDEW's H25 profile as the load prior a new
  box starts from, scaled by `[site] household_kwh_per_year` or its first day;
  the cold January reference day now saves €0,50 where it lost €1,75.
- **MiSpeL in force** — the Festlegung of 01.10.2026 (in effect 21.10.2026),
  its consent period and Pauschaloption gate, settled through
  `metering::eeg::mispel` and held to the regulator's worked examples.
- **`cargo xtask check-actions`** — every GitHub Action pinned by commit.
- `THREAT_MODEL.md` — the system-level threat model.

### Changed — breaking

- MSRV **1.99**.
- `hemsd` refuses to listen off loopback in plain HTTP unless
  `[api] insecure_lan = true`.
- `histd`: each `[mispel.site]` needs `assigned_from`; a mid-month switch of an
  existing plant is refused. `hems-grid::mispel::RuleSet` has only the adopted
  Festlegung, and `effective_from` is a date.
- `hems-grid::modul3::Modul3Calendar::new` is fallible; `Transcription::calendar`
  returns a `TranscriptionError`.
- A static § 42c key is applied as a six-place Aufteilungsfaktor, rounded down.
- `hems-realtime::GuardConfig` names its default `Verursachungsregel`
  (`SteuVeZuletzt`); `metering`'s § 14a presumption is named, not defaulted.
- Upgraded: `agentplane` 0.61, `metering` 0.25, `eebus` 0.11, `chronix` 0.8 (a
  new on-disk format: a 0.7 series directory is refused), `s2-kit` 0.4,
  `rmcp` 3.11, `toml` 1.

### Fixed

- The box kept its SHIP key but re-issued its certificate on every start, so its
  fingerprint changed with each reboot; the certificate is now kept.
- A manager's name could forge an audit line; names are restricted to letters,
  digits, `-`, `_` and `.`.

### Security

- An energy manager's credential could reach the household's own routes: it
  could approve its own control box in place of the network operator's, forget
  the real one, manage other managers and set the car goal. `/v1/pairing`,
  `/v1/managers`, `/v1/goals` and `/v1/series` now take the household's
  credential only.
- `rmcp` 3.11 (RUSTSEC-2026-0457, -0461) and `ctutils` 0.4.8 (RUSTSEC-2026-0385).
- Every override and S2 instruction is logged with the credential that made it.

[Unreleased]: https://github.com/hupe1980/ems/compare/v0.23.1...HEAD
[0.23.1]: https://github.com/hupe1980/ems/compare/v0.23.0...v0.23.1
[0.23.0]: https://github.com/hupe1980/ems/compare/v0.22.0...v0.23.0
[0.22.0]: https://github.com/hupe1980/ems/compare/v0.21.0...v0.22.0
[0.21.0]: https://github.com/hupe1980/ems/compare/v0.20.0...v0.21.0
[0.20.0]: https://github.com/hupe1980/ems/compare/v0.19.0...v0.20.0
[0.19.0]: https://github.com/hupe1980/ems/compare/v0.18.0...v0.19.0
[0.18.0]: https://github.com/hupe1980/ems/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/hupe1980/ems/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/hupe1980/ems/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/hupe1980/ems/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/hupe1980/ems/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/hupe1980/ems/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/hupe1980/ems/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/hupe1980/ems/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/hupe1980/ems/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/hupe1980/ems/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/hupe1980/ems/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/hupe1980/ems/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/hupe1980/ems/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/hupe1980/ems/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/hupe1980/ems/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/hupe1980/ems/releases/tag/v0.3.0
