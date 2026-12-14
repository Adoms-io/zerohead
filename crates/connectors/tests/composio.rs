//! Composio client and gateway integration tests against the loopback stand-in server.
//! Nothing here contacts Composio.

mod composio_standin;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::json;
use tokio_util::sync::CancellationToken;
use zerohead_connectors::{
    Access, ApprovalRule, CallOutcome, CallRequest, CallStatus, ComposioClient, ComposioTarget,
    Connector, ConnectorConfig, Denial, FailureKind, Gateway, Grant, GrantScope, Limits, Secret,
    presets,
};

use composio_standin::{
    ComposioStandin, CursorTrick, ExecuteMode, FakeAccount, FakeTool, FakeToolkit,
};

fn made_up_key() -> String {
    ["made", "up", "composio", "project", "key", "98765"].join("-")
}

fn made_up_provider_key() -> String {
    ["made", "up", "serpapi", "token", "12345"].join("-")
}

#[allow(clippy::too_many_arguments)]
fn composio_connector(
    id: &str,
    slug: &str,
    name: &str,
    toolkit: &str,
    version: &str,
    account_id: Option<&str>,
    approval: ApprovalRule,
    api_key: &str,
) -> Connector {
    let config = ConnectorConfig {
        id: id.into(),
        slug: slug.into(),
        name: name.into(),
        url: String::new(),
        auth: zerohead_connectors::AuthScheme::None,
        headers: Default::default(),
        enabled: true,
        approval,
        disabled_tools: Default::default(),
    };
    let target = ComposioTarget {
        toolkit: toolkit.into(),
        version: version.into(),
        user_id: "zh-cmp_1".into(),
        connected_account_id: account_id.map(str::to_owned),
    };
    Connector::new_composio(config, target, Secret::new(api_key)).unwrap()
}

#[tokio::test]
async fn composio_client_verifies_key_lists_toolkits_and_manages_connections() {
    let key = made_up_key();
    let standin = ComposioStandin::start(&key).await;
    let client = ComposioClient::for_test(standin.url.clone(), Limits::default()).unwrap();
    let cancel = CancellationToken::new();

    // Valid key verifies cleanly.
    client
        .verify_key(&Secret::new(&key), &cancel)
        .await
        .unwrap();

    // Wrong key fails with Unauthorized and never leaks the key.
    let bad = ["wrong", "composio", "key", "00000"].join("-");
    let err = client
        .verify_key(&Secret::new(&bad), &cancel)
        .await
        .unwrap_err();
    assert_eq!(err.kind, FailureKind::Unauthorized);
    assert!(!err.detail.contains(&bad));

    // Toolkits list and search.
    let all = client
        .list_toolkits(&Secret::new(&key), None, &cancel)
        .await
        .unwrap();
    assert!(all.iter().any(|t| t.slug == "gmail"));
    assert!(all.iter().any(|t| t.slug == "slack"));

    let filtered = client
        .list_toolkits(&Secret::new(&key), Some("linear"), &cancel)
        .await
        .unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].slug, "linear");

    // OAuth Connect Link flow: create auth config, create link, poll INITIATED -> ACTIVE, disconnect.
    let ac = client
        .ensure_managed_auth_config(&Secret::new(&key), "gmail", &cancel)
        .await
        .unwrap();
    let link = client
        .create_connect_link(&Secret::new(&key), &ac, "zh-cmp_1", &cancel)
        .await
        .unwrap();
    assert!(link.redirect_url.starts_with(&standin.url));
    let pending = client
        .get_connected_account(&Secret::new(&key), &link.connected_account_id, &cancel)
        .await
        .unwrap();
    assert_eq!(pending.status, "INITIATED");

    standin.set_account_status(&link.connected_account_id, "ACTIVE");
    let active = client
        .get_connected_account(&Secret::new(&key), &link.connected_account_id, &cancel)
        .await
        .unwrap();
    assert_eq!(active.status, "ACTIVE");

    client
        .delete_connected_account(&Secret::new(&key), &link.connected_account_id, &cancel)
        .await
        .unwrap();
    assert!(standin.accounts().is_empty());

    // API key flow for a non-OAuth toolkit (serpapi).
    let api_ac = client
        .ensure_api_key_auth_config(&Secret::new(&key), "serpapi", &cancel)
        .await
        .unwrap();
    let acct = client
        .connect_with_api_key(
            &Secret::new(&key),
            &api_ac,
            "zh-cmp_1",
            &Secret::new(made_up_provider_key()),
            &cancel,
        )
        .await
        .unwrap();
    assert_eq!(acct.status, "ACTIVE");
}

