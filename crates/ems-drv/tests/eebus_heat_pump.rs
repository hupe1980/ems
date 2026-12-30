//! A heat pump's compressor tells the box it *could* run, and the box starts it.
//!
//! Every other limit in this workspace asks an appliance to do less, and a
//! ceiling an appliance is already under changes nothing — so a plan that has
//! worked out the building will be cheaper if the compressor runs *now*, while
//! the roof is exporting, has had no way to say so. This is the seam that closes
//! that, and it is exercised the way the § 14a one is: both ends are real
//! engines, every message crosses as the JSON a SHIP data frame carries, and a
//! message either side refuses to encode simply does not arrive.

#![cfg(feature = "eebus")]

use core::time::Duration as StdDuration;

use eebus::model::{DeviceType, EntityType, PowerSequenceState};
use eebus::spine::{Engine, LocalDevice, LocalEntity, SpineEvent};
use eebus::usecases::hvac::{mot, mrt};
use eebus::usecases::limitation::{
    self, ControllableSystem, ControllableSystemActor, CsConfig, CsEvent, CsFeatures,
};
use eebus::usecases::lpc;
use eebus::usecases::ohpcf::{self, Durations, Flexibility as Offer, Interrupt, Request};
use ems_core::prelude::{AssetId, Power};
use ems_core::setpoint::Command;
use ems_drv::eebus::SpineIdentity;
use ems_drv::eebus_heat_pump::HeatPump;
use ems_drv::{Driver, DriverEvent, Flexibility, LinkState, Now};
use time::macros::datetime;

const START: Now = Now::simulated(datetime!(2026-05-15 09:00:00 UTC));

fn at(seconds: i64) -> Now {
    START + time::Duration::seconds(seconds)
}

fn elapsed(seconds: i64) -> StdDuration {
    StdDuration::from_secs(seconds.unsigned_abs())
}

/// The unit on the other end: OHPCF on a `Compressor` entity, and its rooms.
///
/// The entity nests — `[1, 1]` under the appliance's `[1]` — because § 3.2.2.1
/// puts the compressor *inside* the heat-pump appliance, and a lookup that
/// searched the appliance would find the appliance's own features instead.
struct Unit {
    engine: Engine,
    feature: eebus::model::FeatureAddress,
    /// The two rooms' `Measurement` features.
    rooms: [eebus::model::FeatureAddress; 2],
    /// The outdoor sensor's.
    outdoors: eebus::model::FeatureAddress,
    offer: Offer,
    /// What the CEM asked for, in the order it asked.
    asked: Vec<Request>,
    /// The § 14a side of the unit, where it has one.
    limit: Option<ControllableSystemActor>,
    /// The limits it took, W.
    limits: Vec<(bool, f64)>,
}

impl Unit {
    fn new() -> Self {
        Self::built(false)
    }

