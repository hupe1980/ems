//! § 9 EEG — how much of a roof may feed in, and § 51 EEG — what a negative
//! price does to its payment.
//!
//! Two limits apply to what a photovoltaic system may push into the grid, and
//! they have different references:
//!
//! * the **statutory share** is a fraction of the *installed* power of a plant;
//! * the **EEBUS `MGCP` feed-in factor** (`[MGCP-011]`) is a fraction of the
//!   *cumulated nominal AC power* of the inverters in the building.
//!
//! Inverters are routinely undersized against the modules, so the two differ on
//! almost every real installation. [`FeedInLimits::ceiling`] takes the smaller,
//! which is the only reading that satisfies both.
//!
//! # Which share
//!
//! The commissioning date picks the law and stays with the plant (§ 100 Abs. 1
//! EEG 2027). Until the network operator's first successful control test:
//!
//! | Commissioned | Below 100 kW |
//! |---|---|
//! | before 2023 | 70 %, if that is how the plant met its duty (declared) |
//! | 01.01.2023 – 24.02.2025 | none (§ 100 Abs. 3b EEG 2023) |
//! | 25.02.2025 – 31.12.2026 | 60 % (§ 9 Abs. 2 EEG 2023) |
//! | from 01.01.2027, below 20 kW | 50 % (§ 9 Abs. 2 S. 1 Nr. 3 lit. a EEG 2027) |
//! | from 01.01.2027, 20 kW and more | 50 % **for good**: neither the test nor direct marketing lifts it (§ 9 Abs. 2b EEG 2027) |
//! | from 01.01.2027, below 20 kW, on a building with 20 kW and more | 60 % (§ 9 Abs. 2 S. 1 Nr. 2 lit. b EEG 2027) |
//!
//! The last two rows differ in whose plants count. The bands of Abs. 2 take every
//! plant on the building, whoever owns it (§ 9 Abs. 3 S. 1); the permanent share
//! of Abs. 2b takes those of the same operator (S. 5). The plants of others are a
//! declared fact, [`Para9Status::others_dc`].
//!
//! A Steckersolargerät within both of its size tests is outside every share, and
//! a plant whose operator declared zero feed-in is held at zero (§ 9 Abs. 2c).
//! The 2 kW belong to the Steckersolargerät: they are no lower bound for a roof.
//!
//! From 2023 on the answers are [`eeg`]'s, which cites the provision behind each.
//! The EEG 2027 is BGBl. 2026 I Nr. 426 of 23.12.2026, in force from 01.01.2027.

use ems_core::asset::{Asset, PvArray};
use ems_core::prelude::{Power, Site};
use rust_decimal::Decimal;
use time::Date;

pub use ems_core::asset::{CapRelief, Para9Status};

/// The day the Solarspitzengesetz took effect: a plant commissioned from here to
/// the end of 2026 is in the 60 % regime.
pub const SOLARSPITZEN_START: Date = time::macros::date!(2025 - 02 - 25);

/// The first day of the window § 100 Abs. 3b EEG 2023 exempts. A plant from
/// before it carries the duty of its own version of the law, see
/// [`Para9Status::legacy_70_percent`].
pub const EXEMPT_WINDOW_START: Date = time::macros::date!(2023 - 01 - 01);

/// The first day of the EEG 2027 (BGBl. 2026 I Nr. 426, Art. 9).
pub const EEG_2027_START: Date = time::macros::date!(2027 - 01 - 01);

/// The installed power a Steckersolargerät may have and stay outside the
/// shares, § 9 Abs. 2 EEG.
pub const STECKERSOLAR_MAX_DC: Power = Power::new_const(2_000.0);

/// The inverter power the same exemption allows.
///
/// The statute says 800 **Voltampere**. A household micro-inverter is rated at
/// unity power factor, so its nameplate watts and its voltamperes are the same
/// number.
pub const STECKERSOLAR_MAX_AC: Power = Power::new_const(800.0);

/// Which statutory limitation a plant's own feed-in is under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum StatutoryLimit {
    /// The operator declared zero feed-in, § 3 Nr. 36b and § 9 Abs. 2c EEG 2027.
    Zero,
    /// 50 % until the control test, § 9 Abs. 2 S. 1 Nr. 3 lit. a EEG 2027.
    Cap50,
    /// 50 % for good, § 9 Abs. 2b EEG 2027: a roof from 20 kW to below 100 kW.
    Cap50Permanent,
    /// 60 % until the control test, § 9 Abs. 2 S. 1 Nr. 2 lit. b and Nr. 3
    /// EEG 2023.
    Cap60,
    /// 60 % until the control test, § 9 Abs. 2 S. 1 Nr. 2 lit. b EEG 2027: a roof
    /// below 20 kW on a building where the plants of others make it 20 kW or more.
    Cap60Shared,
    /// The 70 % a plant from before 2023 chose instead of equipment the network
    /// operator could reduce it with, § 100 Abs. 3 S. 2 Nr. 2 EEG 2023.
    Cap70Legacy,
}

impl StatutoryLimit {
    /// The share of the installed power this limitation allows.
    #[must_use]
    pub const fn fraction(self) -> f64 {
        match self {
            Self::Zero => 0.0,
            Self::Cap50 | Self::Cap50Permanent => 0.5,
            Self::Cap60 | Self::Cap60Shared => 0.6,
            Self::Cap70Legacy => 0.7,
        }
    }

    /// The provision it rests on, as a household is shown it.
    #[must_use]
    pub const fn citation(self) -> &'static str {
        match self {
            Self::Zero => "§ 9 Abs. 2c EEG 2027",
            Self::Cap50 => "§ 9 Abs. 2 S. 1 Nr. 3 EEG 2027",
            Self::Cap50Permanent => "§ 9 Abs. 2b EEG 2027",
            Self::Cap60 => "§ 9 Abs. 2 EEG 2023",
            Self::Cap60Shared => "§ 9 Abs. 2 S. 1 Nr. 2 lit. b EEG 2027",
            Self::Cap70Legacy => "§ 100 Abs. 3 EEG 2023",
        }
    }
}