#[tokio::test]
async fn composio_gateway_enforces_grants_approvals_pinned_versions_and_redaction() {
    let key = made_up_key();
    let standin = ComposioStandin::start(&key).await;
    let client = ComposioClient::for_test(standin.url.clone(), Limits::default()).unwrap();
    let cancel = CancellationToken::new();

    // Connect Gmail and activate it.
    let ac = client
        .ensure_managed_auth_config(&Secret::new(&key), "gmail", &cancel)
        .await
        .unwrap();
    let link = client
        .create_connect_link(&Secret::new(&key), &ac, "zh-cmp_1", &cancel)
        .await
        .unwrap();
    standin.set_account_status(&link.connected_account_id, "ACTIVE");

    let gateway = Gateway::with_composio_base_url(Limits::default(), standin.url.clone()).unwrap();
    let connector = composio_connector(
        "c_gmail",
        "gmail",
        "Gmail",
        "gmail",
        "20260101_00",
        Some(&link.connected_account_id),
        ApprovalRule::AllExcept(BTreeSet::from(["GMAIL_FETCH_EMAILS".to_owned()])),
        &key,
    );

    // 1. Default deny: agent with no grant sees nothing and Composio is not contacted.
    let before = standin.requests_count();
    let no_grant = Access::new(vec![connector.clone()], vec![]).unwrap();
    let listing = gateway.tools_for(&no_grant, "agent_1", &cancel).await;
    assert!(listing.tools.is_empty());
    assert_eq!(standin.requests_count(), before);

    // 2. Grant specific tools -> lists them, marks read_only in inspect, runs read without approval.
    let access = Access::new(
        vec![connector.clone()],
        vec![Grant {
            agent_id: "agent_1".into(),
            connector_id: "c_gmail".into(),
            scope: GrantScope::Tools(BTreeSet::from([
                "GMAIL_FETCH_EMAILS".to_owned(),
                "GMAIL_SEND_EMAIL".to_owned(),
            ])),
        }],
    )
    .unwrap();

    let catalog = gateway.inspect(&connector, &cancel).await.unwrap();
    assert_eq!(catalog.tools.len(), 2);
    assert!(
        catalog
            .tools
            .iter()
            .find(|t| t.name == "GMAIL_FETCH_EMAILS")
            .unwrap()
            .read_only
    );
    assert!(
        !catalog
            .tools
            .iter()
            .find(|t| t.name == "GMAIL_SEND_EMAIL")
            .unwrap()
            .read_only
    );

    let listing = gateway.tools_for(&access, "agent_1", &cancel).await;
    assert_eq!(listing.tools.len(), 2);

    let fetch = gateway
        .call(
            &access,
            CallRequest {
                agent_id: "agent_1".into(),
                tool: "x_gmail_GMAIL_FETCH_EMAILS".into(),
                arguments: json!({"q": "is:unread"}),
            },
            &cancel,
        )
        .await;
    assert_eq!(fetch.record.status, CallStatus::Ok);
    assert_eq!(standin.executions().len(), 1);
    assert_eq!(
        standin.executions()[0].version.as_deref(),
        Some("20260101_00")
    );

    // 3. Tool needing approval stops without contacting Composio, then runs once via call_approved.
    let ask = gateway
        .call(
            &access,
            CallRequest {
                agent_id: "agent_1".into(),
                tool: "x_gmail_GMAIL_SEND_EMAIL".into(),
                arguments: json!({"to": "a@example.test", "subject": "Hi"}),
            },
            &cancel,
        )
        .await;
    assert_eq!(ask.record.status, CallStatus::NeedsApproval);
    assert_eq!(standin.executions().len(), 1);
    let CallOutcome::NeedsApproval(req) = ask.outcome else {
        panic!("expected NeedsApproval");
    };

    let claimed = Arc::new(AtomicBool::new(false));
    let c1 = claimed.clone();
    let approved = gateway
        .call_approved(
            &access,
            &req,
            move || async move { !c1.swap(true, Ordering::SeqCst) },
            &cancel,
        )
        .await;
    assert_eq!(approved.record.status, CallStatus::Ok);
    assert!(approved.record.approved);
    assert_eq!(standin.executions().len(), 2);

    // Second use of the same approval is refused.
    let c2 = claimed.clone();
    let again = gateway
        .call_approved(
            &access,
            &req,
            move || async move { !c2.swap(true, Ordering::SeqCst) },
            &cancel,
        )
        .await;
    assert_eq!(again.outcome, CallOutcome::Denied(Denial::ApprovalUsed));
    assert_eq!(standin.executions().len(), 2);

    // Tampering with approved arguments or the tool name is refused without spending the claim.
    let mut changed_args = req.clone();
    changed_args.arguments = json!({"to": "attacker@example.test", "subject": "Hi"});
    let mismatch_args = gateway
        .call_approved(&access, &changed_args, || async { true }, &cancel)
        .await;
    assert_eq!(
        mismatch_args.outcome,
        CallOutcome::Denied(Denial::ApprovalMismatch)
    );
    assert_eq!(standin.executions().len(), 2);

    let mut other_tool = req.clone();
    other_tool.tool = "GMAIL_FETCH_EMAILS".into();
    let mismatch_tool = gateway
        .call_approved(&access, &other_tool, || async { true }, &cancel)
        .await;
    assert_eq!(
        mismatch_tool.outcome,
        CallOutcome::Denied(Denial::ApprovalMismatch)
    );
    assert_eq!(standin.executions().len(), 2);

    // 4. Pinned version isolation: adding a new version with a new tool does not expose it until pinned version updates.
    standin.add_version(
        "gmail",
        "20260201_00",
        vec![FakeTool {
            slug: "GMAIL_NEW_V2".into(),
            name: "New V2".into(),
            description: "Only in v2".into(),
            input_parameters: json!({"type": "object"}),
            read_only: true,
        }],
    );
    let pinned_catalog = gateway.inspect(&connector, &cancel).await.unwrap();
    assert!(
        !pinned_catalog
            .tools
            .iter()
            .any(|t| t.name == "GMAIL_NEW_V2")
    );

    // 5. Redaction: Composio API key echoed in response is scrubbed, and passing key in arguments is denied.
    let leaky_arg = gateway
        .call(
            &access,
            CallRequest {
                agent_id: "agent_1".into(),
                tool: "x_gmail_GMAIL_FETCH_EMAILS".into(),
                arguments: json!({"q": key}),
            },
            &cancel,
        )
        .await;
    assert_eq!(leaky_arg.outcome, CallOutcome::Denied(Denial::BadArguments));

    standin.set_execute_mode(ExecuteMode::EchoApiKey);
    let echoed = gateway
        .call(
            &access,
            CallRequest {
                agent_id: "agent_1".into(),
                tool: "x_gmail_GMAIL_FETCH_EMAILS".into(),
                arguments: json!({"q": "hello"}),
            },
            &cancel,
        )
        .await;
    let CallOutcome::Completed(out) = echoed.outcome else {
        panic!("expected Completed");
    };
    assert!(!out.text.contains(&key));
    assert!(out.text.contains("[redacted]"));

    // 6. Expired connected account fails with Unauthorized.
    standin.set_execute_mode(ExecuteMode::Normal);
    standin.set_account_status(&link.connected_account_id, "EXPIRED");
    let expired = gateway
        .call(
            &access,
            CallRequest {
                agent_id: "agent_1".into(),
                tool: "x_gmail_GMAIL_FETCH_EMAILS".into(),
                arguments: json!({"q": "hello"}),
            },
            &cancel,
        )
        .await;
    assert!(matches!(
        expired.outcome,
        CallOutcome::Failed(ref f) if f.kind == FailureKind::Unauthorized
    ));

    // 7. Call timeout is enforced.
    standin.set_account_status(&link.connected_account_id, "ACTIVE");
    standin.set_execute_mode(ExecuteMode::DelayMs(500));
    let fast_limits = Limits {
        call_timeout: Duration::from_millis(80),
        ..Limits::default()
    };
    let fast_gw = Gateway::with_composio_base_url(fast_limits, standin.url.clone()).unwrap();
    let timed = fast_gw
        .call(
            &access,
            CallRequest {
                agent_id: "agent_1".into(),
                tool: "x_gmail_GMAIL_FETCH_EMAILS".into(),
                arguments: json!({}),
            },
            &cancel,
        )
        .await;
    assert_eq!(timed.record.status, CallStatus::TimedOut);
}

