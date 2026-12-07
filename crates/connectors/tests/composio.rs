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

use composio_standin::{ComposioStandin, ExecuteMode, FakeTool};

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
fn slack_and_google_workspace_presets_are_retired_and_github_stays() {
    let list = presets();
    let ids: Vec<&str> = list.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["github"]);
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

    let trigger_id = client
        .create_trigger_instance(
            &secret,
            "GMAIL_NEW_GMAIL_MESSAGE",
            &link.connected_account_id,
            &json!({"labelIds": "INBOX"}),
            &cancel,
        )
        .await
        .unwrap();
    let instances = standin.trigger_instances();
    assert_eq!(instances.len(), 1);
    assert_eq!(instances[0].config, json!({"labelIds": "INBOX"}));
    client
        .set_trigger_instance_enabled(&secret, &trigger_id, false, &cancel)
        .await
        .unwrap();
    assert!(!standin.trigger_instances()[0].enabled);

    let subscription = client
        .create_webhook_subscription(&secret, "http://127.0.0.1:9/hooks/a/b", &cancel)
        .await
        .unwrap();
    let stored = standin.subscription().unwrap();
    assert_eq!(stored.events.len(), 2);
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