/// What the site's generation looks like to § 9 EEG.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct GenerationProfile {
    /// Installed DC power — the reference of the statutory share.
    pub installed_dc: Power,
    /// Cumulated nominal AC power of the inverters — the reference of the
    /// EEBUS `MGCP` feed-in factor.
    pub installed_ac_nominal: Power,
    /// When the system went into operation.
    #[cfg_attr(
        feature = "serde",
        serde(default, with = "ems_core::wire::iso_date::option")
    )]
    pub commissioned_at: Option<Date>,
    /// The § 9 EEG facts the installer declared about this system.
    #[cfg_attr(feature = "serde", serde(default))]
    pub para9: Para9Status,
}

impl GenerationProfile {
    /// Whether this is a Steckersolargerät the statute leaves alone.
    ///
    /// All three conditions of § 9 Abs. 2 S. 4 EEG, and the declaration is the
    /// one that carries the weight: *"Steckersolargeräte mit einer installierten
    /// Leistung von insgesamt bis zu 2 Kilowatt und mit einer
    /// Wechselrichterleistung von insgesamt bis zu 800 Voltampere, die hinter
    /// der Entnahmestelle eines Letztverbrauchers betrieben werden"*. The two
    /// numbers bound a Steckersolargerät; they do not turn a small roof array
    /// into one.
    #[must_use]
    pub fn is_exempt_steckersolargeraet(&self) -> bool {
        self.para9.steckersolargeraet
            && self.installed_dc <= STECKERSOLAR_MAX_DC
            && self.installed_ac_nominal <= STECKERSOLAR_MAX_AC
    }

    /// Which statutory limitation this plant's feed-in is under, if any: the
    /// table in the [module documentation](self).
    ///
    /// An **unknown** commissioning date leaves the feed-in unlimited, because
    /// every limitation is tied to one and applying a cap to a plant the statute
    /// may never have reached would curtail a household for nothing. That is the
    /// opposite default from § 14a participation, where silence risks exceeding
    /// a network operator's limit.
    #[must_use]
    pub fn statutory_limit(&self) -> Option<StatutoryLimit> {
        self.limit_within(self.installed_dc)
    }

    /// [`Self::statutory_limit`], with `group` the operator's plants § 9 Abs. 3
    /// S. 5 EEG adds up, this one included. Those of others come on top of it for
    /// the bands of Abs. 2 (S. 1).
    fn limit_within(&self, group: Power) -> Option<StatutoryLimit> {
        if self.para9.zero_feed_in {
            return Some(StatutoryLimit::Zero);
        }
        let commissioned = self.commissioned_at?;
        if commissioned < EXEMPT_WINDOW_START {
            // The plant's own version of the law, which ends with the same test.
            return (self.para9.legacy_70_percent && !self.para9.relief.lifts_cap())
                .then_some(StatutoryLimit::Cap70Legacy);
        }
        // Every fact `eeg` asks for is stated, so an error is a defect. A cap
        // staying on costs feed-in; lifting it wrongly feeds in above the law.
        let (small, strictest) = if commissioned >= EEG_2027_START {
            (StatutoryLimit::Cap50, StatutoryLimit::Cap50Permanent)
        } else {
            (StatutoryLimit::Cap60, StatutoryLimit::Cap60)
        };
        let share = |tested| self.share_of_eeg(commissioned, group, tested);
        match (
            share(self.para9.relief == CapRelief::ImsysWithControl),
            share(true),
        ) {
            (Some(now), _) if now == Decimal::ONE_HUNDRED => None,
            (Some(now), Some(after)) if after == Decimal::ONE_HUNDRED => Some(
                if commissioned >= EEG_2027_START && now == Decimal::from(60) {
                    StatutoryLimit::Cap60Shared
                } else {
                    small
                },
            ),
            _ => Some(strictest),
        }
    }

    /// The percentage of its power `eeg` lets this plant feed in before or after
    /// its control test, 100 where no fixed share applies. `None` when it cannot
    /// answer.
    fn share_of_eeg(&self, commissioned: Date, group: Power, tested: bool) -> Option<Decimal> {
        use eeg::{CapGroup, ControlTest, Plant, Solar};

        let since = eeg::Date::try_from(commissioned).ok()?;
        // The answer is the same on every day until the test; the first day
        // `eeg` answers for is the Solarspitzengesetz's.
        let on = eeg::Date::try_from(commissioned.max(SOLARSPITZEN_START)).ok()?;
        let building = group + self.para9.others_dc.unwrap_or(Power::ZERO);
        let mut plant = Plant::solar(
            Solar::Building {
                full_feed_in: false,
            },
            // Arrays years apart are merged into one profile, but not one plant.
            kilowatt(self.installed_dc.min(group))?,
            since,
        )
        .with_cap_group(CapGroup::new(kilowatt(building)?, kilowatt(group)?).ok()?)
        .with_direct_marketing(self.para9.relief == CapRelief::DirektvermarktungFernsteuerbar)
        .with_control_test(if tested {
            ControlTest::Passed(on)
        } else {
            ControlTest::Pending
        });
        if self.is_exempt_steckersolargeraet() {
            plant = plant.with_plug_in();
        }
        plant
            .feed_in_cap(on)
            .ok()
            .map(|cap| cap.value().share.unwrap_or(Decimal::ONE_HUNDRED))
    }

    /// The ceiling the statutory limitation puts on feed-in, if one applies.
    #[must_use]
    pub fn statutory_cap(&self) -> Option<Power> {
        self.statutory_limit()
            .map(|limit| self.installed_dc * limit.fraction())
    }
}

fn kilowatt(power: Power) -> Option<eeg::Kilowatt> {
    Decimal::try_from(power.kw())
        .ok()
        .and_then(|kw| eeg::Kilowatt::new(kw.round_dp(3)).ok())
}

/// Everything currently limiting feed-in at the connection point.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FeedInLimits {
    /// The statutory share in watts, when one applies.
    pub statutory_cap: Option<Power>,
    /// The EEBUS `MGCP` feed-in power limitation factor, a fraction in `[0, 1]`
    /// of the cumulated nominal AC power (`[MGCP-011]`).
    pub mgcp_factor: Option<f64>,
    /// An absolute limit from an active LPP session — the same write as
    /// `[LPC-011]` with the direction flipped, which is why one machine serves
    /// both (see [`crate::lpc`]).
    pub lpp_limit: Option<Power>,
}

