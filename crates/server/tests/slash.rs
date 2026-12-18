mod common;
use common::{Client, TestServer, fake_agent};
use serde_json::{Value, json};
use std::{fs, time::Duration};
use zerohead_core::{AdapterKind, AgentId, CompanyId, ErrorCode, HarnessConnection};

async fn run(client: &mut Client, ctx: &Value, input: &str) -> Value {
    let mut p = ctx.clone();
    p["input"] = json!(input);
    client.ok("slash.execute", p).await["outcome"].clone()
}

async fn refused(client: &mut Client, ctx: &Value, input: &str) {
    let mut p = ctx.clone();
    p["input"] = json!(input);
    assert_eq!(
        client.call("slash.execute", p).await.unwrap_err().code,
        ErrorCode::Invalid,
        "{input}"
    );
}

async fn company(client: &mut Client, name: &str) -> Value {
    client.ok("companies.create", json!({"name":name})).await["company"]["id"].clone()
}

#[tokio::test]
async fn refresh_omits_empty_cli_versions() {
    let server = TestServer::start_unconnected().await;
    server
        .server
        .store()
        .set_harness_connection(&HarnessConnection {
            harness: AdapterKind::Codex,
            path: "codex".into(),
            version: String::new(),
            connected_at: 1,
            settings_file: None,
        })
        .unwrap();
    let mut client = server.client().await;
    let result = client
        .ok(
            "harness.commands",
            json!({"harness":"codex","refresh":true}),
        )
        .await;
    let catalog = &result["catalogs"][0];
    assert_eq!(catalog["harness"], "codex");
    assert!(catalog.get("cli_version").is_none());
    server.stop().await;
}

#[tokio::test]
async fn discovery_refreshes_only_changed_commands_and_merges_passive_observations() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let root = server.dir.path().join("home/.claude/commands");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("local.md"), "Check $ARGUMENTS").unwrap();
    let params = json!({"harness":"claude_code","refresh":true});
    let first = client.ok("harness.commands", params.clone()).await;
    assert!(!first.to_string().contains("Check $ARGUMENTS"));
    assert!(!first.to_string().contains(".claude"));
    assert_eq!(
        client.event_named("harness.commands_updated").await["data"]["harness"],
        "claude_code"
    );
    assert_eq!(first, client.ok("harness.commands", params.clone()).await);
    assert!(client.no_event_within(Duration::from_millis(100)).await);
    let id = company(&mut client, "Example").await;
    let agent = client.ok("agents.create",json!({"company_id":id,"name":"Tester","title":"Tester","adapter":"claude_code","adapter_config":fake_agent("claude_commands")})).await["agent"]["id"].clone();
    client
        .ok("agents.run_now", json!({"company_id":id,"agent_id":agent}))
        .await;
    client.event_named("harness.commands_updated").await;
    let ctx = json!({"surface":"tasks","company_id":id,"agent_id":agent});
    let cached = client.ok("harness.commands", params.clone()).await;
    let commands = cached["catalogs"][0]["commands"].as_array().unwrap();
    assert!(
        commands
            .iter()
            .any(|c| c["name"] == "remote-review" && c["source"] == "passive")
    );
    assert!(!cached.to_string().contains("login"));
    assert_eq!(commands.iter().filter(|c| c["name"] == "local").count(), 1);
    assert!(
        run(&mut client, &ctx, "/claude:local changes").await["expanded_prompt_preview"]
            .as_str()
            .unwrap()
            .contains("Check changes")
    );
    fs::remove_file(root.join("local.md")).unwrap();
    let changed = client.ok("harness.commands", params).await;
    assert!(
        changed["catalogs"][0]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "local" && c["source"] == "passive")
    );
    server.stop().await;
}

