//! The Data Act export, the § 14a Nachweis, and the MiSpeL settlement.
//!
//! Three exports with three different readers, and they are not the same
//! document.
//!
//! **The household's** — Regulation (EU) 2023/2854 Article 4 gives a user the
//! right to the data their connected product generates, "in a comprehensive,
//! structured, commonly used and machine-readable format", and free of charge.
//! So it is JSON, it is everything, and it is one request.
//!
//! **The network operator's** — `[A1 7.2]` asks a narrower question about a
//! wider window: what did you command, when, and what did the connection point
//! draw while it lasted. It is one event at a time and it carries the whole
//! minute-resolution trace, because an operator checking a reduction is checking
//! the trace.
//!
//! **The MiSpeL settlement** — from 01.10.2026 a storage system that has ever
//! been charged from the grid, or a bidirectional charge point, keeps its levy
//! privileges (§ 21 EnFG) and its EEG support only if the energy through it is
//! *separated*: which quantity was green, which grey, quarter hour by quarter
//! hour, summed over a calendar month. `ems-grid::mispel` is that arithmetic
//! and this is the document it produces.
//!
//! # Why both are generated rather than stored
//!
//! A stored export is a third copy that drifts. Both of these are a query over
//! the same two tables, and the tables are the record.
//!
//! # And why neither of them writes SQL
//!
//! Both go through [`Store`]'s own reads and serialise the domain
//! types, so a Nachweis is the record rather than a second rendering of it.
//! Assembling the document column by column would make it a second rendering,
//! and the two would agree until one of them was changed.

use ems_grid::mispel::{
    Assignment, Basisfall, Conditions, Governed, MispelOption, PauschalPeriod, PauschalPlant,
    QuarterHour, Refusal, RuleSet,
};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use time::{Month, OffsetDateTime};

use crate::config::MispelSettings;
use crate::store::{Store, StoreError};

/// Everything one site has on record, for a household exercising Article 4.
///
/// # Errors
/// [`StoreError::Sql`], or [`StoreError::NotReadable`] for a stored event this
/// build cannot parse.
pub async fn data_act(store: &Store, site: &str) -> Result<Value, StoreError> {
    // The registers as they **stand**, not every version of them. The table is
    // append-only, so "everything" could also mean the supersede chain — and a
    // household exercising Article 4 is asking what its product measured, not
    // for a diff of its metering point operator's corrections. The versions are
    // reachable where they are actually needed, which is a settlement being
    // reproduced (`mispel(?as_of=)`).
    let quarters = store.quarter_hours(site, None, None).await?;
    Ok(json!({
        "site": site,
        "produced_at": OffsetDateTime::now_utc().unix_timestamp(),
        "notice": "Regulation (EU) 2023/2854 Article 4: the data this product generated, \
                   in full, machine-readable, and free of charge.",
        "quarter_hours": quarters.iter().map(quarter_hour).collect::<Vec<_>>(),
        "control_events": events(store, site, None, None).await?,
    }))
}

/// One site's § 14a evidence over a window, for a network operator.
///
/// # Errors
/// As [`data_act`].
pub async fn nachweis(
    store: &Store,
    site: &str,
    from: Option<OffsetDateTime>,
    to: Option<OffsetDateTime>,
) -> Result<Value, StoreError> {
    Ok(json!({
        "site": site,
        "basis": "BK6-22-300 Anlage 1, Ziffer 7.2",
        "retention": "two years from the end of each event, Ziffer 7.3",
        "produced_at": OffsetDateTime::now_utc().unix_timestamp(),
        "events": events(store, site, from, to).await?,
    }))
}

