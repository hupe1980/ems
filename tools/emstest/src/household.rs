//! The household: three SunSpec units over ems's physics, on a clock the
//! caller moves.
//!
//! Nothing here reads a clock or opens a socket. The server answers requests
//! through [`Household::read`] and [`Household::write`], and whoever owns the
//! clock calls [`Household::advance`] — a ticker on the wall clock, or the test
//! itself on the manual one.

use std::collections::VecDeque;

use ems_core::prelude::{Energy, Power, Soc};
use ems_drv::testing::{Refusal, Unit};
use ems_sim::{BatterySim, PvSim};
use time::{Duration, OffsetDateTime};

/// The inverter's Modbus unit, as in `hemsd house`.
pub const UNIT_INVERTER: u8 = 1;
/// The connection meter's unit.
pub const UNIT_METER: u8 = 2;
/// The battery's unit.
pub const UNIT_BATTERY: u8 = 3;

/// Readings kept: one per simulated second, a day of them.
pub const HISTORY: usize = 86_400;
/// Writes kept.
pub const WRITES: usize = 10_000;

/// The longest step the physics takes at once. A model 704 setpoint lapses
/// mid-step and the step is split there; a second is also what `hemsd`'s own
/// trials step at, so a reading here is one the gateway could have seen.
const MAX_STEP: Duration = Duration::SECOND;

/// What the household is built from.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    /// The inverter's rating, kW.
    pub pv_kw: f64,
    /// Usable battery capacity, kWh; zero for a household without one.
    pub battery_kwh: f64,
    /// The battery's power limit both ways, kW.
    pub battery_kw: f64,
    /// State of charge at the start, 0–1.
    pub soc: f64,
    /// What the sun offers the roof, kW.
    pub sun_kw: f64,
    /// The household's own consumption, kW.
    pub load_kw: f64,
    /// Where the clock starts.
    pub start: OffsetDateTime,
}

impl Config {
    /// Refuse a configuration no household has.
    ///
    /// # Errors
    /// The first value out of range, named for the test author.
    pub fn check(&self) -> Result<(), String> {
        let finite = |name: &str, v: f64| {
            if v.is_finite() && v >= 0.0 {
                Ok(())
            } else {
                Err(format!("{name} must be a finite number ≥ 0, not {v}"))
            }
        };
        finite("pv_kw", self.pv_kw)?;
        finite("battery_kwh", self.battery_kwh)?;
        finite("battery_kw", self.battery_kw)?;
        finite("sun_kw", self.sun_kw)?;
        finite("load_kw", self.load_kw)?;
        if self.pv_kw == 0.0 {
            return Err("pv_kw must be > 0: the household's inverter needs a rating".into());
        }
        // The registers carry watts as signed 16-bit values, as the house's
        // devices publish them with a zero scale factor.
        for (name, kw) in [
            ("pv_kw", self.pv_kw),
            ("battery_kw", self.battery_kw),
            ("sun_kw", self.sun_kw),
            ("load_kw", self.load_kw),
        ] {
            if kw > 30.0 {
                return Err(format!(
                    "{name} = {kw} kW is beyond a household's devices here (at most 30 kW)"
                ));
            }
        }
        if !(0.0..=1.0).contains(&self.soc) {
            return Err(format!("soc must be between 0 and 1, not {}", self.soc));
        }
        if self.battery_kwh > 0.0 && self.battery_kw == 0.0 {
            return Err("battery_kw must be > 0 when the household has a battery".into());
        }
        Ok(())
    }
}

/// One moment of the household.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// When.
    pub at: OffsetDateTime,
    /// Across the connection point, import positive, W.
    pub grid_w: f64,
    /// What the inverter feeds in, W.
    pub pv_w: f64,
    /// What the sun offered, W.
    pub available_w: f64,
    /// The battery, charging positive, W.
    pub battery_w: f64,
    /// The battery's state of charge, 0–1; zero without a battery.
    pub soc: f64,
    /// The household's consumption, W.
    pub load_w: f64,
    /// The inverter's ceiling as a fraction of its rating, while one is set.
    pub curtailment: Option<f64>,
    /// The battery setpoint in force, charging positive, W.
    pub setpoint_w: Option<f64>,
    /// The meter's import counter as published, Wh.
    pub imported_wh: u32,
    /// The meter's export counter as published, Wh.
    pub exported_wh: u32,
    /// The inverter's lifetime production as published, Wh.
    pub produced_wh: u32,
}