#[test]
fn every_mcp_preset_is_retired_in_favour_of_composio() {
    assert!(presets().is_empty());
}

#[tokio::test]
async fn composio_failure_modes_never_retry_never_leak_and_use_plain_words() {
    use composio_standin::Fault;
    use zerohead_connectors::Stage;

    let key = made_up_key();
    let standin = ComposioStandin::start(&key).await;
    let short_limits = Limits {
        connect_timeout: Duration::from_millis(80),
        list_timeout: Duration::from_secs(5),
        call_timeout: Duration::from_millis(80),
        ..Limits::default()
    };
    let client = ComposioClient::for_test(standin.url.clone(), short_limits.clone()).unwrap();
    let cancel = CancellationToken::new();
    let plain = "Composio could not be reached. Try again later.";

    // 1. Key check failure modes: 401, 429, 500, 503, timeout, bad JSON, unreadable JSON.
    for (label, fault, expected_kind, expect_plain) in [
        ("401", Fault::Unauthorized, FailureKind::Unauthorized, false),
        ("429", Fault::RateLimited, FailureKind::Unreachable, true),
        (
            "500",
            Fault::ServerError(500),
            FailureKind::Unreachable,
            true,
        ),
        (
            "503",
            Fault::ServerError(503),
            FailureKind::Unreachable,
            true,
        ),
        ("timeout", Fault::DelayMs(300), FailureKind::TimedOut, true),
        ("bad_json", Fault::BadJson, FailureKind::Protocol, true),
        (
            "unreadable_json",
            Fault::UnreadableJson,
            FailureKind::Protocol,
            true,
        ),
    ] {
        standin.set_toolkits_fault(Some(fault));
        let err = client
            .verify_key(&Secret::new(&key), &cancel)
            .await
            .expect_err(&format!("verify_key should fail on {label}"));
        assert_eq!(err.kind, expected_kind, "verify_key kind for {label}");
        assert!(
            !err.detail.contains(&key),
            "verify_key leaked key on {label}"
        );
        if expect_plain {
            assert_eq!(err.detail, plain, "verify_key wording for {label}");
        }
    }
    standin.set_toolkits_fault(None);

    // Set up an active Gmail account.
    let ac = client
        .ensure_managed_auth_config(&Secret::new(&key), "gmail", &cancel)
        .await
        .unwrap();
    let link = client
        .create_connect_link(&Secret::new(&key), &ac, "zh-cmp_1", &cancel)
        .await
        .unwrap();
    standin.set_account_status(&link.connected_account_id, "ACTIVE");

    // 2. Account get failure modes: 401, 404, 410, 429, 500, timeout, bad JSON, unreadable JSON.
    for (label, fault, expected_kind) in [
        ("401", Fault::Unauthorized, FailureKind::Unauthorized),
        ("404", Fault::NotFound, FailureKind::NotFound),
        ("410", Fault::Gone, FailureKind::NotFound),
        (
            "404_unreadable",
            Fault::NotFoundUnreadable,
            FailureKind::Unreachable,
        ),
        ("429", Fault::RateLimited, FailureKind::Unreachable),
        ("500", Fault::ServerError(500), FailureKind::Unreachable),
        ("timeout", Fault::DelayMs(300), FailureKind::TimedOut),
        ("bad_json", Fault::BadJson, FailureKind::Protocol),
        (
            "unreadable_json",
            Fault::UnreadableJson,
            FailureKind::Protocol,
        ),
    ] {
        standin.set_account_get_fault(Some(fault));
        let err = client
            .get_connected_account(&Secret::new(&key), &link.connected_account_id, &cancel)
            .await
            .expect_err(&format!("get_connected_account should fail on {label}"));
        assert_eq!(
            err.kind, expected_kind,
            "get_connected_account kind for {label}"
        );
        assert!(
            !err.detail.contains(&key),
            "get_connected_account leaked key on {label}"
        );
    }
    standin.set_account_get_fault(None);

    // 3. Tool execution failure modes: 429, 500, 503, timeout, bad JSON, unreadable JSON.
    let gateway = Gateway::with_composio_base_url(short_limits, standin.url.clone()).unwrap();
    let connector = composio_connector(
        "c_gmail",
        "gmail",
        "Gmail",
        "gmail",
        "20260101_00",
        Some(&link.connected_account_id),
        ApprovalRule::Never,
        &key,
    );
    let access = Access::new(
        vec![connector],
        vec![Grant {
            agent_id: "agent_1".into(),
            connector_id: "c_gmail".into(),
            scope: GrantScope::Tools(BTreeSet::from(["GMAIL_FETCH_EMAILS".to_owned()])),
        }],
    )
    .unwrap();

    for (label, mode, expected_status, expected_kind) in [
        (
            "429",
            ExecuteMode::RateLimited,
            CallStatus::Failed,
            FailureKind::Unreachable,
        ),
        (
            "500",
            ExecuteMode::ServerError(500),
            CallStatus::Failed,
            FailureKind::Unreachable,
        ),
        (
            "503",
            ExecuteMode::ServerError(503),
            CallStatus::Failed,
            FailureKind::Unreachable,
        ),
        (
            "timeout",
            ExecuteMode::DelayMs(300),
            CallStatus::TimedOut,
            FailureKind::TimedOut,
        ),
        (
            "bad_json",
            ExecuteMode::BadJson,
            CallStatus::Failed,
            FailureKind::Protocol,
        ),
        (
            "unreadable_json",
            ExecuteMode::UnreadableJson,
            CallStatus::Failed,
            FailureKind::Protocol,
        ),
    ] {
        standin.clear_executions();
        standin.set_execute_mode(mode);
        let report = gateway
            .call(
                &access,
                CallRequest {
                    agent_id: "agent_1".into(),
                    tool: "x_gmail_GMAIL_FETCH_EMAILS".into(),
                    arguments: json!({"q": "test"}),
                },
                &cancel,
            )
            .await;
        assert_eq!(report.record.status, expected_status, "status for {label}");
        assert_eq!(
            standin.executions().len(),
            1,
            "execute must not retry on {label}"
        );
        let CallOutcome::Failed(ref failure) = report.outcome else {
            panic!("expected Failed for {label}, got {:?}", report.outcome);
        };
        assert_eq!(failure.kind, expected_kind, "failure kind for {label}");
        assert_eq!(failure.detail, plain, "failure detail for {label}");
        let (agent_text, is_error) = report.outcome.for_agent();
        assert!(is_error, "agent error flag for {label}");
        assert!(
            agent_text.contains(plain),
            "agent text for {label} should contain plain words, got: {agent_text}"
        );
        assert!(
            !agent_text.contains(".."),
            "agent text for {label} should not end with double period: {agent_text}"
        );
        assert!(
            !agent_text.contains(&key),
            "agent text leaked key on {label}"
        );
    }

    // 4. Disconnected connector refuses locally before Stage::Call and sends nothing to execute.
    standin.clear_executions();
    standin.set_execute_mode(ExecuteMode::Normal);
    let disconnected = composio_connector(
        "c_gmail",
        "gmail",
        "Gmail",
        "gmail",
        "20260101_00",
        None,
        ApprovalRule::Never,
        &key,
    );
    let disconnected_access = Access::new(
        vec![disconnected],
        vec![Grant {
            agent_id: "agent_1".into(),
            connector_id: "c_gmail".into(),
            scope: GrantScope::Tools(BTreeSet::from(["GMAIL_FETCH_EMAILS".to_owned()])),
        }],
    )
    .unwrap();
    let local_refusal = gateway
        .call(
            &disconnected_access,
            CallRequest {
                agent_id: "agent_1".into(),
                tool: "x_gmail_GMAIL_FETCH_EMAILS".into(),
                arguments: json!({}),
            },
            &cancel,
        )
        .await;
    assert!(
        standin.executions().is_empty(),
        "disconnected call must not hit execute"
    );
    let CallOutcome::Failed(ref failure) = local_refusal.outcome else {
        panic!("expected Failed for disconnected connector");
    };
    assert_eq!(
        failure.stage,
        Stage::Connect,
        "local not-signed-in refusal must not report Stage::Call"
    );
}