    fn built(limitable: bool) -> Self {
        let mut device =
            LocalDevice::new("n:acme", "Waermepumpe-1", DeviceType::HeatGenerationSystem)
                .expect("a valid device address");
        let mut appliance = LocalEntity::new([1], EntityType::HeatPumpAppliance);
        if limitable {
            appliance = appliance
                .with_feature(limitation::load_control_feature(1))
                .with_feature(limitation::device_configuration_feature(2))
                .with_feature(limitation::device_diagnosis_feature(3))
                .with_feature(limitation::device_diagnosis_client_feature(4));
        }
        device.add_entity(appliance).expect("a fresh entity");
        device
            .add_entity(
                LocalEntity::new([1, 1], EntityType::Compressor)
                    .with_feature(ohpcf::flexibility_feature(1)),
            )
            .expect("the compressor under it");
        // Two rooms under the appliance, each its own `HVACRoom` entity with its
        // own `Measurement` feature — which is how §7.5 says a device announces
        // more than one.
        for (entity, address) in [([1, 2], 1_u32), ([1, 3], 1)] {
            device
                .add_entity(
                    LocalEntity::new(entity, EntityType::HVACRoom)
                        .with_feature(mrt::measurement_feature(address)),
                )
                .expect("a room under the appliance");
        }
        // …and the outdoor unit's own sensor, which every heat pump has: its
        // defrost logic runs on nothing else.
        device
            .add_entity(
                LocalEntity::new([1, 4], EntityType::HVACRoom)
                    .with_feature(mot::measurement_feature(1)),
            )
            .expect("the outdoor sensor");
        let feature = device.address_of(&[1, 1], 1);
        let rooms = [device.address_of(&[1, 2], 1), device.address_of(&[1, 3], 1)];
        let outdoors = device.address_of(&[1, 4], 1);
        let mut engine = Engine::new(device);
        engine.add_use_case([1, 1], 1, &ohpcf::COMPRESSOR);
        for entity in [[1, 2], [1, 3]] {
            engine.add_use_case(entity, 1, &mrt::HVAC_ROOM);
        }
        engine.add_use_case([1, 4], 1, &mot::OUTDOOR_TEMPERATURE_SENSOR);
        if let Some(f) = engine.device_mut().resolve_mut(&outdoors) {
            let _ = f.set_data(mot::temperature_description());
        }
        for room in &rooms {
            if let Some(f) = engine.device_mut().resolve_mut(room) {
                let _ = f.set_data(mrt::temperature_description());
            }
        }
        // 1,8 kW, half an hour minimum on, half an hour minimum off — the same
        // two numbers `CompressorState` carries, arriving from the machine
        // rather than from a configuration file.
        let offer = Offer::offered(1_800.0, elapsed(0)..elapsed(86_400))
            .interruptible(Interrupt::Either)
            .lasting(
                Durations::new()
                    .at_least(StdDuration::from_secs(1_800))
                    .resting(StdDuration::from_secs(1_800)),
            );
        offer.publish(&mut engine, &feature, elapsed(0));
        let limit = limitable.then(|| {
            engine.add_use_case([1], 1, &lpc::CONTROLLABLE_SYSTEM);
            let at = |feature| engine.device().address_of(&[1], feature);
            let features = CsFeatures {
                load_control: at(1),
                device_configuration: at(2),
                device_diagnosis: at(3),
                device_diagnosis_client: at(4),
            };
            // What the unit would hold itself to before anybody told it: not
            // the value the box writes, so a test can tell the two apart.
            let system = ControllableSystem::new(
                CsConfig::new(3_000.0, StdDuration::from_secs(7_200)),
                elapsed(0),
            )
            .expect("a valid failsafe");
            ControllableSystemActor::builder(features)
                .serving(lpc::DIRECTION, system)
                .install(&mut engine, elapsed(0))
                .expect("the features are the unit's own")
        });
        Self {
            engine,
            feature,
            rooms,
            outdoors,
            offer,
            asked: Vec::new(),
            limit,
            limits: Vec::new(),
        }
    }

    /// Fold what the unit's § 14a side decided in.
    fn decided(&mut self, events: Vec<CsEvent>) {
        for event in events {
            if let CsEvent::LimitDecided { write, outcome, .. } = event
                && outcome.is_accepted()
            {
                self.limits.push((write.is_active, write.watts()));
            }
        }
    }

    /// One room reports how warm it is.
    fn room_says(&mut self, room: usize, degrees: f64, seconds: i64) {
        let Some(feature) = self.rooms.get(room).cloned() else {
            return;
        };
        if let Some(f) = self.engine.device_mut().resolve_mut(&feature) {
            let _ = f.set_data(mrt::temperature(degrees));
        }
        self.engine.notify(
            &feature,
            &eebus::model::Function::MeasurementListData,
            elapsed(seconds),
        );
    }

    /// The outdoor sensor reports the weather at this building.
    fn outside_is(&mut self, degrees: f64, seconds: i64) {
        let feature = self.outdoors.clone();
        if let Some(f) = self.engine.device_mut().resolve_mut(&feature) {
            let _ = f.set_data(mot::temperature(degrees));
        }
        self.engine.notify(
            &feature,
            &eebus::model::Function::MeasurementListData,
            elapsed(seconds),
        );
    }

    /// Withdraw the offer: the compressor has nothing to run.
    fn nothing_to_offer(&mut self, seconds: i64) {
        self.offer.withdraw();
        let (offer, feature) = (self.offer.clone(), self.feature.clone());
        offer.notify(&mut self.engine, &feature, elapsed(seconds));
    }

