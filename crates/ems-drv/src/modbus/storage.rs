//! Commissioned model 704 watt-mode profile used by the virtual house.
use super::decode;
use super::{
    Command, CommandOutcome, DriverError, DriverEvent, Kind, LinkState, Pending, Power, Purpose,
    Request, Response, ResponseBody, SunSpec,
};
use time::{Duration, OffsetDateTime};

use crate::{Now, Steady};

/// The registers of model 704's body: its points and the four power-factor groups.
const LEN: u16 = 65;

/// The enable register, which the three setpoint registers follow.
fn enable_offset() -> Option<u16> {
    decode::offset(704, "WSetEna")
}

/// What model 704 says about the active-power setpoint. `None` for a point the
/// device does not implement, or whose scale factor is not zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Setpoint {
    enabled: Option<bool>,
    mode: Option<u32>,
    watts: Option<i32>,
    reverts_enabled: Option<bool>,
    revert_after: Option<u32>,
    reverts_in: Option<u32>,
}

/// `WSetMod`: the setpoint is in watts rather than in per cent.
const WATTS: u32 = 1;

impl Setpoint {
    fn parse(body: &[u16]) -> Option<Self> {
        let model = decode::model(704, body)?;
        let state = |name| match model.get(name).ok()?.as_enum()?.value() {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        let count = |name| {
            let value = model.get(name).ok()?.as_decimal()?;
            (value.exponent() == 0).then(|| value.mantissa())
        };
        Some(Self {
            enabled: state("WSetEna"),
            mode: model
                .get("WSetMod")
                .ok()
                .and_then(|v| v.as_enum())
                .map(sunspec_kit::Enum::value),
            watts: count("WSet").and_then(|w| w.try_into().ok()),
            reverts_enabled: state("WSetEnaRvrt"),
            revert_after: count("WSetRvrtTms").and_then(|s| s.try_into().ok()),
            reverts_in: count("WSetRvrtRem").and_then(|s| s.try_into().ok()),
        })
    }
}

#[derive(Debug)]
pub(super) struct Control {
    charge: Power,
    discharge: Power,
    profile_at: Option<Steady>,
    confirmed: Option<(i32, Steady)>,
    release_needed: bool,
    last_confirmed: Option<OffsetDateTime>,
}

impl Control {
    pub(super) fn reset(&mut self) {
        self.profile_at = None;
        self.confirmed = None;
        self.release_needed = false;
    }

    pub(super) fn observe(&mut self, words: &[u16], now: Now) {
        self.profile_at = None;
        let Some(m) = Setpoint::parse(words) else {
            self.confirmed = None;
            return;
        };
        if !eligible(&m) {
            self.confirmed = None;
            return;
        }
        self.profile_at = Some(now.steady);
        self.release_needed = m.enabled == Some(true);
        if !self.release_needed || self.confirmed.is_some_and(|(w, _)| Some(w) != m.watts) {
            self.confirmed = None;
        }
    }
}

fn eligible(m: &Setpoint) -> bool {
    matches!(
        (m.enabled, m.reverts_in),
        (Some(false), Some(0)) | (Some(true), Some(1..=30))
    ) && m.mode == Some(WATTS)
        && m.watts.is_some()
        && m.reverts_enabled == Some(false)
        && m.revert_after == Some(30)
}

impl SunSpec {
    /// Enable the 30-second reversion profile on a commissioned battery.
    #[must_use]
    pub fn with_storage_limits(mut self, charge: Power, discharge: Power) -> Self {
        self.storage = Some(Control {
            charge,
            discharge,
            profile_at: None,
            confirmed: None,
            release_needed: false,
            last_confirmed: None,
        });
        self
    }

    pub(super) fn storage_feedback(&self, now: Now) -> Option<crate::StorageFeedback> {
        let s = self.storage.as_ref()?;
        let fresh = self.link == LinkState::Up
            && s.profile_at
                .is_some_and(|t| now.steady - t <= Duration::seconds(5));
        Some(crate::StorageFeedback {
            pending: fresh
                && self.pending.as_ref().is_some_and(|p| {
                    matches!(
                        p.purpose,
                        Purpose::StorageWrite { .. } | Purpose::StorageReadback { .. }
                    )
                }),
            autonomous: fresh && !s.release_needed,
            confirmed: s
                .confirmed
                .filter(|(_, at)| fresh && now.steady - *at < Duration::seconds(30))
                .map(|(w, _)| Power::new(-f64::from(w))),
            last_confirmed: s.last_confirmed,
        })
    }