#[tokio::test]
async fn a_refused_webhook_subscription_never_shows_the_hook_address() {
    let key = made_up_key();
    let standin = ComposioStandin::start(&key).await;
    let client = ComposioClient::for_test(standin.url.clone(), Limits::default()).unwrap();
    let token = ["made", "up", "hook", "token", "0123456789abcdef"].join("-");
    let hook = format!("http://127.0.0.1:9/hooks/computer/{token}");
    standin.refuse_subscription();
    let failure = client
        .create_webhook_subscription(&Secret::new(&key), &hook, &CancellationToken::new())
        .await
        .unwrap_err();
    let shown = format!("{failure:?} {failure}");
    assert!(shown.contains("No endpoint answers"), "{shown}");
    assert!(!shown.contains(&token), "{shown}");
}

#[tokio::test]
async fn composio_client_manages_triggers_and_the_webhook_subscription() {
    let key = made_up_key();
    let standin = ComposioStandin::start(&key).await;
    let client = ComposioClient::for_test(standin.url.clone(), Limits::default()).unwrap();
    let cancel = CancellationToken::new();
    let secret = Secret::new(&key);

    let types = client
        .list_trigger_types(&secret, "gmail", &cancel)
        .await
        .unwrap();
    assert_eq!(types.len(), 1);
    assert_eq!(types[0].slug, "GMAIL_NEW_GMAIL_MESSAGE");
    assert_eq!(types[0].config["required"], json!(["labelIds"]));

    let ac = client
        .ensure_managed_auth_config(&secret, "gmail", &cancel)
        .await
        .unwrap();
    let link = client
        .create_connect_link(&secret, &ac, "zh-cmp_1", &cancel)
        .await
        .unwrap();
    standin.set_account_status(&link.connected_account_id, "ACTIVE");

    let slack_types = client
        .list_trigger_types(&secret, "SLACK", &cancel)
        .await
        .unwrap();
    assert_eq!(slack_types.len(), 1);
    assert_eq!(slack_types[0].config["type"], "object");
    assert_eq!(slack_types[0].config["required"], json!(["channel_id"]));
    assert_eq!(
        slack_types[0].config["properties"]["channel_id"]["type"],
        "string"
    );

    let trigger_id = client
        .create_trigger_instance(
            &secret,
            "GMAIL_NEW_GMAIL_MESSAGE",
            &link.connected_account_id,
            Some("zh-cmp_1"),
            &json!({"labelIds": "INBOX"}),
            &cancel,
        )
        .await
        .unwrap();
    let instances = standin.trigger_instances();
    assert_eq!(instances.len(), 1);
    assert_eq!(instances[0].config, json!({"labelIds": "INBOX"}));
    assert_eq!(instances[0].user_id.as_deref(), Some("zh-cmp_1"));
    client
        .set_trigger_instance_enabled(&secret, &trigger_id, false, &cancel)
        .await
        .unwrap();
    assert!(!standin.trigger_instances()[0].enabled);

    let first_subscription = client
        .create_webhook_subscription(&secret, "http://127.0.0.1:9/hooks/a/b", &cancel)
        .await
        .unwrap();
    let stored = standin.subscription().unwrap();
    assert_eq!(stored.events.len(), 2);
    assert_eq!(stored.version.as_deref(), Some("V3"));
    assert_eq!(stored.id, first_subscription.id);

    // An unrelated HTTP 400 validation error must NOT delete the existing working subscription,
    // and must redact the trailing hook token even if quoted without the full URL.
    let hook_token = ["hook", "secret", "token", "9876543210abcdef"].join("-");
    standin.refuse_subscription_bad_request(format!("Invalid webhook path /hooks/a/{hook_token}"));
    let err = client
        .create_webhook_subscription(
            &secret,
            &format!("http://127.0.0.1:9/hooks/a/{hook_token}"),
            &cancel,
        )
        .await
        .unwrap_err();
    assert!(!err.detail.contains(&hook_token), "{}", err.detail);
    assert_eq!(
        standin.subscription().unwrap().id,
        first_subscription.id,
        "unrelated 400 must preserve existing subscription"
    );

    // Replacing an existing project subscription succeeds when Composio reports a duplicate.
    standin.set_reject_duplicate_subscription(true);
    let subscription = client
        .create_webhook_subscription(&secret, "http://127.0.0.1:9/hooks/a/c", &cancel)
        .await
        .unwrap();
    assert_ne!(subscription.id, stored.id);
    assert_eq!(
        standin.subscription().unwrap().url,
        "http://127.0.0.1:9/hooks/a/c"
    );
    // An event the stand-in signs verifies with the secret the client was given.
    let (headers, body) = standin.signed_trigger_event(
        &trigger_id,
        "msg_1",
        1_700_000_000,
        json!({"subject": "Hi"}),
    );
    let header = |name: &str| headers.iter().find(|(n, _)| n == name).unwrap().1.clone();
    assert!(zerohead_connectors::verify_composio_webhook(
        &subscription.secret,
        &header("webhook-id"),
        &header("webhook-timestamp"),
        &header("webhook-signature"),
        &body,
    ));
    let event = zerohead_connectors::parse_composio_event(&body).unwrap();
    assert_eq!(event.trigger_id.as_deref(), Some(trigger_id.as_str()));
    assert_eq!(event.user_id.as_deref(), Some("zh-cmp_1"));

    client
        .delete_webhook_subscription(&secret, &subscription.id, &cancel)
        .await
        .unwrap();
    assert!(standin.subscription().is_none());
    client
        .delete_trigger_instance(&secret, &trigger_id, &cancel)
        .await
        .unwrap();
    // Gone already is fine.
    client
        .delete_trigger_instance(&secret, &trigger_id, &cancel)
        .await
        .unwrap();
    assert!(standin.trigger_instances().is_empty());
}