/// The events over a window, each as the document that was stored.
async fn events(
    store: &Store,
    site: &str,
    from: Option<OffsetDateTime>,
    to: Option<OffsetDateTime>,
) -> Result<Vec<Value>, StoreError> {
    store
        .control_events(site, from, to)
        .await?
        .into_iter()
        .map(|stored| {
            // `ControlEvent`'s own `serde` form, so the document an operator is
            // handed is the one the box wrote — instants as RFC 3339, powers in
            // watts, every ceiling in sequence — plus the two facts the store
            // knows and the event does not.
            let mut value =
                serde_json::to_value(&stored.event).map_err(|e| StoreError::NotReadable {
                    id: stored.id,
                    detail: e.to_string(),
                })?;
            if let Some(map) = value.as_object_mut() {
                map.insert("id".into(), json!(stored.id));
                map.insert(
                    "expires_at".into(),
                    json!(stored.expires_at.unix_timestamp()),
                );
                // Derived, and in the document because an operator reading a
                // Nachweis is asking exactly these two questions and should not
                // have to fold a list of ceilings to answer them.
                map.insert(
                    "strictest_ceiling_w".into(),
                    json!(stored.event.strictest_ceiling().get()),
                );
                map.insert("below_minimum".into(), json!(stored.event.below_minimum()));
            }
            Ok(value)
        })
        .collect()
}

/// One quarter hour's registers.
///
/// Decimal **strings**, not numbers. A JSON number is a `double` to every reader
/// that has ever parsed one, and a settlement quantity that has been through one
/// is a settlement quantity nobody can reproduce.
fn quarter_hour(q: &QuarterHour) -> Value {
    json!({
        "slot_start": q.slot.start().unix_timestamp(),
        "grid_draw_kwh": q.grid_draw.to_string(),
        "grid_feed_in_kwh": q.grid_feed_in.to_string(),
        "device_consumption_kwh": q.device_consumption.to_string(),
        "device_generation_kwh": q.device_generation.to_string(),
        // `Z3V¼`/`Z3E¼`, and `null` rather than absent where the store is not
        // separately metered. Article 4 is "everything the product generated",
        // and a register a household is settled on is squarely inside that — a
        // household on Basisfall A4 handed an export without them could not
        // check its own Nachweis.
        "storage_consumption_kwh": q.storage_consumption.map(|v| v.to_string()),
        "storage_generation_kwh": q.storage_generation.map(|v| v.to_string()),
        "anzulegender_wert_ct": q.anzulegender_wert.map(|value| value.to_string()),
        "spot_price_ct": q.spot_price.map(|value| value.to_string()),
    })
}

/// Why a MiSpeL settlement could not be produced.
#[derive(Debug, thiserror::Error)]
pub enum MispelExportError {
    /// The site has declared no option, so there is nothing to settle it under.
    ///
    /// Refused rather than defaulted: every option produces a different
    /// Nachweis from the same registers, and one computed under a Basisfall the
    /// household is not on is arithmetically perfect and about a different
    /// installation.
    #[error(
        "site {site} has declared no MiSpeL option; add a `[mispel.{site}]` \
         section naming the one the Anlagenbetreiber chose"
    )]
    Undeclared {
        /// Which site.
        site: String,
    },
    /// The window asked for is not a period the chosen option settles over.
    #[error("{0}")]
    WrongWindow(String),
    /// Nothing of the period asked for is governed by the Festlegung for this
    /// site — before the rules took effect, before its assignment, before the
    /// operators' consent or the Pauschaloption's state-aid month.
    ///
    /// Refused rather than settled anyway: the arithmetic would be perfect and
    /// about a regime the household was not in.
    #[error("{period}: {refusal}")]
    NotGoverned {
        /// The period asked for.
        period: String,
        /// Which condition leaves none of it governed.
        refusal: Refusal,
    },
    /// The month or year asked for is not one.
    #[error("{year}-{month:?} is not a calendar month")]
    NotACalendarMonth {
        /// The year given.
        year: i32,
        /// The month given.
        month: u8,
    },
    /// Quarter hours of the period are not on record. A gap is substituted
    /// first, never settled as zero.
    #[error(
        "{period} has {present} of {expected} quarter hours on record, and a settlement needs \
         all of them"
    )]
    Incomplete {
        /// The period, as the caller named it.
        period: String,
        /// How many it has.
        expected: usize,
        /// How many are on record.
        present: usize,
    },
    /// The arithmetic refused the values.
    #[error("the settlement refused these registers: {0}")]
    Arithmetic(#[from] ems_grid::mispel::MispelError),
    /// The store could not be read.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Register coverage for the settlement period in local quarter hours.
/// A recorded interval still counts when it lacks a price. The selected
/// settlement option separately checks the prices required for its calculation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Completeness {
    /// How many quarter hours the period has, in the Europe/Berlin calendar —
    /// so the long October day has 100 and the short March day 92.
    pub expected: usize,
    /// How many the box has a register for.
    pub present: usize,
}

