//! Asking for a price list somebody else publishes, and reading the answer.
//!
//! | Source | Format | Unit | Needs |
//! |---|---|---|---|
//! | **ENTSO-E Transparency** (A44) | XML | €/MWh | a free API token |
//! | **SMARD** (Bundesnetzagentur) | JSON | €/MWh | nothing |
//! | **aWATTar** | JSON | €/MWh | nothing |
//! | **Energy-Charts** (Fraunhofer) | JSON | g CO₂/kWh | nothing |
//!
//! Every one of them is a **net wholesale** figure (or an emission factor). A
//! supplier's consumer price has markup, network charge, levies and VAT in it
//! already, and [`crate::stack`] adds those, so no such source is offered.
//!
//! This crate does no I/O: [`Source::requests`] says what to fetch at an
//! instant, and the parsers take the body that came back. Fetching is
//! `tariffd`'s job. So the address, like the parser, is tested without a network.
//!
//! # Four things that are wrong in most implementations
//!
//! **The factor of ten.** The publishers state €/MWh and the household is
//! billed in ct/kWh. They differ by exactly 10, in the direction where a mistake
//! looks plausible: 32 ct/kWh and 32 €/MWh are both ordinary numbers for the
//! same hour. Every parser here converts once, in one place, in decimal
//! arithmetic, so the cents on a bill are the cents that were published.
//!
//! **The resolution.** The German day-ahead market time unit has been a quarter
//! hour since 01.10.2025, but hourly series are still published beside it. An
//! hourly price **expands** to four identical quarter hours (a price is a
//! constant over its own interval, so this is exact) and a quarter-hourly one
//! is never averaged up.
//!
//! **The auction.** An A44 answer for DE-LU holds the day-ahead coupling *and*
//! a second auction with its own prices for the same quarter hours. Only the
//! coupling's are kept.
//!
//! **The two days a year.** On the last Sunday in March a day has 92 quarter
//! hours and on the last in October it has 100. Positions are therefore
//! resolved as **instants** and never as "the *n*th quarter hour of the day".

use std::collections::BTreeMap;

use ems_core::prelude::Slot;
use rust_decimal::Decimal;
use thiserror::Error;
use time::{Date, OffsetDateTime};

/// Why a published price list could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SourceError {
    /// The document is not the shape this parser expects.
    #[error("not a {expected} document: {detail}")]
    Shape {
        /// What was expected.
        expected: &'static str,
        /// What was wrong.
        detail: String,
    },
    /// A timestamp could not be read.
    #[error("unreadable timestamp: {0}")]
    Timestamp(String),
    /// A price could not be read.
    #[error("unreadable price: {0}")]
    Price(String),
    /// The document parsed but carried no usable points.
    #[error("the document carries no prices")]
    Empty,
    /// The publisher understood the request and refused it.
    #[error("{text}")]
    Refused {
        /// The publisher's own words.
        text: String,
        /// Whether it refused the credential.
        unauthorized: bool,
    },
}

/// Where a series came from.
///
/// Ordered so a `BTreeMap` can be keyed by it — `tariffd` holds one endpoint and
/// one schedule per source, and a map with a defined iteration order is what
/// makes a poll round the same round twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Source {
    /// ENTSO-E Transparency Platform, document A44.
    Entsoe,
    /// SMARD, the Bundesnetzagentur's data portal.
    Smard,
    /// aWATTar (DE and AT).
    Awattar,
    /// Energy-Charts (Fraunhofer ISE).
    EnergyCharts,
}

/// One address to fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The whole URL, credentials excepted.
    pub url: String,
    /// Whether "not found" is an answer rather than a failure: the file for a
    /// period whose prices are not published yet.
    pub may_be_missing: bool,
}

/// SMARD's filter for the day-ahead price and the bidding zone it is for.
const SMARD_SERIES: (&str, &str) = ("4169", "DE-LU");

impl Source {
    /// Every source, in the order they are asked.
    pub const ALL: [Self; 4] = [Self::Entsoe, Self::Smard, Self::Awattar, Self::EnergyCharts];