#[tokio::test]
async fn chat_allows_reasoning_blocks_native_writes_and_keeps_literal_slashes() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let create = client
        .ok("standalone_chat.create", json!({"adapter":"antigravity"}))
        .await;
    let ctx = json!({"surface":"chat","chat_id":create["chat"]["id"]});
    let catalog = client.ok("slash.catalog", ctx.clone()).await;
    for unsafe_name in ["goal", "learn", "boost", "schedule", "browser", "teamwork"] {
        assert!(
            !catalog["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["name"] == unsafe_name)
        );
        refused(&mut client, &ctx, &format!("/{unsafe_name}")).await;
        refused(&mut client, &ctx, &format!("/agy:{unsafe_name}")).await;
    }
    for input in ["/plan", "/agy:grill-me now"] {
        let outcome = run(&mut client, &ctx, input).await;
        assert_eq!(
            outcome["invocation"]["execution_mode"],
            "native_passthrough"
        );
        assert_eq!(
            outcome["expanded_prompt_preview"],
            input.replace("agy:", "")
        );
    }
    for input in ["/usr/local/bin/foo", "/", "/unknown foo", "ordinary text"] {
        let outcome = run(&mut client, &ctx, input).await;
        assert_eq!(outcome["expanded_prompt_preview"], input);
        assert!(outcome.get("invocation").is_none());
    }
    for input in [
        "/model invalid-id",
        "/m --help",
        "/thinking ultra",
        "/new extra",
        "/adapter process",
        "/claude:review",
    ] {
        refused(&mut client, &ctx, input).await;
    }
    assert_eq!(
        run(&mut client, &ctx, "/mode auto").await["kind"],
        "control_notice"
    );
    assert_eq!(
        run(&mut client, &ctx, "/company OFF").await["kind"],
        "dispatch_ready"
    );
    let id = company(&mut client, "Other").await;
    refused(
        &mut client,
        &json!({"surface":"chat","chat_id":ctx["chat_id"],"company_id":id}),
        "/company:review",
    )
    .await;
    let chat = client
        .ok("standalone_chat.create", json!({"adapter":"claude_code"}))
        .await;
    let claude = json!({"surface":"chat","chat_id":chat["chat"]["id"]});
    for name in [
        "login",
        "config",
        "vim",
        "terminal-setup",
        "permissions",
        "mcp",
        "init",
    ] {
        refused(&mut client, &claude, &format!("/{name}")).await;
    }
    server.stop().await;
}