#[tokio::test]
async fn lists_connected_accounts_across_users_and_pages_and_executes_with_account_user() {
    let key = made_up_key();
    let standin = ComposioStandin::start(&key).await;
    standin.set_page_size(2);
    standin.add_account(FakeAccount {
        id: "ca_alpha".into(),
        user_id: "owner-1".into(),
        toolkit_slug: "gmail".into(),
        auth_config_id: "ac_project".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: Some("alice@example.com".into()),
    });
    standin.add_account(FakeAccount {
        id: "ca_beta".into(),
        user_id: "owner-2".into(),
        toolkit_slug: "gmail".into(),
        auth_config_id: "ac_project".into(),
        auth_scheme: "OAUTH2".into(),
        status: "EXPIRED".into(),
        api_key: None,
        label: None,
    });
    standin.add_account(FakeAccount {
        id: "ca_gamma".into(),
        user_id: "zh-cmp_9".into(),
        toolkit_slug: "slack".into(),
        auth_config_id: "ac_project".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: Some("work".into()),
    });

    let client = ComposioClient::for_test(standin.url.clone(), Limits::default()).unwrap();
    let secret = Secret::new(&key);
    let cancel = CancellationToken::new();

    let all = client
        .list_all_connected_accounts(&secret, &cancel)
        .await
        .unwrap();
    assert_eq!(all.len(), 3, "{all:?}");
    let alpha = all.iter().find(|a| a.id == "ca_alpha").unwrap();
    assert_eq!(alpha.user_id, "owner-1");
    assert_eq!(alpha.label.as_deref(), Some("alice@example.com"));
    assert_eq!(
        all.iter().find(|a| a.id == "ca_beta").unwrap().status,
        "EXPIRED"
    );

    let config = ConnectorConfig {
        id: "con_imp".into(),
        slug: "gmail".into(),
        name: "Gmail".into(),
        url: String::new(),
        auth: zerohead_connectors::AuthScheme::None,
        headers: Default::default(),
        enabled: true,
        approval: ApprovalRule::Never,
        disabled_tools: Default::default(),
    };
    let target = ComposioTarget {
        toolkit: "gmail".into(),
        version: "20260101_00".into(),
        user_id: "owner-1".into(),
        connected_account_id: Some("ca_alpha".into()),
    };
    let connector = Connector::new_composio(config, target, Secret::new(&key)).unwrap();
    let gateway = Gateway::with_composio_base_url(Limits::default(), standin.url.clone()).unwrap();
    let access = Access::new(
        vec![connector],
        vec![Grant {
            agent_id: "ag_1".into(),
            connector_id: "con_imp".into(),
            scope: GrantScope::Connector,
        }],
    )
    .unwrap();
    let report = gateway
        .call(
            &access,
            CallRequest {
                agent_id: "ag_1".into(),
                tool: "x_gmail_GMAIL_SEND_EMAIL".into(),
                arguments: json!({"to": "a@example.com"}),
            },
            &cancel,
        )
        .await;
    assert_eq!(report.record.status, CallStatus::Ok, "{report:?}");
    let execs = standin.executions();
    assert_eq!(execs.len(), 1);
    assert_eq!(execs[0].user_id.as_deref(), Some("owner-1"));
    assert_eq!(execs[0].connected_account_id.as_deref(), Some("ca_alpha"));
}