impl FeedInLimits {
    /// Collect the limits that apply to a generation profile.
    #[must_use]
    pub fn for_profile(
        profile: &GenerationProfile,
        mgcp_factor: Option<f64>,
        lpp_limit: Option<Power>,
    ) -> Self {
        Self {
            statutory_cap: profile.statutory_cap(),
            mgcp_factor,
            lpp_limit,
        }
    }

    /// The largest feed-in permitted, as a non-negative magnitude.
    ///
    /// `None` means nothing is limiting feed-in. The three sources have
    /// different references, so they are resolved into watts first and the
    /// smallest wins.
    #[must_use]
    pub fn ceiling(&self, profile: &GenerationProfile) -> Option<Power> {
        let from_factor = self.factor_ceiling(profile);
        [self.statutory_cap, from_factor, self.lpp_limit]
            .into_iter()
            .flatten()
            .reduce(Power::min)
    }

    /// The ceiling the EEBUS `MGCP` feed-in factor implies, if one was received.
    #[must_use]
    pub fn factor_ceiling(&self, profile: &GenerationProfile) -> Option<Power> {
        self.mgcp_factor
            .filter(|f| f.is_finite() && *f >= 0.0)
            .map(|f| profile.installed_ac_nominal * f.min(1.0))
    }

    /// Why the ceiling has the value it has — for the reason chain a user sees.
    ///
    /// The three sources are named separately because they are three different
    /// conversations: an LPP session is the network operator reducing this
    /// house right now, the `MGCP` factor is the § 9 EEG limitation announced
    /// over the wire, and the statutory cap is the law applying by itself.
    /// Reporting the factor as an LPP session would tell the household the
    /// operator had intervened when it had not.
    #[must_use]
    pub fn binding_rule(
        &self,
        profile: &GenerationProfile,
    ) -> Option<ems_core::prelude::GuardRule> {
        use ems_core::prelude::GuardRule;
        let ceiling = self.ceiling(profile)?;
        // A live session first, because a network operator asking for something
        // right now is the most specific thing that can be happening. Everything
        // else — the wire's announcement of the statutory limit, and the statute
        // applying by itself — is § 9 EEG, and saying so is the whole point:
        // reporting the feed-in factor as an LPP session tells a household the
        // operator intervened when it did not.
        if self.lpp_limit == Some(ceiling) {
            Some(GuardRule::Lpp)
        } else {
            Some(GuardRule::Para9Cap)
        }
    }
}

impl GenerationProfile {
    /// The § 9 EEG facts of one array.
    #[must_use]
    pub fn of_array(pv: &PvArray) -> Self {
        Self {
            installed_dc: pv.kwp_dc,
            installed_ac_nominal: pv.ac_nominal,
            commissioned_at: pv.meta.commissioned_at,
            para9: pv.para9,
        }
    }

    /// The § 9 EEG facts of a whole site, summed over its arrays.
    ///
    /// `None` when the site has no photovoltaic system at all — there is nothing
    /// for the cap to apply to, and returning a zero-sized profile would answer
    /// "capped at 0 kW", which is the wrong kind of wrong.
    ///
    /// Four readings are deliberate, and every one of them is about the fact
    /// that all three limitations are measured at the **Verknüpfungspunkt**
    /// rather than at an inverter.
    ///
    /// The **capacities add up**, because § 9 Abs. 3 measures the installierte
    /// Leistung at one connection point and a household that splits a roof
    /// across two inverters has not thereby left the size class. The **relief**
    /// counts as lifted only when it is lifted for *every* array: an intelligent
    /// metering system with a control device reaching one of two inverters does
    /// not lift the cap on the other. A **Steckersolargerät stops being one**
    /// the moment it shares a connection point with a second array — § 9 Abs. 2
    /// S. 4 exempts a device operated behind a Letztverbraucher's Entnahmestelle,
    /// not one inverter of a roof installation. And **one legacy array on the
    /// 70 % limitation holds the whole point to it**, because that is where
    /// § 100 Abs. 3 S. 2 Nr. 2 asks the question.
    #[must_use]
    pub fn of_site(site: &Site) -> Option<Self> {
        let mut profile: Option<Self> = None;
        for asset in &site.assets {
            let Asset::Pv(pv) = asset else { continue };
            let next = Self::of_array(pv);
            profile = Some(match profile {
                None => next,
                Some(acc) => Self {
                    installed_dc: acc.installed_dc + next.installed_dc,
                    installed_ac_nominal: acc.installed_ac_nominal + next.installed_ac_nominal,
                    // The oldest date, because the cap turns on the *system*
                    // reaching the size class, and a later extension does not
                    // make the original array new.
                    commissioned_at: match (acc.commissioned_at, next.commissioned_at) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    },
                    // The relief is lifted only where it is lifted for
                    // **every** array; a Steckersolargerät stops being one the
                    // moment a second array shares its connection point; and
                    // one legacy array on the 70 % limitation holds the whole
                    // Verknüpfungspunkt to it, because that is where § 100
                    // Abs. 3 S. 2 Nr. 2 measures.
                    para9: Para9Status {
                        relief: if acc.para9.relief.lifts_cap() && next.para9.relief.lifts_cap() {
                            acc.para9.relief
                        } else {
                            CapRelief::None
                        },
                        // The earlier fitting, because § 51 Abs. 2 Nr. 1 asks
                        // when *the plant* got an intelligent metering system
                        // and a Verknüpfungspunkt has one meter.
                        imsys_since: match (acc.para9.imsys_since, next.para9.imsys_since) {
                            (Some(a), Some(b)) => Some(a.min(b)),
                            (a, b) => a.or(b),
                        },
                        steckersolargeraet: false,
                        legacy_70_percent: acc.para9.legacy_70_percent
                            || next.para9.legacy_70_percent,
                        // Zero is measured at the connection point too.
                        zero_feed_in: acc.para9.zero_feed_in || next.para9.zero_feed_in,
                        // Neighbours of one building, named once per array.
                        others_dc: match (acc.para9.others_dc, next.para9.others_dc) {
                            (Some(a), Some(b)) => Some(a.max(b)),
                            (a, b) => a.or(b),
                        },
                    },
                },
            });
        }
        profile
    }
}

/// What § 51 EEG does to this plant in a quarter hour with a negative spot price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NegativePrices {
    /// The support is paid. The ordinary answer for a German household roof:
    /// commissioned before 2016, or under a version of the rule that exempts
    /// its size, or below 2 kW.
    Paid,
    /// From this day on, the anzulegender Wert is zero in every quarter hour
    /// with a negative spot price.
    ZeroedFrom(Date),
    /// It cannot be said, and why.
    Unknown(Para51Gap),
}