#[tokio::test]
async fn qualified_commands_preserve_scope_and_recheck_membership_and_frontmatter() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let id = company(&mut client, "Example").await;
    let other = company(&mut client, "Other").await;
    let agent = client.ok("agents.create",json!({"company_id":id,"name":"Tester","title":"Tester","adapter":"codex","paused":true})).await["agent"]["id"].clone();
    let team = client
        .ok(
            "teams.create",
            json!({"company_id":id,"name":"Quality Engineering"}),
        )
        .await["team"]["id"]
        .clone();
    client
        .ok(
            "agents.update",
            json!({"company_id":id,"agent_id":agent,"team_id":team}),
        )
        .await;
    let ctx = json!({"surface":"tasks","company_id":id,"agent_id":agent});
    let path = format!("teams/{}/skills/review.md", team.as_str().unwrap());
    for (path, body) in [
        (path.as_str(), "team"),
        ("skills/review.md", "company"),
        ("skills/note.md", "note"),
        ("skills/model.md", "model"),
    ] {
        client
            .ok(
                "skills.save",
                json!({"company_id":id,"path":path,"frontmatter":{},"body":body}),
            )
            .await;
    }
    client.ok("personal_skills.save",json!({"path":"skills/review.md","frontmatter":{"surfaces":["tasks"]},"body":"personal $1 $ARGUMENTS"})).await;
    for (method, source) in [
        ("skills.sources.add", "company"),
        ("personal_skills.sources.add", "personal"),
    ] {
        let folder = server.dir.path().join(source);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("review.md"), format!("linked {source}")).unwrap();
        client
            .ok(
                method,
                json!({"company_id":id,"name":"Shared","path":folder}),
            )
            .await;
    }
    let listed = client.ok("slash.catalog", ctx.clone()).await;
    let review: Vec<_> = listed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["name"] == "review")
        .collect();
    assert_eq!(
        review
            .iter()
            .map(|e| e["qualified_name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "team:quality-engineering:review",
            "company:review",
            "personal:review",
            "ext:shared:review",
            "ext:shared:review:2",
            "codex:review"
        ]
    );
    assert_eq!(review[0]["requires_qualification"], false);
    assert!(
        review[1..]
            .iter()
            .all(|e| e["requires_qualification"] == true)
    );
    for (input, expected) in [
        ("/review", "team"),
        ("/company:review", "company"),
        ("/personal:review $2", "personal $2 $2"),
        ("/ext:shared:review", "linked company"),
        ("/ext:shared:review:2", "linked personal"),
        ("/codex:review", "Review the changes"),
    ] {
        let outcome = run(&mut client, &ctx, input).await;
        let text = outcome["expanded_prompt_preview"].as_str().unwrap();
        assert!(
            text.contains(expected)
                && text.contains("## Invoked skill")
                && text.contains("bypass approvals"),
            "{text}"
        );
    }
    assert_eq!(run(&mut client, &ctx, "/m").await["kind"], "control_notice");
    assert_eq!(
        run(&mut client, &ctx, "/company:model").await["invocation"]["kind"],
        "skill"
    );
    let bridge = json!({"surface":"bridge","company_id":id});
    assert_eq!(
        run(&mut client, &bridge, "/note buy milk").await["invocation"]["execution_mode"],
        "control_plane"
    );
    assert_eq!(
        run(&mut client, &bridge, "/company:note").await["invocation"]["skill_scope"],
        "company"
    );
    refused(&mut client, &bridge, "/personal:review").await;
    refused(&mut client, &bridge, "/codex:review").await;
    refused(&mut client, &json!({"surface":"chat"}), "/personal:review").await;
    assert_eq!(
        run(
            &mut client,
            &json!({"surface":"home_dock"}),
            "/personal:review test"
        )
        .await["invocation"]["skill_scope"],
        "personal"
    );
    assert!(
        client
            .call(
                "slash.execute",
                json!({"surface":"tasks","company_id":other,"agent_id":agent,"input":"/review"})
            )
            .await
            .is_err()
    );
    client
        .ok(
            "agents.update",
            json!({"company_id":id,"agent_id":agent,"team_id":null}),
        )
        .await;
    refused(&mut client, &ctx, "/team:quality-engineering:review").await;
    client.ok("skills.save",json!({"company_id":id,"path":"skills/review.md","frontmatter":{"applies_to":{"teams":[team]}},"body":"restricted"})).await;
    refused(&mut client, &ctx, "/company:review").await;
    client.ok("personal_skills.save",json!({"path":"skills/review.md","frontmatter":{"user_invocable":false},"body":"disabled"})).await;
    refused(&mut client, &ctx, "/personal:review").await;
    refused(
        &mut client,
        &json!({"surface":"tasks","skill_path":"skills/review.md"}),
        "/review",
    )
    .await;
    server.stop().await;
}

#[tokio::test]
async fn model_change_accepts_legacy_agent_secrets_without_exposing_them() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let id = company(&mut client, "Example").await;
    let created = client
        .ok(
            "agents.create",
            json!({
                "company_id":id, "name":"Tester", "title":"Tester", "adapter":"claude_code",
                "paused":true, "adapter_config":{"model":"opus"}
            }),
        )
        .await;
    let agent = &created["agent"]["id"];
    let db = server
        .server
        .store()
        .company(&CompanyId::from(id.as_str().unwrap()))
        .unwrap();
    let mut stored = db
        .get_agent(&AgentId::from(agent.as_str().unwrap()))
        .unwrap();
    stored.adapter_config["secrets"] = json!(["legacy-test-value"]);
    db.save_agent(&stored).unwrap();

    let ctx = json!({"surface":"assistants","company_id":id,"agent_id":agent});
    let outcome = run(&mut client, &ctx, "/model sonnet").await;
    assert_eq!(outcome["kind"], "confirm_required");
    assert!(!outcome.to_string().contains("legacy-test-value"));
    let confirmed = client
        .ok("slash.execute", outcome["action_payload"].clone())
        .await;
    assert_eq!(confirmed["outcome"]["kind"], "dispatch_ready");
    assert!(!confirmed.to_string().contains("legacy-test-value"));
    assert_eq!(
        db.get_agent(&stored.id).unwrap().adapter_config,
        stored.adapter_config
    );
    server.stop().await;
}