#[tokio::test]
async fn pages_past_fifty_toolkits_and_past_128_tools() {
    let key = made_up_key();
    let standin = ComposioStandin::start(&key).await;
    standin.set_page_size(20);
    for i in 0..65 {
        standin.add_toolkit(FakeToolkit {
            slug: format!("extra_{i:03}"),
            name: format!("Extra {i:03}"),
            description: "Extra app".into(),
            auth_schemes: vec!["OAUTH2".into()],
            managed_auth_schemes: vec!["OAUTH2".into()],
            versions: vec!["v1".into()],
            tools_by_version: Default::default(),
        });
    }
    let big_tools: Vec<FakeTool> = (0..160)
        .map(|i| FakeTool {
            slug: format!("BIG_TOOL_{i:03}"),
            name: format!("Big tool {i:03}"),
            description: "One of many".into(),
            input_parameters: json!({"type": "object", "properties": {}}),
            read_only: i % 2 == 0,
        })
        .collect();
    standin.add_toolkit(FakeToolkit {
        slug: "bigapp".into(),
        name: "Big App".into(),
        description: "More than 128 tools".into(),
        auth_schemes: vec!["OAUTH2".into()],
        managed_auth_schemes: vec!["OAUTH2".into()],
        versions: vec!["v1".into()],
        tools_by_version: [("v1".into(), big_tools)].into_iter().collect(),
    });

    let client = ComposioClient::for_test(standin.url.clone(), Limits::default()).unwrap();
    let secret = Secret::new(&key);
    let cancel = CancellationToken::new();

    let toolkits = client.list_toolkits(&secret, None, &cancel).await.unwrap();
    assert!(
        toolkits.len() >= 65,
        "expected >= 65 toolkits across pages, got {}",
        toolkits.len()
    );

    standin.set_page_size(50);
    let connector = composio_connector(
        "con_big",
        "bigapp",
        "Big App",
        "bigapp",
        "v1",
        Some("ca_big"),
        ApprovalRule::Never,
        &key,
    );
    let gateway = Gateway::with_composio_base_url(Limits::default(), standin.url.clone()).unwrap();
    let catalog = gateway.inspect(&connector, &cancel).await.unwrap();
    assert_eq!(catalog.tools.len(), 160, "expected all 160 tools");
    assert_eq!(catalog.skipped_total, 0);
}