    /// Answer whatever the CEM wrote, the way a compressor does.
    fn answer_writes(&mut self, seconds: i64) {
        let now = elapsed(seconds);
        let mut pending = Vec::new();
        if let Some(mut actor) = self.limit.take() {
            let decided = actor.handle_timeout(&mut self.engine, now);
            self.decided(decided);
            self.limit = Some(actor);
        }
        while let Some(event) = self.engine.poll_event() {
            match event {
                SpineEvent::WriteRequested(write) if write.feature == self.feature => {
                    pending.push(write);
                }
                event => {
                    if let Some(mut actor) = self.limit.take() {
                        let decided = actor.handle_event(&mut self.engine, &event, now);
                        self.decided(decided);
                        self.limit = Some(actor);
                    }
                }
            }
        }
        for write in pending {
            match self.offer.apply(&write.resolved, now) {
                Ok(request) => {
                    self.asked.push(request);
                    let data = self.offer.data(now);
                    let _ = self.engine.accept_write_with(write.token, data, now);
                }
                Err(refused) => {
                    let _ = self
                        .engine
                        .reject_write(write.token, refused.error_number(), now);
                }
            }
        }
    }
}

/// One turn of the loop `hemsd` would run, with the socket replaced by a `Vec`.
struct Wire {
    pump: Unit,
    box_driver: HeatPump,
    /// How far the box's calendar clock was set.
    clock_set: time::Duration,
    reported: Vec<DriverEvent>,
}

impl Wire {
    fn new() -> Self {
        Self::to(Unit::new())
    }

    fn to(pump: Unit) -> Self {
        Self {
            pump,
            box_driver: HeatPump::new(
                AssetId::new("waermepumpe").expect("a valid identifier"),
                START,
                &SpineIdentity::default(),
                Power::from_kw(4.2),
            )
            .expect("the default SPINE identity is a valid device address"),
            clock_set: time::Duration::ZERO,
            reported: Vec::new(),
        }
    }

    fn now(&self, seconds: i64) -> Now {
        let now = at(seconds);
        Now {
            wall: now.wall + self.clock_set,
            ..now
        }
    }

    /// The box dials, so it is the box that opens the exchange.
    fn open(&mut self, seconds: i64) {
        self.box_driver.on_link(LinkState::Up, at(seconds));
    }

    fn settle(&mut self, seconds: i64) {
        let now = self.now(seconds);
        let mono = elapsed(seconds);
        for _ in 0..64 {
            let mut moved = false;
            while let Some(bytes) = self.box_driver.poll_transmit() {
                moved = true;
                let datagram =
                    serde_json::from_slice(&bytes).expect("what the driver emits is a datagram");
                self.pump.engine.handle_datagram(&datagram, mono);
            }
            self.pump.answer_writes(seconds);
            while let Some(datagram) = self.pump.engine.poll_transmit() {
                moved = true;
                let bytes = serde_json::to_vec(&datagram).expect("a datagram serialises");
                self.box_driver
                    .on_bytes(&bytes, now)
                    .expect("the driver understands its own protocol");
            }
            while let Some(event) = self.box_driver.poll_event() {
                self.reported.push(event);
            }
            if !moved {
                break;
            }
        }
    }

    /// Run the clock to `seconds`, both ends keeping their own deadlines.
    fn run(&mut self, from: i64, to: i64) {
        for second in from..=to {
            self.box_driver.on_timeout(self.now(second));
            self.settle(second);
        }
    }

    /// What the unit answered to the limits it was sent.
    fn answers(&self) -> Vec<(bool, Option<f64>)> {
        self.reported
            .iter()
            .filter_map(|e| match e {
                DriverEvent::Command(o) => Some((o.accepted, o.confirmed.map(Power::get))),
                _ => None,
            })
            .collect()
    }