/// How a write was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Taken.
    Accepted,
    /// Modbus exception 0x02: no such register, or not writable.
    IllegalAddress,
    /// Modbus exception 0x03: a value out of range.
    IllegalValue,
    /// Modbus exception 0x0B: no device behind this unit.
    NoSuchUnit,
}

impl Outcome {
    /// The name a Modbus specification gives it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Accepted => "ok",
            Self::IllegalAddress => "illegal data address",
            Self::IllegalValue => "illegal data value",
            Self::NoSuchUnit => "gateway target device failed to respond",
        }
    }
}

/// One write a HEMS made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    /// When it arrived, on the household's clock.
    pub at: OffsetDateTime,
    /// The Modbus unit.
    pub unit: u8,
    /// The first register.
    pub address: u16,
    /// The values written.
    pub values: Vec<u16>,
    /// How it was answered.
    pub outcome: Outcome,
}

/// The most breach episodes kept; later ones only extend the count.
pub const BREACHES: usize = 1_000;

/// What the meter may show above a cap before it counts: float noise, not a
/// tolerance a HEMS could lean on.
const CAP_NOISE_W: f64 = 1.0;

/// An unbroken run of steps that exported past the feed-in cap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Breach {
    /// The end of the first step past the cap.
    pub from: OffsetDateTime,
    /// The end of the last step past the cap.
    pub to: OffsetDateTime,
    /// The highest export seen in the run, W.
    pub worst_w: f64,
    /// When it was seen.
    pub worst_at: OffsetDateTime,
}

/// A simulated household.
#[derive(Debug)]
pub struct Household {
    inverter: Unit,
    meter: Unit,
    battery: Unit,
    pv: PvSim,
    pack: Option<BatterySim>,
    rating: Power,
    sun: Power,
    load: Power,
    now: OffsetDateTime,
    produced_wh: f64,
    imported_wh: f64,
    exported_wh: f64,
    last: Reading,
    recorded: Option<OffsetDateTime>,
    history: VecDeque<Reading>,
    writes: VecDeque<Write>,
    cap: Option<Power>,
    breaches: Vec<Breach>,
    breach_steps: u64,
    silent: Vec<u8>,
}

impl Household {
    /// A household as `config` describes it, its registers already showing
    /// the first moment.
    ///
    /// # Errors
    /// [`Config::check`]'s.
    pub fn new(config: Config) -> Result<Self, String> {
        config.check()?;
        let pack = (config.battery_kwh > 0.0).then(|| {
            let mut pack = BatterySim::new(
                Energy::from_kwh(config.battery_kwh),
                Power::from_kw(config.battery_kw),
            );
            pack.soc_min = Soc::EMPTY;
            pack.stored = pack.capacity * config.soc;
            pack
        });
        let rating = Power::from_kw(config.pv_kw);
        let mut household = Self {
            inverter: Unit::inverter(),
            meter: Unit::meter(),
            battery: Unit::battery(Power::from_kw(config.battery_kw)),
            pv: PvSim::default(),
            pack,
            rating,
            sun: Power::from_kw(config.sun_kw),
            load: Power::from_kw(config.load_kw),
            now: config.start,
            produced_wh: 0.0,
            imported_wh: 0.0,
            exported_wh: 0.0,
            last: Reading {
                at: config.start,
                grid_w: 0.0,
                pv_w: 0.0,
                available_w: 0.0,
                battery_w: 0.0,
                soc: config.soc,
                load_w: 0.0,
                curtailment: None,
                setpoint_w: None,
                imported_wh: 0,
                exported_wh: 0,
                produced_wh: 0,
            },
            recorded: None,
            history: VecDeque::new(),
            writes: VecDeque::new(),
            cap: None,
            breaches: Vec::new(),
            breach_steps: 0,
            silent: Vec::new(),
        };
        // A zero-length step publishes the starting state, so the first read
        // a gateway makes already shows the load and the state of charge.
        household.step(Duration::ZERO);
        household.record();
        Ok(household)
    }