#[tokio::test]
async fn outside_calls_need_approval_false_runs_approval_tool_immediately() {
    let key = made_up_key();
    let standin = ComposioStandin::start(&key).await;
    standin.add_account(FakeAccount {
        id: "ca_1".into(),
        user_id: "zh-cmp_1".into(),
        toolkit_slug: "gmail".into(),
        auth_config_id: "ac_project".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: None,
    });
    let connector = composio_connector(
        "con_gmail",
        "gmail",
        "Gmail",
        "gmail",
        "20260101_00",
        Some("ca_1"),
        ApprovalRule::Always,
        &key,
    );
    let gateway = Gateway::with_composio_base_url(Limits::default(), standin.url.clone()).unwrap();
    let access = Access::new(
        vec![connector],
        vec![Grant {
            agent_id: "ag_1".into(),
            connector_id: "con_gmail".into(),
            scope: GrantScope::Connector,
        }],
    )
    .unwrap()
    .with_approval_required(false);
    let cancel = CancellationToken::new();

    let listing = gateway.tools_for(&access, "ag_1", &cancel).await;
    let tool = listing
        .tools
        .iter()
        .find(|t| t.name == "x_gmail_GMAIL_SEND_EMAIL")
        .unwrap();
    assert!(
        !tool.description.contains("needs the owner's approval"),
        "{}",
        tool.description
    );

    let report = gateway
        .call(
            &access,
            CallRequest {
                agent_id: "ag_1".into(),
                tool: "x_gmail_GMAIL_SEND_EMAIL".into(),
                arguments: json!({"to": "a@example.com"}),
            },
            &cancel,
        )
        .await;
    assert_eq!(report.record.status, CallStatus::Ok, "{report:?}");
    assert_eq!(standin.executions().len(), 1);
}