    /// The offers the driver reported to the rest of hems.
    fn offers(&self) -> Vec<Flexibility> {
        self.reported
            .iter()
            .filter_map(|e| match e {
                DriverEvent::Flexibility(f) => Some(f.clone()),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn a_compressor_that_could_run_says_so_and_the_terms_come_with_it() {
    // A ceiling can only ask a heat pump to use less; this is an appliance
    // announcing that it *could* use more, and on what terms.
    let mut wire = Wire::new();
    wire.open(0);
    wire.settle(0);

    let offer = wire.offers().pop().expect("the compressor made an offer");
    assert_eq!(offer.asset, AssetId::new("waermepumpe").unwrap());
    assert_eq!(offer.power, Some(Power::from_kw(1.8)));
    assert_eq!(offer.min_run, Some(time::Duration::minutes(30)));
    assert_eq!(offer.min_rest, Some(time::Duration::minutes(30)));
    assert!(!offer.running, "nothing is scheduled yet");
    assert!(offer.stoppable && offer.pausable);
}

#[test]
fn the_box_starts_the_process_and_the_compressor_runs_it() {
    // The whole point: a household on a sunny afternoon, and a manager that can
    // say *now* rather than only *no more than*.
    let mut wire = Wire::new();
    wire.open(0);
    wire.settle(0);
    assert!(!wire.offers().is_empty(), "there is something to schedule");

    wire.box_driver
        .command(&Command::OnOff(true), at(1))
        .expect("a compressor that offered a controllable sequence takes a start");
    wire.settle(1);

    assert_eq!(
        wire.pump.asked,
        vec![Request::Schedule {
            // On the wire a span, "now"; the compressor resolves it against its
            // own clock.
            start_time: elapsed(1)
        }],
        "the compressor was asked to run at once"
    );

    // …and the compressor starting is a state change the box hears about,
    // because scenario 1 is a subscription rather than a poll.
    wire.pump.offer.start();
    let (offer, feature) = (wire.pump.offer.clone(), wire.pump.feature.clone());
    offer.notify(&mut wire.pump.engine, &feature, elapsed(2));
    wire.settle(2);

    let latest = wire.offers().pop().expect("an offer");
    assert!(
        latest.running,
        "the process is under way and the box knows it"
    );
}

#[test]
fn a_stop_is_only_sent_where_the_compressor_said_it_may_be() {
    // A stop written to a process that is not stoppable is acknowledged and
    // ignored, which reads to every layer above as a heat pump that was turned
    // off and did not stop. The driver refuses it instead.
    let mut wire = Wire::new();
    wire.pump.offer =
        Offer::offered(1_800.0, elapsed(0)..elapsed(86_400)).interruptible(Interrupt::Pausable);
    let (offer, feature) = (wire.pump.offer.clone(), wire.pump.feature.clone());
    offer.publish(&mut wire.pump.engine, &feature, elapsed(0));
    wire.open(0);
    wire.settle(0);

    let seen = wire.offers().pop().expect("an offer");
    assert!(!seen.stoppable, "this one may be paused and not aborted");

    let refused = wire.box_driver.command(&Command::OnOff(false), at(1));
    assert!(
        refused.is_err(),
        "and the driver says so rather than writing"
    );
    wire.settle(1);
    assert!(wire.pump.asked.is_empty(), "nothing reached the compressor");
}

#[test]
fn a_compressor_with_nothing_to_offer_is_not_scheduled() {
    // [OHPCF-003] "there is no process" is a *fact* rather than a parse failure,
    // and it is the one that has to reach the planner: a compressor with nothing
    // to offer is one no plan may schedule.
    let mut wire = Wire::new();
    wire.open(0);
    wire.settle(0);
    assert!(!wire.offers().is_empty());

    wire.pump.nothing_to_offer(10);
    wire.settle(10);

    let refused = wire.box_driver.command(&Command::OnOff(true), at(11));
    assert!(
        refused.is_err(),
        "there is no sequence to address, and inventing one writes into nothing"
    );
}

/// A § 14a limit reaches the heat pump over EEBUS and its confirmation comes
/// back: what `ESanMV` Anlage 6 calls "Status- und Rückmeldeinformationen".
#[test]
fn a_limit_reaches_the_heat_pump_and_its_confirmation_comes_back() {
    let mut wire = Wire::to(Unit::built(true));
    wire.open(0);
    wire.settle(0);
    wire.run(1, 15);
    assert!(
        wire.answers().is_empty(),
        "nobody has asked for a limit yet"
    );

    let ceiling = |kw: f64| Command::ConsumptionCeiling(Power::from_kw(kw));
    wire.box_driver
        .command(&ceiling(4.2), at(16))
        .expect("a unit with LPC takes a ceiling");
    wire.run(16, 20);
    assert_eq!(wire.pump.limits.last(), Some(&(true, 4_200.0)));
    assert_eq!(wire.answers(), [(true, Some(4_200.0))]);

    // Tighter goes out at once, the way a grid operator's reduction must.
    wire.box_driver.command(&ceiling(1.5), at(21)).unwrap();
    wire.run(21, 25);
    assert_eq!(wire.pump.limits.last(), Some(&(true, 1_500.0)));
    assert_eq!(wire.answers().last(), Some(&(true, Some(1_500.0))));

    // Looser waits for the five minutes between writes, and then goes.
    wire.box_driver.command(&ceiling(3.0), at(26)).unwrap();
    wire.run(26, 60);
    assert_eq!(wire.pump.limits.last(), Some(&(true, 1_500.0)));
    wire.run(61, 340);
    assert_eq!(wire.pump.limits.last(), Some(&(true, 3_000.0)));

    // …and what the unit falls back to without this box is what the box wrote.
    let system = wire.pump.limit.as_ref().unwrap();
    let failsafe = system
        .system(lpc::DIRECTION)
        .unwrap()
        .config()
        .failsafe_watts();
    assert!((failsafe - 4_200.0).abs() < 1e-9, "got {failsafe}");
}

/// The unit falls back to its failsafe after two minutes without a heartbeat,
/// so the box owes it one whatever happens to the box's clock.
#[test]
fn a_clock_that_was_set_does_not_stop_the_heartbeat_to_the_heat_pump() {
    for hours in [-3, 3] {
        let mut wire = Wire::to(Unit::built(true));
        wire.open(0);
        wire.settle(0);
        wire.run(1, 15);
        wire.box_driver
            .command(&Command::ConsumptionCeiling(Power::from_kw(1.5)), at(16))
            .unwrap();
        wire.run(16, 20);

        wire.clock_set = time::Duration::hours(hours);
        wire.run(21, 400);
        let unit = wire.pump.limit.as_ref().unwrap();
        assert_eq!(
            unit.system(lpc::DIRECTION).unwrap().state(),
            limitation::LimitationState::Limited
        );
    }
}

/// The unit's session drops during a reduction: the limit is written again as
/// soon as it is back, never a release first.
#[test]
fn a_heat_pump_that_comes_back_is_limited_again_before_anything_else() {
    let mut wire = Wire::to(Unit::built(true));
    wire.open(0);
    wire.settle(0);
    wire.run(1, 15);
    wire.box_driver
        .command(&Command::ConsumptionCeiling(Power::from_kw(1.5)), at(16))
        .unwrap();
    wire.run(16, 20);

    wire.box_driver.on_link(LinkState::Down, at(21));
    wire.pump = Unit::built(true);
    wire.open(30);
    wire.settle(30);
    wire.run(31, 50);
    assert_eq!(wire.pump.limits, [(true, 1_500.0)]);
}

#[test]
fn a_unit_without_a_limit_refuses_a_ceiling() {
    // Aborting the compressor's process instead would turn a limit the unit
    // could have respected underneath into a stop nobody asked for.
    let mut wire = Wire::new();
    wire.open(0);
    wire.settle(0);

    let refused = wire
        .box_driver
        .command(&Command::ConsumptionCeiling(Power::from_kw(1.0)), at(1));
    assert!(refused.is_err());
    wire.settle(1);
    assert!(wire.pump.asked.is_empty());
}

#[test]
fn a_sequence_the_compressor_will_not_take_instructions_on_is_not_flexibility() {
    // `sequenceRemoteControllable: false` is a compressor describing itself to a
    // manager that may not drive it. Reporting it as flexibility would have the
    // planner schedule a start that is refused every time, and blame the
    // household's heat pump for it.
    let mut wire = Wire::new();
    wire.pump.offer = Offer::offered(1_800.0, elapsed(0)..elapsed(86_400)).as_maximum();
    let mut data = wire.pump.offer.data(elapsed(0));
    strip_remote_control(&mut data);
    let feature = wire.pump.feature.clone();
    if let Some(f) = wire.pump.engine.device_mut().resolve_mut(&feature) {
        f.set_data(data).expect("a sequence");
    }
    wire.open(0);
    wire.settle(0);

    assert!(
        wire.offers().is_empty(),
        "a sequence nobody may drive is not an offer"
    );
}

/// Say `sequenceRemoteControllable: false` on the one sequence.
fn strip_remote_control(data: &mut eebus::model::CmdData) {
    let eebus::model::CmdData::SmartEnergyManagementPsData(payload) = data else {
        return;
    };
    for alternative in payload.alternatives.iter_mut().flatten() {
        for sequence in alternative.power_sequence.iter_mut().flatten() {
            if let Some(state) = sequence.state.as_mut() {
                state.sequence_remote_controllable = Some(false);
            }
        }
    }
}

/// A state the driver reports as "running" covers paused too: a paused process
/// is one the household is in the middle of, not one that has ended.
#[test]
fn a_paused_process_is_still_a_process() {
    let mut wire = Wire::new();
    wire.open(0);
    wire.settle(0);
    wire.box_driver
        .command(&Command::OnOff(true), at(1))
        .expect("a start");
    wire.settle(1);
    wire.pump.offer.start();
    let (offer, feature) = (wire.pump.offer.clone(), wire.pump.feature.clone());
    offer.notify(&mut wire.pump.engine, &feature, elapsed(2));
    wire.settle(2);
    assert!(wire.offers().pop().expect("an offer").running);

    wire.pump.offer = {
        let mut paused = wire.pump.offer.clone();
        let _ = paused.apply(&ohpcf::pause(ohpcf::SEQUENCE_ID), elapsed(3));
        paused
    };
    assert_eq!(wire.pump.offer.state(), PowerSequenceState::Paused);
    let (offer, feature) = (wire.pump.offer.clone(), wire.pump.feature.clone());
    offer.notify(&mut wire.pump.engine, &feature, elapsed(3));
    wire.settle(3);

    assert!(
        wire.offers().pop().expect("an offer").running,
        "paused is a process the household is in the middle of"
    );
}

#[test]
fn a_start_repeated_every_control_period_is_sent_once() {
    // The arbiter decides afresh every few seconds and this asset's decision is
    // a boolean, so the same `on` arrives over and over. [OHPCF-013] permits one
    // process at a time, which makes the second write an error the compressor is
    // right to raise — and a driver that produced one would have the box report
    // its own heat pump as refusing instructions.
    let mut wire = Wire::new();
    wire.open(0);
    wire.settle(0);
    wire.box_driver
        .command(&Command::OnOff(true), at(1))
        .expect("a start");
    wire.settle(1);
    wire.pump.offer.start();
    let (offer, feature) = (wire.pump.offer.clone(), wire.pump.feature.clone());
    offer.notify(&mut wire.pump.engine, &feature, elapsed(2));
    wire.settle(2);

    for second in 3..10 {
        wire.box_driver
            .command(&Command::OnOff(true), at(second))
            .expect("a repeat is not an error, it is a no-op");
        wire.settle(second);
    }

    assert_eq!(
        wire.pump.asked.len(),
        1,
        "the compressor was asked to run once, and it is still running"
    );
}

#[test]
fn a_stop_for_a_process_that_never_started_is_not_sent_either() {
    // The symmetric case, and the common one: the plan does not want the heat
    // pump for the next four hours, so `off` arrives every control period
    // against a compressor that is already idle.
    let mut wire = Wire::new();
    wire.open(0);
    wire.settle(0);
    for second in 1..5 {
        wire.box_driver
            .command(&Command::OnOff(false), at(second))
            .expect("an idle compressor takes an off without complaint");
        wire.settle(second);
    }
    assert!(wire.pump.asked.is_empty());
}

/// Every temperature the driver has reported to the rest of hems.
fn temperatures(wire: &Wire) -> Vec<f64> {
    wire.reported
        .iter()
        .filter_map(|e| match e {
            DriverEvent::Measured(m) => m.temperature_c,
            _ => None,
        })
        .collect()
}

#[test]
fn the_room_the_compressor_heats_arrives_over_the_same_session() {
    // The measurement the whole thermal plan is gated on. Until `eebus` 0.7 no
    // use case carried it: the planner could model the building, learn which
    // house it is and start the compressor, and the one state it integrates from
    // reached it from nothing. The unit had been measuring it the entire time —
    // its own heating curve runs on it.
    //
    // Same session as OHPCF, because SHIP grants one connection per peer pair: a
    // second driver dialling this unit would spend the day being refused.
    let mut wire = Wire::new();
    wire.open(0);
    wire.settle(0);

    wire.pump.room_says(0, 21.0, 1);
    wire.settle(1);
    assert_eq!(
        temperatures(&wire),
        vec![21.0],
        "one room has spoken, so the house is what it says"
    );
}

#[test]
fn a_house_is_the_mean_of_the_rooms_that_have_spoken() {
    // `Rc2` has a single air node — it describes a *dwelling* — so several rooms
    // have to become one number, and the mean is it. Picking the first would
    // have the planner heat the house to keep one bedroom in band.
    let mut wire = Wire::new();
    wire.open(0);
    wire.settle(0);

    wire.pump.room_says(0, 22.0, 1);
    wire.settle(1);
    wire.pump.room_says(1, 20.0, 2);
    wire.settle(2);

    let reported = temperatures(&wire);
    assert_eq!(
        reported.last().copied(),
        Some(21.0),
        "22 °C and 20 °C is a house at 21 °C"
    );
    // And the first reading was *not* averaged against a room that had not
    // spoken: a four-room unit whose second sensor is late has three readings,
    // and folding in a zero for the fourth is a house the planner thinks is
    // freezing.
    assert_eq!(reported.first().copied(), Some(22.0));
}

#[test]
fn a_temperature_does_not_survive_the_session_that_carried_it() {
    // A reading whose session has gone is not a reading. Kept across the gap it
    // would let the planner integrate a thermal model from a room measured
    // before the device on the other end was replaced.
    let mut wire = Wire::new();
    wire.open(0);
    wire.settle(0);
    wire.pump.room_says(0, 21.0, 1);
    wire.settle(1);
    assert!(!temperatures(&wire).is_empty());

    wire.reported.clear();
    wire.box_driver.on_link(LinkState::Down, at(2));
    wire.box_driver.on_link(LinkState::Up, at(3));
    while let Some(event) = wire.box_driver.poll_event() {
        wire.reported.push(event);
    }
    assert!(
        temperatures(&wire).is_empty(),
        "nothing is reported until a room speaks on the new session"
    );
}

#[test]
fn a_heat_pump_both_drives_its_compressor_and_reports_its_rooms() {
    // Which is why they are one driver: the registry allows one commanding and
    // one measuring driver per asset, and this is both — so a household needs no
    // second EEBUS session, and SHIP would not grant one anyway.
    let wire = Wire::new();
    assert!(wire.box_driver.capabilities().accepts_commands);
    assert!(wire.box_driver.capabilities().measures);
}

#[test]
fn the_weather_at_this_building_is_read_from_its_own_sensor() {
    // The third of the three signals an RC model is fitted from, and the one a
    // household already owns twice over: the planner has a *forecast* for the
    // grid square, and the heat pump has a thermometer on the wall of this
    // building, in its own shade and its own wind.
    //
    // Planning still needs the forecast — the future cannot be measured — but
    // the **fit** is better off with the thermometer, and that is the difference
    // between identifying a house and identifying a house plus the weather
    // service's error.
    let mut wire = Wire::new();
    wire.open(0);
    wire.settle(0);

    wire.pump.outside_is(-3.5, 1);
    wire.settle(1);

    let outdoor: Vec<f64> = wire
        .reported
        .iter()
        .filter_map(|e| match e {
            DriverEvent::Measured(m) => m.outdoor_c,
            _ => None,
        })
        .collect();
    assert_eq!(outdoor, vec![-3.5]);
    assert!(
        temperatures(&wire).is_empty(),
        "and it is not mistaken for a room: the two are different quantities, \
         and averaging the outside into the house is a plan that heats a \
         building it thinks is at −3 °C"
    );
}
