//! The computer's side of pairing by code (PROTOCOL.md §10) and of signing in for its owner,
//! against the stand-in service.

use zerohead_link::testing::FakeService;
use zerohead_link::{
    ComputerLink, ConnectConfig, LinkError, PairingOutcome, account_info, cancel_pairing_code,
    create_pairing_code, generate_computer_keys, list_account_devices, pairing_status,
    register_computer, remove_paired_device, sign_in_with_password, sign_out,
    sign_up_with_password,
};

/// A made-up password, built here so no line holds one.
fn password() -> String {
    format!("pw-{}", 1_000_000 + std::process::id())
}

async fn linked(service: &FakeService) -> (ConnectConfig, ComputerLink) {
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let session = sign_up_with_password(&cfg, "Owner", "owner@example.test", &password(), false)
        .await
        .unwrap();
    let link = register_computer(&cfg, &session, "test computer", &generate_computer_keys())
        .await
        .unwrap();
    sign_out(&cfg, &session).await.unwrap();
    (cfg, link)
}

#[tokio::test]
async fn a_sign_up_asks_for_email_only_when_the_box_was_ticked() {
    let service = FakeService::start().await;
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let pw = password();

    sign_up_with_password(&cfg, "Owner", "owner@example.test", &pw, false)
        .await
        .unwrap();
    sign_up_with_password(&cfg, "Owner", "owner@example.test", &pw, true)
        .await
        .unwrap();
    let said = service.sign_ups();
    // Not ticked: the field is not sent at all, which every service reads as "no".
    assert!(said[0].get("marketing_opt_in").is_none(), "{}", said[0]);
    assert_eq!(said[1]["marketing_opt_in"], true);
    assert!(said.iter().all(|body| body.get("password").is_none()));
}

#[tokio::test]
async fn the_server_signs_up_signs_in_and_links_itself_with_no_browser() {
    let service = FakeService::start().await;
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let pw = password();

    let session = sign_up_with_password(&cfg, "Owner", "owner@example.test", &pw, false)
        .await
        .unwrap();
    let account = account_info(&cfg, &session).await.unwrap();
    assert_eq!(account.email, service.email());
    let again = sign_in_with_password(&cfg, "owner@example.test", &pw)
        .await
        .unwrap();
    register_computer(&cfg, &again, "computer", &generate_computer_keys())
        .await
        .unwrap();
    assert_eq!(service.sign_ins(), 2);
}

#[tokio::test]
async fn a_refused_sign_in_or_sign_up_says_why_in_the_services_words_and_never_the_password() {
    let service = FakeService::start().await;
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let pw = password();
    service.set_password(&pw);

    let wrong = sign_in_with_password(&cfg, "owner@example.test", "not-the-password")
        .await
        .unwrap_err();
    assert_eq!(
        wrong,
        LinkError::Refused("INVALID_EMAIL_OR_PASSWORD".into())
    );
    let taken = sign_up_with_password(&cfg, "Owner", "taken@example.test", &pw, false)
        .await
        .unwrap_err();
    assert_eq!(
        taken,
        LinkError::Refused("USER_ALREADY_EXISTS_USE_ANOTHER_EMAIL".into())
    );
    let short = sign_up_with_password(&cfg, "Owner", "owner@example.test", "short", false)
        .await
        .unwrap_err();
    assert_eq!(short, LinkError::Refused("PASSWORD_TOO_SHORT".into()));
    for error in [&wrong, &taken, &short] {
        let text = format!("{error} {error:?}");
        assert!(!text.contains(&pw) && !text.contains("not-the-password"));
    }
}

#[tokio::test]
async fn a_code_is_made_shown_used_and_seen_to_be_used() {
    let service = FakeService::start().await;
    let (cfg, link) = linked(&service).await;

    let code = create_pairing_code(&cfg, &link).await.unwrap();
    assert_eq!(service.pairing_code().as_deref(), Some(code.code.as_str()));
    assert!(
        !format!("{code:?}").contains(&code.code),
        "Debug hides the code"
    );
    let waiting = pairing_status(&cfg, &link, &code.id).await.unwrap();
    assert_eq!(waiting.status, PairingOutcome::Pending);
    assert!(waiting.device.is_none());

    let device = service
        .redeem_pairing_code(&code.code.to_lowercase(), "Chrome on Mac")
        .expect("the live code works");
    assert!(
        service.redeem_pairing_code(&code.code, "Second").is_none(),
        "a code works once"
    );
    let done = pairing_status(&cfg, &link, &code.id).await.unwrap();
    assert_eq!(done.status, PairingOutcome::Redeemed);
    let paired = done.device.unwrap();
    assert_eq!(
        (paired.id.as_str(), paired.name.as_str()),
        (device.id.as_str(), "Chrome on Mac")
    );
    // The computer's own list of names has it.
    assert!(
        list_account_devices(&cfg, &link)
            .await
            .unwrap()
            .iter()
            .any(|d| d.id == device.id)
    );

    // It can remove that device, and only a paired one.
    assert!(remove_paired_device(&cfg, &link, &device.id).await.unwrap());
    assert!(!remove_paired_device(&cfg, &link, &device.id).await.unwrap());
}

#[tokio::test]
async fn a_cancelled_or_expired_code_is_gone_and_a_refusal_comes_through() {
    let service = FakeService::start().await;
    let (cfg, link) = linked(&service).await;

    let first = create_pairing_code(&cfg, &link).await.unwrap();
    cancel_pairing_code(&cfg, &link, &first.id).await.unwrap();
    assert!(service.pairing_code().is_none());
    assert_eq!(
        pairing_status(&cfg, &link, &first.id).await.unwrap_err(),
        LinkError::Rejected
    );

    let second = create_pairing_code(&cfg, &link).await.unwrap();
    service.expire_pairing_code();
    assert_eq!(
        pairing_status(&cfg, &link, &second.id)
            .await
            .unwrap()
            .status,
        PairingOutcome::Expired
    );

    service.refuse_next_pairing(403, "too_many_paired_devices");
    assert_eq!(
        create_pairing_code(&cfg, &link).await.unwrap_err(),
        LinkError::Refused("too_many_paired_devices".into())
    );
    service.refuse_next_pairing(429, "rate_limited");
    assert_eq!(
        create_pairing_code(&cfg, &link).await.unwrap_err(),
        LinkError::Refused("rate_limited".into())
    );

    // A computer the service no longer knows is unlinked, not "refused".
    service.unlink();
    assert_eq!(
        create_pairing_code(&cfg, &link).await.unwrap_err(),
        LinkError::Unlinked
    );
}