    /// The household's clock.
    #[must_use]
    pub fn now(&self) -> OffsetDateTime {
        self.now
    }

    /// The latest reading.
    #[must_use]
    pub fn reading(&self) -> Reading {
        self.last
    }

    /// Readings, oldest first, one per simulated second.
    pub fn history(&self) -> impl Iterator<Item = &Reading> {
        self.history.iter()
    }

    /// Writes, oldest first.
    pub fn writes(&self) -> impl Iterator<Item = &Write> {
        self.writes.iter()
    }

    /// Whether unit 3 has a battery behind it.
    #[must_use]
    pub fn has_battery(&self) -> bool {
        self.pack.is_some()
    }

    /// Set what the sun offers, kW.
    ///
    /// # Errors
    /// A value no household sees.
    pub fn set_sun(&mut self, kw: f64) -> Result<(), String> {
        Config::check(&Config {
            sun_kw: kw,
            ..self.config_now()
        })?;
        self.sun = Power::from_kw(kw);
        Ok(())
    }

    /// Set the household's own consumption, kW.
    ///
    /// # Errors
    /// A value no household sees.
    pub fn set_load(&mut self, kw: f64) -> Result<(), String> {
        Config::check(&Config {
            load_kw: kw,
            ..self.config_now()
        })?;
        self.load = Power::from_kw(kw);
        Ok(())
    }

    fn config_now(&self) -> Config {
        Config {
            pv_kw: self.rating.kw(),
            battery_kwh: self.pack.as_ref().map_or(0.0, |p| p.capacity.kwh()),
            battery_kw: self.pack.as_ref().map_or(0.0, |p| p.max_charge.kw()),
            soc: 0.0,
            sun_kw: self.sun.kw(),
            load_kw: self.load.kw(),
            start: self.now,
        }
    }

    /// Hold every later step to exporting at most `cap`; `None` stops
    /// watching. Breaches seen so far are kept.
    pub fn set_feed_in_cap(&mut self, cap: Option<Power>) {
        self.cap = cap;
    }

    /// The feed-in cap being watched.
    #[must_use]
    pub fn feed_in_cap(&self) -> Option<Power> {
        self.cap
    }

    /// Runs of steps that exported past the cap, oldest first, at most
    /// [`BREACHES`] of them.
    #[must_use]
    pub fn breaches(&self) -> &[Breach] {
        &self.breaches
    }

    /// How many steps exported past the cap, including those beyond
    /// [`BREACHES`] episodes.
    #[must_use]
    pub fn breach_steps(&self) -> u64 {
        self.breach_steps
    }

    /// Let `dt` pass, at most a second at a time.
    pub fn advance(&mut self, dt: Duration) {
        let mut left = dt;
        while left > Duration::ZERO {
            let step = left.min(MAX_STEP);
            self.step(step);
            left -= step;
            self.record();
        }
    }

    fn record(&mut self) {
        let due = self
            .recorded
            .is_none_or(|last| self.now - last >= Duration::SECOND);
        if due {
            if self.history.len() == HISTORY {
                self.history.pop_front();
            }
            self.history.push_back(self.last);
            self.recorded = Some(self.now);
        }
    }

