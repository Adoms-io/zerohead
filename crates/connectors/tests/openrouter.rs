//! The OpenRouter key check against the stand-in (`plan/15` §7).

mod openrouter_standin;

use std::time::Duration;

use openrouter_standin::{Fault, OpenRouterStandin};
use tokio_util::sync::CancellationToken;
use zerohead_connectors::{
    KeyCheck, Limits, OpenRouterClient, Secret, SecretKey, open_openrouter_key,
    openrouter_key_problem, seal_openrouter_key,
};

fn made_up_key() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    [
        "sk",
        "or",
        "test",
        &format!("{}{nanos}", std::process::id()),
    ]
    .join("-")
}

#[tokio::test]
async fn a_key_is_accepted_refused_or_not_answered() {
    let key = made_up_key();
    let standin = OpenRouterStandin::start(key.clone()).await;
    let client = OpenRouterClient::for_test(standin.url.clone(), &Limits::default()).unwrap();
    let cancel = CancellationToken::new();

    assert_eq!(
        client.check_key(&Secret::new(key.clone()), &cancel).await,
        KeyCheck::Accepted
    );
    assert_eq!(
        client.check_key(&Secret::new(made_up_key()), &cancel).await,
        KeyCheck::Refused
    );
    standin.set_fault(Fault::Status(403));
    assert_eq!(
        client.check_key(&Secret::new(key.clone()), &cancel).await,
        KeyCheck::Refused
    );
    for fault in [
        Fault::Status(429),
        Fault::Status(500),
        Fault::BadJson,
        Fault::NoData,
        Fault::Huge,
    ] {
        standin.set_fault(fault);
        assert_eq!(
            client.check_key(&Secret::new(key.clone()), &cancel).await,
            KeyCheck::Unreachable,
            "{fault:?}"
        );
    }
    standin.set_fault(Fault::DelayMs(30_000));
    let cancel_soon = CancellationToken::new();
    let trigger = cancel_soon.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        trigger.cancel();
    });
    assert_eq!(
        client.check_key(&Secret::new(key), &cancel_soon).await,
        KeyCheck::Unreachable
    );
}

#[test]
fn a_key_is_sealed_and_opened_and_its_shape_is_checked() {
    let vault = SecretKey::generate();
    let key = made_up_key();
    let sealed = seal_openrouter_key(&vault, &Secret::new(key.clone())).unwrap();
    assert!(!sealed.contains(&key));
    assert_eq!(open_openrouter_key(&vault, &sealed).unwrap().as_str(), key);
    assert!(open_openrouter_key(&SecretKey::generate(), &sealed).is_err());

    assert_eq!(openrouter_key_problem(&key), None);
    for bad in [
        "short",
        "has space inside",
        "line\nbreak-long",
        &"x".repeat(2000),
    ] {
        assert!(openrouter_key_problem(bad).is_some(), "{bad}");
    }
}
