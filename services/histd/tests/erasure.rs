//! Erasing a household's record: what goes, what stays, and that a restored
//! backup does not bring it back.

use ems_core::prelude::{GuardRule, Power, Slot};
use ems_grid::evidence::ControlEvent;
use ems_grid::mispel::QuarterHour;
use ems_grid::para14a::ControlMode;
use histd::erasure::{Basis, Journal, Request};
use time::macros::datetime;

const RECORDED: time::OffsetDateTime = datetime!(2026-01-15 17:00:00 UTC);
const ERASED: time::OffsetDateTime = datetime!(2026-02-01 09:00:00 UTC);
const NEXT_HOUSEHOLD: time::OffsetDateTime = datetime!(2026-03-01 12:00:00 UTC);

fn request() -> Request {
    Request {
        basis: Basis::Request,
        client_reference: Some("dsar-2026-0042".into()),
    }
}

async fn recorded() -> (ems_service::testdb::Postgres, histd::Store) {
    let fixture = ems_service::testdb::Postgres::start(histd::store::MIGRATIONS).await;
    let store = histd::Store::new(fixture.db.clone());
    let event = ControlEvent::received(
        GuardRule::Lpc,
        ControlMode::Ems,
        Power::from_kw(4.2),
        Power::from_kw(10.5),
        RECORDED,
    );
    store.put_control_event("haus-1", &event).await.unwrap();
    quarter(&store, RECORDED).await;
    (fixture, store)
}

async fn quarter(store: &histd::Store, at: time::OffsetDateTime) {
    store
        .put_quarter_hour("haus-1", &QuarterHour::empty(Slot::containing(at)), at)
        .await
        .unwrap();
}

async fn quarters(store: &histd::Store) -> usize {
    store
        .quarter_hours("haus-1", None, None)
        .await
        .unwrap()
        .len()
}

#[tokio::test]
async fn an_erasure_keeps_the_control_evidence_and_says_until_when() {
    let (_fixture, store) = recorded().await;
    let erasure = store
        .erase("haus-1", &request(), "e-1".into(), ERASED, None, &[])
        .await
        .unwrap();

    assert_eq!(quarters(&store).await, 0, "the readings are gone");
    assert_eq!(
        store.control_event_count("haus-1").await.unwrap(),
        1,
        "[A1 7.3] keeps the evidence"
    );
    let notice = serde_json::to_value(&erasure.notice).unwrap();
    assert_eq!(notice["profile"], "erasure@1");
    assert_eq!(notice["subject"]["kind"], "unit");
    assert_eq!(notice["subject"]["id"], "haus-1");
    assert_eq!(notice["client_reference"], "dsar-2026-0042");
    assert_eq!(notice["retained"][0]["category"], "§ 14a control evidence");
    assert_eq!(notice["retained"][0]["until"], "2028-01-15");
    assert_eq!(notice["retained"][1]["until"], "2029-12-31");
}

#[tokio::test]
async fn a_restored_backup_is_erased_again_on_start_and_the_next_household_stays() {
    let journal_dir = std::env::temp_dir().join(format!("histd-journal-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&journal_dir).unwrap();
    let journal = Journal::at(journal_dir.join("erasures.ndjson"));
    let (fixture, store) = recorded().await;
    store
        .erase(
            "haus-1",
            &request(),
            "e-1".into(),
            ERASED,
            Some(&journal),
            &["fleet".into()],
        )
        .await
        .unwrap();
    quarter(&store, NEXT_HOUSEHOLD).await;

    // A dump taken before the erasure: its readings are back, its record of the
    // erasure is not.
    quarter(&store, RECORDED).await;
    fixture
        .db
        .get()
        .await
        .unwrap()
        .batch_execute("DELETE FROM erasure")
        .await
        .unwrap();
    assert_eq!(quarters(&store).await, 2);

    let restored = histd::erasure::reapply(&store, &journal, &["fleet".into()])
        .await
        .unwrap();

    assert_eq!(restored, 1, "the restored reading is erased again");
    assert_eq!(
        quarters(&store).await,
        1,
        "what the next household recorded stays"
    );
    let pending = store.undelivered_erasures(&["fleet".into()]).await.unwrap();
    assert_eq!(pending.len(), 1, "and the subscriber is told again");
    assert_eq!(pending[0].1, "fleet");
    std::fs::remove_dir_all(journal_dir).unwrap();
}

#[tokio::test]
async fn the_announcement_is_a_signed_cloudevent_with_the_profile_as_its_schema() {
    let (_fixture, store) = recorded().await;
    let key = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    let (sender, mut received) = tokio::sync::mpsc::channel(1);
    let app = axum::Router::new().route(
        "/erasures",
        axum::routing::post(
            move |headers: axum::http::HeaderMap, body: axum::body::Bytes| {
                let sender = sender.clone();
                async move {
                    sender.send((headers, body)).await.unwrap();
                    axum::http::StatusCode::NO_CONTENT
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/erasures", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let settings = histd::erasure::Settings {
        journal: None,
        source: "ems://histd/test".into(),
        subscribers: vec![histd::erasure::Subscriber {
            name: "fleet".into(),
            url,
            signing_key: ems_service::Secret::literal(key),
        }],
    };
    store
        .erase(
            "haus-1",
            &request(),
            "e-1".into(),
            ERASED,
            None,
            &settings.names(),
        )
        .await
        .unwrap();

    histd::erasure::deliver_once(&store, &settings, &reqwest::Client::new())
        .await
        .unwrap();

    let (headers, body) = received.recv().await.unwrap();
    let webhook = ems_service::webhook::parse_secret(key).unwrap();
    ems_service::webhook::verify([&webhook], &headers, &body, time::OffsetDateTime::now_utc())
        .expect("signed with the subscriber's key");
    let event: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(event["type"], "de.ems.site.erased");
    assert_eq!(event["dataschema"], "urn:open-utility-stack:erasure:1");
    assert_eq!(event["dataclassification"], "confidential");
    assert_eq!(event["dataregulation"], "GDPR");
    assert_eq!(event["source"], "ems://histd/test");
    assert_eq!(event["id"], "e-1");
    assert_eq!(event["partitionkey"], "haus-1");
    assert_eq!(event["data"]["profile"], "erasure@1");
    assert!(
        store
            .undelivered_erasures(&["fleet".into()])
            .await
            .unwrap()
            .is_empty(),
        "delivered once"
    );
}

#[tokio::test]
async fn a_receiver_that_is_gone_or_refuses_does_not_hold_up_the_others() {
    let (_fixture, store) = recorded().await;
    let everyone = ["gone".to_owned(), "refuses".into(), "fleet".into()];
    for n in 0..101 {
        store
            .erase(
                "haus-1",
                &request(),
                format!("e-{n:03}"),
                ERASED + time::Duration::seconds(n),
                None,
                if n < 100 { &everyone[..2] } else { &everyone },
            )
            .await
            .unwrap();
        store
            .erasure_attempted(&format!("e-{n:03}"), "refuses")
            .await
            .unwrap();
    }

    let pending = store.undelivered_erasures(&everyone[1..]).await.unwrap();

    assert_eq!(
        (pending[0].1.as_str(), pending[0].0.id.as_str()),
        ("fleet", "e-100")
    );
    assert!(pending.iter().all(|(_, name)| name != "gone"));
}
