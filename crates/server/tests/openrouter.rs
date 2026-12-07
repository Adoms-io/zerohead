//! The OpenRouter key on `/ws` against the loopback stand-in (`plan/15`). Nothing here contacts
//! OpenRouter or any outside service, and no real agent runs.

mod common;
#[path = "../../connectors/tests/openrouter_standin/mod.rs"]
mod openrouter_standin;

use std::time::Duration;

use common::{Client, TestServer};
use openrouter_standin::{Fault, OpenRouterStandin};
use serde_json::json;

fn made_up_key(tag: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    ["sk", "or", "test", tag, &nanos.to_string()].join("-")
}

struct Rig {
    server: TestServer,
    client: Client,
    standin: OpenRouterStandin,
    key: String,
}

impl Rig {
    async fn new() -> Self {
        let key = made_up_key("good");
        let standin = OpenRouterStandin::start(key.clone()).await;
        let server = TestServer::start().await;
        server.server.point_openrouter_at(&standin.url).unwrap();
        let client = server.client().await;
        Self {
            server,
            client,
            standin,
            key,
        }
    }

    fn database_holds(&self, text: &str) -> bool {
        let bytes = std::fs::read(self.server.dir.path().join("data/instance.sqlite")).unwrap();
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    }
}

#[tokio::test]
async fn the_key_is_checked_sealed_never_shown_and_removed() {
    let mut rig = Rig::new().await;
    assert_eq!(
        rig.client.ok("openrouter.status", json!({})).await,
        json!({"key": {"set": false}})
    );

    // A key OpenRouter refuses is not stored, and the refusal never quotes it.
    let wrong = made_up_key("wrong");
    let error = rig
        .client
        .call("openrouter.set_key", json!({"api_key": wrong}))
        .await
        .unwrap_err();
    assert_eq!(
        error.message,
        "OpenRouter refused that key. Check the key and try again."
    );
    // A malformed key is refused by its shape, and the params are never quoted either.
    let spaced = format!("{} {}", made_up_key("a"), made_up_key("b"));
    let error = rig
        .client
        .call("openrouter.set_key", json!({"api_key": spaced, "extra": 1}))
        .await
        .unwrap_err();
    assert!(!error.message.contains(&spaced));
    let error = rig
        .client
        .call("openrouter.set_key", json!({"api_key": 5}))
        .await
        .unwrap_err();
    assert!(!error.message.contains('5'));
    assert_eq!(
        rig.client.ok("openrouter.status", json!({})).await["key"],
        json!({"set": false})
    );

    // A good key, with spaces around it as a paste may have: checked, sealed, never sent back.
    let set = rig
        .client
        .ok(
            "openrouter.set_key",
            json!({"api_key": format!("  {}\n", rig.key)}),
        )
        .await;
    assert_eq!(set["status"]["key"], json!({"set": true}));
    assert!(set["status"]["verified_at"].is_i64());
    assert!(!set.to_string().contains(&rig.key));
    let event = rig.client.event_named("openrouter.changed").await;
    assert_eq!(event["data"]["status"]["key"], json!({"set": true}));
    assert!(event.get("company_id").is_none());
    assert!(!event.to_string().contains(&rig.key));
    assert!(
        !rig.database_holds(&rig.key),
        "the key is stored in plain text"
    );
    let stored = rig.server.server.store().get_openrouter_config().unwrap();
    assert!(stored.api_key_sealed.is_some());

    // Testing: good, then refused once the key is revoked at OpenRouter; never deleted.
    let tested = rig.client.ok("openrouter.test_key", json!({})).await;
    assert_eq!(tested["ok"], true);
    rig.standin.set_key(made_up_key("rotated"));
    let tested = rig.client.ok("openrouter.test_key", json!({})).await;
    assert_eq!(tested["ok"], false);
    assert_eq!(
        tested["status"]["error"],
        "OpenRouter refused the saved key. Replace it in Settings."
    );
    assert_eq!(tested["status"]["key"], json!({"set": true}));

    // A 429, a 5xx, a timeout or a page that is not OpenRouter's: unreachable, key kept.
    for fault in [Fault::Status(429), Fault::Status(503), Fault::BadJson] {
        rig.standin.set_fault(fault);
        let tested = rig.client.ok("openrouter.test_key", json!({})).await;
        assert_eq!(tested["ok"], false, "{fault:?}");
        assert_eq!(
            tested["status"]["error"],
            "OpenRouter could not be reached. Try again later."
        );
        assert_eq!(tested["status"]["key"], json!({"set": true}));
    }
    rig.standin.set_fault(Fault::None);

    let removed = rig.client.ok("openrouter.remove_key", json!({})).await;
    assert_eq!(removed, json!({"key": {"set": false}}));
    // Every check sent one too; the removal's is the last.
    loop {
        let event = rig.client.event_named("openrouter.changed").await;
        if event["data"]["status"]["key"] == json!({"set": false}) {
            break;
        }
    }
    let tested = rig.client.ok("openrouter.test_key", json!({})).await;
    assert_eq!(tested["ok"], false);

    // Nothing in the activity log of any company names the key.
    let companies = rig.client.ok("companies.list", json!({})).await;
    for company in companies["companies"].as_array().unwrap_or(&Vec::new()) {
        let log = rig
            .client
            .ok("activity.list", json!({"company_id": company["id"]}))
            .await;
        assert!(!log.to_string().contains(&rig.key));
    }
}

#[tokio::test]
async fn an_unreachable_openrouter_saves_nothing() {
    let mut rig = Rig::new().await;
    rig.standin.set_fault(Fault::Status(500));
    let error = rig
        .client
        .call("openrouter.set_key", json!({"api_key": rig.key}))
        .await
        .unwrap_err();
    assert_eq!(
        error.message,
        "OpenRouter could not be reached. Try again later."
    );
    assert_eq!(
        rig.client.ok("openrouter.status", json!({})).await["key"],
        json!({"set": false})
    );
    assert!(rig.client.no_event_within(Duration::from_millis(200)).await);
}

#[tokio::test]
async fn the_stand_in_must_be_on_loopback() {
    let server = TestServer::start().await;
    assert!(
        server
            .server
            .point_openrouter_at("https://openrouter.ai")
            .is_err()
    );
    assert!(
        server
            .server
            .point_openrouter_at("http://example.test:80")
            .is_err()
    );
}