    /// The name the configuration uses.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Entsoe => "entsoe",
            Self::Smard => "smard",
            Self::Awattar => "awattar",
            Self::EnergyCharts => "energy_charts",
        }
    }

    /// Where the publisher serves its API.
    #[must_use]
    pub const fn default_base(self) -> &'static str {
        match self {
            Self::Entsoe => entsoe::BASE_URL,
            Self::Smard => "https://www.smard.de/app/chart_data",
            Self::Awattar => "https://api.awattar.de/v1/marketdata",
            Self::EnergyCharts => "https://api.energy-charts.info",
        }
    }

    /// Whether it publishes prices. Energy-Charts is read for the grid's carbon
    /// intensity.
    #[must_use]
    pub const fn publishes_prices(self) -> bool {
        match self {
            Self::Entsoe | Self::Smard | Self::Awattar => true,
            Self::EnergyCharts => false,
        }
    }

    /// The header that carries a credential, where the publisher wants one.
    #[must_use]
    pub const fn token_header(self) -> Option<&'static str> {
        match self {
            Self::Entsoe => Some(entsoe::TOKEN_HEADER),
            Self::Smard | Self::Awattar | Self::EnergyCharts => None,
        }
    }

    /// What to fetch at `now` to hold today's and tomorrow's quarter hours.
    ///
    /// `base` is the publisher's own address unless the operator runs a mirror.
    /// Days are market days, Europe/Berlin.
    #[must_use]
    pub fn requests(self, base: Option<&str>, now: OffsetDateTime) -> Vec<Request> {
        let base = base.unwrap_or(self.default_base()).trim_end_matches('/');
        let today = Slot::containing(now).local_date();
        let tomorrow = today.next_day().unwrap_or(today);
        let needed = |url| Request {
            url,
            may_be_missing: false,
        };
        match self {
            Self::Entsoe => {
                let days = entsoe::TimeRange::market_days(civil(today), civil(tomorrow));
                entsoe::Query::day_ahead_prices(entsoe::Area::DE_LU, days)
                    .requests()
                    .map(|request| needed(format!("{base}?{}", request.query())))
                    .collect()
            }
            // One file a week, named for the instant its Monday begins. On a
            // Sunday tomorrow is in the next file, which appears with it.
            Self::Smard => {
                let (filter, zone) = SMARD_SERIES;
                let week = |day: Date, may_be_missing| Request {
                    url: format!(
                        "{base}/{filter}/{zone}/{filter}_{zone}_quarterhour_{}.json",
                        midnight_ms(monday_of(day))
                    ),
                    may_be_missing,
                };
                let mut weeks = vec![week(today, false)];
                if monday_of(tomorrow) != monday_of(today) {
                    weeks.push(week(tomorrow, true));
                }
                weeks
            }
            Self::Awattar => {
                let end = tomorrow.next_day().unwrap_or(tomorrow);
                vec![needed(format!(
                    "{base}?start={}&end={}",
                    midnight_ms(today),
                    midnight_ms(end)
                ))]
            }
            Self::EnergyCharts => vec![needed(format!("{base}/co2eq?country=de"))],
        }
    }
}

/// The Monday of a date's week.
fn monday_of(date: Date) -> Date {
    let back = i64::from(date.weekday().number_days_from_monday());
    date.checked_sub(time::Duration::days(back)).unwrap_or(date)
}

/// The instant a market day begins, in Unix milliseconds.
fn midnight_ms(date: Date) -> i64 {
    entsoe::TimeRange::market_day(civil(date))
        .start()
        .as_millisecond()
}

/// A date in the calendar types `entsoe` speaks.
fn civil(date: Date) -> entsoe::jiff::civil::Date {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "a `time::Date` has a year within ±9999, a month to 12 and a day to 31"
    )]
    entsoe::jiff::civil::date(
        date.year() as i16,
        u8::from(date.month()) as i8,
        date.day() as i8,
    )
}

/// A parsed price list.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PriceSeries {
    /// One entry per quarter hour, ct/kWh.
    #[cfg_attr(feature = "serde", serde(with = "crate::wire::decimal_map"))]
    pub points: BTreeMap<Slot, Decimal>,
    /// Where it came from.
    pub source: Source,
    /// The resolution the source published at, in minutes — 15 or 60. Kept
    /// because a household told "the price is negative from 13:00 to 14:00"
    /// should not be shown four separate quarter hours as though they were
    /// independently observed.
    pub published_minutes: u16,
}

impl PriceSeries {
    /// How many quarter hours the series covers.
    #[must_use]
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// Whether it covers none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }
}