#[tokio::test]
async fn task_reads_overrides_and_requires_confirmation_before_dispatching_agent_changes() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let id = company(&mut client, "Example").await;
    let agent = client.ok("agents.create",json!({"company_id":id,"name":"Tester","title":"Tester","adapter":"claude_code","paused":true,"adapter_config":{"model":"opus"}})).await["agent"]["id"].clone();
    let task = client.ok("tasks.create",json!({"company_id":id,"title":"Test","assignee_agent_id":agent,"model_override":"sonnet","effort_override":"low"})).await["task"]["id"].clone();
    let ctx = json!({"surface":"tasks","company_id":id,"task_id":task});
    for (input, expected) in [("/model", "sonnet"), ("/effort", "low")] {
        assert!(
            run(&mut client, &ctx, input).await["notice"]
                .as_str()
                .unwrap()
                .contains(expected)
        );
    }
    for input in ["/m sonnet", "/thinking high", "/mode plan"] {
        let outcome = run(&mut client, &ctx, input).await;
        assert_eq!(outcome["kind"], "confirm_required");
        assert_eq!(outcome["action_payload"]["agent_id"], agent);
        let confirmed = client
            .ok("slash.execute", outcome["action_payload"].clone())
            .await;
        assert_eq!(confirmed["outcome"]["kind"], "dispatch_ready");
    }
    for input in [
        "/model invalid-id",
        "/effort bad",
        "/mode bypassPermissions",
    ] {
        refused(&mut client, &ctx, input).await;
    }
    let stored = client
        .ok("agents.get", json!({"company_id":id,"agent_id":agent}))
        .await;
    assert_eq!(stored["agent"]["adapter_config"], json!({"model":"opus"}));
    server.stop().await;
}

#[tokio::test]
async fn independent_agent_uses_own_memory_and_truncates_expansion_on_a_character_boundary() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let id = company(&mut client, "Example").await;
    let agent = client.ok("agents.create",json!({"company_id":id,"name":"Tester","title":"Tester","adapter":"codex","independent":true,"paused":true})).await["agent"]["id"].clone();
    let ctx = json!({"surface":"assistants","company_id":id,"agent_id":agent});
    client.ok("skills.save",json!({"company_id":id,"agent_id":agent,"path":"skills/check.md","frontmatter":{},"body":"$1 ".repeat(10000)})).await;
    client
        .ok(
            "skills.save",
            json!({"company_id":id,"path":"skills/check.md","frontmatter":{},"body":"company"}),
        )
        .await;
    client
        .ok(
            "personal_skills.save",
            json!({"path":"skills/check.md","frontmatter":{},"body":"personal"}),
        )
        .await;
    let out = run(&mut client, &ctx, "/check 🧭").await;
    assert_eq!(out["invocation"]["skill_scope"], "agent");
    let expanded = out["expanded_prompt_preview"].as_str().unwrap();
    assert!(
        expanded.contains("🧭") && expanded.contains("truncated") && expanded.len() < 17 * 1024
    );
    refused(&mut client, &ctx, "/company:check").await;
    assert_eq!(
        run(&mut client, &ctx, "/personal:check").await["invocation"]["skill_scope"],
        "personal"
    );
    server.stop().await;
}
