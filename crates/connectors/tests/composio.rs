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