/// What is missing to say whether a negative quarter hour is paid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Para51Gap {
    /// The version of the rule follows the commissioning date.
    #[error(
        "the roof has no commissioning date, and the version of § 51 EEG that governs it follows \
         that date"
    )]
    Commissioned,
    /// A control device is declared in operation and the meter's date is not.
    #[error(
        "an intelligent metering system is declared in operation without the date it was \
         installed, and § 51 Abs. 2 Nr. 1 EEG exempts the roof until the end of that year"
    )]
    MeterInstalled,
    /// The version that governs a large plant looks at runs of hours.
    #[error(
        "a roof of this size and year loses its support only in long runs of negative hours \
         (§ 100 EEG), which this box does not settle"
    )]
    RunsOfHours,
    /// The version that governs it needs a price nobody has defined yet: from
    /// 2030, § 51 Abs. 1 Nr. 2 EEG 2027 also looks at an Intraday-Referenzpreis.
    #[error("the § 51 EEG rule for a roof commissioned on this date cannot be applied yet")]
    NotSettled,
}

/// What § 51 EEG does to this plant, under the version that governs it.
///
/// The rule is [`eeg`]'s, which cites each version and checks it against the
/// transmission system operators' published tables. What decides it for a
/// household roof:
///
/// * **The commissioning date** picks the version. § 51 as it reads today
///   zeroes every negative quarter hour, for a plant commissioned from
///   25.02.2025. The versions before it look at runs of hours and exempt every
///   plant below 400 kW (2023 and 2024) or 500 kW (2016 to 2022), so a roof of
///   2022 keeps its tariff whatever its meter does.
///   A plant of 2027 to 2029 follows the same rule in the EEG 2027, whose Nr. 1
///   exempts it only while the network operator takes its electricity. Payments
///   under that law wait for the European Commission's approval (§ 104).
/// * **The size and the meter** exempt a plant under today's version: below
///   2 kW (§ 51 Abs. 2 Nr. 2), and below 100 kW *until the end of the calendar
///   year in which it is fitted with an intelligent metering system* (Nr. 1). A
///   meter fitted in March leaves that whole year paid. Nr. 1 asks about the
///   **fitting** and not about the Ansteuerbarkeit test § 9 Abs. 2 wants, which
///   is why [`Para9Status::imsys_since`] is a separate fact from
///   [`CapRelief::ImsysWithControl`]. A roof that declares neither has no such
///   meter.
///
/// The answer goes on `ems_tariff::FeedIn`, where it reaches both remuneration
/// schemes, because § 51 reduces the *anzulegender Wert* both are computed from
/// (§ 53 Abs. 1 and Anlage 1 zu § 23a Nr. 1).
#[must_use]
pub fn negative_prices(profile: &GenerationProfile) -> NegativePrices {
    use eeg::{Granularity, Plant, SmartMeter, Solar};

    let Some(commissioned) = profile.commissioned_at else {
        return NegativePrices::Unknown(Para51Gap::Commissioned);
    };
    // A date `eeg` cannot hold lies centuries away from any version of the law.
    let Ok(since_day) = eeg::Date::try_from(commissioned) else {
        return NegativePrices::Unknown(Para51Gap::NotSettled);
    };
    let installed = profile
        .para9
        .imsys_since
        .and_then(|since| eeg::Date::try_from(since).ok());
    let meter = match installed {
        Some(since) => Some(SmartMeter::Installed(since)),
        None if profile.para9.relief == CapRelief::ImsysWithControl => None,
        None => Some(SmartMeter::None),
    };
    // Full or partial feed-in sets the tariff and not this rule.
    let building = Solar::Building {
        full_feed_in: false,
    };
    let Some(capacity) = kilowatt(profile.installed_dc) else {
        // No roof, so nothing it could earn.
        return NegativePrices::Paid;
    };
    let mut plant = Plant::solar(building, capacity, since_day)
        .with_direct_marketing(profile.para9.relief == CapRelief::DirektvermarktungFernsteuerbar);
    if let Some(meter) = meter {
        plant = plant.with_smart_meter(meter);
    }
    let rule = match plant.negative_price_rule() {
        Ok(rule) => rule,
        Err(eeg::Error::MissingFact { .. }) => {
            return NegativePrices::Unknown(Para51Gap::MeterInstalled);
        }
        Err(_) => return NegativePrices::Unknown(Para51Gap::NotSettled),
    };
    // The rule changes on the plant's first day or on the first of January the
    // meter's exemption ends, and on no other day.
    let after_the_meter = profile
        .para9
        .imsys_since
        .and_then(|since| Date::from_calendar_date(since.year() + 1, time::Month::January, 1).ok());
    for day in [Some(commissioned), after_the_meter].into_iter().flatten() {
        let day = day.max(commissioned);
        let Ok(on) = eeg::Date::try_from(day) else {
            continue;
        };
        match rule.granularity_on(on) {
            Ok(Granularity::NotApplicable) => {}
            Ok(Granularity::PerQuarterHour) => return NegativePrices::ZeroedFrom(day),
            // An exemption that cannot be decided is a gap, never a payment.
            Err(eeg::Error::MissingFact { .. }) => {
                return NegativePrices::Unknown(Para51Gap::MeterInstalled);
            }
            Err(_) => return NegativePrices::Unknown(Para51Gap::NotSettled),
            // Runs of hours, and any measure a later release of `eeg` adds:
            // neither can be settled from one quarter hour's price.
            _ => return NegativePrices::Unknown(Para51Gap::RunsOfHours),
        }
    }
    NegativePrices::Paid
}