    pub(super) fn command_storage(
        &mut self,
        command: &Command,
        now: Now,
    ) -> Result<(), DriverError> {
        let state = self.storage.as_mut().expect("commissioned storage");
        if self.link != LinkState::Up
            || self.kind != Some(Kind::Battery)
            || !self.models.has(701)
            || state
                .profile_at
                .is_none_or(|t| now.steady - t > Duration::seconds(5))
        {
            return Err(DriverError::NotConnected);
        }
        let target = match command {
            Command::OnOff(false) if !state.release_needed => return Ok(()),
            Command::OnOff(false) => None,
            Command::ActivePower(p)
                if p.is_finite()
                    && p.get() <= state.charge.get()
                    && -p.get() <= state.discharge.get()
                    && p.get().abs() <= f64::from(i32::MAX) =>
            {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "bounded above, truncate towards zero within the guard envelope"
                )]
                let watts = -p.get() as i32;
                if state
                    .confirmed
                    .is_some_and(|(w, t)| w == watts && now.steady - t < Duration::seconds(12))
                {
                    return Ok(());
                }
                Some(watts)
            }
            _ => {
                return Err(DriverError::Refused(
                    "target outside commissioned storage envelope".into(),
                ));
            }
        };
        // A newer decision supersedes a write that is still waiting for transport.
        if let Some(p) = &self.pending
            && matches!(p.purpose, Purpose::StorageWrite { .. })
            && self
                .outbox
                .last()
                .is_some_and(|r| r.transaction() == p.transaction)
        {
            self.outbox.pop();
            self.pending = None;
        }
        // A subsequent control tick recomputes the target. Never enqueue an old decision behind a poll.
        if self.pending.is_some() {
            return Ok(());
        }
        let body = self
            .models
            .iter()
            .find_map(|(id, base, len)| (id == 704 && len >= LEN).then_some(base))
            .ok_or(DriverError::NotConnected)?;
        let address = body
            .checked_add(enable_offset().ok_or(DriverError::NotConnected)?)
            .ok_or(DriverError::NotConnected)?;
        let values = target.map_or_else(
            || vec![0],
            |w| {
                let [a, b, c, d] = w.to_be_bytes();
                vec![1, 1, u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])]
            },
        );
        let transaction = self.transaction();
        let request = Request::write(transaction, self.unit, address, &values)
            .map_err(|e| DriverError::Unsupported(e.to_string()))?;
        if let Some(state) = self.storage.as_mut() {
            state.confirmed = None;
            state.release_needed = true;
        }
        self.outbox.push(request);
        self.pending = Some(Pending {
            transaction,
            at: now.steady,
            purpose: Purpose::StorageWrite { address, target },
        });
        Ok(())
    }

    pub(super) fn handle_storage(
        &mut self,
        pending: &Pending,
        response: &Response,
        now: Now,
    ) -> bool {
        let target = match pending.purpose {
            Purpose::StorageWrite { address, target } => {
                let count = if target.is_some() { 4 } else { 1 };
                if response.body == (ResponseBody::WriteAccepted { address, count })
                    && let Some(body) = enable_offset().and_then(|o| address.checked_sub(o))
                {
                    self.read(
                        body,
                        LEN,
                        Purpose::StorageReadback {
                            target,
                            sent: pending.at,
                        },
                        now,
                    );
                    return true;
                }
                target
            }
            Purpose::StorageReadback { target, sent } => {
                if let ResponseBody::Registers(words) = &response.body
                    && response.function == 3
                    && words.len() == usize::from(LEN)
                    && let Some(m) = Setpoint::parse(words)
                    && eligible(&m)
                {
                    let confirmed = match target {
                        Some(w) => {
                            m.enabled == Some(true)
                                && m.watts == Some(w)
                                && m.reverts_in.is_some_and(|t| t > 0)
                        }
                        None => m.enabled == Some(false) && m.reverts_in == Some(0),
                    };
                    if confirmed {
                        let state = self.storage.as_mut().expect("storage readback");
                        state.last_confirmed = Some(now.wall);
                        state.confirmed = target.map(|w| (w, sent));
                        state.release_needed = target.is_some();
                        self.events.push(DriverEvent::Command(CommandOutcome {
                            accepted: true,
                            confirmed: target.map(|w| Power::new(-f64::from(w))),
                            at: now.wall,
                            detail: None,
                        }));
                        return true;
                    }
                }
                target
            }
            _ => return false,
        };
        self.events.push(DriverEvent::Command(CommandOutcome {
            accepted: false,
            confirmed: None,
            at: now.wall,
            detail: Some(format!("battery setting {target:?} was not confirmed")),
        }));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Driver;
    use crate::modbus::Cadence;
    use crate::testing::offset;
    use ems_core::prelude::AssetId;

    fn profile() -> Vec<u16> {
        let mut words = vec![0; usize::from(LEN)];
        words[usize::from(offset(704, "WSetMod"))] = 1;
        words[usize::from(offset(704, "WSetRvrtTms") + 1)] = 30;
        words
    }

    #[test]
    fn storage_requires_matching_unit_echo_readback_and_live_profile() {
        let now = Now::simulated(OffsetDateTime::UNIX_EPOCH);
        let power = Power::new(1000.0);
        let mut driver = SunSpec::new(AssetId::new("pack").unwrap(), 3, Cadence::default())
            .with_storage_limits(power, power);
        driver.kind = Some(Kind::Battery);
        driver.link = LinkState::Up;
        driver.models.insert(701, 100, 153);
        driver.models.insert(704, 300, LEN);
        let setpoint = Command::ActivePower(power);
        for point in [
            offset(704, "WSet_SF"),
            offset(704, "WSetRvrtTms") + 1,
            offset(704, "WSetMod"),
            offset(704, "WSetEnaRvrt"),
        ] {
            let mut wrong = profile();
            wrong[usize::from(point)] = 2;
            driver.storage.as_mut().unwrap().observe(&wrong, now);
            assert!(driver.command(&setpoint, now).is_err());
            assert!(driver.poll_transmit().is_none());
        }
        driver.storage.as_mut().unwrap().observe(&profile(), now);
        assert!(
            driver
                .command(&Command::ActivePower(power * 2.0), now)
                .is_err()
        );
        driver.command(&setpoint, now).unwrap();
        assert!(driver.storage_feedback(now).unwrap().pending);
        driver.due = Some(now.steady);
        assert_eq!(
            driver.poll_deadline(),
            Some(now.steady + driver.cadence.timeout)
        );
        let pending = driver.pending.clone().unwrap();
        let Purpose::StorageWrite { address, .. } = pending.purpose else {
            panic!("expected storage write")
        };
        let mut reply = Response {
            transaction: pending.transaction,
            unit: 2,
            function: 16,
            body: ResponseBody::WriteAccepted { address, count: 4 },
        };
        driver.handle(&reply, now);
        assert!(driver.pending.is_some());
        reply.unit = 3;
        reply.body = ResponseBody::WriteAccepted { address, count: 3 };
        driver.handle(&reply, now);
        assert!(driver.storage_feedback(now).unwrap().confirmed.is_none());
        assert!(driver.pending.is_none());
        assert!(!driver.storage_feedback(now).unwrap().pending);
        driver.command(&setpoint, now).unwrap();
        reply.transaction = driver.pending.as_ref().unwrap().transaction;
        reply.body = ResponseBody::WriteAccepted { address, count: 4 };
        driver.handle(&reply, now);
        let read = driver.pending.as_ref().unwrap().transaction;
        driver.handle(
            &Response {
                transaction: read,
                unit: 3,
                function: 3,
                body: ResponseBody::Registers(profile()),
            },
            now,
        );
        assert!(
            driver
                .storage_feedback(now)
                .unwrap()
                .last_confirmed
                .is_none()
        );
        driver.on_link(LinkState::Down, now);
        driver.on_link(LinkState::Up, now);
        assert!(driver.command(&setpoint, now).is_err());
        assert!(driver.storage_feedback(now).unwrap().confirmed.is_none());
    }
}