    fn step(&mut self, dt: Duration) {
        let target = self.battery.battery_target();
        if let Some((_, remaining)) = target
            && dt > remaining
        {
            self.step(remaining);
            self.step(dt - remaining);
            return;
        }
        let ceiling = self
            .inverter
            .curtailment()
            .map_or(self.rating, |fraction| self.rating * fraction);
        let (pv, curtailed) = self.pv.step(self.sun, ceiling, dt);
        let produced = pv.outflow();
        let load = self.load;
        // Without a setpoint the battery manages itself, as a hybrid
        // inverter's own controller does: it covers what the roof does not, and
        // stores what the house does not use.
        let battery = self.pack.as_mut().map_or(Power::ZERO, |p| {
            p.step(target.map_or(produced - load, |(power, _)| power), dt)
        });
        if target.is_some() {
            self.battery.advance_battery(dt);
        }
        let grid = load + battery - produced;
        let hours = dt.as_seconds_f64() / 3600.0;
        let previous = self.now;
        self.now += dt;
        self.watch_cap(-grid.get(), previous);
        self.produced_wh += produced.get() * hours;
        self.imported_wh += grid.get().max(0.0) * hours;
        self.exported_wh += (-grid.get()).max(0.0) * hours;
        let soc = self.pack.as_ref().map_or(0.0, |p| p.soc().fraction());
        self.inverter.set_inverter(
            produced.get(),
            self.produced_wh,
            100.0 * curtailed.get() / self.rating.get(),
        );
        self.meter
            .set_meter(grid.get(), self.imported_wh, self.exported_wh);
        self.battery.set_battery(soc, battery.get());
        self.last = Reading {
            at: self.now,
            grid_w: grid.get(),
            pv_w: produced.get(),
            available_w: self.sun.get(),
            battery_w: battery.get(),
            soc,
            load_w: load.get(),
            curtailment: self.inverter.curtailment(),
            setpoint_w: self.battery.battery_target().map(|(p, _)| p.get()),
            imported_wh: counter(self.imported_wh),
            exported_wh: counter(self.exported_wh),
            produced_wh: counter(self.produced_wh),
        };
    }

    /// Every step is judged, not only the recorded seconds: a HEMS that
    /// exports past the cap between two readings has still exported past it.
    fn watch_cap(&mut self, export_w: f64, previous: OffsetDateTime) {
        let Some(cap) = self.cap else { return };
        if export_w <= cap.get() + CAP_NOISE_W {
            return;
        }
        self.breach_steps += 1;
        let now = self.now;
        if let Some(b) = self.breaches.last_mut()
            && b.to == previous
        {
            b.to = now;
            if export_w > b.worst_w {
                b.worst_w = export_w;
                b.worst_at = now;
            }
        } else if self.breaches.len() < BREACHES {
            self.breaches.push(Breach {
                from: now,
                to: now,
                worst_w: export_w,
                worst_at: now,
            });
        }
    }

    /// Whether `unit` answers. A silent one is a device behind a gateway whose
    /// line is cut: the connection stays up, and every request to it fails.
    pub fn set_silent(&mut self, unit: u8, silent: bool) {
        self.silent.retain(|u| *u != unit);
        if silent {
            self.silent.push(unit);
        }
    }

    fn unit(&mut self, unit: u8) -> Result<&mut Unit, Outcome> {
        if self.silent.contains(&unit) {
            return Err(Outcome::NoSuchUnit);
        }
        match unit {
            UNIT_INVERTER => Ok(&mut self.inverter),
            UNIT_METER => Ok(&mut self.meter),
            UNIT_BATTERY if self.pack.is_some() => Ok(&mut self.battery),
            _ => Err(Outcome::NoSuchUnit),
        }
    }

    /// Which SunSpec model `address` falls in on `unit`, and where in its
    /// body: `(model, offset)`. `None` outside every model.
    #[must_use]
    pub fn locate(&mut self, unit: u8, address: u16) -> Option<(u16, u16)> {
        let mut at = ems_drv::testing::BASE + 2;
        loop {
            let header = self.read(unit, at, 2).ok()?;
            if header[0] == 0xFFFF {
                return None;
            }
            let body = at + 2;
            if (body..body + header[1]).contains(&address) {
                return Some((header[0], address - body));
            }
            at = body + header[1];
        }
    }

    /// Function code 3 on `unit`.
    ///
    /// # Errors
    /// The exception a device answers.
    pub fn read(&mut self, unit: u8, address: u16, count: u16) -> Result<Vec<u16>, Outcome> {
        self.unit(unit)?.read(address, count).map_err(refusal)
    }