/// €/MWh to ct/kWh. One place, one factor, one test.
///
/// `1 €/MWh = 100 ct / 1000 kWh = 0,1 ct/kWh`, in decimal arithmetic: a tenth
/// has no binary representation, and −450.22 €/MWh divided as a float is
/// −45.02200000000001 ct.
fn eur_per_mwh_to_ct_per_kwh(value: Decimal) -> Result<Decimal, SourceError> {
    value
        .checked_mul(Decimal::new(1, 1))
        .map(|ct| ct.normalize())
        .ok_or_else(|| SourceError::Price(value.to_string()))
}

/// A price out of a JSON number, as the decimal it was written as.
///
/// The conversion goes to the shortest decimal that reads back as the same
/// float, which is the published one for every price an auction can clear at.
fn decimal(value: f64) -> Result<Decimal, SourceError> {
    Decimal::try_from(value).map_err(|e| SourceError::Price(e.to_string()))
}

/// Spread one interval's price over the quarter hours it covers.
///
/// Exact for a price, which is constant over its own market time unit — unlike
/// an *energy*, which would have to be divided. Conflating the two is how an
/// hourly feed ends up quartering the price.
fn expand(
    points: &mut BTreeMap<Slot, Decimal>,
    start: OffsetDateTime,
    minutes: i64,
    price_ct: Decimal,
) {
    let quarters = (minutes / 15).max(1);
    for q in 0..quarters {
        points.insert(
            Slot::containing(start + time::Duration::minutes(q * 15)),
            price_ct,
        );
    }
}

// ── aWATTar ─────────────────────────────────────────────────────────────────

/// Parse an aWATTar `/v1/marketdata` response.
///
/// ```json
/// {"object":"list","data":[{"start_timestamp":1767222000000,
///   "end_timestamp":1767225600000,"marketprice":32.4,"unit":"Eur/MWh"}]}
/// ```
///
/// # Errors
/// [`SourceError`] when the document is not a list of market data points, or
/// carries none.
pub fn awattar(json: &str) -> Result<PriceSeries, SourceError> {
    let root: serde_json::Value = serde_json::from_str(json).map_err(|e| SourceError::Shape {
        expected: "aWATTar",
        detail: e.to_string(),
    })?;
    let data = root
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| SourceError::Shape {
            expected: "aWATTar",
            detail: "no `data` array".into(),
        })?;

    let mut points = BTreeMap::new();
    let mut published = 60u16;
    for entry in data {
        let start_ms = entry
            .get("start_timestamp")
            .and_then(serde_json::Value::as_i64)
            .ok_or_else(|| SourceError::Timestamp("no `start_timestamp`".into()))?;
        let end_ms = entry
            .get("end_timestamp")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(start_ms + 3_600_000);
        let price = entry
            .get("marketprice")
            .and_then(serde_json::Value::as_f64)
            .ok_or_else(|| SourceError::Price("no `marketprice`".into()))?;
        let start = OffsetDateTime::from_unix_timestamp_nanos(i128::from(start_ms) * 1_000_000)
            .map_err(|e| SourceError::Timestamp(e.to_string()))?;
        let minutes = ((end_ms - start_ms) / 60_000).clamp(15, 60);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            published = published.min(minutes as u16);
        }
        expand(
            &mut points,
            start,
            minutes,
            eur_per_mwh_to_ct_per_kwh(decimal(price)?)?,
        );
    }
    if points.is_empty() {
        return Err(SourceError::Empty);
    }
    Ok(PriceSeries {
        points,
        source: Source::Awattar,
        published_minutes: published,
    })
}

// ── SMARD ───────────────────────────────────────────────────────────────────

