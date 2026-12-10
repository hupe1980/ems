//! `tariffd check`: ask every configured source once and say what came back.
//!
//! The question an operator has after writing the configuration, answered before
//! a service runs: does each source answer, and is today in it.

use std::collections::BTreeMap;

use ems_core::prelude::Slot;
use ems_tariff::source::Source;
use time::OffsetDateTime;

use crate::config::Endpoint;
use crate::upstream::{Fetched, Upstream};

/// What one source said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The source.
    pub source: Source,
    /// What it covers, or why it does not work and what to do.
    pub result: Result<Coverage, Fault>,
}

/// The quarter hours a source answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Coverage {
    /// How many.
    pub quarter_hours: usize,
    /// The first.
    pub first: Slot,
    /// The last.
    pub last: Slot,
}

/// Why a source does not work, and what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    /// The publisher's reason, or this service's.
    pub why: String,
    /// The next step.
    pub fix: String,
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self.source.name();
        match &self.result {
            Ok(Coverage {
                quarter_hours,
                first,
                last,
            }) => write!(
                f,
                "ok      {name:<14} {quarter_hours} quarter hours of {}, {} to {}",
                if self.source.publishes_prices() {
                    "prices"
                } else {
                    "carbon intensity"
                },
                local(*first),
                local(last.next()),
            ),
            Err(Fault { why, fix }) if fix.is_empty() => write!(f, "failed  {name:<14} {why}"),
            Err(Fault { why, fix }) => {
                write!(f, "failed  {name:<14} {why}\n{:23}fix: {fix}", "")
            }
        }
    }
}

/// A slot's beginning as a household reads it.
fn local(slot: Slot) -> String {
    let minute = slot.local_minute_of_day();
    format!(
        "{} {:02}:{:02}",
        slot.local_date(),
        minute / 60,
        minute % 60
    )
}

/// Ask each source once, with the credentials already read.
///
/// `sources` holds the faults of endpoints that could not be prepared, so one
/// missing token does not hide what the other sources say.
pub async fn check<U: Upstream>(
    upstream: &U,
    sources: &BTreeMap<Source, anyhow::Result<Endpoint>>,
    now: OffsetDateTime,
) -> Vec<Report> {
    let mut reports = Vec::new();
    for (source, endpoint) in sources {
        let result = match endpoint {
            Err(e) => Err(Fault {
                why: e.to_string(),
                fix: String::new(),
            }),
            Ok(_) => match upstream.fetch(*source, now).await {
                Ok(fetched) => covering(&fetched, now),
                Err(e) => Err(Fault {
                    why: e.to_string(),
                    fix: e.fix().to_owned(),
                }),
            },
        };
        reports.push(Report {
            source: *source,
            result,
        });
    }
    reports
}

/// What an answer covers. One without the present quarter hour is a publisher
/// that stopped, whatever its status code said.
fn covering(fetched: &Fetched, now: OffsetDateTime) -> Result<Coverage, Fault> {
    let slots: std::collections::BTreeSet<Slot> = fetched
        .series
        .points
        .keys()
        .chain(fetched.co2_g_per_kwh.keys())
        .copied()
        .collect();
    let fault = |why: String| Fault {
        why,
        fix: "try again later; another source can cover the gap meanwhile".into(),
    };
    let (Some(first), Some(last)) = (slots.first().copied(), slots.last().copied()) else {
        return Err(fault("the answer holds no quarter hour".into()));
    };
    if !slots.contains(&Slot::containing(now)) {
        return Err(fault(format!(
            "the answer covers {} to {} and not now",
            local(first),
            local(last.next())
        )));
    }
    Ok(Coverage {
        quarter_hours: slots.len(),
        first,
        last,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::{UpstreamError, parse};
    use time::macros::datetime;

    const NOW: OffsetDateTime = datetime!(2026-01-01 00:20:00 +01:00);

    /// Answers one hour of prices for SMARD and a refusal for ENTSO-E.
    struct Two;

    #[allow(
        clippy::unused_async_trait_impl,
        reason = "a test double answers at once; the trait is async for the real fetch"
    )]
    impl Upstream for Two {
        async fn fetch(&self, source: Source, _: OffsetDateTime) -> Result<Fetched, UpstreamError> {
            match source {
                Source::Smard => parse(source, r#"{"series":[[1767222000000, 80.0]]}"#),
                _ => Err(UpstreamError::Status {
                    feed: source,
                    status: 401,
                    reason: Some("Unauthorized".into()),
                }),
            }
        }
    }

    #[tokio::test]
    async fn each_source_is_reported_with_its_coverage_or_its_fix() {
        let sources = BTreeMap::from([
            (Source::Entsoe, Ok(Endpoint::default())),
            (Source::Smard, Ok(Endpoint::default())),
            (Source::Awattar, Err(anyhow::anyhow!("remove the token"))),
        ]);
        let text: Vec<String> = check(&Two, &sources, NOW)
            .await
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            text,
            [
                "failed  entsoe         HTTP 401: Unauthorized\n                       \
                 fix: check this source's `token`",
                "ok      smard          4 quarter hours of prices, 2026-01-01 00:00 to 2026-01-01 01:00",
                "failed  awattar        remove the token",
            ]
        );
    }

    #[tokio::test]
    async fn an_answer_without_the_present_is_a_failure() {
        let sources = BTreeMap::from([(Source::Smard, Ok(Endpoint::default()))]);
        let reports = check(&Two, &sources, NOW + time::Duration::days(2)).await;
        let Err(fault) = &reports[0].result else {
            panic!("yesterday's curve is not today's");
        };
        assert!(fault.why.contains("not now"), "{}", fault.why);
    }
}