/// The statutory limitation at the connection point, and its ceiling.
///
/// The roof as one plant, and the sum of what each array may feed in under the
/// law of its own date; the smaller holds. An array added in 2027 therefore
/// keeps its share behind an older one that has none, and no site is held less
/// strictly than its merged roof.
#[must_use]
pub fn site_statutory_limit(site: &Site) -> Option<(Power, StatutoryLimit)> {
    let profile = GenerationProfile::of_site(site)?;
    let arrays: Vec<GenerationProfile> = site
        .assets
        .iter()
        .filter_map(|asset| match asset {
            Asset::Pv(pv) => Some(GenerationProfile::of_array(pv)),
            _ => None,
        })
        .collect();
    let mut allowed = Power::ZERO;
    let mut strictest: Option<StatutoryLimit> = None;
    // The size class is the largest group's: arrays years apart are no 20 kW plant.
    let mut largest = Power::ZERO;
    for array in &arrays {
        let group = added_up(array, &arrays);
        largest = largest.max(group);
        let limit = array.limit_within(group);
        allowed += array.installed_dc * limit.map_or(1.0, StatutoryLimit::fraction);
        if let Some(limit) = limit
            && strictest.is_none_or(|s| limit.fraction() < s.fraction())
        {
            strictest = Some(limit);
        }
    }
    let merged = profile
        .limit_within(largest)
        .map(|limit| (profile.installed_dc * limit.fraction(), limit));
    match (merged, strictest) {
        (Some((cap, limit)), Some(own)) if allowed < cap => Some((
            allowed,
            if own.fraction() < limit.fraction() {
                own
            } else {
                limit
            },
        )),
        (None, Some(own)) => Some((allowed, own)),
        (merged, _) => merged,
    }
}

/// Whether the share this roof is under would change if others had plants on the
/// building, and nobody has said whether they do.
///
/// § 9 Abs. 3 S. 1 EEG counts them for the size bands, and only the operator can
/// know them. The answer given meanwhile rests on this site's plants alone.
#[must_use]
pub fn rests_on_own_plants_alone(site: &Site) -> bool {
    let mut asked = false;
    let mut with_others = site.clone();
    for asset in &mut with_others.assets {
        if let Asset::Pv(pv) = asset
            && pv.para9.others_dc.is_none()
        {
            asked = true;
            // Enough for the band of 20 kW whatever the roof itself has.
            pv.para9.others_dc = Some(Power::from_kw(20.0));
        }
    }
    asked && site_statutory_limit(site) != site_statutory_limit(&with_others)
}

/// The installed power § 9 Abs. 3 EEG adds up for this array's operator: every
/// array at the point commissioned within twelve months of it.
fn added_up(array: &GenerationProfile, all: &[GenerationProfile]) -> Power {
    all.iter()
        .filter(|other| {
            array
                .commissioned_at
                .zip(other.commissioned_at)
                .is_some_and(|(a, b)| (a - b).whole_days().abs() < 365)
        })
        .map(|other| other.installed_dc)
        .sum::<Power>()
        .max(array.installed_dc)
}