/// Parse a SMARD `chart_data` response.
///
/// ```json
/// {"meta":{},"series":[[1767222000000, 32.4], [1767223800000, null]]}
/// ```
///
/// SMARD publishes `null` where an auction produced no value; those quarter
/// hours are **left out** rather than filled, because the planner's fallback for
/// an unknown price is an explicit, documented one
/// ([`crate::tariff::EnergyPrice::Dynamic::fallback_ct_per_kwh`]) and quietly
/// substituting the neighbour would hide an outage behind a plausible number.
///
/// # Errors
/// [`SourceError`] when the document has no `series`, or none of it is usable.
pub fn smard(json: &str) -> Result<PriceSeries, SourceError> {
    let root: serde_json::Value = serde_json::from_str(json).map_err(|e| SourceError::Shape {
        expected: "SMARD",
        detail: e.to_string(),
    })?;
    let series = root
        .get("series")
        .and_then(|s| s.as_array())
        .ok_or_else(|| SourceError::Shape {
            expected: "SMARD",
            detail: "no `series` array".into(),
        })?;

    // The step is read from the data rather than assumed: SMARD serves the same
    // endpoint at an hourly and a quarter-hourly resolution.
    let stamps: Vec<i64> = series
        .iter()
        .filter_map(|p| p.get(0).and_then(serde_json::Value::as_i64))
        .collect();
    let minutes = stamps
        .windows(2)
        .map(|w| (w[1] - w[0]) / 60_000)
        .filter(|m| *m > 0)
        .min()
        .unwrap_or(60)
        .clamp(15, 60);

    let mut points = BTreeMap::new();
    for entry in series {
        let Some(stamp) = entry.get(0).and_then(serde_json::Value::as_i64) else {
            continue;
        };
        let Some(price) = entry.get(1).and_then(serde_json::Value::as_f64) else {
            continue; // a `null`: an hour the auction did not price.
        };
        let start = OffsetDateTime::from_unix_timestamp_nanos(i128::from(stamp) * 1_000_000)
            .map_err(|e| SourceError::Timestamp(e.to_string()))?;
        expand(
            &mut points,
            start,
            minutes,
            eur_per_mwh_to_ct_per_kwh(decimal(price)?)?,
        );
    }
    if points.is_empty() {
        return Err(SourceError::Empty);
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(PriceSeries {
        points,
        source: Source::Smard,
        published_minutes: minutes as u16,
    })
}

// ── Energy-Charts ───────────────────────────────────────────────────────────

/// Parse a Fraunhofer Energy-Charts `co2eq` response into grams per kilowatt
/// hour per quarter hour.
///
/// ```json
/// {"unix_seconds":[1767222000,1767225600],"co2eq":[380.2,null],
///  "co2eq_forecast":[null,412.7]}
/// ```
///
/// Where a quarter hour has both, the measurement stands.
///
/// Not a price: it is what [`crate::stack::SlotPrice::co2_g_per_kwh`] carries,
/// and what turns a carbon preference into a term the objective can add up.
///
/// # Errors
/// [`SourceError`] when the arrays are missing or of different lengths.
pub fn energy_charts_co2(json: &str) -> Result<BTreeMap<Slot, f64>, SourceError> {
    let root: serde_json::Value = serde_json::from_str(json).map_err(|e| SourceError::Shape {
        expected: "Energy-Charts",
        detail: e.to_string(),
    })?;
    let seconds = root
        .get("unix_seconds")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::Shape {
            expected: "Energy-Charts",
            detail: "no `unix_seconds`".into(),
        })?;
    // Two series over the same stamps: what was measured, and what is forecast
    // from there on. The planner needs the second, a report the first.
    let series: Vec<&Vec<serde_json::Value>> = ["co2eq", "co2eq_forecast"]
        .iter()
        .filter_map(|name| root.get(*name).and_then(|v| v.as_array()))
        .collect();
    if series.is_empty() {
        return Err(SourceError::Shape {
            expected: "Energy-Charts",
            detail: "no `co2eq` array".into(),
        });
    }
    if let Some(odd) = series.iter().find(|values| values.len() != seconds.len()) {
        return Err(SourceError::Shape {
            expected: "Energy-Charts",
            detail: format!("{} stamps against {} values", seconds.len(), odd.len()),
        });
    }

    let stamps: Vec<i64> = seconds
        .iter()
        .filter_map(serde_json::Value::as_i64)
        .collect();
    let minutes = stamps
        .windows(2)
        .map(|w| (w[1] - w[0]) / 60)
        .filter(|m| *m > 0)
        .min()
        .unwrap_or(60)
        .clamp(15, 60);

    let mut out = BTreeMap::new();
    for (i, stamp) in seconds.iter().enumerate() {
        let value = series.iter().find_map(|values| values[i].as_f64());
        let (Some(stamp), Some(value)) = (stamp.as_i64(), value) else {
            continue;
        };
        let start = OffsetDateTime::from_unix_timestamp(stamp)
            .map_err(|e| SourceError::Timestamp(e.to_string()))?;
        for q in 0..(minutes / 15).max(1) {
            out.insert(
                Slot::containing(start + time::Duration::minutes(q * 15)),
                value,
            );
        }
    }
    if out.is_empty() {
        return Err(SourceError::Empty);
    }
    Ok(out)
}