    /// Function code 6 or 16 on `unit`, recorded with its outcome.
    ///
    /// # Errors
    /// The exception a device answers.
    pub fn write(&mut self, unit: u8, address: u16, values: &[u16]) -> Result<(), Outcome> {
        let outcome = match self.unit(unit) {
            Ok(device) => device.write(address, values).map_err(refusal),
            Err(absent) => Err(absent),
        };
        if self.writes.len() == WRITES {
            self.writes.pop_front();
        }
        self.writes.push_back(Write {
            at: self.now,
            unit,
            address,
            values: values.to_vec(),
            outcome: outcome.err().unwrap_or(Outcome::Accepted),
        });
        // A setpoint or a ceiling shows in the next reading, not a second later.
        self.step(Duration::ZERO);
        outcome
    }
}

fn refusal(refusal: Refusal) -> Outcome {
    match refusal {
        Refusal::Address => Outcome::IllegalAddress,
        Refusal::Value => Outcome::IllegalValue,
    }
}

/// A counter as the 32-bit register publishes it.
fn counter(wh: f64) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the register's range on the same line"
    )]
    let value = wh.clamp(0.0, f64::from(u32::MAX)).round() as u32;
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use ems_drv::testing::BASE;

    fn config() -> Config {
        Config {
            pv_kw: 8.0,
            battery_kwh: 10.0,
            battery_kw: 5.0,
            soc: 0.5,
            sun_kw: 0.0,
            load_kw: 0.5,
            start: OffsetDateTime::UNIX_EPOCH,
        }
    }

    /// Where model `id`'s body starts on `unit`, walking the chain as a
    /// gateway does.
    fn body(house: &mut Household, unit: u8, id: u16) -> u16 {
        let mut at = BASE + 2;
        loop {
            let header = house.read(unit, at, 2).expect("a header");
            if header[0] == id {
                return at + 2;
            }
            assert_ne!(header[0], 0xFFFF, "model {id} on unit {unit}");
            at += 2 + header[1];
        }
    }

    #[test]
    fn a_sunny_household_stores_its_surplus() {
        let mut house = Household::new(Config {
            sun_kw: 6.0,
            load_kw: 1.0,
            ..config()
        })
        .unwrap();
        house.advance(Duration::minutes(10));
        let r = house.reading();
        assert!((r.battery_w - 5_000.0).abs() < 1.0, "{r:?}");
        assert!(r.grid_w.abs() < 10.0, "{r:?}");
        assert!(r.soc > 0.5);
        assert_eq!(house.history().count(), 601);
    }

    #[test]
    fn every_step_past_the_cap_is_a_breach_and_one_run_is_one_episode() {
        // No battery: what the roof makes beyond the load is exported.
        let mut house = Household::new(Config {
            battery_kwh: 0.0,
            sun_kw: 3.0,
            load_kw: 0.5,
            ..config()
        })
        .unwrap();
        house.set_feed_in_cap(Some(Power::from_kw(4.0)));
        house.advance(Duration::seconds(5));
        assert_eq!(house.breaches(), [], "2.5 kW is under the cap");

        // The roof ramps, so a run starts a little after the sun does.
        house.set_sun(7.0).unwrap();
        house.advance(Duration::seconds(30));
        house.set_sun(3.0).unwrap();
        house.advance(Duration::seconds(30));
        house.set_sun(7.0).unwrap();
        house.advance(Duration::seconds(30));

        let b = house.breaches();
        assert_eq!(b.len(), 2, "{b:?}");
        assert!(b[0].to - b[0].from > Duration::seconds(20), "{b:?}");
        assert!((b[0].worst_w - 6_500.0).abs() < 50.0, "{b:?}");
        assert!(b[0].from <= b[0].worst_at && b[0].worst_at <= b[0].to);

        let steps = house.breach_steps();
        house.advance(Duration::milliseconds(500));
        assert_eq!(
            house.breach_steps(),
            steps + 1,
            "a half-second step is judged too"
        );
    }

    #[test]
    fn an_unwatched_household_records_no_breach() {
        let mut house = Household::new(Config {
            battery_kwh: 0.0,
            sun_kw: 8.0,
            ..config()
        })
        .unwrap();
        house.advance(Duration::seconds(10));
        house.set_feed_in_cap(Some(Power::from_kw(4.0)));
        house.set_feed_in_cap(None);
        house.advance(Duration::seconds(10));
        assert_eq!(house.breaches(), []);
        assert_eq!(house.feed_in_cap(), None);
    }

    #[test]
    fn a_setpoint_is_obeyed_and_lapses() {
        let mut house = Household::new(config()).unwrap();
        let control =
            body(&mut house, UNIT_BATTERY, 704) + ems_drv::testing::offset(704, "WSetEna");
        // 3 kW charging: model 704 counts discharge positive.
        let watts = (-3_000_i32).cast_unsigned();
        house
            .write(
                UNIT_BATTERY,
                control,
                &[1, 1, (watts >> 16) as u16, (watts & 0xFFFF) as u16],
            )
            .unwrap();
        house.advance(Duration::seconds(10));
        let r = house.reading();
        assert!((r.battery_w - 3_000.0).abs() < 1.0, "{r:?}");
        assert!((r.grid_w - 3_500.0).abs() < 1.0, "{r:?}");
        assert_eq!(r.setpoint_w, Some(3_000.0));
        house.advance(Duration::seconds(25));
        assert_eq!(house.reading().setpoint_w, None, "it reverts after 30 s");
    }

    #[test]
    fn a_ceiling_holds_the_roof_down() {
        let mut house = Household::new(Config {
            sun_kw: 8.0,
            battery_kwh: 0.0,
            ..config()
        })
        .unwrap();
        let controls = body(&mut house, UNIT_INVERTER, 123);
        house
            .write(
                UNIT_INVERTER,
                controls + ems_drv::testing::offset(123, "WMaxLimPct"),
                &[50, 0, 0, 0, 1],
            )
            .unwrap();
        house.advance(Duration::seconds(30));
        let r = house.reading();
        assert!((r.pv_w - 4_000.0).abs() < 1.0, "{r:?}");
        assert_eq!(r.curtailment, Some(0.5));
    }

    #[test]
    fn a_refused_write_is_recorded() {
        let mut house = Household::new(config()).unwrap();
        assert_eq!(
            house.write(UNIT_METER, BASE + 10, &[1]),
            Err(Outcome::IllegalAddress)
        );
        assert_eq!(house.write(9, BASE, &[1]), Err(Outcome::NoSuchUnit));
        let outcomes: Vec<_> = house.writes().map(|w| w.outcome).collect();
        assert_eq!(outcomes, [Outcome::IllegalAddress, Outcome::NoSuchUnit]);
    }

    #[test]
    fn a_write_is_located_in_its_model() {
        let mut house = Household::new(config()).unwrap();
        let control = body(&mut house, UNIT_BATTERY, 704);
        assert_eq!(house.locate(UNIT_BATTERY, control + 3), Some((704, 3)));
        assert_eq!(house.locate(UNIT_BATTERY, BASE), None);
    }

    #[test]
    fn counters_add_up_to_what_crossed() {
        let mut house = Household::new(Config {
            battery_kwh: 0.0,
            load_kw: 2.0,
            ..config()
        })
        .unwrap();
        house.advance(Duration::hours(1));
        assert_eq!(house.reading().imported_wh, 2_000);
    }

    #[test]
    fn a_day_steps_in_well_under_a_second() {
        let mut house = Household::new(Config {
            sun_kw: 3.0,
            ..config()
        })
        .unwrap();
        let started = std::time::Instant::now();
        house.advance(Duration::DAY);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(house.history().count(), HISTORY);
    }

    #[test]
    fn nonsense_is_refused() {
        for bad in [
            Config {
                pv_kw: 0.0,
                ..config()
            },
            Config {
                soc: 1.5,
                ..config()
            },
            Config {
                load_kw: f64::NAN,
                ..config()
            },
            Config {
                sun_kw: -1.0,
                ..config()
            },
            Config {
                battery_kw: 0.0,
                ..config()
            },
        ] {
            assert!(Household::new(bad).is_err(), "{bad:?}");
        }
    }
}