/// The ceiling § 9 EEG, the EEBUS `MGCP` factor and an LPP session together put
/// on this site's feed-in, and which of them set it.
///
/// The one call a daemon needs. `None` means nothing is limiting feed-in.
#[must_use]
pub fn site_feed_in_ceiling(
    site: &Site,
    mgcp_factor: Option<f64>,
    lpp_limit: Option<Power>,
) -> Option<(Power, ems_core::prelude::GuardRule)> {
    let profile = GenerationProfile::of_site(site)?;
    let limits = FeedInLimits {
        statutory_cap: site_statutory_limit(site).map(|(cap, _)| cap),
        mgcp_factor,
        lpp_limit,
    };
    let ceiling = limits.ceiling(&profile)?;
    Some((ceiling, limits.binding_rule(&profile)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(kwp: f64, commissioned: Option<Date>) -> GenerationProfile {
        GenerationProfile {
            installed_dc: Power::from_kw(kwp),
            installed_ac_nominal: Power::from_kw(kwp * 0.8),
            commissioned_at: commissioned,
            para9: Para9Status::default(),
        }
    }

    /// § 51 EEG by plant, written from the statute and its transitional rules
    /// (§ 100 EEG) rather than from the implementation that answers.
    #[test]
    fn negative_hours_are_paid_as_the_version_of_the_commissioning_year_says() {
        use NegativePrices::{Paid, Unknown, ZeroedFrom};
        use time::macros::date;
        let meter_2024 = Some(date!(2024 - 06 - 01));
        let meter_2025 = Some(date!(2025 - 06 - 15));
        let meter_2026 = Some(date!(2026 - 03 - 01));
        for (kwp, commissioned, meter, expected) in [
            // Every version before 25.02.2025 exempts a household's size,
            // whatever its meter does.
            (9.8, date!(2010 - 05 - 01), meter_2024, Paid),
            (9.8, date!(2015 - 12 - 31), meter_2024, Paid),
            (9.8, date!(2016 - 01 - 01), meter_2024, Paid),
            (9.8, date!(2020 - 12 - 31), meter_2024, Paid),
            (9.8, date!(2022 - 07 - 01), meter_2024, Paid),
            (99.0, date!(2023 - 01 - 01), meter_2024, Paid),
            (399.0, date!(2025 - 02 - 24), meter_2024, Paid),
            (499.0, date!(2022 - 12 - 31), meter_2024, Paid),
            // Today's version, from the day it came into force: paid until the
            // end of the year the meter was fitted in.
            (
                9.8,
                date!(2025 - 02 - 25),
                meter_2024,
                ZeroedFrom(date!(2025 - 02 - 25)),
            ),
            (
                9.8,
                date!(2025 - 06 - 15),
                meter_2025,
                ZeroedFrom(date!(2026 - 01 - 01)),
            ),
            (
                9.8,
                date!(2025 - 06 - 15),
                meter_2026,
                ZeroedFrom(date!(2027 - 01 - 01)),
            ),
            (9.8, date!(2026 - 04 - 01), None, Paid),
            // The two size limits of § 51 Abs. 2.
            (1.9, date!(2025 - 06 - 15), meter_2025, Paid),
            (
                2.0,
                date!(2025 - 06 - 15),
                meter_2025,
                ZeroedFrom(date!(2026 - 01 - 01)),
            ),
            (
                100.0,
                date!(2025 - 06 - 15),
                None,
                ZeroedFrom(date!(2025 - 06 - 15)),
            ),
            // § 51 EEG 2027: paid until the end of the year the meter came, never
            // from 100 kW, and no exemption by the year of commissioning.
            (9.8, date!(2027 - 03 - 01), None, Paid),
            (
                9.8,
                date!(2027 - 03 - 01),
                meter_2024,
                ZeroedFrom(date!(2027 - 03 - 01)),
            ),
            (
                9.8,
                date!(2027 - 03 - 01),
                Some(date!(2027 - 05 - 01)),
                ZeroedFrom(date!(2028 - 01 - 01)),
            ),
            (
                100.0,
                date!(2027 - 03 - 01),
                None,
                ZeroedFrom(date!(2027 - 03 - 01)),
            ),
            // Large plants of the older versions, and a rule nobody can apply yet.
            (
                400.0,
                date!(2023 - 06 - 01),
                None,
                Unknown(Para51Gap::RunsOfHours),
            ),
            (
                500.0,
                date!(2021 - 06 - 01),
                None,
                Unknown(Para51Gap::RunsOfHours),
            ),
            (
                9.8,
                date!(2030 - 01 - 01),
                meter_2024,
                Unknown(Para51Gap::NotSettled),
            ),
        ] {
            let mut p = profile(kwp, Some(commissioned));
            p.para9.imsys_since = meter;
            assert_eq!(
                negative_prices(&p),
                expected,
                "{kwp} kWp of {commissioned}, meter {meter:?}"
            );
        }
    }

    #[test]
    fn a_missing_fact_is_named_only_where_the_rule_asks_for_it() {
        assert_eq!(
            negative_prices(&profile(9.8, None)),
            NegativePrices::Unknown(Para51Gap::Commissioned)
        );
        // A control device in operation says there is a meter; the rule needs
        // the year it was fitted in.
        let with_control = |commissioned| {
            let mut p = profile(9.8, Some(commissioned));
            p.para9.relief = CapRelief::ImsysWithControl;
            negative_prices(&p)
        };
        assert_eq!(
            with_control(time::macros::date!(2025 - 06 - 01)),
            NegativePrices::Unknown(Para51Gap::MeterInstalled)
        );
        assert_eq!(
            with_control(time::macros::date!(2022 - 06 - 01)),
            NegativePrices::Paid
        );
    }

    #[test]
    fn a_new_small_system_without_a_control_device_is_capped_at_sixty_percent() {
        let p = profile(9.8, Some(time::macros::date!(2025 - 06 - 01)));
        assert_eq!(p.statutory_limit(), Some(StatutoryLimit::Cap60));
        assert!((p.statutory_cap().unwrap().kw() - 5.88).abs() < 1e-9);
    }

    #[test]
    fn the_window_paragraph_100_exempts_carries_no_cap_and_the_day_the_law_starts_does() {
        // § 100 Abs. 3b: nothing applies to a system from the window between
        // the EEG 2023 and the Solarspitzengesetz.
        assert_eq!(
            profile(9.8, Some(time::macros::date!(2025 - 02 - 24))).statutory_limit(),
            None
        );
        assert_eq!(
            profile(9.8, Some(EXEMPT_WINDOW_START)).statutory_limit(),
            None
        );
        assert_eq!(
            profile(9.8, Some(SOLARSPITZEN_START)).statutory_limit(),
            Some(StatutoryLimit::Cap60),
            "the day itself counts"
        );
    }

    #[test]
    fn only_a_working_control_path_lifts_the_cap() {
        for relief in [
            CapRelief::ImsysWithControl,
            CapRelief::DirektvermarktungFernsteuerbar,
        ] {
            let mut p = profile(9.8, Some(time::macros::date!(2025 - 06 - 01)));
            p.para9.relief = relief;
            assert_eq!(p.statutory_limit(), None, "{relief:?} should lift the cap");
        }
        // And the default is that nothing has.
        assert_eq!(
            profile(9.8, Some(time::macros::date!(2025 - 06 - 01))).statutory_limit(),
            Some(StatutoryLimit::Cap60)
        );
    }

    #[test]
    fn a_small_roof_array_is_capped_and_only_a_declared_steckersolargeraet_is_not() {
        // The defect this closes. § 9 Abs. 2 S. 4 exempts *Steckersolargeräte*
        // within two size tests; it does not put a 2 kW floor under the cap. A
        // 1,5 kWp roof array read as "below the size class" fed in above its
        // statutory limit all summer and nothing said so.
        let roof = profile(1.5, Some(time::macros::date!(2025 - 06 - 01)));
        assert_eq!(
            roof.statutory_limit(),
            Some(StatutoryLimit::Cap60),
            "a small roof array is not a balcony device"
        );
        assert!((roof.statutory_cap().unwrap().kw() - 0.9).abs() < 1e-9);

        // Declared, and inside both tests: outside Nr. 3 altogether.
        let balcony = GenerationProfile {
            installed_dc: Power::from_kw(2.0),
            installed_ac_nominal: Power::new(800.0),
            para9: Para9Status::steckersolargeraet(),
            ..roof
        };
        assert_eq!(balcony.statutory_limit(), None);

        // …and the size tests are conditions on the exemption, not on the cap:
        // an 1 000 VA inverter is a Steckersolargerät the statute does not
        // exempt.
        let oversized = GenerationProfile {
            installed_ac_nominal: Power::new(1_000.0),
            ..balcony
        };
        assert_eq!(oversized.statutory_limit(), Some(StatutoryLimit::Cap60));
    }

    /// The shares of BGBl. 2026 I Nr. 426, written from the gazette and not from
    /// the library that answers: § 9 Abs. 2 S. 1 Nr. 1 – 3, Abs. 2b, § 100 Abs. 1.
    #[test]
    fn the_shares_are_the_ones_the_gazette_prints() {
        use CapRelief::{DirektvermarktungFernsteuerbar as Marketed, ImsysWithControl as Tested};
        use StatutoryLimit::{Cap50, Cap50Permanent, Cap60};
        use time::macros::date;
        let (old, new) = (date!(2026 - 12 - 31), date!(2027 - 01 - 01));
        for (kwp, commissioned, relief, expected) in [
            // Nr. 3 lit. a: below 20 kW, 50 % until the test, none when marketed.
            (1.5, new, CapRelief::None, Some(Cap50)),
            (9.8, new, CapRelief::None, Some(Cap50)),
            (19.999, new, CapRelief::None, Some(Cap50)),
            (9.8, new, Tested, None),
            (9.8, new, Marketed, None),
            // Abs. 2b: from 20 kW to below 100 kW, for good.
            (20.0, new, CapRelief::None, Some(Cap50Permanent)),
            (30.0, new, Tested, Some(Cap50Permanent)),
            (30.0, new, Marketed, Some(Cap50Permanent)),
            (99.999, new, Tested, Some(Cap50Permanent)),
            // Nr. 1: remote control and no share.
            (100.0, new, CapRelief::None, None),
            // § 100 Abs. 1: a plant of 2026 keeps the law of 2026.
            (9.8, old, CapRelief::None, Some(Cap60)),
            (30.0, old, CapRelief::None, Some(Cap60)),
            (30.0, old, Tested, None),
            (30.0, old, Marketed, None),
            (100.0, old, CapRelief::None, None),
        ] {
            let mut p = profile(kwp, Some(commissioned));
            p.para9.relief = relief;
            assert_eq!(
                p.statutory_limit(),
                expected,
                "{kwp} kWp of {commissioned}, {relief:?}"
            );
        }
        // A Steckersolargerät stays outside.
        let balcony = GenerationProfile {
            installed_ac_nominal: Power::new(800.0),
            para9: Para9Status::steckersolargeraet(),
            ..profile(2.0, Some(new))
        };
        assert_eq!(balcony.statutory_limit(), None);
    }

    #[test]
    fn declared_zero_feed_in_wins_over_every_other_fact_and_is_never_assumed() {
        use time::macros::date;
        for commissioned in [
            None,
            Some(date!(2019 - 05 - 20)),
            Some(date!(2024 - 06 - 01)),
            Some(date!(2025 - 06 - 01)),
            Some(date!(2027 - 06 - 01)),
        ] {
            for relief in [CapRelief::None, CapRelief::ImsysWithControl] {
                let mut p = profile(30.0, commissioned);
                p.para9.relief = relief;
                p.para9.legacy_70_percent = true;
                assert_ne!(p.statutory_limit(), Some(StatutoryLimit::Zero));
                p.para9.zero_feed_in = true;
                assert_eq!(p.statutory_limit(), Some(StatutoryLimit::Zero));
                assert_eq!(p.statutory_cap(), Some(Power::ZERO));
            }
        }
    }

    fn site_of(arrays: &[(f64, Date)]) -> Site {
        use ems_core::prelude::*;
        let main = CircuitId::new("main").unwrap();
        let fuse = Current::new(35.0);
        let arrays = arrays.iter().enumerate().map(|(i, (kwp, commissioned))| {
            let mut meta = AssetMeta::new(
                AssetId::new(format!("pv{i}")).unwrap(),
                main.clone(),
                PhaseConnection::Three,
                Power::from_kw(*kwp),
            );
            meta.commissioned_at = Some(*commissioned);
            Asset::Pv(PvArray {
                meta,
                kwp_dc: Power::from_kw(*kwp),
                ac_nominal: Power::from_kw(kwp * 0.8),
                tilt_deg: 30.0,
                azimuth_deg: 180.0,
                para9: Para9Status::default(),
            })
        });
        Site::new(
            SiteId::new(),
            GeoPoint {
                latitude: 52.52,
                longitude: 13.40,
                altitude_m: 34.0,
            },
            GridConnection::new(fuse),
            Circuits::new(vec![Circuit::new(main.clone(), None, fuse)]).unwrap(),
            arrays.collect(),
        )
        .unwrap()
    }

    #[test]
    fn the_plants_of_others_on_the_building_decide_the_band_and_not_the_permanent_share() {
        use time::macros::date;
        let roof = |kwp, commissioned, others: Option<f64>, relief| {
            let mut site = site_of(&[(kwp, commissioned)]);
            for asset in &mut site.assets {
                if let Asset::Pv(pv) = asset {
                    pv.para9.others_dc = others.map(Power::from_kw);
                    pv.para9.relief = relief;
                }
            }
            site
        };
        let limit = |site: &Site| site_statutory_limit(site).map(|(cap, limit)| (cap.kw(), limit));
        let (untested, tested) = (CapRelief::None, CapRelief::ImsysWithControl);
        let marketed = CapRelief::DirektvermarktungFernsteuerbar;
        let new = date!(2027 - 06 - 01);

        // 15 kW beside the 10 kW of somebody else: 25 kW on the building, so
        // Nr. 2 lit. b until the test, and never Abs. 2b, which counts 15 kW.
        assert_eq!(
            limit(&roof(15.0, new, Some(10.0), untested)),
            Some((9.0, StatutoryLimit::Cap60Shared))
        );
        assert_eq!(limit(&roof(15.0, new, Some(10.0), tested)), None);
        assert_eq!(limit(&roof(15.0, new, Some(10.0), marketed)), None);
        // One operator's 25 kW are held at half for good.
        assert_eq!(
            limit(&roof(25.0, new, Some(10.0), tested)),
            Some((12.5, StatutoryLimit::Cap50Permanent))
        );
        // Below 20 kW together, nothing changes.
        assert_eq!(
            limit(&roof(9.8, new, Some(10.0), untested)),
            Some((4.9, StatutoryLimit::Cap50))
        );
        // From 100 kW on the building, Nr. 1 asks for remote control and no share.
        assert_eq!(limit(&roof(15.0, new, Some(85.0), untested)), None);

        // The gap is named only where the answer could change it.
        let old = date!(2025 - 06 - 01);
        assert!(rests_on_own_plants_alone(&roof(15.0, new, None, untested)));
        assert!(!rests_on_own_plants_alone(&roof(
            15.0,
            new,
            Some(0.0),
            untested
        )));
        assert!(!rests_on_own_plants_alone(&roof(15.0, new, None, tested)));
        assert!(!rests_on_own_plants_alone(&roof(25.0, new, None, untested)));
        assert!(!rests_on_own_plants_alone(&roof(15.0, old, None, untested)));
    }

    #[test]
    fn an_array_of_2027_keeps_its_share_behind_an_older_one() {
        use time::macros::date;
        let cap = |arrays: &[(f64, Date)]| site_statutory_limit(&site_of(arrays));
        // 5 kWp from the exempt window feed in freely, 5 kWp of 2027 half.
        let (kw, limit) =
            cap(&[(5.0, date!(2023 - 06 - 01)), (5.0, date!(2027 - 06 - 01))]).unwrap();
        assert!((kw.kw() - 7.5).abs() < 1e-9, "{kw:?}");
        assert_eq!(limit, StatutoryLimit::Cap50);
        // Two arrays of one year are one plant: 24 kWp are in the permanent band.
        let (kw, limit) =
            cap(&[(12.0, date!(2027 - 03 - 01)), (12.0, date!(2027 - 06 - 01))]).unwrap();
        assert!((kw.kw() - 12.0).abs() < 1e-9, "{kw:?}");
        assert_eq!(limit, StatutoryLimit::Cap50Permanent);
        // Two years apart they are two, and the test frees both.
        let mut apart = site_of(&[(12.0, date!(2027 - 03 - 01)), (12.0, date!(2029 - 06 - 01))]);
        assert_eq!(
            site_statutory_limit(&apart).unwrap().1,
            StatutoryLimit::Cap50
        );
        for asset in &mut apart.assets {
            if let Asset::Pv(pv) = asset {
                pv.para9.relief = CapRelief::ImsysWithControl;
            }
        }
        assert_eq!(site_statutory_limit(&apart), None);
        // Never looser than the merged roof.
        for arrays in [
            [(9.8, date!(2025 - 06 - 01)), (5.0, date!(2025 - 09 - 01))],
            [(9.8, date!(2025 - 06 - 01)), (5.0, date!(2027 - 09 - 01))],
        ] {
            let site = site_of(&arrays);
            let merged = GenerationProfile::of_site(&site)
                .unwrap()
                .statutory_cap()
                .unwrap();
            assert!(site_statutory_limit(&site).unwrap().0 <= merged);
        }
        assert_eq!(
            cap(&[(5.0, date!(2023 - 06 - 01)), (5.0, date!(2024 - 06 - 01))]),
            None
        );
    }

    #[test]
    fn a_hundred_kilowatt_system_is_paragraph_9_nummer_1s_and_carries_no_percentage() {
        // *"weniger als 100 Kilowatt"*: exactly 100 kW is Nr. 1's, and Nr. 1
        // demands remote reducibility rather than a percentage.
        let commissioned = Some(time::macros::date!(2025 - 06 - 01));
        assert_eq!(
            profile(99.999, commissioned).statutory_limit(),
            Some(StatutoryLimit::Cap60)
        );
        assert_eq!(profile(100.0, commissioned).statutory_limit(), None);
        assert_eq!(profile(150.0, commissioned).statutory_limit(), None);
    }

    #[test]
    fn a_legacy_system_on_the_old_limitation_is_held_to_seventy_percent() {
        // § 100 Abs. 3 S. 2 Nr. 2: a system from before 2023 met its obligation
        // either with equipment the operator can reduce it with — no static
        // ceiling — or by limiting itself to 70 %. Which one is a fact about
        // the installation, so it is declared rather than guessed.
        let old = Some(time::macros::date!(2019 - 05 - 20));
        assert_eq!(
            profile(9.8, old).statutory_limit(),
            None,
            "a Rundsteuerempfänger leaves no static ceiling"
        );

        let limited = GenerationProfile {
            para9: Para9Status::legacy_70_percent(),
            ..profile(9.8, old)
        };
        assert_eq!(limited.statutory_limit(), Some(StatutoryLimit::Cap70Legacy));
        assert!((limited.statutory_cap().unwrap().kw() - 6.86).abs() < 1e-9);
    }

    #[test]
    fn an_unknown_commissioning_date_leaves_the_feed_in_alone() {
        assert_eq!(profile(9.8, None).statutory_limit(), None);
    }

    #[test]
    fn the_mgcp_factor_is_a_fraction_of_inverter_power_not_of_module_power() {
        // 10 kWp of modules behind an 8 kW inverter, factor 0,7:
        // [MGCP-011] gives 0,7 × 8 kW = 5,6 kW — not 0,7 × 10 kW.
        let p = profile(10.0, None);
        let limits = FeedInLimits::for_profile(&p, Some(0.7), None);
        assert!((limits.ceiling(&p).unwrap().kw() - 5.6).abs() < 1e-9);
    }

    #[test]
    fn the_strictest_of_the_three_limits_wins() {
        let p = profile(10.0, Some(time::macros::date!(2025 - 06 - 01)));
        // Statutory: 6 kW. MGCP: 0,9 × 8 = 7,2 kW. LPP: 4 kW.
        let limits = FeedInLimits::for_profile(&p, Some(0.9), Some(Power::from_kw(4.0)));
        assert_eq!(limits.ceiling(&p), Some(Power::from_kw(4.0)));
        assert_eq!(
            limits.binding_rule(&p),
            Some(ems_core::prelude::GuardRule::Lpp)
        );

        // Without the LPP session the statutory cap binds.
        let limits = FeedInLimits::for_profile(&p, Some(0.9), None);
        assert_eq!(limits.ceiling(&p), Some(Power::from_kw(6.0)));
        assert_eq!(
            limits.binding_rule(&p),
            Some(ems_core::prelude::GuardRule::Para9Cap)
        );
    }

    #[test]
    fn the_feed_in_factor_is_reported_as_the_paragraph_9_cap_not_as_an_lpp_session() {
        // [MGCP-011] carries the § 9 EEG limitation as a percentage of the
        // inverters' nominal power. Naming it "LPP" would tell the household the
        // network operator had intervened when nothing of the sort happened.
        let p = profile(10.0, None);
        let limits = FeedInLimits::for_profile(&p, Some(0.5), None);
        assert_eq!(limits.ceiling(&p), Some(Power::from_kw(4.0)));
        assert_eq!(
            limits.binding_rule(&p),
            Some(ems_core::prelude::GuardRule::Para9Cap)
        );
    }

    #[test]
    fn no_limits_means_no_ceiling() {
        let p = profile(10.0, Some(time::macros::date!(2024 - 01 - 01)));
        assert_eq!(FeedInLimits::for_profile(&p, None, None).ceiling(&p), None);
    }

    #[test]
    fn a_nonsense_factor_is_ignored_rather_than_producing_a_nonsense_ceiling() {
        let p = profile(10.0, None);
        for bad in [f64::NAN, -0.5] {
            let limits = FeedInLimits::for_profile(&p, Some(bad), None);
            assert_eq!(limits.ceiling(&p), None, "factor {bad}");
        }
        // A factor above 1 is clamped rather than dropped: it is not a limit at
        // all, and clamping keeps the arithmetic total.
        let limits = FeedInLimits::for_profile(&p, Some(1.5), None);
        assert_eq!(limits.ceiling(&p), Some(p.installed_ac_nominal));
    }
}