// ── ENTSO-E ─────────────────────────────────────────────────────────────────

/// The classification sequence of the day-ahead coupling in DE-LU; 2 is the
/// second auction.
const DAY_AHEAD_COUPLING: u32 = 1;

/// The most bytes and points a day-ahead answer is read to. Two days in every
/// resolution of both auctions are a few hundred points and tens of kilobytes.
const A44_LIMITS: (u64, u64) = (4 * 1024 * 1024, 20_000);

/// Parse an ENTSO-E Transparency **A44** (day-ahead prices) document.
///
/// The reading is [`entsoe`]'s: an `A03` curve is published sparsely and a value
/// stands until the next position or the end of the Period, and a gap between
/// Periods stays a gap. This function picks the series: the day-ahead
/// coupling's, priced in €/MWh, the finer resolution where a quarter hour is
/// covered twice.
///
/// # Errors
/// [`SourceError::Refused`] with the platform's own words, [`SourceError::Shape`]
/// when the document is anything but an A44 publication, and
/// [`SourceError::Empty`] when it carries no usable price.
pub fn entsoe_a44(xml: &str) -> Result<PriceSeries, SourceError> {
    use entsoe::xml;

    let shape = |detail: String| SourceError::Shape {
        expected: "ENTSO-E A44",
        detail,
    };
    let refused = |error: entsoe::Error| match &error {
        entsoe::Error::Refused(ack) => SourceError::Refused {
            text: ack.text.clone(),
            unauthorized: ack.refusal == xml::Refusal::Unauthorized,
        },
        _ => shape(error.to_string()),
    };
    let (bytes, count) = A44_LIMITS;
    let limits = xml::Limits::default()
        .max_document_bytes(bytes)
        .max_points(count);
    let mut series = xml::read_with(xml.as_bytes(), limits)
        .map_err(refused)?
        .into_series()
        .map_err(refused)?;
    series.retain(|s| s.sequence.is_none_or(|n| n == DAY_AHEAD_COUPLING));
    if let Some(other) = series.iter().find_map(|s| {
        let unit = s.measure.map(|m| m.to_string());
        (unit.as_deref() != Some("EUR/MWH")).then(|| unit.unwrap_or_else(|| "no unit".into()))
    }) {
        return Err(shape(format!("a series in {other}, not EUR/MWH")));
    }

    // Coarse first, so a finer price for the same quarter hour replaces it.
    let mut priced: Vec<(i64, OffsetDateTime, Decimal)> = Vec::new();
    for point in series.iter().flat_map(entsoe::xml::Series::points) {
        let seconds = point.end.as_second() - point.start.as_second();
        let start = OffsetDateTime::from_unix_timestamp(point.start.as_second())
            .map_err(|e| SourceError::Timestamp(e.to_string()))?;
        priced.push((seconds / 60, start, eur_per_mwh_to_ct_per_kwh(point.value)?));
    }
    priced.sort_by_key(|(minutes, start, _)| (std::cmp::Reverse(*minutes), *start));
    let Some((finest, ..)) = priced.last().copied() else {
        return Err(SourceError::Empty);
    };
    let mut points = BTreeMap::new();
    for (minutes, start, price) in priced {
        expand(&mut points, start, minutes, price);
    }
    Ok(PriceSeries {
        points,
        source: Source::Entsoe,
        published_minutes: u16::try_from(finest).unwrap_or(60),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    use time::macros::datetime;

    #[test]
    fn awattar_converts_eur_per_mwh_to_ct_per_kwh_and_expands_the_hour() {
        // 2026-01-01T00:00+01:00 = 1767222000000 ms.
        let json = r#"{"object":"list","data":[
            {"start_timestamp":1767222000000,"end_timestamp":1767225600000,
             "marketprice":324.0,"unit":"Eur/MWh"}]}"#;
        let series = awattar(json).expect("a valid response");
        assert_eq!(series.published_minutes, 60);
        assert_eq!(series.len(), 4, "an hour is four quarter hours");
        // 324 €/MWh is 32,4 ct/kWh — not 3,24 and not 324.
        assert!(series.points.values().all(|p| *p == dec!(32.4)));
        let first = Slot::containing(datetime!(2026-01-01 00:00:00 +01:00));
        assert_eq!(series.points.get(&first), Some(&dec!(32.4)));
    }

    #[test]
    fn awattar_reads_a_quarter_hourly_feed_as_one() {
        let json = r#"{"object":"list","data":[
            {"start_timestamp":1767222000000,"end_timestamp":1767222900000,"marketprice":10.0},
            {"start_timestamp":1767222900000,"end_timestamp":1767223800000,"marketprice":-50.0}]}"#;
        let series = awattar(json).expect("a valid response");
        assert_eq!(series.published_minutes, 15);
        assert_eq!(series.len(), 2, "quarter hours are never expanded");
        assert_eq!(
            series
                .points
                .values()
                .filter(|p| **p < Decimal::ZERO)
                .count(),
            1,
            "a negative quarter hour is parsed as one"
        );
    }

    #[test]
    fn smard_skips_the_hours_the_auction_did_not_price() {
        let json = r#"{"meta":{},"series":[
            [1767222000000, 324.0],
            [1767225600000, null],
            [1767229200000, 100.0]]}"#;
        let series = smard(json).expect("a valid response");
        // Two priced hours expand to eight quarter hours; the null one is left
        // out rather than interpolated.
        assert_eq!(series.len(), 8);
        assert!(
            !series
                .points
                .contains_key(&Slot::containing(datetime!(2026-01-01 01:00:00 +01:00))),
            "a gap stays a gap"
        );
    }

    /// One A44 series: its classification sequence, its Period and its points.
    fn a44_series(
        sequence: Option<u32>,
        (start, end): (&str, &str),
        resolution: &str,
        points: &[(u32, &str)],
    ) -> String {
        use std::fmt::Write;
        let sequence = sequence.map_or_else(String::new, |n| {
            format!(
                "<classificationSequence_AttributeInstanceComponent.position>{n}\
                 </classificationSequence_AttributeInstanceComponent.position>"
            )
        });
        let mut xml = format!(
            r#"<TimeSeries><mRID>1</mRID>
            <auction.type>A01</auction.type><businessType>A62</businessType>
            <in_Domain.mRID codingScheme="A01">10Y1001A1001A82H</in_Domain.mRID>
            <out_Domain.mRID codingScheme="A01">10Y1001A1001A82H</out_Domain.mRID>
            <contract_MarketAgreement.type>A01</contract_MarketAgreement.type>
            <currency_Unit.name>EUR</currency_Unit.name>
            <price_Measure_Unit.name>MWH</price_Measure_Unit.name>
            {sequence}<curveType>A03</curveType>
            <Period><timeInterval><start>{start}</start><end>{end}</end></timeInterval>
            <resolution>{resolution}</resolution>"#
        );
        for (position, amount) in points {
            let _ = write!(
                xml,
                "<Point><position>{position}</position>\
                 <price.amount>{amount}</price.amount></Point>"
            );
        }
        xml + "</Period></TimeSeries>"
    }

    fn a44(series: &[String]) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <Publication_MarketDocument xmlns="urn:iec62325.351:tc57wg16:451-3:publicationdocument:7:3">
            <mRID>a</mRID><revisionNumber>1</revisionNumber><type>A44</type>
            {}</Publication_MarketDocument>"#,
            series.concat()
        )
    }

    const NEW_YEAR: (&str, &str) = ("2025-12-31T23:00Z", "2026-01-01T23:00Z");

    fn at(series: &PriceSeries, minutes: i64) -> Decimal {
        let first = datetime!(2026-01-01 00:00:00 +01:00);
        series.points[&Slot::containing(first + time::Duration::minutes(minutes))]
    }

    #[test]
    fn entsoe_prices_the_whole_day_from_a_sparse_curve() {
        // A value stands until the next position, and the last one until the
        // end of the Period: 90 is the last position published of 96.
        let xml = a44(&[a44_series(
            Some(1),
            NEW_YEAR,
            "PT15M",
            &[(1, "324.0"), (2, "-50.0"), (4, "10.0"), (90, "77.70")],
        )]);
        let series = entsoe_a44(&xml).expect("a valid A44");
        assert_eq!(series.published_minutes, 15);
        assert_eq!(series.len(), 96);
        assert_eq!(at(&series, 0), dec!(32.4));
        assert_eq!(at(&series, 15), dec!(-5.0));
        assert_eq!(at(&series, 30), dec!(-5.0), "as before");
        assert_eq!(at(&series, 45), dec!(1.0));
        assert_eq!(at(&series, 95 * 15), dec!(7.77), "to the end of the day");
    }

    #[test]
    fn entsoe_keeps_the_day_ahead_coupling_whatever_the_order() {
        let coupling = a44_series(Some(1), NEW_YEAR, "PT15M", &[(1, "100.0")]);
        let second = a44_series(Some(2), NEW_YEAR, "PT15M", &[(1, "999.0")]);
        for order in [[coupling.clone(), second.clone()], [second, coupling]] {
            let series = entsoe_a44(&a44(&order)).expect("a valid A44");
            assert_eq!(series.len(), 96);
            assert!(series.points.values().all(|p| *p == dec!(10.0)));
        }
    }

    #[test]
    fn entsoe_prefers_the_finer_of_two_resolutions() {
        let hourly = a44_series(Some(1), NEW_YEAR, "PT60M", &[(1, "100.0")]);
        let quarter = a44_series(
            Some(1),
            ("2025-12-31T23:00Z", "2026-01-01T00:00Z"),
            "PT15M",
            &[(1, "200.0")],
        );
        for order in [[hourly.clone(), quarter.clone()], [quarter, hourly]] {
            let series = entsoe_a44(&a44(&order)).expect("a valid A44");
            assert_eq!(series.len(), 96);
            assert_eq!(at(&series, 45), dec!(20.0));
            assert_eq!(at(&series, 60), dec!(10.0));
        }
    }

    #[test]
    fn entsoe_expands_an_hourly_curve_without_averaging_it() {
        let xml = a44(&[a44_series(
            None,
            ("2025-12-31T23:00Z", "2026-01-01T01:00Z"),
            "PT60M",
            &[(1, "100.0"), (2, "200.0")],
        )]);
        let series = entsoe_a44(&xml).expect("a valid A44");
        assert_eq!((series.len(), series.published_minutes), (8, 60));
        // Every quarter of the first hour carries the hour's price, undivided.
        for m in [0, 15, 30, 45] {
            assert_eq!(at(&series, m), dec!(10.0));
        }
        assert_eq!(at(&series, 60), dec!(20.0));
    }

    #[test]
    fn the_clock_change_days_have_92_and_100_quarter_hours() {
        // The last Sundays of March and October: positions are instants, so the
        // missing hour is missing and both 02:00s get slots of their own.
        for (day, slots) in [
            (("2026-03-28T23:00Z", "2026-03-29T22:00Z"), 92),
            (("2026-10-24T22:00Z", "2026-10-25T23:00Z"), 100),
        ] {
            let xml = a44(&[a44_series(
                Some(1),
                day,
                "PT15M",
                &[(1, "10.0"), (50, "20.0")],
            )]);
            assert_eq!(entsoe_a44(&xml).expect("a valid A44").len(), slots);
        }
    }

    #[test]
    fn entsoe_refuses_what_is_not_a_euro_price() {
        let xml = a44(&[a44_series(Some(1), NEW_YEAR, "PT15M", &[(1, "10.0")])])
            .replace("<currency_Unit.name>EUR", "<currency_Unit.name>PLN");
        let error = entsoe_a44(&xml).expect_err("zloty are not euros");
        assert!(error.to_string().contains("PLN"), "{error}");
    }

    #[test]
    fn entsoe_says_why_the_platform_refused() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <Acknowledgement_MarketDocument xmlns="urn:iec62325.351:tc57wg16:451-1:acknowledgementdocument:7:0">
            <mRID>x</mRID><Reason><code>999</code>
            <text>Unauthorized. Missing or invalid security token.</text></Reason>
            </Acknowledgement_MarketDocument>"#;
        let SourceError::Refused { text, unauthorized } = entsoe_a44(xml).unwrap_err() else {
            panic!("a refusal");
        };
        assert!(unauthorized && text.contains("security token"), "{text}");
    }

    #[test]
    fn a_document_with_its_own_entities_is_refused() {
        let xml = a44(&[a44_series(Some(1), NEW_YEAR, "PT15M", &[(1, "&p;")])]).replace(
            "<Publication_MarketDocument",
            r#"<!DOCTYPE x [<!ENTITY p "1.0">]><Publication_MarketDocument"#,
        );
        assert!(matches!(entsoe_a44(&xml), Err(SourceError::Shape { .. })));
    }

    /// Every cent an auction can clear at, through the two ways in.
    #[test]
    fn every_price_is_held_exactly() {
        for cents in -50_000..=400_000_i64 {
            let published = Decimal::new(cents, 2);
            let ct = Decimal::new(cents, 3);
            let json: f64 = published.to_string().parse().expect("a number");
            assert_eq!(
                eur_per_mwh_to_ct_per_kwh(decimal(json).unwrap()).unwrap(),
                ct,
                "{published} €/MWh"
            );
        }
    }

    #[test]
    fn a_request_asks_for_today_and_tomorrow() {
        // 00:30 local on 2 January is still 1 January in UTC.
        let now = datetime!(2026-01-01 23:30:00 UTC);
        let url = |source: Source| {
            let requests = source.requests(None, now);
            assert_eq!(requests.len(), 1, "{source:?}");
            requests[0].url.clone()
        };
        let entsoe = url(Source::Entsoe);
        assert!(
            entsoe.starts_with("https://web-api.tp.entsoe.eu/api?"),
            "{entsoe}"
        );
        for part in [
            "documentType=A44",
            "in_Domain=10Y1001A1001A82H",
            "periodStart=202601012300",
            "periodEnd=202601032300",
            "osition=1",
        ] {
            assert!(entsoe.contains(part), "{part} in {entsoe}");
        }
        assert_eq!(
            url(Source::Awattar),
            "https://api.awattar.de/v1/marketdata?start=1767308400000&end=1767481200000"
        );
        assert_eq!(
            url(Source::Smard),
            // Monday, 29 December 2025, 00:00 in Berlin.
            "https://www.smard.de/app/chart_data/4169/DE-LU/4169_DE-LU_quarterhour_1766962800000.json"
        );
        assert_eq!(
            url(Source::EnergyCharts),
            "https://api.energy-charts.info/co2eq?country=de"
        );
    }

    #[test]
    fn smard_is_asked_for_the_next_week_on_a_sunday() {
        let requests = Source::Smard.requests(
            Some("https://mirror.example/"),
            datetime!(2026-03-29 10:00:00 UTC),
        );
        assert_eq!(
            requests
                .iter()
                .map(|r| r.may_be_missing)
                .collect::<Vec<_>>(),
            [false, true]
        );
        // The clocks went forward that Sunday: Monday begins at 22:00 UTC.
        assert!(
            requests[0].url.ends_with("_1774220400000.json"),
            "{requests:?}"
        );
        assert!(
            requests[1].url.ends_with("_1774821600000.json"),
            "{requests:?}"
        );
        assert!(requests[0].url.starts_with("https://mirror.example/4169/"));
    }

    #[test]
    fn energy_charts_carbon_intensity_is_read_per_quarter_hour() {
        let json = r#"{"unix_seconds":[1767222000,1767225600],"co2eq":[380.2,412.7]}"#;
        let co2 = energy_charts_co2(json).expect("a valid response");
        assert_eq!(co2.len(), 8);
        let first = Slot::containing(datetime!(2026-01-01 00:00:00 +01:00));
        assert!((co2[&first] - 380.2).abs() < 1e-9);
    }

    #[test]
    fn the_carbon_forecast_continues_the_measurement() {
        let json = r#"{"unix_seconds":[1767222000,1767222900,1767223800],
            "co2eq":[380.2,390.0,null],"co2eq_forecast":[null,400.0,412.7]}"#;
        let co2 = energy_charts_co2(json).expect("a valid response");
        assert_eq!(
            co2.values().copied().collect::<Vec<_>>(),
            [380.2, 390.0, 412.7]
        );
    }

    #[test]
    fn nonsense_is_refused_rather_than_guessed_at() {
        assert!(matches!(
            awattar("not json"),
            Err(SourceError::Shape { .. })
        ));
        assert!(matches!(smard(r#"{"series":[]}"#), Err(SourceError::Empty)));
        assert!(matches!(
            entsoe_a44("<other/>"),
            Err(SourceError::Shape { .. })
        ));
        assert!(matches!(
            energy_charts_co2(r#"{"unix_seconds":[1,2],"co2eq":[1.0]}"#),
            Err(SourceError::Shape { .. })
        ));
    }
}