impl Completeness {
    /// Whether every quarter hour of the period is on record.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.present >= self.expected
    }
}

/// Serialize a replay cutoff exactly as the HTTP query accepts it, including
/// the fractional seconds that can separate two register corrections.
#[derive(serde::Serialize)]
struct SettlementCutoff(#[serde(with = "time::serde::rfc3339::option")] Option<OffsetDateTime>);

/// The Ausschließlichkeitsoption's Nachweis: nothing to settle, and a figure
/// that says so.
///
/// The claim is a **statement about the registers** — a store that is never
/// charged from the grid — and `(1)¼ = MIN[Z1NB¼ ; Z2V¼]` is what measures it
/// `[MiSpeL A1 2.1.5]`: the option holds exactly while that is zero in every
/// quarter hour of the period.
///
/// So this computes it. Returning the declaration alone made the one option
/// whose Nachweis is a *promise* the one option nothing checked, and a household
/// would have learnt that its levy privilege had lapsed from its network
/// operator rather than from its own box. The planner refuses to schedule a
/// simultaneous charge; this is what says none happened.
///
/// # Errors
/// [`MispelExportError`] where the window is not a real calendar period, or the
/// store cannot be read.
async fn exclusivity(
    store: &Store,
    site: &str,
    rules: RuleSet,
    year: i32,
    month: Option<u8>,
    as_of: Option<OffsetDateTime>,
) -> Result<Value, MispelExportError> {
    let (from, to) = match month {
        Some(m) => calendar_month(year, m)?,
        None => calendar_year(year)?,
    };
    let quarters = store
        .quarter_hours_as_of(site, Some(from), Some(to), as_of)
        .await?;
    let complete = Completeness {
        expected: quarter_hours_between(from, to),
        present: quarters.len(),
    };
    let simultaneous: Decimal = quarters
        .iter()
        .map(ems_grid::mispel::QuarterHour::simultaneous_grid_charging)
        .sum();
    // Reported rather than merely summed: a household whose claim has lapsed
    // needs the quarter hour, not a total it has to go looking for.
    let breaches: Vec<Value> = quarters
        .iter()
        .filter(|q| q.simultaneous_grid_charging() > Decimal::ZERO)
        .map(|q| {
            json!({
                "slot": q.slot.start().to_string(),
                "kwh": q.simultaneous_grid_charging().to_string(),
            })
        })
        .collect();
    let held = simultaneous.is_zero();
    Ok(json!({
        "site": site,
        "option": "ausschliesslichkeit",
        "rule_set": rules.version(),
        "effective_from": rules.effective_from().to_string(),
        "year": year,
        "month": month,
        "as_of": SettlementCutoff(as_of),
        "settled": false,
        "complete": complete.is_complete(),
        "quarter_hours": { "expected": complete.expected, "present": complete.present },
        // `(1)¼` summed over the period. Zero is the claim; anything else is
        // grid electricity that entered the store, and the option does not
        // cover the period it happened in.
        "gleichzeitiger_netzbezug_kwh": simultaneous.to_string(),
        "held": held,
        "breaches": breaches,
        "notice": if held {
            "Ausschließlichkeitsoption: no quarter hour of this period shows grid draw \
             and storage charging at the same time, so no energy through the store is \
             grey and there is nothing to separate."
        } else {
            "Ausschließlichkeitsoption: the registers show grid draw and storage \
             charging in the same quarter hour. The option does not cover this period; \
             the Abgrenzungs- or Pauschaloption has to be settled instead."
        },
    }))
}

/// One site's MiSpeL settlement over a calendar period, `[MiSpeL A1 4.2]` /
/// `[MiSpeL A2 4.2]`.
///
/// `month` is required for the Abgrenzungsoption, which settles per calendar
/// month, and refused for the Pauschaloption, which settles per calendar year.
/// The window is built from `metering::time::calendar`, not from the caller: the
/// arithmetic requires exactly one calendar period and says it cannot check
/// that for you, so the one thing to do is take the ability to get it wrong
/// away from whoever is asking. A month boundary at a fixed `+01:00` would
/// lose an hour every March and double one every October — on the two months a
/// settlement is most likely to be queried.
///
/// # Reproducing a settlement that has already been handed over
///
/// `as_of` is the **second** axis, and it is what makes a disputed Nachweis
/// answerable. Registers are restated after the fact — a substitute value
/// replaced by a real one, a correction from the metering point operator weeks
/// later — and by then the month has been settled and the document sent. Two
/// questions follow: *what did we hand over*, and *what does the correction
/// change*. Passing the instant the original document was produced at answers
/// the first; the difference from `None` answers the second.
///
/// `None` settles from the registers as they stand now, which is what every
/// first settlement of a period wants. An explicit cutoff is echoed in RFC 3339 with fractional seconds.
///
/// # Errors
/// [`MispelExportError`] where the site has declared no option, the window does
/// not suit the declared one, or the arithmetic refuses the registers.
pub async fn mispel(
    store: &Store,
    site: &str,
    declared: Option<MispelSettings>,
    state_aid_approved_on: Option<time::Date>,
    year: i32,
    month: Option<u8>,
    as_of: Option<OffsetDateTime>,
) -> Result<Value, MispelExportError> {
    let declared = declared.ok_or_else(|| MispelExportError::Undeclared {
        site: site.to_owned(),
    })?;
    let rules = RuleSet::default();

    // Ausschließlichkeit has nothing to *separate* — a store never charged from
    // the grid holds no grey energy — but it is not therefore a period with
    // nothing to say. See [`exclusivity`].
    let Some(assignment) = declared.assignment() else {
        return exclusivity(store, site, rules, year, month, as_of).await;
    };

    let (option, period_first, period_last, period) = period_for(&declared, year, month)?;

    // The window the rules govern, `[MiSpeL Tenor 8]` and `[MiSpeL Tenor 9]`:
    // not before the effect date, the assignment, the operators' consent and —
    // for the Pauschaloption — the month after state-aid approval. What starts
    // inside the period settles as a Rumpfmonat or Rumpfjahr, which takes the
    // place of the calendar period (Anlage 1 § 11, Anlage 2 § 9).
    let conditions = Conditions {
        assignment: Assignment {
            from: assignment.assigned_from,
            first: assignment.first_assignment,
        },
        operator_consent: assignment.operator_consent,
        state_aid_approved_on,
    };
    let window: Governed =
        ems_grid::mispel::governed(rules, option, conditions, period_first, period_last).map_err(
            |refusal| MispelExportError::NotGoverned {
                period: period.clone(),
                refusal,
            },
        )?;
    let from = ems_core::calendar::day_start_utc(window.first);
    let to = ems_core::calendar::day_end_utc(window.last);

    let quarters = store
        .quarter_hours_as_of(site, Some(from), Some(to), as_of)
        .await?;
    let complete = Completeness {
        expected: quarter_hours_between(from, to),
        present: quarters.len(),
    };

    if !complete.is_complete() {
        return Err(MispelExportError::Incomplete {
            period,
            expected: complete.expected,
            present: complete.present,
        });
    }

    let figures = match declared {
        MispelSettings::Abgrenzung { basisfall, .. } => {
            abgrenzung_figures(basisfall, rules, &quarters)?
        }
        MispelSettings::Pauschal {
            fall,
            solar_kwp,
            storage_kwh,
            ..
        } => {
            let plant = PauschalPlant {
                fall,
                solar_kwp: decimal(solar_kwp),
                storage_kwh: decimal(storage_kwh),
            };
            let span = if window.rumpf {
                PauschalPeriod::Rumpfjahr {
                    first: window.first,
                    last: window.last,
                }
            } else {
                PauschalPeriod::Year(year)
            };
            pauschal_figures(plant, rules, span, &quarters)?
        }
        MispelSettings::Ausschliesslichkeit => unreachable!("answered above"),
    };

    Ok(json!({
        "site": site,
        "rule_set": rules.version(),
        "effective_from": rules.effective_from().to_string(),
        "period": period,
        // The part of the period the rules govern, inclusive. `rumpf` names
        // the partial period the Anlagen settle in place of the calendar one.
        "window": {
            "first": window.first.to_string(),
            "last": window.last.to_string(),
            "rumpf": window.rumpf.then_some(match option {
                MispelOption::Abgrenzung => "rumpfmonat",
                MispelOption::Pauschal => "rumpfjahr",
            }),
        },
        // What the settlement rests on that no register shows. A declaration
        // printed on the document is one somebody can check afterwards.
        "conditions": {
            "assigned_from": assignment.assigned_from.to_string(),
            "first_assignment": assignment.first_assignment,
            "operator_consent": assignment.operator_consent,
            "consent_required_until": rules.consent_required_until().map(|d| d.to_string()),
            "state_aid_approved_on": state_aid_approved_on.map(|d| d.to_string()),
            "pauschal_applicable_from": (option == MispelOption::Pauschal)
                .then(|| rules.pauschal_applicable_from(state_aid_approved_on))
                .flatten()
                .map(|d| d.to_string()),
        },
        "from": from.unix_timestamp(),
        "to": to.unix_timestamp(),
        // Which *version* of the record this document is about. A settlement is
        // reproducible only if it says which registers it read, and a register
        // can be restated after the document has been sent. `null` is "the
        // registers as they stand", which is what a first settlement is.
        "as_of": SettlementCutoff(as_of),
        "settled": true,
        // Every one of them is on record, or there is no document.
        "quarter_hours": complete.expected,
        "figures": figures,
    }))
}

/// The calendar period a declared option settles over, and the option it is.
fn period_for(
    declared: &MispelSettings,
    year: i32,
    month: Option<u8>,
) -> Result<(MispelOption, time::Date, time::Date, String), MispelExportError> {
    match (declared, month) {
        (MispelSettings::Abgrenzung { .. }, Some(m)) => {
            let (first, last) = month_days(year, m)?;
            Ok((
                MispelOption::Abgrenzung,
                first,
                last,
                format!("{year}-{m:02}"),
            ))
        }
        (MispelSettings::Abgrenzung { .. }, None) => Err(MispelExportError::WrongWindow(
            "the Abgrenzungsoption settles per calendar month, so `month` is required".into(),
        )),
        (MispelSettings::Pauschal { .. }, None) => {
            let (first, last) = year_days(year)?;
            Ok((MispelOption::Pauschal, first, last, year.to_string()))
        }
        (MispelSettings::Pauschal { .. }, Some(_)) => Err(MispelExportError::WrongWindow(
            "the Pauschaloption settles per calendar year, so `month` must be omitted".into(),
        )),
        (MispelSettings::Ausschliesslichkeit, _) => Err(MispelExportError::WrongWindow(
            "Ausschließlichkeit settles nothing".into(),
        )),
    }
}

/// The Abgrenzungsoption's figures, `[MiSpeL A1 (1)]`–`(32)`.
///
/// The domain type is **serialised**, not transcribed field by field. Its own
/// names are the Festlegung's — `Z1NB¼`, `Z2V¼`, the numbered intermediates —
/// and a document that re-listed them here would be a second rendering that
/// agrees with the arithmetic until one of the two is changed. That is the same
/// argument the module header makes about the other two exports.
///
/// The one addition is [`Abgrenzung::levy_relief_share`], which is a method
/// rather than a field: the share of the month's grid draw that escaped the
/// levies, and the one number a household actually wants out of all of this.
fn abgrenzung_figures(
    fall: Basisfall,
    rules: RuleSet,
    quarters: &[QuarterHour],
) -> Result<Value, MispelExportError> {
    let a = ems_grid::mispel::abgrenzung_month(fall, rules, quarters)?;
    Ok(json!({
        "option": "abgrenzung",
        "abgrenzung": serde_json::to_value(a).unwrap_or(Value::Null),
        "levy_relief_share": a.levy_relief_share().to_string(),
    }))
}

/// The Pauschaloption's figures, `[MiSpeL A2 (P1)]`–`(P16)`, serialised for the
/// same reason.
fn pauschal_figures(
    plant: PauschalPlant,
    rules: RuleSet,
    period: PauschalPeriod,
    quarters: &[QuarterHour],
) -> Result<Value, MispelExportError> {
    let p = ems_grid::mispel::pauschal_period(plant, rules, period, quarters)?;
    Ok(json!({
        "option": "pauschal",
        "plant": serde_json::to_value(plant).unwrap_or(Value::Null),
        "pauschal": serde_json::to_value(p).unwrap_or(Value::Null),
    }))
}

/// `f64` in a configuration file to the exact decimal a settlement needs.
///
/// A nameplate is written on a price sheet with one decimal place; the
/// arithmetic it feeds is exact (P3). Going through a string rather than
/// `Decimal::from_f64_retain` is what stops `9.8` becoming
/// `9.800000000000000710542735760100185871124267578125`.
fn decimal(value: f64) -> Decimal {
    format!("{value}").parse().unwrap_or_default()
}

/// The Europe/Berlin window of one calendar month, half-open.
fn calendar_month(
    year: i32,
    month: u8,
) -> Result<(OffsetDateTime, OffsetDateTime), MispelExportError> {
    let m =
        Month::try_from(month).map_err(|_| MispelExportError::NotACalendarMonth { year, month })?;
    let first = time::Date::from_calendar_date(year, m, 1)
        .map_err(|_| MispelExportError::NotACalendarMonth { year, month })?;
    let next = if month == 12 {
        time::Date::from_calendar_date(year + 1, Month::January, 1)
    } else {
        time::Date::from_calendar_date(year, m.next(), 1)
    }
    .map_err(|_| MispelExportError::NotACalendarMonth { year, month })?;
    Ok((
        ems_core::calendar::day_start_utc(first),
        ems_core::calendar::day_start_utc(next),
    ))
}

/// The first and last day of a calendar month.
fn month_days(year: i32, month: u8) -> Result<(time::Date, time::Date), MispelExportError> {
    let m =
        Month::try_from(month).map_err(|_| MispelExportError::NotACalendarMonth { year, month })?;
    let first = time::Date::from_calendar_date(year, m, 1)
        .map_err(|_| MispelExportError::NotACalendarMonth { year, month })?;
    let last = time::Date::from_calendar_date(year, m, m.length(year))
        .map_err(|_| MispelExportError::NotACalendarMonth { year, month })?;
    Ok((first, last))
}

/// The first and last day of a calendar year.
fn year_days(year: i32) -> Result<(time::Date, time::Date), MispelExportError> {
    let first = time::Date::from_calendar_date(year, Month::January, 1)
        .map_err(|_| MispelExportError::NotACalendarMonth { year, month: 1 })?;
    let last = time::Date::from_calendar_date(year, Month::December, 31)
        .map_err(|_| MispelExportError::NotACalendarMonth { year, month: 12 })?;
    Ok((first, last))
}

/// The same for a whole calendar year.
fn calendar_year(year: i32) -> Result<(OffsetDateTime, OffsetDateTime), MispelExportError> {
    let first = time::Date::from_calendar_date(year, Month::January, 1)
        .map_err(|_| MispelExportError::NotACalendarMonth { year, month: 1 })?;
    let next = time::Date::from_calendar_date(year + 1, Month::January, 1)
        .map_err(|_| MispelExportError::NotACalendarMonth { year, month: 1 })?;
    Ok((
        ems_core::calendar::day_start_utc(first),
        ems_core::calendar::day_start_utc(next),
    ))
}

/// How many quarter hours a half-open window holds.
///
/// Computed from the instants rather than from `days × 96`, so the ninety-two
/// quarter hours of the short March day and the hundred of the long October one
/// come out right — which is the whole reason the boundaries come from
/// `metering::time::calendar`.
fn quarter_hours_between(from: OffsetDateTime, to: OffsetDateTime) -> usize {
    let seconds = (to - from).whole_seconds().max(0);
    usize::try_from(seconds / (15 * 60)).unwrap_or(0)
}