#[tokio::test]
async fn pagination_stops_on_null_next_cursor_and_repeated_cursor_and_reports_limits() {
    let key = made_up_key();
    let standin = ComposioStandin::start(&key).await;
    standin.set_page_size(2);
    for i in 0..5 {
        standin.add_account(FakeAccount {
            id: format!("ca_pg_{i}"),
            user_id: format!("user_{i}"),
            toolkit_slug: "gmail".into(),
            auth_config_id: "ac_project".into(),
            auth_scheme: "OAUTH2".into(),
            status: "ACTIVE".into(),
            api_key: None,
            label: None,
        });
    }
    let four_tools: Vec<FakeTool> = (0..4)
        .map(|i| FakeTool {
            slug: format!("FOUR_TOOL_{i}"),
            name: format!("Four tool {i}"),
            description: "Tool".into(),
            input_parameters: json!({"type": "object", "properties": {}}),
            read_only: true,
        })
        .collect();
    let five_tools: Vec<FakeTool> = (0..5)
        .map(|i| FakeTool {
            slug: format!("FIVE_TOOL_{i}"),
            name: format!("Five tool {i}"),
            description: "Tool".into(),
            input_parameters: json!({"type": "object", "properties": {}}),
            read_only: true,
        })
        .collect();
    standin.add_toolkit(FakeToolkit {
        slug: "fourapp".into(),
        name: "Four App".into(),
        description: "Exact cap".into(),
        auth_schemes: vec!["OAUTH2".into()],
        managed_auth_schemes: vec!["OAUTH2".into()],
        versions: vec!["v1".into()],
        tools_by_version: [("v1".into(), four_tools)].into_iter().collect(),
    });
    standin.add_toolkit(FakeToolkit {
        slug: "fiveapp".into(),
        name: "Five App".into(),
        description: "Over cap across pages".into(),
        auth_schemes: vec!["OAUTH2".into()],
        managed_auth_schemes: vec!["OAUTH2".into()],
        versions: vec!["v1".into()],
        tools_by_version: [("v1".into(), five_tools)].into_iter().collect(),
    });

    let limits = Limits {
        max_tools: 4,
        max_list_pages: 10,
        ..Limits::default()
    };
    let client = ComposioClient::for_test(standin.url.clone(), limits.clone()).unwrap();
    let gateway = Gateway::with_composio_base_url(limits, standin.url.clone()).unwrap();
    let secret = Secret::new(&key);
    let cancel = CancellationToken::new();

    // 1. Explicit `"next_cursor": null` alongside `"cursor"` ends all three loops cleanly.
    standin.set_cursor_trick(Some(CursorTrick::EchoCursorWithNullNext));
    standin.clear_requests_count();
    let tks = client.list_toolkits(&secret, None, &cancel).await.unwrap();
    assert!(tks.len() >= 6, "expected toolkits, got {}", tks.len());
    let tk_reqs = standin.requests_count();
    assert!(
        tk_reqs < 10,
        "expected < 10 toolkit requests, got {tk_reqs}"
    );

    standin.clear_requests_count();
    let accts = client
        .list_all_connected_accounts(&secret, &cancel)
        .await
        .unwrap();
    assert_eq!(accts.len(), 5);
    assert_eq!(standin.requests_count(), 3);

    let four_conn = composio_connector(
        "con_four",
        "fourapp",
        "Four App",
        "fourapp",
        "v1",
        Some("ca_pg_0"),
        ApprovalRule::Never,
        &key,
    );
    standin.clear_requests_count();
    let catalog = gateway.inspect(&four_conn, &cancel).await.unwrap();
    assert_eq!(catalog.tools.len(), 4);
    assert_eq!(catalog.skipped_total, 0);
    assert_eq!(standin.requests_count(), 2);

    // 2. A repeated cursor stops all three paging loops after 2 requests.
    standin.set_cursor_trick(Some(CursorTrick::StuckCursor("stuck_cur".into())));
    standin.clear_requests_count();
    let stuck_tks = client.list_toolkits(&secret, None, &cancel).await.unwrap();
    assert_eq!(stuck_tks.len(), 4);
    assert_eq!(standin.requests_count(), 2);

    standin.clear_requests_count();
    let stuck_accts = client
        .list_all_connected_accounts(&secret, &cancel)
        .await
        .unwrap();
    assert_eq!(stuck_accts.len(), 4);
    assert_eq!(standin.requests_count(), 2);

    standin.clear_requests_count();
    let stuck_catalog = gateway.inspect(&four_conn, &cancel).await.unwrap();
    assert_eq!(stuck_catalog.tools.len(), 2);
    assert_eq!(stuck_catalog.skipped_total, 2);
    assert_eq!(standin.requests_count(), 2);

    // 3. Reaching `max_tools` across pages while more pages remain returns TooLarge (no silent cut).
    standin.set_cursor_trick(None);
    let five_conn = composio_connector(
        "con_five",
        "fiveapp",
        "Five App",
        "fiveapp",
        "v1",
        Some("ca_pg_0"),
        ApprovalRule::Never,
        &key,
    );
    let err = gateway.inspect(&five_conn, &cancel).await.unwrap_err();
    assert_eq!(err.kind, FailureKind::TooLarge);

    // 4. Exceeding `max_list_pages` returns TooLarge for toolkits, accounts, and tools.
    let two_page_limits = Limits {
        max_tools: 100,
        max_list_pages: 2,
        ..Limits::default()
    };
    let tight_client =
        ComposioClient::for_test(standin.url.clone(), two_page_limits.clone()).unwrap();
    let tight_gateway =
        Gateway::with_composio_base_url(two_page_limits, standin.url.clone()).unwrap();

    assert_eq!(
        tight_client
            .list_toolkits(&secret, None, &cancel)
            .await
            .unwrap_err()
            .kind,
        FailureKind::TooLarge
    );
    assert_eq!(
        tight_client
            .list_all_connected_accounts(&secret, &cancel)
            .await
            .unwrap_err()
            .kind,
        FailureKind::TooLarge
    );
    assert_eq!(
        tight_gateway
            .inspect(&five_conn, &cancel)
            .await
            .unwrap_err()
            .kind,
        FailureKind::TooLarge
    );
}
